// SPDX-License-Identifier: GPL-3.0-or-later

//! RustFS (S3-compatible storage) from its GitHub releases. Its index comes
//! in Task 5.

use super::{
    Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError, ZipLayout,
};
use super::{version_after, version_between};
use crate::slots::Tool;

pub struct RustfsProvider;

impl Provider for RustfsProvider {
    fn tool(&self) -> Tool {
        Tool::Rustfs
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
}
