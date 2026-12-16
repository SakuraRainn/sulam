//! Reads the projects' own listings to find what can be mirrored. Plain
//! string scanning: the pages are simple, and an entry this code does not
//! understand is skipped rather than guessed at.
//!
//! The rules, as checked on 2026-12-16:
//! - GNU: `https://www.gnu.org/manual/manual.html` lists manuals as
//!   `<dt id="ID"><a href="/software/PKG/manual/">Title</a></dt>`. Each
//!   such manual page (made by gnulib's gendocs.sh) links its tarball as
//!   `PKG.html_node.tar.gz`; pages that do not, are skipped.
//! - Old GNU: `https://ftp.gnu.org/old-gnu/Manuals/` lists `DIR/PAGE.html`
//!   (DIR like `coreutils-4.5.4`); the page links
//!   `html_node/NAME.texi_html_node.tar.gz`.
//! - Python: `https://docs.python.org/3/archives/` names the newest minor
//!   versions (`python-3.N-docs-html.zip`); `https://docs.python.org/3.N/archives/`
//!   lists `python-3.N.P-docs-html.zip` for each release from 3.8 on.
//! - PostgreSQL: `https://ftp.postgresql.org/pub/source/` lists `vX.Y/`
//!   folders; `postgresql-X.Y-docs.tar.gz` is there from 17.0 on only.

use std::collections::BTreeMap;

/// Every `href` value in `html`, in order, unescaped.
pub fn hrefs(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find("href=") {
        let start = at + i + 5;
        let rest = &html[start..];
        let (value, used) = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => match rest[1..].find(q) {
                Some(end) => (&rest[1..1 + end], end + 2),
                None => break,
            },
            Some(_) => {
                let end = rest
                    .find(|c: char| c.is_whitespace() || c == '>')
                    .unwrap_or(rest.len());
                (&rest[..end], end)
            }
            None => break,
        };
        out.push(unescape(value));
        at = start + used.max(1);
    }
    out
}

/// `href` resolved against the page it was found on, without its query or
/// fragment. Only `https` results, and no `..` segments.
pub fn resolve(page: &str, href: &str) -> Option<String> {
    let href = href.split(['#', '?']).next()?;
    if href.is_empty() || href.contains("..") || href.contains('\\') {
        return None;
    }
    let url = if href.starts_with("https://") {
        href.to_string()
    } else if href.contains("://") || href.starts_with("mailto:") {
        return None;
    } else if let Some(rest) = href.strip_prefix("//") {
        format!("https://{rest}")
    } else if href.starts_with('/') {
        let after = page.strip_prefix("https://")?;
        let host = after.split('/').next()?;
        format!("https://{host}{href}")
    } else {
        let base = &page[..page.rfind('/')? + 1];
        format!("{base}{}", href.trim_start_matches("./"))
    };
    url.starts_with("https://").then_some(url)
}

/// A manual on GNU's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GnuListed {
    /// The package name in `/software/PKG/manual/`.
    pub pkg: String,
    pub title: String,
}

/// The manuals on `https://www.gnu.org/manual/manual.html` that have a
/// manual page on www.gnu.org, once each, sorted by package.
pub fn gnu_manual_list(html: &str) -> Vec<GnuListed> {
    let mut found = BTreeMap::new();
    for chunk in html.split("<dt id=").skip(1) {
        let Some(a) = chunk.find("<a href=\"") else {
            continue;
        };
        let rest = &chunk[a + 9..];
        let Some(end) = rest.find('"') else { continue };
        let href = &rest[..end];
        let Some(pkg) = gnu_pkg(href) else { continue };
        let after = &rest[end..];
        let title = after
            .find('>')
            .and_then(|s| {
                after[s + 1..]
                    .find("</a>")
                    .map(|e| &after[s + 1..s + 1 + e])
            })
            .map(text)
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        found.entry(pkg.clone()).or_insert(GnuListed { pkg, title });
    }
    found.into_values().collect()
}

/// `PKG` of `/software/PKG/manual/...` on www.gnu.org.
fn gnu_pkg(href: &str) -> Option<String> {
    let path = href
        .strip_prefix("https://www.gnu.org")
        .or_else(|| href.strip_prefix("//www.gnu.org"))
        .unwrap_or(href);
    let rest = path.strip_prefix("/software/")?;
    let (pkg, after) = rest.split_once('/')?;
    (after.starts_with("manual/") && safe_name(pkg)).then(|| pkg.to_string())
}

/// A name usable as one path component: letters, digits, `-`, `_`, `.`,
/// `+`, not starting with a dot.
pub fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
}

