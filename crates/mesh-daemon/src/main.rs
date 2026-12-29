use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{BufReader, Write},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UnixListener, UnixStream},
    sync::Mutex,
};
use weave_crypto::Identity;
use weave_proto::PeerId;
use weave_transport::{
    PeerSession, QuicTransport, TlsTcpTransport, Transport, TransportKind, happy_eyeballs,
};

const MAX_REQUEST_BYTES: usize = 4096;
const MAX_STATE_BYTES: u64 = 64 * 1024;

#[derive(Deserialize)]
struct Request {
    command: String,
    value: Option<String>,
}

#[derive(Serialize)]
struct Response {
    ok: bool,
    message: String,
}

#[derive(Clone, Default)]
struct State {
    paired_peers: HashSet<String>,
    relay_enabled: bool,
    last_session: Option<SessionStatus>,
}

#[derive(Clone)]
struct SessionStatus {
    peer_id: String,
    transport: String,
    key_exchange: String,
    key_exchange_evidence: String,
}

#[derive(Deserialize, Serialize)]
struct SavedState {
    version: u8,
    paired_peers: HashSet<String>,
    relay_enabled: bool,
}

struct NetworkRuntime {
    identity: Arc<Identity>,
    listener: Arc<TlsTcpTransport>,
    quic_listener: Option<Arc<QuicTransport>>,
    listen_address: SocketAddr,
    active_sessions: Arc<AtomicUsize>,
}

struct ActiveSession(Arc<AtomicUsize>);

impl ActiveSession {
    fn begin(sessions: &Arc<AtomicUsize>) -> Self {
        sessions.fetch_add(1, Ordering::Relaxed);
        Self(Arc::clone(sessions))
    }
}

impl Drop for ActiveSession {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Deserialize)]
struct SendRequest {
    peer_id: String,
    address: SocketAddr,
    server_name: String,
    peer_certificate_pem: String,
    message: String,
}

impl From<State> for SavedState {
    fn from(state: State) -> Self {
        Self {
            version: 1,
            paired_peers: state.paired_peers,
            relay_enabled: state.relay_enabled,
        }
    }
}

impl TryFrom<SavedState> for State {
    type Error = std::io::Error;

    fn try_from(saved: SavedState) -> Result<Self, Self::Error> {
        if saved.version != 1
            || saved
                .paired_peers
                .iter()
                .any(|peer_id| normalize_peer_id(peer_id).as_deref() != Some(peer_id))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Mesh state file has an unsupported version or invalid peer entry",
            ));
        }
        Ok(Self {
            paired_peers: saved.paired_peers,
            relay_enabled: saved.relay_enabled,
            last_session: None,
        })
    }
}

async fn handle(
    mut stream: UnixStream,
    state: Arc<Mutex<State>>,
    path: Arc<PathBuf>,
    network: Option<Arc<NetworkRuntime>>,
) -> std::io::Result<()> {
    let mut input = Vec::with_capacity(256);
    let read_result = (&mut stream)
        .take((MAX_REQUEST_BYTES + 1) as u64)
        .read_until_newline(&mut input)
        .await;
    let response = match read_result {
        Ok(size) if size <= MAX_REQUEST_BYTES && input.ends_with(b"\n") => {
            match serde_json::from_slice::<Request>(&input) {
                Ok(request) => dispatch_with_network(request, &state, &path, network).await,
                Err(_) => error("invalid IPC request"),
            }
        }
        _ => error("IPC request is missing a newline or exceeds the size limit"),
    };
    let mut output = serde_json::to_vec(&response)?;
    output.push(b'\n');
    stream.write_all(&output).await
}

#[cfg(test)]
async fn dispatch(request: Request, state: &Mutex<State>, path: &Path) -> Response {
    dispatch_with_network(request, state, path, None).await
}

