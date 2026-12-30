//! Whether a log service answers Eravon, for `sulam-control queue`.
//!
//! Eravon reads the order list by event alone, and asks such logs only of
//! the chain's log services: when none answers it refuses the read with
//! `E_CHAIN_LOG_INDEX`, or with `E_CHAIN_OVER_ASKS` where the read went to
//! the chain's nodes and none could give the whole range (Eravon v0.1.7
//! CLI-SCHEMA.md:375-376 and `--log-index`, 1539).
//!
//! This reads the answers of the runs the server makes anyway. It asks
//! nothing itself and sends nothing anywhere. It keeps the host, the
//! refusal's name and two times: no order, no address, no URL.
//!
//! What it cannot know: when one service fails and another answers the same
//! read, Eravon v0.1.7 says nothing about it (`Reading.left` is not in the
//! answer of `seller-order-list`, crates/eravon-cli/src/seller/orders.rs).
//! So a broken service beside a good one shows only when some other read of
//! the server was refused.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::eravon::EravonError;

/// The read every new order is found with.
const ORDER_LIST: &str = "seller-order-list";
/// No log service gave the logs.
const LOG_INDEX: &str = "E_CHAIN_LOG_INDEX";
/// No node read the whole range within Eravon's limit on questions.
const OVER_ASKS: &str = "E_CHAIN_OVER_ASKS";
/// How long a refused read other than the order list is remembered: the
/// verb may not run again (an order that ended), so nothing clears it.
const KEEP_SECS: i64 = 86_400;

#[derive(Clone)]
struct Failed {
    since: i64,
    last: i64,
    code: &'static str,
    /// The log services named in the refusal, by host.
    hosts: Vec<String>,
}

#[derive(Default)]
struct State {
    /// The last order list was read.
    list_read: bool,
    failed: BTreeMap<String, Failed>,
}

#[derive(Default)]
pub struct LogServices(Mutex<State>);

impl LogServices {
    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let mut g = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut g)
    }

    /// Takes note of how one run of `verb` ended.
    pub(crate) fn note(&self, now: i64, verb: &str, r: &Result<Value, EravonError>) {
        let code = match r {
            Ok(_) => None,
            Err(e) => match e.name() {
                LOG_INDEX => Some(LOG_INDEX),
                OVER_ASKS => Some(OVER_ASKS),
                // Something else went wrong: nothing learnt about logs.
                _ => return,
            },
        };
        self.with(|s| {
            if verb == ORDER_LIST {
                s.list_read = code.is_none();
            }
            let Some(code) = code else {
                s.failed.remove(verb);
                return;
            };
            let hosts = match r {
                // OVER_ASKS names the chain's nodes, not a log service.
                Err(EravonError::Refused { detail, .. }) if code == LOG_INDEX => hosts_in(detail),
                _ => Vec::new(),
            };
            let since = s.failed.get(verb).map_or(now, |f| f.since);
            s.failed.insert(
                verb.into(),
                Failed {
                    since,
                    last: now,
                    code,
                    hosts,
                },
            );
        });
    }

    /// For `sulam-control queue`: `orders_read` (null before the first
    /// read), and while a read fails `failed` and `warning`.
    pub fn status(&self, now: i64) -> Value {
        self.with(|s| {
            s.failed
                .retain(|verb, f| verb == ORDER_LIST || now - f.last < KEEP_SECS);
            let list = s.failed.get(ORDER_LIST);
            let read = match list {
                Some(_) => Some(false),
                None => s.list_read.then_some(true),
            };
            // The order list's own failure is the one that matters.
            let Some(f) = list.or_else(|| s.failed.values().max_by_key(|f| f.last)) else {
                return json!({"orders_read": read});
            };
            let who = match f.hosts.as_slice() {
                [] => "No log service answers Eravon".to_string(),
                l => format!("A log service does not answer Eravon ({})", l.join(", ")),
            };
            let then = if list.is_some() {
                "The order list cannot be read, so new orders are not seen, and deliveries, \
                 unlocks and refunds may stop until it can be. If it lasts, add a log service of \
                 your own: eravon.log_index_urls in sulam.toml, then `sudo sulam install \
                 --resume`"
            } else if read == Some(true) {
                "The order list is still read, so orders go on"
            } else {
                "Whether the order list can be read is not known yet"
            };
            json!({
                "orders_read": read,
                "failed": {"since": f.since, "last": f.last, "hosts": f.hosts, "code": f.code},
                "warning": format!("{who}, since {}. {then}.", crate::util::utc_minute(f.since)),
            })
        })
    }
}

