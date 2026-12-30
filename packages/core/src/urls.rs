//! URLs in text that people read: scheme and host only.
//!
//! A log service's or a node's URL can hold an access token in its path,
//! its query or before its host. Nothing Sulam prints, logs or reports may
//! show it.

/// `text` with every `http://` and `https://` URL in it cut to its scheme,
/// host and port.
pub fn host_only(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((at, scheme)) = next(rest) {
        let from = at + scheme;
        out.push_str(&rest[..from]);
        let tail = &rest[from..];
        let end = tail.find(ends).unwrap_or(tail.len());
        let url = &tail[..end];
        let path = url.find(['/', '?', '#']).unwrap_or(url.len());
        // Whatever stands before an `@` is a name and a password. One after
        // the first `/` can only be a badly written URL: cut there too.
        let host = url[..path].rfind('@').map_or(0, |i| i + 1);
        let host = &url[host..path];
        let host = &host[..host.find(|c| !in_host(c)).unwrap_or(host.len())];
        out.push_str(host);
        // A sentence's own marks after the URL stay.
        let kept = url.trim_end_matches(|c| ",;.:)".contains(c)).len();
        out.push_str(&url[kept.max(host.len())..]);
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Where the next URL starts and how long its `scheme://` is.
fn next(s: &str) -> Option<(usize, usize)> {
    let low = s.to_ascii_lowercase();
    ["https://", "http://"]
        .into_iter()
        .filter_map(|p| low.find(p).map(|at| (at, p.len())))
        .min()
}

fn ends(c: char) -> bool {
    c.is_whitespace() || c.is_control() || !c.is_ascii() || "\"'`<>".contains(c)
}

fn in_host(c: char) -> bool {
    c.is_ascii_alphanumeric() || ".-_:[]".contains(c)
}

#[cfg(test)]
mod tests {
    use super::host_only;

    #[test]
    fn only_scheme_and_host_are_left() {
        for (from, to) in [
            ("", ""),
            ("no url here: a/b", "no url here: a/b"),
            ("https://a.example", "https://a.example"),
            ("https://a.example/TOKEN", "https://a.example"),
            ("HTTPS://a.example:8443/TOKEN/x", "HTTPS://a.example:8443"),
            ("http://[::1]:9/TOKEN", "http://[::1]:9"),
            ("https://a.example?key=TOKEN", "https://a.example"),
            ("https://a.example#TOKEN", "https://a.example"),
            ("https://me:TOKEN@a.example/TOKEN", "https://a.example"),
            (
                "said (https://a.example/TOKEN), then \"http://b.example/TOKEN\"; end",
                "said (https://a.example), then \"http://b.example\"; end",
            ),
            (
                "https://a.example/TOKEN: HTTP 500; https://b.example: refused",
                "https://a.example: HTTP 500; https://b.example: refused",
            ),
            ("https://a.example/TOKEN超时", "https://a.example超时"),
            ("https://", "https://"),
            ("https:///TOKEN", "https://"),
        ] {
            assert_eq!(host_only(from), to, "{from}");
        }
        // Several in one word, and marks inside a token.
        for t in [
            "https://a.example/TOKEN,https://b.example/TOKEN",
            "https://a.example/x;y)TOKEN",
            "https://a:TOKEN@b@c.example/TOKEN",
            "https://a.example/TOKEN@x",
        ] {
            assert!(!host_only(t).contains("TOKEN"), "{t}");
        }
    }
}
