// SPDX-License-Identifier: GPL-3.0-or-later

//! Xdebug for a PHP version, from php.net's PECL builds: a folder per
//! release, a zip per PHP minor, thread safety, compiler and CPU, and no
//! published hash.

use crate::version::{Slot, Version};

pub const RELEASES: &str = "https://downloads.php.net/~windows/pecl/releases/xdebug/";

/// The DLL inside each zip and each `bin/pecl/xdebug/<folder>/`.
pub const DLL: &str = "php_xdebug.dll";

/// The stable releases a listing links to (`3.5.3/`), newest first; alphas,
/// betas and release candidates do not read as versions and are skipped.
pub fn releases(listing: &str) -> Vec<Version> {
    let mut versions: Vec<Version> = hrefs(listing)
        .filter_map(|href| href.strip_suffix('/')?.parse().ok())
        .collect();
    versions.sort_by(|a, b| b.cmp(a));
    versions.dedup();
    versions
}

pub fn release_url(version: Version) -> String {
    format!("{RELEASES}{version}/")
}

/// `php_xdebug-3.5.3-8.4-nts-vs17-x64.zip`: NTS and x64, the builds Okhre runs.
pub fn zip_name(version: Version, slot: Slot, compiler: &str) -> String {
    format!("php_xdebug-{version}-{slot}-nts-{compiler}-x64.zip")
}

/// Whether a release folder's listing has the zip.
pub fn lists(listing: &str, zip_name: &str) -> bool {
    hrefs(listing).any(|href| href == zip_name)
}

/// `3.5.3-8.4-vs17`: the folder under `bin/pecl/xdebug/`.
pub fn folder_name(version: Version, slot: Slot, compiler: &str) -> String {
    format!("{version}-{slot}-{compiler}")
}

/// The Xdebug version a folder name starts with.
pub fn folder_version(folder: &str) -> Option<Version> {
    folder.split_once('-')?.0.parse().ok()
}

/// The newest of `folders` built for `slot` and `compiler`.
pub fn newest_folder<'a>(
    folders: impl IntoIterator<Item = &'a str>,
    slot: Slot,
    compiler: &str,
) -> Option<(Version, &'a str)> {
    let suffix = format!("-{slot}-{compiler}");
    folders
        .into_iter()
        .filter_map(|folder| {
            let version = folder.strip_suffix(&suffix)?.parse().ok()?;
            Some((version, folder))
        })
        .max_by_key(|(version, _)| *version)
}

/// `conf.d/50-xdebug.ini`, present while Xdebug is on for the version.
/// `dll` with forward slashes.
pub fn ini(slot: Slot, dll: &str) -> String {
    format!(
        "; Written by Okhre while Xdebug is on for PHP {slot}; `okhre php xdebug {slot} off` removes it.
zend_extension=\"{dll}\"
xdebug.mode = debug
xdebug.start_with_request = trigger
xdebug.client_host = 127.0.0.1
xdebug.client_port = 9003
"
    )
}

fn hrefs(listing: &str) -> impl Iterator<Item = &str> {
    listing
        .split("href=\"")
        .skip(1)
        .filter_map(|rest| rest.split_once('"').map(|(href, _)| href))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        text.parse().unwrap()
    }

    #[test]
    fn stable_releases_newest_first() {
        let found = releases(include_str!("../fixtures/xdebug/releases.html"));
        // 88 folders, 26 of them alphas, betas and RCs (3.4.0beta1 and the like).
        assert_eq!(found.len(), 62);
        assert_eq!(found[..3], [v("3.5.3"), v("3.5.1"), v("3.5.0")]);
        assert_eq!(found.last(), Some(&v("2.2.3")));
        assert!(found.windows(2).all(|pair| pair[0] > pair[1]));
    }

    #[test]
    fn a_release_lists_one_zip_per_php_minor() {
        let listing = include_str!("../fixtures/xdebug/3.5.3.html");
        let slot: Slot = "8.4".parse().unwrap();
        let name = zip_name(v("3.5.3"), slot, "vs17");
        assert_eq!(name, "php_xdebug-3.5.3-8.4-nts-vs17-x64.zip");
        assert!(lists(listing, &name));
        assert!(!lists(listing, &zip_name(v("3.5.3"), slot, "vs16")));
        assert!(!lists(
            listing,
            &zip_name(v("3.5.3"), "7.4".parse().unwrap(), "vc15")
        ));
    }

    #[test]
    fn folders_name_their_version_php_and_compiler() {
        let slot: Slot = "8.4".parse().unwrap();
        let folder = folder_name(v("3.5.3"), slot, "vs17");
        assert_eq!(folder, "3.5.3-8.4-vs17");
        assert_eq!(folder_version(&folder), Some(v("3.5.3")));
        let folders = [
            "3.4.7-8.4-vs17",
            "3.5.3-8.4-vs17",
            "3.5.3-8.5-vs17",
            "3.6.0-8.4-vs16",
            "notes",
        ];
        assert_eq!(
            newest_folder(folders, slot, "vs17"),
            Some((v("3.5.3"), "3.5.3-8.4-vs17"))
        );
        assert_eq!(newest_folder(folders, "8.3".parse().unwrap(), "vs16"), None);
    }

    #[test]
    fn the_ini_loads_the_dll_and_waits_for_the_trigger() {
        let text = ini(
            "8.4".parse().unwrap(),
            "D:/okhre dev/bin/pecl/xdebug/3.5.3-8.4-vs17/php_xdebug.dll",
        );
        assert!(text.contains(
            "zend_extension=\"D:/okhre dev/bin/pecl/xdebug/3.5.3-8.4-vs17/php_xdebug.dll\"\n"
        ));
        for line in [
            "xdebug.mode = debug\n",
            "xdebug.start_with_request = trigger\n",
            "xdebug.client_host = 127.0.0.1\n",
            "xdebug.client_port = 9003\n",
        ] {
            assert!(text.contains(line), "{line}");
        }
    }
}
