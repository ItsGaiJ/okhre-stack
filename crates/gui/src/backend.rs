// SPDX-License-Identifier: GPL-3.0-or-later

//! The background thread: a tokio runtime that talks to the agent and pushes
//! what changed to the window. It never touches Slint types itself; see
//! `view` for that.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use okhre_core::connection;
use okhre_core::layout::{Layout, agent_root};
use okhre_proto::client::{Caller, Client, ClientError, StopError, stop_agent};
use okhre_proto::uninstall;
use okhre_proto::{
    AppLatest, Available, Call, Databases, DbName, DbSlot, ErrorBody, ErrorCode, Event,
    FIRST_STOPPABLE_PROTOCOL, Hello, HostsStatus, InitResult, LogLines, LogsTail, NginxSelected,
    NginxUse, PROTOCOL_VERSION, PhpSetDefault, PhpSetPool, PhpXdebug, PoolSettings, ProcessRecord,
    ProjectApprove, ProjectId, ProjectInfo, ProjectInit, ProjectRecord, ProjectUpdate, Rescanned,
    RestartPolicy, ScheduleRecord, ScheduleRun, ServiceSetRun, ServiceStatus, ShimInfo, ShimSet,
    SlotInstall, SlotInstalled, SlotList, SlotParams, SlotRemoved, SlotRolledBack, SlotUpdated,
    Subscribe, Suggestion, Target, TlsStatus, Tool, ToolParams, Topic, Warning, WarningCode,
    XdebugSet,
};
use serde_json::{Map, Value};
use tokio::sync::mpsc;

use crate::form::{self, FormData};
use crate::notices::{self, Facts, RolledBack};
use crate::state::{GroupView, State};
use crate::view::{Connection, NoticeView, TaskView, TerminalsView, Ui, UninstallView, tool_title};
use crate::{databases, sites, versions};

const AGENT_EXE: &str = "okhre-agent.exe";
const HELPER_EXE: &str = "okhre-helper.exe";
const RETRY: Duration = Duration::from_secs(2);
const START_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_TIMEOUT: Duration = Duration::from_secs(60);
/// The Versions page's order.
const TOOLS: [Tool; 7] = [
    Tool::Php,
    Tool::Composer,
    Tool::Nginx,
    Tool::Mysql,
    Tool::Redis,
    Tool::Mailpit,
    Tool::Rustfs,
];

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Start,
    Stop,
    Restart,
}

#[derive(Debug)]
pub enum UiCommand {
    Act {
        action: Action,
        target: String,
    },
    SelectLog(String),
    ToggleGroup(String),
    /// Folds or unfolds a site on the Commands page.
    ToggleCommands(String),
    StartAgent,
    /// The Services page is open: busy processes and waiting requests.
    RefreshLoad,
    /// An empty Add site form.
    NewSite,
    /// Opens the folder picker. `for_form`: the Edit form is open, so only
    /// its path changes; otherwise the folder is read with `project.suggest`.
    PickFolder {
        title: String,
        for_form: bool,
    },
    EditSite(String),
    SaveSite(FormData),
    SetSiteEnabled(String, bool),
    RemoveSite(String),
    /// From the process panel; `original` is the name of the process edited,
    /// empty when adding. `restart` is always, on-failure or never.
    SaveProcess {
        project: String,
        original: String,
        name: String,
        cmd: String,
        cwd: String,
        autostart: bool,
        restart: String,
    },
    RemoveProcess {
        project: String,
        name: String,
    },
    /// From the schedule panel; `edited` is the place of the schedule
    /// edited, None when adding. The When choice as `schedules::line` takes it.
    SaveSchedule {
        project: String,
        edited: Option<usize>,
        when: String,
        time: String,
        weekday: String,
        cron: String,
        cmd: String,
    },
    RemoveSchedule {
        project: String,
        index: usize,
    },
    RunSchedule {
        project: String,
        index: usize,
    },
    Eject(String, bool),
    UpdateHosts,
    /// Removes the hosts block through okhre-helper.
    ClearHosts,
    Trust,
    /// Removes every CA Okhre made from the user's root store.
    Untrust,
    /// Settings › Remove Okhre from Windows: what there is to take back.
    UninstallFind,
    /// Takes it back; works with or without the agent.
    UninstallRun,
    Rescan,
    /// Closes a page's status notice until its content changes.
    DismissStatus(NoticeView),
    CheckUpdates,
    ShowOffers(Tool),
    Install {
        tool: Tool,
        version: String,
        unverified: bool,
    },
    UpdateSlot {
        tool: Tool,
        slot: String,
    },
    Rollback {
        tool: Tool,
        slot: String,
    },
    RemoveSlot {
        tool: Tool,
        slot: String,
        delete_data: bool,
    },
    UseNginx(String),
    /// Opens the file picker, then installs the zip chosen.
    InstallFile {
        tool: Tool,
        title: String,
    },
    /// The PHP versions *Allow without a site* is on for, from the window's
    /// settings.
    AllowedPhp(Vec<String>),
    /// Versions › *Allow without a site*; off also stops the version if it
    /// was set to run.
    AllowPhp {
        slot: String,
        on: bool,
    },
    Xdebug {
        slot: String,
        on: bool,
        unverified: bool,
    },
    /// A PHP version's processes, as typed.
    SavePool {
        slot: String,
        min: String,
        max: String,
        idle: String,
    },
    /// The run switch of a MySQL, Redis, Mailpit or RustFS row; an empty
    /// slot for Mailpit and RustFS.
    SetRun {
        tool: Tool,
        slot: String,
        on: bool,
    },
    /// How to connect to a service; MySQL's with `database` filled in.
    ShowConnection {
        tool: Tool,
        slot: String,
        database: String,
    },
    OpenDatabases(String),
    CreateDatabase {
        slot: String,
        name: String,
    },
    DropDatabase {
        slot: String,
        name: String,
    },
    OpenDatabase {
        client: String,
        slot: String,
        name: String,
    },
    /// Settings › *Use Okhre's PHP in terminals*.
    SetShim(bool),
    /// Settings › About › *Check for updates*.
    CheckAppUpdate,
    /// Settings › PHP outside sites; "" for the newest.
    SetPhpDefault(String),
    /// A site's id: show the `.okhre.toml` it would write.
    ShareSite(String),
    /// Write it; `force` replaces the one there.
    WriteShared {
        id: String,
        force: bool,
    },
    /// Let a site's `.okhre.toml` commands run, as read (`hash`).
    ApproveShared {
        id: String,
        hash: String,
    },
    /// Work that ran off the loop and came back.
    Done(Done),
}

#[derive(Debug)]
pub enum Done {
    FolderPicked {
        path: PathBuf,
        for_form: bool,
    },
    Saved(Box<ProjectInfo>),
    SaveFailed(ErrorBody),
    Available(Tool, Box<Available>),
    /// A Versions task ended; what to say about it, if anything.
    TaskEnded(Option<NoticeView>),
    /// The hosts file or the certificate store changed.
    SystemChanged,
    FilePicked {
        tool: Tool,
        path: PathBuf,
    },
    /// A setting of an installed version changed; what to say about it.
    Changed(Option<NoticeView>),
    /// The databases panel's list, and the clients found to open them in.
    Databases(Box<Databases>, Vec<String>),
    /// A database was created or dropped: the list is read again.
    DatabasesChanged(String),
    /// The agent answered a run switch.
    RunSet(Tool, String),
    /// The shim's state after a change; None when it could not be read.
    Shim(Option<Box<ShimInfo>>),
    /// Okhre's newest release; None when the check failed.
    AppLatest(Option<Box<AppLatest>>),
}

pub fn spawn(ui: Ui) -> anyhow::Result<mpsc::UnboundedSender<UiCommand>> {
    let (commands_tx, commands) = mpsc::unbounded_channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let back = commands_tx.clone();
    std::thread::Builder::new()
        .name("okhre-backend".to_owned())
        .spawn(move || {
            let backend = Backend {
                ui,
                back,
                state: State::default(),
                agent: AgentView::default(),
                allowed_php: BTreeSet::new(),
                folded_sites: BTreeSet::new(),
                uninstall: None,
            };
            runtime.block_on(backend.run(commands));
        })?;
    Ok(commands_tx)
}

/// What the agent last said about projects, slots, the hosts file and the CA.
#[derive(Default)]
struct AgentView {
    projects: Vec<ProjectInfo>,
    hosts: Option<HostsStatus>,
    tls: Option<TlsStatus>,
    lists: BTreeMap<Tool, SlotList>,
    available: HashMap<Tool, Available>,
    /// The tools *Check for new versions* still waits for.
    checking: BTreeSet<Tool>,
    /// The databases panel's MySQL version, from its last list.
    databases: Option<Databases>,
    rolled_back: Option<RolledBack>,
    dismissed: Vec<NoticeView>,
    /// The saved record of the site being edited.
    editing: Option<ProjectRecord>,
    /// The folder of the Add site form, while its `.okhre.toml` asks for
    /// something: read again after each install or switch.
    suggested: Option<String>,
    task: Option<TaskView>,
    offers: Option<Tool>,
    /// Run switches the agent has not answered yet: they show as flipped,
    /// as the agent may first finish other work.
    switching: BTreeMap<(Tool, String), bool>,
    shim: Option<ShimInfo>,
    /// A shim or default PHP change the agent has not answered yet.
    shim_busy: bool,
    app_latest: Option<AppLatest>,
    update_busy: bool,
}

struct Backend {
    ui: Ui,
    /// For work spawned off the loop to report back.
    back: mpsc::UnboundedSender<UiCommand>,
    state: State,
    agent: AgentView,
    /// Versions › *Allow without a site*, kept in the window's settings.
    allowed_php: BTreeSet<String>,
    /// Sites folded on the Commands page, by id.
    folded_sites: BTreeSet<String>,
    /// What Remove Okhre from Windows listed, until it runs.
    uninstall: Option<UninstallPlan>,
}

struct UninstallPlan {
    root: PathBuf,
    programs: PathBuf,
    found: uninstall::Found,
}

