// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::lifecycle::{HTTP_READY_POLL_INTERVAL, PROCESS_READY_AFTER, READY_POLL_INTERVAL};
use crate::process::Restart;
use crate::version::Slot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    Nginx,
    PhpCgi,
    Mysql,
    Redis,
    Mailpit,
    Rustfs,
    /// A project's process: `exe` is the shell and `args` holds the one
    /// command line it runs.
    Process,
}

/// How the agent tells that a service answers. Whatever the check, the
/// listening socket must also belong to the process Okhre started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    /// The port accepts a TCP connection.
    Tcp,
    /// MySQL's handshake packet: protocol 10 and a server version of `slot`.
    MysqlHandshake { slot: Slot },
    /// `PING` answered with `+PONG`.
    RedisPing,
    /// `GET path` on `port` answers 2xx.
    Http { port: u16, path: String },
    /// A project's process: still running [`PROCESS_READY_AFTER`] after its
    /// start. It has no port and no later check.
    Alive,
}

impl Health {
    /// How often a starting service is probed.
    pub fn ready_poll(&self) -> Duration {
        match self {
            Health::Http { .. } => HTTP_READY_POLL_INTERVAL,
            Health::Alive => PROCESS_READY_AFTER,
            _ => READY_POLL_INTERVAL,
        }
    }

    /// How long after a spawn the first probe comes.
    pub fn first_probe(&self) -> Duration {
        match self {
            Health::Alive => PROCESS_READY_AFTER,
            _ => Duration::ZERO,
        }
    }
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
    pub health: Health,
    /// Ports another program must not hold when it starts (MySQL, Redis,
    /// Mailpit, RustFS): their users type them, so they never move.
    pub held_ports: Vec<u16>,
    /// How long a start may take before it fails; None: the lifecycle's
    /// default. MySQL upgrades its data at the first start of a new build.
    pub ready_timeout: Option<Duration>,
    pub init: Option<Init>,
    /// A project's process: what an exit leads to. None: every exit is a crash.
    pub restart: Option<Restart>,
}

/// A command run with the service's exe before a start, while `creates` is
/// missing or empty (MySQL's data folder): it fills `staging`, which then
/// replaces `creates`, so a failed run leaves nothing half made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Init {
    pub args: Vec<String>,
    pub creates: PathBuf,
    pub staging: PathBuf,
}

/// The server version in MySQL's initial handshake packet: a 4-byte header,
/// protocol version 10, then the version, NUL-terminated.
pub fn mysql_handshake_version(packet: &[u8]) -> Option<&str> {
    let body = packet.get(4..)?;
    if body.first() != Some(&10) {
        return None;
    }
    let rest = body.get(1..)?;
    let end = rest.iter().position(|&byte| byte == 0)?;
    std::str::from_utf8(&rest[..end]).ok()
}

/// Whether a MySQL server version (`8.4.13`, `8.4.13-commercial`) is of `slot`.
pub fn version_of_slot(version: &str, slot: Slot) -> bool {
    version
        .strip_prefix(&slot.to_string())
        .is_some_and(|rest| rest.starts_with('.'))
}

/// The status code of an HTTP/1.x response's first line.
pub fn http_status(head: &str) -> Option<u16> {
    let line = head.lines().next()?;
    let mut words = line.split_whitespace();
    if !words.next()?.starts_with("HTTP/1.") {
        return None;
    }
    words.next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_services_are_probed_less_often_while_they_start() {
        let http = Health::Http {
            port: 15090,
            path: "/health/ready".to_owned(),
        };
        assert_eq!(http.ready_poll(), HTTP_READY_POLL_INTERVAL);
        assert_eq!(Health::Tcp.ready_poll(), READY_POLL_INTERVAL);
        assert_eq!(Health::RedisPing.ready_poll(), READY_POLL_INTERVAL);
    }

    #[test]
    fn handshakes_and_status_lines_are_read() {
        let mut packet = vec![0x4a, 0, 0, 0, 10];
        packet.extend_from_slice(b"8.4.13\0rest");
        assert_eq!(mysql_handshake_version(&packet), Some("8.4.13"));
        packet[4] = 9;
        assert_eq!(mysql_handshake_version(&packet), None);
        assert_eq!(mysql_handshake_version(&[0, 0]), None);
        let slot = Slot { major: 8, minor: 4 };
        assert!(version_of_slot("8.4.13", slot));
        assert!(version_of_slot("8.4.13-commercial", slot));
        assert!(!version_of_slot("8.40.1", slot));
        assert!(!version_of_slot("9.4.1", slot));
        assert_eq!(
            http_status("HTTP/1.1 200 OK\r\nContent-Length: 2"),
            Some(200)
        );
        assert_eq!(http_status("HTTP/1.0 503 Service Unavailable"), Some(503));
        assert_eq!(http_status("SSH-2.0-OpenSSH"), None);
    }
}
