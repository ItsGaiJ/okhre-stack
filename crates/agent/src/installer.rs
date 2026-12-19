// SPDX-License-Identifier: GPL-3.0-or-later

//! Installs, updates, rolls back and removes slots, and registers the builds
//! the user placed under `bin/` by hand.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use okhre_core::config::{self, AppConfig};
use okhre_core::layout::Layout;
use okhre_core::plan;
use okhre_core::ports::{first_free, service_range, service_second_port};
use okhre_core::project::Project;
use okhre_core::provider::composer::{self as composer_pages, ComposerProvider};
use okhre_core::provider::mailpit::MailpitProvider;
use okhre_core::provider::mysql::{self as mysql_pages, MysqlProvider};
use okhre_core::provider::nginx::NginxProvider;
use okhre_core::provider::php::PhpProvider;
use okhre_core::provider::redis::RedisProvider;
use okhre_core::provider::rustfs::RustfsProvider;
use okhre_core::provider::{
    Artifact, Catalog, Fetched, FileName, Identified, Provider, ProviderError, Support, ZipLayout,
    sha256_hex,
};
use okhre_core::slots::{Patch, SlotError, SlotKey, SlotRecord, Slots, Source, Tool};
use okhre_core::time::rfc3339;
use okhre_core::version::{Slot, Version};
use okhre_core::xdebug;
use okhre_proto as proto;
use okhre_proto::{Warning, WarningCode};

use crate::doctor::{PHP_START_TIMEOUT, PhpStart};
use crate::download::{DownloadError, Http, hash_file, partial_path};
use crate::error::{AgentError, error_body};
use crate::events::{Event, ServiceState, Snapshot};
use crate::extract::{extract, remove_if_present};
use crate::process::Spawner;
use crate::signature::{FileCheck, Signature, SignatureError, Signed, StreamCheck, TrustedKey};
use crate::state::{StateSender, StateUpdate};
use crate::supervisor::Supervisor;
use crate::{composer, mysql, ports, setup, shim};

/// A fresh build's first run can wait while Windows scans it.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a probe killed after its timeout may take to let go of its files.
const PROBE_EXIT_WAIT: Duration = Duration::from_secs(10);

/// The installed slots, shared by the supervisor and the installer. Every
/// change is written to `run/state.json`.
#[derive(Clone)]
pub struct SlotStore {
    slots: Arc<Mutex<Slots>>,
    state: StateSender,
}

impl SlotStore {
    pub fn new(slots: Slots, state: StateSender) -> Self {
        let _ = state.send(StateUpdate::Slots(slots.clone()));
        SlotStore {
            slots: Arc::new(Mutex::new(slots)),
            state,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn snapshot(&self) -> Slots {
        self.lock().clone()
    }

    pub fn change<T>(&self, change: impl FnOnce(&mut Slots) -> T) -> T {
        let mut slots = self.lock();
        let result = change(&mut slots);
        let _ = self.state.send(StateUpdate::Slots(slots.clone()));
        result
    }
}

fn core_tool(tool: proto::Tool) -> Tool {
    match tool {
        proto::Tool::Php => Tool::Php,
        proto::Tool::Nginx => Tool::Nginx,
        proto::Tool::Mysql => Tool::Mysql,
        proto::Tool::Redis => Tool::Redis,
        proto::Tool::Mailpit => Tool::Mailpit,
        proto::Tool::Rustfs => Tool::Rustfs,
        proto::Tool::Composer => Tool::Composer,
    }
}

pub(crate) fn wire_tool(tool: Tool) -> proto::Tool {
    match tool {
        Tool::Php => proto::Tool::Php,
        Tool::Nginx => proto::Tool::Nginx,
        Tool::Mysql => proto::Tool::Mysql,
        Tool::Redis => proto::Tool::Redis,
        Tool::Mailpit => proto::Tool::Mailpit,
        Tool::Rustfs => proto::Tool::Rustfs,
        Tool::Composer => proto::Tool::Composer,
    }
}

pub(crate) fn provider(tool: Tool) -> &'static dyn Provider {
    match tool {
        Tool::Php => &PhpProvider,
        Tool::Nginx => &NginxProvider,
        Tool::Mysql => &MysqlProvider,
        Tool::Redis => &RedisProvider,
        Tool::Mailpit => &MailpitProvider,
        Tool::Rustfs => &RustfsProvider,
        Tool::Composer => &ComposerProvider,
    }
}

/// `8.4` (the newest patch of the slot) or an exact `8.4.29`; Composer's
/// current line is `2`.
fn parse_target(tool: Tool, input: &str) -> Result<(Slot, Option<Version>), AgentError> {
    let invalid = || AgentError::InvalidVersion {
        input: input.to_owned(),
    };
    if input.matches('.').count() >= 2 {
        let version: Version = input.parse().map_err(|_| invalid())?;
        Ok((tool.slot_of(version), Some(version)))
    } else {
        Ok((tool.parse_slot(input).map_err(|_| invalid())?, None))
    }
}

fn parse_key(tool: proto::Tool, slot: &str) -> Result<SlotKey, AgentError> {
    let tool = core_tool(tool);
    Ok(SlotKey {
        tool,
        slot: tool
            .parse_slot(slot)
            .map_err(|_| AgentError::InvalidVersion {
                input: slot.to_owned(),
            })?,
    })
}

/// A PHP slot serves the enabled projects that name it; the nginx slot that
/// runs serves them all.
fn projects_using(
    config: &AppConfig,
    projects: &[Project],
    slots: &Slots,
    key: SlotKey,
) -> Vec<String> {
    projects
        .iter()
        .filter(|project| project.enabled)
        .filter(|project| match key.tool {
            Tool::Php => project.php == Some(key.slot),
            Tool::Nginx => plan::nginx_slot(config, slots) == Some(key.slot),
            Tool::Mysql | Tool::Redis | Tool::Mailpit | Tool::Rustfs | Tool::Composer => false,
        })
        .map(|project| project.id.clone())
        .collect()
}

/// Whether the slot runs: its pool, the nginx that runs, or a service set
/// to run.
fn runs(config: &AppConfig, projects: &[Project], slots: &Slots, key: SlotKey) -> bool {
    match key.tool {
        Tool::Php => {
            config.php_settings(key.slot).run
                || !projects_using(config, projects, slots, key).is_empty()
        }
        Tool::Nginx => plan::nginx_slot(config, slots) == Some(key.slot),
        Tool::Mailpit | Tool::Rustfs => {
            config.single(key.tool).run
                && plan::single_slot(config, slots, key.tool) == Some(key.slot)
        }
        Tool::Mysql | Tool::Redis => config.service(key.tool, key.slot).run,
        Tool::Composer => false,
    }
}

/// The slot `update` must leave alone.
fn held(config: &AppConfig, key: SlotKey) -> bool {
    match key.tool {
        Tool::Php => config.php_settings(key.slot).hold,
        Tool::Nginx | Tool::Composer => false,
        _ => config.service(key.tool, key.slot).hold,
    }
}

/// The nginx, Mailpit or RustFS slot that runs.
fn selected(config: &AppConfig, slots: &Slots, key: SlotKey) -> bool {
    match key.tool {
        Tool::Nginx => plan::nginx_slot(config, slots) == Some(key.slot),
        Tool::Mailpit | Tool::Rustfs => {
            plan::single_slot(config, slots, key.tool) == Some(key.slot)
        }
        _ => false,
    }
}

/// Every port app.toml gives a MySQL, Redis, Mailpit or RustFS service.
fn service_ports(config: &AppConfig) -> HashSet<u16> {
    config
        .mysql
        .values()
        .chain(config.redis.values())
        .chain([&config.mailpit, &config.rustfs])
        .flat_map(|settings| [settings.port, settings.second_port])
        .flatten()
        .collect()
}

fn support_warning(tool: Tool, slot: Slot, support: Option<&Support>) -> Option<Warning> {
    let support = support?;
    if tool == Tool::Composer {
        return match support {
            Support::SecurityOnly { until } => Some(
                Warning::new(WarningCode::ComposerSecurityOnly)
                    .with("slot", slot.to_string())
                    .with("until", until.as_str()),
            ),
            _ => None,
        };
    }
    if tool == Tool::Mysql {
        let code = match support {
            Support::Innovation => WarningCode::MysqlInnovation,
            Support::EndOfLife { .. } => WarningCode::MysqlEndOfLife,
            _ => return None,
        };
        return Some(Warning::new(code).with("slot", slot.to_string()));
    }
    match support {
        Support::Active | Support::Innovation => None,
        Support::Unsupported => {
            Some(Warning::new(WarningCode::NginxUnsupported).with("slot", slot.to_string()))
        }
        Support::SecurityOnly { until } => Some(
            Warning::new(WarningCode::PhpSecurityOnly)
                .with("slot", slot.to_string())
                .with("until", until.as_str()),
        ),
        Support::EndOfLife { since } => Some(
            Warning::new(WarningCode::PhpEndOfLife)
                .with("slot", slot.to_string())
                .with("since", since.as_str()),
        ),
    }
}

/// The publisher's index names the zip; it must stay a plain file name.
fn safe_file_name(name: &str) -> anyhow::Result<&str> {
    let plain =
        !name.is_empty() && !name.contains(['/', '\\', ':', '\0']) && name != "." && name != "..";
    if plain {
        Ok(name)
    } else {
        Err(ProviderError::IndexInvalid {
            url: name.to_owned(),
            detail: "file name is not a plain name".to_owned(),
        }
        .into())
    }
}

/// Agent start: deletes the folders cleanup gave up and leftover `.partial`
/// files and folders.
pub fn clean_up(layout: &Layout, store: &SlotStore) {
    let doomed = store.change(|slots| slots.cleanup(SystemTime::now()));
    for doomed in doomed {
        let folder = layout.bin_dir(doomed.key.tool).join(&doomed.folder);
        match remove_if_present(&folder) {
            Ok(()) => tracing::info!(folder = %folder.display(), "deleted an old patch"),
            Err(err) => tracing::warn!(%err, "cannot delete an old patch"),
        }
    }
    // A MySQL slot's `before-` copy lives as long as the rollback it serves.
    let slots = store.snapshot();
    for (key, record) in slots.installed(Tool::Mysql) {
        let keep = record
            .previous
            .as_ref()
            .and(record.active)
            .map(|active| mysql::copy_before(layout, key.slot, active));
        let before = format!("{}.before-", key.slot);
        for copy in mysql::copies(layout, key.slot) {
            let stale = copy
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(&before));
            if stale && Some(&copy) != keep.as_ref() {
                match remove_if_present(&copy) {
                    Ok(()) => tracing::info!(copy = %copy.display(), "deleted an old data copy"),
                    Err(err) => tracing::warn!(%err, "cannot delete an old data copy"),
                }
            }
        }
    }
    let dirs = Tool::ALL
        .into_iter()
        .map(|tool| layout.bin_dir(tool))
        .chain([layout.downloads_dir()]);
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            if path.extension().is_none_or(|ext| ext != "partial") {
                continue;
            }
            let removed = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            match removed {
                Ok(()) => tracing::info!(path = %path.display(), "deleted a leftover .partial"),
                Err(err) => {
                    tracing::warn!(path = %path.display(), %err, "cannot delete a leftover .partial")
                }
            }
        }
    }
}

