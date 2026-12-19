use super::*;
use serde_json::{Value, json};

const VLESS_UUID: &str = "0c1e4a52-8a3b-4f7e-9d21-5b6c7d8e9f01";
const HY2_PASSWORD: &str = "hy2-secret-Zq81xLmP";
const JOIN_SECRET: [u8; 32] = [7u8; 32];

fn cred(id: &str, cap: u64, other: u64, expires_at: i64) -> Credential {
    Credential {
        id: id.to_owned(),
        vless_uuid: Secret::new(VLESS_UUID),
        hy2_password: Secret::new(HY2_PASSWORD),
        cap_bytes: cap,
        used_other_bytes: other,
        expires_at,
    }
}

fn endpoints() -> Endpoints {
    Endpoints {
        vless: VlessEndpoint {
            host: "203.0.113.7".to_owned(),
            port: 443,
            sni: "www.example.com".to_owned(),
            reality_public_key: "hQ3e9fWbXkqY0Tn2Vb6sZ1aR4cD8eF7gH5iJ3kL2mN0".to_owned(),
            short_id: "0123abcd".to_owned(),
            flow: "xtls-rprx-vision".to_owned(),
        },
        hy2: Hy2Endpoint {
            host: "2001:db8::7".to_owned(),
            port: 443,
            sni: "www.example.com".to_owned(),
            pin_sha256: "ab".repeat(32),
        },
    }
}

fn health() -> Health {
    Health {
        xray: ServiceStatus::Ok,
        hysteria: ServiceStatus::Down,
        clock: ClockStatus::Skewed,
        load1: 0.4,
        mem_pct: 31,
        cert_expires_at: 1_773_000_000,
        endpoints: endpoints(),
    }
}

fn total(id: &str, up: u64, down: u64) -> Total {
    Total {
        id: id.to_owned(),
        up,
        down,
        state: CredentialState::Active,
    }
}

fn report(epoch: &str, seq: u64, totals: Vec<Total>) -> Report {
    Report {
        epoch: epoch.to_owned(),
        seq,
        applied_rev: 42,
        version: "0.1.0".to_owned(),
        totals,
        health: health(),
    }
}

fn state(rev: u64, full: bool, upsert: Vec<Credential>, remove: Vec<&str>) -> StateResponse {
    StateResponse {
        rev,
        full,
        server_time: 1_765_600_000,
        upsert,
        remove: remove.into_iter().map(str::to_owned).collect(),
    }
}

fn join_request() -> JoinRequest {
    JoinRequest {
        secret: JoinToken::new("control.example.org:9443", [1; 32], &JOIN_SECRET)
            .unwrap()
            .secret,
        csr: "-----BEGIN CERTIFICATE REQUEST-----\nMIIB\n-----END CERTIFICATE REQUEST-----\n"
            .to_owned(),
        name: "node-a".to_owned(),
        version: "0.1.0".to_owned(),
        endpoints: endpoints(),
    }
}

/// Every message type with sample data, as JSON.
fn all_messages() -> Vec<(&'static str, Value)> {
    vec![
        ("JoinRequest", v(&join_request())),
        (
            "JoinResponse",
            v(&JoinResponse {
                node_id: "8d0f5c3a-2b1e-4c6d-9e7f-0a1b2c3d4e5f".to_owned(),
                cert: "-----BEGIN CERTIFICATE-----\nMIIC\n-----END CERTIFICATE-----\n".to_owned(),
                ca_cert: "-----BEGIN CERTIFICATE-----\nMIID\n-----END CERTIFICATE-----\n"
                    .to_owned(),
            }),
        ),
        (
            "RenewRequest",
            v(&RenewRequest {
                csr:
                    "-----BEGIN CERTIFICATE REQUEST-----\nMIIB\n-----END CERTIFICATE REQUEST-----\n"
                        .to_owned(),
            }),
        ),
        (
            "RenewResponse",
            v(&RenewResponse {
                cert: "-----BEGIN CERTIFICATE-----\nMIIC\n-----END CERTIFICATE-----\n".to_owned(),
            }),
        ),
        (
            "StateResponse",
            v(&state(
                42,
                false,
                vec![cred("c-1", 10_000, 500, 1_766_000_000)],
                vec!["c-2"],
            )),
        ),
        (
            "Report",
            v(&report(
                "4b8e1f2a-9c3d-4e5f-8a7b-6c5d4e3f2a1b",
                1234,
                vec![total("c-1", 100, 200)],
            )),
        ),
        (
            "ErrorBody",
            v(&ErrorBody {
                error: ERROR_NODE_REMOVED.to_owned(),
            }),
        ),
    ]
}

