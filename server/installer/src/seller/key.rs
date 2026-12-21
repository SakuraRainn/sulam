//! Step 4: seller key (docs/design/installer.md, "Setup flow").
//!
//! Creates the Eravon seller identity on this server with
//! `eravon seller-vault-init --chain <id> --label … --phrase-file …
//! --passcode-file …` (CLI-SCHEMA.md §5 `<seat>-vault-init`; flags from
//! `eravon contract`). `--chain` takes the chain id, and the home is made
//! on that chain alone (Eravon v0.1.5 CLI-SCHEMA.md:1167 `<seat>-vault-init`,
//! :1184 "on `--chain` alone when given", :1409 `--chain`), so the
//! install's chain id is passed and the seller sells on that chain only
//! (docs/design/chains.md). Eravon takes the recovery words in and does not make
//! them (../eravon/crates/eravon-cli/src/seller/vault.rs `vault_init`), so the
//! installer makes them (`crate::secret`).
//!
//! Order, so that no failure leaves a key whose words nobody saw:
//! 1. `seller-vault-list` (no passcode): a vault there (`count` > 0) means
//!    an earlier run made it. It is reused only if its home is on the
//!    install's chain and, off Sepolia, not in Eravon's test mode
//!    (`seller-chain-list`: each chain's `home`, and `testMode`; Eravon
//!    v0.1.5 crates/eravon-cli/src/deskops/chain.rs `list_out`). Then the
//!    address is read with `seller-vault-accounts` (`current`), and the
//!    words are never shown or made again.
//! 2. The passcode file is written first (root:root 0600, atomically), or an
//!    earlier one is kept.
//! 3. The words are shown once, on the terminal only; the operator types
//!    three of them back.
//! 4. Only then `seller-vault-init`, with the words in a 0600 file on /run
//!    that is overwritten and deleted as soon as it returns. Off Sepolia it
//!    is given `--test-mode off`.
//! 5. The new home is read back with `seller-chain-list` and held to the
//!    rule of step 1; its chain id is recorded in the state
//!    (`seller.vault_chain_id`), as it is for a vault reused in step 1.
//!
//! The words are never written to the state, a log, or a file that outlives
//! the call. If the operator loses them, `eravon seller-vault-phrase` shows
//! them again after a passcode check (CLI-SCHEMA.md §5).
//!
//! An unattended install (docs/design/unattended.md#recovery-words-to-a-root-only-file)
//! shows nothing and asks nothing back: nobody is there to see them. The
//! words go to [`paths::RECOVERY_WORDS`] (root:root 0600, created new; a
//! file already there stops the step) before `seller-vault-init`, so no
//! key exists whose words are not saved; once the key is made the file is
//! written again, atomically, with its seller address. A failed init
//! deletes the file: those words belong to no key. Only the path is
//! printed. A rerun that finds the vault makes no new words, as above, and
//! adds the address to a file a cut-off run left without it.

use std::path::Path;

use sulam_core::Network;

use crate::eravon::str_of;
use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::secret;

use super::{chain, open, said, seat};

/// The label of the seller key on this machine (`--label`).
const LABEL: &str = "Sulam seller";

pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    let s = seat(ctx)?;
    let listed = s
        .call("seller-vault-list", &[], None)
        .map_err(|e| said("seller-vault-list", &e))?;
    let pass_path = ctx.root.path(paths::ERAVON_PASS);
    if listed.get("count").and_then(|c| c.as_u64()).unwrap_or(0) > 0 {
        if !pass_path.exists() {
            return Err(format!(
                "a vault already exists in {} but its passcode file {} is missing. \
                 Put the passcode back in that file (root, mode 0600), or recover \
                 the vault with its recovery words (`eravon seller-vault-recover`).",
                s.data.display(),
                pass_path.display()
            ));
        }
        if listed
            .get("wrongCount")
            .and_then(|c| c.as_u64())
            .unwrap_or(0)
            > 0
        {
            return Err(format!(
                "the vault counts wrong passcodes already; after five it locks for good. \
                 Check {} before running again.",
                pass_path.display()
            ));
        }
        let session = open(ctx)?;
        let listed = session
            .call("seller-chain-list", &[])
            .map_err(|e| said("seller-chain-list", &e))?;
        let home = check_home(&listed, ctx.state.network(), &s.data)?;
        let acc = session
            .call("seller-vault-accounts", &[])
            .map_err(|e| said("seller-vault-accounts", &e))?;
        let address = str_of(&acc, "current").to_string();
        if address.is_empty() {
            return Err("the vault has no current seller key".into());
        }
        sulam_core::outln!(
            "  seller key: {address} (made earlier; its recovery words are not shown again)."
        );
        if ctx.state.unattended {
            add_address(ctx, &address)?;
        }
        ctx.state.seller.address = Some(address);
        ctx.state.seller.vault_chain_id = Some(home);
        return Ok(());
    }

    if ctx.state.unattended {
        return unattended(ctx);
    }
    if !ctx.term.interactive() {
        return Err(
            "the seller key's recovery words are shown once, on a terminal. \
             Run `sulam install --resume` on a terminal."
                .into(),
        );
    }
    ensure_passcode(ctx)?;
    let words = secret::mnemonic()?;
    show_and_confirm(ctx, &words)?;

    let session = open(ctx)?;
    let phrase = session.dir.write("phrase", &words.phrase())?;
    drop(words);
    let chain = chain(ctx);
    let phrase_path = phrase.path().display().to_string();
    let made = session.call(
        "seller-vault-init",
        &init_args(ctx.state.network(), &chain, &phrase_path),
    );
    drop(phrase);
    let made = made.map_err(|e| {
        format!(
            "{}. The words shown are not used: throw them away. \
             `sulam install --resume` makes new ones.",
            said("seller-vault-init", &e)
        )
    })?;
    let address = str_of(&made, "address").to_string();
    if address.is_empty() {
        return Err("seller-vault-init answered no address".into());
    }
    sulam_core::outln!("  seller key: {address}");
    let home = made_home(ctx, &session, &address)?;
    ctx.state.seller.address = Some(address);
    ctx.state.seller.vault_chain_id = Some(home);
    Ok(())
}

