// SPDX-License-Identifier: GPL-3.0-or-later

//! Hands updates from the backend thread to the window. Every Slint type is
//! built inside `upgrade_in_event_loop`, on the UI thread.

use std::path::Path;
use std::rc::Rc;

use okhre_core::connection::Detail;
use okhre_proto::uninstall::{Found, Item, Kept, Outcome, Problem};
use okhre_proto::{
    AppLatest, InitResult, Need, NeedKind, ProjectState, ServiceState, SharedInfo, ShimInfo, Tool,
};
use slint::{Model, ModelRc, SharedString, VecModel};

use crate::backend::{agent_notice, warning_notice};
use crate::form::{Field, FormData};
use crate::sites::{ProcView, SchedView, SiteView};
use crate::state::{
    GroupView, LOG_ENTRIES, LogChange, LogKind, LogRow, MemberView, Summary, Tone, is_on,
    member_tag,
};
use crate::ui;
use crate::versions::{IdleView, OfferView, SlotView, data_folder};

#[derive(Debug, Clone, Copy)]
pub enum Connection {
    Connected,
    Disconnected,
    StartingAgent,
    /// The agent answered with another protocol version; the window can stop it.
    OtherVersion,
    /// An agent from before protocol 9, which takes no request from this version.
    OlderAgent,
}

/// An error code with the parameters its sentence needs, and for a status
/// notice the action its button takes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NoticeView {
    pub code: String,
    pub first: String,
    pub second: String,
    pub action: String,
    pub target: String,
}

impl NoticeView {
    pub fn new(code: &str, first: &str, second: &str) -> Self {
        NoticeView {
            code: code.to_owned(),
            first: first.to_owned(),
            second: second.to_owned(),
            ..NoticeView::default()
        }
    }

    pub fn with_action(mut self, action: &str, target: &str) -> Self {
        self.action = action.to_owned();
        self.target = target.to_owned();
        self
    }
}

/// What the Versions page is busy with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskView {
    pub code: &'static str,
    pub first: String,
    pub received: u64,
    pub total: Option<u64>,
}

/// `PHP 8.4`, `nginx 1.30`, or with a full version.
pub fn tool_title(tool: Tool, version: &str) -> String {
    match tool {
        Tool::Php => format!("PHP {version}"),
        Tool::Nginx => format!("nginx {version}"),
        Tool::Mysql => format!("MySQL {version}"),
        Tool::Redis => format!("Redis {version}"),
        Tool::Mailpit => format!("Mailpit {version}"),
        Tool::Rustfs => format!("RustFS {version}"),
        Tool::Composer => format!("Composer {version}"),
    }
}

/// The tool as the user reads it: `PHP`, `MySQL`.
pub fn tool_label(tool: Tool) -> &'static str {
    match tool {
        Tool::Php => "PHP",
        Tool::Nginx => "nginx",
        Tool::Mysql => "MySQL",
        Tool::Redis => "Redis",
        Tool::Mailpit => "Mailpit",
        Tool::Rustfs => "RustFS (S3)",
        Tool::Composer => "Composer",
    }
}

pub fn tool_name(tool: Tool) -> &'static str {
    match tool {
        Tool::Php => "php",
        Tool::Nginx => "nginx",
        Tool::Mysql => "mysql",
        Tool::Redis => "redis",
        Tool::Mailpit => "mailpit",
        Tool::Rustfs => "rustfs",
        Tool::Composer => "composer",
    }
}

/// Settings › Remove Okhre from Windows, as `ui::Uninstall` shows it.
#[derive(Debug, Clone, Default)]
pub struct UninstallView {
    pub stage: i32,
    rows: Vec<UninstallRowView>,
    kept: Vec<UninstallRowView>,
    sites: Vec<String>,
    root: String,
    data: String,
    error: Option<NoticeView>,
}

#[derive(Debug, Clone, Default)]
struct UninstallRowView {
    code: &'static str,
    detail: String,
    outcome: &'static str,
    problem: NoticeView,
}

impl UninstallView {
    pub fn asking(found: &Found, root: &Path) -> Self {
        let row = |code, detail: String| UninstallRowView {
            code,
            detail,
            ..UninstallRowView::default()
        };
        let windows = |path: &Path| path.to_string_lossy().replace('/', "\\");
        UninstallView {
            stage: 1,
            rows: found
                .items
                .iter()
                .map(|item| match item {
                    Item::Shim { entry } => row("shim", entry.clone()),
                    Item::Autostart => row("autostart", String::new()),
                    Item::Hosts => row("hosts", String::new()),
                    Item::Ca { name, .. } => row("ca", name.clone()),
                    Item::Settings { file } => row("settings", windows(file)),
                    Item::Agent => row("agent", String::new()),
                })
                .collect(),
            kept: found
                .kept
                .iter()
                .map(|kept| match kept {
                    Kept::Autostart { command } => row("kept_autostart", command.clone()),
                    Kept::Ca { name } => row("kept_ca", name.clone()),
                })
                .collect(),
            sites: found
                .projects
                .iter()
                .map(|project| format!("{}  {}", project.id, windows(&project.folder)))
                .collect(),
            root: windows(root),
            data: windows(&root.join("data")),
            error: None,
        }
    }

