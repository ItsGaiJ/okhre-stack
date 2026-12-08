// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use anyhow::{Context, anyhow};
use ochre_core::certs;
use ochre_core::config::{AppConfig, PhpPool};
use ochre_core::layout::Layout;
use ochre_core::lifecycle::FIRST_READY_TIMEOUT;
use ochre_core::nginx::{ConfFile, Ports, Renderer, Served, Upstream};
use ochre_core::plan;
use ochre_core::ports::{
    band_candidates, http_candidates, https_candidates, php_dispatcher_port, php_pool_port,
};
use ochre_core::process::process_spec;
use ochre_core::project::Project;
use ochre_core::service::{ServiceKind, ServiceSpec};
use ochre_core::slots::{SlotKey, Slots, Tool};
use ochre_core::time::rfc3339;
use ochre_core::version::Slot;
use ochre_proto::{HostsStatus, TlsImported, TlsStatus, Warning, WarningCode};
use tokio::sync::{broadcast, watch};

use crate::dispatcher::{Dispatcher, Factory, Member};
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

const SETTLE_TIMEOUT: Duration = FIRST_READY_TIMEOUT.saturating_add(Duration::from_secs(1));
/// A call that starts MySQL waits this long: its first start initialises
/// the data folder (10–30 s) before mysqld runs.
const INIT_SETTLE_TIMEOUT: Duration = Duration::from_secs(90);
const RELOAD_WAIT: Duration = Duration::from_secs(2);
const RELOAD_POLL: Duration = Duration::from_millis(20);
const MYSQL_STOP_WAIT: Duration = Duration::from_secs(60);
const REDIS_STOP_WAIT: Duration = Duration::from_secs(30);

type Entry = (ServiceKind, ServiceHandle);

/// A PHP version: its dispatcher and php-cgi members.
type Pool = Dispatcher<PhpMembers>;

pub struct Supervisor {
    layout: Layout,
    ctx: ServiceContext,
    /// nginx; the PHP versions are in `pools`.
    services: Mutex<Vec<Entry>>,
    pools: Mutex<BTreeMap<Slot, Pool>>,
    /// MySQL, Redis, Mailpit and RustFS.
    tools: Mutex<BTreeMap<SlotKey, ToolRun>>,
    /// The processes of the enabled projects, by service name (`shop/queue`).
    processes: Mutex<BTreeMap<String, ProcessRun>>,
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
}

/// A MySQL, Redis, Mailpit or RustFS service, the spec it was made from and
/// its `run` switch.
struct ToolRun {
    handle: ServiceHandle,
    spec: ServiceSpec,
    run: bool,
}

