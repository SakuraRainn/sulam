//! Step 6, the stopgap (docs/design/installer.md, "Setup flow"): until
//! Eravon can deploy from the vault (request 5 in docs/design/eravon.md,
//! "What Sulam needs from Eravon"), the operator may deploy the split
//! themselves and give its address and creation transaction
//! (`split.address`, `split.tx`). This file checks that split on chain
//! before the installer uses it, and prints how to deploy one. It never
//! deploys or sends anything.
//!
//! The checks (docs/design/split.md, "Proving a split"):
//! - the runtime code's Keccak-256 is [`RUNTIME_HASH`];
//! - `split.tx` created the split: it is a plain creation (no `to`), it
//!   succeeded, its receipt's `contractAddress` is the split, and so is the
//!   address that follows from its sender and nonce;
//! - its input is exactly SulamSplit's creation code
//!   (`assets/sulam-split.initcode.hex`) followed by the ABI-encoded
//!   constructor arguments, and those arguments are the install's token
//!   and the shares in sulam.toml;
//! - `token()`, `donationRecipients()`, `contributors()` and
//!   `donationBps()` match too.
//!
//! The code hash alone is not enough: other creation code could write other
//! storage, such as `owed` and `totalOwed`, and still return the same
//! runtime code (contracts/split/test/SulamSplit.t.sol,
//! `test_codeHash_doesNotProveStorage`). With the creation code proved,
//! the only storage written at creation is the constructor's: the token,
//! the shares and the recipient lists, nothing owed
//! (`test_constructor_writesOnlyTheSharesAndToken`). That covers `owed` of
//! every address, which no getter read can: the getters show only the
//! recipients.

use sulam_core::Network;
use sulam_core::eth::rlp::{self, Item};

use crate::config::Share;
use crate::install::Ctx;

use super::chain::{ChainRead, Rpc};
use super::split::{RUNTIME_HASH, artifact, deployment, hex, keccak256};
use super::{nodes_of, open, said};

/// The chain's name as people write it (docs/design/chains.md).
pub fn chain_name(network: Network) -> &'static str {
    match network {
        Network::Sepolia => "Sepolia",
        Network::Base => "Base",
        Network::OpMainnet => "OP Mainnet",
        Network::EthereumMainnet => "Ethereum mainnet",
    }
}

/// The nodes to ask: Eravon's own for the install's chain
/// (`seller-chain-list`, CLI-SCHEMA.md §5), else `split.rpc_url`.
pub fn endpoints(ctx: &mut Ctx) -> Result<Vec<String>, String> {
    let network = ctx.state.network();
    let id = network.chain_id();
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
        Ok(_) => format!("Eravon's home lists no node for {}", chain_name(network)),
        Err(e) => said("seller-chain-list", e),
    };
    Err(format!(
        "cannot read the chain: {why}. Set split.rpc_url in sulam.toml to a \
         {} JSON-RPC URL, then run `sulam install --resume`.",
        chain_name(network)
    ))
}

/// The JSON-RPC reader on `endpoints`, for the install's chain.
pub fn rpc(ctx: &Ctx, endpoints: Vec<String>) -> Box<dyn ChainRead> {
    Box::new(Rpc::new(endpoints, ctx.state.network().chain_id()))
}

/// A transaction hash: `0x` and 64 hex digits.
pub fn check_tx_hash(s: &str) -> Result<(), String> {
    let ok = s.len() == 66 && s.starts_with("0x") && s[2..].bytes().all(|b| b.is_ascii_hexdigit());
    if ok {
        Ok(())
    } else {
        Err(format!(
            "split.tx: {s:?} is not a transaction hash (0x and 64 hex digits)"
        ))
    }
}

