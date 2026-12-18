// SPDX-License-Identifier: GPL-3.0-or-later

//! The `# BEGIN okhre` … `# END okhre` block of the hosts file and the
//! domains it should hold (`run/hosts.wanted`). The agent compares them;
//! `okhre-helper` rewrites the block.
//!
//! The hosts file is handled as bytes: lines outside the block are copied as
//! they are, whatever their encoding or line endings.

use std::ops::Range;

use crate::project::{self, Project};

pub const BEGIN: &str = "# BEGIN okhre";
pub const END: &str = "# END okhre";

/// Exit codes of `okhre-helper hosts`; clients report a failure as
/// `helper_failed { code }`.
pub mod exit {
    pub const OK: i32 = 0;
    pub const USAGE: i32 = 2;
    pub const WANTED_UNREADABLE: i32 = 3;
    pub const DOMAIN_INVALID: i32 = 4;
    pub const HOSTS_UNREADABLE: i32 = 5;
    pub const BLOCK_MALFORMED: i32 = 6;
    pub const BACKUP_FAILED: i32 = 7;
    pub const WRITE_FAILED: i32 = 8;
    /// The hosts file was written; only `ipconfig /flushdns` failed.
    pub const FLUSH_FAILED: i32 = 9;
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HostsError {
    #[error("the okhre block of the hosts file is malformed: {0}")]
    Malformed(Malformed),
    #[error("hosts.wanted is not a JSON list of domains: {0}")]
    WantedUnreadable(String),
    #[error("hosts.wanted holds an invalid domain: {0}")]
    DomainInvalid(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Malformed {
    EndWithoutBegin,
    BeginWithoutEnd,
    TwoBlocks,
}

impl std::fmt::Display for Malformed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Malformed::EndWithoutBegin => "an END line comes before any BEGIN line",
            Malformed::BeginWithoutEnd => "a BEGIN line has no END line",
            Malformed::TwoBlocks => "there are two blocks",
        })
    }
}

/// The domains of the enabled projects, sorted, each once.
pub fn wanted_domains(projects: &[Project]) -> Vec<String> {
    let mut domains: Vec<String> = projects
        .iter()
        .filter(|p| p.enabled)
        .flat_map(|p| p.domains.iter().cloned())
        .collect();
    domains.sort();
    domains.dedup();
    domains
}

/// The text of `run/hosts.wanted`.
pub fn wanted_json(domains: &[String]) -> String {
    let mut text = serde_json::to_string(domains).unwrap_or_else(|_| "[]".to_owned());
    text.push('\n');
    text
}

/// Reads `run/hosts.wanted`, checking every domain again with the project
/// rule: one bad domain refuses the whole file.
pub fn parse_wanted(text: &str) -> Result<Vec<String>, HostsError> {
    let raw: Vec<String> =
        serde_json::from_str(text).map_err(|err| HostsError::WantedUnreadable(err.to_string()))?;
    let mut domains = Vec::with_capacity(raw.len());
    for domain in raw {
        match project::check_domain(&domain) {
            Ok((clean, _)) if clean == domain => domains.push(clean),
            _ => return Err(HostsError::DomainInvalid(domain)),
        }
    }
    domains.sort();
    domains.dedup();
    Ok(domains)
}

/// The domains in the block, sorted, each once; none when there is no block.
pub fn block_domains(text: &[u8]) -> Result<Vec<String>, HostsError> {
    let Some(range) = find_block(text)? else {
        return Ok(Vec::new());
    };
    let mut domains: Vec<String> = lines(&text[range])
        .filter_map(|(_, line)| std::str::from_utf8(line).ok())
        .map(|line| line.split('#').next().unwrap_or_default())
        .flat_map(|line| line.split_ascii_whitespace().skip(1))
        .map(str::to_ascii_lowercase)
        .collect();
    domains.sort();
    domains.dedup();
    Ok(domains)
}

/// What `wanted` lacks in the block (`missing`) and what the block has
/// beyond it (`extra`).
pub fn compare(wanted: &[String], present: &[String]) -> (Vec<String>, Vec<String>) {
    let missing = wanted
        .iter()
        .filter(|d| !present.contains(d))
        .cloned()
        .collect();
    let extra = present
        .iter()
        .filter(|d| !wanted.contains(d))
        .cloned()
        .collect();
    (missing, extra)
}

