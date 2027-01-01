use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Mutex};

#[cfg(desktop)]
mod sidecar;
mod updater;

#[cfg(mobile)]
use std::sync::Arc;
#[cfg(mobile)]
use weave_ffi::{StorageMode as FfiStorageMode, WeaveEngine};

use mesh_ipc::{
    DEFAULT_SOCKET_PATH, MessageStorageMode, NearbyPeer, Request, SOCKET_ENV, SendPayload,
    StorageModeResponse, StorageSetRequest, StoredMessage,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcResult<T> {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub daemon_offline: bool,
}

impl<T> IpcResult<T> {
    fn ok(data: T) -> Self {
        Self {
            ok: true,
            data: Some(data),
            error: None,
            daemon_offline: false,
        }
    }

    fn err(message: impl Into<String>, daemon_offline: bool) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(message.into()),
            daemon_offline,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StatusReportDto {
    pub state: Option<String>,
    pub protocol_version: Option<u32>,
    pub peer_id: Option<String>,
    pub paired_peers: Vec<String>,
    pub paired_peer_count: usize,
    pub relay_enabled: bool,
    pub relay_state: String,
    pub policy_managed: bool,
    pub quic_enabled: bool,
    pub transport_session: String,
    pub last_negotiated_group: Option<String>,
    pub tun_address: Option<String>,
    pub tun_mode: Option<String>,
    pub tun_peer_routes: Vec<String>,
    pub listener: Option<String>,
    pub raw_status: String,
    pub source: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfigDto {
    pub socket_path: String,
    pub default_socket_path: String,
    pub env_socket_override: bool,
    pub default_mode: String,
    pub env_default_mode_override: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StorageModeStatusDto {
    pub mode: MessageStorageMode,
    pub disk_files_present: bool,
}

pub struct AppState {
    socket_path: Mutex<PathBuf>,
    default_mode: Mutex<String>,
    #[cfg(desktop)]
    sidecar: sidecar::SidecarManager,
    #[cfg(mobile)]
    engine: Mutex<Option<Arc<WeaveEngine>>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            socket_path: Mutex::new(mesh_ipc::resolve_socket_path(None)),
            default_mode: Mutex::new("gui".to_owned()),
            #[cfg(desktop)]
            sidecar: sidecar::SidecarManager::default(),
            #[cfg(mobile)]
            engine: Mutex::new(None),
        }
    }
}

impl AppState {
    #[cfg(desktop)]
    fn client(&self) -> Result<mesh_ipc::MeshClient, String> {
        let path = self
            .socket_path
            .lock()
            .map_err(|_| "socket path lock poisoned".to_owned())?
            .clone();
        let _ = self.sidecar.ensure_started(&path);
        Ok(mesh_ipc::MeshClient::new(path))
    }

    #[cfg(mobile)]
    fn ensure_engine(&self) -> Result<Arc<WeaveEngine>, String> {
        let mut guard = self
            .engine
            .lock()
            .map_err(|_| "mobile engine lock poisoned".to_owned())?;
        if let Some(engine) = guard.as_ref() {
            return Ok(Arc::clone(engine));
        }
        let dir = std::env::temp_dir().join("freeborn-mesh-mobile");
        let engine = WeaveEngine::init(
            dir.display().to_string(),
            FfiStorageMode::Encrypted,
            None,
        )
        .map_err(|err| err.to_string())?;
        *guard = Some(Arc::clone(&engine));
        Ok(engine)
    }

    fn current_config(&self) -> Result<AppConfigDto, String> {
        let socket_path = self
            .socket_path
            .lock()
            .map_err(|_| "socket path lock poisoned".to_owned())?
            .display()
            .to_string();
        let default_mode = self
            .default_mode
            .lock()
            .map_err(|_| "mode lock poisoned".to_owned())?
            .clone();
        let env_socket_override = std::env::var_os(SOCKET_ENV).is_some_and(|v| !v.is_empty());
        Ok(AppConfigDto {
            socket_path,
            default_socket_path: DEFAULT_SOCKET_PATH.to_owned(),
            env_socket_override,
            default_mode,
            env_default_mode_override: false,
        })
    }
}

#[cfg(mobile)]
fn map_ffi_storage_mode(mode: FfiStorageMode) -> MessageStorageMode {
    match mode {
        FfiStorageMode::Encrypted => MessageStorageMode::Encrypted,
        FfiStorageMode::RamOnly => MessageStorageMode::RamOnly,
        FfiStorageMode::Unencrypted => MessageStorageMode::Unencrypted,
    }
}

#[cfg(desktop)]
fn is_offline_err(err: &mesh_ipc::IpcError) -> bool {
    matches!(err, mesh_ipc::IpcError::Io(_) | mesh_ipc::IpcError::Timeout)
}

#[tauri::command]
async fn get_status(state: tauri::State<'_, AppState>) -> Result<IpcResult<StatusReportDto>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match client.status_json().await {
            Ok(report) => {
                let count = report.paired_peers.len();
                Ok(IpcResult::ok(StatusReportDto {
                    state: Some(report.state),
                    protocol_version: Some(report.protocol_version),
                    peer_id: report.peer_id,
                    paired_peers: report.paired_peers,
                    paired_peer_count: count,
                    relay_enabled: report.relay_enabled,
                    relay_state: report.relay_state,
                    policy_managed: report.policy_managed,
                    quic_enabled: report.quic_enabled,
                    transport_session: report.transport_session,
                    last_negotiated_group: report.last_negotiated_group,
                    tun_address: report.tun_address,
                    tun_mode: report.tun_mode,
                    tun_peer_routes: report.tun_peer_routes,
                    listener: report.listen_addr,
                    raw_status: report.raw_status,
                    source: "status_json".to_owned(),
                }))
            }
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let engine = match state.ensure_engine() {
            Ok(e) => e,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match (engine.get_status(), engine.list_peers()) {
            (Ok(status), Ok(peers)) => {
                let peer_ids: Vec<String> = peers.into_iter().map(|p| p.id).collect();
                let count = peer_ids.len();
                Ok(IpcResult::ok(StatusReportDto {
                    state: Some(if status.tunnel_active { "tunnel_active" } else { "ready" }.to_owned()),
                    protocol_version: Some(mesh_ipc::IPC_PROTOCOL_VERSION),
                    peer_id: Some(status.local_peer_id),
                    paired_peers: peer_ids,
                    paired_peer_count: count,
                    relay_enabled: status.relay_enabled,
                    relay_state: if status.relay_enabled {
                        "enabled".to_owned()
                    } else if status.relay_configured {
                        "configured".to_owned()
                    } else {
                        "unconfigured".to_owned()
                    },
                    policy_managed: false,
                    quic_enabled: status.tunnel_active,
                    transport_session: if status.tunnel_active {
                        "active".to_owned()
                    } else {
                        "idle".to_owned()
                    },
                    last_negotiated_group: None,
                    tun_address: None,
                    tun_mode: None,
                    tun_peer_routes: Vec::new(),
                    listener: None,
                    raw_status: format!(
                        "mobile_ffi workers={} mem={}/{}B",
                        status.worker_threads,
                        status.estimated_memory_bytes,
                        status.memory_ceiling_bytes
                    ),
                    source: "status_json".to_owned(),
                }))
            }
            (Err(err), _) | (_, Err(err)) => Ok(IpcResult::err(err.to_string(), false)),
        }
    }
}

#[tauri::command]
async fn list_peers(state: tauri::State<'_, AppState>) -> Result<IpcResult<Vec<String>>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match client.status_json().await {
            Ok(report) => Ok(IpcResult::ok(report.paired_peers)),
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let engine = match state.ensure_engine() {
            Ok(e) => e,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match engine.list_peers() {
            Ok(peers) => Ok(IpcResult::ok(peers.into_iter().map(|p| p.id).collect())),
            Err(err) => Ok(IpcResult::err(err.to_string(), false)),
        }
    }
}

#[tauri::command]
async fn pair_peer(
    state: tauri::State<'_, AppState>,
    peer_id: String,
) -> Result<IpcResult<String>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match client.send_request(&Request::pair(peer_id)).await {
            Ok(resp) if resp.ok => Ok(IpcResult::ok(resp.message)),
            Ok(resp) => Ok(IpcResult::err(resp.message, false)),
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let engine = match state.ensure_engine() {
            Ok(e) => e,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match engine.pair_peer(peer_id) {
            Ok(peer) => Ok(IpcResult::ok(format!("Paired {}", peer.id))),
            Err(err) => Ok(IpcResult::err(err.to_string(), false)),
        }
    }
}

#[tauri::command]
async fn unpair_peer(
    state: tauri::State<'_, AppState>,
    peer_id: String,
) -> Result<IpcResult<String>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match client.send_request(&Request::unpair(peer_id)).await {
            Ok(resp) if resp.ok => Ok(IpcResult::ok(resp.message)),
            Ok(resp) => Ok(IpcResult::err(resp.message, false)),
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let engine = match state.ensure_engine() {
            Ok(e) => e,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match engine.remove_peer(peer_id) {
            Ok(()) => Ok(IpcResult::ok("Peer removed".to_owned())),
            Err(err) => Ok(IpcResult::err(err.to_string(), false)),
        }
    }
}

#[tauri::command]
async fn list_messages(
    state: tauri::State<'_, AppState>,
    peer_id: Option<String>,
) -> Result<IpcResult<Vec<StoredMessage>>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match client.send_request(&Request::messages_list(peer_id)).await {
            Ok(resp) if resp.ok => match serde_json::from_str::<Vec<StoredMessage>>(&resp.message) {
                Ok(msgs) => Ok(IpcResult::ok(msgs)),
                Err(err) => Ok(IpcResult::err(err.to_string(), false)),
            },
            Ok(resp) => Ok(IpcResult::err(resp.message, false)),
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let engine = match state.ensure_engine() {
            Ok(e) => e,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        let target_peers: Vec<String> = match peer_id {
            Some(id) => vec![id],
            None => match engine.list_peers() {
                Ok(peers) => peers.into_iter().map(|p| p.id).collect(),
                Err(err) => return Ok(IpcResult::err(err.to_string(), false)),
            },
        };
        let mut all = Vec::new();
        for pid in target_peers {
            match engine.list_messages(pid, 200) {
                Ok(list) => {
                    for m in list {
                        all.push(StoredMessage {
                            id: m.id,
                            peer_id: m.peer_id,
                            direction: if m.direction == "outgoing" {
                                "out".to_owned()
                            } else {
                                "in".to_owned()
                            },
                            text: m.body,
                            timestamp_ms: m.timestamp_ms,
                            transport: "weave".to_owned(),
                            expires_at_ms: None,
                        });
                    }
                }
                Err(err) => return Ok(IpcResult::err(err.to_string(), false)),
            }
        }
        all.sort_by_key(|m| m.timestamp_ms);
        Ok(IpcResult::ok(all))
    }
}

#[tauri::command]
async fn send_message(
    state: tauri::State<'_, AppState>,
    payload: SendPayload,
) -> Result<IpcResult<String>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        let req = match Request::send(&payload) {
            Ok(r) => r,
            Err(err) => return Ok(IpcResult::err(err.to_string(), false)),
        };
        match client.send_request(&req).await {
            Ok(resp) if resp.ok => Ok(IpcResult::ok(resp.message)),
            Ok(resp) => Ok(IpcResult::err(resp.message, false)),
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let engine = match state.ensure_engine() {
            Ok(e) => e,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match engine.send_message(payload.peer_id, payload.message) {
            Ok(record) => Ok(IpcResult::ok(format!("Sent message #{}", record.id))),
            Err(err) => Ok(IpcResult::err(err.to_string(), false)),
        }
    }
}

#[tauri::command]
async fn clear_messages(
    state: tauri::State<'_, AppState>,
    peer_id: Option<String>,
) -> Result<IpcResult<String>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match client.send_request(&Request::messages_clear(peer_id)).await {
            Ok(resp) if resp.ok => Ok(IpcResult::ok(resp.message)),
            Ok(resp) => Ok(IpcResult::err(resp.message, false)),
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let engine = match state.ensure_engine() {
            Ok(e) => e,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match engine.clear_messages(peer_id) {
            Ok(()) => Ok(IpcResult::ok("Messages cleared".to_owned())),
            Err(err) => Ok(IpcResult::err(err.to_string(), false)),
        }
    }
}

#[tauri::command]
async fn set_relay_mode(
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<IpcResult<String>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match client.send_request(&Request::relay(enabled)).await {
            Ok(resp) if resp.ok => Ok(IpcResult::ok(resp.message)),
            Ok(resp) => Ok(IpcResult::err(resp.message, false)),
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let engine = match state.ensure_engine() {
            Ok(e) => e,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match engine.set_relay_mode(enabled) {
            Ok(status) => Ok(IpcResult::ok(if status.relay_enabled {
                "Relay mode enabled".to_owned()
            } else {
                "Relay mode disabled".to_owned()
            })),
            Err(err) => Ok(IpcResult::err(err.to_string(), false)),
        }
    }
}

#[tauri::command]
async fn get_storage_mode(
    state: tauri::State<'_, AppState>,
) -> Result<IpcResult<StorageModeStatusDto>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match client.send_request(&Request::storage_get_mode()).await {
            Ok(resp) if resp.ok => match serde_json::from_str::<StorageModeResponse>(&resp.message)
            {
                Ok(parsed) => Ok(IpcResult::ok(StorageModeStatusDto {
                    mode: parsed.mode,
                    disk_files_present: parsed.disk_files_present,
                })),
                Err(err) => Ok(IpcResult::err(err.to_string(), false)),
            },
            Ok(resp) => Ok(IpcResult::err(resp.message, false)),
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let engine = match state.ensure_engine() {
            Ok(e) => e,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match engine.get_status() {
            Ok(status) => Ok(IpcResult::ok(StorageModeStatusDto {
                mode: map_ffi_storage_mode(status.storage_mode),
                disk_files_present: matches!(
                    status.storage_mode,
                    FfiStorageMode::Encrypted | FfiStorageMode::Unencrypted
                ),
            })),
            Err(err) => Ok(IpcResult::err(err.to_string(), false)),
        }
    }
}

#[tauri::command]
async fn set_storage_mode(
    state: tauri::State<'_, AppState>,
    mode: MessageStorageMode,
    migrate: Option<bool>,
    wipe_disk: Option<bool>,
) -> Result<IpcResult<StorageModeStatusDto>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        let req = match Request::storage_set_mode(&StorageSetRequest {
            mode,
            migrate: migrate.unwrap_or(false),
            wipe_disk: wipe_disk.unwrap_or(true),
        }) {
            Ok(r) => r,
            Err(err) => return Ok(IpcResult::err(err.to_string(), false)),
        };
        match client.send_request(&req).await {
            Ok(resp) if resp.ok => match serde_json::from_str::<StorageModeResponse>(&resp.message)
            {
                Ok(parsed) => Ok(IpcResult::ok(StorageModeStatusDto {
                    mode: parsed.mode,
                    disk_files_present: parsed.disk_files_present,
                })),
                Err(err) => Ok(IpcResult::err(err.to_string(), false)),
            },
            Ok(resp) => Ok(IpcResult::err(resp.message, false)),
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let _ = (state, mode, migrate, wipe_disk);
        Ok(IpcResult::err(
            "Changing storage mode on mobile requires reinitializing WeaveEngine.".to_owned(),
            false,
        ))
    }
}

#[tauri::command]
async fn set_discoverable(
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<IpcResult<String>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match client.send_request(&Request::discover(enabled)).await {
            Ok(resp) if resp.ok => Ok(IpcResult::ok(resp.message)),
            Ok(resp) => Ok(IpcResult::err(resp.message, false)),
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let _ = (state, enabled);
        Ok(IpcResult::ok("Local discovery toggled".to_owned()))
    }
}

#[tauri::command]
async fn get_nearby_peers(
    state: tauri::State<'_, AppState>,
) -> Result<IpcResult<Vec<NearbyPeer>>, String> {
    #[cfg(desktop)]
    {
        let client = match state.client() {
            Ok(c) => c,
            Err(err) => return Ok(IpcResult::err(err, true)),
        };
        match client.send_request(&Request::nearby()).await {
            Ok(resp) if resp.ok => match serde_json::from_str::<Vec<NearbyPeer>>(&resp.message) {
                Ok(peers) => Ok(IpcResult::ok(peers)),
                Err(err) => Ok(IpcResult::err(err.to_string(), false)),
            },
            Ok(resp) => Ok(IpcResult::err(resp.message, false)),
            Err(err) => Ok(IpcResult::err(err.to_string(), is_offline_err(&err))),
        }
    }

    #[cfg(mobile)]
    {
        let _ = state;
        Ok(IpcResult::ok(Vec::new()))
    }
}

#[tauri::command]
async fn get_config(state: tauri::State<'_, AppState>) -> Result<IpcResult<AppConfigDto>, String> {
    match state.current_config() {
        Ok(cfg) => Ok(IpcResult::ok(cfg)),
        Err(err) => Ok(IpcResult::err(err, false)),
    }
}

#[tauri::command]
async fn set_socket_path(
    state: tauri::State<'_, AppState>,
    socket_path: String,
) -> Result<IpcResult<AppConfigDto>, String> {
    let trimmed = socket_path.trim();
    if trimmed.is_empty() {
        return Ok(IpcResult::err("Socket path must not be empty.", false));
    }
    if let Ok(mut guard) = state.socket_path.lock() {
        *guard = PathBuf::from(trimmed);
    }
    match state.current_config() {
        Ok(cfg) => Ok(IpcResult::ok(cfg)),
        Err(err) => Ok(IpcResult::err(err, false)),
    }
}

#[tauri::command]
async fn set_default_mode(
    state: tauri::State<'_, AppState>,
    mode: String,
) -> Result<IpcResult<AppConfigDto>, String> {
    let normalized = if mode == "cli" { "cli" } else { "gui" };
    if let Ok(mut guard) = state.default_mode.lock() {
        *guard = normalized.to_owned();
    }
    match state.current_config() {
        Ok(cfg) => Ok(IpcResult::ok(cfg)),
        Err(err) => Ok(IpcResult::err(err, false)),
    }
}

#[tauri::command]
async fn check_for_updates() -> Result<IpcResult<updater::UpdateCheckResult>, String> {
    match updater::check_for_updates(env!("CARGO_PKG_VERSION")).await {
        Ok(result) => Ok(IpcResult::ok(result)),
        Err(err) => Ok(IpcResult::err(err, false)),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_weave_vpn::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            get_status,
            list_peers,
            pair_peer,
            unpair_peer,
            list_messages,
            send_message,
            clear_messages,
            set_relay_mode,
            get_storage_mode,
            set_storage_mode,
            set_discoverable,
            get_nearby_peers,
            get_config,
            set_socket_path,
            set_default_mode,
            check_for_updates,
        ]);

    let result = builder.run(tauri::generate_context!());
    if let Err(err) = result {
        eprintln!("error while running Freeborn Mesh Tauri app: {err}");
    }
}
