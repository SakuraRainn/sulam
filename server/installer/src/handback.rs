//! `sudo sulam hand-back` (docs/design/unattended.md#hand-back): run by the
//! owner, in their own SSH session, on a terminal, after an unattended
//! install. Until it is done whoever had root (an agent) holds the seller
//! key; it moves the shop to a key only the owner has seen the words of,
//! then opens the shop. It can also run after a terminal install, for an
//! owner who wants a fresh key.
//!
//! Each step is recorded in the install state (`State::hand_back`) as it
//! finishes, so a cut-off run continues where it stopped and sends nothing
//! twice. Every transaction is asked for on the terminal, whatever
//! `install.confirm_transactions` says: the owner is there.
//!
//! The steps, as Eravon 0.1.5 lets them run. The design's order (make the
//! new key with `--continue false`, move the token to it, then rotate)
//! does not work with Eravon 0.1.5, so the order here differs; see the
//! steps below.
//!
//! 1. **Take root back.** Lists the SSH keys in root's and the install
//!    user's `authorized_keys` (the user an unattended install recorded,
//!    else `SUDO_USER`) and removes those the owner names, each file
//!    rewritten atomically with its mode and owner. Then `passwd root` on
//!    the terminal; the installer never sees the password. Each part is
//!    skipped only by an explicit answer.
//! 2. **Rotate.** The control server is stopped first, so nothing else uses
//!    the vault while its key and passcode change. `seller-vault-rotate
//!    --continue true` lists the rotation (CLI-SCHEMA.md:1187; listing
//!    keys `old`, `unfinished`, `orders`, `offers`, `deposits`, `cases`,
//!    `refused`, `txs`, `txsAtMost`); after a yes, the same with
//!    `--leave-coins true --send true` makes the new key and runs it.
//!    - `--continue true`, not `false`: with `false` and `--send true`
//!      Eravon makes a separate new identity and hands nothing on
//!      (crates/eravon-cli/src/vaultverbs/rotateverb.rs:183 `fresh` when
//!      not `keep`; rotate.rs:1958 `fresh` calls `add_new`, a new
//!      identity with its own words, and switches the seat to it), and
//!      without `--send true` it makes nothing at all (rotateverb.rs:
//!      171-178 answers only `continue`, `old`, `unfinished`). The new key
//!      of a rotation is made inside the sending run (rotate.rs:1448
//!      `continue_on` → `resume_new` → `make_new`, accounts.rs:230
//!      `next_words`), so its address is not known before it.
//!    - `--leave-coins true`: the seller key holds the token for deposits,
//!      and without it Eravon refuses before making anything
//!      (`E_V_ROTATE_HELD`, rotate.rs:274 `held_gate`; rotateverb.rs:181-182
//!      skips the gate with it; CLI-SCHEMA.md:1456). The token is moved
//!      after the rotation, by step 4.
//!    - The answer's `phrase` (rotateverb.rs:205, present when this run
//!      made the key) is shown once, on the terminal only, and three words
//!      are asked back; it never reaches the state, a log or an error. A
//!      run that only continued an earlier one answers none: step 3 then
//!      asks Eravon for the words.
//!    - `left` not empty: the rotation is part way. It is reported and a
//!      rerun continues it; Eravon records each chain's progress ("a run
//!      again does only the chains left", CLI-SCHEMA.md:1187). Eravon 0.1.7
//!      answers it as a refusal that keeps its members, `new` and `phrase`
//!      among them (v0.1.7 rotateverb.rs `sent_answer`); they are read the
//!      same way.
//!    - A run cut off before its answer was read may have finished. Eravon
//!      then lists the new key as the one to rotate, and 0.1.7 refuses a
//!      send with `E_V_ROTATE_NOTHING_LEFT`. It counts as done only when the
//!      state says this hand-back sent it (`rotate_sent`): a rotation
//!      someone else finished leaves them the words of the key in office.
//! 3. **New words** (only when step 2 did not show them):
//!    `seller-vault-phrase --address <new>` (CLI-SCHEMA.md:1179), shown and
//!    asked back as above.
//! 4. **Move what the old key holds.** `seller-wallet-former-move --former
//!    <old> --token <token>` lists the moves; after a yes, `--send true`
//!    moves the token, then the ETH, to the new key (CLI-SCHEMA.md:1250;
//!    crates/eravon-cli/src/buyer/actions.rs:376-436). Nothing to move
//!    (`E_P7_AMOUNT`), or only ETH that does not cover the fee of moving it
//!    (`E_P7_FORMER_FEE`, v0.1.7 CLI-SCHEMA.md:1136), is done.
//! 5. **Set the payout again.** After a yes, `seller-payout-set --address
//!    <split> --again <split> --who <new>` (CLI-SCHEMA.md:1188;
//!    vaultverbs.rs:283-298): a key made by rotating pays out to itself.
//! 6. **New vault passcode.** A new passcode goes to
//!    `/etc/sulam/control/eravon.pass.new` (root 0600) first, the state
//!    records that it is being handed over, then `seller-vault-passcode
//!    --new-passcode-file … --again-file …` (CLI-SCHEMA.md:1172, file forms
//!    :17 rule 8 and crates/eravon-cli/src/args.rs:161), then the file is
//!    renamed over `eravon.pass`. A rerun after a cut between the two
//!    tries the new passcode once with `seller-vault-unlock`
//!    (CLI-SCHEMA.md:1171): it opens the vault (finish the rename) or it is
//!    wrong (`E_VAULT_PASSCODE`, one wrong try counted; change it again).
//!    Then `/root/sulam-recovery-words.txt` is deleted: its words no
//!    longer open anything.
//! 7. **Let Eravon draw the deposits.** The allowance of step 7 of the
//!    install belongs to the old key: an ERC-20 allowance is the giving
//!    address's (../eravon v0.1.5 base/docs/eravon-standard-v1.md §7a), and
//!    the rotation sets none for the new key (crates/eravon-cli/src/
//!    vaultverbs/rotate.rs:1817 `fund_new` stops when the seller key is its
//!    own vault, `ways.own`). Without it every `buyer-open` is refused and
//!    nobody can buy. After a yes, `seller-fund-setup --address <new>`
//!    sets it, as step 7 does (`seller::opening::allow`; the amount is
//!    `[vault] allowance`); already there, nothing is sent. It comes after
//!    step 6, which settles which passcode opens the vault, and before any
//!    plan is published. A state from 0.0.3 has no record of this step, so
//!    the next run does it, also when that hand-back had finished; the
//!    control server is then left running.
//! 8. **Publish the plans.** An unattended install published none at step
//!    9 (`Seller::plans_wait`): no offer that can take payment is signed by
//!    the key whoever ran it had. Each plan of sulam.toml not published yet
//!    is published now, under the new key, after its own yes on the
//!    terminal, as step 9 does it (`seller::plan`), and recorded at once:
//!    a rerun does not publish it again. After a terminal install every
//!    plan is published already and nothing is sent. First the payout
//!    address in force is read back (`seller::split::recheck`): if it is
//!    not the split, nothing is published.
//! 9. **Open the shop.** The new seller address goes into the install
//!    state, the unattended mark is cleared, the control config is written
//!    again without `not_open` and with the plans for sale, the control
//!    server restarts with the new passcode, and sending is turned on
//!    (`service::open_shop`). The
//!    control config names no seller address: the control server signs
//!    with the seat's current key, which the rotation made the new one.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::{Config, TOKEN_DECIMALS, decimal};
use crate::eravon::{Answered, Fail, str_of};
use crate::fsutil;
use crate::install::Ctx;
use crate::paths::{self, Root};
use crate::preflight::{self, Role};
use crate::runner;
use crate::secret::{self, Phrase};
use crate::seller::{self, key, said_again};
use crate::service::{self, Probe};
use crate::state::{HandBack, HandStep, State};
use crate::system::units;
use crate::term::{Term, Tty};

