// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a tool's versions come from and how its zips and binaries look.
//! No network or process code: the agent fetches the indexes and runs the
//! binaries, and hands the results to a [`Provider`].

pub mod composer;
pub mod github;
pub mod mailpit;
pub mod mysql;
pub mod nginx;
pub mod php;
pub mod redis;
pub mod rustfs;

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::slots::Tool;
use crate::version::{Slot, Version};

/// An index as fetched: its URL and its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub url: String,
    pub body: String,
}

/// One downloadable build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    pub version: Version,
    pub url: String,
    pub file_name: String,
    /// None when the publisher gives no checksum (PHP's `archives/`).
    pub sha256: Option<[u8; 32]>,
    pub size: Option<u64>,
    /// Where the publisher moves the file once newer patches are out
    /// (MySQL's `archives/`): tried when `url` answers 404.
    pub moved_to: Option<String>,
    /// MySQL: a detached GPG signature sits next to the file, at its URL
    /// plus `.asc`.
    pub signed: bool,
    /// Composer: the oldest PHP the build runs on, as PHP's version id.
    pub min_php: Option<u32>,
}

impl Artifact {
    /// A build the publisher gives something to check it against.
    pub fn checkable(&self) -> bool {
        self.sha256.is_some() || self.signed
    }
}

/// How long a branch still gets fixes; dates are `YYYY-MM-DD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Support {
    Active,
    SecurityOnly {
        until: String,
    },
    EndOfLife {
        since: String,
    },
    /// An nginx branch that is neither the newest stable nor the newest mainline.
    Unsupported,
    /// A MySQL Innovation line: no patches after the next Innovation release.
    Innovation,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    /// Newest first.
    pub artifacts: Vec<Artifact>,
    /// Empty when the branch list could not be fetched.
    pub support: BTreeMap<Slot, Support>,
}

impl Catalog {
    /// The exact version, or the newest patch of `slot`.
    pub fn pick(&self, slot: Slot, version: Option<Version>) -> Option<&Artifact> {
        self.artifacts.iter().find(|artifact| match version {
            Some(version) => artifact.version == version,
            None => artifact.version.slot() == slot,
        })
    }

    /// [`Catalog::pick`] with the tool's own slots (Composer's `2`).
    pub fn pick_in(&self, tool: Tool, slot: Slot, version: Option<Version>) -> Option<&Artifact> {
        self.artifacts.iter().find(|artifact| match version {
            Some(version) => artifact.version == version && tool.slot_of(version) == slot,
            None => tool.slot_of(artifact.version) == slot,
        })
    }
}

/// Where a zip keeps its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZipLayout {
    /// PHP: `php.exe` at the top of the zip.
    FilesAtTop,
    /// nginx: everything in one folder (`nginx-1.30.8/`), stripped on extraction.
    OneTopFolder,
    /// `OneTopFolder` when every entry is in the same folder, else `FilesAtTop`.
    Detect,
}

impl ZipLayout {
    /// `Detect` settled from the zip's entry names; the others as they are.
    pub fn settle<'a>(self, names: impl IntoIterator<Item = &'a str>) -> ZipLayout {
        if self != ZipLayout::Detect {
            return self;
        }
        let mut top: Option<&str> = None;
        let mut nested = false;
        for name in names {
            let name = name.trim_start_matches("./");
            let (first, rest) = match name.find(['/', '\\']) {
                Some(at) => (&name[..at], &name[at + 1..]),
                None => (name, ""),
            };
            if rest.is_empty() && !name.ends_with(['/', '\\']) {
                return ZipLayout::FilesAtTop;
            }
            match top {
                Some(seen) if seen != first => return ZipLayout::FilesAtTop,
                _ => top = Some(first),
            }
            nested |= !rest.is_empty();
        }
        if nested {
            ZipLayout::OneTopFolder
        } else {
            ZipLayout::FilesAtTop
        }
    }
}

/// What a zip's file name, as its publisher names it, says about the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileName {
    Version(Version),
    /// The publisher's name carries no version (Mailpit's); the binary says.
    Unversioned,
}

/// A command whose output identifies a build: `exe` is relative to the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub exe: &'static str,
    pub args: Vec<&'static str>,
}

