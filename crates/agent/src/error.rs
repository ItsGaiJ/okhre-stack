// SPDX-License-Identifier: GPL-3.0-or-later

//! Errors with a protocol code. Anything else reaching a client becomes
//! `internal_error` with the error chain as its `detail` parameter.

use ochre_core::config::ConfigError;
use ochre_core::provider::ProviderError;
use ochre_core::slots::{SlotError, Tool};
use ochre_core::version::Slot;
use ochre_proto::{ErrorBody, ErrorCode};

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
    #[error("vc_runtime_missing: {path}")]
    VcRuntimeMissing { path: String },
    #[error("agent_already_running")]
    AgentAlreadyRunning,
    #[error("config_invalid: {file}: {problem}")]
    ConfigInvalid { file: String, problem: ConfigError },
    /// nginx gets its provider in Task 3.
    #[error("invalid_params: {tool} slots are not supported yet")]
    ToolNotSupported { tool: Tool },
    #[error("invalid_params: {input} is not a version")]
    InvalidVersion { input: String },
    #[error("slot_in_use: {tool} {slot} by {sites:?}")]
    SlotInUse {
        tool: Tool,
        slot: Slot,
        sites: Vec<String>,
    },
    #[error("slot_on_hold: {tool} {slot}")]
    SlotOnHold { tool: Tool, slot: Slot },
    #[error("version_not_found: {tool} {version}")]
    VersionNotFound { tool: Tool, version: String },
    #[error("checksum_unavailable: {tool} {version}")]
    ChecksumUnavailable { tool: Tool, version: String },
    #[error("binary_not_identified: {folder}: {detail}")]
    BinaryNotIdentified { folder: String, detail: String },
    #[error("slot_update_rolled_back: {tool} {slot} {from} -> {to}: {service} did not run")]
    SlotUpdateRolledBack {
        tool: Tool,
        slot: Slot,
        from: String,
        to: String,
        service: String,
    },
}

impl AgentError {
    fn body(&self) -> ErrorBody {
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
            AgentError::VcRuntimeMissing { path } => {
                ErrorBody::new(ErrorCode::VcRuntimeMissing).with("path", path.as_str())
            }
            AgentError::AgentAlreadyRunning => ErrorBody::new(ErrorCode::AgentAlreadyRunning),
            AgentError::ConfigInvalid { file, problem } => {
                let mut body = ErrorBody::new(ErrorCode::ConfigInvalid)
                    .with("file", file.as_str())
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
            AgentError::ToolNotSupported { tool } => ErrorBody::new(ErrorCode::InvalidParams)
                .with("reason", "tool_not_supported")
                .with("tool", tool.name()),
            AgentError::InvalidVersion { input } => ErrorBody::new(ErrorCode::InvalidParams)
                .with("reason", "invalid_version")
                .with("version", input.as_str()),
            AgentError::SlotInUse { tool, slot, sites } => ErrorBody::new(ErrorCode::SlotInUse)
                .with("tool", tool.name())
                .with("slot", slot.to_string())
                .with("sites", sites.clone()),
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
        }
    }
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
        let problem = ochre_core::config::AppConfig::parse(
            "[nginx]
path = \"n\"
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
