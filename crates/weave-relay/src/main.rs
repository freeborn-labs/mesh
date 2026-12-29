use anyhow::{Context, bail};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::{
    collections::HashMap,
    fs::File,
    io::BufReader,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use subtle::ConstantTimeEq;
use tokio::sync::{Mutex, mpsc};
use tracing::{debug, warn};
use weave_proto::{Frame, MessageType};
use weave_transport::{Link, QuicTransport, Transport};

const MAX_RELAY_SLOTS: usize = 1024;
const SLOT_QUEUE_DEPTH: usize = 64;
type SlotPeers = Vec<(u64, mpsc::Sender<Vec<u8>>)>;
type RelaySlots = HashMap<[u8; 8], SlotPeers>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let address: SocketAddr = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("WEAVE_RELAY_LISTEN").ok())
        .unwrap_or_else(|| "127.0.0.1:4433".to_owned())
        .parse()?;
    if !is_private_or_local(address.ip()) {
        bail!("public relay listeners are disabled in this proof of concept");
    }

    let token = std::env::var("WEAVE_RELAY_TOKEN")
        .context("WEAVE_RELAY_TOKEN must contain at least 32 bytes")?
        .into_bytes();
    if token.len() < 32 {
        bail!("WEAVE_RELAY_TOKEN must contain at least 32 bytes");
    }
    let certificates = read_certificates(
        &std::env::var("WEAVE_RELAY_CERT").context("WEAVE_RELAY_CERT is required")?,
    )?;
    let key = read_private_key(
        &std::env::var("WEAVE_RELAY_KEY").context("WEAVE_RELAY_KEY is required")?,
    )?;
    let transport = Arc::new(QuicTransport::server(address, certificates, key)?);
    let hub = Arc::new(RelayHub::default());
    eprintln!("weave_relay_ready; transport=quic; listener={address}; slots=ram-only");

    loop {
        let link = match transport.accept().await {
            Ok(link) => link,
            Err(error) => {
                warn!(error = %error, "relay connection failed");
                continue;
            }
        };
        let hub = Arc::clone(&hub);
        let token = token.clone();
        tokio::spawn(async move {
            if let Err(error) = handle_peer(link, hub, token).await {
                debug!(error = %error, "relay peer session ended");
            }
        });
    }
}

async fn handle_peer(
    link: Box<dyn Link>,
    hub: Arc<RelayHub>,
    token: Vec<u8>,
) -> anyhow::Result<()> {
    let auth = Frame::decode(&link.recv_reliable_frame().await?)?;
    if auth.header.message_type != MessageType::RelayAuth
        || auth.payload.len() != token.len()
        || auth.payload.ct_eq(&token).unwrap_u8() != 1
    {
        bail!("relay authentication failed");
    }
    let bind = Frame::decode(&link.recv_reliable_frame().await?)?;
    if bind.header.message_type != MessageType::RelayBind || !bind.payload.is_empty() {
        bail!("relay bind frame is invalid");
    }
    let slot = bind.header.routing_id;
    let (peer_id, mut incoming) = hub.register(slot).await?;
    let acknowledgement = Frame::new(MessageType::RelayBind, slot, 0, Vec::new()).encode()?;
    if let Err(error) = link.send_reliable_frame(&acknowledgement).await {
        hub.unregister(slot, peer_id).await;
        return Err(error.into());
    }

    let result = loop {
        tokio::select! {
            frame = link.recv_frame() => {
                let frame = match frame {
                    Ok(frame) => frame,
                    Err(error) => break Err(error.into()),
                };
                let parsed = match Frame::decode(&frame) {
                    Ok(frame) => frame,
                    Err(error) => break Err(error.into()),
                };
                if parsed.header.message_type == MessageType::RelayForward
                    && parsed.header.routing_id == slot
                {
                    hub.forward(slot, peer_id, frame).await;
                }
            }
            frame = incoming.recv() => match frame {
                Some(frame) => if let Err(error) = link.send_frame(&frame).await {
                    break Err(error.into());
                },
                None => break Ok(()),
            }
        }
    };
    hub.unregister(slot, peer_id).await;
    result
}

