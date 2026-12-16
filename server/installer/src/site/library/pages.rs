//! The generated pages: the site's index and one entry page per source.
//! Plain HTML with an inline style and no outside resources. The wording,
//! layout and look are picked from the manifest's seed, so two nodes rarely
//! share a page, and a rerun writes the same page again.
//!
//! What every variant keeps, from the projects' trademark policies (checked
//! 2026-12-16):
//! - The words "unofficial mirror", a link to each original, and a line that
//!   the projects do not endorse the site.
//! - Trademarks as adjectives ("Python® documentation"), with ® on the first
//!   mention for Python, PostgreSQL and FreeBSD, and "FreeBSD" linked to
//!   www.freebsd.org.
//! - A trademark line per source, without "used with permission" (no
//!   permission was asked; this is nominative use).
//! - No logos and nothing else added to the copied pages.

use super::rng::{Rng, SplitMix64, below, shuffle};
use super::{Item, Kind, Manifest, Source};

/// (path from the site root, HTML) for every generated page.
pub fn render(m: &Manifest) -> Vec<(String, String)> {
    let mut out = vec![("index.html".to_string(), index(m))];
    for (i, s) in m.sources.iter().enumerate() {
        out.push((format!("{}/index.html", s.dir), source_page(m, i)));
    }
    out
}

/// Seeded choices for one page.
struct Pick(SplitMix64);

impl Pick {
    fn new(seed: u64, page: u64) -> Pick {
        Pick(SplitMix64(seed ^ page.wrapping_mul(0x9e37_79b9_7f4a_7c15)))
    }

    fn one<'a>(&mut self, options: &[&'a str]) -> &'a str {
        options[below(&mut self.0, options.len())]
    }

    fn coin(&mut self) -> bool {
        self.0.next_u64() & 1 == 1
    }
}

/// The look shared by a node's pages.
fn style(seed: u64) -> String {
    let mut p = Pick::new(seed, 0);
    let font = p.one(&[
        "Georgia, serif",
        "system-ui, sans-serif",
        "Verdana, Geneva, sans-serif",
        "\"Times New Roman\", Times, serif",
        "Helvetica, Arial, sans-serif",
        "\"DejaVu Sans\", sans-serif",
    ]);
    let width = p.one(&["38em", "42em", "46em", "50em", "56em"]);
    let line = p.one(&["1.4", "1.5", "1.55", "1.6"]);
    let colors = [
        ("#222", "#fff", "#1a4f8b"),
        ("#1d1d1d", "#fbfaf7", "#7a2e0e"),
        ("#202428", "#f6f7f9", "#0b5e57"),
        ("#111", "#fefefe", "#3b3b98"),
        ("#2b2b2b", "#fffdf8", "#285e1f"),
    ];
    let (fg, bg, link) = colors[below(&mut p.0, colors.len())];
    let margin = p.one(&["2em auto", "3em auto", "1.5em auto"]);
    format!(
        "body{{font-family:{font};max-width:{width};margin:{margin};padding:0 1em;\
         line-height:{line};color:{fg};background:{bg}}}a{{color:{link}}}\
         .note{{border-left:3px solid {link};padding-left:.8em}}\
         footer{{margin-top:3em;font-size:.85em;color:#555}}"
    )
}

fn page(seed: u64, title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{}</title>\n<style>{}</style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        esc(title),
        style(seed)
    )
}

/// The source's name as a heading, trademark marked (HTML).
fn heading(kind: Kind) -> &'static str {
    match kind {
        Kind::Gnu => "GNU manuals",
        Kind::Python => "Python® documentation",
        Kind::Postgresql => "PostgreSQL® documentation",
        Kind::Freebsd => "<a href=\"https://www.freebsd.org\">FreeBSD®</a> Handbook",
    }
}

/// Where the project publishes the source.
fn home(kind: Kind) -> &'static str {
    match kind {
        Kind::Gnu => "https://www.gnu.org/manual/",
        Kind::Python => "https://docs.python.org/",
        Kind::Postgresql => "https://www.postgresql.org/docs/",
        Kind::Freebsd => "https://docs.freebsd.org/en/books/handbook/",
    }
}

fn trademark(kind: Kind) -> &'static str {
    match kind {
        Kind::Gnu => "GNU is a registered trademark of the Free Software Foundation.",
        Kind::Python => "“Python” is a registered trademark of the Python Software Foundation.",
        Kind::Postgresql => {
            "PostgreSQL is a registered trademark of the PostgreSQL Community Association of Canada."
        }
        Kind::Freebsd => "FreeBSD is a registered trademark of The FreeBSD Foundation.",
    }
}

/// "Coreutils 4.5.4 (older edition)", "Python documentation 3.12.2".
fn label(kind: Kind, item: &Item) -> String {
    let v = item.version.as_str();
    match kind {
        Kind::Gnu if item.older && !v.is_empty() => format!("{} {v} (older edition)", item.title),
        Kind::Gnu if item.older => format!("{} (older edition)", item.title),
        Kind::Gnu if v.is_empty() => format!("{} (current edition)", item.title),
        Kind::Freebsd if !v.is_empty() => format!("{}, edition of {v}", item.title),
        _ if v.is_empty() => item.title.clone(),
        _ => format!("{} {v}", item.title),
    }
}

