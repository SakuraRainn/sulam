//! Sulam's own programs from local builds: `sulam install --binaries <dir>`
//! (docs/design/installer.md#setup-flow, step 1). Sepolia only.
//!
//! For tests on Sepolia an operator may build Sulam's own programs from
//! source and name the folder, instead of the pinned release. Each file
//! is checked as far as a file with no pin can be (a regular,
//! executable ELF program for this server's architecture), its SHA-256
//! is shown and recorded, and it is marked as a local build in the
//! install state. The Eravon command line, Xray and Hysteria never come
//! from that folder: they are downloaded and checked against their pins
//! as always.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use sulam_core::Network;

use super::fetch::{MAX_SIZE, sha256};
use super::pins::Arch;
use super::{check_elf, sha256_file};
use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::state::{Installed, State};
use crate::system::restart;

/// The version recorded for a local build.
pub const VERSION: &str = "local";

/// Why `--binaries` is refused off Sepolia.
pub const SEPOLIA_ONLY: &str = "--binaries is for Sepolia tests only: a mainnet install takes Sulam only from a pinned release.";

/// Refuses local builds on any network but Sepolia.
pub fn require_sepolia(network: Network) -> Result<(), String> {
    if network == Network::Sepolia {
        Ok(())
    } else {
        Err(SEPOLIA_ONLY.into())
    }
}

/// Refuses a state that records local builds on a network other than
/// Sepolia (an install cannot change its network, but the file might have
/// been edited).
pub fn check_state(state: &State) -> Result<(), String> {
    let local = state.local_builds();
    if local.is_empty() || state.network() == Network::Sepolia {
        return Ok(());
    }
    Err(format!(
        "the install state records local builds of {} on {}. {SEPOLIA_ONLY}",
        local.join(", "),
        state.network().name()
    ))
}

/// The line printed once when local builds are used.
pub fn notice(dir: &Path) -> String {
    format!(
        "Using Sulam programs built from source in {}; they are not a pinned \
         release and are not recorded in Zikaron. Sepolia only.",
        dir.display()
    )
}

/// What is said when `<dir>/<name>` does not exist: what the folder must
/// hold, the programs of the role (`names`) built for `arch`.
fn missing(dir: &Path, name: &str, names: &[&str], arch: Arch) -> String {
    format!(
        "--binaries {} has no {name}. The folder must hold the programs this role needs \
         ({}), built for {}-unknown-linux-musl; see \"Build from source\" in the install guide.",
        dir.display(),
        names.join(", "),
        arch.name()
    )
}

/// Reads `<dir>/<name>` and checks it: a regular file, executable, at most
/// the download size limit, and an ELF program for `arch`. `names` are all
/// the programs the role takes, for the message when the file is missing.
fn read_build(dir: &Path, name: &str, names: &[&str], arch: Arch) -> Result<Vec<u8>, String> {
    let path = dir.join(name);
    let shown = path.display();
    let meta = fs::metadata(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            missing(dir, name, names, arch)
        } else {
            format!("{name}: cannot read {shown}: {e}")
        }
    })?;
    if !meta.is_file() {
        return Err(format!("{name}: {shown} is not a regular file"));
    }
    if meta.permissions().mode() & 0o111 == 0 {
        return Err(format!(
            "{name}: {shown} is not executable (chmod +x it if it is the right build)"
        ));
    }
    if meta.len() > MAX_SIZE {
        return Err(format!("{name}: {shown} is too large"));
    }
    let data = fs::read(&path).map_err(|e| format!("{name}: cannot read {shown}: {e}"))?;
    check_elf(&data, arch).map_err(|e| format!("{name}: {shown}: {e}"))?;
    Ok(data)
}

