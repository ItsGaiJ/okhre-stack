// SPDX-License-Identifier: GPL-3.0-or-later

//! `etc/app.toml`: `[nginx]` and `[php."X.Y"]` settings. Projects have their
//! own files (see [`crate::project`]).

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

use serde::Deserialize;
use toml_edit::{Document, DocumentMut, Item, Table};

use crate::ports::{self, DYNAMIC_RANGE_START, MAX_POOL_INSTANCES};
use crate::slots::Tool;
use crate::version::Slot;

/// What is wrong with a config file, as a stable code for clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigReason {
    Missing,
    Unreadable,
    Syntax,
    UnknownKey,
    MissingKey,
    /// A key that an older Ochre used and this one no longer reads.
    KeyRemoved,
    InvalidValue,
}

impl ConfigReason {
    pub fn code(self) -> &'static str {
        match self {
            ConfigReason::Missing => "missing",
            ConfigReason::Unreadable => "unreadable",
            ConfigReason::Syntax => "syntax",
            ConfigReason::UnknownKey => "unknown_key",
            ConfigReason::MissingKey => "missing_key",
            ConfigReason::KeyRemoved => "key_removed",
            ConfigReason::InvalidValue => "invalid_value",
        }
    }
}

/// A problem in a config file and where it is. `key` is a dotted path such as
/// `php."8.4".instances` or `domains[2]` (counting from 1); `line` too.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.summary())]
pub struct ConfigError {
    pub reason: ConfigReason,
    pub key: Option<String>,
    pub line: Option<usize>,
    /// The TOML parser's own message. None for Ochre's own checks, whose
    /// explanation only goes to the log: clients get codes, not sentences.
    pub parser_message: Option<String>,
    explanation: String,
}

impl ConfigError {
    pub fn missing() -> Self {
        Self::new(ConfigReason::Missing, "the file does not exist")
    }

    pub fn unreadable(err: &std::io::Error) -> Self {
        Self::new(ConfigReason::Unreadable, err.to_string())
    }

    pub(crate) fn new(reason: ConfigReason, explanation: impl Into<String>) -> Self {
        ConfigError {
            reason,
            key: None,
            line: None,
            parser_message: None,
            explanation: explanation.into(),
        }
    }

    /// An invalid value with no file text to point into: the key, no line.
    pub(crate) fn invalid_at(path: &[Step], explanation: impl Into<String>) -> Self {
        let mut err = Self::new(ConfigReason::InvalidValue, explanation);
        err.key = Some(dotted(path));
        err
    }

    fn summary(&self) -> String {
        let mut text = self.reason.code().to_owned();
        if let Some(key) = &self.key {
            text.push(' ');
            text.push_str(key);
        }
        if let Some(line) = self.line {
            text.push_str(&format!(" (line {line})"));
        }
        format!("{text}: {}", self.explanation)
    }
}

/// One step of a key path: a table key or an array-of-tables entry.
#[derive(Debug, Clone)]
pub(crate) enum Step {
    Key(String),
    Index(usize),
}

pub(crate) fn key(name: &str) -> Step {
    Step::Key(name.to_owned())
}

fn dotted(path: &[Step]) -> String {
    let mut text = String::new();
    for step in path {
        match step {
            Step::Key(name) => {
                if !text.is_empty() {
                    text.push('.');
                }
                let bare = !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
                if bare {
                    text.push_str(name);
                } else {
                    text.push_str(&format!("{name:?}"));
                }
            }
            Step::Index(index) => text.push_str(&format!("[{}]", index + 1)),
        }
    }
    text
}

fn line_at(text: &str, offset: usize) -> usize {
    text.get(..offset).unwrap_or(text).matches('\n').count() + 1
}

fn item_span(item: &Item) -> Option<Range<usize>> {
    match item {
        Item::Value(value) => value.span(),
        Item::Table(table) => table.span(),
        Item::ArrayOfTables(array) => array.span(),
        Item::None => None,
    }
}

/// Where `path` is written in the file, if it is.
fn span_of(table: &Table, path: &[Step]) -> Option<Range<usize>> {
    let (Step::Key(name), rest) = path.split_first()? else {
        return None;
    };
    let (found_key, item) = table.get_key_value(name)?;
    match (rest.first(), item) {
        (None, _) => item_span(item).or_else(|| found_key.span()),
        (Some(Step::Index(index)), Item::ArrayOfTables(array)) => {
            let entry = array.get(*index)?;
            if rest.len() == 1 {
                entry.span()
            } else {
                span_of(entry, &rest[1..])
            }
        }
        (Some(Step::Key(_)), Item::Table(inner)) => span_of(inner, rest),
        (Some(Step::Key(_)), Item::Value(toml_edit::Value::InlineTable(inline))) => {
            span_of(&inline.clone().into_table(), rest)
        }
        _ => item_span(item),
    }
}

/// The deepest key whose name or value covers `offset`.
fn path_at(table: &Table, offset: usize, path: &mut Vec<Step>) -> bool {
    let covers = |span: Option<Range<usize>>| span.is_some_and(|span| span.contains(&offset));
    for (name, _) in table.iter() {
        let Some((found_key, item)) = table.get_key_value(name) else {
            continue;
        };
        path.push(key(name));
        let found = match item {
            Item::Table(inner) => {
                path_at(inner, offset, path) || covers(found_key.span()) || covers(inner.span())
            }
            Item::ArrayOfTables(array) => array.iter().enumerate().any(|(index, entry)| {
                path.push(Step::Index(index));
                let found = path_at(entry, offset, path) || covers(entry.span());
                if !found {
                    path.pop();
                }
                found
            }),
            _ => covers(found_key.span()) || covers(item_span(item)),
        };
        if found {
            return true;
        }
        path.pop();
    }
    false
}

