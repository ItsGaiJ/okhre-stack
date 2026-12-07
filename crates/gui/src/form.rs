// SPDX-License-Identifier: GPL-3.0-or-later

//! The Add / Edit site form in plain Rust: what the user typed, turned into
//! `project.add` or `project.update`, and the agent's errors placed under
//! the field they are about. No Slint types here.

use ochre_core::project::{DomainWarningKind, check_domain, default_docroot, php_allowed};
use ochre_proto::{ErrorBody, ErrorCode, ProjectRecord, ProjectUpdate, WarningCode};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormData {
    pub editing: bool,
    pub id: String,
    pub path: String,
    pub name: String,
    pub preset: String,
    pub docroot: String,
    /// A slot such as `8.4`; empty for none.
    pub php: String,
    pub domains: Vec<String>,
    pub tls: bool,
    pub proxy_port: String,
    /// Approve the folder's `.ochre.toml` commands with this hash once added.
    pub approve: Option<String>,
}

/// The fields an error can sit under; `General` shows above the buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Path,
    Name,
    Docroot,
    Php,
    Domains,
    ProxyPort,
    General,
}

impl FormData {
    pub fn from_record(record: &ProjectRecord, editing: bool) -> Self {
        FormData {
            editing,
            id: record.id.clone(),
            path: record.path.replace('/', "\\"),
            name: record.name.clone().unwrap_or_else(|| record.id.clone()),
            preset: record.preset.clone(),
            docroot: record
                .docroot
                .clone()
                .unwrap_or_else(|| default_docroot(&record.preset).to_owned()),
            php: record.php.clone().unwrap_or_default(),
            domains: record.domains.clone(),
            tls: record.tls,
            proxy_port: record.proxy_port.map(|p| p.to_string()).unwrap_or_default(),
            approve: None,
        }
    }

    fn php(&self) -> Option<String> {
        (php_allowed(&self.preset) && !self.php.is_empty()).then(|| self.php.clone())
    }

    fn proxy_port(&self) -> Result<Option<u16>, Field> {
        if self.preset != "proxy" {
            return Ok(None);
        }
        self.proxy_port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .map(Some)
            .ok_or(Field::ProxyPort)
    }

    pub fn record(&self) -> Result<ProjectRecord, Field> {
        Ok(ProjectRecord {
            id: self.id.clone(),
            name: Some(self.name.trim().to_owned()),
            group: None,
            path: self.path.trim().to_owned(),
            preset: self.preset.clone(),
            docroot: Some(self.docroot.trim().to_owned()),
            php: self.php(),
            domains: self.domains.clone(),
            tls: self.tls,
            enabled: true,
            local_port: None,
            proxy_port: self.proxy_port()?,
            ejected: false,
            processes: Vec::new(),
            schedules: Vec::new(),
        })
    }

    /// Only what changed against the saved record.
    pub fn update(&self, saved: &ProjectRecord) -> Result<ProjectUpdate, Field> {
        let before = FormData::from_record(saved, true);
        let mut update = ProjectUpdate {
            id: saved.id.clone(),
            ..ProjectUpdate::default()
        };
        if self.name.trim() != before.name {
            update.name = Some(self.name.trim().to_owned());
        }
        if self.path.trim() != before.path {
            update.path = Some(self.path.trim().to_owned());
        }
        if self.preset != before.preset {
            update.preset = Some(self.preset.clone());
        }
        if self.docroot.trim() != before.docroot || self.preset != before.preset {
            update.docroot = Some(Some(self.docroot.trim().to_owned()));
        }
        if self.php() != saved.php {
            update.php = Some(self.php());
        }
        if self.domains != before.domains {
            update.domains = Some(self.domains.clone());
        }
        if self.tls != before.tls {
            update.tls = Some(self.tls);
        }
        let proxy_port = self.proxy_port()?;
        if proxy_port != saved.proxy_port {
            update.proxy_port = Some(proxy_port);
        }
        Ok(update)
    }
}

/// The docroot to show after the preset changes: the new preset's default,
/// unless the user typed one of their own.
pub fn docroot_after(old_preset: &str, new_preset: &str, docroot: &str) -> String {
    if docroot == default_docroot(old_preset) {
        default_docroot(new_preset).to_owned()
    } else {
        docroot.to_owned()
    }
}

/// A domain typed in the form: its cleaned form, or the error, and the
/// warning the agent would give.
pub fn check(raw: &str) -> Result<(String, Option<WarningCode>), ErrorBody> {
    match check_domain(raw.trim()) {
        Ok((clean, warning)) => Ok((
            clean,
            warning.map(|kind| match kind {
                DomainWarningKind::ForcesHttps => WarningCode::DomainForcesHttps,
                DomainWarningKind::Mdns => WarningCode::DomainMdns,
                DomainWarningKind::MayBePublic => WarningCode::DomainMayBePublic,
            }),
        )),
        Err(_) => Err(ErrorBody::new(ErrorCode::DomainInvalid).with("domain", raw.trim())),
    }
}