    pub fn failed(detail: String) -> Self {
        UninstallView {
            stage: 1,
            error: Some(NoticeView::new("uninstall_find_failed", &detail, "")),
            ..UninstallView::default()
        }
    }

    /// None: under way.
    pub fn set_outcome(&mut self, index: usize, outcome: Option<&Outcome>) {
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        let (name, problem) = match outcome {
            None => ("working", NoticeView::default()),
            Some(Outcome::Done) => ("done", NoticeView::default()),
            Some(Outcome::Cancelled) => ("cancelled", NoticeView::default()),
            Some(Outcome::Failed(problem)) => ("failed", problem_notice(row.code, problem)),
        };
        row.outcome = name;
        row.problem = problem;
    }
}

fn problem_notice(code: &str, problem: &Problem) -> NoticeView {
    match problem {
        Problem::Helper(exit @ 3..=9) => NoticeView::new(&format!("helper_failed_{exit}"), "", ""),
        Problem::Helper(exit) => NoticeView::new("helper_failed", &format!("exit code {exit}"), ""),
        Problem::AgentTooOld(protocol) => NoticeView::new(
            "agent_stop_failed",
            &format!("it speaks protocol {protocol}; stop it with the okhre.exe of its version"),
            "",
        ),
        Problem::Other(detail) if code == "ca" => NoticeView::new("untrust_failed", detail, ""),
        Problem::Other(detail) if code == "agent" => {
            NoticeView::new("agent_stop_failed", detail, "")
        }
        Problem::Other(detail) => NoticeView::new("uninstall_failed", detail, ""),
    }
}

fn uninstall_rows(rows: &[UninstallRowView]) -> ModelRc<ui::UninstallRow> {
    let rows: Vec<ui::UninstallRow> = rows
        .iter()
        .map(|row| ui::UninstallRow {
            code: row.code.into(),
            detail: row.detail.as_str().into(),
            outcome: row.outcome.into(),
            problem: ui_notice(row.problem.clone()),
        })
        .collect();
    ModelRc::from(Rc::new(VecModel::from(rows)))
}

/// Settings › Terminals.
pub struct TerminalsView {
    /// None until the agent answered.
    pub info: Option<ShimInfo>,
    pub busy: bool,
    /// Installed PHP versions, newest first.
    pub php_slots: Vec<String>,
}

#[derive(Clone)]
pub struct Ui {
    window: slint::Weak<ui::AppWindow>,
    tray: Option<slint::Weak<ui::OkhreTray>>,
}

impl Ui {
    pub fn new(window: &ui::AppWindow, tray: Option<&ui::OkhreTray>) -> Self {
        use slint::ComponentHandle;
        Ui {
            window: window.as_weak(),
            tray: tray.map(ui::OkhreTray::as_weak),
        }
    }

    fn apply(&self, update: impl FnOnce(ui::AppWindow) + Send + 'static) {
        // Fails only once the event loop has ended, when nothing is shown.
        let _ = self.window.upgrade_in_event_loop(update);
    }

    fn apply_tray(&self, update: impl FnOnce(ui::OkhreTray) + Send + 'static) {
        if let Some(tray) = &self.tray {
            let _ = tray.upgrade_in_event_loop(update);
        }
    }

    pub fn connection(&self, connection: Connection, agent_version: String) {
        let connected = matches!(connection, Connection::Connected);
        self.apply_tray(move |tray| tray.set_connected(connected));
        self.apply(move |window| {
            window.set_connection(match connection {
                Connection::Connected => ui::Conn::Connected,
                Connection::Disconnected => ui::Conn::Disconnected,
                Connection::StartingAgent => ui::Conn::StartingAgent,
                Connection::OtherVersion => ui::Conn::OtherVersion,
                Connection::OlderAgent => ui::Conn::OlderAgent,
            });
            window.set_agent_version(agent_version.into());
        });
    }

