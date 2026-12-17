//! Public IP databases (docs/design/installer.md, "IP check"), asked only
//! after the operator's yes. Each request is one HTTPS GET whose URL holds
//! nothing but the IP, and the User-Agent is curl's ([`USER_AGENT`]): it
//! names neither Sulam nor the operator, so the database cannot tell that
//! proxy software is checking this IP.
//!
//! The databases were chosen by their published terms (checked
//! 2026-12-17): no account or API key, and use by a paid service allowed.
//!
//! - freeipapi.com. <https://freeipapi.com/>: "Free IP API is free for both
//!   commercial and non-commercial use with no account or API key
//!   required." Its free API is limited to 60 requests a minute.
//! - ipwho.is (ipwhois.io). <https://ipwhois.io/documentation>: the free
//!   endpoint needs no API key, and its plan list says "Commercial use
//!   allowed". Its terms (<https://ipwhois.io/terms>) license use "for
//!   personal or internal business purposes"; an operator checking its own
//!   server is that. Its free answer has no security flags.
//!
//! Left out: ip-api.com (free endpoint non-commercial only, and HTTP
//! only); ipinfo.io (its terms say IPinfo data "may not" be used "in a
//! product or service that you sell or provide to others" without a
//! commercial licence); proxycheck.io (its terms want client software to
//! take the customer's own API key); InternetDB by Shodan ("free for
//! non-commercial use"); ipapi.is (keyless answers carry no flags at all);
//! ipapi.co (terms unclear on commercial free use); ipquery.io (no
//! published terms); ip2location.io and others that need a key.

use std::io::Read;
use std::net::IpAddr;
use std::time::Duration;

use serde_json::Value;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::site::library::{Fetcher, Got};

/// The User-Agent of the requests: the one curl 8.5.0 sends, common and
/// generic. Not "sulam" and not the HTTP library's own name.
pub const USER_AGENT: &str = "curl/8.5.0";

/// The largest answer read from a database.
pub const MAX_BODY: u64 = 64 * 1024;

/// One IP database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Db {
    FreeIpApi,
    IpWhoIs,
}

/// The databases asked, in report order.
pub const DATABASES: [Db; 2] = [Db::FreeIpApi, Db::IpWhoIs];

impl Db {
    pub fn name(self) -> &'static str {
        match self {
            Db::FreeIpApi => "freeipapi.com",
            Db::IpWhoIs => "ipwho.is",
        }
    }

    /// The request: the IP and nothing else.
    pub fn url(self, ip: IpAddr) -> String {
        match self {
            Db::FreeIpApi => format!("https://free.freeipapi.com/api/v1/json/{ip}"),
            Db::IpWhoIs => format!("https://ipwho.is/{ip}"),
        }
    }

    pub fn parse(self, body: &[u8]) -> Result<Said, String> {
        let v: Value = serde_json::from_slice(body).map_err(|e| format!("not JSON: {e}"))?;
        match self {
            Db::FreeIpApi => parse_freeipapi(&v),
            Db::IpWhoIs => parse_ipwhois(&v),
        }
    }
}

/// What a database said, field by field as it gave it. `None`: not in the
/// answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    pub asn: Option<String>,
    pub org: Option<String>,
    pub isp: Option<String>,
    /// A cloud or hosting network.
    pub hosting: Option<bool>,
    /// A mobile carrier's network.
    pub mobile: Option<bool>,
    /// A residential network.
    pub residential: Option<bool>,
    pub vpn: Option<bool>,
    pub proxy: Option<bool>,
    pub tor: Option<bool>,
    /// freeipapi.com's `isProxy`: "a known proxy, VPN or hosting provider",
    /// so true for most servers. Shown, never warned about.
    pub proxy_vpn_or_hosting: Option<bool>,
}

