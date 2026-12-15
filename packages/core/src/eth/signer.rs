//! A secp256k1 key that signs transactions (feature `signer`). The curve
//! arithmetic and RFC 6979 signing come from RustCrypto's `k256`; the
//! transaction encoding (EIP-155, EIP-1559) is here.

use k256::ecdsa::{RecoveryId, SigningKey};

use super::rlp::{self, Item};
use super::{address_of_public, keccak256};

/// A secp256k1 private key. `Debug` shows its address only; the key is
/// wiped from memory when dropped (k256 zeroizes its scalar).
pub struct Key(SigningKey);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Key({})", super::hex(&self.address()))
    }
}

impl Key {
    /// A key from its 32 bytes. `None` for zero and for values not below
    /// the curve order.
    pub fn from_bytes(secret: &[u8; 32]) -> Option<Key> {
        SigningKey::from_slice(secret).ok().map(Key)
    }

    /// A key from `0x` and 64 hex digits (surrounding white space ignored).
    pub fn from_hex(text: &str) -> Option<Key> {
        let mut b = super::unhex(text.trim())?;
        let key = <[u8; 32]>::try_from(b.as_slice()).ok().and_then(|mut s| {
            let k = Key::from_bytes(&s);
            s.fill(0);
            k
        });
        b.fill(0);
        key
    }

    /// A new key from 32 random bytes, drawn by `fill` again until they
    /// make a valid key.
    pub fn generate(mut fill: impl FnMut(&mut [u8]) -> Result<(), String>) -> Result<Key, String> {
        loop {
            let mut b = [0u8; 32];
            fill(&mut b)?;
            let k = Key::from_bytes(&b);
            b.fill(0);
            if let Some(k) = k {
                return Ok(k);
            }
        }
    }

    /// The key as it is stored: `0x` and 64 hex digits. Only for writing
    /// the key file.
    pub fn secret_hex(&self) -> String {
        let mut b: [u8; 32] = self.0.to_bytes().into();
        let s = super::hex(&b);
        b.fill(0);
        s
    }

    pub fn address(&self) -> [u8; 20] {
        let point = self.0.verifying_key().to_encoded_point(false);
        let mut u = [0u8; 65];
        u.copy_from_slice(point.as_bytes());
        address_of_public(&u)
    }

    /// Signs a 32-byte hash: `(r, s, y parity)`, with s in the lower half
    /// (EIP-2) and RFC 6979's deterministic nonce.
    pub fn sign_hash(&self, hash: &[u8; 32]) -> Result<([u8; 32], [u8; 32], u8), String> {
        let (sig, rec) = self
            .0
            .sign_prehash_recoverable(hash)
            .map_err(|_| "signing failed".to_string())?;
        // Flipping s to the lower half flips the parity of the point's y.
        let (sig, rec) = match sig.normalize_s() {
            Some(low) => (low, RecoveryId::new(!rec.is_y_odd(), rec.is_x_reduced())),
            None => (sig, rec),
        };
        let bytes = sig.to_bytes();
        let mut r = [0u8; 32];
        let mut s = [0u8; 32];
        r.copy_from_slice(&bytes[..32]);
        s.copy_from_slice(&bytes[32..]);
        Ok((r, s, u8::from(rec.is_y_odd())))
    }
}

/// How a transaction pays for gas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fee {
    /// A legacy transaction with EIP-155 replay protection.
    Legacy { gas_price: u128 },
    /// An EIP-1559 (type 2) transaction.
    Eip1559 { max_priority: u128, max_fee: u128 },
}

impl Fee {
    /// The most one unit of gas can cost.
    pub fn max_per_gas(&self) -> u128 {
        match *self {
            Fee::Legacy { gas_price } => gas_price,
            Fee::Eip1559 { max_fee, .. } => max_fee,
        }
    }
}

/// A call to a contract or account (never a contract creation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tx {
    pub chain_id: u64,
    pub nonce: u64,
    pub fee: Fee,
    pub gas: u64,
    pub to: [u8; 20],
    pub value: u128,
    pub data: Vec<u8>,
}

