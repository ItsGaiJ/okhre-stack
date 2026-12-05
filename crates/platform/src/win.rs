// SPDX-License-Identifier: GPL-3.0-or-later

use std::os::windows::process::CommandExt;
use std::path::PathBuf;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_MORE_DATA, GetLastError, HANDLE,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, GetCurrentProcess, OpenProcess, OpenThread,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE, ResumeThread,
    THREAD_SUSPEND_RESUME,
};
use windows::core::{BOOL, HSTRING, PCWSTR};

use crate::{ChildJob, Platform, PlatformError};

const JOB_NAME: &str = "ochre-supervisor";
/// NTSTATUS STATUS_DLL_NOT_FOUND, which Windows reports as the exit code.
const STATUS_DLL_NOT_FOUND: i32 = 0xC000_0135_u32 as i32;
/// The exit code of the processes a stop ends.
const TERMINATED_EXIT_CODE: u32 = 1;

fn os_error(call: &'static str) -> impl FnOnce(windows::core::Error) -> PlatformError {
    move |err| PlatformError::Os {
        call,
        source: err.into(),
    }
}

pub struct WindowsPlatform {
    job: Job,
}

impl WindowsPlatform {
    /// Creates the `ochre-supervisor` job object with kill-on-close. The job
    /// lives as long as this value; when the process exits, Windows closes the
    /// handle and kills every process still in the job.
    pub fn new() -> Result<Self, PlatformError> {
        Ok(WindowsPlatform {
            job: Job::create_kill_on_close()?,
        })
    }
}

impl Platform for WindowsPlatform {
    fn contain_current_process(&self) -> Result<(), PlatformError> {
        // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing.
        let current = unsafe { GetCurrentProcess() };
        self.job.assign(current)
    }

    fn contain_child(&self, pid: u32) -> Result<(), PlatformError> {
        // SAFETY: plain arguments; the returned handle is closed below.
        let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) }
            .map_err(os_error("OpenProcess"))?;
        let result = self.job.assign(process);
        // SAFETY: `process` is a valid handle we own and close exactly once.
        unsafe {
            let _ = CloseHandle(process);
        }
        result
    }

    fn prepare_background(&self, cmd: &mut std::process::Command) {
        cmd.creation_flags(CREATE_NO_WINDOW.0);
    }

    fn is_missing_dll_exit(&self, code: i32) -> bool {
        is_missing_dll(code)
    }

    fn contained_processes(&self) -> Vec<u32> {
        self.job.process_ids()
    }

    fn shell(&self) -> PathBuf {
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        PathBuf::from(windows).join("System32").join("cmd.exe")
    }

    fn prepare_shell(&self, cmd: &mut std::process::Command, line: &str) {
        // /d: no AutoRun commands; /s: the outer quotes go and the rest is
        // read as typed, so std's own argument quoting never reaches cmd.
        cmd.raw_arg(format!("/d /s /c \"{line}\""))
            .creation_flags(CREATE_NO_WINDOW.0 | CREATE_SUSPENDED.0);
    }

    fn own_job(&self, pid: u32) -> Result<Box<dyn ChildJob>, PlatformError> {
        // SAFETY: plain arguments; the handle is closed when `process` drops.
        let process = OwnedHandle(
            unsafe {
                OpenProcess(
                    PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    pid,
                )
            }
            .map_err(os_error("OpenProcess"))?,
        );
        // A child inherits the agent's job, unless the agent could not join
        // it: the own job must nest in it, or the agent dying would leave
        // the child running.
        if !self.job.contains(process.0)? {
            self.job.assign(process.0)?;
        }
        let own = Job::create_unnamed()?;
        own.assign(process.0)?;
        resume_threads(pid)?;
        Ok(Box::new(own))
    }
}

/// Resumes the threads of a process created suspended: its main thread.
fn resume_threads(pid: u32) -> Result<(), PlatformError> {
    // SAFETY: plain arguments; the handle is closed when `snapshot` drops.
    let snapshot = OwnedHandle(
        unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }
            .map_err(os_error("CreateToolhelp32Snapshot"))?,
    );
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut resumed = 0;
    // SAFETY: `entry` is writable and its `dwSize` is set; the snapshot is valid.
    let mut found = unsafe { Thread32First(snapshot.0, &mut entry) };
    while found.is_ok() {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: plain arguments; the handle is closed when `thread` drops.
            let thread = OwnedHandle(
                unsafe { OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID) }
                    .map_err(os_error("OpenThread"))?,
            );
            // SAFETY: a valid thread handle opened with THREAD_SUSPEND_RESUME.
            if unsafe { ResumeThread(thread.0) } == u32::MAX {
                return Err(os_error("ResumeThread")(windows::core::Error::from_thread()));
            }
            resumed += 1;
        }
        // SAFETY: as for Thread32First.
        found = unsafe { Thread32Next(snapshot.0, &mut entry) };
    }
    if resumed == 0 {
        return Err(PlatformError::Os {
            call: "Thread32Next",
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "the process has no thread"),
        });
    }
    Ok(())
}

/// A handle closed when dropped.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it exactly once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn is_missing_dll(code: i32) -> bool {
    code == STATUS_DLL_NOT_FOUND
}

struct Job(HANDLE);

// SAFETY: a job handle is a kernel object handle; Win32 job functions may be
// called on it from any thread.
unsafe impl Send for Job {}
// SAFETY: as above; the handle is never mutated after creation.
unsafe impl Sync for Job {}

