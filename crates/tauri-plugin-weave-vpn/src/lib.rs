use tauri::{
    Manager, Runtime,
    plugin::{Builder, TauriPlugin},
};

pub use models::{
    DEFAULT_TUN_MTU, IOS_NE_MEMORY_CEILING_BYTES, StartVpnRequest, StorageMode, VpnBackendKind,
    VpnStateResponse, VpnStatus,
};

#[cfg(desktop)]
mod desktop;
#[cfg(mobile)]
mod mobile;

mod commands;
mod error;
mod models;

pub use error::{Error, Result};

#[cfg(desktop)]
use desktop::WeaveVpn;
#[cfg(mobile)]
use mobile::WeaveVpn;

/// Extensions to [`tauri::App`], [`tauri::AppHandle`], and [`tauri::Window`] to access
/// the `weave-vpn` mobile VPN plugin APIs.
pub trait WeaveVpnExt<R: Runtime> {
    fn weave_vpn(&self) -> &WeaveVpn<R>;
}

impl<R: Runtime, T: Manager<R>> WeaveVpnExt<R> for T {
    fn weave_vpn(&self) -> &WeaveVpn<R> {
        self.state::<WeaveVpn<R>>().inner()
    }
}

/// Initialize the `weave-vpn` Tauri v2 plugin.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("weave-vpn")
        .invoke_handler(tauri::generate_handler![
            commands::start_vpn,
            commands::stop_vpn,
            commands::get_vpn_state,
            commands::is_root_daemon_available,
        ])
        .setup(|app, api| {
            #[cfg(mobile)]
            let vpn = mobile::init(app, api)?;
            #[cfg(desktop)]
            let vpn = desktop::init(app, api)?;
            app.manage(vpn);
            Ok(())
        })
        .build()
}
