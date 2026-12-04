// SPDX-License-Identifier: GPL-3.0-or-later

//! Programs the user installed, found where Windows' Run dialog finds them
//! (App Paths) or in their usual install folders.

use std::path::PathBuf;

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_ProgramFiles};
use windows::core::{HSTRING, PCWSTR};

use crate::system::known_folder;

/// The folder a usual install path starts from.
#[derive(Debug, Clone, Copy)]
pub enum Base {
    /// `C:\Program Files`: installs for every user.
    ProgramFiles,
    /// `%LOCALAPPDATA%`: installs for the current user only.
    LocalAppData,
}

/// `exe` (`heidisql.exe`) from App Paths, the current user's first, then
/// from the `usual` places (`Base::ProgramFiles`, `HeidiSQL\heidisql.exe`).
pub fn find(exe: &str, usual: &[(Base, &str)]) -> Option<PathBuf> {
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|root| app_path(root, exe))
        .chain(usual.iter().filter_map(|(base, path)| {
            let id = match base {
                Base::ProgramFiles => &FOLDERID_ProgramFiles,
                Base::LocalAppData => &FOLDERID_LocalAppData,
            };
            known_folder(id).ok().map(|dir| dir.join(path))
        }))
        .find(|path| path.is_file())
}

fn app_path(root: HKEY, exe: &str) -> Option<PathBuf> {
    let key = HSTRING::from(format!(
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\{exe}"
    ));
    let mut size = 0u32;
    // SAFETY: `key` is a NUL-terminated string that outlives the call; with
    // no buffer, Windows only writes the value's size into `size`.
    unsafe {
        RegGetValueW(
            root,
            &key,
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    let mut written = u32::try_from(buffer.len() * 2).ok()?;
    // SAFETY: `buffer` holds `written` bytes and outlives the call; Windows
    // writes at most that many and sets `written` to what it wrote.
    unsafe {
        RegGetValueW(
            root,
            &key,
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut written),
        )
    }
    .ok()
    .ok()?;
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    let text = String::from_utf16(&buffer[..end]).ok()?;
    let text = text.trim().trim_matches('"');
    (!text.is_empty()).then(|| PathBuf::from(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_is_not_installed_is_not_found() {
        assert_eq!(
            find(
                "ochre-no-such-program.exe",
                &[(Base::ProgramFiles, r"Ochre\none.exe")]
            ),
            None
        );
    }
}
