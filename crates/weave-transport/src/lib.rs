use async_trait::async_trait;
use quinn::Endpoint;
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use thiserror::Error;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use weave_proto::{Frame, MAX_CONTROL_FRAME};

pub mod pem;
mod session;
pub use session::PeerSession;

/// Integration seam for protecting underlying transport sockets from VPN routing loops
/// (for example via Android `VpnService.protect(fd)`).
pub trait SocketProtector: Send + Sync {
    /// Protect a raw OS socket file descriptor so traffic bypasses the local VPN tunnel.
    fn protect_raw_fd(&self, fd: i32) -> Result<(), TransportError>;

    /// Backwards-compatible helper matching the platform `RawFd` signature.
    #[cfg(unix)]
    fn protect(&self, fd: std::os::unix::io::RawFd) -> std::io::Result<()> {
        self.protect_raw_fd(fd).map_err(std::io::Error::other)
    }

    /// Backwards-compatible helper matching the non-Unix `i32` signature.
    #[cfg(not(unix))]
    fn protect(&self, fd: i32) -> std::io::Result<()> {
        self.protect_raw_fd(fd).map_err(std::io::Error::other)
    }
}

/// Default no-op socket protector for platforms that do not require VPN fd protection.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopSocketProtector;

impl SocketProtector for NoopSocketProtector {
    fn protect_raw_fd(&self, _fd: i32) -> Result<(), TransportError> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportKind {
    Quic,
    TlsTcp,
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("could not bind transport: {0}")]
    Bind(String),
    #[error("QUIC connection failed: {0}")]
    Quic(String),
    #[error("TCP/TLS connection failed: {0}")]
    Tls(String),
    #[error("transport frame is malformed")]
    MalformedFrame,
    #[error("no transport connected")]
    Unavailable,
    #[error("failed to protect socket fd: {0}")]
    SocketProtect(String),
}

#[async_trait]
pub trait Link: Send + Sync {
    fn kind(&self) -> TransportKind;
    async fn negotiated_key_exchange_group(&self) -> Option<rustls::NamedGroup> {
        None
    }
    async fn send_frame(&self, frame: &[u8]) -> Result<(), TransportError>;
    async fn recv_frame(&self) -> Result<Vec<u8>, TransportError>;
    async fn send_reliable_frame(&self, frame: &[u8]) -> Result<(), TransportError> {
        self.send_frame(frame).await
    }
    async fn recv_reliable_frame(&self) -> Result<Vec<u8>, TransportError> {
        self.recv_frame().await
    }
}

#[async_trait]
pub trait Transport: Send + Sync {
    fn kind(&self) -> TransportKind;
    async fn accept(&self) -> Result<Box<dyn Link>, TransportError>;
    async fn connect(&self, address: SocketAddr) -> Result<Box<dyn Link>, TransportError>;
}

pub fn hybrid_crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        kx_groups: vec![aws_lc_rs::kx_group::X25519MLKEM768],
        ..aws_lc_rs::default_provider()
    })
}

pub fn tls13_client_config(
    roots: rustls::RootCertStore,
) -> Result<Arc<rustls::ClientConfig>, TransportError> {
    let builder = rustls::ClientConfig::builder_with_provider(hybrid_crypto_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| TransportError::Tls(error.to_string()))?;
    Ok(Arc::new(
        builder.with_root_certificates(roots).with_no_client_auth(),
    ))
}

pub fn tls13_server_config(
    certificates: Vec<rustls::pki_types::CertificateDer<'static>>,
    key: rustls::pki_types::PrivateKeyDer<'static>,
) -> Result<Arc<rustls::ServerConfig>, TransportError> {
    let builder = rustls::ServerConfig::builder_with_provider(hybrid_crypto_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| TransportError::Tls(error.to_string()))?;
    let config = builder
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .map_err(|error| TransportError::Tls(error.to_string()))?;
    Ok(Arc::new(config))
}

