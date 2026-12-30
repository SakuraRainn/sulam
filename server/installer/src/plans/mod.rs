//! `sulam plan list | add | retire` (docs/design/plans.md, "Managing
//! plans"), run as root on the control server.
//!
//! The commands change sulam.toml and the published offers together:
//!
//! - `add` checks the plan as step 9 does, publishes it with step 9's code
//!   (`seller-product-new`, `seller-product-publish --send true`, the
//!   install's token), reads its open window and expiry (`buyer-open`, as
//!   step 9), appends its `[[plans]]` block to sulam.toml, and writes the
//!   control config and restarts the control server as step 10 does
//!   ([`service::rewrite_control`]).
//! - `retire` writes the control config without the plan (off the shop)
//!   and restarts the control server, revokes its offer
//!   (`seller-product-revoke --id <product> --send true`: revokes each
//!   piece's terms on its chain and reads it back; nothing to revoke is
//!   `E_GOODS_NOTHING`; answers `chains`, `id`, `revoked`, `sent`, `why`,
//!   `txs`: v0.1.5 CLI-SCHEMA.md:1320; without `--send true` it only
//!   builds the transaction, CLI-SCHEMA.md:1514 and
//!   crates/eravon-cli/src/seller/goods.rs:54-128 `sent_each`), then takes
//!   its table out of sulam.toml. Orders already paid keep working: the
//!   control server keeps the plan, not for sale. An offer whose expiry
//!   has passed is not revoked.
//! - `list` reads the install state, sulam.toml and the control server's
//!   orders (`sulam-control orders`, through its admin socket), and
//!   changes nothing. The orders are read through the command, not the
//!   store file: the command's answer is the control server's own view
//!   and its interface; the store's layout is not.
//!
//! The transaction of each (publish, revoke) is asked for, unless
//! `[install] confirm_transactions = false`; without the yes nothing
//! changes. The command under way is recorded in the install state
//! (`Seller::plan_op`) once the yes is given; each step it does is
//! recorded as it is done, so running the same command again finishes it
//! without sending its transaction again. `sulam install` refuses to run
//! while one is recorded.

pub mod edit;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::{self, Config, Plan};
use crate::eravon::str_of;
use crate::install::Ctx;
use crate::paths::{self, Root};
use crate::preflight::{self, Role};
use crate::runner;
use crate::seller::{self, Session, plan as step9};
use crate::service;
use crate::state::Step;
use crate::state::{PlanOp, PlanSettings, PublishedPlan, State};
use crate::term::Tty;

/// A `sulam plan` command line, understood.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanCmd {
    List,
    Add(Plan),
    Retire { id: String, last: bool },
}

/// The commands after `sulam plan`. The manuals name each one, and each
/// option below (main.rs, `tests::the_manuals_name_every_word`).
pub const COMMANDS: &[&str] = &["list", "add", "retire"];

/// `plan add`'s options, each with a value; no other is accepted.
pub const ADD_OPTIONS: &[&str] = &[
    "--id",
    "--title",
    "--gb",
    "--days",
    "--price",
    "--delivery-hours",
    "--order-limit",
];

/// `plan retire`'s options; no other is accepted.
pub const RETIRE_OPTIONS: &[&str] = &["--last"];

/// Parses the words after `sulam plan`.
pub fn parse(args: &[String]) -> Result<PlanCmd, String> {
    let Some((sub, rest)) = args.split_first() else {
        return Err("plan needs list, add or retire".into());
    };
    if !COMMANDS.contains(&sub.as_str()) {
        return Err(format!(
            "unknown plan command {sub:?}; use list, add or retire"
        ));
    }
    match sub.as_str() {
        "list" if rest.is_empty() => Ok(PlanCmd::List),
        "list" => Err("plan list takes no options".into()),
        "add" => parse_add(rest).map(PlanCmd::Add),
        "retire" => {
            let mut id = None;
            let mut last = false;
            for a in rest {
                match a.as_str() {
                    f if RETIRE_OPTIONS.contains(&f) => last = true,
                    f if f.starts_with('-') => return Err(format!("unknown option {f:?}")),
                    v if id.is_none() => id = Some(v.to_string()),
                    _ => return Err("plan retire takes one plan id".into()),
                }
            }
            let id = id.ok_or("plan retire needs a plan id")?;
            Ok(PlanCmd::Retire { id, last })
        }
        other => Err(format!(
            "unknown plan command {other:?}; use list, add or retire"
        )),
    }
}

