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

mod acme;
mod cert;
mod domain;

use std::fs;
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
    println!("  domain: {domain} ({})", source.describe());
    let mut ours = addrs.clone();
    ours.extend(ctx.config.server.public_ip);
    if let Some(warning) = dns_warning(&domain, resolve(&domain), &ours) {
        println!("  warning: {warning}");
    }
    let directory = acme::directory_url(ctx.config.acme.directory.as_deref())?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs() as i64;
    ensure_cert(
        ctx,
        &domain,
        &directory,
        now,
        &listen_addrs(80),
        acme::obtain,
    )
}

/// Port 80 on every address: IPv6 (which also takes IPv4 on Linux unless
/// `bindv6only` is set), else IPv4 only.
fn listen_addrs(port: u16) -> Vec<SocketAddr> {
    vec![
        SocketAddr::from(([0u16; 8], port)),
        SocketAddr::from(([0u8; 4], port)),
    ]
}

type Obtain =
    fn(&str, &str, Option<acme::StoredAccount>, &[SocketAddr]) -> Result<acme::Issued, String>;

/// Keeps a good certificate, or gets a new one with `obtain` and writes it.
fn ensure_cert(
    ctx: &mut Ctx,
    domain: &str,
    directory: &str,
    now: i64,
    listen: &[SocketAddr],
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
            println!("  certificate: kept ({days_left} days left).");
            let not_after = existing.map_or(0, |c| c.not_after);
            record(ctx, domain, directory, not_after)?;
            return Ok(());
        }
        Decision::Obtain(reason) => reason,
    };

    if ctx.runner.is_dry() {
        println!("  would request a certificate for {domain} from {directory} ({reason}).");
        return Ok(());
    }
    let owner = system::lookup_user(ctx.runner)?
        .ok_or("the sulam user does not exist; step 2 creates it")?;

    println!("  certificate: requesting one for {domain} from {directory} ({reason}).");
    println!("  Let's Encrypt's Subscriber Agreement applies: https://letsencrypt.org/repository/");
    fsutil::ensure_dir(&dir, 0o700).map_err(|e| format!("{}: {e}", dir.display()))?;
    let stored = fs::read(&account_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let issued = obtain(domain, directory, stored, listen)?;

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
    record(ctx, domain, directory, info.not_after)?;
    println!(
        "  certificate: saved in {} (valid for {} days).",
        paths::TLS_DIR,
        (info.not_after - now) / 86_400
    );
    Ok(())
}

fn record(ctx: &mut Ctx, domain: &str, directory: &str, not_after: i64) -> Result<(), String> {
    ctx.state.tls = Some(state::Tls {
        domain: domain.into(),
        directory: directory.into(),
        not_after,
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
fn resolve(domain: &str) -> Option<Vec<IpAddr>> {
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
        domain: &str,
        directory: &str,
        stored: Option<acme::StoredAccount>,
        _listen: &[SocketAddr],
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

    fn never(
        _: &str,
        _: &str,
        _: Option<acme::StoredAccount>,
        _: &[SocketAddr],
    ) -> Result<acme::Issued, String> {
        panic!("asked the ACME server although the certificate is good")
    }

    static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn counting(
        domain: &str,
        directory: &str,
        stored: Option<acme::StoredAccount>,
        listen: &[SocketAddr],
    ) -> Result<acme::Issued, String> {
        ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        fake_obtain(domain, directory, stored, listen)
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
        ensure_cert(&mut ctx, DOMAIN, DIR, now, &[], obtain)?;
        Ok(ctx.state)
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
