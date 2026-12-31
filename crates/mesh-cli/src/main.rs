use clap::{Parser, Subcommand, ValueEnum};
use mesh_ipc::{
    DEFAULT_IPC_TIMEOUT, IPC_PROTOCOL_VERSION, IpcError, MeshClient, Request, SendPayload,
    StatusReport, resolve_socket_path,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

const EXIT_OK: i32 = 0;
const EXIT_CLIENT_ERROR: i32 = 1;
const EXIT_DAEMON_REJECTED: i32 = 2;
const EXIT_UNREACHABLE: i32 = 3;

#[derive(Debug, Parser)]
#[command(
    name = "freeborn-mesh",
    version,
    about = "Control the local Freeborn Mesh daemon"
)]
struct Cli {
    /// Emit machine-readable JSON output for all commands.
    #[arg(long, global = true)]
    json: bool,

    /// Override the daemon Unix domain socket path.
    #[arg(long, global = true, value_name = "PATH")]
    socket: Option<PathBuf>,

    /// Override the IPC request timeout in milliseconds.
    #[arg(long, global = true, value_name = "MS")]
    timeout_ms: Option<u64>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show daemon state and the selected transport policy.
    Status,
    /// Add a peer's 32-byte Ed25519 PeerId as 64 lowercase hexadecimal characters.
    Pair { peer_id: String },
    /// Set the local relay preference; daemon traffic stays direct.
    Relay { mode: RelayMode },
    /// Send encrypted text through the selected direct or relay path.
    Send {
        peer_id: String,
        /// Message text, or "-" to read the message from stdin.
        message: Option<String>,
        /// Read the message payload from stdin.
        #[arg(long)]
        stdin: bool,
        /// Direct peer address; required when relay preference is off.
        #[arg(long)]
        address: Option<SocketAddr>,
        /// TLS name for the direct peer.
        #[arg(long)]
        server_name: Option<String>,
        /// Pinned peer certificate for the direct connection.
        #[arg(long)]
        peer_certificate: Option<PathBuf>,
    },
    /// Show local node identity and transport capabilities.
    Identity,
    /// Show paired peers and configured TUN routes.
    Peers,
    /// Check socket health, daemon reachability, and protocol compatibility.
    Doctor,
    /// Read or update local Freeborn Mesh launcher configuration.
    Config {
        #[command(subcommand)]
        action: ConfigCommand,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigCommand {
    /// Read or write defaultMode in ~/.config/freeborn-mesh/launcher.json.
    DefaultMode {
        /// New default launch mode (gui or cli). Omit to read current value.
        mode: Option<LauncherMode>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LauncherMode {
    Gui,
    Cli,
}

impl LauncherMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Gui => "gui",
            Self::Cli => "cli",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum RelayMode {
    On,
    Off,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LauncherConfigFile {
    default_mode: LauncherMode,
}

#[derive(Debug, Serialize)]
struct IdentityOutput {
    peer_id: Option<String>,
    tun_address: Option<String>,
    tun_mode: Option<String>,
    relay_enabled: bool,
    quic_enabled: bool,
}

#[derive(Debug, Serialize)]
struct PeersOutput {
    paired_peers: Vec<String>,
    tun_peer_routes: Vec<String>,
}

#[derive(Debug, Serialize)]
struct DoctorCheck {
    name: &'static str,
    ok: bool,
    detail: String,
}

#[derive(Debug, Serialize)]
struct DoctorReport {
    ok: bool,
    socket_path: String,
    expected_protocol_version: u32,
    protocol_version: Option<u32>,
    policy_managed: Option<bool>,
    quic_enabled: Option<bool>,
    transport_session: Option<String>,
    last_negotiated_group: Option<String>,
    checks: Vec<DoctorCheck>,
}

#[derive(Debug, Serialize)]
struct CommandOutcome {
    ok: bool,
    command: &'static str,
    message: String,
}

#[derive(Debug)]
struct CliError {
    exit_code: i32,
    message: String,
}

impl CliError {
    fn client(message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_CLIENT_ERROR,
            message: message.into(),
        }
    }

    fn ipc(err: IpcError) -> Self {
        let exit_code = exit_code_for_ipc_error(&err);
        Self {
            exit_code,
            message: err.to_string(),
        }
    }
}

fn exit_code_for_ipc_error(err: &IpcError) -> i32 {
    match err {
        IpcError::Daemon(_) => EXIT_DAEMON_REJECTED,
        IpcError::RequestTooLarge => EXIT_CLIENT_ERROR,
        IpcError::Timeout | IpcError::Io(_) | IpcError::Json(_) | IpcError::ResponseTooLarge => {
            EXIT_UNREACHABLE
        }
    }
}

fn is_valid_peer_id(peer_id: &str) -> bool {
    peer_id.len() == 64
        && peer_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate_peer_id(peer_id: &str) -> Result<(), CliError> {
    if is_valid_peer_id(peer_id) {
        Ok(())
    } else {
        Err(CliError::client(
            "invalid peer_id: expected exactly 64 lowercase hexadecimal characters",
        ))
    }
}

fn resolve_timeout(timeout_ms: Option<u64>) -> Result<Duration, CliError> {
    match timeout_ms {
        None => Ok(DEFAULT_IPC_TIMEOUT),
        Some(0) => Err(CliError::client("--timeout-ms must be greater than 0")),
        Some(ms) => Ok(Duration::from_millis(ms)),
    }
}

fn resolve_send_message(message: Option<String>, use_stdin: bool) -> Result<String, CliError> {
    let read_from_stdin = use_stdin || matches!(message.as_deref(), Some("-"));
    if read_from_stdin {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|err| CliError::client(format!("failed to read message from stdin: {err}")))?;
        return Ok(buf);
    }
    message
        .ok_or_else(|| CliError::client("missing message argument (pass text, \"-\", or --stdin)"))
}

fn launcher_config_path_from_home(home: &Path) -> PathBuf {
    home.join(".config")
        .join("freeborn-mesh")
        .join("launcher.json")
}

fn launcher_config_path() -> Result<PathBuf, CliError> {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| CliError::client("HOME environment variable is not set"))?;
    Ok(launcher_config_path_from_home(Path::new(&home)))
}

fn read_launcher_mode(path: &Path) -> LauncherMode {
    let Ok(raw) = fs::read_to_string(path) else {
        return LauncherMode::Gui;
    };
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return LauncherMode::Gui;
    };
    match parsed
        .get("defaultMode")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("cli") => LauncherMode::Cli,
        Some("gui") => LauncherMode::Gui,
        _ => LauncherMode::Gui,
    }
}

fn write_launcher_mode(path: &Path, mode: LauncherMode) -> Result<(), CliError> {
    let dir = path
        .parent()
        .ok_or_else(|| CliError::client("launcher config path has no parent directory"))?;
    fs::create_dir_all(dir)
        .map_err(|err| CliError::client(format!("failed to create {}: {err}", dir.display())))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }

    let payload = serde_json::to_string_pretty(&LauncherConfigFile { default_mode: mode })
        .map_err(|err| CliError::client(format!("failed to encode launcher config: {err}")))?;
    let payload = format!("{payload}\n");

    let tmp_path = dir.join(format!("launcher.json.{}.tmp", std::process::id()));

    let mut file = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp_path)
        }
        #[cfg(not(unix))]
        {
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp_path)
        }
    }
    .map_err(|err| CliError::client(format!("failed to write {}: {err}", tmp_path.display())))?;

    file.write_all(payload.as_bytes())
        .and_then(|()| file.flush())
        .map_err(|err| {
            let _ = fs::remove_file(&tmp_path);
            CliError::client(format!("failed to write {}: {err}", tmp_path.display()))
        })?;
    drop(file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600)).map_err(|err| {
            let _ = fs::remove_file(&tmp_path);
            CliError::client(format!(
                "failed to set permissions on {}: {err}",
                tmp_path.display()
            ))
        })?;
    }

    fs::rename(&tmp_path, path).map_err(|err| {
        let _ = fs::remove_file(&tmp_path);
        CliError::client(format!("failed to replace {}: {err}", path.display()))
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|err| {
            CliError::client(format!(
                "failed to set permissions on {}: {err}",
                path.display()
            ))
        })?;
    }

    Ok(())
}

