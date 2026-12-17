// SPDX-License-Identifier: GPL-3.0-or-later

//! Turns the config into concrete [`ServiceSpec`]s and command lines.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::config::{AppConfig, PhpPool, ServiceSettings};
use crate::layout::{Layout, forward_slashes};
use crate::project::Project;
use crate::service::{Health, Init, ServiceKind, ServiceSpec};
use crate::slots::{SlotKey, Slots, Tool};
use crate::version::Slot;
use crate::xdebug;

pub const NGINX: &str = "nginx";

/// MySQL upgrades its data at the first start of a new build, which can take
/// minutes; every start gets that long.
pub const MYSQL_READY_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// What mysqld runs once it has initialised a data folder: `root` from
/// 127.0.0.1 as well, since `DB_HOST=127.0.0.1` connects over TCP, with no
/// password like `root@localhost`.
pub const MYSQL_INIT_SQL: &str = "CREATE USER IF NOT EXISTS 'root'@'127.0.0.1' IDENTIFIED BY '';
GRANT ALL PRIVILEGES ON *.* TO 'root'@'127.0.0.1' WITH GRANT OPTION;
";

/// RustFS's credentials, passed on its command line; its own defaults, shown
/// to the user rather than left implicit.
pub const RUSTFS_ACCESS_KEY: &str = "rustfsadmin";
pub const RUSTFS_SECRET_KEY: &str = "rustfsadmin";
/// RustFS's readiness check: storage, IAM and locks are up.
pub const RUSTFS_HEALTH: &str = "/health/ready";
/// On a cold disk, with MySQL starting at the same time, RustFS was seen
/// opening its port after 23 s and still not ready at 30 s.
pub const RUSTFS_READY_TIMEOUT: Duration = Duration::from_secs(60);

pub fn php_member_name(slot: Slot, instance: u8) -> String {
    format!("{}-{instance}", slot.php_group())
}

/// What a slot runs as: `php84` (the pool), `nginx`, `mysql-8.4`,
/// `redis-8.12`, `mailpit`, `rustfs`.
pub fn service_name(key: SlotKey) -> String {
    match key.tool {
        Tool::Php => key.slot.php_group(),
        Tool::Nginx => NGINX.to_owned(),
        Tool::Mysql | Tool::Redis => format!("{}-{}", key.tool, key.slot),
        Tool::Mailpit | Tool::Rustfs | Tool::Composer => key.tool.name().to_owned(),
    }
}

/// The Mailpit or RustFS slot to run: `slot` in its section, else the
/// highest installed one.
pub fn single_slot(config: &AppConfig, slots: &Slots, tool: Tool) -> Option<Slot> {
    config
        .single(tool)
        .slot
        .or_else(|| slots.installed(tool).map(|(key, _)| key.slot).max())
}

