//! Xray: VLESS + Reality on 443/tcp, its config, and its gRPC API on a Unix
//! socket (HandlerService to add and remove users, StatsService to read
//! per-user traffic with reset).
//!
//! Checked against Xray-core v26.11.9 (the proposed pin):
//! - `log.access: "none"` turns the access log off; a `log` block without
//!   `access` would turn it on, to the console (infra/conf/log.go).
//!   `loglevel: "error"`; `maskAddress: "full"` masks any address that still
//!   reaches the error log (app/log/log.go).
//! - `api.listen` serves the API on that address only, without a
//!   dokodemo-door inbound. A value starting with `/` is a Unix socket path,
//!   not a TCP address (app/commander/commander.go, `Commander.Start`).
//!   A `,<octal>` suffix sets the socket file's mode after bind, and Xray
//!   holds an flock on `<path>.lock` while it listens
//!   (transport/internet/system_listener.go, `DefaultListener.Listen`;
//!   transport/internet/filelocker_other.go). Go removes the socket on a
//!   clean close but not when Xray is killed, so a stale socket is removed
//!   before each start.
//! - Per-user stats `user>>>[email]>>>traffic>>>uplink|downlink` need
//!   `policy.levels.0.statsUserUplink/Downlink`. `statsUserOnline` stays off:
//!   it keeps users' IPs for `GetStatsOnlineIpList`.
//! - `QueryStats{pattern, reset}` matches by substring and, with `reset`,
//!   returns each value and sets it to 0 (app/stats/command/command.go).
//! - `AlterInbound` with `AddUserOperation` / `RemoveUserOperation` changes
//!   users without a restart (app/proxyman/command/command.go). Removing a
//!   user does not close its open connections (proxy/vless/inbound/inbound.go),
//!   see [`crate::core::xray_lingering`].
//! - Reality's `target` (the older name `dest` is read too) is a
//!   `host:port`, a bare port, or a Unix socket path; `serverNames` lists
//!   the names clients may send (infra/conf/transport_security.go:27-52,
//!   59-96). With the node's own site, the target is that site on
//!   `127.0.0.1:<site port>` (or the operator's `site_target`) and the only
//!   server name is the node's domain. REALITY (XTLS/REALITY 4bb46b2,
//!   tls.go:336-376) accepts a target whose Server Hello is TLS 1.3 with an
//!   X25519 or X25519MLKEM768 key share, followed by a Change Cipher Spec
//!   record; rustls, which serves the local site, sends both (its
//!   `emit_fake_ccs`, server/tls13.rs, outside QUIC).
//! - freedom blocks private and loopback destinations by default for VLESS
//!   inbounds (proxy/freedom/freedom.go `getDefaultFinalRule`). The config
//!   still lists [`crate::blocklist`] in `finalRules`, so the coverage does
//!   not depend on that default.
//! - With a node address of its own (`listen`), buyers' traffic leaves from
//!   it. `sendThrough` on the outbound sets the source address
//!   (infra/conf/xray.go `OutboundDetourConfig.Build`;
//!   app/proxyman/outbound/handler.go `SetOutboundGateway`;
//!   transport/internet/system_dialer.go `resolveSrcAddr`, used for TCP and
//!   UDP). `streamSettings.sockopt.domainStrategy` `ForceIPv4` (or
//!   `ForceIPv6`) resolves names to that family only and fails when there
//!   is none, with no fallback to the system resolver
//!   (transport/internet/dialer.go `DialSystem`, `LookupForIP`, which also
//!   asks only for the source's family; config.go `strategy`). freedom's
//!   own `finalRules` check uses the same lookup (proxy/freedom/freedom.go).
//!   A destination of the other family fails to dial from a socket bound to
//!   the source. `freedom.domainStrategy` is deprecated and moved to
//!   `sockopt.domainStrategy` (infra/conf/xray.go), so the latter is used.
//!   Without `listen` neither key is written and the config is unchanged.
//! - Traffic to China is refused (docs/design/node.md, "Traffic to China"):
//!   routing rules send `geosite:cn` (by domain) and `geoip:cn` (by
//!   address) to a `blackhole` outbound. `geosite:` and `geoip:` read
//!   `geosite.dat` and `geoip.dat` (common/geodata/rule_parser.go), found
//!   through `XRAY_LOCATION_ASSET`, else next to the binary
//!   (common/platform/others.go `GetAssetLocation`); sulam-node sets that
//!   variable to the folder the installer puts them in. Xray opens each
//!   file and looks the code up while it reads the config
//!   (common/geodata/geodat_loader.go `checkFile`), so a missing file or
//!   code stops it at start, never later. `domainStrategy: IPIfNonMatch`:
//!   a domain that matches no rule is resolved and the rules are tried
//!   again on its addresses (app/router/router.go `pickRouteInternal`),
//!   so a name outside the site list that points into China is refused
//!   too. That lookup failing is logged at `info` only, below the level
//!   Xray runs at (features/routing/dns/context.go). Two rules, since the
//!   fields of one rule must all match. Each field rule needs an
//!   `outboundTag` and nothing else (infra/conf/router.go
//!   `parseFieldRule`). Traffic no rule matches goes to the first
//!   outbound, `direct` (app/proxyman/outbound/outbound.go `AddHandler`),
//!   where freedom's `finalRules` still block private ranges and port 25.
//!   The routing does not touch `sendThrough` or `sockopt`, which apply
//!   only when `direct` dials.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::blocklist;
use crate::core::Delta;
use crate::http::{self, GrpcError};
use crate::keys::RealityKey;
use crate::settings::NodeSettings;

