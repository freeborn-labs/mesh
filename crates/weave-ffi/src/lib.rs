//! Panic-free mobile engine facade designed for UniFFI bindings (Swift & Kotlin).
//!
//! All public methods return `Result<_, WeaveFfiError>` with owned, FFI-safe types
//! and contain zero `.unwrap()` / `.expect()` calls across FFI boundaries.

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use weave_crypto::Identity;
use weave_proto::PeerId;
use weave_transport::{NoopSocketProtector, SocketProtector};
use weave_tun::{IOS_NE_MEMORY_CEILING_BYTES, MobileResourceProfile, QUIC_MTU, TunBackend};
use zeroize::Zeroizing;

#[cfg(unix)]
use weave_tun::RawFdTunBridge;

mod store;
use store::{MobileMessageStore, check_private_regular_file, ensure_private_dir};

const IDENTITY_SEED_FILE: &str = "identity.seed";

/// Persistence mode for local message history on mobile devices.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorageMode {
    /// Authenticated encryption at rest (`XChaCha20-Poly1305` with monotonic sequence AAD).
    Encrypted,
    /// Ephemeral RAM-only cache (no messages written to disk).
    RamOnly,
    /// Plaintext JSONL log (explicit opt-in only).
    Unencrypted,
}

/// Typed FFI error enum returned by every [`WeaveEngine`] operation.
#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum WeaveFfiError {
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("invalid peer id: {0}")]
    InvalidPeerId(String),
    #[error("peer not found: {0}")]
    PeerNotFound(String),
    #[error("relay mode is unavailable (fail-closed): {0}")]
    RelayUnavailable(String),
    #[error("tunnel error: {0}")]
    TunnelError(String),
    #[error("socket protector rejected fd: {0}")]
    SocketProtectFailed(String),
    #[error("insecure state path: {0}")]
    InsecureState(String),
    #[error("cryptography error: {0}")]
    CryptoError(String),
    #[error("storage error: {0}")]
    StorageError(String),
    #[error("io error: {0}")]
    IoError(String),
    #[error("internal lock poisoned")]
    InternalState,
}

/// Public identity summary of the local node.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalIdentity {
    pub peer_id: String,
    pub x25519_public_hex: String,
    pub state_dir: String,
    pub storage_mode: StorageMode,
}

/// Paired peer metadata returned to Swift/Kotlin UIs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PeerRecord {
    pub id: String,
    pub name: String,
    pub paired_at_ms: u64,
}

/// Single chat/control message entry returned to mobile UIs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MessageRecord {
    pub id: u64,
    pub peer_id: String,
    pub body: String,
    pub direction: String,
    pub timestamp_ms: u64,
}

/// Runtime status snapshot for mobile status cards and VPN extensions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EngineStatus {
    pub local_peer_id: String,
    pub paired_peer_count: u32,
    pub relay_enabled: bool,
    pub relay_configured: bool,
    pub tunnel_active: bool,
    pub storage_mode: StorageMode,
    pub worker_threads: u8,
    pub estimated_memory_bytes: u64,
    pub memory_ceiling_bytes: u64,
}

/// Asynchronous lifecycle event emitted to [`WeaveEventListener`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WeaveEvent {
    PeerPaired { peer_id: String, name: String },
    PeerRemoved { peer_id: String },
    MessageSent { peer_id: String, message_id: u64 },
    RelayModeChanged { enabled: bool },
    TunnelStateChanged { active: bool },
}

/// Callback interface implemented by Swift/Kotlin hosts to receive engine updates.
pub trait WeaveEventListener: Send + Sync {
    fn on_event(&self, event: WeaveEvent);
}

struct EngineState {
    peers: BTreeMap<String, PeerRecord>,
    messages: MobileMessageStore,
    relay_endpoint: Option<String>,
    relay_enabled: bool,
    tunnel: Option<Box<dyn TunBackend>>,
    listener: Option<Arc<dyn WeaveEventListener>>,
}

/// Primary UniFFI-ready facade wrapping identity, encrypted message storage, peer state,
/// fail-closed relay control, socket protection, and mobile tunnel lifecycle.
pub struct WeaveEngine {
    state_dir: PathBuf,
    storage_mode: StorageMode,
    profile: MobileResourceProfile,
    local_peer_id: String,
    x25519_public_hex: String,
    socket_protector: Arc<dyn SocketProtector>,
    state: Mutex<EngineState>,
}

