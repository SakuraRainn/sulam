# sulam-split

The split contract ([Revenue split (G2)](../../docs/proposal/mechanisms.md#revenue-split-g2)): immutable, no owner, pays the upstream donation and the contributors; each recipient withdraws their own share. Its bytecode hash is recorded in Zikaron.

- `src/SulamSplit.sol`: the contract. The constructor takes the token (USDC or USDT), the maintainers with their shares, and the contributors with their shares, in basis points. The donation is at least 300 (3%); all shares sum to 10000.
- `distribute()`: anyone calls it; it credits each recipient its share of the new balance, rounded down. The remainder is carried to the next distribution.
- `withdraw(recipient)`: anyone calls it; it pays that recipient only. A frozen recipient blocks no one else.
- ETH is refused. ETH forced in and other tokens sent by mistake stay in the contract: no one can move them.
- `src/SulamSplitFactory.sol`: the factory ([Split factory](../../docs/design/split-factory.md)). `create(token, donationRecipients, donationShares, contributors, contributorShares)` deploys SulamSplit with these arguments by CREATE2, with the salt `keccak256` of the ABI-encoded arguments; `predict(…)` returns the address without creating anything. No owner, no storage, no payable function. A second `create` with the same arguments reverts `SplitExists`.

## Build and test

From the repository root:

```sh
nix develop -c bash -c 'cd contracts/split && forge build && forge test'
```

The tests compare the code with the checked-in files in `server/installer/assets` (`fs_permissions` in `foundry.toml` lets them read that folder only). Forge downloads solc 0.8.28 on the first build (checked against the published checksum). forge-std 1.16.2 is vendored in `vendor/forge-std`, copied from Galeed's base contracts.

## Code hash

Every split has the same runtime code, whatever its token and shares (no `immutable`). The settings in `foundry.toml` are pinned: solc 0.8.28, evm_version cancun, optimizer on with 200 runs, via_ir, no metadata hash.

```sh
nix develop -c bash -c 'cd contracts/split && cast keccak $(forge inspect SulamSplit deployedBytecode)'
```

Result: `0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab` (2453 bytes). On chain, `cast codehash <split>` gives the same value.

The code hash covers the runtime code only. A deployer could write other storage with different init code and still return this code, for example amounts already owed (`test_codeHash_doesNotProveStorage`). The getters `token()`, `donationRecipients()`, `contributors()` and `donationBps()` would still look right. So a checker proves the creation transaction: its input is exactly this creation code followed by the ABI-encoded constructor arguments, and it created the split. The constructor writes nothing owed (`test_constructor_writesOnlyTheSharesAndToken`), so a split proved this way starts clean. See [Proving a split](../../docs/design/split.md#proving-a-split).

### The factory

The factory is built with the same settings. Its runtime code embeds SulamSplit's creation code, byte for byte the checked-in `server/installer/assets/sulam-split.initcode.hex` (`test_splitCodeIsTheReleasedOne`).

```sh
nix develop -c bash -c 'cd contracts/split && cast keccak $(forge inspect SulamSplitFactory deployedBytecode)'
```

Result: `0x7a16526ed281cc49aae777b8bfd57f4c432239d885fef7c6625e9d2c295a3c0a` (5310 bytes). Its creation code (`server/installer/assets/sulam-split-factory.initcode.hex`, 5336 bytes) has the keccak `0xf9183948922e1f7152c1356a61c3bdd293ba21f10704ce6c127fc9bd8fe75c75`.

The factory is deployed through the deterministic CREATE2 deployer `0x4e59b44847b379578588920cA78FbF26c0B4956C` with the salt 0. Its address is then the same on every chain that has the deployer:

```sh
cast create2 --deployer 0x4e59b44847b379578588920cA78FbF26c0B4956C \
  --salt 0x0000000000000000000000000000000000000000000000000000000000000000 \
  --init-code-hash 0xf9183948922e1f7152c1356a61c3bdd293ba21f10704ce6c127fc9bd8fe75c75
```

Result: `0x779d8e7A67897cF81494f46B3BCaf34683274088`, in `server/installer/assets/sulam-split-factory.address` (`test_deployedThroughDeterministicDeployer`). A split the factory creates is at `keccak256(0xff ++ factory ++ keccak256(args) ++ keccak256(splitInitcode ++ args))`, where `args` is the ABI encoding of its token and shares, so the address alone proves its creation code and arguments, and so that it started with nothing owed ([Proving a split made by the factory](../../docs/design/split-factory.md#proving-a-split-made-by-the-factory)).

To deploy it on a chain (authors only), `deploy-factory.sh <rpc-url>` computes the address, reads whether the factory is already there with this code, and if not prints the `cast send --interactive` command that deploys it. It sends nothing and takes no key.
