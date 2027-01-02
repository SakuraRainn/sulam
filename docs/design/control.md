# Control server (`server/control`)

English | [中文](control.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

One per service.

- Runs Eravon's seller seat (the `eravon` command line) with the operator's seller key: reads orders, checks returned receipts, opens cases.
- Return page: checks each return from Eravon (`seller-receipt-paste`, then the chain) before the order counts as paid. A return can be forged; only these checks count.
- Order watcher: also follows the operator's Eravon orders on chain, so a buyer who doesn't come back is still served.
- Screening queue and provisioning: creates credentials on nodes once an order is opened ([Control ↔ node protocol](protocol.md)).
- A rejected order is still watched, read only, until the chain shows it expired, revoked or cancelled; then it ends. The refund transaction is recorded when Eravon reports it: only when the seller's own send returned the money, not when the buyer took it back with Refund unopened order.
- An order whose offer was revoked before it opened can never open. With sending on, the server sends any money in it back to the buyer in full (`seller-watch --send true`), and the order ends once that refund is recorded. With nothing in it, it is watched until its opening window is over.
- An opened order whose judge never accepted the case in its offer window (`acceptOverdue`) is refunded in full with `seller-refund`; its credential is revoked at once. The order page says the judge did not take the case and that the full payment is being returned. Until the refund is sent, the operator queue shows the note `judge_not_accepted`.
- Node joins on mainnet: a node whose reported host resolves to one of the shop's addresses (its own `web_listen` address, or what the host of `public_url` resolves to) is refused with `403 same_address_as_shop`; the token stays unused. If a name cannot be resolved, the answer is `503 address_check_failed`. Sepolia allows a shared address. On mainnet every report checks this again; a node whose host now resolves to the shop's address is left out of subscriptions until it does not. A node's endpoints are checked at join and in every report, and its host is fixed at join ([Messages](protocol.md#messages)).
- Serves the buyer pages and their API. The web app behind wallet sign-in is not built yet ([Storage and access](#storage-and-access), [Web app](web.md)).
- `name` (optional): the service's name, shown in the header of the buyer pages. From `[server] name` in sulam.toml; one line of 1 to 60 characters. Absent: the pages show the host of `public_url`. The address where buyers get the Eravon app is fixed in the code (Eravon's releases page), not a setting.
- `import_apps` (optional): the apps the order page offers to add the subscription to, each with a button and a guide ([Web app](web.md), "Adding the subscription to an app"). Names: `clash`, `sing-box`, `v2rayng`, `hiddify`, `v2rayn`, `shadowrocket`. Absent: the apps tried in the real app, listed in the code. `[]`: none. An unknown name stops the config from loading. Set by hand for now, to try apps on a test server. The installer keeps it unchanged when it rewrites the config.
- Subscription endpoint: the URL proxy apps (Clash, sing-box, v2rayN) fetch configs from.
- Stores only what [Data retention](../proposal/operator-duties.md#data-retention) allows. The link between a buyer's wallet and their subscription is kept only until the subscription expires.

## Stopping

- On SIGTERM the server starts no new order step and no new `eravon` run. API requests that would start one answer "try again".
- The step that is running, and its `eravon` run, finish and are recorded. The server waits at most one run's timeout (`eravon.timeout_secs`) plus 15 seconds, then exits. A step cut short runs again at the next start; every step is safe to run again.
- The unit sends SIGTERM to the server only (`KillMode=mixed`), so the `eravon` run is not signalled. Its `TimeoutStopSec` is longer than the server's wait ([Setup flow](installer.md#setup-flow)).
- The log says only "stopping" and "stopped".
- The `eravon` runs happen in the seller-key helper ([Seller-key helper](#seller-key-helper)). It stops the same way: on SIGTERM it takes no new request, lets the run that is going finish, then exits. Its unit also uses `KillMode=mixed`.

## Admin commands

- The operator runs them as root: `sudo sulam-control queue`. `--config` defaults to `/etc/sulam/control/control.json`.
- The admin socket (`/var/lib/sulam/control/admin/control.sock`, 0600 in a 0700 folder) and the state belong to the `sulam` user. Run as root, an admin command (`queue`, `node …`, `send`, …) connects to the socket itself, as root may, and writes nothing. It prints the answer without control characters. `init` and `sanctions-fetch` write the state directory, so as root they start `sulam-control` again as `sulam`, with the same arguments and without root's groups; nothing in the state directory becomes root's. That run gets no terminal of root's: it starts a new session, its input is `/dev/null`, and its output comes back through pipes, without control characters. Its environment is cleared except `PATH` and `LANG`, with `HOME`, `USER` and `LOGNAME` set for `sulam`. Any other account gets one line: run it as root or as `sulam`.
- `serve`, `payout` and `eravon-helper` are not switched. Their units run `serve` as `sulam`, `payout` as `sulam-payout` and `eravon-helper` as `sulam-eravon`. Only the payout's unit gets the payout key, and only the helper's unit gets the vault passcode (`LoadCredential=`). Run as root, they refuse and name the unit to start (`systemctl start sulam-control.service`, `systemctl start sulam-payout.service`, `systemctl start sulam-eravon.service`).

## Storage and access

- State is one JSON file, `/var/lib/sulam/control/state.json` (0600), rewritten atomically after each change. It holds only what [Data retention](../proposal/operator-duties.md#data-retention) allows.
- The buyer's order key is kept until the subscription expires. The refund address is deleted once screening is done.
- The delivered subscription link is kept in a file until the subscription expires, for a quality dispute, then deleted. It is also deleted on a refund.
- Screening uses a local sanctions list file ([Sanctions list](#sanctions-list)). There is no blocking by region: it would need buyers' IP addresses, which G6 forbids keeping.
- The control server does not run `eravon` itself and holds no passcode. The seller-key helper runs `eravon <verb> --data … --now … --passcode-file …` for it ([Seller-key helper](#seller-key-helper), [How Sulam uses Eravon](eravon.md)).
- Sending (`--send true`) is off until installer step 10 turns it on ([Setup flow](installer.md#setup-flow)). The operator can turn it off again; orders that need a transaction then wait in the console.
- A buyer reaches their order with a checkout secret carried in the return address; only its SHA-256 is stored. Wallet sign-in is not built yet. It cannot be a plain "sign this message" login: Eravon's terms standard lets a party's key sign nothing outside the Eravon client (../eravon base/docs/eravon-terms-v1.md, the signing rules).
- The order page says that its link is a key: anyone who has it can see the subscription and refund the order. A refund pays only the buyer's own address. The page asks the buyer to keep the link private.
- A buyer whom Eravon does not bring back can paste the receipt on the order page (in the Eravon app: Orders, the order, **Copy receipt** on its Overview). The form posts to `/order/receipt` and runs the same checks as the return page and `POST /api/receipt`; a receipt whose order belongs to another checkout is refused. The form is shown only while no paid order is bound to the checkout.
- A return or a pasted receipt with several orders (`eravon_count` above 1, or a receipt that starts with `eravon-receipts:`) binds none and never reaches Eravon. It takes no paste slot and stores nothing. The return page says how to bind one; `POST /api/receipt` answers 400 `several_orders` ([Several orders in one payment](checkout.md#several-orders-in-one-payment)).
- A new checkout writes nothing. Its secret carries the plan and the time, sealed with a key only the control server holds (`checkout.key` in the state directory, 0600). The checkout is stored, by the secret's SHA-256, only once a receipt binds an order to it.
- An unbound checkout lasts for its plan's open window plus 1 day. The window is the one in the plan's published offer, which the installer records (3 days for a plan with the 2 days step 7 sets). For a plan whose window is not recorded, it lasts 3 days. Until then a receipt pasted for it is still accepted.
- At most 200 checkouts of one plan, and 1000 in all, can be bound to orders that still wait for payment. Past that, a new receipt gets "try again"; the buyer's payment stays in its escrow.

## Seller-key helper

The seller key is in Eravon's vault. Whoever can run `eravon` with the vault passcode can sign as the seller. The control server faces the internet, so it does not hold the passcode. A small helper does, and runs only what the control server needs.

- `sulam-control eravon-helper` runs as its own system user, `sulam-eravon` (group `sulam`), from `sulam-eravon.service`. Only this unit gets the vault passcode (`LoadCredential=`). It has no capabilities and the same hardening as the control server's unit.
- The Eravon data root is `/var/lib/sulam/eravon/eravon`, and `HOME` is `/var/lib/sulam/eravon`, where Eravon keeps its per-machine mark. Both belong to `sulam-eravon`, in a 0700 folder: the `sulam` user cannot read them.
- The helper listens on `/run/sulam-eravon/eravon.sock` (0660, group `sulam`, in a 0750 folder). It answers only root, its own user and `sulam`, checked with `SO_PEERCRED`.
- A request names one verb with its flags. The helper runs it only if the verb, every flag and every value's form are on its list, and adds `--data`, `--now` and `--passcode-file` itself. Anything else is refused and never reaches `eravon`. The list is the verbs the control server uses: `contract`, `seller-receipt-paste`, `seller-payways-set` (with no setting), `seller-watch`, `seller-order-list`, `seller-order-show`, `seller-advance`, `seller-claim`, `seller-refund`, `seller-confirm-bysig`, `seller-payout-show`, `seller-fund-check` (with `--token` only), `seller-candidate-list` and `seller-candidate-show`. No verb on it sends the vault's funds, sets the payout, publishes or revokes an offer, or shows the recovery words.
- For `seller-claim`, the helper writes the delivery file itself (one file, at most 4 KiB) in its own folder for the order. It deletes that folder when the control server deletes its own copy (at expiry, at a refund, or when the order ends). Two verbs of its own, `delivery-list` and `delivery-forget`, do this; they run no `eravon`. A folder whose order the control server no longer has is deleted on the next pass.
- For a refused request the log gives its verb and the reason (at most a flag's name), never a value.
- The installer runs its own `eravon` commands (steps 4 to 9, `sulam plan`, the hand-back) as `sulam-eravon` too, on the same data root.
- Each run of the helper takes the data root's writer lock, which the installer takes too, for its runs and for sequences that must not be split ([One writer per data root](eravon.md#one-writer-per-data-root)). While the installer holds it, the helper waits at most 30 seconds, then answers "busy" without running anything, and the control server tries the step again on the next pass.
- This limits what someone who takes over the control server can do with the key: run the order steps (deliver, refund, confirm), not take the vault's money. It does not protect against root, who can read the passcode ([Unattended install](unattended.md)).
- An install from before the helper is moved by `sulam install --resume` ([Setup flow](installer.md#setup-flow)).

## Limits

- Web port: at most 1024 connections at once; more are closed. A request's headers and its body must each arrive within 15 seconds. Bodies are at most 4 KiB, and at most 49 KiB on the two receipt routes (`/api/receipt`, `/order/receipt`).
- Management port: at most 512 connections at once. The client certificate is checked before any body is read; only a join, which has no certificate yet, may send up to 16 KiB without one.
- Receipt pastes run `seller-receipt-paste` and can come from anyone. At most 2 run at once, and one at a time per checkout. They are limited to a burst of 30, then one every 30 seconds; to 6 an hour per checkout; and receipts whose terms match no plan to 3 every 10 minutes. A paste gives way to order steps: it waits while an order step needs Eravon, and takes the order lock only to record its result. Over a limit, the answer is "try again".
- A watcher pass reads every opened order, and at most 20 orders that wait for payment, the longest unread first.
- The control unit raises its open file limit to 65536 (`LimitNOFILE`).
- Once a day, and at start, the server reads Eravon's **Open on payment** setting (`seller-payways-set` with no setting given, which answers the saved settings). Step 7 turns it off, so every paid order is screened before it opens. If it reads on, `queue` warns and receipt pastes are refused until it is off. If a paste shows an order open that the server never cleared (the answer's `state` is `deployed`: Eravon opened it on payment, before screening), `queue` warns and pastes for that plan are refused until the server restarts. The paste's `opens` is no such sign: it only says that Eravon ran with the seller key unlocked, and then every paste answers `opens: true`, also when nothing was sent. A product's own setting cannot be read through the command line; only such a paste shows it. The same read answers Eravon's **Re-sign and relist automatically**, which step 7 also turns off. `queue` shows it under `auto_relist` and warns while it is on.
- Once a day, and at start, the server checks the named judges and guilds through Eravon ([Judge check](eravon.md#judge-check)). `queue` shows the result under `judges`; a failing one is a warning and no plan is taken off sale.
- Once a day, and at start, the server reads what Eravon may draw from the seller key and what the key holds (`seller-fund-check`). `queue` shows both under `deposits`, and warns with the fix when either is below the largest deposit of a plan for sale. For a plan published before the installer recorded its deposit, only zero warns. A failed read is shown as `unread` and tried again.
- `queue` shows `log_services` ([Log services](eravon.md#log-services)). It is taken from reads the server makes anyway and holds no order or address.

## Refunds

- A refund counts as done only once the chain shows it and the money has left the order contract. A refund that was sent does not end the order.
- After the chain shows a refund, the server reads what the order contract still owes the buyer: `owed` at the refund address, which it reads back from the contract (`seatOf`). The address is used for that call only and kept nowhere (G1).
- Nothing owed: the order ends as refunded.
- Owed, because the push to the refund address failed: the order waits as `refund_owed`, its credential revoked, and shows in `queue`. The order page says the money waits in the order's escrow contract and that the buyer takes it back with **Take back** in the Eravon app. It is read again every 10 minutes and ends as refunded once nothing is owed. If what is owed cannot be read, the order waits the same way with the note `refund_unread`.
- A refund that was sent but is still not on chain after 10 minutes is noted `refund_stuck`, shown in `queue`, and sent again.

## Plans

- The control server knows every plan the installer published, by its `id`, with the terms hashes of its published versions.
- The shop page lists the plans for sale, in the order of `sulam.toml`.
- A plan leaves the shop 1 day before its published offer expires (the offer's `expiry`, which the installer records at step 9). The shop no longer lists it and makes no checkout for it. `queue` lists the plans for sale whose offer expires within 7 days (`expires_soon`) or has left the shop (`off_sale`). Orders already made keep their plan.
- A plan can have an order limit (`order_limit`, from its Eravon product). Orders that were opened, or that are paid and on their way to opening, count against it. As in Eravon, an order counts for good once opened. When the limit is reached, the shop shows the plan as **Sold out** and makes no checkout for it.
- A plan taken out of `sulam.toml` is kept as not for sale: the shop no longer lists it, but orders for it keep working until they end. Its Eravon offer stays live until it is revoked: `sulam plan retire` does both ([Managing plans](plans.md)). An order paid through it is still served.
- An order is matched to its plan by the terms hash in its receipt or on chain. An order whose terms match no plan waits for the operator (`approve <id> --plan <plan>`). It is screened all the same. Approving it screens it again with the plan set; a new flag keeps it waiting for the operator.

## Trial nodes

From [The refund window](../proposal/mechanisms.md#plans-delivery-and-refunds-g5) (G5). Built.

- **Marking.** Each node has a `trial` flag and a `region` text, both set by the operator: `sulam-control node add --name <label> [--trial] [--region <text>]`, and later `sulam-control node set <node_id> [--trial on|off] [--region <text>]`. `node list` shows both. The flag lives only in the control server's state; the node itself does not know it.
- **Which nodes a subscription lists.** For each request to `/sub/<token>`, the control server looks at the order's state:
  - The order is still refundable (delivered, waiting for confirmation, or in a dispute that has not been ruled): only trial nodes.
  - Any part of the payment has been released to the seller (the window passed, Keep and unlock, or a ruling that gives the seller any share): every node.
  - For a yearly plan sold as installments: every node once any installment has been released.

  If the operator has marked no trial node, every node is listed in all states, as today. If trial nodes exist but none is up, the subscription still lists only trial nodes, and the console warns the operator.
- **Credentials** are still created on every node, as today. Only the list changes. A buyer who does not know a node's address cannot use it. Keeping one credential everywhere means unlocking needs no change on any node.
- **The order page and the dashboard** show the same node list as the subscription. After the cap lifts, the order page says that more nodes are now available and asks the buyer to refresh the subscription in their app. Apps refresh on a timer, often every few hours to a day.
- **The shop page,** before payment, says: during the refund window the subscription uses trial nodes in <regions>, and after it, every node, in <regions>. The regions come from the nodes' `region` texts. A node with no region is counted but not named. With no trial nodes, the sentence is left out.
- **Nothing new is stored about the buyer.** The list is worked out from the order's state on each request; nothing records which buyer saw which node.
- **Released** means the order is `unlocked`. Every release ends there: the window passed (`completed`), Keep and unlock, or a ruling or settlement that gives the seller any share. A ruling that gives the seller nothing refunds the order and revokes the credential.
- Yearly plans in installments are not built. Each monthly order releases on its own.
- A removed node does not count as a trial node.
- The region is one line of at most 40 characters, with no control or Unicode format characters. `--region ""` clears it. `node set` needs `--trial on|off` or `--region`.
- With no node to list, each format stays a whole config and sends nothing unproxied: an empty base64 list; in sing-box one rule that rejects the TUN inbound; in Clash one group that is `REJECT`.
- `sulam-control queue` and `node list` show `trial_nodes`: how many are marked, how many are up, and a warning when none is up.
- The order page lists each node by the name the subscription gives it, and its region; never its address. The order JSON has `nodes` and `more_nodes`. The "more nodes" note shows whenever the order is unlocked and trial nodes are marked, because nothing records that the buyer saw it.
- On the shop page, regions are de-duplicated and sorted. Nodes with no region are counted: "and 2 other locations", or "in 1 unnamed location".

## Traffic to China

Buyers' apps send traffic for Chinese sites and addresses direct, not through a node. A Chinese service that sees a foreign server's IP using a Chinese account may flag that IP, and WeChat and Alipay add risk checks for logins from abroad. Sites in China are also faster direct.

- **Clash** (mihomo): before `MATCH,Proxy`, the rules `GEOSITE,cn,DIRECT` and `GEOIP,CN,DIRECT,no-resolve`. The app downloads its own geo data (mihomo's `geox-url`); the config does not name another source.
- **sing-box:** two remote rule sets, `geosite-cn` and `geoip-cn` (SagerNet's `sing-geosite` and `sing-geoip`, `rule-set` branch), downloaded through the proxy (`download_detour: proxy`), and a route rule that sends them to `direct`. Before it, a `sniff` rule action: a TUN connection carries only an address, so without sniffing no domain rule matches. `download_detour` is deprecated since sing-box 1.14.0 and removed in 1.16.0 (replacement `http_client`, 1.14.0+); the config must change before 1.16.
- **Base64 links** carry no rules. The app guides on the order page ([Web app](web.md)) tell buyers to turn on the app's own "bypass mainland China" setting.
- With no node to list, the configs stay as they are now: nothing leaves unproxied, and China traffic is refused like the rest.

## Disputes

- A buyer can open a dispute in the Eravon app while the order waits for confirmation. While it is open (`disputed`), the subscription keeps working under its cap. The order page says a dispute is open and offers neither Refund nor Keep and unlock; the server refuses both.
- Evidence is optional: a Galeed judge can rule without any (../galeed crates/app/src/verdict.rs, the pre-signing checks). The seller's delivery already commits the delivered file's manifest on chain. The server sends no other evidence in the MVP.
- A ruling closes the case and pays out in the same transaction. Once the case is closed (a `Closed` event in `seller-order-show`), the control server reads the outcome from the order contract itself: `stage()` returns `buyerBps`, the buyer's share of the price in basis points, for every ending (../eravon base/eravon-standard/src/Eravon.sol, `stage()`). It reads it through the RPC endpoints in its own config ([Sanctions list](#sanctions-list)); Eravon's command line does not report it, and `detail.fee.split` mixes the seller's share with its own deposit coming back. The seller's share is 10000 − `buyerBps`, and the credential follows it:
  - 0: the credential is revoked and the order ends as refunded, as after a seller refund ([Refunds](#refunds)).
  - The whole price: the cap lifts to the full plan, as after Keep and unlock.
  - Anything between: the cap becomes the same share of the plan's traffic, until the subscription expires. A seller paid 60% of the price leaves the buyer 60% of the traffic.
  If no endpoint answers, nothing changes and the next check tries again.
- A settlement the buyer signed (`settled`) is handled the same way. A judge who does not rule in time (`lapsed`) is only shown to the operator; what follows on chain is not checked yet.

## Transparency reports

- G10 asks for a report each quarter with six totals: complaints, suspensions, legal requests, requests for which data was handed over, appeals and reinstatements. `sulam-control report` keeps the counts and writes the text ([Operator duties](../proposal/operator-duties.md#handling-abuse)).
- The server counts a suspension or a reinstatement when it takes effect; asking twice counts once. It cannot know the other four, so the operator enters them with `report add` or `report set`, 0 included. A draft is refused while one is missing (`counts_not_entered`), so no report shows a 0 nobody entered.
- Quarters are calendar quarters in UTC. A draft is refused while its quarter runs (`quarter_not_over`), and for a quarter that ended before the server began counting (`quarter_not_counted`). For the quarter in which it began, the report says from which day.
- Only totals are stored, per quarter: no order, wallet, date or evidence.
- The same counts give the same bytes, in English or Chinese. The report goes to standard output and its SHA-256 to standard error.
- The command publishes and records nothing. The operator publishes the file and records its hash in Zikaron with an identity of the shop's.

## Sanctions list

- The list is the US Treasury's OFAC SDN list ([Sanctions screening](../proposal/operator-duties.md#sanctions-screening)). Each operator's server fetches it from the Treasury itself (`https://sanctionslistservice.ofac.treas.gov/api/PublicationPreview/exports/SDN.XML`), once a day, by a systemd timer. Nothing passes through the Sulam authors.
- From the file, every `0x` address in a "Digital Currency Address" entry is kept, whatever chain the entry names: an Ethereum-style address is the same on every EVM chain. The result is written as the local list file (one address a line), with the list's publish date, and replaces the old file only once it is complete.
- If a fetch fails, the last good list stays in use and the console warns the operator. If the list is older than 7 days, or there is none, every paid order waits in the console for the operator, as a match does.
- Screening checks three kinds of address against the list: the buyer's key and payout address from the receipt, and every wallet that sent the service's token to the order's budget address before screening. Eravon does not report senders ([How Sulam uses Eravon](eravon.md)), so the control server reads the token's `Transfer` logs to the budget address itself, through the RPC endpoints in its own config (set by the installer; Eravon does not share its endpoints). If no endpoint answers (`payer_unread`), the order waits in `queue` and is screened again every 5 minutes, until it clears or another flag appears. The operator can still decide by hand. A refund always goes to the payout address, never to the sender, so both sides are checked.
- `token`, `token_symbol`: the address and symbol of the token the service is paid in ([One token per install](chains.md#one-token-per-install)), written by the installer. Payer screening reads that token's `Transfer` logs; pages and payout logs show the symbol. The older key `usdc` is still read as `token`; both set to different addresses stops the config from loading. Without `token_symbol` the symbol is USDC.
- `approve` screens the order again and refuses a match (`sanctions_list_match`). An order once flagged as a match passes only if a full screening then finds nothing. The operator can still approve an order whose payers could not be read, or while the list is missing or old.
- A match is never opened and its delivery window lapses, which returns the money through the escrow. Whether a regime requires freezing and reporting instead is open, per operator ([Sanctions screening](../proposal/operator-duties.md#sanctions-screening)).
