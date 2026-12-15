//! The output filter (G6): Xray's and Hysteria's stdout and stderr go through
//! sulam-node, which drops every line holding an IPv4 or IPv6 address before
//! it reaches the journal (docs/design/protocol.md#what-crosses-and-what-is-stored-g6).
//!
//! It also drops lines holding a domain name, with or without a port
//! (`example.com:443`, `lookup x.example.org: no such host`), since a
//! destination may be printed either way. A false positive only loses a log
//! line, so the checks lean towards dropping. The one exception is a path
//! component naming one of Sulam's own files (`/etc/sulam/node/node.toml`),
//! whose extensions are not top-level domains.
//!
//! This is the second line of defence. The first is the log level: Hysteria
//! runs at `error` and Xray at `error` with `maskAddress: "full"` and the
//! access log off ([`crate::xray`], [`crate::hysteria`]), so neither should
//! print a buyer's address or destination at all.

use std::net::{Ipv4Addr, Ipv6Addr};

/// True if `line` holds something that looks like an IP address, a
/// `<domain>:<port>` destination or a domain name.
pub fn holds_address(line: &str) -> bool {
    holds_ipv4(line) || holds_ipv6(line) || holds_host_port(line) || holds_domain(line)
}

/// Runs of `[0-9.]`, any four dot-separated groups in a row that parse as an
/// IPv4 address (so `1.2.3.4.5` and `v10.0.0.1` match too).
fn holds_ipv4(line: &str) -> bool {
    for run in runs(line, |c| c.is_ascii_digit() || c == '.') {
        let groups: Vec<&str> = run.split('.').collect();
        if groups.len() < 4 {
            continue;
        }
        for w in groups.windows(4) {
            if w.iter().all(|g| !g.is_empty() && g.len() <= 3)
                && w.join(".").parse::<Ipv4Addr>().is_ok()
            {
                return true;
            }
            // `Ipv4Addr` refuses leading zeros; count `010.000.000.001` anyway.
            if w.iter()
                .all(|g| !g.is_empty() && g.len() <= 3 && g.parse::<u16>().is_ok_and(|n| n <= 255))
            {
                return true;
            }
        }
    }
    false
}

