//! Unpacks a downloaded archive into a new folder, safely: the whole
//! archive is checked before anything is written. Refused: absolute paths,
//! `..`, links, devices and other special files, more than the allowed
//! number of files or bytes. Files are written 0644 and folders 0755, with
//! the archive's modification times, in the archive's order.
//!
//! Also [`tree`]: a digest of a folder's files, so a rerun can tell whether
//! the served copy is still the one first installed.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Cursor, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::download::tar;

/// The archive formats the projects publish.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    TarGz,
    Zip,
}

/// Caps for one archive.
#[derive(Debug, Clone, Copy)]
pub struct Caps {
    pub max_files: usize,
    pub max_bytes: u64,
}

/// One checked member.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Member {
    path: String,
    dir: bool,
    size: u64,
    mtime: u64,
}

/// Unpacks `data` into `dest`, which must not exist yet. A single folder
/// holding everything (`python-3.12.2-docs-html/`) is left out, so its
/// contents land in `dest`. Returns the files written (paths relative to
/// `dest`, sorted).
pub fn unpack(data: &[u8], format: Format, dest: &Path, caps: Caps) -> Result<Vec<String>, String> {
    let members = match format {
        Format::TarGz => list_tar(data, caps)?,
        Format::Zip => list_zip(data, caps)?,
    };
    let strip = common_top(&members);
    let rel = |m: &Member| -> Option<String> {
        let p = match &strip {
            Some(top) => m.path.strip_prefix(top.as_str())?.trim_start_matches('/'),
            None => m.path.as_str(),
        };
        (!p.is_empty()).then(|| p.to_string())
    };
    let mut wanted: Vec<(String, &Member)> = Vec::new();
    for m in &members {
        if let Some(p) = rel(m) {
            wanted.push((p, m));
        }
    }
    if !wanted.iter().any(|(_, m)| !m.dir) {
        return Err("the archive holds no files".into());
    }

    fs::create_dir(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    set_mode(dest, 0o755)?;
    let mut written = Vec::new();
    let mut total = 0u64;
    let mut write_one = |path: &str, data: &mut dyn Read, size: u64, mtime: u64| {
        let target = dest.join(path);
        if let Some(parent) = Path::new(path).parent() {
            make_dirs(dest, parent)?;
        }
        let err = |e: io::Error| format!("{path}: {e}");
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&target)
            .map_err(err)?;
        f.set_permissions(Permissions::from_mode(0o644))
            .map_err(err)?;
        let n = io::copy(&mut data.take(size + 1), &mut f).map_err(err)?;
        if n != size {
            return Err(format!(
                "{path}: the archive says {size} bytes but holds {n}"
            ));
        }
        total += n;
        if total > caps.max_bytes {
            return Err(too_big(caps.max_bytes));
        }
        f.flush().map_err(err)?;
        if mtime > 0 {
            let _ = f.set_modified(UNIX_EPOCH + Duration::from_secs(mtime));
        }
        written.push(path.to_string());
        Ok(())
    };
    let result = match format {
        Format::TarGz => {
            let mut i = 0;
            tar::each(GzDecoder::new(data), |e, r| {
                let m = &members[i];
                i += 1;
                debug_assert_eq!(normalize(&e.name), m.path);
                let Some(p) = rel(m) else { return Ok(()) };
                if m.dir {
                    make_dirs(dest, Path::new(&p))
                } else {
                    write_one(&p, r, m.size, m.mtime)
                }
            })
        }
        Format::Zip => (|| {
            let mut zip =
                zip::ZipArchive::new(Cursor::new(data)).map_err(|e| format!("zip: {e}"))?;
            for (i, m) in members.iter().enumerate() {
                let Some(p) = rel(m) else { continue };
                if m.dir {
                    make_dirs(dest, Path::new(&p))?;
                    continue;
                }
                let mut f = zip.by_index(i).map_err(|e| format!("zip: {e}"))?;
                write_one(&p, &mut f, m.size, m.mtime)?;
            }
            Ok(())
        })(),
    };
    if let Err(e) = result {
        let _ = fs::remove_dir_all(dest);
        return Err(e);
    }
    written.sort();
    Ok(written)
}

