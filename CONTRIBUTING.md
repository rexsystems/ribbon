# Contributing to Ribbon

Thanks for helping. Bug reports, fixes, eggs and docs are all welcome.

## Before you start

- For a bug, open an issue with the steps to reproduce it, the version
  (`ribbon --version`) and the relevant log lines (`journalctl -u ribbon`,
  `journalctl -u ribbon-wings` or `ribbon-wings diagnostics`).
- For a bigger change, open an issue first so we can agree on the approach.
- Security problems go through [SECURITY.md](SECURITY.md), not public issues.

## Compatibility comes first

Ribbon is a drop-in replacement for Pterodactyl 1.x. A change must keep the
Application, Client and Remote APIs, the database schema, `APP_KEY` encryption,
eggs and the Wings protocol compatible. If Ribbon deliberately answers
differently from Pterodactyl, note it in the docs' compatibility page. The
suites in `tests/compat/` compare Ribbon with a real Pterodactyl and are the
reference when in doubt.

## Building and testing

```sh
cd web && npm ci && npm run build && cd ..   # the panel embeds the UI
cargo build
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

`web/` has `npm run mock` for UI work without a backend. `tests/e2e/full_stack.py`
runs the panel and two nodes against Docker and MariaDB; see
`tests/e2e/README.md`.

## Pull requests

- Keep each pull request to one change, with a short description of what a user
  notices before and after.
- Run fmt, clippy and the tests; CI runs them too.
- Every merge to `main` becomes a release automatically (see
  `.github/workflows/release.yml`), so `main` has to stay releasable. Put
  `[skip release]` in the commit message for changes that shouldn't publish one,
  like docs or CI tweaks.
- By contributing you agree that your work is released under the MIT License.
