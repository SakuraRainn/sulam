//! Gas per order on each chain, and the warning for a plan whose price is
//! low for it (docs/design/chains.md#gas-per-order). Step 9 and
//! `sulam plan add` show the warning and ask whether to go on; they never
//! refuse a price (Sulam sets no plan or price for the operator).
//!
//! The numbers are estimates, kept here and nowhere else in the code:
//!
//! - Gas: 1,124,236 per order on the normal path (the buyer's payment, the
//!   order's opening, delivery and release), seller and buyer together.
//!   Measured 2026-12-19 with forge on forks of Base, OP Mainnet and
//!   Ethereum mainnet, against the Eravon logic deployed on each
//!   (v0.1.5, `0x63c2…0875`) and the chain's real USDC. The chains differ
//!   by under 0.1%. A refund costs about as much.
//! - Gas prices, read 2026-12-19: Base 0.006 gwei and OP Mainnet 0.001
//!   gwei (public nodes); Ethereum mainnet 1 gwei on a typical day and 10
//!   gwei on a busy one (YCharts' daily average, November to December
//!   2026: 0.55 to 2.7 gwei, peaks above 7).
//! - ETH at $1,556.62 (Chainlink ETH/USD on mainnet, 2026-12-19). USDC and
//!   USDT are taken as one dollar.
//! - The L1 data fee on Base and OP Mainnet is under $0.0001 per order and
//!   left out.

use sulam_core::Network;

use crate::config::{Plan, TOKEN_DECIMALS, units};

/// When the numbers below were measured and read.
pub const MEASURED: &str = "2026-12-19";

/// Gas per order on the normal path, seller and buyer together.
pub const GAS_PER_ORDER: u128 = 1_124_236;

/// The ETH price the dollar figures use, in millionths of a dollar.
const ETH_MICRO_USD: u128 = 1_556_620_000;

/// Warn when the gas of one order is more than 1/50 (2%) of the price.
const WARN_SHARE: u128 = 50;

