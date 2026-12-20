//! Step 2 of the setup flow: system (docs/design/installer.md, "Setup flow").
//!
//! Creates the `sulam` system user, writes Sulam's nftables script and
//! systemd units, links the operator's commands into `/usr/local/bin`
//! ([`links`]), and loads Sulam's own firewall table through
//! `sulam-firewall.service`. Each part checks what is already there, so the
//! step can run again after a failure. The other services are only written
//! here; step 10 starts them.
//!
//! For a node, step 2 also creates `/etc/sulam/node` (0700, owned by `sulam`),
//! which the node unit needs to exist for its `ReadWritePaths=`. Joining is
//! step 10 (`crate::service`): it runs, as the `sulam` user (sulam-node does
//! not change the owner of what it writes),
//! `/opt/sulam/bin/sulam-node join --host <node domain> <site options> -`
//! with the join token on stdin (never on the command line, where `ps` would
//! show it), then enables and starts `sulam-node.service`.

mod eravon_move;
mod links;
mod manuals;
pub(crate) mod nft;
mod payout_move;
mod reapply;
pub mod restart;
pub mod units;

pub use reapply::reapply;

use crate::fsutil;
use crate::install::Ctx;
use crate::paths::{self, Root};
use crate::preflight::{NFT_PATHS, Role};
use crate::runner::Runner;

/// The system user every Sulam service runs as.
pub const USER: &str = sulam_core::SERVICE_USER;

/// The seller-key helper's user (`sulam-eravon.service`): it alone owns
/// the Eravon data root and gets the vault passcode. Its primary group is
/// `sulam`'s, so it reads control.json and shares its socket with the
/// control server; its own files are 0600/0700.
pub const ERAVON_USER: &str = "sulam-eravon";

/// The user `sulam-payout.service` runs as (Finding 9 of the 2026-12-18
/// review): not `sulam`, so the internet-facing server cannot read the
/// payout key's credential or trace the payout.
pub const PAYOUT_USER: &str = "sulam-payout";

/// Where distros put `nologin`.
const NOLOGIN_PATHS: &[&str] = &["/usr/sbin/nologin", "/sbin/nologin", "/usr/bin/nologin"];

pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    let role = ctx.state.role();
    let root = ctx.root;
    let nft = nft_path(root, ctx.runner.is_dry())?;

    if matches!(role, Role::All | Role::Node) {
        // The node's own site: on mainnet a domain and a site are needed;
        // stop here, before anything is set up, if they are missing. The
        // shop's domain is compared at step 10.
        crate::nodesite::check_early(&ctx.config.node, ctx.state.network())?;
    }
    ensure_user(ctx.runner, root, true)?;
    if matches!(role, Role::All | Role::Control) {
        ensure_eravon_user(ctx.runner, root, true)?;
        ensure_payout_user(ctx.runner, root, true)?;
    }
    if matches!(role, Role::All | Role::Node) {
        // Before the script is checked: nft looks the group up by name.
        ensure_node_group(ctx.runner, true)?;
    }

    let etc = root.path(paths::ETC);
    fsutil::ensure_dir(&etc, 0o755).map_err(|e| format!("{}: {e}", etc.display()))?;
    write(
        root,
        paths::FIREWALL_SCRIPT,
        &nft::script(
            role,
            &ctx.config.limits,
            crate::nodesite::upstream(&ctx.config.node),
            nft::Listen::of(&ctx.config),
        ),
    )?;
    if matches!(role, Role::All | Role::Node) {
        ensure_node_dir(ctx.runner, root)?;
    }
    ctx.runner
        .run_ok(nft, &["-c", "-f", paths::FIREWALL_SCRIPT])?;

    let mut written = Vec::new();
    for (name, text) in role_units(role, nft) {
        write_unit(root, name, &text)?;
        written.push(name);
    }
    sulam_core::outln!("  units: {}", written.join(", "));
    links::ensure(root, role)?;
    manuals::ensure(root)?;
    let linked = links::commands(role);
    if !linked.is_empty() {
        sulam_core::outln!("  commands: {} in {}.", linked.join(", "), paths::LINK_DIR);
    }

    let r = &mut *ctx.runner;
    r.run_ok("systemctl", &["daemon-reload"])?;
    r.run_ok("systemctl", &["enable", units::FIREWALL])?;
    // restart, not start: a second run loads a changed script.
    r.run_ok("systemctl", &["restart", units::FIREWALL])?;
    r.run_ok(nft, &["list", "table", "inet", "sulam"])?;
    sulam_core::outln!(
        "  firewall: table {} loaded (ports for role {}, outbound port 25 blocked, no port forwarding).",
        nft::TABLE,
        role.name()
    );
    Ok(())
}

