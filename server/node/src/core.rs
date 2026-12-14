//! The node's bookkeeping, without any I/O: credentials, counters, caps,
//! expiry and the 7-day rule (docs/design/protocol.md#enforcement and
//! #decisions). The run loop ([`crate::run`]) feeds it answers, counter reads
//! and the time, and carries out what it decides.

use std::collections::{BTreeMap, BTreeSet};

use sulam_core::protocol::{
    ApplyError, ApplyOutcome, Credential, CredentialMap, CredentialState, Health, Report,
    StateResponse, Total, apply_state, credential_state,
};

use crate::store::{CounterEntry, Counters, StateFile};

/// Over this much clock skew the node reports `health.clock: "skewed"`
/// (docs/design/protocol.md#failure-behaviour).
pub const MAX_SKEW_SECS: i64 = 300;

/// Bytes one credential used since the last read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub id: String,
    pub up: u64,
    pub down: u64,
}

#[derive(Debug, Clone)]
pub struct Core {
    pub creds: CredentialMap,
    pub applied_rev: u64,
    pub clock_offset: i64,
    pub last_contact: i64,
    pub counters: Counters,
    pub offline_limit_secs: i64,
}

/// What [`Core::evaluate`] found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Evaluation {
    /// Credentials that may be used now.
    pub enabled: Vec<Credential>,
    /// Credentials that just became capped or expired: report at once.
    pub newly_limited: Vec<String>,
}

impl Core {
    /// From the files. A state without a last contact (new or lost) starts
    /// the 7-day count now.
    pub fn new(state: StateFile, counters: Counters, offline_limit_secs: i64, now: i64) -> Core {
        Core {
            creds: state
                .credentials
                .into_iter()
                .map(|c| (c.id.clone(), c))
                .collect(),
            applied_rev: state.applied_rev,
            clock_offset: state.clock_offset,
            last_contact: if state.last_contact == 0 {
                now
            } else {
                state.last_contact
            },
            counters,
            offline_limit_secs,
        }
    }

    pub fn state_file(&self) -> StateFile {
        StateFile {
            applied_rev: self.applied_rev,
            last_contact: self.last_contact,
            clock_offset: self.clock_offset,
            credentials: self.creds.values().cloned().collect(),
        }
    }

    /// Applies a state answer received at `local_now`. The caller writes
    /// `state.json` before asking again.
    pub fn apply(
        &mut self,
        resp: &StateResponse,
        local_now: i64,
    ) -> Result<ApplyOutcome, ApplyError> {
        self.contact(local_now);
        self.clock_offset = resp.server_time - local_now;
        let out = apply_state(&mut self.creds, self.applied_rev, resp)?;
        self.applied_rev = out.rev;
        for id in &out.removed {
            if let Some(e) = self.counters.totals.get_mut(id) {
                e.gone = true;
                e.final_reported = false;
            }
        }
        for id in &out.upserted {
            if let Some(e) = self.counters.totals.get_mut(id) {
                e.gone = false;
                e.final_reported = false;
            }
        }
        Ok(out)
    }

    /// The control server answered at `local_now`.
    pub fn contact(&mut self, local_now: i64) {
        self.last_contact = self.last_contact.max(local_now);
    }

    pub fn clock_skewed(&self) -> bool {
        self.clock_offset.abs() > MAX_SKEW_SECS
    }

    /// Decision 3: not reached the control server for the limit (7 days).
    pub fn offline(&self, now: i64) -> bool {
        now.saturating_sub(self.last_contact) > self.offline_limit_secs
    }

    /// Adds what Xray and Hysteria counted since the last read. An ID that is
    /// not known (removed earlier) still gets its bytes, as a removed entry.
    pub fn add(&mut self, deltas: &[Delta]) {
        for d in deltas {
            if d.up == 0 && d.down == 0 {
                continue;
            }
            let known = self.creds.contains_key(&d.id);
            let e = self
                .counters
                .totals
                .entry(d.id.clone())
                .or_insert(CounterEntry {
                    up: 0,
                    down: 0,
                    state: CredentialState::Active,
                    gone: !known,
                    final_reported: false,
                });
            e.up = e.up.saturating_add(d.up);
            e.down = e.down.saturating_add(d.down);
            e.final_reported = false;
        }
    }

    /// Works out each credential's state at `now` (the node's clock; the
    /// clock offset is applied for expiry) and which may be used.
    pub fn evaluate(&mut self, now: i64) -> Evaluation {
        let offline = self.offline(now);
        let mut out = Evaluation::default();
        for cred in self.creds.values() {
            let e = self
                .counters
                .totals
                .entry(cred.id.clone())
                .or_insert(CounterEntry {
                    up: 0,
                    down: 0,
                    state: CredentialState::Active,
                    gone: false,
                    final_reported: false,
                });
            let st = credential_state(cred, e.up, e.down, now, self.clock_offset);
            if e.state == CredentialState::Active && st != CredentialState::Active {
                out.newly_limited.push(cred.id.clone());
            }
            e.state = st;
            if st == CredentialState::Active && !offline {
                out.enabled.push(cred.clone());
            }
        }
        out
    }