/// How many leading steps of `path` lead through tables: a missing key
/// belongs to the table, not to the value whose span serde reported.
fn table_prefix(table: &Table, path: &[Step]) -> usize {
    let mut current = table;
    let mut depth = 0;
    while let Some(Step::Key(name)) = path.get(depth) {
        match (current.get(name), path.get(depth + 1)) {
            (Some(Item::Table(inner)), _) => {
                current = inner;
                depth += 1;
            }
            (Some(Item::ArrayOfTables(array)), Some(Step::Index(index))) => {
                let Some(entry) = array.get(*index) else {
                    break;
                };
                current = entry;
                depth += 2;
            }
            _ => break,
        }
    }
    depth
}

/// The name between the first pair of backticks in a serde message.
fn quoted_name(message: &str) -> Option<&str> {
    let start = message.find('`')? + 1;
    let len = message[start..].find('`')?;
    Some(&message[start..start + len])
}

/// What `etc/app.toml` holds when it does not exist: the agent writes this,
/// so the user sees what can be changed. Every key is optional.
pub const DEFAULT_APP_TOML: &str = r#"# Ochre Stack settings. Every key is optional; the values shown are the defaults.

[nginx]
# slot = "1.30"           # the installed nginx version to run; default: the highest
# http_port = 80          # falls back to 15080 when 80 is taken
# https_port = 443        # falls back to 15443 when 443 is taken; used by projects with tls

# [php]
# default = "8.4"         # the version `php` runs in a terminal outside any project
#                         # (`ochre shim on`); default: the highest installed

# [composer]
# default = "2"           # the slot `composer` uses, or 2.2 when the project's PHP
#                         # is older than this slot needs

# A section per PHP version, only to change its defaults:
# [php."8.4"]
# min = 1                 # php-cgi processes always running while the version runs
# max = 8                 # at most 9; more start while all are busy
# idle = 300              # seconds before an extra process stops
# max_requests = 0        # requests before a php-cgi process is replaced; 0: never
# hold = false            # true: `ochre php update` leaves this version alone
# run = false             # true: runs even when no enabled project uses it

# A section per MySQL and Redis version, written when it is installed:
# [mysql."8.4"]
# run = false             # true: runs, also after a restart; `ochre service on mysql-8.4`
# port = 15306            # chosen at install; edit it to move the service
# hold = false            # true: `ochre mysql update` leaves this version alone

# One Mailpit and one RustFS run at a time, with the same keys:
# [mailpit]
# slot = "1.34"           # the installed version to run; default: the highest
# run = false
# port = 11025            # SMTP (RustFS: the S3 API, 15090)
# web_port = 18025        # the web UI (RustFS: console_port = 15091)

# Projects have a file each in etc/projects/: `ochre project add <folder>`.
# A PHP version runs while an enabled project uses it, or while its `run` is true.
"#;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppConfig {
    pub nginx: NginxConfig,
    /// Only the slots with a `[php."X.Y"]` section; see [`AppConfig::php_settings`].
    pub php: BTreeMap<Slot, PhpSettings>,
    /// `[php] default`: the shim's version outside any project.
    pub php_default: Option<Slot>,
    /// `[composer] default`: the shim's Composer slot.
    pub composer_default: Option<Slot>,
    pub mysql: BTreeMap<Slot, ServiceSettings>,
    pub redis: BTreeMap<Slot, ServiceSettings>,
    pub mailpit: ServiceSettings,
    pub rustfs: ServiceSettings,
}

/// A MySQL, Redis, Mailpit or RustFS section.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServiceSettings {
    /// Mailpit and RustFS only: the installed slot to run; None: the highest.
    pub slot: Option<Slot>,
    /// The on/off switch: runs, also after an agent restart.
    pub run: bool,
    /// Chosen at install; None until then.
    pub port: Option<u16>,
    /// Mailpit's `web_port`, RustFS's `console_port`.
    pub second_port: Option<u16>,
    /// `update` refuses to change the slot.
    pub hold: bool,
}

/// A change to a service's section; None keeps the current value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServiceChange {
    pub run: Option<bool>,
    pub port: Option<u16>,
    pub second_port: Option<u16>,
}