#[derive(Default)]
struct RelayHub {
    slots: Mutex<RelaySlots>,
    next_peer: AtomicU64,
}

impl RelayHub {
    async fn register(&self, slot: [u8; 8]) -> anyhow::Result<(u64, mpsc::Receiver<Vec<u8>>)> {
        let mut slots = self.slots.lock().await;
        if !slots.contains_key(&slot) && slots.len() >= MAX_RELAY_SLOTS {
            bail!("relay slot capacity is full");
        }
        let peers = slots.entry(slot).or_default();
        if peers.len() >= 2 {
            bail!("relay slot already has two peers");
        }
        let peer_id = self.next_peer.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::channel(SLOT_QUEUE_DEPTH);
        peers.push((peer_id, sender.clone()));
        Ok((peer_id, receiver))
    }

    async fn forward(&self, slot: [u8; 8], from: u64, frame: Vec<u8>) {
        let slots = self.slots.lock().await;
        if let Some(peers) = slots.get(&slot) {
            for (peer_id, sender) in peers {
                if *peer_id != from {
                    let _ = sender.try_send(frame.clone());
                }
            }
        }
    }

    async fn unregister(&self, slot: [u8; 8], peer_id: u64) {
        let mut slots = self.slots.lock().await;
        if let Some(peers) = slots.get_mut(&slot) {
            peers.retain(|(candidate, _)| *candidate != peer_id);
            if peers.is_empty() {
                slots.remove(&slot);
            }
        }
    }
}

fn read_certificates(path: &str) -> anyhow::Result<Vec<CertificateDer<'static>>> {
    let file =
        File::open(path).with_context(|| format!("could not open certificate file {path}"))?;
    rustls_pemfile::certs(&mut BufReader::new(file))
        .collect::<Result<Vec<_>, _>>()
        .context("could not parse relay certificates")
}

fn read_private_key(path: &str) -> anyhow::Result<PrivateKeyDer<'static>> {
    let file =
        File::open(path).with_context(|| format!("could not open private key file {path}"))?;
    rustls_pemfile::private_key(&mut BufReader::new(file))
        .context("could not parse relay private key")?
        .context("relay private key file is empty")
}