/// `/etc/sulam/node`, 0700 and owned by `sulam`, so sulam-node can renew its
/// key and certificates there; and the shared ACME challenge folder
/// ([`paths::ACME_CHALLENGE`]), 0755 and owned by `sulam`, which sulam-node
/// reads (and, with `[node] site_target`, writes) and another web server may
/// serve. The user is created just before this.
fn ensure_node_dir(r: &mut dyn Runner, root: &Root) -> Result<(), String> {
    let owner = lookup_user(r)?;
    if owner.is_none() && !r.is_dry() {
        return Err(format!("the {USER} user does not exist"));
    }
    for (abs, mode) in [(paths::ETC_NODE, 0o700), (paths::ACME_CHALLENGE, 0o755)] {
        let dir = root.path(abs);
        fsutil::ensure_dir(&dir, mode).map_err(|e| format!("{}: {e}", dir.display()))?;
        if let Some((uid, gid)) = owner {
            std::os::unix::fs::chown(&dir, Some(uid), Some(gid))
                .map_err(|e| format!("chown {}: {e}", dir.display()))?;
        }
    }
    Ok(())
}

/// Where nft is; in a dry run, where it usually is.
fn nft_path(root: &Root, dry: bool) -> Result<&'static str, String> {
    find(root, NFT_PATHS)
        .or(dry.then_some(NFT_PATHS[0]))
        .ok_or_else(|| {
            "nft not found; install the nftables package (e.g. `apt install nftables`), \
             then run `sulam install --resume`"
                .to_string()
        })
}

/// The units step 2 writes for `role`, by name, the firewall's first.
fn role_units(role: Role, nft: &str) -> Vec<(&'static str, String)> {
    let mut v = vec![(units::FIREWALL, units::firewall(nft))];
    if matches!(role, Role::All | Role::Control) {
        v.extend([
            (units::ERAVON, units::eravon()),
            (units::CONTROL, units::control()),
            (units::SANCTIONS, units::sanctions()),
            (units::SANCTIONS_TIMER, units::sanctions_timer()),
            (units::PAYOUT, units::payout()),
            (units::PAYOUT_TIMER, units::payout_timer()),
        ]);
    }
    if matches!(role, Role::All | Role::Node) {
        v.push((units::NODE, units::node()));
    }
    v
}

/// Creates the `sulam` system user (no login shell, no home) unless it
/// exists. It says when it creates it; `loud` also when it exists.
fn ensure_user(r: &mut dyn Runner, root: &Root, loud: bool) -> Result<(), String> {
    if let Some((uid, _)) = lookup_user(r)? {
        if loud {
            sulam_core::outln!("  user {USER}: exists (uid {uid}).");
        }
        return Ok(());
    }
    let shell = find(root, NOLOGIN_PATHS).unwrap_or("/bin/false");
    r.run_ok(
        "useradd",
        &[
            "--system",
            "--user-group",
            "--no-create-home",
            "--home-dir",
            "/nonexistent",
            "--shell",
            shell,
            "--comment",
            "Sulam",
            USER,
        ],
    )?;
    sulam_core::outln!("  user {USER}: created.");
    Ok(())
}

