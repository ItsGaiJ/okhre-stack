// SPDX-License-Identifier: GPL-3.0-or-later

//! A GitHub releases page (`/repos/<owner>/<repo>/releases`), read for one
//! zip per release and the SHA-256 digest GitHub publishes for it.

use serde::Deserialize;

use super::{Artifact, ProviderError, parse_sha256};
use crate::version::Version;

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

/// One artifact per published release whose tag `asset` reads as a version
/// and the name of its zip, newest first. Drafts and pre-releases are left
/// out, and so is a release without that zip or without its digest, since
/// it cannot be verified.
pub fn releases(
    url: &str,
    text: &str,
    asset: impl Fn(&str) -> Option<(Version, String)>,
) -> Result<Vec<Artifact>, ProviderError> {
    let invalid = |detail: String| ProviderError::IndexInvalid {
        url: url.to_owned(),
        detail,
    };
    let releases: Vec<Release> =
        serde_json::from_str(text).map_err(|err| invalid(err.to_string()))?;
    let mut artifacts = Vec::new();
    for release in releases {
        if release.draft || release.prerelease {
            continue;
        }
        let Some((version, file_name)) = asset(&release.tag_name) else {
            continue;
        };
        let Some(found) = release.assets.iter().find(|a| a.name == file_name) else {
            continue;
        };
        let Some(digest) = found.digest.as_deref() else {
            continue;
        };
        let sha256 = digest
            .strip_prefix("sha256:")
            .and_then(parse_sha256)
            .ok_or_else(|| invalid(format!("{file_name}: bad digest")))?;
        artifacts.push(Artifact {
            version,
            url: found.browser_download_url.clone(),
            file_name,
            sha256: Some(sha256),
            size: found.size,
            moved_to: None,
            signed: false,
            min_php: None,
        });
    }
    artifacts.sort_by_key(|artifact| std::cmp::Reverse(artifact.version));
    artifacts.dedup_by_key(|artifact| artifact.version);
    Ok(artifacts)
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://api.github.com/repos/o/r/releases?per_page=100";

    fn asset(tag: &str) -> Option<(Version, String)> {
        let version: Version = tag.strip_prefix('v')?.parse().ok()?;
        Some((version, format!("tool-{version}.zip")))
    }

    #[test]
    fn only_published_releases_with_a_digest_count() {
        let digest = format!("sha256:{}", "ab".repeat(32));
        let text = serde_json::json!([
            {"tag_name": "v1.2.0", "assets": [
                {"name": "tool-1.2.0.zip", "digest": digest, "size": 5,
                 "browser_download_url": "https://github.com/o/r/1.2.0.zip"},
                {"name": "other.zip", "digest": digest, "size": 5,
                 "browser_download_url": "https://github.com/o/r/other.zip"}]},
            {"tag_name": "v1.3.0", "prerelease": true, "assets": [
                {"name": "tool-1.3.0.zip", "digest": digest, "size": 5,
                 "browser_download_url": "https://github.com/o/r/1.3.0.zip"}]},
            {"tag_name": "v1.1.0", "assets": [
                {"name": "tool-1.1.0.zip", "digest": null, "size": 5,
                 "browser_download_url": "https://github.com/o/r/1.1.0.zip"}]},
            {"tag_name": "nightly", "assets": []},
            {"tag_name": "v1.2.1", "draft": true, "assets": []}
        ])
        .to_string();
        let found = releases(URL, &text, asset).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].version, "1.2.0".parse().unwrap());
        assert_eq!(found[0].url, "https://github.com/o/r/1.2.0.zip");
        assert_eq!(found[0].sha256, Some([0xab; 32]));
        assert!(found[0].checkable());
    }

    #[test]
    fn a_bad_digest_or_page_is_refused() {
        let text = r#"[{"tag_name": "v1.0.0", "assets": [{"name": "tool-1.0.0.zip",
            "digest": "sha256:zz", "browser_download_url": "https://x"}]}]"#;
        assert!(releases(URL, text, asset).is_err());
        assert!(matches!(
            releases(URL, "{\"message\": \"API rate limit exceeded\"}", asset),
            Err(ProviderError::IndexInvalid { .. })
        ));
    }
}
