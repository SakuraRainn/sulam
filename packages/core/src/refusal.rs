//! What an `eravon` refusal says besides its name. Since Eravon 0.1.7 a
//! sending verb that left something undone answers `ok` false and keeps its
//! members (v0.1.7 crates/eravon-cli/src/answer.rs `undone`): an order that
//! did open still reads `state` `deployed`, a rotation part way still names
//! the `new` key and what is `left`. A caller that reads only the reason
//! would miss what did happen.

use serde_json::Value;

/// A node's answer about a send is not final: it went out, and whether it
/// took is not known (v0.1.7 CLI-SCHEMA.md:99). The same command run again
/// asks the chain first and sends nothing while that send may still land.
pub const UNCONFIRMED: &str = "E_V_UNCONFIRMED";

/// Sent and on the chain, but Eravon could not keep its own record of it (a
/// full disk). Exits 1, yet it must not be sent again (v0.1.7
/// crates/eravon-watch/src/send.rs `after_send`).
pub const UNKEPT: &str = "E_LOCAL_AFTER_SEND";

/// A refusal's members. Never printed: they can hold addresses, and a
/// rotation's answer holds the new recovery words, which are taken out here.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Members(Box<Value>);

impl Members {
    pub fn new(mut answer: Value) -> Members {
        if let Some(o) = answer.as_object_mut() {
            o.remove("phrase");
        }
        Members(Box::new(answer))
    }

    pub fn get(&self) -> &Value {
        &self.0
    }
}

impl std::fmt::Debug for Members {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Members(…)")
    }
}

/// The first transaction hash named in `detail`: [`UNKEPT`] gives the send's
/// hash there only.
pub fn tx_in(detail: &str) -> Option<String> {
    detail.match_indices("0x").find_map(|(at, _)| {
        let hex: String = detail[at + 2..]
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .collect();
        (hex.len() == 64).then(|| format!("0x{}", hex.to_ascii_lowercase()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn members_hold_no_recovery_words_and_print_nothing() {
        let m = Members::new(json!({"ok": false, "new": "0x22", "phrase": "abandon about"}));
        assert_eq!(m.get()["new"], "0x22");
        assert!(m.get().get("phrase").is_none());
        assert_eq!(format!("{m:?}"), "Members(…)");
    }

    #[test]
    fn the_hash_of_an_unkept_send_is_read_from_its_detail() {
        let tx = format!("0x{}", "ab".repeat(32));
        assert_eq!(
            tx_in(&format!(
                "{tx} \u{5df2}\u{4e0a}\u{94fe} (E_STORE_IO:disk full)"
            )),
            Some(tx)
        );
        assert_eq!(tx_in("0xab went; 0x"), None);
        assert_eq!(tx_in(&format!("0x{}", "a".repeat(40))), None, "an address");
    }
}
