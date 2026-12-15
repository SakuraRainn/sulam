//! `sulam-control sanctions-fetch`: the daily fetch of the OFAC SDN list
//! (docs/design/control.md#sanctions-list). A systemd timer runs it as the
//! `sulam` user; the installer runs it once in step 10.
//!
//! The server fetches the list from the Treasury itself; nothing passes
//! through the Sulam authors. The request carries a generic User-Agent and
//! nothing about the server or its buyers.
//!
//! From the XML, every `<id>` whose `<idType>` starts with "Digital
//! Currency Address" (any chain: "- ETH", "- USDC", "- ARB", …) gives its
//! `<idNumber>` if that is an Ethereum-style address (`0x` and 40 hex
//! digits): such an address is the same on every EVM chain. The list is
//! scanned as text; the file is plain enough that no XML library is needed.
//!
//! The list file is written atomically (temporary file, fsync, rename) and
//! only when the new list is complete; otherwise the old one stays in use
//! and the failure is recorded in a status file next to it
//! (`<list>.status`), which `sulam-control queue` shows.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::Config;
use crate::screening::{self, ListInfo};

/// Where the Treasury publishes the SDN list as XML.
pub const SDN_URL: &str =
    "https://sanctionslistservice.ofac.treas.gov/api/PublicationPreview/exports/SDN.XML";
/// The whole list was about 30 MB in December 2026.
const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// A sanity floor. The list held 127 such addresses in December 2026, and
/// OFAC rarely removes any; far fewer means a partial or changed file, not a
/// real delisting. Below this the old list is kept and the fetch counts as
/// failed, so the operator looks.
pub const MIN_ADDRESSES: usize = 50;

/// What the SDN list holds for screening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sdn {
    /// `<Publish_Date>`, as OFAC writes it (`MM/DD/YYYY`).
    pub published: String,
    /// Lowercase, each once, sorted.
    pub addresses: Vec<String>,
}

/// Reads the SDN XML. Fails unless it is a whole `<sdnList>` with a
/// publish date.
pub fn parse(xml: &str) -> Result<Sdn, String> {
    let start = xml
        .find("<sdnList")
        .ok_or("not an SDN list (no <sdnList>)")?;
    if !xml.trim_end().ends_with("</sdnList>") {
        return Err("the SDN list is cut off (no </sdnList> at the end)".into());
    }
    let xml = &xml[start..];
    let published = text_of(xml, "Publish_Date")
        .map(str::trim)
        .filter(|d| {
            !d.is_empty() && d.len() <= 32 && d.bytes().all(|b| b.is_ascii_digit() || b == b'/')
        })
        .ok_or("the SDN list has no Publish_Date")?
        .to_string();
    let mut set = BTreeSet::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<id>") {
        rest = &rest[i + "<id>".len()..];
        let end = rest.find("</id>").ok_or("an <id> is not closed")?;
        let id = &rest[..end];
        rest = &rest[end + "</id>".len()..];
        let kind = text_of(id, "idType").unwrap_or("").trim();
        if !kind.starts_with("Digital Currency Address") {
            continue;
        }
        let number = text_of(id, "idNumber").unwrap_or("").trim();
        if is_address(number) {
            set.insert(number.to_ascii_lowercase());
        }
    }
    Ok(Sdn {
        published,
        addresses: set.into_iter().collect(),
    })
}

/// The text between `<tag>` and `</tag>`, first occurrence.
fn text_of<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let a = s.find(&open)? + open.len();
    let b = s[a..].find(&format!("</{tag}>"))?;
    Some(&s[a..a + b])
}

