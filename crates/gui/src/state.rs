// SPDX-License-Identifier: GPL-3.0-or-later

//! What the window shows, kept in plain Rust: the services as the agent last
//! reported them, grouped for display, and the log being followed. No Slint
//! types here.

use std::collections::{HashSet, VecDeque};

use ochre_core::process::SCHEDULE;
use ochre_core::time::parse_rfc3339;
use ochre_proto::{ErrorBody, ServiceState, ServiceStatus, Tool, Warning};

/// Log entries kept for the followed service or pool, all members together.
pub const LOG_ENTRIES: usize = 500;
/// Most history lines asked from the agent for one service.
pub const LOG_LINES: usize = 200;

/// The colour family of a status dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Busy,
    Warn,
    Bad,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberView {
    pub name: String,
    pub state: ServiceState,
    pub tone: Tone,
    pub pid: Option<u32>,
    pub port: u16,
    pub restarts: u32,
    /// A process that ended on its own, with this code.
    pub exit_code: Option<i32>,
}

/// One row of the Services page: a pool (`php84`), a project's processes
/// (`blog/`) or a single service (`nginx`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupView {
    /// What start/stop/restart target: the group or the service name.
    pub name: String,
    pub title: String,
    pub pool: bool,
    /// A project's processes, shown like a pool's members.
    pub project: bool,
    pub running: usize,
    pub tone: Tone,
    pub restarts: u32,
    /// Lowest and highest member port.
    pub ports: (u16, u16),
    /// Its switch is a remembered setting (`run`), not a start and stop:
    /// MySQL, Redis, Mailpit, RustFS, and a PHP version no site uses.
    pub run_switch: bool,
    pub expanded: bool,
    pub members: Vec<MemberView>,
    /// Why it cannot run, such as an nginx that is not installed.
    pub error: Option<ErrorBody>,
    pub warnings: Vec<Warning>,
    /// The tool and slot its name gives; an empty slot for nginx, Mailpit
    /// and RustFS.
    pub tool: Option<(Tool, String)>,
    /// MySQL, Redis, Mailpit and RustFS: set to run.
    pub run: bool,
    pub second_port: Option<u16>,
    /// A PHP version: members serving a request, connections waiting.
    pub busy: usize,
    pub queued: u32,
}

