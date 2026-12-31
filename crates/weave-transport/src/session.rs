use anyhow::{Context, Result, bail};
use weave_crypto::{Identity, NoiseHandshake, NoiseSession};
use weave_proto::{ControlPacket, Frame, MAX_DATA_FRAME, MessageType, PeerId};

use crate::Link;

pub struct PeerSession {
    link: Box<dyn Link>,
    noise: tokio::sync::Mutex<NoiseSession>,
    peer_id: PeerId,
    route_id: [u8; 8],
    negotiated_group: Option<rustls::NamedGroup>,
}

impl PeerSession {
    pub async fn initiate(
        link: Box<dyn Link>,
        identity: &Identity,
        expected_peer: PeerId,
    ) -> Result<Self> {
        let negotiated_group = link.negotiated_key_exchange_group().await;
        let route_id = rand::random();
        let mut handshake = NoiseHandshake::initiator(identity)?;
        let mut output = [0; 512];
        let size = handshake.write_message(&[], &mut output)?;
        send_frame(
            link.as_ref(),
            MessageType::HandshakeInit,
            route_id,
            &output[..size],
        )
        .await?;

        let response = receive_frame(link.as_ref(), MessageType::HandshakeResp).await?;
        if response.header.routing_id != route_id {
            bail!("peer changed the ephemeral routing ID");
        }
        let mut plaintext = [0; 512];
        let size = handshake.read_message(&response.payload, &mut plaintext)?;
        verify_identity(&handshake, &plaintext[..size], Some(expected_peer))?;
        let proof = identity_proof(identity)?;
        let size = handshake.write_message(&proof, &mut output)?;
        send_frame(
            link.as_ref(),
            MessageType::HandshakeInit,
            route_id,
            &output[..size],
        )
        .await?;

        Ok(Self {
            link,
            noise: tokio::sync::Mutex::new(handshake.into_session()?),
            peer_id: expected_peer,
            route_id,
            negotiated_group,
        })
    }

    pub async fn accept(
        link: Box<dyn Link>,
        identity: &Identity,
        expected_peer: Option<PeerId>,
    ) -> Result<Self> {
        let negotiated_group = link.negotiated_key_exchange_group().await;
        let first = receive_frame(link.as_ref(), MessageType::HandshakeInit).await?;
        let route_id = first.header.routing_id;
        let mut handshake = NoiseHandshake::responder(identity)?;
        let mut plaintext = [0; 512];
        handshake.read_message(&first.payload, &mut plaintext)?;

        let proof = identity_proof(identity)?;
        let mut output = [0; 512];
        let size = handshake.write_message(&proof, &mut output)?;
        send_frame(
            link.as_ref(),
            MessageType::HandshakeResp,
            route_id,
            &output[..size],
        )
        .await?;

        let third = receive_frame(link.as_ref(), MessageType::HandshakeInit).await?;
        if third.header.routing_id != route_id {
            bail!("peer changed the ephemeral routing ID");
        }
        let size = handshake.read_message(&third.payload, &mut plaintext)?;
        let peer_id = verified_peer_id(&handshake, &plaintext[..size], expected_peer)?;

        Ok(Self {
            link,
            noise: tokio::sync::Mutex::new(handshake.into_session()?),
            peer_id,
            route_id,
            negotiated_group,
        })
    }

    pub fn peer_id(&self) -> PeerId {
        self.peer_id
    }

    pub fn negotiated_group(&self) -> Option<rustls::NamedGroup> {
        self.negotiated_group
    }

    pub fn transport_kind(&self) -> crate::TransportKind {
        self.link.kind()
    }

    pub async fn send(&self, plaintext: &[u8]) -> Result<()> {
        let frame = self.encrypt_data(plaintext).await?;
        self.link
            .send_reliable_frame(&frame)
            .await
            .context("sending encrypted reliable data")
    }

    pub async fn send_packet(&self, packet: &[u8]) -> Result<()> {
        let frame = self.encrypt_data(packet).await?;
        self.link
            .send_reliable_frame(&frame)
            .await
            .context("sending encrypted packet")
    }