/// A project's process, the spec it was made from and its `autostart`.
struct ProcessRun {
    handle: ServiceHandle,
    spec: ServiceSpec,
    autostart: bool,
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
    upstreams: &'a [Upstream],
    /// The ports of the PHP versions, which nginx must not take.
    taken: HashSet<u16>,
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
        let (pools, missing) =
            plan::php_pools(layout, config, slots, &plan::php_slots(config, projects));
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
        let supervisor_layout = layout.clone();
        let supervisor = Supervisor {
            layout,
            ctx,
            services: Mutex::new(Vec::new()),
            pools: Mutex::new(BTreeMap::new()),
            tools: Mutex::new(BTreeMap::new()),
            processes: Mutex::new(BTreeMap::new()),
            current: tokio::sync::Mutex::new(Current {
                config,
                projects,
                pools: BTreeMap::new(),
                served: Vec::new(),
                blocked: BTreeMap::new(),
                nginx: None,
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
        for pool in &desired.pools {
            supervisor.add_pool(pool).await?;
        }
        {
            let mut current = supervisor.current.lock().await;
            let (served, blocked) = leave_out_taken_local_ports(&supervisor.layout, desired.served);
            let upstreams = supervisor.upstreams(&desired.pools);
            let inputs = NginxInputs {
                config: &current.config,
                upstreams: &upstreams,
                taken: supervisor.php_ports(),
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
            supervisor.apply_tools(&current.config, false).await?;
            supervisor.apply_processes(&current.projects, false).await;
        }
        supervisor.publish_used_by(&desired.used_by).await;
        Ok(supervisor)
    }

    fn services(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.services.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pools(&self) -> MutexGuard<'_, BTreeMap<Slot, Pool>> {
        self.pools.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tools(&self) -> MutexGuard<'_, BTreeMap<SlotKey, ToolRun>> {
        self.tools.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tool_handles(&self) -> Vec<ServiceHandle> {
        self.tools()
            .values()
            .map(|tool| tool.handle.clone())
            .collect()
    }

    fn processes(&self) -> MutexGuard<'_, BTreeMap<String, ProcessRun>> {
        self.processes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn process_handles(&self) -> Vec<ServiceHandle> {
        self.processes()
            .values()
            .map(|process| process.handle.clone())
            .collect()
    }

    /// Whether the service of a MySQL, Redis, Mailpit or RustFS slot is
    /// started (running, starting or restarting).
    pub fn tool_is_up(&self, key: SlotKey) -> bool {
        self.tools().get(&key).is_some_and(|tool| {
            !matches!(
                tool.handle.state(),
                ServiceState::Stopped | ServiceState::Failed
            )
        })
    }

    /// Starts a slot's service, and waits as long as its start may take
    /// (minutes for MySQL upgrading its data); its state then.
    pub async fn start_tool(&self, key: SlotKey) -> anyhow::Result<Option<ServiceState>> {
        let Some((handle, spec)) = self.tool(key) else {
            return Ok(None);
        };
        match handle.start().await {
            Ok(()) | Err(ServiceError::AlreadyRunning) => {}
            Err(err) => return Err(service_error(&handle, err)),
        }
        Ok(Some(handle.settle(start_wait(&spec)).await))
    }

    /// A slot's service once it is done starting, if it was; None when the
    /// slot has none.
    pub async fn tool_settled(&self, key: SlotKey) -> Option<ServiceState> {
        let (handle, spec) = self.tool(key)?;
        Some(handle.settle(start_wait(&spec)).await)
    }

    /// Stops a slot's service and waits until it has.
    pub async fn stop_tool(&self, key: SlotKey) {
        if let Some((handle, _)) = self.tool(key) {
            handle.stop().await;
        }
    }

    fn tool(&self, key: SlotKey) -> Option<(ServiceHandle, ServiceSpec)> {
        self.tools()
            .get(&key)
            .map(|tool| (tool.handle.clone(), tool.spec.clone()))
    }

    fn pool_list(&self) -> Vec<Pool> {
        self.pools().values().cloned().collect()
    }

    fn pool_of_group(&self, group: &str) -> Option<Pool> {
        self.pools()
            .values()
            .find(|pool| pool.group() == group)
            .cloned()
    }

    /// Creates a PHP version's dispatcher and members; nothing is started.
    async fn add_pool(&self, pool: &PhpPool) -> anyhow::Result<Pool> {
        let group = pool.slot.php_group();
        let preferred = php_dispatcher_port(pool.slot)?;
        let mut taken = self.php_ports();
        if let Some(nginx) = self.nginx_handle() {
            taken.insert(nginx.port);
        }
        let port = assign_port(
            &group,
            preferred,
            &band_candidates(preferred),
            &mut taken,
            &self.ctx.events,
        )
        .await?;
        let members = PhpMembers {
            layout: self.layout.clone(),
            ctx: self.ctx.clone(),
        };
        let created = Pool::new(members, pool.clone(), port).await?;
        self.pools().insert(pool.slot, created.clone());
        Ok(created)
    }

    /// The ports of every PHP version's dispatcher and members.
    fn php_ports(&self) -> HashSet<u16> {
        self.pools().values().flat_map(Pool::ports).collect()
    }

    /// nginx's upstream for each pool: its dispatcher's port.
    fn upstreams(&self, pools: &[PhpPool]) -> Vec<Upstream> {
        let running = self.pools();
        pools
            .iter()
            .filter_map(|pool| running.get(&pool.slot))
            .map(|pool| Upstream {
                name: pool.group().to_owned(),
                port: pool.port(),
            })
            .collect()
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

    /// The PHP versions' members first, then nginx, the other tools, and the
    /// projects' processes.
    pub fn status(&self) -> Vec<Snapshot> {
        let mut status: Vec<Snapshot> = self.pool_list().iter().flat_map(Pool::status).collect();
        status.extend(self.services().iter().map(|(_, s)| s.snapshot()));
        status.extend(self.missing_nginx().clone());
        status.extend(self.tool_handles().iter().map(ServiceHandle::snapshot));
        status.extend(self.process_handles().iter().map(ServiceHandle::snapshot));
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

    pub fn ca_not_after(&self) -> Option<SystemTime> {
        self.certs.ca_not_after()
    }

    /// The processes in the agent's job: its services and their children.
    pub fn contained_processes(&self) -> Vec<u32> {
        self.ctx.spawner.platform.contained_processes()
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
        let pools: Vec<(Slot, Pool)> = self
            .pools()
            .iter()
            .map(|(slot, pool)| (*slot, pool.clone()))
            .collect();
        for (slot, pool) in pools {
            pool.set_used_by(used_by.get(&slot).cloned().unwrap_or_default())
                .await;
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
        if let Some(pool) = self.pool_of_group(group) {
            return pool.failure();
        }
        self.services()
            .iter()
            .map(|(_, service)| service.snapshot())
            .chain(self.tool_handles().iter().map(ServiceHandle::snapshot))
            .find(|s| {
                (s.service == group || s.group.as_deref() == Some(group))
                    && s.state != ServiceState::Running
            })
            .map(|s| s.service)
    }

    /// `name` is a service (`php84-2`, `nginx`, `mysql-8.4`, `shop/queue`), a
    /// PHP version (`php84`) or `all`. With `starting`, `all` leaves out the
    /// tools whose `run` is off and the processes without `autostart`.
    fn resolve(&self, name: &str, starting: bool) -> Result<Vec<Target>, AgentError> {
        let found: Vec<Target> = if name == ALL {
            let tools: Vec<ServiceHandle> = self
                .tools()
                .values()
                .filter(|tool| tool.run || !starting)
                .map(|tool| tool.handle.clone())
                .collect();
            let processes: Vec<ServiceHandle> = self
                .processes()
                .values()
                .filter(|process| process.autostart || !starting)
                .map(|process| process.handle.clone())
                .collect();
            self.pool_list()
                .into_iter()
                .map(Target::Pool)
                .chain(
                    self.services()
                        .iter()
                        .map(|(_, s)| Target::Service(s.clone())),
                )
                .chain(tools.into_iter().map(Target::Service))
                .chain(processes.into_iter().map(Target::Service))
                .collect()
        } else if let Some(pool) = self.pool_of_group(name) {
            vec![Target::Pool(pool)]
        } else if let Some(member) = self.pool_list().iter().find_map(|pool| pool.member(name)) {
            vec![Target::Service(member)]
        } else {
            self.services()
                .iter()
                .map(|(_, s)| s.clone())
                .chain(self.tool_handles())
                .chain(self.process_handles())
                .filter(|s| s.name == name)
                .map(Target::Service)
                .collect()
        };
        if found.is_empty() && name != ALL {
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
        self.pool_list()
            .iter()
            .find_map(|pool| pool.member(service))
            .map(|member| member.log_file.clone())
            .or_else(|| {
                self.services()
                    .iter()
                    .map(|(_, s)| s.clone())
                    .chain(self.tool_handles())
                    .chain(self.process_handles())
                    .find(|s| s.name == service)
                    .map(|s| s.log_file.clone())
            })
            .ok_or_else(|| AgentError::ServiceNotFound {
                name: service.to_owned(),
            })
    }

    /// Starts the PHP versions first (their dispatcher and `min` members) and
    /// waits for them before starting nginx. Returns the services started;
    /// for `all`, what already runs is skipped rather than reported as an error.
    pub async fn start(&self, name: &str) -> anyhow::Result<Vec<String>> {
        if name == ALL || name == plan::NGINX {
            self.repick_nginx_port().await?;
        }
        let targets = self.resolve(name, true)?;
        let single = name != ALL;
        let mut started = Vec::new();
        let mut settle = Vec::new();
        for target in &targets {
            if let Target::Pool(pool) = target {
                if pool.is_running() && single {
                    return Err(AgentError::ServiceAlreadyRunning {
                        name: name.to_owned(),
                    }
                    .into());
                }
                started.extend(pool.start().await?);
                settle.push(pool.clone());
            }
        }
        for pool in &settle {
            pool.settle(SETTLE_TIMEOUT).await;
        }
        for target in &targets {
            if let Target::Service(service) = target {
                match service.start().await {
                    Ok(()) => started.push(service.name.clone()),
                    Err(ServiceError::AlreadyRunning) if !single => {}
                    Err(err) => return Err(service_error(service, err)),
                }
            }
        }
        Ok(started)
    }

    /// Stops the projects' processes first, then the tools, nginx, and the
    /// PHP versions.
    pub async fn stop(&self, name: &str) -> anyhow::Result<Vec<String>> {
        let targets = self.resolve(name, false)?;
        let mut stopped = Vec::new();
        for target in targets.iter().rev() {
            if let Target::Service(service) = target {
                service.stop().await;
                stopped.push(service.name.clone());
            }
        }
        for target in &targets {
            if let Target::Pool(pool) = target {
                stopped.extend(pool.stop().await);
            }
        }
        Ok(stopped)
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
        let mut taken = self.php_ports();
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
        let upstreams = self.upstreams(&pools);
        let inputs = NginxInputs {
            config: &current.config,
            upstreams: &upstreams,
            taken: self.php_ports(),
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
        let mut taken = inputs.taken.clone();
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
        let written = match nginx_files(&self.layout, &dir, ports, inputs.upstreams, inputs.served)
        {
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
        let graceful = GracefulStop::command(
            spec.exe.clone(),
            plan::nginx_signal_args(&self.layout, "quit"),
        );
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
                inputs.upstreams,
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

    /// Applies a change of the installed slots, with the current app.toml.
    pub async fn reapply(&self) -> anyhow::Result<()> {
        let mut current = self.current.lock().await;
        let config = current.config.clone();
        let projects = current.projects.clone();
        self.apply(&mut current, config, projects).await?;
        Ok(())
    }

    /// Issues missing or expiring certificates, gives each running PHP
    /// version its settings (members on an old build are replaced after
    /// their current request), starts new versions, re-renders
    /// and reloads nginx (or replaces it), then stops the versions no longer
    /// needed. The ids of the certificates issued.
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

        let mut settle = Vec::new();
        for pool in &desired.pools {
            let existing = self.pools().get(&pool.slot).cloned();
            match existing {
                Some(running) => {
                    if current.pools.get(&pool.slot) != Some(pool) {
                        running.configure(pool.clone()).await?;
                        // Recorded now: if this apply fails further on, the
                        // next one does not configure it again.
                        current.pools.insert(pool.slot, pool.clone());
                        settle.push(running);
                    }
                }
                None => {
                    let added = self.add_pool(pool).await?;
                    added.start().await?;
                    settle.push(added);
                }
            }
        }
        for pool in &settle {
            pool.settle(SETTLE_TIMEOUT).await;
        }

        let (served, blocked) = leave_out_taken_local_ports(&self.layout, desired.served);
        let upstreams = self.upstreams(&desired.pools);
        let inputs = NginxInputs {
            config: &config,
            upstreams: &upstreams,
            taken: self.php_ports(),
            served: &served,
            wanted: desired.wanted,
            certs_changed: !issued.is_empty(),
        };
        self.apply_nginx(current, desired.nginx_dir, &inputs)
            .await?;

        let wanted: HashSet<Slot> = desired.pools.iter().map(|pool| pool.slot).collect();
        let removed: Vec<Pool> = {
            let mut pools = self.pools();
            let gone: Vec<Slot> = pools
                .keys()
                .filter(|slot| !wanted.contains(slot))
                .copied()
                .collect();
            gone.iter().filter_map(|slot| pools.remove(slot)).collect()
        };
        current.pools = desired
            .pools
            .into_iter()
            .map(|pool| (pool.slot, pool))
            .collect();
        current.served = served;
        current.blocked = blocked;
        self.apply_tools(&config, true).await?;
        self.apply_processes(&projects, true).await;
        current.config = config;
        self.record_hosts(&projects);
        current.projects = projects;
        // After nginx's reload, so its new workers no longer send them requests.
        for pool in removed {
            pool.close().await;
        }
        self.publish_used_by(&desired.used_by).await;
        Ok(issued)
    }
}

impl Supervisor {
    /// Creates, replaces and removes the services of the MySQL, Redis, Mailpit
    /// and RustFS slots. Once created (`started`), a service is started or
    /// stopped only when its `run` switch changes; one replaced by a new spec
    /// (an update, a new port) keeps running if it ran.
    async fn apply_tools(&self, config: &AppConfig, started: bool) -> anyhow::Result<()> {
        let desired = plan::tool_services(&self.layout, config, &self.slots.snapshot());
        let gone: Vec<ToolRun> = {
            let mut tools = self.tools();
            let keys: Vec<SlotKey> = tools
                .keys()
                .filter(|key| !desired.iter().any(|wanted| wanted.key == **key))
                .copied()
                .collect();
            keys.iter().filter_map(|key| tools.remove(key)).collect()
        };
        for tool in gone {
            self.forget_tool(tool).await;
        }
        let mut settle = Vec::new();
        for wanted in desired {
            let data = self.layout.data_dir(wanted.key);
            std::fs::create_dir_all(&data)
                .with_context(|| format!("cannot create {}", data.display()))?;
            match wanted.key.tool {
                Tool::Mysql => {
                    setup::write_mysql_files(&self.layout, wanted.key.slot, &wanted.spec)?;
                }
                Tool::Redis => {
                    setup::write_redis_files(&self.layout, wanted.key.slot, &wanted.spec)?;
                }
                Tool::Rustfs => setup::create_rustfs_dirs(&self.layout)?,
                Tool::Mailpit | Tool::Php | Tool::Nginx | Tool::Composer => {}
            }
            let existing = self
                .tools()
                .get(&wanted.key)
                .map(|tool| (tool.handle.clone(), tool.spec.clone(), tool.run));
            let start = match existing {
                Some((handle, spec, run)) if spec == wanted.spec => {
                    if run != wanted.run {
                        if let Some(tool) = self.tools().get_mut(&wanted.key) {
                            tool.run = wanted.run;
                        }
                        handle.set_run(wanted.run).await;
                        if !wanted.run {
                            handle.stop().await;
                        }
                    }
                    run != wanted.run && wanted.run
                }
                Some((handle, _, run)) => {
                    let was_up =
                        !matches!(handle.state(), ServiceState::Stopped | ServiceState::Failed);
                    let replaced = self.tools().remove(&wanted.key);
                    if let Some(tool) = replaced {
                        self.forget_tool(tool).await;
                    }
                    self.add_tool(wanted.spec.clone(), wanted.key, wanted.run)
                        .await;
                    if run == wanted.run {
                        was_up
                    } else {
                        wanted.run
                    }
                }
                None => {
                    self.add_tool(wanted.spec.clone(), wanted.key, wanted.run)
                        .await;
                    started && wanted.run
                }
            };
            let handle = self.tools().get(&wanted.key).map(|t| t.handle.clone());
            if start && let Some(handle) = handle {
                match handle.start().await {
                    Ok(()) | Err(ServiceError::AlreadyRunning) => {
                        settle.push((handle, settle_timeout(&wanted.spec)));
                    }
                    Err(err) => return Err(service_error(&handle, err)),
                }
            }
        }
        for (handle, timeout) in settle {
            handle.settle(timeout).await;
        }
        Ok(())
    }

    /// After `run` was written: starts or stops the slot's service (a PHP
    /// version's pool) and returns its status once it settled.
    pub async fn set_running(&self, key: SlotKey, run: bool) -> anyhow::Result<Snapshot> {
        let name = plan::service_name(key);
        let Some((handle, spec)) = self.tool(key) else {
            if key.tool == Tool::Php
                && let Some(pool) = self.pool_of_group(&name)
            {
                if run {
                    pool.settle(SETTLE_TIMEOUT).await;
                }
                return pool
                    .status()
                    .into_iter()
                    .next()
                    .ok_or_else(|| AgentError::ServiceNotFound { name }.into());
            }
            // No project uses the version: its pool is gone.
            if key.tool == Tool::Php && !run {
                return Ok(Snapshot {
                    service: name,
                    group: None,
                    state: ServiceState::Stopped,
                    pid: None,
                    port: php_dispatcher_port(key.slot)?,
                    restarts: 0,
                    since: rfc3339(SystemTime::now()),
                    error: None,
                    warnings: Vec::new(),
                    used_by: Vec::new(),
                    busy: false,
                    queued: 0,
                    run: false,
                    second_port: None,
                    project: None,
                    exit_code: None,
                });
            }
            return Err(AgentError::ServiceNotInstalled {
                tool: key.tool,
                slot: Some(key.slot),
            }
            .into());
        };
        if run {
            match handle.start().await {
                Ok(()) | Err(ServiceError::AlreadyRunning) => {}
                Err(err) => return Err(service_error(&handle, err)),
            }
            handle.settle(settle_timeout(&spec)).await;
        } else {
            handle.stop().await;
        }
        Ok(handle.snapshot())
    }

    async fn add_tool(&self, spec: ServiceSpec, key: SlotKey, run: bool) {
        let graceful = graceful_stop(&spec);
        let handle = spawn_service(spec.clone(), graceful, Vec::new(), &self.ctx);
        if run {
            handle.set_run(true).await;
        }
        self.tools().insert(key, ToolRun { handle, spec, run });
    }

    async fn forget_tool(&self, tool: ToolRun) {
        tool.handle.stop().await;
        let _ = self
            .ctx
            .state
            .send(StateUpdate::Removed(tool.handle.name.clone()));
    }

    /// Creates, replaces and removes the processes of the enabled projects.
    /// Once created (`started`), a new process starts when it has
    /// `autostart`: its project was just enabled or it was just added. One
    /// replaced by a new spec (its command, the project's PHP) keeps running
    /// if it ran; a disabled or removed project's processes stop.
    async fn apply_processes(&self, projects: &[Project], started: bool) {
        let slots = self.slots.snapshot();
        let shell = self.ctx.spawner.platform.shell();
        let path = std::env::var("PATH").ok();
        let desired: Vec<(ServiceSpec, bool)> = projects
            .iter()
            .filter(|project| project.enabled)
            .flat_map(|project| {
                project.processes.iter().map(|def| {
                    let spec =
                        process_spec(&self.layout, &slots, project, def, &shell, path.as_deref());
                    (spec, def.autostart)
                })
            })
            .collect();
        let gone: Vec<ProcessRun> = {
            let mut processes = self.processes();
            let names: Vec<String> = processes
                .keys()
                .filter(|name| !desired.iter().any(|(spec, _)| spec.name == **name))
                .cloned()
                .collect();
            names
                .iter()
                .filter_map(|name| processes.remove(name))
                .collect()
        };
        for process in gone {
            self.forget_process(process).await;
        }
        for (spec, autostart) in desired {
            let existing = self
                .processes()
                .get(&spec.name)
                .map(|process| (process.handle.clone(), process.spec.clone()));
            let start = match existing {
                Some((_, old)) if old == spec => {
                    if let Some(process) = self.processes().get_mut(&spec.name) {
                        process.autostart = autostart;
                    }
                    false
                }
                Some((handle, _)) => {
                    let was_up =
                        !matches!(handle.state(), ServiceState::Stopped | ServiceState::Failed);
                    let replaced = self.processes().remove(&spec.name);
                    if let Some(process) = replaced {
                        self.forget_process(process).await;
                    }
                    self.add_process(spec.clone(), autostart);
                    was_up
                }
                None => {
                    self.add_process(spec.clone(), autostart);
                    started && autostart
                }
            };
            let handle = self.processes().get(&spec.name).map(|p| p.handle.clone());
            if start
                && let Some(handle) = handle
                && let Err(err) = handle.start().await
            {
                tracing::warn!(service = %spec.name, %err, "process not started");
            }
        }
    }

    fn add_process(&self, spec: ServiceSpec, autostart: bool) {
        if let Some(dir) = spec.log_file.parent()
            && let Err(err) = std::fs::create_dir_all(dir)
        {
            tracing::warn!(service = %spec.name, dir = %dir.display(), %err, "cannot create the log folder");
        }
        let handle = spawn_service(spec.clone(), GracefulStop::Kill, Vec::new(), &self.ctx);
        self.processes().insert(
            spec.name.clone(),
            ProcessRun {
                handle,
                spec,
                autostart,
            },
        );
    }

    async fn forget_process(&self, process: ProcessRun) {
        process.handle.stop().await;
        let _ = self
            .ctx
            .state
            .send(StateUpdate::Removed(process.handle.name.clone()));
    }
}

/// As long as a start may take: minutes for MySQL upgrading its data.
fn start_wait(spec: &ServiceSpec) -> Duration {
    spec.ready_timeout.unwrap_or(FIRST_READY_TIMEOUT) + INIT_SETTLE_TIMEOUT
}

fn settle_timeout(spec: &ServiceSpec) -> Duration {
    if spec.init.is_some() {
        INIT_SETTLE_TIMEOUT
    } else {
        spec.ready_timeout
            .map_or(SETTLE_TIMEOUT, |ready| ready + Duration::from_secs(1))
    }
}

/// MySQL with `mysqladmin shutdown`, Redis with `SHUTDOWN`; Mailpit and
/// RustFS hold nothing that a kill loses.
fn graceful_stop(spec: &ServiceSpec) -> GracefulStop {
    match spec.kind {
        ServiceKind::Mysql => GracefulStop::Command {
            exe: spec.exe.with_file_name("mysqladmin.exe"),
            args: vec![
                "--user=root".to_owned(),
                "--host=127.0.0.1".to_owned(),
                format!("--port={}", spec.port),
                "shutdown".to_owned(),
            ],
            wait: MYSQL_STOP_WAIT,
        },
        ServiceKind::Redis => GracefulStop::RedisShutdown {
            port: spec.port,
            wait: REDIS_STOP_WAIT,
        },
        _ => GracefulStop::Kill,
    }
}

/// What a start or stop acts on.
enum Target {
    Pool(Pool),
    Service(ServiceHandle),
}

/// Makes the php-cgi members of a PHP version.
#[derive(Clone)]
pub struct PhpMembers {
    layout: Layout,
    ctx: ServiceContext,
}

impl Factory for PhpMembers {
    type Member = ServiceHandle;

    async fn create(
        &self,
        pool: &PhpPool,
        instance: u8,
        mut taken: HashSet<u16>,
    ) -> anyhow::Result<ServiceHandle> {
        let name = plan::php_member_name(pool.slot, instance);
        let preferred = php_pool_port(pool.slot, instance)?;
        let port = assign_port(
            &name,
            preferred,
            &band_candidates(preferred),
            &mut taken,
            &self.ctx.events,
        )
        .await?;
        let spec = plan::php_member_spec(&self.layout, pool, instance, port);
        Ok(spawn_service(
            spec,
            GracefulStop::Kill,
            Vec::new(),
            &self.ctx,
        ))
    }

    async fn respec(&self, member: &ServiceHandle, pool: &PhpPool, instance: u8) {
        let spec = plan::php_member_spec(&self.layout, pool, instance, member.port);
        member.respec(spec).await;
    }

    fn removed(&self, member: &ServiceHandle) {
        let _ = self
            .ctx
            .state
            .send(StateUpdate::Removed(member.name.clone()));
    }
}

impl Member for ServiceHandle {
    fn name(&self) -> &str {
        &self.name
    }

    fn port(&self) -> u16 {
        self.port
    }

    fn snapshot(&self) -> Snapshot {
        ServiceHandle::snapshot(self)
    }

    fn state(&self) -> ServiceState {
        ServiceHandle::state(self)
    }

    fn watch(&self) -> watch::Receiver<Snapshot> {
        ServiceHandle::watch(self)
    }

    async fn start(&self) -> bool {
        matches!(
            ServiceHandle::start(self).await,
            Ok(()) | Err(ServiceError::AlreadyRunning)
        )
    }

    async fn stop(&self) {
        ServiceHandle::stop(self).await;
    }

    async fn set_used_by(&self, projects: Vec<String>) {
        ServiceHandle::set_used_by(self, projects).await;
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
    upstreams: &[Upstream],
    served: &[Project],
) -> anyhow::Result<Vec<ConfFile>> {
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
    Ok(renderer.render(upstreams, &served)?)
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
        busy: false,
        queued: 0,
        run: false,
        second_port: None,
        project: None,
        exit_code: None,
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
