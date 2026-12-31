//! Step 5: funding (docs/design/installer.md, "Setup flow").
//!
//! Shows the seller address and waits until it holds ETH for gas and the
//! service's token (USDC or USDT, `--token`) for judge fees and deposits.
//! Reads, every `funding.poll_seconds`:
//!
//! - The token: `seller-fund-check --token <address>` answers `balance`, the
//!   vault's token balance in smallest units (CLI-SCHEMA.md §5; the vault's
//!   balance is the ERC-20 balance of the fund address,
//!   ../eravon/crates/eravon-goods/src/fund.rs `state`). The vault here is
//!   the seller key itself: `seller-payways-set --fund-own true` first, a
//!   local setting that sends nothing (its answer has no send members,
//!   CLI-SCHEMA.md §5 `seller-payways-set`). Without it `seller-fund-check`
//!   refuses with `E_GOODS_FUND_UNSET`
//!   (../eravon/crates/eravon-cli/src/seller/fund.rs `fund_of`).
//! - ETH: `seller-wallet-balance`, the key's balances on every home chain,
//!   `chains` (each `chainId`, `native`) and a top-level `native`
//!   (CLI-SCHEMA.md §5; ../eravon/crates/app/src/cli_local.rs `wallet_out`,
//!   `BALANCE_CELLS`, `unread_chains`).
//!
//! Nothing is sent. Ctrl-C stops the wait; the step is not recorded as done,
//! so `sulam install --resume` waits again.
//!
//! An unattended install does not wait
//! (docs/design/unattended.md#funding-is-a-clean-stop): it reads the
//! balances once, and if they are short it says what to send where and
//! stops with [`Stop::Waiting`] (exit code 3) for
//! `sulam install --resume --unattended`.

use std::time::Duration;

use serde_json::Value;
use sulam_core::{Network, Token};

use crate::config::{TOKEN_DECIMALS, decimal};
use crate::eravon::Fail;
use crate::install::{Ctx, Stop};

use super::{Session, open, said, seller_address};

pub fn run(ctx: &mut Ctx) -> Result<(), Stop> {
    let address = seller_address(ctx)?;
    let network = ctx.state.network();
    let need_wei = ctx.config.funding.min_wei(network)?;
    let token = ctx.state.token();
    let need_token = ctx.config.funding.min_token_units(&ctx.config.vault)?;
    let every = Duration::from_secs(ctx.config.funding.poll_seconds);
    let s = open(ctx)?;
    s.call("seller-payways-set", &[("--fund-own", "true")])
        .map_err(|e| said("seller-payways-set", &e))?;

    sulam_core::outln!(
        "  Send to the seller address {address} on {}:",
        network.name()
    );
    sulam_core::outln!(
        "    at least {} ETH for gas, and {} {} ({}) for judge fees and deposits.",
        decimal(need_wei, 18),
        decimal(need_token, TOKEN_DECIMALS),
        token.symbol(),
        token.address(network)
    );
    if network == Network::Sepolia {
        sulam_core::outln!("  Sepolia faucets (test coins, no value):");
        sulam_core::outln!(
            "    ETH:  https://cloud.google.com/application/web3/faucet/ethereum/sepolia"
        );
        sulam_core::outln!("    ETH:  https://www.alchemy.com/faucets/ethereum-sepolia");
        match token {
            Token::Usdc => {
                sulam_core::outln!("    USDC: https://faucet.circle.com/ (Ethereum Sepolia)")
            }
            // No faucet for this test USDT is linked: none was checked.
            Token::Usdt => sulam_core::outln!(
                "    USDT: Sulam links no faucet for the test USDT; it must be {}.",
                token.address(network)
            ),
        }
    }
    if ctx.state.unattended {
        return match read(&s, network, token) {
            Ok((wei, held)) if wei >= need_wei && held >= need_token => {
                funded(wei, held, token);
                Ok(())
            }
            Ok((wei, held)) => Err(Stop::Waiting(format!(
                "the seller address {address} holds {} ETH and {} {} on {}; it needs at \
                 least {} ETH and {} {} ({}). Send what is missing to {address}, then run \
                 `sulam install --resume --unattended`.",
                decimal(wei, 18),
                decimal(held, TOKEN_DECIMALS),
                token.symbol(),
                network.name(),
                decimal(need_wei, 18),
                decimal(need_token, TOKEN_DECIMALS),
                token.symbol(),
                token.address(network)
            ))),
            Err(Retry(e) | Halt(e)) => Err(Stop::Failed(e)),
        };
    }
    sulam_core::outln!(
        "  Waiting for the funds. Ctrl-C stops. To wait again, run:\n    {}",
        ctx.resume_command()
    );

    let mut last = None;
    loop {
        match read(&s, network, token) {
            Ok((wei, held)) => {
                if wei >= need_wei && held >= need_token {
                    funded(wei, held, token);
                    return Ok(());
                }
                if last != Some((wei, held)) {
                    sulam_core::outln!(
                        "  holds {} ETH and {} {}; waiting…",
                        decimal(wei, 18),
                        decimal(held, TOKEN_DECIMALS),
                        token.symbol()
                    );
                    last = Some((wei, held));
                }
            }
            Err(Retry(e)) => {
                sulam_core::outln!("  could not read the balances ({e}); trying again…")
            }
            Err(Halt(e)) => return Err(e.into()),
        }
        std::thread::sleep(every);
    }
}

