# Stage 1 implementation results

## Scope

The Rust workspace now has seven crates under `crates/`: `weave-proto`, `weave-crypto`, `weave-transport`, `weave-tun`, `weave-relay`, `mesh-daemon`, and `mesh-cli`. The old desktop UI remains under `apps/mesh-gui` outside the workspace.

The protocol crate implements the 12-byte common header, stream length prefix, size limits, packet decoding, and malformed-input rejection. The crypto crate implements Ed25519 peer identities, signed bindings to X25519 static keys, Noise IK/XX, and authenticated encryption. The transport crate configures TLS 1.3 with AWS-LC and only `X25519MLKEM768`. A reusable `PeerSession` authenticates Noise identities and carries encrypted messages over the daemon's QUIC or TLS/TCP listener. The daemon and CLI persist local pairing and mode state and report the most recent authenticated peer session. Relay mode uses an operator's QUIC relay and refuses direct endpoint fields or silent direct fallback. TUN routes now map IPv4 destinations to explicitly configured paired peers and validate source and destination addresses on both directions.

## Checks

The prior full workspace run passed on 2026-12-29:

- `cargo fmt --all -- --check`
- `cargo check --workspace --locked --offline`
- `cargo test --workspace --locked --offline` — 25 tests passed, including daemon restart, Noise-encrypted relay forwarding, and QUIC recovery selection.
- `cargo clippy --workspace --locked --offline -- -D warnings`
- `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked --offline`
- `cargo test --locked -p weave-relay quic_relay_authenticates -- --nocapture` — passed inside an OrbStack Linux container.
- The ignored Linux TUN smoke test passed inside an ephemeral OrbStack container with all capabilities dropped, then only `NET_ADMIN` and `MKNOD` added.

The latest workspace checks after relay/TUN integration passed:

- `cargo fmt --all -- --check`
- `cargo check --workspace --locked --offline`
- `cargo test --workspace --locked --offline` — 29 tests passed, including relay bind waiting for the second peer, token and no-token relay paths, paired Noise identities, direct-field refusal, and daemon restart.
- `cargo clippy --workspace --locked --offline -- -D warnings`
- `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked --offline`
- Linux binaries built in an OrbStack `rust:1.91-bookworm` builder with the locked dependency set.

After the reconnect cleanup fix, the complete gate passed again: formatting, workspace check, all 32 workspace tests (including the new stale-session cleanup regression), strict Clippy, rustdoc with warnings denied, and `git diff --check`.

The current local working tree passes formatting, all 40 workspace tests, strict Clippy with warnings denied, rustdoc with warnings denied, and `git diff --check`. The additional tests reject empty, malformed, or mixed certificate/private-key trust input; reject replayed and reordered ordered-session ciphertext without consuming the next valid frame; and reject ciphertext from a prior session even when its routing ID is rewritten. These are local tests; the OrbStack proofs below were not rerun for these test-only changes.

The TLS tests assert that the configured provider contains only `X25519MLKEM768` and reject a classical `X25519`-only TLS peer in both client/server orientations.

## Relay disconnect and reconnect lifecycle

Relay session cleanup now removes a peer route only when the map still points to the exact command channel owned by that session. This prevents a delayed disconnect cleanup from deleting a newly reconnected session's route after relay mode is toggled off and back on. A focused regression test simulates old-session cleanup after a replacement route has been installed and confirms the replacement survives; normal cleanup still removes its own route. Relay workers remain cancellation-driven and retry failed connections after a short delay.

The multi-peer TUN route update adds `FREEBORN_MESH_TUN_PEER_ROUTES` as comma-separated `PeerId=IPv4` entries. Routes must use unique private unicast addresses in the configured TUN subnet and may not use the local interface address, subnet address, or broadcast address. Egress packets must use the local TUN source and match a configured destination; inbound packets must use the mapped peer source and target the local TUN address. Unmapped packets and packets without an authenticated active route are dropped. Focused daemon tests cover two destinations, unknown destinations, local source checks, inbound source/destination checks, duplicate addresses, out-of-subnet addresses, and broadcast rejection.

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

