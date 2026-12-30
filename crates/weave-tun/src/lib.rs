use std::io;
use std::sync::Arc;
use thiserror::Error;
use tokio::sync::Mutex;
use tun_rs::{AsyncDevice, DeviceBuilder};
use weave_crypto::{CryptoError, NoiseSession};
use weave_proto::{Frame, FrameError, MessageType};
use weave_transport::{Link, TransportError, TransportKind};

pub use tun_rs::AsyncDevice as TunDevice;

pub const TCP_FALLBACK_MTU: u16 = 1_280;
pub const QUIC_MTU: u16 = 1_400;

pub fn mtu_for_transport(kind: TransportKind) -> u16 {
    match kind {
        TransportKind::TlsTcp => TCP_FALLBACK_MTU,
        TransportKind::Quic => QUIC_MTU,
    }
}

pub fn create_device(
    name: &str,
    address: &str,
    prefix_len: u8,
    kind: TransportKind,
) -> io::Result<AsyncDevice> {
    let builder = DeviceBuilder::new().name(name);
    match address
        .parse::<std::net::IpAddr>()
        .map_err(io::Error::other)?
    {
        std::net::IpAddr::V4(ip) => builder.ipv4(ip, prefix_len, None),
        std::net::IpAddr::V6(ip) => builder.ipv6(ip, prefix_len),
    }
    .mtu(mtu_for_transport(kind))
    .build_async()
}

#[derive(Debug, Error)]
pub enum RouteError {
    #[error("packet is larger than the active TUN MTU")]
    PacketTooLarge,
    #[error("received frame is not a Weave data frame")]
    NotData,
    #[error("received frame belongs to a different ephemeral route")]
    WrongRoute,
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}

#[derive(Debug, Error)]
pub enum TunnelError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Route(#[from] RouteError),
    #[error(transparent)]
    Transport(#[from] TransportError),
}

pub struct PacketRouter {
    session: Mutex<NoiseSession>,
    routing_id: [u8; 8],
    mtu: u16,
}

pub async fn run_packet_loop(
    device: Arc<AsyncDevice>,
    link: Arc<dyn Link>,
    router: Arc<PacketRouter>,
) -> Result<(), TunnelError> {
    let mut packet = vec![0; router.mtu as usize];
    loop {
        tokio::select! {
            received = device.recv(&mut packet) => {
                let size = received?;
                let frame = router.encrypt_packet(&packet[..size]).await?;
                link.send_frame(&frame).await?;
            }
            frame = link.recv_frame() => {
                let plain = router.decrypt_frame(&frame?).await?;
                device.send(&plain).await?;
            }
        }
    }
}

impl PacketRouter {
    pub fn new(session: NoiseSession, routing_id: [u8; 8], kind: TransportKind) -> Self {
        Self {
            session: Mutex::new(session),
            routing_id,
            mtu: mtu_for_transport(kind),
        }
    }

    pub async fn encrypt_packet(&self, packet: &[u8]) -> Result<Vec<u8>, RouteError> {
        if packet.len() > self.mtu as usize {
            return Err(RouteError::PacketTooLarge);
        }
        let mut ciphertext = vec![0; packet.len() + 16];
        let size = self.session.lock().await.encrypt(packet, &mut ciphertext)?;
        ciphertext.truncate(size);
        Frame::new(MessageType::Data, self.routing_id, 0, ciphertext)
            .encode()
            .map_err(RouteError::from)
    }

    pub async fn decrypt_frame(&self, bytes: &[u8]) -> Result<Vec<u8>, RouteError> {
        let frame = Frame::decode(bytes)?;
        if frame.header.message_type != MessageType::Data {
            return Err(RouteError::NotData);
        }
        if frame.header.routing_id != self.routing_id {
            return Err(RouteError::WrongRoute);
        }
        let mut packet = vec![0; frame.payload.len()];
        let size = self
            .session
            .lock()
            .await
            .decrypt(&frame.payload, &mut packet)?;
        packet.truncate(size);
        if packet.len() > self.mtu as usize {
            return Err(RouteError::PacketTooLarge);
        }
        Ok(packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weave_crypto::{Identity, NoiseHandshake};

    fn established_pair() -> Result<(NoiseSession, NoiseSession), CryptoError> {
        let left_identity = Identity::from_seed([11; 32]);
        let right_identity = Identity::from_seed([12; 32]);
        let mut left = NoiseHandshake::initiator(&left_identity)?;
        let mut right = NoiseHandshake::responder(&right_identity)?;
        let mut first = [0; 256];
        let first_len = left.write_message(b"", &mut first)?;
        let mut scratch = [0; 256];
        right.read_message(&first[..first_len], &mut scratch)?;
        let mut second = [0; 256];
        let second_len = right.write_message(b"", &mut second)?;
        left.read_message(&second[..second_len], &mut scratch)?;
        let mut third = [0; 256];
        let third_len = left.write_message(b"", &mut third)?;
        right.read_message(&third[..third_len], &mut scratch)?;
        Ok((left.into_session()?, right.into_session()?))
    }

    #[tokio::test]
    async fn packet_router_encrypts_and_authenticates_packets() -> Result<(), RouteError> {
        let (left, right) = established_pair()?;
        let sender = PacketRouter::new(left, [3; 8], TransportKind::Quic);
        let receiver = PacketRouter::new(right, [3; 8], TransportKind::Quic);
        let packet = b"ip packet bytes";
        let encrypted = sender.encrypt_packet(packet).await?;
        assert_eq!(receiver.decrypt_frame(&encrypted).await?, packet);
        Ok(())
    }

    #[test]
    fn tcp_fallback_uses_small_mtu() {
        assert_eq!(mtu_for_transport(TransportKind::TlsTcp), 1_280);
        assert_eq!(mtu_for_transport(TransportKind::Quic), 1_400);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires an isolated Linux container with NET_ADMIN and /dev/net/tun"]
    async fn linux_tun_device_smoke_test() -> io::Result<()> {
        let _device = create_device("wvtun0", "10.203.0.1", 24, TransportKind::TlsTcp)?;
        Ok(())
    }
}
