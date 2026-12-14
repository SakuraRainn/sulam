//! Takes one file out of a Debian package without dpkg or apt.
//!
//! A `.deb` is an `ar` archive holding `debian-binary`, `control.tar.*` and
//! `data.tar.*` (deb(5)); the installed files are in the data archive, a tar
//! file. Only `data.tar.gz` is read here, which is what Eravon's packages use;
//! another compression is refused by name. Nothing in the package is run and
//! no maintainer script is looked at. The caller has already checked the
//! package's hash, and checks the extracted file's hash before installing it.

use std::io::{self, Read};

use flate2::read::GzDecoder;

const AR_MAGIC: &[u8] = b"!<arch>\n";
const AR_HEADER: usize = 60;
const BLOCK: usize = 512;

/// The contents of the regular file at `member` (e.g. `usr/bin/eravon`) in
/// the package's data archive. Refuses a file larger than `max` bytes.
pub fn extract(deb: &[u8], member: &str, max: u64) -> Result<Vec<u8>, String> {
    let (name, data) = ar_member(deb, "data.tar")?;
    match name {
        "data.tar.gz" => tar_file(GzDecoder::new(data), member, max),
        other => Err(format!(
            "{other} is not supported; only data.tar.gz is read"
        )),
    }
}

/// The first `ar` member whose name starts with `prefix`: (name, contents).
fn ar_member<'a>(ar: &'a [u8], prefix: &str) -> Result<(&'a str, &'a [u8]), String> {
    let mut rest = ar
        .strip_prefix(AR_MAGIC)
        .ok_or("not a Debian package (no ar header)")?;
    while !rest.is_empty() {
        if rest.len() < AR_HEADER {
            return Err("truncated ar header".into());
        }
        let (head, body) = rest.split_at(AR_HEADER);
        if &head[58..60] != b"`\n" {
            return Err("damaged ar header".into());
        }
        let name = std::str::from_utf8(&head[..16])
            .map_err(|_| "ar member name is not text")?
            .trim_end()
            .trim_end_matches('/');
        let size: usize = std::str::from_utf8(&head[48..58])
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .ok_or("damaged ar member size")?;
        if body.len() < size {
            return Err(format!("ar member {name} is truncated"));
        }
        if name.starts_with(prefix) {
            return Ok((name, &body[..size]));
        }
        // Members start on even offsets.
        let next = (size + size % 2).min(body.len());
        rest = &body[next..];
    }
    Err(format!("the package has no {prefix}.* member"))
}