impl Job {
    fn create_kill_on_close() -> Result<Self, PlatformError> {
        // SAFETY: default security attributes; the name outlives the call.
        let handle = unsafe { CreateJobObjectW(None, &HSTRING::from(JOB_NAME)) }
            .map_err(os_error("CreateJobObjectW"))?;
        let job = Job(handle);
        // A named job that already existed was opened, not created: it belongs
        // to someone else, so joining it would break our guarantees.
        // SAFETY: reads the calling thread's last-error value.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            return Err(PlatformError::JobExists(JOB_NAME));
        }
        job.kill_on_close()?;
        Ok(job)
    }

    fn create_unnamed() -> Result<Self, PlatformError> {
        // SAFETY: default security attributes and no name.
        let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
            .map_err(os_error("CreateJobObjectW"))?;
        let job = Job(handle);
        job.kill_on_close()?;
        Ok(job)
    }

    fn kill_on_close(&self) -> Result<(), PlatformError> {
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` is a valid, initialised struct whose size matches the
        // information class, and it outlives the call.
        unsafe {
            SetInformationJobObject(
                self.0,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .map_err(os_error("SetInformationJobObject"))
    }

    fn contains(&self, process: HANDLE) -> Result<bool, PlatformError> {
        let mut inside = BOOL(0);
        // SAFETY: both handles are valid; `inside` is writable.
        unsafe { IsProcessInJob(process, Some(self.0), &mut inside) }
            .map_err(os_error("IsProcessInJob"))?;
        Ok(inside.as_bool())
    }

    /// Grows the buffer when the job gained processes since the last try.
    fn process_ids(&self) -> Vec<u32> {
        let header = size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() - size_of::<usize>();
        let mut capacity = 64usize;
        for _ in 0..4 {
            // usize-aligned, as the list's ids are.
            let mut buf = vec![0usize; header.div_ceil(size_of::<usize>()) + capacity];
            let bytes = (buf.len() * size_of::<usize>()) as u32;
            // SAFETY: `buf` is writable for `bytes` bytes and aligned for the
            // struct; the job handle is valid.
            let queried = unsafe {
                QueryInformationJobObject(
                    Some(self.0),
                    JobObjectBasicProcessIdList,
                    buf.as_mut_ptr().cast(),
                    bytes,
                    None,
                )
            };
            let list = buf.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
            match queried {
                Ok(()) => {
                    // SAFETY: the call filled the header and `NumberOfProcessIdsInList`
                    // ids, which fit in `buf`.
                    let ids: &[usize] = unsafe {
                        std::slice::from_raw_parts(
                            std::ptr::addr_of!((*list).ProcessIdList).cast(),
                            (*list).NumberOfProcessIdsInList as usize,
                        )
                    };
                    return ids
                        .iter()
                        .filter_map(|&id| u32::try_from(id).ok())
                        .collect();
                }
                Err(err) if err.code() == ERROR_MORE_DATA.to_hresult() => {
                    // SAFETY: the header is filled even when the list does not fit.
                    let assigned = unsafe { (*list).NumberOfAssignedProcesses } as usize;
                    capacity = assigned.max(capacity * 2);
                }
                Err(_) => return Vec::new(),
            }
        }
        Vec::new()
    }

    fn assign(&self, process: HANDLE) -> Result<(), PlatformError> {
        // SAFETY: both handles are valid for the duration of the call.
        unsafe { AssignProcessToJobObject(self.0, process) }
            .map_err(os_error("AssignProcessToJobObject"))
    }
}

impl ChildJob for Job {
    fn terminate(&self) {
        // SAFETY: the job handle is valid. It fails only on a bad handle.
        let _ = unsafe { TerminateJobObject(self.0, TERMINATED_EXIT_CODE) };
    }

    fn process_ids(&self) -> Vec<u32> {
        Job::process_ids(self)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it exactly once. Closing the last
        // handle kills every process still in the job.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_platform() -> WindowsPlatform {
        WindowsPlatform {
            job: Job::create_unnamed().unwrap(),
        }
    }

    fn shell(platform: &WindowsPlatform, line: &str) -> std::process::Command {
        let mut cmd = std::process::Command::new(platform.shell());
        platform.prepare_shell(&mut cmd, line);
        cmd
    }

    #[test]
    #[ignore = "Windows integration: runs cmd.exe"]
    fn the_shell_reads_the_line_as_typed() {
        let platform = test_platform();
        let mut cmd = shell(&platform, r#"echo "a b" %OCHRE_TEST%& exit 3"#);
        cmd.env("OCHRE_TEST", "c")
            .stdout(std::process::Stdio::piped());
        let child = cmd.spawn().unwrap();
        let _own = platform.own_job(child.id()).unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), r#""a b" c"#);
        assert_eq!(output.status.code(), Some(3));
    }

    #[test]
    #[ignore = "Windows integration: runs cmd.exe and ping"]
    fn ending_a_childs_job_ends_what_it_started() {
        let platform = test_platform();
        let mut child = shell(&platform, "ping -n 30 127.0.0.1 > nul")
            .spawn()
            .unwrap();
        let own = platform.own_job(child.id()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let ids = own.process_ids();
        assert!(ids.contains(&child.id()));
        assert!(ids.len() >= 2, "cmd and ping: {ids:?}");
        let outer = platform.contained_processes();
        assert!(ids.iter().all(|id| outer.contains(id)));

        own.terminate();
        assert_eq!(child.wait().unwrap().code(), Some(1));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(own.process_ids().is_empty());
    }

    #[test]
    fn missing_dll_code_is_recognised() {
        assert!(is_missing_dll(-1_073_741_515));
        assert!(!is_missing_dll(1));
        assert!(!is_missing_dll(0));
    }
}
