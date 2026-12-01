// SPDX-License-Identifier: GPL-3.0-or-later

//! Starting a process that must outlive the command that launched it.

use std::ffi::OsString;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS,
    SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
    OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

use crate::PlatformError;

/// Starts `exe` with no console and no stdio, outside the launcher's job when
/// that job allows it.
pub fn spawn_detached(exe: &Path, args: &[OsString]) -> std::io::Result<Child> {
    keep_std_handles_private();
    let spawn = |breakaway: bool| {
        let mut cmd = Command::new(exe);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        detach(&mut cmd, breakaway);
        cmd.spawn()
    };
    match spawn(true) {
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => spawn(false),
        other => other,
    }
}

/// A process to wait for. Held open from before it is asked to exit, so its
/// ID cannot be reused by another process meanwhile.
pub struct ProcessWatch(HANDLE);

// SAFETY: a process handle may be used and closed from any thread.
unsafe impl Send for ProcessWatch {}

impl ProcessWatch {
    /// None when no process has this ID (it has already exited).
    pub fn open(pid: u32) -> Result<Option<Self>, PlatformError> {
        // SAFETY: plain call; the handle it returns is closed by Drop.
        match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
            Ok(handle) => Ok(Some(ProcessWatch(handle))),
            Err(err) if err.code() == ERROR_INVALID_PARAMETER.to_hresult() => Ok(None),
            Err(err) => Err(PlatformError::Os {
                call: "OpenProcess",
                source: err.into(),
            }),
        }
    }

    /// Blocks until the process exits (true) or `timeout` passes (false).
    pub fn wait(&self, timeout: Duration) -> Result<bool, PlatformError> {
        // INFINITE is u32::MAX; stay below it.
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: `self.0` is a process handle opened with SYNCHRONIZE.
        match unsafe { WaitForSingleObject(self.0, millis) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(PlatformError::Os {
                call: "WaitForSingleObject",
                source: std::io::Error::last_os_error(),
            }),
        }
    }
}

impl Drop for ProcessWatch {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `open` and is closed exactly once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// No console and its own process group, so the launcher's console and its
/// Ctrl+C never reach it. With `breakaway`, it also leaves the launcher's job:
/// some terminals and IDEs kill everything in their job when they close.
/// Creating the process fails if that job forbids breakaway; retry without.
///
/// Call [`keep_std_handles_private`] first: std passes every inheritable
/// handle to the child, whatever its own stdio is.
fn detach(cmd: &mut Command, breakaway: bool) {
    let mut flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
    if breakaway {
        flags |= CREATE_BREAKAWAY_FROM_JOB;
    }
    cmd.creation_flags(flags.0);
}

/// Stops this process's stdin, stdout and stderr from being inherited. A
/// detached child holding them would keep the caller's pipes open, and a
/// script reading our output would wait until that child exits.
fn keep_std_handles_private() {
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle only reads the process's standard handle table.
        let Ok(handle) = (unsafe { GetStdHandle(which) }) else {
            continue;
        };
        if handle.is_invalid() {
            continue;
        }
        // SAFETY: `handle` is one of this process's standard handles, valid for
        // the call; only its inherit flag changes. Failure (e.g. a console
        // pseudo-handle) leaves the handle as it was, which is harmless.
        let _ = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)) };
    }
}
