// SPDX-License-Identifier: GPL-3.0-or-later

//! Everything the CLI prints for people. The agent sends codes; English lives here.

use std::time::{Duration, SystemTime};

use okhre_core::connection::Detail;
use okhre_core::database::DbClient;
use okhre_core::hosts::exit;
use okhre_proto::{
    AppLatest, Available, Check, CheckResult, Databases, DbChanged, DoctorCheck, ErrorBody,
    ErrorCode, HostsStatus, Need, NeedKind, NginxSelected, PhpDefault, PoolSettings, ProcessRecord,
    ProjectInfo, ProjectState, Rescanned, RestartPolicy, ScheduleRecord, ScheduleStatus,
    ServiceState, ServiceStatus, SharedInfo, ShimInfo, SlotInstalled, SlotList, SlotRemoved,
    SlotRolledBack, SlotUpdated, TlsImported, TlsStatus, Tool, Warning, WarningCode, XdebugSet,
};
use serde_json::{Map, Value};

/// A param as text: strings bare, lists joined with commas, `?` when absent.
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
        None => "?".to_owned(),
    }
}

fn tool_label(name: &str) -> &str {
    match name {
        "php" => "PHP",
        "mysql" => "MySQL",
        "redis" => "Redis",
        "mailpit" => "Mailpit",
        "rustfs" => "RustFS",
        "composer" => "Composer",
        other => other,
    }
}

pub fn tool_name(tool: Tool) -> &'static str {
    match tool {
        Tool::Php => "PHP",
        Tool::Nginx => "nginx",
        Tool::Mysql => "MySQL",
        Tool::Redis => "Redis",
        Tool::Mailpit => "Mailpit",
        Tool::Rustfs => "RustFS",
        Tool::Composer => "Composer",
    }
}

/// The tool's word in commands and folders: `okhre php`, `bin/php/`.
pub fn tool_command(tool: Tool) -> &'static str {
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

/// A service's data folder under the root, and the name the user types to
/// delete it: `data\mysql\8.4` and `8.4`, or `data\mailpit` and `mailpit`.
/// None for PHP, nginx and Composer, which keep no data.
pub fn data_folder(tool: Tool, slot: &str) -> Option<(String, String)> {
    let name = tool_command(tool);
    match tool {
        Tool::Php | Tool::Nginx | Tool::Composer => None,
        Tool::Mailpit | Tool::Rustfs => Some((format!("data\\{name}"), name.to_owned())),
        Tool::Mysql | Tool::Redis => Some((format!("data\\{name}\\{slot}"), slot.to_owned())),
    }
}

/// An agent from before protocol 9 answers this version with
/// `protocol_mismatch` and takes no request from it.
pub fn older_agent(protocol: u32) -> String {
    format!(
        "the running agent is from an older version of Okhre (protocol {protocol}), which this okhre.exe cannot stop; stop it with the okhre.exe of that version (`okhre agent stop`), then start this one with `okhre agent start`"
    )
}

/// The one place an agent error code becomes a sentence.
pub fn describe(error: &ErrorBody) -> String {
    let param = |key: &str| param_text(&error.params, key);
    let has = |key: &str| error.params.contains_key(key);
    let tool = || tool_label(&param("tool")).to_owned();
    match error.code {
        ErrorCode::ProtocolMismatch => match error.params.get("expected").and_then(Value::as_u64) {
            Some(protocol) if protocol < u64::from(okhre_proto::FIRST_STOPPABLE_PROTOCOL) => {
                older_agent(u32::try_from(protocol).unwrap_or_default())
            }
            Some(protocol) => format!(
                "the running agent is another version of Okhre (protocol {protocol}, this okhre.exe speaks {}); `okhre agent stop` stops it, then `okhre agent start` starts this one",
                okhre_proto::PROTOCOL_VERSION
            ),
            None => "the agent wants a hello first".to_owned(),
        },
        ErrorCode::UnknownMethod => {
            format!("the agent does not know the method '{}'", param("method"))
        }
        ErrorCode::InvalidParams => match param("reason").as_str() {
            "invalid_version" => format!(
                "'{}' is not a version: give one like 8.4 or 8.4.29",
                param("version")
            ),
            "slot_required" => {
                "more than one version is installed: name the one you mean, like --mysql 8.4"
                    .to_owned()
            }
            "service_not_running" => {
                "it is not running: start it first (okhre status lists the names)".to_owned()
            }
            _ => format!("the agent rejected the request: {}", param("detail")),
        },
        ErrorCode::ServiceNotFound => format!("no service or group named '{}'", param("name")),
        ErrorCode::ServiceAlreadyRunning => format!("{} is already running", param("name")),
        ErrorCode::PortUnavailable => format!(
            "no free port for {} (tried {})",
            param("service"),
            param("tried")
        ),
        ErrorCode::NginxConfigInvalid if has("template") => format!(
            "{} cannot be rendered, so nothing changed: {}",
            param("template"),
            param("output")
        ),
        ErrorCode::NginxConfigInvalid => format!(
            "nginx rejected the new configuration; the running one is unchanged.\n{}",
            param("output")
        ),
        ErrorCode::VcRuntimeMissing => format!(
            "{} cannot start: the Visual C++ runtime is missing. Install the latest Visual C++ Redistributable for x64 from {}",
            param("path"),
            okhre_core::VC_REDIST_PAGE
        ),
        ErrorCode::BinaryNotFound if has("tool") => format!(
            "{} is not installed: okhre {} install",
            tool(),
            param("tool")
        ),
        ErrorCode::BinaryNotFound => format!("{} does not exist", param("path")),
        ErrorCode::ConfigInvalid => config_problem(error, &param),
        ErrorCode::AgentAlreadyRunning => "the agent is already running".to_owned(),
        ErrorCode::SlotNotFound => format!("{} {} is not installed", tool(), param("slot")),
        ErrorCode::SlotInUse => format!(
            "{} {} is used by these projects: {}",
            tool(),
            param("slot"),
            param("projects")
        ),
        ErrorCode::SlotOnHold => format!(
            "{} {} is on hold: remove hold = true from its section in app.toml to update it",
            tool(),
            param("slot")
        ),
        ErrorCode::VersionNotFound => format!("{} {} is not available", tool(), param("version")),
        ErrorCode::VersionAlreadyInstalled if has("path") => {
            format!("{} already exists", param("path"))
        }
        ErrorCode::VersionAlreadyInstalled => {
            format!("{} {} is already installed", tool(), param("version"))
        }
        ErrorCode::NoPreviousVersion => format!(
            "{} {} has no previous patch to roll back to",
            tool(),
            param("slot")
        ),
        ErrorCode::DownloadFailed => {
            let why = if has("status") {
                format!(" (HTTP {})", param("status"))
            } else {
                match param("reason").as_str() {
                    "stalled" => " (no data for 30 s)".to_owned(),
                    "host_not_allowed" => {
                        " (Okhre only downloads from the publishers' own hosts)".to_owned()
                    }
                    _ if has("detail") => format!(": {}", param("detail")),
                    _ => String::new(),
                }
            };
            format!("cannot download {}{why}", param("url"))
        }
        ErrorCode::IndexInvalid => format!(
            "the version index {} cannot be read: {}",
            param("url"),
            param("detail")
        ),
        ErrorCode::ChecksumMismatch if has("expected") => format!(
            "{} does not match its published SHA-256 and was deleted (expected {}, got {})",
            param("file"),
            param("expected"),
            param("actual")
        ),
        ErrorCode::ChecksumMismatch => format!(
            "the publisher's indexes give different SHA-256 values for {}",
            param("file")
        ),
        ErrorCode::ChecksumUnavailable if param("tool") == "xdebug" => format!(
            "php.net publishes no checksum for Xdebug {}; add --unverified to download it anyway",
            param("version")
        ),
        ErrorCode::ChecksumUnavailable => format!(
            "{} {} has no published checksum; add --unverified to install it anyway",
            tool(),
            param("version")
        ),
        ErrorCode::PhpBuildUnsupported => match param("reason").as_str() {
            "thread_safe" => {
                "this is a thread-safe PHP build; Okhre runs NTS builds only".to_owned()
            }
            "not_x64" => "this PHP build is not 64-bit; Okhre runs x64 builds only".to_owned(),
            other => format!("this PHP build cannot run under Okhre ({other})"),
        },
        ErrorCode::BinaryNotIdentified if has("folder") => format!(
            "{} does not hold a build Okhre recognises: {}",
            param("folder"),
            param("detail")
        ),
        ErrorCode::BinaryNotIdentified => {
            format!("the build was not recognised: {}", param("detail"))
        }
        ErrorCode::SlotUpdateRolledBack => format!(
            "the update of {} {} to {} failed: {} did not start, so {} is active again",
            tool(),
            param("slot"),
            param("to"),
            param("service"),
            param("from")
        ),
        ErrorCode::PathNotAllowed => {
            let (field, value) = (param("field"), param("value"));
            match param("reason").as_str() {
                "characters" => format!(
                    "{field} '{value}' contains a character nginx would read as syntax: $ ; {{ }} \" ' # or a control character. Rename the folder"
                ),
                "not_absolute" => format!(
                    "{field} '{value}' must be a full path starting with a drive, like D:/work/shop"
                ),
                "dot_segment" => format!("{field} '{value}' must not contain . or .. folders"),
                "not_found" => format!("{value} is not an existing folder"),
                "outside_path" => {
                    format!("{field} '{value}' must be a folder inside the project, like public")
                }
                _ => format!("{field} '{value}' is not allowed"),
            }
        }
        ErrorCode::DomainInvalid => format!(
            "'{}' cannot be a project domain: use a-z, 0-9 and '-' in at least two parts, like shop.test (not localhost or an IP address)",
            param("domain")
        ),
        ErrorCode::DomainInUse => format!(
            "{} already belongs to the project {}",
            param("domain"),
            param("project")
        ),
        ErrorCode::ProjectNotFound => format!("no project named '{}'", param("id")),
        ErrorCode::ProjectExists => format!(
            "a project named '{}' already exists: choose another with --id",
            param("id")
        ),
        ErrorCode::HelperFailed => helper_failure(error.params.get("code").and_then(Value::as_i64)),
        ErrorCode::MkcertNotFound => format!(
            "mkcert's CA (rootCA.pem and rootCA-key.pem) is not in any of: {}",
            param("searched")
        ),
        ErrorCode::CaInUse => format!(
            "Okhre's CA already signed the certificates of: {}. Add --replace to issue them again from mkcert's CA",
            param("projects")
        ),
        ErrorCode::InternalError => format!("the agent failed: {}", param("detail")),
        ErrorCode::PortInUse => format!(
            "port {} is held by {}, so the service does not start; free the port, or change it in etc\\app.toml",
            param("port"),
            holder(&error.params)
        ),
        ErrorCode::FileNotRecognized => format!(
            "{} is not the name of a zip {}'s publisher makes",
            param("file"),
            tool()
        ),
        ErrorCode::ServiceNotInstalled if has("slot") => {
            format!("{} {} is not installed", tool(), param("slot"))
        }
        ErrorCode::ServiceNotInstalled => format!("{} is not installed", tool()),
        ErrorCode::SignatureInvalid => format!(
            "{} {} does not match its signature, so nothing was installed",
            tool(),
            param("version")
        ),
        ErrorCode::SignatureUnavailable => {
            let why = match param("reason").as_str() {
                "no_signature" => "no signature was found for it",
                "other_key" => "it is signed with a key Okhre does not know",
                "after_expiry" => "it was signed after Okhre's copy of the key expired",
                _ => "its signature cannot be read",
            };
            format!(
                "{} {} cannot be checked: {why}; add --unverified to install it anyway",
                tool(),
                param("version")
            )
        }
        ErrorCode::DownloadRefused => format!(
            "the server refused the download of {}. Download the ZIP in your browser from {}, then: okhre mysql install --file <the zip>",
            param("url"),
            param("page")
        ),
        ErrorCode::DiskFull => format!(
            "not enough free space to copy the data before the update: {} needed, {} free. Nothing was changed",
            megabytes(&error.params, "needed"),
            megabytes(&error.params, "free")
        ),
        ErrorCode::DbExists => format!("the database {} already exists", param("name")),
        ErrorCode::DbNotFound => format!("there is no database named {}", param("name")),
        ErrorCode::DbNameInvalid => match param("reason").as_str() {
            "system" => format!("{} is one of MySQL's own databases", param("name")),
            "length" => "a database name has 1 to 64 characters".to_owned(),
            _ => format!(
                "'{}' cannot be a database name: use a-z, 0-9 and _",
                param("name")
            ),
        },
        ErrorCode::XdebugNotAvailable if has("compiler") => format!(
            "php.net has no Xdebug built for PHP {} (NTS, x64, {})",
            param("slot"),
            param("compiler")
        ),
        ErrorCode::XdebugNotAvailable => format!(
            "php.net has no Xdebug for PHP {}: the build does not say which compiler made it",
            param("slot")
        ),
        ErrorCode::ProcessCmdEmpty => {
            format!("the process '{}' needs a command to run", param("name"))
        }
        ErrorCode::ScheduleNotFound => {
            format!(
                "{} has no schedule {}",
                param("project"),
                schedule_number(&param("index"))
            )
        }
        ErrorCode::CommandsChanged => format!(
            "the commands in the .okhre.toml of {} changed since you read them: read them again",
            param("project")
        ),
        ErrorCode::FileExists => format!("{} is already there; --force replaces it", param("path")),
        ErrorCode::RootPathNotAscii => format!(
            "Okhre cannot run in {}: choose a folder whose path has only letters A-Z, digits, spaces and punctuation, such as C:\\Okhre",
            param("path")
        ),
        ErrorCode::ScheduleRunning => format!(
            "schedule {} of {} is still running from its last start",
            schedule_number(&param("index")),
            param("project")
        ),
        ErrorCode::Unknown => {
            "the agent sent an error this version of okhre does not know; update okhre".to_owned()
        }
    }
}

