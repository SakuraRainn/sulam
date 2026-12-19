//! Step 6, the Sepolia stopgap (docs/design/installer.md, "Setup flow"):
//! until Eravon can deploy from the vault (request 5 in
//! docs/design/eravon.md, "What Sulam needs from Eravon"), the operator may
//! deploy the split themselves and give its address (`split.address`). This
//! file checks that split on chain before the installer uses it, and prints
//! how to deploy one. It never deploys or sends anything.
//!
//! The checks (contracts/split/README.md, "Code hash"): the runtime code's
//! Keccak-256 is [`RUNTIME_HASH`]; `token()` is the install's token
//! (`--token`, USDC or USDT) on Sepolia; `donationRecipients()`,
//! `contributors()` and `donationBps()` match sulam.toml. The code hash
//! alone is not enough: other init code could write other storage under
//! the same runtime code.

use sulam_core::Network;

use crate::config::Share;
use crate::install::Ctx;

use super::chain::{ChainRead, Rpc};
use super::split::{RUNTIME_HASH, hex, keccak256};
use super::{nodes_of, open, said};

/// Why the stopgap is Sepolia only, for the refusal off Sepolia.
pub fn off_sepolia(network: Network) -> String {
    format!(
        "split.address is accepted on Sepolia only, and this install is on {}. \
         A split deployed outside the installer is a stopgap for testing until \
         Eravon can deploy a contract with the seller key in its vault (request 5 \
         in docs/design/eravon.md#what-sulam-needs-from-eravon). Remove \
         split.address from sulam.toml.",
        network.name()
    )
}

/// The Sepolia nodes to ask: Eravon's own for the chain
/// (`seller-chain-list`, CLI-SCHEMA.md §5), else `split.rpc_url`.
pub fn endpoints(ctx: &mut Ctx) -> Result<Vec<String>, String> {
    let id = ctx.state.network().chain_id();
    let s = open(ctx)?;
    let listed = s.call("seller-chain-list", &[]);
    drop(s);
    let nodes: Vec<String> = match &listed {
        Ok(v) => nodes_of(v, id),
        Err(_) => Vec::new(),
    };
    if !nodes.is_empty() {
        return Ok(nodes);
    }
    if let Some(url) = &ctx.config.split.rpc_url {
        return Ok(vec![url.clone()]);
    }
    let why = match &listed {
        Ok(_) => "Eravon's home lists no node for Sepolia".to_string(),
        Err(e) => said("seller-chain-list", e),
    };
    Err(format!(
        "cannot check split.address: {why}. Set split.rpc_url in sulam.toml to a \
         Sepolia JSON-RPC URL, then run `sulam install --resume`."
    ))
}

/// The JSON-RPC reader on `endpoints`, for the install's chain.
pub fn rpc(ctx: &Ctx, endpoints: Vec<String>) -> Box<dyn ChainRead> {
    Box::new(Rpc::new(endpoints, ctx.state.network().chain_id()))
}

/// Checks the split at `address` against what step 6 would deploy: the
/// split's `token()` must be `token`, the install's, named `symbol` in the
/// refusal.
pub fn verify(
    chain: &dyn ChainRead,
    address: &str,
    (symbol, token): (&str, &str),
    donations: &[Share],
    contributors: &[Share],
) -> Result<(), String> {
    let mismatch = |what: &str, expected: &str, found: &str| {
        format!(
            "the split at {address} does not match: {what}: expected {expected}, found \
             {found}. Nothing was changed. Deploy a split with the arguments step 6 \
             prints (remove split.address to see them), or fix sulam.toml."
        )
    };

    let code = chain.code(address)?;
    if code.is_empty() {
        return Err(mismatch(
            "code hash",
            RUNTIME_HASH,
            "no code (no contract at that address on this chain)",
        ));
    }
    let found = hex(&keccak256(&code));
    if found != RUNTIME_HASH {
        return Err(mismatch("code hash", RUNTIME_HASH, &found));
    }

    let got = chain.call(address, &selector("token()"))?;
    let found = word_address(&got, 0).ok_or("token(): the answer is not an address")?;
    if found != token.to_ascii_lowercase() {
        return Err(mismatch(
            &format!("token (the install's {symbol})"),
            token,
            &found,
        ));
    }

    for (getter, list, expected) in [
        ("donationRecipients()", "donation recipients", donations),
        ("contributors()", "co-owners", contributors),
    ] {
        let got = chain.call(address, &selector(getter))?;
        let found = shares(&got).ok_or_else(|| format!("{getter}: the answer does not decode"))?;
        let want = sorted(
            expected
                .iter()
                .map(|s| (s.address.to_ascii_lowercase(), s.bps.into())),
        );
        if sorted(found.iter().cloned()) != want {
            return Err(mismatch(list, &show(&want), &show(&found)));
        }
    }

    let got = chain.call(address, &selector("donationBps()"))?;
    let found = word_uint(&got, 0).ok_or("donationBps(): the answer is not a number")?;
    let want: u128 = donations.iter().map(|s| u128::from(s.bps)).sum();
    if found != want {
        return Err(mismatch(
            "donationBps",
            &want.to_string(),
            &found.to_string(),
        ));
    }
    Ok(())
}

