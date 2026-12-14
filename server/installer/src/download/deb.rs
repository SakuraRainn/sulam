//! Takes one file out of a Debian package without dpkg or apt.
//!
//! A `.deb` is an `ar` archive holding `debian-binary`, `control.tar.*` and
//! `data.tar.*` (deb(5)); the installed files are in the data archive, a tar
//! file. Only `data.tar.gz` is read here, which is what Eravon's packages use;
//! another compression is refused by name. Nothing in the package is run and
//! no maintainer script is looked at. The caller has already checked the
//! package's hash, and checks the extracted file's hash before installing it.

use flate2::read::GzDecoder;

use super::tar;

const AR_MAGIC: &[u8] = b"!<arch>\n";
const AR_HEADER: usize = 60;

/// The contents of the regular file at `member` (e.g. `usr/bin/eravon`) in
/// the package's data archive. Refuses a file larger than `max` bytes.
pub fn extract(deb: &[u8], member: &str, max: u64) -> Result<Vec<u8>, String> {
    let (name, data) = ar_member(deb, "data.tar")?;
    match name {
        "data.tar.gz" => tar::file(GzDecoder::new(data), member, max),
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

/// Builds small packages for tests.
#[cfg(test)]
pub mod fixture {
    use super::super::tar::fixture::{gz, tar};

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
        assert_eq!(e, "the archive has no file usr/bin/eravon");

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
