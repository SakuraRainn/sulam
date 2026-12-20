//! Section 8 pages travel inside the installer, including on node-only hosts.
use std::{fs, io, path::Path};

use crate::{fsutil, paths::Root};

macro_rules! page {
    ($path:literal) => {
        (
            $path,
            include_bytes!(concat!("../../../../docs/man/", $path)),
        )
    };
}

const PAGES: &[(&str, &[u8])] = &[
    page!("man8/sulam.8"),
    page!("man8/sulam-control.8"),
    page!("man8/sulam-node.8"),
    page!("zh_CN/man8/sulam.8"),
    page!("zh_CN/man8/sulam-control.8"),
    page!("zh_CN/man8/sulam-node.8"),
];

pub fn ensure(root: &Root) -> Result<(), String> {
    let dir = root.path("/usr/local/share/man");
    for &(name, page) in PAGES {
        let path = dir.join(name);
        install(&path, page).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

fn install(path: &Path, page: &[u8]) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {
            let old = fs::read(path)?;
            if old == page || !old.starts_with(b".\\\" Sulam manual (UTF-8)\n") {
                return Ok(());
            }
        }
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fsutil::write_atomic(path, page, 0o644)
}
