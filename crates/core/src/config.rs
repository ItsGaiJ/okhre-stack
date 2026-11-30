// SPDX-License-Identifier: GPL-3.0-or-later

//! `etc/app.toml`. Phase 0 reads `[nginx]` and `[php."X.Y"]`; `[[site]]` is
//! read from Task 2 on and ignored until then.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;

use crate::ports::{self, DYNAMIC_RANGE_START, MAX_POOL_INSTANCES};
use crate::version::{Slot, VersionError};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("app.toml is not valid TOML: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("[php.\"{key}\"]: {source}")]
    Slot { key: String, source: VersionError },
    #[error("[php.\"{slot}\"]: {source}")]
    Port {
        slot: Slot,
        source: ports::PortError,
    },
    #[error("[php.\"{slot}\"]: instances must be 1..={MAX_POOL_INSTANCES}, got {instances}")]
    Instances { slot: Slot, instances: u8 },
    #[error("[nginx] http_port {0} is not allowed: use 1..{DYNAMIC_RANGE_START}")]
    HttpPort(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub nginx: NginxConfig,
    /// Sorted by slot.
    pub php: Vec<PhpPool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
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

#[derive(Deserialize)]
struct RawConfig {
    nginx: NginxConfig,
    #[serde(default)]
    php: BTreeMap<String, RawPhp>,
}

#[derive(Deserialize)]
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

impl AppConfig {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let raw: RawConfig = toml::from_str(text)?;

        let port = raw.nginx.http_port;
        if port == 0 || port >= DYNAMIC_RANGE_START {
            return Err(ConfigError::HttpPort(port));
        }

        let mut php = Vec::with_capacity(raw.php.len());
        for (key, pool) in raw.php {
            let slot: Slot = key
                .parse()
                .map_err(|source| ConfigError::Slot { key, source })?;
            if !(1..=MAX_POOL_INSTANCES).contains(&pool.instances) {
                return Err(ConfigError::Instances {
                    slot,
                    instances: pool.instances,
                });
            }
            ports::php_pool_port(slot, 1).map_err(|source| ConfigError::Port { slot, source })?;
            php.push(PhpPool {
                slot,
                path: pool.path,
                instances: pool.instances,
                max_requests: pool.max_requests,
            });
        }
        php.sort_by_key(|pool| pool.slot);

        Ok(AppConfig {
            nginx: raw.nginx,
            php,
        })
    }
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
}
