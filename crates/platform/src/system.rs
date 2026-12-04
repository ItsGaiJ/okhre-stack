// SPDX-License-Identifier: GPL-3.0-or-later

//! Where Windows keeps its own files, and how much room a drive has.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_System, FOLDERID_Windows, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::{GUID, PCWSTR};

use crate::PlatformError;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_temp_drive_has_some_room() {
        assert!(free_space(&std::env::temp_dir()).unwrap() > 0);
        assert!(free_space(Path::new(r"Q:\no\such\folder")).is_err());
    }
}
