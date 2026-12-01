// SPDX-License-Identifier: GPL-3.0-or-later

//! Errors with a protocol code. Anything else reaching a client becomes
//! `internal_error` with the error chain as its `detail` parameter.

use ochre_core::config::ConfigError;
use ochre_proto::{ErrorBody, ErrorCode};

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
        }
    }
}

pub fn error_body(err: &anyhow::Error) -> ErrorBody {
    for cause in err.chain() {
        if let Some(err) = cause.downcast_ref::<AgentError>() {
            return err.body();
        }
        if let Some(NginxError::ConfigInvalid { output }) = cause.downcast_ref::<NginxError>() {
            return ErrorBody::new(ErrorCode::NginxConfigInvalid).with("output", output.as_str());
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
    fn anything_else_is_internal() {
        let body = error_body(&anyhow::anyhow!("disk full"));
        assert_eq!(body.code, ErrorCode::InternalError);
        assert_eq!(body.params["detail"], "disk full");
    }
}
