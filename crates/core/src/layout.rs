// SPDX-License-Identifier: GPL-3.0-or-later

//! Where things live under the Ochre root folder.

use std::path::{Path, PathBuf};

use crate::slots::{SlotKey, Tool};
use crate::version::Slot;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    root: PathBuf,
}

/// The root the agent uses: `explicit` (`--root`), else `OCHRE_ROOT`, else
/// `agent_dir`, the folder holding the agent's exe. Clients that launch the
/// agent call it too, to find the agent's startup error.
pub fn agent_root(explicit: Option<PathBuf>, agent_dir: &Path) -> std::io::Result<PathBuf> {
    let root = explicit
        .or_else(|| std::env::var_os("OCHRE_ROOT").map(PathBuf::from))
        .unwrap_or_else(|| agent_dir.to_path_buf());
    // Not canonicalize(): its \\?\ prefix breaks nginx paths.
    std::path::absolute(root)
}

/// Whether Ochre can run in `root`: letters A-Z, digits, spaces and
/// punctuation only. MySQL and PHP read their option files in the Windows
/// code page and nginx its arguments, so any other character breaks them.
pub fn root_path_is_plain(root: &Path) -> bool {
    root.to_str()
        .is_some_and(|text| text.bytes().all(|b| (0x20..=0x7e).contains(&b)))
}

impl Layout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Layout { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolves a path from app.toml: relative paths are relative to the root.
    pub fn resolve(&self, path: &Path) -> PathBuf {
        self.root.join(path)
    }

    pub fn app_toml(&self) -> PathBuf {
        self.root.join("etc").join("app.toml")
    }

    pub fn state_file(&self) -> PathBuf {
        self.root.join("run").join("state.json")
    }

    pub fn startup_error_file(&self) -> PathBuf {
        self.root.join("run").join("startup-error.json")
    }

    pub fn agent_log_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn php_etc_dir(&self, slot: Slot) -> PathBuf {
        self.root.join("etc").join("php").join(slot.to_string())
    }

    pub fn php_ini(&self, slot: Slot) -> PathBuf {
        self.php_etc_dir(slot).join("php.ini")
    }

    /// `PHP_INI_SCAN_DIR` of the slot's pool.
    pub fn php_conf_d(&self, slot: Slot) -> PathBuf {
        self.php_etc_dir(slot).join("conf.d")
    }

    /// Generated: the values that depend on the active patch.
    pub fn php_ochre_ini(&self, slot: Slot) -> PathBuf {
        self.php_conf_d(slot).join("00-ochre.ini")
    }

    /// Generated while Xdebug is on for the slot, removed when it is off.
    pub fn php_xdebug_ini(&self, slot: Slot) -> PathBuf {
        self.php_conf_d(slot).join("50-xdebug.ini")
    }

    /// `bin/pecl/xdebug/`: a folder per Xdebug build, `3.5.3-8.4-vs17`.
    pub fn xdebug_dir(&self) -> PathBuf {
        self.root.join("bin").join("pecl").join("xdebug")
    }

    /// `bin/php`, `bin/nginx`: one folder per installed patch.
    pub fn bin_dir(&self, tool: Tool) -> PathBuf {
        self.root.join("bin").join(tool.name())
    }

    /// `bin/shim`: `php.exe` and `composer.exe`, copies of `ochre-shim.exe`.
    pub fn shim_dir(&self) -> PathBuf {
        self.root.join("bin").join("shim")
    }

    /// A service's data: `data/mysql/8.4/`, or `data/mailpit/` for a tool
    /// that runs one slot at a time. Never touched by an install or update.
    pub fn data_dir(&self, key: SlotKey) -> PathBuf {
        let dir = self.root.join("data").join(key.tool.name());
        if key.tool.single() {
            dir
        } else {
            dir.join(key.slot.to_string())
        }
    }

    /// `etc/mysql/8.4/`: the user's `my.ini` and Ochre's `conf.d/`.
    pub fn mysql_etc_dir(&self, slot: Slot) -> PathBuf {
        self.root.join("etc").join("mysql").join(slot.to_string())
    }