/// The log services a refusal names, `<url> <what it said>` joined by `;`:
/// scheme and host. What a service said may hold a URL too; it is not one of
/// them.
fn hosts_in(detail: &str) -> Vec<String> {
    let mut all = Vec::new();
    for part in detail.split(';') {
        let Some(at) = part.find("http://").or_else(|| part.find("https://")) else {
            continue;
        };
        let cut = sulam_core::urls::host_only(&part[at..]);
        let host = cut.split_whitespace().next().unwrap_or("").to_string();
        if !all.contains(&host) {
            all.push(host);
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use sulam_core::refusal::Members;

    const T: i64 = 1_700_000_000;

    fn refused(name: &str, detail: &str) -> Result<Value, EravonError> {
        Err(EravonError::Refused {
            exit: 4,
            reason: "E_V_DOWN".into(),
            down_token: Some(name.into()),
            tx_hash: None,
            detail: detail.into(),
            members: Members::default(),
        })
    }

    #[test]
    fn an_order_list_not_read_warns_until_it_is_read() {
        let l = LogServices::default();
        assert_eq!(l.status(T), json!({"orders_read": null}));
        l.note(T, ORDER_LIST, &Ok(json!({})));
        assert_eq!(l.status(T), json!({"orders_read": true}));
        let detail = "A2 \u{8bf4} E_CHAIN_LOG_INDEX:\u{65e5}\u{5fd7}:https://a.example/TOKEN \
                      HTTP 500 see https://help.example/TOKEN;https://b.example:8443 BEHIND 63";
        l.note(T + 60, ORDER_LIST, &refused(LOG_INDEX, detail));
        l.note(T + 120, ORDER_LIST, &refused(LOG_INDEX, detail));
        let v = l.status(T + 2 * KEEP_SECS);
        assert_eq!(v["orders_read"], false);
        assert_eq!(
            v["failed"],
            json!({"since": T + 60, "last": T + 120, "code": LOG_INDEX,
                "hosts": ["https://a.example", "https://b.example:8443"]})
        );
        let w = v["warning"].as_str().unwrap();
        assert!(w.contains("cannot be read") && w.contains("log_index_urls"));
        assert!(w.contains("(https://a.example, https://b.example:8443), since 2023-11-14 22:14"));
        assert!(!v.to_string().contains("TOKEN"), "{v}");
        // Another kind of failure says nothing about logs.
        l.note(T + 130, ORDER_LIST, &refused("E_STORE_LOCKED", ""));
        assert_eq!(l.status(T + 130)["orders_read"], false);
        l.note(T + 180, ORDER_LIST, &Ok(json!({})));
        assert_eq!(l.status(T + 180), json!({"orders_read": true}));
    }

    #[test]
    fn nodes_that_refuse_the_range_are_not_named_as_log_services() {
        let l = LogServices::default();
        let detail = "https://node.example eth_getLogs OVER_ASKS 256";
        l.note(T, ORDER_LIST, &refused(OVER_ASKS, detail));
        let v = l.status(T);
        assert_eq!(v["orders_read"], false);
        assert_eq!(v["failed"]["hosts"], json!([]));
        let w = v["warning"].as_str().unwrap();
        assert!(w.starts_with("No log service answers"), "{w}");
    }

    #[test]
    fn another_read_refused_is_a_smaller_warning_while_the_list_is_read() {
        let l = LogServices::default();
        l.note(
            T,
            "seller-watch",
            &refused(LOG_INDEX, "x:https://a.example no"),
        );
        assert_eq!(l.status(T)["orders_read"], Value::Null);
        l.note(T + 1, ORDER_LIST, &Ok(json!({})));
        let v = l.status(T + 1);
        assert_eq!(v["orders_read"], true);
        assert!(v["warning"].as_str().unwrap().contains("orders go on"));
        // Cleared by a good read of the same kind, or after a day.
        assert_eq!(l.status(T + KEEP_SECS), json!({"orders_read": true}));
        l.note(T, "seller-watch", &refused(LOG_INDEX, ""));
        l.note(T + 2, "seller-watch", &Ok(json!({})));
        assert_eq!(l.status(T + 2), json!({"orders_read": true}));
    }
}
