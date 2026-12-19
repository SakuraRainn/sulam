//! The changes `sulam plan add` and `retire` make to sulam.toml
//! (docs/design/plans.md, "Rules"): line edits that can be checked, so the
//! rest of the file stays as the operator wrote it, comments included.
//!
//! - `add` appends a `[[plans]]` block at the end. A `plans = []` line at
//!   the top (no plan for sale) is taken out with it.
//! - `retire` removes the `[[plans]]` table whose `id` matches, from its
//!   header to the next table header. Comment lines right above that next
//!   header stay: they describe it. Retiring the last plan writes
//!   `plans = []` at the top: no plan for sale, said on purpose.
//!
//! Each new text is parsed again before it is written: its plans must be
//! the old ones with exactly that plan added or removed, and every other
//! parsed value the same ([`check`]). The file is then written to a new
//! file next to it, read back and checked once more, the old file is kept
//! as `sulam.toml.bak-<YYYYMMDD-HHMMSS>` (UTC, root only; an existing name
//! gets `-2`, `-3`, …, as the installer's other backups), and the new file
//! renamed over it ([`write`]).

use std::fs::{self, OpenOptions, Permissions};
use std::io::Write as _;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::config::{Config, Plan};
use crate::fsutil;

/// The line `retire --last` writes at the top of the file.
pub const NO_PLAN: &str = "plans = []  # no plan for sale (sulam plan retire --last)\n";

/// Why an edit could not be made, with the lines the operator changes by
/// hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub why: String,
    /// What to change by hand, one instruction a line.
    pub by_hand: Vec<String>,
}

impl Refused {
    /// The whole message, for `path`.
    pub fn say(&self, path: &Path) -> String {
        let mut m = format!(
            "{} was left as it was: {}. Change it by hand:",
            path.display(),
            self.why
        );
        for l in &self.by_hand {
            m.push_str("\n  ");
            m.push_str(l);
        }
        m
    }
}

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// A table header: `[` first, after spaces.
fn is_header(line: &str) -> bool {
    line.trim_start().starts_with('[')
}

/// The part of a line before a comment, without white space. Good enough
/// for a header or `plans = []`, which hold no quoted `#`.
fn bare(line: &str) -> String {
    line.split('#')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn is_plans_header(line: &str) -> bool {
    is_header(line) && bare(line) == "[[plans]]"
}

/// `plans = []` before the first table header.
fn no_plan_lines(ls: &[&str]) -> Vec<usize> {
    ls.iter()
        .take_while(|l| !is_header(l))
        .enumerate()
        .filter(|(_, l)| bare(l) == "plans=[]")
        .map(|(i, _)| i)
        .collect()
}

/// A TOML basic string.
fn quoted(s: &str) -> String {
    let mut q = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => q.push_str("\\\""),
            '\\' => q.push_str("\\\\"),
            c if c.is_control() => q.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => q.push(c),
        }
    }
    q.push('"');
    q
}

/// The `[[plans]]` block for `p`, every key written out.
pub fn block(p: &Plan) -> String {
    format!(
        "[[plans]]\nid = {}\ntitle = {}\ngb = {}\ndays = {}\nprice = {}\ndelivery_hours = {}\n\
         order_limit = {}\n",
        quoted(&p.id),
        quoted(&p.title),
        p.gb,
        p.days,
        quoted(&p.price),
        p.delivery_hours,
        p.order_limit
    )
}

/// `text` with `p`'s block at the end, and a top `plans = []` taken out.
pub fn append(text: &str, p: &Plan) -> String {
    let ls = lines(text);
    let drop = no_plan_lines(&ls);
    let mut out: String = ls
        .iter()
        .enumerate()
        .filter(|(i, _)| !drop.contains(i))
        .map(|(_, l)| *l)
        .collect();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str(&block(p));
    out
}

/// Checks the appended text for `p` against the file it came from.
pub fn check_append(old: &Config, text: &str, new_text: &str, p: &Plan) -> Result<Config, Refused> {
    let mut want = old.plans.clone().unwrap_or_default();
    want.push(p.clone());
    check(old, new_text, want).map_err(|why| {
        let mut by_hand = Vec::new();
        for i in no_plan_lines(&lines(text)) {
            by_hand.push(format!("delete line {} (`plans = []`)", i + 1));
        }
        by_hand.push("add these lines at the end:".into());
        by_hand.extend(block(p).lines().map(|l| format!("  {l}")));
        Refused { why, by_hand }
    })
}