    /// The user's, written once; included first by `conf.d/00-ochre.cnf`.
    pub fn mysql_ini(&self, slot: Slot) -> PathBuf {
        self.mysql_etc_dir(slot).join("my.ini")
    }

    pub fn mysql_conf_d(&self, slot: Slot) -> PathBuf {
        self.mysql_etc_dir(slot).join("conf.d")
    }

    /// Generated: port, address and folders; mysqld starts with
    /// `--defaults-file` on it.
    pub fn mysql_ochre_cnf(&self, slot: Slot) -> PathBuf {
        self.mysql_conf_d(slot).join("00-ochre.cnf")
    }

    /// Written by mysqld; the agent follows it into the service's log.
    pub fn mysql_error_log(&self, slot: Slot) -> PathBuf {
        self.root
            .join("logs")
            .join(format!("mysql-{slot}-error.log"))
    }

    /// The statements mysqld runs when it initialises the data folder.
    pub fn mysql_init_sql(&self, slot: Slot) -> PathBuf {
        self.root.join("run").join(format!("mysql-{slot}-init.sql"))
    }

    /// A folder next to the slot's data folder: `data/mysql/8.4.<suffix>`, for
    /// the copy an update makes (`before-8.4.13.1`) or a first
    /// initialisation (`partial`).
    pub fn mysql_data_beside(&self, slot: Slot, suffix: &str) -> PathBuf {
        self.root
            .join("data")
            .join("mysql")
            .join(format!("{slot}.{suffix}"))
    }

    /// `etc/redis/8.12/`: the user's `redis.conf` and Ochre's `00-ochre.conf`.
    pub fn redis_etc_dir(&self, slot: Slot) -> PathBuf {
        self.root.join("etc").join("redis").join(slot.to_string())
    }

    /// The user's, written once; included first by `00-ochre.conf`.
    pub fn redis_conf(&self, slot: Slot) -> PathBuf {
        self.redis_etc_dir(slot).join("redis.conf")
    }

    /// Generated: port, address and data folder; redis-server starts on it.
    pub fn redis_ochre_conf(&self, slot: Slot) -> PathBuf {
        self.redis_etc_dir(slot).join("00-ochre.conf")
    }

    /// Where RustFS would write log files of its own (it logs to stdout).
    pub fn rustfs_log_dir(&self) -> PathBuf {
        self.root.join("logs").join("rustfs")
    }

    /// RustFS's queue of event notifications not yet delivered; its default
    /// is `%ProgramData%\RustFS`.
    pub fn rustfs_events_dir(&self) -> PathBuf {
        self.root.join("run").join("rustfs")
    }

    /// The log of a MySQL, Redis, Mailpit or RustFS service: `logs/mysql-8.4.log`.
    pub fn service_log_file(&self, service: &str) -> PathBuf {
        self.root.join("logs").join(format!("{service}.log"))
    }

    /// The logs of a project's processes and schedules.
    pub fn project_log_dir(&self, id: &str) -> PathBuf {
        self.root.join("logs").join("projects").join(id)
    }

    /// `logs/projects/shop/queue.log`.
    pub fn process_log(&self, id: &str, process: &str) -> PathBuf {
        self.project_log_dir(id).join(format!("{process}.log"))
    }

    /// The services' temporary files: `temp/nginx/`, `temp/mysql/8.4/`,
    /// `temp/php/8.4/`, so none go to the user's temp folder.
    pub fn temp_dir(&self) -> PathBuf {
        self.root.join("temp")
    }

    /// MySQL's `tmpdir`.
    pub fn mysql_temp_dir(&self, slot: Slot) -> PathBuf {
        self.temp_dir().join("mysql").join(slot.to_string())
    }

    /// PHP's `sys_temp_dir`; uploads and sessions go in folders inside it.
    pub fn php_temp_dir(&self, slot: Slot) -> PathBuf {
        self.temp_dir().join("php").join(slot.to_string())
    }

