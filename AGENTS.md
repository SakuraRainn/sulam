# AGENTS.md

Rules for every agent (and person) that works in this repository.

## 1. Sources of truth

1. `PROPOSAL.md` says what Sulam promises and why. `DESIGN.md` says how it is built. Code follows DESIGN; DESIGN follows PROPOSAL.
   The files in `docs/proposal/` and `docs/design/` are parts of PROPOSAL and DESIGN. The two top files stay the entry points and link to every part.
2. The [guarantees](PROPOSAL.md#guarantees) (G1–G10) are hard limits. A change that would weaken one is never made quietly: stop and ask the user.
3. Facts about Eravon, Galeed and Zikaron come from their own repositories (`../eravon`, `../galeed`, `../zikaron`): their specs, manuals and CLI schemas. Cite the file when a design depends on one. If it was not checked, say so.

## 2. Decisions

1. The user decides product questions, guarantees and anything that costs money or reaches outside this machine. Agents propose, with one recommendation.
2. Show document changes as text before writing them.
3. A decision is recorded in PROPOSAL or DESIGN, not only in a chat.

## 3. Documents

1. Every English document has a Chinese twin (`*.zh.md`), changed in the same commit. This file is the exception: it is in English only.
2. Chinese terms follow PROPOSAL.zh.md: 机场, 判官, 行会, 等级, 自称, 经证明.
3. Plain, short sentences. No marketing.
4. Refer to another part by file and heading (`docs/design/installer.md#setup-flow`), not by section number.
5. One topic per file. A new component gets its own file in `docs/design/` instead of a longer `DESIGN.md`.

## 4. Do

1. Build and test inside `nix develop`. Toolchains are pinned; dependencies use exact versions; lockfiles are committed.
2. Keep builds reproducible: no timestamps, paths or random values in build output.
3. Write a test for each behaviour. Test against Sepolia before anything else.
4. Call Eravon through its command line (`eravon …`) instead of reimplementing its checks or contract calls.
5. Keep secrets out of the repository and out of logs. Key and passcode files are readable by their owner only.
6. Make installer and server steps safe to run again (resume after a failure).
7. Ask for confirmation before any on-chain transaction outside a test.
8. Report results as they are: what was run and passed, what failed, what was not tested.
9. Small commits, one topic each, on a branch. Merge into `main` after the user agrees.
10. Name branches `<git user>/<type>/<task>`, with the git user from `git config user.name` and a type of `feat`, `fix`, `docs`, `refactor`, `test` or `chore`. Example: `SakuraRainn/feat/installer-preflight`.

## 5. Do not

1. **No custody.** No Sulam server holds buyers' money or a key that can move revenue.
2. **No logs of buyers' traffic.** No code records source IPs, connection history, destinations, DNS queries or traffic content (G6), not even in debug logs. Xray and Hysteria run with access logs off.
3. **No telemetry.** Nothing phones home: no analytics, crash reporting or update pings to the authors.
4. **No fee to the authors in the split**, and no hidden recipient in it. An author may still earn as a Galeed judge that a seller names in their offers, like any other judge: the fee is quoted in Galeed, shown to the buyer before paying, and paid by Eravon to the judge, outside the split. An author may also run a guild that audits conformance, under the same rules as any guild: it says openly that an author runs it, publishes every result with its report's hash, failed ones included, and never makes a result depend on a shop naming it as judge.
5. **No other ways to pay:** no cards, exchanges, hosted wallets, email or social logins; USDC or USDT only in the MVP, one token per shop (G3, G4).
6. **No buyer addresses** in Sulam's own pages (G1).
7. **No claim beyond what can be checked.** No-logs is "claimed" or "attested", never a bare "no logs".
8. **No features built for crime:** no residential exit IPs, no inbound ports for hosting, no bulletproof hosting ([What Sulam can and cannot prevent](docs/proposal/operator-duties.md#what-sulam-can-and-cannot-prevent)).
9. **No outward actions without the user's yes:** no push, no publishing, no mainnet transactions, no deleting user data.
10. **No edits to sibling repositories** (Eravon, Galeed, Zikaron). Report what they need instead.
11. **No new dependency without a reason** stated in the commit, and never an unpinned or "latest" version.
12. **No personal details of the authors.** No real names, photos, locations, employers or personal accounts in the repository, docs, releases, release records or pages.
13. **No work in the main checkout.** Do not switch its branch, edit files in it or commit from it, except to merge with the user's yes.

## 6. Working with other agents

1. One writer per file at a time. Before editing a file another agent may be changing, check with it.
2. Every agent works in its own git worktree and branch, whether it was delegated or started by the user. The main checkout (`/home/sakurarainn/workspace/sulam`) stays on `main` and is used only to merge. A delegated task also gets a written spec.
3. Its result is reviewed against PROPOSAL and DESIGN before it is merged.

## 7. Lint rules

1. ast-grep checks the boundaries a machine can decide: `rules/` holds the rules, `rule-utils/` shared matchers, `rule-tests/` one test file per rule with valid and invalid code. `rules/check.sh` runs everything.
2. Before every commit that changes code or rules, run `rules/check.sh` in `nix develop`. It must pass.
3. **The ratchet.** When a refactor, a fix or a review finds a boundary broken, or a way around one, and a machine can decide it without false alarms, add a rule and its tests in the same branch. The message says why and ends with `Source: <short commit hash or #number>`.
4. A real exception is written down, never worked around: an entry in the rule's `ignores:` with `# Reason: <why>` on the same line, or for one place in a file, `// Reason: <why>` above `// ast-grep-ignore: <rule id>`. A suppression always names its rule, and never a `meta-` rule. If exceptions pile up, the rule is wrong: change it.
5. Do not remove or loosen a rule only to make the scan pass. Say in the commit why the boundary moved. A rule that guards a guarantee (G1–G10) also needs the user's yes.
6. Questions of design and taste stay in review. They do not become rules.
