# The first mainnet release

English | [中文](first-mainnet-release.zh.md)

Part of [DESIGN.md](../../DESIGN.md). The steps that happen once, for 0.1.0, around the usual [release workflow](release.md#release-workflow).

0.1.0 was published on 2027-01-02 (UTC), and its record is in `apps/check/src/core/recorded.ts`. The first small run on Base is not done yet. Steps marked **owner** need SakuraRainn: a key, a transaction with real money, or something published. Each transaction needs its own yes.

## Before the release commit

1. **Release identity (owner).** In the Zikaron desktop, make a new identity used only for Sulam releases, on Ethereum mainnet, in the Recorder role ([Who signs](release.md#who-signs)). Write its recovery words on paper. Do not reuse the Sepolia test root. Give the repository only the public root address.
2. **Gas (owner).** Send the identity a little ETH on Ethereum mainnet for about three transactions: its home chain with the GitHub account, and the record. Use the figure the desktop shows.
3. **GitHub link (owner).** In the desktop, open the home chain on Ethereum mainnet and bind the GitHub account `SakuraRainn`. Put the marker `zikaron:0x<root>` on that GitHub profile. The marker in this repository's README goes into the release commit. Then read it back:

   ```sh
   zikaron face-table --root 0x<root> --endpoint 1=<mainnet RPC>
   ```

4. **Pin the root.** In lower case, in the release commit:
   - `RELEASE_ROOT` and `RELEASE_KEYS` in `server/installer/src/download/record.rs`, and the test that expects them empty;
   - `RELEASE_KEYS` in `apps/check/src/core/recorded.ts`;
   - the marker in `README.md` and `README.zh.md`.
5. **Version and network.** The workspace version in `Cargo.toml` becomes `0.1.0`. The installer's default network becomes `base` (`server/installer/src/main.rs`), with its help text and manual.

## The split factory

Its address is the same on every chain: `0x779d8e7A67897cF81494f46B3BCaf34683274088`. For each of Base, OP Mainnet and Ethereum mainnet:

1. Read whether it is there. This sends nothing:

   ```sh
   nix develop -c contracts/split/deploy-factory.sh <RPC of the chain>
   ```

2. **Deploy (owner).** Run the `cast send` command it prints, from a wallet that holds only the gas. The wallet gets no control over the factory. About 1.22 million gas.
3. Run the script again. It must say that the factory is deployed with the checked-in runtime code.
4. Verify the source on the chain's block explorer.

Read on 2026-12-31: the CREATE2 deployer is on all three chains and the factory on none. The 0.1.0 release notes say that it is now on all three.

A chain without the factory still works: the operator deploys the split by hand. The factory can come first or last, but the site must not call a chain ready before step 3 passes there.

## The release

Follow the [release workflow](release.md#release-workflow) for `v0.1.0`. What differs from the Sepolia rehearsals:

- The record is made by the new root on Ethereum mainnet, and `release/verify-record.sh` runs with `--network mainnet` and must say `COMPLETE`. Anchors count after 64 blocks, about 13 minutes.
- The release notes follow the form Eravon and Galeed use: what is new, how to update, and what was not tested.
- The kit also goes into `apps/wiki/public/zikaron/sulam-releases.zkit`: off Sepolia, the installer reads it from the site.

## After publishing

1. **sulam-check.** Print the release's entry and add it to `RECORDED` in `apps/check/src/core/recorded.ts`:

   ```sh
   nix develop -c cargo run -p sulam-release -- check-record \
     --manifest sulam-release-0.1.0.toml --defaults defaults-0.1.0.toml \
     --entry 0x<entry id of the manifest> --by 0x<root> --block <block of the anchoring transaction>
   ```

   The split page uses the same entry: without it, it creates no split on a mainnet chain.

   Set `START_CHAIN` in `apps/check/src/core/chains.ts` to `base`.
2. **Site.** Update `apps/wiki/src/lib/release.ts`, the mainnet install page, the texts that say "planned for 0.1.0", and the main page's status. Keep the notice "Not open for trial yet" until the owner lifts it.
3. **First small run on Base (owner).** It comes after publishing: off Sepolia the installer takes only published, recorded files. Use a new shop, a plan of a few USDC and an `order_limit` of a few orders. Run one order to a refund, one to Keep and unlock, and one through the daily payout. Then run sulam-check: level 1 must be met on Base.
4. If the run finds a fault that touches money or privacy, withdraw the release ([Withdrawing or replacing a release](release.md#withdrawing-or-replacing-a-release)).

## What the owner decides

- When each transaction is sent, and from which wallet.
- Decided on 2027-01-02: 0.1.0 is published without an external audit. As with Eravon and Galeed, the site and the release notes do not mention audits.
- Whether a dispute and a daily payout are run again on Sepolia with the release's own files before publishing.
- The texts for operators and the level-2 checklist, which no lawyer or guild has reviewed.
- When the notice "Not open for trial yet" goes.
