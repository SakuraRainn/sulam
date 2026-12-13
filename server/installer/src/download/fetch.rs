//! Downloads one file into a `.part` file, continuing a partial download
//! with an HTTP range request where the server allows it.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// No program Sulam installs comes near this; it stops a bad server from
/// filling the disk.
pub const MAX_SIZE: u64 = 512 * 1024 * 1024;

/// An HTTP client with rustls and the Mozilla root certificates built in, so
/// the download does not depend on the distro's CA bundle.
pub fn agent() -> Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .build();
    Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .user_agent("sulam-installer")
        .build()
        .into()
}

/// Downloads `url` into `part`. If `part` already holds the start of the
/// file, asks only for the rest; if the server sends the whole file instead,
/// starts over. The caller checks the hash of the result.
pub fn fetch(agent: &Agent, url: &str, part: &Path) -> Result<(), String> {
    if let Some(path) = url.strip_prefix("file://") {
        return copy_file(Path::new(path), part);
    }
    let have = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    let mut req = agent.get(url);
    if have > 0 {
        req = req.header("Range", format!("bytes={have}-"));
    }
    let resp = req.call().map_err(|e| format!("{url}: {e}"))?;
    let status = resp.status().as_u16();
    let append = match status {
        200 => false,
        206 => {
            let range = resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !range.starts_with(&format!("bytes {have}-")) {
                return Err(format!(
                    "{url}: the server answered the range request with {range:?}"
                ));
            }
            true
        }
        // The part file already holds the whole file.
        416 if have > 0 => return Ok(()),
        _ => return Err(format!("{url}: HTTP {status}")),
    };
    let mut out = open_part(part, append)?;
    let limit = MAX_SIZE.saturating_sub(if append { have } else { 0 });
    let mut body = resp.into_body().into_with_config().limit(limit).reader();
    io::copy(&mut body, &mut out).map_err(|e| format!("{url}: {e}"))?;
    out.sync_all()
        .map_err(|e| format!("{}: {e}", part.display()))
}

fn copy_file(src: &Path, part: &Path) -> Result<(), String> {
    let mut input = File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let mut out = open_part(part, false)?;
    io::copy(&mut (&mut input).take(MAX_SIZE), &mut out)
        .and_then(|_| out.sync_all())
        .map_err(|e| format!("{}: {e}", src.display()))
}

/// The part file, owner-only, for appending or from the start.
fn open_part(part: &Path, append: bool) -> Result<File, String> {
    let err = |e: io::Error| format!("{}: {e}", part.display());
    let f = OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .mode(0o600)
        .open(part)
        .map_err(err)?;
    f.set_permissions(Permissions::from_mode(0o600))
        .map_err(err)?;
    Ok(f)
}

/// The SHA-256 of a file, in lower-case hex.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

/// The SHA-256 of `data`, in lower-case hex.
pub fn sha256(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_hashes() {
        assert_eq!(
            sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
