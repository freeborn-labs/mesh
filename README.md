# Freeborn Core

Freeborn Core is the Rust foundation for Freeborn's private mesh. This repository is at an early proof stage.

## Current goal

The first proof runs two local `mesh-proto` processes. It sends a text message and file, constrains TLS to the hybrid `X25519MLKEM768` group, and refuses a peer that offers only classical key exchange. It does not use public discovery or relays.

See [RESULT.md](RESULT.md) for the observed implementation and verification status. Claims there describe what has actually been run.

## Development

Install a current stable Rust toolchain with Cargo. Build and run the checks from the repository root:

```sh
cargo fmt --check
cargo test --workspace
```

Run the listener and sender in separate terminals:

```sh
cargo run -- listen /tmp/freeborn-peer.addr /tmp/freeborn-received.bin
cargo run -- send /tmp/freeborn-peer.addr ./path/to/file
```

To check rejection, start another listener and run `cargo run -- classical-probe /tmp/freeborn-peer.addr` in a second terminal. The demonstration uses a local loopback socket.

## Project status

This is experimental software. The initial proof is for local development and is not a production security assessment.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request. Please report security issues privately as described in [SECURITY.md](SECURITY.md).

This project is licensed under the GNU Affero General Public License, version 3 or later. See [LICENSE](LICENSE) and [LICENSE-EXCEPTIONS.md](LICENSE-EXCEPTIONS.md).

The Freeborn name and logo are not licensed under the AGPL.
