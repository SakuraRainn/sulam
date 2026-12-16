//! Sulam's own programs from local builds: `sulam install --binaries <dir>`
//! (docs/design/installer.md#setup-flow, step 1). Sepolia only.
//!
//! No Sulam release is pinned yet, so step 1 cannot download Sulam's own
//! programs. For tests on Sepolia an operator may build them from source
//! and name the folder. Each file is checked as far as a file with no pin
//! can be (a regular, executable ELF program for this server's
//! architecture), its SHA-256 is shown and recorded, and it is marked as a
//! local build in the install state. The Eravon command line, Xray and
//! Hysteria never come from that folder: they are downloaded and checked
//! against their pins as always.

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
use crate::state::{Installed, State, Step};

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

/// Reads `<dir>/<name>` and checks it: a regular file, executable, at most
/// the download size limit, and an ELF program for `arch`.
fn read_build(dir: &Path, name: &str, arch: Arch) -> Result<Vec<u8>, String> {
    let path = dir.join(name);
    let shown = path.display();
    let meta = fs::metadata(&path).map_err(|e| format!("{name}: cannot read {shown}: {e}"))?;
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

/// Installs each of `names` from `dir` into `/opt/sulam/bin` whose hash
/// differs from the one installed. Every file is checked before any is
/// installed. Answers the names installed anew in place of another build.
pub fn install(
    ctx: &mut Ctx,
    dir: &Path,
    names: &[&str],
    arch: Arch,
) -> Result<Vec<String>, String> {
    let builds = names
        .iter()
        .map(|&n| read_build(dir, n, arch).map(|d| (n, d)))
        .collect::<Result<Vec<_>, _>>()?;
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
            println!("  {name} (local build, SHA-256 {hash}): installed earlier.");
            continue;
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
                println!(
                    "  {name}: the local build changed; installed the new one \
                     (SHA-256 {hash}, was {} {}).",
                    old.version, old.sha256
                );
                replaced.push(name.to_string());
            }
            _ => println!("  {name} (local build, SHA-256 {hash}): installed."),
        }
    }
    Ok(replaced)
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
        println!(
            "  Kept local builds of {}; pass --binaries <dir> to update.",
            kept.join(", ")
        );
    }
    Ok(kept)
}

/// On a run after step 1 is done: with `--binaries`, installs Sulam's own
/// programs again where the files changed, and says what to restart;
/// without, says that the local builds are kept. Step 1 itself does both
/// when it runs.
pub fn refresh(ctx: &mut Ctx, arch: Arch) -> Result<(), String> {
    if !ctx.state.is_done(Step::Download) {
        return Ok(());
    }
    let names = super::pins::own_programs(ctx.state.role());
    let Some(dir) = ctx.binaries.clone() else {
        let local = ctx.state.local_builds();
        if !local.is_empty() {
            println!(
                "Kept local builds of {}; pass --binaries <dir> to update.",
                local.join(", ")
            );
        }
        return Ok(());
    };
    require_sepolia(ctx.state.network())?;
    println!("{}", notice(&dir));
    let replaced = install(ctx, &dir, &names, arch)?;
    let step_10_runs =
        !ctx.state.is_done(Step::Start) && Step::for_role(ctx.state.role()).contains(&Step::Start);
    for name in replaced {
        if !ctx.state.is_done(Step::System) {
            continue;
        }
        if name == "sulam-control" && step_10_runs {
            println!("  sulam-control: step 10 restarts it in this run.");
        } else {
            // The installer restarts a service for a changed unit or
            // config, not yet for a changed program.
            println!("  {name}: restart it to run the new build: systemctl restart {name}.service");
        }
    }
    Ok(())
}
