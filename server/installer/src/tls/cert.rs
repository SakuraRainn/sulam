//! Reading the certificate already in place and deciding whether a new one is
//! needed.

use rcgen::PublicKeyData;
use x509_parser::extensions::GeneralName;
use x509_parser::pem::parse_x509_pem;

/// A new certificate is requested when the one in place has fewer days left.
pub const RENEW_DAYS: i64 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertInfo {
    /// DNS names in the subject alternative name extension.
    pub names: Vec<String>,
    /// Seconds since the Unix epoch.
    pub not_before: i64,
    pub not_after: i64,
    /// DER of the SubjectPublicKeyInfo, to match against the key file.
    pub spki: Vec<u8>,
}

/// The first certificate of a PEM chain (the server's own).
pub fn read(pem: &[u8]) -> Result<CertInfo, String> {
    let (_, pem) = parse_x509_pem(pem).map_err(|e| format!("not a PEM certificate: {e}"))?;
    let cert = pem
        .parse_x509()
        .map_err(|e| format!("not an X.509 certificate: {e}"))?;
    let mut names = Vec::new();
    if let Ok(Some(san)) = cert.subject_alternative_name() {
        for n in &san.value.general_names {
            if let GeneralName::DNSName(d) = n {
                names.push(d.to_ascii_lowercase());
            }
        }
    }
    let v = cert.validity();
    Ok(CertInfo {
        names,
        not_before: v.not_before.timestamp(),
        not_after: v.not_after.timestamp(),
        spki: cert.public_key().raw.to_vec(),
    })
}

/// The SubjectPublicKeyInfo DER of a PEM private key.
pub fn key_spki(key_pem: &str) -> Result<Vec<u8>, String> {
    let key = rcgen::KeyPair::from_pem(key_pem).map_err(|e| format!("not a private key: {e}"))?;
    Ok(key.subject_public_key_info())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// The certificate in place is good; keep it.
    Keep { days_left: i64 },
    /// Request a new certificate, for this reason.
    Obtain(String),
}

/// Whether the certificate in place can be kept: it must name `domain`, be
/// valid now with more than [`RENEW_DAYS`] left, match the key file, and (if
/// the state says where it came from) come from the ACME directory in use.
pub fn decide(
    cert: Option<&CertInfo>,
    key_spki: Option<&[u8]>,
    domain: &str,
    same_directory: bool,
    now: i64,
) -> Decision {
    let Some(c) = cert else {
        return Decision::Obtain("no certificate yet".into());
    };
    if !c.names.iter().any(|n| n == domain) {
        return Decision::Obtain(format!(
            "the certificate in place is for {}, not {domain}",
            c.names.join(", ")
        ));
    }
    if key_spki != Some(c.spki.as_slice()) {
        return Decision::Obtain(
            "the key file is missing or does not match the certificate".into(),
        );
    }
    if !same_directory {
        return Decision::Obtain("the ACME directory has changed".into());
    }
    if now < c.not_before {
        return Decision::Obtain("the certificate in place is not valid yet".into());
    }
    let days_left = (c.not_after - now) / 86_400;
    if days_left <= RENEW_DAYS {
        return Decision::Obtain(format!(
            "the certificate in place has {days_left} days left"
        ));
    }
    Decision::Keep { days_left }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A self-signed certificate for `names`, valid from `from` to `to`
    /// (Unix seconds), and its key, both PEM.
    pub fn make(names: &[&str], from: i64, to: i64) -> (String, String) {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params =
            rcgen::CertificateParams::new(names.iter().map(|s| s.to_string()).collect::<Vec<_>>())
                .unwrap();
        let at = |t| {
            x509_parser::time::ASN1Time::from_timestamp(t)
                .unwrap()
                .to_datetime()
        };
        params.not_before = at(from);
        params.not_after = at(to);
        let cert = params.self_signed(&key).unwrap();
        (cert.pem(), key.serialize_pem())
    }

    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;

    #[test]
    fn reads_names_dates_and_key() {
        let (cert, key) = make(&["Vpn.Example.com"], NOW - DAY, NOW + 90 * DAY);
        let c = read(cert.as_bytes()).unwrap();
        assert_eq!(c.names, ["vpn.example.com"]);
        assert_eq!((c.not_before, c.not_after), (NOW - DAY, NOW + 90 * DAY));
        assert_eq!(key_spki(&key).unwrap(), c.spki);
        assert!(read(b"junk").is_err());
        assert!(key_spki("junk").is_err());
    }

    #[test]
    fn renewal_decisions() {
        let d = "vpn.example.com";
        let (cert, key) = make(&[d], NOW - DAY, NOW + 60 * DAY);
        let c = read(cert.as_bytes()).unwrap();
        let k = key_spki(&key).unwrap();
        let (_, other_key) = make(&[d], NOW, NOW + DAY);
        let other = key_spki(&other_key).unwrap();

        assert_eq!(
            decide(Some(&c), Some(&k), d, true, NOW),
            Decision::Keep { days_left: 60 }
        );
        assert!(matches!(
            decide(None, None, d, true, NOW),
            Decision::Obtain(_)
        ));
        assert!(matches!(
            decide(Some(&c), Some(&k), "other.example.com", true, NOW),
            Decision::Obtain(_)
        ));
        assert!(matches!(
            decide(Some(&c), None, d, true, NOW),
            Decision::Obtain(_)
        ));
        assert!(matches!(
            decide(Some(&c), Some(&other), d, true, NOW),
            Decision::Obtain(_)
        ));
        assert!(matches!(
            decide(Some(&c), Some(&k), d, false, NOW),
            Decision::Obtain(_)
        ));
        assert!(matches!(
            decide(Some(&c), Some(&k), d, true, NOW - 2 * DAY),
            Decision::Obtain(_)
        ));
        // 30 days or fewer left: renew. 31: keep.
        assert_eq!(
            decide(Some(&c), Some(&k), d, true, NOW + 30 * DAY),
            Decision::Obtain("the certificate in place has 30 days left".into())
        );
        assert_eq!(
            decide(Some(&c), Some(&k), d, true, NOW + 29 * DAY),
            Decision::Keep { days_left: 31 }
        );
        assert!(matches!(
            decide(Some(&c), Some(&k), d, true, NOW + 61 * DAY),
            Decision::Obtain(_)
        ));
    }
}
