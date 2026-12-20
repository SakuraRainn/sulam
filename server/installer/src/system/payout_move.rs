//! Gives an existing install's payout its own user and folder (Finding 9
//! of the 2026-12-18 review; docs/design/split.md, "Payout").
//!
//! Installs from before ran `sulam-payout.service` as `sulam`, with its
//! lock and status files in the control server's state directory. Now it
//! runs as `sulam-payout` with its own folder, `/var/lib/sulam/payout`
//! (0750, group `sulam`, so `sulam-control queue` reads the status). Before
//! the new unit is written, [`run`]:
//! - stops if a payout is running (a run must not lose its status);
//! - makes the folder, and moves the status file into it (0640): it says
//!   whether withdrawals are still due;
//! - deletes the old lock file;
//! - sets `payout.dir` in the control config.
//!
//! Every part checks what is done already, so a run cut off is finished by
//! the next one. Before step 6 there is no payout in the config and
//! nothing to do: step 10 writes `payout.dir` itself.

use std::fs;

use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::system::units;

/// The control server's file names (server/control/src/payout.rs).
const STATUS_FILE: &str = "payout.status";
const LOCK_FILE: &str = "payout.lock";

pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    let root = ctx.root;
    let old_status = root.path(paths::VAR_CONTROL).join(STATUS_FILE);
    let has_payout = config_payout_dir(ctx)?;
    let Some(dir_now) = has_payout else {
        return Ok(());
    };
    if dir_now.as_deref() == Some(paths::PAYOUT_DIR) && !old_status.exists() {
        return Ok(());
    }
    if ctx.runner.is_dry() {
        sulam_core::outln!(
            "  payout: would give it its own folder, {}",
            paths::PAYOUT_DIR
        );
        return Ok(());
    }
    if ctx
        .runner
        .run("systemctl", &["is-active", "--quiet", units::PAYOUT])?
        .success()
    {
        return Err(format!(
            "the daily payout is running; run `sulam install --resume` again when \
             `systemctl status {}` shows it finished",
            units::PAYOUT
        ));
    }
    let sulam = super::lookup_user(ctx.runner)?
        .ok_or_else(|| format!("the {} user does not exist", super::USER))?;
    let payout = super::lookup_named(ctx.runner, super::PAYOUT_USER)?
        .ok_or_else(|| format!("the {} user does not exist", super::PAYOUT_USER))?;
    let owner = (payout.0, sulam.1);
    let dir = root.path(paths::PAYOUT_DIR);
    fsutil::ensure_dir(&dir, 0o750).map_err(|e| format!("{}: {e}", dir.display()))?;
    fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o750))
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    std::os::unix::fs::chown(&dir, Some(owner.0), Some(owner.1))
        .map_err(|e| format!("chown {}: {e}", dir.display()))?;
    let status = dir.join(STATUS_FILE);
    if old_status.exists() {
        if !status.exists() {
            fsutil::rename_durable(&old_status, &status).map_err(|e| {
                format!(
                    "moving {} to {}: {e}",
                    old_status.display(),
                    status.display()
                )
            })?;
        } else {
            // A payout already ran in the new folder: its status is newer.
            fs::remove_file(&old_status).map_err(|e| format!("{}: {e}", old_status.display()))?;
        }
    }
    if status.exists() {
        std::os::unix::fs::chown(&status, Some(owner.0), Some(owner.1))
            .map_err(|e| format!("chown {}: {e}", status.display()))?;
        fs::set_permissions(&status, std::os::unix::fs::PermissionsExt::from_mode(0o640))
            .map_err(|e| format!("{}: {e}", status.display()))?;
    }
    let lock = root.path(paths::VAR_CONTROL).join(LOCK_FILE);
    match fs::remove_file(&lock) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", lock.display())),
    }
    super::eravon_move::set_in_config(ctx, "payout", &[("dir", paths::PAYOUT_DIR)])?;
    sulam_core::outln!(
        "  payout: runs as {} with its own folder, {}.",
        super::PAYOUT_USER,
        paths::PAYOUT_DIR
    );
    Ok(())
}

/// `Some(dir)` when the control config has a payout (`dir` its
/// `payout.dir`), `None` when it has none or there is no config yet.
fn config_payout_dir(ctx: &Ctx) -> Result<Option<Option<String>>, String> {
    let path = ctx.root.path(paths::CONTROL_CONFIG);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let v: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(v.get("payout").filter(|p| p.is_object()).map(|p| {
        p.get("dir")
            .and_then(serde_json::Value::as_str)
            .map(String::from)
    }))
}