    /// Builds the next report. Removed credentials are included until their
    /// final totals were accepted once. Returns the report and the removed
    /// entries it carries, for [`Core::report_accepted`].
    pub fn build_report(&mut self, version: &str, health: Health) -> (Report, Vec<Total>) {
        self.counters.seq += 1;
        let mut totals = Vec::new();
        let mut gone = Vec::new();
        for (id, e) in &self.counters.totals {
            if e.gone && e.final_reported {
                continue;
            }
            let t = Total {
                id: id.clone(),
                up: e.up,
                down: e.down,
                state: e.state,
            };
            if e.gone {
                gone.push(t.clone());
            }
            totals.push(t);
        }
        let report = Report {
            epoch: self.counters.epoch.clone(),
            seq: self.counters.seq,
            applied_rev: self.applied_rev,
            version: version.to_owned(),
            totals,
            health,
        };
        (report, gone)
    }

    /// The control server accepted a report that carried `gone`.
    pub fn report_accepted(&mut self, gone: &[Total], local_now: i64) {
        self.contact(local_now);
        for t in gone {
            if let Some(e) = self.counters.totals.get_mut(&t.id)
                && e.gone
                && e.up == t.up
                && e.down == t.down
            {
                e.final_reported = true;
            }
        }
    }
}

/// Users to add to and remove from Xray so that it holds exactly `enabled`.
/// `current` is what Xray holds: `id` (its `email`) → VLESS UUID.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct XrayPlan {
    pub add: Vec<(String, String)>,
    pub remove: Vec<String>,
}

pub fn xray_plan(current: &BTreeMap<String, String>, enabled: &[Credential]) -> XrayPlan {
    let mut plan = XrayPlan::default();
    let want: BTreeMap<&str, &str> = enabled
        .iter()
        .map(|c| (c.id.as_str(), c.vless_uuid.expose()))
        .collect();
    for (id, uuid) in current {
        match want.get(id.as_str()) {
            Some(w) if *w == uuid => {}
            // Gone, or its UUID changed: remove (and add again below).
            _ => plan.remove.push(id.clone()),
        }
    }
    for (id, uuid) in &want {
        if current.get(*id).map(String::as_str) != Some(*uuid) {
            plan.add.push(((*id).to_owned(), (*uuid).to_owned()));
        }
    }
    plan
}

/// Hysteria: who to kick. Credentials that were usable before and are not
/// now, and any not usable that still moved bytes in the last read (a kick
/// closes one connection of the user: extras/trafficlogger/http.go).
pub fn hysteria_kicks(
    before: &BTreeSet<String>,
    enabled: &[Credential],
    hy_deltas: &[Delta],
) -> Vec<String> {
    let now: BTreeSet<&str> = enabled.iter().map(|c| c.id.as_str()).collect();
    let mut kick: BTreeSet<String> = before
        .iter()
        .filter(|id| !now.contains(id.as_str()))
        .cloned()
        .collect();
    for d in hy_deltas {
        if (d.up > 0 || d.down > 0) && !now.contains(d.id.as_str()) {
            kick.insert(d.id.clone());
        }
    }
    kick.into_iter().collect()
}