    pub fn php_upload_dir(&self, slot: Slot) -> PathBuf {
        self.php_temp_dir(slot).join("uploads")
    }

    pub fn php_session_dir(&self, slot: Slot) -> PathBuf {
        self.php_temp_dir(slot).join("sessions")
    }

    /// Download cache, safe to delete.
    pub fn downloads_dir(&self) -> PathBuf {
        self.root.join("downloads")
    }

    pub fn php_log_file(&self, slot: Slot, instance: u8) -> PathBuf {
        self.root
            .join("logs")
            .join(slot.php_group())
            .join(format!("{instance}.log"))
    }

    /// The nginx service's log: its console output, plus the lines the agent
    /// follows in error.log and access.log, in the order they appeared.
    pub fn nginx_log_file(&self) -> PathBuf {
        self.root.join("logs").join("nginx").join("console.log")
    }

    pub fn nginx_error_log(&self) -> PathBuf {
        self.root.join(Self::NGINX_ERROR_LOG_REL)
    }

    /// Where nginx.conf.j2 sends the access log.
    pub fn nginx_access_log(&self) -> PathBuf {
        self.root.join("logs").join("nginx").join("access.log")
    }

    /// nginx is always started with `-p <root>/ -e <this> -c <nginx_conf_rel>`.
    pub const NGINX_ERROR_LOG_REL: &str = "logs/nginx/error.log";
    pub const NGINX_CONF_REL: &str = "etc/nginx/nginx.conf";
    /// A new config is rendered here and checked with `nginx -t` before it
    /// replaces `etc/nginx`, which is then kept as `etc/nginx.prev`.
    pub const NGINX_STAGING_CONF_REL: &str = "etc/nginx.staging/nginx.conf";

    pub fn projects_dir(&self) -> PathBuf {
        self.root.join("etc").join("projects")
    }

    pub fn project_file(&self, id: &str) -> PathBuf {
        self.projects_dir().join(format!("{id}.toml"))
    }

    /// The project's nginx snippets, edited by the user.
    pub fn project_snippets_dir(&self, id: &str) -> PathBuf {
        self.projects_dir().join(format!("{id}.d"))
    }

    /// An ejected project's server blocks, used as they are.
    pub fn project_ejected_conf(&self, id: &str) -> PathBuf {
        self.projects_dir().join(format!("{id}.nginx.conf"))
    }

    /// User presets, `<name>.conf.j2`.
    pub fn templates_dir(&self) -> PathBuf {
        self.root.join("etc").join("templates")
    }

    /// Ochre's local CA: `ca.crt` and `ca.key`.
    pub fn ca_dir(&self) -> PathBuf {
        self.root.join("certs").join("ca")
    }

    pub fn ca_cert(&self) -> PathBuf {
        self.ca_dir().join("ca.crt")
    }

    pub fn ca_key(&self) -> PathBuf {
        self.ca_dir().join("ca.key")
    }

    pub fn site_certs_dir(&self) -> PathBuf {
        self.root.join("certs").join("sites")
    }

    pub fn site_cert(&self, id: &str) -> PathBuf {
        self.site_certs_dir().join(format!("{id}.crt"))
    }

    pub fn site_key(&self, id: &str) -> PathBuf {
        self.site_certs_dir().join(format!("{id}.key"))
    }

    /// The domains the hosts file should hold, for `ochre-helper`.
    pub fn hosts_wanted(&self) -> PathBuf {
        self.root.join("run").join("hosts.wanted")
    }

    /// The hosts file as it was before the helper last rewrote it.
    pub fn hosts_backup(&self) -> PathBuf {
        self.root.join("run").join("hosts.backup")
    }

    pub fn nginx_conf_dir(&self) -> PathBuf {
        self.root.join("etc").join("nginx")
    }

    pub fn nginx_staging_dir(&self) -> PathBuf {
        self.root.join("etc").join("nginx.staging")
    }

    pub fn nginx_prev_dir(&self) -> PathBuf {
        self.root.join("etc").join("nginx.prev")
    }

