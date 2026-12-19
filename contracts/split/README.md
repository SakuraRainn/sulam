# sulam-split

The split contract ([Revenue split (G2)](../../docs/proposal/mechanisms.md#revenue-split-g2)): immutable, no owner, pays the upstream donation and the contributors; each recipient withdraws their own share. Its bytecode hash is recorded in Zikaron.

- `src/SulamSplit.sol`: the contract. The constructor takes the token (USDC or USDT), the maintainers with their shares, and the contributors with their shares, in basis points. The donation is at least 300 (3%); all shares sum to 10000.
- `distribute()`: anyone calls it; it credits each recipient its share of the new balance, rounded down. The remainder is carried to the next distribution.
- `withdraw(recipient)`: anyone calls it; it pays that recipient only. A frozen recipient blocks no one else.
- ETH is refused. ETH forced in and other tokens sent by mistake stay in the contract: no one can move them.

## Build and test

From the repository root:

```sh
nix develop -c bash -c 'cd contracts/split && forge build && forge test'
```

Forge downloads solc 0.8.28 on the first build (checked against the published checksum). forge-std 1.16.2 is vendored in `vendor/forge-std`, copied from Galeed's base contracts.

## Code hash

Every split has the same runtime code, whatever its token and shares (no `immutable`). The settings in `foundry.toml` are pinned: solc 0.8.28, evm_version cancun, optimizer on with 200 runs, via_ir, no metadata hash.

```sh
nix develop -c bash -c 'cd contracts/split && cast keccak $(forge inspect SulamSplit deployedBytecode)'
```

Result: `0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab` (2453 bytes). On chain, `cast codehash <split>` gives the same value.

The code hash covers the runtime code only. A deployer could write other storage with different init code and still return this code, for example amounts already owed (`test_codeHash_doesNotProveStorage`). The getters `token()`, `donationRecipients()`, `contributors()` and `donationBps()` would still look right. So a checker proves the creation transaction: its input is exactly this creation code followed by the ABI-encoded constructor arguments, and it created the split. The constructor writes nothing owed (`test_constructor_writesOnlyTheSharesAndToken`), so a split proved this way starts clean. See [Proving a split](../../docs/design/split.md#proving-a-split).
