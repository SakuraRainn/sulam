//! The seller-key helper (docs/design/control.md, "Seller-key helper";
//! Finding 12 and Decision 6 of the 2026-12-18 review).
//!
//! `sulam-control eravon-helper` runs as its own system user
//! (`sulam-eravon`, from `sulam-eravon.service`). It alone owns the Eravon
//! data root and gets the vault passcode (`LoadCredential=`). It listens on
//! a local Unix socket (0660, group `sulam`) and runs `eravon` for the
//! control server, which faces the internet and holds no passcode.
//!
//! It runs only the verbs in [`allow`], each with its flags and values
//! checked: the verbs `serve` uses (server/control/src/eravon.rs), and two
//! of its own that list and delete its delivery folders, and nothing else. So a server taken over cannot run `seller-payout-set`,
//! `*-wallet-send`, `seller-product-*` or any other verb, and cannot name a
//! file or a data root: the helper adds `--data`, `--now` and
//! `--passcode-file` itself, and refuses any flag it does not know.
//!
//! One request per connection, one JSON line each way:
//! `{"verb", "args": [[flag, value], …], "files": [[name, text], …]}`, and
//! `{"exit", "stdout", "stderr"}` (the run's exit code, its stdout, the
//! first line of its stderr), or `{"error": "refused" | "timeout" | "spawn"
//! | "stopping" | "busy", "why"}`. `busy`: the installer held the data
//! root's writer lock (`sulam_core::writer_lock`) too long; nothing ran. Nothing of a request is logged but its verb.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::eravon::{Eravon, EravonError, Raw};

/// How long the server waits for an answer beyond one run's own timeout:
/// the helper's wait for the data root's writer lock, and 30 s.
pub const REPLY_MARGIN_SECS: u64 = crate::eravon::WRITER_WAIT_SECS + 30;

/// The longest request line taken: a receipt is at most 16 KiB.
pub const LINE_MAX: u64 = 128 * 1024;

/// The longest delivery file taken (the subscription link).
pub const FILE_MAX: usize = 4096;

/// The one delivery file `seller-claim` is given (orders.rs `deliver`).
pub const DELIVERY_FILE: &str = "subscription.txt";

/// A request from the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub verb: String,
    #[serde(default)]
    pub args: Vec<(String, String)>,
    #[serde(default)]
    pub files: Vec<(String, String)>,
}

/// What a flag's value must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value_ {
    /// `0x` and 40 hex digits.
    Address,
    /// `0x` and 64 hex digits.
    Word,
    /// `0x` and 130 hex digits (a 65-byte signature).
    Sig,
    /// A decimal number.
    Number,
    /// `true` or `false`.
    Bool,
    /// `true` only.
    True,
    /// A local order id: letters, digits, `-`, `_`, `.`, `:`.
    Id,
    /// 64 lowercase hex digits without `0x`: a delivery folder's name.
    Hash,
    /// An `eravon-receipt:` text (eravon.rs `ReceiptPeek::parse`).
    Receipt,
    /// A judge's address or a `galeed:guild:<n>:0x…` pointer.
    Candidate,
}

use Value_ as V;

/// One form of a verb: the flags it needs, those it may have, and whether
/// it takes the delivery file.
struct Form {
    verb: &'static str,
    need: &'static [(&'static str, Value_)],
    may: &'static [(&'static str, Value_)],
    files: bool,
}