    /// Folders the agent creates at start if missing.
    pub fn folders(&self, slots: &[Slot]) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = [
            "bin/php",
            "bin/nginx",
            "etc",
            "etc/projects",
            "data",
            "downloads",
            "logs/nginx",
            "run",
            "temp/nginx",
        ]
        .iter()
        .map(|rel| self.root.join(rel))
        .collect();
        for &slot in slots {
            dirs.push(self.php_conf_d(slot));
            dirs.push(self.root.join("logs").join(slot.php_group()));
            dirs.push(self.php_upload_dir(slot));
            dirs.push(self.php_session_dir(slot));
        }
        dirs
    }
}

/// nginx config wants forward slashes, even on Windows.
pub fn forward_slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot() -> Slot {
        Slot { major: 8, minor: 4 }
    }

    #[test]
    fn a_root_with_spaces_and_punctuation_is_plain() {
        for root in [
            r"C:\Ochre",
            r"D:\ochre dev",
            r"E:\My Tools (x64)\ochre-stack_2",
        ] {
            assert!(root_path_is_plain(Path::new(root)), "{root}");
        }
    }

    #[test]
    fn a_root_with_an_accent_or_other_script_is_refused() {
        for root in [
            r"C:\Ochre été",
            r"C:\Users\Zoë\ochre",
            r"D:\開発\ochre",
            "C:\\a\tb",
        ] {
            assert!(!root_path_is_plain(Path::new(root)), "{root}");
        }
    }

    #[test]
    fn temp_folders_sit_under_the_root() {
        let layout = Layout::new(r"D:\ochre dev");
        assert_eq!(
            forward_slashes(&layout.mysql_temp_dir(slot())),
            "D:/ochre dev/temp/mysql/8.4"
        );
        assert_eq!(
            forward_slashes(&layout.php_upload_dir(slot())),
            "D:/ochre dev/temp/php/8.4/uploads"
        );
        assert_eq!(
            forward_slashes(&layout.php_session_dir(slot())),
            "D:/ochre dev/temp/php/8.4/sessions"
        );
    }

    #[test]
    fn paths_sit_under_the_root() {
        let layout = Layout::new(r"D:\ochre-dev");
        assert_eq!(
            forward_slashes(&layout.state_file()),
            "D:/ochre-dev/run/state.json"
        );
        assert_eq!(
            forward_slashes(&layout.php_ini(slot())),
            "D:/ochre-dev/etc/php/8.4/php.ini"
        );
        assert_eq!(
            forward_slashes(&layout.php_log_file(slot(), 2)),
            "D:/ochre-dev/logs/php84/2.log"
        );
    }

    #[test]
    fn resolve_keeps_absolute_paths() {
        let layout = Layout::new(r"D:\ochre-dev");
        assert_eq!(
            forward_slashes(&layout.resolve(Path::new("bin/php/8.4.27"))),
            "D:/ochre-dev/bin/php/8.4.27"
        );
        assert_eq!(
            layout.resolve(Path::new(r"E:\php")),
            PathBuf::from(r"E:\php")
        );
    }

    #[test]
    fn folders_include_per_slot_dirs() {
        let layout = Layout::new("R");
        let dirs: Vec<String> = layout
            .folders(&[slot()])
            .iter()
            .map(|p| forward_slashes(p))
            .collect();
        assert!(dirs.contains(&"R/etc/php/8.4/conf.d".to_owned()));
        assert!(dirs.contains(&"R/bin/php".to_owned()));
        assert!(dirs.contains(&"R/downloads".to_owned()));
        assert!(dirs.contains(&"R/logs/php84".to_owned()));
        assert!(dirs.contains(&"R/temp/nginx".to_owned()));
        assert!(dirs.contains(&"R/temp/php/8.4/uploads".to_owned()));
        assert!(dirs.contains(&"R/temp/php/8.4/sessions".to_owned()));
    }

    #[test]
    fn forward_slashes_converts_backslashes() {
        assert_eq!(
            forward_slashes(Path::new(r"C:\Users\Jean Paul\x")),
            "C:/Users/Jean Paul/x"
        );
    }
}