/// The tag of the VLESS inbound, used by `AlterInbound`.
pub const INBOUND_TAG: &str = "vless-in";
/// The tag of the outbound that drops what the routing refuses.
pub const BLOCK_TAG: &str = "block";
/// VLESS flow used with Reality.
pub const FLOW: &str = "xtls-rprx-vision";

const ADD_USER: &str = "xray.app.proxyman.command.AddUserOperation";
const REMOVE_USER: &str = "xray.app.proxyman.command.RemoveUserOperation";
const VLESS_ACCOUNT: &str = "xray.proxy.vless.Account";
const ALTER_INBOUND: &str = "/xray.app.proxyman.command.HandlerService/AlterInbound";
const QUERY_STATS: &str = "/xray.app.stats.command.StatsService/QueryStats";
const STATS_PREFIX: &str = "user>>>";

const API_TIMEOUT: Duration = Duration::from_secs(10);

/// Extra settings only tests use.
#[derive(Debug, Clone, Default)]
pub struct TestHooks {
    /// Allow destinations on 127.0.0.0/8, so a loopback test can reach a
    /// local server through the proxy. Never set outside tests.
    pub allow_loopback: bool,
}

/// The Xray config: `users` are `(id, vless_uuid)` of the credentials that
/// may be used now.
pub fn config(
    s: &NodeSettings,
    reality: &RealityKey,
    api_sock: &Path,
    users: &[(String, String)],
    hooks: &TestHooks,
) -> Value {
    let clients: Vec<Value> = users
        .iter()
        .map(|(id, uuid)| json!({"id": uuid, "email": id, "flow": FLOW, "level": 0}))
        .collect();
    let mut final_rules = vec![
        // Outbound SMTP is blocked here too, besides the nftables rule.
        json!({"action": "block", "network": "tcp", "port": "25", "logLevel": "none"}),
        // Listed in full rather than relying on freedom's default rule, which
        // may not apply once `finalRules` is set.
        json!({"action": "block", "ip": blocklist::blocked_cidrs(s), "logLevel": "none"}),
    ];
    if hooks.allow_loopback {
        final_rules.insert(0, json!({"action": "allow", "ip": ["127.0.0.0/8"]}));
    }
    let mut inbound = json!({
        "tag": INBOUND_TAG,
        "port": s.vless_port,
        "protocol": "vless",
        "settings": {"clients": clients, "decryption": "none"},
        "streamSettings": {
            "network": "raw",
            "security": "reality",
            "realitySettings": {
                "show": false,
                "target": s.reality_target(),
                "xver": 0,
                "serverNames": [s.reality_server_name()],
                "privateKey": reality.private,
                "shortIds": [s.reality_short_id],
            },
        },
        "sniffing": {"enabled": false},
    });
    if let Some(l) = &s.listen {
        inbound["listen"] = json!(l);
    }
    json!({
        "log": {
            "access": "none",
            "error": "",
            "loglevel": "error",
            "dnsLog": false,
            "maskAddress": "full",
        },
        "api": {
            "tag": "api",
            "listen": format!("{},0600", api_sock.display()),
            "services": ["HandlerService", "StatsService"],
        },
        "stats": {},
        "policy": {
            "levels": {
                "0": {
                    "handshake": 4,
                    "connIdle": 300,
                    "statsUserUplink": true,
                    "statsUserDownlink": true,
                    "statsUserOnline": false,
                },
            },
            "system": {
                "statsInboundUplink": false,
                "statsInboundDownlink": false,
                "statsOutboundUplink": false,
                "statsOutboundDownlink": false,
            },
        },
        "inbounds": [inbound],
        // `direct` first: the default for traffic no rule matches.
        "outbounds": [
            direct_outbound(s, final_rules),
            {"tag": BLOCK_TAG, "protocol": "blackhole"},
        ],
        "routing": routing(),
    })
}

