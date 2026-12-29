# Contributing to Sulam

English | [中文](CONTRIBUTING.zh.md)

Thank you for helping. Read [PROPOSAL.md](PROPOSAL.md) (what Sulam promises) and [DESIGN.md](DESIGN.md) (how it is built) first. Code follows DESIGN; DESIGN follows PROPOSAL.

## Hard limits

The [guarantees](PROPOSAL.md#guarantees) (G1–G10) are never weakened. A change that would weaken one is proposed as an issue first, not as a pull request. Sulam never adds:

- custody of buyers' money, or a key that can move revenue;
- logs of buyers' traffic, IPs, connections, destinations or DNS queries, not even in debug logs;
- telemetry, analytics, crash reports or update pings;
- a fee to the authors, or a hidden recipient in the split;
- ways to pay other than the buyer's own wallet (USDC or USDT only in the MVP, one token per shop);
- features built for crime (see [What Sulam can and cannot prevent](docs/proposal/operator-duties.md#what-sulam-can-and-cannot-prevent)).

## Building and testing

- Work inside `nix develop`. Toolchains are pinned.
- Rust: `cargo test --workspace`, `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`.
- Project lint rules, for every language: `ast-grep test --skip-snapshot-tests && ast-grep scan`. How they work: [AGENTS.md](AGENTS.md#7-lint-rules).
- Web and wiki: `pnpm install`, then the package's `build`.
- Builds must be reproducible: no timestamps, paths or random values in output.
- Test against Sepolia, never mainnet.
- A new dependency needs a reason in the commit message and an exact version.

## Changes

- One topic per branch and per commit. Write a test for each behaviour.
- Every English document has a Chinese twin (`*.zh.md`), changed in the same commit. If you cannot write Chinese, say so in the pull request and a maintainer will add it.
- Plain, short sentences. Claims about logging say "claimed" or "attested", never a bare "no logs".
- A design change goes into `DESIGN.md` or `docs/design/` in the same pull request as the code.

## Security problems

Do not open a public issue. See [SECURITY.md](SECURITY.md).