fn print_json<T: Serialize>(value: &T) -> Result<(), CliError> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|err| CliError::client(format!("failed to serialize output: {err}")))?;
    println!("{text}");
    Ok(())
}

fn emit_command_result(
    command: &'static str,
    ok: bool,
    message: String,
    json: bool,
) -> Result<i32, CliError> {
    if json {
        print_json(&CommandOutcome {
            ok,
            command,
            message,
        })?;
    } else {
        println!("{message}");
    }
    Ok(if ok { EXIT_OK } else { EXIT_DAEMON_REJECTED })
}

fn format_identity_text(report: &StatusReport) -> String {
    [
        format!(
            "peer_id={}",
            report.peer_id.as_deref().unwrap_or("unavailable")
        ),
        format!(
            "tun_address={}",
            report.tun_address.as_deref().unwrap_or("none")
        ),
        format!("tun_mode={}", report.tun_mode.as_deref().unwrap_or("none")),
        format!("relay_enabled={}", report.relay_enabled),
        format!("quic_enabled={}", report.quic_enabled),
    ]
    .join("\n")
}

fn format_peers_text(report: &StatusReport) -> String {
    let mut lines = Vec::new();
    if report.paired_peers.is_empty() {
        lines.push("paired_peers=0".to_string());
    } else {
        lines.push(format!("paired_peers={}", report.paired_peers.len()));
        for peer in &report.paired_peers {
            lines.push(format!("  {peer}"));
        }
    }
    if report.tun_peer_routes.is_empty() {
        lines.push("tun_peer_routes=0".to_string());
    } else {
        lines.push(format!("tun_peer_routes={}", report.tun_peer_routes.len()));
        for route in &report.tun_peer_routes {
            lines.push(format!("  {route}"));
        }
    }
    lines.join("\n")
}

async fn run_status(client: &MeshClient, json: bool) -> Result<i32, CliError> {
    match client.status_json().await {
        Ok(report) => {
            if json {
                print_json(&report)?;
            } else {
                println!("{}", report.raw_status);
            }
            Ok(EXIT_OK)
        }
        Err(IpcError::Daemon(_)) => {
            // Fallback for legacy daemons that do not implement status_json.
            let resp = client.status().await.map_err(CliError::ipc)?;
            if json {
                print_json(&serde_json::json!({
                    "ok": resp.ok,
                    "message": resp.message,
                    "legacy": true,
                }))?;
            } else {
                println!("{}", resp.message);
            }
            Ok(if resp.ok {
                EXIT_OK
            } else {
                EXIT_DAEMON_REJECTED
            })
        }
        Err(err) => Err(CliError::ipc(err)),
    }
}

