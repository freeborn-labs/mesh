# Freeborn Mesh Architecture (Stage 1)

Freeborn Mesh is an experimental Stage 1 local proof of concept for an end-to-end encrypted, hybrid post-quantum mesh network. It is **not audited** and has **no supported production releases**.

## Workspace Layout & Dependency Invariant

`freeborn-labs/mesh` uses a unified Cargo workspace (`resolver = "3"`, Rust `1.91`, edition `2024`, license `AGPL-3.0-or-later`):

- **One-way dependency rule:** `weave-*` protocol crates **never** depend on `mesh-*` product crates so the Weave layer stays cleanly extractable for other Freeborn apps.
- **No crates.io publishing in v0.1:** crates are developed and consumed via workspace path dependencies.
- **Excluded legacy prototype:** `apps/mesh-gui` (`eframe`/`egui` + legacy `iroh = 1.7.0`) is excluded from the workspace and CI.

```mermaid
flowchart LR
  subgraph Apps["Apps & Frontends"]
    CLI["mesh-cli (freeborn-mesh)"]
    Desktop["apps/desktop (Electron + Svelte 5)"]
    Mobile["Android / iOS (planned)"]
  end

  subgraph Product["Product Crates (mesh-*)"]
    IPC["mesh-ipc (schema & Unix client)"]
    Daemon["mesh-daemon (freeborn-meshd)"]
  end

  subgraph Weave["Protocol Crates (weave-*)"]
    Proto["weave-proto"]
    Crypto["weave-crypto"]
    Transport["weave-transport (+ pem, SocketProtector)"]
    Tun["weave-tun"]
    Relay["weave-relay"]
  end

  CLI --> IPC
  Desktop -->|"Unix socket JSON IPC"| Daemon
  CLI -->|"Unix socket JSON IPC"| Daemon
  Daemon --> IPC
  Daemon --> Proto
  Daemon --> Crypto
  Daemon --> Transport
  Daemon --> Tun
  Relay --> Proto
  Relay --> Transport
  Transport --> Proto
  Transport --> Crypto
  Tun --> Proto
  Tun --> Crypto
  Mobile -.->|"planned FFI / VPN fd"| Transport
```

## Crate Map

| Crate | Layer | Binary | Responsibility |
| --- | --- | --- | --- |
| `crates/weave-proto` | Protocol | — | `#![forbid(unsafe_code)]`, zero OS/network I/O. 12-byte frame header (`VERSION = 1`), `PeerId` (`Display`/`FromStr` lowercase 64-hex), bounded data/control frames (`2048`/`4096`), `postcard` control packets. |
| `crates/weave-crypto` | Protocol | — | `#![forbid(unsafe_code)]`. Ed25519 identity (`ZeroizeOnDrop`), BLAKE3-derived X25519 static keys, `Noise_IK` / `Noise_XX` handshakes and ordered session state via `snow`. |
| `crates/weave-transport` | Protocol | `mesh-proto` (POC) | Hybrid TLS 1.3 (`X25519MLKEM768` only via `aws_lc_rs`), QUIC + TCP:443 happy-eyeballs (350 ms probe), `RelayedLink`, `weave-transport::pem` (cert/key/trust/private-IP helpers), and the `SocketProtector` trait seam for future Android `VpnService.protect()` integration. |
| `crates/weave-tun` | Protocol | — | `tun-rs` device creation, MTU policy (`1280` TCP fallback, `1400` QUIC), `PacketRouter` wrapping Noise session state. |
| `crates/weave-relay` | Protocol | `weave-relay` | `#![forbid(unsafe_code)]`. RAM-only ephemeral slot relay (`MAX_RELAY_SLOTS = 1024`), opaque ciphertext forwarding, optional ≥32-byte constant-time token check, zero persistent peer-to-IP mapping. |
| `crates/mesh-ipc` | Product | — | Shared IPC contract (`SOCKET_ENV`, `DEFAULT_SOCKET_PATH`, `MAX_REQUEST_BYTES = 65536`, `IPC_PROTOCOL_VERSION = 1`), `Request`/`SendPayload`/`Response`/`StatusReport`, `resolve_socket_path`, and async `MeshClient` (Unix socket now; Windows named pipe planned). |
| `crates/mesh-daemon` | Product | `freeborn-meshd` | Owns identity, `0600` atomic state, operator policy hot-reload, TLS cert hot-reload, direct/relay runtime, Linux TUN dispatch, and local Unix-socket IPC (`status`, `status_json`, `pair`, `relay`, `send`). |
| `crates/mesh-cli` | Product | `freeborn-mesh` | Standalone `clap` CLI communicating with `freeborn-meshd` over `mesh-ipc`, completely independent of Electron. |

## Desktop Architecture (`apps/desktop`)

