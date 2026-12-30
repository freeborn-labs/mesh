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
use tokio::sync::{Mutex, Notify, mpsc};
use tracing::{debug, warn};
use weave_proto::{Frame, MessageType};
use weave_transport::{Link, QuicTransport, Transport};

const MAX_RELAY_SLOTS: usize = 1024;
const SLOT_QUEUE_DEPTH: usize = 64;
type SlotPeers = Vec<(u64, mpsc::Sender<(Vec<u8>, bool)>)>;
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
        .ok()
        .map(String::into_bytes);
    if token.as_ref().is_some_and(|token| token.len() < 32) {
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
    token: Option<Vec<u8>>,
) -> anyhow::Result<()> {
    let mut bind = Frame::decode(&link.recv_reliable_frame().await?)?;
    match (&token, bind.header.message_type) {
        (Some(expected), MessageType::RelayAuth)
            if bind.payload.len() == expected.len()
                && bind.payload.ct_eq(expected).unwrap_u8() == 1 =>
        {
            bind = Frame::decode(&link.recv_reliable_frame().await?)?;
        }
        (None, MessageType::RelayBind) => {}
        _ => bail!("relay authentication failed"),
    }
    if bind.header.message_type != MessageType::RelayBind || !bind.payload.is_empty() {
        bail!("relay bind frame is invalid");
    }
    let slot = bind.header.routing_id;
    let (peer_id, mut incoming) = hub.register(slot).await?;
    // A bound peer must wait for the acknowledgement before sending data.
    let paired = tokio::select! {
        _ = link.recv_reliable_frame()=>false,
        _ = hub.wait_for_pair(slot)=>true,
        _ = tokio::time::sleep(std::time::Duration::from_secs(9))=>false,
    };
    if !paired {
        hub.unregister(slot, peer_id).await;
        bail!("relay bind ended before the pair was ready");
    }
    let acknowledgement = Frame::new(MessageType::RelayBind, slot, 0, Vec::new()).encode()?;
    if let Err(error) = link.send_reliable_frame(&acknowledgement).await {
        hub.unregister(slot, peer_id).await;
        return Err(error.into());
    }

    // Keep partial length-prefixed reads alive across other select branches.
    let mut stream = link.recv_reliable_frame();
    let result = loop {
        tokio::select! {
            frame = &mut stream => {
                stream = link.recv_reliable_frame();
                let frame = match frame {
                    Ok(frame) => frame,
                    Err(error) => break Err(error.into()),
                };
                if let Err(error) = forward_received(&hub, slot, peer_id, frame, true).await {
                    break Err(error);
                }
            }
            frame = link.recv_frame() => {
                let frame = match frame {
                    Ok(frame) => frame,
                    Err(error) => break Err(error.into()),
                };
                if let Err(error) = forward_received(&hub, slot, peer_id, frame, false).await {
                    break Err(error);
                }
            }
            frame = incoming.recv() => match frame {
                Some((frame, reliable)) => if let Err(error) = if reliable {
                    link.send_reliable_frame(&frame).await
                } else {
                    link.send_frame(&frame).await
                } {
                    break Err(error.into());
                },
                None => break Ok(()),
            }
        }
    };
    hub.unregister(slot, peer_id).await;
    result
}

async fn forward_received(
    hub: &RelayHub,
    slot: [u8; 8],
    peer_id: u64,
    bytes: Vec<u8>,
    reliable: bool,
) -> anyhow::Result<()> {
    let frame = Frame::decode(&bytes)?;
    if frame.header.message_type == MessageType::RelayForward && frame.header.routing_id == slot {
        hub.forward(slot, peer_id, bytes, reliable).await;
    }
    Ok(())
}

#[derive(Default)]
struct RelayHub {
    slots: Mutex<RelaySlots>,
    next_peer: AtomicU64,
    peer_joined: Notify,
}

impl RelayHub {
    async fn register(
        &self,
        slot: [u8; 8],
    ) -> anyhow::Result<(u64, mpsc::Receiver<(Vec<u8>, bool)>)> {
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
        peers.push((peer_id, sender));
        self.peer_joined.notify_waiters();
        Ok((peer_id, receiver))
    }

