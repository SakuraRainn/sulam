//! Small helpers: time, randomness, hashes, encodings.

use std::sync::atomic::{AtomicI64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

/// The clock. Real time unless a test sets a fixed time.
#[derive(Debug, Default)]
pub struct Clock {
    fixed: AtomicI64,
}

impl Clock {
    /// Unix seconds (UTC).
    pub fn now(&self) -> i64 {
        match self.fixed.load(Ordering::SeqCst) {
            0 => real_now(),
            t => t,
        }
    }

    /// Fixes the clock (tests). `0` returns to real time.
    pub fn set(&self, t: i64) {
        self.fixed.store(t, Ordering::SeqCst);
    }

    pub fn advance(&self, secs: i64) {
        let t = self.now();
        self.set(t + secs);
    }
}

pub fn real_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Unix seconds as `YYYY-MM-DD HH:MM` in UTC, for pages. Civil date from
/// days since 1970 (H. Hinnant's algorithm); no time zone data needed.
pub fn utc_minute(t: i64) -> String {
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        secs / 3_600,
        secs % 3_600 / 60
    )
}

/// Fills `buf` from the system's secure random source (aws-lc-rs, through rustls).
pub fn fill_random(buf: &mut [u8]) {
    rustls::crypto::aws_lc_rs::default_provider()
        .secure_random
        .fill(buf)
        .expect("the system random source failed");
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    fill_random(&mut b);
    b
}

/// A random UUID v4, lowercase with hyphens.
pub fn uuid_v4() -> String {
    let mut b: [u8; 16] = random_bytes();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex(&b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// 32 random bytes as base64url without padding: a bearer secret for URLs.
pub fn random_token() -> String {
    b64url(&random_bytes::<32>())
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&sha256(data))
}

pub fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

pub fn b64url(b: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(b)
}

pub fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(s).ok()
}

/// Compares two byte strings in time independent of where they differ.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Percent-decodes a URL query component (`+` is a space).
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let h = std::str::from_utf8(&b[i + 1..i + 3])
                    .ok()
                    .and_then(|x| u8::from_str_radix(x, 16).ok());
                match h {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encodes everything but unreserved characters.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.bytes() {
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~') {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

/// Parses `a=1&b=2` into pairs, percent-decoded.
pub fn parse_query(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(p), String::new()),
        })
        .collect()
}

pub fn query_get<'a>(q: &'a [(String, String)], key: &str) -> Option<&'a str> {
    q.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// Writes a file readable by its owner only, atomically: a temporary file,
/// fsync, rename, then fsync of the directory.
pub fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    write_private_via(path, data, "tmp", 0o600)
}

/// [`write_private`] for a file more than one process may write at once
/// (the sanctions list: the daily timer and the installer's first fetch).
/// The temporary file's name holds the process id, so two writers never
/// share it; the last complete file renamed into place wins. On a failure
/// the temporary file is removed.
pub fn write_private_shared(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    write_shared_mode(path, data, 0o600)
}

/// [`write_private_shared`] with the file's mode given: 0640 for a file
/// another user of the group reads (the payout status).
pub fn write_shared_mode(path: &std::path::Path, data: &[u8], mode: u32) -> std::io::Result<()> {
    let tag = format!("{}.tmp", std::process::id());
    let r = write_private_via(path, data, &tag, mode);
    if r.is_err() {
        let _ = std::fs::remove_file(temp_name(path, &tag));
    }
    r
}

/// `.<name>.<tag>` next to `path`.
fn temp_name(path: &std::path::Path, tag: &str) -> std::path::PathBuf {
    let dir = path.parent().unwrap_or(std::path::Path::new("."));
    dir.join(format!(
        ".{}.{tag}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("sulam")
    ))
}

fn write_private_via(
    path: &std::path::Path,
    data: &[u8],
    tag: &str,
    mode: u32,
) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let dir = path.parent().unwrap_or(std::path::Path::new("."));
    let tmp = temp_name(path, tag);
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(&tmp)?;
        // The process umask may have cleared bits of `mode`.
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Creates a directory (and parents) with mode 0700.
pub fn private_dir(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_minute_reads_as_a_calendar_date() {
        assert_eq!(utc_minute(0), "1970-01-01 00:00");
        assert_eq!(utc_minute(951_782_400), "2000-02-29 00:00");
        // Order 4 of the Sepolia run: delivered 2026-12-15 06:03:04 UTC.
        assert_eq!(utc_minute(1_797_314_584), "2026-12-15 06:03");
        assert_eq!(utc_minute(1_797_314_584 + 3 * 86_400), "2026-12-18 06:03");
    }

    #[test]
    fn uuid_shape() {
        let u = uuid_v4();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert!(matches!(&u[19..20], "8" | "9" | "a" | "b"));
        assert_ne!(uuid_v4(), u);
    }

    #[test]
    fn query_round_trip() {
        let q = parse_query("a=1%2B2&b=x+y&c");
        assert_eq!(query_get(&q, "a"), Some("1+2"));
        assert_eq!(query_get(&q, "b"), Some("x y"));
        assert_eq!(query_get(&q, "c"), Some(""));
        assert_eq!(percent_decode(&percent_encode("a b/c:d")), "a b/c:d");
        assert_eq!(percent_decode("bad%zz%"), "bad%zz%");
    }

    #[test]
    fn percent_encode_makes_a_safe_query_value() {
        // Everything a query value or fragment may not hold as is.
        assert_eq!(
            percent_encode("a:/?=&#% +b"),
            "a%3A%2F%3F%3D%26%23%25%20%2Bb"
        );
        // Non-ASCII as its UTF-8 bytes.
        assert_eq!(percent_encode("夜é"), "%E5%A4%9C%C3%A9");
        // Unreserved characters stay.
        assert_eq!(percent_encode("Az09-_.~"), "Az09-_.~");
        let s = "https://h.example:8443/sub/x?format=clash&n=夜 #%";
        assert_eq!(percent_decode(&percent_encode(s)), s);
    }
}
