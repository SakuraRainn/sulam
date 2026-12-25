//! Step 6 with the split factory (docs/design/split-factory.md, "Installer
//! step 6" and "Proving a split made by the factory").
//!
//! From the token and the shares in sulam.toml the installer computes the
//! address the factory gives the split (CREATE2), and checks it against the
//! factory's own `predict` on the chain. If a split is there and proves as a
//! factory split, step 6 takes it and sends nothing. Otherwise it prints the
//! three ways to make the one `create` call (the split page, the explorer's
//! "Write contract" form, `cast send`) and waits until the split is there.
//! The operator never types back an address or a transaction hash. The
//! installer sends nothing: the seller key is in Eravon's vault, and Eravon
//! has no verb that sends a contract call with it (docs/design/eravon.md,
//! "What Sulam needs from Eravon", item 5).
//!
//! The proof of a factory split: the code hash is SulamSplit's released one;
//! the token and the shares its getters return, ABI-encoded as constructor
//! arguments in that order, give through CREATE2 from the recorded factory
//! (salt `keccak256(args)`, creation code `SPLIT_INITCODE ++ args`) exactly
//! the split's address. CREATE2 binds the creation code and its arguments,
//! so the split started with nothing owed (docs/design/split.md, "Proving a
//! split"), and no transaction needs to be found.

use std::time::Duration;

use sulam_core::Network;
use sulam_core::eth::{checksum, parse_address};

use crate::config::Share;
use crate::install::{Ctx, Stop};

use super::chain::ChainRead;
use super::split::{RUNTIME_HASH, artifact, deployment, hex, keccak256, unhex};
use super::split_check::{Args, chain_name, selector, shares, show, sorted, word_address};

// The factory: server/installer/assets/sulam-split-factory.address and .runtime.hex.
const ADDRESS_FILE: &str = include_str!("../../assets/sulam-split-factory.address");
const RUNTIME_FILE: &str = include_str!("../../assets/sulam-split-factory.runtime.hex");

/// The split page (docs/design/split-factory.md, "The split page").
pub const PAGE: &str = "https://sulamproject.org/split/";
/// How often step 6 looks for the split while it waits.
pub const POLL: Duration = Duration::from_secs(5);

const CREATE: &str = "create(address,address[],uint256[],address[],uint256[])";
const PREDICT: &str = "predict(address,address[],uint256[],address[],uint256[])";

/// The split factory this installer's release records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Factory {
    /// EIP-55.
    pub address: String,
    /// Keccak-256 of its runtime code, `0x…`.
    pub code_hash: String,
}

impl Factory {
    /// The factory of this build; `None` while the asset holds the zero
    /// placeholder (no factory in this build: step 6 works as before).
    pub fn released() -> Option<Factory> {
        Factory::parse(ADDRESS_FILE, RUNTIME_FILE)
    }

    /// A factory from an address and its runtime code in hex; `None` for
    /// the zero address or anything that does not read.
    pub fn parse(address: &str, runtime_hex: &str) -> Option<Factory> {
        let a = parse_address(address.trim())?;
        if a == [0u8; 20] {
            return None;
        }
        let code = unhex(runtime_hex)?;
        if code.is_empty() {
            return None;
        }
        Some(Factory {
            address: checksum(&a),
            code_hash: hex(&keccak256(&code)),
        })
    }

    fn bytes(&self) -> [u8; 20] {
        parse_address(&self.address).expect("checked in parse")
    }
}

/// `abi.encode(token, donationRecipients, donationShares, contributors,
/// contributorShares)`: SulamSplit's constructor arguments.
pub fn args(token: &str, donations: &[Share], contributors: &[Share]) -> Result<Vec<u8>, String> {
    deployment(&[], token, donations, contributors)
}

/// The CREATE2 address: the last 20 bytes of
/// `keccak256(0xff ++ deployer ++ salt ++ init_hash)`.
pub fn create2(deployer: &[u8; 20], salt: &[u8; 32], init_hash: &[u8; 32]) -> String {
    let mut b = Vec::with_capacity(85);
    b.push(0xff);
    b.extend_from_slice(deployer);
    b.extend_from_slice(salt);
    b.extend_from_slice(init_hash);
    let h = keccak256(&b);
    let mut a = [0u8; 20];
    a.copy_from_slice(&h[12..]);
    checksum(&a)
}