fn index(m: &Manifest) -> String {
    let mut p = Pick::new(m.page_seed, 1);
    let intro = p.one(&[
        "Copies of free documentation, kept here for reading.",
        "A small library of free software documentation.",
        "Manuals and handbooks from free software projects, mirrored for easy reading.",
        "Reference documentation for a few free software projects.",
        "Free documentation, copied as published.",
    ]);
    let notice = p.one(&[
        "This is an unofficial mirror. It is not affiliated with or endorsed by the projects whose documentation it copies.",
        "An unofficial mirror: these copies are not made, approved or endorsed by the projects named here.",
        "Everything here is an unofficial mirror of documentation published by its own project, which has not endorsed this site.",
        "Unofficial mirror. The original of each copy is linked next to it; the projects do not endorse this site.",
    ]);
    let original = p.one(&["original", "official site", "upstream", "published at"]);
    let list_head = p.one(&[
        "",
        "Contents",
        "Collections",
        "On this site",
        "Available here",
    ]);
    let notice_first = p.coin();
    let use_dl = p.coin();

    let mut body = format!("<h1>{}</h1>\n", esc(&m.site_name));
    let intro_html = format!("<p>{}</p>\n", esc(intro));
    let notice_html = format!("<p class=\"note\">{}</p>\n", esc(notice));
    if notice_first {
        body.push_str(&notice_html);
        body.push_str(&intro_html);
    } else {
        body.push_str(&intro_html);
        body.push_str(&notice_html);
    }
    if !list_head.is_empty() {
        body.push_str(&format!("<h2>{list_head}</h2>\n"));
    }
    body.push_str(if use_dl { "<dl>\n" } else { "<ul>\n" });
    for s in &m.sources {
        let items: Vec<String> = s
            .items
            .iter()
            .map(|i| {
                format!(
                    "<a href=\"{}\">{}</a>",
                    esc(&i.entry),
                    esc(&label(s.kind, i))
                )
            })
            .collect();
        let link = format!(
            "<a href=\"{}/\">{}</a> (<a href=\"{}\">{original}</a>)",
            esc(&s.dir),
            heading_text(s.kind),
            home(s.kind)
        );
        if use_dl {
            body.push_str(&format!("<dt>{link}</dt>\n<dd>{}</dd>\n", items.join(", ")));
        } else {
            body.push_str(&format!("<li>{link}: {}</li>\n", items.join(", ")));
        }
    }
    body.push_str(if use_dl { "</dl>\n" } else { "</ul>\n" });
    body.push_str(&footer(
        &mut p,
        &m.sources.iter().map(|s| s.kind).collect::<Vec<_>>(),
    ));
    page(m.page_seed, &m.site_name, &body)
}

/// The heading without a link inside (it sits inside a link on the index).
fn heading_text(kind: Kind) -> &'static str {
    match kind {
        Kind::Freebsd => "FreeBSD® Handbook",
        k => heading(k),
    }
}

fn footer(p: &mut Pick, kinds: &[Kind]) -> String {
    let lead = p.one(&[
        "This site is not affiliated with, sponsored by or endorsed by any of the organizations named here.",
        "None of the organizations named here runs, sponsors or endorses this site.",
        "The projects and their foundations have no part in this site.",
    ]);
    let copied = p.one(&[
        "Each copy is unchanged and keeps its own license.",
        "The copies are not modified; each carries its license.",
        "Pages are copied as published, with their licenses.",
    ]);
    let mut lines = vec![lead.to_string(), copied.to_string()];
    let mut marks: Vec<&str> = kinds.iter().map(|k| trademark(*k)).collect();
    marks.dedup();
    lines.extend(marks.iter().map(|s| s.to_string()));
    format!(
        "<footer>\n{}</footer>\n",
        lines
            .iter()
            .map(|l| format!("<p>{}</p>\n", esc(l)))
            .collect::<String>()
    )
}