fn parse_add(rest: &[String]) -> Result<Plan, String> {
    let mut v: BTreeMap<&str, String> = BTreeMap::new();
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        let key = match flag.as_str() {
            f if ADD_OPTIONS.contains(&f) => &f[2..],
            other => return Err(format!("unknown option {other:?}")),
        };
        let value = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        if v.insert(key, value.clone()).is_some() {
            return Err(format!("{flag} is given twice"));
        }
    }
    let mut need = |k: &str| v.remove(k).ok_or_else(|| format!("plan add needs --{k}"));
    let (id, title, gb, days, price) = (
        need("id")?,
        need("title")?,
        need("gb")?,
        need("days")?,
        need("price")?,
    );
    let num = |k: &str, t: &str| -> Result<u64, String> {
        t.parse()
            .map_err(|_| format!("--{k} {t:?}: not a whole number"))
    };
    let small = |k: &str, t: &str| -> Result<u32, String> {
        u32::try_from(num(k, t)?).map_err(|_| format!("--{k} {t}: too large"))
    };
    let delivery_hours = match v.remove("delivery-hours") {
        Some(t) => small("delivery-hours", &t)?,
        None => config::DELIVERY_HOURS_DEFAULT,
    };
    let order_limit = match v.remove("order-limit") {
        Some(t) => num("order-limit", &t)?,
        None => config::ORDER_LIMIT_DEFAULT,
    };
    Ok(Plan {
        id,
        title,
        gb: num("gb", &gb)?,
        days: small("days", &days)?,
        price,
        delivery_hours,
        order_limit,
    })
}

/// Runs a `sulam plan` command on this server.
pub fn run(cmd: &PlanCmd) -> Result<(), String> {
    let root = Root::from_env();
    if root.is_system() {
        let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
        let c = preflight::check_root(&status);
        if c.status != preflight::Status::Ok {
            return Err(c.detail);
        }
    } else {
        sulam_core::outln!(
            "{} is set: reading under {:?}; system commands are only printed.",
            paths::ROOT_ENV,
            root.path("/")
        );
    }
    let state = State::load(&root.path(paths::STATE))?.ok_or_else(|| {
        format!(
            "no install is recorded in {}: `sulam plan` runs on a control server set up \
             with `sulam install`",
            paths::STATE
        )
    })?;
    crate::unattended::remind(&root);
    let mut system = runner::System;
    let mut dry = runner::DryRun;
    let runner: &mut dyn runner::Runner = if root.is_system() {
        &mut system
    } else {
        &mut dry
    };
    let mut ctx = Ctx::new(&root, runner, Config::default(), state, Box::new(Tty));
    let res = match cmd {
        PlanCmd::List => list(&mut ctx).map(|lines| {
            for l in lines {
                sulam_core::outln!("{l}");
            }
        }),
        PlanCmd::Add(p) => add(&mut ctx, p),
        PlanCmd::Retire { id, last } => retire(&mut ctx, id, *last),
    };
    res.map_err(|e| match &ctx.state.seller.plan_op {
        Some(op) if !e.contains(&unfinished(op)) => format!("{e}\n{}", unfinished(op)),
        _ => e,
    })
}

/// What to do about a `sulam plan` command recorded as not finished.
pub fn unfinished(op: &PlanOp) -> String {
    op.unfinished()
}

/// The `sulam plan add` command line for `p`.
fn add_command(p: &Plan) -> String {
    crate::state::add_command(p)
}

/// The recorded install's sulam.toml, after the checks `add` and `retire`
/// make: a control server whose install has finished, with a config file.
/// `at_plans`: an install whose next step is step 9 will do too (`add`, for
/// a file that lists no plan yet).
fn installed(ctx: &Ctx, at_plans: bool) -> Result<PathBuf, String> {
    if ctx.state.role() == Role::Node {
        return Err(
            "this server is a node only (--role node): plans are managed on its control server"
                .into(),
        );
    }
    let path = ctx.state.config.clone().ok_or(
        "the install recorded no sulam.toml (it ran without --config), so there is no \
         file to change: `sulam plan add` and `retire` need one",
    )?;
    if let Some(next) = ctx.state.next_step()
        && !(at_plans && next == Step::Plan)
    {
        return Err(format!(
            "the install has not finished ({next} is next): run `sulam install --resume` first"
        ));
    }
    // Before the hand-back the seller key is the one whoever ran the
    // unattended install had: no offer is signed with it.
    if ctx.state.unattended || ctx.state.seller.plans_wait {
        return Err(
            "the shop waits for `sudo sulam hand-back`, which publishes the plans of \
             sulam.toml under the new key: run it first"
                .into(),
        );
    }
    Ok(path)
}

