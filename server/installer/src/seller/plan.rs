//! Step 9: the plans (docs/design/installer.md, "Setup flow";
//! docs/proposal/mechanisms.md, "Plans, delivery and refunds (G5)").
//!
//! Each plan of sulam.toml (`Config::plans`), in file order, is published
//! once. A plan already published with the same settings is skipped. A
//! published plan cannot change: if its settings in the file differ from
//! what was published, the step stops, before anything is sent, and asks
//! for a new id. Every other plan goes through 1 and 2 with its own yes,
//! and is recorded as soon as it is published.
//!
//! 1. Writes an Eravon product draft and saves it with
//!    `seller-product-new --draft-file <file> --chain <id>` (CLI-SCHEMA.md §5,
//!    as `seller-product-save`: answers `id`, `missing`, `fees`, `link`,
//!    `termsHash`; signs nothing). The id is recorded with the plan's
//!    settings, so a rerun does not make a second product (unless the
//!    settings changed before it was posted).
//! 2. Shows the plan and asks yes or no, then
//!    `seller-product-publish --id <id> --send true`: terms, signed offers,
//!    and the listing posted on the chain's board (answers `link`,
//!    `termsHash`, `sent`, `why`, `postedTx`).
//! 3. Reads the published offer's open window and records it with the
//!    plan: `buyer-open --link <link> --chain <id> --table <file>`
//!    (CLI-SCHEMA.md §5 `buyer-open`: reads the listing posted on the board
//!    and answers `openWindow`, `termsHash` among the offer facts). Each
//!    order's open-by time is `min(expiry, signing + openWindow)` of the
//!    offer the buyer signed (../eravon/crates/eravon-cli/src/shared.rs
//!    `open_by_at`), not the seller's current setting: step 7's
//!    `seller-payways-set --open-window` reaches only offers published after
//!    it, and the terms take the product's own window, else the home's
//!    (../eravon/crates/eravon-goods/src/opening.rs `of`). The control
//!    server keeps a plan's unbound checkouts for this window plus a day.
//!    `buyer-open` stores the listing in its data root when that root has
//!    a buyer key or it is given `--address`
//!    (../eravon/crates/eravon-cli/src/buyer/order.rs `open`; with neither
//!    it only reads, `storedWhy`). So it never runs on the seller's data
//!    root: each read gets a fresh, empty data root of its own, a 0700
//!    folder in the step's 0700 folder, owned by `sulam` and removed when
//!    the read ends, also on an error. No passcode, no `--address`. An
//!    empty root has no key, so the verb finds no registry there and takes
//!    the read-only branch (../eravon/crates/eravon-vault/src/accounts.rs
//!    `active`, register.rs `read`: the registry is per data root). With
//!    no key it has no nodes of its own either, so it gets those
//!    `seller-chain-list` lists for the chain, in
//!    an endpoint table file (`eravon.chain.endpoints/1`,
//!    ../eravon/crates/eravon-chain/src/table.rs `Table::open`) in the
//!    step's 0700 folder: a node URL may carry an access key, and a file
//!    keeps it off the command line. A plan published by an earlier
//!    installer, or whose read failed, is read on the next run. A read that
//!    fails stops the step for a plan in sulam.toml; for a plan taken out
//!    of it, the step says so and goes on. On a root with no key,
//!    `buyer-open` answers an expired offer like any other (order.rs
//!    `open`: `open_by_at`, which refuses one, runs only for a root with a
//!    buyer key). So the step judges expiry itself, as `open_by_at` does:
//!    the offer has expired when its `expiry` is at or before the `--now`
//!    given to that read. The window is recorded either way, since orders
//!    paid before the expiry keep it; for an expired offer the step also
//!    says in one line that no new order can be paid for the plan, and
//!    goes on.
//!
//! The draft file's form is `Draft::open` in
//! ../eravon/crates/eravon-goods/src/draft.rs (`v` = `eravon.goods.draft/1`;
//! every field a string). The windows are days plus hours (`t1`, `t1h`;
//! hours at most 23; ../eravon/crates/eravon-goods/src/goods/judge.rs
//! `secs_of`): `t1` is the delivery window and `t2` the confirmation window
//! (../eravon/crates/eravon-goods/src/terms.rs, `deliveryWindow`,
//! `confirmWindow`). The price is in the install's token (`--token`, USDC
//! or USDT), in whole tokens. `token` is that token's address: Eravon takes
//! a hex20 address as it is, or resolves a symbol through its token table
//! for the chain (v0.1.5 crates/eravon-goods/src/draft.rs:411-426
//! `token_address`, `fold_token`; `Draft::open` folds the cell at 387), so
//! the address leaves nothing to resolve. `seller-product-live` answers the
//! folded, lowercase address (v0.1.5
//! crates/eravon-cli/src/seller/goods.rs:640). The refund levels (`ladder`, buyer's share in %)
//! can only be set through the draft file; Eravon's template is 0% and 100%
//! (../eravon/crates/eravon-literals/src/constants.rs
//! `REFUND_LADDER_TEMPLATE`).
//!
//! Sulam sets no plan or price: a sulam.toml that lists no plan at all
//! (neither `[[plans]]` nor `[plan]`) stops the step before anything is
//! read or sent, and the error says how to add one. `plans = []` is a shop
//! with no plan for sale, said on purpose.
//!
//! A price that is low for the chain's gas (`super::gas`) is warned about
//! before the plan's yes, with its own yes to keep it; never refused.
//!
//! Each plan's order limit (`order_limit`, default 50) goes into the draft
//! as Eravon's `limitOrders` and `maxOrders` (v0.1.5
//! crates/eravon-goods/src/draft.rs:87-90, 366-372: a bool and a whole
//! number). Eravon opens that many orders for the product, on every chain
//! and version, then takes it off sale (v0.1.5 docs/manual.en.md:214;
//! `seller-watch --send true`, CLI-SCHEMA.md:1288 `takenDown`). The limit
//! is kept on the seller's machine, not in the terms, so it is not part of
//! a published plan's settings: when the file asks for another limit for
//! a published plan, the step reads what is left (`seller-product-show
//! --id`: `ordersLeft {n, state}`, state `left` on sale, `revoked` taken
//! down; CLI-SCHEMA.md:1302) and sets the new one with
//! `seller-product-left --id <product> --orders-left <limit - taken>`
//! (CLI-SCHEMA.md:1303: at once, no new publish, no transaction). A plan
//! published without a limit, or a limit turned off, is not changed: the
//! step says so.
//!
//! Yearly plans as 12 installments (mechanisms.md, "Plans") are not set up
//! here.

use serde_json::{Value, json};

use crate::config::{Plan, TOKEN_DECIMALS, units};
use crate::eravon::{Fail, str_of};
use crate::install::Ctx;
use crate::secret::SecretFile;
use crate::state::{Draft, PlanSettings, PublishedPlan, limit_change};

use super::{Session, chain, confirm_send, gas, nodes_of, open, said};

/// The confirmation (refund) window: 3 days (G5).
pub(crate) const CONFIRM_DAYS: u32 = 3;

/// The most a buyer can buy in one payment (`--max-count`, since Eravon
/// 0.1.6): one, because a Sulam checkout takes one order
/// (docs/design/checkout.md#several-orders-in-one-payment). It is kept on
/// the seller's machine and rides on the links Eravon gives out, not in the
/// signed terms, so the shop's own pay link says it too, and a receipt with
/// several orders is still refused.
pub(super) const MAX_COUNT: &str = "1";

/// Refund levels: the buyer's share at each level a judge can rule. 0% and
/// 100% are G5 (mechanisms.md, "Refund levels: 0% … 100%"); the steps in
/// between let a judge rule on a partly delivered plan.
pub(crate) const LADDER: [(&str, &str); 5] = [
    ("No refund", "0"),
    ("Refund 25%", "25"),
    ("Refund 50%", "50"),
    ("Refund 75%", "75"),
    ("Full refund", "100"),
];

pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    // Unattended (docs/design/unattended.md#hand-back): no offer that can
    // take payment is signed by the key whoever ran the install had. The
    // hand-back publishes the plans under the new key.
    if ctx.state.unattended {
        ctx.state.seller.plans_wait = true;
        ctx.save()?;
        sulam_core::outln!("  Plans are published at hand-back, under the new key.");
        if !ctx.config.lists_plans() {
            // Said now, never asked: the hand-back stops on it.
            sulam_core::outln!(
                "  sulam.toml lists no plan yet (Sulam has no default plan): add [[plans]] \
                 before the hand-back."
            );
        }
        return Ok(());
    }
    publish_plans(ctx, false, INSTALL_AGAIN)
}

/// The plans of `sulam hand-back` (its step 8): those of sulam.toml not
/// published yet, each after its own yes on the terminal, whatever
/// `install.confirm_transactions` says. Each is recorded as soon as it is
/// published, so a rerun does not publish it again.
pub(crate) fn publish_at_hand_back(ctx: &mut Ctx, again: &str) -> Result<(), String> {
    publish_plans(ctx, true, again)?;
    ctx.state.seller.plans_wait = false;
    ctx.save()
}

/// Step 9's work: `always_ask` asks on the terminal before each publish
/// (the hand-back); else [`confirm_send`] decides. A file that lists no
/// plan stops it first: Sulam has no default plan.
fn publish_plans(ctx: &mut Ctx, always_ask: bool, again: &str) -> Result<(), String> {
    if !ctx.config.lists_plans() {
        return Err(no_plans(ctx, again));
    }
    let plans = ctx.config.plans();
    // A record migrated from a state before [[plans]] took its settings
    // from sulam.toml: compare them with Eravon's product first.
    if ctx.state.seller.plans.iter().any(|p| p.from_file) {
        let s = open(ctx)?;
        check_migrated(ctx, &s)?;
    }
    // A published plan cannot change. Checked for every plan before
    // anything is drafted or sent.
    for p in &plans {
        if let Some(done) = ctx.state.seller.published(&p.id)
            && !done.settings.same_as(p)
        {
            return Err(changed(
                p,
                &done.settings.plan(&p.id),
                ctx.state.token().symbol(),
            ));
        }
    }
    super::resign::sign_again(ctx, always_ask, again)?;
    // Order limits asked for a published plan: changed, or said why not.
    // Not for one that still waits: its product may read as taken down.
    let mut limits = None;
    for p in &plans {
        let Some(rec) = ctx.state.seller.published(&p.id).cloned() else {
            continue;
        };
        if ctx.state.stale(&rec) {
            continue;
        }
        if let Some(n) = limit_change(&rec, p) {
            if limits.is_none() {
                limits = Some(open(ctx)?);
            }
            if let Some(s) = &limits {
                set_limit(ctx, s, &rec, n)?;
            }
        } else if !rec.revoked && rec.settings.limit() != p.order_limit {
            sulam_core::outln!(
                "  Plan {}: published {}; sulam.toml's order_limit = {} is not applied. A \
                 limit is turned on or off only for a plan not published yet: give it a \
                 new id for that.",
                p.id,
                limit_words(rec.settings.limit()),
                p.order_limit
            );
        }
    }
    // Its secret folder is the one the next session makes.
    drop(limits);
    let new: Vec<_> = plans
        .iter()
        .filter(|p| ctx.state.seller.published(&p.id).is_none())
        .collect();
    let unread = ctx
        .state
        .seller
        .plans
        .iter()
        .any(|p| p.open_window_secs.is_none() && !ctx.state.stale(p));
    if new.is_empty() && !unread {
        sulam_core::outln!("  Every plan in sulam.toml is published already.");
        return Ok(());
    }
    let s = open(ctx)?;
    let mut windows = Windows::default();
    if unread {
        read_windows(ctx, &s, &mut windows)?;
    }
    if new.is_empty() {
        sulam_core::outln!("  Every plan in sulam.toml is published already.");
        return Ok(());
    }
    sulam_core::outln!("  Yearly plans (12 monthly installments) are not set up by the installer.");
    for p in new {
        if always_ask {
            show(ctx, p, None);
            warn_price(ctx, p, again)?;
            if !ctx
                .term
                .yes(&format!("Publish plan {} on the chain?", p.id))
            {
                return Err(format!(
                    "nothing sent: you said no to: Publish plan {}. {again} asks again.",
                    p.id
                ));
            }
        }
        publish(ctx, &s, &mut windows, p, always_ask, again)?;
    }
    Ok(())
}

