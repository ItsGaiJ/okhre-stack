// SPDX-License-Identifier: GPL-3.0-or-later

//! Where things live under the Ochre root folder.

use std::path::{Path, PathBuf};

use crate::version::Slot;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    root: PathBuf,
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

    pub fn agent_log_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn php_etc_dir(&self, slot: Slot) -> PathBuf {
        self.root.join("etc").join("php").join(slot.to_string())
    }

    pub fn php_ini(&self, slot: Slot) -> PathBuf {
        self.php_etc_dir(slot).join("php.ini")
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
        let mut dirs: Vec<PathBuf> = ["bin", "etc", "data", "logs/nginx", "run", "temp/nginx"]
            .iter()
            .map(|rel| self.root.join(rel))
            .collect();
        for &slot in slots {
            dirs.push(self.php_etc_dir(slot));
            dirs.push(self.root.join("logs").join(slot.php_group()));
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
        assert!(dirs.contains(&"R/etc/php/8.4".to_owned()));
        assert!(dirs.contains(&"R/logs/php84".to_owned()));
        assert!(dirs.contains(&"R/temp/nginx".to_owned()));
    }

    #[test]
    fn forward_slashes_converts_backslashes() {
        assert_eq!(
            forward_slashes(Path::new(r"C:\Users\Jean Paul\x")),
            "C:/Users/Jean Paul/x"
        );
    }
}
