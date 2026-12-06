// SPDX-License-Identifier: GPL-3.0-or-later

//! Installed versions: one slot per `(tool, major.minor)`, each with its
//! patches, the active one and the previous one kept for rollback. Stored in
//! `run/state.json` under `slots`; these are the pure transitions on it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::time::{parse_rfc3339, rfc3339};
use crate::version::{Slot, Version, VersionError};

/// Composer's long-term support line, the one for PHP older than 7.2.5.
pub const COMPOSER_LTS: Slot = Slot { major: 2, minor: 2 };

/// How long the patch an update replaced stays installed for a rollback.
pub const KEEP_PREVIOUS: Duration = Duration::from_secs(7 * 24 * 3600);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    Php,
    Nginx,
    Mysql,
    Redis,
    Mailpit,
    Rustfs,
    Composer,
}

impl Tool {
    pub const ALL: [Tool; 7] = [
        Tool::Php,
        Tool::Nginx,
        Tool::Mysql,
        Tool::Redis,
        Tool::Mailpit,
        Tool::Rustfs,
        Tool::Composer,
    ];

    /// Also the folder under `bin/`, `etc/` and `data/`.
    pub fn name(self) -> &'static str {
        match self {
            Tool::Php => "php",
            Tool::Nginx => "nginx",
            Tool::Mysql => "mysql",
            Tool::Redis => "redis",
            Tool::Mailpit => "mailpit",
            Tool::Rustfs => "rustfs",
            Tool::Composer => "composer",
        }
    }

    /// Runs on its own switch (`run` in `app.toml`) rather than for projects.
    /// Composer never runs on its own.
    pub fn is_service(self) -> bool {
        !matches!(self, Tool::Php | Tool::Nginx | Tool::Composer)
    }

    /// The slot a version belongs to: its `major.minor`, except Composer's,
    /// whose current line is major-only (`2`) beside the LTS `2.2`.
    pub fn slot_of(self, version: Version) -> Slot {
        let slot = version.slot();
        match self {
            Tool::Composer if slot != COMPOSER_LTS => Slot::line(version.major),
            _ => slot,
        }
    }

    /// A slot as the user or a file writes it: `8.4`, or `2` for Composer.
    pub fn parse_slot(self, text: &str) -> Result<Slot, VersionError> {
        Slot::parse_with_lines(text, self == Tool::Composer)
    }

    /// One slot runs at a time, like nginx; every MySQL and Redis slot can run.
    pub fn single(self) -> bool {
        matches!(self, Tool::Nginx | Tool::Mailpit | Tool::Rustfs)
    }
}

impl fmt::Display for Tool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Tool {
    type Err = VersionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Tool::ALL
            .into_iter()
            .find(|tool| tool.name() == s)
            .ok_or_else(|| {
                VersionError::new(s, "php, nginx, mysql, redis, mailpit, rustfs or composer")
            })
    }
}

/// `php 8.4`: the key of a slot in `state.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SlotKey {
    pub tool: Tool,
    pub slot: Slot,
}

impl fmt::Display for SlotKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.tool, self.slot)
    }
}

impl FromStr for SlotKey {
    type Err = VersionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (tool, slot) = s
            .split_once(' ')
            .ok_or_else(|| VersionError::new(s, "<tool> <major.minor>, e.g. php 8.4"))?;
        let tool: Tool = tool.parse()?;
        Ok(SlotKey {
            tool,
            slot: tool.parse_slot(slot)?,
        })
    }
}

impl Serialize for SlotKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for SlotKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Placed under `bin/` by the user: never deleted automatically.
    Manual,
    Download,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Patch {
    pub source: Source,
    /// Folder name under `bin/<tool>/` when it is not the version itself
    /// (possible for a manual patch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// False for a download that had no published checksum.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<String>,
    /// The PHP build's compiler (`vs17`); PECL DLLs must match it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compiler: Option<String>,
    /// Composer: the oldest PHP it runs on, as PHP's version id (70205 for
    /// 7.2.5), from the publisher's versions list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_php: Option<u32>,
}

fn yes() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