async fn run_doctor(client: &MeshClient, json: bool) -> Result<i32, CliError> {
    let socket_path = client.socket_path();
    let mut checks = Vec::new();
    let mut socket_ok = false;

    match fs::symlink_metadata(socket_path) {
        Ok(meta) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::{FileTypeExt, PermissionsExt};
                let is_socket = meta.file_type().is_socket();
                let mode = meta.permissions().mode() & 0o777;
                socket_ok = is_socket;
                checks.push(DoctorCheck {
                    name: "socket",
                    ok: is_socket,
                    detail: format!(
                        "path={} type={} mode={mode:04o}",
                        socket_path.display(),
                        if is_socket {
                            "unix_socket"
                        } else {
                            "not_socket"
                        }
                    ),
                });
            }
            #[cfg(not(unix))]
            {
                let _ = meta;
                socket_ok = true;
                checks.push(DoctorCheck {
                    name: "socket",
                    ok: true,
                    detail: format!("path={}", socket_path.display()),
                });
            }
        }
        Err(err) => {
            checks.push(DoctorCheck {
                name: "socket",
                ok: false,
                detail: format!("path={} error={err}", socket_path.display()),
            });
        }
    }

    let mut protocol_version = None;
    let mut policy_managed = None;
    let mut quic_enabled = None;
    let mut transport_session = None;
    let mut last_negotiated_group = None;
    let mut daemon_reachable = false;
    let mut healthy = socket_ok;

    match client.status_json().await {
        Ok(report) => {
            daemon_reachable = true;
            let version_ok = report.protocol_version == IPC_PROTOCOL_VERSION;
            protocol_version = Some(report.protocol_version);
            policy_managed = Some(report.policy_managed);
            quic_enabled = Some(report.quic_enabled);
            transport_session = Some(report.transport_session.clone());
            last_negotiated_group = report.last_negotiated_group.clone();

            checks.push(DoctorCheck {
                name: "daemon_ipc",
                ok: true,
                detail: format!("reachable state={}", report.state),
            });
            checks.push(DoctorCheck {
                name: "protocol_version",
                ok: version_ok,
                detail: format!(
                    "daemon={} cli={IPC_PROTOCOL_VERSION}",
                    report.protocol_version
                ),
            });
            checks.push(DoctorCheck {
                name: "policy_managed",
                ok: true,
                detail: report.policy_managed.to_string(),
            });
            checks.push(DoctorCheck {
                name: "quic_enabled",
                ok: true,
                detail: report.quic_enabled.to_string(),
            });
            checks.push(DoctorCheck {
                name: "transport_session",
                ok: true,
                detail: report.transport_session,
            });
            checks.push(DoctorCheck {
                name: "last_negotiated_group",
                ok: true,
                detail: report
                    .last_negotiated_group
                    .unwrap_or_else(|| "none".to_string()),
            });

            if !version_ok {
                healthy = false;
            }
        }
        Err(err) => {
            let err_exit = exit_code_for_ipc_error(&err);
            if err_exit == EXIT_DAEMON_REJECTED {
                daemon_reachable = true;
            }
            healthy = false;
            checks.push(DoctorCheck {
                name: "daemon_ipc",
                ok: false,
                detail: err.to_string(),
            });
        }
    }

    let doctor_report = DoctorReport {
        ok: healthy,
        socket_path: socket_path.display().to_string(),
        expected_protocol_version: IPC_PROTOCOL_VERSION,
        protocol_version,
        policy_managed,
        quic_enabled,
        transport_session,
        last_negotiated_group,
        checks,
    };

    if json {
        print_json(&doctor_report)?;
    } else {
        println!(
            "doctor={}",
            if doctor_report.ok { "ok" } else { "unhealthy" }
        );
        for check in &doctor_report.checks {
            let status = if check.ok { "ok" } else { "fail" };
            println!("[{status}] {}: {}", check.name, check.detail);
        }
    }

    if doctor_report.ok {
        Ok(EXIT_OK)
    } else if !daemon_reachable {
        Ok(EXIT_UNREACHABLE)
    } else {
        Ok(EXIT_DAEMON_REJECTED)
    }
}