/// What the operator runs to deploy the split themselves on Sepolia. Only
/// printed: the installer never runs it.
pub fn instructions(token: &str, donations: &[Share], contributors: &[Share]) -> String {
    let addrs = |s: &[Share]| {
        let v: Vec<&str> = s.iter().map(|s| s.address.as_str()).collect();
        format!("'[{}]'", v.join(","))
    };
    let bps = |s: &[Share]| {
        let v: Vec<String> = s.iter().map(|s| s.bps.to_string()).collect();
        format!("'[{}]'", v.join(","))
    };
    format!(
        "  On Sepolia you may deploy the split yourself, from a key of your own; the \
         split has no owner, so the key does not matter.\n\
         \x20   1. In a checkout of the Sulam repository at this installer's release:\n\
         \x20        nix develop\n\
         \x20        cd contracts/split\n\
         \x20   2. Deploy (forge asks for the private key; it is not put on the command line). \
         It uses about 5.5 million gas on Sepolia, which charges more for new code and \
         storage since its Glamsterdam upgrade (EIP-8037); the key needs about 0.01 \
         Sepolia ETH. (On Base, OP Mainnet and Ethereum mainnet, which have not made \
         that upgrade, the installer deploys it itself: about 0.9 to 1.15 million gas.) \
         The gas price is given, since forge's own estimate can ask for more ETH than the \
         key holds (\"insufficient funds\"):\n\
         \x20        forge create src/SulamSplit.sol:SulamSplit --rpc-url <a Sepolia RPC URL> \\\n\
         \x20          --interactive --broadcast \\\n\
         \x20          --gas-price \"$(cast gas-price --rpc-url <a Sepolia RPC URL>)\" \\\n\
         \x20          --constructor-args {token} {} {} {} {}\n\
         \x20   3. Optional check: `cast codehash <split address> --rpc-url <a Sepolia RPC URL>` \
         gives {RUNTIME_HASH}.\n\
         \x20   4. Put `address = \"<split address>\"` under [split] in sulam.toml, with these \
         donations and co-owners as [[split.donations]] and [[split.contributors]], then run \
         `sulam install --resume`. The installer checks the code hash, the token and the \
         shares before it uses the split.\n",
        addrs(donations),
        bps(donations),
        addrs(contributors),
        bps(contributors),
    )
}

/// The 4-byte selector of a function signature.
fn selector(sig: &str) -> Vec<u8> {
    keccak256(sig.as_bytes())[..4].to_vec()
}

fn word(data: &[u8], at: usize) -> Option<&[u8]> {
    data.get(at..at.checked_add(32)?)
}

/// A uint256 word that fits in 128 bits.
fn word_uint(data: &[u8], at: usize) -> Option<u128> {
    let w = word(data, at)?;
    if w[..16].iter().any(|&b| b != 0) {
        return None;
    }
    Some(u128::from_be_bytes(w[16..].try_into().ok()?))
}

/// An address word, lowercase `0x…`.
fn word_address(data: &[u8], at: usize) -> Option<String> {
    let w = word(data, at)?;
    if w[..12].iter().any(|&b| b != 0) {
        return None;
    }
    Some(hex(&w[12..]))
}

