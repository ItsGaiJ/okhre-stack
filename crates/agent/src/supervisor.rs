// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use anyhow::{Context, anyhow};
use ochre_core::certs;
use ochre_core::config::{AppConfig, PhpPool};
use ochre_core::layout::Layout;
use ochre_core::lifecycle::READY_TIMEOUT;
use ochre_core::nginx::{ConfFile, Ports, Renderer, Served, Upstream};
use ochre_core::plan;
use ochre_core::ports::{band_candidates, http_candidates, https_candidates, php_pool_port};
use ochre_core::project::Project;
use ochre_core::service::ServiceKind;
use ochre_core::slots::{Slots, Tool};
use ochre_core::time::rfc3339;
use ochre_core::version::Slot;
use ochre_proto::{HostsStatus, TlsImported, TlsStatus, Warning, WarningCode};
use tokio::sync::broadcast;

use crate::error::AgentError;
use crate::events::{Event, EventSender, ServiceState, Snapshot};
use crate::installer::SlotStore;
use crate::process::Spawner;
use crate::projects::{read_ejected, snippets, user_presets};
use crate::service::{GracefulStop, ServiceContext, ServiceError, ServiceHandle, spawn_service};
use crate::state::{StateSender, StateUpdate};
use crate::tls::Certs;
use crate::{hosts, nginx_config, ports, setup};

pub const ALL: &str = "all";

const SETTLE_TIMEOUT: Duration = READY_TIMEOUT.saturating_add(Duration::from_secs(1));
const RELOAD_WAIT: Duration = Duration::from_secs(2);
const RELOAD_POLL: Duration = Duration::from_millis(20);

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
    /// is installed and projects are enabled.
    missing_nginx: Mutex<Option<Snapshot>>,
    certs: Certs,
}

/// What the running services were built from.
struct Current {
    config: AppConfig,
    /// Every valid project, enabled or not.
    projects: Vec<Project>,
    pools: BTreeMap<Slot, PhpPool>,
    /// As nginx serves them: a local port another program holds is left out.
    served: Vec<Project>,
    /// `local_port_in_use` for each project whose local port is left out.
    blocked: BTreeMap<String, Warning>,
    /// None when no nginx slot is installed.
    nginx: Option<NginxRun>,
    member_ports: BTreeMap<String, u16>,
}

struct NginxRun {
    dir: PathBuf,
    /// `[nginx] http_port`; `http_port` is a fallback when it was taken.
    preferred: u16,
    http_port: u16,
    /// `[nginx] https_port`, and the port taken while a served project uses TLS.
    https_preferred: u16,
    https_port: Option<u16>,
    /// What is in `etc/nginx`, which nginx runs with.
    files: Vec<ConfFile>,
}

/// What nginx's config is rendered from.
struct NginxInputs<'a> {
    config: &'a AppConfig,
    pools: &'a [PhpPool],
    member_ports: &'a BTreeMap<String, u16>,
    served: &'a [Project],
    /// A project is enabled, so nginx should run.
    wanted: bool,
    /// A certificate was issued: nginx reloads even if its config did not change.
    certs_changed: bool,
}

/// What a config, the projects and the installed slots ask to run.
pub struct Desired {
    /// One per PHP version an enabled project uses.
    pub pools: Vec<PhpPool>,
    /// The enabled projects, less those whose PHP version is not installed.
    pub served: Vec<Project>,
    pub wanted: bool,
    /// None when no project is enabled or no nginx is installed.
    pub nginx_dir: Option<PathBuf>,
    /// The enabled projects of each PHP version.
    pub used_by: BTreeMap<Slot, Vec<String>>,
}

