use serde::de::DeserializeOwned;
use tauri::{
    AppHandle, Runtime,
    plugin::{PluginApi, PluginHandle},
};

use crate::{
    error::{Error, Result},
    models::{DEFAULT_TUN_MTU, StartVpnRequest, VpnStateResponse},
};

#[cfg(target_os = "ios")]
tauri::ios_plugin_binding!(init_plugin_weave_vpn);

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    api: PluginApi<R, C>,
) -> Result<WeaveVpn<R>> {
    #[cfg(target_os = "android")]
    let handle = api.register_android_plugin("dev.freeborn.mesh.vpn", "WeaveVpnPlugin")?;
    #[cfg(target_os = "ios")]
    let handle = api.register_ios_plugin(init_plugin_weave_vpn)?;
    Ok(WeaveVpn(handle))
}

/// Mobile bridge invoking the native Android (`WeaveVpnPlugin.kt`) or iOS
/// (`WeaveVpnPlugin.swift`) implementations.
pub struct WeaveVpn<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> WeaveVpn<R> {
    pub fn start_vpn(&self, mut payload: StartVpnRequest) -> Result<VpnStateResponse> {
        if let Some(mtu) = payload.mtu
            && !(576..=9000).contains(&mtu)
        {
            return Err(Error::InvalidArgument(format!(
                "mtu must be between 576 and 9000 bytes (got {mtu})"
            )));
        }
        payload.mtu.get_or_insert(DEFAULT_TUN_MTU);
        self.0
            .run_mobile_plugin("startVpn", payload)
            .map_err(Into::into)
    }

    pub fn stop_vpn(&self) -> Result<VpnStateResponse> {
        self.0.run_mobile_plugin("stopVpn", ()).map_err(Into::into)
    }

    pub fn get_vpn_state(&self) -> Result<VpnStateResponse> {
        self.0
            .run_mobile_plugin("getVpnState", ())
            .map_err(Into::into)
    }

    #[cfg(feature = "root")]
    pub fn is_daemon_available(&self) -> Result<bool> {
        self.0
            .run_mobile_plugin("isRootDaemonAvailable", ())
            .map_err(Into::into)
    }
}
