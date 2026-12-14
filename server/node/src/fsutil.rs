//! Writing files: directories `0700`, files `0600`, owned by the `sulam` user
//! (docs/design/protocol.md#join, "Files").
//!
//! Every write goes to a temporary file in the same directory, is synced and
//! then renamed over the target, so a crash leaves the old or the new file,
//! never half of one.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;

/// The user the services run as (server/installer/src/system/units.rs).
pub const SERVICE_USER: &str = "sulam";

/// True when this process runs as root.
pub fn is_root() -> bool {
    fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
}

/// uid and gid of `user` from `/etc/passwd`.
pub fn lookup_user(passwd: &str, user: &str) -> Option<(u32, u32)> {
    passwd.lines().find_map(|line| {
        let f: Vec<&str> = line.split(':').collect();
        if f.len() >= 4 && f[0] == user {
            Some((f[2].parse().ok()?, f[3].parse().ok()?))
        } else {
            None
        }
    })
}

/// When run as root (the installer calls `sulam-node join` as root), files
/// are handed to the `sulam` user. Otherwise they stay with the caller.
fn owner() -> Option<(u32, u32)> {
    if !is_root() {
        return None;
    }
    let passwd = fs::read_to_string("/etc/passwd").ok()?;
    lookup_user(&passwd, SERVICE_USER)
}

fn chown(path: &Path) -> io::Result<()> {
    if let Some((uid, gid)) = owner() {
        std::os::unix::fs::chown(path, Some(uid), Some(gid))?;
    }
    Ok(())
}

/// Makes `dir` and its missing parents. The last one is set to `0700`.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    chown(dir)
}

/// Writes `bytes` to `path` with mode `0600`, atomically.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("path has no parent"))?;
    if !dir.exists() {
        ensure_private_dir(dir)?;
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("path has no file name"))?;
    // A unique name: two writers of one file never share a temporary file.
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        crate::util::hex(&crate::util::random_bytes::<6>())
    ));
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    chown(&tmp)?;
    fs::rename(&tmp, path)?;
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Removes `path`; a missing file is not an error.
pub fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// Reads `path`; `None` if it does not exist.
pub fn read_opt(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_private_files_and_dirs() {
        let base = std::env::temp_dir().join(format!("sulam-fsutil-{}", crate::util::uuid_v4()));
        let path = base.join("a/b/secret.json");
        write_private(&path, b"one").unwrap();
        write_private(&path, b"two").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777,
            0o700
        );
        // No temporary file is left behind.
        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1);
        remove(&path).unwrap();
        remove(&path).unwrap();
        assert_eq!(read_opt(&path).unwrap(), None);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn finds_the_service_user() {
        let passwd =
            "root:x:0:0:root:/root:/bin/sh\nsulam:x:998:997::/var/lib/sulam:/usr/sbin/nologin\n";
        assert_eq!(lookup_user(passwd, "sulam"), Some((998, 997)));
        assert_eq!(lookup_user(passwd, "nobody"), None);
    }
}