    async fn encrypt_data(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        if plaintext.len() + 16 + weave_proto::HEADER_LEN > MAX_DATA_FRAME {
            bail!("encrypted payload exceeds the Weave data frame limit");
        }
        let mut ciphertext = vec![0; plaintext.len() + 16];
        let size = self
            .noise
            .lock()
            .await
            .encrypt(plaintext, &mut ciphertext)?;
        ciphertext.truncate(size);
        Ok(Frame::new(MessageType::Data, self.route_id, 0, ciphertext).encode()?)
    }

    pub async fn receive(&self) -> Result<Vec<u8>> {
        let bytes = self.link.recv_reliable_frame().await?;
        self.decrypt_data(&bytes).await
    }

    pub async fn receive_any(&self) -> Result<Vec<u8>> {
        self.receive().await
    }

    async fn decrypt_data(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        let frame = Frame::decode(bytes)?;
        if frame.header.message_type != MessageType::Data {
            bail!("received unexpected Weave data type");
        }
        if frame.header.routing_id != self.route_id {
            bail!("peer changed the ephemeral routing ID");
        }
        let mut plaintext = vec![0; frame.payload.len()];
        let size = self
            .noise
            .lock()
            .await
            .decrypt(&frame.payload, &mut plaintext)?;
        plaintext.truncate(size);
        Ok(plaintext)
    }
}

fn identity_proof(identity: &Identity) -> Result<Vec<u8>> {
    Ok(weave_proto::encode_control(
        &ControlPacket::IdentityProof {
            peer: identity.peer_id(),
            static_key: identity.x25519_public_key(),
            signature: identity.sign_static_key_binding().to_vec(),
        },
    )?)
}

fn verified_peer_id(
    handshake: &NoiseHandshake,
    payload: &[u8],
    expected_peer: Option<PeerId>,
) -> Result<PeerId> {
    let ControlPacket::IdentityProof {
        peer,
        static_key,
        signature,
    } = weave_proto::decode_control(payload).context("decoding peer identity proof")?
    else {
        bail!("peer did not send an identity proof");
    };
    if expected_peer.is_some_and(|expected| peer != expected) {
        bail!("peer identity does not match the paired PeerId");
    }
    if handshake.remote_static() != Some(static_key) {
        bail!("Noise static key does not match the identity proof");
    }
    Identity::verify_static_key_binding(peer, static_key, &signature)?;
    Ok(peer)
}

fn verify_identity(
    handshake: &NoiseHandshake,
    payload: &[u8],
    expected_peer: Option<PeerId>,
) -> Result<()> {
    verified_peer_id(handshake, payload, expected_peer).map(|_| ())
}

async fn send_frame(
    link: &dyn Link,
    message_type: MessageType,
    route_id: [u8; 8],
    payload: &[u8],
) -> Result<()> {
    let frame = Frame::new(message_type, route_id, 0, payload.to_vec()).encode()?;
    link.send_reliable_frame(&frame)
        .await
        .context("sending Weave frame")
}