/// Runs the provider's probes in `folder` and reads what build it holds. A
/// Composer folder's phar runs with `php`, an installed PHP.
async fn identify(
    provider: &dyn Provider,
    folder: &Path,
    spawner: Spawner,
    php: Option<&Path>,
) -> anyhow::Result<Identified> {
    let probes: Vec<(std::path::PathBuf, Vec<String>, &Path)> = if provider.tool() == Tool::Composer
    {
        let phar = folder.join(composer_pages::PHAR);
        if !phar.is_file() {
            return Err(AgentError::BinaryNotFound {
                path: phar.display().to_string(),
            }
            .into());
        }
        let php = php.ok_or(AgentError::ToolNotInstalled { tool: Tool::Php })?;
        vec![(php.to_path_buf(), composer::probe_args(&phar), folder)]
    } else {
        provider
            .probes()
            .into_iter()
            .map(|probe| {
                let args = probe.args.iter().map(|arg| (*arg).to_owned()).collect();
                (folder.join(probe.exe), args, folder)
            })
            .collect()
    };
    let mut outputs = Vec::new();
    for (exe, args, cwd) in probes {
        if !exe.is_file() {
            return Err(AgentError::BinaryNotFound {
                path: exe.display().to_string(),
            }
            .into());
        }
        let mut command = spawner.command(&exe, &args, cwd);
        if provider.tool() == Tool::Composer {
            command.envs(composer::probe_env());
        }
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let child = command
            .spawn()
            .with_context(|| format!("cannot run {}", exe.display()))?;
        let watch = child.id().and_then(|pid| {
            okhre_platform::launch::ProcessWatch::open(pid)
                .ok()
                .flatten()
        });
        let output = match tokio::time::timeout(PROBE_TIMEOUT, child.wait_with_output()).await {
            Ok(output) => output.with_context(|| format!("cannot run {}", exe.display()))?,
            Err(_) => {
                // Dropping the child killed it; its files stay held until it
                // has exited, and the caller deletes the folder next.
                if let Some(watch) = watch {
                    let _ = tokio::task::spawn_blocking(move || watch.wait(PROBE_EXIT_WAIT)).await;
                }
                return Err(AgentError::BinaryNotIdentified {
                    folder: folder.display().to_string(),
                    detail: format!("{} did not exit", exe.display()),
                }
                .into());
            }
        };
        if let Some(code) = output.status.code()
            && spawner.platform.is_missing_dll_exit(code)
        {
            return Err(AgentError::VcRuntimeMissing {
                path: exe.display().to_string(),
            }
            .into());
        }
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        outputs.push(text);
    }
    provider.identify(&outputs).map_err(|err| match err {
        ProviderError::NotIdentified { detail } => AgentError::BinaryNotIdentified {
            folder: folder.display().to_string(),
            detail,
        }
        .into(),
        other => other.into(),
    })
}

/// Forgets patches whose folder is gone, then registers every folder under
/// `bin/<tool>/` not known yet as a manual patch. Folders that do not
/// identify are returned with their error.
pub async fn rescan(layout: &Layout, spawner: Spawner, store: &SlotStore) -> proto::Rescanned {
    let mut result = proto::Rescanned {
        added: Vec::new(),
        unidentified: Vec::new(),
    };
    for tool in Tool::ALL {
        rescan_tool(layout, spawner, store, tool, &mut result).await;
    }
    result
}

async fn rescan_tool(
    layout: &Layout,
    spawner: Spawner,
    store: &SlotStore,
    tool: Tool,
    result: &mut proto::Rescanned,
) {
    let bin = layout.bin_dir(tool);
    let gone = store.change(|slots| slots.forget_missing(tool, |folder| bin.join(folder).is_dir()));
    for (key, version) in gone {
        tracing::warn!(slot = %key, %version, "patch folder is gone; forgotten");
    }

    let mut folders: Vec<String> = std::fs::read_dir(&bin)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().is_dir())
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| !name.ends_with(".partial"))
                .collect()
        })
        .unwrap_or_default();
    folders.sort();

    for folder in folders {
        if store.snapshot().knows_folder(tool, &folder) {
            continue;
        }
        let php = composer::probe_php(layout, &store.snapshot());
        let found = identify(provider(tool), &bin.join(&folder), spawner, php.as_deref()).await;
        let registered = match found {
            Ok(found) => {
                let mut patch = Patch::manual(&folder, found.version);
                patch.compiler = found.compiler;
                store
                    .change(|slots| slots.register(tool, found.version, patch))
                    .map(|key| (key, found.version))
                    .map_err(anyhow::Error::from)
            }
            Err(err) => Err(err),
        };
        match registered {
            Ok((key, version)) => {
                tracing::info!(slot = %key, %version, %folder, "registered a manual patch");
                result.added.push(proto::PatchFound {
                    tool: wire_tool(tool),
                    slot: key.slot.to_string(),
                    version: version.to_string(),
                    folder,
                });
            }
            Err(err) => {
                tracing::warn!(%folder, "{err:#}");
                result.unidentified.push(proto::Unidentified {
                    tool: wire_tool(tool),
                    folder,
                    error: error_body(&err),
                });
            }
        }
    }
}

pub struct Installer {
    layout: Layout,
    spawner: Spawner,
    store: SlotStore,
    supervisor: Arc<Supervisor>,
    /// One install, update, rollback, remove or rescan at a time.
    busy: tokio::sync::Mutex<()>,
    unidentified: Mutex<Vec<proto::Unidentified>>,
    /// From the last index fetch of each tool, for the warnings of `slot.list`.
    support: Mutex<BTreeMap<Tool, BTreeMap<Slot, Support>>>,
}

impl Installer {
    pub fn new(
        layout: Layout,
        spawner: Spawner,
        store: SlotStore,
        supervisor: Arc<Supervisor>,
        unidentified: Vec<proto::Unidentified>,
    ) -> Self {
        Installer {
            layout,
            spawner,
            store,
            supervisor,
            busy: tokio::sync::Mutex::new(()),
            unidentified: Mutex::new(unidentified),
            support: Mutex::new(BTreeMap::new()),
        }
    }

    fn unidentified(&self) -> MutexGuard<'_, Vec<proto::Unidentified>> {
        self.unidentified
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn support(&self) -> MutexGuard<'_, BTreeMap<Tool, BTreeMap<Slot, Support>>> {
        self.support.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn emit(&self, event: Event) {
        let _ = self.supervisor.events().send(event);
    }

    fn changed(&self, key: SlotKey) {
        self.emit(Event::SlotChanged {
            tool: wire_tool(key.tool),
            slot: key.slot.to_string(),
        });
    }

    /// The slot runs, or should: a service started by hand counts too.
    async fn used(&self, key: SlotKey) -> bool {
        runs(
            &self.supervisor.config().await,
            &self.supervisor.projects().await,
            &self.store.snapshot(),
            key,
        ) || self.supervisor.tool_is_up(key)
    }

    pub async fn list(&self, tool: proto::Tool) -> anyhow::Result<proto::SlotList> {
        let tool = core_tool(tool);
        let config = self.supervisor.config().await;
        let projects = self.supervisor.projects().await;
        let slots = self.store.snapshot();
        let support = self.support().get(&tool).cloned().unwrap_or_default();
        let mut infos: Vec<proto::SlotInfo> = slots
            .0
            .iter()
            .filter(|(key, _)| key.tool == tool)
            .map(|(key, record)| {
                slot_info(
                    *key,
                    record,
                    &config,
                    &projects,
                    &slots,
                    support.get(&key.slot),
                )
            })
            .collect();
        if tool == Tool::Php {
            for slot in plan::php_slots(&config, &projects) {
                let key = SlotKey { tool, slot };
                if slots.active_folder(key).is_none() {
                    let mut info = slot_info(
                        key,
                        &SlotRecord::default(),
                        &config,
                        &projects,
                        &slots,
                        None,
                    );
                    info.warnings.push(
                        Warning::new(WarningCode::SlotNotInstalled).with("slot", slot.to_string()),
                    );
                    infos.push(info);
                }
            }
        }
        infos.sort_by(|a, b| a.slot.cmp(&b.slot));
        infos.dedup_by(|a, b| a.slot == b.slot);
        let unidentified = self
            .unidentified()
            .iter()
            .filter(|found| core_tool(found.tool) == tool)
            .cloned()
            .collect();
        Ok(proto::SlotList {
            slots: infos,
            unidentified,
        })
    }

    pub async fn available(&self, tool: proto::Tool) -> anyhow::Result<proto::Available> {
        let provider = provider(core_tool(tool));
        let catalog = self.catalog(provider).await?;
        let slots = self.store.snapshot();
        let versions = catalog
            .artifacts
            .iter()
            .map(|artifact| {
                let key = SlotKey {
                    tool: provider.tool(),
                    slot: provider.tool().slot_of(artifact.version),
                };
                proto::AvailableVersion {
                    version: artifact.version.to_string(),
                    slot: key.slot.to_string(),
                    verified: artifact.checkable(),
                    installed: slots
                        .get(key)
                        .is_some_and(|record| record.patches.contains_key(&artifact.version)),
                }
            })
            .collect();
        let branches = catalog
            .support
            .iter()
            .rev()
            .map(|(slot, support)| {
                let (state, date) = match support {
                    Support::Active => ("active", None),
                    Support::SecurityOnly { until } => ("security_only", Some(until.clone())),
                    // MySQL's pages give no date.
                    Support::EndOfLife { since } => {
                        ("end_of_life", Some(since.clone()).filter(|d| !d.is_empty()))
                    }
                    Support::Unsupported => ("unsupported", None),
                    Support::Innovation => ("innovation", None),
                };
                proto::BranchInfo {
                    slot: slot.to_string(),
                    support: state.to_owned(),
                    date,
                }
            })
            .collect();
        Ok(proto::Available {
            tool,
            versions,
            branches,
        })
    }

    pub async fn install(
        &self,
        params: proto::SlotInstall,
    ) -> anyhow::Result<proto::SlotInstalled> {
        if let Some(file) = &params.file {
            return self
                .install_file(params.tool, Path::new(file), params.unverified)
                .await;
        }
        let tool = core_tool(params.tool);
        let provider = provider(tool);
        let target = params
            .version
            .as_deref()
            .map(|input| parse_target(tool, input))
            .transpose()?;
        let _busy = self.busy.lock().await;
        let catalog = self.catalog(provider).await?;
        let not_found = || AgentError::VersionNotFound {
            tool,
            version: params.version.clone().unwrap_or_default(),
        };
        let (slot, exact) = match target {
            Some(target) => target,
            None => (provider.default_slot(&catalog).ok_or_else(not_found)?, None),
        };
        let artifact = catalog
            .pick_in(tool, slot, exact)
            .ok_or_else(not_found)?
            .clone();
        let version = artifact.version;
        let key = SlotKey {
            tool,
            slot: tool.slot_of(version),
        };
        if self
            .store
            .snapshot()
            .get(key)
            .is_some_and(|record| record.patches.contains_key(&version))
        {
            return Err(SlotError::VersionAlreadyInstalled { key, version }.into());
        }
        let patch = self.fetch(provider, &artifact, params.unverified).await?;
        let warnings = support_warning(key.tool, key.slot, catalog.support.get(&key.slot))
            .into_iter()
            .collect();
        self.register(key, version, patch, warnings).await
    }

