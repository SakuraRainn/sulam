//! The release manifest, `sulam-release-<version>.toml`, and the check of a
//! release's own pins (docs/design/release.md, "Recording a release in
//! Zikaron").
//!
//! The manifest names every other file of the release with its size and
//! SHA-256, the code hashes of sulam-split and its factory, the factory's
//! address, what the release accepts per chain,
//! and the upstream pins. It is written in a fixed order, with no time and
//! no path of the machine that wrote it: the same inputs give the same
//! bytes.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use toml::{Table, Value};

/// Sulam's programs, in the order the manifest lists them.
pub const PROGRAMS: [&str; 3] = ["sulam", "sulam-control", "sulam-node"];

/// The architectures, in order, with their Rust targets.
pub const ARCHES: [(&str, &str); 2] = [
    ("x86_64", "x86_64-unknown-linux-musl"),
    ("aarch64", "aarch64-unknown-linux-musl"),
];

/// The commands release/build.sh runs to make the files (a test checks that
/// build.sh holds each of them).
pub const BUILD_COMMANDS: [&str; 7] = [
    "cargo build --release --locked --target x86_64-unknown-linux-musl -p sulam-installer -p sulam-control -p sulam-node",
    "cargo build --release --locked --target aarch64-unknown-linux-musl -p sulam-installer -p sulam-control -p sulam-node",
    "forge build --root contracts/split",
    "forge inspect --root contracts/split SulamSplit deployedBytecode",
    "forge inspect --root contracts/split SulamSplit bytecode",
    "forge inspect --root contracts/split SulamSplitFactory deployedBytecode",
    "forge inspect --root contracts/split SulamSplitFactory bytecode",
];

/// The deterministic CREATE2 deployer the factory is deployed through, with
/// the salt 0, so it has the same address on every chain
/// (docs/design/split-factory.md, "What the factory is").
pub const CREATE2_DEPLOYER: &str = "0x4e59b44847b379578588920cA78FbF26c0B4956C";

/// The address CREATE2 gives `initcode` deployed by [`CREATE2_DEPLOYER`]
/// with the salt 0, checksummed (EIP-55).
pub fn factory_address(initcode: &[u8]) -> String {
    let mut pre = Vec::with_capacity(85);
    pre.push(0xff);
    pre.extend_from_slice(&sulam_core::eth::parse_address(CREATE2_DEPLOYER).expect("an address"));
    pre.extend_from_slice(&[0; 32]);
    pre.extend_from_slice(&sulam_core::eth::keccak256(initcode));
    let h = sulam_core::eth::keccak256(&pre);
    let mut a = [0; 20];
    a.copy_from_slice(&h[12..]);
    sulam_core::eth::checksum(&a)
}

/// Programs whose pins the manifest copies: every table of
/// release-pins.toml but Sulam's own, whose files the manifest lists.
const OWN_PINS: [&str; 2] = ["sulam-control", "sulam-node"];

/// The settings of contracts/split/foundry.toml the manifest copies, in order.
const SPLIT_SETTINGS: [&str; 7] = [
    "solc",
    "evm_version",
    "optimizer",
    "optimizer_runs",
    "via_ir",
    "bytecode_hash",
    "cbor_metadata",
];

/// Files in the assets folder the manifest does not list.
const NOT_LISTED: [&str; 2] = ["SHA256SUMS", "BUILD-INFO.txt"];

/// One file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    /// What it is: a program's name, `split-runtime`, `split-initcode`,
    /// `split-factory-runtime`, `split-factory-initcode`, `release-pins`, `defaults` or `changeable`.
    pub kind: &'static str,
    pub arch: Option<&'static str>,
}

pub fn program_file(program: &str, version: &str, arch: &str) -> String {
    format!("{program}-{version}-linux-{arch}")
}

pub fn manifest_file(version: &str) -> String {
    format!("sulam-release-{version}.toml")
}

