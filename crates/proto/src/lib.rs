// SPDX-License-Identifier: GPL-3.0-or-later

//! Protocol types (requests, responses, events, error codes) exchanged over
//! the agent's named pipe as newline-delimited JSON: one object per line.

#[cfg(all(feature = "client", windows))]
pub mod client;
#[cfg(all(feature = "client", windows))]
pub mod uninstall;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Bumped by any breaking change to a message.
pub const PROTOCOL_VERSION: u32 = 9;

/// From this protocol on, an agent takes `agent.shutdown` from a client of
/// any version, after answering its `hello` with `protocol_mismatch`.
pub const FIRST_STOPPABLE_PROTOCOL: u32 = 9;

/// `\\.\pipe\okhre-agent-<SID>`: one agent per Windows user, so two users on
/// one PC neither clash nor see each other's pipe.
pub fn pipe_name(user_sid: &str) -> String {
    agent_pipe_name(user_sid, test_name().as_deref())
}

fn agent_pipe_name(user_sid: &str, test: Option<&str>) -> String {
    format!(r"\\.\pipe\{}-{user_sid}", tagged("okhre-agent", test))
}

/// `OKHRE_TEST_NAME`, read by debug builds only: a test agent, CLI and window
/// then use pipes and a job object of their own, beside the owner's.
pub fn test_name() -> Option<String> {
    pick_test_name(
        cfg!(debug_assertions),
        std::env::var("OKHRE_TEST_NAME").ok(),
    )
}

fn pick_test_name(debug: bool, value: Option<String>) -> Option<String> {
    value.filter(|name| {
        debug
            && (1..=32).contains(&name.len())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

/// `base`, or `base-<test name>` for a test agent and its clients.
pub fn instance_name(base: &str) -> String {
    tagged(base, test_name().as_deref())
}

fn tagged(base: &str, test: Option<&str>) -> String {
    match test {
        Some(test) => format!("{base}-{test}"),
        None => base.to_owned(),
    }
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
    NginxUse(NginxUse),
    ProjectList,
    ProjectSuggest(PathParams),
    ProjectAdd(ProjectRecord),
    ProjectUpdate(ProjectUpdate),
    ProjectRemove(ProjectId),
    ProjectEnable(ProjectId),
    ProjectDisable(ProjectId),
    ProjectEject(ProjectId),
    ProjectUneject(ProjectId),
    ProjectApprove(ProjectApprove),
    ProjectInit(ProjectInit),
    HostsStatus,
    TlsStatus,
    TlsImportMkcert(ImportMkcert),
    PhpSetPool(PhpSetPool),
    PhpXdebug(PhpXdebug),
    ServiceSetRun(ServiceSetRun),
    DbList(DbSlot),
    DbCreate(DbName),
    DbDrop(DbName),
    ScheduleRun(ScheduleRun),
    ShimStatus,
    ShimSet(ShimSet),
    PhpSetDefault(PhpSetDefault),
    DoctorRun,
    AppLatest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    /// `cli`, `gui`, …
    pub client: String,
    pub version: String,
}

/// A service (`php84-2`, a project's process `shop/queue`), a group
/// (`php84`) or `all`.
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
    Projects,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    Php,
    Nginx,
    Mysql,
    Redis,
    Mailpit,
    Rustfs,
    /// Slots `2` (every 2.x release) and `2.2` (LTS); it runs on no switch.
    Composer,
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
    /// A zip the user downloaded, instead of `version`: an absolute path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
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
    /// `slot.remove` only: also delete the service's data folder, which the
    /// user confirmed by typing its name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delete_data: bool,
}

/// `service.set_run`: the on/off switch of a MySQL, Redis, Mailpit or RustFS
/// slot, stored as `run` in app.toml. `slot` is optional for Mailpit and
/// RustFS, which run one slot at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceSetRun {
    pub tool: Tool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    pub run: bool,
}

/// `db.list`: the databases of a MySQL slot; without `slot`, of the only
/// one installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbSlot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
}

/// `db.create` and `db.drop`: `name` is `a-z`, `0-9` and `_`, 1 to 64
/// characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbName {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    pub name: String,
}

/// `db.list`'s result: the user's databases, without MySQL's own schemas,
/// and the port to reach them on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Databases {
    pub slot: String,
    pub port: u16,
    pub databases: Vec<String>,
}

/// `db.create` and `db.drop`'s result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbChanged {
    pub slot: String,
    pub port: u16,
    pub name: String,
}

/// `php.set_pool`: what to change in a PHP version's pool; a field left out
/// keeps its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpSetPool {
    pub slot: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u8>,
    /// Seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<bool>,
}

/// `php.xdebug`: turns Xdebug on or off for a PHP version. The first time
/// on downloads it, which needs `unverified`: php.net publishes no hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpXdebug {
    pub slot: String,
    pub enabled: bool,
    #[serde(default)]
    pub unverified: bool,
}

/// `php.xdebug`'s result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XdebugSet {
    pub slot: String,
    pub enabled: bool,
    /// The Xdebug version loaded while on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Downloaded by this call, unverified.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub downloaded: bool,
    /// The version runs: its processes restart once their request ends.
    pub running: bool,
}

/// A PHP version's pool settings as saved in `app.toml`: `php.set_pool`'s
/// result, and part of a PHP slot in `slot.list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolSettings {
    pub min: u8,
    pub max: u8,
    /// Seconds an extra member stays idle before it stops.
    pub idle: u32,
    /// Runs even when no enabled project uses it.
    pub run: bool,
}

