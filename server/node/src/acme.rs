//! The Let's Encrypt certificate of the node's own domain (docs/design/node.md,
//! "Looking like an ordinary website"): HTTP-01 on port 80, renewed when
//! under 30 days are left.
//!
//! The same approach as the installer's dashboard certificate
//! (server/installer/src/tls/acme.rs): instant-acme in process, no contact
//! email, and `termsOfServiceAgreed` sent only when the operator agreed.
//! The installer asks for that agreement (step 3's prompt or
//! `acme.accept_terms = true`) and records it in `node.toml`
//! ([`crate::settings::Site::acme_terms_agreed`]). Without it sulam-node
//! requests nothing, says why, and keeps Xray and Hysteria stopped.
//!
//! Challenges are answered by sulam-node's own port 80 server
//! ([`crate::site::answer_plain`]), from [`Challenges`]. When the operator's
//! web server holds port 80 (`site_target`), sulam-node writes each key
//! authorization into [`crate::paths::ACME_CHALLENGE_DIR`] instead, which
//! that server must serve at `/.well-known/acme-challenge/`.
//!
//! Files, in `/etc/sulam/node/tls` (owner-only): `fullchain.pem`, `key.pem`
//! (written first, so a stop in between leaves a pair that does not match,
//! which counts as no certificate), `acme-account.json`.

use std::collections::HashMap;
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, NewAccount,
    NewOrder, OrderStatus, RetryPolicy,
};
use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::paths::{self, Root};
use crate::settings::Site;

/// Renew when the certificate has less than this left.
pub const RENEW_BEFORE_SECS: i64 = 30 * 86_400;

/// Key authorizations of sulam-node's own orders in progress, by token.
#[derive(Clone, Debug, Default)]
pub struct Challenges(Arc<Mutex<HashMap<String, String>>>);

impl Challenges {
    pub fn get(&self, token: &str) -> Option<String> {
        self.0.lock().unwrap().get(token).cloned()
    }

    pub fn insert(&self, token: String, auth: String) {
        self.0.lock().unwrap().insert(token, auth);
    }

    pub fn remove(&self, token: &str) {
        self.0.lock().unwrap().remove(token);
    }
}

/// A token as ACME makes them: base64url, at least 1 and at most 256
/// characters (RFC 8555, 8.3: base64url, 128 bits or more). Anything else,
/// a path above all, is no token.
pub fn token_ok(token: &str) -> bool {
    (1..=256).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The key authorization in `dir/<token>`: a regular file, not a symlink,
/// at most 1 KiB.
pub fn read_challenge_file(dir: &Path, token: &str) -> Option<String> {
    if !token_ok(token) {
        return None;
    }
    let path = dir.join(token);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() > 1024 {
        return None;
    }
    Some(std::fs::read_to_string(path).ok()?.trim().to_owned())
}

/// Writes `dir/<token>`, mode `0644`, for a web server that is not
/// sulam-node to serve.
pub fn write_challenge_file(dir: &Path, token: &str, auth: &str) -> io::Result<()> {
    if !token_ok(token) {
        return Err(io::Error::other("not an ACME token"));
    }
    let tmp = dir.join(format!(".{token}.tmp"));
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o644)
            .open(&tmp)?;
        f.write_all(auth.as_bytes())?;
    }
    // The service's UMask (0077) took the read bits off at open.
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))?;
    std::fs::rename(&tmp, dir.join(token))
}

/// True when a certificate that ends at `not_after` should be renewed at
/// `now`.
pub fn needs_renewal(not_after: i64, now: i64) -> bool {
    not_after - now < RENEW_BEFORE_SECS
}

/// What the node holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub chain_pem: String,
    pub key_pem: String,
    pub not_after: i64,
}

