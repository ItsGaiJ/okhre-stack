// SPDX-License-Identifier: GPL-3.0-or-later

//! Ochre's local CA (`certs/ca/`) and the projects' certificates
//! (`certs/sites/`), made with rcgen. Trusting the CA is the clients' job.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Context;
use ochre_core::certs::{self, SiteCert};
use ochre_core::layout::{Layout, forward_slashes};
use ochre_core::project::Project;
use ochre_proto::{TlsImported, TlsStatus};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PKCS_ECDSA_P256_SHA256,
};
use x509_parser::extensions::GeneralName;

use crate::error::AgentError;
use crate::setup::write_atomically;

/// Clocks drift; a certificate valid from a little earlier is accepted at once.
const BACKDATE: Duration = Duration::from_secs(60 * 60);

pub struct Certs {
    layout: Layout,
}

impl Certs {
    pub fn new(layout: Layout) -> Self {
        Certs { layout }
    }

    /// Issues the certificates the served projects lack or must renew; the
    /// ids of those issued. The CA is created with the first one.
    pub fn prepare(&self, served: &[Project]) -> anyhow::Result<Vec<String>> {
        let wanting: Vec<&Project> = served
            .iter()
            .filter(|p| certs::wants_certificate(p))
            .collect();
        if wanting.is_empty() {
            return Ok(Vec::new());
        }
        let ca = self.ca()?;
        let ca_written = modified(&self.layout.ca_cert())?;
        let now = SystemTime::now();
        let mut issued = Vec::new();
        for project in wanting {
            let names = certs::site_names(project);
            let existing = self.read_site(&project.id);
            if let Some(reason) = certs::renewal(existing.as_ref(), &names, ca_written, now) {
                tracing::info!(project = %project.id, ?reason, "issuing a certificate");
                self.issue(&ca, project, names, now)?;
                issued.push(project.id.clone());
            }
        }
        Ok(issued)
    }

