// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use anyhow::{Context, anyhow};
use ochre_core::config::{AppConfig, PhpPool, Site};
use ochre_core::layout::Layout;
use ochre_core::lifecycle::READY_TIMEOUT;
use ochre_core::nginx::{self, ConfFile, Upstream};
use ochre_core::plan;
use ochre_core::ports::{band_candidates, http_candidates, php_pool_port};
use ochre_core::service::ServiceKind;
use ochre_core::slots::{Slots, Tool};
use ochre_core::time::rfc3339;
use ochre_core::version::Slot;
use ochre_proto::{Warning, WarningCode};
use tokio::sync::broadcast;

use crate::error::AgentError;
use crate::events::{Event, EventSender, ServiceState, Snapshot};
use crate::installer::SlotStore;
use crate::process::Spawner;
use crate::service::{GracefulStop, ServiceContext, ServiceError, ServiceHandle, spawn_service};
use crate::state::{StateSender, StateUpdate};
use crate::{nginx_config, ports, setup};

pub const ALL: &str = "all";

const SETTLE_TIMEOUT: Duration = READY_TIMEOUT.saturating_add(Duration::from_secs(1));

type Entry = (ServiceKind, ServiceHandle);

pub struct Supervisor {
    layout: Layout,
    ctx: ServiceContext,
    /// PHP pool members first, nginx last: the start order.
    services: Mutex<Vec<Entry>>,
    /// Held for the whole of a reload, so reloads never interleave.
    current: tokio::sync::Mutex<Current>,
    preflight: Preflight,
    slots: SlotStore,
    /// The `binary_not_found` row shown in place of nginx when no nginx slot
    /// is installed and sites exist.
    missing_nginx: Mutex<Option<Snapshot>>,
}

/// What the running services were built from.
struct Current {
    config: AppConfig,
    pools: BTreeMap<Slot, PhpPool>,
    sites: Vec<Site>,
    /// None when no nginx slot is installed.
    nginx: Option<NginxRun>,
    member_ports: BTreeMap<String, u16>,
}

struct NginxRun {
    dir: PathBuf,
    /// `[nginx] http_port`; `http_port` is a fallback when it was taken.
    preferred: u16,
    http_port: u16,
    /// What is in `etc/nginx`, which nginx runs with.
    files: Vec<ConfFile>,
}

/// What nginx's config is rendered from.
struct NginxInputs<'a> {
    config: &'a AppConfig,
    pools: &'a [PhpPool],
    member_ports: &'a BTreeMap<String, u16>,
    sites: &'a [Site],
}

/// What a config and the installed slots ask to run.
pub struct Desired {
    pub pools: Vec<PhpPool>,
    /// Sites whose PHP slot is not installed are not served.
    pub sites: Vec<Site>,
    pub nginx_dir: Option<PathBuf>,
}

impl Desired {
    pub fn new(layout: &Layout, config: &AppConfig, slots: &Slots) -> Self {
        let (pools, missing) = plan::php_pools(layout, config, slots);
        for slot in &missing {
            tracing::warn!(%slot, "slot_not_installed: its sites are not served");
        }
        let sites = config
            .sites
            .iter()
            .filter(|site| !missing.contains(&site.php))
            .cloned()
            .collect();
        Desired {
            pools,
            sites,
            nginx_dir: plan::nginx_dir(layout, config, slots),
        }
    }
}

impl Supervisor {
    /// Assigns ports, writes the nginx config and creates one task per
    /// service. Nothing is started yet.
    #[allow(clippy::too_many_arguments)]
    pub async fn build(
        layout: Layout,
        config: AppConfig,
        desired: Desired,
        stored: &HashMap<String, u16>,
        spawner: Spawner,
        state: StateSender,
        preflight: Preflight,
        slots: SlotStore,
    ) -> anyhow::Result<Self> {
        let (events, _) = broadcast::channel(1024);
        let ctx = ServiceContext {
            spawner,
            events,
            state,
        };
        let mut taken = HashSet::new();
        let mut member_ports = BTreeMap::new();
        let mut services = Vec::new();

        for pool in &desired.pools {
            for instance in 1..=pool.instances {
                let (name, port) =
                    assign_member_port(pool, instance, stored, &mut taken, &ctx.events).await?;
                member_ports.insert(name, port);
                services.push(spawn_member(&layout, pool, instance, port, &ctx));
            }
        }

        let supervisor = Supervisor {
            layout,
            ctx,
            services: Mutex::new(services),
            current: tokio::sync::Mutex::new(Current {
                config,
                pools: BTreeMap::new(),
                sites: Vec::new(),
                nginx: None,
                member_ports,
            }),
            preflight,
            slots,
            missing_nginx: Mutex::new(None),
        };
        {
            let mut current = supervisor.current.lock().await;
            let inputs = NginxInputs {
                config: &current.config,
                pools: &desired.pools,
                member_ports: &current.member_ports,
                sites: &desired.sites,
            };
            let placed = supervisor.place_nginx(desired.nginx_dir, &inputs).await?;
            current.nginx = placed;
            current.pools = desired
                .pools
                .into_iter()
                .map(|pool| (pool.slot, pool))
                .collect();
            current.sites = desired.sites;
        }
        Ok(supervisor)
    }