fn source_page(m: &Manifest, i: usize) -> String {
    let s: &Source = &m.sources[i];
    let mut p = Pick::new(m.page_seed, 100 + i as u64);
    let lead = p.one(&[
        "This is an unofficial mirror of the",
        "An unofficial mirror of the",
        "Here is an unofficial mirror of the",
    ]);
    let orig_word = p.one(&[
        "The original is at",
        "The originals are published at",
        "Official site:",
    ]);
    let back = p.one(&["Back to the library", "All collections", "Home", "Index"]);
    let lic_word = p.one(&["License", "Terms", "Copying conditions"]);
    let orig_link = p.one(&["original", "official copy", "upstream"]);
    let mut items: Vec<&Item> = s.items.iter().collect();
    shuffle(&mut p.0, &mut items);

    let title = format!("{} – {}", heading_text(s.kind), m.site_name);
    let mut body = format!("<h1>{}</h1>\n", heading(s.kind));
    let what = match s.kind {
        Kind::Gnu => "GNU manuals",
        Kind::Python => "Python documentation",
        Kind::Postgresql => "PostgreSQL documentation",
        Kind::Freebsd => "FreeBSD Handbook",
    };
    body.push_str(&format!(
        "<p class=\"note\">{} {what}. {orig_word} <a href=\"{h}\">{h}</a>. \
         The project does not endorse this copy.</p>\n<ul>\n",
        esc(lead),
        h = home(s.kind)
    ));
    let prefix = format!("{}/", s.dir);
    for it in items {
        let rel = |p: &str| p.strip_prefix(&prefix).unwrap_or(p).to_string();
        body.push_str(&format!(
            "<li><a href=\"{}\">{}</a> — {lic_word}: <a href=\"{}\">{}</a> — <a href=\"{}\">{orig_link}</a></li>\n",
            esc(&rel(&it.entry)),
            esc(&label(s.kind, it)),
            esc(&rel(&it.license.path)),
            esc(&it.license.name),
            esc(&it.original),
        ));
    }
    body.push_str("</ul>\n");
    body.push_str(&format!("<p><a href=\"../\">{back}</a></p>\n"));
    body.push_str(&footer(&mut p, &[s.kind]));
    page(m.page_seed, &title, &body)
}

/// Escapes text for HTML.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::site::library::unpack::Tree;
    use crate::site::library::{License, LicenseFrom, Manifest};

    fn item(dir: &str, title: &str, version: &str) -> Item {
        Item {
            name: title.to_lowercase(),
            title: title.into(),
            version: version.into(),
            older: false,
            dir: dir.into(),
            entry: format!("{dir}/index.html"),
            original: "https://example.org/original/".into(),
            license: License {
                name: "Some License".into(),
                path: format!("{dir}/license.html"),
                from: LicenseFrom::Archive,
            },
            files: vec![],
            tree: Tree {
                files: 1,
                bytes: 1,
                sha256: String::new(),
            },
        }
    }

    pub fn manifest(seed: u64) -> Manifest {
        Manifest {
            format: 1,
            site_name: "Example <Docs>".into(),
            page_seed: seed,
            sources: vec![
                Source {
                    kind: Kind::Python,
                    dir: "python".into(),
                    items: vec![item("python/3.12.2", "Python documentation", "3.12.2")],
                },
                Source {
                    kind: Kind::Freebsd,
                    dir: "handbook".into(),
                    items: vec![item("handbook/en", "FreeBSD Handbook", "June 17, 2026")],
                },
                Source {
                    kind: Kind::Gnu,
                    dir: "manuals".into(),
                    items: vec![
                        item("manuals/tar", "Tar", "1.35"),
                        Item {
                            older: true,
                            ..item("manuals/coreutils-4.5.4", "Coreutils", "4.5.4")
                        },
                    ],
                },
            ],
        }
    }

    #[test]
    fn every_page_says_unofficial_mirror_and_links_the_original() {
        for seed in 0..50 {
            let m = manifest(seed);
            for (path, html) in render(&m) {
                let lower = html.to_lowercase();
                assert!(lower.contains("unofficial mirror"), "{seed} {path}");
                assert!(!lower.contains("sulam"), "{seed} {path}");
                assert!(!lower.contains("proxy"), "{seed} {path}");
                assert!(
                    !lower.contains("src=") && !lower.contains("<link"),
                    "{path}: no outside resources"
                );
                assert!(html.contains("endorse"), "{seed} {path}");
                if path == "index.html" {
                    for h in [
                        "https://docs.python.org/",
                        "https://docs.freebsd.org/en/books/handbook/",
                        "https://www.gnu.org/manual/",
                        "href=\"python/3.12.2/index.html\"",
                        "href=\"manuals/\"",
                    ] {
                        assert!(html.contains(h), "{seed}: {h}");
                    }
                    assert!(html.contains("<title>Example &lt;Docs&gt;</title>"));
                    assert!(html.contains("Python®") && html.contains("FreeBSD®"));
                    assert!(html.contains("registered trademark of The FreeBSD Foundation"));
                } else {
                    assert!(html.contains("https://example.org/original/"), "{path}");
                    assert!(html.contains("href=\"../\""), "{path}");
                }
            }
            let gnu = &render(&m)[3].1;
            assert!(gnu.contains("Coreutils 4.5.4 (older edition)"));
            assert!(gnu.contains("href=\"coreutils-4.5.4/license.html\""));
            let bsd = &render(&m)[2].1;
            assert!(bsd.contains("<a href=\"https://www.freebsd.org\">FreeBSD®</a>"));
        }
    }

    #[test]
    fn same_seed_same_pages_other_seeds_differ() {
        assert_eq!(render(&manifest(5)), render(&manifest(5)));
        let first = render(&manifest(0))[0].1.clone();
        let differing = (1..20)
            .filter(|s| render(&manifest(*s))[0].1 != first)
            .count();
        assert!(differing >= 15, "{differing} of 19 seeds differ");
    }
}