/// What to run to carry on.
const AGAIN: &str = "`sudo sulam hand-back`";

/// Root's `authorized_keys`.
const ROOT_KEYS: &str = "/root/.ssh/authorized_keys";

fn title(s: HandStep) -> &'static str {
    match s {
        HandStep::Root => "Hand-back 1 (Take root back)",
        HandStep::Rotate => "Hand-back 2 (Rotate the seller key)",
        HandStep::Confirm => "Hand-back 3 (New recovery words)",
        HandStep::Move => "Hand-back 4 (Move what the old key holds)",
        HandStep::Payout => "Hand-back 5 (Set the payout again)",
        HandStep::Lock => "Hand-back 6 (New vault passcode)",
        HandStep::Allow => "Hand-back 7 (Let Eravon draw the deposits)",
        HandStep::Plans => "Hand-back 8 (Publish the plans)",
        HandStep::Open => "Hand-back 9 (Open the shop)",
    }
}

const STEPS: [HandStep; 9] = [
    HandStep::Root,
    HandStep::Rotate,
    HandStep::Confirm,
    HandStep::Move,
    HandStep::Payout,
    HandStep::Lock,
    HandStep::Allow,
    HandStep::Plans,
    HandStep::Open,
];

/// What comes from outside the install state: the real probe of step 9
/// and `SUDO_USER`. Tests give their own.
pub struct Outside<'a> {
    pub probe: &'a mut dyn Probe,
    pub sudo_user: Option<String>,
}

/// Runs the hand-back on this server, as root, on a terminal.
pub fn run() -> Result<(), String> {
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
    if !Tty.interactive() {
        return Err(no_terminal());
    }
    let state = State::load(&root.path(paths::STATE))?.ok_or_else(|| {
        format!(
            "no install is recorded in {}: the hand-back runs on a control server set up \
             with `sulam install`",
            paths::STATE
        )
    })?;
    let config = Config::load(state.config.as_deref())?;
    let mut system = runner::System;
    let mut dry = runner::DryRun;
    let runner: &mut dyn runner::Runner = if root.is_system() {
        &mut system
    } else {
        &mut dry
    };
    let mut ctx = Ctx::new(&root, runner, config, state, Box::new(Tty));
    let sudo_user = std::env::var("SUDO_USER").ok();
    run_on(
        &mut ctx,
        &mut Outside {
            probe: &mut service::Net,
            sudo_user,
        },
    )
}

