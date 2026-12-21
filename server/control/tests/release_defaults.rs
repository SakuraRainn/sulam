//! The values of release/defaults.toml the control server uses, checked
//! against the code (docs/design/release.md, "Recording a release in
//! Zikaron"). A change on one side only fails here, so the record of a
//! release cannot drift from its binaries.

use sulam_control::{config, helper, store};
use toml::{Table, Value};

const DEFAULTS: &str = include_str!("../../../release/defaults.toml");

fn get<'a>(t: &'a Table, path: &str) -> &'a Value {
    let (section, key) = path.split_once('.').unwrap();
    t.get(section)
        .and_then(|s| s.get(key))
        .unwrap_or_else(|| panic!("{path}"))
}

fn defaults() -> Table {
    toml::from_str(DEFAULTS).expect("release/defaults.toml parses")
}

#[test]
fn confirm_window() {
    let d = defaults();
    assert_eq!(
        get(&d, "terms.confirm_window_secs").as_integer(),
        Some(config::REFUND_WINDOW_SECS)
    );
}

#[test]
fn trial_cap() {
    let d = defaults();
    let cap = get(&d, "trial.cap_percent").as_integer().unwrap();
    assert_eq!(u64::try_from(cap).unwrap(), config::TRIAL_CAP_PERCENT);
    let plan = 100 * config::BYTES_PER_GB;
    assert_eq!(
        store::trial_cap(plan),
        plan / 100 * config::TRIAL_CAP_PERCENT
    );
}

#[test]
fn fixed_behaviour() {
    // No setting turns these off; the behaviour is tested in
    // tests/trial_nodes.rs (trial nodes only until release) and in
    // tests/flow.rs and tests/screening.rs (screening before opening, and
    // pastes stopped while "Open on payment" is on).
    let d = defaults();
    assert_eq!(get(&d, "trial.trial_nodes_only").as_bool(), Some(true));
    assert_eq!(
        get(&d, "opening.screen_before_opening").as_bool(),
        Some(true)
    );
    assert_eq!(get(&d, "opening.open_on_payment").as_bool(), Some(false));
}

#[test]
fn helper_verbs() {
    let d = defaults();
    let file: Vec<&str> = get(&d, "seller_key.helper_verbs")
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(file, helper::verbs());
}