fn v<T: Serialize>(x: &T) -> Value {
    serde_json::to_value(x).unwrap()
}

// --- join token ------------------------------------------------------------

#[test]
fn token_round_trip() {
    let t = JoinToken::new("control.example.org:9443", [0xab; 32], &JOIN_SECRET).unwrap();
    let text = t.encode();
    assert!(text.starts_with("sulam-join1."));
    assert!(!text.contains('='));
    let back = JoinToken::decode(&text).unwrap();
    assert_eq!(back, t);
    assert_eq!(back.secret_bytes(), Some(JOIN_SECRET));
    assert_eq!(
        format_fingerprint(&back.ca_fingerprint),
        format!("sha256:{}", "ab".repeat(32))
    );
}

#[test]
fn token_accepts_ip_addresses_of_control() {
    for addr in ["127.0.0.1:9443", "[::1]:9443"] {
        let t = JoinToken::new(addr, [0; 32], &JOIN_SECRET).unwrap();
        assert_eq!(JoinToken::decode(&t.encode()).unwrap().addr, addr);
    }
}

fn token_from_json(v: Value) -> String {
    format!(
        "{JOIN_TOKEN_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&v).unwrap())
    )
}

#[test]
fn token_strict_parsing() {
    let fp = format!("sha256:{}", "0f".repeat(32));
    let s = URL_SAFE_NO_PAD.encode(JOIN_SECRET);
    let good = json!({"a": "c.example:9443", "f": fp, "s": s});
    assert!(JoinToken::decode(&token_from_json(good.clone())).is_ok());

    let body = token_from_json(good)
        .strip_prefix(JOIN_TOKEN_PREFIX)
        .unwrap()
        .to_owned();
    let e = |t: &str| JoinToken::decode(t).unwrap_err();
    assert_eq!(e(&format!("sulam-join2.{body}")), JoinTokenError::Prefix);
    assert_eq!(e(&format!(" sulam-join1.{body}")), JoinTokenError::Prefix);
    assert_eq!(e(&format!("sulam-join1.{body} ")), JoinTokenError::Base64);
    assert_eq!(e(&format!("sulam-join1.{body}=")), JoinTokenError::Base64);
    assert_eq!(e("sulam-join1.a+b/"), JoinTokenError::Base64);
    assert_eq!(e(&token_from_json(json!([1, 2]))), JoinTokenError::Json);
    assert_eq!(
        e(&token_from_json(json!({"a": "c.example:9443", "f": fp}))),
        JoinTokenError::Json
    );

    let with = |a: &str, f: &str, s: &str| token_from_json(json!({"a": a, "f": f, "s": s}));
    for bad_addr in [
        "c.example",
        "c.example:0",
        "c.example:65536",
        "c.example:+9",
        ":9443",
        "::1:9443",
        "[nothost]:9443",
        "c example:9443",
    ] {
        assert_eq!(
            e(&with(bad_addr, &fp, &s)),
            JoinTokenError::Addr,
            "{bad_addr}"
        );
    }
    for bad_fp in [
        "0f".repeat(32),
        format!("sha1:{}", "0f".repeat(32)),
        format!("sha256:{}", "0F".repeat(32)),
        format!("sha256:{}", "0f".repeat(31)),
        format!("sha256:{}0", "0f".repeat(32)),
        format!("sha256:{}g", "0".repeat(63)),
    ] {
        assert_eq!(
            e(&with("c.example:9443", &bad_fp, &s)),
            JoinTokenError::Fingerprint
        );
    }
    for bad_s in [
        URL_SAFE_NO_PAD.encode([7u8; 31]),
        URL_SAFE_NO_PAD.encode([7u8; 33]),
        format!("{s}="),
        "not base64!".to_owned(),
    ] {
        assert_eq!(
            e(&with("c.example:9443", &fp, &bad_s)),
            JoinTokenError::Secret
        );
    }
}