impl Backend {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<UiCommand>) {
        let mut started: Option<Client> = None;
        loop {
            let attempt = match started.take() {
                Some(client) => Ok(client),
                None => connect().await,
            };
            let mut other_version = None;
            match attempt {
                Ok(client) => {
                    if !self.session(client, &mut commands).await {
                        return;
                    }
                }
                Err(ClientError::NotRunning) => {}
                Err(ClientError::Agent(body)) if body.code == ErrorCode::ProtocolMismatch => {
                    other_version = Some(agent_protocol(&body));
                }
                Err(err) => tracing::warn!("cannot connect to the agent: {err}"),
            }
            self.state.clear();
            self.agent = AgentView {
                dismissed: std::mem::take(&mut self.agent.dismissed),
                ..AgentView::default()
            };
            self.push_services();
            self.push_agent_view();
            self.ui.task(None);
            let connection = match other_version {
                None => Connection::Disconnected,
                Some(protocol) if protocol < FIRST_STOPPABLE_PROTOCOL => Connection::OlderAgent,
                Some(_) => Connection::OtherVersion,
            };
            self.ui.connection(connection, String::new());

            let retry = tokio::time::sleep(RETRY);
            tokio::pin!(retry);
            loop {
                tokio::select! {
                    _ = &mut retry => break,
                    command = commands.recv() => match command {
                        None => return,
                        // The banner's button: Restart the agent for another version.
                        Some(UiCommand::StartAgent) => {
                            started = match other_version {
                                None => self.start_agent().await,
                                Some(_) => self.restart_agent().await,
                            };
                            break;
                        }
                        Some(UiCommand::SelectLog(name)) => self.select_log(&name, None).await,
                        Some(UiCommand::ToggleGroup(group)) => {
                            self.state.toggle(&group);
                            self.push_services();
                        }
                        Some(UiCommand::UninstallFind) => self.uninstall_find().await,
                        Some(UiCommand::UninstallRun) => self.uninstall_run(),
                        Some(_) => {}
                    },
                }
            }
        }
    }

    /// Returns false when the window is gone and the thread should end.
    async fn session(
        &mut self,
        mut client: Client,
        commands: &mut mpsc::UnboundedReceiver<UiCommand>,
    ) -> bool {
        let caller = client.caller();
        self.ui
            .connection(Connection::Connected, client.hello().agent_version.clone());
        // Subscribed before the lists are read, so no change falls in between;
        // State::update drops events older than what the list returned.
        let subscribe = Call::Subscribe(Subscribe {
            topics: vec![Topic::Status, Topic::Logs, Topic::Slots, Topic::Projects],
        });
        if let Err(err) = caller.call(subscribe).await {
            self.ui.notice(notice(&err));
            return true;
        }
        if let Err(err) = self.refresh(&caller).await {
            self.ui.notice(notice(&err));
            return true;
        }
        self.refresh_projects(&caller).await;
        self.refresh_slots(&caller).await;
        // Follows the first service until the user picks another.
        let first = self.state.groups().first().map(|group| group.name.clone());
        match (self.state.log_target(), first) {
            (Some(_), _) => self.load_log(&caller).await,
            (None, Some(first)) => self.select_log(&first, Some(&caller)).await,
            (None, None) => {}
        }
        loop {
            tokio::select! {
                event = client.next_event() => match event {
                    None => return true,
                    Some(event) => self.on_event(event, &caller).await,
                },
                command = commands.recv() => match command {
                    None => return false,
                    Some(command) => self.on_command(command, &caller).await,
                },
            }
        }
    }

    async fn on_event(&mut self, event: Event, caller: &Caller) {
        match event {
            Event::StatusChanged(status) => {
                self.state.update(status);
                self.push_services();
                self.push_log();
                self.push_agent_view();
            }
            Event::LogLine { service, line } => {
                self.state.push_line(&service, &line);
                self.push_log();
            }
            Event::EventsDropped { .. } => {
                if let Err(err) = self.refresh(caller).await {
                    self.ui.notice(notice(&err));
                }
                self.refresh_projects(caller).await;
                self.refresh_slots(caller).await;
            }
            Event::ProjectChanged { .. } => {
                // A removed or disabled project's processes are gone, and no
                // event says so. Projects first: they name the processes' rows.
                self.refresh_projects(caller).await;
                if let Err(err) = self.refresh(caller).await {
                    self.ui.notice(notice(&err));
                }
            }
            Event::HostsOutOfSync { .. } => {
                self.refresh_projects(caller).await;
            }
            Event::SlotChanged { .. } | Event::SlotUpdated { .. } => {
                // A removed slot's service is gone by now, and no event says so.
                if let Err(err) = self.refresh(caller).await {
                    self.ui.notice(notice(&err));
                }
                self.refresh_slots(caller).await;
                self.refresh_projects(caller).await;
            }
            Event::SlotUpdateRolledBack { tool, from, to, .. } => {
                self.agent.rolled_back = Some(RolledBack {
                    title: tool_title(tool, &to),
                    from,
                });
                self.refresh_slots(caller).await;
            }
            Event::BuildCheck { .. } => {
                if let Some(task) = &mut self.agent.task
                    && matches!(task.code, "installing" | "updating" | "saving_data")
                {
                    task.code = "checking_build";
                    task.received = 0;
                    task.total = None;
                    self.ui.task(Some(task.clone()));
                }
            }
            Event::DownloadProgress {
                received, total, ..
            } => {
                if let Some(task) = &mut self.agent.task {
                    task.received = received;
                    task.total = total;
                    self.ui.task(Some(task.clone()));
                }
            }
            Event::SavingData { .. } => {
                if let Some(task) = &mut self.agent.task
                    && task.code == "updating"
                {
                    task.code = "saving_data";
                    task.received = 0;
                    task.total = None;
                    self.ui.task(Some(task.clone()));
                }
            }
            // A process's exit code also comes with its status, which the
            // log shows.
            Event::PortReassigned { .. }
            | Event::ServiceFailed { .. }
            | Event::LogWarning { .. } => {}
        }
    }

    async fn on_command(&mut self, command: UiCommand, caller: &Caller) {
        match command {
            UiCommand::Act { action, target } => {
                let target = Target { name: target };
                let call = match action {
                    Action::Start => Call::ServiceStart(target),
                    Action::Stop => Call::ServiceStop(target),
                    Action::Restart => Call::ServiceRestart(target),
                };
                self.spawn_call(caller, call, None);
            }
            UiCommand::SelectLog(name) => self.select_log(&name, Some(caller)).await,
            UiCommand::ToggleGroup(group) => {
                self.state.toggle(&group);
                self.push_services();
            }
            UiCommand::ToggleCommands(site) => {
                if !self.folded_sites.remove(&site) {
                    self.folded_sites.insert(site);
                }
                self.push_agent_view();
            }
            UiCommand::StartAgent => {}
            UiCommand::RefreshLoad => {
                if let Ok(services) = caller.call(Call::StatusList).await.and_then(parse)
                    && self.state.replace_if_changed(services)
                {
                    self.push_services();
                    self.push_log();
                }
            }
            UiCommand::PickFolder { title, for_form } => self.pick_folder(title, for_form),
            UiCommand::NewSite => {
                self.agent.editing = None;
                self.agent.suggested = None;
                let blank = FormData {
                    tls: true,
                    ..FormData::default()
                };
                self.ui.open_form(blank, presets(""), self.php_slots());
            }
            UiCommand::EditSite(id) => self.edit_site(&id),
            UiCommand::SaveSite(data) => self.save_site(caller, &data),
            UiCommand::SetSiteEnabled(id, on) => {
                let id = ProjectId { id };
                let call = if on {
                    Call::ProjectEnable(id)
                } else {
                    Call::ProjectDisable(id)
                };
                self.spawn_call(caller, call, None);
            }
            UiCommand::SaveProcess {
                project,
                original,
                name,
                cmd,
                cwd,
                autostart,
                restart,
            } => {
                let process = ProcessRecord {
                    name: name.trim().to_owned(),
                    cmd: cmd.trim().to_owned(),
                    autostart,
                    restart: match restart.as_str() {
                        "always" => RestartPolicy::Always,
                        "never" => RestartPolicy::Never,
                        _ => RestartPolicy::OnFailure,
                    },
                    cwd: Some(cwd.trim().to_owned()).filter(|cwd| !cwd.is_empty()),
                    env: BTreeMap::new(),
                };
                self.save_process(caller, &project, &original, process);
            }
            UiCommand::RemoveProcess { project, name } => {
                if let Some(mut processes) = self.processes_of(&project) {
                    processes.retain(|process| process.name != name);
                    let call = set_processes(project, processes);
                    self.spawn_call(caller, call, None);
                }
            }
            UiCommand::SaveSchedule {
                project,
                edited,
                when,
                time,
                weekday,
                cron,
                cmd,
            } => {
                self.save_schedule(
                    caller,
                    &project,
                    edited,
                    &[&when, &time, &weekday, &cron],
                    &cmd,
                );
            }
            UiCommand::RemoveSchedule { project, index } => {
                if let Some(mut schedules) = self.schedules_of(&project)
                    && index < schedules.len()
                {
                    schedules.remove(index);
                    let call = set_schedules(project, schedules);
                    self.spawn_call(caller, call, None);
                }
            }
            UiCommand::RunSchedule { project, index } => {
                let call = Call::ScheduleRun(ScheduleRun { project, index });
                self.spawn_call(caller, call, None);
            }
            UiCommand::RemoveSite(id) => {
                self.spawn_call(caller, Call::ProjectRemove(ProjectId { id }), None);
            }
            UiCommand::Eject(id, eject) => {
                let id = ProjectId { id };
                let call = if eject {
                    Call::ProjectEject(id)
                } else {
                    Call::ProjectUneject(id)
                };
                self.spawn_call(caller, call, None);
            }
            UiCommand::UpdateHosts => self.update_hosts(false),
            UiCommand::ClearHosts => self.update_hosts(true),
            UiCommand::Trust => self.trust(),
            UiCommand::Untrust => self.untrust(),
            UiCommand::UninstallFind => self.uninstall_find().await,
            UiCommand::UninstallRun => self.uninstall_run(),
            UiCommand::Rescan => {
                self.start_task("rescanning", String::new());
                self.spawn_task(caller, Call::SlotRescan, rescanned_result);
            }
            UiCommand::DismissStatus(shown) => {
                if shown.code == "slot_rolled_back" {
                    self.agent.rolled_back = None;
                } else {
                    self.agent.dismissed.push(shown);
                }
                self.push_status_notice();
            }
            UiCommand::CheckUpdates => {
                let installed: BTreeSet<Tool> = self
                    .agent
                    .lists
                    .iter()
                    .filter(|(_, list)| !list.slots.is_empty())
                    .map(|(tool, _)| *tool)
                    .collect();
                if installed.is_empty() {
                    let nothing = NoticeView::new("nothing_installed", "", "");
                    self.ui.versions_result(Some(nothing));
                    return;
                }
                self.start_task("checking", String::new());
                self.agent.checking.clone_from(&installed);
                for tool in installed {
                    self.fetch_available(caller, tool);
                }
            }
            UiCommand::ShowOffers(tool) => {
                self.agent.offers = Some(tool);
                self.ui.offers(Vec::new());
                self.start_task("loading_offers", String::new());
                self.fetch_available(caller, tool);
            }
            UiCommand::Install {
                tool,
                version,
                unverified,
            } => {
                // Empty: the newest, from the Add site form.
                let title = if version.is_empty() {
                    crate::view::tool_label(tool).to_owned()
                } else {
                    tool_title(tool, &version)
                };
                self.start_task("installing", title.clone());
                let call = Call::SlotInstall(SlotInstall {
                    tool,
                    version: (!version.is_empty()).then(|| version.clone()),
                    file: None,
                    unverified,
                });
                let ask = Unverified {
                    title,
                    tool: view_tool(tool),
                    target: version,
                };
                self.spawn_task_asking(caller, call, installed_result, Some(ask));
            }
            UiCommand::InstallFile { tool, title } => self.pick_file(tool, title),
            UiCommand::UpdateSlot { tool, slot } => {
                self.start_task("updating", tool_title(tool, &slot));
                let call = Call::SlotUpdate(SlotParams {
                    tool,
                    slot,
                    unverified: false,
                    delete_data: false,
                });
                self.spawn_task(caller, call, updated_result);
            }
            UiCommand::Rollback { tool, slot } => {
                self.start_task("rolling_back", tool_title(tool, &slot));
                let call = Call::SlotRollback(SlotParams {
                    tool,
                    slot,
                    unverified: false,
                    delete_data: false,
                });
                self.spawn_task(caller, call, rolled_back_result);
            }
            UiCommand::RemoveSlot {
                tool,
                slot,
                delete_data,
            } => {
                let title = tool_title(tool, &slot);
                self.start_task("removing", title.clone());
                let call = Call::SlotRemove(SlotParams {
                    tool,
                    slot,
                    unverified: false,
                    delete_data,
                });
                self.spawn_task(caller, call, move |value| {
                    let kept = parse::<SlotRemoved>(value).ok().and_then(|removed| {
                        removed
                            .warnings
                            .into_iter()
                            .find(|warning| warning.code == WarningCode::DataKept)
                    });
                    Some(match kept {
                        Some(warning) => NoticeView::new(
                            "slot_removed_data_kept",
                            &title,
                            &param_text(&warning.params, "path"),
                        ),
                        None => NoticeView::new("slot_removed", &title, ""),
                    })
                });
            }
            UiCommand::UseNginx(slot) => {
                self.start_task("switching_nginx", slot.clone());
                let call = Call::NginxUse(NginxUse { slot });
                self.spawn_task(caller, call, |value| {
                    let selected: NginxSelected = parse(value).ok()?;
                    Some(NoticeView::new("nginx_selected", &selected.slot, ""))
                });
            }
            UiCommand::AllowedPhp(slots) => {
                self.allowed_php = slots.into_iter().collect();
                self.push_slots();
            }
            UiCommand::AllowPhp { slot, on } => {
                let title = tool_title(Tool::Php, &slot);
                let runs = self
                    .sections()
                    .iter()
                    .flat_map(|(_, rows)| rows)
                    .any(|row| {
                        row.tool == Tool::Php
                            && row.slot == slot
                            && row.pool.is_some_and(|pool| pool.run)
                    });
                if on {
                    self.allowed_php.insert(slot);
                } else {
                    self.allowed_php.remove(&slot);
                    if runs {
                        self.agent
                            .switching
                            .insert((Tool::Php, slot.clone()), false);
                        let call = Call::ServiceSetRun(ServiceSetRun {
                            tool: Tool::Php,
                            slot: Some(slot.clone()),
                            run: false,
                        });
                        self.spawn_call(caller, call, Some(Done::RunSet(Tool::Php, slot)));
                    }
                }
                let code = if on { "allow_php_on" } else { "allow_php_off" };
                self.ui
                    .versions_result(Some(NoticeView::new(code, &title, "")));
                self.push_slots();
            }
            UiCommand::Xdebug {
                slot,
                on,
                unverified,
            } => self.set_xdebug(caller, slot, on, unverified),
            UiCommand::SavePool {
                slot,
                min,
                max,
                idle,
            } => self.save_pool(caller, slot, &min, &max, &idle),
            UiCommand::SetRun { tool, slot, on } => {
                self.agent.switching.insert((tool, slot.clone()), on);
                self.push_services();
                let call = Call::ServiceSetRun(ServiceSetRun {
                    tool,
                    slot: (!slot.is_empty()).then(|| slot.clone()),
                    run: on,
                });
                self.spawn_call(caller, call, Some(Done::RunSet(tool, slot)));
            }
            UiCommand::ShowConnection {
                tool,
                slot,
                database,
            } => self.show_connection(tool, slot, &database),
            UiCommand::SetShim(on) => self.change_shim(caller, Call::ShimSet(ShimSet { on })),
            UiCommand::CheckAppUpdate => self.check_app_update(caller),
            UiCommand::SetPhpDefault(slot) => {
                let slot = (!slot.is_empty()).then_some(slot);
                self.change_shim(caller, Call::PhpSetDefault(PhpSetDefault { slot }));
            }
            UiCommand::ShareSite(id) => {
                let call = Call::ProjectInit(ProjectInit {
                    id: id.clone(),
                    ..ProjectInit::default()
                });
                match caller.call(call).await.and_then(parse::<InitResult>) {
                    Ok(init) => {
                        let title = self
                            .agent
                            .projects
                            .iter()
                            .find(|info| info.id == id)
                            .and_then(|info| info.project.as_ref())
                            .and_then(|record| record.name.clone())
                            .unwrap_or_else(|| id.clone());
                        self.ui.open_share(id, title, init);
                    }
                    Err(err) => self.ui.notice(notice(&err)),
                }
            }
            UiCommand::WriteShared { id, force } => {
                let call = Call::ProjectInit(ProjectInit {
                    id,
                    write: true,
                    force,
                });
                let caller = caller.clone();
                let ui = self.ui.clone();
                let back = self.back.clone();
                tokio::spawn(async move {
                    match caller.call(call).await {
                        Ok(_) => {
                            ui.close_panel();
                            let _ = back.send(UiCommand::Done(Done::SystemChanged));
                        }
                        Err(err) => ui.panel_notice(notice(&err)),
                    }
                });
            }
            UiCommand::ApproveShared { id, hash } => {
                let call = Call::ProjectApprove(ProjectApprove { id, hash });
                let caller = caller.clone();
                let ui = self.ui.clone();
                let back = self.back.clone();
                tokio::spawn(async move {
                    match caller.call(call).await {
                        Ok(_) => {
                            ui.close_panel();
                            let _ = back.send(UiCommand::Done(Done::SystemChanged));
                        }
                        Err(err) => ui.panel_notice(notice(&err)),
                    }
                });
            }
            UiCommand::OpenDatabases(slot) => {
                self.ui
                    .open_databases(tool_title(Tool::Mysql, &slot), slot.clone());
                self.list_databases(caller, slot);
            }
            UiCommand::CreateDatabase { slot, name } => {
                let call = Call::DbCreate(DbName {
                    slot: Some(slot.clone()),
                    name,
                });
                self.spawn_db_change(caller, call, slot);
            }
            UiCommand::DropDatabase { slot, name } => {
                let call = Call::DbDrop(DbName {
                    slot: Some(slot.clone()),
                    name,
                });
                self.spawn_db_change(caller, call, slot);
            }
            UiCommand::OpenDatabase { client, slot, name } => {
                let port = self
                    .agent
                    .databases
                    .as_ref()
                    .filter(|databases| databases.slot == slot)
                    .map(|databases| databases.port);
                if let Some(port) = port {
                    self.open_database(&client, port, name);
                }
            }
            UiCommand::Done(done) => self.on_done(done, caller).await,
        }
    }

    async fn on_done(&mut self, done: Done, caller: &Caller) {
        match done {
            Done::FolderPicked { path, for_form } => {
                let path = path.to_string_lossy().into_owned();
                if for_form {
                    self.ui.set_form_path(path);
                    return;
                }
                let call = Call::ProjectSuggest(okhre_proto::PathParams { path: path.clone() });
                match caller.call(call).await.and_then(parse::<Suggestion>) {
                    Ok(suggestion) => {
                        let record = &suggestion.project;
                        self.agent.editing = None;
                        self.ui.open_form(
                            FormData::from_record(record, false),
                            presets(&record.preset),
                            self.php_slots(),
                        );
                        self.agent.suggested = None;
                        if let Some(shared) = suggestion.shared {
                            if !suggestion.needs.is_empty() {
                                self.agent.suggested = Some(path);
                            }
                            self.ui.form_shared(shared, suggestion.needs);
                        }
                    }
                    Err(err) => {
                        self.ui.set_form_path(path);
                        self.ui.form_error(form::Field::Path, notice(&err));
                    }
                }
            }
            Done::Saved(info) => {
                self.ui.close_form();
                self.agent.editing = None;
                self.agent.suggested = None;
                if let Some(warning) = info
                    .warnings
                    .iter()
                    .find(|warning| warning.code == WarningCode::FolderInUse)
                {
                    self.ui.notice(warning_notice(warning));
                }
                let missing = info
                    .warnings
                    .iter()
                    .find(|warning| warning.code == WarningCode::HostsOutOfSync)
                    .map(|warning| param_text(&warning.params, "missing"));
                if let Some(missing) = missing {
                    self.ui.ask("update_hosts", missing);
                }
                self.refresh_projects(caller).await;
            }
            Done::SaveFailed(body) => {
                self.ui
                    .form_error(form::field_of(&body), agent_notice(&body));
            }
            Done::Available(tool, available) => {
                self.agent.available.insert(tool, *available);
                self.agent.checking.remove(&tool);
                let code = self.agent.task.as_ref().map(|task| task.code);
                if code == Some("loading_offers") {
                    self.end_task();
                } else if code == Some("checking") && self.agent.checking.is_empty() {
                    self.end_task();
                    let rows: Vec<_> = self
                        .sections()
                        .into_iter()
                        .flat_map(|(_, rows)| rows)
                        .collect();
                    let (code, first) = versions::check_outcome(&rows);
                    self.ui
                        .versions_result(Some(NoticeView::new(code, &first, "")));
                }
                self.push_slots();
            }
            Done::TaskEnded(result) => {
                self.end_task();
                self.refresh_slots(caller).await;
                self.refresh_projects(caller).await;
                self.refresh_needs(caller, result.clone()).await;
                self.ui.versions_result(result);
            }
            Done::SystemChanged => self.refresh_projects(caller).await,
            Done::FilePicked { tool, path } => {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.start_task("installing", name);
                let call = Call::SlotInstall(SlotInstall {
                    tool,
                    version: None,
                    file: Some(path.to_string_lossy().into_owned()),
                    unverified: false,
                });
                self.spawn_task(caller, call, installed_result);
            }
            Done::Changed(result) => {
                self.refresh_slots(caller).await;
                if result.is_some() {
                    self.ui.versions_result(result);
                }
            }
            Done::Databases(databases, clients) => {
                self.ui.databases(databases.databases.clone(), clients);
                self.agent.databases = Some(*databases);
            }
            Done::DatabasesChanged(slot) => self.list_databases(caller, slot),
            Done::RunSet(tool, slot) => {
                self.agent.switching.remove(&(tool, slot));
                self.push_services();
                self.refresh_needs(caller, None).await;
            }
            Done::Shim(info) => {
                if let Some(info) = info {
                    self.agent.shim = Some(*info);
                }
                self.agent.shim_busy = false;
                self.push_terminals();
            }
            Done::AppLatest(info) => {
                if let Some(info) = info {
                    self.agent.app_latest = Some(*info);
                }
                self.agent.update_busy = false;
                self.push_app_update();
            }
        }
    }

    /// What the Add site form's `.okhre.toml` still asks for.
    async fn refresh_needs(&mut self, caller: &Caller, note: Option<NoticeView>) {
        let Some(path) = self.agent.suggested.clone() else {
            return;
        };
        let call = Call::ProjectSuggest(okhre_proto::PathParams { path });
        if let Ok(suggestion) = caller.call(call).await.and_then(parse::<Suggestion>) {
            if suggestion.needs.is_empty() {
                self.agent.suggested = None;
            }
            self.ui.form_needs(suggestion.needs, note);
        }
    }

    /// Sends a change to the shim or the default PHP, then reads the shim's
    /// state again; an error becomes a notice.
    fn change_shim(&mut self, caller: &Caller, call: Call) {
        self.agent.shim_busy = true;
        self.push_terminals();
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            if let Err(err) = caller.call(call).await {
                ui.notice(notice(&err));
            }
            let info = caller
                .call(Call::ShimStatus)
                .await
                .and_then(parse::<ShimInfo>)
                .ok()
                .map(Box::new);
            let _ = back.send(UiCommand::Done(Done::Shim(info)));
        });
    }

    /// Asks for Okhre's newest release; an error becomes a notice.
    fn check_app_update(&mut self, caller: &Caller) {
        if self.agent.update_busy {
            return;
        }
        self.agent.update_busy = true;
        self.push_app_update();
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            let info = match caller
                .call(Call::AppLatest)
                .await
                .and_then(parse::<AppLatest>)
            {
                Ok(info) => Some(Box::new(info)),
                Err(err) => {
                    ui.notice(notice(&err));
                    None
                }
            };
            let _ = back.send(UiCommand::Done(Done::AppLatest(info)));
        });
    }

    fn push_app_update(&self) {
        self.ui
            .app_update(self.agent.app_latest.clone(), self.agent.update_busy);
    }

    fn push_terminals(&self) {
        self.ui.terminals(TerminalsView {
            info: self.agent.shim.clone(),
            busy: self.agent.shim_busy,
            php_slots: self.php_slots(),
        });
    }

    /// Runs `call` without blocking events; an error becomes a notice, and
    /// `then` comes back to the loop either way.
    fn spawn_call(&self, caller: &Caller, call: Call, then: Option<Done>) {
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            if let Err(err) = caller.call(call).await {
                ui.notice(notice(&err));
            }
            if let Some(then) = then {
                let _ = back.send(UiCommand::Done(then));
            }
        });
    }

    /// Runs a Versions task; `outcome` turns its answer into the line the
    /// page shows, and an error becomes a notice.
    fn spawn_task<F>(&self, caller: &Caller, call: Call, outcome: F)
    where
        F: FnOnce(Value) -> Option<NoticeView> + Send + 'static,
    {
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            let result = match caller.call(call).await {
                Ok(value) => outcome(value),
                Err(err) => {
                    ui.notice(notice(&err));
                    None
                }
            };
            let _ = back.send(UiCommand::Done(Done::TaskEnded(result)));
        });
    }

    /// As [`Backend::spawn_task`]; a refusal for want of a checksum or a
    /// signature becomes a question that retries as unverified.
    fn spawn_task_asking<F>(&self, caller: &Caller, call: Call, outcome: F, ask: Option<Unverified>)
    where
        F: FnOnce(Value) -> Option<NoticeView> + Send + 'static,
    {
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            let result = match caller.call(call).await {
                Ok(value) => outcome(value),
                Err(ClientError::Agent(body))
                    if let Some(ask) = ask
                        && let Some(code) = unverified_question(body.code) =>
                {
                    ui.ask_about(code, ask.title, ask.tool, ask.target);
                    None
                }
                Err(err) => {
                    ui.notice(notice(&err));
                    None
                }
            };
            let _ = back.send(UiCommand::Done(Done::TaskEnded(result)));
        });
    }

    /// Runs a call that changes an installed version's settings, not a
    /// task: the page stays usable meanwhile.
    fn spawn_change<F>(&self, caller: &Caller, call: Call, outcome: F)
    where
        F: FnOnce(Value) -> Option<NoticeView> + Send + 'static,
    {
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            let result = match caller.call(call).await {
                Ok(value) => outcome(value),
                Err(err) => {
                    ui.notice(notice(&err));
                    None
                }
            };
            let _ = back.send(UiCommand::Done(Done::Changed(result)));
        });
    }

    /// On can download Xdebug, so it shows as a task.
    fn set_xdebug(&mut self, caller: &Caller, slot: String, on: bool, unverified: bool) {
        let title = tool_title(Tool::Php, &slot);
        let call = Call::PhpXdebug(PhpXdebug {
            slot: slot.clone(),
            enabled: on,
            unverified,
        });
        let outcome = {
            let title = title.clone();
            move |value| {
                let set: XdebugSet = parse(value).ok()?;
                Some(match set.version {
                    Some(version) if set.enabled => NoticeView::new("xdebug_on", &title, &version),
                    _ => NoticeView::new("xdebug_off", &title, ""),
                })
            }
        };
        if !on {
            self.spawn_change(caller, call, outcome);
            return;
        }
        self.start_task("xdebug", title.clone());
        let ask = Unverified {
            title,
            tool: String::new(),
            target: slot,
        };
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            let result = match caller.call(call).await {
                Ok(value) => outcome(value),
                Err(ClientError::Agent(body)) if body.code == ErrorCode::ChecksumUnavailable => {
                    ui.ask_about("xdebug_unverified", ask.title, ask.tool, ask.target);
                    None
                }
                Err(err) => {
                    ui.notice(notice(&err));
                    None
                }
            };
            let _ = back.send(UiCommand::Done(Done::TaskEnded(result)));
        });
    }

    fn processes_of(&self, project: &str) -> Option<Vec<ProcessRecord>> {
        self.agent
            .projects
            .iter()
            .find(|info| info.id == project)
            .and_then(|info| info.project.as_ref())
            .map(|record| record.processes.clone())
    }

    /// Checked here first, so the panel can say what is wrong in plain words.
    /// An edited process keeps its place and its environment.
    fn save_process(
        &self,
        caller: &Caller,
        project: &str,
        original: &str,
        mut process: ProcessRecord,
    ) {
        let Some(mut processes) = self.processes_of(project) else {
            return;
        };
        let edited = processes
            .iter()
            .position(|other| !original.is_empty() && other.name == original);
        if let Some(at) = edited {
            let old = processes.remove(at);
            process.env = old.env;
        }
        if !okhre_core::process::valid_name(&process.name) {
            self.ui
                .panel_notice(NoticeView::new("process_name_invalid", "", ""));
            return;
        }
        if processes
            .iter()
            .any(|other| other.name.eq_ignore_ascii_case(&process.name))
        {
            let site = self
                .agent
                .projects
                .iter()
                .find(|info| info.id == project)
                .and_then(|info| info.project.as_ref()?.name.clone())
                .unwrap_or_else(|| project.to_owned());
            self.ui
                .panel_notice(NoticeView::new("process_name_taken", &site, &process.name));
            return;
        }
        match edited {
            Some(at) => processes.insert(at, process),
            None => processes.push(process),
        }
        let call = set_processes(project.to_owned(), processes);
        let caller = caller.clone();
        let ui = self.ui.clone();
        tokio::spawn(async move {
            match caller.call(call).await {
                Ok(_) => ui.close_panel(),
                Err(err) => ui.panel_notice(notice(&err)),
            }
        });
    }

    fn schedules_of(&self, project: &str) -> Option<Vec<ScheduleRecord>> {
        self.agent
            .projects
            .iter()
            .find(|info| info.id == project)
            .and_then(|info| info.project.as_ref())
            .map(|record| record.schedules.clone())
    }

    /// `choice` is the panel's When, time, weekday and typed cron line.
    /// Checked here first, so the panel can say what is wrong in plain words.
    fn save_schedule(
        &self,
        caller: &Caller,
        project: &str,
        edited: Option<usize>,
        choice: &[&str; 4],
        cmd: &str,
    ) {
        let [when, time, weekday, cron] = *choice;
        let cron = match crate::schedules::line(when, time, weekday, cron) {
            Ok(cron) => cron,
            Err(code) => {
                self.ui.panel_notice(NoticeView::new(code, "", ""));
                return;
            }
        };
        let cmd = cmd.trim();
        if cmd.is_empty() {
            self.ui
                .panel_notice(NoticeView::new("schedule_cmd_empty", "", ""));
            return;
        }
        let Some(mut schedules) = self.schedules_of(project) else {
            return;
        };
        let schedule = ScheduleRecord {
            cron,
            cmd: cmd.to_owned(),
        };
        match edited.and_then(|at| schedules.get_mut(at)) {
            Some(old) => *old = schedule,
            None => schedules.push(schedule),
        }
        let call = set_schedules(project.to_owned(), schedules);
        let caller = caller.clone();
        let ui = self.ui.clone();
        tokio::spawn(async move {
            match caller.call(call).await {
                Ok(_) => ui.close_panel(),
                Err(err) => ui.panel_notice(notice(&err)),
            }
        });
    }

    fn save_pool(&self, caller: &Caller, slot: String, min: &str, max: &str, idle: &str) {
        let Some((min, max, idle)) = versions::pool_numbers(min, max, idle) else {
            self.ui
                .panel_notice(NoticeView::new("pool_number_invalid", "", ""));
            return;
        };
        let title = tool_title(Tool::Php, &slot);
        let call = Call::PhpSetPool(PhpSetPool {
            slot,
            min: Some(min),
            max: Some(max),
            idle: Some(idle),
            run: None,
        });
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            match caller.call(call).await.and_then(parse::<PoolSettings>) {
                Ok(pool) => {
                    ui.close_panel();
                    let range = format!("{}–{}", pool.min, pool.max);
                    let saved = NoticeView::new("pool_saved", &title, &range);
                    let _ = back.send(UiCommand::Done(Done::Changed(Some(saved))));
                }
                Err(err) => ui.panel_notice(notice(&err)),
            }
        });
    }

    /// From the port the service has now.
    fn show_connection(&self, tool: Tool, slot: String, database: &str) {
        let name = match tool {
            Tool::Mysql | Tool::Redis => format!("{}-{slot}", crate::view::tool_name(tool)),
            _ => crate::view::tool_name(tool).to_owned(),
        };
        let groups = self.state.groups();
        let Some(group) = groups.iter().find(|group| group.name == name) else {
            return;
        };
        let port = group.ports.0;
        let details = match tool {
            Tool::Mysql => connection::mysql(port, database),
            Tool::Redis => connection::redis(port),
            Tool::Mailpit => connection::mailpit(port),
            Tool::Rustfs => connection::rustfs(port),
            Tool::Php | Tool::Nginx | Tool::Composer => return,
        };
        self.ui.show_connection(
            group.title.clone(),
            tool,
            slot,
            details,
            database.to_owned(),
        );
    }

    fn list_databases(&self, caller: &Caller, slot: String) {
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            let call = Call::DbList(DbSlot { slot: Some(slot) });
            match caller.call(call).await.and_then(parse::<Databases>) {
                Ok(list) => {
                    let clients = tokio::task::spawn_blocking(databases::clients_found)
                        .await
                        .unwrap_or_default();
                    let _ = back.send(UiCommand::Done(Done::Databases(Box::new(list), clients)));
                }
                Err(err) => ui.panel_notice(notice(&err)),
            }
        });
    }

    fn spawn_db_change(&self, caller: &Caller, call: Call, slot: String) {
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            if let Err(err) = caller.call(call).await {
                ui.panel_notice(notice(&err));
            }
            let _ = back.send(UiCommand::Done(Done::DatabasesChanged(slot)));
        });
    }

    fn open_database(&self, client: &str, port: u16, name: String) {
        let ui = self.ui.clone();
        let client = client.to_owned();
        tokio::task::spawn_blocking(move || {
            if let Err(detail) = databases::open(&client, port, &name) {
                ui.panel_notice(NoticeView::new("client_start_failed", &client, &detail));
            }
        });
    }

    fn fetch_available(&self, caller: &Caller, tool: Tool) {
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            let call = Call::SlotAvailable(ToolParams { tool });
            match caller.call(call).await.and_then(parse::<Available>) {
                Ok(available) => {
                    let _ = back.send(UiCommand::Done(Done::Available(tool, Box::new(available))));
                }
                Err(err) => {
                    ui.notice(notice(&err));
                    let _ = back.send(UiCommand::Done(Done::TaskEnded(None)));
                }
            }
        });
    }

    fn start_task(&mut self, code: &'static str, first: String) {
        let task = TaskView {
            code,
            first,
            received: 0,
            total: None,
        };
        self.ui.task(Some(task.clone()));
        self.ui.versions_result(None);
        self.agent.task = Some(task);
    }

    fn end_task(&mut self) {
        self.agent.task = None;
        self.ui.task(None);
    }

    /// The dialog blocks, so it runs on a thread of its own.
    fn pick_folder(&self, title: String, for_form: bool) {
        let back = self.back.clone();
        let ui = self.ui.clone();
        let spawned = std::thread::Builder::new()
            .name("okhre-folder-picker".to_owned())
            .spawn(move || match okhre_platform::dialog::pick_folder(&title) {
                Ok(Some(path)) => {
                    let _ = back.send(UiCommand::Done(Done::FolderPicked { path, for_form }));
                }
                Ok(None) => {}
                Err(err) => ui.notice(NoticeView::new(
                    "folder_picker_failed",
                    &err.to_string(),
                    "",
                )),
            });
        if let Err(err) = spawned {
            self.ui.notice(NoticeView::new(
                "folder_picker_failed",
                &err.to_string(),
                "",
            ));
        }
    }

    /// Like the folder picker, on a thread of its own.
    fn pick_file(&self, tool: Tool, title: String) {
        let back = self.back.clone();
        let ui = self.ui.clone();
        let spawned = std::thread::Builder::new()
            .name("okhre-file-picker".to_owned())
            .spawn(
                move || match okhre_platform::dialog::pick_download(&title) {
                    Ok(Some(path)) => {
                        let _ = back.send(UiCommand::Done(Done::FilePicked { tool, path }));
                    }
                    Ok(None) => {}
                    Err(err) => {
                        ui.notice(NoticeView::new("file_picker_failed", &err.to_string(), ""))
                    }
                },
            );
        if let Err(err) = spawned {
            self.ui
                .notice(NoticeView::new("file_picker_failed", &err.to_string(), ""));
        }
    }

    fn edit_site(&mut self, id: &str) {
        let Some(record) = self
            .agent
            .projects
            .iter()
            .find(|info| info.id == id)
            .and_then(|info| info.project.clone())
        else {
            return;
        };
        self.ui.open_form(
            FormData::from_record(&record, true),
            presets(&record.preset),
            self.php_slots(),
        );
        self.agent.editing = Some(record);
    }

    /// Adds or updates the site; an added one's `.okhre.toml` commands are
    /// then approved when the form says so.
    fn save_site(&mut self, caller: &Caller, data: &FormData) {
        let call = match (&self.agent.editing, data.editing) {
            (Some(saved), true) => data.update(saved).map(Call::ProjectUpdate),
            _ => data.record().map(Call::ProjectAdd),
        };
        let call = match call {
            Ok(call) => call,
            Err(field) => {
                self.ui
                    .form_error(field, NoticeView::new("proxy_port_invalid", "", ""));
                return;
            }
        };
        self.ui.saving(true);
        let approve = data.approve.clone();
        let caller = caller.clone();
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::spawn(async move {
            let done = match caller.call(call).await.and_then(parse::<ProjectInfo>) {
                Ok(info) => match approve {
                    Some(hash) => {
                        let call = Call::ProjectApprove(ProjectApprove {
                            id: info.id.clone(),
                            hash,
                        });
                        match caller.call(call).await.and_then(parse::<ProjectInfo>) {
                            Ok(approved) => Done::Saved(Box::new(approved)),
                            Err(err) => {
                                ui.notice(notice(&err));
                                Done::Saved(Box::new(info))
                            }
                        }
                    }
                    None => Done::Saved(Box::new(info)),
                },
                Err(ClientError::Agent(body)) => Done::SaveFailed(body),
                Err(err) => {
                    ui.saving(false);
                    ui.notice(notice(&err));
                    return;
                }
            };
            let _ = back.send(UiCommand::Done(done));
        });
    }

    /// Starts `okhre-helper.exe` through the UAC prompt, like `okhre hosts sync`.
    /// Starts okhre-helper elevated: it writes the block, or removes it
    /// with `clear`.
    fn update_hosts(&self, clear: bool) {
        let Some(root) = self.agent.hosts.as_ref().map(|hosts| hosts.root.clone()) else {
            return;
        };
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(problem) = run_helper(&root, clear) {
                ui.notice(problem);
            }
            let _ = back.send(UiCommand::Done(Done::SystemChanged));
        });
    }

    /// Adds the CA to the current user's root store; Windows asks to confirm.
    fn trust(&self) {
        let Some(path) = self.agent.tls.as_ref().map(|tls| tls.ca_cert.clone()) else {
            return;
        };
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::task::spawn_blocking(move || {
            let der = std::fs::read_to_string(&path)
                .map_err(|err| err.to_string())
                .and_then(|text| {
                    okhre_core::certs::pem_to_der(&text)
                        .ok_or_else(|| format!("{path} holds no certificate"))
                });
            let problem = match der {
                Err(detail) => Some(NoticeView::new("trust_failed", &detail, "")),
                Ok(der) => match okhre_platform::certstore::add_user_root(&der) {
                    Ok(()) => None,
                    Err(okhre_platform::PlatformError::Cancelled) => {
                        Some(NoticeView::new("trust_cancelled", "", ""))
                    }
                    Err(err) => Some(NoticeView::new("trust_failed", &err.to_string(), "")),
                },
            };
            if let Some(problem) = problem {
                ui.notice(problem);
            }
            let _ = back.send(UiCommand::Done(Done::SystemChanged));
        });
    }

    /// Like `okhre tls untrust`: every root named as Okhre's CA, and the CA
    /// in use when it is Okhre's own; an imported mkcert CA stays.
    fn untrust(&self) {
        let own = self
            .agent
            .tls
            .as_ref()
            .filter(|tls| tls.ca_exists && !tls.imported_from_mkcert)
            .map(|tls| tls.ca_cert.clone());
        let ui = self.ui.clone();
        let back = self.back.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(problem) = untrust_all(own.as_deref()) {
                ui.notice(problem);
            }
            let _ = back.send(UiCommand::Done(Done::SystemChanged));
        });
    }

    /// The running agent's root, else the one this window would start.
    async fn uninstall_find(&mut self) {
        let programs = match std::env::current_exe() {
            Ok(exe) => exe.parent().map(PathBuf::from).unwrap_or(exe),
            Err(err) => {
                self.ui.uninstall(UninstallView::failed(err.to_string()));
                return;
            }
        };
        let agent = !matches!(
            connect().await,
            Err(ClientError::NotRunning | ClientError::NotOurs)
        );
        let root = match self.agent.hosts.as_ref().map(|hosts| hosts.root.clone()) {
            Some(root) if agent => PathBuf::from(root),
            _ => match agent_root(None, &programs) {
                Ok(root) => root,
                Err(err) => {
                    self.ui.uninstall(UninstallView::failed(err.to_string()));
                    return;
                }
            },
        };
        let (look_root, look_programs) = (root.clone(), programs.clone());
        let found = tokio::task::spawn_blocking(move || {
            uninstall::find(&look_root, &look_programs, agent).map_err(|err| err.to_string())
        })
        .await
        .unwrap_or_else(|err| Err(err.to_string()));
        match found {
            Ok(found) => {
                self.ui.uninstall(UninstallView::asking(&found, &root));
                self.uninstall = Some(UninstallPlan {
                    root,
                    programs,
                    found,
                });
            }
            Err(detail) => self.ui.uninstall(UninstallView::failed(detail)),
        }
    }

    /// Each item in turn, the dialog following along; the agent last. Spawned,
    /// so it goes on once the agent and this connection are gone.
    fn uninstall_run(&mut self) {
        let Some(plan) = self.uninstall.take() else {
            return;
        };
        let pipe = match agent_pipe() {
            Ok(name) => uninstall::AgentPipe {
                name,
                hello: hello(),
                timeout: STOP_TIMEOUT,
            },
            Err(err) => {
                self.ui.uninstall(UninstallView::failed(err.to_string()));
                return;
            }
        };
        let ui = self.ui.clone();
        tokio::spawn(async move {
            let mut view = UninstallView::asking(&plan.found, &plan.root);
            view.stage = 2;
            for (index, item) in plan.found.items.iter().enumerate() {
                view.set_outcome(index, None);
                ui.uninstall(view.clone());
                let outcome = uninstall::remove(item, &plan.root, &plan.programs, &pipe).await;
                view.set_outcome(index, Some(&outcome));
            }
            view.stage = 3;
            ui.uninstall(view);
        });
    }

    async fn refresh(&mut self, caller: &Caller) -> Result<(), ClientError> {
        let value = caller.call(Call::StatusList).await?;
        let services: Vec<ServiceStatus> = parse(value)?;
        self.state.replace_all(services);
        self.push_services();
        self.push_log();
        Ok(())
    }

    /// Projects, the hosts file and the CA, which change together.
    async fn refresh_projects(&mut self, caller: &Caller) {
        match caller.call(Call::ProjectList).await.and_then(parse) {
            Ok(projects) => self.agent.projects = projects,
            Err(err) => self.ui.notice(notice(&err)),
        }
        self.state.set_scheduled(
            self.agent
                .projects
                .iter()
                .filter(|info| {
                    info.project
                        .as_ref()
                        .is_some_and(|record| !record.schedules.is_empty())
                })
                .map(|info| info.id.clone())
                .collect(),
        );
        match caller.call(Call::HostsStatus).await.and_then(parse) {
            Ok(hosts) => self.agent.hosts = Some(hosts),
            Err(err) => tracing::warn!("cannot read the hosts status: {err}"),
        }
        match caller.call(Call::TlsStatus).await.and_then(parse) {
            Ok(tls) => self.agent.tls = Some(tls),
            Err(err) => tracing::warn!("cannot read the TLS status: {err}"),
        }
        self.push_agent_view();
        // Sites name their processes' rows.
        self.push_services();
    }

    async fn refresh_slots(&mut self, caller: &Caller) {
        for tool in TOOLS {
            let call = Call::SlotList(ToolParams { tool });
            match caller.call(call).await.and_then(parse::<SlotList>) {
                Ok(list) => {
                    self.agent.lists.insert(tool, list);
                }
                Err(err) => self.ui.notice(notice(&err)),
            }
        }
        // Removing the default PHP version clears it.
        match caller
            .call(Call::ShimStatus)
            .await
            .and_then(parse::<ShimInfo>)
        {
            Ok(info) => self.agent.shim = Some(info),
            Err(err) => tracing::warn!("cannot read the shim's state: {err}"),
        }
        self.push_slots();
        self.push_terminals();
    }

    /// Installed PHP slots, newest first.
    fn php_slots(&self) -> Vec<String> {
        let mut slots: Vec<String> = self
            .agent
            .lists
            .get(&Tool::Php)
            .iter()
            .flat_map(|list| list.slots.iter().map(|slot| slot.slot.clone()))
            .collect();
        slots.sort_by_key(|slot| {
            std::cmp::Reverse(
                slot.split('.')
                    .map(|part| part.parse::<u32>().unwrap_or(0))
                    .collect::<Vec<_>>(),
            )
        });
        slots
    }

    /// Every tool's installed versions, in the Versions page's order.
    fn sections(&self) -> Vec<(Tool, Vec<versions::SlotView>)> {
        let empty = empty_list();
        TOOLS
            .iter()
            .map(|tool| {
                let list = self.agent.lists.get(tool).unwrap_or(&empty);
                let mut rows = versions::slots(list, self.agent.available.get(tool));
                for row in rows.iter_mut().filter(|row| row.tool == Tool::Php) {
                    row.allowed |= self.allowed_php.contains(&row.slot);
                }
                (*tool, rows)
            })
            .collect()
    }

    fn push_slots(&self) {
        self.ui.slots(self.sections());
        self.push_services();
        if let Some(tool) = self.agent.offers
            && let Some(available) = self.agent.available.get(&tool)
        {
            let empty = empty_list();
            let list = self.agent.lists.get(&tool).unwrap_or(&empty);
            self.ui.offers(versions::offers(available, list));
        }
    }

    fn push_agent_view(&self) {
        let mut rows = sites::sites(&self.agent.projects, &self.groups());
        for row in &mut rows {
            row.collapsed = self.folded_sites.contains(&row.id);
        }
        let chips = sites::up(&rows);
        self.ui.sites(rows, chips);
        self.push_status_notice();
    }

    /// The services, with a PHP pool that runs its fewest processes calm.
    fn groups(&self) -> Vec<GroupView> {
        let mut groups = self.state.groups();
        let sections = self.sections();
        if let Some((_, php)) = sections.iter().find(|(tool, _)| *tool == Tool::Php) {
            versions::calm_pools(php, &mut groups);
        }
        for group in groups.iter_mut().filter(|group| group.project) {
            let site = self
                .agent
                .projects
                .iter()
                .find(|info| group.name.strip_suffix('/') == Some(info.id.as_str()))
                .and_then(|info| info.project.as_ref()?.name.clone());
            if let Some(site) = site {
                group.title = site;
            }
        }
        groups
    }

    fn page_notices(&self) -> Vec<NoticeView> {
        let groups = self.groups();
        let idle_domains: Vec<String> = self
            .agent
            .projects
            .iter()
            .filter_map(|info| info.project.as_ref())
            .filter(|project| !project.enabled)
            .flat_map(|project| project.domains.iter().cloned())
            .collect();
        let facts = Facts {
            hosts: self.agent.hosts.as_ref(),
            idle_domains: &idle_domains,
            tls: self.agent.tls.as_ref(),
            groups: &groups,
            rolled_back: self.agent.rolled_back.as_ref(),
        };
        notices::page_notices(&facts, &self.agent.dismissed)
    }

    fn push_status_notice(&self) {
        self.ui.status_notices(self.page_notices());
    }

    /// Without a caller only the choice is kept; the next session loads it.
    async fn select_log(&mut self, name: &str, caller: Option<&Caller>) {
        if self.state.select_log(name)
            && let Some(caller) = caller
        {
            self.load_log(caller).await;
        }
        self.push_services();
        self.push_log();
    }

    /// Reads the history of every followed service, one after another.
    async fn load_log(&mut self, caller: &Caller) {
        self.state.restart_log();
        let lines = self.state.history_lines();
        for service in self.state.log_members() {
            let call = Call::LogsTail(LogsTail {
                service: service.clone(),
                lines,
            });
            match caller.call(call).await.and_then(parse::<LogLines>) {
                Ok(tail) => {
                    for line in tail.lines {
                        self.state.push_line(&service, &line);
                    }
                }
                Err(err) => {
                    self.ui.notice(notice(&err));
                    break;
                }
            }
        }
        self.push_log();
    }

    /// Launches the agent like `okhre agent start` and waits until it answers.
    /// Stops an agent of another version, then starts this one's.
    async fn restart_agent(&mut self) -> Option<Client> {
        self.ui.connection(Connection::StartingAgent, String::new());
        let stopped = match agent_pipe() {
            Ok(pipe) => stop_agent(&pipe, hello(), STOP_TIMEOUT).await,
            Err(err) => Err(err.into()),
        };
        match stopped {
            Ok(()) => self.start_agent().await,
            Err(StopError::Client(err)) => {
                self.ui.notice(notice(&err));
                None
            }
            Err(err) => {
                self.ui
                    .notice(NoticeView::new("agent_stop_failed", &err.to_string(), ""));
                None
            }
        }
    }

    async fn start_agent(&mut self) -> Option<Client> {
        self.ui.connection(Connection::StartingAgent, String::new());
        let failed = |detail: String| NoticeView::new("agent_start_failed", &detail, "");
        let exe = match std::env::current_exe() {
            Ok(path) => path.with_file_name(AGENT_EXE),
            Err(err) => {
                self.ui.notice(failed(err.to_string()));
                return None;
            }
        };
        // Started without --root, the agent takes OKHRE_ROOT or its own folder.
        let startup_error = exe
            .parent()
            .and_then(|dir| agent_root(None, dir).ok())
            .map(|root| Layout::new(root).startup_error_file());
        let launched = SystemTime::now();
        let mut child = match okhre_platform::launch::spawn_detached(&exe, &[]) {
            Ok(child) => child,
            Err(err) => {
                self.ui.notice(failed(format!("{}: {err}", exe.display())));
                return None;
            }
        };
        let deadline = tokio::time::Instant::now() + START_TIMEOUT;
        loop {
            match connect().await {
                Ok(client) => return Some(client),
                Err(ClientError::NotRunning) => {}
                Err(err) => {
                    self.ui.notice(notice(&err));
                    return None;
                }
            }
            if let Ok(Some(status)) = child.try_wait() {
                let saved = startup_error
                    .as_deref()
                    .and_then(|path| okhre_proto::read_startup_error(path, launched));
                self.ui.notice(match saved {
                    Some(body) => agent_notice(&body),
                    None => failed(status.to_string()),
                });
                return None;
            }
            if tokio::time::Instant::now() >= deadline {
                self.ui.notice(failed(format!(
                    "no answer within {} s",
                    START_TIMEOUT.as_secs()
                )));
                return None;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// The Services page: the services on, then those off and the PHP
    /// versions allowed without a site. Sites' processes are not services:
    /// only the Logs page lists them with the services.
    fn push_services(&self) {
        let sections = self.sections();
        let rows = |wanted: Tool| {
            sections
                .iter()
                .find(|(tool, _)| *tool == wanted)
                .map(|(_, rows)| rows.as_slice())
                .unwrap_or_default()
        };
        let mut groups = self.groups();
        let unneeded = versions::unneeded_pools(rows(Tool::Php), &groups);
        groups.retain(|group| !unneeded.contains(&group.name));
        for group in &mut groups {
            group.run_switch = match &group.tool {
                Some((Tool::Mysql | Tool::Redis | Tool::Mailpit | Tool::Rustfs, _)) => true,
                Some((Tool::Php, slot)) => {
                    match rows(Tool::Php)
                        .iter()
                        .find(|row| &row.slot == slot && row.used_by.is_empty())
                    {
                        Some(row) => {
                            // A pool's run setting is in its pool info, not its members' status.
                            group.run = row.pool.is_some_and(|pool| pool.run);
                            true
                        }
                        None => false,
                    }
                }
                _ => false,
            };
            if let Some(on) = group
                .tool
                .as_ref()
                .and_then(|key| self.agent.switching.get(key))
            {
                group.run = *on;
            }
        }
        let summary = self.state.summary(&groups);
        let log_group = groups
            .iter()
            .find(|group| Some(group.name.as_str()) == self.state.log_target())
            .cloned();
        let shown: Vec<&str> = groups.iter().map(|group| group.name.as_str()).collect();
        let idle = versions::idle(rows(Tool::Php), &shown);
        let (on, off): (Vec<GroupView>, Vec<GroupView>) = groups
            .iter()
            .filter(|group| !group.project)
            .cloned()
            .partition(GroupView::is_on);
        self.ui.services(groups, on, off, summary, log_group);
        self.ui.idle_services(idle);
    }

    fn push_log(&mut self) {
        let change = self.state.take_log_change();
        self.ui.log(
            self.state.log_target().unwrap_or_default().to_owned(),
            self.state.log_filter().unwrap_or_default().to_owned(),
            change,
        );
    }
}

/// What to ask, with what, when an install is refused as unverifiable.
struct Unverified {
    title: String,
    tool: String,
    target: String,
}

/// The question that lets the user accept a build Okhre cannot check.
fn unverified_question(code: ErrorCode) -> Option<&'static str> {
    match code {
        ErrorCode::ChecksumUnavailable => Some("install_unverified"),
        ErrorCode::SignatureUnavailable => Some("signature_unverified"),
        _ => None,
    }
}

fn view_tool(tool: Tool) -> String {
    crate::view::tool_name(tool).to_owned()
}

fn empty_list() -> SlotList {
    SlotList {
        slots: Vec::new(),
        unidentified: Vec::new(),
    }
}

/// The built-in presets, and the site's own when it is a user preset.
fn presets(current: &str) -> Vec<String> {
    let mut presets: Vec<String> = okhre_core::project::BUILT_IN_PRESETS
        .iter()
        .map(|preset| (*preset).to_owned())
        .collect();
    if !current.is_empty() && !presets.iter().any(|preset| preset == current) {
        presets.push(current.to_owned());
    }
    presets
}

/// Runs the helper next to this exe; what to tell the user, if anything.
fn untrust_all(own_cert: Option<&str>) -> Option<NoticeView> {
    use okhre_platform::{PlatformError, certstore};
    let own = own_cert
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| okhre_core::certs::pem_to_der(&text));
    let roots = match certstore::user_roots() {
        Ok(roots) => roots,
        Err(err) => return Some(NoticeView::new("untrust_failed", &err.to_string(), "")),
    };
    let ours = roots.iter().filter(|root| {
        root.name.starts_with(okhre_core::certs::CA_NAME_PREFIX) || own.as_ref() == Some(&root.der)
    });
    for root in ours {
        match certstore::remove_user_root(&root.der) {
            Ok(_) => {}
            Err(PlatformError::Cancelled) => {
                return Some(NoticeView::new("untrust_cancelled", "", ""));
            }
            Err(err) => return Some(NoticeView::new("untrust_failed", &err.to_string(), "")),
        }
    }
    None
}

