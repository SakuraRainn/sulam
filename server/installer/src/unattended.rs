//! `sulam install --unattended` (docs/design/unattended.md): an install
//! that asks nothing, for a script or an agent that logs in over SSH.
//!
//! - Every answer comes from sulam.toml. Before step 0, [`missing`] lists
//!   every answer a step still to run needs and is not there; the install
//!   then stops with nothing changed.
//! - [`Silent`] is the terminal of such a run: it never asks and never
//!   shows a secret, even when there is a terminal.
//! - Step 4 writes the recovery words to [`paths::RECOVERY_WORDS`] instead
//!   of showing them (`seller::key`); while that file is there, every run
//!   says so ([`reminder`]).
//! - The mark stays in the install state until `sulam hand-back` finishes
//!   (`crate::handback`).

use std::path::Path;

use crate::config::{Config, check_rpc_url};
use crate::install;
use crate::paths::{self, Root};
use crate::preflight::Role;
use crate::state::{State, Step};
use crate::term::Term;

/// A terminal that never asks and never shows a secret, terminal or not
/// (docs/design/unattended.md, "Answers come from the file":
/// "`--unattended` with a terminal is allowed. It still asks nothing.").
pub struct Silent;

impl Term for Silent {
    fn interactive(&self) -> bool {
        false
    }

    fn ask(&mut self, _prompt: &str) -> Option<String> {
        None
    }

    fn show_secret(&mut self, _text: &str) -> Result<(), String> {
        Err("an unattended install shows no secret".into())
    }

    fn clear(&mut self) {}
}

/// docs/design/unattended.md#root-controls-the-shop, printed before step 0
/// and again at step 11.
pub fn root_controls() -> String {
    format!(
        "Root controls the shop. Whoever has root on this server controls the seller \
         key: root can read the vault passcode ({}) and the recovery-words file ({}). \
         An agent given root can therefore sign as the seller and move the vault's \
         funds, whatever the installer does. Unattended mode only keeps the recovery \
         words out of the agent's output. It does not protect the key from the agent. \
         After the install, the owner runs `sudo sulam hand-back` in their own SSH \
         session, as soon as they can.",
        paths::ERAVON_PASS,
        paths::RECOVERY_WORDS
    )
}

/// What to say while the recovery-words file is there; `None` when it is
/// not.
pub fn reminder(root: &Root) -> Option<String> {
    let path = root.path(paths::RECOVERY_WORDS);
    std::fs::symlink_metadata(&path).ok()?;
    Some(format!(
        "{} holds the seller key's recovery words. Read it in your own SSH session \
         (not through an agent, or the words reach its output), copy the 12 words to \
         paper, then delete the file (`shred -u {}`). `sudo sulam hand-back` replaces \
         these words with new ones and deletes the file.",
        paths::RECOVERY_WORDS,
        paths::RECOVERY_WORDS
    ))
}

/// Prints [`reminder`] if the file is there.
pub fn remind(root: &Root) {
    if let Some(r) = reminder(root) {
        sulam_core::outln!("Recovery words: {r}");
    }
}

