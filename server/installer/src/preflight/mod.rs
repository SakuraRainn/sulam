//! Step 0 of the setup flow: preflight (docs/design/installer.md, "Setup flow").
//!
//! Preflight only reads the system. It changes nothing and contacts no one,
//! so it is safe to run any number of times, before or after an install.
//! The one exception: when sulam.toml gives the shop or the node an address
//! of its own and a domain, the install's preflight asks the system's
//! resolver where that domain points (`addrs::check_addresses`).
//! Each check is a pure function over text read from `/proc`, `/etc`,
//! `systemctl`, `nft` and `df`, so it can be tested with fixed inputs.

mod addrs;
mod firewall;
mod os;
mod ports;
mod resources;

use std::fmt;
use std::fs;
use std::path::Path;
use std::process::Command;

pub use addrs::{Addresses, is_public};
pub use os::NFT_PATHS;
pub use ports::{Port, Proto};

/// What a server will run (docs/design/installer.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Control server and one node on the same server.
    All,
    /// Control server and web app only.
    Control,
    /// sulam-node only.
    Node,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "all" => Some(Role::All),
            "control" => Some(Role::Control),
            "node" => Some(Role::Node),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::All => "all",
            Role::Control => "control",
            Role::Node => "node",
        }
    }

    /// True if the role runs a control server, which runs the eravon command line.
    pub fn needs_eravon(self) -> bool {
        matches!(self, Role::All | Role::Control)
    }

    /// Ports the role needs free (docs/design/installer.md, "Setup flow", "Ports").
    /// A node serves 80/tcp too: ACME challenges and the redirect of its own
    /// site (docs/design/node.md, "Looking like an ordinary website").
    pub fn ports(self) -> Vec<Port> {
        let node = [Port::new(443, Proto::Tcp), Port::new(443, Proto::Udp)];
        let http = Port::new(80, Proto::Tcp);
        let control = [http, Port::new(8443, Proto::Tcp)];
        match self {
            Role::All => node.into_iter().chain(control).collect(),
            Role::Control => control.to_vec(),
            Role::Node => node.into_iter().chain([http]).collect(),
        }
    }

    /// The ports preflight checks are free: all of [`Role::ports`], except
    /// 80/tcp on a node when the operator's own web server serves it
    /// (`[node] site_target`). That server then also serves the shared
    /// challenge folder, which step 3 uses when port 80 is taken
    /// (`tls::acme`).
    pub fn free_ports(self, operator_serves_80: bool) -> Vec<Port> {
        let mut v = self.ports();
        if operator_serves_80 && self != Role::Control {
            v.retain(|p| *p != Port::new(80, Proto::Tcp));
        }
        v
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    /// The install can go on, but the operator should know.
    Warn,
    /// The install cannot go on.
    Fail,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "FAIL",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
}

impl Check {
    pub(crate) fn new(name: &'static str, status: Status, detail: impl Into<String>) -> Check {
        Check {
            name,
            status,
            detail: detail.into(),
        }
    }
}

/// The result of all checks.
pub struct Report {
    pub role: Role,
    pub checks: Vec<Check>,
}

impl Report {
    pub fn failed(&self) -> usize {
        self.count(Status::Fail)
    }

    pub fn warnings(&self) -> usize {
        self.count(Status::Warn)
    }

    fn count(&self, s: Status) -> usize {
        self.checks.iter().filter(|c| c.status == s).count()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Preflight (role: {})", self.role.name())?;
        for c in &self.checks {
            writeln!(f, "  {:<5} {:<10} {}", c.status, c.name, c.detail)?;
        }
        write!(f, "{} failed, {} warnings.", self.failed(), self.warnings())
    }
}

