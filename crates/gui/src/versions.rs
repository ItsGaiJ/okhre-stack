// SPDX-License-Identifier: GPL-3.0-or-later

//! The Versions page in plain Rust: installed slots and what the publishers
//! offer. No Slint types here.

use ochre_core::version::Version;
use ochre_proto::{Available, SlotList, Tool, Warning};

use crate::sites::pool_group;
use crate::view::tool_title;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotView {
    pub tool: Tool,
    pub slot: String,
    /// The active patch; empty when none is.
    pub active: String,
    /// The active patch was put in `bin/` by hand.
    pub manual: bool,
    /// The patch a rollback goes back to; empty when there is none.
    pub previous: String,
    pub used_by: Vec<String>,
    pub warnings: Vec<Warning>,
    /// A newer patch the publisher offers, known after *Check for updates*.
    pub newer: String,
    pub hold: bool,
    /// nginx only: the version that serves every site.
    pub selected: bool,
}

/// One branch the publisher offers, at its newest patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferView {
    pub tool: Tool,
    pub slot: String,
    pub version: String,
    pub verified: bool,
    /// The slot is installed already.
    pub installed: bool,
    /// `active`, `security_only`, `end_of_life`, or empty when unknown.
    pub support: String,
    pub date: String,
}

pub fn slots(list: &SlotList, available: Option<&Available>) -> Vec<SlotView> {
    list.slots
        .iter()
        .map(|info| {
            let active = info.active.clone().unwrap_or_default();
            let manual = info
                .patches
                .iter()
                .any(|patch| patch.version == active && patch.source == "manual");
            SlotView {
                tool: info.tool,
                slot: info.slot.clone(),
                newer: available
                    .and_then(|available| newest_in(available, &info.slot))
                    .filter(|newest| is_newer(newest, &active))
                    .unwrap_or_default(),
                active,
                manual,
                previous: info
                    .previous
                    .as_ref()
                    .map(|previous| previous.version.clone())
                    .unwrap_or_default(),
                used_by: info.used_by.clone(),
                warnings: info.warnings.clone(),
                hold: info.hold,
                selected: info.selected,
            }
        })
        .collect()
}

/// The newest patch of each branch, newest branch first.
pub fn offers(available: &Available, list: &SlotList) -> Vec<OfferView> {
    let mut seen: Vec<&str> = Vec::new();
    let mut offers = Vec::new();
    for version in &available.versions {
        if seen.contains(&version.slot.as_str()) {
            continue;
        }
        seen.push(&version.slot);
        let branch = available
            .branches
            .iter()
            .find(|branch| branch.slot == version.slot);
        offers.push(OfferView {
            tool: available.tool,
            slot: version.slot.clone(),
            version: version.version.clone(),
            verified: version.verified,
            installed: list.slots.iter().any(|slot| slot.slot == version.slot),
            support: branch.map(|b| b.support.clone()).unwrap_or_default(),
            date: branch.and_then(|b| b.date.clone()).unwrap_or_default(),
        });
    }
    offers
}

/// Installed services that do not run because no enabled site needs them:
/// each PHP slot without its pool, and nginx while it has no row.
pub fn idle(php: &[SlotView], nginx: &[SlotView], running: &[&str]) -> Vec<String> {
    let mut idle: Vec<String> = php
        .iter()
        .filter(|row| !running.contains(&pool_group(&row.slot).as_str()))
        .map(|row| tool_title(row.tool, &row.slot))
        .collect();
    if !nginx.is_empty() && !running.contains(&"nginx") {
        idle.push("nginx".to_owned());
    }
    idle
}

/// What *Check for updates* found, as a message code and the newer patches.
pub fn check_outcome(rows: &[SlotView]) -> (&'static str, String) {
    if rows.is_empty() {
        return ("nothing_installed", String::new());
    }
    let newer: Vec<String> = rows
        .iter()
        .filter(|row| !row.newer.is_empty())
        .map(|row| tool_title(row.tool, &row.newer))
        .collect();
    if newer.is_empty() {
        ("up_to_date", String::new())
    } else {
        ("updates_available", newer.join(", "))
    }
}

