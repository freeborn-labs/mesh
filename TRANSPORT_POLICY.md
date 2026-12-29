# Weave transport and cryptography policy

This records the intended Stage 1 behavior. The workspace is still a local proof of concept; the end-to-end client path is not complete.

## Cryptography

- Noise E2EE uses the established `snow` implementation with IK for paired peers and XX for initial pairing.
- Device identities use Ed25519 and X25519. Identity seed material is zeroized on drop. Ed25519 is not post-quantum.
- The TLS layer uses TLS 1.3 only and restricts rustls key exchange to `X25519MLKEM768`. TLS 1.2 is disabled.
- A peer that cannot negotiate the hybrid group must fail before application data. Do not send a classical-only fallback.
- Keep cryptographic primitives inside vetted dependencies.

## Transport

- QUIC/UDP is primary. Each QUIC datagram carries one Weave frame.
- When UDP probing fails, use TLS 1.3 over TCP:443 with 2-byte length-prefixed Weave frames. Never tunnel QUIC over TCP.
- Direct P2P and self-hosted modes must not contact Freeborn servers. Managed relay credentials are sent only to managed relays.
- Relays forward opaque ciphertext and route by ephemeral IDs held in RAM. Do not persist IP-to-peer mappings or log addresses, peer IDs, keys, or payloads.
- A connection route may be called direct or relayed only when observed from the active transport.

## Wire and packet handling

- `weave-proto` owns the 12-byte frame header, protocol version, flags, message types, and bounded decoding. It has no OS or network I/O.
- Data frames are at most 2,048 bytes; control and handshake frames are at most 4,096 bytes.
- Reject unknown versions and message types, nonzero reserved bytes, unsupported flags, truncated frames, and invalid lengths without panicking.
- Do not route traffic to clearnet exit nodes.
- Use a 1,280-byte TUN MTU over TCP fallback and 1,400 bytes over QUIC.

## Verification

- Run formatting, workspace check, tests, and Clippy with warnings denied.
- Transport tests must cover blocked UDP fallback to TCP:443. Protocol tests must include truncated, oversized, garbage, and round-trip cases.
- Do not describe build-only tests as a live P2P acceptance proof. Record privileged TUN, cross-container networking, and negotiated-group limitations in `RESULT.md`.
