// SPDX-License-Identifier: GPL-3.0-or-later

//! One task per service: owns the child process and drives its [`Lifecycle`].

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use okhre_core::lifecycle::{
    Effect, HEALTH_INTERVAL, Input, Lifecycle, READY_POLL_INTERVAL, Rejected, STOP_TIMEOUT,
    ServiceState as LifeState, ready_timeout,
};
use okhre_core::process::{exit_input, project_of};
use okhre_core::service::{Health, ServiceKind, ServiceSpec};
use okhre_core::time::rfc3339;
use okhre_platform::ChildJob;
use okhre_proto::{ErrorBody, ErrorCode, Warning, WarningCode};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::error::AgentError;
use crate::events::{Event, EventSender, ServiceState, Snapshot, wire_state};
use crate::extract::remove_if_present;
use crate::health;
use crate::logs::Follower;
use crate::process::{Spawner, start_log_writer};
use crate::state::{StateSender, StateUpdate};

const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const STOP_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const FOLLOW_INTERVAL: Duration = Duration::from_millis(500);
/// `mysqld --initialize-insecure` takes 10–30 s.
const INIT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// How to ask a service to stop before killing it.
#[derive(Debug, Clone)]
pub enum GracefulStop {
    /// Stateless (php-cgi, Mailpit, RustFS): terminate right away.
    Kill,
    /// Run a command (`nginx -s quit`, `mysqladmin shutdown`), then wait up
    /// to `wait` for the service to exit.
    Command {
        exe: PathBuf,
        args: Vec<String>,
        wait: Duration,
    },
    /// Send Redis `SHUTDOWN` on its port, then wait up to `wait`.
    RedisShutdown { port: u16, wait: Duration },
}

impl GracefulStop {
    /// nginx's: `nginx -s quit`, waited for [`STOP_TIMEOUT`].
    pub fn command(exe: PathBuf, args: Vec<String>) -> Self {
        GracefulStop::Command {
            exe,
            args,
            wait: STOP_TIMEOUT,
        }
    }

    fn wait(&self) -> Duration {
        match self {
            GracefulStop::Kill => STOP_TIMEOUT,
            GracefulStop::Command { wait, .. } | GracefulStop::RedisShutdown { wait, .. } => *wait,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("service_already_running")]
    AlreadyRunning,
    #[error("service task has stopped")]
    Gone,
}

enum Command {
    Start(oneshot::Sender<Result<(), Rejected>>),
    Stop(oneshot::Sender<()>),
    UsedBy(Vec<String>),
    Run(bool),
    Respec(Box<ServiceSpec>),
}

#[derive(Clone)]
pub struct ServiceHandle {
    pub name: String,
    pub port: u16,
    pub log_file: PathBuf,
    commands: mpsc::Sender<Command>,
    status: watch::Receiver<Snapshot>,
}

impl ServiceHandle {
    pub fn snapshot(&self) -> Snapshot {
        self.status.borrow().clone()
    }

    pub fn state(&self) -> ServiceState {
        self.status.borrow().state
    }

    pub fn watch(&self) -> watch::Receiver<Snapshot> {
        self.status.clone()
    }

    pub async fn start(&self) -> Result<(), ServiceError> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(Command::Start(reply))
            .await
            .map_err(|_| ServiceError::Gone)?;
        match answer.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(Rejected::AlreadyRunning)) => Err(ServiceError::AlreadyRunning),
            Err(_) => Err(ServiceError::Gone),
        }
    }

    /// Returns once the service is stopped.
    pub async fn stop(&self) {
        let (reply, answer) = oneshot::channel();
        if self.commands.send(Command::Stop(reply)).await.is_ok() {
            let _ = answer.await;
        }
    }

    /// The enabled projects that need the service, shown in its status.
    pub async fn set_used_by(&self, projects: Vec<String>) {
        let _ = self.commands.send(Command::UsedBy(projects)).await;
    }

    /// MySQL, Redis, Mailpit and RustFS: whether it is set to run.
    pub async fn set_run(&self, run: bool) {
        let _ = self.commands.send(Command::Run(run)).await;
    }

    /// A stopped service takes `spec` at once; a running one at its next spawn.
    pub async fn respec(&self, spec: ServiceSpec) {
        let _ = self.commands.send(Command::Respec(Box::new(spec))).await;
    }

    /// Waits until the service has left `starting`, or `timeout` passes.
    pub async fn settle(&self, timeout: Duration) -> ServiceState {
        let mut status = self.status.clone();
        let _ = tokio::time::timeout(
            timeout,
            status.wait_for(|s| s.state != ServiceState::Starting),
        )
        .await;
        self.snapshot().state
    }
}