/// The contents of the regular file at `member` in a tar stream.
fn tar_file(mut r: impl Read, member: &str, max: u64) -> Result<Vec<u8>, String> {
    let err = |e: io::Error| format!("data.tar: {e}");
    let mut long_name: Option<String> = None;
    let mut header = [0u8; BLOCK];
    loop {
        if !read_block(&mut r, &mut header).map_err(err)? || header.iter().all(|&b| b == 0) {
            return Err(format!("the package has no file {member}"));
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
            _ => return Err(format!("{member} in the package is not a regular file")),
        }
        if size > max {
            return Err(format!("{member} in the package is too large"));
        }
        return read_data(&mut r, size, max).map_err(err);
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
    let mut data = Vec::with_capacity(size as usize);
    r.take(size).read_to_end(&mut data)?;
    if (data.len() as u64) < size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    skip(r, padding(size))?;
    Ok(data)
}

fn skip(r: &mut impl Read, size: u64) -> io::Result<()> {
    let total = size + padding(size);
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

/// Builds small packages for tests.
#[cfg(test)]
pub mod fixture {
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;

    /// A tar header block for a regular file.
    fn tar_entry(out: &mut Vec<u8>, name: &str, kind: u8, data: &[u8]) {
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

    /// A tar file with `files` (name, contents); `./usr/bin/` style names.
    pub fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        tar_entry(&mut out, "./", b'5', b"");
        for (name, data) in files {
            tar_entry(&mut out, name, b'0', data);
        }
        out.extend_from_slice(&[0u8; 1024]);
        out
    }

    fn ar_member(out: &mut Vec<u8>, name: &str, data: &[u8]) {
        let head = format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            name,
            0,
            0,
            0,
            "100644",
            data.len()
        );
        out.extend_from_slice(head.as_bytes());
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(b'\n');
        }
    }

    /// A .deb whose data.tar.gz holds `files`.
    pub fn deb(files: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = |bytes: &[u8]| {
            let mut e = GzEncoder::new(Vec::new(), Compression::fast());
            e.write_all(bytes).unwrap();
            e.finish().unwrap()
        };
        let mut out = b"!<arch>\n".to_vec();
        ar_member(&mut out, "debian-binary", b"2.0\n");
        ar_member(
            &mut out,
            "control.tar.gz",
            &gz(&tar(&[("./control", b"Package: x\n")])),
        );
        ar_member(&mut out, "data.tar.gz", &gz(&tar(files)));
        out
    }

    /// A .deb with an ar data member of another name (e.g. data.tar.xz).
    pub fn deb_with_member(name: &str, data: &[u8]) -> Vec<u8> {
        let mut out = b"!<arch>\n".to_vec();
        ar_member(&mut out, "debian-binary", b"2.0\n");
        ar_member(&mut out, name, data);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_one_file_by_path() {
        let deb = fixture::deb(&[
            ("./usr/share/doc/eravon/copyright", b"MIT"),
            ("./usr/bin/eravon-app", b"gui"),
            ("./usr/bin/eravon", b"cli program"),
        ]);
        assert_eq!(
            extract(&deb, "usr/bin/eravon", 1 << 20).unwrap(),
            b"cli program"
        );
        assert_eq!(
            extract(&deb, "usr/bin/eravon-app", 1 << 20).unwrap(),
            b"gui"
        );
    }

    #[test]
    fn refuses_missing_large_and_odd_entries() {
        let deb = fixture::deb(&[("./usr/bin/eravon-app", b"gui")]);
        let e = extract(&deb, "usr/bin/eravon", 1 << 20).unwrap_err();
        assert_eq!(e, "the package has no file usr/bin/eravon");

        let deb = fixture::deb(&[("./usr/bin/eravon", &[1u8; 2000])]);
        assert!(
            extract(&deb, "usr/bin/eravon", 1000)
                .unwrap_err()
                .contains("too large")
        );
        // A directory entry by that name is not a program.
        assert!(extract(&fixture::deb(&[]), "", 1 << 20).is_err());

        assert!(
            extract(b"not a deb", "x", 10)
                .unwrap_err()
                .contains("not a Debian package")
        );
        let xz = fixture::deb_with_member("data.tar.xz", b"...");
        assert!(
            extract(&xz, "x", 10)
                .unwrap_err()
                .contains("data.tar.xz is not supported")
        );
        let none = fixture::deb_with_member("control.tar.gz", b"...");
        assert!(extract(&none, "x", 10).unwrap_err().contains("no data.tar"));
        let mut cut = fixture::deb(&[("./usr/bin/eravon", b"x")]);
        cut.truncate(cut.len() - 10);
        assert!(extract(&cut, "usr/bin/eravon", 10).is_err());
    }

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

    /// Opt-in: the real Eravon 0.1.4 package, if a local copy is given with
    /// `SULAM_ERAVON_DEB=/path/to/eravon-app_0.1.4_amd64.deb`.
    #[test]
    fn real_eravon_0_1_4_deb() {
        let Some(path) = std::env::var_os("SULAM_ERAVON_DEB") else {
            return;
        };
        let deb = std::fs::read(path).unwrap();
        assert_eq!(
            super::super::fetch::sha256(&deb),
            "2158f628895565e36ebb2d99475f7bd66409a7054afc7f97c5e946992b38d0f6"
        );
        let cli = extract(&deb, "usr/bin/eravon", 512 << 20).unwrap();
        assert_eq!(
            super::super::fetch::sha256(&cli),
            "e5fbeb5018846e4be99c9a7171d7f45137c022f5578e3c330f9f87b77d74b84f"
        );
    }
}