## Three-node relay and TUN proof

Three OrbStack containers ran on `weave-stage1-internal`, an `--internal` network at `172.31.251.0/24`: peer A at `172.31.251.2`, peer B at `172.31.251.3`, and relay C at `172.31.251.4`. The peer containers used separate Ed25519 seeds and TLS certificates. A and B were mutually paired by Ed25519 PeerId, pinned the relay certificate, and enabled relay mode without a token. Both daemon status responses reported the authenticated other peer, `transport=quic`, `route=relay`, and `kex=X25519MLKEM768 evidence=provider-restricted`.

An encrypted text request was acknowledged over the live daemon relay sessions. A second send carrying direct address and certificate options was rejected while relay mode was enabled. There was no direct fallback. The relay's slot is derived from the sorted peer IDs and held only in memory; it sees outer framing and forwards opaque peer ciphertext.

The same sessions carried a TCP echo across the paired Linux TUN devices. Peer A connected to peer B's TUN address `10.240.0.2:41000`; the returned 33-byte payload matched exactly. A and B ran with only `CAP_NET_ADMIN` and `CAP_MKNOD` (`CapEff=0x08001000`) to create/configure `/dev/net/tun`; relay C had no capabilities (`CapEff=0`). The internal network and each container's route table had no default route. Only the internal `172.31.251.0/24` and TUN `10.240.0.0/24` routes were present, so the proof did not route through the host or public internet.

The first live relay attempt exposed a race where the first peer could send its initial Noise frame before the second peer joined. The relay now waits for both peer registrations before acknowledging either bind. A dedicated unit test covers that readiness behavior, and the three-node run passed after the fix.

## Multi-peer TUN proof

Four OrbStack containers ran on `weave-multipath-proof`, an internal bridge network at `172.31.252.0/24`: peer A at `.2`, peer B at `.3`, peer C at `.5`, and relay at `.4`. The network had no default route. The peer containers had only `CAP_NET_ADMIN` and `CAP_MKNOD` (`CapEff=0x08001000`); the relay had no added capabilities. Each peer used a distinct Ed25519 seed and TLS identity. The relay used a dedicated test root CA and a separately signed server certificate. An earlier self-signed CA-as-leaf certificate was rejected by rustls with `CaUsedAsEndEntity`; replacing it with the separate root and leaf made the authenticated sessions succeed.

Peer A configured routes for B at `10.240.0.2` and C at `10.240.0.3`; B and C each configured A at `10.240.0.1`. Status reported two active authenticated QUIC relay sessions on A, one on B and one on C, all with `kex=X25519MLKEM768 evidence=provider-restricted`. A TCP client sent an 18-byte test message to B's TUN address and received an exact echo (`ack=matched`), then repeated the exchange through C's TUN address with the same result. The relay forwarded opaque Noise-encrypted peer traffic. This verifies destination-based selection across two active paired peers, address validation and bidirectional TUN delivery without a default route or public traffic.

## Automatic IPv6 and operator revocation proof

At `05b359d`, a locked offline Linux workspace build ran on OrbStack. Two peers and a token-free relay used an internal bridge (172.30.212.0/24). Peers had only NET_ADMIN and access to /dev/net/tun. The relay had all capabilities dropped. A's IPv4 routing table contained only the internal subnet.

Each peer loaded the other's Ed25519 ID from private operator policy. Both reported one authenticated relay session with `kex=X25519MLKEM768 evidence=observed`. A text acknowledgement succeeded. A TCP connection from A to B's automatic IPv6 address on port 41000 returned the exact 10 bytes sent. After restarting A with B replaced by a third identity, A retained its IPv6 address, showed zero sessions and refused a send to B with exit 2 and a local allowlist error. This tests startup replacement only. The temporary containers and network were removed.

## Packet transport decision

