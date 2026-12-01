// SPDX-License-Identifier: GPL-3.0-or-later

//! Starting a process that must outlive the command that launched it.

use std::ffi::OsString;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use windows::Win32::Foundation::{HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};
use windows::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
};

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
