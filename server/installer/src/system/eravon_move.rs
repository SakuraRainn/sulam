//! Moves an existing install's Eravon data root to the seller-key helper
//! (docs/design/control.md#seller-key-helper).
//!
//! Installs from before the helper kept the data root in
//! `/var/lib/sulam/control/eravon`, owned by `sulam`, with Eravon's machine
//! mark under `/var/lib/sulam/control/.local` (Eravon keeps it under
//! `$HOME`). The helper runs as `sulam-eravon` with
//! `HOME=/var/lib/sulam/eravon`, so both move there together and change
//! owner. Checked with Eravon v0.1.5 built from its tag: the machine mark is
//! `$HOME/.local/share/ERAVON/.eravon-desk.d/eravon-machine-mark`
//! (crates/eravon-os/src/house.rs `app_data_dir`, machine.rs `of`); after
//! the move, reads and writes work with the new `HOME`, also as another
//! uid; a write with any other `HOME` is refused (`E_STORE_OTHER_MACHINE`),
//! while a read there works and lays a new mark. So nothing may run
//! `eravon` until the move is finished (`seller::seat` checks the mark).
//!
//! [`begin`] runs in [`super::reapply`] before the units are written:
//! - it records in [`paths::ERAVON_MOVE_MARK`] whether the control server
//!   was running, and stops it;
//! - it renames the data root and `.local` into `/var/lib/sulam/eravon`
//!   (same file system: nothing is copied), and gives every file in them to
//!   `sulam-eravon` (group `sulam`);
//! - it points the control config at the new data root and at the helper's
//!   socket.
//!
//! [`finish`] runs after the units are written: it enables the helper and,
//! if the control server was running, starts both again; then it removes
//! the mark. Each part checks what is done already, so a run cut off
//! anywhere is finished by the next one.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::state::Step;
use crate::system::units;

/// What the mark holds when the control server was running.
const WAS_RUNNING: &str = "running\n";

/// Whether an install has an Eravon data root still to move, or a move cut
/// off before it finished.
pub fn pending(ctx: &Ctx) -> bool {
    ctx.root.path(paths::OLD_ERAVON_DATA).exists()
        || ctx.root.path(paths::ERAVON_MOVE_MARK).exists()
}

/// Stops the control server and moves the data root and the machine mark.
/// Does nothing when there is nothing to move.
pub fn begin(ctx: &mut Ctx) -> Result<(), String> {
    if !pending(ctx) {
        return Ok(());
    }
    let root = ctx.root;
    let old = root.path(paths::OLD_ERAVON_DATA);
    let old_local = root.path(paths::OLD_ERAVON_LOCAL);
    let home = root.path(paths::ERAVON_HOME);
    let data = root.path(paths::ERAVON_DATA);
    let local = home.join(".local");
    if ctx.runner.is_dry() {
        sulam_core::outln!(
            "  Eravon data root: would move {} to {} for the seller-key helper.",
            paths::OLD_ERAVON_DATA,
            paths::ERAVON_DATA
        );
        return Ok(());
    }
    // Two data roots: one of them would be lost. A person decides.
    if old.exists() && !empty_or_absent(&data)? {
        return Err(format!(
            "both {} and {} hold an Eravon data root; move one away by hand, then run \
             `sulam install --resume`",
            paths::OLD_ERAVON_DATA,
            paths::ERAVON_DATA
        ));
    }
    if old_local.exists() && local.exists() {
        return Err(format!(
            "both {} and {}/.local exist; move one away by hand, then run \
             `sulam install --resume`",
            paths::OLD_ERAVON_LOCAL,
            paths::ERAVON_HOME
        ));
    }
    let sulam = super::lookup_user(ctx.runner)?
        .ok_or_else(|| format!("the {} user does not exist", super::USER))?;
    let helper = super::lookup_eravon_user(ctx.runner)?
        .ok_or_else(|| format!("the {} user does not exist", super::ERAVON_USER))?;
    let owner = (helper.0, sulam.1);

    let mark = root.path(paths::ERAVON_MOVE_MARK);
    if !mark.exists() {
        let running = ctx
            .runner
            .run("systemctl", &["is-active", "--quiet", units::CONTROL])?
            .success();
        let text = if running { WAS_RUNNING } else { "" };
        fsutil::write_atomic(&mark, text.as_bytes(), 0o600)
            .map_err(|e| format!("{}: {e}", mark.display()))?;
    }
    // Nothing may run `eravon` on the old data root while it moves.
    ctx.runner.run_ok("systemctl", &["stop", units::CONTROL])?;

    fsutil::ensure_dir(&home, 0o700).map_err(|e| format!("{}: {e}", home.display()))?;
    std::os::unix::fs::chown(&home, Some(owner.0), Some(owner.1))
        .map_err(|e| format!("chown {}: {e}", home.display()))?;
    if old.exists() {
        if data.exists() {
            // Empty (checked above): left by a seat made before the move.
            fs::remove_dir(&data).map_err(|e| format!("{}: {e}", data.display()))?;
        }
        fsutil::rename_durable(&old, &data)
            .map_err(|e| format!("moving {} to {}: {e}", old.display(), data.display()))?;
    }
    if old_local.exists() {
        fsutil::rename_durable(&old_local, &local)
            .map_err(|e| format!("moving {} to {}: {e}", old_local.display(), local.display()))?;
    }
    for p in [&data, &local] {
        if p.exists() {
            chown_tree(p, owner).map_err(|e| format!("chown {}: {e}", p.display()))?;
        }
    }
    point_config(ctx)?;
    sulam_core::outln!(
        "  Eravon data root: moved to {} for the seller-key helper.",
        paths::ERAVON_DATA
    );
    Ok(())
}

