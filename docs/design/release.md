# Release (`release/`)

English | [中文](release.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

- Reproducible builds of the web app, control server and sulam-node (and the checkout popup, once it exists).
- Signs the hashes, split bytecode hash, default config and the list of changeable settings into Zikaron ([Zikaron: the record of each release](../../PROPOSAL.md#zikaron-the-record-of-each-release)).

## Sepolia previews

A Sepolia preview is a set of test binaries for the Sepolia test network. It is not a release: it is not pinned and not recorded in Zikaron ([Zikaron: the record of each release](../../PROPOSAL.md#zikaron-the-record-of-each-release)).

- **Trigger:** only the user starts one, by pushing a tag named `sepolia-preview-<date>` (for example `sepolia-preview-2026-12-16`) after deciding to. The workflow (`.github/workflows/sepolia-preview.yml`) can also be started by hand, but only for such a tag that already exists. It never creates tags.
- **Steps:** formatting, Clippy and the tests run in `nix develop`; the static x86_64 binaries are built (`cargo build --release --locked --target x86_64-unknown-linux-musl`); then a GitHub pre-release named "Sepolia preview <date> — not for mainnet" is made. Only this last step may write to the repository.
- **Contents:** `sulam`, `sulam-control`, `sulam-node`, `SHA256SUMS` and `BUILD-INFO.txt` (commit, tag, Rust and Cargo versions, the nixpkgs revision from `flake.lock`, the build command). The notes come from `release/sepolia-preview-notes.md`.
- **Use:** the installer accepts these binaries only with `--network sepolia --binaries <dir>` and refuses them on mainnet.
- The workflow holds no wallet key and does not reach any server.

## Builds without machine paths

- A release build holds no paths of the machine that built it. `.cargo/config.toml` runs rustc through `.cargo/remap-paths.sh`, which maps the workspace to `/sulam` and `CARGO_HOME` to `/cargo` (`--remap-path-prefix`). Panic messages then name `/cargo/registry/src/…`, the same on every machine. The plain `cargo build` command needs no environment variables, in `nix develop` and with rustup alike.
- Why a wrapper: `rustflags` in the config is a fixed list and cannot name `$HOME`. Cargo's `trim-paths` would do this, but it is unstable in Rust 1.97.
- The C code of aws-lc-sys already names its files `/aws-lc/…`, and the Rust standard library `/rustc/<commit>/…`.
- The musl targets link with rust-lld (set in `.cargo/config.toml`), which ships with the Rust toolchain. It adds no build ID.
- Build a release from a fresh clone or an empty `target/`: Cargo does not rebuild when the wrapper changes. A `RUSTC_WRAPPER` in the environment (such as sccache) replaces the wrapper, and the paths come back.
- In `nix develop`, two clones in different directories, with different `CARGO_HOME`, give the same bytes. A rustup build has no machine paths either, but other bytes: its C compiler is another.
