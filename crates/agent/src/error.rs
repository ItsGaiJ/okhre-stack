// SPDX-License-Identifier: GPL-3.0-or-later

//! Errors with a protocol code. Anything else reaching a client becomes
//! `internal_error` with the error chain as its `detail` parameter.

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
    fn anything_else_is_internal() {
        let body = error_body(&anyhow::anyhow!("disk full"));
        assert_eq!(body.code, ErrorCode::InternalError);
        assert_eq!(body.params["detail"], "disk full");
    }
}
