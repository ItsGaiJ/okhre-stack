// SPDX-License-Identifier: GPL-3.0-or-later

//! The `Okhre Stack` value in the current user's `Run` key: Windows runs it
//! at sign-in. Nothing else in the key is read or written. A new Windows
//! profile may not have the key yet: it then reads as off, and turning
//! autostart on creates it.

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE};
use windows::core::{PCWSTR, w};

use crate::PlatformError;
use crate::env::{Key, PathValue};

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("Okhre Stack");

/// The command line Windows runs at sign-in; None when autostart is off.
pub fn command() -> Result<Option<String>, PlatformError> {
    read(RUN_KEY)
}

fn read(path: PCWSTR) -> Result<Option<String>, PlatformError> {
    let Some(key) = Key::open_if_exists(HKEY_CURRENT_USER, path, KEY_QUERY_VALUE)? else {
        return Ok(None);
    };
    Ok(key.value(NAME)?.map(|value| value.text))
}

/// Writes the value, or removes it for None.
pub fn set(command: Option<&str>) -> Result<(), PlatformError> {
    match command {
        Some(text) => {
            let key = Key::create(HKEY_CURRENT_USER, RUN_KEY, KEY_SET_VALUE)?;
            let value = PathValue {
                text: text.to_owned(),
                expand: false,
            };
            key.set_value(NAME, Some(&value))
        }
        None => match Key::open_if_exists(HKEY_CURRENT_USER, RUN_KEY, KEY_SET_VALUE)? {
            Some(key) => key.set_value(NAME, None),
            None => Ok(()),
        },
    }
}

/// How a program is started from the `Run` key: its path in quotes, which
/// may hold spaces, then its arguments.
pub fn command_line(exe: &std::path::Path, args: &str) -> String {
    format!("\"{}\" {args}", exe.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_run_key_reads_without_changing_it() {
        if let Err(err) = command() {
            panic!("{err}");
        }
    }

    #[test]
    fn a_missing_key_reads_as_off() {
        let missing = w!(r"Software\Okhre Stack test\no such key");
        assert_eq!(read(missing).unwrap(), None);
    }

    #[test]
    fn the_path_is_quoted() {
        assert_eq!(
            command_line(
                std::path::Path::new(r"D:\Okhre Stack\okhre-gui.exe"),
                "--tray"
            ),
            r#""D:\Okhre Stack\okhre-gui.exe" --tray"#
        );
    }
}