/// What a step says to run again after a refusal it can recover from.
const INSTALL_AGAIN: &str = "`sulam install --resume`";

/// The step's error for a sulam.toml that lists no plan: Sulam has no
/// default plan or price. A plan an earlier installer published (its
/// default plan) is written out with the settings it was published with.
fn no_plans(ctx: &Ctx, again: &str) -> String {
    let file = ctx
        .state
        .config
        .as_ref()
        .map_or_else(|| "sulam.toml".into(), |p| p.display().to_string());
    let symbol = ctx.state.token().symbol();
    let mut m = format!(
        "{file} lists no plan. Sulam sets no plan or price for you: add your own. Add a \
         [[plans]] block to {file}, then run {again}:\n\n\
         [[plans]]\n\
         id = \"p1\"           # a-z, 0-9 and -, used once\n\
         title = \"…\"         # what buyers see\n\
         gb = …              # traffic, in GB\n\
         days = …\n\
         price = \"…\"         # in {symbol}\n\
         order_limit = 50    # Eravon opens this many orders, then takes it off sale\n"
    );
    // `sulam plan add` works during the install, not before the hand-back.
    if again == INSTALL_AGAIN {
        m.push_str(
            "\nOr run `sulam plan add --id <id> --title <text> --gb <n> --days <n> --price \
             <amount>`, which publishes the plan and adds its block; then \
             `sulam install --resume` goes on.",
        );
    }
    m.push_str(&format!(
        "\nTo sell nothing for now, write `plans = []` at the top of {file}."
    ));
    let earlier: Vec<_> = ctx
        .state
        .seller
        .plans
        .iter()
        .filter(|r| !r.revoked)
        .collect();
    if !earlier.is_empty() {
        m.push_str(
            "\nAn earlier run published these plans. To keep selling them, write them out \
             with the settings they were published with:\n",
        );
        for r in earlier {
            m.push('\n');
            m.push_str(&crate::plans::edit::block(&r.settings.plan(&r.id)));
        }
    }
    m
}

/// "with no order limit", "with an order limit of 50".
fn limit_words(n: u64) -> String {
    match n {
        0 => "with no order limit".into(),
        n => format!("with an order limit of {n}"),
    }
}

/// Sets the published plan `rec`'s order limit to `limit` orders in all,
/// counting those it has taken: `seller-product-left` takes the orders
/// left. A plan Eravon has taken off sale is recorded as revoked; a limit
/// at or below the orders taken stops the step.
fn set_limit(ctx: &mut Ctx, s: &Session, rec: &PublishedPlan, limit: u64) -> Result<(), String> {
    // What is left, read and then set, as one sequence (Seat::hold).
    let _held = s.hold()?;
    let shown = s
        .call("seller-product-show", &[("--id", &rec.product)])
        .map_err(|e| said("seller-product-show", &e))?;
    let left = &shown["ordersLeft"];
    let (n, state) = (left["n"].as_u64(), left["state"].as_str());
    let i = ctx
        .state
        .seller
        .plans
        .iter()
        .position(|p| p.id == rec.id)
        .ok_or_else(|| format!("plan {} is not published", rec.id))?;
    match (state, n) {
        (Some("revoked"), _) => {
            sulam_core::outln!(
                "  Plan {}: Eravon has taken it off sale (its order limit was reached, or \
                 it was revoked), so its limit stays. To sell it again, add it under a new \
                 id.",
                rec.id
            );
            ctx.state.seller.plans[i].revoked = true;
            ctx.state.seller.offers_ended(crate::eravon::now());
            ctx.save()
        }
        (Some("left"), Some(n)) => {
            let taken = rec.settings.limit().saturating_sub(n);
            if limit <= taken {
                return Err(format!(
                    "plan {} has taken {taken} orders of its limit of {}; order_limit = \
                     {limit} would leave none. Set order_limit above {taken}, or retire the \
                     plan with `sulam plan retire {}`.",
                    rec.id,
                    rec.settings.limit(),
                    rec.id
                ));
            }
            let orders_left = (limit - taken).to_string();
            let out = s
                .call(
                    "seller-product-left",
                    &[("--id", &rec.product), ("--orders-left", &orders_left)],
                )
                .map_err(|e| said("seller-product-left", &e))?;
            let cap = out.get("maxOrders").and_then(Value::as_u64);
            if cap != Some(limit) {
                return Err(format!(
                    "seller-product-left: plan {}'s limit reads {}, not {limit}",
                    rec.id,
                    cap.map_or_else(|| "nothing".into(), |c| c.to_string())
                ));
            }
            ctx.state.seller.plans[i].settings.order_limit = Some(limit);
            ctx.save()?;
            sulam_core::outln!(
                "  Plan {}: order limit {limit} ({taken} taken, {orders_left} left).",
                rec.id
            );
            Ok(())
        }
        _ => Err(format!(
            "seller-product-show: no orders left read for plan {} (product {}): {left}",
            rec.id, rec.product
        )),
    }
}

/// Warns when plan `p`'s price is low for the chain's gas, and asks
/// whether to keep it (`again`: the command to run after changing it).
/// Without a terminal, or with `confirm_transactions = false`, it only
/// warns: a price is never refused.
pub(crate) fn warn_price(ctx: &mut Ctx, p: &Plan, again: &str) -> Result<(), String> {
    let lines = gas::warning(ctx.state.network(), ctx.state.token().symbol(), p);
    if lines.is_empty() {
        return Ok(());
    }
    for l in &lines {
        sulam_core::outln!("  {l}");
    }
    if !ctx.config.install.confirm_transactions || !ctx.term.interactive() {
        return Ok(());
    }
    if ctx.term.yes(&format!("Keep this price for plan {}?", p.id)) {
        Ok(())
    } else {
        Err(format!(
            "nothing sent: you chose to change plan {}'s price. Set another price, then \
             run {again}.",
            p.id
        ))
    }
}

/// Reads the open window of each published plan that has none recorded,
/// and records it at once. A read that fails stops the step for a plan in
/// sulam.toml; for a plan taken out of it, the step says so and goes on.
fn read_windows(ctx: &mut Ctx, s: &Session, windows: &mut Windows) -> Result<(), String> {
    let in_file: Vec<String> = ctx.config.plans().into_iter().map(|p| p.id).collect();
    for i in 0..ctx.state.seller.plans.len() {
        let rec = ctx.state.seller.plans[i].clone();
        if rec.open_window_secs.is_some() || ctx.state.stale(&rec) {
            continue;
        }
        match read_window(ctx, s, windows, &rec.id) {
            Ok(found) => {
                sulam_core::outln!(
                    "  Plan {}: its published offer's open window is {}.",
                    rec.id,
                    span(found.window)
                );
                if found.expired {
                    expired_note(&rec.id);
                }
            }
            Err(e) if in_file.contains(&rec.id) => {
                return Err(format!(
                    "plan {}: cannot read the open window of its published offer: {e}",
                    rec.id
                ));
            }
            Err(e) => sulam_core::outln!(
                "  Plan {} (not for sale): its open window was not read ({e}); the control \
                 server keeps its checkouts for step 7's window plus a day.",
                rec.id
            ),
        }
    }
    Ok(())
}

/// Reads the published plan `id`'s offer and records its open window and
/// expiry at once.
pub(crate) fn read_window(
    ctx: &mut Ctx,
    s: &Session,
    windows: &mut Windows,
    id: &str,
) -> Result<Found, String> {
    let i = ctx
        .state
        .seller
        .plans
        .iter()
        .position(|p| p.id == id)
        .ok_or_else(|| format!("plan {id} is not published"))?;
    let rec = ctx.state.seller.plans[i].clone();
    let found = windows.read(ctx, s, &rec)?;
    ctx.state.seller.plans[i].open_window_secs = Some(found.window);
    ctx.state.seller.plans[i].expiry = Some(found.expiry);
    ctx.save()?;
    Ok(found)
}

/// The one-line note for an offer whose expiry has passed.
fn expired_note(id: &str) {
    sulam_core::outln!("  Plan {id}: its offer has expired, so no new order can be paid for it.");
}

/// A published offer, as [`Windows::offer`] read it.
pub(super) struct Offer {
    pub link: String,
    pub terms_hash: String,
    pub found: Found,
}

/// What a read of a published offer found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Found {
    /// The offer's open window, in seconds.
    pub window: u64,
    /// The offer's `expiry`, seconds since the Unix epoch.
    pub expiry: u64,
    /// Its `expiry` is at or before the `--now` the read was given.
    pub expired: bool,
}

/// Reads published offers with `buyer-open`, through the nodes Eravon's
/// home lists for the chain, written once per step into an endpoint table
/// file.
#[derive(Default)]
pub(crate) struct Windows {
    table: Option<SecretFile>,
}

impl Windows {
    /// The open window of `rec`'s published offer, and whether the offer
    /// has expired.
    fn read(&mut self, ctx: &Ctx, s: &Session, rec: &PublishedPlan) -> Result<Found, String> {
        let (out, now) = self.open(ctx, s, &rec.link)?;
        found_in(&out, &rec.terms_hash, now)
    }

    /// The offer `link` leads to, whatever its terms.
    pub(super) fn offer(&mut self, ctx: &Ctx, s: &Session, link: &str) -> Result<Offer, String> {
        let (out, now) = self.open(ctx, s, link)?;
        let terms_hash = str_of(&out, "termsHash").to_string();
        if terms_hash.is_empty() {
            return Err("buyer-open: no termsHash in its answer".into());
        }
        Ok(Offer {
            link: link.into(),
            found: found_in(&out, &terms_hash, now)?,
            terms_hash,
        })
    }

