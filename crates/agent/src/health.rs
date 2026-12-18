// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether a service answers, and whether it is the process Okhre started
//! that answers on its port.

use std::net::Ipv4Addr;
use std::path::Path;
use std::time::Duration;

use okhre_core::service::{
    Health, ServiceSpec, http_status, mysql_handshake_version, version_of_slot,
};
use okhre_platform::ports::{PortOwner, port_owners};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Enough for a MySQL handshake packet or an HTTP status line and headers.
const READ_LIMIT: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum HealthError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("timed out")]
    TimedOut,
    #[error("unexpected answer: {0}")]
    Answer(String),
    #[error("port {port} belongs to {process:?} (pid {pid})")]
    NotOurs {
        port: u16,
        pid: u32,
        process: Option<String>,
    },
}

/// Runs the spec's check within `timeout`, then checks that the port it
/// asked belongs to `pid` (or to a process running the spec's exe).
pub async fn check(
    spec: &ServiceSpec,
    pid: Option<u32>,
    timeout: Duration,
) -> Result<(), HealthError> {
    let port = match &spec.health {
        Health::Http { port, .. } => *port,
        // Its exit is seen as it happens; it has no port to ask.
        Health::Alive => return Ok(()),
        _ => spec.port,
    };
    tokio::time::timeout(timeout, answers(&spec.health, port))
        .await
        .map_err(|_| HealthError::TimedOut)??;
    match foreign_owner(&port_owners(port), pid, &spec.exe) {
        Some(owner) => Err(HealthError::NotOurs {
            port,
            pid: owner.pid,
            process: owner.process.clone(),
        }),
        None => Ok(()),
    }
}

async fn answers(health: &Health, port: u16) -> Result<(), HealthError> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    match health {
        Health::Tcp | Health::Alive => Ok(()),
        Health::MysqlHandshake { slot } => {
            let packet = read_mysql_packet(&mut stream).await?;
            match mysql_handshake_version(&packet) {
                Some(version) if version_of_slot(version, *slot) => Ok(()),
                Some(version) => Err(HealthError::Answer(format!("MySQL {version}"))),
                None => Err(HealthError::Answer("not a MySQL handshake".to_owned())),
            }
        }
        Health::RedisPing => {
            stream.write_all(b"PING\r\n").await?;
            let line = read_until(&mut stream, b"\r\n").await?;
            if line.starts_with(b"+PONG") {
                Ok(())
            } else {
                Err(HealthError::Answer(
                    String::from_utf8_lossy(&line).trim().to_owned(),
                ))
            }
        }
        Health::Http { port, path } => {
            let request = format!(
                "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(request.as_bytes()).await?;
            let head = read_until(&mut stream, b"\r\n").await?;
            let head = String::from_utf8_lossy(&head);
            match http_status(&head) {
                Some(status) if (200..300).contains(&status) => Ok(()),
                _ => Err(HealthError::Answer(head.trim().to_owned())),
            }
        }
    }
}

/// A MySQL packet: a 3-byte length and a sequence number, then the body.
async fn read_mysql_packet(stream: &mut TcpStream) -> Result<Vec<u8>, HealthError> {
    let mut packet = Vec::new();
    loop {
        if packet.len() >= 4 {
            let body =
                usize::from(packet[0]) | usize::from(packet[1]) << 8 | usize::from(packet[2]) << 16;
            if packet.len() >= 4 + body.min(READ_LIMIT) {
                return Ok(packet);
            }
        }
        read_more(stream, &mut packet).await?;
    }
}

/// Reads until `end` appears, the peer closes, or [`READ_LIMIT`] is reached.
async fn read_until(stream: &mut TcpStream, end: &[u8]) -> Result<Vec<u8>, HealthError> {
    let mut data = Vec::new();
    while !data.windows(end.len()).any(|window| window == end) {
        if data.len() >= READ_LIMIT {
            break;
        }
        read_more(stream, &mut data).await?;
    }
    Ok(data)
}

async fn read_more(stream: &mut TcpStream, data: &mut Vec<u8>) -> Result<(), HealthError> {
    let mut buffer = [0u8; 1024];
    let read = stream.read(&mut buffer).await?;
    if read == 0 {
        return Err(HealthError::Answer(format!(
            "connection closed after {} bytes",
            data.len()
        )));
    }
    data.extend_from_slice(&buffer[..read]);
    Ok(())
}

/// The first listener that is neither `pid` nor a process running `exe`.
/// When the owners cannot be read, nobody is reported.
fn foreign_owner<'a>(
    owners: &'a [PortOwner],
    pid: Option<u32>,
    exe: &Path,
) -> Option<&'a PortOwner> {
    owners.iter().find(|owner| {
        Some(owner.pid) != pid
            && !owner
                .path
                .as_deref()
                .is_some_and(|path| same_path(path, exe))
    })
}

