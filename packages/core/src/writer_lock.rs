//! One Sulam writer per Eravon data root (docs/design/eravon.md, "One
//! writer per data root"; E6 of the pre-mainnet security review).
//!
//! Eravon locks each run on its data root (`E_STORE_LOCKED`, exit 4;
//! ../eravon v0.1.5 CLI-SCHEMA.md:125), but not a sequence of runs. The
//! control server (or the seller-key helper, which runs `eravon` for it)
//! and the installer (`sulam install`, `sulam plan`) take this advisory lock
//! as well: the server around each run, the installer around a whole
//! sequence that must not be interleaved. It is an exclusive `flock` on a
//! file next to the data root, `<data root>.sulam-lock`
//! (`/var/lib/sulam/eravon/eravon.sulam-lock`), in the helper's own 0700
//! folder, so only the helper's user and root can open it. The file holds
//! nothing; the lock goes with the open file, so it is released when the
//! holder drops it or exits, even when killed.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// The lock file of the data root `data`: `<data>.sulam-lock`, beside it.
pub fn path_for(data: &Path) -> PathBuf {
    let name = data
        .file_name()
        .map_or_else(|| "eravon".into(), |n| n.to_string_lossy().into_owned());
    data.with_file_name(format!("{name}.sulam-lock"))
}

/// A held lock. Dropping it releases the lock.
#[derive(Debug)]
pub struct WriterLock {
    _file: File,
}

/// Takes the lock at `path` if it is free, without waiting: `Ok(None)` when
/// another open file holds it (in this process or another). Makes the file
/// (0600) if it is missing. With `owner`, the file is given to that uid and
/// gid (the installer, as root, for the helper's user). Refuses anything at
/// `path` that is not a plain file of its own: a link, or a file with
/// other names, or one owned by someone else than this process or `owner`.
pub fn try_take(path: &Path, owner: Option<(u32, u32)>) -> io::Result<Option<WriterLock>> {
    // Made with O_EXCL, which never follows a link; an existing file is
    // opened without O_CREAT, so a link in its place cannot make a file
    // anywhere, and the checks below refuse it.
    let made = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path);
    let file = match made {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            OpenOptions::new().read(true).write(true).open(path)?
        }
        Err(e) => return Err(e),
    };
    let opened = file.metadata()?;
    let here = std::fs::symlink_metadata(path)?;
    let me = std::fs::metadata("/proc/self").map(|m| m.uid()).ok();
    let owned = Some(opened.uid()) == me
        || opened.uid() == 0
        || owner.is_some_and(|(uid, _)| uid == opened.uid());
    if !here.file_type().is_file()
        || here.dev() != opened.dev()
        || here.ino() != opened.ino()
        || opened.nlink() != 1
        || !owned
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{} is not a plain file of Sulam's own; move it away",
                path.display()
            ),
        ));
    }
    if let Some((uid, gid)) = owner
        && (opened.uid() != uid || opened.gid() != gid)
    {
        std::os::unix::fs::fchown(&file, Some(uid), Some(gid))?;
    }
    if opened.mode() & 0o7777 != 0o600 {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    match file.try_lock() {
        Ok(()) => Ok(Some(WriterLock { _file: file })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("sulam-writer-lock-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_file_is_beside_the_data_root() {
        assert_eq!(
            path_for(Path::new("/var/lib/sulam/eravon/eravon")),
            Path::new("/var/lib/sulam/eravon/eravon.sulam-lock")
        );
    }

    #[test]
    fn two_holders_cannot_hold_it_at_once() {
        let d = dir("two");
        let p = path_for(&d.join("eravon"));
        let a = try_take(&p, None).unwrap().expect("free");
        // Another open file, in this thread and in another.
        assert!(try_take(&p, None).unwrap().is_none());
        let q = p.clone();
        let other = std::thread::spawn(move || try_take(&q, None).unwrap().is_none());
        assert!(other.join().unwrap());
        drop(a);
        let b = std::thread::spawn(move || try_take(&p, None).unwrap().is_some());
        assert!(b.join().unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_file_is_private_and_a_link_is_refused() {
        let d = dir("mode");
        let p = path_for(&d.join("eravon"));
        let l = try_take(&p, None).unwrap().unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().mode() & 0o7777, 0o600);
        drop(l);
        // A wider mode is narrowed.
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        drop(try_take(&p, None).unwrap().unwrap());
        assert_eq!(std::fs::metadata(&p).unwrap().mode() & 0o7777, 0o600);
        // A link in its place, even to a file of ours, is refused; a link
        // to nothing makes no file there.
        std::fs::remove_file(&p).unwrap();
        let nothing = d.join("nothing");
        std::os::unix::fs::symlink(&nothing, &p).unwrap();
        assert!(try_take(&p, None).is_err());
        assert!(!nothing.exists());
        let target = d.join("elsewhere");
        std::fs::write(&target, "").unwrap();
        std::fs::remove_file(&p).unwrap();
        std::os::unix::fs::symlink(&target, &p).unwrap();
        assert!(try_take(&p, None).is_err());
        // A second name for another file.
        std::fs::remove_file(&p).unwrap();
        std::fs::hard_link(&target, &p).unwrap();
        assert!(try_take(&p, None).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