/// `text` without the `[[plans]]` table whose `id` is `id`, and its lines
/// (1-based, inclusive). With `last`, that table was the only plan:
/// `plans = []` goes at the top.
pub fn remove(text: &str, id: &str, last: bool) -> Result<(String, (usize, usize)), Refused> {
    let ls = lines(text);
    let headers: Vec<usize> = (0..ls.len()).filter(|&i| is_header(ls[i])).collect();
    let mut found = Vec::new();
    for (k, &h) in headers.iter().enumerate() {
        if !is_plans_header(ls[h]) {
            continue;
        }
        let end = headers.get(k + 1).copied().unwrap_or(ls.len());
        let body: String = ls[h + 1..end].concat();
        let named = toml::from_str::<toml::Table>(&body)
            .ok()
            .and_then(|t| t.get("id").and_then(|v| v.as_str()).map(|v| v == id))
            .unwrap_or(false);
        if named {
            found.push((h, end));
        }
    }
    let [(h, end)] = found[..] else {
        let mentions: Vec<String> = ls
            .iter()
            .enumerate()
            .filter(|(_, l)| l.contains(&format!("\"{id}\"")) || l.contains(&format!("'{id}'")))
            .map(|(i, _)| (i + 1).to_string())
            .collect();
        let at = if mentions.is_empty() {
            String::new()
        } else {
            format!(" (it is named on line {})", mentions.join(", "))
        };
        return Err(Refused {
            why: format!(
                "plan {id:?} is not a [[plans]] table of its own that can be told apart{at}"
            ),
            by_hand: vec![format!(
                "take plan {id:?} out of the file, then run `sulam plan retire {id}` again"
            )],
        });
    };
    let mut end = end;
    if end < ls.len() {
        while end > h + 1 && ls[end - 1].trim_start().starts_with('#') {
            end -= 1;
        }
    }
    let mut out = String::new();
    if last {
        out.push_str(NO_PLAN);
        out.push('\n');
    }
    out.extend(ls[..h].iter().copied());
    out.extend(ls[end..].iter().copied());
    Ok((out, (h + 1, end)))
}

/// Checks the text without plan `id` against the file it came from; the
/// lines removed are `lines`.
pub fn check_remove(
    old: &Config,
    new_text: &str,
    id: &str,
    (from, to): (usize, usize),
) -> Result<Config, Refused> {
    let want: Vec<Plan> = old
        .plans
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.id != id)
        .collect();
    check(old, new_text, want).map_err(|why| Refused {
        why,
        by_hand: vec![
            format!("delete lines {from} to {to}, the [[plans]] table of plan {id:?}"),
            format!("then run `sulam plan retire {id}` again"),
        ],
    })
}

/// Whether `new_text` reads as `old` with the plans `want` and nothing
/// else changed. Answers the new config.
pub fn check(old: &Config, new_text: &str, want: Vec<Plan>) -> Result<Config, String> {
    let new =
        Config::parse(new_text).map_err(|e| format!("the changed file does not read: {e}"))?;
    let mut expected = old.clone();
    expected.plan = None;
    expected.plans = Some(want);
    if new.plans != expected.plans {
        return Err("the changed file does not hold exactly the plans expected".into());
    }
    if new != expected {
        return Err("the change would also change a setting other than the plans".into());
    }
    Ok(new)
}

/// `<file>.bak-<YYYYMMDD-HHMMSS>` next to `path` (UTC); an existing name
/// gets `-2`, `-3`, ….
pub fn backup_path(path: &Path, now: u64) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(|| "sulam.toml".into(), |n| n.to_string_lossy().into_owned());
    let base = format!("{name}.bak-{}", crate::download::stamp(now));
    let mut p = path.with_file_name(&base);
    let mut n = 2;
    while fs::symlink_metadata(&p).is_ok() {
        p = path.with_file_name(format!("{base}-{n}"));
        n += 1;
    }
    p
}

