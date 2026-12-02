// SPDX-License-Identifier: GPL-3.0-or-later

//! The background thread: a tokio runtime that talks to the agent and pushes
//! what changed to the window. It never touches Slint types itself; see
//! `view` for that.

use std::time::{Duration, SystemTime};

use ochre_core::layout::{Layout, agent_root};
use ochre_proto::client::{Caller, Client, ClientError};
use ochre_proto::{
    Call, ErrorBody, ErrorCode, Event, Hello, LogLines, LogsTail, PROTOCOL_VERSION, ServiceStatus,
    Subscribe, Target, Topic, Warning, WarningCode,
};
use serde_json::{Map, Value};
use tokio::sync::mpsc;

use crate::state::{State, without_stamp};
use crate::view::{Connection, NoticeView, Ui};

const AGENT_EXE: &str = "ochre-agent.exe";
const RETRY: Duration = Duration::from_secs(2);
const START_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Start,
    Stop,
    Restart,
}

#[derive(Debug)]
pub enum UiCommand {
    Act { action: Action, target: String },
    SelectLog(String),
    ToggleGroup(String),
    StartAgent,
}

pub fn spawn(ui: Ui) -> anyhow::Result<mpsc::UnboundedSender<UiCommand>> {
    let (commands_tx, commands) = mpsc::unbounded_channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::Builder::new()
        .name("ochre-backend".to_owned())
        .spawn(move || {
            let backend = Backend {
                ui,
                state: State::default(),
            };
            runtime.block_on(backend.run(commands));
        })?;
    Ok(commands_tx)
}

struct Backend {
    ui: Ui,
    state: State,
}

impl Backend {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<UiCommand>) {
        let mut started: Option<Client> = None;
        loop {
            let attempt = match started.take() {
                Some(client) => Ok(client),
                None => connect().await,
            };
            match attempt {
                Ok(client) => {
                    if !self.session(client, &mut commands).await {
                        return;
                    }
                }
                Err(ClientError::NotRunning) => {}
                Err(err) => tracing::warn!("cannot connect to the agent: {err}"),
            }
            self.state.clear();
            self.push_services();
            self.ui.connection(Connection::Disconnected, String::new());

            let retry = tokio::time::sleep(RETRY);
            tokio::pin!(retry);
            loop {
                tokio::select! {
                    _ = &mut retry => break,
                    command = commands.recv() => match command {
                        None => return,
                        Some(UiCommand::StartAgent) => {
                            started = self.start_agent().await;
                            break;
                        }
                        Some(UiCommand::SelectLog(name)) => self.select_log(&name, None).await,
                        Some(UiCommand::ToggleGroup(group)) => {
                            self.state.toggle(&group);
                            self.push_services();
                        }
                        Some(UiCommand::Act { .. }) => {}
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
        // Subscribed before the list is read, so no change falls in between;
        // State::update drops events older than what the list returned.
        let subscribe = Call::Subscribe(Subscribe {
            topics: vec![Topic::Status, Topic::Logs],
        });
        if let Err(err) = caller.call(subscribe).await {
            self.ui.notice(notice(&err));
            return true;
        }
        if let Err(err) = self.refresh(&caller).await {
            self.ui.notice(notice(&err));
            return true;
        }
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
            }
            Event::LogLine { service, line } => {
                self.state.push_line(&service, line);
                self.push_log();
            }
            Event::EventsDropped { .. } => {
                if let Err(err) = self.refresh(caller).await {
                    self.ui.notice(notice(&err));
                }
            }
            // The GUI shows slots and projects in Task 6.
            Event::PortReassigned { .. }
            | Event::ProjectChanged { .. }
            | Event::HostsOutOfSync { .. }
            | Event::ServiceFailed { .. }
            | Event::SlotChanged { .. }
            | Event::DownloadProgress { .. }
            | Event::SlotUpdated { .. }
            | Event::SlotUpdateRolledBack { .. } => {}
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
                // A restart takes seconds; events must keep flowing meanwhile.
                let caller = caller.clone();
                let ui = self.ui.clone();
                tokio::spawn(async move {
                    if let Err(err) = caller.call(call).await {
                        ui.notice(notice(&err));
                    }
                });
            }
            UiCommand::SelectLog(name) => self.select_log(&name, Some(caller)).await,
            UiCommand::ToggleGroup(group) => {
                self.state.toggle(&group);
                self.push_services();
            }
            UiCommand::StartAgent => {}
        }
    }

