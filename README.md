# Freeborn Mesh

Early development. This repository is not usable as a product and has no production service.

The Rust workspace separates reusable `weave-*` protocol crates from `mesh-*` product crates. Current code includes binary frame parsing, Noise IK/XX handshakes, hybrid-only TLS 1.3 over QUIC and TCP, authenticated daemon sessions, a TUN packet path, an in-memory relay, and local Unix-socket IPC. Address selection, certificate provisioning, and deployment remain manual.

## Workspace

- `weave-crypto`: Noise handshakes, Ed25519/X25519 identities, key cleanup.
- `weave-proto`: 12-byte header, postcard control messages, bounded parsing.
- `weave-transport`: QUIC primary and TLS 1.3 TCP fallback.
- `weave-tun`: Linux TUN device and encrypted packet routing.
- `weave-relay`: RAM-only ephemeral-slot forwarding.
- `mesh-daemon`: local Unix-socket service.
- `mesh-cli`: `freeborn-mesh` client for the daemon.

## Local authenticated peer proof

To enable a daemon listener, provide a private 32-byte identity seed and TLS certificate/key, then set `FREEBORN_MESH_LISTEN` to a loopback, private, or link-local address. The daemon refuses public listener and peer addresses. QUIC listens on UDP and TLS/TCP on port 443; set `FREEBORN_MESH_QUIC=off` to disable QUIC and exercise TCP recovery. Keep the seed and key readable only by the daemon account.

Pair a peer's Ed25519 PeerId locally, then send a text message over an explicitly pinned TLS certificate:

```sh
freeborn-mesh pair <peer-id-hex>
freeborn-mesh send <peer-id-hex> "hello" --address <private-address:443> --server-name <tls-name> --peer-certificate <peer-certificate.pem>
freeborn-mesh status
```

Noise XX authenticates both Ed25519 identities and encrypts the text. TLS certificate pinning authenticates the transport endpoint. QUIC and TLS/TCP status require an observed X25519MLKEM768 group. Quinn 0.11.12 exposes it via the internal `__rustls-post-quantum-test` feature. Recheck the accessor and relay handshake tests before upgrading. Earlier OrbStack results below reflect the previous build.

## Self-hosted QUIC relay

Run `weave-relay` with `WEAVE_RELAY_CERT` and `WEAVE_RELAY_KEY`; set `WEAVE_RELAY_LISTEN` to a loopback, private, or link-local address. Self-hosted operation needs no token or Freeborn account. An operator can optionally require `WEAVE_RELAY_TOKEN` with at least 32 bytes. The relay holds two peers per ephemeral slot in RAM and forwards opaque frames. It waits for both peers before acknowledging a slot, so the first Noise handshake frame is not lost.

For daemon relay mode, configure `FREEBORN_MESH_RELAY_ADDRESS`, `FREEBORN_MESH_RELAY_SERVER_NAME`, and `FREEBORN_MESH_RELAY_CERT` on each peer; `FREEBORN_MESH_RELAY_TOKEN` is optional and is operator supplied. Pair the remote Ed25519 PeerId on both daemons, then run `freeborn-mesh relay on`. Relay mode refuses direct address and certificate fields and does not fall back to direct connections. To attach a Linux TUN interface, set `FREEBORN_MESH_TUN_ADDRESS` and `FREEBORN_MESH_TUN_PEER_ROUTES`, using comma-separated `peer-id=IPv4` entries inside the TUN subnet. Each daemon lists the other peer's TUN address; packets are sent only to the authenticated session mapped to their destination. The daemon checks that outgoing packets use its local TUN source and incoming packets use the paired peer source and local destination.

TUN route entries are explicit and IPv4-only. Packets to an unmapped address or without an active authenticated route are dropped. All encrypted peer application packets use the reliable QUIC stream to preserve Noise message ordering; datagram packet forwarding, managed enrollment, and production lifecycle controls remain unimplemented.

## Build and checks

Requires Rust 1.91 or newer.

```sh
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

See [RESULT.md](RESULT.md) for observed checks and remaining integration gaps. The standalone desktop prototype is under `apps/mesh-gui` and is not part of the seven-crate workspace.

## Contributing and security

Read [CONTRIBUTING.md](CONTRIBUTING.md) before contributing. Report security issues as described in [SECURITY.md](SECURITY.md).

The workspace is licensed under AGPL-3.0-or-later, with the additional permission in [LICENSE-EXCEPTIONS.md](LICENSE-EXCEPTIONS.md). The Freeborn name and logo are not licensed under the AGPL.