/// Every file the manifest lists, in its order, for the architectures
/// `arches`.
pub fn assets(version: &str, arches: &[&'static str]) -> Vec<Asset> {
    let mut v = Vec::new();
    for p in PROGRAMS {
        for (arch, _) in ARCHES {
            if arches.contains(&arch) {
                v.push(Asset {
                    name: program_file(p, version, arch),
                    kind: p,
                    arch: Some(arch),
                });
            }
        }
    }
    for (kind, name) in [
        (
            "split-runtime",
            format!("sulam-split-{version}.runtime.bin"),
        ),
        (
            "split-initcode",
            format!("sulam-split-{version}.initcode.bin"),
        ),
        (
            "split-factory-runtime",
            format!("sulam-split-factory-{version}.runtime.bin"),
        ),
        (
            "split-factory-initcode",
            format!("sulam-split-factory-{version}.initcode.bin"),
        ),
        ("release-pins", format!("release-pins-{version}.toml")),
        ("defaults", format!("defaults-{version}.toml")),
        ("changeable", format!("changeable-{version}.toml")),
    ] {
        v.push(Asset {
            name,
            kind,
            arch: None,
        });
    }
    v
}

/// What the manifest is made from.
#[derive(Debug, Clone)]
pub struct Inputs {
    /// `0.1.0`: the tag is `v<version>`.
    pub version: String,
    /// The full SHA-1 of the release commit.
    pub commit: String,
    /// The folder of the built files.
    pub assets: PathBuf,
    /// The top of the repository: flake.lock, contracts/split/foundry.toml
    /// and release/chains.toml are read there.
    pub repo: PathBuf,
    /// `rustc -V`, `cargo -V`, `forge --version` (first line).
    pub rustc: String,
    pub cargo: String,
    pub forge: String,
    /// Architectures with no files in this release, and why.
    pub unavailable: Vec<(String, String)>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn keccak_hex(bytes: &[u8]) -> String {
    format!("0x{}", hex(&sulam_core::eth::keccak256(bytes)))
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// `0x`-prefixed or bare hex text (a trailing newline allowed) to bytes.
pub fn hex_to_bin(text: &str) -> Result<Vec<u8>, String> {
    let t = text.trim();
    let t = t.strip_prefix("0x").unwrap_or(t);
    if t.is_empty() || !t.len().is_multiple_of(2) {
        return Err("hex: an even number of digits is needed".into());
    }
    (0..t.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&t[i..i + 2], 16).map_err(|_| format!("hex: not a digit at {i}"))
        })
        .collect()
}

fn check_version(version: &str) -> Result<(), String> {
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        Ok(())
    } else {
        Err(format!("version {version:?}: expected MAJOR.MINOR.PATCH"))
    }
}

/// A TOML string, quoted and escaped.
fn q(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

/// A TOML key: bare when it can be, else quoted.
fn key(k: &str) -> String {
    if !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        k.to_string()
    } else {
        q(k)
    }
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The architectures whose program files are in `assets`, after checking
/// that each architecture has all of them or none, and that each one with
/// none is named in `unavailable` (and only those).
fn present_arches(
    dir: &Path,
    version: &str,
    unavailable: &[(String, String)],
) -> Result<Vec<&'static str>, String> {
    let mut present = Vec::new();
    for (arch, _) in ARCHES {
        let have: Vec<bool> = PROGRAMS
            .iter()
            .map(|p| dir.join(program_file(p, version, arch)).is_file())
            .collect();
        let named = unavailable.iter().find(|(a, _)| a == arch);
        match (have.iter().all(|h| *h), have.iter().any(|h| *h), named) {
            (true, _, None) => present.push(arch),
            (true, _, Some(_)) => {
                return Err(format!(
                    "{arch} is named unavailable but its files are there"
                ));
            }
            (false, true, _) => {
                return Err(format!("{arch}: some programs are missing, not all"));
            }
            (false, false, Some((_, why))) if !why.trim().is_empty() => {}
            (false, false, _) => {
                return Err(format!(
                    "{arch}: no files; name it with --unavailable {arch}=<reason>"
                ));
            }
        }
    }
    for (arch, _) in unavailable {
        if !ARCHES.iter().any(|(a, _)| a == arch) {
            return Err(format!("unavailable: {arch} is not an architecture"));
        }
    }
    if !present.contains(&"x86_64") {
        return Err("x86_64 files are needed".into());
    }
    Ok(present)
}

/// Every file in `dir` is one the manifest lists, the manifest itself, or
/// one of [`NOT_LISTED`].
fn check_no_strangers(dir: &Path, version: &str, listed: &[Asset]) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mine = manifest_file(version);
    let mut strangers = Vec::new();
    for e in entries {
        let e = e.map_err(|e| e.to_string())?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name != mine
            && !NOT_LISTED.contains(&name.as_str())
            && !listed.iter().any(|a| a.name == name)
        {
            strangers.push(name);
        }
    }
    strangers.sort();
    if strangers.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{}: files a release does not have: {}",
            dir.display(),
            strangers.join(", ")
        ))
    }
}

