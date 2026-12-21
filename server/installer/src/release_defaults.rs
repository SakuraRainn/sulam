//! The values of release/defaults.toml and release/changeable.toml that the
//! installer uses, checked against the code (docs/design/release.md,
//! "Recording a release in Zikaron"). A change on one side only fails here,
//! so the record of a release cannot drift from its binaries.

use std::collections::BTreeSet;

use toml::{Table, Value};

use crate::config::{self, Config, Limits};
use crate::preflight::Role;
use crate::seller::{opening, plan, split};
use crate::system::nft;

const DEFAULTS: &str = include_str!("../../../release/defaults.toml");
const CHANGEABLE: &str = include_str!("../../../release/changeable.toml");

fn defaults() -> Table {
    toml::from_str(DEFAULTS).expect("release/defaults.toml parses")
}

fn get<'a>(t: &'a Table, path: &str) -> &'a Value {
    let mut parts = path.split('.');
    let mut v = t
        .get(parts.next().unwrap())
        .unwrap_or_else(|| panic!("{path}"));
    for p in parts {
        v = v.get(p).unwrap_or_else(|| panic!("{path}"));
    }
    v
}

fn int(t: &Table, path: &str) -> i64 {
    get(t, path)
        .as_integer()
        .unwrap_or_else(|| panic!("{path}: not a whole number"))
}

fn boolean(t: &Table, path: &str) -> bool {
    get(t, path)
        .as_bool()
        .unwrap_or_else(|| panic!("{path}: not true or false"))
}

#[test]
fn donation() {
    let d = defaults();
    assert_eq!(
        int(&d, "donation.min_bps"),
        i64::from(split::MIN_DONATION_BPS)
    );
    assert_eq!(get(&d, "donation.recipients").as_str(), Some("manifest"));
}

#[test]
fn eravon_terms() {
    let d = defaults();
    assert_eq!(
        int(&d, "terms.delivery_window_secs"),
        i64::from(config::DELIVERY_HOURS_DEFAULT) * 3600
    );
    assert_eq!(
        int(&d, "terms.confirm_window_secs"),
        i64::from(plan::CONFIRM_DAYS) * 86_400
    );
    let levels: Vec<String> = get(&d, "terms.refund_levels_percent")
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_integer().unwrap().to_string())
        .collect();
    let code: Vec<String> = plan::LADDER.iter().map(|(_, p)| p.to_string()).collect();
    assert_eq!(levels, code);
    assert_eq!(levels.last().map(String::as_str), Some("100"));
}

#[test]
fn open_on_payment() {
    let d = defaults();
    assert_eq!(boolean(&d, "opening.open_on_payment"), opening::AUTO_OPEN);
}

#[test]
fn network_defaults() {
    let d = defaults();
    let l = Limits::default();
    assert_eq!(
        int(&d, "network.syn_per_second"),
        i64::from(l.syn_per_second)
    );
    assert_eq!(int(&d, "network.syn_burst"), i64::from(l.syn_burst));
    assert_eq!(
        int(&d, "network.connections_per_source"),
        i64::from(l.connections_per_source)
    );
    // The same defaults when sulam.toml has no [limits].
    assert_eq!(Config::parse("").unwrap().limits, l);

    let site = "127.0.0.1:62792".parse().unwrap();
    for role in [Role::All, Role::Control, Role::Node] {
        let s = nft::script(role, &l, site, nft::Listen::default());
        let ports = get(&d, "network.block_outbound_ports").as_array().unwrap();
        assert!(!ports.is_empty());
        for p in ports {
            let rule = format!(
                "tcp dport {} reject with tcp reset",
                p.as_integer().unwrap()
            );
            assert!(s.contains(&rule), "{role:?}: {rule}");
        }
        assert_eq!(
            s.contains("ct status dnat drop"),
            boolean(&d, "network.drop_forwarded"),
            "{role:?}"
        );
    }
}

