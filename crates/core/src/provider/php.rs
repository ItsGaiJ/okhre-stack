// SPDX-License-Identifier: GPL-3.0-or-later

//! PHP for Windows from php.net: x64, non-thread-safe builds from 7.0 on.

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use super::{
    Artifact, Catalog, Fetched, FileName, Identified, Index, Probe, Provider, ProviderError,
    Support, ZipLayout, parse_sha256,
};
use crate::slots::Tool;
use crate::version::{Slot, Version};

const RELEASES_DIR: &str = "https://downloads.php.net/~windows/releases/";
pub const RELEASES_JSON: &str = "https://downloads.php.net/~windows/releases/releases.json";
pub const SHA256SUM: &str = "https://downloads.php.net/~windows/releases/sha256sum.txt";
pub const ARCHIVES: &str = "https://downloads.php.net/~windows/releases/archives/";
pub const BRANCHES: &str = "https://www.php.net/releases/branches.php";

/// The first PHP with a supported x64 Windows build.
const OLDEST: Slot = Slot { major: 7, minor: 0 };

pub struct PhpProvider;

#[derive(Deserialize)]
struct Branch {
    branch: String,
    state: Option<String>,
    security_support_end: Option<String>,
}

fn invalid(url: &str, detail: impl ToString) -> ProviderError {
    ProviderError::IndexInvalid {
        url: url.to_owned(),
        detail: detail.to_string(),
    }
}

fn body<'a>(index: &'a [Fetched], url: &str) -> Option<&'a str> {
    index
        .iter()
        .find(|fetched| fetched.url == url)
        .map(|fetched| fetched.body.as_str())
}

/// `releases.json`: the newest patch of each branch, nts x64 builds only.
fn parse_releases(text: &str) -> Result<Vec<Artifact>, ProviderError> {
    let json: BTreeMap<String, serde_json::Value> =
        serde_json::from_str(text).map_err(|err| invalid(RELEASES_JSON, err))?;
    let mut artifacts = Vec::new();
    for branch in json.values() {
        let Some(version) = branch.get("version").and_then(|v| v.as_str()) else {
            continue;
        };
        let Ok(version) = version.parse::<Version>() else {
            continue;
        };
        let Some(builds) = branch.as_object() else {
            continue;
        };
        for (build, details) in builds {
            if !(build.starts_with("nts-") && build.ends_with("-x64")) {
                continue;
            }
            let zip = details.get("zip");
            let path = zip.and_then(|z| z.get("path")).and_then(|p| p.as_str());
            let sha = zip.and_then(|z| z.get("sha256")).and_then(|s| s.as_str());
            let (Some(path), Some(sha)) = (path, sha) else {
                return Err(invalid(RELEASES_JSON, format!("{build} has no zip")));
            };
            let sha256 = parse_sha256(sha)
                .ok_or_else(|| invalid(RELEASES_JSON, format!("{path}: bad sha256")))?;
            artifacts.push(Artifact {
                version,
                url: format!("{RELEASES_DIR}{path}"),
                file_name: path.to_owned(),
                sha256: Some(sha256),
                size: None,
                moved_to: None,
                signed: false,
                min_php: None,
            });
        }
    }
    Ok(artifacts)
}

/// `sha256sum.txt`: `<hex> *<file>` per line.
fn parse_sha256sum(text: &str) -> HashMap<String, [u8; 32]> {
    text.lines()
        .filter_map(|line| {
            let (hex, file) = line.trim().split_once(char::is_whitespace)?;
            Some((
                file.trim().trim_start_matches('*').to_owned(),
                parse_sha256(hex)?,
            ))
        })
        .collect()
}

/// The version in `php-8.4.28-nts-Win32-vs17-x64.zip`, if it is an nts x64
/// build (the compiler part's case varies: `VC14`, `vc15`, `vs16`).
fn archive_version(name: &str) -> Option<Version> {
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with("-x64.zip") {
        return None;
    }
    let (version, rest) = lower.strip_prefix("php-")?.split_once("-nts-win32-")?;
    let compiler = rest.strip_suffix("-x64.zip")?;
    if compiler.contains('-') {
        return None;
    }
    version.parse().ok()
}

