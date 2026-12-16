//! Reads one regular file out of a tar stream, for Debian packages
//! (`deb.rs`) and plain `.tar.gz` release archives. Nothing is written to
//! disk and no other entry is looked at beyond its header: links, devices
//! and directories are never followed or created. The caller has already
//! checked the archive's hash, and checks the file's hash before installing.

use std::io::{self, Read};

use flate2::read::GzDecoder;

const BLOCK: usize = 512;

/// The regular file at `member` in a gzip-compressed tar archive, such as
/// `eravon-<ver>-linux-<arch>-musl/eravon`. Refuses one larger than `max`.
pub fn extract_gz(data: &[u8], member: &str, max: u64) -> Result<Vec<u8>, String> {
    file(GzDecoder::new(data), member, max)
}

/// The contents of the regular file at `member` in a tar stream.
pub fn file(mut r: impl Read, member: &str, max: u64) -> Result<Vec<u8>, String> {
    let err = |e: io::Error| format!("tar: {e}");
    let mut long_name: Option<String> = None;
    let mut header = [0u8; BLOCK];
    loop {
        if !read_block(&mut r, &mut header).map_err(err)? || header.iter().all(|&b| b == 0) {
            return Err(format!("the archive has no file {member}"));
        }
        let size = octal_or_binary(&header[124..136]).ok_or("damaged tar header (size)")?;
        let kind = header[156];
        let name = match long_name.take() {
            Some(n) => n,
            None => header_name(&header),
        };
        match kind {
            // GNU long name, or a pax header with a path: names the next entry.
            b'L' | b'x' => {
                let data = read_data(&mut r, size, 1 << 20).map_err(err)?;
                long_name = if kind == b'L' {
                    Some(c_string(&data))
                } else {
                    pax_path(&data)
                };
                continue;
            }
            _ if normalize(&name) != member => {
                skip(&mut r, size).map_err(err)?;
                continue;
            }
            b'0' | 0 => {}
            _ => return Err(format!("{member} in the archive is not a regular file")),
        }
        if size > max {
            return Err(format!("{member} in the archive is too large"));
        }
        return read_data(&mut r, size, max).map_err(err);
    }
}

/// One entry of a tar stream, as [`each`] reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The name as stored (long names and pax paths applied), not checked.
    pub name: String,
    /// The type flag: `b'0'` or `0` for a regular file, `b'5'` a directory,
    /// `b'1'` a hard link, `b'2'` a symbolic link, and so on.
    pub kind: u8,
    pub size: u64,
    /// Seconds since 1970, from the header.
    pub mtime: u64,
}

/// Calls `f` for every entry of a tar stream, with a reader of its data;
/// whatever `f` does not read is skipped. Long-name and pax headers are
/// applied to the entry they name; global pax headers are skipped. Nothing
/// is written to disk here: the caller decides what to do with each entry.
pub fn each(
    mut r: impl Read,
    mut f: impl FnMut(&Entry, &mut dyn Read) -> Result<(), String>,
) -> Result<(), String> {
    let err = |e: io::Error| format!("tar: {e}");
    let mut long_name: Option<String> = None;
    let mut header = [0u8; BLOCK];
    loop {
        if !read_block(&mut r, &mut header).map_err(err)? || header.iter().all(|&b| b == 0) {
            return Ok(());
        }
        let size = octal_or_binary(&header[124..136]).ok_or("damaged tar header (size)")?;
        let mtime = octal_or_binary(&header[136..148]).unwrap_or(0);
        let kind = header[156];
        let name = match long_name.take() {
            Some(n) => n,
            None => header_name(&header),
        };
        match kind {
            b'L' | b'x' => {
                let data = read_data(&mut r, size, 1 << 20).map_err(err)?;
                long_name = if kind == b'L' {
                    Some(c_string(&data))
                } else {
                    pax_path(&data)
                };
            }
            b'g' => skip(&mut r, size).map_err(err)?,
            _ => {
                let entry = Entry {
                    name,
                    kind,
                    size,
                    mtime,
                };
                let mut data = (&mut r).take(size);
                f(&entry, &mut data)?;
                io::copy(&mut data, &mut io::sink()).map_err(err)?;
                if data.limit() > 0 {
                    return Err(err(io::ErrorKind::UnexpectedEof.into()));
                }
                skip_exact(&mut r, padding(size)).map_err(err)?;
            }
        }
    }
}