/// A byte count param as `1234.5 MB`.
fn megabytes(params: &Map<String, Value>, key: &str) -> String {
    match params.get(key).and_then(Value::as_u64) {
        Some(bytes) => format!("{:.1} MB", bytes as f64 / 1_000_000.0),
        None => "?".to_owned(),
    }
}

fn helper_failure(code: Option<i64>) -> String {
    let code = code.and_then(|code| i32::try_from(code).ok());
    let why = match code {
        Some(exit::USAGE) => "it was started with wrong arguments",
        Some(exit::WANTED_UNREADABLE) => "run\\hosts.wanted cannot be read; run okhre reload",
        Some(exit::DOMAIN_INVALID) => {
            "run\\hosts.wanted holds an invalid domain, so nothing was written"
        }
        Some(exit::HOSTS_UNREADABLE) => "the hosts file cannot be read",
        Some(exit::BLOCK_MALFORMED) => {
            "the hosts file's '# BEGIN okhre' and '# END okhre' lines do not pair up; fix them by hand"
        }
        Some(exit::BACKUP_FAILED) => {
            "run\\hosts.backup cannot be written, so the hosts file was left alone"
        }
        Some(exit::WRITE_FAILED) => {
            "the hosts file cannot be written (an antivirus may lock it); the old one is in run\\hosts.backup"
        }
        Some(exit::FLUSH_FAILED) => {
            "the hosts file was updated, but ipconfig /flushdns failed: browsers may need a minute"
        }
        _ => "it stopped unexpectedly",
    };
    match code {
        Some(code) => format!("okhre-helper failed (code {code}): {why}"),
        None => format!("okhre-helper failed: {why}"),
    }
}

fn config_problem(error: &ErrorBody, param: &dyn Fn(&str) -> String) -> String {
    let file = param("file");
    let has = |key: &str| error.params.contains_key(key);
    let mut place = file.clone();
    if has("line") {
        place.push_str(&format!(", line {}", param("line")));
    }
    let key = param("key");
    let problem = match param("reason").as_str() {
        "missing" => return format!("{file} does not exist"),
        "unreadable" => return format!("cannot read {file}"),
        "syntax" => "not valid TOML".to_owned(),
        "unknown_key" => format!("unknown key '{key}'"),
        "missing_key" => format!("missing key '{key}'"),
        "invalid_value" if has("key") => format!("invalid value for '{key}'"),
        "key_removed" if key == "site" => "[[site]] is no longer used: each project has its own file in etc\\projects (okhre project add <folder>); remove the [[site]] sections".to_owned(),
        "key_removed" => format!(
            "'{key}' is no longer used, since Okhre installs PHP and nginx itself (okhre php install, okhre nginx install); remove it"
        ),
        _ => "invalid content".to_owned(),
    };
    let mut text = format!("{place}: {problem}");
    if has("detail") {
        text.push_str(&format!("\n{}", param("detail").trim_end()));
    }
    text
}

pub fn error_code_name(code: ErrorCode) -> String {
    serde_json::to_value(code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub fn state_name(state: ServiceState) -> &'static str {
    match state {
        ServiceState::Stopped => "stopped",
        ServiceState::Starting => "starting",
        ServiceState::Running => "running",
        ServiceState::Backoff => "backoff",
        ServiceState::Stopping => "stopping",
        ServiceState::Failed => "failed",
    }
}

/// `2h 05m`, `4m 09s`, `12s`.
pub fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs();
    let (hours, minutes, seconds) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else if minutes > 0 {
        format!("{minutes}m {seconds:02}s")
    } else {
        format!("{seconds}s")
    }
}

fn uptime(status: &ServiceStatus, now: SystemTime) -> String {
    if status.state != ServiceState::Running {
        return "-".to_owned();
    }
    okhre_core::time::parse_rfc3339(&status.since)
        .and_then(|since| now.duration_since(since).ok())
        .map_or_else(|| "-".to_owned(), format_duration)
}