/// The hosts file with its block holding `domains`: replaced in place, added
/// at the end when missing, removed when `domains` is empty. Every byte
/// outside the block stays as it was.
pub fn rewrite(text: &[u8], domains: &[String]) -> Result<Vec<u8>, HostsError> {
    let newline: &[u8] = if text.is_empty() || text.windows(2).any(|w| w == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    let mut block = Vec::new();
    if !domains.is_empty() {
        block.extend_from_slice(BEGIN.as_bytes());
        block.extend_from_slice(newline);
        for domain in domains {
            block.extend_from_slice(b"127.0.0.1 ");
            block.extend_from_slice(domain.as_bytes());
            block.extend_from_slice(newline);
        }
        block.extend_from_slice(END.as_bytes());
        block.extend_from_slice(newline);
    }
    let mut out = Vec::with_capacity(text.len() + block.len() + 2);
    match find_block(text)? {
        Some(range) => {
            out.extend_from_slice(&text[..range.start]);
            out.extend_from_slice(&block);
            out.extend_from_slice(&text[range.end..]);
        }
        None => {
            out.extend_from_slice(text);
            if !block.is_empty() {
                if !text.is_empty() && !text.ends_with(b"\n") {
                    out.extend_from_slice(newline);
                }
                out.extend_from_slice(&block);
            }
        }
    }
    Ok(out)
}

/// The bytes from the BEGIN line to the end of the END line.
/// Whether the file has any line of Okhre's block, even a block whose lines
/// do not pair up.
pub fn has_block(text: &[u8]) -> bool {
    lines(text).any(|(_, line)| {
        let line = line.trim_ascii();
        line == BEGIN.as_bytes() || line == END.as_bytes()
    })
}

fn find_block(text: &[u8]) -> Result<Option<Range<usize>>, HostsError> {
    let mut begin = None;
    let mut found = None;
    for (range, line) in lines(text) {
        let line = line.trim_ascii();
        if line == BEGIN.as_bytes() {
            if begin.is_some() || found.is_some() {
                return Err(HostsError::Malformed(Malformed::TwoBlocks));
            }
            begin = Some(range.start);
        } else if line == END.as_bytes() {
            let Some(start) = begin.take() else {
                return Err(HostsError::Malformed(Malformed::EndWithoutBegin));
            };
            found = Some(start..range.end);
        }
    }
    if begin.is_some() {
        return Err(HostsError::Malformed(Malformed::BeginWithoutEnd));
    }
    Ok(found)
}

/// Each line with its byte range, the range including its line ending.
fn lines(text: &[u8]) -> impl Iterator<Item = (Range<usize>, &[u8])> {
    let mut start = 0;
    std::iter::from_fn(move || {
        if start >= text.len() {
            return None;
        }
        let end = text[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(text.len(), |i| start + i + 1);
        let range = start..end;
        start = end;
        Some((range.clone(), &text[range]))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn domains(list: &[&str]) -> Vec<String> {
        list.iter().map(|d| (*d).to_owned()).collect()
    }

    const WINDOWS_HOSTS: &[u8] = b"# Copyright (c) 1993-2009 Microsoft Corp.\r\n#\r\n# localhost name resolution is handled within DNS itself.\r\n#\t127.0.0.1       localhost\r\n";

    #[test]
    fn adds_the_block_at_the_end_with_the_file_line_endings() {
        let out = rewrite(WINDOWS_HOSTS, &domains(&["a.test", "shop.test"])).unwrap();
        let mut expected = WINDOWS_HOSTS.to_vec();
        expected.extend_from_slice(
            b"# BEGIN okhre\r\n127.0.0.1 a.test\r\n127.0.0.1 shop.test\r\n# END okhre\r\n",
        );
        assert_eq!(out, expected);
        assert_eq!(
            block_domains(&out).unwrap(),
            domains(&["a.test", "shop.test"])
        );
    }

    #[test]
    fn replaces_only_the_block() {
        let text =
            b"127.0.0.1 mine.local\n# BEGIN okhre\n127.0.0.1 old.test\n# END okhre\n10.0.0.1 nas\n";
        let out = rewrite(text, &domains(&["new.test"])).unwrap();
        assert_eq!(
            out,
            b"127.0.0.1 mine.local\n# BEGIN okhre\n127.0.0.1 new.test\n# END okhre\n10.0.0.1 nas\n"
        );
    }

    #[test]
    fn empty_list_removes_the_block() {
        let text = b"a\r\n# BEGIN okhre\r\n127.0.0.1 x.test\r\n# END okhre\r\nb\r\n";
        assert_eq!(rewrite(text, &[]).unwrap(), b"a\r\nb\r\n");
        assert_eq!(rewrite(b"a\r\n", &[]).unwrap(), b"a\r\n");
    }

    #[test]
    fn file_without_trailing_newline() {
        let out = rewrite(b"10.0.0.1 nas", &domains(&["a.test"])).unwrap();
        assert_eq!(
            out,
            b"10.0.0.1 nas\n# BEGIN okhre\n127.0.0.1 a.test\n# END okhre\n"
        );
        let text = b"x\n# BEGIN okhre\n127.0.0.1 a.test\n# END okhre";
        assert_eq!(
            rewrite(text, &domains(&["b.test"])).unwrap(),
            b"x\n# BEGIN okhre\n127.0.0.1 b.test\n# END okhre\n"
        );
        assert_eq!(
            rewrite(b"", &domains(&["a.test"])).unwrap(),
            b"# BEGIN okhre\r\n127.0.0.1 a.test\r\n# END okhre\r\n"
        );
    }

    #[test]
    fn bytes_outside_the_block_are_kept() {
        // cp1252 in a comment, not valid UTF-8.
        let text = b"# caf\xe9\n  # BEGIN okhre  \n127.0.0.1 a.test\n# END okhre\n";
        let out = rewrite(text, &domains(&["b.test"])).unwrap();
        assert_eq!(
            out,
            b"# caf\xe9\n# BEGIN okhre\n127.0.0.1 b.test\n# END okhre\n"
        );
    }

    #[test]
    fn malformed_blocks_are_refused() {
        let cases: [(&[u8], Malformed); 3] = [
            (b"# END okhre\n", Malformed::EndWithoutBegin),
            (
                b"# BEGIN okhre\n127.0.0.1 a.test\n",
                Malformed::BeginWithoutEnd,
            ),
            (
                b"# BEGIN okhre\n# END okhre\n# BEGIN okhre\n# END okhre\n",
                Malformed::TwoBlocks,
            ),
        ];
        for (text, kind) in cases {
            assert_eq!(rewrite(text, &[]), Err(HostsError::Malformed(kind)));
            assert_eq!(block_domains(text), Err(HostsError::Malformed(kind)));
        }
    }

    #[test]
    fn block_domains_reads_every_name_and_skips_comments() {
        let text =
            b"# BEGIN okhre\n127.0.0.1 A.test b.test # note\n# 127.0.0.1 c.test\n\n# END okhre\n";
        assert_eq!(block_domains(text).unwrap(), domains(&["a.test", "b.test"]));
        assert!(block_domains(WINDOWS_HOSTS).unwrap().is_empty());
    }

    #[test]
    fn wanted_round_trips_and_refuses_bad_domains() {
        let text = wanted_json(&domains(&["a.test", "shop.test"]));
        assert_eq!(text, "[\"a.test\",\"shop.test\"]\n");
        assert_eq!(
            parse_wanted(&text).unwrap(),
            domains(&["a.test", "shop.test"])
        );
        for bad in [
            r#"["evil.test\n127.0.0.1 x"]"#,
            r#"["Shop.test"]"#,
            r#"["localhost"]"#,
            r#"["127.0.0.1"]"#,
            r#"["a b.test"]"#,
        ] {
            assert!(
                matches!(parse_wanted(bad), Err(HostsError::DomainInvalid(_))),
                "{bad}"
            );
        }
        assert!(matches!(
            parse_wanted("{}"),
            Err(HostsError::WantedUnreadable(_))
        ));
    }

    #[test]
    fn compare_names_both_sides() {
        let (missing, extra) = compare(
            &domains(&["a.test", "b.test"]),
            &domains(&["b.test", "c.test"]),
        );
        assert_eq!(missing, domains(&["a.test"]));
        assert_eq!(extra, domains(&["c.test"]));
    }

    #[test]
    fn has_block_sees_any_line_of_it() {
        assert!(!has_block(WINDOWS_HOSTS));
        assert!(!has_block(b"127.0.0.1 x.test # BEGIN okhre\n"));
        assert!(has_block(b"a\r\n  # BEGIN okhre \r\n# END okhre\r\n"));
        assert!(has_block(b"a\n# END okhre"));
        assert!(!has_block(b"# BEGIN ochre\n# END ochre\n"));
    }
}
