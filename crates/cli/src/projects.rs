// SPDX-License-Identifier: GPL-3.0-or-later

//! `ochre project …`.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use ochre_proto::{
    Call, InitResult, PathParams, ProcessRecord, ProjectApprove, ProjectId, ProjectInfo,
    ProjectInit, ProjectUpdate, RestartPolicy, ScheduleRecord, ScheduleRun, ScheduleStatus,
    ServiceStatus, SharedInfo, SlotList, Suggestion, Tool, ToolParams,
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
    /// Let the commands in the project folder's .ochre.toml run, as they are now
    Approve { id: String },
    /// Open the project in the default browser
    Open { id: String },
    /// A project's processes: a queue worker, `npm run dev`…
    #[command(subcommand)]
    Process(ProcessCommand),
    /// A project's schedules: commands run at set times, like cron
    #[command(subcommand)]
    Schedule(ScheduleCommand),
}

#[derive(Debug, Subcommand)]
pub enum ScheduleCommand {
    /// Add a schedule: ochre project schedule add shop "* * * * *" --cmd "php artisan schedule:run"
    Add {
        project: String,
        /// Five fields in local time: minute, hour, day of month, month, day
        /// of week (0 or 7 is Sunday), with *, lists, ranges and steps
        cron: String,
        /// The command line, run by cmd.exe in the project folder
        #[arg(long)]
        cmd: String,
    },
    /// Remove a schedule by its number in `schedule list`
    Remove { project: String, n: usize },
    /// Show a project's schedules and their last run
    List {
        project: String,
        /// Print the schedules and their status as JSON
        #[arg(long)]
        json: bool,
    },
    /// Run a schedule now, due or not; its output goes to the log <project>/schedule
    Run { project: String, n: usize },
}