/// Replaces `path`, which holds `old_text`, with `new_text`: written to a
/// new file next to it with the old file's mode and owner, read back and
/// checked with `ok`, the old file copied to a backup (0600), then renamed
/// over it. On any failure the file is left as it was. Answers the
/// backup's path.
pub fn write(
    path: &Path,
    old_text: &str,
    new_text: &str,
    now: u64,
    ok: impl Fn(&str) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let at = |e: std::io::Error| format!("{}: {e}", path.display());
    let meta = fs::metadata(path).map_err(at)?;
    if fs::read_to_string(path).map_err(at)? != old_text {
        return Err(format!(
            "{} changed while this ran; run the command again",
            path.display()
        ));
    }
    let tmp = fsutil::temp_path(path).map_err(at)?;
    let _ = fs::remove_file(&tmp);
    let mode = meta.mode() & 0o7777;
    let written = (|| -> Result<(), String> {
        let wat = |e: std::io::Error| format!("{}: {e}", tmp.display());
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(wat)?;
        f.write_all(new_text.as_bytes()).map_err(wat)?;
        f.sync_all().map_err(wat)?;
        std::os::unix::fs::chown(&tmp, Some(meta.uid()), Some(meta.gid())).map_err(wat)?;
        fs::set_permissions(&tmp, Permissions::from_mode(mode)).map_err(wat)?;
        let back = fs::read_to_string(&tmp).map_err(wat)?;
        if back != new_text {
            return Err("the new file did not read back as written".into());
        }
        ok(&back)
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    let backup = backup_path(path, now);
    let saved = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&backup)?;
        f.set_permissions(Permissions::from_mode(0o600))?;
        f.write_all(old_text.as_bytes())?;
        f.sync_all()
    })();
    if let Err(e) = saved {
        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_file(&backup);
        return Err(format!("{}: {e}", backup.display()));
    }
    fsutil::rename_durable(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        at(e)
    })?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::{TestDir, mode_of};

    const FILE: &str = "\
# My shop
[server]
domain = \"vpn.example.org\"

[[plans]]
id = \"p100\"   # the first
title = \"100 GB / 30 days\"
gb = 100
days = 30
price = \"5\"

# The small one
[[plans]]
id = \"p1\"
title = \"1 GB / 30 days\"
gb = 1
days = 30
price = \"1\"