/// How a MySQL, Redis, Mailpit or RustFS slot runs from `dir`, its active
/// patch; None until its ports are chosen, and for PHP and nginx, which run
/// as pools and nginx's own service.
pub fn service_spec(
    layout: &Layout,
    key: SlotKey,
    dir: &Path,
    settings: &ServiceSettings,
) -> Option<ServiceSpec> {
    let name = service_name(key);
    let data = layout.data_dir(key);
    match key.tool {
        Tool::Mailpit => {
            let (smtp, web) = (settings.port?, settings.second_port?);
            Some(ServiceSpec {
                exe: dir.join("mailpit.exe"),
                args: vec![
                    "--smtp".to_owned(),
                    format!("127.0.0.1:{smtp}"),
                    "--listen".to_owned(),
                    format!("127.0.0.1:{web}"),
                    "--database".to_owned(),
                    data.join("mailpit.db").to_string_lossy().into_owned(),
                ],
                env: Vec::new(),
                cwd: data,
                port: smtp,
                log_file: layout.service_log_file(&name),
                followed_logs: Vec::new(),
                health: Health::Http {
                    port: web,
                    path: "/livez".to_owned(),
                },
                held_ports: vec![smtp, web],
                ready_timeout: None,
                init: None,
                restart: None,
                group: None,
                kind: ServiceKind::Mailpit,
                name,
            })
        }
        Tool::Mysql => {
            let port = settings.port?;
            let slot = key.slot;
            let defaults = format!("--defaults-file={}", layout.mysql_ochre_cnf(slot).display());
            let staging = layout.mysql_data_beside(slot, "partial");
            Some(ServiceSpec {
                exe: dir.join("bin").join("mysqld.exe"),
                args: vec![defaults.clone()],
                env: Vec::new(),
                cwd: dir.to_path_buf(),
                port,
                log_file: layout.service_log_file(&name),
                followed_logs: vec![layout.mysql_error_log(slot)],
                health: Health::MysqlHandshake { slot },
                held_ports: vec![port],
                ready_timeout: Some(MYSQL_READY_TIMEOUT),
                init: Some(Init {
                    args: vec![
                        defaults,
                        "--initialize-insecure".to_owned(),
                        format!("--datadir={}", forward_slashes(&staging)),
                        format!(
                            "--init-file={}",
                            forward_slashes(&layout.mysql_init_sql(slot))
                        ),
                    ],
                    creates: data,
                    staging,
                }),
                restart: None,
                group: None,
                kind: ServiceKind::Mysql,
                name,
            })
        }
        Tool::Redis => {
            let port = settings.port?;
            Some(ServiceSpec {
                exe: dir.join("redis-server.exe"),
                args: vec![cygwin_path(&layout.redis_ochre_conf(key.slot))],
                env: Vec::new(),
                cwd: dir.to_path_buf(),
                port,
                log_file: layout.service_log_file(&name),
                followed_logs: Vec::new(),
                health: Health::RedisPing,
                held_ports: vec![port],
                ready_timeout: None,
                init: None,
                restart: None,
                group: None,
                kind: ServiceKind::Redis,
                name,
            })
        }
        Tool::Rustfs => {
            let (s3, console) = (settings.port?, settings.second_port?);
            let path = |path: PathBuf| path.to_string_lossy().into_owned();
            // RustFS splits its volume argument at spaces, so it gets the data
            // folder relative to the root it runs from.
            let volume = data.strip_prefix(layout.root()).unwrap_or(&data);
            Some(ServiceSpec {
                exe: dir.join("rustfs.exe"),
                args: vec![
                    "server".to_owned(),
                    volume.to_string_lossy().into_owned(),
                    "--address".to_owned(),
                    format!("127.0.0.1:{s3}"),
                    "--console-enable".to_owned(),
                    "--console-address".to_owned(),
                    format!("127.0.0.1:{console}"),
                    "--access-key".to_owned(),
                    RUSTFS_ACCESS_KEY.to_owned(),
                    "--secret-key".to_owned(),
                    RUSTFS_SECRET_KEY.to_owned(),
                ],
                env: vec![
                    (
                        "RUSTFS_LOG_DIRECTORY".to_owned(),
                        path(layout.rustfs_log_dir()),
                    ),
                    (
                        "RUSTFS_TARGET_STORE_DIR".to_owned(),
                        path(layout.rustfs_events_dir()),
                    ),
                ],
                cwd: layout.root().to_path_buf(),
                port: s3,
                log_file: layout.service_log_file(&name),
                followed_logs: Vec::new(),
                health: Health::Http {
                    port: s3,
                    path: RUSTFS_HEALTH.to_owned(),
                },
                held_ports: vec![s3, console],
                ready_timeout: Some(RUSTFS_READY_TIMEOUT),
                init: None,
                restart: None,
                group: None,
                kind: ServiceKind::Rustfs,
                name,
            })
        }
        Tool::Php | Tool::Nginx | Tool::Composer => None,
    }
}

/// `etc/mysql/<slot>/my.ini`, written once and the user's from then on.
/// `conf.d/00-ochre.cnf` includes it first, so Ochre's values win for the
/// keys they set. It names no path of the root, which can then be moved.
pub fn mysql_my_ini(slot: Slot) -> String {
    format!(
        "# MySQL {slot}. This file is yours: Ochre wrote it once and never changes it.
# Ochre's own settings (port, address, folders) are in conf.d/00-ochre.cnf,
# which reads this file first, so they win over the same keys here.

[mysqld]
# max_connections = 151
# innodb_buffer_pool_size = 128M
"
    )
}

/// `etc/redis/<slot>/redis.conf`, written once and the user's from then on.
/// `00-ochre.conf` includes it first, so Ochre's values win.
pub fn redis_user_conf(slot: Slot) -> String {
    format!(
        "# Redis {slot}. This file is yours: Ochre wrote it once and never changes it.
# Ochre's own settings (port, address, data folder) are in 00-ochre.conf,
# which includes this file first, so they win over the same keys here.
# Paths are Cygwin paths: /cygdrive/d/folder for D:\\folder.

# maxmemory 256mb
# maxmemory-policy allkeys-lru
"
    )
}

