//! Steps 4–9 of the setup flow: the Eravon seller seat
//! (docs/design/installer.md, "Setup flow"; docs/design/eravon.md).
//!
//! Every step runs `eravon` as the `sulam` user, with the control server's
//! data root and `HOME` (see `crate::eravon`). The vault passcode stays in
//! `/etc/sulam/control/eravon.pass` (root:root 0600); for each step the
//! installer copies it into a 0600 file owned by `sulam` in a 0700 folder on
//! /run, hands that file's path to `--passcode-file`, and deletes it when the
//! step ends.
//!
//! Each step that sends a transaction (6, 7, 9) first shows what it will
//! send and asks yes or no (AGENTS.md, "Do" 7), unless
//! `install.confirm_transactions = false`.

pub mod chain;
pub mod funding;
pub mod judges;
pub mod key;
pub mod opening;
pub mod payout_key;
pub mod plan;
pub mod split;
pub mod split_check;

use std::path::Path;
use std::time::Duration;

use serde_json::Value;
use sulam_core::Network;

use crate::eravon::{Fail, Seat};
use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::secret::{SecretDir, SecretFile};
use crate::system;

/// Seconds one `eravon` run may take: a sending verb waits up to 60 s for
/// its receipt by default (CLI-SCHEMA.md §8 `--wait`), and reads go to
/// several nodes.
const ERAVON_TIMEOUT: Duration = Duration::from_secs(300);

/// USDC's address on each network, as Eravon's token table has it
/// (../eravon/crates/eravon-literals/src/constants.rs,
/// `SETTLEMENT_TOKENS_SEPOLIA`, `…_OP`, `…_ETHEREUM`; Base: v0.1.5
/// `SETTLEMENT_TOKENS_BASE`).
pub fn usdc(network: Network) -> &'static str {
    match network {
        Network::Sepolia => "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238",
        Network::Base => "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
        Network::OpMainnet => "0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85",
        Network::EthereumMainnet => "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
    }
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
    /// `eravon <verb>` with the passcode file.
    pub fn call(&self, verb: &str, args: &[(&str, &str)]) -> Result<Value, Fail> {
        self.seat
            .call(verb, args, self.pass.as_ref().map(SecretFile::path))
    }
}

/// The seat, without the passcode. Makes the control server's state
/// directory and the Eravon data root (0700, owned by `sulam`) if missing.
pub fn seat(ctx: &mut Ctx) -> Result<Seat, String> {
    if ctx.runner.is_dry() {
        return Err(format!(
            "{} is set: a dry run stops here, before anything runs `eravon`",
            paths::ROOT_ENV
        ));
    }
    let user = system::lookup_user(ctx.runner)?
        .ok_or_else(|| format!("the {} user does not exist (step 2)", system::USER))?;
    for dir in [paths::VAR_CONTROL, paths::ERAVON_DATA] {
        let p = ctx.root.path(dir);
        fsutil::ensure_dir(&p, 0o700).map_err(|e| format!("{}: {e}", p.display()))?;
        std::os::unix::fs::chown(&p, Some(user.0), Some(user.1))
            .map_err(|e| format!("chown {}: {e}", p.display()))?;
    }
    let bin = ctx
        .eravon_bin
        .clone()
        .unwrap_or_else(|| ctx.root.path(paths::BIN_DIR).join("eravon"));
    Ok(Seat {
        bin,
        data: ctx.root.path(paths::ERAVON_DATA),
        home: ctx.root.path(paths::VAR_CONTROL),
        user: Some(user),
        timeout: ERAVON_TIMEOUT,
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
    if !ctx.config.install.confirm_transactions {
        sulam_core::outln!(
            "  install.confirm_transactions = false in sulam.toml: sending without asking."
        );
        return Ok(());
    }
    if !ctx.term.interactive() {
        return Err(format!(
            "{what} needs a yes at a terminal. Run `sulam install --resume` on a \
             terminal, or set install.confirm_transactions = false in sulam.toml."
        ));
    }
    if ctx.term.yes(&format!("{what}?")) {
        Ok(())
    } else {
        Err(format!(
            "nothing sent: you said no to: {what}. `sulam install --resume` asks again."
        ))
    }
}

/// Words for an `eravon` refusal in a step's error.
pub fn said(verb: &str, e: &Fail) -> String {
    let hint = match e {
        Fail::Refused { exit: 3, .. } => {
            "; it was sent, and whether it landed is not known yet. \
             `sulam install --resume` runs it again, and Eravon first asks the \
             chain about the earlier send (CLI-SCHEMA.md §12)"
        }
        Fail::Refused { exit: 4, .. } => {
            "; Eravon could not reach the chain or its data; try again"
        }
        _ if e.name() == "E_VAULT_DEAD" => {
            "; the vault took five wrong passcodes and is locked \
             (../eravon/docs/manual.en.md §3.1); restore it from the recovery words"
        }
        _ => "",
    };
    format!("{verb}: {e}{hint}")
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

    /// A runner that knows the `sulam` user and lets every other command pass.
    pub fn runner() -> Script {
        Script::new(|cmd| match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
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
            let mut s = State::new(Role::All, Network::Sepolia, None);
            if with_seller {
                s.seller.address = Some(SELLER.into());
            }
            s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::usdc;
    use sulam_core::Network;

    #[test]
    fn usdc_by_network() {
        assert_eq!(
            usdc(Network::Base),
            "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"
        );
        assert_eq!(
            usdc(Network::Sepolia),
            "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238"
        );
        // One address per network, none shared.
        let mut all: Vec<_> = Network::ALL.into_iter().map(usdc).collect();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), Network::ALL.len());
    }
}
