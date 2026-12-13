//! Free port check.
//!
//! Reads the socket tables in `/proc/net/{tcp,tcp6,udp,udp6}` and, for a port
//! in use, finds the process holding it through `/proc/<pid>/fd`. A port held
//! by one of Sulam's own systemd units (`sulam-*.service`) counts as free, so
//! preflight passes again after an install or during `--resume`.

use std::collections::HashMap;
use std::fmt;
use std::fs;

use super::{Check, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Proto {
    Tcp,
    Udp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Port {
    pub num: u16,
    pub proto: Proto,
}

impl Port {
    pub const fn new(num: u16, proto: Proto) -> Port {
        Port { num, proto }
    }
}

impl fmt::Display for Port {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let p = match self.proto {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
        };
        write!(f, "{}/{p}", self.num)
    }
}

/// A bound socket from a `/proc/net` table.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Socket {
    port: Port,
    inode: u64,
}

/// A process holding a socket.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Holder {
    pid: u32,
    /// `/proc/<pid>/comm`.
    command: String,
    /// The systemd unit the process runs in, if any.
    unit: Option<String>,
}

impl Holder {
    fn is_sulam(&self) -> bool {
        self.unit.as_deref().is_some_and(is_sulam_unit)
    }
}

impl fmt::Display for Holder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (pid {}", self.command, self.pid)?;
        if let Some(u) = &self.unit {
            write!(f, ", {u}")?;
        }
        f.write_str(")")
    }
}

/// Sulam names every systemd unit it installs `sulam-*.service`.
fn is_sulam_unit(unit: &str) -> bool {
    unit.starts_with("sulam-") && unit.ends_with(".service")
}

pub fn check_ports(wanted: &[Port]) -> Vec<Check> {
    let mut sockets = Vec::new();
    for (file, proto) in [
        ("/proc/net/tcp", Proto::Tcp),
        ("/proc/net/tcp6", Proto::Tcp),
        ("/proc/net/udp", Proto::Udp),
        ("/proc/net/udp6", Proto::Udp),
    ] {
        // A missing tcp6/udp6 table only means IPv6 is off.
        sockets.extend(parse_table(
            &fs::read_to_string(file).unwrap_or_default(),
            proto,
        ));
    }
    let busy: Vec<u64> = sockets
        .iter()
        .filter(|s| wanted.contains(&s.port))
        .map(|s| s.inode)
        .collect();
    let holders = if busy.is_empty() {
        HashMap::new()
    } else {
        find_holders(&busy)
    };
    wanted
        .iter()
        .map(|p| port_check(*p, &sockets, &holders))
        .collect()
}

fn port_check(port: Port, sockets: &[Socket], holders: &HashMap<u64, Holder>) -> Check {
    let name = "Port";
    let inodes: Vec<u64> = sockets
        .iter()
        .filter(|s| s.port == port)
        .map(|s| s.inode)
        .collect();
    if inodes.is_empty() {
        return Check::new(name, Status::Ok, format!("{port} free"));
    }
    let known: Vec<&Holder> = inodes.iter().filter_map(|i| holders.get(i)).collect();
    // Free only if every socket on the port is known to be Sulam's.
    if known.len() == inodes.len() && known.iter().all(|h| h.is_sulam()) {
        let mut units: Vec<&str> = known.iter().filter_map(|h| h.unit.as_deref()).collect();
        units.dedup();
        return Check::new(
            name,
            Status::Ok,
            format!("{port} used by Sulam ({})", units.join(", ")),
        );
    }
    let mut others: Vec<String> = known
        .iter()
        .filter(|h| !h.is_sulam())
        .map(|h| h.to_string())
        .collect();
    others.dedup();
    let who = if others.is_empty() {
        "another program".to_string()
    } else {
        others.join(", ")
    };
    Check::new(name, Status::Fail, format!("{port} is in use by {who}"))
}

/// Parses one `/proc/net/{tcp,tcp6,udp,udp6}` table. TCP sockets count only
/// when listening (state 0A); any bound UDP socket takes its port.
fn parse_table(text: &str, proto: Proto) -> Vec<Socket> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (local, state, inode) = (f.get(1)?, f.get(3)?, f.get(9)?);
            if proto == Proto::Tcp && *state != "0A" {
                return None;
            }
            let port = u16::from_str_radix(local.rsplit_once(':')?.1, 16).ok()?;
            Some(Socket {
                port: Port::new(port, proto),
                inode: inode.parse().ok()?,
            })
        })
        .collect()
}

/// Finds the processes holding the given socket inodes. Reading another
/// process's `fd` directory needs root; without it the holders stay unknown.
fn find_holders(inodes: &[u64]) -> HashMap<u64, Holder> {
    let mut out = HashMap::new();
    let Ok(procs) = fs::read_dir("/proc") else {
        return out;
    };
    for entry in procs.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(fds) = fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Some(inode) = fs::read_link(fd.path())
                .ok()
                .and_then(|t| socket_inode(t.to_str()?))
            else {
                continue;
            };
            if inodes.contains(&inode) && !out.contains_key(&inode) {
                let read = |f: &str| fs::read_to_string(entry.path().join(f)).unwrap_or_default();
                let holder = Holder {
                    pid,
                    command: read("comm").trim().to_string(),
                    unit: systemd_unit(&read("cgroup")),
                };
                out.insert(inode, holder);
            }
        }
    }
    out
}

/// `socket:[12345]` → 12345.
fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