/// The nixpkgs flake.lock pins: `owner/repo rev`.
fn nixpkgs(repo: &Path) -> Result<String, String> {
    let lock: serde_json::Value = serde_json::from_slice(&read(&repo.join("flake.lock"))?)
        .map_err(|e| format!("flake.lock: {e}"))?;
    let node = lock["nodes"]["root"]["inputs"]["nixpkgs"]
        .as_str()
        .ok_or("flake.lock: no nixpkgs input")?;
    let l = &lock["nodes"][node]["locked"];
    match (l["owner"].as_str(), l["repo"].as_str(), l["rev"].as_str()) {
        (Some(o), Some(r), Some(rev)) => Ok(format!("{o}/{r} {rev}")),
        _ => Err("flake.lock: nixpkgs has no owner, repo and rev".into()),
    }
}

fn parse(text: &str, what: &str) -> Result<Table, String> {
    toml::from_str(text).map_err(|e| format!("{what}: {e}"))
}

/// One line of the manifest: `name = value`.
fn line(out: &mut String, k: &str, v: &str) {
    let _ = writeln!(out, "{} = {v}", key(k));
}

/// An inline table with the keys `order`, exactly, all strings.
fn inline(t: &Value, order: &[&str], what: &str) -> Result<String, String> {
    let t = t.as_table().ok_or(format!("{what}: not a table"))?;
    if t.len() != order.len() || order.iter().any(|k| !t.contains_key(*k)) {
        return Err(format!("{what}: expected the keys {}", order.join(", ")));
    }
    let parts: Result<Vec<String>, String> = order
        .iter()
        .map(|k| {
            t[*k]
                .as_str()
                .map(|s| format!("{} = {}", key(k), q(s)))
                .ok_or(format!("{what}.{k}: not a string"))
        })
        .collect();
    Ok(format!("{{ {} }}", parts?.join(", ")))
}

/// The `[[chain]]` tables of release/chains.toml, in its order.
fn chains(out: &mut String, text: &str) -> Result<(), String> {
    let c = parse(text, "release/chains.toml")?;
    if c.get("format").and_then(Value::as_str) != Some("sulam.chains/1") {
        return Err("release/chains.toml: format is not sulam.chains/1".into());
    }
    let list = c
        .get("chain")
        .and_then(Value::as_array)
        .ok_or("release/chains.toml: no [[chain]]")?;
    for ch in list {
        let net = ch
            .get("network")
            .and_then(Value::as_str)
            .ok_or("chain: no network")?;
        let at = format!("chain {net}");
        out.push_str("\n[[chain]]\n");
        line(out, "network", &q(net));
        let name = ch
            .get("name")
            .and_then(Value::as_str)
            .ok_or(format!("{at}: no name"))?;
        line(out, "name", &q(name));
        let id = ch
            .get("chain_id")
            .and_then(Value::as_integer)
            .ok_or(format!("{at}: no chain_id"))?;
        line(out, "chain_id", &id.to_string());
        for (list_key, order) in [
            ("tokens", &["symbol", "address"][..]),
            ("maintainers", &["name", "address"][..]),
            (
                "eravon",
                &["logic", "proxy_code_hash", "logic_initcode_hash"][..],
            ),
        ] {
            let items = ch
                .get(list_key)
                .and_then(Value::as_array)
                .filter(|a| !a.is_empty())
                .ok_or(format!("{at}: no {list_key}"))?;
            let mut s = String::from("[\n");
            for (i, it) in items.iter().enumerate() {
                let _ = writeln!(
                    s,
                    "  {},",
                    inline(it, order, &format!("{at}.{list_key}[{i}]"))?
                );
            }
            s.push(']');
            line(out, list_key, &s);
        }
        let known = [
            "network",
            "name",
            "chain_id",
            "tokens",
            "maintainers",
            "eravon",
        ];
        if let Some(k) = ch
            .as_table()
            .unwrap()
            .keys()
            .find(|k| !known.contains(&k.as_str()))
        {
            return Err(format!("{at}: unknown key {k}"));
        }
    }
    Ok(())
}

/// The upstream pins of `pins`, every program but Sulam's own, by name.
fn pins(out: &mut String, pins: &Table) -> Result<(), String> {
    for (name, t) in pins {
        if OWN_PINS.contains(&name.as_str()) {
            continue;
        }
        let t = t
            .as_table()
            .ok_or(format!("release-pins: {name} is not a table"))?;
        let _ = writeln!(out, "\n[pins.{}]", key(name));
        for (k, v) in t {
            line(out, k, &v.to_string());
        }
    }
    Ok(())
}