[control]
rpc_urls = [\"https://rpc.example.org\"]
";

    fn plan(id: &str) -> Plan {
        Plan {
            id: id.into(),
            title: "Big \"one\"".into(),
            gb: 500,
            days: 30,
            price: "20".into(),
            delivery_hours: 2,
            order_limit: 50,
        }
    }

    #[test]
    fn append_adds_one_block_at_the_end_and_nothing_else() {
        let old = Config::parse(FILE).unwrap();
        let new = append(FILE, &plan("p500"));
        assert!(new.starts_with(FILE), "{new}");
        assert_eq!(&new[FILE.len()..], format!("\n{}", block(&plan("p500"))));
        let c = check_append(&old, FILE, &new, &plan("p500")).unwrap();
        assert_eq!(c.plans().last(), Some(&plan("p500")));
        // A file not ending in a newline.
        let short = "[server]\ndomain = \"x.example.org\"";
        let new = append(short, &plan("p2"));
        assert!(new.starts_with("[server]\ndomain = \"x.example.org\"\n\n[[plans]]\n"));
    }

    #[test]
    fn append_takes_out_the_no_plan_line() {
        let text = format!("{NO_PLAN}\n[server]\ndomain = \"x.example.org\"\n");
        let old = Config::parse(&text).unwrap();
        assert!(old.plans().is_empty());
        let new = append(&text, &plan("p2"));
        assert!(!new.contains("plans = []"), "{new}");
        let c = check_append(&old, &text, &new, &plan("p2")).unwrap();
        assert_eq!(c.plans(), [plan("p2")]);
    }

    #[test]
    fn append_onto_inline_plans_is_refused_with_the_lines_to_add() {
        let text = "plans = [{ id = \"p1\", title = \"t\", gb = 1, days = 30, price = \"1\" }]\n";
        let old = Config::parse(text).unwrap();
        let new = append(text, &plan("p2"));
        let e = check_append(&old, text, &new, &plan("p2")).unwrap_err();
        assert!(e.why.contains("does not read"), "{e:?}");
        assert!(e.by_hand.iter().any(|l| l.contains("id = \"p2\"")), "{e:?}");
    }

    #[test]
    fn remove_takes_out_exactly_the_table_and_keeps_the_next_ones_comment() {
        let old = Config::parse(FILE).unwrap();
        let (new, lines) = remove(FILE, "p100", false).unwrap();
        assert_eq!(lines, (5, 11));
        let expected = FILE.replace(
            "[[plans]]\nid = \"p100\"   # the first\ntitle = \"100 GB / 30 days\"\ngb = 100\ndays = 30\nprice = \"5\"\n\n",
            "",
        );
        assert_eq!(new, expected);
        let c = check_remove(&old, &new, "p100", lines).unwrap();
        assert_eq!(c.plans().len(), 1);
        assert_eq!(c.control, old.control);

        // The last table before [control].
        let (new, lines) = remove(FILE, "p1", false).unwrap();
        assert_eq!(lines, (13, 19));
        assert!(new.contains("# The small one\n[control]"), "{new}");
        check_remove(&old, &new, "p1", lines).unwrap();
    }

    #[test]
    fn removing_the_last_plan_writes_no_plan_at_the_top() {
        let text = "[server]\ndomain = \"x.example.org\"\n\n[[plans]]\nid = \"p1\"\ntitle = \"t\"\ngb = 1\ndays = 30\nprice = \"1\"\n";
        let old = Config::parse(text).unwrap();
        let (new, lines) = remove(text, "p1", true).unwrap();
        assert_eq!(
            new,
            format!("{NO_PLAN}\n[server]\ndomain = \"x.example.org\"\n\n")
        );
        let c = check_remove(&old, &new, "p1", lines).unwrap();
        assert!(c.plans().is_empty());
    }

    #[test]
    fn an_inline_plan_cannot_be_removed_and_its_lines_are_named() {
        let text = "\
[server]
domain = \"x.example.org\"
plans = 1
";
        assert!(Config::parse(text).is_err());
        let text = "\
plans = [
  { id = \"p1\", title = \"t\", gb = 1, days = 30, price = \"1\" },
  { id = \"p2\", title = \"t\", gb = 2, days = 30, price = \"2\" },
]
";
        Config::parse(text).unwrap();
        let e = remove(text, "p1", false).unwrap_err();
        assert!(e.why.contains("named on line 2"), "{e:?}");
        assert!(e.by_hand[0].contains("sulam plan retire p1"), "{e:?}");
    }

    #[test]
    fn an_edit_that_changes_anything_else_is_refused() {
        let old = Config::parse(FILE).unwrap();
        let (new, lines) = remove(FILE, "p100", false).unwrap();
        // The plan left behind changed too.
        let bad = new.replace("price = \"1\"", "price = \"2\"");
        let e = check_remove(&old, &bad, "p100", (5, 11)).unwrap_err();
        assert!(e.why.contains("exactly the plans"), "{e:?}");
        assert_eq!(
            e.by_hand[0],
            "delete lines 5 to 11, the [[plans]] table of plan \"p100\""
        );
        // The [control] header lost: its key would land in plan p1.
        let lost = new.replace("[control]\n", "");
        let e = check_remove(&old, &lost, "p100", lines).unwrap_err();
        assert!(e.why.contains("does not read"), "{e:?}");
        // Another setting changed along with the plans.
        let other = new.replace("vpn.example.org", "other.example.org");
        let e = check_remove(&old, &other, "p100", lines).unwrap_err();
        assert!(e.why.contains("other than the plans"), "{e:?}");
    }

    #[test]
    fn write_keeps_a_private_backup_and_never_clobbers_one() {
        let t = TestDir::new("plans-edit-write");
        let path = t.0.join("sulam.toml");
        fs::write(&path, FILE).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o640)).unwrap();
        let (new, _) = remove(FILE, "p1", false).unwrap();
        let b1 = write(&path, FILE, &new, 1_800_000_000, |_| Ok(())).unwrap();
        assert_eq!(b1, t.0.join("sulam.toml.bak-20270115-080000"));
        assert_eq!(fs::read_to_string(&b1).unwrap(), FILE);
        assert_eq!(mode_of(&b1).unwrap(), 0o600);
        assert_eq!(fs::read_to_string(&path).unwrap(), new);
        assert_eq!(mode_of(&path).unwrap(), 0o640);
        // Same second again: a new name.
        let again = append(&new, &plan("p9"));
        let b2 = write(&path, &new, &again, 1_800_000_000, |_| Ok(())).unwrap();
        assert_eq!(b2, t.0.join("sulam.toml.bak-20270115-080000-2"));
        assert_eq!(fs::read_to_string(&b1).unwrap(), FILE);

        // A failed check leaves the file and makes no backup.
        let e = write(&path, &again, "x", 1_800_000_001, |_| Err("no".into())).unwrap_err();
        assert_eq!(e, "no");
        assert_eq!(fs::read_to_string(&path).unwrap(), again);
        assert!(!t.0.join("sulam.toml.bak-20270115-080001").exists());
        assert!(!fsutil::temp_path(&path).unwrap().exists());
        // A file changed since it was read is not written.
        let e = write(&path, FILE, "x", 1_800_000_002, |_| Ok(())).unwrap_err();
        assert!(e.contains("changed while this ran"), "{e}");
    }

    #[test]
    fn titles_are_quoted() {
        assert_eq!(quoted("a \"b\" \\ c"), "\"a \\\"b\\\" \\\\ c\"");
        assert_eq!(quoted("tab\there"), "\"tab\\u0009here\"");
        let b = block(&plan("p1"));
        let t: toml::Table = toml::from_str(&b.replace("[[plans]]\n", "")).unwrap();
        assert_eq!(t["title"].as_str(), Some("Big \"one\""));
    }
}
