# Freeborn Mesh — iOS App Shell

SwiftUI application + `NEPacketTunnelProvider` extension using App Group
`group.dev.freeborn.mesh` and `MobileResourceProfile.iosExtensionDefault`
(32 MB target ceiling, strictly under Apple's 50 MB NetworkExtension memory limit).

## Build Configurations

| Configuration | Source Overlay | Privileged / Jailbreak Code |
| --- | --- | --- |
| `AppStore` | `FreebornMesh/AppStore/DistributionConfig.swift` | **None** (zero jailbreak paths, hooks, or entitlements) |
| `Direct` | `FreebornMesh/Direct/DistributionConfig.swift` | Isolated sideload/jailbreak socket probe with `NEPacketTunnelProvider` fallback |

## Dropping in `weave-ffi` Bindings

Generate Swift bindings and the XCFramework from `crates/weave-ffi/bindings/`:

```sh
./crates/weave-ffi/bindings/generate-bindings.sh
```

Copy outputs into this project:

- **Swift bindings:** `crates/weave-ffi/bindings/swift/` → `apps/ios/FreebornMesh/Services/Generated/`
- **XCFramework:** `crates/weave-ffi/bindings/WeaveFFI.xcframework` → `apps/ios/Frameworks/WeaveFFI.xcframework`

Then link `WeaveFFI.xcframework` to both `FreebornMesh` and `FreebornMeshTunnel` targets and
forward `WeaveBridge` calls to the generated `WeaveEngine`.

## Local Build Commands

```sh
cd apps/ios

# Generate Xcode project (requires XcodeGen)
xcodegen generate

# AppStore configuration (unsigned simulator build)
xcodebuild -project FreebornMesh.xcodeproj \
  -scheme FreebornMesh \
  -configuration AppStore \
  -sdk iphonesimulator \
  CODE_SIGNING_ALLOWED=NO \
  build
```

For jailbreak `.deb` layouts and TrollStore `.tipa` entitlements, see `packaging/ios-deb/`.
