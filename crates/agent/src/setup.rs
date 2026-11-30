// SPDX-License-Identifier: GPL-3.0-or-later

//! Files and folders the agent creates under the root before starting services.

use anyhow::{Context, anyhow};
use ochre_core::config::{AppConfig, PhpPool};
use ochre_core::layout::{Layout, forward_slashes};
use ochre_core::php_ini;

/// Creates missing folders and each slot's php.ini. Safe to run again.
pub fn prepare(layout: &Layout, config: &AppConfig) -> anyhow::Result<()> {
    let slots: Vec<_> = config.php.iter().map(|pool| pool.slot).collect();
    for dir in layout.folders(&slots) {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
    }
    for pool in &config.php {
        ensure_php_ini(layout, pool)?;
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
    let text = php_ini::from_development(&template, &forward_slashes(&ext_dir), opcache);
    std::fs::write(&ini, text).with_context(|| format!("cannot write {}", ini.display()))?;
    tracing::info!(path = %ini.display(), "created php.ini");
    Ok(())
}
