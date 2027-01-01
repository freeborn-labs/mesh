use serde::de::DeserializeOwned;
use tauri::{AppHandle, Runtime, plugin::PluginApi};

use crate::{
    error::{Error, Result},
    models::{StartVpnRequest, VpnBackendKind, VpnStateResponse},
};

pub fn init<R: Runtime, C: DeserializeOwned>(
    app: &AppHandle<R>,
    _api: PluginApi<R, C>,
) -> Result<WeaveVpn<R>> {
    Ok(WeaveVpn(app.clone()))
}

/// Desktop no-op stub for `tauri-plugin-weave-vpn`.
///
/// Desktop builds route mesh networking through the `freeborn-meshd` sidecar daemon
/// rather than mobile platform VPN APIs.
pub struct WeaveVpn<R: Runtime>(#[allow(dead_code)] AppHandle<R>);

impl<R: Runtime> WeaveVpn<R> {
    pub fn start_vpn(&self, _payload: StartVpnRequest) -> Result<VpnStateResponse> {
        Err(Error::UnsupportedPlatform(
            "use the freeborn-meshd sidecar on desktop platforms",
        ))
    }

    pub fn stop_vpn(&self) -> Result<VpnStateResponse> {
        Ok(VpnStateResponse::disconnected(VpnBackendKind::None))
    }

    pub fn get_vpn_state(&self) -> Result<VpnStateResponse> {
        Ok(VpnStateResponse::disconnected(VpnBackendKind::None))
    }

    #[cfg(feature = "root")]
    pub fn is_daemon_available(&self) -> Result<bool> {
        Ok(false)
    }
}