/// Xray: whether a user that is no longer in Xray still moved bytes.
/// Removing a VLESS user does not close its open connections
/// (proxy/vless/inbound/inbound.go `RemoveUser`), so the run loop then
/// restarts Xray.
pub fn xray_lingering(xray_users: &BTreeMap<String, String>, xray_deltas: &[Delta]) -> bool {
    xray_deltas
        .iter()
        .any(|d| (d.up > 0 || d.down > 0) && !xray_users.contains_key(&d.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sulam_core::protocol::{
        ClockStatus, Endpoints, Hy2Endpoint, Secret, ServiceStatus, VlessEndpoint,
    };

    const NOW: i64 = 1_765_600_000;
    const DAY: i64 = 86_400;

    pub fn cred(id: &str, cap: u64, expires_at: i64) -> Credential {
        Credential {
            id: id.into(),
            vless_uuid: Secret::new(format!("uuid-{id}")),
            hy2_password: Secret::new(format!("pw-{id}")),
            cap_bytes: cap,
            used_other_bytes: 0,
            expires_at,
        }
    }

    fn core() -> Core {
        Core::new(StateFile::default(), Counters::new(), 7 * DAY, NOW)
    }

    fn full(rev: u64, creds: Vec<Credential>) -> StateResponse {
        StateResponse {
            rev,
            full: true,
            server_time: NOW,
            upsert: creds,
            remove: vec![],
        }
    }

    fn health() -> Health {
        Health {
            xray: ServiceStatus::Ok,
            hysteria: ServiceStatus::Ok,
            clock: ClockStatus::Ok,
            load1: 0.0,
            mem_pct: 0,
            cert_expires_at: 0,
            endpoints: Endpoints {
                vless: VlessEndpoint {
                    host: "h".into(),
                    port: 443,
                    sni: "s".into(),
                    reality_public_key: "k".into(),
                    short_id: "0".into(),
                    flow: crate::xray::FLOW.into(),
                },
                hy2: Hy2Endpoint {
                    host: "h".into(),
                    port: 443,
                    sni: "h".into(),
                    pin_sha256: String::new(),
                },
            },
        }
    }

    fn ids(v: &[Credential]) -> Vec<&str> {
        v.iter().map(|c| c.id.as_str()).collect()
    }

    /// The cap holds with no control server at all: only counter reads and
    /// the clock go in.
    #[test]
    fn caps_without_the_control_server() {
        let mut c = core();
        c.apply(
            &full(
                1,
                vec![cred("a", 1000, NOW + DAY), cred("b", 1000, NOW + DAY)],
            ),
            NOW,
        )
        .unwrap();
        assert_eq!(ids(&c.evaluate(NOW).enabled), ["a", "b"]);
        c.add(&[Delta {
            id: "a".into(),
            up: 600,
            down: 399,
        }]);
        let ev = c.evaluate(NOW + 5);
        assert_eq!(ids(&ev.enabled), ["a", "b"]);
        assert!(ev.newly_limited.is_empty());
        c.add(&[Delta {
            id: "a".into(),
            up: 0,
            down: 1,
        }]);
        let ev = c.evaluate(NOW + 10);
        assert_eq!(ids(&ev.enabled), ["b"]);
        assert_eq!(ev.newly_limited, ["a"]);
        assert_eq!(c.counters.totals["a"].state, CredentialState::Capped);
        // Reported once, not again.
        assert!(c.evaluate(NOW + 15).newly_limited.is_empty());
        // Use on other nodes counts too.
        let mut b = cred("b", 1000, NOW + DAY);
        b.used_other_bytes = 1000;
        c.apply(
            &StateResponse {
                rev: 2,
                full: false,
                server_time: NOW,
                upsert: vec![b],
                remove: vec![],
            },
            NOW,
        )
        .unwrap();
        assert!(c.evaluate(NOW + 20).enabled.is_empty());
    }

    #[test]
    fn a_higher_cap_turns_a_credential_back_on() {
        let mut c = core();
        c.apply(&full(1, vec![cred("a", 10, NOW + DAY)]), NOW)
            .unwrap();
        c.add(&[Delta {
            id: "a".into(),
            up: 10,
            down: 0,
        }]);
        assert!(c.evaluate(NOW).enabled.is_empty());
        let resp = StateResponse {
            rev: 2,
            full: false,
            server_time: NOW,
            upsert: vec![cred("a", 100, NOW + DAY)],
            remove: vec![],
        };
        c.apply(&resp, NOW).unwrap();
        assert_eq!(ids(&c.evaluate(NOW).enabled), ["a"]);
        assert_eq!(c.counters.totals["a"].state, CredentialState::Active);
    }

    #[test]
    fn expiry_uses_the_clock_offset() {
        let mut c = core();
        let mut resp = full(1, vec![cred("a", 1000, NOW + 100)]);
        // The control server's clock is 200 s ahead of ours.
        resp.server_time = NOW + 200;
        c.apply(&resp, NOW).unwrap();
        assert_eq!(c.clock_offset, 200);
        let ev = c.evaluate(NOW);
        assert!(ev.enabled.is_empty());
        assert_eq!(c.counters.totals["a"].state, CredentialState::Expired);
        assert!(!c.clock_skewed());
        resp.server_time = NOW + 301;
        c.apply(&resp, NOW).unwrap();
        assert!(c.clock_skewed());
    }

    /// Decision 3: after 7 days without the control server, nothing is
    /// served; the first answer turns everything back on.
    #[test]
    fn seven_days_offline_stops_serving() {
        let mut c = core();
        c.apply(&full(1, vec![cred("a", 1000, NOW + 30 * DAY)]), NOW)
            .unwrap();
        assert_eq!(ids(&c.evaluate(NOW + 7 * DAY).enabled), ["a"]);
        assert!(c.evaluate(NOW + 7 * DAY + 1).enabled.is_empty());
        // Not reported as capped or expired: it is the node that is cut off.
        assert_eq!(c.counters.totals["a"].state, CredentialState::Active);
        c.apply(
            &full(1, vec![cred("a", 1000, NOW + 30 * DAY)]),
            NOW + 8 * DAY,
        )
        .unwrap();
        assert_eq!(ids(&c.evaluate(NOW + 8 * DAY).enabled), ["a"]);
        // A report accepted counts as contact too.
        c.report_accepted(&[], NOW + 15 * DAY);
        assert_eq!(ids(&c.evaluate(NOW + 15 * DAY).enabled), ["a"]);
    }

    #[test]
    fn full_sync_drops_unlisted_and_keeps_their_totals() {
        let mut c = core();
        c.apply(
            &full(
                1,
                vec![cred("a", 1000, NOW + DAY), cred("b", 1000, NOW + DAY)],
            ),
            NOW,
        )
        .unwrap();
        c.add(&[Delta {
            id: "b".into(),
            up: 3,
            down: 4,
        }]);
        c.evaluate(NOW);
        let out = c
            .apply(&full(5, vec![cred("a", 1000, NOW + DAY)]), NOW)
            .unwrap();
        assert_eq!(out.removed, ["b"]);
        assert_eq!(ids(&c.evaluate(NOW).enabled), ["a"]);
        assert!(c.counters.totals["b"].gone);
        // b's final totals are reported once, then no more.
        let (r, gone) = c.build_report("0", health());
        assert_eq!(r.seq, 1);
        assert!(
            r.totals
                .iter()
                .any(|t| t.id == "b" && t.up == 3 && t.down == 4)
        );
        c.report_accepted(&gone, NOW);
        let (r, _) = c.build_report("0", health());
        assert_eq!(r.seq, 2);
        assert!(r.totals.iter().all(|t| t.id != "b"));
        // Back again: its totals carry on and never go down under this epoch.
        c.apply(
            &full(
                6,
                vec![cred("a", 1000, NOW + DAY), cred("b", 1000, NOW + DAY)],
            ),
            NOW,
        )
        .unwrap();
        let (r, _) = c.build_report("0", health());
        assert!(r.totals.iter().any(|t| t.id == "b" && t.up == 3));
    }

    #[test]
    fn bytes_after_the_final_report_are_reported_again() {
        let mut c = core();
        c.apply(&full(1, vec![cred("a", 1000, NOW + DAY)]), NOW)
            .unwrap();
        c.apply(&full(2, vec![]), NOW).unwrap();
        c.add(&[Delta {
            id: "a".into(),
            up: 1,
            down: 0,
        }]);
        let (_, gone) = c.build_report("0", health());
        // More bytes arrive before the answer: not marked final.
        c.add(&[Delta {
            id: "a".into(),
            up: 1,
            down: 0,
        }]);
        c.report_accepted(&gone, NOW);
        let (r, _) = c.build_report("0", health());
        assert!(r.totals.iter().any(|t| t.id == "a" && t.up == 2));
    }

    #[test]
    fn xray_plan_converges() {
        let mut current = BTreeMap::new();
        current.insert("a".to_string(), "uuid-a".to_string());
        current.insert("b".to_string(), "old".to_string());
        current.insert("c".to_string(), "uuid-c".to_string());
        let enabled = vec![cred("a", 1, NOW), cred("b", 1, NOW), cred("d", 1, NOW)];
        let p = xray_plan(&current, &enabled);
        assert_eq!(p.remove, ["b", "c"]);
        assert_eq!(
            p.add,
            [
                ("b".to_string(), "uuid-b".to_string()),
                ("d".to_string(), "uuid-d".to_string())
            ]
        );
        assert_eq!(xray_plan(&BTreeMap::new(), &[]), XrayPlan::default());
    }

    #[test]
    fn kicks_and_lingering() {
        let before: BTreeSet<String> = ["a", "b"].iter().map(|s| s.to_string()).collect();
        let enabled = vec![cred("a", 1, NOW)];
        let d = vec![
            Delta {
                id: "c".into(),
                up: 1,
                down: 0,
            },
            Delta {
                id: "a".into(),
                up: 1,
                down: 0,
            },
        ];
        assert_eq!(hysteria_kicks(&before, &enabled, &d), ["b", "c"]);
        let mut users = BTreeMap::new();
        users.insert("a".to_string(), "u".to_string());
        assert!(!xray_lingering(&users, &d[1..]));
        assert!(xray_lingering(&users, &d));
        assert!(!xray_lingering(
            &users,
            &[Delta {
                id: "z".into(),
                up: 0,
                down: 0
            }]
        ));
    }
}
