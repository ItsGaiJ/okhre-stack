// SPDX-License-Identifier: GPL-3.0-or-later

//! Internal event stream. Task 3 maps these onto protocol events.

use ochre_core::lifecycle::ServiceState;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub service: String,
    pub group: Option<String>,
    pub state: ServiceState,
    pub pid: Option<u32>,
    pub port: u16,
    pub restarts: u32,
    /// When `state` last changed, RFC 3339 UTC.
    pub since: String,
}

#[derive(Debug, Clone)]
#[expect(dead_code, reason = "read by the pipe server (Task 3)")]
pub enum AgentEvent {
    StatusChanged(Snapshot),
    LogLine { service: String, line: String },
    PortReassigned { service: String, old: u16, new: u16 },
    ServiceFailed { service: String, restarts: u32 },
}

pub type EventSender = tokio::sync::broadcast::Sender<AgentEvent>;
