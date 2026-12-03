// SPDX-License-Identifier: GPL-3.0-or-later

//! MySQL Community Server for Windows. Its index (MySQL's own download and
//! archive pages, with GPG signatures) comes in Task 4; until then a build
//! installs from a zip the user downloaded.

use super::{
    Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError, ZipLayout,
};
use super::{version_after, version_between};
use crate::slots::Tool;

pub struct MysqlProvider;

impl Provider for MysqlProvider {
    fn tool(&self) -> Tool {
        Tool::Mysql
    }

    fn indexes(&self) -> Vec<Index> {
        Vec::new()
    }

    fn list_versions(&self, _index: &[Fetched]) -> Result<Catalog, ProviderError> {
        Ok(Catalog::default())
    }

    /// Everything in `mysql-8.4.13.1-winx64/`.
    fn layout(&self) -> ZipLayout {
        ZipLayout::OneTopFolder
    }

    /// `mysql-8.4.13.1-winx64.zip`.
    fn file_name(&self, name: &str) -> Option<FileName> {
        version_between(name, "mysql-", "-winx64.zip").map(FileName::Version)
    }

    fn probes(&self) -> Vec<Probe> {
        vec![Probe {
            exe: "bin/mysqld.exe",
            args: vec!["--version"],
        }]
    }

    /// `…\mysqld.exe  Ver 8.4.13 for Win64 on x86_64 (MySQL Community Server - GPL)`.
    fn identify(&self, outputs: &[String]) -> Result<Identified, ProviderError> {
        let output = outputs.first().map(String::as_str).unwrap_or_default();
        let version =
            version_after(output, " Ver ").ok_or_else(|| ProviderError::NotIdentified {
                detail: "mysqld --version printed no version".to_owned(),
            })?;
        Ok(Identified {
            version,
            compiler: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_versions() {
        let v = |text: &str| text.parse().unwrap();
        assert_eq!(
            MysqlProvider.file_name("mysql-8.4.13.1-winx64.zip"),
            Some(FileName::Version(v("8.4.13.1")))
        );
        assert_eq!(
            MysqlProvider.file_name("mysql-8.4.11-winx64.zip"),
            Some(FileName::Version(v("8.4.11")))
        );
        assert_eq!(MysqlProvider.file_name("mysql-8.4.11-winx64.msi"), None);
        let found = MysqlProvider
            .identify(&[
                "D:\\x\\bin\\mysqld.exe  Ver 8.4.13 for Win64 on x86_64 (MySQL Community Server - GPL)\n"
                    .to_owned(),
            ])
            .unwrap();
        assert_eq!(found.version, v("8.4.13"));
        assert!(MysqlProvider.identify(&["nothing".to_owned()]).is_err());
    }
}
