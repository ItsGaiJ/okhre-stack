// SPDX-License-Identifier: GPL-3.0-or-later

//! `etc/app.toml`: `[nginx]`, `[php."X.Y"]` pools and `[[site]]` entries.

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub nginx: NginxConfig,
    /// Sorted by slot.
    pub php: Vec<PhpPool>,
    pub sites: Vec<Site>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NginxConfig {
    /// Relative paths are resolved against the root folder.
    pub path: PathBuf,
    #[serde(default = "default_http_port")]
    pub http_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhpPool {
    pub slot: Slot,
    pub path: PathBuf,
    pub instances: u8,
    /// `PHP_FCGI_MAX_REQUESTS`; 0 means php-cgi never exits on its own.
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
    nginx: NginxConfig,
    #[serde(default)]
    php: BTreeMap<String, RawPhp>,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPhp {
    path: PathBuf,
    #[serde(default = "default_instances")]
    instances: u8,
    #[serde(default)]
    max_requests: u32,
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
        let mut err = ConfigError::new(ConfigReason::InvalidValue, explanation);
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
        let raw: RawConfig = toml::from_str(text).map_err(|err| at.serde_error(&err))?;

        let port = raw.nginx.http_port;
        if port == 0 || port >= DYNAMIC_RANGE_START {
            return Err(at.invalid(
                &[key("nginx"), key("http_port")],
                format!("{port} is not allowed: use 1..{DYNAMIC_RANGE_START}"),
            ));
        }

        let mut php = Vec::with_capacity(raw.php.len());
        for (name, pool) in raw.php {
            let slot: Slot = name
                .parse()
                .map_err(|err| at.invalid(&[key("php"), key(&name)], format!("{err}")))?;
            if !(1..=MAX_POOL_INSTANCES).contains(&pool.instances) {
                return Err(at.invalid(
                    &[key("php"), key(&name), key("instances")],
                    format!("use 1..={MAX_POOL_INSTANCES}, got {}", pool.instances),
                ));
            }
            ports::php_pool_port(slot, 1)
                .map_err(|err| at.invalid(&[key("php"), key(&name)], format!("{err}")))?;
            php.push(PhpPool {
                slot,
                path: pool.path,
                instances: pool.instances,
                max_requests: pool.max_requests,
            });
        }
        php.sort_by_key(|pool| pool.slot);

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
            let slot = match site.php.parse::<Slot>() {
                Ok(slot) if php.iter().any(|pool| pool.slot == slot) => slot,
                _ => return Err(at.invalid(&field("php"), "no [php] pool for this version")),
            };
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
        path = "bin/nginx/1.28.0"
        http_port = 80

        [php."8.4"]
        path = "bin/php/8.4.27"
        instances = 3
        max_requests = 0

        [[site]]
        name   = "spike"
        root   = "D:/ochre-spike/www"
        domain = "localhost"
        php    = "8.4"
    "#;

    #[test]
    fn parses_the_spec_example() {
        let config = AppConfig::parse(SPEC_EXAMPLE).unwrap();
        assert_eq!(config.nginx.path, PathBuf::from("bin/nginx/1.28.0"));
        assert_eq!(config.nginx.http_port, 80);
        assert_eq!(
            config.php,
            vec![PhpPool {
                slot: Slot { major: 8, minor: 4 },
                path: PathBuf::from("bin/php/8.4.27"),
                instances: 3,
                max_requests: 0,
            }]
        );
        assert_eq!(
            config.sites,
            vec![Site {
                name: "spike".to_owned(),
                root: PathBuf::from("D:/ochre-spike/www"),
                domain: "localhost".to_owned(),
                php: Slot { major: 8, minor: 4 },
            }]
        );
    }

    #[test]
    fn applies_defaults() {
        let config = AppConfig::parse(
            "[nginx]\npath = \"n\"\n[php.\"8.3\"]\npath = \"p\"\n[php.\"7.4\"]\npath = \"q\"\n",
        )
        .unwrap();
        assert_eq!(config.nginx.http_port, 80);
        assert_eq!(config.php[0].slot.to_string(), "7.4");
        assert_eq!(config.php[1].instances, 3);
        assert_eq!(config.php[1].max_requests, 0);
    }

    #[test]
    fn rejects_bad_values() {
        let bad = [
            "[nginx]\npath = \"n\"\nhttp_port = 50000\n",
            "[nginx]\npath = \"n\"\nhttp_port = 0\n",
            "[nginx]\npath = \"n\"\n[php.\"8\"]\npath = \"p\"\n",
            "[nginx]\npath = \"n\"\n[php.\"8.4\"]\npath = \"p\"\ninstances = 0\n",
            "[nginx]\npath = \"n\"\n[php.\"8.4\"]\npath = \"p\"\ninstances = 11\n",
            "[nginx]\npath = \"n\"\n[php.\"8.10\"]\npath = \"p\"\n",
            "[php.\"8.4\"]\npath = \"p\"\n",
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
        let pool = "[nginx]\npath = \"n\"\n[php.\"8.4\"]\npath = \"p\"\n";
        let cases = [
            (
                "[nginx]\npath =\n".to_owned(),
                (ConfigReason::Syntax, None, Some(2), true),
            ),
            (
                "[nginx]\npath = \"n\"\nport = 80\n".to_owned(),
                (ConfigReason::UnknownKey, Some("nginx.port"), Some(3), true),
            ),
            (
                "[nginx]\nhttp_port = 80\n".to_owned(),
                (ConfigReason::MissingKey, Some("nginx.path"), Some(1), true),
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
                "[nginx]\npath = \"n\"\nhttp_port = 50000\n".to_owned(),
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
        let pool = "[nginx]\npath = \"n\"\n[php.\"8.4\"]\npath = \"p\"\n";
        let site = |name: &str, domain: &str, php: &str| {
            format!(
                "[[site]]\nname = \"{name}\"\nroot = \"w\"\ndomain = \"{domain}\"\nphp = \"{php}\"\n"
            )
        };
        assert!(AppConfig::parse(&format!("{pool}{}", site("a-1", "a.test", "8.4"))).is_ok());
        let bad = [
            site("", "a.test", "8.4"),
            site("-a", "a.test", "8.4"),
            site("My Site", "a.test", "8.4"),
            site("../x", "a.test", "8.4"),
            site("a", "A.test", "8.4"),
            site("a", "a.test;", "8.4"),
            site("a", "a.test", "8.3"),
            site("a", "a.test", "eight"),
            site("a", "a.test", "8.4") + &site("a", "b.test", "8.4"),
        ];
        for sites in bad {
            let text = format!("{pool}{sites}");
            assert!(AppConfig::parse(&text).is_err(), "should fail:\n{text}");
        }
    }
}
