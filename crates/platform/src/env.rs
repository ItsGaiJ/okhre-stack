// SPDX-License-Identifier: GPL-3.0-or-later

//! The user's `Path` (`HKCU\Environment`), the machine's, and telling
//! running programs that it changed.

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, LPARAM, WIN32_ERROR, WPARAM};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ,
    REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::{PCWSTR, w};

use crate::PlatformError;

/// A `Path` value as stored: its text, unexpanded, and whether it is a
/// `REG_EXPAND_SZ` (`%USERPROFILE%` expands) or a plain `REG_SZ`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathValue {
    pub text: String,
    pub expand: bool,
}

const USER_KEY: PCWSTR = w!("Environment");
const MACHINE_KEY: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment");
const PATH: PCWSTR = w!("Path");

/// The current user's `Path`; None when they have none.
pub fn user_path() -> Result<Option<PathValue>, PlatformError> {
    let key = Key::open(HKEY_CURRENT_USER, USER_KEY, KEY_QUERY_VALUE)?;
    key.value(PATH)
}

/// The machine's `Path`, read only; None when it cannot be read.
pub fn machine_path() -> Option<PathValue> {
    let key = Key::open(HKEY_LOCAL_MACHINE, MACHINE_KEY, KEY_QUERY_VALUE).ok()?;
    key.value(PATH).ok().flatten()
}

/// Writes the current user's `Path`, or deletes the value for None.
pub fn set_user_path(value: Option<&PathValue>) -> Result<(), PlatformError> {
    Key::open(HKEY_CURRENT_USER, USER_KEY, KEY_SET_VALUE)?.set_value(PATH, value)
}

/// Tells running programs, Explorer first, that the environment changed,
/// so terminals opened from now on get the new `Path`. A program that does
/// not answer within 2 s is skipped.
pub fn announce_environment_change() {
    // SAFETY: HWND_BROADCAST with a static NUL-terminated string as lParam,
    // as WM_SETTINGCHANGE expects; the result pointer is not used.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(USER_KEY.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            2000,
            None,
        );
    }
}

fn os(call: &'static str) -> impl Fn(windows::core::Error) -> PlatformError {
    move |err| PlatformError::Os {
        call,
        source: err.into(),
    }
}

/// An open registry key, closed on drop.
pub(crate) struct Key(HKEY);

impl Key {
    pub(crate) fn open(
        root: HKEY,
        path: PCWSTR,
        access: REG_SAM_FLAGS,
    ) -> Result<Self, PlatformError> {
        let mut key = HKEY::default();
        // SAFETY: `path` is a static NUL-terminated string; `key` receives a
        // handle closed on drop.
        unsafe { RegOpenKeyExW(root, path, None, access, &mut key) }
            .ok()
            .map_err(os("RegOpenKeyExW"))?;
        Ok(Key(key))
    }

    /// Like [`Key::open`], but None when the key does not exist.
    pub(crate) fn open_if_exists(
        root: HKEY,
        path: PCWSTR,
        access: REG_SAM_FLAGS,
    ) -> Result<Option<Self>, PlatformError> {
        let mut key = HKEY::default();
        // SAFETY: as in `open`.
        let status = unsafe { RegOpenKeyExW(root, path, None, access, &mut key) };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        status.ok().map_err(os("RegOpenKeyExW"))?;
        Ok(Some(Key(key)))
    }

    /// Opens the key, creating it first when it does not exist.
    pub(crate) fn create(
        root: HKEY,
        path: PCWSTR,
        access: REG_SAM_FLAGS,
    ) -> Result<Self, PlatformError> {
        let mut key = HKEY::default();
        // SAFETY: `path` is a static NUL-terminated string; no class, default
        // security, no disposition asked; `key` receives a handle closed on drop.
        unsafe {
            RegCreateKeyExW(
                root,
                path,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                access,
                None,
                &mut key,
                None,
            )
        }
        .ok()
        .map_err(os("RegCreateKeyExW"))?;
        Ok(Key(key))
    }

    /// A string value, unexpanded; None when there is none.
    pub(crate) fn value(&self, name: PCWSTR) -> Result<Option<PathValue>, PlatformError> {
        let mut kind = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        // SAFETY: a size query: no buffer; `kind` and `size` are written;
        // `name` is a static NUL-terminated string.
        let status =
            unsafe { RegQueryValueExW(self.0, name, None, Some(&mut kind), None, Some(&mut size)) };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        status.ok().map_err(os("RegQueryValueExW"))?;
        let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut bytes = u32::try_from(buffer.len() * 2).unwrap_or(u32::MAX);
        // SAFETY: `buffer` holds `bytes` bytes, as many as the size query
        // asked for, plus room for a missing terminator.
        unsafe {
            RegQueryValueExW(
                self.0,
                name,
                None,
                Some(&mut kind),
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        }
        .ok()
        .map_err(os("RegQueryValueExW"))?;
        buffer.truncate(bytes as usize / 2);
        while buffer.last() == Some(&0) {
            buffer.pop();
        }
        Ok(Some(PathValue {
            text: String::from_utf16_lossy(&buffer),
            expand: kind == REG_EXPAND_SZ,
        }))
    }

    /// Writes a string value, or deletes it for None; deleting one that is
    /// not there is not an error. The key must be open with KEY_SET_VALUE.
    pub(crate) fn set_value(
        &self,
        name: PCWSTR,
        value: Option<&PathValue>,
    ) -> Result<(), PlatformError> {
        let status = match value {
            Some(value) => {
                let mut wide: Vec<u16> = value.text.encode_utf16().collect();
                wide.push(0);
                let bytes: Vec<u8> = wide.iter().flat_map(|unit| unit.to_le_bytes()).collect();
                let kind = if value.expand { REG_EXPAND_SZ } else { REG_SZ };
                // SAFETY: `name` is a static NUL-terminated string and
                // `bytes` a NUL-terminated UTF-16 string.
                unsafe { RegSetValueExW(self.0, name, None, kind, Some(&bytes)) }
            }
            None => {
                // SAFETY: as above; deleting needs no buffer.
                match unsafe { RegDeleteValueW(self.0, name) } {
                    ERROR_FILE_NOT_FOUND => WIN32_ERROR(0),
                    status => status,
                }
            }
        };
        status.ok().map_err(os("RegSetValueExW"))
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle came from RegOpenKeyExW and is closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// For a program that runs another in the same console and waits for it
/// (the PATH shim): Ctrl+C and Ctrl+Break go to the child, which decides,
/// and this program stays to return the child's exit code. The child keeps
/// Windows' usual handling: a handler routine is not inherited.
pub fn leave_interrupts_to_child() -> Result<(), PlatformError> {
    unsafe extern "system" fn ignore(kind: u32) -> windows::core::BOOL {
        use windows::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
        (kind == CTRL_C_EVENT || kind == CTRL_BREAK_EVENT).into()
    }
    // SAFETY: `ignore` is a plain function that lives as long as the program.
    unsafe { windows::Win32::System::Console::SetConsoleCtrlHandler(Some(ignore), true) }
        .map_err(os("SetConsoleCtrlHandler"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_paths_read() {
        // Every Windows machine has a machine Path; reading the user's must
        // not fail even when they have none.
        assert!(machine_path().is_some_and(|path| !path.text.is_empty()));
        user_path().unwrap();
    }
}