/// What a folder holds, read from its binary rather than its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identified {
    pub version: Version,
    /// PHP only: `vs17`, `vc15`, …
    pub compiler: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProviderError {
    /// An index that does not read as expected.
    #[error("index_invalid: {url}: {detail}")]
    IndexInvalid { url: String, detail: String },
    /// Two indexes of the publisher give different hashes for one file.
    #[error("checksum_mismatch: {file}")]
    ChecksumMismatch { file: String },
    /// The folder's binary did not say what it is.
    #[error("binary_not_identified: {detail}")]
    NotIdentified { detail: String },
    /// A build Ochre cannot run, such as thread-safe or 32-bit PHP.
    #[error("php_build_unsupported: {reason}")]
    Unsupported { reason: &'static str },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Index {
    pub url: &'static str,
    pub required: bool,
}

pub trait Provider: Send + Sync {
    fn tool(&self) -> Tool;
    /// What to fetch for [`Provider::list_versions`], which gets the ones
    /// that were fetched; a failed optional index leaves something out of the
    /// catalog, a failed required one fails it.
    fn indexes(&self) -> Vec<Index>;
    fn list_versions(&self, index: &[Fetched]) -> Result<Catalog, ProviderError>;
    /// The slot an install without a version takes: the newest by default.
    fn default_slot(&self, catalog: &Catalog) -> Option<Slot> {
        catalog
            .artifacts
            .first()
            .map(|artifact| artifact.version.slot())
    }
    fn layout(&self) -> ZipLayout;
    /// A zip the user downloaded: whether its name is one this publisher
    /// uses, and the version it names. None: not recognised.
    fn file_name(&self, name: &str) -> Option<FileName>;
    /// Commands to run in an installed folder; their outputs (stdout then
    /// stderr), in the same order, go to [`Provider::identify`].
    fn probes(&self) -> Vec<Probe>;
    fn identify(&self, outputs: &[String]) -> Result<Identified, ProviderError>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("zip_entry_unsafe: {name}")]
pub struct UnsafeEntry {
    pub name: String,
}

/// Where a zip entry goes, relative to the target folder. `Ok(None)` for an
/// entry to skip (the stripped top folder itself). Refuses absolute paths,
/// drive letters, `..`, and anything else that could leave the folder.
pub fn entry_target(name: &str, layout: ZipLayout) -> Result<Option<PathBuf>, UnsafeEntry> {
    let unsafe_entry = || UnsafeEntry {
        name: name.to_owned(),
    };
    let normal = name.replace('\\', "/");
    // `:` also rules out NTFS alternate data streams (`file:stream`).
    if normal.starts_with('/') || normal.contains(':') || normal.contains('\0') {
        return Err(unsafe_entry());
    }
    let mut parts = Vec::new();
    for component in Path::new(&normal).components() {
        match component {
            Component::Normal(part) => parts.push(part),
            Component::CurDir => {}
            _ => return Err(unsafe_entry()),
        }
    }
    let parts = match layout {
        ZipLayout::FilesAtTop => &parts[..],
        ZipLayout::OneTopFolder => parts.get(1..).unwrap_or(&[]),
        ZipLayout::Detect => return Err(unsafe_entry()),
    };
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(parts.iter().collect()))
}

/// The version in the first word of `text` that follows `marker` and starts
/// with digits (an optional `v` before them is skipped): `Ver 8.4.13 for…`.
pub fn version_after(text: &str, marker: &str) -> Option<Version> {
    text.match_indices(marker).find_map(|(at, _)| {
        let rest = text[at + marker.len()..].trim_start();
        let rest = rest.strip_prefix('v').unwrap_or(rest);
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        rest[..end].trim_end_matches('.').parse().ok()
    })
}

/// The body of the index fetched from `url`.
pub fn fetched<'a>(index: &'a [Fetched], url: &str) -> Result<&'a str, ProviderError> {
    index
        .iter()
        .find(|fetched| fetched.url == url)
        .map(|fetched| fetched.body.as_str())
        .ok_or_else(|| ProviderError::IndexInvalid {
            url: url.to_owned(),
            detail: "not fetched".to_owned(),
        })
}

/// `<prefix><version><suffix>`, case as published: `nginx-1.30.8.zip`.
pub fn version_between(name: &str, prefix: &str, suffix: &str) -> Option<Version> {
    name.strip_prefix(prefix)?
        .strip_suffix(suffix)?
        .parse()
        .ok()
}

pub fn parse_sha256(hex: &str) -> Option<[u8; 32]> {
    parse_hex(hex)
}

fn parse_hex<const N: usize>(hex: &str) -> Option<[u8; N]> {
    let hex = hex.trim();
    if hex.len() != N * 2 {
        return None;
    }
    let mut bytes = [0u8; N];
    for (byte, pair) in bytes.iter_mut().zip(hex.as_bytes().chunks(2)) {
        let text = std::str::from_utf8(pair).ok()?;
        *byte = u8::from_str_radix(text, 16).ok()?;
    }
    Some(bytes)
}