#[test]
fn order_limit() {
    let d = defaults();
    assert_eq!(
        int(&d, "plans.order_limit"),
        i64::try_from(config::ORDER_LIMIT_DEFAULT).unwrap()
    );
}

/// The fields serde names when it refuses `probe` as an unknown field:
/// "expected one of `a`, `b`", "expected `a` or `b`" or "expected `a`".
fn fields_of(probe: &str) -> Option<Vec<String>> {
    let e = Config::parse(probe).err()?;
    let (_, list) = e.split_once("unknown field `zzz_probe`, expected ")?;
    let list = list.lines().next().unwrap_or("");
    Some(
        list.split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_string)
            .collect(),
    )
}

/// Every sulam.toml key, as changeable.toml names them: `section.key`, or
/// `section[].key` for a list of tables. `plan` (the older single plan)
/// stands for itself.
fn sulam_toml_keys() -> BTreeSet<String> {
    let sections = fields_of("zzz_probe = 1\n").expect("the top-level keys");
    let mut keys = BTreeSet::new();
    for s in sections {
        let (probe, name) = match s.as_str() {
            "plan" => {
                keys.insert(s.clone());
                continue;
            }
            "plans" | "judges" => (format!("[[{s}]]\nzzz_probe = 1\n"), format!("{s}[]")),
            _ => (format!("[{s}]\nzzz_probe = 1\n"), s.clone()),
        };
        let fields = fields_of(&probe).unwrap_or_else(|| panic!("the keys of [{s}]"));
        for f in fields {
            keys.insert(format!("{name}.{f}"));
        }
    }
    keys
}

#[test]
fn changeable_names_every_sulam_toml_key() {
    let c: Table = toml::from_str(CHANGEABLE).expect("release/changeable.toml parses");
    assert_eq!(c["format"].as_str(), Some("sulam.changeable/1"));
    let d = defaults();

    let mut named = BTreeSet::new();
    for e in c["changeable"].as_array().unwrap() {
        let key = e["key"].as_str().unwrap();
        assert!(
            e["allowed"].as_str().is_some_and(|a| !a.is_empty()),
            "{key}"
        );
        if !key.starts_with("--") {
            assert!(named.insert(key.to_string()), "{key} named twice");
        }
    }
    for e in c["fixed"].as_array().unwrap() {
        let default = e["default"].as_str().unwrap();
        // The fixed value is in defaults.toml.
        get(&d, default);
        assert!(
            e["rule"].as_str().is_some_and(|r| !r.is_empty()),
            "{default}"
        );
        if let Some(setting) = e.get("setting").and_then(Value::as_str) {
            assert!(named.insert(setting.to_string()), "{setting} named twice");
        }
    }

    let keys = sulam_toml_keys();
    // Sanity: the probe found the keys it should.
    for k in [
        "server.name",
        "plans[].order_limit",
        "limits.syn_burst",
        "split.donations",
    ] {
        assert!(keys.contains(k), "{k} not found in {keys:?}");
    }
    let unnamed: Vec<_> = keys.difference(&named).collect();
    assert!(
        unnamed.is_empty(),
        "sulam.toml keys missing from changeable.toml: {unnamed:?}"
    );
    let unknown: Vec<_> = named.difference(&keys).collect();
    assert!(unknown.is_empty(), "not sulam.toml keys: {unknown:?}");
}

#[test]
fn network_and_token_flags_are_the_installers() {
    let c: Table = toml::from_str(CHANGEABLE).unwrap();
    let flags: Vec<&str> = c["changeable"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["key"].as_str())
        .filter(|k| k.starts_with("--"))
        .collect();
    assert_eq!(flags, ["--network", "--token"]);
    for n in sulam_core::Network::ALL {
        assert!(
            c["changeable"][0]["allowed"]
                .as_str()
                .unwrap()
                .contains(n.name()),
            "{}",
            n.name()
        );
    }
    for t in sulam_core::Token::ALL {
        assert!(
            c["changeable"][1]["allowed"]
                .as_str()
                .unwrap()
                .contains(t.name()),
            "{}",
            t.name()
        );
    }
}
