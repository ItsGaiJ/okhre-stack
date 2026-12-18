// SPDX-License-Identifier: GPL-3.0-or-later

//! `.okhre.toml`: what a project needs, committed in its repository. Its
//! `[project]` fills the add form once; its processes and schedules run only
//! while the user has approved them as they are now.

use std::fmt;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table};

use crate::config::{Locator, Step, key, parse_document};
use crate::process::{ProcessDef, Restart, ScheduleDef};
use crate::project::{
    self, Project, ProjectError, RawProcess, RawSchedule, check_domain, clean_relative,
    validate_processes, validate_schedules,
};
use crate::provider::hex;
use crate::slots::Tool;
use crate::version::Slot;

pub const FILE: &str = ".okhre.toml";

/// The services a `.okhre.toml` may ask for.
pub const SERVICES: [Tool; 4] = [Tool::Mysql, Tool::Redis, Tool::Mailpit, Tool::Rustfs];

/// A validated `.okhre.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shared {
    pub preset: Option<String>,
    pub docroot: Option<String>,
    pub php: Option<Slot>,
    pub services: Vec<ServiceNeed>,
    pub domain: Option<String>,
    pub processes: Vec<ProcessDef>,
    pub schedules: Vec<ScheduleDef>,
}

impl Shared {
    pub fn has_commands(&self) -> bool {
        !self.processes.is_empty() || !self.schedules.is_empty()
    }

    /// What `approved` must hold for these commands to run.
    pub fn hash(&self) -> String {
        commands_hash(&self.processes, &self.schedules)
    }
}

/// `mysql:8.4`, or `redis` for any version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceNeed {
    pub tool: Tool,
    pub slot: Option<Slot>,
}

impl fmt::Display for ServiceNeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.slot {
            Some(slot) => write!(f, "{}:{slot}", self.tool),
            None => write!(f, "{}", self.tool),
        }
    }
}