    /// Records an installed patch, gives a new service its ports and starts
    /// what now runs from it.
    async fn register(
        &self,
        key: SlotKey,
        version: Version,
        patch: Patch,
        warnings: Vec<Warning>,
    ) -> anyhow::Result<proto::SlotInstalled> {
        let verified = patch.verified;
        let active = self.store.change(|slots| -> Result<bool, SlotError> {
            slots.register(key.tool, version, patch)?;
            Ok(slots.get(key).and_then(|record| record.active) == Some(version))
        })?;
        self.changed(key);
        tracing::info!(slot = %key, %version, active, "installed");
        if key.tool.is_service() {
            self.assign_ports(key).await?;
        }
        if active && (self.used(key).await || key.tool.is_service()) {
            self.supervisor.reapply().await?;
        }
        Ok(proto::SlotInstalled {
            tool: wire_tool(key.tool),
            slot: key.slot.to_string(),
            version: version.to_string(),
            verified,
            active,
            warnings,
        })
    }

    /// `slot.install { file }`: a zip the user downloaded, named as its
    /// publisher names it. It is copied into `downloads/` and checked against
    /// the index like a download; the user's file is left where it is.
    async fn install_file(
        &self,
        tool: proto::Tool,
        file: &Path,
        unverified: bool,
    ) -> anyhow::Result<proto::SlotInstalled> {
        let tool = core_tool(tool);
        let provider = provider(tool);
        let not_recognized = || AgentError::FileNotRecognized {
            tool,
            file: file.display().to_string(),
        };
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(not_recognized)?;
        let named = provider.file_name(name).ok_or_else(not_recognized)?;
        if !file.is_file() {
            return Err(anyhow::anyhow!("{} is not a file", file.display()));
        }
        if tool == Tool::Composer {
            return self.install_phar_file(file, unverified).await;
        }
        let _busy = self.busy.lock().await;
        let downloads = self.layout.downloads_dir();
        std::fs::create_dir_all(&downloads)
            .with_context(|| format!("cannot create {}", downloads.display()))?;
        let zip = downloads.join(safe_file_name(name)?);
        let partial = partial_path(&zip);
        tokio::fs::copy(file, &partial)
            .await
            .with_context(|| format!("cannot copy {} to {}", file.display(), partial.display()))?;
        std::fs::rename(&partial, &zip)
            .with_context(|| format!("cannot write {}", zip.display()))?;
        let catalog = match self.catalog(provider).await {
            Ok(catalog) => catalog,
            Err(err) => {
                tracing::warn!("{err:#}; the file is checked against nothing");
                Catalog::default()
            }
        };
        let checked = match named {
            FileName::Version(version) if tool == Tool::Mysql => {
                self.check_signed_file(tool, &catalog, file, &zip, version, unverified)
                    .await
            }
            _ => check_hashed_file(tool, &catalog, name, &zip, named, unverified).await,
        };
        let (expected, verified, sha256) = match checked {
            Ok(checked) => checked,
            Err(err) => {
                let _ = std::fs::remove_file(&zip);
                return Err(err);
            }
        };
        let (version, mut patch) = self.unpack(provider, &zip, expected).await?;
        patch.sha256 = Some(sha256_hex(&sha256));
        patch.verified = verified;
        let key = SlotKey {
            tool,
            slot: tool.slot_of(version),
        };
        let warnings = support_warning(key.tool, key.slot, catalog.support.get(&key.slot))
            .into_iter()
            .collect();
        self.register(key, version, patch, warnings).await
    }

    /// Installs the newest patch next to the active one and switches to it.
    /// When a member of the slot's pool does not reach `running`, the old
    /// patch is made active again and the new folder is kept until the next
    /// start.
    pub async fn update(&self, params: proto::SlotParams) -> anyhow::Result<proto::SlotUpdated> {
        let key = parse_key(params.tool, &params.slot)?;
        let provider = provider(key.tool);
        let _busy = self.busy.lock().await;
        let before = self
            .store
            .snapshot()
            .get(key)
            .cloned()
            .ok_or(SlotError::SlotNotFound { key })?;
        let config = self.supervisor.config().await;
        if held(&config, key) {
            return Err(AgentError::SlotOnHold {
                tool: key.tool,
                slot: key.slot,
            }
            .into());
        }
        let catalog = self.catalog(provider).await?;
        let warnings: Vec<Warning> =
            support_warning(key.tool, key.slot, catalog.support.get(&key.slot))
                .into_iter()
                .collect();
        let artifact = catalog
            .pick_in(key.tool, key.slot, None)
            .ok_or_else(|| AgentError::VersionNotFound {
                tool: key.tool,
                version: key.slot.to_string(),
            })?
            .clone();
        let to = artifact.version;
        let from = before.active;
        let result = |updated| proto::SlotUpdated {
            tool: params.tool,
            slot: key.slot.to_string(),
            from: from.map(|v| v.to_string()),
            to: to.to_string(),
            updated,
            warnings: warnings.clone(),
        };
        if from == Some(to) {
            return Ok(result(false));
        }
        let data = self.layout.data_dir(key);
        let keeps_data = key.tool == Tool::Mysql && has_files(&data);
        if keeps_data {
            self.check_room(&data).await?;
        }
        if !before.patches.contains_key(&to) {
            let patch = self.fetch(provider, &artifact, params.unverified).await?;
            self.store
                .change(|slots| slots.register(key.tool, to, patch))?;
        }
        let was_up = self.supervisor.tool_is_up(key);
        let copy = if keeps_data {
            match self.save_data(key, to, &data).await {
                Ok(copy) => Some(copy),
                Err(err) => {
                    if was_up {
                        self.start_again(key).await;
                    }
                    return Err(err);
                }
            }
        } else {
            None
        };
        self.store
            .change(|slots| slots.activate(key, to, SystemTime::now()))?;

        if let Some(service) = self.restart_and_check(key, true, was_up).await {
            if let Some(copy) = copy {
                self.supervisor.stop_tool(key).await;
                let aside = mysql::set_aside_failed(&self.layout, key.slot, to);
                match blocking(move || mysql::restore(&data, &copy, &aside)).await {
                    Ok(()) => tracing::info!(slot = %key, "data put back"),
                    Err(err) => tracing::error!(slot = %key, "cannot put the data back: {err:#}"),
                }
            }
            self.store
                .change(|slots| slots.restore_after_failed_update(key, before, to));
            if let Err(err) = self.supervisor.reapply().await {
                tracing::error!(slot = %key, "cannot start the old patch again: {err:#}");
            }
            if key.tool.is_service() && was_up {
                self.start_again(key).await;
            }
            self.changed(key);
            let from = from.map(|v| v.to_string()).unwrap_or_default();
            tracing::warn!(slot = %key, %from, %to, %service, "slot_update_rolled_back");
            self.emit(Event::SlotUpdateRolledBack {
                tool: params.tool,
                slot: key.slot.to_string(),
                from: from.clone(),
                to: to.to_string(),
                service: service.clone(),
            });
            return Err(AgentError::SlotUpdateRolledBack {
                tool: key.tool,
                slot: key.slot,
                from,
                to: to.to_string(),
                service,
            }
            .into());
        }
        self.changed(key);
        tracing::info!(
            slot = %key,
            from = %from.map_or_else(|| "-".to_owned(), |v| v.to_string()),
            %to,
            "slot_updated"
        );
        self.emit(Event::SlotUpdated {
            tool: params.tool,
            slot: key.slot.to_string(),
            from: from.map(|v| v.to_string()),
            to: to.to_string(),
        });
        Ok(result(true))
    }

    pub async fn rollback(
        &self,
        params: proto::SlotParams,
    ) -> anyhow::Result<proto::SlotRolledBack> {
        let key = parse_key(params.tool, &params.slot)?;
        let _busy = self.busy.lock().await;
        let now = SystemTime::now();
        // Checked on a copy first: the data is put back only for a rollback
        // that will happen.
        self.store.snapshot().rollback(key, now)?;
        let was_up = self.supervisor.tool_is_up(key);
        let active = self
            .store
            .snapshot()
            .get(key)
            .and_then(|record| record.active);
        if key.tool == Tool::Mysql
            && let Some(active) = active
        {
            let copy = mysql::copy_before(&self.layout, key.slot, active);
            if copy.is_dir() {
                self.supervisor.stop_tool(key).await;
                let data = self.layout.data_dir(key);
                let aside = mysql::set_aside_after(&self.layout, key.slot, active);
                if let Err(err) = blocking(move || mysql::restore(&data, &copy, &aside)).await {
                    if was_up {
                        self.start_again(key).await;
                    }
                    return Err(err);
                }
                tracing::info!(slot = %key, "data put back");
            } else {
                tracing::warn!(slot = %key, copy = %copy.display(), "no data copy; the data stays as it is");
            }
        }
        let (from, to) = self.store.change(|slots| -> Result<_, SlotError> {
            let from = slots.get(key).and_then(|record| record.active);
            Ok((from, slots.rollback(key, now)?))
        })?;
        self.changed(key);
        if let Some(service) = self.restart_and_check(key, false, was_up).await {
            tracing::warn!(slot = %key, %service, "the rolled-back patch does not run");
        }
        Ok(proto::SlotRolledBack {
            tool: params.tool,
            slot: key.slot.to_string(),
            from: from.map(|v| v.to_string()).unwrap_or_default(),
            to: to.to_string(),
        })
    }

