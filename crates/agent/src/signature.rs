// SPDX-License-Identifier: GPL-3.0-or-later

//! MySQL's GPG signatures, checked against its release key built into the
//! agent, and the MD5 its pages show. A download is checked as it streams; a
//! file on disk is read once for its SHA-256, MD5 and signature.

use std::io::Read;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ochre_core::provider::Sha256;
use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey};
use pgp::crypto::hash::HashAlgorithm;
use pgp::types::KeyDetails;
use tokio::sync::mpsc;

/// MySQL Release Engineering, `BCA4 3417 C3B4 85DD 128E C6D4 B7B3 B788 A8D3 785C`.
const MYSQL_KEY: &str = include_str!("../keys/mysql-release.asc");
/// 2027-10-23 21:23:47 UTC. Builds signed later need the renewed key, in a
/// newer agent.
const MYSQL_KEY_EXPIRES: u64 = 1_824_293_027;

#[derive(Debug, thiserror::Error)]
pub enum SignatureError {
    #[error("the built-in key does not load: {0}")]
    Key(String),
    #[error("not a signature: {0}")]
    Unreadable(String),
    #[error("made by key {0}, which Ochre does not hold")]
    OtherKey(String),
    #[error("made after the key expired")]
    AfterExpiry,
    #[error("does not match: {0}")]
    Mismatch(String),
}

impl SignatureError {
    /// The file is not what was signed, rather than a signature Ochre
    /// cannot check.
    pub fn is_mismatch(&self) -> bool {
        matches!(self, SignatureError::Mismatch(_))
    }
}

/// A key Ochre trusts for the signatures made before it expires.
#[derive(Clone)]
pub struct TrustedKey {
    key: SignedPublicKey,
    expires: SystemTime,
}

impl TrustedKey {
    pub fn mysql() -> Result<Self, SignatureError> {
        TrustedKey::parse(
            MYSQL_KEY,
            UNIX_EPOCH + Duration::from_secs(MYSQL_KEY_EXPIRES),
        )
    }

    pub fn parse(armored: &str, expires: SystemTime) -> Result<Self, SignatureError> {
        let (key, _) = SignedPublicKey::from_armor_single(armored.as_bytes())
            .map_err(|err| SignatureError::Key(err.to_string()))?;
        Ok(TrustedKey { key, expires })
    }
}

/// A detached signature, ASCII-armoured as MySQL publishes it.
#[derive(Clone)]
pub struct Signature(DetachedSignature);

impl Signature {
    pub fn parse(armored: &str) -> Result<Self, SignatureError> {
        DetachedSignature::from_armor_single(armored.as_bytes())
            .map(|(signature, _)| Signature(signature))
            .map_err(|err| SignatureError::Unreadable(err.to_string()))
    }

    /// Whether `key` made it, before the key expired: the date that counts is
    /// the signature's, not today's. Checked before a download starts.
    pub fn made_by(&self, key: &TrustedKey) -> Result<(), SignatureError> {
        let signature = &self.0.signature;
        let id = key.key.legacy_key_id();
        let fingerprint = key.key.fingerprint();
        let ours = signature
            .issuer_key_id()
            .iter()
            .any(|issuer| **issuer == id)
            || signature
                .issuer_fingerprint()
                .iter()
                .any(|issuer| **issuer == fingerprint);
        if !ours {
            let issuer = signature
                .issuer_key_id()
                .first()
                .map_or_else(|| "?".to_owned(), |issuer| issuer.to_string());
            return Err(SignatureError::OtherKey(issuer));
        }
        let created = signature
            .created()
            .ok_or_else(|| SignatureError::Unreadable("no creation time".to_owned()))?;
        if SystemTime::from(created) > key.expires {
            return Err(SignatureError::AfterExpiry);
        }
        Ok(())
    }

    /// Reads `data` to its end and checks it against the signature.
    pub fn verify(&self, key: &TrustedKey, data: impl Read) -> Result<(), SignatureError> {
        self.made_by(key)?;
        self.0
            .signature
            .verify(&key.key, data)
            .map_err(|err| SignatureError::Mismatch(err.to_string()))
    }
}

/// A signature and the key it must be made by.
#[derive(Clone)]
pub struct Signed {
    pub signature: Signature,
    pub key: TrustedKey,
}

/// Checks a signature on a thread of its own while a download hands it the
/// data, chunk by chunk.
pub struct StreamCheck {
    chunks: mpsc::UnboundedSender<Vec<u8>>,
    result: tokio::task::JoinHandle<Result<(), SignatureError>>,
}

