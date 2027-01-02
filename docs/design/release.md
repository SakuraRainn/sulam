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

## Recording a release in Zikaron

A Sulam release is a set of files built from one tagged commit, recorded by the authors in Zikaron on Ethereum mainnet. The record is what "the original program" means in every conformance check ([Transparency and conformance (G1)](../proposal/mechanisms.md#transparency-and-conformance-g1)). The installer checks against it before it installs anything off Sepolia, and sulam-check reads its values.

### What Zikaron gives, and what it does not

- One signed, append-only ledger per identity. A record is a `history` entry: a 32-byte digest, the mode that made it and an optional note (`zikaron-v2.md` 6.2). `zikaron history --file <f>` records the SHA-256 of the file's bytes, the same SHA-256 Sulam's pins use.
- Anchoring puts entry ids on chain. The registry only emits `Anchored(sender, hash)`: the chain shows that the key anchored some hashes at some time, not what they are. A reader needs a copy of the ledger.
- A copy of the ledger travels as a record kit (`.zkit`). `zikaron audit` judges a copy against the chain and lists every anchored hash the copy lacks (`MISSING`; label `GAPS`, not `COMPLETE`), so a copy that hides a later entry, such as a withdrawal, is caught (`zikaron-v2.md` 8.5, 8.6).
- A record cannot be changed. It can be withdrawn by a `retraction` entry and explained by an `annotation` (6.7, 6.8). Both stay in the ledger.
- One ledger has one author at a time. Zikaron 0.2.4 has no record that needs several identities.

### What is recorded for each release

One `history` entry per file, all anchored in one transaction:

| File (release asset) | What it is |
|---|---|
| `sulam-<ver>-linux-<arch>` (x86_64, aarch64) | The installer. It carries `release-pins.toml`, the systemd units and the firewall script. |
| `sulam-control-<ver>-linux-<arch>` | The control server, with the pages it serves. |
| `sulam-node-<ver>-linux-<arch>` | sulam-node. |
| `sulam-split-<ver>.runtime.bin` | sulam-split's runtime code, as bytes. |
| `sulam-split-<ver>.initcode.bin` | sulam-split's creation code, as bytes: what the installer and sulam-check use to prove a split's creation transaction ([Proving a split](split.md#proving-a-split)). |
| `sulam-split-factory-<ver>.runtime.bin` | The split factory's runtime code, as bytes. |
| `sulam-split-factory-<ver>.initcode.bin` | The split factory's creation code, as bytes. Deployed through the deterministic CREATE2 deployer with salt 0, it gives the factory's address on every chain ([Split factory](split-factory.md)). |
| `release-pins-<ver>.toml` | The pins compiled into the installer: Eravon, Xray, Hysteria, zikaron and Sulam's own programs. |
| `defaults-<ver>.toml` | The default configuration conformance is judged by. |
| `changeable-<ver>.toml` | The settings an operator may change without it counting as a deviation. |
| `sulam-release-<ver>.toml` | The manifest, which names all of the above. |

aarch64 files are in a release only if two independent builds of them match byte for byte. Otherwise the pins mark aarch64 `unavailable` for that release.

**The manifest** holds, in a fixed order, with no time stamp:

- `version`, `tag`, `commit`;
- the build: Rust and Cargo versions, the nixpkgs revision from `flake.lock`, the build commands, solc and the `foundry.toml` settings of sulam-split;
- for every other file in the table: name, architecture where it has one, size and SHA-256;
- sulam-split's code hash (keccak-256 of the runtime code, what `eth_getCode` gives) and the keccak-256 of its creation code. Zikaron records SHA-256 only; the hashes a chain reader compares are the ones written here;
- the split factory's address (CREATE2 by `0x4e59b44847b379578588920cA78FbF26c0B4956C`, salt 0) and the keccak-256 of its runtime and creation code;
- per chain the release supports (Ethereum mainnet, OP Mainnet, Base, and Sepolia for tests): the tokens G4 allows, the maintainer donation addresses, and the Eravon generations the release accepts: the logic address, its creation-code hash and the proxy code hash (Eravon `CODEHASH.md`);
- the Eravon, Xray and Hysteria pins, copied from `release-pins.toml`.

sulam-check reads the manifest and `defaults-<ver>.toml` only; it never needs the binaries.

**Default configuration.** `release/defaults.toml` names the values the guarantees and level 1 read:

- the donation: at least 300 bps, to the maintainer addresses of the manifest;
- the Eravon terms: 1-hour delivery window, 3-day confirmation window (259200 s), refund levels 0/25/50/75/100%, with 100% as the last level;
- the 10% traffic cap during the window, and only trial nodes listed in it;
- "Open on payment" off and screening before every opening;
- Xray and Hysteria access logs off;
- the network defaults: outbound port 25 blocked, forwarded ports dropped, connection and SYN limits;
- the default order limit per plan (50);
- the seller key reachable only through the seller-key helper's list of Eravon commands.

A test in each crate that uses one of these values reads the file (`include_str!`) and fails if the code and the file differ, so the record cannot drift from the binaries.

**Changeable settings**. `release/changeable.toml` lists each `sulam.toml` key with its allowed range. It answers [Open questions](../../PROPOSAL.md#open-questions) Q6 for this release:

- Changeable: domains and names; `[server] ip` and `[node] ip`; the site options; the chain (one of those in `chains.md`) and the token (USDC or USDT, one per shop); plans (size, length, price, order limit); judges and guilds; co-owners and their shares, with the donation at least 3%; the payout threshold; RPC endpoints; `ip_check`; the delivery window of each plan (1 to 168 hours); the operator's own steps (`acme`, `install`, `eravon`, `funding`, `vault`, a split deployed by hand).
- Fixed: a donation below 3% or to other recipients; the 3-day window and the 100% refund level; the 10% cap; screening before opening; access logs; the network defaults, including `[limits]` in sulam.toml: a changed limit counts as a deviation.

Each release fixes its own lists. A later release may change them (the rules are fixed for each release, and Sulam keeps the right to change them in a new one); a service is judged by the release it runs.

### Who signs

- **A Zikaron identity used only for Sulam releases**, held by the authors in the Recorder role, on their own computer. Its root address is the "Sulam releases" root; the installer, sulam-check and the docs pin it. It is not any other identity of the authors: the installer's check needs the whole ledger published, so the release ledger holds nothing else.
- **How anyone can tell that SakuraRainn made Sulam.** Two public links, each checkable without trusting the authors:
  1. The release root writes a face entry binding the GitHub account `SakuraRainn` (`zikaron face-account --platform github --handle SakuraRainn`; manual, "An identity's faces"). It goes on chain on the root's home chain.
  2. The GitHub account `SakuraRainn`, which owns `github.com/SakuraRainn/sulam`, shows the root's marker (`zikaron:0x<root>`) on its profile and in the repository's README. Zikaron's face check reads both sides.

  So: the repository's owner names the root, the root names the repository's owner, and every release is signed by that root.
- No account tied to an author's real-life identity is bound (AGENTS.md, "Do not", item 12).
- The key never leaves the Zikaron desktop's vault: not in CI, on a server or in the repository. The command line works through the running desktop (`--home <data folder>`), so it holds no key either (`CLI-SCHEMA.md` section 11).
- The key holds only a little ETH for gas. It moves no revenue and holds nobody's money.
- If the key leaks: the author changes the key in Zikaron ("Key handover", manual section 1). The root stays, but the installer reads anchors only from the keys it pins for the root (today, the root key alone), so a key change also needs a new installer release that pins the new key. Until operators update, their installers do not see records the new key anchors, withdrawals included. Withdraw any record the leaked key should not have made. If the root key itself is lost, Zikaron's "Move to a new root" carries the faces to a new root; a new installer release then pins the new root.
- **Witnesses (optional).** Anyone who rebuilds a release may record the same file hashes in their own ledger. sulam-check and the release notes may list them. The installer does not need them. For the MVP, one identity signs alone.

### Which chain

Ethereum mainnet, chain id 1, registry `0x36Ea8A857a5FE813429d4D9947000C644A88809A`, from block 26087229 (Zikaron `README.en.md`, "Networks"). This is also the root's home chain for its faces. The Sepolia registry (`0xC29410B882c4C3b77e33659d2f06ac563e7B08a3`, from block 11715660) is used only to rehearse.

### Release workflow

Only the authors start a release. Every step can be run again; a step that finds its work done says so.

1. **First build.** On an author's machine, in a fresh clone of the release commit, in `nix develop`: `release/build.sh` builds sulam-control and sulam-node (musl, both architectures) and prints their SHA-256. The release commit sets the workspace version in `Cargo.toml` to `<ver>`; `build.sh` refuses another.
2. **Pins commit.** The author writes those hashes and the release URLs (each ending in `/v<ver>/<file name>`) into `release-pins.toml`, merges it, and pushes the tag `v<ver>` on that commit.
3. **CI build.** `.github/workflows/release.yml` runs on `v*` tags only. In `nix develop`: format, Clippy, tests; all programs for both architectures; sulam-split with forge; the manifest, `SHA256SUMS`, `BUILD-INFO.txt`. It fails if sulam-control or sulam-node differ from the pins. It makes a **draft** GitHub release, holds no key, sends no transaction and publishes nothing.
4. **Rebuild and compare.** `release/rebuild.sh v<ver>` in another fresh clone builds everything again and compares every file with the draft's, byte for byte. Any difference stops the release.
5. **Record.** In the Zikaron desktop, the author records the files of step 4. `release/record.sh` first lists which ones the ledger already holds, since recording a file twice makes two entries. "Put all on chain": the desktop's card shows the gas; that is the author's yes for this transaction (AGENTS.md, "Do", item 7).
6. **Export and self-check.** The author exports the whole ledger as one kit (`sulam-releases.zkit`), small files as originals, binaries left out. `release/verify-record.sh` runs the same `zikaron` checks as the installer and must answer `COMPLETE`.
7. **Publish.** The kit goes on the draft release and on the [site](site.md) at `/zikaron/sulam-releases.zkit`; then the author publishes the release. The notes give the root and the commands to check a download with `zikaron`. In the same publish, `apps/wiki/src/lib/release.ts` is updated to the new version and the installers' SHA-256 from `SHA256SUMS`, so the install guide installs the new release.

The release is public only after it is recorded.

### How the installer checks a release

The pins already check each download. The record adds: the files are the ones the release root recorded on chain; a withdrawn release is refused; a ledger copy that hides a later entry is noticed.

- **Tool.** The `zikaron` command line is pinned in `release-pins.toml` like Eravon (static musl tarballs, checked against their pin before use), and runs with `ZIKARON_DATA` set to an empty folder that is removed afterwards. It is a new download on every role; the reason is AGENTS.md's rule to call a sibling's command line instead of reimplementing its checks.
- **Constants** compiled in: the release root, chain id 1, the registry and the first block to read; a separate test root and the Sepolia registry, used only with `--network sepolia`.
- **Ledger copy:** from the [site](site.md) path, or `--record <file>`. It has no pin: signatures and the chain prove it. On Sepolia only `--record <file>` is read, a kit of the test root: the site's copy is the mainnet root's ledger.
- **Chain:** two Ethereum mainnet RPC nodes, Zikaron's built-in ones or `[release] rpc_urls`. They learn this server's IP and the root it looks up. Nothing reaches the authors. The reading starts at the release root's first transaction (block 26688841), not at the registry's first block, because free nodes refuse long ranges. It must never start later: the audit would still say `COMPLETE` with an older entry left out. If the nodes do not answer, step 1 stops and says how to set others.

Once per run, before any program is replaced: `zikaron scan` (a chain reading from both nodes, up to 64 blocks before the lower of their latest blocks), then `zikaron audit` of the copy against it, which must be `COMPLETE`; only the entries it lists as `anchored` count. Then `zikaron kit-verify` gives each record's content and `deleted`, and takes out the small files. The installer takes the manifest for its own version from the copy. An anchor sent less than 64 blocks (about 13 minutes) ago is not read yet: the answer names the last block read. The exact flags are confirmed in the Sepolia rehearsal.

- **Matches:** the manifest is anchored and not withdrawn, the compiled-in `release-pins.toml` has the manifest's hash, and each download's hashes are in it. Eravon, Xray, Hysteria and zikaron are covered through the pins file.
- **Mismatch:** another hash, another pins file, or a withdrawn release (its note shown). The download is deleted and nothing is replaced.
- **Not recorded:** Sepolia with `--binaries` or without `--record`, or the record cannot be read. On Sepolia this is a note. Off Sepolia it stops step 1 unless the operator gives `--no-record-check`; then the run says once that only the pins were checked, records it in the install state, and step 11 says it again.

The installer warns if its own SHA-256 is not in the manifest. Only a warning: a changed installer could skip the check. The real check of the installer is the operator's, before running it, with `zikaron kit-verify`, as the release notes show.

On a later run, the record is read again. If the installed release was withdrawn, the run says so, replaces nothing and stops; running services are left alone. If a newer release is recorded, the run says so in one line.

Tests: the runner that calls `zikaron` is a trait, faked in unit tests; recorded `zikaron scan --fixture` readings give offline tests of the real command line; the whole flow is rehearsed on Sepolia first.

### How sulam-check uses the record

- sulam-check is a static page and cannot run `zikaron`. The authors run the check above, then add the release's values to `apps/check/src/core/recorded.ts` with `sulam-release check-record`, with its entry id, the key and the block of its anchor ([What it needs from the release record](check.md#what-it-needs-from-the-release-record)).
- The page then reads the anchor itself, with one `eth_getLogs` on each of two Ethereum mainnet endpoints, even for a Base service. That shows the root anchored the entry. That the entry records this manifest, and was not withdrawn, rests on the authors' check.
- Level 1 accepts a split whose code hash and creation code are in any such manifest, and maintainer addresses, tokens and Eravon code hashes from the manifest of the chain checked.

### Withdrawing or replacing a release

- **Replaced:** nothing is withdrawn. Old releases stay valid; a note on the old manifest may name the newer one.
- **Withdrawn** (a security flaw, a wrong build): the author records a retraction of the old manifest and its files and a note saying why and what replaces it, anchors them in one transaction, and publishes the new kit. Installers then refuse that release; sulam-check shows it as withdrawn. A judge decides what that means for a service still running it.

### Cost per release

One anchoring transaction on mainnet for all entries (about 13). Rough estimate, not measured: about 50,000 gas, so about 0.00005 to 0.0005 ETH at a base fee of 1 to 10 gwei. The desktop shows the exact figure before sending. Binding the GitHub face is one more transaction, once. Withdrawals and key changes cost one each, when needed.

### What stays on Sepolia

- Sepolia previews stay unpinned and unrecorded; `--binaries` stays Sepolia-only.
- The whole flow is rehearsed first on Sepolia: a test-mode Zikaron identity, a release candidate tag, the same workflow, and an installer that accepts that test root only with `--network sepolia`.
- A mainnet record is the authors' decision and costs real ETH. From 0.1.0, the first release with one, the default network is `base`.

### Guarantees

- G1: the record names files and code hashes only, no buyer address.
- G2: the donation share and recipients are in `defaults.toml` and the manifest; a split that pays less is a deviation.
- G6: the check sends no buyer data; its only outside contact is the ledger copy and two RPC nodes.
- No custody, no fee, no telemetry: the release key moves no revenue; nothing is sent to the authors.

### What Sulam needs from Zikaron

Requests to Zikaron, not edits:

1. `kit-verify --root <root>` on a kit with only some entries, so the whole ledger need not be published.
2. `kit-verify --endpoint`, reading the chain itself instead of a separate `scan`.
3. A `--supersedes` for `history`, as `grant` has.
4. Records that need M of N identities.
5. A verifier that runs in a browser, for sulam-check.
6. Confirmation that `scan` and `audit` on a downloaded kit need no desktop, vault or machine folder.
7. A `scan` that follows a root's key history, so a reader pins only the root.