- **Stack:** Electron + Svelte 5 + TypeScript + Vite reusing `@freeborn-labs/field` design tokens.
- **Process boundary & security:**
  - Sandboxed renderer (`contextIsolation: true`, `nodeIntegration: false`, `sandbox: true`, strict CSP).
  - Narrow typed `contextBridge` preload API (`window.mesh`).
  - Electron main process validates inputs and speaks newline-delimited JSON over `freeborn-meshd`'s `0600` Unix socket (5 s timeout). No shell-outs, no unrestricted filesystem access, and no cryptographic keys or TUN privileges inside Electron.
- **Daemon parity:** Both the desktop UI and `freeborn-mesh` CLI control the same `freeborn-meshd` process over the shared IPC contract.

## Standalone CLI (`mesh-cli`)

- Single native binary (`freeborn-mesh`) talking directly to `freeborn-meshd` over the Unix socket defined by `FREEBORN_MESH_SOCKET` (default `/tmp/freeborn-meshd.sock`).
- Supports `status`, `pair`, `relay`, and `send` without requiring Node, Electron, or a GUI environment.

## Mobile Boundaries (Planned — Not Yet Built)

No mobile targets are built or validated on the current host (macOS x86_64):
- **Android SDK/NDK gap:** `ANDROID_HOME` / `ANDROID_NDK_HOME` point to missing paths; `adb` and `cargo-ndk` are not installed.
- **iOS Xcode gap:** Full `Xcode.app` is not installed (`xcodebuild` is unavailable).

| Platform | Ordinary (Stock OS) | Rooted / Jailbroken (Stubs Only) |
| --- | --- | --- |
| **Android** | Must use `android.net.VpnService` for TUN fd and call `VpnService.protect(fd)` via the `weave-transport::SocketProtector` seam to avoid routing loops. Build core via `cargo-ndk` + JNI. | Opt-in Magisk/KernelSU/APatch module placeholder (`packaging/android-root-zip/module.prop`); never the default distribution path. |
| **iOS** | Must run inside `NetworkExtension` (`NEPacketTunnelProvider`) with strict memory limits (~15–50 MB). Package core as `staticlib` → `XCFramework` with minimal C-ABI/UniFFI bindings. | Debian control stub (`packaging/ios-deb/control`); research/dev only, not a standard distribution path. |

## Implementation Status

| Capability | Status | Notes |
| --- | --- | --- |
| `weave-proto` framing & `weave-crypto` Noise E2EE | Experimental | Unit-tested local Stage 1 POC; Ed25519 is not post-quantum. |
| Direct QUIC + TLS 1.3/TCP:443 selection | Experimental | Tested in container/local env; **not** validated against real DPI or blocked networks. |
| Operator-configured `weave-relay` | Experimental | RAM-only opaque forwarding; fail-closed (never falls back to direct). |
| Linux `/dev/net/tun` routing | Experimental | Isolated container validation only; unvalidated on real Raspberry Pi/mobile hardware. |
| `mesh-daemon` + `mesh-cli` + `mesh-ipc` | Experimental | Unix socket IPC; Windows named-pipe backend not yet implemented. |
| `apps/desktop` (Electron + Svelte 5) | Experimental | Connects to `freeborn-meshd` over Unix socket IPC. |
| `packaging/release.toml` + `scripts/package.py` | Experimental | Deterministic `tar.gz` + `SHA256SUMS` tooling (Python 3.11+ `tomllib`). |
| Windows named-pipe IPC & TUN | Planned | Declared in `packaging/release.toml`. |
| Android `VpnService` & root module | Planned | Tooling missing locally; stubs only. |
| iOS `NEPacketTunnelProvider` & `.deb` | Planned | Xcode missing locally; stubs only. |
| `.weave` hidden services, OAR TEEs, Warden | Planned / Research | Stage 2/3 concepts; **not** implemented. |
| Clearnet exit nodes | Unsupported | Explicitly disallowed by policy. |
| Phone-home / client paywalls for self-hosting | Unsupported | Direct P2P and self-hosted relays require zero Freeborn account/server contact. |

## Hard Constraints

- **Hybrid-only TLS 1.3:** `X25519MLKEM768` only; TLS 1.2 disabled; classical-only downgrade is rejected before app data.
- **No custom crypto:** Vetted crates only (`snow`, `ed25519-dalek`, `x25519-dalek`, `zeroize`, `rustls` + `aws_lc_rs`).
- **Quinn pin:** `quinn = "=0.11.12"` currently relies on the internal `__rustls-post-quantum-test` feature for observed `X25519MLKEM768`; re-verify on every upgrade.
- **No TCP-over-TCP QUIC tunneling:** Direct fallback uses TLS 1.3 over TCP:443 with length-prefixed framing.
- **No clearnet exit:** Only E2EE traffic between paired peers / Weave services.
- **No phone-home:** Direct P2P and self-hosted relays operate with zero Freeborn server contact.
- **Relay fail-closed:** Relay mode pins operator cert (and optional ≥32-byte token), rejects direct endpoint fields, and never silently falls back to direct.
- **Licensing:** `AGPL-3.0-or-later` with the Apple App Store conveying exception in [LICENSE-EXCEPTIONS.md](LICENSE-EXCEPTIONS.md).
