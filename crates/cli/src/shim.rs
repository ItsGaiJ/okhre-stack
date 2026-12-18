// SPDX-License-Identifier: GPL-3.0-or-later

//! `okhre shim …`, `okhre php default` and `okhre which …`.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Subcommand;
use okhre_core::layout::agent_root;
use okhre_core::shim::{Root, ShimError};
use okhre_proto::client::ClientError;
use okhre_proto::{Call, PhpDefault, PhpSetDefault, ShimInfo, ShimSet};
use serde_json::json;

use crate::slots::show;
use crate::{Failure, client, output, parse, print_json};

#[derive(Debug, Subcommand)]
pub enum ShimCommand {
    /// Put <root>\bin\shim first in your Path: `php` and `composer` in new
    /// terminals follow each project's PHP version
    On {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Take <root>\bin\shim out of your Path; the rest of it stays as it was
    Off {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Say whether <root>\bin\shim is in your Path, and first
    Status {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
}

pub async fn run(command: ShimCommand) -> Result<ExitCode, Failure> {
    let (call, json) = match command {
        ShimCommand::On { json } => (Call::ShimSet(ShimSet { on: true }), json),
        ShimCommand::Off { json } => (Call::ShimSet(ShimSet { on: false }), json),
        ShimCommand::Status { json } => (Call::ShimStatus, json),
    };
    let value = client::connect().await?.call(call).await?;
    show(json, value, |value| Ok(output::shim_info(&parse(value)?)))?;
    Ok(ExitCode::SUCCESS)
}

/// `okhre php default [<slot>] [--clear]`: without either, shows it.
pub async fn php_default(
    slot: Option<String>,
    clear: bool,
    json: bool,
) -> Result<ExitCode, Failure> {
    let client = client::connect().await?;
    if slot.is_none() && !clear {
        let info: ShimInfo = parse(client.call(Call::ShimStatus).await?)?;
        let answer = PhpDefault {
            slot: info.php_default,
        };
        if json {
            print_json(&json!(answer));
        } else {
            print!("{}", output::php_default(&answer, false));
        }
        return Ok(ExitCode::SUCCESS);
    }
    let value = client
        .call(Call::PhpSetDefault(PhpSetDefault { slot }))
        .await?;
    show(json, value, |value| {
        Ok(output::php_default(&parse(value)?, true))
    })?;
    Ok(ExitCode::SUCCESS)
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum Program {
    Php,
    Composer,
}

/// `okhre which php | composer`: what the shim would run in the current
/// folder, and why. Reads the root's files, as the shim does; the agent
/// only says where the root is, and is not needed.
pub async fn which(program: Program, json: bool) -> Result<ExitCode, Failure> {
    let root = root().await?;
    let local = |err: ShimError| Failure::Local(err.to_string());
    let root = Root::load(&root).map_err(local)?;
    let folder = std::env::current_dir()
        .map_err(|err| Failure::Local(format!("cannot read the current folder: {err}")))?;
    let choice = root.choose_php(&folder).map_err(local)?;
    let php = root.php_run(choice.slot).map_err(local)?;
    let why = choice.reason.to_string();
    match program {
        Program::Php => {
            if json {
                print_json(&json!({
                    "slot": choice.slot.to_string(),
                    "version": php.version.to_string(),
                    "path": php.exe,
                    "reason": why,
                }));
            } else {
                println!("{} ({}), {why}", choice.slot, php.version);
                println!("{}", php.exe.display());
            }
        }
        Program::Composer => {
            let composer = root.composer_for(php.version).map_err(local)?;
            if json {
                print_json(&json!({
                    "slot": composer.slot.to_string(),
                    "version": composer.version.to_string(),
                    "path": composer.phar,
                    "php": {
                        "slot": choice.slot.to_string(),
                        "version": php.version.to_string(),
                        "reason": why,
                    },
                }));
            } else {
                println!(
                    "{} ({}) with PHP {} ({}), {why}",
                    composer.slot, composer.version, choice.slot, php.version
                );
                println!("{}", composer.phar.display());
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The running agent's root; without an agent, the one it would use.
async fn root() -> Result<PathBuf, Failure> {
    match client::connect().await {
        Ok(client) => {
            let info: ShimInfo = parse(client.call(Call::ShimStatus).await?)?;
            Ok(PathBuf::from(info.root))
        }
        Err(ClientError::NotRunning) => {
            let exe = std::env::current_exe()
                .map_err(|err| Failure::Local(format!("cannot locate okhre.exe: {err}")))?;
            let dir = exe.parent().unwrap_or(&exe).to_path_buf();
            agent_root(None, &dir).map_err(|err| Failure::Local(err.to_string()))
        }
        Err(err) => Err(err.into()),
    }
}
