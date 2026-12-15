//! Platform, init system, kernel, distro, user and firewall checks.

use super::{Check, Status};

/// Distros the newcomer setup is tested on (docs/design/installer.md, "Testing
/// on one server"). Others are allowed but reported as untested until someone
/// runs that test list on them.
const TESTED_DISTROS: &[&str] = &["ubuntu", "debian"];

/// Oldest kernel Sulam supports (docs/design/installer.md, "Setup flow").
const MIN_KERNEL: (u32, u32) = (5, 10);

pub fn check_platform(os: &str, arch: &str) -> Check {
    let name = "Platform";
    if os != "linux" {
        return Check::new(
            name,
            Status::Fail,
            format!("{os} is not supported; Sulam needs Linux"),
        );
    }
    match arch {
        "x86_64" | "aarch64" => Check::new(name, Status::Ok, format!("Linux {arch}")),
        _ => Check::new(
            name,
            Status::Fail,
            format!("{arch} is not supported; Sulam needs x86_64 or aarch64"),
        ),
    }
}

/// `booted` is whether `/run/systemd/system` exists, the test sd_booted(3) uses.
pub fn check_systemd(booted: bool) -> Check {
    if booted {
        Check::new("Init", Status::Ok, "systemd")
    } else {
        Check::new(
            "Init",
            Status::Fail,
            "systemd is not running; Sulam's services need it",
        )
    }
}

/// `release` is the contents of `/proc/sys/kernel/osrelease`, e.g. "6.8.0-45-generic".
pub fn check_kernel(release: &str) -> Check {
    let name = "Kernel";
    let release = release.trim();
    match kernel_version(release) {
        None => Check::new(
            name,
            Status::Fail,
            format!("cannot read the kernel version ({release:?})"),
        ),
        Some(v) if v < MIN_KERNEL => Check::new(
            name,
            Status::Fail,
            format!(
                "{release} is too old; Sulam needs {}.{} or newer",
                MIN_KERNEL.0, MIN_KERNEL.1
            ),
        ),
        Some(_) => Check::new(name, Status::Ok, release),
    }
}

fn kernel_version(release: &str) -> Option<(u32, u32)> {
    let mut parts = release.split(|c: char| !c.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// `text` is the contents of os-release(5).
pub fn check_distro(text: &str) -> Check {
    let name = "Distro";
    let id = os_release_value(text, "ID").unwrap_or_default();
    if id.is_empty() {
        return Check::new(
            name,
            Status::Warn,
            "cannot tell which distro this is (no os-release); it is untested",
        );
    }
    let pretty = os_release_value(text, "PRETTY_NAME").unwrap_or_else(|| id.clone());
    if TESTED_DISTROS.contains(&id.as_str()) {
        Check::new(name, Status::Ok, pretty)
    } else {
        Check::new(
            name,
            Status::Warn,
            format!("{pretty} has not been tested yet; tested: Ubuntu, Debian"),
        )
    }
}

/// One value of os-release(5): `KEY=value`, `KEY="value"` or `KEY='value'`.
fn os_release_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let value = line.trim().strip_prefix(key)?.strip_prefix('=')?;
        let unquoted = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(value);
        Some(unquoted.replace("\\\"", "\"").replace("\\\\", "\\"))
    })
}

/// `status` is the contents of `/proc/self/status`; its `Uid:` line holds the
/// real, effective, saved and filesystem user ids.
pub fn check_root(status: &str) -> Check {
    let euid = status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))
        .and_then(|ids| ids.split_whitespace().nth(1));
    match euid {
        Some("0") => Check::new("User", Status::Ok, "root"),
        Some(id) => Check::new(
            "User",
            Status::Fail,
            format!("running as user {id}; run as root (sudo)"),
        ),
        None => Check::new("User", Status::Fail, "cannot tell which user this runs as"),
    }
}