fn too_big(max: u64) -> String {
    format!("the archive unpacks to more than {max} bytes")
}

/// Checks every tar entry; nothing is written.
fn list_tar(data: &[u8], caps: Caps) -> Result<Vec<Member>, String> {
    let mut out = Vec::new();
    let mut total = 0u64;
    tar::each(GzDecoder::new(data), |e, _| {
        let path = checked_path(&e.name)?;
        let dir = match e.kind {
            b'0' | 0 | b'7' => false,
            b'5' => true,
            b'1' => return Err(format!("{path}: hard links are refused")),
            b'2' => return Err(format!("{path}: symbolic links are refused")),
            k => return Err(format!("{path}: entry type {:?} is refused", k as char)),
        };
        total = total.saturating_add(e.size);
        check_caps(out.len() + 1, total, caps)?;
        out.push(Member {
            path,
            dir,
            size: e.size,
            mtime: e.mtime,
        });
        Ok(())
    })?;
    Ok(out)
}

/// Checks every zip entry; nothing is written.
fn list_zip(data: &[u8], caps: Caps) -> Result<Vec<Member>, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| format!("zip: {e}"))?;
    let mut out = Vec::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let f = zip.by_index_raw(i).map_err(|e| format!("zip: {e}"))?;
        let name = f.name().map_err(|e| format!("zip: {e}"))?.into_owned();
        let path = checked_path(&name)?;
        if f.encrypted() {
            return Err(format!("{path}: encrypted entries are refused"));
        }
        let dir = f.is_dir();
        if let Some(mode) = f.unix_mode() {
            let kind = mode & 0o170_000;
            let ok = kind == 0 || (kind == 0o100_000 && !dir) || (kind == 0o040_000 && dir);
            if !ok {
                return Err(format!("{path}: links and special files are refused"));
            }
        }
        total = total.saturating_add(f.size());
        check_caps(out.len() + 1, total, caps)?;
        let mtime = f.last_modified().map_or(0, |t| {
            civil_to_unix(
                i64::from(t.year()),
                u32::from(t.month()),
                u32::from(t.day()),
            ) + i64::from(t.hour()) * 3600
                + i64::from(t.minute()) * 60
                + i64::from(t.second())
        });
        out.push(Member {
            path,
            dir,
            size: f.size(),
            mtime: u64::try_from(mtime).unwrap_or(0),
        });
    }
    Ok(out)
}

fn check_caps(files: usize, bytes: u64, caps: Caps) -> Result<(), String> {
    if files > caps.max_files {
        return Err(format!(
            "the archive has more than {} entries",
            caps.max_files
        ));
    }
    if bytes > caps.max_bytes {
        return Err(too_big(caps.max_bytes));
    }
    Ok(())
}

/// `./a/b/` → `a/b`. Refuses absolute paths, `..`, empty names, back
/// slashes, control characters and over-long paths.
fn checked_path(name: &str) -> Result<String, String> {
    let shown = name.escape_debug().to_string();
    if name.starts_with('/') {
        return Err(format!("{shown}: absolute paths are refused"));
    }
    if name.len() > 1024 || name.chars().any(|c| c.is_control() || c == '\\') {
        return Err(format!("{shown}: this file name is refused"));
    }
    let p = normalize(name);
    let mut parts = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => return Err(format!("{shown}: paths with .. are refused")),
            c => parts.push(c),
        }
    }
    if parts.is_empty() {
        return Ok(String::new());
    }
    Ok(parts.join("/"))
}

fn normalize(name: &str) -> String {
    let mut p = name;
    while let Some(r) = p.strip_prefix("./") {
        p = r;
    }
    p.trim_end_matches('/').to_string()
}