#[derive(Debug, Subcommand)]
pub enum ProcessCommand {
    /// Add a process to a project; it runs as the service <project>/<name>
    Add {
        project: String,
        /// Letters, digits, - and _
        name: String,
        /// The command line, run by cmd.exe in the project folder
        #[arg(long)]
        cmd: String,
        /// Start and stop it with the project
        #[arg(long)]
        autostart: bool,
        /// What an exit leads to
        #[arg(long, value_enum, default_value_t = RestartArg::OnFailure)]
        restart: RestartArg,
        /// A folder of the project to run it in, such as frontend
        #[arg(long)]
        cwd: Option<String>,
        /// An environment variable, NAME=VALUE; repeat for more
        #[arg(long = "env", value_name = "NAME=VALUE", value_parser = env_pair)]
        env: Vec<(String, String)>,
    },
    /// Stop a process and remove it from the project
    Remove { project: String, name: String },
    /// Show a project's processes and their state
    List {
        project: String,
        /// Print the processes as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum RestartArg {
    /// After any exit; after a failure, with a pause
    Always,
    /// After a non-zero exit, with a pause
    OnFailure,
    /// Never: it stays stopped
    Never,
}

impl From<RestartArg> for RestartPolicy {
    fn from(arg: RestartArg) -> Self {
        match arg {
            RestartArg::Always => RestartPolicy::Always,
            RestartArg::OnFailure => RestartPolicy::OnFailure,
            RestartArg::Never => RestartPolicy::Never,
        }
    }
}

fn env_pair(text: &str) -> Result<(String, String), String> {
    match text.split_once('=') {
        Some((name, value)) if !name.is_empty() => Ok((name.to_owned(), value.to_owned())),
        _ => Err("use NAME=VALUE".to_owned()),
    }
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
            let suggestion: Suggestion = parse(client.call(call).await?)?;
            let mut record = suggestion.project;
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
            if !json {
                print!("{}", output::needs(&suggestion.needs));
            }
            let value = client.call(Call::ProjectAdd(record)).await?;
            if json {
                print_json(&value);
            } else {
                let info: ProjectInfo = parse(value)?;
                print!("{}", output::project_added(&info));
                if let Some(shared) = &info.shared {
                    print!("{}", output::shared_waiting(&info.id, shared));
                }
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
        ProjectCommand::Approve { id } => {
            let info = find(&id).await?;
            let shared = shared_of(&info)?;
            if let Some(error) = &shared.error {
                return Err(Failure::Agent(error.clone()));
            }
            let Some(hash) = shared.hash.clone() else {
                println!("{} has no command to approve.", shared.path);
                return Ok(ExitCode::SUCCESS);
            };
            if shared.approved {
                println!("The commands of {} are approved already.", shared.path);
                return Ok(ExitCode::SUCCESS);
            }
            print!("{}", output::shared_commands(shared));
            change(Call::ProjectApprove(ProjectApprove { id, hash })).await?;
            println!("Approved. They run until {} changes them.", shared.path);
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
        ProjectCommand::Process(command) => process(command).await,
        ProjectCommand::Schedule(command) => schedule(command).await,
    }
}

/// `ochre init <project>`: writes the project's `.ochre.toml`, or only
/// prints it.
pub async fn init(id: String, force: bool, print: bool, json: bool) -> Result<ExitCode, Failure> {
    let call = Call::ProjectInit(ProjectInit {
        id,
        write: !print,
        force,
    });
    let value = client::connect().await?.call(call).await?;
    if json {
        print_json(&value);
        return Ok(ExitCode::SUCCESS);
    }
    let result: InitResult = parse(value)?;
    print!("{}", result.text);
    println!();
    for name in &result.left_out_env {
        println!("The env of {name} is left out: it never goes into .ochre.toml.");
    }
    if result.written {
        println!("Written to {}. Commit it with the project.", result.path);
    } else if result.exists {
        println!(
            "{} is already there; --force replaces it with the above.",
            result.path
        );
    } else {
        println!(
            "Not written: run it again without --print to write {}.",
            result.path
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn shared_of(info: &ProjectInfo) -> Result<&SharedInfo, Failure> {
    info.shared.as_ref().ok_or_else(|| {
        Failure::Local(format!(
            "{} has no .ochre.toml in its folder; `ochre init {0}` writes one",
            info.id
        ))
    })
}

/// The schedules a project runs: its own, then the approved shared ones it
/// does not have, numbered on from its own as the agent does.
struct Schedules {
    own: Vec<ScheduleRecord>,
    status: Vec<ScheduleStatus>,
    shared: Vec<(ScheduleRecord, ScheduleStatus)>,
}

impl Schedules {
    fn count(&self) -> usize {
        self.own.len() + self.shared.len()
    }

    fn get(&self, index: usize) -> Option<&ScheduleRecord> {
        self.own
            .get(index)
            .or_else(|| self.shared.get(index - self.own.len()).map(|(s, _)| s))
    }
}

async fn schedule(command: ScheduleCommand) -> Result<ExitCode, Failure> {
    match command {
        ScheduleCommand::Add { project, cron, cmd } => {
            let Schedules {
                own: mut schedules, ..
            } = schedules_of(&project).await?;
            schedules.push(ScheduleRecord { cron, cmd });
            let n = schedules.len();
            set_schedules(&project, schedules).await?;
            println!(
                "Added schedule {n} to {project}. Its runs go to: ochre logs {project}/schedule"
            );
            Ok(ExitCode::SUCCESS)
        }
        ScheduleCommand::Remove { project, n } => {
            let all = schedules_of(&project).await?;
            let index = schedule_index(&project, n, all.count())?;
            if index >= all.own.len() {
                return Err(Failure::Local(format!(
                    "schedule {n} comes from the project's .ochre.toml: change it there"
                )));
            }
            let mut schedules = all.own;
            let removed = schedules.remove(index);
            set_schedules(&project, schedules).await?;
            println!(
                "Removed schedule {n} of {project}: {} {}",
                removed.cron, removed.cmd
            );
            Ok(ExitCode::SUCCESS)
        }
        ScheduleCommand::List { project, json } => {
            let all = schedules_of(&project).await?;
            let own = all.own.iter().zip(
                all.status
                    .iter()
                    .cloned()
                    .chain(std::iter::repeat_with(Default::default)),
            );
            let rows: Vec<(&ScheduleRecord, ScheduleStatus, bool)> = own
                .map(|(schedule, status)| (schedule, status, false))
                .chain(
                    all.shared
                        .iter()
                        .map(|(schedule, status)| (schedule, status.clone(), true)),
                )
                .collect();
            if json {
                let rows: Vec<Value> = rows
                    .iter()
                    .map(|(schedule, status, shared)| {
                        let mut row = serde_json::to_value(schedule).unwrap_or(Value::Null);
                        if let (Value::Object(row), Ok(Value::Object(status))) =
                            (&mut row, serde_json::to_value(status))
                        {
                            row.extend(status);
                            if *shared {
                                row.insert("shared".to_owned(), Value::Bool(true));
                            }
                        }
                        row
                    })
                    .collect();
                print_json(&Value::Array(rows));
                return Ok(ExitCode::SUCCESS);
            }
            print!("{}", output::schedule_list(&project, &rows));
            Ok(ExitCode::SUCCESS)
        }
        ScheduleCommand::Run { project, n } => {
            let all = schedules_of(&project).await?;
            let index = schedule_index(&project, n, all.count())?;
            change(Call::ScheduleRun(ScheduleRun {
                project: project.clone(),
                index,
            }))
            .await?;
            println!(
                "Started schedule {n} of {project}: {}. Its output: ochre logs {project}/schedule",
                all.get(index).map(|s| s.cmd.as_str()).unwrap_or_default()
            );
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// The place in the list of the schedule numbered `n` from 1.
fn schedule_index(project: &str, n: usize, count: usize) -> Result<usize, Failure> {
    if (1..=count).contains(&n) {
        return Ok(n - 1);
    }
    Err(Failure::Local(match count {
        0 => format!("{project} has no schedule"),
        1 => format!("{project} has one schedule: use 1"),
        _ => format!("{project} has {count} schedules: use 1 to {count}"),
    }))
}

async fn schedules_of(id: &str) -> Result<Schedules, Failure> {
    let info = find(id).await?;
    let Some(project) = info.project else {
        return Err(info.error.map_or_else(
            || Failure::Local(format!("{id} cannot be read")),
            Failure::Agent,
        ));
    };
    let shared = match info.shared {
        Some(shared) if shared.approved && shared.error.is_none() => shared
            .schedules
            .into_iter()
            .zip(
                shared
                    .schedule_status
                    .into_iter()
                    .chain(std::iter::repeat_with(Default::default)),
            )
            .filter(|(schedule, _)| !project.schedules.contains(schedule))
            .fold(
                Vec::new(),
                |mut list: Vec<(ScheduleRecord, ScheduleStatus)>, row| {
                    if !list.iter().any(|(schedule, _)| *schedule == row.0) {
                        list.push(row);
                    }
                    list
                },
            ),
        _ => Vec::new(),
    };
    Ok(Schedules {
        own: project.schedules,
        status: info.schedules,
        shared,
    })
}

async fn set_schedules(id: &str, schedules: Vec<ScheduleRecord>) -> Result<ProjectInfo, Failure> {
    change(Call::ProjectUpdate(ProjectUpdate {
        id: id.to_owned(),
        schedules: Some(schedules),
        ..ProjectUpdate::default()
    }))
    .await
}

async fn process(command: ProcessCommand) -> Result<ExitCode, Failure> {
    match command {
        ProcessCommand::Add {
            project,
            name,
            cmd,
            autostart,
            restart,
            cwd,
            env,
        } => {
            let mut processes = processes_of(&project).await?;
            if processes.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
                return Err(Failure::Local(format!(
                    "{project} already has a process named {name}"
                )));
            }
            processes.push(ProcessRecord {
                name: name.clone(),
                cmd,
                autostart,
                restart: restart.into(),
                cwd,
                env: env.into_iter().collect(),
            });
            let info = set_processes(&project, processes).await?;
            let service = format!("{project}/{name}");
            let enabled = info.state == ochre_proto::ProjectState::Enabled;
            if autostart && enabled {
                println!("Added {service}; it runs now and starts with the project.");
            } else {
                println!("Added {service}. Start it with: ochre start {service}");
            }
            Ok(ExitCode::SUCCESS)
        }
        ProcessCommand::Remove { project, name } => {
            let info = find(&project).await?;
            let mut processes = processes_of(&project).await?;
            let before = processes.len();
            processes.retain(|p| p.name != name);
            let shared = info
                .shared
                .as_ref()
                .is_some_and(|shared| shared.processes.iter().any(|p| p.name == name));
            if processes.len() == before && shared {
                return Err(Failure::Local(format!(
                    "{project}/{name} comes from the project's .ochre.toml: change it there"
                )));
            }
            if processes.len() == before {
                return Err(Failure::Agent(
                    ochre_proto::ErrorBody::new(ochre_proto::ErrorCode::ServiceNotFound)
                        .with("name", format!("{project}/{name}")),
                ));
            }
            set_processes(&project, processes).await?;
            println!("Removed {project}/{name}; it is stopped.");
            Ok(ExitCode::SUCCESS)
        }
        ProcessCommand::List { project, json } => {
            let info = find(&project).await?;
            let processes = processes_of(&project).await?;
            if json {
                print_json(&serde_json::to_value(&processes).unwrap_or(Value::Null));
                return Ok(ExitCode::SUCCESS);
            }
            let value = client::connect().await?.call(Call::StatusList).await?;
            let status: Vec<ServiceStatus> = parse(value)?;
            print!(
                "{}",
                output::process_list(&project, &processes, info.shared.as_ref(), &status)
            );
            Ok(ExitCode::SUCCESS)
        }
    }
}

async fn processes_of(id: &str) -> Result<Vec<ProcessRecord>, Failure> {
    let info = find(id).await?;
    match info.project {
        Some(project) => Ok(project.processes),
        None => Err(info.error.map_or_else(
            || Failure::Local(format!("{id} cannot be read")),
            Failure::Agent,
        )),
    }
}

async fn set_processes(id: &str, processes: Vec<ProcessRecord>) -> Result<ProjectInfo, Failure> {
    change(Call::ProjectUpdate(ProjectUpdate {
        id: id.to_owned(),
        processes: Some(processes),
        ..ProjectUpdate::default()
    }))
    .await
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