async fn dispatch_with_network(
    request: Request,
    state: &Mutex<State>,
    path: &Path,
    network: Option<Arc<NetworkRuntime>>,
) -> Response {
    if request.command == "send" {
        return dispatch_send(request.value.as_deref(), state, network).await;
    }
    let mut state = state.lock().await;
    match request.command.as_str() {
        "status" if request.value.is_none() => Response {
            ok: true,
            message: format!(
                "daemon_ready; local_peer={}; mode=direct; relay_preference={}; paired_peers={}; listener={}; sessions_active={}; transport_session={}",
                network.as_ref().map_or_else(
                    || "unconfigured".into(),
                    |network| peer_id_string(network.identity.peer_id())
                ),
                if state.relay_enabled { "on" } else { "off" },
                state.paired_peers.len(),
                network.as_ref().map_or_else(
                    || "disabled".into(),
                    |network| {
                        format!(
                            "{}:{}",
                            if network.quic_listener.is_some() {
                                "tls-tcp+quic"
                            } else {
                                "tls-tcp"
                            },
                            network.listen_address
                        )
                    }
                ),
                network
                    .as_ref()
                    .map_or(0, |network| network.active_sessions.load(Ordering::Relaxed)),
                state.last_session.as_ref().map_or_else(
                    || "not_started".into(),
                    |session| format!(
                        "authenticated peer={} transport={} kex={} evidence={}",
                        session.peer_id,
                        session.transport,
                        session.key_exchange,
                        session.key_exchange_evidence
                    )
                )
            ),
        },
        "pair" => {
            match request.value.as_deref().and_then(normalize_peer_id) {
                Some(peer_id) => {
                    let mut updated = state.clone();
                    updated.paired_peers.insert(peer_id);
                    if persist_state(path, &updated).is_err() {
                        return error("could not safely save Mesh state");
                    }
                    *state = updated;
                    Response {
                    ok: true,
                    message: "peer added to the local pairing allowlist; transport_session=not_started".into(),
                }
                }
                None => error("pair requires a 64-character hexadecimal PeerId"),
            }
        }
        "relay" => {
            match request.value.as_deref() {
                Some("on") => {
                    let mut updated = state.clone();
                    updated.relay_enabled = true;
                    if persist_state(path, &updated).is_err() {
                        return error("could not safely save Mesh state");
                    }
                    *state = updated;
                    Response {
                    ok: true,
                    message: "relay preference enabled; data_mode=direct; transport_session=not_started".into(),
                }
                }
                Some("off") => {
                    let mut updated = state.clone();
                    updated.relay_enabled = false;
                    if persist_state(path, &updated).is_err() {
                        return error("could not safely save Mesh state");
                    }
                    *state = updated;
                    Response {
                    ok: true,
                    message: "relay preference disabled; data_mode=direct; transport_session=not_started".into(),
                }
                }
                _ => error("relay requires on or off"),
            }
        }
        _ => error("unsupported or invalid command"),
    }
}

