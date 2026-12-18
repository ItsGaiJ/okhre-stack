// SPDX-License-Identifier: GPL-3.0-or-later

//! The project files in `etc/projects/`: loaded at start and on
//! `config.reload`, changed by the `project.*` calls, served through the
//! supervisor. A change that the supervisor cannot apply (a broken snippet
//! fails `nginx -t`) is undone, file included.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use okhre_core::config::ConfigError;
use okhre_core::layout::Layout;
use okhre_core::nginx::{Ports, Snippets, UserPreset};
use okhre_core::okhre_toml::{self, ServiceNeed, Shared};
use okhre_core::process::{ProcessDef, Restart, ScheduleDef};
use okhre_core::project::{
    self, BUILT_IN_PRESETS, Checks, DomainWarning, DomainWarningKind, Fields, PathReason, Project,
    ProjectError,
};
use okhre_core::slots::{SlotError, SlotKey, Slots, Tool};
use okhre_core::version::Slot;
use okhre_proto::{
    ErrorBody, Event, InitResult, Need, NeedKind, ProcessRecord, ProjectInfo, ProjectInit,
    ProjectRecord, ProjectState, ProjectUpdate, RestartPolicy, ScheduleRecord, SharedInfo,
    Suggestion, Warning, WarningCode,
};
use tokio::sync::Mutex;

use crate::error::{AgentError, error_body};
use crate::installer::{SlotStore, wire_tool};
use crate::schedules::Scheduler;
use crate::supervisor::Supervisor;
use crate::tls::Certs;
use crate::{ports, setup};

type Validated = (Project, Vec<DomainWarning>);

/// One file of `etc/projects/`.
#[derive(Debug, Clone)]
pub struct Entry {
    id: String,
    /// The file as read or last written; None when it could not be read.
    text: Option<String>,
    outcome: Result<Validated, ErrorBody>,
    /// The project folder's `.okhre.toml`, read with the project file.
    shared: Option<SharedFile>,
    /// The project file's `approved`.
    approved: Option<String>,
}

#[derive(Debug, Clone)]
struct SharedFile {
    path: String,
    /// The settings and the hash of their commands.
    outcome: Result<(Shared, String), ErrorBody>,
}

impl Entry {
    fn new(id: String, text: Option<String>, outcome: Result<Validated, ErrorBody>) -> Self {
        let shared = outcome
            .as_ref()
            .ok()
            .and_then(|(project, _)| read_shared(&project.path));
        let approved = text.as_deref().and_then(project::approved);
        Entry {
            id,
            text,
            outcome,
            shared,
            approved,
        }
    }

    /// The `.okhre.toml` commands, when the user approved them as they are.
    fn approved_shared(&self) -> Option<&Shared> {
        let (shared, hash) = self.shared.as_ref()?.outcome.as_ref().ok()?;
        (shared.has_commands() && self.approved.as_ref() == Some(hash)).then_some(shared)
    }

    /// The project as it runs: with the approved shared commands.
    fn running(&self) -> Option<Project> {
        let (project, _) = self.outcome.as_ref().ok()?;
        Some(match self.approved_shared() {
            Some(shared) => okhre_toml::merged(project, shared),
            None => project.clone(),
        })
    }

    /// `commands_not_approved` while the shared commands wait.
    fn not_approved(&self) -> Option<Warning> {
        let (shared, hash) = self.shared.as_ref()?.outcome.as_ref().ok()?;
        (shared.has_commands() && self.approved.as_ref() != Some(hash)).then(|| {
            Warning::new(WarningCode::CommandsNotApproved).with("project", self.id.as_str())
        })
    }
}

/// The valid projects as the supervisor runs them.
pub fn running_projects(entries: &[Entry]) -> Vec<Project> {
    entries.iter().filter_map(Entry::running).collect()
}

/// `<folder>/.okhre.toml`.
fn shared_path(folder: &str) -> String {
    format!("{}/{}", folder.trim_end_matches('/'), okhre_toml::FILE)
}

