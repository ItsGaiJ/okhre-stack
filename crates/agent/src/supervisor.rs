// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use anyhow::{Context, anyhow};
use ochre_core::config::{AppConfig, PhpPool};
use ochre_core::layout::Layout;
use ochre_core::lifecycle::READY_TIMEOUT;
use ochre_core::nginx::{self, ConfFile, Upstream};
use ochre_core::plan;
use ochre_core::ports::{band_candidates, http_candidates, php_pool_port};
use ochre_core::service::ServiceKind;
use tokio::sync::broadcast;

use crate::error::AgentError;
use crate::events::{Event, EventSender, ServiceState, Snapshot};
use crate::process::Spawner;
use crate::service::{GracefulStop, ServiceContext, ServiceError, ServiceHandle, spawn_service};
use crate::state::StateUpdate;
use crate::{nginx_config, ports, setup, state};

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
}

/// What the running services were built from.
struct Current {
    config: AppConfig,
    http_port: u16,
    member_ports: BTreeMap<String, u16>,
    /// What is in `etc/nginx`, which nginx runs with.
    nginx_files: Vec<ConfFile>,
}

impl Supervisor {
    /// Assigns ports, writes the nginx config and creates one task per
    /// service. Nothing is started yet.
    pub async fn build(
        layout: Layout,
        config: AppConfig,
        spawner: Spawner,
        preflight: Preflight,
    ) -> anyhow::Result<Self> {
        let (events, _) = broadcast::channel(1024);
        let stored = state::load_ports(&layout.state_file());
        let ctx = ServiceContext {
            spawner,
            events,
            state: state::start_writer(layout.state_file()),
        };
        let mut taken = HashSet::new();
        let mut member_ports = BTreeMap::new();
        let mut services = Vec::new();

        for pool in &config.php {
            for instance in 1..=pool.instances {
                let (name, port) =
                    assign_member_port(pool, instance, &stored, &mut taken, &ctx.events).await?;
                member_ports.insert(name, port);
                services.push(spawn_member(&layout, pool, instance, port, &ctx));
            }
        }

        let http_port = assign_port(
            plan::NGINX,
            config.nginx.http_port,
            &http_candidates(config.nginx.http_port),
            &mut taken,
            &ctx.events,
        )
        .await?;
        let nginx_files = nginx_files(&layout, &config, http_port, &member_ports)?;
        write_nginx_config(&layout, spawner, &config, &nginx_files, false).await?;
        let spec = plan::nginx_spec(&layout, &config.nginx, http_port);
        let graceful = GracefulStop::Command {
            exe: spec.exe.clone(),
            args: plan::nginx_signal_args(&layout, "quit"),
        };
        services.push((ServiceKind::Nginx, spawn_service(spec, graceful, &ctx)));

        Ok(Supervisor {
            layout,
            ctx,
            services: Mutex::new(services),
            current: tokio::sync::Mutex::new(Current {
                config,
                http_port,
                member_ports,
                nginx_files,
            }),
            preflight,
        })
    }

    fn services(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.services.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.ctx.events.subscribe()
    }