/// The certificate in `/etc/sulam/node/tls`, if it names `domain`, is valid
/// at `now` and its key fits.
pub fn held(root: &Root, domain: &str, now: i64) -> Option<Held> {
    let chain_pem = fsutil::read_opt(&root.path(paths::SITE_CHAIN)).ok()??;
    let key_pem = fsutil::read_opt(&root.path(paths::SITE_KEY)).ok()??;
    let (names, not_before, not_after) = names_and_validity(&chain_pem).ok()?;
    if !names.iter().any(|n| n.eq_ignore_ascii_case(domain)) || now < not_before || now >= not_after
    {
        return None;
    }
    crate::site::certified_key(&chain_pem, &key_pem).ok()?;
    Some(Held {
        chain_pem,
        key_pem,
        not_after,
    })
}

/// The DNS names, start and end of the first certificate in `pem`.
pub fn names_and_validity(pem: &str) -> Result<(Vec<String>, i64, i64), String> {
    let (_, p) = x509_parser::pem::parse_x509_pem(pem.as_bytes())
        .map_err(|_| "not a PEM certificate".to_string())?;
    let (_, cert) = x509_parser::parse_x509_certificate(&p.contents)
        .map_err(|_| "not an X.509 certificate".to_string())?;
    let mut names = Vec::new();
    if let Ok(Some(san)) = cert.subject_alternative_name() {
        for n in &san.value.general_names {
            if let x509_parser::extensions::GeneralName::DNSName(d) = n {
                names.push((*d).to_owned());
            }
        }
    }
    Ok((
        names,
        cert.validity().not_before.timestamp(),
        cert.validity().not_after.timestamp(),
    ))
}

/// The ACME account, kept so later renewals reuse it. Owner-only.
#[derive(Serialize, Deserialize)]
struct StoredAccount {
    directory: String,
    credentials: AccountCredentials,
}

/// Where the key authorizations go.
#[derive(Debug, Clone)]
pub enum Answer {
    /// sulam-node's own port 80 server.
    InProcess(Challenges),
    /// Files in a folder another web server serves.
    Folder(PathBuf),
}

/// Why no certificate was requested.
#[derive(Debug, PartialEq, Eq)]
pub enum ObtainError {
    /// The operator has not agreed to the ACME server's terms.
    NoAgreement,
    Failed(String),
}

impl std::fmt::Display for ObtainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // No URL or file name: sulam-node's log filter withholds lines
            // that hold a domain-like word.
            ObtainError::NoAgreement => f.write_str(
                "the operator has not agreed to Let's Encrypt's Subscriber Agreement; run \
                 `sulam install --resume` and agree at its prompt, or set \
                 acme.accept_terms = true in the installer's config",
            ),
            ObtainError::Failed(e) => f.write_str(e),
        }
    }
}