/// Enables the helper, starts the control server again if it was running,
/// and removes the mark.
pub fn finish(ctx: &mut Ctx) -> Result<(), String> {
    let mark = ctx.root.path(paths::ERAVON_MOVE_MARK);
    if ctx.runner.is_dry() || !mark.exists() {
        return Ok(());
    }
    let was = fs::read_to_string(&mark).map_err(|e| format!("{}: {e}", mark.display()))?;
    // Before step 10 has run, step 10 enables and starts both itself.
    if ctx.state.is_done(Step::Start) {
        ctx.runner.run_ok("systemctl", &["enable", units::ERAVON])?;
        if was == WAS_RUNNING {
            ctx.runner
                .run_ok("systemctl", &["start", units::ERAVON, units::CONTROL])?;
            sulam_core::outln!("  control server: started again, with the seller-key helper.");
        }
    }
    fs::remove_file(&mark).map_err(|e| format!("{}: {e}", mark.display()))?;
    Ok(())
}

/// Sets the control config's `eravon.data` and `eravon.helper_socket`, if
/// the file exists and says otherwise.
fn point_config(ctx: &Ctx) -> Result<(), String> {
    let want = [
        ("data", paths::ERAVON_DATA),
        ("helper_socket", paths::ERAVON_SOCKET),
    ];
    match set_in_config(ctx, "eravon", &want)? {
        Some(true) => {
            sulam_core::outln!(
                "  control config: {} (Eravon through the helper)",
                paths::CONTROL_CONFIG
            );
            Ok(())
        }
        Some(false) => Ok(()),
        None => Err(format!("{}: no `eravon` object", paths::CONTROL_CONFIG)),
    }
}

/// Sets `want` in the control config's object `object`, if the file
/// exists. Answers `None` when there is no file or no such object (null
/// counts as none), else whether it changed the file. The file keeps its
/// mode (0640) and group; everything else in it stays as it was.
pub(super) fn set_in_config(
    ctx: &Ctx,
    object: &str,
    want: &[(&str, &str)],
) -> Result<Option<bool>, String> {
    let path = ctx.root.path(paths::CONTROL_CONFIG);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut v: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let Some(o) = v.get_mut(object).and_then(Value::as_object_mut) else {
        return Ok(None);
    };
    if want
        .iter()
        .all(|(k, w)| o.get(*k).and_then(Value::as_str) == Some(*w))
    {
        return Ok(Some(false));
    }
    for (k, w) in want {
        o.insert((*k).into(), Value::from(*w));
    }
    let mut text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
    text.push('\n');
    let meta = fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    use std::os::unix::fs::MetadataExt;
    fsutil::write_atomic(&path, text.as_bytes(), 0o640)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    std::os::unix::fs::chown(&path, None, Some(meta.gid()))
        .map_err(|e| format!("chown {}: {e}", path.display()))?;
    Ok(Some(true))
}

fn empty_or_absent(dir: &Path) -> Result<bool, String> {
    match fs::read_dir(dir) {
        Ok(mut it) => Ok(it.next().is_none()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(format!("{}: {e}", dir.display())),
    }
}

/// `chown -R` without following links.
fn chown_tree(p: &Path, (uid, gid): (u32, u32)) -> std::io::Result<()> {
    std::os::unix::fs::lchown(p, Some(uid), Some(gid))?;
    if fs::symlink_metadata(p)?.is_dir() {
        for entry in fs::read_dir(p)? {
            chown_tree(&entry?.path(), (uid, gid))?;
        }
    }
    Ok(())
}
