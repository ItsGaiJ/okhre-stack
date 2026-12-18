// SPDX-License-Identifier: GPL-3.0-or-later

//! Where Windows keeps its own files, how much room a drive has, the local
//! time, and the size of the notification area's icons.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Shell::{
    FOLDERID_System, FOLDERID_Windows, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
use windows::core::{GUID, PCWSTR};

use crate::PlatformError;

/// The side of a small icon, as the notification area draws it, in pixels
/// at the system's scale: 16 at 100 %, 24 at 150 %.
pub fn small_icon_size() -> u32 {
    // SAFETY: GetSystemMetrics only reads a system value.
    let side = unsafe { GetSystemMetrics(SM_CXSMICON) };
    u32::try_from(side)
        .ok()
        .filter(|side| *side > 0)
        .unwrap_or(16)
}

/// `C:\Windows\System32`, asked of Windows rather than read from an
/// environment variable another program could have set.
pub fn system_dir() -> Result<PathBuf, PlatformError> {
    known_folder(&FOLDERID_System)
}

/// `C:\Windows\explorer.exe`, which opens a folder, or a web address in the
/// default browser.
pub fn explorer() -> Result<PathBuf, PlatformError> {
    Ok(known_folder(&FOLDERID_Windows)?.join("explorer.exe"))
}

pub(crate) fn known_folder(id: &GUID) -> Result<PathBuf, PlatformError> {
    // SAFETY: the returned string is copied, then freed once with
    // CoTaskMemFree as the API requires.
    unsafe {
        let path =
            SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map_err(|err| PlatformError::Os {
                call: "SHGetKnownFolderPath",
                source: err.into(),
            })?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.as_ptr().cast_const().cast()));
        text.map(PathBuf::from).map_err(|err| PlatformError::Os {
            call: "SHGetKnownFolderPath",
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, err),
        })
    }
}

/// `C:\Windows\System32\drivers\etc\hosts`.
pub fn hosts_file() -> Result<PathBuf, PlatformError> {
    Ok(system_dir()?.join("drivers").join("etc").join("hosts"))
}

/// The bytes the current user may still write on the drive that holds
/// `path`, an existing folder.
pub fn free_space(path: &Path) -> Result<u64, PlatformError> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is NUL-terminated and outlives the call; Windows writes
    // one u64 into `free`, which outlives it too.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), None, None) }.map_err(
        |err| PlatformError::Os {
            call: "GetDiskFreeSpaceExW",
            source: err.into(),
        },
    )?;
    Ok(free)
}

/// What `netsh int ipv4 show excludedportrange protocol=tcp` prints: the TCP
/// ranges Windows keeps from programs. Needs no admin rights.
pub fn excluded_port_ranges() -> Result<String, PlatformError> {
    use std::os::windows::process::CommandExt;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;

    let os_error = |source| PlatformError::Os {
        call: "netsh",
        source,
    };
    let output = std::process::Command::new(system_dir()?.join("netsh.exe"))
        .args(["int", "ipv4", "show", "excludedportrange", "protocol=tcp"])
        .stdin(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .map_err(os_error)?;
    if !output.status.success() {
        return Err(os_error(std::io::Error::other(format!(
            "exit code {:?}",
            output.status.code()
        ))));
    }
    // The console's code page; the rows are ASCII digits.
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// A time on the wall clock as Windows shows it, daylight saving included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// `at` on the local clock, with the daylight saving rule of its date.
pub fn local_time(at: SystemTime) -> Option<LocalTime> {
    // FILETIME counts 100 ns from 1601-01-01.
    const TO_UNIX: u64 = 11_644_473_600;
    let since = at.duration_since(UNIX_EPOCH).ok()?;
    let ticks = (since.as_secs() + TO_UNIX) * 10_000_000 + u64::from(since.subsec_nanos() / 100);
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: both pointers are to locals that outlive the calls; the first
    // call reads `file` and writes `utc`, the second reads `utc` and writes
    // `local`, with the current time zone (None).
    unsafe {
        FileTimeToSystemTime(&file, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    let byte = |value: u16| u8::try_from(value).ok();
    Some(LocalTime {
        year: local.wYear,
        month: byte(local.wMonth)?,
        day: byte(local.wDay)?,
        hour: byte(local.wHour)?,
        minute: byte(local.wMinute)?,
        second: byte(local.wSecond)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netsh_lists_the_excluded_ranges() {
        let text = excluded_port_ranges().unwrap();
        assert!(text.contains("----------"), "{text}");
    }

    #[test]
    fn the_temp_drive_has_some_room() {
        assert!(free_space(&std::env::temp_dir()).unwrap() > 0);
        assert!(free_space(Path::new(r"Q:\no\such\folder")).is_err());
    }

    #[test]
    fn a_plausible_local_time() {
        let now = local_time(SystemTime::now()).unwrap();
        assert!(now.year >= 2024);
        assert!((1..=12).contains(&now.month) && (1..=31).contains(&now.day));
        assert!(now.hour < 24 && now.minute < 60 && now.second < 61);
        // Every time zone is within 14 hours of UTC.
        let utc = local_time(UNIX_EPOCH + std::time::Duration::from_secs(1_796_000_000)).unwrap();
        assert_eq!(utc.second, 20);
        assert!(matches!((utc.month, utc.day), (11, 29 | 30)));
    }
}
