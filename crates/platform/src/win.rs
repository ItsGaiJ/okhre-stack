// SPDX-License-Identifier: GPL-3.0-or-later

use std::os::windows::process::CommandExt;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetCurrentProcess, OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
};
use windows::core::HSTRING;

use crate::{Platform, PlatformError};

const JOB_NAME: &str = "ochre-supervisor";
/// NTSTATUS STATUS_DLL_NOT_FOUND, which Windows reports as the exit code.
const STATUS_DLL_NOT_FOUND: i32 = 0xC000_0135_u32 as i32;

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

        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` is a valid, initialised struct whose size matches the
        // information class, and it outlives the call.
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .map_err(os_error("SetInformationJobObject"))?;
        Ok(job)
    }

    fn assign(&self, process: HANDLE) -> Result<(), PlatformError> {
        // SAFETY: both handles are valid for the duration of the call.
        unsafe { AssignProcessToJobObject(self.0, process) }
            .map_err(os_error("AssignProcessToJobObject"))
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

    #[test]
    fn missing_dll_code_is_recognised() {
        assert!(is_missing_dll(-1_073_741_515));
        assert!(!is_missing_dll(1));
        assert!(!is_missing_dll(0));
    }
}