/// The manifest's text.
pub fn manifest(i: &Inputs) -> Result<String, String> {
    check_version(&i.version)?;
    if i.commit.len() != 40 || !i.commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("commit {:?}: expected a full SHA-1", i.commit));
    }
    for (what, s) in [
        ("rustc", &i.rustc),
        ("cargo", &i.cargo),
        ("forge", &i.forge),
    ] {
        if s.trim().is_empty() || s.contains('\n') {
            return Err(format!("{what}: one line of version text is needed"));
        }
    }
    let present = present_arches(&i.assets, &i.version, &i.unavailable)?;
    let listed = assets(&i.version, &present);
    check_no_strangers(&i.assets, &i.version, &listed)?;

    let mut out = String::new();
    out.push_str(
        "# The manifest of a Sulam release (docs/design/release.md, \"Recording a release in Zikaron\").\n\
         # Written by release/manifest; recorded in Zikaron with the files it names.\n",
    );
    line(&mut out, "format", &q("sulam.release/1"));
    line(&mut out, "version", &q(&i.version));
    line(&mut out, "tag", &q(&format!("v{}", i.version)));
    line(&mut out, "commit", &q(&i.commit.to_ascii_lowercase()));

    out.push_str("\n[build]\n");
    line(&mut out, "rustc", &q(i.rustc.trim()));
    line(&mut out, "cargo", &q(i.cargo.trim()));
    line(&mut out, "nixpkgs", &q(&nixpkgs(&i.repo)?));
    let targets: Vec<String> = ARCHES
        .iter()
        .filter(|(a, _)| present.contains(a))
        .map(|(_, t)| q(t))
        .collect();
    line(&mut out, "targets", &format!("[{}]", targets.join(", ")));
    let mut cmds = String::from("[\n");
    for c in BUILD_COMMANDS {
        let used = ARCHES
            .iter()
            .all(|(a, t)| present.contains(a) || !c.contains(t));
        if used {
            let _ = writeln!(cmds, "  {},", q(c));
        }
    }
    cmds.push(']');
    line(&mut out, "commands", &cmds);

    out.push_str("\n[build.split]\n");
    line(&mut out, "forge", &q(i.forge.trim()));
    let foundry = parse(
        &read_text(&i.repo.join("contracts/split/foundry.toml"))?,
        "contracts/split/foundry.toml",
    )?;
    let profile = foundry
        .get("profile")
        .and_then(|p| p.get("default"))
        .and_then(Value::as_table)
        .ok_or("contracts/split/foundry.toml: no [profile.default]")?;
    for s in SPLIT_SETTINGS {
        let v = profile
            .get(s)
            .ok_or(format!("contracts/split/foundry.toml: no {s}"))?;
        line(&mut out, s, &v.to_string());
    }

    if !i.unavailable.is_empty() {
        out.push_str("\n[unavailable]\n");
        for (arch, _) in ARCHES {
            if let Some((_, why)) = i.unavailable.iter().find(|(a, _)| a == arch) {
                line(&mut out, arch, &q(why.trim()));
            }
        }
    }

    let mut runtime = None;
    let mut initcode = None;
    let mut factory_runtime = None;
    let mut factory_initcode = None;
    let mut pins_table = None;
    for a in &listed {
        let bytes = read(&i.assets.join(&a.name))?;
        out.push_str("\n[[file]]\n");
        line(&mut out, "name", &q(&a.name));
        line(&mut out, "kind", &q(a.kind));
        if let Some(arch) = a.arch {
            line(&mut out, "arch", &q(arch));
        }
        line(&mut out, "size", &bytes.len().to_string());
        line(&mut out, "sha256", &q(&sha256_hex(&bytes)));
        match a.kind {
            "split-runtime" => runtime = Some(keccak_hex(&bytes)),
            "split-initcode" => initcode = Some(keccak_hex(&bytes)),
            "split-factory-runtime" => factory_runtime = Some(keccak_hex(&bytes)),
            "split-factory-initcode" => {
                factory_initcode = Some((keccak_hex(&bytes), factory_address(&bytes)));
            }
            "release-pins" => {
                let text = String::from_utf8(bytes).map_err(|_| "release-pins: not UTF-8")?;
                pins_table = Some(parse(&text, &a.name)?);
            }
            "defaults" | "changeable" => {
                let text =
                    String::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8", a.name))?;
                parse(&text, &a.name)?;
            }
            _ => {}
        }
    }

    out.push_str("\n[split]\n");
    out.push_str(
        "# keccak-256 of the runtime code (what eth_getCode gives) and of the creation code.\n",
    );
    line(
        &mut out,
        "code_hash",
        &q(&runtime.ok_or("no split runtime")?),
    );
    line(
        &mut out,
        "initcode_keccak",
        &q(&initcode.ok_or("no split initcode")?),
    );
    let (factory_init_hash, factory) = factory_initcode.ok_or("no split factory initcode")?;
    out.push_str(
        "# The factory: its address (CREATE2 by 0x4e59b44847b379578588920cA78FbF26c0B4956C, salt 0)\n\
         # and the keccak-256 of its runtime and creation code.\n",
    );
    line(&mut out, "factory", &q(&factory));
    line(
        &mut out,
        "factory_runtime_hash",
        &q(&factory_runtime.ok_or("no split factory runtime")?),
    );
    line(&mut out, "factory_initcode_hash", &q(&factory_init_hash));

    chains(&mut out, &read_text(&i.repo.join("release/chains.toml"))?)?;
    pins(&mut out, &pins_table.ok_or("no release pins")?)?;
    Ok(out)
}

