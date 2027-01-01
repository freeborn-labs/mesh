# `tauri-plugin-weave-vpn`

Tauri v2 mobile VPN plugin for **Freeborn Mesh** (`dev.freeborn.mesh`).

- **Android (`android/`)**: `VpnService` (`WeaveVpnService.kt`) establishes a TUN interface (default MTU `1280`) and passes `tunFd` plus a `VpnService.protect(fd)` callback into `weave-ffi`'s `SocketProtector`.
- **iOS (`ios/`)**: `NETunnelProviderManager` (`WeaveVpnPlugin.swift`) manages the `dev.freeborn.mesh.PacketTunnel` extension using App Group `group.dev.freeborn.mesh`. `PacketTunnelProvider.swift` enforces `MobileResourceProfile::ios_extension()` under the 50 MiB RAM ceiling.
- **Desktop**: No-op stub returning disconnected state (`start_vpn` returns `UnsupportedPlatform` because desktop builds use the `freeborn-meshd` sidecar daemon).

## Store vs. Root Separation

| Build | Cargo Feature | Android Flavor | iOS Target | Elevated Hooks / Daemon Probe |
| --- | --- | --- | --- | --- |
| **Store (default)** | default (`[]`) | `stock` (`src/main/`) | `Sources/` + `PacketTunnelExtension/` | **None** (`is_root_daemon_available` always returns `false`) |
| **Local Daemon (opt-in)** | `--features root` | `root` (`src/root/`) | N/A (see `packaging/ios-deb/`) | Probes `/data/adb/freeborn-mesh/meshd.sock` |

Keep `stock` / default features enabled for Google Play and App Store submissions. The opt-in `root` flavor pairs with the existing `packaging/android-root-zip/` module without embedding `su` invocations inside `src/main/`.

## `weave-ffi` Binding Drop-In

1. Generate Swift and Kotlin bindings from the existing UDL:
   ```sh
   ./crates/weave-ffi/bindings/generate-bindings.sh
   ```
2. **Android**: Copy the generated `.so` libraries into `android/src/main/jniLibs/<abi>/` and generated Kotlin files into `android/src/main/kotlin/uniffi/weave_ffi/`. Register `WeaveFfiLoader.factory` during app initialization to invoke `WeaveEngine.init(stateDir, storageMode, protector)`.
3. **iOS**: Add the generated `WeaveFfiFFI.xcframework` and `weave_ffi.swift` to the `PacketTunnelExtension` target in Xcode, then replace the hook comment in `bootstrapWeaveEngine(...)` inside `PacketTunnelProvider.swift` with `WeaveEngine.init(...)`. Ensure both the host app and extension share the `group.dev.freeborn.mesh` App Group entitlement.

## Building with Tauri v2

From `apps/mesh-gui/`:

```sh
# Android (store-safe stock build)
pnpm tauri android build

# Android (opt-in root daemon flavor)
pnpm tauri android build -- --features tauri-plugin-weave-vpn/root

# iOS (requires Xcode + Apple signing + NetworkExtension entitlement)
pnpm tauri ios build
```

## Standalone Verification

```sh
cargo check --offline --manifest-path crates/tauri-plugin-weave-vpn/Cargo.toml
cargo clippy --offline --manifest-path crates/tauri-plugin-weave-vpn/Cargo.toml -- -D warnings
plutil -lint crates/tauri-plugin-weave-vpn/ios/PacketTunnelExtension/Info.plist
```
