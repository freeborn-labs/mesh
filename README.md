# Freeborn Mesh

Early development. This repository is not usable as a product and has no production service.

The Rust workspace separates the reusable `weave-*` protocol crates from the `mesh-*` product crates. Current code includes binary frame parsing, Noise IK/XX handshakes, QUIC datagram and TLS/TCP frame transports, a TUN packet loop, an in-memory relay, and local Unix-socket IPC. End-to-end pairing and deployment remain incomplete.

## Workspace

- `weave-crypto`: Noise handshakes, Ed25519/X25519 identities, key cleanup.
- `weave-proto`: 12-byte header, postcard control messages, bounded parsing.
- `weave-transport`: QUIC primary and TLS 1.3 TCP fallback.
- `weave-tun`: Linux TUN device and encrypted packet routing.
- `weave-relay`: RAM-only ephemeral-slot forwarding.
- `mesh-daemon`: local Unix-socket service.
- `mesh-cli`: `freeborn-mesh` client for the daemon.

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