/// Requests a certificate for the site's domain and writes it (key first).
pub async fn obtain(root: &Root, site: &Site, answer: &Answer) -> Result<Held, ObtainError> {
    if !site.acme_terms_agreed {
        return Err(ObtainError::NoAgreement);
    }
    let fail = ObtainError::Failed;
    let directory = site.acme_directory.as_str();
    let domain = site.domain.as_str();
    let acme = |e: instant_acme::Error| ObtainError::Failed(format!("ACME: {e}"));
    fsutil::ensure_private_dir(&root.path(paths::SITE_TLS_DIR))
        .map_err(|e| fail(format!("cannot make {}: {e}", paths::SITE_TLS_DIR)))?;
    let account_path = root.path(paths::SITE_ACCOUNT);
    let stored: Option<StoredAccount> = fsutil::read_opt(&account_path)
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(|s: &StoredAccount| s.directory == directory);

    let builder = Account::builder().map_err(acme)?;
    let account = match stored {
        Some(s) => builder
            .from_credentials(s.credentials)
            .await
            .map_err(acme)?,
        None => {
            let (account, credentials) = builder
                .create(
                    &NewAccount {
                        contact: &[],
                        // Only reached when the operator agreed (above).
                        terms_of_service_agreed: true,
                        only_return_existing: false,
                    },
                    directory.to_string(),
                    None,
                )
                .await
                .map_err(acme)?;
            let json = serde_json::to_vec(&StoredAccount {
                directory: directory.to_string(),
                credentials,
            })
            .map_err(|e| fail(e.to_string()))?;
            fsutil::write_private(&account_path, &json)
                .map_err(|e| fail(format!("cannot write {}: {e}", paths::SITE_ACCOUNT)))?;
            account
        }
    };

    let ids = [Identifier::Dns(domain.to_string())];
    let mut order = account
        .new_order(&NewOrder::new(&ids))
        .await
        .map_err(acme)?;
    let mut tokens = Vec::new();
    let result = async {
        let mut authorizations = order.authorizations();
        while let Some(authz) = authorizations.next().await {
            let mut authz = authz.map_err(acme)?;
            match authz.status {
                AuthorizationStatus::Pending => {}
                AuthorizationStatus::Valid => continue,
                other => {
                    return Err(fail(format!("the ACME authorization is {other:?}")));
                }
            }
            let mut challenge = authz
                .challenge(ChallengeType::Http01)
                .ok_or_else(|| fail("the ACME server offers no HTTP-01 challenge".to_string()))?;
            let key_auth = challenge.key_authorization().as_str().to_string();
            let token = challenge.token.clone();
            match answer {
                Answer::InProcess(c) => c.insert(token.clone(), key_auth),
                Answer::Folder(dir) => {
                    write_challenge_file(dir, &token, &key_auth).map_err(|e| {
                        fail(format!(
                            "cannot write the challenge into {}: {e}",
                            dir.display()
                        ))
                    })?
                }
            }
            tokens.push(token);
            challenge.set_ready().await.map_err(acme)?;
        }
        let retry = RetryPolicy::new().timeout(Duration::from_secs(120));
        let status = order.poll_ready(&retry).await.map_err(acme)?;
        if status != OrderStatus::Ready {
            return Err(fail(format!(
                "the ACME server could not fetch the challenge over port 80 (order \
                 {status:?}). Check that the node's domain points to this server and that \
                 port 80/tcp is open, also in the provider's firewall"
            )));
        }
        let key_pem = order.finalize().await.map_err(acme)?;
        let chain_pem = order.poll_certificate(&retry).await.map_err(acme)?;
        Ok((chain_pem, key_pem))
    }
    .await;
    for t in &tokens {
        match answer {
            Answer::InProcess(c) => c.remove(t),
            Answer::Folder(dir) => {
                let _ = fsutil::remove(&dir.join(t));
            }
        }
    }
    let (chain_pem, key_pem) = result?;
    let (_, _, not_after) =
        names_and_validity(&chain_pem).map_err(|e| fail(format!("the new certificate: {e}")))?;
    crate::site::certified_key(&chain_pem, &key_pem)
        .map_err(|e| fail(format!("the new certificate: {e}")))?;
    let write = |abs: &str, text: &str| {
        fsutil::write_private(&root.path(abs), text.as_bytes())
            .map_err(|e| fail(format!("cannot write {abs}: {e}")))
    };
    write(paths::SITE_KEY, &key_pem)?;
    write(paths::SITE_CHAIN, &chain_pem)?;
    Ok(Held {
        chain_pem,
        key_pem,
        not_after,
    })
}

/// How long to wait before trying again after `failures` failed tries in a
/// row: 5 minutes, doubling, at most 6 hours. Let's Encrypt allows 5 failed
/// validations per hostname and account per hour.
pub fn retry_after(failures: u32) -> Duration {
    let mins = 5u64.saturating_mul(1u64 << failures.min(10));
    Duration::from_secs(mins.min(6 * 60) * 60)
}

