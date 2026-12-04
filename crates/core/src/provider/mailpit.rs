// SPDX-License-Identifier: GPL-3.0-or-later

//! Mailpit from its GitHub releases. Its index comes in Task 5.

use super::{
    Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError, ZipLayout,
};
use crate::slots::Tool;

pub struct MailpitProvider;

impl Provider for MailpitProvider {
    fn tool(&self) -> Tool {
        Tool::Mailpit
    }

    fn indexes(&self) -> Vec<Index> {
        Vec::new()
    }

    fn list_versions(&self, _index: &[Fetched]) -> Result<Catalog, ProviderError> {
        Ok(Catalog::default())
    }

    fn layout(&self) -> ZipLayout {
        ZipLayout::Detect
    }

    /// `mailpit-windows-amd64.zip`, the same name for every release.
    fn file_name(&self, name: &str) -> Option<FileName> {
        (name == "mailpit-windows-amd64.zip").then_some(FileName::Unversioned)
    }

    fn probes(&self) -> Vec<Probe> {
        vec![Probe {
            exe: "mailpit.exe",
            args: vec!["version"],
        }]
    }

    /// `D:\…\mailpit.exe v1.34.1 compiled with go1.27.4 on windows/amd64`:
    /// its own path first, which may hold spaces, then `v` and the version.
    fn identify(&self, outputs: &[String]) -> Result<Identified, ProviderError> {
        let output = outputs.first().map(String::as_str).unwrap_or_default();
        let version = output
            .split_whitespace()
            .find_map(|word| word.strip_prefix('v')?.parse().ok())
            .ok_or_else(|| ProviderError::NotIdentified {
                detail: "mailpit version printed no version".to_owned(),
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
        assert_eq!(
            MailpitProvider.file_name("mailpit-windows-amd64.zip"),
            Some(FileName::Unversioned)
        );
        assert_eq!(
            MailpitProvider.file_name("mailpit-linux-amd64.tar.gz"),
            None
        );
        for printed in [
            "I:\\ochre dev\\bin\\mailpit\\vx\\mailpit.exe v1.34.1 compiled with go1.27.4 on windows/amd64\n",
            "mailpit v1.34.1 compiled with go1.25.5 on windows/amd64\n",
        ] {
            let found = MailpitProvider.identify(&[printed.to_owned()]).unwrap();
            assert_eq!(found.version, "1.34.1".parse().unwrap());
        }
        assert!(
            MailpitProvider
                .identify(&["mailpit.exe compiled".to_owned()])
                .is_err()
        );
    }
}