async fn dispatch_send(
    value: Option<&str>,
    state: &Mutex<State>,
    network: Option<Arc<NetworkRuntime>>,
) -> Response {
    let Some(network) = network else {
        return error("peer transport is not configured");
    };
    let Some(value) = value else {
        return error("send request is missing its payload");
    };
    let request: SendRequest = match serde_json::from_str(value) {
        Ok(request) => request,
        Err(_) => return error("send request is invalid"),
    };
    let Some(peer_id_text) = normalize_peer_id(&request.peer_id) else {
        return error("send requires a valid paired PeerId");
    };
    if !is_private_or_local(request.address.ip()) {
        return error("public peer addresses are disabled");
    }
    if request.address.port() != 443 {
        return error("peer transport must use port 443");
    }
    if request.server_name.is_empty()
        || request.server_name.len() > 253
        || request.message.is_empty()
        || request.message.len() > 1_900
    {
        return error("send message or server name is invalid or too large");
    }
    if !state.lock().await.paired_peers.contains(&peer_id_text) {
        return error("peer is not in the local pairing allowlist");
    }
    let expected_peer = match parse_peer_id(&peer_id_text) {
        Some(peer_id) => peer_id,
        None => return error("paired PeerId is invalid"),
    };
    let mut roots = rustls::RootCertStore::empty();
    let certificates =
        match rustls_pemfile::certs(&mut BufReader::new(request.peer_certificate_pem.as_bytes()))
            .collect::<std::result::Result<Vec<_>, _>>()
        {
            Ok(certificates) if !certificates.is_empty() => certificates,
            _ => return error("peer certificate is invalid"),
        };
    for certificate in certificates {
        if roots.add(certificate).is_err() {
            return error("peer certificate is invalid");
        }
    }
    let server_name = request.server_name;
    let quic = match QuicTransport::client(
        SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0),
        roots.clone(),
        server_name.clone(),
    ) {
        Ok(transport) => transport,
        Err(_) => return error("could not configure hybrid QUIC transport"),
    };
    let tcp = match TlsTcpTransport::client(roots, server_name) {
        Ok(transport) => transport,
        Err(_) => return error("could not configure hybrid TLS fallback"),
    };
    let link = match tokio::time::timeout(
        Duration::from_secs(10),
        happy_eyeballs(&quic, &tcp, request.address, Duration::from_millis(350)),
    )
    .await
    {
        Ok(Ok(link)) => link,
        Ok(Err(transport_error)) => {
            return error(&format!("peer transport failed: {transport_error}"));
        }
        Err(_) => return error("peer transport connection timed out"),
    };
    let mut session = match PeerSession::initiate(link, &network.identity, expected_peer).await {
        Ok(session) => session,
        Err(auth_error) => {
            return error(&format!("peer authentication failed: {auth_error}"));
        }
    };
    let Some((key_exchange, evidence)) = session_key_exchange(&session) else {
        return error("peer transport did not establish the required hybrid group");
    };
    let _active_session = ActiveSession::begin(&network.active_sessions);
    state.lock().await.last_session = Some(SessionStatus {
        peer_id: peer_id_text.clone(),
        transport: transport_name(session.transport_kind()).into(),
        key_exchange: key_exchange.into(),
        key_exchange_evidence: evidence.into(),
    });
    let mut payload = b"weave-text-v1\0".to_vec();
    payload.extend_from_slice(request.message.as_bytes());
    if let Err(send_error) = session.send(&payload).await {
        return error(&format!("encrypted send failed: {send_error}"));
    }
    match tokio::time::timeout(Duration::from_secs(5), session.receive()).await {
        Ok(Ok(ack)) if ack == b"weave-text-ack-v1" => {}
        Ok(Ok(_)) => return error("peer returned an invalid encrypted acknowledgement"),
        Ok(Err(receive_error)) => {
            return error(&format!(
                "encrypted acknowledgement failed: {receive_error}"
            ));
        }
        Err(_) => return error("timed out waiting for encrypted acknowledgement"),
    }
    if let Err(send_error) = session.send(b"weave-text-confirm-v1").await {
        return error(&format!("encrypted confirmation failed: {send_error}"));
    }
    match tokio::time::timeout(Duration::from_secs(5), session.receive()).await {
        Ok(Ok(complete)) if complete == b"weave-text-complete-v1" => {}
        Ok(Ok(_)) => return error("peer returned an invalid completion confirmation"),
        Ok(Err(receive_error)) => {
            return error(&format!("encrypted completion failed: {receive_error}"));
        }
        Err(_) => return error("timed out waiting for encrypted completion"),
    }
    Response {
        ok: true,
        message: format!(
            "authenticated peer={peer_id_text} transport={} kex={key_exchange} evidence={evidence} route=direct ack=received",
            transport_name(session.transport_kind())
        ),
    }
}