impl Desired {
    pub fn new(layout: &Layout, config: &AppConfig, slots: &Slots, projects: &[Project]) -> Self {
        let (pools, missing) = plan::php_pools(layout, config, slots, &plan::php_slots(projects));
        for slot in &missing {
            tracing::warn!(%slot, "slot_not_installed: its projects are not served");
        }
        let enabled: Vec<&Project> = projects.iter().filter(|p| p.enabled).collect();
        let mut used_by: BTreeMap<Slot, Vec<String>> = BTreeMap::new();
        for project in &enabled {
            if let Some(slot) = project.php {
                used_by.entry(slot).or_default().push(project.id.clone());
            }
        }
        let served = enabled
            .iter()
            .filter(|p| p.php.is_none_or(|slot| !missing.contains(&slot)))
            .map(|p| (*p).clone())
            .collect();
        let wanted = !enabled.is_empty();
        Desired {
            pools,
            served,
            wanted,
            nginx_dir: wanted
                .then(|| plan::nginx_dir(layout, config, slots))
                .flatten(),
            used_by,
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
        projects: Vec<Project>,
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
        let supervisor_layout = layout.clone();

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
                projects,
                pools: BTreeMap::new(),
                served: Vec::new(),
                blocked: BTreeMap::new(),
                nginx: None,
                member_ports,
            }),
            preflight,
            slots,
            missing_nginx: Mutex::new(None),
            certs: Certs::new(supervisor_layout),
        };
        // A certificate that cannot be issued fails `nginx -t`, and nginx
        // then starts with the config it ran before.
        if let Err(err) = supervisor.certs.prepare(&desired.served) {
            tracing::error!("cannot issue certificates: {err:#}");
        }
        {
            let mut current = supervisor.current.lock().await;
            let (served, blocked) = leave_out_taken_local_ports(&supervisor.layout, desired.served);
            let inputs = NginxInputs {
                config: &current.config,
                pools: &desired.pools,
                member_ports: &current.member_ports,
                served: &served,
                wanted: desired.wanted,
                certs_changed: false,
            };
            let placed = supervisor
                .place_nginx(desired.nginx_dir, &inputs, true)
                .await?;
            current.nginx = placed;
            current.pools = desired
                .pools
                .into_iter()
                .map(|pool| (pool.slot, pool))
                .collect();
            current.served = served;
            current.blocked = blocked;
            supervisor.record_hosts(&current.projects);
        }
        supervisor.publish_used_by(&desired.used_by).await;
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

    /// The valid projects, enabled or not.
    pub async fn projects(&self) -> Vec<Project> {
        self.current.lock().await.projects.clone()
    }

    /// The ports nginx serves domains on: `[nginx] http_port` or its
    /// fallback, and the HTTPS one while a served project uses TLS.
    pub async fn ports(&self) -> Ports {
        let current = self.current.lock().await;
        current.nginx.as_ref().map_or(
            Ports {
                http: current.config.nginx.http_port,
                https: None,
            },
            NginxRun::ports,
        )
    }

    /// `local_port_in_use` per project id, for the projects whose local port
    /// another program holds.
    pub async fn blocked_local_ports(&self) -> BTreeMap<String, Warning> {
        self.current.lock().await.blocked.clone()
    }

    /// The server blocks a project's preset gives it now, for `project.eject`.
    pub async fn render_project(&self, project: &Project) -> anyhow::Result<String> {
        let current = self.current.lock().await;
        let (dir, ports) = match &current.nginx {
            Some(run) => (run.dir.clone(), run.ports()),
            None => (
                plan::nginx_dir(&self.layout, &current.config, &self.slots.snapshot())
                    .ok_or(AgentError::ToolNotInstalled { tool: Tool::Nginx })?,
                Ports {
                    http: current.config.nginx.http_port,
                    https: None,
                },
            ),
        };
        let presets = user_presets(&self.layout)?;
        let renderer = Renderer::new(&self.layout, &dir, ports, &presets)?;
        Ok(renderer.render_project(project, snippets(&self.layout, &project.id))?)
    }

    pub async fn hosts_status(&self) -> HostsStatus {
        let current = self.current.lock().await;
        hosts::status(&self.layout, &current.projects)
    }

    pub fn tls_status(&self) -> TlsStatus {
        self.certs.status()
    }

    /// Takes mkcert's CA and issues every certificate again from it.
    pub async fn import_mkcert(&self, replace: bool) -> anyhow::Result<TlsImported> {
        let mut current = self.current.lock().await;
        let mut imported = self.certs.import_mkcert(replace)?;
        let config = current.config.clone();
        let projects = current.projects.clone();
        imported.reissued = self.apply(&mut current, config, projects).await?;
        Ok(imported)
    }

    /// Renews the certificates that expire soon and reloads nginx if any was.
    pub async fn renew_certificates(&self) -> anyhow::Result<Vec<String>> {
        let mut current = self.current.lock().await;
        let config = current.config.clone();
        let projects = current.projects.clone();
        self.apply(&mut current, config, projects).await
    }

    /// Writes `run/hosts.wanted`; when it changed and the hosts file does not
    /// match, says so to the clients.
    fn record_hosts(&self, projects: &[Project]) {
        match hosts::write_wanted(&self.layout, projects) {
            Ok(true) => {
                let status = hosts::status(&self.layout, projects);
                if !status.in_sync {
                    tracing::info!(missing = ?status.missing, extra = ?status.extra, "hosts_out_of_sync");
                    let _ = self.ctx.events.send(Event::HostsOutOfSync {
                        missing: status.missing,
                        extra: status.extra,
                    });
                }
            }
            Ok(false) => {}
            Err(err) => tracing::warn!("cannot write run/hosts.wanted: {err:#}"),
        }
    }

    /// Shows on each pool member the enabled projects that need it.
    async fn publish_used_by(&self, used_by: &BTreeMap<Slot, Vec<String>>) {
        let by_group: HashMap<String, &Vec<String>> = used_by
            .iter()
            .map(|(slot, ids)| (slot.php_group(), ids))
            .collect();
        let members: Vec<ServiceHandle> = self
            .services()
            .iter()
            .filter(|(kind, _)| *kind == ServiceKind::PhpCgi)
            .map(|(_, s)| s.clone())
            .collect();
        for member in members {
            let ids = member
                .group
                .as_ref()
                .and_then(|group| by_group.get(group))
                .map(|ids| (*ids).clone())
                .unwrap_or_default();
            member.set_used_by(ids).await;
        }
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
        let mut taken: HashSet<u16> = current.member_ports.values().copied().collect();
        let pick = ports::first_free(&http_candidates(run.preferred), &taken).await;
        taken.extend(pick);
        let https_pick = match run.https_port {
            Some(_) => ports::first_free(&https_candidates(run.https_preferred), &taken).await,
            None => None,
        };
        let http_same = pick.is_none_or(|port| port == run.http_port);
        let https_same =
            run.https_port.is_none() || https_pick.is_none_or(|port| Some(port) == run.https_port);
        if http_same && https_same {
            return Ok(());
        }
        let dir = run.dir.clone();
        self.remove_nginx().await;
        let pools: Vec<PhpPool> = current.pools.values().cloned().collect();
        let inputs = NginxInputs {
            config: &current.config,
            pools: &pools,
            member_ports: &current.member_ports,
            served: &current.served,
            wanted: true,
            certs_changed: false,
        };
        let placed = self.place_nginx(Some(dir), &inputs, false).await?;
        current.nginx = placed;
        Ok(())
    }

    /// Creates the nginx service from `dir`; nothing is started. Without a
    /// `dir`, shows the `binary_not_found` row instead when projects are
    /// enabled. At agent start (`at_start`), a config that fails leaves the
    /// one nginx ran before in place, so a broken snippet does not keep every
    /// project down.
    async fn place_nginx(
        &self,
        dir: Option<PathBuf>,
        inputs: &NginxInputs<'_>,
        at_start: bool,
    ) -> anyhow::Result<Option<NginxRun>> {
        let preferred = inputs.config.nginx.http_port;
        let Some(dir) = dir else {
            let missing = inputs.wanted;
            if missing {
                tracing::warn!("binary_not_found: no nginx is installed, projects are not served");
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
        let https_preferred = inputs.config.nginx.https_port;
        let https_port = if wants_https(inputs.served) {
            Some(
                assign_port(
                    plan::NGINX,
                    https_preferred,
                    &https_candidates(https_preferred),
                    &mut taken,
                    &self.ctx.events,
                )
                .await?,
            )
        } else {
            None
        };
        let ports = Ports {
            http: http_port,
            https: https_port,
        };
        let written = match nginx_files(
            &self.layout,
            &dir,
            ports,
            inputs.pools,
            inputs.member_ports,
            inputs.served,
        ) {
            Ok(files) => write_nginx_config(&self.layout, self.ctx.spawner, &dir, &files, None)
                .await
                .map(|()| files),
            Err(err) => Err(err),
        };
        let files = match written {
            Ok(files) => files,
            Err(err) if at_start && self.layout.nginx_conf_dir().join("nginx.conf").is_file() => {
                tracing::error!("{err:#}; nginx starts with the config it ran before");
                // Unknown: the next apply tests and writes again.
                Vec::new()
            }
            Err(err) => return Err(err),
        };
        let spec = plan::nginx_spec(&self.layout, &dir, http_port);
        let graceful = GracefulStop::Command {
            exe: spec.exe.clone(),
            args: plan::nginx_signal_args(&self.layout, "quit"),
        };
        let warnings = port_warning(preferred, http_port)
            .into_iter()
            .chain(https_port.and_then(|port| port_warning(https_preferred, port)))
            .collect();
        self.services().push((
            ServiceKind::Nginx,
            spawn_service(spec, graceful, warnings, &self.ctx),
        ));
        Ok(Some(NginxRun {
            dir,
            preferred,
            http_port,
            https_preferred,
            https_port,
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
    /// slot, its active patch or a port changed, or when HTTPS starts or stops
    /// being needed.
    async fn apply_nginx(
        &self,
        current: &mut Current,
        dir: Option<PathBuf>,
        inputs: &NginxInputs<'_>,
    ) -> anyhow::Result<()> {
        if let (Some(run), Some(dir)) = (&mut current.nginx, &dir)
            && run.dir == *dir
            && run.preferred == inputs.config.nginx.http_port
            && run.https_preferred == inputs.config.nginx.https_port
            && run.https_port.is_some() == wants_https(inputs.served)
        {
            let master = self
                .nginx_handle()
                .map(|nginx| nginx.snapshot())
                .filter(|snapshot| snapshot.state == ServiceState::Running)
                .and_then(|snapshot| snapshot.pid);
            let nginx_running = master.is_some();
            let files = nginx_files(
                &self.layout,
                &run.dir,
                run.ports(),
                inputs.pools,
                inputs.member_ports,
                inputs.served,
            )?;
            // Skips `nginx -t` and the reload, which are most of a reload's time.
            if !(nginx_running && files == run.files && !inputs.certs_changed) {
                write_nginx_config(&self.layout, self.ctx.spawner, &run.dir, &files, master)
                    .await?;
                run.files = files;
            }
            return Ok(());
        }

        self.remove_nginx().await;
        current.nginx = None;
        let placed = self.place_nginx(dir, inputs, false).await?;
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

    /// Applies a changed app.toml and project files without stopping what
    /// keeps running.
    pub async fn reload(&self, config: AppConfig, projects: Vec<Project>) -> anyhow::Result<()> {
        let mut current = self.current.lock().await;
        self.apply(&mut current, config, projects).await?;
        Ok(())
    }

    /// Applies a changed app.toml with the current projects.
    pub async fn set_config(&self, config: AppConfig) -> anyhow::Result<()> {
        let mut current = self.current.lock().await;
        let projects = current.projects.clone();
        self.apply(&mut current, config, projects).await?;
        Ok(())
    }

    /// Applies changed projects with the current app.toml.
    pub async fn set_projects(&self, projects: Vec<Project>) -> anyhow::Result<()> {
        let mut current = self.current.lock().await;
        let config = current.config.clone();
        self.apply(&mut current, config, projects).await?;
        Ok(())
    }

    /// A pool whose `max_requests` changed keeps its running members, which
    /// take the new value when they restart; until then their status shows
    /// `restart_required`.
    async fn require_restarts(&self, current: &Current, pools: &[PhpPool], replaced: &[Slot]) {
        for pool in pools {
            let changed = current
                .pools
                .get(&pool.slot)
                .is_some_and(|old| old.max_requests != pool.max_requests);
            if !changed || replaced.contains(&pool.slot) {
                continue;
            }
            tracing::info!(group = %pool.slot.php_group(), "restart_required");
            for instance in 1..=pool.instances {
                let name = plan::php_member_name(pool.slot, instance);
                let Some(&port) = current.member_ports.get(&name) else {
                    continue;
                };
                let handle = self
                    .services()
                    .iter()
                    .find(|(_, s)| s.name == name)
                    .map(|(_, s)| s.clone());
                if let Some(handle) = handle {
                    let spec = plan::php_member_spec(&self.layout, pool, instance, port);
                    let warning =
                        Warning::new(WarningCode::RestartRequired).with("reason", "max_requests");
                    handle.respec(spec, warning).await;
                }
            }
        }
    }

    /// Applies a change of the installed slots, with the current app.toml.
    pub async fn reapply(&self) -> anyhow::Result<()> {
        let mut current = self.current.lock().await;
        let config = current.config.clone();
        let projects = current.projects.clone();
        self.apply(&mut current, config, projects).await?;
        Ok(())
    }

    /// Issues missing or expiring certificates, starts new pool members,
    /// replaces the members of a pool whose active patch changed (same
    /// ports), re-renders and reloads nginx (or replaces it), then stops
    /// members that are gone. A change of a pool's `max_requests` takes
    /// effect when its members restart. The ids of the certificates issued.
    async fn apply(
        &self,
        current: &mut Current,
        config: AppConfig,
        projects: Vec<Project>,
    ) -> anyhow::Result<Vec<String>> {
        let desired = Desired::new(&self.layout, &config, &self.slots.snapshot(), &projects);
        setup::prepare(&self.layout, &desired.pools)?;
        self.preflight
            .check(
                &desired.pools,
                desired.nginx_dir.as_deref(),
                self.ctx.spawner,
            )
            .await?;
        let issued = self.certs.prepare(&desired.served)?;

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

        self.require_restarts(current, &desired.pools, &replaced)
            .await;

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
        let (served, blocked) = leave_out_taken_local_ports(&self.layout, desired.served);
        let inputs = NginxInputs {
            config: &config,
            pools: &desired.pools,
            member_ports: &next_ports,
            served: &served,
            wanted: desired.wanted,
            certs_changed: !issued.is_empty(),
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
        current.served = served;
        current.blocked = blocked;
        current.config = config;
        self.record_hosts(&projects);
        current.projects = projects;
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
        self.publish_used_by(&desired.used_by).await;
        Ok(issued)
    }
}

impl NginxRun {
    fn ports(&self) -> Ports {
        Ports {
            http: self.http_port,
            https: self.https_port,
        }
    }
}

/// nginx listens for HTTPS while a served project uses TLS.
fn wants_https(served: &[Project]) -> bool {
    served.iter().any(certs::wants_certificate)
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
    ports: Ports,
    pools: &[PhpPool],
    member_ports: &BTreeMap<String, u16>,
    served: &[Project],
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
    let presets = user_presets(layout)?;
    let renderer = Renderer::new(layout, nginx_dir, ports, &presets)?;
    let ejected = served
        .iter()
        .map(|project| {
            project
                .ejected
                .then(|| read_ejected(layout, &project.id))
                .transpose()
        })
        .collect::<anyhow::Result<Vec<Option<String>>>>()?;
    let served: Vec<Served<'_>> = served
        .iter()
        .zip(&ejected)
        .map(|(project, ejected)| Served {
            project,
            snippets: snippets(layout, &project.id),
            ejected: ejected.as_deref(),
        })
        .collect();
    Ok(renderer.render(&upstreams, &served)?)
}

/// Writes nginx's config; with the running nginx's `master`, reloads it and
/// waits until its new workers serve.
async fn write_nginx_config(
    layout: &Layout,
    spawner: Spawner,
    nginx_dir: &Path,
    files: &[ConfFile],
    master: Option<u32>,
) -> anyhow::Result<()> {
    let exe = plan::nginx_exe(nginx_dir);
    let before = master.map(|master| nginx_workers(spawner, master, &exe));
    nginx_config::apply(layout, spawner, &exe, files, master.is_some()).await?;
    if let (Some(master), Some(before)) = (master, before)
        && !before.is_empty()
    {
        wait_for_new_workers(spawner, master, &exe, &before).await;
    }
    Ok(())
}

/// The worker processes of the nginx whose master is `master`: the other
/// processes in the job running the same nginx.exe.
fn nginx_workers(spawner: Spawner, master: u32, exe: &Path) -> HashSet<u32> {
    spawner
        .platform
        .contained_processes()
        .into_iter()
        .filter(|&pid| pid != master)
        .filter(|&pid| {
            ochre_platform::ports::process_path(pid).is_some_and(|path| {
                path.to_string_lossy()
                    .eq_ignore_ascii_case(&exe.to_string_lossy())
            })
        })
        .collect()
}

/// A reload has taken effect once a new worker runs and the old ones are gone.
/// Old workers finishing a long request may outlive the wait: the reload
/// returns anyway after `RELOAD_WAIT`.
async fn wait_for_new_workers(spawner: Spawner, master: u32, exe: &Path, before: &HashSet<u32>) {
    let started = std::time::Instant::now();
    loop {
        let now = nginx_workers(spawner, master, exe);
        if now.iter().any(|pid| !before.contains(pid)) && now.is_disjoint(before) {
            tracing::info!(ms = started.elapsed().as_millis(), "nginx workers replaced");
            return;
        }
        if started.elapsed() >= RELOAD_WAIT {
            tracing::warn!(old = ?before.intersection(&now).collect::<Vec<_>>(), "nginx workers not replaced in time");
            return;
        }
        tokio::time::sleep(RELOAD_POLL).await;
    }
}

/// The projects as nginx serves them: a local port that a program other than
/// Ochre's nginx listens on is left out, so nginx can still start, and the
/// project gets `local_port_in_use`. The port is never moved: people type it.
fn leave_out_taken_local_ports(
    layout: &Layout,
    served: Vec<Project>,
) -> (Vec<Project>, BTreeMap<String, Warning>) {
    let ours = layout.bin_dir(Tool::Nginx);
    let mut blocked = BTreeMap::new();
    let served = served
        .into_iter()
        .map(|mut project| {
            if let Some(port) = project.local_port
                && let Some(owner) = ochre_platform::ports::port_owners(port)
                    .into_iter()
                    .find(|owner| !owner.path.as_deref().is_some_and(|path| is_under(path, &ours)))
            {
                tracing::warn!(project = %project.id, port, pid = owner.pid, process = ?owner.process, "local_port_in_use");
                blocked.insert(
                    project.id.clone(),
                    owner_warning(WarningCode::LocalPortInUse, port, Some(owner)),
                );
                project.local_port = None;
            }
            project
        })
        .collect();
    (served, blocked)
}

/// Windows paths ignore case.
fn is_under(path: &Path, dir: &Path) -> bool {
    let path = path.to_string_lossy().to_lowercase();
    let dir = dir.to_string_lossy().to_lowercase();
    path.strip_prefix(dir.trim_end_matches(['\\', '/']))
        .is_some_and(|rest| rest.starts_with(['\\', '/']))
}

/// `code` with `port`, and the `pid` and `process` of who holds it when known.
fn owner_warning(
    code: WarningCode,
    port: u16,
    owner: Option<ochre_platform::ports::PortOwner>,
) -> Warning {
    let mut warning = Warning::new(code).with("port", port);
    if let Some(owner) = owner {
        warning = warning.with("pid", owner.pid);
        if let Some(process) = owner.process {
            warning = warning.with("process", process);
        }
    }
    warning
}

/// `port_in_use` naming the process that holds `preferred`, when nginx
/// did not get it.
fn port_warning(preferred: u16, port: u16) -> Option<Warning> {
    if port == preferred {
        return None;
    }
    Some(owner_warning(
        WarningCode::PortInUse,
        preferred,
        ochre_platform::ports::port_owner(preferred),
    ))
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
        used_by: Vec::new(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, local_port: u16) -> Project {
        let text = format!(
            "path = \"D:/www/{id}\"
preset = \"static\"
"
        );
        let checks = ochre_core::project::Checks {
            is_dir: &|_| true,
            preset_exists: &|_| true,
        };
        let mut project = ochre_core::project::parse(id, &text, &checks).unwrap().0;
        // Test ports come from the OS, outside the range a file may name.
        project.local_port = Some(local_port);
        project
    }

    #[test]
    fn a_local_port_held_by_another_program_is_left_out() {
        let held = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let held_port = held.local_addr().unwrap().port();
        let free_port = {
            let probe = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
            probe.local_addr().unwrap().port()
        };
        let layout = Layout::new(Path::new("D:/ochre"));
        let (served, blocked) = leave_out_taken_local_ports(
            &layout,
            vec![project("shop", held_port), project("blog", free_port)],
        );
        assert_eq!(served[0].local_port, None);
        assert_eq!(served[1].local_port, Some(free_port));
        assert_eq!(blocked.keys().collect::<Vec<_>>(), ["shop"]);
        let warning = &blocked["shop"];
        assert_eq!(warning.code, WarningCode::LocalPortInUse);
        assert_eq!(warning.params["pid"], std::process::id());
    }

    #[test]
    fn ochres_own_binaries_are_recognised_by_folder() {
        let bin = Path::new(r"D:\Ochre\bin\nginx");
        assert!(is_under(
            Path::new(r"d:\ochre\BIN\nginx\1.30.8\nginx.exe"),
            bin
        ));
        assert!(!is_under(
            Path::new(r"D:\Ochre\bin\nginx-old\nginx.exe"),
            bin
        ));
        assert!(!is_under(Path::new(r"C:\wamp\bin\nginx\nginx.exe"), bin));
    }
}
