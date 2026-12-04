// SPDX-License-Identifier: GPL-3.0-or-later

//! `ochre redis | mailpit | rustfs …` and `ochre service on | off`.

use std::process::ExitCode;

use clap::Subcommand;
use ochre_core::dotenv;
use ochre_proto::{Call, ServiceSetRun, ServiceStatus, Tool};

use crate::slots::{self, SlotCommand};
use crate::{Failure, client, output, parse};

#[derive(Debug, Subcommand)]
pub enum ToolCommand {
    #[command(flatten)]
    Slot(SlotCommand),
    /// Print the lines a Laravel project's .env needs for it
    Env {
        /// Redis only: the version, when more than one is installed
        slot: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ServiceCommand {
    /// Keep a service running: it starts now and with the agent
    On {
        /// mysql-8.4, redis-8.12, mailpit, rustfs or php84; mysql or redis
        /// alone when one version is installed
        name: String,
    },
    /// Stop a service and keep it stopped
    Off { name: String },
}

pub async fn run(tool: Tool, command: ToolCommand) -> Result<ExitCode, Failure> {
    match command {
        ToolCommand::Slot(command) => slots::run(tool, command).await,
        ToolCommand::Env { slot } => {
            let status = service_status(tool, slot.as_deref()).await?;
            let lines = match tool {
                Tool::Redis => dotenv::redis(status.port),
                Tool::Mailpit => dotenv::mailpit(status.port),
                _ => dotenv::rustfs(status.port),
            };
            for line in lines {
                println!("{line}");
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

pub async fn switch(command: ServiceCommand) -> Result<ExitCode, Failure> {
    let (name, run) = match command {
        ServiceCommand::On { name } => (name, true),
        ServiceCommand::Off { name } => (name, false),
    };
    let (tool, slot) = service_target(&name).ok_or_else(|| {
        Failure::Local(format!(
            "{name} has no on/off switch: use mysql-8.4, redis-8.12, mailpit, rustfs or php84"
        ))
    })?;
    let call = Call::ServiceSetRun(ServiceSetRun { tool, slot, run });
    let status: ServiceStatus = parse(client::connect().await?.call(call).await?)?;
    print!("{}", output::run_switched(&status, run));
    Ok(ExitCode::SUCCESS)
}

/// `mysql-8.4` → MySQL 8.4; `redis` → the only Redis; `php84` → PHP 8.4.
fn service_target(name: &str) -> Option<(Tool, Option<String>)> {
    let tool = |text: &str| match text {
        "mysql" => Some(Tool::Mysql),
        "redis" => Some(Tool::Redis),
        "mailpit" => Some(Tool::Mailpit),
        "rustfs" => Some(Tool::Rustfs),
        _ => None,
    };
    if let Some(found) = tool(name) {
        return Some((found, None));
    }
    if let Some((text, slot)) = name.split_once('-') {
        let found = tool(text).filter(|t| matches!(t, Tool::Mysql | Tool::Redis))?;
        return Some((found, Some(slot.to_owned())));
    }
    let digits = name.strip_prefix("php")?;
    let mut chars = digits.chars();
    let major = chars.next().filter(char::is_ascii_digit)?;
    let minor = chars.as_str();
    (!minor.is_empty() && minor.bytes().all(|b| b.is_ascii_digit()))
        .then(|| (Tool::Php, Some(format!("{major}.{minor}"))))
}

/// The status row of the tool's service: `redis-<slot>`, the only Redis
/// installed, `mailpit` or `rustfs`.
async fn service_status(tool: Tool, slot: Option<&str>) -> Result<ServiceStatus, Failure> {
    let value = client::connect().await?.call(Call::StatusList).await?;
    let services: Vec<ServiceStatus> = parse(value)?;
    let name = output::tool_command(tool);
    let mut found: Vec<ServiceStatus> = services
        .into_iter()
        .filter(|status| match slot {
            Some(slot) => status.service == format!("{name}-{slot}"),
            None => status.service == name || status.service.starts_with(&format!("{name}-")),
        })
        .collect();
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(Failure::Local(format!(
            "{} is not installed: ochre {name} install",
            output::tool_name(tool)
        ))),
        _ => Err(Failure::Local(format!(
            "more than one {} is installed: ochre {name} env <version>",
            output::tool_name(tool)
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_names_give_their_tool_and_slot() {
        let target = |name| service_target(name);
        assert_eq!(target("mysql-8.4"), Some((Tool::Mysql, Some("8.4".into()))));
        assert_eq!(
            target("redis-8.12"),
            Some((Tool::Redis, Some("8.12".into())))
        );
        assert_eq!(target("redis"), Some((Tool::Redis, None)));
        assert_eq!(target("mailpit"), Some((Tool::Mailpit, None)));
        assert_eq!(target("rustfs"), Some((Tool::Rustfs, None)));
        assert_eq!(target("php84"), Some((Tool::Php, Some("8.4".into()))));
        assert_eq!(target("php810"), Some((Tool::Php, Some("8.10".into()))));
        for none in [
            "nginx",
            "mailpit-1.34",
            "php8",
            "phpxy",
            "postgres-16",
            "php84-1",
        ] {
            assert_eq!(target(none), None, "{none}");
        }
    }
}