    /// `groups` has everything the Logs page can follow; `on` and `off` are
    /// the Services page's two lists.
    pub fn services(
        &self,
        groups: Vec<GroupView>,
        on: Vec<GroupView>,
        off: Vec<GroupView>,
        summary: Summary,
        log_group: Option<GroupView>,
    ) {
        let running = count(summary.active.len());
        self.apply_tray(move |tray| tray.set_running(running));
        self.apply(move |window| {
            if let Some(model) = replace_groups(&window.get_groups(), &groups) {
                window.set_groups(model);
            }
            if let Some(model) = replace_groups(&window.get_services_on(), &on) {
                window.set_services_on(model);
            }
            if let Some(model) = replace_groups(&window.get_services_off(), &off) {
                window.set_services_off(model);
            }
            window.set_summary(self::summary(&summary));
            window.set_log_group(log_group.as_ref().map(group).unwrap_or_default());
        });
    }

    pub fn log(&self, target: String, filter: String, change: Option<LogChange>) {
        self.apply(move |window| {
            window.set_log_target(target.into());
            window.set_log_filter(filter.into());
            let Some(change) = change else {
                return;
            };
            let current = window.get_log_rows();
            if let Some(model) = current.as_any().downcast_ref::<VecModel<ui::LogRow>>() {
                apply_log(model, change);
            } else {
                let model = Rc::new(VecModel::default());
                apply_log(&model, change);
                window.set_log_rows(ModelRc::from(model));
            }
        });
    }

    pub fn notice(&self, notice: NoticeView) {
        self.apply(move |window| window.set_notice(ui_notice(notice)));
    }

    /// Replaced only when it changes: a new model on every status event
    /// rebuilds the Services list under the pointer and loses clicks.
    pub fn idle_services(&self, idle: Vec<IdleView>) {
        self.apply(move |window| {
            let rows: Vec<ui::Idle> = idle
                .iter()
                .map(|view| ui::Idle {
                    title: view.title.as_str().into(),
                    tool: tool_name(view.tool).into(),
                    slot: view.slot.as_str().into(),
                })
                .collect();
            let current = window.get_idle_services();
            let same = current.row_count() == rows.len()
                && current.iter().zip(&rows).all(|(old, new)| old == *new);
            if !same {
                window.set_idle_services(ModelRc::from(Rc::new(VecModel::from(rows))));
            }
        });
    }

    pub fn terminals(&self, view: TerminalsView) {
        self.apply(move |window| {
            let info = view.info.unwrap_or_default();
            window.set_terminals(ui::Terminals {
                known: !info.folder.is_empty(),
                on: info.on,
                first: info.first,
                busy: view.busy,
                ready: info.ready,
                folder: info.folder.as_str().into(),
                one_window: okhre_core::shim::one_window(&info.folder).into(),
                shadowed: info
                    .shadowed
                    .first()
                    .map(|shadow| shadow.path.as_str())
                    .unwrap_or_default()
                    .into(),
                php_default: info.php_default.unwrap_or_default().into(),
                php_slots: strings(view.php_slots),
            });
        });
    }

    /// Settings › About. The page opened is built here from the version,
    /// never taken from an answer.
    pub fn app_update(&self, info: Option<AppLatest>, busy: bool) {
        self.apply(move |window| {
            let latest = info
                .as_ref()
                .and_then(|info| info.latest.clone())
                .unwrap_or_default();
            let newer = info
                .as_ref()
                .is_some_and(|info| okhre_core::release::newer(&info.current, &latest));
            let url = latest
                .parse::<okhre_core::version::Version>()
                .map(okhre_core::release::page)
                .unwrap_or_default();
            window.set_app_update(ui::AppUpdate {
                busy,
                checked: info.is_some(),
                latest: latest.as_str().into(),
                newer,
                url: url.into(),
            });
        });
    }

    /// The Versions page's line about the last task or check.
    pub fn versions_result(&self, result: Option<NoticeView>) {
        self.apply(move |window| {
            window.set_versions_result(result.map(ui_notice).unwrap_or_default());
        });
    }

    /// One per page, by page number.
    pub fn status_notices(&self, notices: Vec<NoticeView>) {
        self.apply(move |window| {
            let notices: Vec<ui::Notice> = notices.into_iter().map(ui_notice).collect();
            window.set_status_notices(ModelRc::from(Rc::new(VecModel::from(notices))));
        });
    }

    pub fn sites(&self, rows: Vec<SiteView>, chips: Vec<SiteView>) {
        self.apply(move |window| {
            window.set_command_count(count(
                rows.iter()
                    .map(|row| row.processes.len() + row.schedules.len())
                    .sum(),
            ));
            let rows: Vec<ui::Site> = rows.iter().map(site).collect();
            set_rows(&window.get_sites(), rows, |model| window.set_sites(model));
            let chips: Vec<ui::Site> = chips.iter().map(site).collect();
            window.set_site_chips(ModelRc::from(Rc::new(VecModel::from(chips))));
        });
    }

