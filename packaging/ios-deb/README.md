# Freeborn Mesh iOS `.deb` & TrollStore Packaging Templates

Parameterized templates for all three jailbreak Debian layouts:

| Layout | `{{ARCH}}` | `{{PREFIX}}` | Notes |
| --- | --- | --- | --- |
| Rootful | `iphoneos-arm` | `""` (empty) | Legacy iOS <= 14/15 rootful |
| Rootless | `iphoneos-arm64` | `"/var/jb"` | Dopamine / palera1n rootless |
| RootHide | `iphoneos-arm64e` | `"/var/jb"` | RootHide arm64e (substitute `jbroot` at install if required) |

## Files

- `DEBIAN/control` — Debian package metadata (`{{VERSION}}`, `{{ARCH}}`, `{{PREFIX}}`)
- `DEBIAN/postinst` — Sets `0755`/`0600` permissions and loads `dev.freeborn.meshd` via `launchctl`
- `DEBIAN/prerm` — Unloads `dev.freeborn.meshd` cleanly
- `LaunchDaemons/dev.freeborn.meshd.plist` — `launchd` daemon configuration
- `entitlements-trollstore.plist` — Entitlements for TrollStore `.tipa` builds

## TrollStore `.tipa` Packaging Note

A `.tipa` is a standard ZIP archive containing `Payload/FreebornMesh.app` signed with `ldid` using `entitlements-trollstore.plist`:

```sh
ldid -Sentitlements-trollstore.plist Payload/FreebornMesh.app/FreebornMesh
zip -r FreebornMesh.tipa Payload/
```

Ordinary (non-jailbroken) iOS users should install the AppStore `NetworkExtension` build instead; zero jailbreak hooks or entitlements exist in the `AppStore` configuration.
