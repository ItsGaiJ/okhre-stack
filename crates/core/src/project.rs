// SPDX-License-Identifier: GPL-3.0-or-later

//! Projects: one file each, `etc/projects/<id>.toml`. Every value that reaches
//! the nginx config is checked here first.

use std::collections::BTreeMap;

use serde::Deserialize;
use toml_edit::{ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value};

use crate::config::{ConfigError, Locator, Step, key, parse_document};
use crate::cron::Cron;
use crate::ports::{self, DYNAMIC_RANGE_START};
use crate::process::{self, ProcessDef, Restart, ScheduleDef};
use crate::version::Slot;

pub const BUILT_IN_PRESETS: [&str; 7] = [
    "laravel",
    "symfony",
    "wordpress",
    "php",
    "static",
    "proxy",
    "custom",
];

/// `local_port` range; the same last four digits in 25xxx-45xxx are the fallback.
pub const LOCAL_PORT_FIRST: u16 = 15100;
pub const LOCAL_PORT_LAST: u16 = 15299;

/// Characters nginx would read as syntax inside a quoted path.
const PATH_FORBIDDEN: [char; 7] = ['$', ';', '{', '}', '"', '\'', '#'];

/// Top-level domains that are never public, so they get no warning.
const PRIVATE_TLDS: [&str; 5] = ["test", "localhost", "internal", "example", "invalid"];

const ID_RULE: &str = "use 1-64 characters a-z, 0-9 and '-', starting with a letter or digit";
const PROCESS_NAME_RULE: &str = "use 1-64 letters, digits, '-' and '_'";

/// A validated project. Paths use forward slashes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// The file name without `.toml`.
    pub id: String,
    pub name: String,
    /// As written in the file; see [`Project::group_name`].
    pub group: Option<String>,
    /// Absolute, an existing folder, no trailing slash (except `X:/`).
    pub path: String,
    pub preset: String,
    /// Relative to `path`; "" is `path` itself.
    pub docroot: String,
    pub php: Option<Slot>,
    pub domains: Vec<String>,
    pub tls: bool,
    pub enabled: bool,
    /// None until the agent assigns one.
    pub local_port: Option<u16>,
    pub proxy_port: Option<u16>,
    /// `nginx = "ejected"`: `etc/projects/<id>.nginx.conf` is used as is.
    pub ejected: bool,
    /// `[[process]]`, in file order.
    pub processes: Vec<ProcessDef>,
    /// `[[schedule]]`, in file order: what `schedule run` numbers from 1.
    pub schedules: Vec<ScheduleDef>,
}

impl Project {
    /// The group the GUI files the project under: its own, else the parent folder's name.
    pub fn group_name(&self) -> String {
        if let Some(group) = &self.group {
            return group.clone();
        }
        let trimmed = self.path.trim_end_matches('/');
        match trimmed.rsplit_once('/') {
            Some((parent, _)) => parent.rsplit('/').next().unwrap_or(parent).to_owned(),
            None => String::new(),
        }
    }

    /// The folder nginx serves, absolute.
    pub fn docroot_path(&self) -> String {
        if self.docroot.is_empty() {
            self.path.clone()
        } else {
            format!("{}/{}", self.path.trim_end_matches('/'), self.docroot)
        }
    }

    /// Where the project answers: its local port first (no hosts entry
    /// needed), then each domain on nginx's HTTP port.
    /// Its addresses: localhost first, then each domain, over HTTPS when
    /// the project uses TLS and nginx listens on `https_port`.
    pub fn urls(&self, http_port: u16, https_port: Option<u16>) -> Vec<String> {
        let mut urls = Vec::new();
        if let Some(port) = self.local_port {
            urls.push(format!("http://localhost:{port}"));
        }
        let (scheme, port, default) = match https_port {
            Some(port) if self.tls => ("https", port, 443),
            _ => ("http", http_port, 80),
        };
        for domain in &self.domains {
            if port == default {
                urls.push(format!("{scheme}://{domain}"));
            } else {
                urls.push(format!("{scheme}://{domain}:{port}"));
            }
        }
        urls
    }
}

/// A project's fields before validation: read from its file or sent by a client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fields {
    pub name: Option<String>,
    pub group: Option<String>,
    pub path: String,
    pub preset: String,
    /// None: the preset's default.
    pub docroot: Option<String>,
    pub php: Option<String>,
    pub domains: Vec<String>,
    pub tls: bool,
    pub enabled: bool,
    pub local_port: Option<u16>,
    pub proxy_port: Option<u16>,
    pub ejected: bool,
    pub processes: Vec<ProcessDef>,
    pub schedules: Vec<ScheduleDef>,
}

impl From<&Project> for Fields {
    fn from(project: &Project) -> Self {
        Fields {
            name: Some(project.name.clone()),
            group: project.group.clone(),
            path: project.path.clone(),
            preset: project.preset.clone(),
            docroot: Some(project.docroot.clone()),
            php: project.php.map(|slot| slot.to_string()),
            domains: project.domains.clone(),
            tls: project.tls,
            enabled: project.enabled,
            local_port: project.local_port,
            proxy_port: project.proxy_port,
            ejected: project.ejected,
            processes: project.processes.clone(),
            schedules: project.schedules.clone(),
        }
    }
}

/// Why a path was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathReason {
    /// `$ ; { } " ' #` or a control character.
    Characters,
    /// `path` must start with a drive letter.
    NotAbsolute,
    /// `.` or `..` in `path`.
    DotSegment,
    NotFound,
    /// `docroot` is absolute or climbs out with `..`.
    OutsidePath,
}

