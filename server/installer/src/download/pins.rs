//! The release pins (`server/installer/release-pins.toml`). The release
//! record they are checked against is in `record.rs`.

use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;

use crate::preflight::Role;

/// The pins compiled into this installer.
pub const RELEASE_PINS: &str = include_str!("../../release-pins.toml");

/// Marks a placeholder pin.
pub const UNPINNED: &str = "UNPINNED";

/// The architectures Sulam runs on (docs/design/installer.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl Arch {
    /// From `std::env::consts::ARCH`.
    pub fn from_std(arch: &str) -> Option<Arch> {
        match arch {
            "x86_64" => Some(Arch::X86_64),
            "aarch64" => Some(Arch::Aarch64),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "aarch64",
        }
    }

    /// The ELF `e_machine` of programs built for this architecture.
    pub fn elf_machine(self) -> u16 {
        match self {
            Arch::X86_64 => 62,   // EM_X86_64
            Arch::Aarch64 => 183, // EM_AARCH64
        }
    }
}

impl fmt::Display for Arch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The programs a role installs, by the names they are installed under.
pub fn programs(role: Role) -> &'static [&'static str] {
    match role {
        Role::All => &["sulam-control", "eravon", "sulam-node", "xray", "hysteria"],
        Role::Control => &["sulam-control", "eravon"],
        Role::Node => &["sulam-node", "xray", "hysteria"],
    }
}

/// Programs step 1 downloads and runs from the downloads folder but does
/// not install: the zikaron command line, which checks the release record
/// (`record.rs`).
pub const TOOLS: [&str; 1] = ["zikaron"];

/// Sulam's own programs: the ones `--binaries <dir>` may take from local
/// builds on Sepolia. Every other program is always downloaded and checked
/// against its pin.
pub const OWN: [&str; 2] = ["sulam-control", "sulam-node"];

/// The programs of Sulam's own that `role` installs.
pub fn own_programs(role: Role) -> Vec<&'static str> {
    programs(role)
        .iter()
        .copied()
        .filter(|p| OWN.contains(p))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Program {
    version: String,
    x86_64: Option<Asset>,
    aarch64: Option<Asset>,
    /// Architectures with no build, and why: `{ aarch64 = "reason" }`.
    #[serde(default)]
    unavailable: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    url: String,
    sha256: String,
    archive: Option<Kind>,
    /// The program's path inside the archive.
    member: Option<String>,
    /// SHA-256 of the program itself; required for `deb` and `tar.gz`.
    member_sha256: Option<String>,
    /// Data files the program reads, taken out of the same archive and
    /// installed next to it: file name in the archive → its SHA-256. Xray's
    /// `geoip.dat` and `geosite.dat` (docs/design/node.md, "Traffic to
    /// China").
    #[serde(default)]
    assets: BTreeMap<String, String>,
}

/// The kinds of archive a program can come in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Zip,
    /// A Debian package; only its `data.tar.gz` is read (see `deb.rs`).
    Deb,
    /// A gzip-compressed tar file, such as Eravon's server archive
    /// `eravon-<ver>-linux-<arch>-musl.tar.gz` (see `tar.rs`).
    #[serde(rename = "tar.gz")]
    TarGz,
}

/// Where the program is inside a downloaded archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archive {
    pub kind: Kind,
    /// Path inside the archive, without a leading `./` or `/`.
    pub member: String,
    /// SHA-256 of the program, lower-case hex, checked before installing.
    pub sha256: Option<String>,
    /// Data files installed next to the program, in name order.
    pub assets: Vec<AssetPin>,
}

/// A data file in a program's archive, installed next to the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetPin {
    /// Its name, at the top of the archive and in the install folder.
    pub name: String,
    /// Its SHA-256, lower-case hex, checked before it is installed.
    pub sha256: String,
}

/// One program to download, for this server's architecture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    pub name: String,
    pub version: String,
    pub arch: Arch,
    pub url: String,
    /// SHA-256 of the downloaded file, lower-case hex.
    pub sha256: String,
    /// Set when the download is an archive holding the program.
    pub archive: Option<Archive>,
}

/// The parsed pins, and the SHA-256 of the text they were parsed from: the
/// release manifest names that hash (docs/design/release.md).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pins(BTreeMap<String, Program>, String);