/// `active` lists the firewall managers systemd reports active.
/// Where distros put `nft`. Step 2 loads Sulam's table with it and its
/// systemd unit needs an absolute path.
pub const NFT_PATHS: &[&str] = &["/usr/sbin/nft", "/sbin/nft", "/usr/bin/nft", "/bin/nft"];

/// `found` is the first of [`NFT_PATHS`] that exists. Every role needs it:
/// step 2 loads Sulam's firewall table with it.
pub fn check_nft(found: Option<&str>) -> Check {
    match found {
        Some(path) => Check::new("nftables", Status::Ok, path),
        None => Check::new(
            "nftables",
            Status::Fail,
            "nft not found; install the nftables package (e.g. `apt install nftables`)",
        ),
    }
}

/// ufw counts as active only when its own config says so. After
/// `ufw disable`, Ubuntu's `ufw.service` stays "active (exited)" with
/// `ENABLED=no` in `/etc/ufw/ufw.conf` and no rules loaded (seen on the
/// Sepolia test server).
pub fn ufw_enabled(conf: &str) -> bool {
    conf.lines().any(|l| {
        let l = l.trim();
        l.strip_prefix("ENABLED=")
            .is_some_and(|v| v.trim().trim_matches('"').eq_ignore_ascii_case("yes"))
    })
}

pub fn check_firewall(active: &[&str]) -> Check {
    if active.is_empty() {
        Check::new(
            "Firewall",
            Status::Ok,
            "no ufw or firewalld; Sulam will write nftables rules",
        )
    } else {
        Check::new(
            "Firewall",
            Status::Warn,
            format!(
                "{} is active and may override Sulam's nftables rules; stop and disable it before installing",
                active.join(", ")
            ),
        )
    }
}

/// Oldest glibc the eravon command line runs on (`../eravon/README.en.md`,
/// "Download": "Linux (x86_64, glibc 2.31 or later)").
const MIN_GLIBC: (u32, u32) = (2, 31);

/// The eravon command line, which the control server runs, comes out of
/// Eravon's desktop .deb for now (`server/installer/release-pins.toml`): it
/// is built for x86_64 and links the system's glibc. So a server with a
/// control role must be x86_64 with glibc 2.31 or later. Temporary: Eravon's
/// headless static build will lift both limits. Only asked for roles that
/// install eravon; a node runs on musl distros and on aarch64.
///
/// `getconf` is the output of `getconf GNU_LIBC_VERSION` and `ldd` that of
/// `ldd --version` (`None` when the command failed or is missing). The
/// installer is a static musl program, so `gnu_get_libc_version()` would not
/// describe this system's libc; it must ask the system. getconf is glibc's
/// own answer to exactly this question ("glibc 2.36"); ldd is the fallback.
/// On musl both fail or name musl, which counts as no glibc.
pub fn check_eravon_platform(arch: &str, getconf: Option<&str>, ldd: Option<&str>) -> Check {
    let name = "Eravon";
    let (min_major, min_minor) = MIN_GLIBC;
    if arch != "x86_64" {
        return Check::new(
            name,
            Status::Fail,
            format!(
                "the eravon command line has no {arch} server build yet; run the control \
                 server (--role control or all) on x86_64. --role node works on {arch}"
            ),
        );
    }
    match glibc_version(getconf, ldd) {
        None => Check::new(
            name,
            Status::Fail,
            format!(
                "no glibc found (musl distros such as Alpine are not supported for the \
                 control server yet); the eravon command line needs glibc \
                 {min_major}.{min_minor} or later"
            ),
        ),
        Some(v) if v < MIN_GLIBC => Check::new(
            name,
            Status::Fail,
            format!(
                "glibc {}.{} is too old; the eravon command line needs {min_major}.{min_minor} or later",
                v.0, v.1
            ),
        ),
        Some(v) => Check::new(name, Status::Ok, format!("x86_64, glibc {}.{}", v.0, v.1)),
    }
}

