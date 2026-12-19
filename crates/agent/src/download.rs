// SPDX-License-Identifier: GPL-3.0-or-later

//! HTTPS downloads from the publishers' own hosts only, hashed as they stream.

use std::path::{Path, PathBuf};
use std::time::Duration;

use okhre_core::provider::{Sha256, sha256_hex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::Instant;

/// The only hosts Okhre downloads from, redirects included.
pub const ALLOWED_HOSTS: &[&str] = &[
    "downloads.php.net",
    "www.php.net",
    "api.github.com",
    "github.com",
    "release-assets.githubusercontent.com",
    "cdn.mysql.com",
    "getcomposer.org",
];

/// A download that stops sending data for this long fails.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
const MAX_REDIRECTS: usize = 5;
/// Okhre's own name, with where to find out what it is; never another
/// client's.
const USER_AGENT: &str = concat!(
    "OkhreStack/",
    env!("CARGO_PKG_VERSION"),
    " (+",
    env!("CARGO_PKG_REPOSITORY"),
    ")"
);

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("download_failed: {url}: host not allowed")]
    HostNotAllowed { url: String },
    #[error("download_failed: {url}: HTTP {status}")]
    Status { url: String, status: u16 },
    #[error("download_failed: {url}: {detail}")]
    Network { url: String, detail: String },
    #[error("download_failed: {url}: no data for {} s", IDLE_TIMEOUT.as_secs())]
    Stalled { url: String },
    #[error("checksum_mismatch: {file}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        file: String,
        expected: String,
        actual: String,
    },
    #[error("cannot write {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

pub fn host_allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|host| ALLOWED_HOSTS.contains(&host))
}

fn network(url: &str, err: &reqwest::Error) -> DownloadError {
    if err.is_timeout() {
        return DownloadError::Stalled {
            url: url.to_owned(),
        };
    }
    // reqwest's Display omits the cause (DNS, TLS, refused); the chain has it.
    let mut detail = err.to_string();
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        detail.push_str(": ");
        detail.push_str(&cause.to_string());
        source = cause.source();
    }
    DownloadError::Network {
        url: url.to_owned(),
        detail,
    }
}

fn io_error(path: &Path, source: std::io::Error) -> DownloadError {
    DownloadError::Io {
        path: path.display().to_string(),
        source,
    }
}

#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
}

impl Http {
    pub fn new() -> Result<Self, DownloadError> {
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if host_allowed(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("redirect to a host that is not allowed")
            }
        });
        let client = reqwest::Client::builder()
            .https_only(true)
            .redirect(policy)
            .user_agent(USER_AGENT)
            .connect_timeout(IDLE_TIMEOUT)
            .read_timeout(IDLE_TIMEOUT)
            .build()
            .map_err(|err| network("(client)", &err))?;
        Ok(Http { client })
    }

    async fn get(&self, url: &str) -> Result<reqwest::Response, DownloadError> {
        self.send(url, None).await
    }

    /// The file at `url` answers; only its first byte is asked for.
    #[cfg(test)]
    pub async fn answers(&self, url: &str) -> Result<(), DownloadError> {
        self.send(url, Some("bytes=0-0")).await.map(drop)
    }

    async fn send(
        &self,
        url: &str,
        range: Option<&'static str>,
    ) -> Result<reqwest::Response, DownloadError> {
        let parsed = reqwest::Url::parse(url).map_err(|_| DownloadError::HostNotAllowed {
            url: url.to_owned(),
        })?;
        if !host_allowed(&parsed) {
            return Err(DownloadError::HostNotAllowed {
                url: url.to_owned(),
            });
        }
        let mut request = self.client.get(parsed);
        if let Some(range) = range {
            request = request.header(reqwest::header::RANGE, range);
        }
        let response = request.send().await.map_err(|err| network(url, &err))?;
        let status = response.status();
        if !status.is_success() {
            return Err(DownloadError::Status {
                url: url.to_owned(),
                status: status.as_u16(),
            });
        }
        Ok(response)
    }

    pub async fn text(&self, url: &str) -> Result<String, DownloadError> {
        self.get(url)
            .await?
            .text()
            .await
            .map_err(|err| network(url, &err))
    }

    /// Downloads `url` to `dest` (through `dest.partial`) and returns its
    /// SHA-256; see [`save`].
    pub async fn download(
        &self,
        url: &str,
        dest: &Path,
        expected: Option<[u8; 32]>,
        progress: impl FnMut(u64, Option<u64>),
        on_chunk: impl FnMut(&[u8]),
    ) -> Result<[u8; 32], DownloadError> {
        let response = self.get(url).await?;
        let total = response.content_length();
        let reader = ResponseReader {
            response,
            pending: Vec::new(),
        };
        save(
            reader,
            Target {
                url,
                dest,
                expected,
                total,
            },
            progress,
            on_chunk,
            IDLE_TIMEOUT,
        )
        .await
    }
}