Snow's ordered `TransportState` advances implicit counters. A missing QUIC datagram would leave the next ciphertext out of sequence. Snow also offers stateless transport, but requires caller-supplied nonces. The current wire format and relay do not negotiate a separate datagram session or provide replay handling. Before changing delivery, agree on a versioned packet transport with a reviewed library handling independent packet authentication and replay protection, relay forwarding and MTU limits. Keep the ordered stream until loss, duplication and reordering tests pass.

## Local core follow-up

The workspace passed formatting, locked check, 36 tests, strict Clippy and rustdoc. The Linux build passed offline. A relay regression test saturated the queue, verified ordered delivery after capacity returned and rejected stale slot traffic. Pending stream reads now survive other relay events. Failed pairing timeouts release the slot.

Separate internal OrbStack runs with two peers and one relay passed for auto4 and auto6. Both showed observed X25519MLKEM768 on each peer, text acknowledgement, a matching 10-byte TCP echo and local rejection of the removed peer after restart. The auto4 run also rejected direct endpoint fields with exit 2. A further auto4 run used certificates from provision_local.py and checked private permissions and seed length. The harness supplied separate peer identity seeds for that run. No public network or deployment was used.

## Live policy and local certificate refresh

The local readiness run passed formatting, workspace check, 36 tests, strict Clippy and rustdoc. The locked offline Linux build passed. In an internal three-container OrbStack run, a paired auto4 TCP echo succeeded before policy replacement. Removing the active peer produced zero active sessions and an allowlist rejection. Malformed policy suspended IPC operations and removed the wvtun0 route. Restoring the original policy produced another authenticated relay acknowledgement with the same daemon PID. The original recovery delay is measured below.

A separate direct QUIC run on port 443 succeeded before and after renewing a helper-generated certificate with the original trust file. A rustls TCP client using the original trust anchor matched the served leaf bytes to the new file. The daemon PID and private key stayed unchanged. A mismatched key prevented renewal and left the certificate intact. These were temporary live harnesses.

Quinn datagrams protect the hop to the relay. They do not provide peer replay protection across an opaque relay. Snow's stateless API takes an explicit u64 nonce on both reads and writes. Interoperability decisions still include capability negotiation, a distinct peer datagram security context, authenticated sequence encoding, replay window and reset rules on reconnect, and handling packets larger than the smaller hop's datagram budget after relay encapsulation. No custom cryptography was added.

## Selective relay membership

A four-container OrbStack test removed B from A while an established TCP connection from A to C carried matching echoes across the change. A then rejected B, suspended networking for malformed policy and recovered after valid policy returned. A separate five-container test used the local operator helper to replace B with fresh D in one policy write. A retained the TCP connection to C, refused B locally and received an authenticated relay acknowledgement from D with observed X25519MLKEM768. No process restart or public egress was required. Both tests used automatic IPv4 over an internal bridge. The temporary containers were removed. The locked Linux build, 36 Rust tests, formatting, strict Clippy, rustdoc and `python3 -B -m unittest test_operator_policy` passed.

For a future datagram version, prefer evaluating an established end-to-end packet protocol with built-in replay protection inside the relay. Require authenticated capability and version agreement bound to the paired Noise session, disable early data, specify a packet size budget and test duplicate, reordered, lost and previous-session packets. Existing v1 peers must keep ordered delivery. A hop-only Quinn datagram cannot supply end-to-end replay protection.

## Relay recovery measurements

On an internal three-container OrbStack network, the same timing harness measured elapsed host monotonic time to the first authenticated relay text acknowledgement. It polled daemon status with a 100 ms delay between attempts. Times include container command overhead. The policy timer started immediately before restoring a valid file after confirming suspension and TUN removal. The crash timer started after forcibly stopping the peer daemon, immediately before launching it again.

| Scenario | Before (5889e19) | Updated run 1 | Updated run 2 |
| --- | ---: | ---: | ---: |
| Restore policy | 29.427 s | 1.026 s | 0.908 s |
| Restart after abrupt termination | 30.436 s | 5.577 s | 5.385 s |

The second updated run also received an acknowledgement after eight seconds without application traffic. Each run verified an IPv4 TUN echo and direct-field rejection in relay mode. The timing samples are local observations, not a recovery guarantee. Shorter idle detection adds keepalive traffic and can cause reconnects during sustained loss. The relay change does not shorten direct transport timeouts. See TRANSPORT_POLICY.md for the proposed managed distribution, recovery authority and datagram decisions.