impl StreamCheck {
    pub fn start(signed: Signed) -> Self {
        let (chunks, receiver) = mpsc::unbounded_channel();
        let result = tokio::task::spawn_blocking(move || {
            signed.signature.verify(
                &signed.key,
                ChunkReader {
                    chunks: receiver,
                    chunk: Vec::new(),
                    at: 0,
                },
            )
        });
        StreamCheck { chunks, result }
    }

    pub fn feed(&self, chunk: &[u8]) {
        let _ = self.chunks.send(chunk.to_vec());
    }

    /// The data has all been fed.
    pub async fn finish(self) -> Result<(), SignatureError> {
        drop(self.chunks);
        self.result
            .await
            .map_err(|err| SignatureError::Mismatch(err.to_string()))?
    }
}

struct ChunkReader {
    chunks: mpsc::UnboundedReceiver<Vec<u8>>,
    chunk: Vec<u8>,
    at: usize,
}

impl Read for ChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.chunk.len() {
            match self.chunks.blocking_recv() {
                Some(chunk) => {
                    self.chunk = chunk;
                    self.at = 0;
                }
                None => return Ok(0),
            }
        }
        let len = buf.len().min(self.chunk.len() - self.at);
        buf[..len].copy_from_slice(&self.chunk[self.at..self.at + len]);
        self.at += len;
        Ok(len)
    }
}

/// MD5 of a stream, from the hashers `pgp` already carries; a closure, since
/// `pgp` does not export its hashers' trait.
pub struct Md5(Box<Step>);

/// Takes a chunk, or with None, gives the digest.
type Step = dyn FnMut(Option<&[u8]>) -> Option<[u8; 16]> + Send;

impl Md5 {
    pub fn new() -> Self {
        let mut hasher = HashAlgorithm::Md5.new_hasher().ok();
        Md5(Box::new(move |chunk| {
            let hasher = hasher.as_mut()?;
            match chunk {
                Some(chunk) => {
                    hasher.update(chunk);
                    None
                }
                None => hasher.finalize_reset().as_ref().try_into().ok(),
            }
        }))
    }

    pub fn update(&mut self, chunk: &[u8]) {
        (self.0)(Some(chunk));
    }

    /// None only if `pgp` were built without MD5.
    pub fn finish(mut self) -> Option<[u8; 16]> {
        (self.0)(None)
    }
}

/// What reading a file once gave.
pub struct FileCheck {
    pub sha256: [u8; 32],
    pub md5: Option<[u8; 16]>,
    /// None when there was no signature to check.
    pub signature: Option<Result<(), SignatureError>>,
}

/// Reads `path` once for its SHA-256, its MD5 and, given one, its signature.
/// Blocking: run it on a blocking thread.
pub fn check_file(path: &Path, signed: Option<&Signed>) -> std::io::Result<FileCheck> {
    let mut tee = Tee {
        inner: std::fs::File::open(path)?,
        sha256: Sha256::default(),
        md5: Md5::new(),
        error: None,
    };
    let signature = signed.map(|signed| signed.signature.verify(&signed.key, &mut tee));
    std::io::copy(&mut tee, &mut std::io::sink())?;
    if let Some(err) = tee.error.take() {
        return Err(err);
    }
    Ok(FileCheck {
        sha256: tee.sha256.finish(),
        md5: tee.md5.finish(),
        signature,
    })
}

/// Hashes what passes through; a read error is kept, since the signature
/// check would only report it as a mismatch.
struct Tee<R> {
    inner: R,
    sha256: Sha256,
    md5: Md5,
    error: Option<std::io::Error>,
}