/// Left-aligned columns two spaces apart; the first row is the header.
fn table(rows: &[Vec<String>]) -> String {
    let mut widths = Vec::new();
    for row in rows {
        widths.resize(widths.len().max(row.len()), 0);
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let mut out = String::new();
    for row in rows {
        let cells: Vec<String> = row
            .iter()
            .zip(&widths)
            .map(|(cell, &width)| format!("{cell:<width$}"))
            .collect();
        out.push_str(cells.join("  ").trim_end());
        out.push('\n');
    }
    out
}

fn header(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// `okhre php set`'s answer.
pub fn pool_set(slot: &str, pool: &PoolSettings) -> String {
    format!(
        "PHP {slot}: {} to {} php-cgi processes; an extra one stops after {} s idle; {}.\n",
        pool.min,
        pool.max,
        pool.idle,
        if pool.run {
            "runs even when no project uses it"
        } else {
            "runs while a project uses it"
        }
    )
}

/// After `okhre php xdebug <slot> on | off`.
pub fn xdebug_set(result: &XdebugSet) -> String {
    let slot = &result.slot;
    let mut text = String::new();
    let version = result.version.as_deref().unwrap_or("?");
    if result.downloaded {
        text.push_str(&format!(
            "Downloaded Xdebug {version} for PHP {slot} (php.net publishes no checksum).\n"
        ));
    }
    let now = if result.running {
        "its php-cgi processes restart once their current request ends"
    } else {
        "it applies when the version next starts"
    };
    if result.enabled {
        text.push_str(&format!(
            "Xdebug {version} is on for PHP {slot}: {now}.\n\
             A request starts debugging with the XDEBUG_TRIGGER cookie, GET or POST value, \
             while your editor listens on port 9003.\n"
        ));
    } else {
        text.push_str(&format!("Xdebug is off for PHP {slot}: {now}.\n"));
    }
    text
}

/// After `okhre service on | off`: the switch and where the service is now.
pub fn run_switched(status: &ServiceStatus, on: bool) -> String {
    let name = &status.service;
    if !on {
        return format!("{name} is off: stopped, and it stays stopped when the agent starts.\n");
    }
    match status.state {
        ServiceState::Running => format!(
            "{name} is on: running on port {}, and it starts with the agent.\n",
            status.port
        ),
        state => format!(
            "{name} is on, but it is {}: okhre logs {name}\n",
            state_name(state)
        ),
    }
}

pub fn status_table(services: &[ServiceStatus], now: SystemTime) -> String {
    let mut rows = vec![header(&[
        "SERVICE", "STATE", "PID", "PORT", "RESTARTS", "UPTIME",
    ])];
    for status in services {
        let mut state = state_name(status.state).to_owned();
        if status.busy {
            state.push_str(", busy");
        }
        if let Some(code) = status.exit_code {
            state.push_str(&format!(", exit {code}"));
        }
        rows.push(vec![
            status.service.clone(),
            state,
            status
                .pid
                .map_or_else(|| "-".to_owned(), |pid| pid.to_string()),
            if status.port == 0 {
                "-".to_owned()
            } else {
                status.port.to_string()
            },
            status.restarts.to_string(),
            uptime(status, now),
        ]);
    }
    let mut out = table(&rows);
    let mut queued_shown = std::collections::HashSet::new();
    for status in services {
        if status.queued > 0
            && let Some(group) = &status.group
            && queued_shown.insert(group)
        {
            out.push_str(&format!(
                "{group}: {} request(s) waiting for a free php-cgi process\n",
                status.queued
            ));
        }
    }
    for status in services {
        if status.state != ServiceState::Running && !status.used_by.is_empty() {
            out.push_str(&format!(
                "{} is {} but these projects need it: {}\n",
                status.service,
                state_name(status.state),
                status.used_by.join(", ")
            ));
        }
        if let Some(error) = &status.error {
            out.push_str(&format!("{}: {}\n", status.service, describe(error)));
        }
        for warning in &status.warnings {
            out.push_str(&format!(
                "warning: {}: {}\n",
                status.service,
                describe_warning(warning)
            ));
        }
    }
    out
}

/// Who holds a port, from a warning's `process` and `pid`.
fn port_holder(warning: &Warning) -> String {
    holder(&warning.params)
}

/// Who holds a port, from `process` and `pid`.
fn holder(params: &Map<String, Value>) -> String {
    let param = |key: &str| param_text(params, key);
    match (params.get("process"), params.get("pid")) {
        (Some(_), _) if param("process") == "System" => {
            "Windows' http.sys (used by IIS and some Windows services)".to_owned()
        }
        (Some(_), Some(_)) => format!("{} (PID {})", param("process"), param("pid")),
        (None, Some(_)) => format!("the process with PID {}", param("pid")),
        _ => "another program".to_owned(),
    }
}

/// `okhre doctor`: the result, the check's name, what it found.
pub fn doctor(checks: &[DoctorCheck]) -> String {
    let mut text = String::new();
    for check in checks {
        let result = match check.result {
            CheckResult::Ok => "ok",
            CheckResult::Info => "info",
            CheckResult::Warning => "warning",
            CheckResult::Problem => "problem",
        };
        text.push_str(&format!(
            "{result:<8} {:<15} {}\n",
            check_name(check.check),
            doctor_line(check)
        ));
    }
    text
}

fn check_name(check: Check) -> &'static str {
    match check {
        Check::VcRuntime => "VC++ runtime",
        Check::PortHolders => "Ports",
        Check::HostsBlock => "Hosts file",
        Check::CaTrust => "HTTPS CA",
        Check::ExcludedPorts => "Excluded ports",
        Check::DiskSpace => "Disk space",
        Check::ShimPath => "Shim",
        Check::Defender => "Defender",
    }
}

/// `a`, `a and b`, `a, b and c`.
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn texts(params: &Map<String, Value>, key: &str) -> Vec<String> {
    params
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| match item {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .collect()
}

/// Gigabytes with one decimal.
fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

fn doctor_line(check: &DoctorCheck) -> String {
    let params = &check.params;
    let param = |key: &str| param_text(params, key);
    let has = |key: &str| {
        params.get(key).is_some_and(|value| match value {
            Value::Array(items) => !items.is_empty(),
            Value::Bool(on) => *on,
            Value::Null => false,
            _ => true,
        })
    };
    let flag = |key: &str| params.get(key).and_then(Value::as_bool);
    let number = |key: &str| params.get(key).and_then(Value::as_i64);
    match (check.check, check.result) {
        (Check::VcRuntime, _) if has("missing") => format!(
            "PHP {} cannot start: the Visual C++ runtime is missing. Install the latest Visual C++ Redistributable for x64 from {}",
            and_list(&texts(params, "missing")),
            okhre_core::VC_REDIST_PAGE
        ),
        (Check::VcRuntime, _) if has("failed") => format!(
            "PHP {} did not answer `php-cgi -v`.",
            and_list(&texts(params, "failed"))
        ),
        (Check::VcRuntime, _) if has("php") => {
            let php = texts(params, "php");
            let verb = if php.len() == 1 { "starts" } else { "start" };
            format!("PHP {} {verb}.", and_list(&php))
        }
        (Check::VcRuntime, _) => "No PHP installed yet.".to_owned(),

        (Check::PortHolders, _) if has("held") => {
            // One phrase per service and holder: "80 and 443 (nginx) are held by …".
            let rows = params.get("held").and_then(Value::as_array);
            let mut groups: Vec<(String, String, Vec<String>)> = Vec::new();
            let mut web = false;
            for row in rows.into_iter().flatten() {
                let Some(row) = row.as_object() else { continue };
                let service = param_text(row, "service");
                web |= service == "nginx";
                let who = holder(row);
                let port = param_text(row, "port");
                match groups.iter_mut().find(|(s, w, _)| *s == service && *w == who) {
                    Some((_, _, ports)) => ports.push(port),
                    None => groups.push((service, who, vec![port])),
                }
            }
            let lines: Vec<String> = groups
                .iter()
                .map(|(service, who, ports)| {
                    let verb = if ports.len() == 1 { "is" } else { "are" };
                    format!("{} ({service}) {verb} held by {who}", and_list(ports))
                })
                .collect();
            let mut text = lines.join("; ");
            text.push('.');
            if check.result == CheckResult::Problem {
                text.push_str(" Stop that program, or the service moves to another port when it starts.");
            } else if web {
                text.push_str(" nginx uses 15080 and 15443 instead: site addresses carry the port.");
            }
            text
        }
        (Check::PortHolders, _) => {
            "Nothing else holds 80, 443 or a service's port.".to_owned()
        }

        (Check::HostsBlock, _) if flag("malformed") == Some(true) => {
            "The okhre block's BEGIN and END lines do not pair up: fix the hosts file by hand, then `okhre hosts sync`.".to_owned()
        }
        (Check::HostsBlock, _) => {
            let mut parts = Vec::new();
            if has("missing") {
                parts.push(format!("Not in the hosts file: {}.", param("missing")));
            }
            if has("extra") {
                parts.push(format!(
                    "Left in the hosts file: {}.",
                    param("extra")
                ));
            }
            if parts.is_empty() {
                "Every enabled site's domain is in the hosts file.".to_owned()
            } else {
                parts.push(
                    "`okhre hosts sync` puts it right (asks for admin rights).".to_owned(),
                );
                parts.join(" ")
            }
        }

        (Check::CaTrust, _) if flag("exists") == Some(false) => {
            "No CA yet: no site uses HTTPS.".to_owned()
        }
        (Check::CaTrust, CheckResult::Info) => {
            format!("{} cannot be read.", param("cert"))
        }
        (Check::CaTrust, _) => {
            let days = number("days").unwrap_or(0);
            if days < 0 {
                "Okhre's CA has expired: browsers warn on every HTTPS site.".to_owned()
            } else if flag("trusted") == Some(false) {
                "Windows does not trust Okhre's CA, so HTTPS sites show a warning: `okhre tls trust`.".to_owned()
            } else {
                format!("Trusted; it expires in {days} days.")
            }
        }

        (Check::ExcludedPorts, CheckResult::Info) => {
            "Windows' excluded port ranges cannot be read (netsh).".to_owned()
        }
        (Check::ExcludedPorts, _) if has("covered") => {
            let rows = params.get("covered").and_then(Value::as_array);
            let mut lines = Vec::new();
            for row in rows.into_iter().flatten() {
                let Some(row) = row.as_object() else { continue };
                let administered = row.get("administered").and_then(Value::as_bool) == Some(true);
                lines.push(format!(
                    "Windows keeps {}-{} from programs ({}), which covers {}",
                    param_text(row, "start"),
                    param_text(row, "end"),
                    if administered { "set by an administrator; Okhre's binds still work" } else { "reserved at boot, often by Hyper-V, WSL or Docker" },
                    param_text(row, "ports"),
                ));
            }
            let mut text = lines.join("; ");
            text.push('.');
            if check.result == CheckResult::Problem {
                text.push_str(" Restarting Windows usually moves the range; then `okhre restart all`.");
            }
            text
        }
        (Check::ExcludedPorts, _) => {
            "No excluded range covers Okhre's ports.".to_owned()
        }

        (Check::DiskSpace, CheckResult::Info) => {
            format!("The free space on {}'s drive cannot be read.", param("root"))
        }
        (Check::DiskSpace, result) => {
            let free = params.get("free").and_then(Value::as_u64).unwrap_or(0);
            if result == CheckResult::Warning {
                let needed = params.get("needed").and_then(Value::as_u64).unwrap_or(0);
                let what = if flag("mysql") == Some(true) {
                    "a MySQL update, its data copied first,"
                } else {
                    "an update"
                };
                format!(
                    "Only {} free on {}'s drive: {what} needs about {}.",
                    gigabytes(free),
                    param("root"),
                    gigabytes(needed)
                )
            } else {
                format!("{} free on {}'s drive.", gigabytes(free), param("root"))
            }
        }

        (Check::ShimPath, CheckResult::Info) => "Your Path cannot be read.".to_owned(),
        (Check::ShimPath, _) if flag("on") == Some(false) => {
            "Off: `okhre shim on` makes `php` and `composer` in new terminals follow each project's PHP.".to_owned()
        }
        (Check::ShimPath, _) if flag("ready") == Some(false) => format!(
            "php.exe and composer.exe are missing from {}: restart the agent to copy them there.",
            param("folder")
        ),
        (Check::ShimPath, _) if flag("first") == Some(false) => {
            "On, but not first in your Path: `okhre shim on` puts it first.".to_owned()
        }
        (Check::ShimPath, _) if has("shadowed") => format!(
            "On, but new terminals find {} first, and Okhre does not change that. `okhre shim status` gives the line that uses Okhre's in one window.",
            and_list(&texts(params, "shadowed"))
        ),
        (Check::ShimPath, _) => format!("{} is first in your Path.", param("folder")),

        (Check::Defender, _) => format!(
            "Its exclusions cannot be read without admin rights. Scanning the root slows PHP and MySQL; to exclude it, in an administrator PowerShell: Add-MpPreference -ExclusionPath '{}'",
            param("root")
        ),
    }
}

pub fn describe_warning(warning: &Warning) -> String {
    let param = |key: &str| param_text(&warning.params, key);
    match warning.code {
        WarningCode::PhpSecurityOnly => format!(
            "PHP {} only gets security fixes, until {}",
            param("slot"),
            param("until")
        ),
        WarningCode::ComposerSecurityOnly => format!(
            "Composer {} only gets critical security fixes, until {}",
            param("slot"),
            param("until")
        ),
        WarningCode::PhpEndOfLife => format!(
            "PHP {} gets no fixes any more (end of life since {})",
            param("slot"),
            param("since")
        ),
        WarningCode::ManualFoldersKept => format!(
            "left in place because they were put there by hand: {}. Delete them, or the next agent start registers them again",
            param("paths")
        ),
        WarningCode::SlotNotInstalled => format!(
            "PHP {0} is used by an enabled project but not installed: okhre php install {0}",
            param("slot")
        ),
        WarningCode::NginxUnsupported => format!(
            "nginx {} gets no fixes any more: only the newest stable and mainline branches do",
            param("slot")
        ),
        WarningCode::PortInUse => format!(
            "port {} is held by {}, so a fallback port is used",
            param("port"),
            port_holder(warning)
        ),
        WarningCode::LocalPortInUse => format!(
            "port {} is held by {}, so this project is served on its domains only until it is free",
            param("port"),
            port_holder(warning)
        ),
        WarningCode::DomainForcesHttps => format!(
            "{}: browsers open .dev and .app domains over HTTPS only",
            param("domain")
        ),
        WarningCode::DomainMdns => format!(
            "{}: .local names are first looked up on the network (mDNS), which can make them slow",
            param("domain")
        ),
        WarningCode::DomainMayBePublic => format!(
            "{}: this top-level domain may exist on the internet; .test never does",
            param("domain")
        ),
        WarningCode::HostsOutOfSync => format!(
            "not in the hosts file yet: {}. Run okhre hosts sync (asks for admin rights)",
            param("missing")
        ),
        WarningCode::RestartRequired => format!("restart it to apply the new {}", param("reason")),
        WarningCode::FolderInUse => {
            format!("the folder is already served by {} too", param("projects"))
        }
        WarningCode::MysqlInnovation => format!(
            "MySQL {} is an Innovation release: it gets no fixes once the next one is out; the LTS versions do",
            param("slot")
        ),
        WarningCode::MysqlEndOfLife => format!("MySQL {} gets no fixes any more", param("slot")),
        WarningCode::ProcessExited => match warning.params.get("exit_code") {
            Some(serde_json::Value::Number(_)) => {
                format!("{} exited with code {}", param("name"), param("exit_code"))
            }
            _ => format!("{} exited", param("name")),
        },
        WarningCode::CommandsNotApproved => format!(
            "the commands in its .okhre.toml do not run until you approve them: okhre project approve {}",
            param("project")
        ),
        WarningCode::DataKept => format!(
            "its data stays in {}; add --delete-data to delete it",
            param("path")
        ),
        WarningCode::Unknown => {
            "the agent sent a warning this version of okhre does not know; update okhre".to_owned()
        }
    }
}

pub const FIREFOX_NOTE: &str = "Firefox 120 and later trust it too once restarted; older versions need security.enterprise_roots.enabled set to true in about:config.";

/// `okhre update`: both versions, and the release page when there is one.
pub fn app_latest(info: &AppLatest) -> String {
    let mut out = format!("Installed:  {}\n", info.current);
    let Some(latest) = &info.latest else {
        out.push_str("Newest:     no release is published yet\n");
        return out;
    };
    let newer = okhre_core::release::newer(&info.current, latest);
    out.push_str(&format!(
        "Newest:     {latest}{}\n",
        if newer { ", newer" } else { "" }
    ));
    if let Some(url) = &info.url {
        out.push_str(&format!("Page:       {url}\n"));
    }
    out.push_str(if newer {
        "Download it from that page: Okhre does not update itself.\n"
    } else {
        "Nothing newer is published.\n"
    });
    out
}

pub fn hosts_status(status: &HostsStatus) -> String {
    if status.malformed {
        return "The hosts file's '# BEGIN okhre' and '# END okhre' lines do not pair up: fix them by hand, then run okhre hosts sync.\n".to_owned();
    }
    if status.in_sync {
        return "The hosts file is up to date.\n".to_owned();
    }
    let mut out = String::new();
    if !status.missing.is_empty() {
        out.push_str(&format!("Missing: {}\n", status.missing.join(", ")));
    }
    if !status.extra.is_empty() {
        out.push_str(&format!("No longer used: {}\n", status.extra.join(", ")));
    }
    out.push_str("Run okhre hosts sync to update the hosts file (asks for admin rights).\n");
    out
}

pub fn tls_status(status: &TlsStatus) -> String {
    let mut rows = vec![];
    let line = |key: &str, value: String| vec![key.to_owned(), value];
    if !status.ca_exists {
        rows.push(line(
            "CA",
            "not created yet: Okhre creates it for the first enabled project with a domain and tls = true".to_owned(),
        ));
    } else {
        let origin = if status.imported_from_mkcert {
            " (mkcert's, imported)"
        } else {
            ""
        };
        rows.push(line("CA", format!("{}{origin}", status.ca_cert)));
        rows.push(line(
            "trusted",
            if status.ca_trusted {
                "yes".to_owned()
            } else {
                "no: run okhre tls trust".to_owned()
            },
        ));
        rows.push(line(
            "key",
            format!(
                "{}: whoever has this file can make certificates your browsers trust",
                status.ca_key
            ),
        ));
    }
    let mut out = table(&rows);
    out.push_str(FIREFOX_NOTE);
    out.push('\n');
    out
}

pub fn tls_imported(imported: &TlsImported) -> String {
    let mut out = format!("Imported mkcert's CA from {}.\n", imported.from);
    if !imported.reissued.is_empty() {
        out.push_str(&format!(
            "Issued again from it: {}\n",
            imported.reissued.join(", ")
        ));
    }
    out.push_str(
        "If mkcert -install was run, browsers already trust it; else run okhre tls trust.\n",
    );
    out
}

fn project_state(state: ProjectState) -> &'static str {
    match state {
        ProjectState::Enabled => "enabled",
        ProjectState::Disabled => "disabled",
        ProjectState::Invalid => "invalid",
    }
}

pub fn project_urls(info: &ProjectInfo) -> String {
    info.urls.iter().map(|url| format!("  {url}\n")).collect()
}

pub fn project_added(info: &ProjectInfo) -> String {
    let mut out = format!("Added {}", info.id);
    if let Some(project) = &info.project {
        out.push_str(&format!(" ({}", project.preset));
        if let Some(php) = &project.php {
            out.push_str(&format!(", PHP {php}"));
        }
        out.push(')');
    }
    out.push_str(":\n");
    out.push_str(&project_urls(info));
    if let Some(error) = &info.error {
        out.push_str(&format!("{}: {}\n", info.id, describe(error)));
    }
    out.push_str(&warning_lines(&info.warnings));
    out
}

pub fn project_list(projects: &[ProjectInfo]) -> String {
    if projects.is_empty() {
        return "No project yet. Add one with: okhre project add <folder>\n".to_owned();
    }
    let mut rows = vec![header(&["ID", "STATE", "PRESET", "PHP", "URL", "PATH"])];
    for info in projects {
        let project = info.project.as_ref();
        let field = |value: Option<String>| value.unwrap_or_else(|| "-".to_owned());
        rows.push(vec![
            info.id.clone(),
            project_state(info.state).to_owned(),
            field(project.map(|p| p.preset.clone())),
            field(project.and_then(|p| p.php.clone())),
            field(info.urls.first().cloned()),
            field(project.map(|p| p.path.clone())),
        ]);
    }
    let mut out = table(&rows);
    for info in projects {
        if let Some(error) = &info.error {
            out.push_str(&format!("{}: {}\n", info.id, describe(error)));
        }
        for warning in &info.warnings {
            out.push_str(&format!(
                "warning: {}: {}\n",
                info.id,
                describe_warning(warning)
            ));
        }
    }
    out
}

pub fn project_details(info: &ProjectInfo) -> String {
    let mut rows: Vec<Vec<String>> = vec![
        vec!["id".to_owned(), info.id.clone()],
        vec!["state".to_owned(), project_state(info.state).to_owned()],
    ];
    if let Some(project) = &info.project {
        let mut line = |key: &str, value: String| rows.push(vec![key.to_owned(), value]);
        line("name", project.name.clone().unwrap_or_default());
        line("group", info.group_name.clone().unwrap_or_default());
        line("path", project.path.clone());
        line("preset", project.preset.clone());
        let docroot = project.docroot.clone().unwrap_or_default();
        line(
            "docroot",
            if docroot.is_empty() {
                "(the project folder)".to_owned()
            } else {
                docroot
            },
        );
        line("php", project.php.clone().unwrap_or_else(|| "-".to_owned()));
        line(
            "domains",
            if project.domains.is_empty() {
                "-".to_owned()
            } else {
                project.domains.join(", ")
            },
        );
        line("tls", project.tls.to_string());
        line(
            "local port",
            project
                .local_port
                .map_or_else(|| "-".to_owned(), |port| port.to_string()),
        );
        if let Some(port) = project.proxy_port {
            line("proxy port", port.to_string());
        }
        if project.ejected {
            line(
                "nginx",
                format!("ejected: etc\\projects\\{}.nginx.conf", info.id),
            );
        }
        for process in &project.processes {
            line(
                &format!("process {}", process.name),
                format!("own: {}", process.cmd),
            );
        }
        for (index, schedule) in project.schedules.iter().enumerate() {
            line(
                &format!("schedule {}", index + 1),
                format!("own: {} {}", schedule.cron, schedule.cmd),
            );
        }
        if let Some(shared) = &info.shared {
            line(".okhre.toml", shared.path.clone());
            let state = |replaced: bool| {
                if replaced {
                    " (replaced by its own)"
                } else if shared.approved {
                    ""
                } else {
                    " (waiting for approval)"
                }
            };
            for process in &shared.processes {
                let replaced = shared.replaced.contains(&process.name);
                line(
                    &format!("process {}", process.name),
                    format!("shared: {}{}", process.cmd, state(replaced)),
                );
            }
            for schedule in &shared.schedules {
                let state = if project.schedules.contains(schedule) {
                    " (also its own)"
                } else {
                    state(false)
                };
                line(
                    "schedule",
                    format!("shared: {} {}{state}", schedule.cron, schedule.cmd),
                );
            }
        }
    }
    let mut out = table(&rows);
    if !info.urls.is_empty() {
        out.push_str("urls\n");
        out.push_str(&project_urls(info));
    }
    if let Some(error) = &info.error {
        out.push_str(&format!("error: {}\n", describe(error)));
    }
    if let Some(error) = info
        .shared
        .as_ref()
        .and_then(|shared| shared.error.as_ref())
    {
        out.push_str(&format!(
            "error: .okhre.toml: {}; nothing in it runs\n",
            describe(error)
        ));
    }
    out.push_str(&warning_lines(&info.warnings));
    out
}

/// What `okhre project add` says a folder's `.okhre.toml` asks for.
pub fn needs(needs: &[Need]) -> String {
    if needs.is_empty() {
        return String::new();
    }
    let mut out = "Its .okhre.toml asks for what is not here yet; nothing is installed or turned on for you:\n".to_owned();
    for need in needs {
        let name = tool_name(need.tool);
        let tool = tool_command(need.tool);
        let line = match (need.kind, need.slot.as_deref()) {
            (NeedKind::Install, Some(slot)) => {
                format!("{name} {slot} is not installed: okhre {tool} install {slot}")
            }
            (NeedKind::Install, None) => format!("{name} is not installed: okhre {tool} install"),
            (NeedKind::TurnOn, slot) => {
                let service = match (need.tool, slot) {
                    (Tool::Mysql | Tool::Redis, Some(slot)) => format!("{tool}-{slot}"),
                    _ => tool.to_owned(),
                };
                format!(
                    "{name}{} is off: okhre service on {service}",
                    slot.map(|slot| format!(" {slot}")).unwrap_or_default()
                )
            }
        };
        out.push_str(&format!("  {line}\n"));
    }
    out
}

/// The commands of a `.okhre.toml`, as `approve` shows them before.
pub fn shared_commands(shared: &SharedInfo) -> String {
    let mut out = format!("Commands in {}:\n", shared.path);
    for process in &shared.processes {
        out.push_str(&format!("  process {}: {}", process.name, process.cmd));
        if let Some(cwd) = &process.cwd {
            out.push_str(&format!(" (in {cwd})"));
        }
        out.push('\n');
        for (name, value) in &process.env {
            out.push_str(&format!("    env {name}={value}\n"));
        }
    }
    for schedule in &shared.schedules {
        out.push_str(&format!("  schedule {}: {}\n", schedule.cron, schedule.cmd));
    }
    out
}

/// After `add`: the shared commands that wait for approval.
pub fn shared_waiting(id: &str, shared: &SharedInfo) -> String {
    if let Some(error) = &shared.error {
        return format!("Its .okhre.toml is not used: {}\n", describe(error));
    }
    if shared.approved {
        return String::new();
    }
    format!(
        "{}They do not run until you approve them: okhre project approve {id}\n",
        shared_commands(shared)
    )
}

/// `okhre project process list`: each process with its state, its own and
/// the `.okhre.toml`'s.
pub fn process_list(
    id: &str,
    processes: &[ProcessRecord],
    shared: Option<&SharedInfo>,
    status: &[ServiceStatus],
) -> String {
    let shared_processes = shared
        .map(|shared| shared.processes.as_slice())
        .unwrap_or_default();
    if processes.is_empty() && shared_processes.is_empty() {
        return format!(
            "{id} has no process. Add one with: okhre project process add {id} <name> --cmd \"...\"\n"
        );
    }
    let mut rows = vec![header(&[
        "NAME",
        "FROM",
        "STATE",
        "AUTOSTART",
        "RESTART",
        "FOLDER",
        "COMMAND",
    ])];
    let from = |process: &ProcessRecord| -> (&str, bool) {
        if processes.contains(process) {
            return ("own", true);
        }
        match shared {
            Some(shared) if shared.replaced.contains(&process.name) => ("shared, replaced", false),
            Some(shared) if shared.approved => ("shared", true),
            _ => ("shared, waiting", false),
        }
    };
    for process in processes.iter().chain(shared_processes) {
        let (from, runs) = from(process);
        let service = format!("{id}/{}", process.name);
        let state = match status.iter().find(|status| status.service == service) {
            Some(status) if runs => {
                let mut state = state_name(status.state).to_owned();
                if let Some(code) = status.exit_code {
                    state.push_str(&format!(", exit {code}"));
                }
                state
            }
            Some(_) | None if runs => "stopped".to_owned(),
            _ => "-".to_owned(),
        };
        rows.push(vec![
            process.name.clone(),
            from.to_owned(),
            state,
            if process.autostart { "yes" } else { "no" }.to_owned(),
            restart_name(process.restart).to_owned(),
            process.cwd.clone().unwrap_or_else(|| "-".to_owned()),
            process.cmd.clone(),
        ]);
    }
    table(&rows)
}

/// `okhre project schedule list`: each schedule with its last run, its own
/// then the approved ones of its `.okhre.toml` (`true`).
pub fn schedule_list(id: &str, schedules: &[(&ScheduleRecord, ScheduleStatus, bool)]) -> String {
    if schedules.is_empty() {
        return format!(
            "{id} has no schedule. Add one with: okhre project schedule add {id} \"* * * * *\" --cmd \"...\"\n"
        );
    }
    let mut rows = vec![header(&[
        "N", "FROM", "CRON", "LAST RUN", "EXIT", "COMMAND",
    ])];
    for (index, (schedule, status, shared)) in schedules.iter().enumerate() {
        let last_run = status
            .last_run
            .as_deref()
            .map_or_else(|| "-".to_owned(), local_stamp);
        let exit = match (status.running, status.last_exit_code) {
            (true, _) => "running".to_owned(),
            (false, Some(code)) => code.to_string(),
            (false, None) => "-".to_owned(),
        };
        rows.push(vec![
            (index + 1).to_string(),
            if *shared { "shared" } else { "own" }.to_owned(),
            schedule.cron.clone(),
            last_run,
            exit,
            schedule.cmd.clone(),
        ]);
    }
    table(&rows)
}

/// An agent timestamp on the local clock, `2026-12-06 14:03:05`.
fn local_stamp(rfc3339: &str) -> String {
    okhre_core::time::parse_rfc3339(rfc3339)
        .and_then(okhre_platform::system::local_time)
        .map_or_else(
            || rfc3339.to_owned(),
            |at| {
                format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                    at.year, at.month, at.day, at.hour, at.minute, at.second
                )
            },
        )
}