impl Pins {
    pub fn parse(text: &str) -> Result<Pins, String> {
        toml::from_str(text)
            .map(|p| Pins(p, super::sha256(text.as_bytes())))
            .map_err(|e| format!("release-pins.toml: {e}"))
    }

    /// SHA-256 of the pins file, lower-case hex.
    pub fn file_sha256(&self) -> &str {
        &self.1
    }

    /// The version pinned for `name`; `None` when there is none.
    pub fn version_of(&self, name: &str) -> Option<&str> {
        self.0
            .get(name)
            .map(|p| p.version.as_str())
            .filter(|v| !v.is_empty() && *v != UNPINNED)
    }

    /// The pins for `role` on `arch`. Refuses, naming every problem at once,
    /// if a program the role needs is unpinned, has no build for `arch`, or
    /// has a malformed URL or hash.
    #[cfg(test)]
    pub fn resolve(&self, role: Role, arch: Arch) -> Result<Vec<Pin>, String> {
        self.resolve_except(role, arch, &[])
    }

    /// As [`Pins::resolve`], leaving out the programs in `skip`: Sulam's
    /// own programs when they come from local builds.
    pub fn resolve_except(
        &self,
        role: Role,
        arch: Arch,
        skip: &[&str],
    ) -> Result<Vec<Pin>, String> {
        let mut pins = Vec::new();
        let mut problems = Vec::new();
        for &name in programs(role).iter().filter(|n| !skip.contains(n)) {
            match self.resolve_one(name, arch) {
                Ok(p) => pins.push(p),
                Err(e) => problems.push(format!("  {name}: {e}")),
            }
        }
        if problems.is_empty() {
            Ok(pins)
        } else {
            Err(format!(
                "release-pins.toml cannot be used for role {} on {arch}:\n{}",
                role.name(),
                problems.join("\n")
            ))
        }
    }

