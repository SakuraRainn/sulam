//! Subscription configs for proxy apps (docs/design/control.md): a base64
//! list of `vless://` and `hysteria2://` URIs (v2rayN and most apps),
//! sing-box JSON, and Clash (mihomo) YAML. One subscription works on every
//! node: the same `vless_uuid` and `hy2_password` everywhere
//! (docs/design/protocol.md#messages).
//!
//! VLESS runs over TCP with Reality; the flow comes from the node's
//! `endpoints.vless.flow`. Every server name comes from the node:
//! `endpoints.vless.sni` and `endpoints.hy2.sni`. A node with its own site
//! (docs/design/node.md, "Looking like an ordinary website") sends its own
//! domain in both, and an empty `pin_sha256`: its Hysteria certificate is
//! from Let's Encrypt, so every format verifies it as usual, with no pin
//! and no `insecure`. An older node sends the Reality target's name and a
//! pin; both kinds keep working, since nothing in the protocol changed.
//!
//! Without its own site, Hysteria 2 uses the node's self-signed
//! certificate, pinned by `endpoints.hy2.pin_sha256` (SHA-256 of the
//! certificate DER, lowercase hex) in every format:
//!
//! - `hysteria2://` URI: `pinSHA256=<hex>&insecure=1`
//!   (https://v2.hysteria.network/docs/developers/URI-Scheme/). The page
//!   says "SHA-256 fingerprint of the server's certificate" and shows hex
//!   without colons; it does not say DER or public key. Not checked
//!   against Hysteria's source.
//! - sing-box: `tls.certificate_sha256`, base64 of the SHA-256 of the
//!   whole DER certificate, since sing-box 1.15.0
//!   (https://sing-box.sagernet.org/en/docs/configuration/shared/tls/).
//!   `certificate_public_key_sha256` (1.13.0) hashes the public key, not
//!   the certificate, so it cannot use this pin. Older sing-box refuses
//!   the unknown field; a pinned sing-box config needs 1.15.0 or later.
//!   `insecure` is not set, so nothing accepts an unpinned certificate.
//! - Clash (mihomo): `fingerprint` (SHA-256 of the complete certificate,
//!   not of the public key) and `skip-cert-verify: false`
//!   (https://wiki.metacubex.one/en/config/proxies/tls/). The wiki does not
//!   say whether `fingerprint` still holds with `skip-cert-verify: true`,
//!   so it is set false: a wrong reading fails closed. Not checked: the
//!   hex form mihomo accepts (we send lowercase, no colons).
//!
//! Reality in Clash (mihomo): `reality-opts.support-x25519mlkem768: true`.
//! mihomo drops the X25519MLKEM768 key share from its Client Hello unless
//! this is set (mihomo `component/tls/reality.go`, `GetRealityConn`).
//! REALITY as pinned by Xray 26.11.9 (XTLS/REALITY 4bb46b2, `tls.go`,
//! "reject outdated/strange Client Hello that doesn't have X25519MLKEM768")
//! refuses such a hello and forwards it to the target, so mihomo logs
//! "REALITY Authentication: false". Tried on Sepolia test servers on
//! 2026-12-14 with mihomo 1.19.34: refused without the option, 204 with it.
//! xray-core (v2rayN) and sing-box 1.14.8 send the key share themselves.
//!
//! Tried in real clients on 2026-12-14: VLESS in xray-core 26.11.9,
//! mihomo 1.19.34 and sing-box 1.14.8. Hysteria 2 pinning is not yet
//! checked in each client.
//!
//! **Traffic to China** goes direct, not through a node
//! (docs/design/control.md, "Traffic to China"); nodes refuse it anyway.
//! With no node to list, the configs stay as they were: nothing leaves
//! unproxied. The base64 list carries no rules; the app guides say where
//! each app's own setting is (`import.rs`).
//!
//! - Clash (mihomo): `GEOSITE,cn,DIRECT` and `GEOIP,CN,DIRECT,no-resolve`
//!   before `MATCH,Proxy` (https://wiki.metacubex.one/en/config/rules/).
//!   `no-resolve` keeps a name from being resolved just to check it; a
//!   name in China is caught by `GEOSITE`. No geo setting is written:
//!   `GEOSITE` reads `geosite.dat` and `GEOIP` the MMDB by default
//!   (`geodata-mode: false`), which mihomo fetches itself from its
//!   default `geox-url` (https://wiki.metacubex.one/en/config/general/).
//!   The config names no download source.
//! - sing-box: remote rule sets `geosite-cn` and `geoip-cn` (SagerNet's
//!   `sing-geosite` and `sing-geoip`, `rule-set` branch, `format: binary`),
//!   fetched through the proxy (`download_detour: proxy`), and a route
//!   rule sending them to `direct`
//!   (https://sing-box.sagernet.org/configuration/rule-set/). Before it, a
//!   `sniff` rule action (1.11.0): a TUN connection carries only an
//!   address, so without sniffing no domain rule matches
//!   (https://sing-box.sagernet.org/configuration/route/rule_action/).
//!   `download_detour` is deprecated since sing-box 1.14.0 and removed in
//!   1.16.0 (its replacement, `http_client`, is 1.14.0 or later); the
//!   config needs a change before sing-box 1.16 is out.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::store::{CredentialRec, NodeRec};
use crate::util::percent_encode;

