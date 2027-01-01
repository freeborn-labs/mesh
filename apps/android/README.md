# Freeborn Mesh — Android App Shell

Gradle Kotlin DSL + Jetpack Compose shell with strict separation between the
store-safe `stock` flavor and the opt-in `root` flavor.

## Product Flavors

| Flavor | Tunnel Backend | Privileged Code |
| --- | --- | --- |
| `stock` | Android `VpnService` (`MeshVpnService`) + `SocketProtector` | **None** (zero `su`, root shell, or daemon socket code) |
| `root` | Local Unix socket `/data/adb/freeborn-mesh/meshd.sock` first, falls back to `VpnService` | Isolated in `app/src/root/` |

## Dropping in `weave-ffi` Bindings

Generate Kotlin bindings and JNI `.so` libraries from `crates/weave-ffi/bindings/`:

```sh
./crates/weave-ffi/bindings/generate-bindings.sh
```

Copy outputs into this project:

- **Kotlin bindings:** `crates/weave-ffi/bindings/kotlin/` → `apps/android/app/src/main/kotlin/uniffi/weave_ffi/`
- **JNI native libraries:**
  - `aarch64-linux-android` → `apps/android/app/src/main/jniLibs/arm64-v8a/libweave_ffi.so`
  - `x86_64-linux-android` → `apps/android/app/src/main/jniLibs/x86_64/libweave_ffi.so`

Then wire `WeaveEngineBridge` in `app/src/main/kotlin/dev/freeborn/mesh/MeshBridge.kt` to delegate to `uniffi.weave_ffi.WeaveEngine`.

## Local Build Commands

```sh
cd apps/android

# Store-safe APK (VpnService only)
./gradlew assembleStockDebug

# Opt-in root-aware APK (probes root daemon socket, falls back to VpnService)
./gradlew assembleRootDebug
```

For rooted devices using the Magisk / KernelSU / APatch module, see `packaging/android-root-zip/`.