#[test]
fn token_error_text_has_no_secret() {
    let t = JoinToken::new("c.example:9443", [0; 32], &JOIN_SECRET).unwrap();
    let broken = format!("{}!", t.encode());
    let err = JoinToken::decode(&broken).unwrap_err().to_string();
    assert!(!err.contains(t.secret.expose()));
}

// --- messages --------------------------------------------------------------

#[test]
fn messages_round_trip() {
    let st = state(7, true, vec![cred("c-1", 1, 2, 3)], vec!["c-9"]);
    let back: StateResponse = serde_json::from_value(serde_json::to_value(&st).unwrap()).unwrap();
    assert_eq!(back, st);

    let rp = report("e", 5, vec![total("c-1", 1, 2)]);
    let back: Report = serde_json::from_value(serde_json::to_value(&rp).unwrap()).unwrap();
    assert_eq!(back, rp);

    let jr = join_request();
    let back: JoinRequest = serde_json::from_value(serde_json::to_value(&jr).unwrap()).unwrap();
    assert_eq!(back, jr);
}

#[test]
fn wire_shape_matches_doc() {
    let v =
        serde_json::to_value(state(42, false, vec![cred("c-1", 10, 5, 99)], vec!["c-2"])).unwrap();
    assert_eq!(
        v,
        json!({"rev": 42, "full": false, "server_time": 1_765_600_000_i64,
               "upsert": [{"id": "c-1", "vless_uuid": VLESS_UUID, "hy2_password": HY2_PASSWORD,
                           "cap_bytes": 10, "used_other_bytes": 5, "expires_at": 99}],
               "remove": ["c-2"]})
    );
    let v = serde_json::to_value(report("e", 1, vec![total("c-1", 3, 4)])).unwrap();
    assert_eq!(
        v["totals"][0],
        json!({"id": "c-1", "up": 3, "down": 4, "state": "active"})
    );
    assert_eq!(v["health"]["xray"], "ok");
    assert_eq!(v["health"]["hysteria"], "down");
    assert_eq!(v["health"]["clock"], "skewed");
    assert_eq!(
        v["health"]["endpoints"]["vless"]["reality_public_key"],
        endpoints().vless.reality_public_key
    );
    assert_eq!(
        serde_json::to_value(CredentialState::Capped).unwrap(),
        "capped"
    );
    assert_eq!(
        serde_json::to_value(CredentialState::Expired).unwrap(),
        "expired"
    );
}

#[test]
fn unknown_fields_are_ignored() {
    for (name, mut v) in all_messages() {
        add_unknown(&mut v);
        let ok = match name {
            "JoinRequest" => serde_json::from_value::<JoinRequest>(v).is_ok(),
            "JoinResponse" => serde_json::from_value::<JoinResponse>(v).is_ok(),
            "RenewRequest" => serde_json::from_value::<RenewRequest>(v).is_ok(),
            "RenewResponse" => serde_json::from_value::<RenewResponse>(v).is_ok(),
            "StateResponse" => serde_json::from_value::<StateResponse>(v).is_ok(),
            "Report" => serde_json::from_value::<Report>(v).is_ok(),
            "ErrorBody" => serde_json::from_value::<ErrorBody>(v).is_ok(),
            other => panic!("no decoder for {other}"),
        };
        assert!(ok, "{name} refused an unknown field");
    }
}

/// Adds a field `zz_future` to every object, at every depth.
fn add_unknown(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for x in m.values_mut() {
                add_unknown(x);
            }
            m.insert("zz_future".to_owned(), json!({"x": 1}));
        }
        Value::Array(a) => a.iter_mut().for_each(add_unknown),
        _ => {}
    }
}

#[test]
fn state_lists_default_to_empty() {
    let st: StateResponse =
        serde_json::from_value(json!({"rev": 3, "full": false, "server_time": 1})).unwrap();
    assert!(st.upsert.is_empty() && st.remove.is_empty());
}

// --- secrets ---------------------------------------------------------------

#[test]
fn debug_hides_secrets() {
    let token = JoinToken::new("c.example:9443", [0; 32], &JOIN_SECRET).unwrap();
    let token_secret = token.secret.expose().to_owned();
    let st = state(1, true, vec![cred("c-1", 1, 0, 9)], vec![]);
    let outputs = [
        format!("{token:?}"),
        format!("{token:#?}"),
        format!("{:?}", join_request()),
        format!("{:?}", cred("c-1", 1, 0, 9)),
        format!("{st:#?}"),
        format!("{:?}", Secret::new("plain")),
    ];
    for out in &outputs {
        for secret in [VLESS_UUID, HY2_PASSWORD, token_secret.as_str(), "plain"] {
            assert!(!out.contains(secret), "secret in Debug output: {out}");
        }
        assert!(out.contains("<redacted>"));
    }
    // The id is not secret and stays visible for debugging.
    assert!(outputs[3].contains("c-1"));
}