/// What the Overview page shows. Sites' processes are not services: they
/// count apart, and only their failures show with the services'.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// Services with at least one member on.
    pub on: usize,
    /// Services with at least one member running.
    pub active: Vec<GroupView>,
    /// Members, processes too, that failed or wait to be restarted.
    pub attention: Vec<MemberView>,
    pub commands_running: usize,
    pub commands_total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogKind {
    Line(String),
    /// The service entered this state while the log was followed.
    Status(ServiceState),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRow {
    /// The pool member (`2` for `php84-2`) or process (`worker`) that wrote
    /// it, padded so the tags line up; empty for a single service.
    pub tag: String,
    /// When the agent wrote the line or saw the state, RFC 3339 UTC; empty
    /// for a line without one.
    pub at: String,
    pub kind: LogKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogChange {
    Reset(Vec<LogRow>),
    Append(Vec<LogRow>),
}

#[derive(Debug, Clone)]
struct LogEntry {
    service: String,
    at: String,
    kind: LogKind,
}

#[derive(Debug, Default)]
struct Log {
    /// A group or a single service.
    target: Option<String>,
    /// One member of a pool target; None shows them all.
    filter: Option<String>,
    entries: VecDeque<LogEntry>,
    reset: bool,
    appended: Vec<LogRow>,
}

#[derive(Debug, Default)]
pub struct State {
    services: Vec<ServiceStatus>,
    expanded: HashSet<String>,
    log: Log,
    /// Projects with schedules: their `<id>/schedule` log is followed with
    /// their processes, though it is no service.
    scheduled: Vec<String>,
}

impl State {
    /// Takes a fresh `status.list` answer; members of the followed log that
    /// changed state meanwhile get a status line.
    pub fn replace_all(&mut self, services: Vec<ServiceStatus>) {
        let changed: Vec<ServiceStatus> = services
            .iter()
            .filter(|status| {
                self.status_of(&status.service)
                    .is_some_and(|known| known.state != status.state)
            })
            .cloned()
            .collect();
        self.services = services;
        for status in &changed {
            self.log_status(status);
        }
    }

    /// `replace_all`, unless the answer says nothing new.
    pub fn replace_if_changed(&mut self, services: Vec<ServiceStatus>) -> bool {
        let changed = services != self.services;
        if changed {
            self.replace_all(services);
        }
        changed
    }

    pub fn clear(&mut self) {
        self.services.clear();
    }

    pub fn set_scheduled(&mut self, projects: Vec<String>) {
        self.scheduled = projects;
    }

    /// `blog/schedule` for a project with schedules: its project's id.
    fn schedule_project<'a>(&self, name: &'a str) -> Option<&'a str> {
        match name.split_once('/') {
            Some((id, SCHEDULE)) if self.scheduled.iter().any(|known| known == id) => Some(id),
            _ => None,
        }
    }

    pub fn update(&mut self, status: ServiceStatus) {
        let changed = match self
            .services
            .iter_mut()
            .find(|known| known.service == status.service)
        {
            Some(known) => {
                if is_older(&status.since, &known.since) {
                    return;
                }
                let changed = known.state != status.state;
                *known = status.clone();
                changed
            }
            None => {
                self.services.push(status.clone());
                true
            }
        };
        if changed {
            self.log_status(&status);
        }
    }

    pub fn toggle(&mut self, group: &str) {
        if !self.expanded.remove(group) {
            self.expanded.insert(group.to_owned());
        }
    }

    fn status_of(&self, service: &str) -> Option<&ServiceStatus> {
        self.services
            .iter()
            .find(|status| status.service == service)
    }

    /// The group or service a name belongs to: `php84-2` → `php84`,
    /// `blog/worker` → `blog/`.
    fn group_of(&self, name: &str) -> String {
        if let Some(status) = self.status_of(name) {
            return group_key(status);
        }
        match self.schedule_project(name) {
            Some(id) => format!("{id}/"),
            None => name.to_owned(),
        }
    }

    pub fn log_target(&self) -> Option<&str> {
        self.log.target.as_deref()
    }

    pub fn log_filter(&self) -> Option<&str> {
        self.log.filter.as_deref()
    }

    /// Follows a group, a single service, or one member of a pool (which
    /// follows the whole pool, filtered). Returns true when the history must
    /// be loaded again.
    pub fn select_log(&mut self, name: &str) -> bool {
        let group = self.group_of(name);
        let filter = (group != name).then(|| name.to_owned());
        self.log.reset = true;
        self.log.appended.clear();
        self.log.filter = filter;
        if self.log.target.as_deref() == Some(group.as_str()) {
            return false;
        }
        self.log.target = Some(group);
        self.log.entries.clear();
        true
    }

    /// Empties the followed log before its history is loaded again.
    pub fn restart_log(&mut self) {
        self.log.entries.clear();
        self.log.appended.clear();
        self.log.reset = true;
    }

    /// The services whose lines the followed log shows, in the agent's order.
    pub fn log_members(&self) -> Vec<String> {
        let Some(target) = self.log.target.as_deref() else {
            return Vec::new();
        };
        let mut members: Vec<String> = self
            .services
            .iter()
            .filter(|status| status.service == target || group_key(status) == target)
            .map(|status| status.service.clone())
            .collect();
        if let Some(id) = target.strip_suffix('/')
            && self.scheduled.iter().any(|known| known == id)
        {
            members.push(format!("{id}/{SCHEDULE}"));
        }
        if members.is_empty() {
            vec![target.to_owned()]
        } else {
            members
        }
    }

    /// History lines to ask for each member, so the whole pool fits.
    pub fn history_lines(&self) -> u32 {
        let per_member = LOG_ENTRIES / self.log_members().len().max(1);
        u32::try_from(per_member.min(LOG_LINES)).unwrap_or(u32::MAX)
    }

    /// Takes a line as the agent writes it, its time first.
    pub fn push_line(&mut self, service: &str, line: &str) {
        if self.follows(service) {
            let (at, text) = split_stamp(line);
            self.push_entry(service, at.to_owned(), LogKind::Line(text.to_owned()));
        }
    }

    fn log_status(&mut self, status: &ServiceStatus) {
        if self.follows(&status.service) {
            self.push_entry(
                &status.service,
                status.since.clone(),
                LogKind::Status(status.state),
            );
        }
    }

    fn follows(&self, service: &str) -> bool {
        self.log
            .target
            .as_deref()
            .is_some_and(|target| self.group_of(service) == target)
    }

    fn push_entry(&mut self, service: &str, at: String, kind: LogKind) {
        if self.log.entries.len() == LOG_ENTRIES {
            self.log.entries.pop_front();
        }
        let entry = LogEntry {
            service: service.to_owned(),
            at,
            kind,
        };
        if !self.log.reset
            && let Some(row) = self.row(&entry)
        {
            self.log.appended.push(row);
        }
        self.log.entries.push_back(entry);
    }

    /// The entry as shown, or None when the member filter hides it.
    fn row(&self, entry: &LogEntry) -> Option<LogRow> {
        if self
            .log
            .filter
            .as_deref()
            .is_some_and(|filter| filter != entry.service)
        {
            return None;
        }
        let pooled = self.log.target.as_deref() != Some(entry.service.as_str());
        let tag = if pooled {
            format!("{:>1$}", member_tag(&entry.service), self.tag_width())
        } else {
            String::new()
        };
        Some(LogRow {
            tag,
            at: entry.at.clone(),
            kind: entry.kind.clone(),
        })
    }

    /// The longest tag of the followed members, in characters.
    fn tag_width(&self) -> usize {
        self.log_members()
            .iter()
            .map(|member| member_tag(member).chars().count())
            .max()
            .unwrap_or(0)
    }

    /// What the log view must do since the last call: rebuild or append.
    pub fn take_log_change(&mut self) -> Option<LogChange> {
        if self.log.reset {
            self.log.reset = false;
            self.log.appended.clear();
            let rows = self
                .log
                .entries
                .iter()
                .filter_map(|entry| self.row(entry))
                .collect();
            return Some(LogChange::Reset(rows));
        }
        if self.log.appended.is_empty() {
            return None;
        }
        Some(LogChange::Append(std::mem::take(&mut self.log.appended)))
    }

    /// Rows in the agent's order; a pool takes the place of its first member.
    pub fn groups(&self) -> Vec<GroupView> {
        let mut groups: Vec<GroupView> = Vec::new();
        for status in &self.services {
            let member = MemberView {
                name: status.service.clone(),
                state: status.state,
                tone: tone(status.state),
                pid: status.pid,
                port: status.port,
                restarts: status.restarts,
                exit_code: status.exit_code,
            };
            let key = group_key(status);
            let project = status.group.is_none() && status.project.is_some();
            let at = match groups.iter().position(|group| group.name == key) {
                Some(at) => at,
                None => {
                    groups.push(GroupView {
                        name: key.clone(),
                        title: match &status.project {
                            Some(id) if project => id.clone(),
                            _ => title(&key),
                        },
                        pool: status.group.is_some() || project,
                        project,
                        running: 0,
                        tone: Tone::Off,
                        restarts: 0,
                        ports: (0, 0),
                        run_switch: false,
                        expanded: self.expanded.contains(&key),
                        members: Vec::new(),
                        error: None,
                        warnings: Vec::new(),
                        tool: if project { None } else { tool_of(&key) },
                        run: false,
                        second_port: None,
                        busy: 0,
                        queued: 0,
                    });
                    groups.len() - 1
                }
            };
            let group = &mut groups[at];
            group.members.push(member);
            group.run |= status.run;
            group.second_port = group.second_port.or(status.second_port);
            group.busy += usize::from(status.busy);
            group.queued = group.queued.max(status.queued);
            if group.error.is_none() {
                group.error.clone_from(&status.error);
            }
            group.warnings.extend(status.warnings.iter().cloned());
        }
        for group in &mut groups {
            group.running = group
                .members
                .iter()
                .filter(|member| member.state == ServiceState::Running)
                .count();
            group.tone = if group.error.is_some() {
                Tone::Bad
            } else {
                group_tone(&group.members)
            };
            group.restarts = group.members.iter().map(|member| member.restarts).sum();
            let ports = group.members.iter().map(|member| member.port);
            group.ports = (ports.clone().min().unwrap_or(0), ports.max().unwrap_or(0));
        }
        // After the counts: the schedule log is no process, and its row
        // only picks it on the Logs page.
        for id in &self.scheduled {
            let key = format!("{id}/");
            let at = match groups.iter().position(|group| group.name == key) {
                Some(at) => at,
                None => {
                    groups.push(GroupView {
                        name: key.clone(),
                        title: id.clone(),
                        pool: true,
                        project: true,
                        running: 0,
                        tone: Tone::Off,
                        restarts: 0,
                        ports: (0, 0),
                        run_switch: false,
                        expanded: self.expanded.contains(&key),
                        members: Vec::new(),
                        error: None,
                        warnings: Vec::new(),
                        tool: None,
                        run: false,
                        second_port: None,
                        busy: 0,
                        queued: 0,
                    });
                    groups.len() - 1
                }
            };
            groups[at].members.push(MemberView {
                name: format!("{id}/{SCHEDULE}"),
                state: ServiceState::Stopped,
                tone: Tone::Off,
                pid: None,
                port: 0,
                restarts: 0,
                exit_code: None,
            });
        }
        groups
    }

    pub fn summary(&self, groups: &[GroupView]) -> Summary {
        let members = groups.iter().flat_map(|group| &group.members);
        let services = || groups.iter().filter(|group| !group.project);
        let commands: Vec<&MemberView> = groups
            .iter()
            .filter(|group| group.project)
            .flat_map(|group| &group.members)
            .filter(|member| self.schedule_project(&member.name).is_none())
            .collect();
        Summary {
            on: services().filter(|group| group.is_on()).count(),
            active: services()
                .filter(|group| group.running > 0)
                .cloned()
                .collect(),
            attention: members
                .filter(|member| {
                    matches!(member.state, ServiceState::Failed | ServiceState::Backoff)
                })
                .cloned()
                .collect(),
            commands_running: commands
                .iter()
                .filter(|member| member.state == ServiceState::Running)
                .count(),
            commands_total: commands.len(),
        }
    }
}

