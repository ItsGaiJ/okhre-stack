// SPDX-License-Identifier: GPL-3.0-or-later

//! `doctor.run`: what usually goes wrong on a machine, one check each.
//! Everything is read, nothing is changed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ochre_core::plan;
use ochre_core::ports::{
    self, ExcludedRange, HTTP_FALLBACK_PORT, HTTPS_FALLBACK_PORT, php_dispatcher_port,
    php_pool_port,
};
use ochre_core::slots::{SlotKey, Tool};
use ochre_core::version::Slot;
use ochre_platform::ports::PortOwner;
use ochre_proto::{Check, CheckResult, DoctorCheck, HostsStatus, ShimInfo, TlsStatus};
use serde_json::json;

use crate::installer::Installer;

/// With MySQL installed: under this, an update (its data copied first) may
/// not fit.
pub const LOW_DISK_MYSQL: u64 = 2 * 1024 * 1024 * 1024;

/// Without MySQL: the largest other update, RustFS's, fits in this.
pub const LOW_DISK: u64 = 512 * 1024 * 1024;

/// The CA is said to expire soon this many days before.
pub const CA_SOON_DAYS: i64 = 30;

const DAY: u64 = 24 * 60 * 60;

/// How `php-cgi -v` went for one installed PHP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhpStart {
    Runs,
    /// Windows' loader stopped it: the VC++ runtime is missing or too old.
    RuntimeMissing,
    /// Did not start, or did not answer, for another reason.
    Failed,
}

/// A port Ochre gives one of its services.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Watched {
    port: u16,
    service: String,
    /// nginx's configured HTTP or HTTPS port: when taken, nginx falls back.
    web: bool,
}

/// A watched port another program listens on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    watched: Watched,
    owner: PortOwner,
}

pub async fn run(installer: &Installer) -> Vec<DoctorCheck> {
    let supervisor = installer.supervisor();
    let root = installer.root().to_path_buf();
    let slots = installer.slots();
    let config = supervisor.config().await;
    let status = supervisor.status();
    let php = installer.php_runtime().await;
    let hosts = supervisor.hosts_status().await;
    let tls = supervisor.tls_status();
    let ca_not_after = supervisor.ca_not_after();
    let shim = installer.shim_status().await.ok();
    let ours: BTreeSet<u32> = supervisor
        .contained_processes()
        .into_iter()
        .chain([std::process::id()])
        .collect();

    let mut watched = vec![
        Watched {
            port: config.nginx.http_port,
            service: "nginx".to_owned(),
            web: true,
        },
        Watched {
            port: config.nginx.https_port,
            service: "nginx".to_owned(),
            web: true,
        },
    ];
    for service in &status {
        for port in [Some(service.port), service.second_port]
            .into_iter()
            .flatten()
        {
            watched.push(Watched {
                port,
                service: service.service.clone(),
                web: false,
            });
        }
    }
    // A service that moved to another band still has its own port taken.
    for tool in [Tool::Mysql, Tool::Redis, Tool::Mailpit, Tool::Rustfs] {
        for (key, _) in slots.installed(tool) {
            let settings = config.service(tool, key.slot);
            for port in [settings.port, settings.second_port].into_iter().flatten() {
                watched.push(Watched {
                    port,
                    service: plan::service_name(key),
                    web: false,
                });
            }
        }
    }
    let mut seen = BTreeSet::new();
    watched.retain(|w| w.port != 0 && seen.insert(w.port));

    let mut used: BTreeSet<u16> = seen.clone();
    used.extend([HTTP_FALLBACK_PORT, HTTPS_FALLBACK_PORT]);
    for (key, _) in slots.installed(Tool::Php) {
        used.extend(pool_ports(key, config.php_settings(key.slot).max));
    }

    let blocking_root = root.clone();
    let (held, ranges, free) = tokio::task::spawn_blocking(move || {
        let held: Vec<Held> = watched
            .into_iter()
            .flat_map(|watched| {
                ochre_platform::ports::port_owners(watched.port)
                    .into_iter()
                    .filter(|owner| !is_ochre(owner, &ours, &blocking_root))
                    .map(move |owner| Held {
                        watched: watched.clone(),
                        owner,
                    })
            })
            .collect();
        let ranges = ochre_platform::system::excluded_port_ranges()
            .map(|text| ports::parse_excluded_ranges(&text))
            .map_err(|err| tracing::warn!("cannot read the excluded port ranges: {err}"))
            .ok();
        let free = ochre_platform::system::free_space(&blocking_root)
            .map_err(|err| tracing::warn!("cannot read the free space: {err}"))
            .ok();
        (held, ranges, free)
    })
    .await
    .unwrap_or_default();

    let root_text = root.display().to_string();
    vec![
        vc_runtime(&php),
        port_holders(&held),
        hosts_block(&hosts),
        ca_trust(&tls, ca_not_after, SystemTime::now()),
        excluded_ports(ranges.as_deref(), &used),
        disk_space(
            free,
            &root_text,
            slots.installed(Tool::Mysql).next().is_some(),
        ),
        shim_path(shim.as_ref()),
        DoctorCheck::new(Check::Defender, CheckResult::Info).with("root", root_text),
    ]
}