impl Patch {
    pub fn manual(folder: &str, version: Version) -> Self {
        Patch {
            source: Source::Manual,
            folder: (folder != version.to_string()).then(|| folder.to_owned()),
            sha256: None,
            verified: true,
            installed: None,
            compiler: None,
            min_php: None,
        }
    }

    pub fn folder_name(&self, version: Version) -> String {
        self.folder.clone().unwrap_or_else(|| version.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Previous {
    pub version: Version,
    pub keep_until: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<Version>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Previous>,
    #[serde(default)]
    pub patches: BTreeMap<Version, Patch>,
    /// Downloaded patches that failed an update's health check: kept for
    /// inspection, deleted at the next agent start.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub discard: BTreeSet<Version>,
    /// PHP only: the folder under `bin/pecl/xdebug/` while Xdebug is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xdebug: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SlotError {
    #[error("version_already_installed: {key} {version}")]
    VersionAlreadyInstalled { key: SlotKey, version: Version },
    #[error("slot_not_found: {key}")]
    SlotNotFound { key: SlotKey },
    #[error("version_not_found: {key} {version}")]
    VersionNotFound { key: SlotKey, version: Version },
    #[error("no_previous_version: {key}")]
    NoPreviousVersion { key: SlotKey },
}

/// A folder to delete under `bin/<tool>/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doomed {
    pub key: SlotKey,
    pub version: Version,
    pub folder: String,
}

/// What `remove` did: downloaded folders to delete, manual ones it left.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removed {
    pub delete: Vec<Doomed>,
    pub kept: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Slots(pub BTreeMap<SlotKey, SlotRecord>);

impl Slots {
    pub fn get(&self, key: SlotKey) -> Option<&SlotRecord> {
        self.0.get(&key)
    }

    fn record(&mut self, key: SlotKey) -> Result<&mut SlotRecord, SlotError> {
        self.0.get_mut(&key).ok_or(SlotError::SlotNotFound { key })
    }

    /// Turns Xdebug on (its folder under `bin/pecl/xdebug/`) or off.
    pub fn set_xdebug(&mut self, key: SlotKey, folder: Option<String>) -> Result<(), SlotError> {
        self.record(key)?.xdebug = folder;
        Ok(())
    }

    /// The active patch's folder name, if the slot has one.
    pub fn active_folder(&self, key: SlotKey) -> Option<String> {
        let record = self.0.get(&key)?;
        let version = record.active?;
        Some(record.patches.get(&version)?.folder_name(version))
    }

    pub fn installed(&self, tool: Tool) -> impl Iterator<Item = (SlotKey, &SlotRecord)> {
        self.0
            .iter()
            .filter(move |(key, record)| key.tool == tool && record.active.is_some())
            .map(|(key, record)| (*key, record))
    }

    pub fn knows_folder(&self, tool: Tool, folder: &str) -> bool {
        self.0.iter().any(|(key, record)| {
            key.tool == tool
                && (record
                    .patches
                    .iter()
                    .any(|(version, patch)| patch.folder_name(*version) == folder)
                    || record.discard.iter().any(|v| v.to_string() == folder))
        })
    }

    /// Adds a patch. The first patch of a slot becomes its active one.
    pub fn register(
        &mut self,
        tool: Tool,
        version: Version,
        patch: Patch,
    ) -> Result<SlotKey, SlotError> {
        let key = SlotKey {
            tool,
            slot: tool.slot_of(version),
        };
        let record = self.0.entry(key).or_default();
        if record.patches.contains_key(&version) {
            return Err(SlotError::VersionAlreadyInstalled { key, version });
        }
        record.patches.insert(version, patch);
        record.active.get_or_insert(version);
        Ok(key)
    }

    /// Makes `version` active; the patch it replaces becomes `previous`.
    /// Returns the replaced patch.
    pub fn activate(
        &mut self,
        key: SlotKey,
        version: Version,
        now: SystemTime,
    ) -> Result<Option<Version>, SlotError> {
        let record = self.record(key)?;
        if !record.patches.contains_key(&version) {
            return Err(SlotError::VersionNotFound { key, version });
        }
        let replaced = record.active.replace(version);
        if let Some(old) = replaced.filter(|old| *old != version) {
            record.previous = Some(Previous {
                version: old,
                keep_until: rfc3339(now + KEEP_PREVIOUS),
            });
        }
        Ok(replaced)
    }

    /// Makes `previous` active again; the patch it replaces becomes `previous`.
    pub fn rollback(&mut self, key: SlotKey, now: SystemTime) -> Result<Version, SlotError> {
        let record = self.record(key)?;
        let previous = record
            .previous
            .take()
            .ok_or(SlotError::NoPreviousVersion { key })?;
        if let Some(old) = record.active.replace(previous.version) {
            record.previous = Some(Previous {
                version: old,
                keep_until: rfc3339(now + KEEP_PREVIOUS),
            });
        }
        Ok(previous.version)
    }

    /// Undoes a failed update: `before` is the record as it was, and the
    /// patch the update installed is kept on disk until the next start.
    pub fn restore_after_failed_update(
        &mut self,
        key: SlotKey,
        before: SlotRecord,
        failed: Version,
    ) {
        let installed_by_update = !before.patches.contains_key(&failed);
        let mut record = before;
        if installed_by_update {
            record.discard.insert(failed);
        }
        self.0.insert(key, record);
    }

    /// Unregisters what can go at agent start: `previous` patches past their
    /// date and discarded ones. Downloaded folders are returned for deletion;
    /// a manual patch is only unregistered as `previous`, never deleted.
    pub fn cleanup(&mut self, now: SystemTime) -> Vec<Doomed> {
        let mut doomed = Vec::new();
        for (key, record) in &mut self.0 {
            // Discarded patches were never registered; downloads always sit
            // in a folder named after their version.
            for version in std::mem::take(&mut record.discard) {
                doomed.push(Doomed {
                    key: *key,
                    version,
                    folder: version.to_string(),
                });
            }
            let Some(previous) = record.previous.take_if(|previous| {
                parse_rfc3339(&previous.keep_until).is_none_or(|until| until <= now)
            }) else {
                continue;
            };
            let version = previous.version;
            if record.active != Some(version)
                && let Some(patch) = record.patches.get(&version)
                && patch.source == Source::Download
            {
                doomed.push(Doomed {
                    key: *key,
                    version,
                    folder: patch.folder_name(version),
                });
                record.patches.remove(&version);
            }
        }
        doomed
    }

    /// Unregisters the patches of `tool` whose folder is gone from `bin/`. A
    /// slot whose active patch is gone falls back to its newest patch left,
    /// and a slot with none left is unregistered.
    pub fn forget_missing(
        &mut self,
        tool: Tool,
        exists: impl Fn(&str) -> bool,
    ) -> Vec<(SlotKey, Version)> {
        let mut gone = Vec::new();
        for (key, record) in self.0.iter_mut().filter(|(key, _)| key.tool == tool) {
            record.patches.retain(|version, patch| {
                let keep = exists(&patch.folder_name(*version));
                if !keep {
                    gone.push((*key, *version));
                }
                keep
            });
            record
                .discard
                .retain(|version| exists(&version.to_string()));
            if record
                .active
                .is_some_and(|version| !record.patches.contains_key(&version))
            {
                record.active = record.patches.keys().next_back().copied();
            }
            if record.previous.as_ref().is_some_and(|previous| {
                Some(previous.version) == record.active
                    || !record.patches.contains_key(&previous.version)
            }) {
                record.previous = None;
            }
        }
        self.0
            .retain(|_, record| !record.patches.is_empty() || !record.discard.is_empty());
        gone
    }

    /// Unregisters the slot. Downloaded folders, discarded ones included, are
    /// returned for deletion, manual ones as kept, since the user put them there.
    pub fn remove(&mut self, key: SlotKey) -> Result<Removed, SlotError> {
        let record = self.0.remove(&key).ok_or(SlotError::SlotNotFound { key })?;
        let mut removed = Removed::default();
        // Left on disk, a rescan would register it as manual.
        for version in record.discard {
            removed.delete.push(Doomed {
                key,
                version,
                folder: version.to_string(),
            });
        }
        for (version, patch) in record.patches {
            let folder = patch.folder_name(version);
            match patch.source {
                Source::Download => removed.delete.push(Doomed {
                    key,
                    version,
                    folder,
                }),
                Source::Manual => removed.kept.push(folder),
            }
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        text.parse().unwrap()
    }

    fn php84() -> SlotKey {
        "php 8.4".parse().unwrap()
    }

    fn download() -> Patch {
        Patch {
            source: Source::Download,
            folder: None,
            sha256: Some("ab".repeat(32)),
            verified: true,
            installed: Some("2026-12-01T10:00:00.000Z".to_owned()),
            compiler: Some("vs17".to_owned()),
            min_php: None,
        }
    }

    fn at(text: &str) -> SystemTime {
        parse_rfc3339(text).unwrap()
    }

    #[test]
    fn keys_and_records_read_like_the_spec() {
        let mut slots = Slots::default();
        slots
            .register(Tool::Php, v("8.4.28"), Patch::manual("8.4.28", v("8.4.28")))
            .unwrap();
        let json = serde_json::to_value(&slots).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"php 8.4": {"active": "8.4.28", "patches": {"8.4.28": {"source": "manual"}}}})
        );
        let back: Slots = serde_json::from_value(json).unwrap();
        assert_eq!(back, slots);
        assert!("php8.4".parse::<SlotKey>().is_err());
        assert!("perl 5.40".parse::<SlotKey>().is_err());
    }

