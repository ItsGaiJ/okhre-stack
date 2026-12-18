// SPDX-License-Identifier: GPL-3.0-or-later

//! `okhre db …`: a MySQL slot's databases.

use std::os::windows::process::CommandExt;
use std::process::{ExitCode, Stdio};

use clap::{Subcommand, ValueEnum};
use okhre_core::connection;
use okhre_core::database::DbClient;
use okhre_platform::programs::{self, Base};
use okhre_proto::{Call, Databases, DbName, DbSlot};

use crate::{Failure, client, output, parse, print_json};

#[derive(Debug, Subcommand)]
pub enum DbCommand {
    /// Show the databases of a MySQL version
    List {
        /// The MySQL version, when more than one is installed: 8.4
        #[arg(long, value_name = "VERSION")]
        mysql: Option<String>,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Create a database: a-z, 0-9 and _, up to 64 characters
    Create {
        name: String,
        #[arg(long, value_name = "VERSION")]
        mysql: Option<String>,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Delete a database and its tables, after typing its name
    Drop {
        name: String,
        #[arg(long, value_name = "VERSION")]
        mysql: Option<String>,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Print how to connect to a database: host, port, user, URL...
    Env {
        name: String,
        #[arg(long, value_name = "VERSION")]
        mysql: Option<String>,
    },
    /// Open a database in HeidiSQL, DBeaver or TablePlus
    Open {
        name: String,
        #[arg(long, value_name = "VERSION")]
        mysql: Option<String>,
        /// The client to use (default: the first one installed)
        #[arg(long, value_enum)]
        with: Option<Client>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Client {
    Heidisql,
    Dbeaver,
    Tableplus,
}

impl From<Client> for DbClient {
    fn from(client: Client) -> Self {
        match client {
            Client::Heidisql => DbClient::HeidiSql,
            Client::Dbeaver => DbClient::Dbeaver,
            Client::Tableplus => DbClient::TablePlus,
        }
    }
}

pub async fn run(command: DbCommand) -> Result<ExitCode, Failure> {
    match command {
        DbCommand::List { mysql, json } => {
            let value = client::connect()
                .await?
                .call(Call::DbList(DbSlot { slot: mysql }))
                .await?;
            if json {
                print_json(&value);
            } else {
                print!("{}", output::databases(&parse(value)?));
            }
        }
        DbCommand::Create { name, mysql, json } => {
            let call = Call::DbCreate(DbName { slot: mysql, name });
            let value = client::connect().await?.call(call).await?;
            if json {
                print_json(&value);
            } else {
                print!("{}", output::db_created(&parse(value)?));
            }
        }
        DbCommand::Drop { name, mysql, json } => {
            eprint!(
                "This deletes the database {name} and every table in it. Type {name} to confirm: "
            );
            let mut line = String::new();
            std::io::stdin()
                .read_line(&mut line)
                .map_err(|err| Failure::Local(err.to_string()))?;
            if line.trim() != name {
                eprintln!("Nothing was deleted.");
                return Ok(ExitCode::FAILURE);
            }
            let call = Call::DbDrop(DbName { slot: mysql, name });
            let value = client::connect().await?.call(call).await?;
            if json {
                print_json(&value);
            } else {
                print!("{}", output::db_dropped(&parse(value)?));
            }
        }
        DbCommand::Env { name, mysql } => {
            let databases = existing(&name, mysql).await?;
            print!(
                "{}",
                output::connection(&connection::mysql(databases.port, &name))
            );
        }
        DbCommand::Open { name, mysql, with } => {
            let databases = existing(&name, mysql).await?;
            open(&name, databases.port, with.map(DbClient::from))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The slot's databases, which must hold `name`.
async fn existing(name: &str, mysql: Option<String>) -> Result<Databases, Failure> {
    let value = client::connect()
        .await?
        .call(Call::DbList(DbSlot { slot: mysql }))
        .await?;
    let databases: Databases = parse(value)?;
    if !databases.databases.iter().any(|db| db == name) {
        return Err(Failure::Local(format!(
            "MySQL {} has no database named {name}: okhre db create {name}",
            databases.slot
        )));
    }
    Ok(databases)
}

fn find(client: DbClient) -> Option<std::path::PathBuf> {
    let usual: Vec<(Base, &str)> = client
        .folders()
        .iter()
        .flat_map(|folder| [(Base::ProgramFiles, *folder), (Base::LocalAppData, *folder)])
        .collect();
    programs::find(client.exe(), &usual)
}

fn open(name: &str, port: u16, with: Option<DbClient>) -> Result<(), Failure> {
    let candidates = match with {
        Some(client) => vec![client],
        None => DbClient::ALL.to_vec(),
    };
    let Some((client, exe)) = candidates
        .into_iter()
        .find_map(|client| find(client).map(|exe| (client, exe)))
    else {
        return Err(Failure::Local(match with {
            Some(client) => format!("{} is not installed", client.name()),
            None => "none of HeidiSQL, DBeaver or TablePlus is installed".to_owned(),
        }));
    };
    let mut command = std::process::Command::new(&exe);
    for arg in client.args(port, name) {
        command.raw_arg(arg);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| Failure::Local(format!("cannot start {}: {err}", exe.display())))?;
    print!("{}", output::db_opened(client, name, port));
    Ok(())
}
