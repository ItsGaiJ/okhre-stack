// SPDX-License-Identifier: GPL-3.0-or-later

//! The pipe server: newline-delimited JSON, one task per connection and one
//! per request, so a slow `service.start` never holds up events or other calls.

use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::Context;
use okhre_core::release;
use okhre_platform::pipe::PipeAcl;
use okhre_proto::{
    AppLatest, BadRequest, Call, Empty, ErrorBody, ErrorCode, Event, HelloResult, LogLines,
    PROTOCOL_VERSION, Request, Response, Restarted, Started, Stopped, Topic,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::{Notify, broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::doctor;
use crate::download::{DownloadError, Http};
use crate::error::{AgentError, error_body};
use crate::installer::Installer;
use crate::logs;
use crate::projects::Projects;
use crate::supervisor::Supervisor;

/// Lines waiting to be written to one client. When it fills up, that client's
/// event forwarder waits, falls behind the broadcast and gets `events_dropped`.
const OUTBOX: usize = 256;
/// How long a client of another version has, after `protocol_mismatch`, to
/// send `agent.shutdown`.
const OTHER_VERSION_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

type PipeLines = tokio::io::Lines<BufReader<tokio::io::ReadHalf<NamedPipeServer>>>;

pub struct Api {
    pub supervisor: Arc<Supervisor>,
    pub installer: Arc<Installer>,
    pub projects: Arc<Projects>,
    pub shutdown: Arc<Notify>,
}

fn options() -> ServerOptions {
    let mut options = ServerOptions::new();
    options.reject_remote_clients(true);
    options
}

/// Creates the first pipe instance. Failing because the name is taken means
/// another agent of this user already runs.
pub fn claim(acl: &PipeAcl, name: &str) -> anyhow::Result<NamedPipeServer> {
    acl.create(options().first_pipe_instance(true), name)
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::PermissionDenied => AgentError::AgentAlreadyRunning.into(),
            _ => anyhow::Error::new(err).context(format!("cannot create {name}")),
        })
}