/// Creates the seller-key helper's system user ([`ERAVON_USER`]: no login
/// shell, no home, primary group `sulam`) unless it exists. The `sulam`
/// user must exist first.
pub(crate) fn ensure_eravon_user(
    r: &mut dyn Runner,
    root: &Root,
    loud: bool,
) -> Result<(), String> {
    ensure_side_user(r, root, loud, ERAVON_USER, "Sulam seller-key helper")
}

/// Creates the payout's system user ([`PAYOUT_USER`]), like
/// [`ensure_eravon_user`]: the `sulam` user cannot read its credential or
/// trace it.
pub(crate) fn ensure_payout_user(
    r: &mut dyn Runner,
    root: &Root,
    loud: bool,
) -> Result<(), String> {
    ensure_side_user(r, root, loud, PAYOUT_USER, "Sulam split payout")
}

/// A system user of its own for one unit: no login shell, no home, primary
/// group `sulam` (to read the control config), unless it exists.
fn ensure_side_user(
    r: &mut dyn Runner,
    root: &Root,
    loud: bool,
    name: &str,
    comment: &str,
) -> Result<(), String> {
    if let Some((uid, _)) = lookup_named(r, name)? {
        if loud {
            sulam_core::outln!("  user {name}: exists (uid {uid}).");
        }
        return Ok(());
    }
    let shell = find(root, NOLOGIN_PATHS).unwrap_or("/bin/false");
    r.run_ok(
        "useradd",
        &[
            "--system",
            "--gid",
            USER,
            "--no-create-home",
            "--home-dir",
            "/nonexistent",
            "--shell",
            shell,
            "--comment",
            comment,
            name,
        ],
    )?;
    sulam_core::outln!("  user {name}: created.");
    Ok(())
}

/// The helper's uid and gid, or `None` if there is none (or the commands
/// are only printed).
pub fn lookup_eravon_user(r: &mut dyn Runner) -> Result<Option<(u32, u32)>, String> {
    lookup_named(r, ERAVON_USER)
}

/// Creates the system group sulam-node.service runs as
/// ([`nft::NODE_GROUP`]) unless it exists. It has no members: only the
/// unit's `Group=` puts sulam-node, Xray and Hysteria in it. It says when it
/// creates it; `loud` also when it exists.
fn ensure_node_group(r: &mut dyn Runner, loud: bool) -> Result<(), String> {
    let group = nft::NODE_GROUP;
    if !r.is_dry() {
        let out = r.run("getent", &["group", group])?;
        match out.code {
            Some(0) => {
                if loud {
                    sulam_core::outln!("  group {group}: exists.");
                }
                return Ok(());
            }
            // getent(1): 2 means the key was not found.
            Some(2) => {}
            _ => {
                return Err(format!(
                    "`getent group {group}` failed: {}",
                    out.stderr.trim()
                ));
            }
        }
    }
    r.run_ok("groupadd", &["--system", group])?;
    sulam_core::outln!("  group {group}: created.");
    Ok(())
}

/// The uid and gid of the `sulam` user, or `None` if there is none (or the
/// commands are only printed).
pub fn lookup_user(r: &mut dyn Runner) -> Result<Option<(u32, u32)>, String> {
    lookup_named(r, USER)
}

pub(super) fn lookup_named(r: &mut dyn Runner, name: &str) -> Result<Option<(u32, u32)>, String> {
    if r.is_dry() {
        return Ok(None);
    }
    let out = r.run("getent", &["passwd", name])?;
    match out.code {
        Some(0) => parse_passwd_of(&out.stdout, name)
            .map(Some)
            .ok_or_else(|| format!("unexpected `getent passwd {name}` output")),
        // getent(1): 2 means the key was not found.
        Some(2) => Ok(None),
        _ => Err(format!(
            "`getent passwd {name}` failed: {}",
            out.stderr.trim()
        )),
    }
}

