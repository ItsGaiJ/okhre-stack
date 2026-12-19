// SPDX-License-Identifier: GPL-3.0-or-later

//! The nightly check of the download sources, run by
//! `.github/workflows/sources.yml`: each tool's version lists are read, and
//! the newest version of each line must resolve to a file on an allowed host,
//! with its checksum or signature, that answers. Only a file's first byte is
//! asked for. Every failure starts with the tool's name.

use std::collections::BTreeSet;

use okhre_core::provider::composer as composer_pages;
use okhre_core::provider::{Artifact, Catalog, Fetched, Support};
use okhre_core::slots::Tool;
use okhre_core::version::Slot;
use okhre_core::xdebug;

use crate::download::{Http, host_allowed};
use crate::installer::provider;

/// Every index is read, the optional ones too: this check is there to see a
/// source move.
async fn catalog(http: &Http, tool: Tool) -> Catalog {
    let provider = provider(tool);
    let mut fetched = Vec::new();
    for index in provider.indexes() {
        let body = http
            .text(index.url)
            .await
            .unwrap_or_else(|err| panic!("{tool}: {err}"));
        fetched.push(Fetched {
            url: index.url.to_owned(),
            body,
        });
    }
    provider
        .list_versions(&fetched)
        .unwrap_or_else(|err| panic!("{tool}: {err}"))
}

/// The catalog lists the newest first.
fn newest_per_line(tool: Tool, catalog: &Catalog) -> Vec<Artifact> {
    let mut lines = BTreeSet::new();
    let newest: Vec<Artifact> = catalog
        .artifacts
        .iter()
        .filter(|artifact| lines.insert(tool.slot_of(artifact.version)))
        .cloned()
        .collect();
    assert!(!newest.is_empty(), "{tool}: no version listed");
    newest
}

async fn answers(http: &Http, what: &str, url: &str) {
    let parsed = reqwest::Url::parse(url).unwrap_or_else(|err| panic!("{what}: {url}: {err}"));
    assert!(host_allowed(&parsed), "{what}: {url}: host not allowed");
    http.answers(url)
        .await
        .unwrap_or_else(|err| panic!("{what}: {err}"));
}

/// A tool whose publisher gives a SHA-256 with every file.
async fn hashed(tool: Tool) {
    let http = Http::new().unwrap();
    let catalog = catalog(&http, tool).await;
    for artifact in newest_per_line(tool, &catalog) {
        let what = format!("{tool} {}", artifact.version);
        assert!(artifact.sha256.is_some(), "{what}: no SHA-256");
        answers(&http, &what, &artifact.url).await;
    }
}

/// php.net publishes no checksum for the lines it has moved to `archives/`.
fn php_supported(catalog: &Catalog, slot: Slot) -> bool {
    matches!(
        catalog.support.get(&slot),
        Some(Support::Active | Support::SecurityOnly { .. })
    )
}

/// `vs17` in `php-8.4.29-nts-Win32-vs17-x64.zip`.
fn php_compiler(file_name: &str) -> Option<&str> {
    file_name.split('-').find(|part| {
        (part.starts_with("vs") || part.starts_with("vc"))
            && part.len() > 2
            && part[2..].chars().all(|c| c.is_ascii_digit())
    })
}

#[tokio::test]
#[ignore = "reads the real servers"]
async fn php() {
    let http = Http::new().unwrap();
    let catalog = catalog(&http, Tool::Php).await;
    for artifact in newest_per_line(Tool::Php, &catalog) {
        let what = format!("php {}", artifact.version);
        if php_supported(&catalog, artifact.version.slot()) {
            assert!(artifact.sha256.is_some(), "{what}: no SHA-256");
        }
        answers(&http, &what, &artifact.url).await;
    }
}

#[tokio::test]
#[ignore = "reads the real servers"]
async fn nginx() {
    hashed(Tool::Nginx).await;
}

#[tokio::test]
#[ignore = "reads the real servers"]
async fn redis() {
    hashed(Tool::Redis).await;
}

