// SPDX-License-Identifier: GPL-3.0-or-later

//! The Sites page in plain Rust: one row per project, grouped, with a status
//! dot taken from the services that serve it. No Slint types here.

use okhre_proto::{
    ErrorBody, ProcessRecord, ProjectInfo, ProjectState, RestartPolicy, ServiceState, SharedInfo,
    Warning, WarningCode,
};

use crate::schedules::When;
use crate::state::{GroupView, Tone};

/// A process of a site, as its service last reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcView {
    pub name: String,
    /// `blog/worker`.
    pub service: String,
    pub cmd: String,
    /// A folder inside the project; empty for the project folder.
    pub cwd: String,
    pub autostart: bool,
    /// `always`, `on-failure` or `never`.
    pub restart: &'static str,
    pub state: ServiceState,
    pub exit_code: Option<i32>,
    /// From the site's `.okhre.toml`; waiting: not approved, so not run.
    pub shared: bool,
    pub waiting: bool,
}

/// A schedule of a site, with its last run since the agent started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedView {
    /// What `schedule.run` takes: the site's own in file order, then the
    /// shared ones not already its own.
    pub index: usize,
    pub cron: String,
    pub cmd: String,
    pub when: When,
    /// As the agent wrote it (UTC); None before the first run.
    pub last_run: Option<String>,
    pub exit_code: Option<i32>,
    pub running: bool,
    pub shared: bool,
    pub waiting: bool,
}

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
    pub processes: Vec<ProcView>,
    pub schedules: Vec<SchedView>,
    /// Its processes are folded away on the Commands page.
    pub collapsed: bool,
    /// Its folder's `.okhre.toml`; empty without one.
    pub shared_path: String,
    /// Why the file is not used.
    pub shared_error: Option<ErrorBody>,
    /// Its commands wait for approval: listed in `shared_commands`, approved
    /// with `shared_hash`.
    pub shared_waiting: bool,
    pub shared_commands: String,
    pub shared_hash: String,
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
    let shared = info.shared.as_ref();
    let usable = shared.filter(|shared| shared.error.is_none());
    let waiting = usable.is_some_and(|shared| !shared.approved);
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
        processes: processes(info, groups),
        schedules: schedules(info),
        collapsed: false,
        shared_path: shared.map_or_else(String::new, |shared| shared.path.replace('/', "\\")),
        shared_error: shared.and_then(|shared| shared.error.clone()),
        shared_waiting: waiting,
        shared_commands: usable
            .filter(|_| waiting)
            .map(shared_commands)
            .unwrap_or_default(),
        shared_hash: usable
            .and_then(|shared| shared.hash.clone())
            .unwrap_or_default(),
    }
}

/// The commands of a `.okhre.toml`, as the file writes them: what approving
/// lets run.
pub fn shared_commands(shared: &SharedInfo) -> String {
    let mut blocks = Vec::new();
    for process in &shared.processes {
        let mut block = format!(
            "[[process]]\nname = {:?}\ncmd = {:?}",
            process.name, process.cmd
        );
        if let Some(cwd) = &process.cwd {
            block.push_str(&format!("\ncwd = {cwd:?}"));
        }
        for (name, value) in &process.env {
            block.push_str(&format!("\nenv.{name} = {value:?}"));
        }
        blocks.push(block);
    }
    for schedule in &shared.schedules {
        blocks.push(format!(
            "[[schedule]]\ncron = {:?}\ncmd = {:?}",
            schedule.cron, schedule.cmd
        ));
    }
    blocks.join("\n\n")
}

/// The `.okhre.toml` of the site, when it can be used.
fn usable(info: &ProjectInfo) -> Option<&SharedInfo> {
    info.shared.as_ref().filter(|shared| shared.error.is_none())
}