async fn handle_incoming_link(
    link: Box<dyn weave_transport::Link>,
    network: Arc<NetworkRuntime>,
    state: Arc<Mutex<State>>,
) {
    let mut session = match tokio::time::timeout(
        Duration::from_secs(10),
        PeerSession::accept(link, &network.identity, None),
    )
    .await
    {
        Ok(Ok(session)) => session,
        Ok(Err(error)) => {
            tracing::debug!(error = %error, "peer authentication failed");
            return;
        }
        Err(_) => {
            tracing::debug!("peer authentication timed out");
            return;
        }
    };
    let peer_id_text = peer_id_string(session.peer_id());
    if !state.lock().await.paired_peers.contains(&peer_id_text) {
        tracing::debug!(peer = %peer_id_text, "unpaired peer rejected");
        return;
    }
    let Some((key_exchange, evidence)) = session_key_exchange(&session) else {
        return;
    };
    let _active_session = ActiveSession::begin(&network.active_sessions);
    state.lock().await.last_session = Some(SessionStatus {
        peer_id: peer_id_text.clone(),
        transport: transport_name(session.transport_kind()).into(),
        key_exchange: key_exchange.into(),
        key_exchange_evidence: evidence.into(),
    });
    match tokio::time::timeout(Duration::from_secs(10), session.receive()).await {
        Ok(Ok(payload)) if payload.starts_with(b"weave-text-v1\0") => {
            let text_bytes = payload.len() - b"weave-text-v1\0".len();
            tracing::info!(peer = %peer_id_text, text_bytes, "authenticated peer text received");
            if let Err(error) = session.send(b"weave-text-ack-v1").await {
                tracing::debug!(error = %error, "could not acknowledge peer text");
                return;
            }
            match tokio::time::timeout(Duration::from_secs(5), session.receive()).await {
                Ok(Ok(confirm)) if confirm == b"weave-text-confirm-v1" => {}
                Ok(Ok(_)) => {
                    tracing::debug!(peer = %peer_id_text, "invalid peer completion confirmation");
                    return;
                }
                Ok(Err(error)) => {
                    tracing::debug!(peer = %peer_id_text, error = %error, "peer confirmation failed");
                    return;
                }
                Err(_) => {
                    tracing::debug!(peer = %peer_id_text, "peer confirmation timed out");
                    return;
                }
            }
            if let Err(error) = session.send(b"weave-text-complete-v1").await {
                tracing::debug!(error = %error, "could not complete peer text session");
                return;
            }
            match tokio::time::timeout(Duration::from_secs(5), session.receive()).await {
                Ok(Err(_)) => {}
                Ok(Ok(_)) => {
                    tracing::debug!(peer = %peer_id_text, "unexpected frame after completion")
                }
                Err(_) => tracing::debug!(peer = %peer_id_text, "peer close timed out"),
            }
        }
        Ok(Ok(_)) => tracing::debug!(peer = %peer_id_text, "invalid peer application message"),
        Ok(Err(error)) => {
            tracing::debug!(peer = %peer_id_text, error = %error, "peer receive failed")
        }
        Err(_) => tracing::debug!(peer = %peer_id_text, "peer message timed out"),
    }
}

fn transport_name(kind: TransportKind) -> &'static str {
    match kind {
        TransportKind::Quic => "quic",
        TransportKind::TlsTcp => "tls-tcp",
    }
}

fn session_key_exchange(session: &PeerSession) -> Option<(&'static str, &'static str)> {
    match (session.transport_kind(), session.negotiated_group()) {
        (TransportKind::TlsTcp, Some(rustls::NamedGroup::X25519MLKEM768)) => {
            Some(("X25519MLKEM768", "observed"))
        }
        (TransportKind::Quic, None) => Some(("X25519MLKEM768", "provider-restricted")),
        (TransportKind::Quic, Some(rustls::NamedGroup::X25519MLKEM768)) => {
            Some(("X25519MLKEM768", "observed"))
        }
        _ => None,
    }
}

