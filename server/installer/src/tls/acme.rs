//! Getting a certificate from an ACME server (Let's Encrypt) with the HTTP-01
//! challenge on port 80, in process (instant-acme), with no certbot.
//!
//! The challenge server answers only `GET /.well-known/acme-challenge/<token>`
//! for the tokens of this order and 404 to everything else. It records
//! nothing about who connects. When port 80 is taken (on `--role all` by
//! sulam-node), the answers go as files into a shared folder instead, which
//! sulam-node serves.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt,
    NewAccount, NewOrder, OrderStatus, RetryPolicy,
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// The ACME directory URL for `acme.directory` in the config: `production`
/// (the default), `staging`, or an `https://` URL.
pub fn directory_url(setting: Option<&str>) -> Result<String, String> {
    match setting.unwrap_or("production") {
        "production" => Ok(LetsEncrypt::Production.url().into()),
        "staging" => Ok(LetsEncrypt::Staging.url().into()),
        url if url.starts_with("https://") => Ok(url.into()),
        other => Err(format!(
            "acme.directory {other:?}: use production, staging or an https:// URL"
        )),
    }
}

/// Let's Encrypt's Subscriber Agreement, which the operator must agree to.
pub const TERMS_URL: &str = "https://letsencrypt.org/repository/";

/// Proof that the operator agreed to the ACME server's terms. Only [`agree`]
/// makes one, and [`obtain`] needs one: termsOfServiceAgreed is never sent
/// without the operator's yes.
#[derive(Debug)]
pub struct TermsAgreed(());

/// The operator's answer to the Subscriber Agreement: `accept_terms` from
/// sulam.toml if set; otherwise, on a terminal, the answer `ask` gets to the
/// prompt (only "y" or "yes" agree); with neither, no.
pub fn agree(
    accept_terms: Option<bool>,
    terminal: bool,
    ask: impl FnOnce(&str) -> Option<String>,
) -> Result<TermsAgreed, String> {
    let resume = "then run `sulam install --resume`";
    match accept_terms {
        Some(true) => return Ok(TermsAgreed(())),
        Some(false) => {
            return Err(format!(
                "acme.accept_terms = false: Let's Encrypt issues a certificate only to \
                 those who agree to its Subscriber Agreement ({TERMS_URL}). Set it to true, \
                 {resume}"
            ));
        }
        None => {}
    }
    if !terminal {
        return Err(format!(
            "Let's Encrypt's Subscriber Agreement ({TERMS_URL}) needs your agreement, and \
             there is no terminal to ask on. Set acme.accept_terms = true in sulam.toml \
             (--config) or run on a terminal, {resume}"
        ));
    }
    let answer = ask(&format!(
        "Let's Encrypt's Subscriber Agreement: {TERMS_URL} — agree? [y/N] "
    ))
    .unwrap_or_default();
    match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(TermsAgreed(())),
        _ => Err(format!(
            "you did not agree to Let's Encrypt's Subscriber Agreement, so no certificate \
             was requested. To agree, {resume} and answer y, or set acme.accept_terms = true"
        )),
    }
}

/// The ACME account, stored so a later run (and the control server's
/// renewals) reuse it. It holds the account's private key: owner-only.
#[derive(Serialize, Deserialize)]
pub struct StoredAccount {
    pub directory: String,
    pub credentials: AccountCredentials,
}

pub struct Issued {
    /// The certificate chain, PEM.
    pub chain_pem: String,
    /// The certificate's private key, PEM.
    pub key_pem: String,
    /// A new account to store, if one was created.
    pub new_account: Option<StoredAccount>,
}

/// The operator's agreement as an earlier run recorded it (step 3 got a yes
/// for this ACME directory): `--role all` asks for the node's certificate
/// at step 10 without asking again.
pub fn agreed_earlier(tls: Option<&crate::state::Tls>, directory: &str) -> Option<TermsAgreed> {
    tls.filter(|t| t.terms_agreed && t.directory == directory)
        .map(|_| TermsAgreed(()))
}

/// Requests a certificate for `domain`, answering the HTTP-01 challenge on
/// `listen` (port 80 in an install). When port 80 is taken and `shared` is
/// a folder, the key authorizations are written there instead: on `--role
/// all` sulam-node holds port 80 once it runs and serves that folder's
/// files (server/node/src/site.rs, `answer_plain`); with `[node]
/// site_target` the operator's web server holds it and must serve the
/// folder at `/.well-known/acme-challenge/`.
pub fn obtain(
    agreed: TermsAgreed,
    domain: &str,
    directory: &str,
    stored: Option<StoredAccount>,
    listen: &[SocketAddr],
    shared: Option<&Path>,
) -> Result<Issued, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the async runtime: {e}"))?;
    rt.block_on(obtain_async(
        agreed, domain, directory, stored, listen, shared,
    ))
}

