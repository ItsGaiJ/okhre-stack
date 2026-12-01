// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    Nginx,
    PhpCgi,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceSpec {
    /// "nginx", "php84-1".
    pub name: String,
    /// "php84" for pool members.
    pub group: Option<String>,
    pub kind: ServiceKind,
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    /// Health-check target.
    pub port: u16,
    pub log_file: PathBuf,
    /// Files the service writes itself (nginx's error and access logs); their
    /// new lines join the service's log as they appear.
    pub followed_logs: Vec<PathBuf>,
    /// Exit code 0 while running is a planned recycle (php-cgi with a request
    /// limit), restarted at once rather than treated as a crash.
    pub recycles: bool,
}