impl GroupView {
    /// A member is running or on its way there.
    pub fn is_on(&self) -> bool {
        self.members.iter().any(|member| is_on(member.state))
    }
}

/// The row a status belongs to: its pool, its project for a process
/// (`blog/`, which no service name can be), or the service itself.
fn group_key(status: &ServiceStatus) -> String {
    match (&status.group, &status.project) {
        (Some(group), _) => group.clone(),
        (None, Some(project)) => format!("{project}/"),
        (None, None) => status.service.clone(),
    }
}

/// A log line split into the time the agent writes before it and the rest;
/// the time is empty when the line has none.
fn split_stamp(line: &str) -> (&str, &str) {
    match line.split_once(' ') {
        Some((stamp, rest)) if parse_rfc3339(stamp).is_some() => (stamp, rest),
        _ => ("", line),
    }
}

/// An event queued before a fresher `status.list` answer must not undo it.
fn is_older(since: &str, known: &str) -> bool {
    match (parse_rfc3339(since), parse_rfc3339(known)) {
        (Some(since), Some(known)) => since < known,
        _ => false,
    }
}

pub fn tone(state: ServiceState) -> Tone {
    match state {
        ServiceState::Running => Tone::Ok,
        ServiceState::Starting | ServiceState::Stopping => Tone::Busy,
        ServiceState::Backoff => Tone::Warn,
        ServiceState::Failed => Tone::Bad,
        ServiceState::Stopped => Tone::Off,
    }
}