/// A log line with the agent's UTC time first, shown on the local clock:
/// `2026-12-06 14:03:05 GET /`. A line without that time is left as it is.
pub fn log_line(line: &str) -> String {
    match line.split_once(' ') {
        Some((stamp, rest)) if okhre_core::time::parse_rfc3339(stamp).is_some() => {
            format!("{} {rest}", local_stamp(stamp))
        }
        _ => line.to_owned(),
    }
}

/// Now on the local clock, for the lines the CLI adds to a followed log.
pub fn now_stamp() -> String {
    local_stamp(&okhre_core::time::rfc3339(std::time::SystemTime::now()))
}

/// The agent counts schedules from 0; people, from 1.
fn schedule_number(index: &str) -> String {
    index
        .parse::<usize>()
        .map_or_else(|_| index.to_owned(), |index| (index + 1).to_string())
}

pub fn restart_name(restart: RestartPolicy) -> &'static str {
    match restart {
        RestartPolicy::Always => "always",
        RestartPolicy::OnFailure => "on-failure",
        RestartPolicy::Never => "never",
    }
}

pub fn warning_lines(warnings: &[Warning]) -> String {
    warnings
        .iter()
        .map(|warning| format!("warning: {}\n", describe_warning(warning)))
        .collect()
}

fn date(rfc3339: &str) -> &str {
    rfc3339.get(..10).unwrap_or(rfc3339)
}

