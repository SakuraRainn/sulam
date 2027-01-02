//! Step 1 of the setup flow: download and verify
//! (docs/design/installer.md, "Setup flow").
//!
//! First, once per run, the release record in Zikaron is read (`record.rs`;
//! docs/design/release.md, "How the installer checks a release"). Then, for
//! each program the role needs: check it against the record, download it
//! (continuing a partial
//! download), check its SHA-256 against the pin, take the program out
//! of its archive (zip, .tar.gz, or a Debian package read without dpkg), check the
//! program's own hash where it is pinned, check that it is an ELF program for
//! this architecture, and
//! install it into `/opt/sulam/bin` atomically. Nothing downloaded is run, and
//! nothing reaches `/opt/sulam/bin` before its hash has matched.
//!
//! A pin's `assets` are data files from the same archive: Xray's
//! `geoip.dat` and `geosite.dat` (docs/design/node.md, "Traffic to China").
//! Each is checked against its own pinned hash and installed next to the
//! program, `0644`, before the program. Xray looks for them there: in
//! `XRAY_LOCATION_ASSET` if set, else next to its own binary (Xray-core
//! v26.11.9 common/platform/others.go `GetAssetLocation`); sulam-node sets
//! that variable to this folder and gives Hysteria the same files. A later
//! run puts back a missing or changed one, and restarts the service as for
//! a changed program.
//!
//! On Sepolia, `--binaries <dir>` takes Sulam's own programs from local
//! builds instead (see `local.rs`); everything else is still downloaded and
//! checked against its pin.

mod deb;
mod fetch;
mod judges_first;
mod local;
mod pins;
mod record;
pub(crate) mod tar;
mod upgrade;

pub(crate) use upgrade::stamp;

use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use ureq::Agent;

use fetch::MAX_SIZE;
pub use fetch::{sha256, sha256_file};
pub use local::{SEPOLIA_ONLY, check_state as check_local_builds};
pub use pins::programs;
use pins::{Arch, Kind, Pin, Pins, RELEASE_PINS};
use record::{Live, Lookup, Query, Release, ReleaseRecord, ZikaronRecord};
pub use record::{RecordOpts, SITE};

use crate::fsutil;
use crate::install::Ctx;
use crate::paths;
use crate::state::{Installed, Step};

fn this_arch() -> Result<Arch, String> {
    Arch::from_std(std::env::consts::ARCH)
        .ok_or_else(|| format!("{} is not supported", std::env::consts::ARCH))
}

/// This installer's version: its release's manifest is
/// `sulam-release-<version>.toml`.
const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    let pins = Pins::parse(RELEASE_PINS)?;
    let (arch, agent) = (this_arch()?, fetch::agent());
    let downloads = ctx.root.path(paths::DOWNLOADS);
    let record = ZikaronRecord {
        env: Live::new(&agent, &pins, arch, &downloads),
    };
    run_with(ctx, &pins, arch, &agent, &record)
}

/// What the release record says for this run.
enum Checked {
    /// This version's manifest, recorded and not withdrawn, names the pins
    /// built into this installer.
    Recorded(Release),
    /// Only the pins were checked: a note was given, or the operator said
    /// `--no-record-check`.
    PinsOnly,
}

impl Checked {
    /// Refuses one of Sulam's own programs whose pinned hash the manifest
    /// does not list. The other programs are covered by the pins file.
    fn check(&self, pin: &Pin) -> Result<(), String> {
        match self {
            Checked::Recorded(r) if pins::OWN.contains(&pin.name.as_str()) => {
                if r.lists(&pin.name, &pin.sha256) {
                    Ok(())
                } else {
                    Err(format!(
                        "{} {}: the release record disagrees: the manifest of release {} \
                         does not list SHA-256 {}; refusing it",
                        pin.name, pin.version, r.version, pin.sha256
                    ))
                }
            }
            _ => Ok(()),
        }
    }
}

/// The SHA-256 of the running installer, if it can be read.
fn own_sha256() -> Option<String> {
    sha256_file(&std::env::current_exe().ok()?).ok()
}

/// Reads the release record once, before any program is replaced
/// (docs/design/release.md, "How the installer checks a release").
/// `local`: Sulam's own programs come from `--binaries` (Sepolia), which
/// no record holds. Answers how far the downloads are checked, or why the
/// run stops.
fn check_record(
    ctx: &mut Ctx,
    pins: &Pins,
    record: &dyn ReleaseRecord,
    local: bool,
    own: Option<&str>,
) -> Result<Checked, String> {
    let network = ctx.state.network();
    if local {
        sulam_core::outln!(
            "  Note: local builds (--binaries) are not recorded in Zikaron; the other \
             programs are checked against the pins built into this installer only."
        );
        return Ok(Checked::PinsOnly);
    }
    let downloads = ctx.root.path(paths::DOWNLOADS);
    fsutil::ensure_dir(&downloads, 0o700).map_err(|e| format!("{}: {e}", downloads.display()))?;
    let lookup = record.read(&Query {
        network,
        version: VERSION,
        downloads: &downloads,
        record_file: ctx.record.file.as_deref(),
        rpc_urls: &ctx.config.release.rpc_urls,
    });
    let installed = ctx.state.is_done(Step::Download);
    let nothing = if installed {
        "Nothing was replaced; the running services are left alone."
    } else {
        "Nothing was installed."
    };
    match lookup {
        Lookup::Recorded(release) => {
            let want = pins.file_sha256();
            if release.pins_sha256() != Some(want) {
                return Err(format!(
                    "the pins built into this installer (SHA-256 {want}) are not the ones \
                     release {} recorded ({}). {nothing}",
                    release.version,
                    release.pins_sha256().unwrap_or("none")
                ));
            }
            sulam_core::outln!(
                "  Release {}: recorded in Zikaron by the Sulam release root, not withdrawn.",
                release.version
            );
            if let Some(v) = &release.newer {
                sulam_core::outln!("  A newer release, {v}, is recorded in Zikaron.");
            }
            if let Some(own) = own
                && !release.has(own)
            {
                sulam_core::outln!(
                    "  Warning: this installer's own SHA-256 ({own}) is not in the manifest of \
                     release {}. Check the installer with `zikaron kit-verify` before \
                     trusting it (docs/design/release.md).",
                    release.version
                );
            }
            if ctx.state.record_unchecked.take().is_some() {
                ctx.save()?;
            }
            Ok(Checked::Recorded(release))
        }
        Lookup::Withdrawn(note) => Err(format!(
            "release {VERSION} was withdrawn in its Zikaron record{}. {nothing}",
            note.map_or(String::new(), |n| format!(": {n}"))
        )),
        Lookup::Refused(why) => Err(format!(
            "the release record does not hold: {why}. {nothing}"
        )),
        Lookup::NotRecorded(why) | Lookup::ChainUnread(why)
            if network == sulam_core::Network::Sepolia =>
        {
            sulam_core::outln!(
                "  Note: {why}; hashes were checked against the pins built into this installer only."
            );
            Ok(Checked::PinsOnly)
        }
        Lookup::NotRecorded(why) | Lookup::ChainUnread(why) if ctx.record.skip => {
            sulam_core::outln!(
                "  Note: the release record was not checked (--no-record-check): {why}. Only the \
                 pins built into this installer were checked."
            );
            ctx.state.record_unchecked = Some(why);
            ctx.save()?;
            Ok(Checked::PinsOnly)
        }
        Lookup::NotRecorded(why) => Err(format!(
            "{why}. Off Sepolia, step 1 installs only a release recorded in Zikaron \
             (docs/design/release.md). {nothing} To install with only the pins built into \
             this installer checked, run again with --no-record-check."
        )),
        Lookup::ChainUnread(why) => Err(format!(
            "{why}. {nothing}\n{}",
            nodes_help(!ctx.config.release.rpc_urls.is_empty())
        )),
    }
}

/// What to do when the nodes did not give the release record. `own`: the
/// operator's `[release] rpc_urls` were read, not the built-in nodes.
fn nodes_help(own: bool) -> String {
    let first = if own {
        "The nodes under [release] rpc_urls did not give the release record. Wait a few \
         minutes and run again, or put other nodes there:"
    } else {
        "The installer reads the release record from two free public Ethereum mainnet nodes, \
         which can refuse or time out. Wait a few minutes and run again. If it still fails, \
         put your own nodes in the settings file and run again:"
    };
    format!(
        "{first}\n\n  [release]\n  rpc_urls = [\"https://…\", \"https://…\"]\n\n\
         Give two or more Ethereum mainnet nodes from different providers. They must allow \
         eth_getLogs over thousands of blocks; free plans often do not.\n\
         --no-record-check installs without this check: a withdrawn or changed release is then \
         not noticed."
    )
}

/// Step 1 with the given pins: Sulam's own programs from `--binaries`
/// (or kept from an earlier run that used it, unless `--from-release`
/// asks for the release's own), the rest downloaded.
///
/// Every pinned download that is not in place yet is fetched and verified,
/// and the Eravon upgrade is agreed to, before any program is replaced:
/// a run that stops there (no network, a bad file, no yes) leaves every
/// program as it was. Only then are the downloads and the local builds
/// put in place.
fn run_with(
    ctx: &mut Ctx,
    pins: &Pins,
    arch: Arch,
    agent: &Agent,
    record: &dyn ReleaseRecord,
) -> Result<(), String> {
    let own = pins::own_programs(ctx.state.role());
    let builds = match ctx.binaries.clone() {
        Some(dir) => {
            local::require_sepolia(ctx.state.network())?;
            sulam_core::outln!("  {}", local::notice(&dir));
            Some(local::read_all(&dir, &own, arch)?)
        }
        None => None,
    };
    let local = match builds {
        Some(_) => own,
        // The local builds are downloaded and checked as any pinned
        // program not in place is, then replaced (place_all).
        None if ctx.from_release => {
            if let Some(line) = local::from_release_line(&ctx.state) {
                sulam_core::outln!("  {line}");
            }
            Vec::new()
        }
        None => local::kept(ctx, &own)?,
    };
    let checked = check_record(
        ctx,
        pins,
        record,
        !local.is_empty(),
        own_sha256().as_deref(),
    )?;
    let pins = pins.resolve_except(ctx.state.role(), arch, &local)?;
    let fetched = fetch_all(ctx, &pins, agent, &checked)?;
    agree_upgrade(ctx, &fetched)?;
    place_all(ctx, fetched)?;
    if let Some(builds) = builds {
        local::place(ctx, builds)?;
    }
    Ok(())
}

/// On a run after step 1 is done (including `--resume` of a finished
/// install): step 1 again, with the same pins. A pinned download already
/// in place is not fetched; one whose pin changed is, and replaces the old
/// one; Sulam's own programs come from `--binaries` again where they
/// changed. The services that run a replaced program are restarted once
/// step 2's files are in place (system/restart.rs). Does nothing before
/// step 1 is done: step 1 itself runs then.
pub fn refresh(ctx: &mut Ctx) -> Result<(), String> {
    if !ctx.state.is_done(Step::Download) {
        return Ok(());
    }
    let pins = Pins::parse(RELEASE_PINS)?;
    let (arch, agent) = (this_arch()?, fetch::agent());
    let downloads = ctx.root.path(paths::DOWNLOADS);
    let record = ZikaronRecord {
        env: Live::new(&agent, &pins, arch, &downloads),
    };
    refresh_with(ctx, &pins, arch, &agent, &record)
}

/// [`refresh`] with the given pins.
fn refresh_with(
    ctx: &mut Ctx,
    pins: &Pins,
    arch: Arch,
    agent: &Agent,
    record: &dyn ReleaseRecord,
) -> Result<(), String> {
    if !ctx.state.is_done(Step::Download) {
        return Ok(());
    }
    sulam_core::outln!("{}: checking the programs again.", Step::Download);
    run_with(ctx, pins, arch, agent, record)
}

/// Fetches, verifies and installs `pins` (see [`run_with`] for the order).
#[cfg(test)]
fn install_all(
    ctx: &mut Ctx,
    pins: &[Pin],
    agent: &Agent,
    record: &dyn ReleaseRecord,
) -> Result<(), String> {
    let all = Pins::parse(RELEASE_PINS)?;
    let checked = check_record(ctx, &all, record, false, None)?;
    let fetched = fetch_all(ctx, pins, agent, &checked)?;
    agree_upgrade(ctx, &fetched)?;
    place_all(ctx, fetched)
}

/// A pinned download fetched and checked, not yet put in place: the
/// verified file in the downloads folder.
struct Fetched<'p> {
    pin: &'p Pin,
    verified: PathBuf,
}