/// Runs of `[0-9a-fA-F:.]` holding at least two colons; any substring that
/// starts and ends at a group boundary and parses as an IPv6 address.
fn holds_ipv6(line: &str) -> bool {
    for run in runs(line, |c| c.is_ascii_hexdigit() || c == ':' || c == '.') {
        if run.matches(':').count() < 2 {
            continue;
        }
        let b = run.as_bytes();
        // Boundaries: the ends of the run and both sides of every colon.
        let mut cuts: Vec<usize> = vec![0, b.len()];
        for (i, &c) in b.iter().enumerate() {
            if c == b':' {
                cuts.push(i);
                cuts.push(i + 1);
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for (n, &s) in cuts.iter().enumerate() {
            for &e in &cuts[n + 1..] {
                // The longest IPv6 text is 45 characters.
                if e - s > 45 {
                    break;
                }
                let sub = &run[s..e];
                if sub.matches(':').count() >= 2 && sub.parse::<Ipv6Addr>().is_ok() {
                    return true;
                }
            }
        }
    }
    false
}

/// `<label>.<label>…:<port>` where the last label holds a letter: a domain
/// with a port, as in `tcp:example.com:443` or `example.com:443`.
fn holds_host_port(line: &str) -> bool {
    let b = line.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c != b':' {
            continue;
        }
        let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 || digits > 5 {
            continue;
        }
        let host_start = b[..i]
            .iter()
            .rposition(|&c| !(c.is_ascii_alphanumeric() || c == b'.' || c == b'-'))
            .map_or(0, |p| p + 1);
        let host = &line[host_start..i];
        let host = host.trim_end_matches('.');
        if let Some((_, tld)) = host.rsplit_once('.')
            && !tld.is_empty()
            && tld.bytes().any(|c| c.is_ascii_alphabetic())
            && !host.starts_with('.')
        {
            return true;
        }
    }
    false
}

/// Extensions of Sulam's own files ([`crate::paths`]). None is a top-level
/// domain, so `/<dir>/<name>.<ext>` cannot be a destination.
const FILE_EXTENSIONS: &[&str] = &["crt", "csr", "json", "key", "lock", "pem", "sock", "toml"];

/// A domain-like token: labels of letters, digits, `-` or `_` separated by
/// dots, the last an alphabetic label of two or more letters (any script) or
/// an `xn--` label. `x.example.org`, `example.com.`, `пример.рф` match;
/// `v2.14.0` and `e.g.` do not. A path component `/<name>.<ext>…` whose
/// alphabetic labels are all in [`FILE_EXTENSIONS`] does not count.
fn holds_domain(line: &str) -> bool {
    let is_label_char = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    let is_tld = |l: &str| {
        (l.chars().count() >= 2 && l.chars().all(char::is_alphabetic))
            || (l.len() > 4
                && l[..4].eq_ignore_ascii_case("xn--")
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
    };
    let mut prev: Option<char> = None;
    let mut rest = line;
    while !rest.is_empty() {
        let len = rest
            .find(|c: char| !(is_label_char(c) || c == '.'))
            .unwrap_or(rest.len());
        if len == 0 {
            let c = rest.chars().next().expect("not empty");
            prev = Some(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let run = &rest[..len];
        let labels: Vec<&str> = run.split('.').collect();
        let hits: Vec<usize> = (1..labels.len())
            .filter(|&i| !labels[i - 1].is_empty() && is_tld(labels[i]))
            .collect();
        if !hits.is_empty() {
            let own_file =
                prev == Some('/') && hits.iter().all(|&i| FILE_EXTENSIONS.contains(&labels[i]));
            if !own_file {
                return true;
            }
        }
        prev = run.chars().last();
        rest = &rest[len..];
    }
    false
}

/// Maximal runs of characters for which `keep` holds.
fn runs(line: &str, keep: impl Fn(char) -> bool) -> impl Iterator<Item = &str> {
    line.split(move |c: char| !keep(c))
        .filter(|r| !r.is_empty())
}

/// Longest line passed on; longer lines are dropped whole.
pub const MAX_LINE: usize = 16 * 1024;

/// What the filter did with one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Pass(String),
    Drop,
}

/// Decides about one raw line of a child's output (without its newline).
/// Not UTF-8, too long, or holding an address: dropped.
pub fn judge(raw: &[u8]) -> Verdict {
    if raw.len() > MAX_LINE {
        return Verdict::Drop;
    }
    let Ok(text) = std::str::from_utf8(raw) else {
        return Verdict::Drop;
    };
    let text = text.trim_end_matches('\r');
    // Control characters (colour codes from zap's console encoder) are removed
    // first, so they cannot split an address into pieces the checks miss.
    let clean: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\t')
        .collect();
    let clean = strip_ansi_leftovers(&clean);
    if holds_address(&clean) {
        Verdict::Drop
    } else {
        Verdict::Pass(clean)
    }
}

/// After control characters are removed, an ANSI colour code `ESC[31m`
/// leaves `[31m`; remove those too.
fn strip_ansi_leftovers(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('[') {
        out.push_str(&rest[..p]);
        let after = &rest[p + 1..];
        let n = after
            .bytes()
            .take_while(|c| c.is_ascii_digit() || *c == b';')
            .count();
        if after[n..].starts_with('m') {
            rest = &after[n + 1..];
        } else {
            out.push('[');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_ipv4() {
        for l in [
            "client connected {\"addr\": \"203.0.113.9:51234\"}",
            "from 10.0.0.1",
            "tcp:192.168.1.1:80 rejected",
            "x=1.2.3.4",
            "padded 010.000.000.001",
            "v1.2.3.4.5",
            "[Masked IPv4] 8.8.8.8",
        ] {
            assert!(holds_address(l), "{l}");
        }
    }

    #[test]
    fn drops_ipv6() {
        for l in [
            "from [2001:db8::1]:443",
            "addr=2001:db8:0:0:0:0:0:1",
            "::1 said hello",
            "mapped ::ffff:203.0.113.9",
            "addr:2001:db8::7",
            "fe80::1%eth0",
        ] {
            assert!(holds_address(l), "{l}");
        }
    }

    #[test]
    fn drops_domain_with_port() {
        for l in [
            "failed to dial tcp:example.com:443",
            "TCP error reqAddr=www.example.org:8080",
            "dest example.co.uk:25",
        ] {
            assert!(holds_address(l), "{l}");
        }
    }

    #[test]
    fn drops_bare_domains() {
        for l in [
            "lookup x.example.org failed",
            "lookup x.example.org: no such host",
            "dial tcp sub.example.co.uk",
            "example.com:443",
            "to example.com.",
            "resolve EXAMPLE.NET",
            "dial https://evil.example.com/path",
            "host xn--80ak6aa92e.xn--p1ai",
            "host пример.рф",
            "host foo_bar.example",
            "file /tmp/x.example.com.json",
            "github.com/apernet/hysteria failed",
        ] {
            assert!(holds_address(l), "{l}");
        }
    }

    #[test]
    fn keeps_sulam_file_paths() {
        for l in [
            "error: cannot read /etc/sulam/node/node.toml: denied",
            "warning: /var/lib/sulam/node/state.json is not valid",
            "cannot read /etc/sulam/node/hy2.key or /etc/sulam/node/ca.crt",
            "/var/lib/sulam/node/run/xray-api.sock.lock held",
            "wrote /etc/sulam/node/join.csr",
        ] {
            assert!(!holds_address(l), "{l}");
        }
        // Only as a path component: a bare `node.toml` still counts.
        assert!(holds_address("read node.toml"));
    }

    #[test]
    fn keeps_ordinary_lines() {
        for l in [
            "2026/12/13 14:35:12 [Error] app/proxyman: something failed",
            "server up and running",
            "Xray 26.11.9 started",
            "time: 12:00:01 level=error msg=\"traffic stats server failed\"",
            "version v2.14.0",
            "loaded 3 users",
            "uuid 1b4e28ba-2fa1-11d2-883f-0016d3cca427",
            "Xray 26.11.9 (Xray, Penetrates Everything.) 5c3b6a8 (go1.25.5 linux/amd64)",
            "sulam-node 0.1.0: joined the control server as node n-1",
            "e.g. a single letter",
        ] {
            assert!(!holds_address(l), "{l}");
        }
    }

    #[test]
    fn judge_drops_bad_lines() {
        assert_eq!(judge(b"\xff\xfe"), Verdict::Drop);
        assert_eq!(judge(&vec![b'a'; MAX_LINE + 1]), Verdict::Drop);
        assert_eq!(
            judge(b"\x1b[31mERROR\x1b[0m failed to start"),
            Verdict::Pass("ERROR failed to start".into())
        );
        // A colour code inside an address does not hide it.
        assert_eq!(judge(b"addr 203.0.\x1b[0m113.9"), Verdict::Drop);
        assert_eq!(judge(b"ok line\r"), Verdict::Pass("ok line".into()));
    }
}