impl<R: Read> Read for Tee<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.inner.read(buf) {
            Ok(read) => {
                self.sha256.update(&buf[..read]);
                self.md5.update(&buf[..read]);
                Ok(read)
            }
            Err(err) => {
                let kind = err.kind();
                self.error.get_or_insert(err);
                Err(kind.into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ochre_core::provider::hex;

    const TEST_KEY: &str = include_str!("../fixtures/gpg/test-key.asc");
    const DATA: &[u8] = include_bytes!("../fixtures/gpg/data.txt");
    const GOOD: &str = include_str!("../fixtures/gpg/data.txt.asc");
    const OTHER_KEY: &str = include_str!("../fixtures/gpg/data.txt.other.asc");
    const MYSQL_8_4_13_1: &str = include_str!("../fixtures/gpg/mysql-8.4.13.1-winx64.zip.asc");

    fn test_key() -> TrustedKey {
        // The test key expires on 2028-12-02.
        TrustedKey::parse(TEST_KEY, UNIX_EPOCH + Duration::from_secs(1_859_401_796)).unwrap()
    }

    #[test]
    fn a_good_signature_passes_and_a_changed_byte_fails() {
        let signature = Signature::parse(GOOD).unwrap();
        signature.verify(&test_key(), DATA).unwrap();
        let mut changed = DATA.to_vec();
        changed[3] ^= 1;
        let err = signature.verify(&test_key(), &changed[..]).unwrap_err();
        assert!(err.is_mismatch(), "{err}");
    }

    #[test]
    fn another_keys_signature_cannot_be_checked() {
        let signature = Signature::parse(OTHER_KEY).unwrap();
        let err = signature.verify(&test_key(), DATA).unwrap_err();
        assert!(
            matches!(err, SignatureError::OtherKey(ref id) if id == "c1a8c999dcdb30d3"),
            "{err}"
        );
        assert!(!err.is_mismatch());
    }

    #[test]
    fn a_signature_made_after_the_key_expired_cannot_be_checked() {
        let expired = TrustedKey::parse(TEST_KEY, UNIX_EPOCH).unwrap();
        let err = Signature::parse(GOOD)
            .unwrap()
            .made_by(&expired)
            .unwrap_err();
        assert!(matches!(err, SignatureError::AfterExpiry), "{err}");
    }

    #[test]
    fn every_build_in_ochres_list_is_signed_by_mysqls_key() {
        use ochre_core::provider::Provider;
        let key = TrustedKey::mysql().unwrap();
        let catalog = ochre_core::provider::mysql::MysqlProvider
            .list_versions(&[])
            .unwrap();
        assert!(!catalog.artifacts.is_empty());
        for artifact in &catalog.artifacts {
            let text = artifact.signature.as_deref().unwrap();
            Signature::parse(text)
                .unwrap()
                .made_by(&key)
                .unwrap_or_else(|err| panic!("{}: {err}", artifact.version));
        }
    }

    #[test]
    fn mysqls_key_signs_mysqls_builds() {
        let key = TrustedKey::mysql().unwrap();
        assert_eq!(
            format!("{:X}", key.key.fingerprint()),
            "BCA43417C3B485DD128EC6D4B7B3B788A8D3785C"
        );
        Signature::parse(MYSQL_8_4_13_1)
            .unwrap()
            .made_by(&key)
            .unwrap();
        assert!(
            Signature::parse(MYSQL_8_4_13_1)
                .unwrap()
                .made_by(&test_key())
                .is_err()
        );
        assert!(matches!(
            Signature::parse("<html>Not Found</html>"),
            Err(SignatureError::Unreadable(_))
        ));
    }

    #[tokio::test]
    async fn a_stream_is_checked_chunk_by_chunk() {
        let signed = Signed {
            signature: Signature::parse(GOOD).unwrap(),
            key: test_key(),
        };
        let check = StreamCheck::start(signed.clone());
        for chunk in DATA.chunks(5) {
            check.feed(chunk);
        }
        check.finish().await.unwrap();
        let check = StreamCheck::start(signed);
        check.feed(&DATA[..10]);
        assert!(check.finish().await.unwrap_err().is_mismatch());
    }

    #[test]
    fn a_file_is_read_once_for_both_hashes_and_its_signature() {
        let dir = std::env::temp_dir().join(format!("ochre-sig-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.txt");
        std::fs::write(&path, DATA).unwrap();
        let signed = Signed {
            signature: Signature::parse(GOOD).unwrap(),
            key: test_key(),
        };
        let checked = check_file(&path, Some(&signed)).unwrap();
        assert!(matches!(checked.signature, Some(Ok(()))));
        let unsigned = check_file(&path, None).unwrap();
        assert!(unsigned.signature.is_none());
        assert_eq!(checked.sha256, unsigned.sha256);
        assert_eq!(hex(&checked.md5.unwrap()), md5_of_data());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn md5_of_data() -> String {
        let mut md5 = Md5::new();
        md5.update(&DATA[..4]);
        md5.update(&DATA[4..]);
        hex(&md5.finish().unwrap())
    }

    #[test]
    fn md5_of_a_stream() {
        let mut md5 = Md5::new();
        md5.update(b"a");
        md5.update(b"bc");
        assert_eq!(
            hex(&md5.finish().unwrap()),
            "900150983cd24fb0d6963f7d28e17f72"
        );
    }
}
