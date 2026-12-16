//! sulam-node: runs Xray (VLESS + Reality) and Hysteria 2 on one proxy
//! server, keeps per-credential traffic counters, enforces caps and expiry,
//! and talks to the control server over mutual TLS (docs/design/node.md,
//! docs/design/protocol.md).

pub mod log;

pub mod acme;
pub mod blocklist;
pub mod control;
pub mod core;
pub mod filter;
pub mod fsutil;
pub mod http;
pub mod hysteria;
pub mod join;
pub mod keys;
pub mod paths;
pub mod run;
pub mod settings;
pub mod site;
pub mod store;
pub mod supervise;
pub mod tlsconf;
pub mod util;
pub mod xray;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_g6;
#[cfg(test)]
mod testutil;
