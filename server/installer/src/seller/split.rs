//! Step 6: the revenue split (docs/design/installer.md, "Setup flow";
//! docs/design/split.md; docs/proposal/mechanisms.md, "Revenue split (G2)").
//!
//! Reads the donation recipients from sulam.toml (`[[split.donations]]`, at
//! least 300 bps together) and the co-owners from sulam.toml or prompts,
//! shows the split, deploys `SulamSplit` from the seller key, and makes it the
//! seller's Eravon payout address with `seller-payout-set --address
//! --again` (CLI-SCHEMA.md §5; a local setting, it sends nothing).
//!
//! **The deployment is not available yet.** The seller key lives in Eravon's
//! vault, and Eravon has no verb that signs a contract creation or an
//! arbitrary call with it: `eravon contract` lists none, `seller-wallet-send`
//! takes only `--to --token --amount` (CLI-SCHEMA.md §5), and the peer
//! programs that build raw transactions (`era tx`, `era deploy-*`,
//! CLI-SCHEMA-PEERS.md) do not sign with the vault. Taking the key out of the
//! vault (`seller-vault-backup`) to sign here would put it in the installer's
//! hands; AGENTS.md ("Call Eravon through its command line") rules that out.
//! So this step checks and shows everything, prints the exact deployment
//! (bytecode hash and constructor arguments), and stops. A split address
//! recorded in the install state (once Eravon can deploy) is taken through
//! `seller-payout-set`.
//!
//! The stopgap (docs/design/installer.md, "Setup flow", step 6): on any
//! network, the operator may deploy the split themselves and give its
//! address and creation transaction (`split.address`, `split.tx`). The
//! installer proves on chain that this transaction made it from SulamSplit's
//! creation code with the shares in sulam.toml (`split_check`), records
//! it, and goes on as above. Without it, the step prints how to deploy one.
//! The installer sends no transaction for this: the operator deploys.
//!
//! Once the split is the payout address, the step makes the payout key
//! (`payout_key`; docs/design/split.md, "Payout"), or keeps the one an
//! earlier run made, and shows its address.
//!
//! The bytecode is checked in: `assets/sulam-split.initcode.hex` and
//! `assets/sulam-split.runtime.hex`, built from `contracts/split` with its
//! pinned forge settings (`contracts/split/foundry.toml`). The installer
//! checks at run time that the runtime code's Keccak-256 is
//! [`RUNTIME_HASH`], the hash docs/design/split.md records, and that the
//! creation code carries that runtime code.

use sulam_core::payout::{PAYOUT_SHOW, check_payout_is_split};

use crate::config::{Share, check_address};
use crate::install::Ctx;

use super::chain::MakeReader;
use super::{open, said, seller_address, token_address};
use super::{payout_key, split_check};

/// Keccak-256 of the deployed (runtime) code of `SulamSplit`.
pub const RUNTIME_HASH: &str = "0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab";

const INITCODE_HEX: &str = include_str!("../../assets/sulam-split.initcode.hex");
const RUNTIME_HEX: &str = include_str!("../../assets/sulam-split.runtime.hex");

/// `SulamSplit.MIN_DONATION_BPS`, `TOTAL_BPS` and `MAX_RECIPIENTS`
/// (contracts/split/src/SulamSplit.sol).
pub(crate) const MIN_DONATION_BPS: u32 = 300;
const TOTAL_BPS: u32 = 10_000;
const MAX_RECIPIENTS: usize = 32;

pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    run_on(ctx, &split_check::rpc)
}