/// The file's text and what it says.
fn read(path: &Path) -> Result<(String, Config), String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let config = Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((text, config))
}

/// The plans must be written as `[[plans]]` (or `plans = []`).
fn plans_form(config: &Config, path: &Path) -> Result<(), String> {
    if config.plan.is_some() {
        return Err(format!(
            "{} has the older single [plan]. Rewrite it as a [[plans]] table with its id \
             and the settings it was published with, then run this again.",
            path.display()
        ));
    }
    Ok(())
}

/// A file that lists no plan while plans are published: an earlier
/// installer published its default plan from such a file. They must be
/// written out first, with the settings they were published with, or
/// `add` would take them off sale.
fn earlier_plans_written(state: &State, config: &Config, path: &Path) -> Result<(), String> {
    let earlier: Vec<_> = state.seller.plans.iter().filter(|r| !r.revoked).collect();
    if config.lists_plans() || earlier.is_empty() {
        return Ok(());
    }
    let blocks: Vec<String> = earlier
        .iter()
        .map(|r| edit::block(&r.settings.plan(&r.id)))
        .collect();
    Err(format!(
        "{} lists no plan, but an earlier run published these. Write them out as \
         [[plans]] with the settings they were published with, then run this again:\n\n{}",
        path.display(),
        blocks.join("\n").trim_end()
    ))
}

/// The plan ids the control config was last written with as for sale.
fn written_for_sale(state: &State) -> Vec<String> {
    state
        .seller
        .for_sale
        .clone()
        .unwrap_or_else(|| state.seller.plans.iter().map(|p| p.id.clone()).collect())
}

/// An earlier `add` of another plan, never published, is dropped (once
/// this command records its own); any other command under way must be
/// finished first. Answers whether `op` is this very command, resumed.
fn takes_over(state: &State, resumed: impl Fn(&PlanOp) -> bool) -> Result<bool, String> {
    match &state.seller.plan_op {
        None => Ok(false),
        Some(op) if resumed(op) => Ok(true),
        Some(PlanOp::Add { id, .. }) if state.seller.published(id).is_none() => Ok(false),
        Some(op) => Err(unfinished(op)),
    }
}