    /// What `buyer-open` answers for `link`, and the `--now` it was given.
    fn open(&mut self, ctx: &Ctx, s: &Session, link: &str) -> Result<(Value, u64), String> {
        if link.is_empty() {
            return Err("no payment link recorded".into());
        }
        if self.table.is_none() {
            self.table = Some(table(ctx, s)?);
        }
        let path = self
            .table
            .as_ref()
            .map(|t| t.path().to_string_lossy().into_owned())
            .unwrap_or_default();
        let chain = chain(ctx);
        // A fresh, empty data root, never the seller's; removed when this
        // returns, whatever the outcome. No passcode, no `--address`.
        let scratch = s.dir.scratch("open-root")?;
        let now = crate::eravon::now();
        let out = s
            .seat
            .with_data(scratch.path().to_path_buf())
            .call_at(
                "buyer-open",
                &[("--link", link), ("--chain", &chain), ("--table", &path)],
                None,
                now,
            )
            .map_err(|e| said("buyer-open", &e))?;
        Ok((out, now))
    }
}

/// The endpoint table file for `buyer-open`: the nodes `seller-chain-list`
/// lists for the install's chain.
pub(crate) fn table(ctx: &Ctx, s: &Session) -> Result<SecretFile, String> {
    let network = ctx.state.network();
    let listed = s
        .call("seller-chain-list", &[])
        .map_err(|e| said("seller-chain-list", &e))?;
    let nodes = nodes_of(&listed, network.chain_id());
    if nodes.is_empty() {
        return Err(format!(
            "Eravon's home lists no node for {} (seller-chain-list)",
            network.name()
        ));
    }
    s.dir
        .write("endpoints.json", &endpoint_table(&nodes).to_string())
}

/// An endpoint table file's content
/// (../eravon/crates/eravon-chain/src/table.rs `V_TABLE`, `Table::open`).
fn endpoint_table(nodes: &[String]) -> Value {
    json!({"v": "eravon.chain.endpoints/1", "endpoints": nodes})
}

/// `openWindow` and `expiry` of a `buyer-open` answer, after checking that
/// the posted listing is the one published (`termsHash`). Eravon takes an
/// open window of 1 second to `u32::MAX`
/// (../eravon/crates/eravon-payways/src/ways.rs `open_window`). The offer
/// has expired when `expiry <= now`, `now` being the `--now` the read was
/// given: then `min(expiry, now + openWindow) <= now`, which
/// ../eravon/crates/eravon-cli/src/shared.rs `open_by_at` refuses.
fn found_in(out: &Value, terms_hash: &str, now: u64) -> Result<Found, String> {
    let window = window_of(out, terms_hash)?;
    let expiry = match out.get("expiry").and_then(Value::as_u64) {
        Some(e) if e >= 1 => e,
        _ => return Err("buyer-open: no expiry of 1 or more seconds in its answer".into()),
    };
    Ok(Found {
        window,
        expiry,
        expired: expiry <= now,
    })
}

/// `openWindow` of a `buyer-open` answer, after checking that the posted
/// listing is the one published (`termsHash`).
fn window_of(out: &Value, terms_hash: &str) -> Result<u64, String> {
    let got = str_of(out, "termsHash");
    if !got.eq_ignore_ascii_case(terms_hash) {
        return Err(format!(
            "buyer-open: the link's terms hash {got:?} is not the one published ({terms_hash})"
        ));
    }
    match out.get("openWindow").and_then(Value::as_u64) {
        Some(w) if (1..=u64::from(u32::MAX)).contains(&w) => Ok(w),
        _ => Err(format!(
            "buyer-open: no openWindow of 1 to {} seconds in its answer",
            u32::MAX
        )),
    }
}

/// A window in days and hours, as the operator reads it.
pub(crate) fn span(secs: u64) -> String {
    let (d, h, rest) = (secs / 86_400, secs % 86_400 / 3_600, secs % 3_600);
    match (d, h, rest) {
        (d, 0, 0) => format!("{d} days ({secs} s)"),
        _ => format!("{d} d {h} h ({secs} s)"),
    }
}

/// Compares each migrated record with its product as Eravon stored it
/// when it was published (`seller-product-live --id`: reads the product's
/// live draft from the seat's own store; sends nothing,
/// ../eravon/CLI-SCHEMA.md §5). The title, price and delivery window are
/// fields there; the GB and days are read from the description step 9
/// writes (`draft`). A match clears the flag; a mismatch stops the step.
fn check_migrated(ctx: &mut Ctx, s: &Session) -> Result<(), String> {
    for i in 0..ctx.state.seller.plans.len() {
        let rec = ctx.state.seller.plans[i].clone();
        if !rec.from_file {
            continue;
        }
        let live = s
            .call("seller-product-live", &[("--id", &rec.product)])
            .map_err(|e| said("seller-product-live", &e))?;
        let p = rec.settings.plan(&rec.id);
        let token = ctx.state.token();
        let address = token.address(ctx.state.network());
        if !live_matches(&live, &p, address) {
            return Err(format!(
                "plan {:?} was recorded by an earlier installer without its settings, and \
                 sulam.toml's settings for it ({}) do not match Eravon's product {}: name \
                 {}, price {} in token {}, delivery window {} d {} h, description {}. Set \
                 plan {:?} in sulam.toml to what was published, then run again; a change \
                 needs a new id.",
                rec.id,
                shown(&p, token.symbol()),
                rec.product,
                live["name"],
                str_of(&live, "price"),
                str_of(&live, "token"),
                str_of(&live, "t1"),
                str_of(&live, "t1h"),
                live["description"],
                rec.id
            ));
        }
        ctx.state.seller.plans[i].from_file = false;
        ctx.save()?;
    }
    Ok(())
}

/// Whether Eravon's stored product (`seller-product-live`) has `p`'s
/// settings, as `draft` writes them, in the install's token at `token`.
/// Eravon answers the token as a lowercase address (an older draft's
/// "USDC" folded through its token table).
fn live_matches(live: &Value, p: &Plan, token: &str) -> bool {
    let num = |k: &str| -> Option<u32> {
        match str_of(live, k) {
            "" => Some(0),
            t => t.parse().ok(),
        }
    };
    let amount = |t: &str| units(t, TOKEN_DECIMALS).ok();
    let hours = match (num("t1"), num("t1h"), num("t1m")) {
        (Some(d), Some(h), Some(0)) => d.checked_mul(24).and_then(|x| x.checked_add(h)),
        _ => None,
    };
    let head = format!("Sulam: {} GB of traffic over {} days", p.gb, p.days);
    let description = str_of(live, "description");
    let sized = description
        .strip_prefix(&head)
        .is_some_and(|rest| rest.starts_with(' ') || rest.starts_with(','));
    str_of(live, "name") == p.title
        && str_of(live, "token").eq_ignore_ascii_case(token)
        && amount(str_of(live, "price")).is_some()
        && amount(str_of(live, "price")) == amount(&p.price)
        && hours == Some(p.delivery_hours)
        && sized
}

/// The step's error for a published plan whose settings changed.
fn changed(now: &Plan, published: &Plan, symbol: &str) -> String {
    format!(
        "plan {:?} was published as {}; sulam.toml now has {}. A published plan \
         cannot change: give the changed plan a new id in sulam.toml. Taken out of \
         the file, the old plan stays known to the control server, not for sale.",
        now.id,
        shown(published, symbol),
        shown(now, symbol)
    )
}

pub(crate) fn shown(p: &Plan, symbol: &str) -> String {
    format!(
        "\"{}\", {} GB, {} days, {} {symbol}, delivery within {} h",
        p.title, p.gb, p.days, p.price, p.delivery_hours
    )
}

/// Drafts (once), shows, asks and publishes one plan, then records it at
/// once, so a failure on a later plan does not publish this one again.
/// `asked`: the caller has shown the plan and had its yes already
/// (`sulam plan add`). `again` is the command that tries again after a
/// refusal.
pub(crate) fn publish(
    ctx: &mut Ctx,
    s: &Session,
    windows: &mut Windows,
    p: &Plan,
    asked: bool,
    again: &str,
) -> Result<(), String> {
    let settings = PlanSettings::of(p);
    // With the yes given already, the whole publish is one sequence
    // (Seat::hold); else from the yes on.
    let mut held = if asked { Some(s.hold()?) } else { None };
    // A product saved by an earlier run is used again, unless the plan's
    // settings changed since: then it is drafted afresh.
    let saved = ctx
        .state
        .seller
        .drafts
        .get(&p.id)
        .filter(|d| d.settings.same_draft_as(p))
        .map(|d| d.product.clone());
    let id = match saved {
        Some(id) => id,
        None => {
            let id = save(ctx, s, p)?;
            ctx.state.seller.drafts.insert(
                p.id.clone(),
                Draft {
                    product: id.clone(),
                    settings: settings.clone(),
                },
            );
            ctx.save()?;
            id
        }
    };

    if !asked {
        show(ctx, p, Some(&id));
        warn_price(ctx, p, again)?;
        confirm_send(ctx, &format!("Publish plan {} on the chain", p.id))?;
    }
    if held.is_none() {
        held = Some(s.hold()?);
    }

    // Eravon 0.1.5 refuses a piece that was not posted (a cell missing, a
    // pre-sign failed, the company's refusal), by that reason, and keeps
    // its draft (v0.1.5 CLI-SCHEMA.md:1300 `seller-product-publish`;
    // crates/eravon-cli/src/seller/goods.rs `unsent`). The step stops with
    // the reason; the draft stays recorded, so the next run publishes it.
    let out = s
        .call(
            "seller-product-publish",
            &[
                ("--id", &id),
                ("--max-count", MAX_COUNT),
                ("--send", "true"),
            ],
        )
        .map_err(|e| {
            let mut m = said("seller-product-publish", &e);
            if matches!(e, Fail::Refused { exit: 1, .. }) && !e.unkept() {
                m.push_str(&format!(
                    "; nothing was posted and the draft is kept; {again} tries again"
                ));
            }
            m
        })?;
    if out.get("sent").and_then(Value::as_bool) == Some(false) {
        let why = out.get("why").map(Value::to_string).unwrap_or_default();
        return Err(format!("seller-product-publish: not posted: {why}"));
    }
    let (link, terms_hash) = (str_of(&out, "link"), str_of(&out, "termsHash"));
    if link.is_empty() || terms_hash.is_empty() {
        return Err("seller-product-publish: no link or termsHash in its answer".into());
    }
    sulam_core::outln!("  published: {link}");
    let rec = PublishedPlan {
        id: p.id.clone(),
        product: id,
        link: link.into(),
        terms_hash: terms_hash.into(),
        settings,
        from_file: false,
        open_window_secs: None,
        expiry: None,
        revoked: false,
        contract: ctx.state.contract().map(String::from),
        key: ctx.state.seller.address.clone(),
        earlier: vec![],
    };
    ctx.state.seller.plans.push(rec.clone());
    if let Some(d) = deposit_of(&out, super::token_address(ctx)) {
        ctx.state.seller.deposits.insert(p.id.clone(), d);
    }
    ctx.state.seller.drafts.remove(&p.id);
    ctx.save()?;
    // Recorded as published first: a failed read is retried on the next
    // run, which publishes nothing again.
    let found = read_window(ctx, s, windows, &rec.id).map_err(|e| {
        format!(
            "plan {} is published, but the open window of its offer could not be read: {e}",
            p.id
        )
    })?;
    sulam_core::outln!(
        "  open window: {} after the buyer signs.",
        span(found.window)
    );
    drop(held);
    if found.expired {
        expired_note(&p.id);
    }
    Ok(())
}

