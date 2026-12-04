// SPDX-License-Identifier: GPL-3.0-or-later

//! nginx for Windows from nginx's own GitHub releases, which publish a
//! SHA-256 digest for each zip from 1.29.0 on.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::{
    Artifact, Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError,
    Support, ZipLayout, parse_sha256, version_between,
};
use crate::slots::Tool;
use crate::version::{Slot, Version};

/// Every release fits in one page; unauthenticated, far below GitHub's limit.
pub const RELEASES: &str = "https://api.github.com/repos/nginx/nginx/releases?per_page=100";

pub struct NginxProvider;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    size: Option<u64>,
    browser_download_url: String,
}

/// An even minor is a stable branch (1.30), an odd one mainline (1.31).
pub fn is_stable(slot: Slot) -> bool {
    slot.minor.is_multiple_of(2)
}

fn invalid(detail: impl ToString) -> ProviderError {
    ProviderError::IndexInvalid {
        url: RELEASES.to_owned(),
        detail: detail.to_string(),
    }
}

/// Releases with a `nginx-X.Y.Z.zip` asset of their own version and a
/// SHA-256 digest; the others cannot be verified and are left out.
fn parse_releases(text: &str) -> Result<Vec<Artifact>, ProviderError> {
    let releases: Vec<Release> = serde_json::from_str(text).map_err(invalid)?;
    let mut artifacts = Vec::new();
    for release in releases {
        if release.draft || release.prerelease {
            continue;
        }
        let Some(version) = release
            .tag_name
            .strip_prefix("release-")
            .and_then(|text| text.parse::<Version>().ok())
        else {
            continue;
        };
        // A release may carry another version's zip (1.29.5 has 1.29.7's).
        let file_name = format!("nginx-{version}.zip");
        let Some(asset) = release.assets.iter().find(|asset| asset.name == file_name) else {
            continue;
        };
        let Some(digest) = asset.digest.as_deref() else {
            continue;
        };
        let sha256 = digest
            .strip_prefix("sha256:")
            .and_then(parse_sha256)
            .ok_or_else(|| invalid(format!("{file_name}: bad digest")))?;
        artifacts.push(Artifact {
            version,
            url: asset.browser_download_url.clone(),
            file_name,
            sha256: Some(sha256),
            size: asset.size,
            moved_to: None,
            signed: false,
        });
    }
    Ok(artifacts)
}

/// Only the newest stable and the newest mainline branch get fixes.
fn support(artifacts: &[Artifact]) -> BTreeMap<Slot, Support> {
    let slots: Vec<Slot> = artifacts.iter().map(|a| a.version.slot()).collect();
    let newest = |stable: bool| {
        slots
            .iter()
            .copied()
            .filter(|&slot| is_stable(slot) == stable)
            .max()
    };
    let maintained = [newest(true), newest(false)];
    slots
        .iter()
        .map(|&slot| {
            let state = if maintained.contains(&Some(slot)) {
                Support::Active
            } else {
                Support::Unsupported
            };
            (slot, state)
        })
        .collect()
}

impl Provider for NginxProvider {
    fn tool(&self) -> Tool {
        Tool::Nginx
    }

    fn indexes(&self) -> Vec<Index> {
        vec![Index {
            url: RELEASES,
            required: true,
        }]
    }

    fn list_versions(&self, index: &[Fetched]) -> Result<Catalog, ProviderError> {
        let text = index
            .iter()
            .find(|fetched| fetched.url == RELEASES)
            .map(|fetched| fetched.body.as_str())
            .ok_or_else(|| invalid("missing"))?;
        let mut artifacts = parse_releases(text)?;
        artifacts.sort_by_key(|a| std::cmp::Reverse(a.version));
        artifacts.dedup_by_key(|artifact| artifact.version);
        let support = support(&artifacts);
        Ok(Catalog { artifacts, support })
    }

    /// The newest stable branch.
    fn default_slot(&self, catalog: &Catalog) -> Option<Slot> {
        catalog
            .artifacts
            .iter()
            .map(|artifact| artifact.version.slot())
            .find(|&slot| is_stable(slot))
    }

    fn layout(&self) -> ZipLayout {
        ZipLayout::OneTopFolder
    }

    /// `nginx-1.30.8.zip`.
    fn file_name(&self, name: &str) -> Option<FileName> {
        version_between(name, "nginx-", ".zip").map(FileName::Version)
    }

    fn probes(&self) -> Vec<Probe> {
        vec![Probe {
            exe: "nginx.exe",
            args: vec!["-v"],
        }]
    }