async fn run_transport_listener<T: Transport + 'static>(
    transport: Arc<T>,
    network: Arc<NetworkRuntime>,
    state: Arc<Mutex<State>>,
) {
    loop {
        match transport.accept().await {
            Ok(link) => {
                tokio::spawn(handle_incoming_link(
                    link,
                    Arc::clone(&network),
                    Arc::clone(&state),
                ));
            }
            Err(error) => {
                tracing::debug!(error = %error, "incoming transport handshake failed");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
}

async fn run_incoming(network: Arc<NetworkRuntime>, state: Arc<Mutex<State>>) {
    tokio::spawn(run_transport_listener(
        Arc::clone(&network.listener),
        Arc::clone(&network),
        Arc::clone(&state),
    ));
    if let Some(quic_listener) = &network.quic_listener {
        tokio::spawn(run_transport_listener(
            Arc::clone(quic_listener),
            network,
            state,
        ));
    }
}

fn state_path() -> PathBuf {
    if let Some(path) = std::env::var_os("FREEBORN_MESH_STATE") {
        return PathBuf::from(path);
    }
    if let Some(path) = std::env::var_os("XDG_STATE_HOME") {
        return PathBuf::from(path).join("freeborn-mesh/state.json");
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local/state/freeborn-mesh/state.json")
}

async fn load_network_runtime() -> Result<Option<Arc<NetworkRuntime>>> {
    let Ok(listen) = std::env::var("FREEBORN_MESH_LISTEN") else {
        return Ok(None);
    };
    let listen_address: SocketAddr = listen.parse().context("invalid FREEBORN_MESH_LISTEN")?;
    if !is_private_or_local(listen_address.ip()) {
        anyhow::bail!("Mesh listener must bind to a local or private address");
    }
    let seed_path = required_path("FREEBORN_MESH_IDENTITY_SEED")?;
    let certificate_path = required_path("FREEBORN_MESH_TLS_CERT")?;
    let key_path = required_path("FREEBORN_MESH_TLS_KEY")?;
    let metadata = fs::symlink_metadata(&seed_path)?;
    if !metadata.file_type().is_file() || metadata.len() != 32 {
        anyhow::bail!("Mesh identity seed must be a regular 32-byte file");
    }
    secure_file_permissions(&metadata)?;
    let seed: [u8; 32] = fs::read(&seed_path)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Mesh identity seed must contain 32 bytes"))?;
    let identity = Arc::new(Identity::from_seed(seed));

    let certificate_file = fs::File::open(certificate_path)?;
    let certificates = rustls_pemfile::certs(&mut BufReader::new(certificate_file))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if certificates.is_empty() {
        anyhow::bail!("Mesh TLS certificate file is empty");
    }
    let key_metadata = fs::symlink_metadata(&key_path)?;
    if !key_metadata.file_type().is_file() {
        anyhow::bail!("Mesh TLS key must be a regular file");
    }
    secure_file_permissions(&key_metadata)?;
    let key = rustls_pemfile::private_key(&mut BufReader::new(fs::File::open(key_path)?))?
        .context("Mesh TLS key file is empty")?;
    let quic_enabled = match std::env::var("FREEBORN_MESH_QUIC").as_deref() {
        Ok("off") => false,
        Ok("on") | Err(std::env::VarError::NotPresent) => true,
        _ => anyhow::bail!("FREEBORN_MESH_QUIC must be on or off"),
    };
    let tcp_listener = TcpListener::bind(listen_address).await?;
    let listen_address = tcp_listener.local_addr()?;
    let quic_listener = if quic_enabled {
        Some(Arc::new(QuicTransport::server(
            listen_address,
            certificates.clone(),
            key.clone_key(),
        )?))
    } else {
        None
    };
    let listener = TlsTcpTransport::server(tcp_listener, certificates, key)?;
    Ok(Some(Arc::new(NetworkRuntime {
        identity,
        listener: Arc::new(listener),
        quic_listener,
        listen_address,
        active_sessions: Arc::new(AtomicUsize::new(0)),
    })))
}

fn required_path(name: &str) -> Result<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("{name} is required when FREEBORN_MESH_LISTEN is set"))
}

fn is_private_or_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            address.is_private() || address.is_loopback() || address.is_link_local()
        }
        IpAddr::V6(address) => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
    }
}