// --- G6 --------------------------------------------------------------------

/// True if `s` holds something shaped like an IPv4 or IPv6 address.
fn has_ip(s: &str) -> bool {
    // IPv4: four dot-separated groups of 1-3 digits in a run of digits and dots.
    for run in s.split(|c: char| !(c.is_ascii_digit() || c == '.')) {
        let groups: Vec<&str> = run.split('.').collect();
        if groups.windows(4).any(|w| {
            w.iter()
                .all(|g| (1..=3).contains(&g.len()) && g.parse::<u16>().is_ok_and(|n| n <= 255))
        }) {
            return true;
        }
    }
    // IPv6: a run of hex digits, colons and dots with at least two colons,
    // every colon-separated group at most 4 hex digits (the last may be IPv4).
    for run in s.split(|c: char| !(c.is_ascii_hexdigit() || c == ':' || c == '.')) {
        if run.matches(':').count() < 2 {
            continue;
        }
        let groups: Vec<&str> = run.split(':').collect();
        let last = groups.len() - 1;
        if groups.iter().enumerate().all(|(i, g)| {
            (g.len() <= 4 && g.chars().all(|c| c.is_ascii_hexdigit()))
                || (i == last && g.contains('.'))
        }) {
            return true;
        }
    }
    false
}

#[test]
fn ip_detector_works() {
    for yes in [
        "198.51.100.4",
        "from 198.51.100.4:5555",
        "2001:db8::1",
        "[2001:db8::1]:443",
        "::1",
        "::ffff:192.0.2.1",
        "fe80::1%eth0",
    ] {
        assert!(has_ip(yes), "{yes}");
    }
    for no in [
        "0.1.0",
        "sha256:0f0f",
        VLESS_UUID,
        "1765600000",
        "0.4",
        "www.example.com",
        "c-1",
    ] {
        assert!(!has_ip(no), "{no}");
    }
}

/// Keys that would mean a buyer's address, destination or a per-connection record.
const FORBIDDEN_KEYS: &[&str] = &[
    "addr",
    "address",
    "ip",
    "src",
    "source",
    "client",
    "remote",
    "peer",
    "dst",
    "dest",
    "destination",
    "target",
    "domain",
    "dns",
    "query",
    "conn",
    "connection",
    "connections",
    "session",
    "sessions",
    "started_at",
    "connected_at",
    "last_seen",
    "online",
    "streams",
];

/// Collects every key and every string or number (as text) outside any `endpoints` object.
fn walk(v: &Value, path: &str, keys: &mut Vec<String>, leaves: &mut Vec<(String, String)>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                keys.push(k.clone());
                if k == "endpoints" {
                    continue; // the node's own host, allowed
                }
                walk(x, &format!("{path}.{k}"), keys, leaves);
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                walk(x, &format!("{path}[{i}]"), keys, leaves);
            }
        }
        Value::String(s) => leaves.push((path.to_owned(), s.clone())),
        Value::Number(n) => leaves.push((path.to_owned(), n.to_string())),
        _ => {}
    }
}

#[test]
fn g6_no_address_outside_endpoints() {
    let mut saw_endpoint_ip = false;
    for (name, v) in all_messages() {
        let mut keys = Vec::new();
        let mut leaves = Vec::new();
        walk(&v, name, &mut keys, &mut leaves);
        for k in &keys {
            let k = k.to_ascii_lowercase();
            assert!(
                !FORBIDDEN_KEYS.contains(&k.as_str())
                    && !k.ends_with("_ip")
                    && !k.ends_with("_addr")
                    && !k.contains("dest"),
                "{name}: field `{k}` may carry a buyer's address or connection"
            );
        }
        for (path, s) in &leaves {
            assert!(
                !has_ip(s),
                "{path}: IP-shaped value {s:?} outside endpoints"
            );
        }
        // The endpoints themselves do hold IPs in the samples, so the scan above is not vacuous.
        let text = v.to_string();
        if has_ip(&text) {
            saw_endpoint_ip = true;
        }
    }
    assert!(saw_endpoint_ip);
}