fn schedules(info: &ProjectInfo) -> Vec<SchedView> {
    let Some(record) = info.project.as_ref() else {
        return Vec::new();
    };
    let mut rows: Vec<SchedView> = record
        .schedules
        .iter()
        .enumerate()
        .map(|(index, schedule)| {
            let status = info.schedules.get(index).cloned().unwrap_or_default();
            SchedView {
                index,
                cron: schedule.cron.clone(),
                cmd: schedule.cmd.clone(),
                when: crate::schedules::when(&schedule.cron),
                last_run: status.last_run,
                exit_code: status.last_exit_code,
                running: status.running,
                shared: false,
                waiting: false,
            }
        })
        .collect();
    let Some(shared) = usable(info) else {
        return rows;
    };
    // An identical line runs once, as the site's own.
    let mut seen: Vec<(&str, &str)> = record
        .schedules
        .iter()
        .map(|schedule| (schedule.cron.as_str(), schedule.cmd.as_str()))
        .collect();
    for (position, schedule) in shared.schedules.iter().enumerate() {
        let line = (schedule.cron.as_str(), schedule.cmd.as_str());
        if seen.contains(&line) {
            continue;
        }
        seen.push(line);
        let status = shared
            .schedule_status
            .get(position)
            .cloned()
            .unwrap_or_default();
        rows.push(SchedView {
            index: rows.len(),
            cron: schedule.cron.clone(),
            cmd: schedule.cmd.clone(),
            when: crate::schedules::when(&schedule.cron),
            last_run: status.last_run,
            exit_code: status.last_exit_code,
            running: status.running,
            shared: true,
            waiting: !shared.approved,
        });
    }
    rows
}