/// What the on/off switch shows: on while running or on the way there.
pub fn is_on(state: ServiceState) -> bool {
    matches!(
        state,
        ServiceState::Running | ServiceState::Starting | ServiceState::Backoff
    )
}

/// The worst member wins; a pool partly stopped is a warning.
fn group_tone(members: &[MemberView]) -> Tone {
    let has = |wanted: Tone| members.iter().any(|member| member.tone == wanted);
    if has(Tone::Bad) {
        Tone::Bad
    } else if has(Tone::Warn) {
        Tone::Warn
    } else if has(Tone::Busy) {
        Tone::Busy
    } else if !has(Tone::Off) {
        Tone::Ok
    } else if has(Tone::Ok) {
        Tone::Warn
    } else {
        Tone::Off
    }
}

/// `php84` → `PHP 8.4`, `mysql-8.4` → `MySQL 8.4`; other names unchanged.
pub fn title(group: &str) -> String {
    match tool_of(group) {
        Some((tool, slot)) if !slot.is_empty() => crate::view::tool_title(tool, &slot),
        Some((Tool::Mailpit, _)) => "Mailpit".to_owned(),
        Some((Tool::Rustfs, _)) => "RustFS (S3)".to_owned(),
        _ => group.to_owned(),
    }
}

/// `php84` → PHP 8.4, `mysql-8.4` → MySQL 8.4, `mailpit` → Mailpit.
pub fn tool_of(name: &str) -> Option<(Tool, String)> {
    let single = match name {
        "nginx" => Some(Tool::Nginx),
        "mailpit" => Some(Tool::Mailpit),
        "rustfs" => Some(Tool::Rustfs),
        _ => None,
    };
    if let Some(tool) = single {
        return Some((tool, String::new()));
    }
    if let Some((tool, slot)) = name.split_once('-') {
        let tool = match tool {
            "mysql" => Tool::Mysql,
            "redis" => Tool::Redis,
            _ => return None,
        };
        return Some((tool, slot.to_owned()));
    }
    let digits = name.strip_prefix("php")?;
    (digits.len() >= 2 && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| (Tool::Php, format!("{}.{}", &digits[..1], &digits[1..])))
}