pub fn tls13_client_config_with_identity(
    roots: rustls::RootCertStore,
    certificates: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<Arc<rustls::ClientConfig>, TransportError> {
    let builder = rustls::ClientConfig::builder_with_provider(hybrid_crypto_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| TransportError::Tls(error.to_string()))?;
    let config = builder
        .with_root_certificates(roots)
        .with_client_auth_cert(certificates, key)
        .map_err(|error| TransportError::Tls(error.to_string()))?;
    Ok(Arc::new(config))
}

pub fn tls13_server_config_with_client_roots(
    certificates: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    client_roots: rustls::RootCertStore,
) -> Result<Arc<rustls::ServerConfig>, TransportError> {
    let builder = rustls::ServerConfig::builder_with_provider(hybrid_crypto_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| TransportError::Tls(error.to_string()))?;
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(client_roots),
        hybrid_crypto_provider(),
    )
    .build()
    .map_err(|error| TransportError::Tls(error.to_string()))?;
    let config = builder
        .with_client_cert_verifier(verifier)
        .with_single_cert(certificates, key)
        .map_err(|error| TransportError::Tls(error.to_string()))?;
    Ok(Arc::new(config))
}

pub struct QuicTransport {
    endpoint: Endpoint,
    server_name: String,
}

impl QuicTransport {
    pub fn close(&self) {
        self.endpoint.close(0u32.into(), b"configuration changed");
    }

    pub async fn drain(&self) {
        let _ = tokio::time::timeout(Duration::from_millis(250), self.endpoint.wait_idle()).await;
    }

    pub fn relay_client(
        bind: SocketAddr,
        roots: rustls::RootCertStore,
        server_name: impl Into<String>,
    ) -> Result<Self, TransportError> {
        Self::configured_client(bind, roots, server_name, true)
    }

    pub fn client(
        bind: SocketAddr,
        roots: rustls::RootCertStore,
        server_name: impl Into<String>,
    ) -> Result<Self, TransportError> {
        Self::configured_client(bind, roots, server_name, false)
    }

    fn configured_client(
        bind: SocketAddr,
        roots: rustls::RootCertStore,
        server_name: impl Into<String>,
        relay: bool,
    ) -> Result<Self, TransportError> {
        let tls = (*tls13_client_config(roots)?).clone();
        let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls)
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        let mut endpoint =
            Endpoint::client(bind).map_err(|error| TransportError::Bind(error.to_string()))?;
        let mut client = quinn::ClientConfig::new(Arc::new(crypto));
        if relay {
            let mut transport = quinn::TransportConfig::default();
            transport
                .max_idle_timeout(Some(quinn::VarInt::from_u32(5000).into()))
                .keep_alive_interval(Some(Duration::from_millis(1500)));
            client.transport_config(Arc::new(transport));
        }
        endpoint.set_default_client_config(client);
        Ok(Self {
            endpoint,
            server_name: server_name.into(),
        })
    }

    pub fn server(
        bind: SocketAddr,
        certificates: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> Result<Self, TransportError> {
        let tls = (*tls13_server_config(certificates, key)?).clone();
        let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls)
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        let config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
        let endpoint = Endpoint::server(config, bind)
            .map_err(|error| TransportError::Bind(error.to_string()))?;
        Ok(Self {
            endpoint,
            server_name: String::new(),
        })
    }

    pub async fn connect_relay(
        &self,
        address: SocketAddr,
        slot: [u8; 8],
        token: Option<&[u8]>,
    ) -> Result<Box<dyn Link>, TransportError> {
        let link = self.connect(address).await?;
        if let Some(token) = token {
            let auth = Frame::new(
                weave_proto::MessageType::RelayAuth,
                [0; 8],
                0,
                token.to_vec(),
            )
            .encode()
            .map_err(|_| TransportError::MalformedFrame)?;
            link.send_reliable_frame(&auth).await?;
        }
        let bind = Frame::new(weave_proto::MessageType::RelayBind, slot, 0, Vec::new())
            .encode()
            .map_err(|_| TransportError::MalformedFrame)?;
        link.send_reliable_frame(&bind).await?;
        let acknowledgement = link.recv_reliable_frame().await?;
        let acknowledgement =
            Frame::decode(&acknowledgement).map_err(|_| TransportError::MalformedFrame)?;
        if acknowledgement.header.message_type != weave_proto::MessageType::RelayBind
            || acknowledgement.header.routing_id != slot
        {
            return Err(TransportError::MalformedFrame);
        }
        Ok(Box::new(RelayedLink { link, slot }))
    }
}