impl PathReason {
    pub fn code(self) -> &'static str {
        match self {
            PathReason::Characters => "characters",
            PathReason::NotAbsolute => "not_absolute",
            PathReason::DotSegment => "dot_segment",
            PathReason::NotFound => "not_found",
            PathReason::OutsidePath => "outside_path",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProjectError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("{field} {value:?} is not allowed: {}", reason.code())]
    PathNotAllowed {
        field: &'static str,
        value: String,
        reason: PathReason,
    },
    #[error("{domain:?} is not a domain Okhre can serve")]
    DomainInvalid { domain: String },
    #[error("{domain} is already used by project {project}")]
    DomainInUse { domain: String, project: String },
    #[error("process {name} has no command")]
    ProcessCmdEmpty { name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainWarningKind {
    /// `.dev` and `.app`: browsers preload HSTS for the whole TLD.
    ForcesHttps,
    /// `.local` is resolved by multicast DNS before the hosts file.
    Mdns,
    /// Any TLD that may exist on the internet.
    MayBePublic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainWarning {
    pub kind: DomainWarningKind,
    pub domain: String,
}

/// What validation asks of the machine.
pub struct Checks<'a> {
    /// Whether an absolute forward-slash path is an existing folder.
    pub is_dir: &'a dyn Fn(&str) -> bool,
    /// Whether a preset exists, built in or in `etc/templates`.
    pub preset_exists: &'a dyn Fn(&str) -> bool,
}

pub type Validated = (Project, Vec<DomainWarning>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProject {
    name: Option<String>,
    group: Option<String>,
    path: String,
    preset: String,
    docroot: Option<String>,
    php: Option<String>,
    #[serde(default)]
    domains: Vec<String>,
    #[serde(default = "yes")]
    tls: bool,
    #[serde(default = "yes")]
    enabled: bool,
    local_port: Option<u16>,
    proxy_port: Option<u16>,
    nginx: Option<String>,
    /// Read by [`approved`]; only `project.approve` writes it.
    #[serde(rename = "approved")]
    _approved: Option<String>,
    #[serde(default)]
    process: Vec<RawProcess>,
    #[serde(default)]
    schedule: Vec<RawSchedule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawSchedule {
    cron: String,
    cmd: String,
}

impl From<RawSchedule> for ScheduleDef {
    fn from(raw: RawSchedule) -> Self {
        ScheduleDef {
            cron: raw.cron,
            cmd: raw.cmd,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawProcess {
    name: String,
    cmd: String,
    #[serde(default)]
    autostart: bool,
    #[serde(default)]
    restart: Restart,
    cwd: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

impl From<RawProcess> for ProcessDef {
    fn from(raw: RawProcess) -> Self {
        ProcessDef {
            name: raw.name,
            cmd: raw.cmd,
            autostart: raw.autostart,
            restart: raw.restart,
            cwd: raw.cwd.unwrap_or_default(),
            env: raw.env.into_iter().collect(),
        }
    }
}

fn yes() -> bool {
    true
}

/// Parses and validates `etc/projects/<id>.toml`.
pub fn parse(id: &str, text: &str, checks: &Checks<'_>) -> Result<Validated, ProjectError> {
    let doc = parse_document(text)?;
    let at = Locator {
        text,
        doc: doc.as_table(),
    };
    let raw: RawProject = toml::from_str(text).map_err(|err| at.serde_error(&err))?;
    let ejected = match raw.nginx.as_deref() {
        None => false,
        Some("ejected") => true,
        Some(_) => {
            return Err(at
                .invalid(&[key("nginx")], "the only value is \"ejected\"")
                .into());
        }
    };
    let fields = Fields {
        name: raw.name,
        group: raw.group,
        path: raw.path,
        preset: raw.preset,
        docroot: raw.docroot,
        php: raw.php,
        domains: raw.domains,
        tls: raw.tls,
        enabled: raw.enabled,
        local_port: raw.local_port,
        proxy_port: raw.proxy_port,
        ejected,
        processes: raw.process.into_iter().map(ProcessDef::from).collect(),
        schedules: raw.schedule.into_iter().map(ScheduleDef::from).collect(),
    };
    validate_with(id, fields, checks, &|path, explanation| {
        at.invalid(path, explanation)
    })
}

/// Validates fields a client sent.
pub fn validate(id: &str, fields: Fields, checks: &Checks<'_>) -> Result<Validated, ProjectError> {
    validate_with(id, fields, checks, &|path, explanation| {
        ConfigError::invalid_at(path, explanation)
    })
}

pub(crate) type Invalid<'a> = dyn Fn(&[Step], String) -> ConfigError + 'a;

fn validate_with(
    id: &str,
    fields: Fields,
    checks: &Checks<'_>,
    invalid: &Invalid<'_>,
) -> Result<Validated, ProjectError> {
    let refuse = |name: &str, explanation: String| -> ProjectError {
        invalid(&[key(name)], explanation).into()
    };
    if !valid_id(id) {
        return Err(refuse("id", ID_RULE.to_owned()));
    }
    let path = clean_path(&fields.path)?;
    if !(checks.is_dir)(&path) {
        return Err(ProjectError::PathNotAllowed {
            field: "path",
            value: path,
            reason: PathReason::NotFound,
        });
    }
    let preset = fields.preset;
    if !valid_id(&preset) || !(checks.preset_exists)(&preset) {
        return Err(refuse("preset", format!("no preset named {preset:?}")));
    }
    let docroot = match fields.docroot {
        Some(docroot) => clean_relative("docroot", &docroot)?,
        None => default_docroot(&preset).to_owned(),
    };

    let php = match fields.php {
        None => None,
        Some(text) => {
            let slot: Slot = text
                .parse()
                .map_err(|err| refuse("php", format!("{err}")))?;
            ports::php_pool_port(slot, 1).map_err(|err| refuse("php", format!("{err}")))?;
            Some(slot)
        }
    };
    match (php_need(&preset), php) {
        (PhpNeed::Required, None) => {
            return Err(refuse(
                "php",
                format!("the {preset} preset needs a PHP version"),
            ));
        }
        (PhpNeed::Forbidden, Some(_)) => {
            return Err(refuse("php", format!("the {preset} preset runs no PHP")));
        }
        _ => {}
    }
    if preset == "proxy" && fields.proxy_port.is_none() {
        return Err(refuse(
            "proxy_port",
            "the proxy preset needs the port to forward to".to_owned(),
        ));
    }
    if fields.proxy_port == Some(0) {
        return Err(refuse("proxy_port", "0 is not a port".to_owned()));
    }
    if let Some(port) = fields.local_port
        && !valid_local_port(port)
    {
        return Err(refuse(
            "local_port",
            format!("{port} is not allowed: use {LOCAL_PORT_FIRST}-{LOCAL_PORT_LAST}"),
        ));
    }

    let mut domains: Vec<String> = Vec::with_capacity(fields.domains.len());
    let mut warnings = Vec::new();
    for raw in &fields.domains {
        let (domain, warning) = check_domain(raw)?;
        if domains.contains(&domain) {
            continue;
        }
        if let Some(kind) = warning {
            warnings.push(DomainWarning {
                kind,
                domain: domain.clone(),
            });
        }
        domains.push(domain);
    }
    let processes = validate_processes(fields.processes, invalid)?;
    let schedules = validate_schedules(fields.schedules, invalid)?;

    let project = Project {
        id: id.to_owned(),
        name: fields.name.unwrap_or_else(|| id.to_owned()),
        group: fields.group,
        path,
        preset,
        docroot,
        php,
        domains,
        tls: fields.tls,
        enabled: fields.enabled,
        local_port: fields.local_port,
        proxy_port: fields.proxy_port,
        ejected: fields.ejected,
        processes,
        schedules,
    };
    Ok((project, warnings))
}

pub(crate) fn validate_processes(
    defs: Vec<ProcessDef>,
    invalid: &Invalid<'_>,
) -> Result<Vec<ProcessDef>, ProjectError> {
    let mut processes: Vec<ProcessDef> = Vec::with_capacity(defs.len());
    for (index, def) in defs.into_iter().enumerate() {
        let at = |name: &str| [key("process"), Step::Index(index), key(name)];
        if !process::valid_name(&def.name) {
            return Err(invalid(&at("name"), PROCESS_NAME_RULE.to_owned()).into());
        }
        if def.name.eq_ignore_ascii_case(process::SCHEDULE) {
            return Err(invalid(
                &at("name"),
                format!("{} is the name of the schedule log", process::SCHEDULE),
            )
            .into());
        }
        // Their log files are named after them, and Windows ignores case.
        if processes
            .iter()
            .any(|other| other.name.eq_ignore_ascii_case(&def.name))
        {
            return Err(invalid(
                &at("name"),
                format!("another process is named {}", def.name),
            )
            .into());
        }
        let cmd = def.cmd.trim();
        if cmd.is_empty() {
            return Err(ProjectError::ProcessCmdEmpty { name: def.name });
        }
        if cmd.chars().any(char::is_control) {
            return Err(invalid(&at("cmd"), "the command is one line".to_owned()).into());
        }
        let cwd = clean_relative("cwd", &def.cwd)?;
        for (name, value) in &def.env {
            if name.is_empty() || name.contains('=') || name.contains('\0') || value.contains('\0')
            {
                return Err(invalid(
                    &[key("process"), Step::Index(index), key("env"), key(name)],
                    "not an environment variable".to_owned(),
                )
                .into());
            }
        }
        processes.push(ProcessDef {
            cmd: cmd.to_owned(),
            cwd,
            ..def
        });
    }
    Ok(processes)
}

pub(crate) fn validate_schedules(
    defs: Vec<ScheduleDef>,
    invalid: &Invalid<'_>,
) -> Result<Vec<ScheduleDef>, ProjectError> {
    let mut schedules = Vec::with_capacity(defs.len());
    for (index, def) in defs.into_iter().enumerate() {
        let at = |name: &str| [key("schedule"), Step::Index(index), key(name)];
        if let Err(err) = Cron::parse(&def.cron) {
            return Err(invalid(&at("cron"), err.to_string()).into());
        }
        let cmd = def.cmd.trim();
        if cmd.is_empty() {
            return Err(invalid(&at("cmd"), "the command is empty".to_owned()).into());
        }
        if cmd.chars().any(char::is_control) {
            return Err(invalid(&at("cmd"), "the command is one line".to_owned()).into());
        }
        schedules.push(ScheduleDef {
            cron: def.cron.split_whitespace().collect::<Vec<_>>().join(" "),
            cmd: cmd.to_owned(),
        });
    }
    Ok(schedules)
}

/// Refuses a domain or a local port that another project already has.
pub fn check_conflicts(project: &Project, others: &[Project]) -> Result<(), ProjectError> {
    for other in others.iter().filter(|other| other.id != project.id) {
        if let Some(domain) = project
            .domains
            .iter()
            .find(|domain| other.domains.contains(domain))
        {
            return Err(ProjectError::DomainInUse {
                domain: domain.clone(),
                project: other.id.clone(),
            });
        }
        if project.local_port.is_some() && project.local_port == other.local_port {
            return Err(ConfigError::invalid_at(
                &[key("local_port")],
                format!("already used by project {}", other.id),
            )
            .into());
        }
    }
    Ok(())
}

/// The other projects serving the same folder; Windows paths ignore case.
pub fn sharing_folder<'a>(project: &Project, others: &'a [Project]) -> Vec<&'a str> {
    others
        .iter()
        .filter(|other| other.id != project.id && other.path.eq_ignore_ascii_case(&project.path))
        .map(|other| other.id.as_str())
        .collect()
}

/// Phase 0's site name rule.
pub fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0] != b'-'
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

pub fn valid_local_port(port: u16) -> bool {
    let band = port / 10000;
    let within = port % 10000;
    (1..=4).contains(&band)
        && (LOCAL_PORT_FIRST % 10000..=LOCAL_PORT_LAST % 10000).contains(&within)
        && port < DYNAMIC_RANGE_START
}

/// Local ports in the order they are given out: 151xx-152xx, then the same
/// ports in each higher band.
pub fn local_port_candidates() -> Vec<u16> {
    (0..4u16)
        .flat_map(|band| (LOCAL_PORT_FIRST..=LOCAL_PORT_LAST).map(move |port| port + band * 10000))
        .filter(|port| *port < DYNAMIC_RANGE_START)
        .collect()
}

/// The first candidate no project holds and `is_free` accepts.
pub fn free_local_port(taken: &[u16], is_free: &dyn Fn(u16) -> bool) -> Option<u16> {
    local_port_candidates()
        .into_iter()
        .find(|port| !taken.contains(port) && is_free(*port))
}

pub fn default_docroot(preset: &str) -> &'static str {
    match preset {
        "laravel" | "symfony" => "public",
        _ => "",
    }
}

enum PhpNeed {
    Required,
    Forbidden,
    Optional,
}

/// False for the presets that never run PHP (`static`, `proxy`).
pub fn php_allowed(preset: &str) -> bool {
    !matches!(php_need(preset), PhpNeed::Forbidden)
}

fn php_need(preset: &str) -> PhpNeed {
    match preset {
        "laravel" | "symfony" | "wordpress" | "php" => PhpNeed::Required,
        "static" | "proxy" => PhpNeed::Forbidden,
        _ => PhpNeed::Optional,
    }
}

fn forbidden_char(c: char) -> bool {
    c.is_control() || PATH_FORBIDDEN.contains(&c)
}

/// `path`: absolute, forward slashes, drive letter upper case, no empty, `.`
/// or `..` segment, no trailing slash.
fn clean_path(raw: &str) -> Result<String, ProjectError> {
    let value = raw.replace('\\', "/");
    let refuse = |reason| ProjectError::PathNotAllowed {
        field: "path",
        value: value.clone(),
        reason,
    };
    if value.chars().any(forbidden_char) {
        return Err(refuse(PathReason::Characters));
    }
    let bytes = value.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'/' {
        return Err(refuse(PathReason::NotAbsolute));
    }
    let drive = char::from(bytes[0].to_ascii_uppercase());
    let mut clean = format!("{drive}:");
    for segment in value[3..].split('/').filter(|s| !s.is_empty()) {
        if segment == "." || segment == ".." {
            return Err(refuse(PathReason::DotSegment));
        }
        clean.push('/');
        clean.push_str(segment);
    }
    if clean.len() == 2 {
        clean.push('/');
    }
    Ok(clean)
}

/// `docroot` and a process's `cwd`: relative, forward slashes, no `..`; ""
/// is the project folder.
pub(crate) fn clean_relative(field: &'static str, raw: &str) -> Result<String, ProjectError> {
    let value = raw.replace('\\', "/");
    let refuse = |reason| ProjectError::PathNotAllowed {
        field,
        value: value.clone(),
        reason,
    };
    if value.chars().any(forbidden_char) {
        return Err(refuse(PathReason::Characters));
    }
    if value.starts_with('/') || value.contains(':') {
        return Err(refuse(PathReason::OutsidePath));
    }
    let mut segments = Vec::new();
    for segment in value.split('/').filter(|s| !s.is_empty() && *s != ".") {
        if segment == ".." {
            return Err(refuse(PathReason::OutsidePath));
        }
        segments.push(segment);
    }
    Ok(segments.join("/"))
}

/// The domain rule, also the hosts helper's: lower-cased, labels of 1-63
/// characters `a-z 0-9 -` not starting or ending with `-`, at least two
/// labels, at most 253 characters; `localhost` and IP addresses refused.
pub fn check_domain(raw: &str) -> Result<(String, Option<DomainWarningKind>), ProjectError> {
    let domain = raw.to_ascii_lowercase();
    let invalid = || ProjectError::DomainInvalid {
        domain: raw.to_owned(),
    };
    if domain.len() > 253 || domain == "localhost" {
        return Err(invalid());
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return Err(invalid());
    }
    for label in &labels {
        let ok = (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !ok {
            return Err(invalid());
        }
    }
    let tld = labels[labels.len() - 1];
    // No TLD is all digits, so this also refuses IPv4 addresses.
    if tld.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    let warning = match tld {
        "dev" | "app" => Some(DomainWarningKind::ForcesHttps),
        "local" => Some(DomainWarningKind::Mdns),
        tld if PRIVATE_TLDS.contains(&tld) => None,
        _ => Some(DomainWarningKind::MayBePublic),
    };
    Ok((domain, warning))
}

/// The `approved` key of a project file: the hash of the `.okhre.toml`
/// commands the user approved.
pub fn approved(text: &str) -> Option<String> {
    let doc = text.parse::<DocumentMut>().ok()?;
    doc.get("approved")?.as_str().map(str::to_owned)
}

/// The file text with `approved` set; the rest stays as written.
pub fn with_approved(text: &str, hash: &str) -> Result<String, ConfigError> {
    let mut doc: DocumentMut = text.parse().map_err(|err: toml_edit::TomlError| {
        ConfigError::new(crate::config::ConfigReason::Syntax, err.to_string())
    })?;
    match doc.get_mut("approved").and_then(Item::as_value_mut) {
        Some(current) => {
            let decor = current.decor().clone();
            *current = Value::from(hash);
            *current.decor_mut() = decor;
        }
        None => {
            doc.insert("approved", toml_edit::value(hash));
        }
    }
    Ok(doc.to_string())
}

/// The file text for `project`. With the file as it is and the project it
/// gave, only the keys whose value changed are rewritten, so the user's
/// comments, order and omitted defaults stay.
pub fn write(existing: Option<(&str, &Project)>, project: &Project) -> String {
    let (mut doc, before) = match existing
        .and_then(|(text, before)| text.parse::<DocumentMut>().ok().map(|doc| (doc, before)))
    {
        Some((doc, before)) => (doc, Some(before)),
        None => (DocumentMut::new(), None),
    };
    let entries = |p: &Project| -> Vec<(&'static str, Option<Value>)> {
        vec![
            ("name", Some(Value::from(p.name.as_str()))),
            ("group", p.group.as_deref().map(Value::from)),
            ("path", Some(Value::from(p.path.as_str()))),
            ("preset", Some(Value::from(p.preset.as_str()))),
            ("docroot", Some(Value::from(p.docroot.as_str()))),
            ("php", p.php.map(|slot| Value::from(slot.to_string()))),
            (
                "domains",
                Some(Value::Array(p.domains.iter().map(String::as_str).collect())),
            ),
            ("tls", Some(Value::from(p.tls))),
            ("enabled", Some(Value::from(p.enabled))),
            (
                "local_port",
                p.local_port.map(|port| Value::from(i64::from(port))),
            ),
            (
                "proxy_port",
                p.proxy_port.map(|port| Value::from(i64::from(port))),
            ),
            ("nginx", p.ejected.then(|| Value::from("ejected"))),
        ]
    };
    let old = before.map(entries);
    if before.is_none_or(|before| before.processes != project.processes) {
        if project.processes.is_empty() {
            doc.remove("process");
        } else {
            let mut tables = ArrayOfTables::new();
            for def in &project.processes {
                tables.push(process_table(def));
            }
            doc.insert("process", Item::ArrayOfTables(tables));
        }
    }
    if before.is_none_or(|before| before.schedules != project.schedules) {
        if project.schedules.is_empty() {
            doc.remove("schedule");
        } else {
            let mut tables = ArrayOfTables::new();
            for def in &project.schedules {
                let mut table = Table::new();
                table.insert("cron", toml_edit::value(def.cron.as_str()));
                table.insert("cmd", toml_edit::value(def.cmd.as_str()));
                tables.push(table);
            }
            doc.insert("schedule", Item::ArrayOfTables(tables));
        }
    }
    for (index, (name, value)) in entries(project).into_iter().enumerate() {
        if let Some(old) = &old
            && same(&old[index].1, &value)
        {
            continue;
        }
        match value {
            None => {
                doc.remove(name);
            }
            Some(value) => match doc.get_mut(name).and_then(|item| item.as_value_mut()) {
                Some(current) => {
                    let decor = current.decor().clone();
                    *current = value;
                    *current.decor_mut() = decor;
                }
                None => {
                    doc.insert(name, toml_edit::value(value));
                }
            },
        }
    }
    doc.to_string()
}

fn process_table(def: &ProcessDef) -> Table {
    let mut table = Table::new();
    table.insert("name", toml_edit::value(def.name.as_str()));
    table.insert("cmd", toml_edit::value(def.cmd.as_str()));
    table.insert("autostart", toml_edit::value(def.autostart));
    table.insert("restart", toml_edit::value(def.restart.code()));
    if !def.cwd.is_empty() {
        table.insert("cwd", toml_edit::value(def.cwd.as_str()));
    }
    if !def.env.is_empty() {
        let mut env = InlineTable::new();
        for (name, value) in &def.env {
            env.insert(name, Value::from(value.as_str()));
        }
        table.insert("env", toml_edit::value(env));
    }
    table
}

fn same(a: &Option<Value>, b: &Option<Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.to_string().trim() == b.to_string().trim(),
        _ => false,
    }
}

/// A first guess for a folder: what `project.suggest` returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub id: String,
    pub fields: Fields,
}

/// Guesses a project from a folder. `exists` answers for a path relative to
/// the folder; `has_php_files` for `*.php` at its top; `php` is the highest
/// installed slot; `taken` are the ids in use.
pub fn suggest(
    path: &str,
    exists: &dyn Fn(&str) -> bool,
    has_php_files: bool,
    php: Option<Slot>,
    taken: &[&str],
) -> Suggestion {
    let path = path.replace('\\', "/");
    let trimmed = path.trim_end_matches('/');
    let folder = trimmed.rsplit('/').next().unwrap_or(trimmed);
    let preset = if exists("artisan") {
        "laravel"
    } else if exists("bin/console") {
        "symfony"
    } else if exists("wp-config.php") {
        "wordpress"
    } else if has_php_files {
        "php"
    } else {
        "static"
    };
    let id = unique_id(&id_from(folder), taken);
    let php = match php_need(preset) {
        PhpNeed::Required => php.map(|slot| slot.to_string()),
        _ => None,
    };
    let fields = Fields {
        name: Some(folder.to_owned()),
        group: None,
        path: trimmed.to_owned(),
        preset: preset.to_owned(),
        docroot: Some(default_docroot(preset).to_owned()),
        php,
        domains: vec![format!("{id}.test")],
        tls: true,
        enabled: true,
        local_port: None,
        proxy_port: None,
        ejected: false,
        processes: Vec::new(),
        schedules: Vec::new(),
    };
    Suggestion { id, fields }
}

/// A folder name made into an id: lower case, every other character a `-`.
fn id_from(folder: &str) -> String {
    let mut id = String::new();
    for c in folder.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            id.push(c);
        } else if !id.is_empty() && !id.ends_with('-') {
            id.push('-');
        }
    }
    let id = id.trim_end_matches('-');
    let id: String = id.chars().take(58).collect();
    let id = id.trim_end_matches('-').to_owned();
    if id.is_empty() {
        "project".to_owned()
    } else {
        id
    }
}

fn unique_id(base: &str, taken: &[&str]) -> String {
    if !taken.contains(&base) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| !taken.contains(&id.as_str()))
        .unwrap_or_else(|| base.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConfigReason;

    fn any_dir(_: &str) -> bool {
        true
    }

    fn built_in(name: &str) -> bool {
        BUILT_IN_PRESETS.contains(&name)
    }

    fn checks() -> Checks<'static> {
        Checks {
            is_dir: &any_dir,
            preset_exists: &built_in,
        }
    }