#[derive(Clone)]
pub struct ServiceContext {
    pub spawner: Spawner,
    pub events: EventSender,
    pub state: StateSender,
}

pub fn spawn_service(
    spec: ServiceSpec,
    graceful: GracefulStop,
    warnings: Vec<okhre_proto::Warning>,
    ctx: &ServiceContext,
) -> ServiceHandle {
    let initial = Snapshot {
        service: spec.name.clone(),
        group: spec.group.clone(),
        state: ServiceState::Stopped,
        pid: None,
        port: spec.port,
        restarts: 0,
        since: rfc3339(SystemTime::now()),
        error: None,
        warnings,
        used_by: Vec::new(),
        busy: false,
        queued: 0,
        run: false,
        second_port: spec.held_ports.get(1).copied(),
        project: (spec.kind == ServiceKind::Process)
            .then(|| project_of(&spec.name).map(str::to_owned))
            .flatten(),
        exit_code: None,
    };
    let (status_tx, status_rx) = watch::channel(initial.clone());
    let _ = ctx.state.send(StateUpdate::Service(initial.clone()));
    // A service that stays stopped would otherwise never reach the clients.
    let _ = ctx.events.send(Event::StatusChanged(initial));
    let (commands, commands_rx) = mpsc::channel(16);
    let handle = ServiceHandle {
        name: spec.name.clone(),
        port: spec.port,
        log_file: spec.log_file.clone(),
        commands,
        status: status_rx,
    };

    let log = start_log_writer(spec.name.clone(), spec.log_file.clone(), ctx.events.clone());
    for path in &spec.followed_logs {
        follow_log(path.clone(), log.clone(), handle.status.clone());
    }
    let actor = Actor {
        spec,
        pending: None,
        graceful,
        life: Lifecycle::new(),
        child: None,
        job: None,
        timer: None,
        ready_deadline: None,
        answered: None,
        stop_waiters: Vec::new(),
        spawner: ctx.spawner,
        events: ctx.events.clone(),
        state: ctx.state.clone(),
        status: status_tx,
        log,
    };
    tokio::spawn(actor.run(commands_rx));
    handle
}

/// Copies new lines of `path` into the service's log until the service task
/// ends (its status channel closes).
fn follow_log(path: PathBuf, log: mpsc::Sender<String>, mut status: watch::Receiver<Snapshot>) {
    tokio::spawn(async move {
        let mut follower = Follower::at_end(path);
        let mut tick = tokio::time::interval(FOLLOW_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut warned = false;
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                changed = status.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    continue;
                }
            }
            match follower.read_new() {
                Ok(lines) => {
                    warned = false;
                    for line in lines {
                        if log.send(line).await.is_err() {
                            return;
                        }
                    }
                }
                Err(err) if !warned => {
                    tracing::warn!(%err, "cannot read a followed log");
                    warned = true;
                }
                Err(_) => {}
            }
        }
    });
}

#[derive(Debug, Clone, Copy)]
enum Timer {
    ReadyPoll,
    HealthCheck,
    Backoff,
    StopDeadline,
}

enum Wake {
    Command(Option<Command>),
    Exited(std::io::Result<std::process::ExitStatus>),
    Timer(Timer),
}