/// The `*html_node.tar.gz` links on a GNU manual page, resolved, only on
/// GNU's own hosts.
pub fn gnu_tarballs(page_url: &str, html: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for h in hrefs(html) {
        if !h.ends_with("html_node.tar.gz") {
            continue;
        }
        let Some(url) = resolve(page_url, &h) else {
            continue;
        };
        if on_gnu_host(&url) && !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

pub fn on_gnu_host(url: &str) -> bool {
    url.starts_with("https://www.gnu.org/") || url.starts_with("https://ftp.gnu.org/")
}

/// An entry of `https://ftp.gnu.org/old-gnu/Manuals/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldGnu {
    /// The folder, e.g. `coreutils-4.5.4`.
    pub dir: String,
    /// The page in it, e.g. `coreutils.html`.
    pub page: String,
    /// `coreutils`.
    pub pkg: String,
    /// `4.5.4`, or empty when the folder has no version.
    pub version: String,
}

/// The entries of GNU's old manuals index that point into a folder of
/// their own. Links elsewhere (`/software/gcc/onlinedocs/`) are skipped.
pub fn old_gnu_index(html: &str) -> Vec<OldGnu> {
    let mut out: Vec<OldGnu> = Vec::new();
    for h in hrefs(html) {
        if h.starts_with('/') || h.contains(':') || h.contains("..") {
            continue;
        }
        let Some((dir, page)) = h.split_once('/') else {
            continue;
        };
        if !safe_name(dir) || !safe_name(page) || !page.ends_with(".html") {
            continue;
        }
        if out.iter().any(|o| o.dir == dir) {
            continue;
        }
        let (pkg, version) = split_version(dir);
        out.push(OldGnu {
            dir: dir.to_string(),
            page: page.to_string(),
            pkg,
            version,
        });
    }
    out
}

/// `coreutils-4.5.4` → (`coreutils`, `4.5.4`); `emacs-lisp-intro` → (it, ``).
pub fn split_version(dir: &str) -> (String, String) {
    let mut cut = None;
    for (i, _) in dir.match_indices('-') {
        if dir[i + 1..].starts_with(|c: char| c.is_ascii_digit()) {
            cut = Some(i);
        }
    }
    match cut {
        Some(i) if i > 0 => (dir[..i].to_string(), dir[i + 1..].to_string()),
        _ => (dir.to_string(), String::new()),
    }
}

/// The Python minor versions named on an archives page (`python-3.N...`).
pub fn python_minors(html: &str) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for h in hrefs(html) {
        let Some(rest) = h.strip_prefix("python-3.") else {
            continue;
        };
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(n) = digits.parse()
            && !out.contains(&n)
        {
            out.push(n);
        }
    }
    out.sort_unstable();
    out
}

/// The final releases of Python 3.`minor` whose HTML zip an archives page
/// lists (`python-3.12.2-docs-html.zip` → `3.12.2`), oldest first.
pub fn python_releases(html: &str, minor: u32) -> Vec<String> {
    let prefix = format!("python-3.{minor}.");
    let mut out: Vec<(u32, String)> = Vec::new();
    for h in hrefs(html) {
        let Some(patch) = h
            .strip_prefix(&prefix)
            .and_then(|r| r.strip_suffix("-docs-html.zip"))
        else {
            continue;
        };
        if let Ok(p) = patch.parse::<u32>()
            && patch.chars().all(|c| c.is_ascii_digit())
            && !out.iter().any(|(q, _)| *q == p)
        {
            out.push((p, format!("3.{minor}.{p}")));
        }
    }
    out.sort();
    out.into_iter().map(|(_, v)| v).collect()
}

