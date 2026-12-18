// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the GUI keeps its own preferences, and removing them. Shared by the
//! GUI's *Reset settings* and `okhre gui reset`.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// `%APPDATA%\Okhre Stack\gui.toml`; None when APPDATA is not set.
pub fn file() -> Option<PathBuf> {
    let app_data = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(app_data).join("Okhre Stack").join("gui.toml"))
}

/// Deletes the file, a partial write left next to it, and the folder when
/// nothing else is in it. False when there was no file.
pub fn remove(file: &Path) -> std::io::Result<bool> {
    let existed = remove_if_present(file)?;
    remove_if_present(&file.with_extension("toml.partial"))?;
    if let Some(dir) = file.parent() {
        match std::fs::remove_dir(dir) {
            Ok(()) => {}
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(existed)
}

fn remove_if_present(path: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_the_file_and_an_empty_folder_only() {
        let base = std::env::temp_dir().join(format!("okhre-gui-reset-{}", std::process::id()));
        let dir = base.join("Okhre Stack");
        let file = dir.join("gui.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&file, "advanced = true\n").unwrap();
        std::fs::write(dir.join("gui.toml.partial"), "").unwrap();
        assert!(remove(&file).unwrap());
        assert!(!dir.exists());
        assert!(!remove(&file).unwrap());

        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&file, "").unwrap();
        std::fs::write(dir.join("other.txt"), "").unwrap();
        assert!(remove(&file).unwrap());
        assert!(!file.exists() && dir.join("other.txt").exists());
        std::fs::remove_dir_all(base).unwrap();
    }
}
