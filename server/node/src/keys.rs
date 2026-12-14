//! Keys and certificates the node makes itself.
//!
//! - The node key: ECDSA P-256, made on the node and never sent anywhere; only
//!   a certificate request leaves (docs/design/protocol.md#join, step 4).
//! - Reality's X25519 key pair, made once at join; the public half goes into
//!   the endpoints, the private half stays in `/etc/sulam/node/reality.key`.
//! - Hysteria's self-signed certificate, made once at join; clients pin its
//!   SHA-256 (see [`crate::hysteria`] for why it is not the Let's Encrypt one).

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ECDSA_P256_SHA256};

use crate::util;

/// A new node key.
pub fn new_node_key() -> Result<KeyPair, String> {
    KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(|e| format!("cannot make a key: {e}"))
}

pub fn load_key(pem: &str) -> Result<KeyPair, String> {
    KeyPair::from_pem(pem).map_err(|e| format!("cannot read the node key: {e}"))
}

/// A PEM certificate request for `key`. The control server sets the identity
/// (`urn:sulam:node:<node_id>`); the request carries none.
pub fn csr_pem(key: &KeyPair) -> Result<String, String> {
    let mut params = CertificateParams::new(Vec::<String>::new()).map_err(|e| e.to_string())?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "sulam-node");
    params.distinguished_name = dn;
    params
        .serialize_request(key)
        .and_then(|csr| csr.pem())
        .map_err(|e| format!("cannot make a certificate request: {e}"))
}

/// Reality's key pair, base64url without padding, as Xray writes them
/// (`xray x25519`: Xray-core main/commands/all/curve25519.go).
#[derive(Clone, PartialEq, Eq)]
pub struct RealityKey {
    pub private: String,
    pub public: String,
}

impl std::fmt::Debug for RealityKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealityKey")
            .field("private", &"<redacted>")
            .field("public", &self.public)
            .finish()
    }
}

impl RealityKey {
    pub fn generate() -> Result<RealityKey, String> {
        let mut k: [u8; 32] = util::random_bytes();
        // Clamped as Xray does, so `xray x25519 -i` prints the same key.
        k[0] &= 248;
        k[31] &= 127;
        k[31] |= 64;
        Self::from_private_bytes(&k)
    }

    /// From the stored private key (base64url).
    pub fn from_private(b64: &str) -> Result<RealityKey, String> {
        let bytes = URL_SAFE_NO_PAD
            .decode(b64.trim())
            .map_err(|_| "reality.key is not base64url".to_string())?;
        let k: [u8; 32] = bytes
            .try_into()
            .map_err(|_| "reality.key is not 32 bytes".to_string())?;
        Self::from_private_bytes(&k)
    }

    fn from_private_bytes(k: &[u8; 32]) -> Result<RealityKey, String> {
        use aws_lc_rs::agreement::{PrivateKey, X25519};
        let sk = PrivateKey::from_private_key(&X25519, k)
            .map_err(|_| "not an X25519 key".to_string())?;
        let pk = sk
            .compute_public_key()
            .map_err(|_| "cannot compute the X25519 public key".to_string())?;
        Ok(RealityKey {
            private: URL_SAFE_NO_PAD.encode(k),
            public: URL_SAFE_NO_PAD.encode(pk.as_ref()),
        })
    }
}

/// A random Reality short ID: 8 bytes in hex.
pub fn new_short_id() -> String {
    util::hex(&util::random_bytes::<8>())
}

/// Hysteria's certificate: self-signed, ECDSA P-256, naming `host`, valid
/// from yesterday for 10 years. Returns (certificate PEM, key PEM).
pub fn hy2_cert(host: &str, now: i64) -> Result<(String, String), String> {
    let key = new_node_key()?;
    let mut params =
        CertificateParams::new(vec![host.to_owned()]).map_err(|e| format!("bad host: {e}"))?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, host);
    params.distinguished_name = dn;
    let (y, m, d) = util::civil_from_days(now.div_euclid(86_400) - 1);
    params.not_before = rcgen::date_time_ymd(y, m, d);
    params.not_after = rcgen::date_time_ymd(y + 10, m, d.min(28));
    let cert = params
        .self_signed(&key)
        .map_err(|e| format!("cannot make the Hysteria certificate: {e}"))?;
    Ok((cert.pem(), key.serialize_pem()))
}