fn run_helper(root: &str, clear: bool) -> Option<NoticeView> {
    use okhre_core::hosts::exit;
    let helper = match std::env::current_exe() {
        Ok(exe) => exe.with_file_name(HELPER_EXE),
        Err(err) => return Some(NoticeView::new("helper_failed", &err.to_string(), "")),
    };
    let root = root.replace('/', "\\");
    let mut args = vec!["hosts", "--root", &root];
    if clear {
        args.push("--clear");
    }
    match okhre_platform::launch::run_elevated(&helper, &args) {
        Ok(code) if code == exit::OK as u32 => None,
        Ok(code) => Some(NoticeView::new(&format!("helper_failed_{code}"), "", "")),
        Err(okhre_platform::PlatformError::Cancelled) => {
            Some(NoticeView::new("helper_cancelled", "", ""))
        }
        Err(err) => Some(NoticeView::new(
            "helper_failed",
            &format!("{}: {err}", helper.display()),
            "",
        )),
    }
}

async fn connect() -> Result<Client, ClientError> {
    Client::connect(&agent_pipe()?, hello()).await
}

fn agent_pipe() -> Result<String, ClientError> {
    let sid = okhre_platform::pipe::current_user_sid()
        .map_err(|err| ClientError::Connection(err.to_string()))?;
    Ok(okhre_proto::pipe_name(&sid))
}

