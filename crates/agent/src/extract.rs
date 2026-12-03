// SPDX-License-Identifier: GPL-3.0-or-later

//! Unpacks a verified zip into `bin/<tool>/<version>/`, through a `.partial`
//! folder so a half-extracted build is never mistaken for an installed one.

use std::fs::File;
use std::path::{Path, PathBuf};

use ochre_core::provider::{UnsafeEntry, ZipLayout, entry_target};

use crate::download::partial_path;

#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error("version_already_installed: {path}")]
    AlreadyThere { path: String },
    #[error(transparent)]
    Unsafe(#[from] UnsafeEntry),
    #[error("cannot read {path}: {detail}")]
    Zip { path: String, detail: String },
    #[error("cannot write {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

fn io_error(path: &Path, source: std::io::Error) -> ExtractError {
    ExtractError::Io {
        path: path.display().to_string(),
        source,
    }
}

/// Extracts `zip` into `target`, which must not exist yet. Any failure,
/// including an unsafe entry, removes what was written.
pub fn extract(zip: &Path, target: &Path, layout: ZipLayout) -> Result<(), ExtractError> {
    if target.exists() {
        return Err(ExtractError::AlreadyThere {
            path: target.display().to_string(),
        });
    }
    let partial = partial_path(target);
    remove_if_present(&partial)?;
    let result = unpack(zip, &partial, layout)
        .and_then(|()| std::fs::rename(&partial, target).map_err(|err| io_error(target, err)));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&partial);
    }
    result
}

fn unpack(zip: &Path, into: &Path, layout: ZipLayout) -> Result<(), ExtractError> {
    let zip_error = |err: zip::result::ZipError| ExtractError::Zip {
        path: zip.display().to_string(),
        detail: err.to_string(),
    };
    let file = File::open(zip).map_err(|err| io_error(zip, err))?;
    let mut archive = zip::ZipArchive::new(file).map_err(zip_error)?;
    std::fs::create_dir_all(into).map_err(|err| io_error(into, err))?;
    // Every name is checked before anything is written.
    let mut names = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(zip_error)?;
        names.push((
            entry.name().map_err(zip_error)?.into_owned(),
            entry.is_dir(),
        ));
    }
    let layout = layout.settle(names.iter().map(|(name, _)| name.as_str()));
    let mut targets: Vec<(usize, PathBuf, bool)> = Vec::with_capacity(names.len());
    for (index, (name, is_dir)) in names.iter().enumerate() {
        if let Some(rel) = entry_target(name, layout)? {
            targets.push((index, into.join(rel), *is_dir));
        }
    }
    for (index, path, is_dir) in targets {
        if is_dir {
            std::fs::create_dir_all(&path).map_err(|err| io_error(&path, err))?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| io_error(parent, err))?;
        }
        // Reading to the end checks the entry's CRC.
        let mut entry = archive.by_index(index).map_err(zip_error)?;
        let mut out = File::create(&path).map_err(|err| io_error(&path, err))?;
        std::io::copy(&mut entry, &mut out).map_err(|err| io_error(&path, err))?;
    }
    Ok(())
}

pub fn remove_if_present(path: &Path) -> Result<(), ExtractError> {
    match std::fs::remove_dir_all(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(io_error(path, err)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ochre-zip-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A stored (uncompressed) zip, written by hand so the test needs no
    /// zip writer: local headers, then the central directory.
    fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &byte in data {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let offset = out.len() as u32;
            let crc = crc32(data);
            let header = |out: &mut Vec<u8>, central_entry: bool| {
                out.extend_from_slice(if central_entry {
                    &[0x50, 0x4b, 0x01, 0x02, 20, 0]
                } else {
                    &[0x50, 0x4b, 0x03, 0x04]
                });
                out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
                out.extend_from_slice(&crc.to_le_bytes());
                out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                out.extend_from_slice(&(name.len() as u16).to_le_bytes());
                out.extend_from_slice(&[0, 0]);
                if central_entry {
                    // comment length, disk, internal and external attributes
                    out.extend_from_slice(&[0; 6]);
                    out.extend_from_slice(&[0; 4]);
                    out.extend_from_slice(&offset.to_le_bytes());
                }
                out.extend_from_slice(name.as_bytes());
            };
            header(&mut out, false);
            out.extend_from_slice(data);
            header(&mut central, true);
        }
        let central_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
        let count = (entries.len() as u16).to_le_bytes();
        out.extend_from_slice(&count);
        out.extend_from_slice(&count);
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&central_offset.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    fn write_zip(dir: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = dir.join("build.zip");
        File::create(&path)
            .unwrap()
            .write_all(&zip_with(entries))
            .unwrap();
        path
    }

    #[test]
    fn extracts_files_at_the_top() {
        let dir = temp_dir("top");
        let zip = write_zip(&dir, &[("php.exe", b"MZ"), ("ext/php_curl.dll", b"dll")]);
        let target = dir.join("8.4.29");
        extract(&zip, &target, ZipLayout::FilesAtTop).unwrap();
        assert_eq!(std::fs::read(target.join("php.exe")).unwrap(), b"MZ");
        assert_eq!(
            std::fs::read(target.join("ext/php_curl.dll")).unwrap(),
            b"dll"
        );
        assert!(!partial_path(&target).exists());
        assert!(matches!(
            extract(&zip, &target, ZipLayout::FilesAtTop),
            Err(ExtractError::AlreadyThere { .. })
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn strips_the_top_folder() {
        let dir = temp_dir("strip");
        let zip = write_zip(
            &dir,
            &[
                ("nginx-1.30.8/nginx.exe", b"MZ"),
                ("nginx-1.30.8/conf/mime.types", b"x"),
            ],
        );
        let target = dir.join("1.30.8");
        extract(&zip, &target, ZipLayout::OneTopFolder).unwrap();
        assert!(target.join("nginx.exe").is_file());
        assert!(target.join("conf/mime.types").is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unsafe_entry_writes_nothing() {
        let dir = temp_dir("unsafe");
        let zip = write_zip(&dir, &[("php.exe", b"MZ"), ("../evil.dll", b"x")]);
        let target = dir.join("sub").join("8.4.29");
        let err = extract(&zip, &target, ZipLayout::FilesAtTop).unwrap_err();
        assert!(matches!(err, ExtractError::Unsafe(_)));
        assert!(!target.exists());
        assert!(!partial_path(&target).exists());
        assert!(!dir.join("sub").join("evil.dll").exists());
        assert!(!dir.join("evil.dll").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