/// The final PostgreSQL releases (`vX.Y/`) on the source listing, as
/// (major, minor), sorted. Betas and release candidates are left out.
pub fn pg_versions(html: &str) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for h in hrefs(html) {
        let Some(v) = h.strip_prefix('v').and_then(|r| r.strip_suffix('/')) else {
            continue;
        };
        let Some((a, b)) = v.split_once('.') else {
            continue;
        };
        let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
        if digits(a)
            && digits(b)
            && let (Ok(a), Ok(b)) = (a.parse(), b.parse())
        {
            out.push((a, b));
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The text of an HTML page or fragment: tags dropped, entities decoded,
/// white space collapsed.
pub fn text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        out.push(' ');
        let after = &rest[i..];
        let skip_to = |close: &str| {
            after
                .to_ascii_lowercase()
                .find(close)
                .map_or(after.len(), |e| e + close.len())
        };
        let head = &after.as_bytes()[..after.len().min(7)];
        let end = if head.eq_ignore_ascii_case(b"<script") {
            skip_to("</script>")
        } else if head.len() >= 6 && head[..6].eq_ignore_ascii_case(b"<style") {
            skip_to("</style>")
        } else if after.starts_with("<!--") {
            after.find("-->").map_or(after.len(), |e| e + 3)
        } else {
            after.find('>').map_or(after.len(), |e| e + 1)
        };
        rest = &after[end..];
    }
    out.push_str(rest);
    unescape(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The `<title>` of a page, as text.
#[cfg(test)]
pub fn title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open_end = start + lower[start..].find('>')? + 1;
    let end = open_end + lower[open_end..].find("</title>")?;
    let t = text(&html[open_end..end]);
    (!t.is_empty()).then_some(t)
}

/// The first `version X.Y` in a text, e.g. from "This manual documents
/// version 9.5 of the GNU core utilities".
pub fn version_in(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find("version ") {
        let start = at + i + 8;
        let v: String = text[start..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
            .collect();
        let v = v.trim_end_matches(['.', '-']);
        if v.starts_with(|c: char| c.is_ascii_digit()) && v.contains('.') && v.len() <= 20 {
            return Some(v.to_string());
        }
        at = start;
    }
    None
}

/// Decodes the HTML entities these pages use.
pub fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        let Some(semi) = after[..after.len().min(12)].find(';') else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        let name = &after[1..semi];
        let ch = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => name
                .strip_prefix("#x")
                .or_else(|| name.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &after[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines as on https://www.gnu.org/manual/manual.html (2026-12-16).
    const GNU_LIST: &str = r##"
<h3 id="Archiving"><a href="//directory.fsf.org/category/archiving/">Archiving</a>
    title='Back to categories' href='#categories'>&#11165;</a></span></h3>
<dl>
<dt id="cpio"><a href="/software/cpio/manual/">Cpio</a></dt>
<dd>Manage cpio and tar file archives.
    [<a href="/software/cpio/">cpio&nbsp;home</a>]</dd>
<dt id="paxutils"><a href="/software/paxutils/">Paxutils</a></dt>
<dt id="gnuradio"><a href="https://web.archive.org/web/2026/https://wiki.gnuradio.org/">Radio</a></dt>
<dt id="tar"><a href="/software/tar/manual/">Tar</a></dt>
<dt id="diffutils"><a href="/software/diffutils/manual/html_node/">Diffutils &amp; patch</a></dt>
<dt id="coreutils"><a href="/software/coreutils/manual/">Coreutils</a></dt>
<dt id="coreutils"><a href="/software/coreutils/manual/">Coreutils again</a></dt>
<dt id="bad"><a href="/software/../etc/manual/">Bad</a></dt>
"##;

    #[test]
    fn gnu_list() {
        let l = gnu_manual_list(GNU_LIST);
        let got: Vec<(&str, &str)> = l
            .iter()
            .map(|g| (g.pkg.as_str(), g.title.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("coreutils", "Coreutils"),
                ("cpio", "Cpio"),
                ("diffutils", "Diffutils & patch"),
                ("tar", "Tar"),
            ]
        );
    }

    /// Links as on https://www.gnu.org/software/coreutils/manual/.
    #[test]
    fn gnu_manual_page_tarballs() {
        let page = "https://www.gnu.org/software/coreutils/manual/";
        let html = r#"<a href="coreutils.html">one page</a>
            <a href="html_node/index.html">by node</a>
            <a href="coreutils.html_node.tar.gz">tar</a>
            <a href="coreutils.html_node.tar.gz">again</a>
            <a href="https://evil.example/x.html_node.tar.gz">elsewhere</a>
            <a href="../../x.html_node.tar.gz">up</a>"#;
        assert_eq!(
            gnu_tarballs(page, html),
            ["https://www.gnu.org/software/coreutils/manual/coreutils.html_node.tar.gz"]
        );
        assert!(gnu_tarballs(page, "<a href=\"coreutils.pdf\">pdf</a>").is_empty());
    }

    /// Lines as on https://ftp.gnu.org/old-gnu/Manuals/ and a manual's page.
    #[test]
    fn old_gnu() {
        let html = r#"[ <A HREF="/manual/manual.html">English</a>
  <li><a href="acct-6.3.2/accounting.html">acct-6.3.2</a>
  <li><a href="coreutils-4.5.4/coreutils.html">coreutils-4.5.4</a>
  <li><a href="elisp-manual-21-2.8/elisp.html">elisp</a>
  <li><a href="emacs-lisp-intro/emacs-lisp-intro.html">intro</a>
  <li><a href="/software/gcc/onlinedocs/">gcc</a>
  <li><a href="nano-0.9.99pre3">nano</a>
  <li><a href="mailto:webmasters@www.gnu.org">mail</a>"#;
        let l = old_gnu_index(html);
        let got: Vec<(&str, &str, &str, &str)> = l
            .iter()
            .map(|o| {
                (
                    o.dir.as_str(),
                    o.page.as_str(),
                    o.pkg.as_str(),
                    o.version.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("acct-6.3.2", "accounting.html", "acct", "6.3.2"),
                ("coreutils-4.5.4", "coreutils.html", "coreutils", "4.5.4"),
                (
                    "elisp-manual-21-2.8",
                    "elisp.html",
                    "elisp-manual-21",
                    "2.8"
                ),
                (
                    "emacs-lisp-intro",
                    "emacs-lisp-intro.html",
                    "emacs-lisp-intro",
                    ""
                ),
            ]
        );
        let page = "https://ftp.gnu.org/old-gnu/Manuals/coreutils-4.5.4/coreutils.html";
        let html = r#"<a HREF="html_mono/coreutils.html">mono</a>
            <a href="html_chapter/coreutils.texi_html_chapter.tar.gz">ch</a>
            <a href="html_node/coreutils.texi_html_node.tar.gz">node</a>"#;
        assert_eq!(
            gnu_tarballs(page, html),
            [
                "https://ftp.gnu.org/old-gnu/Manuals/coreutils-4.5.4/html_node/coreutils.texi_html_node.tar.gz"
            ]
        );
    }

    /// Names as on https://docs.python.org/3/archives/ and /3.12/archives/.
    #[test]
    fn python() {
        let current = r#"<a href="../">../</a>
            <a href="python-3.15-docs-html.zip">x</a>
            <a href="python-3.16-docs-html.zip">x</a>"#;
        assert_eq!(python_minors(current), [15, 16]);
        let html = r#"<a href="python-3.12-docs-html.zip">rolling</a>
            <a href="python-3.12.0-docs-html.zip">x</a>
            <a href="python-3.12.0a1-docs-html.zip">alpha</a>
            <a href="python-3.12.0rc2-docs-html.zip">rc</a>
            <a href="python-3.12.10-docs-html.zip">x</a>
            <a href="python-3.12.2-docs-html.zip">x</a>
            <a href="python-3.12.2-docs-html.tar.bz2">bz2</a>
            <a href="python-3.12.2-docs-pdf-a4.zip">pdf</a>
            <a href="python-3.13.0-docs-html.zip">other minor</a>"#;
        assert_eq!(python_releases(html, 12), ["3.12.0", "3.12.2", "3.12.10"]);
    }

    /// Names as on https://ftp.postgresql.org/pub/source/.
    #[test]
    fn postgresql() {
        let html = r#"<a href="../">../</a>
            <a href="v17.0/">v17.0/</a> <a href="v17.10/">v17.10/</a>
            <a href="v9.6.24/">old three-part</a> <a href="v19beta1/">beta</a>
            <a href="v19rc1/">rc</a> <a href="v19.0/">v19.0/</a>"#;
        assert_eq!(pg_versions(html), [(17, 0), (17, 10), (19, 0)]);
    }

    #[test]
    fn urls() {
        let p = "https://www.gnu.org/software/tar/manual/";
        assert_eq!(
            resolve(p, "/licenses/fdl-1.3.txt").as_deref(),
            Some("https://www.gnu.org/licenses/fdl-1.3.txt")
        );
        assert_eq!(
            resolve(p, "//ftp.gnu.org/x").as_deref(),
            Some("https://ftp.gnu.org/x")
        );
        assert_eq!(
            resolve(p, "./tar.html_node.tar.gz#x").as_deref(),
            Some("https://www.gnu.org/software/tar/manual/tar.html_node.tar.gz")
        );
        assert_eq!(resolve(p, "http://www.gnu.org/x"), None);
        assert_eq!(resolve(p, "ftp://ftp.gnu.org/x"), None);
        assert_eq!(resolve(p, "../x"), None);
    }

    #[test]
    fn text_titles_and_versions() {
        let html = "<html><head><TITLE>Top (GNU Coreutils&nbsp;9.5)</TITLE>\
            <style>p{}</style><script>var x='<p>'</script></head>\
            <body><!-- c --><p>This manual documents\n version 9.5 of the GNU core \
            utilities.</p></body></html>";
        assert_eq!(title(html).as_deref(), Some("Top (GNU Coreutils 9.5)"));
        let t = text(html);
        assert!(t.ends_with("This manual documents version 9.5 of the GNU core utilities."));
        assert!(!t.contains("var x"));
        assert_eq!(version_in(&t).as_deref(), Some("9.5"));
        assert_eq!(version_in("version 3 of the License"), None);
        assert_eq!(
            unescape("a &amp; b &#169; &#xe9; &bogus; &"),
            "a & b © é &bogus; &"
        );
    }
}