fn is_private_or_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            address.is_loopback() || address.is_private() || address.is_link_local()
        }
        IpAddr::V6(address) => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Cursor, net::UdpSocket};
    use weave_crypto::{Identity, NoiseHandshake};
    use weave_transport::Transport;

    fn test_noise_pair() -> anyhow::Result<(weave_crypto::NoiseSession, weave_crypto::NoiseSession)>
    {
        let initiator = Identity::from_seed([41; 32]);
        let responder = Identity::from_seed([42; 32]);
        let mut left = NoiseHandshake::initiator(&initiator)?;
        let mut right = NoiseHandshake::responder(&responder)?;
        let mut first = [0; 512];
        let first_len = left.write_message(b"", &mut first)?;
        let mut scratch = [0; 512];
        right.read_message(&first[..first_len], &mut scratch)?;
        let mut second = [0; 512];
        let second_len = right.write_message(b"", &mut second)?;
        left.read_message(&second[..second_len], &mut scratch)?;
        let mut third = [0; 512];
        let third_len = left.write_message(b"", &mut third)?;
        right.read_message(&third[..third_len], &mut scratch)?;
        Ok((left.into_session()?, right.into_session()?))
    }

    #[tokio::test]
    async fn relay_hub_forwards_only_between_the_two_registered_peers() -> anyhow::Result<()> {
        let hub = RelayHub::default();
        let slot = [7; 8];
        let (first_id, mut first_receiver) = hub.register(slot).await?;
        let (second_id, mut second_receiver) = hub.register(slot).await?;
        assert!(hub.register(slot).await.is_err());
        let frame = Frame::new(MessageType::RelayForward, slot, 0, vec![1, 2, 3]).encode()?;
        hub.forward(slot, first_id, frame.clone()).await;
        assert_eq!(second_receiver.try_recv()?, frame);
        assert!(first_receiver.try_recv().is_err());
        hub.unregister(slot, first_id).await;
        hub.unregister(slot, second_id).await;
        Ok(())
    }

    #[test]
    fn public_relay_listeners_are_refused() {
        assert!(!is_private_or_local("8.8.8.8".parse().expect("valid IP")));
        assert!(is_private_or_local("127.0.0.1".parse().expect("valid IP")));
    }

    #[tokio::test]
    async fn quic_relay_authenticates_and_forwards_opaque_frames() -> anyhow::Result<()> {
        let certs = rustls_pemfile::certs(&mut Cursor::new(include_bytes!(
            "../../weave-transport/tests/fixtures/test-cert.pem"
        )))
        .collect::<Result<Vec<_>, _>>()?;
        let key = rustls_pemfile::private_key(&mut Cursor::new(include_bytes!(
            "../../weave-transport/tests/fixtures/test-key.pem"
        )))?
        .context("test key is missing")?;
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        let address = socket.local_addr()?;
        drop(socket);
        let server = Arc::new(QuicTransport::server(address, certs.clone(), key)?);
        let hub = Arc::new(RelayHub::default());
        let token = b"0123456789abcdef0123456789abcdef".to_vec();
        let server_task = {
            let server = Arc::clone(&server);
            let hub = Arc::clone(&hub);
            let token = token.clone();
            tokio::spawn(async move {
                loop {
                    let link = server.accept().await?;
                    let hub = Arc::clone(&hub);
                    let token = token.clone();
                    tokio::spawn(async move { handle_peer(link, hub, token).await });
                }
                #[allow(unreachable_code)]
                Ok::<(), anyhow::Error>(())
            })
        };
        let mut roots = rustls::RootCertStore::empty();
        roots.add(certs[0].clone())?;
        let client = QuicTransport::client("127.0.0.1:0".parse()?, roots, "localhost")?;
        let first =
            tokio::time::timeout(std::time::Duration::from_secs(5), client.connect(address))
                .await
                .context("first QUIC connect timed out")??;
        let slot = [9; 8];
        first
            .send_reliable_frame(
                &Frame::new(MessageType::RelayAuth, [0; 8], 0, token.clone()).encode()?,
            )
            .await?;
        first
            .send_reliable_frame(&Frame::new(MessageType::RelayBind, slot, 0, Vec::new()).encode()?)
            .await?;
        let acknowledgement = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            first.recv_reliable_frame(),
        )
        .await
        .context("first relay bind acknowledgement timed out")??;
        assert_eq!(
            Frame::decode(&acknowledgement)?.header.message_type,
            MessageType::RelayBind
        );
        let second =
            tokio::time::timeout(std::time::Duration::from_secs(5), client.connect(address))
                .await
                .context("second QUIC connect timed out")??;
        second
            .send_reliable_frame(&Frame::new(MessageType::RelayAuth, [0; 8], 0, token).encode()?)
            .await?;
        second
            .send_reliable_frame(&Frame::new(MessageType::RelayBind, slot, 0, Vec::new()).encode()?)
            .await?;
        let acknowledgement = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            second.recv_reliable_frame(),
        )
        .await
        .context("second relay bind acknowledgement timed out")??;
        assert_eq!(
            Frame::decode(&acknowledgement)?.header.message_type,
            MessageType::RelayBind
        );
        let (mut sender, mut receiver) = test_noise_pair()?;
        let plaintext = b"authenticated peer payload";
        let mut ciphertext = vec![0; plaintext.len() + 16];
        let ciphertext_len = sender.encrypt(plaintext, &mut ciphertext)?;
        ciphertext.truncate(ciphertext_len);
        let packet = Frame::new(MessageType::RelayForward, slot, 0, ciphertext).encode()?;
        first.send_frame(&packet).await?;
        let relayed = tokio::time::timeout(std::time::Duration::from_secs(5), second.recv_frame())
            .await
            .context("relayed frame timed out")??;
        let relayed = Frame::decode(&relayed)?;
        assert_eq!(relayed.header.message_type, MessageType::RelayForward);
        let mut decrypted = vec![0; relayed.payload.len()];
        let plaintext_len = receiver.decrypt(&relayed.payload, &mut decrypted)?;
        decrypted.truncate(plaintext_len);
        assert_eq!(decrypted, plaintext);
        server_task.abort();
        Ok(())
    }
}
