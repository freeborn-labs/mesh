# Weave transport and cryptography policy

This records Stage 1 behavior and evidence. The workspace is still a local proof of concept. Its authenticated daemon session carries text and can carry TUN packets through multiple paired relay sessions.

## Cryptography

- Noise E2EE uses the established `snow` implementation with XX in daemon sessions and separate IK support in the crypto library.
- Device identities use Ed25519 and X25519. Identity seed material is zeroized on drop. Ed25519 is not post-quantum.
- The TLS layer uses TLS 1.3 only and restricts rustls key exchange to `X25519MLKEM768`. TLS 1.2 is disabled.
- A peer that cannot negotiate the hybrid group must fail before application data. Do not send a classical-only fallback.
- Keep cryptographic primitives inside vetted dependencies.

## Transport

- QUIC/UDP is primary. Daemon relay application data, including TUN packets, currently uses a reliable bidirectional QUIC stream so Noise counters stay ordered and acknowledgements survive connection shutdown. TUN packet datagrams are not yet used.
- When UDP probing fails, use TLS 1.3 over TCP:443 with 2-byte length-prefixed Weave frames. Never tunnel QUIC over TCP.
- Direct P2P and self-hosted modes must not contact Freeborn servers. A self-hosted relay has no token by default; operators may set their own optional token. Managed relay enrollment is not implemented.
- Relays forward opaque ciphertext and route by ephemeral IDs held in RAM. Do not persist IP-to-peer mappings or log addresses, peer IDs, keys, or payloads.
- The daemon defaults to direct mode. Relay mode is opt-in, uses a pinned operator relay certificate and optional operator token, and fails closed without direct fallback. The relay waits until both peers join an ephemeral slot before acknowledging either bind.

The daemon relay client negotiates a five-second idle timeout and sends keepalives after 1.5 seconds of inactivity. Direct connections retain Quinn defaults. When rebuilding a relay runtime the daemon stops workers and allows up to 250 ms for connection closure. A pending bind observes stream closure and expires after nine seconds, ahead of the ten-second client deadline.

## Wire and packet handling

- `weave-proto` owns the 12-byte frame header, protocol version, flags, message types, and bounded decoding. It has no OS or network I/O.
- Data frames are at most 2,048 bytes; control and handshake frames are at most 4,096 bytes.
- Reject unknown versions and message types, nonzero reserved bytes, unsupported flags, truncated frames, and invalid lengths without panicking.
- Do not route traffic to clearnet exit nodes.
- Use a 1,280-byte TUN MTU over TCP fallback and 1,400 bytes over QUIC.

## Verification

- Run formatting, workspace check, tests, and Clippy with warnings denied.
- Transport tests must cover blocked UDP fallback to TCP:443. Protocol tests must include truncated, oversized, garbage, and round-trip cases.
- Do not describe build-only tests as a live P2P acceptance proof. Record the actual container isolation, TUN device/capability setup, and negotiated-group limitations in `RESULT.md`.

## Proposed interoperability decisions

These are recommendations for future versions. The current daemon does not implement them.

### Managed policy distribution

Keep self-hosted operation independent. For an opt-in managed service, distribute device-specific policy snapshots using a maintained signed update framework such as TUF. Pin the initial operator root independently during enrollment. Separate policy signing from relay access tokens. Require a fleet and recipient identifier, monotonic revision, expiration, authorized peers, transport mode and certificate trust set. Persist the highest accepted revision atomically across restarts. Suspend networking after expiry if no valid update arrives. Decide the offline grace period and trusted-clock source before rollout.

The current JSON version 1 file is a local allowlist. Its version is a schema number, not a revision. PyNaCl checks point validity and derives public IDs. It cannot establish who approved a device. The existing reader does not verify signed envelopes or prevent rollback. Keep signed metadata outside the v1 file and require updated clients for managed enforcement.

### Trust recovery

Use an independently provisioned offline recovery quorum, for example two of three operator keys, with a tested out-of-band re-enrollment path when that quorum is lost. Decide key custodians and recovery authority before issuing credentials. Require fresh device TLS keys and peer identity after device compromise. For planned replacement allow overlapping trusted roots only during a bounded migration. For compromise remove the old anchor immediately and require independent verification of the replacement.

Rustls RootCertStore accepts multiple trust anchors. It has no policy distribution or rollback state. The daemon reads relay roots at runtime construction and receives direct trust material per request. Updating a relay PEM alone does not evict existing connections. A managed client must apply the new trust set and close affected connections together. Same-key leaf renewal cannot repair a compromised key.

### Unordered delivery

Keep v1 ordered. Evaluate a separate end-to-end datagram channel with library-managed replay protection, such as peer-to-peer QUIC over a relay datagram adapter, with early data disabled. Require authenticated binding to both paired identities and the Noise session, the hybrid TLS group, and explicit version agreement. A nested transport needs a proof that both hops can carry its minimum handshake datagrams. Do not silently switch a v1 Data frame to datagrams.

Quinn 0.11.12 exposes send_datagram, send_datagram_wait, read_datagram and max_datagram_size. The latter is a per-connection budget, which may be absent or change. The relay terminates both outer connections. Its hop protection cannot reject ciphertext reintroduced by a relay on a fresh hop. Snow 0.9.7 StatelessTransportState requires caller-supplied nonces and provides no receive replay window. The current ordered state cannot tolerate a missing message. No custom nonce scheme is proposed.

Specify authenticated capability negotiation, per-session reset and downgrade rules, and an end-to-end size budget covering the smaller hop, both 12-byte Weave headers where used, and inner security overhead. Retain stream delivery for unsupported paths or oversized packets. Test old peers, replay across reconnect, loss, duplicates, reorder and MTU shrink before enabling any new mode.
