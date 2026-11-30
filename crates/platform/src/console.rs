// SPDX-License-Identifier: GPL-3.0-or-later

/// For `windows_subsystem = "windows"` programs: makes stdout, stderr and panic
/// messages reach the terminal that started the program, if any. Call first in `main`.
#[cfg(windows)]
pub fn attach_parent_console() -> bool {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

    // SAFETY: AttachConsole takes a plain process id and no pointers. It fails
    // cleanly (returns an error, changes nothing) when the parent has no
    // console or this process already has one.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok()
}

#[cfg(not(windows))]
pub fn attach_parent_console() -> bool {
    true
}
