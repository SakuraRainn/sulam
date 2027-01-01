//! Control server (docs/design/control.md): management API for nodes
//! (docs/design/protocol.md), the Eravon seller seat, order watcher,
//! screening, provisioning, buyer API and subscription endpoint.

pub mod admin;
pub mod app;
pub mod checkout;
pub mod config;
pub mod deposits;
pub mod eravon;
pub mod helper;
pub mod http;
pub mod import;
pub mod judges;
pub mod log;
pub mod log_services;
pub mod mgmt;
pub mod note;
pub mod opening;
pub mod orders;
pub mod page;
pub mod paste;
pub mod paycheck;
pub mod payers;
pub mod payout;
pub mod pki;
pub mod qr;
pub mod refunds;
pub mod report;
pub mod rpc;
pub mod runas;
pub mod sanctions;
pub mod screening;
pub mod store;
pub mod subscription;
pub mod util;
pub mod web;
