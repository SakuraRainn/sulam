//! The library mirror: a node's public site built from free documentation
//! (docs/design/node.md, "Looking like an ordinary website (planned)",
//! "Library mirror").
//!
//! [`build`] picks 2 to 4 sources at random (GNU manuals, Python
//! documentation, PostgreSQL documentation, the FreeBSD Handbook), downloads
//! each copy from the project's own download point, unpacks it unchanged
//! with its license, and writes an index page and one entry page per source.
//! It records the SHA-256 of every file it fetched in a manifest in the state
//! folder. On a rerun it reads the manifest instead of picking again: a copy
//! that is still as installed is left alone, a missing or changed one is
//! fetched again and must match its recorded hash. Nothing is checked against
//! a list kept in Sulam.
//!
//! Not wired into `sulam install` yet; see [`build`] for the call.

pub mod discover;
pub mod net;
pub mod pages;
pub mod rng;
pub mod unpack;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil;
pub use net::{Fetcher, Got, HttpFetcher};
pub use rng::{OsRng, Rng};
use rng::{between, pick, shuffle};
use unpack::{Caps, sha256, tree, unpack};
pub use unpack::{Format, Tree};

/// The manifest, in the state folder.
pub const MANIFEST: &str = "library.json";
/// The folders written by a build that did not finish, so the next fresh
/// build can remove them.
const PARTIAL: &str = "library.partial.json";
const FORMAT: u32 = 1;

/// Listings and license pages are small; this stops a bad answer early.
const LISTING_MAX: u64 = 8 << 20;

const GNU_LIST: &str = "https://www.gnu.org/manual/manual.html";
const OLD_GNU: &str = "https://ftp.gnu.org/old-gnu/Manuals/";
const PY_CURRENT: &str = "https://docs.python.org/3/archives/";
/// The first minor version with HTML zips for every release.
const PY_FIRST_MINOR: u32 = 8;
const PG_SOURCE: &str = "https://ftp.postgresql.org/pub/source/";
/// `postgresql-X.Y-docs.tar.gz` is published from 17.0 on (checked
/// 2026-12-16: none for 10.0 to 16.x).
const PG_FIRST_MAJOR: u32 = 17;
const FREEBSD_TGZ: &str = "https://download.freebsd.org/doc/en/books/handbook/handbook_en.tar.gz";
/// The FreeBSD Documentation License; the tarball only links to it.
const FREEBSD_LICENSE: &str = "https://www.freebsd.org/copyright/freebsd-doc-license/";

/// A source of documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Gnu,
    Python,
    Postgresql,
    Freebsd,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Gnu, Kind::Python, Kind::Postgresql, Kind::Freebsd];

    /// The trademark in this source's name, lower case. The PSF, PostgreSQL
    /// and FreeBSD policies forbid their marks in a domain name, so a site
    /// name holding one does not get that source.
    fn mark(self) -> &'static str {
        match self {
            Kind::Gnu => "gnu",
            Kind::Python => "python",
            Kind::Postgresql => "postgres",
            Kind::Freebsd => "freebsd",
        }
    }

    /// Folder names for the source, one picked per node.
    fn dir_names(self) -> &'static [&'static str] {
        match self {
            Kind::Gnu => &["manuals", "gnu", "gnu-manuals", "texinfo"],
            Kind::Python => &["python", "python-docs", "py"],
            Kind::Postgresql => &["postgresql", "pgsql", "pg-docs"],
            Kind::Freebsd => &["freebsd", "handbook", "freebsd-handbook"],
        }
    }
}

/// What [`build`] may use.
#[derive(Debug, Clone)]
pub struct Limits {
    /// The site's size, all copies unpacked (the design's 200 MB).
    pub max_bytes: u64,
    /// Entries in one archive.
    pub max_files: usize,
    /// The sources that may be picked.
    pub sources: Vec<Kind>,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_bytes: 200_000_000,
            max_files: 50_000,
            sources: Kind::ALL.to_vec(),
        }
    }
}