    pub(super) fn resolve_one(&self, name: &str, arch: Arch) -> Result<Pin, String> {
        let program = self.0.get(name).ok_or("missing from the file")?;
        if program.version == UNPINNED || program.version.is_empty() {
            return Err(format!(
                "not pinned yet (version = \"{UNPINNED}\"); a release must pin its version, URL and SHA-256"
            ));
        }
        if let Some(why) = program.unavailable.get(arch.name()) {
            return Err(format!("not available on {arch}: {why}"));
        }
        if let Some(other) = program
            .unavailable
            .keys()
            .find(|k| Arch::from_std(k).is_none())
        {
            return Err(format!(
                "unavailable names an unknown architecture {other:?}"
            ));
        }
        let asset = match arch {
            Arch::X86_64 => &program.x86_64,
            Arch::Aarch64 => &program.aarch64,
        }
        .as_ref()
        .ok_or_else(|| format!("no build pinned for {arch}"))?;
        check_url(&asset.url)?;
        let sha256 = check_sha256("sha256", &asset.sha256)?;
        if asset.archive.is_none() && !asset.assets.is_empty() {
            return Err("assets need an archive to take them from".into());
        }
        let assets = asset
            .assets
            .iter()
            .map(|(name, hex)| {
                Ok(AssetPin {
                    name: check_asset_name(name)?,
                    sha256: check_sha256(&format!("assets.{name}"), hex)?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let archive = match (asset.archive, &asset.member, &asset.member_sha256) {
            (None, None, None) => None,
            (None, _, _) => {
                return Err("member needs archive = \"zip\", \"deb\" or \"tar.gz\"".into());
            }
            (Some(kind), None, _) => return Err(format!("archive = {kind:?} needs member")),
            (Some(kind @ (Kind::Deb | Kind::TarGz)), Some(_), None) => {
                return Err(format!("archive = {kind:?} needs member_sha256"));
            }
            (Some(kind), Some(member), inner) => Some(Archive {
                kind,
                member: check_member(member)?,
                sha256: inner
                    .as_deref()
                    .map(|h| check_sha256("member_sha256", h))
                    .transpose()?,
                assets,
            }),
        };
        Ok(Pin {
            name: name.into(),
            version: program.version.clone(),
            arch,
            url: asset.url.clone(),
            sha256,
            archive,
        })
    }
}

fn check_sha256(key: &str, hex: &str) -> Result<String, String> {
    let h = hex.to_ascii_lowercase();
    if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(h)
    } else {
        Err(format!("{key} {hex:?} is not 64 hex digits"))
    }
}

/// A relative path with no `..`; a leading `./` is dropped.
fn check_member(m: &str) -> Result<String, String> {
    let path = m.trim_start_matches("./");
    let bad = path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..");
    if bad {
        Err(format!("member {m:?} must be a relative path to a file"))
    } else {
        Ok(path.to_string())
    }
}

/// A plain file name, installed next to the programs: no folder, and not
/// the name of a program, which it would replace.
fn check_asset_name(name: &str) -> Result<String, String> {
    let ok = check_member(name).is_ok_and(|m| m == name)
        && !name.contains('/')
        && !programs(Role::All).contains(&name)
        && !TOOLS.contains(&name);
    if ok {
        Ok(name.to_string())
    } else {
        Err(format!("asset {name:?} must be a plain file name"))
    }
}

/// HTTPS, a local file, or plain HTTP to this machine only (for tests). The
/// hash is checked whatever the transport; HTTPS keeps what is downloaded
/// from being read on the way.
fn check_url(url: &str) -> Result<(), String> {
    let local_http = ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
        .iter()
        .any(|p| url.starts_with(p));
    if url.starts_with("https://") || url.starts_with("file:///") || local_http {
        Ok(())
    } else if url.is_empty() {
        Err("no URL".into())
    } else {
        Err(format!("URL {url:?} must use https://"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
[sulam-node]
version = "0.1.0"
x86_64 = { url = "https://example.org/sulam-node-x86_64", sha256 = "AA00000000000000000000000000000000000000000000000000000000000000" }
aarch64 = { url = "https://example.org/sulam-node-aarch64", sha256 = "bb00000000000000000000000000000000000000000000000000000000000000" }

[xray]
version = "26.11.9"
x86_64 = { url = "https://example.org/Xray-linux-64.zip", sha256 = "cc00000000000000000000000000000000000000000000000000000000000000", archive = "zip", member = "xray" }

[hysteria]
version = "UNPINNED"
x86_64 = { url = "", sha256 = "" }
"#;

    #[test]
    fn the_shipped_file_parses_and_names_every_program() {
        let pins = Pins::parse(RELEASE_PINS).unwrap();
        for name in programs(Role::All) {
            let p = pins
                .0
                .get(*name)
                .unwrap_or_else(|| panic!("{name} missing"));
            // Each architecture has an entry or a stated reason why not.
            for (arch, asset) in [("x86_64", &p.x86_64), ("aarch64", &p.aarch64)] {
                assert!(
                    asset.is_some() != p.unavailable.contains_key(arch),
                    "{name} on {arch}"
                );
            }
        }
        assert_eq!(pins.0.len(), programs(Role::All).len() + TOOLS.len());
        assert_eq!(
            pins.file_sha256(),
            crate::download::sha256(RELEASE_PINS.as_bytes())
        );
    }

    #[test]
    fn zikaron_is_pinned_from_the_0_2_4_musl_archives_on_both_architectures() {
        let pins = Pins::parse(RELEASE_PINS).unwrap();
        let want = [
            (
                Arch::X86_64,
                "x86_64",
                "18f93e597ced804c290415de13d8af33b6d3d0b56589adc258a68d49d0db2824",
                "df85f47253b6c7a7bc466232493d0607e0aa3cff7b44f3c0238b69b726f4a170",
            ),
            (
                Arch::Aarch64,
                "aarch64",
                "2c53057e7afdc20496aca5dd75647b75f9fecd5140b8d0abb55d5b13039a2cc8",
                "f67e6b31aa718f10bab92b92333670c8c93355d3b9b07c3d718152341d0213f7",
            ),
        ];
        for (arch, name, outer, inner) in want {
            let p = pins.resolve_one("zikaron", arch).unwrap();
            assert_eq!(p.version, "0.2.4");
            assert_eq!(
                p.url,
                format!(
                    "https://github.com/kaptonia/zikaron/releases/download/v0.2.4/zikaron-0.2.4-linux-{name}-musl.tar.gz"
                )
            );
            assert_eq!(p.sha256, outer);
            assert_eq!(
                p.archive,
                Some(Archive {
                    kind: Kind::TarGz,
                    member: format!("zikaron-0.2.4-linux-{name}-musl/zikaron"),
                    sha256: Some(inner.into()),
                    assets: vec![],
                })
            );
        }
        // A tool, never one of the programs a role installs.
        for role in [Role::All, Role::Control, Role::Node] {
            assert!(!programs(role).contains(&"zikaron"));
        }
    }

    #[test]
    fn eravon_is_pinned_from_the_0_1_7_musl_archives_on_both_architectures() {
        let pins = Pins::parse(RELEASE_PINS).unwrap();
        let want = [
            (
                Arch::X86_64,
                "x86_64",
                "a25b110a09f2a5a70a1313effb1ce5d160330a892a48bec3b01e89befcc5cc03",
                "549881ccce9643d8b8c8ff54b630ede7cd601b50bfc29b1228f1926db3c08b5c",
            ),
            (
                Arch::Aarch64,
                "aarch64",
                "c38730c008160a427c1eda926cc829ab2edecafd6f0f38c332adc72f24169a1b",
                "23897f1695fb4b5fcb649c78e291a6088905fa07104aed1490bf082f952cd609",
            ),
        ];
        for (arch, name, outer, inner) in want {
            let p = pins.resolve_one("eravon", arch).unwrap();
            assert_eq!(p.version, "0.1.7");
            assert_eq!(
                p.url,
                format!(
                    "https://github.com/kaptonia/eravon/releases/download/v0.1.7/eravon-0.1.7-linux-{name}-musl.tar.gz"
                )
            );
            assert_eq!(p.sha256, outer);
            assert_eq!(
                p.archive,
                Some(Archive {
                    kind: Kind::TarGz,
                    member: format!("eravon-0.1.7-linux-{name}-musl/eravon"),
                    sha256: Some(inner.into()),
                    assets: vec![],
                })
            );
            // The control role needs nothing more than sulam-control's pin.
            match pins.resolve(Role::Control, arch) {
                Ok(got) => assert!(is_pinned(&pins, "sulam-control"), "{got:?}"),
                Err(e) => {
                    assert!(!is_pinned(&pins, "sulam-control"), "{e}");
                    assert!(e.contains("sulam-control: not pinned yet"), "{e}");
                    assert!(!e.contains("eravon"), "{e}");
                }
            }
        }
    }

    /// Whether the pins file gives `name` a version: Sulam's own programs
    /// are unpinned between releases and pinned when one is built.
    fn is_pinned(pins: &Pins, name: &str) -> bool {
        let v = &pins.0[name].version;
        v != UNPINNED && !v.is_empty()
    }

    /// The shipped file with Sulam's own programs set back to UNPINNED, as
    /// it is between releases.
    fn with_own_unpinned() -> String {
        let mut t: toml::Table = toml::from_str(RELEASE_PINS).unwrap();
        for name in OWN {
            let mut unpinned = toml::Table::new();
            unpinned.insert("version".into(), UNPINNED.into());
            let mut empty = toml::Table::new();
            empty.insert("url".into(), "".into());
            empty.insert("sha256".into(), "".into());
            unpinned.insert("x86_64".into(), empty.clone().into());
            unpinned.insert("aarch64".into(), empty.into());
            t.insert(name.into(), unpinned.into());
        }
        toml::to_string(&t).unwrap()
    }

    #[test]
    fn third_party_programs_are_pinned_and_sulams_own_match_this_version() {
        // Xray, Hysteria and eravon are pinned on both architectures.
        // Sulam's own programs are pinned when a release is built, to that
        // release's version; between releases they are unpinned.
        let pins = Pins::parse(RELEASE_PINS).unwrap();
        let version = env!("CARGO_PKG_VERSION");
        for arch in [Arch::X86_64, Arch::Aarch64] {
            for name in ["xray", "hysteria", "eravon"] {
                let p = pins.resolve_one(name, arch).unwrap();
                assert!(p.url.starts_with("https://github.com/"), "{name}");
            }
            let mut unpinned = Vec::new();
            for name in OWN {
                if !is_pinned(&pins, name) {
                    unpinned.push(name);
                    continue;
                }
                let p = pins.resolve_one(name, arch).unwrap();
                assert_eq!(p.version, version, "{name}");
                assert!(
                    p.url.starts_with("https://")
                        && p.url
                            .ends_with(&format!("/v{version}/{name}-{version}-linux-{arch}")),
                    "{name}: {}",
                    p.url
                );
                assert_eq!(p.sha256.len(), 64, "{name}");
                assert!(p.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{name}");
                assert_eq!(p.archive, None, "{name}");
            }
            match pins.resolve(Role::All, arch) {
                Ok(got) => {
                    assert!(unpinned.is_empty(), "{got:?}");
                    assert_eq!(got.len(), programs(Role::All).len());
                }
                Err(e) => {
                    // Only Sulam's own unpinned programs are refused.
                    assert!(e.contains(&format!("role all on {arch}")), "{e}");
                    let problems: Vec<&str> = e.lines().skip(1).map(str::trim).collect();
                    assert_eq!(problems.len(), unpinned.len(), "{e}");
                    for name in unpinned {
                        let w = format!("{name}: not pinned yet");
                        assert!(
                            problems.iter().any(|p| p.starts_with(&w)),
                            "{w} missing: {e}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn unpinned_own_programs_are_refused_and_nothing_else() {
        // The shipped pins as they are between releases.
        let pins = Pins::parse(&with_own_unpinned()).unwrap();
        for name in OWN {
            assert!(!is_pinned(&pins, name), "{name}");
        }
        for arch in [Arch::X86_64, Arch::Aarch64] {
            let e = pins.resolve(Role::All, arch).unwrap_err();
            assert!(e.contains(&format!("role all on {arch}")), "{e}");
            let problems: Vec<&str> = e.lines().skip(1).map(str::trim).collect();
            let want = [
                "sulam-control: not pinned yet",
                "sulam-node: not pinned yet",
            ];
            assert_eq!(problems.len(), want.len(), "{e}");
            for w in want {
                assert!(
                    problems.iter().any(|p| p.starts_with(w)),
                    "{w} missing: {e}"
                );
            }
            // The control role stops at its own unpinned program only.
            let e = pins.resolve(Role::Control, arch).unwrap_err();
            assert!(e.contains("sulam-control: not pinned yet"), "{e}");
            assert!(!e.contains("eravon"), "{e}");
            let e = pins.resolve(Role::Node, arch).unwrap_err();
            assert_eq!(e.lines().count(), 2, "{e}");
            assert!(e.contains("sulam-node: not pinned yet"), "{e}");
            // Without Sulam's own programs the rest still resolves.
            let got = pins.resolve_except(Role::All, arch, &OWN).unwrap();
            assert_eq!(got.len(), programs(Role::All).len() - OWN.len());
        }
    }

    #[test]
    fn sulams_own_programs_can_be_left_out_and_nothing_else() {
        assert_eq!(own_programs(Role::All), ["sulam-control", "sulam-node"]);
        assert_eq!(own_programs(Role::Control), ["sulam-control"]);
        assert_eq!(own_programs(Role::Node), ["sulam-node"]);
        let pins = Pins::parse(RELEASE_PINS).unwrap();
        let got = pins.resolve_except(Role::All, Arch::X86_64, &OWN).unwrap();
        let names: Vec<&str> = got.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["eravon", "xray", "hysteria"]);
    }

    #[test]
    fn xray_and_hysteria_pins_as_approved() {
        let pins = Pins::parse(RELEASE_PINS).unwrap();
        let x = pins.resolve_one("xray", Arch::X86_64).unwrap();
        assert_eq!(x.version, "v26.11.9");
        assert_eq!(
            x.sha256,
            "b651f7e1d9966ee2c1b1ee1bf8b52c72771824d3065dce96bbc8bcc19ed95f82"
        );
        let a = x.archive.unwrap();
        assert_eq!((a.kind, a.member.as_str()), (Kind::Zip, "xray"));
        assert_eq!(
            a.sha256.as_deref(),
            Some("e87bce586acdb9136aa5b1f1d9c8db9f1ea1d145b6d86368c7f6f662f9f6a66d")
        );
        let x = pins.resolve_one("xray", Arch::Aarch64).unwrap();
        assert_eq!(
            x.archive.clone().unwrap().sha256.as_deref(),
            Some("c2d1e66a130556d32089adcf38202fcb6f9027e41fb456cc2cda9a5fabdc093a")
        );
        // The geo data, the same in both zips.
        for arch in [Arch::X86_64, Arch::Aarch64] {
            let x = pins.resolve_one("xray", arch).unwrap();
            assert_eq!(
                x.archive.unwrap().assets,
                [
                    AssetPin {
                        name: "geoip.dat".into(),
                        sha256: "283119b5c7679d3cc9a750e1b6da693ecfd42e5d5036b57f0c2d0505f76e36f4"
                            .into(),
                    },
                    AssetPin {
                        name: "geosite.dat".into(),
                        sha256: "daaae9760ab5e687845817967257a6e9883d42ac9c09f4b774a32bd5cb39b4d7"
                            .into(),
                    },
                ]
            );
        }
        // No other program has data files.
        for name in ["eravon", "hysteria"] {
            let p = pins.resolve_one(name, Arch::X86_64).unwrap();
            assert!(p.archive.is_none_or(|a| a.assets.is_empty()), "{name}");
        }
        let h = pins.resolve_one("hysteria", Arch::Aarch64).unwrap();
        assert_eq!(h.version, "app/v2.14.0");
        assert_eq!(h.archive, None);
        assert_eq!(
            h.sha256,
            "e7c52241299fe85aba11e9d36e85d8d88ddbb5799ac0e33d272219d20e313bab"
        );
    }

    #[test]
    fn resolves_and_lowercases_the_hash() {
        let pins = Pins::parse(GOOD).unwrap();
        let p = pins.resolve_one("sulam-node", Arch::X86_64).unwrap();
        assert_eq!(p.version, "0.1.0");
        assert_eq!(p.sha256, format!("aa{}", "0".repeat(62)));
        assert_eq!(p.archive, None);
        let x = pins.resolve_one("xray", Arch::X86_64).unwrap();
        assert_eq!(
            x.archive,
            Some(Archive {
                kind: Kind::Zip,
                member: "xray".into(),
                sha256: None,
                assets: vec![],
            })
        );
    }

    #[test]
    fn a_missing_architecture_is_refused() {
        let pins = Pins::parse(GOOD).unwrap();
        let e = pins.resolve(Role::Node, Arch::Aarch64).unwrap_err();
        assert!(e.contains("xray: no build pinned for aarch64"), "{e}");
        assert!(e.contains("hysteria: not pinned yet"), "{e}");
        assert!(!e.contains("sulam-node"), "{e}");
    }

    #[test]
    fn bad_hashes_urls_and_members_are_refused() {
        let file = |url: &str, sha: &str, member: &str| {
            format!(
                "[eravon]\nversion = \"1\"\nx86_64 = {{ url = \"{url}\", sha256 = \"{sha}\"{member} }}\n"
            )
        };
        let ok = "a".repeat(64);
        let one = |text: String| {
            Pins::parse(&text)
                .unwrap()
                .resolve_one("eravon", Arch::X86_64)
        };
        assert!(one(file("https://x/e", &ok, "")).is_ok());
        assert!(one(file("file:///srv/e", &ok, "")).is_ok());
        assert!(one(file("http://127.0.0.1:8080/e", &ok, "")).is_ok());
        assert!(
            one(file("http://example.org/e", &ok, ""))
                .unwrap_err()
                .contains("https")
        );
        assert!(one(file("", &ok, "")).unwrap_err().contains("no URL"));
        assert!(
            one(file("https://x/e", "abc", ""))
                .unwrap_err()
                .contains("64 hex")
        );
        assert!(one(file("https://x/e", &"g".repeat(64), "")).is_err());
        let deb = |member: &str, inner: &str| {
            one(file(
                "https://x/e.deb",
                &ok,
                &format!(", archive = \"deb\"{member}{inner}"),
            ))
        };
        let inner = format!(", member_sha256 = \"{ok}\"");
        let p = deb(", member = \"./usr/bin/eravon\"", &inner).unwrap();
        assert_eq!(p.archive.unwrap().member, "usr/bin/eravon");
        assert!(
            deb(", member = \"usr/bin/eravon\"", "")
                .unwrap_err()
                .contains("member_sha256")
        );
        assert!(deb("", &inner).unwrap_err().contains("needs member"));
        for m in ["../x", "/usr/bin/x", "usr/../x", "usr/bin/", ""] {
            assert!(deb(&format!(", member = \"{m}\""), &inner).is_err(), "{m}");
        }
        assert!(deb(", member = \"x\"", ", member_sha256 = \"abc\"").is_err());
        // A plain .tar.gz: the member keeps its top folder; its hash is required.
        let tgz = |member: &str, inner: &str| {
            one(file(
                "https://x/e.tar.gz",
                &ok,
                &format!(", archive = \"tar.gz\"{member}{inner}"),
            ))
        };
        let m = ", member = \"eravon-0.2.0-linux-x86_64-musl/eravon\"";
        assert_eq!(
            tgz(m, &inner).unwrap().archive,
            Some(Archive {
                kind: Kind::TarGz,
                member: "eravon-0.2.0-linux-x86_64-musl/eravon".into(),
                sha256: Some(ok.clone()),
                assets: vec![],
            })
        );
        let e = tgz(m, "").unwrap_err();
        assert!(e.contains("TarGz needs member_sha256"), "{e}");
        assert!(tgz("", &inner).unwrap_err().contains("needs member"));
        assert!(
            Pins::parse(&file(
                "https://x/e",
                &ok,
                ", archive = \"tgz\", member = \"x\""
            ))
            .is_err()
        );
        assert!(one(file("https://x/e", &ok, ", member = \"x\"")).is_err());
        // An unknown archive kind does not even parse.
        assert!(
            Pins::parse(&file(
                "https://x/e",
                &ok,
                ", archive = \"rpm\", member = \"x\""
            ))
            .is_err()
        );
        assert!(Pins::parse("[eravon]\nversion = \"1\"\nriscv = {}\n").is_err());
        let odd = Pins::parse("[eravon]\nversion = \"1\"\nunavailable = { riscv = \"no\" }\n");
        assert!(odd.unwrap().resolve_one("eravon", Arch::X86_64).is_err());
        // An architecture without a build is refused with its reason.
        let none = Pins::parse(&format!(
            "[eravon]\nversion = \"1\"\nx86_64 = {{ url = \"https://x/e\", sha256 = \"{ok}\" }}\nunavailable = {{ aarch64 = \"no build\" }}\n"
        ))
        .unwrap();
        assert_eq!(
            none.resolve_one("eravon", Arch::Aarch64).unwrap_err(),
            "not available on aarch64: no build"
        );
    }

    #[test]
    fn assets_need_an_archive_plain_names_and_hashes() {
        let ok = "a".repeat(64);
        let one = |archive: &str, assets: &str| {
            Pins::parse(&format!(
                "[xray]\nversion = \"1\"\nx86_64 = {{ url = \"https://x/x.zip\", sha256 = \"{ok}\"{archive}, assets = {{ {assets} }} }}\n"
            ))
            .unwrap()
            .resolve_one("xray", Arch::X86_64)
        };
        let zip = ", archive = \"zip\", member = \"xray\"";
        let p = one(
            zip,
            &format!(
                "\"geosite.dat\" = \"{}\", \"geoip.dat\" = \"{ok}\"",
                ok.to_uppercase()
            ),
        )
        .unwrap();
        let names: Vec<_> = p
            .archive
            .unwrap()
            .assets
            .into_iter()
            .map(|a| (a.name, a.sha256))
            .collect();
        assert_eq!(
            names,
            [
                ("geoip.dat".to_string(), ok.clone()),
                ("geosite.dat".to_string(), ok.clone())
            ]
        );
        let e = one("", &format!("\"geoip.dat\" = \"{ok}\"")).unwrap_err();
        assert!(e.contains("need an archive"), "{e}");
        for bad in [
            "a/geoip.dat",
            "../geoip.dat",
            "./geoip.dat",
            "",
            "xray",
            "hysteria",
            "sulam-node",
        ] {
            let e = one(zip, &format!("\"{bad}\" = \"{ok}\"")).unwrap_err();
            assert!(e.contains("plain file name"), "{bad}: {e}");
        }
        let e = one(zip, "\"geoip.dat\" = \"abc\"").unwrap_err();
        assert!(
            e.contains("assets.geoip.dat") && e.contains("64 hex"),
            "{e}"
        );
        // No assets: none.
        assert!(one(zip, "").unwrap().archive.unwrap().assets.is_empty());
    }

    #[test]
    fn arch_names() {
        assert_eq!(Arch::from_std("x86_64"), Some(Arch::X86_64));
        assert_eq!(Arch::from_std("aarch64"), Some(Arch::Aarch64));
        assert_eq!(Arch::from_std("riscv64"), None);
    }
}