fn is_address(s: &str) -> bool {
    s.len() == 42 && s.starts_with("0x") && s[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// The list file's text.
pub fn render(sdn: &Sdn, fetched_at: i64) -> String {
    let mut out = format!(
        "# OFAC SDN, published {}\n# fetched {fetched_at}\n\
         # {} addresses from \"Digital Currency Address\" entries, every chain\n",
        sdn.published,
        sdn.addresses.len()
    );
    for a in &sdn.addresses {
        out.push_str(a);
        out.push('\n');
    }
    out
}

/// Checks a downloaded SDN XML and, if it is complete, replaces the list
/// at `path`. On any failure the old list is left as it was. Answers the
/// new list.
pub fn apply(path: &Path, body: &[u8], now: i64) -> Result<Sdn, String> {
    let text = std::str::from_utf8(body).map_err(|_| "the SDN list is not UTF-8 text")?;
    let sdn = parse(text)?;
    if sdn.addresses.is_empty() {
        return Err("the SDN list holds no 0x address; the old list is kept".into());
    }
    if sdn.addresses.len() < MIN_ADDRESSES {
        return Err(format!(
            "the SDN list holds only {} 0x addresses, fewer than {MIN_ADDRESSES}; \
             the old list is kept",
            sdn.addresses.len()
        ));
    }
    crate::util::write_private_shared(path, render(&sdn, now).as_bytes())
        .map_err(|e| format!("cannot write {}: {}", path.display(), e.kind()))?;
    Ok(sdn)
}

/// Downloads `url` over HTTPS (rustls, Mozilla's root certificates).
pub fn download(url: &str) -> Result<Vec<u8>, String> {
    use ureq::tls::{RootCerts, TlsConfig};
    let tls = TlsConfig::builder().root_certs(RootCerts::WebPki).build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_global(Some(Duration::from_secs(600)))
        .user_agent("sulam-control")
        .build()
        .into();
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("download failed: HTTP {status}"));
    }
    resp.body_mut()
        .with_config()
        .limit(MAX_BYTES)
        .read_to_vec()
        .map_err(|e| format!("download cut off: {e}"))
}

/// The status file next to the list.
pub fn status_path(list: &Path) -> PathBuf {
    let mut s = list.as_os_str().to_owned();
    s.push(".status");
    PathBuf::from(s)
}

/// Records the outcome of a fetch: `Ok` clears the last error.
fn record(list: &Path, now: i64, outcome: Result<(), &str>) {
    let v = match outcome {
        Ok(()) => json!({"last_attempt_at": now, "last_error": null}),
        Err(e) => json!({"last_attempt_at": now, "last_error": e, "last_error_at": now}),
    };
    let _ = crate::util::write_private_shared(&status_path(list), v.to_string().as_bytes());
}

/// One fetch from `url` into the configured list. Records the outcome.
pub fn fetch(cfg: &Config, url: &str, now: i64) -> Result<Sdn, String> {
    let Some(list) = cfg.sanctions_list.as_deref() else {
        return Err("no sanctions_list path in the config".into());
    };
    let r = download(url).and_then(|body| apply(list, &body, now));
    record(list, now, r.as_ref().map(|_| ()).map_err(String::as_str));
    r
}

