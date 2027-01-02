# Split factory (`contracts/split`)

English | [中文](split-factory.zh.md)

Part of [DESIGN.md](../../DESIGN.md). Status: the factory is built and tested (`contracts/split/src/SulamSplitFactory.sol`); deployed at `0x779d8e7A67897cF81494f46B3BCaf34683274088` on Base, OP Mainnet, Ethereum mainnet and Sepolia, as the 0.1.0 release notes say ([The first mainnet release](first-mainnet-release.md#the-split-factory)). It has had no external audit.

## Why

Each shop needs its own split, because the shares differ per shop ([sulam-split](split.md)). Before the factory, the operator deployed it: a checkout of the repository, Nix or Foundry, a compile that must give the released bytes, and a key with ETH (installer step 6). In the first test from the wiki this was the hardest step, and on a 1 GB server the compile ran out of memory.

The factory turns this into one ordinary transaction: "create my split with these shares". It changes how a split is made and proved, not what a split does. SulamSplit's code and code hash stay the same.

## What the factory is

- `SulamSplitFactory`, one per chain, in `contracts/split`. No owner, no admin, no upgrade. It holds no money and receives none.
- One function: `create(token, donations, donationShares, contributors, contributorShares)`. It deploys SulamSplit's released creation code with these arguments by CREATE2, with the salt `keccak256` of the ABI-encoded arguments, and emits `SplitCreated(split, token, salt)`. Anyone may call it.
- The same arguments always give the same address. A second `create` with them reverts, because the address is taken. `predict(…)` returns the address without creating anything.
- SulamSplit's constructor rules apply unchanged: a call with bad shares reverts. The constructor does not read its caller, so a split made by the factory is the same as one deployed directly.
- The factory is deployed through the standard CREATE2 deployer (`0x4e59b44847b379578588920cA78FbF26c0B4956C`, present on Ethereum mainnet, Base, OP Mainnet and Sepolia), with a fixed salt, so it has the same address on every chain. The same shares on the same token address then give the same split address everywhere. The release records this one address.
- Its address, from its creation code alone, is `0x779d8e7A67897cF81494f46B3BCaf34683274088` (`contracts/split/README.md`, "The factory").

## Who deploys what

- **The authors** deploy the factory once per chain, when a release that contains it is published. They pay the gas and get no control over it. Its creation code, address and code hash are in the release manifest, recorded in Zikaron, and compiled into the installer and sulam-check.
- **The operator** makes one `create` call from any wallet with a little ETH. The easiest way is the [split page](#the-split-page) on sulamproject.org, which the installer links to with the shop's arguments filled in. The explorer's "Write contract" page for the factory and `cast send` do the same. It is never the seller key: Eravon has no command that sends a contract call with it ([What Sulam needs from Eravon](eravon.md#what-sulam-needs-from-eravon), item 5).

## Proving a split made by the factory

A CREATE2 address follows from the deployer, the salt and the hash of the creation code with its arguments. So:

1. Read the split's token and shares with its getters (`token()`, `donationRecipients()`, `contributors()`).
2. ABI-encode them as constructor arguments, in the order the getters return them.
3. Compute the CREATE2 address from the recorded factory, the salt (`keccak256` of those arguments) and `keccak256` of SulamSplit's released creation code followed by the arguments.
4. It must equal the split's address, and the code at that address must have the released code hash.

If they match, the split was created by the factory from exactly that code and those arguments, and so it started with nothing owed, as [Proving a split](split.md#proving-a-split) requires. No transaction needs to be found. The installer and sulam-check also accept a split proved the old way (a plain creation transaction), so splits made before the factory stay valid.

## The split page

`sulamproject.org/split/` (and `/split/zh/`), built and published with the rest of the [site](site.md).

- **What it does:** it shows one split before it is created, then asks the operator's wallet to send the `create` call. The installer prints a link to it whose `#` part carries the chain, the token and the shares. The part after `#` never reaches the server. The operator can also type them in.
- **The link:** `#v=1&chain=<chain id>&token=<address>&d=<address>:<bps>,…&c=<address>:<bps>,…`. `d` lists the donation recipients, `c` the co-owners (may be left out), in the order of SulamSplit's constructor arguments. The format is in `apps/split/src/core/fragment.ts`.
- **What it shows:** the chain, the token (USDC or USDT, by its known address), each recipient with its share, marked donation or co-owner, and the donation total, which must be at least 3%. It also shows the address the split will have (computed from the recorded factory, as in [Proving a split made by the factory](#proving-a-split-made-by-the-factory)), and whether a split is already there.
- **Checks before it offers to send:** the shares add up to 10000 and the donation is at least 300 bps. The wallet is on the right chain; if not, it asks the wallet to switch. The code at the factory's address has the recorded code hash. Off Sepolia, every donation recipient is a maintainer the release lists for that chain; on Sepolia another address only gets a warning (sulam-check's L1.2 will fail). If any check fails, it says which and sends nothing.
- **Sending:** through the browser wallet (EIP-1193, such as MetaMask or Rabby). The wallet shows the call and the gas, and the operator confirms there. The page never asks for a private key or recovery words, and holds no key.
- **After:** it shows the transaction and, once mined, the split's address and that its code hash is the released one. The installer finds the split by itself.
- **Nothing else:** no account, no analytics, no script or font from another site. It reads the chain only through the wallet, or a public RPC URL the operator types in. Off Sepolia it uses the recorded releases built into the page (`apps/check/src/core/recorded.ts`) and does not read their anchor; without one, it sends nothing.
- The page cannot make a wrong split pass: the installer and sulam-check prove every split from the chain, whatever sent the call.

## Installer step 6

1. From `sulam.toml` (the `--config` file) it encodes the five arguments, computes the split's address with CREATE2, and checks it on the chain: the factory's code has the recorded hash, and `predict` gives the same address. If not, it stops: wrong factory or wrong chain.
2. If a split is already at that address and is proved as above, it records it and sends nothing.
3. Otherwise it prints a link to the split page with the shop's arguments, the factory's address and the five arguments for the explorer's "Write contract" page, and a `cast send` command that does the same. Then it checks the address every 5 seconds until the split is there. Ctrl-C stops the wait; `--resume` waits again. An unattended install does not wait: it prints the same and stops with exit code 3. The operator does not type back an address or a transaction hash.
4. A factory split needs no `split.address` or `split.tx`. `split.address` with `split.tx` stays accepted for a split deployed directly. `split.address` alone is accepted if it is proved as a factory split. A split already recorded is not checked again.

## Not changed

- SulamSplit: code, code hash, rules, payout (`distribute`, `withdraw`).
- Where money goes: from Eravon into the shop's own split, then to each recipient. The factory is never on this path.

## Costs

- The factory's deployment: about 1.2 million gas, once per chain, by the authors. Creating a split through it: about 0.86 million gas with 1 donation recipient and 1 contributor, 1.17 million with 2 and 4 (measured on a local anvil; more on Sepolia since its Glamsterdam upgrade).

## Open

- The factory goes into the external audit scope with SulamSplit. Its tests (`contracts/split/test/SulamSplitFactory.t.sol`, and the invariant tests, which create every second split through it) cover the CREATE2 address against the checked-in creation code, `predict`, a second `create` reverting, SulamSplit's errors passing through, one code hash for every split, no ETH, and its address through the deterministic deployer.
- The split page's tests are in `apps/split/test`: the link's format, the share checks, the address against cast, a wrong chain or factory refused, the `create` calldata, the build. On anvil they run `predict`, `create` and the proof end to end.
- Which explorers verify the factory's source on each chain.
- Later, if Eravon adds a command that sends a contract call with the seller key, the installer makes the `create` call itself and step 6 needs nothing from the operator.