pub fn slot_list(tool: Tool, list: &SlotList) -> String {
    let mut out = String::new();
    if list.slots.is_empty() {
        out.push_str(&match tool {
            Tool::Php => {
                "No PHP version is installed. Install one with: okhre php install 8.4\n".to_owned()
            }
            other => format!(
                "No {} version is installed. Install one with: okhre {} install\n",
                tool_name(other),
                tool_command(other)
            ),
        });
    } else {
        let mut columns = vec!["VERSION", "ACTIVE", "PATCHES", "PREVIOUS", "USED BY"];
        if tool == Tool::Php {
            columns.extend(["PROCESSES", "XDEBUG"]);
        }
        let mut rows = vec![header(&columns)];
        for slot in &list.slots {
            // `8.4.29 download, 8.4.28 manual (my-php)`
            let patches: Vec<String> = slot
                .patches
                .iter()
                .map(|patch| {
                    let mut text = format!("{} {}", patch.version, patch.source);
                    if patch.folder != patch.version {
                        text.push_str(&format!(" ({})", patch.folder));
                    }
                    if !patch.verified {
                        text.push_str(" unverified");
                    }
                    text
                })
                .collect();
            let mut name = slot.slot.clone();
            if slot.hold {
                name.push_str(" (hold)");
            }
            if slot.selected {
                name.push_str(" (in use)");
            }
            if slot.pool.is_some_and(|pool| pool.run) {
                name.push_str(" (always on)");
            }
            let mut row = vec![
                name,
                slot.active
                    .clone()
                    .unwrap_or_else(|| "not installed".to_owned()),
                if patches.is_empty() {
                    "-".to_owned()
                } else {
                    patches.join(", ")
                },
                slot.previous.as_ref().map_or_else(
                    || "-".to_owned(),
                    |previous| format!("{} until {}", previous.version, date(&previous.keep_until)),
                ),
                if slot.used_by.is_empty() {
                    "-".to_owned()
                } else {
                    slot.used_by.join(", ")
                },
            ];
            if tool == Tool::Php {
                row.push(slot.pool.map_or_else(
                    || "-".to_owned(),
                    |pool| format!("{}-{}", pool.min, pool.max),
                ));
                row.push(slot.xdebug.clone().unwrap_or_else(|| "off".to_owned()));
            }
            rows.push(row);
        }
        out.push_str(&table(&rows));
    }
    for slot in &list.slots {
        out.push_str(&warning_lines(&slot.warnings));
    }
    for found in &list.unidentified {
        out.push_str(&format!(
            "not recognised: bin/{}/{}: {}\n",
            tool_command(found.tool),
            found.folder,
            describe(&found.error)
        ));
    }
    out
}

