//! Limits on receipt pastes (Finding 2 of the 2026-12-18 review).
//!
//! A paste (return page, `POST /api/receipt`, the order page's form) runs
//! `seller-receipt-paste`, which can take seconds, for anyone who has a
//! checkout. So that pastes cannot hold up the order flow:
//! - at most one paste runs per checkout, and at most
//!   [`PER_CHECKOUT_PER_HOUR`] start per checkout in an hour;
//! - all pastes together take from a bucket of [`BUCKET`] that refills one
//!   every [`REFILL_SECS`]; a receipt whose terms hash names no plan of
//!   this shop takes from a much smaller one as well;
//! - at most [`AT_ONCE`] pastes are in hand at once; the rest are answered
//!   "busy" (429) at once;
//! - the `eravon` run of a paste gives way to the order flow's runs
//!   ([`crate::eravon::Eravon::receipt_paste`]), and the order-flow lock is
//!   taken only to record the result.
//!
//! Only checkout hashes and times are kept here, in memory: no address.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

pub const PER_CHECKOUT_PER_HOUR: usize = 6;
pub const BUCKET: f64 = 30.0;
pub const REFILL_SECS: f64 = 30.0;
/// For receipts whose terms hash matches no plan.
pub const UNKNOWN_BUCKET: f64 = 3.0;
pub const UNKNOWN_REFILL_SECS: f64 = 600.0;
pub const AT_ONCE: usize = 2;
/// Checkouts remembered at most; past it, new ones are busy until old
/// entries age out.
pub const REMEMBERED: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    /// A paste for this checkout is running.
    Running,
    /// This checkout's hourly allowance is used up.
    Checkout,
    /// All pastes' allowance is used up for now.
    Shop,
}

struct Bucket {
    level: f64,
    at: i64,
    cap: f64,
    every: f64,
}

impl Bucket {
    fn new(cap: f64, every: f64) -> Bucket {
        Bucket {
            level: cap,
            at: i64::MIN,
            cap,
            every,
        }
    }

    fn take(&mut self, now: i64) -> bool {
        if self.at != i64::MIN {
            #[allow(clippy::cast_precision_loss)]
            let gained = (now - self.at).max(0) as f64 / self.every;
            self.level = (self.level + gained).min(self.cap);
        }
        self.at = now;
        if self.level >= 1.0 {
            self.level -= 1.0;
            true
        } else {
            false
        }
    }
}

#[derive(Default)]
struct Per {
    running: bool,
    starts: VecDeque<i64>,
}

struct State {
    per: HashMap<String, Per>,
    all: Bucket,
    unknown: Bucket,
}

pub struct Gate {
    state: Arc<Mutex<State>>,
    slots: Arc<tokio::sync::Semaphore>,
}

impl Default for Gate {
    fn default() -> Gate {
        Gate {
            state: Arc::new(Mutex::new(State {
                per: HashMap::new(),
                all: Bucket::new(BUCKET, REFILL_SECS),
                unknown: Bucket::new(UNKNOWN_BUCKET, UNKNOWN_REFILL_SECS),
            })),
            slots: Arc::new(tokio::sync::Semaphore::new(AT_ONCE)),
        }
    }
}

/// A paste let through; its checkout's "running" mark and its slot go
/// when it is dropped.
pub struct Ticket {
    state: Arc<Mutex<State>>,
    checkout: Option<String>,
    _slot: tokio::sync::OwnedSemaphorePermit,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if let Some(h) = &self.checkout
            && let Ok(mut s) = self.state.lock()
            && let Some(p) = s.per.get_mut(h)
        {
            p.running = false;
        }
    }
}

impl Gate {
    /// Lets one paste through, for `checkout` (its hash) if given, at
    /// `now`. `known_terms`: its terms hash names a plan of this shop.
    pub fn admit(
        &self,
        checkout: Option<&str>,
        known_terms: bool,
        now: i64,
    ) -> Result<Ticket, Busy> {
        let slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| Busy::Shop)?;
        let mut s = self.state.lock().map_err(|_| Busy::Shop)?;
        if let Some(h) = checkout {
            if !s.per.contains_key(h) && s.per.len() >= REMEMBERED {
                s.per
                    .retain(|_, p| p.running || p.starts.back().is_some_and(|t| now - t < 3_600));
                if s.per.len() >= REMEMBERED {
                    return Err(Busy::Shop);
                }
            }
            let p = s.per.entry(h.to_string()).or_default();
            if p.running {
                return Err(Busy::Running);
            }
            while p.starts.front().is_some_and(|t| now - t >= 3_600) {
                p.starts.pop_front();
            }
            if p.starts.len() >= PER_CHECKOUT_PER_HOUR {
                return Err(Busy::Checkout);
            }
        }
        if !known_terms && !s.unknown.take(now) {
            return Err(Busy::Shop);
        }
        if !s.all.take(now) {
            return Err(Busy::Shop);
        }
        if let Some(h) = checkout {
            let p = s.per.entry(h.to_string()).or_default();
            p.running = true;
            p.starts.push_back(now);
        }
        Ok(Ticket {
            state: self.state.clone(),
            checkout: checkout.map(String::from),
            _slot: slot,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_at_a_time_per_checkout_and_a_few_an_hour() {
        let g = Gate::default();
        let t = g.admit(Some("a"), true, 0).unwrap();
        assert_eq!(g.admit(Some("a"), true, 0).err(), Some(Busy::Running));
        drop(t);
        for _ in 1..PER_CHECKOUT_PER_HOUR {
            drop(g.admit(Some("a"), true, 1).unwrap());
        }
        assert_eq!(g.admit(Some("a"), true, 2).err(), Some(Busy::Checkout));
        // Another checkout is not held up.
        drop(g.admit(Some("b"), true, 2).unwrap());
        // An hour later the first may paste again.
        drop(g.admit(Some("a"), true, 3_601).unwrap());
    }

    #[tokio::test]
    async fn all_pastes_share_a_bucket_and_unknown_terms_a_smaller_one() {
        let g = Gate::default();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = BUCKET as usize;
        for i in 0..n {
            drop(g.admit(Some(&format!("c{i}")), true, 0).unwrap());
        }
        assert_eq!(g.admit(Some("x"), true, 0).err(), Some(Busy::Shop));
        #[allow(clippy::cast_possible_truncation)]
        let later = REFILL_SECS as i64;
        drop(g.admit(Some("x"), true, later).unwrap());

        let g = Gate::default();
        for i in 0..3 {
            drop(g.admit(Some(&format!("u{i}")), false, 0).unwrap());
        }
        assert_eq!(g.admit(Some("u9"), false, 0).err(), Some(Busy::Shop));
        // Receipts for this shop's plans still pass.
        drop(g.admit(Some("k"), true, 0).unwrap());
    }

    #[tokio::test]
    async fn only_a_few_pastes_are_in_hand_at_once() {
        let g = Gate::default();
        let held: Vec<Ticket> = (0..AT_ONCE)
            .map(|i| g.admit(Some(&format!("h{i}")), true, 0).unwrap())
            .collect();
        assert_eq!(g.admit(Some("next"), true, 0).err(), Some(Busy::Shop));
        drop(held);
        drop(g.admit(Some("next"), true, 0).unwrap());
    }
}