/// The split's address for constructor arguments `args` (EIP-55).
pub fn predicted(factory: &Factory, args: &[u8]) -> Result<String, String> {
    let (initcode, _) = artifact()?;
    let init = [initcode.as_slice(), args].concat();
    Ok(create2(
        &factory.bytes(),
        &keccak256(args),
        &keccak256(&init),
    ))
}

/// The part of the split page's link after `#`: the chain, the token and
/// the shares (`d` donations, `c` co-owners, `address:bps` each).
pub fn fragment(chain_id: u64, token: &str, donations: &[Share], contributors: &[Share]) -> String {
    let list = |s: &[Share]| {
        let v: Vec<String> = s
            .iter()
            .map(|s| format!("{}:{}", eip55(&s.address), s.bps))
            .collect();
        v.join(",")
    };
    format!(
        "v=1&chain={chain_id}&token={}&d={}&c={}",
        eip55(token),
        list(donations),
        list(contributors)
    )
}

/// The split page with the shop's arguments filled in.
pub fn link(chain_id: u64, token: &str, donations: &[Share], contributors: &[Share]) -> String {
    format!(
        "{PAGE}#{}",
        fragment(chain_id, token, donations, contributors)
    )
}

/// An address as EIP-55, or as given if it does not read (checked earlier).
fn eip55(a: &str) -> String {
    parse_address(a).map_or_else(|| a.to_string(), |b| checksum(&b))
}

fn addresses(s: &[Share]) -> String {
    let v: Vec<String> = s.iter().map(|s| eip55(&s.address)).collect();
    format!("[{}]", v.join(","))
}

fn bps(s: &[Share]) -> String {
    let v: Vec<String> = s.iter().map(|s| s.bps.to_string()).collect();
    format!("[{}]", v.join(","))
}

/// What the operator does to create the split: the split page, the
/// explorer's form, or `cast send`. Only printed.
pub fn instructions(
    factory: &Factory,
    network: Network,
    token: &str,
    donations: &[Share],
    contributors: &[Share],
) -> String {
    let name = chain_name(network);
    let f = &factory.address;
    let (da, ds) = (addresses(donations), bps(donations));
    let (ca, cs) = (addresses(contributors), bps(contributors));
    let token = eip55(token);
    format!(
        "  Create it with one call to the split factory, from any wallet of yours with a \
         little ETH on {name}. Not the seller key: the split has no owner, so the wallet \
         does not matter. {cost} One of:\n\
         \x20   1. The split page, with these shares filled in. It asks your browser wallet \
         to send the call:\n\
         \x20        {link}\n\
         \x20   2. The explorer's \"Write contract\" page of the factory {f}, function create:\n\
         \x20        token               {token}\n\
         \x20        donationRecipients  {da}\n\
         \x20        donationShares      {ds}\n\
         \x20        contributors        {ca}\n\
         \x20        contributorShares   {cs}\n\
         \x20   3. Foundry's cast. First run `read -rs R` and paste a {name} JSON-RPC URL \
         (it stays out of the shell history). Then run this; cast asks for the wallet's \
         private key, which is not put on the command line. The gas price is given, \
         since cast's own estimate can ask for more ETH than the wallet holds:\n\
         \x20        cast send {f} \"{CREATE}\" {token} \"{da}\" \"{ds}\" \"{ca}\" \"{cs}\" \
         --rpc-url \"$R\" --interactive \\\n\
         \x20          --gas-price \"$(cast gas-price --rpc-url \"$R\")\"\n\
         \x20 The installer finds the split by itself: you do not need to copy its address \
         or the transaction into sulam.toml.\n",
        cost = cost(network),
        link = link(network.chain_id(), &token, donations, contributors),
    )
}

/// What the `create` call costs (docs/design/split-factory.md, "Costs").
fn cost(network: Network) -> &'static str {
    if network == Network::Sepolia {
        "It uses about 5.5 million gas on Sepolia; the wallet needs about 0.01 Sepolia ETH."
    } else {
        "It uses about 1.2 million gas."
    }
}

