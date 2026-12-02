// SPDX-License-Identifier: GPL-3.0-or-later

//! `ochre php …` and `ochre rescan`.

use std::io::IsTerminal;
use std::process::ExitCode;

use clap::Subcommand;
use ochre_proto::client::ClientError;
use ochre_proto::{Call, Event, SlotInstall, SlotParams, Subscribe, Tool, ToolParams, Topic};
use serde_json::Value;

use crate::{Failure, client, output, parse, print_json};

#[derive(Debug, Subcommand)]
pub enum PhpCommand {
    /// Show the installed PHP versions
    List {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Show the PHP versions php.net offers
    Available {
        /// List every patch, not only the newest of each version
        #[arg(long)]
        all: bool,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Download and install PHP: 8.4 (its newest patch) or 8.4.29
    Install {
        version: String,
        /// Accept a build php.net publishes no checksum for
        #[arg(long)]
        unverified: bool,
        /// Print the agent's raw result as JSON, without a progress line
        #[arg(long)]
        json: bool,
    },
    /// Install the newest patch of a version and switch to it
    Update {
        slot: String,
        /// Accept a build php.net publishes no checksum for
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
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
}

fn slot_params(slot: String, unverified: bool) -> SlotParams {
    SlotParams {
        tool: Tool::Php,
        slot,
        unverified,
    }
}

pub async fn run(command: PhpCommand) -> Result<ExitCode, Failure> {
    match command {
        PhpCommand::List { json } => {
            let call = Call::SlotList(ToolParams { tool: Tool::Php });
            let value = client::connect().await?.call(call).await?;
            show(json, value, |value| Ok(output::slot_list(&parse(value)?)))?;
        }
        PhpCommand::Available { all, json } => {
            let call = Call::SlotAvailable(ToolParams { tool: Tool::Php });
            let value = client::connect().await?.call(call).await?;
            show(json, value, |value| {
                Ok(output::available(&parse(value)?, all))
            })?;
        }
        PhpCommand::Install {
            version,
            unverified,
            json,
        } => {
            let call = Call::SlotInstall(SlotInstall {
                tool: Tool::Php,
                version: Some(version),
                unverified,
            });
            let value = with_progress(call, json).await?;
            show(json, value, |value| Ok(output::installed(&parse(value)?)))?;
        }
        PhpCommand::Update {
            slot,
            unverified,
            json,
        } => {
            let call = Call::SlotUpdate(slot_params(slot, unverified));
            let value = with_progress(call, json).await?;
            show(json, value, |value| Ok(output::updated(&parse(value)?)))?;
        }
        PhpCommand::Rollback { slot, json } => {
            let call = Call::SlotRollback(slot_params(slot, false));
            let value = client::connect().await?.call(call).await?;
            show(json, value, |value| Ok(output::rolled_back(&parse(value)?)))?;
        }
        PhpCommand::Remove { slot, json } => {
            let call = Call::SlotRemove(slot_params(slot, false));
            let value = client::connect().await?.call(call).await?;
            show(json, value, |value| Ok(output::removed(&parse(value)?)))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub async fn rescan(json: bool) -> Result<ExitCode, Failure> {
    let value = client::connect().await?.call(Call::SlotRescan).await?;
    show(json, value, |value| Ok(output::rescanned(&parse(value)?)))?;
    Ok(ExitCode::SUCCESS)
}

fn show(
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