fn funded(wei: u128, held: u128, token: Token) {
    sulam_core::outln!(
        "  funded: {} ETH, {} {}.",
        decimal(wei, 18),
        decimal(held, TOKEN_DECIMALS),
        token.symbol()
    );
}

enum ReadError {
    Retry(String),
    Halt(String),
}
use ReadError::{Halt, Retry};

fn sort(verb: &str, e: Fail) -> ReadError {
    if matches!(e, Fail::Refused { exit: 4, .. } | Fail::Busy(_)) {
        Retry(said(verb, &e))
    } else {
        Halt(said(verb, &e))
    }
}

/// The seller key's ETH (wei) and the vault's `token` (smallest units).
fn read(s: &Session, network: Network, token: Token) -> Result<(u128, u128), ReadError> {
    let chain = network.chain_id();
    let w = s
        .call("seller-wallet-balance", &[])
        .map_err(|e| sort("seller-wallet-balance", e))?;
    let wei = native_of(&w, chain).ok_or_else(|| {
        Halt(format!(
            "seller-wallet-balance: no ETH balance for chain {chain} in its answer"
        ))
    })?;
    let f = s
        .call("seller-fund-check", &[("--token", token.address(network))])
        .map_err(|e| sort("seller-fund-check", e))?;
    let bal = amount(f.get("balance"))
        .ok_or_else(|| Halt("seller-fund-check: no balance in its answer".into()))?;
    Ok((wei, bal))
}

/// `native` of the chain's row, else the top-level `native`.
fn native_of(v: &Value, chain: u64) -> Option<u128> {
    let row = v.get("chains").and_then(Value::as_array).and_then(|rows| {
        rows.iter()
            .find(|r| r.get("chainId").and_then(Value::as_u64) == Some(chain))
    });
    row.and_then(|r| amount(r.get("native")))
        .or_else(|| amount(v.get("native")))
}

