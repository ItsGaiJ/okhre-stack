// SPDX-License-Identifier: GPL-3.0-or-later

//! Composer from getcomposer.org: the current line (slot `2`) and the LTS
//! (`2.2`). Each phar has a `.sha256sum` and a `.sig` next to it, fetched
//! for the version being installed.

use serde::Deserialize;

use super::{
    Artifact, Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError,
    Support, ZipLayout, fetched, parse_sha256, version_after,
};
use crate::slots::{COMPOSER_LTS, Tool};
use crate::version::Version;

pub const VERSIONS: &str = "https://getcomposer.org/versions";
const DOWNLOAD: &str = "https://getcomposer.org/download";

/// What the agent runs a phar with: `php -n composer.phar --version --no-ansi`.
pub const PHAR: &str = "composer.phar";

pub struct ComposerProvider;

#[derive(Deserialize)]
struct Entry {
    version: String,
    #[serde(rename = "min-php")]
    min_php: Option<u32>,
    #[serde(rename = "maintenance-until")]
    maintenance_until: Option<String>,
}

pub fn phar_url(version: Version) -> String {
    format!("{DOWNLOAD}/{version}/{PHAR}")
}

pub fn checksum_url(version: Version) -> String {
    format!("{}.sha256sum", phar_url(version))
}

pub fn signature_url(version: Version) -> String {
    format!("{}.sig", phar_url(version))
}

/// `<hex>  composer.phar`.
pub fn parse_checksum(text: &str) -> Option<[u8; 32]> {
    parse_sha256(text.split_whitespace().next()?)
}

/// `{"sha384": "<base64>"}`: an RSA PKCS#1 v1.5 signature over the phar's
/// SHA-384, by Composer's *Tags* key.
pub fn parse_signature(text: &str) -> Option<Vec<u8>> {
    #[derive(Deserialize)]
    struct Sig {
        sha384: String,
    }
    let sig: Sig = serde_json::from_str(text).ok()?;
    crate::certs::base64_decode(&sig.sha384).filter(|bytes| !bytes.is_empty())
}

/// A downloaded phar keeps its version in its name: two versions share
/// `downloads/`.
pub fn download_name(version: Version) -> String {
    format!("composer-{version}.phar")
}

impl Provider for ComposerProvider {
    fn tool(&self) -> Tool {
        Tool::Composer
    }

    fn indexes(&self) -> Vec<Index> {
        vec![Index {
            url: VERSIONS,
            required: true,
        }]
    }

    /// The newest stable release that is not LTS (slot `2`) and the newest
    /// LTS (`2.2`). Checksums are not in the list: the agent fetches the
    /// `.sha256sum` of the version it installs.
    fn list_versions(&self, index: &[Fetched]) -> Result<Catalog, ProviderError> {
        let text = fetched(index, VERSIONS)?;
        let invalid = |detail: String| ProviderError::IndexInvalid {
            url: VERSIONS.to_owned(),
            detail,
        };
        let lists: std::collections::BTreeMap<String, serde_json::Value> =
            serde_json::from_str(text).map_err(|err| invalid(err.to_string()))?;
        let entries = |key: &str| -> Vec<Entry> {
            lists
                .get(key)
                .cloned()
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default()
        };
        let mut catalog = Catalog::default();
        let mut add = |entry: &Entry| {
            let Ok(version) = entry.version.parse::<Version>() else {
                return;
            };
            if catalog
                .artifacts
                .iter()
                .any(|known| known.version == version)
            {
                return;
            }
            let slot = Tool::Composer.slot_of(version);
            let support = match &entry.maintenance_until {
                Some(until) => Support::SecurityOnly {
                    until: until.clone(),
                },
                None => Support::Active,
            };
            catalog.support.entry(slot).or_insert(support);
            catalog.artifacts.push(Artifact {
                version,
                url: phar_url(version),
                file_name: download_name(version),
                sha256: None,
                size: None,
                moved_to: None,
                signed: false,
                min_php: entry.min_php,
            });
        };
        for entry in entries("stable").iter().chain(&entries("2.2")) {
            let slot = entry
                .version
                .parse::<Version>()
                .map(|version| Tool::Composer.slot_of(version));
            if slot.is_ok_and(|slot| slot.is_line() || slot == COMPOSER_LTS) {
                add(entry);
            }
        }
        if catalog.artifacts.is_empty() {
            return Err(invalid("no stable or 2.2 release".to_owned()));
        }
        catalog
            .artifacts
            .sort_by_key(|artifact| std::cmp::Reverse(artifact.version));
        Ok(catalog)
    }

    /// The current line, not the LTS.
    fn default_slot(&self, catalog: &Catalog) -> Option<crate::version::Slot> {
        catalog
            .artifacts
            .iter()
            .map(|artifact| Tool::Composer.slot_of(artifact.version))
            .find(|slot| slot.is_line())
    }

    /// Unused: a phar is not a zip.
    fn layout(&self) -> ZipLayout {
        ZipLayout::FilesAtTop
    }

    /// `composer.phar` as getcomposer.org names it; its hash says which
    /// version it is.
    fn file_name(&self, name: &str) -> Option<FileName> {
        name.eq_ignore_ascii_case(PHAR)
            .then_some(FileName::Unversioned)
    }

    /// None of its own: the agent runs the phar with an installed PHP.
    fn probes(&self) -> Vec<Probe> {
        Vec::new()
    }

