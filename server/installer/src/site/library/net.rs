//! Downloads for the library mirror. The build takes any [`Fetcher`], so
//! tests need no network. [`HttpFetcher`] is the real one: one request at a
//! time, a pause between requests to the same host ([`Politeness`]: 60 s
//! for ftp.gnu.org, whose robots.txt sets `Crawl-delay: 60`, 2 s
//! elsewhere), and a User-Agent that names only the HTTP library (no
//! project, no operator).

use std::collections::BTreeMap;
use std::io::Read;
use std::time::{Duration, Instant};

use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// What a GET returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Got {
    Body(Vec<u8>),
    /// 404 or 410: the file is not published (a normal answer in discovery).
    NotFound,
}

/// Fetches one URL into memory.
pub trait Fetcher {
    /// GET `url`. A body larger than `max` bytes is an error.
    fn get(&mut self, url: &str, max: u64) -> Result<Got, String>;
}

/// The least time between two requests to one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Politeness {
    pub default_gap: Duration,
    /// Hosts that ask for more (or less), lower case.
    pub host_gaps: Vec<(String, Duration)>,
}

impl Default for Politeness {
    /// 2 s, and 60 s for ftp.gnu.org (its robots.txt `Crawl-delay`,
    /// checked 2026-12-16).
    fn default() -> Politeness {
        Politeness {
            default_gap: Duration::from_secs(2),
            host_gaps: vec![("ftp.gnu.org".into(), Duration::from_secs(60))],
        }
    }
}

impl Politeness {
    /// No pause at all (for tests against a local server).
    #[cfg(test)]
    pub fn none() -> Politeness {
        Politeness {
            default_gap: Duration::ZERO,
            host_gaps: Vec::new(),
        }
    }

    pub fn gap_for(&self, host: &str) -> Duration {
        self.host_gaps
            .iter()
            .find(|(h, _)| h.eq_ignore_ascii_case(host))
            .map_or(self.default_gap, |(_, d)| *d)
    }
}

/// HTTPS with rustls and the Mozilla roots built in, like the installer's
/// other downloads (`download/fetch.rs`), but with its own User-Agent.
pub struct HttpFetcher {
    agent: Agent,
    politeness: Politeness,
    last: BTreeMap<String, Instant>,
    /// Requests sent so far.
    pub requests: usize,
}

impl HttpFetcher {
    pub fn new(politeness: Politeness) -> HttpFetcher {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::WebPki)
            .build();
        // No `.user_agent(..)`: ureq then sends its own name and version,
        // which says nothing about this program or who runs it. (www.gnu.org
        // refuses a bare "Mozilla/5.0", checked 2026-12-16.)
        let agent = Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .https_only(true)
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .build()
            .into();
        HttpFetcher {
            agent,
            politeness,
            last: BTreeMap::new(),
            requests: 0,
        }
    }

    /// How long to wait before asking `host` again at `now`.
    fn delay(&self, host: &str, now: Instant) -> Duration {
        match self.last.get(host) {
            Some(t) => self
                .politeness
                .gap_for(host)
                .saturating_sub(now.saturating_duration_since(*t)),
            None => Duration::ZERO,
        }
    }

    fn wait_for(&mut self, host: &str) {
        let d = self.delay(host, Instant::now());
        if !d.is_zero() {
            std::thread::sleep(d);
        }
    }
}

impl Fetcher for HttpFetcher {
    fn get(&mut self, url: &str, max: u64) -> Result<Got, String> {
        let host = host_of(url).ok_or_else(|| format!("{url}: not an https URL"))?;
        self.wait_for(&host);
        self.requests += 1;
        let result = (|| {
            let resp = self
                .agent
                .get(url)
                .call()
                .map_err(|e| format!("{url}: {e}"))?;
            match resp.status().as_u16() {
                200 => {}
                404 | 410 => return Ok(Got::NotFound),
                s => return Err(format!("{url}: HTTP {s}")),
            }
            let mut body = Vec::new();
            resp.into_body()
                .into_with_config()
                .limit(max)
                .reader()
                .read_to_end(&mut body)
                .map_err(|e| format!("{url}: {e}"))?;
            Ok(Got::Body(body))
        })();
        self.last.insert(host, Instant::now());
        result
    }
}

/// The host of an `https://` URL.
pub fn host_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixty_seconds_for_ftp_gnu_org_two_elsewhere() {
        let p = Politeness::default();
        assert_eq!(p.gap_for("ftp.gnu.org"), Duration::from_secs(60));
        assert_eq!(p.gap_for("FTP.GNU.ORG"), Duration::from_secs(60));
        for h in ["www.gnu.org", "docs.python.org", "ftp.postgresql.org"] {
            assert_eq!(p.gap_for(h), Duration::from_secs(2), "{h}");
        }
        // The wait is worked out without sleeping.
        let mut f = HttpFetcher::new(p);
        let t0 = Instant::now();
        assert_eq!(f.delay("ftp.gnu.org", t0), Duration::ZERO, "first request");
        f.last.insert("ftp.gnu.org".into(), t0);
        f.last.insert("www.gnu.org".into(), t0);
        let later = t0 + Duration::from_secs(10);
        assert_eq!(f.delay("ftp.gnu.org", later), Duration::from_secs(50));
        assert_eq!(f.delay("www.gnu.org", later), Duration::ZERO);
        assert_eq!(
            f.delay("www.gnu.org", t0 + Duration::from_millis(500)),
            Duration::from_millis(1500)
        );
        assert_eq!(f.delay("docs.python.org", later), Duration::ZERO);
        let none = HttpFetcher::new(Politeness::none());
        assert_eq!(none.politeness.gap_for("ftp.gnu.org"), Duration::ZERO);
    }

    #[test]
    fn hosts() {
        assert_eq!(
            host_of("https://ftp.gnu.org/old-gnu/Manuals/").as_deref(),
            Some("ftp.gnu.org")
        );
        assert_eq!(
            host_of("https://Docs.Python.org").as_deref(),
            Some("docs.python.org")
        );
        assert_eq!(host_of("http://www.gnu.org/"), None);
        assert_eq!(host_of("https:///x"), None);
    }
}