/// The folder's `.okhre.toml`; None when it has none.
fn read_shared(folder: &str) -> Option<SharedFile> {
    let path = shared_path(folder);
    let outcome = match std::fs::read_to_string(&path) {
        Ok(text) => okhre_toml::parse(&text)
            .map(|shared| {
                let hash = shared.hash();
                (shared, hash)
            })
            .map_err(|error| project_body(&path, error)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => Err(AgentError::ConfigInvalid {
            file: path.clone(),
            problem: ConfigError::unreadable(&err),
        }
        .body()),
    };
    if let Err(error) = &outcome {
        tracing::warn!(file = %path, code = ?error.code, params = ?error.params, "shared settings skipped");
    }
    Some(SharedFile { path, outcome })
}

/// The valid projects, enabled or not.
pub fn valid_projects(entries: &[Entry]) -> Vec<Project> {
    entries
        .iter()
        .filter_map(|entry| entry.outcome.as_ref().ok())
        .map(|(project, _)| project.clone())
        .collect()
}

/// Reads every `<id>.toml`, in id order. A file that fails is kept with its
/// error and the others still load. Projects without a `local_port` get one,
/// written back to their file.
pub async fn load(layout: &Layout) -> anyhow::Result<Vec<Entry>> {
    let dir = layout.projects_dir();
    let mut paths = Vec::new();
    match std::fs::read_dir(&dir) {
        Ok(read) => {
            for entry in read {
                let path = entry
                    .with_context(|| format!("cannot read {}", dir.display()))?
                    .path();
                if path.extension().is_some_and(|ext| ext == "toml") && path.is_file() {
                    paths.push(path);
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).with_context(|| format!("cannot read {}", dir.display())),
    }
    paths.sort();

    let mut entries: Vec<Entry> = Vec::with_capacity(paths.len());
    for path in paths {
        let id = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let file = path.display().to_string();
        let (text, outcome) = match std::fs::read_to_string(&path) {
            Ok(text) => {
                let outcome = with_checks(layout, |checks| project::parse(&id, &text, checks))
                    .and_then(|(project, warnings)| {
                        project::check_conflicts(&project, &valid_projects(&entries))
                            .map(|()| (project, warnings))
                    })
                    .map_err(|error| project_body(&file, error));
                (Some(text), outcome)
            }
            Err(err) => (
                None,
                Err(AgentError::ConfigInvalid {
                    file: file.clone(),
                    problem: ConfigError::unreadable(&err),
                }
                .body()),
            ),
        };
        if let Err(error) = &outcome {
            tracing::warn!(project = %id, code = ?error.code, params = ?error.params, "project skipped");
        }
        entries.push(Entry::new(id, text, outcome));
    }

    for index in 0..entries.len() {
        let needs_port = matches!(&entries[index].outcome, Ok((p, _)) if p.local_port.is_none());
        if !needs_port {
            continue;
        }
        let port = free_local_port(&entries).await?;
        let entry = &mut entries[index];
        if let (Ok((project, _)), Some(text)) = (&mut entry.outcome, &entry.text) {
            let before = project.clone();
            project.local_port = Some(port);
            let new_text = project::write(Some((text, &before)), project);
            setup::write_atomically(&layout.project_file(&entry.id), new_text.as_bytes())?;
            tracing::info!(project = %entry.id, port, "assigned a local port");
            entry.text = Some(new_text);
        }
    }
    Ok(entries)
}

async fn free_local_port(entries: &[Entry]) -> anyhow::Result<u16> {
    let taken: HashSet<u16> = valid_projects(entries)
        .iter()
        .filter_map(|project| project.local_port)
        .collect();
    let candidates = project::local_port_candidates();
    ports::first_free(&candidates, &taken).await.ok_or_else(|| {
        AgentError::PortUnavailable {
            service: "project".to_owned(),
            tried: Vec::new(),
        }
        .into()
    })
}

/// Runs `f` with validation's view of the machine: folders on disk, and the
/// built-in presets plus those in `etc/templates`.
fn with_checks<T>(layout: &Layout, f: impl FnOnce(&Checks<'_>) -> T) -> T {
    let templates = layout.templates_dir();
    let is_dir = |path: &str| Path::new(path).is_dir();
    let preset_exists = |name: &str| {
        BUILT_IN_PRESETS.contains(&name) || templates.join(format!("{name}.conf.j2")).is_file()
    };
    f(&Checks {
        is_dir: &is_dir,
        preset_exists: &preset_exists,
    })
}

fn project_body(file: &str, error: ProjectError) -> ErrorBody {
    AgentError::Project {
        file: file.to_owned(),
        error,
    }
    .body()
}

/// `etc/templates/<name>.conf.j2`, sorted by name; files with another name
/// shape are ignored.
pub fn user_presets(layout: &Layout) -> anyhow::Result<Vec<UserPreset>> {
    let dir = layout.templates_dir();
    let read = match std::fs::read_dir(&dir) {
        Ok(read) => read,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err).with_context(|| format!("cannot read {}", dir.display())),
    };
    let mut presets = Vec::new();
    for entry in read {
        let path = entry
            .with_context(|| format!("cannot read {}", dir.display()))?
            .path();
        let Some(name) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".conf.j2"))
        else {
            continue;
        };
        if !project::valid_id(name) || !path.is_file() {
            continue;
        }
        let source = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        presets.push(UserPreset {
            name: name.to_owned(),
            source,
        });
    }
    presets.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(presets)
}

pub fn snippets(layout: &Layout, id: &str) -> Snippets {
    let dir = layout.project_snippets_dir(id);
    Snippets {
        server: dir.join("server.conf").is_file(),
        locations: dir.join("locations.conf").is_file(),
        php: dir.join("php.conf").is_file(),
    }
}

/// An ejected project's server blocks.
pub fn read_ejected(layout: &Layout, id: &str) -> anyhow::Result<String> {
    let path = layout.project_ejected_conf(id);
    std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))
}