fn newest_in(available: &Available, slot: &str) -> Option<String> {
    available
        .versions
        .iter()
        .find(|version| version.slot == slot)
        .map(|version| version.version.clone())
}

fn is_newer(candidate: &str, active: &str) -> bool {
    match (candidate.parse::<Version>(), active.parse::<Version>()) {
        (Ok(candidate), Ok(active)) => candidate > active,
        (Ok(_), Err(_)) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ochre_proto::{AvailableVersion, BranchInfo, PatchInfo, PreviousInfo, SlotInfo};

    fn list() -> SlotList {
        SlotList {
            slots: vec![SlotInfo {
                tool: Tool::Php,
                slot: "8.4".to_owned(),
                active: Some("8.4.28".to_owned()),
                previous: Some(PreviousInfo {
                    version: "8.4.27".to_owned(),
                    keep_until: "2026-12-09T00:00:00Z".to_owned(),
                }),
                patches: vec![PatchInfo {
                    version: "8.4.28".to_owned(),
                    folder: "bin/php/8.4.28".to_owned(),
                    source: "manual".to_owned(),
                    verified: false,
                    compiler: None,
                    installed: None,
                }],
                hold: false,
                used_by: vec!["shop".to_owned()],
                selected: false,
                xdebug: None,
                pool: None,
                warnings: Vec::new(),
            }],
            unidentified: Vec::new(),
        }
    }

    fn available() -> Available {
        let version = |version: &str, slot: &str, verified| AvailableVersion {
            version: version.to_owned(),
            slot: slot.to_owned(),
            verified,
            installed: false,
        };
        Available {
            tool: Tool::Php,
            versions: vec![
                version("8.5.1", "8.5", true),
                version("8.4.30", "8.4", true),
                version("8.4.29", "8.4", true),
                version("7.2.34", "7.2", false),
            ],
            branches: vec![BranchInfo {
                slot: "7.2".to_owned(),
                support: "end_of_life".to_owned(),
                date: Some("2020-11-30".to_owned()),
            }],
        }
    }

    #[test]
    fn a_slot_shows_its_patches_and_a_newer_one() {
        let rows = slots(&list(), None);
        assert_eq!(rows[0].active, "8.4.28");
        assert!(rows[0].manual);
        assert_eq!(rows[0].previous, "8.4.27");
        assert_eq!(rows[0].newer, "");
        assert!(!rows[0].selected);
        let mut nginx = list();
        nginx.slots[0].selected = true;
        assert!(slots(&nginx, None)[0].selected);
        assert_eq!(slots(&list(), Some(&available()))[0].newer, "8.4.30");
        assert_eq!(check_outcome(&rows), ("up_to_date", String::new()));
        assert_eq!(
            check_outcome(&slots(&list(), Some(&available()))),
            ("updates_available", "PHP 8.4.30".to_owned())
        );
        assert_eq!(check_outcome(&[]).0, "nothing_installed");
    }

    #[test]
    fn installed_services_without_a_site_are_idle() {
        let php = slots(&list(), None);
        assert_eq!(idle(&php, &[], &[]), ["PHP 8.4"]);
        assert!(idle(&php, &[], &["php84", "nginx"]).is_empty());
        let mut nginx = php.clone();
        nginx[0].tool = Tool::Nginx;
        assert_eq!(idle(&[], &nginx, &[]), ["nginx"]);
        assert!(idle(&[], &nginx, &["nginx"]).is_empty());
    }

    #[test]
    fn offers_are_the_newest_patch_of_each_branch() {
        let offers = offers(&available(), &list());
        let names: Vec<(&str, bool, bool)> = offers
            .iter()
            .map(|o| (o.version.as_str(), o.installed, o.verified))
            .collect();
        assert_eq!(
            names,
            [
                ("8.5.1", false, true),
                ("8.4.30", true, true),
                ("7.2.34", false, false)
            ]
        );
        assert_eq!(offers[2].support, "end_of_life");
    }
}