/// Every answer sulam.toml lacks for the steps this run will still run
/// (`install::steps_to_run`), each with the step that needs it. Empty:
/// nothing is missing.
///
/// `eravon.upgrade` is not checked here: whether step 1 needs it depends
/// on the Eravon version an existing seller home was made by, which only
/// step 1 reads. Without it, step 1 stops before it replaces anything and
/// says to set it.
pub fn missing(state: &State, config: &Config, root: &Root) -> Vec<String> {
    let steps = install::steps_to_run(state, config);
    let runs = |s: Step| steps.contains(&s);
    let role = state.role();
    let mut out = Vec::new();
    if state.config.is_none() {
        out.push(
            "--config sulam.toml: an unattended install takes every answer from a file".into(),
        );
    }
    let node_terms_earlier =
        state.tls.as_ref().is_some_and(|t| t.terms_agreed) || state.node_terms_agreed.is_some();
    let terms_needed = (role != Role::Node && runs(Step::Tls))
        || (matches!(role, Role::All | Role::Node) && runs(Step::Start) && !node_terms_earlier);
    if terms_needed && config.acme.accept_terms != Some(true) {
        out.push(
            "[acme] accept_terms = true (steps 3 and 10: Let's Encrypt's Subscriber \
             Agreement, https://letsencrypt.org/repository/)"
                .into(),
        );
    }
    if runs(Step::Split) && state.seller.split.is_none() {
        if config.split.donations.is_empty() {
            out.push(
                "[[split.donations]] (step 6: the maintainers' addresses and shares, \
                 at least 300 bps together; there is no default)"
                    .into(),
            );
        }
        if config.split.contributors.is_empty() {
            out.push("[[split.contributors]] (step 6: the co-owners' addresses and shares)".into());
        }
    }
    if runs(Step::Judges) && config.judges.is_empty() {
        out.push("[[judges]] (step 8: at least one judge or guild; there is no default)".into());
    } else if Step::for_role(role).contains(&Step::Judges)
        && state.is_done(Step::Judges)
        && config.judges.is_empty()
    {
        // Every run applies the file's list (seller::judges::recheck).
        out.push(crate::seller::judges::EMPTY.into());
    }
    if role != Role::Node
        && runs(Step::Start)
        && config.control.rpc_urls.is_empty()
        && !rpc_urls_written(&root.path(paths::CONTROL_CONFIG))
    {
        out.push(
            "[control] rpc_urls (step 10: JSON-RPC endpoints of the network, to read who \
             paid each order)"
                .into(),
        );
    }
    if (runs(Step::Opening) || runs(Step::Plan)) && config.install.confirm_transactions {
        out.push(
            "[install] confirm_transactions = false (steps 7 and 9 send transactions; \
             nobody is there to say yes)"
                .into(),
        );
    }
    out
}

/// Whether the control config a former run wrote holds RPC endpoints that
/// step 10 keeps (as `service::rpc_urls` does).
fn rpc_urls_written(path: &Path) -> bool {
    let urls: Vec<String> = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| serde_json::from_value(v["rpc_urls"].clone()).ok())
        .unwrap_or_default();
    !urls.is_empty() && urls.iter().all(|u| check_rpc_url(u).is_ok())
}