fn hello() -> Hello {
    Hello {
        protocol: PROTOCOL_VERSION,
        client: "gui".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
    }
}

/// The agent's protocol from its `protocol_mismatch` answer; 0 when absent.
fn agent_protocol(body: &ErrorBody) -> u32 {
    body.params
        .get("expected")
        .and_then(Value::as_u64)
        .and_then(|protocol| u32::try_from(protocol).ok())
        .unwrap_or_default()
}

fn rescanned_result(value: Value) -> Option<NoticeView> {
    let rescanned: Rescanned = parse(value).ok()?;
    let found: Vec<String> = rescanned
        .added
        .iter()
        .map(|found| tool_title(found.tool, &found.version))
        .collect();
    let unrecognised: Vec<String> = rescanned
        .unidentified
        .iter()
        .map(|folder| folder.folder.clone())
        .collect();
    Some(if !found.is_empty() {
        NoticeView::new("rescan_found", &found.join(", "), "")
    } else if !unrecognised.is_empty() {
        NoticeView::new("rescan_unrecognised", &unrecognised.join(", "), "")
    } else {
        NoticeView::new("rescan_nothing", "", "")
    })
}

fn installed_result(value: Value) -> Option<NoticeView> {
    let installed: SlotInstalled = parse(value).ok()?;
    let title = tool_title(installed.tool, &installed.version);
    Some(if installed.active {
        NoticeView::new("slot_installed", &title, "")
    } else {
        let slot = tool_title(installed.tool, &installed.slot);
        NoticeView::new("slot_installed_beside", &title, &slot)
    })
}