pub struct Projects {
    layout: Layout,
    supervisor: Arc<Supervisor>,
    store: SlotStore,
    scheduler: Arc<Scheduler>,
    /// Held for the whole of a change and its apply, so changes never interleave.
    entries: Mutex<Vec<Entry>>,
}

impl Projects {
    pub fn new(
        layout: Layout,
        supervisor: Arc<Supervisor>,
        store: SlotStore,
        scheduler: Arc<Scheduler>,
        entries: Vec<Entry>,
    ) -> Self {
        Projects {
            layout,
            supervisor,
            store,
            scheduler,
            entries: Mutex::new(entries),
        }
    }

    pub async fn list(&self) -> Vec<ProjectInfo> {
        let entries = self.entries.lock().await;
        let slots = self.store.snapshot();
        let view = self.view().await;
        entries
            .iter()
            .map(|entry| info(entry, &slots, &view))
            .collect()
    }

    pub async fn suggest(&self, path: &str) -> anyhow::Result<Suggestion> {
        let entries = self.entries.lock().await;
        let folder = Path::new(path);
        if !folder.is_dir() {
            return Err(AgentError::Project {
                file: path.to_owned(),
                error: ProjectError::PathNotAllowed {
                    field: "path",
                    value: path.replace('\\', "/"),
                    reason: PathReason::NotFound,
                },
            }
            .into());
        }
        let exists = |rel: &str| folder.join(rel).exists();
        let has_php_files = std::fs::read_dir(folder).is_ok_and(|read| {
            read.flatten().any(|entry| {
                let path = entry.path();
                path.extension().is_some_and(|ext| ext == "php") && path.is_file()
            })
        });
        let taken: Vec<&str> = entries.iter().map(|entry| entry.id.as_str()).collect();
        let newest_php = highest_php(&self.store.snapshot());
        let suggestion = project::suggest(path, &exists, has_php_files, newest_php, &taken);
        let mut fields = suggestion.fields;
        let file = read_shared(&fields.path);
        let mut needs = Vec::new();
        if let Some(SharedFile {
            outcome: Ok((shared, _)),
            ..
        }) = &file
        {
            if let Some(preset) = &shared.preset
                && *preset != fields.preset
                && with_checks(&self.layout, |checks| (checks.preset_exists)(preset))
            {
                fields.preset = preset.clone();
                fields.docroot = Some(project::default_docroot(preset).to_owned());
            }
            if let Some(docroot) = &shared.docroot {
                fields.docroot = Some(docroot.clone());
            }
            fields.php = if project::php_allowed(&fields.preset) {
                shared
                    .php
                    .or(newest_php)
                    .map(|slot| slot.to_string())
                    .or(fields.php)
            } else {
                None
            };
            // A suggestion: another project's domain is left to it.
            if let Some(domain) = &shared.domain
                && !valid_projects(&entries)
                    .iter()
                    .any(|other| other.domains.contains(domain))
            {
                fields.domains = vec![domain.clone()];
            }
            needs = self.needs(shared).await;
        }
        Ok(Suggestion {
            project: record_from_fields(suggestion.id, fields),
            needs,
            shared: file.as_ref().map(|file| shared_info(file, None, None)),
        })
    }

    /// What a `.okhre.toml` asks for that is not installed or not on.
    async fn needs(&self, shared: &Shared) -> Vec<Need> {
        let slots = self.store.snapshot();
        let config = self.supervisor.config().await;
        let need = |tool: Tool, slot: Option<Slot>, kind| Need {
            tool: wire_tool(tool),
            slot: slot.map(|slot| slot.to_string()),
            kind,
        };
        let mut needs = Vec::new();
        if let Some(php) = shared.php
            && slots
                .active_folder(SlotKey {
                    tool: Tool::Php,
                    slot: php,
                })
                .is_none()
        {
            needs.push(need(Tool::Php, Some(php), NeedKind::Install));
        }
        for service in &shared.services {
            let tool = service.tool;
            let installed: Vec<Slot> = slots.installed(tool).map(|(key, _)| key.slot).collect();
            let runs = |slot: Slot| config.service(tool, slot).run;
            match service.slot {
                Some(slot) if !installed.contains(&slot) => {
                    needs.push(need(tool, Some(slot), NeedKind::Install));
                }
                Some(slot) if !runs(slot) => needs.push(need(tool, Some(slot), NeedKind::TurnOn)),
                Some(_) => {}
                None => match installed.iter().max() {
                    None => needs.push(need(tool, None, NeedKind::Install)),
                    Some(_) if installed.iter().any(|slot| runs(*slot)) => {}
                    Some(newest) => needs.push(need(tool, Some(*newest), NeedKind::TurnOn)),
                },
            }
        }
        needs
    }

