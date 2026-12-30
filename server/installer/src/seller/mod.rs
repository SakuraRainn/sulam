//! Steps 4–9 of the setup flow: the Eravon seller seat
//! (docs/design/installer.md, "Setup flow"; docs/design/eravon.md).
//!
//! Every step runs `eravon` as the seller-key helper's user (`sulam-eravon`),
//! with the helper's data root and `HOME` (see `crate::eravon`). The vault
//! passcode stays in `/etc/sulam/control/eravon.pass` (root:root 0600); for
//! each step the installer copies it into a 0600 file owned by that user in
//! a 0700 folder on /run, hands that file's path to `--passcode-file`, and
//! deletes it when the step ends.
//!
//! Each step that sends a transaction (6, 7, 9) first shows what it will
//! send and asks yes or no (AGENTS.md, "Do" 7), unless
//! `install.confirm_transactions = false`.

pub mod chain;
pub mod factory;
pub mod funding;
pub mod gas;
pub mod judges;
pub mod key;
pub mod log_index;
pub mod opening;
pub mod payout_key;
pub mod plan;
pub mod resign;
pub mod split;
pub mod split_check;

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::eravon::{Answered, Fail, Seat};
use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::secret::{SecretDir, SecretFile};
use crate::system;

/// Seconds one `eravon` run may take: a sending verb waits up to 60 s for
/// its receipt by default (CLI-SCHEMA.md §8 `--wait`), and reads go to
/// several nodes.
const ERAVON_TIMEOUT: Duration = Duration::from_secs(300);

/// The address of the install's token (`--token`) on its network
/// (sulam_core::Token::address, from Eravon's token table).
pub fn token_address(ctx: &Ctx) -> &'static str {
    ctx.state.token().address(ctx.state.network())
}

/// The seller seat, opened with its passcode for one step.
pub struct Session {
    pub seat: Seat,
    /// Holds the passcode copy (and any other secret file of the step);
    /// emptied and removed on drop.
    pub dir: SecretDir,
    pass: Option<SecretFile>,
}

impl Session {
    /// The data root's writer lock for a sequence of runs ([`Seat::hold`]).
    /// Never across a question to the operator.
    pub fn hold(&self) -> Result<crate::eravon::Hold, String> {
        self.seat.hold().map_err(|e| e.to_string())
    }

    /// `eravon <verb>` with the passcode file.
    pub fn call(&self, verb: &str, args: &[(&str, &str)]) -> Result<Value, Fail> {
        self.seat
            .call(verb, args, self.pass.as_ref().map(SecretFile::path))
    }

    /// [`Session::call`] for a verb that can answer recovery words.
    pub fn call_words(&self, verb: &str, args: &[(&str, &str)]) -> Answered {
        self.seat
            .call_words(verb, args, self.pass.as_ref().map(SecretFile::path))
    }
}

/// The seat, without the passcode. Makes the control server's state
/// directory (0700, owned by `sulam`), and the helper's folder and the
/// Eravon data root (0700, owned by the helper's user) if missing. Refuses
/// while the data root is still at its old place: `sulam install
/// --resume` moves it first (`system::eravon_move`), so no run makes a new
/// empty home beside it.
pub fn seat(ctx: &mut Ctx) -> Result<Seat, String> {
    if ctx.runner.is_dry() {
        return Err(format!(
            "{} is set: a dry run stops here, before anything runs `eravon`",
            paths::ROOT_ENV
        ));
    }
    // Also while a move is unfinished: Eravon v0.1.5 lets a read run with
    // a HOME that has no machine mark and lays a new mark there, which
    // would then stand in the way of the old mark the move brings.
    if ctx.root.path(paths::OLD_ERAVON_DATA).exists()
        || ctx.root.path(paths::ERAVON_MOVE_MARK).exists()
    {
        return Err(format!(
            "the Eravon data root has not finished moving from {} to {} for the \
             seller-key helper: run `sulam install --resume` first, which moves it",
            paths::OLD_ERAVON_DATA,
            paths::ERAVON_DATA
        ));
    }
    let sulam = system::lookup_user(ctx.runner)?
        .ok_or_else(|| format!("the {} user does not exist (step 2)", system::USER))?;
    let user = system::lookup_eravon_user(ctx.runner)?
        .ok_or_else(|| format!("the {} user does not exist (step 2)", system::ERAVON_USER))?;
    for (dir, owner) in [
        (paths::VAR_CONTROL, sulam),
        (paths::ERAVON_HOME, user),
        (paths::ERAVON_DATA, user),
    ] {
        let p = ctx.root.path(dir);
        fsutil::ensure_dir(&p, 0o700).map_err(|e| format!("{}: {e}", p.display()))?;
        std::os::unix::fs::chown(&p, Some(owner.0), Some(owner.1))
            .map_err(|e| format!("chown {}: {e}", p.display()))?;
    }
    let bin = ctx
        .eravon_bin
        .clone()
        .unwrap_or_else(|| ctx.root.path(paths::BIN_DIR).join("eravon"));
    Ok(Seat {
        bin,
        data: ctx.root.path(paths::ERAVON_DATA),
        home: ctx.root.path(paths::ERAVON_HOME),
        user: Some(user),
        timeout: ERAVON_TIMEOUT,
        lock: Some(sulam_core::writer_lock::path_for(
            &ctx.root.path(paths::ERAVON_DATA),
        )),
        lock_wait: crate::eravon::WRITER_WAIT,
    })
}

