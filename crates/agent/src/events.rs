// SPDX-License-Identifier: GPL-3.0-or-later

//! Status snapshots and the event stream, kept in their wire form so the pipe
//! server forwards them as they are.

use ochre_core::lifecycle;
pub use ochre_proto::{Event, ServiceState, ServiceStatus as Snapshot};

pub type EventSender = tokio::sync::broadcast::Sender<Event>;

pub fn wire_state(state: lifecycle::ServiceState) -> ServiceState {
    use lifecycle::ServiceState as S;
    match state {
        S::Stopped => ServiceState::Stopped,
        S::Starting => ServiceState::Starting,
        S::Running => ServiceState::Running,
        S::Backoff => ServiceState::Backoff,
        S::Stopping => ServiceState::Stopping,
        S::Failed => ServiceState::Failed,
    }
}