/// The one top folder every member is in, if there is one and it is a
/// folder (not a lone file).
fn common_top(members: &[Member]) -> Option<String> {
    let mut top: Option<&str> = None;
    let mut nested = false;
    for m in members.iter().filter(|m| !m.path.is_empty()) {
        let (first, rest) = match m.path.split_once('/') {
            Some((f, r)) => (f, Some(r)),
            None => (m.path.as_str(), None),
        };
        if rest.is_none() && !m.dir {
            return None;
        }
        nested |= rest.is_some();
        match top {
            None => top = Some(first),
            Some(t) if t == first => {}
            Some(_) => return None,
        }
    }
    top.filter(|_| nested).map(str::to_string)
}

/// Creates `rel` (and its parents) under `root`, each 0755.
fn make_dirs(root: &Path, rel: &Path) -> Result<(), String> {
    let mut at = root.to_path_buf();
    for c in rel.components() {
        at.push(c);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.is_dir() => continue,
            Ok(_) => return Err(format!("{}: a file is in the way", rel.display())),
            Err(_) => {
                fs::create_dir(&at).map_err(|e| format!("{}: {e}", at.display()))?;
                set_mode(&at, 0o755)?;
            }
        }
    }
    Ok(())
}

fn set_mode(p: &Path, mode: u32) -> Result<(), String> {
    fs::set_permissions(p, Permissions::from_mode(mode))
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// Days from 1970-01-01 to a date, in seconds (Howard Hinnant's
/// days_from_civil).
fn civil_to_unix(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468) * 86_400
}

/// A digest of the regular files under a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tree {
    pub files: u64,
    pub bytes: u64,
    /// SHA-256 over `path NUL sha256 NUL size LF` for each file, sorted by
    /// path.
    pub sha256: String,
}

/// The [`Tree`] of `dir`. A link or special file in it is an error.
pub fn tree(dir: &Path) -> Result<Tree, String> {
    let mut files = Vec::new();
    walk(dir, "", &mut files)?;
    files.sort();
    let mut h = Sha256::new();
    let mut bytes = 0u64;
    for (rel, sha, size) in &files {
        h.update(format!("{rel}\0{sha}\0{size}\n").as_bytes());
        bytes += size;
    }
    Ok(Tree {
        files: files.len() as u64,
        bytes,
        sha256: hex(&h.finalize()),
    })
}

fn walk(dir: &Path, rel: &str, out: &mut Vec<(String, String, u64)>) -> Result<(), String> {
    let err = |e: io::Error| format!("{}: {e}", dir.display());
    for entry in fs::read_dir(dir).map_err(err)? {
        let entry = entry.map_err(err)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let r = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        let t = entry.file_type().map_err(err)?;
        if t.is_dir() {
            walk(&path, &r, out)?;
        } else if t.is_file() {
            let (sha, size) = hash_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            out.push((r, sha, size));
        } else {
            return Err(format!("{}: not a regular file", path.display()));
        }
    }
    Ok(())
}