/// The flags of `seller-vault-init`. Off Sepolia the home is asked for out
/// of Eravon's test mode in so many words (`--test-mode off`; Eravon v0.1.5
/// CLI-SCHEMA.md:1533, absent it follows the current key's home), so a
/// change of Eravon's default cannot make a test-mode home on mainnet.
fn init_args<'a>(network: Network, chain: &'a str, phrase: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut args = vec![
        ("--chain", chain),
        ("--label", LABEL),
        ("--phrase-file", phrase),
    ];
    if network != Network::Sepolia {
        args.push(("--test-mode", "off"));
    }
    args
}

/// A vault just made: its home read back and held to the same rule as a
/// vault found (review E8), and its chain id answered for the state.
fn made_home(ctx: &Ctx, session: &super::Session, address: &str) -> Result<u64, String> {
    let listed = session
        .call("seller-chain-list", &[])
        .map_err(|e| said("seller-chain-list", &e))?;
    check_home(&listed, ctx.state.network(), &session.seat.data)
        .map_err(|e| format!("the seller key {address} was made, but {e}"))
}

/// An existing vault's home must be on the install's chain, and off Sepolia
/// not in Eravon's test mode (review E8). `listed` is `seller-chain-list`'s
/// answer. Answers the home chain's id.
fn check_home(listed: &serde_json::Value, network: Network, data: &Path) -> Result<u64, String> {
    let want = network.chain_id();
    let home = listed["chains"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["home"].as_bool() == Some(true))
        .and_then(|c| c["chainId"].as_u64());
    let test_mode = listed["testMode"].as_bool();
    let fix = format!(
        "The installer does not reuse it. Use a fresh server, or move {} away (keep \
         it: it holds that key), then run the installer again.",
        data.display()
    );
    if home != Some(want) {
        let found = home.map_or("no home chain".to_string(), |h| format!("chain {h}"));
        return Err(format!(
            "the Eravon vault in {} has its home on {found}, but this install is \
             on {} (chain {want}). {fix}",
            data.display(),
            network.name()
        ));
    }
    if network != Network::Sepolia && test_mode != Some(false) {
        return Err(format!(
            "the Eravon vault in {} is {} Eravon's test mode, and this install \
             is on {}. {fix}",
            data.display(),
            if test_mode == Some(true) {
                "in"
            } else {
                "not known to be out of"
            },
            network.name()
        ));
    }
    Ok(want)
}

/// Step 4 of an unattended install: the words to the root-only file, then
/// the key.
fn unattended(ctx: &mut Ctx) -> Result<(), String> {
    let path = ctx.root.path(paths::RECOVERY_WORDS);
    if std::fs::symlink_metadata(&path).is_ok() {
        return Err(format!(
            "{} is already there, and this server has no seller key yet; nothing was \
             made. It may hold the words of an earlier run whose key was never made. \
             Look at it in your own SSH session, move it away, then run `sulam install \
             --resume --unattended`.",
            paths::RECOVERY_WORDS
        ));
    }
    ensure_passcode(ctx)?;
    let words = secret::mnemonic()?;
    write_new(ctx, &path, &words_text(&words, None))?;
    let made = (|| {
        let session = open(ctx)?;
        let phrase = session.dir.write("phrase", &words.phrase())?;
        let chain = chain(ctx);
        let phrase_path = phrase.path().display().to_string();
        let made = session.call(
            "seller-vault-init",
            &init_args(ctx.state.network(), &chain, &phrase_path),
        );
        drop(phrase);
        let made = made.map_err(|e| said("seller-vault-init", &e))?;
        let address = str_of(&made, "address").to_string();
        if address.is_empty() {
            return Err("seller-vault-init answered no address".to_string());
        }
        Ok(address)
    })();
    let address = match made {
        Ok(a) => a,
        Err(e) => {
            // No key has these words: they must not be taken for the key's.
            secret::wipe(&path);
            return Err(format!(
                "{e}. No key was made; {} was deleted. `sulam install --resume \
                 --unattended` makes new words.",
                paths::RECOVERY_WORDS
            ));
        }
    };
    let text = words_text(&words, Some(&address));
    drop(words);
    fsutil::write_atomic(&path, text.as_bytes(), 0o600)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    own_by_root(ctx, &path)?;
    sulam_core::outln!("  seller key: {address}");
    sulam_core::outln!(
        "  recovery words: written to {} (root only), not shown here.",
        paths::RECOVERY_WORDS
    );
    let session = open(ctx)?;
    let home = made_home(ctx, &session, &address)?;
    ctx.state.seller.address = Some(address);
    ctx.state.seller.vault_chain_id = Some(home);
    Ok(())
}

