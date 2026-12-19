// SPDX-License-Identifier: GPL-3.0-or-later

mod composer;
mod dispatcher;
mod doctor;
mod download;
mod error;
mod events;
mod extract;
mod health;
mod hosts;
mod installer;
mod logs;
mod mysql;
mod nginx_config;
mod ports;
mod process;
mod projects;
mod schedules;
mod server;
mod service;
mod setup;
mod shim;
mod signature;
#[cfg(test)]
mod sources;
mod state;
mod supervisor;
mod tls;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, anyhow};
use clap::Parser;
use okhre_core::layout::{Layout, agent_root, root_path_is_plain};
use okhre_platform::pipe::{PipeAcl, current_user_sid};
use okhre_platform::{Native, Platform};
use tokio::sync::Notify;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::error::{AgentError, error_body};
use crate::installer::{Installer, SlotStore};
use crate::process::{Containment, Spawner};
use crate::projects::Projects;
use crate::schedules::Scheduler;
use crate::server::Api;
use crate::supervisor::{ALL, Desired, Preflight, Supervisor};

#[derive(Debug, Parser)]
#[command(name = "okhre-agent", version, about = "Okhre Stack agent")]
struct Args {
    /// Okhre root folder [default: $OKHRE_ROOT, else the folder containing this exe]
    #[arg(long)]
    root: Option<PathBuf>,
    /// Log debug messages too
    #[arg(long, short)]
    verbose: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let root = match resolve_root(args.root) {
        Ok(root) => root,
        Err(err) => {
            eprintln!("error: {err:#}");
            return ExitCode::FAILURE;
        }
    };
    let layout = Layout::new(root);

    let _log_guard = match init_logging(&layout, args.verbose) {
        Ok(guard) => guard,
        Err(err) => {
            eprintln!("error: cannot set up logging: {err:#}");
            return ExitCode::FAILURE;
        }
    };

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            tracing::error!(%err, "cannot start the async runtime");
            return ExitCode::FAILURE;
        }
    };
    let startup_error = layout.startup_error_file();
    match runtime.block_on(run(layout)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!("{err:#}");
            let written = startup_error
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| okhre_proto::write_startup_error(&startup_error, &error_body(&err)));
            if let Err(write_err) = written {
                tracing::warn!(%write_err, path = %startup_error.display(), "cannot save the startup error");
            }
            ExitCode::FAILURE
        }
    }
}

