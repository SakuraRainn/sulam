# Managing plans

English | [中文](plans.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

An operator adds and retires plans with `sulam plan …`, run as root on the control server. The commands change `sulam.toml` and the published offers together, so the file, Eravon and the shop stay in step. Editing `sulam.toml` by hand and running the installer again still works, as before ([Setup flow](installer.md#setup-flow), step 9).

## Commands

- `sulam plan list`: each plan with its `id`, title, size, days and price; whether it is for sale, retired or revoked; its offer's expiry; how many orders for it are still running; and `needs_resign` when its offers name a judge's old document ([Judge check](eravon.md#judge-check)). Failing judges are listed after the plans. It also says when a plan waits to be signed again, and warns when no log service answers. Reads only.
- `sulam plan add --id <id> --title <text> --gb <n> --days <n> --price <amount> [--delivery-hours <n>] [--order-limit <n>]`: checks the plan as step 9 does (its order limit defaults to 50, 0 for none; a price low for the chain's gas is warned about and asked about, see [Gas per order](chains.md#gas-per-order)), publishes it as an Eravon product, reads its open window, adds a `[[plans]]` block at the end of `sulam.toml`, writes the control server's config and restarts the control server. The new plan is listed last in the shop.
- `sulam plan retire <id>`: takes the plan off the shop, revokes its Eravon offer (`seller-product-revoke`), and takes its block out of `sulam.toml`. Orders already paid for it are served until they end. Revoking stops new payments only: Eravon checks it when an order starts (v0.1.7 `base/eravon-standard/src/Eravon.sol`, `init`).

## Rules

- **Each transaction is asked for**, as in the installer: `plan add` sends one (publish) and `plan retire` sends one (revoke), each after a yes unless `[install] confirm_transactions = false`. Without the yes nothing changes.
- **The payout address is read back first.** Before `plan add` publishes, it checks that Eravon's payout address is still the split ([Payout address](split.md#payout-address)). If it is not, the command stops and asks and sends nothing.
- **One plan, one `id`, forever.** A published plan cannot change. `plan add` refuses an `id` that was ever published, also a retired one. To change a price, retire the old plan and add a new one.
- **The file is changed only in a way that can be checked.** `plan add` appends a block. `plan retire` removes the `[[plans]]` table whose `id` matches, from its header to the next table header. Comment lines right above the next table header stay: they describe that table. Each change is written to a new file first and read back: the plans it holds must be the old ones with exactly that plan added or removed, and nothing else may differ. Otherwise the file is left as it was and the command says which lines to change by hand. A copy of the old file is kept next to it (`sulam.toml.bak-YYYYMMDD-HHMMSS`, the time in UTC, readable by root only).
- **Safe to run again.** Each step is recorded in the install state. A run cut off after publishing finishes the file and the config on the next run, without publishing again. A retire cut off after the revoke finishes without revoking again. While a `sulam plan` command has not finished, `sulam install` refuses to run and says to run that command again.
- **The older single `[plan]`** is refused by both commands, with a note to rewrite it as `[[plans]]`. A file with no plan at all while plans are published (an earlier installer's default plan) is refused the same way, with the blocks to write. During the install, when step 9 has stopped on a file with no plan, `plan add` publishes the first plan and adds its block; `sulam install --resume` then goes on with step 10.
- **The last plan for sale** can be retired only with `--last`: the shop then shows no plans. Retiring the last plan writes `plans = []` at the top of `sulam.toml`, so the file says that no plan is for sale; `plan add` takes that line out.
- Retiring a plan whose offer has already expired skips the revoke and says so.

## Not in this step

- Renewing an offer that has expired.
- Yearly plans (installments).
- Changing a plan's order in the shop.