    const SPEC_EXAMPLE: &str = r#"name       = "Shop"                         # shown in the GUI; any text
group      = "company1"
path       = "E:/clients/company1/shop"     # absolute, must exist
preset     = "laravel"
docroot    = "public"
php        = "8.4"
domains    = ["shop.test", "admin.shop.test"]
tls        = true
enabled    = true
local_port = 15112
"#;

    fn shop() -> Project {
        parse("shop", SPEC_EXAMPLE, &checks()).unwrap().0
    }

    fn fields(path: &str, preset: &str) -> Fields {
        Fields {
            name: None,
            group: None,
            path: path.to_owned(),
            preset: preset.to_owned(),
            docroot: None,
            php: Some("8.4".to_owned()),
            domains: Vec::new(),
            tls: true,
            enabled: true,
            local_port: None,
            proxy_port: None,
            ejected: false,
            processes: Vec::new(),
            schedules: Vec::new(),
        }
    }

    #[test]
    fn parses_the_spec_example() {
        let (project, warnings) = parse("shop", SPEC_EXAMPLE, &checks()).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(
            project,
            Project {
                id: "shop".to_owned(),
                name: "Shop".to_owned(),
                group: Some("company1".to_owned()),
                path: "E:/clients/company1/shop".to_owned(),
                preset: "laravel".to_owned(),
                docroot: "public".to_owned(),
                php: Some(Slot { major: 8, minor: 4 }),
                domains: vec!["shop.test".to_owned(), "admin.shop.test".to_owned()],
                tls: true,
                enabled: true,
                local_port: Some(15112),
                proxy_port: None,
                ejected: false,
                processes: Vec::new(),
                schedules: Vec::new(),
            }
        );
        assert_eq!(project.docroot_path(), "E:/clients/company1/shop/public");
        assert_eq!(
            project.urls(80, None),
            [
                "http://localhost:15112",
                "http://shop.test",
                "http://admin.shop.test"
            ]
        );
        assert_eq!(project.urls(15080, None)[1], "http://shop.test:15080");
        assert_eq!(project.urls(80, Some(443))[1], "https://shop.test");
        assert_eq!(
            project.urls(80, Some(15443))[2],
            "https://admin.shop.test:15443"
        );
        let mut plain = project.clone();
        plain.tls = false;
        assert_eq!(plain.urls(80, Some(443))[1], "http://shop.test");
    }