/// The largest deposit among the plan's judges in `token`, from the `fees`
/// of a `seller-product-publish` answer: one row per judge and token, with
/// `deposit` in the token's smallest units, or `why` when Eravon could not
/// price it (v0.1.5 crates/eravon-cli/src/seller/goods.rs `fee_out`).
pub(super) fn deposit_of(out: &Value, token: &str) -> Option<u64> {
    out["fees"]
        .as_array()?
        .iter()
        .filter(|f| str_of(f, "token").eq_ignore_ascii_case(token))
        .filter_map(|f| str_of(f, "deposit").parse().ok())
        .max()
}

/// Shows plan `p` as it will be published (Eravon product `product`, when
/// it is saved already).
pub(crate) fn show(ctx: &Ctx, p: &Plan, product: Option<&str>) {
    let product = product
        .map(|id| format!(" (Eravon product {id})"))
        .unwrap_or_default();
    sulam_core::outln!(
        "  Plan {}{product} on {}:",
        p.id,
        ctx.state.network().name()
    );
    sulam_core::outln!(
        "    {}: {} GB over {} days, {} {}",
        p.title,
        p.gb,
        p.days,
        p.price,
        ctx.state.token().symbol()
    );
    sulam_core::outln!(
        "    delivery within {} h; full refund on request for {CONFIRM_DAYS} days after delivery",
        p.delivery_hours
    );
    sulam_core::outln!(
        "    refund levels a judge can rule: {}",
        LADDER.map(|(_, pct)| format!("{pct}%")).join(", ")
    );
    match p.order_limit {
        0 => sulam_core::outln!("    no order limit"),
        n => sulam_core::outln!(
            "    order limit: Eravon opens {n} orders for it, then takes it off sale"
        ),
    }
}

/// Saves the plan's draft as a new product; answers the product id.
fn save(ctx: &Ctx, s: &Session, p: &Plan) -> Result<String, String> {
    save_as(ctx, s, p, None)
}

/// Saves the plan's draft, with the judges of now, on the product `id` it
/// already has. Eravon then has shown the fees a publish needs to match
/// (v0.1.7 crates/eravon-goods/src/goods/save.rs `publish_recorded`).
pub(super) fn save_again(ctx: &Ctx, s: &Session, p: &Plan, id: &str) -> Result<(), String> {
    save_as(ctx, s, p, Some(id)).map(drop)
}

fn save_as(ctx: &Ctx, s: &Session, p: &Plan, product: Option<&str>) -> Result<String, String> {
    // The judges read and the draft saved from them, as one sequence.
    let _held = s.hold()?;
    let listed = s
        .call("seller-candidate-list", &[])
        .map_err(|e| said("seller-candidate-list", &e))?;
    let cands = cands_of(&listed);
    if cands.is_empty() {
        return Err("no judge in the candidate table; step 8 adds them".into());
    }
    let domain = ctx.state.tls.as_ref().map(|t| t.domain.as_str());
    let draft = draft(p, domain, &cands, super::token_address(ctx));
    let file = s.dir.write("draft.json", &draft.to_string())?;
    let path = file.path().to_string_lossy().into_owned();
    let on = chain(ctx);
    let mut args = vec![("--draft-file", path.as_str()), ("--chain", on.as_str())];
    let verb = match product {
        None => "seller-product-new",
        Some(id) => {
            args.extend([("--id", id), ("--max-count", MAX_COUNT)]);
            "seller-product-save"
        }
    };
    let out = s.call(verb, &args).map_err(|e| said(verb, &e))?;
    let missing = out.get("missing").cloned().unwrap_or(Value::Null);
    let has_missing = match &missing {
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        _ => false,
    };
    if has_missing {
        return Err(format!("{verb}: the plan is incomplete: {missing}"));
    }
    let id = str_of(&out, "id");
    if id.is_empty() {
        return Err(format!("{verb}: no id in its answer"));
    }
    Ok(id.into())
}

