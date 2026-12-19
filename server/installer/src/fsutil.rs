//! File writes that survive a failure part-way: write a temporary file in the
//! same directory, flush it to disk, then rename it over the target. A reader
//! sees either the old file or the new one, never half of one.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Writes `data` to `path` atomically, with permission bits `mode`.
pub fn write_atomic(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    let dir = parent(path)?;
    fs::create_dir_all(dir)?;
    let tmp = temp_path(path)?;
    // A leftover from an earlier failure may have other permissions.
    let _ = fs::remove_file(&tmp);
    let result = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)?;
        // The process umask may have cleared bits of `mode`.
        f.set_permissions(Permissions::from_mode(mode))?;
        f.write_all(data)?;
        f.sync_all()?;
        rename_durable(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// [`write_atomic`], with the new file owned by `owner` (uid, gid) before it
/// takes `path`'s place: for a file whose owner must not change
/// (`authorized_keys`).
pub fn write_atomic_owned(
    path: &Path,
    data: &[u8],
    mode: u32,
    owner: (u32, u32),
) -> io::Result<()> {
    let tmp = temp_path(path)?;
    let _ = fs::remove_file(&tmp);
    let result = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)?;
        std::os::unix::fs::fchown(&f, Some(owner.0), Some(owner.1))?;
        f.set_permissions(Permissions::from_mode(mode))?;
        f.write_all(data)?;
        f.sync_all()?;
        rename_durable(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Renames `from` to `to` and flushes the directory, so the rename survives a
/// power cut.
pub fn rename_durable(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)?;
    File::open(parent(to)?)?.sync_all()
}

/// Creates `dir` and its parents, and sets `dir`'s permission bits to `mode`.
pub fn ensure_dir(dir: &Path, mode: u32) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, Permissions::from_mode(mode))
}

/// The permission bits of `path` (without the file type).
#[cfg(test)]
pub fn mode_of(path: &Path) -> io::Result<u32> {
    Ok(fs::metadata(path)?.permissions().mode() & 0o7777)
}

/// `.<name>.tmp` next to `path`.
pub fn temp_path(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other(format!("{} has no file name", path.display())))?;
    Ok(parent(path)?.join(format!(".{}.tmp", name.to_string_lossy())))
}

fn parent(path: &Path) -> io::Result<&Path> {
    path.parent()
        .ok_or_else(|| io::Error::other(format!("{} has no parent directory", path.display())))
}

/// A fresh, empty directory for one test, removed when dropped.
#[cfg(test)]
pub struct TestDir(pub PathBuf);

#[cfg(test)]
impl TestDir {
    pub fn new(name: &str) -> TestDir {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sulam-installer-test-{}-{}-{name}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TestDir(dir)
    }

    pub fn root(&self) -> crate::paths::Root {
        crate::paths::Root::at(&self.0)
    }
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_replaces_and_sets_the_mode() {
        let t = TestDir::new("fsutil");
        let p = t.0.join("a/b/file");
        write_atomic(&p, b"one", 0o600).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"one");
        assert_eq!(mode_of(&p).unwrap(), 0o600);

        write_atomic(&p, b"two", 0o644).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert_eq!(mode_of(&p).unwrap(), 0o644);
        assert!(!temp_path(&p).unwrap().exists());
    }

    #[test]
    fn a_leftover_temp_file_does_not_block_the_write() {
        let t = TestDir::new("fsutil-leftover");
        let p = t.0.join("file");
        fs::write(temp_path(&p).unwrap(), b"half").unwrap();
        write_atomic(&p, b"whole", 0o600).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"whole");
    }

    #[test]
    fn ensure_dir_sets_the_mode() {
        let t = TestDir::new("fsutil-dir");
        let d = t.0.join("x/y");
        ensure_dir(&d, 0o750).unwrap();
        assert_eq!(mode_of(&d).unwrap(), 0o750);
    }
}