    #[test]
    fn first_patch_becomes_active_and_duplicates_are_refused() {
        let mut slots = Slots::default();
        let key = slots.register(Tool::Php, v("8.4.28"), download()).unwrap();
        slots.register(Tool::Php, v("8.4.29"), download()).unwrap();
        assert_eq!(slots.get(key).unwrap().active, Some(v("8.4.28")));
        assert_eq!(
            slots.register(Tool::Php, v("8.4.29"), download()),
            Err(SlotError::VersionAlreadyInstalled {
                key,
                version: v("8.4.29")
            })
        );
    }

    #[test]
    fn update_keeps_the_old_patch_for_a_week_then_cleans_it() {
        let mut slots = Slots::default();
        let key = slots.register(Tool::Php, v("8.4.28"), download()).unwrap();
        slots.register(Tool::Php, v("8.4.29"), download()).unwrap();
        let now = at("2026-12-01T10:00:00Z");
        assert_eq!(slots.activate(key, v("8.4.29"), now), Ok(Some(v("8.4.28"))));
        let record = slots.get(key).unwrap();
        assert_eq!(record.active, Some(v("8.4.29")));
        let previous = record.previous.clone().unwrap();
        assert_eq!(previous.version, v("8.4.28"));
        assert_eq!(previous.keep_until, "2026-12-08T10:00:00.000Z");

        assert!(slots.cleanup(at("2026-12-05T00:00:00Z")).is_empty());
        let doomed = slots.cleanup(at("2026-12-08T10:00:01Z"));
        assert_eq!(doomed.len(), 1);
        assert_eq!(doomed[0].folder, "8.4.28");
        let record = slots.get(key).unwrap();
        assert_eq!(record.previous, None);
        assert!(!record.patches.contains_key(&v("8.4.28")));
    }