/// Where an error from `project.add` or `project.update` belongs.
pub fn field_of(error: &ErrorBody) -> Field {
    let param = |key: &str| error.params.get(key).and_then(|v| v.as_str());
    match error.code {
        ErrorCode::PathNotAllowed => match param("field") {
            Some("path") => Field::Path,
            Some("docroot") => Field::Docroot,
            _ => Field::General,
        },
        ErrorCode::DomainInvalid | ErrorCode::DomainInUse => Field::Domains,
        ErrorCode::ProjectExists => Field::Name,
        ErrorCode::SlotNotFound => Field::Php,
        ErrorCode::ConfigInvalid => match param("key") {
            Some("php") => Field::Php,
            Some("proxy_port") => Field::ProxyPort,
            Some("docroot") => Field::Docroot,
            Some("name") => Field::Name,
            Some(key) if key.starts_with("domains") => Field::Domains,
            _ => Field::General,
        },
        _ => Field::General,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> ProjectRecord {
        ProjectRecord {
            id: "shop".to_owned(),
            name: Some("shop".to_owned()),
            group: None,
            path: "D:/www/shop".to_owned(),
            preset: "laravel".to_owned(),
            docroot: None,
            php: Some("8.4".to_owned()),
            domains: vec!["shop.test".to_owned()],
            tls: true,
            enabled: true,
            local_port: Some(15101),
            proxy_port: None,
            ejected: false,
            processes: Vec::new(),
            schedules: Vec::new(),
        }
    }

    #[test]
    fn a_new_site_sends_every_field() {
        let form = FormData::from_record(&saved(), false);
        assert_eq!(form.path, r"D:\www\shop");
        assert_eq!(form.docroot, "public");
        let record = form.record().unwrap();
        assert_eq!(record.docroot.as_deref(), Some("public"));
        assert_eq!(record.php.as_deref(), Some("8.4"));
        assert_eq!(record.local_port, None);
    }

    #[test]
    fn an_edit_sends_only_what_changed() {
        let mut form = FormData::from_record(&saved(), true);
        assert_eq!(
            form.update(&saved()).unwrap(),
            ProjectUpdate {
                id: "shop".to_owned(),
                ..ProjectUpdate::default()
            }
        );
        form.domains.push("api.shop.test".to_owned());
        form.tls = false;
        let update = form.update(&saved()).unwrap();
        assert_eq!(
            update.domains,
            Some(vec!["shop.test".to_owned(), "api.shop.test".to_owned()])
        );
        assert_eq!(update.tls, Some(false));
        assert_eq!(update.name, None);

        form.preset = "static".to_owned();
        form.docroot = docroot_after("laravel", "static", &form.docroot);
        let update = form.update(&saved()).unwrap();
        assert_eq!(update.preset.as_deref(), Some("static"));
        assert_eq!(update.docroot, Some(Some(String::new())));
        assert_eq!(update.php, Some(None));
    }

    #[test]
    fn a_proxy_needs_a_port() {
        let mut form = FormData::from_record(&saved(), false);
        form.preset = "proxy".to_owned();
        form.proxy_port = "abc".to_owned();
        assert_eq!(form.record(), Err(Field::ProxyPort));
        form.proxy_port = "3000".to_owned();
        assert_eq!(form.record().unwrap().proxy_port, Some(3000));
    }

    #[test]
    fn domains_are_checked_like_the_agent_does() {
        assert_eq!(
            check(" Shop.Test ").unwrap(),
            ("shop.test".to_owned(), None)
        );
        assert_eq!(
            check("shop.dev").unwrap().1,
            Some(WarningCode::DomainForcesHttps)
        );
        assert_eq!(check("shop").unwrap_err().code, ErrorCode::DomainInvalid);
        assert_eq!(docroot_after("laravel", "php", "public"), "");
        assert_eq!(docroot_after("laravel", "php", "web"), "web");
    }

    #[test]
    fn errors_go_under_their_field() {
        let path = ErrorBody::new(ErrorCode::PathNotAllowed).with("field", "docroot");
        assert_eq!(field_of(&path), Field::Docroot);
        assert_eq!(
            field_of(&ErrorBody::new(ErrorCode::DomainInUse)),
            Field::Domains
        );
        assert_eq!(
            field_of(&ErrorBody::new(ErrorCode::InternalError)),
            Field::General
        );
    }
}