    #[test]
    fn finds_the_projects_sharing_a_folder() {
        let shop = shop();
        let mut api = shop.clone();
        api.id = "api".to_owned();
        api.path = "e:/Clients/company1/shop".to_owned();
        let mut blog = shop.clone();
        blog.id = "blog".to_owned();
        blog.path = "E:/clients/company1/shop/blog".to_owned();
        let all = [shop.clone(), api, blog];
        assert_eq!(sharing_folder(&shop, &all), ["api"]);
        assert!(sharing_folder(&all[2], &all).is_empty());
    }

    #[test]
    fn defaults_fill_what_the_file_leaves_out() {
        let text = "path = 'D:\\work\\blog\\'\npreset = \"static\"\n";
        let (project, _) = parse("blog", text, &checks()).unwrap();
        assert_eq!(project.name, "blog");
        assert_eq!(project.path, "D:/work/blog");
        assert_eq!(project.group_name(), "work");
        assert_eq!(project.docroot, "");
        assert_eq!(project.docroot_path(), "D:/work/blog");
        assert!(project.tls && project.enabled && !project.ejected);
        assert_eq!(project.php, None);
        assert_eq!(project.urls(80, Some(443)), Vec::<String>::new());
    }

    #[test]
    fn file_errors_name_the_key_and_line() {
        let cases = [
            ("preset = \"php\"\n", ConfigReason::MissingKey, "path"),
            (
                "path = \"D:/a\"\npreset = \"php\"\nphp = \"8.4\"\nport = 1\n",
                ConfigReason::UnknownKey,
                "port",
            ),
            (
                "path = \"D:/a\"\npreset = \"nope\"\n",
                ConfigReason::InvalidValue,
                "preset",
            ),
            (
                "path = \"D:/a\"\npreset = \"php\"\n",
                ConfigReason::InvalidValue,
                "php",
            ),
            (
                "path = \"D:/a\"\npreset = \"static\"\nphp = \"8.4\"\n",
                ConfigReason::InvalidValue,
                "php",
            ),
            (
                "path = \"D:/a\"\npreset = \"proxy\"\n",
                ConfigReason::InvalidValue,
                "proxy_port",
            ),
            (
                "path = \"D:/a\"\npreset = \"static\"\nnginx = \"mine\"\n",
                ConfigReason::InvalidValue,
                "nginx",
            ),
            (
                "path = \"D:/a\"\npreset = \"static\"\nlocal_port = 8080\n",
                ConfigReason::InvalidValue,
                "local_port",
            ),
            (
                "path = \"D:/a\"\npreset = \"php\"\nphp = \"8.x\"\n",
                ConfigReason::InvalidValue,
                "php",
            ),
        ];
        for (text, reason, key) in cases {
            let Err(ProjectError::Config(err)) = parse("a", text, &checks()) else {
                panic!("{text:?} was accepted");
            };
            assert_eq!(err.reason, reason, "{text:?}");
            assert_eq!(err.key.as_deref(), Some(key), "{text:?}");
            let written = text
                .lines()
                .any(|line| line.starts_with(&format!("{key} =")));
            assert!(err.line.is_some() || !written, "{text:?}");
        }
        let Err(ProjectError::Config(err)) =
            parse("Bad", "path = \"D:/a\"\npreset = \"static\"\n", &checks())
        else {
            panic!("a bad id was accepted");
        };
        assert_eq!(err.key.as_deref(), Some("id"));
    }

