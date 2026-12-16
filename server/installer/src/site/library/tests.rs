//! Builds against a fake web made of small fixture listings and archives.

use std::collections::BTreeMap;
use std::fs;

use super::rng::SplitMix64;
use super::unpack::fixture::{tgz, zip};
use super::*;
use crate::fsutil::{TestDir, mode_of};

/// URL → answer; records every request.
#[derive(Default, Clone)]
pub(crate) struct FakeWeb {
    pages: BTreeMap<String, Got>,
    errors: BTreeMap<String, String>,
    pub(crate) log: Vec<String>,
}

impl FakeWeb {
    fn put(&mut self, url: &str, body: impl Into<Vec<u8>>) {
        self.pages.insert(url.to_string(), Got::Body(body.into()));
    }
}

impl Fetcher for FakeWeb {
    fn get(&mut self, url: &str, max: u64) -> Result<Got, String> {
        self.log.push(url.to_string());
        if let Some(e) = self.errors.get(url) {
            return Err(e.clone());
        }
        match self.pages.get(url) {
            Some(Got::Body(b)) if b.len() as u64 > max => Err(format!("{url}: larger than {max}")),
            Some(g) => Ok(g.clone()),
            None => Ok(Got::NotFound),
        }
    }
}

/// A fetcher that must not be used.
struct NoNetwork;

impl Fetcher for NoNetwork {
    fn get(&mut self, url: &str, _: u64) -> Result<Got, String> {
        panic!("unexpected request for {url}")
    }
}

const FDL_TEXT: &str = "<h2>GNU Free Documentation License</h2>\
    <p>Version 1.3, 3 November 2008</p><p>0. PREAMBLE</p>\
    <p>1. APPLICABILITY AND DEFINITIONS</p>";

const GNU_PKGS: [&str; 12] = [
    "coreutils",
    "tar",
    "gzip",
    "sed",
    "grep",
    "make",
    "bash",
    "gawk",
    "m4",
    "bison",
    "cpio",
    "diffutils",
];

