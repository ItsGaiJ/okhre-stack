// SPDX-License-Identifier: GPL-3.0-or-later

//! Mailpit from its GitHub releases.

use super::{
    Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError, ZipLayout,
    fetched, github,
};
use crate::slots::Tool;
use crate::version::Version;

pub const RELEASES: &str = "https://api.github.com/repos/axllent/mailpit/releases?per_page=100";

pub struct MailpitProvider;

impl Provider for MailpitProvider {
    fn tool(&self) -> Tool {
        Tool::Mailpit
    }

    fn indexes(&self) -> Vec<Index> {
        vec![Index {
            url: RELEASES,
            required: true,
        }]
    }

    /// No support dates: the publisher gives none.
    fn list_versions(&self, index: &[Fetched]) -> Result<Catalog, ProviderError> {
        let text = fetched(index, RELEASES)?;
        let artifacts = github::releases(RELEASES, text, |tag| {
            let version: Version = tag.strip_prefix('v')?.parse().ok()?;
            Some((version, "mailpit-windows-amd64.zip".to_owned()))
        })?;
        Ok(Catalog {
            artifacts,
            support: Default::default(),
        })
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
            "I:\\okhre dev\\bin\\mailpit\\vx\\mailpit.exe v1.34.1 compiled with go1.27.4 on windows/amd64\n",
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

    #[test]
    fn each_release_with_a_digest_and_its_one_zip_name() {
        let catalog = MailpitProvider
            .list_versions(&[Fetched {
                url: RELEASES.to_owned(),
                body: include_str!("../../fixtures/mailpit/releases.json").to_owned(),
            }])
            .unwrap();
        let versions: Vec<String> = catalog
            .artifacts
            .iter()
            .map(|artifact| artifact.version.to_string())
            .collect();
        // v1.13.3 has no digest.
        assert_eq!(versions, ["1.34.1", "1.34.0", "1.33.1"]);
        let newest = &catalog.artifacts[0];
        assert_eq!(newest.file_name, "mailpit-windows-amd64.zip");
        assert_eq!(
            crate::provider::sha256_hex(&newest.sha256.unwrap()),
            "6a562cb4d37d5806fa024e0614de7513e0b132934d47bd9b249bed1ff31eced3"
        );
        assert_eq!(
            MailpitProvider.file_name(&newest.file_name),
            Some(FileName::Unversioned)
        );
    }
}