/// Traffic to China goes to the blackhole: by the domain asked for, and by
/// address (the one asked for, or the domain's once resolved).
fn routing() -> Value {
    json!({
        "domainStrategy": "IPIfNonMatch",
        "rules": [
            {"domain": ["geosite:cn"], "outboundTag": BLOCK_TAG},
            {"ip": ["geoip:cn"], "outboundTag": BLOCK_TAG},
        ],
    })
}

/// The freedom outbound buyers' traffic leaves by. With a node address of
/// its own ([`NodeSettings::egress_address`]) it is sent from that address,
/// and only to destinations of the same family: never from another address
/// of the server, such as the shop's.
fn direct_outbound(s: &NodeSettings, final_rules: Vec<Value>) -> Value {
    let mut out = json!({
        "tag": "direct",
        "protocol": "freedom",
        "settings": {"finalRules": final_rules},
    });
    if let Some(ip) = s.egress_address() {
        let strategy = if ip.is_ipv4() {
            "ForceIPv4"
        } else {
            "ForceIPv6"
        };
        out["sendThrough"] = json!(ip.to_string());
        out["streamSettings"] = json!({"sockopt": {"domainStrategy": strategy}});
    }
    out
}

// ---------------------------------------------------------------------------
// Protocol Buffers, by hand: the few messages the API calls need.
// ---------------------------------------------------------------------------

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn put_bytes(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    put_varint(out, u64::from(field << 3 | 2));
    put_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn put_bool(out: &mut Vec<u8>, field: u32, v: bool) {
    if v {
        put_varint(out, u64::from(field << 3));
        put_varint(out, 1);
    }
}

/// `xray.common.serial.TypedMessage{type = 1, value = 2}`.
fn typed(type_name: &str, value: &[u8]) -> Vec<u8> {
    let mut m = Vec::new();
    put_bytes(&mut m, 1, type_name.as_bytes());
    put_bytes(&mut m, 2, value);
    m
}

/// `AlterInboundRequest{tag = 1, operation = 2}` adding one VLESS user:
/// `User{level = 1, email = 2, account = 3}`, `vless.Account{id = 1, flow = 2}`.
pub fn add_user_request(id: &str, uuid: &str) -> Vec<u8> {
    let mut account = Vec::new();
    put_bytes(&mut account, 1, uuid.as_bytes());
    put_bytes(&mut account, 2, FLOW.as_bytes());
    let mut user = Vec::new();
    put_bytes(&mut user, 2, id.as_bytes());
    put_bytes(&mut user, 3, &typed(VLESS_ACCOUNT, &account));
    let mut op = Vec::new();
    put_bytes(&mut op, 1, &user);
    let mut req = Vec::new();
    put_bytes(&mut req, 1, INBOUND_TAG.as_bytes());
    put_bytes(&mut req, 2, &typed(ADD_USER, &op));
    req
}

/// `AlterInboundRequest` removing the user whose email is `id`:
/// `RemoveUserOperation{email = 1}`.
pub fn remove_user_request(id: &str) -> Vec<u8> {
    let mut op = Vec::new();
    put_bytes(&mut op, 1, id.as_bytes());
    let mut req = Vec::new();
    put_bytes(&mut req, 1, INBOUND_TAG.as_bytes());
    put_bytes(&mut req, 2, &typed(REMOVE_USER, &op));
    req
}

/// `QueryStatsRequest{pattern = 1, reset = 2}`.
pub fn query_stats_request(pattern: &str, reset: bool) -> Vec<u8> {
    let mut req = Vec::new();
    put_bytes(&mut req, 1, pattern.as_bytes());
    put_bool(&mut req, 2, reset);
    req
}

fn get_varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*i)?;
        *i += 1;
        v |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// Fields of one message: (field number, wire type, varint value or bytes).