fn updated_result(value: Value) -> Option<NoticeView> {
    let updated: SlotUpdated = parse(value).ok()?;
    let code = if updated.updated {
        "slot_updated"
    } else {
        "already_newest"
    };
    let title = tool_title(updated.tool, &updated.slot);
    Some(NoticeView::new(code, &title, &updated.to))
}

fn rolled_back_result(value: Value) -> Option<NoticeView> {
    let rolled: SlotRolledBack = parse(value).ok()?;
    let title = tool_title(rolled.tool, &rolled.slot);
    Some(NoticeView::new("slot_rolled_back_to", &title, &rolled.to))
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, ClientError> {
    serde_json::from_value(value)
        .map_err(|err| ClientError::Connection(format!("unexpected answer from the agent: {err}")))
}

fn notice(err: &ClientError) -> NoticeView {
    match err {
        ClientError::Agent(body) => agent_notice(body),
        ClientError::NotRunning => NoticeView::new("connection_failed", "not running", ""),
        ClientError::Connection(text) => NoticeView::new("connection_failed", text, ""),
        ClientError::NotOurs => NoticeView::new("pipe_owner_mismatch", "", ""),
    }
}

/// A parameter as text; a list reads `a, b`.
fn param_text(params: &Map<String, Value>, key: &str) -> String {
    match params.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join(", "),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn code_name<T: serde::Serialize>(code: T) -> String {
    serde_json::to_value(code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// A warning as a sentence of `ui/texts.slint`, with the parameters it uses.
pub fn warning_notice(warning: &Warning) -> NoticeView {
    let param = |key: &str| param_text(&warning.params, key);
    let (code, first, second) = match warning.code {
        WarningCode::PortInUse => (
            match param("process").as_str() {
                "System" => "port_in_use_http_sys",
                "" => "port_in_use_unknown",
                _ => "port_in_use",
            }
            .to_owned(),
            param("port"),
            param("process"),
        ),
        WarningCode::LocalPortInUse => (
            if param("process").is_empty() {
                "local_port_in_use_unknown"
            } else {
                "local_port_in_use"
            }
            .to_owned(),
            param("port"),
            param("process"),
        ),
        WarningCode::PhpSecurityOnly | WarningCode::ComposerSecurityOnly => {
            (code_name(warning.code), param("slot"), param("until"))
        }
        WarningCode::PhpEndOfLife => (code_name(warning.code), param("slot"), param("since")),
        WarningCode::ManualFoldersKept => (code_name(warning.code), param("paths"), String::new()),
        WarningCode::SlotNotInstalled
        | WarningCode::NginxUnsupported
        | WarningCode::MysqlInnovation
        | WarningCode::MysqlEndOfLife => (code_name(warning.code), param("slot"), String::new()),
        WarningCode::DomainForcesHttps
        | WarningCode::DomainMdns
        | WarningCode::DomainMayBePublic => {
            (code_name(warning.code), param("domain"), String::new())
        }
        WarningCode::HostsOutOfSync => (code_name(warning.code), param("missing"), String::new()),
        WarningCode::FolderInUse => (code_name(warning.code), param("projects"), String::new()),
        WarningCode::RestartRequired => (
            "restart_to_apply".to_owned(),
            param("reason"),
            String::new(),
        ),
        WarningCode::DataKept => (code_name(warning.code), param("path"), String::new()),
        WarningCode::ProcessExited => (code_name(warning.code), param("name"), param("exit_code")),
        WarningCode::CommandsNotApproved => {
            (code_name(warning.code), param("project"), String::new())
        }
        WarningCode::Unknown => ("agent_unknown".to_owned(), String::new(), String::new()),
    };
    NoticeView::new(&code, &first, &second)
}

/// Picks the parameters each code's sentence uses (see `ui/texts.slint`).
pub fn agent_notice(body: &ErrorBody) -> NoticeView {
    let param = |key: &str| param_text(&body.params, key);
    let tool = || {
        body.params
            .get("tool")
            .cloned()
            .and_then(|value| serde_json::from_value::<Tool>(value).ok())
    };
    let titled = |key: &str| match tool() {
        Some(tool) => tool_title(tool, &param(key)),
        None => param(key),
    };
    let mut code = code_name(body.code);
    let (first, second) = match body.code {
        ErrorCode::UnknownMethod => (param("method"), String::new()),
        ErrorCode::InvalidParams | ErrorCode::InternalError => (param("detail"), String::new()),
        ErrorCode::ServiceNotFound | ErrorCode::ServiceAlreadyRunning => {
            (param("name"), String::new())
        }
        ErrorCode::PortUnavailable => (param("service"), param("tried")),
        ErrorCode::NginxConfigInvalid => (param("output"), String::new()),
        ErrorCode::BinaryNotFound if body.params.contains_key("tool") => {
            code.push_str("_tool");
            (param("tool"), String::new())
        }
        ErrorCode::VcRuntimeMissing => (param("path"), okhre_core::VC_REDIST_PAGE.to_owned()),
        ErrorCode::BinaryNotFound | ErrorCode::RootPathNotAscii => (param("path"), String::new()),
        ErrorCode::ProtocolMismatch | ErrorCode::AgentAlreadyRunning => {
            (String::new(), String::new())
        }
        ErrorCode::ConfigInvalid => {
            let mut place = param("file");
            if body.params.contains_key("line") {
                place = format!("{place}:{}", param("line"));
            }
            let reason = param("reason");
            // One sentence per reason: `config_invalid_unknown_key` and so on.
            code = format!("{code}_{reason}");
            let second = if reason == "syntax" {
                param("detail")
            } else {
                param("key")
            };
            (place, second)
        }
        ErrorCode::SlotNotFound | ErrorCode::SlotOnHold | ErrorCode::NoPreviousVersion => {
            (titled("slot"), String::new())
        }
        ErrorCode::SlotInUse => (titled("slot"), param("projects")),
        ErrorCode::VersionNotFound
        | ErrorCode::VersionAlreadyInstalled
        | ErrorCode::ChecksumUnavailable => (titled("version"), String::new()),
        ErrorCode::DownloadFailed => (param("url"), param("status")),
        ErrorCode::IndexInvalid => (param("url"), String::new()),
        ErrorCode::ChecksumMismatch => (param("file"), String::new()),
        ErrorCode::PhpBuildUnsupported => (param("reason"), String::new()),
        ErrorCode::BinaryNotIdentified => (param("folder"), String::new()),
        ErrorCode::SlotUpdateRolledBack => {
            code = "slot_rolled_back".to_owned();
            (format!("{} {}", titled("slot"), param("to")), param("from"))
        }
        ErrorCode::PathNotAllowed => {
            code = format!("{code}_{}", param("reason"));
            (param("value"), String::new())
        }
        ErrorCode::DomainInvalid => (param("domain"), String::new()),
        ErrorCode::DomainInUse => (param("domain"), param("project")),
        ErrorCode::ProjectNotFound | ErrorCode::ProjectExists => (param("id"), String::new()),
        ErrorCode::HelperFailed => {
            code = format!("{code}_{}", param("code"));
            (String::new(), String::new())
        }
        // Not reachable from the GUI, which has no mkcert import: the fallback
        // sentence shows the code and its parameters.
        ErrorCode::MkcertNotFound | ErrorCode::CaInUse => (
            format!("{code} {}", Value::Object(body.params.clone())),
            String::new(),
        ),
        // A service's own: nginx's taken port is a warning, with its own sentences.
        ErrorCode::PortInUse => {
            code = if param("process").is_empty() {
                "service_port_in_use_unknown".to_owned()
            } else {
                "service_port_in_use".to_owned()
            };
            (param("port"), param("process"))
        }
        ErrorCode::FileNotRecognized => (param("file"), String::new()),
        ErrorCode::XdebugNotAvailable => (param("slot"), param("compiler")),
        ErrorCode::ProcessCmdEmpty => (param("name"), String::new()),
        ErrorCode::ScheduleNotFound | ErrorCode::ScheduleRunning => {
            let number = body
                .params
                .get("index")
                .and_then(Value::as_u64)
                .map_or_else(String::new, |index| (index + 1).to_string());
            (param("project"), number)
        }
        ErrorCode::ServiceNotInstalled => (titled("slot"), String::new()),
        ErrorCode::SignatureInvalid | ErrorCode::SignatureUnavailable => {
            (titled("version"), String::new())
        }
        ErrorCode::DownloadRefused => (param("page"), String::new()),
        ErrorCode::DiskFull => {
            let mb = |key: &str| {
                body.params
                    .get(key)
                    .and_then(Value::as_u64)
                    .map_or_else(String::new, |bytes| (bytes / 1_000_000).to_string())
            };
            (mb("needed"), mb("free"))
        }
        ErrorCode::DbExists | ErrorCode::DbNotFound | ErrorCode::DbNameInvalid => {
            (param("name"), String::new())
        }
        ErrorCode::CommandsChanged => (param("project"), String::new()),
        ErrorCode::FileExists => (param("path").replace('/', "\\"), String::new()),
        ErrorCode::Unknown => {
            code = "agent_unknown".to_owned();
            (String::new(), String::new())
        }
    };
    let notice = NoticeView::new(&code, &first, &second);
    // Then the only way to install MySQL, so offered whatever the settings say.
    if body.code == ErrorCode::DownloadRefused {
        return notice.with_action("install_file", "mysql");
    }
    notice
}

fn set_schedules(id: String, schedules: Vec<ScheduleRecord>) -> Call {
    Call::ProjectUpdate(ProjectUpdate {
        id,
        schedules: Some(schedules),
        ..ProjectUpdate::default()
    })
}

fn set_processes(id: String, processes: Vec<ProcessRecord>) -> Call {
    Call::ProjectUpdate(ProjectUpdate {
        id,
        processes: Some(processes),
        ..ProjectUpdate::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_errors_name_the_reason_and_the_place() {
        let body = ErrorBody::new(ErrorCode::ConfigInvalid)
            .with("file", r"D:\okhre\etc\app.toml")
            .with("reason", "unknown_key")
            .with("key", "nginx.port")
            .with("line", 3);
        let view = agent_notice(&body);
        assert_eq!(view.code, "config_invalid_unknown_key");
        assert_eq!(view.first, r"D:\okhre\etc\app.toml:3");
        assert_eq!(view.second, "nginx.port");

        let body = ErrorBody::new(ErrorCode::ConfigInvalid)
            .with("file", "app.toml")
            .with("reason", "missing");
        assert_eq!(agent_notice(&body).first, "app.toml");
    }

    #[test]
    fn agent_errors_keep_their_code_and_parameters() {
        let body = ErrorBody::new(ErrorCode::PortUnavailable)
            .with("service", "php84-2")
            .with("tried", serde_json::json!([15841, 25841]));
        let view = agent_notice(&body);
        assert_eq!(view.code, "port_unavailable");
        assert_eq!(view.first, "php84-2");
        assert_eq!(view.second, "15841, 25841");
    }

    #[test]
    fn slot_and_site_errors_read_with_their_tool_and_reason() {
        let body = ErrorBody::new(ErrorCode::SlotInUse)
            .with("tool", "php")
            .with("slot", "8.4")
            .with("projects", serde_json::json!(["shop", "blog"]));
        let view = agent_notice(&body);
        assert_eq!(
            (
                view.code.as_str(),
                view.first.as_str(),
                view.second.as_str()
            ),
            ("slot_in_use", "PHP 8.4", "shop, blog")
        );
        let body = ErrorBody::new(ErrorCode::PathNotAllowed)
            .with("field", "path")
            .with("value", "D:/a$b")
            .with("reason", "characters");
        let view = agent_notice(&body);
        assert_eq!(
            (view.code.as_str(), view.first.as_str()),
            ("path_not_allowed_characters", "D:/a$b")
        );
        let body = ErrorBody::new(ErrorCode::SlotUpdateRolledBack)
            .with("tool", "nginx")
            .with("slot", "1.30")
            .with("from", "1.30.7")
            .with("to", "1.30.8");
        let view = agent_notice(&body);
        assert_eq!(
            (
                view.code.as_str(),
                view.first.as_str(),
                view.second.as_str()
            ),
            ("slot_rolled_back", "nginx 1.30 1.30.8", "1.30.7")
        );
    }

    #[test]
    fn a_missing_tool_and_a_taken_port_have_their_own_sentences() {
        let body = ErrorBody::new(ErrorCode::BinaryNotFound).with("tool", "nginx");
        let view = agent_notice(&body);
        assert_eq!(
            (view.code.as_str(), view.first.as_str()),
            ("binary_not_found_tool", "nginx")
        );

        let taken = |process: Option<&str>| {
            let mut warning = Warning::new(WarningCode::PortInUse).with("port", 80);
            if let Some(process) = process {
                warning = warning.with("pid", 4).with("process", process);
            }
            warning_notice(&warning)
        };
        let view = taken(Some("httpd.exe"));
        assert_eq!(
            (
                view.code.as_str(),
                view.first.as_str(),
                view.second.as_str()
            ),
            ("port_in_use", "80", "httpd.exe")
        );
        assert_eq!(taken(Some("System")).code, "port_in_use_http_sys");
        assert_eq!(taken(None).code, "port_in_use_unknown");

        let warning = Warning::new(WarningCode::HostsOutOfSync)
            .with("missing", serde_json::json!(["shop.test", "blog.test"]));
        let view = warning_notice(&warning);
        assert_eq!(
            (view.code.as_str(), view.first.as_str()),
            ("hosts_out_of_sync", "shop.test, blog.test")
        );
    }

    #[test]
    fn connection_errors_have_a_gui_code() {
        let view = notice(&ClientError::Connection("pipe broken".to_owned()));
        assert_eq!(view.code, "connection_failed");
        assert_eq!(view.first, "pipe broken");
    }

    #[test]
    fn the_site_presets_include_a_users_own() {
        assert_eq!(presets("laravel").len(), 7);
        assert_eq!(presets("mine").last().map(String::as_str), Some("mine"));
    }
}