/// The refusal when [`missing`] is not empty.
pub fn refusal(missing: &[String], config: Option<&Path>) -> String {
    let mut m =
        String::from("an unattended install asks nothing, and sulam.toml lacks these answers:\n");
    for a in missing {
        m.push_str(&format!("  - {a}\n"));
    }
    match config {
        Some(p) => m.push_str(&format!("Add them to {}, then run again.", p.display())),
        None => m.push_str("Give them in a file with --config, then run again."),
    }
    m.push_str(" Nothing was changed.");
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::TestDir;
    use sulam_core::Network;

    const FULL: &str = "\
[acme]
accept_terms = true
[install]
confirm_transactions = false
[split]
donations = [{ address = \"0x00000000000000000000000000000000000000d1\", bps = 300 }]
contributors = [{ address = \"0x00000000000000000000000000000000000000c1\", bps = 9700 }]
[[judges]]
address = \"0x00000000000000000000000000000000000000e1\"
label = \"j\"
[control]
rpc_urls = [\"https://rpc.example.org/KEY\"]
";

    fn state(role: Role) -> State {
        State::new(role, Network::Sepolia, Some("/root/sulam.toml".into()))
    }

    #[test]
    fn a_full_file_lacks_nothing() {
        let t = TestDir::new("unattended-full");
        let c = Config::parse(FULL).unwrap();
        assert_eq!(
            missing(&state(Role::All), &c, &t.root()),
            Vec::<String>::new()
        );
        assert!(missing(&state(Role::Node), &c, &t.root()).is_empty());
    }

    #[test]
    fn every_missing_answer_is_listed_at_once() {
        let t = TestDir::new("unattended-empty");
        let m = missing(&state(Role::All), &Config::default(), &t.root());
        let all = m.join("\n");
        for want in [
            "accept_terms = true",
            "[[split.donations]]",
            "[[split.contributors]]",
            "[[judges]]",
            "[control] rpc_urls",
            "confirm_transactions = false",
        ] {
            assert!(all.contains(want), "{want} in {all}");
        }
        assert_eq!(m.len(), 6, "{all}");
        // No file at all is one more.
        let s = State::new(Role::All, Network::Sepolia, None);
        let m = missing(&s, &Config::default(), &t.root());
        assert!(m[0].starts_with("--config"), "{m:?}");
        let r = refusal(&m, None);
        assert!(r.ends_with("Nothing was changed."), "{r}");
        assert!(r.contains("  - [[judges]]"), "{r}");
    }

    #[test]
    fn a_node_needs_only_the_acme_terms() {
        let t = TestDir::new("unattended-node");
        let m = missing(&state(Role::Node), &Config::default(), &t.root());
        assert_eq!(m.len(), 1, "{m:?}");
        assert!(m[0].contains("accept_terms"), "{m:?}");
    }

    #[test]
    fn steps_already_done_need_no_answer() {
        let t = TestDir::new("unattended-done");
        let mut s = state(Role::All);
        for st in [
            Step::Download,
            Step::System,
            Step::Tls,
            Step::SellerKey,
            Step::Funding,
            Step::Split,
            Step::Opening,
            Step::Judges,
        ] {
            s.mark_done(st);
        }
        s.tls = Some(crate::state::Tls {
            domain: "d".into(),
            directory: "x".into(),
            not_after: 0,
            terms_agreed: true,
        });
        // Steps 9–11 are left: the endpoints and the transactions' answer.
        let m = missing(&s, &Config::default(), &t.root()).join("\n");
        assert!(
            m.contains("rpc_urls") && m.contains("confirm_transactions"),
            "{m}"
        );
        assert!(!m.contains("accept_terms"), "{m}");
        // Step 8 is done, but every run applies the file's [[judges]]: an
        // empty list is refused, as a shop keeps at least one.
        assert!(m.contains("step 8 is done"), "{m}");
        let judged = Config::parse(
            "[[judges]]\naddress = \"0x00000000000000000000000000000000000000e1\"\nlabel = \"j\"\n",
        )
        .unwrap();
        let m = missing(&s, &judged, &t.root()).join("\n");
        assert!(!m.contains("judges"), "{m}");
        // Endpoints a former step 10 wrote into the control config count.
        let cfg = t.root().path(paths::CONTROL_CONFIG);
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(&cfg, r#"{"rpc_urls":["https://rpc.example.org/KEY"]}"#).unwrap();
        let m = missing(&s, &Config::default(), &t.root()).join("\n");
        assert!(!m.contains("rpc_urls"), "{m}");
    }

    #[test]
    fn the_silent_terminal_asks_and_shows_nothing() {
        let mut t = Silent;
        assert!(!t.interactive());
        assert_eq!(t.ask("anything? "), None);
        assert!(!t.yes("Send"));
        assert!(t.show_secret("words").is_err());
    }

    #[test]
    fn the_reminder_is_said_while_the_file_is_there() {
        let t = TestDir::new("unattended-remind");
        let root = t.root();
        assert_eq!(reminder(&root), None);
        let f = root.path(paths::RECOVERY_WORDS);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "x").unwrap();
        let r = reminder(&root).unwrap();
        assert!(r.contains("copy the 12 words to paper"), "{r}");
        assert!(r.contains("own SSH session"), "{r}");
        assert!(r.contains("delete the file"), "{r}");
        assert!(root_controls().contains(paths::ERAVON_PASS));
    }
}
