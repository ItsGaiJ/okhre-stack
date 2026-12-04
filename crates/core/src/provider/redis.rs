// SPDX-License-Identifier: GPL-3.0-or-later

//! Redis for Windows from the redis-windows project's GitHub releases: the
//! Cygwin build, run in the console.

use super::{
    Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError, ZipLayout,
    fetched, github,
};
use super::{version_after, version_between};
use crate::slots::Tool;
use crate::version::Version;

pub const RELEASES: &str =
    "https://api.github.com/repos/redis-windows/redis-windows/releases?per_page=100";

pub struct RedisProvider;

impl Provider for RedisProvider {
    fn tool(&self) -> Tool {
        Tool::Redis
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
            Some((version, format!("Redis-{version}-Windows-x64-cygwin.zip")))
        })?;
        Ok(Catalog {
            artifacts,
            support: Default::default(),
        })
    }

    fn layout(&self) -> ZipLayout {
        ZipLayout::Detect
    }

    /// `Redis-8.12.0-Windows-x64-cygwin.zip`; the `-with-Service` builds are not used.
    fn file_name(&self, name: &str) -> Option<FileName> {
        version_between(name, "Redis-", "-Windows-x64-cygwin.zip").map(FileName::Version)
    }

    fn probes(&self) -> Vec<Probe> {
        vec![Probe {
            exe: "redis-server.exe",
            args: vec!["--version"],
        }]
    }

    /// `Redis server v=8.12.0 sha=00000000:0 malloc=libc bits=64 build=…`.
    fn identify(&self, outputs: &[String]) -> Result<Identified, ProviderError> {
        let output = outputs.first().map(String::as_str).unwrap_or_default();
        let version = version_after(output, "v=").ok_or_else(|| ProviderError::NotIdentified {
            detail: "redis-server --version printed no version".to_owned(),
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
            RedisProvider.file_name("Redis-8.12.0-Windows-x64-cygwin.zip"),
            Some(FileName::Version(v("8.12.0")))
        );
        assert_eq!(
            RedisProvider.file_name("Redis-8.12.0-Windows-x64-cygwin-with-Service.zip"),
            None
        );
        let found = RedisProvider
            .identify(&["Redis server v=8.12.0 sha=00000000:0 malloc=libc bits=64\n".to_owned()])
            .unwrap();
        assert_eq!(found.version, v("8.12.0"));
    }

    #[test]
    fn the_cygwin_zip_of_each_release_with_a_digest() {
        let catalog = RedisProvider
            .list_versions(&[Fetched {
                url: RELEASES.to_owned(),
                body: include_str!("../../fixtures/redis/releases.json").to_owned(),
            }])
            .unwrap();
        let versions: Vec<String> = catalog
            .artifacts
            .iter()
            .map(|artifact| artifact.version.to_string())
            .collect();
        // 7.4.2 has no digest; 5.0.7 has no zip.
        assert_eq!(versions, ["8.12.0", "8.10.3", "8.10.2"]);
        let newest = &catalog.artifacts[0];
        assert_eq!(newest.file_name, "Redis-8.12.0-Windows-x64-cygwin.zip");
        assert_eq!(
            crate::provider::sha256_hex(&newest.sha256.unwrap()),
            "b5f0b8ed60bb98f014e05f25e3b355edb1ee3c60f20c9b476a9d5b6415cdd289"
        );
        assert_eq!(newest.size, Some(16_804_934));
        assert_eq!(
            RedisProvider.default_slot(&catalog),
            Some("8.12".parse().unwrap())
        );
    }
}
