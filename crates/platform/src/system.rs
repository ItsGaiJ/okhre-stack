// SPDX-License-Identifier: GPL-3.0-or-later

//! Where Windows keeps its own files.

use std::path::PathBuf;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_System, FOLDERID_Windows, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::GUID;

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

fn known_folder(id: &GUID) -> Result<PathBuf, PlatformError> {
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