fn pool_ports(key: SlotKey, max: u8) -> Vec<u16> {
    let members = (1..=max.min(ports::MAX_POOL_INSTANCES)).map(|i| php_pool_port(key.slot, i));
    std::iter::once(php_dispatcher_port(key.slot))
        .chain(members)
        .filter_map(Result::ok)
        .collect()
}

/// A service, the agent itself (its dispatchers), or a program under the root.
fn is_ochre(owner: &PortOwner, ours: &BTreeSet<u32>, root: &Path) -> bool {
    ours.contains(&owner.pid)
        || owner
            .path
            .as_deref()
            .is_some_and(|path| starts_with_ignoring_case(path, root))
}

fn starts_with_ignoring_case(path: &Path, root: &Path) -> bool {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    lower(path).starts_with(lower(root))
}

fn slots_text(slots: impl Iterator<Item = Slot>) -> Vec<String> {
    slots.map(|slot| slot.to_string()).collect()
}

fn vc_runtime(php: &[(Slot, PhpStart)]) -> DoctorCheck {
    let with = |start| {
        slots_text(
            php.iter()
                .filter(|(_, s)| *s == start)
                .map(|(slot, _)| *slot),
        )
    };
    let missing = with(PhpStart::RuntimeMissing);
    let failed = with(PhpStart::Failed);
    let check = if !missing.is_empty() {
        DoctorCheck::new(Check::VcRuntime, CheckResult::Problem).with("missing", missing)
    } else if !failed.is_empty() {
        DoctorCheck::new(Check::VcRuntime, CheckResult::Warning)
    } else {
        DoctorCheck::new(Check::VcRuntime, CheckResult::Ok)
    };
    let check = check.with("php", slots_text(php.iter().map(|(slot, _)| *slot)));
    if failed.is_empty() {
        check
    } else {
        check.with("failed", failed)
    }
}

fn port_holders(held: &[Held]) -> DoctorCheck {
    let result = if held.iter().any(|h| !h.watched.web) {
        CheckResult::Problem
    } else if held.is_empty() {
        CheckResult::Ok
    } else {
        CheckResult::Warning
    };
    let rows: Vec<_> = held
        .iter()
        .map(|h| {
            let mut row = json!({
                "port": h.watched.port,
                "service": h.watched.service,
                "pid": h.owner.pid,
            });
            if let Some(process) = &h.owner.process {
                row["process"] = json!(process);
            }
            row
        })
        .collect();
    let check = DoctorCheck::new(Check::PortHolders, result);
    if rows.is_empty() {
        check
    } else {
        check.with("held", rows)
    }
}

fn hosts_block(hosts: &HostsStatus) -> DoctorCheck {
    let check = |result| DoctorCheck::new(Check::HostsBlock, result);
    if hosts.malformed {
        return check(CheckResult::Problem).with("malformed", true);
    }
    let result = if !hosts.missing.is_empty() {
        CheckResult::Problem
    } else if !hosts.extra.is_empty() {
        CheckResult::Warning
    } else {
        CheckResult::Ok
    };
    let mut out = check(result);
    if !hosts.missing.is_empty() {
        out = out.with("missing", hosts.missing.clone());
    }
    if !hosts.extra.is_empty() {
        out = out.with("extra", hosts.extra.clone());
    }
    out
}