/// The pins of `pins_text` for sulam-control and sulam-node name this
/// version, and the hashes and names of the files in `assets`; an
/// architecture with no files must be `unavailable` there.
pub fn check_pins(version: &str, assets: &Path, pins_text: &str) -> Result<(), String> {
    check_version(version)?;
    let pins = parse(pins_text, "release-pins.toml")?;
    let mut wrong = Vec::new();
    for program in OWN_PINS {
        let Some(t) = pins.get(program).and_then(Value::as_table) else {
            wrong.push(format!("{program}: not pinned"));
            continue;
        };
        if t.get("version").and_then(Value::as_str) != Some(version) {
            wrong.push(format!("{program}: version is not {version}"));
        }
        for (arch, _) in ARCHES {
            let name = program_file(program, version, arch);
            let path = assets.join(&name);
            let unavailable = t
                .get("unavailable")
                .and_then(|u| u.get(arch))
                .and_then(Value::as_str);
            if !path.is_file() {
                if unavailable.is_none() {
                    wrong.push(format!("{program}.{arch}: no {name}, and not unavailable"));
                }
                continue;
            }
            if unavailable.is_some() {
                wrong.push(format!("{program}.{arch}: built, but pinned unavailable"));
            }
            let Some(pin) = t.get(arch) else {
                wrong.push(format!("{program}.{arch}: no pin"));
                continue;
            };
            let sha = sha256_hex(&read(&path)?);
            if pin.get("sha256").and_then(Value::as_str) != Some(sha.as_str()) {
                wrong.push(format!(
                    "{program}.{arch}: the pinned sha256 is not {name}'s ({sha})"
                ));
            }
            let url = pin.get("url").and_then(Value::as_str).unwrap_or("");
            if !url.ends_with(&format!("/v{version}/{name}")) {
                wrong.push(format!(
                    "{program}.{arch}: the url does not end in /v{version}/{name}"
                ));
            }
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(wrong.join("\n"))
    }
}

/// The architectures release-pins.toml marks `unavailable` for Sulam's
/// own programs, with the reason: `(arch, reason)`. sulam-control and
/// sulam-node must agree, since build.sh builds both or neither.
pub fn pinned_unavailable(pins_text: &str) -> Result<Vec<(String, String)>, String> {
    let pins = parse(pins_text, "release-pins.toml")?;
    let of = |program: &str| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = ARCHES
            .iter()
            .filter_map(|(arch, _)| {
                pins.get(program)
                    .and_then(|t| t.get("unavailable"))
                    .and_then(|u| u.get(*arch))
                    .and_then(Value::as_str)
                    .map(|why| (arch.to_string(), why.to_string()))
            })
            .collect();
        v.sort();
        v
    };
    let control = of(OWN_PINS[0]);
    let node = of(OWN_PINS[1]);
    let arches = |v: &[(String, String)]| v.iter().map(|(a, _)| a.clone()).collect::<Vec<_>>();
    if arches(&control) != arches(&node) {
        return Err(
            "release-pins.toml: sulam-control and sulam-node mark other architectures unavailable"
                .into(),
        );
    }
    if control.iter().any(|(a, _)| a == "x86_64") {
        return Err("release-pins.toml: x86_64 cannot be unavailable".into());
    }
    Ok(control)
}