/// `php84-2` → `2`.
pub fn member_number(service: &str) -> &str {
    service.rsplit('-').next().unwrap_or(service)
}

/// What names a member in its group: `php84-2` → `2`, `blog/worker` → `worker`.
pub fn member_tag(service: &str) -> &str {
    service
        .split_once('/')
        .map_or_else(|| member_number(service), |(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(service: &str, group: Option<&str>, state: ServiceState, port: u16) -> ServiceStatus {
        ServiceStatus {
            service: service.to_owned(),
            group: group.map(str::to_owned),
            state,
            pid: Some(100),
            port,
            restarts: 1,
            since: "2026-12-01T10:00:00Z".to_owned(),
            error: None,
            warnings: Vec::new(),
            used_by: Vec::new(),
            busy: false,
            queued: 0,
            run: false,
            second_port: None,
            project: None,
            exit_code: None,
        }
    }

    fn php(n: u16, state: ServiceState) -> ServiceStatus {
        status(&format!("php84-{n}"), Some("php84"), state, 15839 + n)
    }

    fn sample() -> State {
        let mut state = State::default();
        state.replace_all(vec![
            status("nginx", None, ServiceState::Running, 15080),
            php(1, ServiceState::Running),
            php(2, ServiceState::Running),
            php(3, ServiceState::Running),
        ]);
        state
    }

    fn line(tag: &str, text: &str) -> LogRow {
        LogRow {
            tag: tag.to_owned(),
            at: String::new(),
            kind: LogKind::Line(text.to_owned()),
        }
    }

    fn reset_rows(state: &mut State) -> Vec<LogRow> {
        match state.take_log_change() {
            Some(LogChange::Reset(rows)) => rows,
            other => panic!("expected a reset, got {other:?}"),
        }
    }

    #[test]
    fn pools_become_one_row() {
        let groups = sample().groups();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].name, "nginx");
        assert!(!groups[0].pool);
        assert_eq!(groups[1].title, "PHP 8.4");
        assert!(groups[1].pool);
        assert_eq!(groups[1].members.len(), 3);
        assert_eq!(groups[1].running, 3);
        assert_eq!(groups[1].restarts, 3);
        assert_eq!(groups[1].ports, (15840, 15842));
        assert_eq!(groups[1].tone, Tone::Ok);
    }

    #[test]
    fn a_pool_row_counts_busy_members_and_queued_connections() {
        let mut state = sample();
        let mut busy = php(1, ServiceState::Running);
        busy.busy = true;
        busy.queued = 3;
        state.update(busy);
        let mut also_busy = php(2, ServiceState::Running);
        also_busy.busy = true;
        also_busy.queued = 3;
        state.update(also_busy);
        let groups = state.groups();
        assert_eq!((groups[1].busy, groups[1].queued), (2, 3));
        assert_eq!((groups[0].busy, groups[0].queued), (0, 0));
    }

    #[test]
    fn worst_member_sets_the_tone() {
        let mut state = sample();
        state.update(php(2, ServiceState::Backoff));
        let groups = state.groups();
        assert_eq!(groups[1].running, 2);
        assert_eq!(groups[1].tone, Tone::Warn);

        state.update(php(3, ServiceState::Failed));
        assert_eq!(state.groups()[1].tone, Tone::Bad);
    }

    #[test]
    fn partly_stopped_pool_warns_fully_stopped_is_off() {
        let mut state = sample();
        state.update(php(1, ServiceState::Stopped));
        assert_eq!(state.groups()[1].tone, Tone::Warn);
        state.update(php(2, ServiceState::Stopped));
        state.update(php(3, ServiceState::Stopped));
        assert_eq!(state.groups()[1].tone, Tone::Off);
    }

    #[test]
    fn update_keeps_order_and_adds_new_services() {
        let mut state = sample();
        state.update(php(4, ServiceState::Starting));
        let groups = state.groups();
        assert_eq!(
            groups[1].members.last().map(|m| m.name.as_str()),
            Some("php84-4")
        );
        assert_eq!(groups[1].tone, Tone::Busy);
    }

    #[test]
    fn a_fresh_list_counts_only_when_it_differs() {
        let mut state = State::default();
        assert!(state.replace_if_changed(vec![php(1, ServiceState::Running)]));
        assert!(!state.replace_if_changed(vec![php(1, ServiceState::Running)]));
        let mut busy = php(1, ServiceState::Running);
        busy.busy = true;
        assert!(state.replace_if_changed(vec![busy]));
        assert_eq!(state.groups()[0].busy, 1);
    }

    #[test]
    fn stale_events_are_ignored() {
        let mut state = sample();
        let mut fresh = status("nginx", None, ServiceState::Running, 15080);
        fresh.since = "2026-12-01T10:05:00Z".to_owned();
        state.update(fresh);
        let mut stale = status("nginx", None, ServiceState::Starting, 15080);
        stale.since = "2026-12-01T10:04:59Z".to_owned();
        state.update(stale);
        assert_eq!(state.groups()[0].members[0].state, ServiceState::Running);
    }

    #[test]
    fn expanded_survives_updates() {
        let mut state = sample();
        state.toggle("php84");
        state.update(php(1, ServiceState::Running));
        assert!(state.groups()[1].expanded);
        state.toggle("php84");
        assert!(!state.groups()[1].expanded);
    }

    #[test]
    fn lines_keep_the_agent_time_apart() {
        assert_eq!(
            split_stamp("2026-12-01T14:00:42.216Z 2026/12/01 17:00:41 [error] x"),
            ("2026-12-01T14:00:42.216Z", "2026/12/01 17:00:41 [error] x")
        );
        assert_eq!(split_stamp("no stamp here"), ("", "no stamp here"));
        assert_eq!(split_stamp(""), ("", ""));

        let mut state = sample();
        state.select_log("nginx");
        state.take_log_change();
        state.push_line("nginx", "2026-12-01T14:00:42.216Z GET /");
        let at = "2026-12-01T14:00:42.216Z".to_owned();
        assert_eq!(
            state.take_log_change(),
            Some(LogChange::Append(vec![LogRow {
                at,
                ..line("", "GET /")
            }]))
        );
    }

    #[test]
    fn summary_counts_a_pool_as_one_service() {
        let mut state = sample();
        state.update(php(2, ServiceState::Backoff));
        state.update(status("nginx", None, ServiceState::Stopped, 15080));
        let summary = state.summary(&state.groups());
        assert_eq!(summary.on, 1);
        let active: Vec<&str> = summary.active.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(active, ["php84"]);
        let attention: Vec<&str> = summary.attention.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(attention, ["php84-2"]);
    }

    #[test]
    fn a_pool_log_tags_each_line_with_its_member() {
        let mut state = sample();
        assert!(state.select_log("php84"));
        assert_eq!(state.log_members(), ["php84-1", "php84-2", "php84-3"]);
        state.push_line("php84-1", "a");
        state.push_line("nginx", "not this one");
        state.push_line("php84-3", "b");
        assert_eq!(reset_rows(&mut state), [line("1", "a"), line("3", "b")]);

        state.push_line("php84-2", "c");
        assert_eq!(
            state.take_log_change(),
            Some(LogChange::Append(vec![line("2", "c")]))
        );
        assert_eq!(state.take_log_change(), None);
    }

    #[test]
    fn processes_group_under_their_project() {
        let process = |name: &str, state| ServiceStatus {
            project: Some("mysql-app".to_owned()),
            exit_code: Some(3),
            ..status(&format!("mysql-app/{name}"), None, state, 0)
        };
        let mut state = sample();
        state.update(process("worker", ServiceState::Running));
        state.update(process("vite", ServiceState::Stopped));

        let groups = state.groups();
        let project = &groups[2];
        assert_eq!(project.name, "mysql-app/");
        assert_eq!(project.title, "mysql-app");
        assert!(project.pool && project.project);
        assert_eq!(project.tool, None);
        assert_eq!(project.running, 1);
        assert_eq!(project.ports, (0, 0));
        assert_eq!(project.members[0].exit_code, Some(3));
        let summary = state.summary(&groups);
        assert_eq!((summary.commands_running, summary.commands_total), (1, 2));
        assert_eq!(summary.on, 2);
        assert_eq!(summary.active.len(), 2);

        assert!(state.select_log("mysql-app/vite"));
        assert_eq!(state.log_filter(), Some("mysql-app/vite"));
        state.select_log("mysql-app/");
        state.push_line("mysql-app/worker", "a");
        state.push_line("mysql-app/vite", "b");
        assert_eq!(
            reset_rows(&mut state),
            [line("worker", "a"), line("  vite", "b")]
        );
    }

    #[test]
    fn a_single_service_log_has_no_tags() {
        let mut state = sample();
        state.select_log("nginx");
        assert_eq!(state.log_members(), ["nginx"]);
        state.push_line("nginx", "GET /");
        assert_eq!(reset_rows(&mut state), [line("", "GET /")]);
    }

    #[test]
    fn selecting_a_member_filters_the_pool_without_reloading() {
        let mut state = sample();
        state.select_log("php84");
        state.push_line("php84-1", "a");
        state.push_line("php84-2", "b");

        assert!(!state.select_log("php84-2"));
        assert_eq!(state.log_target(), Some("php84"));
        assert_eq!(state.log_filter(), Some("php84-2"));
        assert_eq!(reset_rows(&mut state), [line("2", "b")]);

        state.push_line("php84-1", "hidden");
        assert_eq!(state.take_log_change(), None);

        assert!(!state.select_log("php84"));
        assert_eq!(reset_rows(&mut state).len(), 3);

        assert!(state.select_log("nginx"));
        assert!(reset_rows(&mut state).is_empty());
    }

    #[test]
    fn state_changes_of_followed_services_become_log_rows() {
        let mut state = sample();
        state.select_log("php84");
        state.take_log_change();

        state.update(php(2, ServiceState::Backoff));
        state.update(php(2, ServiceState::Backoff));
        state.update(status("nginx", None, ServiceState::Stopped, 15080));
        state.replace_all(vec![
            status("nginx", None, ServiceState::Stopped, 15080),
            php(1, ServiceState::Running),
            php(2, ServiceState::Running),
            php(3, ServiceState::Running),
        ]);
        let status_row = |tag: &str, state| LogRow {
            tag: tag.to_owned(),
            at: "2026-12-01T10:00:00Z".to_owned(),
            kind: LogKind::Status(state),
        };
        assert_eq!(
            state.take_log_change(),
            Some(LogChange::Append(vec![
                status_row("2", ServiceState::Backoff),
                status_row("2", ServiceState::Running),
            ]))
        );
    }

    #[test]
    fn the_log_keeps_the_last_entries_and_shares_them_across_members() {
        let mut state = sample();
        state.select_log("php84");
        assert_eq!(state.history_lines(), 166);
        for i in 0..LOG_ENTRIES + 5 {
            state.push_line("php84-1", &format!("line {i}"));
        }
        let rows = reset_rows(&mut state);
        assert_eq!(rows.len(), LOG_ENTRIES);
        assert_eq!(rows[0], line("1", "line 5"));

        state.select_log("nginx");
        assert_eq!(state.history_lines(), LOG_LINES as u32);
    }

    #[test]
    fn titles() {
        assert_eq!(title("php84"), "PHP 8.4");
        assert_eq!(title("php810"), "PHP 8.10");
        assert_eq!(title("nginx"), "nginx");
        assert_eq!(title("php"), "php");
        assert_eq!(title("mysql-8.4"), "MySQL 8.4");
        assert_eq!(title("redis-8.12"), "Redis 8.12");
        assert_eq!(title("rustfs"), "RustFS (S3)");
        assert_eq!(member_number("php84-12"), "12");
        assert_eq!(tool_of("php84"), Some((Tool::Php, "8.4".to_owned())));
        assert_eq!(tool_of("mailpit"), Some((Tool::Mailpit, String::new())));
        assert_eq!(tool_of("php84-1"), None);
    }

    #[test]
    fn a_schedule_log_follows_with_its_project() {
        let mut state = State::default();
        let mut queue = status("shop/queue", None, ServiceState::Running, 0);
        queue.project = Some("shop".into());
        state.replace_all(vec![queue]);
        state.set_scheduled(vec!["shop".into(), "blog".into()]);

        let groups = state.groups();
        let shop = groups.iter().find(|group| group.name == "shop/").unwrap();
        let names: Vec<&str> = shop.members.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["shop/queue", "shop/schedule"]);
        assert_eq!((shop.running, shop.tone), (1, Tone::Ok));
        let blog = groups.iter().find(|group| group.name == "blog/").unwrap();
        assert!(blog.project && blog.pool);
        let summary = state.summary(&groups);
        assert_eq!((summary.commands_running, summary.commands_total), (1, 1));

        assert!(state.select_log("shop/schedule"));
        assert_eq!(state.log_target(), Some("shop/"));
        assert_eq!(state.log_filter(), Some("shop/schedule"));
        assert_eq!(state.log_members(), ["shop/queue", "shop/schedule"]);
        state.push_line("shop/schedule", "ran");
        state.push_line("shop/queue", "hidden by the filter");
        let Some(LogChange::Reset(rows)) = state.take_log_change() else {
            panic!("no reset");
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].tag, "schedule");

        assert!(state.select_log("blog/"));
        assert_eq!(state.log_members(), ["blog/schedule"]);
    }
}