    /// Refused while an enabled project uses the slot. Manual folders stay on disk, so the
    /// next rescan registers them again unless the user deletes them.
    pub async fn remove(&self, params: proto::SlotParams) -> anyhow::Result<proto::SlotRemoved> {
        let key = parse_key(params.tool, &params.slot)?;
        let _busy = self.busy.lock().await;
        let projects = projects_using(
            &self.supervisor.config().await,
            &self.supervisor.projects().await,
            &self.store.snapshot(),
            key,
        );
        if !projects.is_empty() {
            return Err(AgentError::SlotInUse {
                tool: key.tool,
                slot: key.slot,
                projects,
            }
            .into());
        }
        let running = self.used(key).await;
        let config = self.supervisor.config().await;
        let pinned = key.tool == Tool::Nginx && config.nginx.slot == Some(key.slot);
        let php_default = key.tool == Tool::Php && config.php_default == Some(key.slot);
        let removed = self.store.change(|slots| slots.remove(key))?;
        // Left in app.toml, the key would name a slot that no longer exists.
        if pinned {
            match self.write_nginx_slot(None).await {
                Ok(()) => tracing::info!(slot = %key.slot, "cleared [nginx] slot"),
                Err(err) => tracing::warn!(slot = %key, "cannot clear [nginx] slot: {err:#}"),
            }
        }
        if php_default {
            match self
                .edit_config(|text| config::with_php_default(text, None))
                .await
            {
                Ok(()) => tracing::info!(slot = %key.slot, "cleared [php] default"),
                Err(err) => tracing::warn!(slot = %key, "cannot clear [php] default: {err:#}"),
            }
        }
        // An nginx that runs without projects is stopped first: its folder
        // cannot be deleted while nginx.exe runs from it. A service is
        // forgotten even when stopped.
        if (running || key.tool.is_service())
            && let Err(err) = self.supervisor.reapply().await
        {
            tracing::warn!(slot = %key, "{err:#}");
        }
        let bin = self.layout.bin_dir(key.tool);
        let mut deleted = Vec::new();
        for doomed in removed.delete {
            match remove_if_present(&bin.join(&doomed.folder)) {
                Ok(()) => deleted.push(doomed.folder),
                Err(err) => tracing::warn!(%err, "cannot delete a patch folder"),
            }
        }
        let mut warnings = Vec::new();
        if !removed.kept.is_empty() {
            let paths: Vec<String> = removed
                .kept
                .iter()
                .map(|folder| bin.join(folder).display().to_string())
                .collect();
            warnings.push(Warning::new(WarningCode::ManualFoldersKept).with("paths", paths));
        }
        // Mailpit's and RustFS's data is shared by their slots.
        let shared =
            key.tool.single() && self.store.snapshot().installed(key.tool).next().is_some();
        let data = self.layout.data_dir(key);
        if key.tool.is_service() && !shared && data.exists() {
            if params.delete_data {
                remove_if_present(&data)?;
                tracing::info!(data = %data.display(), "deleted the data folder");
                deleted.push(data.display().to_string());
                if key.tool == Tool::Mysql {
                    for copy in mysql::copies(&self.layout, key.slot) {
                        remove_if_present(&copy)?;
                        tracing::info!(copy = %copy.display(), "deleted a data copy");
                        deleted.push(copy.display().to_string());
                    }
                }
            } else {
                warnings.push(
                    Warning::new(WarningCode::DataKept).with("path", data.display().to_string()),
                );
            }
        }
        self.changed(key);
        tracing::info!(slot = %key, ?deleted, "removed");
        Ok(proto::SlotRemoved {
            tool: params.tool,
            slot: key.slot.to_string(),
            deleted,
            warnings,
        })
    }

    /// Writes `[nginx] slot` into app.toml and applies it, so nginx runs
    /// from that slot. The file is put back when nginx does not start.
    pub async fn use_nginx(&self, slot: &str) -> anyhow::Result<proto::NginxSelected> {
        let key = parse_key(proto::Tool::Nginx, slot)?;
        let _busy = self.busy.lock().await;
        let slots = self.store.snapshot();
        if slots.active_folder(key).is_none() {
            return Err(SlotError::SlotNotFound { key }.into());
        }
        let previous = plan::nginx_slot(&self.supervisor.config().await, &slots);
        self.write_nginx_slot(Some(key.slot)).await?;
        for slot in previous.into_iter().chain([key.slot]) {
            self.changed(SlotKey {
                tool: key.tool,
                slot,
            });
        }
        tracing::info!(
            slot = %key.slot,
            previous = %previous.map_or_else(|| "-".to_owned(), |slot| slot.to_string()),
            "nginx_selected"
        );
        Ok(proto::NginxSelected {
            slot: key.slot.to_string(),
            previous: previous
                .filter(|previous| *previous != key.slot)
                .map(|previous| previous.to_string()),
        })
    }

    /// Sets or removes `[nginx] slot` in app.toml and applies it.
    async fn write_nginx_slot(&self, slot: Option<Slot>) -> anyhow::Result<()> {
        self.edit_config(|text| config::with_nginx_slot(text, slot))
            .await
    }

    pub fn root(&self) -> &Path {
        self.layout.root()
    }

    pub fn slots(&self) -> Slots {
        self.store.snapshot()
    }

    pub fn supervisor(&self) -> &Supervisor {
        &self.supervisor
    }

    /// `php-cgi -v` in each installed PHP, for `doctor.run`.
    pub async fn php_runtime(&self) -> Vec<(Slot, PhpStart)> {
        let slots = self.store.snapshot();
        let dirs: Vec<(Slot, std::path::PathBuf)> = slots
            .installed(Tool::Php)
            .filter_map(|(key, _)| {
                let folder = slots.active_folder(key)?;
                Some((key.slot, self.layout.bin_dir(Tool::Php).join(folder)))
            })
            .collect();
        let mut out = Vec::new();
        for (slot, dir) in dirs {
            let exe = dir.join("php-cgi.exe");
            let status = self
                .spawner
                .command(&exe, &["-v".to_owned()], &dir)
                .status();
            let start = match tokio::time::timeout(PHP_START_TIMEOUT, status).await {
                Ok(Ok(status)) if status.success() => PhpStart::Runs,
                Ok(Ok(status))
                    if status
                        .code()
                        .is_some_and(|code| self.spawner.platform.is_missing_dll_exit(code)) =>
                {
                    PhpStart::RuntimeMissing
                }
                _ => PhpStart::Failed,
            };
            out.push((slot, start));
        }
        out
    }

    /// `shim.status`.
    pub async fn shim_status(&self) -> anyhow::Result<proto::ShimInfo> {
        let layout = self.layout.clone();
        let php_default = self.supervisor.config().await.php_default;
        blocking(move || shim::status(&layout, php_default)).await
    }

    /// `shim.set`: the shim in the user's `Path`, or out of it.
    pub async fn shim_set(&self, on: bool) -> anyhow::Result<proto::ShimInfo> {
        let layout = self.layout.clone();
        blocking(move || shim::set(&layout, on)).await?;
        self.shim_status().await
    }

    /// `php.set_default`: `[php] default`, an installed version, or None.
    pub async fn set_php_default(
        &self,
        params: proto::PhpSetDefault,
    ) -> anyhow::Result<proto::PhpDefault> {
        let _busy = self.busy.lock().await;
        let slot = match params.slot.as_deref() {
            Some(text) => {
                let key = parse_key(proto::Tool::Php, text)?;
                if self.store.snapshot().active_folder(key).is_none() {
                    return Err(SlotError::SlotNotFound { key }.into());
                }
                Some(key.slot)
            }
            None => None,
        };
        self.edit_config(|text| config::with_php_default(text, slot))
            .await?;
        let slot = slot.map(|slot| slot.to_string());
        tracing::info!(slot = slot.as_deref().unwrap_or("-"), "php_default_set");
        Ok(proto::PhpDefault { slot })
    }

    /// `php.set_pool`: writes the settings into `[php."X.Y"]` and applies
    /// them without restarting the version.
    pub async fn set_pool(&self, params: proto::PhpSetPool) -> anyhow::Result<proto::PoolSettings> {
        let _busy = self.busy.lock().await;
        let slot = parse_key(proto::Tool::Php, &params.slot)?.slot;
        let change = config::PoolChange {
            min: params.min,
            max: params.max,
            idle: params.idle,
            run: params.run,
        };
        self.edit_config(|text| config::with_php_pool(text, slot, change).map(|(text, _)| text))
            .await?;
        let settings = self.supervisor.config().await.php_settings(slot);
        tracing::info!(%slot, min = settings.min, max = settings.max, idle = settings.idle, run = settings.run, "pool_set");
        Ok(pool_settings(settings))
    }

    /// `php.xdebug`: on uses the newest Xdebug already under
    /// `bin/pecl/xdebug/` for the version's minor and compiler, else
    /// downloads one; off keeps the DLL for next time. The version's
    /// processes restart once their current request ends.
    pub async fn set_xdebug(&self, params: proto::PhpXdebug) -> anyhow::Result<proto::XdebugSet> {
        let _busy = self.busy.lock().await;
        let key = parse_key(proto::Tool::Php, &params.slot)?;
        let record = self
            .store
            .snapshot()
            .get(key)
            .cloned()
            .ok_or(SlotError::SlotNotFound { key })?;
        let (folder, downloaded) = if params.enabled {
            let compiler = self.php_compiler(key, &record).await?;
            match self.local_xdebug(key.slot, compiler.as_deref()) {
                Some(folder) => (Some(folder), false),
                None => {
                    let folder = self
                        .download_xdebug(key.slot, compiler, params.unverified)
                        .await?;
                    (Some(folder), true)
                }
            }
        } else {
            (None, false)
        };
        let version = folder
            .as_deref()
            .and_then(xdebug::folder_version)
            .map(|version| version.to_string());
        self.store
            .change(|slots| slots.set_xdebug(key, folder.clone()))?;
        self.changed(key);
        tracing::info!(slot = %key.slot, xdebug = ?folder, "xdebug_set");
        let running = self.used(key).await;
        if running {
            self.supervisor.reapply().await?;
        }
        Ok(proto::XdebugSet {
            slot: key.slot.to_string(),
            enabled: params.enabled,
            version,
            downloaded,
            running,
        })
    }

    /// The active patch's compiler, recorded at install, else asked of its
    /// `php.exe`; None when even that does not say.
    async fn php_compiler(
        &self,
        key: SlotKey,
        record: &SlotRecord,
    ) -> anyhow::Result<Option<String>> {
        let active = record.active.ok_or(SlotError::SlotNotFound { key })?;
        let patch = record
            .patches
            .get(&active)
            .ok_or(SlotError::VersionNotFound {
                key,
                version: active,
            })?;
        if patch.compiler.is_some() {
            return Ok(patch.compiler.clone());
        }
        let folder = self
            .layout
            .bin_dir(Tool::Php)
            .join(patch.folder_name(active));
        Ok(identify(&PhpProvider, &folder, self.spawner, None)
            .await?
            .compiler)
    }

