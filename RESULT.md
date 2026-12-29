# Stage 1 implementation results

## Scope

The Rust workspace now has seven crates under `crates/`: `weave-proto`, `weave-crypto`, `weave-transport`, `weave-tun`, `weave-relay`, `mesh-daemon`, and `mesh-cli`. The old desktop UI remains under `apps/mesh-gui` outside the workspace.

The protocol crate implements the 12-byte common header, stream length prefix, size limits, packet decoding, and malformed-input rejection. The crypto crate implements Ed25519 peer identities, signed bindings to X25519 static keys, Noise IK/XX, and authenticated encryption. The transport crate configures TLS 1.3 with AWS-LC and only `X25519MLKEM768`. The TUN crate has packet routing and MTU selection. The daemon and CLI persist local pairing and mode state.

## Checks

On macOS, these passed on 2026-12-29:

- `cargo fmt --all -- --check`
- `cargo check --workspace --locked`
- `cargo test --workspace --locked` — 20 tests passed, including the CLI/daemon restart integration test.
- `cargo test -p weave-crypto -p weave-proto -p weave-transport -p weave-tun -p weave-relay --locked` — 13 tests passed.
- `cargo test -p mesh-daemon --locked` — 6 tests passed.
- `cargo clippy -p weave-crypto -p weave-proto -p weave-transport -p weave-tun -p weave-relay -p mesh-cli --locked -- -D warnings`
- `cargo clippy --workspace --locked -- -D warnings`
- `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked`

`cargo check --workspace --locked` also passed inside OrbStack's Linux `rust:1.91-bookworm` container.

The final workspace test and Clippy runs included uncommitted daemon/CLI persistence and restart-test edits in the shared worktree. Those files remain unstaged for their reviewer; the recorded full-workspace pass therefore reflects the current worktree and is not yet contained in the commits listed by Git.

The first workspace test attempt caught a mismatch between the restart test's boolean relay arguments and the CLI's `on`/`off` values. The test was corrected, and the full workspace suite passed on rerun.

The TLS tests assert that the configured provider contains only `X25519MLKEM768` and reject a classical `X25519`-only TLS peer in both client/server orientations.

## Isolated two-peer proof

Two separate OrbStack containers on a private bridge network (`172.31.242.2` and `172.31.242.3`) ran the `mesh-proto` acceptance binary. Each had its own Ed25519 seed and TLS certificate. The peers pinned each other's TLS certificate and expected Ed25519 PeerId, completed mutual TLS 1.3 and Noise XX identity-binding checks, exchanged and acknowledged text, then transferred a 262,144-byte file. The receiver verified the BLAKE3 digest and a host-side byte comparison passed.

Both proof endpoints read the negotiated key-exchange group from their established rustls session and logged `auth=mutual-tls kex=X25519MLKEM768 e2ee=noise_xx`. The TLS provider has only that group enabled. The file BLAKE3 was `11775a6d76250b3d47d313d5f2d634528b0e5001c48de716f50f54577a68dcb9`. The received file's SHA-256 was `a17100ccfb5bac883e6bac368e40a993a7e8b9b944cff6a4d3673a4717072efd`.

The first harness attempts exposed a wrong command-line count and a test certificate marked as a CA; both were corrected before the successful rerun. This is a live transport/crypto acceptance proof, separate from the unit tests. It is not yet wired into normal daemon sessions.

## Remaining gaps

- The daemon currently persists local pairing and preferences; it does not yet establish peer sessions through the proof path.
- The relay binary is a raw UDP forwarding prototype, not the specified QUIC relay with production authorization and lifecycle controls.
- TUN packet routing has unit coverage but has not been exercised with privileged routes or a real OS interface.
- No background QUIC upgrade, production relay enrollment, GUI integration, or deployment has been demonstrated.
- The proof uses temporary self-signed certificates and a private container network; certificate issuance, device enrollment, and operation across public networks remain out of scope.

The initial iroh-based hybrid handshake note was superseded by this custom rustls/Noise implementation. No Mesh changes were pushed or deployed.