struct RelayedLink {
    link: Box<dyn Link>,
    slot: [u8; 8],
}

impl RelayedLink {
    fn wrap(&self, frame: &[u8]) -> Result<Vec<u8>, TransportError> {
        Frame::decode(frame).map_err(|_| TransportError::MalformedFrame)?;
        Frame::new(
            weave_proto::MessageType::RelayForward,
            self.slot,
            0,
            frame.to_vec(),
        )
        .encode()
        .map_err(|_| TransportError::MalformedFrame)
    }

    fn unwrap(&self, bytes: &[u8]) -> Result<Vec<u8>, TransportError> {
        let frame = Frame::decode(bytes).map_err(|_| TransportError::MalformedFrame)?;
        if frame.header.message_type != weave_proto::MessageType::RelayForward
            || frame.header.routing_id != self.slot
        {
            return Err(TransportError::MalformedFrame);
        }
        Frame::decode(&frame.payload).map_err(|_| TransportError::MalformedFrame)?;
        Ok(frame.payload)
    }
}

#[async_trait]
impl Link for RelayedLink {
    fn kind(&self) -> TransportKind {
        TransportKind::Quic
    }

    async fn negotiated_key_exchange_group(&self) -> Option<rustls::NamedGroup> {
        self.link.negotiated_key_exchange_group().await
    }

    async fn send_frame(&self, frame: &[u8]) -> Result<(), TransportError> {
        self.link.send_frame(&self.wrap(frame)?).await
    }

    async fn recv_frame(&self) -> Result<Vec<u8>, TransportError> {
        self.unwrap(&self.link.recv_frame().await?)
    }

    async fn send_reliable_frame(&self, frame: &[u8]) -> Result<(), TransportError> {
        self.link.send_reliable_frame(&self.wrap(frame)?).await
    }

    async fn recv_reliable_frame(&self) -> Result<Vec<u8>, TransportError> {
        self.unwrap(&self.link.recv_reliable_frame().await?)
    }
}

#[async_trait]
impl Transport for QuicTransport {
    fn kind(&self) -> TransportKind {
        TransportKind::Quic
    }

    async fn accept(&self) -> Result<Box<dyn Link>, TransportError> {
        let incoming = self
            .endpoint
            .accept()
            .await
            .ok_or(TransportError::Unavailable)?;
        let connection = incoming
            .await
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        let (send, receive) = tokio::time::timeout(Duration::from_secs(5), connection.accept_bi())
            .await
            .map_err(|_| TransportError::Quic("timed out waiting for a session stream".into()))?
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        Ok(Box::new(QuicLink {
            connection,
            reliable_send: tokio::sync::Mutex::new(send),
            reliable_receive: tokio::sync::Mutex::new(receive),
        }))
    }

    async fn connect(&self, address: SocketAddr) -> Result<Box<dyn Link>, TransportError> {
        let connection = self
            .endpoint
            .connect(address, &self.server_name)
            .map_err(|error| TransportError::Quic(error.to_string()))?
            .await
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        let (send, receive) = connection
            .open_bi()
            .await
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        Ok(Box::new(QuicLink {
            connection,
            reliable_send: tokio::sync::Mutex::new(send),
            reliable_receive: tokio::sync::Mutex::new(receive),
        }))
    }
}

struct QuicLink {
    connection: quinn::Connection,
    reliable_send: tokio::sync::Mutex<quinn::SendStream>,
    reliable_receive: tokio::sync::Mutex<quinn::RecvStream>,
}

#[async_trait]
impl Link for QuicLink {
    async fn negotiated_key_exchange_group(&self) -> Option<rustls::NamedGroup> {
        // Quinn's internal accessor assumes the TLS handshake has completed.
        let data = self
            .connection
            .handshake_data()?
            .downcast::<quinn::crypto::rustls::HandshakeData>()
            .ok()?;
        Some(data.negotiated_key_exchange_group)
    }

    fn kind(&self) -> TransportKind {
        TransportKind::Quic
    }

    async fn send_frame(&self, frame: &[u8]) -> Result<(), TransportError> {
        Frame::decode(frame).map_err(|_| TransportError::MalformedFrame)?;
        self.connection
            .send_datagram(frame.to_vec().into())
            .map_err(|error| TransportError::Quic(error.to_string()))
    }

