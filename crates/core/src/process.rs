// SPDX-License-Identifier: GPL-3.0-or-later

//! A project's processes: `[[process]]` in its file (a queue worker,
//! `npm run dev`), each run by the agent as a service named `<project>/<name>`,
//! and its schedules: `[[schedule]]`, a cron line and a command.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::layout::Layout;
use crate::lifecycle::Input;
use crate::project::Project;
use crate::service::{Health, ServiceKind, ServiceSpec};
use crate::slots::{SlotKey, Slots, Tool};

/// What a process's exit leads to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Restart {
    /// Restarted after any exit; after a non-zero one, with a pause.
    Always,
    /// Restarted with a pause after a non-zero exit; stopped after 0.
    #[default]
    OnFailure,
    /// Stopped after any exit.
    Never,
}

impl Restart {
    pub fn code(self) -> &'static str {
        match self {
            Restart::Always => "always",
            Restart::OnFailure => "on-failure",
            Restart::Never => "never",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessDef {
    pub name: String,
    pub cmd: String,
    /// Starts and stops with the project.
    pub autostart: bool,
    pub restart: Restart,
    /// Relative to the project folder, forward slashes; "" is the folder.
    pub cwd: String,
    /// Added to the agent's environment, in name order.
    pub env: Vec<(String, String)>,
}

/// `[[schedule]]`: `cmd` runs when the local time matches `cron`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleDef {
    pub cron: String,
    pub cmd: String,
}

/// The name of a project's schedule log, as if it were a process: no
/// process may have it.
pub const SCHEDULE: &str = "schedule";

impl ScheduleDef {
    /// A run: a process that is not restarted, with the processes' environment.
    pub fn as_process(&self) -> ProcessDef {
        ProcessDef {
            name: SCHEDULE.to_owned(),
            cmd: self.cmd.clone(),
            autostart: false,
            restart: Restart::Never,
            cwd: String::new(),
            env: Vec::new(),
        }
    }
}

/// Letters, digits, `-` and `_`, 1 to 64 characters.
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `shop/queue`.
pub fn service_name(project: &str, process: &str) -> String {
    format!("{project}/{process}")
}

/// The project of a process's service name.
pub fn project_of(service: &str) -> Option<&str> {
    service.split_once('/').map(|(project, _)| project)
}

/// What the lifecycle is told when a running process exits with `code`
/// (None: it ended without one).
pub fn exit_input(restart: Restart, code: Option<i32>) -> Input {
    match (restart, code == Some(0)) {
        (Restart::Never, _) | (Restart::OnFailure, true) => Input::Finished,
        (Restart::Always, true) => Input::Rerun,
        (Restart::Always | Restart::OnFailure, false) => Input::Exited,
    }
}

/// The service that runs `def` in `shell`. `bin/shim` goes first on `PATH`
/// (the agent's own `path`), so `php` and `composer` follow the project,
/// then the project's PHP version folder (`php-cgi`, `phpize`), with
/// Okhre's php.ini.
pub fn process_spec(
    layout: &Layout,
    slots: &Slots,
    project: &Project,
    def: &ProcessDef,
    shell: &Path,
    path: Option<&str>,
) -> ServiceSpec {
    let mut first = vec![layout.shim_dir().to_string_lossy().into_owned()];
    let mut env = Vec::new();
    if let Some(slot) = project.php
        && let Some(folder) = slots.active_folder(SlotKey {
            tool: Tool::Php,
            slot,
        })
    {
        let php_dir = layout.bin_dir(Tool::Php).join(folder);
        first.push(php_dir.to_string_lossy().into_owned());
        env.push((
            "PHPRC".to_owned(),
            layout.php_etc_dir(slot).to_string_lossy().into_owned(),
        ));
        env.push((
            "PHP_INI_SCAN_DIR".to_owned(),
            layout.php_conf_d(slot).to_string_lossy().into_owned(),
        ));
    }
    let mut entries = first.join(";");
    if let Some(path) = path.filter(|path| !path.is_empty()) {
        entries = format!("{entries};{path}");
    }
    env.insert(0, ("PATH".to_owned(), entries));
    env.extend(def.env.iter().cloned());
    let folder = if def.cwd.is_empty() {
        project.path.clone()
    } else {
        format!("{}/{}", project.path.trim_end_matches('/'), def.cwd)
    };
    ServiceSpec {
        name: service_name(&project.id, &def.name),
        group: None,
        kind: ServiceKind::Process,
        exe: shell.to_path_buf(),
        args: vec![def.cmd.clone()],
        env,
        cwd: PathBuf::from(folder.replace('/', "\\")),
        port: 0,
        log_file: layout.process_log(&project.id, &def.name),
        followed_logs: Vec::new(),
        health: Health::Alive,
        held_ports: Vec::new(),
        ready_timeout: None,
        init: None,
        restart: Some(def.restart),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slots::Patch;
    use crate::version::{Slot, Version};

    #[test]
    fn names_are_letters_digits_dashes_and_underscores() {
        assert!(valid_name("queue"));
        assert!(valid_name("Vite_dev-2"));
        assert!(!valid_name(""));
        assert!(!valid_name("npm run"));
        assert!(!valid_name("a/b"));
        assert!(!valid_name(&"q".repeat(65)));
        assert_eq!(project_of(&service_name("shop", "queue")), Some("shop"));
        assert_eq!(project_of("php84-1"), None);
    }

    #[test]
    fn exits_follow_the_restart_policy() {
        use Input::*;
        let cases = [
            (Restart::Never, Some(0), Finished),
            (Restart::Never, Some(1), Finished),
            (Restart::OnFailure, Some(0), Finished),
            (Restart::OnFailure, Some(1), Exited),
            (Restart::OnFailure, None, Exited),
            (Restart::Always, Some(0), Rerun),
            (Restart::Always, Some(-1), Exited),
        ];
        for (restart, code, input) in cases {
            assert_eq!(exit_input(restart, code), input, "{restart:?} {code:?}");
        }
    }

    #[test]
    fn a_process_runs_in_its_folder_with_the_projects_php_first() {
        let layout = Layout::new(r"D:\okhre");
        let slot = Slot { major: 8, minor: 4 };
        let mut slots = Slots::default();
        let version: Version = "8.4.14".parse().unwrap();
        slots
            .register(Tool::Php, version, Patch::manual("8.4.14", version))
            .unwrap();
        let project = Project {
            id: "shop".to_owned(),
            name: "Shop".to_owned(),
            group: None,
            path: "E:/clients/my shop".to_owned(),
            preset: "laravel".to_owned(),
            docroot: "public".to_owned(),
            php: Some(slot),
            domains: Vec::new(),
            tls: true,
            enabled: true,
            local_port: None,
            proxy_port: None,
            ejected: false,
            processes: Vec::new(),
            schedules: Vec::new(),
        };
        let def = ProcessDef {
            name: "vite".to_owned(),
            cmd: "npm run dev".to_owned(),
            autostart: true,
            restart: Restart::Always,
            cwd: "frontend".to_owned(),
            env: vec![("NODE_ENV".to_owned(), "development".to_owned())],
        };
        let shell = Path::new(r"C:\Windows\System32\cmd.exe");
        let spec = process_spec(&layout, &slots, &project, &def, shell, Some(r"C:\bin"));
        assert_eq!(spec.name, "shop/vite");
        assert_eq!(spec.kind, ServiceKind::Process);
        assert_eq!(spec.args, ["npm run dev"]);
        assert_eq!(spec.cwd, PathBuf::from(r"E:\clients\my shop\frontend"));
        assert_eq!(
            spec.log_file,
            PathBuf::from(r"D:\okhre\logs\projects\shop\vite.log")
        );
        assert_eq!(spec.restart, Some(Restart::Always));
        let env: Vec<&str> = spec.env.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(env, ["PATH", "PHPRC", "PHP_INI_SCAN_DIR", "NODE_ENV"]);
        assert_eq!(
            spec.env[0].1,
            r"D:\okhre\bin\shim;D:\okhre\bin\php\8.4.14;C:\bin"
        );

        let mut static_site = project.clone();
        static_site.php = None;
        let spec = process_spec(&layout, &slots, &static_site, &def, shell, None);
        assert_eq!(
            spec.env[0],
            ("PATH".to_owned(), r"D:\okhre\bin\shim".to_owned())
        );
        assert_eq!(spec.env[1..], def.env);
    }
}