/// uid and gid of `sulam` from a passwd(5) line.
#[cfg(test)]
fn parse_passwd(line: &str) -> Option<(u32, u32)> {
    parse_passwd_of(line, USER)
}

/// uid and gid from a passwd(5) line of `name`: `name:x:uid:gid:gecos:home:shell`.
fn parse_passwd_of(line: &str, name: &str) -> Option<(u32, u32)> {
    let f: Vec<&str> = line.lines().next()?.split(':').collect();
    if f.len() != 7 || f[0] != name {
        return None;
    }
    Some((f[2].parse().ok()?, f[3].parse().ok()?))
}

fn find(root: &Root, candidates: &[&'static str]) -> Option<&'static str> {
    candidates.iter().copied().find(|p| root.path(p).exists())
}

fn write(root: &Root, abs: &str, text: &str) -> Result<(), String> {
    let path = root.path(abs);
    fsutil::write_atomic(&path, text.as_bytes(), 0o644)
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn write_unit(root: &Root, name: &str, text: &str) -> Result<(), String> {
    write(root, &format!("{}/{name}", paths::UNIT_DIR), text)
}

/// The control server, and the daily sanctions-list fetch and split
/// payout with their timers.
fn write_control_units(root: &Root) -> Result<(), String> {
    write_unit(root, units::ERAVON, &units::eravon())?;
    write_unit(root, units::CONTROL, &units::control())?;
    write_unit(root, units::SANCTIONS, &units::sanctions())?;
    write_unit(root, units::SANCTIONS_TIMER, &units::sanctions_timer())?;
    write_unit(root, units::PAYOUT, &units::payout())?;
    write_unit(root, units::PAYOUT_TIMER, &units::payout_timer())
}

/// Writes the role's service units again and reloads systemd, so a unit
/// changed by a newer installer is in force before step 10 starts it.
pub fn refresh_units(ctx: &mut Ctx) -> Result<(), String> {
    let role = ctx.state.role();
    if matches!(role, Role::All | Role::Control) {
        write_control_units(ctx.root)?;
    }
    if matches!(role, Role::All | Role::Node) {
        write_unit(ctx.root, units::NODE, &units::node())?;
    }
    ctx.runner.run_ok("systemctl", &["daemon-reload"])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::{TestDir, mode_of};
    use crate::runner::{Output, Script};
    use crate::state::State;
    use std::fs;
    use sulam_core::Network;

    pub(super) fn fake_nft(t: &TestDir) {
        let p = t.root().path("/usr/sbin/nft");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, b"").unwrap();
        let p = t.root().path("/usr/sbin/nologin");
        fs::write(&p, b"").unwrap();
    }

    /// A passwd line for `sulam` with the uid and gid running the tests
    /// (`/proc/self` belongs to them), so chown works without root.
    pub(super) fn me_passwd() -> String {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata("/proc/self").unwrap();
        format!(
            "sulam:x:{}:{}::/nonexistent:/usr/sbin/nologin\n",
            m.uid(),
            m.gid()
        )
    }

    fn run_step(t: &TestDir, role: Role, runner: &mut Script) -> Result<(), String> {
        let root = t.root();
        let mut ctx = Ctx::for_test(&root, State::new(role, Network::Sepolia, None), runner);
        run(&mut ctx)
    }

    #[test]
    fn creates_the_user_writes_units_and_loads_only_our_table() {
        let t = TestDir::new("system-all");
        fake_nft(&t);
        // No user at first; useradd creates it.
        let mut created = false;
        let mut helper = false;
        let mut r = Script::new(move |cmd| match cmd {
            "getent passwd sulam" if created => Output::code(0, &me_passwd()),
            "getent passwd sulam-eravon" if helper => {
                Output::code(0, &crate::seller::testing::me_eravon_passwd())
            }
            "getent passwd sulam" | "getent passwd sulam-eravon" | "getent passwd sulam-payout" => {
                Output::code(2, "")
            }
            "getent group sulam-node" => Output::code(2, ""),
            c => {
                helper |= c.starts_with("useradd") && c.ends_with("sulam-eravon");
                created |= c.starts_with("useradd");
                Output::code(0, "")
            }
        });
        run_step(&t, Role::All, &mut r).unwrap();
        assert_eq!(
            r.calls,
            [
                "getent passwd sulam",
                "useradd --system --user-group --no-create-home --home-dir /nonexistent \
                 --shell /usr/sbin/nologin --comment Sulam sulam",
                "getent passwd sulam-eravon",
                "useradd --system --gid sulam --no-create-home --home-dir /nonexistent \
                 --shell /usr/sbin/nologin --comment Sulam seller-key helper sulam-eravon",
                "getent passwd sulam-payout",
                "useradd --system --gid sulam --no-create-home --home-dir /nonexistent \
                 --shell /usr/sbin/nologin --comment Sulam split payout sulam-payout",
                "getent group sulam-node",
                "groupadd --system sulam-node",
                "getent passwd sulam",
                "/usr/sbin/nft -c -f /etc/sulam/firewall.nft",
                "systemctl daemon-reload",
                "systemctl enable sulam-firewall.service",
                "systemctl restart sulam-firewall.service",
                "/usr/sbin/nft list table inet sulam",
            ]
        );
        // No command touches another table or the whole ruleset.
        for c in &r.calls {
            assert!(!c.contains("flush") && !c.contains("ruleset"), "{c}");
        }

        let root = t.root();
        let script = fs::read_to_string(root.path("/etc/sulam/firewall.nft")).unwrap();
        assert_eq!(
            script,
            nft::script(
                Role::All,
                &Default::default(),
                crate::nodesite::upstream(&Default::default()),
                nft::Listen::default()
            )
        );
        for unit in [
            "sulam-firewall.service",
            "sulam-control.service",
            "sulam-node.service",
            "sulam-sanctions.service",
            "sulam-sanctions.timer",
        ] {
            let p = root.path(&format!("/etc/systemd/system/{unit}"));
            assert_eq!(mode_of(&p).unwrap(), 0o644, "{unit}");
        }
        // The distro's firewall config is left alone.
        assert!(!root.path("/etc/nftables.conf").exists());
    }

    #[test]
    fn an_existing_user_is_kept_and_a_node_gets_no_control_unit() {
        let t = TestDir::new("system-node");
        fake_nft(&t);
        let mut r = Script::new(|cmd| match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.starts_with("getent passwd sulam-") => {
                Output::code(0, &crate::seller::testing::me_passwd_of(c))
            }
            _ => Output::code(0, ""),
        });
        run_step(&t, Role::Node, &mut r).unwrap();
        assert!(!r.calls.iter().any(|c| c.starts_with("useradd")));
        let root = t.root();
        assert!(root.path("/etc/systemd/system/sulam-node.service").exists());
        for unit in ["sulam-control.service", "sulam-sanctions.timer"] {
            assert!(!root.path(&format!("/etc/systemd/system/{unit}")).exists());
        }
    }

    #[test]
    fn a_bad_script_stops_before_anything_is_loaded() {
        let t = TestDir::new("system-badscript");
        fake_nft(&t);
        let mut r = Script::new(|cmd| match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.starts_with("getent passwd sulam-") => {
                Output::code(0, &crate::seller::testing::me_passwd_of(c))
            }
            c if c.contains("nft -c") => Output {
                code: Some(1),
                stdout: String::new(),
                stderr: "Error: syntax error".into(),
            },
            _ => Output::code(0, ""),
        });
        let e = run_step(&t, Role::All, &mut r).unwrap_err();
        assert!(e.contains("syntax error"), "{e}");
        assert!(!r.calls.iter().any(|c| c.starts_with("systemctl")));
    }

    #[test]
    fn running_again_gives_the_same_files() {
        let t = TestDir::new("system-again");
        fake_nft(&t);
        let mut r = Script::ok();
        // getent answers 0 with no output: that is malformed, not "no user".
        assert!(run_step(&t, Role::All, &mut r).is_err());

        let answer = |cmd: &str| match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.starts_with("getent passwd sulam-") => {
                Output::code(0, &crate::seller::testing::me_passwd_of(c))
            }
            _ => Output::code(0, ""),
        };
        run_step(&t, Role::All, &mut Script::new(answer)).unwrap();
        let root = t.root();
        let units = [
            "sulam-node.service",
            "sulam-sanctions.service",
            "sulam-sanctions.timer",
        ];
        let read =
            || units.map(|u| fs::read(root.path(&format!("/etc/systemd/system/{u}"))).unwrap());
        let before = read();
        run_step(&t, Role::All, &mut Script::new(answer)).unwrap();
        assert_eq!(before, read());
    }

    #[test]
    fn a_node_gets_its_private_config_directory() {
        use std::os::unix::fs::MetadataExt;
        for role in [Role::Node, Role::All] {
            let t = TestDir::new("system-etc-node");
            fake_nft(&t);
            let mut r = Script::new(|cmd| match cmd {
                "getent passwd sulam" => Output::code(0, &me_passwd()),
                c if c.starts_with("getent passwd sulam-") => {
                    Output::code(0, &crate::seller::testing::me_passwd_of(c))
                }
                _ => Output::code(0, ""),
            });
            run_step(&t, role, &mut r).unwrap();
            let dir = t.root().path(paths::ETC_NODE);
            assert_eq!(mode_of(&dir).unwrap(), 0o700, "{role:?}");
            let me = fs::metadata("/proc/self").unwrap();
            let m = fs::metadata(&dir).unwrap();
            assert_eq!((m.uid(), m.gid()), (me.uid(), me.gid()), "{role:?}");
            // Running again keeps it.
            run_step(
                &t,
                role,
                &mut Script::new(|cmd| match cmd {
                    "getent passwd sulam" => Output::code(0, &me_passwd()),
                    c if c.starts_with("getent passwd sulam-") => {
                        Output::code(0, &crate::seller::testing::me_passwd_of(c))
                    }
                    _ => Output::code(0, ""),
                }),
            )
            .unwrap();
            assert_eq!(mode_of(&dir).unwrap(), 0o700);
        }
        let t = TestDir::new("system-etc-control");
        fake_nft(&t);
        let mut r = Script::new(|cmd| match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.starts_with("getent passwd sulam-") => {
                Output::code(0, &crate::seller::testing::me_passwd_of(c))
            }
            _ => Output::code(0, ""),
        });
        run_step(&t, Role::Control, &mut r).unwrap();
        assert!(!t.root().path(paths::ETC_NODE).exists());
    }

    #[test]
    fn the_node_group_is_made_once_and_only_for_a_node() {
        // It exists: kept, and created before nft checks the script that
        // names it.
        for role in [Role::Node, Role::All] {
            let t = TestDir::new("system-group");
            fake_nft(&t);
            let mut r = Script::new(|cmd| match cmd {
                "getent passwd sulam" => Output::code(0, &me_passwd()),
                c if c.starts_with("getent passwd sulam-") => {
                    Output::code(0, &crate::seller::testing::me_passwd_of(c))
                }
                _ => Output::code(0, ""),
            });
            run_step(&t, role, &mut r).unwrap();
            assert!(
                !r.calls.iter().any(|c| c.starts_with("groupadd")),
                "{role:?}"
            );
            let pos = |s: &str| r.calls.iter().position(|c| c == s).unwrap();
            assert!(
                pos("getent group sulam-node") < pos("/usr/sbin/nft -c -f /etc/sulam/firewall.nft")
            );
        }
        // A control server gets no such group.
        let t = TestDir::new("system-group-control");
        fake_nft(&t);
        let mut r = Script::new(|cmd| match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.starts_with("getent passwd sulam-") => {
                Output::code(0, &crate::seller::testing::me_passwd_of(c))
            }
            _ => Output::code(0, ""),
        });
        run_step(&t, Role::Control, &mut r).unwrap();
        assert!(
            !r.calls.iter().any(|c| c.contains("sulam-node")),
            "{:?}",
            r.calls
        );
        // getent failing for another reason stops the step.
        let t = TestDir::new("system-group-err");
        fake_nft(&t);
        let mut r = Script::new(|cmd| match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.starts_with("getent passwd sulam-") => {
                Output::code(0, &crate::seller::testing::me_passwd_of(c))
            }
            "getent group sulam-node" => Output::code(1, ""),
            _ => Output::code(0, ""),
        });
        let e = run_step(&t, Role::Node, &mut r).unwrap_err();
        assert!(e.contains("getent group sulam-node"), "{e}");
        assert!(!r.calls.iter().any(|c| c.contains("nft")));
    }

    #[test]
    fn the_operators_commands_are_linked_for_the_role() {
        let answer = |cmd: &str| match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.starts_with("getent passwd sulam-") => {
                Output::code(0, &crate::seller::testing::me_passwd_of(c))
            }
            _ => Output::code(0, ""),
        };
        for (role, linked) in [
            (Role::All, true),
            (Role::Control, true),
            (Role::Node, false),
        ] {
            let t = TestDir::new("system-links");
            fake_nft(&t);
            run_step(&t, role, &mut Script::new(answer)).unwrap();
            let at = t.root().path("/usr/local/bin/sulam-control");
            if linked {
                assert_eq!(
                    fs::read_link(&at).unwrap(),
                    std::path::Path::new("/opt/sulam/bin/sulam-control"),
                    "{role:?}"
                );
            } else {
                assert!(fs::symlink_metadata(&at).is_err(), "{role:?}");
            }
            for name in ["sulam-node", "sulam", "eravon", "xray", "hysteria"] {
                let p = t.root().path(&format!("/usr/local/bin/{name}"));
                assert!(fs::symlink_metadata(&p).is_err(), "{role:?} {name}");
            }
            // Running again keeps the link.
            run_step(&t, role, &mut Script::new(answer)).unwrap();
        }
    }

    #[test]
    fn a_file_of_the_operators_at_a_link_stops_the_step() {
        let t = TestDir::new("system-links-foreign");
        fake_nft(&t);
        let at = t.root().path("/usr/local/bin/sulam-control");
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(&at, b"mine").unwrap();
        let mut r = Script::new(|cmd| match cmd {
            "getent passwd sulam" => Output::code(0, &me_passwd()),
            c if c.starts_with("getent passwd sulam-") => {
                Output::code(0, &crate::seller::testing::me_passwd_of(c))
            }
            _ => Output::code(0, ""),
        });
        let e = run_step(&t, Role::Control, &mut r).unwrap_err();
        assert!(e.contains("is not Sulam's link"), "{e}");
        assert_eq!(fs::read(&at).unwrap(), b"mine");
        // Stopped before the firewall was loaded.
        assert!(!r.calls.iter().any(|c| c.starts_with("systemctl")));
    }

    #[test]
    fn missing_nft_is_a_clear_error() {
        let t = TestDir::new("system-nonft");
        let e = run_step(&t, Role::Node, &mut Script::ok()).unwrap_err();
        assert!(e.contains("install the nftables package"), "{e}");
    }

    #[test]
    fn passwd_lines() {
        assert_eq!(
            parse_passwd("sulam:x:998:997:Sulam:/nonexistent:/usr/sbin/nologin\n"),
            Some((998, 997))
        );
        assert_eq!(parse_passwd("root:x:0:0:root:/root:/bin/bash"), None);
        assert_eq!(parse_passwd(""), None);
        assert_eq!(parse_passwd("sulam:x:a:b:::"), None);
    }
}
