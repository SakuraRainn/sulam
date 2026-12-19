//! Step 6: the payout key (docs/design/installer.md, "Setup flow", step 6;
//! docs/design/split.md, "Payout").
//!
//! A secp256k1 key of its own, apart from the seller key, that the control
//! server's daily payout signs `distribute()` and `withdraw(recipient)` with.
//! It only ever holds ETH for gas: the split pays only its fixed recipients,
//! so this key cannot move revenue anywhere else.
//!
//! - Made from the kernel's random source (`getrandom(2)`) and written once
//!   to `/etc/sulam/control/payout.key` (root:root 0600, atomically), as
//!   `0x` and 64 hex digits. systemd hands a copy to the payout service only
//!   (`LoadCredential=payout.key`, `crate::system::units::payout`); the key
//!   is never on a command line, in the environment, a log or the state.
//! - A rerun keeps the key that is there and never makes another: ETH may
//!   already sit on its address. A file that does not hold a key stops the
//!   step instead of being replaced.
//! - The address (public) is recorded in the install state and printed,
//!   with the note that it needs a little ETH for gas. Nothing checks that
//!   it got some: the first payout that finds none fails and says so.
//! - An unattended install does check ([`funded`]): a payout key with no
//!   ETH stops step 6 waiting for the owner (exit code 3,
//!   docs/design/unattended.md#funding-is-a-clean-stop), as step 5 does.

use sulam_core::eth::{self, Key};

use crate::fsutil;
use crate::install::{Ctx, Stop};
use crate::paths;
use crate::secret;
use crate::seller::chain::MakeReader;
use crate::seller::split_check;

/// Makes the payout key unless it is there; answers its address (EIP-55).
pub fn ensure(ctx: &mut Ctx) -> Result<String, String> {
    let path = ctx.root.path(paths::PAYOUT_KEY);
    let (key, made) = if path.exists() {
        let mut bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let key = std::str::from_utf8(&bytes).ok().and_then(Key::from_hex);
        // The copy of the key is overwritten before it is dropped.
        bytes.fill(0);
        let key = key.ok_or_else(|| {
            format!(
                "{} does not hold a key (0x and 64 hex digits). If no ETH was sent to \
                 its address, remove it and run again; otherwise put the key back.",
                paths::PAYOUT_KEY
            )
        })?;
        (key, false)
    } else {
        let dir = ctx.root.path(paths::ETC_CONTROL);
        fsutil::ensure_dir(&dir, 0o755).map_err(|e| format!("{}: {e}", dir.display()))?;
        let key = Key::generate(secret::fill)?;
        let mut text = key.secret_hex().into_bytes();
        text.push(b'\n');
        let written = fsutil::write_atomic(&path, &text, 0o600)
            .map_err(|e| format!("{}: {e}", path.display()));
        text.fill(0);
        written?;
        (key, true)
    };
    let address = eth::checksum(&key.address());
    drop(key);
    if made {
        sulam_core::outln!(
            "  payout key: {address}, made, in {} (root only).",
            paths::PAYOUT_KEY
        );
    } else {
        sulam_core::outln!("  payout key: {address} (made earlier).");
    }
    sulam_core::outln!(
        "  It sends the split's daily payout and only ever needs a little ETH for gas: \
         send some to {address}. It cannot move the revenue; the split pays only its \
         recipients."
    );
    ctx.state.seller.payout_key_address = Some(address.clone());
    Ok(address)
}