    /// When the CA's certificate expires; None without a readable one.
    pub fn ca_not_after(&self) -> Option<SystemTime> {
        let der = certs::pem_to_der(&std::fs::read_to_string(self.layout.ca_cert()).ok()?)?;
        let (_, cert) = x509_parser::parse_x509_certificate(&der).ok()?;
        let not_after = u64::try_from(cert.validity().not_after.timestamp()).ok()?;
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(not_after))
    }

    pub fn status(&self) -> TlsStatus {
        let cert = self.layout.ca_cert();
        let text = std::fs::read_to_string(&cert).ok();
        let der = text.as_deref().and_then(certs::pem_to_der);
        let ca_trusted = der.as_ref().is_some_and(|der| {
            ochre_platform::certstore::user_roots()
                .map(|roots| roots.iter().any(|root| root.der == *der))
                .unwrap_or(false)
        });
        TlsStatus {
            ca_exists: der.is_some() && self.layout.ca_key().is_file(),
            ca_trusted,
            ca_cert: forward_slashes(&cert),
            ca_key: forward_slashes(&self.layout.ca_key()),
            imported_from_mkcert: der.as_deref().is_some_and(is_mkcert),
        }
    }

    /// Copies mkcert's CA into `certs/ca/`. Refused while certificates
    /// signed by the current CA exist, unless `replace`: the caller then
    /// issues them again (`prepare` sees the newer CA).
    pub fn import_mkcert(&self, replace: bool) -> anyhow::Result<TlsImported> {
        let signed = self.site_ids()?;
        if !signed.is_empty() && !replace {
            return Err(AgentError::CaInUse { projects: signed }.into());
        }
        let candidates = mkcert_caroots();
        let Some(caroot) = candidates
            .iter()
            .find(|dir| dir.join("rootCA.pem").is_file() && dir.join("rootCA-key.pem").is_file())
        else {
            return Err(AgentError::MkcertNotFound {
                searched: candidates.iter().map(|d| d.display().to_string()).collect(),
            }
            .into());
        };
        let cert = read_text(&caroot.join("rootCA.pem"))?;
        let key = read_text(&caroot.join("rootCA-key.pem"))?;
        load_issuer(&cert, &key).context("mkcert's CA cannot be used")?;
        // Written, not copied: a copy keeps mkcert's old modification time,
        // and the certificates signed by the previous CA must look older.
        write_atomically(&self.layout.ca_key(), key.as_bytes())?;
        write_atomically(&self.layout.ca_cert(), cert.as_bytes())?;
        tracing::info!(from = %caroot.display(), "imported mkcert's CA");
        Ok(TlsImported {
            from: caroot.display().to_string(),
            reissued: Vec::new(),
        })
    }

    /// Deletes a project's certificate and key, if there are any.
    pub fn remove_site(&self, id: &str) -> anyhow::Result<()> {
        for path in [self.layout.site_cert(id), self.layout.site_key(id)] {
            match std::fs::remove_file(&path) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                    return Err(err).with_context(|| format!("cannot delete {}", path.display()));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Projects that have a certificate file.
    fn site_ids(&self) -> anyhow::Result<Vec<String>> {
        let dir = self.layout.site_certs_dir();
        let read = match std::fs::read_dir(&dir) {
            Ok(read) => read,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err).with_context(|| format!("cannot read {}", dir.display())),
        };
        let mut ids: Vec<String> = read
            .filter_map(Result::ok)
            .filter_map(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.strip_suffix(".crt"))
                    .map(str::to_owned)
            })
            .collect();
        ids.sort();
        Ok(ids)
    }

    fn ca(&self) -> anyhow::Result<Issuer<'static, KeyPair>> {
        let (cert, key) = (self.layout.ca_cert(), self.layout.ca_key());
        if cert.is_file() && key.is_file() {
            return load_issuer(&read_text(&cert)?, &read_text(&key)?).with_context(|| {
                format!("cannot use the CA in {}", self.layout.ca_dir().display())
            });
        }
        let key_pair = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".to_owned());
        let computer = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "computer".to_owned());
        let mut params = CertificateParams::default();
        params
            .distinguished_name
            .push(DnType::CommonName, certs::ca_common_name(&user, &computer));
        params
            .distinguished_name
            .push(DnType::OrganizationName, "Ochre Stack");
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        let now = SystemTime::now();
        params.not_before = (now - BACKDATE).into();
        params.not_after = (now + certs::CA_VALIDITY).into();
        let certificate = params.self_signed(&key_pair)?;
        write_atomically(&key, key_pair.serialize_pem().as_bytes())?;
        write_atomically(&cert, certificate.pem().as_bytes())?;
        tracing::info!(path = %cert.display(), "created the local CA");
        Ok(Issuer::new(params, key_pair))
    }

    fn issue(
        &self,
        ca: &Issuer<'_, KeyPair>,
        project: &Project,
        names: Vec<String>,
        now: SystemTime,
    ) -> anyhow::Result<()> {
        let key_pair = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let first = project.domains.first().cloned().unwrap_or_default();
        let mut params = CertificateParams::new(names)?;
        params.distinguished_name.push(DnType::CommonName, first);
        params
            .distinguished_name
            .push(DnType::OrganizationName, "Ochre Stack");
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.use_authority_key_identifier_extension = true;
        params.not_before = (now - BACKDATE).into();
        params.not_after = (now + certs::SITE_VALIDITY).into();
        let certificate = params.signed_by(&key_pair, ca)?;
        write_atomically(
            &self.layout.site_key(&project.id),
            key_pair.serialize_pem().as_bytes(),
        )?;
        write_atomically(
            &self.layout.site_cert(&project.id),
            certificate.pem().as_bytes(),
        )?;
        Ok(())
    }

    /// None when either file is missing or the certificate cannot be read.
    fn read_site(&self, id: &str) -> Option<SiteCert> {
        let path = self.layout.site_cert(id);
        if !self.layout.site_key(id).is_file() {
            return None;
        }
        let der = certs::pem_to_der(&std::fs::read_to_string(&path).ok()?)?;
        let (_, cert) = x509_parser::parse_x509_certificate(&der).ok()?;
        let names = cert
            .subject_alternative_name()
            .ok()
            .flatten()
            .map(|san| {
                san.value
                    .general_names
                    .iter()
                    .filter_map(|name| match name {
                        GeneralName::DNSName(dns) => Some((*dns).to_owned()),
                        GeneralName::IPAddress(bytes) => ip_text(bytes),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let not_after = u64::try_from(cert.validity().not_after.timestamp()).ok()?;
        Some(SiteCert {
            names,
            not_after: SystemTime::UNIX_EPOCH + Duration::from_secs(not_after),
            written: modified(&path).ok()?,
        })
    }
}

fn load_issuer(cert_pem: &str, key_pem: &str) -> anyhow::Result<Issuer<'static, KeyPair>> {
    let key = KeyPair::from_pem(key_pem).context("unreadable private key")?;
    Issuer::from_ca_cert_pem(cert_pem, key).context("unreadable CA certificate")
}

fn is_mkcert(der: &[u8]) -> bool {
    x509_parser::parse_x509_certificate(der).is_ok_and(|(_, cert)| {
        cert.subject()
            .iter_organization()
            .any(|org| org.as_str() == Ok(certs::MKCERT_ORGANIZATION))
    })
}

/// mkcert's CAROOT: `%CAROOT%`, then what `mkcert -CAROOT` prints when
/// mkcert is on the PATH, then `%LOCALAPPDATA%\mkcert`.
fn mkcert_caroots() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("CAROOT") {
        dirs.push(PathBuf::from(dir));
    }
    let mut command = std::process::Command::new("mkcert");
    command
        .arg("-CAROOT")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    no_window(&mut command);
    if let Ok(output) = command.output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !text.is_empty() {
            dirs.push(PathBuf::from(text));
        }
    }
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(dir).join("mkcert"));
    }
    dirs.dedup();
    dirs
}