    pub fn open_form(&self, data: FormData, presets: Vec<String>, php_slots: Vec<String>) {
        self.apply(move |window| {
            let domains: Vec<ui::DomainRow> = data
                .domains
                .iter()
                .map(|domain| ui::DomainRow {
                    name: domain.as_str().into(),
                    warning: crate::form::check(domain)
                        .ok()
                        .and_then(|(_, warning)| warning)
                        .map(|code| domain_warning(code, domain))
                        .unwrap_or_default(),
                })
                .collect();
            window.set_form_domains(ModelRc::from(Rc::new(VecModel::from(domains))));
            window.set_form_errors(ui::FormErrors::default());
            window.set_presets(strings(presets));
            window.set_php_slots(strings(php_slots));
            window.set_saving(false);
            window.set_form(ui::SiteForm {
                open: true,
                editing: data.editing,
                filled: data.editing || !data.path.is_empty(),
                php_allowed: okhre_core::project::php_allowed(&data.preset),
                id: data.id.into(),
                path: data.path.into(),
                name: data.name.into(),
                preset: data.preset.into(),
                docroot: data.docroot.into(),
                php: data.php.into(),
                tls: data.tls,
                proxy_port: data.proxy_port.into(),
                ..ui::SiteForm::default()
            });
            window.set_form_needs(ModelRc::default());
            window.set_form_needs_note(ui::Notice::default());
            window.set_page(1);
        });
    }

    /// The folder's `.okhre.toml`, under the Add site form.
    pub fn form_shared(&self, shared: SharedInfo, needs: Vec<Need>) {
        self.apply(move |window| {
            let mut form = window.get_form();
            let usable = shared.error.is_none();
            form.shared = true;
            form.shared_path = shared.path.replace('/', "\\").into();
            form.shared_error = shared
                .error
                .as_ref()
                .map(|error| ui_notice(agent_notice(error)))
                .unwrap_or_default();
            form.shared_commands = if usable && !shared.approved {
                crate::sites::shared_commands(&shared)
            } else {
                String::new()
            }
            .into();
            form.shared_hash = shared.hash.unwrap_or_default().into();
            form.approve = false;
            window.set_form(form);
            window.set_form_needs(need_rows(&needs));
        });
    }

    /// What the `.okhre.toml` still asks for, after an install or a switch.
    pub fn form_needs(&self, needs: Vec<Need>, note: Option<NoticeView>) {
        self.apply(move |window| {
            window.set_form_needs(need_rows(&needs));
            if let Some(note) = note {
                window.set_form_needs_note(ui_notice(note));
            }
        });
    }

    /// The `.okhre.toml` a site would write, to read before writing it.
    pub fn open_share(&self, id: String, title: String, init: InitResult) {
        self.apply(move |window| {
            window.set_panel_notice(ui::Notice::default());
            window.set_panel(ui::Panel {
                kind: "share".into(),
                title: title.into(),
                slot: id.into(),
                folder: init.path.replace('/', "\\").into(),
                text: init.text.into(),
                exists: init.exists,
                note: init.left_out_env.join(", ").into(),
                ..ui::Panel::default()
            });
        });
    }

    pub fn set_form_path(&self, path: String) {
        self.apply(move |window| {
            let mut form = window.get_form();
            form.path = path.into();
            window.set_form(form);
        });
    }

    pub fn close_form(&self) {
        self.apply(|window| {
            let mut form = window.get_form();
            form.open = false;
            window.set_form(form);
            window.set_saving(false);
        });
    }

    pub fn saving(&self, saving: bool) {
        self.apply(move |window| window.set_saving(saving));
    }

    /// Shows `notice` under `field`, and clears the other errors.
    pub fn form_error(&self, field: Field, notice: NoticeView) {
        self.apply(move |window| {
            window.set_saving(false);
            window.set_form_errors(form_errors(field, notice));
        });
    }

    /// Each tool's installed versions, in the order given.
    pub fn slots(&self, sections: Vec<(Tool, Vec<SlotView>)>) {
        self.apply(move |window| {
            let has = |wanted: Tool| {
                sections
                    .iter()
                    .any(|(tool, rows)| *tool == wanted && !rows.is_empty())
            };
            let web = has(Tool::Php) || has(Tool::Nginx);
            let sites_ready = has(Tool::Php) && has(Tool::Nginx);
            let sections: Vec<ui::SlotSection> = sections
                .iter()
                .map(|(tool, rows)| ui::SlotSection {
                    tool: tool_name(*tool).into(),
                    title: tool_label(*tool).into(),
                    slots: ModelRc::from(Rc::new(VecModel::from(
                        rows.iter().map(slot_row).collect::<Vec<_>>(),
                    ))),
                })
                .collect();
            window.set_slot_sections(ModelRc::from(Rc::new(VecModel::from(sections))));
            window.set_web_installed(web);
            window.set_sites_ready(sites_ready);
        });
    }

