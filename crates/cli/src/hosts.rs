// SPDX-License-Identifier: GPL-3.0-or-later

//! `okhre hosts …`: the hosts file's okhre block. Writing it needs admin
//! rights, so this command starts `okhre-helper.exe` through the UAC prompt;
//! the agent never does.

use std::process::ExitCode;

use clap::Subcommand;
use okhre_core::hosts::exit;
use okhre_platform::PlatformError;
use okhre_proto::{Call, ErrorBody, ErrorCode, HostsStatus};

use crate::{Failure, client, output, parse, print_json};

const HELPER_EXE: &str = "okhre-helper.exe";

#[derive(Debug, Subcommand)]
pub enum HostsCommand {
    /// Compare the hosts file with the domains of the enabled projects
    Status {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Write the domains of the enabled projects to the hosts file (asks for admin rights)
    Sync,
    /// Remove Okhre's block from the hosts file (asks for admin rights)
    Clear,
}

pub async fn run(command: HostsCommand) -> Result<ExitCode, Failure> {
    match command {
        HostsCommand::Status { json } => {
            let value = client::connect().await?.call(Call::HostsStatus).await?;
            if json {
                print_json(&value);
            } else {
                let status: HostsStatus = parse(value)?;
                print!("{}", output::hosts_status(&status));
            }
            Ok(ExitCode::SUCCESS)
        }
        HostsCommand::Sync => {
            let status = status().await?;
            if status.in_sync {
                println!("The hosts file is up to date.");
                return Ok(ExitCode::SUCCESS);
            }
            if status.malformed {
                return Err(helper_failed(exit::BLOCK_MALFORMED));
            }
            println!("Windows will ask for admin rights to update the hosts file.");
            run_helper(&status.root, false)?;
            print!("{}", output::hosts_status(&self::status().await?));
            Ok(ExitCode::SUCCESS)
        }
        HostsCommand::Clear => {
            let status = status().await?;
            println!("Windows will ask for admin rights to update the hosts file.");
            run_helper(&status.root, true)?;
            println!("Okhre's block is gone from the hosts file.");
            Ok(ExitCode::SUCCESS)
        }
    }
}

async fn status() -> Result<HostsStatus, Failure> {
    parse(client::connect().await?.call(Call::HostsStatus).await?)
}

/// Runs the helper elevated from the folder of `okhre.exe` and waits for it.
fn run_helper(root: &str, clear: bool) -> Result<(), Failure> {
    let helper = std::env::current_exe()
        .map_err(|err| Failure::Local(format!("cannot locate okhre.exe: {err}")))?
        .with_file_name(HELPER_EXE);
    if !helper.is_file() {
        return Err(Failure::Local(format!(
            "{} is missing; it comes with okhre.exe",
            helper.display()
        )));
    }
    let root = root.replace('/', "\\");
    let mut args = vec!["hosts", "--root", root.as_str()];
    if clear {
        args.push("--clear");
    }
    match okhre_platform::launch::run_elevated(&helper, &args) {
        Ok(0) => Ok(()),
        Ok(code) if code == exit::FLUSH_FAILED as u32 => {
            eprintln!(
                "warning: {}",
                output::describe(&helper_body(exit::FLUSH_FAILED))
            );
            Ok(())
        }
        Ok(code) => Err(helper_failed(i32::try_from(code).unwrap_or(-1))),
        Err(PlatformError::Cancelled) => Err(Failure::Local(
            "cancelled: the hosts file is unchanged".to_owned(),
        )),
        Err(err) => Err(Failure::Local(format!("cannot start {HELPER_EXE}: {err}"))),
    }
}

pub(crate) fn helper_body(code: i32) -> ErrorBody {
    ErrorBody::new(ErrorCode::HelperFailed).with("code", code)
}

fn helper_failed(code: i32) -> Failure {
    Failure::Agent(helper_body(code))
}