/// A web with all four sources. GNU: 12 manuals with a tarball (some hold
/// the GFDL, some name it, `m4` only has the old notice), 2 without, and
/// old editions of `coreutils` and `fileutils`.
pub(crate) fn web() -> FakeWeb {
    let mut w = FakeWeb::default();
    let mut list = String::from("<dl>\n");
    for (i, pkg) in GNU_PKGS.iter().chain(["nolink", "gone"].iter()).enumerate() {
        list.push_str(&format!(
            "<dt id=\"{pkg}\"><a href=\"/software/{pkg}/manual/\">{}</a></dt>\n",
            capitalized(pkg)
        ));
        let page = format!("https://www.gnu.org/software/{pkg}/manual/");
        match *pkg {
            "nolink" => w.put(&page, "<a href=\"nolink.pdf\">pdf</a>"),
            "gone" => w.put(&page, "<a href=\"gone.html_node.tar.gz\">tar</a>"),
            _ => {
                w.put(
                    &page,
                    format!(
                        "<a href=\"{pkg}.html\">one</a><a href=\"{pkg}.html_node.tar.gz\">nodes</a>"
                    ),
                );
                let license = match (*pkg, i % 2) {
                    ("m4", _) => "Permission is granted to make and distribute verbatim copies of this manual.".to_string(),
                    (_, 0) => "<a href=\"GNU-Free-Documentation-License.html\">GFDL</a>".to_string(),
                    _ => "under the terms of the GNU Free Documentation License, Version 1.3 or later".into(),
                };
                let index = format!(
                    "<html><title>Top ({pkg})</title><body>This manual is for {pkg} \
                     version 2.{i}. {license}</body></html>"
                );
                let mut entries: Vec<(String, u8, Vec<u8>)> = vec![
                    ("html_node/".into(), b'5', vec![]),
                    ("html_node/index.html".into(), b'0', index.into_bytes()),
                    (
                        "html_node/Invoking.html".into(),
                        b'0',
                        b"<p>invoking</p>".to_vec(),
                    ),
                ];
                if i % 2 == 0 && *pkg != "m4" {
                    entries.push((
                        "html_node/GNU-Free-Documentation-License.html".into(),
                        b'0',
                        FDL_TEXT.as_bytes().to_vec(),
                    ));
                }
                let refs: Vec<(&str, u8, &[u8])> = entries
                    .iter()
                    .map(|(n, k, d)| (n.as_str(), *k, d.as_slice()))
                    .collect();
                w.put(&format!("{page}{pkg}.html_node.tar.gz"), tgz(&refs));
            }
        }
    }
    list.push_str(
        "<dt id=\"elsewhere\"><a href=\"https://example.org/doc\">Elsewhere</a></dt>\n</dl>\n",
    );
    w.put(GNU_LIST, list);
    w.put(
        "https://www.gnu.org/licenses/fdl-1.3.txt",
        format!("GNU Free Documentation License\n{}", "0. PREAMBLE\n"),
    );

    let old = "<ul><li><a href=\"coreutils-4.5.4/coreutils.html\">coreutils-4.5.4</a>\
        <li><a href=\"fileutils-4.1/fileutils.html\">fileutils-4.1</a></ul>";
    w.put(OLD_GNU, old);
    for (dir, name) in [
        ("coreutils-4.5.4", "coreutils"),
        ("fileutils-4.1", "fileutils"),
    ] {
        w.put(
            &format!("{OLD_GNU}{dir}/{name}.html"),
            format!("<a href=\"html_node/{name}.texi_html_node.tar.gz\">nodes</a>"),
        );
        let toc = format!(
            "<p>{name} old. Permission is granted to make and distribute verbatim copies.</p>"
        );
        w.put(
            &format!("{OLD_GNU}{dir}/html_node/{name}.texi_html_node.tar.gz"),
            tgz(&[
                (&format!("{name}_toc.html"), b'0', toc.as_bytes()),
                (&format!("{name}_1.html"), b'0', b"<p>one</p>"),
            ]),
        );
    }

    w.put(
        PY_CURRENT,
        "<a href=\"python-3.12-docs-html.zip\">a</a><a href=\"python-3.13-docs-html.zip\">b</a>",
    );
    for minor in [8, 9, 10, 11, 12, 13] {
        let mut listing = String::new();
        for patch in [0, 1] {
            let v = format!("3.{minor}.{patch}");
            listing.push_str(&format!("<a href=\"python-{v}-docs-html.zip\">{v}</a>"));
            let top = format!("python-{v}-docs-html");
            w.put(
                &format!("https://docs.python.org/3.{minor}/archives/python-{v}-docs-html.zip"),
                zip(&[
                    (&format!("{top}/"), b""),
                    (
                        &format!("{top}/index.html"),
                        format!("<title>{v} Documentation</title>").as_bytes(),
                    ),
                    (&format!("{top}/license.html"), b"PSF LICENSE AGREEMENT"),
                    (&format!("{top}/library/os.html"), b"<p>os</p>"),
                ]),
            );
        }
        w.put(
            &format!("https://docs.python.org/3.{minor}/archives/"),
            listing,
        );
    }

    w.put(
        PG_SOURCE,
        "<a href=\"v16.3/\">v16.3/</a><a href=\"v17.0/\">v17.0/</a>\
        <a href=\"v18.1/\">v18.1/</a><a href=\"v19beta1/\">b</a>",
    );
    for v in ["17.0", "18.1"] {
        let top = format!("postgresql-{v}/doc/src/sgml/html");
        w.put(
            &format!("{PG_SOURCE}v{v}/postgresql-{v}-docs.tar.gz"),
            tgz(&[
                (&format!("{top}/"), b'5', b""),
                (
                    &format!("{top}/index.html"),
                    b'0',
                    format!("<title>PostgreSQL {v} Documentation</title>").as_bytes(),
                ),
                (
                    &format!("{top}/legalnotice.html"),
                    b'0',
                    b"Permission to use, copy",
                ),
            ]),
        );
    }

    w
}

