use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    env,
    io::BufReader,
    net::SocketAddr,
    path::{Path, PathBuf},
};
use tokio::{fs::File, io::AsyncWriteExt, net::TcpListener};
use weave_crypto::Identity;
use weave_proto::PeerId;
use weave_transport::{PeerSession, TlsTcpTransport, Transport, TransportKind};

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

fn report_session(session: &PeerSession) -> Result<()> {
    let group = session
        .negotiated_group()
        .context("transport did not expose its negotiated TLS key exchange group")?;
    if group != rustls::NamedGroup::X25519MLKEM768 {
        bail!("transport negotiated an unexpected TLS key exchange group: {group:?}");
    }
    let route = match session.transport_kind() {
        TransportKind::Quic => "direct-quic",
        TransportKind::TlsTcp => "direct-tls-tcp",
    };
    println!("LINK auth=noise-xx kex={group:?} route={route}");
    Ok(())
}

async fn send_message(session: &mut PeerSession, message: &Message) -> Result<()> {
    let plaintext = postcard::to_allocvec(message)?;
    session.send(&plaintext).await
}

async fn recv_message(session: &mut PeerSession) -> Result<Message> {
    Ok(postcard::from_bytes(&session.receive().await?)?)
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
    let mut session = PeerSession::accept(link, &identity, Some(expected_peer)).await?;
    report_session(&session)?;
    match recv_message(&mut session).await? {
        Message::Text(text) => {
            println!("TEXT received bytes={}", text.len());
            send_message(&mut session, &Message::TextAck).await?;
        }
        _ => bail!("expected text message"),
    }
    let (name, size, expected_hash) = match recv_message(&mut session).await? {
        Message::FileOffer { name, size, blake3 } => (name, size, blake3),
        _ => bail!("expected file offer"),
    };
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        bail!("remote file name is invalid");
    }
    send_message(&mut session, &Message::FileAccept).await?;
    tokio::fs::create_dir_all(&args[7]).await?;
    let path = unique_path(Path::new(&args[7]), &name);
    let mut file = File::create(&path).await?;
    let mut remaining = size;
    let mut hasher = blake3::Hasher::new();
    while remaining > 0 {
        let chunk = match recv_message(&mut session).await? {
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
        &mut session,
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
    let mut session = PeerSession::initiate(link, &identity, expected_peer).await?;
    report_session(&session)?;
    send_message(&mut session, &Message::Text(args[9].clone())).await?;
    if !matches!(recv_message(&mut session).await?, Message::TextAck) {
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
        &mut session,
        &Message::FileOffer {
            name: name.clone(),
            size: data.len() as u64,
            blake3: hash.clone(),
        },
    )
    .await?;
    if !matches!(recv_message(&mut session).await?, Message::FileAccept) {
        bail!("peer did not accept file");
    }
    for chunk in data.chunks(1_024) {
        send_message(&mut session, &Message::FileChunk(chunk.to_vec())).await?;
    }
    match recv_message(&mut session).await? {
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
