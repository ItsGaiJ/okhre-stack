// SPDX-License-Identifier: GPL-3.0-or-later

//! The PATH shim: `bin/shim/php.exe` and `composer.exe`, copies of the
//! `okhre-shim.exe` next to the agent, and its entry in the user's `Path`.

use std::path::{Path, PathBuf};

use anyhow::Context;
use okhre_core::layout::Layout;
use okhre_core::shim::{self, SHIMMED};
use okhre_core::version::Slot;
use okhre_platform::env::{self, PathValue};
use okhre_proto as proto;

const SHIM_EXE: &str = "okhre-shim.exe";

/// Copies the shim into `bin/shim/` under each name when a copy is missing
/// or differs. A copy a terminal is running cannot be replaced: it is
/// renamed aside, and deleted at a later start.
pub fn install(layout: &Layout) -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("cannot locate the agent executable")?;
    let source = exe.with_file_name(SHIM_EXE);
    let shim = match std::fs::read(&source) {
        Ok(bytes) => bytes,
        Err(err) => {
            tracing::warn!(path = %source.display(), %err, "shim_missing");
            return Ok(());
        }
    };
    let dir = layout.shim_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    remove_aside(&dir);
    for name in SHIMMED {
        let target = dir.join(format!("{name}.exe"));
        if std::fs::read(&target).is_ok_and(|bytes| bytes == shim) {
            continue;
        }
        if target.exists() && std::fs::remove_file(&target).is_err() {
            let aside = dir.join(format!("{name}.{}.old", std::process::id()));
            std::fs::rename(&target, &aside)
                .with_context(|| format!("cannot replace {} (in use)", target.display()))?;
        }
        let partial = dir.join(format!("{name}.exe.partial"));
        std::fs::write(&partial, &shim)
            .with_context(|| format!("cannot write {}", partial.display()))?;
        std::fs::rename(&partial, &target)
            .with_context(|| format!("cannot write {}", target.display()))?;
        tracing::info!(path = %target.display(), "shim_installed");
    }
    Ok(())
}

fn remove_aside(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext == "old" || ext == "partial")
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// `<root>\bin\shim`, as it goes in the user's `Path`.
fn entry(layout: &Layout) -> String {
    layout.shim_dir().to_string_lossy().replace('/', "\\")
}

/// Whether the shim is in the user's `Path` and first, and what a terminal
/// would find before it. Blocking: reads the registry.
pub fn status(layout: &Layout, php_default: Option<Slot>) -> anyhow::Result<proto::ShimInfo> {
    let folder = entry(layout);
    let user = env::user_path()?
        .map(|value| value.text)
        .unwrap_or_default();
    let position = shim::path_position(&user, &folder);
    let shadowed = match position {
        Some(position) => {
            let machine = env::machine_path()
                .map(|value| value.text)
                .unwrap_or_default();
            let before: Vec<String> = machine
                .split(';')
                .chain(user.split(';').take(position))
                .map(|folder| shim::expand_vars(folder, |name| std::env::var(name).ok()))
                .collect();
            shim::shadows(&before, Path::is_file)
                .into_iter()
                .map(|(name, path)| proto::Shadow {
                    name: name.to_owned(),
                    path: path.to_string_lossy().into_owned(),
                })
                .collect()
        }
        None => Vec::new(),
    };
    let dir = layout.shim_dir();
    Ok(proto::ShimInfo {
        on: position.is_some(),
        first: position == Some(0),
        folder,
        root: layout.root().to_string_lossy().into_owned(),
        ready: SHIMMED
            .iter()
            .all(|name| dir.join(format!("{name}.exe")).is_file()),
        shadowed,
        php_default: php_default.map(|slot| slot.to_string()),
    })
}

/// Puts the shim first in the user's `Path`, or takes it out, and tells
/// Explorer so new terminals see it. Nothing else in the value changes.
/// Blocking.
pub fn set(layout: &Layout, on: bool) -> anyhow::Result<()> {
    let folder = entry(layout);
    if on {
        let missing: Vec<PathBuf> = SHIMMED
            .iter()
            .map(|name| layout.shim_dir().join(format!("{name}.exe")))
            .filter(|path| !path.is_file())
            .collect();
        if let Some(path) = missing.first() {
            return Err(crate::error::AgentError::BinaryNotFound {
                path: path.to_string_lossy().into_owned(),
            }
            .into());
        }
    }
    let current = env::user_path()?;
    let text = current
        .as_ref()
        .map(|value| value.text.as_str())
        .unwrap_or_default();
    let changed = if on {
        shim::path_with_first(text, &folder)
    } else {
        shim::path_without(text, &folder)
    };
    if current.as_ref().map(|value| value.text.as_str()) == Some(changed.as_str()) {
        return Ok(());
    }
    // Taking out the only entry deletes the value: `on` created it.
    let value = (!changed.is_empty()).then(|| PathValue {
        text: changed,
        expand: current.as_ref().is_none_or(|value| value.expand),
    });
    env::set_user_path(value.as_ref())?;
    tracing::info!(on, %folder, "shim_path_set");
    env::announce_environment_change();
    Ok(())
}