/// `nginx.use`: the installed nginx slot that serves every project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NginxUse {
    pub slot: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscribe {
    pub topics: Vec<Topic>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathParams {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectId {
    pub id: String,
}

/// `shim.set`: puts `<root>\bin\shim` first in the user's `Path`, or
/// takes it out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShimSet {
    pub on: bool,
}

/// `php.set_default`: `[php] default` in app.toml, the shim's version
/// outside any project; None removes it (the newest installed is used).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpSetDefault {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
}

/// `project.approve`: lets the project's `.okhre.toml` commands run, as
/// long as they still have this hash (what the user read).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectApprove {
    pub id: String,
    pub hash: String,
}

/// `project.init`: the `.okhre.toml` the project would share; with `write`,
/// also written into its folder (an existing one only with `force`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectInit {
    pub id: String,
    #[serde(default)]
    pub write: bool,
    #[serde(default)]
    pub force: bool,
}

/// The result of `project.init`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitResult {
    /// The `.okhre.toml` in the project's folder.
    pub path: String,
    pub text: String,
    /// The file was there before this call.
    pub exists: bool,
    pub written: bool,
    /// Processes whose `env` was left out: it never goes into the file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out_env: Vec<String>,
}

/// `schedule.run`: runs a project's schedule now, due or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleRun {
    pub project: String,
    /// From 0: the project's own schedules in file order, then the shared
    /// ones it runs ([`SharedInfo::schedules`] not already its own).
    pub index: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportMkcert {
    /// Replace a CA that already signed certificates; they are issued again.
    #[serde(default)]
    pub replace: bool,
}

/// A project file's fields: what `project.suggest` returns and `project.add`
/// takes. Optional fields left out take their defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub id: String,
    /// Default: the id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Default: the parent folder's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub path: String,
    pub preset: String,
    /// Default: the preset's (`public` for laravel and symfony, else "").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docroot: Option<String>,
    /// A slot such as `8.4`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub php: Option<String>,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default = "yes")]
    pub tls: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Default: assigned by the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_port: Option<u16>,
    #[serde(default)]
    pub ejected: bool,
    /// `[[process]]`, in file order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub processes: Vec<ProcessRecord>,
    /// `[[schedule]]`, in file order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedules: Vec<ScheduleRecord>,
}

fn yes() -> bool {
    true
}

/// A project's process: run by the agent as the service `<project>/<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessRecord {
    /// Letters, digits, `-` and `_`.
    pub name: String,
    /// Run by `cmd.exe` as typed.
    pub cmd: String,
    /// Starts and stops with the project.
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub restart: RestartPolicy,
    /// Relative to the project folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

/// A project's schedule: `cmd` runs, like a process, when the local time
/// matches `cron`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleRecord {
    /// Five fields: minute, hour, day of month, month, day of week.
    pub cron: String,
    pub cmd: String,
}

/// The last run of a schedule since the agent started.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleStatus {
    /// When it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<String>,
    /// Left out while it runs, and when it ended without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub running: bool,
}

/// What a process's exit leads to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RestartPolicy {
    /// Restarted after any exit; after a non-zero one, with a pause.
    Always,
    /// Restarted with a pause after a non-zero exit; stopped after 0.
    #[default]
    OnFailure,
    /// Stopped after any exit.
    Never,
}

/// `project.update`: the fields to change. For the optional ones, `null`
/// goes back to the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectUpdate {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub group: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub docroot: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub php: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domains: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub local_port: Option<Option<u16>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub proxy_port: Option<Option<u16>>,
    /// The whole list, replacing the one saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processes: Option<Vec<ProcessRecord>>,
    /// The whole list, replacing the one saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedules: Option<Vec<ScheduleRecord>>,
}

/// A key that is there, even as `null`: `Some(None)`. With `default`, a
/// missing key stays `None`.
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectState {
    Enabled,
    Disabled,
    /// Its file could not be read or failed validation; see `error`.
    Invalid,
}

/// `hosts.status`: the hosts file's okhre block against the domains of the
/// enabled projects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostsStatus {
    pub in_sync: bool,
    /// Wanted, not in the block.
    pub missing: Vec<String>,
    /// In the block, not wanted.
    pub extra: Vec<String>,
    /// The agent's root, for `okhre-helper hosts --root`.
    pub root: String,
    /// The block's BEGIN and END lines do not pair up; the helper refuses to
    /// touch it until the user fixes it by hand.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub malformed: bool,
}

/// `tls.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsStatus {
    pub ca_exists: bool,
    /// In the current user's trusted root store.
    pub ca_trusted: bool,
    /// The CA certificate a client trusts or untrusts.
    pub ca_cert: String,
    /// The CA's private key: whoever has it can make certificates the
    /// browsers trust.
    pub ca_key: String,
    pub imported_from_mkcert: bool,
}

/// `tls.import_mkcert`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsImported {
    /// mkcert's CAROOT folder, read from.
    pub from: String,
    /// Projects whose certificates were issued again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reissued: Vec<String>,
}

/// One entry of `project.list`, also the result of the calls that change a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub id: String,
    pub state: ProjectState,
    /// The saved fields; left out when the file is invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectRecord>,
    /// `group`, else the parent folder's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_name: Option<String>,
    /// `http://localhost:<local_port>` first, then each domain (`https://`
    /// when the project uses TLS).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<String>,
    /// Why the file is invalid, or why the project is not served
    /// (`slot_not_found` when its PHP version is not installed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
    /// One per schedule of `project`, in the same order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedules: Vec<ScheduleStatus>,
    /// The project folder's `.okhre.toml`, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedInfo>,
}