/// `sulam plan add`.
pub fn add(ctx: &mut Ctx, p: &Plan) -> Result<(), String> {
    let path = installed(ctx, true)?;
    let (text, config) = read(&path)?;
    plans_form(&config, &path)?;
    earlier_plans_written(&ctx.state, &config, &path)?;
    let installing = ctx.state.next_step().is_some();
    ctx.config = config.clone();
    let again = add_command(p);
    let symbol = ctx.state.token().symbol();
    let resumed = takes_over(&ctx.state, |op| {
        op.id() == p.id && matches!(op, PlanOp::Add { .. })
    })?;
    if resumed {
        if let Some(PlanOp::Add { settings, .. }) = &ctx.state.seller.plan_op
            && !settings.same_draft_as(p)
        {
            return Err(format!(
                "`sulam plan add` of plan {} was started with other values: {}",
                p.id,
                step9::shown(&settings.plan(&p.id), symbol)
            ));
        }
        sulam_core::outln!("Finishing the earlier `sulam plan add` of plan {}.", p.id);
    } else {
        // During the install, step 9 publishes the plans the file lists:
        // `add` then only adds the first one.
        if installing && !config.plans().is_empty() {
            return Err(format!(
                "the install has not finished ({} is next) and {} lists plans: run \
                 `sulam install --resume` first",
                Step::Plan,
                path.display()
            ));
        }
        config::check_plan_id(&p.id).map_err(|e| format!("--id {e}"))?;
        p.check("plan")?;
        if let Some(rec) = ctx.state.seller.published(&p.id) {
            return Err(format!(
                "plan id {:?} was published already ({}, {}). An id is used once, also \
                 after its plan is retired: choose a new one.",
                p.id,
                step9::shown(&rec.settings.plan(&rec.id), symbol),
                status(&ctx.state, &config, rec, crate::eravon::now())
            ));
        }
        if config.plans().iter().any(|q| q.id == p.id) {
            return Err(format!(
                "plan {:?} is in sulam.toml already but not published: `sulam install \
                 --resume` publishes it",
                p.id
            ));
        }
        // The file change is checked before anything is sent.
        let new_text = edit::append(&text, p);
        edit::check_append(&config, &text, &new_text, p).map_err(|r| {
            format!(
                "{}\nThen `sulam install --resume` publishes the plan (step 9).",
                r.say(&path)
            )
        })?;
    }

    // 1. Publish, once.
    if ctx.state.seller.published(&p.id).is_none() {
        // Revenue of the new offer goes to the split (docs/design/split.md,
        // "Payout address"): read back first, never set here. Stops,
        // before anything is asked or sent, if it is not.
        seller::split::recheck(ctx)?;
        step9::show(ctx, p, None);
        step9::warn_price(ctx, p, &again)?;
        seller::confirm_send_again(ctx, &format!("Publish plan {} on the chain", p.id), &again)?;
        ctx.state.seller.plan_op = Some(PlanOp::Add {
            id: p.id.clone(),
            settings: PlanSettings::of(p),
        });
        ctx.save()?;
        let s = seller::open(ctx)?;
        let mut windows = step9::Windows::default();
        step9::publish(ctx, &s, &mut windows, p, true, &again)?;
    } else if ctx
        .state
        .seller
        .published(&p.id)
        .is_some_and(|r| r.open_window_secs.is_none())
    {
        sulam_core::outln!("  Plan {} is published already; reading its offer.", p.id);
        let s = seller::open(ctx)?;
        let found = step9::read_window(ctx, &s, &mut step9::Windows::default(), &p.id)?;
        sulam_core::outln!(
            "  open window: {} after the buyer signs.",
            step9::span(found.window)
        );
    } else {
        sulam_core::outln!("  Plan {} is published already.", p.id);
    }

    // 2. The file, once.
    let (text, config) = read(&path)?;
    match config.plans().into_iter().find(|q| q.id == p.id) {
        Some(q) if PlanSettings::of(p).same_as(&q) => {
            sulam_core::outln!("  sulam.toml lists plan {} already.", p.id);
            ctx.config = config;
        }
        Some(q) => {
            return Err(format!(
                "sulam.toml lists plan {} as {}, but it was published as {}: set it back to \
                 what was published",
                p.id,
                step9::shown(&q, symbol),
                step9::shown(p, symbol)
            ));
        }
        None => {
            plans_form(&config, &path)?;
            let new_text = edit::append(&text, p);
            let new_config = edit::check_append(&config, &text, &new_text, p)
                .map_err(|r| format!("{}\nThen run {again} again.", r.say(&path)))?;
            let backup = edit::write(&path, &text, &new_text, crate::eravon::now(), |t| {
                edit::check_append(&config, &text, t, p)
                    .map(drop)
                    .map_err(|r| r.say(&path))
            })?;
            sulam_core::outln!(
                "  sulam.toml: plan {} added at the end; the old file is kept as {}.",
                p.id,
                backup.display()
            );
            ctx.config = new_config;
        }
    }

    // 3. The control server, once step 10 has set it up.
    if installing {
        ctx.state.seller.plan_op = None;
        ctx.save()?;
        sulam_core::outln!(
            "Plan {} is published. Run `sulam install --resume` to finish the install: \
             step 10 puts it on sale.",
            p.id
        );
        return Ok(());
    }
    service::rewrite_control(ctx)?;
    ctx.state.seller.plan_op = None;
    ctx.save()?;
    sulam_core::outln!("Plan {} is for sale, listed last in the shop.", p.id);
    Ok(())
}