/// Whole days left; negative once expired.
fn days_left(not_after: SystemTime, now: SystemTime) -> i64 {
    match not_after.duration_since(now) {
        Ok(left) => (left.as_secs() / DAY) as i64,
        Err(past) => -((past.duration().as_secs() / DAY) as i64) - 1,
    }
}

fn ca_trust(tls: &TlsStatus, not_after: Option<SystemTime>, now: SystemTime) -> DoctorCheck {
    let check = |result| DoctorCheck::new(Check::CaTrust, result);
    if !tls.ca_exists {
        return check(CheckResult::Ok).with("exists", false);
    }
    let Some(not_after) = not_after else {
        return check(CheckResult::Info).with("cert", tls.ca_cert.clone());
    };
    let days = days_left(not_after, now);
    let result = if days < 0 || !tls.ca_trusted {
        CheckResult::Problem
    } else if days < CA_SOON_DAYS {
        CheckResult::Warning
    } else {
        CheckResult::Ok
    };
    check(result)
        .with("trusted", tls.ca_trusted)
        .with("days", days)
        .with("cert", tls.ca_cert.clone())
}

fn excluded_ports(ranges: Option<&[ExcludedRange]>, used: &BTreeSet<u16>) -> DoctorCheck {
    let Some(ranges) = ranges else {
        return DoctorCheck::new(Check::ExcludedPorts, CheckResult::Info);
    };
    // By range: each one once, with the ports of Ochre's it covers.
    let mut hits: BTreeMap<(u16, u16), (bool, Vec<u16>)> = BTreeMap::new();
    for &port in used {
        for range in ranges.iter().filter(|range| range.contains(port)) {
            hits.entry((range.start, range.end))
                .or_insert((range.administered, Vec::new()))
                .1
                .push(port);
        }
    }
    let result = if hits.values().any(|(administered, _)| !administered) {
        CheckResult::Problem
    } else if hits.is_empty() {
        CheckResult::Ok
    } else {
        CheckResult::Warning
    };
    let check = DoctorCheck::new(Check::ExcludedPorts, result).with("ranges", ranges.len());
    if hits.is_empty() {
        return check;
    }
    let rows: Vec<_> = hits
        .into_iter()
        .map(|((start, end), (administered, ports))| {
            json!({"start": start, "end": end, "administered": administered, "ports": ports})
        })
        .collect();
    check.with("covered", rows)
}

fn disk_space(free: Option<u64>, root: &str, mysql: bool) -> DoctorCheck {
    let check = |result| DoctorCheck::new(Check::DiskSpace, result).with("root", root);
    let Some(free) = free else {
        return check(CheckResult::Info);
    };
    let needed = if mysql { LOW_DISK_MYSQL } else { LOW_DISK };
    let result = if free < needed {
        CheckResult::Warning
    } else {
        CheckResult::Ok
    };
    check(result)
        .with("free", free)
        .with("needed", needed)
        .with("mysql", mysql)
}

fn shim_path(shim: Option<&ShimInfo>) -> DoctorCheck {
    let check = |result| DoctorCheck::new(Check::ShimPath, result);
    let Some(shim) = shim else {
        return check(CheckResult::Info);
    };
    let result = if !shim.on {
        CheckResult::Warning
    } else if !shim.ready {
        CheckResult::Problem
    } else if !shim.shadowed.is_empty() || !shim.first {
        CheckResult::Warning
    } else {
        CheckResult::Ok
    };
    let out = check(result)
        .with("on", shim.on)
        .with("first", shim.first)
        .with("ready", shim.ready)
        .with("folder", shim.folder.clone());
    if shim.shadowed.is_empty() {
        out
    } else {
        let paths: Vec<&str> = shim.shadowed.iter().map(|s| s.path.as_str()).collect();
        out.with("shadowed", paths)
    }
}

/// When nothing answers, `php-cgi -v` is given up after this.
pub const PHP_START_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
mod tests {
    use super::*;
    use ochre_proto::Shadow;

    fn slot(major: u16, minor: u16) -> Slot {
        Slot { major, minor }
    }

