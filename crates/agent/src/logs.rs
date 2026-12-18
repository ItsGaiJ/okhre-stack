// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// More would only make a response huge; the GUI pages through events instead.
pub const MAX_TAIL_LINES: usize = 10_000;
const CHUNK: u64 = 16 * 1024;

/// The last `lines` lines of `path`, oldest first. Reads backwards in chunks,
/// so a large log costs only what is returned. A missing file has no lines.
pub fn tail(path: &Path, lines: usize) -> std::io::Result<Vec<String>> {
    let lines = lines.min(MAX_TAIL_LINES);
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    if lines == 0 {
        return Ok(Vec::new());
    }
    let len = file.seek(SeekFrom::End(0))?;
    let mut start = len;
    let mut buffer: Vec<u8> = Vec::new();
    // One newline more than `lines` marks where the oldest wanted line begins;
    // a trailing newline at the end of the file does not count.
    while start > 0 {
        let size = CHUNK.min(start);
        start -= size;
        file.seek(SeekFrom::Start(start))?;
        let mut chunk = vec![0; size as usize];
        file.read_exact(&mut chunk)?;
        chunk.extend_from_slice(&buffer);
        buffer = chunk;
        let body = buffer.strip_suffix(b"\n").unwrap_or(&buffer);
        if body.iter().filter(|&&b| b == b'\n').count() >= lines {
            break;
        }
    }
    let text = String::from_utf8_lossy(&buffer);
    let all: Vec<&str> = text.lines().collect();
    let skip = all.len().saturating_sub(lines);
    Ok(all[skip..].iter().map(|line| (*line).to_owned()).collect())
}

/// At most this much of a followed file is read per poll.
const FOLLOW_CHUNK: u64 = 1024 * 1024;

/// Reads the lines appended to a file another process writes (nginx's
/// error.log and access.log).
pub struct Follower {
    path: PathBuf,
    pos: u64,
    partial: Vec<u8>,
}

impl Follower {
    /// Starts at the current end: lines written before are not replayed.
    pub fn at_end(path: PathBuf) -> Self {
        let pos = std::fs::metadata(&path).map_or(0, |meta| meta.len());
        Follower {
            path,
            pos,
            partial: Vec::new(),
        }
    }

    /// The complete lines added since the last call. A file that shrank was
    /// truncated or replaced, and is read again from its start.
    pub fn read_new(&mut self) -> std::io::Result<Vec<String>> {
        let mut file = match std::fs::File::open(&self.path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                self.pos = 0;
                self.partial.clear();
                return Ok(Vec::new());
            }
            Err(err) => return Err(err),
        };
        let len = file.metadata()?.len();
        if len < self.pos {
            self.pos = 0;
            self.partial.clear();
        }
        if len == self.pos {
            return Ok(Vec::new());
        }
        file.seek(SeekFrom::Start(self.pos))?;
        let mut chunk = Vec::new();
        let read = file
            .take((len - self.pos).min(FOLLOW_CHUNK))
            .read_to_end(&mut chunk)?;
        self.pos += read as u64;
        self.partial.extend_from_slice(&chunk);

        let Some(last) = self.partial.iter().rposition(|&b| b == b'\n') else {
            return Ok(Vec::new());
        };
        let rest = self.partial.split_off(last + 1);
        let complete = std::mem::replace(&mut self.partial, rest);
        Ok(String::from_utf8_lossy(&complete)
            .lines()
            .map(str::to_owned)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_with(name: &str, text: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("okhre-tail-{}-{name}", std::process::id()));
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn returns_the_last_lines_in_order() {
        let path = file_with("small", "a\r\nb\nc\n");
        assert_eq!(tail(&path, 2).unwrap(), ["b", "c"]);
        assert_eq!(tail(&path, 10).unwrap(), ["a", "b", "c"]);
        assert!(tail(&path, 0).unwrap().is_empty());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn reads_across_chunks() {
        let text: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
        let path = file_with("big", &text);
        let lines = tail(&path, 3).unwrap();
        assert_eq!(lines, ["line 19997", "line 19998", "line 19999"]);
        assert_eq!(tail(&path, 20_000).unwrap().len(), MAX_TAIL_LINES);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_follower_reads_only_new_complete_lines() {
        let path = file_with("follow", "old\n");
        let mut follower = Follower::at_end(path.clone());
        assert!(follower.read_new().unwrap().is_empty());

        let append = |text: &str| {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            file.write_all(text.as_bytes()).unwrap();
        };
        append("one\r\ntw");
        assert_eq!(follower.read_new().unwrap(), ["one"]);
        append("o\nthree\n");
        assert_eq!(follower.read_new().unwrap(), ["two", "three"]);

        std::fs::write(&path, "fresh\n").unwrap();
        assert_eq!(follower.read_new().unwrap(), ["fresh"]);
        std::fs::remove_file(&path).unwrap();
        assert!(follower.read_new().unwrap().is_empty());
        std::fs::write(&path, "again\n").unwrap();
        assert_eq!(follower.read_new().unwrap(), ["again"]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn missing_file_is_empty() {
        let path = std::env::temp_dir().join("okhre-tail-does-not-exist");
        assert!(tail(&path, 5).unwrap().is_empty());
    }
}