/// An amount in smallest units: a decimal string or a number. One past
/// `u128` (Eravon answers up to 2^256 − 1, as for an unlimited allowance)
/// counts as the most a `u128` holds.
pub(super) fn amount(v: Option<&Value>) -> Option<u128> {
    match v? {
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            Some(s.parse().unwrap_or(u128::MAX))
        }
        Value::Number(n) => n.as_u64().map(u128::from),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{World, runner};
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_eth_by_chain_and_the_token_from_the_vault() {
        let v = json!({"chains":[{"chainId":1,"native":"5"},{"chainId":11155111,"native":"70000000000000000"}],"native":"5"});
        assert_eq!(native_of(&v, 11_155_111), Some(70_000_000_000_000_000));
        assert_eq!(native_of(&json!({"native":"9"}), 10), Some(9));
        assert_eq!(native_of(&json!({"native":{"x":1}}), 10), None);
        assert_eq!(amount(Some(&json!("25000000"))), Some(25_000_000));
        assert_eq!(amount(Some(&json!("1.5"))), None);
        assert_eq!(amount(Some(&json!("9".repeat(78)))), Some(u128::MAX));
    }

    fn run_with(w: &World) -> Result<(), String> {
        run_in(w, Token::Usdc)
    }

    fn run_in(w: &World, token: Token) -> Result<(), String> {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true).paid_in(token), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config.funding.poll_seconds = 0;
        run(&mut ctx).map_err(|e| e.to_string())
    }

    fn run_unattended(w: &World) -> Result<(), Stop> {
        let root = w.t.root();
        let mut r = runner();
        let mut st = w.state(true);
        st.unattended = true;
        let mut ctx = Ctx::for_test(&root, st, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        // Unattended never waits: a poll would hang the test.
        ctx.config.funding.poll_seconds = 3600;
        run(&mut ctx)
    }

    #[test]
    fn unattended_short_funds_stop_once_waiting_for_the_owner() {
        let w = World::new("funding-unattended", true);
        w.fake.answer("seller-payways-set", r#"{"ok":true}"#, 0);
        w.fake.answer(
            "seller-wallet-balance",
            r#"{"ok":true,"native":"10000000000000000"}"#,
            0,
        );
        w.fake
            .answer("seller-fund-check", r#"{"ok":true,"balance":"0"}"#, 0);
        let e = run_unattended(&w).unwrap_err();
        assert!(matches!(e, Stop::Waiting(_)), "{e:?}");
        assert_eq!(e.exit_code(), 3);
        let m = e.to_string();
        assert!(m.contains(crate::seller::testing::SELLER), "{m}");
        assert!(m.contains("holds 0.01 ETH and 0 USDC"), "{m}");
        assert!(m.contains("sulam install --resume --unattended"), "{m}");
        // Read once.
        let reads = w
            .fake
            .calls()
            .iter()
            .filter(|c| c.starts_with("seller-fund-check"))
            .count();
        assert_eq!(reads, 1);

        // Funded: the step is done.
        w.fake.answer(
            "seller-wallet-balance",
            r#"{"ok":true,"native":"60000000000000000"}"#,
            0,
        );
        w.fake.answer(
            "seller-fund-check",
            r#"{"ok":true,"balance":"25000000"}"#,
            0,
        );
        run_unattended(&w).unwrap();
    }

    #[test]
    fn unattended_a_failed_read_is_a_failure_not_a_wait() {
        let w = World::new("funding-unattended-fail", true);
        w.fake.answer("seller-payways-set", r#"{"ok":true}"#, 0);
        w.fake.answer(
            "seller-wallet-balance",
            r#"{"ok":false,"reason":"E_UNREACHABLE","detail":""}"#,
            4,
        );
        let e = run_unattended(&w).unwrap_err();
        assert!(matches!(e, Stop::Failed(_)), "{e:?}");
        assert_eq!(e.exit_code(), 1);
    }

    #[test]
    fn a_usdt_install_checks_the_vault_for_usdt() {
        let w = World::new("funding-usdt", true);
        w.fake.answer("seller-payways-set", r#"{"ok":true}"#, 0);
        w.fake.answer(
            "seller-wallet-balance",
            r#"{"ok":true,"native":"60000000000000000"}"#,
            0,
        );
        w.fake.answer(
            "seller-fund-check",
            r#"{"ok":true,"balance":"25000000"}"#,
            0,
        );
        run_in(&w, Token::Usdt).unwrap();
        let checks: Vec<_> = w
            .fake
            .calls()
            .into_iter()
            .filter(|c| c.starts_with("seller-fund-check"))
            .collect();
        assert_eq!(checks.len(), 1);
        assert!(
            checks[0].contains("--token 0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0"),
            "{checks:?}"
        );
    }

    #[test]
    fn waits_until_both_are_there() {
        let w = World::new("funding", true);
        w.fake
            .answer("seller-payways-set", r#"{"ok":true,"saved":{}}"#, 0);
        // First read: nothing. Second: ETH only. Third: both.
        w.fake.answer(
            "seller-wallet-balance.1",
            r#"{"ok":true,"chains":[{"chainId":11155111,"native":"0"}]}"#,
            0,
        );
        w.fake.answer(
            "seller-wallet-balance",
            r#"{"ok":true,"chains":[{"chainId":11155111,"native":"50000000000000000"}]}"#,
            0,
        );
        w.fake
            .answer("seller-fund-check.1", r#"{"ok":true,"balance":"0"}"#, 0);
        w.fake.answer(
            "seller-fund-check.2",
            r#"{"ok":true,"balance":"1000000"}"#,
            0,
        );
        w.fake.answer(
            "seller-fund-check",
            r#"{"ok":true,"balance":"25000000"}"#,
            0,
        );
        run_with(&w).unwrap();
        let calls = w.fake.calls();
        assert!(
            calls[0].starts_with("seller-payways-set") && calls[0].ends_with("--fund-own true")
        );
        assert_eq!(
            calls
                .iter()
                .filter(|c| c.starts_with("seller-fund-check"))
                .count(),
            3
        );
        assert!(calls.iter().all(|c| !c.contains("--send")), "{calls:?}");
        assert!(
            calls
                .iter()
                .any(|c| c.contains("--token 0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238"))
        );
    }

    #[test]
    fn an_unreachable_chain_is_retried_and_a_denial_stops() {
        let w = World::new("funding-retry", true);
        w.fake.answer("seller-payways-set", r#"{"ok":true}"#, 0);
        w.fake.answer(
            "seller-wallet-balance.1",
            r#"{"ok":false,"reason":"E_UNREACHABLE","detail":""}"#,
            4,
        );
        w.fake.answer(
            "seller-wallet-balance",
            r#"{"ok":true,"native":"60000000000000000"}"#,
            0,
        );
        w.fake.answer(
            "seller-fund-check",
            r#"{"ok":true,"balance":"30000000"}"#,
            0,
        );
        run_with(&w).unwrap();

        let w = World::new("funding-stop", true);
        w.fake.answer("seller-payways-set", r#"{"ok":true}"#, 0);
        w.fake.answer(
            "seller-wallet-balance",
            r#"{"ok":true,"native":"60000000000000000"}"#,
            0,
        );
        w.fake.answer(
            "seller-fund-check",
            r#"{"ok":false,"reason":"E_V_DOWN","downToken":"E_GOODS_FUND_UNSET","detail":""}"#,
            1,
        );
        let e = run_with(&w).unwrap_err();
        assert!(e.contains("E_GOODS_FUND_UNSET"), "{e}");
    }
}
