//! Is the split still where the seller's revenue goes? (docs/design/split.md,
//! "Payout address"). Shared, so the installer (on every later run) and the
//! control server (in its daily run) make the same check.
//!
//! The caller runs `eravon seller-payout-show` (no flags: the key in
//! office) and hands its answer here. Eravon v0.1.5
//! `crates/eravon-cli/src/vaultverbs.rs` `payout_show` answers `key`,
//! `payout` (the payout address in force for that key, the key itself
//! when `payoutOwn`) and `payoutOwn`; CLI-SCHEMA.md `<seat>-payout-show`.

use serde_json::Value;

/// The Eravon verb that reads the payout address in force.
pub const PAYOUT_SHOW: &str = "seller-payout-show";

/// Checks a `seller-payout-show` answer against the recorded `split`.
/// The error says what Eravon pays to instead, and how to put it back.
pub fn check_payout_is_split(answer: &Value, split: &str) -> Result<(), String> {
    let payout = answer.get("payout").and_then(Value::as_str).unwrap_or("");
    let own = answer.get("payoutOwn").and_then(Value::as_bool);
    let fix = format!(
        "Revenue must go to the split (G2), so this stops here; nothing was changed. \
         Find out who changed it: if not you, treat the server as compromised. To put \
         it back, run `eravon seller-payout-set --address {split} --again {split}` as \
         the sulam-eravon user (the seller-key helper's) on the control server's \
         Eravon data root, with its passcode file. It applies to offers signed afterwards: plans published while it was \
         changed pay to the other address; revoke them and publish them again."
    );
    if payout.is_empty() || own.is_none() {
        return Err(format!(
            "{PAYOUT_SHOW} gave no payout address; cannot check that it is the split \
             {split}."
        ));
    }
    if own == Some(true) {
        return Err(format!(
            "Eravon pays the seller's revenue to the seller key itself ({payout}), not \
             to the split {split}. {fix}"
        ));
    }
    if !payout.eq_ignore_ascii_case(split) {
        return Err(format!(
            "Eravon pays the seller's revenue to {payout}, not to the split {split}. {fix}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SPLIT: &str = "0x917edDf18E01de40732e06445f79E67cDe15D28f";

    #[test]
    fn the_split_in_any_case_passes() {
        let a = json!({"ok": true, "key": "0x98", "payout": SPLIT.to_ascii_lowercase(), "payoutOwn": false});
        check_payout_is_split(&a, SPLIT).unwrap();
    }

    #[test]
    fn another_address_or_the_key_itself_is_refused() {
        let other = "0x1111111111111111111111111111111111111111";
        let a = json!({"ok": true, "key": "0x98", "payout": other, "payoutOwn": false});
        let e = check_payout_is_split(&a, SPLIT).unwrap_err();
        assert!(
            e.contains(&format!("to {other}, not to the split {SPLIT}")),
            "{e}"
        );
        assert!(e.contains("seller-payout-set --address"), "{e}");

        let a = json!({"ok": true, "key": "0x98", "payout": "0x98", "payoutOwn": true});
        let e = check_payout_is_split(&a, SPLIT).unwrap_err();
        assert!(e.contains("seller key itself"), "{e}");
        // payoutOwn with the split's own address still means the key.
        let a = json!({"ok": true, "payout": SPLIT, "payoutOwn": true});
        assert!(check_payout_is_split(&a, SPLIT).is_err());
    }

    #[test]
    fn an_answer_without_the_members_is_refused() {
        let e = check_payout_is_split(&json!({"ok": true}), SPLIT).unwrap_err();
        assert!(e.contains("gave no payout address"), "{e}");
        let a = json!({"ok": true, "payout": SPLIT});
        assert!(check_payout_is_split(&a, SPLIT).is_err());
    }
}
