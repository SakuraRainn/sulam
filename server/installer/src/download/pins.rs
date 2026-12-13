//! The release pins (`server/installer/release-pins.toml`) and the release
//! record they are checked against.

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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Program {
    version: String,
    x86_64: Option<Asset>,
    aarch64: Option<Asset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    url: String,
    sha256: String,
    zip_member: Option<String>,
}

/// One program to download, for this server's architecture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    pub name: String,
    pub version: String,
    pub arch: Arch,
    pub url: String,
    /// Lower-case hex.
    pub sha256: String,
    pub zip_member: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pins(BTreeMap<String, Program>);

impl Pins {
    pub fn parse(text: &str) -> Result<Pins, String> {
        toml::from_str(text)
            .map(Pins)
            .map_err(|e| format!("release-pins.toml: {e}"))
    }

    /// The pins for `role` on `arch`. Refuses, naming every problem at once,
    /// if a program the role needs is unpinned, has no build for `arch`, or
    /// has a malformed URL or hash.
    pub fn resolve(&self, role: Role, arch: Arch) -> Result<Vec<Pin>, String> {
        let mut pins = Vec::new();
        let mut problems = Vec::new();
        for &name in programs(role) {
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

    fn resolve_one(&self, name: &str, arch: Arch) -> Result<Pin, String> {
        let program = self.0.get(name).ok_or("missing from the file")?;
        if program.version == UNPINNED || program.version.is_empty() {
            return Err(format!(
                "not pinned yet (version = \"{UNPINNED}\"); a release must pin its version, URL and SHA-256"
            ));
        }
        let asset = match arch {
            Arch::X86_64 => &program.x86_64,
            Arch::Aarch64 => &program.aarch64,
        }
        .as_ref()
        .ok_or_else(|| format!("no build pinned for {arch}"))?;
        check_url(&asset.url)?;
        let sha256 = asset.sha256.to_ascii_lowercase();
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("sha256 {:?} is not 64 hex digits", asset.sha256));
        }
        if let Some(m) = &asset.zip_member
            && (m.is_empty() || m.contains('/') || m.contains(".."))
        {
            return Err(format!("zip_member {m:?} must be a plain file name"));
        }
        Ok(Pin {
            name: name.into(),
            version: program.version.clone(),
            arch,
            url: asset.url.clone(),
            sha256,
            zip_member: asset.zip_member.clone(),
        })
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

/// What a release record says about a downloaded file.
#[allow(
    dead_code,
    reason = "Matches and Mismatch come from the Zikaron lookup once releases are recorded"
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordCheck {
    /// The record lists this hash for this program and version.
    Matches,
    /// The record lists another hash: the download must be refused.
    Mismatch(String),
    /// There is no record to check against; the reason is shown.
    NotRecorded(&'static str),
}

/// A record of each release kept outside the download server, so the
/// installer does not have to trust it (docs/design/installer.md, step 1;
/// docs/design/release.md).
pub trait ReleaseRecord {
    fn check(&self, pin: &Pin) -> RecordCheck;
}

/// Zikaron, once Sulam's releases are recorded there. Until then the only
/// check is against the pins compiled into this installer, and the installer
/// says so. Replace this with a real lookup (through the Zikaron command
/// line or chain reads) when release records exist; do not fake a match.
pub struct ZikaronRecord;

impl ReleaseRecord for ZikaronRecord {
    fn check(&self, _pin: &Pin) -> RecordCheck {
        RecordCheck::NotRecorded(
            "Sulam's releases are not recorded in Zikaron yet; \
             hashes were checked against the pins built into this installer only",
        )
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
x86_64 = { url = "https://example.org/Xray-linux-64.zip", sha256 = "cc00000000000000000000000000000000000000000000000000000000000000", zip_member = "xray" }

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
            assert!(p.x86_64.is_some() && p.aarch64.is_some(), "{name}");
        }
        assert_eq!(pins.0.len(), programs(Role::All).len());
    }

    #[test]
    fn unpinned_programs_are_refused_with_a_clear_message() {
        // Until the user approves versions, every shipped entry is a placeholder.
        let pins = Pins::parse(RELEASE_PINS).unwrap();
        let e = pins.resolve(Role::Node, Arch::X86_64).unwrap_err();
        assert!(e.contains("role node on x86_64"), "{e}");
        for name in programs(Role::Node) {
            assert!(e.contains(&format!("{name}: not pinned yet")), "{e}");
        }
        assert!(
            !e.contains("eravon"),
            "control programs are not needed: {e}"
        );
    }

    #[test]
    fn resolves_and_lowercases_the_hash() {
        let pins = Pins::parse(GOOD).unwrap();
        let p = pins.resolve_one("sulam-node", Arch::X86_64).unwrap();
        assert_eq!(p.version, "0.1.0");
        assert_eq!(p.sha256, format!("aa{}", "0".repeat(62)));
        assert_eq!(p.zip_member, None);
        let x = pins.resolve_one("xray", Arch::X86_64).unwrap();
        assert_eq!(x.zip_member.as_deref(), Some("xray"));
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
        assert!(one(file("https://x/e", &ok, ", zip_member = \"../x\"")).is_err());
        assert!(Pins::parse("[eravon]\nversion = \"1\"\nriscv = {}\n").is_err());
    }

    #[test]
    fn arch_names() {
        assert_eq!(Arch::from_std("x86_64"), Some(Arch::X86_64));
        assert_eq!(Arch::from_std("aarch64"), Some(Arch::Aarch64));
        assert_eq!(Arch::from_std("riscv64"), None);
    }

    #[test]
    fn zikaron_is_not_faked() {
        let pin = Pins::parse(GOOD)
            .unwrap()
            .resolve_one("sulam-node", Arch::X86_64)
            .unwrap();
        assert!(matches!(
            ZikaronRecord.check(&pin),
            RecordCheck::NotRecorded(_)
        ));
    }
}
