//! Checkout secrets that need no record until they are used
//! (docs/design/control.md#storage-and-access; Finding 3 of the 2026-12-18
//! review).
//!
//! Pressing Buy used to add a record to the state and rewrite the whole
//! state file, for anyone, without limit. Now the secret carries what the
//! record held (the plan and the time), sealed with a key only this server
//! has: nothing is written when a checkout is made. A record is stored only
//! when a receipt binds an order to the checkout; those are capped
//! ([`MAX_UNPAID_PER_PLAN`], [`MAX_UNPAID`]).
//!
//! The secret is base64url of
//! `1 ‖ made (u64, big endian) ‖ 8 random bytes ‖ plan tag (8) ‖ mac (16)`:
//! the plan tag is the first 8 bytes of SHA-256 of the plan id, the mac the
//! first 16 bytes of HMAC-SHA-256 (RFC 2104) over the bytes before it,
//! under the key in `checkout.key` (32 random bytes, 0600, made once).
//! Only its SHA-256 is ever stored, as before.

use std::path::Path;

use crate::config::Config;
use crate::util;

const VERSION: u8 = 1;
const BODY: usize = 1 + 8 + 8 + 8;
const MAC: usize = 16;
pub const SECRET_BYTES: usize = BODY + MAC;
pub const KEY_FILE: &str = "checkout.key";

/// Bound checkouts whose order has not been paid yet, per plan and in all.
/// Pasting a receipt for a new order is refused ("busy") above them.
pub const MAX_UNPAID_PER_PLAN: usize = 200;
pub const MAX_UNPAID: usize = 1_000;

/// The key that seals checkout secrets.
#[derive(Clone)]
pub struct Key([u8; 32]);

impl Key {
    /// Reads `<state_dir>/checkout.key`, or makes it (0600) the first time.
    pub fn load_or_make(state_dir: &Path) -> Result<Key, String> {
        let path = state_dir.join(KEY_FILE);
        match std::fs::read(&path) {
            Ok(b) => {
                let k: [u8; 32] = b
                    .try_into()
                    .map_err(|_| format!("{} is not 32 bytes", path.display()))?;
                Ok(Key(k))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let k: [u8; 32] = util::random_bytes();
                util::write_private(&path, &k)
                    .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
                Ok(Key(k))
            }
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    #[cfg(test)]
    pub fn fixed(b: u8) -> Key {
        Key([b; 32])
    }

    fn mac(&self, msg: &[u8]) -> [u8; MAC] {
        let h = hmac_sha256(&self.0, msg);
        let mut out = [0u8; MAC];
        out.copy_from_slice(&h[..MAC]);
        out
    }

    /// A new secret for plan `plan_id`, made at `now`.
    pub fn issue(&self, plan_id: &str, now: i64) -> String {
        let mut b = Vec::with_capacity(SECRET_BYTES);
        b.push(VERSION);
        b.extend_from_slice(&u64::try_from(now).unwrap_or(0).to_be_bytes());
        b.extend_from_slice(&util::random_bytes::<8>());
        b.extend_from_slice(&plan_tag(plan_id));
        let m = self.mac(&b);
        b.extend_from_slice(&m);
        util::b64url(&b)
    }

    /// The plan tag and the time a secret of this server was made, or
    /// `None` for anything else (an older random secret, a forgery).
    pub fn open(&self, secret: &str) -> Option<([u8; 8], i64)> {
        let b = util::b64url_decode(secret)?;
        if b.len() != SECRET_BYTES || b[0] != VERSION {
            return None;
        }
        if !util::ct_eq(&self.mac(&b[..BODY]), &b[BODY..]) {
            return None;
        }
        let made = i64::try_from(u64::from_be_bytes(b[1..9].try_into().ok()?)).ok()?;
        let tag: [u8; 8] = b[17..25].try_into().ok()?;
        Some((tag, made))
    }
}

/// The stored form of a checkout secret, SHA-256 in hex, if it has a
/// secret's form at all (20 to 64 base64url characters: the older random
/// secrets and these).
pub fn hash_of(c: &str) -> Option<String> {
    (c.len() >= 20
        && c.len() <= 64
        && c.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then(|| util::sha256_hex(c.as_bytes()))
}

pub fn plan_tag(plan_id: &str) -> [u8; 8] {
    let h = util::sha256(plan_id.as_bytes());
    let mut t = [0u8; 8];
    t.copy_from_slice(&h[..8]);
    t
}

/// An unbound checkout read from its secret: its plan (for sale or not)
/// and when it was made, if it is still within its plan's lifetime
/// ([`Config::checkout_ttl_secs`]).
pub fn unbound(cfg: &Config, key: &Key, secret: &str, now: i64) -> Option<(String, i64)> {
    let (tag, made) = key.open(secret)?;
    let plan = cfg.plans.iter().find(|p| plan_tag(&p.id) == tag)?;
    (made <= now && now - made <= plan.checkout_ttl_secs()).then(|| (plan.id.clone(), made))
}

/// HMAC-SHA-256 (RFC 2104).
fn hmac_sha256(key: &[u8; 32], msg: &[u8]) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for (i, k) in key.iter().enumerate() {
        ipad[i] ^= k;
        opad[i] ^= k;
    }
    let mut inner = ipad.to_vec();
    inner.extend_from_slice(msg);
    let ih = util::sha256(&inner);
    let mut outer = opad.to_vec();
    outer.extend_from_slice(&ih);
    util::sha256(&outer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc_4231_case_2_shape() {
        // RFC 4231 test case 2 uses a 4-byte key; with a 32-byte key padded
        // by zeros the HMAC is the same (keys shorter than the block are
        // zero-padded).
        let mut k = [0u8; 32];
        k[..4].copy_from_slice(b"Jefe");
        assert_eq!(
            util::hex(&hmac_sha256(&k, b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn a_secret_opens_only_with_its_key_and_unchanged() {
        let k = Key::fixed(7);
        let s = k.issue("p100", 1_800_000_000);
        assert_eq!(s.len(), 55);
        assert!(
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        assert_eq!(k.open(&s), Some((plan_tag("p100"), 1_800_000_000)));
        assert_eq!(Key::fixed(8).open(&s), None, "another server's key");
        let mut raw = util::b64url_decode(&s).unwrap();
        raw[20] ^= 1;
        assert_eq!(k.open(&util::b64url(&raw)), None, "changed plan");
        assert_eq!(
            k.open(&util::random_token()),
            None,
            "an older random secret"
        );
        assert_ne!(k.issue("p100", 1), k.issue("p100", 1), "random part");
    }

    #[test]
    fn the_key_is_made_once_and_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = crate::pki::tests::temp_dir("checkout-key");
        let a = Key::load_or_make(&dir).unwrap();
        let b = Key::load_or_make(&dir).unwrap();
        assert_eq!(a.0, b.0);
        let mode = std::fs::metadata(dir.join(KEY_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
