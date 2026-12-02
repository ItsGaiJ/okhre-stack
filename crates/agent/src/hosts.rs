// SPDX-License-Identifier: GPL-3.0-or-later

//! `run/hosts.wanted` (the domains of the enabled projects, for
//! `ochre-helper`) and how the hosts file compares with it. The agent only
//! reads the hosts file; the helper writes it.

use ochre_core::hosts::{self, HostsError};
use ochre_core::layout::{Layout, forward_slashes};
use ochre_core::project::Project;
use ochre_proto::HostsStatus;

use crate::setup::write_atomically;

/// Writes `run/hosts.wanted` when its content changes; true when it did.
pub fn write_wanted(layout: &Layout, projects: &[Project]) -> anyhow::Result<bool> {
    let text = hosts::wanted_json(&hosts::wanted_domains(projects));
    let path = layout.hosts_wanted();
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    write_atomically(&path, text.as_bytes())?;
    Ok(true)
}

/// The domains in the hosts file's block. Err when the block is malformed;
/// an unreadable hosts file counts as an empty block.
pub fn present() -> Result<Vec<String>, HostsError> {
    let text = ochre_platform::system::hosts_file()
        .ok()
        .and_then(|path| std::fs::read(path).ok())
        .unwrap_or_default();
    hosts::block_domains(&text)
}

pub fn status(layout: &Layout, projects: &[Project]) -> HostsStatus {
    let wanted = hosts::wanted_domains(projects);
    let (present, malformed) = match present() {
        Ok(present) => (present, false),
        Err(_) => (Vec::new(), true),
    };
    let (missing, extra) = hosts::compare(&wanted, &present);
    HostsStatus {
        in_sync: missing.is_empty() && extra.is_empty() && !malformed,
        missing,
        extra,
        root: forward_slashes(layout.root()),
        malformed,
    }
}