/// The systemd unit in `/proc/<pid>/cgroup`, e.g. `0::/system.slice/nginx.service` → `nginx.service`.
fn systemd_unit(cgroup: &str) -> Option<String> {
    cgroup
        .lines()
        .filter_map(|l| l.splitn(3, ':').nth(2))
        .flat_map(|path| path.split('/').rev())
        .find(|part| part.ends_with(".service"))
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TCP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000:01BB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1001 1 0000000000000000 100 0 0 10 0
   1: 0100007F:20FB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1002 1 0000000000000000 100 0 0 10 0
   2: 0500A8C0:D2F4 0A00A8C0:01BB 01 00000000:00000000 00:00000000 00000000  1000        0 1003 1 0000000000000000 20 4 30 10 -1
";

    const UDP6: &str = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops
  120: 00000000000000000000000000000000:01BB 00000000000000000000000000000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 2001 2 0000000000000000 0
";

    const P443T: Port = Port::new(443, Proto::Tcp);
    const P443U: Port = Port::new(443, Proto::Udp);

    #[test]
    fn parses_tables() {
        // The outgoing connection from port 53988 to a remote 443 is not a listener.
        assert_eq!(
            parse_table(TCP, Proto::Tcp),
            [
                Socket {
                    port: P443T,
                    inode: 1001
                },
                Socket {
                    port: Port::new(8443, Proto::Tcp),
                    inode: 1002
                },
            ]
        );
        assert_eq!(
            parse_table(UDP6, Proto::Udp),
            [Socket {
                port: P443U,
                inode: 2001
            }]
        );
        assert_eq!(parse_table("", Proto::Tcp), []);
    }

    #[test]
    fn reads_links_and_units() {
        assert_eq!(socket_inode("socket:[1001]"), Some(1001));
        assert_eq!(socket_inode("/dev/null"), None);
        assert_eq!(
            systemd_unit("0::/system.slice/nginx.service\n").as_deref(),
            Some("nginx.service")
        );
        assert_eq!(
            systemd_unit(
                "12:pids:/system.slice/sulam-node.service\n0::/system.slice/sulam-node.service\n"
            )
            .as_deref(),
            Some("sulam-node.service")
        );
        assert_eq!(
            systemd_unit("0::/user.slice/user-1000.slice/session-2.scope\n"),
            None
        );
        assert!(is_sulam_unit("sulam-xray.service"));
        assert!(!is_sulam_unit("xray.service"));
        assert!(!is_sulam_unit("sulam-node.socket"));
    }

    fn holder(pid: u32, command: &str, unit: Option<&str>) -> Holder {
        Holder {
            pid,
            command: command.into(),
            unit: unit.map(Into::into),
        }
    }

    #[test]
    fn free_port() {
        let c = port_check(
            Port::new(80, Proto::Tcp),
            &parse_table(TCP, Proto::Tcp),
            &HashMap::new(),
        );
        assert_eq!((c.status, c.detail.as_str()), (Status::Ok, "80/tcp free"));
    }

    #[test]
    fn port_held_by_another_program() {
        let sockets = parse_table(TCP, Proto::Tcp);
        let holders = HashMap::from([(1001, holder(812, "nginx", Some("nginx.service")))]);
        let c = port_check(P443T, &sockets, &holders);
        assert_eq!(
            (c.status, c.detail.as_str()),
            (
                Status::Fail,
                "443/tcp is in use by nginx (pid 812, nginx.service)"
            )
        );
    }

    #[test]
    fn xray_from_another_panel_is_not_sulam() {
        let sockets = parse_table(TCP, Proto::Tcp);
        let holders = HashMap::from([(1001, holder(900, "xray", Some("x-ui.service")))]);
        assert_eq!(port_check(P443T, &sockets, &holders).status, Status::Fail);
    }

    #[test]
    fn port_held_by_sulam_counts_as_free() {
        let sockets = parse_table(UDP6, Proto::Udp);
        let holders =
            HashMap::from([(2001, holder(77, "hysteria", Some("sulam-hysteria.service")))]);
        let c = port_check(P443U, &sockets, &holders);
        assert_eq!(
            (c.status, c.detail.as_str()),
            (Status::Ok, "443/udp used by Sulam (sulam-hysteria.service)")
        );
    }

    #[test]
    fn unknown_holder_fails() {
        // Not root: the holder cannot be found, so the port is not assumed free.
        let c = port_check(P443T, &parse_table(TCP, Proto::Tcp), &HashMap::new());
        assert_eq!(
            (c.status, c.detail.as_str()),
            (Status::Fail, "443/tcp is in use by another program")
        );
    }

    #[test]
    fn mixed_holders_fail() {
        let sockets = [
            Socket {
                port: P443T,
                inode: 1,
            },
            Socket {
                port: P443T,
                inode: 2,
            },
        ];
        let holders = HashMap::from([
            (1, holder(10, "xray", Some("sulam-xray.service"))),
            (2, holder(11, "caddy", Some("caddy.service"))),
        ]);
        let c = port_check(P443T, &sockets, &holders);
        assert_eq!(
            (c.status, c.detail.as_str()),
            (
                Status::Fail,
                "443/tcp is in use by caddy (pid 11, caddy.service)"
            )
        );

        // One socket known to be Sulam's, the other unknown: not free.
        let holders = HashMap::from([(1, holder(10, "xray", Some("sulam-xray.service")))]);
        assert_eq!(port_check(P443T, &sockets, &holders).status, Status::Fail);
    }
}