/// Fetches and checks each pin that is not in place yet: the release
/// record, its hash, the program and data files in it, and the program's
/// architecture. Replaces nothing. The verified files stay in the downloads
/// folder, so a run that stops later does not fetch them again.
fn fetch_all<'p>(
    ctx: &mut Ctx,
    pins: &'p [Pin],
    agent: &Agent,
    checked: &Checked,
) -> Result<Vec<Fetched<'p>>, String> {
    let downloads = ctx.root.path(paths::DOWNLOADS);
    let bin = ctx.root.path(paths::BIN_DIR);
    fsutil::ensure_dir(&downloads, 0o700).map_err(|e| format!("{}: {e}", downloads.display()))?;

    let mut fetched = Vec::new();
    for pin in pins {
        let dest = bin.join(&pin.name);
        if already_installed(ctx, pin, &dest) && assets_in_place(pin, &bin) {
            sulam_core::outln!("  {} {}: installed earlier.", pin.name, pin.version);
            continue;
        }
        checked.check(pin)?;
        let verified = download_verified(agent, pin, &downloads)?;
        let data = fs::read(&verified).map_err(|e| format!("{}: {e}", verified.display()))?;
        let program = program_bytes(pin, &data)?;
        check_elf(&program, pin.arch).map_err(|e| format!("{}: {e}", pin.name))?;
        asset_bytes(pin, &data)?;
        sulam_core::outln!("  {} {}: verified.", pin.name, pin.version);
        fetched.push(Fetched { pin, verified });
    }
    Ok(fetched)
}

/// A newer Eravon upgrades an existing seller home for good: the plans'
/// judges are checked on its contract (judges_first.rs), then it is asked and
/// backed up (upgrade.rs) once every download is verified, before any
/// program is replaced. Without the yes the run stops; the verified
/// downloads are kept, so `--resume` does not fetch them again.
fn agree_upgrade(ctx: &mut Ctx, fetched: &[Fetched]) -> Result<(), String> {
    for f in fetched {
        if f.pin.name == "eravon"
            && let Some(from) = upgrade::needed(ctx, &f.pin.version)
        {
            upgrade::after_hand_back(ctx, &f.pin.version)?;
            let data =
                fs::read(&f.verified).map_err(|e| format!("{}: {e}", f.verified.display()))?;
            let program = program_bytes(f.pin, &data)?;
            judges_first::check(ctx, &from, &f.pin.version, &program)?;
            upgrade::agree_and_back_up(ctx, &from, &f.pin.version, unix_now())?;
        }
    }
    Ok(())
}

/// Whether this release's Eravon may be installed now, as far as a
/// hand-back under way goes (upgrade.rs `after_hand_back`): asked before a
/// run records anything.
pub fn hand_back_first(ctx: &Ctx) -> Result<(), String> {
    match Pins::parse(RELEASE_PINS)?.version_of("eravon") {
        Some(to) => upgrade::after_hand_back(ctx, to),
        None => Ok(()),
    }
}