async fn receive_frame(link: &dyn Link, expected: MessageType) -> Result<Frame> {
    let frame = Frame::decode(
        &link
            .recv_reliable_frame()
            .await
            .context("receiving Weave frame")?,
    )?;
    if frame.header.message_type != expected {
        bail!("received unexpected Weave frame type");
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use tokio::sync::mpsc;

    struct MemoryLink {
        sender: mpsc::UnboundedSender<Vec<u8>>,
        receiver: tokio::sync::Mutex<mpsc::UnboundedReceiver<Vec<u8>>>,
    }

    fn memory_pair() -> (Box<dyn Link>, Box<dyn Link>) {
        let (a_to_b_tx, a_to_b_rx) = mpsc::unbounded_channel();
        let (b_to_a_tx, b_to_a_rx) = mpsc::unbounded_channel();
        let a = MemoryLink {
            sender: a_to_b_tx,
            receiver: tokio::sync::Mutex::new(b_to_a_rx),
        };
        let b = MemoryLink {
            sender: b_to_a_tx,
            receiver: tokio::sync::Mutex::new(a_to_b_rx),
        };
        (Box::new(a), Box::new(b))
    }

    #[async_trait]
    impl Link for MemoryLink {
        fn kind(&self) -> crate::TransportKind {
            crate::TransportKind::TlsTcp
        }

        async fn negotiated_key_exchange_group(&self) -> Option<rustls::NamedGroup> {
            Some(rustls::NamedGroup::X25519MLKEM768)
        }

        async fn send_frame(&self, frame: &[u8]) -> std::result::Result<(), crate::TransportError> {
            self.sender
                .send(frame.to_vec())
                .map_err(|error| crate::TransportError::Tls(error.to_string()))
        }

        async fn recv_frame(&self) -> std::result::Result<Vec<u8>, crate::TransportError> {
            self.receiver
                .lock()
                .await
                .recv()
                .await
                .ok_or(crate::TransportError::Unavailable)
        }
    }

    #[tokio::test]
    async fn peer_session_authenticates_and_encrypts_both_directions() -> Result<()> {
        let initiator_identity = Identity::from_seed([31; 32]);
        let responder_identity = Identity::from_seed([32; 32]);
        let (initiator_link, responder_link) = memory_pair();
        let (initiator, responder) = tokio::join!(
            PeerSession::initiate(
                initiator_link,
                &initiator_identity,
                responder_identity.peer_id(),
            ),
            PeerSession::accept(responder_link, &responder_identity, None),
        );
        let initiator = initiator?;
        let responder = responder?;
        assert_eq!(initiator.peer_id(), responder_identity.peer_id());
        assert_eq!(responder.peer_id(), initiator_identity.peer_id());
        assert_eq!(
            initiator.negotiated_group(),
            Some(rustls::NamedGroup::X25519MLKEM768)
        );

        initiator.send(b"encrypted request").await?;
        assert_eq!(responder.receive().await?, b"encrypted request");
        responder.send(b"encrypted response").await?;
        assert_eq!(initiator.receive().await?, b"encrypted response");
        initiator.send_packet(b"encrypted IP packet").await?;
        assert_eq!(responder.receive_any().await?, b"encrypted IP packet");
        Ok(())
    }

    async fn paired_sessions() -> Result<(PeerSession, PeerSession)> {
        let a = Identity::from_seed([61; 32]);
        let b = Identity::from_seed([62; 32]);
        let (left, right) = memory_pair();
        let (tx, rx) = tokio::join!(
            PeerSession::initiate(left, &a, b.peer_id()),
            PeerSession::accept(right, &b, Some(a.peer_id()))
        );
        Ok((tx?, rx?))
    }

    #[tokio::test]
    async fn ordered_session_rejects_replay_and_reordering_without_consuming_next_frame()
    -> Result<()> {
        let (tx, rx) = paired_sessions().await?;
        let first = tx.encrypt_data(b"first").await?;
        let second = tx.encrypt_data(b"second").await?;
        assert!(rx.decrypt_data(&second).await.is_err());
        assert_eq!(rx.decrypt_data(&first).await?, b"first");
        assert!(rx.decrypt_data(&first).await.is_err());
        assert_eq!(rx.decrypt_data(&second).await?, b"second");
        Ok(())
    }

    #[tokio::test]
    async fn prior_session_ciphertext_fails_even_with_current_route() -> Result<()> {
        let (old, _) = paired_sessions().await?;
        let mut frame = Frame::decode(&old.encrypt_data(b"previous").await?)?;
        let (tx, rx) = paired_sessions().await?;
        frame.header.routing_id = rx.route_id;
        assert!(rx.decrypt_data(&frame.encode()?).await.is_err());
        let current = tx.encrypt_data(b"current").await?;
        assert_eq!(rx.decrypt_data(&current).await?, b"current");
        Ok(())
    }

    #[tokio::test]
    async fn peer_session_rejects_a_non_paired_identity() {
        let initiator_identity = Identity::from_seed([51; 32]);
        let responder_identity = Identity::from_seed([52; 32]);
        let wrong_identity = Identity::from_seed([53; 32]);
        let (initiator_link, responder_link) = memory_pair();
        let (initiator, responder) = tokio::join!(
            PeerSession::initiate(
                initiator_link,
                &initiator_identity,
                responder_identity.peer_id(),
            ),
            PeerSession::accept(
                responder_link,
                &responder_identity,
                Some(wrong_identity.peer_id()),
            ),
        );
        assert!(initiator.is_ok());
        assert!(responder.is_err());
    }
}