/// Used only when a node reports no `flow`: nodes older than the field.
pub const VLESS_FLOW: &str = "xtls-rprx-vision";
pub const FINGERPRINT: &str = "chrome";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    V2rayN,
    SingBox,
    Clash,
}

impl Format {
    /// `?format=` wins; otherwise a guess from the app's User-Agent; the
    /// base64 list by default. The User-Agent is only read, never kept.
    pub fn pick(param: Option<&str>, user_agent: &str) -> Format {
        match param.map(|p| p.to_ascii_lowercase()) {
            Some(p) if p == "sing-box" || p == "singbox" => return Format::SingBox,
            Some(p) if p == "clash" || p == "mihomo" => return Format::Clash,
            Some(p) if p == "v2rayn" || p == "base64" => return Format::V2rayN,
            _ => {}
        }
        let ua = user_agent.to_ascii_lowercase();
        if ua.contains("sing-box") || ua.contains("sfa") || ua.contains("sfi") {
            Format::SingBox
        } else if ua.contains("clash") || ua.contains("mihomo") || ua.contains("stash") {
            Format::Clash
        } else {
            Format::V2rayN
        }
    }
}

/// The node's VLESS flow; [`VLESS_FLOW`] for older nodes that do not
/// report one.
fn flow(n: &NodeRec) -> &str {
    let f = n.endpoints.vless.flow.trim();
    if f.is_empty() { VLESS_FLOW } else { f }
}

/// The Hysteria certificate pin as lowercase hex, when the node gave a
/// well-formed one (64 hex digits, colons allowed). A malformed pin is
/// dropped, and with it `insecure`: the client then verifies as usual.
fn pin_hex(n: &NodeRec) -> Option<String> {
    let p: String = n
        .endpoints
        .hy2
        .pin_sha256
        .chars()
        .filter(|c| *c != ':')
        .collect::<String>()
        .to_ascii_lowercase();
    (p.len() == 64 && p.bytes().all(|c| c.is_ascii_hexdigit())).then_some(p)
}

/// The pin as sing-box wants it: base64 of the 32 bytes.
fn pin_b64(hex: &str) -> String {
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect();
    STANDARD.encode(bytes)
}

/// The host as a URI's authority holds it: an IPv6 address in brackets,
/// anything else percent-encoded. Endpoints are checked when a node joins
/// and reports ([`sulam_core::protocol::Endpoints::check`]), and nodes
/// whose endpoints fail are not listed; this is the second guard, so a
/// host can never add a query, a fragment or a line of its own.
fn host_in_uri(h: &str) -> String {
    match sulam_core::protocol::ip_literal(h) {
        Some(std::net::IpAddr::V6(ip)) => format!("[{ip}]"),
        Some(ip) => ip.to_string(),
        None => percent_encode(h),
    }
}

