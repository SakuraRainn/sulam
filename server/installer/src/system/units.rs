//! The systemd units Sulam installs. All are named `sulam-*.service`, which
//! preflight relies on to tell Sulam's own ports from others
//! (docs/design/installer.md, "Setup flow").
//!
//! - `sulam-firewall.service` loads Sulam's nftables table at boot, after the
//!   distro's own firewall loader, so a loader that flushes the ruleset
//!   (Debian's `nftables.service`) does not wipe it. It does not edit
//!   `/etc/nftables.conf`.
//! - `sulam-control.service` runs the control server. It holds no Eravon
//!   passcode and runs no `eravon`: `sulam-eravon.service`, the seller-key
//!   helper, does that for it, as its own user, and allows only the verbs
//!   the server needs (server/control/src/helper.rs).
//! - `sulam-sanctions.timer` and `sulam-payout.timer` run `sulam-control
//!   sanctions-fetch` and `sulam-control payout` once a day, each as a
//!   oneshot service of its own. The payout runs as its own user,
//!   `sulam-payout`, so the control server's user cannot read the payout
//!   key's credential or trace it.
//! - `sulam-node.service` runs sulam-node, which starts Xray and Hysteria as
//!   its own child processes (docs/design/node.md: it "configures and runs"
//!   them). One unit means one sandbox and one capability grant for the
//!   proxy ports, and sulam-node can rewrite their configs and restart them
//!   without any right to manage systemd units.
//!
//! sulam-node exits with code 0 when the control server answers
//! `403 node_removed`, so its unit restarts it only on failure, never always.
//!
//! sulam-node runs with the group `sulam-node`, which only it (and so Xray and
//! Hysteria) has; Sulam's firewall refuses new connections from that group
//! to the server's own addresses (system/nft.rs).
//!
//! The services run as the `sulam` user with only CAP_NET_BIND_SERVICE (for
//! ports 80, 443 and 8443) and a read-only view of the system. Step 10 starts
//! and enables them; step 2 only writes them.

use crate::paths;

pub const FIREWALL: &str = "sulam-firewall.service";
pub const CONTROL: &str = "sulam-control.service";
/// The seller-key helper: `sulam-control eravon-helper`, as
/// [`super::ERAVON_USER`] (docs/design/control.md, "Seller-key helper").
pub const ERAVON: &str = "sulam-eravon.service";
pub const NODE: &str = "sulam-node.service";
/// `sulam-control sanctions-fetch`, once a day by [`SANCTIONS_TIMER`]
/// (docs/design/control.md#sanctions-list).
pub const SANCTIONS: &str = "sulam-sanctions.service";
pub const SANCTIONS_TIMER: &str = "sulam-sanctions.timer";
/// `sulam-control payout`, once a day by [`PAYOUT_TIMER`]
/// (docs/design/split.md, "Payout").
pub const PAYOUT: &str = "sulam-payout.service";
pub const PAYOUT_TIMER: &str = "sulam-payout.timer";
/// The credential name `sulam-control payout` reads the payout key under:
/// `$CREDENTIALS_DIRECTORY/payout.key`.
pub const PAYOUT_KEY_CREDENTIAL: &str = "payout.key";

/// Hardening shared by the control server and the node.
const HARDENING: &str = "\
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
ProtectProc=invisible
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
RemoveIPC=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallErrorNumber=EPERM
UMask=0077
";

pub fn firewall(nft: &str) -> String {
    let script = paths::FIREWALL_SCRIPT;
    format!(
        "\
# Written by `sulam install` (step 2). Loads Sulam's own nftables table
# (inet sulam) and nothing else; stopping it deletes only that table.
[Unit]
Description=Sulam firewall (nftables table inet sulam)
DefaultDependencies=no
After=local-fs.target nftables.service netfilter-persistent.service
Before=network-pre.target shutdown.target
Wants=network-pre.target
Conflicts=shutdown.target
# A restart of the distro's loader flushes the ruleset; load ours again after it.
PartOf=nftables.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart={nft} -f {script}
ExecReload={nft} -f {script}
ExecStop=-{nft} delete table inet sulam
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
CapabilityBoundingSet=CAP_NET_ADMIN
RestrictAddressFamilies=AF_NETLINK AF_UNIX

[Install]
WantedBy=sysinit.target
"
    )
}

