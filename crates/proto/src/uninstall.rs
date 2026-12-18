// SPDX-License-Identifier: GPL-3.0-or-later

//! `okhre uninstall` and the window's *Remove Okhre from Windows*: what
//! Okhre put outside its root, found and taken back. What Okhre did not
//! write stays: another folder's *Start with Windows*, another root's shim
//! entry, a CA Okhre did not make. Nothing in the root is deleted.

use std::path::{Path, PathBuf};
use std::time::Duration;

use okhre_core::layout::Layout;
use okhre_core::uninstall::{SharedProject, projects_with_file, runs};
use okhre_core::{certs, hosts, shim};
use okhre_platform::env::{self, PathValue};
use okhre_platform::{PlatformError, autostart, certstore, gui_settings, launch, system};

use crate::Hello;
use crate::client::{StopError, stop_agent};

pub const GUI_EXE: &str = "okhre-gui.exe";
pub const HELPER_EXE: &str = "okhre-helper.exe";

/// One thing to take back, in the order they are taken back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// `<root>\bin\shim` in the user's `Path`.
    Shim { entry: String },
    /// The *Start with Windows* value, which starts this folder's window.
    Autostart,
    /// The hosts file's block; the helper asks for admin rights.
    Hosts,
    /// A CA Okhre made, in the user's root store; Windows asks to confirm.
    Ca { name: String, der: Vec<u8> },
    /// The window's settings.
    Settings { file: PathBuf },
    /// The running agent, stopped last with its services.
    Agent,
}

/// Okhre's name on something this folder did not write: it stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// *Start with Windows* starts another folder's window.
    Autostart { command: String },
    /// The root's CA is trusted, but Okhre did not make it: mkcert's.
    Ca { name: String },
}

#[derive(Debug, Clone, Default)]
pub struct Found {
    pub items: Vec<Item>,
    pub kept: Vec<Kept>,
    pub projects: Vec<SharedProject>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The user said no to Windows' prompt; the item stays.
    Cancelled,
    Failed(Problem),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// `okhre-helper` exited with this code (`okhre_core::hosts::exit`).
    Helper(i32),
    /// The agent speaks a protocol older than `agent.shutdown` across versions.
    AgentTooOld(u32),
    Other(String),
}

#[derive(Debug, thiserror::Error)]
pub enum FindError {
    #[error("cannot read your Path: {0}")]
    Path(PlatformError),
    #[error("cannot read the Run key: {0}")]
    RunKey(PlatformError),
    #[error("cannot read the hosts file: {0}")]
    Hosts(String),
    #[error("cannot read the certificate store: {0}")]
    CertStore(PlatformError),
}

/// What is there to take back for `root`, whose programs are in `programs`.
/// `agent`: whether an agent answers on the pipe. Reads only.
pub fn find(root: &Path, programs: &Path, agent: bool) -> Result<Found, FindError> {
    let layout = Layout::new(root);
    let mut found = Found {
        projects: projects_with_file(&layout),
        ..Found::default()
    };

    let entry = shim_entry(&layout);
    let path = env::user_path().map_err(FindError::Path)?;
    if path
        .as_ref()
        .is_some_and(|path| shim::path_position(&path.text, &entry).is_some())
    {
        found.items.push(Item::Shim { entry });
    }

    match autostart::command().map_err(FindError::RunKey)? {
        Some(command) if runs(&command, &programs.join(GUI_EXE)) => {
            found.items.push(Item::Autostart);
        }
        Some(command) => found.kept.push(Kept::Autostart { command }),
        None => {}
    }

    let hosts_file = system::hosts_file().map_err(|err| FindError::Hosts(err.to_string()))?;
    let text = std::fs::read(&hosts_file)
        .map_err(|err| FindError::Hosts(format!("{}: {err}", hosts_file.display())))?;
    if hosts::has_block(&text) {
        found.items.push(Item::Hosts);
    }

    let roots = certstore::user_roots().map_err(FindError::CertStore)?;
    let own = std::fs::read_to_string(layout.ca_cert())
        .ok()
        .and_then(|text| certs::pem_to_der(&text));
    for root in roots {
        if root.name.starts_with(certs::CA_NAME_PREFIX) {
            found.items.push(Item::Ca {
                name: root.name,
                der: root.der,
            });
        } else if own.as_ref() == Some(&root.der) {
            found.kept.push(Kept::Ca { name: root.name });
        }
    }

    if let Some(file) = gui_settings::file()
        && (file.is_file() || file.with_extension("toml.partial").is_file())
    {
        found.items.push(Item::Settings { file });
    }

    if agent {
        found.items.push(Item::Agent);
    }
    Ok(found)
}