/// Every verb the helper runs, in every form `serve` gives it. Derived
/// from each `eravon` call in server/control/src (eravon.rs, judges.rs,
/// paycheck.rs, opening.rs, deposits.rs): nothing else is allowed.
const FORMS: &[Form] = &[
    // eravon.rs `contract`: read-only, no data root.
    Form {
        verb: "contract",
        need: &[],
        may: &[],
        files: false,
    },
    // `receipt_paste`.
    Form {
        verb: "seller-receipt-paste",
        need: &[("--receipt", V::Receipt)],
        may: &[],
        files: false,
    },
    // `auto_settings`: with no setting given it saves nothing and answers the
    // saved settings (opening.rs). No setting may be given.
    Form {
        verb: "seller-payways-set",
        need: &[],
        may: &[],
        files: false,
    },
    // `watch_order`, read or open.
    Form {
        verb: "seller-watch",
        need: &[("--id", V::Id)],
        may: &[("--send", V::Bool)],
        files: false,
    },
    // `watch_scan`, read only.
    Form {
        verb: "seller-watch",
        need: &[("--scan", V::True)],
        may: &[],
        files: false,
    },
    Form {
        verb: "seller-order-list",
        need: &[],
        may: &[],
        files: false,
    },
    Form {
        verb: "seller-order-show",
        need: &[("--instance", V::Address)],
        may: &[],
        files: false,
    },
    Form {
        verb: "seller-advance",
        need: &[
            ("--instance", V::Address),
            ("--case", V::Word),
            ("--seat", V::Number),
            ("--send", V::Bool),
        ],
        may: &[],
        files: false,
    },
    // `claim`: the delivery folder is the helper's own, made from `files`.
    Form {
        verb: "seller-claim",
        need: &[
            ("--instance", V::Address),
            ("--case", V::Word),
            ("--id", V::Id),
            ("--send", V::Bool),
        ],
        may: &[],
        files: true,
    },
    Form {
        verb: "seller-refund",
        need: &[("--instance", V::Address), ("--send", V::Bool)],
        may: &[],
        files: false,
    },
    Form {
        verb: "seller-confirm-bysig",
        need: &[
            ("--instance", V::Address),
            ("--sig", V::Sig),
            ("--send", V::Bool),
        ],
        may: &[],
        files: false,
    },
    // paycheck.rs: reads the payout address.
    Form {
        verb: "seller-payout-show",
        need: &[],
        may: &[],
        files: false,
    },
    // judges.rs: reads the candidate table and one candidate.
    Form {
        verb: "seller-candidate-list",
        need: &[],
        may: &[],
        files: false,
    },
    Form {
        verb: "seller-candidate-show",
        need: &[("--candidate", V::Candidate)],
        may: &[],
        files: false,
    },
    // `funds`: reads the allowance and the balance on one token
    // (deposits.rs). It sends nothing in any form (../eravon v0.1.5
    // CLI-SCHEMA.md:1315); no other wallet, seller, company or order may be
    // named.
    Form {
        verb: "seller-fund-check",
        need: &[("--token", V::Address)],
        may: &[],
        files: false,
    },
    // The helper's own: the delivery folders it keeps for `seller-claim`.
    // They run no `eravon`.
    Form {
        verb: LIST_DELIVERIES,
        need: &[],
        may: &[],
        files: false,
    },
    Form {
        verb: FORGET_DELIVERY,
        need: &[("--hash", V::Hash)],
        may: &[],
        files: false,
    },
];

/// The helper's own verb that answers its delivery folders' names.
pub const LIST_DELIVERIES: &str = "delivery-list";

/// The helper's own verb that deletes one delivery folder.
pub const FORGET_DELIVERY: &str = "delivery-forget";

/// The verbs the helper runs, for the docs and the report.
pub fn verbs() -> Vec<&'static str> {
    let mut v: Vec<&str> = FORMS.iter().map(|f| f.verb).collect();
    v.dedup();
    v
}

fn hex(s: &str, digits: usize) -> bool {
    s.strip_prefix("0x")
        .is_some_and(|h| h.len() == digits && h.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn fits(kind: Value_, v: &str) -> bool {
    match kind {
        V::Address => hex(v, 40),
        V::Word => hex(v, 64),
        V::Sig => hex(v, 130),
        V::Number => !v.is_empty() && v.len() <= 20 && v.bytes().all(|c| c.is_ascii_digit()),
        V::Bool => v == "true" || v == "false",
        V::True => v == "true",
        V::Id => {
            !v.is_empty()
                && v.len() <= 128
                && v.as_bytes()[0].is_ascii_alphanumeric()
                && v.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b':'))
        }
        V::Hash => v.len() == 64 && v.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')),
        V::Receipt => crate::eravon::ReceiptPeek::parse(v).is_ok_and(|r| r.text == v),
        V::Candidate => {
            hex(v, 40)
                || v.strip_prefix("galeed:guild:")
                    .and_then(|r| r.split_once(':'))
                    .is_some_and(|(n, a)| {
                        !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) && hex(a, 40)
                    })
        }
    }
}

