// SPDX-License-Identifier: GPL-3.0-or-later

//! Starting a process that must outlive the command that launched it.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_INVALID_PARAMETER, HANDLE,
    HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_CONSOLE, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DETACHED_PROCESS, GetExitCodeProcess, INFINITE,
    OpenProcess, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, PROCESS_SYNCHRONIZE, STARTUPINFOW,
    WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::PlatformError;

/// Runs `exe` elevated, through the UAC prompt, with no window, and waits
/// for it to exit. Its exit code; `Cancelled` when the user says no.
pub fn run_elevated(exe: &Path, args: &[&str]) -> Result<u32, PlatformError> {
    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from(
        args.iter()
            .map(|arg| quote_arg(arg))
            .collect::<Vec<_>>()
            .join(" "),
    );
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        // SW_HIDE
        nShow: 0,
        ..Default::default()
    };
    // SAFETY: `info` is fully initialised; the strings it points to outlive the call.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|err| {
        if err.code() == ERROR_CANCELLED.to_hresult() {
            PlatformError::Cancelled
        } else {
            PlatformError::Os {
                call: "ShellExecuteExW",
                source: err.into(),
            }
        }
    })?;
    let process = info.hProcess;
    if process.is_invalid() {
        return Err(PlatformError::Os {
            call: "ShellExecuteExW",
            source: std::io::Error::other("no process handle"),
        });
    }
    let mut code = 0u32;
    // SAFETY: `process` was returned for SEE_MASK_NOCLOSEPROCESS and is
    // closed once, after the wait and the exit code read.
    let read = unsafe {
        WaitForSingleObject(process, INFINITE);
        let read = GetExitCodeProcess(process, &mut code);
        let _ = CloseHandle(process);
        read
    };
    read.map_err(|err| PlatformError::Os {
        call: "GetExitCodeProcess",
        source: err.into(),
    })?;
    Ok(code)
}

/// One argument as the C runtime splits a command line: quoted when needed,
/// with backslashes doubled before a quote and at the end.
fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }
    let mut out = String::from('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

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

/// Opens Windows PowerShell in a console window of its own, in `dir`, with
/// `path` as its `Path` and the rest of this process's environment. It is the
/// user's window: none of our handles is passed on, so it gets its console's
/// own even when ours point elsewhere, and it leaves our job when the job
/// allows it, so it stays open after we exit.
pub fn open_terminal(dir: &Path, path: &OsStr) -> Result<(), PlatformError> {
    let exe = crate::system::system_dir()?.join(r"WindowsPowerShell\v1.0\powershell.exe");
    let line = format!("{} -NoLogo", quote_arg(&exe.to_string_lossy()));
    let environment = environment_with_path(path);
    let exe = HSTRING::from(exe.as_os_str());
    let dir = HSTRING::from(dir.as_os_str());
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let create = |flags: PROCESS_CREATION_FLAGS| {
        // CreateProcessW may write to the command line, so each try gets its own.
        let mut line: Vec<u16> = line.encode_utf16().chain(std::iter::once(0)).collect();
        let mut info = PROCESS_INFORMATION::default();
        // SAFETY: every string is NUL-terminated and outlives the call; the
        // environment block is UTF-16 as CREATE_UNICODE_ENVIRONMENT says, ended
        // by two NULs; `startup` and `info` are valid for the call.
        unsafe {
            CreateProcessW(
                &exe,
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                false,
                flags,
                Some(environment.as_ptr().cast()),
                &dir,
                &startup,
                &mut info,
            )
        }
        .map(|()| info)
    };
    let flags = CREATE_NEW_CONSOLE | CREATE_UNICODE_ENVIRONMENT;
    let info = match create(flags | CREATE_BREAKAWAY_FROM_JOB) {
        Err(err) if err.code() == ERROR_ACCESS_DENIED.to_hresult() => create(flags),
        other => other,
    }
    .map_err(|err| PlatformError::Os {
        call: "CreateProcessW",
        source: err.into(),
    })?;
    // SAFETY: both handles were returned by CreateProcessW and are closed once.
    unsafe {
        let _ = CloseHandle(info.hThread);
        let _ = CloseHandle(info.hProcess);
    }
    Ok(())
}

/// This process's environment with `Path` replaced, as CreateProcessW wants
/// it: `name=value` strings sorted by name, case ignored, each ended by a NUL,
/// then one more NUL.
fn environment_with_path(path: &OsStr) -> Vec<u16> {
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("Path"))
        .collect();
    vars.push(("Path".into(), path.to_owned()));
    vars.sort_by_cached_key(|(name, _)| name.to_string_lossy().to_uppercase());
    let mut block = Vec::new();
    for (name, value) in &vars {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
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

#[cfg(test)]
mod tests {
    use super::{environment_with_path, quote_arg};
    use std::ffi::OsStr;

    #[test]
    fn arguments_are_quoted_for_the_c_runtime() {
        assert_eq!(quote_arg("hosts"), "hosts");
        assert_eq!(quote_arg(r"D:\okhre-dev"), r"D:\okhre-dev");
        assert_eq!(quote_arg(r"D:\my root"), r#""D:\my root""#);
        assert_eq!(quote_arg(r"D:\my root\"), r#""D:\my root\\""#);
        assert_eq!(quote_arg(r#"a"b c"#), r#""a\"b c""#);
        assert_eq!(quote_arg(""), r#""""#);
    }

    #[test]
    fn the_environment_block_has_one_path_sorted_and_ends_with_two_nuls() {
        let block = environment_with_path(OsStr::new(r"C:\Okhre\bin\shim;C:\Windows"));
        assert_eq!(block[block.len() - 2..], [0, 0]);
        let text = String::from_utf16_lossy(&block[..block.len() - 2]);
        let entries: Vec<&str> = text.split('\0').collect();
        let paths: Vec<&&str> = entries
            .iter()
            .filter(|entry| entry.to_uppercase().starts_with("PATH="))
            .collect();
        assert_eq!(paths, [&r"Path=C:\Okhre\bin\shim;C:\Windows"]);
        // A name may start with `=` (`=C:`, a drive's folder), so look after it.
        let names: Vec<String> = entries
            .iter()
            .map(|entry| {
                entry[..entry[1..].find('=').map_or(entry.len(), |at| at + 1)].to_uppercase()
            })
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }
}