    pub fn status(&self) -> Vec<Snapshot> {
        self.services().iter().map(|(_, s)| s.snapshot()).collect()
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
        let targets = self.resolve(name)?;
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
        let targets = self.resolve(name)?;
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

    /// Applies a changed app.toml without stopping what keeps running: starts
    /// new pool members, re-renders and reloads nginx, then stops members that
    /// are gone. Changes to `[nginx]` or to a pool's `path` or `max_requests`
    /// only take effect after an agent restart.
    pub async fn reload(&self, config: AppConfig) -> anyhow::Result<()> {
        let mut current = self.current.lock().await;
        warn_about_restart_only_changes(&current.config, &config);
        setup::prepare(&self.layout, &config)?;
        self.preflight
            .check(&self.layout, &config, self.ctx.spawner)
            .await?;

        let wanted: Vec<(&PhpPool, u8)> = config
            .php
            .iter()
            .flat_map(|pool| (1..=pool.instances).map(move |instance| (pool, instance)))
            .collect();

        let mut added = Vec::new();
        for &(pool, instance) in &wanted {
            if current
                .member_ports
                .contains_key(&plan::php_member_name(pool.slot, instance))
            {
                continue;
            }
            let mut taken: HashSet<u16> = current.member_ports.values().copied().collect();
            taken.insert(current.http_port);
            let (name, port) = assign_member_port(
                pool,
                instance,
                &HashMap::new(),
                &mut taken,
                &self.ctx.events,
            )
            .await?;
            current.member_ports.insert(name, port);
            let entry = spawn_member(&self.layout, pool, instance, port, &self.ctx);
            added.push(entry.1.clone());
            let mut services = self.services();
            let at = services
                .iter()
                .position(|(kind, _)| *kind == ServiceKind::Nginx)
                .unwrap_or(services.len());
            services.insert(at, entry);
        }
        for service in &added {
            service.start().await?;
        }
        for service in &added {
            service.settle(SETTLE_TIMEOUT).await;
        }

        let wanted_names: HashSet<String> = wanted
            .iter()
            .map(|&(pool, instance)| plan::php_member_name(pool.slot, instance))
            .collect();
        let mut next_ports = current.member_ports.clone();
        next_ports.retain(|name, _| wanted_names.contains(name));
        let nginx_running = self.services().iter().any(|(kind, s)| {
            *kind == ServiceKind::Nginx && s.snapshot().state == ServiceState::Running
        });
        let files = nginx_files(&self.layout, &config, current.http_port, &next_ports)?;
        // Skips `nginx -t` and the reload, which are most of a reload's time.
        if !(nginx_running && files == current.nginx_files) {
            write_nginx_config(
                &self.layout,
                self.ctx.spawner,
                &config,
                &files,
                nginx_running,
            )
            .await?;
            current.nginx_files = files;
        }

        let removed: Vec<String> = current
            .member_ports
            .keys()
            .filter(|name| !next_ports.contains_key(*name))
            .cloned()
            .collect();
        current.member_ports = next_ports;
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
        spawn_service(spec, GracefulStop::Kill, ctx),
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
    config: &AppConfig,
    http_port: u16,
    member_ports: &BTreeMap<String, u16>,
) -> anyhow::Result<Vec<ConfFile>> {
    let upstreams: Vec<Upstream> = config
        .php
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
        layout,
        &layout.resolve(&config.nginx.path),
        http_port,
        &upstreams,
        &config.sites,
    )?)
}

async fn write_nginx_config(
    layout: &Layout,
    spawner: Spawner,
    config: &AppConfig,
    files: &[ConfFile],
    reload: bool,
) -> anyhow::Result<()> {
    let exe = plan::nginx_exe(layout, &config.nginx);
    nginx_config::apply(layout, spawner, &exe, files, reload).await?;
    Ok(())
}

fn warn_about_restart_only_changes(old: &AppConfig, new: &AppConfig) {
    if old.nginx != new.nginx {
        tracing::warn!(section = "nginx", "restart_required");
    }
    for pool in &new.php {
        if let Some(before) = old.php.iter().find(|p| p.slot == pool.slot)
            && (before.path != pool.path || before.max_requests != pool.max_requests)
        {
            tracing::warn!(section = %pool.slot.php_group(), "restart_required");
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
        layout: &Layout,
        config: &AppConfig,
        spawner: Spawner,
    ) -> anyhow::Result<()> {
        let nginx = plan::nginx_exe(layout, &config.nginx);
        require_file(&nginx)?;
        for pool in &config.php {
            let php_cgi = plan::php_cgi_exe(layout, pool);
            require_file(&php_cgi)?;
            let stamp = file_stamp(&php_cgi);
            if stamp.is_some() && self.passed().get(&php_cgi) == stamp.as_ref() {
                continue;
            }
            let dir = layout.resolve(&pool.path);
            let status = spawner
                .command(&php_cgi, &["-v".to_owned()], &dir)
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
