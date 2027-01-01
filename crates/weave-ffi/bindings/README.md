# `weave-ffi` Mobile Bindings (Swift & Kotlin via UniFFI)

This directory holds the UniFFI interface contract and binding generator script for
Android (Kotlin + JNI `.so`) and iOS (Swift + `.modulemap` / XCFramework).

## Offline Note

In environments without crates.io access, `crates/weave-ffi` compiles cleanly with pure
Rust UniFFI-compatible types (`Arc<WeaveEngine>`, `Send + Sync`, typed `WeaveFfiError`,
callback trait `WeaveEventListener`). When building mobile bindings online, enable
`uniffi = "0.29"` and run `./generate-bindings.sh`.

## Output Locations

- **Swift / iOS (`apps/ios/`)**:
  - Generated `weave_ffi.swift`, `weave_ffiFFI.h`, `weave_ffiFFI.modulemap`, and
    `WeaveFfi.xcframework` drop into `apps/ios/Generated/` (consumed by both the SwiftUI
    app and the `NEPacketTunnelProvider` extension target).
- **Kotlin / Android (`apps/android/`)**:
  - Generated Kotlin sources drop into
    `apps/android/app/src/main/java/dev/freeborn/mesh/ffi/`.
  - Compiled JNI libraries drop into:
    - `apps/android/app/src/main/jniLibs/arm64-v8a/libweave_ffi.so` (`aarch64-linux-android`)
    - `apps/android/app/src/main/jniLibs/x86_64/libweave_ffi.so` (`x86_64-linux-android`)

## Commands

```sh
# Generate both Swift and Kotlin bindings (requires uniffi-bindgen + target toolchains)
./crates/weave-ffi/bindings/generate-bindings.sh all

# Android only
./crates/weave-ffi/bindings/generate-bindings.sh android

# iOS only
./crates/weave-ffi/bindings/generate-bindings.sh ios
```