/// Adapts a response's chunks to [`save`]'s reader.
struct ResponseReader {
    response: reqwest::Response,
    pending: Vec<u8>,
}

impl ResponseReader {
    async fn read(&mut self, buf: &mut [u8], url: &str) -> Result<usize, DownloadError> {
        if self.pending.is_empty() {
            match self.response.chunk().await {
                Ok(Some(chunk)) => self.pending = chunk.to_vec(),
                Ok(None) => return Ok(0),
                Err(err) => return Err(network(url, &err)),
            }
        }
        let len = self.pending.len().min(buf.len());
        buf[..len].copy_from_slice(&self.pending[..len]);
        self.pending.drain(..len);
        Ok(len)
    }
}

/// Where [`save`] reads from: a response, or any `AsyncRead` in tests.
trait Source {
    async fn read_some(&mut self, buf: &mut [u8], url: &str) -> Result<usize, DownloadError>;
}

impl Source for ResponseReader {
    async fn read_some(&mut self, buf: &mut [u8], url: &str) -> Result<usize, DownloadError> {
        self.read(buf, url).await
    }
}

#[cfg(test)]
struct Reader<R>(R);

#[cfg(test)]
impl<R: tokio::io::AsyncRead + Unpin> Source for Reader<R> {
    async fn read_some(&mut self, buf: &mut [u8], url: &str) -> Result<usize, DownloadError> {
        self.0
            .read(buf)
            .await
            .map_err(|err| DownloadError::Network {
                url: url.to_owned(),
                detail: err.to_string(),
            })
    }
}

/// Where [`save`] writes, and what it expects.
struct Target<'a> {
    url: &'a str,
    dest: &'a Path,
    expected: Option<[u8; 32]>,
    total: Option<u64>,
}

/// Streams `source` into `dest.partial`, hashing as it goes and handing each
/// chunk to `on_chunk`, then renames it to `dest`. A hash that differs from
/// `expected` deletes the file. Calls `progress(received, total)` at most
/// every 250 ms, and once at the end.
async fn save(
    mut source: impl Source,
    target: Target<'_>,
    mut progress: impl FnMut(u64, Option<u64>),
    mut on_chunk: impl FnMut(&[u8]),
    idle: Duration,
) -> Result<[u8; 32], DownloadError> {
    let Target {
        url,
        dest,
        expected,
        total,
    } = target;
    let partial = partial_path(dest);
    let mut file = tokio::fs::File::create(&partial)
        .await
        .map_err(|err| io_error(&partial, err))?;
    let result = async {
        let mut hasher = Sha256::default();
        let mut buf = vec![0u8; 64 * 1024];
        let mut received = 0u64;
        let mut reported = Instant::now();
        loop {
            let read = tokio::time::timeout(idle, source.read_some(&mut buf, url))
                .await
                .map_err(|_| DownloadError::Stalled {
                    url: url.to_owned(),
                })??;
            if read == 0 {
                break;
            }
            hasher.update(&buf[..read]);
            on_chunk(&buf[..read]);
            file.write_all(&buf[..read])
                .await
                .map_err(|err| io_error(&partial, err))?;
            received += read as u64;
            if reported.elapsed() >= PROGRESS_EVERY {
                progress(received, total);
                reported = Instant::now();
            }
        }
        file.flush().await.map_err(|err| io_error(&partial, err))?;
        progress(received, total);
        let actual = hasher.finish();
        if let Some(expected) = expected
            && expected != actual
        {
            return Err(DownloadError::ChecksumMismatch {
                file: dest
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                expected: sha256_hex(&expected),
                actual: sha256_hex(&actual),
            });
        }
        Ok(actual)
    }
    .await;
    drop(file);
    match result {
        Ok(actual) => {
            tokio::fs::rename(&partial, dest)
                .await
                .map_err(|err| io_error(dest, err))?;
            Ok(actual)
        }
        Err(err) => {
            let _ = tokio::fs::remove_file(&partial).await;
            Err(err)
        }
    }
}