impl ServiceNeed {
    fn parse(text: &str) -> Result<Self, String> {
        let (name, slot) = match text.split_once(':') {
            Some((name, slot)) => (name, Some(slot)),
            None => (text, None),
        };
        let tool = SERVICES
            .into_iter()
            .find(|tool| tool.name() == name.trim())
            .ok_or_else(|| {
                "use mysql, redis, mailpit or rustfs, with :<version> or not".to_owned()
            })?;
        let slot = match slot {
            Some(slot) => Some(
                tool.parse_slot(slot.trim())
                    .map_err(|err| err.to_string())?,
            ),
            None => None,
        };
        Ok(ServiceNeed { tool, slot })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    project: RawShared,
    #[serde(default)]
    process: Vec<RawProcess>,
    #[serde(default)]
    schedule: Vec<RawSchedule>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawShared {
    preset: Option<String>,
    docroot: Option<String>,
    php: Option<String>,
    #[serde(default)]
    services: Vec<String>,
    domain: Option<String>,
}

/// Parses and checks a `.okhre.toml`; errors carry the line and key.
pub fn parse(text: &str) -> Result<Shared, ProjectError> {
    let doc = parse_document(text)?;
    let at = Locator {
        text,
        doc: doc.as_table(),
    };
    let raw: RawFile = toml::from_str(text).map_err(|err| at.serde_error(&err))?;
    let invalid = |path: &[Step], explanation: String| at.invalid(path, explanation);
    let field = |name: &str| [key("project"), key(name)];

    let preset = match raw.project.preset {
        Some(preset) if !project::valid_id(&preset) => {
            return Err(invalid(&field("preset"), format!("no preset named {preset:?}")).into());
        }
        preset => preset,
    };
    let docroot = raw
        .project
        .docroot
        .map(|docroot| clean_relative("docroot", &docroot))
        .transpose()?;
    let php = match raw.project.php {
        Some(text) => Some(
            Tool::Php
                .parse_slot(&text)
                .map_err(|err| invalid(&field("php"), err.to_string()))?,
        ),
        None => None,
    };
    let mut services = Vec::with_capacity(raw.project.services.len());
    for (index, text) in raw.project.services.iter().enumerate() {
        let need = ServiceNeed::parse(text).map_err(|explanation| {
            invalid(
                &[key("project"), key("services"), Step::Index(index)],
                explanation,
            )
        })?;
        if !services.contains(&need) {
            services.push(need);
        }
    }
    let domain = match raw.project.domain {
        Some(text) => Some(check_domain(&text)?.0),
        None => None,
    };
    let processes = validate_processes(
        raw.process.into_iter().map(ProcessDef::from).collect(),
        &invalid,
    )?;
    let schedules = validate_schedules(
        raw.schedule.into_iter().map(ScheduleDef::from).collect(),
        &invalid,
    )?;
    Ok(Shared {
        preset,
        docroot,
        php,
        services,
        domain,
        processes,
        schedules,
    })
}

/// `sha256:<hex>` over what the commands run: each process's `cmd`, `cwd`
/// and `env`, each schedule's `cmd`, in file order. Names, cron lines,
/// `autostart` and `restart` change when they run, not what, and are left
/// out.
pub fn commands_hash(processes: &[ProcessDef], schedules: &[ScheduleDef]) -> String {
    let mut hasher = Sha256::new();
    let mut field = |text: &str| {
        hasher.update((text.len() as u64).to_le_bytes());
        hasher.update(text.as_bytes());
    };
    for def in processes {
        field("process");
        field(&def.cmd);
        field(&def.cwd);
        field(&def.env.len().to_string());
        for (name, value) in &def.env {
            field(name);
            field(value);
        }
    }
    for def in schedules {
        field("schedule");
        field(&def.cmd);
    }
    format!("sha256:{}", hex(&hasher.finalize()))
}

/// The project as it runs: its own processes, then the shared ones it does
/// not replace by name; its own schedules, then the shared ones it does not
/// have already. Its own come first, so `schedule run <n>` numbers stay.
pub fn merged(project: &Project, shared: &Shared) -> Project {
    let mut merged = project.clone();
    for def in &shared.processes {
        if !project
            .processes
            .iter()
            .any(|own| own.name.eq_ignore_ascii_case(&def.name))
        {
            merged.processes.push(def.clone());
        }
    }
    for def in &shared.schedules {
        if !merged.schedules.contains(def) {
            merged.schedules.push(def.clone());
        }
    }
    merged
}

/// The shared processes the project's own replace.
pub fn replaced(project: &Project, shared: &Shared) -> Vec<String> {
    shared
        .processes
        .iter()
        .filter(|def| {
            project
                .processes
                .iter()
                .any(|own| own.name.eq_ignore_ascii_case(&def.name))
        })
        .map(|def| def.name.clone())
        .collect()
}

/// What `okhre init` writes: the preset, docroot, PHP version, `services`,
/// the first domain, and the processes and schedules. Never a path, a port
/// or a process's `env`: the processes in `left_out_env` lose theirs.
pub struct Init {
    pub text: String,
    pub left_out_env: Vec<String>,
}

pub fn init(project: &Project, services: &[ServiceNeed]) -> Init {
    let mut doc = DocumentMut::new();
    doc.decor_mut().set_prefix(
        "# Okhre Stack settings for this project, shared through its repository.\n\
         # `okhre project add` on another computer reads them; the commands below\n\
         # run there only once approved. No paths, ports or secrets here.\n",
    );
    let mut table = Table::new();
    table.insert("preset", toml_edit::value(project.preset.as_str()));
    table.insert("docroot", toml_edit::value(project.docroot.as_str()));
    if let Some(php) = project.php {
        table.insert("php", toml_edit::value(php.to_string()));
    }
    if !services.is_empty() {
        let list: Array = services.iter().map(ToString::to_string).collect();
        table.insert("services", toml_edit::value(list));
    }
    if let Some(domain) = project.domains.first() {
        table.insert("domain", toml_edit::value(domain.as_str()));
    }
    doc.insert("project", Item::Table(table));

    let mut left_out_env = Vec::new();
    if !project.processes.is_empty() {
        let mut tables = ArrayOfTables::new();
        for def in &project.processes {
            let mut table = Table::new();
            table.insert("name", toml_edit::value(def.name.as_str()));
            table.insert("cmd", toml_edit::value(def.cmd.as_str()));
            table.insert("autostart", toml_edit::value(def.autostart));
            if def.restart != Restart::default() {
                table.insert("restart", toml_edit::value(def.restart.code()));
            }
            if !def.cwd.is_empty() {
                table.insert("cwd", toml_edit::value(def.cwd.as_str()));
            }
            if !def.env.is_empty() {
                left_out_env.push(def.name.clone());
            }
            tables.push(table);
        }
        doc.insert("process", Item::ArrayOfTables(tables));
    }
    if !project.schedules.is_empty() {
        let mut tables = ArrayOfTables::new();
        for def in &project.schedules {
            let mut table = Table::new();
            table.insert("cron", toml_edit::value(def.cron.as_str()));
            table.insert("cmd", toml_edit::value(def.cmd.as_str()));
            tables.push(table);
        }
        doc.insert("schedule", Item::ArrayOfTables(tables));
    }
    Init {
        text: doc.to_string(),
        left_out_env,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConfigReason;
    use crate::project::{Checks, Fields, validate};
    use toml_edit::Value;

    const SHOP: &str = r#"[project]
preset   = "laravel"
docroot  = "public"
php      = "8.4"
services = ["mysql:8.4", "redis"]
domain   = "shop.test"

[[process]]
name      = "queue"
cmd       = "php artisan queue:work"
autostart = true

[[schedule]]
cron = "* * * * *"
cmd  = "php artisan schedule:run"
"#;

    fn strings(value: &Value) -> Vec<String> {
        value
            .as_array()
            .map(|array| {
                array
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn slot(text: &str) -> Slot {
        text.parse().unwrap()
    }

    fn project(processes: Vec<ProcessDef>, schedules: Vec<ScheduleDef>) -> Project {
        let checks = Checks {
            is_dir: &|_| true,
            preset_exists: &|_| true,
        };
        let fields = Fields {
            name: None,
            group: None,
            path: "E:/clients/shop".to_owned(),
            preset: "laravel".to_owned(),
            docroot: None,
            php: Some("8.4".to_owned()),
            domains: vec!["shop.test".to_owned(), "www.shop.test".to_owned()],
            tls: true,
            enabled: true,
            local_port: Some(15100),
            proxy_port: None,
            ejected: false,
            processes,
            schedules,
        };
        validate("shop", fields, &checks).unwrap().0
    }

    fn process(name: &str, cmd: &str) -> ProcessDef {
        ProcessDef {
            name: name.to_owned(),
            cmd: cmd.to_owned(),
            autostart: false,
            restart: Restart::default(),
            cwd: String::new(),
            env: Vec::new(),
        }
    }

    fn schedule(cron: &str, cmd: &str) -> ScheduleDef {
        ScheduleDef {
            cron: cron.to_owned(),
            cmd: cmd.to_owned(),
        }
    }

    #[test]
    fn the_spec_example_reads() {
        let shared = parse(SHOP).unwrap();
        assert_eq!(shared.preset.as_deref(), Some("laravel"));
        assert_eq!(shared.docroot.as_deref(), Some("public"));
        assert_eq!(shared.php, Some(slot("8.4")));
        assert_eq!(
            shared.services,
            [
                ServiceNeed {
                    tool: Tool::Mysql,
                    slot: Some(slot("8.4"))
                },
                ServiceNeed {
                    tool: Tool::Redis,
                    slot: None
                }
            ]
        );
        assert_eq!(shared.services[0].to_string(), "mysql:8.4");
        assert_eq!(shared.domain.as_deref(), Some("shop.test"));
        assert_eq!(shared.processes.len(), 1);
        assert!(shared.processes[0].autostart);
        assert_eq!(shared.schedules[0].cmd, "php artisan schedule:run");
        assert!(shared.has_commands());
        assert!(parse("").unwrap() == Shared::default());
    }

    #[test]
    fn errors_say_where() {
        let err = parse("[project]\nphp = \"8\"\n").unwrap_err();
        let ProjectError::Config(err) = err else {
            panic!("{err:?}")
        };
        assert_eq!(err.reason, ConfigReason::InvalidValue);
        assert_eq!(err.key.as_deref(), Some("project.php"));
        assert_eq!(err.line, Some(2));

        let err = parse("[project]\nservices = [\"redis\", \"postgres\"]\n").unwrap_err();
        let ProjectError::Config(err) = err else {
            panic!("{err:?}")
        };
        assert_eq!(err.key.as_deref(), Some("project.services[2]"));

        let ProjectError::Config(err) = parse("[project]\nport = 80\n").unwrap_err() else {
            panic!()
        };
        assert_eq!(err.reason, ConfigReason::UnknownKey);

        let ProjectError::Config(err) =
            parse("[[process]]\nname = \"a b\"\ncmd = \"x\"\n").unwrap_err()
        else {
            panic!()
        };
        assert_eq!(err.key.as_deref(), Some("process[1].name"));
        assert!(matches!(
            parse("[project]\ndocroot = \"../up\"\n"),
            Err(ProjectError::PathNotAllowed { .. })
        ));
        assert!(matches!(
            parse("[project]\ndomain = \"localhost\"\n"),
            Err(ProjectError::DomainInvalid { .. })
        ));
        assert!(parse("[[schedule]]\ncron = \"@daily\"\ncmd = \"x\"\n").is_err());
    }

    #[test]
    fn the_hash_follows_what_runs() {
        let shared = parse(SHOP).unwrap();
        let hash = shared.hash();
        assert!(
            hash.starts_with("sha256:") && hash.len() == 7 + 64,
            "{hash}"
        );
        let same = |text: &str| parse(text).unwrap().hash() == hash;
        // When and how it runs: the same commands.
        assert!(same(&SHOP.replace("* * * * *", "*/5 * * * *")));
        assert!(same(&SHOP.replace("autostart = true", "autostart = false")));
        assert!(same(&SHOP.replace("\"queue\"", "\"worker\"")));
        assert!(same(&SHOP.replace("php      = \"8.4\"", "php = \"8.5\"")));
        // What runs: new commands.
        assert!(!same(&SHOP.replace("queue:work", "queue:work --tries=3")));
        assert!(!same(
            &SHOP.replace("autostart = true", "autostart = true\ncwd = \"app\"")
        ));
        assert!(!same(&SHOP.replace(
            "autostart = true",
            "autostart = true\nenv = { APP_ENV = \"local\" }"
        )));
        assert!(!same(&SHOP.replace("schedule:run", "schedule:work")));
        assert!(!same(&format!(
            "{SHOP}\n[[schedule]]\ncron = \"0 3 * * *\"\ncmd = \"x\"\n"
        )));
        // A field moved from one command to the next is not the same.
        let a = commands_hash(&[process("a", "ab"), process("b", "c")], &[]);
        let b = commands_hash(&[process("a", "a"), process("b", "bc")], &[]);
        assert_ne!(a, b);
    }

    #[test]
    fn the_project_s_own_commands_win() {
        let shared = Shared {
            processes: vec![
                process("queue", "shared queue"),
                process("vite", "npm run dev"),
            ],
            schedules: vec![
                schedule("* * * * *", "php artisan schedule:run"),
                schedule("0 3 * * *", "backup"),
            ],
            ..Shared::default()
        };
        let own = project(
            vec![process("Queue", "my queue"), process("mail", "mailer")],
            vec![schedule("* * * * *", "php artisan schedule:run")],
        );
        let merged = merged(&own, &shared);
        let names: Vec<&str> = merged.processes.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Queue", "mail", "vite"]);
        assert_eq!(merged.processes[0].cmd, "my queue");
        // The same line in both runs once; the project's own come first.
        assert_eq!(merged.schedules.len(), 2);
        assert_eq!(merged.schedules[1].cmd, "backup");
        assert_eq!(replaced(&own, &shared), ["queue"]);
    }

    #[test]
    fn init_writes_what_recreates_the_project() {
        let mut worker = process("queue", "php artisan queue:work");
        worker.autostart = true;
        worker.cwd = "app".to_owned();
        worker.env = vec![("APP_KEY".to_owned(), "base64:s3cr3t".to_owned())];
        let mut vite = process("vite", "npm run dev");
        vite.restart = Restart::Never;
        let own = project(
            vec![worker, vite],
            vec![schedule("* * * * *", "php artisan schedule:run")],
        );
        let services = [ServiceNeed {
            tool: Tool::Mysql,
            slot: Some(slot("8.4")),
        }];
        let init = init(&own, &services);
        assert!(!init.text.contains("s3cr3t") && !init.text.contains("APP_KEY"));
        assert!(!init.text.contains("E:/") && !init.text.contains("15100"));
        assert_eq!(init.left_out_env, ["queue"]);
        let doc: DocumentMut = init.text.parse().unwrap();
        assert_eq!(
            strings(doc["project"]["services"].as_value().unwrap()),
            ["mysql:8.4"]
        );

        let shared = parse(&init.text).unwrap();
        assert_eq!(shared.preset.as_deref(), Some("laravel"));
        assert_eq!(shared.docroot.as_deref(), Some("public"));
        assert_eq!(shared.php, Some(slot("8.4")));
        assert_eq!(shared.services, services);
        assert_eq!(shared.domain.as_deref(), Some("shop.test"));
        assert_eq!(shared.processes.len(), 2);
        assert_eq!(shared.processes[0].cwd, "app");
        assert!(shared.processes[0].env.is_empty());
        assert_eq!(shared.processes[1].restart, Restart::Never);
        assert_eq!(shared.schedules, own.schedules);
    }

    #[test]
    fn approval_is_its_own_key() {
        let text = "name = \"Shop\" # mine\n\n[[process]]\nname = \"q\"\ncmd = \"x\"\n";
        assert_eq!(project::approved(text), None);
        let text = project::with_approved(text, "sha256:aa").unwrap();
        assert_eq!(project::approved(&text).as_deref(), Some("sha256:aa"));
        assert!(text.contains("# mine"), "{text}");
        // Still a top-level key, before the tables.
        assert!(
            text.find("approved").unwrap() < text.find("[[process]]").unwrap(),
            "{text}"
        );
        let text = project::with_approved(&text, "sha256:bb").unwrap();
        assert_eq!(project::approved(&text).as_deref(), Some("sha256:bb"));
        assert_eq!(text.matches("approved").count(), 1);
    }
}
