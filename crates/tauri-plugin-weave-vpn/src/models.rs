use serde::{Deserialize, Serialize};

/// iOS NetworkExtension packet tunnel hard memory ceiling (50 MiB).
pub const IOS_NE_MEMORY_CEILING_BYTES: u64 = 50 * 1024 * 1024;

/// Default QUIC-compatible TUN MTU matching `weave_tun::QUIC_MTU`.
pub const DEFAULT_TUN_MTU: u16 = 1280;

/// Active mobile VPN backend reported to the frontend.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum VpnBackendKind {
    #[default]
    None,
    AndroidVpnService,
    IosPacketTunnel,
    LocalDaemon,
}

/// Lifecycle state of the platform tunnel.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum VpnStatus {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Disconnecting,
    Error,
}

/// Storage mode passed through to `weave-ffi` (`StorageMode`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StorageMode {
    #[default]
    Encrypted,
    RamOnly,
    Unencrypted,
}

/// Request payload for `start_vpn`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartVpnRequest {
    /// Optional relay endpoint. Relay mode stays fail-closed when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_endpoint: Option<String>,
    /// Optional MTU override (defaults to `1280`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtu: Option<u16>,
    /// Message persistence mode for the tunnel process.
    #[serde(default)]
    pub storage_mode: StorageMode,
    /// Optional explicit state directory override (defaults to app-private container).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_dir: Option<String>,
}

/// Snapshot returned by `start_vpn`, `stop_vpn`, and `get_vpn_state`.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnStateResponse {
    pub status: VpnStatus,
    pub backend: VpnBackendKind,
    pub tun_active: bool,
    pub relay_enabled: bool,
    pub estimated_memory_bytes: u64,
    pub memory_ceiling_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

impl VpnStateResponse {
    pub fn disconnected(backend: VpnBackendKind) -> Self {
        Self {
            status: VpnStatus::Disconnected,
            backend,
            tun_active: false,
            relay_enabled: false,
            estimated_memory_bytes: 0,
            memory_ceiling_bytes: IOS_NE_MEMORY_CEILING_BYTES,
            last_error: None,
        }
    }
}