async fn execute(cli: Cli) -> Result<i32, CliError> {
    let json = cli.json;

    if let Command::Config {
        action: ConfigCommand::DefaultMode { mode },
    } = cli.command
    {
        let path = launcher_config_path()?;
        let active_mode = match mode {
            Some(new_mode) => {
                write_launcher_mode(&path, new_mode)?;
                new_mode
            }
            None => read_launcher_mode(&path),
        };
        if json {
            print_json(&serde_json::json!({
                "defaultMode": active_mode.as_str(),
                "path": path.display().to_string(),
            }))?;
        } else {
            println!("{}", active_mode.as_str());
        }
        return Ok(EXIT_OK);
    }

    let timeout = resolve_timeout(cli.timeout_ms)?;
    let socket_path = resolve_socket_path(cli.socket.as_deref());
    let client = MeshClient::new(socket_path).with_timeout(timeout);

    match cli.command {
        Command::Status => run_status(&client, json).await,
        Command::Pair { peer_id } => {
            validate_peer_id(&peer_id)?;
            let resp = client
                .send_request(&Request::pair(peer_id))
                .await
                .map_err(CliError::ipc)?;
            emit_command_result("pair", resp.ok, resp.message, json)
        }
        Command::Relay { mode } => {
            let enabled = matches!(mode, RelayMode::On);
            let resp = client
                .send_request(&Request::relay(enabled))
                .await
                .map_err(CliError::ipc)?;
            emit_command_result("relay", resp.ok, resp.message, json)
        }
        Command::Send {
            peer_id,
            message,
            stdin,
            address,
            server_name,
            peer_certificate,
        } => {
            validate_peer_id(&peer_id)?;
            let message = resolve_send_message(message, stdin)?;
            let peer_certificate_pem = match peer_certificate {
                Some(path) => Some(tokio::fs::read_to_string(&path).await.map_err(|err| {
                    CliError::client(format!(
                        "failed to read peer certificate {}: {err}",
                        path.display()
                    ))
                })?),
                None => None,
            };
            let payload = SendPayload {
                peer_id,
                message,
                address,
                server_name,
                peer_certificate_pem,
                ttl_secs: None,
            };
            let request = Request::send(&payload)
                .map_err(|err| CliError::client(format!("failed to encode send payload: {err}")))?;
            let resp = client.send_request(&request).await.map_err(CliError::ipc)?;
            emit_command_result("send", resp.ok, resp.message, json)
        }
        Command::Identity => {
            let report = client.status_json().await.map_err(CliError::ipc)?;
            if json {
                print_json(&IdentityOutput {
                    peer_id: report.peer_id,
                    tun_address: report.tun_address,
                    tun_mode: report.tun_mode,
                    relay_enabled: report.relay_enabled,
                    quic_enabled: report.quic_enabled,
                })?;
            } else {
                println!("{}", format_identity_text(&report));
            }
            Ok(EXIT_OK)
        }
        Command::Peers => {
            let report = client.status_json().await.map_err(CliError::ipc)?;
            if json {
                print_json(&PeersOutput {
                    paired_peers: report.paired_peers,
                    tun_peer_routes: report.tun_peer_routes,
                })?;
            } else {
                println!("{}", format_peers_text(&report));
            }
            Ok(EXIT_OK)
        }
        Command::Doctor => run_doctor(&client, json).await,
        Command::Config { .. } => unreachable!("handled before connecting to daemon"),
    }
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let json = cli.json;
    match execute(cli).await {
        Ok(code) => {
            if code != EXIT_OK {
                std::process::exit(code);
            }
        }
        Err(err) => {
            if json {
                let payload = serde_json::json!({
                    "ok": false,
                    "error": err.message,
                    "exitCode": err.exit_code,
                });
                eprintln!("{payload}");
            } else {
                eprintln!("error: {}", err.message);
            }
            std::process::exit(err.exit_code);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "freeborn-mesh-cli-unit-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ))
    }

    #[test]
    fn cli_parses_global_flags_and_subcommands() {
        let cli = Cli::try_parse_from([
            "freeborn-mesh",
            "--json",
            "--socket",
            "/tmp/test.sock",
            "--timeout-ms",
            "2500",
            "status",
        ])
        .unwrap();
        assert!(cli.json);
        assert_eq!(cli.socket.as_deref(), Some(Path::new("/tmp/test.sock")));
        assert_eq!(cli.timeout_ms, Some(2500));
        assert!(matches!(cli.command, Command::Status));

        // Global flags accepted after subcommand.
        let cli = Cli::try_parse_from(["freeborn-mesh", "identity", "--json"]).unwrap();
        assert!(cli.json);
        assert!(matches!(cli.command, Command::Identity));

        let cli = Cli::try_parse_from(["freeborn-mesh", "peers"]).unwrap();
        assert!(matches!(cli.command, Command::Peers));

        let cli = Cli::try_parse_from(["freeborn-mesh", "doctor"]).unwrap();
        assert!(matches!(cli.command, Command::Doctor));

        let cli = Cli::try_parse_from(["freeborn-mesh", "config", "default-mode", "cli"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Config {
                action: ConfigCommand::DefaultMode {
                    mode: Some(LauncherMode::Cli)
                }
            }
        ));

        let cli = Cli::try_parse_from([
            "freeborn-mesh",
            "send",
            &"a".repeat(64),
            "--stdin",
            "--address",
            "127.0.0.1:4433",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::Send {
                stdin: true,
                message: None,
                ..
            }
        ));

        // --version triggers DisplayVersion error from clap.
        let err = Cli::try_parse_from(["freeborn-mesh", "--version"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayVersion);
    }

    #[test]
    fn peer_id_validation_requires_64_lowercase_hex() {
        let valid = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
        assert!(is_valid_peer_id(valid));
        assert!(validate_peer_id(valid).is_ok());

        // Uppercase rejected.
        assert!(!is_valid_peer_id(&valid.to_ascii_uppercase()));
        // Wrong length rejected.
        assert!(!is_valid_peer_id("abcd"));
        assert!(!is_valid_peer_id(&"a".repeat(63)));
        assert!(!is_valid_peer_id(&"a".repeat(65)));
        // Non-hex rejected.
        assert!(!is_valid_peer_id(&format!("g{}", &valid[1..])));
    }

    #[test]
    fn exit_code_mapping_matches_contract() {
        assert_eq!(
            exit_code_for_ipc_error(&IpcError::Timeout),
            EXIT_UNREACHABLE
        );
        assert_eq!(
            exit_code_for_ipc_error(&IpcError::Io(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "refused"
            ))),
            EXIT_UNREACHABLE
        );
        assert_eq!(
            exit_code_for_ipc_error(&IpcError::ResponseTooLarge),
            EXIT_UNREACHABLE
        );
        assert_eq!(
            exit_code_for_ipc_error(&IpcError::Daemon("policy denied".into())),
            EXIT_DAEMON_REJECTED
        );
        assert_eq!(
            exit_code_for_ipc_error(&IpcError::RequestTooLarge),
            EXIT_CLIENT_ERROR
        );
    }

    #[test]
    fn launcher_default_mode_roundtrip_and_permissions() {
        let temp_home = unique_temp_dir("launcher");
        let path = launcher_config_path_from_home(&temp_home);

        // Missing file defaults to gui.
        assert_eq!(read_launcher_mode(&path), LauncherMode::Gui);

        // Write cli mode and verify content and permissions.
        write_launcher_mode(&path, LauncherMode::Cli).unwrap();
        assert_eq!(read_launcher_mode(&path), LauncherMode::Cli);

        let raw = fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            parsed.get("defaultMode").and_then(|v| v.as_str()),
            Some("cli")
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Write gui mode and verify readback.
        write_launcher_mode(&path, LauncherMode::Gui).unwrap();
        assert_eq!(read_launcher_mode(&path), LauncherMode::Gui);

        // Invalid JSON falls back to gui.
        fs::write(&path, "{not-valid-json").unwrap();
        assert_eq!(read_launcher_mode(&path), LauncherMode::Gui);

        let _ = fs::remove_dir_all(&temp_home);
    }
}
