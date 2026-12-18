// SPDX-License-Identifier: GPL-3.0-or-later

//! Files and folders the agent creates under the root before starting services.

use std::path::Path;

use anyhow::{Context, anyhow};
use okhre_core::config::{AppConfig, ConfigError, DEFAULT_APP_TOML, PhpPool};
use okhre_core::layout::{Layout, forward_slashes};
use okhre_core::service::ServiceSpec;
use okhre_core::version::Slot;
use okhre_core::{php_ini, plan, xdebug};

use crate::error::AgentError;

/// Reads and checks `etc/app.toml`; every problem is a `config_invalid`.
pub fn load_config(layout: &Layout) -> Result<AppConfig, AgentError> {
    let text = read_config(layout)?;
    AppConfig::parse(&text).map_err(|problem| config_invalid(layout, problem))
}

/// The text of `etc/app.toml`.
pub fn read_config(layout: &Layout) -> Result<String, AgentError> {
    std::fs::read_to_string(layout.app_toml()).map_err(|err| {
        config_invalid(
            layout,
            if err.kind() == std::io::ErrorKind::NotFound {
                ConfigError::missing()
            } else {
                ConfigError::unreadable(&err)
            },
        )
    })
}

pub fn config_invalid(layout: &Layout, problem: ConfigError) -> AgentError {
    AgentError::ConfigInvalid {
        file: layout.app_toml().display().to_string(),
        problem,
    }
}

/// On a fresh root, writes the commented default `app.toml` first.
pub fn load_or_create_config(layout: &Layout) -> anyhow::Result<AppConfig> {
    let path = layout.app_toml();
    if !path.exists() {
        write_atomically(&path, DEFAULT_APP_TOML.as_bytes())?;
        tracing::info!(path = %path.display(), "created the default app.toml");
    }
    Ok(load_config(layout)?)
}

/// Creates missing folders, each pool's php.ini and its `00-okhre.ini`.
/// Safe to run again.
pub fn prepare(layout: &Layout, pools: &[PhpPool]) -> anyhow::Result<()> {
    let slots: Vec<_> = pools.iter().map(|pool| pool.slot).collect();
    for dir in layout.folders(&slots) {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
    }
    for pool in pools {
        ensure_php_ini(layout, pool)?;
        write_okhre_ini(layout, pool)?;
        write_xdebug_ini(layout, pool)?;
    }
    Ok(())
}

/// Creates the slot's php.ini from the build's `php.ini-development` the first
/// time; an existing file is the user's and is left alone.
pub fn ensure_php_ini(layout: &Layout, pool: &PhpPool) -> anyhow::Result<()> {
    let ini = layout.php_ini(pool.slot);
    if ini.exists() {
        return Ok(());
    }
    let php_dir = layout.resolve(&pool.path);
    let template_path = php_dir.join("php.ini-development");
    let template = std::fs::read_to_string(&template_path).map_err(|err| {
        anyhow!(
            "php_ini_template_missing: {}: {err}",
            template_path.display()
        )
    })?;
    let ext_dir = php_dir.join("ext");
    // PHP 8.5 builds OPcache in and ships no DLL; loading it again would fail.
    let opcache = ext_dir.join("php_opcache.dll").is_file();
    let available = extension_dlls(&ext_dir);
    let text =
        php_ini::from_development(&template, &forward_slashes(&ext_dir), opcache, &available);
    std::fs::write(&ini, text).with_context(|| format!("cannot write {}", ini.display()))?;
    tracing::info!(path = %ini.display(), "created php.ini");
    Ok(())
}

/// `curl` for `ext/php_curl.dll`; empty when the folder cannot be read.
fn extension_dlls(ext_dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(ext_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            let stem = name.strip_prefix("php_")?.strip_suffix(".dll")?;
            Some(stem.to_owned())
        })
        .collect()
}

/// Points `extension_dir` at the active patch and the temp folders into the
/// root; written only when it changes.
fn write_okhre_ini(layout: &Layout, pool: &PhpPool) -> anyhow::Result<()> {
    let path = layout.php_okhre_ini(pool.slot);
    let ext_dir = layout.resolve(&pool.path).join("ext");
    let text = php_ini::okhre_ini(&forward_slashes(&ext_dir), layout, pool.slot);
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    write_atomically(&path, text.as_bytes())?;
    tracing::info!(path = %path.display(), "wrote 00-okhre.ini");
    Ok(())
}

/// `50-xdebug.ini` while Xdebug is on and its DLL is there; removed otherwise.
fn write_xdebug_ini(layout: &Layout, pool: &PhpPool) -> anyhow::Result<()> {
    let path = layout.php_xdebug_ini(pool.slot);
    match &pool.xdebug {
        Some(dll) if dll.is_file() => {
            let text = xdebug::ini(pool.slot, &forward_slashes(dll));
            write_if_changed(&path, &text)
        }
        wanted => {
            if let Some(dll) = wanted {
                tracing::warn!(dll = %dll.display(), "xdebug is on but its dll is missing");
            }
            match std::fs::remove_file(&path) {
                Ok(()) => {
                    tracing::info!(path = %path.display(), "removed 50-xdebug.ini");
                    Ok(())
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(err).with_context(|| format!("cannot remove {}", path.display())),
            }
        }
    }
}

/// A MySQL slot's files before its service is made: `my.ini` the first
/// time, `conf.d/00-okhre.cnf` for its build and port, its temp folder, and
/// the statements its first start runs.
pub fn write_mysql_files(layout: &Layout, slot: Slot, spec: &ServiceSpec) -> anyhow::Result<()> {
    let ini = layout.mysql_ini(slot);
    if !ini.exists() {
        write_atomically(&ini, plan::mysql_my_ini(slot).as_bytes())?;
        tracing::info!(path = %ini.display(), "created my.ini");
    }
    let basedir = spec
        .exe
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| anyhow!("{} is not in a bin folder", spec.exe.display()))?;
    let temp = layout.mysql_temp_dir(slot);
    std::fs::create_dir_all(&temp).with_context(|| format!("cannot create {}", temp.display()))?;
    let cnf = plan::mysql_okhre_cnf(layout, slot, basedir, spec.port);
    write_if_changed(&layout.mysql_okhre_cnf(slot), &cnf)?;
    write_if_changed(&layout.mysql_init_sql(slot), plan::MYSQL_INIT_SQL)
}

/// A Redis slot's files before its service is made: `redis.conf` the first
/// time, and `00-okhre.conf` for its port.
pub fn write_redis_files(layout: &Layout, slot: Slot, spec: &ServiceSpec) -> anyhow::Result<()> {
    let conf = layout.redis_conf(slot);
    if !conf.exists() {
        write_atomically(&conf, plan::redis_user_conf(slot).as_bytes())?;
        tracing::info!(path = %conf.display(), "created redis.conf");
    }
    let okhre = plan::redis_okhre_conf(layout, slot, spec.port);
    write_if_changed(&layout.redis_okhre_conf(slot), &okhre)
}

/// The folders RustFS is told to write in, besides its data folder.
pub fn create_rustfs_dirs(layout: &Layout) -> anyhow::Result<()> {
    for dir in [layout.rustfs_log_dir(), layout.rustfs_events_dir()] {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
    }
    Ok(())
}

fn write_if_changed(path: &Path, text: &str) -> anyhow::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    write_atomically(path, text.as_bytes())?;
    tracing::info!(path = %path.display(), "wrote");
    Ok(())
}

/// Through a `.tmp` file, so a crash never leaves half a file.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    std::fs::write(&tmp, bytes).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("cannot write {}", path.display()))
}