/// An IP placed anywhere but `endpoints` is caught.
#[test]
fn g6_check_catches_leak() {
    let mut v = serde_json::to_value(report("e", 1, vec![total("198.51.100.4", 1, 1)])).unwrap();
    let mut keys = Vec::new();
    let mut leaves = Vec::new();
    walk(&v, "Report", &mut keys, &mut leaves);
    assert!(leaves.iter().any(|(_, s)| has_ip(s)));

    v["health"]["xray"] = json!("ok");
    v["totals"][0]["id"] = json!("c-1");
    v["health"]["endpoints"]["vless"]["host"] = json!("2001:db8::9");
    let mut leaves = Vec::new();
    walk(&v, "Report", &mut keys, &mut leaves);
    assert!(!leaves.iter().any(|(_, s)| has_ip(s)));
}

// --- apply_state -----------------------------------------------------------

#[test]
fn apply_partial_upsert_and_remove() {
    let mut local = CredentialMap::new();
    let out = apply_state(
        &mut local,
        0,
        &state(
            1,
            false,
            vec![cred("a", 10, 0, 9), cred("b", 10, 0, 9)],
            vec![],
        ),
    )
    .unwrap();
    assert_eq!(out.rev, 1);
    assert_eq!(out.upserted, vec!["a", "b"]);
    assert!(out.removed.is_empty());

    // Update a, remove b, remove an unknown id (no effect).
    let out = apply_state(
        &mut local,
        1,
        &state(2, false, vec![cred("a", 20, 0, 9)], vec!["b", "zz"]),
    )
    .unwrap();
    assert_eq!(out.rev, 2);
    assert_eq!(out.upserted, vec!["a"]);
    assert_eq!(out.removed, vec!["b"]);
    assert_eq!(local.len(), 1);
    assert_eq!(local["a"].cap_bytes, 20);
}

#[test]
fn apply_is_idempotent() {
    let mut local = CredentialMap::new();
    let st = state(5, false, vec![cred("a", 10, 0, 9)], vec!["b"]);
    apply_state(&mut local, 4, &st).unwrap();
    let before = local.clone();
    let out = apply_state(&mut local, 5, &st).unwrap();
    assert_eq!(local, before);
    assert_eq!(out.rev, 5);
    assert!(out.upserted.is_empty() && out.removed.is_empty());
}

#[test]
fn apply_full_drops_unlisted() {
    let mut local = CredentialMap::new();
    apply_state(
        &mut local,
        0,
        &state(
            3,
            false,
            vec![cred("a", 1, 0, 9), cred("b", 1, 0, 9), cred("c", 1, 0, 9)],
            vec![],
        ),
    )
    .unwrap();
    let out = apply_state(
        &mut local,
        3,
        &state(9, true, vec![cred("b", 1, 0, 9)], vec![]),
    )
    .unwrap();
    assert_eq!(out.rev, 9);
    assert_eq!(out.removed, vec!["a", "c"]);
    assert!(out.upserted.is_empty(), "b was unchanged");
    assert_eq!(local.keys().collect::<Vec<_>>(), vec!["b"]);

    // An empty full state removes everything.
    let out = apply_state(&mut local, 9, &state(10, true, vec![], vec![])).unwrap();
    assert_eq!(out.removed, vec!["b"]);
    assert!(local.is_empty());
}

#[test]
fn apply_full_accepts_lower_rev() {
    // After the control server lost history, a full sync is applied whatever its rev.
    let mut local = CredentialMap::new();
    local.insert("a".to_owned(), cred("a", 1, 0, 9));
    let out = apply_state(
        &mut local,
        50,
        &state(2, true, vec![cred("x", 1, 0, 9)], vec![]),
    )
    .unwrap();
    assert_eq!(out.rev, 2);
    assert_eq!(local.keys().collect::<Vec<_>>(), vec!["x"]);
}

#[test]
fn apply_refuses_stale_partial() {
    let mut local = CredentialMap::new();
    local.insert("a".to_owned(), cred("a", 1, 0, 9));
    let before = local.clone();
    let err = apply_state(&mut local, 50, &state(49, false, vec![], vec!["a"])).unwrap_err();
    assert_eq!(
        err,
        ApplyError::StaleRev {
            applied: 50,
            got: 49
        }
    );
    assert_eq!(local, before);
}