/// What the node needs to know about a certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertInfo {
    pub der: Vec<u8>,
    pub not_after: i64,
    pub uri_sans: Vec<String>,
}

impl CertInfo {
    /// SHA-256 of the DER, lowercase hex (Hysteria's `pinSHA256`).
    pub fn sha256_hex(&self) -> String {
        util::hex(&util::sha256(&self.der))
    }
}

/// Reads the first certificate in `pem`.
pub fn cert_info(pem: &str) -> Result<CertInfo, String> {
    let (_, p) = x509_parser::pem::parse_x509_pem(pem.as_bytes())
        .map_err(|_| "not a PEM certificate".to_string())?;
    let (_, cert) = x509_parser::parse_x509_certificate(&p.contents)
        .map_err(|_| "not an X.509 certificate".to_string())?;
    let mut uri_sans = Vec::new();
    if let Ok(Some(san)) = cert.subject_alternative_name() {
        for name in &san.value.general_names {
            if let x509_parser::extensions::GeneralName::URI(u) = name {
                uri_sans.push((*u).to_owned());
            }
        }
    }
    Ok(CertInfo {
        der: p.contents.clone(),
        not_after: cert.validity().not_after.timestamp(),
        uri_sans,
    })
}

/// SHA-256 of the DER of every certificate in `pem`, in order.
pub fn pem_fingerprints(pem: &str) -> Vec<[u8; 32]> {
    x509_parser::pem::Pem::iter_from_buffer(pem.as_bytes())
        .filter_map(Result::ok)
        .map(|p| util::sha256(&p.contents))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reality_key_round_trips() {
        let k = RealityKey::generate().unwrap();
        assert_eq!(k.private.len(), 43);
        assert_eq!(k.public.len(), 43);
        let again = RealityKey::from_private(&k.private).unwrap();
        assert_eq!(again, k);
        assert!(!format!("{k:?}").contains(&k.private));
    }

    /// RFC 7748, section 6.1: Alice's key pair.
    #[test]
    fn x25519_matches_rfc7748() {
        let sk = [
            0x77, 0x07, 0x6d, 0x0a, 0x73, 0x18, 0xa5, 0x7d, 0x3c, 0x16, 0xc1, 0x72, 0x51, 0xb2,
            0x66, 0x45, 0xdf, 0x4c, 0x2f, 0x87, 0xeb, 0xc0, 0x99, 0x2a, 0xb1, 0x77, 0xfb, 0xa5,
            0x1d, 0xb9, 0x2c, 0x2a,
        ];
        let k = RealityKey::from_private(&URL_SAFE_NO_PAD.encode(sk)).unwrap();
        let pk = URL_SAFE_NO_PAD.decode(&k.public).unwrap();
        assert_eq!(
            util::hex(&pk),
            "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a"
        );
    }

    #[test]
    fn csr_and_hy2_cert() {
        let key = new_node_key().unwrap();
        let csr = csr_pem(&key).unwrap();
        assert!(csr.starts_with("-----BEGIN CERTIFICATE REQUEST-----"));
        let now = 1_765_600_000;
        let (cert, key_pem) = hy2_cert("node.example.net", now).unwrap();
        assert!(key_pem.contains("PRIVATE KEY"));
        let info = cert_info(&cert).unwrap();
        assert!(info.not_after > now + 9 * 365 * 86_400);
        assert_eq!(info.sha256_hex().len(), 64);
        assert_eq!(pem_fingerprints(&cert), vec![util::sha256(&info.der)]);
        // An IP address works too.
        hy2_cert("203.0.113.7", now).unwrap();
    }
}
