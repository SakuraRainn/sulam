//! Hysteria 2 on 443/udp: its config, its traffic stats API on `127.0.0.1`,
//! and the HTTP auth endpoint sulam-node serves for it on `127.0.0.1`.
//!
//! Checked against Hysteria app/v2.14.0 (the proposed pin):
//! - HTTP auth posts `{addr, auth, tx}` and expects `{ok, id}` with status
//!   200 (extras/auth/http.go). [`AuthRequest`] has no `addr` field, so the
//!   client's address is dropped while parsing.
//! - `GET /traffic?clear=1` returns `{id: {tx, rx}}` and clears it;
//!   `POST /kick` takes a JSON array of IDs; both need the `Authorization`
//!   header to equal the secret (extras/trafficlogger/http.go). `tx` is what
//!   the server sent to the destination (the buyer's upload), `rx` what it got
//!   back (the download) (core/server/config.go, `TrafficLogger`).
//! - A kick closes the user's next connection that moves bytes, one per kick
//!   (extras/trafficlogger/http.go `LogTraffic`, core/server/server.go).
//! - Hysteria has no access log, but at `info` it logs every client connect
//!   and disconnect with the client's address, and at `warn` every failed
//!   TCP request with the address and destination (app/cmd/server.go,
//!   `serverLogger`). So it runs at `error` (`--log-level error`).
//! - It checks for updates on start unless `--disable-update-check` is given
//!   (app/cmd/root.go, server.go): sulam-node passes it (no phoning home).
//! - Traffic to China is refused (docs/design/node.md, "Traffic to
//!   China"): ACL rules `reject(geosite:cn)` and `reject(geoip:cn)`, with
//!   `acl.geoip` and `acl.geosite` set to the files the installer took
//!   from the pinned Xray zip ([`GeoFiles`]). With a file name given,
//!   Hysteria only loads that file and never downloads one; only an empty
//!   name means "download from the built-in URL"
//!   (app/internal/utils/geoloader.go `LoadGeoIP`, `LoadGeoSite`;
//!   app/cmd/server.go `geoLoader`). So the names are always written, and
//!   sulam-node does not start Hysteria while a file is missing
//!   ([`crate::run`]). The files are read with `v2geo.LoadGeoIP` /
//!   `LoadGeoSite`, which parse the v2ray `GeoIPList` / `GeoSiteList`
//!   format Xray's files are in and lower-case the codes
//!   (extras/outbounds/acl/v2geo/load.go). The ACL is compiled at start,
//!   loading the files then (extras/outbounds/acl/compile.go
//!   `compileGeoIPMatcher`, `compileGeoSiteMatcher`): a missing file or
//!   code stops Hysteria at start. Hysteria resolves names before the ACL
//!   (`wrapResolver`), so `geoip:cn` also catches a name that points into
//!   China.
//! - With a node address of its own (`listen`), buyers' traffic leaves from
//!   it: one outbound `{name: direct, type: direct, direct: {mode: "4",
//!   bindIPv4}}` (`"6"` and `bindIPv6` for an IPv6 address)
//!   (app/cmd/server.go `serverConfigOutboundDirect`,
//!   `serverConfigOutboundDirectToOutbound`). A user-defined outbound named
//!   `direct` replaces the built-in one the ACL's `direct(...)` rules name,
//!   and the first outbound is also the default (extras/outbounds/acl.go
//!   `outboundsToMap`). The bind address is the TCP dialer's `LocalAddr`
//!   and the UDP socket's address (extras/outbounds/ob_direct.go
//!   `NewDirectOutboundWithOptions`, `UDP`). Mode `4` uses only IPv4
//!   destinations and fails otherwise, for TCP and UDP (ob_direct.go `TCP`,
//!   `UDP`, `selectIP`); in `auto` mode an IPv6 destination would leave
//!   unbound, from the kernel's default source. Without `listen` no
//!   `outbounds` key is written and the config is unchanged.
//!
//! **TLS.** Hysteria uses a self-signed certificate made at join
//! ([`crate::keys::hy2_cert`]) and clients pin its SHA-256 (`pinSHA256`,
//! with `insecure=1`: app/cmd/client.go checks the pin in
//! `VerifyPeerCertificate`). Not the Let's Encrypt certificate of installer
//! step 3, because a `--role node` server runs only steps 0–2 and may have no
//! domain; the node then needs no port 80, no renewal and no access to the
//! dashboard's key in `/etc/sulam/tls`; and no Certificate Transparency log
//! lists the node's name. This needs a `pin_sha256` field in the `hy2`
//! endpoint (packages/core; not changed here).
//!
//! **A node with its own site** (docs/design/node.md, "Looking like an
//! ordinary website") uses the Let's Encrypt certificate of its domain
//! instead ([`crate::acme`]), sends no pin, and passes HTTP/3 requests that
//! are not valid clients to its site:
//! - `masquerade.type: proxy` with `proxy.url`, `rewriteHost`,
//!   `xForwarded` and `insecure` (app/cmd/server.go:287-296, 1523-1580).
//!   `insecure` skips the check of the upstream's certificate: the upstream
//!   is on loopback and its certificate names the domain, not `127.0.0.1`.
//!   Non-client requests reach the masquerade at core/server/server.go:236-244.
//!   Its error handler logs at `error` without the request (server.go:1545-1548);
//!   its per-request line is at `debug` (server.go:1858-1865), below the level
//!   Hysteria runs at.
//! - `tls.sniGuard: disable` (server.go:124-129, 962-973): the default
//!   refuses a handshake for a name the certificate does not hold, which an
//!   ordinary server does not.
//! - Hysteria reloads the certificate files by itself: it serves through
//!   `GetCertificate` (server.go:998-1000), which loads them again when
//!   either file's modification time changes, and keeps the old pair while
//!   the new one does not load (app/internal/utils/certloader.go:50-151).
//!   So a renewal needs no restart.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::HeaderValue;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sulam_core::protocol::Secret;
use tokio::net::TcpListener;

