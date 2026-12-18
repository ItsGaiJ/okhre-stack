// SPDX-License-Identifier: GPL-3.0-or-later

//! Errors with a protocol code. Anything else reaching a client becomes
//! `internal_error` with the error chain as its `detail` parameter.

use okhre_core::config::ConfigError;
use okhre_core::nginx::RenderError;
use okhre_core::project::ProjectError;
use okhre_core::provider::ProviderError;
use okhre_core::slots::{SlotError, Tool};
use okhre_core::version::Slot;
use okhre_proto::{ErrorBody, ErrorCode};

use crate::download::DownloadError;
use crate::extract::ExtractError;
use crate::nginx_config::NginxError;

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("service_not_found: {name}")]
    ServiceNotFound { name: String },
    #[error("service_already_running: {name}")]
    ServiceAlreadyRunning { name: String },
    #[error("port_unavailable: {service} (tried {tried:?})")]
    PortUnavailable { service: String, tried: Vec<u16> },
    #[error("binary_not_found: {path}")]
    BinaryNotFound { path: String },
    #[error("binary_not_found: no {tool} is installed")]
    ToolNotInstalled { tool: Tool },
    #[error("vc_runtime_missing: {path}")]
    VcRuntimeMissing { path: String },
    #[error("agent_already_running")]
    AgentAlreadyRunning,
    #[error("root_path_not_ascii: {path}")]
    RootPathNotAscii { path: String },
    #[error("config_invalid: {file}: {problem}")]
    ConfigInvalid { file: String, problem: ConfigError },
    #[error("invalid_params: {input} is not a version")]
    InvalidVersion { input: String },
    #[error("invalid_params: {reason}")]
    InvalidParams { reason: &'static str },
    #[error("slot_in_use: {tool} {slot} by {projects:?}")]
    SlotInUse {
        tool: Tool,
        slot: Slot,
        projects: Vec<String>,
    },
    #[error("slot_on_hold: {tool} {slot}")]
    SlotOnHold { tool: Tool, slot: Slot },
    #[error("version_not_found: {tool} {version}")]
    VersionNotFound { tool: Tool, version: String },
    #[error("checksum_unavailable: {tool} {version}")]
    ChecksumUnavailable { tool: Tool, version: String },
    #[error("binary_not_identified: {folder}: {detail}")]
    BinaryNotIdentified { folder: String, detail: String },
    #[error("{file}: {error}")]
    Project { file: String, error: ProjectError },
    #[error("project_not_found: {id}")]
    ProjectNotFound { id: String },
    #[error("project_exists: {id}")]
    ProjectExists { id: String },
    /// A project whose file did not load: its error, as `project.list` shows it.
    #[error("project {id} is invalid: {:?}", error.code)]
    ProjectInvalid { id: String, error: ErrorBody },
    #[error("schedule_not_found: {project} {index}")]
    ScheduleNotFound { project: String, index: usize },
    #[error("schedule_running: {project} {index}")]
    ScheduleRunning { project: String, index: usize },
    #[error("commands_changed: {project}")]
    CommandsChanged { project: String },
    #[error("file_exists: {path}")]
    FileExists { path: String },
    #[error("mkcert_not_found: searched {searched:?}")]
    MkcertNotFound { searched: Vec<String> },
    #[error("ca_in_use: {projects:?}")]
    CaInUse { projects: Vec<String> },
    #[error("slot_update_rolled_back: {tool} {slot} {from} -> {to}: {service} did not run")]
    SlotUpdateRolledBack {
        tool: Tool,
        slot: Slot,
        from: String,
        to: String,
        service: String,
    },
    #[error("port_in_use: {port} held by {process:?} (pid {pid:?})")]
    PortInUse {
        port: u16,
        pid: Option<u32>,
        process: Option<String>,
    },
    #[error("file_not_recognized: {file}")]
    FileNotRecognized { tool: Tool, file: String },
    #[error("service_not_installed: {tool} {slot:?}")]
    ServiceNotInstalled { tool: Tool, slot: Option<Slot> },
    #[error("signature_invalid: {tool} {version}: {detail}")]
    SignatureInvalid {
        tool: Tool,
        version: String,
        detail: String,
    },
    #[error("signature_unavailable: {tool} {version}: {reason}")]
    SignatureUnavailable {
        tool: Tool,
        version: String,
        reason: &'static str,
    },
    #[error("download_refused: {url}")]
    DownloadRefused { url: String, page: String },
    #[error("disk_full: {needed} bytes needed, {free} free")]
    DiskFull { needed: u64, free: u64 },
    #[error("db_exists: {name}")]
    DbExists { name: String },
    #[error("db_not_found: {name}")]
    DbNotFound { name: String },
    #[error("db_name_invalid: {name}: {reason}")]
    DbNameInvalid { name: String, reason: &'static str },
    #[error("xdebug_not_available: PHP {slot} {compiler:?}")]
    XdebugNotAvailable {
        slot: Slot,
        compiler: Option<String>,
    },
    /// `checksum_unavailable` with `tool` `xdebug`: Xdebug is not a slot tool.
    #[error("checksum_unavailable: xdebug {version}")]
    XdebugUnverified { version: String },
}

impl AgentError {
    pub fn body(&self) -> ErrorBody {
        match self {
            AgentError::ServiceNotFound { name } => {
                ErrorBody::new(ErrorCode::ServiceNotFound).with("name", name.as_str())
            }
            AgentError::ServiceAlreadyRunning { name } => {
                ErrorBody::new(ErrorCode::ServiceAlreadyRunning).with("name", name.as_str())
            }
            AgentError::PortUnavailable { service, tried } => {
                ErrorBody::new(ErrorCode::PortUnavailable)
                    .with("service", service.as_str())
                    .with("tried", tried.clone())
            }
            AgentError::BinaryNotFound { path } => {
                ErrorBody::new(ErrorCode::BinaryNotFound).with("path", path.as_str())
            }
            AgentError::ToolNotInstalled { tool } => {
                ErrorBody::new(ErrorCode::BinaryNotFound).with("tool", tool.name())
            }
            AgentError::VcRuntimeMissing { path } => {
                ErrorBody::new(ErrorCode::VcRuntimeMissing).with("path", path.as_str())
            }
            AgentError::AgentAlreadyRunning => ErrorBody::new(ErrorCode::AgentAlreadyRunning),
            AgentError::RootPathNotAscii { path } => {
                ErrorBody::new(ErrorCode::RootPathNotAscii).with("path", path.as_str())
            }
            AgentError::ConfigInvalid { file, problem } => config_body(file, problem),
            AgentError::Project { file, error } => match error {
                ProjectError::Config(problem) => config_body(file, problem),
                ProjectError::PathNotAllowed {
                    field,
                    value,
                    reason,
                } => ErrorBody::new(ErrorCode::PathNotAllowed)
                    .with("field", *field)
                    .with("value", value.as_str())
                    .with("reason", reason.code()),
                ProjectError::DomainInvalid { domain } => {
                    ErrorBody::new(ErrorCode::DomainInvalid).with("domain", domain.as_str())
                }
                ProjectError::DomainInUse { domain, project } => {
                    ErrorBody::new(ErrorCode::DomainInUse)
                        .with("domain", domain.as_str())
                        .with("project", project.as_str())
                }
                ProjectError::ProcessCmdEmpty { name } => {
                    ErrorBody::new(ErrorCode::ProcessCmdEmpty).with("name", name.as_str())
                }
            },
            AgentError::ProjectNotFound { id } => {
                ErrorBody::new(ErrorCode::ProjectNotFound).with("id", id.as_str())
            }
            AgentError::ProjectExists { id } => {
                ErrorBody::new(ErrorCode::ProjectExists).with("id", id.as_str())
            }
            AgentError::MkcertNotFound { searched } => {
                ErrorBody::new(ErrorCode::MkcertNotFound).with("searched", searched.clone())
            }
            AgentError::CaInUse { projects } => {
                ErrorBody::new(ErrorCode::CaInUse).with("projects", projects.clone())
            }
            AgentError::ProjectInvalid { error, .. } => error.clone(),
            AgentError::ScheduleNotFound { project, index } => {
                ErrorBody::new(ErrorCode::ScheduleNotFound)
                    .with("project", project.as_str())
                    .with("index", *index)
            }
            AgentError::ScheduleRunning { project, index } => {
                ErrorBody::new(ErrorCode::ScheduleRunning)
                    .with("project", project.as_str())
                    .with("index", *index)
            }
            AgentError::CommandsChanged { project } => {
                ErrorBody::new(ErrorCode::CommandsChanged).with("project", project.as_str())
            }
            AgentError::FileExists { path } => {
                ErrorBody::new(ErrorCode::FileExists).with("path", path.as_str())
            }
            AgentError::InvalidParams { reason } => {
                ErrorBody::new(ErrorCode::InvalidParams).with("reason", *reason)
            }
            AgentError::InvalidVersion { input } => ErrorBody::new(ErrorCode::InvalidParams)
                .with("reason", "invalid_version")
                .with("version", input.as_str()),
            AgentError::SlotInUse {
                tool,
                slot,
                projects,
            } => ErrorBody::new(ErrorCode::SlotInUse)
                .with("tool", tool.name())
                .with("slot", slot.to_string())
                .with("projects", projects.clone()),
            AgentError::SlotOnHold { tool, slot } => ErrorBody::new(ErrorCode::SlotOnHold)
                .with("tool", tool.name())
                .with("slot", slot.to_string()),
            AgentError::VersionNotFound { tool, version } => {
                ErrorBody::new(ErrorCode::VersionNotFound)
                    .with("tool", tool.name())
                    .with("version", version.as_str())
            }
            AgentError::ChecksumUnavailable { tool, version } => {
                ErrorBody::new(ErrorCode::ChecksumUnavailable)
                    .with("tool", tool.name())
                    .with("version", version.as_str())
            }
            AgentError::BinaryNotIdentified { folder, detail } => {
                ErrorBody::new(ErrorCode::BinaryNotIdentified)
                    .with("folder", folder.as_str())
                    .with("detail", detail.as_str())
            }
            AgentError::SlotUpdateRolledBack {
                tool,
                slot,
                from,
                to,
                service,
            } => ErrorBody::new(ErrorCode::SlotUpdateRolledBack)
                .with("tool", tool.name())
                .with("slot", slot.to_string())
                .with("from", from.as_str())
                .with("to", to.as_str())
                .with("service", service.as_str()),
            AgentError::PortInUse { port, pid, process } => {
                let mut body = ErrorBody::new(ErrorCode::PortInUse).with("port", *port);
                if let Some(pid) = pid {
                    body = body.with("pid", *pid);
                }
                if let Some(process) = process {
                    body = body.with("process", process.as_str());
                }
                body
            }
            AgentError::FileNotRecognized { tool, file } => {
                ErrorBody::new(ErrorCode::FileNotRecognized)
                    .with("tool", tool.name())
                    .with("file", file.as_str())
            }
            AgentError::ServiceNotInstalled { tool, slot } => {
                let body = ErrorBody::new(ErrorCode::ServiceNotInstalled).with("tool", tool.name());
                match slot {
                    Some(slot) => body.with("slot", slot.to_string()),
                    None => body,
                }
            }
            AgentError::SignatureInvalid { tool, version, .. } => {
                ErrorBody::new(ErrorCode::SignatureInvalid)
                    .with("tool", tool.name())
                    .with("version", version.as_str())
            }
            AgentError::SignatureUnavailable {
                tool,
                version,
                reason,
            } => ErrorBody::new(ErrorCode::SignatureUnavailable)
                .with("tool", tool.name())
                .with("version", version.as_str())
                .with("reason", *reason),
            AgentError::DownloadRefused { url, page } => ErrorBody::new(ErrorCode::DownloadRefused)
                .with("url", url.as_str())
                .with("page", page.as_str()),
            AgentError::DiskFull { needed, free } => ErrorBody::new(ErrorCode::DiskFull)
                .with("needed", *needed)
                .with("free", *free),
            AgentError::DbExists { name } => {
                ErrorBody::new(ErrorCode::DbExists).with("name", name.as_str())
            }
            AgentError::DbNotFound { name } => {
                ErrorBody::new(ErrorCode::DbNotFound).with("name", name.as_str())
            }
            AgentError::DbNameInvalid { name, reason } => ErrorBody::new(ErrorCode::DbNameInvalid)
                .with("name", name.as_str())
                .with("reason", *reason),
            AgentError::XdebugNotAvailable { slot, compiler } => {
                let body =
                    ErrorBody::new(ErrorCode::XdebugNotAvailable).with("slot", slot.to_string());
                match compiler {
                    Some(compiler) => body.with("compiler", compiler.as_str()),
                    None => body,
                }
            }
            AgentError::XdebugUnverified { version } => {
                ErrorBody::new(ErrorCode::ChecksumUnavailable)
                    .with("tool", "xdebug")
                    .with("version", version.as_str())
            }
        }
    }
}

fn config_body(file: &str, problem: &ConfigError) -> ErrorBody {
    let mut body = ErrorBody::new(ErrorCode::ConfigInvalid)
        .with("file", file)
        .with("reason", problem.reason.code());
    if let Some(key) = &problem.key {
        body = body.with("key", key.as_str());
    }
    if let Some(line) = problem.line {
        body = body.with("line", line);
    }
    if let Some(detail) = &problem.parser_message {
        body = body.with("detail", detail.as_str());
    }
    body
}

fn slot_body(err: &SlotError) -> ErrorBody {
    match err {
        SlotError::VersionAlreadyInstalled { key, version } => {
            ErrorBody::new(ErrorCode::VersionAlreadyInstalled)
                .with("tool", key.tool.name())
                .with("version", version.to_string())
        }
        SlotError::SlotNotFound { key } => ErrorBody::new(ErrorCode::SlotNotFound)
            .with("tool", key.tool.name())
            .with("slot", key.slot.to_string()),
        SlotError::VersionNotFound { key, version } => ErrorBody::new(ErrorCode::VersionNotFound)
            .with("tool", key.tool.name())
            .with("version", version.to_string()),
        SlotError::NoPreviousVersion { key } => ErrorBody::new(ErrorCode::NoPreviousVersion)
            .with("tool", key.tool.name())
            .with("slot", key.slot.to_string()),
    }
}

fn provider_body(err: &ProviderError) -> ErrorBody {
    match err {
        ProviderError::IndexInvalid { url, detail } => ErrorBody::new(ErrorCode::IndexInvalid)
            .with("url", url.as_str())
            .with("detail", detail.as_str()),
        ProviderError::ChecksumMismatch { file } => {
            ErrorBody::new(ErrorCode::ChecksumMismatch).with("file", file.as_str())
        }
        ProviderError::NotIdentified { detail } => {
            ErrorBody::new(ErrorCode::BinaryNotIdentified).with("detail", detail.as_str())
        }
        ProviderError::Unsupported { reason } => {
            ErrorBody::new(ErrorCode::PhpBuildUnsupported).with("reason", *reason)
        }
    }
}

/// None for a local I/O failure, which stays an `internal_error`.
fn download_body(err: &DownloadError) -> Option<ErrorBody> {
    let failed = |url: &str| ErrorBody::new(ErrorCode::DownloadFailed).with("url", url);
    Some(match err {
        DownloadError::HostNotAllowed { url } => failed(url).with("reason", "host_not_allowed"),
        DownloadError::Status { url, status } => failed(url).with("status", *status),
        DownloadError::Network { url, detail } => failed(url).with("detail", detail.as_str()),
        DownloadError::Stalled { url } => failed(url).with("reason", "stalled"),
        DownloadError::ChecksumMismatch {
            file,
            expected,
            actual,
        } => ErrorBody::new(ErrorCode::ChecksumMismatch)
            .with("file", file.as_str())
            .with("expected", expected.as_str())
            .with("actual", actual.as_str()),
        DownloadError::Io { .. } => return None,
    })
}

pub fn error_body(err: &anyhow::Error) -> ErrorBody {
    for cause in err.chain() {
        if let Some(err) = cause.downcast_ref::<AgentError>() {
            return err.body();
        }
        if let Some(NginxError::ConfigInvalid { output }) = cause.downcast_ref::<NginxError>() {
            return ErrorBody::new(ErrorCode::NginxConfigInvalid).with("output", output.as_str());
        }
        // A user preset that does not render is as broken as a bad snippet.
        if let Some(err) = cause.downcast_ref::<RenderError>() {
            return ErrorBody::new(ErrorCode::NginxConfigInvalid)
                .with("template", err.template.as_str())
                .with("output", err.detail());
        }
        if let Some(err) = cause.downcast_ref::<SlotError>() {
            return slot_body(err);
        }
        if let Some(err) = cause.downcast_ref::<ProviderError>() {
            return provider_body(err);
        }
        if let Some(body) = cause
            .downcast_ref::<DownloadError>()
            .and_then(download_body)
        {
            return body;
        }
        if let Some(ExtractError::AlreadyThere { path }) = cause.downcast_ref::<ExtractError>() {
            return ErrorBody::new(ErrorCode::VersionAlreadyInstalled).with("path", path.as_str());
        }
    }
    ErrorBody::new(ErrorCode::InternalError).with("detail", format!("{err:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn coded_errors_keep_their_code_through_context() {
        let err = Err::<(), _>(AgentError::ServiceNotFound {
            name: "php99".into(),
        })
        .context("while starting")
        .unwrap_err();
        let body = error_body(&err);
        assert_eq!(body.code, ErrorCode::ServiceNotFound);
        assert_eq!(body.params["name"], "php99");
    }

    #[test]
    fn nginx_test_output_is_passed_on() {
        let err = anyhow::Error::new(NginxError::ConfigInvalid {
            output: "nginx: [emerg] unknown directive".into(),
        });
        let body = error_body(&err);
        assert_eq!(body.code, ErrorCode::NginxConfigInvalid);
        assert_eq!(body.params["output"], "nginx: [emerg] unknown directive");
    }

    #[test]
    fn config_problems_carry_where_they_are() {
        let problem = okhre_core::config::AppConfig::parse(
            "[nginx]
slot = \"1.30\"
port = 1
",
        )
        .unwrap_err();
        let err = anyhow::Error::new(AgentError::ConfigInvalid {
            file: "etc/app.toml".into(),
            problem,
        });
        let body = error_body(&err);
        assert_eq!(body.code, ErrorCode::ConfigInvalid);
        assert_eq!(body.params["file"], "etc/app.toml");
        assert_eq!(body.params["reason"], "unknown_key");
        assert_eq!(body.params["key"], "nginx.port");
        assert_eq!(body.params["line"], 3);
        assert!(body.params.contains_key("detail"));

        let missing = error_body(&anyhow::Error::new(AgentError::ConfigInvalid {
            file: "etc/app.toml".into(),
            problem: ConfigError::missing(),
        }));
        assert_eq!(missing.params["reason"], "missing");
        assert!(!missing.params.contains_key("key"));
    }

    #[test]
    fn slot_and_download_errors_keep_their_code() {
        let key = "php 8.4".parse().unwrap();
        let body = error_body(&anyhow::Error::new(SlotError::NoPreviousVersion { key }));
        assert_eq!(body.code, ErrorCode::NoPreviousVersion);
        assert_eq!(body.params["slot"], "8.4");

        let body = error_body(&anyhow::Error::new(DownloadError::Status {
            url: "https://downloads.php.net/x.zip".into(),
            status: 404,
        }));
        assert_eq!(body.code, ErrorCode::DownloadFailed);
        assert_eq!(body.params["status"], 404);

        let body = error_body(&anyhow::Error::new(ProviderError::Unsupported {
            reason: "thread_safe",
        }));
        assert_eq!(body.code, ErrorCode::PhpBuildUnsupported);
        assert_eq!(body.params["reason"], "thread_safe");

        let io = DownloadError::Io {
            path: "downloads".into(),
            source: std::io::Error::other("disk full"),
        };
        assert_eq!(
            error_body(&anyhow::Error::new(io)).code,
            ErrorCode::InternalError
        );
    }

    #[test]
    fn anything_else_is_internal() {
        let body = error_body(&anyhow::anyhow!("disk full"));
        assert_eq!(body.code, ErrorCode::InternalError);
        assert_eq!(body.params["detail"], "disk full");
    }
}
