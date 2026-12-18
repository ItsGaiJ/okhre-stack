// SPDX-License-Identifier: GPL-3.0-or-later

//! Each enabled project's `[[schedule]]` lines, checked at the start of every
//! local minute. A due line runs like a process that is not restarted; its
//! output, with a line when it starts and when it ends, goes to the project's
//! `schedule.log`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use okhre_core::cron::{Cron, LocalMinute, MinuteClock};
use okhre_core::layout::Layout;
use okhre_core::process::{self, ScheduleDef, process_spec};
use okhre_core::project::{self, Project};
use okhre_core::time::rfc3339;
use okhre_platform::ChildJob;
use okhre_proto::{Event, ScheduleStatus};
use tokio::sync::mpsc;

use crate::error::AgentError;
use crate::events::EventSender;
use crate::installer::SlotStore;
use crate::process::{Spawner, start_log_writer};
use crate::supervisor::Supervisor;

/// Output still in the pipes when a run's shell exits goes before its exit
/// line, unless a child it left running holds them open longer.
const DRAIN: Duration = Duration::from_secs(1);
/// How often a run's job is checked for processes it left running.
const LEFTOVER_CHECK: Duration = Duration::from_secs(10);

/// A schedule's state follows its line, not its place in the file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RunKey {
    project: String,
    cron: String,
    cmd: String,
}

impl RunKey {
    fn new(project: &str, def: &ScheduleDef) -> Self {
        RunKey {
            project: project.to_owned(),
            cron: def.cron.clone(),
            cmd: def.cmd.clone(),
        }
    }
}

pub struct Scheduler {
    layout: Layout,
    spawner: Spawner,
    slots: SlotStore,
    events: EventSender,
    runs: Mutex<HashMap<RunKey, ScheduleStatus>>,
    /// The writer of each project's `schedule.log`.
    logs: Mutex<HashMap<String, mpsc::Sender<String>>>,
}

impl Scheduler {
    pub fn new(layout: Layout, spawner: Spawner, slots: SlotStore, events: EventSender) -> Self {
        Scheduler {
            layout,
            spawner,
            slots,
            events,
            runs: Mutex::new(HashMap::new()),
            logs: Mutex::new(HashMap::new()),
        }
    }

