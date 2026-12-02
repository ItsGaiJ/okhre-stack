// SPDX-License-Identifier: GPL-3.0-or-later

//! `run/state.json`: what the agent decided (ports, PIDs, restart counts)
//! and the installed slots. Rewritten atomically after every change.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use ochre_core::slots::Slots;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::events::Snapshot;

#[derive(Debug, Default, Serialize, Deserialize)]
struct StateFile {
    #[serde(default)]
    services: BTreeMap<String, Snapshot>,
    /// None in a Phase 0 file: the slots are then rebuilt from `bin/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slots: Option<Slots>,
}

/// What a previous run left in `run/state.json`.
#[derive(Debug, Default)]
pub struct Loaded {
    /// Ports by service name.
    pub ports: HashMap<String, u16>,
    /// None when the file is missing, unreadable or has no slots yet.
    pub slots: Option<Slots>,
}

pub fn load(path: &Path) -> Loaded {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Loaded::default();
    };
    match serde_json::from_str::<StateFile>(&text) {
        Ok(state) => Loaded {
            ports: state
                .services
                .into_iter()
                .map(|(name, snapshot)| (name, snapshot.port))
                .collect(),
            slots: state.slots,
        },
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "ignoring unreadable state file");
            Loaded::default()
        }
    }
}

pub enum StateUpdate {
    Service(Snapshot),
    /// The service no longer exists (a pool shrank on reload).
    Removed(String),
    Slots(Slots),
}

pub type StateSender = mpsc::UnboundedSender<StateUpdate>;

/// Starts the single writer task and returns the channel that feeds it.
pub fn start_writer(path: PathBuf) -> StateSender {
    let (tx, mut rx) = mpsc::unbounded_channel::<StateUpdate>();
    tokio::spawn(async move {
        let mut state = StateFile::default();
        while let Some(update) = rx.recv().await {
            state.apply(update);
            while let Ok(more) = rx.try_recv() {
                state.apply(more);
            }
            if let Err(err) = write_atomically(&path, &state) {
                tracing::warn!(path = %path.display(), %err, "could not write state file");
            }
        }
    });
    tx
}

impl StateFile {
    fn apply(&mut self, update: StateUpdate) {
        match update {
            StateUpdate::Service(snapshot) => {
                self.services.insert(snapshot.service.clone(), snapshot);
            }
            StateUpdate::Removed(name) => {
                self.services.remove(&name);
            }
            StateUpdate::Slots(slots) => self.slots = Some(slots),
        }
    }
}

fn write_atomically(path: &Path, state: &StateFile) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_vec_pretty(state).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::ServiceState;

    fn snapshot(name: &str, port: u16) -> Snapshot {
        Snapshot {
            service: name.to_owned(),
            group: None,
            state: ServiceState::Running,
            pid: Some(1),
            port,
            restarts: 0,
            since: "2026-11-30T00:00:00.000Z".to_owned(),
            error: None,
            warnings: Vec::new(),
            used_by: Vec::new(),
        }
    }

    #[test]
    fn round_trips_ports() {
        let dir = std::env::temp_dir().join(format!("ochre-state-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let mut state = StateFile::default();
        for (name, port) in [("nginx", 80), ("php84-2", 25841)] {
            state.services.insert(name.to_owned(), snapshot(name, port));
        }
        write_atomically(&path, &state).unwrap();
        // A second write must replace the file, not fail.
        write_atomically(&path, &state).unwrap();

        let loaded = load(&path);
        assert_eq!(loaded.ports.get("php84-2"), Some(&25841));
        assert_eq!(loaded.ports.get("nginx"), Some(&80));
        assert_eq!(loaded.slots, None, "a file without slots");

        state.apply(StateUpdate::Slots(Slots::default()));
        write_atomically(&path, &state).unwrap();
        assert_eq!(load(&path).slots, Some(Slots::default()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_or_broken_file_yields_no_ports() {
        let dir = std::env::temp_dir().join(format!("ochre-state-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(load(&dir.join("absent.json")).ports.is_empty());
        let broken = dir.join("broken.json");
        std::fs::write(&broken, "{ not json").unwrap();
        let loaded = load(&broken);
        assert!(loaded.ports.is_empty());
        assert!(loaded.slots.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
