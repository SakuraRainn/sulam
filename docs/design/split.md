# sulam-split (`contracts/split`)

English | [中文](split.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

- The split contract from [Revenue split (G2)](../proposal/mechanisms.md#revenue-split-g2): immutable, no owner.
- Pays the upstream donation and the contributors; each recipient withdraws their own share.
- Payout: `distribute()` and `withdraw(recipient)` may be called by anyone. Once a day a short run of the control server (`sulam-control payout`, its own timer) reads `undistributed()` and `totalOwed()`. At 50 of the service's token (USDC or USDT) or more (`[split] payout_threshold`) it calls `distribute()` and then `withdraw` for each recipient owed something; a run that was cut off finishes its withdrawals on the next run. A withdrawal that would fail, such as for a frozen recipient, is skipped and shown to the operator. The transactions come from a separate payout key that the installer creates. It is stored root-only, and only the payout run receives it; the long-running server, which faces the internet, never holds it. The payout runs as its own user, `sulam-payout` (group `sulam`, to read the control config), so the server's user cannot read the key's systemd credential or trace the run. Its lock and status files are in its own folder, `/var/lib/sulam/payout` (0750); the status file (0640) holds no key, and `sulam-control queue` reads it. `sulam install --resume` moves an older install's status file there. The key only ever holds ETH for gas: the contract pays only its fixed recipients, so this key cannot move revenue anywhere else. If the key lacks gas, the operator is warned and nothing is sent.
- Bytecode hash recorded in Zikaron.

## Payout address

- Step 6 makes the split the seller's Eravon payout address (`seller-payout-set`). Eravon uses the payout address for terms signed afterwards (Eravon v0.1.5 `CLI-SCHEMA.md`, `<seat>-payout-set`).
- On every later run of the installer, before any later step, it reads the payout address back (`seller-payout-show`). If it is not the split, or Eravon pays the seller key itself, the run stops and says what it found. It changes nothing: a changed payout address may mean the server was compromised, and the operator decides.
- The check is in `sulam_core::payout`. The control server makes the same check at start and once a day. If the payout address is not the split, `sulam-control queue` shows a loud warning under `payout_address`, and the shop makes no new checkout and takes no receipt paste (`payout_not_split`) until a later check reads the split again. Orders already made go on. A read that fails changes nothing and is tried again on the next pass.

## Proving a split

- The code hash covers the runtime code only. Other creation code can write storage and then return the same runtime code, for example with amounts already marked as owed. Every getter would still read as expected. So the code hash and the getters do not prove a split.
- A split is proved by the transaction that created it. That transaction must be a plain creation (no `to`) that succeeded. Its receipt must name the split as `contractAddress`, and the split's address must follow from its sender and nonce. Its input must be exactly sulam-split's creation code followed by the ABI-encoded constructor arguments, with nothing after them. The arguments must be the service's token and the listed shares.
- The constructor writes only the token, the shares and the recipient lists. It writes nothing owed, for any address (`test_constructor_writesOnlyTheSharesAndToken` in `contracts/split`). So a split proved this way starts with nothing owed.
- The installer does this check for a split the operator deployed (`split.address`, `split.tx`; [Setup flow](installer.md#setup-flow), step 6). sulam-check needs the same check before it calls a split conformant ([sulam-check](check.md)).
- A split created by the planned [split factory](split-factory.md) is proved from its CREATE2 address instead, with no transaction to find ([Proving a split made by the factory](split-factory.md#proving-a-split-made-by-the-factory)).

## Audit status

SulamSplit has not had an external audit. What was checked:

- Unit and fuzz tests (`contracts/split/test/SulamSplit.t.sol`): constructor checks, distribution, rounding and carry, withdrawal, frozen and blocked recipients, tokens that return nothing or false, reentrancy, ETH refusal, other tokens, and the code hash.
- Invariant tests (`contracts/split/test/SulamSplit.invariants.t.sol`): random recipient sets of 2 to 32, random shares, a donation of at least 300 bps, and random sequences of payments, distributions, withdrawals, freezes, reentrant calls, ETH and other tokens. After every call they check that no money is created or lost, what is owed adds up, rounding loses less than one unit per recipient and keeps it for the next distribution, a frozen recipient blocks no one, a withdrawal pays only its recipient, and the recipients, shares, donation and code hash never change. 128 runs of 64 calls each run in the release check.
- Static analysis with Slither 0.11.6 (`contracts/split/analyze.sh`). It found six results: three false positives, one intended low-level call, and two suggestions to use `immutable`, rejected because they would change the code hash. The verdicts are in the script.

Not covered: a token that takes a fee on transfer. USDT can turn one on; its fee is 0 today. These checks cover only the behaviour listed. They do not replace an audit.