/// The credential name the seller-key helper reads the Eravon vault
/// passcode under: `$CREDENTIALS_DIRECTORY/eravon.pass`.
pub const ERAVON_PASS_CREDENTIAL: &str = "eravon.pass";

/// Seconds one `eravon` run may take, as written to control.json
/// (`eravon.timeout_secs`).
pub const ERAVON_TIMEOUT_SECS: u64 = 300;

/// The control server's own wait on SIGTERM beyond one `eravon` run
/// (sulam-control `config::STOP_MARGIN_SECS`).
const CONTROL_STOP_MARGIN_SECS: u64 = 15;

/// `TimeoutStopSec` of sulam-control: longer than its own wait on SIGTERM
/// (one `eravon` run and a margin), so systemd does not kill a run the
/// server is still waiting for. The default 90 s is shorter than one run.
pub const CONTROL_STOP_TIMEOUT_SECS: u64 = ERAVON_TIMEOUT_SECS + CONTROL_STOP_MARGIN_SECS + 15;

/// The control unit's `LimitNOFILE`: well above the web and management
/// listeners' connection caps together (server/control/src/http.rs), with
/// room for the state file, the admin socket and `eravon`'s pipes.
pub const CONTROL_NOFILE: u32 = 65_536;

pub fn control() -> String {
    let bin = paths::BIN_DIR;
    let stop = CONTROL_STOP_TIMEOUT_SECS;
    let tls = paths::TLS_DIR;
    let var_control = paths::VAR_CONTROL;
    let config = paths::CONTROL_CONFIG;
    format!(
        "\
# Written by `sulam install` (step 2). The control server
# (docs/design/control.md). It faces the internet, so it holds no Eravon
# passcode: {ERAVON} runs `eravon` for it, verbs it allows only.
[Unit]
Description=Sulam control server
After=network-online.target {FIREWALL} {ERAVON}
Wants=network-online.target {FIREWALL} {ERAVON}

[Service]
Type=simple
User=sulam
Group=sulam
ExecStart={bin}/sulam-control --config {config} serve
Restart=on-failure
RestartSec=5s
# On stop the server lets the order step running, and the helper's
# `eravon` run for it, finish before it exits. SIGTERM goes to the server
# only (mixed); what is left at the end gets SIGKILL.
KillMode=mixed
TimeoutStopSec={stop}
StateDirectory=sulam/control
StateDirectoryMode=0700
WorkingDirectory={var_control}
Environment=HOME={var_control}
# Renews the dashboard certificate in place.
ReadWritePaths={tls}
# Room for the server's own connection caps (web and management listeners);
# systemd's default soft limit is 1024.
LimitNOFILE={CONTROL_NOFILE}
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
{HARDENING}
[Install]
WantedBy=multi-user.target
"
    )
}

/// The seller-key helper (docs/design/control.md, "Seller-key helper"). Its
/// own user owns the Eravon data root and alone gets the vault passcode. It
/// listens on a socket in its runtime directory (0750 with the group
/// `sulam`, the socket 0660), for the control server only.
pub fn eravon() -> String {
    let bin = paths::BIN_DIR;
    let stop = CONTROL_STOP_TIMEOUT_SECS;
    let pass = paths::ERAVON_PASS;
    let home = paths::ERAVON_HOME;
    let config = paths::CONTROL_CONFIG;
    let user = super::ERAVON_USER;
    format!(
        "\
# Written by `sulam install` (step 2). The seller-key helper: runs the
# `eravon` command line for {CONTROL}, only the verbs it needs, as its own
# user, with the vault passcode.
[Unit]
Description=Sulam seller-key helper (Eravon)
After=network-online.target
Wants=network-online.target
Before={CONTROL}

[Service]
Type=simple
User={user}
# The group of the control server: it reads control.json (root:sulam 0640)
# and shares the socket with sulam-control, nothing else.
Group=sulam
ExecStart={bin}/sulam-control --config {config} eravon-helper
Restart=on-failure
RestartSec=5s
# A run going finishes before the helper exits.
KillMode=mixed
TimeoutStopSec={stop}
StateDirectory=sulam/eravon
StateDirectoryMode=0700
WorkingDirectory={home}
# The eravon command line keeps a per-machine mark under HOME and fails
# with E_STORE_MACHINE if it cannot.
Environment=HOME={home}
# The Eravon vault passcode stays root:root 0600 on disk; systemd hands a
# copy to this service only. The helper copies it to a 0600 file in a
# private folder of its runtime directory, in memory.
LoadCredential={ERAVON_PASS_CREDENTIAL}:{pass}
RuntimeDirectory=sulam-eravon
RuntimeDirectoryMode=0750
CapabilityBoundingSet=
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
{HARDENING}
[Install]
WantedBy=multi-user.target
"
    )
}