impl WeaveEngine {
    /// Initialize a mobile engine instance rooted at `state_dir`.
    ///
    /// Creates `state_dir` (`0700` on Unix) and generates a fresh `0600` `identity.seed`
    /// via OS CSPRNG (`getrandom`) when none exists.
    pub fn init(
        state_dir: String,
        storage_mode: StorageMode,
        socket_protector: Option<Arc<dyn SocketProtector>>,
    ) -> Result<Arc<Self>, WeaveFfiError> {
        Self::init_with_profile(
            state_dir,
            storage_mode,
            socket_protector,
            MobileResourceProfile::ios_extension(),
        )
    }

    /// Initialize with an explicit [`MobileResourceProfile`] (e.g. `android_mobile()`).
    pub fn init_with_profile(
        state_dir: String,
        storage_mode: StorageMode,
        socket_protector: Option<Arc<dyn SocketProtector>>,
        profile: MobileResourceProfile,
    ) -> Result<Arc<Self>, WeaveFfiError> {
        if state_dir.trim().is_empty() {
            return Err(WeaveFfiError::InvalidArgument(
                "state_dir must not be empty".to_owned(),
            ));
        }
        profile
            .validate()
            .map_err(|err| WeaveFfiError::InvalidArgument(err.to_string()))?;

        let dir = PathBuf::from(&state_dir);
        ensure_private_dir(&dir)?;

        let seed = load_or_create_seed(&dir.join(IDENTITY_SEED_FILE))?;
        let identity = Identity::from_seed(*seed);
        let local_peer_id = identity.peer_id().to_string();
        let x25519_public_hex = hex_encode(&identity.x25519_public_key());

        let messages = MobileMessageStore::init(dir.clone(), storage_mode, &seed, profile)?;
        let protector: Arc<dyn SocketProtector> =
            socket_protector.unwrap_or_else(|| Arc::new(NoopSocketProtector));

        Ok(Arc::new(Self {
            state_dir: dir,
            storage_mode,
            profile,
            local_peer_id,
            x25519_public_hex,
            socket_protector: protector,
            state: Mutex::new(EngineState {
                peers: BTreeMap::new(),
                messages,
                relay_endpoint: None,
                relay_enabled: false,
                tunnel: None,
                listener: None,
            }),
        }))
    }