async fn run(layout: Layout) -> anyhow::Result<()> {
    tracing::info!(version = env!("CARGO_PKG_VERSION"), root = %layout.root().display(), "agent starting");
    if !root_path_is_plain(layout.root()) {
        return Err(AgentError::RootPathNotAscii {
            path: layout.root().display().to_string(),
        }
        .into());
    }
    if let Some(test) = okhre_proto::test_name() {
        tracing::info!(%test, "test agent: its pipe and job object carry this name");
    }

    // Claimed first: holding the first pipe instance proves no other agent of
    // this user runs, before anything else is touched.
    let sid = current_user_sid().context("cannot read the current user's SID")?;
    let pipe_name = okhre_proto::pipe_name(&sid);
    let acl = PipeAcl::current_user_only(&sid).context("cannot build the pipe ACL")?;
    let first_pipe = server::claim(&acl, &pipe_name)?;
    let _ = std::fs::remove_file(layout.startup_error_file());
    let platform = contain_children()?;
    let spawner = Spawner {
        platform: platform.0,
        containment: platform.1,
    };

    let config = setup::load_or_create_config(&layout)?;
    let loaded = state::load(&layout.state_file());
    let state = state::start_writer(layout.state_file());
    // A Phase 0 state file has no slots: the rescan rebuilds them from bin/.
    let store = SlotStore::new(loaded.slots.unwrap_or_default(), state.clone());
    installer::clean_up(&layout, &store);
    if let Err(err) = shim::install(&layout) {
        tracing::warn!("{err:#}");
    }
    let rescanned = installer::rescan(&layout, spawner, &store).await;

    let entries = projects::load(&layout).await?;
    let valid = projects::running_projects(&entries);
    let desired = Desired::new(&layout, &config, &store.snapshot(), &valid);
    setup::prepare(&layout, &desired.pools)?;
    let preflight = Preflight::default();
    preflight
        .check(&desired.pools, desired.nginx_dir.as_deref(), spawner)
        .await?;
    let supervisor = Arc::new(
        Supervisor::build(
            layout.clone(),
            config,
            valid,
            desired,
            spawner,
            state,
            preflight,
            store.clone(),
        )
        .await?,
    );
    let installer = Arc::new(Installer::new(
        layout.clone(),
        spawner,
        store.clone(),
        supervisor.clone(),
        rescanned.unidentified,
    ));
    let scheduler = Arc::new(Scheduler::new(
        layout.clone(),
        spawner,
        store.clone(),
        supervisor.events(),
    ));
    let projects = Arc::new(Projects::new(
        layout.clone(),
        supervisor.clone(),
        store,
        scheduler.clone(),
        entries,
    ));
    installer.assign_missing_ports().await;
    let shutdown = Arc::new(Notify::new());
    let api = Arc::new(Api {
        supervisor: supervisor.clone(),
        installer,
        projects,
        shutdown: shutdown.clone(),
    });
    tracing::info!(pipe = %pipe_name, "serving clients");
    tokio::spawn(server::serve(first_pipe, acl, pipe_name, api));

    supervisor.start(ALL).await?;
    for snapshot in supervisor.status() {
        tracing::info!(service = %snapshot.service, state = ?snapshot.state, pid = ?snapshot.pid, port = snapshot.port, "status");
    }
    tokio::spawn(renew_certificates_daily(supervisor.clone()));
    tokio::spawn(schedules::every_minute(supervisor.clone(), scheduler));

    tokio::select! {
        result = tokio::signal::ctrl_c() => {
            result.context("cannot listen for Ctrl+C")?;
            tracing::info!("shutting down (Ctrl+C again to exit at once)");
        }
        () = shutdown.notified() => tracing::info!("shutting down on agent.shutdown"),
    }
    tokio::select! {
        result = supervisor.stop(ALL) => { result?; }
        _ = tokio::signal::ctrl_c() => tracing::warn!("exiting without waiting for services"),
    }
    tracing::info!("agent stopped");
    Ok(())
}

/// Certificates are checked at start (by the first apply) and then once a
/// day, so a long-running agent renews them before they expire.
async fn renew_certificates_daily(supervisor: Arc<Supervisor>) {
    let mut every = tokio::time::interval(okhre_core::certs::CHECK_EVERY);
    every.tick().await;
    loop {
        every.tick().await;
        match supervisor.renew_certificates().await {
            Ok(issued) if !issued.is_empty() => {
                tracing::info!(?issued, "renewed certificates");
            }
            Ok(_) => {}
            Err(err) => tracing::error!("cannot renew certificates: {err:#}"),
        }
    }
}

fn resolve_root(arg: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context("cannot locate the agent executable")?;
    let dir = exe
        .parent()
        .ok_or_else(|| anyhow!("the agent executable has no parent folder"))?;
    agent_root(arg, dir).context("invalid root folder")
}

fn init_logging(
    layout: &Layout,
    verbose: bool,
) -> anyhow::Result<tracing_appender::non_blocking::WorkerGuard> {
    let dir = layout.agent_log_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("agent")
        .filename_suffix("log")
        .build(&dir)?;
    let (file, guard) = tracing_appender::non_blocking(appender);
    let level = if verbose {
        LevelFilter::DEBUG
    } else {
        LevelFilter::INFO
    };
    tracing_subscriber::registry()
        .with(level)
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stdout))
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(file),
        )
        .init();
    Ok(guard)
}

fn contain_children() -> anyhow::Result<(&'static dyn Platform, Containment)> {
    let job = okhre_proto::instance_name("okhre-supervisor");
    let native =
        Native::new(&job).with_context(|| format!("cannot create the {job} job object"))?;
    // Leaked on purpose: dropping it closes the job handle, and with this process
    // inside the job, kill-on-close would kill the agent itself.
    let platform: &'static dyn Platform = Box::leak(Box::new(native));
    let containment = match platform.contain_current_process() {
        Ok(()) => Containment::Inherited,
        Err(err) => {
            tracing::warn!(%err, "cannot put the agent in its job; adding each child instead");
            Containment::PerChild
        }
    };
    Ok((platform, containment))
}