/// `(address[], uint256[])` as returned by `donationRecipients()` and
/// `contributors()`, paired up; `None` if the two lengths differ.
fn shares(data: &[u8]) -> Option<Vec<(String, u128)>> {
    let array = |head: usize| -> Option<(usize, usize)> {
        let off = usize::try_from(word_uint(data, head)?).ok()?;
        let len = usize::try_from(word_uint(data, off)?).ok()?;
        // Each item is one word; the whole array must be in the answer.
        let start = off.checked_add(32)?;
        start
            .checked_add(len.checked_mul(32)?)
            .filter(|&end| end <= data.len())?;
        Some((start, len))
    };
    let (a, n) = array(0)?;
    let (b, m) = array(32)?;
    if n != m {
        return None;
    }
    (0..n)
        .map(|i| {
            Some((
                word_address(data, a + 32 * i)?,
                word_uint(data, b + 32 * i)?,
            ))
        })
        .collect()
}

fn sorted(it: impl Iterator<Item = (String, u128)>) -> Vec<(String, u128)> {
    let mut v: Vec<_> = it.collect();
    v.sort();
    v
}

fn show(v: &[(String, u128)]) -> String {
    let items: Vec<String> = v.iter().map(|(a, b)| format!("{a} {b} bps")).collect();
    format!("[{}]", items.join(", "))
}

#[cfg(test)]
pub mod testing {
    //! A stand-in for the chain, answering from memory.
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// A split as the chain would show it.
    pub struct FakeChain {
        pub code: Vec<u8>,
        pub token: String,
        pub donations: Vec<(String, u32)>,
        pub contributors: Vec<(String, u32)>,
        pub donation_bps: u32,
        /// Every read, as `code <addr>` or `call <addr> <selector>`.
        pub reads: RefCell<Vec<String>>,
    }

    fn addr_word(a: &str) -> [u8; 32] {
        let b = super::super::split::unhex(a).unwrap();
        let mut w = [0u8; 32];
        w[12..].copy_from_slice(&b);
        w
    }

    fn num_word(n: u64) -> [u8; 32] {
        let mut w = [0u8; 32];
        w[24..].copy_from_slice(&n.to_be_bytes());
        w
    }

    /// ABI encoding of `(address[], uint256[])`.
    pub fn encode_shares(v: &[(String, u32)]) -> Vec<u8> {
        let n = v.len() as u64;
        let mut words = vec![num_word(64), num_word(64 + 32 * (1 + n))];
        words.push(num_word(n));
        words.extend(v.iter().map(|(a, _)| addr_word(a)));
        words.push(num_word(n));
        words.extend(v.iter().map(|(_, b)| num_word((*b).into())));
        words.concat()
    }

    impl FakeChain {
        /// A split that matches `donations` and `contributors`.
        pub fn matching(token: &str, donations: &[Share], contributors: &[Share]) -> FakeChain {
            let pairs = |s: &[Share]| s.iter().map(|s| (s.address.clone(), s.bps)).collect();
            let (_, runtime) = super::super::split::artifact().unwrap();
            FakeChain {
                code: runtime,
                token: token.into(),
                donations: pairs(donations),
                contributors: pairs(contributors),
                donation_bps: donations.iter().map(|s| s.bps).sum(),
                reads: RefCell::new(Vec::new()),
            }
        }
    }

    impl ChainRead for FakeChain {
        fn code(&self, address: &str) -> Result<Vec<u8>, String> {
            self.reads.borrow_mut().push(format!("code {address}"));
            Ok(self.code.clone())
        }

