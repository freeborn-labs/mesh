use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::Mutex,
};
use weave_crypto::Identity;
use weave_proto::PeerId;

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
}

#[derive(Deserialize, Serialize)]
struct SavedState {
    version: u8,
    paired_peers: HashSet<String>,
    relay_enabled: bool,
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
        })
    }
}

async fn handle(
    mut stream: UnixStream,
    state: Arc<Mutex<State>>,
    path: Arc<PathBuf>,
) -> std::io::Result<()> {
    let mut input = Vec::with_capacity(256);
    let read_result = (&mut stream)
        .take((MAX_REQUEST_BYTES + 1) as u64)
        .read_until_newline(&mut input)
        .await;
    let response = match read_result {
        Ok(size) if size <= MAX_REQUEST_BYTES && input.ends_with(b"\n") => {
            match serde_json::from_slice::<Request>(&input) {
                Ok(request) => dispatch(request, &state, &path).await,
                Err(_) => error("invalid IPC request"),
            }
        }
        _ => error("IPC request is missing a newline or exceeds the size limit"),
    };
    let mut output = serde_json::to_vec(&response)?;
    output.push(b'\n');
    stream.write_all(&output).await
}

async fn dispatch(request: Request, state: &Mutex<State>, path: &Path) -> Response {
    let mut state = state.lock().await;
    match request.command.as_str() {
        "status" if request.value.is_none() => Response {
            ok: true,
            message: format!(
                "daemon_ready; mode={}; paired_peers={}; transport_session=not_started",
                if state.relay_enabled {
                    "relay"
                } else {
                    "direct"
                },
                state.paired_peers.len()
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
        "relay" => match request.value.as_deref() {
            Some("on") => {
                let mut updated = state.clone();
                updated.relay_enabled = true;
                if persist_state(path, &updated).is_err() {
                    return error("could not safely save Mesh state");
                }
                *state = updated;
                Response {
                    ok: true,
                    message: "relay preference enabled; transport_session=not_started".into(),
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
                    message: "direct mode selected; transport_session=not_started".into(),
                }
            }
            _ => error("relay requires on or off"),
        },
        _ => error("unsupported or invalid command"),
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
    loop {
        let (stream, _) = listener.accept().await?;
        let state = Arc::clone(&state);
        let path = Arc::clone(&path);
        tokio::spawn(async move {
            if let Err(error) = handle(stream, state, path).await {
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
        assert!(direct.message.contains("mode=direct"));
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
        assert!(status.message.contains("mode=relay"));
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