    async fn recv_frame(&self) -> Result<Vec<u8>, TransportError> {
        let frame = self
            .connection
            .read_datagram()
            .await
            .map_err(|error| TransportError::Quic(error.to_string()))?
            .to_vec();
        Frame::decode(&frame).map_err(|_| TransportError::MalformedFrame)?;
        Ok(frame)
    }

    async fn send_reliable_frame(&self, frame: &[u8]) -> Result<(), TransportError> {
        Frame::decode(frame).map_err(|_| TransportError::MalformedFrame)?;
        let length = u16::try_from(frame.len()).map_err(|_| TransportError::MalformedFrame)?;
        let mut stream = self.reliable_send.lock().await;
        stream
            .write_all(&length.to_be_bytes())
            .await
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        stream
            .write_all(frame)
            .await
            .map_err(|error| TransportError::Quic(error.to_string()))
    }

    async fn recv_reliable_frame(&self) -> Result<Vec<u8>, TransportError> {
        let mut stream = self.reliable_receive.lock().await;
        let mut prefix = [0; 2];
        stream
            .read_exact(&mut prefix)
            .await
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        let length = u16::from_be_bytes(prefix) as usize;
        if !(12..=MAX_CONTROL_FRAME).contains(&length) {
            return Err(TransportError::MalformedFrame);
        }
        let mut frame = vec![0; length];
        stream
            .read_exact(&mut frame)
            .await
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        Frame::decode(&frame).map_err(|_| TransportError::MalformedFrame)?;
        Ok(frame)
    }
}

pub struct TlsTcpTransport {
    connector: Option<TlsConnector>,
    acceptor: Option<TlsAcceptor>,
    listener: Option<TcpListener>,
    server_name: String,
}

impl TlsTcpTransport {
    pub fn client(
        roots: rustls::RootCertStore,
        server_name: impl Into<String>,
    ) -> Result<Self, TransportError> {
        let connector = TlsConnector::from(tls13_client_config(roots)?);
        Ok(Self {
            connector: Some(connector),
            acceptor: None,
            listener: None,
            server_name: server_name.into(),
        })
    }

    pub fn server(
        listener: TcpListener,
        certificates: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> Result<Self, TransportError> {
        let acceptor = TlsAcceptor::from(tls13_server_config(certificates, key)?);
        Ok(Self {
            connector: None,
            acceptor: Some(acceptor),
            listener: Some(listener),
            server_name: String::new(),
        })
    }

    pub fn client_with_identity(
        roots: rustls::RootCertStore,
        certificates: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
        server_name: impl Into<String>,
    ) -> Result<Self, TransportError> {
        let connector =
            TlsConnector::from(tls13_client_config_with_identity(roots, certificates, key)?);
        Ok(Self {
            connector: Some(connector),
            acceptor: None,
            listener: None,
            server_name: server_name.into(),
        })
    }

    pub fn server_with_client_roots(
        listener: TcpListener,
        certificates: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
        client_roots: rustls::RootCertStore,
    ) -> Result<Self, TransportError> {
        let acceptor = TlsAcceptor::from(tls13_server_config_with_client_roots(
            certificates,
            key,
            client_roots,
        )?);
        Ok(Self {
            connector: None,
            acceptor: Some(acceptor),
            listener: Some(listener),
            server_name: String::new(),
        })
    }
}

#[async_trait]
impl Transport for TlsTcpTransport {
    fn kind(&self) -> TransportKind {
        TransportKind::TlsTcp
    }

    async fn accept(&self) -> Result<Box<dyn Link>, TransportError> {
        let listener = self.listener.as_ref().ok_or(TransportError::Unavailable)?;
        let acceptor = self.acceptor.as_ref().ok_or(TransportError::Unavailable)?;
        let (stream, _) = listener
            .accept()
            .await
            .map_err(|error| TransportError::Tls(error.to_string()))?;
        let stream = acceptor
            .accept(stream)
            .await
            .map_err(|error| TransportError::Tls(error.to_string()))?;
        Ok(Box::new(TlsTcpLink {
            stream: tokio::sync::Mutex::new(stream.into()),
        }))
    }