    /// Register or clear the host event listener.
    pub fn set_event_listener(
        &self,
        listener: Option<Arc<dyn WeaveEventListener>>,
    ) -> Result<(), WeaveFfiError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| WeaveFfiError::InternalState)?;
        guard.listener = listener;
        Ok(())
    }

    /// Configure (or clear) the relay endpoint. Clearing the endpoint forces relay mode off.
    pub fn configure_relay(&self, endpoint: Option<String>) -> Result<EngineStatus, WeaveFfiError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| WeaveFfiError::InternalState)?;
        match endpoint {
            Some(ep) => {
                let trimmed = ep.trim();
                if trimmed.is_empty() {
                    return Err(WeaveFfiError::InvalidArgument(
                        "relay endpoint must not be empty".to_owned(),
                    ));
                }
                guard.relay_endpoint = Some(trimmed.to_owned());
            }
            None => {
                guard.relay_endpoint = None;
                guard.relay_enabled = false;
            }
        }
        Ok(self.status_from_guard(&guard))
    }

    pub fn get_local_identity(&self) -> Result<LocalIdentity, WeaveFfiError> {
        Ok(LocalIdentity {
            peer_id: self.local_peer_id.clone(),
            x25519_public_hex: self.x25519_public_hex.clone(),
            state_dir: self.state_dir.display().to_string(),
            storage_mode: self.storage_mode,
        })
    }

    pub fn list_peers(&self) -> Result<Vec<PeerRecord>, WeaveFfiError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| WeaveFfiError::InternalState)?;
        Ok(guard.peers.values().cloned().collect())
    }

    pub fn pair_peer(&self, uri_or_code: String) -> Result<PeerRecord, WeaveFfiError> {
        let (peer_id, maybe_name) = parse_pairing_input(&uri_or_code)?;
        let id_str = peer_id.to_string();
        let name = maybe_name.unwrap_or_else(|| short_peer_label(&id_str));
        let record = PeerRecord {
            id: id_str.clone(),
            name: name.clone(),
            paired_at_ms: now_ms(),
        };

        let listener = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| WeaveFfiError::InternalState)?;
            guard.peers.insert(id_str.clone(), record.clone());
            guard.listener.clone()
        };
        if let Some(cb) = listener {
            cb.on_event(WeaveEvent::PeerPaired {
                peer_id: id_str,
                name,
            });
        }
        Ok(record)
    }

    pub fn rename_peer(&self, id: String, name: String) -> Result<PeerRecord, WeaveFfiError> {
        let normalized = normalize_peer_id(&id)?;
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(WeaveFfiError::InvalidArgument(
                "peer name must not be empty".to_owned(),
            ));
        }
        let mut guard = self
            .state
            .lock()
            .map_err(|_| WeaveFfiError::InternalState)?;
        let entry = guard
            .peers
            .get_mut(&normalized)
            .ok_or_else(|| WeaveFfiError::PeerNotFound(normalized.clone()))?;
        entry.name = trimmed.to_owned();
        Ok(entry.clone())
    }

    pub fn remove_peer(&self, id: String) -> Result<(), WeaveFfiError> {
        let normalized = normalize_peer_id(&id)?;
        let listener = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| WeaveFfiError::InternalState)?;
            if guard.peers.remove(&normalized).is_none() {
                return Err(WeaveFfiError::PeerNotFound(normalized));
            }
            guard.listener.clone()
        };
        if let Some(cb) = listener {
            cb.on_event(WeaveEvent::PeerRemoved {
                peer_id: normalized,
            });
        }
        Ok(())
    }

    pub fn list_messages(
        &self,
        peer_id: String,
        limit: u32,
    ) -> Result<Vec<MessageRecord>, WeaveFfiError> {
        let normalized = normalize_peer_id(&peer_id)?;
        let guard = self
            .state
            .lock()
            .map_err(|_| WeaveFfiError::InternalState)?;
        Ok(guard.messages.list(&normalized, limit as usize))
    }

    pub fn send_message(
        &self,
        peer_id: String,
        body: String,
    ) -> Result<MessageRecord, WeaveFfiError> {
        let normalized = normalize_peer_id(&peer_id)?;
        if body.is_empty() {
            return Err(WeaveFfiError::InvalidArgument(
                "message body must not be empty".to_owned(),
            ));
        }
        if body.len() > self.profile.max_message_bytes {
            return Err(WeaveFfiError::InvalidArgument(format!(
                "message body exceeds {} bytes",
                self.profile.max_message_bytes
            )));
        }
        let (record, listener) = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| WeaveFfiError::InternalState)?;
            if !guard.peers.contains_key(&normalized) {
                return Err(WeaveFfiError::PeerNotFound(normalized));
            }
            let record = guard
                .messages
                .push(normalized.clone(), body, "outgoing", now_ms())?;
            (record, guard.listener.clone())
        };
        if let Some(cb) = listener {
            cb.on_event(WeaveEvent::MessageSent {
                peer_id: normalized,
                message_id: record.id,
            });
        }
        Ok(record)
    }

    pub fn clear_messages(&self, peer_id: Option<String>) -> Result<(), WeaveFfiError> {
        let normalized = match peer_id {
            Some(id) => Some(normalize_peer_id(&id)?),
            None => None,
        };
        let mut guard = self
            .state
            .lock()
            .map_err(|_| WeaveFfiError::InternalState)?;
        guard.messages.clear(normalized.as_deref())
    }

    /// Fail-closed relay toggle: refuses to enable relay mode unless a relay endpoint
    /// has been explicitly configured first.
    pub fn set_relay_mode(&self, enabled: bool) -> Result<EngineStatus, WeaveFfiError> {
        let (status, listener) = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| WeaveFfiError::InternalState)?;
            if enabled && guard.relay_endpoint.is_none() {
                return Err(WeaveFfiError::RelayUnavailable(
                    "cannot enable relay mode without a configured relay endpoint".to_owned(),
                ));
            }
            guard.relay_enabled = enabled;
            (self.status_from_guard(&guard), guard.listener.clone())
        };
        if let Some(cb) = listener {
            cb.on_event(WeaveEvent::RelayModeChanged { enabled });
        }
        Ok(status)
    }

    pub fn get_status(&self) -> Result<EngineStatus, WeaveFfiError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| WeaveFfiError::InternalState)?;
        Ok(self.status_from_guard(&guard))
    }

    /// Attach a platform-supplied TUN fd and invoke the configured [`SocketProtector`].
    pub fn start_tunnel(&self, tun_fd: i32) -> Result<EngineStatus, WeaveFfiError> {
        if tun_fd < 0 {
            return Err(WeaveFfiError::TunnelError(
                "TUN file descriptor must be non-negative".to_owned(),
            ));
        }
        self.socket_protector
            .protect_raw_fd(tun_fd)
            .map_err(|err| WeaveFfiError::SocketProtectFailed(err.to_string()))?;

        let backend = create_tun_backend(tun_fd, QUIC_MTU)?;
        let (status, listener) = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| WeaveFfiError::InternalState)?;
            if let Some(previous) = guard.tunnel.take() {
                previous.close();
            }
            guard.tunnel = Some(backend);
            (self.status_from_guard(&guard), guard.listener.clone())
        };
        if let Some(cb) = listener {
            cb.on_event(WeaveEvent::TunnelStateChanged { active: true });
        }
        Ok(status)
    }

    /// Detach any active platform-supplied TUN bridge.
    pub fn stop_tunnel(&self) -> Result<EngineStatus, WeaveFfiError> {
        let (status, listener, was_active) = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| WeaveFfiError::InternalState)?;
            let was_active = if let Some(tunnel) = guard.tunnel.take() {
                tunnel.close();
                true
            } else {
                false
            };
            (
                self.status_from_guard(&guard),
                guard.listener.clone(),
                was_active,
            )
        };
        if was_active && let Some(cb) = listener {
            cb.on_event(WeaveEvent::TunnelStateChanged { active: false });
        }
        Ok(status)
    }

    fn status_from_guard(&self, guard: &EngineState) -> EngineStatus {
        EngineStatus {
            local_peer_id: self.local_peer_id.clone(),
            paired_peer_count: u32::try_from(guard.peers.len()).unwrap_or(u32::MAX),
            relay_enabled: guard.relay_enabled,
            relay_configured: guard.relay_endpoint.is_some(),
            tunnel_active: guard.tunnel.as_ref().is_some_and(|t| t.is_open()),
            storage_mode: self.storage_mode,
            worker_threads: self.profile.worker_threads,
            estimated_memory_bytes: self.profile.estimated_memory_bytes() as u64,
            memory_ceiling_bytes: IOS_NE_MEMORY_CEILING_BYTES as u64,
        }
    }
}