/// Proves that the split at `address` was made by `factory`: answers the
/// constructor arguments, read from its getters.
pub fn prove(chain: &dyn ChainRead, factory: &Factory, address: &str) -> Result<Args, String> {
    let refuse = |why: String| {
        format!(
            "the split at {address} is not proved to be made by the split factory \
             {}: {why}. Nothing was changed.",
            factory.address
        )
    };
    let code = chain.code(address)?;
    if code.is_empty() {
        return Err(refuse("there is no code at that address".into()));
    }
    let found = hex(&keccak256(&code));
    if found != RUNTIME_HASH {
        return Err(refuse(format!(
            "its code hash is {found}, not SulamSplit's {RUNTIME_HASH}"
        )));
    }
    let got = chain.call(address, &selector("token()"))?;
    let token = word_address(&got, 0).ok_or("token(): the answer is not an address")?;
    let mut lists = Vec::new();
    for getter in ["donationRecipients()", "contributors()"] {
        let got = chain.call(address, &selector(getter))?;
        lists.push(shares(&got).ok_or_else(|| format!("{getter}: the answer does not decode"))?);
    }
    let contributors = lists.pop().unwrap_or_default();
    let donations = lists.pop().unwrap_or_default();
    let as_shares = |v: &[(String, u128)]| -> Result<Vec<Share>, String> {
        v.iter()
            .map(|(a, b)| {
                Ok(Share {
                    address: a.clone(),
                    bps: u32::try_from(*b).map_err(|_| refuse(format!("a share of {b} bps")))?,
                    label: None,
                })
            })
            .collect()
    };
    let encoded = args(&token, &as_shares(&donations)?, &as_shares(&contributors)?)?;
    let made = predicted(factory, &encoded)?;
    if !made.eq_ignore_ascii_case(address) {
        return Err(refuse(format!(
            "its token and shares give the factory address {made}, not this one"
        )));
    }
    Ok(Args {
        token,
        donations,
        contributors,
    })
}

/// The proved arguments against the install's token and sulam.toml's
/// shares, in any order.
pub fn matches(
    address: &str,
    args: &Args,
    (symbol, token): (&str, &str),
    donations: &[Share],
    contributors: &[Share],
) -> Result<(), String> {
    let mismatch = |what: &str, expected: &str, found: &str| {
        format!(
            "the split at {address} does not match: {what}: expected {expected}, found \
             {found}. Nothing was changed. Fix sulam.toml, or remove split.address to \
             create the split these shares give."
        )
    };
    if !args.token.eq_ignore_ascii_case(token) {
        return Err(mismatch(
            &format!("token (the install's {symbol})"),
            token,
            &args.token,
        ));
    }
    let want = |s: &[Share]| {
        sorted(
            s.iter()
                .map(|s| (s.address.to_ascii_lowercase(), s.bps.into())),
        )
    };
    for (what, expected, found) in [
        ("donation recipients", donations, &args.donations),
        ("co-owners", contributors, &args.contributors),
    ] {
        let found = sorted(found.iter().cloned());
        if found != want(expected) {
            return Err(mismatch(what, &show(&want(expected)), &show(&found)));
        }
    }
    Ok(())
}

/// Checks the factory on the chain: its code has the recorded hash, and its
/// `predict` gives `expected` for `args`.
fn check_factory(
    chain: &dyn ChainRead,
    factory: &Factory,
    network: Network,
    args: &[u8],
    expected: &str,
) -> Result<(), String> {
    let name = chain_name(network);
    let wrong = |why: String| {
        format!(
            "the split factory {} on {name} {why}. Either this is the wrong factory or \
             the wrong chain. Nothing was sent.",
            factory.address
        )
    };
    let code = chain.code(&factory.address)?;
    if code.is_empty() {
        return Err(wrong("has no code: it is not deployed there".into()));
    }
    let found = hex(&keccak256(&code));
    if found != factory.code_hash {
        return Err(wrong(format!(
            "has the code hash {found}, not the recorded {}",
            factory.code_hash
        )));
    }
    let call = [selector(PREDICT).as_slice(), args].concat();
    let got = chain.call(&factory.address, &call)?;
    let said = word_address(&got, 0).ok_or("predict: the answer is not an address")?;
    if !said.eq_ignore_ascii_case(expected) {
        return Err(wrong(format!(
            "predicts the split at {said}, but these shares give {expected}"
        )));
    }
    Ok(())
}

