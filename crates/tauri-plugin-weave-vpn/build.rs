const COMMANDS: &[&str] = &[
    "start_vpn",
    "stop_vpn",
    "get_vpn_state",
    "is_root_daemon_available",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .ios_path("ios")
        .build();
}
