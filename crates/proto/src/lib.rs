// SPDX-License-Identifier: GPL-3.0-or-later

//! Protocol types (requests, responses, events, error codes) exchanged over
//! the agent's named pipe as newline-delimited JSON: one object per line.

#[cfg(all(feature = "client", windows))]
pub mod client;

use std::path::Path;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Bumped by any breaking change to a message.
pub const PROTOCOL_VERSION: u32 = 1;

/// `\\.\pipe\ochre-agent-<SID>`: one agent per Windows user, so two users on
/// one PC neither clash nor see each other's pipe.
pub fn pipe_name(user_sid: &str) -> String {
    format!(r"\\.\pipe\ochre-agent-{user_sid}")
}

pub type RequestId = u64;

/// A call with its typed parameters. On the wire: `{"id", "method", "params"}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    Hello(Hello),
    StatusList,
    ServiceStart(Target),
    ServiceStop(Target),
    ServiceRestart(Target),
    ConfigReload,
    LogsTail(LogsTail),
    Subscribe(Subscribe),
    AgentShutdown,
    SlotList(ToolParams),
    SlotAvailable(ToolParams),
    SlotInstall(SlotInstall),
    SlotUpdate(SlotParams),
    SlotRollback(SlotParams),
    SlotRemove(SlotParams),
    SlotRescan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    /// `cli`, `gui`, …
    pub client: String,
    pub version: String,
}

/// A service (`php84-2`), a group (`php84`) or `all`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub name: String,
}

pub const DEFAULT_TAIL_LINES: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogsTail {
    pub service: String,
    #[serde(default = "default_tail_lines")]
    pub lines: u32,
}

