// SPDX-License-Identifier: GPL-3.0-or-later

//! The Sites page in plain Rust: one row per project, grouped, with a status
//! dot taken from the services that serve it. No Slint types here.

use ochre_proto::{ErrorBody, ProjectInfo, ProjectState, Warning, WarningCode};

use crate::state::{GroupView, Tone};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteView {
    pub id: String,
    pub name: String,
    pub group: String,
    /// The first of its group: the row shows the group's name above it.
    pub group_start: bool,
    pub path: String,
    pub domain: String,
    /// Domains besides the first.
    pub more: usize,
    /// A slot such as `8.4`; empty for a site without PHP.
    pub php: String,
    pub state: ProjectState,
    pub tone: Tone,
    /// The address *Open* goes to; empty while it is not served.
    pub url: String,
    pub ejected: bool,
    pub error: Option<ErrorBody>,
    pub warnings: Vec<Warning>,
}

/// `8.4` → `php84`, the name of its pool's group.
pub fn pool_group(slot: &str) -> String {
    format!("php{}", slot.replace('.', ""))
}

/// Rows sorted by group, then name.
pub fn sites(projects: &[ProjectInfo], groups: &[GroupView]) -> Vec<SiteView> {
    let mut rows: Vec<SiteView> = projects.iter().map(|info| site(info, groups)).collect();
    rows.sort_by(|a, b| {
        (a.group.to_lowercase(), a.name.to_lowercase())
            .cmp(&(b.group.to_lowercase(), b.name.to_lowercase()))
    });
    let mut previous: Option<String> = None;
    for row in &mut rows {
        row.group_start = previous.as_deref() != Some(row.group.as_str());
        previous = Some(row.group.clone());
    }
    rows
}

fn site(info: &ProjectInfo, groups: &[GroupView]) -> SiteView {
    let record = info.project.as_ref();
    let domains = record.map(|p| p.domains.as_slice()).unwrap_or_default();
    let php = record.and_then(|p| p.php.clone()).unwrap_or_default();
    SiteView {
        id: info.id.clone(),
        name: record
            .and_then(|p| p.name.clone())
            .unwrap_or_else(|| info.id.clone()),
        group: info.group_name.clone().unwrap_or_default(),
        group_start: false,
        path: record.map(|p| p.path.clone()).unwrap_or_default(),
        domain: domains.first().cloned().unwrap_or_default(),
        more: domains.len().saturating_sub(1),
        tone: tone(info, &php, groups),
        php,
        state: info.state,
        url: url(info, domains.first()),
        ejected: record.is_some_and(|p| p.ejected),
        error: info.error.clone(),
        warnings: info.warnings.clone(),
    }
}

/// The first domain once the hosts file has it, else `localhost`.
fn url(info: &ProjectInfo, domain: Option<&String>) -> String {
    let in_hosts = !info
        .warnings
        .iter()
        .any(|warning| warning.code == WarningCode::HostsOutOfSync);
    domain
        .filter(|_| in_hosts)
        .and_then(|domain| {
            info.urls.iter().find(|url| {
                url.split("://")
                    .nth(1)
                    .is_some_and(|rest| rest.split(':').next() == Some(domain))
            })
        })
        .or(info.urls.first())
        .cloned()
        .unwrap_or_default()
}

/// Disabled: grey. Enabled: as its pool, or as nginx when it has no PHP; a
/// stopped pool or nginx is the worse of the two, since either one down
/// means the site does not answer.
fn tone(info: &ProjectInfo, php: &str, groups: &[GroupView]) -> Tone {
    match info.state {
        ProjectState::Invalid => return Tone::Bad,
        ProjectState::Disabled => return Tone::Off,
        ProjectState::Enabled => {}
    }
    if info.error.is_some() {
        return Tone::Bad;
    }
    let of = |name: &str| {
        groups
            .iter()
            .find(|group| group.name == name)
            .map_or(Tone::Off, |group| group.tone)
    };
    let nginx = of("nginx");
    if php.is_empty() {
        return nginx;
    }
    worse(of(&pool_group(php)), nginx)
}

fn worse(a: Tone, b: Tone) -> Tone {
    let rank = |tone| match tone {
        Tone::Ok => 0,
        Tone::Busy => 1,
        Tone::Off => 2,
        Tone::Warn => 3,
        Tone::Bad => 4,
    };
    if rank(a) >= rank(b) { a } else { b }
}

