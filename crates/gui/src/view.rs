// SPDX-License-Identifier: GPL-3.0-or-later

//! Hands updates from the backend thread to the window. Every Slint type is
//! built inside `upgrade_in_event_loop`, on the UI thread.

use std::rc::Rc;

use ochre_proto::ServiceState;
use slint::{Model, ModelRc, SharedString, VecModel};

use crate::backend::{agent_notice, warning_notice};
use crate::state::{
    GroupView, LOG_ENTRIES, LogChange, LogKind, LogRow, MemberView, Summary, Tone, is_on,
    member_number,
};
use crate::ui;

#[derive(Debug, Clone, Copy)]
pub enum Connection {
    Connected,
    Disconnected,
    StartingAgent,
}

/// An error code with the parameters its sentence needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeView {
    pub code: String,
    pub first: String,
    pub second: String,
}

#[derive(Clone)]
pub struct Ui(slint::Weak<ui::AppWindow>);

impl Ui {
    pub fn new(window: &ui::AppWindow) -> Self {
        use slint::ComponentHandle;
        Ui(window.as_weak())
    }

    fn apply(&self, update: impl FnOnce(ui::AppWindow) + Send + 'static) {
        // Fails only once the event loop has ended, when nothing is shown.
        let _ = self.0.upgrade_in_event_loop(update);
    }

    pub fn connection(&self, connection: Connection, agent_version: String) {
        self.apply(move |window| {
            window.set_connection(match connection {
                Connection::Connected => ui::Conn::Connected,
                Connection::Disconnected => ui::Conn::Disconnected,
                Connection::StartingAgent => ui::Conn::StartingAgent,
            });
            window.set_agent_version(agent_version.into());
        });
    }

    pub fn services(&self, groups: Vec<GroupView>, summary: Summary, log_group: Option<GroupView>) {
        self.apply(move |window| {
            let rows: Vec<ui::Group> = groups.iter().map(group).collect();
            let current = window.get_groups();
            match current.as_any().downcast_ref::<VecModel<ui::Group>>() {
                // Same rows: update in place so the list keeps its widgets.
                Some(model) if model.row_count() == rows.len() => {
                    for (index, row) in rows.into_iter().enumerate() {
                        model.set_row_data(index, row);
                    }
                }
                Some(model) => model.set_vec(rows),
                None => window.set_groups(ModelRc::from(Rc::new(VecModel::from(rows)))),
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
}

fn ui_notice(notice: NoticeView) -> ui::Notice {
    ui::Notice {
        code: notice.code.into(),
        first: notice.first.into(),
        second: notice.second.into(),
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
    }
}

fn member(view: &MemberView, in_pool: bool) -> ui::Member {
    let short = if in_pool {
        member_number(&view.name)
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