/// Where this run answers challenges.
enum Answering {
    /// Its own server on port 80.
    Port80(tokio::task::JoinHandle<()>),
    /// Files in the shared folder.
    Folder(PathBuf),
}

/// Port 80 if it can be bound, else the shared folder if there is one.
async fn answering(
    listen: &[SocketAddr],
    shared: Option<&Path>,
    tokens: &Tokens,
) -> Result<Answering, String> {
    match bind(listen).await {
        Ok(listener) => Ok(Answering::Port80(tokio::spawn(serve(
            listener,
            tokens.clone(),
        )))),
        Err(e) => match shared.filter(|d| d.is_dir()) {
            Some(dir) => {
                sulam_core::outln!(
                    "  port 80 is taken (by sulam-node, or by your own web server with \
                     [node] site_target); the challenge goes into {} for it to serve.",
                    dir.display()
                );
                Ok(Answering::Folder(dir.to_path_buf()))
            }
            None => Err(e),
        },
    }
}

/// Writes `dir/<token>` (0644: the ACME server fetches it in plain HTTP).
pub fn write_challenge(dir: &Path, token: &str, auth: &str) -> Result<(), String> {
    let ok = !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !ok {
        return Err("the ACME server sent a token that is not base64url".into());
    }
    let path = dir.join(token);
    crate::fsutil::write_atomic(&path, auth.as_bytes(), 0o644)
        .map_err(|e| format!("{}: {e}", path.display()))
}

async fn obtain_async(
    _agreed: TermsAgreed,
    domain: &str,
    directory: &str,
    stored: Option<StoredAccount>,
    listen: &[SocketAddr],
    shared: Option<&Path>,
) -> Result<Issued, String> {
    let tokens: Tokens = Arc::new(Mutex::new(HashMap::new()));
    // Port 80 (or the shared folder) first: if neither works, fail before
    // asking for anything.
    let answering = answering(listen, shared, &tokens).await?;
    let result = order(domain, directory, stored, &tokens, &answering).await;
    match &answering {
        Answering::Port80(server) => server.abort(),
        Answering::Folder(dir) => {
            for t in tokens.lock().expect("tokens lock").keys() {
                let _ = std::fs::remove_file(dir.join(t));
            }
        }
    }
    result
}

async fn order(
    domain: &str,
    directory: &str,
    stored: Option<StoredAccount>,
    tokens: &Tokens,
    answering: &Answering,
) -> Result<Issued, String> {
    let acme = |e: instant_acme::Error| format!("ACME ({directory}): {e}");

    let builder = Account::builder().map_err(acme)?;
    let (account, new_account) = match stored.filter(|s| s.directory == directory) {
        Some(s) => (
            builder
                .from_credentials(s.credentials)
                .await
                .map_err(acme)?,
            None,
        ),
        None => {
            let (account, credentials) = builder
                .create(
                    &NewAccount {
                        contact: &[],
                        // Only reached with a TermsAgreed: the operator said yes.
                        terms_of_service_agreed: true,
                        only_return_existing: false,
                    },
                    directory.to_string(),
                    None,
                )
                .await
                .map_err(acme)?;
            let stored = StoredAccount {
                directory: directory.to_string(),
                credentials,
            };
            (account, Some(stored))
        }
    };

    let ids = [Identifier::Dns(domain.to_string())];
    let mut order = account
        .new_order(&NewOrder::new(&ids))
        .await
        .map_err(acme)?;
    let mut authorizations = order.authorizations();
    while let Some(authz) = authorizations.next().await {
        let mut authz = authz.map_err(acme)?;
        match authz.status {
            AuthorizationStatus::Pending => {}
            AuthorizationStatus::Valid => continue,
            other => return Err(format!("ACME authorization for {domain} is {other:?}")),
        }
        let mut challenge = authz
            .challenge(ChallengeType::Http01)
            .ok_or_else(|| format!("the ACME server offers no HTTP-01 challenge for {domain}"))?;
        let key_auth = challenge.key_authorization().as_str().to_string();
        tokens
            .lock()
            .expect("tokens lock")
            .insert(challenge.token.clone(), key_auth.clone());
        if let Answering::Folder(dir) = answering {
            write_challenge(dir, &challenge.token, &key_auth)?;
        }
        challenge.set_ready().await.map_err(acme)?;
    }

    let retry = RetryPolicy::new().timeout(Duration::from_secs(120));
    let status = order.poll_ready(&retry).await.map_err(acme)?;
    if status != OrderStatus::Ready {
        return Err(format!(
            "the ACME server could not check http://{domain}/.well-known/acme-challenge/ \
             (order {status:?}). Check that {domain} points to this server and that \
             port 80/tcp is open, also in the provider's firewall"
        ));
    }
    let key_pem = order.finalize().await.map_err(acme)?;
    let chain_pem = order.poll_certificate(&retry).await.map_err(acme)?;
    Ok(Issued {
        chain_pem,
        key_pem,
        new_account,
    })
}