fn no_terminal() -> String {
    "the hand-back shows new recovery words and asks before each transaction: run \
     `sudo sulam hand-back` yourself, on a terminal, in your own SSH session (not \
     through a script or an agent)"
        .into()
}

/// The hand-back on `ctx`.
pub fn run_on(ctx: &mut Ctx, out: &mut Outside) -> Result<(), String> {
    if !ctx.term.interactive() {
        return Err(no_terminal());
    }
    ready(&ctx.state)?;
    let hb = ctx.state.hand_back.get_or_insert_with(HandBack::default);
    if hb.old.is_none() {
        hb.old = ctx.state.seller.address.clone();
    }
    ctx.save()?;
    crate::unattended::remind(ctx.root);
    sulam_core::outln!(
        "The hand-back moves the shop to a new seller key whose recovery words only you \
         see. Run it to the end now: until the rotation is done, whoever holds the old \
         key can rotate it to a key of their own, and that cannot be undone."
    );
    // A finished hand-back of 0.0.3 lacks step 7 only: the shop is open and
    // stays so, as nothing after it would start the control server again.
    let was_open = hand(ctx).is_done(HandStep::Open);
    let mut stopped = false;
    for step in STEPS {
        if hand(ctx).is_done(step) {
            sulam_core::outln!("{}: done earlier.", title(step));
            continue;
        }
        sulam_core::outln!("{}", title(step));
        if !was_open && !stopped && step != HandStep::Root && step != HandStep::Open {
            stop_control(ctx).map_err(|e| failed(step, was_open, &e))?;
            stopped = true;
        }
        let res = match step {
            HandStep::Root => take_root(ctx, out.sudo_user.as_deref()),
            HandStep::Rotate => rotate(ctx),
            HandStep::Confirm => confirm(ctx),
            HandStep::Move => move_former(ctx),
            HandStep::Payout => payout(ctx),
            HandStep::Lock => passcode(ctx),
            HandStep::Allow => allowance(ctx),
            HandStep::Plans => plans(ctx),
            HandStep::Open => open(ctx, out.probe),
        };
        res.map_err(|e| failed(step, was_open, &e))?;
        hand(ctx).mark_done(step);
        ctx.save()?;
        sulam_core::outln!("{}: done.", title(step));
    }
    let new = hand(ctx).new.clone().unwrap_or_default();
    sulam_core::outln!(
        "The hand-back is done. The shop is open and sells with the seller key {new}; the \
         recovery words you wrote down are its only copy outside this server."
    );
    Ok(())
}

/// The error of `step`, with what to do next. `was_open`: the shop was open
/// before this run, and the control server was not stopped.
fn failed(step: HandStep, was_open: bool, e: &str) -> String {
    let mut m = format!(
        "{} failed: {e}\nFix the cause, then run {AGAIN} again.",
        title(step)
    );
    if !was_open && step != HandStep::Root && step != HandStep::Open {
        m.push_str(&format!(
            " The control server stays stopped until the hand-back finishes ({AGAIN} \
             continues where it stopped)."
        ));
    }
    m
}

fn hand<'a>(ctx: &'a mut Ctx) -> &'a mut HandBack {
    ctx.state.hand_back.get_or_insert_with(HandBack::default)
}

/// The install the hand-back works on: a control server whose install
/// has finished, with no `sulam plan` command half done.
fn ready(state: &State) -> Result<(), String> {
    if state.role() == Role::Node {
        return Err(
            "this server is a node only (--role node): it holds no seller key; run the \
             hand-back on its control server"
                .into(),
        );
    }
    if let Some(next) = state.next_step() {
        return Err(format!(
            "the install has not finished ({next} is next): run `sudo sulam install \
             --resume` first"
        ));
    }
    if let Some(op) = &state.seller.plan_op {
        return Err(op.unfinished());
    }
    Ok(())
}

/// Asks yes or no before a transaction, always, on the terminal.
fn ask_send(ctx: &mut Ctx, what: &str) -> Result<(), String> {
    if ctx.term.yes(&format!("{what}?")) {
        Ok(())
    } else {
        Err(format!(
            "nothing sent: you said no to: {what}. {AGAIN} asks again."
        ))
    }
}

// ---------------------------------------------------------------------
// 1. Take root back
// ---------------------------------------------------------------------

/// One key line of an `authorized_keys` file.
struct KeyLine {
    file: usize,
    line: usize,
    shown: String,
}

/// An `authorized_keys` file and who owns it.
struct KeysFile {
    path: PathBuf,
    shown: String,
    text: String,
    mode: u32,
    owner: (u32, u32),
}

fn take_root(ctx: &mut Ctx, sudo_user: Option<&str>) -> Result<(), String> {
    let mut files = Vec::new();
    if let Some(f) = keys_file(&ctx.root.path(ROOT_KEYS), ROOT_KEYS.into())? {
        files.push(f);
    } else {
        sulam_core::outln!("  {ROOT_KEYS}: none.");
    }
    let user = match (&ctx.state.install_user, sudo_user) {
        (Some(u), _) => Some(u.clone()),
        (None, Some(u)) if !u.is_empty() && u != "root" => {
            sulam_core::outln!("  The install did not record its user; taking the sudo user, {u}.");
            Some(u.to_string())
        }
        _ => None,
    };
    if let Some(u) = &user {
        match home_of(ctx, u)? {
            Some(home) => {
                let shown = format!("{}/.ssh/authorized_keys", home.trim_end_matches('/'));
                if shown != ROOT_KEYS {
                    match keys_file(&ctx.root.path(&shown), shown.clone())? {
                        Some(f) => files.push(f),
                        None => sulam_core::outln!("  {shown}: none."),
                    }
                }
            }
            None => sulam_core::outln!("  The user {u} has no home on this server."),
        }
    }
    remove_keys(ctx, &files)?;
    set_password(ctx)
}