    #[test]
    fn a_php_without_its_runtime_is_a_problem() {
        let ok = vc_runtime(&[(slot(8, 4), PhpStart::Runs)]);
        assert_eq!(ok.result, CheckResult::Ok);
        assert_eq!(ok.params["php"], json!(["8.4"]));
        assert_eq!(vc_runtime(&[]).result, CheckResult::Ok);
        let missing = vc_runtime(&[
            (slot(8, 3), PhpStart::RuntimeMissing),
            (slot(8, 4), PhpStart::Failed),
        ]);
        assert_eq!(missing.result, CheckResult::Problem);
        assert_eq!(missing.params["missing"], json!(["8.3"]));
        assert_eq!(missing.params["failed"], json!(["8.4"]));
        assert_eq!(
            vc_runtime(&[(slot(8, 4), PhpStart::Failed)]).result,
            CheckResult::Warning
        );
    }

    fn held(port: u16, web: bool) -> Held {
        Held {
            watched: Watched {
                port,
                service: if web { "nginx" } else { "redis-8.12" }.to_owned(),
                web,
            },
            owner: PortOwner {
                pid: 1234,
                process: Some("python.exe".to_owned()),
                path: None,
            },
        }
    }

    #[test]
    fn a_service_port_held_by_another_program_is_a_problem() {
        assert_eq!(port_holders(&[]).result, CheckResult::Ok);
        assert!(port_holders(&[]).params.is_empty());
        let web = port_holders(&[held(80, true)]);
        assert_eq!(web.result, CheckResult::Warning);
        let both = port_holders(&[held(80, true), held(15379, false)]);
        assert_eq!(both.result, CheckResult::Problem);
        assert_eq!(
            both.params["held"][1],
            json!({"port": 15379, "service": "redis-8.12", "pid": 1234, "process": "python.exe"})
        );
    }

    #[test]
    fn ochre_owns_its_processes_and_whatever_runs_from_the_root() {
        let ours = BTreeSet::from([10]);
        let root = Path::new(r"D:\ochre-dev");
        let owner = |pid, path: Option<&str>| PortOwner {
            pid,
            process: None,
            path: path.map(PathBuf::from),
        };
        assert!(is_ochre(&owner(10, None), &ours, root));
        assert!(is_ochre(
            &owner(11, Some(r"d:\Ochre-Dev\bin\redis\8.12.0\redis-server.exe")),
            &ours,
            root
        ));
        assert!(!is_ochre(
            &owner(11, Some(r"D:\ochre-dev2\x.exe")),
            &ours,
            root
        ));
        assert!(!is_ochre(&owner(4, None), &ours, root));
    }

    fn hosts(missing: &[&str], extra: &[&str], malformed: bool) -> HostsStatus {
        HostsStatus {
            in_sync: missing.is_empty() && extra.is_empty(),
            missing: missing.iter().map(|d| d.to_string()).collect(),
            extra: extra.iter().map(|d| d.to_string()).collect(),
            root: "D:/ochre-dev".to_owned(),
            malformed,
        }
    }

    #[test]
    fn a_missing_domain_is_a_problem_and_a_left_over_one_a_warning() {
        assert_eq!(hosts_block(&hosts(&[], &[], false)).result, CheckResult::Ok);
        let missing = hosts_block(&hosts(&["shop.test"], &["old.test"], false));
        assert_eq!(missing.result, CheckResult::Problem);
        assert_eq!(missing.params["missing"], json!(["shop.test"]));
        assert_eq!(missing.params["extra"], json!(["old.test"]));
        assert_eq!(
            hosts_block(&hosts(&[], &["old.test"], false)).result,
            CheckResult::Warning
        );
        assert_eq!(
            hosts_block(&hosts(&[], &[], true)).params["malformed"],
            json!(true)
        );
    }

    fn tls(exists: bool, trusted: bool) -> TlsStatus {
        TlsStatus {
            ca_exists: exists,
            ca_trusted: trusted,
            ca_cert: "D:/ochre-dev/certs/ca/ca.pem".to_owned(),
            ca_key: "D:/ochre-dev/certs/ca/ca-key.pem".to_owned(),
            imported_from_mkcert: false,
        }
    }