struct Entry {
    vless_name: String,
    hy2_name: String,
}

/// The name a subscription gives the `i`-th node of its list (from 0):
/// its label, else `node<i+1>`. The order page shows the same names.
pub fn node_label(i: usize, n: &NodeRec) -> String {
    if n.name.is_empty() {
        format!("node{}", i + 1)
    } else {
        n.name.clone()
    }
}

fn names(nodes: &[&NodeRec]) -> Vec<Entry> {
    nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let base = node_label(i, n);
            Entry {
                vless_name: format!("{base} VLESS"),
                hy2_name: format!("{base} Hysteria2"),
            }
        })
        .collect()
}

pub fn vless_uri(c: &CredentialRec, n: &NodeRec, name: &str) -> String {
    let v = &n.endpoints.vless;
    format!(
        "vless://{}@{}:{}?encryption=none&flow={}&security=reality&sni={}&fp={FINGERPRINT}&pbk={}&sid={}&type=tcp#{}",
        c.vless_uuid.expose(),
        host_in_uri(&v.host),
        v.port,
        percent_encode(flow(n)),
        percent_encode(&v.sni),
        percent_encode(&v.reality_public_key),
        percent_encode(&v.short_id),
        percent_encode(name)
    )
}

pub fn hy2_uri(c: &CredentialRec, n: &NodeRec, name: &str) -> String {
    let h = &n.endpoints.hy2;
    let pin = pin_hex(n)
        .map(|p| format!("&pinSHA256={p}&insecure=1"))
        .unwrap_or_default();
    format!(
        "hysteria2://{}@{}:{}/?sni={}{pin}#{}",
        percent_encode(c.hy2_password.expose()),
        host_in_uri(&h.host),
        h.port,
        percent_encode(&h.sni),
        percent_encode(name)
    )
}

/// The base64 list (v2rayN style): one URI a line, then standard base64.
pub fn v2rayn(c: &CredentialRec, nodes: &[&NodeRec]) -> String {
    let mut lines = Vec::new();
    for (n, e) in nodes.iter().zip(names(nodes)) {
        lines.push(vless_uri(c, n, &e.vless_name));
        lines.push(hy2_uri(c, n, &e.hy2_name));
    }
    STANDARD.encode(lines.join("\n"))
}

/// SagerNet's rule set of Chinese domains for sing-box (binary).
pub const SING_GEOSITE_CN: &str =
    "https://raw.githubusercontent.com/SagerNet/sing-geosite/rule-set/geosite-cn.srs";
/// SagerNet's rule set of Chinese addresses for sing-box (binary).
pub const SING_GEOIP_CN: &str =
    "https://raw.githubusercontent.com/SagerNet/sing-geoip/rule-set/geoip-cn.srs";