    fn services(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.services.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn events(&self) -> EventSender {
        self.ctx.events.clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.ctx.events.subscribe()
    }

    fn missing_nginx(&self) -> MutexGuard<'_, Option<Snapshot>> {
        self.missing_nginx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn nginx_handle(&self) -> Option<ServiceHandle> {
        self.services()
            .iter()
            .find(|(kind, _)| *kind == ServiceKind::Nginx)
            .map(|(_, s)| s.clone())
    }

    pub fn status(&self) -> Vec<Snapshot> {
        let mut status: Vec<Snapshot> = self.services().iter().map(|(_, s)| s.snapshot()).collect();
        status.extend(self.missing_nginx().clone());
        status
    }

    /// The config the running services were built from.
    pub async fn config(&self) -> AppConfig {
        self.current.lock().await.config.clone()
    }

    /// `vc_runtime_missing` when a freshly installed build cannot load its DLLs.
    pub async fn check_php_cgi(&self, php_dir: &Path) -> anyhow::Result<()> {
        self.preflight
            .check_php_cgi(php_dir, self.ctx.spawner)
            .await
    }

    /// The first member of `group` (or the service of that name) that is not
    /// running, if any.
    pub fn group_failure(&self, group: &str) -> Option<String> {
        self.services()
            .iter()
            .map(|(_, service)| service.snapshot())
            .find(|s| {
                (s.service == group || s.group.as_deref() == Some(group))
                    && s.state != ServiceState::Running
            })
            .map(|s| s.service)
    }

    /// `name` is a service (`php84-2`), a group (`php84`) or `all`.
    fn resolve(&self, name: &str) -> Result<Vec<Entry>, AgentError> {
        let found: Vec<Entry> = self
            .services()
            .iter()
            .filter(|(_, s)| name == ALL || s.name == name || s.group.as_deref() == Some(name))
            .cloned()
            .collect();
        if found.is_empty() {
            if name == plan::NGINX && self.missing_nginx().is_some() {
                return Err(AgentError::ToolNotInstalled { tool: Tool::Nginx });
            }
            return Err(AgentError::ServiceNotFound {
                name: name.to_owned(),
            });
        }
        Ok(found)
    }

    /// The log file of one service (not a group).
    pub fn log_file(&self, service: &str) -> Result<PathBuf, AgentError> {
        self.services()
            .iter()
            .find(|(_, s)| s.name == service)
            .map(|(_, s)| s.log_file.clone())
            .ok_or_else(|| AgentError::ServiceNotFound {
                name: service.to_owned(),
            })
    }

    /// Starts pools first and waits for them before starting nginx. Returns the
    /// services that were started; for a group or `all`, members already
    /// running are skipped rather than reported as errors.
    pub async fn start(&self, name: &str) -> anyhow::Result<Vec<String>> {
        if name == ALL || name == plan::NGINX {
            self.repick_nginx_port().await?;
        }
        let targets = match self.resolve(name) {
            Ok(targets) => targets,
            Err(AgentError::ServiceNotFound { .. }) if name == ALL => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let single = targets.len() == 1;
        let (nginx, pools): (Vec<_>, Vec<_>) = targets
            .into_iter()
            .partition(|(kind, _)| *kind == ServiceKind::Nginx);

        let mut started = Vec::new();
        for (_, service) in &pools {
            match service.start().await {
                Ok(()) => started.push(service.clone()),
                Err(ServiceError::AlreadyRunning) if !single => {}
                Err(err) => return Err(service_error(service, err)),
            }
        }
        if !nginx.is_empty() {
            for service in &started {
                service.settle(SETTLE_TIMEOUT).await;
            }
        }
        for (_, service) in &nginx {
            match service.start().await {
                Ok(()) => started.push(service.clone()),
                Err(ServiceError::AlreadyRunning) if !single => {}
                Err(err) => return Err(service_error(service, err)),
            }
        }
        Ok(started.into_iter().map(|s| s.name).collect())
    }

    /// Stops nginx first, then the pools.
    pub async fn stop(&self, name: &str) -> anyhow::Result<Vec<String>> {
        let targets = match self.resolve(name) {
            Ok(targets) => targets,
            Err(AgentError::ServiceNotFound { .. }) if name == ALL => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let (nginx, pools): (Vec<_>, Vec<_>) = targets
            .into_iter()
            .partition(|(kind, _)| *kind == ServiceKind::Nginx);
        for (_, service) in &nginx {
            service.stop().await;
        }
        for (_, service) in &pools {
            service.stop().await;
        }
        Ok(nginx
            .iter()
            .chain(pools.iter())
            .map(|(_, s)| s.name.clone())
            .collect())
    }

    pub async fn restart(&self, name: &str) -> anyhow::Result<Vec<String>> {
        self.stop(name).await?;
        self.start(name).await
    }

    /// A stopped nginx's port is picked again before it starts: its preferred
    /// port when that is free again, a fallback when another program took the
    /// port since. nginx is created again when the pick changed.
    async fn repick_nginx_port(&self) -> anyhow::Result<()> {
        let mut current = self.current.lock().await;
        let Some(run) = &current.nginx else {
            return Ok(());
        };
        if self.nginx_handle().is_some_and(|nginx| {
            !matches!(
                nginx.snapshot().state,
                ServiceState::Stopped | ServiceState::Failed
            )
        }) {
            return Ok(());
        }
        let taken: HashSet<u16> = current.member_ports.values().copied().collect();
        let pick = ports::first_free(&http_candidates(run.preferred), &taken).await;
        if pick.is_none_or(|port| port == run.http_port) {
            return Ok(());
        }
        let dir = run.dir.clone();
        self.remove_nginx().await;
        let pools: Vec<PhpPool> = current.pools.values().cloned().collect();
        let inputs = NginxInputs {
            config: &current.config,
            pools: &pools,
            member_ports: &current.member_ports,
            sites: &current.sites,
        };
        let placed = self.place_nginx(Some(dir), &inputs).await?;
        current.nginx = placed;
        Ok(())
    }

    /// Creates the nginx service from `dir`; nothing is started. Without a
    /// `dir`, shows the `binary_not_found` row instead when sites exist.
    async fn place_nginx(
        &self,
        dir: Option<PathBuf>,
        inputs: &NginxInputs<'_>,
    ) -> anyhow::Result<Option<NginxRun>> {
        let preferred = inputs.config.nginx.http_port;
        let Some(dir) = dir else {
            let missing = !inputs.config.sites.is_empty();
            if missing {
                tracing::warn!("binary_not_found: no nginx is installed, sites are not served");
            }
            *self.missing_nginx() = missing.then(|| missing_nginx_row(preferred));
            return Ok(None);
        };
        *self.missing_nginx() = None;
        let mut taken: HashSet<u16> = inputs.member_ports.values().copied().collect();
        let http_port = assign_port(
            plan::NGINX,
            preferred,
            &http_candidates(preferred),
            &mut taken,
            &self.ctx.events,
        )
        .await?;
        let files = nginx_files(
            &self.layout,
            &dir,
            http_port,
            inputs.pools,
            inputs.member_ports,
            inputs.sites,
        )?;
        write_nginx_config(&self.layout, self.ctx.spawner, &dir, &files, false).await?;
        let spec = plan::nginx_spec(&self.layout, &dir, http_port);
        let graceful = GracefulStop::Command {
            exe: spec.exe.clone(),
            args: plan::nginx_signal_args(&self.layout, "quit"),
        };
        let warnings = port_warning(preferred, http_port).into_iter().collect();
        self.services().push((
            ServiceKind::Nginx,
            spawn_service(spec, graceful, warnings, &self.ctx),
        ));
        Ok(Some(NginxRun {
            dir,
            preferred,
            http_port,
            files,
        }))
    }

    /// Stops nginx and forgets its service.
    async fn remove_nginx(&self) {
        if let Some(nginx) = self.nginx_handle() {
            nginx.stop().await;
            self.services()
                .retain(|(kind, _)| *kind != ServiceKind::Nginx);
            let _ = self
                .ctx
                .state
                .send(StateUpdate::Removed(plan::NGINX.to_owned()));
        }
    }

    /// Re-renders and reloads the running nginx; creates it again when its
    /// slot, its active patch or `[nginx] http_port` changed.
    async fn apply_nginx(
        &self,
        current: &mut Current,
        dir: Option<PathBuf>,
        inputs: &NginxInputs<'_>,
    ) -> anyhow::Result<()> {
        if let (Some(run), Some(dir)) = (&mut current.nginx, &dir)
            && run.dir == *dir
            && run.preferred == inputs.config.nginx.http_port
        {
            let nginx_running = self
                .nginx_handle()
                .is_some_and(|nginx| nginx.snapshot().state == ServiceState::Running);
            let files = nginx_files(
                &self.layout,
                &run.dir,
                run.http_port,
                inputs.pools,
                inputs.member_ports,
                inputs.sites,
            )?;
            // Skips `nginx -t` and the reload, which are most of a reload's time.
            if !(nginx_running && files == run.files) {
                write_nginx_config(
                    &self.layout,
                    self.ctx.spawner,
                    &run.dir,
                    &files,
                    nginx_running,
                )
                .await?;
                run.files = files;
            }
            return Ok(());
        }

        self.remove_nginx().await;
        current.nginx = None;
        let placed = self.place_nginx(dir, inputs).await?;
        current.nginx = placed;
        if let Some(nginx) = self.nginx_handle() {
            nginx
                .start()
                .await
                .map_err(|err| service_error(&nginx, err))?;
            nginx.settle(SETTLE_TIMEOUT).await;
        }
        Ok(())
    }

    /// Applies a changed app.toml without stopping what keeps running.
    pub async fn reload(&self, config: AppConfig) -> anyhow::Result<()> {
        let mut current = self.current.lock().await;
        self.apply(&mut current, config).await
    }

    /// Applies a change of the installed slots, with the current app.toml.
    pub async fn reapply(&self) -> anyhow::Result<()> {
        let mut current = self.current.lock().await;
        let config = current.config.clone();
        self.apply(&mut current, config).await
    }

    /// Starts new pool members, replaces the members of a pool whose active
    /// patch changed (same ports), re-renders and reloads nginx (or replaces
    /// it), then stops members that are gone. A change of a pool's
    /// `max_requests` only takes effect after an agent restart.
    async fn apply(&self, current: &mut Current, config: AppConfig) -> anyhow::Result<()> {
        let desired = Desired::new(&self.layout, &config, &self.slots.snapshot());
        warn_about_restart_only_changes(current, &config);
        setup::prepare(&self.layout, &desired.pools)?;
        self.preflight
            .check(
                &desired.pools,
                desired.nginx_dir.as_deref(),
                self.ctx.spawner,
            )
            .await?;

        // A new active patch means a new php-cgi.exe: its members are stopped
        // and spawned again from the new folder, on the same ports.
        let mut replaced = Vec::new();
        for pool in &desired.pools {
            if current
                .pools
                .get(&pool.slot)
                .is_some_and(|old| old.path != pool.path)
            {
                let group = pool.slot.php_group();
                let old: Vec<ServiceHandle> = self
                    .services()
                    .iter()
                    .filter(|(_, s)| s.group.as_deref() == Some(group.as_str()))
                    .map(|(_, s)| s.clone())
                    .collect();
                for service in &old {
                    service.stop().await;
                }
                self.services()
                    .retain(|(_, s)| s.group.as_deref() != Some(group.as_str()));
                // Recorded now: if this apply fails further on, the next one
                // still sees the members to replace.
                current.pools.insert(pool.slot, pool.clone());
                replaced.push(pool.slot);
            }
        }

        let mut added = Vec::new();
        for pool in &desired.pools {
            for instance in 1..=pool.instances {
                let name = plan::php_member_name(pool.slot, instance);
                let port = match current.member_ports.get(&name) {
                    Some(&port) if replaced.contains(&pool.slot) => port,
                    Some(_) => continue,
                    None => {
                        let mut taken: HashSet<u16> =
                            current.member_ports.values().copied().collect();
                        if let Some(run) = &current.nginx {
                            taken.insert(run.http_port);
                        }
                        let (name, port) = assign_member_port(
                            pool,
                            instance,
                            &HashMap::new(),
                            &mut taken,
                            &self.ctx.events,
                        )
                        .await?;
                        current.member_ports.insert(name, port);
                        port
                    }
                };
                let entry = spawn_member(&self.layout, pool, instance, port, &self.ctx);
                added.push(entry.1.clone());
                let mut services = self.services();
                let at = services
                    .iter()
                    .position(|(kind, _)| *kind == ServiceKind::Nginx)
                    .unwrap_or(services.len());
                services.insert(at, entry);
            }
        }
        for service in &added {
            service.start().await?;
        }
        for service in &added {
            service.settle(SETTLE_TIMEOUT).await;
        }

        let wanted_names: HashSet<String> = desired
            .pools
            .iter()
            .flat_map(|pool| {
                (1..=pool.instances).map(move |instance| plan::php_member_name(pool.slot, instance))
            })
            .collect();
        let mut next_ports = current.member_ports.clone();
        next_ports.retain(|name, _| wanted_names.contains(name));
        let inputs = NginxInputs {
            config: &config,
            pools: &desired.pools,
            member_ports: &next_ports,
            sites: &desired.sites,
        };
        self.apply_nginx(current, desired.nginx_dir, &inputs)
            .await?;

        let removed: Vec<String> = current
            .member_ports
            .keys()
            .filter(|name| !next_ports.contains_key(*name))
            .cloned()
            .collect();
        current.member_ports = next_ports;
        current.pools = desired
            .pools
            .into_iter()
            .map(|pool| (pool.slot, pool))
            .collect();
        current.sites = desired.sites;
        current.config = config;
        // nginx's old workers may still be finishing requests on these members;
        // stopping them now fails those requests. Acceptable for Phase 0.
        for name in removed {
            let handle = self
                .services()
                .iter()
                .find(|(_, s)| s.name == name)
                .map(|(_, s)| s.clone());
            if let Some(handle) = handle {
                handle.stop().await;
            }
            self.services().retain(|(_, s)| s.name != name);
            let _ = self.ctx.state.send(StateUpdate::Removed(name));
        }
        Ok(())
    }
}

fn spawn_member(
    layout: &Layout,
    pool: &PhpPool,
    instance: u8,
    port: u16,
    ctx: &ServiceContext,
) -> Entry {
    let spec = plan::php_member_spec(layout, pool, instance, port);
    (
        ServiceKind::PhpCgi,
        spawn_service(spec, GracefulStop::Kill, Vec::new(), ctx),
    )
}

/// Port for a pool member: the one stored by a previous run, else its default.
async fn assign_member_port(
    pool: &PhpPool,
    instance: u8,
    stored: &HashMap<String, u16>,
    taken: &mut HashSet<u16>,
    events: &EventSender,
) -> anyhow::Result<(String, u16)> {
    let name = plan::php_member_name(pool.slot, instance);
    let default = php_pool_port(pool.slot, instance)?;
    let preferred = stored.get(&name).copied().unwrap_or(default);
    let port = assign_port(&name, preferred, &band_candidates(preferred), taken, events).await?;
    Ok((name, port))
}

/// Picks the first free candidate; announces a move away from `preferred`.
async fn assign_port(
    service: &str,
    preferred: u16,
    candidates: &[u16],
    taken: &mut HashSet<u16>,
    events: &EventSender,
) -> anyhow::Result<u16> {
    let port =
        ports::first_free(candidates, taken)
            .await
            .ok_or_else(|| AgentError::PortUnavailable {
                service: service.to_owned(),
                tried: candidates.to_vec(),
            })?;
    taken.insert(port);
    if port != preferred {
        tracing::warn!(service, old = preferred, new = port, "port_reassigned");
        let _ = events.send(Event::PortReassigned {
            service: service.to_owned(),
            old: preferred,
            new: port,
        });
    }
    Ok(port)
}

fn nginx_files(
    layout: &Layout,
    nginx_dir: &Path,
    http_port: u16,
    pools: &[PhpPool],
    member_ports: &BTreeMap<String, u16>,
    sites: &[Site],
) -> anyhow::Result<Vec<ConfFile>> {
    let upstreams: Vec<Upstream> = pools
        .iter()
        .map(|pool| Upstream {
            name: pool.slot.php_group(),
            ports: (1..=pool.instances)
                .filter_map(|i| {
                    member_ports
                        .get(&plan::php_member_name(pool.slot, i))
                        .copied()
                })
                .collect(),
        })
        .collect();
    Ok(nginx::render(
        layout, nginx_dir, http_port, &upstreams, sites,
    )?)
}

async fn write_nginx_config(
    layout: &Layout,
    spawner: Spawner,
    nginx_dir: &Path,
    files: &[ConfFile],
    reload: bool,
) -> anyhow::Result<()> {
    let exe = plan::nginx_exe(nginx_dir);
    nginx_config::apply(layout, spawner, &exe, files, reload).await?;
    Ok(())
}

/// `port_in_use` naming the process that holds `preferred`, when nginx
/// did not get it.
fn port_warning(preferred: u16, port: u16) -> Option<Warning> {
    if port == preferred {
        return None;
    }
    let mut warning = Warning::new(WarningCode::PortInUse).with("port", preferred);
    if let Some(owner) = ochre_platform::ports::port_owner(preferred) {
        warning = warning.with("pid", owner.pid);
        if let Some(process) = owner.process {
            warning = warning.with("process", process);
        }
    }
    Some(warning)
}

fn missing_nginx_row(http_port: u16) -> Snapshot {
    Snapshot {
        service: plan::NGINX.to_owned(),
        group: None,
        state: ServiceState::Stopped,
        pid: None,
        port: http_port,
        restarts: 0,
        since: rfc3339(SystemTime::now()),
        error: Some(AgentError::ToolNotInstalled { tool: Tool::Nginx }.body()),
        warnings: Vec::new(),
    }
}

fn warn_about_restart_only_changes(current: &Current, new: &AppConfig) {
    for (slot, pool) in &current.pools {
        if pool.max_requests != new.php_settings(*slot).max_requests {
            tracing::warn!(section = %slot.php_group(), "restart_required");
        }
    }
}

fn service_error(service: &ServiceHandle, err: ServiceError) -> anyhow::Error {
    match err {
        ServiceError::AlreadyRunning => AgentError::ServiceAlreadyRunning {
            name: service.name.clone(),
        }
        .into(),
        ServiceError::Gone => anyhow!("the task of {} has stopped", service.name),
    }
}

/// Fails with `binary_not_found` or `vc_runtime_missing` before anything starts.
/// `php-cgi -v` starts a process per pool on every reload, so a binary that
/// passed is not run again until its size or modification time changes.
#[derive(Default)]
pub struct Preflight {
    passed: Mutex<HashMap<PathBuf, (u64, SystemTime)>>,
}

impl Preflight {
    pub async fn check(
        &self,
        pools: &[PhpPool],
        nginx_dir: Option<&Path>,
        spawner: Spawner,
    ) -> anyhow::Result<()> {
        if let Some(dir) = nginx_dir {
            require_file(&plan::nginx_exe(dir))?;
        }
        for pool in pools {
            self.check_php_cgi(&pool.path, spawner).await?;
        }
        Ok(())
    }

    /// `php-cgi -v` in `php_dir`: fails when the VC++ runtime is missing.
    pub async fn check_php_cgi(&self, php_dir: &Path, spawner: Spawner) -> anyhow::Result<()> {
        let php_cgi = php_dir.join("php-cgi.exe");
        require_file(&php_cgi)?;
        let stamp = file_stamp(&php_cgi);
        if stamp.is_some() && self.passed().get(&php_cgi) == stamp.as_ref() {
            return Ok(());
        }
        let status = spawner
            .command(&php_cgi, &["-v".to_owned()], php_dir)
            .status()
            .await
            .with_context(|| format!("cannot run {}", php_cgi.display()))?;
        if let Some(code) = status.code()
            && spawner.platform.is_missing_dll_exit(code)
        {
            return Err(AgentError::VcRuntimeMissing {
                path: php_cgi.display().to_string(),
            }
            .into());
        }
        if let Some(stamp) = stamp {
            self.passed().insert(php_cgi, stamp);
        }
        Ok(())
    }

    fn passed(&self) -> MutexGuard<'_, HashMap<PathBuf, (u64, SystemTime)>> {
        self.passed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn file_stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

fn require_file(path: &Path) -> anyhow::Result<()> {
    if path.is_file() {
        Ok(())
    } else {
        Err(AgentError::BinaryNotFound {
            path: path.display().to_string(),
        }
        .into())
    }
}