    #[test]
    fn rollback_swaps_active_and_previous() {
        let mut slots = Slots::default();
        let key = slots.register(Tool::Php, v("8.4.28"), download()).unwrap();
        slots.register(Tool::Php, v("8.4.29"), download()).unwrap();
        let now = at("2026-12-01T10:00:00Z");
        slots.activate(key, v("8.4.29"), now).unwrap();
        assert_eq!(slots.rollback(key, now), Ok(v("8.4.28")));
        let record = slots.get(key).unwrap();
        assert_eq!(record.active, Some(v("8.4.28")));
        assert_eq!(record.previous.as_ref().unwrap().version, v("8.4.29"));
        assert_eq!(slots.rollback(key, now), Ok(v("8.4.29")));

        let fresh = slots.register(Tool::Php, v("8.3.30"), download()).unwrap();
        assert_eq!(
            slots.rollback(fresh, now),
            Err(SlotError::NoPreviousVersion { key: fresh })
        );
    }

    #[test]
    fn a_failed_update_restores_the_slot_and_discards_the_new_patch_later() {
        let mut slots = Slots::default();
        let key = slots.register(Tool::Php, v("8.4.28"), download()).unwrap();
        let before = slots.get(key).unwrap().clone();
        slots.register(Tool::Php, v("8.4.29"), download()).unwrap();
        slots
            .activate(key, v("8.4.29"), at("2026-12-01T10:00:00Z"))
            .unwrap();

        slots.restore_after_failed_update(key, before, v("8.4.29"));
        let record = slots.get(key).unwrap();
        assert_eq!(record.active, Some(v("8.4.28")));
        assert_eq!(record.previous, None);
        assert!(record.discard.contains(&v("8.4.29")));
        // Known, so a rescan does not register it as manual meanwhile.
        assert!(slots.knows_folder(Tool::Php, "8.4.29"));

        let doomed = slots.cleanup(at("2026-12-01T11:00:00Z"));
        assert_eq!(doomed.len(), 1);
        assert_eq!(doomed[0].folder, "8.4.29");
        assert!(slots.get(key).unwrap().discard.is_empty());
        assert!(!slots.knows_folder(Tool::Php, "8.4.29"));
    }