/// A folder for this step's secret files, owned by the seat's user.
pub fn secret_dir(ctx: &Ctx, seat: &Seat) -> Result<SecretDir, String> {
    SecretDir::new(ctx.root.path(paths::SECRETS), seat.user)
}

/// The seat with its passcode (from `/etc/sulam/control/eravon.pass`).
pub fn open(ctx: &mut Ctx) -> Result<Session, String> {
    let seat = seat(ctx)?;
    let dir = secret_dir(ctx, &seat)?;
    let pass = read_passcode(&ctx.root.path(paths::ERAVON_PASS))?;
    let pass = dir.write("eravon.pass", &pass)?;
    Ok(Session {
        seat,
        dir,
        pass: Some(pass),
    })
}

/// The seat opened with `passcode` instead of the one in
/// `/etc/sulam/control/eravon.pass`: for the hand-back, which tells which
/// of two passcodes opens the vault.
pub fn open_with(ctx: &mut Ctx, passcode: &str) -> Result<Session, String> {
    let seat = seat(ctx)?;
    let dir = secret_dir(ctx, &seat)?;
    let pass = dir.write("eravon.pass", passcode)?;
    Ok(Session {
        seat,
        dir,
        pass: Some(pass),
    })
}

fn read_passcode(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| {
        format!(
            "cannot read the vault passcode {} ({e}); step 4 writes it",
            path.display()
        )
    })
}

/// The seller address step 4 recorded.
pub fn seller_address(ctx: &Ctx) -> Result<String, String> {
    ctx.state
        .seller
        .address
        .clone()
        .ok_or_else(|| "no seller address recorded; step 4 makes the seller key".into())
}

/// The chain id, as `--chain` takes it.
pub fn chain(ctx: &Ctx) -> String {
    ctx.state.network().chain_id().to_string()
}