/// Reads an `authorized_keys` file; `None` when there is none.
fn keys_file(path: &Path, shown: String) -> Result<Option<KeysFile>, String> {
    use std::os::unix::fs::MetadataExt;
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{shown}: {e}")),
    };
    if !meta.file_type().is_file() {
        return Err(format!(
            "{shown} is not a plain file (a link?); look at it yourself, then run {AGAIN} \
             again"
        ));
    }
    let text = fs::read_to_string(path).map_err(|e| format!("{shown}: {e}"))?;
    Ok(Some(KeysFile {
        path: path.to_path_buf(),
        shown,
        text,
        mode: meta.mode() & 0o7777,
        owner: (meta.uid(), meta.gid()),
    }))
}

/// The home folder of `user` (`getent passwd`, field 6).
fn home_of(ctx: &mut Ctx, user: &str) -> Result<Option<String>, String> {
    if ctx.runner.is_dry() {
        return Ok(None);
    }
    let out = ctx.runner.run("getent", &["passwd", user])?;
    if out.code == Some(2) {
        return Ok(None);
    }
    if !out.success() {
        return Err(format!(
            "`getent passwd {user}` failed: {}",
            out.stderr.trim()
        ));
    }
    let f: Vec<&str> = out.stdout.lines().next().unwrap_or("").split(':').collect();
    match f.get(5) {
        Some(h) if f.len() == 7 && f[0] == user && h.starts_with('/') => Ok(Some(h.to_string())),
        _ => Err(format!("unexpected `getent passwd {user}` output")),
    }
}

/// A key line as listed: its type, the end of the key, its comment. Options
/// before the type are left out.
fn describe(line: &str) -> String {
    let words: Vec<&str> = line.split_whitespace().collect();
    let at = words
        .iter()
        .position(|w| w.starts_with("ssh-") || w.starts_with("ecdsa-") || w.starts_with("sk-"));
    match at {
        Some(i) => {
            let blob = words.get(i + 1).copied().unwrap_or("");
            let tail: String = blob
                .chars()
                .rev()
                .take(12)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            let comment = words.get(i + 2..).map(|c| c.join(" ")).unwrap_or_default();
            format!("{} …{tail} {comment}", words[i])
                .trim_end()
                .to_string()
        }
        None => line.chars().take(60).collect(),
    }
}

fn key_lines(files: &[KeysFile]) -> Vec<KeyLine> {
    let mut out = Vec::new();
    for (fi, f) in files.iter().enumerate() {
        for (li, l) in f.text.lines().enumerate() {
            let t = l.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            out.push(KeyLine {
                file: fi,
                line: li,
                shown: describe(t),
            });
        }
    }
    out
}

/// Asks which keys to remove until the owner names some (and says yes to
/// them) or says "none".
fn remove_keys(ctx: &mut Ctx, files: &[KeysFile]) -> Result<(), String> {
    let keys = key_lines(files);
    if keys.is_empty() {
        sulam_core::outln!("  No SSH key is listed.");
        return Ok(());
    }
    sulam_core::outln!("  SSH keys that can log in to this server:");
    for (n, k) in keys.iter().enumerate() {
        sulam_core::outln!("    {:>2}. {}  ({})", n + 1, k.shown, files[k.file].shown);
    }
    sulam_core::outln!(
        "  Remove the agent's keys and any you do not know. Keep the one you logged in \
         with, or you cannot log in with it again."
    );
    let picked = loop {
        let a = ctx
            .term
            .ask("Numbers of the keys to remove, with spaces between, or \"none\": ")
            .ok_or("no answer; no key was removed")?;
        if a.trim().eq_ignore_ascii_case("none") {
            sulam_core::outln!("  SSH keys: all kept, as you said.");
            return Ok(());
        }
        let nums: Result<Vec<usize>, ()> = a
            .split_whitespace()
            .map(|w| match w.parse::<usize>() {
                Ok(n) if (1..=keys.len()).contains(&n) => Ok(n - 1),
                _ => Err(()),
            })
            .collect();
        let mut nums = match nums {
            Ok(v) if !v.is_empty() => v,
            _ => {
                sulam_core::outln!("  Give numbers from 1 to {}, or none.", keys.len());
                continue;
            }
        };
        nums.sort_unstable();
        nums.dedup();
        for &n in &nums {
            sulam_core::outln!("    remove {:>2}. {}", n + 1, keys[n].shown);
        }
        if nums.len() == keys.len() {
            sulam_core::outln!("  That is every key: no key will log in to this server.");
        }
        if ctx.term.yes(&format!("Remove these {} keys?", nums.len())) {
            break nums;
        }
    };
    for (fi, f) in files.iter().enumerate() {
        let drop: Vec<usize> = picked
            .iter()
            .map(|&n| &keys[n])
            .filter(|k| k.file == fi)
            .map(|k| k.line)
            .collect();
        if drop.is_empty() {
            continue;
        }
        let mut kept: Vec<&str> = f
            .text
            .lines()
            .enumerate()
            .filter(|(i, _)| !drop.contains(i))
            .map(|(_, l)| l)
            .collect();
        let mut text = kept.join("\n");
        if !kept.is_empty() {
            text.push('\n');
        }
        kept.clear();
        fsutil::write_atomic_owned(&f.path, text.as_bytes(), f.mode, f.owner)
            .map_err(|e| format!("{}: {e}", f.shown))?;
        sulam_core::outln!("  {}: {} key(s) removed.", f.shown, drop.len());
    }
    Ok(())
}