/// The daily fetch of the OFAC SDN list into the control server's list
/// file. It writes only there (the control server's state directory), and
/// a failed fetch leaves the old list in place.
pub fn sanctions() -> String {
    let bin = paths::BIN_DIR;
    let var_control = paths::VAR_CONTROL;
    let config = paths::CONTROL_CONFIG;
    format!(
        "\
# Written by `sulam install` (step 2). Fetches the OFAC SDN list from the
# US Treasury for screening (docs/design/control.md#sanctions-list).
[Unit]
Description=Sulam sanctions list fetch (OFAC SDN)
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
User=sulam
Group=sulam
ExecStart={bin}/sulam-control --config {config} sanctions-fetch
TimeoutStartSec=15min
StateDirectory=sulam/control
StateDirectoryMode=0700
WorkingDirectory={var_control}
CapabilityBoundingSet=
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
{HARDENING}"
    )
}

/// Runs [`SANCTIONS`] once a day, and at boot if a run was missed.
pub fn sanctions_timer() -> String {
    format!(
        "\
# Written by `sulam install` (step 2). Fetches the sanctions list daily.
[Unit]
Description=Daily fetch of Sulam's sanctions list

[Timer]
OnCalendar=daily
RandomizedDelaySec=1h
Persistent=true
Unit={SANCTIONS}

[Install]
WantedBy=timers.target
"
    )
}

/// The daily payout of the split. A unit of its own, not part of the
/// control server: only this short run gets the payout key, and the
/// long-running server, which faces the internet, never holds it.
pub fn payout() -> String {
    let bin = paths::BIN_DIR;
    let dir = paths::PAYOUT_DIR;
    let config = paths::CONTROL_CONFIG;
    let key = paths::PAYOUT_KEY;
    let user = super::PAYOUT_USER;
    format!(
        "\
# Written by `sulam install` (step 2). Pays out the split: distribute() and
# withdraw() for each recipient, from the payout key, which only holds ETH
# for gas (docs/design/split.md, \"Payout\").
[Unit]
Description=Sulam split payout
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
# Its own user, not sulam's: the control server cannot read the key's
# credential or trace this process. The group reads control.json, and
# `sulam-control queue` reads the status file in its folder (0750).
User={user}
Group=sulam
ExecStart={bin}/sulam-control --config {config} payout
TimeoutStartSec=1h
StateDirectory=sulam/payout
StateDirectoryMode=0750
WorkingDirectory={dir}
# The payout key stays root:root 0600 on disk; systemd hands a copy to this
# service only, in its private credentials directory. Step 6 creates it.
LoadCredential={PAYOUT_KEY_CREDENTIAL}:{key}
CapabilityBoundingSet=
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
{HARDENING}"
    )
}

/// Runs [`PAYOUT`] once a day, and at boot if a run was missed.
pub fn payout_timer() -> String {
    format!(
        "\
# Written by `sulam install` (step 2). Pays out the split daily, once it
# holds the threshold; step 10 turns it on.
[Unit]
Description=Daily payout of Sulam's split

[Timer]
OnCalendar=daily
RandomizedDelaySec=1h
Persistent=true
Unit={PAYOUT}

[Install]
WantedBy=timers.target
"
    )
}