    fn local_xdebug(&self, slot: Slot, compiler: Option<&str>) -> Option<String> {
        let compiler = compiler?;
        let entries = std::fs::read_dir(self.layout.xdebug_dir()).ok()?;
        let folders: Vec<String> = entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|folder| {
                self.layout
                    .xdebug_dir()
                    .join(folder)
                    .join(xdebug::DLL)
                    .is_file()
            })
            .collect();
        xdebug::newest_folder(folders.iter().map(String::as_str), slot, compiler)
            .map(|(_, folder)| folder.to_owned())
    }

    /// The newest stable Xdebug php.net built for the version: release
    /// folders are listed newest first until one holds its zip, which is
    /// downloaded, extracted to `bin/pecl/xdebug/<folder>/` and loaded once
    /// into the version's `php.exe`.
    async fn download_xdebug(
        &self,
        slot: Slot,
        compiler: Option<String>,
        unverified: bool,
    ) -> anyhow::Result<String> {
        let not_available = || AgentError::XdebugNotAvailable {
            slot,
            compiler: compiler.clone(),
        };
        let compiler = compiler.as_deref().ok_or_else(not_available)?;
        let http = Http::new()?;
        let listing = http
            .text(xdebug::RELEASES)
            .await
            .map_err(|err| refused(Tool::Php, None, err))?;
        let mut found = None;
        for version in xdebug::releases(&listing) {
            let url = xdebug::release_url(version);
            let folder = http
                .text(&url)
                .await
                .map_err(|err| refused(Tool::Php, None, err))?;
            let name = xdebug::zip_name(version, slot, compiler);
            if xdebug::lists(&folder, &name) {
                found = Some((version, format!("{url}{name}"), name));
                break;
            }
        }
        let (version, url, name) = found.ok_or_else(not_available)?;
        if !unverified {
            return Err(AgentError::XdebugUnverified {
                version: version.to_string(),
            }
            .into());
        }
        let downloads = self.layout.downloads_dir();
        std::fs::create_dir_all(&downloads)
            .with_context(|| format!("cannot create {}", downloads.display()))?;
        let zip = downloads.join(safe_file_name(&name)?);
        tracing::info!(%url, "downloading");
        let sha256 = http
            .download(&url, &zip, None, |_, _| {}, |_| {})
            .await
            .map_err(|err| refused(Tool::Php, None, err))?;
        tracing::info!(%version, sha256 = %sha256_hex(&sha256), "downloaded xdebug, unverified");
        let folder_name = xdebug::folder_name(version, slot, compiler);
        let folder = self.layout.xdebug_dir().join(&folder_name);
        let partial = self
            .layout
            .xdebug_dir()
            .join(format!("{folder_name}.partial"));
        remove_if_present(&partial)?;
        let (from, into) = (zip.clone(), partial.clone());
        tokio::task::spawn_blocking(move || extract(&from, &into, ZipLayout::FilesAtTop)).await??;
        let placed = match self.check_xdebug(slot, &partial.join(xdebug::DLL)).await {
            Ok(()) => {
                remove_if_present(&folder)?;
                std::fs::rename(&partial, &folder)
                    .with_context(|| format!("cannot write {}", folder.display()))
            }
            Err(err) => Err(err),
        };
        let _ = std::fs::remove_file(&zip);
        if let Err(err) = placed {
            let _ = tokio::task::spawn_blocking(move || remove_retrying(&partial)).await;
            return Err(err);
        }
        Ok(folder_name)
    }

    /// Loads `dll` into the version's `php.exe` once, with no php.ini.
    async fn check_xdebug(&self, slot: Slot, dll: &Path) -> anyhow::Result<()> {
        let key = SlotKey {
            tool: Tool::Php,
            slot,
        };
        let php_dir = self
            .store
            .snapshot()
            .active_folder(key)
            .map(|folder| self.layout.bin_dir(Tool::Php).join(folder))
            .ok_or(SlotError::SlotNotFound { key })?;
        let php = php_dir.join("php.exe");
        let args = [
            "-n".to_owned(),
            "-d".to_owned(),
            format!("zend_extension={}", dll.display()),
            "-r".to_owned(),
            "echo extension_loaded('xdebug') ? 'xdebug_loaded' : 'xdebug_missing';".to_owned(),
        ];
        let mut command = self.spawner.command(&php, &args, &php_dir);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let output = tokio::time::timeout(PROBE_TIMEOUT, command.output())
            .await
            .map_err(|_| anyhow::anyhow!("{} did not exit", php.display()))?
            .with_context(|| format!("cannot run {}", php.display()))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.contains("xdebug_loaded") {
            return Ok(());
        }
        let mut detail = stdout.trim().to_owned();
        detail.push_str(String::from_utf8_lossy(&output.stderr).trim());
        Err(AgentError::BinaryNotIdentified {
            folder: dll.display().to_string(),
            detail: format!("PHP {slot} does not load it: {detail}"),
        }
        .into())
    }

    /// `service.set_run`: writes `run` into app.toml, then starts or stops
    /// the service, also when `run` was already so.
    pub async fn set_run(&self, params: proto::ServiceSetRun) -> anyhow::Result<Snapshot> {
        let tool = core_tool(params.tool);
        if tool == Tool::Nginx {
            return Err(AgentError::InvalidParams {
                reason: "no_run_switch",
            }
            .into());
        }
        let _busy = self.busy.lock().await;
        let slots = self.store.snapshot();
        let config = self.supervisor.config().await;
        let slot = match &params.slot {
            Some(slot) => parse_key(params.tool, slot)?.slot,
            None if tool.single() => plan::single_slot(&config, &slots, tool)
                .ok_or(AgentError::ServiceNotInstalled { tool, slot: None })?,
            None => only_slot(&slots, tool)?,
        };
        let key = SlotKey { tool, slot };
        if slots.active_folder(key).is_none() {
            return Err(AgentError::ServiceNotInstalled {
                tool,
                slot: Some(slot),
            }
            .into());
        }
        let run = Some(params.run);
        match tool {
            Tool::Php => {
                let change = config::PoolChange {
                    run,
                    ..config::PoolChange::default()
                };
                self.edit_config(|text| {
                    config::with_php_pool(text, slot, change).map(|(text, _)| text)
                })
                .await?;
            }
            _ => {
                self.assign_ports(key).await?;
                let change = config::ServiceChange {
                    run,
                    port: None,
                    second_port: None,
                };
                self.edit_config(|text| config::with_service(text, tool, slot, change))
                    .await?;
            }
        }
        tracing::info!(slot = %key, run = params.run, "run_set");
        self.changed(key);
        self.supervisor.set_running(key, params.run).await
    }

    /// Gives a MySQL, Redis, Mailpit or RustFS slot the first free port of
    /// its range (and its second port) when app.toml has none yet. A port
    /// once written is never moved.
    async fn assign_ports(&self, key: SlotKey) -> anyhow::Result<()> {
        let Some(range) = service_range(key.tool) else {
            return Ok(());
        };
        let config = self.supervisor.config().await;
        let settings = config.service(key.tool, key.slot);
        let second = service_second_port(key.tool);
        if settings.port.is_some() && (second.is_none() || settings.second_port.is_some()) {
            return Ok(());
        }
        let taken = service_ports(&config);
        let mut port = settings.port;
        if port.is_none() {
            for candidate in range.clone() {
                if !taken.contains(&candidate) && ports::is_free(candidate).await {
                    port = Some(candidate);
                    break;
                }
            }
        }
        // Every port is held: the first one Okhre has not given, which fails
        // the start with port_in_use naming its holder.
        let port = port.or_else(|| first_free(range.clone(), |port| taken.contains(&port)));
        let change = config::ServiceChange {
            run: None,
            port: port.or(Some(*range.start())),
            second_port: settings.second_port.or(second),
        };
        tracing::info!(slot = %key, port = ?change.port, second_port = ?change.second_port, "ports_assigned");
        self.edit_config(|text| config::with_service(text, key.tool, key.slot, change))
            .await
    }

    /// Agent start: the installed MySQL, Redis, Mailpit and RustFS slots
    /// without ports (copied by hand into `bin/`) get them.
    pub async fn assign_missing_ports(&self) {
        let slots = self.store.snapshot();
        let keys: Vec<SlotKey> = Tool::ALL
            .into_iter()
            .filter(|tool| tool.is_service())
            .flat_map(|tool| {
                slots
                    .installed(tool)
                    .map(|(key, _)| key)
                    .collect::<Vec<_>>()
            })
            .collect();
        for key in keys {
            if let Err(err) = self.assign_ports(key).await {
                tracing::warn!(slot = %key, "cannot assign ports: {err:#}");
            }
        }
    }

    /// Changes app.toml's text with `change` and applies it. The file and the
    /// running config are put back when that fails.
    async fn edit_config(
        &self,
        change: impl FnOnce(&str) -> Result<String, config::ConfigError>,
    ) -> anyhow::Result<()> {
        let before = self.supervisor.config().await;
        let invalid = |problem| setup::config_invalid(&self.layout, problem);
        let text = setup::read_config(&self.layout)?;
        let changed = change(&text).map_err(invalid)?;
        let after = AppConfig::parse(&changed).map_err(invalid)?;
        let path = self.layout.app_toml();
        setup::write_atomically(&path, changed.as_bytes())?;
        if let Err(err) = self.supervisor.set_config(after).await {
            setup::write_atomically(&path, text.as_bytes())?;
            if let Err(again) = self.supervisor.set_config(before).await {
                tracing::warn!("{again:#}");
            }
            return Err(err);
        }
        Ok(())
    }

    pub async fn rescan(&self) -> anyhow::Result<proto::Rescanned> {
        let _busy = self.busy.lock().await;
        let result = rescan(&self.layout, self.spawner, &self.store).await;
        *self.unidentified() = result.unidentified.clone();
        for found in &result.added {
            self.emit(Event::SlotChanged {
                tool: found.tool,
                slot: found.slot.clone(),
            });
            let key = parse_key(found.tool, &found.slot)?;
            if key.tool.is_service() {
                self.assign_ports(key).await?;
            }
        }
        // Cheap when nothing changed; starts the pools of new slots.
        self.supervisor.reapply().await?;
        Ok(result)
    }

    /// Restarts the slot's services on its active patch when it runs, or
    /// `was_up` before the update stopped it, and returns the first one
    /// that did not reach `running`.
    async fn restart_and_check(&self, key: SlotKey, update: bool, was_up: bool) -> Option<String> {
        if !was_up && !self.used(key).await {
            return None;
        }
        let group = plan::service_name(key);
        if let Err(err) = self.supervisor.reapply().await {
            tracing::warn!(slot = %key, "{err:#}");
            return Some(group);
        }
        #[cfg(debug_assertions)]
        if update && std::env::var_os("OKHRE_TEST_FAIL_UPDATE").is_some() {
            return Some(match key.tool {
                Tool::Php => plan::php_member_name(key.slot, 1),
                _ => group,
            });
        }
        #[cfg(not(debug_assertions))]
        let _ = update;
        if key.tool.is_service() {
            return match self.supervisor.start_tool(key).await {
                Ok(Some(ServiceState::Running) | None) => None,
                Ok(Some(state)) => {
                    tracing::warn!(slot = %key, ?state, "the service did not reach running");
                    Some(group)
                }
                Err(err) => {
                    tracing::warn!(slot = %key, "{err:#}");
                    Some(group)
                }
            };
        }
        self.supervisor.group_failure(&group)
    }

    /// Starts a service the update or rollback stopped, after a failure.
    async fn start_again(&self, key: SlotKey) {
        match self.supervisor.start_tool(key).await {
            Ok(_) => {}
            Err(err) => tracing::error!(slot = %key, "cannot start the service again: {err:#}"),
        }
    }

    /// Fails with `disk_full` when the root's drive cannot hold a copy of
    /// `data` (its size plus 10%).
    async fn check_room(&self, data: &Path) -> anyhow::Result<()> {
        let (data, root) = (data.to_path_buf(), self.layout.root().to_path_buf());
        let (needed, free) = blocking(move || {
            let size =
                mysql::size(&data).with_context(|| format!("cannot read {}", data.display()))?;
            Ok((
                mysql::room_for(size),
                okhre_platform::system::free_space(&root)?,
            ))
        })
        .await?;
        if free < needed {
            return Err(AgentError::DiskFull { needed, free }.into());
        }
        Ok(())
    }

    /// Stops MySQL and copies its data folder to `<slot>.before-<to>`.
    async fn save_data(
        &self,
        key: SlotKey,
        to: Version,
        data: &Path,
    ) -> anyhow::Result<std::path::PathBuf> {
        self.emit(Event::SavingData {
            tool: wire_tool(key.tool),
            slot: key.slot.to_string(),
        });
        self.supervisor.stop_tool(key).await;
        let copy = mysql::copy_before(&self.layout, key.slot, to);
        let (from, into) = (data.to_path_buf(), copy.clone());
        let started = Instant::now();
        blocking(move || mysql::copy_dir(&from, &into)).await?;
        tracing::info!(slot = %key, copy = %copy.display(), ms = started.elapsed().as_millis(), "data saved");
        Ok(copy)
    }

    pub async fn db_list(&self, params: proto::DbSlot) -> anyhow::Result<proto::Databases> {
        let (slot, client) = self.db_client(params.slot.as_deref()).await?;
        let databases = client.databases(self.spawner).await?;
        Ok(proto::Databases {
            slot: slot.to_string(),
            port: client.port,
            databases,
        })
    }

    pub async fn db_create(&self, params: proto::DbName) -> anyhow::Result<proto::DbChanged> {
        let (slot, client) = self.db_client(params.slot.as_deref()).await?;
        client.create_db(self.spawner, &params.name).await?;
        tracing::info!(%slot, name = %params.name, "db_created");
        Ok(proto::DbChanged {
            slot: slot.to_string(),
            port: client.port,
            name: params.name,
        })
    }

    pub async fn db_drop(&self, params: proto::DbName) -> anyhow::Result<proto::DbChanged> {
        let (slot, client) = self.db_client(params.slot.as_deref()).await?;
        client.drop_db(self.spawner, &params.name).await?;
        tracing::info!(%slot, name = %params.name, "db_dropped");
        Ok(proto::DbChanged {
            slot: slot.to_string(),
            port: client.port,
            name: params.name,
        })
    }

    /// The `mysql.exe` of `slot`, or of the only MySQL slot installed, whose
    /// service must be running; one still starting is waited for.
    async fn db_client(&self, slot: Option<&str>) -> anyhow::Result<(Slot, mysql::Client)> {
        let tool = Tool::Mysql;
        let slots = self.store.snapshot();
        let slot = match slot {
            Some(slot) => parse_key(proto::Tool::Mysql, slot)?.slot,
            None => only_slot(&slots, tool)?,
        };
        let key = SlotKey { tool, slot };
        let folder = slots
            .active_folder(key)
            .ok_or(AgentError::ServiceNotInstalled {
                tool,
                slot: Some(slot),
            })?;
        if self.supervisor.tool_settled(key).await != Some(ServiceState::Running) {
            return Err(AgentError::InvalidParams {
                reason: "service_not_running",
            }
            .into());
        }
        let port = self
            .supervisor
            .config()
            .await
            .service(tool, slot)
            .port
            .ok_or(AgentError::InvalidParams {
                reason: "service_not_running",
            })?;
        let exe = self
            .layout
            .bin_dir(tool)
            .join(folder)
            .join("bin")
            .join("mysql.exe");
        Ok((slot, mysql::Client { exe, port }))
    }

    /// Fetches the provider's indexes at once; an optional one that fails
    /// is left out.
    async fn catalog(&self, provider: &dyn Provider) -> anyhow::Result<Catalog> {
        let http = Http::new()?;
        let mut tasks = tokio::task::JoinSet::new();
        for (order, index) in provider.indexes().into_iter().enumerate() {
            let http = http.clone();
            tasks.spawn(async move { (order, index, http.text(index.url).await) });
        }
        let mut results = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            results.push(joined?);
        }
        results.sort_by_key(|(order, _, _)| *order);
        let mut fetched = Vec::new();
        for (_, index, result) in results {
            match result {
                Ok(body) => fetched.push(Fetched {
                    url: index.url.to_owned(),
                    body,
                }),
                Err(err) if !index.required => {
                    tracing::warn!(url = index.url, %err, "optional index unavailable");
                }
                Err(err) => return Err(refused(provider.tool(), None, err)),
            }
        }
        let mut catalog = provider.list_versions(&fetched)?;
        if provider.tool() == Tool::Composer {
            self.composer_checksums(&http, &mut catalog).await;
        }
        if !catalog.support.is_empty() {
            self.support()
                .insert(provider.tool(), catalog.support.clone());
        }
        Ok(catalog)
    }

    /// Downloads, verifies, extracts and identifies `artifact` into
    /// `bin/<tool>/<version>/`. Nothing is left in `bin/` on failure; the zip
    /// stays in `downloads/` and is reused when its hash still matches.
    async fn fetch(
        &self,
        provider: &dyn Provider,
        artifact: &Artifact,
        unverified: bool,
    ) -> anyhow::Result<Patch> {
        let tool = provider.tool();
        let version = artifact.version;
        if !artifact.checkable() && !unverified {
            return Err(AgentError::ChecksumUnavailable {
                tool,
                version: version.to_string(),
            }
            .into());
        }
        if self.layout.bin_dir(tool).join(version.to_string()).exists() {
            return Err(already_installed(tool, version).into());
        }
        if tool == Tool::Composer {
            return self.fetch_phar(artifact, unverified).await;
        }
        let (url, signed) = if artifact.signed {
            let (url, text) = self.signature(tool, artifact).await?;
            let signed = accept_signature(tool, version, signed_by_mysql(&text), unverified)?;
            (url, signed)
        } else {
            (artifact.url.clone(), None)
        };
        let downloads = self.layout.downloads_dir();
        std::fs::create_dir_all(&downloads)
            .with_context(|| format!("cannot create {}", downloads.display()))?;
        let zip = downloads.join(safe_file_name(&artifact.file_name)?);
        let started = Instant::now();
        let sha256 = self
            .download(tool, artifact, &url, &zip, signed.as_ref())
            .await?;
        tracing::info!(%version, ms = started.elapsed().as_millis(), "downloaded");
        let (_, mut patch) = self.unpack(provider, &zip, Some(version)).await?;
        patch.sha256 = Some(sha256_hex(&sha256));
        patch.verified = artifact.sha256.is_some() || signed.is_some();
        Ok(patch)
    }

    /// Extracts and identifies `zip` into `bin/<tool>/<version>/`. A zip
    /// whose version is not known yet goes into a `.partial` folder first,
    /// renamed once its binary names its version. The zip is deleted once
    /// the build is in place.
    async fn unpack(
        &self,
        provider: &dyn Provider,
        zip: &Path,
        expected: Option<Version>,
    ) -> anyhow::Result<(Version, Patch)> {
        let tool = provider.tool();
        let bin = self.layout.bin_dir(tool);
        let target = match expected {
            Some(version) => {
                let target = bin.join(version.to_string());
                if target.exists() {
                    return Err(already_installed(tool, version).into());
                }
                target
            }
            None => {
                let target = bin.join("unidentified.partial");
                remove_if_present(&target)?;
                target
            }
        };
        let layout = provider.layout();
        let (from, into) = (zip.to_path_buf(), target.clone());
        let started = Instant::now();
        tokio::task::spawn_blocking(move || extract(&from, &into, layout)).await??;
        tracing::info!(zip = %zip.display(), ms = started.elapsed().as_millis(), "extracted");
        self.settle(provider, zip, target, expected).await
    }

    /// Identifies the build placed in `target` and renames the folder to its
    /// version; the folder is deleted when that fails. The file it came from
    /// is deleted once the build is in place.
    async fn settle(
        &self,
        provider: &dyn Provider,
        file: &Path,
        target: std::path::PathBuf,
        expected: Option<Version>,
    ) -> anyhow::Result<(Version, Patch)> {
        let tool = provider.tool();
        let bin = self.layout.bin_dir(tool);
        let started = Instant::now();
        if let Some(version) = expected {
            self.emit(Event::BuildCheck {
                tool: wire_tool(tool),
                version: version.to_string(),
            });
        }
        let placed = match self.check_build(provider, &target, expected).await {
            Ok(identified) => {
                let version = expected.unwrap_or(identified.version);
                let folder = bin.join(version.to_string());
                if target == folder {
                    Ok((version, identified))
                } else if folder.exists() {
                    Err(already_installed(tool, version).into())
                } else {
                    std::fs::rename(&target, &folder)
                        .with_context(|| format!("cannot write {}", folder.display()))
                        .map(|()| (version, identified))
                }
            }
            Err(err) => Err(err),
        };
        let (version, identified) = match placed {
            Ok(placed) => placed,
            Err(err) => {
                let target = target.clone();
                let _ = tokio::task::spawn_blocking(move || remove_retrying(&target)).await;
                return Err(err);
            }
        };
        tracing::info!(%version, ms = started.elapsed().as_millis(), "build checked");
        let _ = std::fs::remove_file(file);
        Ok((
            version,
            Patch {
                source: Source::Download,
                folder: None,
                sha256: None,
                verified: false,
                installed: Some(rfc3339(SystemTime::now())),
                compiler: identified.compiler,
                min_php: None,
            },
        ))
    }

    /// Composer's checksums are not in its versions list: each version has
    /// a `.sha256sum`. One that cannot be read leaves the version unchecked.
    async fn composer_checksums(&self, http: &Http, catalog: &mut Catalog) {
        for artifact in &mut catalog.artifacts {
            let url = composer_pages::checksum_url(artifact.version);
            match http.text(&url).await {
                Ok(text) => {
                    artifact.sha256 = composer_pages::parse_checksum(&text);
                    if artifact.sha256.is_none() {
                        tracing::warn!(%url, "unreadable checksum");
                    }
                }
                Err(err) => tracing::warn!(%url, %err, "checksum unavailable"),
            }
        }
    }

    /// Reading a phar's version needs an installed PHP.
    fn probe_php(&self) -> Result<std::path::PathBuf, AgentError> {
        composer::probe_php(&self.layout, &self.store.snapshot())
            .ok_or(AgentError::ToolNotInstalled { tool: Tool::Php })
    }

    /// The `.sig` getcomposer.org publishes for a version; None when it has
    /// none (404).
    async fn phar_signature(&self, version: Version) -> anyhow::Result<Option<String>> {
        match Http::new()?
            .text(&composer_pages::signature_url(version))
            .await
        {
            Ok(text) => Ok(Some(text)),
            Err(DownloadError::Status { status: 404, .. }) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Checks a phar against a `.sig`'s text. False when there is nothing
    /// to check and the user accepted that; a phar the signature does not
    /// match is deleted.
    async fn check_phar_signature(
        &self,
        phar: &Path,
        version: String,
        text: Option<String>,
        unverified: bool,
    ) -> anyhow::Result<bool> {
        let tool = Tool::Composer;
        let signature = match text.as_deref().map(composer_pages::parse_signature) {
            Some(Some(signature)) => signature,
            other if unverified => {
                tracing::warn!(%version, readable = other.is_some(), "no signature to check; installing unverified");
                return Ok(false);
            }
            other => {
                return Err(AgentError::SignatureUnavailable {
                    tool,
                    version,
                    reason: if other.is_none() {
                        "no_signature"
                    } else {
                        "unreadable"
                    },
                }
                .into());
            }
        };
        let path = phar.to_path_buf();
        if blocking(move || composer::signed_by_composer(&path, &signature)).await? {
            return Ok(true);
        }
        let _ = std::fs::remove_file(phar);
        tracing::error!(%version, "signature check failed");
        Err(AgentError::SignatureInvalid {
            tool,
            version,
            detail: "the .sig does not match Composer's Tags key".to_owned(),
        }
        .into())
    }

    /// Downloads a Composer version, checks its SHA-256 and its `.sig`, and
    /// places it in `bin/composer/<version>/composer.phar`.
    async fn fetch_phar(&self, artifact: &Artifact, unverified: bool) -> anyhow::Result<Patch> {
        let tool = Tool::Composer;
        let version = artifact.version;
        self.probe_php()?;
        let text = self.phar_signature(version).await?;
        if text.is_none() && !unverified {
            return Err(AgentError::SignatureUnavailable {
                tool,
                version: version.to_string(),
                reason: "no_signature",
            }
            .into());
        }
        let downloads = self.layout.downloads_dir();
        std::fs::create_dir_all(&downloads)
            .with_context(|| format!("cannot create {}", downloads.display()))?;
        let phar = downloads.join(safe_file_name(&artifact.file_name)?);
        let started = Instant::now();
        let sha256 = self
            .download(tool, artifact, &artifact.url, &phar, None)
            .await?;
        tracing::info!(%version, ms = started.elapsed().as_millis(), "downloaded");
        let signed = self
            .check_phar_signature(&phar, version.to_string(), text, unverified)
            .await?;
        let (_, mut patch) = self.place_phar(&phar, Some(version)).await?;
        patch.sha256 = Some(sha256_hex(&sha256));
        patch.verified = artifact.sha256.is_some() && signed;
        patch.min_php = artifact.min_php;
        Ok(patch)
    }

    /// A `composer.phar` the user downloaded: its hash says which listed
    /// version it is, and the `.sig` next to it, else the one published for
    /// that version, must sign it.
    async fn install_phar_file(
        &self,
        file: &Path,
        unverified: bool,
    ) -> anyhow::Result<proto::SlotInstalled> {
        let tool = Tool::Composer;
        let _busy = self.busy.lock().await;
        self.probe_php()?;
        let downloads = self.layout.downloads_dir();
        std::fs::create_dir_all(&downloads)
            .with_context(|| format!("cannot create {}", downloads.display()))?;
        let copy = downloads.join("composer-file.phar");
        let partial = partial_path(&copy);
        tokio::fs::copy(file, &partial)
            .await
            .with_context(|| format!("cannot copy {} to {}", file.display(), partial.display()))?;
        std::fs::rename(&partial, &copy)
            .with_context(|| format!("cannot write {}", copy.display()))?;
        let catalog = match self.catalog(&ComposerProvider).await {
            Ok(catalog) => catalog,
            Err(err) => {
                tracing::warn!("{err:#}; the file is checked against nothing");
                Catalog::default()
            }
        };
        let checked = check_hashed_file(
            tool,
            &catalog,
            composer_pages::PHAR,
            &copy,
            FileName::Unversioned,
            unverified,
        )
        .await;
        let (expected, listed, sha256) = match checked {
            Ok(checked) => checked,
            Err(err) => {
                let _ = std::fs::remove_file(&copy);
                return Err(err);
            }
        };
        let mut next_to = file.as_os_str().to_owned();
        next_to.push(".sig");
        let text = match std::fs::read_to_string(std::path::PathBuf::from(next_to)) {
            Ok(text) => {
                tracing::info!("using the signature next to the phar");
                Some(text)
            }
            Err(_) => match expected {
                Some(version) if listed => match self.phar_signature(version).await {
                    Ok(text) => text,
                    Err(err) if unverified => {
                        tracing::warn!("{err:#}; installing unverified");
                        None
                    }
                    Err(err) => {
                        let _ = std::fs::remove_file(&copy);
                        return Err(err);
                    }
                },
                _ => None,
            },
        };
        let label = expected.map_or_else(|| composer_pages::PHAR.to_owned(), |v| v.to_string());
        let signed = match self
            .check_phar_signature(&copy, label, text, unverified)
            .await
        {
            Ok(signed) => signed,
            Err(err) => {
                let _ = std::fs::remove_file(&copy);
                return Err(err);
            }
        };
        let (version, mut patch) = self.place_phar(&copy, expected).await?;
        patch.sha256 = Some(sha256_hex(&sha256));
        patch.verified = listed && signed;
        patch.min_php = catalog
            .artifacts
            .iter()
            .find(|artifact| artifact.version == version)
            .and_then(|artifact| artifact.min_php);
        let key = SlotKey {
            tool,
            slot: tool.slot_of(version),
        };
        let warnings = support_warning(key.tool, key.slot, catalog.support.get(&key.slot))
            .into_iter()
            .collect();
        self.register(key, version, patch, warnings).await
    }

    /// Copies a checked phar into `bin/composer/<version>/` and reads its
    /// version with PHP.
    async fn place_phar(
        &self,
        phar: &Path,
        expected: Option<Version>,
    ) -> anyhow::Result<(Version, Patch)> {
        let tool = Tool::Composer;
        let bin = self.layout.bin_dir(tool);
        let target = match expected {
            Some(version) => {
                let target = bin.join(version.to_string());
                if target.exists() {
                    return Err(already_installed(tool, version).into());
                }
                target
            }
            None => {
                let target = bin.join("unidentified.partial");
                remove_if_present(&target)?;
                target
            }
        };
        std::fs::create_dir_all(&target)
            .with_context(|| format!("cannot create {}", target.display()))?;
        let placed = target.join(composer_pages::PHAR);
        if let Err(err) = std::fs::copy(phar, &placed) {
            let _ = remove_if_present(&target);
            return Err(
                anyhow::Error::from(err).context(format!("cannot write {}", placed.display()))
            );
        }
        self.settle(&ComposerProvider, phar, target, expected).await
    }

    /// The signature MySQL's CDN serves next to a build, and the URL of the
    /// build: in `Downloads/`, or in `archives/` once newer patches are out.
    async fn signature(&self, tool: Tool, artifact: &Artifact) -> anyhow::Result<(String, String)> {
        let http = Http::new()?;
        let slot = Some(artifact.version.slot());
        let mut missing = None;
        for url in std::iter::once(&artifact.url).chain(&artifact.moved_to) {
            match http.text(&format!("{url}.asc")).await {
                Ok(text) => return Ok((url.clone(), text)),
                Err(err @ DownloadError::Status { status: 404, .. }) => missing = Some(err),
                Err(err) => return Err(refused(tool, slot, err)),
            }
        }
        Err(missing.map_or_else(
            || anyhow::anyhow!("{} has no URL", artifact.file_name),
            anyhow::Error::from,
        ))
    }

    /// A MySQL zip the user downloaded: checked against the `.asc` next to
    /// it, else the signature MySQL's CDN serves for that version. Returns
    /// the version, whether the signature was checked, and the zip's SHA-256.
    async fn check_signed_file(
        &self,
        tool: Tool,
        catalog: &Catalog,
        file: &Path,
        zip: &Path,
        version: Version,
        unverified: bool,
    ) -> anyhow::Result<(Option<Version>, bool, [u8; 32])> {
        let listed = catalog.pick(version.slot(), Some(version)).cloned();
        let mut asc = file.as_os_str().to_owned();
        asc.push(".asc");
        let asc = std::path::PathBuf::from(asc);
        let text = match std::fs::read_to_string(&asc) {
            Ok(found) => {
                tracing::info!(path = %asc.display(), "using the signature next to the zip");
                Some(found)
            }
            Err(_) => match &listed {
                Some(artifact) if artifact.signed => match self.signature(tool, artifact).await {
                    Ok((_, text)) => Some(text),
                    Err(err) if unverified => {
                        tracing::warn!("{err:#}; installing unverified");
                        None
                    }
                    Err(err) => return Err(err),
                },
                _ => None,
            },
        };
        let signed = match text {
            Some(text) => accept_signature(tool, version, signed_by_mysql(&text), unverified)?,
            None if unverified => None,
            None => {
                return Err(AgentError::SignatureUnavailable {
                    tool,
                    version: version.to_string(),
                    reason: "no_signature",
                }
                .into());
            }
        };
        let checked = check_file(zip, signed.clone()).await?;
        let sha256 = checked.sha256;
        let artifact = listed.unwrap_or_else(|| Artifact {
            version,
            url: String::new(),
            file_name: file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            sha256: None,
            size: None,
            moved_to: None,
            signed: false,
            min_php: None,
        });
        judge(tool, &artifact, zip, checked)?;
        Ok((Some(version), signed.is_some(), sha256))
    }

    /// Downloads the artifact from `url` into `zip`, checking its SHA-256
    /// and signature as it streams; a zip already there is reused when it
    /// passes the same checks. A file that fails them is deleted.
    async fn download(
        &self,
        tool: Tool,
        artifact: &Artifact,
        url: &str,
        zip: &Path,
        signed: Option<&Signed>,
    ) -> anyhow::Result<[u8; 32]> {
        let checkable = artifact.sha256.is_some() || signed.is_some();
        if checkable && zip.is_file() {
            let reusable = match artifact.sha256 {
                Some(expected) if signed.is_none() => {
                    hash_file(zip).await.ok().filter(|hash| *hash == expected)
                }
                _ => check_file(zip, signed.cloned())
                    .await
                    .ok()
                    .filter(|checked| passes(artifact, checked))
                    .map(|checked| checked.sha256),
            };
            if let Some(sha256) = reusable {
                tracing::info!(zip = %zip.display(), "reusing the downloaded zip");
                return Ok(sha256);
            }
            let _ = std::fs::remove_file(zip);
        }
        let events = self.supervisor.events();
        let version = artifact.version.to_string();
        let progress = |received, total| {
            let _ = events.send(Event::DownloadProgress {
                tool: wire_tool(tool),
                version: version.clone(),
                received,
                total,
            });
        };
        tracing::info!(%url, "downloading");
        let stream = signed.cloned().map(StreamCheck::start);
        let sha256 = Http::new()?
            .download(url, zip, artifact.sha256, progress, |chunk| {
                if let Some(stream) = &stream {
                    stream.feed(chunk);
                }
            })
            .await
            .map_err(|err| refused(tool, Some(tool.slot_of(artifact.version)), err))?;
        let signature = match stream {
            Some(stream) => Some(stream.finish().await),
            None => None,
        };
        judge(tool, artifact, zip, FileCheck { sha256, signature })?;
        Ok(sha256)
    }

    /// The folder must hold the version the index or the file name
    /// promised, and a PHP build's php-cgi must load its DLLs.
    async fn check_build(
        &self,
        provider: &dyn Provider,
        folder: &Path,
        expected: Option<Version>,
    ) -> anyhow::Result<Identified> {
        let php = composer::probe_php(&self.layout, &self.store.snapshot());
        let identified = identify(provider, folder, self.spawner, php.as_deref()).await?;
        if let Some(expected) = expected
            && !expected.reports_as(identified.version)
        {
            return Err(AgentError::BinaryNotIdentified {
                folder: folder.display().to_string(),
                detail: format!("found {}, expected {expected}", identified.version),
            }
            .into());
        }
        if provider.tool() == Tool::Php {
            self.supervisor.check_php_cgi(folder).await?;
        }
        Ok(identified)
    }
}

/// A zip checked against the SHA-256 the index lists. Returns the version
/// to expect, whether the index listed the hash, and the zip's SHA-256.
async fn check_hashed_file(
    tool: Tool,
    catalog: &Catalog,
    name: &str,
    zip: &Path,
    named: FileName,
    unverified: bool,
) -> anyhow::Result<(Option<Version>, bool, [u8; 32])> {
    let sha256 = hash_file(zip)
        .await
        .with_context(|| format!("cannot read {}", zip.display()))?;
    let named_version = match named {
        FileName::Version(version) => Some(version),
        FileName::Unversioned => None,
    };
    let listed = catalog
        .artifacts
        .iter()
        .find(|artifact| artifact.sha256 == Some(sha256))
        .map(|artifact| artifact.version);
    let expected = match (listed, named_version) {
        (Some(version), _) => Some(version),
        (None, Some(version)) => {
            if let Some(published) = catalog
                .artifacts
                .iter()
                .find(|artifact| artifact.version == version)
                .and_then(|artifact| artifact.sha256)
            {
                return Err(DownloadError::ChecksumMismatch {
                    file: name.to_owned(),
                    expected: sha256_hex(&published),
                    actual: sha256_hex(&sha256),
                }
                .into());
            }
            Some(version)
        }
        (None, None) => None,
    };
    let verified = listed.is_some();
    if !verified && !unverified {
        return Err(AgentError::ChecksumUnavailable {
            tool,
            version: expected.map_or_else(|| name.to_owned(), |v| v.to_string()),
        }
        .into());
    }
    Ok((expected, verified, sha256))
}

/// A 403 or 429 from MySQL's servers: they refuse Okhre, and the user can
/// download the build by hand from the line's page and install it from the
/// file. Okhre never asks again as another client.
fn refused(tool: Tool, slot: Option<Slot>, err: DownloadError) -> anyhow::Error {
    match err {
        DownloadError::Status {
            url,
            status: 403 | 429,
        } if tool == Tool::Mysql && on_mysqls_servers(&url) => AgentError::DownloadRefused {
            url,
            page: slot.map_or_else(
                || mysql_pages::DOWNLOADS.to_owned(),
                mysql_pages::download_page,
            ),
        }
        .into(),
        other => other.into(),
    }
}

fn on_mysqls_servers(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.host_str()
            .is_some_and(|host| host == "mysql.com" || host.ends_with(".mysql.com"))
    })
}

