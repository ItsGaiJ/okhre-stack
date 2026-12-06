// SPDX-License-Identifier: GPL-3.0-or-later

//! The Versions page in plain Rust: installed slots and what the publishers
//! offer. No Slint types here.

use ochre_core::version::Version;
use ochre_proto::{Available, PoolSettings, ServiceState, SlotList, Tool, Warning};

use crate::sites::pool_group;
use crate::state::{GroupView, Tone};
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
    /// PHP only.
    pub pool: Option<PoolSettings>,
    /// PHP only: the Xdebug version while it is on, else empty.
    pub xdebug: String,
}

/// An installed service that does not run: no enabled site needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdleView {
    pub title: String,
    pub tool: Tool,
    pub slot: String,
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
                pool: info.pool,
                xdebug: info.xdebug.clone().unwrap_or_default(),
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
pub fn idle(php: &[SlotView], nginx: &[SlotView], running: &[&str]) -> Vec<IdleView> {
    let mut idle: Vec<IdleView> = php
        .iter()
        .filter(|row| !running.contains(&pool_group(&row.slot).as_str()))
        .map(|row| IdleView {
            title: tool_title(row.tool, &row.slot),
            tool: row.tool,
            slot: row.slot.clone(),
        })
        .collect();
    if !nginx.is_empty() && !running.contains(&"nginx") {
        idle.push(IdleView {
            title: "nginx".to_owned(),
            tool: Tool::Nginx,
            slot: String::new(),
        });
    }
    idle
}

/// The PHP pools that are stopped and that no site or *Keep running* asks
/// for: they show as idle, not as a pool that is off.
pub fn unneeded_pools(php: &[SlotView], groups: &[GroupView]) -> Vec<String> {
    php.iter()
        .filter(|row| row.used_by.is_empty() && !row.pool.is_some_and(|pool| pool.run))
        .map(|row| pool_group(&row.slot))
        .filter(|name| {
            groups
                .iter()
                .find(|group| &group.name == name)
                .is_none_or(|group| {
                    group
                        .members
                        .iter()
                        .all(|member| member.state == ServiceState::Stopped)
                })
        })
        .collect()
}

/// A PHP pool runs its fewest processes and starts more under load: its
/// stopped extra members are no warning.
pub fn calm_pools(php: &[SlotView], groups: &mut [GroupView]) {
    for group in groups.iter_mut().filter(|group| group.tone == Tone::Warn) {
        let min = php
            .iter()
            .find(|row| pool_group(&row.slot) == group.name)
            .and_then(|row| row.pool)
            .map(|pool| usize::from(pool.min));
        let quiet = group
            .members
            .iter()
            .all(|member| matches!(member.tone, Tone::Ok | Tone::Off));
        if quiet && min.is_some_and(|min| group.running >= min) {
            group.tone = Tone::Ok;
        }
    }
}