/// The `archives/` folder listing: every `href` that names an nts x64 zip.
fn parse_archives(text: &str) -> Vec<Artifact> {
    text.split("href=\"")
        .skip(1)
        .filter_map(|rest| {
            let name = &rest[..rest.find('"')?];
            let version = archive_version(name)?;
            Some(Artifact {
                version,
                url: format!("{ARCHIVES}{name}"),
                file_name: name.to_owned(),
                sha256: None,
                size: None,
                moved_to: None,
                signed: false,
                min_php: None,
            })
        })
        .collect()
}

fn date(text: Option<&str>) -> String {
    text.and_then(|text| text.get(..10))
        .unwrap_or_default()
        .to_owned()
}

/// `branches.php`: each branch's state and end of security support.
fn parse_branches(text: &str) -> Result<BTreeMap<Slot, Support>, ProviderError> {
    let branches: Vec<Branch> = serde_json::from_str(text).map_err(|err| invalid(BRANCHES, err))?;
    Ok(branches
        .into_iter()
        .filter_map(|branch| {
            let slot = branch.branch.parse::<Slot>().ok()?;
            let end = date(branch.security_support_end.as_deref());
            let support = match branch.state.as_deref()? {
                "stable" => Support::Active,
                "security" => Support::SecurityOnly { until: end },
                "eol" => Support::EndOfLife { since: end },
                _ => return None,
            };
            Some((slot, support))
        })
        .collect())
}

/// `Visual C++ 2022` → `vs17`, as php.net names its builds.
fn compiler_name(text: &str) -> Option<String> {
    let year = text
        .split(|c: char| !c.is_ascii_digit())
        .find(|part| part.len() == 4)?;
    let name = match year {
        "2015" => "vc14",
        "2017" => "vc15",
        "2019" => "vs16",
        "2022" => "vs17",
        "2026" => "vs18",
        _ => return None,
    };
    Some(name.to_owned())
}

/// The value of a `Name => value` line of `php -i`.
fn info_value<'a>(info: &'a str, name: &str) -> Option<&'a str> {
    info.lines().find_map(|line| {
        let (key, value) = line.split_once("=>")?;
        (key.trim() == name).then(|| value.trim())
    })
}

impl Provider for PhpProvider {
    fn tool(&self) -> Tool {
        Tool::Php
    }

    fn indexes(&self) -> Vec<Index> {
        vec![
            Index {
                url: RELEASES_JSON,
                required: true,
            },
            Index {
                url: SHA256SUM,
                required: true,
            },
            Index {
                url: ARCHIVES,
                required: false,
            },
            Index {
                url: BRANCHES,
                required: false,
            },
        ]
    }

    /// Builds in `releases.json` carry a hash, which `sha256sum.txt` must
    /// confirm; `archives/` adds the older patches, without hashes.
    fn list_versions(&self, index: &[Fetched]) -> Result<Catalog, ProviderError> {
        let releases =
            body(index, RELEASES_JSON).ok_or_else(|| invalid(RELEASES_JSON, "missing"))?;
        let sums = body(index, SHA256SUM).ok_or_else(|| invalid(SHA256SUM, "missing"))?;
        let sums = parse_sha256sum(sums);

        let mut artifacts = parse_releases(releases)?;
        for artifact in &artifacts {
            if sums.get(&artifact.file_name) != artifact.sha256.as_ref() {
                return Err(ProviderError::ChecksumMismatch {
                    file: artifact.file_name.clone(),
                });
            }
        }
        if let Some(listing) = body(index, ARCHIVES) {
            for archived in parse_archives(listing) {
                if !artifacts.iter().any(|a| a.version == archived.version) {
                    artifacts.push(archived);
                }
            }
        }
        artifacts.retain(|artifact| artifact.version.slot() >= OLDEST);
        artifacts.sort_by_key(|a| std::cmp::Reverse(a.version));
        artifacts.dedup_by_key(|artifact| artifact.version);

        let support = match body(index, BRANCHES) {
            Some(text) => parse_branches(text)?,
            None => BTreeMap::new(),
        };
        Ok(Catalog { artifacts, support })
    }

    fn layout(&self) -> ZipLayout {
        ZipLayout::FilesAtTop
    }

    /// `php-8.4.28-nts-Win32-vs17-x64.zip`; a thread-safe build's name
    /// (`php-8.4.28-Win32-…`) is recognised too and refused once identified.
    fn file_name(&self, name: &str) -> Option<FileName> {
        let rest = name.strip_prefix("php-")?.strip_suffix("-x64.zip")?;
        let end = rest.find("-nts-").or_else(|| rest.find("-Win32-"))?;
        rest[..end].parse().ok().map(FileName::Version)
    }