/// A sing-box client config (1.11 style): a TUN inbound, one outbound per
/// node and protocol, a selector and a URL test. Chinese sites and
/// addresses go direct.
pub fn sing_box(c: &CredentialRec, nodes: &[&NodeRec]) -> Value {
    let mut outs: Vec<Value> = Vec::new();
    let mut tags: Vec<String> = Vec::new();
    for (n, e) in nodes.iter().zip(names(nodes)) {
        let v = &n.endpoints.vless;
        outs.push(json!({
            "type": "vless", "tag": e.vless_name,
            "server": v.host, "server_port": v.port,
            "uuid": c.vless_uuid.expose(), "flow": flow(n),
            "tls": {
                "enabled": true, "server_name": v.sni,
                "utls": {"enabled": true, "fingerprint": FINGERPRINT},
                "reality": {"enabled": true, "public_key": v.reality_public_key, "short_id": v.short_id}
            }
        }));
        let h = &n.endpoints.hy2;
        let mut tls = json!({"enabled": true, "server_name": h.sni});
        if let Some(p) = pin_hex(n) {
            tls["certificate_sha256"] = json!([pin_b64(&p)]);
        }
        outs.push(json!({
            "type": "hysteria2", "tag": e.hy2_name,
            "server": h.host, "server_port": h.port,
            "password": c.hy2_password.expose(),
            "tls": tls
        }));
        tags.push(e.vless_name);
        tags.push(e.hy2_name);
    }
    let inbounds = json!([{"type": "tun", "tag": "tun-in", "address": ["172.19.0.1/30"], "auto_route": true, "strict_route": true}]);
    if tags.is_empty() {
        // No node to list (every trial node down): sing-box refuses a
        // selector or URL test with no outbounds, so the config has none,
        // and a route rule refuses all traffic of the TUN inbound. Nothing
        // leaves unproxied; the next refresh brings the nodes back.
        return json!({
            "log": {"disabled": true},
            "inbounds": inbounds,
            "outbounds": [{"type": "direct", "tag": "direct"}],
            "route": {
                "rules": [{"inbound": ["tun-in"], "action": "reject"}],
                "final": "direct", "auto_detect_interface": true
            }
        });
    }
    let mut select = vec![json!("auto")];
    select.extend(tags.iter().map(|t| json!(t)));
    let mut all = vec![
        json!({"type": "selector", "tag": "proxy", "outbounds": select}),
        json!({"type": "urltest", "tag": "auto", "outbounds": tags}),
    ];
    all.extend(outs);
    all.push(json!({"type": "direct", "tag": "direct"}));
    let rule_set = |tag: &str, url: &str| {
        json!({
            "type": "remote", "tag": tag, "format": "binary", "url": url,
            "download_detour": "proxy"
        })
    };
    json!({
        "log": {"disabled": true},
        "inbounds": inbounds,
        "outbounds": all,
        "route": {
            "rule_set": [
                rule_set("geosite-cn", SING_GEOSITE_CN),
                rule_set("geoip-cn", SING_GEOIP_CN)
            ],
            "rules": [
                {"action": "sniff"},
                {"rule_set": ["geosite-cn", "geoip-cn"], "outbound": "direct"}
            ],
            "final": "proxy", "auto_detect_interface": true
        }
    })
}

fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// A Clash (mihomo) config in YAML; strings are written JSON-quoted, which YAML reads.
pub fn clash(c: &CredentialRec, nodes: &[&NodeRec]) -> String {
    let mut y = String::from("mixed-port: 7890\nmode: rule\nlog-level: silent\nproxies:\n");
    let mut tags = Vec::new();
    for (n, e) in nodes.iter().zip(names(nodes)) {
        let v = &n.endpoints.vless;
        y.push_str(&format!(
            "  - {{name: {}, type: vless, server: {}, port: {}, uuid: {}, network: tcp, udp: true, tls: true, flow: {}, servername: {}, client-fingerprint: {FINGERPRINT}, reality-opts: {{support-x25519mlkem768: true, public-key: {}, short-id: {}}}}}\n",
            q(&e.vless_name), q(&v.host), v.port, q(c.vless_uuid.expose()), q(flow(n)), q(&v.sni), q(&v.reality_public_key), q(&v.short_id)
        ));
        let h = &n.endpoints.hy2;
        let pin = pin_hex(n)
            .map(|p| format!(", fingerprint: {}, skip-cert-verify: false", q(&p)))
            .unwrap_or_default();
        y.push_str(&format!(
            "  - {{name: {}, type: hysteria2, server: {}, port: {}, password: {}, sni: {}{pin}}}\n",
            q(&e.hy2_name),
            q(&h.host),
            h.port,
            q(c.hy2_password.expose()),
            q(&h.sni)
        ));
        tags.push(q(&e.vless_name));
        tags.push(q(&e.hy2_name));
    }
    if tags.is_empty() {
        // No node to list (every trial node down): mihomo refuses a group
        // with no proxies, so the one group holds REJECT. Nothing leaves
        // unproxied; the next refresh brings the nodes back.
        y.truncate(y.len() - "proxies:\n".len());
        y.push_str("proxies: []\nproxy-groups:\n");
        y.push_str("  - {name: Proxy, type: select, proxies: [REJECT]}\n");
        y.push_str("rules:\n  - MATCH,Proxy\n");
        return y;
    }
    let list = tags.join(", ");
    y.push_str("proxy-groups:\n");
    y.push_str(&format!(
        "  - {{name: Proxy, type: select, proxies: [auto, {list}]}}\n"
    ));
    y.push_str(&format!(
        "  - {{name: auto, type: url-test, proxies: [{list}], url: \"https://www.gstatic.com/generate_204\", interval: 300}}\n"
    ));
    y.push_str("rules:\n  - GEOSITE,cn,DIRECT\n  - GEOIP,CN,DIRECT,no-resolve\n  - MATCH,Proxy\n");
    y
}