fn fields(b: &[u8]) -> Option<Vec<(u32, u64, &[u8])>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let key = get_varint(b, &mut i)?;
        let (field, wire) = ((key >> 3) as u32, key & 7);
        match wire {
            0 => out.push((field, get_varint(b, &mut i)?, &b[0..0])),
            2 => {
                let len = usize::try_from(get_varint(b, &mut i)?).ok()?;
                let end = i.checked_add(len).filter(|e| *e <= b.len())?;
                out.push((field, 0, &b[i..end]));
                i = end;
            }
            1 => i = i.checked_add(8).filter(|e| *e <= b.len())?,
            5 => i = i.checked_add(4).filter(|e| *e <= b.len())?,
            _ => return None,
        }
    }
    Some(out)
}

/// `QueryStatsResponse{repeated Stat stat = 1}`, `Stat{name = 1, value = 2}`.
pub fn parse_query_stats(b: &[u8]) -> Option<Vec<(String, i64)>> {
    let mut out = Vec::new();
    for (f, _, stat) in fields(b)? {
        if f != 1 {
            continue;
        }
        let mut name = String::new();
        let mut value = 0i64;
        for (sf, v, bytes) in fields(stat)? {
            match sf {
                1 => name = String::from_utf8(bytes.to_vec()).ok()?,
                2 => value = v as i64,
                _ => {}
            }
        }
        out.push((name, value));
    }
    Some(out)
}

/// Per-credential deltas from `user>>>[id]>>>traffic>>>uplink|downlink`.
/// Uplink is the buyer's upload.
pub fn stats_to_deltas(stats: &[(String, i64)]) -> Vec<Delta> {
    let mut by_id: std::collections::BTreeMap<String, Delta> = Default::default();
    for (name, value) in stats {
        let Some(rest) = name.strip_prefix(STATS_PREFIX) else {
            continue;
        };
        let Some((id, dir)) = rest.split_once(">>>traffic>>>") else {
            continue;
        };
        let v = (*value).max(0) as u64;
        let d = by_id.entry(id.to_owned()).or_insert(Delta {
            id: id.to_owned(),
            up: 0,
            down: 0,
        });
        match dir {
            "uplink" => d.up = d.up.saturating_add(v),
            "downlink" => d.down = d.down.saturating_add(v),
            _ => {}
        }
    }
    by_id.into_values().collect()
}

/// Longest path a Unix socket address holds on Linux (`sun_path` is 108
/// bytes with the closing NUL).
const MAX_SOCK_PATH: usize = 107;

/// Checks that Xray can listen on `sock` as given in `api.listen`: an absolute
/// path that fits in a socket address, without the `,` Xray reads as the
/// start of a file mode.
pub fn check_api_sock(sock: &Path) -> Result<(), String> {
    let text = sock
        .to_str()
        .ok_or("the Xray API socket path is not UTF-8")?;
    if !sock.is_absolute() || text.contains(',') {
        return Err(format!("{text} cannot be Xray's API socket"));
    }
    if text.len() > MAX_SOCK_PATH {
        return Err(format!(
            "{text} is longer than {MAX_SOCK_PATH} bytes, too long for a Unix socket"
        ));
    }
    Ok(())
}

/// gRPC status codes (grpc/grpc doc/statuscodes.md).
const GRPC_UNKNOWN: u32 = 2;
const GRPC_NOT_FOUND: u32 = 5;
const GRPC_ALREADY_EXISTS: u32 = 6;

/// End of Xray's text when the user to add exists already.
const USER_EXISTS_TAIL: &str = " already exists.";
/// End of Xray's text when the user to remove is not there.
const USER_NOT_FOUND_TAIL: &str = " not found.";

/// Xray answers a refused `AlterInbound` with a plain Go error, which gRPC
/// sends as status 2 (UNKNOWN) with the error text, e.g.
/// `proxy/vless: User c1 already exists.` (Xray-core v26.11.9
/// proxy/vless/validator.go `MemoryValidator.Add` and `Del`,
/// app/proxyman/command/command.go `AlterInbound`). The text is matched at
/// its end, with the user's email, and only with that status. The proper
/// status code is taken as well, in case a later Xray sends it.
fn user_refusal(e: &GrpcError, code: u32, id: &str, tail: &str) -> bool {
    e.code == code || (e.code == GRPC_UNKNOWN && e.message.ends_with(&format!("User {id}{tail}")))
}