/// `sulam plan retire`.
pub fn retire(ctx: &mut Ctx, id: &str, last: bool) -> Result<(), String> {
    let path = installed(ctx, false)?;
    let (text, config) = read(&path)?;
    plans_form(&config, &path)?;
    earlier_plans_written(&ctx.state, &config, &path)?;
    ctx.config = config.clone();
    let again = format!(
        "`sulam plan retire {id}{}`",
        if last { " --last" } else { "" }
    );
    let resumed = takes_over(&ctx.state, |op| op == &PlanOp::Retire { id: id.into() })?;
    let in_file = config.plans().iter().any(|p| p.id == id);
    let Some(rec) = ctx.state.seller.published(id).cloned() else {
        let only = if in_file {
            ": it is in sulam.toml only; take it out of the file"
        } else {
            ""
        };
        return Err(format!(
            "plan {id:?} was never published, so there is nothing to retire{only}"
        ));
    };
    let on_sale = written_for_sale(&ctx.state).iter().any(|p| p == id);
    let remaining: Vec<Plan> = config.plans().into_iter().filter(|p| p.id != id).collect();

    // The file change is checked before anything is sent.
    let change = if in_file {
        if remaining.is_empty() && !last {
            return Err(format!(
                "plan {id} is the last plan for sale: retired, the shop shows no plans. \
                 Give --last to retire it all the same."
            ));
        }
        let (new_text, lines) =
            edit::remove(&text, id, remaining.is_empty()).map_err(|r| r.say(&path))?;
        let new_config =
            edit::check_remove(&config, &new_text, id, lines).map_err(|r| r.say(&path))?;
        Some((new_text, lines, new_config))
    } else {
        None
    };

    // Whether the offer can still be paid: its expiry, read once.
    let now = crate::eravon::now();
    let mut session: Option<Session> = None;
    let expiry = match rec.expiry {
        _ if rec.revoked => None,
        Some(e) => Some(e),
        None => {
            let s = seller::open(ctx)?;
            let found = step9::read_window(ctx, &s, &mut step9::Windows::default(), id)
                .map_err(|e| format!("plan {id}: cannot read its offer's expiry: {e}"))?;
            session = Some(s);
            Some(found.expiry)
        }
    };
    let expired = expiry.is_some_and(|e| e <= now);
    let revoke = !rec.revoked && !expired;

    if !in_file && !on_sale && !revoke && !resumed {
        let how = if rec.revoked {
            "and its offer revoked"
        } else {
            "and its offer has expired"
        };
        sulam_core::outln!("Plan {id} is retired already, {how}.");
        return Ok(());
    }
    let symbol = ctx.state.token().symbol();
    sulam_core::outln!(
        "  Plan {id}: {}.",
        step9::shown(&rec.settings.plan(id), symbol)
    );
    if revoke {
        sulam_core::outln!(
            "  Its Eravon offer (product {}) is revoked: no new order can be paid through \
             it. Orders already paid keep working until they end.",
            rec.product
        );
        seller::confirm_send_again(
            ctx,
            &format!("Revoke plan {id}'s offer on the chain"),
            &again,
        )?;
    } else if expired && !rec.revoked {
        sulam_core::outln!(
            "  Its offer expired {}, so no new order can be paid for it: no revoke is sent.",
            date(expiry.unwrap_or_default())
        );
    }
    if resumed {
        sulam_core::outln!("Finishing the earlier `sulam plan retire {id}`.");
    }
    ctx.state.seller.plan_op = Some(PlanOp::Retire { id: id.into() });
    ctx.save()?;

    // 1. Off the shop.
    if let Some((_, _, c)) = &change {
        ctx.config = c.clone();
    }
    if on_sale {
        service::rewrite_control(ctx)?;
        sulam_core::outln!("  shop: plan {id} is no longer listed; orders for it keep working.");
    }

    // 2. The offer, revoked once.
    if revoke {
        let s = match session.take() {
            Some(s) => s,
            None => seller::open(ctx)?,
        };
        revoke_offer(ctx, &s, &rec, &again)?;
    }

    // 3. The file.
    if let Some((new_text, lines, _)) = &change {
        let backup = edit::write(&path, &text, new_text, now, |t| {
            edit::check_remove(&config, t, id, *lines)
                .map(drop)
                .map_err(|r| r.say(&path))
        })?;
        sulam_core::outln!(
            "  sulam.toml: plan {id}'s table (lines {} to {}) taken out; the old file is kept \
             as {}.",
            lines.0,
            lines.1,
            backup.display()
        );
    }
    ctx.state.seller.plan_op = None;
    ctx.save()?;
    sulam_core::outln!("Plan {id} is retired.");
    Ok(())
}