fn parse_peer_id(value: &str) -> Option<PeerId> {
    let bytes = value.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut peer_id = [0; 32];
    for (index, offset) in (0..bytes.len()).step_by(2).enumerate() {
        peer_id[index] = (hex_value(bytes[offset])? << 4) | hex_value(bytes[offset + 1])?;
    }
    Some(PeerId(peer_id))
}

fn peer_id_string(peer_id: PeerId) -> String {
    peer_id.0.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn load_state(path: &Path) -> std::io::Result<State> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "state path needs a parent",
        )
    })?;
    ensure_private_parent(parent)?;
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(error) => Err(error),
        Ok(metadata) => {
            if !metadata.file_type().is_file() || metadata.len() > MAX_STATE_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Mesh state path is not a regular bounded file",
                ));
            }
            secure_file_permissions(&metadata)?;
            let bytes = fs::read(path)?;
            let saved: SavedState = serde_json::from_slice(&bytes).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Mesh state file is corrupt",
                )
            })?;
            State::try_from(saved)
        }
    }
}

fn persist_state(path: &Path, state: &State) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "state path needs a parent",
        )
    })?;
    ensure_private_parent(parent)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.file_type().is_file() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Mesh state path is not a regular file",
                ));
            }
            secure_file_permissions(&metadata)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let bytes = serde_json::to_vec(&SavedState {
        version: 1,
        paired_peers: state.paired_peers.clone(),
        relay_enabled: state.relay_enabled,
    })
    .map_err(std::io::Error::other)?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Mesh state exceeds the size limit",
        ));
    }
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let temporary = path.with_extension(format!("tmp-{}-{timestamp}", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        File::open(parent)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn ensure_private_parent(path: &Path) -> std::io::Result<()> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "Mesh state parent contains a symlink or non-directory",
                    ));
                }
                if current == path {
                    verify_private_directory(&metadata)?;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                create_private_directory(&current)?;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(unix)]
fn create_private_directory(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private_directory(path: &Path) -> std::io::Result<()> {
    fs::create_dir(path)
}

#[cfg(unix)]
fn verify_private_directory(metadata: &fs::Metadata) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Mesh state directory permissions are too broad",
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn verify_private_directory(_metadata: &fs::Metadata) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn secure_file_permissions(metadata: &fs::Metadata) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Mesh state file permissions are too broad",
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn secure_file_permissions(_metadata: &fs::Metadata) -> std::io::Result<()> {
    Ok(())
}

fn normalize_peer_id(value: &str) -> Option<String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = value.as_bytes();
    let mut peer_id = [0; 32];
    for (index, offset) in (0..bytes.len()).step_by(2).enumerate() {
        peer_id[index] = (hex_value(bytes[offset])? << 4) | hex_value(bytes[offset + 1])?;
    }
    Identity::verify_peer_id(PeerId(peer_id)).ok()?;
    Some(value.to_ascii_lowercase())
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn error(message: &str) -> Response {
    Response {
        ok: false,
        message: message.into(),
    }
}

trait ReadUntilNewline {
    async fn read_until_newline(&mut self, output: &mut Vec<u8>) -> std::io::Result<usize>;
}

impl<R: AsyncReadExt + Unpin> ReadUntilNewline for R {
    async fn read_until_newline(&mut self, output: &mut Vec<u8>) -> std::io::Result<usize> {
        let mut total = 0;
        let mut byte = [0_u8; 1];
        while total <= MAX_REQUEST_BYTES {
            let read = self.read(&mut byte).await?;
            if read == 0 {
                break;
            }
            total += read;
            output.push(byte[0]);
            if byte[0] == b'\n' {
                break;
            }
        }
        Ok(total)
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::var_os("FREEBORN_MESH_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/freeborn-meshd.sock"));
    prepare_socket_path(&socket).await?;
    let listener = UnixListener::bind(&socket)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    }
    let saved_path = state_path();
    let saved_state = load_state(&saved_path)?;
    let state = Arc::new(Mutex::new(saved_state));
    let path = Arc::new(saved_path);
    let network = load_network_runtime().await?;
    if let Some(network) = &network {
        tracing::info!(
            peer = %peer_id_string(network.identity.peer_id()),
            listen = %network.listen_address,
            "authenticated peer transport ready"
        );
        tokio::spawn(run_incoming(Arc::clone(network), Arc::clone(&state)));
    }
    loop {
        let (stream, _) = listener.accept().await?;
        let state = Arc::clone(&state);
        let path = Arc::clone(&path);
        let network = network.clone();
        tokio::spawn(async move {
            if let Err(error) = handle(stream, state, path, network).await {
                tracing::debug!(error = %error, "local IPC request failed");
            }
        });
    }
}