#[cfg(unix)]
fn create_tun_backend(fd: i32, mtu: u16) -> Result<Box<dyn TunBackend>, WeaveFfiError> {
    let bridge = RawFdTunBridge::from_raw_fd(fd, mtu)
        .map_err(|err| WeaveFfiError::TunnelError(err.to_string()))?;
    Ok(Box::new(bridge))
}

#[cfg(not(unix))]
fn create_tun_backend(_fd: i32, _mtu: u16) -> Result<Box<dyn TunBackend>, WeaveFfiError> {
    Err(WeaveFfiError::TunnelError(
        "raw fd TUN bridge is only supported on Unix targets".to_owned(),
    ))
}

fn load_or_create_seed(path: &Path) -> Result<Zeroizing<[u8; 32]>, WeaveFfiError> {
    if fs::symlink_metadata(path).is_ok() {
        check_private_regular_file(path)?;
        let mut file = fs::File::open(path)
            .map_err(|err| WeaveFfiError::IoError(format!("open seed failed: {err}")))?;
        let mut bytes = Zeroizing::new([0u8; 32]);
        file.read_exact(&mut *bytes)
            .map_err(|err| WeaveFfiError::InsecureState(format!("invalid seed length: {err}")))?;
        let mut trailing = [0u8; 1];
        if file
            .read(&mut trailing)
            .map_err(|err| WeaveFfiError::IoError(format!("read seed failed: {err}")))?
            != 0
        {
            return Err(WeaveFfiError::InsecureState(
                "identity.seed must be exactly 32 bytes".to_owned(),
            ));
        }
        return Ok(bytes);
    }

    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *seed)
        .map_err(|err| WeaveFfiError::CryptoError(format!("CSPRNG failed: {err}")))?;

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|err| WeaveFfiError::IoError(format!("create seed failed: {err}")))?;
    file.write_all(&*seed)
        .map_err(|err| WeaveFfiError::IoError(format!("write seed failed: {err}")))?;
    file.sync_all()
        .map_err(|err| WeaveFfiError::IoError(format!("sync seed failed: {err}")))?;
    if let Some(parent) = path.parent() {
        fs::File::open(parent)
            .and_then(|d| d.sync_all())
            .map_err(|err| WeaveFfiError::IoError(format!("sync seed dir failed: {err}")))?;
    }
    Ok(seed)
}