/// The key of a two-port service's second port.
pub fn second_port_key(tool: Tool) -> Option<&'static str> {
    match tool {
        Tool::Mailpit => Some("web_port"),
        Tool::Rustfs => Some("console_port"),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NginxConfig {
    /// The installed nginx slot to run; None: the highest installed one.
    #[serde(default)]
    pub slot: Option<Slot>,
    #[serde(default = "default_http_port")]
    pub http_port: u16,
    #[serde(default = "default_https_port")]
    pub https_port: u16,
}

impl Default for NginxConfig {
    fn default() -> Self {
        NginxConfig {
            slot: None,
            http_port: default_http_port(),
            https_port: default_https_port(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhpSettings {
    /// Members always running while the version runs.
    pub min: u8,
    /// Members at most; more start while all are busy.
    pub max: u8,
    /// Seconds an extra member stays idle before it stops.
    pub idle: u32,
    /// `PHP_FCGI_MAX_REQUESTS`; 0 means php-cgi never exits on its own.
    pub max_requests: u32,
    /// `update` refuses to change the slot.
    pub hold: bool,
    /// Runs even when no enabled project uses it.
    pub run: bool,
}

pub const DEFAULT_MIN: u8 = 1;
pub const DEFAULT_MAX: u8 = 8;
pub const DEFAULT_IDLE: u32 = 300;

impl Default for PhpSettings {
    fn default() -> Self {
        PhpSettings {
            min: DEFAULT_MIN,
            max: DEFAULT_MAX,
            idle: DEFAULT_IDLE,
            max_requests: 0,
            hold: false,
            run: false,
        }
    }
}

/// A pool as it runs: a slot's settings and the folder of its active patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhpPool {
    pub slot: Slot,
    pub path: PathBuf,
    pub min: u8,
    pub max: u8,
    pub idle: u32,
    pub max_requests: u32,
    /// `bin/pecl/xdebug/<folder>/php_xdebug.dll` while Xdebug is on.
    pub xdebug: Option<PathBuf>,
}

/// A change to a PHP version's pool settings; None keeps the current value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PoolChange {
    pub min: Option<u8>,
    pub max: Option<u8>,
    pub idle: Option<u32>,
    pub run: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    nginx: NginxConfig,
    #[serde(default)]
    php: RawPhp,
    #[serde(default)]
    composer: Option<RawComposer>,
    #[serde(default)]
    mysql: BTreeMap<String, RawService>,
    #[serde(default)]
    redis: BTreeMap<String, RawService>,
    #[serde(default)]
    mailpit: Option<RawMailpit>,
    #[serde(default)]
    rustfs: Option<RawRustfs>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawService {
    #[serde(default)]
    run: bool,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    hold: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMailpit {
    #[serde(default)]
    slot: Option<Slot>,
    #[serde(default)]
    run: bool,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    web_port: Option<u16>,
    #[serde(default)]
    hold: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRustfs {
    #[serde(default)]
    slot: Option<Slot>,
    #[serde(default)]
    run: bool,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    console_port: Option<u16>,
    #[serde(default)]
    hold: bool,
}

/// `[php]`: `default`, and a table per version.
#[derive(Default)]
struct RawPhp {
    default: Option<String>,
    versions: BTreeMap<String, RawPhpSettings>,
}

impl<'de> Deserialize<'de> for RawPhp {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = RawPhp;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("`default` and a table per PHP version")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<RawPhp, A::Error> {
                let mut php = RawPhp::default();
                while let Some(name) = map.next_key::<String>()? {
                    if name == "default" {
                        php.default = Some(map.next_value()?);
                    } else {
                        let settings = map.next_value()?;
                        php.versions.insert(name, settings);
                    }
                }
                Ok(php)
            }
        }

        deserializer.deserialize_map(Visitor)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawComposer {
    #[serde(default)]
    default: Option<String>,
}

/// `instances` is Phase 1's fixed pool size: it still reads as `min = max`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPhpSettings {
    #[serde(default)]
    instances: Option<u8>,
    #[serde(default)]
    min: Option<u8>,
    #[serde(default)]
    max: Option<u8>,
    #[serde(default)]
    idle: Option<u32>,
    #[serde(default)]
    max_requests: u32,
    #[serde(default)]
    hold: bool,
    #[serde(default)]
    run: bool,
}

fn default_http_port() -> u16 {
    80
}

fn default_https_port() -> u16 {
    443
}

/// Builds errors that point into one parsed file.
pub(crate) struct Locator<'a> {
    pub(crate) text: &'a str,
    pub(crate) doc: &'a Table,
}

impl Locator<'_> {
    pub(crate) fn invalid(&self, path: &[Step], explanation: impl Into<String>) -> ConfigError {
        self.problem(ConfigReason::InvalidValue, path, explanation)
    }

    pub(crate) fn problem(
        &self,
        reason: ConfigReason,
        path: &[Step],
        explanation: impl Into<String>,
    ) -> ConfigError {
        let mut err = ConfigError::new(reason, explanation);
        err.key = Some(dotted(path));
        err.line = span_of(self.doc, path).map(|span| line_at(self.text, span.start));
        err
    }

    pub(crate) fn serde_error(&self, err: &toml::de::Error) -> ConfigError {
        let message = err.message();
        let offset = err.span().map(|span| span.start);
        let mut path = Vec::new();
        if let Some(offset) = offset {
            path_at(self.doc, offset, &mut path);
        }
        let reason = if message.starts_with("unknown field") {
            ConfigReason::UnknownKey
        } else if message.starts_with("missing field") {
            ConfigReason::MissingKey
        } else {
            ConfigReason::InvalidValue
        };
        if reason == ConfigReason::MissingKey {
            path.truncate(table_prefix(self.doc, &path));
        }
        // serde names only the field; the span gives the tables around it.
        if let (ConfigReason::UnknownKey | ConfigReason::MissingKey, Some(name)) =
            (reason, quoted_name(message))
            && !matches!(path.last(), Some(Step::Key(last)) if last == name)
        {
            path.push(key(name));
        }
        let mut problem = ConfigError::new(reason, message);
        problem.key = (!path.is_empty()).then(|| dotted(&path));
        problem.line = offset.map(|offset| line_at(self.text, offset));
        problem.parser_message = Some(message.to_owned());
        problem
    }
}

/// Parses TOML, keeping spans so errors can name their line.
pub(crate) fn parse_document(text: &str) -> Result<Document<&str>, ConfigError> {
    Document::parse(text).map_err(|err| {
        let mut problem = ConfigError::new(ConfigReason::Syntax, err.message());
        problem.line = err.span().map(|span| line_at(text, span.start));
        problem.parser_message = Some(err.message().to_owned());
        problem
    })
}

/// The text of `app.toml` with `[nginx] slot` set, or removed for None; the
/// rest of the file, comments included, stays as it is.
pub fn with_nginx_slot(text: &str, slot: Option<Slot>) -> Result<String, ConfigError> {
    parse_document(text)?;
    let mut doc: DocumentMut = text.parse().map_err(|err: toml_edit::TomlError| {
        ConfigError::new(ConfigReason::Syntax, err.to_string())
    })?;
    let Some(slot) = slot else {
        if let Some(nginx) = doc.get_mut("nginx").and_then(Item::as_table_like_mut) {
            nginx.remove("slot");
        }
        return Ok(doc.to_string());
    };
    let nginx = doc
        .entry("nginx")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| ConfigError::invalid_at(&[key("nginx")], "nginx is not a table"))?;
    set_value(nginx, "slot", slot.to_string());
    Ok(doc.to_string())
}

/// The text of `app.toml` with `[php] default` set, or removed for None.
pub fn with_php_default(text: &str, slot: Option<Slot>) -> Result<String, ConfigError> {
    parse_document(text)?;
    let mut doc: DocumentMut = text.parse().map_err(|err: toml_edit::TomlError| {
        ConfigError::new(ConfigReason::Syntax, err.to_string())
    })?;
    let Some(slot) = slot else {
        if let Some(php) = doc.get_mut("php").and_then(Item::as_table_like_mut) {
            php.remove("default");
        }
        // Setting the default may have made `[php]` explicit; without it,
        // only the `[php."X.Y"]` headers should remain.
        if let Some(php) = doc.get_mut("php").and_then(Item::as_table_mut)
            && php.iter().all(|(_, item)| item.is_table())
        {
            php.set_implicit(true);
        }
        return Ok(doc.to_string());
    };
    let php = doc
        .entry("php")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| ConfigError::invalid_at(&[key("php")], "php is not a table"))?;
    set_value(php, "default", slot.to_string());
    Ok(doc.to_string())
}

/// Replaces a key's value and keeps its comment, or adds the key.
fn set_value(table: &mut dyn toml_edit::TableLike, name: &str, value: impl Into<toml_edit::Value>) {
    let value = value.into();
    match table.get_mut(name).and_then(Item::as_value_mut) {
        Some(current) => {
            let decor = current.decor().clone();
            *current = value;
            *current.decor_mut() = decor;
        }
        None => {
            table.insert(name, toml_edit::value(value));
        }
    }
}

/// The text of `app.toml` with `change` written into `[php."X.Y"]`, and the
/// settings that result. A section that still has `instances` gets `min` and
/// `max` in its place; the rest of the file, comments included, stays.
pub fn with_php_pool(
    text: &str,
    slot: Slot,
    change: PoolChange,
) -> Result<(String, PhpSettings), ConfigError> {
    let current = AppConfig::parse(text)?.php_settings(slot);
    let wanted = PhpSettings {
        min: change.min.unwrap_or(current.min),
        max: change.max.unwrap_or(current.max),
        idle: change.idle.unwrap_or(current.idle),
        run: change.run.unwrap_or(current.run),
        ..current
    };
    let at = [key("php"), key(&slot.to_string())];
    check_pool(wanted.min, wanted.max, wanted.idle, |name, explanation| {
        let mut path = at.to_vec();
        path.push(key(name));
        ConfigError::invalid_at(&path, explanation)
    })?;
    let mut doc = edit_document(text)?;
    let section = section(&mut doc, &["php", &slot.to_string()])?;
    let had_instances = section.remove("instances").is_some();
    if change.min.is_some() || had_instances {
        set_value(section, "min", i64::from(wanted.min));
    }
    if change.max.is_some() || had_instances {
        set_value(section, "max", i64::from(wanted.max));
    }
    if change.idle.is_some() {
        set_value(section, "idle", i64::from(wanted.idle));
    }
    if change.run.is_some() {
        set_value(section, "run", wanted.run);
    }
    Ok((doc.to_string(), wanted))
}

/// The text of `app.toml` with `change` written into the service's section:
/// `[mysql."8.4"]`, `[redis."8.12"]`, `[mailpit]` or `[rustfs]`.
pub fn with_service(
    text: &str,
    tool: Tool,
    slot: Slot,
    change: ServiceChange,
) -> Result<String, ConfigError> {
    let slot = slot.to_string();
    let path: &[&str] = if tool.single() {
        &[tool.name()]
    } else {
        &[tool.name(), &slot]
    };
    let mut doc = edit_document(text)?;
    let section = section(&mut doc, path)?;
    if let Some(run) = change.run {
        set_value(section, "run", run);
    }
    if let Some(port) = change.port {
        set_value(section, "port", i64::from(port));
    }
    if let (Some(port), Some(name)) = (change.second_port, second_port_key(tool)) {
        set_value(section, name, i64::from(port));
    }
    let text = doc.to_string();
    AppConfig::parse(&text)?;
    Ok(text)
}

fn edit_document(text: &str) -> Result<DocumentMut, ConfigError> {
    text.parse().map_err(|err: toml_edit::TomlError| {
        ConfigError::new(ConfigReason::Syntax, err.to_string())
    })
}

/// The table at `path` (one key, or a table and a key), added after
/// everything else when missing, below the comments that close the file.
fn section<'a>(
    doc: &'a mut DocumentMut,
    path: &[&str],
) -> Result<&'a mut dyn toml_edit::TableLike, ConfigError> {
    let steps: Vec<Step> = path.iter().map(|name| key(name)).collect();
    let exists = match path {
        [only] => doc.contains_key(only),
        [parent, child] => doc
            .get(parent)
            .and_then(Item::as_table_like)
            .is_some_and(|table| table.contains_key(child)),
        _ => false,
    };
    let trailing = if exists {
        String::new()
    } else {
        let trailing = doc.trailing().as_str().unwrap_or_default().to_owned();
        doc.set_trailing("");
        trailing
    };
    let new_table = move || {
        let mut table = Table::new();
        table.set_position(Some(isize::MAX));
        table.decor_mut().set_prefix(trailing);
        Item::Table(table)
    };
    let item = match path {
        [only] => doc.entry(only).or_insert_with(new_table),
        [parent, child] => doc
            .entry(parent)
            .or_insert_with(|| {
                let mut table = Table::new();
                table.set_implicit(true);
                Item::Table(table)
            })
            .as_table_like_mut()
            .ok_or_else(|| {
                ConfigError::invalid_at(&steps[..1], format!("{parent} is not a table"))
            })?
            .entry(child)
            .or_insert_with(new_table),
        _ => return Err(ConfigError::invalid_at(&steps, "not a section")),
    };
    item.as_table_like_mut()
        .ok_or_else(|| ConfigError::invalid_at(&steps, "not a table"))
}

