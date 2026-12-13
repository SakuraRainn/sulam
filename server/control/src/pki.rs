//! Management CA, listener certificate and node certificates
//! (docs/design/protocol.md#join, "Files").
//!
//! - `mgmt-ca.{key,crt}`: ECDSA P-256, valid 10 years, made once.
//! - `mgmt-server.{key,crt}`: the listener's certificate, signed by the CA,
//!   SAN = the host of the address written into tokens.
//! - Node certificates: signed from the node's CSR, ECDSA P-256 only, the
//!   only identity is the URI SAN `urn:sulam:node:<node_id>`, valid 90 days.

use std::path::Path;
use std::sync::Arc;

use rcgen::{
    BasicConstraints, CertificateParams, CertificateSigningRequestParams, DistinguishedName,
    DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose, SanType, SerialNumber,
};
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use crate::config::NODE_CERT_DAYS;
use crate::util;

pub const NODE_URI_PREFIX: &str = "urn:sulam:node:";
const CA_YEARS: i64 = 10;

pub struct Pki {
    pub ca_cert_pem: String,
    pub ca_cert_der: Vec<u8>,
    pub ca_key_pem: String,
    pub server_cert_pem: String,
    pub server_key_pem: String,
}

impl std::fmt::Debug for Pki {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pki(<keys redacted>)")
    }
}

fn odt(unix: i64) -> Result<time::OffsetDateTime, String> {
    time::OffsetDateTime::from_unix_timestamp(unix).map_err(|e| format!("bad time: {e}"))
}

fn serial() -> SerialNumber {
    let mut b: [u8; 16] = util::random_bytes();
    b[0] &= 0x7f;
    SerialNumber::from_slice(&b)
}

fn first_der(pem: &str) -> Result<Vec<u8>, String> {
    CertificateDer::from_pem_slice(pem.as_bytes())
        .map(|c| c.as_ref().to_vec())
        .map_err(|e| format!("not a PEM certificate: {e}"))
}

/// The host part of `<host>:<port>` (brackets removed from IPv6).
fn host_of(addr: &str) -> String {
    let host = addr.rsplit_once(':').map(|(h, _)| h).unwrap_or(addr);
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .to_string()
}