## Remaining gaps

- Manual or automatic IPv4 and automatic IPv6 are separate modes. The new auto6 tests cover address mapping, spoofed sources, unknown destinations and collisions.
- Operator policy tests cover replacement on reload and refusal of CLI changes. Policy distribution across devices still requires external coordination.
- Both loopback QUIC relay tests checked the negotiated group at both ends. The earlier container runs used the previous build.
- Peer application data uses the reliable QUIC stream, including TUN packets, to preserve Noise counter order. Datagram packet transport and congestion/performance tuning remain open.
- Managed relay enrollment, credential issuance/revocation, persistence, and production lifecycle controls are not implemented. Self-hosting has no Freeborn account or credential dependency; the optional token is operator supplied.
- QUIC and TLS/TCP status require an observed X25519MLKEM768 group. Quinn 0.11.12 exposes it via the internal `__rustls-post-quantum-test` feature. Recheck the accessor and relay handshake tests before upgrading. Earlier OrbStack results reflect the previous build.
- No background QUIC upgrade, production relay enrollment, GUI integration, or deployment has been demonstrated.
- The proof uses temporary self-signed certificates and a private container network; certificate issuance, device enrollment, and operation across public networks remain out of scope.

## Open-item closure map

| Item | Impact and current evidence | Closure dependency |
| --- | --- | --- |
| Managed relay enrollment and credential lifecycle | Managed enrollment, issuance, persistence, and revocation are not implemented. Current self-hosted relay is operator-configured and does not contact Freeborn services. | Product and service design, service credentials and production security review. Keep separate from self-hosting. |
| Coordinated policy distribution | Local policy replacement and active-session revocation are tested; cross-device distribution is absent. | A trusted account/control plane and a defined device authorization and recovery model. |
| End-to-end datagrams | Peer traffic uses ordered reliable streams because Noise transport counters are ordered. Unit tests cover replay, reordering, and prior-session ciphertext rejection on this stream path. | Versioned wire negotiation, reviewed packet security/replay handling, relay forwarding and MTU rules, then loss/reorder live tests. Do not switch to Quinn hop datagrams as a substitute. |
| Background direct QUIC upgrade and performance tuning | Direct and relay transports work in isolated Linux proofs; background upgrade and comparative performance are not demonstrated. | Transport policy and migration design, followed by measured tests under loss and path changes. |
| GUI integration | The core and CLI are implemented in the workspace; no current GUI integration proof is recorded. | Separate application integration work and platform-specific testing. |
| Production certificates and public networks | Current proofs use temporary certificates and private OrbStack networks. They do not establish public-network reachability or production certificate lifecycle. | Production certificate issuance, deployment/network access, and external integration tests. |
| Quinn negotiated-group accessor | Current code reads the negotiated group through Quinn 0.11.12's `__rustls-post-quantum-test` accessor and tests the hybrid result. | Recheck API availability and both-end handshake evidence on every Quinn upgrade. |

The proof owner reports fresh locked offline Rust 1.91 Linux builds and full IPv4/IPv6 relay/TUN reruns passing at `9129198` and `47a802c`. Separate negative checks against `9129198` confirmed relay mode refused direct fallback when the relay was absent while the peer listener remained reachable, and startup rejected an empty trust file. In a targeted trust replacement check, relay A was trusted and authenticated; replacing it with relay B at the same IP and SAN but a different certificate fingerprint left zero active sessions while direct TCP remained reachable, and the send refused direct fallback. This is consistent with rejection of an untrusted certificate, but the TLS verifier reason was inferred because diagnostics were not emitted. The check also showed `transport_session` retained previous metadata while `sessions_active=0`; status should clarify that the retained metadata is historical, not an active session.

The initial iroh-based hybrid handshake note was superseded by this custom rustls/Noise implementation. The feature branch and review PR contain the implementation; no deployment was performed.