type Tokens = Arc<Mutex<HashMap<String, String>>>;

async fn bind(addrs: &[SocketAddr]) -> Result<TcpListener, String> {
    let mut last = None;
    for a in addrs {
        match TcpListener::bind(a).await {
            Ok(l) => return Ok(l),
            Err(e) => last = Some(format!("cannot listen on {a}: {e}")),
        }
    }
    Err(last.unwrap_or_else(|| "no address to listen on".into()))
}

async fn serve(listener: TcpListener, tokens: Tokens) {
    // The peer address is dropped unread.
    while let Ok((mut stream, _)) = listener.accept().await {
        let tokens = tokens.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 4096];
            let mut n = 0;
            let read = tokio::time::timeout(Duration::from_secs(10), async {
                while n < buf.len() {
                    match stream.read(&mut buf[n..]).await {
                        Ok(0) | Err(_) => break,
                        Ok(k) => n += k,
                    }
                    if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
            })
            .await;
            if read.is_err() {
                return;
            }
            let head = String::from_utf8_lossy(&buf[..n]);
            let (status, body) = respond(&head, &tokens.lock().expect("tokens lock"));
            let reason = if status == 200 { "OK" } else { "Not Found" };
            let reply = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.shutdown().await;
        });
    }
}

/// The answer to an HTTP request head: the key authorization for a known
/// token, 404 for anything else.
pub fn respond(head: &str, tokens: &HashMap<String, String>) -> (u16, String) {
    let line = head.lines().next().unwrap_or("");
    let mut parts = line.split(' ');
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if method == "GET"
        && let Some(token) = path.strip_prefix("/.well-known/acme-challenge/")
        && let Some(auth) = tokens.get(token)
    {
        return (200, auth.clone());
    }
    (404, String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories() {
        assert_eq!(
            directory_url(None).unwrap(),
            "https://acme-v02.api.letsencrypt.org/directory"
        );
        assert_eq!(
            directory_url(Some("staging")).unwrap(),
            "https://acme-staging-v02.api.letsencrypt.org/directory"
        );
        assert_eq!(
            directory_url(Some("https://localhost:14000/dir")).unwrap(),
            "https://localhost:14000/dir"
        );
        assert!(directory_url(Some("http://insecure/dir")).is_err());
        assert!(directory_url(Some("prod")).is_err());
    }

    #[test]
    fn terms_from_the_config() {
        let never = |_: &str| -> Option<String> { panic!("asked although the config answers") };
        assert!(agree(Some(true), false, never).is_ok());
        assert!(agree(Some(true), true, never).is_ok());
        let e = agree(Some(false), true, never).unwrap_err();
        assert!(e.contains("acme.accept_terms = false"), "{e}");
        assert!(e.contains("--resume"), "{e}");
    }

    #[test]
    fn terms_on_a_terminal() {
        let mut prompt = String::new();
        let ok = agree(None, true, |p| {
            prompt = p.to_string();
            Some("y\n".into())
        });
        assert!(ok.is_ok());
        assert_eq!(
            prompt,
            "Let's Encrypt's Subscriber Agreement: https://letsencrypt.org/repository/ — agree? [y/N] "
        );
        assert!(agree(None, true, |_| Some(" YES \n".into())).is_ok());
        for no in ["\n", "n\n", "no", "sure", "yy"] {
            let e = agree(None, true, |_| Some(no.into())).unwrap_err();
            assert!(e.contains("did not agree"), "{no:?}: {e}");
        }
        // End of input counts as no.
        assert!(agree(None, true, |_| None).is_err());
    }

    #[test]
    fn terms_without_a_terminal_or_config_key() {
        let e = agree(None, false, |_| panic!("no terminal to ask on")).unwrap_err();
        assert!(e.contains("there is no terminal to ask on"), "{e}");
        assert!(e.contains("acme.accept_terms = true"), "{e}");
    }

    #[test]
    fn answers_only_known_tokens() {
        let tokens = HashMap::from([("abc".to_string(), "abc.thumb".to_string())]);
        let get = |p: &str| respond(&format!("GET {p} HTTP/1.1\r\nHost: x\r\n\r\n"), &tokens);
        assert_eq!(
            get("/.well-known/acme-challenge/abc"),
            (200, "abc.thumb".into())
        );
        assert_eq!(get("/.well-known/acme-challenge/abd").0, 404);
        assert_eq!(get("/.well-known/acme-challenge/").0, 404);
        assert_eq!(get("/").0, 404);
        assert_eq!(get("/etc/passwd").0, 404);
        assert_eq!(
            respond(
                "POST /.well-known/acme-challenge/abc HTTP/1.1\r\n\r\n",
                &tokens
            )
            .0,
            404
        );
        assert_eq!(respond("", &tokens).0, 404);
    }

    #[test]
    fn the_challenge_server_answers_over_tcp() {
        use std::io::{Read, Write};
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let tokens: Tokens = Arc::new(Mutex::new(HashMap::from([(
            "tok".to_string(),
            "tok.key".to_string(),
        )])));
        let listener = rt
            .block_on(bind(&["127.0.0.1:0".parse().unwrap()]))
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let _server = rt.spawn(serve(listener, tokens));
        // Drive the runtime on another thread while this one is the client.
        let handle = std::thread::spawn(move || {
            rt.block_on(async { tokio::time::sleep(Duration::from_secs(5)).await });
        });
        let fetch = |path: &str| {
            let mut s = std::net::TcpStream::connect(addr).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: test\r\n\r\n").unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        let ok = fetch("/.well-known/acme-challenge/tok");
        assert!(ok.starts_with("HTTP/1.1 200 OK\r\n"), "{ok}");
        assert!(ok.ends_with("\r\n\r\ntok.key"), "{ok}");
        let missing = fetch("/.well-known/acme-challenge/nope");
        assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");
        drop(handle);
    }

    /// Port 80 taken: with the shared folder the challenge goes there;
    /// without it, the error names the port.
    #[test]
    fn a_taken_port_falls_back_to_the_shared_folder() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = held.local_addr().unwrap();
        let tokens: Tokens = Arc::new(Mutex::new(HashMap::new()));
        let t = crate::fsutil::TestDir::new("acme-shared");
        let dir = t.root().path("/shared");
        std::fs::create_dir_all(&dir).unwrap();
        match rt.block_on(answering(&[addr], Some(&dir), &tokens)) {
            Ok(Answering::Folder(d)) => assert_eq!(d, dir),
            _ => panic!("expected the shared folder"),
        }
        // A folder that does not exist is no fallback.
        let missing = t.root().path("/missing");
        let e = match rt.block_on(answering(&[addr], Some(&missing), &tokens)) {
            Err(e) => e,
            Ok(_) => panic!("expected an error"),
        };
        assert!(e.contains(&format!("cannot listen on {addr}")), "{e}");
        // A free port is used first, even with a folder.
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let free_addr = free.local_addr().unwrap();
        drop(free);
        match rt.block_on(answering(&[free_addr], Some(&dir), &tokens)) {
            Ok(Answering::Port80(h)) => h.abort(),
            _ => panic!("expected its own server"),
        }
    }

    #[test]
    fn challenge_files_are_world_readable_and_tokens_checked() {
        use std::os::unix::fs::PermissionsExt;
        let t = crate::fsutil::TestDir::new("acme-write");
        let dir = t.root().path("/shared");
        std::fs::create_dir_all(&dir).unwrap();
        write_challenge(&dir, "Ab-_9", "Ab-_9.thumb").unwrap();
        let path = dir.join("Ab-_9");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Ab-_9.thumb");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);
        for bad in ["", "../x", "a/b", "a.b", "a b"] {
            assert!(write_challenge(&dir, bad, "x").is_err(), "{bad:?}");
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn a_taken_port_is_a_clear_error() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = held.local_addr().unwrap();
        let e = rt.block_on(bind(&[addr])).unwrap_err();
        assert!(e.contains(&format!("cannot listen on {addr}")), "{e}");
    }
}