struct Actor {
    spec: ServiceSpec,
    /// Replaces `spec` at the next spawn.
    pending: Option<ServiceSpec>,
    graceful: GracefulStop,
    life: Lifecycle,
    child: Option<Child>,
    /// A project's process: its own job, holding what it started.
    job: Option<Box<dyn ChildJob>>,
    timer: Option<(Instant, Timer)>,
    ready_deadline: Option<Instant>,
    /// The executable that has answered since the agent started.
    answered: Option<PathBuf>,
    stop_waiters: Vec<oneshot::Sender<()>>,
    spawner: Spawner,
    events: EventSender,
    state: StateSender,
    status: watch::Sender<Snapshot>,
    log: mpsc::Sender<String>,
}

impl Actor {
    async fn run(mut self, mut commands: mpsc::Receiver<Command>) {
        loop {
            let timer = self.timer;
            let wake = tokio::select! {
                cmd = commands.recv() => Wake::Command(cmd),
                status = wait_child(&mut self.child) => Wake::Exited(status),
                kind = sleep_until(timer) => Wake::Timer(kind),
            };
            match wake {
                Wake::Command(None) => {
                    self.kill_and_reap().await;
                    return;
                }
                Wake::Command(Some(cmd)) => self.on_command(cmd).await,
                Wake::Exited(status) => {
                    self.child = None;
                    // What the process left running goes with it.
                    if let Some(job) = self.job.take() {
                        job.terminate();
                    }
                    let code = status
                        .as_ref()
                        .ok()
                        .and_then(std::process::ExitStatus::code);
                    let stopping = self.life.state() == LifeState::Stopping;
                    self.log_exit(status);
                    let input = match self.spec.restart {
                        Some(restart) if !stopping => {
                            self.process_exited(code);
                            exit_input(restart, code)
                        }
                        _ => Input::Exited,
                    };
                    self.apply(input).await;
                }
                Wake::Timer(kind) => {
                    self.timer = None;
                    self.on_timer(kind).await;
                }
            }
        }
    }

    async fn on_command(&mut self, cmd: Command) {
        match cmd {
            Command::Start(reply) => {
                match self
                    .life
                    .handle(Input::StartRequested, std::time::Instant::now())
                {
                    Ok(effect) => {
                        // Published first: a caller that waits for the
                        // service to settle must not see it still stopped.
                        self.publish();
                        let _ = reply.send(Ok(()));
                        self.run_effects(effect).await;
                    }
                    Err(rejected) => {
                        let _ = reply.send(Err(rejected));
                    }
                }
            }
            Command::Stop(reply) => {
                self.stop_waiters.push(reply);
                self.apply(Input::StopRequested).await;
            }
            Command::UsedBy(projects) => self.modify(|snapshot| {
                if snapshot.used_by == projects {
                    return false;
                }
                snapshot.used_by = projects;
                true
            }),
            Command::Run(run) => self.modify(|snapshot| {
                let changed = snapshot.run != run;
                snapshot.run = run;
                changed
            }),
            Command::Respec(spec) => {
                if matches!(self.life.state(), LifeState::Stopped | LifeState::Failed) {
                    self.spec = *spec;
                    self.pending = None;
                } else {
                    self.pending = Some(*spec);
                }
            }
        }
    }

    /// Publishes the snapshot when `change` says it changed.
    fn modify(&mut self, change: impl FnOnce(&mut Snapshot) -> bool) {
        let mut changed = None;
        self.status.send_if_modified(|snapshot| {
            if !change(snapshot) {
                return false;
            }
            changed = Some(snapshot.clone());
            true
        });
        if let Some(snapshot) = changed {
            let _ = self.state.send(StateUpdate::Service(snapshot.clone()));
            let _ = self.events.send(Event::StatusChanged(snapshot));
        }
    }

