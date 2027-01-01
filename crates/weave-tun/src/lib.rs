use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use thiserror::Error;
use tokio::sync::Mutex;
use tun_rs::{AsyncDevice, DeviceBuilder};
use weave_crypto::{CryptoError, NoiseSession};
use weave_proto::{Frame, FrameError, MessageType};
use weave_transport::{Link, TransportError, TransportKind};

pub use tun_rs::AsyncDevice as TunDevice;

pub const TCP_FALLBACK_MTU: u16 = 1_280;
pub const QUIC_MTU: u16 = 1_400;

/// Apple iOS `NEPacketTunnelProvider` resident memory hard ceiling (50 MiB).
pub const IOS_NE_MEMORY_CEILING_BYTES: usize = 50 * 1024 * 1024;
/// Conservative baseline heap budget reserved for TLS/Noise/Tokio runtime overhead on mobile.
const MOBILE_RUNTIME_OVERHEAD_BYTES: usize = 8 * 1024 * 1024;

/// Abstraction over platform-supplied TUN backends (desktop `tun-rs`, Android `VpnService`,
/// iOS `NEPacketTunnelProvider`).
pub trait TunBackend: Send + Sync {
    fn mtu(&self) -> u16;
    fn is_open(&self) -> bool;
    #[cfg(unix)]
    fn raw_fd(&self) -> Option<std::os::unix::io::RawFd>;
    fn close(&self);
}

/// Non-owning bridge wrapping a platform-supplied Unix TUN file descriptor.
///
/// The hosting mobile runtime (`VpnService` on Android or `NEPacketTunnelProvider` on iOS)
/// retains OS ownership of the descriptor; calling [`Self::close`] atomically detaches the
/// fd reference so concurrent reads/writes stop without risking a double-close race.
#[cfg(unix)]
pub struct RawFdTunBridge {
    fd: AtomicI32,
    mtu: u16,
}

#[cfg(unix)]
impl RawFdTunBridge {
    /// Wrap a valid non-negative OS file descriptor with the given tunnel MTU.
    pub fn from_raw_fd(fd: std::os::unix::io::RawFd, mtu: u16) -> io::Result<Self> {
        if fd < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "TUN raw file descriptor must be non-negative",
            ));
        }
        if mtu == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "TUN MTU must be greater than zero",
            ));
        }
        Ok(Self {
            fd: AtomicI32::new(fd),
            mtu,
        })
    }
}

#[cfg(unix)]
impl TunBackend for RawFdTunBridge {
    fn mtu(&self) -> u16 {
        self.mtu
    }

    fn is_open(&self) -> bool {
        self.fd.load(Ordering::Acquire) >= 0
    }

    fn raw_fd(&self) -> Option<std::os::unix::io::RawFd> {
        let fd = self.fd.load(Ordering::Acquire);
        (fd >= 0).then_some(fd)
    }

    fn close(&self) {
        self.fd.store(-1, Ordering::Release);
    }
}

/// Bounded resource profile for mobile tunnel runtimes (especially iOS `NEPacketTunnelProvider`,
/// which is terminated by the OS if resident memory exceeds 50 MiB).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MobileResourceProfile {
    /// Tokio worker thread count (strictly `1..=2`).
    pub worker_threads: u8,
    /// Fixed packet ring buffer slot count.
    pub packet_ring_slots: usize,
    /// Per-slot packet buffer size in bytes.
    pub packet_buffer_bytes: usize,
    /// Bounded cached message count per peer.
    pub max_messages_per_peer: usize,
    /// Bounded number of peers whose messages may remain cached in RAM.
    pub max_cached_peers: usize,
    /// Maximum UTF-8 byte length of a single cached message body.
    pub max_message_bytes: usize,
}

impl MobileResourceProfile {
    /// Conservative profile tuned for Apple's 50 MiB iOS `NEPacketTunnelProvider` limit.
    pub const fn ios_extension() -> Self {
        Self {
            worker_threads: 1,
            packet_ring_slots: 64,
            packet_buffer_bytes: QUIC_MTU as usize,
            max_messages_per_peer: 100,
            max_cached_peers: 32,
            max_message_bytes: 1_800,
        }
    }

