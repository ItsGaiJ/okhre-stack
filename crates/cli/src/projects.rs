// SPDX-License-Identifier: GPL-3.0-or-later

//! `ochre project …`.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Subcommand;
use ochre_proto::{
    Call, PathParams, ProjectId, ProjectInfo, ProjectRecord, SlotList, Tool, ToolParams,
};
use serde_json::Value;

use crate::{Failure, client, output, parse, print_json};

/// Presets that run no PHP.
const WITHOUT_PHP: [&str; 2] = ["static", "proxy"];

#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    /// Add a folder as a project; the preset, PHP version and domain are
    /// guessed from the folder unless given
    Add {
        path: PathBuf,
        /// The project's id and file name (default: from the folder name)
        #[arg(long)]
        id: Option<String>,
        /// The name shown in the GUI (default: the folder name)
        #[arg(long)]
        name: Option<String>,
        /// laravel, symfony, wordpress, php, static, proxy, custom or a preset in etc/templates
        #[arg(long)]
        preset: Option<String>,
        /// The PHP version, such as 8.4 (default: the highest installed)
        #[arg(long)]
        php: Option<String>,
        /// A domain; repeat for more (default: <id>.test)
        #[arg(long = "domain", value_name = "DOMAIN")]
        domains: Vec<String>,
        /// The port to forward to, for the proxy preset
        #[arg(long)]
        proxy_port: Option<u16>,
        /// No HTTPS for this project
        #[arg(long)]
        no_tls: bool,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Show every project
    List {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Show one project
    Show {
        id: String,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Serve a project again
    Enable { id: String },
    /// Stop serving a project; its PHP version stops when no other project needs it
    Disable { id: String },
    /// Forget a project; its folder, snippets and ejected config stay on disk
    Remove { id: String },
    /// Write the project's nginx config to etc/projects/<id>.nginx.conf and use that file from now on
    Eject { id: String },
    /// Go back to the preset's nginx config
    Uneject { id: String },
    /// Open the project in the default browser
    Open { id: String },
}

pub async fn run(command: ProjectCommand) -> Result<ExitCode, Failure> {
    match command {
        ProjectCommand::Add {
            path,
            id,
            name,
            preset,
            php,
            domains,
            proxy_port,
            no_tls,
            json,
        } => {
            let path = std::path::absolute(&path).unwrap_or(path);
            let client = client::connect().await?;
            let call = Call::ProjectSuggest(PathParams {
                path: path.to_string_lossy().into_owned(),
            });
            let mut record: ProjectRecord = parse(client.call(call).await?)?;
            if let Some(id) = id {
                if domains.is_empty() {
                    record.domains = vec![format!("{id}.test")];
                }
                record.id = id;
            }
            if let Some(name) = name {
                record.name = Some(name);
            }
            if let Some(preset) = preset
                && Some(&preset) != Some(&record.preset)
            {
                record.docroot = None;
                if WITHOUT_PHP.contains(&preset.as_str()) {
                    record.php = None;
                } else if record.php.is_none() && php.is_none() {
                    let call = Call::SlotList(ToolParams { tool: Tool::Php });
                    let list: SlotList = parse(client.call(call).await?)?;
                    record.php = list
                        .slots
                        .iter()
                        .filter(|slot| slot.active.is_some())
                        .map(|slot| slot.slot.clone())
                        .max_by(|a, b| version_order(a).cmp(&version_order(b)));
                }
                record.preset = preset;
            }
            if php.is_some() {
                record.php = php;
            }
            if !domains.is_empty() {
                record.domains = domains;
            }
            if proxy_port.is_some() {
                record.proxy_port = proxy_port;
            }
            if no_tls {
                record.tls = false;
            }
            let value = client.call(Call::ProjectAdd(record)).await?;
            if json {
                print_json(&value);
            } else {
                let info: ProjectInfo = parse(value)?;
                print!("{}", output::project_added(&info));
            }
            Ok(ExitCode::SUCCESS)
        }
        ProjectCommand::List { json } => {
            let value = client::connect().await?.call(Call::ProjectList).await?;
            if json {
                print_json(&value);
            } else {
                let projects: Vec<ProjectInfo> = parse(value)?;
                print!("{}", output::project_list(&projects));
            }
            Ok(ExitCode::SUCCESS)
        }
        ProjectCommand::Show { id, json } => {
            let info = find(&id).await?;
            if json {
                print_json(&serde_json::to_value(&info).unwrap_or(Value::Null));
            } else {
                print!("{}", output::project_details(&info));
            }
            Ok(ExitCode::SUCCESS)
        }
        ProjectCommand::Enable { id } => {
            let info = change(Call::ProjectEnable(ProjectId { id })).await?;
            println!("Enabled {}.", info.id);
            print!("{}", output::project_urls(&info));
            Ok(ExitCode::SUCCESS)
        }
        ProjectCommand::Disable { id } => {
            let info = change(Call::ProjectDisable(ProjectId { id })).await?;
            println!("Disabled {}.", info.id);
            Ok(ExitCode::SUCCESS)
        }
        ProjectCommand::Remove { id } => {
            client::connect()
                .await?
                .call(Call::ProjectRemove(ProjectId { id: id.clone() }))
                .await?;
            println!("Removed {id}; its folder is untouched.");
            Ok(ExitCode::SUCCESS)
        }
        ProjectCommand::Eject { id } => {
            let info = change(Call::ProjectEject(ProjectId { id })).await?;
            println!(
                "Ejected {0}: nginx now uses etc\\projects\\{0}.nginx.conf as it is.",
                info.id
            );
            Ok(ExitCode::SUCCESS)
        }
        ProjectCommand::Uneject { id } => {
            let info = change(Call::ProjectUneject(ProjectId { id })).await?;
            println!("{} uses its preset again.", info.id);
            Ok(ExitCode::SUCCESS)
        }
        ProjectCommand::Open { id } => {
            let info = find(&id).await?;
            let Some(url) = info.urls.first() else {
                return Err(Failure::Local(format!(
                    "{id} is not served: enable it with ochre project enable {id}"
                )));
            };
            // Agent URLs only: http:// with a validated domain or localhost.
            if !url.starts_with("http://") {
                return Err(Failure::Local(format!("not a web address: {url}")));
            }
            std::process::Command::new("explorer.exe")
                .arg(url)
                .spawn()
                .map_err(|err| Failure::Local(format!("cannot open {url}: {err}")))?;
            println!("Opening {url}");
            Ok(ExitCode::SUCCESS)
        }
    }
}

async fn change(call: Call) -> Result<ProjectInfo, Failure> {
    parse(client::connect().await?.call(call).await?)
}

async fn find(id: &str) -> Result<ProjectInfo, Failure> {
    let value = client::connect().await?.call(Call::ProjectList).await?;
    let projects: Vec<ProjectInfo> = parse(value)?;
    projects
        .into_iter()
        .find(|info| info.id == id)
        .ok_or_else(|| {
            Failure::Agent(
                ochre_proto::ErrorBody::new(ochre_proto::ErrorCode::ProjectNotFound).with("id", id),
            )
        })
}

/// `8.10` sorts after `8.9`.
fn version_order(slot: &str) -> (u32, u32) {
    let (major, minor) = slot.split_once('.').unwrap_or((slot, "0"));
    (major.parse().unwrap_or(0), minor.parse().unwrap_or(0))
}
