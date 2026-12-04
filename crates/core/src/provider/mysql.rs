// SPDX-License-Identifier: GPL-3.0-or-later

//! MySQL Community Server for Windows, from the list that ships with Ochre
//! (`mysql.toml`): MySQL's pages refuse clients they do not know. Each build
//! is checked by its GPG signature and its MD5.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::{
    Artifact, Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError,
    Support, ZipLayout, parse_md5,
};
use super::{version_after, version_between};
use crate::slots::Tool;
use crate::version::{Slot, Version};

/// The builds Ochre offers, with their MD5 and signature.
const BUILDS: &str = include_str!("mysql.toml");
const BUILDS_NAME: &str = "mysql.toml";

/// Where a person downloads MySQL by hand.
pub const DOWNLOADS: &str = "https://dev.mysql.com/downloads/mysql/?os=3";

/// The page a person opens to download a line's build by hand.
pub fn download_page(slot: Slot) -> String {
    format!("https://dev.mysql.com/downloads/mysql/{slot}.html?os=3")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Builds {
    build: Vec<Build>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Build {
    version: String,
    support: BuildSupport,
    size: u64,
    md5: String,
    signature: String,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum BuildSupport {
    Lts,
    Innovation,
    EndOfLife,
}

fn invalid(detail: &str) -> ProviderError {
    ProviderError::IndexInvalid {
        url: BUILDS_NAME.to_owned(),
        detail: detail.to_owned(),
    }
}

fn parse_builds(text: &str) -> Result<Catalog, ProviderError> {
    let builds: Builds = toml::from_str(text).map_err(|err| invalid(&err.to_string()))?;
    let mut artifacts = Vec::new();
    let mut support = BTreeMap::new();
    for build in builds.build {
        let version: Version = build
            .version
            .parse()
            .map_err(|_| invalid(&format!("version {:?}", build.version)))?;
        let md5 = parse_md5(&build.md5).ok_or_else(|| invalid(&format!("MD5 of {version}")))?;
        let slot = version.slot();
        let state = match build.support {
            BuildSupport::Lts => Support::Active,
            BuildSupport::Innovation => Support::Innovation,
            BuildSupport::EndOfLife => Support::EndOfLife {
                since: String::new(),
            },
        };
        if support.insert(slot, state).is_some() {
            return Err(invalid(&format!("line {slot} listed twice")));
        }
        let file_name = format!("mysql-{version}-winx64.zip");
        artifacts.push(Artifact {
            version,
            url: format!("https://cdn.mysql.com/Downloads/MySQL-{slot}/{file_name}"),
            file_name,
            sha256: None,
            size: Some(build.size),
            md5: Some(md5),
            signature: Some(build.signature),
        });
    }
    artifacts.sort_by_key(|artifact| std::cmp::Reverse(artifact.version));
    Ok(Catalog { artifacts, support })
}

pub struct MysqlProvider;

impl Provider for MysqlProvider {
    fn tool(&self) -> Tool {
        Tool::Mysql
    }

    /// Nothing to fetch: the list ships with Ochre.
    fn indexes(&self) -> Vec<Index> {
        Vec::new()
    }

    fn list_versions(&self, _index: &[Fetched]) -> Result<Catalog, ProviderError> {
        parse_builds(BUILDS)
    }

    /// The newest LTS line.
    fn default_slot(&self, catalog: &Catalog) -> Option<Slot> {
        catalog
            .artifacts
            .iter()
            .map(|artifact| artifact.version.slot())
            .find(|slot| catalog.support.get(slot) == Some(&Support::Active))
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
    use crate::provider::hex;

    fn v(text: &str) -> Version {
        text.parse().unwrap()
    }

    fn slot(text: &str) -> Slot {
        text.parse().unwrap()
    }

    #[test]
    fn every_line_is_listed_with_its_support() {
        let catalog = MysqlProvider.list_versions(&[]).unwrap();
        assert_eq!(catalog.support[&slot("26.10")], Support::Innovation);
        assert_eq!(catalog.support[&slot("9.7")], Support::Active);
        assert_eq!(catalog.support[&slot("8.4")], Support::Active);
        assert!(matches!(
            catalog.support[&slot("8.0")],
            Support::EndOfLife { .. }
        ));
        assert_eq!(MysqlProvider.default_slot(&catalog), Some(slot("9.7")));
        assert!(
            catalog
                .artifacts
                .windows(2)
                .all(|w| w[0].version > w[1].version)
        );
        for artifact in &catalog.artifacts {
            assert!(artifact.checkable(), "{}", artifact.version);
            assert_eq!(
                MysqlProvider.file_name(&artifact.file_name),
                Some(FileName::Version(artifact.version))
            );
            assert!(
                artifact
                    .signature
                    .as_deref()
                    .is_some_and(|text| text.starts_with("-----BEGIN PGP SIGNATURE-----"))
            );
        }
    }

    #[test]
    fn a_build_comes_from_mysqls_cdn_with_its_md5() {
        let catalog = MysqlProvider.list_versions(&[]).unwrap();
        let lts = catalog.pick(slot("8.4"), None).unwrap();
        assert_eq!(lts.version, v("8.4.13.1"));
        assert_eq!(
            lts.url,
            "https://cdn.mysql.com/Downloads/MySQL-8.4/mysql-8.4.13.1-winx64.zip"
        );
        assert_eq!(hex(&lts.md5.unwrap()), "d05e97a33b1bb0f49d88f09447bc3f9c");
        assert_eq!(lts.size, Some(281_355_352));
    }

    #[test]
    fn a_broken_list_is_refused() {
        let twice = format!(
            "{BUILDS}
{}",
            &BUILDS[BUILDS.find("[[build]]").unwrap()..]
        );
        assert!(matches!(
            parse_builds(&twice),
            Err(ProviderError::IndexInvalid { .. })
        ));
        let bad_md5 = BUILDS.replacen("md5 = \"", "md5 = \"x", 1);
        assert!(parse_builds(&bad_md5).is_err());
        let unknown = BUILDS.replacen(
            "support = \"lts\"",
            "support = \"lts\"
mirror = 1",
            1,
        );
        assert!(parse_builds(&unknown).is_err());
    }

    #[test]
    fn names_and_versions() {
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