pub async fn serve(first: NamedPipeServer, acl: PipeAcl, name: String, api: Arc<Api>) {
    let mut listening = first;
    loop {
        if let Err(err) = listening.connect().await {
            tracing::warn!(%err, "pipe connect failed");
        } else {
            let connected = listening;
            tokio::spawn(handle_connection(connected, api.clone()));
        }
        // A fresh instance for the next client, whether or not this one connected.
        listening = loop {
            match acl.create(&options(), &name) {
                Ok(pipe) => break pipe,
                Err(err) => {
                    tracing::error!(%err, "cannot create a pipe instance; retrying");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        };
    }
}

async fn handle_connection(pipe: NamedPipeServer, api: Arc<Api>) {
    let (read, mut write) = tokio::io::split(pipe);
    let (outbox, mut queued) = mpsc::channel::<String>(OUTBOX);
    let writer = tokio::spawn(async move {
        while let Some(mut line) = queued.recv().await {
            line.push('\n');
            if write.write_all(line.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    let mut lines = BufReader::new(read).lines();

    let accepted = match handshake(&mut lines, &outbox).await {
        Handshake::Accepted => true,
        Handshake::OtherVersion => {
            shutdown_from_other_version(&mut lines, &outbox, &api).await;
            false
        }
        Handshake::Refused => false,
    };
    if accepted {
        let mut forwarder: Option<JoinHandle<()>> = None;
        while let Ok(Some(line)) = lines.next_line().await {
            if line.trim().is_empty() {
                continue;
            }
            let request = match Request::parse(&line) {
                Ok(request) => request,
                Err(BadRequest { id, error }) => {
                    let _ = outbox.send(Response::error(id, error).to_line()).await;
                    continue;
                }
            };
            match request.call {
                Call::Subscribe(subscribe) => {
                    if let Some(old) = forwarder.take() {
                        old.abort();
                    }
                    let _ = outbox
                        .send(Response::ok(request.id, Empty {}).to_line())
                        .await;
                    forwarder = Some(tokio::spawn(forward_events(
                        api.supervisor.subscribe(),
                        subscribe.topics.into_iter().collect(),
                        outbox.clone(),
                    )));
                }
                _ => {
                    let api = api.clone();
                    let outbox = outbox.clone();
                    tokio::spawn(async move {
                        let response = api.handle(request).await;
                        let _ = outbox.send(response.to_line()).await;
                    });
                }
            }
        }
        if let Some(forwarder) = forwarder {
            forwarder.abort();
        }
    }
    drop(outbox);
    let _ = writer.await;
}

enum Handshake {
    Accepted,
    /// A `hello` of another protocol version: answered `protocol_mismatch`.
    OtherVersion,
    Refused,
}

/// The first line must be a `hello` with our protocol version.
async fn handshake(lines: &mut PipeLines, outbox: &mpsc::Sender<String>) -> Handshake {
    let Ok(Some(line)) = lines.next_line().await else {
        return Handshake::Refused;
    };
    let (response, outcome) = match Request::parse(&line) {
        Ok(Request {
            id,
            call: Call::Hello(hello),
        }) if hello.protocol == PROTOCOL_VERSION => {
            tracing::debug!(client = %hello.client, version = %hello.version, "client connected");
            let _ = outbox
                .send(Response::ok(id, hello_result()).to_line())
                .await;
            return Handshake::Accepted;
        }
        Ok(Request {
            id,
            call: Call::Hello(hello),
        }) => {
            tracing::info!(client = %hello.client, version = %hello.version, protocol = hello.protocol, "client of another protocol version");
            let response = Response::error(
                Some(id),
                ErrorBody::new(ErrorCode::ProtocolMismatch)
                    .with("expected", PROTOCOL_VERSION)
                    .with("got", hello.protocol),
            );
            (response, Handshake::OtherVersion)
        }
        Ok(request) => (
            Response::error(
                Some(request.id),
                ErrorBody::new(ErrorCode::ProtocolMismatch).with("expected_method", "hello"),
            ),
            Handshake::Refused,
        ),
        Err(BadRequest { id, error }) => (Response::error(id, error), Handshake::Refused),
    };
    let _ = outbox.send(response.to_line()).await;
    outcome
}

/// An older or newer `okhre agent stop`, or the window's *Restart the agent*:
/// after `protocol_mismatch`, one more line is read and only `agent.shutdown`
/// is taken, whose shape every version keeps.
async fn shutdown_from_other_version(
    lines: &mut PipeLines,
    outbox: &mpsc::Sender<String>,
    api: &Api,
) {
    let Ok(Ok(Some(line))) = tokio::time::timeout(OTHER_VERSION_WAIT, lines.next_line()).await
    else {
        return;
    };
    if let Ok(Request {
        id,
        call: Call::AgentShutdown,
    }) = Request::parse(&line)
    {
        tracing::info!("stopped by a client of another protocol version");
        let _ = outbox.send(Response::ok(id, Empty {}).to_line()).await;
        api.shutdown.notify_one();
    }
}

fn hello_result() -> HelloResult {
    HelloResult {
        protocol: PROTOCOL_VERSION,
        agent_version: env!("CARGO_PKG_VERSION").to_owned(),
    }
}

/// Asks GitHub for Okhre's newest release; none is published while it
/// answers 404 (also while the repository is private).
async fn app_latest() -> anyhow::Result<AppLatest> {
    let latest = match Http::new()?.text(release::LATEST_URL).await {
        Ok(text) => Some(release::latest(&text)?),
        Err(DownloadError::Status { status: 404, .. }) => None,
        Err(err) => return Err(err.into()),
    };
    Ok(AppLatest {
        current: env!("CARGO_PKG_VERSION").to_owned(),
        latest: latest.map(|version| version.to_string()),
        url: latest.map(release::page),
    })
}

async fn forward_events(
    mut events: broadcast::Receiver<Event>,
    topics: BTreeSet<Topic>,
    outbox: mpsc::Sender<String>,
) {
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(broadcast::error::RecvError::Lagged(count)) => Event::EventsDropped { count },
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let wanted = event.topic().is_none_or(|topic| topics.contains(&topic));
        if wanted && outbox.send(event.to_line()).await.is_err() {
            return;
        }
    }
}

impl Api {
    async fn handle(&self, request: Request) -> Response {
        let id = request.id;
        match self.call(request.call).await {
            Ok(result) => Response::ok(id, result),
            Err(err) => {
                let body = error_body(&err);
                if body.code == ErrorCode::InternalError {
                    tracing::error!("{err:#}");
                }
                Response::error(Some(id), body)
            }
        }
    }

    async fn call(&self, call: Call) -> anyhow::Result<Value> {
        let supervisor = &self.supervisor;
        let value = match call {
            Call::Hello(_) => serde_json::to_value(hello_result()),
            Call::StatusList => serde_json::to_value(supervisor.status()),
            Call::ServiceStart(target) => serde_json::to_value(Started {
                started: supervisor.start(&target.name).await?,
            }),
            Call::ServiceStop(target) => serde_json::to_value(Stopped {
                stopped: supervisor.stop(&target.name).await?,
            }),
            Call::ServiceRestart(target) => serde_json::to_value(Restarted {
                restarted: supervisor.restart(&target.name).await?,
            }),
            Call::ConfigReload => {
                self.projects.reload().await?;
                serde_json::to_value(Empty {})
            }
            Call::LogsTail(tail) => {
                let path = match supervisor.log_file(&tail.service) {
                    Ok(path) => path,
                    Err(err) => self.projects.schedule_log(&tail.service).ok_or(err)?,
                };
                let lines = logs::tail(&path, tail.lines as usize)
                    .with_context(|| format!("cannot read {}", path.display()))?;
                serde_json::to_value(LogLines { lines })
            }
            Call::Subscribe(_) => serde_json::to_value(Empty {}),
            Call::AgentShutdown => {
                self.shutdown.notify_one();
                serde_json::to_value(Empty {})
            }
            Call::SlotList(params) => serde_json::to_value(self.installer.list(params.tool).await?),
            Call::SlotAvailable(params) => {
                serde_json::to_value(self.installer.available(params.tool).await?)
            }
            Call::SlotInstall(params) => {
                serde_json::to_value(self.installer.install(params).await?)
            }
            Call::SlotUpdate(params) => serde_json::to_value(self.installer.update(params).await?),
            Call::SlotRollback(params) => {
                serde_json::to_value(self.installer.rollback(params).await?)
            }
            Call::SlotRemove(params) => serde_json::to_value(self.installer.remove(params).await?),
            Call::SlotRescan => serde_json::to_value(self.installer.rescan().await?),
            Call::PhpSetPool(params) => {
                serde_json::to_value(self.installer.set_pool(params).await?)
            }
            Call::PhpXdebug(params) => {
                serde_json::to_value(self.installer.set_xdebug(params).await?)
            }
            Call::ServiceSetRun(params) => {
                serde_json::to_value(self.installer.set_run(params).await?)
            }
            Call::NginxUse(params) => {
                serde_json::to_value(self.installer.use_nginx(&params.slot).await?)
            }
            Call::ShimStatus => serde_json::to_value(self.installer.shim_status().await?),
            Call::ShimSet(params) => {
                serde_json::to_value(self.installer.shim_set(params.on).await?)
            }
            Call::PhpSetDefault(params) => {
                serde_json::to_value(self.installer.set_php_default(params).await?)
            }
            Call::DbList(params) => serde_json::to_value(self.installer.db_list(params).await?),
            Call::DbCreate(params) => serde_json::to_value(self.installer.db_create(params).await?),
            Call::DbDrop(params) => serde_json::to_value(self.installer.db_drop(params).await?),
            Call::ScheduleRun(params) => serde_json::to_value(
                self.projects
                    .run_schedule(&params.project, params.index)
                    .await?,
            ),
            Call::ProjectList => serde_json::to_value(self.projects.list().await),
            Call::ProjectSuggest(params) => {
                serde_json::to_value(self.projects.suggest(&params.path).await?)
            }
            Call::ProjectAdd(record) => serde_json::to_value(self.projects.add(record).await?),
            Call::ProjectApprove(params) => {
                serde_json::to_value(self.projects.approve(&params.id, &params.hash).await?)
            }
            Call::ProjectInit(params) => serde_json::to_value(self.projects.init(params).await?),
            Call::ProjectUpdate(update) => {
                serde_json::to_value(self.projects.update(update).await?)
            }
            Call::ProjectRemove(params) => {
                self.projects.remove(&params.id).await?;
                serde_json::to_value(Empty {})
            }
            Call::ProjectEnable(params) => {
                serde_json::to_value(self.projects.set_enabled(&params.id, true).await?)
            }
            Call::ProjectDisable(params) => {
                serde_json::to_value(self.projects.set_enabled(&params.id, false).await?)
            }
            Call::ProjectEject(params) => {
                serde_json::to_value(self.projects.eject(&params.id).await?)
            }
            Call::ProjectUneject(params) => {
                serde_json::to_value(self.projects.uneject(&params.id).await?)
            }
            Call::HostsStatus => serde_json::to_value(supervisor.hosts_status().await),
            Call::TlsStatus => serde_json::to_value(supervisor.tls_status()),
            Call::TlsImportMkcert(params) => {
                serde_json::to_value(supervisor.import_mkcert(params.replace).await?)
            }
            Call::DoctorRun => serde_json::to_value(doctor::run(&self.installer).await),
            Call::AppLatest => serde_json::to_value(app_latest().await?),
        };
        Ok(value?)
    }
}