/// Step 6 through the factory: finds the split for these shares, or prints
/// how to create it and waits (checking every `every`) until it is there.
/// Answers its address once proved. An unattended install does not wait:
/// [`Stop::Waiting`].
pub fn find_or_wait(
    ctx: &mut Ctx,
    chain: &dyn ChainRead,
    factory: &Factory,
    every: Duration,
    (donations, contributors): (&[Share], &[Share]),
) -> Result<String, Stop> {
    let network = ctx.state.network();
    let symbol = ctx.state.token().symbol();
    let token = super::token_address(ctx);
    let encoded = args(token, donations, contributors)?;
    let split = predicted(factory, &encoded)?;
    check_factory(chain, factory, network, &encoded, &split)?;
    sulam_core::outln!(
        "  Through the split factory {}, these shares give the split address {split}.",
        factory.address
    );
    let proved = |chain: &dyn ChainRead| -> Result<(), String> {
        let a = prove(chain, factory, &split)?;
        matches(&split, &a, (symbol, token), donations, contributors)?;
        sulam_core::outln!(
            "  The split is there: its code hash is SulamSplit's, and the factory made it \
             with these shares."
        );
        Ok(())
    };
    if !chain.code(&split)?.is_empty() {
        proved(chain)?;
        return Ok(split);
    }
    sulam_core::outln!("  No split is there yet.");
    sulam_core::out!(
        "{}",
        instructions(factory, network, token, donations, contributors)
    );
    if ctx.state.unattended {
        return Err(Stop::Waiting(format!(
            "no split at {split} on {} yet. Create it as above, then run `sulam install \
             --resume --unattended`.",
            chain_name(network)
        )));
    }
    sulam_core::outln!(
        "  Waiting for the split at {split}, checking every {} seconds. Ctrl-C stops; \
         `sulam install --resume` waits again.",
        every.as_secs()
    );
    let mut failing = false;
    loop {
        std::thread::sleep(every);
        match chain.code(&split) {
            Ok(code) if code.is_empty() => failing = false,
            Ok(_) => {
                proved(chain)?;
                return Ok(split);
            }
            Err(e) => {
                if !failing {
                    sulam_core::outln!("  could not read the chain ({e}); trying again…");
                }
                failing = true;
            }
        }
    }
}

/// `split.address` alone: a split made by the factory, proved without a
/// transaction.
pub fn given(
    ctx: &Ctx,
    chain: &dyn ChainRead,
    factory: &Factory,
    address: &str,
    (donations, contributors): (&[Share], &[Share]),
) -> Result<(), String> {
    let symbol = ctx.state.token().symbol();
    let token = super::token_address(ctx);
    let a = prove(chain, factory, address).map_err(|e| {
        format!(
            "{e} A split deployed directly needs the hash of the transaction that created \
             it as tx under [split] in sulam.toml."
        )
    })?;
    matches(address, &a, (symbol, token), donations, contributors)
}

#[cfg(test)]
pub mod testing {
    //! A chain holding a factory and, once `appears` reads have passed, the
    //! split it makes.
    use super::*;
    use std::cell::{Cell, RefCell};

    use super::super::chain::Creation;
    use super::super::split_check::testing::encode_shares;

    /// A made-up factory, not on any chain.
    pub const FACTORY: &str = "0x5555555555555555555555555555555555555555";
    /// Its made-up runtime code.
    pub const FACTORY_RUNTIME: &str = "0x60016002";

    pub fn factory() -> Factory {
        Factory::parse(FACTORY, FACTORY_RUNTIME).unwrap()
    }

