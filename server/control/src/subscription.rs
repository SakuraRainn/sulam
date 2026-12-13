//! Subscription configs for proxy apps (docs/design/control.md): a base64
//! list of `vless://` and `hysteria2://` URIs (v2rayN and most apps),
//! sing-box JSON, and Clash (mihomo) YAML. One subscription works on every
//! node: the same `vless_uuid` and `hy2_password` everywhere
//! (docs/design/protocol.md#messages).
//!
//! The VLESS URI assumes sulam-node runs VLESS over TCP with Reality and
//! the `xtls-rprx-vision` flow; `Endpoints` does not carry the flow yet
//! (see the report). None of these formats was tried in a real client yet.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::store::{CredentialRec, NodeRec};
use crate::util::percent_encode;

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

fn host_in_uri(h: &str) -> String {
    if h.contains(':') && !h.starts_with('[') {
        format!("[{h}]")
    } else {
        h.to_string()
    }
}

struct Entry {
    vless_name: String,
    hy2_name: String,
}

fn names(nodes: &[&NodeRec]) -> Vec<Entry> {
    nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let base = if n.name.is_empty() {
                format!("node{}", i + 1)
            } else {
                n.name.clone()
            };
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
        "vless://{}@{}:{}?encryption=none&flow={VLESS_FLOW}&security=reality&sni={}&fp={FINGERPRINT}&pbk={}&sid={}&type=tcp#{}",
        c.vless_uuid.expose(),
        host_in_uri(&v.host),
        v.port,
        percent_encode(&v.sni),
        percent_encode(&v.reality_public_key),
        percent_encode(&v.short_id),
        percent_encode(name)
    )
}

pub fn hy2_uri(c: &CredentialRec, n: &NodeRec, name: &str) -> String {
    let h = &n.endpoints.hy2;
    format!(
        "hysteria2://{}@{}:{}/?sni={}#{}",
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

/// A sing-box client config (1.11 style): a TUN inbound, one outbound per
/// node and protocol, a selector and a URL test.
pub fn sing_box(c: &CredentialRec, nodes: &[&NodeRec]) -> Value {
    let mut outs: Vec<Value> = Vec::new();
    let mut tags: Vec<String> = Vec::new();
    for (n, e) in nodes.iter().zip(names(nodes)) {
        let v = &n.endpoints.vless;
        outs.push(json!({
            "type": "vless", "tag": e.vless_name,
            "server": v.host, "server_port": v.port,
            "uuid": c.vless_uuid.expose(), "flow": VLESS_FLOW,
            "tls": {
                "enabled": true, "server_name": v.sni,
                "utls": {"enabled": true, "fingerprint": FINGERPRINT},
                "reality": {"enabled": true, "public_key": v.reality_public_key, "short_id": v.short_id}
            }
        }));
        let h = &n.endpoints.hy2;
        outs.push(json!({
            "type": "hysteria2", "tag": e.hy2_name,
            "server": h.host, "server_port": h.port,
            "password": c.hy2_password.expose(),
            "tls": {"enabled": true, "server_name": h.sni}
        }));
        tags.push(e.vless_name);
        tags.push(e.hy2_name);
    }
    let mut select = vec![json!("auto")];
    select.extend(tags.iter().map(|t| json!(t)));
    let mut all = vec![
        json!({"type": "selector", "tag": "proxy", "outbounds": select}),
        json!({"type": "urltest", "tag": "auto", "outbounds": tags}),
    ];
    all.extend(outs);
    all.push(json!({"type": "direct", "tag": "direct"}));
    json!({
        "log": {"disabled": true},
        "inbounds": [{"type": "tun", "tag": "tun-in", "address": ["172.19.0.1/30"], "auto_route": true, "strict_route": true}],
        "outbounds": all,
        "route": {"final": "proxy", "auto_detect_interface": true}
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
            "  - {{name: {}, type: vless, server: {}, port: {}, uuid: {}, network: tcp, udp: true, tls: true, flow: {VLESS_FLOW}, servername: {}, client-fingerprint: {FINGERPRINT}, reality-opts: {{public-key: {}, short-id: {}}}}}\n",
            q(&e.vless_name), q(&v.host), v.port, q(c.vless_uuid.expose()), q(&v.sni), q(&v.reality_public_key), q(&v.short_id)
        ));
        let h = &n.endpoints.hy2;
        y.push_str(&format!(
            "  - {{name: {}, type: hysteria2, server: {}, port: {}, password: {}, sni: {}}}\n",
            q(&e.hy2_name),
            q(&h.host),
            h.port,
            q(c.hy2_password.expose()),
            q(&h.sni)
        ));
        tags.push(q(&e.vless_name));
        tags.push(q(&e.hy2_name));
    }
    let list = tags.join(", ");
    y.push_str("proxy-groups:\n");
    y.push_str(&format!(
        "  - {{name: Proxy, type: select, proxies: [auto, {list}]}}\n"
    ));
    y.push_str(&format!(
        "  - {{name: auto, type: url-test, proxies: [{list}], url: \"https://www.gstatic.com/generate_204\", interval: 300}}\n"
    ));
    y.push_str("rules:\n  - MATCH,Proxy\n");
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
                },
                hy2: sulam_core::protocol::Hy2Endpoint {
                    host: host.into(),
                    port: 443,
                    sni: "n.example".into(),
                },
            },
            health: None,
            last_report_at: None,
            cursor_epoch: None,
            cursor_seq: 0,
            applied_rev: 0,
            refused_totals: 0,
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
        assert!(y.contains("rules:\n  - MATCH,Proxy\n"));
        assert_eq!(
            userinfo(&c),
            format!("upload=0; download=0; total=100; expire=99")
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
}