/// A signature MySQL's release key made before it expired.
fn signed_by_mysql(text: &str) -> Result<Signed, SignatureError> {
    let signature = Signature::parse(text)?;
    let key = TrustedKey::mysql()?;
    signature.made_by(&key)?;
    Ok(Signed { signature, key })
}

/// A signature Okhre cannot check fails with `signature_unavailable`,
/// unless the user accepted that (`unverified`): the build then installs
/// as unverified.
fn accept_signature(
    tool: Tool,
    version: Version,
    signed: Result<Signed, SignatureError>,
    unverified: bool,
) -> anyhow::Result<Option<Signed>> {
    match signed {
        Ok(signed) => Ok(Some(signed)),
        Err(err) if unverified => {
            tracing::warn!(%version, %err, "the signature cannot be checked; installing unverified");
            Ok(None)
        }
        Err(err) => Err(AgentError::SignatureUnavailable {
            tool,
            version: version.to_string(),
            reason: unavailable_reason(&err),
        }
        .into()),
    }
}

fn unavailable_reason(err: &SignatureError) -> &'static str {
    match err {
        SignatureError::OtherKey(_) => "other_key",
        SignatureError::AfterExpiry => "after_expiry",
        SignatureError::Key(_) | SignatureError::Unreadable(_) | SignatureError::Mismatch(_) => {
            "unreadable"
        }
    }
}