pub fn partial_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    path.with_file_name(name)
}

/// SHA-256 of a file already on disk (a cached download).
pub async fn hash_file(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::default();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).await?;
        if read == 0 {
            return Ok(hasher.finish());
        }
        hasher.update(&buf[..read]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use okhre_core::provider::parse_sha256;

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn target(dest: &Path, expected: Option<[u8; 32]>, total: Option<u64>) -> Target<'_> {
        Target {
            url: "https://x",
            dest,
            expected,
            total,
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("okhre-dl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn a_matching_hash_keeps_the_file() {
        let dir = temp_dir("ok");
        let dest = dir.join("php.zip");
        let mut calls = Vec::new();
        let mut seen = Vec::new();
        let hash = save(
            Reader(&b"abc"[..]),
            target(&dest, parse_sha256(ABC), Some(3)),
            |received, total| calls.push((received, total)),
            |chunk| seen.extend_from_slice(chunk),
            IDLE_TIMEOUT,
        )
        .await
        .unwrap();
        assert_eq!(sha256_hex(&hash), ABC);
        assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
        assert!(!partial_path(&dest).exists());
        assert_eq!(calls.last(), Some(&(3, Some(3))));
        assert_eq!(seen, b"abc");
        assert_eq!(sha256_hex(&hash_file(&dest).await.unwrap()), ABC);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_wrong_hash_leaves_nothing() {
        let dir = temp_dir("bad");
        let dest = dir.join("php.zip");
        let err = save(
            Reader(&b"abd"[..]),
            target(&dest, parse_sha256(ABC), None),
            |_, _| {},
            |_| {},
            IDLE_TIMEOUT,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, DownloadError::ChecksumMismatch { ref file, .. } if file == "php.zip")
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_stalled_stream_fails_and_leaves_nothing() {
        let dir = temp_dir("stall");
        let dest = dir.join("php.zip");
        let (_writer, reader) = tokio::io::duplex(16);
        let err = save(
            Reader(reader),
            target(&dest, None, None),
            |_, _| {},
            |_| {},
            Duration::from_millis(50),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, DownloadError::Stalled { .. }));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_the_publishers_hosts_over_https() {
        let allowed = |url: &str| host_allowed(&reqwest::Url::parse(url).unwrap());
        assert!(allowed(
            "https://downloads.php.net/~windows/releases/releases.json"
        ));
        assert!(allowed("https://release-assets.githubusercontent.com/x"));
        assert!(!allowed("http://downloads.php.net/x"));
        assert!(!allowed("https://downloads.php.net.evil.com/x"));
        assert!(!allowed("https://evil.com/downloads.php.net"));
        assert!(!allowed("https://windows.php.net/downloads/"));
        assert!(allowed(
            "https://cdn.mysql.com//Downloads/MySQL-8.4/mysql-8.4.13.1-winx64.zip"
        ));
        assert!(!allowed("https://www.mysql.com/"));
        assert!(allowed(
            "https://getcomposer.org/download/2.11.3/composer.phar"
        ));
        assert!(!allowed("https://composer.github.io/releases.pub"));
        assert!(!allowed(
            "https://dev.mysql.com/get/Downloads/MySQL-8.4/x.zip"
        ));
    }
}