/// `subscription-userinfo` header: use so far, cap, expiry (read by most apps).
pub fn userinfo(c: &CredentialRec) -> String {
    format!(
        "upload={}; download={}; total={}; expire={}",
        c.up, c.down, c.cap_bytes, c.expires_at
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Data;

    fn node(name: &str, host: &str) -> NodeRec {
        NodeRec {
            node_id: "n".into(),
            name: name.into(),
            cert_fingerprint: String::new(),
            cert_expires_at: 0,
            joined_at: 0,
            removed: false,
            version: String::new(),
            endpoints: sulam_core::protocol::Endpoints {
                vless: sulam_core::protocol::VlessEndpoint {
                    host: host.into(),
                    port: 443,
                    sni: "www.example.com".into(),
                    reality_public_key: "PUBKEY".into(),
                    short_id: "0a1b".into(),
                    flow: String::new(),
                },
                hy2: sulam_core::protocol::Hy2Endpoint {
                    host: host.into(),
                    port: 443,
                    sni: "n.example".into(),
                    pin_sha256: String::new(),
                },
            },
            health: None,
            last_report_at: None,
            cursor_epoch: None,
            cursor_seq: 0,
            applied_rev: 0,
            refused_totals: 0,
            trial: false,
            region: None,
            accounted_at: None,
            over_rate_reports: 0,
            refused_host: None,
            shares_shop_address: false,
        }
    }

    #[test]
    fn formats() {
        let mut d = Data::default();
        let id = d.create_credential(1000, 99);
        let c = d.credentials[&id].clone();
        let a = node("Tokyo", "203.0.113.5");
        let b = node("", "2001:db8::5");
        let nodes = vec![&a, &b];

        let list = String::from_utf8(STANDARD.decode(v2rayn(&c, &nodes)).unwrap()).unwrap();
        let lines: Vec<&str> = list.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with(&format!(
            "vless://{}@203.0.113.5:443?",
            c.vless_uuid.expose()
        )));
        assert!(
            lines[0].contains("security=reality")
                && lines[0].contains("pbk=PUBKEY")
                && lines[0].contains("sid=0a1b")
        );
        assert!(lines[0].ends_with("#Tokyo%20VLESS"));
        assert!(lines[1].starts_with("hysteria2://"));
        assert!(lines[1].contains("@203.0.113.5:443/?sni=n.example#Tokyo%20Hysteria2"));
        assert!(lines[2].contains("@[2001:db8::5]:443?"));
        assert!(lines[3].ends_with("#node2%20Hysteria2"));

        let sb = sing_box(&c, &nodes);
        let outs = sb["outbounds"].as_array().unwrap();
        assert_eq!(outs.len(), 2 + 4 + 1);
        assert_eq!(outs[2]["type"], "vless");
        assert_eq!(outs[2]["uuid"], c.vless_uuid.expose());
        assert_eq!(outs[3]["password"], c.hy2_password.expose());
        assert_eq!(sb["route"]["final"], "proxy");

        let y = clash(&c, &nodes);
        assert!(y.contains("type: vless") && y.contains("type: hysteria2"));
        assert!(y.contains(&format!("password: \"{}\"", c.hy2_password.expose())));
        assert!(y.ends_with(
            "rules:\n  - GEOSITE,cn,DIRECT\n  - GEOIP,CN,DIRECT,no-resolve\n  - MATCH,Proxy\n"
        ));
        assert_eq!(
            userinfo(&c),
            format!("upload=0; download=0; total=100; expire=99")
        );
    }

    #[test]
    fn a_host_cannot_add_a_query_a_fragment_or_a_line() {
        let mut d = Data::default();
        let id = d.create_credential(1000, 99);
        let c = d.credentials[&id].clone();
        // Such a node is refused at join and on report, and left out of
        // subscriptions; were one stored anyway, its links stay one each.
        let evil = "evil.example:443?security=none&x=#n\nvless://x@evil.example:1#node1";
        let n = node("A", evil);
        for uri in [vless_uri(&c, &n, "A VLESS"), hy2_uri(&c, &n, "A Hysteria2")] {
            assert!(!uri.contains('\n'), "{uri}");
            assert_eq!(uri.matches('#').count(), 1, "{uri}");
            assert_eq!(uri.matches('?').count(), 1, "{uri}");
            assert_eq!(uri.matches("://").count(), 1, "{uri}");
            assert!(
                uri.contains("@evil.example%3A443%3Fsecurity%3Dnone"),
                "{uri}"
            );
        }
        let list = String::from_utf8(STANDARD.decode(v2rayn(&c, &[&n])).unwrap()).unwrap();
        assert_eq!(list.lines().count(), 2);
        // IPv6 keeps its brackets, given with or without them.
        for h in ["2001:db8::5", "[2001:db8::5]"] {
            assert!(vless_uri(&c, &node("B", h), "b").contains("@[2001:db8::5]:443?"));
        }
        assert!(hy2_uri(&c, &node("C", "n.example"), "c").contains("@n.example:443/?"));
    }

    const PIN: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    fn pinned(flow: &str, pin: &str) -> NodeRec {
        let mut n = node("Pinned", "198.51.100.7");
        n.endpoints.vless.flow = flow.into();
        n.endpoints.hy2.pin_sha256 = pin.into();
        n
    }

    #[test]
    fn flow_from_node_and_fallback_for_older_nodes() {
        let mut d = Data::default();
        let id = d.create_credential(1000, 99);
        let c = d.credentials[&id].clone();
        let old = node("Old", "203.0.113.5");
        let new = pinned("xtls-rprx-custom", "");
        assert!(vless_uri(&c, &old, "a").contains("&flow=xtls-rprx-vision&"));
        assert!(vless_uri(&c, &new, "a").contains("&flow=xtls-rprx-custom&"));
        let sb = sing_box(&c, &[&old, &new]);
        assert_eq!(sb["outbounds"][2]["flow"], "xtls-rprx-vision");
        assert_eq!(sb["outbounds"][4]["flow"], "xtls-rprx-custom");
        let y = clash(&c, &[&old, &new]);
        assert!(y.contains("flow: \"xtls-rprx-vision\""));
        assert!(y.contains("flow: \"xtls-rprx-custom\""));
    }

    #[test]
    fn hy2_pin_in_every_format() {
        let mut d = Data::default();
        let id = d.create_credential(1000, 99);
        let c = d.credentials[&id].clone();
        let n = pinned("", PIN);

        let u = hy2_uri(&c, &n, "p");
        assert!(
            u.contains(&format!("/?sni=n.example&pinSHA256={PIN}&insecure=1#p")),
            "{u}"
        );

        let sb = sing_box(&c, &[&n]);
        let tls = &sb["outbounds"][3]["tls"];
        // base64 of the 32 bytes 00 11 22 .. ff, twice.
        assert_eq!(
            tls["certificate_sha256"],
            json!(["ABEiM0RVZneImaq7zN3u/wARIjNEVWZ3iJmqu8zd7v8="])
        );
        assert!(tls.get("insecure").is_none());
        assert!(tls.get("certificate_public_key_sha256").is_none());

        let y = clash(&c, &[&n]);
        let line = y.lines().find(|l| l.contains("type: hysteria2")).unwrap();
        assert!(
            line.contains(&format!("fingerprint: \"{PIN}\", skip-cert-verify: false")),
            "{line}"
        );

        // Upper case and colons are read as the same pin.
        let colons: Vec<String> = PIN
            .to_ascii_uppercase()
            .as_bytes()
            .chunks(2)
            .map(|b| String::from_utf8(b.to_vec()).unwrap())
            .collect();
        let n2 = pinned("", &colons.join(":"));
        assert!(hy2_uri(&c, &n2, "p").contains(&format!("pinSHA256={PIN}&")));
    }

    #[test]
    fn hy2_without_pin_or_with_a_bad_one_pins_nothing() {
        let mut d = Data::default();
        let id = d.create_credential(1000, 99);
        let c = d.credentials[&id].clone();
        for pin in ["", "abcd", &"zz".repeat(32)] {
            let n = pinned("", pin);
            let u = hy2_uri(&c, &n, "p");
            assert!(!u.contains("pinSHA256") && !u.contains("insecure"), "{u}");
            let sb = sing_box(&c, &[&n]);
            let tls = &sb["outbounds"][3]["tls"];
            assert!(tls.get("certificate_sha256").is_none());
            assert!(tls.get("insecure").is_none());
            let y = clash(&c, &[&n]);
            let line = y.lines().find(|l| l.contains("type: hysteria2")).unwrap();
            assert!(
                !line.contains("fingerprint:") && !line.contains("skip-cert-verify"),
                "{line}"
            );
        }
    }

    /// A node with its own site: its domain is the server name of both
    /// protocols, and Hysteria's Let's Encrypt certificate is verified as
    /// usual in all three formats (no pin, nothing insecure).
    #[test]
    fn a_node_with_its_own_site_is_verified_by_its_domain() {
        let mut d = Data::default();
        let id = d.create_credential(1000, 99);
        let c = d.credentials[&id].clone();
        let mut n = pinned("", "");
        n.endpoints.vless.sni = "notes.example.net".into();
        n.endpoints.hy2.sni = "notes.example.net".into();

        let v = vless_uri(&c, &n, "p");
        assert!(
            v.contains("&security=reality&sni=notes.example.net&"),
            "{v}"
        );
        let h = hy2_uri(&c, &n, "p");
        assert!(h.contains("/?sni=notes.example.net#p"), "{h}");
        assert!(!h.contains("pinSHA256") && !h.contains("insecure"), "{h}");

        let sb = sing_box(&c, &[&n]);
        assert_eq!(
            sb["outbounds"][2]["tls"]["server_name"],
            "notes.example.net"
        );
        let tls = &sb["outbounds"][3]["tls"];
        assert_eq!(tls["server_name"], "notes.example.net");
        assert_eq!(tls["enabled"], true);
        assert!(tls.get("certificate_sha256").is_none());
        assert!(tls.get("insecure").is_none());

        let y = clash(&c, &[&n]);
        let vl = y.lines().find(|l| l.contains("type: vless")).unwrap();
        assert!(vl.contains("servername: \"notes.example.net\""), "{vl}");
        let hl = y.lines().find(|l| l.contains("type: hysteria2")).unwrap();
        assert!(hl.contains("sni: \"notes.example.net\""), "{hl}");
        assert!(
            !hl.contains("fingerprint:") && !hl.contains("skip-cert-verify"),
            "{hl}"
        );
    }

    #[test]
    fn clash_reality_sends_the_mlkem_key_share() {
        let mut d = Data::default();
        let id = d.create_credential(1000, 99);
        let c = d.credentials[&id].clone();
        let n = node("Tokyo", "203.0.113.5");
        let y = clash(&c, &[&n]);
        let line = y.lines().find(|l| l.contains("type: vless")).unwrap();
        assert!(
            line.contains(
                "reality-opts: {support-x25519mlkem768: true, public-key: \"PUBKEY\", short-id: \"0a1b\"}"
            ),
            "{line}"
        );
    }

    /// Chinese sites and addresses go direct in Clash and sing-box; the
    /// base64 list carries no rules.
    #[test]
    fn china_goes_direct() {
        let mut d = Data::default();
        let id = d.create_credential(1000, 99);
        let c = d.credentials[&id].clone();
        let n = node("Tokyo", "203.0.113.5");

        let y = clash(&c, &[&n]);
        let rules: Vec<&str> = y
            .split("rules:\n")
            .nth(1)
            .unwrap()
            .lines()
            .map(|l| l.trim_start_matches("  - "))
            .collect();
        assert_eq!(
            rules,
            [
                "GEOSITE,cn,DIRECT",
                "GEOIP,CN,DIRECT,no-resolve",
                "MATCH,Proxy"
            ]
        );
        // No download source of our own.
        assert!(!y.contains("geox-url") && !y.contains("geodata"));

        let sb = sing_box(&c, &[&n]);
        let route = &sb["route"];
        assert_eq!(
            route["rule_set"],
            json!([
                {
                    "type": "remote", "tag": "geosite-cn", "format": "binary",
                    "url": "https://raw.githubusercontent.com/SagerNet/sing-geosite/rule-set/geosite-cn.srs",
                    "download_detour": "proxy"
                },
                {
                    "type": "remote", "tag": "geoip-cn", "format": "binary",
                    "url": "https://raw.githubusercontent.com/SagerNet/sing-geoip/rule-set/geoip-cn.srs",
                    "download_detour": "proxy"
                }
            ])
        );
        assert_eq!(
            route["rules"],
            json!([
                {"action": "sniff"},
                {"rule_set": ["geosite-cn", "geoip-cn"], "outbound": "direct"}
            ])
        );
        assert_eq!(route["final"], "proxy");
        // Both outbounds the rules name exist.
        let tags: Vec<&str> = sb["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["tag"].as_str().unwrap())
            .collect();
        assert!(tags.contains(&"proxy") && tags.contains(&"direct"));

        let list = String::from_utf8(STANDARD.decode(v2rayn(&c, &[&n])).unwrap()).unwrap();
        assert_eq!(
            list,
            format!(
                "{}\n{}",
                vless_uri(&c, &n, "Tokyo VLESS"),
                hy2_uri(&c, &n, "Tokyo Hysteria2")
            )
        );
    }

    #[test]
    fn pick_format() {
        assert_eq!(Format::pick(Some("sing-box"), ""), Format::SingBox);
        assert_eq!(
            Format::pick(None, "ClashMetaForAndroid/2.10"),
            Format::Clash
        );
        assert_eq!(Format::pick(None, "SFA/1.11"), Format::SingBox);
        assert_eq!(Format::pick(None, "v2rayNG/1.9"), Format::V2rayN);
        assert_eq!(Format::pick(Some("clash"), "sing-box"), Format::Clash);
    }

    /// No node to list (every trial node down): each format stays whole and
    /// sends nothing unproxied.
    #[test]
    fn an_empty_list_is_still_a_whole_config() {
        let mut d = Data::default();
        let id = d.create_credential(1000, 99);
        let c = d.credentials[&id].clone();
        assert_eq!(v2rayn(&c, &[]), "");
        let sb = sing_box(&c, &[]);
        assert_eq!(
            sb["outbounds"],
            json!([{"type": "direct", "tag": "direct"}])
        );
        assert_eq!(
            sb["route"]["rules"],
            json!([{"inbound": ["tun-in"], "action": "reject"}])
        );
        assert_eq!(sb["inbounds"][0]["tag"], "tun-in");
        // Unchanged: no China rule lets anything out unproxied.
        assert_eq!(
            sb["route"],
            json!({
                "rules": [{"inbound": ["tun-in"], "action": "reject"}],
                "final": "direct", "auto_detect_interface": true
            })
        );
        assert_eq!(
            clash(&c, &[]),
            "mixed-port: 7890\nmode: rule\nlog-level: silent\nproxies: []\nproxy-groups:\n  - {name: Proxy, type: select, proxies: [REJECT]}\nrules:\n  - MATCH,Proxy\n"
        );
    }
}