/// The line of the words file that names the seller address, before the
/// key is made.
const NO_ADDRESS_YET: &str = "Seller address: (not made yet)";

/// The recovery-words file: the words, numbered, and what to do with them.
fn words_text(words: &secret::Words, address: Option<&str>) -> String {
    let mut t = String::from(
        "Sulam: the seller key's 12 recovery words.\n\
         Anyone who has them controls the seller key.\n\
         Copy them to paper, in order, then delete this file (shred -u <this file>).\n\
         Read this file in your own SSH session, not through an agent.\n",
    );
    match address {
        Some(a) => t.push_str(&format!("Seller address: {a}\n\n")),
        None => t.push_str(&format!("{NO_ADDRESS_YET}\n\n")),
    }
    for (i, w) in words.list().iter().enumerate() {
        t.push_str(&format!("{:>2}. {w}\n", i + 1));
    }
    t
}

/// Writes `text` to a new file `path` (0600; refused if it exists), owned
/// by root.
fn write_new(ctx: &Ctx, path: &std::path::Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let written = f
        .write_all(text.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("{}: {e}", path.display()));
    if let Err(e) = written.and_then(|()| own_by_root(ctx, path)) {
        secret::wipe(path);
        return Err(e);
    }
    Ok(())
}

/// root:root on the server; under a test root the file stays the tester's.
fn own_by_root(ctx: &Ctx, path: &std::path::Path) -> Result<(), String> {
    if ctx.root.is_system() {
        std::os::unix::fs::chown(path, Some(0), Some(0))
            .map_err(|e| format!("chown {}: {e}", path.display()))?;
    }
    Ok(())
}

/// A rerun of an unattended step 4 that found the vault: a words file a
/// cut-off run left without the address gets it. The words were written
/// before the key was made and the file is deleted when making it fails,
/// so a vault and the file together mean the file's words are the key's.
fn add_address(ctx: &Ctx, address: &str) -> Result<(), String> {
    let path = ctx.root.path(paths::RECOVERY_WORDS);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    if !text.contains(NO_ADDRESS_YET) {
        return Ok(());
    }
    let text = text.replace(NO_ADDRESS_YET, &format!("Seller address: {address}"));
    fsutil::write_atomic(&path, text.as_bytes(), 0o600)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    own_by_root(ctx, &path)
}

/// Writes a new passcode unless one is there from an earlier run.
fn ensure_passcode(ctx: &Ctx) -> Result<(), String> {
    let path = ctx.root.path(paths::ERAVON_PASS);
    if path.exists() {
        let p = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if secret::passcode_ok(&p) {
            return Ok(());
        }
        return Err(format!(
            "{} does not hold a passcode of 8 letters or digits; remove it and run again",
            path.display()
        ));
    }
    let dir = ctx.root.path(paths::ETC_CONTROL);
    fsutil::ensure_dir(&dir, 0o755).map_err(|e| format!("{}: {e}", dir.display()))?;
    let pass = secret::passcode()?;
    fsutil::write_atomic(&path, pass.as_bytes(), 0o600)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    sulam_core::outln!("  vault passcode: made, in {} (root only).", path.display());
    Ok(())
}

fn show_and_confirm(ctx: &mut Ctx, words: &secret::Words) -> Result<(), String> {
    confirm_words(
        ctx,
        words.list(),
        "\n  Your seller key's 12 recovery words. Write them on paper, in order.\n  \
         They are shown this once and are not stored anywhere. Anyone who has\n  \
         them controls the seller key.\n\n",
        "nothing was made",
        "the recovery words were not confirmed; nothing was made. \
         `sulam install --resume` shows new words.",
    )
}