/// A project folder's `.okhre.toml`: its commands, which run only while
/// approved as they are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedInfo {
    pub path: String,
    /// Why the file cannot be used; nothing from it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub processes: Vec<ProcessRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedules: Vec<ScheduleRecord>,
    /// One per entry of `schedules`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedule_status: Vec<ScheduleStatus>,
    /// Shared processes the project's own of the same name replace.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaced: Vec<String>,
    /// What `project.approve` takes; None without commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    /// The commands run. True when there are none.
    #[serde(default)]
    pub approved: bool,
}

/// The result of `project.suggest`: the project's fields, filled from the
/// folder's `.okhre.toml` when it has one, what that file asks for that is
/// not there yet, and its commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    #[serde(flatten)]
    pub project: ProjectRecord,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<Need>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedInfo>,
}

/// Something a `.okhre.toml` asks for. Nothing is installed or turned on
/// until the user does it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Need {
    pub tool: Tool,
    /// The version asked for; for a service asked for without one, the
    /// installed version to turn on, or None (the newest) to install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    pub kind: NeedKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedKind {
    /// Install it (`slot.install`).
    Install,
    /// Installed and off: turn it on (`service.set_run`).
    TurnOn,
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
            Call::NginxUse(_) => "nginx.use",
            Call::ProjectList => "project.list",
            Call::ProjectSuggest(_) => "project.suggest",
            Call::ProjectAdd(_) => "project.add",
            Call::ProjectUpdate(_) => "project.update",
            Call::ProjectRemove(_) => "project.remove",
            Call::ProjectEnable(_) => "project.enable",
            Call::ProjectDisable(_) => "project.disable",
            Call::ProjectEject(_) => "project.eject",
            Call::ProjectUneject(_) => "project.uneject",
            Call::HostsStatus => "hosts.status",
            Call::TlsStatus => "tls.status",
            Call::TlsImportMkcert(_) => "tls.import_mkcert",
            Call::PhpSetPool(_) => "php.set_pool",
            Call::PhpXdebug(_) => "php.xdebug",
            Call::ServiceSetRun(_) => "service.set_run",
            Call::DbList(_) => "db.list",
            Call::DbCreate(_) => "db.create",
            Call::DbDrop(_) => "db.drop",
            Call::ScheduleRun(_) => "schedule.run",
            Call::ProjectApprove(_) => "project.approve",
            Call::ProjectInit(_) => "project.init",
            Call::ShimStatus => "shim.status",
            Call::ShimSet(_) => "shim.set",
            Call::PhpSetDefault(_) => "php.set_default",
            Call::DoctorRun => "doctor.run",
            Call::AppLatest => "app.latest",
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
            Call::NginxUse(p) => serde_json::to_value(p),
            Call::ProjectSuggest(p) => serde_json::to_value(p),
            Call::ProjectAdd(p) => serde_json::to_value(p),
            Call::ProjectUpdate(p) => serde_json::to_value(p),
            Call::ProjectRemove(p)
            | Call::ProjectEnable(p)
            | Call::ProjectDisable(p)
            | Call::ProjectEject(p)
            | Call::ProjectUneject(p) => serde_json::to_value(p),
            Call::TlsImportMkcert(p) => serde_json::to_value(p),
            Call::PhpSetPool(p) => serde_json::to_value(p),
            Call::PhpXdebug(p) => serde_json::to_value(p),
            Call::ServiceSetRun(p) => serde_json::to_value(p),
            Call::DbList(p) => serde_json::to_value(p),
            Call::DbCreate(p) | Call::DbDrop(p) => serde_json::to_value(p),
            Call::ScheduleRun(p) => serde_json::to_value(p),
            Call::ProjectApprove(p) => serde_json::to_value(p),
            Call::ProjectInit(p) => serde_json::to_value(p),
            Call::ShimSet(p) => serde_json::to_value(p),
            Call::PhpSetDefault(p) => serde_json::to_value(p),
            Call::StatusList
            | Call::ConfigReload
            | Call::AgentShutdown
            | Call::SlotRescan
            | Call::ProjectList
            | Call::HostsStatus
            | Call::TlsStatus
            | Call::ShimStatus
            | Call::DoctorRun
            | Call::AppLatest => {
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
            "nginx.use" => Call::NginxUse(typed(params)?),
            "project.list" => Call::ProjectList,
            "project.suggest" => Call::ProjectSuggest(typed(params)?),
            "project.add" => Call::ProjectAdd(typed(params)?),
            "project.update" => Call::ProjectUpdate(typed(params)?),
            "project.remove" => Call::ProjectRemove(typed(params)?),
            "project.enable" => Call::ProjectEnable(typed(params)?),
            "project.disable" => Call::ProjectDisable(typed(params)?),
            "project.eject" => Call::ProjectEject(typed(params)?),
            "project.uneject" => Call::ProjectUneject(typed(params)?),
            "hosts.status" => Call::HostsStatus,
            "tls.status" => Call::TlsStatus,
            "tls.import_mkcert" => Call::TlsImportMkcert(typed(params)?),
            "php.set_pool" => Call::PhpSetPool(typed(params)?),
            "php.xdebug" => Call::PhpXdebug(typed(params)?),
            "service.set_run" => Call::ServiceSetRun(typed(params)?),
            "db.list" => Call::DbList(typed(params)?),
            "db.create" => Call::DbCreate(typed(params)?),
            "db.drop" => Call::DbDrop(typed(params)?),
            "schedule.run" => Call::ScheduleRun(typed(params)?),
            "project.approve" => Call::ProjectApprove(typed(params)?),
            "project.init" => Call::ProjectInit(typed(params)?),
            "shim.status" => Call::ShimStatus,
            "shim.set" => Call::ShimSet(typed(params)?),
            "php.set_default" => Call::PhpSetDefault(typed(params)?),
            "doctor.run" => Call::DoctorRun,
            "app.latest" => Call::AppLatest,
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
    /// that is not installed while projects are enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
    /// Such as `port_in_use` when nginx could not get its preferred port.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
    /// The enabled projects that need the service.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used_by: Vec<String>,
    /// A php-cgi member serving a request now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub busy: bool,
    /// On each member of a PHP version: the connections its dispatcher holds
    /// until a member is free.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub queued: u32,
    /// MySQL, Redis, Mailpit and RustFS: set to run (`run` in app.toml), so
    /// it starts with the agent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub run: bool,
    /// Mailpit's web UI, RustFS's console.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_port: Option<u16>,
    /// A project's process: its project's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// A project's process: the code of its last exit, while it is not running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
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
    /// `slot`: enabled projects use a version that is not installed.
    SlotNotInstalled,
    /// `slot`: neither the newest stable nor the newest mainline nginx.
    NginxUnsupported,
    /// `port`, `pid`, and `process` (`httpd.exe`, `System` for http.sys) when
    /// it could be read: another program holds the port nginx wanted.
    PortInUse,
    /// `domain`: `.dev` and `.app` only open over HTTPS in browsers.
    DomainForcesHttps,
    /// `domain`: `.local` is looked up with multicast DNS first.
    DomainMdns,
    /// `domain`: its top-level domain may exist on the internet.
    DomainMayBePublic,
    /// `missing`: domains of the project not yet in the hosts file
    /// (`okhre hosts sync` adds them).
    HostsOutOfSync,
    /// `reason`: the setting that takes effect when the service restarts
    /// (`max_requests`).
    RestartRequired,
    /// `projects`: other projects already serve this folder.
    FolderInUse,
    /// `port`, `pid` and `process` when they could be read: another program
    /// holds the project's local port, so nginx serves it on its domains only.
    LocalPortInUse,
    /// `path`: a removed service's data folder, left on disk.
    DataKept,
    /// `slot`: a MySQL Innovation line, patched only until the next
    /// Innovation release.
    MysqlInnovation,
    /// `slot`: a MySQL line that gets no more patches.
    MysqlEndOfLife,
    /// `name`, `exit_code`: a project's process exited by itself.
    ProcessExited,
    /// `slot`, `until`: a Composer line that only gets critical security
    /// fixes.
    ComposerSecurityOnly,
    /// `project`: the commands in the project's `.okhre.toml` wait for
    /// `project.approve`; only the project's own run.
    CommandsNotApproved,
    /// A code from a newer agent.
    #[serde(other)]
    Unknown,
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
    /// The projects that use the slot.
    pub used_by: Vec<String>,
    /// nginx only: the slot that runs, or would run once a project needs it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub selected: bool,
    /// PHP only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<PoolSettings>,
    /// PHP only: the Xdebug version loaded while it is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xdebug: Option<String>,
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

/// `shim.status` and `shim.set`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShimInfo {
    /// `<root>\bin\shim` is in the user's `Path`.
    pub on: bool,
    /// It is the user's `Path`'s first entry.
    pub first: bool,
    /// `<root>\bin\shim`.
    pub folder: String,
    /// The agent's root, for `okhre which`.
    pub root: String,
    /// `php.exe` and `composer.exe` are in the folder.
    pub ready: bool,
    /// Programs a terminal finds before the shim's: the machine's `Path`
    /// comes before the user's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shadowed: Vec<Shadow>,
    /// `[php] default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub php_default: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shadow {
    /// `php` or `composer`.
    pub name: String,
    pub path: String,
}

