// SPDX-License-Identifier: GPL-3.0-or-later

//! Where Windows keeps its own files.

use std::path::PathBuf;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_System, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

use crate::PlatformError;

/// `C:\Windows\System32`, asked of Windows rather than read from an
/// environment variable another program could have set.
pub fn system_dir() -> Result<PathBuf, PlatformError> {
    // SAFETY: the returned string is copied, then freed once with
    // CoTaskMemFree as the API requires.
    unsafe {
        let path =
            SHGetKnownFolderPath(&FOLDERID_System, KF_FLAG_DEFAULT, None).map_err(|err| {
                PlatformError::Os {
                    call: "SHGetKnownFolderPath",
                    source: err.into(),
                }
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