/// The sites that answer: shown as chips on the Overview.
pub fn up(rows: &[SiteView]) -> Vec<SiteView> {
    rows.iter()
        .filter(|row| row.state == ProjectState::Enabled && row.tone == Tone::Ok)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ochre_proto::{ErrorCode, ProjectRecord};

    fn info(id: &str, group: &str, php: Option<&str>, state: ProjectState) -> ProjectInfo {
        ProjectInfo {
            id: id.to_owned(),
            state,
            project: Some(ProjectRecord {
                id: id.to_owned(),
                name: None,
                group: None,
                path: format!("D:/www/{id}"),
                preset: "laravel".to_owned(),
                docroot: None,
                php: php.map(str::to_owned),
                domains: vec![format!("{id}.test"), format!("api.{id}.test")],
                tls: true,
                enabled: state == ProjectState::Enabled,
                local_port: Some(15101),
                proxy_port: None,
                ejected: false,
                processes: Vec::new(),
            }),
            group_name: Some(group.to_owned()),
            urls: vec![
                "http://localhost:15101".to_owned(),
                format!("https://{id}.test"),
                format!("https://api.{id}.test"),
            ],
            error: None,
            warnings: Vec::new(),
        }
    }

    fn group(name: &str, tone: Tone) -> GroupView {
        GroupView {
            name: name.to_owned(),
            title: name.to_owned(),
            pool: name != "nginx",
            running: 0,
            tone,
            restarts: 0,
            ports: (0, 0),
            expanded: false,
            members: Vec::new(),
            error: None,
            warnings: Vec::new(),
            tool: None,
            run: false,
            second_port: None,
            busy: 0,
            queued: 0,
        }
    }

    #[test]
    fn rows_are_grouped_and_sorted() {
        let rows = sites(
            &[
                info("shop", "work", Some("8.4"), ProjectState::Enabled),
                info("blog", "home", Some("8.4"), ProjectState::Enabled),
                info("api", "work", Some("8.4"), ProjectState::Enabled),
            ],
            &[],
        );
        let order: Vec<(&str, bool)> = rows
            .iter()
            .map(|r| (r.id.as_str(), r.group_start))
            .collect();
        assert_eq!(order, [("blog", true), ("api", true), ("shop", false)]);
        assert_eq!(rows[0].domain, "blog.test");
        assert_eq!(rows[0].more, 1);
        assert_eq!(rows[0].php, "8.4");
        assert_eq!(rows[0].url, "https://blog.test");
    }

    #[test]
    fn open_uses_localhost_until_the_hosts_file_has_the_domain() {
        let mut shop = info("shop", "w", Some("8.4"), ProjectState::Enabled);
        shop.warnings
            .push(Warning::new(WarningCode::HostsOutOfSync).with("missing", vec!["shop.test"]));
        assert_eq!(sites(&[shop], &[])[0].url, "http://localhost:15101");
    }

    #[test]
    fn the_dot_follows_the_pool_and_nginx() {
        let groups = [group("nginx", Tone::Ok), group("php84", Tone::Ok)];
        let enabled = info("shop", "w", Some("8.4"), ProjectState::Enabled);
        assert_eq!(
            sites(std::slice::from_ref(&enabled), &groups)[0].tone,
            Tone::Ok
        );

        let stopped = [group("nginx", Tone::Ok), group("php84", Tone::Off)];
        assert_eq!(
            sites(std::slice::from_ref(&enabled), &stopped)[0].tone,
            Tone::Off
        );
        let failed = [group("nginx", Tone::Bad), group("php84", Tone::Ok)];
        assert_eq!(
            sites(std::slice::from_ref(&enabled), &failed)[0].tone,
            Tone::Bad
        );

        let disabled = info("shop", "w", Some("8.4"), ProjectState::Disabled);
        assert_eq!(sites(&[disabled], &groups)[0].tone, Tone::Off);

        let static_site = info("docs", "w", None, ProjectState::Enabled);
        assert_eq!(
            sites(&[static_site], &[group("nginx", Tone::Busy)])[0].tone,
            Tone::Busy
        );

        let mut missing_slot = enabled;
        missing_slot.error = Some(ErrorBody::new(ErrorCode::SlotNotFound));
        assert_eq!(sites(&[missing_slot], &groups)[0].tone, Tone::Bad);
    }

    #[test]
    fn only_answering_sites_are_up() {
        let groups = [group("nginx", Tone::Ok), group("php84", Tone::Ok)];
        let rows = sites(
            &[
                info("shop", "w", Some("8.4"), ProjectState::Enabled),
                info("blog", "w", Some("8.3"), ProjectState::Enabled),
                info("old", "w", Some("8.4"), ProjectState::Disabled),
            ],
            &groups,
        );
        let up: Vec<String> = up(&rows).into_iter().map(|r| r.id).collect();
        assert_eq!(up, ["shop"]);
        assert_eq!(pool_group("8.10"), "php810");
    }
}