#[test]
fn apply_no_change_answer_keeps_rev() {
    // The 30 s long-poll timeout: same rev, nothing listed.
    let mut local = CredentialMap::new();
    local.insert("a".to_owned(), cred("a", 1, 0, 9));
    let out = apply_state(&mut local, 8, &state(8, false, vec![], vec![])).unwrap();
    assert_eq!(
        out,
        ApplyOutcome {
            rev: 8,
            upserted: vec![],
            removed: vec![]
        }
    );
    assert_eq!(local.len(), 1);
}

// --- credential_state ------------------------------------------------------

#[test]
fn cap_decision() {
    let c = cred("a", 1000, 300, 2_000);
    assert_eq!(
        credential_state(&c, 300, 399, 1_000, 0),
        CredentialState::Active
    );
    assert_eq!(
        credential_state(&c, 300, 400, 1_000, 0),
        CredentialState::Capped
    );
    assert_eq!(
        credential_state(&c, 0, 800, 1_000, 0),
        CredentialState::Capped
    );
    // No overflow on huge counts.
    assert_eq!(
        credential_state(&cred("a", u64::MAX, u64::MAX, 2_000), u64::MAX, 1, 1_000, 0),
        CredentialState::Capped
    );
    // A zero cap is capped at once.
    assert_eq!(
        credential_state(&cred("a", 0, 0, 2_000), 0, 0, 1_000, 0),
        CredentialState::Capped
    );
}

#[test]
fn expiry_decision_uses_offset() {
    let c = cred("a", 1000, 0, 2_000);
    assert_eq!(
        credential_state(&c, 0, 0, 1_999, 0),
        CredentialState::Active
    );
    assert_eq!(
        credential_state(&c, 0, 0, 2_000, 0),
        CredentialState::Expired
    );
    // Local clock 100 s behind the server: expires 100 s earlier locally.
    assert_eq!(
        credential_state(&c, 0, 0, 1_900, 100),
        CredentialState::Expired
    );
    assert_eq!(
        credential_state(&c, 0, 0, 1_899, 100),
        CredentialState::Active
    );
    // Local clock ahead of the server.
    assert_eq!(
        credential_state(&c, 0, 0, 2_050, -100),
        CredentialState::Active
    );
    // Both: expiry wins.
    assert_eq!(
        credential_state(&c, 5_000, 0, 3_000, 0),
        CredentialState::Expired
    );
}

// --- account_report --------------------------------------------------------

fn stored_of(acc: &Accounting) -> BTreeMap<String, StoredTotal> {
    match acc {
        Accounting::Accepted { stored, .. } => stored.iter().cloned().collect(),
        Accounting::Ignored => panic!("ignored"),
    }
}

fn incs(acc: &Accounting) -> Vec<(String, u64, u64)> {
    match acc {
        Accounting::Accepted { increments, .. } => increments
            .iter()
            .map(|i| (i.id.clone(), i.up, i.down))
            .collect(),
        Accounting::Ignored => panic!("ignored"),
    }
}

fn cursor_of(acc: &Accounting) -> NodeCursor {
    match acc {
        Accounting::Accepted { cursor, .. } => cursor.clone(),
        Accounting::Ignored => panic!("ignored"),
    }
}

#[test]
fn accounting_first_report_adds_in_full() {
    let acc = account_report(
        None,
        &BTreeMap::new(),
        &report("e1", 1, vec![total("a", 10, 20)]),
    );
    assert_eq!(incs(&acc), vec![("a".to_owned(), 10, 20)]);
    assert_eq!(
        cursor_of(&acc),
        NodeCursor {
            epoch: "e1".into(),
            seq: 1
        }
    );
}

#[test]
fn accounting_same_epoch_adds_increase() {
    let a1 = account_report(
        None,
        &BTreeMap::new(),
        &report("e1", 1, vec![total("a", 10, 20)]),
    );
    let a2 = account_report(
        Some(&cursor_of(&a1)),
        &stored_of(&a1),
        &report("e1", 2, vec![total("a", 15, 20), total("b", 1, 1)]),
    );
    assert_eq!(
        incs(&a2),
        vec![("a".to_owned(), 5, 0), ("b".to_owned(), 1, 1)]
    );
    assert_eq!(
        stored_of(&a2)["a"],
        StoredTotal {
            epoch: "e1".into(),
            up: 15,
            down: 20
        }
    );
}