    /// `project.approve`: lets the folder's `.okhre.toml` commands run, if
    /// they are still those the user read.
    pub async fn approve(&self, id: &str, hash: &str) -> anyhow::Result<ProjectInfo> {
        let mut entries = self.entries.lock().await;
        let (text, project) = find_valid(&entries, id)?;
        let now = read_shared(&project.path).and_then(|file| file.outcome.ok());
        if now.is_none_or(|(_, now)| now != hash) {
            return Err(AgentError::CommandsChanged {
                project: id.to_owned(),
            }
            .into());
        }
        let new_text = self.approved_text(id, &text, hash)?;
        let warnings = warnings_of(&entries, id);
        tracing::info!(project = %id, hash, "commands_approved");
        self.commit(&mut entries, id, Some((new_text, project, warnings)))
            .await
    }

    fn approved_text(&self, id: &str, text: &str, hash: &str) -> anyhow::Result<String> {
        project::with_approved(text, hash).map_err(|problem| {
            AgentError::ConfigInvalid {
                file: self.layout.project_file(id).display().to_string(),
                problem,
            }
            .into()
        })
    }

    /// `project.init`: the `.okhre.toml` for the project as it runs, written
    /// into its folder with `write`. The commands written are the user's
    /// own, so they are approved as written.
    pub async fn init(&self, params: ProjectInit) -> anyhow::Result<InitResult> {
        let mut entries = self.entries.lock().await;
        let id = params.id;
        let (text, before) = find_valid(&entries, &id)?;
        let project = entries
            .iter()
            .find(|entry| entry.id == id)
            .and_then(Entry::running)
            .unwrap_or_else(|| before.clone());
        let init = okhre_toml::init(&project, &self.services_on().await);
        let path = shared_path(&project.path);
        let exists = Path::new(&path).exists();
        let result = |written| InitResult {
            path: path.clone(),
            text: init.text.clone(),
            exists,
            written,
            left_out_env: init.left_out_env.clone(),
        };
        if !params.write {
            return Ok(result(false));
        }
        if exists && !params.force {
            return Err(AgentError::FileExists { path }.into());
        }
        std::fs::write(&path, &init.text).with_context(|| format!("cannot write {path}"))?;
        tracing::info!(project = %id, path, "okhre_toml_written");
        match okhre_toml::parse(&init.text) {
            Ok(shared) if shared.has_commands() => {
                let new_text = self.approved_text(&id, &text, &shared.hash())?;
                let warnings = warnings_of(&entries, &id);
                self.commit(&mut entries, &id, Some((new_text, before, warnings)))
                    .await?;
            }
            Ok(_) => {
                let warnings = warnings_of(&entries, &id);
                self.commit(&mut entries, &id, Some((text, before, warnings)))
                    .await?;
            }
            Err(err) => {
                tracing::warn!(project = %id, "the written .okhre.toml does not read back: {err}")
            }
        }
        Ok(result(true))
    }

    /// The services switched on, as `.okhre.toml` names them: MySQL with
    /// its version, as its data goes with it; the others by name.
    async fn services_on(&self) -> Vec<ServiceNeed> {
        let config = self.supervisor.config().await;
        let slots = self.store.snapshot();
        let mut services = Vec::new();
        for tool in okhre_toml::SERVICES {
            for (key, _) in slots.installed(tool) {
                let need = ServiceNeed {
                    tool,
                    slot: (tool == Tool::Mysql).then_some(key.slot),
                };
                if config.service(tool, key.slot).run && !services.contains(&need) {
                    services.push(need);
                }
            }
        }
        services
    }

    pub async fn add(&self, record: ProjectRecord) -> anyhow::Result<ProjectInfo> {
        let mut entries = self.entries.lock().await;
        let id = record.id.clone();
        let file = self.layout.project_file(&id);
        let (mut project, warnings) = self.validate(&id, fields_from_record(record))?;
        if entries.iter().any(|entry| entry.id == id) || file.exists() {
            return Err(AgentError::ProjectExists { id }.into());
        }
        self.check(&project, &entries)?;
        if project.local_port.is_none() {
            project.local_port = Some(free_local_port(&entries).await?);
        }
        let valid = valid_projects(&entries);
        let sharing: Vec<String> = project::sharing_folder(&project, &valid)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let text = project::write(None, &project);
        let mut info = self
            .commit(&mut entries, &id, Some((text, project, warnings)))
            .await?;
        if !sharing.is_empty() {
            info.warnings
                .push(Warning::new(WarningCode::FolderInUse).with("projects", sharing));
        }
        Ok(info)
    }

