// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::SystemTime;

use ochre_core::service::{ServiceKind, ServiceSpec};
use ochre_core::time::rfc3339;
use ochre_platform::{ChildJob, Platform};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

use crate::events::{Event, EventSender};

/// How children end up in the kill-on-close job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Containment {
    /// The agent is in the job, so every child inherits it.
    Inherited,
    /// Self-assignment failed; each child is added right after spawn.
    PerChild,
}

#[derive(Clone, Copy)]
pub struct Spawner {
    pub platform: &'static dyn Platform,
    pub containment: Containment,
}

impl Spawner {
    pub fn command(&self, exe: &Path, args: &[String], cwd: &Path) -> Command {
        let mut cmd = std::process::Command::new(exe);
        cmd.args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.platform.prepare_background(&mut cmd);
        let mut cmd = Command::from(cmd);
        cmd.kill_on_drop(true);
        cmd
    }

    /// A project's process: its command line run by the shell, created
    /// suspended so it is in its own job before it runs.
    fn shell_command(&self, spec: &ServiceSpec) -> Command {
        let mut cmd = std::process::Command::new(&spec.exe);
        cmd.current_dir(&spec.cwd).stdin(Stdio::null());
        self.platform
            .prepare_shell(&mut cmd, spec.args.first().map_or("", String::as_str));
        let mut cmd = Command::from(cmd);
        cmd.kill_on_drop(true);
        cmd
    }

    /// Starts the service with stdout and stderr copied to `log`.
    pub fn spawn(
        &self,
        spec: &ServiceSpec,
        log: &mpsc::Sender<String>,
    ) -> std::io::Result<Spawned> {
        let own_job = spec.kind == ServiceKind::Process;
        let mut cmd = if own_job {
            self.shell_command(spec)
        } else {
            self.command(&spec.exe, &spec.args, &spec.cwd)
        };
        cmd.envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn()?;

        let job = if own_job {
            let joined = child
                .id()
                .ok_or_else(|| std::io::Error::other("the process has already exited"))
                .and_then(|pid| {
                    self.platform
                        .own_job(pid)
                        .map_err(|err| std::io::Error::other(err.to_string()))
                });
            match joined {
                Ok(job) => Some(job),
                Err(err) => {
                    let _ = child.start_kill();
                    return Err(err);
                }
            }
        } else {
            if self.containment == Containment::PerChild
                && let Some(pid) = child.id()
                && let Err(err) = self.platform.contain_child(pid)
            {
                tracing::error!(service = %spec.name, %err, "child is not in the job object");
            }
            None
        };
        if let Some(out) = child.stdout.take() {
            tokio::spawn(pump_lines(out, log.clone()));
        }
        if let Some(err) = child.stderr.take() {
            tokio::spawn(pump_lines(err, log.clone()));
        }
        Ok(Spawned { child, job })
    }
}

/// A started service; a project's process comes with its own job.
pub struct Spawned {
    pub child: Child,
    pub job: Option<Box<dyn ChildJob>>,
}

async fn pump_lines(stream: impl AsyncRead + Unpin, log: mpsc::Sender<String>) {
    let mut lines = BufReader::new(stream).split(b'\n');
    while let Ok(Some(mut bytes)) = lines.next_segment().await {
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        // Output is not guaranteed to be UTF-8 (PHP may print in the ANSI code page).
        let line = String::from_utf8_lossy(&bytes).into_owned();
        if log.send(line).await.is_err() {
            break;
        }
    }
}

/// Starts the task that appends a service's output lines to its log file,
/// each prefixed with an RFC 3339 timestamp, and broadcasts them as events
/// as written, so live lines carry their time like the history does.
pub fn start_log_writer(
    service: String,
    path: PathBuf,
    events: EventSender,
) -> mpsc::Sender<String> {
    let (tx, mut rx) = mpsc::channel::<String>(1024);
    tokio::spawn(async move {
        let mut file = match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            Ok(file) => Some(file),
            Err(err) => {
                tracing::warn!(%service, path = %path.display(), %err, "cannot open service log");
                None
            }
        };
        while let Some(line) = rx.recv().await {
            let mut stamped = format!("{} {line}\n", rfc3339(SystemTime::now()));
            if let Some(file) = file.as_mut()
                && let Err(err) = file.write_all(stamped.as_bytes())
            {
                tracing::warn!(%service, %err, "cannot write service log");
            }
            stamped.pop();
            let _ = events.send(Event::LogLine {
                service: service.clone(),
                line: stamped,
            });
        }
    });
    tx
}