/// `min` ≤ `max`, both 1–9; `idle` at least a second.
fn check_pool(
    min: u8,
    max: u8,
    idle: u32,
    invalid: impl Fn(&str, String) -> ConfigError,
) -> Result<(), ConfigError> {
    for (name, value) in [("min", min), ("max", max)] {
        if !(1..=MAX_POOL_INSTANCES).contains(&value) {
            return Err(invalid(
                name,
                format!("use 1..={MAX_POOL_INSTANCES}, got {value}"),
            ));
        }
    }
    if min > max {
        return Err(invalid("min", format!("{min} is more than max ({max})")));
    }
    if idle == 0 {
        return Err(invalid("idle", "use at least 1 second".to_owned()));
    }
    Ok(())
}

impl AppConfig {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let doc = parse_document(text)?;
        let at = Locator {
            text,
            doc: doc.as_table(),
        };
        if doc.contains_key("site") {
            return Err(at.problem(
                ConfigReason::KeyRemoved,
                &[key("site")],
                "sites are projects now, one file each in etc/projects/",
            ));
        }
        // Phase 0 named nginx's and each pool's folder; a slot's active patch
        // is now runtime state, so the key is refused rather than ignored.
        if let Some(Item::Table(nginx)) = doc.get("nginx")
            && nginx.contains_key("path")
        {
            return Err(at.problem(
                ConfigReason::KeyRemoved,
                &[key("nginx"), key("path")],
                "nginx's folder is chosen by `ochre nginx install`",
            ));
        }
        if let Some(Item::Table(php)) = doc.get("php") {
            for (name, item) in php.iter() {
                if let Item::Table(pool) = item
                    && pool.contains_key("path")
                {
                    return Err(at.problem(
                        ConfigReason::KeyRemoved,
                        &[key("php"), key(name), key("path")],
                        "a PHP version's folder is chosen by `ochre php install`",
                    ));
                }
            }
        }
        let raw: RawConfig = toml::from_str(text).map_err(|err| at.serde_error(&err))?;

