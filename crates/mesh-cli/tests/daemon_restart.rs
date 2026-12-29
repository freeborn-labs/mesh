use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn unique_temp_dir() -> PathBuf {
    fs::canonicalize(std::env::temp_dir())
        .unwrap_or_else(|_| std::env::temp_dir())
        .join(format!(
            "freeborn-mesh-cli-integration-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ))
}

fn daemon_binary() -> PathBuf {
    if let Some(path) = std::env::var_os("FREEBORN_MESH_DAEMON_TEST_BIN") {
        return PathBuf::from(path);
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    target.join("debug/freeborn-meshd")
}

fn build_daemon() -> std::io::Result<()> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let project_root = manifest_dir.join("../..");
    let status = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(project_root)
        .args(["build", "-p", "mesh-daemon", "--bin", "freeborn-meshd"])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(
            "could not build freeborn-meshd for integration test",
        ))
    }
}

fn start_daemon(binary: &PathBuf, socket: &PathBuf, state: &PathBuf) -> std::io::Result<Child> {
    Command::new(binary)
        .env("FREEBORN_MESH_SOCKET", socket)
        .env("FREEBORN_MESH_STATE", state)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
}

fn run_cli(socket: &PathBuf, arguments: &[&str]) -> std::io::Result<std::process::Output> {
    Command::new(env!("CARGO_BIN_EXE_freeborn-mesh"))
        .env("FREEBORN_MESH_SOCKET", socket)
        .args(arguments)
        .output()
}

fn wait_for_cli(socket: &PathBuf, daemon: &mut Child) -> std::io::Result<std::process::Output> {
    for _ in 0..100 {
        if let Ok(output) = run_cli(socket, &["status"])
            && output.status.success()
        {
            return Ok(output);
        }
        if daemon.try_wait()?.is_some() {
            return Err(std::io::Error::other("daemon exited before accepting IPC"));
        }
        thread::sleep(Duration::from_millis(20));
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "daemon did not become ready for CLI requests",
    ))
}

fn stop_daemon(daemon: &mut Child) -> std::io::Result<()> {
    daemon.kill()?;
    let _ = daemon.wait()?;
    Ok(())
}

#[test]
fn cli_state_survives_daemon_restart() -> std::io::Result<()> {
    let directory = unique_temp_dir();
    fs::create_dir(&directory)?;
    let socket = PathBuf::from(format!(
        "/tmp/fbm-{}-{}.sock",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    let state = directory.join("state/state.json");
    build_daemon()?;
    let binary = daemon_binary();
    assert!(
        binary.is_file(),
        "build freeborn-meshd first: {}",
        binary.display()
    );
    let peer_id = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

    let mut daemon = start_daemon(&binary, &socket, &state)?;
    let first = wait_for_cli(&socket, &mut daemon)?;
    assert!(String::from_utf8_lossy(&first.stdout).contains("mode=direct"));
    assert!(run_cli(&socket, &["pair", peer_id])?.status.success());
    let relay = run_cli(&socket, &["relay", "on"])?;
    assert!(
        relay.status.success(),
        "relay command failed: {} {}",
        String::from_utf8_lossy(&relay.stdout),
        String::from_utf8_lossy(&relay.stderr)
    );
    stop_daemon(&mut daemon)?;

    let mut daemon = start_daemon(&binary, &socket, &state)?;
    let restored = wait_for_cli(&socket, &mut daemon)?;
    let restored = String::from_utf8_lossy(&restored.stdout);
    assert!(restored.contains("mode=direct; relay_preference=on"));
    assert!(restored.contains("paired_peers=1"));
    assert!(run_cli(&socket, &["relay", "off"])?.status.success());
    let direct = run_cli(&socket, &["status"])?;
    assert!(String::from_utf8_lossy(&direct.stdout).contains("mode=direct; relay_preference=off"));
    stop_daemon(&mut daemon)?;

    let _ = fs::remove_file(&socket);
    fs::remove_dir_all(directory)
}