        fn call(&self, to: &str, data: &[u8]) -> Result<Vec<u8>, String> {
            self.reads
                .borrow_mut()
                .push(format!("call {to} {}", hex(data)));
            let answers: BTreeMap<Vec<u8>, Vec<u8>> = [
                (selector("token()"), addr_word(&self.token).to_vec()),
                (
                    selector("donationRecipients()"),
                    encode_shares(&self.donations),
                ),
                (
                    selector("contributors()"),
                    encode_shares(&self.contributors),
                ),
                (
                    selector("donationBps()"),
                    num_word(self.donation_bps.into()).to_vec(),
                ),
            ]
            .into_iter()
            .collect();
            answers
                .get(data)
                .cloned()
                .ok_or_else(|| "execution reverted".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{FakeChain, encode_shares};
    use super::*;

    const USDC: &str = "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238";
    const S: &str = "0x5555555555555555555555555555555555555555";
    const A: &str = "0x1111111111111111111111111111111111111111";
    const B: &str = "0x2222222222222222222222222222222222222222";
    const C: &str = "0x3333333333333333333333333333333333333333";

    fn share(a: &str, bps: u32) -> Share {
        Share {
            address: a.into(),
            bps,
            label: None,
        }
    }

    #[test]
    fn selectors_are_the_contracts() {
        // `cast sig "token()"` and `cast sig "contributors()"`.
        assert_eq!(hex(&selector("token()")), "0xfc0c546a");
        assert_eq!(hex(&selector("transfer(address,uint256)")), "0xa9059cbb");
    }

    #[test]
    fn decodes_address_and_share_arrays() {
        let v = vec![(A.to_string(), 300), (B.to_string(), 9700)];
        assert_eq!(
            shares(&encode_shares(&v)),
            Some(vec![(A.into(), 300), (B.into(), 9700)])
        );
        assert_eq!(shares(&encode_shares(&[])), Some(vec![]));
        // Cut short, or lengths that differ.
        let enc = encode_shares(&v);
        assert_eq!(shares(&enc[..enc.len() - 1]), None);
        let mut odd = enc.clone();
        odd[64 + 31] = 1;
        assert_eq!(shares(&odd), None);
    }

    #[test]
    fn a_matching_split_passes_in_any_order() {
        let d = [share(A, 300)];
        let c = [share(B, 9000), share(C, 700)];
        let mut f = FakeChain::matching(USDC, &d, &c);
        f.contributors.reverse();
        verify(&f, S, ("USDC", USDC), &d, &c).unwrap();
        assert_eq!(f.reads.borrow().len(), 5);
    }

    #[test]
    fn a_split_for_the_other_token_is_refused() {
        const USDT: &str = "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0";
        let d = [share(A, 300)];
        let c = [share(B, 9700)];
        // A USDT install given a split deployed for USDC.
        let f = FakeChain::matching(USDC, &d, &c);
        let e = verify(&f, S, ("USDT", USDT), &d, &c).unwrap_err();
        assert!(e.contains("token (the install's USDT)"), "{e}");
        assert!(e.contains(&format!("expected {USDT}")), "{e}");
        assert!(
            e.contains(&format!("found {}", USDC.to_ascii_lowercase())),
            "{e}"
        );
        // And the other way round.
        let f = FakeChain::matching(USDT, &d, &c);
        let e = verify(&f, S, ("USDC", USDC), &d, &c).unwrap_err();
        assert!(e.contains("token (the install's USDC)"), "{e}");
        // A USDT split for a USDT install passes.
        let f = FakeChain::matching(USDT, &d, &c);
        verify(&f, S, ("USDT", USDT), &d, &c).unwrap();
    }

    #[test]
    fn instructions_carry_the_constructor_arguments() {
        let t = instructions(USDC, &[share(A, 150), share(B, 150)], &[share(C, 9700)]);
        assert!(
            t.contains(&format!(
                "--constructor-args {USDC} '[{A},{B}]' '[150,150]' '[{C}]' '[9700]'"
            )),
            "{t}"
        );
        assert!(
            t.contains("forge create src/SulamSplit.sol:SulamSplit"),
            "{t}"
        );
        assert!(t.contains("--interactive --broadcast"), "{t}");
        // Found on Sepolia: forge's own fee estimate asked for more ETH than
        // the key held; the gas price is given, and the cost is said.
        assert!(
            t.contains("--gas-price \"$(cast gas-price --rpc-url"),
            "{t}"
        );
        assert!(t.contains("5.5 million gas on Sepolia"), "{t}");
        // That figure holds on Sepolia only (docs/design/chains.md#gas-per-order).
        assert!(t.contains("0.9 to 1.15 million gas"), "{t}");
        assert!(t.contains(RUNTIME_HASH), "{t}");
    }
}
