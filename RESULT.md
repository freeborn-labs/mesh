# Week-one mesh proof status

The initial `freeborn-core` binary uses iroh 1.7 with local-only endpoint configuration (`RelayMode::Disabled`) and a rustls AWS-LC provider whose only key exchange group is `X25519MLKEM768`. A successful TLS handshake from this endpoint therefore can only use that hybrid group.

iroh 1.7 exposes `Connection::key_exchange_group()` only as a crate-private method. The application cannot print or inspect the negotiated group directly. This proof relies on the provider's single-group restriction and successful connection. The classical compatibility probe configures its provider with `X25519` only and is expected to fail against the hybrid-only listener.

Validation on 2026-12-29: `cargo build --locked` passed. Two local processes completed a hybrid-only handshake, transferred the text `hello from Freeborn mesh` and a fixture file, and the received file matched the input byte for byte. A separate peer configured with `X25519` only was rejected with `NoKxGroupsInCommon`. Both endpoints had only `X25519MLKEM768` configured for the successful transfer, so a successful handshake establishes use of that group. iroh does not expose the negotiated group through its public API, so the binary cannot print an independently observed group value.

The initial smoke run failed because the listener had not registered the ALPN. The endpoint now registers `freeborn/mesh-proto/0.1`; the successful transfer and rejection checks were rerun afterward.