    /// How to connect to a service or a database; `back` returns to the
    /// databases panel.
    pub fn show_connection(
        &self,
        title: String,
        tool: Tool,
        slot: String,
        details: Vec<Detail>,
        database: String,
    ) {
        self.apply(move |window| {
            window.set_panel_notice(ui::Notice::default());
            window.set_panel(ui::Panel {
                kind: "connection".into(),
                title: title.into(),
                tool: tool_name(tool).into(),
                slot: slot.into(),
                details: ModelRc::from(Rc::new(VecModel::from(
                    details
                        .into_iter()
                        .map(|(label, value)| ui::Detail {
                            label: label.into(),
                            value: value.into(),
                        })
                        .collect::<Vec<_>>(),
                ))),
                back: !database.is_empty(),
                name: database.into(),
                ..ui::Panel::default()
            });
        });
    }

    /// Opens the databases panel of a MySQL slot, empty until its list comes.
    pub fn open_databases(&self, title: String, slot: String) {
        self.apply(move |window| {
            window.set_databases(strings(Vec::new()));
            window.set_db_loading(true);
            window.set_panel_notice(ui::Notice::default());
            window.set_panel(ui::Panel {
                kind: "databases".into(),
                title: title.into(),
                tool: "mysql".into(),
                slot: slot.into(),
                ..ui::Panel::default()
            });
        });
    }

    pub fn databases(&self, names: Vec<String>, clients: Vec<String>) {
        self.apply(move |window| {
            window.set_databases(strings(names));
            window.set_db_clients(strings(clients));
            window.set_db_loading(false);
        });
    }

    /// An error shown in the open panel.
    pub fn panel_notice(&self, notice: NoticeView) {
        self.apply(move |window| {
            window.set_db_loading(false);
            if window.get_panel().kind.is_empty() {
                window.set_notice(ui_notice(notice));
            } else {
                window.set_panel_notice(ui_notice(notice));
            }
        });
    }

    pub fn close_panel(&self) {
        self.apply(|window| {
            window.set_panel_notice(ui::Notice::default());
            window.set_panel(ui::Panel::default());
        });
    }

    pub fn offers(&self, offers: Vec<OfferView>) {
        self.apply(move |window| {
            let rows: Vec<ui::Offer> = offers.iter().map(offer).collect();
            window.set_offers(ModelRc::from(Rc::new(VecModel::from(rows))));
        });
    }

    pub fn task(&self, task: Option<TaskView>) {
        self.apply(move |window| {
            let megabytes = |bytes: u64| (bytes as f64 / 1_048_576.0) as f32;
            window.set_task(match task {
                Some(task) => ui::Task {
                    code: task.code.into(),
                    first: task.first.into(),
                    received: megabytes(task.received),
                    total: task.total.map_or(0.0, megabytes),
                },
                None => ui::Task::default(),
            });
        });
    }

    pub fn uninstall(&self, view: UninstallView) {
        self.apply(move |window| {
            let left = view.stage == 3 && view.rows.iter().any(|row| row.outcome != "done");
            window.set_uninstall(ui::Uninstall {
                stage: view.stage,
                left,
                rows: uninstall_rows(&view.rows),
                kept: uninstall_rows(&view.kept),
                sites: strings(view.sites),
                root: view.root.into(),
                data: view.data.into(),
                error: view.error.map(ui_notice).unwrap_or_default(),
            });
        });
    }

    pub fn ask(&self, code: &str, first: String) {
        self.ask_about(code, first, String::new(), String::new());
    }

    /// A question whose answer acts on `tool` and `target`.
    pub fn ask_about(&self, code: &str, first: String, tool: String, target: String) {
        let code = code.to_owned();
        self.apply(move |window| {
            window.set_ask(ui::Ask {
                code: code.into(),
                first: first.into(),
                tool: tool.into(),
                target: target.into(),
            });
        });
    }
}

/// Same row count: updated in place, so the list keeps its widgets and an
/// open menu stays open.
fn set_rows<T: Clone + 'static>(
    current: &ModelRc<T>,
    rows: Vec<T>,
    replace: impl FnOnce(ModelRc<T>),
) {
    match current.as_any().downcast_ref::<VecModel<T>>() {
        Some(model) if model.row_count() == rows.len() => {
            for (index, row) in rows.into_iter().enumerate() {
                model.set_row_data(index, row);
            }
        }
        Some(model) => model.set_vec(rows),
        None => replace(ModelRc::from(Rc::new(VecModel::from(rows)))),
    }
}