/// Where the agent listens, to stop it.
#[derive(Debug, Clone)]
pub struct AgentPipe {
    pub name: String,
    pub hello: Hello,
    pub timeout: Duration,
}

/// Takes `item` back. Windows may ask first: for the hosts file, admin
/// rights; for a CA, to confirm.
pub async fn remove(item: &Item, root: &Path, programs: &Path, pipe: &AgentPipe) -> Outcome {
    let done = |result: Result<(), PlatformError>| match result {
        Ok(()) => Outcome::Done,
        Err(PlatformError::Cancelled) => Outcome::Cancelled,
        Err(err) => Outcome::Failed(Problem::Other(err.to_string())),
    };
    let blocking = |work: Box<dyn FnOnce() -> Outcome + Send>| async move {
        tokio::task::spawn_blocking(work)
            .await
            .unwrap_or_else(|err| Outcome::Failed(Problem::Other(err.to_string())))
    };
    match item.clone() {
        Item::Shim { entry } => blocking(Box::new(move || done(remove_path_entry(&entry)))).await,
        Item::Autostart => blocking(Box::new(move || done(autostart::set(None)))).await,
        Item::Hosts => {
            let (root, programs) = (root.to_owned(), programs.to_owned());
            blocking(Box::new(move || clear_hosts(&root, &programs))).await
        }
        Item::Ca { der, .. } => {
            blocking(Box::new(move || {
                done(certstore::remove_user_root(&der).map(|_| ()))
            }))
            .await
        }
        Item::Settings { file } => match gui_settings::remove(&file) {
            Ok(_) => Outcome::Done,
            Err(err) => Outcome::Failed(Problem::Other(format!("{}: {err}", file.display()))),
        },
        Item::Agent => match stop_agent(&pipe.name, pipe.hello.clone(), pipe.timeout).await {
            Ok(()) => Outcome::Done,
            Err(StopError::TooOld(protocol)) => Outcome::Failed(Problem::AgentTooOld(protocol)),
            Err(err) => Outcome::Failed(Problem::Other(err.to_string())),
        },
    }
}

/// `<root>\bin\shim`, as `okhre shim on` puts it in the user's `Path`.
fn shim_entry(layout: &Layout) -> String {
    layout.shim_dir().to_string_lossy().replace('/', "\\")
}

/// The rest of the value stays as written; a value that held only the
/// shim is deleted, since `okhre shim on` created it.
fn remove_path_entry(entry: &str) -> Result<(), PlatformError> {
    let current = env::user_path()?;
    let Some(text) = current.as_ref().map(|value| value.text.as_str()) else {
        return Ok(());
    };
    let changed = shim::path_without(text, entry);
    if changed == text {
        return Ok(());
    }
    let value = (!changed.is_empty()).then(|| PathValue {
        text: changed,
        expand: current.as_ref().is_none_or(|value| value.expand),
    });
    env::set_user_path(value.as_ref())?;
    env::announce_environment_change();
    Ok(())
}

fn clear_hosts(root: &Path, programs: &Path) -> Outcome {
    let helper = programs.join(HELPER_EXE);
    if !helper.is_file() {
        return Outcome::Failed(Problem::Other(format!("{} is missing", helper.display())));
    }
    let root = root.to_string_lossy().replace('/', "\\");
    match launch::run_elevated(&helper, &["hosts", "--root", &root, "--clear"]) {
        Ok(code) if code == hosts::exit::OK as u32 || code == hosts::exit::FLUSH_FAILED as u32 => {
            Outcome::Done
        }
        Ok(code) => Outcome::Failed(Problem::Helper(i32::try_from(code).unwrap_or(-1))),
        Err(PlatformError::Cancelled) => Outcome::Cancelled,
        Err(err) => Outcome::Failed(Problem::Other(err.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_reads_without_changing_anything() {
        let root = std::env::temp_dir().join(format!("okhre-find-{}", std::process::id()));
        let path_before = env::user_path().unwrap();
        let found = find(&root, &root, false).unwrap();
        assert!(
            !found
                .items
                .iter()
                .any(|item| matches!(item, Item::Shim { .. }))
        );
        assert!(!found.items.contains(&Item::Autostart));
        assert!(!found.items.contains(&Item::Agent));
        assert!(found.projects.is_empty());
        assert_eq!(env::user_path().unwrap(), path_before);
        assert!(!root.exists());
    }
}