    #[test]
    fn removing_a_slot_also_deletes_a_failed_update() {
        let mut slots = Slots::default();
        let key = slots.register(Tool::Php, v("8.4.27"), download()).unwrap();
        let before = slots.get(key).unwrap().clone();
        slots.register(Tool::Php, v("8.4.28"), download()).unwrap();
        slots.restore_after_failed_update(key, before, v("8.4.28"));

        let removed = slots.remove(key).unwrap();
        let mut folders: Vec<&str> = removed.delete.iter().map(|d| d.folder.as_str()).collect();
        folders.sort_unstable();
        assert_eq!(folders, ["8.4.27", "8.4.28"]);
        assert!(removed.kept.is_empty());
    }

    #[test]
    fn manual_patches_are_never_deleted() {
        let mut slots = Slots::default();
        let key = slots
            .register(Tool::Php, v("8.4.28"), Patch::manual("my-php", v("8.4.28")))
            .unwrap();
        slots.register(Tool::Php, v("8.4.29"), download()).unwrap();
        slots
            .activate(key, v("8.4.29"), at("2026-12-01T10:00:00Z"))
            .unwrap();
        assert!(slots.cleanup(at("2027-01-01T00:00:00Z")).is_empty());
        assert!(slots.get(key).unwrap().patches.contains_key(&v("8.4.28")));
        assert!(slots.knows_folder(Tool::Php, "my-php"));

        let removed = slots.remove(key).unwrap();
        assert_eq!(removed.kept, vec!["my-php".to_owned()]);
        assert_eq!(removed.delete.len(), 1);
        assert_eq!(removed.delete[0].folder, "8.4.29");
        assert_eq!(slots.remove(key), Err(SlotError::SlotNotFound { key }));
    }

    #[test]
    fn folders_deleted_by_hand_are_forgotten() {
        let mut slots = Slots::default();
        let key = slots.register(Tool::Php, v("8.4.28"), download()).unwrap();
        slots.register(Tool::Php, v("8.4.29"), download()).unwrap();
        slots
            .activate(key, v("8.4.29"), at("2026-12-01T10:00:00Z"))
            .unwrap();
        let other = slots.register(Tool::Php, v("8.3.30"), download()).unwrap();

        let gone = slots.forget_missing(Tool::Php, |folder| folder == "8.4.28");
        assert_eq!(gone, vec![(other, v("8.3.30")), (key, v("8.4.29"))]);
        let record = slots.get(key).unwrap();
        assert_eq!(record.active, Some(v("8.4.28")));
        assert_eq!(record.previous, None);
        assert!(slots.get(other).is_none());
        assert!(slots.forget_missing(Tool::Php, |_| true).is_empty());
    }

    #[test]
    fn active_folder_follows_the_patch() {
        let mut slots = Slots::default();
        assert_eq!(slots.active_folder(php84()), None);
        slots
            .register(Tool::Php, v("8.4.28"), Patch::manual("custom", v("8.4.28")))
            .unwrap();
        assert_eq!(slots.active_folder(php84()), Some("custom".to_owned()));
        assert_eq!(slots.installed(Tool::Php).count(), 1);
        assert_eq!(slots.installed(Tool::Nginx).count(), 0);
    }
}
