// SPDX-License-Identifier: GPL-3.0-or-later

//! RustFS (S3-compatible storage) from its GitHub releases; its many
//! pre-releases are left out.

use super::{
    Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError, ZipLayout,
    fetched, github,
};
use super::{version_after, version_between};
use crate::slots::Tool;
use crate::version::Version;

pub const RELEASES: &str = "https://api.github.com/repos/rustfs/rustfs/releases?per_page=100";

pub struct RustfsProvider;

impl Provider for RustfsProvider {
    fn tool(&self) -> Tool {
        Tool::Rustfs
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
            let version: Version = tag.parse().ok()?;
            Some((version, format!("rustfs-windows-x86_64-v{version}.zip")))
        })?;
        Ok(Catalog {
            artifacts,
            support: Default::default(),
        })
    }

    fn layout(&self) -> ZipLayout {
        ZipLayout::Detect
    }

    /// `rustfs-windows-x86_64-v1.0.7.zip`; the `-latest.zip` copy is not recognised.
    fn file_name(&self, name: &str) -> Option<FileName> {
        version_between(name, "rustfs-windows-x86_64-v", ".zip").map(FileName::Version)
    }

    fn probes(&self) -> Vec<Probe> {
        vec![Probe {
            exe: "rustfs.exe",
            args: vec!["--version"],
        }]
    }

    /// `rustfs 1.0.7`, possibly with more after the version.
    fn identify(&self, outputs: &[String]) -> Result<Identified, ProviderError> {
        let output = outputs.first().map(String::as_str).unwrap_or_default();
        let version =
            version_after(output, "rustfs ").ok_or_else(|| ProviderError::NotIdentified {
                detail: "rustfs --version printed no version".to_owned(),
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
            RustfsProvider.file_name("rustfs-windows-x86_64-v1.0.7.zip"),
            Some(FileName::Version("1.0.7".parse().unwrap()))
        );
        assert_eq!(
            RustfsProvider.file_name("rustfs-windows-x86_64-latest.zip"),
            None
        );
        let found = RustfsProvider
            .identify(&["rustfs 1.0.7\n".to_owned()])
            .unwrap();
        assert_eq!(found.version, "1.0.7".parse().unwrap());
    }

    #[test]
    fn releases_only_not_their_pre_releases_or_latest_copy() {
        let catalog = RustfsProvider
            .list_versions(&[Fetched {
                url: RELEASES.to_owned(),
                body: include_str!("../../fixtures/rustfs/releases.json").to_owned(),
            }])
            .unwrap();
        let versions: Vec<String> = catalog
            .artifacts
            .iter()
            .map(|artifact| artifact.version.to_string())
            .collect();
        assert_eq!(versions, ["1.0.7", "1.0.6", "1.0.5"]);
        let newest = &catalog.artifacts[0];
        assert_eq!(newest.file_name, "rustfs-windows-x86_64-v1.0.7.zip");
        assert_eq!(
            crate::provider::sha256_hex(&newest.sha256.unwrap()),
            "d8f58a799836d964bd16440a042028d870130288b7c0c0924471983027d8dce8"
        );
    }
}