/// glibc's version from `getconf GNU_LIBC_VERSION` ("glibc 2.36"), else from
/// the first line of `ldd --version` ("ldd (Debian GLIBC 2.36-9) 2.36").
pub fn glibc_version(getconf: Option<&str>, ldd: Option<&str>) -> Option<(u32, u32)> {
    let from_getconf = getconf
        .and_then(|t| t.trim().strip_prefix("glibc "))
        .and_then(major_minor);
    from_getconf.or_else(|| {
        let line = ldd?.lines().next()?;
        let upper = line.to_ascii_uppercase();
        if !(upper.contains("GLIBC") || upper.contains("GNU LIBC")) {
            return None;
        }
        major_minor(line.split_whitespace().last()?)
    })
}

fn major_minor(v: &str) -> Option<(u32, u32)> {
    let mut parts = v.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts
        .next()?
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    Some((major, minor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform() {
        assert_eq!(check_platform("linux", "x86_64").status, Status::Ok);
        assert_eq!(check_platform("linux", "aarch64").status, Status::Ok);
        assert_eq!(check_platform("linux", "riscv64").status, Status::Fail);
        assert_eq!(check_platform("macos", "aarch64").status, Status::Fail);
    }

    #[test]
    fn systemd() {
        assert_eq!(check_systemd(true).status, Status::Ok);
        assert_eq!(check_systemd(false).status, Status::Fail);
    }

    #[test]
    fn kernel() {
        assert_eq!(kernel_version("6.8.0-45-generic"), Some((6, 8)));
        assert_eq!(kernel_version("5.10.0-32-amd64\n".trim()), Some((5, 10)));
        assert_eq!(kernel_version("4.19.0+"), Some((4, 19)));
        assert_eq!(kernel_version("garbage"), None);

        assert_eq!(check_kernel("6.8.0-45-generic\n").status, Status::Ok);
        assert_eq!(check_kernel("5.10.0").status, Status::Ok);
        assert_eq!(check_kernel("5.9.16").status, Status::Fail);
        assert_eq!(check_kernel("4.19.0-27-amd64").status, Status::Fail);
        assert_eq!(check_kernel("").status, Status::Fail);
    }

    const UBUNTU: &str = r#"PRETTY_NAME="Ubuntu 24.04.1 LTS"
NAME="Ubuntu"
VERSION_ID="24.04"
ID=ubuntu
ID_LIKE=debian
"#;

    const ROCKY: &str = "NAME='Rocky Linux'\nID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\nPRETTY_NAME=\"Rocky Linux 9.4 (Blue Onyx)\"\n";

    #[test]
    fn os_release_values() {
        assert_eq!(os_release_value(UBUNTU, "ID").as_deref(), Some("ubuntu"));
        assert_eq!(
            os_release_value(UBUNTU, "ID_LIKE").as_deref(),
            Some("debian")
        );
        assert_eq!(
            os_release_value(UBUNTU, "PRETTY_NAME").as_deref(),
            Some("Ubuntu 24.04.1 LTS")
        );
        assert_eq!(
            os_release_value(ROCKY, "NAME").as_deref(),
            Some("Rocky Linux")
        );
        assert_eq!(os_release_value(ROCKY, "ID").as_deref(), Some("rocky"));
        assert_eq!(os_release_value(UBUNTU, "VARIANT"), None);
    }

    #[test]
    fn distro() {
        let c = check_distro(UBUNTU);
        assert_eq!(
            (c.status, c.detail.as_str()),
            (Status::Ok, "Ubuntu 24.04.1 LTS")
        );
        assert_eq!(check_distro("ID=debian\n").status, Status::Ok);

        let c = check_distro(ROCKY);
        assert_eq!(c.status, Status::Warn);
        assert!(
            c.detail
                .starts_with("Rocky Linux 9.4 (Blue Onyx) has not been tested")
        );

        assert_eq!(check_distro("").status, Status::Warn);
    }

    #[test]
    fn root() {
        assert_eq!(
            check_root("Name:\tsulam\nUid:\t0\t0\t0\t0\n").status,
            Status::Ok
        );
        // sudo keeps the real uid of the caller in some setups; only the effective one counts.
        assert_eq!(check_root("Uid:\t1000\t0\t0\t0\n").status, Status::Ok);
        let c = check_root("Uid:\t1001\t1001\t1001\t1001\n");
        assert_eq!(c.status, Status::Fail);
        assert!(c.detail.contains("1001"));
        assert_eq!(check_root("").status, Status::Fail);
    }

    #[test]
    fn ufw_is_enabled_only_when_its_config_says_so() {
        assert!(ufw_enabled("# comment\nENABLED=yes\nLOGLEVEL=low\n"));
        assert!(ufw_enabled("ENABLED=\"yes\""));
        assert!(!ufw_enabled("ENABLED=no\n"));
        assert!(!ufw_enabled("# ENABLED=yes\n"));
        assert!(!ufw_enabled(""));
    }

    #[test]
    fn firewall() {
        assert_eq!(check_firewall(&[]).status, Status::Ok);
        let nft = check_nft(Some("/usr/sbin/nft"));
        assert_eq!(
            (nft.status, nft.detail.as_str()),
            (Status::Ok, "/usr/sbin/nft")
        );
        let none = check_nft(None);
        assert_eq!(none.status, Status::Fail);
        assert_eq!(
            none.detail,
            "nft not found; install the nftables package (e.g. `apt install nftables`)"
        );
        let c = check_firewall(&["ufw.service"]);
        assert_eq!(c.status, Status::Warn);
        assert!(c.detail.starts_with("ufw.service is active"));
    }

    #[test]
    fn glibc_versions() {
        assert_eq!(glibc_version(Some("glibc 2.36\n"), None), Some((2, 36)));
        assert_eq!(
            glibc_version(
                None,
                Some("ldd (Ubuntu GLIBC 2.35-0ubuntu3.8) 2.35\nCopyright\n")
            ),
            Some((2, 35))
        );
        assert_eq!(
            glibc_version(None, Some("ldd (GNU libc) 2.28\n")),
            Some((2, 28))
        );
        // getconf wins over ldd.
        assert_eq!(
            glibc_version(Some("glibc 2.31"), Some("ldd (GNU libc) 2.28")),
            Some((2, 31))
        );
        // musl: getconf has no GNU_LIBC_VERSION, ldd names musl.
        assert_eq!(
            glibc_version(None, Some("musl libc (x86_64)\nVersion 1.2.5\n")),
            None
        );
        assert_eq!(glibc_version(Some("junk"), None), None);
        assert_eq!(glibc_version(None, None), None);
    }

    #[test]
    fn eravon_platform() {
        let ok = check_eravon_platform("x86_64", Some("glibc 2.31"), None);
        assert_eq!(
            (ok.status, ok.detail.as_str()),
            (Status::Ok, "x86_64, glibc 2.31")
        );
        let old = check_eravon_platform("x86_64", Some("glibc 2.28"), None);
        assert_eq!(old.status, Status::Fail);
        assert!(
            old.detail.contains("glibc 2.28 is too old"),
            "{}",
            old.detail
        );
        let musl = check_eravon_platform("x86_64", None, Some("musl libc (x86_64)"));
        assert_eq!(musl.status, Status::Fail);
        assert!(musl.detail.contains("no glibc found"), "{}", musl.detail);
        let arm = check_eravon_platform("aarch64", Some("glibc 2.39"), None);
        assert_eq!(arm.status, Status::Fail);
        assert!(
            arm.detail.contains("no aarch64 server build"),
            "{}",
            arm.detail
        );
        assert!(
            arm.detail.contains("--role node works on aarch64"),
            "{}",
            arm.detail
        );
    }
}