/// `passwd root` on the terminal, or skipped by the owner's answer.
fn set_password(ctx: &mut Ctx) -> Result<(), String> {
    loop {
        let a = ctx
            .term
            .ask("Set a new root password now with passwd? Type yes, or skip: ")
            .ok_or("no answer; the root password was not changed")?;
        match a.trim().to_ascii_lowercase().as_str() {
            "skip" => {
                sulam_core::outln!("  root password: not changed, as you said.");
                return Ok(());
            }
            "yes" | "y" => break,
            _ => sulam_core::outln!("  Type yes or skip."),
        }
    }
    // passwd reads the password from the terminal itself.
    match ctx.runner.run_tty("passwd", &["root"])? {
        Some(0) => {
            sulam_core::outln!("  root password: changed.");
            Ok(())
        }
        code => Err(format!(
            "passwd did not change the password ({})",
            code.map_or("killed by a signal".into(), |c| format!("exit {c}"))
        )),
    }
}

// ---------------------------------------------------------------------
// 2. Rotate, 3. New words
// ---------------------------------------------------------------------

/// Stops the control server and the seller-key helper so nothing else
/// uses the vault while its key and passcode change: before the first of
/// steps 2–8 a run does, so a rerun after a reboot stops them again. Step 9
/// starts them, the helper with the new passcode.
fn stop_control(ctx: &mut Ctx) -> Result<(), String> {
    ctx.runner
        .run_ok("systemctl", &["stop", units::CONTROL, units::ERAVON])?;
    sulam_core::outln!("  control server: stopped until the hand-back finishes.");
    Ok(())
}

/// A count in a listing: an array's length, or a number.
fn count(v: &Value, key: &str) -> u64 {
    match &v[key] {
        Value::Array(a) => a.len() as u64,
        Value::Number(n) => n.as_u64().unwrap_or(0),
        _ => 0,
    }
}

