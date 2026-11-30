// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, anyhow};
use ochre_core::config::AppConfig;
use ochre_core::layout::Layout;
use ochre_core::lifecycle::READY_TIMEOUT;
use ochre_core::nginx::{self, Upstream};
use ochre_core::plan;
use ochre_core::ports::{band_candidates, http_candidates, php_pool_port};
use ochre_core::service::ServiceKind;
use tokio::sync::broadcast;

use crate::events::{AgentEvent, EventSender, Snapshot};
use crate::process::Spawner;
use crate::service::{GracefulStop, ServiceContext, ServiceError, ServiceHandle, spawn_service};
use crate::{nginx_config, ports, state};

pub const ALL: &str = "all";

#[derive(Debug, thiserror::Error)]
pub enum SupervisorError {
    #[error("service_not_found: {0}")]
    NotFound(String),
    #[error(transparent)]
    Service(#[from] ServiceError),
}

pub struct Supervisor {
    /// PHP pool members first, nginx last: the start order.
    services: Vec<(ServiceKind, ServiceHandle)>,
    events: EventSender,
}

impl Supervisor {
    /// Assigns ports, writes nginx.conf and creates one task per service.
    /// Nothing is started yet.
    pub async fn build(
        layout: &Layout,
        config: &AppConfig,
        spawner: Spawner,
    ) -> anyhow::Result<Self> {
        let (events, _) = broadcast::channel(1024);
        let stored = state::load_ports(&layout.state_file());
        let ctx = ServiceContext {
            spawner,
            events: events.clone(),
            state: state::start_writer(layout.state_file()),
        };
        let mut taken = HashSet::new();
        let mut services = Vec::new();
        let mut member_ports = BTreeMap::new();

        for pool in &config.php {
            for instance in 1..=pool.instances {
                let name = plan::php_member_name(pool.slot, instance);
                let default = php_pool_port(pool.slot, instance)?;
                let preferred = stored.get(&name).copied().unwrap_or(default);
                let port = assign_port(
                    &name,
                    preferred,
                    &band_candidates(preferred),
                    &mut taken,
                    &events,
                )
                .await?;
                member_ports.insert(name.clone(), port);
                let spec = plan::php_member_spec(layout, pool, instance, port);
                services.push((
                    ServiceKind::PhpCgi,
                    spawn_service(spec, GracefulStop::Kill, &ctx),
                ));
            }
        }

        let http_port = assign_port(
            plan::NGINX,
            config.nginx.http_port,
            &http_candidates(config.nginx.http_port),
            &mut taken,
            &events,
        )
        .await?;
        write_nginx_config(layout, spawner, config, http_port, &member_ports, false).await?;
        let spec = plan::nginx_spec(layout, &config.nginx, http_port);
        let graceful = GracefulStop::Command {
            exe: spec.exe.clone(),
            args: plan::nginx_signal_args(layout, "quit"),
        };
        services.push((ServiceKind::Nginx, spawn_service(spec, graceful, &ctx)));

        Ok(Supervisor { services, events })
    }

    #[expect(dead_code, reason = "used by the pipe server (Task 3)")]
    pub fn subscribe(&self) -> broadcast::Receiver<AgentEvent> {
        self.events.subscribe()
    }

    pub fn status(&self) -> Vec<Snapshot> {
        self.services.iter().map(|(_, s)| s.snapshot()).collect()
    }

    /// `name` is a service (`php84-2`), a group (`php84`) or `all`.
    fn resolve(&self, name: &str) -> Result<Vec<&(ServiceKind, ServiceHandle)>, SupervisorError> {
        let found: Vec<_> = self
            .services
            .iter()
            .filter(|(_, s)| name == ALL || s.name == name || s.group.as_deref() == Some(name))
            .collect();
        if found.is_empty() {
            return Err(SupervisorError::NotFound(name.to_owned()));
        }
        Ok(found)
    }

    /// Starts pools first and waits for them before starting nginx. Returns the
    /// services that were started; for a group or `all`, members already
    /// running are skipped rather than reported as errors.
    pub async fn start(&self, name: &str) -> Result<Vec<String>, SupervisorError> {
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
                Err(err) => return Err(err.into()),
            }
        }
        if !nginx.is_empty() {
            for service in &started {
                service.settle(READY_TIMEOUT + Duration::from_secs(1)).await;
            }
        }
        for (_, service) in &nginx {
            match service.start().await {
                Ok(()) => started.push(service.clone()),
                Err(ServiceError::AlreadyRunning) if !single => {}
                Err(err) => return Err(err.into()),
            }
        }
        Ok(started.into_iter().map(|s| s.name).collect())
    }

    /// Stops nginx first, then the pools.
    pub async fn stop(&self, name: &str) -> Result<Vec<String>, SupervisorError> {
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

    #[expect(dead_code, reason = "used by the pipe server (Task 3)")]
    pub async fn restart(&self, name: &str) -> Result<Vec<String>, SupervisorError> {
        self.stop(name).await?;
        self.start(name).await
    }
}

/// Picks the first free candidate; announces a move away from `preferred`.
async fn assign_port(
    service: &str,
    preferred: u16,
    candidates: &[u16],
    taken: &mut HashSet<u16>,
    events: &EventSender,
) -> anyhow::Result<u16> {
    let port = ports::first_free(candidates, taken)
        .await
        .ok_or_else(|| anyhow!("port_unavailable: {service} (tried {candidates:?})"))?;
    taken.insert(port);
    if port != preferred {
        tracing::warn!(service, old = preferred, new = port, "port_reassigned");
        let _ = events.send(AgentEvent::PortReassigned {
            service: service.to_owned(),
            old: preferred,
            new: port,
        });
    }
    Ok(port)
}

async fn write_nginx_config(
    layout: &Layout,
    spawner: Spawner,
    config: &AppConfig,
    http_port: u16,
    member_ports: &BTreeMap<String, u16>,
    reload: bool,
) -> anyhow::Result<()> {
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
    let files = nginx::render(
        layout,
        &layout.resolve(&config.nginx.path),
        http_port,
        &upstreams,
        &config.sites,
    )?;
    let exe = plan::nginx_exe(layout, &config.nginx);
    nginx_config::apply(layout, spawner, &exe, &files, reload).await?;
    Ok(())
}

/// Fails with `binary_not_found` or `vc_runtime_missing` before anything starts.
pub async fn preflight(
    layout: &Layout,
    config: &AppConfig,
    spawner: Spawner,
) -> anyhow::Result<()> {
    let nginx = plan::nginx_exe(layout, &config.nginx);
    require_file(&nginx)?;
    for pool in &config.php {
        let php_cgi = plan::php_cgi_exe(layout, pool);
        require_file(&php_cgi)?;
        let dir = layout.resolve(&pool.path);
        let status = spawner
            .command(&php_cgi, &["-v".to_owned()], &dir)
            .status()
            .await
            .with_context(|| format!("cannot run {}", php_cgi.display()))?;
        if let Some(code) = status.code()
            && spawner.platform.is_missing_dll_exit(code)
        {
            return Err(anyhow!(
                "vc_runtime_missing: {} could not load its DLLs",
                php_cgi.display()
            ));
        }
    }
    Ok(())
}

fn require_file(path: &Path) -> anyhow::Result<()> {
    if path.is_file() {
        Ok(())
    } else {
        Err(anyhow!("binary_not_found: {}", path.display()))
    }
}