/// SHA-256 of a stream, fed chunk by chunk as it is downloaded.
#[derive(Default)]
pub struct Sha256(sha2::Sha256);

impl Sha256 {
    pub fn update(&mut self, chunk: &[u8]) {
        sha2::Digest::update(&mut self.0, chunk);
    }

    pub fn finish(self) -> [u8; 32] {
        sha2::Digest::finalize(self.0).into()
    }
}

/// SHA-384 of a stream: what Composer's `.sig` signs.
#[derive(Default)]
pub struct Sha384(sha2::Sha384);

impl Sha384 {
    pub fn update(&mut self, chunk: &[u8]) {
        sha2::Digest::update(&mut self.0, chunk);
    }

    pub fn finish(self) -> [u8; 48] {
        sha2::Digest::finalize(self.0).into()
    }
}

pub fn sha256_hex(bytes: &[u8; 32]) -> String {
    hex(bytes)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_entries_stay_inside_the_target() {
        let ok = |name, layout| entry_target(name, layout).unwrap();
        assert_eq!(
            ok("ext/php_curl.dll", ZipLayout::FilesAtTop),
            Some(PathBuf::from("ext").join("php_curl.dll"))
        );
        assert_eq!(
            ok("nginx-1.30.8/conf/nginx.conf", ZipLayout::OneTopFolder),
            Some(PathBuf::from("conf").join("nginx.conf"))
        );
        assert_eq!(ok("nginx-1.30.8/", ZipLayout::OneTopFolder), None);
        assert_eq!(
            ok("./php.exe", ZipLayout::FilesAtTop),
            Some(PathBuf::from("php.exe"))
        );
        for bad in [
            "../evil.dll",
            "ext/../../evil.dll",
            "/etc/passwd",
            "\\windows\\evil.dll",
            "C:/evil.dll",
            "C:evil.dll",
            "php.exe:stream",
            "ext\\..\\..\\evil.dll",
        ] {
            assert!(
                entry_target(bad, ZipLayout::FilesAtTop).is_err(),
                "{bad} should be refused"
            );
        }
    }

    #[test]
    fn a_detected_layout_strips_one_shared_folder() {
        let settle = |names: &[&str]| ZipLayout::Detect.settle(names.iter().copied());
        assert_eq!(
            settle(&["redis/", "redis/redis-server.exe", "redis/x/y.dll"]),
            ZipLayout::OneTopFolder
        );
        assert_eq!(settle(&["mailpit.exe", "LICENSE"]), ZipLayout::FilesAtTop);
        assert_eq!(settle(&["a/x.exe", "b/y.exe"]), ZipLayout::FilesAtTop);
        assert_eq!(settle(&["a/x.exe", "README"]), ZipLayout::FilesAtTop);
        assert_eq!(settle(&["only/"]), ZipLayout::FilesAtTop);
        assert_eq!(
            ZipLayout::FilesAtTop.settle(["a/x.exe"]),
            ZipLayout::FilesAtTop
        );
        assert!(entry_target("a/x.exe", ZipLayout::Detect).is_err());
    }

    #[test]
    fn versions_are_read_after_a_marker() {
        let v = |text: &str| text.parse::<Version>().unwrap();
        assert_eq!(
            version_after("mysqld.exe  Ver 8.4.13 for Win64", "Ver "),
            Some(v("8.4.13"))
        );
        assert_eq!(
            version_after("Redis server v=8.12.0 sha=0", "v="),
            Some(v("8.12.0"))
        );
        assert_eq!(
            version_after("mailpit v1.34.1 compiled with go", "mailpit "),
            Some(v("1.34.1"))
        );
        assert_eq!(version_after("Ver x", "Ver "), None);
        assert_eq!(
            version_between("nginx-1.30.8.zip", "nginx-", ".zip"),
            Some(v("1.30.8"))
        );
        assert_eq!(version_between("nginx-1.30.zip", "nginx-", ".zip"), None);
    }

    #[test]
    fn sha256_of_a_stream() {
        let mut hasher = Sha256::default();
        hasher.update(b"ab");
        hasher.update(b"c");
        assert_eq!(
            sha256_hex(&hasher.finish()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn sha256_round_trips_as_hex() {
        let hex = "cdbb85b45f38f282f05764ca08648b5f92db99c75b2fb3848eb4a559f6553b48";
        let bytes = parse_sha256(hex).unwrap();
        assert_eq!(sha256_hex(&bytes), hex);
        assert_eq!(parse_sha256(&hex.to_uppercase()), Some(bytes));
        assert_eq!(parse_sha256("abc"), None);
        assert_eq!(parse_sha256(&"zz".repeat(32)), None);
    }
}