fn rotate(ctx: &mut Ctx) -> Result<(), String> {
    let s = seller::open(ctx)?;
    let listed = s
        .call("seller-vault-rotate", &[("--continue", "true")])
        .map_err(|e| said_again("seller-vault-rotate", &e, AGAIN))?;
    let refused = listed["refused"].as_array().cloned().unwrap_or_default();
    if !refused.is_empty() {
        let why: Vec<String> = refused
            .iter()
            .map(|r| {
                format!(
                    "{} seat: {} ({})",
                    str_of(r, "seat"),
                    str_of(r, "name"),
                    str_of(r, "why")
                )
            })
            .collect();
        return Err(format!(
            "Eravon would not rotate every seat of this key: {}. Nothing was sent.",
            why.join("; ")
        ));
    }
    let in_office = str_of(&listed, "old").to_ascii_lowercase();
    if listed["unfinished"] != Value::Bool(true) && finished_before(ctx, &in_office)? {
        return Ok(());
    }
    sulam_core::outln!(
        "  The rotation of the seller key {}{}:",
        str_of(&listed, "old"),
        if listed["unfinished"] == Value::Bool(true) {
            " (an earlier run is part way; this continues it)"
        } else {
            ""
        }
    );
    sulam_core::outln!(
        "    running orders: {}, published offers: {}, deposits: {}, judge cases: {}",
        count(&listed, "orders"),
        count(&listed, "offers"),
        count(&listed, "deposits"),
        count(&listed, "cases")
    );
    sulam_core::outln!(
        "    transactions: {} expected, at most {}, paid in ETH by the old key.",
        count(&listed, "txs"),
        count(&listed, "txsAtMost")
    );
    sulam_core::outln!(
        "    Offers are registered for the new key, not signed again: they keep their \
         terms and links. No offer is revoked. The token stays on the old key until step 4."
    );
    ask_send(
        ctx,
        &format!(
            "Send the rotation (at most {} transactions)",
            count(&listed, "txsAtMost")
        ),
    )?;
    // Recorded before Eravon is asked: a cut from here on is found again.
    let ours = hand(ctx).rotate_sent;
    hand(ctx).rotate_sent = true;
    ctx.save()?;
    let Answered { answer, phrase } = s.call_words(
        "seller-vault-rotate",
        &[
            ("--continue", "true"),
            ("--leave-coins", "true"),
            ("--send", "true"),
        ],
    );
    drop(s);
    let (v, refused) = match answer {
        Ok(v) => (v, None),
        Err(e) if e.name() == NOTHING_LEFT => {
            hand(ctx).rotate_sent = ours;
            ctx.save()?;
            return if finished_before(ctx, &in_office)? {
                Ok(())
            } else {
                Err(turned_by_another(&in_office))
            };
        }
        Err(e) => {
            let said = said_again("seller-vault-rotate", &e, AGAIN);
            match e {
                // Part way: the new key exists, whatever is left.
                Fail::Refused { members, .. } if !str_of(members.get(), "new").is_empty() => {
                    (members.get().clone(), Some(said))
                }
                _ => return Err(said),
            }
        }
    };
    let new = str_of(&v, "new").to_ascii_lowercase();
    if new.is_empty() {
        return Err("seller-vault-rotate answered no new key".into());
    }
    let hb = hand(ctx);
    if let Some(had) = &hb.new
        && !had.eq_ignore_ascii_case(&new)
    {
        return Err(format!(
            "the rotation answered the new key {new}, but an earlier run recorded {had}. \
             Nothing more is done: check `eravon seller-vault-accounts` before going on"
        ));
    }
    hb.new = Some(new.clone());
    ctx.save()?;
    sulam_core::outln!("  new seller key: {new}");
    for t in v["sent"].as_array().into_iter().flatten() {
        sulam_core::outln!(
            "    sent {} on chain {}: {}",
            str_of(t, "what"),
            t["chainId"],
            str_of(t, "tx")
        );
    }
    if let Some(on) = v["leftOn"].as_array().filter(|a| !a.is_empty()) {
        let coins: Vec<&str> = on.iter().filter_map(Value::as_str).collect();
        sulam_core::outln!("  left on the old key for step 4: {}", coins.join(", "));
    }
    let left = v["left"].as_array().cloned().unwrap_or_default();
    if left.is_empty() && refused.is_none() {
        // Done before the words are asked back: a rerun after words that
        // were not confirmed sends nothing again (step 3 shows them).
        hand(ctx).mark_done(HandStep::Rotate);
        hand(ctx).rotate_sent = false;
        ctx.save()?;
    }
    // The words first: they exist now, whatever else is left.
    if let Some(p) = phrase {
        show_words(ctx, &p)?;
        hand(ctx).mark_done(HandStep::Confirm);
        ctx.save()?;
    }
    if !left.is_empty() {
        let why: Vec<String> = left
            .iter()
            .map(|l| format!("{} ({})", str_of(l, "id"), str_of(l, "why")))
            .collect();
        return Err(format!(
            "the rotation is not finished: {}. What was sent stays sent; a run again does \
             only what is left",
            why.join("; ")
        ));
    }
    refused.map_or(Ok(()), Err)
}

/// Eravon 0.1.7 has nothing of the last rotation left to do.
const NOTHING_LEFT: &str = "E_V_ROTATE_NOTHING_LEFT";

/// Whether an earlier run of this hand-back finished the rotation without
/// reading its answer: it handed the rotation over, and `in_office`, the key
/// Eravon now has, is not the old one. Then the new key is recorded and the
/// step is done; step 3 asks Eravon for its words.
fn finished_before(ctx: &mut Ctx, in_office: &str) -> Result<bool, String> {
    let old = recorded_old(ctx)?;
    if !hand(ctx).rotate_sent || in_office.is_empty() || in_office.eq_ignore_ascii_case(&old) {
        return Ok(false);
    }
    if let Some(had) = hand(ctx).new.clone()
        && !had.eq_ignore_ascii_case(in_office)
    {
        return Err(turned_by_another(in_office));
    }
    hand(ctx).new = Some(in_office.to_string());
    hand(ctx).mark_done(HandStep::Rotate);
    hand(ctx).rotate_sent = false;
    ctx.save()?;
    sulam_core::outln!(
        "  An earlier run finished the rotation: the new seller key is {in_office}. \
         Nothing was sent now."
    );
    Ok(true)
}

fn turned_by_another(in_office: &str) -> String {
    format!(
        "the seller key was rotated to {in_office}, and not by this hand-back. Whoever did \
         it has that key's recovery words. Nothing was sent: do not open the shop with \
         this key"
    )
}

/// Shows the new words once and asks three back.
fn show_words(ctx: &mut Ctx, p: &Phrase) -> Result<(), String> {
    key::confirm_words(
        ctx,
        &p.list(),
        "\n  The new seller key's 12 recovery words. Write them on paper, in order.\n  \
         They are shown this once and are not stored by Sulam. Anyone who has\n  \
         them controls the seller key. The old words stop mattering once the\n  \
         hand-back is done.\n\n",
        "the words were not confirmed",
        "the new recovery words were not confirmed. `sudo sulam hand-back` shows them \
         again.",
    )
}

fn confirm(ctx: &mut Ctx) -> Result<(), String> {
    let new = recorded_new(ctx)?;
    let s = seller::open(ctx)?;
    let Answered { answer, phrase } = s.call_words("seller-vault-phrase", &[("--address", &new)]);
    drop(s);
    answer.map_err(|e| said_again("seller-vault-phrase", &e, AGAIN))?;
    let phrase = phrase.ok_or("seller-vault-phrase answered no words")?;
    show_words(ctx, &phrase)
}