    #[test]
    fn the_ca_must_be_trusted_and_not_expire_soon() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1000 * DAY);
        let in_days = |days: u64| Some(now + Duration::from_secs(days * DAY + 60));
        let ok = ca_trust(&tls(true, true), in_days(400), now);
        assert_eq!(ok.result, CheckResult::Ok);
        assert_eq!(ok.params["days"], json!(400));
        assert_eq!(
            ca_trust(&tls(true, true), in_days(29), now).result,
            CheckResult::Warning
        );
        assert_eq!(
            ca_trust(&tls(true, false), in_days(400), now).result,
            CheckResult::Problem
        );
        let expired = ca_trust(&tls(true, true), Some(now - Duration::from_secs(60)), now);
        assert_eq!(expired.result, CheckResult::Problem);
        assert_eq!(expired.params["days"], json!(-1));
        let none = ca_trust(&tls(false, false), None, now);
        assert_eq!(none.result, CheckResult::Ok);
        assert_eq!(none.params["exists"], json!(false));
    }

    #[test]
    fn a_dynamic_range_over_an_ochre_port_is_a_problem() {
        let used = BTreeSet::from([80, 15379, 15841]);
        let range = |start, end, administered| ExcludedRange {
            start,
            end,
            administered,
        };
        assert_eq!(excluded_ports(None, &used).result, CheckResult::Info);
        let clear = excluded_ports(Some(&[range(50000, 50059, true)]), &used);
        assert_eq!(clear.result, CheckResult::Ok);
        assert_eq!(clear.params["ranges"], json!(1));
        assert_eq!(
            excluded_ports(Some(&[range(15370, 15390, true)]), &used).result,
            CheckResult::Warning
        );
        let covered = excluded_ports(Some(&[range(15300, 15899, false)]), &used);
        assert_eq!(covered.result, CheckResult::Problem);
        assert_eq!(
            covered.params["covered"],
            json!([{"start": 15300, "end": 15899, "administered": false, "ports": [15379, 15841]}])
        );
    }

    #[test]
    fn two_gigabytes_with_mysql_half_a_gigabyte_without() {
        assert_eq!(disk_space(None, "D:/x", true).result, CheckResult::Info);
        let low = disk_space(Some(LOW_DISK_MYSQL - 1), "D:/x", true);
        assert_eq!(low.result, CheckResult::Warning);
        assert_eq!(low.params["needed"], json!(LOW_DISK_MYSQL));
        assert_eq!(
            disk_space(Some(LOW_DISK_MYSQL), "D:/x", true).result,
            CheckResult::Ok
        );
        assert_eq!(
            disk_space(Some(LOW_DISK_MYSQL - 1), "D:/x", false).result,
            CheckResult::Ok
        );
        assert_eq!(
            disk_space(Some(LOW_DISK - 1), "D:/x", false).result,
            CheckResult::Warning
        );
    }

    #[test]
    fn the_shim_off_is_a_warning_and_broken_a_problem() {
        let info = |on, first, ready, shadowed: bool| ShimInfo {
            on,
            first,
            ready,
            folder: r"D:\ochre-dev\bin\shim".to_owned(),
            root: "D:/ochre-dev".to_owned(),
            shadowed: if shadowed {
                vec![Shadow {
                    name: "php".to_owned(),
                    path: r"C:\xampp\php\php.exe".to_owned(),
                }]
            } else {
                Vec::new()
            },
            php_default: None,
        };
        assert_eq!(shim_path(None).result, CheckResult::Info);
        assert_eq!(
            shim_path(Some(&info(true, true, true, false))).result,
            CheckResult::Ok
        );
        assert_eq!(
            shim_path(Some(&info(false, false, true, false))).result,
            CheckResult::Warning
        );
        assert_eq!(
            shim_path(Some(&info(true, true, false, false))).result,
            CheckResult::Problem
        );
        let shadowed = shim_path(Some(&info(true, true, true, true)));
        assert_eq!(shadowed.result, CheckResult::Warning);
        assert_eq!(
            shadowed.params["shadowed"],
            json!([r"C:\xampp\php\php.exe"])
        );
        assert_eq!(
            shim_path(Some(&info(true, false, true, false))).result,
            CheckResult::Warning
        );
    }

    #[test]
    fn a_pool_watches_its_dispatcher_and_members() {
        let key = SlotKey {
            tool: Tool::Php,
            slot: slot(8, 4),
        };
        assert_eq!(pool_ports(key, 2), vec![15840, 15841, 15842]);
        assert_eq!(pool_ports(key, 20).len(), 10);
    }
}