#[test]
fn accounting_duplicate_and_old_seq_ignored() {
    let r1 = report("e1", 5, vec![total("a", 10, 20)]);
    let a1 = account_report(None, &BTreeMap::new(), &r1);
    let c = cursor_of(&a1);
    let st = stored_of(&a1);
    assert_eq!(account_report(Some(&c), &st, &r1), Accounting::Ignored);
    assert_eq!(
        account_report(Some(&c), &st, &report("e1", 4, vec![total("a", 99, 99)])),
        Accounting::Ignored
    );
    // Even with the seq check passed, the same totals add nothing.
    let again = account_report(Some(&c), &st, &report("e1", 6, vec![total("a", 10, 20)]));
    assert!(incs(&again).is_empty());
}

#[test]
fn accounting_new_epoch_adds_in_full() {
    let a1 = account_report(
        None,
        &BTreeMap::new(),
        &report("e1", 900, vec![total("a", 1000, 2000)]),
    );
    // Counters lost: new epoch, lower totals, seq starts again.
    let a2 = account_report(
        Some(&cursor_of(&a1)),
        &stored_of(&a1),
        &report("e2", 1, vec![total("a", 3, 4)]),
    );
    assert_eq!(incs(&a2), vec![("a".to_owned(), 3, 4)]);
    assert_eq!(
        cursor_of(&a2),
        NodeCursor {
            epoch: "e2".into(),
            seq: 1
        }
    );
    assert_eq!(stored_of(&a2)["a"].epoch, "e2");
}

#[test]
fn accounting_falling_total_refused() {
    let a1 = account_report(
        None,
        &BTreeMap::new(),
        &report("e1", 1, vec![total("a", 10, 20), total("b", 1, 1)]),
    );
    let a2 = account_report(
        Some(&cursor_of(&a1)),
        &stored_of(&a1),
        &report("e1", 2, vec![total("a", 11, 19), total("b", 2, 2)]),
    );
    let Accounting::Accepted {
        increments,
        stored,
        refused,
        cursor,
    } = a2
    else {
        panic!("ignored");
    };
    assert_eq!(cursor.seq, 2);
    assert_eq!(
        increments,
        vec![Increment {
            id: "b".into(),
            up: 1,
            down: 1
        }]
    );
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].id, "a");
    assert_eq!(
        refused[0].stored,
        StoredTotal {
            epoch: "e1".into(),
            up: 10,
            down: 20
        }
    );
    assert_eq!((refused[0].reported_up, refused[0].reported_down), (11, 19));
    // The refused credential's stored total is not replaced.
    assert!(stored.iter().all(|(id, _)| id != "a"));
}

#[test]
fn endpoints_without_flow_or_pin_still_parse() {
    let json = r#"{"vless":{"host":"h","port":443,"sni":"s","reality_public_key":"k","short_id":"0"},
                   "hy2":{"host":"h","port":443,"sni":"s"}}"#;
    let e: Endpoints = serde_json::from_str(json).unwrap();
    assert_eq!(e.vless.flow, "");
    assert_eq!(e.hy2.pin_sha256, "");
}

#[test]
fn endpoints_of_a_real_node_pass() {
    assert_eq!(endpoints().check(), Ok(()));
    let mut e = endpoints();
    e.vless.host = "node-1.example.org".into();
    e.hy2.host = "[2001:db8::7]".into();
    e.hy2.sni = String::new();
    e.hy2.pin_sha256 = "AB:".repeat(31) + "AB";
    e.vless.short_id = String::new();
    e.vless.flow = String::new();
    assert_eq!(e.check(), Ok(()));
}

#[test]
fn endpoint_hosts_that_break_a_uri_are_refused() {
    let bad = [
        "",
        "evil.example:443?security=none&x=#n\nvless://x@evil.example#node1",
        "evil.example:443",
        "user@evil.example",
        "evil.example/path",
        "evil.example?x",
        "evil.example#frag",
        "evil.example\n",
        "evil example",
        "evil.example.",
        ".evil.example",
        "-evil.example",
        "evil-.example",
        "e%41.example",
        "[203.0.113.7]",
        "[2001:db8::7",
        "1.2.3.999",
        "夜.example",
        &"a".repeat(64),
        &format!("{}.example", ["a"; 127].join(".")),
    ];
    for host in bad {
        let mut e = endpoints();
        e.vless.host = host.to_owned();
        assert_eq!(e.check(), Err(EndpointError::Host), "vless {host:?}");
        let mut e = endpoints();
        e.hy2.host = host.to_owned();
        assert_eq!(e.check(), Err(EndpointError::Host), "hy2 {host:?}");
    }
}

