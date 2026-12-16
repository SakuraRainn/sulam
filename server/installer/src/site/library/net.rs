//! Downloads for the library mirror. The build takes any [`Fetcher`], so
//! tests need no network. [`HttpFetcher`] is the real one: one request at a
//! time, a pause between requests to the same host, and a User-Agent that
//! names only the HTTP library (no project, no contact).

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

/// HTTPS with rustls and the Mozilla roots built in, like the installer's
/// other downloads (`download/fetch.rs`), but with its own User-Agent.
pub struct HttpFetcher {
    agent: Agent,
    gap: Duration,
    last: BTreeMap<String, Instant>,
    /// Requests sent so far.
    pub requests: usize,
}

impl HttpFetcher {
    /// `gap`: the least time between two requests to one host.
    pub fn new(gap: Duration) -> HttpFetcher {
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
            gap,
            last: BTreeMap::new(),
            requests: 0,
        }
    }

    fn wait_for(&mut self, host: &str) {
        if let Some(t) = self.last.get(host) {
            let since = t.elapsed();
            if since < self.gap {
                std::thread::sleep(self.gap - since);
            }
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