    pub async fn update(&self, update: ProjectUpdate) -> anyhow::Result<ProjectInfo> {
        let mut entries = self.entries.lock().await;
        let (text, before) = find_valid(&entries, &update.id)?;
        let mut fields = Fields::from(&before);
        if let Some(name) = update.name {
            fields.name = Some(name);
        }
        if let Some(group) = update.group {
            fields.group = group;
        }
        if let Some(path) = update.path {
            fields.path = path;
        }
        if let Some(preset) = update.preset
            && preset != fields.preset
        {
            fields.preset = preset;
            // The new preset's default, unless the update names one.
            fields.docroot = None;
        }
        if let Some(docroot) = update.docroot {
            fields.docroot = docroot;
        }
        if let Some(php) = update.php {
            fields.php = php;
        }
        if let Some(domains) = update.domains {
            fields.domains = domains;
        }
        if let Some(tls) = update.tls {
            fields.tls = tls;
        }
        if let Some(local_port) = update.local_port {
            fields.local_port = local_port;
        }
        if let Some(proxy_port) = update.proxy_port {
            fields.proxy_port = proxy_port;
        }
        if let Some(processes) = update.processes {
            fields.processes = processes.into_iter().map(process_def).collect();
        }
        if let Some(schedules) = update.schedules {
            fields.schedules = schedules.into_iter().map(schedule_def).collect();
        }
        let (mut project, warnings) = self.validate(&before.id, fields)?;
        self.check(&project, &entries)?;
        if project.local_port.is_none() {
            let others: Vec<Entry> = entries
                .iter()
                .filter(|entry| entry.id != project.id)
                .cloned()
                .collect();
            project.local_port = Some(free_local_port(&others).await?);
        }
        let text = project::write(Some((&text, &before)), &project);
        self.commit(
            &mut entries,
            &before.id.clone(),
            Some((text, project, warnings)),
        )
        .await
    }

    /// `<project>/schedule`: the log of a project's schedules.
    pub fn schedule_log(&self, service: &str) -> Option<std::path::PathBuf> {
        self.scheduler.log_file(service)
    }

    /// `schedule.run`: runs one of the project's schedules now.
    pub async fn run_schedule(&self, id: &str, index: usize) -> anyhow::Result<ProjectInfo> {
        let entries = self.entries.lock().await;
        let (_, project) = find_valid(&entries, id)?;
        let project = entries
            .iter()
            .find(|entry| entry.id == id)
            .and_then(Entry::running)
            .unwrap_or(project);
        self.scheduler.run_now(&project, index).await?;
        let slots = self.store.snapshot();
        let view = self.view().await;
        let entry = entries.iter().find(|entry| entry.id == id);
        Ok(entry.map_or_else(|| removed_info(id), |entry| info(entry, &slots, &view)))
    }

    /// Deletes the project's file and certificate: its folder, snippets and
    /// ejected config stay where they are.
    pub async fn remove(&self, id: &str) -> anyhow::Result<()> {
        let mut entries = self.entries.lock().await;
        if !entries.iter().any(|entry| entry.id == id) {
            return Err(AgentError::ProjectNotFound { id: id.to_owned() }.into());
        }
        self.commit(&mut entries, id, None).await?;
        if let Err(err) = Certs::new(self.layout.clone()).remove_site(id) {
            tracing::warn!(project = %id, "{err:#}");
        }
        Ok(())
    }

    pub async fn set_enabled(&self, id: &str, enabled: bool) -> anyhow::Result<ProjectInfo> {
        self.modify(id, |project| project.enabled = enabled).await
    }

    pub async fn uneject(&self, id: &str) -> anyhow::Result<ProjectInfo> {
        self.modify(id, |project| project.ejected = false).await
    }

    /// Writes the preset's server blocks to `<id>.nginx.conf`, which is used
    /// as it is from then on. An older such file is kept as `.nginx.conf.old`.
    pub async fn eject(&self, id: &str) -> anyhow::Result<ProjectInfo> {
        let mut entries = self.entries.lock().await;
        let (text, before) = find_valid(&entries, id)?;
        if before.ejected {
            let slots = self.store.snapshot();
            let view = self.view().await;
            let entry = entries.iter().find(|entry| entry.id == id);
            return Ok(entry.map_or_else(|| removed_info(id), |entry| info(entry, &slots, &view)));
        }
        let blocks = self.supervisor.render_project(&before).await?;
        let conf = self.layout.project_ejected_conf(id);
        if conf.exists() {
            let mut old = conf.as_os_str().to_owned();
            old.push(".old");
            std::fs::rename(&conf, &old)
                .with_context(|| format!("cannot rename {}", conf.display()))?;
        }
        let header = format!(
            "# Ejected from the {} preset by `okhre project eject {id}`. Okhre uses this\n\
             # file as it is; `okhre project uneject {id}` goes back to the preset.\n",
            before.preset
        );
        setup::write_atomically(&conf, format!("{header}{blocks}").as_bytes())?;
        let mut project = before.clone();
        project.ejected = true;
        let warnings = warnings_of(&entries, id);
        let new_text = project::write(Some((&text, &before)), &project);
        self.commit(&mut entries, id, Some((new_text, project, warnings)))
            .await
    }