fn normalize_peer_id(input: &str) -> Result<String, WeaveFfiError> {
    let trimmed = input.trim();
    PeerId::from_str(trimmed)
        .map(|id| id.to_string())
        .map_err(|_| WeaveFfiError::InvalidPeerId(trimmed.to_owned()))
}

fn parse_pairing_input(input: &str) -> Result<(PeerId, Option<String>), WeaveFfiError> {
    let trimmed = input.trim();
    if let Some(rest) = trimmed.strip_prefix("freeborn://pair/") {
        let (code, query) = rest.split_once('?').unwrap_or((rest, ""));
        let peer_id =
            PeerId::from_str(code).map_err(|_| WeaveFfiError::InvalidPeerId(code.to_owned()))?;
        let name = query
            .split('&')
            .filter_map(|kv| kv.strip_prefix("name="))
            .find(|v| !v.trim().is_empty())
            .map(|v| v.trim().to_owned());
        Ok((peer_id, name))
    } else {
        let peer_id = PeerId::from_str(trimmed)
            .map_err(|_| WeaveFfiError::InvalidPeerId(trimmed.to_owned()))?;
        Ok((peer_id, None))
    }
}

fn short_peer_label(peer_id: &str) -> String {
    let prefix = peer_id.get(..8).unwrap_or(peer_id);
    format!("peer-{prefix}")
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use weave_transport::TransportError;

    fn temp_state_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "freeborn-weave-ffi-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    struct RecordingProtector {
        calls: Mutex<Vec<i32>>,
        fail: bool,
    }

    impl SocketProtector for RecordingProtector {
        fn protect_raw_fd(&self, fd: i32) -> Result<(), TransportError> {
            if self.fail {
                return Err(TransportError::SocketProtect("denied".to_owned()));
            }
            if let Ok(mut guard) = self.calls.lock() {
                guard.push(fd);
            }
            Ok(())
        }
    }

    struct RecordingListener {
        events: Mutex<Vec<WeaveEvent>>,
    }

    impl WeaveEventListener for RecordingListener {
        fn on_event(&self, event: WeaveEvent) {
            if let Ok(mut guard) = self.events.lock() {
                guard.push(event);
            }
        }
    }

    #[test]
    fn engine_init_creates_private_seed_and_reloads_identity() {
        let dir = temp_state_dir("init");
        let dir_str = dir.display().to_string();

        let first = WeaveEngine::init(dir_str.clone(), StorageMode::Encrypted, None)
            .expect("first init succeeds");
        let id1 = first.get_local_identity().expect("identity");
        assert_eq!(id1.peer_id.len(), 64);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let seed_mode = fs::metadata(dir.join(IDENTITY_SEED_FILE))
                .expect("seed metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(seed_mode, 0o600);
        }

        let second =
            WeaveEngine::init(dir_str, StorageMode::Encrypted, None).expect("second init succeeds");
        let id2 = second.get_local_identity().expect("identity");
        assert_eq!(id1.peer_id, id2.peer_id);
        assert_eq!(id1.x25519_public_hex, id2.x25519_public_hex);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn encrypted_message_store_round_trips_and_respects_ram_only() {
        let dir = temp_state_dir("messages");
        let dir_str = dir.display().to_string();
        let peer_hex = "a".repeat(64);

        let engine = WeaveEngine::init(dir_str.clone(), StorageMode::Encrypted, None)
            .expect("init encrypted");
        let paired = engine
            .pair_peer(format!("freeborn://pair/{peer_hex}?name=Alice"))
            .expect("pair");
        assert_eq!(paired.name, "Alice");

        let sent = engine
            .send_message(peer_hex.clone(), "hello mobile".to_owned())
            .expect("send");
        assert_eq!(sent.body, "hello mobile");

        // Reload engine from disk and verify encrypted history decrypts cleanly.
        let reloaded = WeaveEngine::init(dir_str.clone(), StorageMode::Encrypted, None)
            .expect("reload encrypted");
        let history = reloaded
            .list_messages(peer_hex.clone(), 10)
            .expect("list messages");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].body, "hello mobile");

        // Tampering with encrypted store must fail decryption / validation.
        let enc_path = dir.join("messages.enc");
        let mut raw = fs::read(&enc_path).expect("read enc");
        if let Some(last) = raw.last_mut() {
            *last ^= 0xFF;
        }
        fs::write(&enc_path, raw).expect("write tampered");
        assert!(WeaveEngine::init(dir_str, StorageMode::Encrypted, None).is_err());

        // RamOnly mode must not persist messages.
        let ram_dir = temp_state_dir("ram");
        let ram_engine =
            WeaveEngine::init(ram_dir.display().to_string(), StorageMode::RamOnly, None)
                .expect("init ram");
        ram_engine.pair_peer(peer_hex.clone()).expect("pair ram");
        ram_engine
            .send_message(peer_hex.clone(), "ephemeral".to_owned())
            .expect("send ram");
        assert!(!ram_dir.join("messages.enc").exists());
        assert!(!ram_dir.join("messages.jsonl").exists());

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&ram_dir);
    }

    #[test]
    fn relay_toggle_is_fail_closed() {
        let dir = temp_state_dir("relay");
        let engine =
            WeaveEngine::init(dir.display().to_string(), StorageMode::RamOnly, None).expect("init");

        let err = engine
            .set_relay_mode(true)
            .expect_err("must fail closed without relay endpoint");
        assert!(matches!(err, WeaveFfiError::RelayUnavailable(_)));
        assert!(!engine.get_status().expect("status").relay_enabled);

        let configured = engine
            .configure_relay(Some("relay.example:443".to_owned()))
            .expect("configure relay");
        assert!(configured.relay_configured);

        let enabled = engine.set_relay_mode(true).expect("enable relay");
        assert!(enabled.relay_enabled);

        let cleared = engine.configure_relay(None).expect("clear relay");
        assert!(!cleared.relay_configured);
        assert!(!cleared.relay_enabled);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn socket_protector_and_event_listener_are_invoked_for_tunnel() {
        let dir = temp_state_dir("protector");
        let protector = Arc::new(RecordingProtector {
            calls: Mutex::new(Vec::new()),
            fail: false,
        });
        let listener = Arc::new(RecordingListener {
            events: Mutex::new(Vec::new()),
        });

        let engine = WeaveEngine::init(
            dir.display().to_string(),
            StorageMode::RamOnly,
            Some(protector.clone()),
        )
        .expect("init");
        engine
            .set_event_listener(Some(listener.clone()))
            .expect("listener");

        #[cfg(unix)]
        {
            let status = engine.start_tunnel(42).expect("start tunnel");
            assert!(status.tunnel_active);
            assert_eq!(*protector.calls.lock().expect("lock"), vec![42]);

            let stopped = engine.stop_tunnel().expect("stop tunnel");
            assert!(!stopped.tunnel_active);

            let events = listener.events.lock().expect("events");
            assert_eq!(
                *events,
                vec![
                    WeaveEvent::TunnelStateChanged { active: true },
                    WeaveEvent::TunnelStateChanged { active: false },
                ]
            );
        }

        let failing = Arc::new(RecordingProtector {
            calls: Mutex::new(Vec::new()),
            fail: true,
        });
        let failing_engine = WeaveEngine::init(
            dir.display().to_string(),
            StorageMode::RamOnly,
            Some(failing),
        )
        .expect("init failing");
        let err = failing_engine
            .start_tunnel(9)
            .expect_err("protector error must propagate");
        assert!(matches!(err, WeaveFfiError::SocketProtectFailed(_)));

        let _ = fs::remove_dir_all(&dir);
    }
}
