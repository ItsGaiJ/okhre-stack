// SPDX-License-Identifier: GPL-3.0-or-later

//! Redis for Windows from the redis-windows project's GitHub releases: the
//! Cygwin build, run in the console. Its index comes in Task 5.

use super::{
    Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError, ZipLayout,
};
use super::{version_after, version_between};
use crate::slots::Tool;

pub struct RedisProvider;

impl Provider for RedisProvider {
    fn tool(&self) -> Tool {
        Tool::Redis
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
}