    async fn on_timer(&mut self, kind: Timer) {
        match kind {
            Timer::ReadyPoll => {
                if self.ready_deadline.is_some_and(|d| Instant::now() >= d) {
                    tracing::warn!(service = %self.spec.name, port = self.spec.port, "not ready in time");
                    self.apply(Input::StartTimedOut).await;
                } else if health::check(&self.spec, self.pid(), READY_POLL_INTERVAL)
                    .await
                    .is_ok()
                {
                    self.answered = Some(self.spec.exe.clone());
                    self.apply(Input::Ready).await;
                } else {
                    self.schedule(self.spec.health.ready_poll(), Timer::ReadyPoll);
                }
            }
            Timer::HealthCheck => {
                let input = match health::check(&self.spec, self.pid(), HEALTH_PROBE_TIMEOUT).await
                {
                    Ok(()) => Input::HealthPassed,
                    Err(err) => {
                        tracing::warn!(service = %self.spec.name, port = self.spec.port, %err, "health check failed");
                        Input::HealthFailed
                    }
                };
                self.apply(input).await;
            }
            Timer::Backoff => self.apply(Input::BackoffElapsed).await,
            Timer::StopDeadline => {
                tracing::warn!(service = %self.spec.name, "graceful stop timed out; killing");
                self.kill();
            }
        }
    }

    /// Feeds `input` to the state machine and carries out what it asks for.
    async fn apply(&mut self, input: Input) {
        let effect = match self.life.handle(input, std::time::Instant::now()) {
            Ok(effect) => effect,
            Err(_) => return,
        };
        self.publish();
        self.run_effects(effect).await;
    }

    async fn run_effects(&mut self, mut effect: Effect) {
        // A failed spawn counts as an immediate exit, which may lead to another effect.
        loop {
            let follow_up = self.run_effect(effect).await;
            match follow_up {
                Some(input) => {
                    let Ok(next) = self.life.handle(input, std::time::Instant::now()) else {
                        return;
                    };
                    self.publish();
                    effect = next;
                }
                None => break,
            }
        }
        self.after_transition();
    }

    async fn run_effect(&mut self, effect: Effect) -> Option<Input> {
        match effect {
            Effect::None => {}
            Effect::Spawn => {
                self.take_pending();
                if let Err(err) = held_ports_free(&self.spec.held_ports) {
                    tracing::error!(service = %self.spec.name, "{err}");
                    let body = err.body();
                    self.modify(|snapshot| {
                        snapshot.error = Some(body);
                        true
                    });
                    return Some(Input::CannotStart);
                }
                if let Err(body) = self.initialize().await {
                    self.modify(|snapshot| {
                        snapshot.error = Some(body);
                        true
                    });
                    return Some(Input::CannotStart);
                }
                match self.spawner.spawn(&self.spec, &self.log) {
                    Ok(spawned) => {
                        tracing::info!(service = %self.spec.name, pid = spawned.child.id(), port = self.spec.port, "spawned");
                        self.child = Some(spawned.child);
                        self.job = spawned.job;
                        self.modify(|snapshot| {
                            let cleared = snapshot.error.is_some() || snapshot.exit_code.is_some();
                            snapshot.error = None;
                            snapshot.exit_code = None;
                            cleared
                        });
                        let ready = ready_timeout(
                            self.spec.ready_timeout,
                            self.answered.as_ref() == Some(&self.spec.exe),
                        );
                        self.ready_deadline = Some(Instant::now() + ready);
                        self.publish();
                        self.schedule(self.spec.health.first_probe(), Timer::ReadyPoll);
                    }
                    Err(err) => {
                        tracing::error!(service = %self.spec.name, exe = %self.spec.exe.display(), %err, "spawn failed");
                        return Some(Input::Exited);
                    }
                }
            }
            Effect::StopGracefully => {
                self.stop_gracefully().await;
                self.schedule(self.graceful.wait(), Timer::StopDeadline);
            }
            Effect::Kill => {
                self.timer = None;
                if self.child.is_none() {
                    return Some(Input::Exited);
                }
                self.kill();
            }
            Effect::KillThenBackoff(delay) => {
                self.kill_and_reap().await;
                tracing::info!(service = %self.spec.name, ?delay, "backing off");
                self.schedule(delay, Timer::Backoff);
            }
            Effect::Backoff(delay) => {
                tracing::info!(service = %self.spec.name, ?delay, "backing off");
                self.schedule(delay, Timer::Backoff);
            }
            Effect::KillThenFail => {
                self.kill_and_reap().await;
                let restarts = self.life.restarts();
                tracing::error!(service = %self.spec.name, restarts, "too many crashes; giving up");
                let _ = self.events.send(Event::ServiceFailed {
                    service: self.spec.name.clone(),
                    restarts,
                });
            }
        }
        None
    }

