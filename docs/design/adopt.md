# Two ways in

English | [中文](adopt.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

| | Newcomer | Existing provider |
|---|---|---|
| Starts with | A fresh server | Running nodes, a panel, paying customers |
| Install | `sulam install --role all`, or `control` + `node` | `sulam install --adopt` |
| Customers | All new, all through escrow | Existing ones migrated, new ones through escrow |

**Newcomer**

The setup flow in [Setup flow](installer.md#setup-flow), unchanged.

**Existing provider: `sulam install --adopt` (later phase)**

1. **Detect:** finds the existing panel and Xray / Hysteria setup. First supported panels: TBD (e.g. 3x-ui, Marzban, V2Board/Xboard).
2. **Adopt nodes:** takes over the existing Xray / Hysteria config instead of adding a second one, and applies the Sulam network defaults (port 25 blocked, connection caps). Shows every change before applying it, and can roll back.
3. **Import customers:** copies each customer's credential (UUID / password), remaining traffic and expiry. Their existing subscription links and app configs keep working; customers notice nothing.
4. **Drop what Sulam doesn't keep:** emails, passwords, IP logs and connection history are not imported ([Data retention](../proposal/operator-duties.md#data-retention)). The importer lists what it skipped.
5. **Link wallets:** each imported customer gets a claim link. They open it, connect a wallet, and from then on use the dashboard like any Sulam buyer. Until they claim, the operator reaches them the way they did before.
6. **Switch over:** the old panel can be stopped once the operator is satisfied. Until then, both can run side by side.

**Legacy subscriptions**

Imported customers did not pay through Eravon, so:

- they are marked **legacy** in the console and dashboard;
- they have no escrow and no 3-day refund (G5) for the time they already paid for;
- they are not counted anywhere public: not in the service's order stats and not in sulam-check;
- at their next renewal they buy a Sulam plan through Eravon, and from then on they are ordinary escrowed subscriptions.
