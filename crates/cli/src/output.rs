// SPDX-License-Identifier: GPL-3.0-or-later

//! Everything the CLI prints for people. The agent sends codes; English lives here.

use std::time::{Duration, SystemTime};

use ochre_proto::{ErrorBody, ErrorCode, ServiceState, ServiceStatus};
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
        other => other,
    }
}

/// The one place an agent error code becomes a sentence.
pub fn describe(error: &ErrorBody) -> String {
    let param = |key: &str| param_text(&error.params, key);
    let has = |key: &str| error.params.contains_key(key);
    let tool = || tool_label(&param("tool")).to_owned();
    match error.code {
        ErrorCode::ProtocolMismatch => {
            "the agent speaks another protocol version; update ochre and the agent together"
                .to_owned()
        }
        ErrorCode::UnknownMethod => {
            format!("the agent does not know the method '{}'", param("method"))
        }
        ErrorCode::InvalidParams => match param("reason").as_str() {
            "tool_not_supported" => format!("{} versions cannot be managed yet", tool()),
            "invalid_version" => format!(
                "'{}' is not a version: give one like 8.4 or 8.4.29",
                param("version")
            ),
            _ => format!("the agent rejected the request: {}", param("detail")),
        },
        ErrorCode::ServiceNotFound => format!("no service or group named '{}'", param("name")),
        ErrorCode::ServiceAlreadyRunning => format!("{} is already running", param("name")),
        ErrorCode::PortUnavailable => format!(
            "no free port for {} (tried {})",
            param("service"),
            param("tried")
        ),
        ErrorCode::NginxConfigInvalid => format!(
            "nginx rejected the new configuration; the running one is unchanged.\n{}",
            param("output")
        ),
        ErrorCode::VcRuntimeMissing => format!(
            "{} cannot start: the Visual C++ runtime is missing",
            param("path")
        ),
        ErrorCode::BinaryNotFound => format!("{} does not exist", param("path")),
        ErrorCode::ConfigInvalid => config_problem(error, &param),
        ErrorCode::AgentAlreadyRunning => "the agent is already running".to_owned(),
        ErrorCode::SlotNotFound => format!("{} {} is not installed", tool(), param("slot")),
        ErrorCode::SlotInUse => format!(
            "{} {} is used by these sites: {}",
            tool(),
            param("slot"),
            param("sites")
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
                        " (Ochre only downloads from the publishers' own hosts)".to_owned()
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
        ErrorCode::ChecksumUnavailable => format!(
            "{} {} has no published checksum; add --unverified to install it anyway",
            tool(),
            param("version")
        ),
        ErrorCode::PhpBuildUnsupported => match param("reason").as_str() {
            "thread_safe" => {
                "this is a thread-safe PHP build; Ochre runs NTS builds only".to_owned()
            }
            "not_x64" => "this PHP build is not 64-bit; Ochre runs x64 builds only".to_owned(),
            other => format!("this PHP build cannot run under Ochre ({other})"),
        },
        ErrorCode::BinaryNotIdentified if has("folder") => format!(
            "{} does not hold a build Ochre recognises: {}",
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
        ErrorCode::InternalError => format!("the agent failed: {}", param("detail")),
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
        "key_removed" => format!(
            "'{key}' is no longer used, since Ochre installs PHP itself (ochre php install); remove it"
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
    ochre_core::time::parse_rfc3339(&status.since)
        .and_then(|since| now.duration_since(since).ok())
        .map_or_else(|| "-".to_owned(), format_duration)
}

pub fn status_table(services: &[ServiceStatus], now: SystemTime) -> String {
    let header = ["SERVICE", "STATE", "PID", "PORT", "RESTARTS", "UPTIME"].map(str::to_owned);
    let mut rows = vec![header];
    for status in services {
        rows.push([
            status.service.clone(),
            state_name(status.state).to_owned(),
            status
                .pid
                .map_or_else(|| "-".to_owned(), |pid| pid.to_string()),
            status.port.to_string(),
            status.restarts.to_string(),
            uptime(status, now),
        ]);
    }
    let mut widths = [0usize; 6];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.len());
        }
    }
    let mut out = String::new();
    for row in &rows {
        let cells: Vec<String> = row
            .iter()
            .zip(widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        out.push_str(cells.join("  ").trim_end());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
        }
    }

    #[test]
    fn table_aligns_columns_and_shows_uptime_when_running() {
        let now = ochre_core::time::parse_rfc3339("2026-11-30T01:02:03Z").unwrap();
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
    fn slot_errors_name_the_version() {
        let error = ErrorBody::new(ErrorCode::SlotInUse)
            .with("tool", "php")
            .with("slot", "8.4")
            .with("sites", vec!["blog", "shop"]);
        assert_eq!(
            describe(&error),
            "PHP 8.4 is used by these sites: blog, shop"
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
}