/// Puts each fetched download in place: its data files, then the program.
/// The verified file is read and checked again, then removed.
fn place_all(ctx: &mut Ctx, fetched: Vec<Fetched>) -> Result<(), String> {
    let bin = ctx.root.path(paths::BIN_DIR);
    fsutil::ensure_dir(&bin, 0o755).map_err(|e| format!("{}: {e}", bin.display()))?;
    for Fetched { pin, verified } in fetched {
        let dest = bin.join(&pin.name);
        let data = fs::read(&verified).map_err(|e| format!("{}: {e}", verified.display()))?;
        let program = program_bytes(pin, &data)?;
        let assets = asset_bytes(pin, &data)?;
        drop(data);
        // The data files first, so that a program recorded as installed
        // has them. Each replaced file restarts the service as a new
        // program would; so does one put in place for a program that was
        // installed (and may be running) without it.
        for (name, bytes) in &assets {
            let path = bin.join(name);
            let was = sha256_file(&path).ok();
            if was.as_deref() != Some(sha256(bytes).as_str())
                && (was.is_some() || ctx.state.components.contains_key(&pin.name))
            {
                crate::system::restart::note_program(ctx, &pin.name)?;
            }
            fsutil::write_atomic(&path, bytes, 0o644)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        let hash = sha256(&program);
        // A different program in place of one a service runs: recorded
        // before it is replaced (system/restart.rs).
        if sha256_file(&dest).is_ok_and(|h| h != hash) {
            crate::system::restart::note_program(ctx, &pin.name)?;
        }
        fsutil::write_atomic(&dest, &program, 0o755)
            .map_err(|e| format!("{}: {e}", dest.display()))?;
        ctx.state.components.insert(
            pin.name.clone(),
            Installed {
                version: pin.version.clone(),
                download_sha256: pin.sha256.clone(),
                sha256: hash,
                local: false,
            },
        );
        ctx.save()?;
        let _ = fs::remove_file(&verified);
        sulam_core::outln!("  {} {}: installed.", pin.name, pin.version);
    }
    Ok(())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// True if the state records this pin as installed and the file on disk still
/// has the hash it was installed with.
fn already_installed(ctx: &Ctx, pin: &Pin, dest: &Path) -> bool {
    ctx.state.components.get(&pin.name).is_some_and(|i| {
        !i.local
            && i.version == pin.version
            && i.download_sha256 == pin.sha256
            && sha256_file(dest).is_ok_and(|h| h == i.sha256)
    })
}

/// True if every data file of the pin is in `bin` with its pinned hash.
fn assets_in_place(pin: &Pin, bin: &Path) -> bool {
    pin.archive.as_ref().is_none_or(|a| {
        a.assets
            .iter()
            .all(|f| sha256_file(&bin.join(&f.name)).is_ok_and(|h| h == f.sha256))
    })
}

/// Downloads the pinned file and returns its path once its hash matches.
/// A verified file is kept under its hash, so a later run does not fetch it
/// again; a partial download is kept as `.part` and continued.
fn download_verified(agent: &Agent, pin: &Pin, downloads: &Path) -> Result<PathBuf, String> {
    let verified = downloads.join(&pin.sha256);
    if sha256_file(&verified).is_ok_and(|h| h == pin.sha256) {
        return Ok(verified);
    }
    let part = downloads.join(part_name(pin));
    sulam_core::outln!("  {} {}: downloading {}", pin.name, pin.version, pin.url);
    fetch::fetch(agent, &pin.url, &part)
        .map_err(|e| format!("{} {}: the download failed: {e}", pin.name, pin.version))?;
    let got = sha256_file(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    if got != pin.sha256 {
        // Start from nothing next time: the part file may be what is wrong.
        let _ = fs::remove_file(&part);
        return Err(format!(
            "{} {}: SHA-256 of {} is {got}, but the release pins {}; refusing it",
            pin.name, pin.version, pin.url, pin.sha256
        ));
    }
    fsutil::rename_durable(&part, &verified).map_err(|e| format!("{}: {e}", verified.display()))?;
    Ok(verified)
}

/// The partial download's file name. Versions may hold a `/` (Hysteria's
/// `app/v2.14.0`), so anything but letters, digits, `.`, `-` and `_` becomes `_`.
fn part_name(pin: &Pin) -> String {
    let name = format!("{}-{}-{}.part", pin.name, pin.version, pin.arch);
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The program: the verified file `data` itself, or one file out of it if
/// it is an archive. Only ever called on a file whose hash has matched; the
/// file taken out is checked against `member_sha256` when the pin has one.
fn program_bytes(pin: &Pin, data: &[u8]) -> Result<Vec<u8>, String> {
    let Some(archive) = &pin.archive else {
        return Ok(data.to_vec());
    };
    let member = &archive.member;
    let program = member_bytes(pin, archive.kind, data, member)?;
    if let Some(want) = &archive.sha256 {
        check_member_hash(pin, member, &program, want)?;
    }
    Ok(program)
}

/// The data files of the pin, each out of the archive `data` and checked
/// against its pinned hash: (name, bytes).
fn asset_bytes(pin: &Pin, data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let Some(archive) = &pin.archive else {
        return Ok(Vec::new());
    };
    archive
        .assets
        .iter()
        .map(|f| {
            let bytes = member_bytes(pin, archive.kind, data, &f.name)?;
            check_member_hash(pin, &f.name, &bytes, &f.sha256)?;
            Ok((f.name.clone(), bytes))
        })
        .collect()
}

fn member_bytes(pin: &Pin, kind: Kind, data: &[u8], member: &str) -> Result<Vec<u8>, String> {
    match kind {
        Kind::Zip => unzip(data, member),
        Kind::Deb => deb::extract(data, member, MAX_SIZE),
        Kind::TarGz => tar::extract_gz(data, member, MAX_SIZE),
    }
    .map_err(|e| format!("{} {}: {e}", pin.name, pin.version))
}

fn check_member_hash(pin: &Pin, member: &str, bytes: &[u8], want: &str) -> Result<(), String> {
    let got = sha256(bytes);
    if got == want {
        Ok(())
    } else {
        Err(format!(
            "{} {}: SHA-256 of {member} in {} is {got}, but the release pins {want}; refusing it",
            pin.name, pin.version, pin.url
        ))
    }
}

fn unzip(data: &[u8], member: &str) -> Result<Vec<u8>, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
    let mut file = zip
        .by_name(member)
        .map_err(|_| format!("the archive has no file {member:?}"))?;
    if file.size() > MAX_SIZE {
        return Err(format!("{member} is too large"));
    }
    let cap = usize::try_from(file.size()).map_err(|_| format!("{member} is too large"))?;
    let mut out = Vec::with_capacity(cap);
    (&mut file)
        .take(MAX_SIZE)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Refuses a file that is not a 64-bit little-endian ELF program for `arch`,
/// so a wrong pin cannot install a program this server cannot run.
fn check_elf(data: &[u8], arch: Arch) -> Result<(), String> {
    if data.len() < 20 || &data[..4] != b"\x7fELF" {
        return Err("not an ELF program".into());
    }
    if data[4] != 2 || data[5] != 1 {
        return Err("not a 64-bit little-endian ELF program".into());
    }
    let machine = u16::from_le_bytes([data[18], data[19]]);
    if machine != arch.elf_machine() {
        let built_for = [Arch::X86_64, Arch::Aarch64]
            .into_iter()
            .find(|a| a.elf_machine() == machine)
            .map_or(format!("ELF machine {machine}"), |a| a.name().to_string());
        return Err(format!("built for {built_for}, but this server is {arch}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::{TestDir, mode_of};
    use crate::preflight::Role;
    use crate::state::State;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use sulam_core::Network;

    /// A minimal ELF header for `arch`, padded with `tag`.
    fn elf(arch: Arch, tag: &[u8]) -> Vec<u8> {
        let mut v = b"\x7fELF\x02\x01\x01".to_vec();
        v.resize(18, 0);
        v.extend_from_slice(&arch.elf_machine().to_le_bytes());
        v.extend_from_slice(tag);
        v
    }

    fn pin(name: &str, url: String, data: &[u8]) -> Pin {
        Pin {
            name: name.into(),
            version: "1.0".into(),
            arch: Arch::X86_64,
            url,
            sha256: sha256(data),
            archive: None,
        }
    }

    fn ctx<'a>(root: &'a crate::paths::Root) -> Ctx<'a> {
        let runner = Box::leak(Box::new(crate::runner::DryRun));
        Ctx::for_test(root, State::new(Role::Node, Network::Sepolia, None), runner)
    }

    /// Serves `body` over HTTP on 127.0.0.1, honouring `Range: bytes=N-` if
    /// `ranges` is set. Records the Range header of each request.
    struct Server {
        url: String,
        ranges_seen: Arc<Mutex<Vec<Option<String>>>>,
    }

    fn serve(body: Vec<u8>, ranges: bool, requests: usize) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/file",
            listener.local_addr().unwrap().port()
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        thread::spawn(move || {
            for stream in listener.incoming().take(requests) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut range = None;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = Some(v.trim_end_matches('-').to_string());
                    }
                }
                seen2.lock().unwrap().push(range.clone());
                let start: usize = match (&range, ranges) {
                    (Some(r), true) => r.parse().unwrap(),
                    _ => 0,
                };
                let rest = &body[start..];
                let head = if start > 0 {
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\n",
                        body.len() - 1,
                        body.len()
                    )
                } else {
                    "HTTP/1.1 200 OK\r\n".to_string()
                };
                let _ = write!(
                    stream,
                    "{head}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    rest.len()
                );
                let _ = stream.write_all(rest);
            }
        });
        Server {
            url,
            ranges_seen: seen,
        }
    }

    /// The zikaron command line, the nodes and the wiki: never reached in
    /// these tests.
    struct Untouched;
    impl record::RecordEnv for Untouched {
        fn zikaron(&self, _: &[std::ffi::OsString], _: &Path) -> Result<(i32, Vec<u8>), String> {
            panic!("zikaron run")
        }
        fn head(&self, _: &str) -> Result<u64, String> {
            panic!("node asked")
        }
        fn fetch(&self, _: &str, _: &Path) -> Result<(), String> {
            panic!("record fetched")
        }
    }

    /// The real check on Sepolia, which reads nothing here: no `--record`
    /// kit is given (a note).
    const NO_NET: ZikaronRecord<Untouched> = ZikaronRecord { env: Untouched };

    /// A record that cannot be read: what the real check answers off Sepolia
    /// when, say, no node gives the chain.
    struct Unread;
    impl ReleaseRecord for Unread {
        fn read(&self, _: &Query) -> Lookup {
            Lookup::NotRecorded("no release record yet".into())
        }
    }

    /// A release record whose manifest names this installer's pins and the
    /// given files.
    struct Agrees(Vec<record::FileHash>);
    impl ReleaseRecord for Agrees {
        fn read(&self, _: &Query) -> Lookup {
            let mut files = vec![record::FileHash {
                name: format!("release-pins-{VERSION}.toml"),
                sha256: sha256(RELEASE_PINS.as_bytes()),
            }];
            files.extend(self.0.clone());
            Lookup::Recorded(Release {
                version: VERSION.into(),
                files,
                newer: None,
            })
        }
    }

    #[test]
    fn installs_a_verified_program_and_skips_it_next_time() {
        let t = TestDir::new("dl-install");
        let root = t.root();
        let mut ctx = ctx(&root);
        let data = elf(Arch::X86_64, b"hysteria");
        let src = t.0.join("hysteria-linux-amd64");
        fs::write(&src, &data).unwrap();
        let p = pin("hysteria", format!("file://{}", src.display()), &data);

        install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &NO_NET).unwrap();
        let dest = root.path("/opt/sulam/bin/hysteria");
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert_eq!(mode_of(&dest).unwrap(), 0o755);
        assert_eq!(ctx.state.components["hysteria"].sha256, sha256(&data));
        // The verified download is removed once installed.
        assert!(
            !root
                .path("/var/lib/sulam/downloads")
                .join(&p.sha256)
                .exists()
        );
        // The state on disk has it too, for --resume.
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert!(saved.components.contains_key("hysteria"));

        // Second run: the source is gone, but nothing needs fetching.
        fs::remove_file(&src).unwrap();
        install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &NO_NET).unwrap();

        // A changed file on disk is noticed and fetched again (and fails here).
        fs::write(&dest, b"tampered").unwrap();
        assert!(install_all(&mut ctx, &[p], &fetch::agent(), &NO_NET).is_err());
    }

    #[test]
    fn a_hash_mismatch_is_refused_and_nothing_is_installed() {
        let t = TestDir::new("dl-mismatch");
        let root = t.root();
        let mut ctx = ctx(&root);
        let src = t.0.join("xray");
        fs::write(&src, elf(Arch::X86_64, b"evil")).unwrap();
        let p = pin(
            "xray",
            format!("file://{}", src.display()),
            &elf(Arch::X86_64, b"good"),
        );
        let e =
            install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &NO_NET).unwrap_err();
        assert!(e.contains("refusing"), "{e}");
        assert!(e.contains(&p.sha256), "{e}");
        assert!(!root.path("/opt/sulam/bin/xray").exists());
        assert!(ctx.state.components.is_empty());
        // The bad part file is gone, so a retry starts from nothing.
        let left: Vec<_> = fs::read_dir(root.path(paths::DOWNLOADS)).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn a_partial_download_is_continued_with_a_range_request() {
        let t = TestDir::new("dl-resume");
        let root = t.root();
        let mut ctx = ctx(&root);
        let data = elf(Arch::X86_64, &[7u8; 100_000]);
        let server = serve(data.clone(), true, 1);
        let p = pin("sulam-node", server.url.clone(), &data);

        // An earlier run stopped after 40 000 bytes.
        let downloads = root.path(paths::DOWNLOADS);
        fs::create_dir_all(&downloads).unwrap();
        fs::write(
            downloads.join("sulam-node-1.0-x86_64.part"),
            &data[..40_000],
        )
        .unwrap();

        install_all(&mut ctx, &[p], &fetch::agent(), &NO_NET).unwrap();
        assert_eq!(
            fs::read(root.path("/opt/sulam/bin/sulam-node")).unwrap(),
            data
        );
        assert_eq!(
            *server.ranges_seen.lock().unwrap(),
            [Some("40000".to_string())]
        );
    }

    #[test]
    fn a_server_that_ignores_ranges_gets_a_fresh_download() {
        let t = TestDir::new("dl-norange");
        let root = t.root();
        let mut ctx = ctx(&root);
        let data = elf(Arch::X86_64, &[9u8; 5000]);
        let server = serve(data.clone(), false, 1);
        let p = pin("sulam-node", server.url.clone(), &data);
        let downloads = root.path(paths::DOWNLOADS);
        fs::create_dir_all(&downloads).unwrap();
        // A stale part file that is not even a prefix of the file.
        fs::write(downloads.join("sulam-node-1.0-x86_64.part"), b"junk").unwrap();

        install_all(&mut ctx, &[p], &fetch::agent(), &NO_NET).unwrap();
        assert_eq!(
            fs::read(root.path("/opt/sulam/bin/sulam-node")).unwrap(),
            data
        );
    }

    #[test]
    fn a_program_for_the_wrong_architecture_is_refused() {
        let t = TestDir::new("dl-arch");
        let root = t.root();
        let mut ctx = ctx(&root);
        let data = elf(Arch::Aarch64, b"hysteria");
        let src = t.0.join("hysteria-linux-arm64");
        fs::write(&src, &data).unwrap();
        // The pin's hash matches, but it was pinned under x86_64 by mistake.
        let p = pin("hysteria", format!("file://{}", src.display()), &data);
        let e = install_all(&mut ctx, &[p], &fetch::agent(), &NO_NET).unwrap_err();
        assert_eq!(e, "hysteria: built for aarch64, but this server is x86_64");
        assert!(!root.path("/opt/sulam/bin/hysteria").exists());
    }

    /// A release record that answers `self.0`.
    struct Says(Lookup);
    impl ReleaseRecord for Says {
        fn read(&self, _: &Query) -> Lookup {
            self.0.clone()
        }
    }

    fn ctx_on<'a>(root: &'a crate::paths::Root, network: Network) -> Ctx<'a> {
        let runner = Box::leak(Box::new(crate::runner::DryRun));
        Ctx::for_test(root, State::new(Role::Node, network, None), runner)
    }

    fn file_pin(t: &TestDir, name: &str, tag: &[u8]) -> Pin {
        let data = elf(Arch::X86_64, tag);
        let src = t.0.join(name);
        fs::write(&src, &data).unwrap();
        pin(name, format!("file://{}", src.display()), &data)
    }

    #[test]
    fn off_sepolia_with_no_record_step_1_stops_unless_no_record_check() {
        for network in [Network::Base, Network::OpMainnet, Network::EthereumMainnet] {
            let t = TestDir::new("dl-norecord");
            let root = t.root();
            let mut ctx = ctx_on(&root, network);
            let p = file_pin(&t, "hysteria", b"h");
            let e = install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &Unread)
                .unwrap_err();
            assert!(e.starts_with("no release record yet"), "{e}");
            assert!(e.contains("--no-record-check"), "{e}");
            assert!(e.contains("Nothing was installed."), "{e}");
            assert!(!root.path("/opt/sulam/bin/hysteria").exists());
            assert_eq!(
                fs::read_dir(root.path(paths::DOWNLOADS)).unwrap().count(),
                0
            );
            assert_eq!(ctx.state.record_unchecked, None);

            // --no-record-check: installed with the pins only, and recorded.
            ctx.record.skip = true;
            install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &Unread).unwrap();
            assert!(root.path("/opt/sulam/bin/hysteria").exists());
            let why = ctx.state.record_unchecked.clone().unwrap();
            assert!(why.starts_with("no release record yet"), "{why}");
            let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
            assert_eq!(saved.record_unchecked, Some(why));

            // A later run that reads the record clears it.
            ctx.record.skip = false;
            install_all(&mut ctx, &[p], &fetch::agent(), &Agrees(vec![])).unwrap();
            assert_eq!(ctx.state.record_unchecked, None);
            let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
            assert_eq!(saved.record_unchecked, None);
        }
    }

    #[test]
    fn nodes_that_do_not_give_the_record_stop_step_1_and_say_what_to_set() {
        let t = TestDir::new("dl-unread");
        let root = t.root();
        let mut ctx = ctx_on(&root, Network::Base);
        let p = file_pin(&t, "hysteria", b"h");
        let unread = Says(Lookup::ChainUnread("the chain could not be read".into()));
        let run =
            |ctx: &mut Ctx| install_all(ctx, std::slice::from_ref(&p), &fetch::agent(), &unread);
        let e = run(&mut ctx).unwrap_err();
        assert!(
            e.starts_with("the chain could not be read. Nothing was installed.\n"),
            "{e}"
        );
        assert!(e.contains("two free public Ethereum mainnet nodes"), "{e}");
        assert!(e.contains("[release]\n  rpc_urls = ["), "{e}");
        assert!(e.contains("--no-record-check"), "{e}");
        assert!(!root.path("/opt/sulam/bin/hysteria").exists());

        // With the operator's own nodes: it says so and repeats no address.
        ctx.config.release.rpc_urls = vec![
            "https://a.example/secret".into(),
            "https://b.example/secret".into(),
        ];
        let e = run(&mut ctx).unwrap_err();
        assert!(
            e.contains("The nodes under [release] rpc_urls did not"),
            "{e}"
        );
        assert!(!e.contains("secret"), "{e}");

        // --no-record-check goes on with the pins only, and keeps why.
        ctx.record.skip = true;
        run(&mut ctx).unwrap();
        assert!(root.path("/opt/sulam/bin/hysteria").exists());
        assert_eq!(
            ctx.state.record_unchecked.as_deref(),
            Some("the chain could not be read")
        );
    }

    #[test]
    fn on_sepolia_no_record_is_a_note_and_the_flag_changes_nothing() {
        let t = TestDir::new("dl-sepolia-note");
        let root = t.root();
        let mut ctx = ctx_on(&root, Network::Sepolia);
        let p = file_pin(&t, "hysteria", b"h");
        install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &NO_NET).unwrap();
        assert_eq!(ctx.state.record_unchecked, None);
        ctx.record.skip = true;
        let e = install_all(
            &mut ctx,
            &[p],
            &fetch::agent(),
            &Says(Lookup::NotRecorded("the chain could not be read".into())),
        );
        assert!(e.is_ok());
        assert_eq!(ctx.state.record_unchecked, None);
    }

    #[test]
    fn on_sepolia_without_record_the_note_names_the_missing_kit_and_a_kit_is_held() {
        let t = TestDir::new("dl-sepolia-kit");
        let root = t.root();
        let mut ctx = ctx_on(&root, Network::Sepolia);
        let all = Pins::parse(RELEASE_PINS).unwrap();
        // No --record: the real check reads nothing (Untouched panics if it
        // did) and step 1 goes on with the pins only.
        let got = check_record(&mut ctx, &all, &NO_NET, false, None).unwrap();
        assert!(matches!(got, Checked::PinsOnly));
        assert_eq!(ctx.state.record_unchecked, None);
        // --binaries: pins only, the record not even asked.
        let got = check_record(&mut ctx, &all, &Says(Lookup::Withdrawn(None)), true, None);
        assert!(matches!(got, Ok(Checked::PinsOnly)));
        // With a kit of the test root, what it says holds as on mainnet.
        ctx.record.file = Some(t.0.join("test.zkit"));
        let e = check_record(&mut ctx, &all, &Says(Lookup::Withdrawn(None)), false, None)
            .err()
            .expect("refused");
        assert!(
            e.starts_with(&format!("release {VERSION} was withdrawn")),
            "{e}"
        );
        let e = check_record(
            &mut ctx,
            &all,
            &Says(Lookup::Refused("(zikaron audit: GAPS)".into())),
            false,
            None,
        )
        .err()
        .expect("refused");
        assert!(e.contains("GAPS"), "{e}");
        let wrong = Release {
            version: VERSION.into(),
            files: vec![record::FileHash {
                name: format!("release-pins-{VERSION}.toml"),
                sha256: "0".repeat(64),
            }],
            newer: None,
        };
        let e = check_record(&mut ctx, &all, &Says(Lookup::Recorded(wrong)), false, None)
            .err()
            .expect("refused");
        assert!(e.contains("are not the ones release"), "{e}");
        let got = check_record(&mut ctx, &all, &Agrees(vec![]), false, None).unwrap();
        assert!(matches!(got, Checked::Recorded(_)));
    }

    #[test]
    fn a_withdrawn_or_refused_release_replaces_nothing() {
        let t = TestDir::new("dl-withdrawn");
        let root = t.root();
        let mut ctx = ctx_on(&root, Network::Base);
        ctx.record.skip = true;
        let old = file_pin(&t, "hysteria", b"old");
        install_all(&mut ctx, &[old], &fetch::agent(), &Unread).unwrap();
        ctx.state.done.push(Step::Download);
        let dest = root.path("/opt/sulam/bin/hysteria");
        let before = fs::read(&dest).unwrap();
        let new = file_pin(&t, "hysteria", b"new");
        // Withdrawn: even --no-record-check does not install it.
        let e = install_all(
            &mut ctx,
            std::slice::from_ref(&new),
            &fetch::agent(),
            &Says(Lookup::Withdrawn(Some("wrong build".into()))),
        )
        .unwrap_err();
        assert_eq!(
            e,
            format!(
                "release {VERSION} was withdrawn in its Zikaron record: wrong build. Nothing \
                 was replaced; the running services are left alone."
            )
        );
        let e = install_all(
            &mut ctx,
            std::slice::from_ref(&new),
            &fetch::agent(),
            &Says(Lookup::Refused(
                "the release ledger copy lacks entries".into(),
            )),
        )
        .unwrap_err();
        assert!(
            e.starts_with(
                "the release record does not hold: the release ledger copy lacks entries."
            ),
            "{e}"
        );
        // Pins that are not the release's.
        let e = install_all(
            &mut ctx,
            std::slice::from_ref(&new),
            &fetch::agent(),
            &Says(Lookup::Recorded(Release {
                version: VERSION.into(),
                files: vec![record::FileHash {
                    name: format!("release-pins-{VERSION}.toml"),
                    sha256: "0".repeat(64),
                }],
                newer: None,
            })),
        )
        .unwrap_err();
        assert!(e.contains("are not the ones release"), "{e}");
        assert_eq!(fs::read(&dest).unwrap(), before);
        assert_eq!(
            fs::read_dir(root.path(paths::DOWNLOADS)).unwrap().count(),
            0
        );
    }

    #[test]
    fn a_newer_release_and_a_strange_installer_are_only_said() {
        let t = TestDir::new("dl-newer");
        let root = t.root();
        let mut ctx = ctx_on(&root, Network::Base);
        let all = Pins::parse(RELEASE_PINS).unwrap();
        let release = Release {
            version: VERSION.into(),
            files: vec![record::FileHash {
                name: format!("release-pins-{VERSION}.toml"),
                sha256: all.file_sha256().into(),
            }],
            newer: Some("9.9.9".into()),
        };
        let got = check_record(
            &mut ctx,
            &all,
            &Says(Lookup::Recorded(release)),
            false,
            Some(&"f".repeat(64)),
        )
        .unwrap();
        assert!(matches!(got, Checked::Recorded(r) if r.newer.as_deref() == Some("9.9.9")));
    }

    #[test]
    fn a_release_record_mismatch_is_refused() {
        let t = TestDir::new("dl-record");
        let root = t.root();
        let mut ctx = ctx(&root);
        let data = elf(Arch::X86_64, b"x");
        let src = t.0.join("x");
        fs::write(&src, &data).unwrap();
        let mut p = pin("sulam-node", format!("file://{}", src.display()), &data);
        p.version = VERSION.into();
        // The manifest lists another build of sulam-node.
        let other = record::FileHash {
            name: format!("sulam-node-{VERSION}-linux-x86_64"),
            sha256: "0".repeat(64),
        };
        let e = install_all(
            &mut ctx,
            std::slice::from_ref(&p),
            &fetch::agent(),
            &Agrees(vec![other]),
        )
        .unwrap_err();
        assert!(e.contains("release record disagrees"), "{e}");
        assert!(e.contains(&p.sha256), "{e}");
        assert!(!root.path("/opt/sulam/bin/sulam-node").exists());
        // Nothing was even downloaded.
        let left: Vec<_> = fs::read_dir(root.path(paths::DOWNLOADS)).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        // Listed: installed.
        let mine = record::FileHash {
            name: format!("sulam-node-{VERSION}-linux-x86_64"),
            sha256: p.sha256.clone(),
        };
        install_all(&mut ctx, &[p], &fetch::agent(), &Agrees(vec![mine])).unwrap();
        assert!(root.path("/opt/sulam/bin/sulam-node").exists());
    }

    #[test]
    fn takes_the_program_out_of_a_zip_archive() {
        use zip::write::{SimpleFileOptions, ZipWriter};
        let t = TestDir::new("dl-zip");
        let root = t.root();
        let mut ctx = ctx(&root);
        let program = elf(Arch::X86_64, b"xray");
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file("README.md", opts).unwrap();
        zip.write_all(b"readme").unwrap();
        zip.start_file("xray", opts).unwrap();
        zip.write_all(&program).unwrap();
        let archive = zip.finish().unwrap().into_inner();
        let src = t.0.join("Xray-linux-64.zip");
        fs::write(&src, &archive).unwrap();

        let mut p = pin("xray", format!("file://{}", src.display()), &archive);
        let zip = |member: &str| {
            Some(pins::Archive {
                kind: Kind::Zip,
                member: member.into(),
                sha256: None,
                assets: vec![],
            })
        };
        p.archive = zip("geoip.dat");
        let e =
            install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &NO_NET).unwrap_err();
        assert!(e.contains("has no file \"geoip.dat\""), "{e}");

        p.archive = zip("xray");
        install_all(&mut ctx, &[p], &fetch::agent(), &NO_NET).unwrap();
        assert_eq!(fs::read(root.path("/opt/sulam/bin/xray")).unwrap(), program);
        let rec = &ctx.state.components["xray"];
        assert_eq!(rec.download_sha256, sha256(&archive));
        assert_eq!(rec.sha256, sha256(&program));
    }

    /// A zip like Xray's release: the program and its geo data.
    fn xray_zip(program: &[u8], geoip: &[u8], geosite: &[u8]) -> Vec<u8> {
        use zip::write::{SimpleFileOptions, ZipWriter};
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default();
        for (name, data) in [
            ("geosite.dat", geosite),
            ("README.md", b"readme".as_slice()),
            ("xray", program),
            ("geoip.dat", geoip),
        ] {
            zip.start_file(name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// A zip holding only the program, without geo data.
    fn zip_without_geo(program: &[u8]) -> Vec<u8> {
        use zip::write::{SimpleFileOptions, ZipWriter};
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("xray", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(program).unwrap();
        zip.finish().unwrap().into_inner()
    }

    /// A pin for `xray` from the zip at `src`, with `geoip.dat` and
    /// `geosite.dat` pinned to the hashes of `geo`.
    fn xray_pin(src: &Path, zip: &[u8], program: &[u8], geo: [&[u8]; 2]) -> Pin {
        let mut p = pin("xray", format!("file://{}", src.display()), zip);
        p.archive = Some(pins::Archive {
            kind: Kind::Zip,
            member: "xray".into(),
            sha256: Some(sha256(program)),
            assets: ["geoip.dat", "geosite.dat"]
                .iter()
                .zip(geo)
                .map(|(n, d)| pins::AssetPin {
                    name: n.to_string(),
                    sha256: sha256(d),
                })
                .collect(),
        });
        p
    }

    #[test]
    fn installs_xrays_geo_data_next_to_it_and_puts_it_back() {
        let t = TestDir::new("dl-geo");
        let root = t.root();
        let mut ctx = ctx(&root);
        let program = elf(Arch::X86_64, b"xray");
        let (geoip, geosite) = (b"geoip v1".to_vec(), b"geosite v1".to_vec());
        let zip = xray_zip(&program, &geoip, &geosite);
        let src = t.0.join("Xray-linux-64.zip");
        fs::write(&src, &zip).unwrap();
        let p = xray_pin(&src, &zip, &program, [&geoip, &geosite]);
        let install = |ctx: &mut Ctx, p: &Pin| {
            install_all(ctx, std::slice::from_ref(p), &fetch::agent(), &NO_NET)
        };

        install(&mut ctx, &p).unwrap();
        let bin = root.path(paths::BIN_DIR);
        assert_eq!(fs::read(bin.join("xray")).unwrap(), program);
        assert_eq!(fs::read(bin.join("geoip.dat")).unwrap(), geoip);
        assert_eq!(fs::read(bin.join("geosite.dat")).unwrap(), geosite);
        for f in ["geoip.dat", "geosite.dat"] {
            assert_eq!(mode_of(&bin.join(f)).unwrap(), 0o644, "{f}");
        }
        // Only the pinned files: not the README.
        assert!(!bin.join("README.md").exists());
        // A first install restarts nothing.
        assert!(ctx.state.restarts.is_empty());

        // Everything in place: nothing is fetched (the source is gone).
        fs::rename(&src, t.0.join("away.zip")).unwrap();
        install(&mut ctx, &p).unwrap();
        fs::rename(t.0.join("away.zip"), &src).unwrap();

        // A changed or missing data file is put back, and the node is
        // restarted to load it.
        fs::write(bin.join("geoip.dat"), b"tampered").unwrap();
        install(&mut ctx, &p).unwrap();
        assert_eq!(fs::read(bin.join("geoip.dat")).unwrap(), geoip);
        assert_eq!(ctx.state.restarts, ["sulam-node.service"]);
        ctx.state.restarts.clear();
        fs::remove_file(bin.join("geosite.dat")).unwrap();
        install(&mut ctx, &p).unwrap();
        assert_eq!(fs::read(bin.join("geosite.dat")).unwrap(), geosite);
        assert_eq!(ctx.state.restarts, ["sulam-node.service"]);
        ctx.state.restarts.clear();

        // A new pin with new geo data replaces it, the same Xray kept.
        let geoip2 = b"geoip v2".to_vec();
        let zip2 = xray_zip(&program, &geoip2, &geosite);
        fs::write(&src, &zip2).unwrap();
        let mut p2 = xray_pin(&src, &zip2, &program, [&geoip2, &geosite]);
        p2.version = "2.0".into();
        install(&mut ctx, &p2).unwrap();
        assert_eq!(fs::read(bin.join("geoip.dat")).unwrap(), geoip2);
        assert_eq!(fs::read(bin.join("xray")).unwrap(), program);
        assert_eq!(ctx.state.restarts, ["sulam-node.service"]);
    }

    #[test]
    fn geo_data_with_the_wrong_hash_or_missing_is_refused_and_nothing_installed() {
        let program = elf(Arch::X86_64, b"xray");
        let cases = [
            (
                "SHA-256 of geosite.dat in",
                xray_zip(&program, b"geoip", b"evil"),
            ),
            ("has no file \"geoip.dat\"", zip_without_geo(&program)),
        ];
        for (want, zip) in cases {
            let t = TestDir::new("dl-geo-bad");
            let root = t.root();
            let mut ctx = ctx(&root);
            let src = t.0.join("Xray-linux-64.zip");
            fs::write(&src, &zip).unwrap();
            let p = xray_pin(&src, &zip, &program, [b"geoip", b"geosite"]);
            let e = install_all(&mut ctx, &[p], &fetch::agent(), &NO_NET).unwrap_err();
            assert!(e.starts_with("xray 1.0: "), "{e}");
            assert!(e.contains(want), "{want}: {e}");
            let bin = root.path(paths::BIN_DIR);
            for f in ["xray", "geoip.dat", "geosite.dat"] {
                assert!(!bin.join(f).exists(), "{f}");
            }
            assert!(ctx.state.components.is_empty());
        }
    }

    /// A pin for `eravon` from a synthetic .deb at `src`.
    fn deb_pin(src: &Path, deb: &[u8], inner: &[u8]) -> Pin {
        let mut p = pin("eravon", format!("file://{}", src.display()), deb);
        p.archive = Some(pins::Archive {
            kind: Kind::Deb,
            member: "usr/bin/eravon".into(),
            sha256: Some(sha256(inner)),
            assets: vec![],
        });
        p
    }

    #[test]
    fn installs_only_the_pinned_file_from_a_deb() {
        let t = TestDir::new("dl-deb");
        let root = t.root();
        let mut ctx = ctx(&root);
        let cli = elf(Arch::X86_64, b"eravon cli");
        let deb = deb::fixture::deb(&[
            ("./usr/bin/eravon-app", &elf(Arch::X86_64, b"gui")),
            ("./usr/bin/eravon", &cli),
        ]);
        let src = t.0.join("eravon-app_0.1.4_amd64.deb");
        fs::write(&src, &deb).unwrap();
        let p = deb_pin(&src, &deb, &cli);
        install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &NO_NET).unwrap();

        let bin = root.path(paths::BIN_DIR);
        assert_eq!(fs::read(bin.join("eravon")).unwrap(), cli);
        assert_eq!(mode_of(&bin.join("eravon")).unwrap(), 0o755);
        let installed: Vec<_> = fs::read_dir(&bin)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(installed, ["eravon"]);
        let rec = &ctx.state.components["eravon"];
        assert_eq!(
            (rec.download_sha256.as_str(), rec.sha256.as_str()),
            (p.sha256.as_str(), sha256(&cli).as_str())
        );
    }

    #[test]
    fn a_deb_with_the_wrong_outer_hash_is_not_opened() {
        let t = TestDir::new("dl-deb-outer");
        let root = t.root();
        let mut ctx = ctx(&root);
        let cli = elf(Arch::X86_64, b"eravon cli");
        let good = deb::fixture::deb(&[("./usr/bin/eravon", &cli)]);
        // The file served differs from the pinned one, but holds the same program.
        let served = deb::fixture::deb(&[("./usr/bin/eravon", &cli), ("./x", b"x")]);
        let src = t.0.join("e.deb");
        fs::write(&src, &served).unwrap();
        let e = install_all(
            &mut ctx,
            &[deb_pin(&src, &good, &cli)],
            &fetch::agent(),
            &NO_NET,
        )
        .unwrap_err();
        assert!(e.contains("SHA-256 of file://"), "{e}");
        assert!(!root.path("/opt/sulam/bin/eravon").exists());
    }

    #[test]
    fn a_deb_whose_inner_file_has_the_wrong_hash_is_refused() {
        let t = TestDir::new("dl-deb-inner");
        let root = t.root();
        let mut ctx = ctx(&root);
        let cli = elf(Arch::X86_64, b"a different build");
        let deb = deb::fixture::deb(&[("./usr/bin/eravon", &cli)]);
        let src = t.0.join("e.deb");
        fs::write(&src, &deb).unwrap();
        let p = deb_pin(&src, &deb, &elf(Arch::X86_64, b"the pinned build"));
        let e = install_all(&mut ctx, &[p], &fetch::agent(), &NO_NET).unwrap_err();
        assert!(e.contains("SHA-256 of usr/bin/eravon in"), "{e}");
        assert!(e.contains("refusing"), "{e}");
        assert!(!root.path("/opt/sulam/bin/eravon").exists());
        assert!(ctx.state.components.is_empty());
    }

    #[test]
    fn a_deb_without_the_inner_file_is_refused() {
        let t = TestDir::new("dl-deb-missing");
        let root = t.root();
        let mut ctx = ctx(&root);
        let gui = elf(Arch::X86_64, b"gui");
        let deb = deb::fixture::deb(&[("./usr/bin/eravon-app", &gui)]);
        let src = t.0.join("e.deb");
        fs::write(&src, &deb).unwrap();
        let e = install_all(
            &mut ctx,
            &[deb_pin(&src, &deb, &gui)],
            &fetch::agent(),
            &NO_NET,
        )
        .unwrap_err();
        assert_eq!(e, "eravon 1.0: the archive has no file usr/bin/eravon");
        assert!(!root.path("/opt/sulam/bin/eravon").exists());
    }

    /// Eravon's server archive layout: one top folder with the program and
    /// its licences.
    fn eravon_tgz(program: &[u8]) -> Vec<u8> {
        let top = "eravon-0.2.0-linux-x86_64-musl";
        tar::fixture::gz(&tar::fixture::tar_plain(
            &[&format!("{top}/")],
            &[
                (&format!("{top}/eravon"), program),
                (&format!("{top}/LICENSE"), b"license"),
                (&format!("{top}/THIRD-PARTY-LICENSES.txt"), b"third party"),
            ],
        ))
    }

    /// A pin for `eravon` from a synthetic .tar.gz at `src`.
    fn tgz_pin(src: &Path, tgz: &[u8], inner: &[u8]) -> Pin {
        let mut p = pin("eravon", format!("file://{}", src.display()), tgz);
        p.archive = Some(pins::Archive {
            kind: Kind::TarGz,
            member: "eravon-0.2.0-linux-x86_64-musl/eravon".into(),
            sha256: Some(sha256(inner)),
            assets: vec![],
        });
        p
    }

    #[test]
    fn installs_only_the_program_from_a_tar_gz() {
        let t = TestDir::new("dl-tgz");
        let root = t.root();
        let mut ctx = ctx(&root);
        let cli = elf(Arch::X86_64, b"eravon server");
        let tgz = eravon_tgz(&cli);
        let src = t.0.join("eravon-0.2.0-linux-x86_64-musl.tar.gz");
        fs::write(&src, &tgz).unwrap();
        let p = tgz_pin(&src, &tgz, &cli);
        install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &NO_NET).unwrap();

        let bin = root.path(paths::BIN_DIR);
        assert_eq!(fs::read(bin.join("eravon")).unwrap(), cli);
        assert_eq!(mode_of(&bin.join("eravon")).unwrap(), 0o755);
        let installed: Vec<_> = fs::read_dir(&bin)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(installed, ["eravon"]);
        let rec = &ctx.state.components["eravon"];
        assert_eq!(
            (rec.download_sha256.as_str(), rec.sha256.as_str()),
            (sha256(&tgz).as_str(), sha256(&cli).as_str())
        );
    }

    /// Opt-in: the real Eravon archives the shipped pins name, if a folder
    /// holding them is given with `SULAM_ERAVON_TGZ_DIR=/path/to/dir`
    /// (`eravon-<version>-linux-<arch>-musl.tar.gz`, as downloaded). Each
    /// archive found there must match its pin, and so must the program in it.
    #[test]
    fn real_eravon_archives_match_the_pins() {
        let Some(dir) = std::env::var_os("SULAM_ERAVON_TGZ_DIR") else {
            return;
        };
        let pins = Pins::parse(RELEASE_PINS).unwrap();
        let mut seen = 0;
        for arch in [Arch::X86_64, Arch::Aarch64] {
            let p = pins.resolve_one("eravon", arch).unwrap();
            let name = p.url.rsplit('/').next().unwrap();
            let Ok(data) = fs::read(Path::new(&dir).join(name)) else {
                continue;
            };
            assert_eq!(sha256(&data), p.sha256, "{name}");
            let a = p.archive.clone().unwrap();
            assert_eq!(a.kind, Kind::TarGz);
            let program = tar::extract_gz(&data, &a.member, MAX_SIZE).unwrap();
            assert_eq!(Some(sha256(&program)), a.sha256, "{name}: {}", a.member);
            check_elf(&program, arch).unwrap();
            seen += 1;
        }
        assert!(seen > 0, "no pinned archive in the folder given");
    }

    /// An existing seller home used by an older Eravon: step 1 stops
    /// before replacing `eravon` until the operator agrees, then backs the
    /// data root up and installs it; `--resume` does not ask again.
    #[test]
    fn a_newer_eravon_on_an_existing_home_waits_for_a_yes_and_a_backup() {
        let t = TestDir::new("dl-tgz-upgrade");
        let root = t.root();
        let runner = Box::leak(Box::new(crate::runner::Script::ok()));
        let mut ctx = Ctx::for_test(
            &root,
            State::new(Role::Control, Network::Sepolia, None),
            runner,
        );
        // Eravon 0.1.4 installed earlier, and a seller home made with it.
        let bin = root.path(paths::BIN_DIR);
        fs::create_dir_all(&bin).unwrap();
        let old = elf(Arch::X86_64, b"eravon 0.1.4");
        fs::write(bin.join("eravon"), &old).unwrap();
        ctx.state.components.insert(
            "eravon".into(),
            Installed {
                version: "0.1.4".into(),
                download_sha256: "a".repeat(64),
                sha256: sha256(&old),
                local: false,
            },
        );
        let data = root.path(paths::ERAVON_DATA);
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("vault.bin"), b"sealed").unwrap();

        let cli = elf(Arch::X86_64, b"eravon 0.1.5");
        let tgz = eravon_tgz(&cli);
        let src = t.0.join("e.tar.gz");
        fs::write(&src, &tgz).unwrap();
        let mut p = tgz_pin(&src, &tgz, &cli);
        p.version = "0.1.5".into();

        // No terminal and no `eravon.upgrade`: the step stops, nothing replaced.
        let e =
            install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &NO_NET).unwrap_err();
        assert!(e.contains("eravon.upgrade = true"), "{e}");
        assert_eq!(fs::read(bin.join("eravon")).unwrap(), old);
        assert_eq!(ctx.state.components["eravon"].version, "0.1.4");
        let backups = || {
            fs::read_dir(data.parent().unwrap())
                .unwrap()
                .filter_map(|e| {
                    let n = e.unwrap().file_name().to_string_lossy().into_owned();
                    n.starts_with("eravon.0.1.4-backup-").then_some(n)
                })
                .count()
        };
        assert_eq!(backups(), 0);

        // Agreed in sulam.toml: backed up, then installed.
        ctx.config.eravon.upgrade = Some(true);
        install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &NO_NET).unwrap();
        assert_eq!(fs::read(bin.join("eravon")).unwrap(), cli);
        assert_eq!(ctx.state.components["eravon"].version, "0.1.5");
        assert_eq!(backups(), 1);
        // A later run has nothing to ask or copy.
        ctx.config.eravon.upgrade = None;
        install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &NO_NET).unwrap();
        assert_eq!(backups(), 1);
    }

    #[test]
    fn a_tar_gz_with_the_wrong_outer_hash_is_not_opened() {
        let t = TestDir::new("dl-tgz-outer");
        let root = t.root();
        let mut ctx = ctx(&root);
        let cli = elf(Arch::X86_64, b"eravon server");
        let good = eravon_tgz(&cli);
        // The file served differs from the pinned one, but holds the same program.
        let mut served = eravon_tgz(&cli);
        served.extend_from_slice(b"\0");
        let src = t.0.join("e.tar.gz");
        fs::write(&src, &served).unwrap();
        let e = install_all(
            &mut ctx,
            &[tgz_pin(&src, &good, &cli)],
            &fetch::agent(),
            &NO_NET,
        )
        .unwrap_err();
        assert!(e.contains("SHA-256 of file://"), "{e}");
        assert!(!root.path("/opt/sulam/bin/eravon").exists());
        assert!(ctx.state.components.is_empty());
    }

    #[test]
    fn a_tar_gz_whose_program_has_the_wrong_hash_is_refused() {
        let t = TestDir::new("dl-tgz-inner");
        let root = t.root();
        let mut ctx = ctx(&root);
        let tgz = eravon_tgz(&elf(Arch::X86_64, b"a different build"));
        let src = t.0.join("e.tar.gz");
        fs::write(&src, &tgz).unwrap();
        let p = tgz_pin(&src, &tgz, &elf(Arch::X86_64, b"the pinned build"));
        let e = install_all(&mut ctx, &[p], &fetch::agent(), &NO_NET).unwrap_err();
        assert!(
            e.contains("SHA-256 of eravon-0.2.0-linux-x86_64-musl/eravon in"),
            "{e}"
        );
        assert!(!root.path("/opt/sulam/bin/eravon").exists());
        assert!(ctx.state.components.is_empty());
    }

    #[test]
    fn a_tar_gz_without_the_program_is_refused() {
        let t = TestDir::new("dl-tgz-missing");
        let root = t.root();
        let mut ctx = ctx(&root);
        let top = "eravon-0.2.0-linux-x86_64-musl";
        let tgz = tar::fixture::gz(&tar::fixture::tar_plain(
            &[&format!("{top}/")],
            &[(&format!("{top}/LICENSE"), b"license")],
        ));
        let src = t.0.join("e.tar.gz");
        fs::write(&src, &tgz).unwrap();
        let e = install_all(
            &mut ctx,
            &[tgz_pin(&src, &tgz, b"x")],
            &fetch::agent(),
            &NO_NET,
        )
        .unwrap_err();
        assert_eq!(
            e,
            "eravon 1.0: the archive has no file eravon-0.2.0-linux-x86_64-musl/eravon"
        );
        assert!(!root.path("/opt/sulam/bin/eravon").exists());
    }

    #[test]
    fn a_deb_built_for_another_architecture_is_refused() {
        let t = TestDir::new("dl-deb-arch");
        let root = t.root();
        let mut ctx = ctx(&root);
        let cli = elf(Arch::Aarch64, b"eravon cli");
        let deb = deb::fixture::deb(&[("./usr/bin/eravon", &cli)]);
        let src = t.0.join("e.deb");
        fs::write(&src, &deb).unwrap();
        // Both hashes match the pin; the program is still for the wrong machine.
        let e = install_all(
            &mut ctx,
            &[deb_pin(&src, &deb, &cli)],
            &fetch::agent(),
            &NO_NET,
        )
        .unwrap_err();
        assert_eq!(e, "eravon: built for aarch64, but this server is x86_64");
        assert!(!root.path("/opt/sulam/bin/eravon").exists());
    }

    /// Opt-in: installs the real Xray v26.11.9 and Hysteria app/v2.14.0
    /// through step 1, from local copies of the release files, with the pins
    /// shipped in release-pins.toml (only the URLs point at the copies).
    /// `SULAM_RELEASE_DIR` holds Xray-linux-64.zip, Xray-linux-arm64-v8a.zip,
    /// hysteria-linux-amd64 and hysteria-linux-arm64. The build for this
    /// server's architecture installs; the other one, run through step 1 as
    /// if pinned for this server, is refused by the ELF check after its
    /// hashes matched.
    #[test]
    fn real_xray_and_hysteria_from_local_copies() {
        let Some(dir) = std::env::var_os("SULAM_RELEASE_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let here = Arch::from_std(std::env::consts::ARCH).unwrap();
        let pins = Pins::parse(RELEASE_PINS).unwrap();
        for arch in [Arch::X86_64, Arch::Aarch64] {
            for name in ["xray", "hysteria"] {
                let mut p = pins.resolve_one(name, arch).unwrap();
                let file = p.url.rsplit('/').next().unwrap().to_string();
                p.url = format!("file://{}", dir.join(&file).display());
                // Step 1 only ever resolves pins for this server's
                // architecture. The other build goes through the same path
                // as if it had been pinned here by mistake: its hashes match,
                // and the ELF check must refuse it.
                p.arch = here;
                let t = TestDir::new("dl-real");
                let root = t.root();
                let mut ctx = ctx(&root);
                let r = install_all(&mut ctx, std::slice::from_ref(&p), &fetch::agent(), &NO_NET);
                let dest = root.path(paths::BIN_DIR).join(name);
                if arch == here {
                    r.unwrap();
                    let want = p
                        .archive
                        .as_ref()
                        .and_then(|a| a.sha256.clone())
                        .unwrap_or(p.sha256.clone());
                    assert_eq!(sha256_file(&dest).unwrap(), want, "{name} {arch}");
                    assert_eq!(mode_of(&dest).unwrap(), 0o755);
                    // Xray's geo data, from the real zip, beside it.
                    let assets = p.archive.as_ref().map_or(vec![], |a| a.assets.clone());
                    assert_eq!(assets.len(), if name == "xray" { 2 } else { 0 });
                    for f in assets {
                        let path = root.path(paths::BIN_DIR).join(&f.name);
                        assert_eq!(sha256_file(&path).unwrap(), f.sha256, "{}", f.name);
                    }
                } else {
                    let e = r.unwrap_err();
                    assert_eq!(
                        e,
                        format!("{name}: built for {arch}, but this server is {here}")
                    );
                    assert!(!dest.exists());
                }
            }
        }
    }

    #[test]
    fn a_version_with_a_slash_downloads_into_one_file() {
        let t = TestDir::new("dl-slash");
        let root = t.root();
        let mut ctx = ctx(&root);
        let data = elf(Arch::X86_64, b"hysteria");
        let src = t.0.join("hysteria-linux-amd64");
        fs::write(&src, &data).unwrap();
        let mut p = pin("hysteria", format!("file://{}", src.display()), &data);
        p.version = "app/v2.14.0".into();
        assert_eq!(part_name(&p), "hysteria-app_v2.14.0-x86_64.part");
        install_all(&mut ctx, &[p], &fetch::agent(), &NO_NET).unwrap();
        assert_eq!(
            fs::read(root.path("/opt/sulam/bin/hysteria")).unwrap(),
            data
        );
    }

    #[test]
    fn elf_checks() {
        assert!(check_elf(&elf(Arch::X86_64, b""), Arch::X86_64).is_ok());
        assert!(check_elf(&elf(Arch::Aarch64, b""), Arch::Aarch64).is_ok());
        assert!(check_elf(b"#!/bin/sh\necho hi\n", Arch::X86_64).is_err());
        let mut v = elf(Arch::X86_64, b"");
        v[4] = 1; // 32-bit
        assert!(check_elf(&v, Arch::X86_64).is_err());
    }

    // --binaries <dir>: Sulam's own programs from local builds (Sepolia).

    /// Writes `data` to `dir/name` with permission bits `mode`.
    fn put(dir: &Path, name: &str, data: &[u8], mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        fs::write(&p, data).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// A test server: a folder of local builds of sulam-control and
    /// sulam-node, and pins for the other programs of role all, served from
    /// local files (the fetch is real, the release is not). Sulam's own
    /// programs stay unpinned, as in the shipped file.
    struct Bench {
        t: TestDir,
        builds: PathBuf,
        served: PathBuf,
        pins: Pins,
        /// The pins file, one section per program.
        sections: Vec<(&'static str, String)>,
        third: Vec<(&'static str, Vec<u8>)>,
    }

    fn bench(tag: &str) -> Bench {
        let t = TestDir::new(tag);
        let builds = t.0.join("builds");
        let served = t.0.join("served");
        fs::create_dir_all(&builds).unwrap();
        fs::create_dir_all(&served).unwrap();
        put(
            &builds,
            "sulam-control",
            &elf(Arch::X86_64, b"control v1"),
            0o755,
        );
        put(&builds, "sulam-node", &elf(Arch::X86_64, b"node v1"), 0o755);
        // A file named like a third-party program is never taken from here.
        put(
            &builds,
            "xray",
            &elf(Arch::X86_64, b"not the pinned xray"),
            0o755,
        );
        let mut sections = Vec::new();
        for name in ["sulam-control", "sulam-node"] {
            sections.push((
                name,
                format!(
                    "[{name}]\nversion = \"UNPINNED\"\nx86_64 = {{ url = \"\", sha256 = \"\" }}\n"
                ),
            ));
        }
        let mut b = Bench {
            pins: Pins::parse("").unwrap(),
            t,
            builds,
            served,
            sections,
            third: Vec::new(),
        };
        for name in ["eravon", "xray", "hysteria"] {
            let data = elf(Arch::X86_64, format!("pinned {name}").as_bytes());
            b.repin(name, "9", &data, "");
            b.third.push((name, data));
        }
        b
    }

    impl Bench {
        /// Pins `name` at `version` to the file `data`, served from a file
        /// of its own; `extra` is the rest of the pin (an archive).
        /// Answers the served file.
        fn repin(
            &mut self,
            name: &'static str,
            version: &str,
            data: &[u8],
            extra: &str,
        ) -> PathBuf {
            let file = self.served.join(format!("{name}-{version}"));
            fs::write(&file, data).unwrap();
            self.set_pin(name, version, &file, &sha256(data), extra);
            file
        }

        /// Pins `name` to whatever `file` will hold, with hash `sha`.
        fn set_pin(
            &mut self,
            name: &'static str,
            version: &str,
            file: &Path,
            sha: &str,
            extra: &str,
        ) {
            let section = format!(
                "[{name}]\nversion = \"{version}\"\nx86_64 = {{ url = \"file://{}\", sha256 = \"{sha}\"{extra} }}\n",
                file.display()
            );
            match self.sections.iter_mut().find(|(n, _)| *n == name) {
                Some(s) => s.1 = section,
                None => self.sections.push((name, section)),
            }
            let text: String = self.sections.iter().map(|(_, s)| s.as_str()).collect();
            self.pins = Pins::parse(&text).unwrap();
        }
    }

    fn ctx_all<'a>(root: &'a crate::paths::Root, network: Network) -> Ctx<'a> {
        let runner = Box::leak(Box::new(crate::runner::DryRun));
        Ctx::for_test(root, State::new(Role::All, network, None), runner)
    }

    fn step1(ctx: &mut Ctx, b: &Bench) -> Result<(), String> {
        run_with(ctx, &b.pins, Arch::X86_64, &fetch::agent(), &NO_NET)
    }

    /// A run after step 1 is done: [`refresh`] with the bench's pins.
    fn later(ctx: &mut Ctx, b: &Bench) -> Result<(), String> {
        refresh_with(ctx, &b.pins, Arch::X86_64, &fetch::agent(), &NO_NET)
    }

    #[test]
    fn sepolia_takes_sulams_programs_from_binaries_and_the_rest_from_pins() {
        let b = bench("local-install");
        let root = b.t.root();
        let mut ctx = ctx_all(&root, Network::Sepolia);
        ctx.binaries = Some(b.builds.clone());
        step1(&mut ctx, &b).unwrap();

        let bin = root.path(paths::BIN_DIR);
        for name in ["sulam-control", "sulam-node"] {
            let want = fs::read(b.builds.join(name)).unwrap();
            assert_eq!(fs::read(bin.join(name)).unwrap(), want, "{name}");
            assert_eq!(mode_of(&bin.join(name)).unwrap(), 0o755);
            let rec = &ctx.state.components[name];
            assert!(rec.local, "{name}");
            assert_eq!(rec.version, "local");
            assert_eq!(rec.sha256, sha256(&want));
        }
        for (name, data) in &b.third {
            assert_eq!(&fs::read(bin.join(name)).unwrap(), data, "{name}");
            let rec = &ctx.state.components[*name];
            assert!(!rec.local, "{name}");
            assert_eq!(rec.version, "9");
        }
        // Saved for the next run, with the marker.
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert_eq!(saved.local_builds(), ["sulam-control", "sulam-node"]);

        // The same files again: nothing changes, nothing is fetched.
        let before = ctx.state.components.clone();
        step1(&mut ctx, &b).unwrap();
        assert_eq!(ctx.state.components, before);
    }

    #[test]
    fn without_binaries_sulams_programs_still_need_a_pinned_release() {
        let b = bench("local-none");
        let root = b.t.root();
        let mut ctx = ctx_all(&root, Network::Sepolia);
        let e = step1(&mut ctx, &b).unwrap_err();
        assert!(e.contains("sulam-control: not pinned yet"), "{e}");
        assert!(e.contains("sulam-node: not pinned yet"), "{e}");
        assert!(ctx.state.components.is_empty());
    }

    #[test]
    fn binaries_are_refused_off_sepolia_before_anything_is_installed() {
        for network in [Network::Base, Network::OpMainnet, Network::EthereumMainnet] {
            let b = bench("local-mainnet");
            let root = b.t.root();
            let mut ctx = ctx_all(&root, network);
            ctx.binaries = Some(b.builds.clone());
            let e = step1(&mut ctx, &b).unwrap_err();
            assert_eq!(e, SEPOLIA_ONLY);
            assert!(ctx.state.components.is_empty());
            assert!(!root.path(paths::BIN_DIR).join("sulam-control").exists());
        }
    }

    /// A release record that lists the bench's pins file and the given
    /// files of Sulam's own programs.
    struct Lists(String, Vec<record::FileHash>);
    impl ReleaseRecord for Lists {
        fn read(&self, _: &Query) -> Lookup {
            let mut files = vec![record::FileHash {
                name: format!("release-pins-{VERSION}.toml"),
                sha256: self.0.clone(),
            }];
            files.extend(self.1.clone());
            Lookup::Recorded(Release {
                version: VERSION.into(),
                files,
                newer: None,
            })
        }
    }

    /// A bench whose install runs local builds (step 1 and 2 done), with
    /// Sulam's own programs then pinned as a release would pin them.
    /// Answers the release's programs.
    fn local_then_pinned<'a>(
        b: &mut Bench,
        root: &'a crate::paths::Root,
    ) -> (Ctx<'a>, Vec<(&'static str, Vec<u8>)>) {
        let mut ctx = ctx_all(root, Network::Sepolia);
        ctx.binaries = Some(b.builds.clone());
        step1(&mut ctx, b).unwrap();
        ctx.state.mark_done(crate::state::Step::Download);
        ctx.state.mark_done(crate::state::Step::System);
        ctx.save().unwrap();
        ctx.binaries = None;
        let mut release = Vec::new();
        for name in ["sulam-control", "sulam-node"] {
            let data = elf(Arch::X86_64, format!("{name} release").as_bytes());
            b.repin(name, "0.0.9", &data, "");
            release.push((name, data));
        }
        (ctx, release)
    }

    /// The release's files for `release`, as its manifest names them.
    fn manifest(release: &[(&str, Vec<u8>)]) -> Vec<record::FileHash> {
        release
            .iter()
            .map(|(name, data)| record::FileHash {
                name: format!("{name}-{VERSION}-linux-x86_64"),
                sha256: sha256(data),
            })
            .collect()
    }

    #[test]
    fn from_release_puts_the_release_in_place_of_the_local_builds() {
        let mut b = bench("from-release");
        let root = b.t.root();
        let (mut ctx, release) = local_then_pinned(&mut b, &root);
        assert_eq!(ctx.state.local_builds(), ["sulam-control", "sulam-node"]);
        ctx.from_release = true;
        let record = Lists(b.pins.file_sha256().to_string(), manifest(&release));
        refresh_with(&mut ctx, &b.pins, Arch::X86_64, &fetch::agent(), &record).unwrap();

        let bin = root.path(paths::BIN_DIR);
        for (name, data) in &release {
            assert_eq!(&fs::read(bin.join(name)).unwrap(), data, "{name}");
            let rec = &ctx.state.components[*name];
            assert!(!rec.local, "{name}");
            assert_eq!(rec.version, "0.0.9");
            assert_eq!(rec.sha256, sha256(data));
            assert_eq!(rec.download_sha256, sha256(data));
        }
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert!(saved.local_builds().is_empty());
        // Their services are to be restarted, recorded for the next run too.
        for unit in ["sulam-control.service", "sulam-node.service"] {
            assert!(
                saved.restarts.iter().any(|r| r == unit),
                "{unit}: {:?}",
                saved.restarts
            );
        }
        assert_eq!(
            local::from_release_line(&saved),
            Some("No local builds to replace.")
        );

        // Again: nothing local is left, nothing changes.
        let before = ctx.state.components.clone();
        refresh_with(&mut ctx, &b.pins, Arch::X86_64, &fetch::agent(), &record).unwrap();
        assert_eq!(ctx.state.components, before);
        ctx.from_release = false;
        later(&mut ctx, &b).unwrap();
        assert_eq!(ctx.state.components, before);
    }

    #[test]
    fn from_release_with_no_local_builds_replaces_nothing() {
        let b = bench("from-release-none");
        let root = b.t.root();
        let mut ctx = ctx_all(&root, Network::Sepolia);
        ctx.binaries = Some(b.builds.clone());
        step1(&mut ctx, &b).unwrap();
        // The third-party programs only, as a release install has them.
        ctx.state.components.retain(|_, i| !i.local);
        for name in ["sulam-control", "sulam-node"] {
            fs::remove_file(root.path(paths::BIN_DIR).join(name)).unwrap();
        }
        assert!(ctx.state.local_builds().is_empty());
        assert_eq!(
            local::from_release_line(&ctx.state),
            Some("No local builds to replace.")
        );
        ctx.state.mark_done(crate::state::Step::Download);
        ctx.binaries = None;
        ctx.from_release = true;
        let before = ctx.state.components.clone();
        // It goes on to step 1 as usual: here Sulam's own programs are not
        // pinned in the bench, so step 1 says so and installs nothing.
        let e = later(&mut ctx, &b).unwrap_err();
        assert!(e.contains("sulam-control: not pinned yet"), "{e}");
        assert_eq!(ctx.state.components, before);
        assert!(ctx.state.restarts.is_empty());
    }

    /// A release program that cannot be had, or that the record does not
    /// list: nothing is replaced, the local builds stay and still run.
    #[test]
    fn from_release_that_fails_replaces_nothing() {
        type Spoil = fn(&mut Bench, &[(&'static str, Vec<u8>)]) -> Vec<record::FileHash>;
        let cases: [(&str, Spoil); 3] = [
            ("the download failed", |b, release| {
                // sulam-node is served from nowhere.
                let gone = b.served.join("gone");
                b.set_pin("sulam-node", "0.0.9", &gone, &sha256(&release[1].1), "");
                manifest(release)
            }),
            ("but the release pins", |b, release| {
                fs::write(b.served.join("sulam-node-0.0.9"), b"another file").unwrap();
                manifest(release)
            }),
            ("the release record disagrees", |_, release| {
                manifest(&release[..1])
            }),
        ];
        for (want, spoil) in cases {
            let mut b = bench("from-release-fails");
            let root = b.t.root();
            let (mut ctx, release) = local_then_pinned(&mut b, &root);
            let files = spoil(&mut b, &release);
            let before = ctx.state.components.clone();
            let bin = root.path(paths::BIN_DIR);
            let on_disk = |n: &str| fs::read(bin.join(n)).unwrap();
            let was = (on_disk("sulam-control"), on_disk("sulam-node"));
            ctx.from_release = true;
            let record = Lists(b.pins.file_sha256().to_string(), files);
            let e = refresh_with(&mut ctx, &b.pins, Arch::X86_64, &fetch::agent(), &record)
                .unwrap_err();
            assert!(e.contains(want), "{want}: {e}");
            assert_eq!(ctx.state.components, before, "{want}");
            assert_eq!(
                (on_disk("sulam-control"), on_disk("sulam-node")),
                was,
                "{want}"
            );
            assert!(ctx.state.restarts.is_empty(), "{want}");
            let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
            assert_eq!(saved.local_builds(), ["sulam-control", "sulam-node"]);
        }
    }

    /// A folder without the builds says what it must hold, once; and
    /// installs nothing.
    #[test]
    fn a_missing_build_says_what_the_folder_must_hold() {
        let b = bench("local-missing");
        let want = |name: &str| {
            format!(
                "--binaries {} has no {name}. The folder must hold the programs this role \
                 needs (sulam-control, sulam-node), built for x86_64-unknown-linux-musl; see \
                 \"Build from source\" in the install guide.",
                b.builds.display()
            )
        };
        // Only one of the two: the other is named.
        fs::remove_file(b.builds.join("sulam-node")).unwrap();
        let root = b.t.root();
        let mut ctx = ctx_all(&root, Network::Sepolia);
        ctx.binaries = Some(b.builds.clone());
        assert_eq!(step1(&mut ctx, &b).unwrap_err(), want("sulam-node"));
        assert!(ctx.state.components.is_empty());
        assert!(!root.path(paths::BIN_DIR).join("sulam-control").exists());

        // Empty: one message, not one per program.
        fs::remove_file(b.builds.join("sulam-control")).unwrap();
        let e = step1(&mut ctx, &b).unwrap_err();
        assert_eq!(e, want("sulam-control"));
        assert_eq!(e.matches("has no").count(), 1, "{e}");
        assert!(ctx.state.components.is_empty());
    }

    /// Spoils the build of sulam-node in a folder of builds.
    type Spoil = fn(&Path);

    #[test]
    fn a_bad_build_is_named_and_nothing_is_installed() {
        let cases: [(&str, Spoil); 3] = [
            ("is not executable", |d| {
                put(d, "sulam-node", &elf(Arch::X86_64, b"node"), 0o644)
            }),
            ("is not a regular file", |d| {
                fs::remove_file(d.join("sulam-node")).unwrap();
                fs::create_dir(d.join("sulam-node")).unwrap();
            }),
            ("built for aarch64, but this server is x86_64", |d| {
                put(d, "sulam-node", &elf(Arch::Aarch64, b"node"), 0o755)
            }),
        ];
        for (want, spoil) in cases {
            let b = bench("local-bad");
            spoil(&b.builds);
            let root = b.t.root();
            let mut ctx = ctx_all(&root, Network::Sepolia);
            ctx.binaries = Some(b.builds.clone());
            let e = step1(&mut ctx, &b).unwrap_err();
            assert!(e.starts_with("sulam-node: "), "{e}");
            assert!(e.contains(want), "{want}: {e}");
            assert!(
                e.contains(&b.builds.join("sulam-node").display().to_string()),
                "{e}"
            );
            // sulam-control was fine, but every file is checked first.
            assert!(!root.path(paths::BIN_DIR).join("sulam-control").exists());
            assert!(ctx.state.components.is_empty());
        }
    }

    #[test]
    fn a_later_run_installs_a_changed_build_and_reports_it() {
        let b = bench("local-changed");
        let root = b.t.root();
        let mut ctx = ctx_all(&root, Network::Sepolia);
        ctx.binaries = Some(b.builds.clone());
        step1(&mut ctx, &b).unwrap();
        ctx.state.mark_done(crate::state::Step::Download);
        ctx.state.mark_done(crate::state::Step::System);
        let control = ctx.state.components["sulam-control"].clone();

        let v2 = elf(Arch::X86_64, b"node v2");
        put(&b.builds, "sulam-node", &v2, 0o755);
        later(&mut ctx, &b).unwrap();
        let bin = root.path(paths::BIN_DIR);
        assert_eq!(fs::read(bin.join("sulam-node")).unwrap(), v2);
        assert_eq!(ctx.state.components["sulam-node"].sha256, sha256(&v2));
        assert_eq!(ctx.state.components["sulam-control"], control);
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert_eq!(saved.components["sulam-node"].sha256, sha256(&v2));
        // Its service is to be restarted, recorded for the next run too.
        assert_eq!(saved.restarts, ["sulam-node.service"]);

        // What `install` answers is what the run reports as changed.
        put(&b.builds, "sulam-control", &elf(Arch::X86_64, b"c3"), 0o755);
        let names = pins::own_programs(Role::All);
        let replaced = local::install(&mut ctx, &b.builds, &names, Arch::X86_64).unwrap();
        assert_eq!(replaced, ["sulam-control"]);
        assert_eq!(
            ctx.state.restarts,
            [
                "sulam-node.service",
                "sulam-eravon.service",
                "sulam-control.service"
            ]
        );
        let replaced = local::install(&mut ctx, &b.builds, &names, Arch::X86_64).unwrap();
        assert!(replaced.is_empty());

        // Without --binaries a later run keeps them and installs nothing.
        ctx.binaries = None;
        let before = ctx.state.components.clone();
        later(&mut ctx, &b).unwrap();
        assert_eq!(ctx.state.components, before);
    }

    #[test]
    fn without_binaries_a_resumed_step_1_keeps_the_local_builds() {
        let b = bench("local-kept");
        let root = b.t.root();
        let mut ctx = ctx_all(&root, Network::Sepolia);
        ctx.binaries = Some(b.builds.clone());
        step1(&mut ctx, &b).unwrap();
        // Step 1 is run again (as by --resume) without --binaries.
        ctx.binaries = None;
        put(
            &b.builds,
            "sulam-node",
            &elf(Arch::X86_64, b"ignored"),
            0o755,
        );
        let before = ctx.state.components.clone();
        step1(&mut ctx, &b).unwrap();
        assert_eq!(ctx.state.components, before);

        // A local build changed on disk since is not run unchecked.
        fs::write(root.path(paths::BIN_DIR).join("sulam-node"), b"tampered").unwrap();
        let e = step1(&mut ctx, &b).unwrap_err();
        assert!(e.starts_with("sulam-node: the local build at"), "{e}");
        assert!(e.contains("pass --binaries <dir>"), "{e}");
    }

    /// A node whose step 1 installed its programs (sulam-node from
    /// `--binaries`, the rest pinned) and whose step 2 is done.
    fn installed_node(b: &Bench, root: &crate::paths::Root) -> State {
        let runner = Box::leak(Box::new(crate::runner::DryRun));
        let mut ctx = Ctx::for_test(root, State::new(Role::Node, Network::Sepolia, None), runner);
        ctx.binaries = Some(b.builds.clone());
        step1(&mut ctx, b).unwrap();
        // A first install replaces nothing: no service runs yet.
        assert!(ctx.state.restarts.is_empty());
        ctx.state.mark_done(crate::state::Step::Download);
        ctx.state.mark_done(crate::state::Step::System);
        ctx.state.mark_done(crate::state::Step::Start);
        ctx.state.mark_done(crate::state::Step::Done);
        // Step 10 recorded what it wrote: a later run reopens nothing.
        ctx.state.start_settings = Some(crate::install::start_settings(
            Role::Node,
            &crate::config::Config::default(),
        ));
        ctx.save().unwrap();
        ctx.state
    }

    /// Runs `sulam install` again with `--binaries`, where every command
    /// succeeds unless `fail`s; answers the commands run.
    fn rerun(
        b: &Bench,
        root: &crate::paths::Root,
        state: State,
        fail: &'static str,
    ) -> Result<Vec<String>, String> {
        use crate::runner::{Output, Script};
        let mut r = Script::new(move |c| Output::code(if c == fail { 1 } else { 0 }, ""));
        crate::install::run_with(
            state,
            root,
            &mut r,
            (Some(b.builds.clone()), false, None, Default::default()),
            |ctx| later(ctx, b),
            |_| Ok(()),
            |s, _| -> Result<(), String> { panic!("{s} ran again") },
        )
        .map_err(|e| e.to_string())?;
        Ok(r.calls)
    }

    #[test]
    fn a_changed_build_from_binaries_restarts_its_service() {
        let b = bench("local-restart");
        let root = b.t.root();
        let state = installed_node(&b, &root);
        put(
            &b.builds,
            "sulam-node",
            &elf(Arch::X86_64, b"node v2"),
            0o755,
        );
        let calls = rerun(&b, &root, state, "").unwrap();
        assert_eq!(calls, ["systemctl try-restart sulam-node.service"]);
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert!(saved.restarts.is_empty());

        // The same build again: nothing to restart.
        let calls = rerun(&b, &root, saved, "").unwrap();
        assert!(calls.is_empty(), "{calls:?}");
    }

    #[test]
    fn a_failed_restart_stops_the_run_and_the_next_run_tries_again() {
        const RESTART: &str = "systemctl try-restart sulam-node.service";
        let b = bench("local-restart-fail");
        let root = b.t.root();
        let state = installed_node(&b, &root);
        let v2 = elf(Arch::X86_64, b"node v2");
        put(&b.builds, "sulam-node", &v2, 0o755);
        let e = rerun(&b, &root, state, RESTART).unwrap_err();
        assert!(e.starts_with("could not restart sulam-node.service"), "{e}");
        assert!(e.contains("sulam install --resume"), "{e}");
        // The new program stays; the restart is still asked for.
        let bin = root.path(paths::BIN_DIR);
        assert_eq!(fs::read(bin.join("sulam-node")).unwrap(), v2);
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert_eq!(saved.restarts, ["sulam-node.service"]);

        // The build is the same now, but the next run restarts it.
        let calls = rerun(&b, &root, saved, "").unwrap();
        assert_eq!(calls, [RESTART]);
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert!(saved.restarts.is_empty());
    }

    #[test]
    fn a_new_pinned_xray_and_node_build_restart_the_node_once() {
        let b = bench("pinned-restart");
        let root = b.t.root();
        let mut state = installed_node(&b, &root);
        // An older release's Xray is installed; the pins name a newer one.
        let bin = root.path(paths::BIN_DIR);
        fs::write(bin.join("xray"), elf(Arch::X86_64, b"xray 8")).unwrap();
        state.components.get_mut("xray").unwrap().version = "8".into();
        state.unmark_done(crate::state::Step::Download);
        put(
            &b.builds,
            "sulam-node",
            &elf(Arch::X86_64, b"node v2"),
            0o755,
        );
        let runner = Box::leak(Box::new(crate::runner::DryRun));
        let mut ctx = Ctx::for_test(&root, state, runner);
        ctx.binaries = Some(b.builds.clone());
        step1(&mut ctx, &b).unwrap();
        assert_eq!(fs::read(bin.join("xray")).unwrap(), b.third[1].1);
        assert_eq!(ctx.state.restarts, ["sulam-node.service"]);

        // After step 2: one restart for both programs.
        let mut r = crate::runner::Script::new(|_| crate::runner::Output::code(0, ""));
        let mut ctx = Ctx::for_test(&root, ctx.state.clone(), &mut r);
        crate::system::restart::pending(&mut ctx).unwrap();
        drop(ctx);
        assert_eq!(r.calls, ["systemctl try-restart sulam-node.service"]);
    }

    // A later run (after step 1 is done) checks the pinned downloads again.

    /// A finished install of role all on Sepolia, with Eravon 0.1.4 from
    /// its pin, local builds from `--binaries` and a seller home made with
    /// that Eravon. The runner answers every command with success.
    fn finished_with_eravon_0_1_4<'a>(b: &mut Bench, root: &'a crate::paths::Root) -> Ctx<'a> {
        b.repin("eravon", "0.1.4", &elf(Arch::X86_64, b"eravon 0.1.4"), "");
        let runner = Box::leak(Box::new(crate::runner::Script::ok()));
        let mut ctx = Ctx::for_test(root, State::new(Role::All, Network::Sepolia, None), runner);
        ctx.binaries = Some(b.builds.clone());
        step1(&mut ctx, b).unwrap();
        for &s in crate::state::Step::for_role(Role::All) {
            ctx.state.mark_done(s);
        }
        ctx.save().unwrap();
        let data = root.path(paths::ERAVON_DATA);
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("vault.bin"), b"sealed").unwrap();
        ctx
    }

    /// The Eravon backups next to the data root.
    fn eravon_backups(root: &crate::paths::Root) -> Vec<String> {
        let data = root.path(paths::ERAVON_DATA);
        fs::read_dir(data.parent().unwrap())
            .unwrap()
            .filter_map(|e| {
                let n = e.unwrap().file_name().to_string_lossy().into_owned();
                n.starts_with("eravon.0.1.4-backup-").then_some(n)
            })
            .collect()
    }

    /// The programs in /opt/sulam/bin, by name.
    fn programs_on_disk(root: &crate::paths::Root) -> Vec<(String, Vec<u8>)> {
        let mut v: Vec<_> = fs::read_dir(root.path(paths::BIN_DIR))
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (
                    e.file_name().to_string_lossy().into_owned(),
                    fs::read(e.path()).unwrap(),
                )
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_later_run_upgrades_eravon_to_a_new_pin_with_a_yes_and_a_backup() {
        let mut b = bench("later-eravon-yes");
        let root = b.t.root();
        let mut ctx = finished_with_eravon_0_1_4(&mut b, &root);
        let new = elf(Arch::X86_64, b"eravon 0.1.5");
        b.repin("eravon", "0.1.5", &new, "");
        ctx.config.eravon.upgrade = Some(true);

        later(&mut ctx, &b).unwrap();
        let bin = root.path(paths::BIN_DIR);
        assert_eq!(fs::read(bin.join("eravon")).unwrap(), new);
        assert_eq!(ctx.state.components["eravon"].version, "0.1.5");
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert_eq!(saved.components["eravon"].version, "0.1.5");
        let backups = eravon_backups(&root);
        assert_eq!(backups.len(), 1, "{backups:?}");
        let copy = root
            .path(paths::ERAVON_DATA)
            .parent()
            .unwrap()
            .join(&backups[0]);
        assert_eq!(fs::read(copy.join("vault.bin")).unwrap(), b"sealed");

        // The next run finds it in place: nothing asked, copied or fetched.
        ctx.config.eravon.upgrade = None;
        fs::remove_dir_all(&b.served).unwrap();
        later(&mut ctx, &b).unwrap();
        assert_eq!(eravon_backups(&root).len(), 1);
    }

    #[test]
    fn without_the_upgrade_yes_a_later_run_replaces_no_program() {
        let mut b = bench("later-eravon-no");
        let root = b.t.root();
        let mut ctx = finished_with_eravon_0_1_4(&mut b, &root);
        let eravon = elf(Arch::X86_64, b"eravon 0.1.5");
        b.repin("eravon", "0.1.5", &eravon, "");
        let xray = elf(Arch::X86_64, b"xray 10");
        b.repin("xray", "10", &xray, "");
        let node = elf(Arch::X86_64, b"node v2");
        put(&b.builds, "sulam-node", &node, 0o755);
        let before = programs_on_disk(&root);
        let components = ctx.state.components.clone();

        // No terminal (the test's), no eravon.upgrade.
        let e = later(&mut ctx, &b).unwrap_err();
        assert!(e.contains("eravon.upgrade = true"), "{e}");
        assert_eq!(programs_on_disk(&root), before);
        assert_eq!(ctx.state.components, components);
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert_eq!(saved.components, components);
        assert!(saved.restarts.is_empty(), "{:?}", saved.restarts);
        assert!(eravon_backups(&root).is_empty());

        // Agreed: the downloads verified before are not fetched again, and
        // everything is put in place.
        fs::remove_dir_all(&b.served).unwrap();
        ctx.config.eravon.upgrade = Some(true);
        later(&mut ctx, &b).unwrap();
        let bin = root.path(paths::BIN_DIR);
        assert_eq!(fs::read(bin.join("eravon")).unwrap(), eravon);
        assert_eq!(fs::read(bin.join("xray")).unwrap(), xray);
        assert_eq!(fs::read(bin.join("sulam-node")).unwrap(), node);
        assert_eq!(ctx.state.restarts, ["sulam-node.service"]);
        assert_eq!(eravon_backups(&root).len(), 1);
    }

    #[test]
    fn a_later_run_installs_a_new_xray_pin_with_its_geo_data_and_restarts_the_node_once() {
        let mut b = bench("later-xray-geo");
        let root = b.t.root();
        let state = installed_node(&b, &root);
        let bin = root.path(paths::BIN_DIR);
        assert!(!bin.join("geoip.dat").exists());

        let program = elf(Arch::X86_64, b"xray 10");
        let (geoip, geosite) = (b"geoip 10".to_vec(), b"geosite 10".to_vec());
        let zip = xray_zip(&program, &geoip, &geosite);
        let extra = format!(
            ", archive = \"zip\", member = \"xray\", member_sha256 = \"{}\", \
             assets = {{ \"geoip.dat\" = \"{}\", \"geosite.dat\" = \"{}\" }}",
            sha256(&program),
            sha256(&geoip),
            sha256(&geosite)
        );
        b.repin("xray", "10", &zip, &extra);
        put(
            &b.builds,
            "sulam-node",
            &elf(Arch::X86_64, b"node v2"),
            0o755,
        );

        let calls = rerun(&b, &root, state, "").unwrap();
        assert_eq!(fs::read(bin.join("xray")).unwrap(), program);
        assert_eq!(fs::read(bin.join("geoip.dat")).unwrap(), geoip);
        assert_eq!(fs::read(bin.join("geosite.dat")).unwrap(), geosite);
        // Xray, its data and the node build: one restart of the node.
        assert_eq!(calls, ["systemctl try-restart sulam-node.service"]);
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert_eq!(saved.components["xray"].version, "10");
        assert!(saved.restarts.is_empty());

        // Again: nothing to fetch or restart.
        fs::remove_dir_all(&b.served).unwrap();
        let calls = rerun(&b, &root, saved, "").unwrap();
        assert!(calls.is_empty(), "{calls:?}");
    }

    #[test]
    fn a_later_run_with_nothing_changed_fetches_and_restarts_nothing() {
        let b = bench("later-nothing");
        let root = b.t.root();
        let state = installed_node(&b, &root);
        let before = programs_on_disk(&root);
        // Nothing could be fetched now.
        fs::remove_dir_all(&b.served).unwrap();
        let calls = rerun(&b, &root, state.clone(), "").unwrap();
        assert!(calls.is_empty(), "{calls:?}");
        assert_eq!(programs_on_disk(&root), before);
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert_eq!(saved.components, state.components);
        assert!(saved.restarts.is_empty());
    }

    #[test]
    fn a_failed_download_on_a_later_run_replaces_nothing_and_the_next_run_tries_again() {
        let mut b = bench("later-fetch-fail");
        let root = b.t.root();
        let state = installed_node(&b, &root);
        let before = programs_on_disk(&root);
        // A new Xray is pinned, but cannot be fetched yet.
        let xray = elf(Arch::X86_64, b"xray 10");
        let file = b.served.join("xray-10");
        b.set_pin("xray", "10", &file, &sha256(&xray), "");
        let node = elf(Arch::X86_64, b"node v2");
        put(&b.builds, "sulam-node", &node, 0o755);

        let e = rerun(&b, &root, state.clone(), "").unwrap_err();
        assert!(
            e.starts_with(
                "Step 1 (Download and verify) failed while checking its programs again: "
            ),
            "{e}"
        );
        assert!(e.contains("xray 10: the download failed"), "{e}");
        assert!(e.contains("sulam install --resume"), "{e}");
        assert_eq!(programs_on_disk(&root), before);
        let saved = State::load(&root.path(paths::STATE)).unwrap().unwrap();
        assert_eq!(saved.components, state.components);
        assert!(saved.restarts.is_empty());

        // It can be fetched now.
        fs::write(&file, &xray).unwrap();
        let calls = rerun(&b, &root, saved, "").unwrap();
        let bin = root.path(paths::BIN_DIR);
        assert_eq!(fs::read(bin.join("xray")).unwrap(), xray);
        assert_eq!(fs::read(bin.join("sulam-node")).unwrap(), node);
        assert_eq!(calls, ["systemctl try-restart sulam-node.service"]);
    }

    #[test]
    fn a_program_put_back_by_hand_is_replaced_by_the_recorded_build() {
        let b = bench("local-put-back");
        let root = b.t.root();
        let mut ctx = ctx_all(&root, Network::Sepolia);
        ctx.binaries = Some(b.builds.clone());
        step1(&mut ctx, &b).unwrap();
        // An older node put back by hand: the record still names the build.
        let dest = root.path(paths::BIN_DIR).join("sulam-node");
        fs::write(&dest, elf(Arch::X86_64, b"node v0")).unwrap();
        let names = pins::own_programs(Role::All);
        let replaced = local::install(&mut ctx, &b.builds, &names, Arch::X86_64).unwrap();
        assert_eq!(replaced, ["sulam-node"]);
        assert_eq!(
            fs::read(&dest).unwrap(),
            fs::read(b.builds.join("sulam-node")).unwrap()
        );
        assert_eq!(ctx.state.restarts, ["sulam-node.service"]);
    }
}