use crate::blocklist;
use crate::core::Delta;
use crate::http;
use crate::settings::NodeSettings;

/// Arguments for `hysteria`: server mode, log level `error`, no update check.
pub fn args(config_path: &str) -> Vec<String> {
    [
        "server",
        "--config",
        config_path,
        "--log-level",
        "error",
        "--disable-update-check",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Environment for `hysteria`; the same choices again, in case a flag is
/// ever ignored (app/cmd/root.go reads both).
pub fn env() -> Vec<(String, String)> {
    vec![
        ("HYSTERIA_LOG_LEVEL".into(), "error".into()),
        ("HYSTERIA_DISABLE_UPDATE_CHECK".into(), "1".into()),
    ]
}

/// Extra settings only tests use.
#[derive(Debug, Clone, Default)]
pub struct TestHooks {
    /// Allow 127.0.0.1 as a destination. Never set outside tests.
    pub allow_loopback: bool,
}

/// The geo data files (v2ray format, from the pinned Xray release) the
/// ACL reads. Both are always given: an empty name would make Hysteria
/// download a file of its own.
#[derive(Debug, Clone, Copy)]
pub struct GeoFiles<'a> {
    pub geoip: &'a str,
    pub geosite: &'a str,
}

pub fn config(
    s: &NodeSettings,
    cert_path: &str,
    key_path: &str,
    stats_secret: &str,
    geo: GeoFiles,
    hooks: &TestHooks,
) -> Value {
    let mut acl: Vec<String> = Vec::new();
    if hooks.allow_loopback {
        acl.push("direct(127.0.0.1)".into());
    }
    acl.push("reject(all, tcp/25)".into());
    // Hysteria resolves names before the ACL (app/cmd/server.go
    // `wrapResolver`), so a name pointing at a blocked address is refused too.
    for c in blocklist::blocked_cidrs(s) {
        acl.push(format!("reject({c})"));
    }
    // China: by the domain asked for, then by address.
    acl.push("reject(geosite:cn)".into());
    acl.push("reject(geoip:cn)".into());
    acl.push("direct(all)".into());
    let listen = match &s.listen {
        Some(l) if l.contains(':') => format!("[{l}]:{}", s.hy2_port),
        Some(l) => format!("{l}:{}", s.hy2_port),
        None => format!(":{}", s.hy2_port),
    };
    let mut tls = json!({"cert": cert_path, "key": key_path});
    let mut cfg_masquerade = Value::Null;
    if let Some(site) = &s.site {
        // An ordinary server answers whatever name a probe asks for.
        tls["sniGuard"] = json!("disable");
        // HTTP/3 requests that are not valid clients go to the same site
        // Reality passes probes to. Loopback, so the certificate (for the
        // domain, not for 127.0.0.1) is not checked; the Host header stays
        // the client's.
        cfg_masquerade = json!({
            "type": "proxy",
            "proxy": {
                "url": format!("https://{}/", site.upstream()),
                "rewriteHost": false,
                "xForwarded": false,
                "insecure": true,
            },
        });
    }
    let mut cfg = json!({
        "listen": listen,
        "tls": tls,
        "auth": {
            "type": "http",
            "http": {"url": format!("http://127.0.0.1:{}/auth", s.auth_port)},
        },
        "trafficStats": {
            "listen": format!("127.0.0.1:{}", s.hysteria_stats_port),
            "secret": stats_secret,
        },
        "acl": {"inline": acl, "geoip": geo.geoip, "geosite": geo.geosite},
        "speedTest": false,
    });
    if !cfg_masquerade.is_null() {
        cfg["masquerade"] = cfg_masquerade;
    }
    if let Some(ip) = s.egress_address() {
        cfg["outbounds"] = json!([direct_outbound(ip)]);
    }
    cfg
}

/// The outbound named `direct`, which the ACL's `direct(...)` rules then use
/// instead of the built-in one: sends from the node's own address `ip`, and
/// only to destinations of the same family.
fn direct_outbound(ip: std::net::IpAddr) -> Value {
    let direct = match ip {
        std::net::IpAddr::V4(v4) => json!({"mode": "4", "bindIPv4": v4.to_string()}),
        std::net::IpAddr::V6(v6) => json!({"mode": "6", "bindIPv6": v6.to_string()}),
    };
    json!({"name": "direct", "type": "direct", "direct": direct})
}

#[derive(Deserialize)]
struct Traffic {
    #[serde(default)]
    tx: u64,
    #[serde(default)]
    rx: u64,
}

/// Parses `GET /traffic` into deltas: `tx` is upload, `rx` download.
pub fn parse_traffic(body: &[u8]) -> Result<Vec<Delta>, String> {
    let m: HashMap<String, Traffic> =
        serde_json::from_slice(body).map_err(|e| format!("traffic answer: {e}"))?;
    let mut v: Vec<Delta> = m
        .into_iter()
        .map(|(id, t)| Delta {
            id,
            up: t.tx,
            down: t.rx,
        })
        .collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(v)
}

/// Hysteria's traffic stats API on `127.0.0.1:<port>`. sulam-node never calls
/// `/online` or `/dump/streams` (the second lists destinations).
#[derive(Clone, Debug)]
pub struct StatsApi {
    pub port: u16,
    pub secret: Secret,
}

const STATS_TIMEOUT: Duration = Duration::from_secs(10);

impl StatsApi {
    /// Per-user traffic since the last read; Hysteria clears it.
    pub async fn read_and_clear(&self) -> Result<Vec<Delta>, String> {
        let r = http::local_request(
            self.port,
            "GET",
            "/traffic?clear=1",
            &[("authorization", self.secret.expose())],
            None,
            STATS_TIMEOUT,
        )
        .await?;
        if r.status != 200 {
            return Err(format!("traffic stats answered {}", r.status));
        }
        parse_traffic(&r.body)
    }

    pub async fn kick(&self, ids: &[String]) -> Result<(), String> {
        if ids.is_empty() {
            return Ok(());
        }
        let body = serde_json::to_vec(ids).expect("strings serialize");
        let r = http::local_request(
            self.port,
            "POST",
            "/kick",
            &[("authorization", self.secret.expose())],
            Some(body),
            STATS_TIMEOUT,
        )
        .await?;
        if r.status != 200 {
            return Err(format!("kick answered {}", r.status));
        }
        Ok(())
    }
}

/// The part of Hysteria's auth request sulam-node reads. Hysteria also sends
/// `addr` (the client's address) and `tx`; they are not fields here, so
/// serde skips them while parsing and they are never stored or logged.
#[derive(Deserialize, Serialize)]
pub struct AuthRequest {
    pub auth: String,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct AuthResponse {
    pub ok: bool,
    pub id: String,
}

/// Passwords of the credentials that may be used now → credential id.
pub type AuthTable = Arc<RwLock<HashMap<String, String>>>;

pub fn decide(table: &AuthTable, body: &[u8]) -> Option<AuthResponse> {
    let req: AuthRequest = serde_json::from_slice(body).ok()?;
    let id = table.read().unwrap().get(&req.auth).cloned();
    Some(match id {
        Some(id) => AuthResponse { ok: true, id },
        None => AuthResponse {
            ok: false,
            id: String::new(),
        },
    })
}

/// Largest auth request read; Hysteria's are a few hundred bytes.
const MAX_AUTH_BODY: usize = 4096;

async fn handle(
    table: AuthTable,
    req: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let reply = |status: StatusCode, body: Vec<u8>| {
        let mut r = Response::new(Full::new(Bytes::from(body)));
        *r.status_mut() = status;
        r.headers_mut()
            .insert("content-type", HeaderValue::from_static("application/json"));
        Ok(r)
    };
    if req.method() != hyper::Method::POST || req.uri().path() != "/auth" {
        return reply(StatusCode::NOT_FOUND, Vec::new());
    }
    let body = match Limited::new(req.into_body(), MAX_AUTH_BODY).collect().await {
        Ok(b) => b.to_bytes(),
        Err(_) => return reply(StatusCode::BAD_REQUEST, Vec::new()),
    };
    match decide(&table, &body) {
        Some(resp) => reply(
            StatusCode::OK,
            serde_json::to_vec(&resp).expect("serializes"),
        ),
        None => reply(StatusCode::BAD_REQUEST, Vec::new()),
    }
}

/// Binds the auth endpoint on `127.0.0.1:<port>` (0: any free port).
pub async fn bind_auth(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port))).await
}

