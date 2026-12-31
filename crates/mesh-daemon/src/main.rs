mod lan;
mod messages;

use anyhow::{Context, Result};
use mesh_ipc::{
    IPC_PROTOCOL_VERSION, MAX_REQUEST_BYTES, Request, Response, SendPayload, StatusReport,
    resolve_socket_path,
};

fn message_store() -> &'static messages::MessageStore {
    static MESSAGES: std::sync::OnceLock<messages::MessageStore> = std::sync::OnceLock::new();
    MESSAGES.get_or_init(messages::MessageStore::new_ram_only)
}

fn lan_discovery() -> &'static lan::LanDiscovery {
    static LAN: std::sync::OnceLock<lan::LanDiscovery> = std::sync::OnceLock::new();
    LAN.get_or_init(lan::LanDiscovery::new)
}

static AUTO_PEER_ID: std::sync::OnceLock<PeerId> = std::sync::OnceLock::new();

fn read_verified_seed(seed_path: &Path) -> Result<zeroize::Zeroizing<[u8; 32]>> {
    let metadata = fs::symlink_metadata(seed_path)
        .with_context(|| format!("failed to inspect identity seed {}", seed_path.display()))?;
    if !metadata.file_type().is_file() || metadata.len() != 32 {
        anyhow::bail!(
            "Mesh identity seed {} must be a regular 32-byte file",
            seed_path.display()
        );
    }
    secure_file_permissions(&metadata)
        .with_context(|| format!("insecure permissions on {}", seed_path.display()))?;
    let bytes = zeroize::Zeroizing::new(
        fs::read(seed_path)
            .with_context(|| format!("failed to read identity seed {}", seed_path.display()))?,
    );
    let seed: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| anyhow::anyhow!("Mesh identity seed must contain exactly 32 bytes"))?;
    Ok(zeroize::Zeroizing::new(seed))
}

fn load_or_create_seed_file(state_dir: &Path) -> Result<(PathBuf, zeroize::Zeroizing<[u8; 32]>)> {
    if let Some(seed_path) = std::env::var_os("FREEBORN_MESH_IDENTITY_SEED").map(PathBuf::from) {
        let seed = read_verified_seed(&seed_path)?;
        return Ok((seed_path, seed));
    }

    let seed_path = state_dir.join("identity.seed");
    if fs::symlink_metadata(&seed_path).is_ok() {
        let seed = read_verified_seed(&seed_path)?;
        return Ok((seed_path, seed));
    }

    let mut seed = zeroize::Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *seed)
        .map_err(|err| anyhow::anyhow!("OS CSPRNG failed while generating identity seed: {err}"))?;

    ensure_private_parent(state_dir).with_context(|| {
        format!(
            "failed to prepare identity directory {}",
            state_dir.display()
        )
    })?;
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&seed_path)
        .with_context(|| format!("failed to create identity seed {}", seed_path.display()))?;
    file.write_all(&*seed)
        .with_context(|| format!("failed to write identity seed {}", seed_path.display()))?;
    file.sync_all()
        .with_context(|| format!("failed to sync identity seed {}", seed_path.display()))?;
    Ok((seed_path, seed))
}

fn load_or_create_auto_peer_id(state_path: &Path) -> Result<PeerId> {
    let parent = state_path
        .parent()
        .context("Mesh state path must have a parent directory for identity.seed")?;
    let (_, seed) = load_or_create_seed_file(parent)?;
    Ok(Identity::from_seed(*seed).peer_id())
}

fn cert_sha256_fingerprint(certs: &[rustls::pki_types::CertificateDer<'_>]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(certs[0].as_ref());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn is_allowed_direct_port(port: u16) -> bool {
    port == 443 || port >= 1024
}

fn is_allowed_listen_port(port: u16) -> bool {
    port == 0 || is_allowed_direct_port(port)
}

fn ensure_auto_tls_certs(state_dir: &Path) -> Result<(PathBuf, PathBuf)> {
    let cert_path = state_dir.join("tls.crt");
    let key_path = state_dir.join("tls.key");
    let cert_meta = fs::symlink_metadata(&cert_path);
    let key_meta = fs::symlink_metadata(&key_path);
    match (cert_meta, key_meta) {
        (Ok(cm), Ok(km)) => {
            if !cm.file_type().is_file() {
                anyhow::bail!(
                    "Mesh TLS certificate {} must be a regular file",
                    cert_path.display()
                );
            }
            if !km.file_type().is_file() {
                anyhow::bail!("Mesh TLS key {} must be a regular file", key_path.display());
            }
            secure_file_permissions(&km)
                .with_context(|| format!("insecure permissions on {}", key_path.display()))?;
            return Ok((cert_path, key_path));
        }
        (Ok(_), Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            anyhow::bail!(
                "Mesh TLS certificate {} exists without matching key {}",
                cert_path.display(),
                key_path.display()
            );
        }
        (Err(e), Ok(_)) if e.kind() == std::io::ErrorKind::NotFound => {
            anyhow::bail!(
                "Mesh TLS key {} exists without matching certificate {}",
                key_path.display(),
                cert_path.display()
            );
        }
        (Err(e), Err(k))
            if e.kind() == std::io::ErrorKind::NotFound
                && k.kind() == std::io::ErrorKind::NotFound => {}
        (Err(e), _) => {
            return Err(e).with_context(|| format!("failed to inspect {}", cert_path.display()));
        }
        (_, Err(e)) => {
            return Err(e).with_context(|| format!("failed to inspect {}", key_path.display()));
        }
    }

    ensure_private_parent(state_dir)
        .with_context(|| format!("failed to prepare TLS directory {}", state_dir.display()))?;
    let sans = vec![
        "localhost".to_owned(),
        "127.0.0.1".to_owned(),
        "::1".to_owned(),
    ];
    let certified = rcgen::generate_simple_self_signed(sans)
        .map_err(|err| anyhow::anyhow!("failed to generate self-signed TLS certificate: {err}"))?;
    let key_pem = zeroize::Zeroizing::new(certified.signing_key.serialize_pem());
    let cert_pem = certified.cert.pem();

    let mut key_opts = OpenOptions::new();
    key_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        key_opts.mode(0o600);
    }
    let mut key_file = key_opts
        .open(&key_path)
        .with_context(|| format!("failed to create TLS key {}", key_path.display()))?;
    key_file
        .write_all(key_pem.as_bytes())
        .with_context(|| format!("failed to write TLS key {}", key_path.display()))?;
    key_file
        .sync_all()
        .with_context(|| format!("failed to sync TLS key {}", key_path.display()))?;

    let mut cert_opts = OpenOptions::new();
    cert_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        cert_opts.mode(0o644);
    }
    let cert_result = (|| -> Result<()> {
        let mut cert_file = cert_opts
            .open(&cert_path)
            .with_context(|| format!("failed to create TLS certificate {}", cert_path.display()))?;
        cert_file
            .write_all(cert_pem.as_bytes())
            .with_context(|| format!("failed to write TLS certificate {}", cert_path.display()))?;
        cert_file
            .sync_all()
            .with_context(|| format!("failed to sync TLS certificate {}", cert_path.display()))?;
        Ok(())
    })();
    if let Err(err) = cert_result {
        let _ = fs::remove_file(&key_path);
        return Err(err);
    }
    Ok((cert_path, key_path))
}

fn effective_local_peer_id(network: Option<&NetworkRuntime>) -> Option<PeerId> {
    network
        .map(|n| n.identity.peer_id())
        .or_else(|| AUTO_PEER_ID.get().copied())
}
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{BufReader, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UnixListener, UnixStream},
    sync::{Mutex, RwLock, mpsc, oneshot},
};
use weave_crypto::Identity;
use weave_proto::PeerId;
use weave_transport::{
    PeerSession, QuicTransport, TlsTcpTransport, Transport, TransportKind, happy_eyeballs,
    pem::{is_private_or_local, load_certificates, load_private_key, trust_anchors},
};
use weave_tun::{TunDevice, create_device};

const MAX_STATE_BYTES: u64 = 64 * 1024;

#[derive(Clone, Default)]
struct State {
    operator_managed: bool,
    paired_peers: HashSet<String>,
    relay_enabled: bool,
    last_session: Option<SessionStatus>,
}

#[derive(Clone)]
struct SessionStatus {
    peer_id: String,
    transport: String,
    route: String,
    key_exchange: String,
    key_exchange_evidence: String,
}