/// Xray refused to add the user `id`: one with that email exists.
fn user_exists(e: &GrpcError, id: &str) -> bool {
    user_refusal(e, GRPC_ALREADY_EXISTS, id, USER_EXISTS_TAIL)
}

/// Xray refused to remove the user `id`: there is none.
fn user_not_found(e: &GrpcError, id: &str) -> bool {
    user_refusal(e, GRPC_NOT_FOUND, id, USER_NOT_FOUND_TAIL)
}

/// Xray's API on the Unix socket `sock`.
#[derive(Debug, Clone)]
pub struct Api {
    pub sock: PathBuf,
}

impl Api {
    /// Adds a user. If Xray already has one with that email, it is replaced.
    pub async fn add_user(&self, id: &str, uuid: &str) -> Result<(), String> {
        match self.alter(&add_user_request(id, uuid)).await? {
            Ok(()) => Ok(()),
            Err(e) if user_exists(&e, id) => {
                self.remove_user(id).await?;
                self.alter(&add_user_request(id, uuid))
                    .await?
                    .map_err(|e| e.to_string())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// Removes a user; one that is not there is not an error.
    pub async fn remove_user(&self, id: &str) -> Result<(), String> {
        match self.alter(&remove_user_request(id)).await? {
            Ok(()) => Ok(()),
            Err(e) if user_not_found(&e, id) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn alter(&self, req: &[u8]) -> Result<Result<(), GrpcError>, String> {
        Ok(http::grpc_call(&self.sock, ALTER_INBOUND, req, API_TIMEOUT)
            .await?
            .map(|_| ()))
    }

    /// Per-user traffic since the last read; the counters are reset.
    pub async fn read_and_reset(&self) -> Result<Vec<Delta>, String> {
        let body = http::grpc_call(
            &self.sock,
            QUERY_STATS,
            &query_stats_request(STATS_PREFIX, true),
            API_TIMEOUT,
        )
        .await?
        .map_err(|e| e.to_string())?;
        let stats = parse_query_stats(&body).ok_or("QueryStats answer is not valid")?;
        Ok(stats_to_deltas(&stats))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::sample;

    fn users() -> Vec<(String, String)> {
        vec![(
            "c1".to_string(),
            "11111111-1111-4111-8111-111111111111".to_string(),
        )]
    }

    const SOCK: &str = "/var/lib/sulam/node/run/xray-api.sock";

    #[test]
    fn api_on_a_unix_socket_and_no_tcp_listener() {
        let key = RealityKey::generate().unwrap();
        let c = config(
            &sample(),
            &key,
            Path::new(SOCK),
            &users(),
            &TestHooks::default(),
        );
        assert_eq!(c["api"]["listen"], format!("{SOCK},0600"));
        // Xray reads a listen value as a Unix socket only when it starts with
        // `/` or `@` (app/commander/commander.go).
        assert!(c["api"]["listen"].as_str().unwrap().starts_with('/'));
        // The only TCP listener is the VLESS inbound: no API inbound, no
        // dokodemo-door, no routing rule sending traffic to the API.
        let inbounds = c["inbounds"].as_array().unwrap();
        assert_eq!(inbounds.len(), 1);
        assert_eq!(inbounds[0]["protocol"], "vless");
        assert_eq!(inbounds[0]["tag"], INBOUND_TAG);
        let rules = c["routing"]["rules"].as_array().unwrap();
        assert!(rules.iter().all(|r| r["outboundTag"] == BLOCK_TAG));
        assert!(!c["routing"].to_string().contains("api"));
        let text = c.to_string();
        assert!(!text.contains("dokodemo"));
        assert!(!text.contains("62789"));
        assert!(!text.contains("127.0.0.1"));
    }

    /// Without a listen address (one IP, the Sepolia default) the config is
    /// written byte for byte as the golden files. They were made by the
    /// code before the node bound its outgoing traffic to `listen`, then
    /// given the routing that refuses traffic to China (the blackhole
    /// outbound and the `routing` block), and nothing else.
    #[test]
    fn unchanged_without_a_listen_address() {
        let key = RealityKey {
            private: "PRIVATE".into(),
            public: "PUBLIC".into(),
        };
        for (s, want) in [
            (sample(), include_str!("testdata/xray-plain.json")),
            (
                crate::settings::tests::site_sample(),
                include_str!("testdata/xray-site.json"),
            ),
        ] {
            assert_eq!(s.listen, None);
            let c = config(&s, &key, Path::new(SOCK), &users(), &TestHooks::default());
            assert_eq!(c.to_string(), want);
        }
    }

    fn outbounds_with_listen(listen: &str) -> Vec<Value> {
        let key = RealityKey::generate().unwrap();
        let s = NodeSettings {
            listen: Some(listen.into()),
            ..sample()
        };
        let c = config(&s, &key, Path::new(SOCK), &users(), &TestHooks::default());
        assert_eq!(c["inbounds"][0]["listen"], listen);
        c["outbounds"].as_array().unwrap().clone()
    }

    #[test]
    fn egress_leaves_from_an_ipv4_listen_address() {
        let out = outbounds_with_listen("198.51.100.7");
        // One outbound that sends, so nothing leaves another way; the
        // other drops.
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["protocol"], "freedom");
        assert_eq!(out[1], json!({"tag": BLOCK_TAG, "protocol": "blackhole"}));
        assert_eq!(out[0]["sendThrough"], "198.51.100.7");
        assert_eq!(
            out[0]["streamSettings"],
            json!({"sockopt": {"domainStrategy": "ForceIPv4"}})
        );
        // The block rules stay.
        assert!(out[0]["settings"]["finalRules"].as_array().unwrap().len() >= 2);
    }

    #[test]
    fn egress_leaves_from_an_ipv6_listen_address() {
        let out = outbounds_with_listen("2001:db8::9");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["sendThrough"], "2001:db8::9");
        assert_eq!(
            out[0]["streamSettings"],
            json!({"sockopt": {"domainStrategy": "ForceIPv6"}})
        );
    }

    #[test]
    fn no_egress_address_with_an_unspecified_listen_address() {
        for listen in ["0.0.0.0", "::"] {
            let out = outbounds_with_listen(listen);
            assert!(out[0].get("sendThrough").is_none(), "{listen}");
            assert!(out[0].get("streamSettings").is_none(), "{listen}");
        }
    }

    #[test]
    fn traffic_to_china_goes_to_the_blackhole() {
        let key = RealityKey::generate().unwrap();
        for s in [
            sample(),
            crate::settings::tests::site_sample(),
            NodeSettings {
                listen: Some("198.51.100.7".into()),
                ..sample()
            },
        ] {
            let c = config(&s, &key, Path::new(SOCK), &users(), &TestHooks::default());
            assert_eq!(
                c["routing"],
                json!({
                    "domainStrategy": "IPIfNonMatch",
                    "rules": [
                        {"domain": ["geosite:cn"], "outboundTag": "block"},
                        {"ip": ["geoip:cn"], "outboundTag": "block"},
                    ],
                })
            );
            let out = c["outbounds"].as_array().unwrap();
            // The default (first) outbound sends; the rules' target drops.
            assert_eq!(out[0]["tag"], "direct");
            assert_eq!(out[1]["tag"], "block");
            assert_eq!(out[1]["protocol"], "blackhole");
            // The block rules of freedom stay.
            let fr = out[0]["settings"]["finalRules"].as_array().unwrap();
            assert!(fr.iter().any(|r| r["port"] == "25"));
        }
    }

    #[test]
    fn xray_user_refusals() {
        // As Xray v26.11.9 sends them: status 2 and the validator's text,
        // after the package it came from.
        let err = |code, message: &str| GrpcError {
            code,
            message: message.to_string(),
        };
        let exists = err(2, "proxy/vless: User c1 already exists.");
        let missing = err(2, "proxy/vless: User c1 not found.");
        assert!(user_exists(&exists, "c1"));
        assert!(user_not_found(&missing, "c1"));
        // Another user, the other refusal, another status, other errors.
        assert!(!user_exists(&exists, "c2"));
        assert!(!user_exists(&missing, "c1"));
        assert!(!user_not_found(&exists, "c1"));
        assert!(!user_not_found(
            &err(14, "proxy/vless: User c1 not found."),
            "c1"
        ));
        assert!(!user_not_found(
            &err(2, "failed to get handler: vless-in > handler not found"),
            "c1"
        ));
        assert!(!user_not_found(
            &err(2, "proxy/vless: Email must not be empty."),
            "c1"
        ));
        // The proper gRPC status codes, whatever the text.
        assert!(user_exists(&err(6, ""), "c1"));
        assert!(user_not_found(&err(5, ""), "c1"));
    }

    #[test]
    fn api_socket_paths() {
        check_api_sock(Path::new(SOCK)).unwrap();
        assert!(check_api_sock(Path::new("run/xray-api.sock")).is_err());
        assert!(check_api_sock(Path::new("/a,b/xray-api.sock")).is_err());
        let long = format!("/{}", "x".repeat(MAX_SOCK_PATH));
        assert!(check_api_sock(Path::new(&long)).is_err());
        check_api_sock(Path::new(&long[..MAX_SOCK_PATH])).unwrap();
    }

    /// release/defaults.toml `[logs] xray_access` is what the config
    /// writes (docs/design/release.md, "Recording a release in Zikaron").
    #[test]
    fn release_defaults() {
        let d: toml::Table =
            toml::from_str(include_str!("../../../release/defaults.toml")).unwrap();
        let key = RealityKey::generate().unwrap();
        let c = config(
            &sample(),
            &key,
            Path::new(SOCK),
            &users(),
            &TestHooks::default(),
        );
        assert_eq!(
            c["log"]["access"].as_str(),
            d["logs"]["xray_access"].as_str()
        );
    }

    #[test]
    fn access_log_off() {
        let key = RealityKey::generate().unwrap();
        let c = config(
            &sample(),
            &key,
            Path::new(SOCK),
            &users(),
            &TestHooks::default(),
        );
        assert_eq!(c["log"]["access"], "none");
        assert_eq!(c["log"]["loglevel"], "error");
        assert_eq!(c["log"]["maskAddress"], "full");
        assert_eq!(c["log"]["dnsLog"], false);
        let level = &c["policy"]["levels"]["0"];
        assert_eq!(level["statsUserUplink"], true);
        assert_eq!(level["statsUserOnline"], false);
        // Only one inbound (no dokodemo-door for the API), on the VLESS port.
        let inbounds = c["inbounds"].as_array().unwrap();
        assert_eq!(inbounds.len(), 1);
        assert_eq!(inbounds[0]["port"], 443);
        assert_eq!(inbounds[0]["protocol"], "vless");
        assert_eq!(inbounds[0]["sniffing"]["enabled"], false);
        let r = &inbounds[0]["streamSettings"]["realitySettings"];
        assert_eq!(r["show"], false);
        assert_eq!(r["privateKey"], key.private.as_str());
        // Users are named by credential id.
        let clients = inbounds[0]["settings"]["clients"].as_array().unwrap();
        assert_eq!(clients[0]["email"], "c1");
        assert_eq!(clients[0]["flow"], FLOW);
        // No loopback hole outside tests; port 25 blocked.
        let rules = c["outbounds"][0]["settings"]["finalRules"]
            .as_array()
            .unwrap();
        assert!(rules.iter().all(|r| r["action"] != "allow"));
        assert!(
            rules
                .iter()
                .any(|r| r["action"] == "block" && r["port"] == "25")
        );
        // Nothing listens on all addresses (`0.0.0.0/8` is only in the block
        // list).
        let text = c.to_string();
        assert!(!text.contains("0.0.0.0:"));
        assert!(!text.contains("\"0.0.0.0\""));
    }

    #[test]
    fn reality_imitates_the_nodes_own_site() {
        let key = RealityKey::generate().unwrap();
        let reality = |s: &NodeSettings| {
            config(s, &key, Path::new(SOCK), &users(), &TestHooks::default())["inbounds"][0]
                ["streamSettings"]["realitySettings"]
                .clone()
        };
        // An older node without a site: the configured target.
        let r = reality(&sample());
        assert_eq!(r["target"], "www.example.com:443");
        assert_eq!(r["serverNames"], json!(["www.example.com"]));
        assert!(r.get("dest").is_none());
        // With its own site: the local site, named by the node's domain.
        let s = crate::settings::tests::site_sample();
        let r = reality(&s);
        assert_eq!(r["target"], "127.0.0.1:62792");
        assert_eq!(r["serverNames"], json!(["n1.example.org"]));
        // With the operator's own web server.
        let mut t = s.clone();
        t.site.as_mut().unwrap().target = Some("127.0.0.1:8444".into());
        assert_eq!(reality(&t)["target"], "127.0.0.1:8444");
    }

    fn blocked_ips(s: &NodeSettings, hooks: &TestHooks) -> (Vec<Value>, Vec<String>) {
        let key = RealityKey::generate().unwrap();
        let c = config(s, &key, Path::new(SOCK), &users(), hooks);
        let rules = c["outbounds"][0]["settings"]["finalRules"]
            .as_array()
            .unwrap()
            .clone();
        let ips = rules
            .iter()
            .filter(|r| r["action"] == "block")
            .filter_map(|r| r["ip"].as_array())
            .flatten()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        (rules, ips)
    }

    #[test]
    fn blocks_private_ranges_nat64_and_the_nodes_own_addresses() {
        let (_, ips) = blocked_ips(&sample(), &TestHooks::default());
        for c in [
            "0.0.0.0/8",
            "10.0.0.0/8",
            "127.0.0.0/8",
            "169.254.0.0/16",
            "172.16.0.0/12",
            "192.168.0.0/16",
            "100.64.0.0/10",
            "::1/128",
            "fc00::/7",
            "fe80::/10",
            "64:ff9b::/96",
            "64:ff9b:1::/48",
        ] {
            assert!(ips.iter().any(|i| i == c), "{c} not blocked");
        }
        assert!(!ips.iter().any(|i| i.contains("::ffff")));

        let mut s = sample();
        s.host = "203.0.113.1".into();
        s.listen = Some("2001:db8::9".into());
        let (_, ips) = blocked_ips(&s, &TestHooks::default());
        assert!(ips.iter().any(|i| i == "203.0.113.1/32"));
        assert!(ips.iter().any(|i| i == "2001:db8::9/128"));

        // The loopback hole for tests comes before the block rule.
        let (rules, _) = blocked_ips(
            &sample(),
            &TestHooks {
                allow_loopback: true,
            },
        );
        assert_eq!(rules[0]["action"], "allow");
    }

    #[test]
    fn encodes_api_requests() {
        // Golden bytes, checked by hand against the .proto field numbers.
        let r = remove_user_request("c1");
        let mut want = vec![0x0a, 8];
        want.extend_from_slice(b"vless-in");
        let op = [0x0a, 2, b'c', b'1'];
        let mut typed_msg = vec![0x0a, REMOVE_USER.len() as u8];
        typed_msg.extend_from_slice(REMOVE_USER.as_bytes());
        typed_msg.extend_from_slice(&[0x12, op.len() as u8]);
        typed_msg.extend_from_slice(&op);
        want.extend_from_slice(&[0x12, typed_msg.len() as u8]);
        want.extend_from_slice(&typed_msg);
        assert_eq!(r, want);
        assert_eq!(
            query_stats_request("user>>>", true),
            [0x0a, 7, b'u', b's', b'e', b'r', b'>', b'>', b'>', 0x10, 1]
        );
        let add = add_user_request("c1", "u");
        let f = fields(&add).unwrap();
        assert_eq!(f[0].2, b"vless-in");
        let op = fields(f[1].2).unwrap();
        assert_eq!(op[0].2, ADD_USER.as_bytes());
    }

    #[test]
    fn parses_stats() {
        let mut stat = Vec::new();
        put_bytes(&mut stat, 1, b"user>>>c1>>>traffic>>>uplink");
        put_varint(&mut stat, 2 << 3);
        put_varint(&mut stat, 300);
        let mut stat2 = Vec::new();
        put_bytes(&mut stat2, 1, b"user>>>c1>>>traffic>>>downlink");
        put_varint(&mut stat2, 2 << 3);
        put_varint(&mut stat2, 70_000);
        let mut resp = Vec::new();
        put_bytes(&mut resp, 1, &stat);
        put_bytes(&mut resp, 1, &stat2);
        let s = parse_query_stats(&resp).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(
            stats_to_deltas(&s),
            [Delta {
                id: "c1".into(),
                up: 300,
                down: 70_000
            }]
        );
        assert_eq!(parse_query_stats(&[]).unwrap(), vec![]);
        assert!(parse_query_stats(&[0x0a, 50]).is_none());
        // A length of u64::MAX is refused, not cut to fit.
        let mut huge = vec![0x0a];
        huge.extend_from_slice(&[0xff; 9]);
        huge.push(0x01);
        assert!(parse_query_stats(&huge).is_none());
    }
}