impl Said {
    /// The answer in one line, as the database gave it.
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        match (&self.asn, &self.org) {
            (Some(a), Some(o)) => parts.push(format!("AS{a} {o}")),
            (Some(a), None) => parts.push(format!("AS{a}")),
            (None, Some(o)) => parts.push(o.clone()),
            (None, None) => {}
        }
        if let Some(i) = &self.isp
            && Some(i) != self.org.as_ref()
        {
            parts.push(format!("ISP {i}"));
        }
        let yn = |b: bool| if b { "yes" } else { "no" };
        for (what, v) in [
            ("hosting", self.hosting),
            ("mobile", self.mobile),
            ("residential", self.residential),
            ("VPN", self.vpn),
            ("proxy", self.proxy),
            ("Tor", self.tor),
        ] {
            if let Some(b) = v {
                parts.push(format!("{what}: {}", yn(b)));
            }
        }
        if let Some(b) = self.proxy_vpn_or_hosting {
            parts.push(format!("proxy, VPN or hosting: {}", yn(b)));
        }
        if parts.is_empty() {
            "no details in the answer".into()
        } else {
            parts.join("; ")
        }
    }
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// `{"asn": "13335", "asnOrganization": "Cloudflare, Inc.", "isProxy":
/// false, …}` (https://freeipapi.com/docs/api-reference/get-ip-info).
fn parse_freeipapi(v: &Value) -> Result<Said, String> {
    if !v.is_object() {
        return Err("not a JSON object".into());
    }
    if v.get("ipAddress").is_none() {
        let msg = v
            .get("message")
            .and_then(text)
            .unwrap_or_else(|| "no ipAddress in the answer".into());
        return Err(msg);
    }
    Ok(Said {
        asn: v.get("asn").and_then(text).filter(|a| a != "0"),
        org: v.get("asnOrganization").and_then(text),
        proxy_vpn_or_hosting: v.get("isProxy").and_then(Value::as_bool),
        ..Said::default()
    })
}

/// `{"success": true, "connection": {"asn": 15169, "org": …, "isp": …},
/// "security": {…}}`; `{"success": false, "message": …}` on errors
/// (https://ipwhois.io/documentation). The free endpoint leaves out
/// `security`.
fn parse_ipwhois(v: &Value) -> Result<Said, String> {
    if v.get("success").and_then(Value::as_bool) != Some(true) {
        let msg = v
            .get("message")
            .and_then(text)
            .unwrap_or_else(|| "the answer says it failed".into());
        return Err(msg);
    }
    let conn = v.get("connection");
    let field = |k: &str| conn.and_then(|c| c.get(k)).and_then(text);
    let sec = v.get("security");
    let flag = |k: &str| sec.and_then(|s| s.get(k)).and_then(Value::as_bool);
    Ok(Said {
        asn: field("asn"),
        org: field("org"),
        isp: field("isp"),
        hosting: flag("hosting"),
        mobile: flag("mobile"),
        vpn: flag("vpn"),
        proxy: flag("proxy"),
        tor: flag("tor"),
        ..Said::default()
    })
}

/// Asks each database in turn.
pub fn ask(ip: IpAddr, fetcher: &mut dyn Fetcher) -> Vec<(Db, Result<Said, String>)> {
    DATABASES
        .iter()
        .map(|db| {
            let r = match fetcher.get(&db.url(ip), MAX_BODY) {
                Ok(Got::Body(b)) => db.parse(&b),
                Ok(Got::NotFound) => Err("not found (HTTP 404)".into()),
                // The error names the URL, which holds only the IP.
                Err(e) => Err(e),
            };
            (*db, r)
        })
        .collect()
}

/// HTTPS with rustls and the Mozilla roots, short timeouts, and the
/// generic [`USER_AGENT`] (nothing about Sulam, the operator or the server).
pub struct HttpsFetcher {
    agent: Agent,
}

impl HttpsFetcher {
    pub fn new() -> HttpsFetcher {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::WebPki)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .https_only(true)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(10)))
            .timeout_connect(Some(Duration::from_secs(5)))
            .user_agent(USER_AGENT)
            .build()
            .into();
        HttpsFetcher { agent }
    }
}