#[cfg(windows)]
fn no_window(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn no_window(_: &mut std::process::Command) {}

fn ip_text(bytes: &[u8]) -> Option<String> {
    match bytes.len() {
        4 => Some(std::net::Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]).to_string()),
        16 => {
            let octets: [u8; 16] = bytes.try_into().ok()?;
            Some(std::net::Ipv6Addr::from(octets).to_string())
        }
        _ => None,
    }
}

fn read_text(path: &Path) -> anyhow::Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))
}

fn modified(path: &Path) -> anyhow::Result<SystemTime> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .with_context(|| format!("cannot read {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ochre-tls-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn project(id: &str, domains: &[&str]) -> Project {
        let text = format!(
            "path = \"D:/www/{id}\"\npreset = \"static\"\ndomains = [{}]\n",
            domains
                .iter()
                .map(|d| format!("\"{d}\""))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let checks = ochre_core::project::Checks {
            is_dir: &|_| true,
            preset_exists: &|_| true,
        };
        ochre_core::project::parse(id, &text, &checks).unwrap().0
    }

    #[test]
    fn creates_the_ca_once_and_reissues_only_what_changed() {
        let root = temp_root("issue");
        let certs = Certs::new(Layout::new(&root));
        let mut shop = project("shop", &["shop.test"]);
        let local = project("local", &[]);

        assert_eq!(
            certs.prepare(std::slice::from_ref(&local)).unwrap(),
            Vec::<String>::new()
        );
        assert!(!certs.status().ca_exists);

        assert_eq!(
            certs.prepare(&[shop.clone(), local.clone()]).unwrap(),
            ["shop"]
        );
        let status = certs.status();
        assert!(status.ca_exists && !status.imported_from_mkcert);
        let ca_before = std::fs::read(certs.layout.ca_cert()).unwrap();

        let read = certs.read_site("shop").unwrap();
        let mut names = read.names.clone();
        names.sort();
        assert_eq!(
            names,
            ["*.shop.test", "127.0.0.1", "localhost", "shop.test"]
        );
        let left = read.not_after.duration_since(SystemTime::now()).unwrap();
        assert!(left > certs::SITE_VALIDITY - Duration::from_secs(120));

        assert!(certs.prepare(&[shop.clone()]).unwrap().is_empty());
        shop.domains.push("admin.shop.test".to_owned());
        assert_eq!(certs.prepare(&[shop.clone()]).unwrap(), ["shop"]);
        assert_eq!(std::fs::read(certs.layout.ca_cert()).unwrap(), ca_before);

        // The CA loaded back from disk signs as well as the fresh one.
        let reloaded = Certs::new(Layout::new(&root));
        std::fs::remove_file(reloaded.layout.site_key("shop")).unwrap();
        assert_eq!(reloaded.prepare(&[shop]).unwrap(), ["shop"]);
        assert_eq!(reloaded.site_ids().unwrap(), ["shop"]);

        reloaded.remove_site("shop").unwrap();
        assert!(reloaded.site_ids().unwrap().is_empty());
        assert!(!reloaded.layout.site_key("shop").exists());
        reloaded.remove_site("shop").unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }
}