    /// Reads `app.toml` and every project file again and applies them.
    pub async fn reload(&self) -> anyhow::Result<()> {
        let config = setup::load_config(&self.layout)?;
        let mut entries = self.entries.lock().await;
        let loaded = load(&self.layout).await?;
        self.supervisor
            .reload(config, running_projects(&loaded))
            .await?;
        let mut changed: Vec<String> = Vec::new();
        for entry in &loaded {
            let before = entries.iter().find(|old| old.id == entry.id);
            if before.is_none_or(|old| old.text != entry.text) {
                changed.push(entry.id.clone());
            }
        }
        for old in entries.iter() {
            if !loaded.iter().any(|entry| entry.id == old.id) {
                changed.push(old.id.clone());
            }
        }
        *entries = loaded;
        for id in changed {
            self.announce(&id);
        }
        Ok(())
    }

    async fn modify(
        &self,
        id: &str,
        change: impl FnOnce(&mut Project),
    ) -> anyhow::Result<ProjectInfo> {
        let mut entries = self.entries.lock().await;
        let (text, before) = find_valid(&entries, id)?;
        let mut project = before.clone();
        change(&mut project);
        self.require_slot(&project)?;
        let warnings = warnings_of(&entries, id);
        let new_text = project::write(Some((&text, &before)), &project);
        self.commit(&mut entries, id, Some((new_text, project, warnings)))
            .await
    }

    fn validate(&self, id: &str, fields: Fields) -> anyhow::Result<Validated> {
        let file = self.layout.project_file(id).display().to_string();
        with_checks(&self.layout, |checks| project::validate(id, fields, checks)).map_err(|error| {
            AgentError::Project {
                file: if project::valid_id(id) {
                    file
                } else {
                    String::new()
                },
                error,
            }
            .into()
        })
    }

    /// No other project has its domains or local port; its PHP version is
    /// installed when it is enabled.
    fn check(&self, project: &Project, entries: &[Entry]) -> anyhow::Result<()> {
        project::check_conflicts(project, &valid_projects(entries)).map_err(|error| {
            AgentError::Project {
                file: self.layout.project_file(&project.id).display().to_string(),
                error,
            }
        })?;
        self.require_slot(project)
    }

    fn require_slot(&self, project: &Project) -> anyhow::Result<()> {
        if let Some(key) = missing_slot(project, &self.store.snapshot())
            && project.enabled
        {
            return Err(SlotError::SlotNotFound { key }.into());
        }
        Ok(())
    }

    /// Writes the project's new file (None deletes it), applies every
    /// project, and puts the old file back when the apply fails.
    async fn commit(
        &self,
        entries: &mut Vec<Entry>,
        id: &str,
        next: Option<(String, Project, Vec<DomainWarning>)>,
    ) -> anyhow::Result<ProjectInfo> {
        let path = self.layout.project_file(id);
        let old = entries.iter().find(|entry| entry.id == id).cloned();
        let next = next.map(|(text, project, warnings)| {
            Entry::new(id.to_owned(), Some(text), Ok((project, warnings)))
        });
        write_entry(&path, next.as_ref())?;
        replace(entries, id, next.clone());

        if let Err(err) = self
            .supervisor
            .set_projects(running_projects(entries))
            .await
        {
            tracing::warn!(project = %id, code = ?error_body(&err).code, "change undone");
            // An unreadable file was never rewritten, so it needs no restoring.
            if old.as_ref().is_none_or(|old| old.text.is_some())
                && let Err(restore) = write_entry(&path, old.as_ref())
            {
                tracing::error!("{restore:#}");
            }
            replace(entries, id, old);
            if let Err(again) = self
                .supervisor
                .set_projects(running_projects(entries))
                .await
            {
                tracing::error!("{again:#}");
            }
            return Err(err);
        }
        self.announce(id);
        let slots = self.store.snapshot();
        let view = self.view().await;
        Ok(next.map_or_else(|| removed_info(id), |entry| info(&entry, &slots, &view)))
    }

    async fn view(&self) -> View {
        View {
            ports: self.supervisor.ports().await,
            in_hosts: crate::hosts::present().unwrap_or_default(),
            blocked: self.supervisor.blocked_local_ports().await,
            scheduler: self.scheduler.clone(),
        }
    }

    fn announce(&self, id: &str) {
        let _ = self
            .supervisor
            .events()
            .send(Event::ProjectChanged { id: id.to_owned() });
    }
}

/// The result of `remove`, which callers do not show.
fn removed_info(id: &str) -> ProjectInfo {
    ProjectInfo {
        id: id.to_owned(),
        state: ProjectState::Disabled,
        project: None,
        group_name: None,
        urls: Vec::new(),
        error: None,
        warnings: Vec::new(),
        schedules: Vec::new(),
        shared: None,
    }
}

