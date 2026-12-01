// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashSet;
use std::net::{Ipv4Addr, TcpListener};
use std::time::Duration;

use tokio::net::TcpStream;

const BUSY_PROBE_TIMEOUT: Duration = Duration::from_millis(200);

/// Connects to 127.0.0.1:`port`; a timeout is reported as `TimedOut`.
/// A refused connect can take ~1 s on Windows (SYN retries), hence the timeout.
pub async fn probe(port: u16, timeout: Duration) -> std::io::Result<()> {
    match tokio::time::timeout(timeout, TcpStream::connect((Ipv4Addr::LOCALHOST, port))).await {
        Ok(connected) => connected.map(drop),
        Err(_) => Err(std::io::ErrorKind::TimedOut.into()),
    }
}

/// True when something accepts TCP connections on 127.0.0.1:`port`.
pub async fn accepts_connection(port: u16, timeout: Duration) -> bool {
    probe(port, timeout).await.is_ok()
}

/// A port is free when we can bind it on 127.0.0.1 and nobody answers on it.
/// The connect matters: a program listening on 0.0.0.0 as the same user does
/// not always block a 127.0.0.1 bind on Windows.
pub async fn is_free(port: u16) -> bool {
    match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
        Ok(listener) => drop(listener),
        Err(_) => return false,
    }
    !accepts_connection(port, BUSY_PROBE_TIMEOUT).await
}

/// First candidate that is free and not already given to another service.
pub async fn first_free(candidates: &[u16], taken: &HashSet<u16>) -> Option<u16> {
    for &port in candidates {
        if !taken.contains(&port) && is_free(port).await {
            return Some(port);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_listening_port_is_busy_and_skipped() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let busy = listener.local_addr().unwrap().port();
        assert!(!is_free(busy).await);

        let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let free = other.local_addr().unwrap().port();
        drop(other);
        assert_eq!(first_free(&[busy, free], &HashSet::new()).await, Some(free));
        assert_eq!(
            first_free(&[busy, free], &HashSet::from([free])).await,
            None
        );
    }
}