/// What was built, kept in [`MANIFEST`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub site_name: String,
    /// Seeds the wording and look of the generated pages, so a rerun writes
    /// the same pages.
    pub page_seed: u64,
    /// In the order the index page shows them.
    pub sources: Vec<Source>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub kind: Kind,
    /// Folder under the site root.
    pub dir: String,
    pub items: Vec<Item>,
}

/// One copy: a manual edition or a release's documentation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// `coreutils`, `python`, `postgresql`, `handbook`.
    pub name: String,
    pub title: String,
    /// `9.5`, `3.12.2`, `17.0`, a date for the Handbook; may be empty.
    pub version: String,
    /// An older GNU edition (from `old-gnu/Manuals`).
    pub older: bool,
    /// Folder under the site root.
    pub dir: String,
    /// The page to open first, from the site root.
    pub entry: String,
    /// Where the project publishes it.
    pub original: String,
    pub license: License,
    /// Every file fetched for this copy, archive first.
    pub files: Vec<Fetched>,
    /// The copy as installed.
    pub tree: Tree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct License {
    pub name: String,
    /// The file holding it, from the site root.
    pub path: String,
    pub from: LicenseFrom,
}

/// Where a copy's license text comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LicenseFrom {
    /// A file in the archive.
    Archive,
    /// Fetched from the project's own license URL (in `files`).
    Fetched,
    /// The permission notice printed in the manual's own pages (older GNU
    /// manuals before the GFDL).
    Notice,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fetched {
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub role: Role,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Role {
    /// Unpacked into the copy's folder.
    Archive { format: Format },
    /// Written as `path` in the copy's folder.
    License { path: String },
}

/// The result of [`build`].
#[derive(Debug)]
pub struct Built {
    pub manifest: Manifest,
    /// True if an existing manifest was used (a rerun).
    pub reused: bool,
    /// What was skipped or restored, and why, for the installer's output.
    pub notes: Vec<String>,
}

/// Builds the library site in `out_dir`, or on a rerun brings it back to
/// what the manifest in `state_dir` records.
///
/// `out_dir` belongs to the site: its `index.html` and the source folders
/// are written over. A staging folder is made next to it
/// (`.<name>.staging`), on the same file system, so copies appear whole.
/// `site_name` is shown on the index page (the design's `[node]
/// site_name`, by default the node's domain).
pub fn build(
    site_name: &str,
    out_dir: &Path,
    state_dir: &Path,
    rng: &mut dyn Rng,
    fetcher: &mut dyn Fetcher,
    limits: &Limits,
) -> Result<Built, String> {
    let site_name = site_name.trim();
    if site_name.is_empty() {
        return Err("the site name is empty".into());
    }
    fs::create_dir_all(state_dir).map_err(|e| format!("{}: {e}", state_dir.display()))?;
    fsutil::ensure_dir(out_dir, 0o755).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let staging = staging_dir(out_dir)?;
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let mut ctx = Ctx {
        out: out_dir,
        staging: staging.clone(),
        partial: state_dir.join(PARTIAL),
        rng,
        fetcher,
        left: limits.max_bytes,
        max_files: limits.max_files,
        created: Vec::new(),
        notes: Vec::new(),
        seq: 0,
        licenses: BTreeMap::new(),
    };
    let manifest_path = state_dir.join(MANIFEST);
    let result = if manifest_path.exists() {
        rerun(&mut ctx, &manifest_path, site_name).map(|m| (m, true))
    } else {
        fresh(&mut ctx, site_name, limits).map(|m| (m, false))
    };
    let _ = fs::remove_dir_all(&staging);
    let (manifest, reused) = result?;
    Ok(Built {
        manifest,
        reused,
        notes: ctx.notes,
    })
}

/// The manifest written by an earlier build, if any.
pub fn load(state_dir: &Path) -> Result<Option<Manifest>, String> {
    let path = state_dir.join(MANIFEST);
    match fs::read(&path) {
        Ok(b) => {
            let m: Manifest =
                serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", path.display()))?;
            if m.format != FORMAT {
                return Err(format!("{}: unknown format {}", path.display(), m.format));
            }
            Ok(Some(m))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn save(path: &Path, m: &Manifest) -> Result<(), String> {
    let mut json = serde_json::to_vec_pretty(m).map_err(|e| e.to_string())?;
    json.push(b'\n');
    fsutil::write_atomic(path, &json, 0o600).map_err(|e| format!("{}: {e}", path.display()))
}

fn staging_dir(out_dir: &Path) -> Result<PathBuf, String> {
    let name = out_dir
        .file_name()
        .ok_or_else(|| format!("{} has no folder name", out_dir.display()))?;
    let parent = out_dir
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", out_dir.display()))?;
    Ok(parent.join(format!(".{}.staging", name.to_string_lossy())))
}

struct Ctx<'a> {
    out: &'a Path,
    staging: PathBuf,
    partial: PathBuf,
    rng: &'a mut dyn Rng,
    fetcher: &'a mut dyn Fetcher,
    /// Bytes still allowed under the size cap.
    left: u64,
    max_files: usize,
    /// Copy folders written by this fresh build (from the site root).
    created: Vec<String>,
    notes: Vec<String>,
    seq: usize,
    /// License files already fetched in this build (one GFDL text serves
    /// many manuals), so each URL is asked once.
    licenses: BTreeMap<String, Vec<u8>>,
}

impl Ctx<'_> {
    fn note(&mut self, s: String) {
        self.notes.push(s);
    }

    fn get_text(&mut self, url: &str) -> Result<String, String> {
        match self.fetcher.get(url, LISTING_MAX)? {
            Got::Body(b) => Ok(String::from_utf8_lossy(&b).into_owned()),
            Got::NotFound => Err(format!("{url}: not found")),
        }
    }

    fn stage(&mut self) -> PathBuf {
        self.seq += 1;
        self.staging.join(self.seq.to_string())
    }

    /// Moves a finished copy into the site.
    fn place(&mut self, stage: &Path, dir: &str) -> Result<(), String> {
        let target = self.out.join(dir);
        if let Some(parent) = Path::new(dir).parent() {
            for (i, _) in parent.components().enumerate() {
                let p: PathBuf = parent.components().take(i + 1).collect();
                let at = self.out.join(p);
                if !at.is_dir() {
                    fsutil::ensure_dir(&at, 0o755).map_err(|e| format!("{}: {e}", at.display()))?;
                }
            }
        }
        if fs::symlink_metadata(&target).is_ok() {
            fs::remove_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        }
        fs::rename(stage, &target).map_err(|e| format!("{}: {e}", target.display()))
    }

    /// Removes a copy written by this build.
    fn remove(&mut self, dir: &str) {
        let target = self.out.join(dir);
        let _ = fs::remove_dir_all(&target);
        if let Some(parent) = target.parent()
            && parent != self.out
        {
            let _ = fs::remove_dir(parent);
        }
        self.created.retain(|d| d != dir);
        let _ = self.save_partial();
    }

    fn save_partial(&self) -> Result<(), String> {
        let json = serde_json::to_vec(&self.created).map_err(|e| e.to_string())?;
        fsutil::write_atomic(&self.partial, &json, 0o600)
            .map_err(|e| format!("{}: {e}", self.partial.display()))
    }

    /// Removes what an earlier fresh build left half done.
    fn clean_partial(&mut self) {
        let Ok(b) = fs::read(&self.partial) else {
            return;
        };
        let dirs: Vec<String> = serde_json::from_slice(&b).unwrap_or_default();
        for d in dirs {
            if safe_rel(&d) {
                self.remove(&d);
            }
        }
        let _ = fs::remove_file(&self.partial);
    }
}

/// A relative path of safe names.
fn safe_rel(p: &str) -> bool {
    !p.is_empty() && p.split('/').all(discover::safe_name)
}

fn fresh(ctx: &mut Ctx, site_name: &str, limits: &Limits) -> Result<Manifest, String> {
    ctx.clean_partial();
    let lower = site_name.to_ascii_lowercase();
    let mut kinds: Vec<Kind> = Vec::new();
    for k in &limits.sources {
        if kinds.contains(k) {
            continue;
        }
        if lower.contains(k.mark()) {
            ctx.note(format!(
                "{:?} is left out: the site name holds its trademark",
                k
            ));
            continue;
        }
        kinds.push(*k);
    }
    if kinds.len() < 2 {
        return Err("fewer than 2 sources may be used".into());
    }
    let target = between(ctx.rng, 2, kinds.len().min(4));
    shuffle(ctx.rng, &mut kinds);
    let mut sources = Vec::new();
    for kind in kinds {
        if sources.len() == target {
            break;
        }
        let dir = pick(ctx.rng, kind.dir_names())
            .copied()
            .unwrap_or("docs")
            .to_string();
        let built = match kind {
            Kind::Gnu => gnu(ctx, &dir),
            Kind::Python => python(ctx, &dir),
            Kind::Postgresql => postgresql(ctx, &dir),
            Kind::Freebsd => freebsd(ctx, &dir),
        };
        match built {
            Ok(items) => sources.push(Source { kind, dir, items }),
            Err(e) => ctx.note(format!("{kind:?} skipped: {e}")),
        }
    }
    if sources.len() < 2 {
        for d in ctx.created.clone() {
            ctx.remove(&d);
        }
        let _ = fs::remove_file(&ctx.partial);
        return Err(format!(
            "only {} source(s) could be built, 2 are needed: {}",
            sources.len(),
            ctx.notes.join("; ")
        ));
    }
    shuffle(ctx.rng, &mut sources);
    let manifest = Manifest {
        format: FORMAT,
        site_name: site_name.to_string(),
        page_seed: ctx.rng.next_u64(),
        sources,
    };
    write_pages(ctx.out, &manifest)?;
    let state = ctx.partial.parent().unwrap_or(Path::new("."));
    save(&state.join(MANIFEST), &manifest)?;
    let _ = fs::remove_file(&ctx.partial);
    Ok(manifest)
}

fn rerun(ctx: &mut Ctx, path: &Path, site_name: &str) -> Result<Manifest, String> {
    let mut m = load(path.parent().unwrap_or(Path::new(".")))?
        .ok_or_else(|| format!("{}: missing", path.display()))?;
    for src in &m.sources {
        for item in &src.items {
            if !safe_rel(&item.dir) {
                return Err(format!("{}: bad folder {:?}", path.display(), item.dir));
            }
            let dir = ctx.out.join(&item.dir);
            if tree(&dir).ok().as_ref() == Some(&item.tree) {
                continue;
            }
            restore(ctx, item)?;
            ctx.note(format!("{}: restored as first installed", item.dir));
        }
    }
    let renamed = m.site_name != site_name;
    if renamed {
        m.site_name = site_name.to_string();
    }
    write_pages(ctx.out, &m)?;
    if renamed {
        save(path, &m)?;
    }
    Ok(m)
}

/// Fetches a copy again and checks it is the one first installed.
fn restore(ctx: &mut Ctx, item: &Item) -> Result<(), String> {
    let stage = ctx.stage();
    let result = (|| {
        for f in &item.files {
            let data = match ctx.fetcher.get(&f.url, f.size)? {
                Got::Body(b) => b,
                Got::NotFound => {
                    return Err(format!(
                        "{}: no longer published, so {} cannot be restored as first installed",
                        f.url, item.dir
                    ));
                }
            };
            let got = sha256(&data);
            if got != f.sha256 || data.len() as u64 != f.size {
                return Err(format!(
                    "{}: SHA-256 is now {got}, but {} was installed from {}; refusing it",
                    f.url, item.dir, f.sha256
                ));
            }
            match &f.role {
                Role::Archive { format } => {
                    let caps = Caps {
                        max_files: ctx.max_files,
                        max_bytes: item.tree.bytes,
                    };
                    unpack(&data, *format, &stage, caps)?;
                }
                Role::License { path } => {
                    if !safe_rel(path) {
                        return Err(format!("bad license path {path:?}"));
                    }
                    write_new(&stage.join(path), &data)?;
                }
            }
        }
        let t = tree(&stage)?;
        if t != item.tree {
            return Err(format!(
                "{}: the files fetched again do not unpack to the copy first installed",
                item.dir
            ));
        }
        ctx.place(&stage, &item.dir)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

fn write_new(path: &Path, data: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(path)
        .map_err(err)?;
    f.set_permissions(fs::Permissions::from_mode(0o644))
        .map_err(err)?;
    f.write_all(data).map_err(err)
}

fn write_pages(out: &Path, m: &Manifest) -> Result<(), String> {
    for (rel, html) in pages::render(m) {
        let path = out.join(&rel);
        if fs::read(&path).ok().as_deref() == Some(html.as_bytes()) {
            continue;
        }
        fsutil::write_atomic(&path, html.as_bytes(), 0o644)
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

/// What to fetch for one copy.
struct Spec {
    kind: Kind,
    name: String,
    title: String,
    version: String,
    older: bool,
    dir: String,
    url: String,
    format: Format,
    original: String,
}

/// Fetches, unpacks and checks one copy, and moves it into the site.
fn add_item(ctx: &mut Ctx, spec: Spec) -> Result<Item, String> {
    if ctx.left == 0 {
        return Err("no room left under the size cap".into());
    }
    let data = match ctx.fetcher.get(&spec.url, ctx.left)? {
        Got::Body(b) => b,
        Got::NotFound => return Err(format!("{}: not published", spec.url)),
    };
    let stage = ctx.stage();
    let result = (|| {
        let caps = Caps {
            max_files: ctx.max_files,
            max_bytes: ctx.left,
        };
        let files = unpack(&data, spec.format, &stage, caps)?;
        let mut fetched = vec![Fetched {
            url: spec.url.clone(),
            sha256: sha256(&data),
            size: data.len() as u64,
            role: Role::Archive {
                format: spec.format,
            },
        }];
        let (license, extra) = license_for(ctx, spec.kind, &stage, &files)?;
        fetched.extend(extra);
        let entry = entry_page(&files).ok_or("the copy has no HTML page")?;
        let mut version = spec.version.clone();
        if version.is_empty() {
            let html = fs::read(stage.join(&entry)).unwrap_or_default();
            let text = discover::text(&String::from_utf8_lossy(&html));
            version = match spec.kind {
                Kind::Freebsd => last_modified(&text),
                _ => discover::version_in(&text),
            }
            .unwrap_or_default();
        }
        let t = tree(&stage)?;
        if t.bytes > ctx.left {
            return Err(format!(
                "{} would go over the size cap ({} bytes, {} left)",
                spec.dir, t.bytes, ctx.left
            ));
        }
        ctx.created.push(spec.dir.clone());
        ctx.save_partial()?;
        ctx.place(&stage, &spec.dir)?;
        ctx.left -= t.bytes;
        Ok(Item {
            name: spec.name.clone(),
            title: spec.title.clone(),
            version,
            older: spec.older,
            dir: spec.dir.clone(),
            entry: format!("{}/{entry}", spec.dir),
            original: spec.original.clone(),
            license: License {
                path: format!("{}/{}", spec.dir, license.path),
                ..license
            },
            files: fetched,
            tree: t,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

/// "Last modified on : June 17, 2026 by ..." → "June 17, 2026".
fn last_modified(text: &str) -> Option<String> {
    let i = text.find("Last modified on")?;
    let rest = text[i + 16..].trim_start_matches([' ', ':']);
    let end = rest.find(" by ").unwrap_or(rest.len().min(30));
    let d = rest[..end].trim();
    (!d.is_empty() && d.len() <= 30).then(|| d.to_string())
}

/// The page to open first: the shallowest `index.html`, else a texi2html
/// table of contents, else `Top.html`, else the shallowest HTML page.
fn entry_page(files: &[String]) -> Option<String> {
    let rank = |p: &str| {
        let name = p.rsplit('/').next().unwrap_or(p);
        if name == "index.html" {
            0
        } else if name.ends_with("_toc.html") {
            1
        } else if name == "Top.html" {
            2
        } else {
            3
        }
    };
    let depth = |p: &str| p.matches('/').count();
    files
        .iter()
        .filter(|p| p.ends_with(".html") || p.ends_with(".htm"))
        .min_by_key(|p| {
            (
                rank(p).min(3) == 3,
                rank(p),
                depth(p),
                p.len(),
                (*p).clone(),
            )
        })
        .cloned()
}

/// Finds or fetches a copy's license. The returned path is relative to the
/// copy's folder.
fn license_for(
    ctx: &mut Ctx,
    kind: Kind,
    stage: &Path,
    files: &[String],
) -> Result<(License, Vec<Fetched>), String> {
    let in_archive = |name: &str, path: &str| License {
        name: name.to_string(),
        path: path.to_string(),
        from: LicenseFrom::Archive,
    };
    match kind {
        Kind::Python => files
            .iter()
            .find(|p| *p == "license.html")
            .map(|p| (in_archive("PSF License", p), vec![]))
            .ok_or_else(|| "no license.html in the Python documentation".into()),
        Kind::Postgresql => files
            .iter()
            .filter(|p| p.ends_with("/legalnotice.html") || *p == "legalnotice.html")
            .min_by_key(|p| p.len())
            .map(|p| (in_archive("PostgreSQL License", p), vec![]))
            .ok_or_else(|| "no legalnotice.html in the PostgreSQL documentation".into()),
        Kind::Freebsd => {
            let path = "LICENSE.html";
            fetch_license(
                ctx,
                stage,
                FREEBSD_LICENSE,
                path,
                "FreeBSD Documentation License",
                |t| t.contains("Redistribution and use"),
            )
        }
        Kind::Gnu => gnu_license(ctx, stage, files),
    }
}

/// Fetches a license from the project's URL into the copy.
fn fetch_license(
    ctx: &mut Ctx,
    stage: &Path,
    url: &str,
    path: &str,
    name: &str,
    looks_right: impl Fn(&str) -> bool,
) -> Result<(License, Vec<Fetched>), String> {
    let data = match ctx.licenses.get(url) {
        Some(b) => b.clone(),
        None => match ctx.fetcher.get(url, LISTING_MAX)? {
            Got::Body(b) => {
                ctx.licenses.insert(url.to_string(), b.clone());
                b
            }
            Got::NotFound => return Err(format!("{url}: not found")),
        },
    };
    if !looks_right(&discover::text(&String::from_utf8_lossy(&data))) {
        return Err(format!("{url} does not look like the {name}"));
    }
    if stage.join(path).exists() {
        return Err(format!("the archive already has a {path}"));
    }
    write_new(&stage.join(path), &data)?;
    Ok((
        License {
            name: name.to_string(),
            path: path.to_string(),
            from: LicenseFrom::Fetched,
        },
        vec![Fetched {
            url: url.to_string(),
            sha256: sha256(&data),
            size: data.len() as u64,
            role: Role::License {
                path: path.to_string(),
            },
        }],
    ))
}

/// A GNU manual's license: the GFDL text if the manual holds it; else the
/// GFDL version it names, fetched from www.gnu.org; else the older GNU
/// permission notice printed in the manual itself. None of these: skipped.
fn gnu_license(
    ctx: &mut Ctx,
    stage: &Path,
    files: &[String],
) -> Result<(License, Vec<Fetched>), String> {
    const FDL: &str = "GNU Free Documentation License";
    let mut version: Option<&'static str> = None;
    let mut notice: Option<String> = None;
    for p in files {
        if !(p.ends_with(".html") || p.ends_with(".htm") || p.ends_with(".txt")) {
            continue;
        }
        let Ok(b) = fs::read(stage.join(p)) else {
            continue;
        };
        if b.len() > 4 << 20 {
            continue;
        }
        let t = discover::text(&String::from_utf8_lossy(&b));
        if let Some(i) = t.find(FDL) {
            let near = &t[i..t.len().min(i + FDL.len() + 40)];
            let v = ["1.3", "1.2", "1.1"].into_iter().find(|v| near.contains(v));
            if t.contains("PREAMBLE") && t.contains("APPLICABILITY AND DEFINITIONS") {
                let name = match v {
                    Some(v) => format!("{FDL} {v}"),
                    None => FDL.to_string(),
                };
                return Ok((
                    License {
                        name,
                        path: p.clone(),
                        from: LicenseFrom::Archive,
                    },
                    vec![],
                ));
            }
            version = version.or(v);
        }
        if notice.is_none()
            && t.contains("Permission is granted to make and distribute verbatim copies")
        {
            notice = Some(p.clone());
        }
    }
    if let Some(v) = version {
        let url = if v == "1.3" {
            "https://www.gnu.org/licenses/fdl-1.3.txt".to_string()
        } else {
            format!("https://www.gnu.org/licenses/old-licenses/fdl-{v}.txt")
        };
        let path = format!("fdl-{v}.txt");
        return fetch_license(ctx, stage, &url, &path, &format!("{FDL} {v}"), |t| {
            t.contains(FDL) && t.contains("PREAMBLE")
        });
    }
    if let Some(p) = notice {
        return Ok((
            License {
                name: "the permission notice in the manual".into(),
                path: p,
                from: LicenseFrom::Notice,
            },
            vec![],
        ));
    }
    Err("no license found in the manual".into())
}

/// One edition of a GNU manual.
#[derive(Debug, Clone)]
enum Edition {
    Current,
    Older(discover::OldGnu),
}

fn gnu(ctx: &mut Ctx, src: &str) -> Result<Vec<Item>, String> {
    let want = between(ctx.rng, 3, 8);
    let mut packages: BTreeMap<String, (String, Vec<Edition>)> = BTreeMap::new();
    match ctx.get_text(GNU_LIST) {
        Ok(html) => {
            for g in discover::gnu_manual_list(&html) {
                packages.insert(g.pkg, (g.title, vec![Edition::Current]));
            }
        }
        Err(e) => ctx.note(format!("GNU manual list: {e}")),
    }
    match ctx.get_text(OLD_GNU) {
        Ok(html) => {
            for o in discover::old_gnu_index(&html) {
                let title = capitalized(&o.pkg);
                packages
                    .entry(o.pkg.clone())
                    .or_insert((title, vec![]))
                    .1
                    .push(Edition::Older(o));
            }
        }
        Err(e) => ctx.note(format!("old GNU manuals: {e}")),
    }
    if packages.is_empty() {
        return Err("no GNU manual list could be read".into());
    }
    let mut names: Vec<String> = packages.keys().cloned().collect();
    shuffle(ctx.rng, &mut names);
    let mut items = Vec::new();
    // A few spare tries for manuals without a tarball, without walking the
    // whole list.
    for pkg in names.iter().take(want + 8) {
        if items.len() == want {
            break;
        }
        let (title, editions) = &packages[pkg];
        let mut editions = editions.clone();
        shuffle(ctx.rng, &mut editions);
        for ed in editions.iter().take(2) {
            match gnu_edition(ctx, src, pkg, title, ed) {
                Ok(item) => {
                    items.push(item);
                    break;
                }
                Err(e) => ctx.note(format!("GNU {pkg}: {e}")),
            }
        }
    }
    if items.len() < 3 {
        for i in &items {
            ctx.remove(&i.dir);
        }
        return Err(format!(
            "only {} GNU manual(s) could be fetched, 3 are needed",
            items.len()
        ));
    }
    Ok(items)
}

fn gnu_edition(
    ctx: &mut Ctx,
    src: &str,
    pkg: &str,
    title: &str,
    ed: &Edition,
) -> Result<Item, String> {
    let (page, dir, version, older) = match ed {
        Edition::Current => (
            format!("https://www.gnu.org/software/{pkg}/manual/"),
            format!("{src}/{pkg}"),
            String::new(),
            false,
        ),
        Edition::Older(o) => (
            format!("{OLD_GNU}{}/{}", o.dir, o.page),
            format!("{src}/{}", o.dir),
            o.version.clone(),
            true,
        ),
    };
    let html = ctx.get_text(&page)?;
    let tarballs = discover::gnu_tarballs(&page, &html);
    let url = pick(ctx.rng, &tarballs)
        .cloned()
        .ok_or_else(|| format!("{page} links no html_node tarball"))?;
    let original = match ed {
        Edition::Current => page.clone(),
        Edition::Older(o) => format!("{OLD_GNU}{}/", o.dir),
    };
    add_item(
        ctx,
        Spec {
            kind: Kind::Gnu,
            name: pkg.to_string(),
            title: title.to_string(),
            version,
            older,
            dir,
            url,
            format: Format::TarGz,
            original,
        },
    )
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn python(ctx: &mut Ctx, src: &str) -> Result<Vec<Item>, String> {
    let want = between(ctx.rng, 1, 2);
    let html = ctx.get_text(PY_CURRENT)?;
    let newest = *discover::python_minors(&html)
        .iter()
        .max()
        .ok_or("no Python version named on the archives page")?;
    let mut minors: Vec<u32> = (PY_FIRST_MINOR..=newest).collect();
    shuffle(ctx.rng, &mut minors);
    let mut items = Vec::new();
    for minor in minors.into_iter().take(want + 4) {
        if items.len() == want {
            break;
        }
        let page = format!("https://docs.python.org/3.{minor}/archives/");
        let releases = match ctx.get_text(&page) {
            Ok(html) => discover::python_releases(&html, minor),
            Err(e) => {
                ctx.note(format!("Python 3.{minor}: {e}"));
                continue;
            }
        };
        let Some(v) = pick(ctx.rng, &releases).cloned() else {
            ctx.note(format!("Python 3.{minor}: no release HTML zip listed"));
            continue;
        };
        let spec = Spec {
            kind: Kind::Python,
            name: "python".into(),
            title: "Python documentation".into(),
            version: v.clone(),
            older: false,
            dir: format!("{src}/{v}"),
            url: format!("{page}python-{v}-docs-html.zip"),
            format: Format::Zip,
            original: format!("https://docs.python.org/3.{minor}/"),
        };
        match add_item(ctx, spec) {
            Ok(i) => items.push(i),
            Err(e) => ctx.note(format!("Python {v}: {e}")),
        }
    }
    if items.is_empty() {
        return Err("no Python release could be fetched".into());
    }
    Ok(items)
}

fn postgresql(ctx: &mut Ctx, src: &str) -> Result<Vec<Item>, String> {
    let want = between(ctx.rng, 1, 2);
    let html = ctx.get_text(PG_SOURCE)?;
    let mut majors: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (a, b) in discover::pg_versions(&html) {
        if a >= PG_FIRST_MAJOR {
            majors.entry(a).or_default().push(b);
        }
    }
    let mut order: Vec<u32> = majors.keys().copied().collect();
    if order.is_empty() {
        return Err(format!("no release from {PG_FIRST_MAJOR}.0 on is listed"));
    }
    shuffle(ctx.rng, &mut order);
    let mut items = Vec::new();
    for major in order.into_iter().take(want + 3) {
        if items.len() == want {
            break;
        }
        let Some(minor) = pick(ctx.rng, &majors[&major]).copied() else {
            continue;
        };
        let v = format!("{major}.{minor}");
        let spec = Spec {
            kind: Kind::Postgresql,
            name: "postgresql".into(),
            title: "PostgreSQL documentation".into(),
            version: v.clone(),
            older: false,
            dir: format!("{src}/{v}"),
            url: format!("{PG_SOURCE}v{v}/postgresql-{v}-docs.tar.gz"),
            format: Format::TarGz,
            original: format!("https://www.postgresql.org/docs/{major}/"),
        };
        match add_item(ctx, spec) {
            Ok(i) => items.push(i),
            Err(e) => ctx.note(format!("PostgreSQL {v}: {e}")),
        }
    }
    if items.is_empty() {
        return Err("no PostgreSQL release could be fetched".into());
    }
    Ok(items)
}

fn freebsd(ctx: &mut Ctx, src: &str) -> Result<Vec<Item>, String> {
    let sub = pick(ctx.rng, &["current", "en", "latest", "book"])
        .copied()
        .unwrap_or("en");
    let spec = Spec {
        kind: Kind::Freebsd,
        name: "handbook".into(),
        title: "FreeBSD Handbook".into(),
        version: String::new(),
        older: false,
        dir: format!("{src}/{sub}"),
        url: FREEBSD_TGZ.into(),
        format: Format::TarGz,
        original: "https://docs.freebsd.org/en/books/handbook/".into(),
    };
    Ok(vec![add_item(ctx, spec)?])
}

#[cfg(test)]
mod tests;
