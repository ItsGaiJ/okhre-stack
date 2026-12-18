// SPDX-License-Identifier: GPL-3.0-or-later

//! `okhre php …`, `okhre nginx …`, `okhre mysql …` and `okhre rescan`.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use okhre_proto::client::ClientError;
use okhre_proto::{
    Call, Event, NginxUse, PhpSetPool, PhpXdebug, SlotInstall, SlotParams, Subscribe, Tool,
    ToolParams, Topic,
};
use serde_json::Value;

use crate::{Failure, client, output, parse, print_json};

#[derive(Debug, Subcommand)]
pub enum SlotCommand {
    /// Show the installed versions
    List {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Show the versions the publisher offers
    Available {
        /// List every patch, not only the newest of each version
        #[arg(long)]
        all: bool,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Download and install a version: 8.4 or 1.30 (its newest patch), an
    /// exact 8.4.29, or none for the newest stable
    Install {
        #[arg(conflicts_with = "file")]
        version: Option<String>,
        /// Install a zip downloaded from the publisher instead
        #[arg(long, value_name = "ZIP")]
        file: Option<PathBuf>,
        /// Accept a build Okhre cannot check (no checksum or signature)
        #[arg(long)]
        unverified: bool,
        /// Print the agent's raw result as JSON, without a progress line
        #[arg(long)]
        json: bool,
    },
    /// Install the newest patch of a version and switch to it
    Update {
        slot: String,
        /// Accept a build Okhre cannot check (no checksum or signature)
        #[arg(long)]
        unverified: bool,
        /// Print the agent's raw result as JSON, without a progress line
        #[arg(long)]
        json: bool,
    },
    /// Switch back to the patch that was active before the last update
    Rollback {
        slot: String,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Uninstall a version; downloaded builds are deleted
    Remove {
        slot: String,
        /// Also delete the data folder (MySQL, Redis, Mailpit, RustFS), after
        /// typing its name
        #[arg(long)]
        delete_data: bool,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum PhpCommand {
    #[command(flatten)]
    Slot(SlotCommand),
    /// Set a version's php-cgi processes: okhre php set 8.4 --min 2 --max 4
    Set {
        slot: String,
        /// Processes always running while the version runs (1-9)
        #[arg(long)]
        min: Option<u8>,
        /// Processes at most; more start while all are busy (1-9)
        #[arg(long)]
        max: Option<u8>,
        /// Seconds before an extra idle process stops
        #[arg(long, value_name = "SECONDS")]
        idle: Option<u32>,
        /// Keep the version running even when no project uses it
        #[arg(long, conflicts_with = "no_run")]
        run: bool,
        /// Run the version only while a project uses it
        #[arg(long)]
        no_run: bool,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// The version `php` runs in a terminal outside any project (`okhre shim
    /// on`): okhre php default 8.4; without a version, shows it
    Default {
        #[arg(conflicts_with = "clear")]
        slot: Option<String>,
        /// Remove the default: the newest installed version is used
        #[arg(long)]
        clear: bool,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Turn Xdebug on or off for a version: okhre php xdebug 8.4 on
    Xdebug {
        slot: String,
        #[arg(value_enum)]
        switch: Switch,
        /// Download Xdebug the first time: php.net publishes no checksum for it
        #[arg(long)]
        unverified: bool,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum Switch {
    On,
    Off,
}

pub async fn run_php(command: PhpCommand) -> Result<ExitCode, Failure> {
    match command {
        PhpCommand::Slot(command) => run(Tool::Php, command).await,
        PhpCommand::Set {
            slot,
            min,
            max,
            idle,
            run,
            no_run,
            json,
        } => {
            let call = Call::PhpSetPool(PhpSetPool {
                slot: slot.clone(),
                min,
                max,
                idle,
                run: (run || no_run).then_some(run),
            });
            let value = client::connect().await?.call(call).await?;
            show(json, value, |value| {
                Ok(output::pool_set(&slot, &parse(value)?))
            })?;
            Ok(ExitCode::SUCCESS)
        }
        PhpCommand::Default { slot, clear, json } => {
            crate::shim::php_default(slot, clear, json).await
        }
        PhpCommand::Xdebug {
            slot,
            switch,
            unverified,
            json,
        } => {
            let call = Call::PhpXdebug(PhpXdebug {
                slot,
                enabled: matches!(switch, Switch::On),
                unverified,
            });
            let value = client::connect().await?.call(call).await?;
            show(json, value, |value| Ok(output::xdebug_set(&parse(value)?)))?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum NginxCommand {
    #[command(flatten)]
    Slot(SlotCommand),
    /// Serve every project with an installed version: 1.30
    Use {
        slot: String,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
}

pub async fn run_nginx(command: NginxCommand) -> Result<ExitCode, Failure> {
    match command {
        NginxCommand::Slot(command) => run(Tool::Nginx, command).await,
        NginxCommand::Use { slot, json } => {
            let call = Call::NginxUse(NginxUse { slot });
            let value = client::connect().await?.call(call).await?;
            show(json, value, |value| {
                Ok(output::nginx_selected(&parse(value)?))
            })?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

pub async fn run(tool: Tool, command: SlotCommand) -> Result<ExitCode, Failure> {
    let slot_params = |slot, unverified| SlotParams {
        tool,
        slot,
        unverified,
        delete_data: false,
    };
    match command {
        SlotCommand::List { json } => {
            let call = Call::SlotList(ToolParams { tool });
            let value = client::connect().await?.call(call).await?;
            show(json, value, |value| {
                Ok(output::slot_list(tool, &parse(value)?))
            })?;
        }
        SlotCommand::Available { all, json } => {
            let call = Call::SlotAvailable(ToolParams { tool });
            let value = client::connect().await?.call(call).await?;
            show(json, value, |value| {
                Ok(output::available(&parse(value)?, all))
            })?;
        }
        SlotCommand::Install {
            version,
            file,
            unverified,
            json,
        } => {
            let file = match file {
                Some(file) => Some(absolute(&file)?),
                None => None,
            };
            let call = Call::SlotInstall(SlotInstall {
                tool,
                version,
                file,
                unverified,
            });
            let value = with_progress(call, json).await?;
            show(json, value, |value| Ok(output::installed(&parse(value)?)))?;
        }
        SlotCommand::Update {
            slot,
            unverified,
            json,
        } => {
            let call = Call::SlotUpdate(slot_params(slot, unverified));
            let value = with_progress(call, json).await?;
            show(json, value, |value| Ok(output::updated(&parse(value)?)))?;
        }
        SlotCommand::Rollback { slot, json } => {
            let call = Call::SlotRollback(slot_params(slot, false));
            let value = client::connect().await?.call(call).await?;
            show(json, value, |value| Ok(output::rolled_back(&parse(value)?)))?;
        }
        SlotCommand::Remove {
            slot,
            delete_data,
            json,
        } => {
            if delete_data && !confirm_data_deletion(tool, &slot)? {
                return Ok(ExitCode::FAILURE);
            }
            let call = Call::SlotRemove(SlotParams {
                delete_data,
                ..slot_params(slot, false)
            });
            let value = client::connect().await?.call(call).await?;
            show(json, value, |value| Ok(output::removed(&parse(value)?)))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn absolute(file: &Path) -> Result<String, Failure> {
    std::path::absolute(file)
        .map(|path| path.display().to_string())
        .map_err(|err| Failure::Local(format!("{}: {err}", file.display())))
}

/// Asks for the data folder's name to be typed, as the GUI does.
fn confirm_data_deletion(tool: Tool, slot: &str) -> Result<bool, Failure> {
    let Some((folder, name)) = output::data_folder(tool, slot) else {
        return Err(Failure::Local(format!(
            "{} keeps no data folder; --delete-data is for MySQL, Redis, Mailpit and RustFS",
            output::tool_name(tool)
        )));
    };
    if tool == Tool::Mysql {
        eprint!(
            "This deletes {folder}, the copies updates left beside it, and everything in them. Type {name} to confirm: "
        );
    } else {
        eprint!("This deletes {folder} and everything in it. Type {name} to confirm: ");
    }
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|err| Failure::Local(err.to_string()))?;
    if line.trim() == name {
        return Ok(true);
    }
    eprintln!("Nothing was removed.");
    Ok(false)
}

pub async fn rescan(json: bool) -> Result<ExitCode, Failure> {
    let value = client::connect().await?.call(Call::SlotRescan).await?;
    show(json, value, |value| Ok(output::rescanned(&parse(value)?)))?;
    Ok(ExitCode::SUCCESS)
}

pub fn show(
    json: bool,
    value: Value,
    text: impl FnOnce(Value) -> Result<String, Failure>,
) -> Result<(), Failure> {
    if json {
        print_json(&value);
    } else {
        print!("{}", text(value)?);
    }
    Ok(())
}

/// Makes a call that may download, with a progress line on stderr when it
/// is a terminal.
async fn with_progress(call: Call, json: bool) -> Result<Value, Failure> {
    let mut client = client::connect().await?;
    if json || !std::io::stderr().is_terminal() {
        return Ok(client.call(call).await?);
    }
    client
        .call(Call::Subscribe(Subscribe {
            topics: vec![Topic::Slots],
        }))
        .await?;
    let caller = client.caller();
    let mut pending = tokio::spawn(async move { caller.call(call).await });
    let mut width = 0;
    let result: Result<Value, ClientError> = loop {
        tokio::select! {
            joined = &mut pending => {
                break joined.map_err(|err| Failure::Local(err.to_string()))?;
            }
            event = client.next_event() => match event {
                Some(Event::DownloadProgress { tool, version, received, total }) => {
                    let line = output::progress_line(tool, &version, received, total);
                    width = width.max(line.len());
                    eprint!("\r{line:<width$}");
                }
                Some(Event::BuildCheck { tool, version }) => {
                    let line = output::build_check_line(tool, &version);
                    width = width.max(line.len());
                    eprint!("\r{line:<width$}");
                }
                Some(Event::SavingData { tool, slot }) => {
                    let line = output::saving_data_line(tool, &slot);
                    width = width.max(line.len());
                    eprint!("\r{line:<width$}");
                }
                Some(_) => {}
                None => {
                    break (&mut pending)
                        .await
                        .map_err(|err| Failure::Local(err.to_string()))?;
                }
            }
        }
    };
    if width > 0 {
        eprintln!();
    }
    Ok(result?)
}