impl Pki {
    /// Loads the CA and listener certificate from `dir`, making whatever is
    /// missing. Safe to run again. A listener certificate whose SAN does not
    /// match `mgmt_addr` is made again (the CA stays).
    pub fn ensure(dir: &Path, mgmt_addr: &str, now: i64) -> Result<Pki, String> {
        util::private_dir(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
        let ca_key_path = dir.join("mgmt-ca.key");
        let ca_crt_path = dir.join("mgmt-ca.crt");
        let (ca_key_pem, ca_cert_pem) = if ca_key_path.exists() && ca_crt_path.exists() {
            (read(&ca_key_path)?, read(&ca_crt_path)?)
        } else {
            let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
                .map_err(|e| format!("cannot make the CA key: {e}"))?;
            let mut p = CertificateParams::default();
            let mut dn = DistinguishedName::new();
            dn.push(DnType::CommonName, "Sulam management CA");
            p.distinguished_name = dn;
            p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
            p.key_usages = vec![
                KeyUsagePurpose::KeyCertSign,
                KeyUsagePurpose::CrlSign,
                KeyUsagePurpose::DigitalSignature,
            ];
            p.not_before = odt(now - 60)?;
            p.not_after = odt(now + CA_YEARS * 365 * 86_400)?;
            p.serial_number = Some(serial());
            let cert = p
                .self_signed(&key)
                .map_err(|e| format!("cannot make the CA certificate: {e}"))?;
            let (k, c) = (key.serialize_pem(), cert.pem());
            write(&ca_key_path, &k)?;
            write(&ca_crt_path, &c)?;
            (k, c)
        };
        let ca_cert_der = first_der(&ca_cert_pem)?;

        let srv_key_path = dir.join("mgmt-server.key");
        let srv_crt_path = dir.join("mgmt-server.crt");
        let host = host_of(mgmt_addr);
        let current = if srv_key_path.exists() && srv_crt_path.exists() {
            let crt = read(&srv_crt_path)?;
            let ok = first_der(&crt)
                .ok()
                .is_some_and(|der| cert_has_host(&der, &host));
            if ok {
                Some((read(&srv_key_path)?, crt))
            } else {
                None
            }
        } else {
            None
        };
        let (server_key_pem, server_cert_pem) = match current {
            Some(x) => x,
            None => {
                let ca_key = KeyPair::from_pem(&ca_key_pem)
                    .map_err(|e| format!("the CA key does not read: {e}"))?;
                let issuer = Issuer::from_ca_cert_pem(&ca_cert_pem, ca_key)
                    .map_err(|e| format!("the CA certificate does not read: {e}"))?;
                let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
                    .map_err(|e| format!("cannot make the listener key: {e}"))?;
                let mut p = CertificateParams::default();
                p.distinguished_name = DistinguishedName::new();
                p.subject_alt_names = vec![match host.parse::<std::net::IpAddr>() {
                    Ok(ip) => SanType::IpAddress(ip),
                    Err(_) => SanType::DnsName(
                        host.clone()
                            .try_into()
                            .map_err(|e| format!("bad host {host}: {e}"))?,
                    ),
                }];
                p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
                p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
                p.not_before = odt(now - 60)?;
                p.not_after = odt(now + CA_YEARS * 365 * 86_400)?;
                p.serial_number = Some(serial());
                let cert = p
                    .signed_by(&key, &issuer)
                    .map_err(|e| format!("cannot sign the listener certificate: {e}"))?;
                let (k, c) = (key.serialize_pem(), cert.pem());
                write(&srv_key_path, &k)?;
                write(&srv_crt_path, &c)?;
                (k, c)
            }
        };
        Ok(Pki {
            ca_cert_pem,
            ca_cert_der,
            ca_key_pem,
            server_cert_pem,
            server_key_pem,
        })
    }

    /// SHA-256 of the CA certificate (DER), the `f` of join tokens.
    pub fn ca_fingerprint(&self) -> [u8; 32] {
        util::sha256(&self.ca_cert_der)
    }

    /// Signs a node's CSR. Refuses any key that is not ECDSA P-256. The
    /// CSR's own names and extensions are ignored: the certificate carries
    /// only `urn:sulam:node:<node_id>`.
    pub fn sign_node_csr(
        &self,
        csr_pem: &str,
        node_id: &str,
        now: i64,
    ) -> Result<SignedNode, String> {
        let csr = CertificateSigningRequestParams::from_pem(csr_pem)
            .map_err(|e| format!("the CSR does not read: {e}"))?;
        if csr.public_key.algorithm() != &rcgen::PKCS_ECDSA_P256_SHA256 {
            return Err("the CSR key is not ECDSA P-256".into());
        }
        let ca_key = KeyPair::from_pem(&self.ca_key_pem)
            .map_err(|e| format!("the CA key does not read: {e}"))?;
        let issuer = Issuer::from_ca_cert_pem(&self.ca_cert_pem, ca_key)
            .map_err(|e| format!("the CA certificate does not read: {e}"))?;
        let mut p = CertificateParams::default();
        p.distinguished_name = DistinguishedName::new();
        p.subject_alt_names = vec![SanType::URI(
            format!("{NODE_URI_PREFIX}{node_id}")
                .try_into()
                .map_err(|e| format!("bad node id: {e}"))?,
        )];
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        let expires_at = now + NODE_CERT_DAYS * 86_400;
        p.not_before = odt(now - 60)?;
        p.not_after = odt(expires_at)?;
        p.serial_number = Some(serial());
        let cert = p
            .signed_by(&csr.public_key, &issuer)
            .map_err(|e| format!("cannot sign the node certificate: {e}"))?;
        Ok(SignedNode {
            fingerprint: util::sha256_hex(cert.der()),
            cert_pem: cert.pem(),
            expires_at,
        })
    }

    /// TLS for the management listener: TLS 1.3 only; a client certificate
    /// is checked against the management CA when given, and may be absent
    /// (for `/v1/join`); every other path requires one (`mgmt.rs`).
    pub fn server_config(&self) -> Result<Arc<rustls::ServerConfig>, String> {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from(self.ca_cert_der.clone()))
            .map_err(|e| format!("the CA does not load: {e}"))?;
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots),
            provider.clone(),
        )
        .allow_unauthenticated()
        .build()
        .map_err(|e| format!("client verifier: {e}"))?;
        let chain = vec![
            CertificateDer::from(first_der(&self.server_cert_pem)?),
            CertificateDer::from(self.ca_cert_der.clone()),
        ];
        let key = PrivateKeyDer::from_pem_slice(self.server_key_pem.as_bytes())
            .map_err(|e| format!("the listener key does not read: {e}"))?;
        let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| format!("TLS 1.3: {e}"))?
            .with_client_cert_verifier(verifier)
            .with_single_cert(chain, key)
            .map_err(|e| format!("listener certificate: {e}"))?;
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(cfg))
    }
}

pub struct SignedNode {
    pub cert_pem: String,
    pub fingerprint: String,
    pub expires_at: i64,
}