/// nginx's branches: an even minor (1.30) is stable, an odd one mainline.
fn nginx_branch(slot: &str) -> &'static str {
    let even = slot
        .rsplit('.')
        .next()
        .and_then(|minor| minor.parse::<u32>().ok())
        .is_some_and(|minor| minor % 2 == 0);
    if even { "stable" } else { "mainline" }
}

fn support_text(available: &Available, slot: &str) -> String {
    match available.branches.iter().find(|branch| branch.slot == slot) {
        None => "-".to_owned(),
        Some(branch) => {
            let date = branch.date.as_deref().unwrap_or("?");
            match branch.support.as_str() {
                "active" if available.tool == Tool::Nginx => nginx_branch(slot).to_owned(),
                "unsupported" => format!("{}, no fixes", nginx_branch(slot)),
                "active" => "active".to_owned(),
                "security_only" => format!("security fixes until {date}"),
                "end_of_life" if branch.date.is_none() => "end of life".to_owned(),
                "end_of_life" => format!("end of life since {date}"),
                "innovation" => "innovation".to_owned(),
                other => other.to_owned(),
            }
        }
    }
}

/// One line per version (`8.4`) with its newest patch, or every patch with `all`.
pub fn available(available: &Available, all: bool) -> String {
    let mut rows = Vec::new();
    if all {
        rows.push(header(&["PATCH", "CHECKSUM", "INSTALLED"]));
        for version in &available.versions {
            rows.push(vec![
                version.version.clone(),
                if version.verified { "yes" } else { "no" }.to_owned(),
                if version.installed { "yes" } else { "" }.to_owned(),
            ]);
        }
    } else {
        rows.push(header(&["VERSION", "NEWEST", "SUPPORT", "INSTALLED"]));
        let mut seen: Vec<&str> = Vec::new();
        for version in &available.versions {
            if seen.contains(&version.slot.as_str()) {
                continue;
            }
            seen.push(&version.slot);
            let mut newest = version.version.clone();
            if !version.verified {
                newest.push_str(" (no checksum)");
            }
            let installed: Vec<&str> = available
                .versions
                .iter()
                .filter(|other| other.slot == version.slot && other.installed)
                .map(|other| other.version.as_str())
                .collect();
            rows.push(vec![
                version.slot.clone(),
                newest,
                support_text(available, &version.slot),
                installed.join(", "),
            ]);
        }
    }
    table(&rows)
}

pub fn installed(result: &SlotInstalled) -> String {
    let mut text = format!("Installed {} {}", tool_name(result.tool), result.version);
    if result.active {
        text.push_str(&format!(", the active patch of {}", result.slot));
    }
    text.push('.');
    if !result.verified {
        text.push_str(if result.tool == Tool::Mysql {
            " Its signature was not checked."
        } else {
            " It has no published checksum."
        });
    }
    if !result.active {
        text.push_str(&format!(
            " {} keeps its active patch: okhre {} update {} switches to the newest.",
            result.slot,
            tool_command(result.tool),
            result.slot
        ));
    }
    text.push('\n');
    text.push_str(&warning_lines(&result.warnings));
    text
}

pub fn updated(result: &SlotUpdated) -> String {
    let tool = tool_name(result.tool);
    let mut text = match (&result.from, result.updated) {
        (_, false) => format!("{tool} {} is up to date ({}).\n", result.slot, result.to),
        (Some(from), true) => format!(
            "Updated {tool} {} from {from} to {}. {from} stays installed for 7 days: okhre {} rollback {}\n",
            result.slot,
            result.to,
            tool_command(result.tool),
            result.slot
        ),
        (None, true) => format!("Updated {tool} {} to {}.\n", result.slot, result.to),
    };
    text.push_str(&warning_lines(&result.warnings));
    text
}

pub fn rolled_back(result: &SlotRolledBack) -> String {
    format!(
        "{} {}: {} is active again (was {}).\n",
        tool_name(result.tool),
        result.slot,
        result.to,
        result.from
    )
}

pub fn nginx_selected(result: &NginxSelected) -> String {
    match &result.previous {
        Some(previous) => format!(
            "nginx {} now serves every project (was {previous}).\n",
            result.slot
        ),
        None => format!("nginx {} now serves every project.\n", result.slot),
    }
}

/// `okhre shim on | off | status`.
pub fn shim_info(info: &ShimInfo) -> String {
    let mut text = if info.first && !info.shadowed.is_empty() {
        let found: Vec<String> = info.shadowed.iter().map(|s| s.path.clone()).collect();
        format!(
            "On: {} is first in your Path, but Windows reads the machine's Path before yours.\nNew terminals find {} first, and Okhre does not change that. To use Okhre's in one PowerShell window:\n  {}\n",
            info.folder,
            and_list(&found),
            okhre_core::shim::one_window(&info.folder)
        )
    } else if info.first {
        format!(
            "On: {} is first in your Path. Terminals opened from now on run Okhre's php and composer; those already open keep their old Path.\n",
            info.folder
        )
    } else if info.on {
        format!(
            "On, but not first: {} is in your Path after other folders. `okhre shim on` puts it first.\n",
            info.folder
        )
    } else {
        format!(
            "Off: {} is not in your Path. `okhre shim on` puts it there.\n",
            info.folder
        )
    };
    if !info.ready {
        text.push_str(&format!(
            "warning: php.exe and composer.exe are missing from {}: restart the agent to copy them there.\n",
            info.folder
        ));
    }
    text
}