fn recorded_new(ctx: &mut Ctx) -> Result<String, String> {
    hand(ctx)
        .new
        .clone()
        .ok_or_else(|| "no new seller key recorded; step 2 makes it".into())
}

fn recorded_old(ctx: &mut Ctx) -> Result<String, String> {
    hand(ctx)
        .old
        .clone()
        .ok_or_else(|| "no old seller key recorded".into())
}

// ---------------------------------------------------------------------
// 4. Move, 5. Payout
// ---------------------------------------------------------------------

/// A move of `seller-wallet-former-move`: the token (in its units) or ETH
/// (`token` empty).
fn shown_move(m: &Value, symbol: &str) -> String {
    let amount: u128 = str_of(m, "amount").parse().unwrap_or(0);
    if str_of(m, "token").is_empty() {
        format!("{} ETH", decimal(amount, 18))
    } else {
        format!("{} {symbol}", decimal(amount, TOKEN_DECIMALS))
    }
}

/// Only ETH is left on the former key, and less than the fee of moving it.
const FEE_NOT_COVERED: &str = "E_P7_FORMER_FEE";

fn only_dust(old: &str) {
    sulam_core::outln!(
        "  What is left on the old key {old} is less than the fee of moving it; it stays there."
    );
}

fn move_former(ctx: &mut Ctx) -> Result<(), String> {
    let old = recorded_old(ctx)?;
    let new = recorded_new(ctx)?;
    let token = seller::token_address(ctx).to_string();
    let symbol = ctx.state.token().symbol();
    let s = seller::open(ctx)?;
    let args = [("--former", old.as_str()), ("--token", token.as_str())];
    let listed = match s.call("seller-wallet-former-move", &args) {
        Ok(v) => v,
        Err(e) if e.name() == "E_P7_AMOUNT" => {
            sulam_core::outln!("  The old key {old} holds nothing to move.");
            return Ok(());
        }
        Err(e) if e.name() == FEE_NOT_COVERED => {
            only_dust(&old);
            return Ok(());
        }
        Err(e) => return Err(said_again("seller-wallet-former-move", &e, AGAIN)),
    };
    let moves: Vec<String> = listed["moves"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| shown_move(m, symbol))
        .collect();
    sulam_core::outln!(
        "  The old key {old} holds {}; it moves to the new key {new}, the token first.",
        moves.join(" and ")
    );
    ask_send(ctx, "Move it to the new key")?;
    let mut all = args.to_vec();
    all.push(("--send", "true"));
    let v = match s.call("seller-wallet-former-move", &all) {
        Ok(v) => v,
        Err(e) if e.name() == FEE_NOT_COVERED => {
            only_dust(&old);
            return Ok(());
        }
        Err(e) => return Err(said_again("seller-wallet-former-move", &e, AGAIN)),
    };
    for m in v["moved"].as_array().into_iter().flatten() {
        sulam_core::outln!("    moved {}: {}", shown_move(m, symbol), str_of(m, "tx"));
    }
    Ok(())
}

fn payout(ctx: &mut Ctx) -> Result<(), String> {
    let new = recorded_new(ctx)?;
    let split = ctx
        .state
        .seller
        .split
        .clone()
        .ok_or("no split recorded; step 6 of the install sets it")?;
    sulam_core::outln!(
        "  A key made by rotating pays out to itself: the split {split} becomes the \
         payout address of the new key {new} again, for offers signed from now on."
    );
    ask_send(ctx, "Set the split as the new key's payout address")?;
    let s = seller::open(ctx)?;
    let v = s
        .call(
            "seller-payout-set",
            &[("--address", &split), ("--again", &split), ("--who", &new)],
        )
        .map_err(|e| said_again("seller-payout-set", &e, AGAIN))?;
    sulam_core::outln!("  payout address: {}.", str_of(&v, "payout"));
    Ok(())
}

// ---------------------------------------------------------------------
// 6. New vault passcode
// ---------------------------------------------------------------------

/// `E_VAULT_PASSCODE`: a wrong passcode (CLI-SCHEMA.md:137).
fn wrong_passcode(e: &Fail) -> bool {
    e.name() == "E_VAULT_PASSCODE"
}

/// Whether Eravon surely did not change the passcode: it refused the call
/// (misuse or a denial). Not when it did not answer or ran past its time.
fn surely_unchanged(e: &Fail) -> bool {
    matches!(e, Fail::Misuse(_) | Fail::Refused { exit: 1, .. })
}

fn passcode(ctx: &mut Ctx) -> Result<(), String> {
    let live = ctx.root.path(paths::ERAVON_PASS);
    let side = ctx.root.path(paths::ERAVON_PASS_NEW);
    let mut done = false;
    if hand(ctx).lock_sent {
        done = which_opens(ctx, &side, &live)?;
    }
    if !done {
        change(ctx, &side, &live)?;
    }
    let words = ctx.root.path(paths::RECOVERY_WORDS);
    if fs::symlink_metadata(&words).is_ok() {
        secret::wipe(&words);
        sulam_core::outln!(
            "  {}: deleted; its words no longer open the shop's key.",
            paths::RECOVERY_WORDS
        );
    }
    Ok(())
}

