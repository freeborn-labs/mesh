# Contributing

Thanks for helping with Freeborn Core. Keep changes focused and explain their effect on the mesh protocol, security properties, or build process.

## Before a pull request

- Search existing issues and pull requests for related work.
- Keep the change small enough to review.
- Run `cargo fmt --check` and `cargo test --workspace` when the workspace supports them.
- Describe the behavior tested and include relevant command output or logs with secrets removed.
- Call out changes to protocol negotiation, cryptographic dependencies, wire formats, or security assumptions.

Use conventional commit subjects such as `feat(mesh): reject classical-only peers` or `docs: explain local proof`. Do not add co-author trailers unless the named person actually contributed and has authorized the attribution.

## Pull requests

Open a pull request against the default branch. Include the motivation, implementation summary, verification performed, and any remaining limitations. Do not include private keys, credentials, personal data, or unrelated workspace files.

## Conduct

Participants are expected to be respectful, constructive, and considerate. Harassment, threats, discriminatory conduct, and sharing another person's private information without consent are not acceptable. Project maintainers may remove content or restrict participation when needed to keep the project safe and useful.