/// Reads a zip once for its hashes and, given one, its signature.
async fn check_file(path: &Path, signed: Option<Signed>) -> anyhow::Result<FileCheck> {
    let path = path.to_path_buf();
    let checked = tokio::task::spawn_blocking(move || {
        crate::signature::check_file(&path, signed.as_ref())
            .with_context(|| format!("cannot read {}", path.display()))
    })
    .await??;
    Ok(checked)
}

fn passes(artifact: &Artifact, checked: &FileCheck) -> bool {
    artifact
        .sha256
        .is_none_or(|expected| expected == checked.sha256)
        && !matches!(checked.signature, Some(Err(_)))
}

/// A zip whose signature fails is deleted.
fn judge(tool: Tool, artifact: &Artifact, zip: &Path, checked: FileCheck) -> anyhow::Result<()> {
    if let Some(Err(err)) = checked.signature {
        let _ = std::fs::remove_file(zip);
        let version = artifact.version.to_string();
        tracing::error!(%version, %err, "signature check failed");
        return Err(if err.is_mismatch() {
            AgentError::SignatureInvalid {
                tool,
                version,
                detail: err.to_string(),
            }
        } else {
            AgentError::SignatureUnavailable {
                tool,
                version,
                reason: unavailable_reason(&err),
            }
        }
        .into());
    }
    Ok(())
}