        for (name, port) in [
            ("http_port", raw.nginx.http_port),
            ("https_port", raw.nginx.https_port),
        ] {
            if port == 0 || port >= DYNAMIC_RANGE_START {
                return Err(at.invalid(
                    &[key("nginx"), key(name)],
                    format!("{port} is not allowed: use 1..{DYNAMIC_RANGE_START}"),
                ));
            }
        }
        if raw.nginx.https_port == raw.nginx.http_port {
            return Err(at.invalid(
                &[key("nginx"), key("https_port")],
                "must differ from http_port",
            ));
        }

        let php_default = raw
            .php
            .default
            .map(|text| {
                Tool::Php
                    .parse_slot(&text)
                    .map_err(|err| at.invalid(&[key("php"), key("default")], format!("{err}")))
            })
            .transpose()?;
        let composer_default = raw
            .composer
            .and_then(|composer| composer.default)
            .map(|text| {
                Tool::Composer
                    .parse_slot(&text)
                    .map_err(|err| at.invalid(&[key("composer"), key("default")], format!("{err}")))
            })
            .transpose()?;

        let mut php = BTreeMap::new();
        for (name, raw) in raw.php.versions {
            let slot: Slot = name
                .parse()
                .map_err(|err| at.invalid(&[key("php"), key(&name)], format!("{err}")))?;
            let invalid = |field: &str, explanation| {
                at.invalid(&[key("php"), key(&name), key(field)], explanation)
            };
            if let Some(instances) = raw.instances
                && !(1..=MAX_POOL_INSTANCES).contains(&instances)
            {
                return Err(invalid(
                    "instances",
                    format!("use 1..={MAX_POOL_INSTANCES}, got {instances}"),
                ));
            }
            let settings = PhpSettings {
                min: raw.min.or(raw.instances).unwrap_or(DEFAULT_MIN),
                max: raw.max.or(raw.instances).unwrap_or(DEFAULT_MAX),
                idle: raw.idle.unwrap_or(DEFAULT_IDLE),
                max_requests: raw.max_requests,
                hold: raw.hold,
                run: raw.run,
            };
            check_pool(settings.min, settings.max, settings.idle, invalid)?;
            ports::php_dispatcher_port(slot)
                .map_err(|err| at.invalid(&[key("php"), key(&name)], format!("{err}")))?;
            php.insert(slot, settings);
        }

        let mut services = Vec::new();
        let mut mysql = BTreeMap::new();
        let mut redis = BTreeMap::new();
        for (tool, raws, out) in [
            (Tool::Mysql, raw.mysql, &mut mysql),
            (Tool::Redis, raw.redis, &mut redis),
        ] {
            for (name, raw) in raws {
                let slot: Slot = name
                    .parse()
                    .map_err(|err| at.invalid(&[key(tool.name()), key(&name)], format!("{err}")))?;
                let settings = ServiceSettings {
                    slot: None,
                    run: raw.run,
                    port: raw.port,
                    second_port: None,
                    hold: raw.hold,
                };
                services.push((tool, vec![key(tool.name()), key(&name)], settings));
                out.insert(slot, settings);
            }
        }
        let mailpit = raw
            .mailpit
            .map_or_else(ServiceSettings::default, |raw| ServiceSettings {
                slot: raw.slot,
                run: raw.run,
                port: raw.port,
                second_port: raw.web_port,
                hold: raw.hold,
            });
        let rustfs = raw
            .rustfs
            .map_or_else(ServiceSettings::default, |raw| ServiceSettings {
                slot: raw.slot,
                run: raw.run,
                port: raw.port,
                second_port: raw.console_port,
                hold: raw.hold,
            });
        services.push((Tool::Mailpit, vec![key("mailpit")], mailpit));
        services.push((Tool::Rustfs, vec![key("rustfs")], rustfs));
        check_service_ports(&services, |path, explanation| at.invalid(path, explanation))?;