/// [`run`], with the chain reader made by `reader` from the endpoints, so
/// tests can answer without a network.
pub fn run_on(ctx: &mut Ctx, reader: &MakeReader) -> Result<(), String> {
    let seller = seller_address(ctx)?;
    if let Some(split) = ctx.state.seller.split.clone() {
        return payout(ctx, &split);
    }
    let network = ctx.state.network();
    let given = match (&ctx.config.split.address, &ctx.config.split.tx) {
        (Some(a), Some(t)) => {
            check_address(a).map_err(|e| format!("split.address: {e}"))?;
            split_check::check_tx_hash(t)?;
            Some((a.clone(), t.clone()))
        }
        (Some(_), None) => {
            return Err(
                "split.address is set without split.tx: add the hash of the transaction \
                 that created the split (forge's \"Transaction hash\") as tx under [split] \
                 in sulam.toml. The installer proves from it that the split was made by \
                 SulamSplit's creation code; the code hash alone does not prove that."
                    .into(),
            );
        }
        (None, Some(_)) => {
            return Err("split.tx is set without split.address: give both, or neither.".into());
        }
        (None, None) => None,
    };

    let donations = ctx.config.split.donations.clone();
    if donations.is_empty() {
        return Err(
            "no donation recipients: add [[split.donations]] (address, bps, label) \
             to sulam.toml, then run `sulam install --resume`. The maintainers' \
             addresses are not set by default (docs/proposal/mechanisms.md)."
                .into(),
        );
    }
    let contributors = if !ctx.config.split.contributors.is_empty() {
        ctx.config.split.contributors.clone()
    } else if given.is_some() {
        return Err(
            "split.address is set but sulam.toml lists no co-owners: add \
             [[split.contributors]] (address, bps) as the split was deployed, so the \
             installer can check its shares."
                .into(),
        );
    } else {
        ask_contributors(ctx, &donations)?
    };
    check_shares(&donations, &contributors)?;
    let symbol = ctx.state.token().symbol();
    let token = token_address(ctx);

    sulam_core::outln!(
        "  The split contract (SulamSplit) for {symbol} {token} on {}:",
        network.name()
    );
    show("donation", &donations);
    show("co-owner", &contributors);

    if let Some((split, tx)) = given {
        sulam_core::outln!(
            "  Checking the split you deployed at {split} on {}, created by {tx}.",
            split_check::chain_name(network)
        );
        let endpoints = split_check::endpoints(ctx)?;
        let chain = reader(ctx, endpoints);
        split_check::verify(
            &*chain,
            (&split, &tx),
            (symbol, token),
            &donations,
            &contributors,
        )?;
        sulam_core::outln!(
            "  The code hash matches, that transaction made the split from SulamSplit's \
             creation code, and the token and the shares match."
        );
        ctx.state.seller.split = Some(split.clone());
        ctx.state.seller.split_tx = Some(tx);
        ctx.save()?;
        return payout(ctx, &split);
    }

    let (initcode, _) = artifact()?;
    let deploy = deployment(&initcode, token, &donations, &contributors)?;
    sulam_core::outln!(
        "  Deployment: {} bytes, keccak-256 {}; runtime code hash {RUNTIME_HASH}.",
        deploy.len(),
        hex(&keccak256(&deploy))
    );
    sulam_core::outln!("  It would be sent from the seller key {seller}.");
    sulam_core::out!(
        "{}",
        split_check::instructions(network, token, &donations, &contributors)
    );
    Err(
        "deploying the split is not available yet: Eravon has no command that signs a \
         contract deployment with the seller key in its vault, and the installer does \
         not take the key out of the vault. Nothing was sent. Steps 7–11 need the \
         split as the payout address and wait for this. You may deploy it yourself and \
         give its address and transaction as split.address and split.tx in sulam.toml \
         (see above)."
            .into(),
    )
}

/// On every later run, once step 6 has recorded the split: Eravon's payout
/// address in force must still be the split (review E2; docs/design/split.md,
/// "Payout address"). Reads it with `seller-payout-show` and stops with the
/// reason if it is not; changes nothing. The control server's daily run
/// makes the same check (`sulam_core::payout`).
pub fn recheck(ctx: &mut Ctx) -> Result<(), String> {
    let Some(split) = ctx.state.seller.split.clone() else {
        return Ok(());
    };
    if ctx.runner.is_dry() {
        sulam_core::outln!("  payout address: not checked in a dry run.");
        return Ok(());
    }
    let s = open(ctx)?;
    let shown = s
        .call(PAYOUT_SHOW, &[])
        .map_err(|e| said(PAYOUT_SHOW, &e))?;
    drop(s);
    check_payout_is_split(&shown, &split)?;
    sulam_core::outln!("  payout address: still the split {split}.");
    Ok(())
}

/// Makes the split the seller's payout address, then makes the payout key
/// that pays the split out (or keeps the one there). Local; sends nothing.
fn payout(ctx: &mut Ctx, split: &str) -> Result<(), String> {
    check_address(split).map_err(|e| format!("the recorded split: {e}"))?;
    let s = open(ctx)?;
    s.call(
        "seller-payout-set",
        &[("--address", split), ("--again", split)],
    )
    .map_err(|e| said("seller-payout-set", &e))?;
    drop(s);
    sulam_core::outln!("  payout address: the split {split}.");
    payout_key::ensure(ctx)?;
    ctx.save()
}

fn show(kind: &str, shares: &[Share]) {
    for s in shares {
        let label = s.label.as_deref().unwrap_or("");
        sulam_core::outln!(
            "    {kind:<9} {} {:>6.2}%  {label}",
            s.address,
            f64::from(s.bps) / 100.0
        );
    }
}