impl Tx {
    /// `nonce, <fee fields>, gas, to, value, data`.
    fn fields(&self, fee: &[Item]) -> Vec<Item> {
        let mut l = vec![Item::uint(self.nonce.into())];
        l.extend_from_slice(fee);
        l.extend([
            Item::uint(self.gas.into()),
            Item::bytes(&self.to),
            Item::uint(self.value),
            Item::bytes(&self.data),
        ]);
        l
    }

    /// The signed transaction, as `eth_sendRawTransaction` takes it.
    pub fn sign(&self, key: &Key) -> Result<Vec<u8>, String> {
        match self.fee {
            Fee::Legacy { gas_price } => {
                // EIP-155: the hash covers chain id, 0, 0; v carries the chain id.
                let mut unsigned = self.fields(&[Item::uint(gas_price)]);
                unsigned.extend([
                    Item::uint(self.chain_id.into()),
                    Item::uint(0),
                    Item::uint(0),
                ]);
                let hash = keccak256(&rlp::encode(&Item::List(unsigned)));
                let (r, s, parity) = key.sign_hash(&hash)?;
                let v = u128::from(self.chain_id) * 2 + 35 + u128::from(parity);
                let mut signed = self.fields(&[Item::uint(gas_price)]);
                signed.extend([Item::uint(v), Item::uint_bytes(&r), Item::uint_bytes(&s)]);
                Ok(rlp::encode(&Item::List(signed)))
            }
            Fee::Eip1559 {
                max_priority,
                max_fee,
            } => {
                // 0x02 || rlp([chainId, nonce, maxPriorityFeePerGas,
                // maxFeePerGas, gas, to, value, data, accessList, yParity, r, s]).
                let mut fields = vec![Item::uint(self.chain_id.into())];
                fields.extend(self.fields(&[Item::uint(max_priority), Item::uint(max_fee)]));
                fields.push(Item::List(vec![]));
                let mut pre = vec![2u8];
                pre.extend(rlp::encode(&Item::List(fields.clone())));
                let (r, s, parity) = key.sign_hash(&keccak256(&pre))?;
                fields.extend([
                    Item::uint(parity.into()),
                    Item::uint_bytes(&r),
                    Item::uint_bytes(&s),
                ]);
                let mut out = vec![2u8];
                out.extend(rlp::encode(&Item::List(fields)));
                Ok(out)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::hex;
    use super::*;
    use k256::ecdsa::{Signature, VerifyingKey};

    fn key(byte: u8) -> Key {
        Key::from_bytes(&[byte; 32]).unwrap()
    }

    /// The sender of a signed type-2 transaction, recovered from its signature.
    fn sender_1559(raw: &[u8]) -> [u8; 20] {
        assert_eq!(raw[0], 2);
        let item = rlp::decode(&raw[1..]).unwrap();
        let f = item.as_list().unwrap();
        assert_eq!(f.len(), 12);
        let mut pre = vec![2u8];
        pre.extend(rlp::encode(&Item::List(f[..9].to_vec())));
        let hash = keccak256(&pre);
        let word = |i: &Item| {
            let b = i.as_bytes().unwrap();
            let mut w = [0u8; 32];
            w[32 - b.len()..].copy_from_slice(b);
            w
        };
        let mut rs = [0u8; 64];
        rs[..32].copy_from_slice(&word(&f[10]));
        rs[32..].copy_from_slice(&word(&f[11]));
        let sig = Signature::from_slice(&rs).unwrap();
        assert!(sig.normalize_s().is_none(), "s is in the lower half");
        let rec = RecoveryId::from_byte(f[9].as_uint().unwrap() as u8).unwrap();
        let vk = VerifyingKey::recover_from_prehash(&hash, &sig, rec).unwrap();
        let point = vk.to_encoded_point(false);
        address_of_public(point.as_bytes().try_into().unwrap())
    }

    #[test]
    fn the_eip155_example_signs_to_the_published_bytes() {
        // EIP-155, "Example": key 0x4646…46, nonce 9, gas price 20 gwei,
        // gas 21000, to 0x3535…35, value 1 ether, chain id 1.
        let tx = Tx {
            chain_id: 1,
            nonce: 9,
            fee: Fee::Legacy {
                gas_price: 20_000_000_000,
            },
            gas: 21_000,
            to: [0x35; 20],
            value: 1_000_000_000_000_000_000,
            data: vec![],
        };
        assert_eq!(
            hex(&tx.sign(&key(0x46)).unwrap()),
            "0xf86c098504a817c800825208943535353535353535353535353535353535353535880de0b6b3a76400008025a028ef61340bd939bc2195fe537567866003e1a15d3c71ff63e1590620aa636276a067cbe9d8997f761aecb703304b3800ccf555c9f3dc64214b297fb1966a3b6d83"
        );
        assert_eq!(
            hex(&key(0x46).address()),
            "0x9d8a62f656a8d1615c1294fd71e9cfb3e4855a4f"
        );
    }

    #[test]
    fn an_eip1559_transaction_matches_foundry() {
        // `cast mktx --private-key 0x4646…46 --chain 11155111 --nonce 7
        // --gas-limit 150000 --gas-price 30000000000 --priority-gas-price
        // 1000000000 0x1111…11 "withdraw(address)" 0x2222…22`
        // (Foundry 1.8.6, the dev shell's; offline, all fields given).
        let tx = Tx {
            chain_id: 11_155_111,
            nonce: 7,
            fee: Fee::Eip1559 {
                max_priority: 1_000_000_000,
                max_fee: 30_000_000_000,
            },
            gas: 150_000,
            to: [0x11; 20],
            value: 0,
            data: super::super::call_data(
                "withdraw(address)",
                &[super::super::address_word(&[0x22; 20])],
            ),
        };
        let raw = tx.sign(&key(0x46)).unwrap();
        assert_eq!(
            hex(&raw),
            "0x02f89383aa36a707843b9aca008506fc23ac00830249f094111111111111111111111111111111111111111180a451cff8d90000000000000000000000002222222222222222222222222222222222222222c080a0d0a5c5064df84857bedb9d49d0e9849a258bc7f6b62c9a8f2c6eae59e552209ba0610b3b0c463b245fcc35a992c58872a3657fbed2ac3f91e89f3c68cd4af8f6ca"
        );
        assert_eq!(sender_1559(&raw), key(0x46).address());
    }

    #[test]
    fn an_eip1559_transaction_recovers_to_its_key() {
        for nonce in 0..20 {
            let tx = Tx {
                chain_id: 11_155_111,
                nonce,
                fee: Fee::Eip1559 {
                    max_priority: 1_000_000_000,
                    max_fee: 30_000_000_000,
                },
                gas: 150_000,
                to: [0x11; 20],
                value: 0,
                data: super::super::call_data("distribute()", &[]),
            };
            let raw = tx.sign(&key(0x46)).unwrap();
            assert_eq!(sender_1559(&raw), key(0x46).address());
        }
    }

    #[test]
    fn keys_are_checked_and_never_shown() {
        assert!(Key::from_bytes(&[0; 32]).is_none());
        assert!(Key::from_bytes(&[0xff; 32]).is_none());
        let k = key(0x46);
        assert!(!format!("{k:?}").contains("4646"));
        let again = Key::from_hex(&format!("  {}\n", k.secret_hex())).unwrap();
        assert_eq!(again.address(), k.address());
        assert!(Key::from_hex("0x12").is_none());
        let mut n = 0u8;
        let g = Key::generate(|b| {
            // Zero first (not a key), then a valid one.
            b.fill(n);
            n += 0x46;
            Ok(())
        })
        .unwrap();
        assert_eq!(g.address(), k.address());
    }
}