/// Shows `words` once on the terminal only, under `intro`, then asks three
/// of them back from paper. `nothing`: what a missing answer leaves
/// undone; `unconfirmed`: the error after three wrong tries. Neither the
/// words nor an answer is ever in an error.
pub fn confirm_words(
    ctx: &mut Ctx,
    words: &[&str],
    intro: &str,
    nothing: &str,
    unconfirmed: &str,
) -> Result<(), String> {
    let mut text = String::from(intro);
    for (i, w) in words.iter().enumerate() {
        text.push_str(&format!("  {:>2}. {w:<10}", i + 1));
        if i % 4 == 3 {
            text.push('\n');
        }
    }
    text.push('\n');
    if words.len() != 12 {
        return Err(format!(
            "eravon answered {} recovery words, not 12; {nothing}",
            words.len()
        ));
    }
    if ctx
        .term
        .ask("Make sure no one can see your screen, then press Enter to show them. ")
        .is_none()
    {
        return Err(format!("no answer; {nothing}"));
    }
    ctx.term.show_secret(&text)?;
    let picks = three_positions()?;
    for _ in 0..3 {
        if ctx
            .term
            .ask("Press Enter once you have written them down. ")
            .is_none()
        {
            ctx.term.clear();
            return Err(format!("no answer; {nothing}"));
        }
        // The words leave the screen before any is asked for: the operator
        // answers from paper.
        ctx.term.clear();
        let ok = picks.iter().all(|&n| {
            ctx.term
                .ask(&format!("Word {}: ", n + 1))
                .is_some_and(|a| a.trim().eq_ignore_ascii_case(words[n]))
        });
        if ok {
            ctx.term.clear();
            sulam_core::outln!("  recovery words: confirmed.");
            return Ok(());
        }
        sulam_core::outln!("  That does not match. Check what you wrote, then try again.");
    }
    ctx.term.clear();
    Err(unconfirmed.into())
}