/// `etc/redis/<slot>/00-ochre.conf`, written before every start and the
/// file redis-server runs on: the user's `redis.conf`, then the port,
/// 127.0.0.1 only, the data folder, and the log on stdout, which the agent
/// keeps in the service's log.
pub fn redis_ochre_conf(layout: &Layout, slot: Slot, port: u16) -> String {
    let data = layout.data_dir(SlotKey {
        tool: Tool::Redis,
        slot,
    });
    format!(
        "# Written by Ochre before every start: changes here are lost. Yours go in redis.conf.
include \"{}\"
port {port}
bind 127.0.0.1
protected-mode yes
dir \"{}\"
logfile \"\"
daemonize no
",
        cygwin_path(&layout.redis_conf(slot)),
        cygwin_path(&data)
    )
}

/// The path as the Cygwin build of Redis reads it: `D:\ochre\x` is
/// `/cygdrive/d/ochre/x`, a share `\\server\x` is `//server/x`.
pub fn cygwin_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = char::from(bytes[0]).to_ascii_lowercase();
        let rest = text[2..].trim_start_matches('/');
        format!("/cygdrive/{drive}/{rest}")
    } else {
        text
    }
}

/// `etc/mysql/<slot>/conf.d/00-ochre.cnf`, written before every start and
/// the file mysqld runs on: the user's `my.ini`, then the port, 127.0.0.1
/// only, no X Protocol, the active build and the folders.
pub fn mysql_ochre_cnf(layout: &Layout, slot: Slot, basedir: &Path, port: u16) -> String {
    let data = layout.data_dir(SlotKey {
        tool: Tool::Mysql,
        slot,
    });
    format!(
        "# Written by Ochre before every start: changes here are lost. Yours go in my.ini.
!include {}

[mysqld]
port = {port}
bind-address = 127.0.0.1
mysqlx = OFF
basedir = \"{}\"
datadir = \"{}\"
log-error = \"{}\"
tmpdir = \"{}\"
",
        forward_slashes(&layout.mysql_ini(slot)),
        forward_slashes(basedir),
        forward_slashes(&data),
        forward_slashes(&layout.mysql_error_log(slot)),
        forward_slashes(&layout.mysql_temp_dir(slot)),
    )
}

/// A MySQL, Redis, Mailpit or RustFS service the installed slots give, and
/// whether it is set to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolService {
    pub key: SlotKey,
    pub spec: ServiceSpec,
    pub run: bool,
}

/// Every MySQL and Redis slot, and the one Mailpit and RustFS slot that
/// runs; a slot whose spec cannot be built yet is left out.
pub fn tool_services(layout: &Layout, config: &AppConfig, slots: &Slots) -> Vec<ToolService> {
    let mut services = Vec::new();
    for tool in Tool::ALL.into_iter().filter(|tool| tool.is_service()) {
        let keys: Vec<SlotKey> = if tool.single() {
            single_slot(config, slots, tool)
                .map(|slot| SlotKey { tool, slot })
                .into_iter()
                .collect()
        } else {
            slots.installed(tool).map(|(key, _)| key).collect()
        };
        for key in keys {
            let Some(folder) = slots.active_folder(key) else {
                continue;
            };
            let settings = config.service(tool, key.slot);
            let dir = layout.bin_dir(tool).join(folder);
            if let Some(spec) = service_spec(layout, key, &dir, &settings) {
                services.push(ToolService {
                    key,
                    spec,
                    run: settings.run,
                });
            }
        }
    }
    services
}

/// The PHP slots that run: those the enabled projects use and those set to
/// `run`, each once, in order.
pub fn php_slots(config: &AppConfig, projects: &[Project]) -> Vec<Slot> {
    let mut slots: Vec<Slot> = projects
        .iter()
        .filter(|project| project.enabled)
        .filter_map(|project| project.php)
        .chain(config.php_run_slots())
        .collect();
    slots.sort();
    slots.dedup();
    slots
}

/// The pools to run: one per slot in `wanted`, from the slot's active patch.
/// Slots that are not installed come back in `missing`.
pub fn php_pools(
    layout: &Layout,
    config: &AppConfig,
    slots: &Slots,
    wanted: &[Slot],
) -> (Vec<PhpPool>, Vec<Slot>) {
    let mut pools = Vec::new();
    let mut missing = Vec::new();
    for &slot in wanted {
        let key = SlotKey {
            tool: Tool::Php,
            slot,
        };
        match slots.active_folder(key) {
            Some(folder) => {
                let settings = config.php_settings(slot);
                let xdebug = slots
                    .get(key)
                    .and_then(|record| record.xdebug.as_deref())
                    .map(|folder| layout.xdebug_dir().join(folder).join(xdebug::DLL));
                pools.push(PhpPool {
                    slot,
                    path: layout.bin_dir(Tool::Php).join(folder),
                    min: settings.min,
                    max: settings.max,
                    idle: settings.idle,
                    max_requests: settings.max_requests,
                    xdebug,
                });
            }
            None => missing.push(slot),
        }
    }
    (pools, missing)
}

