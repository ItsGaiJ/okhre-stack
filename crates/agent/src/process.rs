// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::SystemTime;

use ochre_core::service::ServiceSpec;
use ochre_core::time::rfc3339;
use ochre_platform::Platform;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

use crate::events::{AgentEvent, EventSender};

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

    /// Starts the service with stdout and stderr copied to `log`.
    pub fn spawn(&self, spec: &ServiceSpec, log: &mpsc::Sender<String>) -> std::io::Result<Child> {
        let mut cmd = self.command(&spec.exe, &spec.args, &spec.cwd);
        cmd.envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn()?;

        if self.containment == Containment::PerChild
            && let Some(pid) = child.id()
            && let Err(err) = self.platform.contain_child(pid)
        {
            tracing::error!(service = %spec.name, %err, "child is not in the job object");
        }
        if let Some(out) = child.stdout.take() {
            tokio::spawn(pump_lines(out, log.clone()));
        }
        if let Some(err) = child.stderr.take() {
            tokio::spawn(pump_lines(err, log.clone()));
        }
        Ok(child)
    }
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
/// each prefixed with an RFC 3339 timestamp, and broadcasts them as events.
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
            if let Some(file) = file.as_mut() {
                let stamped = format!("{} {line}\n", rfc3339(SystemTime::now()));
                if let Err(err) = file.write_all(stamped.as_bytes()) {
                    tracing::warn!(%service, %err, "cannot write service log");
                }
            }
            let _ = events.send(AgentEvent::LogLine {
                service: service.clone(),
                line,
            });
        }
    });
    tx
}
