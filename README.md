# Freeborn Mesh

Early development. This repository is not usable as a product and has no production service.

The Rust workspace separates the reusable `weave-*` protocol crates from the `mesh-*` product crates. Current code includes binary frame parsing, Noise IK/XX handshakes, hybrid-only TLS 1.3 over QUIC and TCP, authenticated daemon text sessions, a TUN packet loop, an in-memory relay, and local Unix-socket IPC. Address selection, certificate provisioning, and deployment remain manual.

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
freeborn-mesh send <peer-id-hex> <private-address:443> <tls-name> <peer-certificate.pem> "hello"
freeborn-mesh status
```

Noise XX authenticates both Ed25519 identities and encrypts the text. TLS certificate pinning authenticates the transport endpoint. QUIC status reports the hybrid-only provider policy; the current Quinn API does not expose its negotiated group. TLS/TCP status reports the group observed on the established rustls connection. This path sends text only; the TUN device is not yet wired to daemon sessions.

## QUIC relay proof of concept

`weave-relay` is a separate opt-in service. It requires an operator supplied TLS certificate/key and a shared token of at least 32 bytes, accepts only loopback/private/link-local listeners, keeps at most two peers per ephemeral slot in RAM, and forwards opaque `RelayForward` frames over QUIC datagrams. Start it with `WEAVE_RELAY_CERT`, `WEAVE_RELAY_KEY`, and `WEAVE_RELAY_TOKEN`, optionally setting `WEAVE_RELAY_LISTEN` or passing the listen address as the first argument. It has no Freeborn contact or credential dependency; direct remains the daemon data mode, and the CLI relay preference is not yet wired to daemon routing. The token is a local proof-of-concept bearer secret, not a managed enrollment or production relay credential system.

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