    async fn connect(&self, address: SocketAddr) -> Result<Box<dyn Link>, TransportError> {
        let connector = self.connector.as_ref().ok_or(TransportError::Unavailable)?;
        let stream = TcpStream::connect(address)
            .await
            .map_err(|error| TransportError::Tls(error.to_string()))?;
        let name = rustls::pki_types::ServerName::try_from(self.server_name.clone())
            .map_err(|error| TransportError::Tls(error.to_string()))?;
        let stream = connector
            .connect(name, stream)
            .await
            .map_err(|error| TransportError::Tls(error.to_string()))?;
        Ok(Box::new(TlsTcpLink {
            stream: tokio::sync::Mutex::new(stream.into()),
        }))
    }
}

struct TlsTcpLink {
    stream: tokio::sync::Mutex<tokio_rustls::TlsStream<TcpStream>>,
}

#[async_trait]
impl Link for TlsTcpLink {
    fn kind(&self) -> TransportKind {
        TransportKind::TlsTcp
    }

    async fn negotiated_key_exchange_group(&self) -> Option<rustls::NamedGroup> {
        self.stream
            .lock()
            .await
            .get_ref()
            .1
            .negotiated_key_exchange_group()
            .map(|group| group.name())
    }

    async fn send_frame(&self, frame: &[u8]) -> Result<(), TransportError> {
        Frame::decode(frame).map_err(|_| TransportError::MalformedFrame)?;
        let len = u16::try_from(frame.len()).map_err(|_| TransportError::MalformedFrame)?;
        let mut stream = self.stream.lock().await;
        stream
            .write_all(&len.to_be_bytes())
            .await
            .map_err(|error| TransportError::Tls(error.to_string()))?;
        stream
            .write_all(frame)
            .await
            .map_err(|error| TransportError::Tls(error.to_string()))?;
        stream
            .flush()
            .await
            .map_err(|error| TransportError::Tls(error.to_string()))
    }