    pub struct FactoryChain {
        pub factory: Factory,
        pub factory_code: Vec<u8>,
        /// The split's address, lowercase.
        pub split: String,
        pub split_code: Vec<u8>,
        pub token: String,
        pub donations: Vec<(String, u32)>,
        pub contributors: Vec<(String, u32)>,
        /// What `predict` answers; the split's address unless changed.
        pub predict: String,
        /// Reads of the split's code that still find nothing.
        pub appears: Cell<usize>,
        pub reads: RefCell<Vec<String>>,
    }

    impl FactoryChain {
        /// A chain where the factory made the split for these shares.
        pub fn made(token: &str, donations: &[Share], contributors: &[Share]) -> FactoryChain {
            let f = factory();
            let split = predicted(&f, &args(token, donations, contributors).unwrap())
                .unwrap()
                .to_ascii_lowercase();
            let pairs = |s: &[Share]| s.iter().map(|s| (s.address.clone(), s.bps)).collect();
            FactoryChain {
                factory: f,
                factory_code: unhex(FACTORY_RUNTIME).unwrap(),
                predict: split.clone(),
                split,
                split_code: artifact().unwrap().1,
                token: token.into(),
                donations: pairs(donations),
                contributors: pairs(contributors),
                appears: Cell::new(0),
                reads: RefCell::new(Vec::new()),
            }
        }

        fn word(a: &str) -> Vec<u8> {
            let mut w = vec![0u8; 12];
            w.extend_from_slice(&parse_address(a).unwrap());
            w
        }
    }

    impl ChainRead for FactoryChain {
        fn balance(&self, _: &str) -> Result<u128, String> {
            Err("no balance here".into())
        }

        fn code(&self, address: &str) -> Result<Vec<u8>, String> {
            let a = address.to_ascii_lowercase();
            self.reads.borrow_mut().push(format!("code {a}"));
            if a == self.factory.address.to_ascii_lowercase() {
                return Ok(self.factory_code.clone());
            }
            if a == self.split {
                if self.appears.get() > 0 {
                    self.appears.set(self.appears.get() - 1);
                    return Ok(Vec::new());
                }
                return Ok(self.split_code.clone());
            }
            Ok(Vec::new())
        }

        fn call(&self, to: &str, data: &[u8]) -> Result<Vec<u8>, String> {
            let to = to.to_ascii_lowercase();
            self.reads
                .borrow_mut()
                .push(format!("call {to} {}", hex(&data[..4.min(data.len())])));
            if to == self.factory.address.to_ascii_lowercase() {
                if data.starts_with(&selector(PREDICT)) {
                    return Ok(Self::word(&self.predict));
                }
                return Err("execution reverted".into());
            }
            if to != self.split {
                return Ok(Vec::new());
            }
            if data == selector("token()") {
                Ok(Self::word(&self.token))
            } else if data == selector("donationRecipients()") {
                Ok(encode_shares(&self.donations))
            } else if data == selector("contributors()") {
                Ok(encode_shares(&self.contributors))
            } else {
                Err("execution reverted".into())
            }
        }

        fn creation(&self, _: &str) -> Result<Option<Creation>, String> {
            panic!("a factory split is proved without a transaction")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{FACTORY, FactoryChain, factory};
    use super::*;

    const A: &str = "0x1111111111111111111111111111111111111111";
    const B: &str = "0x2222222222222222222222222222222222222222";
    const C: &str = "0x3333333333333333333333333333333333333333";
    const D: &str = "0x4444444444444444444444444444444444444444";
    const USDC: &str = "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238";

    fn share(a: &str, bps: u32) -> Share {
        Share {
            address: a.into(),
            bps,
            label: None,
        }
    }

    /// The shipped asset: the zero placeholder (no factory in this build),
    /// or a factory that reads. Either way the constant is the asset file
    /// itself (`include_str!`), so it cannot differ from it.
    #[test]
    fn the_factory_constant_is_the_asset() {
        let on_disk = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/sulam-split-factory.address"
        ))
        .unwrap();
        assert_eq!(on_disk, ADDRESS_FILE);
        assert!(on_disk.ends_with('\n') && on_disk.lines().count() == 1);
        let zero = parse_address(on_disk.trim()) == Some([0u8; 20]);
        match Factory::released() {
            None => assert!(zero, "a factory address that does not read: {on_disk:?}"),
            Some(f) => {
                assert!(!zero);
                assert_eq!(f.address, on_disk.trim(), "EIP-55 in the asset");
            }
        }
    }