fn write_entry(path: &Path, entry: Option<&Entry>) -> anyhow::Result<()> {
    match entry.and_then(|entry| entry.text.as_ref()) {
        Some(text) => setup::write_atomically(path, text.as_bytes()),
        None => match std::fs::remove_file(path) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                Err(err).with_context(|| format!("cannot delete {}", path.display()))
            }
            _ => Ok(()),
        },
    }
}

/// Puts `entry` in the place of `id`, keeping the list in id order.
fn replace(entries: &mut Vec<Entry>, id: &str, entry: Option<Entry>) {
    entries.retain(|old| old.id != id);
    if let Some(entry) = entry {
        let at = entries.partition_point(|old| old.id < entry.id);
        entries.insert(at, entry);
    }
}

/// A valid project and its file text; `project_not_found`, or the error that
/// keeps an invalid one from loading.
fn find_valid(entries: &[Entry], id: &str) -> anyhow::Result<(String, Project)> {
    let entry = entries
        .iter()
        .find(|entry| entry.id == id)
        .ok_or_else(|| AgentError::ProjectNotFound { id: id.to_owned() })?;
    match (&entry.outcome, &entry.text) {
        (Ok((project, _)), Some(text)) => Ok((text.clone(), project.clone())),
        (Err(error), _) => Err(AgentError::ProjectInvalid {
            id: id.to_owned(),
            error: error.clone(),
        }
        .into()),
        (Ok(_), None) => Err(AgentError::ProjectNotFound { id: id.to_owned() }.into()),
    }
}

fn warnings_of(entries: &[Entry], id: &str) -> Vec<DomainWarning> {
    entries
        .iter()
        .find(|entry| entry.id == id)
        .and_then(|entry| entry.outcome.as_ref().ok())
        .map(|(_, warnings)| warnings.clone())
        .unwrap_or_default()
}

fn missing_slot(project: &Project, slots: &Slots) -> Option<SlotKey> {
    let key = SlotKey {
        tool: Tool::Php,
        slot: project.php?,
    };
    slots.active_folder(key).is_none().then_some(key)
}

fn highest_php(slots: &Slots) -> Option<Slot> {
    slots
        .0
        .keys()
        .filter(|key| key.tool == Tool::Php && slots.active_folder(**key).is_some())
        .map(|key| key.slot)
        .max()
}

/// What a project's info needs from outside its file.
struct View {
    ports: Ports,
    /// The domains in the hosts file's block.
    in_hosts: Vec<String>,
    /// `local_port_in_use` per project id.
    blocked: BTreeMap<String, Warning>,
    scheduler: Arc<Scheduler>,
}

fn info(entry: &Entry, slots: &Slots, view: &View) -> ProjectInfo {
    match &entry.outcome {
        Err(error) => ProjectInfo {
            id: entry.id.clone(),
            state: ProjectState::Invalid,
            project: None,
            group_name: None,
            urls: Vec::new(),
            error: Some(error.clone()),
            warnings: Vec::new(),
            schedules: Vec::new(),
            shared: None,
        },
        Ok((project, warnings)) => {
            let blocked = view.blocked.get(&project.id);
            let served = |url: &String| {
                blocked.is_none()
                    || project
                        .local_port
                        .is_none_or(|port| *url != format!("http://localhost:{port}"))
            };
            ProjectInfo {
                id: entry.id.clone(),
                state: if project.enabled {
                    ProjectState::Enabled
                } else {
                    ProjectState::Disabled
                },
                project: Some(record(project)),
                group_name: Some(project.group_name()),
                urls: if project.enabled {
                    let mut urls = project.urls(view.ports.http, view.ports.https);
                    urls.retain(served);
                    urls
                } else {
                    Vec::new()
                },
                error: missing_slot(project, slots)
                    .map(|key| error_body(&SlotError::SlotNotFound { key }.into())),
                warnings: warnings
                    .iter()
                    .map(wire_warning)
                    .chain(hosts_warning(project, &view.in_hosts))
                    .chain(blocked.cloned())
                    .chain(entry.not_approved())
                    .collect(),
                schedules: view.scheduler.status(project),
                shared: entry.shared.as_ref().map(|file| {
                    shared_info(
                        file,
                        Some((project, &view.scheduler)),
                        entry.approved.as_deref(),
                    )
                }),
            }
        }
    }
}