fn matches(f: &Form, req: &Request) -> Result<(), String> {
    for (i, (k, _)) in req.args.iter().enumerate() {
        if req.args[..i].iter().any(|(j, _)| j == k) {
            return Err(format!("{k} given twice"));
        }
    }
    for (k, v) in &req.args {
        let kind = f
            .need
            .iter()
            .chain(f.may)
            .find(|(n, _)| n == k)
            .map(|(_, t)| *t)
            .ok_or_else(|| format!("flag {k} not allowed"))?;
        if !fits(kind, v) {
            return Err(format!("{k}: value not allowed"));
        }
    }
    if let Some((n, _)) = f
        .need
        .iter()
        .find(|(n, _)| !req.args.iter().any(|(k, _)| k == n))
    {
        return Err(format!("{n} missing"));
    }
    if f.files {
        match req.files.as_slice() {
            [(name, text)]
                if name == DELIVERY_FILE && text.len() <= FILE_MAX && !text.contains('\0') => {}
            _ => return Err(format!("needs one file, {DELIVERY_FILE}")),
        }
    } else if !req.files.is_empty() {
        return Err("takes no file".into());
    }
    Ok(())
}

/// Whether the helper runs this request: a known verb in one of its forms,
/// every flag known and given once, every value of its kind.
pub fn allow(req: &Request) -> Result<(), String> {
    let forms: Vec<&Form> = FORMS.iter().filter(|f| f.verb == req.verb).collect();
    if forms.is_empty() {
        return Err(format!("verb {} not allowed", req.verb));
    }
    let mut why = String::new();
    for f in forms {
        match matches(f, req) {
            Ok(()) => return Ok(()),
            Err(e) => why = e,
        }
    }
    Err(why)
}

/// The helper: the seat it runs `eravon` on, where it writes delivery
/// files, and the uids it answers.
pub struct Helper {
    pub eravon: Eravon,
    /// `<state>/deliveries`: one folder per order, the `--manifest-dir`.
    pub deliveries: PathBuf,
    /// Peers it answers (`SO_PEERCRED`): root, `sulam`, itself.
    pub peers: Vec<u32>,
}

impl Helper {
    /// Answers one request.
    pub async fn answer(&self, req: Request) -> Value {
        if let Err(why) = allow(&req) {
            crate::log::line(&format!("helper: refused {}: {why}", short(&req.verb)));
            return json!({"error": "refused", "why": why});
        }
        if req.verb == LIST_DELIVERIES || req.verb == FORGET_DELIVERY {
            return self.deliveries_answer(&req);
        }
        let mut args = req.args.clone();
        if req.verb == "seller-claim" {
            let id = args
                .iter()
                .find(|(k, _)| k == "--id")
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            let dir = self.deliveries.join(crate::util::sha256_hex(id.as_bytes()));
            let made = crate::util::private_dir(&self.deliveries)
                .and_then(|()| crate::util::private_dir(&dir))
                .and_then(|()| {
                    let (name, text) = &req.files[0];
                    crate::util::write_private(&dir.join(name), text.as_bytes())
                });
            if let Err(e) = made {
                return json!({"error": "spawn", "why": format!("delivery folder: {}", e.kind())});
            }
            args.push(("--manifest-dir".into(), dir.display().to_string()));
        }
        match self.eravon.run_raw(&req.verb, &args).await {
            Ok(r) => json!({
                "exit": r.code,
                "stdout": String::from_utf8_lossy(&r.stdout),
                "stderr": r.stderr,
            }),
            Err(EravonError::Timeout) => json!({"error": "timeout"}),
            Err(EravonError::Stopping) => json!({"error": "stopping"}),
            Err(EravonError::Busy) => json!({"error": "busy"}),
            Err(e) => json!({"error": "spawn", "why": e.code()}),
        }
    }
}