pub fn node() -> String {
    let bin = paths::BIN_DIR;
    let group = super::nft::NODE_GROUP;
    let (etc_node, var_node) = (paths::ETC_NODE, paths::VAR_NODE);
    let challenge = paths::ACME_CHALLENGE;
    format!(
        "\
# Written by `sulam install` (step 2). sulam-node (docs/design/node.md);
# it starts Xray and Hysteria from {bin} as its own child processes.
# It needs Sulam's firewall (port 25 blocked, no port forwarding) to be loaded.
[Unit]
Description=Sulam node (Xray and Hysteria)
After=network-online.target {FIREWALL}
Wants=network-online.target
Requires={FIREWALL}

[Service]
Type=simple
User=sulam
# A group of its own, which Xray and Hysteria inherit: Sulam's firewall
# refuses new connections from this group to the server's own addresses.
Group={group}
ExecStart={bin}/sulam-node run
Restart=on-failure
RestartSec=5s
# {var_node}: state.json and counters.json (writable as the StateDirectory).
StateDirectory=sulam/node
StateDirectoryMode=0700
WorkingDirectory={var_node}
# Renews node.key and node.crt in place (node.*.new, then rename), and the
# certificate of the node's own domain in {etc_node}/tls.
ReadWritePaths={etc_node}
# ACME challenge files: with [node] site_target sulam-node writes its own
# there, for the operator's web server on port 80 to serve. `-`: a missing
# folder does not stop the unit (step 2 makes it).
ReadWritePaths=-{challenge}
LimitNOFILE=1048576
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK
MemoryDenyWriteExecute=yes
{HARDENING}
[Install]
WantedBy=multi-user.target
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(unit: &str) -> Vec<&str> {
        unit.lines()
            .filter(|l| !l.starts_with('#') && l.contains('='))
            .collect()
    }

    #[test]
    fn names_are_sulam_units() {
        for u in [FIREWALL, CONTROL, ERAVON, NODE] {
            assert!(u.starts_with("sulam-") && u.ends_with(".service"));
        }
    }

    #[test]
    fn services_run_hardened_as_sulam() {
        for unit in [control(), node()] {
            let k = keys(&unit);
            for want in [
                "User=sulam",
                "NoNewPrivileges=yes",
                "ProtectSystem=strict",
                "ProtectHome=yes",
                "PrivateTmp=yes",
                "CapabilityBoundingSet=CAP_NET_BIND_SERVICE",
                "AmbientCapabilities=CAP_NET_BIND_SERVICE",
            ] {
                assert!(k.contains(&want), "missing {want} in\n{unit}");
            }
            assert!(!unit.contains("User=root"));
        }
        assert!(keys(&control()).contains(
            &"ExecStart=/opt/sulam/bin/sulam-control --config /etc/sulam/control/control.json serve"
        ));
        assert!(keys(&node()).contains(&"ExecStart=/opt/sulam/bin/sulam-node run"));
        // The node writes only its own folder and the challenge folder.
        let n = node();
        let rw: Vec<&str> = keys(&n)
            .into_iter()
            .filter(|l| l.starts_with("ReadWritePaths="))
            .collect();
        assert_eq!(
            rw,
            [
                "ReadWritePaths=/etc/sulam/node",
                "ReadWritePaths=-/var/lib/sulam/acme-challenge"
            ]
        );
    }

    /// Finding 4 of the 2026-12-18 review: the control server's soft limit
    /// of open files is raised above its own connection caps, as the
    /// node's is, so slow clients cannot take the descriptors `eravon` and
    /// the state file need.
    #[test]
    fn the_control_unit_raises_its_open_file_limit() {
        let unit = control();
        assert!(keys(&unit).contains(&"LimitNOFILE=65536"), "{unit}");
    }

    #[test]
    fn the_control_servers_home_is_its_writable_state_directory() {
        let unit = control();
        let k = keys(&unit);
        assert!(
            k.contains(&"Environment=HOME=/var/lib/sulam/control"),
            "{unit}"
        );
        let state_dir = k
            .iter()
            .find_map(|l| l.strip_prefix("StateDirectory="))
            .expect("StateDirectory");
        // StateDirectory= is relative to /var/lib, created and owned by User=,
        // and writable under ProtectSystem=strict.
        assert_eq!(format!("/var/lib/{state_dir}"), paths::VAR_CONTROL);
        assert!(k.contains(&"User=sulam") && k.contains(&"ProtectSystem=strict"));
        assert!(
            !k.iter()
                .any(|l| l.starts_with("ProtectHome=") && l.contains("tmpfs"))
        );
        assert!(k.contains(&"WorkingDirectory=/var/lib/sulam/control"));
    }

    #[test]
    fn the_control_server_has_time_to_finish_an_eravon_run_on_stop() {
        let unit = control();
        let k = keys(&unit);
        // SIGTERM to the server only: its `eravon` child is not signalled.
        assert!(k.contains(&"KillMode=mixed"), "{unit}");
        let stop: u64 = k
            .iter()
            .find_map(|l| l.strip_prefix("TimeoutStopSec="))
            .expect("TimeoutStopSec")
            .parse()
            .unwrap();
        // Longer than the server's own wait: one run, then the margin.
        assert!(
            stop > ERAVON_TIMEOUT_SECS + CONTROL_STOP_MARGIN_SECS,
            "{stop}"
        );
        assert_eq!(stop, 330);
        // Only the helper runs eravon, and the control server waits for it.
        assert!(keys(&eravon()).contains(&"TimeoutStopSec=330"));
        assert!(!node().contains("KillMode="));
    }

    /// Finding 12 of the 2026-12-18 review: only the helper gets the
    /// passcode; the control server, which faces the internet, does not.
    #[test]
    fn only_the_helper_gets_the_passcode_as_a_credential() {
        let unit = eravon();
        let k = keys(&unit);
        for want in [
            "User=sulam-eravon",
            "Group=sulam",
            "ExecStart=/opt/sulam/bin/sulam-control --config /etc/sulam/control/control.json eravon-helper",
            "LoadCredential=eravon.pass:/etc/sulam/control/eravon.pass",
            "StateDirectory=sulam/eravon",
            "StateDirectoryMode=0700",
            "Environment=HOME=/var/lib/sulam/eravon",
            "WorkingDirectory=/var/lib/sulam/eravon",
            "RuntimeDirectory=sulam-eravon",
            "RuntimeDirectoryMode=0750",
            "CapabilityBoundingSet=",
            "NoNewPrivileges=yes",
            "ProtectSystem=strict",
            "ProtectHome=yes",
            "PrivateTmp=yes",
            "KillMode=mixed",
            "Restart=on-failure",
            "WantedBy=multi-user.target",
        ] {
            assert!(k.contains(&want), "missing {want} in\n{unit}");
        }
        assert_eq!(format!("/var/lib/{}", "sulam/eravon"), paths::ERAVON_HOME);
        assert!(paths::ERAVON_DATA.starts_with(paths::ERAVON_HOME));
        assert!(paths::ERAVON_SOCKET.starts_with("/run/sulam-eravon/"));
        // The passcode file itself is not opened up to the service.
        assert!(!k.iter().any(|l| (l.starts_with("ReadWritePaths=")
            || l.starts_with("ReadOnlyPaths="))
            && l.contains("/etc/sulam/control")));
        // No other unit gets it.
        for other in [control(), node(), sanctions(), payout()] {
            assert!(!other.contains("eravon.pass"), "{other}");
        }
        // The control server waits for the helper, and has no credential.
        let c = control();
        let k = keys(&c);
        assert!(
            k.contains(&"Wants=network-online.target sulam-firewall.service sulam-eravon.service"),
            "{c}"
        );
        assert!(!k.iter().any(|l| l.starts_with("LoadCredential=")), "{c}");
        assert!(!k.iter().any(|l| l.starts_with("RuntimeDirectory=")), "{c}");
    }

    #[test]
    fn the_sanctions_list_is_fetched_daily_as_sulam() {
        let unit = sanctions();
        let k = keys(&unit);
        for want in [
            "Type=oneshot",
            "User=sulam",
            "ExecStart=/opt/sulam/bin/sulam-control --config /etc/sulam/control/control.json sanctions-fetch",
            "StateDirectory=sulam/control",
            "CapabilityBoundingSet=",
            "NoNewPrivileges=yes",
            "ProtectSystem=strict",
        ] {
            assert!(k.contains(&want), "missing {want} in\n{unit}");
        }
        assert!(!unit.contains("eravon.pass") && !unit.contains("[Install]"));
        let timer = sanctions_timer();
        let k = keys(&timer);
        for want in [
            "OnCalendar=daily",
            "Persistent=true",
            "Unit=sulam-sanctions.service",
            "WantedBy=timers.target",
        ] {
            assert!(k.contains(&want), "missing {want} in\n{timer}");
        }
        assert!(SANCTIONS.starts_with("sulam-") && SANCTIONS.ends_with(".service"));
    }

    #[test]
    fn the_payout_runs_daily_as_its_own_user_with_the_key_as_a_credential() {
        let unit = payout();
        let k = keys(&unit);
        for want in [
            "Type=oneshot",
            "User=sulam-payout",
            "Group=sulam",
            "ExecStart=/opt/sulam/bin/sulam-control --config /etc/sulam/control/control.json payout",
            "StateDirectory=sulam/payout",
            "StateDirectoryMode=0750",
            "WorkingDirectory=/var/lib/sulam/payout",
            "LoadCredential=payout.key:/etc/sulam/control/payout.key",
            "CapabilityBoundingSet=",
            "NoNewPrivileges=yes",
            "ProtectSystem=strict",
        ] {
            assert!(k.contains(&want), "missing {want} in\n{unit}");
        }
        // The key file itself is not opened up, and no other unit gets it.
        assert!(!k.iter().any(|l| (l.starts_with("ReadWritePaths=")
            || l.starts_with("ReadOnlyPaths="))
            && l.contains("/etc/sulam/control")));
        for other in [control(), node(), sanctions()] {
            assert!(!other.contains("payout.key"), "{other}");
        }
        assert!(!unit.contains("eravon.pass") && !unit.contains("[Install]"));
        let timer = payout_timer();
        let k = keys(&timer);
        for want in [
            "OnCalendar=daily",
            "Persistent=true",
            "Unit=sulam-payout.service",
            "WantedBy=timers.target",
        ] {
            assert!(k.contains(&want), "missing {want} in\n{timer}");
        }
        assert!(PAYOUT.starts_with("sulam-") && PAYOUT.ends_with(".service"));
    }

    #[test]
    fn only_the_node_runs_in_the_node_group() {
        // The firewall matches this group (system/nft.rs); sulam-control and
        // the daily runs must not be in it.
        assert!(keys(&node()).contains(&"Group=sulam-node"), "{}", node());
        for unit in [control(), eravon(), sanctions(), payout()] {
            assert!(keys(&unit).contains(&"Group=sulam"), "{unit}");
            assert!(!keys(&unit).contains(&"Group=sulam-node"), "{unit}");
        }
    }

    #[test]
    fn the_node_needs_the_firewall() {
        assert!(keys(&node()).contains(&"Requires=sulam-firewall.service"));
    }

    #[test]
    fn the_node_can_write_its_key_and_state() {
        // ProtectSystem=strict makes /etc and /var read-only; these are the
        // two places sulam-node writes (docs/design/protocol.md on the node
        // branch: /etc/sulam/node/node.{key,crt}, /var/lib/sulam/node/*.json).
        let unit = node();
        let k = keys(&unit);
        assert!(k.contains(&"ProtectSystem=strict"));
        assert!(k.contains(&"ReadWritePaths=/etc/sulam/node"), "{unit}");
        // StateDirectory= is writable under ProtectSystem=strict and owned by User=.
        assert!(k.contains(&"StateDirectory=sulam/node"), "{unit}");
        assert!(
            k.contains(&"WorkingDirectory=/var/lib/sulam/node"),
            "{unit}"
        );
        assert_eq!(format!("/var/lib/{}", "sulam/node"), paths::VAR_NODE);
    }

    #[test]
    fn a_removed_node_is_not_restarted() {
        // On 403 node_removed sulam-node exits 0; Restart=always would start
        // it again in a loop.
        for unit in [node(), control()] {
            let k = keys(&unit);
            assert!(k.contains(&"Restart=on-failure"), "{unit}");
            assert!(!k.iter().any(|l| l.starts_with("Restart=always")), "{unit}");
        }
    }

    #[test]
    fn the_firewall_unit_loads_and_removes_only_our_table() {
        let u = firewall("/usr/sbin/nft");
        let k = keys(&u);
        assert!(k.contains(&"ExecStart=/usr/sbin/nft -f /etc/sulam/firewall.nft"));
        assert!(k.contains(&"ExecStop=-/usr/sbin/nft delete table inet sulam"));
        assert!(k.contains(&"Type=oneshot"));
        assert!(k.contains(&"RemainAfterExit=yes"));
        assert!(
            !k.iter()
                .any(|l| l.contains("flush") || l.contains("ruleset"))
        );
        assert!(!u.contains("/etc/nftables.conf"));
    }
}