/// The nodes Eravon's home lists for chain `id` in a `seller-chain-list`
/// answer (CLI-SCHEMA.md, `<seat>-chain-list`): `chains[].nodes` of the
/// entry whose `chainId` is `id`.
pub fn nodes_of(listed: &Value, id: u64) -> Vec<String> {
    listed["chains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["chainId"].as_u64() == Some(id))
        .flat_map(|c| c["nodes"].as_array().cloned().unwrap_or_default())
        .filter_map(|n| n.as_str().map(str::to_string))
        .collect()
}

/// Asks yes or no before an on-chain transaction (AGENTS.md, "Do" 7).
/// `what` has already been shown. With `install.confirm_transactions =
/// false` it says so and goes on.
pub fn confirm_send(ctx: &mut Ctx, what: &str) -> Result<(), String> {
    confirm_send_again(ctx, what, "`sulam install --resume`")
}

/// [`confirm_send`], naming `again` as the command that asks again.
pub fn confirm_send_again(ctx: &mut Ctx, what: &str, again: &str) -> Result<(), String> {
    if !ctx.config.install.confirm_transactions {
        sulam_core::outln!(
            "  install.confirm_transactions = false in sulam.toml: sending without asking."
        );
        return Ok(());
    }
    if !ctx.term.interactive() {
        return Err(format!(
            "{what} needs a yes at a terminal. Run {again} on a terminal, or set \
             install.confirm_transactions = false in sulam.toml."
        ));
    }
    if ctx.term.yes(&format!("{what}?")) {
        Ok(())
    } else {
        Err(format!(
            "nothing sent: you said no to: {what}. {again} asks again."
        ))
    }
}

/// Words for an `eravon` refusal in a step's error.
pub fn said(verb: &str, e: &Fail) -> String {
    said_again(verb, e, "`sulam install --resume`")
}

/// [`said`], naming `again` as the command that runs a send again.
pub fn said_again(verb: &str, e: &Fail, again: &str) -> String {
    let hint = match e {
        _ if e.unkept() => format!(
            "; it was sent and it is on the chain, but Eravon could not keep its record \
             (is the disk full?). Do not send it by hand; free some space, then {again} \
             reads the chain and goes on"
        ),
        Fail::Refused { exit: 3, .. } => format!(
            "; it was sent, and whether it landed is not known yet. \
             {again} runs it again, and Eravon first asks the \
             chain about the earlier send (CLI-SCHEMA.md §12)"
        ),
        Fail::Refused { exit: 4, .. } => {
            "; Eravon could not reach the chain or its data; try again".into()
        }
        Fail::Busy(_) => format!(" ({again})"),
        _ if e.name() == "E_VAULT_DEAD" => "; the vault took five wrong passcodes and is locked \
             (../eravon/docs/manual.en.md §3.1); restore it from the recovery words"
            .into(),
        _ => String::new(),
    };
    format!("{verb}: {e}{hint}")
}

#[cfg(test)]
mod seat_tests {
    use super::*;
    use crate::fsutil::TestDir;
    use crate::preflight::Role;
    use crate::state::State;

    #[test]
    fn no_eravon_runs_until_the_data_root_has_moved() {
        let t = TestDir::new("seat-move");
        let root = t.root();
        let mut r = testing::runner();
        let mut ctx = Ctx::for_test(
            &root,
            State::new(Role::All, sulam_core::Network::Sepolia, None),
            &mut r,
        );
        let old = root.path(paths::OLD_ERAVON_DATA);
        std::fs::create_dir_all(&old).unwrap();
        let e = seat(&mut ctx).err().unwrap();
        assert!(e.contains("sulam install --resume"), "{e}");
        // Cut off after the data root moved: still refused.
        std::fs::remove_dir(&old).unwrap();
        let mark = root.path(paths::ERAVON_MOVE_MARK);
        std::fs::create_dir_all(mark.parent().unwrap()).unwrap();
        std::fs::write(&mark, "running\n").unwrap();
        let e = seat(&mut ctx).err().unwrap();
        assert!(e.contains("sulam install --resume"), "{e}");
        assert!(!root.path(paths::ERAVON_HOME).join(".local").exists());
        std::fs::remove_file(&mark).unwrap();
        assert!(seat(&mut ctx).is_ok());
    }
}

#[cfg(test)]
pub mod testing {
    //! Steps 4–9 on the fake `eravon`, in a test root.
    use super::*;
    use crate::eravon::testing::Fake;
    use crate::fsutil::TestDir;
    use crate::preflight::Role;
    use crate::runner::{Output, Script};
    use crate::state::State;

    /// A passwd line for `sulam` with the uid and gid running the tests.
    pub fn me_passwd() -> String {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata("/proc/self").unwrap();
        format!(
            "sulam:x:{}:{}::/nonexistent:/usr/sbin/nologin\n",
            m.uid(),
            m.gid()
        )
    }

    /// A passwd line for the helper's user, with the uid and gid running
    /// the tests.
    pub fn me_eravon_passwd() -> String {
        me_passwd().replacen("sulam:", "sulam-eravon:", 1)
    }

    /// The passwd line `getent passwd <name>` (the command `cmd`) answers
    /// for one of Sulam's side users, with the uid and gid running the
    /// tests.
    pub fn me_passwd_of(cmd: &str) -> String {
        let name = cmd.trim_start_matches("getent passwd ");
        me_passwd().replacen("sulam:", &format!("{name}:"), 1)
    }

    /// A runner that knows the `sulam` user and lets every other command pass.
    pub fn runner() -> Script {
        Script::new(|cmd| match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.starts_with("getent passwd sulam-") => {
                Output::code(0, &crate::seller::testing::me_passwd_of(c))
            }
            _ => Output::code(0, ""),
        })
    }

    pub const SELLER: &str = "0x98e503f35d0a019cb0a251ad243a4ccfcf371f46";

    /// A test root with the fake seat, the passcode file and (unless `fresh`)
    /// the seller address recorded.
    pub struct World {
        pub t: TestDir,
        pub fake: Fake,
    }

    impl World {
        pub fn new(tag: &str, with_seller: bool) -> World {
            let t = TestDir::new(tag);
            let fake = Fake::new(&t.0);
            if with_seller {
                let pass = t.root().path(paths::ERAVON_PASS);
                std::fs::create_dir_all(pass.parent().unwrap()).unwrap();
                std::fs::write(&pass, "Ab3dE7gH").unwrap();
            }
            World { t, fake }
        }

        pub fn state(&self, with_seller: bool) -> State {
            let mut s = State::new(Role::All, sulam_core::Network::Sepolia, None);
            if with_seller {
                s.seller.address = Some(SELLER.into());
            }
            s
        }
    }
}
