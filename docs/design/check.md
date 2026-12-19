# sulam-check (`apps/check`)

English | [中文](check.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

- Static page, no server. Reads the chain directly from the browser.
- For any service: orders, refunds, payouts, donations, conformance level 1.
- A split counts as conformant only when its creation transaction is proved, not on its code hash and getters alone ([Proving a split](split.md#proving-a-split)).
- Hosted next to the wiki on github.io. Anyone can also run it locally.
- Shows each service's no-logs status as "claimed" (levels 1–2) or "attested" (level 3), never as a bare "no logs".
- Never shows buyer addresses: only orders, amounts and outcomes.