/// Asks for the co-owners until the shares add up to 10000 bps.
fn ask_contributors(ctx: &mut Ctx, donations: &[Share]) -> Result<Vec<Share>, String> {
    if !ctx.term.interactive() {
        return Err(
            "no co-owners: add [[split.contributors]] (address, bps) to sulam.toml, \
             or run the installer at a terminal to be asked."
                .into(),
        );
    }
    let donated: u32 = donations.iter().map(|d| d.bps).sum();
    let mut left = TOTAL_BPS.saturating_sub(donated);
    sulam_core::outln!(
        "  The co-owners share {:.2}% of each payment. Give each one's address and share.",
        f64::from(left) / 100.0
    );
    let mut out: Vec<Share> = Vec::new();
    while left > 0 {
        let address = ctx
            .term
            .ask("Co-owner address (0x…): ")
            .ok_or("no answer; nothing was saved")?;
        if let Err(e) = check_address(&address) {
            sulam_core::outln!("  {e}");
            continue;
        }
        let a = ctx
            .term
            .ask(&format!("Share in basis points, 1 to {left} [{left}]: "))
            .ok_or("no answer; nothing was saved")?;
        let bps = if a.is_empty() {
            left
        } else {
            match a.parse::<u32>() {
                Ok(n) if (1..=left).contains(&n) => n,
                _ => {
                    sulam_core::outln!("  a whole number from 1 to {left}");
                    continue;
                }
            }
        };
        out.push(Share {
            address,
            bps,
            label: None,
        });
        left -= bps;
    }
    Ok(out)
}