/// A `.okhre.toml` as clients see it; with the project once it is added.
fn shared_info(
    file: &SharedFile,
    project: Option<(&Project, &Arc<Scheduler>)>,
    approved: Option<&str>,
) -> SharedInfo {
    let (shared, hash) = match &file.outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            return SharedInfo {
                path: file.path.clone(),
                error: Some(error.clone()),
                ..SharedInfo::default()
            };
        }
    };
    let commands = shared.has_commands();
    SharedInfo {
        path: file.path.clone(),
        error: None,
        processes: shared.processes.iter().map(process_record).collect(),
        schedules: shared.schedules.iter().map(schedule_record).collect(),
        schedule_status: project
            .map(|(project, scheduler)| {
                let mut lines = project.clone();
                lines.schedules = shared.schedules.clone();
                scheduler.status(&lines)
            })
            .unwrap_or_default(),
        replaced: project
            .map(|(project, _)| okhre_toml::replaced(project, shared))
            .unwrap_or_default(),
        hash: commands.then(|| hash.clone()),
        approved: !commands || approved == Some(hash.as_str()),
    }
}

/// `hosts_out_of_sync` with the enabled project's domains the hosts file lacks.
fn hosts_warning(project: &Project, in_hosts: &[String]) -> Option<Warning> {
    let missing: Vec<String> = project
        .domains
        .iter()
        .filter(|domain| !in_hosts.contains(domain))
        .cloned()
        .collect();
    (project.enabled && !missing.is_empty())
        .then(|| Warning::new(WarningCode::HostsOutOfSync).with("missing", missing))
}

fn wire_warning(warning: &DomainWarning) -> Warning {
    let code = match warning.kind {
        DomainWarningKind::ForcesHttps => WarningCode::DomainForcesHttps,
        DomainWarningKind::Mdns => WarningCode::DomainMdns,
        DomainWarningKind::MayBePublic => WarningCode::DomainMayBePublic,
    };
    Warning::new(code).with("domain", warning.domain.as_str())
}

fn record(project: &Project) -> ProjectRecord {
    ProjectRecord {
        id: project.id.clone(),
        name: Some(project.name.clone()),
        group: project.group.clone(),
        path: project.path.clone(),
        preset: project.preset.clone(),
        docroot: Some(project.docroot.clone()),
        php: project.php.map(|slot| slot.to_string()),
        domains: project.domains.clone(),
        tls: project.tls,
        enabled: project.enabled,
        local_port: project.local_port,
        proxy_port: project.proxy_port,
        ejected: project.ejected,
        processes: project.processes.iter().map(process_record).collect(),
        schedules: project.schedules.iter().map(schedule_record).collect(),
    }
}

fn process_record(def: &ProcessDef) -> ProcessRecord {
    ProcessRecord {
        name: def.name.clone(),
        cmd: def.cmd.clone(),
        autostart: def.autostart,
        restart: match def.restart {
            Restart::Always => RestartPolicy::Always,
            Restart::OnFailure => RestartPolicy::OnFailure,
            Restart::Never => RestartPolicy::Never,
        },
        cwd: (!def.cwd.is_empty()).then(|| def.cwd.clone()),
        env: def.env.iter().cloned().collect(),
    }
}

fn process_def(record: ProcessRecord) -> ProcessDef {
    ProcessDef {
        name: record.name,
        cmd: record.cmd,
        autostart: record.autostart,
        restart: match record.restart {
            RestartPolicy::Always => Restart::Always,
            RestartPolicy::OnFailure => Restart::OnFailure,
            RestartPolicy::Never => Restart::Never,
        },
        cwd: record.cwd.unwrap_or_default(),
        env: record.env.into_iter().collect(),
    }
}

fn record_from_fields(id: String, fields: Fields) -> ProjectRecord {
    ProjectRecord {
        id,
        name: fields.name,
        group: fields.group,
        path: fields.path,
        preset: fields.preset,
        docroot: fields.docroot,
        php: fields.php,
        domains: fields.domains,
        tls: fields.tls,
        enabled: fields.enabled,
        local_port: fields.local_port,
        proxy_port: fields.proxy_port,
        ejected: fields.ejected,
        processes: fields.processes.iter().map(process_record).collect(),
        schedules: fields.schedules.iter().map(schedule_record).collect(),
    }
}

fn fields_from_record(record: ProjectRecord) -> Fields {
    Fields {
        name: record.name,
        group: record.group,
        path: record.path,
        preset: record.preset,
        docroot: record.docroot,
        php: record.php,
        domains: record.domains,
        tls: record.tls,
        enabled: record.enabled,
        local_port: record.local_port,
        proxy_port: record.proxy_port,
        ejected: record.ejected,
        processes: record.processes.into_iter().map(process_def).collect(),
        schedules: record.schedules.into_iter().map(schedule_def).collect(),
    }
}

fn schedule_record(def: &ScheduleDef) -> ScheduleRecord {
    ScheduleRecord {
        cron: def.cron.clone(),
        cmd: def.cmd.clone(),
    }
}

fn schedule_def(record: ScheduleRecord) -> ScheduleDef {
    ScheduleDef {
        cron: record.cron,
        cmd: record.cmd,
    }
}
