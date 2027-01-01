use tauri::{AppHandle, Runtime, command};

use crate::{
    WeaveVpnExt,
    error::Result,
    models::{StartVpnRequest, VpnStateResponse},
};

#[command]
pub(crate) async fn start_vpn<R: Runtime>(
    app: AppHandle<R>,
    payload: Option<StartVpnRequest>,
) -> Result<VpnStateResponse> {
    app.weave_vpn().start_vpn(payload.unwrap_or_default())
}

#[command]
pub(crate) async fn stop_vpn<R: Runtime>(app: AppHandle<R>) -> Result<VpnStateResponse> {
    app.weave_vpn().stop_vpn()
}

#[command]
pub(crate) async fn get_vpn_state<R: Runtime>(app: AppHandle<R>) -> Result<VpnStateResponse> {
    app.weave_vpn().get_vpn_state()
}

#[command]
pub(crate) async fn is_root_daemon_available<R: Runtime>(app: AppHandle<R>) -> Result<bool> {
    #[cfg(feature = "root")]
    {
        app.weave_vpn().is_daemon_available()
    }
    #[cfg(not(feature = "root"))]
    {
        let _ = app;
        Ok(false)
    }
}
