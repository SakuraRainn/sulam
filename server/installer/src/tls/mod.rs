//! Step 3 of the setup flow: domain and TLS (docs/design/installer.md,
//! "Setup flow").
//!
//! Picks the dashboard's domain, then gets a Let's Encrypt certificate for it
//! with the HTTP-01 challenge on port 80, unless a good one is already in
//! place (it names the domain, matches the key, and has more than 30 days
//! left). Files, in `/etc/sulam/tls` (mode 0700, owned by `sulam`, so the
//! control server can renew them):
//!
//! - `fullchain.pem`: the certificate chain, 0644;
//! - `key.pem`: its private key, 0600;
//! - `acme-account.json`: the ACME account key, 0600.
//!
//! The ACME directory defaults to Let's Encrypt production on every network,
//! Sepolia included: the Sepolia test pays through the Eravon app and returns
//! to the dashboard over HTTPS, which needs a certificate browsers trust.
//! `acme.directory = "staging"` is for testing the installer itself, where
//! repeated installs would hit production's rate limits.
//!
//! Port 80 is held only while the certificate is requested. On `--role all`
//! with one IP, sulam-node holds it once it runs (step 10), so a later run
//! that renews the certificate writes the challenge into
//! `/var/lib/sulam/acme-challenge` instead, which sulam-node serves
//! (acme::obtain). With `[server] ip` the shop has an address of its own:
//! port 80 is taken only on that address, nothing else holds it there, and
//! the shared folder is not used.
//!
//! A new certificate is requested only after the operator agrees to Let's
//! Encrypt's Subscriber Agreement: `acme.accept_terms = true` in sulam.toml,
//! or "y" at the prompt on a terminal. Without that yes the step stops,
//! writes nothing and is not recorded as done, so `--resume` asks again.

pub(crate) mod acme;
pub(crate) mod cert;
pub(crate) mod domain;

use std::fs;
use std::io::{self, IsTerminal};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::os::unix::fs::chown;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use cert::Decision;

use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::preflight;
use crate::state;
use crate::system;

const CHAIN: &str = "fullchain.pem";
const KEY: &str = "key.pem";
const ACCOUNT: &str = "acme-account.json";

pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    let addrs = preflight::public_addrs();
    let (domain, source) = domain::choose(&ctx.config.server, &addrs)?;
    sulam_core::outln!("  domain: {domain} ({})", source.describe());
    // With its own address, the shop's domain must point there and nowhere
    // else (not at the node's address).
    let ours = match ctx.config.server.ip {
        Some(ip) => vec![ip],
        None => {
            let mut v = addrs.clone();
            v.extend(ctx.config.server.public_ip);
            v
        }
    };
    if let Some(warning) = dns_warning(&domain, resolve(&domain), &ours) {
        sulam_core::outln!("  warning: {warning}");
    }
    let directory = acme::directory_url(ctx.config.acme.directory.as_deref())?;
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let now = i64::try_from(secs).map_err(|_| format!("the clock reads {secs} s, out of range"))?;
    let accept_terms = ctx.config.acme.accept_terms;
    // An unattended install asks nothing, even on a terminal.
    let terminal = io::stdin().is_terminal() && !ctx.state.unattended;
    let mut agree = || acme::agree(accept_terms, terminal, ask_stdin);
    ensure_cert(
        ctx,
        &domain,
        &directory,
        now,
        &listen_addrs(ctx.config.server.ip, 80),
        &mut agree,
        acme::obtain,
    )
}

/// Prints `prompt` and reads one line from stdin; `None` at end of input.
fn ask_stdin(prompt: &str) -> Option<String> {
    sulam_core::out!("  {prompt}");
    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line),
    }
}

/// Port 80 on the shop's own address (`[server] ip`), else on every
/// address: IPv6 (which also takes IPv4 on Linux unless `bindv6only` is
/// set), else IPv4 only.
fn listen_addrs(shop: Option<IpAddr>, port: u16) -> Vec<SocketAddr> {
    match shop {
        Some(ip) => vec![SocketAddr::new(ip, port)],
        None => vec![
            SocketAddr::from(([0u16; 8], port)),
            SocketAddr::from(([0u8; 4], port)),
        ],
    }
}

type Obtain = fn(
    acme::TermsAgreed,
    &str,
    &str,
    Option<acme::StoredAccount>,
    &[SocketAddr],
    Option<&Path>,
) -> Result<acme::Issued, String>;