/// The local builds of a run, read and checked, not yet installed.
pub struct Builds(Vec<(&'static str, Vec<u8>)>);

/// Reads and checks each of `names` from `dir`. Installs nothing. Stops
/// at the first file that does not pass, so a folder with none of them
/// gives one message.
pub fn read_all(dir: &Path, names: &[&'static str], arch: Arch) -> Result<Builds, String> {
    names
        .iter()
        .map(|&n| read_build(dir, n, names, arch).map(|d| (n, d)))
        .collect::<Result<Vec<_>, _>>()
        .map(Builds)
}

/// Installs each of `names` from `dir` into `/opt/sulam/bin` whose hash
/// differs from the one installed. Every file is checked before any is
/// installed. Answers the names installed anew in place of another build.
#[cfg(test)]
pub fn install(
    ctx: &mut Ctx,
    dir: &Path,
    names: &[&'static str],
    arch: Arch,
) -> Result<Vec<String>, String> {
    let builds = read_all(dir, names, arch)?;
    place(ctx, builds)
}

/// Installs each build read by [`read_all`] whose hash differs from the
/// one installed. Answers the names installed anew in place of another
/// build.
pub fn place(ctx: &mut Ctx, Builds(builds): Builds) -> Result<Vec<String>, String> {
    let bin = ctx.root.path(paths::BIN_DIR);
    fsutil::ensure_dir(&bin, 0o755).map_err(|e| format!("{}: {e}", bin.display()))?;
    let mut replaced = Vec::new();
    for (name, data) in builds {
        let hash = sha256(&data);
        let dest = bin.join(name);
        let before = ctx.state.components.get(name).cloned();
        let on_disk = sha256_file(&dest).ok();
        if before
            .as_ref()
            .is_some_and(|i| i.local && i.sha256 == hash && on_disk.as_deref() == Some(&hash))
        {
            sulam_core::outln!("  {name} (local build, SHA-256 {hash}): installed earlier.");
            continue;
        }
        // Recorded before the file is replaced: see system/restart.rs.
        if on_disk.as_ref().is_some_and(|h| *h != hash) {
            restart::note_program(ctx, name)?;
        }
        fsutil::write_atomic(&dest, &data, 0o755)
            .map_err(|e| format!("{}: {e}", dest.display()))?;
        ctx.state.components.insert(
            name.to_string(),
            Installed {
                version: VERSION.into(),
                download_sha256: hash.clone(),
                sha256: hash.clone(),
                local: true,
            },
        );
        ctx.save()?;
        match before {
            Some(old) if old.sha256 != hash || on_disk.as_deref() != Some(&hash) => {
                sulam_core::outln!("  {}", replaced_line(name, &hash, &old, on_disk.as_deref()));
                replaced.push(name.to_string());
            }
            _ => sulam_core::outln!("  {name} (local build, SHA-256 {hash}): installed."),
        }
    }
    Ok(replaced)
}

/// What is said when the build `hash` from `--binaries` replaced `old`,
/// with `on_disk` the hash of the file that was in its place, if any.
fn replaced_line(name: &str, hash: &str, old: &Installed, on_disk: Option<&str>) -> String {
    if old.sha256 != hash {
        return format!(
            "{name}: the local build changed; installed the new one \
             (SHA-256 {hash}, was {} {}).",
            old.version, old.sha256
        );
    }
    // The recorded build is this one, but the file on disk is not it
    // (put back or removed by hand).
    match on_disk {
        Some(was) => format!(
            "{name}: the program on disk (SHA-256 {was}) was not the recorded build; \
             installed the build from --binaries (SHA-256 {hash})."
        ),
        None => format!(
            "{name}: the program was missing from disk; installed the build from \
             --binaries (SHA-256 {hash})."
        ),
    }
}

/// With `--from-release`: the line said when the install state records no
/// local build to replace; `None` when it records some (step 1 then
/// downloads, checks and installs the release's programs in their place).
pub fn from_release_line(state: &State) -> Option<&'static str> {
    state
        .local_builds()
        .is_empty()
        .then_some("No local builds to replace.")
}

/// Without `--binaries`: Sulam's own programs of `names` that an earlier
/// run installed from local builds are kept, not downloaded, once their
/// files are checked against the hashes recorded. Answers their names.
pub fn kept(ctx: &Ctx, names: &[&'static str]) -> Result<Vec<&'static str>, String> {
    let bin = ctx.root.path(paths::BIN_DIR);
    let mut kept = Vec::new();
    for &name in names {
        let Some(i) = ctx.state.components.get(name).filter(|i| i.local) else {
            continue;
        };
        let dest = bin.join(name);
        if !sha256_file(&dest).is_ok_and(|h| h == i.sha256) {
            return Err(format!(
                "{name}: the local build at {} is missing or no longer the one \
                 installed; pass --binaries <dir> to install it again",
                dest.display()
            ));
        }
        kept.push(name);
    }
    if !kept.is_empty() {
        sulam_core::outln!("  {}", kept_line(&kept));
    }
    Ok(kept)
}

/// The line said when local builds are kept.
fn kept_line(kept: &[&str]) -> String {
    format!(
        "Kept local builds of {}; pass --binaries <dir> to update them, or \
         --from-release to go back to the release.",
        kept.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(sha256: &str) -> Installed {
        Installed {
            version: VERSION.into(),
            download_sha256: sha256.into(),
            sha256: sha256.into(),
            local: true,
        }
    }

    #[test]
    fn the_kept_line_names_both_ways_out() {
        assert_eq!(
            kept_line(&["sulam-control", "sulam-node"]),
            "Kept local builds of sulam-control, sulam-node; pass --binaries <dir> to update \
             them, or --from-release to go back to the release."
        );
    }

    #[test]
    fn the_replaced_line_names_what_was_on_disk() {
        let (x, y) = ("x".repeat(64), "y".repeat(64));
        // The record names the new build, but the file was another.
        assert_eq!(
            replaced_line("sulam-node", &x, &installed(&x), Some(&y)),
            format!(
                "sulam-node: the program on disk (SHA-256 {y}) was not the recorded build; \
                 installed the build from --binaries (SHA-256 {x})."
            )
        );
        assert_eq!(
            replaced_line("sulam-node", &x, &installed(&x), None),
            format!(
                "sulam-node: the program was missing from disk; installed the build from \
                 --binaries (SHA-256 {x})."
            )
        );
        // A real change of build.
        assert_eq!(
            replaced_line("sulam-node", &x, &installed(&y), Some(&y)),
            format!(
                "sulam-node: the local build changed; installed the new one \
                 (SHA-256 {x}, was local {y})."
            )
        );
    }
}