/// The data folder a tool keeps for a slot, relative to the root, and the
/// name the user types to delete it (as `ochre <tool> remove --delete-data`
/// asks); None for PHP and nginx.
pub fn data_folder(tool: Tool, slot: &str) -> Option<(String, String)> {
    let name = crate::view::tool_name(tool);
    match tool {
        Tool::Php | Tool::Nginx => None,
        Tool::Mailpit | Tool::Rustfs => Some((format!(r"data\{name}"), name.to_owned())),
        Tool::Mysql | Tool::Redis => Some((format!(r"data\{name}\{slot}"), slot.to_owned())),
    }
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

/// A PHP version's processes as typed: at least one, the most no fewer
/// than the least, and the idle time in seconds.
pub fn pool_numbers(min: &str, max: &str, idle: &str) -> Option<(u8, u8, u32)> {
    let min: u8 = min.trim().parse().ok()?;
    let max: u8 = max.trim().parse().ok()?;
    let idle: u32 = idle.trim().parse().ok()?;
    (min >= 1 && max >= min).then_some((min, max, idle))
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
        let titles = |idle: Vec<IdleView>| -> Vec<String> {
            idle.into_iter().map(|row| row.title).collect()
        };
        assert_eq!(titles(idle(&php, &[], &[])), ["PHP 8.4"]);
        assert_eq!(idle(&php, &[], &[])[0].slot, "8.4");
        assert!(idle(&php, &[], &["php84", "nginx"]).is_empty());
        let mut nginx = php.clone();
        nginx[0].tool = Tool::Nginx;
        assert_eq!(titles(idle(&[], &nginx, &[])), ["nginx"]);
        assert!(idle(&[], &nginx, &["nginx"]).is_empty());
    }

    fn pool(states: &[ServiceState]) -> Vec<GroupView> {
        let mut services = crate::state::State::default();
        services.replace_all(
            states
                .iter()
                .enumerate()
                .map(|(at, state)| ochre_proto::ServiceStatus {
                    service: format!("php84-{}", at + 1),
                    group: Some("php84".to_owned()),
                    state: *state,
                    pid: None,
                    port: 15841,
                    restarts: 0,
                    since: "2026-12-04T12:00:00Z".to_owned(),
                    error: None,
                    warnings: Vec::new(),
                    used_by: Vec::new(),
                    busy: false,
                    queued: 0,
                    run: false,
                    second_port: None,
                    exit_code: None,
                    project: None,
                })
                .collect(),
        );
        services.groups()
    }

    #[test]
    fn a_pool_at_its_fewest_processes_is_calm() {
        let mut php = slots(&list(), None);
        let settings = |min| PoolSettings {
            min,
            max: 4,
            idle: 300,
            run: true,
        };
        let tone = |php: &[SlotView]| {
            let mut groups = pool(&[ServiceState::Running, ServiceState::Stopped]);
            calm_pools(php, &mut groups);
            groups[0].tone
        };
        assert_eq!(tone(&php), Tone::Warn);
        php[0].pool = Some(settings(1));
        assert_eq!(tone(&php), Tone::Ok);
        php[0].pool = Some(settings(2));
        assert_eq!(tone(&php), Tone::Warn);
    }

    #[test]
    fn a_stopped_pool_nothing_asks_for_is_idle() {
        let groups = |state: ServiceState| pool(&[state]);
        let mut php = slots(&list(), None);
        php[0].used_by.clear();
        assert_eq!(
            unneeded_pools(&php, &groups(ServiceState::Stopped)),
            ["php84"]
        );
        assert_eq!(unneeded_pools(&php, &[]), ["php84"]);
        assert!(unneeded_pools(&php, &groups(ServiceState::Running)).is_empty());
        php[0].pool = Some(PoolSettings {
            min: 1,
            max: 8,
            idle: 300,
            run: true,
        });
        assert!(unneeded_pools(&php, &groups(ServiceState::Stopped)).is_empty());
        assert!(unneeded_pools(&slots(&list(), None), &groups(ServiceState::Stopped)).is_empty());
    }

    #[test]
    fn pool_numbers_are_whole_and_ordered() {
        assert_eq!(pool_numbers("2", " 4 ", "60"), Some((2, 4, 60)));
        assert_eq!(pool_numbers("0", "4", "60"), None);
        assert_eq!(pool_numbers("5", "4", "60"), None);
        assert_eq!(pool_numbers("2", "four", "60"), None);
        assert_eq!(pool_numbers("2", "4", "-1"), None);
    }

    #[test]
    fn services_with_data_name_their_folder() {
        assert_eq!(data_folder(Tool::Php, "8.4"), None);
        assert_eq!(
            data_folder(Tool::Mysql, "8.4"),
            Some((r"data\mysql\8.4".to_owned(), "8.4".to_owned()))
        );
        assert_eq!(
            data_folder(Tool::Rustfs, "1.0"),
            Some((r"data\rustfs".to_owned(), "rustfs".to_owned()))
        );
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