pub fn php_cgi_exe(layout: &Layout, pool: &PhpPool) -> PathBuf {
    layout.resolve(&pool.path).join("php-cgi.exe")
}

pub fn php_member_spec(layout: &Layout, pool: &PhpPool, instance: u8, port: u16) -> ServiceSpec {
    let php_dir = layout.resolve(&pool.path);
    ServiceSpec {
        name: php_member_name(pool.slot, instance),
        group: Some(pool.slot.php_group()),
        kind: ServiceKind::PhpCgi,
        exe: php_dir.join("php-cgi.exe"),
        args: vec![
            "-b".to_owned(),
            format!("127.0.0.1:{port}"),
            "-c".to_owned(),
            layout.php_ini(pool.slot).to_string_lossy().into_owned(),
        ],
        env: vec![
            // The dispatcher replaces members at `max_requests`; php-cgi's own
            // limit (500 when unset) would exit while a connection waits.
            ("PHP_FCGI_MAX_REQUESTS".to_owned(), "0".to_owned()),
            (
                "PHPRC".to_owned(),
                layout.php_etc_dir(pool.slot).to_string_lossy().into_owned(),
            ),
            // Read after php.ini, so 00-ochre.ini's extension_dir wins.
            (
                "PHP_INI_SCAN_DIR".to_owned(),
                layout.php_conf_d(pool.slot).to_string_lossy().into_owned(),
            ),
        ],
        cwd: php_dir,
        port,
        log_file: layout.php_log_file(pool.slot, instance),
        followed_logs: Vec::new(),
        health: Health::Tcp,
        held_ports: Vec::new(),
        ready_timeout: None,
        init: None,
        restart: None,
    }
}

/// The nginx slot to run: `[nginx] slot`, else the highest installed one.
pub fn nginx_slot(config: &AppConfig, slots: &Slots) -> Option<Slot> {
    config
        .nginx
        .slot
        .or_else(|| slots.installed(Tool::Nginx).map(|(key, _)| key.slot).max())
}

/// The folder of the chosen slot's active patch; None when it is not installed.
pub fn nginx_dir(layout: &Layout, config: &AppConfig, slots: &Slots) -> Option<PathBuf> {
    let slot = nginx_slot(config, slots)?;
    let folder = slots.active_folder(SlotKey {
        tool: Tool::Nginx,
        slot,
    })?;
    Some(layout.bin_dir(Tool::Nginx).join(folder))
}

pub fn nginx_exe(nginx_dir: &Path) -> PathBuf {
    nginx_dir.join("nginx.exe")
}

/// `-p <root>/ -e logs/nginx/error.log -c <conf_rel>`, shared by start, `-t`,
/// `-s reload` and `-s quit` so they all address the same instance.
/// `-e` keeps nginx from creating `<root>/logs/error.log` before it reads the config.
pub fn nginx_args(layout: &Layout, conf_rel: &str) -> Vec<String> {
    let prefix = format!("{}/", forward_slashes(layout.root()).trim_end_matches('/'));
    vec![
        "-p".to_owned(),
        prefix,
        "-e".to_owned(),
        Layout::NGINX_ERROR_LOG_REL.to_owned(),
        "-c".to_owned(),
        conf_rel.to_owned(),
    ]
}

pub fn nginx_base_args(layout: &Layout) -> Vec<String> {
    nginx_args(layout, Layout::NGINX_CONF_REL)
}

pub fn nginx_signal_args(layout: &Layout, signal: &str) -> Vec<String> {
    let mut args = nginx_base_args(layout);
    args.extend(["-s".to_owned(), signal.to_owned()]);
    args
}

pub fn nginx_test_args(layout: &Layout) -> Vec<String> {
    let mut args = nginx_args(layout, Layout::NGINX_STAGING_CONF_REL);
    args.push("-t".to_owned());
    args
}