fn default_tail_lines() -> u32 {
    DEFAULT_TAIL_LINES
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Topic {
    Status,
    Logs,
    /// Installs, updates and their download progress.
    Slots,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    Php,
    Nginx,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolParams {
    pub tool: Tool,
}

/// `version` is a slot (`8.4`: its newest patch) or an exact version; None
/// takes the tool's default slot (nginx: the newest stable).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotInstall {
    pub tool: Tool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The user accepted a build without a published checksum.
    #[serde(default)]
    pub unverified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotParams {
    pub tool: Tool,
    pub slot: String,
    /// `slot.update` only: as for `slot.install`.
    #[serde(default)]
    pub unverified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscribe {
    pub topics: Vec<Topic>,
}

impl Call {
    pub fn method(&self) -> &'static str {
        match self {
            Call::Hello(_) => "hello",
            Call::StatusList => "status.list",
            Call::ServiceStart(_) => "service.start",
            Call::ServiceStop(_) => "service.stop",
            Call::ServiceRestart(_) => "service.restart",
            Call::ConfigReload => "config.reload",
            Call::LogsTail(_) => "logs.tail",
            Call::Subscribe(_) => "subscribe",
            Call::AgentShutdown => "agent.shutdown",
            Call::SlotList(_) => "slot.list",
            Call::SlotAvailable(_) => "slot.available",
            Call::SlotInstall(_) => "slot.install",
            Call::SlotUpdate(_) => "slot.update",
            Call::SlotRollback(_) => "slot.rollback",
            Call::SlotRemove(_) => "slot.remove",
            Call::SlotRescan => "slot.rescan",
        }
    }

    fn params(&self) -> Value {
        let value = match self {
            Call::Hello(p) => serde_json::to_value(p),
            Call::ServiceStart(p) | Call::ServiceStop(p) | Call::ServiceRestart(p) => {
                serde_json::to_value(p)
            }
            Call::LogsTail(p) => serde_json::to_value(p),
            Call::Subscribe(p) => serde_json::to_value(p),
            Call::SlotList(p) | Call::SlotAvailable(p) => serde_json::to_value(p),
            Call::SlotInstall(p) => serde_json::to_value(p),
            Call::SlotUpdate(p) | Call::SlotRollback(p) | Call::SlotRemove(p) => {
                serde_json::to_value(p)
            }
            Call::StatusList | Call::ConfigReload | Call::AgentShutdown | Call::SlotRescan => {
                return json!({});
            }
        };
        value.unwrap_or_else(|_| json!({}))
    }

    fn from_parts(method: &str, params: Value) -> Result<Call, ErrorBody> {
        fn typed<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, ErrorBody> {
            serde_json::from_value(params).map_err(|err| {
                ErrorBody::new(ErrorCode::InvalidParams).with("detail", err.to_string())
            })
        }
        // Methods without parameters accept `null`, `{}` or no `params` at all.
        let params = if params.is_null() { json!({}) } else { params };
        Ok(match method {
            "hello" => Call::Hello(typed(params)?),
            "status.list" => Call::StatusList,
            "service.start" => Call::ServiceStart(typed(params)?),
            "service.stop" => Call::ServiceStop(typed(params)?),
            "service.restart" => Call::ServiceRestart(typed(params)?),
            "config.reload" => Call::ConfigReload,
            "logs.tail" => Call::LogsTail(typed(params)?),
            "subscribe" => Call::Subscribe(typed(params)?),
            "agent.shutdown" => Call::AgentShutdown,
            "slot.list" => Call::SlotList(typed(params)?),
            "slot.available" => Call::SlotAvailable(typed(params)?),
            "slot.install" => Call::SlotInstall(typed(params)?),
            "slot.update" => Call::SlotUpdate(typed(params)?),
            "slot.rollback" => Call::SlotRollback(typed(params)?),
            "slot.remove" => Call::SlotRemove(typed(params)?),
            "slot.rescan" => Call::SlotRescan,
            other => {
                return Err(ErrorBody::new(ErrorCode::UnknownMethod).with("method", other));
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: RequestId,
    pub call: Call,
}

#[derive(Serialize, Deserialize)]
struct RawRequest {
    id: Option<RequestId>,
    method: String,
    #[serde(default)]
    params: Value,
}

/// A line the agent could not turn into a [`Request`]. `id` is set when the
/// line had a readable one, so the error can still be matched to the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadRequest {
    pub id: Option<RequestId>,
    pub error: ErrorBody,
}

impl Request {
    pub fn new(id: RequestId, call: Call) -> Self {
        Request { id, call }
    }

    pub fn to_line(&self) -> String {
        let raw = RawRequest {
            id: Some(self.id),
            method: self.call.method().to_owned(),
            params: self.call.params(),
        };
        to_line(&raw)
    }

    pub fn parse(line: &str) -> Result<Request, BadRequest> {
        let raw: RawRequest = serde_json::from_str(line).map_err(|err| BadRequest {
            id: serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|v| v.get("id").and_then(Value::as_u64)),
            error: ErrorBody::new(ErrorCode::InvalidParams).with("detail", err.to_string()),
        })?;
        let Some(id) = raw.id else {
            return Err(BadRequest {
                id: None,
                error: ErrorBody::new(ErrorCode::InvalidParams).with("detail", "missing id"),
            });
        };
        Call::from_parts(&raw.method, raw.params)
            .map(|call| Request { id, call })
            .map_err(|error| BadRequest {
                id: Some(id),
                error,
            })
    }
}

/// `{"id", "result"}` or `{"id", "error"}`. `id` is null only for a line
/// whose id could not be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub id: Option<RequestId>,
    #[serde(flatten)]
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Result(Value),
    Error(ErrorBody),
}

impl Response {
    pub fn ok(id: RequestId, result: impl Serialize) -> Self {
        Response {
            id: Some(id),
            outcome: Outcome::Result(serde_json::to_value(result).unwrap_or(Value::Null)),
        }
    }

    pub fn error(id: Option<RequestId>, error: ErrorBody) -> Self {
        Response {
            id,
            outcome: Outcome::Error(error),
        }
    }

    pub fn to_line(&self) -> String {
        to_line(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloResult {
    pub protocol: u32,
    pub agent_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    pub started: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stopped {
    pub stopped: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restarted {
    pub restarted: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLines {
    pub lines: Vec<String>,
}

/// `{}`: the result of calls that return nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Empty {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    Stopped,
    Starting,
    Running,
    Backoff,
    Stopping,
    Failed,
}

/// One entry of `status.list`, also the payload of `status_changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub service: String,
    pub group: Option<String>,
    pub state: ServiceState,
    pub pid: Option<u32>,
    pub port: u16,
    pub restarts: u32,
    /// When `state` last changed, RFC 3339 UTC.
    pub since: String,
    /// Why the service cannot run: `binary_not_found { tool }` for an nginx
    /// that is not installed while sites exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
    /// Such as `port_in_use` when nginx could not get its preferred port.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
}

/// A notice that never blocks anything, such as an old PHP branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Warning {
    pub code: WarningCode,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, Value>,
}

impl Warning {
    pub fn new(code: WarningCode) -> Self {
        Warning {
            code,
            params: Map::new(),
        }
    }

    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.params.insert(key.to_owned(), value.into());
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningCode {
    /// `slot`, `until`: the branch only gets security fixes.
    PhpSecurityOnly,
    /// `slot`, `since`: the branch gets no fixes at all.
    PhpEndOfLife,
    /// `paths`: folders the user placed under `bin/`, left on disk.
    ManualFoldersKept,
    /// `slot`: sites use a version that is not installed.
    SlotNotInstalled,
    /// `slot`: neither the newest stable nor the newest mainline nginx.
    NginxUnsupported,
    /// `port`, `pid`, and `process` (`httpd.exe`, `System` for http.sys) when
    /// it could be read: another program holds the port nginx wanted.
    PortInUse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviousInfo {
    pub version: String,
    pub keep_until: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchInfo {
    pub version: String,
    pub folder: String,
    /// `manual` or `download`.
    pub source: String,
    pub verified: bool,
    pub compiler: Option<String>,
    pub installed: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotInfo {
    pub tool: Tool,
    pub slot: String,
    pub active: Option<String>,
    pub previous: Option<PreviousInfo>,
    pub patches: Vec<PatchInfo>,
    pub hold: bool,
    /// The sites that use the slot.
    pub used_by: Vec<String>,
    pub warnings: Vec<Warning>,
}

/// A folder under `bin/` that is not a usable build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unidentified {
    pub tool: Tool,
    pub folder: String,
    pub error: ErrorBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotList {
    pub slots: Vec<SlotInfo>,
    pub unidentified: Vec<Unidentified>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailableVersion {
    pub version: String,
    pub slot: String,
    /// False when the publisher gives no checksum.
    pub verified: bool,
    pub installed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchInfo {
    pub slot: String,
    /// `active`, `security_only` or `end_of_life`.
    pub support: String,
    /// The end of security support (`security_only`) or when it ended.
    pub date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Available {
    pub tool: Tool,
    /// Newest first.
    pub versions: Vec<AvailableVersion>,
    /// Empty when the branch list could not be fetched.
    pub branches: Vec<BranchInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotInstalled {
    pub tool: Tool,
    pub slot: String,
    pub version: String,
    pub verified: bool,
    /// The slot had no active patch, so this one became active.
    pub active: bool,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotUpdated {
    pub tool: Tool,
    pub slot: String,
    pub from: Option<String>,
    pub to: String,
    /// False when the newest patch was already active.
    pub updated: bool,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotRolledBack {
    pub tool: Tool,
    pub slot: String,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotRemoved {
    pub tool: Tool,
    pub slot: String,
    /// Downloaded folders that were deleted.
    pub deleted: Vec<String>,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchFound {
    pub tool: Tool,
    pub slot: String,
    pub version: String,
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rescanned {
    pub added: Vec<PatchFound>,
    pub unidentified: Vec<Unidentified>,
}

/// Pushed to clients that called `subscribe`. On the wire: `{"event", "params"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "params", rename_all = "snake_case")]
pub enum Event {
    StatusChanged(ServiceStatus),
    LogLine {
        service: String,
        line: String,
    },
    PortReassigned {
        service: String,
        old: u16,
        new: u16,
    },
    ServiceFailed {
        service: String,
        restarts: u32,
    },
    /// This client read too slowly and `count` events were skipped.
    EventsDropped {
        count: u64,
    },
    SlotChanged {
        tool: Tool,
        slot: String,
    },
    /// At most every 250 ms while a download runs.
    DownloadProgress {
        tool: Tool,
        version: String,
        received: u64,
        total: Option<u64>,
    },
    SlotUpdated {
        tool: Tool,
        slot: String,
        from: Option<String>,
        to: String,
    },
    /// The new patch's services did not all reach `running`; `service` is
    /// the first that failed, and `from` is active again.
    SlotUpdateRolledBack {
        tool: Tool,
        slot: String,
        from: String,
        to: String,
        service: String,
    },
}

impl Event {
    pub fn topic(&self) -> Option<Topic> {
        match self {
            Event::StatusChanged(_)
            | Event::PortReassigned { .. }
            | Event::ServiceFailed { .. } => Some(Topic::Status),
            Event::LogLine { .. } => Some(Topic::Logs),
            Event::SlotChanged { .. }
            | Event::DownloadProgress { .. }
            | Event::SlotUpdated { .. }
            | Event::SlotUpdateRolledBack { .. } => Some(Topic::Slots),
            Event::EventsDropped { .. } => None,
        }
    }

    pub fn to_line(&self) -> String {
        to_line(self)
    }
}

/// What a client reads: a response to one of its calls, or an event.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerMessage {
    Response(Response),
    Event(Event),
}

impl ServerMessage {
    pub fn parse(line: &str) -> Result<ServerMessage, serde_json::Error> {
        let value: Value = serde_json::from_str(line)?;
        if value.get("event").is_some() {
            serde_json::from_value(value).map(ServerMessage::Event)
        } else {
            serde_json::from_value(value).map(ServerMessage::Response)
        }
    }
}

/// Stable once released; clients translate them, the agent never sends prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    ProtocolMismatch,
    UnknownMethod,
    InvalidParams,
    ServiceNotFound,
    ServiceAlreadyRunning,
    PortUnavailable,
    NginxConfigInvalid,
    VcRuntimeMissing,
    /// `path`, or `tool` when that tool has no installed version.
    BinaryNotFound,
    AgentAlreadyRunning,
    /// `file`, `reason` (`missing`, `unreadable`, `syntax`, `unknown_key`,
    /// `missing_key`, `invalid_value`), and when known `key`, `line` and the
    /// TOML parser's own `detail`.
    ConfigInvalid,
    /// `tool`, `slot`.
    SlotNotFound,
    /// `tool`, `slot`, `sites`: sites still use it.
    SlotInUse,
    /// `tool`, `slot`: `hold = true` in app.toml.
    SlotOnHold,
    /// `tool`, `version`: not offered by the publisher, or not installed.
    VersionNotFound,
    /// `tool`, `version`.
    VersionAlreadyInstalled,
    /// `tool`, `slot`: nothing to roll back to.
    NoPreviousVersion,
    /// `url`, and `status` when the server answered.
    DownloadFailed,
    /// `url`: an index that does not read as expected.
    IndexInvalid,
    /// `file`: the download or the publisher's two indexes disagree.
    ChecksumMismatch,
    /// `tool`, `version`: no published checksum and no `unverified`.
    ChecksumUnavailable,
    /// `reason`: `thread_safe` or `not_x64`.
    PhpBuildUnsupported,
    /// `folder`: its binary did not say what it is.
    BinaryNotIdentified,
    /// `tool`, `slot`, `from`, `to`, `service`: an update failed its health
    /// check and the old patch is active again.
    SlotUpdateRolledBack,
    InternalError,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, Value>,
}

impl ErrorBody {
    pub fn new(code: ErrorCode) -> Self {
        ErrorBody {
            code,
            params: Map::new(),
        }
    }

    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.params.insert(key.to_owned(), value.into());
        self
    }
}

/// An agent that stops during startup cannot answer on the pipe, so it leaves
/// its error in `run/startup-error.json` for the client that launched it.
/// Written through a temp file, so a reader never sees half of it.
pub fn write_startup_error(path: &Path, error: &ErrorBody) -> std::io::Result<()> {
    let partial = path.with_extension("json.partial");
    std::fs::write(&partial, to_line(error))?;
    std::fs::rename(&partial, path)
}

/// The startup error of an agent launched at `launched`; an older file is
/// from an earlier run and is ignored.
pub fn read_startup_error(path: &Path, launched: SystemTime) -> Option<ErrorBody> {
    let modified = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()?;
    if modified < launched {
        return None;
    }
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn to_line(value: &impl Serialize) -> String {
    // Serialising these types cannot fail: every map key is a string.
    serde_json::to_string(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_calls_round_trip() {
        round_trip(
            Call::SlotInstall(SlotInstall {
                tool: Tool::Php,
                version: Some("8.4".into()),
                unverified: false,
            }),
            r#"{"id":7,"method":"slot.install","params":{"tool":"php","version":"8.4","unverified":false}}"#,
        );
        round_trip(
            Call::SlotInstall(SlotInstall {
                tool: Tool::Nginx,
                version: None,
                unverified: false,
            }),
            r#"{"id":7,"method":"slot.install","params":{"tool":"nginx","unverified":false}}"#,
        );
        round_trip(
            Call::SlotUpdate(SlotParams {
                tool: Tool::Php,
                slot: "8.4".into(),
                unverified: true,
            }),
            r#"{"id":7,"method":"slot.update","params":{"tool":"php","slot":"8.4","unverified":true}}"#,
        );
        round_trip(
            Call::SlotList(ToolParams { tool: Tool::Nginx }),
            r#"{"id":7,"method":"slot.list","params":{"tool":"nginx"}}"#,
        );
        round_trip(
            Call::SlotRescan,
            r#"{"id":7,"method":"slot.rescan","params":{}}"#,
        );
        let unknown = Request::parse(r#"{"id":1,"method":"slot.list","params":{"tool":"perl"}}"#);
        assert_eq!(unknown.unwrap_err().error.code, ErrorCode::InvalidParams);
        let event = Event::DownloadProgress {
            tool: Tool::Php,
            version: "8.4.29".into(),
            received: 10,
            total: None,
        };
        assert_eq!(event.topic(), Some(Topic::Slots));
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            json!({"event": "download_progress", "params": {"tool": "php", "version": "8.4.29", "received": 10, "total": null}})
        );
    }

    fn round_trip(call: Call, wire: &str) {
        let request = Request::new(7, call);
        let line = request.to_line();
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap(),
            serde_json::from_str::<Value>(wire).unwrap()
        );
        assert_eq!(Request::parse(&line).unwrap(), request);
    }

    fn target(name: &str) -> Target {
        Target {
            name: name.to_owned(),
        }
    }

    #[test]
    fn every_request_round_trips() {
        round_trip(
            Call::Hello(Hello {
                protocol: 1,
                client: "cli".into(),
                version: "0.0.1".into(),
            }),
            r#"{"id":7,"method":"hello","params":{"protocol":1,"client":"cli","version":"0.0.1"}}"#,
        );
        round_trip(
            Call::StatusList,
            r#"{"id":7,"method":"status.list","params":{}}"#,
        );
        round_trip(
            Call::ServiceStart(target("php84-2")),
            r#"{"id":7,"method":"service.start","params":{"name":"php84-2"}}"#,
        );
        round_trip(
            Call::ServiceStop(target("php84")),
            r#"{"id":7,"method":"service.stop","params":{"name":"php84"}}"#,
        );
        round_trip(
            Call::ServiceRestart(target("all")),
            r#"{"id":7,"method":"service.restart","params":{"name":"all"}}"#,
        );
        round_trip(
            Call::ConfigReload,
            r#"{"id":7,"method":"config.reload","params":{}}"#,
        );
        round_trip(
            Call::LogsTail(LogsTail {
                service: "nginx".into(),
                lines: 20,
            }),
            r#"{"id":7,"method":"logs.tail","params":{"service":"nginx","lines":20}}"#,
        );
        round_trip(
            Call::Subscribe(Subscribe {
                topics: vec![Topic::Status, Topic::Logs],
            }),
            r#"{"id":7,"method":"subscribe","params":{"topics":["status","logs"]}}"#,
        );
        round_trip(
            Call::AgentShutdown,
            r#"{"id":7,"method":"agent.shutdown","params":{}}"#,
        );
    }

    #[test]
    fn params_may_be_omitted_where_there_are_none_or_defaults() {
        assert_eq!(
            Request::parse(r#"{"id":1,"method":"status.list"}"#)
                .unwrap()
                .call,
            Call::StatusList
        );
        assert_eq!(
            Request::parse(r#"{"id":1,"method":"agent.shutdown","params":null}"#)
                .unwrap()
                .call,
            Call::AgentShutdown
        );
        assert_eq!(
            Request::parse(r#"{"id":1,"method":"logs.tail","params":{"service":"php84-1"}}"#)
                .unwrap()
                .call,
            Call::LogsTail(LogsTail {
                service: "php84-1".into(),
                lines: DEFAULT_TAIL_LINES,
            })
        );
    }

    #[test]
    fn bad_requests_become_codes() {
        let bad = Request::parse(r#"{"id":3,"method":"nope"}"#).unwrap_err();
        assert_eq!(bad.id, Some(3));
        assert_eq!(bad.error.code, ErrorCode::UnknownMethod);
        assert_eq!(bad.error.params["method"], "nope");

        let bad = Request::parse(r#"{"id":4,"method":"service.stop","params":{}}"#).unwrap_err();
        assert_eq!(
            (bad.id, bad.error.code),
            (Some(4), ErrorCode::InvalidParams)
        );

        let bad = Request::parse(r#"{"id":5,"method":"subscribe","params":{"topics":["x"]}}"#)
            .unwrap_err();
        assert_eq!(bad.error.code, ErrorCode::InvalidParams);

        let bad = Request::parse("{not json").unwrap_err();
        assert_eq!((bad.id, bad.error.code), (None, ErrorCode::InvalidParams));

        let bad = Request::parse(r#"{"id":6,"method":5}"#).unwrap_err();
        assert_eq!(
            (bad.id, bad.error.code),
            (Some(6), ErrorCode::InvalidParams)
        );

        let bad = Request::parse(r#"{"method":"status.list"}"#).unwrap_err();
        assert_eq!((bad.id, bad.error.code), (None, ErrorCode::InvalidParams));
    }

    #[test]
    fn responses_round_trip() {
        let cases = [
            (
                Response::ok(
                    0,
                    HelloResult {
                        protocol: 1,
                        agent_version: "0.0.1".into(),
                    },
                ),
                r#"{"id":0,"result":{"protocol":1,"agent_version":"0.0.1"}}"#,
            ),
            (
                Response::ok(
                    7,
                    Stopped {
                        stopped: vec!["php84-1".into(), "php84-2".into()],
                    },
                ),
                r#"{"id":7,"result":{"stopped":["php84-1","php84-2"]}}"#,
            ),
            (
                Response::ok(8, Started { started: vec![] }),
                r#"{"id":8,"result":{"started":[]}}"#,
            ),
            (
                Response::ok(
                    9,
                    Restarted {
                        restarted: vec!["nginx".into()],
                    },
                ),
                r#"{"id":9,"result":{"restarted":["nginx"]}}"#,
            ),
            (
                Response::ok(
                    10,
                    LogLines {
                        lines: vec!["a".into()],
                    },
                ),
                r#"{"id":10,"result":{"lines":["a"]}}"#,
            ),
            (Response::ok(11, Empty {}), r#"{"id":11,"result":{}}"#),
            (
                Response::ok(12, vec![status()]),
                r#"{"id":12,"result":[{"service":"php84-2","group":"php84","state":"running","pid":4120,"port":15841,"restarts":0,"since":"2026-11-30T00:00:00.000Z"}]}"#,
            ),
            (
                Response::error(
                    Some(7),
                    ErrorBody::new(ErrorCode::ServiceNotFound).with("name", "php99"),
                ),
                r#"{"id":7,"error":{"code":"service_not_found","params":{"name":"php99"}}}"#,
            ),
            (
                Response::error(None, ErrorBody::new(ErrorCode::InvalidParams)),
                r#"{"id":null,"error":{"code":"invalid_params"}}"#,
            ),
        ];
        for (response, wire) in cases {
            let line = response.to_line();
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap(),
                serde_json::from_str::<Value>(wire).unwrap()
            );
            assert_eq!(
                ServerMessage::parse(&line).unwrap(),
                ServerMessage::Response(response)
            );
        }
    }

    fn status() -> ServiceStatus {
        ServiceStatus {
            service: "php84-2".into(),
            group: Some("php84".into()),
            state: ServiceState::Running,
            pid: Some(4120),
            port: 15841,
            restarts: 0,
            since: "2026-11-30T00:00:00.000Z".into(),
            error: None,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn events_round_trip() {
        let cases = [
            (
                Event::StatusChanged(status()),
                r#"{"event":"status_changed","params":{"service":"php84-2","group":"php84","state":"running","pid":4120,"port":15841,"restarts":0,"since":"2026-11-30T00:00:00.000Z"}}"#,
            ),
            (
                Event::LogLine {
                    service: "nginx".into(),
                    line: "x".into(),
                },
                r#"{"event":"log_line","params":{"service":"nginx","line":"x"}}"#,
            ),
            (
                Event::PortReassigned {
                    service: "nginx".into(),
                    old: 80,
                    new: 15080,
                },
                r#"{"event":"port_reassigned","params":{"service":"nginx","old":80,"new":15080}}"#,
            ),
            (
                Event::ServiceFailed {
                    service: "php84-1".into(),
                    restarts: 5,
                },
                r#"{"event":"service_failed","params":{"service":"php84-1","restarts":5}}"#,
            ),
            (
                Event::EventsDropped { count: 3 },
                r#"{"event":"events_dropped","params":{"count":3}}"#,
            ),
        ];
        for (event, wire) in cases {
            let line = event.to_line();
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap(),
                serde_json::from_str::<Value>(wire).unwrap()
            );
            assert_eq!(
                ServerMessage::parse(&line).unwrap(),
                ServerMessage::Event(event)
            );
        }
    }

    #[test]
    fn error_codes_are_snake_case() {
        let codes = [
            (ErrorCode::ProtocolMismatch, "protocol_mismatch"),
            (ErrorCode::UnknownMethod, "unknown_method"),
            (ErrorCode::InvalidParams, "invalid_params"),
            (ErrorCode::ServiceNotFound, "service_not_found"),
            (ErrorCode::ServiceAlreadyRunning, "service_already_running"),
            (ErrorCode::PortUnavailable, "port_unavailable"),
            (ErrorCode::NginxConfigInvalid, "nginx_config_invalid"),
            (ErrorCode::VcRuntimeMissing, "vc_runtime_missing"),
            (ErrorCode::BinaryNotFound, "binary_not_found"),
            (ErrorCode::AgentAlreadyRunning, "agent_already_running"),
            (ErrorCode::ConfigInvalid, "config_invalid"),
            (ErrorCode::SlotUpdateRolledBack, "slot_update_rolled_back"),
            (ErrorCode::ChecksumUnavailable, "checksum_unavailable"),
            (ErrorCode::InternalError, "internal_error"),
        ];
        for (code, name) in codes {
            assert_eq!(serde_json::to_value(code).unwrap(), name);
        }
    }

    #[test]
    fn startup_errors_are_read_only_when_new() {
        let dir = std::env::temp_dir().join(format!("ochre-startup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("startup-error.json");
        let before = SystemTime::now() - std::time::Duration::from_secs(5);
        assert_eq!(read_startup_error(&path, before), None);

        let error = ErrorBody::new(ErrorCode::ConfigInvalid).with("reason", "syntax");
        write_startup_error(&path, &error).unwrap();
        assert_eq!(read_startup_error(&path, before), Some(error));
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        assert_eq!(read_startup_error(&path, later), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pipe_name_is_per_user() {
        assert_eq!(
            pipe_name("S-1-5-21-1-2-3-1001"),
            r"\\.\pipe\ochre-agent-S-1-5-21-1-2-3-1001"
        );
    }

    #[test]
    fn events_map_to_topics() {
        assert_eq!(Event::StatusChanged(status()).topic(), Some(Topic::Status));
        assert_eq!(
            Event::LogLine {
                service: "a".into(),
                line: "b".into()
            }
            .topic(),
            Some(Topic::Logs)
        );
        assert_eq!(Event::EventsDropped { count: 1 }.topic(), None);
    }
}