    async fn refresh(&mut self, caller: &Caller) -> Result<(), ClientError> {
        let value = caller.call(Call::StatusList).await?;
        let services: Vec<ServiceStatus> = parse(value)?;
        self.state.replace_all(services);
        self.push_services();
        self.push_log();
        Ok(())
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
                        self.state
                            .push_line(&service, without_stamp(&line).to_owned());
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

    /// Launches the agent like `ochre agent start` and waits until it answers.
    async fn start_agent(&mut self) -> Option<Client> {
        self.ui.connection(Connection::StartingAgent, String::new());
        let failed = |detail: String| NoticeView {
            code: "agent_start_failed".to_owned(),
            first: detail,
            second: String::new(),
        };
        let exe = match std::env::current_exe() {
            Ok(path) => path.with_file_name(AGENT_EXE),
            Err(err) => {
                self.ui.notice(failed(err.to_string()));
                return None;
            }
        };
        // Started without --root, the agent takes OCHRE_ROOT or its own folder.
        let startup_error = exe
            .parent()
            .and_then(|dir| agent_root(None, dir).ok())
            .map(|root| Layout::new(root).startup_error_file());
        let launched = SystemTime::now();
        let mut child = match ochre_platform::launch::spawn_detached(&exe, &[]) {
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
                    .and_then(|path| ochre_proto::read_startup_error(path, launched));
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

    fn push_services(&self) {
        let groups = self.state.groups();
        let summary = self.state.summary(&groups);
        let log_group = groups
            .iter()
            .find(|group| Some(group.name.as_str()) == self.state.log_target())
            .cloned();
        self.ui.services(groups, summary, log_group);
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

async fn connect() -> Result<Client, ClientError> {
    let sid = ochre_platform::pipe::current_user_sid()
        .map_err(|err| ClientError::Connection(err.to_string()))?;
    Client::connect(
        &ochre_proto::pipe_name(&sid),
        Hello {
            protocol: PROTOCOL_VERSION,
            client: "gui".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
    )
    .await
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, ClientError> {
    serde_json::from_value(value)
        .map_err(|err| ClientError::Connection(format!("unexpected answer from the agent: {err}")))
}

fn notice(err: &ClientError) -> NoticeView {
    match err {
        ClientError::Agent(body) => agent_notice(body),
        ClientError::NotRunning => NoticeView {
            code: "connection_failed".to_owned(),
            first: "not running".to_owned(),
            second: String::new(),
        },
        ClientError::Connection(text) => NoticeView {
            code: "connection_failed".to_owned(),
            first: text.clone(),
            second: String::new(),
        },
        ClientError::NotOurs => NoticeView {
            code: "pipe_owner_mismatch".to_owned(),
            first: String::new(),
            second: String::new(),
        },
    }
}

fn param_text(params: &Map<String, Value>, key: &str) -> String {
    match params.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

/// `port_in_use` as a sentence of `ui/texts.slint`; the other warnings do
/// not come with a service's status.
pub fn warning_notice(warning: &Warning) -> NoticeView {
    let param = |key: &str| param_text(&warning.params, key);
    let code = match warning.code {
        WarningCode::PortInUse => match param("process").as_str() {
            "System" => "port_in_use_http_sys",
            "" => "port_in_use_unknown",
            _ => "port_in_use",
        }
        .to_owned(),
        _ => serde_json::to_value(warning.code)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default(),
    };
    NoticeView {
        code,
        first: param("port"),
        second: param("process"),
    }
}

/// Picks the parameters each code's sentence uses (see `ui/texts.slint`).
pub fn agent_notice(body: &ErrorBody) -> NoticeView {
    let param = |key: &str| param_text(&body.params, key);
    let (first, second) = match body.code {
        ErrorCode::UnknownMethod => (param("method"), String::new()),
        ErrorCode::InvalidParams | ErrorCode::InternalError => (param("detail"), String::new()),
        ErrorCode::ServiceNotFound | ErrorCode::ServiceAlreadyRunning => {
            (param("name"), String::new())
        }
        ErrorCode::PortUnavailable => (param("service"), param("tried")),
        ErrorCode::NginxConfigInvalid => (param("output"), String::new()),
        ErrorCode::BinaryNotFound if body.params.contains_key("tool") => {
            (param("tool"), String::new())
        }
        ErrorCode::VcRuntimeMissing | ErrorCode::BinaryNotFound => (param("path"), String::new()),
        ErrorCode::ProtocolMismatch | ErrorCode::AgentAlreadyRunning => {
            (String::new(), String::new())
        }
        ErrorCode::ConfigInvalid => {
            let mut place = param("file");
            if body.params.contains_key("line") {
                place = format!("{place}:{}", param("line"));
            }
            let reason = param("reason");
            let second = if reason == "syntax" {
                param("detail")
            } else {
                param("key")
            };
            (place, second)
        }
        // Not reachable from the GUI before it manages slots and projects (Task 6): the
        // fallback sentence shows the code and its parameters.
        ErrorCode::SlotNotFound
        | ErrorCode::SlotInUse
        | ErrorCode::SlotOnHold
        | ErrorCode::VersionNotFound
        | ErrorCode::VersionAlreadyInstalled
        | ErrorCode::NoPreviousVersion
        | ErrorCode::DownloadFailed
        | ErrorCode::IndexInvalid
        | ErrorCode::ChecksumMismatch
        | ErrorCode::ChecksumUnavailable
        | ErrorCode::PhpBuildUnsupported
        | ErrorCode::BinaryNotIdentified
        | ErrorCode::SlotUpdateRolledBack
        | ErrorCode::PathNotAllowed
        | ErrorCode::DomainInvalid
        | ErrorCode::DomainInUse
        | ErrorCode::ProjectNotFound
        | ErrorCode::ProjectExists
        | ErrorCode::HelperFailed
        | ErrorCode::MkcertNotFound
        | ErrorCode::CaInUse => (
            format!(
                "{} {}",
                serde_json::to_value(body.code)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                Value::Object(body.params.clone())
            ),
            String::new(),
        ),
    };
    let mut code = serde_json::to_value(body.code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    // One sentence per reason: `config_invalid_unknown_key` and so on.
    if body.code == ErrorCode::ConfigInvalid {
        code = format!("{code}_{}", param("reason"));
    }
    if body.code == ErrorCode::BinaryNotFound && body.params.contains_key("tool") {
        code.push_str("_tool");
    }
    NoticeView {
        code,
        first,
        second,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_errors_name_the_reason_and_the_place() {
        let body = ErrorBody::new(ErrorCode::ConfigInvalid)
            .with("file", r"D:\ochre\etc\app.toml")
            .with("reason", "unknown_key")
            .with("key", "nginx.port")
            .with("line", 3);
        let view = agent_notice(&body);
        assert_eq!(view.code, "config_invalid_unknown_key");
        assert_eq!(view.first, r"D:\ochre\etc\app.toml:3");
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
        assert_eq!(view.second, "[15841,25841]");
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
    }

    #[test]
    fn connection_errors_have_a_gui_code() {
        let view = notice(&ClientError::Connection("pipe broken".to_owned()));
        assert_eq!(view.code, "connection_failed");
        assert_eq!(view.first, "pipe broken");
    }
}