    /// One per schedule of `project`, in its order.
    pub fn status(&self, project: &Project) -> Vec<ScheduleStatus> {
        let runs = self.runs();
        project
            .schedules
            .iter()
            .map(|def| {
                runs.get(&RunKey::new(&project.id, def))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }

    /// `<project>/schedule`, the log stream of a project's schedules.
    pub fn log_file(&self, service: &str) -> Option<PathBuf> {
        let (id, name) = service.split_once('/')?;
        (name == process::SCHEDULE && project::valid_id(id))
            .then(|| self.layout.process_log(id, process::SCHEDULE))
    }

    /// `schedule.run`: runs the line now, due or not.
    pub async fn run_now(
        self: &Arc<Self>,
        project: &Project,
        index: usize,
    ) -> Result<(), AgentError> {
        let def = project
            .schedules
            .get(index)
            .ok_or_else(|| AgentError::ScheduleNotFound {
                project: project.id.clone(),
                index,
            })?;
        if !self.launch(project, def).await {
            return Err(AgentError::ScheduleRunning {
                project: project.id.clone(),
                index,
            });
        }
        Ok(())
    }

    /// Runs the lines of the enabled projects that match `now`.
    pub async fn run_due(self: &Arc<Self>, projects: &[Project], now: LocalMinute) {
        for project in projects.iter().filter(|project| project.enabled) {
            for def in &project.schedules {
                let due = Cron::parse(&def.cron).is_ok_and(|cron| cron.matches(now));
                if due && !self.launch(project, def).await {
                    let line = format!(
                        "[okhre] schedule_skipped project={} cron={}",
                        project.id,
                        quoted(&def.cron)
                    );
                    self.log(&project.id, line).await;
                }
            }
        }
    }

    /// Starts a run; false when the line's last run has not ended.
    async fn launch(self: &Arc<Self>, project: &Project, def: &ScheduleDef) -> bool {
        let key = RunKey::new(&project.id, def);
        let started = SystemTime::now();
        {
            let mut runs = self.runs();
            let status = runs.entry(key.clone()).or_default();
            if status.running {
                return false;
            }
            *status = ScheduleStatus {
                last_run: Some(rfc3339(started)),
                last_exit_code: None,
                running: true,
            };
        }
        self.announce(&project.id);
        self.log(
            &project.id,
            format!(
                "[okhre] schedule_started cron={} cmd={}",
                quoted(&def.cron),
                quoted(&def.cmd)
            ),
        )
        .await;

        let path = std::env::var("PATH").ok();
        let spec = process_spec(
            &self.layout,
            &self.slots.snapshot(),
            project,
            &def.as_process(),
            &self.spawner.platform.shell(),
            path.as_deref(),
        );
        let (output, mut lines) = mpsc::channel::<String>(1024);
        let spawned = self.spawner.spawn(&spec, &output);
        drop(output);
        let log = self.writer(&project.id);
        let mut forward = tokio::spawn(async move {
            while let Some(line) = lines.recv().await {
                if log.send(line).await.is_err() {
                    break;
                }
            }
        });

        let scheduler = Arc::clone(self);
        let clock = Instant::now();
        tokio::spawn(async move {
            let (code, job) = match spawned {
                Ok(mut spawned) => {
                    let code = match spawned.child.wait().await {
                        Ok(status) => status.code(),
                        Err(err) => {
                            tracing::warn!(project = %key.project, %err, "cannot wait for a schedule run");
                            None
                        }
                    };
                    (code, spawned.job)
                }
                Err(err) => {
                    tracing::warn!(project = %key.project, %err, "cannot start a schedule run");
                    (None, None)
                }
            };
            let _ = tokio::time::timeout(DRAIN, &mut forward).await;
            let seconds = clock.elapsed().as_secs_f64();
            let code_text = code.map_or_else(|| "none".to_owned(), |code| code.to_string());
            scheduler
                .log(
                    &key.project,
                    format!(
                        "[okhre] schedule_exited cron={} exit_code={code_text} seconds={seconds:.1}",
                        quoted(&key.cron)
                    ),
                )
                .await;
            if let Some(status) = scheduler.runs().get_mut(&key) {
                status.running = false;
                status.last_exit_code = code;
            }
            scheduler.announce(&key.project);
            if let Some(job) = job {
                keep_until_empty(job).await;
            }
        });
        true
    }

    async fn log(&self, project: &str, line: String) {
        let log = self.writer(project);
        let _ = log.send(line).await;
    }

    fn writer(&self, project: &str) -> mpsc::Sender<String> {
        let mut logs = self
            .logs
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        logs.entry(project.to_owned())
            .or_insert_with(|| {
                let dir = self.layout.project_log_dir(project);
                if let Err(err) = std::fs::create_dir_all(&dir) {
                    tracing::warn!(path = %dir.display(), %err, "cannot create the log folder");
                }
                start_log_writer(
                    process::service_name(project, process::SCHEDULE),
                    self.layout.process_log(project, process::SCHEDULE),
                    self.events.clone(),
                )
            })
            .clone()
    }

    fn runs(&self) -> MutexGuard<'_, HashMap<RunKey, ScheduleStatus>> {
        self.runs
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn announce(&self, project: &str) {
        let _ = self.events.send(Event::ProjectChanged {
            id: project.to_owned(),
        });
    }
}

/// Dropping a run's job ends what is left in it, such as Laravel's
/// `runInBackground` commands: it is kept until they end by themselves.
async fn keep_until_empty(job: Box<dyn ChildJob>) {
    while !job.process_ids().is_empty() {
        tokio::time::sleep(LEFTOVER_CHECK).await;
    }
}

/// A value with spaces, as JSON writes a string.
fn quoted(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// Checks the schedules at the start of every local minute, for as long as
/// the agent runs. Minutes that pass while the computer sleeps are not
/// caught up.
pub async fn every_minute(supervisor: Arc<Supervisor>, scheduler: Arc<Scheduler>) {
    let mut clock = MinuteClock::default();
    loop {
        tokio::time::sleep(until_next_minute(SystemTime::now())).await;
        let Some(now) = local_minute() else {
            tracing::warn!("cannot read the local time; schedules wait for the next minute");
            continue;
        };
        if !clock.tick(now) {
            continue;
        }
        let projects = supervisor.projects().await;
        scheduler.run_due(&projects, now).await;
    }
}

/// Time zones are whole minutes off UTC, so a local minute starts with a UTC
/// one. A little past it, so the clock read then is in the new minute.
fn until_next_minute(now: SystemTime) -> Duration {
    let into = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        % 60_000;
    Duration::from_millis(60_000 - into as u64 + 50)
}

fn local_minute() -> Option<LocalMinute> {
    let now = okhre_platform::system::local_time(SystemTime::now())?;
    Some(LocalMinute {
        year: now.year,
        month: now.month,
        day: now.day,
        hour: now.hour,
        minute: now.minute,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakes_just_past_the_minute() {
        let at = |millis: u64| UNIX_EPOCH + Duration::from_millis(millis);
        assert_eq!(
            until_next_minute(at(1_796_000_000_000)),
            Duration::from_millis(40_050)
        );
        assert_eq!(
            until_next_minute(at(1_796_000_040_000)),
            Duration::from_millis(60_050)
        );
        assert_eq!(
            until_next_minute(at(1_796_000_039_990)),
            Duration::from_millis(60)
        );
    }

    #[test]
    fn quotes_values_with_spaces() {
        assert_eq!(quoted("* * * * *"), "\"* * * * *\"");
        assert_eq!(quoted("echo \"hi\""), "\"echo \\\"hi\\\"\"");
    }
}