    #[test]
    fn the_zero_placeholder_is_no_factory() {
        let zero = "0x0000000000000000000000000000000000000000\n";
        assert_eq!(Factory::parse(zero, "00\n"), None);
        assert_eq!(Factory::parse("0x12", "00"), None);
        assert_eq!(Factory::parse(FACTORY, ""), None);
        let f = factory();
        assert_eq!(f.address, FACTORY);
        assert_eq!(f.code_hash, hex(&keccak256(&[0x60, 0x01, 0x60, 0x02])));
    }

    /// The vector, made inside `nix develop` with Foundry 1.8.6:
    /// `cast abi-encode "f(address,address[],uint256[],address[],uint256[])"
    /// 0x3333…3333 "[0x1111…1111,0x2222…2222]" "[150,150]" "[0x4444…4444]"
    /// "[9700]"`.
    #[test]
    fn arguments_are_encoded_as_cast_does() {
        let got = args(C, &[share(A, 150), share(B, 150)], &[share(D, 9700)]).unwrap();
        let cast = "0x\
            0000000000000000000000003333333333333333333333333333333333333333\
            00000000000000000000000000000000000000000000000000000000000000a0\
            0000000000000000000000000000000000000000000000000000000000000100\
            0000000000000000000000000000000000000000000000000000000000000160\
            00000000000000000000000000000000000000000000000000000000000001a0\
            0000000000000000000000000000000000000000000000000000000000000002\
            0000000000000000000000001111111111111111111111111111111111111111\
            0000000000000000000000002222222222222222222222222222222222222222\
            0000000000000000000000000000000000000000000000000000000000000002\
            0000000000000000000000000000000000000000000000000000000000000096\
            0000000000000000000000000000000000000000000000000000000000000096\
            0000000000000000000000000000000000000000000000000000000000000001\
            0000000000000000000000004444444444444444444444444444444444444444\
            0000000000000000000000000000000000000000000000000000000000000001\
            00000000000000000000000000000000000000000000000000000000000025e4";
        assert_eq!(hex(&got), cast);
    }

    /// EIP-1014's first example, and the split for the arguments above
    /// from the made-up factory 0x5555…5555, as `cast compute-address
    /// 0x5555…5555 --salt $(cast keccak $ARGS) --init-code-hash $(cast
    /// keccak $INITCODE$ARGS)` gives it (Foundry 1.8.6, `nix develop`).
    #[test]
    fn create2_addresses_follow_eip_1014_and_cast() {
        assert_eq!(
            create2(&[0u8; 20], &[0u8; 32], &keccak256(&[0x00])),
            "0x4D1A2e2bB4F88F0250f26Ffff098B0b30B26BF38"
        );
        let a = args(C, &[share(A, 150), share(B, 150)], &[share(D, 9700)]).unwrap();
        assert_eq!(
            hex(&keccak256(&a)),
            "0xf7a4419cf007676513a06814673cfb92c9232515f0bbced4198df3506fcda349"
        );
        assert_eq!(
            predicted(&factory(), &a).unwrap(),
            "0xD3C34fEF119780281705806fE58ba03d46df7df1"
        );
    }

    #[test]
    fn selectors_are_the_factorys() {
        // `cast sig` of each.
        assert_eq!(hex(&selector(CREATE)), "0xcdaa63b0");
        assert_eq!(hex(&selector(PREDICT)), "0x62297450");
    }

    #[test]
    fn the_link_carries_chain_token_and_shares() {
        let f = fragment(
            11_155_111,
            &USDC.to_ascii_lowercase(),
            &[share(A, 150), share(B, 150)],
            &[share(&D.to_ascii_lowercase(), 9700)],
        );
        assert_eq!(
            f,
            format!("v=1&chain=11155111&token={USDC}&d={A}:150,{B}:150&c={D}:9700")
        );
        let l = link(8453, USDC, &[share(A, 300)], &[share(B, 9700)]);
        assert!(l.starts_with("https://sulamproject.org/split/#v=1&chain=8453&"));
        assert!(!l.contains(' '));
    }