/// A chain's gas price on a typical day and on a busy one, in wei per gas,
/// with the words for each.
struct Prices {
    typical: u128,
    typical_says: &'static str,
    busy: Option<(u128, &'static str)>,
}

fn prices(network: Network) -> Option<Prices> {
    match network {
        // Test ETH costs nothing.
        Network::Sepolia => None,
        Network::Base => Some(Prices {
            typical: 6_000_000,
            typical_says: "0.006 gwei",
            busy: None,
        }),
        Network::OpMainnet => Some(Prices {
            typical: 1_000_000,
            typical_says: "0.001 gwei",
            busy: None,
        }),
        Network::EthereumMainnet => Some(Prices {
            typical: 1_000_000_000,
            typical_says: "1 gwei",
            busy: Some((10_000_000_000, "10 gwei")),
        }),
    }
}

/// The gas of one order at `wei_per_gas`, in millionths of a dollar (the
/// token's smallest unit, as both tokens have 6 decimals).
fn order_micro_usd(wei_per_gas: u128) -> u128 {
    GAS_PER_ORDER * wei_per_gas * ETH_MICRO_USD / 1_000_000_000_000_000_000
}

/// Dollars, as many decimals as a small amount needs.
fn dollars(micro: u128) -> String {
    let d = micro as f64 / 1e6;
    if d >= 1.0 {
        format!("${d:.2}")
    } else if d >= 0.1 {
        format!("${d:.3}")
    } else {
        format!("${d:.4}")
    }
}

/// The lowest price, in whole tokens, that a typical day's gas stays
/// within 2% of on `network`; `None` on Sepolia.
pub fn floor(network: Network) -> Option<String> {
    let p = prices(network)?;
    let micro = order_micro_usd(p.typical) * WARN_SHARE;
    Some(crate::config::decimal(micro, TOKEN_DECIMALS))
}

/// The warning for plan `p` on `network`, priced in `symbol`, one line a
/// sentence: empty when a typical day's gas of one order is at most 2% of
/// the price, and always on Sepolia.
pub fn warning(network: Network, symbol: &str, p: &Plan) -> Vec<String> {
    let Some(prices) = prices(network) else {
        return Vec::new();
    };
    let Ok(price) = units(&p.price, TOKEN_DECIMALS) else {
        return Vec::new();
    };
    let typical = order_micro_usd(prices.typical);
    if typical * WARN_SHARE <= price {
        return Vec::new();
    }
    let share = typical as f64 * 100.0 / price.max(1) as f64;
    let chain = match network {
        Network::Base => "Base",
        Network::OpMainnet => "OP Mainnet",
        Network::EthereumMainnet => "Ethereum mainnet",
        Network::Sepolia => "Sepolia",
    };
    let mut out = Vec::new();
    match prices.busy {
        Some((busy, busy_says)) => {
            out.push(format!(
                "Warning: plan {}'s price, {} {symbol}, is low for {chain}. One order costs \
                 about {} in gas on a typical day ({}) and {} on a busy one ({busy_says}), \
                 paid by you and the buyer together: {share:.1}% of the price on a typical \
                 day.",
                p.id,
                p.price,
                dollars(typical),
                prices.typical_says,
                dollars(order_micro_usd(busy)),
            ));
            out.push(format!(
                "Plans under about 100 {symbol} lose a large share of their price to gas \
                 on {chain}."
            ));
        }
        None => out.push(format!(
            "Warning: plan {}'s price, {} {symbol}, is low for {chain}. One order costs \
             about {} in gas on a typical day ({}), paid by you and the buyer together: \
             {share:.1}% of the price. Sulam warns above 2%, below about {} {symbol} \
             here.",
            p.id,
            p.price,
            dollars(typical),
            prices.typical_says,
            floor(network).unwrap_or_default(),
        )),
    }
    out.push(format!(
        "(Estimates of {MEASURED}: {} million gas per order, ETH at {}; \
         docs/design/chains.md#gas-per-order.)",
        GAS_PER_ORDER as f64 / 1e6,
        dollars(ETH_MICRO_USD).trim_end_matches(".00"),
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn priced(price: &str) -> Plan {
        Plan {
            price: price.into(),
            ..Plan::example()
        }
    }

    #[test]
    fn one_order_costs_what_was_measured() {
        // docs/design/chains.md#gas-per-order: $0.011 on Base, $0.002 on
        // OP Mainnet, $1.75 and $17.50 on Ethereum mainnet.
        assert_eq!(dollars(order_micro_usd(6_000_000)), "$0.0105");
        assert_eq!(dollars(order_micro_usd(1_000_000)), "$0.0018");
        assert_eq!(dollars(order_micro_usd(1_000_000_000)), "$1.75");
        assert_eq!(dollars(order_micro_usd(10_000_000_000)), "$17.50");
        assert_eq!(floor(Network::EthereumMainnet).as_deref(), Some("87.5004"));
        assert_eq!(floor(Network::Base).as_deref(), Some("0.525"));
        assert_eq!(floor(Network::OpMainnet).as_deref(), Some("0.0875"));
        assert_eq!(floor(Network::Sepolia), None);
    }

    #[test]
    fn warns_when_gas_is_above_2_percent_of_the_price() {
        let main = Network::EthereumMainnet;
        let w = warning(main, "USDC", &priced("20"));
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(w[0].contains("plan p100's price, 20 USDC, is low for Ethereum mainnet"));
        assert!(
            w[0].contains("$1.75 in gas on a typical day (1 gwei)"),
            "{}",
            w[0]
        );
        assert!(w[0].contains("$17.50 on a busy one (10 gwei)"), "{}", w[0]);
        assert!(w[0].contains("8.8% of the price"), "{}", w[0]);
        assert!(w[1].contains("under about 100 USDC"), "{}", w[1]);
        assert!(w[2].contains("2026-12-19") && w[2].contains("1.124236 million gas"));
        assert!(w[2].contains("ETH at $1556.62"), "{}", w[2]);
        assert!(warning(main, "USDC", &priced("87")).len() == 3);
        assert!(warning(main, "USDC", &priced("87.5005")).is_empty());
        assert!(warning(main, "USDT", &priced("100")).is_empty());

        let w = warning(Network::Base, "USDT", &priced("0.5"));
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].contains("0.5 USDT, is low for Base"), "{}", w[0]);
        assert!(w[0].contains("2.1% of the price"), "{}", w[0]);
        assert!(w[0].contains("below about 0.525 USDT here"), "{}", w[0]);
        assert!(warning(Network::Base, "USDC", &priced("1")).is_empty());
        assert!(!warning(Network::OpMainnet, "USDC", &priced("0.05")).is_empty());
        assert!(warning(Network::OpMainnet, "USDC", &priced("0.1")).is_empty());
        // Sepolia: test money, no warning.
        assert!(warning(Network::Sepolia, "USDC", &priced("0.000001")).is_empty());
    }
}
