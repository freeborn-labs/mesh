# Contributing

Thanks for helping with Freeborn Mesh and Weave. Keep changes focused and explain their effect on the protocol, security properties, or build process.

## Before a pull request

- Search existing issues and pull requests for related work.
- Keep the change small enough to review.
- Run `cargo fmt --all -- --check`, `cargo check --workspace`, `cargo test --workspace`, and `cargo clippy --workspace -- -D warnings`.
- Run `python3 pr_ready.py` from the repository root for the locked, offline readiness checks. It also verifies that the current branch tracks an upstream with no ahead/behind commits and that the worktree is clean. GitHub Actions runs the same Rust checks with `python3 pr_ready.py --ci`, where dependencies may be downloaded and local branch/worktree checks are skipped. The script does not push or merge. Use `python3 pr_ready.py --allow-dirty` only when you intentionally want the local build checks to run with changes present.
- Describe the behavior tested and include relevant command output or logs with secrets removed.
- Call out changes to protocol negotiation, cryptographic dependencies, wire formats, or security assumptions.

Use conventional commit subjects such as `feat(mesh): reject classical-only peers` or `docs: explain local proof`. Do not add co-author trailers unless the named person actually contributed and has authorized the attribution.

Contributions are licensed under AGPL-3.0-or-later.

## Pull requests

Open a pull request against the default branch. Include the motivation, implementation summary, verification performed, and any remaining limitations. Do not include private keys, credentials, personal data, or unrelated workspace files.

## Conduct

Participants are expected to be respectful, constructive, and considerate. Harassment, threats, discriminatory conduct, and sharing another person's private information without consent are not acceptable. Project maintainers may remove content or restrict participation when needed to keep the project safe and useful.
