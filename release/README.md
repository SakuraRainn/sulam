# Release

English | [中文](README.zh.md)

Reproducible builds of Sulam's programs, and the files that record each release in Zikaron ([Release (`release/`)](../docs/design/release.md), [Zikaron: the record of each release](../PROPOSAL.md#zikaron-the-record-of-each-release)).

## Files

| File | What it is |
|---|---|
| `defaults.toml` | The default configuration conformance is judged by. A test in each crate that uses a value fails if the code and this file differ. |
| `changeable.toml` | Each `sulam.toml` key, changeable (with what it may be) or fixed. A test fails if a key is missing. |
| `chains.toml` | Per chain: the tokens G4 allows, the maintainer donation addresses, the Eravon generations accepted. |
| `manifest/` | `sulam-release`: writes the manifest, checks the pins. |
| `build.sh` | Builds a release. |
| `rebuild.sh` | Builds a release again and compares it with the draft. |
| `record.sh` | Lists what the release ledger already records; prints the commands for the rest. |
| `verify-record.sh` | Checks a ledger kit against the chain, and the files against the kit. |
| `check-eravon.sh` | Compares `chains.toml` with Eravon's own sources. |
| `sepolia-preview-*` | Sepolia previews, which are not releases ([Sepolia previews](../docs/design/release.md#sepolia-previews)). |

## Making a release

Only the authors make a release ([Release workflow](../docs/design/release.md#release-workflow)). Every step can be run again.

1. **First build.** In a fresh clone of the release commit, whose workspace version in `Cargo.toml` is the release's:

   ```sh
   nix develop -c release/build.sh 0.1.0 out
   ```

   It builds `sulam`, `sulam-control` and `sulam-node` for x86_64 and aarch64 (static musl), sulam-split and its factory, and writes into `out/`: the programs, `sulam-split-<ver>.runtime.bin` and `.initcode.bin`, `sulam-split-factory-<ver>.runtime.bin` and `.initcode.bin`, `release-pins-<ver>.toml`, `defaults-<ver>.toml`, `changeable-<ver>.toml`, the manifest `sulam-release-<ver>.toml`, `SHA256SUMS` and `BUILD-INFO.txt`. It prints the SHA-256 of each file.

   It refuses a tree with changes or untracked files, a `RUSTC_WRAPPER`, `RUSTFLAGS` or `CARGO_TARGET_DIR`, another version, and a folder `out/` that is not empty. It stops if the bytecode of sulam-split or of its factory differs from the files in `server/installer/assets`, or if the factory's address in the manifest differs from `sulam-split-factory.address`. It builds in `target/release-build`, which it empties first. If aarch64 does not build, it stops. `--unavailable aarch64=<reason>` leaves aarch64 out and says why in the manifest.
2. **Pins commit.** Write the hashes and URLs of `sulam-control` and `sulam-node` into `server/installer/release-pins.toml` (or `unavailable = { aarch64 = "<reason>" }`), merge, and push the tag `v<ver>`.
3. **CI build.** `.github/workflows/release.yml` runs on the tag: format, Clippy, tests, `forge test`, `build.sh`, and `sulam-release check-pins`, which fails if `sulam-control` or `sulam-node` differ from the pins. It makes a **draft** release. It holds no key and publishes nothing.
4. **Rebuild and compare.** On another machine or path:

   ```sh
   release/rebuild.sh v0.1.0
   ```

   It clones the tag into a new folder, builds, downloads the draft (`gh release download`, read only; or `--draft-dir <dir>`) and compares every file byte for byte. Any difference exits 1: stop the release.
5. **Record.** With the Zikaron desktop open on the release identity:

   ```sh
   release/record.sh --home <desktop data folder> --dir <rebuilt files> --kit <last sulam-releases.zkit>
   ```

   It lists which files the ledger already records and prints the `zikaron history` and `zikaron anchor` commands for the rest. It runs neither and takes no key. Record in the desktop, then "Put all on chain": the card shows the gas, and that is the author's yes.
6. **Export and self-check.** Export the whole ledger as `sulam-releases.zkit`, binaries left out. Then:

   ```sh
   release/verify-record.sh --kit sulam-releases.zkit --root 0x<release root> --dir <files> \
     --endpoint <mainnet RPC> --endpoint <another mainnet RPC>
   ```

   It runs the same `zikaron` checks as the installer and must end with `COMPLETE`. If the release root has handed over to another key, give the root's keys with `--keys` (the installer's `RELEASE_KEYS`).
7. **Publish.** Put the kit on the draft and on the [site](../docs/design/site.md) at `/zikaron/sulam-releases.zkit`, then publish the draft.

## Reproducibility

Two clones at different paths, with different `CARGO_HOME`, give the same bytes in `nix develop` ([Builds without machine paths](../docs/design/release.md#builds-without-machine-paths)). To check by hand: run `build.sh` in each and `diff -r` the two output folders.

## Other checks

```sh
nix develop -c cargo test -p sulam-release           # the manifest and the scripts
release/check-eravon.sh /path/to/eravon v0.1.5       # chains.toml against Eravon
```