impl Fetcher for HttpsFetcher {
    fn get(&mut self, url: &str, max: u64) -> Result<Got, String> {
        let resp = self
            .agent
            .get(url)
            .call()
            .map_err(|e| format!("{url}: {e}"))?;
        match resp.status().as_u16() {
            200 => {}
            404 => return Ok(Got::NotFound),
            429 => return Err("too many requests (HTTP 429); try again later".into()),
            s => return Err(format!("HTTP {s}")),
        }
        let mut body = Vec::new();
        resp.into_body()
            .into_with_config()
            .limit(max)
            .reader()
            .read_to_end(&mut body)
            .map_err(|e| format!("{url}: {e}"))?;
        Ok(Got::Body(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example on https://freeipapi.com/docs/api-reference/get-ip-info.
    const FREEIPAPI: &str = r#"{
  "ipVersion": 4,
  "ipAddress": "1.1.1.1",
  "latitude": -33.8688,
  "longitude": 151.209,
  "countryName": "Australia",
  "countryCode": "AU",
  "capital": "Canberra",
  "phoneCodes": [61],
  "timeZones": ["Australia/Sydney"],
  "zipCode": "4000",
  "cityName": "Sydney",
  "regionName": "New South Wales",
  "regionCode": "NSW",
  "continent": "Oceania",
  "continentCode": "OC",
  "currencies": ["AUD"],
  "languages": ["en"],
  "asn": "13335",
  "asnOrganization": "Cloudflare, Inc.",
  "isProxy": false
}"#;

    /// The example on https://ipwhois.io/documentation (all fields; the
    /// free endpoint leaves out `security`).
    const IPWHOIS: &str = r#"{
    "ip": "8.8.4.4",
    "success": true,
    "type": "IPv4",
    "continent": "North America",
    "country": "United States",
    "country_code": "US",
    "region": "California",
    "city": "San Jose",
    "connection": {
        "asn": 15169,
        "org": "Google LLC",
        "isp": "Google LLC",
        "domain": "google.com"
    },
    "security": {
        "anonymous": false,
        "proxy": false,
        "vpn": false,
        "tor": false,
        "hosting": true,
        "relay": false,
        "mobile": false
    }
}"#;

    #[test]
    fn the_user_agent_names_no_project() {
        assert_eq!(USER_AGENT, "curl/8.5.0");
        let ua = format!("{:?}", HttpsFetcher::new().agent.config().user_agent());
        assert!(ua.contains("curl/8.5.0"), "{ua}");
        assert!(!ua.to_ascii_lowercase().contains("sulam"), "{ua}");
    }

    #[test]
    fn urls_hold_only_the_ip() {
        let ip: IpAddr = "45.77.10.5".parse().unwrap();
        assert_eq!(
            Db::FreeIpApi.url(ip),
            "https://free.freeipapi.com/api/v1/json/45.77.10.5"
        );
        assert_eq!(Db::IpWhoIs.url(ip), "https://ipwho.is/45.77.10.5");
        let v6: IpAddr = "2a01:4f8::7".parse().unwrap();
        assert_eq!(Db::IpWhoIs.url(v6), "https://ipwho.is/2a01:4f8::7");
    }

    #[test]
    fn reads_freeipapi() {
        let s = Db::FreeIpApi.parse(FREEIPAPI.as_bytes()).unwrap();
        assert_eq!(
            s,
            Said {
                asn: Some("13335".into()),
                org: Some("Cloudflare, Inc.".into()),
                proxy_vpn_or_hosting: Some(false),
                ..Said::default()
            }
        );
        assert_eq!(
            s.line(),
            "AS13335 Cloudflare, Inc.; proxy, VPN or hosting: no"
        );
        assert!(Db::FreeIpApi.parse(b"[]").is_err());
        assert_eq!(
            Db::FreeIpApi.parse(br#"{"message":"Invalid IP"}"#),
            Err("Invalid IP".into())
        );
        assert!(Db::FreeIpApi.parse(b"<html>").is_err());
    }

    #[test]
    fn reads_ipwhois() {
        let s = Db::IpWhoIs.parse(IPWHOIS.as_bytes()).unwrap();
        assert_eq!(
            s,
            Said {
                asn: Some("15169".into()),
                org: Some("Google LLC".into()),
                isp: Some("Google LLC".into()),
                hosting: Some(true),
                mobile: Some(false),
                vpn: Some(false),
                proxy: Some(false),
                tor: Some(false),
                ..Said::default()
            }
        );
        assert_eq!(
            s.line(),
            "AS15169 Google LLC; hosting: yes; mobile: no; VPN: no; proxy: no; Tor: no"
        );
        // The free endpoint: no security object.
        let free: Value = {
            let mut v: Value = serde_json::from_str(IPWHOIS).unwrap();
            v.as_object_mut().unwrap().remove("security");
            v
        };
        let s = Db::IpWhoIs.parse(free.to_string().as_bytes()).unwrap();
        assert_eq!((s.hosting, s.mobile, s.vpn), (None, None, None));
        assert_eq!(s.line(), "AS15169 Google LLC");
        assert_eq!(
            Db::IpWhoIs.parse(br#"{"success":false,"message":"Reserved range"}"#),
            Err("Reserved range".into())
        );
    }

    #[test]
    fn empty_answer_says_so() {
        assert_eq!(Said::default().line(), "no details in the answer");
    }
}