/// How long to sleep while the certificate is good: until it needs renewal,
/// checked at least twice a day.
pub fn next_check(not_after: i64, now: i64) -> Duration {
    let until = (not_after - RENEW_BEFORE_SECS - now).max(60);
    Duration::from_secs(until.min(12 * 3600) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    #[test]
    fn renewal_timing() {
        let now = 1_800_000_000;
        assert!(!needs_renewal(now + 90 * DAY, now));
        assert!(!needs_renewal(now + 30 * DAY, now));
        assert!(needs_renewal(now + 30 * DAY - 1, now));
        assert!(needs_renewal(now + DAY, now));
        assert!(needs_renewal(now - 1, now));
        // Checked again twice a day while far from renewal, and just when it
        // falls due.
        assert_eq!(
            next_check(now + 90 * DAY, now),
            Duration::from_secs(12 * 3600)
        );
        assert_eq!(
            next_check(now + 30 * DAY + 3600, now),
            Duration::from_secs(3600)
        );
        assert_eq!(next_check(now + DAY, now), Duration::from_secs(60));
        assert_eq!(retry_after(0), Duration::from_secs(5 * 60));
        assert_eq!(retry_after(1), Duration::from_secs(10 * 60));
        assert_eq!(retry_after(20), Duration::from_secs(6 * 3600));
    }

    #[test]
    fn tokens_are_base64url_only() {
        assert!(token_ok("abcXYZ019-_"));
        for bad in ["", "a.b", "../x", "a/b", "a b", "a%2f", &"a".repeat(257)] {
            assert!(!token_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn challenge_files_are_world_readable_regular_files() {
        let dir = std::env::temp_dir().join(format!("sulam-acme-{}", crate::util::uuid_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        write_challenge_file(&dir, "tok", "tok.thumb").unwrap();
        let mode = std::fs::metadata(dir.join("tok"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o644);
        assert_eq!(
            read_challenge_file(&dir, "tok").as_deref(),
            Some("tok.thumb")
        );
        assert!(write_challenge_file(&dir, "../x", "y").is_err());
        // A symlink is not read, whatever it points at.
        std::fs::write(dir.join("real"), "secret").unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        assert_eq!(read_challenge_file(&dir, "link"), None);
        assert_eq!(read_challenge_file(&dir, "missing"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_held_certificate_must_name_the_domain_fit_its_key_and_be_valid() {
        let root = crate::testutil::temp_root("held");
        let now = crate::util::now_unix();
        assert_eq!(held(&root, "n1.example.org", now), None);
        let (chain, key) = crate::testutil::site_cert("n1.example.org");
        fsutil::write_private(&root.path(paths::SITE_CHAIN), chain.as_bytes()).unwrap();
        fsutil::write_private(&root.path(paths::SITE_KEY), key.as_bytes()).unwrap();
        let h = held(&root, "n1.example.org", now).unwrap();
        assert!(h.not_after > now + 60 * DAY);
        assert_eq!(
            held(&root, "N1.EXAMPLE.ORG", now).map(|h| h.not_after),
            Some(h.not_after)
        );
        assert_eq!(held(&root, "other.example.org", now), None);
        assert_eq!(held(&root, "n1.example.org", h.not_after), None);
        // A key that does not fit (a renewal that stopped between the two
        // writes) counts as no certificate.
        let (_, other_key) = crate::testutil::site_cert("n1.example.org");
        fsutil::write_private(&root.path(paths::SITE_KEY), other_key.as_bytes()).unwrap();
        assert_eq!(held(&root, "n1.example.org", now), None);
        let _ = std::fs::remove_dir_all(root.path("/"));
    }

    #[tokio::test]
    async fn without_the_agreement_nothing_is_requested() {
        let root = crate::testutil::temp_root("noagree");
        let mut s = crate::settings::tests::site_sample().site.unwrap();
        s.acme_terms_agreed = false;
        // An unreachable directory: reaching it would fail differently.
        s.acme_directory = "https://127.0.0.1:1/directory".into();
        let e = obtain(&root, &s, &Answer::InProcess(Challenges::default()))
            .await
            .unwrap_err();
        assert_eq!(e, ObtainError::NoAgreement);
        assert!(e.to_string().contains("Subscriber Agreement"));
        assert!(!root.path(paths::SITE_TLS_DIR).exists());
    }
}