fn strings(values: Vec<String>) -> ModelRc<SharedString> {
    let values: Vec<SharedString> = values.into_iter().map(SharedString::from).collect();
    ModelRc::from(Rc::new(VecModel::from(values)))
}

/// A notice the window sends back, such as the one the user closed.
pub fn notice_view(notice: ui::Notice) -> NoticeView {
    NoticeView {
        code: notice.code.into(),
        first: notice.first.into(),
        second: notice.second.into(),
        action: notice.action.into(),
        target: notice.target.into(),
    }
}

pub fn ui_notice(notice: NoticeView) -> ui::Notice {
    ui::Notice {
        code: notice.code.into(),
        first: notice.first.into(),
        second: notice.second.into(),
        action: notice.action.into(),
        target: notice.target.into(),
    }
}

/// The sentence of a domain warning shown in the form.
pub fn domain_warning(code: okhre_proto::WarningCode, domain: &str) -> ui::Notice {
    let code = serde_json::to_value(code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    ui_notice(NoticeView::new(&code, domain, ""))
}

fn form_errors(field: Field, notice: NoticeView) -> ui::FormErrors {
    let mut errors = ui::FormErrors::default();
    let notice = ui_notice(notice);
    match field {
        Field::Path => errors.path = notice,
        Field::Name => errors.name = notice,
        Field::Docroot => errors.docroot = notice,
        Field::Php => errors.php = notice,
        Field::Domains => errors.domains = notice,
        Field::ProxyPort => errors.proxy_port = notice,
        Field::General => errors.general = notice,
    }
    errors
}

fn notices(warnings: &[okhre_proto::Warning]) -> ModelRc<ui::Notice> {
    ModelRc::from(Rc::new(VecModel::from(
        warnings
            .iter()
            .map(|warning| ui_notice(warning_notice(warning)))
            .collect::<Vec<_>>(),
    )))
}

/// Its warnings, and why its `.okhre.toml` is not used.
fn site_notices(view: &SiteView) -> ModelRc<ui::Notice> {
    let mut rows: Vec<ui::Notice> = view
        .warnings
        .iter()
        .map(|warning| ui_notice(warning_notice(warning)))
        .collect();
    if let Some(error) = &view.shared_error {
        rows.push(ui_notice(agent_notice(error)));
    }
    ModelRc::from(Rc::new(VecModel::from(rows)))
}

fn site(view: &SiteView) -> ui::Site {
    ui::Site {
        id: view.id.as_str().into(),
        name: view.name.as_str().into(),
        group: view.group.as_str().into(),
        group_start: view.group_start,
        path: view.path.as_str().into(),
        domain: view.domain.as_str().into(),
        more: count(view.more),
        php: view.php.as_str().into(),
        state: match view.state {
            ProjectState::Enabled => ui::SiteState::Enabled,
            ProjectState::Disabled => ui::SiteState::Disabled,
            ProjectState::Invalid => ui::SiteState::Invalid,
        },
        tone: tone(view.tone),
        url: view.url.as_str().into(),
        ejected: view.ejected,
        error: view
            .error
            .as_ref()
            .map(|error| ui_notice(agent_notice(error)))
            .unwrap_or_default(),
        warnings: site_notices(view),
        processes: ModelRc::from(Rc::new(VecModel::from(
            view.processes.iter().map(proc).collect::<Vec<_>>(),
        ))),
        processes_running: count(
            view.processes
                .iter()
                .filter(|process| process.state == ServiceState::Running)
                .count(),
        ),
        schedules: ModelRc::from(Rc::new(VecModel::from(
            view.schedules.iter().map(sched).collect::<Vec<_>>(),
        ))),
        collapsed: view.collapsed,
        shared_path: view.shared_path.as_str().into(),
        shared_waiting: view.shared_waiting,
        shared_commands: view.shared_commands.as_str().into(),
        shared_hash: view.shared_hash.as_str().into(),
    }
}

fn need_rows(needs: &[Need]) -> ModelRc<ui::NeedRow> {
    ModelRc::from(Rc::new(VecModel::from(
        needs
            .iter()
            .map(|need| ui::NeedRow {
                tool: tool_name(need.tool).into(),
                slot: need.slot.clone().unwrap_or_default().into(),
                kind: match need.kind {
                    NeedKind::Install => "install",
                    NeedKind::TurnOn => "turn_on",
                }
                .into(),
                title: need
                    .slot
                    .as_deref()
                    .map_or_else(
                        || tool_label(need.tool).to_owned(),
                        |slot| tool_title(need.tool, slot),
                    )
                    .into(),
            })
            .collect::<Vec<_>>(),
    )))
}

fn sched(view: &SchedView) -> ui::Sched {
    ui::Sched {
        index: count(view.index),
        cron: view.cron.as_str().into(),
        cmd: view.cmd.as_str().into(),
        when: view.when.kind.into(),
        time: view.when.time.as_str().into(),
        weekday: view.when.weekday.as_str().into(),
        last_run: view
            .last_run
            .as_deref()
            .map(clock_text)
            .unwrap_or_default()
            .into(),
        exited: view.exit_code.is_some(),
        exit_code: view.exit_code.unwrap_or(0),
        running: view.running,
        shared: view.shared,
        waiting: view.waiting,
        tone: tone(match (view.running, view.exit_code, &view.last_run) {
            (true, _, _) => Tone::Busy,
            (false, Some(0), _) => Tone::Ok,
            (false, Some(_), _) => Tone::Bad,
            (false, None, Some(_)) => Tone::Warn,
            (false, None, None) => Tone::Off,
        }),
    }
}

/// An agent timestamp on this computer's clock: `14:03` today, else
/// `2026-12-05 14:03`.
fn clock_text(rfc3339: &str) -> String {
    use okhre_platform::system::local_time;
    let Some(at) = okhre_core::time::parse_rfc3339(rfc3339).and_then(local_time) else {
        return rfc3339.to_owned();
    };
    let time = format!("{:02}:{:02}", at.hour, at.minute);
    let today = local_time(std::time::SystemTime::now())
        .is_some_and(|now| (now.year, now.month, now.day) == (at.year, at.month, at.day));
    if today {
        time
    } else {
        format!("{:04}-{:02}-{:02} {time}", at.year, at.month, at.day)
    }
}

/// A log line's time on this computer's clock, `2026-12-05 14:03:05`; empty
/// for a line without one.
fn log_time(rfc3339: &str) -> String {
    use okhre_platform::system::local_time;
    match okhre_core::time::parse_rfc3339(rfc3339).and_then(local_time) {
        Some(at) => format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            at.year, at.month, at.day, at.hour, at.minute, at.second
        ),
        None => String::new(),
    }
}