/// Where a release's manifest was recorded: the ledger entry, the key that
/// anchored it and the block of that transaction on Ethereum mainnet.
pub struct Anchor<'a> {
    pub entry: &'a str,
    pub by: &'a str,
    pub block: u64,
}

fn hex_word(s: &str, digits: usize, what: &str) -> Result<String, String> {
    let ok = s
        .strip_prefix("0x")
        .is_some_and(|h| h.len() == digits && h.bytes().all(|b| b.is_ascii_hexdigit()));
    if !ok {
        return Err(format!("{what}: 0x and {digits} hex digits"));
    }
    Ok(s.to_ascii_lowercase())
}

/// A recorded release as sulam-check bundles it: one object for the list in
/// apps/check/src/core/recorded.ts (docs/design/check.md, "What it needs
/// from the release record"). The defaults must be the file the manifest
/// names. That the entry holds this manifest is release/verify-record.sh's
/// check, not this one's.
pub fn check_record(manifest: &str, defaults: &str, at: &Anchor) -> Result<String, String> {
    let entry = hex_word(at.entry, 64, "--entry")?;
    let by = hex_word(at.by, 40, "--by")?;
    let m = parse(manifest, "the manifest")?;
    let d = parse(defaults, "the defaults")?;
    let get = |t: &Table, path: &[&str]| -> Result<Value, String> {
        let missing = || format!("{} is missing", path.join("."));
        let (first, rest) = path.split_first().ok_or_else(missing)?;
        let mut v = t.get(*first).ok_or_else(missing)?;
        for k in rest {
            v = v.get(*k).ok_or_else(missing)?;
        }
        Ok(v.clone())
    };
    let text = |v: Value, what: &str| {
        v.as_str()
            .map(str::to_string)
            .ok_or(format!("{what} is not a text"))
    };
    let int = |v: Value, what: &str| v.as_integer().ok_or(format!("{what} is not a number"));
    if text(get(&m, &["format"])?, "format")? != "sulam.release/1" {
        return Err("the manifest has another format".into());
    }
    let list = |t: &Value, k: &str| -> Result<Vec<Value>, String> {
        t.get(k)
            .and_then(Value::as_array)
            .cloned()
            .ok_or(format!("{k} is not a list"))
    };
    let field = |t: &Value, k: &str| -> Result<String, String> {
        t.get(k)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or(format!("{k} is not a text"))
    };
    let whole = Value::Table(m.clone());
    let sum = sha256_hex(defaults.as_bytes());
    let named = list(&whole, "file")?.iter().any(|f| {
        f.get("kind").and_then(Value::as_str) == Some("defaults")
            && f.get("sha256").and_then(Value::as_str) == Some(&sum)
    });
    if !named {
        return Err("the defaults are not the file the manifest names".into());
    }
    let levels = list(&get(&d, &["terms"])?, "refund_levels_percent")?;
    let last = levels
        .last()
        .and_then(Value::as_integer)
        .ok_or("refund_levels_percent has no last level")?;
    let mut chains = serde_json::Map::new();
    for c in list(&whole, "chain")? {
        let addresses = |k: &str, of: &str| -> Result<Vec<String>, String> {
            list(&c, k)?.iter().map(|t| field(t, of)).collect()
        };
        let mut maintainers = Vec::new();
        for x in list(&c, "maintainers")? {
            maintainers.push(
                serde_json::json!({"address": field(&x, "address")?, "name": field(&x, "name")?}),
            );
        }
        chains.insert(
            field(&c, "network")?,
            serde_json::json!({
                "tokens": addresses("tokens", "address")?,
                "maintainers": maintainers,
                "eravonProxyCodeHashes": addresses("eravon", "proxy_code_hash")?,
            }),
        );
    }
    let split = |k: &str| text(get(&m, &["split", k])?, k);
    let v = serde_json::json!({
        "version": text(get(&m, &["version"])?, "version")?,
        "manifestSha256": sha256_hex(manifest.as_bytes()),
        "entryId": entry,
        "anchoredBy": by,
        "block": at.block,
        "withdrawn": false,
        "splitCodeHash": split("code_hash")?,
        "splitInitcodeKeccak": split("initcode_keccak")?,
        "splitFactory": split("factory")?,
        "minDonationBps": int(get(&d, &["donation", "min_bps"])?, "min_bps")?,
        "confirmWindow": int(get(&d, &["terms", "confirm_window_secs"])?, "confirm_window_secs")?,
        "lastRungBuyerBps": last * 100,
        "chains": chains,
    });
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}
