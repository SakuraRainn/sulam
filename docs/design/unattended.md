# Unattended install

English | [中文](unattended.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

`sulam install --unattended` runs the install without a terminal, for a script or an agent that logs in over SSH. It asks nothing. Every answer comes from `sulam.toml` (`--config`).

## Root controls the shop

Whoever has root on the server controls the seller key: root can read the vault passcode (`/etc/sulam/control/eravon.pass`) and the recovery-words file below. An agent given root can therefore sign as the seller and move the vault's funds, whatever the installer does. Unattended mode only keeps the recovery words out of the agent's output. It does not protect the key from the agent.

The installer prints this before step 0, and step 11 prints it again. After the install, the owner runs the [Hand-back](#hand-back).

## Answers come from the file

- Before step 0, the installer checks `sulam.toml` against every step the role runs and lists every missing answer at once, then stops. Nothing is changed.
- The answers it needs: `acme.accept_terms = true`, `[[split.contributors]]`, `[[judges]]`, `[control] rpc_urls`, and `install.confirm_transactions = false`. `eravon.upgrade` is needed only on a server with an older seller home.
- `[[judges]]` stays needed after step 8: every run applies the file's list ([A changed judges list](installer.md#a-changed-judges-list)). An empty one is refused, as a shop keeps at least one judge or guild.
- `accept_terms` and `confirm_transactions = false` are the owner's own yes. The installer records them as given in the file, as it does today. It never sets them itself.
- `--unattended` with a terminal is allowed. It still asks nothing.

## Recovery words to a root-only file

Step 4 makes the 12 words as it does now (`crate::secret`). In unattended mode it does not show them. It writes them, with the seller address, to `/root/sulam-recovery-words.txt` (root:root 0600, created new; an existing file stops the step). Then it runs `seller-vault-init` as before.

- Only the path is printed, never the words.
- The words are not asked back. Nobody has seen them yet.
- While the file exists, step 11 and every later run say so and ask the owner to copy the words to paper and delete the file. The owner reads it in their own SSH session, not through the agent, or the words reach the agent's output after all.
- A rerun finds the vault and makes no new words, as today.
- The hand-back replaces these words; the file only matters if the hand-back is never run.

Eravon 0.1.5 can make the words itself (`seller-vault-init --mnemonic-out`, `../eravon/crates/eravon-cli/src/home.rs` `words_asked`). Sulam doesn't use it: Eravon runs as the `sulam` user, so that file would belong to `sulam` and not root. One generator for both modes is also simpler.

## Funding is a clean stop

Step 5 checks the balances once. If they are short, it prints the seller address, what to send, and `sulam install --resume --unattended`, then exits with code 3. The payout key in step 6 stops the same way when it holds no ETH. Step 6 also stops this way while the split is not created yet.

| Exit code | Meaning |
|---|---|
| 0 | done |
| 1 | failed; the message says why |
| 2 | wrong command line |
| 3 | waiting for the owner: send funds, then `--resume` |

## Hand-back

An unattended install ends closed: step 10 leaves sending off, and the shop says it is not open yet. It opens only after the owner runs the hand-back, because until then the agent has had root, and with it the seller key.

`sudo sulam hand-back`, run by the owner in their own SSH session on a terminal (it refuses `--unattended` and a session without a terminal):

1. **Take root back.** It lists the SSH keys in root's and the install user's `authorized_keys` and asks which to remove. Then it asks the owner to set a new root password with `passwd`. It never reads or prints a password.
2. **Make the new seller key.** `eravon seller-vault-rotate --continue false` makes the new key and sends nothing. The new 12 words are shown once, on the terminal only, and three are asked back, as in step 4.
3. **Move the token to the new key.** Eravon refuses to rotate while the seller key holds any token (`E_V_ROTATE_HELD`), and the seller key holds the token for deposits. After a yes, it sends the whole token balance to the new key (`seller-wallet-send --token … --to <new> --to-again <new>`). The ETH stays, to pay for the rotation.
4. **Rotate.** It shows what `seller-vault-rotate` lists, then after a yes sends it (`--send true`). The rotation hands the seller's record to the new key on the succession book, and registers each running order and published offer for the new key. Offers are not signed again, so they keep their terms, their payout address and their links. If the vault is a separate address, it is told to accept the new key (`acceptFunding`). No offer is revoked: `--revoke` is not given.
5. **Move the ETH.** `seller-wallet-former-move` moves what the old address still holds to the new key.
6. **Set the payout again.** A key made by rotation pays out to itself, so `seller-payout-set` sets the split as the new key's payout address, for the offers signed from now on.
7. **New vault passcode.** It makes a new passcode, changes it with `eravon seller-vault-passcode`, and replaces `/etc/sulam/control/eravon.pass`. The old words and `/root/sulam-recovery-words.txt` are now worthless; it deletes the file.
8. **Open the shop.** It writes the new seller address into the control server's config, turns sending on and restarts the control server.

Each step is recorded in the install state, so a cut-off run continues where it stopped. Hand-back can also be run after a terminal install, for an owner who wants a fresh key.

### Plans are published at hand-back

An unattended install publishes no plan. Step 9 records that publishing waits for the hand-back and says so: "Plans are published at hand-back, under the new key." Step 10 writes the control config with no plan for sale, and the shop says it is not open yet. `sulam plan add` and `retire` refuse until the hand-back is done. If `sulam.toml` lists no plan, step 9 also says so in one line, without asking: Sulam has no default plan, and the hand-back stops at this step until `[[plans]]` is added.

The hand-back publishes the plans of `sulam.toml` under the new key, as its last step before the shop opens: after the rotation, the token and ETH move, the payout, the passcode and the vault allowance. Before the first publish it reads the payout address back and stops, publishing nothing, if it is not the split ([Payout address](split.md#payout-address)). A price that is low for the chain's gas is warned about and asked about first, as in step 9 ([Gas per order](chains.md#gas-per-order)), and each plan gets its order limit as in step 9. Each publish is asked for on the terminal, like every other hand-back transaction, and is recorded in the state at once, so a rerun does not publish it again. Then the control config is written with the plans for sale, and the shop opens.

So no offer that can take payment is ever signed by the key the agent had. A terminal install is unchanged: step 9 publishes the plans.

The rotation is a race: until it is done, whoever holds the old key can rotate it to a key of their own (`../galeed` v0.1.4 `GaleedSuccessionBook.sol`, `declare` and `accede`), and nothing can undo that. So the owner should run hand-back as soon as the install ends. If the agent rotates first, the shop is lost; the installer cannot prevent that, only say it.

Sources: `../eravon` v0.1.5 CLI-SCHEMA.md:1187 (`vault-rotate`, which answers the new words as `phrase`), :1172 (`vault-passcode`), :1188 (`payout-set`), :1250 (`wallet-former-move`); `crates/eravon-cli/src/vaultverbs/rotate.rs` (`held_gate`, `hand_on` REGISTER, `fund_new`, and the test `an_identity_made_by_rotating_without_keeping_takes_the_seller_key_as_payout`); `seller-wallet-send` :1249.

### To check on Sepolia before building

Read from Eravon 0.1.5's source, not yet seen on chain:
- Published offers are registered for the new key, not signed again, so plan links stay the same.
- A separate vault accepts the new key. With the seller key as its own vault (the installer's setup), step 3 moves the token instead.

Still open:
- What a rotation costs. The source counts at most 2 transactions for each running order, offer and amount owed, plus 2 for a separate vault.
- How an open judge case goes on after the rotation. The listing counts cases; no rule was found that blocks the rotation for one.
- Whether the shop's Buy button keeps working with the offers it recorded at step 9 once they are registered for the new key.
- Whether `--continue false` gives the new words in its answer, or only the later `--send true` run does (`phrase` is listed there). Step 2 depends on it.

The check should run on a fresh Sepolia install, not the test shop: a rotation cannot be undone.

## Where the build differs

The steps above were written before the build. The installer differs where Eravon 0.1.5 needs it (`server/installer/src/handback.rs`):

1. Hand-back rotates with `seller-vault-rotate --continue true --leave-coins true --send true`. `--continue false` with `--send true` makes a separate identity and hands nothing on; without `--send true` it makes no key.
2. The new words come in the rotation's answer only in the run that made the key; otherwise the hand-back reads them with `seller-vault-phrase --address <new>`.
3. The new key is known only after the rotation, so the token moves after it with `seller-wallet-former-move` (token, then ETH). Steps 3 and 5 above become one step.
4. The passcode change uses the file forms `--new-passcode-file` and `--again-file`.
5. An unattended install records the install user from `SUDO_USER`; the hand-back lists that user's SSH keys and root's.
6. The control server is stopped during the hand-back's Eravon steps and started again at the end.
7. The control config gets a `not_open` key. It holds no seller address: the control server signs with Eravon's current key.
8. The unattended precheck also asks for `split.donations`. `eravon.upgrade` is left to step 1.
9. The payout key's ETH is read with `eth_getBalance`.
10. After the new passcode and before the plans are published, the hand-back lets Eravon draw deposits from the new key: `seller-fund-setup --address <new>` with `[vault] allowance`, as install step 7 does. An allowance belongs to the key that gave it, and the rotation gives none to the new key. It is asked for on the terminal and recorded; if it is there already, nothing is sent. A hand-back begun or finished under 0.0.3, which lacked this step, does it when `sudo sulam hand-back` runs again.
11. The rotation takes the plans' offers down. Before the shop opens, the hand-back signs each plan again under the new key, with the same id. If no judge is ready, the shop opens with that plan off sale. The old key's allowance is taken back only when no paid order needs it. A buyer who signed before the rotation and pays after it, within the offer's window, gets a full refund.

## Not in unattended mode

- `sulam plan add` and `retire` still ask before each transaction, unless `confirm_transactions = false` ([Managing plans](plans.md)). After an unattended install they refuse until the hand-back is done.
- `--adopt` is not supported unattended.