/// A process the agent does not run, as for a disabled site, is stopped.
fn processes(info: &ProjectInfo, groups: &[GroupView]) -> Vec<ProcView> {
    let Some(record) = info.project.as_ref() else {
        return Vec::new();
    };
    let key = format!("{}/", info.id);
    let members = groups
        .iter()
        .find(|group| group.project && group.name == key)
        .map(|group| group.members.as_slice())
        .unwrap_or_default();
    let shared = usable(info);
    let waiting = shared.is_some_and(|shared| !shared.approved);
    // The site's own replace the shared ones of the same name.
    let from_file = shared.into_iter().flat_map(|shared| {
        shared
            .processes
            .iter()
            .filter(|process| !shared.replaced.contains(&process.name))
    });
    record
        .processes
        .iter()
        .map(|process| (process, false))
        .chain(from_file.map(|process| (process, true)))
        .map(|(process, from_file): (&ProcessRecord, bool)| {
            let service = format!("{}/{}", info.id, process.name);
            let member = members.iter().find(|member| member.name == service);
            ProcView {
                name: process.name.clone(),
                cmd: process.cmd.clone(),
                cwd: process.cwd.clone().unwrap_or_default(),
                autostart: process.autostart,
                restart: match process.restart {
                    RestartPolicy::Always => "always",
                    RestartPolicy::OnFailure => "on-failure",
                    RestartPolicy::Never => "never",
                },
                state: member.map_or(ServiceState::Stopped, |member| member.state),
                exit_code: member.and_then(|member| member.exit_code),
                service,
                shared: from_file,
                waiting: from_file && waiting,
            }
        })
        .collect()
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
    use okhre_proto::{ErrorCode, ProjectRecord};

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
                schedules: Vec::new(),
            }),
            group_name: Some(group.to_owned()),
            urls: vec![
                "http://localhost:15101".to_owned(),
                format!("https://{id}.test"),
                format!("https://api.{id}.test"),
            ],
            error: None,
            warnings: Vec::new(),
            schedules: Vec::new(),
            shared: None,
        }
    }

    fn group(name: &str, tone: Tone) -> GroupView {
        GroupView {
            name: name.to_owned(),
            title: name.to_owned(),
            pool: name != "nginx",
            project: false,
            running: 0,
            tone,
            restarts: 0,
            ports: (0, 0),
            run_switch: false,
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
    fn processes_show_their_service_state_or_stopped() {
        let mut shop = info("shop", "w", Some("8.4"), ProjectState::Enabled);
        let process = |name: &str| okhre_proto::ProcessRecord {
            name: name.to_owned(),
            cmd: format!("php {name}.php"),
            autostart: true,
            restart: okhre_proto::RestartPolicy::OnFailure,
            cwd: None,
            env: std::collections::BTreeMap::new(),
        };
        if let Some(record) = shop.project.as_mut() {
            record.processes = vec![process("worker"), process("cron")];
        }
        let mut group = group("shop/", Tone::Bad);
        group.project = true;
        group.members.push(crate::state::MemberView {
            name: "shop/worker".to_owned(),
            state: ServiceState::Failed,
            tone: Tone::Bad,
            pid: None,
            port: 0,
            restarts: 4,
            exit_code: Some(255),
        });

        let rows = sites(&[shop], &[group]);
        let procs = &rows[0].processes;
        assert_eq!(procs[0].service, "shop/worker");
        assert_eq!(procs[0].state, ServiceState::Failed);
        assert_eq!(procs[0].exit_code, Some(255));
        assert_eq!(procs[1].cmd, "php cron.php");
        assert_eq!(procs[1].state, ServiceState::Stopped);
        assert_eq!(procs[1].exit_code, None);
    }

    #[test]
    fn shared_commands_follow_the_sites_own() {
        let process = |name: &str, cmd: &str| okhre_proto::ProcessRecord {
            name: name.to_owned(),
            cmd: cmd.to_owned(),
            autostart: true,
            restart: RestartPolicy::OnFailure,
            cwd: None,
            env: std::collections::BTreeMap::new(),
        };
        let schedule = |cmd: &str| okhre_proto::ScheduleRecord {
            cron: "* * * * *".to_owned(),
            cmd: cmd.to_owned(),
        };
        let mut shop = info("shop", "w", Some("8.4"), ProjectState::Enabled);
        if let Some(record) = shop.project.as_mut() {
            record.processes = vec![process("queue", "php own.php")];
            record.schedules = vec![schedule("php artisan schedule:run")];
        }
        shop.shared = Some(SharedInfo {
            path: "D:/www/shop/.okhre.toml".to_owned(),
            processes: vec![
                process("queue", "php artisan queue:work"),
                process("vite", "npm run dev"),
            ],
            schedules: vec![
                schedule("php artisan schedule:run"),
                schedule("php backup.php"),
            ],
            schedule_status: vec![
                okhre_proto::ScheduleStatus::default(),
                okhre_proto::ScheduleStatus {
                    running: true,
                    ..okhre_proto::ScheduleStatus::default()
                },
            ],
            replaced: vec!["queue".to_owned()],
            hash: Some("sha256:ab".to_owned()),
            ..SharedInfo::default()
        });

        let row = &sites(&[shop.clone()], &[])[0];
        let procs: Vec<(&str, bool, bool)> = row
            .processes
            .iter()
            .map(|p| (p.cmd.as_str(), p.shared, p.waiting))
            .collect();
        assert_eq!(
            procs,
            [("php own.php", false, false), ("npm run dev", true, true)]
        );
        let scheds: Vec<(usize, &str, bool, bool)> = row
            .schedules
            .iter()
            .map(|s| (s.index, s.cmd.as_str(), s.shared, s.running))
            .collect();
        assert_eq!(
            scheds,
            [
                (0, "php artisan schedule:run", false, false),
                (1, "php backup.php", true, true)
            ]
        );
        assert!(row.shared_waiting);
        assert_eq!(row.shared_path, "D:\\www\\shop\\.okhre.toml");
        assert_eq!(row.shared_hash, "sha256:ab");
        assert!(
            row.shared_commands
                .contains("name = \"vite\"\ncmd = \"npm run dev\"")
        );
        assert!(
            row.shared_commands
                .contains("[[schedule]]\ncron = \"* * * * *\"")
        );

        if let Some(shared) = shop.shared.as_mut() {
            shared.approved = true;
        }
        let row = &sites(&[shop], &[])[0];
        assert!(!row.shared_waiting);
        assert!(row.shared_commands.is_empty());
        assert!(!row.processes[1].waiting);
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