    async fn recv_frame(&self) -> Result<Vec<u8>, TransportError> {
        let mut stream = self.stream.lock().await;
        let len = stream
            .read_u16()
            .await
            .map_err(|error| TransportError::Tls(error.to_string()))? as usize;
        if !(12..=MAX_CONTROL_FRAME).contains(&len) {
            return Err(TransportError::MalformedFrame);
        }
        let mut frame = vec![0; len];
        stream
            .read_exact(&mut frame)
            .await
            .map_err(|error| TransportError::Tls(error.to_string()))?;
        Frame::decode(&frame).map_err(|_| TransportError::MalformedFrame)?;
        Ok(frame)
    }
}

pub async fn happy_eyeballs(
    quic: &dyn Transport,
    tcp: &dyn Transport,
    address: SocketAddr,
    probe_window: Duration,
) -> Result<Box<dyn Link>, TransportError> {
    match tokio::time::timeout(probe_window, quic.connect(address)).await {
        Ok(Ok(link)) => Ok(link),
        Ok(Err(_)) | Err(_) => tcp.connect(SocketAddr::new(address.ip(), 443)).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::BufReader,
        sync::atomic::{AtomicU16, Ordering},
    };
    use tokio::net::TcpListener;

    static OBSERVED_PORT: AtomicU16 = AtomicU16::new(0);

    struct ProbeTransport {
        kind: TransportKind,
        fails: bool,
    }
    struct ProbeLink {
        kind: TransportKind,
    }

    #[async_trait]
    impl Link for ProbeLink {
        fn kind(&self) -> TransportKind {
            self.kind
        }
        async fn send_frame(&self, _: &[u8]) -> Result<(), TransportError> {
            Ok(())
        }
        async fn recv_frame(&self) -> Result<Vec<u8>, TransportError> {
            Ok(Vec::new())
        }
    }

    #[async_trait]
    impl Transport for ProbeTransport {
        fn kind(&self) -> TransportKind {
            self.kind
        }
        async fn accept(&self) -> Result<Box<dyn Link>, TransportError> {
            Err(TransportError::Unavailable)
        }
        async fn connect(&self, address: SocketAddr) -> Result<Box<dyn Link>, TransportError> {
            if self.kind == TransportKind::TlsTcp {
                OBSERVED_PORT.store(address.port(), Ordering::Relaxed);
            }
            if self.fails {
                return Err(TransportError::Unavailable);
            }
            Ok(Box::new(ProbeLink { kind: self.kind }))
        }
    }

    #[tokio::test]
    async fn blocked_udp_falls_back_to_tls_tcp_443() -> Result<(), TransportError> {
        let quic = ProbeTransport {
            kind: TransportKind::Quic,
            fails: true,
        };
        let tcp = ProbeTransport {
            kind: TransportKind::TlsTcp,
            fails: false,
        };
        let address = "192.0.2.1:4444"
            .parse()
            .map_err(|_| TransportError::Unavailable)?;
        let link = happy_eyeballs(&quic, &tcp, address, Duration::from_millis(10)).await?;
        assert_eq!(link.kind(), TransportKind::TlsTcp);
        assert_eq!(OBSERVED_PORT.load(Ordering::Relaxed), 443);
        Ok(())
    }

    #[tokio::test]
    async fn later_connection_uses_quic_after_udp_recovers() -> Result<(), TransportError> {
        let tcp = ProbeTransport {
            kind: TransportKind::TlsTcp,
            fails: false,
        };
        let address = "192.0.2.1:4444"
            .parse()
            .map_err(|_| TransportError::Unavailable)?;
        let blocked_quic = ProbeTransport {
            kind: TransportKind::Quic,
            fails: true,
        };
        let recovered_quic = ProbeTransport {
            kind: TransportKind::Quic,
            fails: false,
        };
        assert_eq!(
            happy_eyeballs(&blocked_quic, &tcp, address, Duration::from_millis(10))
                .await?
                .kind(),
            TransportKind::TlsTcp
        );
        assert_eq!(
            happy_eyeballs(&recovered_quic, &tcp, address, Duration::from_millis(10))
                .await?
                .kind(),
            TransportKind::Quic
        );
        Ok(())
    }

    #[test]
    fn provider_allows_only_hybrid_group() {
        let provider = hybrid_crypto_provider();
        assert_eq!(provider.kx_groups.len(), 1);
        assert_eq!(
            provider.kx_groups[0].name(),
            rustls::NamedGroup::X25519MLKEM768
        );
    }

    fn classical_provider() -> Arc<CryptoProvider> {
        Arc::new(CryptoProvider {
            kx_groups: vec![aws_lc_rs::kx_group::X25519],
            ..aws_lc_rs::default_provider()
        })
    }

    fn test_certificates() -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        let cert_file = std::fs::File::open("tests/fixtures/test-cert.pem").unwrap();
        let certs = rustls_pemfile::certs(&mut BufReader::new(cert_file))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let key_file = std::fs::File::open("tests/fixtures/test-key.pem").unwrap();
        let key = rustls_pemfile::private_key(&mut BufReader::new(key_file))
            .unwrap()
            .unwrap();
        (certs, key)
    }

    fn client_config(provider: Arc<CryptoProvider>) -> Arc<rustls::ClientConfig> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(test_certificates().0.remove(0)).unwrap();
        let builder = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap();
        Arc::new(builder.with_root_certificates(roots).with_no_client_auth())
    }

    fn server_config(provider: Arc<CryptoProvider>) -> Arc<rustls::ServerConfig> {
        let (certificates, key) = test_certificates();
        let builder = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap();
        Arc::new(
            builder
                .with_no_client_auth()
                .with_single_cert(certificates, key)
                .unwrap(),
        )
    }

    async fn incompatible_groups_fail(
        client_provider: Arc<CryptoProvider>,
        server_provider: Arc<CryptoProvider>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let acceptor = TlsAcceptor::from(server_config(server_provider));
        let connector = TlsConnector::from(client_config(client_provider));
        let server = async {
            let (stream, _) = listener.accept().await.unwrap();
            acceptor.accept(stream).await
        };
        let client = async {
            let stream = TcpStream::connect(address).await.unwrap();
            let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
            connector.connect(name, stream).await
        };
        let (client_result, server_result) = tokio::join!(client, server);
        assert!(client_result.is_err() || server_result.is_err());
    }

    #[tokio::test]
    async fn classical_only_peer_is_rejected_in_both_directions() {
        incompatible_groups_fail(hybrid_crypto_provider(), classical_provider()).await;
        incompatible_groups_fail(classical_provider(), hybrid_crypto_provider()).await;
    }
}