fn proc(view: &ProcView) -> ui::Proc {
    ui::Proc {
        name: view.name.as_str().into(),
        service: view.service.as_str().into(),
        cmd: view.cmd.as_str().into(),
        cwd: view.cwd.as_str().into(),
        autostart: view.autostart,
        restart: view.restart.into(),
        state: state(view.state),
        tone: tone(crate::state::tone(view.state)),
        on: is_on(view.state),
        exited: view.exit_code.is_some(),
        exit_code: view.exit_code.unwrap_or(0),
        shared: view.shared,
        waiting: view.waiting,
    }
}

fn slot_row(view: &SlotView) -> ui::SlotRow {
    let data = data_folder(view.tool, &view.slot).unwrap_or_default();
    ui::SlotRow {
        tool: tool_name(view.tool).into(),
        slot: view.slot.as_str().into(),
        title: tool_title(view.tool, &view.slot).into(),
        active: view.active.as_str().into(),
        manual: view.manual,
        previous: view.previous.as_str().into(),
        warnings: notices(&view.warnings),
        newer: view.newer.as_str().into(),
        hold: view.hold,
        in_use: view.selected,
        data_folder: data.0.into(),
        data_name: data.1.into(),
        min: view.pool.map_or(0, |pool| i32::from(pool.min)),
        max: view.pool.map_or(0, |pool| i32::from(pool.max)),
        idle: view
            .pool
            .map_or(0, |pool| i32::try_from(pool.idle).unwrap_or(i32::MAX)),
        allowed: view.allowed,
        xdebug: view.xdebug.as_str().into(),
    }
}

fn offer(view: &OfferView) -> ui::Offer {
    ui::Offer {
        tool: tool_name(view.tool).into(),
        slot: view.slot.as_str().into(),
        title: tool_title(view.tool, &view.slot).into(),
        version: view.version.as_str().into(),
        verified: view.verified,
        installed: view.installed,
        support: view.support.as_str().into(),
        date: view.date.as_str().into(),
    }
}

/// Same number of rows: updated in place, so the list keeps its widgets.
/// Returns a new model to set otherwise.
fn replace_groups(current: &ModelRc<ui::Group>, views: &[GroupView]) -> Option<ModelRc<ui::Group>> {
    let rows: Vec<ui::Group> = views.iter().map(group).collect();
    match current.as_any().downcast_ref::<VecModel<ui::Group>>() {
        Some(model) if model.row_count() == rows.len() => {
            for (index, row) in rows.into_iter().enumerate() {
                model.set_row_data(index, row);
            }
            None
        }
        Some(model) => {
            model.set_vec(rows);
            None
        }
        None => Some(ModelRc::from(Rc::new(VecModel::from(rows)))),
    }
}

