# Unattended install

English | [中文](unattended.zh.md)

Part of [DESIGN.md](../../DESIGN.md). Not built yet.

`sulam install --unattended` runs the install without a terminal, for a script or an agent that logs in over SSH. It asks nothing. Every answer comes from `sulam.toml` (`--config`).

## Root controls the shop

Whoever has root on the server controls the seller key: root can read the vault passcode (`/etc/sulam/control/eravon.pass`) and the recovery-words file below. An agent given root can therefore sign as the seller and move the vault's funds, whatever the installer does. Unattended mode only keeps the recovery words out of the agent's output. It does not protect the key from the agent.

The installer prints this before step 0, and step 11 prints it again. After the install, the owner runs the [Hand-back](#hand-back).

## Answers come from the file

- Before step 0, the installer checks `sulam.toml` against every step the role runs and lists every missing answer at once, then stops. Nothing is changed.
- The answers it needs: `acme.accept_terms = true`, `[[split.contributors]]`, `[[judges]]`, `[control] rpc_urls`, and `install.confirm_transactions = false`. `eravon.upgrade` is needed only on a server with an older seller home.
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

Step 5 checks the balances once. If they are short, it prints the seller address, what to send, and `sulam install --resume --unattended`, then exits with code 3. The payout key in step 6 stops the same way when it holds no ETH.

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
2. **Rotate the seller key.** It shows what `eravon seller-vault-rotate` lists: the old and new address, the transactions, and any orders, offers or deposits that move. After a yes, it sends the rotation (`seller-vault-rotate --send true`) and shows the new 12 words once, on the terminal only, asking three of them back as step 4 does. The old words and `/root/sulam-recovery-words.txt` are then worthless; it deletes the file.
3. **New vault passcode.** It makes a new passcode and changes it with `eravon seller-vault-passcode`, then replaces `/etc/sulam/control/eravon.pass`.
4. **Put the new key in place.** It moves what the old address still holds to the new key (`seller-wallet-former-move`), sets the split as the new key's payout address (`seller-payout-set`), and writes the new seller address into the control server's config.
5. **Open the shop.** It turns sending on and restarts the control server.

Each step is recorded in the install state, so a cut-off run continues where it stopped. Hand-back can also be run after a terminal install, for an owner who wants a fresh key.

The rotation is a race: until it is done, whoever holds the old key can rotate it to a key of their own (`../galeed` v0.1.4 `GaleedSuccessionBook.sol`, `declare` and `accede`), and nothing can undo that. So the owner should run hand-back as soon as the install ends. If the agent rotates first, the shop is lost; the installer cannot prevent that, only say it.

Sources: `../eravon` v0.1.5 CLI-SCHEMA.md:1187 (`vault-rotate`, which answers the new words as `phrase`), :1172 (`vault-passcode`), :1188 (`payout-set`), :1250 (`wallet-former-move`).

### To check on Sepolia before building

- What rotation does to published offers and their payout address: whether the plans must be published again under the new key, which would change their links.
- Whether the vault allowance (`seller-fund-setup`) and payways settings carry over to the new key.
- What rotation costs in gas, and how it treats an open order or judge case.

## Not in unattended mode

- `sulam plan add` and `retire` still ask before each transaction, unless `confirm_transactions = false` ([Managing plans](plans.md)).
- `--adopt` is not supported unattended.
