// SPDX-License-Identifier: GPL-3.0-or-later

//! Rules for Okhre's local CA and the projects' certificates. The agent
//! makes them with rcgen; the CLI trusts the CA.

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use crate::project::Project;

/// Every CA Okhre creates has a common name starting with this, which is how
/// `okhre tls untrust` finds them in the certificate store.
pub const CA_NAME_PREFIX: &str = "Okhre Stack Local Development CA";
/// mkcert's CA has this organisation name.
pub const MKCERT_ORGANIZATION: &str = "mkcert development CA";

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
pub const CA_VALIDITY: Duration = Duration::from_secs(3652 * 24 * 60 * 60);
/// Browsers refuse server certificates valid for more than 398 days.
pub const SITE_VALIDITY: Duration = Duration::from_secs(397 * 24 * 60 * 60);
pub const RENEW_BEFORE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How often the agent checks certificates for expiry while it runs.
pub const CHECK_EVERY: Duration = DAY;

pub fn ca_common_name(user: &str, computer: &str) -> String {
    format!("{CA_NAME_PREFIX} ({user}@{computer})")
}

/// A project gets a certificate when it uses TLS and has a domain.
pub fn wants_certificate(project: &Project) -> bool {
    project.tls && !project.domains.is_empty()
}

/// The certificate's names: every domain, `*.<domain>` for each,
/// `localhost` and `127.0.0.1`.
pub fn site_names(project: &Project) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for domain in &project.domains {
        names.push(domain.clone());
        names.push(format!("*.{domain}"));
    }
    names.push("localhost".to_owned());
    names.push("127.0.0.1".to_owned());
    names
}

/// What the agent reads back from an existing site certificate.
#[derive(Debug, Clone)]
pub struct SiteCert {
    pub names: Vec<String>,
    pub not_after: SystemTime,
    /// When the file was written.
    pub written: SystemTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renewal {
    Missing,
    NamesChanged,
    Expiring,
    /// The CA was created or imported after the certificate was written.
    NewCa,
}

/// Why a project's certificate must be issued again, if it must.
/// `ca_written` is when the CA's certificate file was written.
pub fn renewal(
    existing: Option<&SiteCert>,
    wanted: &[String],
    ca_written: SystemTime,
    now: SystemTime,
) -> Option<Renewal> {
    let Some(cert) = existing else {
        return Some(Renewal::Missing);
    };
    let have: BTreeSet<&str> = cert.names.iter().map(String::as_str).collect();
    let want: BTreeSet<&str> = wanted.iter().map(String::as_str).collect();
    if have != want {
        return Some(Renewal::NamesChanged);
    }
    if cert.not_after <= now + RENEW_BEFORE {
        return Some(Renewal::Expiring);
    }
    if cert.written < ca_written {
        return Some(Renewal::NewCa);
    }
    None
}

/// The DER bytes of the first `CERTIFICATE` in a PEM text.
pub fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    pem_block(pem, "CERTIFICATE")
}

/// The DER bytes of the first PEM block with this label (`PUBLIC KEY`).
pub fn pem_block(pem: &str, label: &str) -> Option<Vec<u8>> {
    let begin = format!("-----BEGIN {label}-----");
    let start = pem.find(&begin)? + begin.len();
    let len = pem[start..].find(&format!("-----END {label}-----"))?;
    base64_decode(&pem[start..start + len])
}

pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    let mut padding = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padding += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        if padding > 0 {
            return None;
        }
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    (padding <= 2 && !out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(domains: &[&str], tls: bool) -> Project {
        let text = format!(
            "name = \"Shop\"\npath = \"D:/www/shop\"\npreset = \"static\"\ndomains = [{}]\ntls = {tls}\n",
            domains
                .iter()
                .map(|d| format!("\"{d}\""))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let checks = crate::project::Checks {
            is_dir: &|_| true,
            preset_exists: &|_| true,
        };
        crate::project::parse("shop", &text, &checks).unwrap().0
    }

    #[test]
    fn names_cover_each_domain_its_subdomains_and_localhost() {
        let p = project(&["shop.test", "admin.shop.test"], true);
        assert!(wants_certificate(&p));
        assert_eq!(
            site_names(&p),
            [
                "shop.test",
                "*.shop.test",
                "admin.shop.test",
                "*.admin.shop.test",
                "localhost",
                "127.0.0.1"
            ]
        );
        assert!(!wants_certificate(&project(&["shop.test"], false)));
        assert!(!wants_certificate(&project(&[], true)));
    }

    #[test]
    fn renewal_rules() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000_000);
        let names = vec!["shop.test".to_owned(), "localhost".to_owned()];
        let cert = |names: &[&str], days_left: u64, written: SystemTime| SiteCert {
            names: names.iter().map(|n| (*n).to_owned()).collect(),
            not_after: now + DAY * days_left as u32,
            written,
        };
        let old_ca = now - DAY * 100;
        assert_eq!(renewal(None, &names, old_ca, now), Some(Renewal::Missing));
        let fine = cert(&["localhost", "shop.test"], 200, now - DAY);
        assert_eq!(renewal(Some(&fine), &names, old_ca, now), None);
        let other = cert(&["shop.test"], 200, now - DAY);
        assert_eq!(
            renewal(Some(&other), &names, old_ca, now),
            Some(Renewal::NamesChanged)
        );
        let expiring = cert(&["shop.test", "localhost"], 30, now - DAY);
        assert_eq!(
            renewal(Some(&expiring), &names, old_ca, now),
            Some(Renewal::Expiring)
        );
        assert_eq!(renewal(Some(&fine), &names, now, now), Some(Renewal::NewCa));
    }

    #[test]
    fn pem_decodes_to_der() {
        let pem = "junk\n-----BEGIN CERTIFICATE-----\nAAEC\r\nA/8=\n-----END CERTIFICATE-----\n";
        assert_eq!(pem_to_der(pem), Some(vec![0, 1, 2, 3, 255]));
        assert_eq!(base64_decode("TWFu"), Some(b"Man".to_vec()));
        assert_eq!(base64_decode("TWE="), Some(b"Ma".to_vec()));
        assert_eq!(base64_decode("TQ=="), Some(b"M".to_vec()));
        assert_eq!(base64_decode("TQ==TQ"), None);
        assert_eq!(base64_decode("T*"), None);
        assert_eq!(pem_to_der("no pem here"), None);
    }
}
