// SPDX-License-Identifier: GPL-3.0-or-later

//! MySQL Community Server for Windows. The versions are the tags of MySQL's
//! GitHub repository; the ZIPs and their GPG signatures come from MySQL's CDN,
//! whose pages refuse clients they do not know. How long each line gets fixes
//! ships with Okhre (`mysql.toml`).

use std::collections::BTreeMap;

use serde::Deserialize;

use super::{
    Artifact, Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError,
    Support, ZipLayout,
};
use super::{version_after, version_between};
use crate::slots::Tool;
use crate::version::{Slot, Version};

/// Every tag of the server's repository whose name starts with `mysql-`, in
/// one answer.
pub const TAGS: &str =
    "https://api.github.com/repos/mysql/mysql-server/git/matching-refs/tags/mysql-";

/// How long each line gets fixes.
const LINES: &str = include_str!("mysql.toml");
const LINES_NAME: &str = "mysql.toml";

/// Where a person downloads MySQL by hand.
pub const DOWNLOADS: &str = "https://dev.mysql.com/downloads/mysql/?os=3";

/// The page a person opens to download a line's build by hand.
pub fn download_page(slot: Slot) -> String {
    format!("https://dev.mysql.com/downloads/mysql/{slot}.html?os=3")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lines {
    line: Vec<Line>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    slot: String,
    support: LineSupport,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum LineSupport {
    Lts,
    EndOfLife,
}

#[derive(Deserialize)]
struct Ref {
    #[serde(rename = "ref")]
    name: String,
}

fn parse_lines(text: &str) -> Result<BTreeMap<Slot, Support>, ProviderError> {
    let invalid = |detail: String| ProviderError::IndexInvalid {
        url: LINES_NAME.to_owned(),
        detail,
    };
    let lines: Lines = toml::from_str(text).map_err(|err| invalid(err.to_string()))?;
    let mut support = BTreeMap::new();
    for line in lines.line {
        let slot: Slot = line
            .slot
            .parse()
            .map_err(|_| invalid(format!("line {:?}", line.slot)))?;
        let state = match line.support {
            LineSupport::Lts => Support::Active,
            LineSupport::EndOfLife => Support::EndOfLife {
                since: String::new(),
            },
        };
        if support.insert(slot, state).is_some() {
            return Err(invalid(format!("line {slot} listed twice")));
        }
    }
    Ok(support)
}

/// `refs/tags/mysql-8.4.13.1`: a server release. Cluster, labs and
/// pre-release tags (`mysql-cluster-…`, `mysql-8.4.0-fc40`, `mysql-5.0.2-alpha`)
/// are not.
fn release(name: &str) -> Option<Version> {
    let version = name.strip_prefix("refs/tags/mysql-")?;
    if !version
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return None;
    }
    version.parse().ok()
}

fn parse_tags(body: &str, known: BTreeMap<Slot, Support>) -> Result<Catalog, ProviderError> {
    let refs: Vec<Ref> = serde_json::from_str(body).map_err(|err| ProviderError::IndexInvalid {
        url: TAGS.to_owned(),
        detail: err.to_string(),
    })?;
    let newest_known = known.keys().next_back().copied();
    let mut support = BTreeMap::new();
    let mut artifacts = Vec::new();
    for version in refs.iter().filter_map(|tag| release(&tag.name)) {
        let slot = version.slot();
        let state = match known.get(&slot) {
            Some(state) => state.clone(),
            None if newest_known.is_none_or(|newest| slot > newest) => Support::Innovation,
            None => continue,
        };
        support.insert(slot, state);
        let file_name = format!("mysql-{version}-winx64.zip");
        artifacts.push(Artifact {
            version,
            url: format!("https://cdn.mysql.com/Downloads/MySQL-{slot}/{file_name}"),
            moved_to: Some(format!(
                "https://cdn.mysql.com/archives/mysql-{slot}/{file_name}"
            )),
            file_name,
            sha256: None,
            size: None,
            signed: true,
            min_php: None,
        });
    }
    if artifacts.is_empty() {
        return Err(ProviderError::IndexInvalid {
            url: TAGS.to_owned(),
            detail: "no release tags".to_owned(),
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

    fn indexes(&self) -> Vec<Index> {
        vec![Index {
            url: TAGS,
            required: true,
        }]
    }

    fn list_versions(&self, index: &[Fetched]) -> Result<Catalog, ProviderError> {
        let tags = index
            .iter()
            .find(|fetched| fetched.url == TAGS)
            .ok_or_else(|| ProviderError::IndexInvalid {
                url: TAGS.to_owned(),
                detail: "not fetched".to_owned(),
            })?;
        parse_tags(&tags.body, parse_lines(LINES)?)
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

    const FIXTURE: &str = include_str!("../../fixtures/mysql/tags.json");

    fn v(text: &str) -> Version {
        text.parse().unwrap()
    }

    fn slot(text: &str) -> Slot {
        text.parse().unwrap()
    }

    fn catalog() -> Catalog {
        MysqlProvider
            .list_versions(&[Fetched {
                url: TAGS.to_owned(),
                body: FIXTURE.to_owned(),
            }])
            .unwrap()
    }

    #[test]
    fn known_lines_keep_their_support_and_newer_ones_are_innovation() {
        let catalog = catalog();
        assert_eq!(catalog.support[&slot("26.10")], Support::Innovation);
        assert_eq!(catalog.support[&slot("26.7")], Support::Innovation);
        assert_eq!(catalog.support[&slot("9.7")], Support::Active);
        assert_eq!(catalog.support[&slot("8.4")], Support::Active);
        assert!(matches!(
            catalog.support[&slot("8.0")],
            Support::EndOfLife { .. }
        ));
        for gone in ["9.6", "8.1", "5.7", "5.0", "3.23"] {
            assert!(!catalog.support.contains_key(&slot(gone)), "{gone}");
        }
        assert_eq!(MysqlProvider.default_slot(&catalog), Some(slot("9.7")));
    }

    #[test]
    fn every_release_tag_is_a_signed_build_on_mysqls_cdn() {
        let catalog = catalog();
        let versions: Vec<String> = catalog
            .artifacts
            .iter()
            .filter(|artifact| artifact.version.slot() == slot("8.4"))
            .map(|artifact| artifact.version.to_string())
            .collect();
        assert_eq!(
            versions,
            [
                "8.4.13.1", "8.4.13", "8.4.11", "8.4.10", "8.4.9", "8.4.8", "8.4.7", "8.4.6",
                "8.4.5", "8.4.4", "8.4.3", "8.4.2", "8.4.1", "8.4.0"
            ]
        );
        let lts = catalog.pick(slot("8.4"), None).unwrap();
        assert_eq!(
            lts.url,
            "https://cdn.mysql.com/Downloads/MySQL-8.4/mysql-8.4.13.1-winx64.zip"
        );
        assert_eq!(
            lts.moved_to.as_deref(),
            Some("https://cdn.mysql.com/archives/mysql-8.4/mysql-8.4.13.1-winx64.zip")
        );
        for artifact in &catalog.artifacts {
            assert!(
                artifact.signed && artifact.checkable(),
                "{}",
                artifact.version
            );
            assert_eq!(
                MysqlProvider.file_name(&artifact.file_name),
                Some(FileName::Version(artifact.version))
            );
        }
    }

    #[test]
    fn only_server_releases_are_versions() {
        assert_eq!(release("refs/tags/mysql-8.4.13.1"), Some(v("8.4.13.1")));
        assert_eq!(release("refs/tags/mysql-26.10.0"), Some(v("26.10.0")));
        for other in [
            "refs/tags/mysql-cluster-8.4.13",
            "refs/tags/mysql-8.4.0-fc40",
            "refs/tags/mysql-8.4.1-labs-mrs8-preview-release",
            "refs/tags/mysql-5.0.2-alpha",
            "refs/tags/mysql-3.23.29a-gamma",
            "refs/heads/mysql-8.4.13",
        ] {
            assert_eq!(release(other), None, "{other}");
        }
    }

    #[test]
    fn a_broken_answer_or_list_is_refused() {
        let fetched = |body: &str| {
            MysqlProvider.list_versions(&[Fetched {
                url: TAGS.to_owned(),
                body: body.to_owned(),
            }])
        };
        assert!(matches!(
            fetched("<html>rate limited</html>"),
            Err(ProviderError::IndexInvalid { .. })
        ));
        assert!(fetched("[]").is_err());
        assert!(MysqlProvider.list_versions(&[]).is_err());
        let twice = format!("{LINES}\n[[line]]\nslot = \"8.4\"\nsupport = \"lts\"\n");
        assert!(parse_lines(&twice).is_err());
        assert!(parse_lines(&LINES.replacen("\"lts\"", "\"innovation\"", 1)).is_err());
    }

    #[test]
    fn without_a_known_line_every_release_is_innovation() {
        let catalog = parse_tags(FIXTURE, BTreeMap::new()).unwrap();
        assert_eq!(catalog.support[&slot("8.0")], Support::Innovation);
        assert_eq!(catalog.support[&slot("5.7")], Support::Innovation);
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
