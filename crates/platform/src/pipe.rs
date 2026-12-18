// SPDX-License-Identifier: GPL-3.0-or-later

//! The agent's named pipe, readable and writable by the current user only.

use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;

use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::core::{HSTRING, PWSTR};

use crate::PlatformError;

fn os_error(call: &'static str) -> impl FnOnce(windows::core::Error) -> PlatformError {
    move |err| PlatformError::Os {
        call,
        source: err.into(),
    }
}

/// The current user's SID as a string, e.g. `S-1-5-21-…-1001`.
pub fn current_user_sid() -> Result<String, PlatformError> {
    let mut token = HANDLE::default();
    // SAFETY: GetCurrentProcess returns a pseudo-handle; `token` receives a
    // handle we own and close below.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(os_error("OpenProcessToken"))?;
    let result = token_user_sid(token);
    // SAFETY: `token` is a valid handle we own and close exactly once.
    unsafe {
        let _ = CloseHandle(token);
    }
    result
}

fn token_user_sid(token: HANDLE) -> Result<String, PlatformError> {
    let mut needed = 0u32;
    // SAFETY: a size query: no buffer, `needed` receives the required length.
    // It reports ERROR_INSUFFICIENT_BUFFER by design, so its result is ignored.
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    // u64 elements keep the buffer aligned for TOKEN_USER and its SID pointer.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    // SAFETY: `buffer` is at least `needed` bytes, aligned, and outlives the call.
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .map_err(os_error("GetTokenInformation"))?;
    // SAFETY: the call above filled `buffer` with a TOKEN_USER whose SID
    // pointer points into the same buffer, which is still alive.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };

    let mut text = PWSTR::null();
    // SAFETY: `sid` is valid (see above); `text` receives a LocalAlloc'd string.
    unsafe { ConvertSidToStringSidW(sid, &mut text) }
        .map_err(os_error("ConvertSidToStringSidW"))?;
    // SAFETY: `text` is a valid NUL-terminated wide string from the call above.
    let converted = unsafe { text.to_string() };
    // SAFETY: `text` was allocated by ConvertSidToStringSidW and is freed once.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
    }
    converted.map_err(|err| PlatformError::Os {
        call: "ConvertSidToStringSidW",
        source: std::io::Error::other(err),
    })
}

/// The ID of the process serving the other end of `pipe`.
pub fn server_process_id(pipe: &NamedPipeClient) -> Result<u32, PlatformError> {
    let mut pid = 0u32;
    // SAFETY: the handle belongs to `pipe`, which outlives the call; `pid`
    // receives the ID.
    unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }
        .map_err(os_error("GetNamedPipeServerProcessId"))?;
    Ok(pid)
}

/// The SID of the user `pid` runs as. Fails when the process is gone or its
/// token cannot be read, which a client treats as "not ours".
pub fn process_user_sid(pid: u32) -> Result<String, PlatformError> {
    // SAFETY: plain call; the returned handle is ours and closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .map_err(os_error("OpenProcess"))?;
    let mut token = HANDLE::default();
    // SAFETY: `process` is a valid handle; `token` receives a handle we own.
    let opened = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }
        .map_err(os_error("OpenProcessToken"));
    let result = opened.and_then(|()| token_user_sid(token));
    // SAFETY: both handles are ours and closed exactly once; `token` stays
    // null if OpenProcessToken failed, and closing null is harmless.
    unsafe {
        if !token.is_invalid() {
            let _ = CloseHandle(token);
        }
        let _ = CloseHandle(process);
    }
    result
}

/// Security descriptor `D:P(A;;GA;;;<user SID>)`: only the current user may
/// open the pipe; inherited entries are blocked.
pub struct PipeAcl {
    descriptor: PSECURITY_DESCRIPTOR,
}

// SAFETY: the descriptor is a read-only block of memory after creation; Win32
// only reads it when a pipe instance is created.
unsafe impl Send for PipeAcl {}
// SAFETY: as above.
unsafe impl Sync for PipeAcl {}

impl PipeAcl {
    pub fn current_user_only(user_sid: &str) -> Result<Self, PlatformError> {
        let sddl = HSTRING::from(format!("D:P(A;;GA;;;{user_sid})"));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl` outlives the call; `descriptor` receives a
        // LocalAlloc'd block that Drop frees.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &sddl,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(os_error(
            "ConvertStringSecurityDescriptorToSecurityDescriptorW",
        ))?;
        Ok(PipeAcl { descriptor })
    }

    /// Creates one pipe instance with `options` and this descriptor.
    pub fn create(&self, options: &ServerOptions, name: &str) -> std::io::Result<NamedPipeServer> {
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: `attributes` points at a valid descriptor owned by `self`;
        // both outlive the call, which copies what it needs.
        unsafe {
            options.create_with_security_attributes_raw(
                name,
                std::ptr::from_mut(&mut attributes).cast::<c_void>(),
            )
        }
    }
}

impl Drop for PipeAcl {
    fn drop(&mut self) {
        // SAFETY: the descriptor was LocalAlloc'd by the conversion call and is
        // freed exactly once.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.descriptor.0)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_user_has_a_sid() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
    }

    #[test]
    fn this_process_runs_as_the_current_user() {
        let own = process_user_sid(std::process::id()).unwrap();
        assert_eq!(own, current_user_sid().unwrap());
        // PID 4 is the System process: its token is not readable from here,
        // or it is, and then it is not ours.
        assert_ne!(process_user_sid(4).ok(), Some(own));
    }

    #[test]
    fn acl_accepts_the_current_user() {
        let sid = current_user_sid().unwrap();
        assert!(PipeAcl::current_user_only(&sid).is_ok());
        assert!(PipeAcl::current_user_only("not a sid").is_err());
    }

    #[tokio::test]
    async fn owner_can_connect_to_an_acl_pipe() {
        use tokio::net::windows::named_pipe::ClientOptions;
        let sid = current_user_sid().unwrap();
        let acl = PipeAcl::current_user_only(&sid).unwrap();
        let name = format!(r"\\.\pipe\okhre-acl-test-{}", std::process::id());
        let server = acl
            .create(
                ServerOptions::new()
                    .first_pipe_instance(true)
                    .reject_remote_clients(true),
                &name,
            )
            .unwrap();
        let client = ClientOptions::new().open(&name).unwrap();
        server.connect().await.unwrap();
        drop(client);
    }
}
