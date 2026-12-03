// SPDX-License-Identifier: GPL-3.0-or-later

//! Which process listens on a TCP port, to name it when nginx cannot get 80.

use std::path::PathBuf;

use windows::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
    MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::PWSTR;

/// The kernel's PID: http.sys (IIS, WinRM, ...) listens under it.
const SYSTEM_PID: u32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortOwner {
    pub pid: u32,
    /// The exe's file name (`httpd.exe`), `System` for http.sys; None when the
    /// process cannot be opened, as for another user's elevated process.
    pub process: Option<String>,
    /// The exe's full path, when the process can be opened.
    pub path: Option<PathBuf>,
}

/// The process listening on `port`, over IPv4 or IPv6; None when nobody
/// listens or the table cannot be read.
pub fn port_owner(port: u16) -> Option<PortOwner> {
    port_owners(port).into_iter().next()
}

/// Every process listening on `port`, IPv4 first. Several can: a program
/// that sets SO_REUSEADDR binds a port another one already holds.
pub fn port_owners(port: u16) -> Vec<PortOwner> {
    let mut pids: Vec<u32> = listeners_v4()
        .into_iter()
        .chain(listeners_v6())
        .filter(|(listening, _)| *listening == port)
        .map(|(_, pid)| pid)
        .collect();
    let mut seen = std::collections::HashSet::new();
    pids.retain(|pid| seen.insert(*pid));
    pids.into_iter().map(owner).collect()
}

fn owner(pid: u32) -> PortOwner {
    if pid == SYSTEM_PID {
        return PortOwner {
            pid,
            process: Some("System".to_owned()),
            path: None,
        };
    }
    let path = process_path(pid);
    PortOwner {
        pid,
        process: path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned()),
        path,
    }
}

/// The port is the low 16 bits of the DWORD, in network byte order.
fn port_of(raw: u32) -> u16 {
    u16::from_be(raw as u16)
}

/// The listener table of one address family, as raw u32s so the rows are
/// aligned. Retries when the table grows between the size query and the read.
fn listener_table(family: u16) -> Option<Vec<u32>> {
    let mut size = 0u32;
    for _ in 0..4 {
        let mut buf = vec![0u32; (size as usize).div_ceil(4).max(1)];
        let mut bytes = (buf.len() * 4) as u32;
        // SAFETY: `buf` is writable for `bytes` bytes, the size the call is told.
        let status = unsafe {
            GetExtendedTcpTable(
                Some(buf.as_mut_ptr().cast()),
                &mut bytes,
                false,
                u32::from(family),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if status == NO_ERROR.0 {
            return Some(buf);
        }
        if status != ERROR_INSUFFICIENT_BUFFER.0 {
            return None;
        }
        size = bytes;
    }
    None
}

fn listeners_v4() -> Vec<(u16, u32)> {
    let Some(buf) = listener_table(AF_INET.0) else {
        return Vec::new();
    };
    let table = buf.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
    // SAFETY: the call filled `buf` with a MIB_TCPTABLE_OWNER_PID whose
    // `dwNumEntries` rows follow its header inside the buffer.
    let rows: &[MIB_TCPROW_OWNER_PID] = unsafe {
        std::slice::from_raw_parts(
            std::ptr::addr_of!((*table).table).cast(),
            (*table).dwNumEntries as usize,
        )
    };
    rows.iter()
        .map(|row| (port_of(row.dwLocalPort), row.dwOwningPid))
        .collect()
}

fn listeners_v6() -> Vec<(u16, u32)> {
    let Some(buf) = listener_table(AF_INET6.0) else {
        return Vec::new();
    };
    let table = buf.as_ptr().cast::<MIB_TCP6TABLE_OWNER_PID>();
    // SAFETY: as for IPv4, with the IPv6 table layout.
    let rows: &[MIB_TCP6ROW_OWNER_PID] = unsafe {
        std::slice::from_raw_parts(
            std::ptr::addr_of!((*table).table).cast(),
            (*table).dwNumEntries as usize,
        )
    };
    rows.iter()
        .map(|row| (port_of(row.dwLocalPort), row.dwOwningPid))
        .collect()
}

/// The exe of a running process; None when it cannot be opened.
pub fn process_path(pid: u32) -> Option<PathBuf> {
    // SAFETY: plain arguments; the handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` UTF-16 units; `process` is a valid handle.
    let queried = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    // SAFETY: we own the handle and close it exactly once.
    unsafe {
        let _ = CloseHandle(process);
    }
    queried.ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(
        &buf[..len as usize],
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};

    fn this_exe() -> String {
        std::env::current_exe()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn names_the_process_listening_on_a_port() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let owner = port_owner(port).unwrap();
        assert_eq!(owner.pid, std::process::id());
        assert_eq!(owner.process, Some(this_exe()));
        assert_eq!(owner.path, Some(std::env::current_exe().unwrap()));
        drop(listener);
        assert_eq!(port_owner(port), None);
    }

    #[test]
    fn ipv6_listeners_count_too() {
        let Ok(listener) = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)) else {
            return;
        };
        let port = listener.local_addr().unwrap().port();
        assert_eq!(
            port_owner(port).map(|owner| owner.pid),
            Some(std::process::id())
        );
    }
}