#[test]
fn other_endpoint_fields_are_checked() {
    type Change = fn(&mut Endpoints);
    let cases: Vec<(EndpointError, Change)> = vec![
        (EndpointError::Port, |e| e.vless.port = 0),
        (EndpointError::Port, |e| e.hy2.port = 0),
        (EndpointError::Sni, |e| e.vless.sni = String::new()),
        (EndpointError::Sni, |e| {
            e.vless.sni = "a.example&security=none".into()
        }),
        (EndpointError::Sni, |e| e.hy2.sni = "a.example#x".into()),
        (EndpointError::RealityKey, |e| {
            e.vless.reality_public_key = String::new()
        }),
        (EndpointError::RealityKey, |e| {
            e.vless.reality_public_key = "k&pbk=x".into()
        }),
        (EndpointError::RealityKey, |e| {
            e.vless.reality_public_key = "k".repeat(65)
        }),
        (EndpointError::ShortId, |e| {
            e.vless.short_id = "0123456789abcdef0".into()
        }),
        (EndpointError::ShortId, |e| e.vless.short_id = "zz".into()),
        (EndpointError::Flow, |e| {
            e.vless.flow = "xtls&security=none".into()
        }),
        (EndpointError::Flow, |e| e.vless.flow = "f".repeat(33)),
        (EndpointError::Pin, |e| e.hy2.pin_sha256 = "ab".repeat(31)),
        (EndpointError::Pin, |e| e.hy2.pin_sha256 = "zz".repeat(32)),
        (EndpointError::Pin, |e| {
            e.hy2.pin_sha256 = ":".repeat(40) + &"ab".repeat(32)
        }),
    ];
    for (want, change) in cases {
        let mut e = endpoints();
        change(&mut e);
        assert_eq!(e.check(), Err(want), "{e:?}");
        assert!(want.code().starts_with("bad_endpoint_"));
    }
}

#[test]
fn ip_literals_and_names() {
    assert!(ip_literal("203.0.113.7").is_some());
    assert!(ip_literal("2001:db8::7").is_some());
    assert!(ip_literal("[2001:db8::7]").is_some());
    assert!(ip_literal("[203.0.113.7]").is_none());
    assert!(ip_literal("node.example").is_none());
    assert!(is_dns_name("xn--n3h.example"));
    assert!(is_dns_name("localhost"));
    assert!(!is_dns_name("203.0.113.7"));
    assert!(is_host("203.0.113.7"));
}

fn inc(up: u64, down: u64) -> Increment {
    Increment {
        id: "c".into(),
        up,
        down,
    }
}

#[test]
fn line_rate_bounds_what_a_report_adds() {
    let r = MAX_NODE_BYTES_PER_SEC;
    let slack = LINE_RATE_SLACK_SECS;
    // 60 s since the last counted report: up to 70 s of a full line, per direction.
    assert!(within_line_rate(
        &[inc(r * (60 + slack), r * (60 + slack))],
        60,
        r
    ));
    assert!(!within_line_rate(&[inc(r * (60 + slack) + 1, 0)], 60, r));
    assert!(!within_line_rate(&[inc(0, r * (60 + slack) + 1)], 60, r));
    // Summed over credentials, so spreading it does not help.
    let half = r * (60 + slack) / 2 + 1;
    assert!(!within_line_rate(&[inc(0, half), inc(0, half)], 60, r));
    // A clock that went back counts as no time, not as a negative one.
    assert!(within_line_rate(&[inc(0, r * slack)], -100, r));
    assert!(!within_line_rate(&[inc(0, r * slack + 1)], -100, r));
    // Huge numbers do not wrap.
    assert!(!within_line_rate(
        &[inc(u64::MAX, 0), inc(u64::MAX, 0)],
        60,
        r
    ));
    assert!(within_line_rate(&[inc(1, 1)], i64::MAX, u64::MAX));
    assert!(within_line_rate(&[], 0, r));
}