/// Checks the split at `address`, created by transaction `tx`, against
/// what step 6 would deploy: the split's token must be `token`, the
/// install's, named `symbol` in the refusal.
pub fn verify(
    chain: &dyn ChainRead,
    (address, tx): (&str, &str),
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

    let args = created_by(chain, address, tx)?;
    let want = |s: &[Share]| {
        sorted(
            s.iter()
                .map(|s| (s.address.to_ascii_lowercase(), s.bps.into())),
        )
    };
    if args.token != token.to_ascii_lowercase() {
        return Err(mismatch(
            &format!("constructor argument token (the install's {symbol})"),
            token,
            &args.token,
        ));
    }
    for (list, expected, found) in [
        (
            "constructor argument donation recipients",
            donations,
            &args.donations,
        ),
        (
            "constructor argument co-owners",
            contributors,
            &args.contributors,
        ),
    ] {
        let found = sorted(found.iter().cloned());
        if found != want(expected) {
            return Err(mismatch(list, &show(&want(expected)), &show(&found)));
        }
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
        if sorted(found.iter().cloned()) != want(expected) {
            return Err(mismatch(list, &show(&want(expected)), &show(&found)));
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

/// The constructor arguments a split was created with.
#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    /// Lowercase `0x…`.
    pub token: String,
    pub donations: Vec<(String, u128)>,
    pub contributors: Vec<(String, u128)>,
}

/// Proves that transaction `tx` created the split at `address` from
/// SulamSplit's creation code, and answers the constructor arguments it
/// carried.
pub fn created_by(chain: &dyn ChainRead, address: &str, tx: &str) -> Result<Args, String> {
    let refuse = |why: String| {
        format!(
            "the split at {address} is not proved to be made by SulamSplit's creation \
             code: {why}. Nothing was changed. Deploy the split with a plain creation \
             transaction, as step 6 prints (`forge create`), and give its hash as \
             split.tx."
        )
    };
    check_tx_hash(tx)?;
    let c = chain
        .creation(tx)?
        .ok_or_else(|| refuse(format!("the chain does not know transaction {tx}")))?;
    if let Some(to) = &c.to {
        return Err(refuse(format!(
            "transaction {tx} is a call to {to}, not a contract creation (a split made \
             by another contract is not accepted)"
        )));
    }
    if !c.succeeded {
        return Err(refuse(format!("transaction {tx} failed")));
    }
    let me = address.to_ascii_lowercase();
    if c.contract.as_deref() != Some(me.as_str()) {
        return Err(refuse(format!(
            "transaction {tx} created {}, not this address",
            c.contract.as_deref().unwrap_or("nothing")
        )));
    }
    if create_address(&c.from, c.nonce)? != me {
        return Err(refuse(format!(
            "this address does not follow from the sender and nonce of transaction {tx}"
        )));
    }
    let (initcode, _) = artifact()?;
    let Some(tail) = c.input.strip_prefix(initcode.as_slice()) else {
        return Err(refuse(format!(
            "the input of transaction {tx} is not SulamSplit's creation code. The code \
             hash alone does not prove a split: other creation code can write other \
             storage, such as amounts already owed"
        )));
    };
    let args = decode_args(tail)
        .ok_or_else(|| refuse("its constructor arguments do not decode".into()))?;
    // The input must be exactly the creation code and the arguments in
    // their one standard encoding: nothing more.
    let share = |v: &[(String, u128)]| -> Option<Vec<Share>> {
        v.iter()
            .map(|(a, b)| {
                Some(Share {
                    address: a.clone(),
                    bps: u32::try_from(*b).ok()?,
                    label: None,
                })
            })
            .collect()
    };
    let again = match (share(&args.donations), share(&args.contributors)) {
        (Some(d), Some(c)) => deployment(&initcode, &args.token, &d, &c).ok(),
        _ => None,
    };
    if again.as_deref() != Some(c.input.as_slice()) {
        return Err(refuse(
            "its input holds more than SulamSplit's creation code and constructor \
             arguments"
                .into(),
        ));
    }
    Ok(args)
}

/// The address a plain creation from `from` with `nonce` makes:
/// the last 20 bytes of keccak256(rlp([from, nonce])).
pub fn create_address(from: &str, nonce: u64) -> Result<String, String> {
    let from = sulam_core::eth::parse_address(from).ok_or("the sender is not an address")?;
    let enc = rlp::encode(&Item::List(vec![
        Item::bytes(&from),
        Item::uint(nonce.into()),
    ]));
    Ok(hex(&keccak256(&enc)[12..]))
}

/// The constructor's `(address, address[], uint256[], address[],
/// uint256[])`, the shares paired with their addresses.
fn decode_args(data: &[u8]) -> Option<Args> {
    let token = word_address(data, 0)?;
    let array = |head: usize| -> Option<Vec<[u8; 32]>> {
        let off = usize::try_from(word_uint(data, head)?).ok()?;
        let len = usize::try_from(word_uint(data, off)?).ok()?;
        (0..len)
            .map(|i| {
                let at = off.checked_add(32)?.checked_add(i.checked_mul(32)?)?;
                word(data, at)?.try_into().ok()
            })
            .collect()
    };
    let pair = |a: usize, b: usize| -> Option<Vec<(String, u128)>> {
        let (a, b) = (array(a)?, array(b)?);
        if a.len() != b.len() {
            return None;
        }
        a.iter()
            .zip(&b)
            .map(|(a, b)| Some((word_address(a, 0)?, word_uint(b, 0)?)))
            .collect()
    };
    Some(Args {
        token,
        donations: pair(32, 64)?,
        contributors: pair(96, 128)?,
    })
}

/// What the operator runs to deploy the split themselves on `network`.
/// Only printed: the installer never runs it.
pub fn instructions(
    network: Network,
    token: &str,
    donations: &[Share],
    contributors: &[Share],
) -> String {
    let addrs = |s: &[Share]| {
        let v: Vec<&str> = s.iter().map(|s| s.address.as_str()).collect();
        format!("'[{}]'", v.join(","))
    };
    let bps = |s: &[Share]| {
        let v: Vec<String> = s.iter().map(|s| s.bps.to_string()).collect();
        format!("'[{}]'", v.join(","))
    };
    let name = chain_name(network);
    let rpc = format!("<a {name} RPC URL>");
    let gas = gas(network);
    let eth = eth(network);
    format!(
        "  You may deploy the split yourself on {name}, from a key of your own; the \
         split has no owner, so the key does not matter. Deploy it with a plain \
         transaction from that key, as below, not through another contract.\n\
         \x20   1. In a checkout of the Sulam repository at this installer's release:\n\
         \x20        nix develop\n\
         \x20        cd contracts/split\n\
         \x20   2. Deploy (forge asks for the private key; it is not put on the command line). \
         It uses {gas}; {eth}. \
         The gas price is given, since forge's own estimate can ask for more ETH than the \
         key holds (\"insufficient funds\"):\n\
         \x20        forge create src/SulamSplit.sol:SulamSplit --rpc-url {rpc} \\\n\
         \x20          --interactive --broadcast \\\n\
         \x20          --gas-price \"$(cast gas-price --rpc-url {rpc})\" \\\n\
         \x20          --constructor-args {token} {} {} {} {}\n\
         \x20   3. Optional check: `cast codehash <split address> --rpc-url {rpc}` \
         gives {RUNTIME_HASH}.\n\
         \x20   4. Under [split] in sulam.toml put `address = \"<split address>\"` (forge's \
         \"Deployed to\") and `tx = \"<transaction hash>\"` (forge's \"Transaction hash\"), with \
         these donations and co-owners as [[split.donations]] and [[split.contributors]], then \
         run `sulam install --resume`. The installer checks the code hash, that this \
         transaction created the split from SulamSplit's creation code with these \
         arguments, the token and the shares before it uses the split.\n",
        addrs(donations),
        bps(donations),
        addrs(contributors),
        bps(contributors),
    )
}

/// The gas a split's creation uses on `network`, directly or through the
/// factory (docs/design/split-factory.md, "Costs").
pub(super) fn gas(network: Network) -> &'static str {
    // docs/design/chains.md#gas-per-order: Sepolia's Glamsterdam upgrade
    // (EIP-8037) charges more for new code and storage.
    if network == Network::Sepolia {
        "about 5.5 million gas on Sepolia, which charges more for new code and storage \
         since its Glamsterdam upgrade (EIP-8037; about 0.9 to 1.15 million gas on Base, \
         OP Mainnet and Ethereum mainnet, which have not made that upgrade)"
    } else {
        "about 0.9 to 1.15 million gas (1 to 5 recipients)"
    }
}

/// What the sending key needs in ETH for [`gas`].
pub(super) fn eth(network: Network) -> String {
    if network == Network::Sepolia {
        "the key needs about 0.01 Sepolia ETH".to_string()
    } else {
        format!(
            "the key needs ETH on {} for it: check the cost at today's gas price first",
            chain_name(network)
        )
    }
}

/// The 4-byte selector of a function signature.
pub(super) fn selector(sig: &str) -> Vec<u8> {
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
pub(super) fn word_address(data: &[u8], at: usize) -> Option<String> {
    let w = word(data, at)?;
    if w[..12].iter().any(|&b| b != 0) {
        return None;
    }
    Some(hex(&w[12..]))
}

/// `(address[], uint256[])` as returned by `donationRecipients()` and
/// `contributors()`, paired up; `None` if the two lengths differ.
pub(super) fn shares(data: &[u8]) -> Option<Vec<(String, u128)>> {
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

pub(super) fn sorted(it: impl Iterator<Item = (String, u128)>) -> Vec<(String, u128)> {
    let mut v: Vec<_> = it.collect();
    v.sort();
    v
}

pub(super) fn show(v: &[(String, u128)]) -> String {
    let items: Vec<String> = v.iter().map(|(a, b)| format!("{a} {b} bps")).collect();
    format!("[{}]", items.join(", "))
}

#[cfg(test)]
pub mod testing {
    //! A stand-in for the chain, answering from memory.
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use super::super::chain::Creation;

    /// A split as the chain would show it.
    pub struct FakeChain {
        pub code: Vec<u8>,
        pub token: String,
        pub donations: Vec<(String, u32)>,
        pub contributors: Vec<(String, u32)>,
        pub donation_bps: u32,
        /// The transaction [`TX`], if the chain knows it.
        pub created: Option<Creation>,
        /// Every read, as `code <addr>`, `call <addr> <selector>` or
        /// `tx <hash>`.
        pub reads: RefCell<Vec<String>>,
    }

    /// The key that deployed the fake split, with nonce 0.
    pub const DEPLOYER: &str = "0x7777777777777777777777777777777777777777";
    /// The transaction that created it.
    pub const TX: &str = "0x00000000000000000000000000000000000000000000000000000000000000aa";

    /// The fake split's address: the one [`DEPLOYER`]'s first creation makes.
    pub fn split_address() -> String {
        create_address(DEPLOYER, 0).unwrap()
    }

    /// A creation code that writes `presets` (slot, value) and then
    /// returns `runtime`: what a forged split is made with
    /// (SulamSplit.t.sol, `test_codeHash_doesNotProveStorage`).
    pub fn forged_initcode(runtime: &[u8], presets: &[([u8; 32], [u8; 32])]) -> Vec<u8> {
        let mut code = Vec::new();
        for (slot, value) in presets {
            code.push(0x7f); // PUSH32 value
            code.extend_from_slice(value);
            code.push(0x7f); // PUSH32 slot
            code.extend_from_slice(slot);
            code.push(0x55); // SSTORE
        }
        let len = u16::try_from(runtime.len()).unwrap().to_be_bytes();
        let offset = u16::try_from(code.len() + 15).unwrap().to_be_bytes();
        code.extend_from_slice(&[
            0x61, len[0], len[1], 0x61, offset[0], offset[1], 0x60, 0, 0x39,
        ]);
        code.extend_from_slice(&[0x61, len[0], len[1], 0x60, 0, 0xf3]);
        code.extend_from_slice(runtime);
        code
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
            let (initcode, runtime) = super::super::split::artifact().unwrap();
            let input = deployment(&initcode, token, donations, contributors).unwrap();
            FakeChain {
                code: runtime,
                token: token.into(),
                donations: pairs(donations),
                contributors: pairs(contributors),
                donation_bps: donations.iter().map(|s| s.bps).sum(),
                created: Some(Creation {
                    from: DEPLOYER.into(),
                    nonce: 0,
                    to: None,
                    input,
                    succeeded: true,
                    contract: Some(split_address()),
                }),
                reads: RefCell::new(Vec::new()),
            }
        }

        /// The creation transaction, to change in a test.
        pub fn tx(&mut self) -> &mut Creation {
            self.created.as_mut().unwrap()
        }
    }

    impl ChainRead for FakeChain {
        fn balance(&self, address: &str) -> Result<u128, String> {
            self.reads.borrow_mut().push(format!("balance {address}"));
            Err("the split check reads no balance".into())
        }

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

        fn creation(&self, hash: &str) -> Result<Option<Creation>, String> {
            self.reads.borrow_mut().push(format!("tx {hash}"));
            Ok(self.created.clone().filter(|_| hash == TX))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{DEPLOYER, FakeChain, TX, encode_shares, forged_initcode, split_address};
    use super::*;

    const USDC: &str = "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238";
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
        let s = split_address();
        verify(&f, (&s, TX), ("USDC", USDC), &d, &c).unwrap();
        assert_eq!(f.reads.borrow().len(), 6);
    }

    #[test]
    fn a_split_for_the_other_token_is_refused() {
        const USDT: &str = "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0";
        let d = [share(A, 300)];
        let c = [share(B, 9700)];
        // A USDT install given a split deployed for USDC.
        let s = split_address();
        let s = (s.as_str(), TX);
        let f = FakeChain::matching(USDC, &d, &c);
        let e = verify(&f, s, ("USDT", USDT), &d, &c).unwrap_err();
        assert!(e.contains("token (the install's USDT)"), "{e}");
        assert!(e.contains(&format!("expected {USDT}")), "{e}");
        assert!(
            e.contains(&format!("found {}", USDC.to_ascii_lowercase())),
            "{e}"
        );
        // And the other way round.
        let f = FakeChain::matching(USDT, &d, &c);
        let e = verify(&f, s, ("USDC", USDC), &d, &c).unwrap_err();
        assert!(e.contains("token (the install's USDC)"), "{e}");
        // A USDT split for a USDT install passes.
        let f = FakeChain::matching(USDT, &d, &c);
        verify(&f, s, ("USDT", USDT), &d, &c).unwrap();
    }

    #[test]
    fn instructions_carry_the_constructor_arguments() {
        let t = instructions(
            Network::Sepolia,
            USDC,
            &[share(A, 150), share(B, 150)],
            &[share(C, 9700)],
        );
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

    #[test]
    fn instructions_name_the_network_and_ask_for_the_transaction() {
        const BASE_USDC: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
        let t = instructions(
            Network::Base,
            BASE_USDC,
            &[share(A, 300)],
            &[share(B, 9700)],
        );
        assert!(t.contains("on Base"), "{t}");
        assert!(t.contains("about 0.9 to 1.15 million gas"), "{t}");
        assert!(!t.contains("5.5 million"), "{t}");
        assert!(t.contains("--rpc-url <a Base RPC URL>"), "{t}");
        assert!(!t.contains("Sepolia"), "{t}");
        assert!(t.contains("tx = \"<transaction hash>\""), "{t}");
        assert!(
            t.contains(&format!("--constructor-args {BASE_USDC} ")),
            "{t}"
        );
    }

    /// The fake split for A 300 / B 9700, and what `verify` says of it.
    fn check(tweak: impl FnOnce(&mut FakeChain)) -> Result<(), String> {
        let d = [share(A, 300)];
        let c = [share(B, 9700)];
        let mut f = FakeChain::matching(USDC, &d, &c);
        tweak(&mut f);
        verify(&f, (&split_address(), TX), ("USDC", USDC), &d, &c)
    }

    fn word(n: u128) -> [u8; 32] {
        let mut w = [0u8; 32];
        w[16..].copy_from_slice(&n.to_be_bytes());
        w
    }

    /// Finding 1 of the pre-mainnet review: creation code that presets
    /// `totalOwed` (slot 9) and `owed[B]` (slot 8), then returns SulamSplit's
    /// runtime code. The code hash and every getter match; the creation
    /// check refuses it.
    #[test]
    fn a_forged_storage_split_is_refused() {
        let (_, runtime) = artifact().unwrap();
        let mut key = [0u8; 64];
        key[12..32].copy_from_slice(&sulam_core::eth::parse_address(B).unwrap());
        key[63] = 8;
        let owed_b = keccak256(&key);
        let forged = forged_initcode(
            &runtime,
            &[
                (word(9), word(1_000_000_000_000)),
                (owed_b, word(1_000_000_000_000)),
            ],
        );
        let e = check(|f| {
            let honest = f.tx().input.clone();
            let (initcode, _) = artifact().unwrap();
            // The same constructor arguments after the forged code.
            let mut input = forged.clone();
            input.extend_from_slice(&honest[initcode.len()..]);
            f.tx().input = input;
        })
        .unwrap_err();
        assert!(
            e.contains("not proved to be made by SulamSplit's creation code"),
            "{e}"
        );
        assert!(e.contains("is not SulamSplit's creation code"), "{e}");
        assert!(e.contains("Nothing was changed"), "{e}");
        // The getters alone would have passed it: same code, same answers.
        check(|_| {}).unwrap();
    }

    #[test]
    fn the_creation_transaction_must_be_known_and_a_plain_creation() {
        let e = check(|f| f.created = None).unwrap_err();
        assert!(
            e.contains(&format!("does not know transaction {TX}")),
            "{e}"
        );
        let e = check(|f| f.tx().to = Some(C.to_ascii_lowercase())).unwrap_err();
        assert!(e.contains("not a contract creation"), "{e}");
        let e = check(|f| f.tx().succeeded = false).unwrap_err();
        assert!(e.contains("failed"), "{e}");
    }

    #[test]
    fn the_creation_transaction_must_have_made_this_address() {
        let e = check(|f| f.tx().contract = Some(C.to_ascii_lowercase())).unwrap_err();
        assert!(
            e.contains(&format!("created {}", C.to_ascii_lowercase())),
            "{e}"
        );
        // The receipt names the split, but the sender and nonce make another
        // address.
        let e = check(|f| f.tx().nonce = 1).unwrap_err();
        assert!(e.contains("sender and nonce"), "{e}");
        let e = check(|f| f.tx().from = C.to_ascii_lowercase()).unwrap_err();
        assert!(e.contains("sender and nonce"), "{e}");
    }

    #[test]
    fn the_creation_input_must_be_exactly_code_and_arguments() {
        // A byte more after the arguments.
        let e = check(|f| f.tx().input.push(0)).unwrap_err();
        assert!(e.contains("holds more than"), "{e}");
        // Arguments cut short.
        let e = check(|f| {
            f.tx().input.pop();
        })
        .unwrap_err();
        assert!(
            e.contains("do not decode") || e.contains("holds more than"),
            "{e}"
        );
        // Other arguments than the shares in sulam.toml, under the same code.
        let e = check(|f| {
            let (initcode, _) = artifact().unwrap();
            f.tx().input =
                deployment(&initcode, USDC, &[share(A, 300)], &[share(C, 9700)]).unwrap();
        })
        .unwrap_err();
        assert!(e.contains("constructor argument co-owners"), "{e}");
        let e = check(|f| {
            let (initcode, _) = artifact().unwrap();
            f.tx().input = deployment(&initcode, C, &[share(A, 300)], &[share(B, 9700)]).unwrap();
        })
        .unwrap_err();
        assert!(e.contains("constructor argument token"), "{e}");
    }

    #[test]
    fn a_transaction_hash_is_checked_before_asking() {
        let d = [share(A, 300)];
        let c = [share(B, 9700)];
        let f = FakeChain::matching(USDC, &d, &c);
        let e = verify(&f, (&split_address(), "0x12"), ("USDC", USDC), &d, &c).unwrap_err();
        assert!(e.contains("not a transaction hash"), "{e}");
        assert!(!f.reads.borrow().iter().any(|r| r.starts_with("tx ")));
    }

    #[test]
    fn create_addresses_follow_sender_and_nonce() {
        // The first contract of 0x6ac7ea33f8831ea9dcc53393aaa88b25a785dbf0
        // (Ethereum yellow paper example, as in many libraries' tests).
        assert_eq!(
            create_address("0x6ac7ea33f8831ea9dcc53393aaa88b25a785dbf0", 0).unwrap(),
            "0xcd234a471b72ba2f1ccf0a70fcaba648a5eecd8d"
        );
        assert_eq!(
            create_address("0x6ac7ea33f8831ea9dcc53393aaa88b25a785dbf0", 1).unwrap(),
            "0x343c43a37d37dff08ae8c4a11544c718abb4fcf8"
        );
        assert_ne!(create_address(DEPLOYER, 0), create_address(DEPLOYER, 1));
    }

    #[test]
    fn constructor_arguments_decode_back() {
        let (initcode, _) = artifact().unwrap();
        let d = [share(A, 150), share(B, 150)];
        let c = [share(C, 9700)];
        let input = deployment(&initcode, USDC, &d, &c).unwrap();
        let args = decode_args(&input[initcode.len()..]).unwrap();
        assert_eq!(args.token, USDC.to_ascii_lowercase());
        assert_eq!(args.donations, [(A.into(), 150), (B.into(), 150)]);
        assert_eq!(args.contributors, [(C.into(), 9700)]);
    }
}
