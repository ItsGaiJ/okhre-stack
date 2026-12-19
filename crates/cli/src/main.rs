// SPDX-License-Identifier: GPL-3.0-or-later

//! `okhre`: a thin client. Each command sends one request to the agent and
//! prints the answer; only `agent run` / `agent start` launch a process.

mod client;
mod db;
mod hosts;
mod output;
mod projects;
mod services;
mod shim;
mod slots;
mod tls;
mod uninstall;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use clap::{Parser, Subcommand};
use okhre_core::layout::{Layout, agent_root, root_path_is_plain};
use okhre_proto::{
    AppLatest, Call, CheckResult, DEFAULT_TAIL_LINES, DoctorCheck, Event, LogLines, LogsTail,
    Restarted, ServiceStatus, Started, Stopped, Subscribe, Target, Topic,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use okhre_proto::client::{ClientError, StopError, stop_agent};

const AGENT_EXE: &str = "okhre-agent.exe";
const GUI_EXE: &str = "okhre-gui.exe";
const START_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Parser)]
#[command(name = "okhre", version, about = "Okhre Stack command-line client")]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run, start or stop the agent
    #[command(subcommand)]
    Agent(AgentCommand),
    /// Show every service
    Status {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Start a service
    Start { name: String },
    /// Stop a service
    Stop { name: String },
    /// Restart a service
    Restart { name: String },
    /// Re-read etc/app.toml and the project files and apply them
    Reload,
    /// Show the last lines of a service's log
    Logs {
        service: String,
        /// Number of lines
        #[arg(short = 'n', long, default_value_t = DEFAULT_TAIL_LINES)]
        lines: u32,
        /// Keep printing new lines until Ctrl+C
        #[arg(short, long)]
        follow: bool,
        /// Print JSON: the result, then one event per line with --follow
        #[arg(long)]
        json: bool,
    },
    /// Install, update and remove PHP versions; set their processes
    #[command(subcommand)]
    Php(slots::PhpCommand),
    /// Install, update and remove nginx versions; choose the one that runs
    #[command(subcommand)]
    Nginx(slots::NginxCommand),
    /// Install, update and remove MySQL versions
    #[command(subcommand)]
    Mysql(slots::SlotCommand),
    /// Create, list and drop the databases of a MySQL version
    #[command(subcommand)]
    Db(db::DbCommand),
    /// Install, update and remove Redis versions; show how to connect
    #[command(subcommand)]
    Redis(services::ToolCommand),
    /// Install, update and remove Mailpit; show how to connect
    #[command(subcommand)]
    Mailpit(services::ToolCommand),
    /// Install, update and remove RustFS; show how to connect
    #[command(subcommand)]
    Rustfs(services::ToolCommand),
    /// Install, update and remove Composer: 2 (every 2.x release) or 2.2 (LTS)
    #[command(subcommand)]
    Composer(slots::SlotCommand),
    /// Turn a service on or off: MySQL, Redis, Mailpit, RustFS or a PHP version
    #[command(subcommand)]
    Service(services::ServiceCommand),
    /// Add, show and change projects
    #[command(subcommand)]
    Project(projects::ProjectCommand),
    /// Put the projects' domains in the hosts file
    #[command(subcommand)]
    Hosts(hosts::HostsCommand),
    /// Trust or untrust Okhre's local CA for HTTPS
    #[command(subcommand)]
    Tls(tls::TlsCommand),
    /// Put Okhre's `php` and `composer` in your Path, so terminals follow each project
    #[command(subcommand)]
    Shim(shim::ShimCommand),
    /// Write the project's settings to .okhre.toml in its folder, to share them through its repository
    Init {
        project: String,
        /// Replace a .okhre.toml that is already there
        #[arg(long)]
        force: bool,
        /// Only print the file
        #[arg(long)]
        print: bool,
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Check what usually goes wrong: runtimes, ports, hosts file, CA, disk, shim
    Doctor {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Check whether a newer Okhre Stack is published, and where to get it
    Update {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Show which PHP or Composer `php` or `composer` runs in this folder, and why
    Which {
        #[arg(value_enum)]
        program: shim::Program,
        /// Print the result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Register the builds placed under bin/ by hand
    Rescan {
        /// Print the agent's raw result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Take back what Okhre put outside its folder: the shim in Path, Start with
    /// Windows, the hosts block, its CA, the window's settings; then stop the agent
    Uninstall {
        /// Do not ask first; Windows still asks for admin rights and to remove the CA
        #[arg(long)]
        yes: bool,
        /// Okhre root folder (default: the running agent's, else $OKHRE_ROOT, else
        /// okhre.exe's folder); a running agent of another folder keeps running
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Let only you, administrators and Windows itself change a folder and what
    /// it holds; the installer runs it on the folder it creates
    ProtectFolder { folder: PathBuf },
    /// Open the window, or bring the open one to the front
    Gui {
        #[command(subcommand)]
        command: Option<GuiCommand>,
    },
}

#[derive(Debug, Subcommand)]
enum GuiCommand {
    /// Delete the window's settings (%APPDATA%\Okhre Stack\gui.toml); it opens with the defaults
    Reset,
}

#[derive(Debug, Subcommand)]
enum AgentCommand {
    /// Run the agent in this console (foreground), logging to stdout
    Run {
        /// Okhre root folder (default: $OKHRE_ROOT, else the agent's folder)
        #[arg(long)]
        root: Option<PathBuf>,
        /// Log debug messages too
        #[arg(long, short)]
        verbose: bool,
    },
    /// Start the agent in the background and wait until it answers
    Start {
        /// Okhre root folder (default: $OKHRE_ROOT, else the agent's folder)
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Ask the agent to stop every service and exit
    Stop,
}

/// Exit codes: 0 success, 1 error from the agent, 2 agent unreachable, 3 usage.
enum Failure {
    Agent(okhre_proto::ErrorBody),
    NotRunning,
    /// The pipe is served by another user's process; exits with 2.
    NotOurs,
    /// A local problem (agent binary missing, broken pipe); exits with 1.
    Local(String),
}

impl From<ClientError> for Failure {
    fn from(err: ClientError) -> Self {
        match err {
            ClientError::NotRunning => Failure::NotRunning,
            ClientError::NotOurs => Failure::NotOurs,
            ClientError::Agent(error) => Failure::Agent(error),
            ClientError::Connection(text) => Failure::Local(text),
        }
    }
}

fn main() -> ExitCode {
    let args = match Args::try_parse() {
        Ok(args) => args,
        Err(err) => {
            let _ = err.print();
            return if err.use_stderr() {
                ExitCode::from(3)
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("error: cannot start the async runtime: {err}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(args.command)) {
        Ok(code) => code,
        Err(Failure::Agent(error)) => {
            eprintln!(
                "error: {} [{}]",
                output::describe(&error),
                output::error_code_name(error.code)
            );
            ExitCode::from(1)
        }
        Err(Failure::NotRunning) => {
            eprintln!("The Okhre agent is not running. Start it with: okhre agent start");
            ExitCode::from(2)
        }
        Err(Failure::NotOurs) => {
            eprintln!(
                "error: the agent's pipe is held by a process of another Windows user; \
                 okhre will not talk to it [pipe_owner_mismatch]"
            );
            ExitCode::from(2)
        }
        Err(Failure::Local(text)) => {
            eprintln!("error: {text}");
            ExitCode::from(1)
        }
    }
}

async fn run(command: Command) -> Result<ExitCode, Failure> {
    match command {
        Command::Agent(AgentCommand::Run { root, verbose }) => agent_run(root, verbose).await,
        Command::Agent(AgentCommand::Start { root }) => agent_start(root).await,
        Command::Agent(AgentCommand::Stop) => agent_stop().await,
        Command::Status { json } => {
            let value = client::connect().await?.call(Call::StatusList).await?;
            if json {
                print_json(&value);
            } else {
                let services: Vec<ServiceStatus> = parse(value)?;
                print!("{}", output::status_table(&services, SystemTime::now()));
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Start { name } => {
            let call = Call::ServiceStart(Target { name: name.clone() });
            let started: Started = parse(client::connect().await?.call(call).await?)?;
            print_names(
                "Started",
                &started.started,
                &format!("Nothing to start: {name} is already running."),
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Stop { name } => {
            let call = Call::ServiceStop(Target { name });
            let stopped: Stopped = parse(client::connect().await?.call(call).await?)?;
            print_names("Stopped", &stopped.stopped, "Nothing to stop.");
            Ok(ExitCode::SUCCESS)
        }
        Command::Restart { name } => {
            let call = Call::ServiceRestart(Target { name });
            let restarted: Restarted = parse(client::connect().await?.call(call).await?)?;
            print_names("Restarted", &restarted.restarted, "Nothing restarted.");
            Ok(ExitCode::SUCCESS)
        }
        Command::Reload => {
            client::connect().await?.call(Call::ConfigReload).await?;
            println!("Configuration reloaded.");
            Ok(ExitCode::SUCCESS)
        }
        Command::Logs {
            service,
            lines,
            follow,
            json,
        } => logs(service, lines, follow, json).await,
        Command::Php(command) => slots::run_php(command).await,
        Command::Nginx(command) => slots::run_nginx(command).await,
        Command::Mysql(command) => slots::run(okhre_proto::Tool::Mysql, command).await,
        Command::Db(command) => db::run(command).await,
        Command::Redis(command) => services::run(okhre_proto::Tool::Redis, command).await,
        Command::Mailpit(command) => services::run(okhre_proto::Tool::Mailpit, command).await,
        Command::Rustfs(command) => services::run(okhre_proto::Tool::Rustfs, command).await,
        Command::Composer(command) => slots::run(okhre_proto::Tool::Composer, command).await,
        Command::Shim(command) => shim::run(command).await,
        Command::Which { program, json } => shim::which(program, json).await,
        Command::Doctor { json } => doctor(json).await,
        Command::Update { json } => update(json).await,
        Command::Init {
            project,
            force,
            print,
            json,
        } => projects::init(project, force, print, json).await,
        Command::Service(command) => services::switch(command).await,
        Command::Project(command) => projects::run(command).await,
        Command::Hosts(command) => hosts::run(command).await,
        Command::Tls(command) => tls::run(command).await,
        Command::Rescan { json } => slots::rescan(json).await,
        Command::Uninstall { yes, root } => uninstall::run(yes, root).await,
        Command::ProtectFolder { folder } => protect_folder(&folder),
        Command::Gui { command: None } => gui_open(),
        Command::Gui {
            command: Some(GuiCommand::Reset),
        } => gui_reset(),
    }
}

/// One line per check; exit code 1 when any is a problem.
async fn doctor(json: bool) -> Result<ExitCode, Failure> {
    let value = client::connect().await?.call(Call::DoctorRun).await?;
    let checks: Vec<DoctorCheck> = parse(value.clone())?;
    if json {
        print_json(&value);
    } else {
        print!("{}", output::doctor(&checks));
    }
    let problem = checks
        .iter()
        .any(|check| check.result == CheckResult::Problem);
    Ok(if problem {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// Asks only when run: Okhre never checks for itself.
async fn update(json: bool) -> Result<ExitCode, Failure> {
    let value = client::connect().await?.call(Call::AppLatest).await?;
    let info: AppLatest = parse(value.clone())?;
    if json {
        print_json(&value);
    } else {
        print!("{}", output::app_latest(&info));
    }
    Ok(ExitCode::SUCCESS)
}

/// Works without the agent, and with the window closed or open: an open
/// window keeps what it shows and writes the file again only on a change.
fn gui_reset() -> Result<ExitCode, Failure> {
    let file = okhre_platform::gui_settings::file()
        .ok_or_else(|| Failure::Local("APPDATA is not set".to_owned()))?;
    let removed = okhre_platform::gui_settings::remove(&file)
        .map_err(|err| Failure::Local(format!("cannot remove {}: {err}", file.display())))?;
    if removed {
        println!("Removed {}.", file.display());
    } else {
        println!("No window settings to remove.");
    }
    Ok(ExitCode::SUCCESS)
}

fn protect_folder(folder: &Path) -> Result<ExitCode, Failure> {
    let folder = &std::path::absolute(folder).map_err(|err| Failure::Local(err.to_string()))?;
    if !folder.is_dir() {
        return Err(Failure::Local(format!(
            "{} is not a folder",
            folder.display()
        )));
    }
    okhre_platform::folder::make_private(folder).map_err(|err| {
        Failure::Local(format!(
            "cannot change who may use {}: {err}",
            folder.display()
        ))
    })?;
    println!(
        "Only you, administrators and Windows can use {} now.",
        folder.display()
    );
    Ok(ExitCode::SUCCESS)
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, Failure> {
    serde_json::from_value(value)
        .map_err(|err| Failure::Local(format!("unexpected answer from the agent: {err}")))
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_default()
    );
}

fn print_names(verb: &str, names: &[String], when_empty: &str) {
    if names.is_empty() {
        println!("{when_empty}");
    } else {
        println!("{verb}: {}", names.join(", "));
    }
}

async fn logs(service: String, lines: u32, follow: bool, json: bool) -> Result<ExitCode, Failure> {
    let mut client = client::connect().await?;
    if follow {
        // Subscribed before the tail is read, so no line falls in between; a
        // line written in that instant may show twice.
        client
            .call(Call::Subscribe(Subscribe {
                topics: vec![Topic::Logs],
            }))
            .await?;
    }
    let value = client
        .call(Call::LogsTail(LogsTail {
            service: service.clone(),
            lines,
        }))
        .await?;
    if json {
        print_json(&value);
    } else {
        let tail: LogLines = parse(value)?;
        for line in tail.lines {
            println!("{}", output::log_line(&line));
        }
    }
    if !follow {
        return Ok(ExitCode::SUCCESS);
    }
    loop {
        let event = tokio::select! {
            event = client.next_event() => event,
            _ = tokio::signal::ctrl_c() => return Ok(ExitCode::SUCCESS),
        };
        match event {
            None => return Err(Failure::NotRunning),
            Some(Event::LogLine {
                service: from,
                line,
            }) if from == service => {
                if json {
                    println!(
                        "{}",
                        Event::LogLine {
                            service: from,
                            line
                        }
                        .to_line()
                    );
                } else {
                    println!("{}", output::log_line(&line));
                }
            }
            Some(Event::LogWarning {
                service: from,
                warning,
            }) if from == service => {
                if json {
                    println!(
                        "{}",
                        Event::LogWarning {
                            service: from,
                            warning
                        }
                        .to_line()
                    );
                } else {
                    println!(
                        "{} [okhre] {}",
                        output::now_stamp(),
                        output::describe_warning(&warning)
                    );
                }
            }
            Some(Event::EventsDropped { count }) => {
                eprintln!(
                    "{} [okhre] {count} log events were skipped: this console reads too slowly",
                    output::now_stamp()
                );
            }
            Some(_) => {}
        }
    }
}

/// A window already open comes to the front instead; the GUI sees to that.
fn gui_open() -> Result<ExitCode, Failure> {
    let exe = sibling_exe(GUI_EXE)?;
    okhre_platform::launch::spawn_detached(&exe, &[])
        .map_err(|err| Failure::Local(format!("cannot start {}: {err}", exe.display())))?;
    Ok(ExitCode::SUCCESS)
}

fn agent_exe() -> Result<PathBuf, Failure> {
    sibling_exe(AGENT_EXE)
}

/// An executable installed next to this one.
fn sibling_exe(name: &str) -> Result<PathBuf, Failure> {
    let exe = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|dir| dir.join(name)))
        .ok_or_else(|| Failure::Local("cannot locate the okhre executable".to_owned()))?;
    if exe.is_file() {
        Ok(exe)
    } else {
        Err(Failure::Local(format!("{} does not exist", exe.display())))
    }
}

fn agent_args(root: Option<PathBuf>, verbose: bool) -> Vec<std::ffi::OsString> {
    let mut args = Vec::new();
    if let Some(root) = root {
        args.push("--root".into());
        args.push(root.into_os_string());
    }
    if verbose {
        args.push("--verbose".into());
    }
    args
}

async fn agent_run(root: Option<PathBuf>, verbose: bool) -> Result<ExitCode, Failure> {
    let exe = agent_exe()?;
    let mut child = tokio::process::Command::new(&exe)
        .args(agent_args(root, verbose))
        .spawn()
        .map_err(|err| Failure::Local(format!("cannot run {}: {err}", exe.display())))?;
    // Ctrl+C reaches every process on this console. The agent handles it and
    // stops its services; okhre must stay alive until the agent has exited.
    tokio::spawn(async { while tokio::signal::ctrl_c().await.is_ok() {} });
    let status = child
        .wait()
        .await
        .map_err(|err| Failure::Local(format!("lost track of the agent: {err}")))?;
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        _ => ExitCode::from(1),
    })
}

async fn agent_start(root: Option<PathBuf>) -> Result<ExitCode, Failure> {
    match client::connect().await {
        Ok(_) => {
            println!("The agent is already running.");
            return Ok(ExitCode::SUCCESS);
        }
        Err(ClientError::NotRunning) => {}
        Err(err) => return Err(err.into()),
    }
    let exe = agent_exe()?;
    let agent_dir = exe.parent().unwrap_or(&exe).to_path_buf();
    let agent_root = agent_root(root.clone(), &agent_dir).ok();
    if let Some(path) = agent_root
        .as_deref()
        .filter(|path| !root_path_is_plain(path))
    {
        return Err(Failure::Agent(
            okhre_proto::ErrorBody::new(okhre_proto::ErrorCode::RootPathNotAscii)
                .with("path", path.display().to_string()),
        ));
    }
    let startup_error = agent_root.map(|root| Layout::new(root).startup_error_file());
    let launched = SystemTime::now();
    let mut child = okhre_platform::launch::spawn_detached(&exe, &agent_args(root, false))
        .map_err(|err| Failure::Local(format!("cannot start {}: {err}", exe.display())))?;

    let deadline = tokio::time::Instant::now() + START_TIMEOUT;
    loop {
        match client::connect().await {
            Ok(_) => {
                println!("Agent started (PID {}).", child.id());
                return Ok(ExitCode::SUCCESS);
            }
            Err(ClientError::NotRunning) => {}
            Err(err) => return Err(err.into()),
        }
        if let Ok(Some(status)) = child.try_wait() {
            if let Some(error) = startup_error
                .as_deref()
                .and_then(|path| okhre_proto::read_startup_error(path, launched))
            {
                return Err(Failure::Agent(error));
            }
            return Err(Failure::Local(format!(
                "the agent exited during startup ({status}); its log is in the logs folder of the root"
            )));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Failure::Local(format!(
                "the agent did not answer within {} s; its log is in the logs folder of the root",
                START_TIMEOUT.as_secs()
            )));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn agent_stop() -> Result<ExitCode, Failure> {
    match stop_agent(&client::pipe()?, client::hello(), STOP_TIMEOUT).await {
        Ok(()) => {
            println!("Agent stopped.");
            Ok(ExitCode::SUCCESS)
        }
        Err(StopError::Client(err)) => Err(err.into()),
        Err(StopError::TooOld(protocol)) => Err(Failure::Local(output::older_agent(protocol))),
        Err(err @ StopError::Timeout(_)) => Err(Failure::Local(err.to_string())),
    }
}
