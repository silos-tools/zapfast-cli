# Release plan for zapfast-cli

Write your comments on lines starting with `>>`.

## Decided on 2026-12-29

- Private repository under `silosreid`.
- Keep the name `zapfast-cli`, with an "unofficial, not affiliated" line.
- Update only on request.
- Because it is private: install and update use your `gh` login, there is no scoop bucket, and releases carry a checksum but no signature yet.

## Release with GitHub

- Version tags `vX.Y.Z` that match `Cargo.toml`, plus `CHANGELOG.md`.
- `.github/workflows/release.yml` runs on a tag, or by hand: Clippy, tests, release build, then `zapfast-cli.exe` and `SHA256SUMS` on the release. It does not run on every push, to save the free Windows minutes of a private repository.
- OpenSSL and the C runtime are built into the exe there.

## Install

- `install.ps1`: downloads the latest release with `gh`, checks it, copies it to `%LOCALAPPDATA%\Programs\zapfast-cli` and adds that to PATH.

## Update

- `zapfast-cli update --check` reports, `zapfast-cli update` installs, `zapfast-cli update --rollback` goes back. No other command goes to GitHub.

## Also worth doing before the first release

- `zapfast-cli doctor`: checks that ZapFast is installed, the key opens each archive and the database has the expected columns. ZapFast updates often and can break the tool.
- Record which ZapFast versions were tested.
- README for strangers: Windows only, what an agent can read, the account risk, and that messages reach the AI provider.
- A short `SKILL.md` for agents, shipped with the release.
- Fix `TODO.md` item 1 (locked-chat quotes) before a public release. You may accept it for yourself, but other users will trust "locked chats are never shown". Otherwise the README must not claim that.
- Fix item 2 (old messages shown as new), since watching agents would act on it.

## Later

- A code-signing certificate, to avoid Windows SmartScreen warnings. It costs money.
- winget, ARM64 Windows, Linux and macOS.
