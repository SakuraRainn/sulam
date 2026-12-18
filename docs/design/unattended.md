# Unattended install

English | [中文](unattended.zh.md)

Part of [DESIGN.md](../../DESIGN.md). Not built yet.

`sulam install --unattended` runs the install without a terminal, for a script or an agent that logs in over SSH. It asks nothing. Every answer comes from `sulam.toml` (`--config`).

## Root controls the shop

Whoever has root on the server controls the seller key: root can read the vault passcode (`/etc/sulam/control/eravon.pass`) and the recovery-words file below. An agent given root can therefore sign as the seller and move the vault's funds, whatever the installer does. Unattended mode only keeps the recovery words out of the agent's output. It does not protect the key from the agent.

The installer prints this before step 0, and step 11 prints it again. After the install, the owner should take root back: change the root password and remove the agent's SSH key.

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

Eravon 0.1.5 can make the words itself (`seller-vault-init --mnemonic-out`, `../eravon/crates/eravon-cli/src/home.rs` `words_asked`). Sulam doesn't use it: Eravon runs as the `sulam` user, so that file would belong to `sulam` and not root. One generator for both modes is also simpler.

## Funding is a clean stop

Step 5 checks the balances once. If they are short, it prints the seller address, what to send, and `sulam install --resume --unattended`, then exits with code 3. The payout key in step 6 stops the same way when it holds no ETH.

| Exit code | Meaning |
|---|---|
| 0 | done |
| 1 | failed; the message says why |
| 2 | wrong command line |
| 3 | waiting for the owner: send funds, then `--resume` |

## Not in unattended mode

- `sulam plan add` and `retire` still ask before each transaction, unless `confirm_transactions = false` ([Managing plans](plans.md)).
- `--adopt` is not supported unattended.
