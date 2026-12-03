// SPDX-License-Identifier: GPL-3.0-or-later

//! Turns the config into concrete [`ServiceSpec`]s and command lines.

use std::path::{Path, PathBuf};

use crate::config::{AppConfig, PhpPool};
use crate::layout::{Layout, forward_slashes};
use crate::project::Project;
use crate::service::{ServiceKind, ServiceSpec};
use crate::slots::{SlotKey, Slots, Tool};
use crate::version::Slot;

pub const NGINX: &str = "nginx";

pub fn php_member_name(slot: Slot, instance: u8) -> String {
    format!("{}-{instance}", slot.php_group())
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
                pools.push(PhpPool {
                    slot,
                    path: layout.bin_dir(Tool::Php).join(folder),
                    min: settings.min,
                    max: settings.max,
                    idle: settings.idle,
                    max_requests: settings.max_requests,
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
            (
                "PHP_FCGI_MAX_REQUESTS".to_owned(),
                pool.max_requests.to_string(),
            ),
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
        recycles: pool.max_requests > 0,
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
        recycles: false,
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
                .contains(&("PHP_FCGI_MAX_REQUESTS".into(), "500".into()))
        );
        assert!(
            spec.env
                .iter()
                .any(|(k, v)| k == "PHPRC" && v.ends_with("8.4"))
        );
        assert!(spec.env.iter().any(|(k, v)| k == "PHP_INI_SCAN_DIR"
            && forward_slashes(Path::new(v)) == "D:/ochre dev/etc/php/8.4/conf.d"));
        assert_eq!(spec.port, 15841);
        assert!(spec.recycles);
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
}