/// The constructor's own checks (SulamSplit.sol), before anything is sent.
pub fn check_shares(donations: &[Share], contributors: &[Share]) -> Result<(), String> {
    if donations.is_empty() {
        return Err("split: at least one donation recipient".into());
    }
    if donations.len() + contributors.len() > MAX_RECIPIENTS {
        return Err(format!("split: at most {MAX_RECIPIENTS} recipients"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for s in donations.iter().chain(contributors) {
        check_address(&s.address).map_err(|e| format!("split: {e}"))?;
        if s.address[2..].bytes().all(|b| b == b'0') {
            return Err("split: the zero address cannot be a recipient".into());
        }
        if !seen.insert(s.address.to_ascii_lowercase()) {
            return Err(format!("split: {} is listed twice", s.address));
        }
        if s.bps == 0 || s.bps > TOTAL_BPS {
            return Err(format!("split: {}: bps must be 1 to 10000", s.address));
        }
    }
    let donated: u32 = donations.iter().map(|s| s.bps).sum();
    let total: u32 = donated + contributors.iter().map(|s| s.bps).sum::<u32>();
    if donated < MIN_DONATION_BPS {
        return Err(format!(
            "split: donations are {donated} bps; at least {MIN_DONATION_BPS} (3%, G2)"
        ));
    }
    if total != TOTAL_BPS {
        return Err(format!(
            "split: the shares add up to {total} bps, not 10000"
        ));
    }
    Ok(())
}

/// The checked-in creation code, and the runtime code it deploys, checked
/// against [`RUNTIME_HASH`].
pub fn artifact() -> Result<(Vec<u8>, Vec<u8>), String> {
    let initcode = unhex(INITCODE_HEX).ok_or("the split's creation code is not hex")?;
    let runtime = unhex(RUNTIME_HEX).ok_or("the split's runtime code is not hex")?;
    if hex(&keccak256(&runtime)) != RUNTIME_HASH {
        return Err("the split's runtime code does not have the recorded hash".into());
    }
    if !initcode.windows(runtime.len()).any(|w| w == runtime) {
        return Err("the split's creation code does not carry its runtime code".into());
    }
    Ok((initcode, runtime))
}

/// Creation code followed by the ABI-encoded constructor arguments
/// `(address token, address[] donationRecipients, uint256[] donationShares,
/// address[] contributors, uint256[] contributorShares)`.
pub fn deployment(
    initcode: &[u8],
    token: &str,
    donations: &[Share],
    contributors: &[Share],
) -> Result<Vec<u8>, String> {
    let addr = |a: &str| -> Result<[u8; 32], String> {
        check_address(a)?;
        let b = unhex(a).ok_or_else(|| format!("{a:?} is not hex"))?;
        let mut w = [0u8; 32];
        w[12..].copy_from_slice(&b);
        Ok(w)
    };
    let num = |n: u64| {
        let mut w = [0u8; 32];
        w[24..].copy_from_slice(&n.to_be_bytes());
        w
    };
    let arrays: [Vec<[u8; 32]>; 4] = [
        donations
            .iter()
            .map(|s| addr(&s.address))
            .collect::<Result<_, _>>()?,
        donations.iter().map(|s| num(s.bps.into())).collect(),
        contributors
            .iter()
            .map(|s| addr(&s.address))
            .collect::<Result<_, _>>()?,
        contributors.iter().map(|s| num(s.bps.into())).collect(),
    ];
    let mut head = vec![addr(token)?];
    let mut tail: Vec<[u8; 32]> = Vec::new();
    let mut offset = 5 * 32;
    for a in &arrays {
        head.push(num(offset as u64));
        tail.push(num(a.len() as u64));
        tail.extend_from_slice(a);
        offset += 32 * (1 + a.len());
    }
    let mut out = initcode.to_vec();
    for w in head.iter().chain(&tail) {
        out.extend_from_slice(w);
    }
    Ok(out)
}

pub(super) fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    let s = s.strip_prefix("0x").unwrap_or(s);
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

pub(super) fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(2 + 2 * b.len());
    s.push_str("0x");
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

/// Keccak-256 (`sulam_core::eth`, shared with the control server).
pub use sulam_core::eth::keccak256;

#[cfg(test)]
mod tests {
    use super::super::testing::{SELLER, World, runner};
    use super::*;
    use crate::term::Scripted;

    fn share(a: &str, bps: u32) -> Share {
        Share {
            address: a.into(),
            bps,
            label: None,
        }
    }
    const A: &str = "0x1111111111111111111111111111111111111111";
    const B: &str = "0x2222222222222222222222222222222222222222";
    const C: &str = "0x3333333333333333333333333333333333333333";

    #[test]
    fn keccak_vectors() {
        assert_eq!(
            hex(&keccak256(b"")),
            "0xc5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470"
        );
        assert_eq!(
            hex(&keccak256(b"abc")),
            "0x4e03657aea45a94fc7d47ba826c8d667c0d1e6e33a64a036ec44f58fa12d6c45"
        );
        // Longer than one block (136 bytes).
        let long = vec![b'a'; 200];
        assert_eq!(keccak256(&long).len(), 32);
        assert_ne!(keccak256(&long), keccak256(&long[..199]));
    }

    #[test]
    fn the_checked_in_bytecode_has_the_recorded_hash() {
        let (init, runtime) = artifact().unwrap();
        assert_eq!(runtime.len(), 2453);
        assert_eq!(init.len(), 4252);
    }

    #[test]
    fn shares_follow_the_constructor() {
        check_shares(&[share(A, 300)], &[share(B, 9700)]).unwrap();
        check_shares(&[share(A, 10_000)], &[]).unwrap();
        assert!(check_shares(&[share(A, 299)], &[share(B, 9701)]).is_err());
        assert!(check_shares(&[share(A, 300)], &[share(B, 9600)]).is_err());
        assert!(check_shares(&[share(A, 300)], &[share(A, 9700)]).is_err());
        assert!(check_shares(&[], &[share(B, 10_000)]).is_err());
        let zero = "0x0000000000000000000000000000000000000000";
        assert!(check_shares(&[share(zero, 300)], &[share(B, 9700)]).is_err());
    }

    #[test]
    fn constructor_arguments_are_abi_encoded() {
        let d = deployment(
            &[0xfe],
            C,
            &[share(A, 300)],
            &[share(B, 9000), share(C, 700)],
        )
        .unwrap();
        let words: Vec<String> = d[1..].chunks(32).map(hex).collect();
        let w = |n: u64| format!("0x{n:064x}");
        let a = |s: &str| format!("0x{}{}", "0".repeat(24), &s[2..]);
        assert_eq!(d[0], 0xfe);
        assert_eq!(
            words,
            [
                a(C),
                w(160),
                w(224),
                w(288),
                w(384),
                w(1),
                a(A),
                w(1),
                w(300),
                w(2),
                a(B),
                a(C),
                w(2),
                w(9000),
                w(700),
            ]
        );
    }

    fn run_with(w: &World, f: impl FnOnce(&mut Ctx)) -> Result<(), String> {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        f(&mut ctx);
        run(&mut ctx)
    }

    #[test]
    fn stops_before_deploying_and_sends_nothing() {
        let w = World::new("split-stop", true);
        let e = run_with(&w, |ctx| {
            ctx.config.split.donations = vec![share(A, 300)];
            ctx.config.split.contributors = vec![share(B, 9700)];
        })
        .unwrap_err();
        assert!(e.contains("not available yet"), "{e}");
        assert!(e.contains("You may deploy it yourself"), "{e}");
        assert!(e.contains("split.address and split.tx"), "{e}");
        assert!(w.fake.calls().is_empty());

        let w = World::new("split-stop-op", true);
        let root = w.t.root();
        let mut r = runner();
        let mut st = State::new(Role::All, Network::OpMainnet, None);
        st.seller.address = Some(SELLER.into());
        let mut ctx = Ctx::for_test(&root, st, &mut r);
        ctx.config.split.donations = vec![share(A, 300)];
        ctx.config.split.contributors = vec![share(B, 9700)];
        let e = run(&mut ctx).unwrap_err();
        assert!(e.contains("not available yet"), "{e}");
        assert!(e.contains("split.address and split.tx"), "{e}");
    }

    #[test]
    fn asks_for_co_owners_and_checks_them() {
        let w = World::new("split-ask", true);
        let e = run_with(&w, |ctx| {
            ctx.config.split.donations = vec![share(A, 500)];
            ctx.term = Box::new(Scripted::new(&["0xnope", B, "9000", C, ""]));
        })
        .unwrap_err();
        assert!(e.contains("not available yet"), "{e}");

        let w = World::new("split-none", true);
        let e = run_with(&w, |ctx| {
            ctx.config.split.donations = vec![share(A, 500)];
        })
        .unwrap_err();
        assert!(e.contains("split.contributors"), "{e}");

        let w = World::new("split-nodonation", true);
        let e = run_with(&w, |_| {}).unwrap_err();
        assert!(e.contains("split.donations"), "{e}");
    }

    use super::super::chain::ChainRead;
    use super::super::split_check::testing::{FakeChain, TX, split_address};
    use crate::preflight::Role;
    use crate::state::State;
    use std::cell::RefCell;
    use sulam_core::Network;

    const USDC: &str = "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238";
    const CHAINS: &str = r#"{"ok":true,"chains":[{"chainId":1,"nodes":["https://m"]},{"chainId":10,"nodes":["https://o"]},{"chainId":8453,"nodes":["https://b"]},{"chainId":11155111,"nodes":["https://n1","https://n2"]}]}"#;
    const PAYOUT: &str = r#"{"ok":true,"key":"x","payout":"y","resignsPending":false}"#;

    /// Step 6 with `split.address` the fake split, `split.tx` its creation
    /// and A 300 / B 9700 in sulam.toml (`rpc_url` set if given), on a fake
    /// chain holding a matching split (USDC on Sepolia) changed by `tweak`.
    /// Gives the result, the endpoints the reader was made with, and the
    /// split recorded in the state.
    fn given(
        w: &World,
        state: State,
        rpc_url: Option<&str>,
        tweak: impl FnOnce(&mut FakeChain),
    ) -> (Result<(), String>, Vec<String>, Option<String>) {
        given_for(w, state, rpc_url, USDC, tweak)
    }

    /// [`given`], with the fake split's token `token`.
    fn given_for(
        w: &World,
        state: State,
        rpc_url: Option<&str>,
        token: &str,
        tweak: impl FnOnce(&mut FakeChain),
    ) -> (Result<(), String>, Vec<String>, Option<String>) {
        let donations = vec![share(A, 300)];
        let contributors = vec![share(B, 9700)];
        let mut chain = FakeChain::matching(token, &donations, &contributors);
        tweak(&mut chain);
        let chain = RefCell::new(Some(chain));
        let seen = RefCell::new(Vec::new());
        let reader = |_: &Ctx, e: Vec<String>| -> Box<dyn ChainRead> {
            seen.borrow_mut().extend(e);
            Box::new(chain.borrow_mut().take().expect("one reader per run"))
        };
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, state, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config.split.donations = donations;
        ctx.config.split.contributors = contributors;
        ctx.config.split.address = Some(split_address());
        ctx.config.split.tx = Some(TX.into());
        ctx.config.split.rpc_url = rpc_url.map(str::to_string);
        let res = run_on(&mut ctx, &reader);
        let split = ctx.state.seller.split.clone();
        if split.is_some() {
            assert_eq!(ctx.state.seller.split_tx.as_deref(), Some(TX));
        }
        (res, seen.into_inner(), split)
    }

    /// A given split that differs from sulam.toml: refused, nothing
    /// recorded, nothing set.
    fn mismatch(tag: &str, tweak: impl FnOnce(&mut FakeChain)) -> String {
        let w = World::new(tag, true);
        w.fake.answer("seller-chain-list", CHAINS, 0);
        let (res, _, split) = given(&w, w.state(true), None, tweak);
        let e = res.unwrap_err();
        assert!(e.contains("does not match"), "{e}");
        assert!(e.contains("expected") && e.contains("found"), "{e}");
        assert_eq!(split, None, "nothing is recorded");
        let calls = w.fake.calls();
        assert!(
            calls.iter().all(|c| !c.starts_with("seller-payout-set")),
            "{calls:?}"
        );
        e
    }

    /// Finding 14 of the pre-mainnet review: a split the operator deployed
    /// is taken on Base, OP Mainnet and Ethereum mainnet too, read through
    /// Eravon's nodes for that chain, once the creation check passes.
    #[test]
    fn a_given_split_is_taken_on_every_network() {
        for (network, node) in [
            (Network::Base, "https://b"),
            (Network::OpMainnet, "https://o"),
            (Network::EthereumMainnet, "https://m"),
        ] {
            let w = World::new(&format!("split-{}", network.chain_id()), true);
            w.fake.answer("seller-chain-list", CHAINS, 0);
            w.fake.answer("seller-payout-set", PAYOUT, 0);
            let mut st = State::new(Role::All, network, None);
            st.seller.address = Some(SELLER.into());
            let token = sulam_core::Token::Usdc.address(network);
            let (res, seen, split) = given_for(&w, st, None, token, |_| {});
            res.unwrap();
            assert_eq!(seen, [node], "{}", network.name());
            assert_eq!(split, Some(split_address()));
            let calls = w.fake.calls();
            assert!(calls[1].starts_with("seller-payout-set"), "{calls:?}");
        }
    }

    #[test]
    fn a_forged_split_is_refused_on_mainnet() {
        let w = World::new("split-forged-base", true);
        w.fake.answer("seller-chain-list", CHAINS, 0);
        let mut st = State::new(Role::All, Network::Base, None);
        st.seller.address = Some(SELLER.into());
        let token = sulam_core::Token::Usdc.address(Network::Base);
        let (res, _, split) = given_for(&w, st, None, token, |c| {
            let (_, runtime) = artifact().unwrap();
            let forged = super::super::split_check::testing::forged_initcode(
                &runtime,
                &[([9u8; 32], [1u8; 32])],
            );
            let (initcode, _) = artifact().unwrap();
            let args = c.tx().input[initcode.len()..].to_vec();
            c.tx().input = [forged, args].concat();
        });
        let e = res.unwrap_err();
        assert!(e.contains("is not SulamSplit's creation code"), "{e}");
        assert_eq!(split, None);
        assert!(
            w.fake
                .calls()
                .iter()
                .all(|c| !c.starts_with("seller-payout-set"))
        );
    }

    #[test]
    fn a_given_split_needs_its_transaction() {
        let w = World::new("split-notx", true);
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config.split.donations = vec![share(A, 300)];
        ctx.config.split.contributors = vec![share(B, 9700)];
        ctx.config.split.address = Some(split_address());
        let e = run_on(&mut ctx, &|_, _| panic!("no chain read")).unwrap_err();
        assert!(e.contains("without split.tx"), "{e}");
        ctx.config.split.tx = Some("0xabc".into());
        let e = run_on(&mut ctx, &|_, _| panic!("no chain read")).unwrap_err();
        assert!(e.contains("not a transaction hash"), "{e}");
        ctx.config.split.address = None;
        let e = run_on(&mut ctx, &|_, _| panic!("no chain read")).unwrap_err();
        assert!(e.contains("without split.address"), "{e}");
        assert!(w.fake.calls().is_empty());
        assert_eq!(ctx.state.seller.split, None);
    }

    #[test]
    fn a_given_split_with_other_code_is_refused() {
        let e = mismatch("split-code", |c| c.code = vec![0x60, 0x00]);
        assert!(e.contains(&format!("expected {RUNTIME_HASH}")), "{e}");
        let e = mismatch("split-nocode", |c| c.code.clear());
        assert!(e.contains("found no code"), "{e}");
    }

    #[test]
    fn a_given_split_with_other_shares_is_refused() {
        let e = mismatch("split-shares", |c| {
            c.contributors = vec![(B.into(), 9600), (C.into(), 100)]
        });
        assert!(e.contains("co-owners"), "{e}");
        assert!(e.contains(&format!("expected [{B} 9700 bps]")), "{e}");
        assert!(
            e.contains(&format!("found [{B} 9600 bps, {C} 100 bps]")),
            "{e}"
        );
        let e = mismatch("split-dshares", |c| c.donations = vec![(A.into(), 200)]);
        assert!(e.contains("donation recipients"), "{e}");
        let e = mismatch("split-dbps", |c| c.donation_bps = 10_000);
        assert!(e.contains("donationBps"), "{e}");
    }

    #[test]
    fn a_given_split_for_another_token_is_refused() {
        let e = mismatch("split-token", |c| c.token = C.into());
        assert!(e.contains("token"), "{e}");
        assert!(e.contains(&format!("expected {USDC}")), "{e}");
        assert!(e.contains(&format!("found {C}")), "{e}");
    }

    const USDT: &str = "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0";

    #[test]
    fn a_usdt_install_refuses_a_usdc_split_and_takes_a_usdt_one() {
        let w = World::new("split-usdt-wrong", true);
        w.fake.answer("seller-chain-list", CHAINS, 0);
        let st = w.state(true).paid_in(sulam_core::Token::Usdt);
        // The fake chain's split holds USDC.
        let (res, _, split) = given(&w, st, None, |_| {});
        let e = res.unwrap_err();
        assert!(e.contains("(the install's USDT)"), "{e}");
        assert!(e.contains(&format!("expected {USDT}")), "{e}");
        assert_eq!(split, None);

        let w = World::new("split-usdt", true);
        w.fake.answer("seller-chain-list", CHAINS, 0);
        w.fake.answer("seller-payout-set", PAYOUT, 0);
        let st = w.state(true).paid_in(sulam_core::Token::Usdt);
        let (res, _, split) = given_for(&w, st, None, USDT, |_| {});
        res.unwrap();
        assert_eq!(split, Some(split_address()));
    }

    #[test]
    fn a_usdt_install_prints_a_usdt_deployment() {
        let w = World::new("split-usdt-stop", true);
        let root = w.t.root();
        let mut r = runner();
        let st = w.state(true).paid_in(sulam_core::Token::Usdt);
        let mut ctx = Ctx::for_test(&root, st, &mut r);
        ctx.config.split.donations = vec![share(A, 300)];
        ctx.config.split.contributors = vec![share(B, 9700)];
        let token = super::super::token_address(&ctx);
        assert_eq!(token, USDT);
        let e = run(&mut ctx).unwrap_err();
        assert!(e.contains("not available yet"), "{e}");
        // The constructor's token is the install's.
        let (initcode, _) = artifact().unwrap();
        let usdt = deployment(&initcode, USDT, &[share(A, 300)], &[share(B, 9700)]).unwrap();
        let usdc = deployment(&initcode, USDC, &[share(A, 300)], &[share(B, 9700)]).unwrap();
        assert_ne!(usdt, usdc);
        let word = &usdt[initcode.len()..initcode.len() + 32];
        assert_eq!(hex(&word[12..]), USDT.to_ascii_lowercase());
    }

    #[test]
    fn a_given_split_that_matches_becomes_the_payout_address() {
        let w = World::new("split-given", true);
        w.fake.answer("seller-chain-list", CHAINS, 0);
        w.fake.answer("seller-payout-set", PAYOUT, 0);
        let (res, seen, split) = given(&w, w.state(true), Some("https://mine"), |_| {});
        res.unwrap();
        assert_eq!(seen, ["https://n1", "https://n2"], "Eravon's Sepolia nodes");
        let s = split_address();
        assert_eq!(split, Some(s.clone()));
        let calls = w.fake.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls[0].starts_with("seller-chain-list"), "{calls:?}");
        assert!(calls[1].starts_with("seller-payout-set"), "{calls:?}");
        assert!(calls[1].contains(&format!("--address {s} --again {s}")));
    }

    #[test]
    fn without_eravon_nodes_the_check_uses_rpc_url_or_stops() {
        let w = World::new("split-norpc", true);
        w.fake
            .answer("seller-chain-list", r#"{"ok":true,"chains":[]}"#, 0);
        let (res, seen, split) = given(&w, w.state(true), None, |_| {});
        let e = res.unwrap_err();
        assert!(e.contains("split.rpc_url"), "{e}");
        assert!(seen.is_empty() && split.is_none());

        let w = World::new("split-rpcurl", true);
        w.fake
            .answer("seller-chain-list", r#"{"ok":false,"reason":"E_X"}"#, 1);
        w.fake.answer("seller-payout-set", PAYOUT, 0);
        let (res, seen, _) = given(&w, w.state(true), Some("https://mine"), |_| {});
        res.unwrap();
        assert_eq!(seen, ["https://mine"]);
    }

    #[test]
    fn a_given_split_needs_the_co_owners_in_sulam_toml() {
        let w = World::new("split-givennoc", true);
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config.split.donations = vec![share(A, 300)];
        ctx.config.split.address = Some(split_address());
        ctx.config.split.tx = Some(TX.into());
        ctx.term = Box::new(Scripted::new(&[B, ""]));
        let e = run_on(&mut ctx, &|_, _| panic!("no chain read")).unwrap_err();
        assert!(e.contains("split.contributors"), "{e}");
        assert!(w.fake.calls().is_empty());
    }

    #[test]
    fn a_checked_split_is_not_checked_again_on_resume() {
        let w = World::new("split-resume", true);
        w.fake.answer("seller-chain-list", CHAINS, 0);
        // The check passes, then seller-payout-set fails the first time.
        w.fake
            .answer("seller-payout-set.1", r#"{"ok":false,"reason":"E_X"}"#, 4);
        w.fake.answer("seller-payout-set.2", PAYOUT, 0);
        let (res, _, split) = given(&w, w.state(true), None, |_| {});
        assert!(res.unwrap_err().contains("seller-payout-set"));
        let s = split_address();
        assert_eq!(split, Some(s.clone()));

        // `--resume`: the state as recorded on disk.
        let root = w.t.root();
        let st = State::load(&root.path(crate::paths::STATE))
            .unwrap()
            .unwrap();
        assert_eq!(st.seller.split, Some(s.clone()));
        assert_eq!(st.seller.split_tx.as_deref(), Some(TX));
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, st, &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.config.split.address = Some(s);
        run_on(&mut ctx, &|_, _| panic!("checked again")).unwrap();
        let calls = w.fake.calls();
        let count = |v: &str| calls.iter().filter(|c| c.starts_with(v)).count();
        assert_eq!(count("seller-chain-list"), 1, "{calls:?}");
        assert_eq!(count("seller-payout-set"), 2, "{calls:?}");
    }

    #[test]
    fn a_recorded_split_becomes_the_payout_address() {
        let w = World::new("split-payout", true);
        w.fake.answer(
            "seller-payout-set",
            r#"{"ok":true,"key":"x","payout":"y","resignsPending":false}"#,
            0,
        );
        run_with(&w, |ctx| ctx.state.seller.split = Some(C.into())).unwrap();
        let calls = w.fake.calls();
        assert_eq!(calls.len(), 1);
        assert!(
            calls[0].contains(&format!("--address {C} --again {C}")),
            "{calls:?}"
        );
        assert!(!calls[0].contains(SELLER));
    }

    #[test]
    fn the_payout_key_is_made_with_the_split_and_kept() {
        use crate::paths;
        let w = World::new("split-payout-key", true);
        w.fake.answer("seller-payout-set", PAYOUT, 0);
        let key = w.t.root().path(paths::PAYOUT_KEY);

        // No split yet: the step stops, and no key is made.
        let e = run_with(&w, |ctx| {
            ctx.config.split.donations = vec![share(A, 300)];
            ctx.config.split.contributors = vec![share(B, 9700)];
        })
        .unwrap_err();
        assert!(e.contains("not available yet"), "{e}");
        assert!(!key.exists());

        let mut seen = Vec::new();
        for _ in 0..2 {
            let root = w.t.root();
            let mut r = runner();
            let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
            ctx.eravon_bin = Some(w.fake.seat.bin.clone());
            ctx.state.seller.split = Some(C.into());
            run(&mut ctx).unwrap();
            seen.push(ctx.state.seller.payout_key_address.clone().unwrap());
        }
        assert_eq!(seen[0], seen[1], "a rerun keeps the key");
        assert_eq!(crate::fsutil::mode_of(&key).unwrap(), 0o600);
        let saved = crate::state::State::load(&w.t.root().path(paths::STATE))
            .unwrap()
            .unwrap();
        assert_eq!(
            saved.seller.payout_key_address.as_deref(),
            Some(seen[0].as_str())
        );
    }

    fn recheck_with(w: &World, split: Option<&str>) -> Result<(), String> {
        let root = w.t.root();
        let mut r = runner();
        let mut ctx = Ctx::for_test(&root, w.state(true), &mut r);
        ctx.eravon_bin = Some(w.fake.seat.bin.clone());
        ctx.state.seller.split = split.map(str::to_string);
        recheck(&mut ctx)
    }

    /// Review E2: a later run reads the payout address back and stops when
    /// it is no longer the split; it never sets it.
    #[test]
    fn a_later_run_checks_that_the_payout_is_still_the_split() {
        let w = World::new("split-recheck", true);
        w.fake.answer(
            "seller-payout-show",
            &format!(
                r#"{{"ok":true,"key":"{SELLER}","payout":"{}","payoutOwn":false}}"#,
                C.to_ascii_uppercase().replace("0X", "0x")
            ),
            0,
        );
        recheck_with(&w, Some(C)).unwrap();
        let calls = w.fake.calls();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(calls[0].starts_with("seller-payout-show"), "{calls:?}");

        let w = World::new("split-recheck-moved", true);
        w.fake.answer(
            "seller-payout-show",
            &format!(r#"{{"ok":true,"key":"{SELLER}","payout":"{A}","payoutOwn":false}}"#),
            0,
        );
        let e = recheck_with(&w, Some(C)).unwrap_err();
        assert!(e.contains(&format!("to {A}, not to the split {C}")), "{e}");
        assert!(
            w.fake
                .calls()
                .iter()
                .all(|c| !c.starts_with("seller-payout-set"))
        );

        let w = World::new("split-recheck-own", true);
        w.fake.answer(
            "seller-payout-show",
            &format!(r#"{{"ok":true,"key":"{SELLER}","payout":"{SELLER}","payoutOwn":true}}"#),
            0,
        );
        let e = recheck_with(&w, Some(C)).unwrap_err();
        assert!(e.contains("seller key itself"), "{e}");
    }

    #[test]
    fn no_recorded_split_means_nothing_to_check() {
        let w = World::new("split-recheck-none", true);
        recheck_with(&w, None).unwrap();
        assert!(w.fake.calls().is_empty());
    }

    #[test]
    fn a_failed_read_stops_the_run() {
        let w = World::new("split-recheck-fail", true);
        w.fake
            .answer("seller-payout-show", r#"{"ok":false,"reason":"E_X"}"#, 4);
        let e = recheck_with(&w, Some(C)).unwrap_err();
        assert!(e.contains("seller-payout-show"), "{e}");
    }
}