fn run(t: &TestDir, w: &mut FakeWeb, seed: u64, limits: &Limits) -> Result<Built, String> {
    build(
        "docs.example.net",
        &t.0.join("site"),
        &t.0.join("state"),
        &mut SplitMix64(seed),
        w,
        limits,
    )
}

#[test]
fn builds_within_the_picking_rules() {
    let mut kinds_seen = BTreeMap::new();
    for seed in 0..12 {
        let t = TestDir::new("library-build");
        let mut w = web();
        let b = run(&t, &mut w, seed, &Limits::default()).unwrap();
        let m = &b.manifest;
        assert!(!b.reused);
        assert!(
            (2..=3).contains(&m.sources.len()),
            "{seed}: {}",
            m.sources.len()
        );
        let site = t.0.join("site");
        for s in &m.sources {
            *kinds_seen.entry(s.kind).or_insert(0) += 1;
            let n = s.items.len();
            match s.kind {
                Kind::Gnu => assert!((3..=8).contains(&n), "{seed}: {n} GNU manuals"),
                Kind::Python | Kind::Postgresql => assert!((1..=2).contains(&n)),
            }
            assert!(site.join(&s.dir).join("index.html").is_file());
            for i in &s.items {
                assert!(site.join(&i.entry).is_file(), "{}", i.entry);
                assert!(site.join(&i.license.path).is_file(), "{}", i.license.path);
                assert_eq!(tree(&site.join(&i.dir)).unwrap(), i.tree);
                assert_eq!(
                    i.files[0].role,
                    Role::Archive {
                        format: if s.kind == Kind::Python {
                            Format::Zip
                        } else {
                            Format::TarGz
                        }
                    }
                );
                assert!(i.files.iter().all(|f| f.sha256.len() == 64 && f.size > 0));
                assert!(!i.name.contains("gone") && !i.name.contains("nolink"));
            }
            if s.kind == Kind::Python && n == 2 {
                assert_ne!(
                    s.items[0].original, s.items[1].original,
                    "two different minor versions"
                );
            }
        }
        let index = fs::read_to_string(site.join("index.html")).unwrap();
        assert!(index.contains("unofficial mirror") || index.contains("Unofficial mirror"));
        assert!(index.contains("docs.example.net"));
        assert_eq!(mode_of(&site.join("index.html")).unwrap(), 0o644);
        assert_eq!(load(&t.0.join("state")).unwrap().as_ref(), Some(m));
        assert!(!t.0.join("state").join(PARTIAL).exists());
        assert!(!t.0.join(".site.staging").exists());
        // Polite: no URL is asked twice in one build.
        let mut seen = w.log.clone();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), w.log.len());
    }
    assert_eq!(kinds_seen.len(), 3, "every source comes up: {kinds_seen:?}");
}

#[test]
fn gnu_versions_and_licenses() {
    // Find a seed whose build has GNU in it.
    for seed in 0..40 {
        let t = TestDir::new("library-gnu");
        let limits = Limits {
            sources: vec![Kind::Gnu, Kind::Postgresql],
            ..Limits::default()
        };
        let b = run(&t, &mut web(), seed, &limits).unwrap();
        let gnu = b
            .manifest
            .sources
            .iter()
            .find(|s| s.kind == Kind::Gnu)
            .unwrap();
        for i in &gnu.items {
            if i.older {
                assert_eq!(i.license.from, LicenseFrom::Notice);
                assert!(i.entry.ends_with("_toc.html"), "{}", i.entry);
                assert!(["4.5.4", "4.1"].contains(&i.version.as_str()));
                continue;
            }
            let n: usize = GNU_PKGS.iter().position(|p| *p == i.name).unwrap();
            assert_eq!(i.version, format!("2.{n}"));
            match (i.name.as_str(), n % 2) {
                ("m4", _) => assert_eq!(i.license.from, LicenseFrom::Notice),
                (_, 0) => {
                    assert_eq!(i.license.from, LicenseFrom::Archive);
                    assert_eq!(i.license.name, "GNU Free Documentation License 1.3");
                }
                _ => {
                    assert_eq!(i.license.from, LicenseFrom::Fetched);
                    assert!(i.license.path.ends_with("/fdl-1.3.txt"));
                    assert_eq!(i.files.len(), 2);
                    assert_eq!(i.files[1].url, "https://www.gnu.org/licenses/fdl-1.3.txt");
                }
            }
        }
    }
}