    /// `nginx version: nginx/1.30.8`, printed on stderr.
    fn identify(&self, outputs: &[String]) -> Result<Identified, ProviderError> {
        let output = outputs.first().map(String::as_str).unwrap_or_default();
        let version = output
            .lines()
            .find_map(|line| line.trim().strip_prefix("nginx version: nginx/"))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|text| text.parse::<Version>().ok())
            .ok_or_else(|| ProviderError::NotIdentified {
                detail: "nginx -v printed no version".to_owned(),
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

    fn v(text: &str) -> Version {
        text.parse().unwrap()
    }

    fn slot(text: &str) -> Slot {
        text.parse().unwrap()
    }

    fn catalog() -> Catalog {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .join("nginx")
            .join("releases.json");
        let body = std::fs::read_to_string(path).unwrap();
        NginxProvider
            .list_versions(&[Fetched {
                url: RELEASES.to_owned(),
                body,
            }])
            .unwrap()
    }

    #[test]
    fn only_releases_with_their_own_zip_and_a_digest_are_offered() {
        let catalog = catalog();
        let versions: Vec<Version> = catalog.artifacts.iter().map(|a| a.version).collect();
        assert_eq!(versions.first(), Some(&v("1.31.10")));
        // 1.28.0 and older publish no digest.
        assert!(versions.iter().all(|&version| version >= v("1.28.1")));
        assert!(!versions.contains(&v("1.28.0")));
        assert!(versions.contains(&v("1.29.0")));

        let artifact = catalog.pick(slot("1.30"), None).unwrap();
        assert_eq!(artifact.version, v("1.30.8"));
        assert_eq!(artifact.file_name, "nginx-1.30.8.zip");
        assert_eq!(
            artifact.url,
            "https://github.com/nginx/nginx/releases/download/release-1.30.8/nginx-1.30.8.zip"
        );
        assert_eq!(artifact.size, Some(2775867));
        assert_eq!(
            super::super::sha256_hex(&artifact.sha256.unwrap()),
            "ccd0c03ff665d4534e6595e455624ededc9eeb11a81a6a128920fcc928be1151"
        );
    }

    #[test]
    fn a_release_carrying_another_versions_zip_gets_its_own() {
        let catalog = catalog();
        let artifact = catalog.pick(slot("1.29"), Some(v("1.29.5"))).unwrap();
        assert_eq!(artifact.file_name, "nginx-1.29.5.zip");
        assert_eq!(
            super::super::sha256_hex(&artifact.sha256.unwrap()),
            "520092accf6e262a7d84ab9406f2e0f2bdf9c7290a9a07cd340b09dc0149e34c"
        );
    }

    #[test]
    fn releases_without_a_digest_or_a_zip_are_skipped() {
        let text = r#"[
            {"tag_name": "release-1.31.0", "assets": [
                {"name": "nginx-1.31.0.tar.gz", "digest": "sha256:00", "size": 1,
                 "browser_download_url": "https://github.com/x.tar.gz"}]},
            {"tag_name": "release-1.30.0", "assets": [
                {"name": "nginx-1.30.0.zip", "digest": null, "size": 1,
                 "browser_download_url": "https://github.com/x.zip"}]},
            {"tag_name": "release-1.29.9", "draft": true, "assets": []},
            {"tag_name": "something-else", "assets": []}
        ]"#;
        assert!(parse_releases(text).unwrap().is_empty());
        assert!(matches!(
            parse_releases("{}"),
            Err(ProviderError::IndexInvalid { .. })
        ));
    }

    #[test]
    fn the_newest_stable_and_mainline_are_maintained() {
        let catalog = catalog();
        assert_eq!(catalog.support[&slot("1.31")], Support::Active);
        assert_eq!(catalog.support[&slot("1.30")], Support::Active);
        assert_eq!(catalog.support[&slot("1.29")], Support::Unsupported);
        assert_eq!(catalog.support[&slot("1.28")], Support::Unsupported);
        assert_eq!(NginxProvider.default_slot(&catalog), Some(slot("1.30")));
    }

    #[test]
    fn the_version_comes_from_nginx_v() {
        let found = NginxProvider
            .identify(&["nginx version: nginx/1.30.8\r\n".to_owned()])
            .unwrap();
        assert_eq!(found.version, v("1.30.8"));
        assert!(NginxProvider.identify(&["nope".to_owned()]).is_err());
    }

    #[test]
    fn zip_names_give_the_version() {
        assert_eq!(
            NginxProvider.file_name("nginx-1.30.8.zip"),
            Some(FileName::Version(v("1.30.8")))
        );
        assert_eq!(NginxProvider.file_name("nginx-1.30.8.tar.gz"), None);
    }
}