/// Three different word positions, in order.
fn three_positions() -> Result<Vec<usize>, String> {
    let mut picks: Vec<usize> = Vec::new();
    while picks.len() < 3 {
        let mut b = [0u8; 1];
        secret::fill(&mut b)?;
        let n = usize::from(b[0] % 12);
        if !picks.contains(&n) && b[0] < 252 {
            picks.push(n);
        }
    }
    picks.sort_unstable();
    Ok(picks)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{SELLER, World, runner};
    use super::*;
    use crate::fsutil::mode_of;
    use crate::term::Scripted;

    const LIST_EMPTY: &str =
        r#"{"count":0,"identities":[],"locked":false,"ok":true,"wrongCount":0}"#;
    const LIST_ONE: &str = r#"{"count":3,"locked":true,"ok":true,"wrongCount":0}"#;
    const INIT: &str = r#"{"address":"0x98e503f35d0a019cb0a251ad243a4ccfcf371f46","identities":2,"kdfLogN":18,"kdfMs":614,"ok":true,"seat":"seller"}"#;
    const CHAINS_SEPOLIA: &str =
        r#"{"ok":true,"testMode":false,"chains":[{"chainId":11155111,"home":true,"nodes":[]}]}"#;
    const ACCOUNTS: &str = r#"{"accounts":[],"current":"0x98e503f35d0a019cb0a251ad243a4ccfcf371f46","ok":true,"seat":"seller"}"#;

    /// Runs the step; answers the result, the state after it, and what the
    /// terminal showed.
    fn ctx_run(
        w: &World,
        term: Scripted,
    ) -> (Result<(), String>, crate::state::State, Vec<String>) {
        let root = w.t.root();
        let mut r = runner();
        let seen = term.seen.clone();
        let mut ctx = Ctx::for_test(&root, w.state(false), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.term = Box::new(term);
        let res = run(&mut ctx);
        let shown = seen.borrow().shown.clone();
        (res, ctx.state.clone(), shown)
    }

    const CONFIRM: &[&str] = &["", "", "<word>", "<word>", "<word>"];

    #[test]
    fn makes_the_key_once_and_never_keeps_the_words() {
        let w = World::new("key-new", false);
        w.fake.answer("seller-vault-list", LIST_EMPTY, 0);
        w.fake.answer("seller-vault-init", INIT, 0);
        w.fake.answer("seller-chain-list", CHAINS_SEPOLIA, 0);
        let root = w.t.root();
        let (res, state, _) = ctx_run(&w, Scripted::new(CONFIRM));
        res.unwrap();
        assert_eq!(state.seller.address.as_deref(), Some(SELLER));

        // The passcode: root-only, Eravon's shape.
        let pass = root.path(paths::ERAVON_PASS);
        assert_eq!(mode_of(&pass).unwrap(), 0o600);
        let p = std::fs::read_to_string(&pass).unwrap();
        assert!(secret::passcode_ok(&p));

        // Eravon got both secrets by file, and the call is as documented.
        let calls = w.fake.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        let init = &calls[1];
        assert!(init.starts_with("seller-vault-init --data "), "{init}");
        for part in [
            "--passcode-file <file>",
            "--chain 11155111",
            "--label Sulam seller",
            "--phrase-file <file>",
        ] {
            assert!(init.contains(part), "{part} in {init}");
        }
        // On Sepolia Eravon's test mode is left to Eravon.
        assert!(!init.contains("--test-mode"), "{init}");
        // The made home is read back and its chain recorded (review E8).
        assert!(calls[2].starts_with("seller-chain-list"), "{calls:?}");
        assert_eq!(state.seller.vault_chain_id, Some(11_155_111));
        assert!(!init.contains(&p));
        // Nothing secret is left on /run or in the state.
        assert!(!root.path(paths::SECRETS).exists());
        let state = serde_json::to_string(&state).unwrap();
        assert!(!state.contains(&p));
    }

    /// A fresh step 4 on `network` whose made home reads back as `chains`:
    /// the result, the state after it, and eravon's calls.
    fn make_on(
        tag: &str,
        network: Network,
        chains: &str,
    ) -> (Result<(), String>, crate::state::State, Vec<String>) {
        let w = World::new(tag, false);
        w.fake.answer("seller-vault-list", LIST_EMPTY, 0);
        w.fake.answer("seller-vault-init", INIT, 0);
        w.fake.answer("seller-chain-list", chains, 0);
        let root = w.t.root();
        let mut r = runner();
        let state = crate::state::State::new(crate::preflight::Role::All, network, None);
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.term = Box::new(Scripted::new(CONFIRM));
        let res = run(&mut ctx);
        (res, ctx.state.clone(), w.fake.calls())
    }

    const CHAINS_BASE: &str =
        r#"{"ok":true,"testMode":false,"chains":[{"chainId":8453,"home":true}]}"#;

    #[test]
    fn the_home_is_made_on_the_install_chain_alone() {
        let (res, state, calls) = make_on("key-base", Network::Base, CHAINS_BASE);
        res.unwrap();
        let init = calls
            .iter()
            .find(|c| c.starts_with("seller-vault-init"))
            .unwrap();
        assert!(init.contains("--chain 8453"), "{init}");
        assert!(!init.contains("11155111"), "{init}");
        // Off Sepolia the home is asked for out of test mode (review E8).
        assert!(init.contains("--test-mode off"), "{init}");
        assert_eq!(state.seller.vault_chain_id, Some(8453));
        assert_eq!(state.seller.address.as_deref(), Some(SELLER));
    }

    /// Review E8: a made home that does not read back as asked (another
    /// chain, or test mode off Sepolia) stops the step; no address or chain
    /// is recorded, so later steps do not run on it.
    #[test]
    fn a_made_home_that_reads_back_wrong_stops_the_step() {
        let test = r#"{"ok":true,"testMode":true,"chains":[{"chainId":8453,"home":true}]}"#;
        let (res, state, _) = make_on("key-made-test", Network::Base, test);
        let e = res.unwrap_err();
        assert!(
            e.contains(&format!("the seller key {SELLER} was made, but")),
            "{e}"
        );
        assert!(e.contains("is in Eravon's test mode"), "{e}");
        assert_eq!(state.seller.address, None);
        assert_eq!(state.seller.vault_chain_id, None);

        let (res, state, _) = make_on("key-made-other", Network::Base, CHAINS_SEPOLIA);
        assert!(res.unwrap_err().contains("home on chain 11155111"));
        assert_eq!(state.seller.address, None);

        let (res, _, _) = make_on(
            "key-made-unread",
            Network::Base,
            r#"{"ok":false,"reason":"E_X"}"#,
        );
        assert!(res.unwrap_err().contains("seller-chain-list"));
    }

    #[test]
    fn words_are_shown_on_the_terminal_once_then_cleared() {
        let w = World::new("key-shown", false);
        w.fake.answer("seller-vault-list", LIST_EMPTY, 0);
        w.fake.answer("seller-vault-init", INIT, 0);
        w.fake.answer("seller-chain-list", CHAINS_SEPOLIA, 0);
        let term = Scripted::new(CONFIRM);
        let seen = term.seen.clone();
        let (res, state, shown) = ctx_run(&w, term);
        res.unwrap();
        assert_eq!(
            shown.iter().filter(|s| *s != "<clear>").count(),
            1,
            "{shown:?}"
        );
        assert!(shown[0].contains(" 1. ") && shown[0].contains("12. "));
        assert_eq!(shown.last().map(String::as_str), Some("<clear>"));
        // The screen is cleared after the words are shown and before the
        // first word is asked for.
        let log = seen.borrow().log.clone();
        let show = log.iter().position(|e| e == "show").unwrap();
        let first_word = log.iter().position(|e| e.starts_with("ask:Word ")).unwrap();
        assert!(
            log[show..first_word].iter().any(|e| e == "clear"),
            "{log:?}"
        );
        // The twelve words: each follows its number.
        let tokens: Vec<&str> = shown[0].split_whitespace().collect();
        let words: Vec<&str> = (1..=12)
            .map(|n| {
                let i = tokens.iter().position(|t| *t == format!("{n}.")).unwrap();
                tokens[i + 1]
            })
            .collect();
        // None of them is in the state, eravon's call log or its environment.
        // The state is the one before the step plus the seller address, and
        // nothing else. (A search for each word in it would also find its
        // own keys and values: "address", "network" and "all" are BIP-39
        // words.)
        let state = serde_json::to_string(&state).unwrap();
        let mut want = w.state(true);
        want.seller.vault_chain_id = Some(11_155_111);
        assert_eq!(state, serde_json::to_string(&want).unwrap());
        let log = w.fake.calls().join(" ");
        let env = std::fs::read_to_string(w.fake.dir.join("env.log")).unwrap();
        let phrase = words.join(" ");
        assert!(!state.contains(&phrase) && !log.contains(&phrase) && !env.contains(&phrase));
        for word in words {
            assert!(!log.split_whitespace().any(|t| t == word), "{word}");
        }
    }

    #[test]
    fn wrong_words_make_nothing() {
        let w = World::new("key-wrong", false);
        w.fake.answer("seller-vault-list", LIST_EMPTY, 0);
        w.fake.answer("seller-vault-init", INIT, 0);
        w.fake.answer("seller-chain-list", CHAINS_SEPOLIA, 0);
        let mut answers = vec!["".to_string()];
        for _ in 0..3 {
            answers.extend(["".into(), "nope".into(), "nope".into(), "nope".into()]);
        }
        let a: Vec<&str> = answers.iter().map(String::as_str).collect();
        let (res, state, _) = ctx_run(&w, Scripted::new(&a));
        let e = res.unwrap_err();
        assert!(e.contains("not confirmed"), "{e}");
        assert_eq!(state.seller.address, None);
        assert!(
            !w.fake
                .calls()
                .iter()
                .any(|c| c.starts_with("seller-vault-init"))
        );
    }

    #[test]
    fn without_a_terminal_it_stops_before_making_anything() {
        let w = World::new("key-noterm", false);
        w.fake.answer("seller-vault-list", LIST_EMPTY, 0);
        let (res, _, _) = ctx_run(&w, Scripted::none());
        assert!(res.unwrap_err().contains("on a terminal"));
        assert!(!w.t.root().path(paths::ERAVON_PASS).exists());
    }

    #[test]
    fn on_resume_an_existing_vault_is_read_not_made_again() {
        let w = World::new("key-resume", true);
        w.fake.answer("seller-vault-list", LIST_ONE, 0);
        w.fake.answer("seller-chain-list", CHAINS_SEPOLIA, 0);
        w.fake.answer("seller-vault-accounts", ACCOUNTS, 0);
        let (res, state, _) = ctx_run(&w, Scripted::none());
        res.unwrap();
        assert_eq!(state.seller.address.as_deref(), Some(SELLER));
        let calls = w.fake.calls();
        assert!(
            !calls.iter().any(|c| c.starts_with("seller-vault-init")),
            "{calls:?}"
        );
        assert!(calls[1].contains("--passcode-file <file>"));
    }

    #[test]
    fn a_vault_without_its_passcode_file_is_an_error() {
        let w = World::new("key-nopass", false);
        w.fake.answer("seller-vault-list", LIST_ONE, 0);
        let (res, _, _) = ctx_run(&w, Scripted::new(&[""]));
        assert!(res.unwrap_err().contains("passcode file"));
    }

    #[test]
    fn an_earlier_passcode_is_kept() {
        let w = World::new("key-keep", true);
        w.fake.answer("seller-vault-list", LIST_EMPTY, 0);
        w.fake.answer("seller-vault-init", INIT, 0);
        w.fake.answer("seller-chain-list", CHAINS_SEPOLIA, 0);
        let (res, _, _) = ctx_run(&w, Scripted::new(CONFIRM));
        res.unwrap();
        let p = std::fs::read_to_string(w.t.root().path(paths::ERAVON_PASS)).unwrap();
        assert_eq!(p, "Ab3dE7gH");
    }

    #[test]
    fn a_failed_init_says_the_words_are_void() {
        let w = World::new("key-fail", false);
        w.fake.answer("seller-vault-list", LIST_EMPTY, 0);
        w.fake.answer(
            "seller-vault-init",
            r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_VAULT_RULE","detail":"x"}"#,
            1,
        );
        let (res, state, _) = ctx_run(&w, Scripted::new(CONFIRM));
        let e = res.unwrap_err();
        assert!(
            e.contains("E_VAULT_RULE") && e.contains("throw them away"),
            "{e}"
        );
        assert_eq!(state.seller.address, None);
        assert!(!w.t.root().path(paths::SECRETS).exists());
    }

    /// The words of the recovery-words file, in order.
    fn file_words(text: &str) -> Vec<String> {
        (1..=12)
            .map(|n| {
                let line = text
                    .lines()
                    .find(|l| l.trim_start().starts_with(&format!("{n}. ")))
                    .unwrap();
                line.split_whitespace().nth(1).unwrap().to_string()
            })
            .collect()
    }

    fn unattended_run(w: &World, term: Scripted) -> (Result<(), String>, crate::state::State) {
        let root = w.t.root();
        let mut r = runner();
        let mut st = w.state(false);
        st.unattended = true;
        let mut ctx = Ctx::for_test(&root, st, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.term = Box::new(term);
        let res = run(&mut ctx);
        (res, ctx.state.clone())
    }

    #[test]
    fn unattended_the_words_go_to_a_root_only_file_and_are_never_shown() {
        let w = World::new("key-unattended", false);
        w.fake.answer("seller-vault-list", LIST_EMPTY, 0);
        w.fake.answer("seller-vault-init", INIT, 0);
        w.fake.answer("seller-chain-list", CHAINS_SEPOLIA, 0);
        // Even with someone at a terminal, nothing is asked or shown.
        let term = Scripted::new(CONFIRM);
        let seen = term.seen.clone();
        let (res, state) = unattended_run(&w, term);
        res.unwrap();
        assert_eq!(state.seller.address.as_deref(), Some(SELLER));
        assert!(seen.borrow().asked.is_empty(), "{:?}", seen.borrow().asked);
        assert!(seen.borrow().shown.is_empty());

        let path = w.t.root().path(paths::RECOVERY_WORDS);
        assert_eq!(mode_of(&path).unwrap(), 0o600);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains(&format!("Seller address: {SELLER}")),
            "{text}"
        );
        let words = file_words(&text);
        let list: Vec<&str> = include_str!("bip39-english.txt").lines().collect();
        assert!(
            words.iter().all(|w| list.contains(&w.as_str())),
            "{words:?}"
        );
        // Not in the state, eravon's log or its environment.
        let phrase = words.join(" ");
        let st = serde_json::to_string(&state).unwrap();
        assert!(!st.contains(&phrase));
        let log = w.fake.calls().join(" ");
        assert!(!log.contains(&phrase));
        for word in &words {
            assert!(!log.split_whitespace().any(|t| t == word), "{word}");
        }
        assert!(!w.t.root().path(paths::SECRETS).exists());
        // The key was made from a phrase file, after the words were saved.
        let init = w
            .fake
            .calls()
            .into_iter()
            .find(|c| c.starts_with("seller-vault-init"))
            .unwrap();
        assert!(init.contains("--phrase-file <file>"), "{init}");
    }

    #[test]
    fn unattended_a_words_file_already_there_stops_the_step() {
        let w = World::new("key-unattended-there", false);
        w.fake.answer("seller-vault-list", LIST_EMPTY, 0);
        w.fake.answer("seller-vault-init", INIT, 0);
        w.fake.answer("seller-chain-list", CHAINS_SEPOLIA, 0);
        let path = w.t.root().path(paths::RECOVERY_WORDS);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "older words").unwrap();
        let (res, state) = unattended_run(&w, Scripted::none());
        assert!(res.unwrap_err().contains("is already there"));
        assert_eq!(state.seller.address, None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "older words");
        assert!(
            !w.fake
                .calls()
                .iter()
                .any(|c| c.starts_with("seller-vault-init"))
        );
    }

    #[test]
    fn unattended_a_failed_init_deletes_the_words_file() {
        let w = World::new("key-unattended-fail", false);
        w.fake.answer("seller-vault-list", LIST_EMPTY, 0);
        w.fake.answer(
            "seller-vault-init",
            r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_VAULT_RULE","detail":"x"}"#,
            1,
        );
        let (res, state) = unattended_run(&w, Scripted::none());
        let e = res.unwrap_err();
        assert!(
            e.contains("E_VAULT_RULE") && e.contains("was deleted"),
            "{e}"
        );
        assert_eq!(state.seller.address, None);
        assert!(!w.t.root().path(paths::RECOVERY_WORDS).exists());
        assert!(!w.t.root().path(paths::SECRETS).exists());
    }

    #[test]
    fn unattended_a_rerun_with_the_vault_makes_no_words_and_adds_the_address() {
        let w = World::new("key-unattended-rerun", true);
        w.fake.answer("seller-vault-list", LIST_ONE, 0);
        w.fake.answer("seller-chain-list", CHAINS_SEPOLIA, 0);
        w.fake.answer("seller-vault-accounts", ACCOUNTS, 0);
        let path = w.t.root().path(paths::RECOVERY_WORDS);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let words = secret::mnemonic_of(&[0x7f; 16]);
        std::fs::write(&path, words_text(&words, None)).unwrap();
        let (res, state) = unattended_run(&w, Scripted::none());
        res.unwrap();
        assert_eq!(state.seller.address.as_deref(), Some(SELLER));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains(&format!("Seller address: {SELLER}")),
            "{text}"
        );
        assert_eq!(file_words(&text).join(" "), words.phrase());
        assert!(
            !w.fake
                .calls()
                .iter()
                .any(|c| c.starts_with("seller-vault-init"))
        );
    }

    /// Review E8 in an unattended run: a vault on another chain stops the
    /// step with the reason, asks nothing and touches no words file.
    #[test]
    fn unattended_a_vault_on_another_chain_stops_without_asking() {
        let w = World::new("key-unattended-otherchain", true);
        w.fake.answer("seller-vault-list", LIST_ONE, 0);
        w.fake.answer(
            "seller-chain-list",
            r#"{"ok":true,"testMode":false,"chains":[{"chainId":8453,"home":true}]}"#,
            0,
        );
        w.fake.answer("seller-vault-accounts", ACCOUNTS, 0);
        let (res, state) = unattended_run(&w, Scripted::none());
        let e = res.unwrap_err();
        assert!(e.contains("home on chain 8453"), "{e}");
        assert_eq!(state.seller.address, None);
        assert!(!w.t.root().path(paths::RECOVERY_WORDS).exists());
    }

    #[test]
    fn positions_are_three_different_words() {
        for _ in 0..50 {
            let p = three_positions().unwrap();
            assert_eq!(p.len(), 3);
            assert!(p[0] < p[1] && p[1] < p[2] && p[2] < 12);
        }
    }

    /// Step 4 on `network` with a vault already there whose
    /// `seller-chain-list` answers `chains`.
    fn reuse_on(tag: &str, network: Network, chains: &str) -> Result<Option<u64>, String> {
        let w = World::new(tag, true);
        w.fake.answer("seller-vault-list", LIST_ONE, 0);
        w.fake.answer("seller-chain-list", chains, 0);
        w.fake.answer("seller-vault-accounts", ACCOUNTS, 0);
        let root = w.t.root();
        let mut r = runner();
        let state = crate::state::State::new(crate::preflight::Role::All, network, None);
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        let res = run(&mut ctx);
        if res.is_err() {
            assert_eq!(ctx.state.seller.address, None);
            assert!(
                !w.fake
                    .calls()
                    .iter()
                    .any(|c| c.starts_with("seller-vault-accounts"))
            );
            assert_eq!(ctx.state.seller.vault_chain_id, None);
        }
        res.map(|()| ctx.state.seller.vault_chain_id)
    }

    /// Review E8: a vault left from a Sepolia trial, or one in test mode,
    /// is not reused by a Base install.
    #[test]
    fn an_existing_vault_must_match_the_network() {
        let base = CHAINS_BASE;
        assert_eq!(
            reuse_on("key-reuse-base", Network::Base, base).unwrap(),
            Some(8453),
            "the reused vault's home chain is recorded"
        );

        let e = reuse_on("key-reuse-sep", Network::Base, CHAINS_SEPOLIA).unwrap_err();
        assert!(e.contains("home on chain 11155111"), "{e}");
        assert!(e.contains("this install is on base (chain 8453)"), "{e}");
        assert!(e.contains("does not reuse it"), "{e}");

        let test = r#"{"ok":true,"testMode":true,"chains":[{"chainId":8453,"home":true}]}"#;
        let e = reuse_on("key-reuse-test", Network::Base, test).unwrap_err();
        assert!(e.contains("is in Eravon's test mode"), "{e}");
        let unknown = r#"{"ok":true,"chains":[{"chainId":8453,"home":true}]}"#;
        let e = reuse_on("key-reuse-unknown", Network::Base, unknown).unwrap_err();
        assert!(e.contains("not known to be out of"), "{e}");

        // No home chain at all, or the home on another mainnet.
        let none = r#"{"ok":true,"testMode":false,"chains":[{"chainId":8453,"home":false}]}"#;
        let e = reuse_on("key-reuse-nohome", Network::Base, none).unwrap_err();
        assert!(e.contains("no home chain"), "{e}");
        let e = reuse_on("key-reuse-op", Network::OpMainnet, base).unwrap_err();
        assert!(e.contains("home on chain 8453"), "{e}");

        // On Sepolia, Eravon's test mode is fine.
        let sep_test = r#"{"ok":true,"testMode":true,"chains":[{"chainId":11155111,"home":true},{"chainId":11155420,"home":false}]}"#;
        reuse_on("key-reuse-septest", Network::Sepolia, sep_test).unwrap();
    }

    #[test]
    fn an_unreadable_chain_list_stops_the_reuse() {
        let e = reuse_on(
            "key-reuse-fail",
            Network::Base,
            r#"{"ok":false,"reason":"E_X"}"#,
        )
        .unwrap_err();
        assert!(e.contains("seller-chain-list"), "{e}");
    }
}
