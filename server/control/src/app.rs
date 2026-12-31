//! The running control server's shared state.

use std::sync::Arc;

use tokio::sync::{Mutex, MutexGuard, watch};

use crate::config::Config;
use crate::eravon::Eravon;
use crate::pki::Pki;
use crate::store::{Data, Store};
use crate::util::{self, Clock};

pub struct App {
    pub cfg: Config,
    pub clock: Arc<Clock>,
    pub pki: Pki,
    pub eravon: Eravon,
    /// Seals checkout secrets (`checkout.rs`).
    pub checkout_key: crate::checkout::Key,
    /// Limits on receipt pastes (`paste.rs`).
    pub pastes: crate::paste::Gate,
    /// Eravon's "Open on payment", read daily (`opening.rs`).
    pub open_check: crate::opening::OpenCheck,
    /// The named judges and guilds, checked daily (`judges.rs`).
    pub judge_check: crate::judges::JudgeCheck,
    /// The seller key's allowance and balance, read daily (`deposits.rs`).
    pub deposit_check: crate::deposits::DepositCheck,
    /// The payout address, read daily (`paycheck.rs`).
    pub payout_check: crate::paycheck::PayoutCheck,
    store: Store,
    data: Mutex<Data>,
    rev_tx: watch::Sender<u64>,
    /// One order-flow step at a time (watcher and API), so no transaction
    /// is built twice for one order.
    flow: Mutex<()>,
    /// `true` once the server stops ([`App::drain`]).
    stop_tx: watch::Sender<bool>,
}

impl App {
    /// Opens the state (making the CA and listener certificate if missing).
    pub fn open(cfg: Config, clock: Arc<Clock>) -> Result<Arc<App>, String> {
        util::private_dir(&cfg.state_dir)
            .map_err(|e| format!("cannot make {}: {e}", cfg.state_dir.display()))?;
        let pki = Pki::ensure(&cfg.pki_dir, &cfg.mgmt_addr, clock.now())?;
        let checkout_key = crate::checkout::Key::load_or_make(&cfg.state_dir)?;
        let store = Store::new(&cfg.state_dir);
        let mut data = store.load()?;
        data.counting_since.get_or_insert(clock.now());
        store.save(&data)?;
        let eravon = Eravon::new(cfg.eravon.clone(), &cfg.state_dir, clock.clone())
            .map_err(|e| format!("cannot make the eravon work folder: {e}"))?;
        if let Some(on) = data.send {
            eravon.set_send(on);
        }
        let (rev_tx, _) = watch::channel(data.rev);
        Ok(Arc::new(App {
            cfg,
            clock,
            pki,
            eravon,
            checkout_key,
            pastes: crate::paste::Gate::default(),
            open_check: crate::opening::OpenCheck::default(),
            judge_check: crate::judges::JudgeCheck::default(),
            deposit_check: crate::deposits::DepositCheck::default(),
            payout_check: crate::paycheck::PayoutCheck::default(),
            store,
            data: Mutex::new(data),
            rev_tx,
            flow: Mutex::new(()),
            stop_tx: watch::channel(false).0,
        }))
    }

    /// The turn for one order-flow step (watcher and API), or `None` once
    /// the server is stopping: no new step starts then.
    pub async fn flow_step(&self) -> Option<MutexGuard<'_, ()>> {
        let g = self.flow.lock().await;
        (!self.stopping()).then_some(g)
    }

    pub fn stopping(&self) -> bool {
        *self.stop_tx.borrow()
    }

    /// Wakes when the server starts stopping.
    pub fn stop_watch(&self) -> watch::Receiver<bool> {
        self.stop_tx.subscribe()
    }

    /// Stops starting work: no new order-flow step and no new `eravon`
    /// run. Then waits, at most `wait`, for the step that is running to
    /// end and record its result. `true` if it ended in time (or none was
    /// running); then no step runs any more.
    pub async fn drain(&self, wait: std::time::Duration) -> bool {
        self.eravon.stop();
        self.stop_tx.send_replace(true);
        // Steps queued before this one take their turn, see `stopping` and
        // return at once; the one running finishes first.
        tokio::time::timeout(wait, self.flow.lock()).await.is_ok()
    }

    pub fn now(&self) -> i64 {
        self.clock.now()
    }

    pub async fn read<R>(&self, f: impl FnOnce(&Data) -> R) -> R {
        let d = self.data.lock().await;
        f(&d)
    }

    /// Changes the state and writes it to disk before anyone sees the
    /// change. On a write failure the change is rolled back.
    pub async fn write<R>(&self, f: impl FnOnce(&mut Data) -> R) -> Result<R, String> {
        let mut d = self.data.lock().await;
        let before = d.clone();
        let r = f(&mut d);
        if let Err(e) = self.store.save(&d) {
            *d = before;
            crate::log::line(&format!("store write failed: {e}"));
            return Err(e);
        }
        if *self.rev_tx.borrow() != d.rev {
            self.rev_tx.send_replace(d.rev);
        }
        Ok(r)
    }

    /// Wakes long polls when `rev` changes.
    pub fn rev_watch(&self) -> watch::Receiver<u64> {
        self.rev_tx.subscribe()
    }

    pub fn store_path(&self) -> &std::path::Path {
        self.store.path()
    }

    /// Folder holding the link delivered for an order (the `seller-claim` manifest folder).
    pub fn delivery_dir(&self, order_id: &str) -> std::path::PathBuf {
        self.cfg
            .state_dir
            .join("deliveries")
            .join(util::sha256_hex(order_id.as_bytes()))
    }

    pub fn subscription_url(&self, sub_token: &str) -> String {
        format!("{}/sub/{sub_token}", self.cfg.public_base())
    }
}
