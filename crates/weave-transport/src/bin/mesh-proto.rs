use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    env,
    io::BufReader,
    net::SocketAddr,
    path::{Path, PathBuf},
};
use tokio::{fs::File, io::AsyncWriteExt, net::TcpListener};
use weave_crypto::{Identity, NoiseHandshake, NoiseSession};
use weave_proto::{ControlPacket, Frame, MessageType, PeerId};
use weave_transport::{Link, TlsTcpTransport, Transport};

#[derive(Serialize, Deserialize)]
enum Message {
    Text(String),
    TextAck,
    FileOffer {
        name: String,
        size: u64,
        blake3: String,
    },
    FileAccept,
    FileChunk(Vec<u8>),
    FileResult {
        blake3: String,
    },
}

fn parse_hex<const N: usize>(input: &str) -> Result<[u8; N]> {
    if input.len() != N * 2 {
        bail!("expected {} hexadecimal characters", N * 2);
    }
    let mut out = [0; N];
    let bytes = input.as_bytes();
    for (index, offset) in (0..bytes.len()).step_by(2).enumerate() {
        let hi = hex_digit(bytes[offset]).context("invalid hexadecimal input")?;
        let lo = hex_digit(bytes[offset + 1]).context("invalid hexadecimal input")?;
        out[index] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_digit(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn peer_id_text(peer: PeerId) -> String {
    peer.0.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn load_certificates(path: &str) -> Result<Vec<rustls::pki_types::CertificateDer<'static>>> {
    let file = std::fs::File::open(path).with_context(|| format!("opening certificate {path}"))?;
    rustls_pemfile::certs(&mut BufReader::new(file))
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("parsing certificate file")
}

fn load_seed(path: &str) -> Result<[u8; 32]> {
    let bytes =
        std::fs::read(path).with_context(|| format!("opening identity seed file {path}"))?;
    bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("identity seed file must contain exactly 32 bytes"))
}

fn load_key(path: &str) -> Result<rustls::pki_types::PrivateKeyDer<'static>> {
    let file = std::fs::File::open(path).with_context(|| format!("opening key {path}"))?;
    rustls_pemfile::private_key(&mut BufReader::new(file))?.context("certificate key file is empty")
}

fn peer_roots(path: &str) -> Result<rustls::RootCertStore> {
    let mut roots = rustls::RootCertStore::empty();
    for certificate in load_certificates(path)? {
        roots.add(certificate)?;
    }
    Ok(roots)
}

fn identity_proof(identity: &Identity) -> Result<Vec<u8>> {
    let packet = ControlPacket::IdentityProof {
        peer: identity.peer_id(),
        static_key: identity.x25519_public_key(),
        signature: identity.sign_static_key_binding().to_vec(),
    };
    Ok(weave_proto::encode_control(&packet)?)
}

fn verify_identity_proof(
    handshake: &NoiseHandshake,
    payload: &[u8],
    expected: PeerId,
) -> Result<()> {
    let ControlPacket::IdentityProof {
        peer,
        static_key,
        signature,
    } = weave_proto::decode_control(payload)?
    else {
        bail!("peer did not send an identity proof");
    };
    if peer != expected {
        bail!("peer identity does not match the paired PeerId");
    }
    if handshake.remote_static() != Some(static_key) {
        bail!("Noise static key does not match the identity proof");
    }
    Identity::verify_static_key_binding(peer, static_key, &signature)?;
    Ok(())
}

async fn send_noise_frame(
    link: &dyn Link,
    kind: MessageType,
    routing_id: [u8; 8],
    payload: &[u8],
) -> Result<()> {
    link.send_frame(&Frame::new(kind, routing_id, 0, payload.to_vec()).encode()?)
        .await?;
    Ok(())
}

async fn recv_noise_frame(link: &dyn Link, expected: MessageType) -> Result<(Frame, Vec<u8>)> {
    let bytes = link.recv_frame().await?;
    let frame = Frame::decode(&bytes)?;
    if frame.header.message_type != expected {
        bail!("unexpected Weave handshake message type");
    }
    Ok((frame, bytes))
}

async fn report_link(link: &dyn Link) -> Result<()> {
    let group = link
        .negotiated_key_exchange_group()
        .await
        .context("transport did not expose its negotiated TLS key exchange group")?;
    if group != rustls::NamedGroup::X25519MLKEM768 {
        bail!("transport negotiated an unexpected TLS key exchange group: {group:?}");
    }
    println!("LINK auth=mutual-tls kex={group:?} e2ee=noise_xx route=direct");
    Ok(())
}

async fn establish_initiator(
    link: &dyn Link,
    identity: &Identity,
    expected_peer: PeerId,
    routing_id: [u8; 8],
) -> Result<NoiseSession> {
    let mut handshake = NoiseHandshake::initiator(identity)?;
    let mut output = vec![0; 512];
    let size = handshake.write_message(b"", &mut output)?;
    send_noise_frame(
        link,
        MessageType::HandshakeInit,
        routing_id,
        &output[..size],
    )
    .await?;
    let (response, _) = recv_noise_frame(link, MessageType::HandshakeResp).await?;
    if response.header.routing_id != routing_id {
        bail!("peer changed the ephemeral routing ID");
    }
    let mut payload = vec![0; 512];
    let size = handshake.read_message(&response.payload, &mut payload)?;
    verify_identity_proof(&handshake, &payload[..size], expected_peer)?;
    let proof = identity_proof(identity)?;
    let size = handshake.write_message(&proof, &mut output)?;
    send_noise_frame(
        link,
        MessageType::HandshakeInit,
        routing_id,
        &output[..size],
    )
    .await?;
    handshake.into_session().map_err(Into::into)
}

async fn establish_responder(
    link: &dyn Link,
    identity: &Identity,
    expected_peer: PeerId,
) -> Result<(NoiseSession, [u8; 8])> {
    let (_, first_bytes) = recv_noise_frame(link, MessageType::HandshakeInit).await?;
    let first = Frame::decode(&first_bytes)?;
    let routing_id = first.header.routing_id;
    let mut handshake = NoiseHandshake::responder(identity)?;
    let mut payload = vec![0; 512];
    handshake.read_message(&first.payload, &mut payload)?;
    let proof = identity_proof(identity)?;
    let mut output = vec![0; 512];
    let size = handshake.write_message(&proof, &mut output)?;
    send_noise_frame(
        link,
        MessageType::HandshakeResp,
        routing_id,
        &output[..size],
    )
    .await?;
    let (third, _) = recv_noise_frame(link, MessageType::HandshakeInit).await?;
    if third.header.routing_id != routing_id {
        bail!("peer changed the ephemeral routing ID");
    }
    let size = handshake.read_message(&third.payload, &mut payload)?;
    verify_identity_proof(&handshake, &payload[..size], expected_peer)?;
    Ok((handshake.into_session()?, routing_id))
}

async fn send_message(
    link: &dyn Link,
    session: &mut NoiseSession,
    routing_id: [u8; 8],
    message: &Message,
) -> Result<()> {
    let plaintext = postcard::to_allocvec(message)?;
    let mut ciphertext = vec![0; plaintext.len() + 16];
    let size = session.encrypt(&plaintext, &mut ciphertext)?;
    ciphertext.truncate(size);
    link.send_frame(&Frame::new(MessageType::Data, routing_id, 0, ciphertext).encode()?)
        .await?;
    Ok(())
}

async fn recv_message(
    link: &dyn Link,
    session: &mut NoiseSession,
    expected_route: [u8; 8],
) -> Result<Message> {
    let bytes = link.recv_frame().await?;
    let frame = Frame::decode(&bytes)?;
    if frame.header.message_type != MessageType::Data || frame.header.routing_id != expected_route {
        bail!("unexpected application frame");
    }
    let mut plaintext = vec![0; frame.payload.len()];
    let size = session.decrypt(&frame.payload, &mut plaintext)?;
    Ok(postcard::from_bytes(&plaintext[..size])?)
}

async fn listen(args: &[String]) -> Result<()> {
    if args.len() != 8 {
        bail!(
            "listen <bind> <cert.pem> <key.pem> <peer-cert.pem> <identity-seed-hex> <expected-peer-id-hex> <output-dir>"
        );
    }
    let bind: SocketAddr = args[1].parse()?;
    let certificates = load_certificates(&args[2])?;
    let key = load_key(&args[3])?;
    let roots = peer_roots(&args[4])?;
    let identity = Identity::from_seed(load_seed(&args[5])?);
    let expected_peer = PeerId(parse_hex(&args[6])?);
    Identity::verify_peer_id(expected_peer)?;
    let listener = TcpListener::bind(bind).await?;
    let transport = TlsTcpTransport::server_with_client_roots(listener, certificates, key, roots)?;
    println!("READY id={} bind={bind}", peer_id_text(identity.peer_id()));
    let link = transport.accept().await?;
    report_link(link.as_ref()).await?;
    let (mut session, route) = establish_responder(link.as_ref(), &identity, expected_peer).await?;
    match recv_message(link.as_ref(), &mut session, route).await? {
        Message::Text(text) => {
            println!("TEXT received bytes={}", text.len());
            send_message(link.as_ref(), &mut session, route, &Message::TextAck).await?;
        }
        _ => bail!("expected text message"),
    }
    let (name, size, expected_hash) = match recv_message(link.as_ref(), &mut session, route).await?
    {
        Message::FileOffer { name, size, blake3 } => (name, size, blake3),
        _ => bail!("expected file offer"),
    };
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        bail!("remote file name is invalid");
    }
    send_message(link.as_ref(), &mut session, route, &Message::FileAccept).await?;
    tokio::fs::create_dir_all(&args[7]).await?;
    let path = unique_path(Path::new(&args[7]), &name);
    let mut file = File::create(&path).await?;
    let mut remaining = size;
    let mut hasher = blake3::Hasher::new();
    while remaining > 0 {
        let chunk = match recv_message(link.as_ref(), &mut session, route).await? {
            Message::FileChunk(chunk) => chunk,
            _ => bail!("expected file data"),
        };
        if chunk.is_empty() || chunk.len() as u64 > remaining {
            bail!("invalid file chunk size");
        }
        file.write_all(&chunk).await?;
        hasher.update(&chunk);
        remaining -= chunk.len() as u64;
    }
    file.flush().await?;
    let actual_hash = hasher.finalize().to_hex().to_string();
    if actual_hash != expected_hash {
        bail!("received file failed BLAKE3 verification");
    }
    send_message(
        link.as_ref(),
        &mut session,
        route,
        &Message::FileResult {
            blake3: actual_hash.clone(),
        },
    )
    .await?;
    println!(
        "FILE path={} bytes={size} blake3={actual_hash}",
        path.display()
    );
    Ok(())
}

