// SPDX-License-Identifier: GPL-3.0-or-later

//! Windows' own folder picker.

use std::path::PathBuf;

use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    SIGDN_FILESYSPATH,
};
use windows::core::HSTRING;

use crate::PlatformError;

/// Asks the user for a folder. Blocks until the dialog closes, so call it
/// on a thread of its own, never on the window's. None when cancelled.
pub fn pick_folder(title: &str) -> Result<Option<PathBuf>, PlatformError> {
    let os = |call: &'static str| {
        move |err: windows::core::Error| PlatformError::Os {
            call,
            source: err.into(),
        }
    };
    // SAFETY: COM is initialised for this thread and uninitialised once on
    // every path below, after the dialog and its items are released.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(os("CoInitializeEx"))?;
        let picked = (|| {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                    .map_err(os("CoCreateInstance"))?;
            let options = dialog.GetOptions().map_err(os("GetOptions"))?;
            dialog
                .SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .map_err(os("SetOptions"))?;
            dialog
                .SetTitle(&HSTRING::from(title))
                .map_err(os("SetTitle"))?;
            if let Err(err) = dialog.Show(None) {
                if err.code() == ERROR_CANCELLED.to_hresult() {
                    return Ok(None);
                }
                return Err(os("IFileOpenDialog::Show")(err));
            }
            let item = dialog.GetResult().map_err(os("GetResult"))?;
            let name = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .map_err(os("GetDisplayName"))?;
            let text = name.to_string();
            CoTaskMemFree(Some(name.as_ptr().cast_const().cast()));
            text.map(|text| Some(PathBuf::from(text)))
                .map_err(|err| PlatformError::Os {
                    call: "GetDisplayName",
                    source: std::io::Error::new(std::io::ErrorKind::InvalidData, err),
                })
        })();
        CoUninitialize();
        picked
    }
}