async fn prepare_socket_path(socket: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::FileTypeExt;
    match std::fs::symlink_metadata(socket) {
        Ok(metadata) => {
            if !metadata.file_type().is_socket() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "Mesh socket path exists and is not a Unix socket",
                ));
            }
            match UnixStream::connect(socket).await {
                Ok(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AddrInUse,
                        "another Mesh daemon is already listening on this socket",
                    ));
                }
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {}
                Err(error) => return Err(error),
            }
            let current = std::fs::symlink_metadata(socket)?;
            if !current.file_type().is_socket() || !same_file(&metadata, &current) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "Mesh socket path changed during startup",
                ));
            }
            std::fs::remove_file(socket)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

#[cfg(unix)]
fn same_file(first: &fs::Metadata, second: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    first.dev() == second.dev() && first.ino() == second.ino()
}

#[cfg(not(unix))]
fn same_file(_first: &fs::Metadata, _second: &fs::Metadata) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::FileTypeExt;

    fn temporary_state_path(label: &str) -> PathBuf {
        fs::canonicalize(std::env::temp_dir())
            .unwrap_or_else(|_| std::env::temp_dir())
            .join(format!(
                "mesh-daemon-{label}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |duration| duration.as_nanos())
            ))
            .join("state.json")
    }

    #[test]
    fn peer_transport_rejects_public_addresses() {
        assert!(is_private_or_local("127.0.0.1".parse().unwrap()));
        assert!(is_private_or_local("172.31.243.3".parse().unwrap()));
        assert!(!is_private_or_local("8.8.8.8".parse().unwrap()));
        assert!(!is_private_or_local(
            "2001:4860:4860::8888".parse().unwrap()
        ));
    }

    #[tokio::test]
    async fn direct_is_default_and_relay_toggle_reports_policy_only() {
        let state = Mutex::new(State::default());
        let path = temporary_state_path("mode");
        let direct = dispatch(
            Request {
                command: "status".into(),
                value: None,
            },
            &state,
            &path,
        )
        .await;
        assert!(direct.message.contains("mode=direct; relay_preference=off"));
        assert!(direct.message.contains("transport_session=not_started"));

        let relay = dispatch(
            Request {
                command: "relay".into(),
                value: Some("on".into()),
            },
            &state,
            &path,
        )
        .await;
        assert!(relay.ok);
        assert!(relay.message.contains("transport_session=not_started"));

        let status = dispatch(
            Request {
                command: "status".into(),
                value: None,
            },
            &state,
            &path,
        )
        .await;
        assert!(status.message.contains("mode=direct; relay_preference=on"));
        if let Some(parent) = path.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }

    #[tokio::test]
    async fn pairing_accepts_only_hex_peer_ids_and_deduplicates() {
        let state = Mutex::new(State::default());
        let path = temporary_state_path("pair");
        let identity = Identity::from_seed([5; 32]);
        let peer = identity.peer_id().0;
        let peer_id = peer
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let upper = peer_id.to_ascii_uppercase();
        for peer_id in [peer_id, upper] {
            assert!(
                dispatch(
                    Request {
                        command: "pair".into(),
                        value: Some(peer_id),
                    },
                    &state,
                    &path,
                )
                .await
                .ok
            );
        }
        assert_eq!(state.lock().await.paired_peers.len(), 1);
        let invalid = dispatch(
            Request {
                command: "pair".into(),
                value: Some("not-a-peer".into()),
            },
            &state,
            &path,
        )
        .await;
        assert!(!invalid.ok);
        if let Some(parent) = path.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn state_survives_restart_with_private_file_permissions() -> std::io::Result<()> {
        let directory = fs::canonicalize(std::env::temp_dir())?
            .join(format!("mesh-daemon-restart-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let path = directory.join("state.json");
        let identity = Identity::from_seed([8; 32]);
        let peer = identity
            .peer_id()
            .0
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let state = State {
            paired_peers: HashSet::from([peer]),
            relay_enabled: true,
            last_session: None,
        };
        persist_state(&path, &state)?;
        let restored = load_state(&path)?;
        assert_eq!(restored.paired_peers, state.paired_peers);
        assert!(restored.relay_enabled);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&directory)?.permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        }
        fs::remove_dir_all(directory)
    }

    #[test]
    fn corrupt_or_invalid_state_is_rejected() -> std::io::Result<()> {
        let directory = fs::canonicalize(std::env::temp_dir())?
            .join(format!("mesh-daemon-corrupt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        create_private_directory(&directory)?;
        let path = directory.join("state.json");
        fs::write(&path, b"{broken")?;
        assert!(load_state(&path).is_err());

        fs::write(
            &path,
            br#"{"version":1,"paired_peers":["not-a-peer"],"relay_enabled":false}"#,
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        }
        assert!(load_state(&path).is_err());
        let identity = Identity::from_seed([11; 32]);
        let peer = identity
            .peer_id()
            .0
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        fs::write(
            &path,
            serde_json::to_vec(&SavedState {
                version: 1,
                paired_peers: HashSet::from([peer]),
                relay_enabled: false,
            })
            .map_err(std::io::Error::other)?,
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
            assert!(load_state(&path).is_err());
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        }
        assert!(load_state(&path).is_ok());
        fs::remove_dir_all(directory)
    }

    #[test]
    fn existing_parent_permissions_are_not_changed_and_symlink_is_rejected() -> std::io::Result<()>
    {
        let base = fs::canonicalize(std::env::temp_dir())?
            .join(format!("mesh-daemon-parent-check-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base)?;
        let parent = base.join("existing");
        fs::create_dir(&parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&parent, fs::Permissions::from_mode(0o755))?;
            assert!(ensure_private_parent(&parent).is_err());
            assert_eq!(fs::metadata(&parent)?.permissions().mode() & 0o777, 0o755);

            let target = base.join("private-target");
            create_private_directory(&target)?;
            let link = base.join("linked-parent");
            std::os::unix::fs::symlink(&target, &link)?;
            assert!(ensure_private_parent(&link).is_err());
            assert_eq!(fs::metadata(&target)?.permissions().mode() & 0o777, 0o700);
        }
        fs::remove_dir_all(base)
    }

    #[tokio::test]
    async fn socket_setup_refuses_files_and_active_sockets() -> std::io::Result<()> {
        let directory = fs::canonicalize(std::env::temp_dir())?
            .join(format!("mesh-daemon-socket-check-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        create_private_directory(&directory)?;
        let file_path = directory.join("regular-file");
        fs::write(&file_path, b"keep")?;
        assert!(prepare_socket_path(&file_path).await.is_err());
        assert_eq!(fs::read(&file_path)?, b"keep");

        let socket_path = directory.join("active.sock");
        let listener = UnixListener::bind(&socket_path)?;
        assert!(prepare_socket_path(&socket_path).await.is_err());
        assert!(fs::symlink_metadata(&socket_path)?.file_type().is_socket());
        drop(listener);
        fs::remove_dir_all(directory)
    }
}
