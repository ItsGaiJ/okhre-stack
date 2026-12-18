// SPDX-License-Identifier: GPL-3.0-or-later

//! Composer's phar: the check of its `.sig` against Composer's *Tags* key,
//! and the PHP that reads its version.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::Context;
use okhre_core::certs::pem_block;
use okhre_core::layout::Layout;
use okhre_core::provider::Sha384;
use okhre_core::slots::{Slots, Tool};

/// Composer's *Tags* public key, from composer.github.io/pubkeys.html
/// (also composer.github.io/releases.pub), read on 2026-12-06.
const TAGS_KEY: &str = include_str!("../keys/composer-tags.pub");

/// Whether `signature` (the decoded `sha384` of a `.sig`) signs the phar.
/// Blocking: reads the whole file.
pub fn signed_by_composer(phar: &Path, signature: &[u8]) -> anyhow::Result<bool> {
    let key =
        pem_block(TAGS_KEY, "PUBLIC KEY").context("the embedded Composer key is unreadable")?;
    let mut file =
        std::fs::File::open(phar).with_context(|| format!("cannot read {}", phar.display()))?;
    let mut hasher = Sha384::default();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buf)
            .with_context(|| format!("cannot read {}", phar.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(okhre_platform::crypto::rsa_sha384_signed(
        &key,
        &hasher.finish(),
        signature,
    )?)
}

/// The `php.exe` that reads a phar's version: the newest installed PHP.
pub fn probe_php(layout: &Layout, slots: &Slots) -> Option<PathBuf> {
    slots
        .installed(Tool::Php)
        .filter_map(|(key, _)| Some((key.slot, slots.active_folder(key)?)))
        .max()
        .map(|(_, folder)| layout.bin_dir(Tool::Php).join(folder).join("php.exe"))
        .filter(|exe| exe.is_file())
}

/// `-n` leaves out every php.ini: the version check needs no extension.
pub fn probe_args(phar: &Path) -> Vec<String> {
    vec![
        "-n".to_owned(),
        phar.to_string_lossy().into_owned(),
        "--version".to_owned(),
        "--no-ansi".to_owned(),
        "--no-interaction".to_owned(),
    ]
}

/// Composer's home in the OS temp folder, so the check never writes to the
/// user's `%APPDATA%\Composer`, and no network.
pub fn probe_env() -> Vec<(&'static str, OsString)> {
    vec![
        (
            "COMPOSER_HOME",
            std::env::temp_dir()
                .join("okhre-composer-probe")
                .into_os_string(),
        ),
        ("COMPOSER_DISABLE_NETWORK", "1".into()),
        ("COMPOSER_NO_INTERACTION", "1".into()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fingerprint pubkeys.html gives: the SHA-256 of the PEM with its
    /// whitespace removed.
    #[test]
    fn the_embedded_key_is_composers() {
        let compact: String = TAGS_KEY.chars().filter(|c| !c.is_whitespace()).collect();
        let mut hasher = okhre_core::provider::Sha256::default();
        hasher.update(compact.as_bytes());
        assert_eq!(
            okhre_core::provider::sha256_hex(&hasher.finish()).to_uppercase(),
            "57815BA27E54DC317ECC7CC5573090D087719BA68F3BB7234E5D42D084A14642"
        );
        assert!(pem_block(TAGS_KEY, "PUBLIC KEY").is_some());
    }

    #[test]
    fn a_file_signed_by_nobody_fails() {
        let dir = std::env::temp_dir().join(format!("okhre-composer-sig-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let phar = dir.join("composer.phar");
        std::fs::write(&phar, b"not composer").unwrap();
        assert!(!signed_by_composer(&phar, &[7u8; 512]).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