#[test]
fn python_before_3_11_is_never_listed_or_fetched() {
    // The fake web serves 3.8 to 3.10 too; robots.txt disallows them.
    let limits = Limits {
        sources: vec![Kind::Python, Kind::Postgresql],
        ..Limits::default()
    };
    let mut minors_seen = std::collections::BTreeSet::new();
    for seed in 0..20 {
        let t = TestDir::new("library-py");
        let mut w = web();
        let b = run(&t, &mut w, seed, &limits).unwrap();
        for url in &w.log {
            for old in ["/3.8/", "/3.9/", "/3.10/"] {
                assert!(!url.contains(old), "{seed}: {url}");
            }
        }
        let py = b
            .manifest
            .sources
            .iter()
            .find(|s| s.kind == Kind::Python)
            .unwrap();
        for i in &py.items {
            let minor: u32 = i.version.split('.').nth(1).unwrap().parse().unwrap();
            assert!(minor >= PY_FIRST_MINOR, "{seed}: {}", i.version);
            minors_seen.insert(minor);
        }
    }
    assert_eq!(minors_seen.into_iter().collect::<Vec<_>>(), [11, 12, 13]);
}

#[test]
fn a_rerun_reuses_the_manifest_without_downloading() {
    let t = TestDir::new("library-rerun");
    let first = run(&t, &mut web(), 3, &Limits::default()).unwrap();
    let index = fs::read(t.0.join("site/index.html")).unwrap();
    let again = build(
        "docs.example.net",
        &t.0.join("site"),
        &t.0.join("state"),
        &mut SplitMix64(999),
        &mut NoNetwork,
        &Limits::default(),
    )
    .unwrap();
    assert!(again.reused);
    assert_eq!(again.manifest, first.manifest);
    assert_eq!(fs::read(t.0.join("site/index.html")).unwrap(), index);
    assert!(again.notes.is_empty(), "{:?}", again.notes);
}

#[test]
fn a_rerun_refetches_only_a_missing_copy_and_checks_its_hash() {
    let t = TestDir::new("library-restore");
    let mut w = web();
    let first = run(&t, &mut w, 4, &Limits::default()).unwrap();
    let item = first.manifest.sources[0].items[0].clone();
    let site = t.0.join("site");
    fs::remove_file(site.join(&item.entry)).unwrap();

    let mut w2 = w.clone();
    w2.log.clear();
    let again = run(&t, &mut w2, 77, &Limits::default()).unwrap();
    assert!(again.reused);
    assert_eq!(again.manifest, first.manifest);
    let urls: Vec<&str> = item.files.iter().map(|f| f.url.as_str()).collect();
    assert_eq!(w2.log, urls, "only that copy's files are fetched");
    assert_eq!(tree(&site.join(&item.dir)).unwrap(), item.tree);
    assert!(again.notes.iter().any(|n| n.contains("restored")));

    // The project now serves another file at that URL: refused.
    fs::remove_dir_all(site.join(&item.dir)).unwrap();
    let mut w3 = w.clone();
    w3.put(
        &item.files[0].url,
        tgz(&[("changed/index.html", b'0', b"new")]),
    );
    let e = run(&t, &mut w3, 77, &Limits::default()).unwrap_err();
    assert!(e.contains("SHA-256") && e.contains("refusing"), "{e}");
    assert!(!site.join(&item.dir).exists());

    // Or no longer serves it.
    let mut w4 = w.clone();
    w4.pages.remove(&item.files[0].url);
    let e = run(&t, &mut w4, 77, &Limits::default()).unwrap_err();
    assert!(e.contains("no longer published"), "{e}");
}