    /// `-n`: no php.ini, so a broken extension line cannot fail the probe.
    fn probes(&self) -> Vec<Probe> {
        vec![
            Probe {
                exe: "php.exe",
                args: vec!["-n", "-v"],
            },
            Probe {
                exe: "php.exe",
                args: vec!["-n", "-i"],
            },
        ]
    }

    fn identify(&self, outputs: &[String]) -> Result<Identified, ProviderError> {
        let not_identified = |detail: &str| ProviderError::NotIdentified {
            detail: detail.to_owned(),
        };
        let banner = outputs.first().map(String::as_str).unwrap_or_default();
        let info = outputs.get(1).map(String::as_str).unwrap_or_default();
        let version = banner
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("PHP "))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|text| text.parse::<Version>().ok())
            .ok_or_else(|| not_identified("php -v printed no version"))?;
        match info_value(info, "Thread Safety") {
            Some("disabled") => {}
            Some(_) => {
                return Err(ProviderError::Unsupported {
                    reason: "thread_safe",
                });
            }
            None => return Err(not_identified("php -i printed no thread safety")),
        }
        if info_value(info, "Architecture") != Some("x64") {
            return Err(ProviderError::Unsupported { reason: "not_x64" });
        }
        Ok(Identified {
            version,
            compiler: info_value(info, "Compiler").and_then(compiler_name),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .join("php")
            .join(name);
        std::fs::read_to_string(path).unwrap()
    }

    fn all_indexes() -> Vec<Fetched> {
        [
            (RELEASES_JSON, "releases.json"),
            (SHA256SUM, "sha256sum.txt"),
            (ARCHIVES, "archives.html"),
            (BRANCHES, "branches.json"),
        ]
        .into_iter()
        .map(|(url, file)| Fetched {
            url: url.to_owned(),
            body: fixture(file),
        })
        .collect()
    }

    fn v(text: &str) -> Version {
        text.parse().unwrap()
    }

    fn slot(text: &str) -> Slot {
        text.parse().unwrap()
    }

    #[test]
    fn releases_are_nts_x64_with_their_hash() {
        let catalog = PhpProvider.list_versions(&all_indexes()).unwrap();
        let latest = catalog.pick(slot("8.4"), None).unwrap();
        assert_eq!(latest.version, v("8.4.28"));
        assert!(latest.file_name.contains("-nts-"));
        assert!(latest.file_name.ends_with("-x64.zip"));
        assert_eq!(latest.url, format!("{RELEASES_DIR}{}", latest.file_name));
        assert!(latest.sha256.is_some());
        assert!(
            catalog.artifacts.iter().all(|a| a
                .file_name
                .to_ascii_lowercase()
                .contains("-nts-win32-")
                && a.file_name.ends_with("-x64.zip"))
        );
    }

    #[test]
    fn archives_add_older_patches_without_a_hash() {
        let catalog = PhpProvider.list_versions(&all_indexes()).unwrap();
        let old = catalog.pick(slot("8.4"), Some(v("8.4.1"))).unwrap();
        assert_eq!(old.sha256, None);
        assert!(old.url.starts_with(ARCHIVES));
        let php72 = catalog.pick(slot("7.2"), None).unwrap();
        assert_eq!(php72.version.slot(), slot("7.2"));
        assert_eq!(php72.sha256, None);
        assert!(catalog.pick(slot("7.0"), None).is_some());
        assert!(catalog.pick(slot("5.6"), None).is_none(), "older than 7.0");
        // Newest first, one entry per version.
        let versions: Vec<Version> = catalog.artifacts.iter().map(|a| a.version).collect();
        assert!(versions.windows(2).all(|w| w[0] > w[1]));
    }

    #[test]
    fn a_hash_the_two_indexes_disagree_on_is_refused() {
        let mut index = all_indexes();
        let releases = fixture("releases.json");
        let catalog = PhpProvider.list_versions(&index).unwrap();
        let hash =
            super::super::sha256_hex(&catalog.pick(slot("8.4"), None).unwrap().sha256.unwrap());
        index[0].body = releases.replace(&hash, &"0".repeat(64));
        assert!(matches!(
            PhpProvider.list_versions(&index),
            Err(ProviderError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn optional_indexes_may_be_missing() {
        let index: Vec<Fetched> = all_indexes().into_iter().take(2).collect();
        let catalog = PhpProvider.list_versions(&index).unwrap();
        assert!(catalog.support.is_empty());
        assert!(catalog.artifacts.iter().all(|a| a.sha256.is_some()));
        assert!(matches!(
            PhpProvider.list_versions(&index[..1]),
            Err(ProviderError::IndexInvalid { .. })
        ));
    }

    #[test]
    fn branches_give_the_support_state() {
        let catalog = PhpProvider.list_versions(&all_indexes()).unwrap();
        assert_eq!(catalog.support.get(&slot("8.4")), Some(&Support::Active));
        assert_eq!(
            catalog.support.get(&slot("8.3")),
            Some(&Support::SecurityOnly {
                until: "2027-12-31".to_owned()
            })
        );
        assert_eq!(
            catalog.support.get(&slot("7.4")),
            Some(&Support::EndOfLife {
                since: "2022-11-28".to_owned()
            })
        );
        assert_eq!(catalog.support.get(&slot("3.0")), None, "no state given");
    }

    #[test]
    fn archive_names_are_read_whatever_the_case() {
        assert_eq!(
            archive_version("php-7.0.33-nts-Win32-VC14-x64.zip"),
            Some(v("7.0.33"))
        );
        assert_eq!(
            archive_version("php-8.4.27-1-nts-Win32-vs17-x64.zip"),
            Some(v("8.4.27-1"))
        );
        for skipped in [
            "php-8.4.0-Win32-vs17-x64.zip",
            "php-8.4.0-nts-Win32-vs17-x86.zip",
            "php-debug-pack-8.4.0-nts-Win32-vs17-x64.zip",
            "php-devel-pack-8.4.0-nts-Win32-vs17-x64.zip",
        ] {
            assert_eq!(archive_version(skipped), None, "{skipped}");
        }
    }

    #[test]
    fn identify_reads_version_and_build() {
        let banner = "PHP 8.4.28 (cli) (built: Nov 18 2026 00:57:45) (NTS Visual C++ 2022 x64)\nCopyright (c) The PHP Group\n";
        let info = "PHP Version => 8.4.28\nCompiler => Visual C++ 2022\nArchitecture => x64\nThread Safety => disabled\n";
        let found = PhpProvider
            .identify(&[banner.to_owned(), info.to_owned()])
            .unwrap();
        assert_eq!(found.version, v("8.4.28"));
        assert_eq!(found.compiler.as_deref(), Some("vs17"));

        let old = "Compiler => MSVC15 (Visual C++ 2017)\nArchitecture => x64\nThread Safety => disabled\n";
        let found = PhpProvider
            .identify(&["PHP 7.2.34 (cli)".to_owned(), old.to_owned()])
            .unwrap();
        assert_eq!(found.compiler.as_deref(), Some("vc15"));

        let ts = info.replace("disabled", "enabled");
        assert_eq!(
            PhpProvider.identify(&[banner.to_owned(), ts]),
            Err(ProviderError::Unsupported {
                reason: "thread_safe"
            })
        );
        let x86 = info.replace("x64", "x86");
        assert_eq!(
            PhpProvider.identify(&[banner.to_owned(), x86]),
            Err(ProviderError::Unsupported { reason: "not_x64" })
        );
        assert!(matches!(
            PhpProvider.identify(&["nope".to_owned(), info.to_owned()]),
            Err(ProviderError::NotIdentified { .. })
        ));
    }

    #[test]
    fn zip_names_give_the_version() {
        let name = |text| PhpProvider.file_name(text);
        assert_eq!(
            name("php-8.4.28-nts-Win32-vs17-x64.zip"),
            Some(FileName::Version("8.4.28".parse().unwrap()))
        );
        assert_eq!(
            name("php-8.4.28-Win32-vs17-x64.zip"),
            Some(FileName::Version("8.4.28".parse().unwrap()))
        );
        assert_eq!(name("php-8.4.28-nts-Win32-vs17-x86.zip"), None);
        assert_eq!(name("php-debug-pack-8.4.28-nts-Win32-vs17-x64.zip"), None);
    }
}