fn format_transport_session(
    active_sessions: usize,
    last_session: Option<&SessionStatus>,
) -> String {
    match (active_sessions, last_session) {
        (0, Some(session)) => format!(
            "inactive; last_authenticated_session=authenticated peer={} transport={} route={} kex={} evidence={}",
            session.peer_id,
            session.transport,
            session.route,
            session.key_exchange,
            session.key_exchange_evidence
        ),
        (_, Some(session)) => format!(
            "authenticated peer={} transport={} route={} kex={} evidence={}",
            session.peer_id,
            session.transport,
            session.route,
            session.key_exchange,
            session.key_exchange_evidence
        ),
        (_, None) => "not_started".into(),
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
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
    cert_path: PathBuf,
    cert_fingerprint: String,
    active_sessions: Arc<AtomicUsize>,
    relay: Option<Arc<RelayRuntime>>,
    relay_sessions: Arc<Mutex<HashMap<String, mpsc::Sender<SessionCommand>>>>,
    relay_workers: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    last_session: Arc<Mutex<Option<SessionStatus>>>,
    tun: Option<Arc<TunDevice>>,
    tun_local_address: Option<IpAddr>,
    tun_mode: Option<String>,
    tun_peer_routes: Arc<RwLock<HashMap<String, IpAddr>>>,
    tun_dispatcher_started: AtomicBool,
}

struct RelayRuntime {
    address: SocketAddr,
    client: QuicTransport,
    token: Option<Vec<u8>>,
}

enum SessionCommand {
    Text {
        message: String,
        response: oneshot::Sender<std::result::Result<String, String>>,
    },
    Packet(Vec<u8>),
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
            operator_managed: false,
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
    {
        let current = state.lock().await;
        if current.operator_managed && current.paired_peers.is_empty() {
            return error("operator policy invalid; networking suspended");
        }
    }
    if request.command == "send" {
        return dispatch_send(request.value.as_deref(), state, network).await;
    }
    let mut state = state.lock().await;
    if state.operator_managed
        && matches!(
            request.command.as_str(),
            "pair" | "unpair" | "relay" | "discover" | "messages.clear" | "storage.set_mode"
        )
    {
        return error("operator policy controls pairing, relay, discovery, and message storage");
    }
    match request.command.as_str() {
        "status" if request.value.is_none() => {
            let last_session = match network.as_ref() {
                Some(network) => network.last_session.lock().await.clone(),
                None => state.last_session.clone(),
            };
            let active_sessions = network
                .as_ref()
                .map_or(0, |network| network.active_sessions.load(Ordering::Relaxed));
            Response {
                ok: true,
                message: format_raw_status(
                    &state,
                    network.as_deref(),
                    active_sessions,
                    last_session.as_ref(),
                ),
            }
        }
        "status_json" if request.value.is_none() => {
            let last_session = match network.as_ref() {
                Some(network) => network.last_session.lock().await.clone(),
                None => state.last_session.clone(),
            };
            let active_sessions = network
                .as_ref()
                .map_or(0, |network| network.active_sessions.load(Ordering::Relaxed));
            let raw_status = format_raw_status(
                &state,
                network.as_deref(),
                active_sessions,
                last_session.as_ref(),
            );
            let mut paired_peers: Vec<String> = state.paired_peers.iter().cloned().collect();
            paired_peers.sort();
            let mut tun_peer_routes = match network.as_ref() {
                Some(network) => network
                    .tun_peer_routes
                    .read()
                    .await
                    .iter()
                    .map(|(peer, ip)| format!("{peer}={ip}"))
                    .collect::<Vec<_>>(),
                None => Vec::new(),
            };
            tun_peer_routes.sort();
            let relay_state = if !state.relay_enabled {
                "disabled"
            } else if network.as_ref().is_none_or(|n| n.relay.is_none()) {
                "unconfigured"
            } else if active_sessions > 0
                && last_session.as_ref().is_some_and(|s| s.route == "relay")
            {
                "connected"
            } else {
                "awaiting_session"
            };
            let report = StatusReport {
                state: "ready".into(),
                protocol_version: IPC_PROTOCOL_VERSION,
                peer_id: effective_local_peer_id(network.as_deref()).map(peer_id_string),
                paired_peers,
                relay_enabled: state.relay_enabled,
                relay_state: relay_state.into(),
                policy_managed: state.operator_managed,
                quic_enabled: network.as_ref().is_some_and(|n| n.quic_listener.is_some()),
                transport_session: format_transport_session(active_sessions, last_session.as_ref()),
                last_negotiated_group: last_session.as_ref().map(|s| s.key_exchange.clone()),
                tun_address: network
                    .as_ref()
                    .and_then(|n| n.tun_local_address)
                    .map(|ip| ip.to_string()),
                tun_mode: network.as_ref().and_then(|n| n.tun_mode.clone()),
                tun_peer_routes,
                listen_addr: network.as_ref().map(|n| n.listen_address.to_string()),
                cert_fingerprint: network.as_ref().map(|n| n.cert_fingerprint.clone()),
                raw_status,
            };
            match serde_json::to_string(&report) {
                Ok(message) => Response { ok: true, message },
                Err(_) => error("could not serialize daemon status"),
            }
        }
        "pair" => {
            match request.value.as_deref().and_then(normalize_peer_id) {
                Some(peer_id) => {
                    let mut updated = state.clone();
                    updated.paired_peers.insert(peer_id);
                    let next_auto_routes = if updated.relay_enabled
                        && let Some(network) = network.as_ref()
                        && matches!(network.tun_mode.as_deref(), Some("auto4" | "auto6"))
                        && let Some(local) = network.tun_local_address
                    {
                        match auto_routes(local, &updated.paired_peers) {
                            Ok(routes) => Some(routes),
                            Err(route_error) => {
                                return error(&format!(
                                    "could not compute automatic TUN routes: {route_error}"
                                ));
                            }
                        }
                    } else {
                        None
                    };
                    if persist_state(path, &updated).is_err() {
                        return error("could not safely save Mesh state");
                    }
                    *state = updated;
                    if let (Some(network), Some(routes)) = (network.as_ref(), next_auto_routes) {
                        *network.tun_peer_routes.write().await = routes;
                    }
                    if state.relay_enabled
                        && let Some(network) = network.as_ref()
                        && let Err(start_error) =
                            start_relay_workers(network, state.paired_peers.clone()).await
                    {
                        return error(&format!("could not start relay session: {start_error}"));
                    }
                    Response {
                    ok: true,
                    message: "peer added to the local pairing allowlist; transport_session=not_started".into(),
                }
                }
                None => error("pair requires a 64-character hexadecimal PeerId"),
            }
        }
        "discover" => match request.value.as_deref() {
            Some("on") => {
                let local_peer = effective_local_peer_id(network.as_deref()).map(peer_id_string);
                let host = std::env::var("HOSTNAME")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Mesh Device".to_owned());
                let listen_addr = network.as_ref().map(|n| n.listen_address.to_string());
                let cert_fingerprint = network.as_ref().map(|n| n.cert_fingerprint.clone());
                lan_discovery().set_enabled(true, local_peer, host, listen_addr, cert_fingerprint);
                Response {
                    ok: true,
                    message: "LAN discovery enabled".into(),
                }
            }
            Some("off") => {
                lan_discovery().set_enabled(false, None, String::new(), None, None);
                Response {
                    ok: true,
                    message: "LAN discovery disabled".into(),
                }
            }
            _ => error("discover requires 'on' or 'off'"),
        },
        "nearby" if request.value.is_none() => {
            let list = lan_discovery().list_nearby();
            match serde_json::to_string(&list) {
                Ok(message) => Response { ok: true, message },
                Err(_) => error("could not serialize nearby peers"),
            }
        }
        "messages.list" => {
            let peer_filter = request
                .value
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let list = message_store().list(peer_filter);
            match serde_json::to_string(&list) {
                Ok(message) => Response { ok: true, message },
                Err(_) => error("could not serialize messages"),
            }
        }
        "messages.clear" => {
            let peer_filter = request
                .value
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let cleared = message_store().clear(peer_filter);
            Response {
                ok: true,
                message: format!("cleared {cleared} messages"),
            }
        }
        "storage.get_mode" if request.value.is_none() => {
            let status = message_store().storage_status();
            match serde_json::to_string(&status) {
                Ok(message) => Response { ok: true, message },
                Err(_) => error("could not serialize storage mode"),
            }
        }
        "storage.set_mode" => {
            let Some(raw) = request.value.as_deref() else {
                return error("storage.set_mode requires a JSON payload");
            };
            let Ok(req) = serde_json::from_str::<mesh_ipc::StorageSetRequest>(raw) else {
                return error("invalid storage.set_mode payload");
            };
            match message_store().set_mode(req.mode, req.migrate, req.wipe_disk) {
                Ok(status) => match serde_json::to_string(&status) {
                    Ok(message) => Response { ok: true, message },
                    Err(_) => error("could not serialize storage mode"),
                },
                Err(err) => error(&format!("could not update storage mode: {err}")),
            }
        }
        "unpair" => match request.value.as_deref().and_then(normalize_peer_id) {
            Some(peer_id) => {
                let mut updated = state.clone();
                if !updated.paired_peers.remove(&peer_id) {
                    return error("peer is not in the local pairing allowlist");
                }
                let next_auto_routes = if updated.relay_enabled
                    && let Some(network) = network.as_ref()
                    && matches!(network.tun_mode.as_deref(), Some("auto4" | "auto6"))
                    && let Some(local) = network.tun_local_address
                {
                    match auto_routes(local, &updated.paired_peers) {
                        Ok(routes) => Some(routes),
                        Err(route_error) => {
                            return error(&format!(
                                "could not compute automatic TUN routes: {route_error}"
                            ));
                        }
                    }
                } else {
                    None
                };
                if persist_state(path, &updated).is_err() {
                    return error("could not safely save Mesh state");
                }
                *state = updated;
                if let (Some(network), Some(routes)) = (network.as_ref(), next_auto_routes) {
                    *network.tun_peer_routes.write().await = routes;
                }
                if let Some(network) = network.as_ref() {
                    retain_workers(network, &state.paired_peers).await;
                }
                Response {
                    ok: true,
                    message: "peer removed from the local pairing allowlist".into(),
                }
            }
            None => error("unpair requires a 64-character hexadecimal PeerId"),
        },
        "relay" => match request.value.as_deref() {
            Some("on") => {
                let Some(network) = network.as_ref() else {
                    return error(
                        "relay mode requires a configured Mesh network; preference unchanged",
                    );
                };
                if network.relay.is_none() {
                    return error(
                        "relay mode requires configured operator relay details; preference unchanged",
                    );
                }
                let mut updated = state.clone();
                updated.relay_enabled = true;
                if persist_state(path, &updated).is_err() {
                    return error("could not safely save Mesh state");
                }
                let paired_peers = updated.paired_peers.clone();
                *state = updated;
                if let Err(start_error) = start_relay_workers(network, paired_peers).await {
                    return error(&format!("could not start relay sessions: {start_error}"));
                }
                Response {
                        ok: true,
                        message: "relay preference enabled; direct transport disabled for outgoing sends; awaiting authenticated relay sessions".into(),
                    }
            }
            Some("off") => {
                let mut updated = state.clone();
                updated.relay_enabled = false;
                if persist_state(path, &updated).is_err() {
                    return error("could not safely save Mesh state");
                }
                *state = updated;
                if let Some(network) = network.as_ref() {
                    stop_relay_workers(network).await;
                }
                Response {
                    ok: true,
                    message: "relay preference disabled; direct mode selected".into(),
                }
            }
            _ => error("relay requires on or off"),
        },
        _ => error("unsupported or invalid command"),
    }
}

async fn dispatch_send(
    value: Option<&str>,
    state: &Mutex<State>,
    network: Option<Arc<NetworkRuntime>>,
) -> Response {
    let Some(value) = value else {
        return error("send request is missing its payload");
    };
    let request: SendPayload = match serde_json::from_str(value) {
        Ok(request) => request,
        Err(_) => return error("send request is invalid"),
    };
    let Some(peer_id_text) = normalize_peer_id(&request.peer_id) else {
        return error("send requires a valid paired PeerId");
    };
    let (relay_enabled, paired) = {
        let current = state.lock().await;
        (
            current.relay_enabled,
            current.paired_peers.contains(&peer_id_text),
        )
    };
    if !paired {
        return error("peer is not paired");
    }
    if request.message.is_empty() || request.message.len() > 1_800 {
        return error("message must be between 1 and 1800 bytes");
    }
    let Some(network) = network else {
        if relay_enabled {
            return error("relay mode enabled without configured relay; send refused");
        }
        message_store().push_with_ttl(
            &peer_id_text,
            "out",
            &request.message,
            "local",
            request.ttl_secs,
        );
        return Response {
            ok: true,
            message: "saved locally in message store (no remote transport configured)".into(),
        };
    };
    if relay_enabled {
        if request.address.is_some()
            || request.server_name.is_some()
            || request.peer_certificate_pem.is_some()
        {
            return error("relay mode rejects direct peer address and certificate fields");
        }
        let sender = network
            .relay_sessions
            .lock()
            .await
            .get(&peer_id_text)
            .cloned();
        let Some(sender) = sender else {
            return error("authenticated relay session is not ready; direct fallback was refused");
        };
        let (response_sender, response_receiver) = oneshot::channel();
        let outbound_text = request.message.clone();
        let outbound_ttl = request.ttl_secs;
        if sender
            .send(SessionCommand::Text {
                message: request.message,
                response: response_sender,
            })
            .await
            .is_err()
        {
            return error("authenticated relay session closed; direct fallback was refused");
        }
        return match tokio::time::timeout(Duration::from_secs(12), response_receiver).await {
            Ok(Ok(Ok(message))) => {
                message_store().push_with_ttl(
                    &peer_id_text,
                    "out",
                    &outbound_text,
                    "relay",
                    outbound_ttl,
                );
                Response { ok: true, message }
            }
            Ok(Ok(Err(message))) => error(&message),
            Ok(Err(_)) => error("authenticated relay session closed; direct fallback was refused"),
            Err(_) => error("relay send timed out; direct fallback was refused"),
        };
    }
    let Some(address) = request.address else {
        return error("direct mode requires a peer address");
    };
    let Some(server_name) = request.server_name else {
        return error("direct mode requires a peer TLS name");
    };
    let Some(peer_certificate_pem) = request.peer_certificate_pem else {
        return error("direct mode requires a pinned peer certificate");
    };
    if !is_private_or_local(address.ip()) {
        return error("public peer addresses are disabled");
    }
    if !is_allowed_direct_port(address.port()) {
        return error("peer transport must use port 443 or an unprivileged port (>= 1024)");
    }
    if server_name.is_empty() || server_name.len() > 253 {
        return error("direct peer TLS name is invalid");
    }
    let expected_peer = match parse_peer_id(&peer_id_text) {
        Some(peer_id) => peer_id,
        None => return error("paired PeerId is invalid"),
    };
    let Ok(roots) = trust_anchors(peer_certificate_pem.as_bytes()) else {
        return error("peer certificate is invalid");
    };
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
        happy_eyeballs(&quic, &tcp, address, Duration::from_millis(350)),
    )
    .await
    {
        Ok(Ok(link)) => link,
        Ok(Err(transport_error)) => {
            return error(&format!("peer transport failed: {transport_error}"));
        }
        Err(_) => return error("peer transport connection timed out"),
    };
    let session = match PeerSession::initiate(link, &network.identity, expected_peer).await {
        Ok(session) => session,
        Err(auth_error) => {
            return error(&format!("peer authentication failed: {auth_error}"));
        }
    };
    let Some((key_exchange, evidence)) = session_key_exchange(&session) else {
        return error("peer transport did not establish the required hybrid group");
    };
    let _active_session = ActiveSession::begin(&network.active_sessions);
    *network.last_session.lock().await = Some(SessionStatus {
        peer_id: peer_id_text.clone(),
        transport: transport_name(session.transport_kind()).into(),
        route: "direct".into(),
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
    message_store().push_with_ttl(
        &peer_id_text,
        "out",
        &request.message,
        "direct",
        request.ttl_secs,
    );
    Response {
        ok: true,
        message: format!(
            "authenticated peer={peer_id_text} transport={} kex={key_exchange} evidence={evidence} route=direct ack=received",
            transport_name(session.transport_kind())
        ),
    }
}

const RELAY_TEXT_MAGIC: &[u8] = b"weave-text-v2\0";

enum RelayTextPacket {
    Request { id: u64, message: String },
    Ack { id: u64 },
}

fn encode_relay_request(id: u64, message: &str) -> Vec<u8> {
    let mut payload = Vec::with_capacity(RELAY_TEXT_MAGIC.len() + 9 + message.len());
    payload.extend_from_slice(RELAY_TEXT_MAGIC);
    payload.push(1);
    payload.extend_from_slice(&id.to_be_bytes());
    payload.extend_from_slice(message.as_bytes());
    payload
}

fn encode_relay_ack(id: u64) -> Vec<u8> {
    let mut payload = Vec::with_capacity(RELAY_TEXT_MAGIC.len() + 9);
    payload.extend_from_slice(RELAY_TEXT_MAGIC);
    payload.push(2);
    payload.extend_from_slice(&id.to_be_bytes());
    payload
}

fn decode_relay_text(payload: &[u8]) -> Option<RelayTextPacket> {
    if !payload.starts_with(RELAY_TEXT_MAGIC) {
        return None;
    }
    let offset = RELAY_TEXT_MAGIC.len();
    if payload.len() < offset + 9 {
        return None;
    }
    let id = u64::from_be_bytes(payload[offset + 1..offset + 9].try_into().ok()?);
    match payload[offset] {
        1 => Some(RelayTextPacket::Request {
            id,
            message: std::str::from_utf8(&payload[offset + 9..]).ok()?.to_owned(),
        }),
        2 if payload.len() == offset + 9 => Some(RelayTextPacket::Ack { id }),
        _ => None,
    }
}

async fn start_relay_workers(
    network: &Arc<NetworkRuntime>,
    paired_peers: HashSet<String>,
) -> Result<()> {
    let relay = network
        .relay
        .as_ref()
        .context("operator relay configuration is missing")?
        .clone();
    if let Some(device) = network.tun.as_ref()
        && network
            .tun_dispatcher_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
    {
        tokio::spawn(run_tun_dispatcher(
            Arc::clone(device),
            Arc::clone(&network.relay_sessions),
            Arc::clone(&network.tun_peer_routes),
            network.tun_local_address,
        ));
    }
    let local_peer = network.identity.peer_id();
    let mut workers = network.relay_workers.lock().await;
    for peer_text in paired_peers {
        if workers.contains_key(&peer_text) {
            continue;
        }
        let Some(peer_id) = parse_peer_id(&peer_text) else {
            continue;
        };
        let tun_peer_address = network
            .tun_peer_routes
            .read()
            .await
            .get(&peer_text)
            .copied();
        let task = tokio::spawn(run_relay_worker(RelayWorker {
            peer_text: peer_text.clone(),
            local_peer,
            remote_peer: peer_id,
            identity: Arc::clone(&network.identity),
            relay: relay.clone(),
            sessions: Arc::clone(&network.relay_sessions),
            active_sessions: Arc::clone(&network.active_sessions),
            last_session: Arc::clone(&network.last_session),
            tun: network.tun.clone(),
            tun_local_address: network.tun_local_address,
            tun_peer_address,
        }));
        workers.insert(peer_text, task);
    }
    Ok(())
}

async fn stop_relay_workers(network: &NetworkRuntime) {
    retain_workers(network, &HashSet::new()).await;
}

async fn retain_workers(network: &NetworkRuntime, allowed: &HashSet<String>) {
    let mut workers = network.relay_workers.lock().await;
    let removed: Vec<_> = workers
        .keys()
        .filter(|id| !allowed.contains(*id))
        .cloned()
        .collect();
    for id in removed {
        if let Some(task) = workers.remove(&id) {
            task.abort();
            let _ = task.await;
        }
    }
    network
        .relay_sessions
        .lock()
        .await
        .retain(|id, _| allowed.contains(id));
    let mut last = network.last_session.lock().await;
    if last.as_ref().is_some_and(|s| !allowed.contains(&s.peer_id)) {
        *last = None;
    }
}

async fn reconcile_relay(
    network: &Arc<NetworkRuntime>,
    state: &Mutex<State>,
    next: State,
) -> Result<()> {
    let mut current = state.lock().await;
    let automatic = matches!(network.tun_mode.as_deref(), Some("auto4" | "auto6"));
    if automatic && let Some(local) = network.tun_local_address {
        *network.tun_peer_routes.write().await = auto_routes(local, &next.paired_peers)?;
    }
    retain_workers(network, &next.paired_peers).await;
    start_relay_workers(network, next.paired_peers.clone()).await?;
    *current = next;
    Ok(())
}

struct RelayWorker {
    peer_text: String,
    local_peer: PeerId,
    remote_peer: PeerId,
    identity: Arc<Identity>,
    relay: Arc<RelayRuntime>,
    sessions: Arc<Mutex<HashMap<String, mpsc::Sender<SessionCommand>>>>,
    active_sessions: Arc<AtomicUsize>,
    last_session: Arc<Mutex<Option<SessionStatus>>>,
    tun: Option<Arc<TunDevice>>,
    tun_local_address: Option<IpAddr>,
    tun_peer_address: Option<IpAddr>,
}

async fn run_relay_worker(worker: RelayWorker) {
    let RelayWorker {
        peer_text,
        local_peer,
        remote_peer,
        identity,
        relay,
        sessions,
        active_sessions,
        last_session,
        tun,
        tun_local_address,
        tun_peer_address,
    } = worker;
    let slot = relay_slot(local_peer, remote_peer);
    loop {
        let attempt = async {
            let link = tokio::time::timeout(
                Duration::from_secs(10),
                relay
                    .client
                    .connect_relay(relay.address, slot, relay.token.as_deref()),
            )
            .await
            .context("relay connection timed out")??;
            let session = if local_peer.0 < remote_peer.0 {
                tokio::time::timeout(
                    Duration::from_secs(10),
                    PeerSession::initiate(link, &identity, remote_peer),
                )
                .await
                .context("relay identity handshake timed out")??
            } else {
                tokio::time::timeout(
                    Duration::from_secs(10),
                    PeerSession::accept(link, &identity, Some(remote_peer)),
                )
                .await
                .context("relay identity handshake timed out")??
            };
            run_relay_session(
                session,
                RelaySessionContext {
                    peer_text: peer_text.clone(),
                    sessions: sessions.clone(),
                    active_sessions: active_sessions.clone(),
                    last_session: last_session.clone(),
                    tun: tun.clone(),
                    tun_local_address,
                    tun_peer_address,
                },
            )
            .await;
            Ok::<(), anyhow::Error>(())
        }
        .await;
        if let Err(error) = attempt {
            tracing::debug!(error = %error, "relay peer session ended");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

struct RelaySessionContext {
    peer_text: String,
    sessions: Arc<Mutex<HashMap<String, mpsc::Sender<SessionCommand>>>>,
    active_sessions: Arc<AtomicUsize>,
    last_session: Arc<Mutex<Option<SessionStatus>>>,
    tun: Option<Arc<TunDevice>>,
    tun_local_address: Option<IpAddr>,
    tun_peer_address: Option<IpAddr>,
}

async fn run_relay_session(session: PeerSession, context: RelaySessionContext) {
    let RelaySessionContext {
        peer_text,
        sessions,
        active_sessions,
        last_session,
        tun,
        tun_local_address,
        tun_peer_address,
    } = context;
    let Some((key_exchange, evidence)) = session_key_exchange(&session) else {
        tracing::warn!(
            peer = %peer_text,
            "relay session did not establish the required hybrid group"
        );
        return;
    };
    *last_session.lock().await = Some(SessionStatus {
        peer_id: peer_text.clone(),
        transport: "quic".into(),
        route: "relay".into(),
        key_exchange: key_exchange.into(),
        key_exchange_evidence: evidence.into(),
    });
    let _active = ActiveSession::begin(&active_sessions);
    let session = Arc::new(session);
    let (incoming_sender, mut incoming) = mpsc::channel::<std::result::Result<Vec<u8>, String>>(32);
    let receive_session = Arc::clone(&session);
    let mut receiver = tokio::task::JoinSet::new();
    receiver.spawn(async move {
        loop {
            let result = receive_session
                .receive_any()
                .await
                .map_err(|error| error.to_string());
            let closed = result.is_err();
            if incoming_sender.send(result).await.is_err() || closed {
                break;
            }
        }
    });
    let (commands, mut command_receiver) = mpsc::channel(8);
    {
        let mut routes = sessions.lock().await;
        routes.insert(peer_text.clone(), commands.clone());
    }
    let mut sequence = 0_u64;
    loop {
        tokio::select! {
            command = command_receiver.recv() => match command {
                Some(SessionCommand::Text { message, response }) => {
                    sequence = sequence.wrapping_add(1);
                    match run_relay_text_send(
                        &session,
                        &mut incoming,
                        tun.as_ref(),
                        (tun_peer_address, tun_local_address),
                        sequence,
                        &message,
                    )
                    .await
                    {
                        Ok(result) => {
                            let _ = response.send(Ok(result));
                        }
                        Err(RelayTextError::InvalidTunPacket) => {
                            let _ = response.send(Err("invalid peer TUN route".into()));
                            tracing::warn!(peer = %peer_text, "peer TUN packet addresses do not match its configured route");
                            break;
                        }
                        Err(RelayTextError::Message(err)) => {
                            let _ = response.send(Err(err));
                        }
                    }
                }
                Some(SessionCommand::Packet(packet)) => {
                    if let Err(error) = session.send_packet(&packet).await {
                        tracing::debug!(error = %error, "could not send encrypted TUN packet");
                        break;
                    }
                }
                None => break,
            },
            message = incoming.recv() => match message {
                Some(Ok(message)) => {
                    if tun.as_ref().is_some_and(|_| looks_like_ip_packet(&message)) {
                        if !is_peer_tun_packet(&message, tun_peer_address, tun_local_address) {
                            tracing::warn!(peer = %peer_text, "peer TUN packet addresses do not match its configured route");
                            break;
                        }
                        if let Some(device) = tun.as_ref()
                            && let Err(error) = device.send(&message).await
                        {
                            tracing::debug!(error = %error, "could not inject peer TUN packet");
                            break;
                        }
                    } else if let Err(error) =
                        handle_relay_message(&session, &peer_text, &message).await
                    {
                        tracing::debug!(error = %error, "invalid relay peer message");
                        break;
                    }
                }
                Some(Err(error)) => {
                    tracing::debug!(error = %error, "relay peer connection lost");
                    break;
                }
                None => break,
            }
        }
    }
    receiver.shutdown().await;
    remove_session_if_current(&sessions, &peer_text, &commands).await;
}

async fn remove_session_if_current(
    sessions: &Mutex<HashMap<String, mpsc::Sender<SessionCommand>>>,
    peer_text: &str,
    expected: &mpsc::Sender<SessionCommand>,
) {
    let mut sessions = sessions.lock().await;
    if sessions
        .get(peer_text)
        .is_some_and(|current| current.same_channel(expected))
    {
        sessions.remove(peer_text);
    }
}

async fn handle_relay_message(session: &PeerSession, peer_id: &str, payload: &[u8]) -> Result<()> {
    match decode_relay_text(payload) {
        Some(RelayTextPacket::Request { id, message }) if !message.is_empty() => {
            tracing::info!(
                text_bytes = message.len(),
                "authenticated relay text received"
            );
            message_store().push(peer_id, "in", &message, "relay");
            session.send(&encode_relay_ack(id)).await?;
            Ok(())
        }
        Some(RelayTextPacket::Ack { .. }) => Ok(()),
        _ => anyhow::bail!("invalid relay application frame"),
    }
}

enum RelayTextError {
    Message(String),
    InvalidTunPacket,
}

async fn run_relay_text_send(
    session: &PeerSession,
    incoming: &mut mpsc::Receiver<std::result::Result<Vec<u8>, String>>,
    tun: Option<&Arc<TunDevice>>,
    route: (Option<IpAddr>, Option<IpAddr>),
    id: u64,
    message: &str,
) -> std::result::Result<String, RelayTextError> {
    session
        .send(&encode_relay_request(id, message))
        .await
        .map_err(|error| {
            RelayTextError::Message(format!("encrypted relay send failed: {error}"))
        })?;
    loop {
        let payload = tokio::time::timeout(Duration::from_secs(10), incoming.recv())
            .await
            .map_err(|_| {
                RelayTextError::Message(
                    "relay acknowledgement timed out; no direct fallback occurred".to_owned(),
                )
            })?
            .ok_or_else(|| {
                RelayTextError::Message(
                    "relay session closed; no direct fallback occurred".to_owned(),
                )
            })?
            .map_err(|error| {
                RelayTextError::Message(format!(
                    "relay session failed: {error}; no direct fallback occurred"
                ))
            })?;
        if tun.is_some() && looks_like_ip_packet(&payload) {
            if !is_peer_tun_packet(&payload, route.0, route.1) {
                return Err(RelayTextError::InvalidTunPacket);
            }
            if let Some(device) = tun {
                device.send(&payload).await.map_err(|error| {
                    RelayTextError::Message(format!("could not inject peer TUN packet: {error}"))
                })?;
            }
            continue;
        }
        match decode_relay_text(&payload) {
            Some(RelayTextPacket::Ack { id: acknowledged }) if acknowledged == id => {
                return Ok(
                    "authenticated peer session route=relay transport=quic kex=X25519MLKEM768 evidence=observed ack=received"
                        .to_owned(),
                );
            }
            Some(RelayTextPacket::Request { id, message }) if !message.is_empty() => {
                session.send(&encode_relay_ack(id)).await.map_err(|error| {
                    RelayTextError::Message(format!("could not answer relay peer request: {error}"))
                })?;
            }
            _ => {
                return Err(RelayTextError::Message(
                    "relay peer returned an invalid application message".into(),
                ));
            }
        }
    }
}

fn looks_like_ip_packet(packet: &[u8]) -> bool {
    match packet.first().map(|byte| byte >> 4) {
        Some(4) if packet.len() >= 20 => {
            let header_len = usize::from(packet[0] & 0x0f) * 4;
            let packet_len = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
            (20..=packet.len()).contains(&header_len) && packet_len == packet.len()
        }
        Some(6) if packet.len() >= 40 => {
            let payload_len = usize::from(u16::from_be_bytes([packet[4], packet[5]]));
            payload_len + 40 == packet.len()
        }
        _ => false,
    }
}

fn packet_source(packet: &[u8]) -> Option<IpAddr> {
    packet_endpoints(packet).map(|pair| pair.0)
}

fn packet_destination(packet: &[u8]) -> Option<IpAddr> {
    packet_endpoints(packet).map(|pair| pair.1)
}

fn packet_endpoints(packet: &[u8]) -> Option<(IpAddr, IpAddr)> {
    if !looks_like_ip_packet(packet) {
        return None;
    }
    if packet[0] >> 4 == 4 {
        let src: [u8; 4] = packet[12..16].try_into().ok()?;
        let dst: [u8; 4] = packet[16..20].try_into().ok()?;
        Some((src.into(), dst.into()))
    } else {
        let src: [u8; 16] = packet[8..24].try_into().ok()?;
        let dst: [u8; 16] = packet[24..40].try_into().ok()?;
        Some((src.into(), dst.into()))
    }
}

fn is_local_tun_packet(
    packet: &[u8],
    local_address: Option<IpAddr>,
    routes: &HashMap<String, IpAddr>,
) -> bool {
    local_address.is_some_and(|address| packet_source(packet) == Some(address))
        && route_for_packet(packet, routes).is_some()
}

fn is_peer_tun_packet(
    packet: &[u8],
    peer_address: Option<IpAddr>,
    local_address: Option<IpAddr>,
) -> bool {
    peer_address.is_some_and(|address| packet_source(packet) == Some(address))
        && local_address.is_some_and(|address| packet_destination(packet) == Some(address))
}

async fn run_tun_dispatcher(
    device: Arc<TunDevice>,
    sessions: Arc<Mutex<HashMap<String, mpsc::Sender<SessionCommand>>>>,
    routes: Arc<RwLock<HashMap<String, IpAddr>>>,
    local_address: Option<IpAddr>,
) {
    let mut packet = vec![0; 1_400];
    loop {
        let size = match device.recv(&mut packet).await {
            Ok(size) => size,
            Err(error) => {
                tracing::warn!(error = %error, "TUN device read failed");
                break;
            }
        };
        let packet = packet[..size].to_vec();
        let routes = routes.read().await;
        let Some(peer_id) = route_for_packet(&packet, &routes) else {
            tracing::debug!(
                "TUN packet is invalid or has no configured peer route; packet dropped"
            );
            continue;
        };
        if !is_local_tun_packet(&packet, local_address, &routes) {
            tracing::debug!(
                "TUN packet source does not match the local TUN address; packet dropped"
            );
            continue;
        };
        let sender = sessions.lock().await.get(peer_id).cloned();
        let Some(sender) = sender else {
            tracing::debug!(peer = %peer_id, "TUN route has no active authenticated session");
            continue;
        };
        if sender.try_send(SessionCommand::Packet(packet)).is_err() {
            tracing::debug!(peer = %peer_id, "TUN peer send queue is full or closed");
        }
    }
}

fn relay_slot(left: PeerId, right: PeerId) -> [u8; 8] {
    let (first, second) = if left.0 <= right.0 {
        (&left.0, &right.0)
    } else {
        (&right.0, &left.0)
    };
    let mut peers = [0; 64];
    peers[..32].copy_from_slice(first);
    peers[32..].copy_from_slice(second);
    let digest = blake3::hash(&peers);
    let mut slot = [0; 8];
    slot.copy_from_slice(&digest.as_bytes()[..8]);
    slot
}

async fn handle_incoming_link(
    link: Box<dyn weave_transport::Link>,
    network: Arc<NetworkRuntime>,
    state: Arc<Mutex<State>>,
) {
    if state.lock().await.relay_enabled {
        tracing::debug!("direct incoming peer session refused while relay mode is enabled");
        return;
    }
    let session = match tokio::time::timeout(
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
    let allowed = {
        let state = state.lock().await;
        !state.relay_enabled && state.paired_peers.contains(&peer_id_text)
    };
    if !allowed {
        tracing::debug!(peer = %peer_id_text, "unpaired peer rejected");
        return;
    }
    let Some((key_exchange, evidence)) = session_key_exchange(&session) else {
        tracing::warn!(
            peer = %peer_id_text,
            "direct peer session did not establish the required hybrid group"
        );
        return;
    };
    let _active_session = ActiveSession::begin(&network.active_sessions);
    *network.last_session.lock().await = Some(SessionStatus {
        peer_id: peer_id_text.clone(),
        transport: transport_name(session.transport_kind()).into(),
        route: "direct".into(),
        key_exchange: key_exchange.into(),
        key_exchange_evidence: evidence.into(),
    });
    match tokio::time::timeout(Duration::from_secs(10), session.receive()).await {
        Ok(Ok(payload)) if payload.starts_with(b"weave-text-v1\0") => {
            let body = &payload[b"weave-text-v1\0".len()..];
            let text_bytes = body.len();
            if let Ok(text) = std::str::from_utf8(body)
                && !text.is_empty()
            {
                message_store().push(&peer_id_text, "in", text, "direct");
            }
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

async fn load_network_runtime(
    paired: &HashSet<String>,
    state_path: &Path,
) -> Result<Option<Arc<NetworkRuntime>>> {
    let state_dir = state_path
        .parent()
        .context("Mesh state path must have a parent directory")?;
    let listen_address: SocketAddr = match std::env::var("FREEBORN_MESH_LISTEN") {
        Ok(listen) => listen.parse().context("invalid FREEBORN_MESH_LISTEN")?,
        Err(std::env::VarError::NotPresent) => SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        Err(err) => return Err(err).context("invalid FREEBORN_MESH_LISTEN"),
    };
    if !is_private_or_local(listen_address.ip()) {
        anyhow::bail!("Mesh listener must bind to a local or private address");
    }
    if !is_allowed_listen_port(listen_address.port()) {
        anyhow::bail!("Mesh listener must use port 0, 443, or an unprivileged port (>= 1024)");
    }
    let (_, seed) = load_or_create_seed_file(state_dir)?;
    let identity = Arc::new(Identity::from_seed(*seed));

    let env_cert = std::env::var_os("FREEBORN_MESH_TLS_CERT").map(PathBuf::from);
    let env_key = std::env::var_os("FREEBORN_MESH_TLS_KEY").map(PathBuf::from);
    let (certificate_path, key_path) = match (env_cert, env_key) {
        (Some(c), Some(k)) => (c, k),
        (Some(_), None) | (None, Some(_)) => {
            anyhow::bail!("FREEBORN_MESH_TLS_CERT and FREEBORN_MESH_TLS_KEY must both be set")
        }
        (None, None) => ensure_auto_tls_certs(state_dir)?,
    };

    let cert_metadata = fs::symlink_metadata(&certificate_path)?;
    if !cert_metadata.file_type().is_file() {
        anyhow::bail!("Mesh TLS certificate must be a regular file");
    }
    let certificates = load_certificates(&certificate_path)?;
    let cert_fingerprint = cert_sha256_fingerprint(&certificates);
    let key_metadata = fs::symlink_metadata(&key_path)?;
    if !key_metadata.file_type().is_file() {
        anyhow::bail!("Mesh TLS key must be a regular file");
    }
    secure_file_permissions(&key_metadata)?;
    let key = load_private_key(&key_path)?;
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
    let relay = load_relay_runtime()?;
    let (tun, tun_local_address, tun_mode, tun_peer_routes) =
        if let Ok(mode @ ("auto4" | "auto6")) =
            std::env::var("FREEBORN_MESH_TUN_ADDRESS").as_deref()
        {
            if std::env::var_os("FREEBORN_MESH_TUN_PEER_ROUTES").is_some() {
                anyhow::bail!("automatic addressing cannot use manual routes");
            }
            let (local, prefix) = if mode == "auto4" {
                (auto_ipv4(identity.peer_id()), 16)
            } else {
                (auto_address(identity.peer_id()), 64)
            };
            let routes = auto_routes(local, paired)?;
            let device = create_device("wvtun0", &local.to_string(), prefix, TransportKind::Quic)?;
            (
                Some(Arc::new(device)),
                Some(local),
                Some(mode.to_owned()),
                routes,
            )
        } else {
            let config = load_tun_device()?;
            let routes = load_tun_peer_routes(config.as_ref().map(|(_, a, p)| (*a, *p)))?;
            if config.is_some() && routes.is_empty() {
                anyhow::bail!("manual TUN requires peer routes");
            }
            let local = config.as_ref().map(|(_, a, _)| IpAddr::V4(*a));
            let mode = config.as_ref().map(|_| "manual".to_owned());
            (
                config.map(|(device, _, _)| Arc::new(device)),
                local,
                mode,
                routes,
            )
        };
    Ok(Some(Arc::new(NetworkRuntime {
        identity,
        listener: Arc::new(listener),
        quic_listener,
        listen_address,
        cert_path: certificate_path,
        cert_fingerprint,
        active_sessions: Arc::new(AtomicUsize::new(0)),
        relay,
        relay_sessions: Arc::new(Mutex::new(HashMap::new())),
        relay_workers: Mutex::new(HashMap::new()),
        last_session: Arc::new(Mutex::new(None)),
        tun,
        tun_local_address,
        tun_mode,
        tun_peer_routes: Arc::new(RwLock::new(tun_peer_routes)),
        tun_dispatcher_started: AtomicBool::new(false),
    })))
}

fn auto_ipv4(peer: PeerId) -> IpAddr {
    let digest = blake3::hash(&peer.0);
    let host = u16::from_be_bytes([digest.as_bytes()[0], digest.as_bytes()[1]]) % 65534 + 1;
    let [hi, lo] = host.to_be_bytes();
    [10, 240, hi, lo].into()
}

fn auto_address(peer: PeerId) -> IpAddr {
    let mut bytes = [
        0xfd, 0x46, 0x72, 0x65, 0x65, 0x62, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    bytes[8..].copy_from_slice(&blake3::hash(&peer.0).as_bytes()[..8]);
    bytes.into()
}

fn auto_routes(local: IpAddr, paired: &HashSet<String>) -> Result<HashMap<String, IpAddr>> {
    let mut seen = HashSet::from([local]);
    paired
        .iter()
        .map(|peer| {
            let id = parse_peer_id(peer).context("invalid paired peer")?;
            let address = if local.is_ipv4() {
                auto_ipv4(id)
            } else {
                auto_address(id)
            };
            if !seen.insert(address) {
                anyhow::bail!("duplicate automatic TUN address");
            }
            Ok((peer.clone(), address))
        })
        .collect()
}

fn load_tun_device() -> Result<Option<(TunDevice, Ipv4Addr, u8)>> {
    let Ok(address) = std::env::var("FREEBORN_MESH_TUN_ADDRESS") else {
        return Ok(None);
    };
    let (address, prefix) = address
        .split_once('/')
        .context("FREEBORN_MESH_TUN_ADDRESS must be an IPv4 CIDR")?;
    let address: std::net::Ipv4Addr = address
        .parse()
        .context("invalid FREEBORN_MESH_TUN_ADDRESS IPv4 address")?;
    let prefix: u8 = prefix
        .parse()
        .context("invalid FREEBORN_MESH_TUN_ADDRESS prefix")?;
    if !(1..=30).contains(&prefix)
        || address.is_unspecified()
        || address.is_multicast()
        || !is_private_or_local(IpAddr::V4(address))
        || !ipv4_in_prefix(address, address, prefix)
    {
        anyhow::bail!("invalid FREEBORN_MESH_TUN_ADDRESS range");
    }
    Ok(Some((
        create_device("wvtun0", &address.to_string(), prefix, TransportKind::Quic)?,
        address,
        prefix,
    )))
}

fn load_tun_peer_routes(tun: Option<(Ipv4Addr, u8)>) -> Result<HashMap<String, IpAddr>> {
    let Ok(value) = std::env::var("FREEBORN_MESH_TUN_PEER_ROUTES") else {
        return Ok(HashMap::new());
    };
    let Some((local_address, prefix)) = tun else {
        anyhow::bail!("FREEBORN_MESH_TUN_PEER_ROUTES requires FREEBORN_MESH_TUN_ADDRESS");
    };
    parse_tun_peer_routes(&value, local_address, prefix)
}

fn parse_tun_peer_routes(
    value: &str,
    local_address: Ipv4Addr,
    prefix: u8,
) -> Result<HashMap<String, IpAddr>> {
    let mut routes = HashMap::new();
    let mut addresses = HashSet::new();
    for entry in value.split(',') {
        let (peer, address) = entry
            .split_once('=')
            .context("TUN peer routes must use peer-id=IPv4 entries")?;
        let peer = normalize_peer_id(peer).context("TUN route has an invalid PeerId")?;
        let address: Ipv4Addr = address
            .parse()
            .context("TUN route has an invalid IPv4 address")?;
        if address == local_address
            || !is_private_or_local(IpAddr::V4(address))
            || address.is_unspecified()
            || address.is_multicast()
            || !ipv4_in_prefix(address, local_address, prefix)
            || !addresses.insert(address)
            || routes.insert(peer, address.into()).is_some()
        {
            anyhow::bail!(
                "TUN peer routes must use unique private addresses inside the TUN subnet"
            );
        }
    }
    Ok(routes)
}

fn ipv4_in_prefix(address: Ipv4Addr, network_address: Ipv4Addr, prefix: u8) -> bool {
    if !(1..=30).contains(&prefix) {
        return false;
    }
    let mask = u32::MAX << (32 - u32::from(prefix));
    let address = u32::from(address);
    let network = u32::from(network_address) & mask;
    address & mask == network && address != network && address != (network | !mask)
}

fn route_for_packet<'a>(packet: &[u8], routes: &'a HashMap<String, IpAddr>) -> Option<&'a str> {
    let destination = packet_destination(packet)?;
    routes
        .iter()
        .find_map(|(peer, address)| (*address == destination).then_some(peer.as_str()))
}

fn load_relay_runtime() -> Result<Option<Arc<RelayRuntime>>> {
    let address = std::env::var("FREEBORN_MESH_RELAY_ADDRESS").ok();
    let name = std::env::var("FREEBORN_MESH_RELAY_SERVER_NAME").ok();
    let certificate = std::env::var("FREEBORN_MESH_RELAY_CERT").ok();
    let token = std::env::var("FREEBORN_MESH_RELAY_TOKEN")
        .ok()
        .map(String::into_bytes);
    if address.is_none() {
        if name.is_some() || certificate.is_some() || token.is_some() {
            anyhow::bail!(
                "relay server name, certificate, and token require FREEBORN_MESH_RELAY_ADDRESS"
            );
        }
        return Ok(None);
    }
    let address: SocketAddr = address
        .context("FREEBORN_MESH_RELAY_ADDRESS is required")?
        .parse()
        .context("invalid FREEBORN_MESH_RELAY_ADDRESS")?;
    anyhow::ensure!(
        is_private_or_local(address.ip()) && address.port() != 0,
        "relay must use a local or private endpoint"
    );
    let name = name.context("FREEBORN_MESH_RELAY_SERVER_NAME is required")?;
    let certificate = certificate.context("FREEBORN_MESH_RELAY_CERT is required")?;
    if name.is_empty() || name.len() > 253 {
        anyhow::bail!("invalid relay TLS server name");
    }
    if token.as_ref().is_some_and(|token| token.len() < 32) {
        anyhow::bail!("FREEBORN_MESH_RELAY_TOKEN must contain at least 32 bytes when set");
    }
    let relay_cert_metadata = fs::symlink_metadata(&certificate)?;
    if !relay_cert_metadata.file_type().is_file() {
        anyhow::bail!("Mesh relay certificate must be a regular file");
    }
    let roots = trust_anchors(BufReader::new(File::open(certificate)?))
        .context("invalid relay trust file")?;
    let client = QuicTransport::relay_client(
        SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0),
        roots,
        name,
    )?;
    Ok(Some(Arc::new(RelayRuntime {
        address,
        client,
        token,
    })))
}

fn format_raw_status(
    state: &State,
    network: Option<&NetworkRuntime>,
    active_sessions: usize,
    last_session: Option<&SessionStatus>,
) -> String {
    format!(
        "daemon_ready; tun_address={}; local_peer={}; mode={}; relay_preference={}; paired_peers={}; listener={}; sessions_active={}; transport_session={}",
        network
            .and_then(|n| n.tun_local_address)
            .map_or_else(|| "disabled".into(), |ip| ip.to_string()),
        effective_local_peer_id(network).map_or_else(|| "unconfigured".into(), peer_id_string),
        if state.relay_enabled {
            "relay"
        } else {
            "direct"
        },
        if state.relay_enabled { "on" } else { "off" },
        state.paired_peers.len(),
        network.map_or_else(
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
        active_sessions,
        format_transport_session(active_sessions, last_session)
    )
}

fn parse_peer_id(value: &str) -> Option<PeerId> {
    value.parse::<PeerId>().ok()
}

fn peer_id_string(peer_id: PeerId) -> String {
    peer_id.to_string()
}

fn load_policy(path: &Path) -> Result<State> {
    anyhow::ensure!(
        path.is_absolute(),
        "operator policy requires an absolute path"
    );
    let mut state = load_state(path)?;
    anyhow::ensure!(
        !state.paired_peers.is_empty(),
        "missing or empty operator policy"
    );
    state.operator_managed = true;
    Ok(state)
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
            let file = File::open(path)?;
            let opened = file.metadata()?;
            if !same_file(&metadata, &opened) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "state changed while opening",
                ));
            }
            secure_file_permissions(&opened)?;
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(
                &mut std::io::Read::take(file, MAX_STATE_BYTES + 1),
                &mut bytes,
            )?;
            if bytes.len() as u64 > MAX_STATE_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "oversized state",
                ));
            }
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
    let lower = value.to_ascii_lowercase();
    let peer_id: PeerId = lower.parse().ok()?;
    Identity::verify_peer_id(peer_id).ok()?;
    Some(lower)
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

fn main() -> Result<()> {
    let policy = std::env::var_os("FREEBORN_MESH_POLICY").map(PathBuf::from);
    let mut initial = true;
    loop {
        // Dropping the runtime joins all tasks, including detached session readers,
        // before any replacement listener or route becomes available.
        let runtime = tokio::runtime::Runtime::new()?;
        runtime.block_on(serve(policy.as_deref(), initial))?;
        drop(runtime);
        initial = false;
    }
}

fn policy_changed(path: &Path, current: &State) -> bool {
    match load_policy(path) {
        Ok(next) => {
            next.paired_peers != current.paired_peers || next.relay_enabled != current.relay_enabled
        }
        Err(_) => !current.paired_peers.is_empty(),
    }
}

async fn serve(policy: Option<&Path>, initial: bool) -> Result<()> {
    let socket = resolve_socket_path(None);
    prepare_socket_path(&socket).await?;
    let listener = UnixListener::bind(&socket)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    }
    let saved_path = state_path();
    let saved_state = match policy {
        Some(path) if initial => load_policy(path)?,
        Some(path) => load_policy(path).unwrap_or_else(|_| State {
            operator_managed: true,
            ..Default::default()
        }),
        None => load_state(&saved_path)?,
    };
    let relay_enabled = saved_state.relay_enabled;
    let paired_peers = saved_state.paired_peers.clone();
    let state = Arc::new(Mutex::new(saved_state));
    let path = Arc::new(saved_path);
    let disabled = policy.is_some() && paired_peers.is_empty();
    let network = if disabled {
        None
    } else {
        load_network_runtime(&paired_peers, &path).await?
    };
    let certificate = network
        .as_ref()
        .map(|n| n.cert_path.clone())
        .or_else(|| std::env::var_os("FREEBORN_MESH_TLS_CERT").map(PathBuf::from));
    let cert_version = || {
        certificate
            .as_ref()
            .and_then(|path| fs::symlink_metadata(path).ok())
            .map(|m| {
                use std::os::unix::fs::MetadataExt;
                (m.ino(), m.modified().ok())
            })
    };
    let loaded_cert = cert_version();
    if let Some(peer_id) = network.as_ref().map(|n| n.identity.peer_id()) {
        let _ = AUTO_PEER_ID.set(peer_id);
        tracing::info!(peer = %peer_id_string(peer_id), "local peer identity ready");
    } else {
        match load_or_create_auto_peer_id(&path) {
            Ok(peer_id) => {
                let _ = AUTO_PEER_ID.set(peer_id);
                tracing::info!(peer = %peer_id_string(peer_id), "local peer identity ready");
            }
            Err(err) => {
                tracing::error!(error = %err, "failed to load or generate local peer identity");
                return Err(err);
            }
        }
    }
    if let Some(state_dir) = path.parent() {
        let seed_path = std::env::var_os("FREEBORN_MESH_IDENTITY_SEED")
            .map(PathBuf::from)
            .unwrap_or_else(|| state_dir.join("identity.seed"));
        if let Ok(seed) = read_verified_seed(&seed_path) {
            let storage_key = messages::derive_storage_key(&seed);
            if let Err(err) = message_store().init(state_dir, storage_key) {
                tracing::warn!(error = %err, "could not initialize local message store");
            }
        }
    }
    if relay_enabled {
        let network = network
            .as_ref()
            .context("saved relay mode requires a configured Mesh network")?;
        start_relay_workers(network, paired_peers).await?;
    }
    if let Some(network) = &network {
        tracing::info!(
            peer = %peer_id_string(network.identity.peer_id()),
            listen = %network.listen_address,
            "authenticated peer transport ready"
        );
        tokio::spawn(run_incoming(Arc::clone(network), Arc::clone(&state)));
    }
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let (stream, _) = tokio::select! {
            biased;
            _=tick.tick()=>{
                let changed = match policy {
                    Some(file) => policy_changed(file, &*state.lock().await),
                    None => false,
                };
                if changed && relay_enabled && loaded_cert == cert_version()
                    && let (Some(file),Some(runtime))=(policy,&network)
                    && let Ok(next)=load_policy(file) && next.relay_enabled {
                    reconcile_relay(runtime,&state,next).await?;
                    continue;
                }
                if changed || (!disabled && loaded_cert != cert_version()) {
                    if let Some(runtime) = &network {
                        if let Some(relay) = &runtime.relay {
                            relay.client.close();
                        }
                        if let Some(listener) = &runtime.quic_listener {
                            listener.close();
                        }
                        if relay_enabled && let Some(relay) = &runtime.relay {
                            stop_relay_workers(runtime).await;
                            relay.client.drain().await;
                        }
                    }
                    return Ok(());
                }
                continue;
            }
            accepted=listener.accept()=>accepted?,
        };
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
    fn inactive_transport_status_marks_last_session_as_historical() {
        let session = SessionStatus {
            peer_id: "peer-id".into(),
            transport: "quic".into(),
            route: "relay".into(),
            key_exchange: "X25519MLKEM768".into(),
            key_exchange_evidence: "observed".into(),
        };

        assert_eq!(
            format_transport_session(0, Some(&session)),
            "inactive; last_authenticated_session=authenticated peer=peer-id transport=quic route=relay kex=X25519MLKEM768 evidence=observed"
        );
        assert_eq!(
            format_transport_session(1, Some(&session)),
            "authenticated peer=peer-id transport=quic route=relay kex=X25519MLKEM768 evidence=observed"
        );
        assert_eq!(format_transport_session(0, None), "not_started");
    }

    #[test]
    fn trust_set_rejects_empty_corrupt_and_mixed_material() -> Result<()> {
        let cert = include_bytes!("../../weave-transport/tests/fixtures/test-cert.pem");
        let key = include_bytes!("../../weave-transport/tests/fixtures/test-key.pem");
        let invalid = b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
        assert_eq!(trust_anchors(cert.as_slice())?.len(), 1);
        assert!(trust_anchors(&[][..]).is_err());
        for bad in [invalid.as_slice(), key.as_slice()] {
            let mixed = [cert.as_slice(), bad].concat();
            assert!(trust_anchors(mixed.as_slice()).is_err());
        }
        Ok(())
    }

    #[test]
    fn reject_ambiguous_policy_fields() {
        for bytes in [
            r#"{"version":1,"paired_peers":[],"relay_enabled":true,"relay_enabled":false}"#,
            r#"{"version":1,"paired_peers":[],"relay_enabled":true,"unsupported":true}"#,
        ] {
            assert!(serde_json::from_str::<SavedState>(bytes).is_err());
        }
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

    #[test]
    fn relay_tun_classifier_accepts_only_well_sized_ip_packets() {
        let mut ipv4 = vec![0; 20];
        ipv4[0] = 0x45;
        ipv4[2..4].copy_from_slice(&20_u16.to_be_bytes());
        ipv4[12..16].copy_from_slice(&[10, 240, 0, 1]);
        ipv4[16..20].copy_from_slice(&[10, 240, 0, 2]);
        assert!(looks_like_ip_packet(&ipv4));
        assert_eq!(
            packet_source(&ipv4),
            Some(Ipv4Addr::new(10, 240, 0, 1).into())
        );
        assert_eq!(
            packet_destination(&ipv4),
            Some(Ipv4Addr::new(10, 240, 0, 2).into())
        );
        assert!(!looks_like_ip_packet(
            b"encrypted text that happens to be long enough"
        ));
        ipv4[3] = 19;
        assert!(!looks_like_ip_packet(&ipv4));
    }

    #[test]
    fn tun_routes_select_only_the_configured_peer_for_each_destination() -> Result<()> {
        let peer_a = peer_id_string(Identity::from_seed([21; 32]).peer_id());
        let peer_b = peer_id_string(Identity::from_seed([22; 32]).peer_id());
        let routes = parse_tun_peer_routes(
            &format!("{peer_a}=10.240.0.2,{peer_b}=10.240.0.3"),
            Ipv4Addr::new(10, 240, 0, 1),
            24,
        )?;
        let mut packet = vec![0; 20];
        packet[0] = 0x45;
        packet[2..4].copy_from_slice(&20_u16.to_be_bytes());
        packet[12..16].copy_from_slice(&[10, 240, 0, 1]);
        packet[16..20].copy_from_slice(&[10, 240, 0, 3]);
        assert_eq!(route_for_packet(&packet, &routes), Some(peer_b.as_str()));
        assert!(is_local_tun_packet(
            &packet,
            Some(Ipv4Addr::new(10, 240, 0, 1).into()),
            &routes,
        ));
        assert!(!is_local_tun_packet(
            &packet,
            Some(Ipv4Addr::new(10, 240, 0, 9).into()),
            &routes,
        ));
        let inbound = [
            0x45, 0, 0, 20, 0, 0, 0, 0, 64, 0, 0, 0, 10, 240, 0, 3, 10, 240, 0, 1,
        ];
        assert!(is_peer_tun_packet(
            &inbound,
            Some(Ipv4Addr::new(10, 240, 0, 3).into()),
            Some(Ipv4Addr::new(10, 240, 0, 1).into()),
        ));
        assert!(!is_peer_tun_packet(
            &inbound,
            Some(Ipv4Addr::new(10, 240, 0, 4).into()),
            Some(Ipv4Addr::new(10, 240, 0, 1).into()),
        ));
        packet[16..20].copy_from_slice(&[10, 240, 0, 9]);
        assert_eq!(route_for_packet(&packet, &routes), None);
        assert_eq!(
            packet_source(&packet),
            Some(Ipv4Addr::new(10, 240, 0, 1).into())
        );
        Ok(())
    }

    #[test]
    fn auto4_routes_only_known_hosts() -> Result<()> {
        let local = auto_ipv4(Identity::from_seed([8; 32]).peer_id());
        let peer = Identity::from_seed([9; 32]).peer_id();
        let id = peer_id_string(peer);
        let paired = HashSet::from([id.clone()]);
        let routes = auto_routes(local, &paired)?;
        assert_eq!(routes[&id], auto_ipv4(peer));
        assert!(auto_routes(routes[&id], &paired).is_err());
        let IpAddr::V4(ip) = routes[&id] else {
            unreachable!()
        };
        assert!(ipv4_in_prefix(ip, Ipv4Addr::new(10, 240, 0, 0), 16));
        Ok(())
    }

    #[test]
    fn auto6_checks_both_endpoints() -> Result<()> {
        let local = auto_address(Identity::from_seed([15; 32]).peer_id());
        let peer = Identity::from_seed([16; 32]).peer_id();
        let id = peer_id_string(peer);
        let routes = auto_routes(local, &HashSet::from([id.clone()]))?;
        let (IpAddr::V6(a), IpAddr::V6(b)) = (local, auto_address(peer)) else {
            unreachable!()
        };
        let mut packet = [0; 40];
        packet[0] = 0x60;
        packet[8..24].copy_from_slice(&a.octets());
        packet[24..].copy_from_slice(&b.octets());
        assert_eq!(route_for_packet(&packet, &routes), Some(id.as_str()));
        assert!(is_peer_tun_packet(&packet, Some(local), Some(b.into())));
        packet[23] ^= 1;
        assert!(!is_peer_tun_packet(&packet, Some(local), Some(b.into())));
        packet[39] ^= 1;
        assert_eq!(route_for_packet(&packet, &routes), None);
        assert!(auto_routes(b.into(), &HashSet::from([id])).is_err());
        Ok(())
    }

    #[test]
    fn tun_routes_reject_duplicate_or_out_of_subnet_addresses() {
        let peer_a = peer_id_string(Identity::from_seed([23; 32]).peer_id());
        let peer_b = peer_id_string(Identity::from_seed([24; 32]).peer_id());
        assert!(
            parse_tun_peer_routes(
                &format!("{peer_a}=10.240.0.2,{peer_b}=10.240.0.2"),
                Ipv4Addr::new(10, 240, 0, 1),
                24,
            )
            .is_err()
        );
        assert!(
            parse_tun_peer_routes(
                &format!("{peer_a}=10.240.1.2"),
                Ipv4Addr::new(10, 240, 0, 1),
                24,
            )
            .is_err()
        );
        assert!(
            parse_tun_peer_routes(
                &format!("{peer_a}=10.240.0.255"),
                Ipv4Addr::new(10, 240, 0, 1),
                24,
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn relay_mode_refuses_without_operator_relay_configuration() {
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
        assert!(!relay.ok);
        assert!(relay.message.contains("preference unchanged"));

        let status = dispatch(
            Request {
                command: "status".into(),
                value: None,
            },
            &state,
            &path,
        )
        .await;
        assert!(status.message.contains("mode=direct; relay_preference=off"));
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

    #[tokio::test]
    async fn stale_relay_session_cleanup_preserves_reconnected_peer_route() {
        let sessions = Mutex::new(HashMap::new());
        let (old_sender, _old_receiver) = mpsc::channel(1);
        let (new_sender, _new_receiver) = mpsc::channel(1);
        sessions
            .lock()
            .await
            .insert("peer".into(), new_sender.clone());

        remove_session_if_current(&sessions, "peer", &old_sender).await;

        let current = sessions.lock().await.get("peer").cloned();
        assert!(current.is_some_and(|sender| sender.same_channel(&new_sender)));
        remove_session_if_current(&sessions, "peer", &new_sender).await;
        assert!(!sessions.lock().await.contains_key("peer"));
    }

    #[tokio::test]
    async fn operator_policy_replaces_pairings_and_blocks_local_edits() -> Result<()> {
        let path = temporary_state_path("operator");
        assert!(load_policy(&path).is_err());
        let mut previous = None;
        for seed in [41, 42] {
            let peer = peer_id_string(Identity::from_seed([seed; 32]).peer_id());
            let state = State {
                paired_peers: HashSet::from([peer.clone()]),
                relay_enabled: true,
                ..Default::default()
            };
            persist_state(&path, &state)?;
            let loaded = load_policy(&path)?;
            assert!(!policy_changed(&path, &loaded));
            let empty = State {
                operator_managed: true,
                ..Default::default()
            };
            assert!(policy_changed(&path, &empty));
            fs::write(&path, b"invalid")?;
            assert!(policy_changed(&path, &loaded));
            assert!(!policy_changed(&path, &empty));
            assert!(
                !dispatch(
                    Request {
                        command: "relay".into(),
                        value: Some("off".into())
                    },
                    &Mutex::new(empty),
                    &path
                )
                .await
                .ok
            );
            persist_state(&path, &state)?;
            assert_eq!(loaded.paired_peers, state.paired_peers);
            if let Some(old) = previous {
                let locked = Mutex::new(loaded);
                for (command, value) in [
                    ("pair", Some(old)),
                    ("relay", Some("off".into())),
                    ("discover", Some("on".into())),
                    ("messages.clear", None),
                    (
                        "storage.set_mode",
                        Some(r#"{"mode":"ram_only","migrate":false,"wipe_disk":true}"#.into()),
                    ),
                ] {
                    assert!(
                        !dispatch(
                            Request {
                                command: command.into(),
                                value,
                            },
                            &locked,
                            &path
                        )
                        .await
                        .ok
                    );
                }
                assert!(load_policy(&path)?.relay_enabled);
            }
            previous = Some(peer);
        }
        fs::remove_file(path)?;
        Ok(())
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
            operator_managed: false,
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

    #[test]
    fn auto_identity_creates_0600_seed_and_persists() -> Result<()> {
        let dir = fs::canonicalize(std::env::temp_dir())?
            .join(format!("mesh-auto-id-persist-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        create_private_directory(&dir)?;
        let state_path = dir.join("state.json");
        let first = load_or_create_auto_peer_id(&state_path)?;
        let seed_path = dir.join("identity.seed");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&seed_path)?.permissions().mode() & 0o777,
                0o600
            );
        }
        let second = load_or_create_auto_peer_id(&state_path)?;
        assert_eq!(first, second);
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn auto_identity_rejects_symlink_and_broad_permissions() -> Result<()> {
        let dir = fs::canonicalize(std::env::temp_dir())?
            .join(format!("mesh-auto-id-sec-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        create_private_directory(&dir)?;
        let real = dir.join("real.seed");
        fs::write(&real, [0x42u8; 32])?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&real, fs::Permissions::from_mode(0o644))?;
            assert!(read_verified_seed(&real).is_err());

            fs::set_permissions(&real, fs::Permissions::from_mode(0o600))?;
            let link = dir.join("link.seed");
            std::os::unix::fs::symlink(&real, &link)?;
            assert!(read_verified_seed(&link).is_err());
        }
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn auto_tls_generates_0600_key_valid_cert_and_fingerprint() -> Result<()> {
        let dir = fs::canonicalize(std::env::temp_dir())?
            .join(format!("mesh-auto-tls-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        create_private_directory(&dir)?;
        let (cert_path, key_path) = ensure_auto_tls_certs(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&key_path)?.permissions().mode() & 0o777, 0o600);
        }
        let certs = load_certificates(&cert_path)?;
        let fp = cert_sha256_fingerprint(&certs);
        assert_eq!(fp.len(), 64);
        assert!(
            fp.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        let _ = load_private_key(&key_path)?;
        // Subsequent call reuses existing cert/key.
        let (cert2, key2) = ensure_auto_tls_certs(&dir)?;
        assert_eq!(cert_path, cert2);
        assert_eq!(key_path, key2);
        assert_eq!(cert_sha256_fingerprint(&load_certificates(&cert2)?), fp);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&key_path, fs::Permissions::from_mode(0o644))?;
            assert!(ensure_auto_tls_certs(&dir).is_err());
            fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600))?;
        }
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn direct_and_listen_port_policy_allows_unprivileged_and_443() {
        assert!(!is_allowed_direct_port(0));
        assert!(!is_allowed_direct_port(80));
        assert!(!is_allowed_direct_port(1023));
        assert!(is_allowed_direct_port(443));
        assert!(is_allowed_direct_port(1024));
        assert!(is_allowed_direct_port(4433));
        assert!(is_allowed_direct_port(54321));

        assert!(is_allowed_listen_port(0));
        assert!(!is_allowed_listen_port(80));
        assert!(is_allowed_listen_port(443));
        assert!(is_allowed_listen_port(4433));
    }
}
