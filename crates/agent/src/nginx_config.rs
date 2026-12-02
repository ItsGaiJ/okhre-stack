// SPDX-License-Identifier: GPL-3.0-or-later

//! Safe nginx config changes: stage, `nginx -t`, swap folders, reload.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use ochre_core::layout::Layout;
use ochre_core::nginx::ConfFile;
use ochre_core::plan;

use crate::process::Spawner;

const NGINX_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub enum NginxError {
    /// The running config is untouched; `output` is what `nginx -t` printed.
    #[error("nginx_config_invalid: {output}")]
    ConfigInvalid { output: String },
    /// The new config is in place but the running nginx did not take it.
    #[error("nginx_reload_failed: {output}")]
    ReloadFailed { output: String },
    #[error("cannot update {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

/// Replaces `etc/nginx` with `files` once `nginx -t` accepts them, then asks
/// the running nginx to reload when `reload` is true.
pub async fn apply(
    layout: &Layout,
    spawner: Spawner,
    exe: &Path,
    files: &[ConfFile],
    reload: bool,
) -> Result<(), NginxError> {
    let staging = layout.nginx_staging_dir();
    remove_dir_if_present(&staging)?;
    for file in files {
        let path = staging.join(&file.rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| io_error(parent, source))?;
        }
        std::fs::write(&path, &file.text).map_err(|source| io_error(&path, source))?;
    }
    // nginx includes `upstreams/*.conf` and `projects/*.conf`; keep both
    // folders even when empty so the includes always resolve.
    for dir in ["upstreams", "projects"] {
        let path = staging.join(dir);
        std::fs::create_dir_all(&path).map_err(|source| io_error(&path, source))?;
    }

    if let Err(output) = run(layout, spawner, exe, &plan::nginx_test_args(layout)).await {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(NginxError::ConfigInvalid { output });
    }

    swap_in(layout)?;
    if reload
        && let Err(output) = run(
            layout,
            spawner,
            exe,
            &plan::nginx_signal_args(layout, "reload"),
        )
        .await
    {
        return Err(NginxError::ReloadFailed { output });
    }
    Ok(())
}

/// `etc/nginx` → `etc/nginx.prev`, `etc/nginx.staging` → `etc/nginx`. Puts
/// the old folder back if the second rename fails.
fn swap_in(layout: &Layout) -> Result<(), NginxError> {
    let live = layout.nginx_conf_dir();
    let staging = layout.nginx_staging_dir();
    let prev = layout.nginx_prev_dir();
    remove_dir_if_present(&prev)?;
    let had_live = live.exists();
    if had_live {
        std::fs::rename(&live, &prev).map_err(|source| io_error(&live, source))?;
    }
    if let Err(source) = std::fs::rename(&staging, &live) {
        if had_live {
            let _ = std::fs::rename(&prev, &live);
        }
        return Err(io_error(&live, source));
    }
    Ok(())
}

/// Runs nginx with `args`; on failure returns what it printed.
async fn run(layout: &Layout, spawner: Spawner, exe: &Path, args: &[String]) -> Result<(), String> {
    let mut cmd = spawner.command(exe, args, layout.root());
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = match tokio::time::timeout(NGINX_COMMAND_TIMEOUT, cmd.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => return Err(format!("cannot run {}: {err}", exe.display())),
        Err(_) => return Err(format!("{} did not finish in time", exe.display())),
    };
    if output.status.success() {
        return Ok(());
    }
    let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stdout));
    Err(text.trim().to_owned())
}

fn remove_dir_if_present(path: &Path) -> Result<(), NginxError> {
    match std::fs::remove_dir_all(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(io_error(path, err)),
        _ => Ok(()),
    }
}

fn io_error(path: &Path, source: std::io::Error) -> NginxError {
    NginxError::Io {
        path: path.display().to_string(),
        source,
    }
}