/// The list's state for the console: publish date, fetch age, the last
/// fetch error, and a warning when screening cannot use it.
pub fn status(cfg: &Config, now: i64) -> Value {
    let Some(list) = cfg.sanctions_list.as_deref() else {
        return json!({"warning": "no sanctions list is configured: every paid order waits"});
    };
    let last: Value = std::fs::read(status_path(list))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let last_error = last.get("last_error").cloned().unwrap_or(Value::Null);
    let last_error_at = last.get("last_error_at").cloned().unwrap_or(Value::Null);
    let (info, warning) = match screening::load(list) {
        Ok((_, info)) => {
            let w = if info.stale(now) {
                Some("the sanctions list is older than 7 days: every paid order waits")
            } else if !last_error.is_null() {
                Some("the last fetch failed; the previous list is in use")
            } else {
                None
            };
            (info, w)
        }
        Err(_) => (
            ListInfo::default(),
            Some("there is no sanctions list yet: every paid order waits"),
        ),
    };
    json!({
        "published": info.published,
        "fetched_at": info.fetched_at,
        "age_hours": info.fetched_at.map(|t| (now - t) / 3_600),
        "addresses": info.count,
        "last_error": last_error,
        "last_error_at": last_error_at,
        "warning": warning,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    /// A small SDN list with made-up addresses, in the Treasury's layout.
    fn fixture(extra: &str) -> String {
        format!(
            r#"<?xml version="1.0" standalone="yes"?>
<sdnList xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns="https://sanctionslistservice.ofac.treas.gov/api/PublicationPreview/exports/XML">
  <publshInformation>
    <Publish_Date>12/10/2026</Publish_Date>
    <Record_Count>3</Record_Count>
  </publshInformation>
  <sdnEntry>
    <uid>1</uid>
    <lastName>EXAMPLE ONE</lastName>
    <idList>
      <id>
        <uid>11</uid>
        <idType>Digital Currency Address - ETH</idType>
        <idNumber>0xAAAA00000000000000000000000000000000000a</idNumber>
      </id>
      <id>
        <uid>12</uid>
        <idType>Digital Currency Address - USDC</idType>
        <idNumber>0xbbbb00000000000000000000000000000000000B</idNumber>
      </id>
      <id>
        <uid>13</uid>
        <idType>Digital Currency Address - XBT</idType>
        <idNumber>bc1qexampleexampleexampleexample00000000</idNumber>
      </id>
      <id>
        <uid>14</uid>
        <idType>Passport</idType>
        <idNumber>0xcccc00000000000000000000000000000000000c</idNumber>
      </id>
    </idList>
  </sdnEntry>
  <sdnEntry>
    <uid>2</uid>
    <lastName>EXAMPLE TWO</lastName>
    <idList>
      <id>
        <uid>21</uid>
        <idType>Digital Currency Address - ARB</idType>
        <idNumber> 0xaaaa00000000000000000000000000000000000A </idNumber>
      </id>
      <id>
        <uid>22</uid>
        <idType>Digital Currency Address - TRX</idType>
        <idNumber>TExampleExampleExampleExample0000</idNumber>
      </id>
      <id>
        <uid>23</uid>
        <idType>Digital Currency Address - ETH</idType>
        <idNumber>0xdddd0000000000000000000000000000000000</idNumber>
      </id>
{extra}    </idList>
  </sdnEntry>
</sdnList>
"#
        )
    }

    /// `n` more made-up ETH addresses.
    fn more(n: usize) -> String {
        (0..n)
            .map(|i| {
                format!(
                    "      <id>\n        <idType>Digital Currency Address - ETH</idType>\n        \
                     <idNumber>0x{i:040x}</idNumber>\n      </id>\n"
                )
            })
            .collect()
    }

    #[test]
    fn keeps_0x_digital_currency_addresses_of_every_chain() {
        let sdn = parse(&fixture("")).unwrap();
        assert_eq!(sdn.published, "12/10/2026");
        // ETH and ARB name the same address (deduplicated, lowercase); USDC
        // is kept; the bitcoin and tron ids, the passport number and the
        // address one digit short are not.
        assert_eq!(
            sdn.addresses,
            [
                "0xaaaa00000000000000000000000000000000000a",
                "0xbbbb00000000000000000000000000000000000b",
            ]
        );
    }

    #[test]
    fn refuses_what_is_not_a_whole_list() {
        let whole = fixture("");
        let cut = &whole[..whole.len() - 20];
        assert!(parse(cut).unwrap_err().contains("cut off"));
        assert!(parse("<html>maintenance</html>").is_err());
        let undated = whole.replace("<Publish_Date>12/10/2026</Publish_Date>", "");
        assert!(parse(&undated).unwrap_err().contains("Publish_Date"));
    }

    #[test]
    fn writes_the_list_with_its_dates_and_keeps_the_old_one_on_failure() {
        let dir = crate::pki::tests::temp_dir("sdn");
        let list = dir.join("sanctions.txt");
        let good = fixture(&more(MIN_ADDRESSES));
        let sdn = apply(&list, good.as_bytes(), NOW).unwrap();
        assert_eq!(sdn.addresses.len(), MIN_ADDRESSES + 2);
        let text = std::fs::read_to_string(&list).unwrap();
        assert!(text.starts_with(&format!(
            "# OFAC SDN, published 12/10/2026\n# fetched {NOW}\n"
        )));
        let (set, info) = screening::load(&list).unwrap();
        assert_eq!(set.len(), MIN_ADDRESSES + 2);
        assert_eq!(info.fetched_at, Some(NOW));
        assert_eq!(info.published.as_deref(), Some("12/10/2026"));
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&list).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // A failed parse, no address, or too few: the old file stays.
        let cut = good[..good.len() / 2].to_string();
        let none = fixture("").replace("0x", "1x");
        let few = fixture(&more(MIN_ADDRESSES - 3));
        for bad in [cut.as_str(), none.as_str(), few.as_str(), "\u{0}\u{ff}"] {
            assert!(apply(&list, bad.as_bytes(), NOW + 86_400).is_err());
            assert_eq!(std::fs::read_to_string(&list).unwrap(), text);
        }
        assert!(
            apply(&list, few.as_bytes(), NOW)
                .unwrap_err()
                .contains("fewer than")
        );
        // No temporary file is left behind.
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left, ["sanctions.txt"]);
    }

    #[test]
    fn another_writers_temporary_file_is_not_shared() {
        let dir = crate::pki::tests::temp_dir("sdn-tmp");
        let list = dir.join("sanctions.txt");
        // A writer of the fixed temporary name, caught half way (a folder
        // there makes that name unwritable), and another process's own
        // temporary file, half written.
        std::fs::create_dir(dir.join(".sanctions.txt.tmp")).unwrap();
        let other = dir.join(".sanctions.txt.1.tmp");
        std::fs::write(&other, "0xhalf").unwrap();
        apply(&list, fixture(&more(MIN_ADDRESSES)).as_bytes(), NOW).unwrap();
        assert!(
            std::fs::read_to_string(&list)
                .unwrap()
                .contains("# fetched")
        );
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "0xhalf");
        let mine = dir.join(format!(".sanctions.txt.{}.tmp", std::process::id()));
        assert!(!mine.exists());
    }

    #[test]
    fn a_failed_fetch_is_recorded_and_shown() {
        let dir = crate::pki::tests::temp_dir("sdn-status");
        let list = dir.join("sanctions.txt");
        let cfg: Config = serde_json::from_value(json!({
            "state_dir": dir.join("state"), "pki_dir": dir.join("pki"),
            "web_listen": "127.0.0.1:0", "public_url": "https://shop.example",
            "admin_socket": dir.join("admin.sock"), "chain_id": 11_155_111,
            "eravon": {"bin": "/bin/false", "data": dir.join("eravon")},
            "sanctions_list": list,
        }))
        .unwrap();
        let s = status(&cfg, NOW);
        assert!(s["warning"].as_str().unwrap().contains("no sanctions list"));

        apply(&list, fixture(&more(MIN_ADDRESSES)).as_bytes(), NOW).unwrap();
        record(&list, NOW, Ok(()));
        let s = status(&cfg, NOW + 7_200);
        assert_eq!(s["published"], "12/10/2026");
        assert_eq!(s["age_hours"], 2);
        assert_eq!(s["addresses"], MIN_ADDRESSES + 2);
        assert!(s["warning"].is_null() && s["last_error"].is_null());

        // Nothing listens on a port just freed on this machine: the
        // download fails, the old list stays and the error is shown.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let r = fetch(
            &cfg,
            &format!("http://127.0.0.1:{port}/SDN.XML"),
            NOW + 86_400,
        );
        assert!(r.is_err());
        let s = status(&cfg, NOW + 86_400);
        assert_eq!(s["fetched_at"], NOW);
        assert!(
            s["last_error"]
                .as_str()
                .unwrap()
                .contains("download failed")
        );
        assert!(s["warning"].as_str().unwrap().contains("last fetch failed"));

        let s = status(&cfg, NOW + 8 * 86_400);
        assert!(s["warning"].as_str().unwrap().contains("older than 7 days"));
    }
}