/// After a cut while the new passcode was being handed to Eravon: whether
/// it is in force (then the side file takes `eravon.pass`'s place).
fn which_opens(ctx: &mut Ctx, side: &Path, live: &Path) -> Result<bool, String> {
    let Some(new) = read_side(side)? else {
        // Never written, or already renamed into place.
        hand(ctx).lock_sent = false;
        ctx.save()?;
        return Ok(false);
    };
    let s = seller::seat(ctx)?;
    let listed = s
        .call("seller-vault-list", &[], None)
        .map_err(|e| said_again("seller-vault-list", &e, AGAIN))?;
    let wrong = listed["wrongCount"].as_u64().unwrap_or(0);
    if wrong >= 3 {
        return Err(format!(
            "the vault counts {wrong} wrong passcodes; after five it locks for good. \
             Nothing was tried. Find which of {} and {} opens it before going on",
            paths::ERAVON_PASS,
            paths::ERAVON_PASS_NEW
        ));
    }
    sulam_core::outln!(
        "  An earlier run was cut off while changing the passcode: trying the new one."
    );
    let s = seller::open_with(ctx, &new)?;
    let tried = s.call("seller-vault-unlock", &[]);
    drop(s);
    match tried {
        Ok(_) => {
            fsutil::rename_durable(side, live).map_err(|e| format!("{}: {e}", live.display()))?;
            hand(ctx).lock_sent = false;
            ctx.save()?;
            sulam_core::outln!(
                "  vault passcode: the new one is in force, now in {}.",
                paths::ERAVON_PASS
            );
            Ok(true)
        }
        Err(e) if wrong_passcode(&e) => {
            sulam_core::outln!(
                "  The new passcode does not open the vault (one wrong try counted): the old \
                 one is still in force. Changing it now."
            );
            hand(ctx).lock_sent = false;
            ctx.save()?;
            Ok(false)
        }
        Err(e) => Err(said_again("seller-vault-unlock", &e, AGAIN)),
    }
}

/// The side file's passcode, if it holds one.
fn read_side(side: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(side) {
        Ok(p) if secret::passcode_ok(&p) => Ok(Some(p)),
        Ok(_) => Err(format!(
            "{} does not hold a passcode of 8 letters or digits; look at it before going on",
            paths::ERAVON_PASS_NEW
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", paths::ERAVON_PASS_NEW)),
    }
}

fn change(ctx: &mut Ctx, side: &Path, live: &Path) -> Result<(), String> {
    let new = match read_side(side)? {
        Some(p) => p,
        None => {
            let p = secret::passcode()?;
            fsutil::write_atomic(side, p.as_bytes(), 0o600)
                .map_err(|e| format!("{}: {e}", side.display()))?;
            p
        }
    };
    // Recorded before Eravon is asked: a cut from here on is found again.
    hand(ctx).lock_sent = true;
    ctx.save()?;
    let s = seller::open(ctx)?;
    let a = s.dir.write("new.pass", &new)?;
    let b = s.dir.write("again.pass", &new)?;
    let (pa, pb) = (
        a.path().display().to_string(),
        b.path().display().to_string(),
    );
    let changed = s.call(
        "seller-vault-passcode",
        &[("--new-passcode-file", &pa), ("--again-file", &pb)],
    );
    drop((a, b, s));
    match changed {
        Ok(v) if v["changed"] == Value::Bool(true) => {}
        Ok(_) => {
            hand(ctx).lock_sent = false;
            ctx.save()?;
            return Err("seller-vault-passcode answered that nothing changed".into());
        }
        Err(e) => {
            if surely_unchanged(&e) {
                hand(ctx).lock_sent = false;
                ctx.save()?;
            }
            return Err(said_again("seller-vault-passcode", &e, AGAIN));
        }
    }
    fsutil::rename_durable(side, live).map_err(|e| format!("{}: {e}", live.display()))?;
    hand(ctx).lock_sent = false;
    ctx.save()?;
    sulam_core::outln!(
        "  vault passcode: changed, in {} (root only).",
        paths::ERAVON_PASS
    );
    Ok(())
}

// ---------------------------------------------------------------------
// 7. Allowance, 8. Publish the plans, 9. Open the shop
// ---------------------------------------------------------------------

fn allowance(ctx: &mut Ctx) -> Result<(), String> {
    let new = recorded_new(ctx)?;
    let s = seller::open(ctx)?;
    seller::opening::allow(ctx, &s, Some(&new), AGAIN, ask_send)?;
    Ok(())
}

fn plans(ctx: &mut Ctx) -> Result<(), String> {
    // The seat signs with its current key, the new one; recorded first so
    // all that follows names it.
    ctx.state.seller.address = Some(recorded_new(ctx)?);
    ctx.save()?;
    // Revenue of every offer signed now goes to the split
    // (docs/design/split.md#payout-address): read back, never set here.
    seller::split::recheck(ctx)?;
    seller::plan::publish_at_hand_back(ctx, AGAIN)
}

fn open(ctx: &mut Ctx, probe: &mut dyn Probe) -> Result<(), String> {
    let new = recorded_new(ctx)?;
    ctx.state.seller.address = Some(new);
    ctx.state.unattended = false;
    ctx.save()?;
    service::open_shop(ctx, probe)
}

#[cfg(test)]
mod tests;
