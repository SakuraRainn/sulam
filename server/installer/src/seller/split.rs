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
//! The bytecode is checked in: `assets/sulam-split.initcode.hex` and
//! `assets/sulam-split.runtime.hex`, built from `contracts/split` with its
//! pinned forge settings (`contracts/split/foundry.toml`). The installer
//! checks at run time that the runtime code's Keccak-256 is
//! [`RUNTIME_HASH`], the hash docs/design/split.md records, and that the
//! creation code carries that runtime code.

use crate::config::{Share, check_address};
use crate::install::Ctx;

use super::{open, said, seller_address, usdc};

/// Keccak-256 of the deployed (runtime) code of `SulamSplit`.
pub const RUNTIME_HASH: &str = "0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab";

const INITCODE_HEX: &str = include_str!("../../assets/sulam-split.initcode.hex");
const RUNTIME_HEX: &str = include_str!("../../assets/sulam-split.runtime.hex");

/// `SulamSplit.MIN_DONATION_BPS`, `TOTAL_BPS` and `MAX_RECIPIENTS`
/// (contracts/split/src/SulamSplit.sol).
const MIN_DONATION_BPS: u32 = 300;
const TOTAL_BPS: u32 = 10_000;
const MAX_RECIPIENTS: usize = 32;

pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    let seller = seller_address(ctx)?;
    if let Some(split) = ctx.state.seller.split.clone() {
        return payout(ctx, &split);
    }

    let donations = ctx.config.split.donations.clone();
    if donations.is_empty() {
        return Err(
            "no donation recipients: add [[split.donations]] (address, bps, label) \
             to sulam.toml, then run `sulam install --resume`. The maintainers' \
             addresses are not set by default (docs/proposal/mechanisms.md)."
                .into(),
        );
    }
    let contributors = if ctx.config.split.contributors.is_empty() {
        ask_contributors(ctx, &donations)?
    } else {
        ctx.config.split.contributors.clone()
    };
    check_shares(&donations, &contributors)?;
    let network = ctx.state.network();
    let token = usdc(network);

    println!(
        "  The split contract (SulamSplit) for USDC {token} on {}:",
        network.name()
    );
    show("donation", &donations);
    show("co-owner", &contributors);

    let (initcode, _) = artifact()?;
    let deploy = deployment(&initcode, token, &donations, &contributors)?;
    println!(
        "  Deployment: {} bytes, keccak-256 {}; runtime code hash {RUNTIME_HASH}.",
        deploy.len(),
        hex(&keccak256(&deploy))
    );
    println!("  It would be sent from the seller key {seller}.");
    Err(
        "deploying the split is not available yet: Eravon has no command that signs a \
         contract deployment with the seller key in its vault, and the installer does \
         not take the key out of the vault. Nothing was sent. Steps 7–11 need the \
         split as the payout address and wait for this."
            .into(),
    )
}

/// Makes the split the seller's payout address. Local; sends nothing.
fn payout(ctx: &mut Ctx, split: &str) -> Result<(), String> {
    check_address(split).map_err(|e| format!("the recorded split: {e}"))?;
    let s = open(ctx)?;
    s.call(
        "seller-payout-set",
        &[("--address", split), ("--again", split)],
    )
    .map_err(|e| said("seller-payout-set", &e))?;
    println!("  payout address: the split {split}.");
    Ok(())
}

fn show(kind: &str, shares: &[Share]) {
    for s in shares {
        let label = s.label.as_deref().unwrap_or("");
        println!(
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
    println!(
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
            println!("  {e}");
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
                    println!("  a whole number from 1 to {left}");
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

fn unhex(s: &str) -> Option<Vec<u8>> {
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

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(2 + 2 * b.len());
    s.push_str("0x");
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

/// Keccak-256 (the pre-standard SHA-3 padding Ethereum uses). Only for
/// checking the checked-in bytecode; nothing is signed with it.
pub fn keccak256(data: &[u8]) -> [u8; 32] {
    const RATE: usize = 136;
    let mut st = [0u64; 25];
    let mut block = [0u8; RATE];
    let mut chunks = data.chunks_exact(RATE);
    for c in &mut chunks {
        absorb(&mut st, c);
    }
    let rest = chunks.remainder();
    block[..rest.len()].copy_from_slice(rest);
    block[rest.len()] ^= 0x01;
    block[RATE - 1] ^= 0x80;
    absorb(&mut st, &block);
    let mut out = [0u8; 32];
    for (i, w) in st.iter().take(4).enumerate() {
        out[8 * i..8 * i + 8].copy_from_slice(&w.to_le_bytes());
    }
    out
}

fn absorb(st: &mut [u64; 25], block: &[u8]) {
    for (i, c) in block.chunks_exact(8).enumerate() {
        st[i] ^= u64::from_le_bytes(c.try_into().unwrap_or([0; 8]));
    }
    keccak_f(st);
}

fn keccak_f(a: &mut [u64; 25]) {
    const RC: [u64; 24] = [
        0x0000000000000001,
        0x0000000000008082,
        0x800000000000808a,
        0x8000000080008000,
        0x000000000000808b,
        0x0000000080000001,
        0x8000000080008081,
        0x8000000000008009,
        0x000000000000008a,
        0x0000000000000088,
        0x0000000080008009,
        0x000000008000000a,
        0x000000008000808b,
        0x800000000000008b,
        0x8000000000008089,
        0x8000000000008003,
        0x8000000000008002,
        0x8000000000000080,
        0x000000000000800a,
        0x800000008000000a,
        0x8000000080008081,
        0x8000000000008080,
        0x0000000080000001,
        0x8000000080008008,
    ];
    const ROT: [u32; 25] = [
        0, 1, 62, 28, 27, 36, 44, 6, 55, 20, 3, 10, 43, 25, 39, 41, 45, 15, 21, 8, 18, 2, 61, 56,
        14,
    ];
    for rc in RC {
        let mut c = [0u64; 5];
        for x in 0..5 {
            c[x] = a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20];
        }
        for x in 0..5 {
            let d = c[(x + 4) % 5] ^ c[(x + 1) % 5].rotate_left(1);
            for y in 0..5 {
                a[x + 5 * y] ^= d;
            }
        }
        let mut b = [0u64; 25];
        for x in 0..5 {
            for y in 0..5 {
                b[y + 5 * ((2 * x + 3 * y) % 5)] = a[x + 5 * y].rotate_left(ROT[x + 5 * y]);
            }
        }
        for x in 0..5 {
            for y in 0..5 {
                a[x + 5 * y] = b[x + 5 * y] ^ (!b[(x + 1) % 5 + 5 * y] & b[(x + 2) % 5 + 5 * y]);
            }
        }
        a[0] ^= rc;
    }
}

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
        assert!(w.fake.calls().is_empty());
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
}