#[test]
fn a_changed_site_name_rewrites_only_the_pages() {
    let t = TestDir::new("library-rename");
    run(&t, &mut web(), 5, &Limits::default()).unwrap();
    let b = build(
        "Reading Room",
        &t.0.join("site"),
        &t.0.join("state"),
        &mut SplitMix64(1),
        &mut NoNetwork,
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(b.manifest.site_name, "Reading Room");
    let index = fs::read_to_string(t.0.join("site/index.html")).unwrap();
    assert!(index.contains("<h1>Reading Room</h1>"));
    assert_eq!(
        load(&t.0.join("state")).unwrap().unwrap().site_name,
        "Reading Room"
    );
}

#[test]
fn a_pick_over_the_size_cap_is_dropped_for_another() {
    let mut w = web();
    // Every Python release is now 3 MB unpacked.
    let big = vec![b'x'; 3_000_000];
    for minor in [8, 9, 10, 11, 12, 13] {
        for patch in [0, 1] {
            let top = format!("python-3.{minor}.{patch}-docs-html");
            w.put(
                &format!("https://docs.python.org/3.{minor}/archives/python-3.{minor}.{patch}-docs-html.zip"),
                zip(&[
                    (&format!("{top}/index.html"), b"<p>py</p>"),
                    (&format!("{top}/license.html"), b"PSF"),
                    (&format!("{top}/big.bin"), &big),
                ]),
            );
        }
    }
    let limits = Limits {
        max_bytes: 1_000_000,
        sources: vec![Kind::Python, Kind::Postgresql, Kind::Gnu],
        ..Limits::default()
    };
    for seed in 0..6 {
        let t = TestDir::new("library-cap");
        let b = run(&t, &mut w.clone(), seed, &limits).unwrap();
        let kinds: Vec<Kind> = b.manifest.sources.iter().map(|s| s.kind).collect();
        assert!(!kinds.contains(&Kind::Python), "{seed}: {kinds:?}");
        let total: u64 = b
            .manifest
            .sources
            .iter()
            .flat_map(|s| &s.items)
            .map(|i| i.tree.bytes)
            .sum();
        assert!(total <= 1_000_000);
        // Nothing of the dropped picks is left behind.
        for d in ["python", "python-docs", "py"] {
            let p = t.0.join("site").join(d);
            assert!(
                !p.exists() || fs::read_dir(&p).unwrap().count() == 0,
                "{seed}: {d}"
            );
        }
    }
}

#[test]
fn a_failing_source_is_replaced_and_fewer_than_two_is_an_error() {
    // GNU unreachable (as in the live run): Python and PostgreSQL suffice.
    let mut w = web();
    w.errors
        .insert(GNU_LIST.into(), "Network is unreachable".into());
    w.errors
        .insert(OLD_GNU.into(), "Network is unreachable".into());
    for seed in 0..8 {
        let t = TestDir::new("library-fail");
        let b = run(&t, &mut w.clone(), seed, &Limits::default()).unwrap();
        let kinds: Vec<Kind> = b.manifest.sources.iter().map(|s| s.kind).collect();
        assert_eq!(kinds.len(), 2, "{seed}");
        assert!(
            kinds.contains(&Kind::Python) && kinds.contains(&Kind::Postgresql),
            "{seed}: {kinds:?}"
        );
    }

    w.errors.insert(PG_SOURCE.into(), "timed out".into());
    let t = TestDir::new("library-fail2");
    let e = run(&t, &mut w, 8, &Limits::default()).unwrap_err();
    assert!(e.contains("only 1 source(s)"), "{e}");
    // What was built for the one source is removed again.
    let site = t.0.join("site");
    let left: Vec<_> = fs::read_dir(&site).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(load(&t.0.join("state")).unwrap().is_none());

    let t = TestDir::new("library-one");
    let limits = Limits {
        sources: vec![Kind::Gnu],
        ..Limits::default()
    };
    assert!(
        run(&t, &mut web(), 1, &limits)
            .unwrap_err()
            .contains("fewer than 2")
    );
}

#[test]
fn a_site_name_with_a_trademark_leaves_that_source_out() {
    for seed in 0..8 {
        let t = TestDir::new("library-mark");
        let b = build(
            "python-docs.example",
            &t.0.join("site"),
            &t.0.join("state"),
            &mut SplitMix64(seed),
            &mut web(),
            &Limits::default(),
        )
        .unwrap();
        let kinds: Vec<Kind> = b.manifest.sources.iter().map(|s| s.kind).collect();
        assert_eq!(kinds.len(), 2);
        assert!(!kinds.contains(&Kind::Python), "{kinds:?}");
    }
}

#[test]
fn a_half_done_build_is_cleaned_up_first() {
    let t = TestDir::new("library-partial");
    let site = t.0.join("site");
    fs::create_dir_all(site.join("leftover/x")).unwrap();
    fs::create_dir_all(t.0.join("state")).unwrap();
    fs::write(
        t.0.join("state").join(PARTIAL),
        br#"["leftover/x", "../etc"]"#,
    )
    .unwrap();
    run(&t, &mut web(), 2, &Limits::default()).unwrap();
    assert!(!site.join("leftover").exists());
    assert!(!t.0.join("state").join(PARTIAL).exists());
}

#[test]
fn entry_pages() {
    let f = |v: &[&str]| entry_page(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(
        f(&["genindex.html", "index.html", "a/index.html"]).as_deref(),
        Some("index.html")
    );
    assert_eq!(
        f(&[
            "en/books/handbook/basics/index.html",
            "en/books/handbook/index.html",
            "404.html"
        ])
        .as_deref(),
        Some("en/books/handbook/index.html")
    );
    assert_eq!(
        f(&["coreutils_1.html", "coreutils_toc.html"]).as_deref(),
        Some("coreutils_toc.html")
    );
    assert_eq!(
        f(&["b.html", "a.html", "x/a.html"]).as_deref(),
        Some("a.html")
    );
    assert_eq!(f(&["x.css"]), None);
}

/// A real build against the projects' sites, with a small cap. Run with
/// `cargo test -p sulam-installer live_library_build -- --ignored --nocapture`.
#[test]
#[ignore]
fn live_library_build() {
    let t = TestDir::new("library-live");
    let mut f = HttpFetcher::new(Politeness::default());
    let limits = Limits {
        max_bytes: 120_000_000,
        ..Limits::default()
    };
    let start = std::time::Instant::now();
    let b = build(
        "docs.example.net",
        &t.0.join("site"),
        &t.0.join("state"),
        &mut OsRng,
        &mut f,
        &limits,
    );
    let secs = start.elapsed().as_secs();
    match &b {
        Ok(b) => {
            for s in &b.manifest.sources {
                for i in &s.items {
                    eprintln!(
                        "{:?} {} {} {} files, {} bytes, license {:?} ({:?}), from {}",
                        s.kind,
                        i.title,
                        i.version,
                        i.tree.files,
                        i.tree.bytes,
                        i.license.name,
                        i.license.from,
                        i.files[0].url
                    );
                }
            }
            for n in &b.notes {
                eprintln!("note: {n}");
            }
        }
        Err(e) => eprintln!("error: {e}"),
    }
    eprintln!("{} requests, {secs} s", f.requests);
    let b = b.unwrap();
    assert!(b.manifest.sources.len() >= 2);
    // And a rerun needs no network.
    let again = build(
        "docs.example.net",
        &t.0.join("site"),
        &t.0.join("state"),
        &mut OsRng,
        &mut NoNetwork,
        &limits,
    )
    .unwrap();
    assert!(again.reused);
}
