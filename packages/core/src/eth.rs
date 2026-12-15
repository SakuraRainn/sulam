//! Ethereum building blocks shared by the control server and the installer
//! (docs/design/core.md, "Chain client"): Keccak-256, hex, addresses, ABI
//! call data, RLP and, with the `signer` feature, a secp256k1 key that signs
//! transactions (EIP-155 legacy and EIP-1559).
//!
//! The only key signed with here is the payout key (docs/design/split.md,
//! "Payout"). The seller key stays in Eravon's vault; no Sulam code handles it.

mod keccak;
pub mod rlp;
#[cfg(feature = "signer")]
mod signer;

pub use keccak::keccak256;
#[cfg(feature = "signer")]
pub use signer::{Fee, Key, Tx};

/// `0x` and lowercase hex.
pub fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(2 + 2 * b.len());
    s.push_str("0x");
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

/// Hex with or without `0x`, an even number of digits.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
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

/// An address: `0x` and 40 hex digits, any case.
pub fn parse_address(s: &str) -> Option<[u8; 20]> {
    if s.len() != 42 || !s.starts_with("0x") {
        return None;
    }
    unhex(s)?.try_into().ok()
}

/// The address with its EIP-55 mixed-case checksum.
pub fn checksum(a: &[u8; 20]) -> String {
    let lower = hex(a);
    let lower = &lower[2..];
    let h = keccak256(lower.as_bytes());
    let mut out = String::from("0x");
    for (i, c) in lower.chars().enumerate() {
        let nibble = if i % 2 == 0 {
            h[i / 2] >> 4
        } else {
            h[i / 2] & 0x0f
        };
        out.push(if nibble >= 8 {
            c.to_ascii_uppercase()
        } else {
            c
        });
    }
    out
}

/// The first four bytes of the Keccak-256 of a function signature.
pub fn selector(signature: &str) -> [u8; 4] {
    let h = keccak256(signature.as_bytes());
    [h[0], h[1], h[2], h[3]]
}

/// Call data: the selector, then each argument as one 32-byte word.
pub fn call_data(signature: &str, words: &[[u8; 32]]) -> Vec<u8> {
    let mut out = selector(signature).to_vec();
    for w in words {
        out.extend_from_slice(w);
    }
    out
}

/// An address as an ABI word (left-padded with zeros).
pub fn address_word(a: &[u8; 20]) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[12..].copy_from_slice(a);
    w
}

/// The address of an uncompressed secp256k1 public key (65 bytes, `04 x y`):
/// the last 20 bytes of the Keccak-256 of `x y`.
pub fn address_of_public(uncompressed: &[u8; 65]) -> [u8; 20] {
    let h = keccak256(&uncompressed[1..]);
    let mut a = [0u8; 20];
    a.copy_from_slice(&h[12..]);
    a
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn selectors_of_the_split() {
        // `cast sig` of each (Foundry 1.8.6, the dev shell's), for the
        // functions of contracts/split/src/SulamSplit.sol.
        assert_eq!(hex(&selector("undistributed()")), "0xeb72c8d8");
        assert_eq!(hex(&selector("distribute()")), "0xe4fc6b6d");
        assert_eq!(hex(&selector("withdraw(address)")), "0x51cff8d9");
        assert_eq!(hex(&selector("owed(address)")), "0xdf18e047");
        assert_eq!(hex(&selector("totalOwed()")), "0xe7fa9f7d");
        assert_eq!(hex(&selector("donationRecipients()")), "0x28763664");
        assert_eq!(hex(&selector("contributors()")), "0x6e7e3b2b");
    }

    #[test]
    fn eip55_checksums() {
        // The examples of EIP-55.
        for a in [
            "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed",
            "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359",
            "0xdbF03B407c01E7cD3CBea99509d93f8DDDC8C6FB",
            "0xD1220A0cf47c7B9Be7A2E6BA89F429762e7b9aDb",
        ] {
            assert_eq!(checksum(&parse_address(a).unwrap()), a);
        }
        assert_eq!(parse_address("0x12"), None);
        assert_eq!(unhex("0x123"), None);
    }

    #[test]
    fn call_data_is_selector_then_words() {
        let a = [0xab; 20];
        let d = call_data("withdraw(address)", &[address_word(&a)]);
        assert_eq!(d.len(), 36);
        assert_eq!(&d[..4], &[0x51, 0xcf, 0xf8, 0xd9]);
        assert_eq!(&d[4..16], &[0; 12]);
        assert_eq!(&d[16..], &a);
    }
}
