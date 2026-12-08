// SPDX-License-Identifier: GPL-3.0-or-later

//! The `Ochre Stack` value in the current user's `Run` key: Windows runs it
//! at sign-in. Nothing else in the key is read or written.

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE};
use windows::core::{PCWSTR, w};

use crate::PlatformError;
use crate::env::{Key, PathValue};

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("Ochre Stack");

/// The command line Windows runs at sign-in; None when autostart is off.
pub fn command() -> Result<Option<String>, PlatformError> {
    let key = Key::open(HKEY_CURRENT_USER, RUN_KEY, KEY_QUERY_VALUE)?;
    Ok(key.value(NAME)?.map(|value| value.text))
}

/// Writes the value, or removes it for None.
pub fn set(command: Option<&str>) -> Result<(), PlatformError> {
    let key = Key::open(HKEY_CURRENT_USER, RUN_KEY, KEY_SET_VALUE)?;
    let value = command.map(|text| PathValue {
        text: text.to_owned(),
        expand: false,
    });
    key.set_value(NAME, value.as_ref())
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
        assert!(command().is_ok());
    }

    #[test]
    fn the_path_is_quoted() {
        assert_eq!(
            command_line(
                std::path::Path::new(r"D:\Ochre Stack\ochre-gui.exe"),
                "--tray"
            ),
            r#""D:\Ochre Stack\ochre-gui.exe" --tray"#
        );
    }
}
