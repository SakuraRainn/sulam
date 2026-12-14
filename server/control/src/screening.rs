//! Sanctions screening before an order is opened
//! (docs/proposal/operator-duties.md#sanctions-screening).
//!
//! MVP: the order's addresses are checked against a local list file, one
//! `0x…` address a line (`#` starts a comment). A hit, a missing list or an
//! unreadable list flags the order: it waits in the console for the
//! operator's decision and is never opened on its own (fail closed).
//!
//! Not done here: blockchain risk data, and blocking regions (that would
//! need buyers' IP addresses, which G6 forbids keeping; see the report).

use std::collections::BTreeSet;
use std::path::Path;

/// Why an order was flagged, or `None` when it passes.
pub fn screen(list: Option<&Path>, addresses: &[&str]) -> Option<String> {
    let Some(path) = list else {
        return Some("no_sanctions_list".into());
    };
    let set = match load(path) {
        Ok(s) => s,
        Err(_) => return Some("sanctions_list_unreadable".into()),
    };
    if addresses
        .iter()
        .filter(|a| !a.is_empty())
        .any(|a| set.contains(&a.to_ascii_lowercase()))
    {
        return Some("sanctions_list_match".into());
    }
    None
}

fn load(path: &Path) -> std::io::Result<BTreeSet<String>> {
    let text = std::fs::read_to_string(path)?;
    Ok(text
        .lines()
        .map(|l| {
            l.split('#')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|l| !l.is_empty())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_hits_and_fails_closed() {
        let dir = crate::pki::tests::temp_dir("sanctions");
        let f = dir.join("list.txt");
        std::fs::write(
            &f,
            "# OFAC sample\n0xAbC0000000000000000000000000000000000001  # name\n\n",
        )
        .unwrap();
        assert_eq!(
            screen(Some(&f), &["0xabc0000000000000000000000000000000000001"]).as_deref(),
            Some("sanctions_list_match")
        );
        assert_eq!(
            screen(
                Some(&f),
                &["0x0000000000000000000000000000000000000002", ""]
            ),
            None
        );
        assert_eq!(
            screen(None, &["0x02"]).as_deref(),
            Some("no_sanctions_list")
        );
        // An empty list file (or comments only) is a list: every order passes.
        let empty = dir.join("empty.txt");
        std::fs::write(&empty, "").unwrap();
        assert_eq!(screen(Some(&empty), &["0x02"]), None);
        std::fs::write(&empty, "# no entries yet\n\n").unwrap();
        assert_eq!(screen(Some(&empty), &["0x02"]), None);
        assert_eq!(
            screen(Some(&dir.join("missing")), &["0x02"]).as_deref(),
            Some("sanctions_list_unreadable")
        );
    }
}