/// The candidates' addresses as a draft's `cands` takes them: lowercase; a
/// guild by the address at the end of its pointer.
fn cands_of(listed: &Value) -> Vec<String> {
    listed
        .get("candidates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("address").and_then(Value::as_str))
        .map(|a| a.rsplit(':').next().unwrap_or(a).to_ascii_lowercase())
        .collect()
}

/// The draft of plan `p`, priced in the token at address `token`.
fn draft(p: &Plan, domain: Option<&str>, cands: &[String], token: &str) -> Value {
    let on = domain.map(|d| format!(" on {d}")).unwrap_or_default();
    let description = format!(
        "Sulam: {} GB of traffic over {} days{on}, through VLESS+Reality and Hysteria 2. \
         The service claims to keep no logs of your traffic.",
        p.gb, p.days
    );
    let note = format!(
        "A subscription link, sent privately within {} h of payment. For {CONFIRM_DAYS} days \
         after delivery you can get a full refund, no questions asked.",
        p.delivery_hours
    );
    let mut d = json!({
        "v": "eravon.goods.draft/1",
        "name": p.title,
        "description": description,
        "price": p.price,
        "token": token,
        "t1": (p.delivery_hours / 24).to_string(),
        "t1h": (p.delivery_hours % 24).to_string(),
        "t2": CONFIRM_DAYS.to_string(),
        "deliveryNote": note,
        "ladder": LADDER.map(|(name, pct)| json!({"name": name, "pct": pct})),
        "cands": cands,
    });
    if p.order_limit > 0 {
        d["limitOrders"] = json!(true);
        d["maxOrders"] = json!(p.order_limit);
    }
    d
}

#[cfg(test)]
mod tests {
    use super::super::testing::{World, runner};
    use super::*;
    use crate::term::Scripted;

    #[test]
    fn the_draft_follows_eravons_form() {
        let d = draft(
            &Plan::example(),
            Some("vpn.example.org"),
            &["0xab".into()],
            USDC,
        );
        assert_eq!(d["v"], "eravon.goods.draft/1");
        assert_eq!(
            (d["t1"].as_str(), d["t1h"].as_str()),
            (Some("0"), Some("1"))
        );
        assert_eq!(d["t2"], "3");
        assert_eq!(d["price"], "5");
        assert_eq!(d["token"], USDC);
        assert_eq!(d["ladder"][0]["pct"], "0");
        assert_eq!(d["ladder"][4]["pct"], "100");
        assert!(
            d["description"]
                .as_str()
                .unwrap()
                .contains("claims to keep no logs")
        );
        let p = Plan {
            delivery_hours: 30,
            ..Plan::example()
        };
        let d = draft(&p, None, &[], USDC);
        assert_eq!(
            (d["t1"].as_str(), d["t1h"].as_str()),
            (Some("1"), Some("6"))
        );
        // A USDT install prices the plan in USDT.
        let d = draft(&Plan::example(), None, &[], USDT);
        assert_eq!(d["token"], USDT);
        assert_eq!(d["price"], "5");
    }

    /// Sepolia's USDC and USDT (sulam_core::Token::address).
    const USDC: &str = "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238";
    const USDT: &str = "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0";

    #[test]
    fn a_usdt_install_shows_its_plans_in_usdt() {
        let w = World::new("plan-usdt", true);
        answers(&w);
        let st = w.state(true).paid_in(sulam_core::Token::Usdt);
        let (res, state, _) = run_on(&w, st, TWO_PLANS, &["yes", "yes"]);
        res.unwrap();
        let changed = TWO_PLANS.replace(
            "gb = 1\ndays = 30\nprice = \"5\"",
            "gb = 1\ndays = 30\nprice = \"2\"",
        );
        let e = run_on(&w, state, &changed, &[]).0.unwrap_err();
        assert!(e.contains("5 USDT") && e.contains("2 USDT"), "{e}");
        assert!(!e.contains("USDC"), "{e}");
    }

    #[test]
    fn guild_pointers_become_addresses() {
        let v = json!({"candidates":[{"address":"0xAA"},{"address":"galeed:guild:1:0xBB"}]});
        assert_eq!(cands_of(&v), ["0xaa", "0xbb"]);
    }

    use crate::config::Config;
    use crate::state::{Published, State};
    use crate::term::Seen;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// One plan, p100 (Sulam has no default plan).
    const ONE_PLAN: &str = r#"
[[plans]]
id = "p100"
title = "100 GB / 30 days"
gb = 100
days = 30
price = "5"
"#;

    const TWO_PLANS: &str = r#"
[[plans]]
id = "p100"
title = "100 GB / 30 days"
gb = 100
days = 30
price = "5"

[[plans]]
id = "p1"
title = "1 GB / 30 days"
gb = 1
days = 30
price = "5"
"#;

    /// Runs step 9 on `state` with `config`, answering `answers`. Answers
    /// the result, the state after, and the questions asked.
    fn run_on(
        w: &World,
        state: State,
        config: &str,
        answers: &[&str],
    ) -> (Result<(), String>, State, Vec<String>) {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config = Config::parse(config).unwrap();
        let term = Scripted::new(answers);
        let seen: Rc<RefCell<Seen>> = term.seen.clone();
        ctx.term = Box::new(term);
        let res = run(&mut ctx);
        let asked = seen.borrow().asked.clone();
        (res, ctx.state, asked)
    }

    fn saved(w: &World) -> State {
        State::load(&w.t.root().path(crate::paths::STATE))
            .unwrap()
            .unwrap()
    }

    fn count(w: &World, verb: &str) -> usize {
        w.fake
            .calls()
            .iter()
            .filter(|c| c.starts_with(&format!("{verb} ")))
            .count()
    }

    fn judges(w: &World) {
        w.fake.answer("seller-candidate-list", r#"{"ok":true,"candidates":[{"address":"0x4444444444444444444444444444444444444444"}]}"#, 0);
    }

    /// Eravon's Sepolia nodes, and the n-th `buyer-open`'s answer: terms
    /// hash `terms`, open window `window`.
    fn window_answer(w: &World, n: u32, terms: &str, window: u64) {
        w.fake.answer(
            "seller-chain-list",
            r#"{"ok":true,"chains":[{"chainId":1,"nodes":["https://m"]},{"chainId":11155111,"nodes":["https://n1","https://n2"]}]}"#,
            0,
        );
        w.fake.answer(
            &format!("buyer-open.{n}"),
            &json!({"ok": true, "chainId": 11155111, "openWindow": window,
                "termsHash": terms, "expiry": 4_000_000_000u64,
                "stored": "", "storedWhy": "no buyer key"})
            .to_string(),
            0,
        );
    }

    /// Answers for the n-th draft, publish and window read: product
    /// `pd<n>`, link `eravon://open?e=L<n>`, terms hash `0x0<n>`, 2 days.
    fn answers_for(w: &World, n: u32) {
        window_answer(w, n, &format!("0x0{n}"), 172_800);
        w.fake.answer(
            &format!("seller-product-new.{n}"),
            &format!(r#"{{"ok":true,"id":"pd{n}","missing":[],"fees":[]}}"#),
            0,
        );
        w.fake.answer(
            &format!("seller-product-publish@send.{n}"),
            &format!(
                r#"{{"ok":true,"sent":true,"link":"eravon://open?e=L{n}","termsHash":"0x0{n}","postedTx":"0x34"}}"#
            ),
            0,
        );
    }

    fn answers(w: &World) {
        judges(w);
        answers_for(w, 1);
        answers_for(w, 2);
    }

    /// The largest priced deposit in the shop's token, whatever else the
    /// answer holds.
    #[test]
    fn the_largest_deposit_of_the_plans_judges_is_recorded() {
        let w = World::new("plan-deposit", true);
        answers(&w);
        let token = sulam_core::Token::Usdc.address(sulam_core::Network::Sepolia);
        w.fake.answer(
            "seller-product-publish@send.1",
            &serde_json::json!({"ok": true, "sent": true, "link": "eravon://open?e=L1",
            "termsHash": "0x01", "fees": [
                {"candidate": "0xa", "token": token.to_lowercase(), "deposit": "50000"},
                {"candidate": "0xb", "token": token, "deposit": "70000"},
                {"candidate": "0xc", "token": "0xother", "deposit": "90000"},
                {"candidate": "0xd", "token": token, "why": {"name": "E_X"}},
            ]})
            .to_string(),
            0,
        );
        let (res, state, _) = run_on(&w, w.state(true), ONE_PLAN, &["yes"]);
        res.unwrap();
        assert_eq!(state.seller.deposits.get("p100"), Some(&70_000));
        assert_eq!(state.seller.largest_deposit(), Some(70_000));
    }

    #[test]
    fn saves_asks_and_publishes() {
        let w = World::new("plan", true);
        answers(&w);
        let (res, state, asked) = run_on(&w, w.state(true), ONE_PLAN, &["yes"]);
        res.unwrap();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("Publish plan p100"), "{asked:?}");
        let p = &state.seller.plans[0];
        assert_eq!(
            (
                p.id.as_str(),
                p.product.as_str(),
                p.link.as_str(),
                p.terms_hash.as_str()
            ),
            ("p100", "pd1", "eravon://open?e=L1", "0x01")
        );
        assert!(p.settings.same_as(&Plan::example()));
        assert!(state.seller.drafts.is_empty());
        let calls = w.fake.calls();
        assert!(calls[1].contains("--draft-file"));
        assert!(calls[1].contains("--chain 11155111"));
        assert!(calls[2].contains("--id pd1 --max-count 1 --send true"));
        // Then the published offer's open window is read and recorded.
        assert!(calls[3].starts_with("seller-chain-list "), "{calls:?}");
        assert!(calls[4].starts_with("buyer-open "), "{calls:?}");
        assert!(
            calls[4].contains("--link eravon://open?e=L1 --chain 11155111 --table "),
            "{calls:?}"
        );
        assert!(!calls[4].contains("--passcode-file"), "{calls:?}");
        assert!(!calls[4].contains("--address"), "{calls:?}");
        // On a fresh, empty, private data root of its own; every other
        // verb on the seller's.
        let roots = w.fake.data_roots();
        let seller = w.fake.seat.data.display().to_string();
        for (verb, data, mode, n) in &roots {
            if verb == "buyer-open" {
                assert_eq!(data, &open_root(&w).display().to_string());
                assert_eq!((mode.as_str(), *n), ("700", 0), "{roots:?}");
            } else {
                assert_eq!(data, &seller, "{verb}");
            }
        }
        assert!(!open_root(&w).exists());
        assert_eq!(p.open_window_secs, Some(172_800));
        assert_eq!(saved(&w).seller.plans[0].open_window_secs, Some(172_800));
    }

    #[test]
    fn unattended_step_9_publishes_nothing_and_leaves_the_plans_to_the_hand_back() {
        let w = World::new("plan-unattended", true);
        answers(&w);
        let mut st = w.state(true);
        st.unattended = true;
        let (res, state, asked) = run_on(&w, st, TWO_PLANS, &[]);
        res.unwrap();
        assert!(asked.is_empty(), "{asked:?}");
        assert!(w.fake.calls().is_empty(), "{:?}", w.fake.calls());
        assert!(state.seller.plans.is_empty() && state.seller.drafts.is_empty());
        assert!(state.seller.plans_wait);
        assert!(saved(&w).seller.plans_wait);
    }

    #[test]
    fn at_hand_back_each_plan_is_asked_on_the_terminal_and_published_once() {
        let w = World::new("plan-hand-back", true);
        answers(&w);
        let mut st = w.state(true);
        st.seller.plans_wait = true;
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, st, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config = Config::parse(TWO_PLANS).unwrap();
        // Asked even with confirm_transactions = false.
        ctx.config.install.confirm_transactions = false;
        ctx.term = Box::new(Scripted::new(&["yes", "no"]));
        let e = publish_at_hand_back(&mut ctx, "AGAIN").unwrap_err();
        assert!(e.contains("you said no to: Publish plan p1"), "{e}");
        assert!(ctx.state.seller.plans_wait);
        assert_eq!(count(&w, "seller-product-publish"), 1);
        // One order per payment.
        assert!(w.fake.calls().iter().any(|c| {
            c.starts_with("seller-product-publish") && c.contains("--max-count 1 --send true")
        }));
        // The rerun publishes only p1.
        let term = Scripted::new(&["yes"]);
        let seen: Rc<RefCell<Seen>> = term.seen.clone();
        ctx.term = Box::new(term);
        publish_at_hand_back(&mut ctx, "AGAIN").unwrap();
        assert_eq!(count(&w, "seller-product-publish"), 2);
        assert_eq!(seen.borrow().asked.len(), 1);
        assert!(seen.borrow().asked[0].contains("Publish plan p1"));
        let ids: Vec<_> = ctx
            .state
            .seller
            .plans
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(ids, ["p100", "p1"]);
        assert!(!ctx.state.seller.plans_wait);
        // Once more: nothing is asked or sent.
        ctx.term = Box::new(Scripted::new(&[]));
        publish_at_hand_back(&mut ctx, "AGAIN").unwrap();
        assert_eq!(count(&w, "seller-product-publish"), 2);
    }

    /// Where `buyer-open`'s own data root is made.
    fn open_root(w: &World) -> std::path::PathBuf {
        w.t.root().path(crate::paths::SECRETS).join("open-root")
    }

    fn recorded(id: &str, n: u32) -> PublishedPlan {
        PublishedPlan {
            id: id.into(),
            product: format!("pd{n}"),
            link: format!("eravon://open?e=L{n}"),
            terms_hash: format!("0x0{n}"),
            settings: PlanSettings::of(&Plan::example()),
            from_file: false,
            open_window_secs: None,
            expiry: None,
            revoked: false,
            contract: None,
            key: None,
            earlier: vec![],
        }
    }

    /// The read's data root is gone as soon as the read ends, while the
    /// step goes on: after an answer, after a refusal, and after a call
    /// that was misuse. A leftover from a killed run is not reused.
    #[test]
    fn the_reads_own_data_root_is_removed_after_each_read() {
        let w = World::new("plan-open-root", true);
        window_answer(&w, 1, "0x01", 172_800);
        w.fake.answer(
            "buyer-open.2",
            r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_LINK_UNPOSTED"}"#,
            1,
        );
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        let s = open(&mut ctx).unwrap();
        std::fs::create_dir_all(open_root(&w).join("left")).unwrap();
        let mut windows = Windows::default();
        assert_eq!(
            windows.read(&ctx, &s, &recorded("p100", 1)),
            Ok(Found {
                window: 172_800,
                expiry: 4_000_000_000,
                expired: false
            })
        );
        assert!(!open_root(&w).exists());
        let e = windows.read(&ctx, &s, &recorded("p100", 1)).unwrap_err();
        assert!(e.contains("E_LINK_UNPOSTED"), "{e}");
        assert!(!open_root(&w).exists());
        // No answer at all (misuse).
        windows.read(&ctx, &s, &recorded("p100", 1)).unwrap_err();
        assert!(!open_root(&w).exists());
        // The step's folder is still there, with the node table in it.
        assert!(
            root.path(crate::paths::SECRETS)
                .join("endpoints.json")
                .exists()
        );
        let roots = w.fake.data_roots();
        let opens: Vec<_> = roots.iter().filter(|r| r.0 == "buyer-open").collect();
        assert_eq!(opens.len(), 3);
        for (_, data, mode, n) in opens {
            assert_eq!(data, &open_root(&w).display().to_string());
            assert_eq!((mode.as_str(), *n), ("700", 0), "{roots:?}");
        }
    }

    /// A `buyer-open` answer for an offer whose expiry has passed: Eravon
    /// answers it on a root with no key (order.rs `open`).
    fn expired_answer(w: &World, n: u32, terms: &str, window: u64) {
        w.fake.answer(
            &format!("buyer-open.{n}"),
            &json!({"ok": true, "chainId": 11155111, "openWindow": window,
                "termsHash": terms, "expiry": 1_700_000_000u64,
                "stored": "", "storedWhy": "no buyer key"})
            .to_string(),
            0,
        );
    }

    /// An expired offer does not stop the step, whether its plan is in
    /// sulam.toml or not: its window is recorded, and the next run does not
    /// read it again.
    #[test]
    fn an_expired_offer_is_recorded_noted_and_not_read_again() {
        let w = World::new("plan-expired", true);
        let mut s = w.state(true);
        s.seller.plans = vec![recorded("p50", 1), recorded("p100", 2)];
        window_answer(&w, 1, "0x01", 172_800);
        expired_answer(&w, 1, "0x01", 172_800);
        expired_answer(&w, 2, "0x02", 604_800);
        let (res, state, asked) = run_on(&w, s, ONE_PLAN, &[]);
        res.unwrap();
        assert!(asked.is_empty());
        assert_eq!(count(&w, "buyer-open"), 2);
        let windows: Vec<_> = state
            .seller
            .plans
            .iter()
            .map(|p| p.open_window_secs)
            .collect();
        assert_eq!(windows, [Some(172_800), Some(604_800)]);
        assert!(!open_root(&w).exists());

        // The next run reads nothing and runs no eravon at all.
        let before = w.fake.calls().len();
        let (res, again, _) = run_on(&w, state.clone(), ONE_PLAN, &[]);
        res.unwrap();
        assert_eq!(w.fake.calls().len(), before);
        assert_eq!(again.seller.plans, state.seller.plans);
    }

    /// Just after publishing too: the plan is recorded with its window.
    #[test]
    fn an_offer_expired_at_publishing_keeps_its_window() {
        let w = World::new("plan-expired-new", true);
        answers(&w);
        expired_answer(&w, 1, "0x01", 172_800);
        let (res, state, _) = run_on(&w, w.state(true), ONE_PLAN, &["yes"]);
        res.unwrap();
        assert_eq!(state.seller.plans[0].terms_hash, "0x01");
        assert_eq!(state.seller.plans[0].open_window_secs, Some(172_800));
        assert_eq!(saved(&w).seller.plans[0].open_window_secs, Some(172_800));
    }

    /// Expiry is judged against the read's `--now`, at or before it; an
    /// answer without a usable expiry is a failed read.
    #[test]
    fn expiry_is_judged_against_now() {
        let at = |e: Value| json!({"ok": true, "termsHash": "0xab", "openWindow": 60, "expiry": e});
        let found = |e: Value, now: u64| found_in(&at(e), "0xab", now);
        assert_eq!(
            found(json!(100), 99),
            Ok(Found {
                window: 60,
                expiry: 100,
                expired: false
            })
        );
        assert_eq!(
            found(json!(100), 100),
            Ok(Found {
                window: 60,
                expiry: 100,
                expired: true
            })
        );
        assert!(found(json!(100), 101).unwrap().expired);
        for bad in [json!(0), json!(-1), json!("100"), json!(null)] {
            let e = found(bad.clone(), 50).unwrap_err();
            assert!(e.contains("expiry"), "{bad}: {e}");
        }
        let none = json!({"ok": true, "termsHash": "0xab", "openWindow": 60});
        assert!(found_in(&none, "0xab", 50).is_err());
        // The terms hash is checked first.
        assert!(found(json!(100), 50).is_ok() && found_in(&at(json!(100)), "0xcd", 50).is_err());
    }

    /// A refusal with E_V_STATE is a failed read like any other: it stops
    /// the step for a plan in sulam.toml.
    #[test]
    fn a_state_refusal_stops_the_step() {
        let w = World::new("plan-state", true);
        let mut s = w.state(true);
        s.seller.plans = vec![recorded("p100", 1)];
        window_answer(&w, 1, "0x01", 172_800);
        w.fake.answer(
            "buyer-open.1",
            r#"{"ok":false,"reason":"E_V_STATE","detail":"要约已过期(1765000000),这一单的 openBy 落在签名之前,不签"}"#,
            1,
        );
        let (res, state, _) = run_on(&w, s, ONE_PLAN, &[]);
        let e = res.unwrap_err();
        assert!(e.contains("plan p100: cannot read the open window"), "{e}");
        assert!(e.contains("E_V_STATE"), "{e}");
        assert_eq!(state.seller.plans[0].open_window_secs, None);
        assert!(!open_root(&w).exists());
    }

    /// A plan whose offer was published with another window (here 7 days)
    /// records that window, not step 7's 2 days.
    #[test]
    fn the_published_offers_own_window_is_recorded() {
        let w = World::new("plan-window", true);
        answers(&w);
        window_answer(&w, 1, "0x01", 7 * 86_400);
        let (res, state, _) = run_on(&w, w.state(true), ONE_PLAN, &["yes"]);
        res.unwrap();
        assert_eq!(state.seller.plans[0].open_window_secs, Some(604_800));
    }

    /// A window that cannot be read after publishing: the plan stays
    /// recorded as published (with no window) and the step stops; the next
    /// run publishes nothing and reads the window only.
    #[test]
    fn a_failed_window_read_is_retried_without_publishing_again() {
        let w = World::new("plan-window-fail", true);
        answers(&w);
        w.fake.answer(
            "buyer-open.1",
            r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_LINK_UNPOSTED"}"#,
            1,
        );
        let (res, state, _) = run_on(&w, w.state(true), ONE_PLAN, &["yes"]);
        let e = res.unwrap_err();
        assert!(e.contains("plan p100 is published"), "{e}");
        assert!(e.contains("E_LINK_UNPOSTED"), "{e}");
        assert_eq!(saved(&w).seller.plans[0].open_window_secs, None);
        assert_eq!(saved(&w).seller.plans[0].terms_hash, "0x01");
        assert!(!open_root(&w).exists());

        window_answer(&w, 2, "0x01", 172_800);
        let (res, state, asked) = run_on(&w, state, ONE_PLAN, &[]);
        res.unwrap();
        assert!(asked.is_empty());
        assert_eq!(count(&w, "seller-product-publish"), 1);
        assert_eq!(count(&w, "buyer-open"), 2);
        assert_eq!(state.seller.plans[0].open_window_secs, Some(172_800));
    }

    /// The listing behind the link must be the one published.
    #[test]
    fn a_window_from_other_terms_or_out_of_range_is_refused() {
        let ok = json!({"ok": true, "termsHash": "0xAB", "openWindow": 172_800});
        assert_eq!(window_of(&ok, "0xab"), Ok(172_800));
        let e = window_of(&ok, "0xcd").unwrap_err();
        assert!(e.contains("not the one published"), "{e}");
        for bad in [json!(0), json!(u64::from(u32::MAX) + 1), json!("172800")] {
            let v = json!({"ok": true, "termsHash": "0xab", "openWindow": bad});
            assert!(window_of(&v, "0xab").is_err(), "{v}");
        }
        assert!(window_of(&json!({"ok": true, "termsHash": "0xab"}), "0xab").is_err());
        assert_eq!(
            endpoint_table(&["https://n1".into(), "https://n2".into()]),
            json!({"v": "eravon.chain.endpoints/1", "endpoints": ["https://n1", "https://n2"]})
        );
        assert_eq!(span(172_800), "2 days (172800 s)");
        assert_eq!(span(90_000), "1 d 1 h (90000 s)");
    }

    /// A plan published by an earlier installer, with no window recorded:
    /// step 9 reads it even when nothing is new. A plan taken out of
    /// sulam.toml whose read fails does not stop the step; one in the file
    /// does.
    #[test]
    fn recorded_plans_without_a_window_are_read() {
        let w = World::new("plan-window-old", true);
        let mut s = w.state(true);
        let rec = recorded;
        s.seller.plans = vec![rec("p50", 1), rec("p100", 2)];
        window_answer(&w, 1, "0x01", 172_800);
        w.fake.answer(
            "buyer-open.1",
            r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_LINK_UNPOSTED"}"#,
            1,
        );
        window_answer(&w, 2, "0x02", 5 * 86_400);
        let (res, state, asked) = run_on(&w, s, ONE_PLAN, &[]);
        res.unwrap();
        assert!(asked.is_empty());
        assert_eq!(count(&w, "seller-product-publish"), 0);
        assert_eq!(count(&w, "seller-chain-list"), 1, "nodes read once");
        assert_eq!(
            state.seller.plans[0].open_window_secs, None,
            "p50: not for sale"
        );
        assert_eq!(state.seller.plans[1].open_window_secs, Some(432_000));

        // p100 in the file, unreadable: the step stops.
        w.fake.answer(
            "buyer-open.3",
            r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_LINK_UNPOSTED"}"#,
            1,
        );
        let mut s = w.state(true);
        s.seller.plans = vec![rec("p100", 2)];
        let (res, _, _) = run_on(&w, s, ONE_PLAN, &[]);
        let e = res.unwrap_err();
        assert!(e.contains("plan p100: cannot read the open window"), "{e}");
    }

    #[test]
    fn two_new_plans_get_a_yes_each_and_are_published_in_order() {
        let w = World::new("plan-two", true);
        answers(&w);
        let (res, state, asked) = run_on(&w, w.state(true), TWO_PLANS, &["yes", "yes"]);
        res.unwrap();
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(asked[0].contains("Publish plan p100"), "{asked:?}");
        assert!(asked[1].contains("Publish plan p1 "), "{asked:?}");
        let got: Vec<_> = state
            .seller
            .plans
            .iter()
            .map(|p| (p.id.as_str(), p.product.as_str(), p.terms_hash.as_str()))
            .collect();
        assert_eq!(got, [("p100", "pd1", "0x01"), ("p1", "pd2", "0x02")]);
        assert_eq!(state.seller.plans[1].settings.gb, 1);
        assert_eq!(count(&w, "seller-product-new"), 2);
        assert_eq!(count(&w, "seller-product-publish"), 2);
        assert_eq!(saved(&w).seller.plans, state.seller.plans);

        // A rerun publishes nothing and runs no eravon at all.
        let before = w.fake.calls().len();
        let (res, again, asked) = run_on(&w, state.clone(), TWO_PLANS, &[]);
        res.unwrap();
        assert!(asked.is_empty());
        assert_eq!(w.fake.calls().len(), before);
        assert_eq!(again.seller.plans, state.seller.plans);
    }

    #[test]
    fn a_changed_published_plan_stops_the_step_before_anything_is_sent() {
        let w = World::new("plan-changed", true);
        answers(&w);
        let (res, state, _) = run_on(&w, w.state(true), TWO_PLANS, &["yes", "yes"]);
        res.unwrap();
        let before = w.fake.calls().len();
        // p1's price changed, and a new plan p2 was added after it.
        let changed = TWO_PLANS.replace(
            "gb = 1\ndays = 30\nprice = \"5\"",
            "gb = 1\ndays = 30\nprice = \"2\"",
        ) + "\n[[plans]]\nid = \"p2\"\ntitle = \"2 GB / 30 days\"\ngb = 2\ndays = 30\nprice = \"6\"\n";
        let (res, after, asked) = run_on(&w, state.clone(), &changed, &["yes"]);
        let e = res.unwrap_err();
        assert!(e.contains("plan \"p1\""), "{e}");
        assert!(e.contains("5 USDC") && e.contains("2 USDC"), "{e}");
        assert!(e.contains("new id"), "{e}");
        assert!(asked.is_empty());
        assert_eq!(w.fake.calls().len(), before, "nothing drafted or sent");
        assert_eq!(after.seller.plans, state.seller.plans);
        // The same price written another way is no change.
        let same = TWO_PLANS.replace(
            "gb = 1\ndays = 30\nprice = \"5\"",
            "gb = 1\ndays = 30\nprice = \"5.00\"",
        );
        run_on(&w, state, &same, &[]).0.unwrap();
    }

    #[test]
    fn a_failure_on_the_second_plan_keeps_the_first_recorded() {
        let w = World::new("plan-fail", true);
        judges(&w);
        answers_for(&w, 1);
        w.fake.answer(
            "seller-product-new.2",
            r#"{"ok":true,"id":"pd2","missing":[],"fees":[]}"#,
            0,
        );
        w.fake.answer(
            "seller-product-publish@send.2",
            r#"{"ok":true,"sent":false,"why":"E_BOARD"}"#,
            0,
        );
        let (res, _, _) = run_on(&w, w.state(true), TWO_PLANS, &["yes", "yes"]);
        assert!(res.unwrap_err().contains("not posted"));
        // On disk: p100 published, p1 drafted.
        let s = saved(&w);
        assert_eq!(s.seller.plans.len(), 1);
        assert_eq!(s.seller.plans[0].id, "p100");
        assert_eq!(s.seller.drafts["p1"].product, "pd2");

        // The resume publishes only p1, from its saved draft.
        window_answer(&w, 2, "0x03", 172_800);
        w.fake.answer(
            "seller-product-publish@send.3",
            r#"{"ok":true,"sent":true,"link":"eravon://open?e=L3","termsHash":"0x03","postedTx":"0x35"}"#,
            0,
        );
        let (res, state, asked) = run_on(&w, s, TWO_PLANS, &["yes"]);
        res.unwrap();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("Publish plan p1 "), "{asked:?}");
        assert_eq!(count(&w, "seller-product-new"), 2);
        assert_eq!(count(&w, "seller-product-publish"), 3);
        let ids: Vec<_> = state.seller.plans.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["p100", "p1"]);
        assert_eq!(state.seller.plans[1].terms_hash, "0x03");
        assert!(state.seller.drafts.is_empty());
    }

    /// Eravon 0.1.5: a piece not posted refuses the publish by its reason
    /// (here no judge candidate usable), its draft kept. The step stops
    /// with the reason; the next run publishes the same draft again.
    #[test]
    fn a_publish_refused_for_a_piece_not_posted_stops_and_resume_tries_again() {
        let w = World::new("plan-unposted", true);
        judges(&w);
        window_answer(&w, 1, "0x02", 172_800);
        w.fake.answer(
            "seller-product-new.1",
            r#"{"ok":true,"id":"pd1","missing":[],"fees":[]}"#,
            0,
        );
        w.fake.answer(
            "seller-product-publish@send.1",
            r#"{"ok":false,"reason":"E_V_DOWN","layer":"S1","downToken":"E_GOODS_LINK_UNPOSTED","detail":"pd1 not posted, draft kept"}"#,
            1,
        );
        let (res, state, _) = run_on(&w, w.state(true), ONE_PLAN, &["yes"]);
        let e = res.unwrap_err();
        assert!(e.contains("E_V_DOWN/E_GOODS_LINK_UNPOSTED"), "{e}");
        assert!(e.contains("pd1 not posted, draft kept"), "{e}");
        assert!(e.contains("`sulam install --resume` tries again"), "{e}");
        assert!(state.seller.plans.is_empty());
        assert_eq!(saved(&w).seller.drafts["p100"].product, "pd1");

        // The next run publishes the kept draft; no second draft is made.
        w.fake.answer(
            "seller-product-publish@send.2",
            r#"{"ok":true,"sent":true,"link":"eravon://open?e=L2","termsHash":"0x02","postedTx":"0x34"}"#,
            0,
        );
        let (res, state, _) = run_on(&w, saved(&w), ONE_PLAN, &["yes"]);
        res.unwrap();
        assert_eq!(count(&w, "seller-product-new"), 1);
        assert_eq!(count(&w, "seller-product-publish"), 2);
        assert_eq!(state.seller.plans[0].terms_hash, "0x02");
        let calls = w.fake.calls();
        let publishes: Vec<_> = calls
            .iter()
            .filter(|c| c.starts_with("seller-product-publish "))
            .collect();
        assert!(
            publishes.iter().all(|c| c.contains("--id pd1")),
            "{publishes:?}"
        );
    }

    #[test]
    fn a_no_keeps_the_draft_and_resume_does_not_make_another() {
        let w = World::new("plan-no", true);
        answers(&w);
        let (res, state, _) = run_on(&w, w.state(true), ONE_PLAN, &["n"]);
        assert!(res.unwrap_err().contains("nothing sent"));
        // The id is saved to the state file before the question.
        assert_eq!(saved(&w).seller.drafts["p100"].product, "pd1");
        let (res, state, _) = run_on(&w, state, ONE_PLAN, &["y"]);
        res.unwrap();
        assert_eq!(count(&w, "seller-product-new"), 1);
        assert_eq!(state.seller.plans[0].product, "pd1");
    }

    #[test]
    fn a_draft_saved_with_other_settings_is_drafted_again() {
        let w = World::new("plan-redraft", true);
        answers(&w);
        let (res, state, _) = run_on(&w, w.state(true), ONE_PLAN, &["n"]);
        res.unwrap_err();
        let (res, state, _) = run_on(
            &w,
            state,
            &ONE_PLAN.replace("price = \"5\"", "price = \"7\""),
            &["y"],
        );
        res.unwrap();
        assert_eq!(count(&w, "seller-product-new"), 2);
        assert_eq!(state.seller.plans[0].product, "pd2");
        assert_eq!(state.seller.plans[0].settings.price, "7");
    }

    /// The test server's case: a state from before [[plans]] with its one
    /// plan published, and a sulam.toml that now lists it as p100 and adds
    /// p1. p100 is not published again.
    #[test]
    fn an_old_state_is_migrated_and_only_the_new_plan_is_published() {
        let w = World::new("plan-migrate", true);
        judges(&w);
        answers_for(&w, 1);
        let path = w.t.root().path(crate::paths::STATE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"schema":1,"role":"all","network":"sepolia","config":null,
                "done":["download","system","tls","seller-key","funding","split","opening","judges","plan"],
                "seller":{"address":"0x98e503f35d0a019cb0a251ad243a4ccfcf371f46",
                  "draft":"p1765700000",
                  "plan":{"product":"p1765700000","link":"eravon://open?e=OLD","terms_hash":"0xold"}}}"#,
        )
        .unwrap();
        let mut old = State::load(&path).unwrap().unwrap();
        assert_eq!(
            old.seller.plan,
            Some(Published {
                product: "p1765700000".into(),
                link: "eravon://open?e=OLD".into(),
                terms_hash: "0xold".into(),
            })
        );
        let config = Config::parse(TWO_PLANS).unwrap();
        assert!(old.seller.migrate_plans(&config).unwrap());
        assert_eq!(
            (old.seller.plan.clone(), old.seller.draft.clone()),
            (None, None)
        );
        let p = &old.seller.plans[0];
        assert_eq!(
            (
                p.id.as_str(),
                p.product.as_str(),
                p.link.as_str(),
                p.terms_hash.as_str()
            ),
            ("p100", "p1765700000", "eravon://open?e=OLD", "0xold")
        );
        assert!(p.settings.same_as(&config.plans()[0]));
        // Migrated once: nothing more to move.
        assert!(!old.seller.migrate_plans(&config).unwrap());
        // The migrated state no longer writes the old fields.
        let json = serde_json::to_string(&old).unwrap();
        assert!(
            !json.contains("\"draft\":") && !json.contains("\"plan\":"),
            "{json}"
        );

        // Step 9 first compares the migrated record with Eravon's product,
        // then reads its offer's window: published before step 7 set 2
        // days, it has 7.
        w.fake.answer(
            "seller-product-live",
            &live("100 GB / 30 days", "5", 100, 30),
            0,
        );
        window_answer(&w, 1, "0xold", 7 * 86_400);
        window_answer(&w, 2, "0x01", 172_800);
        let (res, state, asked) = run_on(&w, old, TWO_PLANS, &["yes"]);
        res.unwrap();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("Publish plan p1 "), "{asked:?}");
        assert_eq!(count(&w, "seller-product-new"), 1);
        assert_eq!(count(&w, "seller-product-publish"), 1);
        assert!(
            w.fake
                .calls()
                .iter()
                .any(|c| c.contains("--id pd1 --max-count 1 --send true"))
        );
        let ids: Vec<_> = state.seller.plans.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["p100", "p1"]);
        assert!(
            w.fake
                .calls()
                .iter()
                .any(|c| c.starts_with("seller-product-live") && c.contains("--id p1765700000"))
        );
        assert!(!state.seller.plans[0].from_file);
        assert!(!saved(&w).seller.plans[0].from_file);
        let windows: Vec<_> = state
            .seller
            .plans
            .iter()
            .map(|p| p.open_window_secs)
            .collect();
        assert_eq!(windows, [Some(604_800), Some(172_800)]);
    }

    /// `seller-product-live`'s answer for a product step 9 drafted.
    fn live(name: &str, price: &str, gb: u64, days: u32) -> String {
        json!({"ok": true, "id": "p1765700000", "name": name, "price": price,
            "t1": "0", "t1h": "1", "t1m": "", "t2": "3", "token": USDC.to_ascii_lowercase(),
            "description": format!("Sulam: {gb} GB of traffic over {days} days on vpn.example.org, through VLESS+Reality and Hysteria 2.")})
        .to_string()
    }

    /// A migrated record whose file settings differ from Eravon's product
    /// stops step 9 before anything is drafted or sent.
    #[test]
    fn a_migrated_plan_that_does_not_match_eravon_stops_the_step() {
        let migrated = |w: &World| {
            let mut s = w.state(true);
            s.seller.plan = Some(Published {
                product: "p1765700000".into(),
                link: "eravon://open?e=OLD".into(),
                terms_hash: "0xold".into(),
            });
            s.seller
                .migrate_plans(&Config::parse(TWO_PLANS).unwrap())
                .unwrap();
            s
        };
        for (tag, answer) in [
            ("plan-live-price", live("100 GB / 30 days", "7", 100, 30)),
            ("plan-live-title", live("Big plan", "5", 100, 30)),
            ("plan-live-gb", live("100 GB / 30 days", "5", 10, 30)),
            ("plan-live-days", live("100 GB / 30 days", "5", 100, 31)),
            ("plan-live-token", {
                let mut v: Value =
                    serde_json::from_str(&live("100 GB / 30 days", "5", 100, 30)).unwrap();
                v["token"] = json!(USDT.to_ascii_lowercase());
                v.to_string()
            }),
        ] {
            let w = World::new(tag, true);
            answers(&w);
            w.fake.answer("seller-product-live", &answer, 0);
            let (res, state, asked) = run_on(&w, migrated(&w), TWO_PLANS, &["yes"]);
            let e = res.unwrap_err();
            assert!(
                e.contains("do not match Eravon's product p1765700000"),
                "{tag}: {e}"
            );
            assert!(asked.is_empty(), "{tag}");
            assert_eq!(count(&w, "seller-product-new"), 0, "{tag}");
            assert!(state.seller.plans[0].from_file, "{tag}");
        }
        // "5.0" is the same price.
        let w = World::new("plan-live-same", true);
        answers(&w);
        w.fake.answer(
            "seller-product-live",
            &live("100 GB / 30 days", "5.0", 100, 30),
            0,
        );
        window_answer(&w, 1, "0xold", 172_800);
        window_answer(&w, 2, "0x01", 172_800);
        let (res, state, _) = run_on(&w, migrated(&w), TWO_PLANS, &["yes"]);
        res.unwrap();
        assert!(!state.seller.plans[0].from_file);
    }

    #[test]
    fn an_old_state_whose_plan_left_the_file_is_not_migrated() {
        let mut s = State::new(
            crate::preflight::Role::All,
            sulam_core::Network::Sepolia,
            None,
        );
        s.seller.plan = Some(Published {
            product: "x".into(),
            link: "eravon://open?e=OLD".into(),
            terms_hash: "0xold".into(),
        });
        let only_p1 = "[[plans]]\nid = \"p1\"\ntitle = \"t\"\ngb = 1\ndays = 30\nprice = \"5\"\n";
        let e = s
            .seller
            .migrate_plans(&Config::parse(only_p1).unwrap())
            .unwrap_err();
        assert!(e.contains("\"p100\""), "{e}");
        assert!(s.seller.plan.is_some() && s.seller.plans.is_empty());
        // A legacy [plan] with its own id names the record.
        let c =
            Config::parse(&ONE_PLAN.replace("[[plans]]\nid = \"p100\"", "[plan]\nid = \"basic\""))
                .unwrap();
        assert!(s.seller.migrate_plans(&c).unwrap());
        assert_eq!(s.seller.plans[0].id, "basic");
    }

    #[test]
    fn an_incomplete_plan_stops_before_asking() {
        let w = World::new("plan-missing", true);
        judges(&w);
        w.fake.answer(
            "seller-product-new",
            r#"{"ok":true,"id":"p1","missing":[{"cell":"payout","reason":"E_GOODS_PAYOUT"}]}"#,
            0,
        );
        let (res, _, asked) = run_on(&w, w.state(true), ONE_PLAN, &[]);
        assert!(res.unwrap_err().contains("E_GOODS_PAYOUT"));
        assert!(asked.is_empty());
    }

    /// Sulam has no default plan: a file listing none stops the step
    /// before anything runs, and says how to add one.
    #[test]
    fn a_file_with_no_plan_stops_the_step_and_says_how_to_add_one() {
        let w = World::new("plan-none", true);
        answers(&w);
        let (res, _, asked) = run_on(&w, w.state(true), "", &["yes"]);
        let e = res.unwrap_err();
        assert!(e.contains("lists no plan"), "{e}");
        assert!(
            e.contains("[[plans]]") && e.contains("sulam plan add --id"),
            "{e}"
        );
        assert!(e.contains("plans = []"), "{e}");
        // No price is suggested.
        assert!(e.contains("price = \"…\""), "{e}");
        assert!(!e.contains("earlier run"), "{e}");
        assert!(asked.is_empty());
        assert!(w.fake.calls().is_empty(), "{:?}", w.fake.calls());
        // A plan an earlier installer published (its default plan) is
        // written out with the settings it was published with.
        let mut s = w.state(true);
        s.seller.plans = vec![recorded("p100", 1)];
        let e = run_on(&w, s, "", &[]).0.unwrap_err();
        assert!(e.contains("earlier run published"), "{e}");
        assert!(
            e.contains("id = \"p100\"\ntitle = \"100 GB / 30 days\""),
            "{e}"
        );
        assert!(w.fake.calls().is_empty());
        // `plans = []`: nothing for sale, said on purpose; nothing to do.
        run_on(&w, w.state(true), "plans = []\n", &[]).0.unwrap();
        assert!(w.fake.calls().is_empty());
    }

    #[test]
    fn the_draft_carries_the_order_limit() {
        let d = draft(&Plan::example(), None, &[], USDC);
        assert_eq!(d["limitOrders"], json!(true));
        assert_eq!(d["maxOrders"], json!(50));
        let p = Plan {
            order_limit: 0,
            ..Plan::example()
        };
        let d = draft(&p, None, &[], USDC);
        assert!(d.get("limitOrders").is_none() && d.get("maxOrders").is_none());
    }

    /// Step 9 on Ethereum mainnet, its state.
    fn mainnet(w: &World) -> State {
        let mut s = State::new(
            crate::preflight::Role::All,
            sulam_core::Network::EthereumMainnet,
            None,
        );
        s.seller.address = w.state(true).seller.address;
        s
    }

    /// A price low for the chain is warned about with its own yes: a no
    /// sends nothing, a yes goes on to the publish's yes. Never refused.
    #[test]
    fn a_low_price_for_the_chain_asks_whether_to_keep_it() {
        let w = World::new("plan-low", true);
        answers(&w);
        let (res, _, asked) = run_on(&w, mainnet(&w), ONE_PLAN, &["n"]);
        let e = res.unwrap_err();
        assert!(
            e.contains("nothing sent") && e.contains("plan p100's price"),
            "{e}"
        );
        assert_eq!(asked.len(), 1);
        assert!(
            asked[0].starts_with("Keep this price for plan p100?"),
            "{asked:?}"
        );
        assert_eq!(count(&w, "seller-product-publish"), 0);
        let (res, state, asked) = run_on(&w, saved(&w), ONE_PLAN, &["y", "y"]);
        res.unwrap();
        assert_eq!(asked.len(), 2);
        assert!(asked[1].contains("Publish plan p100"), "{asked:?}");
        assert_eq!(state.seller.plans[0].id, "p100");
        // 100 USDC on mainnet: no warning, one question.
        let w = World::new("plan-high", true);
        answers(&w);
        let dear = ONE_PLAN.replace("price = \"5\"", "price = \"100\"");
        let (res, _, asked) = run_on(&w, mainnet(&w), &dear, &["y"]);
        res.unwrap();
        assert_eq!(asked.len(), 1, "{asked:?}");
        // Unattended: warned, not asked, not refused.
        let w = World::new("plan-low-unasked", true);
        answers(&w);
        let unasked = format!("[install]\nconfirm_transactions = false\n{ONE_PLAN}");
        let (res, _, asked) = run_on(&w, mainnet(&w), &unasked, &[]);
        res.unwrap();
        assert!(asked.is_empty());
        // Sepolia: never warned.
        let w = World::new("plan-low-sepolia", true);
        answers(&w);
        let cheap = ONE_PLAN.replace("price = \"5\"", "price = \"0.01\"");
        let (res, _, asked) = run_on(&w, w.state(true), &cheap, &["y"]);
        res.unwrap();
        assert_eq!(asked.len(), 1, "{asked:?}");
    }

    /// p100 published with a limit of 50, `n` orders left, `state`.
    fn limited(w: &World, n: u64, state: &str) -> State {
        w.fake.answer(
            "seller-product-show",
            &json!({"ok": true, "ordersLeft": {"n": n, "state": state}}).to_string(),
            0,
        );
        let mut s = w.state(true);
        let mut rec = recorded("p100", 1);
        rec.open_window_secs = Some(172_800);
        s.seller.plans = vec![rec];
        s
    }

    #[test]
    fn a_changed_order_limit_is_set_counting_the_orders_taken() {
        let w = World::new("plan-limit", true);
        let s = limited(&w, 40, "left");
        w.fake.answer(
            "seller-product-left",
            r#"{"ok":true,"id":"pd1","maxOrders":80,"ordersLeft":{"n":70,"state":"left"}}"#,
            0,
        );
        let file = format!("{ONE_PLAN}order_limit = 80\n");
        let config = Config::parse(&file).unwrap();
        assert!(s.plans_changed(&config));
        let (res, state, asked) = run_on(&w, s, &file, &[]);
        res.unwrap();
        assert!(asked.is_empty());
        let calls = w.fake.calls();
        assert!(
            calls
                .iter()
                .any(|c| c.starts_with("seller-product-show ") && c.ends_with("--id pd1")),
            "{calls:?}"
        );
        // 10 taken of 50: 70 more make 80.
        assert!(
            calls.iter().any(|c| c.starts_with("seller-product-left ")
                && c.ends_with("--id pd1 --orders-left 70")),
            "{calls:?}"
        );
        assert_eq!(state.seller.plans[0].settings.order_limit, Some(80));
        assert!(!state.plans_changed(&config));
        // The next run changes nothing.
        let before = w.fake.calls().len();
        run_on(&w, state, &file, &[]).0.unwrap();
        assert_eq!(w.fake.calls().len(), before);
    }

    #[test]
    fn a_limit_at_or_below_the_orders_taken_stops_the_step() {
        let w = World::new("plan-limit-low", true);
        let s = limited(&w, 5, "left");
        let file = format!("{ONE_PLAN}order_limit = 45\n");
        let (res, state, _) = run_on(&w, s, &file, &[]);
        let e = res.unwrap_err();
        assert!(
            e.contains("has taken 45 orders") && e.contains("above 45"),
            "{e}"
        );
        assert_eq!(count(&w, "seller-product-left"), 0);
        assert_eq!(state.seller.plans[0].settings.order_limit, Some(50));
    }

    #[test]
    fn a_plan_eravon_took_off_sale_keeps_its_limit_and_is_recorded_revoked() {
        let w = World::new("plan-limit-full", true);
        let s = limited(&w, 0, "revoked");
        let file = format!("{ONE_PLAN}order_limit = 80\n");
        let (res, state, _) = run_on(&w, s, &file, &[]);
        res.unwrap();
        assert_eq!(count(&w, "seller-product-left"), 0);
        assert!(state.seller.plans[0].revoked);
        assert_eq!(state.seller.plans[0].settings.order_limit, Some(50));
        assert!(!state.plans_changed(&Config::parse(&file).unwrap()));
    }

    /// A limit is not turned on or off for a published plan: said, not done,
    /// and it does not reopen the steps.
    #[test]
    fn a_limit_turned_on_or_off_for_a_published_plan_is_not_applied() {
        let w = World::new("plan-limit-onoff", true);
        let mut s = limited(&w, 40, "left");
        let off = format!("{ONE_PLAN}order_limit = 0\n");
        assert!(!s.plans_changed(&Config::parse(&off).unwrap()));
        run_on(&w, s.clone(), &off, &[]).0.unwrap();
        // Published before Sulam set limits.
        s.seller.plans[0].settings.order_limit = None;
        assert!(!s.plans_changed(&Config::parse(ONE_PLAN).unwrap()));
        run_on(&w, s, ONE_PLAN, &[]).0.unwrap();
        assert!(w.fake.calls().is_empty(), "{:?}", w.fake.calls());
    }

    /// Runs the hand-back's plans on `state` with `config`, answering
    /// `answers`, on a terminal.
    fn hand_back_on(
        w: &World,
        state: State,
        config: &str,
        answers: &[&str],
    ) -> (Result<(), String>, State, Vec<String>) {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config = Config::parse(config).unwrap();
        let term = Scripted::new(answers);
        let seen: Rc<RefCell<Seen>> = term.seen.clone();
        ctx.term = Box::new(term);
        let res = publish_at_hand_back(&mut ctx, "`sudo sulam hand-back`");
        let asked = seen.borrow().asked.clone();
        (res, ctx.state, asked)
    }

    /// Unattended, step 9 never asks: with no plan in the file it says so
    /// in a line and leaves the plans to the hand-back, which stops on it.
    #[test]
    fn unattended_no_plan_is_said_not_asked_and_the_hand_back_stops_on_it() {
        let w = World::new("plan-unattended-none", true);
        let mut s = w.state(true);
        s.unattended = true;
        let (res, state, asked) = run_on(&w, s, "", &[]);
        res.unwrap();
        assert!(state.seller.plans_wait && asked.is_empty());
        assert!(w.fake.calls().is_empty());
        let (res, _, asked) = hand_back_on(&w, state, "", &[]);
        let e = res.unwrap_err();
        assert!(
            e.contains("lists no plan") && e.contains("sudo sulam hand-back"),
            "{e}"
        );
        // `sulam plan add` is refused before the hand-back: not offered.
        assert!(!e.contains("sulam plan add"), "{e}");
        assert!(asked.is_empty() && w.fake.calls().is_empty());
    }

    /// The hand-back warns about a low price too, and asks to keep it
    /// before its own publish question.
    #[test]
    fn the_hand_back_warns_about_a_low_price() {
        let w = World::new("plan-hand-back-low", true);
        answers(&w);
        let (res, _, asked) = hand_back_on(&w, mainnet(&w), ONE_PLAN, &["n"]);
        assert!(res.unwrap_err().contains("plan p100's price"));
        assert_eq!(asked.len(), 1);
        assert!(
            asked[0].starts_with("Keep this price for plan p100?"),
            "{asked:?}"
        );
        let (res, state, asked) = hand_back_on(&w, mainnet(&w), ONE_PLAN, &["y", "y"]);
        res.unwrap();
        assert!(asked[1].contains("Publish plan p100"), "{asked:?}");
        assert!(!state.seller.plans_wait);
        // The draft carries the order limit there too.
        let d = &w.fake.drafts()[0];
        assert_eq!(d["maxOrders"], json!(50));
    }
}
