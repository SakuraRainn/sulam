//! Links to the operator's commands in `/usr/local/bin`, part of step 2
//! (docs/design/installer.md#setup-flow).
//!
//! The programs live in `/opt/sulam/bin`, which is on no PATH. Sudo's
//! `secure_path` and root's PATH include `/usr/local/bin`, so a link there
//! lets the operator type `sudo sulam-control queue`. Only commands an
//! operator types are linked, and only those the role installs:
//! `sulam-node` is not, as it is a service (`sulam-node run`, started by its
//! unit) and its `join` is run by the installer as `sulam`; started by hand
//! as root it would leave root's files in `/etc/sulam/node`.
//!
//! A link already there and pointing at the same program is kept. Anything
//! else at that path (a file, or a link elsewhere) is not Sulam's: the step
//! stops and says so, and never replaces it.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crate::download::programs;
use crate::paths::{self, Root};
use crate::preflight::Role;

/// The commands an operator types, linked when the role installs them.
/// `sulam` is the installer itself: no release pins it yet, so it is not in
/// `/opt/sulam/bin` and is not linked; once a release installs it there, it
/// is.
const COMMANDS: &[&str] = &["sulam", "sulam-control"];

/// The commands linked for `role`.
pub fn commands(role: Role) -> Vec<&'static str> {
    COMMANDS
        .iter()
        .copied()
        .filter(|c| programs(role).contains(c))
        .collect()
}

/// Makes each of the role's links that is missing, and answers those made
/// as `(link, target)`. Stops at the first path that holds something that
/// is not Sulam's link, and leaves it as it is.
pub fn ensure(root: &Root, role: Role) -> Result<Vec<(String, String)>, String> {
    let mut made = Vec::new();
    for name in commands(role) {
        let link = format!("{}/{name}", paths::LINK_DIR);
        let target = format!("{}/{name}", paths::BIN_DIR);
        let at = root.path(&link);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() && points_at(&at, &target) => {}
            Ok(_) => {
                return Err(format!(
                    "{link} exists and is not Sulam's link to {target}; it was left as it is. \
                     Move it away, then run `sulam install --resume`"
                ));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let dir = root.path(paths::LINK_DIR);
                if !dir.exists() {
                    crate::fsutil::ensure_dir(&dir, 0o755)
                        .map_err(|e| format!("{}: {e}", dir.display()))?;
                }
                std::os::unix::fs::symlink(&target, &at)
                    .map_err(|e| format!("cannot link {link} to {target}: {e}"))?;
                made.push((link, target));
            }
            Err(e) => return Err(format!("{link}: {e}")),
        }
    }
    Ok(made)
}

fn points_at(link: &Path, target: &str) -> bool {
    fs::read_link(link).is_ok_and(|t| t == Path::new(target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::TestDir;
    use std::os::unix::fs::{MetadataExt, symlink};

    #[test]
    fn the_role_decides_what_is_linked() {
        assert_eq!(commands(Role::All), ["sulam-control"]);
        assert_eq!(commands(Role::Control), ["sulam-control"]);
        assert!(commands(Role::Node).is_empty());
    }

    #[test]
    fn links_once_and_keeps_its_own_link() {
        let t = TestDir::new("links");
        let root = t.root();
        let made = ensure(&root, Role::Control).unwrap();
        assert_eq!(
            made,
            [(
                "/usr/local/bin/sulam-control".to_string(),
                "/opt/sulam/bin/sulam-control".to_string()
            )]
        );
        let at = root.path("/usr/local/bin/sulam-control");
        assert_eq!(
            fs::read_link(&at).unwrap(),
            Path::new("/opt/sulam/bin/sulam-control")
        );
        let ino = || fs::symlink_metadata(&at).unwrap().ino();
        let before = ino();
        assert!(ensure(&root, Role::Control).unwrap().is_empty());
        assert_eq!(before, ino());
    }

    #[test]
    fn a_node_gets_no_link() {
        let t = TestDir::new("links-node");
        let root = t.root();
        assert!(ensure(&root, Role::Node).unwrap().is_empty());
        assert!(!root.path(paths::LINK_DIR).exists());
    }

    #[test]
    fn something_else_at_the_path_stops_and_is_kept() {
        let t = TestDir::new("links-foreign");
        let root = t.root();
        let at = root.path("/usr/local/bin/sulam-control");
        fs::create_dir_all(at.parent().unwrap()).unwrap();

        // A file of the operator's own.
        fs::write(&at, b"#!/bin/sh\n").unwrap();
        let e = ensure(&root, Role::All).unwrap_err();
        assert!(
            e.contains("/usr/local/bin/sulam-control exists and is not Sulam's link"),
            "{e}"
        );
        assert_eq!(fs::read(&at).unwrap(), b"#!/bin/sh\n");

        // A link to another program.
        fs::remove_file(&at).unwrap();
        symlink("/home/me/sulam-control", &at).unwrap();
        assert!(ensure(&root, Role::All).is_err());
        assert_eq!(
            fs::read_link(&at).unwrap(),
            Path::new("/home/me/sulam-control")
        );
    }
}
