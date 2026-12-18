// SPDX-License-Identifier: GPL-3.0-or-later

//! A folder only its user, the Administrators group and SYSTEM may use. A
//! folder made at the top of a drive otherwise lets every account of the PC
//! change it, okhre-helper.exe included, which runs elevated.

use std::path::Path;

use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetNamedSecurityInfoW,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR,
};
use windows::core::{BOOL, HSTRING};

use crate::PlatformError;
use crate::pipe::current_user_sid;

/// Full control for the current user, Administrators and SYSTEM, inherited
/// by everything inside; the entries inherited from the parent are dropped.
/// Administrators stay because an elevated helper started with another
/// account's password reads the folder through that entry.
pub fn make_private(folder: &Path) -> Result<(), PlatformError> {
    let sddl = HSTRING::from(private_sddl(&current_user_sid()?));
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sddl` outlives the call; `descriptor` receives a LocalAlloc'd
    // block, freed below.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &sddl,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .map_err(|err| PlatformError::Os {
        call: "ConvertStringSecurityDescriptorToSecurityDescriptorW",
        source: err.into(),
    })?;
    let result = apply(folder, descriptor);
    // SAFETY: allocated by the conversion above and freed exactly once.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
    }
    result
}

fn private_sddl(user_sid: &str) -> String {
    format!("D:P(A;OICI;FA;;;{user_sid})(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)")
}

fn apply(folder: &Path, descriptor: PSECURITY_DESCRIPTOR) -> Result<(), PlatformError> {
    let mut present = BOOL(0);
    let mut defaulted = BOOL(0);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `descriptor` is valid; `dacl` receives a pointer into it, which
    // stays alive until the caller frees the descriptor.
    unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) }
        .map_err(|err| PlatformError::Os {
            call: "GetSecurityDescriptorDacl",
            source: err.into(),
        })?;
    let path = HSTRING::from(folder.as_os_str());
    // SAFETY: `path` and `dacl` outlive the call, which copies the list.
    let status = unsafe {
        SetNamedSecurityInfoW(
            &path,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl.cast_const()),
            None,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(PlatformError::Os {
            call: "SetNamedSecurityInfoW",
            source: std::io::Error::from_raw_os_error(status.0 as i32),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW,
    };
    use windows::core::PWSTR;

    use super::*;

    fn dacl_of(path: &Path) -> String {
        let name = HSTRING::from(path.as_os_str());
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `name` outlives the call; `descriptor` receives a
        // LocalAlloc'd block, freed below.
        let status = unsafe {
            GetNamedSecurityInfoW(
                &name,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                None,
                None,
                &mut descriptor,
            )
        };
        assert_eq!(status, ERROR_SUCCESS);
        to_sddl(descriptor)
    }

    /// Windows writes some accounts by an alias, such as LA for the built-in
    /// Administrator that CI runs as, so the expected lists go through it too.
    fn canonical(sddl: &str) -> String {
        let text = HSTRING::from(sddl);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `text` outlives the call; `descriptor` receives a
        // LocalAlloc'd block, which `to_sddl` frees.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &text,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .unwrap();
        to_sddl(descriptor)
    }

    /// The access list of `descriptor`, which it frees.
    fn to_sddl(descriptor: PSECURITY_DESCRIPTOR) -> String {
        let mut text = PWSTR::null();
        // SAFETY: `descriptor` is valid; `text` receives a LocalAlloc'd string.
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                None,
            )
        }
        .unwrap();
        // SAFETY: `text` is a NUL-terminated string from the call above; both
        // blocks are freed exactly once.
        unsafe {
            let dacl = text.to_string().unwrap();
            let _ = LocalFree(Some(HLOCAL(text.0.cast())));
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
            dacl
        }
    }

    fn scratch_folder() -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let folder =
            std::env::temp_dir().join(format!("okhre-private-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        folder
    }

    #[test]
    fn only_the_user_administrators_and_system_remain() {
        let sid = current_user_sid().unwrap();
        let folder = scratch_folder();
        make_private(&folder).unwrap();
        // Windows marks the applied list auto-inherited (AI).
        assert_eq!(
            dacl_of(&folder),
            canonical(&private_sddl(&sid).replacen("D:P", "D:PAI", 1))
        );

        let file = folder.join("inside.txt");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            dacl_of(&file),
            canonical(&format!(
                "D:AI(A;ID;FA;;;{sid})(A;ID;FA;;;BA)(A;ID;FA;;;SY)"
            ))
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let folder = scratch_folder();
        std::fs::remove_dir(&folder).unwrap();
        assert!(make_private(&folder).is_err());
    }
}
