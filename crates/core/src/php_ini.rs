// SPDX-License-Identifier: GPL-3.0-or-later

//! The slot's `php.ini`, made once from the build's `php.ini-development`.

/// Sets `extension_dir` to `ext_dir` and, when `opcache` is true, loads the
/// OPcache extension. Edits the commented-out defaults in place so the file
/// still reads like the original, and appends any line it could not find.
pub fn from_development(template: &str, ext_dir: &str, opcache: bool) -> String {
    let extension_dir = format!("extension_dir = \"{ext_dir}\"");
    let mut set_extension_dir = false;
    let mut set_opcache = !opcache;
    let mut out = String::with_capacity(template.len() + 128);

    for line in template.split_inclusive('\n') {
        let content = line.trim_end_matches(['\r', '\n']);
        let eol = &line[content.len()..];
        let setting = content.trim_start_matches(';').trim();
        if !set_extension_dir && setting == "extension_dir = \"ext\"" {
            out.push_str(&extension_dir);
            out.push_str(eol);
            set_extension_dir = true;
        } else if !set_opcache && setting == "zend_extension=opcache" {
            out.push_str("zend_extension=opcache");
            out.push_str(eol);
            set_opcache = true;
        } else {
            out.push_str(line);
        }
    }

    if !(set_extension_dir && set_opcache) {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str("\r\n");
        }
        out.push_str("\r\n[Ochre]\r\n");
        if !set_extension_dir {
            out.push_str(&extension_dir);
            out.push_str("\r\n");
        }
        if !set_opcache {
            out.push_str("zend_extension=opcache\r\n");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXCERPT: &str = "[PHP]\r\n; On windows:\r\n;extension_dir = \"ext\"\r\n;extension=curl\r\n[opcache]\r\n;zend_extension=opcache\r\n;opcache.enable=1\r\n";

    #[test]
    fn edits_the_windows_defaults_in_place() {
        let ini = from_development(EXCERPT, "D:/r/bin/php/8.4.28/ext", true);
        assert_eq!(
            ini,
            "[PHP]\r\n; On windows:\r\nextension_dir = \"D:/r/bin/php/8.4.28/ext\"\r\n;extension=curl\r\n[opcache]\r\nzend_extension=opcache\r\n;opcache.enable=1\r\n"
        );
    }

    #[test]
    fn leaves_opcache_alone_when_not_asked() {
        let ini = from_development(EXCERPT, "x", false);
        assert!(ini.contains(";zend_extension=opcache\r\n"));
        assert!(!ini.contains("[Ochre]"));
    }

    #[test]
    fn appends_what_it_cannot_find() {
        let ini = from_development("[PHP]\nmemory_limit = 128M", "D:/ext", true);
        assert_eq!(
            ini,
            "[PHP]\nmemory_limit = 128M\r\n\r\n[Ochre]\r\nextension_dir = \"D:/ext\"\r\nzend_extension=opcache\r\n"
        );
    }

    #[test]
    fn ignores_the_unix_default() {
        let ini = from_development(";extension_dir = \"./\"\n", "D:/ext", false);
        assert!(ini.starts_with(";extension_dir = \"./\"\n"));
        assert!(ini.contains("[Ochre]\r\nextension_dir = \"D:/ext\""));
    }
}