/// Reads one block; false at a clean end of stream.
fn read_block(r: &mut impl Read, buf: &mut [u8; BLOCK]) -> io::Result<bool> {
    let mut n = 0;
    while n < BLOCK {
        match r.read(&mut buf[n..])? {
            0 if n == 0 => return Ok(false),
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            k => n += k,
        }
    }
    Ok(true)
}

/// Reads an entry's `size` bytes and the padding to the next block.
fn read_data(r: &mut impl Read, size: u64, max: u64) -> io::Result<Vec<u8>> {
    if size > max {
        return Err(io::Error::other("entry too large"));
    }
    let cap = usize::try_from(size).map_err(|_| io::Error::other("entry too large"))?;
    let mut data = Vec::with_capacity(cap);
    r.take(size).read_to_end(&mut data)?;
    if (data.len() as u64) < size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    skip_exact(r, padding(size))?;
    Ok(data)
}

/// Skips an entry's `size` bytes and the padding to the next block.
fn skip(r: &mut impl Read, size: u64) -> io::Result<()> {
    skip_exact(r, size + padding(size))
}

fn skip_exact(r: &mut impl Read, total: u64) -> io::Result<()> {
    let n = io::copy(&mut r.take(total), &mut io::sink())?;
    if n < total {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

fn padding(size: u64) -> u64 {
    (BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64
}

/// The entry name, with the ustar prefix if there is one.
fn header_name(h: &[u8; BLOCK]) -> String {
    let name = c_string(&h[..100]);
    if &h[257..262] == b"ustar" {
        let prefix = c_string(&h[345..500]);
        if !prefix.is_empty() {
            return format!("{prefix}/{name}");
        }
    }
    name
}

fn c_string(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// A size field: octal text, or base-256 when the top bit is set (GNU).
fn octal_or_binary(field: &[u8]) -> Option<u64> {
    if field[0] & 0x80 != 0 {
        let mut v: u64 = u64::from(field[0] & 0x7f);
        for &b in &field[1..] {
            v = v.checked_mul(256)?.checked_add(u64::from(b))?;
        }
        return Some(v);
    }
    let s = c_string(field);
    let s = s.trim();
    if s.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(s, 8).ok()
}

/// The `path` record of a pax extended header (`<len> path=<value>\n`).
fn pax_path(data: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(data);
    text.lines()
        .filter_map(|l| l.split_once(' ').map(|(_, kv)| kv))
        .find_map(|kv| kv.strip_prefix("path=").map(str::to_string))
}

/// `./usr/bin/x` and `/usr/bin/x` both name `usr/bin/x`.
fn normalize(name: &str) -> &str {
    name.trim_start_matches("./").trim_start_matches('/')
}

/// Builds small tar files for tests.
#[cfg(test)]
pub mod fixture {
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;

    /// A tar header block for a regular file.
    pub fn tar_entry(out: &mut Vec<u8>, name: &str, kind: u8, data: &[u8]) {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[100..107].copy_from_slice(b"0000755");
        h[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
        h[136..147].copy_from_slice(b"00000000000");
        h[156] = kind;
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        out.extend_from_slice(&h);
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }

    /// A tar file with `files` (name, contents), after a `./` directory
    /// entry as dpkg-deb writes it.
    pub fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        tar_entry(&mut out, "./", b'5', b"");
        for (name, data) in files {
            tar_entry(&mut out, name, b'0', data);
        }
        out.extend_from_slice(&[0u8; 1024]);
        out
    }

    /// A tar file with `files` and no `./` entry, as `tar -C dir -c top/`
    /// writes it; `dirs` are directory entries.
    pub fn tar_plain(dirs: &[&str], files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for d in dirs {
            tar_entry(&mut out, d, b'5', b"");
        }
        for (name, data) in files {
            tar_entry(&mut out, name, b'0', data);
        }
        out.extend_from_slice(&[0u8; 1024]);
        out
    }

    /// `tar` compressed with gzip.
    pub fn gz(bytes: &[u8]) -> Vec<u8> {
        let mut e = GzEncoder::new(Vec::new(), Compression::fast());
        e.write_all(bytes).unwrap();
        e.finish().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_fields() {
        assert_eq!(octal_or_binary(b"00000001750\0"), Some(1000));
        assert_eq!(
            octal_or_binary(&[0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x01, 0x00]),
            Some(256)
        );
        assert_eq!(octal_or_binary(b"zz\0\0\0\0\0\0\0\0\0\0"), None);
    }

    #[test]
    fn pax_and_paths() {
        assert_eq!(
            pax_path(b"30 path=usr/bin/eravon\n").as_deref(),
            Some("usr/bin/eravon")
        );
        assert_eq!(pax_path(b"20 mtime=1\n"), None);
        assert_eq!(normalize("./usr/bin/x"), "usr/bin/x");
        assert_eq!(normalize("/usr/bin/x"), "usr/bin/x");
    }

    #[test]
    fn each_walks_every_entry() {
        let mut raw = Vec::new();
        fixture::tar_entry(&mut raw, "d/", b'5', b"");
        fixture::tar_entry(
            &mut raw,
            "././@LongLink",
            b'L',
            b"d/a-very-long-name.html\0",
        );
        fixture::tar_entry(&mut raw, "d/short", b'0', b"hello");
        fixture::tar_entry(&mut raw, "pax", b'g', b"20 comment=x\n");
        fixture::tar_entry(&mut raw, "d/link", b'2', b"");
        fixture::tar_entry(&mut raw, "d/skipped", b'0', &[7u8; 700]);
        raw.extend_from_slice(&[0u8; 1024]);
        let mut seen = Vec::new();
        each(&raw[..], |e, r| {
            let mut data = Vec::new();
            if e.name != "d/skipped" {
                r.read_to_end(&mut data).unwrap();
            }
            seen.push((e.name.clone(), e.kind, e.size, data));
            Ok(())
        })
        .unwrap();
        let names: Vec<(&str, u8)> = seen.iter().map(|s| (s.0.as_str(), s.1)).collect();
        assert_eq!(
            names,
            [
                ("d/", b'5'),
                ("d/a-very-long-name.html", b'0'),
                ("d/link", b'2'),
                ("d/skipped", b'0')
            ]
        );
        assert_eq!(seen[1].3, b"hello");
        assert_eq!(seen[3].2, 700);
        // A callback error stops the walk; a cut archive is an error.
        assert_eq!(
            each(&raw[..], |_, _| Err("stop".into())),
            Err("stop".into())
        );
        assert!(each(&raw[..1000], |_, _| Ok(())).is_err());
    }

    #[test]
    fn reads_eravons_server_archive_layout() {
        let top = "eravon-0.2.0-linux-x86_64-musl";
        let tgz = fixture::gz(&fixture::tar_plain(
            &[&format!("{top}/")],
            &[
                (&format!("{top}/LICENSE"), b"MIT"),
                (&format!("{top}/eravon"), b"cli"),
                (&format!("{top}/THIRD-PARTY-LICENSES.txt"), b"..."),
            ],
        ));
        let member = format!("{top}/eravon");
        assert_eq!(extract_gz(&tgz, &member, 1 << 20).unwrap(), b"cli");
        // Only the exact path: not the bare name, not the folder.
        assert!(extract_gz(&tgz, "eravon", 1 << 20).is_err());
        assert!(extract_gz(&tgz, top, 1 << 20).is_err());
        assert!(extract_gz(b"not gzip", &member, 1 << 20).is_err());
    }
}