/// An unattended step 6: the payout key must hold some ETH, read from the
/// chain (Eravon's nodes for it, else `[control] rpc_urls`) through the
/// reader `reader` makes. None: [`Stop::Waiting`].
pub fn funded(ctx: &mut Ctx, reader: &MakeReader) -> Result<(), Stop> {
    let address = ctx
        .state
        .seller
        .payout_key_address
        .clone()
        .ok_or("no payout key recorded; step 6 makes it")?;
    let endpoints = match split_check::endpoints(ctx) {
        Ok(e) => e,
        Err(_) if !ctx.config.control.rpc_urls.is_empty() => ctx.config.control.rpc_urls.clone(),
        Err(e) => return Err(format!("cannot read the payout key's ETH: {e}").into()),
    };
    let wei = reader(ctx, endpoints)
        .balance(&address)
        .map_err(|e| format!("cannot read the payout key's ETH: {e}"))?;
    if wei == 0 {
        return Err(Stop::Waiting(format!(
            "the payout key {address} holds no ETH. It pays the gas of the daily payout \
             and needs only a little: send some ETH to {address} on {}, then run \
             `sulam install --resume --unattended`.",
            ctx.state.network().name()
        )));
    }
    sulam_core::outln!(
        "  payout key: holds {} ETH.",
        crate::config::decimal(wei, 18)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::{TestDir, mode_of};
    use crate::preflight::Role;
    use crate::runner::Script;
    use crate::state::State;
    use sulam_core::Network;

    fn run(t: &TestDir) -> (Result<String, String>, State) {
        let root = t.root();
        let mut r = Script::ok();
        let mut ctx = Ctx::for_test(&root, State::new(Role::All, Network::Sepolia, None), &mut r);
        let res = ensure(&mut ctx);
        (res, ctx.state)
    }

    #[test]
    fn made_once_private_and_kept_on_a_rerun() {
        let t = TestDir::new("payout-key");
        let (res, st) = run(&t);
        let address = res.unwrap();
        assert_eq!(
            st.seller.payout_key_address.as_deref(),
            Some(address.as_str())
        );
        let path = t.root().path(paths::PAYOUT_KEY);
        assert_eq!(mode_of(&path).unwrap(), 0o600);
        let text = std::fs::read_to_string(&path).unwrap();
        let key = Key::from_hex(&text).unwrap();
        assert_eq!(eth::checksum(&key.address()), address);
        // Only the address goes into the state, never the key.
        let state = serde_json::to_string(&st).unwrap();
        assert!(!state.contains(text.trim().trim_start_matches("0x")));

        let (again, st) = run(&t);
        assert_eq!(again.unwrap(), address, "the same key");
        assert_eq!(
            st.seller.payout_key_address.as_deref(),
            Some(address.as_str())
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    struct Holds(u128);

    impl crate::seller::chain::ChainRead for Holds {
        fn balance(&self, _: &str) -> Result<u128, String> {
            Ok(self.0)
        }
        fn code(&self, _: &str) -> Result<Vec<u8>, String> {
            unreachable!()
        }
        fn call(&self, _: &str, _: &[u8]) -> Result<Vec<u8>, String> {
            unreachable!()
        }
        fn creation(&self, _: &str) -> Result<Option<crate::seller::chain::Creation>, String> {
            unreachable!()
        }
    }

    #[test]
    fn unattended_a_payout_key_without_eth_waits_for_the_owner() {
        let t = TestDir::new("payout-key-eth");
        let root = t.root();
        let mut r = Script::ok();
        let mut st = State::new(Role::All, Network::Sepolia, None);
        st.unattended = true;
        st.seller.payout_key_address = Some("0x00000000000000000000000000000000000000a5".into());
        let mut ctx = Ctx::for_test(&root, st, &mut r);
        // No Eravon home here: the endpoints come from [control] rpc_urls.
        ctx.config.control.rpc_urls = vec!["https://rpc.example.org/KEY".into()];
        let asked = std::cell::RefCell::new(Vec::new());
        let e = funded(&mut ctx, &|_, urls| {
            asked.borrow_mut().push(urls);
            Box::new(Holds(0))
        })
        .unwrap_err();
        assert_eq!(e.exit_code(), 3);
        let m = e.to_string();
        assert!(
            m.contains("0x00000000000000000000000000000000000000a5 holds no ETH"),
            "{m}"
        );
        assert!(m.contains("--resume --unattended"), "{m}");
        assert_eq!(asked.borrow()[0], ["https://rpc.example.org/KEY"]);
        funded(&mut ctx, &|_, _| Box::new(Holds(5_000_000_000_000_000))).unwrap();
    }

    #[test]
    fn a_file_without_a_key_is_not_replaced() {
        let t = TestDir::new("payout-key-bad");
        let path = t.root().path(paths::PAYOUT_KEY);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "not a key\n").unwrap();
        let (res, st) = run(&t);
        assert!(res.unwrap_err().contains("does not hold a key"));
        assert_eq!(st.seller.payout_key_address, None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a key\n");
    }
}
