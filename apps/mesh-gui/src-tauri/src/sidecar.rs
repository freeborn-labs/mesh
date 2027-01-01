//! Desktop-only sidecar lifecycle management for `freeborn-meshd`.
//!
//! When packaging with Tauri `externalBin`, place target-tripled binaries at:
//! `src-tauri/binaries/freeborn-meshd-<target-triple>[.exe]`
//! and add `"externalBin": ["binaries/freeborn-meshd"]` under `bundle` in `tauri.conf.json`.

use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
};

pub const DAEMON_ENV_OVERRIDE: &str = "FREEBORN_MESH_DAEMON";
pub const DAEMON_BINARY_NAME: &str = if cfg!(windows) {
    "freeborn-meshd.exe"
} else {
    "freeborn-meshd"
};

#[derive(Default)]
pub struct SidecarManager {
    child: Mutex<Option<Child>>,
}

impl SidecarManager {
    pub fn find_daemon_binary() -> Option<PathBuf> {
        if let Some(override_path) = std::env::var_os(DAEMON_ENV_OVERRIDE) {
            let path = PathBuf::from(override_path);
            if path.is_file() {
                return Some(path);
            }
        }

        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let sibling = dir.join(DAEMON_BINARY_NAME);
            if sibling.is_file() {
                return Some(sibling);
            }
            // macOS bundle Resources directory fallback
            let resources = dir.join("../Resources").join(DAEMON_BINARY_NAME);
            if resources.is_file() {
                return Some(resources);
            }
        }

        for candidate in [
            "../../../target/release/freeborn-meshd",
            "../../../target/debug/freeborn-meshd",
            "../../target/release/freeborn-meshd",
            "../../target/debug/freeborn-meshd",
        ] {
            let path = Path::new(candidate);
            if path.is_file() {
                return Some(path.to_path_buf());
            }
        }
        None
    }

    pub fn ensure_started(&self, socket_path: &Path) -> Result<bool, String> {
        if socket_path.exists() {
            return Ok(false);
        }
        let mut guard = self
            .child
            .lock()
            .map_err(|_| "sidecar lock poisoned".to_owned())?;
        if let Some(child) = guard.as_mut()
            && child.try_wait().ok().flatten().is_none()
        {
            return Ok(false);
        }
        let Some(binary) = Self::find_daemon_binary() else {
            return Ok(false);
        };
        let spawned = Command::new(binary)
            .env(mesh_ipc::SOCKET_ENV, socket_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| format!("failed to launch {DAEMON_BINARY_NAME}: {err}"))?;
        *guard = Some(spawned);
        Ok(true)
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for SidecarManager {
    fn drop(&mut self) {
        self.stop();
    }
}