    #[test]
    fn the_instructions_are_ready_to_paste() {
        let f = factory();
        let t = instructions(
            &f,
            Network::Sepolia,
            USDC,
            &[share(A, 150), share(B, 150)],
            &[share(D, 9700)],
        );
        let at = t.find("cast send").unwrap();
        let cast: Vec<&str> = t[at..].lines().take(2).map(str::trim).collect();
        assert_eq!(
            cast,
            [
                format!(
                    "cast send {FACTORY} \"{CREATE}\" {USDC} \"[{A},{B}]\" \"[150,150]\" \
                     \"[{D}]\" \"[9700]\" --rpc-url \"$R\" --interactive \\"
                ),
                "--gas-price \"$(cast gas-price --rpc-url \"$R\")\"".to_string(),
            ]
        );
        let cast = cast.join(" ");
        // Nothing for a shell to read as a redirection.
        assert!(!cast.contains('<') && !cast.contains('>'), "{cast}");
        assert!(t.contains("read -rs R"), "{t}");
        assert!(t.contains(&format!("donationRecipients  [{A},{B}]")), "{t}");
        assert!(t.contains("contributorShares   [9700]"), "{t}");
        assert!(t.contains(&link(
            11_155_111,
            USDC,
            &[share(A, 150), share(B, 150)],
            &[share(D, 9700)]
        )));
        assert!(
            t.contains(
                "It uses about 5.5 million gas on Sepolia; the wallet needs about 0.01 \
                 Sepolia ETH. One of:"
            ),
            "{t}"
        );
        let base = instructions(&f, Network::Base, USDC, &[share(A, 300)], &[share(D, 9700)]);
        assert!(
            base.contains("does not matter. It uses about 1.2 million gas. One of:"),
            "{base}"
        );
        assert!(!base.contains("ETH."), "{base}");
        assert!(!t.contains("split.tx") && !t.contains("tx = "), "{t}");
    }

    fn shop() -> (Vec<Share>, Vec<Share>) {
        (vec![share(A, 300)], vec![share(B, 9000), share(C, 700)])
    }

    #[test]
    fn a_factory_split_is_proved_from_its_getters() {
        let (d, c) = shop();
        let chain = FactoryChain::made(USDC, &d, &c);
        let a = prove(&chain, &factory(), &chain.split).unwrap();
        assert_eq!(a.token, USDC.to_ascii_lowercase());
        assert_eq!(a.contributors, [(B.into(), 9000), (C.into(), 700)]);
        matches(&chain.split, &a, ("USDC", USDC), &d, &c).unwrap();
        // In another order in sulam.toml: the same shop.
        let c2 = [share(C, 700), share(B, 9000)];
        matches(&chain.split, &a, ("USDC", USDC), &d, &c2).unwrap();
        // Other shares: refused.
        let e = matches(&chain.split, &a, ("USDC", USDC), &d, &[share(B, 9700)]).unwrap_err();
        assert!(e.contains("co-owners: expected"), "{e}");
    }

    #[test]
    fn a_split_not_made_by_the_factory_is_refused() {
        let (d, c) = shop();
        // Another code hash.
        let mut chain = FactoryChain::made(USDC, &d, &c);
        chain.split_code = vec![0x60, 0x00];
        let e = prove(&chain, &factory(), &chain.split).unwrap_err();
        assert!(
            e.contains(&format!("not SulamSplit's {RUNTIME_HASH}")),
            "{e}"
        );
        assert!(
            e.contains("not proved to be made by the split factory"),
            "{e}"
        );
        // The right code, but the getters give other shares than the ones
        // the address was made from (another factory or a direct deploy).
        let mut chain = FactoryChain::made(USDC, &d, &c);
        chain.contributors = vec![(B.into(), 9700)];
        let e = prove(&chain, &factory(), &chain.split).unwrap_err();
        assert!(e.contains("give the factory address"), "{e}");
        // No code.
        let chain = FactoryChain::made(USDC, &d, &c);
        let e = prove(&chain, &factory(), A).unwrap_err();
        assert!(e.contains("no code"), "{e}");
    }
}