#[tokio::test]
#[ignore = "reads the real servers"]
async fn mailpit() {
    hashed(Tool::Mailpit).await;
}

#[tokio::test]
#[ignore = "reads the real servers"]
async fn rustfs() {
    hashed(Tool::Rustfs).await;
}

#[tokio::test]
#[ignore = "reads the real servers"]
async fn mysql() {
    let http = Http::new().unwrap();
    let catalog = catalog(&http, Tool::Mysql).await;
    for artifact in newest_per_line(Tool::Mysql, &catalog) {
        let what = format!("mysql {}", artifact.version);
        assert!(artifact.signed, "{what}: no signature");
        // An older line's newest patch may have moved to `archives/`.
        let url = match (http.answers(&artifact.url).await, &artifact.moved_to) {
            (Ok(()), _) => artifact.url.clone(),
            (Err(_), Some(moved)) => moved.clone(),
            (Err(err), None) => panic!("{what}: {err}"),
        };
        answers(&http, &what, &url).await;
        answers(&http, &what, &format!("{url}.asc")).await;
    }
}

#[tokio::test]
#[ignore = "reads the real servers"]
async fn composer() {
    let http = Http::new().unwrap();
    let catalog = catalog(&http, Tool::Composer).await;
    for artifact in newest_per_line(Tool::Composer, &catalog) {
        let what = format!("composer {}", artifact.version);
        let checksum = composer_pages::checksum_url(artifact.version);
        let text = http
            .text(&checksum)
            .await
            .unwrap_or_else(|err| panic!("{what}: {err}"));
        assert!(
            composer_pages::parse_checksum(&text).is_some(),
            "{what}: {checksum}: no SHA-256"
        );
        answers(
            &http,
            &what,
            &composer_pages::signature_url(artifact.version),
        )
        .await;
        answers(&http, &what, &artifact.url).await;
    }
}

/// As the agent looks for it: the newest release php.net built for a PHP
/// line it still fixes, among the last few releases.
#[tokio::test]
#[ignore = "reads the real servers"]
async fn xdebug() {
    let http = Http::new().unwrap();
    let php = catalog(&http, Tool::Php).await;
    let lines: Vec<(Slot, String)> = newest_per_line(Tool::Php, &php)
        .iter()
        .filter(|artifact| php_supported(&php, artifact.version.slot()))
        .filter_map(|artifact| {
            Some((
                artifact.version.slot(),
                php_compiler(&artifact.file_name)?.to_owned(),
            ))
        })
        .collect();
    assert!(
        !lines.is_empty(),
        "xdebug: no supported PHP line to look for"
    );
    let listing = http
        .text(xdebug::RELEASES)
        .await
        .unwrap_or_else(|err| panic!("xdebug: {err}"));
    let releases = xdebug::releases(&listing);
    assert!(!releases.is_empty(), "xdebug: no release listed");
    for version in releases.into_iter().take(3) {
        let what = format!("xdebug {version}");
        let url = xdebug::release_url(version);
        let folder = http
            .text(&url)
            .await
            .unwrap_or_else(|err| panic!("{what}: {err}"));
        let zip = lines
            .iter()
            .map(|(slot, compiler)| xdebug::zip_name(version, *slot, compiler))
            .find(|name| xdebug::lists(&folder, name));
        if let Some(name) = zip {
            answers(&http, &what, &format!("{url}{name}")).await;
            return;
        }
    }
    panic!("xdebug: none of the newest releases has a zip for PHP {lines:?}");
}

#[test]
fn a_php_zip_names_its_compiler() {
    assert_eq!(
        php_compiler("php-8.4.29-nts-Win32-vs17-x64.zip"),
        Some("vs17")
    );
    assert_eq!(
        php_compiler("php-7.4.33-nts-Win32-vc15-x64.zip"),
        Some("vc15")
    );
    assert_eq!(php_compiler("php-8.4.29-src.zip"), None);
}