/// Serves the auth endpoint until the task is dropped. The peer address of
/// each connection (always 127.0.0.1, Hysteria itself) is not kept.
pub async fn serve_auth(listener: TcpListener, table: AuthTable) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let table = table.clone();
        tokio::spawn(async move {
            let svc = service_fn(move |req| handle(table.clone(), req));
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), svc)
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::sample;

    /// release/defaults.toml `[logs] hysteria_log_level` is the level
    /// Hysteria runs at, by flag and by environment (docs/design/release.md,
    /// "Recording a release in Zikaron").
    #[test]
    fn release_defaults() {
        let d: toml::Table =
            toml::from_str(include_str!("../../../release/defaults.toml")).unwrap();
        let level = d["logs"]["hysteria_log_level"].as_str().unwrap();
        let a = args("/x.json");
        assert!(a.windows(2).any(|w| w == ["--log-level", level]), "{a:?}");
        assert!(
            env()
                .iter()
                .any(|(k, v)| k == "HYSTERIA_LOG_LEVEL" && v == level)
        );
    }

    const GEO: GeoFiles = GeoFiles {
        geoip: "/opt/sulam/bin/geoip.dat",
        geosite: "/opt/sulam/bin/geosite.dat",
    };

    #[test]
    fn stats_api_debug_hides_the_secret() {
        let api = StatsApi {
            port: 9999,
            secret: Secret::new("SECRET"),
        };
        let shown = format!("{api:?}");
        assert!(shown.contains("9999"), "{shown}");
        assert!(!shown.contains("SECRET"), "{shown}");
    }

    /// Without a listen address (one IP, the Sepolia default) the config is
    /// written byte for byte as the golden files. They were made by the
    /// code before the node bound its outgoing traffic to `listen`, then
    /// given the two ACL rules that refuse traffic to China and the geo
    /// file names, and nothing else.
    #[test]
    fn unchanged_without_a_listen_address() {
        for (s, want) in [
            (sample(), include_str!("testdata/hysteria-plain.json")),
            (
                crate::settings::tests::site_sample(),
                include_str!("testdata/hysteria-site.json"),
            ),
        ] {
            assert_eq!(s.listen, None);
            let c = config(&s, "/c.crt", "/c.key", "SECRET", GEO, &TestHooks::default());
            assert_eq!(c.to_string(), want);
        }
    }

    fn config_with_listen(listen: &str) -> Value {
        let s = NodeSettings {
            listen: Some(listen.into()),
            ..sample()
        };
        config(&s, "/c.crt", "/c.key", "S", GEO, &TestHooks::default())
    }

    #[test]
    fn egress_leaves_from_an_ipv4_listen_address() {
        let c = config_with_listen("198.51.100.7");
        assert_eq!(c["listen"], "198.51.100.7:443");
        assert_eq!(
            c["outbounds"],
            json!([{
                "name": "direct",
                "type": "direct",
                "direct": {"mode": "4", "bindIPv4": "198.51.100.7"},
            }])
        );
        // The ACL still ends in `direct(all)`, now this outbound.
        let acl = c["acl"]["inline"].as_array().unwrap();
        assert_eq!(acl.last().unwrap(), "direct(all)");
        assert!(acl.iter().any(|r| r == "reject(198.51.100.7/32)"));
    }

    #[test]
    fn egress_leaves_from_an_ipv6_listen_address() {
        let c = config_with_listen("2001:db8::9");
        assert_eq!(c["listen"], "[2001:db8::9]:443");
        assert_eq!(
            c["outbounds"],
            json!([{
                "name": "direct",
                "type": "direct",
                "direct": {"mode": "6", "bindIPv6": "2001:db8::9"},
            }])
        );
    }

    #[test]
    fn no_egress_address_with_an_unspecified_listen_address() {
        for listen in ["0.0.0.0", "::"] {
            assert!(config_with_listen(listen).get("outbounds").is_none());
        }
    }

    #[test]
    fn with_its_own_site_hysteria_masquerades_as_it() {
        let s = crate::settings::tests::site_sample();
        let c = config(
            &s,
            "/t/fullchain.pem",
            "/t/key.pem",
            "S",
            GEO,
            &TestHooks::default(),
        );
        assert_eq!(c["tls"]["cert"], "/t/fullchain.pem");
        assert_eq!(c["tls"]["key"], "/t/key.pem");
        assert_eq!(c["tls"]["sniGuard"], "disable");
        let m = &c["masquerade"];
        assert_eq!(m["type"], "proxy");
        assert_eq!(m["proxy"]["url"], "https://127.0.0.1:62792/");
        assert_eq!(m["proxy"]["rewriteHost"], false);
        assert_eq!(m["proxy"]["xForwarded"], false);
        assert_eq!(m["proxy"]["insecure"], true);
        // Not on any public port of its own: Xray holds 443/tcp.
        assert!(m.get("listenHTTP").is_none() && m.get("listenHTTPS").is_none());
        let mut t = s.clone();
        t.site.as_mut().unwrap().target = Some("[::1]:8444".into());
        let c = config(&t, "/a", "/b", "S", GEO, &TestHooks::default());
        assert_eq!(c["masquerade"]["proxy"]["url"], "https://[::1]:8444/");
    }

    #[test]
    fn config_keeps_apis_on_loopback_with_a_secret() {
        let c = config(
            &sample(),
            "/c.crt",
            "/c.key",
            "SECRET",
            GEO,
            &TestHooks::default(),
        );
        assert_eq!(c["trafficStats"]["listen"], "127.0.0.1:62790");
        assert_eq!(c["trafficStats"]["secret"], "SECRET");
        assert_eq!(c["auth"]["type"], "http");
        assert_eq!(c["auth"]["http"]["url"], "http://127.0.0.1:62791/auth");
        assert_eq!(c["listen"], ":443");
        assert_eq!(c["tls"]["cert"], "/c.crt");
        // No masquerade proxy, no speed test.
        assert!(c.get("masquerade").is_none());
        assert_eq!(c["speedTest"], false);
        let acl: Vec<&str> = c["acl"]["inline"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(acl.contains(&"reject(all, tcp/25)"));
        assert!(acl.contains(&"reject(127.0.0.0/8)"));
        assert!(acl.contains(&"reject(169.254.0.0/16)"));
        assert_eq!(acl.last(), Some(&"direct(all)"));
        assert!(!acl.iter().any(|r| r.starts_with("direct(127")));
        let a = args("/x.json");
        assert!(a.windows(2).any(|w| w == ["--log-level", "error"]));
        assert!(a.contains(&"--disable-update-check".to_string()));
    }

    fn acl_of(s: &NodeSettings) -> Vec<String> {
        let c = config(s, "/c.crt", "/c.key", "S", GEO, &TestHooks::default());
        c["acl"]["inline"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn acl_blocks_nat64_and_the_nodes_own_addresses() {
        let acl = acl_of(&sample());
        for r in ["reject(64:ff9b::/96)", "reject(64:ff9b:1::/48)"] {
            assert!(acl.iter().any(|a| a == r), "{r} missing");
        }
        // Not `::ffff:0:0/96`: Go's net.IPNet reads it as covering every IPv4
        // address. IPv4-mapped destinations are matched as IPv4 instead.
        assert!(!acl.iter().any(|a| a.contains("::ffff")));
        // A DNS host name is not resolved here; only address literals count.
        assert!(!acl.iter().any(|a| a.contains("node.example.net")));

        let mut s = sample();
        s.host = "203.0.113.1".into();
        s.listen = Some("198.51.100.7".into());
        let acl = acl_of(&s);
        assert!(acl.iter().any(|a| a == "reject(203.0.113.1/32)"));
        assert!(acl.iter().any(|a| a == "reject(198.51.100.7/32)"));
        assert_eq!(acl.last().map(String::as_str), Some("direct(all)"));

        s.host = "[2001:db8::5]".into();
        s.listen = Some("::".into());
        let acl = acl_of(&s);
        assert!(acl.iter().any(|a| a == "reject(2001:db8::5/128)"));
        // An unspecified listen address (all addresses) adds no entry.
        assert_eq!(acl.iter().filter(|a| *a == "reject(::/128)").count(), 1);
    }

    #[test]
    fn refuses_traffic_to_china_with_local_geo_files_only() {
        for s in [
            sample(),
            crate::settings::tests::site_sample(),
            NodeSettings {
                listen: Some("2001:db8::9".into()),
                ..sample()
            },
        ] {
            let c = config(&s, "/c.crt", "/c.key", "S", GEO, &TestHooks::default());
            // The file names are always there: without them Hysteria would
            // download its own (app/internal/utils/geoloader.go).
            assert_eq!(c["acl"]["geoip"], "/opt/sulam/bin/geoip.dat");
            assert_eq!(c["acl"]["geosite"], "/opt/sulam/bin/geosite.dat");
            assert!(c["acl"].get("geoUpdateInterval").is_none());
            let acl = acl_of(&s);
            let at = |r: &str| acl.iter().position(|a| a == r).unwrap();
            // Both rules, before the rule that lets the rest out.
            assert!(at("reject(geosite:cn)") < at("direct(all)"));
            assert!(at("reject(geoip:cn)") < at("direct(all)"));
            assert_eq!(acl.last().map(String::as_str), Some("direct(all)"));
            // No other geo rule, and none that lets anything out.
            let geo: Vec<_> = acl.iter().filter(|a| a.contains("geo")).collect();
            assert_eq!(geo, ["reject(geosite:cn)", "reject(geoip:cn)"]);
        }
    }

    #[test]
    fn parses_traffic_as_up_and_down() {
        let d = parse_traffic(br#"{"c1":{"tx":10,"rx":2000},"c0":{"tx":1,"rx":0}}"#).unwrap();
        assert_eq!(
            d,
            [
                Delta {
                    id: "c0".into(),
                    up: 1,
                    down: 0
                },
                Delta {
                    id: "c1".into(),
                    up: 10,
                    down: 2000
                },
            ]
        );
        assert_eq!(parse_traffic(b"{}").unwrap(), []);
        assert!(parse_traffic(b"[").is_err());
    }

    /// The client's address is dropped while parsing: the parsed request,
    /// written back, does not hold it.
    #[test]
    fn auth_request_drops_the_address() {
        let raw = br#"{"addr":"203.0.113.9:51234","auth":"pw","tx":123}"#;
        let req: AuthRequest = serde_json::from_slice(raw).unwrap();
        let back = serde_json::to_string(&req).unwrap();
        assert_eq!(back, r#"{"auth":"pw"}"#);
        assert!(!back.contains("203.0.113.9"));
    }

    #[tokio::test]
    async fn auth_endpoint_answers_hysteria() {
        let table: AuthTable = Default::default();
        table
            .write()
            .unwrap()
            .insert("good-pw".into(), "cred-1".into());
        let listener = bind_auth(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(serve_auth(listener, table.clone()));
        let ask = |auth: &str| {
            let body = format!(r#"{{"addr":"203.0.113.9:51234","auth":"{auth}","tx":0}}"#);
            async move {
                http::local_request(
                    port,
                    "POST",
                    "/auth",
                    &[],
                    Some(body.into_bytes()),
                    Duration::from_secs(5),
                )
                .await
                .unwrap()
            }
        };
        let r = ask("good-pw").await;
        assert_eq!(r.status, 200);
        let a: AuthResponse = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(
            a,
            AuthResponse {
                ok: true,
                id: "cred-1".into()
            }
        );
        let r = ask("bad-pw").await;
        let a: AuthResponse = serde_json::from_slice(&r.body).unwrap();
        assert!(!a.ok);
        // Turned off: refused.
        table.write().unwrap().clear();
        let a: AuthResponse = serde_json::from_slice(&ask("good-pw").await.body).unwrap();
        assert!(!a.ok);
        let r = http::local_request(port, "GET", "/auth", &[], None, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(r.status, 404);
        server.abort();
    }
}