/// Windows paths ignore case and accept either slash.
fn same_path(a: &Path, b: &Path) -> bool {
    let plain = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    plain(a) == plain(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use okhre_core::service::ServiceKind;
    use std::path::PathBuf;
    use tokio::net::TcpListener;

    fn spec(port: u16, health: Health) -> ServiceSpec {
        ServiceSpec {
            name: "fake".to_owned(),
            group: None,
            kind: ServiceKind::Mailpit,
            exe: PathBuf::from(r"D:\okhre\bin\fake\fake.exe"),
            args: Vec::new(),
            env: Vec::new(),
            cwd: PathBuf::from(r"D:\okhre"),
            port,
            log_file: PathBuf::from(r"D:\okhre\logs\fake.log"),
            followed_logs: Vec::new(),
            health,
            held_ports: Vec::new(),
            ready_timeout: None,
            init: None,
            restart: None,
        }
    }

    /// A server that reads what the client sends, if `reads`, and answers
    /// `answer` to every connection.
    async fn serve(answer: &'static [u8], reads: bool) -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                if reads {
                    let mut buffer = [0u8; 1024];
                    let _ = stream.read(&mut buffer).await;
                }
                let _ = stream.write_all(answer).await;
            }
        });
        port
    }

    const SECOND: Duration = Duration::from_secs(1);
    const MYSQL_84: &[u8] = b"\x0a\x00\x00\x00\x0a8.4.13\x00\x08\x00";

    fn ours() -> Option<u32> {
        Some(std::process::id())
    }

    #[tokio::test]
    async fn a_mysql_handshake_must_name_the_slot() {
        let port = serve(MYSQL_84, false).await;
        let slot = "8.4".parse().unwrap();
        check(&spec(port, Health::MysqlHandshake { slot }), ours(), SECOND)
            .await
            .unwrap();
        let other = "9.7".parse().unwrap();
        let err = check(
            &spec(port, Health::MysqlHandshake { slot: other }),
            ours(),
            SECOND,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, HealthError::Answer(ref text) if text == "MySQL 8.4.13"),
            "{err}"
        );
        let port = serve(b"HTTP/1.1 200 OK\r\n\r\n", false).await;
        assert!(
            check(&spec(port, Health::MysqlHandshake { slot }), ours(), SECOND)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn redis_must_answer_pong() {
        let port = serve(b"+PONG\r\n", true).await;
        check(&spec(port, Health::RedisPing), ours(), SECOND)
            .await
            .unwrap();
        let port = serve(b"-NOAUTH Authentication required.\r\n", true).await;
        let err = check(&spec(port, Health::RedisPing), ours(), SECOND)
            .await
            .unwrap_err();
        assert!(matches!(err, HealthError::Answer(ref text) if text.starts_with("-NOAUTH")));
    }

    #[tokio::test]
    async fn http_must_answer_2xx() {
        let port = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", true).await;
        let health = Health::Http {
            port,
            path: "/livez".to_owned(),
        };
        // The service's own port is not the one the check asks.
        check(&spec(1, health), ours(), SECOND).await.unwrap();
        let port = serve(b"HTTP/1.1 503 Service Unavailable\r\n\r\n", true).await;
        let health = Health::Http {
            port,
            path: "/livez".to_owned(),
        };
        assert!(check(&spec(1, health), ours(), SECOND).await.is_err());
    }

    #[tokio::test]
    async fn tcp_needs_a_listener_and_silence_times_out() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        check(&spec(port, Health::Tcp), ours(), SECOND)
            .await
            .unwrap();
        // Accepted but never answered.
        let err = check(
            &spec(port, Health::RedisPing),
            ours(),
            Duration::from_millis(200),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, HealthError::TimedOut));
        drop(listener);
        assert!(
            check(&spec(port, Health::Tcp), ours(), SECOND)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_port_held_by_another_process_fails() {
        let port = serve(b"+PONG\r\n", true).await;
        let err = check(&spec(port, Health::RedisPing), Some(1), SECOND)
            .await
            .unwrap_err();
        match err {
            HealthError::NotOurs { pid, .. } => assert_eq!(pid, std::process::id()),
            other => panic!("{other}"),
        }
        let mut by_exe = spec(port, Health::RedisPing);
        by_exe.exe = std::env::current_exe().unwrap();
        check(&by_exe, Some(1), SECOND).await.unwrap();
    }

    #[test]
    fn owners_that_cannot_be_read_are_not_reported() {
        let exe = Path::new(r"D:\Okhre\bin\nginx\1.30.8\nginx.exe");
        assert!(foreign_owner(&[], Some(7), exe).is_none());
        let worker = PortOwner {
            pid: 9,
            process: Some("nginx.exe".to_owned()),
            path: Some(PathBuf::from("d:/okhre/BIN/nginx/1.30.8/NGINX.EXE")),
        };
        assert!(foreign_owner(std::slice::from_ref(&worker), Some(7), exe).is_none());
        let wamp = PortOwner {
            pid: 12,
            process: Some("httpd.exe".to_owned()),
            path: None,
        };
        assert_eq!(
            foreign_owner(&[worker, wamp], Some(7), exe).map(|o| o.pid),
            Some(12)
        );
    }
}