/// Deletes a folder a process just let go of, or a scanner still reads.
/// Blocking.
fn remove_retrying(dir: &Path) {
    for _ in 0..20 {
        match remove_if_present(dir) {
            Ok(()) => return,
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
    if let Err(err) = remove_if_present(dir) {
        tracing::warn!(%err, "cannot delete a failed build's folder");
    }
}

/// The only installed slot of `tool`: a call that names none means it.
fn only_slot(slots: &Slots, tool: Tool) -> Result<Slot, AgentError> {
    let mut installed = slots.installed(tool).map(|(key, _)| key.slot);
    match (installed.next(), installed.next()) {
        (Some(slot), None) => Ok(slot),
        (None, _) => Err(AgentError::ServiceNotInstalled { tool, slot: None }),
        (Some(_), Some(_)) => Err(AgentError::InvalidParams {
            reason: "slot_required",
        }),
    }
}

/// A folder holding at least one entry.
fn has_files(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(work).await?
}

fn already_installed(tool: Tool, version: Version) -> SlotError {
    SlotError::VersionAlreadyInstalled {
        key: SlotKey {
            tool,
            slot: tool.slot_of(version),
        },
        version,
    }
}

fn pool_settings(settings: config::PhpSettings) -> proto::PoolSettings {
    proto::PoolSettings {
        min: settings.min,
        max: settings.max,
        idle: settings.idle,
        run: settings.run,
    }
}

fn slot_info(
    key: SlotKey,
    record: &SlotRecord,
    config: &AppConfig,
    projects: &[Project],
    slots: &Slots,
    support: Option<&Support>,
) -> proto::SlotInfo {
    proto::SlotInfo {
        tool: wire_tool(key.tool),
        slot: key.slot.to_string(),
        active: record.active.map(|v| v.to_string()),
        previous: record
            .previous
            .as_ref()
            .map(|previous| proto::PreviousInfo {
                version: previous.version.to_string(),
                keep_until: previous.keep_until.clone(),
            }),
        patches: record
            .patches
            .iter()
            .rev()
            .map(|(version, patch)| proto::PatchInfo {
                version: version.to_string(),
                folder: patch.folder_name(*version),
                source: match patch.source {
                    Source::Manual => "manual",
                    Source::Download => "download",
                }
                .to_owned(),
                verified: patch.verified,
                compiler: patch.compiler.clone(),
                installed: patch.installed.clone(),
            })
            .collect(),
        hold: held(config, key),
        used_by: projects_using(config, projects, slots, key),
        selected: selected(config, slots, key),
        pool: (key.tool == Tool::Php).then(|| pool_settings(config.php_settings(key.slot))),
        xdebug: record
            .xdebug
            .as_deref()
            .and_then(xdebug::folder_version)
            .map(|version| version.to_string()),
        warnings: support_warning(key.tool, key.slot, support)
            .into_iter()
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mysqls_own_servers_refuse_a_download() {
        let status = |url: &str, status| DownloadError::Status {
            url: url.to_owned(),
            status,
        };
        let cdn = "https://cdn.mysql.com/Downloads/MySQL-8.4/mysql-8.4.13.1-winx64.zip.asc";
        assert!(matches!(
            refused(Tool::Mysql, None, status(cdn, 403)).downcast_ref(),
            Some(AgentError::DownloadRefused { .. })
        ));
        assert!(
            refused(Tool::Mysql, None, status(cdn, 404))
                .downcast_ref::<AgentError>()
                .is_none()
        );
        let rate_limited = refused(Tool::Mysql, None, status(mysql_pages::TAGS, 403));
        assert!(rate_limited.downcast_ref::<AgentError>().is_none());
        assert!(!on_mysqls_servers("https://notmysql.com/x"));
        assert!(on_mysqls_servers("https://mysql.com/x"));
    }

    #[test]
    fn targets_are_a_slot_or_an_exact_version() {
        let (slot, exact) = parse_target(Tool::Php, "8.4").unwrap();
        assert_eq!((slot.to_string(), exact), ("8.4".to_owned(), None));
        let (slot, exact) = parse_target(Tool::Php, "8.4.27-1").unwrap();
        assert_eq!(slot.to_string(), "8.4");
        assert_eq!(exact.unwrap().to_string(), "8.4.27-1");
        assert!(matches!(
            parse_target(Tool::Php, "latest"),
            Err(AgentError::InvalidVersion { .. })
        ));
        assert!(parse_target(Tool::Php, "8.4.x").is_err());
        assert!(parse_target(Tool::Php, "8").is_err());
        let composer = |input| {
            let (slot, exact) = parse_target(Tool::Composer, input).unwrap();
            (slot.to_string(), exact.map(|v| v.to_string()))
        };
        assert_eq!(composer("2"), ("2".to_owned(), None));
        assert_eq!(composer("2.2"), ("2.2".to_owned(), None));
        assert_eq!(
            composer("2.11.3"),
            ("2".to_owned(), Some("2.11.3".to_owned()))
        );
        assert_eq!(
            composer("2.2.33"),
            ("2.2".to_owned(), Some("2.2.33".to_owned()))
        );
    }

    #[test]
    fn zip_names_from_an_index_stay_plain() {
        assert!(safe_file_name("php-8.4.29-nts-Win32-vs17-x64.zip").is_ok());
        for name in ["", "..", "../php.zip", "a/b.zip", "a\\b.zip", "C:php.zip"] {
            assert!(safe_file_name(name).is_err(), "{name}");
        }
    }
}