pub fn nginx_spec(layout: &Layout, nginx_dir: &Path, port: u16) -> ServiceSpec {
    ServiceSpec {
        name: NGINX.to_owned(),
        group: None,
        kind: ServiceKind::Nginx,
        exe: nginx_exe(nginx_dir),
        args: nginx_base_args(layout),
        env: Vec::new(),
        cwd: layout.root().to_path_buf(),
        port,
        log_file: layout.nginx_log_file(),
        followed_logs: vec![layout.nginx_error_log(), layout.nginx_access_log()],
        health: Health::Tcp,
        held_ports: Vec::new(),
        ready_timeout: None,
        init: None,
        restart: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slots::Patch;

    fn layout() -> Layout {
        Layout::new(r"D:\ochre dev")
    }

    fn pool() -> PhpPool {
        PhpPool {
            slot: Slot { major: 8, minor: 4 },
            path: PathBuf::from("bin/php/8.4.27"),
            min: 1,
            max: 8,
            idle: 300,
            max_requests: 500,
            xdebug: None,
        }
    }

    #[test]
    fn php_member_spec_matches_the_spec() {
        let spec = php_member_spec(&layout(), &pool(), 2, 15841);
        assert_eq!(spec.name, "php84-2");
        assert_eq!(spec.group.as_deref(), Some("php84"));
        assert_eq!(spec.kind, ServiceKind::PhpCgi);
        assert_eq!(
            forward_slashes(&spec.exe),
            "D:/ochre dev/bin/php/8.4.27/php-cgi.exe"
        );
        assert_eq!(spec.args[..2], ["-b", "127.0.0.1:15841"]);
        assert_eq!(spec.args[2], "-c");
        assert_eq!(
            forward_slashes(std::path::Path::new(&spec.args[3])),
            "D:/ochre dev/etc/php/8.4/php.ini"
        );
        assert!(
            spec.env
                .contains(&("PHP_FCGI_MAX_REQUESTS".into(), "0".into()))
        );
        assert!(
            spec.env
                .iter()
                .any(|(k, v)| k == "PHPRC" && v.ends_with("8.4"))
        );
        assert!(spec.env.iter().any(|(k, v)| k == "PHP_INI_SCAN_DIR"
            && forward_slashes(Path::new(v)) == "D:/ochre dev/etc/php/8.4/conf.d"));
        assert_eq!(spec.port, 15841);
        assert_eq!(
            forward_slashes(&spec.log_file),
            "D:/ochre dev/logs/php84/2.log"
        );
    }

    #[test]
    fn nginx_args_share_prefix_and_config() {
        let args = nginx_signal_args(&layout(), "quit");
        assert_eq!(
            args,
            [
                "-p",
                "D:/ochre dev/",
                "-e",
                "logs/nginx/error.log",
                "-c",
                "etc/nginx/nginx.conf",
                "-s",
                "quit"
            ]
        );
        assert_eq!(nginx_base_args(&Layout::new("D:/"))[1], "D:/");
        assert_eq!(
            nginx_test_args(&layout())[4..],
            ["-c", "etc/nginx.staging/nginx.conf", "-t"]
        );
    }

    fn project(id: &str, php: Option<&str>, enabled: bool) -> Project {
        Project {
            id: id.to_owned(),
            name: id.to_owned(),
            group: None,
            path: "D:/w".to_owned(),
            preset: if php.is_some() { "php" } else { "static" }.to_owned(),
            docroot: String::new(),
            php: php.map(|text| text.parse().unwrap()),
            domains: Vec::new(),
            tls: false,
            enabled,
            local_port: None,
            proxy_port: None,
            ejected: false,
            processes: Vec::new(),
            schedules: Vec::new(),
        }
    }

    #[test]
    fn pools_come_from_the_enabled_projects_and_the_active_patches() {
        let config =
            AppConfig::parse("[php.\"8.4\"]\nmax = 2\n[php.\"7.4\"]\nrun = true\n").unwrap();
        let projects = [
            project("a", Some("8.4"), true),
            project("b", Some("8.3"), true),
            project("c", Some("8.4"), true),
            project("d", Some("8.2"), false),
            project("e", None, true),
        ];
        let wanted = php_slots(&config, &projects);
        assert_eq!(
            wanted,
            [
                Slot { major: 7, minor: 4 },
                Slot { major: 8, minor: 3 },
                Slot { major: 8, minor: 4 }
            ]
        );
        let mut slots = Slots::default();
        let version = "8.4.28".parse().unwrap();
        slots
            .register(Tool::Php, version, Patch::manual("8.4.28", version))
            .unwrap();
        let (pools, missing) = php_pools(&layout(), &config, &slots, &wanted);
        assert_eq!(pools.len(), 1);
        assert_eq!((pools[0].min, pools[0].max), (1, 2));
        assert_eq!(
            forward_slashes(&pools[0].path),
            "D:/ochre dev/bin/php/8.4.28"
        );
        assert_eq!(pools[0].xdebug, None);
        let key = SlotKey {
            tool: Tool::Php,
            slot: Slot { major: 8, minor: 4 },
        };
        slots
            .set_xdebug(key, Some("3.5.3-8.4-vs17".to_owned()))
            .unwrap();
        let (pools, _) = php_pools(&layout(), &config, &slots, &wanted);
        assert_eq!(
            pools[0].xdebug.as_deref().map(forward_slashes),
            Some("D:/ochre dev/bin/pecl/xdebug/3.5.3-8.4-vs17/php_xdebug.dll".to_owned())
        );
        assert_eq!(
            missing,
            [Slot { major: 7, minor: 4 }, Slot { major: 8, minor: 3 }]
        );
    }

    #[test]
    fn nginx_runs_the_configured_slot_else_the_highest() {
        let mut slots = Slots::default();
        let mut config = AppConfig::default();
        assert_eq!(nginx_dir(&layout(), &config, &slots), None);
        for text in ["1.30.8", "1.31.10"] {
            let version = text.parse().unwrap();
            slots
                .register(Tool::Nginx, version, Patch::manual(text, version))
                .unwrap();
        }
        let dir = nginx_dir(&layout(), &config, &slots).unwrap();
        assert_eq!(forward_slashes(&dir), "D:/ochre dev/bin/nginx/1.31.10");

        config.nginx.slot = Some(Slot {
            major: 1,
            minor: 30,
        });
        let dir = nginx_dir(&layout(), &config, &slots).unwrap();
        assert_eq!(forward_slashes(&dir), "D:/ochre dev/bin/nginx/1.30.8");

        config.nginx.slot = Some(Slot {
            major: 1,
            minor: 28,
        });
        assert_eq!(nginx_dir(&layout(), &config, &slots), None);
    }

    #[test]
    fn nginx_spec_uses_base_args() {
        let dir = layout().resolve(Path::new("bin/nginx/1.28.0"));
        let spec = nginx_spec(&layout(), &dir, 15080);
        assert_eq!(spec.name, "nginx");
        assert_eq!(spec.args, nginx_base_args(&layout()));
        assert_eq!(
            forward_slashes(&spec.exe),
            "D:/ochre dev/bin/nginx/1.28.0/nginx.exe"
        );
        assert_eq!(spec.port, 15080);
    }

    #[test]
    fn services_are_named_by_tool_and_slot() {
        let key = |text: &str| text.parse::<SlotKey>().unwrap();
        assert_eq!(service_name(key("php 8.4")), "php84");
        assert_eq!(service_name(key("nginx 1.30")), "nginx");
        assert_eq!(service_name(key("mysql 8.4")), "mysql-8.4");
        assert_eq!(service_name(key("redis 8.12")), "redis-8.12");
        assert_eq!(service_name(key("mailpit 1.29")), "mailpit");
        assert_eq!(service_name(key("rustfs 1.0")), "rustfs");
    }

    #[test]
    fn redis_runs_on_its_conf_with_cygwin_paths() {
        let mut slots = Slots::default();
        let version = "8.12.0".parse().unwrap();
        slots
            .register(Tool::Redis, version, Patch::manual("8.12.0", version))
            .unwrap();
        let config = AppConfig::parse(
            "[redis.\"8.12\"]
run = true
port = 15379
",
        )
        .unwrap();
        let services = tool_services(&layout(), &config, &slots);
        let ToolService { spec, run, .. } = &services[0];
        assert!(run);
        assert_eq!(spec.name, "redis-8.12");
        assert_eq!(spec.kind, ServiceKind::Redis);
        assert_eq!(
            forward_slashes(&spec.exe),
            "D:/ochre dev/bin/redis/8.12.0/redis-server.exe"
        );
        assert_eq!(
            spec.args,
            ["/cygdrive/d/ochre dev/etc/redis/8.12/00-ochre.conf"]
        );
        assert_eq!(spec.health, Health::RedisPing);
        assert_eq!(spec.held_ports, [15379]);
        assert_eq!(
            forward_slashes(&spec.log_file),
            "D:/ochre dev/logs/redis-8.12.log"
        );

        let slot = "8.12".parse().unwrap();
        let ochre = redis_ochre_conf(&layout(), slot, 15379);
        for line in [
            "port 15379",
            "bind 127.0.0.1",
            "protected-mode yes",
            "dir \"/cygdrive/d/ochre dev/data/redis/8.12\"",
            "logfile \"\"",
        ] {
            assert!(ochre.lines().any(|l| l == line), "{line}");
        }
        let settings: Vec<&str> = ochre.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(
            settings.first(),
            Some(&"include \"/cygdrive/d/ochre dev/etc/redis/8.12/redis.conf\"")
        );
        let user = redis_user_conf(slot);
        assert!(!user.lines().any(|l| l.starts_with("include")), "{user}");
        assert!(!user.contains("/cygdrive/d/ochre"), "{user}");
    }

    #[test]
    fn cygwin_paths() {
        assert_eq!(cygwin_path(Path::new(r"D:\ochre\x")), "/cygdrive/d/ochre/x");
        assert_eq!(cygwin_path(Path::new("c:/a b")), "/cygdrive/c/a b");
        assert_eq!(
            cygwin_path(Path::new(r"\\server\share\x")),
            "//server/share/x"
        );
    }

    #[test]
    fn rustfs_listens_on_127_0_0_1_and_writes_inside_the_root() {
        let mut slots = Slots::default();
        let version = "1.0.7".parse().unwrap();
        slots
            .register(Tool::Rustfs, version, Patch::manual("1.0.7", version))
            .unwrap();
        let config = AppConfig::parse(
            "[rustfs]
run = true
port = 15090
console_port = 15091
",
        )
        .unwrap();
        let services = tool_services(&layout(), &config, &slots);
        let ToolService { spec, .. } = &services[0];
        assert_eq!(spec.name, "rustfs");
        assert_eq!(spec.kind, ServiceKind::Rustfs);
        assert_eq!(spec.ready_timeout, Some(RUSTFS_READY_TIMEOUT));
        assert_eq!(spec.args[0], "server");
        assert_eq!(forward_slashes(Path::new(&spec.args[1])), "data/rustfs");
        assert_eq!(
            spec.args[2..],
            [
                "--address",
                "127.0.0.1:15090",
                "--console-enable",
                "--console-address",
                "127.0.0.1:15091",
                "--access-key",
                "rustfsadmin",
                "--secret-key",
                "rustfsadmin"
            ]
        );
        let env: Vec<(String, String)> = spec
            .env
            .iter()
            .map(|(key, value)| (key.clone(), forward_slashes(Path::new(value))))
            .collect();
        assert_eq!(
            env,
            [
                (
                    "RUSTFS_LOG_DIRECTORY".to_owned(),
                    "D:/ochre dev/logs/rustfs".to_owned()
                ),
                (
                    "RUSTFS_TARGET_STORE_DIR".to_owned(),
                    "D:/ochre dev/run/rustfs".to_owned()
                )
            ]
        );
        assert_eq!(forward_slashes(&spec.cwd), "D:/ochre dev");
        assert_eq!(spec.held_ports, [15090, 15091]);
        assert_eq!(
            spec.health,
            Health::Http {
                port: 15090,
                path: "/health/ready".to_owned()
            }
        );
    }

    #[test]
    fn mailpit_runs_from_its_data_folder_once_its_ports_are_set() {
        let mut slots = Slots::default();
        for text in ["1.28.4", "1.29.1"] {
            let version = text.parse().unwrap();
            slots
                .register(Tool::Mailpit, version, Patch::manual(text, version))
                .unwrap();
        }
        let config = AppConfig::default();
        assert_eq!(tool_services(&layout(), &config, &slots), Vec::new());

        let config = AppConfig::parse(
            "[mailpit]
run = true
port = 11025
web_port = 18025
",
        )
        .unwrap();
        let services = tool_services(&layout(), &config, &slots);
        assert_eq!(services.len(), 1);
        let ToolService { key, spec, run } = &services[0];
        assert_eq!(key.slot.to_string(), "1.29");
        assert!(run);
        assert_eq!(spec.name, "mailpit");
        assert_eq!(spec.kind, ServiceKind::Mailpit);
        assert_eq!(
            forward_slashes(&spec.exe),
            "D:/ochre dev/bin/mailpit/1.29.1/mailpit.exe"
        );
        assert_eq!(
            spec.args[..4],
            ["--smtp", "127.0.0.1:11025", "--listen", "127.0.0.1:18025"]
        );
        assert_eq!(
            forward_slashes(Path::new(&spec.args[5])),
            "D:/ochre dev/data/mailpit/mailpit.db"
        );
        assert_eq!(forward_slashes(&spec.cwd), "D:/ochre dev/data/mailpit");
        assert_eq!(
            forward_slashes(&spec.log_file),
            "D:/ochre dev/logs/mailpit.log"
        );
        assert_eq!(spec.port, 11025);
        assert_eq!(spec.held_ports, [11025, 18025]);
        assert_eq!(
            spec.health,
            Health::Http {
                port: 18025,
                path: "/livez".to_owned()
            }
        );

        let pinned = AppConfig::parse(
            "[mailpit]
slot = \"1.28\"
port = 11025
web_port = 18025
",
        )
        .unwrap();
        let services = tool_services(&layout(), &pinned, &slots);
        assert_eq!(services[0].key.slot.to_string(), "1.28");
        assert!(!services[0].run);
    }

    #[test]
    fn mysql_runs_each_slot_from_its_my_ini_and_initialises_its_data_once() {
        let mut slots = Slots::default();
        for text in ["8.4.13.1", "9.7.4.1"] {
            let version = text.parse().unwrap();
            slots
                .register(Tool::Mysql, version, Patch::manual(text, version))
                .unwrap();
        }
        let config = AppConfig::parse(
            "[mysql.\"8.4\"]
run = true
port = 15306

[mysql.\"9.7\"]
port = 15307
",
        )
        .unwrap();
        let services = tool_services(&layout(), &config, &slots);
        assert_eq!(services.len(), 2);
        let ToolService { key, spec, run } = &services[0];
        assert_eq!(key.slot.to_string(), "8.4");
        assert!(run);
        assert!(!services[1].run);
        assert_eq!(spec.name, "mysql-8.4");
        assert_eq!(
            forward_slashes(&spec.exe),
            "D:/ochre dev/bin/mysql/8.4.13.1/bin/mysqld.exe"
        );
        assert_eq!(
            spec.args,
            [r"--defaults-file=D:\ochre dev\etc\mysql\8.4\conf.d\00-ochre.cnf"]
        );
        assert_eq!(spec.port, 15306);
        assert_eq!(spec.held_ports, [15306]);
        assert_eq!(
            spec.health,
            Health::MysqlHandshake {
                slot: Slot { major: 8, minor: 4 }
            }
        );
        assert_eq!(spec.ready_timeout, Some(MYSQL_READY_TIMEOUT));
        assert_eq!(
            forward_slashes(&spec.followed_logs[0]),
            "D:/ochre dev/logs/mysql-8.4-error.log"
        );
        let init = spec.init.as_ref().unwrap();
        assert_eq!(
            init.args[1..],
            [
                "--initialize-insecure",
                "--datadir=D:/ochre dev/data/mysql/8.4.partial",
                "--init-file=D:/ochre dev/run/mysql-8.4-init.sql"
            ]
        );
        assert_eq!(
            forward_slashes(&init.creates),
            "D:/ochre dev/data/mysql/8.4"
        );
        assert_eq!(services[1].spec.port, 15307);
    }

    #[test]
    fn mysqls_generated_file_holds_the_port_address_and_folders() {
        let slot = Slot { major: 8, minor: 4 };
        let cnf = mysql_ochre_cnf(
            &layout(),
            slot,
            Path::new(r"D:\ochre dev\bin\mysql\8.4.13.1"),
            15306,
        );
        for line in [
            "[mysqld]",
            "port = 15306",
            "bind-address = 127.0.0.1",
            "mysqlx = OFF",
            "basedir = \"D:/ochre dev/bin/mysql/8.4.13.1\"",
            "datadir = \"D:/ochre dev/data/mysql/8.4\"",
            "log-error = \"D:/ochre dev/logs/mysql-8.4-error.log\"",
            "tmpdir = \"D:/ochre dev/temp/mysql/8.4\"",
        ] {
            assert!(cnf.lines().any(|l| l == line), "{line} in {cnf}");
        }
        // First, so Ochre's values come after the user's; MySQL takes the
        // rest of the line, quotes included, as the path.
        let settings: Vec<&str> = cnf.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(
            settings.first(),
            Some(&"!include D:/ochre dev/etc/mysql/8.4/my.ini")
        );
        let ini = mysql_my_ini(slot);
        assert!(ini.contains("[mysqld]"));
        assert!(!ini.contains('!'), "{ini}");
        assert!(!ini.contains("D:/"), "{ini}");
    }
}