        Ok(AppConfig {
            nginx: raw.nginx,
            php,
            php_default,
            composer_default,
            mysql,
            redis,
            mailpit,
            rustfs,
        })
    }
}

/// Every service port is allowed and used once. Each entry is a section's
/// path with its settings.
fn check_service_ports(
    services: &[(Tool, Vec<Step>, ServiceSettings)],
    invalid: impl Fn(&[Step], String) -> ConfigError,
) -> Result<(), ConfigError> {
    let mut seen: BTreeMap<u16, String> = BTreeMap::new();
    for (tool, path, settings) in services {
        let second = second_port_key(*tool).unwrap_or("second_port");
        for (name, port) in [("port", settings.port), (second, settings.second_port)] {
            let Some(port) = port else {
                continue;
            };
            let mut at = path.clone();
            at.push(key(name));
            if port == 0 || port >= DYNAMIC_RANGE_START {
                return Err(invalid(
                    &at,
                    format!("{port} is not allowed: use 1..{DYNAMIC_RANGE_START}"),
                ));
            }
            let here = dotted(&at);
            if let Some(first) = seen.insert(port, here) {
                return Err(invalid(&at, format!("{port} is already {first}")));
            }
        }
    }
    Ok(())
}

impl AppConfig {
    /// A slot's settings: its `[php."X.Y"]` section, else the defaults.
    pub fn php_settings(&self, slot: Slot) -> PhpSettings {
        self.php.get(&slot).copied().unwrap_or_default()
    }

    /// A service slot's settings; the one section of Mailpit or RustFS
    /// whatever the slot.
    pub fn service(&self, tool: Tool, slot: Slot) -> ServiceSettings {
        match tool {
            Tool::Mysql => self.mysql.get(&slot).copied().unwrap_or_default(),
            Tool::Redis => self.redis.get(&slot).copied().unwrap_or_default(),
            Tool::Mailpit | Tool::Rustfs => self.single(tool),
            Tool::Php | Tool::Nginx | Tool::Composer => ServiceSettings::default(),
        }
    }

    /// The section of Mailpit or RustFS.
    pub fn single(&self, tool: Tool) -> ServiceSettings {
        match tool {
            Tool::Mailpit => self.mailpit,
            Tool::Rustfs => self.rustfs,
            _ => ServiceSettings::default(),
        }
    }