/// Revokes `rec`'s offer and records it at once.
fn revoke_offer(
    ctx: &mut Ctx,
    s: &Session,
    rec: &PublishedPlan,
    again: &str,
) -> Result<(), String> {
    // After the yes: the revoke, as one sequence with its record.
    let _held = s.hold()?;
    let verb = "seller-product-revoke";
    let tx = match s.call(verb, &[("--id", &rec.product), ("--send", "true")]) {
        Ok(out) => {
            if out.get("sent").and_then(Value::as_bool) != Some(true) {
                let why = out.get("why").map(Value::to_string).unwrap_or_default();
                return Err(format!("{verb}: not sent: {why}"));
            }
            Some(str_of(&out, "revoked").to_string())
        }
        // Revoked already, by an earlier run whose answer was lost.
        Err(e) if e.name() == "E_GOODS_NOTHING" => {
            sulam_core::outln!(
                "  Eravon has nothing to revoke for product {}: {e}.",
                rec.product
            );
            None
        }
        Err(e) => return Err(seller::said_again(verb, &e, again)),
    };
    if let Some(p) = ctx.state.seller.plans.iter_mut().find(|p| p.id == rec.id) {
        p.revoked = true;
    }
    ctx.state.seller.offers_ended(crate::eravon::now());
    ctx.save()?;
    match tx {
        Some(tx) if !tx.is_empty() => sulam_core::outln!("  revoked: {tx}"),
        _ => sulam_core::outln!("  revoked."),
    }
    Ok(())
}

/// `sulam plan list`: one line for each plan.
pub fn list(ctx: &mut Ctx) -> Result<Vec<String>, String> {
    if ctx.state.role() == Role::Node {
        return Err(
            "this server is a node only (--role node): plans are listed on its control server"
                .into(),
        );
    }
    let config = Config::load(ctx.state.config.as_deref())?;
    let now = crate::eravon::now();
    let orders = running_orders(ctx);
    let judges = judge_check(ctx);
    let symbol = ctx.state.token().symbol();
    let mut out = vec![format!(
        "Plans of this shop ({symbol} on {}), for sale first, in shop order:",
        ctx.state.network().name()
    )];
    let running = |id: &str| match &orders {
        Ok(m) => m.get(id).copied().unwrap_or(0).to_string(),
        Err(_) => "unknown".into(),
    };
    let file = config.plans();
    for p in &file {
        match ctx.state.seller.published(&p.id) {
            Some(rec) => out.push(
                row(&ctx.state, &config, rec, now, &running(&p.id))
                    + &resign_note(&judges, &rec.id),
            ),
            None => out.push(format!(
                "  {}  {}; in sulam.toml, not published yet (`sulam install --resume` \
                 publishes it)",
                p.id,
                step9::shown(p, symbol)
            )),
        }
    }
    for rec in &ctx.state.seller.plans {
        if !file.iter().any(|p| p.id == rec.id) {
            out.push(
                row(&ctx.state, &config, rec, now, &running(&rec.id))
                    + &resign_note(&judges, &rec.id),
            );
        }
    }
    if let Some(op) = &ctx.state.seller.plan_op {
        out.push(format!("Not finished: {}", unfinished(op)));
    }
    match &judges {
        Ok(j) => {
            out.extend(j.log_services.iter().map(|w| format!("Log services: {w}")));
            out.extend(j.failing.iter().map(|l| format!("Judge check: {l}")));
            if !j.resign.is_empty() {
                out.push(format!("To sign a plan's offers again: {}", j.fix));
            }
        }
        Err(e) => out.push(format!("Judge check: unknown ({e}).")),
    }
    if let Err(e) = &orders {
        out.push(format!("Running orders are unknown: {e}."));
    }
    Ok(out)
}

fn row(state: &State, config: &Config, rec: &PublishedPlan, now: u64, running: &str) -> String {
    let offer = match rec.expiry {
        Some(e) if e <= now => format!("offer expired {}", date(e)),
        Some(e) => format!("offer expires {}", date(e)),
        None => "offer expiry not read yet".into(),
    };
    format!(
        "  {}  {}; {}; {offer}; running orders: {running}",
        rec.id,
        step9::shown(&rec.settings.plan(&rec.id), state.token().symbol()),
        status(state, config, rec, now)
    )
}

/// For sale, waiting to be signed again, retired or revoked.
fn status(state: &State, config: &Config, rec: &PublishedPlan, now: u64) -> &'static str {
    if rec.revoked {
        "revoked"
    } else if state.stale_plans(config).contains(&rec.id) {
        "not for sale: it waits to be signed again (`sulam install --resume`)"
    } else if config.plans().iter().any(|p| p.id == rec.id)
        && written_for_sale(state).contains(&rec.id)
    {
        if rec.expiry.is_some_and(|e| e <= now) {
            "for sale, but its offer has expired"
        } else {
            "for sale"
        }
    } else if config.plans().iter().any(|p| p.id == rec.id) {
        "in sulam.toml, not in the shop yet"
    } else {
        "retired"
    }
}

