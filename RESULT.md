# Stage 1 implementation results

## Scope

The Rust workspace now has seven crates under `crates/`: `weave-proto`, `weave-crypto`, `weave-transport`, `weave-tun`, `weave-relay`, `mesh-daemon`, and `mesh-cli`. The old desktop UI remains under `apps/mesh-gui` outside the workspace.

The protocol crate implements the 12-byte common header, stream length prefix, size limits, packet decoding, and malformed-input rejection. The crypto crate implements Ed25519 peer identities, signed bindings to X25519 static keys, Noise IK/XX, and authenticated encryption. The transport crate configures TLS 1.3 with AWS-LC and only `X25519MLKEM768`. A reusable `PeerSession` authenticates Noise identities and carries encrypted messages over the daemon's QUIC or TLS/TCP listener. The daemon and CLI persist local pairing and mode state and report the most recent authenticated peer session.

## Checks

On macOS, the final workspace run passed on 2026-12-29:

- `cargo fmt --all -- --check`
- `cargo check --workspace --locked --offline`
- `cargo test --workspace --locked --offline` — 25 tests passed, including daemon restart, Noise-encrypted relay forwarding, and QUIC recovery selection.
- `cargo clippy --workspace --locked --offline -- -D warnings`
- `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked --offline`
- `cargo test --locked -p weave-relay quic_relay_authenticates -- --nocapture` — passed inside an OrbStack Linux container.
- The ignored Linux TUN smoke test passed inside an ephemeral OrbStack container with all capabilities dropped, then only `NET_ADMIN` and `MKNOD` added.

The TLS tests assert that the configured provider contains only `X25519MLKEM768` and reject a classical `X25519`-only TLS peer in both client/server orientations.

## Isolated proof runner

Two separate OrbStack containers on a private bridge network (`172.31.242.2` and `172.31.242.3`) ran the `mesh-proto` acceptance binary. Each had its own Ed25519 seed and TLS certificate. The peers pinned each other's TLS certificate and expected Ed25519 PeerId, completed mutual TLS 1.3 and Noise XX identity-binding checks, exchanged and acknowledged text, then transferred a 262,144-byte file. The receiver verified the BLAKE3 digest and a host-side byte comparison passed.

Both proof endpoints read the negotiated key-exchange group from their established rustls session and logged `auth=mutual-tls kex=X25519MLKEM768 e2ee=noise_xx`. The TLS provider has only that group enabled. The file BLAKE3 was `11775a6d76250b3d47d313d5f2d634528b0e5001c48de716f50f54577a68dcb9`. The received file's SHA-256 was `a17100ccfb5bac883e6bac368e40a993a7e8b9b944cff6a4d3673a4717072efd`.

The first harness attempts exposed a wrong command-line count and a test certificate marked as a CA; both were corrected before the successful rerun. This is a live transport/crypto acceptance proof, separate from unit tests.

## Daemon peer-session proof

Two distinct OrbStack containers (`weave-daemon-proof-a` at `172.31.243.2` and `weave-daemon-proof-b` at `172.31.243.3`) on a private bridge network ran the Linux daemon and CLI. They used separate private Ed25519 seeds, pinned each other's temporary TLS certificate, and had each other in their persisted pairing allowlists. This exercised the shared `PeerSession` path in the daemon, not the standalone proof runner.

With QUIC enabled on both containers, text send returned `authenticated peer=… transport=quic kex=X25519MLKEM768 evidence=provider-restricted route=direct ack=received`; both daemon status responses reported the same authenticated peer and transport. With QUIC disabled on B, the next send recovered over TCP/443 and returned `transport=tls-tcp kex=X25519MLKEM768 evidence=observed route=direct ack=received`; B's status reported the TCP session. A send to `8.8.8.8:443` was refused as a public address before any connection attempt. Logs contain peer/session metadata and message byte counts, not message plaintext.

The QUIC KEX label describes the configured hybrid-only provider; Quinn does not expose the negotiated group through the current API. The TCP fallback label is read from the established rustls connection. This was a direct, private-container proof; no public traffic or relay was used.

## QUIC relay proof

The end-to-end relay test ran inside an OrbStack Linux container using loopback only. Two independent QUIC client endpoints authenticated with the operator-supplied test token and bound the same ephemeral slot through the relay. One endpoint sent a `RelayForward` frame containing Noise-encrypted payload; the other received that unchanged frame and successfully decrypted the payload. The relay process handled only the outer frame type and slot and did not read the encrypted content. No host route or public network traffic was involved.

## Remaining gaps

- The daemon peer path currently sends encrypted text only; it does not connect the TUN packet loop to a live session. Each send rechecks QUIC and falls back to TLS/TCP; unit tests cover selecting QUIC again after UDP recovers. A live OrbStack run exercised QUIC, TCP fallback, then QUIC again after the peer listener returned.
- The standalone relay uses an operator-supplied token, two-peer RAM-only slots, and bounded queues. It is not integrated into daemon routing and has no managed credential issuer, revocation, or production lifecycle controls.
- TUN packet routing has unit coverage, and the ignored Linux interface smoke test passed in an ephemeral OrbStack container. All capabilities were dropped, then only `NET_ADMIN` and `MKNOD` were added to create `/dev/net/tun` and configure the interface. It created `wvtun0` with `10.203.0.1/24` and the TCP-fallback MTU. No routes were installed and no packet was forwarded to the host or public network. This verifies interface creation only, not end-to-end tunnel traffic.
- No background QUIC upgrade, production relay enrollment, GUI integration, or deployment has been demonstrated.
- The proof uses temporary self-signed certificates and a private container network; certificate issuance, device enrollment, and operation across public networks remain out of scope.

The initial iroh-based hybrid handshake note was superseded by this custom rustls/Noise implementation. No Mesh changes were pushed or deployed.
