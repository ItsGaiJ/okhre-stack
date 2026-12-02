// SPDX-License-Identifier: GPL-3.0-or-later

//! `etc/app.toml`: `[nginx]`, `[php."X.Y"]` settings and `[[site]]` entries.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

use serde::Deserialize;
use toml_edit::{Document, Item, Table};

use crate::ports::{self, DYNAMIC_RANGE_START, MAX_POOL_INSTANCES};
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
/// `php."8.4".instances` or `site[2].domain` (counting from 1); `line` too.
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

    fn new(reason: ConfigReason, explanation: impl Into<String>) -> Self {
        ConfigError {
            reason,
            key: None,
            line: None,
            parser_message: None,
            explanation: explanation.into(),
        }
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
enum Step {
    Key(String),
    Index(usize),
}

fn key(name: &str) -> Step {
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

# A section per PHP version, only to change its defaults:
# [php."8.4"]
# instances = 3           # php-cgi processes behind nginx
# max_requests = 0        # requests before a php-cgi process is replaced; 0: never
# hold = false            # true: `ochre php update` leaves this version alone

# The sites nginx serves; a site's PHP version runs while a site uses it.
# [[site]]
# name   = "myapp"
# root   = "D:/projects/myapp/public"
# domain = "localhost"
# php    = "8.4"
"#;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppConfig {
    pub nginx: NginxConfig,
    /// Only the slots with a `[php."X.Y"]` section; see [`AppConfig::php_settings`].
    pub php: BTreeMap<Slot, PhpSettings>,
    pub sites: Vec<Site>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NginxConfig {
    /// The installed nginx slot to run; None: the highest installed one.
    #[serde(default)]
    pub slot: Option<Slot>,
    #[serde(default = "default_http_port")]
    pub http_port: u16,
}

impl Default for NginxConfig {
    fn default() -> Self {
        NginxConfig {
            slot: None,
            http_port: default_http_port(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhpSettings {
    #[serde(default = "default_instances")]
    pub instances: u8,
    /// `PHP_FCGI_MAX_REQUESTS`; 0 means php-cgi never exits on its own.
    #[serde(default)]
    pub max_requests: u32,
    /// `update` refuses to change the slot.
    #[serde(default)]
    pub hold: bool,
}

impl Default for PhpSettings {
    fn default() -> Self {
        PhpSettings {
            instances: default_instances(),
            max_requests: 0,
            hold: false,
        }
    }
}

/// A pool as it runs: a slot's settings and the folder of its active patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhpPool {
    pub slot: Slot,
    pub path: PathBuf,
    pub instances: u8,
    pub max_requests: u32,
}

/// One project served by nginx. `name` doubles as its config file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub name: String,
    /// Relative paths are resolved against the root folder.
    pub root: PathBuf,
    pub domain: String,
    pub php: Slot,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    nginx: NginxConfig,
    #[serde(default)]
    php: BTreeMap<String, PhpSettings>,
    #[serde(default)]
    site: Vec<RawSite>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSite {
    name: String,
    root: PathBuf,
    domain: String,
    php: String,
}

fn default_http_port() -> u16 {
    80
}

fn default_instances() -> u8 {
    3
}

/// Builds errors that point into one parsed file.
struct Locator<'a> {
    text: &'a str,
    doc: &'a Table,
}

impl Locator<'_> {
    fn invalid(&self, path: &[Step], explanation: impl Into<String>) -> ConfigError {
        self.problem(ConfigReason::InvalidValue, path, explanation)
    }

    fn problem(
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

    fn serde_error(&self, err: &toml::de::Error) -> ConfigError {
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

impl AppConfig {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let doc = Document::parse(text).map_err(|err| {
            let mut problem = ConfigError::new(ConfigReason::Syntax, err.message());
            problem.line = err.span().map(|span| line_at(text, span.start));
            problem.parser_message = Some(err.message().to_owned());
            problem
        })?;
        let at = Locator {
            text,
            doc: doc.as_table(),
        };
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

        let port = raw.nginx.http_port;
        if port == 0 || port >= DYNAMIC_RANGE_START {
            return Err(at.invalid(
                &[key("nginx"), key("http_port")],
                format!("{port} is not allowed: use 1..{DYNAMIC_RANGE_START}"),
            ));
        }

        let mut php = BTreeMap::new();
        for (name, settings) in raw.php {
            let slot: Slot = name
                .parse()
                .map_err(|err| at.invalid(&[key("php"), key(&name)], format!("{err}")))?;
            if !(1..=MAX_POOL_INSTANCES).contains(&settings.instances) {
                return Err(at.invalid(
                    &[key("php"), key(&name), key("instances")],
                    format!("use 1..={MAX_POOL_INSTANCES}, got {}", settings.instances),
                ));
            }
            ports::php_pool_port(slot, 1)
                .map_err(|err| at.invalid(&[key("php"), key(&name)], format!("{err}")))?;
            php.insert(slot, settings);
        }

        let mut sites: Vec<Site> = Vec::with_capacity(raw.site.len());
        for (index, site) in raw.site.into_iter().enumerate() {
            let field = |name: &str| [key("site"), Step::Index(index), key(name)];
            if !valid_site_name(&site.name) {
                return Err(at.invalid(
                    &field("name"),
                    "use 1-64 characters a-z, 0-9 and '-', starting with a letter or digit",
                ));
            }
            if sites.iter().any(|s| s.name == site.name) {
                return Err(at.invalid(&field("name"), "used twice"));
            }
            if !valid_domain(&site.domain) {
                return Err(at.invalid(&field("domain"), "may only contain a-z, 0-9, '.' and '-'"));
            }
            let slot = site
                .php
                .parse::<Slot>()
                .map_err(|err| at.invalid(&field("php"), format!("{err}")))?;
            ports::php_pool_port(slot, 1)
                .map_err(|err| at.invalid(&field("php"), format!("{err}")))?;
            sites.push(Site {
                name: site.name,
                root: site.root,
                domain: site.domain,
                php: slot,
            });
        }

        Ok(AppConfig {
            nginx: raw.nginx,
            php,
            sites,
        })
    }
}

impl AppConfig {
    /// A slot's settings: its `[php."X.Y"]` section, else the defaults.
    pub fn php_settings(&self, slot: Slot) -> PhpSettings {
        self.php.get(&slot).copied().unwrap_or_default()
    }

    /// The PHP slots the sites use, each once, in order.
    pub fn php_slots(&self) -> Vec<Slot> {
        let mut slots: Vec<Slot> = self.sites.iter().map(|site| site.php).collect();
        slots.sort();
        slots.dedup();
        slots
    }
}

fn valid_site_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0] != b'-'
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

fn valid_domain(domain: &str) -> bool {
    !domain.is_empty()
        && domain
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC_EXAMPLE: &str = r#"
        [nginx]
        slot = "1.30"
        http_port = 80

        [php."8.4"]
        instances = 3
        max_requests = 0
        hold = true

        [[site]]
        name   = "spike"
        root   = "D:/ochre-spike/www"
        domain = "localhost"
        php    = "8.4"
    "#;

    fn slot(text: &str) -> Slot {
        text.parse().unwrap()
    }

    #[test]
    fn parses_the_spec_example() {
        let config = AppConfig::parse(SPEC_EXAMPLE).unwrap();
        assert_eq!(config.nginx.slot, Some(slot("1.30")));
        assert_eq!(config.nginx.http_port, 80);
        assert_eq!(
            config.php_settings(slot("8.4")),
            PhpSettings {
                instances: 3,
                max_requests: 0,
                hold: true,
            }
        );
        assert_eq!(
            config.sites,
            vec![Site {
                name: "spike".to_owned(),
                root: PathBuf::from("D:/ochre-spike/www"),
                domain: "localhost".to_owned(),
                php: slot("8.4"),
            }]
        );
        assert_eq!(config.php_slots(), vec![slot("8.4")]);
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
        assert_eq!(config.php_settings(slot("8.3")).instances, 3);
        assert_eq!(config.php_settings(slot("8.3")).max_requests, 500);
        assert_eq!(config.php_settings(slot("7.4")), PhpSettings::default());
    }

    #[test]
    fn rejects_bad_values() {
        let bad = [
            "[nginx]\nhttp_port = 50000\n",
            "[nginx]\nhttp_port = 0\n",
            "[php.\"8\"]\n",
            "[php.\"8.4\"]\ninstances = 0\n",
            "[php.\"8.4\"]\ninstances = 11\n",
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
                "[[site]]\nname = \"a\"\nroot = \"w\"\nphp = \"8.4\"\n".to_owned(),
                (
                    ConfigReason::MissingKey,
                    Some("site[1].domain"),
                    Some(1),
                    true,
                ),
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
            (
                format!(
                    "{pool}[[site]]\nname = \"a\"\nroot = \"w\"\ndomain = \"a.test\"\nphp = \"8.4\"\n\
                     [[site]]\nname = \"b\"\nroot = \"w\"\ndomain = \"B.test\"\nphp = \"8.4\"\n"
                ),
                (
                    ConfigReason::InvalidValue,
                    Some("site[2].domain"),
                    Some(13),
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
    fn rejects_bad_sites() {
        let site = |name: &str, domain: &str, php: &str| {
            format!(
                "[[site]]\nname = \"{name}\"\nroot = \"w\"\ndomain = \"{domain}\"\nphp = \"{php}\"\n"
            )
        };
        // A site may name a version that is not installed yet.
        assert!(AppConfig::parse(&site("a-1", "a.test", "8.3")).is_ok());
        let bad = [
            site("", "a.test", "8.4"),
            site("-a", "a.test", "8.4"),
            site("My Site", "a.test", "8.4"),
            site("../x", "a.test", "8.4"),
            site("a", "A.test", "8.4"),
            site("a", "a.test;", "8.4"),
            site("a", "a.test", "8.10"),
            site("a", "a.test", "eight"),
            site("a", "a.test", "8.4") + &site("a", "b.test", "8.4"),
        ];
        for text in bad {
            assert!(AppConfig::parse(&text).is_err(), "should fail:\n{text}");
        }
    }
}