impl Helper {
    /// The delivery folders: listed, or one deleted. The control server
    /// deletes its own copy at expiry, at a refund or at an order's end,
    /// and has the helper delete this one then too, so the link is kept no
    /// longer than Data retention allows (docs/proposal/operator-duties.md).
    fn deliveries_answer(&self, req: &Request) -> Value {
        let done = |stdout: String| json!({"exit": 0, "stdout": stdout, "stderr": ""});
        if req.verb == LIST_DELIVERIES {
            let mut names: Vec<String> = match std::fs::read_dir(&self.deliveries) {
                Ok(it) => it
                    .filter_map(Result::ok)
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| fits(V::Hash, n))
                    .collect(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) => {
                    return json!({"error": "spawn", "why": format!("deliveries: {}", e.kind())});
                }
            };
            names.sort();
            return done(Value::from(names).to_string());
        }
        // Checked by `allow`: 64 hex digits, so it names a folder in there.
        let hash = &req.args[0].1;
        match std::fs::remove_dir_all(self.deliveries.join(hash)) {
            Ok(()) => done("{}".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => done("{}".into()),
            Err(e) => json!({"error": "spawn", "why": format!("deliveries: {}", e.kind())}),
        }
    }
}

fn short(verb: &str) -> String {
    verb.chars().take(40).collect()
}

/// Binds the socket (0660; its group is this process's group, `sulam`
/// under the unit) and serves until `stop` turns true. A run already
/// started finishes; no new connection is taken.
pub async fn serve(
    h: Arc<Helper>,
    path: &Path,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> Result<(), String> {
    let _ = std::fs::remove_file(path);
    let listener =
        UnixListener::bind(path).map_err(|e| format!("cannot bind {}: {e}", path.display()))?;
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))
            .map_err(|e| format!("cannot set mode of {}: {e}", path.display()))?;
    }
    loop {
        let accepted = tokio::select! {
            a = listener.accept() => a,
            _ = stop.wait_for(|s| *s) => break,
        };
        let Ok((stream, _)) = accepted else {
            continue;
        };
        let uid = stream.peer_cred().map(|c| c.uid()).ok();
        if !uid.is_some_and(|u| h.peers.contains(&u)) {
            crate::log::line("helper: a connection from another user was closed");
            continue;
        }
        let h = h.clone();
        tokio::spawn(async move {
            let (r, mut w) = stream.into_split();
            let mut line = String::new();
            let mut reader = BufReader::new(r.take(LINE_MAX));
            if reader.read_line(&mut line).await.is_err() {
                return;
            }
            let answer = match serde_json::from_str::<Request>(line.trim()) {
                Ok(req) => h.answer(req).await,
                Err(_) => json!({"error": "refused", "why": "bad request"}),
            };
            let mut out = serde_json::to_vec(&answer).unwrap_or_default();
            out.push(b'\n');
            let _ = w.write_all(&out).await;
        });
    }
    drop(listener);
    let _ = std::fs::remove_file(path);
    Ok(())
}