/// Keeps a good certificate, or gets a new one with `obtain` and writes it.
/// A new one is requested only after `agree` gives the operator's yes to the
/// ACME server's terms; without it nothing is written or requested.
fn ensure_cert(
    ctx: &mut Ctx,
    domain: &str,
    directory: &str,
    now: i64,
    listen: &[SocketAddr],
    agree: &mut dyn FnMut() -> Result<acme::TermsAgreed, String>,
    obtain: Obtain,
) -> Result<(), String> {
    let dir = ctx.root.path(paths::TLS_DIR);
    let (chain_path, key_path, account_path) = (dir.join(CHAIN), dir.join(KEY), dir.join(ACCOUNT));

    let existing = fs::read(&chain_path).ok().and_then(|p| cert::read(&p).ok());
    let key_spki = fs::read_to_string(&key_path)
        .ok()
        .and_then(|k| cert::key_spki(&k).ok());
    let same_directory = ctx
        .state
        .tls
        .as_ref()
        .is_none_or(|t| t.directory == directory);
    let reason = match cert::decide(
        existing.as_ref(),
        key_spki.as_deref(),
        domain,
        same_directory,
        now,
    ) {
        Decision::Keep { days_left } => {
            sulam_core::outln!("  certificate: kept ({days_left} days left).");
            let not_after = existing.map_or(0, |c| c.not_after);
            // An earlier yes for this directory still holds.
            let agreed = ctx
                .state
                .tls
                .as_ref()
                .is_some_and(|t| t.terms_agreed && t.directory == directory);
            record(ctx, domain, directory, not_after, agreed)?;
            return Ok(());
        }
        Decision::Obtain(reason) => reason,
    };

    if ctx.runner.is_dry() {
        sulam_core::outln!(
            "  would request a certificate for {domain} from {directory} ({reason})."
        );
        return Ok(());
    }
    let owner = system::lookup_user(ctx.runner)?
        .ok_or("the sulam user does not exist; step 2 creates it")?;

    sulam_core::outln!("  certificate: needed for {domain} ({reason}).");
    let agreed = agree()?;
    sulam_core::outln!("  certificate: requesting one from {directory}.");
    fsutil::ensure_dir(&dir, 0o700).map_err(|e| format!("{}: {e}", dir.display()))?;
    let stored = fs::read(&account_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    // When port 80 is taken (by sulam-node on `--role all` with one IP),
    // the challenge goes into the folder it serves. With the shop on its
    // own address, port 80 there is not shared.
    let shared = ctx.root.path(paths::ACME_CHALLENGE);
    let shared = ctx.config.server.ip.is_none().then_some(shared.as_path());
    let issued = obtain(agreed, domain, directory, stored, listen, shared)?;

    if let Some(account) = &issued.new_account {
        let json = serde_json::to_vec_pretty(account).map_err(|e| e.to_string())?;
        write_owned(&account_path, &json, 0o600, owner)?;
    }
    let info = cert::read(issued.chain_pem.as_bytes())
        .map_err(|e| format!("the ACME server sent a bad certificate: {e}"))?;
    // The key first: a run that stops in between then finds a mismatched pair
    // and asks again, rather than keeping a certificate without its key.
    write_owned(&key_path, issued.key_pem.as_bytes(), 0o600, owner)?;
    write_owned(&chain_path, issued.chain_pem.as_bytes(), 0o644, owner)?;
    set_owner(&dir, owner)?;
    record(ctx, domain, directory, info.not_after, true)?;
    sulam_core::outln!(
        "  certificate: saved in {} (valid for {} days).",
        paths::TLS_DIR,
        (info.not_after - now) / 86_400
    );
    Ok(())
}

fn record(
    ctx: &mut Ctx,
    domain: &str,
    directory: &str,
    not_after: i64,
    terms_agreed: bool,
) -> Result<(), String> {
    ctx.state.tls = Some(state::Tls {
        domain: domain.into(),
        directory: directory.into(),
        not_after,
        terms_agreed,
    });
    ctx.save()
}

fn write_owned(path: &Path, data: &[u8], mode: u32, owner: (u32, u32)) -> Result<(), String> {
    fsutil::write_atomic(path, data, mode).map_err(|e| format!("{}: {e}", path.display()))?;
    set_owner(path, owner)
}

fn set_owner(path: &Path, (uid, gid): (u32, u32)) -> Result<(), String> {
    chown(path, Some(uid), Some(gid)).map_err(|e| format!("chown {}: {e}", path.display()))
}

/// The addresses `domain` resolves to, through the system resolver.
pub(crate) fn resolve(domain: &str) -> Option<Vec<IpAddr>> {
    (domain, 80)
        .to_socket_addrs()
        .ok()
        .map(|it| it.map(|a| a.ip()).collect())
}

/// A warning if `domain` does not resolve to one of this server's public
/// addresses. Only a warning: behind 1:1 NAT the interfaces don't show the
/// public address, and the ACME check is what decides.
fn dns_warning(domain: &str, resolved: Option<Vec<IpAddr>>, ours: &[IpAddr]) -> Option<String> {
    match resolved {
        None => Some(format!(
            "{domain} does not resolve yet; Let's Encrypt will not be able to reach it"
        )),
        Some(r) if ours.is_empty() || r.iter().any(|a| ours.contains(a)) => None,
        Some(r) => Some(format!(
            "{domain} resolves to {}, not to this server's public address ({})",
            join(&r),
            join(ours)
        )),
    }
}

fn join(v: &[IpAddr]) -> String {
    v.iter()
        .map(IpAddr::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::{TestDir, mode_of};
    use crate::paths::Root;
    use crate::preflight::Role;
    use crate::runner::{DryRun, Output, Script};
    use crate::state::State;
    use std::os::unix::fs::MetadataExt;
    use sulam_core::Network;

    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;
    const DOMAIN: &str = "45-77-10-5.sslip.io";
    const DIR: &str = "https://acme-staging-v02.api.letsencrypt.org/directory";

    /// The user running the tests (`/proc/self` belongs to it), so chown
    /// works without root.
    fn me() -> (u32, u32) {
        let m = fs::metadata("/proc/self").unwrap();
        (m.uid(), m.gid())
    }

    fn getent_me() -> Script {
        let (uid, gid) = me();
        Script::new(move |cmd| match cmd {
            "getent passwd sulam" => Output::code(
                0,
                &format!("sulam:x:{uid}:{gid}::/nonexistent:/bin/false\n"),
            ),
            _ => Output::code(0, ""),
        })
    }

    fn fake_obtain(
        _agreed: acme::TermsAgreed,
        domain: &str,
        directory: &str,
        stored: Option<acme::StoredAccount>,
        _listen: &[SocketAddr],
        _shared: Option<&Path>,
    ) -> Result<acme::Issued, String> {
        assert_eq!(directory, DIR);
        let (chain_pem, key_pem) = cert::tests::make(&[domain], NOW - DAY, NOW + 90 * DAY);
        // A stand-in account: real credentials need a live ACME server.
        let new_account = stored.is_none().then(|| acme::StoredAccount {
            directory: directory.into(),
            credentials: serde_json::from_str(
                r#"{"id":"https://acme.test/acct/1","key_pkcs8":"AAAA","directory":"https://acme.test/dir"}"#,
            )
            .expect("credentials shape"),
        });
        Ok(acme::Issued {
            chain_pem,
            key_pem,
            new_account,
        })
    }

    /// [`fake_obtain`] for a shop on its own address: port 80 there only,
    /// and no shared challenge folder.
    fn own_address(
        agreed: acme::TermsAgreed,
        domain: &str,
        directory: &str,
        stored: Option<acme::StoredAccount>,
        listen: &[SocketAddr],
        shared: Option<&Path>,
    ) -> Result<acme::Issued, String> {
        assert_eq!(listen, ["45.77.10.5:80".parse::<SocketAddr>().unwrap()]);
        assert_eq!(shared, None);
        fake_obtain(agreed, domain, directory, stored, listen, shared)
    }

    #[test]
    fn a_shop_on_its_own_address_holds_port_80_there_only_and_shares_nothing() {
        let ip: IpAddr = "45.77.10.5".parse().unwrap();
        assert_eq!(listen_addrs(Some(ip), 80), [SocketAddr::new(ip, 80)]);
        assert_eq!(listen_addrs(None, 80).len(), 2);
        let t = TestDir::new("tls-own-ip");
        let root = t.root();
        let mut r = getent_me();
        let mut ctx = Ctx::for_test(&root, state(), &mut r);
        ctx.config.server.ip = Some(ip);
        let listen = listen_addrs(ctx.config.server.ip, 80);
        ensure_cert(&mut ctx, DOMAIN, DIR, NOW, &listen, &mut yes, own_address).unwrap();
        assert!(ctx.state.tls.is_some());
    }

    fn never(
        _: acme::TermsAgreed,
        _: &str,
        _: &str,
        _: Option<acme::StoredAccount>,
        _: &[SocketAddr],
        _: Option<&Path>,
    ) -> Result<acme::Issued, String> {
        panic!("asked the ACME server although the certificate is good")
    }

    static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn counting(
        agreed: acme::TermsAgreed,
        domain: &str,
        directory: &str,
        stored: Option<acme::StoredAccount>,
        listen: &[SocketAddr],
        shared: Option<&Path>,
    ) -> Result<acme::Issued, String> {
        ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        fake_obtain(agreed, domain, directory, stored, listen, shared)
    }

    fn yes() -> Result<acme::TermsAgreed, String> {
        acme::agree(Some(true), false, |_| None)
    }

    fn state() -> State {
        State::new(Role::All, Network::Sepolia, None)
    }

    fn ensure(
        root: &Root,
        runner: &mut dyn crate::runner::Runner,
        now: i64,
        obtain: Obtain,
    ) -> Result<State, String> {
        let mut ctx = Ctx::for_test(root, state(), runner);
        ensure_cert(&mut ctx, DOMAIN, DIR, now, &[], &mut yes, obtain)?;
        Ok(ctx.state)
    }

    /// Step 3 without the operator's yes stops, writes nothing and stays not
    /// done; after a yes, --resume finishes it.
    #[test]
    fn without_agreement_nothing_is_requested_and_resume_continues() {
        use crate::install::{Start, prepare, run};
        use crate::state::Step;
        let t = TestDir::new("tls-terms");
        let root = t.root();
        let start = Start::Fresh {
            role: Role::Control,
            network: Network::Sepolia,
            token: sulam_core::Token::Usdc,
            config: None,
        };
        let no_terminal = || acme::agree(None, false, |_| panic!("no terminal"));
        let state = prepare(&start, &root).unwrap();
        let e = run(
            state,
            &root,
            &mut getent_me(),
            |_| Ok(()),
            |step, ctx| match step {
                Step::Tls => ensure_cert(ctx, DOMAIN, DIR, NOW, &[], &mut { no_terminal }, never),
                _ => Ok(()),
            },
        )
        .unwrap_err();
        assert!(e.contains("Step 3 (Domain and TLS) failed"), "{e}");
        assert!(e.contains("acme.accept_terms = true"), "{e}");
        assert!(!root.path(paths::TLS_DIR).exists());
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert_eq!(saved.done, [Step::Download, Step::System]);
        assert!(saved.tls.is_none());

        // The operator answers no on a terminal: still nothing.
        let state = prepare(&Start::Resume { config: None }, &root).unwrap();
        let mut said_no = || acme::agree(None, true, |_| Some("n\n".into()));
        run(
            state,
            &root,
            &mut getent_me(),
            |_| Ok(()),
            |step, ctx| match step {
                Step::Tls => ensure_cert(ctx, DOMAIN, DIR, NOW, &[], &mut said_no, never),
                _ => panic!("{step} ran again"),
            },
        )
        .unwrap_err();
        assert!(!root.path(paths::TLS_DIR).exists());

        // Then yes: --resume runs step 3 only, and it is done.
        let state = prepare(&Start::Resume { config: None }, &root).unwrap();
        let mut said_yes = || acme::agree(None, true, |_| Some("y\n".into()));
        run(
            state,
            &root,
            &mut getent_me(),
            |_| Ok(()),
            |step, ctx| match step {
                Step::Tls => ensure_cert(ctx, DOMAIN, DIR, NOW, &[], &mut said_yes, fake_obtain),
                // Steps 4–11 come after step 3; they are not this test's.
                s if s.number() > Step::Tls.number() => Ok(()),
                _ => panic!("{step} ran again"),
            },
        )
        .unwrap();
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert!(saved.is_done(Step::Tls));
        assert!(root.path(paths::TLS_DIR).join(KEY).exists());
    }

    /// A good certificate in place needs no new agreement.
    #[test]
    fn keeping_a_certificate_asks_nothing() {
        let t = TestDir::new("tls-keep-noask");
        let root = t.root();
        ensure(&root, &mut getent_me(), NOW, fake_obtain).unwrap();
        let mut dry = DryRun;
        let mut ctx = Ctx::for_test(&root, state(), &mut dry);
        let mut refuse = || -> Result<acme::TermsAgreed, String> { panic!("asked") };
        ensure_cert(&mut ctx, DOMAIN, DIR, NOW + DAY, &[], &mut refuse, never).unwrap();
        // No yes was given in this run, and none recorded before it.
        assert!(!ctx.state.tls.as_ref().unwrap().terms_agreed);
        assert!(acme::agreed_earlier(ctx.state.tls.as_ref(), DIR).is_none());
    }

    /// A yes recorded with the certificate survives a run that keeps it, for
    /// that directory only: step 10 then needs no second question.
    #[test]
    fn an_earlier_yes_is_kept_with_the_certificate() {
        let t = TestDir::new("tls-keep-yes");
        let root = t.root();
        let mut runner = getent_me();
        let mut ctx = Ctx::for_test(&root, state(), &mut runner);
        ensure_cert(&mut ctx, DOMAIN, DIR, NOW, &[], &mut yes, fake_obtain).unwrap();
        let mut refuse = || -> Result<acme::TermsAgreed, String> { panic!("asked") };
        ensure_cert(&mut ctx, DOMAIN, DIR, NOW + DAY, &[], &mut refuse, never).unwrap();
        let tls = ctx.state.tls.clone();
        assert!(tls.as_ref().unwrap().terms_agreed);
        assert!(acme::agreed_earlier(tls.as_ref(), DIR).is_some());
        assert!(acme::agreed_earlier(tls.as_ref(), "https://other.test/dir").is_none());
        assert!(acme::agreed_earlier(None, DIR).is_none());
    }

    #[test]
    fn writes_owner_only_key_and_skips_a_good_certificate() {
        let t = TestDir::new("tls-issue");
        let root = t.root();
        let st = ensure(&root, &mut getent_me(), NOW, fake_obtain).unwrap();

        let dir = root.path(paths::TLS_DIR);
        assert_eq!(mode_of(&dir).unwrap(), 0o700);
        assert_eq!(mode_of(&dir.join(KEY)).unwrap(), 0o600);
        assert_eq!(mode_of(&dir.join(ACCOUNT)).unwrap(), 0o600);
        assert_eq!(mode_of(&dir.join(CHAIN)).unwrap(), 0o644);
        let (uid, _) = me();
        assert_eq!(fs::metadata(dir.join(KEY)).unwrap().uid(), uid);
        let tls = st.tls.unwrap();
        assert_eq!((tls.domain.as_str(), tls.directory.as_str()), (DOMAIN, DIR));
        assert_eq!(tls.not_after, NOW + 90 * DAY);
        assert!(tls.terms_agreed);

        // A day later: the certificate is good, nothing is requested.
        ensure(&root, &mut getent_me(), NOW + DAY, never).unwrap();
        // 70 days later only 20 are left: a new one is requested.
        let st = ensure(&root, &mut getent_me(), NOW + 70 * DAY, fake_obtain).unwrap();
        assert!(st.tls.is_some());
    }

    #[test]
    fn a_mismatched_key_gets_a_new_certificate() {
        let t = TestDir::new("tls-mismatch");
        let root = t.root();
        ensure(&root, &mut getent_me(), NOW, fake_obtain).unwrap();
        let (_, other_key) = cert::tests::make(&[DOMAIN], NOW, NOW + DAY);
        fs::write(root.path(paths::TLS_DIR).join(KEY), other_key).unwrap();
        ensure(&root, &mut getent_me(), NOW + DAY, counting).unwrap();
        assert_eq!(ASKED.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn a_dry_run_requests_nothing() {
        let t = TestDir::new("tls-dry");
        let root = t.root();
        let st = ensure(&root, &mut DryRun, NOW, never).unwrap();
        assert!(st.tls.is_none());
        assert!(!root.path(paths::TLS_DIR).exists());
    }

    #[test]
    fn a_missing_user_is_an_error() {
        let t = TestDir::new("tls-nouser");
        let root = t.root();
        let mut r = Script::new(|_| Output::code(2, ""));
        let e = ensure(&root, &mut r, NOW, never).unwrap_err();
        assert!(e.contains("step 2 creates it"), "{e}");
    }

    #[test]
    fn dns_warnings() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let ours = [ip("45.77.10.5")];
        assert_eq!(
            dns_warning(DOMAIN, Some(vec![ip("45.77.10.5")]), &ours),
            None
        );
        assert!(
            dns_warning(DOMAIN, None, &ours)
                .unwrap()
                .contains("does not resolve")
        );
        let w = dns_warning(DOMAIN, Some(vec![ip("8.8.8.8")]), &ours).unwrap();
        assert!(w.contains("resolves to 8.8.8.8"), "{w}");
        // Behind 1:1 NAT with no address known: nothing to compare against.
        assert_eq!(dns_warning(DOMAIN, Some(vec![ip("8.8.8.8")]), &[]), None);
    }
}
