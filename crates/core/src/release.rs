// SPDX-License-Identifier: GPL-3.0-or-later

//! Okhre's own releases on GitHub, read only when the user asks.

use serde::Deserialize;

use crate::provider::ProviderError;
use crate::version::Version;

/// The newest published release: GitHub never gives a draft or a
/// pre-release here, and answers 404 while there is none.
pub const LATEST_URL: &str = "https://api.github.com/repos/ItsGaiJ/okhre-stack/releases/latest";

const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");

#[derive(Deserialize)]
struct Release {
    tag_name: String,
}

/// The version a `/releases/latest` answer names by its tag, `X.Y.Z`.
pub fn latest(text: &str) -> Result<Version, ProviderError> {
    let invalid = |detail: String| ProviderError::IndexInvalid {
        url: LATEST_URL.to_owned(),
        detail,
    };
    let release: Release = serde_json::from_str(text).map_err(|err| invalid(err.to_string()))?;
    release
        .tag_name
        .parse()
        .map_err(|err: crate::version::VersionError| invalid(err.to_string()))
}

/// The repository's own page for `version`, never an address from GitHub's
/// answer.
pub fn page(version: Version) -> String {
    format!("{RELEASES}/tag/{version}")
}

/// Whether `latest` is newer than `current`; false when either is not a
/// version.
pub fn newer(current: &str, latest: &str) -> bool {
    match (current.parse::<Version>(), latest.parse::<Version>()) {
        (Ok(current), Ok(latest)) => latest > current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of GitHub's answer, cut down; `html_url` points elsewhere
    /// on purpose.
    const ANSWER: &str = r#"{
        "url": "https://api.github.com/repos/ItsGaiJ/okhre-stack/releases/1",
        "html_url": "https://example.com/not-the-repository",
        "tag_name": "0.9.1",
        "name": "Okhre Stack 0.9.1",
        "draft": false,
        "prerelease": false,
        "assets": [{"name": "okhre-stack-0.9.1-setup.exe"}]
    }"#;

    #[test]
    fn the_answer_reads_as_its_tag() {
        let version = latest(ANSWER).unwrap();
        assert_eq!(version.to_string(), "0.9.1");
        assert_eq!(
            page(version),
            "https://github.com/ItsGaiJ/okhre-stack/releases/tag/0.9.1"
        );
    }

    #[test]
    fn older_equal_and_newer_versions_compare() {
        assert!(newer("0.9.0", "0.9.1"));
        assert!(newer("0.0.3", "0.9.1"));
        assert!(!newer("0.9.1", "0.9.1"));
        assert!(!newer("1.0.0", "0.9.1"));
        assert!(!newer("0.9.0", "nightly"));
    }

    #[test]
    fn a_tag_that_is_not_a_version_or_a_broken_answer_is_an_error() {
        assert!(latest(r#"{"tag_name": "v0.9.1"}"#).is_err());
        assert!(latest(r#"{"message": "Not Found"}"#).is_err());
        assert!(latest("<html>").is_err());
    }

    #[test]
    fn both_addresses_name_the_workspace_repository() {
        let repository = env!("CARGO_PKG_REPOSITORY");
        let path = repository.strip_prefix("https://github.com/").unwrap();
        assert_eq!(
            LATEST_URL,
            format!("https://api.github.com/repos/{path}/releases/latest")
        );
        assert!(RELEASES.starts_with(repository));
    }
}