    /// `Composer version 2.11.3 2026-11-20 10:03:51`.
    fn identify(&self, outputs: &[String]) -> Result<Identified, ProviderError> {
        let output = outputs.first().map(String::as_str).unwrap_or_default();
        let version = version_after(output, "Composer version ").ok_or_else(|| {
            ProviderError::NotIdentified {
                detail: "composer --version printed no version".to_owned(),
            }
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
    use crate::version::Slot;

    const LIST: &str = r#"{
        "stable": [
            {"path": "/download/2.11.3/composer.phar", "version": "2.11.3", "min-php": 70205, "lts": false, "maintenance": "bugfix", "maintenance-until": null},
            {"path": "/download/2.2.33/composer.phar", "version": "2.2.33", "min-php": 50300, "lts": true, "maintenance": "critical-security", "maintenance-until": "2026-12-31"}
        ],
        "preview": [{"path": "/download/2.12.0-RC1/composer.phar", "version": "2.12.0-RC1", "min-php": 70205}],
        "snapshot": [{"path": "/composer.phar", "version": "479ab66d85de574d177d0f822521272f87781598", "min-php": 70205}],
        "2.2": [{"path": "/download/2.2.33/composer.phar", "version": "2.2.33", "min-php": 50300, "lts": true, "maintenance-until": "2026-12-31"}],
        "2": [{"path": "/download/2.11.3/composer.phar", "version": "2.11.3", "min-php": 70205}],
        "1": [{"path": "/download/1.10.27/composer.phar", "version": "1.10.27", "min-php": 50300}]
    }"#;

    fn catalog() -> Catalog {
        ComposerProvider
            .list_versions(&[Fetched {
                url: VERSIONS.to_owned(),
                body: LIST.to_owned(),
            }])
            .unwrap()
    }

    #[test]
    fn the_current_line_and_the_lts() {
        let catalog = catalog();
        let versions: Vec<String> = catalog
            .artifacts
            .iter()
            .map(|artifact| artifact.version.to_string())
            .collect();
        assert_eq!(versions, ["2.11.3", "2.2.33"]);
        let current = catalog
            .pick_in(Tool::Composer, Slot::line(2), None)
            .unwrap();
        assert_eq!(current.version.to_string(), "2.11.3");
        assert_eq!(current.min_php, Some(70205));
        assert_eq!(
            current.url,
            "https://getcomposer.org/download/2.11.3/composer.phar"
        );
        assert_eq!(current.file_name, "composer-2.11.3.phar");
        let lts = catalog.pick_in(Tool::Composer, COMPOSER_LTS, None).unwrap();
        assert_eq!(lts.min_php, Some(50300));
        assert_eq!(
            catalog.support.get(&COMPOSER_LTS),
            Some(&Support::SecurityOnly {
                until: "2026-12-31".to_owned()
            })
        );
        assert_eq!(catalog.support.get(&Slot::line(2)), Some(&Support::Active));
        assert_eq!(ComposerProvider.default_slot(&catalog), Some(Slot::line(2)));
        assert!(
            catalog
                .pick_in(
                    Tool::Composer,
                    Slot {
                        major: 2,
                        minor: 11
                    },
                    None
                )
                .is_none()
        );
    }

    #[test]
    fn an_unreadable_list_is_refused() {
        let list = |body: &str| {
            ComposerProvider.list_versions(&[Fetched {
                url: VERSIONS.to_owned(),
                body: body.to_owned(),
            }])
        };
        assert!(list("<html>").is_err());
        assert!(list(r#"{"stable": []}"#).is_err());
    }

    #[test]
    fn checksums_signatures_and_versions() {
        let hex = "04f8b003da4e3a2459056591fbfebd02b4dc3e5adeb158616b90cf55a65113ec";
        assert_eq!(
            parse_checksum(&format!("{hex}  composer.phar\n")),
            parse_sha256(hex)
        );
        assert_eq!(parse_checksum(""), None);
        assert_eq!(
            parse_signature(r#"{"sha384":"TWFu"}"#),
            Some(b"Man".to_vec())
        );
        assert_eq!(parse_signature(r#"{"sha384":""}"#), None);
        assert_eq!(parse_signature("not json"), None);
        let v: Version = "2.11.3".parse().unwrap();
        assert_eq!(
            signature_url(v),
            "https://getcomposer.org/download/2.11.3/composer.phar.sig"
        );
        assert_eq!(
            checksum_url(v),
            "https://getcomposer.org/download/2.11.3/composer.phar.sha256sum"
        );
        let found = ComposerProvider
            .identify(&[
                "Composer version 2.11.3 2026-11-20 10:03:51\nPHP version 8.4.28".to_owned(),
            ])
            .unwrap();
        assert_eq!(found.version, v);
        assert!(
            ComposerProvider
                .identify(&["Could not open input file".to_owned()])
                .is_err()
        );
        assert_eq!(
            ComposerProvider.file_name("composer.phar"),
            Some(FileName::Unversioned)
        );
        assert_eq!(ComposerProvider.file_name("composer.zip"), None);
    }

    #[test]
    fn composer_slots() {
        let slot = |text: &str| Tool::Composer.slot_of(text.parse().unwrap());
        assert_eq!(slot("2.11.3"), Slot::line(2));
        assert_eq!(slot("2.2.33"), COMPOSER_LTS);
        assert_eq!(slot("3.0.1"), Slot::line(3));
        assert_eq!(
            Tool::Php.slot_of("8.4.1".parse().unwrap()).to_string(),
            "8.4"
        );
        assert_eq!(Tool::Composer.parse_slot("2"), Ok(Slot::line(2)));
        assert!(Tool::Php.parse_slot("8").is_err());
    }
}