/// The orders not ended yet, by plan id, as the control server answers
/// them (`sulam-control orders`: `orders[]` with `plan` and `status`,
/// server/control/src/admin.rs `order_row`). Refunded, expired, ended and
/// rejected orders do not count.
fn running_orders(ctx: &mut Ctx) -> Result<BTreeMap<String, usize>, String> {
    let out = service::as_sulam(
        ctx,
        &service::control_bin(),
        &["--config", paths::CONTROL_CONFIG, "orders"],
    )?;
    let v: Value = serde_json::from_str(&out)
        .map_err(|_| "`sulam-control orders` did not answer as expected".to_string())?;
    let rows = v
        .get("orders")
        .and_then(Value::as_array)
        .ok_or("`sulam-control orders` listed no orders field")?;
    let mut m = BTreeMap::new();
    for o in rows {
        let ended = matches!(
            o.get("status").and_then(Value::as_str),
            Some("refunded" | "expired" | "ended" | "rejected")
        );
        if let (false, Some(plan)) = (ended, o.get("plan").and_then(Value::as_str)) {
            *m.entry(plan.to_string()).or_insert(0) += 1;
        }
    }
    Ok(m)
}

/// The control server's last judge check, as `sulam-control queue`
/// answers it (`judges`, server/control/src/judges.rs `status`).
struct Judges {
    /// One line for each candidate that did not pass.
    failing: Vec<String>,
    /// (plan id, the judge's label) for each plan whose offers name a
    /// judge's old document (`needs_resign`).
    resign: Vec<(String, String)>,
    fix: String,
    /// The same answer's warning about the log services Eravon asks
    /// (`log_services`, server/control/src/log_services.rs), if any: hosts
    /// only.
    log_services: Option<String>,
}

fn judge_check(ctx: &mut Ctx) -> Result<Judges, String> {
    let out = service::as_sulam(
        ctx,
        &service::control_bin(),
        &["--config", paths::CONTROL_CONFIG, "queue"],
    )?;
    let v: Value = serde_json::from_str(&out)
        .map_err(|_| "`sulam-control queue` did not answer as expected".to_string())?;
    let j = v
        .get("judges")
        .ok_or("`sulam-control queue` has no judge check")?;
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let rows = |k: &str| {
        j.get(k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let failing = rows("judges")
        .iter()
        .filter(|r| text(r, "result") != "pass")
        .map(|r| {
            let failed: Vec<String> = r
                .get("failed")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(String::from))
                .collect();
            format!(
                "{} {} ({}): {}{}",
                text(r, "kind"),
                text(r, "address"),
                text(r, "label"),
                text(r, "result"),
                if failed.is_empty() {
                    String::new()
                } else {
                    format!(": {}", failed.join("; "))
                }
            )
        })
        .collect();
    let mut resign = Vec::new();
    let mut fix = String::new();
    for r in rows("needs_resign") {
        fix = text(&r, "fix");
        for p in r
            .get("plans")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(p) = p.as_str() {
                resign.push((p.to_string(), text(&r, "label")));
            }
        }
    }
    Ok(Judges {
        failing,
        resign,
        fix,
        log_services: v["log_services"]["warning"].as_str().map(String::from),
    })
}

/// Added to a plan's row when its offers name a judge's old document.
fn resign_note(judges: &Result<Judges, String>, id: &str) -> String {
    let Ok(j) = judges else {
        return String::new();
    };
    let who: Vec<&str> = j
        .resign
        .iter()
        .filter(|(p, _)| p == id)
        .map(|(_, l)| l.as_str())
        .collect();
    if who.is_empty() {
        return String::new();
    }
    format!(
        "; needs_resign: its offers name an old document of {}",
        who.join(", ")
    )
}

/// `YYYY-MM-DD HH:MM UTC`.
fn date(secs: u64) -> String {
    let s = crate::download::stamp(secs);
    format!(
        "{}-{}-{} {}:{} UTC",
        &s[0..4],
        &s[4..6],
        &s[6..8],
        &s[9..11],
        &s[11..13]
    )
}

#[cfg(test)]
mod tests;