    /// Balanced mobile profile for Android `VpnService` and foreground mobile apps.
    pub const fn android_mobile() -> Self {
        Self {
            worker_threads: 2,
            packet_ring_slots: 128,
            packet_buffer_bytes: QUIC_MTU as usize,
            max_messages_per_peer: 200,
            max_cached_peers: 64,
            max_message_bytes: 1_800,
        }
    }

    /// Total fixed packet ring buffer footprint in bytes.
    pub const fn packet_ring_bytes(&self) -> usize {
        self.packet_ring_slots
            .saturating_mul(self.packet_buffer_bytes)
    }

    /// Upper-bound RAM footprint of the bounded message cache (including metadata slack).
    pub const fn message_cache_bytes(&self) -> usize {
        let per_msg_overhead = 256;
        self.max_cached_peers
            .saturating_mul(self.max_messages_per_peer)
            .saturating_mul(self.max_message_bytes.saturating_add(per_msg_overhead))
    }

    /// Conservative estimate of total resident memory including runtime overhead.
    pub const fn estimated_memory_bytes(&self) -> usize {
        MOBILE_RUNTIME_OVERHEAD_BYTES
            .saturating_add(self.packet_ring_bytes())
            .saturating_add(self.message_cache_bytes())
    }

    /// Validate that worker count, ring sizing, and estimated memory fit mobile limits.
    pub fn validate(&self) -> Result<(), TunnelError> {
        if !(1..=2).contains(&self.worker_threads) {
            return Err(TunnelError::InvalidProfile(
                "worker_threads must be between 1 and 2",
            ));
        }
        if self.packet_ring_slots == 0 || self.packet_buffer_bytes == 0 {
            return Err(TunnelError::InvalidProfile(
                "packet ring dimensions must be non-zero",
            ));
        }
        if self.estimated_memory_bytes() >= IOS_NE_MEMORY_CEILING_BYTES {
            return Err(TunnelError::InvalidProfile(
                "estimated memory exceeds 50 MiB iOS NEPacketTunnelProvider ceiling",
            ));
        }
        Ok(())
    }
}

impl Default for MobileResourceProfile {
    fn default() -> Self {
        Self::ios_extension()
    }
}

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
    #[error("invalid mobile resource profile: {0}")]
    InvalidProfile(&'static str),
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

    #[test]
    fn mobile_resource_profiles_stay_under_ios_ceiling() {
        let ios = MobileResourceProfile::ios_extension();
        assert!(ios.validate().is_ok());
        assert_eq!(ios.worker_threads, 1);
        assert!(ios.estimated_memory_bytes() < IOS_NE_MEMORY_CEILING_BYTES);

        let android = MobileResourceProfile::android_mobile();
        assert!(android.validate().is_ok());
        assert_eq!(android.worker_threads, 2);
        assert!(android.estimated_memory_bytes() < IOS_NE_MEMORY_CEILING_BYTES);

        let bad_workers = MobileResourceProfile {
            worker_threads: 4,
            ..ios
        };
        assert!(bad_workers.validate().is_err());

        let too_large = MobileResourceProfile {
            max_cached_peers: 500,
            max_messages_per_peer: 500,
            ..ios
        };
        assert!(too_large.validate().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn raw_fd_tun_bridge_validates_and_detaches() {
        assert!(RawFdTunBridge::from_raw_fd(-1, QUIC_MTU).is_err());
        assert!(RawFdTunBridge::from_raw_fd(7, 0).is_err());

        let bridge = RawFdTunBridge::from_raw_fd(7, TCP_FALLBACK_MTU).expect("valid bridge");
        assert!(bridge.is_open());
        assert_eq!(bridge.raw_fd(), Some(7));
        assert_eq!(bridge.mtu(), TCP_FALLBACK_MTU);

        bridge.close();
        assert!(!bridge.is_open());
        assert_eq!(bridge.raw_fd(), None);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires an isolated Linux container with NET_ADMIN and /dev/net/tun"]
    async fn linux_tun_device_smoke_test() -> io::Result<()> {
        let _device = create_device("wvtun0", "10.203.0.1", 24, TransportKind::TlsTcp)?;
        Ok(())
    }
}