/// Appends without rebuilding, so a busy log does not recreate every row.
fn apply_log(model: &VecModel<ui::LogRow>, change: LogChange) {
    match change {
        LogChange::Reset(rows) => model.set_vec(rows.iter().map(log_row).collect::<Vec<_>>()),
        LogChange::Append(rows) => {
            for row in &rows {
                if model.row_count() >= LOG_ENTRIES {
                    model.remove(0);
                }
                model.push(log_row(row));
            }
        }
    }
}

fn log_row(row: &LogRow) -> ui::LogRow {
    let (status, state, text) = match &row.kind {
        LogKind::Line(text) => (false, ServiceState::Stopped, text.as_str()),
        LogKind::Status(state) => (true, *state, ""),
    };
    ui::LogRow {
        time: log_time(&row.at).into(),
        tag: row.tag.as_str().into(),
        status,
        state: self::state(state),
        tone: tone(crate::state::tone(state)),
        text: text.into(),
    }
}

fn summary(view: &Summary) -> ui::Summary {
    let active: Vec<ui::Group> = view.active.iter().map(group).collect();
    let attention: Vec<ui::Member> = view
        .attention
        .iter()
        .map(|member| self::member(member, false))
        .collect();
    ui::Summary {
        on: count(view.on),
        active: ModelRc::from(Rc::new(VecModel::from(active))),
        attention: ModelRc::from(Rc::new(VecModel::from(attention))),
        commands_running: count(view.commands_running),
        commands_total: count(view.commands_total),
    }
}

fn group(view: &GroupView) -> ui::Group {
    let members: Vec<ui::Member> = view
        .members
        .iter()
        .map(|member| self::member(member, view.pool))
        .collect();
    ui::Group {
        name: view.name.as_str().into(),
        title: view.title.as_str().into(),
        pool: view.pool,
        run_switch: view.run_switch,
        running: count(view.running),
        total: count(view.members.len()),
        tone: tone(view.tone),
        state: view
            .members
            .first()
            .map_or(ui::SvcState::Stopped, |member| state(member.state)),
        on: view.members.iter().any(|member| is_on(member.state)),
        restarts: count(view.restarts as usize),
        port_low: i32::from(view.ports.0),
        port_high: i32::from(view.ports.1),
        expanded: view.expanded,
        members: ModelRc::from(Rc::new(VecModel::from(members))),
        error: view
            .error
            .as_ref()
            .map(|error| ui_notice(agent_notice(error)))
            .unwrap_or_default(),
        warnings: ModelRc::from(Rc::new(VecModel::from(
            view.warnings
                .iter()
                .map(|warning| ui_notice(warning_notice(warning)))
                .collect::<Vec<_>>(),
        ))),
        tool: view
            .tool
            .as_ref()
            .map(|(tool, _)| tool_name(*tool))
            .unwrap_or_default()
            .into(),
        slot: view
            .tool
            .as_ref()
            .map(|(_, slot)| slot.as_str())
            .unwrap_or_default()
            .into(),
        run: view.run,
        second_port: view.second_port.map_or(0, i32::from),
        busy: count(view.busy),
        queued: i32::try_from(view.queued).unwrap_or(i32::MAX),
    }
}

fn member(view: &MemberView, in_pool: bool) -> ui::Member {
    let short = if in_pool {
        member_tag(&view.name)
    } else {
        &view.name
    };
    ui::Member {
        name: view.name.as_str().into(),
        short: SharedString::from(short),
        state: state(view.state),
        tone: tone(view.tone),
        on: is_on(view.state),
        pid: view
            .pid
            .map_or(0, |pid| i32::try_from(pid).unwrap_or(i32::MAX)),
        port: i32::from(view.port),
        restarts: count(view.restarts as usize),
        exited: view.exit_code.is_some(),
        exit_code: view.exit_code.unwrap_or(0),
    }
}

fn count(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn tone(tone: Tone) -> ui::Tone {
    match tone {
        Tone::Ok => ui::Tone::Ok,
        Tone::Busy => ui::Tone::Busy,
        Tone::Warn => ui::Tone::Warn,
        Tone::Bad => ui::Tone::Bad,
        Tone::Off => ui::Tone::Off,
    }
}

fn state(state: ServiceState) -> ui::SvcState {
    match state {
        ServiceState::Stopped => ui::SvcState::Stopped,
        ServiceState::Starting => ui::SvcState::Starting,
        ServiceState::Running => ui::SvcState::Running,
        ServiceState::Backoff => ui::SvcState::Backoff,
        ServiceState::Stopping => ui::SvcState::Stopping,
        ServiceState::Failed => ui::SvcState::Failed,
    }
}