    /// Runs the spec's init while what it creates is missing or empty:
    /// MySQL's data folder at the first start of a slot. Its output joins
    /// the service's log. Commands wait until it is done.
    async fn initialize(&mut self) -> Result<(), ErrorBody> {
        let Some(init) = self.spec.init.clone() else {
            return Ok(());
        };
        if !missing_or_empty(&init.creates) {
            return Ok(());
        }
        let name = self.spec.name.clone();
        let failed = |detail: String| {
            tracing::error!(service = %name, %detail, "initialisation failed");
            ErrorBody::new(ErrorCode::InternalError).with("detail", detail)
        };
        tracing::info!(service = %name, folder = %init.creates.display(), "initialising");
        remove_if_present(&init.staging).map_err(|err| failed(err.to_string()))?;
        let mut command = self
            .spawner
            .command(&self.spec.exe, &init.args, &self.spec.cwd);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let output = match tokio::time::timeout(INIT_TIMEOUT, command.output()).await {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => {
                return Err(failed(format!(
                    "cannot run {}: {err}",
                    self.spec.exe.display()
                )));
            }
            Err(_) => return Err(failed("did not finish in 5 minutes".to_owned())),
        };
        let printed = [&output.stdout, &output.stderr]
            .into_iter()
            .flat_map(|bytes| {
                String::from_utf8_lossy(bytes)
                    .lines()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        for line in printed {
            let _ = self.log.send(line).await;
        }
        if let Some(code) = output.status.code()
            && self.spawner.platform.is_missing_dll_exit(code)
        {
            tracing::error!(service = %name, code, "initialisation failed: a DLL is missing");
            return Err(ErrorBody::new(ErrorCode::VcRuntimeMissing)
                .with("path", self.spec.exe.display().to_string()));
        }
        if !output.status.success() {
            return Err(failed(format!(
                "{} exited with {}",
                self.spec.exe.display(),
                output.status
            )));
        }
        // Empty, as checked above: remove_dir refuses anything else.
        if init.creates.exists() {
            std::fs::remove_dir(&init.creates)
                .map_err(|err| failed(format!("{}: {err}", init.creates.display())))?;
        }
        std::fs::rename(&init.staging, &init.creates)
            .map_err(|err| failed(format!("{}: {err}", init.creates.display())))?;
        tracing::info!(service = %name, folder = %init.creates.display(), "initialised");
        Ok(())
    }

    /// Before a spawn: a pending spec replaces the current one.
    fn take_pending(&mut self) {
        if let Some(spec) = self.pending.take() {
            self.spec = spec;
        }
    }

    /// Timers and waiters that depend only on the state reached.
    fn after_transition(&mut self) {
        match self.life.state() {
            LifeState::Running => {
                if self.spec.health != Health::Alive
                    && !matches!(self.timer, Some((_, Timer::HealthCheck)))
                {
                    self.schedule(HEALTH_INTERVAL, Timer::HealthCheck);
                }
            }
            LifeState::Stopped | LifeState::Failed => {
                self.timer = None;
                if self.life.state() == LifeState::Stopped {
                    for waiter in self.stop_waiters.drain(..) {
                        let _ = waiter.send(());
                    }
                }
            }
            _ => {}
        }
    }

    async fn stop_gracefully(&mut self) {
        let asked = match &self.graceful {
            GracefulStop::Kill => Ok(()),
            GracefulStop::Command { exe, args, .. } => {
                let mut cmd = self.spawner.command(exe, args, &self.spec.cwd);
                match tokio::time::timeout(STOP_COMMAND_TIMEOUT, cmd.status()).await {
                    Ok(Ok(status)) if status.success() => Ok(()),
                    outcome => Err(format!("{outcome:?}")),
                }
            }
            GracefulStop::RedisShutdown { port, .. } => {
                tokio::time::timeout(STOP_COMMAND_TIMEOUT, redis_shutdown(*port))
                    .await
                    .map_err(|_| "timed out".to_owned())
                    .and_then(|sent| sent.map_err(|err| err.to_string()))
            }
        };
        let kill = match asked {
            Ok(()) => matches!(self.graceful, GracefulStop::Kill),
            Err(outcome) => {
                tracing::warn!(service = %self.spec.name, %outcome, "graceful stop failed; killing");
                true
            }
        };
        if kill {
            self.kill();
        }
    }

    /// Ends the child and, for a project's process, everything it started.
    fn kill(&mut self) {
        if let Some(job) = &self.job {
            job.terminate();
        }
        if let Some(child) = self.child.as_mut() {
            let _ = child.start_kill();
        }
    }

    /// A project's process exited by itself: its code goes in its status
    /// and its log stream.
    fn process_exited(&mut self, code: Option<i32>) {
        self.modify(|snapshot| {
            snapshot.exit_code = code;
            true
        });
        let _ = self.events.send(Event::LogWarning {
            service: self.spec.name.clone(),
            warning: Warning::new(WarningCode::ProcessExited)
                .with("name", self.spec.name.as_str())
                .with("exit_code", code),
        });
    }

    fn pid(&self) -> Option<u32> {
        self.child.as_ref().and_then(Child::id)
    }

    async fn kill_and_reap(&mut self) {
        self.kill();
        self.job = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.wait().await;
        }
    }

    fn schedule(&mut self, after: Duration, kind: Timer) {
        self.timer = Some((Instant::now() + after, kind));
    }

    fn log_exit(&self, status: std::io::Result<std::process::ExitStatus>) {
        let expected = self.life.state() == LifeState::Stopping;
        match status.map(|s| s.code()) {
            Ok(Some(code)) if expected => {
                tracing::info!(service = %self.spec.name, code, "exited");
            }
            Ok(Some(code)) => {
                tracing::warn!(service = %self.spec.name, code, hex = %format!("{:#010X}", code as u32), "exited unexpectedly");
            }
            Ok(None) => tracing::warn!(service = %self.spec.name, "exited without a code"),
            Err(err) => {
                tracing::error!(service = %self.spec.name, %err, "lost track of the process")
            }
        }
    }

    fn publish(&mut self) {
        let pid = self.child.as_ref().and_then(Child::id);
        let state = wire_state(self.life.state());
        let restarts = self.life.restarts();
        let mut changed = None;
        self.status.send_if_modified(|snapshot| {
            if snapshot.state == state && snapshot.pid == pid && snapshot.restarts == restarts {
                return false;
            }
            if snapshot.state != state {
                snapshot.since = rfc3339(SystemTime::now());
                tracing::info!(service = %snapshot.service, from = ?snapshot.state, to = ?state, "state");
            }
            snapshot.state = state;
            snapshot.pid = pid;
            snapshot.restarts = restarts;
            changed = Some(snapshot.clone());
            true
        });
        if let Some(snapshot) = changed {
            let _ = self.state.send(StateUpdate::Service(snapshot.clone()));
            let _ = self.events.send(Event::StatusChanged(snapshot));
        }
    }
}

fn missing_or_empty(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_none(),
        Err(err) => err.kind() == std::io::ErrorKind::NotFound,
    }
}

/// `port_in_use` for the first of `ports` another program listens on.
fn held_ports_free(ports: &[u16]) -> Result<(), AgentError> {
    for &port in ports {
        if let Some(owner) = okhre_platform::ports::port_owner(port) {
            return Err(AgentError::PortInUse {
                port,
                pid: Some(owner.pid),
                process: owner.process,
            });
        }
    }
    Ok(())
}

/// Redis closes the connection as it shuts down, without an answer.
async fn redis_shutdown(port: u16) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut stream = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    stream.write_all(b"SHUTDOWN\r\n").await
}

async fn wait_child(child: &mut Option<Child>) -> std::io::Result<std::process::ExitStatus> {
    match child {
        Some(child) => child.wait().await,
        None => std::future::pending().await,
    }
}

async fn sleep_until(timer: Option<(Instant, Timer)>) -> Timer {
    match timer {
        Some((at, kind)) => {
            tokio::time::sleep_until(at).await;
            kind
        }
        None => std::future::pending().await,
    }
}