/// The server's side: sends one run to the helper at `sock` and waits at
/// most `wait` for its answer. A helper that cannot be reached is
/// [`EravonError::Spawn`] (unanswered: tried again later).
pub async fn call(
    sock: &Path,
    verb: &str,
    args: &[(String, String)],
    files: &[(String, String)],
    wait: Duration,
) -> Result<Raw, EravonError> {
    let req = Request {
        verb: verb.to_string(),
        args: args.to_vec(),
        files: files.to_vec(),
    };
    let mut line = serde_json::to_vec(&req).map_err(|e| EravonError::BadAnswer(e.to_string()))?;
    line.push(b'\n');
    let talk = async {
        let mut s = UnixStream::connect(sock)
            .await
            .map_err(|e| EravonError::Spawn(format!("helper_unreachable {}", e.kind())))?;
        s.write_all(&line)
            .await
            .map_err(|e| EravonError::Spawn(format!("helper_unreachable {}", e.kind())))?;
        let mut out = String::new();
        BufReader::new(s.take(16 * 1024 * 1024))
            .read_line(&mut out)
            .await
            .map_err(|e| EravonError::Spawn(format!("helper_unreachable {}", e.kind())))?;
        Ok::<String, EravonError>(out)
    };
    let out = match tokio::time::timeout(wait, talk).await {
        Ok(r) => r?,
        Err(_) => return Err(EravonError::Timeout),
    };
    let v: Value = serde_json::from_str(out.trim())
        .map_err(|_| EravonError::Spawn("helper_unreachable no answer".into()))?;
    let why = || {
        v.get("why")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    match v.get("error").and_then(Value::as_str) {
        None => Ok(Raw {
            code: v
                .get("exit")
                .and_then(Value::as_i64)
                .and_then(|c| i32::try_from(c).ok())
                .ok_or_else(|| EravonError::BadAnswer(format!("{verb}: helper gave no exit")))?,
            stdout: v
                .get("stdout")
                .and_then(Value::as_str)
                .unwrap_or("")
                .as_bytes()
                .to_vec(),
            stderr: v
                .get("stderr")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        }),
        Some("timeout") => Err(EravonError::Timeout),
        Some("refused") => Err(EravonError::Misuse(format!("E_HELPER_REFUSED {}", why()))),
        Some("stopping") => Err(EravonError::Spawn("helper_stopping".into())),
        Some("busy") => Err(EravonError::Busy),
        Some(_) => Err(EravonError::Spawn(why())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0x00000000000000000000000000000000000000c1";
    const W: &str = "0x00000000000000000000000000000000000000000000000000000000000000cc";

    fn req(verb: &str, args: &[(&str, &str)]) -> Request {
        Request {
            verb: verb.into(),
            args: args
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            files: Vec::new(),
        }
    }

    fn receipt() -> String {
        crate::eravon::tests::receipt("0xab", "0x00000000000000000000000000000000000000b1")
    }

    #[test]
    fn every_call_the_server_makes_is_allowed() {
        let sig = format!("0x{}", "ab".repeat(65));
        let r = receipt();
        for q in [
            req("contract", &[]),
            req("seller-receipt-paste", &[("--receipt", &r)]),
            req("seller-payways-set", &[]),
            req("seller-watch", &[("--id", "ord1")]),
            req("seller-watch", &[("--id", "ord1"), ("--send", "true")]),
            req("seller-watch", &[("--scan", "true")]),
            req("seller-order-list", &[]),
            req("seller-order-show", &[("--instance", A)]),
            req(
                "seller-advance",
                &[
                    ("--instance", A),
                    ("--case", W),
                    ("--seat", "0"),
                    ("--send", "false"),
                ],
            ),
            req("seller-refund", &[("--instance", A), ("--send", "true")]),
            req(
                "seller-confirm-bysig",
                &[("--instance", A), ("--sig", &sig), ("--send", "true")],
            ),
            req("seller-payout-show", &[]),
            req("seller-fund-check", &[("--token", A)]),
            req("seller-candidate-list", &[]),
            req("seller-candidate-show", &[("--candidate", A)]),
            req(
                "seller-candidate-show",
                &[("--candidate", &format!("galeed:guild:1:{A}"))],
            ),
        ] {
            assert_eq!(allow(&q), Ok(()), "{q:?}");
        }
        let mut claim = req(
            "seller-claim",
            &[
                ("--instance", A),
                ("--case", W),
                ("--id", "ord1"),
                ("--send", "true"),
            ],
        );
        claim.files = vec![(DELIVERY_FILE.into(), "https://x/sub/abc\n".into())];
        assert_eq!(allow(&claim), Ok(()));
    }

    #[test]
    fn verbs_that_move_money_or_change_offers_are_refused() {
        for verb in [
            "seller-payout-set",
            "seller-fund-setup",
            "seller-wallet-send",
            "buyer-wallet-send",
            "seller-product-publish",
            "seller-product-save",
            "seller-product-post",
            "seller-product-revoke",
            "seller-product-resign",
            "seller-product-new",
            "seller-candidate-add",
            "seller-candidate-remove",
            "seller-vault-init",
            "seller-offer-sign",
            "seller-terms-build",
            "buyer-open",
        ] {
            let e = allow(&req(verb, &[])).unwrap_err();
            assert!(e.contains("not allowed"), "{verb}: {e}");
        }
        // The read form only: no setting may be changed.
        assert!(allow(&req("seller-payways-set", &[("--auto-open", "true")])).is_err());
    }

    /// `seller-fund-check` runs on one token only: no other flag of the verb
    /// (v0.1.5 crates/eravon-cli/src/verbs_own.rs:163), nor a send.
    #[test]
    fn the_fund_check_takes_a_token_and_nothing_else() {
        let verb = "seller-fund-check";
        assert!(allow(&req(verb, &[])).is_err());
        assert!(allow(&req(verb, &[("--token", "USDC")])).is_err());
        for (k, v) in [
            ("--address", A),
            ("--company", A),
            ("--fund", A),
            ("--id", "ord1"),
            ("--registry", A),
            ("--usd", "true"),
            ("--desktop", "true"),
            ("--amount", "1"),
            ("--send", "true"),
        ] {
            let e = allow(&req(verb, &[("--token", A), (k, v)])).unwrap_err();
            assert!(e.contains("not allowed"), "{k}: {e}");
        }
    }

    #[test]
    fn no_data_root_passcode_or_file_can_be_named() {
        for (k, v) in [
            ("--data", "/tmp/x"),
            ("--passcode-file", "/tmp/p"),
            ("--passcode", "x"),
            ("--now", "1"),
            ("--manifest-dir", "/etc"),
            ("--out", "/tmp/o"),
        ] {
            let e = allow(&req("seller-order-list", &[(k, v)])).unwrap_err();
            assert!(e.contains("not allowed"), "{k}: {e}");
        }
        let mut claim = req(
            "seller-claim",
            &[
                ("--instance", A),
                ("--case", W),
                ("--id", "ord1"),
                ("--send", "true"),
                ("--manifest-dir", "/etc"),
            ],
        );
        claim.files = vec![(DELIVERY_FILE.into(), "x".into())];
        assert!(allow(&claim).is_err());
    }

    #[test]
    fn values_are_checked() {
        for q in [
            req("seller-order-show", &[("--instance", "0x12")]),
            req("seller-order-show", &[("--instance", "/etc/passwd")]),
            req("seller-order-show", &[("--instance", A), ("--instance", A)]),
            req("seller-order-show", &[]),
            req("seller-watch", &[("--id", "--send")]),
            req("seller-watch", &[("--id", "../x")]),
            req("seller-watch", &[("--scan", "false")]),
            req("seller-watch", &[("--id", "o"), ("--scan", "true")]),
            req("seller-refund", &[("--instance", A), ("--send", "yes")]),
            req("seller-receipt-paste", &[("--receipt", "/etc/passwd")]),
            req(
                "seller-receipt-paste",
                &[("--receipt", " eravon-receipt:e30")],
            ),
            req(
                "seller-candidate-show",
                &[("--candidate", "galeed:guild:x:0x1")],
            ),
            req(
                "seller-advance",
                &[
                    ("--instance", A),
                    ("--case", W),
                    ("--seat", "-1"),
                    ("--send", "true"),
                ],
            ),
        ] {
            assert!(allow(&q).is_err(), "{q:?}");
        }
        // The claim's file: one, by its name, short.
        let base = req(
            "seller-claim",
            &[
                ("--instance", A),
                ("--case", W),
                ("--id", "ord1"),
                ("--send", "true"),
            ],
        );
        for files in [
            vec![],
            vec![("other.txt".to_string(), "x".to_string())],
            vec![(DELIVERY_FILE.to_string(), "x".repeat(FILE_MAX + 1))],
            vec![
                (DELIVERY_FILE.to_string(), "x".to_string()),
                (DELIVERY_FILE.to_string(), "y".to_string()),
            ],
        ] {
            let mut q = base.clone();
            q.files = files;
            assert!(allow(&q).is_err(), "{q:?}");
        }
        let mut q = req("seller-order-list", &[]);
        q.files = vec![(DELIVERY_FILE.into(), "x".into())];
        assert!(allow(&q).is_err());
    }

    #[test]
    fn the_verb_list() {
        assert_eq!(
            verbs(),
            [
                "contract",
                "seller-receipt-paste",
                "seller-payways-set",
                "seller-watch",
                "seller-order-list",
                "seller-order-show",
                "seller-advance",
                "seller-claim",
                "seller-refund",
                "seller-confirm-bysig",
                "seller-payout-show",
                "seller-candidate-list",
                "seller-candidate-show",
                "seller-fund-check",
                "delivery-list",
                "delivery-forget",
            ]
        );
    }

    /// The helper answers `busy` when the installer holds the writer lock
    /// past the wait, and the server reads it as [`EravonError::Busy`].
    #[tokio::test]
    async fn a_held_writer_lock_comes_back_as_busy() {
        let dir = crate::pki::tests::temp_dir("helper-busy");
        let cfg = crate::config::EravonConfig {
            bin: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/echo-eravon"),
            data: dir.join("data"),
            passcode_file: None,
            send: false,
            timeout_secs: 10,
            helper_socket: None,
        };
        let lock = sulam_core::writer_lock::path_for(&cfg.data);
        let h = Arc::new(Helper {
            eravon: Eravon::with_credentials(
                cfg,
                &dir.join("state"),
                Arc::new(crate::util::Clock::default()),
                None,
            )
            .unwrap()
            .with_writer_wait(Duration::from_millis(200)),
            deliveries: dir.join("deliveries"),
            peers: vec![crate::runas::euid().unwrap()],
        });
        let sock = dir.join("helper.sock");
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let served = tokio::spawn({
            let (h, sock) = (h.clone(), sock.clone());
            async move { serve(h, &sock, stop_rx).await }
        });
        for _ in 0..100 {
            if sock.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let held = sulam_core::writer_lock::try_take(&lock, None)
            .unwrap()
            .unwrap();
        let r = call(
            &sock,
            "seller-order-list",
            &[],
            &[],
            Duration::from_secs(10),
        )
        .await;
        assert_eq!(r.unwrap_err(), EravonError::Busy);
        drop(held);
        let r = call(
            &sock,
            "seller-order-list",
            &[],
            &[],
            Duration::from_secs(10),
        )
        .await;
        assert_eq!(r.unwrap().code, 0);
        stop_tx.send(true).unwrap();
        served.await.unwrap().unwrap();
    }

    #[test]
    fn a_delivery_folder_is_named_by_its_hash_only() {
        let h = "ab".repeat(32);
        assert!(allow(&req(FORGET_DELIVERY, &[("--hash", &h)])).is_ok());
        assert!(allow(&req(LIST_DELIVERIES, &[])).is_ok());
        for bad in [
            "..",
            "../../etc",
            &"AB".repeat(32),
            &format!("0x{h}"),
            &h[..62],
        ] {
            assert!(
                allow(&req(FORGET_DELIVERY, &[("--hash", bad)])).is_err(),
                "{bad}"
            );
        }
        assert!(allow(&req(FORGET_DELIVERY, &[])).is_err());
    }
}