/// `app.latest`: the agent's version and the newest published release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLatest {
    pub current: String,
    /// Absent while no release is published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// The repository's page for `latest`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// `php.set_default`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpDefault {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
}

/// One line of `doctor.run`, which returns them in the order of [`Check`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub check: Check,
    pub result: CheckResult,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, Value>,
}

impl DoctorCheck {
    pub fn new(check: Check, result: CheckResult) -> Self {
        DoctorCheck {
            check,
            result,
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
pub enum Check {
    /// Every installed PHP starts: the VC++ runtime it needs is there.
    VcRuntime,
    /// Who else holds 80, 443 or a service's port.
    PortHolders,
    /// The hosts file's okhre block against the enabled projects.
    HostsBlock,
    /// Okhre's CA in the user's store, and its expiry.
    CaTrust,
    /// Windows' excluded TCP ranges against Okhre's ports.
    ExcludedPorts,
    /// Free space on the root's drive.
    DiskSpace,
    /// The shim in the user's `Path`, and first.
    ShimPath,
    /// Not readable: how to exclude the root from scans.
    Defender,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckResult {
    Ok,
    /// Nothing to judge: what was asked cannot be read.
    Info,
    Warning,
    Problem,
}

/// `nginx.use`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NginxSelected {
    pub slot: String,
    /// The slot that was selected before, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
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
    /// `line` as in the log file: the agent's RFC 3339 UTC time, a space,
    /// then the output line. `logs.tail` lines have the same shape.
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
    /// A notice in a service's log stream, such as `process_exited`.
    LogWarning {
        service: String,
        warning: Warning,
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
    /// The downloaded build runs for the first time, which Windows may hold
    /// for seconds while it scans the new executable.
    BuildCheck {
        tool: Tool,
        version: String,
    },
    /// An update copies the slot's data folder before it swaps the build.
    SavingData {
        tool: Tool,
        slot: String,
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
    /// A project was added, changed or removed, by a call or a reload.
    ProjectChanged {
        id: String,
    },
    /// The domains of the enabled projects changed and the hosts file's
    /// block no longer matches them.
    HostsOutOfSync {
        missing: Vec<String>,
        extra: Vec<String>,
    },
}

impl Event {
    pub fn topic(&self) -> Option<Topic> {
        match self {
            Event::StatusChanged(_)
            | Event::PortReassigned { .. }
            | Event::ServiceFailed { .. } => Some(Topic::Status),
            Event::LogLine { .. } | Event::LogWarning { .. } => Some(Topic::Logs),
            Event::SlotChanged { .. }
            | Event::DownloadProgress { .. }
            | Event::BuildCheck { .. }
            | Event::SavingData { .. }
            | Event::SlotUpdated { .. }
            | Event::SlotUpdateRolledBack { .. } => Some(Topic::Slots),
            Event::ProjectChanged { .. } | Event::HostsOutOfSync { .. } => Some(Topic::Projects),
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
    /// `tool`, `slot`, `projects`: projects still use it.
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
    /// `field`, `value`, `reason` (`characters`, `not_absolute`,
    /// `dot_segment`, `not_found`, `outside_path`).
    PathNotAllowed,
    /// `domain`.
    DomainInvalid,
    /// `domain`, `project`: the project that has it.
    DomainInUse,
    /// `id`.
    ProjectNotFound,
    /// `id`.
    ProjectExists,
    /// `code`: `okhre-helper`'s exit code (see `okhre_core::hosts::exit`).
    /// Client-side: clients start the helper, the agent never does.
    HelperFailed,
    /// `searched`: the folders where mkcert's CA was looked for.
    MkcertNotFound,
    /// `projects`: Okhre's CA already signed their certificates; `replace`
    /// issues them again from the imported CA.
    CaInUse,
    /// `port`, and `pid` and `process` when they could be read: another
    /// program holds a port the service needs; it does not start.
    PortInUse,
    /// `file`: not a zip name the tool's publisher uses.
    FileNotRecognized,
    /// `tool`, and `slot` when given: nothing of it is installed.
    ServiceNotInstalled,
    /// `tool`, `version`: the build does not match its signature (MySQL's
    /// GPG `.asc`, Composer's `.sig`); the file was deleted.
    SignatureInvalid,
    /// `tool`, `version`, `reason` (`no_signature`, `unreadable`,
    /// `other_key`, `after_expiry`): no signature Okhre can check, and no
    /// `unverified`.
    SignatureUnavailable,
    /// `url`, `page`: the publisher's server refused the download (HTTP 403
    /// or 429); `page` is where a person can download it by hand.
    DownloadRefused,
    /// `needed`, `free`: bytes; the update saves the data first and the
    /// drive has too little room.
    DiskFull,
    /// `name`.
    DbExists,
    /// `name`.
    DbNotFound,
    /// `name`, `reason` (`characters`, `length`, `system`).
    DbNameInvalid,
    /// `slot`, and `compiler` when known: php.net has no Xdebug built for
    /// that PHP version (NTS, x64, its compiler).
    XdebugNotAvailable,
    /// `name`: a project's process has no command.
    ProcessCmdEmpty,
    /// `project`, `index`.
    ScheduleNotFound,
    /// `project`, `index`: its last run has not ended.
    ScheduleRunning,
    /// `project`: its `.okhre.toml` commands are no longer those the
    /// approval was for; read them again.
    CommandsChanged,
    /// `path`: the file is there; `force` replaces it.
    FileExists,
    /// `path`: the root has a character other than letters A-Z, digits,
    /// spaces and punctuation; the agent does not start there.
    RootPathNotAscii,
    InternalError,
    /// A code from a newer agent.
    #[serde(other)]
    Unknown,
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
                file: None,
                unverified: false,
            }),
            r#"{"id":7,"method":"slot.install","params":{"tool":"php","version":"8.4","unverified":false}}"#,
        );
        round_trip(
            Call::SlotInstall(SlotInstall {
                tool: Tool::Nginx,
                version: None,
                file: None,
                unverified: false,
            }),
            r#"{"id":7,"method":"slot.install","params":{"tool":"nginx","unverified":false}}"#,
        );
        round_trip(
            Call::SlotInstall(SlotInstall {
                tool: Tool::Mailpit,
                version: None,
                file: Some("C:/Users/me/Downloads/mailpit-windows-amd64.zip".into()),
                unverified: true,
            }),
            r#"{"id":7,"method":"slot.install","params":{"tool":"mailpit","file":"C:/Users/me/Downloads/mailpit-windows-amd64.zip","unverified":true}}"#,
        );
        round_trip(
            Call::SlotRemove(SlotParams {
                tool: Tool::Mysql,
                slot: "8.4".into(),
                unverified: false,
                delete_data: true,
            }),
            r#"{"id":7,"method":"slot.remove","params":{"tool":"mysql","slot":"8.4","unverified":false,"delete_data":true}}"#,
        );
        round_trip(
            Call::ServiceSetRun(ServiceSetRun {
                tool: Tool::Redis,
                slot: Some("8.12".into()),
                run: true,
            }),
            r#"{"id":7,"method":"service.set_run","params":{"tool":"redis","slot":"8.12","run":true}}"#,
        );
        round_trip(
            Call::SlotUpdate(SlotParams {
                tool: Tool::Php,
                slot: "8.4".into(),
                unverified: true,
                delete_data: false,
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
        round_trip(
            Call::DbList(DbSlot { slot: None }),
            r#"{"id":7,"method":"db.list","params":{}}"#,
        );
        round_trip(
            Call::DbCreate(DbName {
                slot: Some("8.4".into()),
                name: "shop".into(),
            }),
            r#"{"id":7,"method":"db.create","params":{"slot":"8.4","name":"shop"}}"#,
        );
        round_trip(
            Call::DbDrop(DbName {
                slot: None,
                name: "shop".into(),
            }),
            r#"{"id":7,"method":"db.drop","params":{"name":"shop"}}"#,
        );
        assert_eq!(
            serde_json::to_value(Event::SavingData {
                tool: Tool::Mysql,
                slot: "8.4".into(),
            })
            .unwrap(),
            json!({"event": "saving_data", "params": {"tool": "mysql", "slot": "8.4"}})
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
        round_trip(
            Call::NginxUse(NginxUse {
                slot: "1.31".into(),
            }),
            r#"{"id":7,"method":"nginx.use","params":{"slot":"1.31"}}"#,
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
                r#"{"id":12,"result":[{"service":"php84-2","group":"php84","state":"running","pid":4120,"port":15841,"restarts":0,"since":"2026-11-30T00:00:00.000Z","busy":true,"queued":1}]}"#,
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
            used_by: Vec::new(),
            busy: true,
            queued: 1,
            run: false,
            second_port: None,
            project: None,
            exit_code: None,
        }
    }

    #[test]
    fn a_service_status_carries_its_switch_and_second_port() {
        let mailpit = ServiceStatus {
            service: "mailpit".into(),
            group: None,
            port: 11025,
            run: true,
            second_port: Some(18025),
            busy: false,
            queued: 0,
            ..status()
        };
        let wire = r#"{"service":"mailpit","group":null,"state":"running","pid":4120,"port":11025,"restarts":0,"since":"2026-11-30T00:00:00.000Z","run":true,"second_port":18025}"#;
        assert_eq!(
            serde_json::to_value(&mailpit).unwrap(),
            serde_json::from_str::<Value>(wire).unwrap()
        );
        assert_eq!(
            serde_json::from_str::<ServiceStatus>(wire).unwrap(),
            mailpit
        );
    }

    #[test]
    fn events_round_trip() {
        let cases = [
            (
                Event::StatusChanged(status()),
                r#"{"event":"status_changed","params":{"service":"php84-2","group":"php84","state":"running","pid":4120,"port":15841,"restarts":0,"since":"2026-11-30T00:00:00.000Z","busy":true,"queued":1}}"#,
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
            (ErrorCode::XdebugNotAvailable, "xdebug_not_available"),
            (ErrorCode::ScheduleNotFound, "schedule_not_found"),
            (ErrorCode::ScheduleRunning, "schedule_running"),
            (ErrorCode::CommandsChanged, "commands_changed"),
            (ErrorCode::FileExists, "file_exists"),
            (ErrorCode::RootPathNotAscii, "root_path_not_ascii"),
            (ErrorCode::InternalError, "internal_error"),
        ];
        for (code, name) in codes {
            assert_eq!(serde_json::to_value(code).unwrap(), name);
        }
    }

    #[test]
    fn codes_from_a_newer_agent_are_read_as_unknown() {
        let error: ErrorBody =
            serde_json::from_str(r#"{"code":"queue_full","params":{"name":"shop"}}"#).unwrap();
        assert_eq!(error.code, ErrorCode::Unknown);
        let warning: Warning =
            serde_json::from_str(r#"{"code":"disk_almost_full","params":{}}"#).unwrap();
        assert_eq!(warning.code, WarningCode::Unknown);
    }

    #[test]
    fn startup_errors_are_read_only_when_new() {
        let dir = std::env::temp_dir().join(format!("okhre-startup-{}", std::process::id()));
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
            agent_pipe_name("S-1-5-21-1-2-3-1001", None),
            r"\\.\pipe\okhre-agent-S-1-5-21-1-2-3-1001"
        );
        assert_eq!(
            agent_pipe_name("S-1-5-21-1-2-3-1001", Some("gate")),
            r"\\.\pipe\okhre-agent-gate-S-1-5-21-1-2-3-1001"
        );
    }

    #[test]
    fn a_release_build_ignores_the_test_name() {
        assert_eq!(pick_test_name(false, Some("gate".to_owned())), None);
        assert_eq!(
            pick_test_name(true, Some("gate-2".to_owned())),
            Some("gate-2".to_owned())
        );
        assert_eq!(pick_test_name(true, None), None);
    }

    #[test]
    fn a_test_name_is_letters_digits_and_dashes() {
        for bad in ["", "a b", "a\\b", "été", &"x".repeat(33)] {
            assert_eq!(pick_test_name(true, Some(bad.to_owned())), None, "{bad}");
        }
        assert_eq!(
            tagged("okhre-supervisor", Some("gate")),
            "okhre-supervisor-gate"
        );
        assert_eq!(tagged("okhre-gui", None), "okhre-gui");
    }

    #[test]
    fn project_calls_round_trip() {
        round_trip(
            Call::ProjectList,
            r#"{"id":7,"method":"project.list","params":{}}"#,
        );
        round_trip(
            Call::ProjectSuggest(PathParams {
                path: "E:/www/shop".into(),
            }),
            r#"{"id":7,"method":"project.suggest","params":{"path":"E:/www/shop"}}"#,
        );
        round_trip(
            Call::ProjectAdd(ProjectRecord {
                id: "shop".into(),
                name: Some("Shop".into()),
                group: None,
                path: "E:/www/shop".into(),
                preset: "laravel".into(),
                docroot: Some("public".into()),
                php: Some("8.4".into()),
                domains: vec!["shop.test".into()],
                tls: true,
                enabled: true,
                local_port: None,
                proxy_port: None,
                ejected: false,
                processes: Vec::new(),
                schedules: Vec::new(),
            }),
            r#"{"id":7,"method":"project.add","params":{"id":"shop","name":"Shop","path":"E:/www/shop","preset":"laravel","docroot":"public","php":"8.4","domains":["shop.test"],"tls":true,"enabled":true,"ejected":false}}"#,
        );
        round_trip(
            Call::ProjectUpdate(ProjectUpdate {
                id: "shop".into(),
                php: Some(None),
                preset: Some("static".into()),
                ..ProjectUpdate::default()
            }),
            r#"{"id":7,"method":"project.update","params":{"id":"shop","preset":"static","php":null}}"#,
        );
        round_trip(
            Call::ProjectDisable(ProjectId { id: "shop".into() }),
            r#"{"id":7,"method":"project.disable","params":{"id":"shop"}}"#,
        );
        let minimal = Request::parse(
            r#"{"id":1,"method":"project.add","params":{"id":"a","path":"D:/a","preset":"static"}}"#,
        )
        .unwrap();
        let Call::ProjectAdd(record) = minimal.call else {
            panic!("not an add");
        };
        assert!(record.tls && record.enabled && !record.ejected);
        assert_eq!(record.domains, Vec::<String>::new());
        round_trip(
            Call::HostsStatus,
            r#"{"id":7,"method":"hosts.status","params":{}}"#,
        );
        round_trip(
            Call::TlsStatus,
            r#"{"id":7,"method":"tls.status","params":{}}"#,
        );
        round_trip(
            Call::TlsImportMkcert(ImportMkcert { replace: true }),
            r#"{"id":7,"method":"tls.import_mkcert","params":{"replace":true}}"#,
        );
        let plain = Request::parse(r#"{"id":1,"method":"tls.import_mkcert"}"#).unwrap();
        assert_eq!(plain.call, Call::TlsImportMkcert(ImportMkcert::default()));
        round_trip(
            Call::PhpSetPool(PhpSetPool {
                slot: "8.4".into(),
                min: Some(2),
                max: Some(4),
                idle: None,
                run: Some(true),
            }),
            r#"{"id":7,"method":"php.set_pool","params":{"slot":"8.4","min":2,"max":4,"run":true}}"#,
        );
        round_trip(
            Call::PhpXdebug(PhpXdebug {
                slot: "8.4".into(),
                enabled: true,
                unverified: true,
            }),
            r#"{"id":7,"method":"php.xdebug","params":{"slot":"8.4","enabled":true,"unverified":true}}"#,
        );
        let plain = Request::parse(
            r#"{"id":1,"method":"php.xdebug","params":{"slot":"8.4","enabled":false}}"#,
        )
        .unwrap();
        assert_eq!(
            plain.call,
            Call::PhpXdebug(PhpXdebug {
                slot: "8.4".into(),
                enabled: false,
                unverified: false,
            })
        );
        assert_eq!(
            serde_json::to_value(XdebugSet {
                slot: "8.4".into(),
                enabled: true,
                version: Some("3.5.3".into()),
                downloaded: false,
                running: true,
            })
            .unwrap(),
            json!({"slot": "8.4", "enabled": true, "version": "3.5.3", "running": true})
        );
        assert_eq!(
            serde_json::to_value(PoolSettings {
                min: 1,
                max: 8,
                idle: 300,
                run: false
            })
            .unwrap(),
            json!({"min": 1, "max": 8, "idle": 300, "run": false})
        );
        let hosts = HostsStatus {
            in_sync: false,
            missing: vec!["shop.test".into()],
            extra: Vec::new(),
            root: "D:/okhre-dev".into(),
            malformed: false,
        };
        assert_eq!(
            serde_json::to_value(&hosts).unwrap(),
            json!({"in_sync": false, "missing": ["shop.test"], "extra": [], "root": "D:/okhre-dev"})
        );
        let event = Event::HostsOutOfSync {
            missing: vec!["shop.test".into()],
            extra: Vec::new(),
        };
        assert_eq!(event.topic(), Some(Topic::Projects));
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            json!({"event": "hosts_out_of_sync", "params": {"missing": ["shop.test"], "extra": []}})
        );
        let event = Event::ProjectChanged { id: "shop".into() };
        assert_eq!(event.topic(), Some(Topic::Projects));
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            json!({"event": "project_changed", "params": {"id": "shop"}})
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::PathNotAllowed).unwrap(),
            "path_not_allowed"
        );
        assert_eq!(
            serde_json::to_value(WarningCode::DomainMayBePublic).unwrap(),
            "domain_may_be_public"
        );
    }

    #[test]
    fn schedules_travel_with_their_project_and_status() {
        round_trip(
            Call::ProjectUpdate(ProjectUpdate {
                id: "shop".into(),
                schedules: Some(vec![ScheduleRecord {
                    cron: "* * * * *".into(),
                    cmd: "php artisan schedule:run".into(),
                }]),
                ..ProjectUpdate::default()
            }),
            r#"{"id":7,"method":"project.update","params":{"id":"shop","schedules":[{"cron":"* * * * *","cmd":"php artisan schedule:run"}]}}"#,
        );
        round_trip(
            Call::ScheduleRun(ScheduleRun {
                project: "shop".into(),
                index: 1,
            }),
            r#"{"id":7,"method":"schedule.run","params":{"project":"shop","index":1}}"#,
        );
        round_trip(
            Call::ProjectApprove(ProjectApprove {
                id: "shop".into(),
                hash: "sha256:ab".into(),
            }),
            r#"{"id":7,"method":"project.approve","params":{"id":"shop","hash":"sha256:ab"}}"#,
        );
        round_trip(
            Call::ProjectInit(ProjectInit {
                id: "shop".into(),
                write: true,
                force: false,
            }),
            r#"{"id":7,"method":"project.init","params":{"id":"shop","write":true,"force":false}}"#,
        );
        let suggestion: Suggestion = serde_json::from_value(json!({
            "id": "shop", "path": "E:/shop", "preset": "laravel", "php": "8.4",
            "needs": [{"tool": "php", "slot": "8.4", "kind": "install"},
                      {"tool": "redis", "kind": "install"}],
            "shared": {"path": "E:/shop/.okhre.toml", "hash": "sha256:ab",
                       "processes": [{"name": "queue", "cmd": "php artisan queue:work"}]}
        }))
        .unwrap();
        assert_eq!(suggestion.project.php.as_deref(), Some("8.4"));
        assert_eq!(suggestion.needs[1].kind, NeedKind::Install);
        assert!(!suggestion.shared.as_ref().unwrap().approved);
        // An older client reads the project fields alone.
        let record: ProjectRecord =
            serde_json::from_value(serde_json::to_value(&suggestion).unwrap()).unwrap();
        assert_eq!(record, suggestion.project);
        round_trip(
            Call::ShimStatus,
            r#"{"id":7,"method":"shim.status","params":{}}"#,
        );
        round_trip(
            Call::AppLatest,
            r#"{"id":7,"method":"app.latest","params":{}}"#,
        );
        let none: AppLatest = serde_json::from_value(json!({"current": "0.9.0"})).unwrap();
        assert_eq!(none.latest, None);
        round_trip(
            Call::ShimSet(ShimSet { on: true }),
            r#"{"id":7,"method":"shim.set","params":{"on":true}}"#,
        );
        round_trip(
            Call::PhpSetDefault(PhpSetDefault {
                slot: Some("8.4".into()),
            }),
            r#"{"id":7,"method":"php.set_default","params":{"slot":"8.4"}}"#,
        );
        round_trip(
            Call::PhpSetDefault(PhpSetDefault { slot: None }),
            r#"{"id":7,"method":"php.set_default","params":{}}"#,
        );
        assert_eq!(
            serde_json::to_value(ShimInfo {
                on: true,
                first: false,
                folder: "D:\\okhre-dev\\bin\\shim".into(),
                root: "D:/okhre-dev".into(),
                ready: true,
                shadowed: vec![Shadow {
                    name: "php".into(),
                    path: "C:\\xampp\\php\\php.exe".into(),
                }],
                php_default: None,
            })
            .unwrap(),
            json!({"on": true, "first": false, "folder": "D:\\okhre-dev\\bin\\shim", "root": "D:/okhre-dev", "ready": true, "shadowed": [{"name": "php", "path": "C:\\xampp\\php\\php.exe"}]})
        );
        round_trip(
            Call::DoctorRun,
            r#"{"id":7,"method":"doctor.run","params":{}}"#,
        );
        assert_eq!(
            serde_json::to_value(vec![
                DoctorCheck::new(Check::VcRuntime, CheckResult::Ok),
                DoctorCheck::new(Check::DiskSpace, CheckResult::Warning).with("free", 1_000_000),
            ])
            .unwrap(),
            json!([
                {"check": "vc_runtime", "result": "ok"},
                {"check": "disk_space", "result": "warning", "params": {"free": 1_000_000}},
            ])
        );
        let statuses = vec![
            ScheduleStatus::default(),
            ScheduleStatus {
                last_run: Some("2026-12-06T10:00:00.012Z".into()),
                last_exit_code: Some(0),
                running: false,
            },
            ScheduleStatus {
                last_run: Some("2026-12-06T10:01:00.008Z".into()),
                last_exit_code: None,
                running: true,
            },
        ];
        assert_eq!(
            serde_json::to_value(&statuses).unwrap(),
            serde_json::from_str::<Value>(
                r#"[{},{"last_run":"2026-12-06T10:00:00.012Z","last_exit_code":0},{"last_run":"2026-12-06T10:01:00.008Z","running":true}]"#
            )
            .unwrap()
        );
    }

    #[test]
    fn processes_travel_with_their_project_and_status() {
        let queue = ProcessRecord {
            name: "queue".into(),
            cmd: "php artisan queue:work".into(),
            autostart: true,
            restart: RestartPolicy::OnFailure,
            cwd: None,
            env: BTreeMap::new(),
        };
        round_trip(
            Call::ProjectUpdate(ProjectUpdate {
                id: "shop".into(),
                processes: Some(vec![queue.clone()]),
                ..ProjectUpdate::default()
            }),
            r#"{"id":7,"method":"project.update","params":{"id":"shop","processes":[{"name":"queue","cmd":"php artisan queue:work","autostart":true,"restart":"on-failure"}]}}"#,
        );
        let minimal: ProcessRecord =
            serde_json::from_str(r#"{"name":"vite","cmd":"npm run dev"}"#).unwrap();
        assert!(!minimal.autostart);
        assert_eq!(minimal.restart, RestartPolicy::OnFailure);
        let always: RestartPolicy = serde_json::from_str(r#""always""#).unwrap();
        assert_eq!(always, RestartPolicy::Always);

        let stopped = ServiceStatus {
            service: "shop/queue".into(),
            group: None,
            state: ServiceState::Stopped,
            pid: None,
            port: 0,
            busy: false,
            queued: 0,
            project: Some("shop".into()),
            exit_code: Some(1),
            ..status()
        };
        let wire = r#"{"service":"shop/queue","group":null,"state":"stopped","pid":null,"port":0,"restarts":0,"since":"2026-11-30T00:00:00.000Z","project":"shop","exit_code":1}"#;
        assert_eq!(
            serde_json::to_value(&stopped).unwrap(),
            serde_json::from_str::<Value>(wire).unwrap()
        );
        let event = Event::LogWarning {
            service: "shop/queue".into(),
            warning: Warning::new(WarningCode::ProcessExited)
                .with("name", "shop/queue")
                .with("exit_code", 1),
        };
        assert_eq!(event.topic(), Some(Topic::Logs));
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            json!({"event": "log_warning", "params": {"service": "shop/queue", "warning": {"code": "process_exited", "params": {"name": "shop/queue", "exit_code": 1}}}})
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::ProcessCmdEmpty).unwrap(),
            "process_cmd_empty"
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