    async fn wait_for_pair(&self, slot: [u8; 8]) {
        loop {
            let notified = self.peer_joined.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self
                .slots
                .lock()
                .await
                .get(&slot)
                .is_some_and(|peers| peers.len() == 2)
            {
                return;
            }
            notified.await;
        }
    }

    async fn forward(&self, slot: [u8; 8], from: u64, frame: Vec<u8>, reliable: bool) {
        let target = {
            let slots = self.slots.lock().await;
            let Some(peers) = slots.get(&slot) else {
                return;
            };
            if !peers.iter().any(|(id, _)| *id == from) {
                return;
            }
            peers
                .iter()
                .find(|(id, _)| *id != from)
                .map(|(_, tx)| tx.clone())
        };
        if let Some(tx) = target {
            if reliable {
                if !matches!(
                    tokio::time::timeout(std::time::Duration::from_secs(5), tx.send((frame, true)))
                        .await,
                    Ok(Ok(()))
                ) {
                    self.unregister(slot, from).await;
                }
            } else {
                let _ = tx.try_send((frame, false));
            }
        }
    }

    async fn unregister(&self, slot: [u8; 8], peer_id: u64) {
        let mut slots = self.slots.lock().await;
        // Both ends must repeat Noise authentication before reusing the slot.
        if slots
            .get(&slot)
            .is_some_and(|peers| peers.iter().any(|(id, _)| *id == peer_id))
        {
            slots.remove(&slot);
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
    use weave_crypto::Identity;
    use weave_transport::{PeerSession, Transport};

    #[tokio::test]
    async fn relay_hub_forwards_only_between_the_two_registered_peers() -> anyhow::Result<()> {
        let hub = RelayHub::default();
        let slot = [7; 8];
        let (first_id, mut first_receiver) = hub.register(slot).await?;
        let (second_id, mut second_receiver) = hub.register(slot).await?;
        assert!(hub.register(slot).await.is_err());
        let frame = Frame::new(MessageType::RelayForward, slot, 0, vec![1, 2, 3]).encode()?;
        hub.forward(slot, first_id, frame.clone(), true).await;
        assert_eq!(second_receiver.try_recv()?, (frame, true));
        assert!(first_receiver.try_recv().is_err());
        hub.unregister(slot, first_id).await;
        hub.unregister(slot, second_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn first_peer_waits_for_pair_before_relay_is_ready() -> anyhow::Result<()> {
        let hub = Arc::new(RelayHub::default());
        let slot = [8; 8];
        let _first = hub.register(slot).await?;
        let waiting_hub = Arc::clone(&hub);
        let waiting = tokio::spawn(async move { waiting_hub.wait_for_pair(slot).await });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        let _second = hub.register(slot).await?;
        tokio::time::timeout(std::time::Duration::from_secs(1), waiting).await??;
        Ok(())
    }

    #[tokio::test]
    async fn reconnect_isolates_old_slot_and_preserves_stream_order() -> anyhow::Result<()> {
        let hub = Arc::new(RelayHub::default());
        let slot = [4; 8];
        let (old, _) = hub.register(slot).await?;
        let (_, mut other) = hub.register(slot).await?;
        hub.unregister(slot, old).await;
        assert!(other.recv().await.is_none());
        let (fresh, _rx) = hub.register(slot).await?;
        let (_, mut rx) = hub.register(slot).await?;
        hub.unregister(slot, old).await;
        hub.forward(slot, old, vec![255], true).await;
        for i in 0..SLOT_QUEUE_DEPTH {
            hub.forward(slot, fresh, vec![i as u8], true).await;
        }
        let sender = tokio::spawn(async move { hub.forward(slot, fresh, vec![99], true).await });
        tokio::task::yield_now().await;
        assert!(!sender.is_finished());
        for i in 0..SLOT_QUEUE_DEPTH {
            assert_eq!(rx.recv().await, Some((vec![i as u8], true)));
        }
        sender.await?;
        assert_eq!(rx.recv().await, Some((vec![99], true)));
        Ok(())
    }

    #[test]
    fn public_relay_listeners_are_refused() {
        assert!(!is_private_or_local("8.8.8.8".parse().expect("valid IP")));
        assert!(is_private_or_local("127.0.0.1".parse().expect("valid IP")));
    }

    #[tokio::test]
    async fn quic_relay_authenticates_and_forwards_opaque_frames() -> anyhow::Result<()> {
        relay_noise_roundtrip(Some(b"0123456789abcdef0123456789abcdef")).await
    }

    #[tokio::test]
    async fn quic_relay_self_hosting_needs_no_token() -> anyhow::Result<()> {
        relay_noise_roundtrip(None).await
    }

    async fn relay_noise_roundtrip(token: Option<&[u8]>) -> anyhow::Result<()> {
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
        let token = token.map(<[u8]>::to_vec);
        let server_task = {
            let server = Arc::clone(&server);
            let hub = Arc::clone(&hub);
            let token = token.clone();
            tokio::spawn(async move {
                loop {
                    let link = server.accept().await?;
                    assert_eq!(
                        link.negotiated_key_exchange_group().await,
                        Some(rustls::NamedGroup::X25519MLKEM768)
                    );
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
        let client = Arc::new(QuicTransport::relay_client(
            "127.0.0.1:0".parse()?,
            roots,
            "localhost",
        )?);
        let abandoned_client = Arc::clone(&client);
        let abandoned_token = token.clone();
        let abandoned = tokio::spawn(async move {
            abandoned_client
                .connect_relay(address, [9; 8], abandoned_token.as_deref())
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !hub.slots.lock().await.contains_key(&[9; 8]) {
                tokio::task::yield_now().await;
            }
            abandoned.abort();
            let _ = abandoned.await;
            while hub.slots.lock().await.contains_key(&[9; 8]) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .context("abandoned relay bind did not release its slot")?;
        let first_client = Arc::clone(&client);
        let first_token = token.clone();
        let first_task = tokio::spawn(async move {
            let link = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                first_client.connect_relay(address, [9; 8], first_token.as_deref()),
            )
            .await
            .context("first QUIC relay connect timed out")??;
            Ok::<_, anyhow::Error>(link)
        });
        let slot = [9; 8];
        let second = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            client.connect_relay(address, slot, token.as_deref()),
        )
        .await
        .context("second QUIC relay connect timed out")??;
        let first = first_task.await??;
        for link in [&first, &second] {
            assert_eq!(
                link.negotiated_key_exchange_group().await,
                Some(rustls::NamedGroup::X25519MLKEM768)
            );
        }
        let initiator = Arc::new(Identity::from_seed([41; 32]));
        let responder = Arc::new(Identity::from_seed([42; 32]));
        let responder_expected = initiator.peer_id();
        let responder_peer_id = responder.peer_id();
        let responder_task = tokio::spawn(async move {
            let session = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                PeerSession::accept(second, &responder, Some(responder_expected)),
            )
            .await
            .context("Noise responder handshake timed out")??;
            let plaintext = session.receive().await?;
            session.send(b"authenticated peer acknowledgement").await?;
            let confirm = session.receive().await?;
            anyhow::ensure!(confirm == b"authenticated peer completion");
            Ok::<_, anyhow::Error>((session.peer_id(), plaintext))
        });
        let session = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            PeerSession::initiate(first, &initiator, responder_peer_id),
        )
        .await
        .context("Noise initiator handshake timed out")??;
        session.send(b"authenticated peer payload").await?;
        let acknowledgement =
            tokio::time::timeout(std::time::Duration::from_secs(5), session.receive())
                .await
                .context("Noise payload acknowledgement timed out")??;
        assert_eq!(acknowledgement, b"authenticated peer acknowledgement");
        session.send(b"authenticated peer completion").await?;
        let (peer_id, plaintext) = responder_task.await??;
        assert_eq!(peer_id, initiator.peer_id());
        assert_eq!(plaintext, b"authenticated peer payload");
        server_task.abort();
        Ok(())
    }
}