/// Runs every check on this server. `operator_serves_80`: see
/// [`Role::free_ports`]. `addresses`: the shop's and the node's own
/// addresses, from sulam.toml (`Addresses::default()` for `sulam
/// preflight` alone).
pub fn run(role: Role, operator_serves_80: bool, addresses: &Addresses) -> Report {
    let ports = role.free_ports(operator_serves_80);
    let mut checks = vec![
        os::check_platform(std::env::consts::OS, std::env::consts::ARCH),
        os::check_systemd(Path::new("/run/systemd/system").is_dir()),
        os::check_kernel(&read("/proc/sys/kernel/osrelease")),
        os::check_distro(&read_os_release()),
        os::check_root(&read("/proc/self/status")),
        addrs::check_public_ip(&read("/proc/net/fib_trie"), &read("/proc/net/if_inet6")),
    ];
    checks.extend(addrs::check_addresses(
        role,
        addresses,
        &addrs::local_addrs(&read("/proc/net/fib_trie"), &read("/proc/net/if_inet6")),
        &mut |d| crate::tls::resolve(d),
    ));
    checks.extend(ports::check_ports(&ports));
    // Every role: step 2 loads Sulam's firewall table with nft.
    checks.push(os::check_nft(
        NFT_PATHS.iter().copied().find(|p| Path::new(p).exists()),
    ));
    let mut managers = active_units(&["ufw.service", "firewalld.service"]);
    if !os::ufw_enabled(&read("/etc/ufw/ufw.conf")) {
        managers.retain(|u| *u != "ufw.service");
    }
    checks.push(os::check_firewall(&managers));
    checks.push(firewall::check_rules(
        output("nft", &["list", "ruleset"]).as_deref(),
        &ports,
        &rule_loaders(),
    ));
    if role.needs_eravon() {
        let getconf = output("getconf", &["GNU_LIBC_VERSION"]);
        let ldd = match os::glibc_version(getconf.as_deref(), None) {
            Some(_) => None,
            None => output("ldd", &["--version"]),
        };
        checks.push(os::check_eravon_platform(
            std::env::consts::ARCH,
            getconf.as_deref(),
            ldd.as_deref(),
        ));
    }
    checks.push(resources::check_memory(&read("/proc/meminfo")));
    checks.push(resources::check_disk(
        &output("df", &["-Pk", "/var"]).unwrap_or_default(),
    ));
    Report { role, checks }
}

/// The public addresses on this server's interfaces, IPv4 first (the same
/// ones the address check reports). Asks no outside service.
pub fn public_addrs() -> Vec<std::net::IpAddr> {
    addrs::public_addrs(&read("/proc/net/fib_trie"), &read("/proc/net/if_inet6"))
}

/// Reads a file, or gives "" if it cannot be read (the check then says so).
fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

/// os-release(5): `/etc/os-release`, falling back to `/usr/lib/os-release`.
fn read_os_release() -> String {
    fs::read_to_string("/etc/os-release")
        .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default()
}

/// The output of a command, or `None` if it is missing or fails.
fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The active units that load firewall rules at boot. On Debian and Ubuntu
/// `iptables.service` is an alias of `netfilter-persistent.service`, so it is
/// only asked about when the others are not active.
fn rule_loaders() -> Vec<&'static str> {
    let found = active_units(&["netfilter-persistent.service", "nftables.service"]);
    if found.is_empty() {
        active_units(&["iptables.service"])
    } else {
        found
    }
}

/// The units among `units` that systemd reports active.
fn active_units<'a>(units: &[&'a str]) -> Vec<&'a str> {
    units
        .iter()
        .copied()
        .filter(|u| {
            Command::new("systemctl")
                .args(["is-active", "--quiet", u])
                .status()
                .is_ok_and(|s| s.success())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_ports_match_the_design_table() {
        let names = |r: Role| r.ports().iter().map(|p| p.to_string()).collect::<Vec<_>>();
        assert_eq!(
            names(Role::All),
            ["443/tcp", "443/udp", "80/tcp", "8443/tcp"]
        );
        assert_eq!(names(Role::Control), ["80/tcp", "8443/tcp"]);
        assert_eq!(names(Role::Node), ["443/tcp", "443/udp", "80/tcp"]);
    }

    #[test]
    fn only_control_roles_check_for_eravon() {
        // A node does not install eravon, so musl and aarch64 are fine for it.
        assert!(!Role::Node.needs_eravon());
        assert!(Role::Control.needs_eravon());
        assert!(Role::All.needs_eravon());
    }

    #[test]
    fn role_names_round_trip() {
        for r in [Role::All, Role::Control, Role::Node] {
            assert_eq!(Role::parse(r.name()), Some(r));
        }
        assert_eq!(Role::parse("everything"), None);
    }

    #[test]
    fn report_counts() {
        let report = Report {
            role: Role::All,
            checks: vec![
                Check::new("a", Status::Ok, ""),
                Check::new("b", Status::Warn, ""),
                Check::new("c", Status::Fail, ""),
                Check::new("d", Status::Warn, ""),
            ],
        };
        assert_eq!((report.failed(), report.warnings()), (1, 2));
        assert!(report.to_string().ends_with("1 failed, 2 warnings."));
    }
}