async fn send(args: &[String]) -> Result<()> {
    if args.len() != 10 {
        bail!(
            "send <address> <server-name> <cert.pem> <key.pem> <peer-cert.pem> <identity-seed-hex> <expected-peer-id-hex> <file> <text>"
        );
    }
    let address: SocketAddr = args[1].parse()?;
    let certificates = load_certificates(&args[3])?;
    let key = load_key(&args[4])?;
    let roots = peer_roots(&args[5])?;
    let identity = Identity::from_seed(load_seed(&args[6])?);
    let expected_peer = PeerId(parse_hex(&args[7])?);
    Identity::verify_peer_id(expected_peer)?;
    let transport =
        TlsTcpTransport::client_with_identity(roots, certificates, key, args[2].clone())?;
    let link = transport.connect(address).await?;
    let route = rand::random::<[u8; 8]>();
    report_link(link.as_ref()).await?;
    let mut session = establish_initiator(link.as_ref(), &identity, expected_peer, route).await?;
    send_message(
        link.as_ref(),
        &mut session,
        route,
        &Message::Text(args[9].clone()),
    )
    .await?;
    if !matches!(
        recv_message(link.as_ref(), &mut session, route).await?,
        Message::TextAck
    ) {
        bail!("peer did not acknowledge text");
    }
    let path = Path::new(&args[8]);
    let name = path
        .file_name()
        .context("file has no name")?
        .to_string_lossy()
        .to_string();
    let data = tokio::fs::read(path).await?;
    let hash = blake3::hash(&data).to_hex().to_string();
    send_message(
        link.as_ref(),
        &mut session,
        route,
        &Message::FileOffer {
            name: name.clone(),
            size: data.len() as u64,
            blake3: hash.clone(),
        },
    )
    .await?;
    if !matches!(
        recv_message(link.as_ref(), &mut session, route).await?,
        Message::FileAccept
    ) {
        bail!("peer did not accept file");
    }
    for chunk in data.chunks(1_024) {
        send_message(
            link.as_ref(),
            &mut session,
            route,
            &Message::FileChunk(chunk.to_vec()),
        )
        .await?;
    }
    match recv_message(link.as_ref(), &mut session, route).await? {
        Message::FileResult { blake3 } if blake3 == hash => {
            println!("FILE name={name} bytes={} blake3={hash}", data.len())
        }
        _ => bail!("peer reported a file integrity failure"),
    }
    Ok(())
}

fn unique_path(directory: &Path, name: &str) -> PathBuf {
    let candidate = directory.join(name);
    if !candidate.exists() {
        return candidate;
    }
    for suffix in 1..=u32::MAX {
        let candidate = directory.join(format!("{name} ({suffix})"));
        if !candidate.exists() {
            return candidate;
        }
    }
    directory.join(format!("{name}.received"))
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("listen") => listen(&args[1..]).await,
        Some("send") => send(&args[1..]).await,
        Some("identity") if args.len() == 3 => {
            let identity = Identity::from_seed(load_seed(&args[2])?);
            println!("{}", peer_id_text(identity.peer_id()));
            Ok(())
        }
        _ => bail!("usage: mesh-proto identity <seed-file> | listen ... | send ..."),
    }
}