fn hash_file(path: &Path) -> io::Result<(String, u64)> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        h.update(&buf[..n]);
    }
    Ok((hex(&h.finalize()), size))
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The SHA-256 of `data`, in lower-case hex.
pub fn sha256(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// A file's modification time in seconds since 1970.
#[cfg(test)]
fn mtime_of(p: &Path) -> u64 {
    fs::metadata(p)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[cfg(test)]
pub mod fixture {
    use std::io::Write;

    pub use crate::download::tar::fixture::{gz, tar_entry};

    /// A gzip tar of `entries` (name, type flag, data).
    pub fn tgz(entries: &[(&str, u8, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, kind, data) in entries {
            tar_entry(&mut out, name, *kind, data);
        }
        out.extend_from_slice(&[0u8; 1024]);
        gz(&out)
    }

    /// A zip of `files` (name, data); names ending in `/` are folders.
    pub fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        use zip::write::{SimpleFileOptions, ZipWriter};
        let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in files {
            if let Some(d) = name.strip_suffix('/') {
                w.add_directory(d, opts).unwrap();
            } else {
                w.start_file(*name, opts).unwrap();
                w.write_all(data).unwrap();
            }
        }
        w.finish().unwrap().into_inner()
    }

    /// A zip with one symbolic link.
    pub fn zip_with_symlink() -> Vec<u8> {
        use zip::write::{SimpleFileOptions, ZipWriter};
        let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default();
        w.start_file("docs/index.html", opts).unwrap();
        w.write_all(b"<p>x</p>").unwrap();
        w.add_symlink("docs/passwd", "/etc/passwd", opts).unwrap();
        w.finish().unwrap().into_inner()
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::*;
    use super::*;
    use crate::fsutil::{TestDir, mode_of};

    const CAPS: Caps = Caps {
        max_files: 100,
        max_bytes: 1 << 20,
    };

    #[test]
    fn tar_unpacks_with_the_top_folder_left_out() {
        let t = TestDir::new("unpack-tar");
        let data = tgz(&[
            ("pg-17.0/", b'5', b""),
            ("pg-17.0/doc/html/", b'5', b""),
            ("pg-17.0/doc/html/index.html", b'0', b"<p>pg</p>"),
            ("./pg-17.0/doc/html/legalnotice.html", b'0', b"license"),
        ]);
        let dest = t.0.join("out");
        let files = unpack(&data, Format::TarGz, &dest, CAPS).unwrap();
        assert_eq!(files, ["doc/html/index.html", "doc/html/legalnotice.html"]);
        assert_eq!(
            fs::read(dest.join("doc/html/index.html")).unwrap(),
            b"<p>pg</p>"
        );
        assert_eq!(mode_of(&dest).unwrap(), 0o755);
        assert_eq!(mode_of(&dest.join("doc/html")).unwrap(), 0o755);
        assert_eq!(mode_of(&dest.join("doc/html/index.html")).unwrap(), 0o644);
    }

    #[test]
    fn several_top_entries_are_kept_as_they_are() {
        let t = TestDir::new("unpack-flat");
        let data = tgz(&[("index.html", b'0', b"a"), ("sub/page.html", b'0', b"b")]);
        let dest = t.0.join("out");
        let files = unpack(&data, Format::TarGz, &dest, CAPS).unwrap();
        assert_eq!(files, ["index.html", "sub/page.html"]);
    }

    #[test]
    fn zip_unpacks_and_keeps_times() {
        let t = TestDir::new("unpack-zip");
        let data = zip(&[
            ("python-3.12.2-docs-html/", b""),
            ("python-3.12.2-docs-html/index.html", b"<p>py</p>"),
            ("python-3.12.2-docs-html/license.html", b"PSF"),
            ("python-3.12.2-docs-html/_static/x.js", b"js"),
        ]);
        let dest = t.0.join("out");
        let files = unpack(&data, Format::Zip, &dest, CAPS).unwrap();
        assert_eq!(files, ["_static/x.js", "index.html", "license.html"]);
        assert_eq!(fs::read(dest.join("license.html")).unwrap(), b"PSF");
        // The writer's default time is 1980-01-01 00:00.
        assert_eq!(mtime_of(&dest.join("index.html")), 315_532_800);
        assert_eq!(mode_of(&dest.join("_static")).unwrap(), 0o755);
    }

    #[test]
    fn refuses_unsafe_archives_and_writes_nothing() {
        let t = TestDir::new("unpack-unsafe");
        let cases: Vec<(&str, Vec<u8>, Format, &str)> = vec![
            (
                "traversal",
                tgz(&[("a/../../etc/x", b'0', b"x")]),
                Format::TarGz,
                "..",
            ),
            (
                "absolute",
                tgz(&[("/etc/passwd", b'0', b"x")]),
                Format::TarGz,
                "absolute",
            ),
            (
                "symlink",
                tgz(&[("a/l", b'2', b"")]),
                Format::TarGz,
                "symbolic",
            ),
            (
                "hardlink",
                tgz(&[("a/l", b'1', b"")]),
                Format::TarGz,
                "hard links",
            ),
            (
                "device",
                tgz(&[("a/d", b'3', b"")]),
                Format::TarGz,
                "refused",
            ),
            ("fifo", tgz(&[("a/f", b'6', b"")]), Format::TarGz, "refused"),
            ("zip-traversal", zip(&[("../x", b"x")]), Format::Zip, ".."),
            (
                "zip-absolute",
                zip(&[("/x", b"x")]),
                Format::Zip,
                "absolute",
            ),
            ("zip-symlink", zip_with_symlink(), Format::Zip, "links"),
            (
                "empty",
                tgz(&[("a/", b'5', b"")]),
                Format::TarGz,
                "no files",
            ),
            ("not-gzip", b"plain".to_vec(), Format::TarGz, "tar"),
            ("not-zip", b"plain".to_vec(), Format::Zip, "zip"),
        ];
        for (name, data, format, want) in cases {
            let dest = t.0.join(name);
            let e = unpack(&data, format, &dest, CAPS).unwrap_err();
            assert!(e.contains(want), "{name}: {e}");
            assert!(!dest.exists(), "{name}: nothing written");
        }
        assert!(!t.0.join("etc").exists());
    }

    #[test]
    fn refuses_too_many_files_or_bytes() {
        let t = TestDir::new("unpack-caps");
        let big = vec![b'x'; 3000];
        let data = tgz(&[("a/one", b'0', &big), ("a/two", b'0', &big)]);
        let caps = Caps {
            max_files: 100,
            max_bytes: 5000,
        };
        let e = unpack(&data, Format::TarGz, &t.0.join("bytes"), caps).unwrap_err();
        assert!(e.contains("more than 5000 bytes"), "{e}");
        let caps = Caps {
            max_files: 1,
            max_bytes: 1 << 20,
        };
        let e = unpack(&data, Format::TarGz, &t.0.join("files"), caps).unwrap_err();
        assert!(e.contains("more than 1 entries"), "{e}");
        let z = zip(&[("a/one", &big), ("a/two", &big)]);
        let caps = Caps {
            max_files: 100,
            max_bytes: 5000,
        };
        assert!(unpack(&z, Format::Zip, &t.0.join("zbytes"), caps).is_err());
        assert!(!t.0.join("bytes").exists() && !t.0.join("zbytes").exists());
    }

    #[test]
    fn refuses_an_existing_destination() {
        let t = TestDir::new("unpack-exists");
        let data = tgz(&[("a/x", b'0', b"x")]);
        fs::create_dir(t.0.join("out")).unwrap();
        assert!(unpack(&data, Format::TarGz, &t.0.join("out"), CAPS).is_err());
    }

    #[test]
    fn tree_digest_sees_any_change() {
        let t = TestDir::new("tree");
        let d = t.0.join("d");
        fs::create_dir_all(d.join("s")).unwrap();
        fs::write(d.join("a"), b"1").unwrap();
        fs::write(d.join("s/b"), b"22").unwrap();
        let one = tree(&d).unwrap();
        assert_eq!((one.files, one.bytes), (2, 3));
        assert_eq!(tree(&d).unwrap(), one);
        fs::write(d.join("s/b"), b"23").unwrap();
        assert_ne!(tree(&d).unwrap(), one);
        fs::write(d.join("s/b"), b"22").unwrap();
        assert_eq!(tree(&d).unwrap(), one);
        std::os::unix::fs::symlink("/etc/passwd", d.join("l")).unwrap();
        assert!(tree(&d).is_err());
    }

    #[test]
    fn dates() {
        assert_eq!(civil_to_unix(1970, 1, 1), 0);
        assert_eq!(civil_to_unix(1980, 1, 1), 315_532_800);
        assert_eq!(civil_to_unix(2024, 2, 29), 1_709_164_800);
    }
}