    /// The PHP versions set to run with no project.
    pub fn php_run_slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.php
            .iter()
            .filter(|(_, settings)| settings.run)
            .map(|(slot, _)| *slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC_EXAMPLE: &str = r#"
        [nginx]
        slot = "1.30"
        http_port = 80
        https_port = 443

        [php."8.4"]
        min = 1
        max = 8
        idle = 300
        max_requests = 0
        hold = true
        run = false
    "#;

    fn slot(text: &str) -> Slot {
        text.parse().unwrap()
    }

    #[test]
    fn parses_the_spec_example() {
        let config = AppConfig::parse(SPEC_EXAMPLE).unwrap();
        assert_eq!(config.nginx.slot, Some(slot("1.30")));
        assert_eq!(config.nginx.http_port, 80);
        assert_eq!(config.nginx.https_port, 443);
        assert_eq!(
            config.php_settings(slot("8.4")),
            PhpSettings {
                hold: true,
                ..PhpSettings::default()
            }
        );
    }

    #[test]
    fn instances_reads_as_min_and_max() {
        let config = AppConfig::parse("[php.\"8.4\"]\ninstances = 3\n").unwrap();
        let settings = config.php_settings(slot("8.4"));
        assert_eq!((settings.min, settings.max), (3, 3));
        let config = AppConfig::parse("[php.\"8.4\"]\ninstances = 3\nmax = 5\n").unwrap();
        let settings = config.php_settings(slot("8.4"));
        assert_eq!((settings.min, settings.max), (3, 5));
    }

    #[test]
    fn setting_a_pool_keeps_the_rest_of_the_file() {
        let change = PoolChange {
            min: Some(2),
            max: Some(4),
            ..PoolChange::default()
        };
        let (text, settings) = with_php_pool(DEFAULT_APP_TOML, slot("8.4"), change).unwrap();
        assert_eq!((settings.min, settings.max, settings.idle), (2, 4, 300));
        assert!(text.contains("# min = 1"), "{text}");
        assert!(
            text.ends_with("[php.\"8.4\"]\nmin = 2\nmax = 4\n"),
            "{text}"
        );
        assert_eq!(
            AppConfig::parse(&text).unwrap().php_settings(slot("8.4")),
            settings
        );

        let text = "[php.\"8.4\"]\ninstances = 3 # old\nmax_requests = 100\nidle = 60 # short\n";
        let change = PoolChange {
            idle: Some(120),
            run: Some(true),
            ..PoolChange::default()
        };
        let (text, settings) = with_php_pool(text, slot("8.4"), change).unwrap();
        assert_eq!(
            text,
            "[php.\"8.4\"]\nmax_requests = 100\nidle = 120 # short\nmin = 3\nmax = 3\nrun = true\n"
        );
        assert!(settings.run);
        assert_eq!(
            AppConfig::parse(&text)
                .unwrap()
                .php_run_slots()
                .collect::<Vec<_>>(),
            [slot("8.4")]
        );

        let too_many = PoolChange {
            min: Some(5),
            ..PoolChange::default()
        };
        let err = with_php_pool(&text, slot("8.4"), too_many).unwrap_err();
        assert_eq!(err.reason, ConfigReason::InvalidValue);
        assert_eq!(err.key.as_deref(), Some("php.\"8.4\".min"));
    }

    #[test]
    fn the_shim_defaults_sit_beside_the_version_sections() {
        let text = "[php]
default = \"8.4\"

[php.\"8.4\"]
max = 4

[composer]
default = \"2.2\"
";
        let config = AppConfig::parse(text).unwrap();
        assert_eq!(config.php_default, Some(slot("8.4")));
        assert_eq!(config.php_settings(slot("8.4")).max, 4);
        assert_eq!(config.composer_default, Some(slot("2.2")));
        let config = AppConfig::parse(
            "[composer]
default = \"2\"
",
        )
        .unwrap();
        assert_eq!(config.composer_default, Some(Slot::line(2)));
        assert_eq!(AppConfig::parse("").unwrap().php_default, None);

        for (bad, at) in [
            (
                "[php]
default = \"8\"
",
                "php.default",
            ),
            (
                "[php]
default = 8.4
",
                "php.default",
            ),
            (
                "[composer]
default = \"two\"
",
                "composer.default",
            ),
        ] {
            let err = AppConfig::parse(bad).unwrap_err();
            assert_eq!(err.reason, ConfigReason::InvalidValue, "{bad}");
            assert_eq!(err.key.as_deref(), Some(at), "{bad}");
        }
        let err = AppConfig::parse(
            "[composer]
slot = \"2\"
",
        )
        .unwrap_err();
        assert_eq!(err.reason, ConfigReason::UnknownKey);
        let err = AppConfig::parse(
            "[php]
default = \"8.4\"
[php.\"8.4\"]
maxx = 4
",
        )
        .unwrap_err();
        assert_eq!(err.reason, ConfigReason::UnknownKey);
        assert_eq!(err.key.as_deref(), Some("php.\"8.4\".maxx"));
        assert_eq!(err.line, Some(4));
    }

    #[test]
    fn the_php_default_is_written_and_removed() {
        let text = with_php_default(DEFAULT_APP_TOML, Some(slot("8.5"))).unwrap();
        assert!(text.contains("# default = \"8.4\""), "{text}");
        assert_eq!(
            AppConfig::parse(&text).unwrap().php_default,
            Some(slot("8.5"))
        );
        let text = with_php_default(
            "[php.\"8.4\"]
max = 4
",
            Some(slot("8.4")),
        )
        .unwrap();
        let config = AppConfig::parse(&text).unwrap();
        assert_eq!(config.php_default, Some(slot("8.4")), "{text}");
        assert_eq!(config.php_settings(slot("8.4")).max, 4);
        let text = with_php_default(&text, None).unwrap();
        assert_eq!(AppConfig::parse(&text).unwrap().php_default, None, "{text}");
        assert_eq!(text, "[php.\"8.4\"]\nmax = 4\n");
    }

    #[test]
    fn services_have_a_section_each() {
        let text = "[mysql.\"8.4\"]\nrun = true\nport = 15306\nhold = true\n\n[redis.\"8.12\"]\nport = 15379\n\n[mailpit]\nslot = \"1.34\"\nrun = true\nport = 11025\nweb_port = 18025\n\n[rustfs]\nconsole_port = 15091\n";
        let config = AppConfig::parse(text).unwrap();
        let mysql = config.service(Tool::Mysql, slot("8.4"));
        assert!(mysql.run && mysql.hold);
        assert_eq!(mysql.port, Some(15306));
        assert_eq!(
            config.service(Tool::Mysql, slot("9.7")),
            ServiceSettings::default()
        );
        assert_eq!(config.service(Tool::Redis, slot("8.12")).port, Some(15379));
        let mailpit = config.service(Tool::Mailpit, slot("1.0"));
        assert_eq!(mailpit.slot, Some(slot("1.34")));
        assert_eq!(
            (mailpit.port, mailpit.second_port),
            (Some(11025), Some(18025))
        );
        assert_eq!(
            config.service(Tool::Rustfs, slot("1.0")).second_port,
            Some(15091)
        );

        for (bad, at) in [
            (
                "[mysql.\"8.4\"]\nport = 15306\n[redis.\"8.12\"]\nport = 15306\n",
                "redis.\"8.12\".port",
            ),
            (
                "[mailpit]\nport = 18025\nweb_port = 18025\n",
                "mailpit.web_port",
            ),
            ("[mysql.\"8.4\"]\nport = 50000\n", "mysql.\"8.4\".port"),
            ("[mysql.\"8\"]\n", "mysql.8"),
        ] {
            let err = AppConfig::parse(bad).unwrap_err();
            assert_eq!(err.reason, ConfigReason::InvalidValue, "{bad}");
            assert_eq!(err.key.as_deref(), Some(at), "{bad}");
        }
        let err = AppConfig::parse("[rustfs]\nweb_port = 1\n").unwrap_err();
        assert_eq!(err.reason, ConfigReason::UnknownKey);
    }

    #[test]
    fn a_service_section_is_written_after_the_rest() {
        let change = ServiceChange {
            run: Some(true),
            port: Some(15306),
            ..ServiceChange::default()
        };
        let text = with_service(DEFAULT_APP_TOML, Tool::Mysql, slot("8.4"), change).unwrap();
        assert!(text.contains("# [mysql.\"8.4\"]"), "{text}");
        assert!(
            text.ends_with("[mysql.\"8.4\"]\nrun = true\nport = 15306\n"),
            "{text}"
        );
        let change = ServiceChange {
            port: Some(11025),
            second_port: Some(18025),
            ..ServiceChange::default()
        };
        let text = with_service(&text, Tool::Mailpit, slot("1.34"), change).unwrap();
        assert!(
            text.ends_with("[mailpit]\nport = 11025\nweb_port = 18025\n"),
            "{text}"
        );
        let off = ServiceChange {
            run: Some(false),
            ..ServiceChange::default()
        };
        let text = with_service(&text, Tool::Mysql, slot("8.4"), off).unwrap();
        assert!(
            !AppConfig::parse(&text)
                .unwrap()
                .service(Tool::Mysql, slot("8.4"))
                .run
        );
        let taken = ServiceChange {
            port: Some(15306),
            ..ServiceChange::default()
        };
        assert!(with_service(&text, Tool::Redis, slot("8.12"), taken).is_err());
    }

    #[test]
    fn everything_is_optional() {
        assert_eq!(AppConfig::parse("").unwrap(), AppConfig::default());
        assert_eq!(
            AppConfig::parse(DEFAULT_APP_TOML).unwrap(),
            AppConfig::default()
        );
        let config = AppConfig::parse("[php.\"8.3\"]\nmax_requests = 500\n").unwrap();
        assert_eq!(config.nginx.slot, None);
        assert_eq!(config.nginx.http_port, 80);
        assert_eq!(config.php_settings(slot("8.3")).max, 8);
        assert_eq!(config.php_settings(slot("8.3")).max_requests, 500);
        assert_eq!(config.php_settings(slot("7.4")), PhpSettings::default());
    }

    #[test]
    fn rejects_bad_values() {
        let bad = [
            "[nginx]\nhttp_port = 50000\n",
            "[nginx]\nhttp_port = 0\n",
            "[nginx]\nhttps_port = 60443\n",
            "[nginx]\nhttp_port = 8443\nhttps_port = 8443\n",
            "[php.\"8\"]\n",
            "[php.\"8.4\"]\ninstances = 0\n",
            "[php.\"8.4\"]\ninstances = 10\n",
            "[php.\"8.4\"]\nmin = 0\n",
            "[php.\"8.4\"]\nmax = 10\n",
            "[php.\"8.4\"]\nmin = 4\nmax = 3\n",
            "[php.\"8.4\"]\nidle = 0\n",
            "[php.\"8.10\"]\n",
        ];
        for text in bad {
            assert!(AppConfig::parse(text).is_err(), "should fail:\n{text}");
        }
    }

    fn problem(text: &str) -> (ConfigReason, Option<String>, Option<usize>, bool) {
        let err = AppConfig::parse(text).unwrap_err();
        (err.reason, err.key, err.line, err.parser_message.is_some())
    }

    #[test]
    fn errors_say_what_and_where() {
        let pool = "[nginx]\nslot = \"1.30\"\n[php.\"8.4\"]\nhold = false\n";
        let cases = [
            (
                "[nginx]\npath =\n".to_owned(),
                (ConfigReason::Syntax, None, Some(2), true),
            ),
            (
                "[nginx]\nslot = \"1.30\"\nport = 80\n".to_owned(),
                (ConfigReason::UnknownKey, Some("nginx.port"), Some(3), true),
            ),
            (
                "[nginx]\n\n[[site]]\nname = \"a\"\n".to_owned(),
                (ConfigReason::KeyRemoved, Some("site"), Some(3), false),
            ),
            (
                "[nginx]\npath = \"bin/nginx/1.30.8\"\n".to_owned(),
                (ConfigReason::KeyRemoved, Some("nginx.path"), Some(2), false),
            ),
            (
                "[nginx]\nslot = \"1\"\n".to_owned(),
                (
                    ConfigReason::InvalidValue,
                    Some("nginx.slot"),
                    Some(2),
                    true,
                ),
            ),
            (
                "[php.\"8.4\"]\npath = \"bin/php/8.4.27\"\n".to_owned(),
                (
                    ConfigReason::KeyRemoved,
                    Some("php.\"8.4\".path"),
                    Some(2),
                    false,
                ),
            ),
            (
                format!("{pool}instances = \"three\"\n"),
                (
                    ConfigReason::InvalidValue,
                    Some("php.\"8.4\".instances"),
                    Some(5),
                    true,
                ),
            ),
            (
                format!("{pool}instances = 11\n"),
                (
                    ConfigReason::InvalidValue,
                    Some("php.\"8.4\".instances"),
                    Some(5),
                    false,
                ),
            ),
            (
                "[nginx]\nslot = \"1.30\"\nhttp_port = 50000\n".to_owned(),
                (
                    ConfigReason::InvalidValue,
                    Some("nginx.http_port"),
                    Some(3),
                    false,
                ),
            ),
        ];
        for (text, (reason, key, line, from_parser)) in cases {
            assert_eq!(
                problem(&text),
                (reason, key.map(str::to_owned), line, from_parser),
                "{text}"
            );
        }
    }

    #[test]
    fn choosing_the_nginx_slot_keeps_the_rest_of_the_file() {
        let text = with_nginx_slot(DEFAULT_APP_TOML, Some(slot("1.31"))).unwrap();
        assert_eq!(
            AppConfig::parse(&text).unwrap().nginx.slot,
            Some(slot("1.31"))
        );
        assert!(text.contains("# http_port = 80"), "{text}");
        assert!(text.contains("# [php.\"8.4\"]"), "{text}");
        assert_eq!(with_nginx_slot(&text, None).unwrap(), DEFAULT_APP_TOML);

        let text = "[nginx]\nslot = \"1.30\" # pinned\nhttp_port = 8080\n";
        assert_eq!(
            with_nginx_slot(text, Some(slot("1.31"))).unwrap(),
            "[nginx]\nslot = \"1.31\" # pinned\nhttp_port = 8080\n"
        );
        assert_eq!(
            with_nginx_slot(text, None).unwrap(),
            "[nginx]\nhttp_port = 8080\n"
        );

        let php = "[php.\"8.4\"]\nhold = true\n";
        assert_eq!(with_nginx_slot(php, None).unwrap(), php);
        let text = with_nginx_slot(php, Some(slot("1.30"))).unwrap();
        let config = AppConfig::parse(&text).unwrap();
        assert_eq!(config.nginx.slot, Some(slot("1.30")));
        assert!(config.php_settings(slot("8.4")).hold);

        assert!(with_nginx_slot("[nginx", Some(slot("1.30"))).is_err());
    }
}
