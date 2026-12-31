# Freeborn Mesh

Early development. This repository is not usable as a product and has no production service.

The Rust workspace separates reusable `weave-*` protocol crates from `mesh-*` product crates. Current code includes binary frame parsing, Noise IK/XX handshakes, hybrid-only TLS 1.3 over QUIC and TCP, authenticated daemon sessions, a TUN packet path, an in-memory relay, and local Unix-socket IPC. Automatic addressing and local certificate generation are available. Production certificate distribution and deployment remain manual.

## Workspace

- `weave-crypto`: Noise handshakes, Ed25519/X25519 identities, key cleanup.
- `weave-proto`: 12-byte header, postcard control messages, bounded parsing.
- `weave-transport`: QUIC primary and TLS 1.3 TCP fallback.
- `weave-tun`: Linux TUN device and encrypted packet routing.
- `weave-relay`: RAM-only ephemeral-slot forwarding.
- `mesh-daemon`: local Unix-socket service.
- `mesh-cli`: `freeborn-mesh` client for the daemon.

## Local authenticated peer proof

For local tests with OpenSSL 3 or newer, run `python3 provision_local.py /absolute/private/path/node-a peer-a.test` with an existing trusted parent directory outside the checkout. The helper creates a new directory containing a 32-byte `seed`, `key.pem` and a self-signed 30-day `cert.pem`. It refuses existing destinations. Use separate directories for each node. Only distribute the certificate, and verify the PeerId independently. Run `python3 provision_local.py --refresh /absolute/private/path/node-a` to renew a helper-generated .test leaf for 30 days. This preserves the private key, subject and identity seed. A changed local TLS certificate inode or modification time triggers daemon reload. This does not rotate compromised keys, update remote trust files or reload the separate relay process.

To enable a daemon listener, provide a private 32-byte identity seed and TLS certificate/key, then set `FREEBORN_MESH_LISTEN` to a loopback, private, or link-local address. The daemon refuses public listener and peer addresses. QUIC listens on UDP and TLS/TCP on port 443; set `FREEBORN_MESH_QUIC=off` to disable QUIC and exercise TCP recovery. Keep the seed and key readable only by the daemon account.

Pair a peer's Ed25519 PeerId locally, then send a text message over an explicitly pinned TLS certificate:

```sh
freeborn-mesh pair <peer-id-hex>
freeborn-mesh send <peer-id-hex> "hello" --address <private-address:443> --server-name <tls-name> --peer-certificate <peer-certificate.pem>
freeborn-mesh status
```

Noise XX authenticates both Ed25519 identities and encrypts the text. TLS certificate pinning authenticates the transport endpoint. QUIC and TLS/TCP status require an observed X25519MLKEM768 group. Quinn 0.11.12 exposes it via the internal `__rustls-post-quantum-test` feature. Recheck the accessor and relay handshake tests before upgrading.

## Self-hosted QUIC relay

Run `weave-relay` with `WEAVE_RELAY_CERT` and `WEAVE_RELAY_KEY`; set `WEAVE_RELAY_LISTEN` to a loopback, private, or link-local address. Self-hosted operation needs no token or Freeborn account. An operator can optionally require `WEAVE_RELAY_TOKEN` with at least 32 bytes. The relay holds two peers per ephemeral slot in RAM and forwards opaque frames. It waits for both peers before acknowledging a slot, so the first Noise handshake frame is not lost.

For daemon relay mode, configure `FREEBORN_MESH_RELAY_ADDRESS`, `FREEBORN_MESH_RELAY_SERVER_NAME`, and `FREEBORN_MESH_RELAY_CERT` on each peer; `FREEBORN_MESH_RELAY_TOKEN` is optional and is operator supplied. Pair the remote Ed25519 PeerId on both daemons, then run `freeborn-mesh relay on`. Relay mode refuses direct address and certificate fields and does not fall back to direct connections. To attach a Linux TUN interface, set `FREEBORN_MESH_TUN_ADDRESS` and `FREEBORN_MESH_TUN_PEER_ROUTES`, using comma-separated `peer-id=IPv4` entries inside the TUN subnet. Each daemon lists the other peer's TUN address; packets are sent only to the authenticated session mapped to their destination. The daemon checks that outgoing packets use its local TUN source and incoming packets use the paired peer source and local destination.

For automatic IPv4 routes set `FREEBORN_MESH_TUN_ADDRESS=auto4` and omit manual routes. The daemon maps the first two BLAKE3 digest bytes of each PeerId as a big-endian integer modulo 65534 plus one into `10.240.0.0/16`. Check for overlap before enabling it. Use explicit routes or automatic IPv6 if identities collide. Restart after interactive pairing.

For automatic IPv6 routes set `FREEBORN_MESH_TUN_ADDRESS=auto6` on each peer and omit `FREEBORN_MESH_TUN_PEER_ROUTES`. Restart after interactive pairing. Check `freeborn-mesh status` for the local address. Each daemon uses the first 64 bits of the BLAKE3 hash of each raw PeerId in `fd46:7265:6562:1::/64`. Avoid subnet overlap. Addresses are stable across networks and collisions stop startup. Choose one address family per interface.

## Operator provisioning

Set `FREEBORN_MESH_POLICY` to an absolute file path in a private directory (0700, file 0600). Use a trusted configuration channel to install the following JSON with the placeholder replaced by a verified remote Ed25519 PeerId. Configure both peers.

```json
{"version":1,"paired_peers":["<64 lowercase hex digits>"],"relay_enabled":true}
```

The file replaces local pairing and mode preferences while configured. Missing, malformed or empty peer lists prevent startup. Local pair and relay commands cannot edit policy. Atomically replace the private file to change membership. The daemon polls every 500 ms. Valid membership changes within relay mode preserve retained sessions and update automatic routes. Direct mode changes, mode transitions, invalid policies and local certificate changes rebuild the networking runtime. IPC can briefly disconnect. Missing, malformed or empty replacement policy suspends networking until valid policy returns. A configuration that parses but cannot start networking can exit the daemon. Stop the daemon for immediate shutdown. Removing the environment variable restores local preferences. The operator controls the host and distribution channel.

### Local operator enrollment

The optional operator helper uses Python 3 and PyNaCl. Use a trusted private directory and independently verify each public ID before adding it. The helper edits an existing version 1 policy and preserves its relay setting. Each write replaces one file atomically. Other writers must coordinate separately.

```sh
python3 operator_policy.py /private/new-node/seed --peer-id
python3 operator_policy.py /private/mesh/policy --add "$NEW_ID"
python3 operator_policy.py /private/mesh/policy --remove "$OLD_ID" --add "$NEW_ID"
python3 operator_policy.py /private/mesh/policy --remove "$OLD_ID"
```

These are separate operations. Removing the final peer suspends networking. For suspected compromise isolate the affected device and revoke its ID everywhere immediately. Provision an independent seed and TLS key on a trusted host using a fresh directory. Verify the new ID independently and replace direct TLS trust files and manual routes separately. Use the combined operation when the verified replacement is ready. Never use certificate renewal to recover from a compromised key. There is no fleet-wide transaction or hosted enrollment authority.

## Packet delivery

Packets to an unmapped address or without an active authenticated route are dropped. All encrypted peer application packets use the reliable QUIC stream to preserve Noise message ordering; unordered end-to-end packet delivery and centralized enrollment remain unimplemented.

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