/// `okhre php default`.
pub fn php_default(answer: &PhpDefault, changed: bool) -> String {
    match (&answer.slot, changed) {
        (Some(slot), true) => format!("PHP {slot} now runs outside projects.\n"),
        (Some(slot), false) => format!("PHP {slot} runs outside projects.\n"),
        (None, true) => {
            "No default any more: the newest installed PHP runs outside projects.\n".to_owned()
        }
        (None, false) => "No default: the newest installed PHP runs outside projects.\n".to_owned(),
    }
}

pub fn removed(result: &SlotRemoved) -> String {
    let mut text = format!("Removed {} {}", tool_name(result.tool), result.slot);
    if !result.deleted.is_empty() {
        text.push_str(&format!(" and deleted {}", result.deleted.join(", ")));
    }
    text.push_str(".\n");
    text.push_str(&warning_lines(&result.warnings));
    text
}

pub fn rescanned(result: &Rescanned) -> String {
    let mut out = String::new();
    for found in &result.added {
        out.push_str(&format!(
            "Registered {} {} from bin/{}/{}.\n",
            tool_name(found.tool),
            found.version,
            tool_command(found.tool),
            found.folder
        ));
    }
    for found in &result.unidentified {
        out.push_str(&format!(
            "not recognised: bin/{}/{}: {}\n",
            tool_command(found.tool),
            found.folder,
            describe(&found.error)
        ));
    }
    if out.is_empty() {
        out.push_str("No new build found.\n");
    }
    out
}

/// `Downloading PHP 8.4.29: 12.3 of 31.0 MB (40%)`.
pub fn build_check_line(tool: Tool, version: &str) -> String {
    format!(
        "Checking the {} {version} build (Windows may scan it first)…",
        tool_name(tool)
    )
}

pub fn saving_data_line(tool: Tool, slot: &str) -> String {
    format!("Saving the {} {slot} data…", tool_name(tool))
}

pub fn databases(result: &Databases) -> String {
    let mut text = format!("MySQL {} on 127.0.0.1:{}\n", result.slot, result.port);
    if result.databases.is_empty() {
        text.push_str("No databases yet: okhre db create <name>\n");
    }
    for name in &result.databases {
        text.push_str(&format!("  {name}\n"));
    }
    text
}

pub fn db_created(result: &DbChanged) -> String {
    format!(
        "Created the database {} on MySQL {} (127.0.0.1:{}). To connect: okhre db env {}\n",
        result.name, result.slot, result.port, result.name
    )
}

/// `okhre db env` and `okhre <tool> env`: one labelled value a line.
pub fn connection(details: &[Detail]) -> String {
    let rows: Vec<Vec<String>> = details
        .iter()
        .map(|(label, value)| {
            let value = if value.is_empty() { "(none)" } else { value };
            vec![detail_label(label).to_owned(), value.to_owned()]
        })
        .collect();
    table(&rows)
}

fn detail_label(label: &str) -> &str {
    match label {
        "host" => "Host",
        "port" => "Port",
        "database" => "Database",
        "username" => "User",
        "password" => "Password",
        "url" => "URL",
        "smtp_port" => "SMTP port",
        "endpoint" => "Endpoint",
        "access_key" => "Access key",
        "secret_key" => "Secret key",
        "region" => "Region",
        "path_style" => "Path-style",
        other => other,
    }
}

pub fn db_dropped(result: &DbChanged) -> String {
    format!(
        "Deleted the database {} from MySQL {}.\n",
        result.name, result.slot
    )
}

pub fn db_opened(client: DbClient, name: &str, port: u16) -> String {
    if client.args(port, name).is_empty() {
        format!(
            "Started {}; connect it to 127.0.0.1:{port} as root, no password, database {name}.\n",
            client.name()
        )
    } else {
        format!("Opened {name} in {}.\n", client.name())
    }
}