    #[test]
    fn refuses_paths_nginx_would_misread() {
        for (path, reason) in [
            ("D:/work/$shop", PathReason::Characters),
            ("D:/a;b", PathReason::Characters),
            ("D:/{a}", PathReason::Characters),
            ("D:/it's", PathReason::Characters),
            ("D:/a#b", PathReason::Characters),
            ("D:/a\"b", PathReason::Characters),
            ("D:/a\tb", PathReason::Characters),
            ("work/shop", PathReason::NotAbsolute),
            ("/work/shop", PathReason::NotAbsolute),
            ("//server/share", PathReason::NotAbsolute),
            ("D:work", PathReason::NotAbsolute),
            ("D:/work/../shop", PathReason::DotSegment),
        ] {
            assert_eq!(
                validate("a", fields(path, "php"), &checks()),
                Err(ProjectError::PathNotAllowed {
                    field: "path",
                    value: path.replace('\\', "/"),
                    reason,
                }),
                "{path}"
            );
        }
        let missing = Checks {
            is_dir: &|_| false,
            preset_exists: &built_in,
        };
        assert!(matches!(
            validate("a", fields("D:/gone", "php"), &missing),
            Err(ProjectError::PathNotAllowed {
                reason: PathReason::NotFound,
                ..
            })
        ));
        let (project, _) = validate("a", fields(r"d:\My Work\\shop\", "php"), &checks()).unwrap();
        assert_eq!(project.path, "D:/My Work/shop");
        assert_eq!(project.docroot, "");
        let (project, _) = validate("a", fields("e:/", "php"), &checks()).unwrap();
        assert_eq!(project.path, "E:/");
        assert_eq!(project.docroot_path(), "E:/");
    }

    #[test]
    fn docroot_stays_inside_the_project() {
        for (docroot, expected) in [
            ("public", Ok("public")),
            ("./web\\app/", Ok("web/app")),
            ("", Ok("")),
            ("../other", Err(PathReason::OutsidePath)),
            ("/srv", Err(PathReason::OutsidePath)),
            ("C:/srv", Err(PathReason::OutsidePath)),
            ("a/$b", Err(PathReason::Characters)),
        ] {
            let mut input = fields("D:/a", "php");
            input.docroot = Some(docroot.to_owned());
            let result = validate("a", input, &checks()).map(|(p, _)| p.docroot);
            match expected {
                Ok(clean) => assert_eq!(result, Ok(clean.to_owned()), "{docroot}"),
                Err(reason) => assert!(
                    matches!(result, Err(ProjectError::PathNotAllowed { field: "docroot", reason: r, .. }) if r == reason),
                    "{docroot}: {result:?}"
                ),
            }
        }
    }

    #[test]
    fn domains_follow_the_rule_and_warn() {
        for bad in [
            "localhost",
            "shop",
            "127.0.0.1",
            "-shop.test",
            "shop-.test",
            "sh_op.test",
            "shop..test",
            ".shop.test",
            "",
            "shop.test ",
        ] {
            assert_eq!(
                check_domain(bad),
                Err(ProjectError::DomainInvalid {
                    domain: bad.to_owned()
                }),
                "{bad:?}"
            );
        }
        assert!(check_domain(&format!("{}.test", "a".repeat(64))).is_err());
        assert!(check_domain(&format!("{}.test", "a".repeat(63))).is_ok());
        let long = format!("{}.test", vec!["a".repeat(60); 5].join("."));
        assert!(long.len() > 253);
        assert!(check_domain(&long).is_err());

        for (domain, warning) in [
            ("Shop.TEST", None),
            ("shop.localhost", None),
            ("shop.internal", None),
            ("x.example", None),
            ("x.invalid", None),
            ("shop.dev", Some(DomainWarningKind::ForcesHttps)),
            ("shop.app", Some(DomainWarningKind::ForcesHttps)),
            ("shop.local", Some(DomainWarningKind::Mdns)),
            ("shop.com", Some(DomainWarningKind::MayBePublic)),
        ] {
            let (clean, got) = check_domain(domain).unwrap();
            assert_eq!(clean, domain.to_ascii_lowercase());
            assert_eq!(got, warning, "{domain}");
        }

        let mut input = fields("D:/a", "php");
        input.domains = vec!["A.dev".to_owned(), "a.dev".to_owned(), "b.test".to_owned()];
        let (project, warnings) = validate("a", input, &checks()).unwrap();
        assert_eq!(project.domains, ["a.dev", "b.test"]);
        assert_eq!(
            warnings,
            [DomainWarning {
                kind: DomainWarningKind::ForcesHttps,
                domain: "a.dev".to_owned()
            }]
        );
    }

    #[test]
    fn domains_and_local_ports_belong_to_one_project() {
        let shop = shop();
        let mut other = shop.clone();
        other.id = "other".to_owned();
        other.local_port = Some(15113);
        other.domains = vec!["x.test".to_owned(), "admin.shop.test".to_owned()];
        assert_eq!(
            check_conflicts(&other, std::slice::from_ref(&shop)),
            Err(ProjectError::DomainInUse {
                domain: "admin.shop.test".to_owned(),
                project: "shop".to_owned()
            })
        );
        other.domains = vec!["x.test".to_owned()];
        assert_eq!(check_conflicts(&other, std::slice::from_ref(&shop)), Ok(()));
        other.local_port = Some(15112);
        assert!(matches!(
            check_conflicts(&other, std::slice::from_ref(&shop)),
            Err(ProjectError::Config(err)) if err.key.as_deref() == Some("local_port")
        ));
        assert_eq!(check_conflicts(&shop, std::slice::from_ref(&shop)), Ok(()));
    }

    #[test]
    fn local_ports_take_the_lowest_free_then_the_bands() {
        assert!(valid_local_port(15100) && valid_local_port(15299));
        assert!(valid_local_port(25100) && valid_local_port(45299));
        assert!(!valid_local_port(15099) && !valid_local_port(15300));
        assert!(!valid_local_port(5100) && !valid_local_port(55100));
        assert_eq!(free_local_port(&[], &|_| true), Some(15100));
        assert_eq!(free_local_port(&[15100, 15101], &|_| true), Some(15102));
        assert_eq!(
            free_local_port(&[15100], &|port| port != 15101),
            Some(15102)
        );
        assert_eq!(free_local_port(&[], &|port| port > 20000), Some(25100));
        assert_eq!(free_local_port(&[], &|_| false), None);
    }

    #[test]
    fn writing_keeps_comments_and_changes_only_what_changed() {
        let before = shop();
        let mut after = before.clone();
        after.enabled = false;
        after.domains.push("api.shop.test".to_owned());
        after.proxy_port = Some(5173);
        let text = write(Some((SPEC_EXAMPLE, &before)), &after);
        assert!(text.contains(
            "name       = \"Shop\"                         # shown in the GUI; any text\n"
        ));
        assert!(
            text.contains("path       = \"E:/clients/company1/shop\"     # absolute, must exist\n")
        );
        assert!(text.contains("enabled    = false\n"));
        assert!(text.ends_with("proxy_port = 5173\n"));
        assert_eq!(parse("shop", &text, &checks()).unwrap().0, after);

        // Keys the user left out stay out unless their value changes.
        let sparse = "# my blog\npath = \"D:/blog\"\npreset = \"static\"\n";
        let blog = parse("blog", sparse, &checks()).unwrap().0;
        let mut assigned = blog.clone();
        assigned.local_port = Some(15100);
        assert_eq!(
            write(Some((sparse, &blog)), &assigned),
            format!("{sparse}local_port = 15100\n")
        );
        let mut ejected = assigned.clone();
        ejected.ejected = true;
        let text = write(Some((sparse, &blog)), &ejected);
        assert!(text.contains("nginx = \"ejected\"\n"));
        let mut back = ejected.clone();
        back.ejected = false;
        assert!(!write(Some((&text, &ejected)), &back).contains("nginx"));
    }

    #[test]
    fn processes_are_read_checked_and_written() {
        let text = format!(
            "{SPEC_EXAMPLE}
# the worker
[[process]]
name = \"queue\"
             cmd = \" php artisan queue:work --tries=3 \"
autostart = true

             [[process]]
name = \"vite\"
cmd = \"npm run dev\"
restart = \"always\"
             cwd = \"frontend/\"
env = {{ NODE_ENV = \"development\" }}
"
        );
        let project = parse("shop", &text, &checks()).unwrap().0;
        let queue = ProcessDef {
            name: "queue".to_owned(),
            cmd: "php artisan queue:work --tries=3".to_owned(),
            autostart: true,
            restart: Restart::OnFailure,
            cwd: String::new(),
            env: Vec::new(),
        };
        let vite = ProcessDef {
            name: "vite".to_owned(),
            cmd: "npm run dev".to_owned(),
            autostart: false,
            restart: Restart::Always,
            cwd: "frontend".to_owned(),
            env: vec![("NODE_ENV".to_owned(), "development".to_owned())],
        };
        assert_eq!(project.processes, [queue.clone(), vite.clone()]);

        let mut changed = project.clone();
        changed.tls = false;
        let written = write(Some((&text, &project)), &changed);
        assert!(written.contains(
            "# the worker
[[process]]
name = \"queue\"
"
        ));
        changed.processes.remove(0);
        let written = write(Some((&text, &project)), &changed);
        assert_eq!(parse("shop", &written, &checks()).unwrap().0, changed);
        changed.processes.clear();
        assert!(!write(Some((&written, &project)), &changed).contains("[[process]]"));
        let mut new = shop();
        new.processes = vec![vite];
        assert_eq!(parse("shop", &write(None, &new), &checks()).unwrap().0, new);

        let refused = |process: &str| {
            parse(
                "shop",
                &format!(
                    "{SPEC_EXAMPLE}[[process]]
{process}
"
                ),
                &checks(),
            )
            .unwrap_err()
        };
        let key_of = |err: ProjectError| match err {
            ProjectError::Config(err) => err.key,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            key_of(refused(
                "name = \"a b\"
cmd = \"x\""
            ))
            .as_deref(),
            Some("process[1].name")
        );
        assert_eq!(
            key_of(refused(
                "name = \"a\"
cmd = \"x\"
restart = \"sometimes\""
            ))
            .as_deref(),
            Some("process[1].restart")
        );
        assert!(matches!(
            refused(
                "name = \"a\"
cmd = \"x\"
cwd = \"../up\""
            ),
            ProjectError::PathNotAllowed { field: "cwd", .. }
        ));
        assert_eq!(
            refused(
                "name = \"a\"
cmd = \"  \""
            ),
            ProjectError::ProcessCmdEmpty {
                name: "a".to_owned()
            }
        );
        assert_eq!(
            key_of(refused(
                "name = \"a\"
cmd = \"x\"
[[process]]
name = \"A\"
cmd = \"y\""
            ))
            .as_deref(),
            Some("process[2].name")
        );
    }

    #[test]
    fn schedules_are_read_checked_and_written() {
        let text = format!(
            "{SPEC_EXAMPLE}
# Laravel's scheduler
[[schedule]]
cron = \"*   * * * *\"
cmd  = \" php artisan schedule:run \"

[[schedule]]
cron = \"30 2 * * 0\"
cmd = \"php artisan backup:run\"
"
        );
        let project = parse("shop", &text, &checks()).unwrap().0;
        let every = ScheduleDef {
            cron: "* * * * *".to_owned(),
            cmd: "php artisan schedule:run".to_owned(),
        };
        let backup = ScheduleDef {
            cron: "30 2 * * 0".to_owned(),
            cmd: "php artisan backup:run".to_owned(),
        };
        assert_eq!(project.schedules, [every.clone(), backup.clone()]);

        let mut changed = project.clone();
        changed.tls = false;
        let written = write(Some((&text, &project)), &changed);
        assert!(written.contains("# Laravel's scheduler\n[[schedule]]\n"));
        changed.schedules.remove(0);
        let written = write(Some((&text, &project)), &changed);
        assert_eq!(parse("shop", &written, &checks()).unwrap().0, changed);
        changed.schedules.clear();
        assert!(!write(Some((&written, &project)), &changed).contains("[[schedule]]"));
        let mut new = shop();
        new.schedules = vec![backup];
        assert_eq!(parse("shop", &write(None, &new), &checks()).unwrap().0, new);

        let refused = |schedule: &str| match parse(
            "shop",
            &format!("{SPEC_EXAMPLE}[[schedule]]\n{schedule}\n"),
            &checks(),
        )
        .unwrap_err()
        {
            ProjectError::Config(err) => (err.reason, err.key),
            other => panic!("{other:?}"),
        };
        let invalid = |key: &str| (ConfigReason::InvalidValue, Some(key.to_owned()));
        assert_eq!(
            refused("cron = \"@daily\"\ncmd = \"x\""),
            invalid("schedule[1].cron")
        );
        assert_eq!(
            refused("cron = \"60 * * * *\"\ncmd = \"x\""),
            invalid("schedule[1].cron")
        );
        assert_eq!(
            refused("cron = \"* * * * *\"\ncmd = \" \""),
            invalid("schedule[1].cmd")
        );
        assert_eq!(refused("cron = \"* * * * *\"").0, ConfigReason::MissingKey);
        assert_eq!(
            refused("cron = \"* * * * *\"\ncmd = \"x\"\nname = \"y\"").0,
            ConfigReason::UnknownKey
        );
    }

    #[test]
    fn no_process_is_named_like_the_schedule_log() {
        for name in ["schedule", "Schedule"] {
            let text = format!("{SPEC_EXAMPLE}[[process]]\nname = \"{name}\"\ncmd = \"x\"\n");
            match parse("shop", &text, &checks()).unwrap_err() {
                ProjectError::Config(err) => {
                    assert_eq!(err.key.as_deref(), Some("process[1].name"));
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_new_file_has_every_key_in_order() {
        let text = write(None, &shop());
        let keys: Vec<&str> = text
            .lines()
            .filter_map(|line| line.split_once(" = ").map(|(k, _)| k))
            .collect();
        assert_eq!(
            keys,
            [
                "name",
                "group",
                "path",
                "preset",
                "docroot",
                "php",
                "domains",
                "tls",
                "enabled",
                "local_port"
            ]
        );
        assert_eq!(parse("shop", &text, &checks()).unwrap().0, shop());
    }

    fn has(files: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |rel| files.contains(&rel)
    }

    #[test]
    fn suggest_reads_the_folder() {
        let slot = Some(Slot { major: 8, minor: 4 });
        let cases: [(&[&str], bool, &str, &str); 5] = [
            (&["artisan"], true, "laravel", "public"),
            (&["bin/console"], true, "symfony", "public"),
            (&["wp-config.php"], true, "wordpress", ""),
            (&[], true, "php", ""),
            (&[], false, "static", ""),
        ];
        for (files, php_files, preset, docroot) in cases {
            let s = suggest(r"E:\clients\My Shop", &has(files), php_files, slot, &[]);
            assert_eq!(s.id, "my-shop");
            assert_eq!(s.fields.name.as_deref(), Some("My Shop"));
            assert_eq!(s.fields.path, "E:/clients/My Shop");
            assert_eq!(s.fields.preset, preset);
            assert_eq!(s.fields.docroot.as_deref(), Some(docroot));
            assert_eq!(s.fields.domains, ["my-shop.test"]);
            assert!(s.fields.tls);
            let php = (preset != "static").then(|| "8.4".to_owned());
            assert_eq!(s.fields.php, php, "{preset}");
        }
        let s = suggest("E:/x/shop/", &has(&[]), false, None, &["shop", "shop-2"]);
        assert_eq!(s.id, "shop-3");
        assert_eq!(s.fields.domains, ["shop-3.test"]);
        assert_eq!(
            suggest("E:/x/__", &has(&[]), false, None, &[]).id,
            "project"
        );
        assert_eq!(
            suggest("E:/x/Été 2026!", &has(&[]), false, None, &[]).id,
            "t-2026"
        );
    }
}