/// The node id in a certificate's URI SAN `urn:sulam:node:<id>`, if it has
/// exactly one such name.
pub fn node_id_of_cert(der: &[u8]) -> Option<String> {
    let (_, cert) = x509_parser::parse_x509_certificate(der).ok()?;
    let san = cert.subject_alternative_name().ok()??;
    let mut ids = san.value.general_names.iter().filter_map(|g| match g {
        x509_parser::extensions::GeneralName::URI(u) => u.strip_prefix(NODE_URI_PREFIX),
        _ => None,
    });
    let id = ids.next()?;
    if ids.next().is_some() || id.is_empty() {
        return None;
    }
    Some(id.to_string())
}

/// Whether a certificate names `host` (DNS name or IP address).
fn cert_has_host(der: &[u8], host: &str) -> bool {
    let Ok((_, cert)) = x509_parser::parse_x509_certificate(der) else {
        return false;
    };
    let Ok(Some(san)) = cert.subject_alternative_name() else {
        return false;
    };
    let ip = host.parse::<std::net::IpAddr>().ok();
    san.value.general_names.iter().any(|g| match g {
        x509_parser::extensions::GeneralName::DNSName(d) => d.eq_ignore_ascii_case(host),
        x509_parser::extensions::GeneralName::IPAddress(b) => match ip {
            Some(std::net::IpAddr::V4(v4)) => *b == v4.octets(),
            Some(std::net::IpAddr::V6(v6)) => *b == v6.octets(),
            None => false,
        },
        _ => false,
    })
}

fn read(p: &Path) -> Result<String, String> {
    std::fs::read_to_string(p).map_err(|e| format!("cannot read {}: {e}", p.display()))
}

fn write(p: &Path, s: &str) -> Result<(), String> {
    util::write_private(p, s.as_bytes()).map_err(|e| format!("cannot write {}: {e}", p.display()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn temp_dir(tag: &str) -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "sulam-control-{tag}-{}-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            util::hex(&util::random_bytes::<4>())
        ));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    pub(crate) fn csr(alg: &'static rcgen::SignatureAlgorithm) -> (KeyPair, String) {
        let key = KeyPair::generate_for(alg).unwrap();
        let mut p = CertificateParams::new(vec!["evil.example".to_string()]).unwrap();
        p.distinguished_name = DistinguishedName::new();
        let req = p.serialize_request(&key).unwrap();
        (key, req.pem().unwrap())
    }

    #[test]
    fn ensure_is_idempotent_and_files_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = temp_dir("pki");
        let a = Pki::ensure(&dir, "127.0.0.1:9443", 1_800_000_000).unwrap();
        let b = Pki::ensure(&dir, "127.0.0.1:9443", 1_800_000_000).unwrap();
        assert_eq!(a.ca_cert_pem, b.ca_cert_pem);
        assert_eq!(a.server_cert_pem, b.server_cert_pem);
        for f in [
            "mgmt-ca.key",
            "mgmt-ca.crt",
            "mgmt-server.key",
            "mgmt-server.crt",
        ] {
            let m = std::fs::metadata(dir.join(f)).unwrap().permissions().mode();
            assert_eq!(m & 0o777, 0o600, "{f}");
        }
        let m = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(m & 0o777, 0o700);
        // A new address remakes only the listener certificate.
        let c = Pki::ensure(&dir, "ctl.example:9443", 1_800_000_000).unwrap();
        assert_eq!(a.ca_cert_pem, c.ca_cert_pem);
        assert_ne!(a.server_cert_pem, c.server_cert_pem);
        assert!(c.server_config().is_ok());
    }

    #[test]
    fn signs_p256_only_with_node_uri() {
        let dir = temp_dir("sign");
        let pki = Pki::ensure(&dir, "127.0.0.1:9443", 1_800_000_000).unwrap();
        let (_k, pem) = csr(&rcgen::PKCS_ECDSA_P256_SHA256);
        let s = pki.sign_node_csr(&pem, "abc-123", 1_800_000_000).unwrap();
        let der = first_der(&s.cert_pem).unwrap();
        assert_eq!(node_id_of_cert(&der).as_deref(), Some("abc-123"));
        assert!(
            !cert_has_host(&der, "evil.example"),
            "CSR names are dropped"
        );
        assert_eq!(s.expires_at, 1_800_000_000 + 90 * 86_400);
        let (_k, pem384) = csr(&rcgen::PKCS_ECDSA_P384_SHA384);
        assert!(pki.sign_node_csr(&pem384, "x", 1_800_000_000).is_err());
        assert!(pki.sign_node_csr("garbage", "x", 1_800_000_000).is_err());
    }
}