pub fn progress_line(tool: Tool, version: &str, received: u64, total: Option<u64>) -> String {
    let mb = |bytes: u64| bytes as f64 / 1_000_000.0;
    match total.filter(|&total| total > 0) {
        Some(total) => format!(
            "Downloading {} {version}: {:.1} of {:.1} MB ({}%)",
            tool_name(tool),
            mb(received),
            mb(total),
            received.saturating_mul(100) / total
        ),
        None => format!(
            "Downloading {} {version}: {:.1} MB",
            tool_name(tool),
            mb(received)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installed_patch_says_whether_it_is_active() {
        let result = |active: bool| SlotInstalled {
            tool: Tool::Composer,
            slot: "2".to_owned(),
            version: "2.11.4".to_owned(),
            verified: true,
            active,
            warnings: Vec::new(),
        };
        assert_eq!(
            installed(&result(true)),
            "Installed Composer 2.11.4, the active patch of 2.\n"
        );
        assert_eq!(
            installed(&result(false)),
            "Installed Composer 2.11.4. 2 keeps its active patch: okhre composer update 2 switches to the newest.\n"
        );
    }

    #[test]
    fn update_names_both_versions_and_the_page() {
        let info = |current: &str, latest: Option<&str>| AppLatest {
            current: current.to_owned(),
            latest: latest.map(str::to_owned),
            url: latest.map(|v| format!("https://github.com/o/r/releases/tag/{v}")),
        };
        assert_eq!(
            app_latest(&info("0.9.0", Some("0.9.1"))),
            "Installed:  0.9.0\nNewest:     0.9.1, newer\nPage:       https://github.com/o/r/releases/tag/0.9.1\nDownload it from that page: Okhre does not update itself.\n"
        );
        assert!(
            app_latest(&info("0.9.1", Some("0.9.1"))).ends_with("Nothing newer is published.\n")
        );
        assert!(
            app_latest(&info("1.0.0", Some("0.9.1"))).ends_with("Nothing newer is published.\n")
        );
        assert_eq!(
            app_latest(&info("0.0.3", None)),
            "Installed:  0.0.3\nNewest:     no release is published yet\n"
        );
    }

    #[test]
    fn doctor_lines_group_ports_and_list_versions() {
        let held = |port: u16| serde_json::json!({"port": port, "service": "nginx", "pid": 3308});
        let checks = [
            DoctorCheck::new(Check::VcRuntime, CheckResult::Ok).with("php", vec!["7.2", "8.5"]),
            DoctorCheck::new(Check::PortHolders, CheckResult::Warning)
                .with("held", vec![held(80), held(443)]),
            DoctorCheck::new(Check::Defender, CheckResult::Info).with("root", r"D:\okhre-dev"),
        ];
        let text = doctor(&checks);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "ok       VC++ runtime    PHP 7.2 and 8.5 start.");
        assert!(
            lines[1].starts_with(
                "warning  Ports           80 and 443 (nginx) are held by the process with PID 3308."
            ),
            "{text}"
        );
        assert!(lines[2].starts_with("info     Defender"), "{text}");
        assert!(
            lines[2].ends_with(r"-ExclusionPath 'D:\okhre-dev'"),
            "{text}"
        );
    }

    #[test]
    fn another_php_stays_first_and_one_window_can_use_okhres() {
        let info = ShimInfo {
            on: true,
            first: true,
            ready: true,
            folder: r"D:\okhre-dev\bin\shim".to_owned(),
            shadowed: vec![okhre_proto::Shadow {
                name: "php".to_owned(),
                path: r"C:\xampp\php\php.exe".to_owned(),
            }],
            ..ShimInfo::default()
        };
        let text = shim_info(&info);
        assert!(
            text.contains(r"find C:\xampp\php\php.exe first, and Okhre does not change that"),
            "{text}"
        );
        assert!(
            text.ends_with("\n  $env:Path = 'D:\\okhre-dev\\bin\\shim;' + $env:Path\n"),
            "{text}"
        );
        // Not first: `okhre shim on` can still move it ahead.
        let later = shim_info(&ShimInfo {
            first: false,
            ..info
        });
        assert!(later.contains("`okhre shim on` puts it first"), "{later}");
        assert!(!later.contains("does not change that"), "{later}");
    }

    #[test]
    fn connection_details_line_up_and_name_an_empty_password() {
        let text = connection(&okhre_core::connection::redis(15379));
        assert_eq!(
            text,
            "Host      127.0.0.1\nPort      15379\nPassword  (none)\nURL       redis://127.0.0.1:15379\n"
        );
    }

    #[test]
    fn config_errors_say_where() {
        let error = ErrorBody::new(ErrorCode::ConfigInvalid)
            .with("file", "app.toml")
            .with("reason", "unknown_key")
            .with("key", "nginx.port")
            .with("line", 3);
        assert_eq!(
            describe(&error),
            "app.toml, line 3: unknown key 'nginx.port'"
        );

        let error = ErrorBody::new(ErrorCode::ConfigInvalid)
            .with("file", "app.toml")
            .with("reason", "syntax")
            .with("line", 2)
            .with("detail", "invalid table header\n");
        assert_eq!(
            describe(&error),
            "app.toml, line 2: not valid TOML\ninvalid table header"
        );

        let error = ErrorBody::new(ErrorCode::ConfigInvalid)
            .with("file", "app.toml")
            .with("reason", "missing");
        assert_eq!(describe(&error), "app.toml does not exist");
    }

    fn status(service: &str, state: ServiceState, pid: Option<u32>) -> ServiceStatus {
        ServiceStatus {
            service: service.into(),
            group: None,
            state,
            pid,
            port: 15840,
            restarts: 1,
            since: "2026-11-30T00:00:00.000Z".into(),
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

    #[test]
    fn table_aligns_columns_and_shows_uptime_when_running() {
        let now = okhre_core::time::parse_rfc3339("2026-11-30T01:02:03Z").unwrap();
        let table = status_table(
            &[
                status("php84-1", ServiceState::Running, Some(4120)),
                status("nginx", ServiceState::Stopped, None),
            ],
            now,
        );
        assert_eq!(
            table,
            "SERVICE  STATE    PID   PORT   RESTARTS  UPTIME\n\
             php84-1  running  4120  15840  1         1h 02m\n\
             nginx    stopped  -     15840  1         -\n"
        );
    }

    #[test]
    fn project_errors_say_what_to_change() {
        let error = ErrorBody::new(ErrorCode::PathNotAllowed)
            .with("field", "path")
            .with("value", "D:/work/$shop")
            .with("reason", "characters");
        assert!(describe(&error).starts_with("path 'D:/work/$shop' contains a character nginx"));
        let error = ErrorBody::new(ErrorCode::DomainInUse)
            .with("domain", "shop.test")
            .with("project", "shop");
        assert_eq!(
            describe(&error),
            "shop.test already belongs to the project shop"
        );
        let error = ErrorBody::new(ErrorCode::ConfigInvalid)
            .with("file", "app.toml")
            .with("reason", "key_removed")
            .with("key", "site")
            .with("line", 4);
        assert!(describe(&error).starts_with("app.toml, line 4: [[site]] is no longer used"));
    }

    #[test]
    fn a_stopped_pool_names_the_projects_that_need_it() {
        let mut member = status("php84-1", ServiceState::Stopped, None);
        member.used_by = vec!["blog".into(), "shop".into()];
        let table = status_table(&[member], SystemTime::now());
        assert!(table.ends_with("php84-1 is stopped but these projects need it: blog, shop\n"));
    }

    #[test]
    fn slot_errors_name_the_version() {
        let error = ErrorBody::new(ErrorCode::SlotInUse)
            .with("tool", "php")
            .with("slot", "8.4")
            .with("projects", vec!["blog", "shop"]);
        assert_eq!(
            describe(&error),
            "PHP 8.4 is used by these projects: blog, shop"
        );
        let error = ErrorBody::new(ErrorCode::DownloadFailed)
            .with("url", "https://downloads.php.net/x.zip")
            .with("status", 404);
        assert_eq!(
            describe(&error),
            "cannot download https://downloads.php.net/x.zip (HTTP 404)"
        );
        let error = ErrorBody::new(ErrorCode::InvalidParams)
            .with("reason", "invalid_version")
            .with("version", "latest");
        assert_eq!(
            describe(&error),
            "'latest' is not a version: give one like 8.4 or 8.4.29"
        );
    }

    #[test]
    fn status_names_what_keeps_nginx_from_its_port_or_from_running() {
        let now = okhre_core::time::parse_rfc3339("2026-11-30T01:02:03Z").unwrap();
        let mut nginx = status("nginx", ServiceState::Running, Some(77));
        nginx.port = 15080;
        nginx.warnings = vec![
            Warning::new(WarningCode::PortInUse)
                .with("port", 80)
                .with("pid", 4120)
                .with("process", "httpd.exe"),
        ];
        let table = status_table(&[nginx], now);
        assert!(
            table.ends_with(
                "warning: nginx: port 80 is held by httpd.exe (PID 4120), so a fallback port is used\n"
            ),
            "{table}"
        );

        let mut missing = status("nginx", ServiceState::Stopped, None);
        missing.error = Some(ErrorBody::new(ErrorCode::BinaryNotFound).with("tool", "nginx"));
        let table = status_table(&[missing], now);
        assert!(
            table.ends_with("nginx: nginx is not installed: okhre nginx install\n"),
            "{table}"
        );
    }

    #[test]
    fn nginx_branches_are_stable_or_mainline() {
        assert_eq!(nginx_branch("1.30"), "stable");
        assert_eq!(nginx_branch("1.31"), "mainline");
    }

    #[test]
    fn progress_shows_a_share_when_the_size_is_known() {
        assert_eq!(
            progress_line(Tool::Php, "8.4.29", 12_300_000, Some(31_000_000)),
            "Downloading PHP 8.4.29: 12.3 of 31.0 MB (39%)"
        );
        assert_eq!(
            progress_line(Tool::Php, "8.4.29", 500_000, None),
            "Downloading PHP 8.4.29: 0.5 MB"
        );
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(format_duration(Duration::from_secs(12)), "12s");
        assert_eq!(format_duration(Duration::from_secs(249)), "4m 09s");
        assert_eq!(format_duration(Duration::from_secs(7500)), "2h 05m");
    }

    #[test]
    fn every_code_has_a_sentence_with_its_params() {
        let error = ErrorBody::new(ErrorCode::ServiceNotFound).with("name", "php99");
        assert_eq!(describe(&error), "no service or group named 'php99'");
        let error = ErrorBody::new(ErrorCode::PortUnavailable)
            .with("service", "nginx")
            .with("tried", vec![80, 15080]);
        assert_eq!(describe(&error), "no free port for nginx (tried 80, 15080)");
        assert_eq!(
            error_code_name(ErrorCode::ServiceNotFound),
            "service_not_found"
        );
    }

    #[test]
    fn xdebug_says_what_happened_and_how_to_trigger_it() {
        let mut result = XdebugSet {
            slot: "8.4".into(),
            enabled: true,
            version: Some("3.5.3".into()),
            downloaded: true,
            running: true,
        };
        let text = xdebug_set(&result);
        assert!(
            text.starts_with("Downloaded Xdebug 3.5.3 for PHP 8.4"),
            "{text}"
        );
        assert!(text.contains("Xdebug 3.5.3 is on for PHP 8.4: its php-cgi processes restart"));
        assert!(text.contains("XDEBUG_TRIGGER"));
        result.enabled = false;
        result.downloaded = false;
        result.running = false;
        assert_eq!(
            xdebug_set(&result),
            "Xdebug is off for PHP 8.4: it applies when the version next starts.\n"
        );
        let error = ErrorBody::new(ErrorCode::ChecksumUnavailable)
            .with("tool", "xdebug")
            .with("version", "3.5.3");
        assert!(describe(&error).ends_with("add --unverified to download it anyway"));
        let error = ErrorBody::new(ErrorCode::XdebugNotAvailable)
            .with("slot", "7.4")
            .with("compiler", "vc15");
        assert_eq!(
            describe(&error),
            "php.net has no Xdebug built for PHP 7.4 (NTS, x64, vc15)"
        );
    }

    #[test]
    fn mysql_errors_say_what_to_do() {
        let error = ErrorBody::new(ErrorCode::DownloadRefused)
            .with("url", "https://dev.mysql.com/get/x.zip")
            .with(
                "page",
                "https://dev.mysql.com/downloads/mysql/8.4.html?os=3",
            );
        let text = describe(&error);
        assert!(
            text.contains("https://dev.mysql.com/downloads/mysql/8.4.html?os=3"),
            "{text}"
        );
        assert!(text.contains("okhre mysql install --file"), "{text}");
        let error = ErrorBody::new(ErrorCode::DiskFull)
            .with("needed", 2_500_000_000u64)
            .with("free", 1_000_000_000u64);
        assert_eq!(
            describe(&error),
            "not enough free space to copy the data before the update: 2500.0 MB needed, 1000.0 MB free. Nothing was changed"
        );
        let error = ErrorBody::new(ErrorCode::SignatureUnavailable)
            .with("tool", "mysql")
            .with("version", "8.0.30")
            .with("reason", "other_key");
        assert_eq!(
            describe(&error),
            "MySQL 8.0.30 cannot be checked: it is signed with a key Okhre does not know; add --unverified to install it anyway"
        );
        let error = ErrorBody::new(ErrorCode::DbNameInvalid)
            .with("name", "Shop")
            .with("reason", "characters");
        assert_eq!(
            describe(&error),
            "'Shop' cannot be a database name: use a-z, 0-9 and _"
        );
    }

    #[test]
    fn log_lines_show_their_time_on_the_local_clock() {
        let shown = log_line("2026-12-06T12:09:00.684Z tick 12:09:00");
        let (date, rest) = shown.split_once(' ').expect("a date");
        let (time, text) = rest.split_once(' ').expect("a time");
        assert_eq!((date.len(), time.len()), (10, 8));
        assert!(date.starts_with("2026-12-0"));
        assert_eq!(text, "tick 12:09:00");
        assert_eq!(log_line("no time here"), "no time here");
        assert_eq!(now_stamp().len(), 19);
    }

    #[test]
    fn schedules_list_with_their_last_run() {
        let schedules = [
            ScheduleRecord {
                cron: "* * * * *".into(),
                cmd: "php artisan schedule:run".into(),
            },
            ScheduleRecord {
                cron: "30 2 * * 0".into(),
                cmd: "php artisan backup:run".into(),
            },
        ];
        let running = ScheduleStatus {
            last_run: Some("not a time".into()),
            last_exit_code: None,
            running: true,
        };
        let rows = [
            (&schedules[0], running, false),
            (&schedules[1], ScheduleStatus::default(), true),
        ];
        let text = schedule_list("shop", &rows);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("N  FROM    CRON"), "{text}");
        assert!(
            lines[1].starts_with(
                "1  own     * * * * *   not a time  running  php artisan schedule:run"
            ),
            "{text}"
        );
        assert!(
            lines[2]
                .starts_with("2  shared  30 2 * * 0  -           -        php artisan backup:run"),
            "{text}"
        );
        assert!(schedule_list("shop", &[]).starts_with("shop has no schedule."));

        let error = ErrorBody::new(ErrorCode::ScheduleNotFound)
            .with("project", "shop")
            .with("index", 2);
        assert_eq!(describe(&error), "shop has no schedule 3");
    }
}
