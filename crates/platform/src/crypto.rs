// SPDX-License-Identifier: GPL-3.0-or-later

//! Signature checks with Windows' own cryptography (CNG).

use windows::Win32::Foundation::STATUS_SUCCESS;
use windows::Win32::Security::Cryptography::{
    BCRYPT_KEY_HANDLE, BCRYPT_PAD_PKCS1, BCRYPT_PKCS1_PADDING_INFO, BCRYPT_SHA384_ALGORITHM,
    BCryptDestroyKey, BCryptVerifySignature, CERT_PUBLIC_KEY_INFO, CRYPT_IMPORT_PUBLIC_KEY_FLAGS,
    CryptDecodeObjectEx, CryptImportPublicKeyInfoEx2, X509_ASN_ENCODING, X509_PUBLIC_KEY_INFO,
};

use crate::PlatformError;

/// Whether `signature` is an RSA PKCS#1 v1.5 signature over a SHA-384
/// `digest` by the key in `public_key`, a DER `SubjectPublicKeyInfo` (the
/// body of a PEM `PUBLIC KEY`). An error when the key cannot be read.
pub fn rsa_sha384_signed(
    public_key: &[u8],
    digest: &[u8; 48],
    signature: &[u8],
) -> Result<bool, PlatformError> {
    let key = Key::import(public_key)?;
    let padding = BCRYPT_PKCS1_PADDING_INFO {
        pszAlgId: BCRYPT_SHA384_ALGORITHM,
    };
    // SAFETY: `key` is a valid key handle until dropped; `padding` and its
    // static algorithm name outlive the call; the slices are only read.
    let status = unsafe {
        BCryptVerifySignature(
            key.0,
            Some(std::ptr::from_ref(&padding).cast()),
            digest,
            signature,
            BCRYPT_PAD_PKCS1,
        )
    };
    match status {
        STATUS_SUCCESS => Ok(true),
        // STATUS_INVALID_SIGNATURE, or a refusal such as a signature of the
        // wrong length.
        _ => Ok(false),
    }
}

struct Key(BCRYPT_KEY_HANDLE);

impl Key {
    fn import(der: &[u8]) -> Result<Self, PlatformError> {
        let os = |call: &'static str| {
            move |err: windows::core::Error| PlatformError::Os {
                call,
                source: std::io::Error::from_raw_os_error(err.code().0),
            }
        };
        let mut size = 0u32;
        // SAFETY: a size query: no output buffer, `size` is written.
        unsafe {
            CryptDecodeObjectEx(
                X509_ASN_ENCODING,
                X509_PUBLIC_KEY_INFO,
                der,
                0,
                None,
                None,
                &mut size,
            )
        }
        .map_err(os("CryptDecodeObjectEx"))?;
        // u64s: the structure decoded into it needs pointer alignment.
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: `buffer` holds at least `size` bytes, aligned for the
        // structure; `der` is only read.
        unsafe {
            CryptDecodeObjectEx(
                X509_ASN_ENCODING,
                X509_PUBLIC_KEY_INFO,
                der,
                0,
                None,
                Some(buffer.as_mut_ptr().cast()),
                &mut size,
            )
        }
        .map_err(os("CryptDecodeObjectEx"))?;
        let info: *const CERT_PUBLIC_KEY_INFO = buffer.as_ptr().cast();
        let mut key = BCRYPT_KEY_HANDLE::default();
        // SAFETY: `info` points into `buffer`, alive for the call, as
        // CryptDecodeObjectEx wrote it; `key` receives a handle we destroy.
        unsafe {
            CryptImportPublicKeyInfoEx2(
                X509_ASN_ENCODING,
                info,
                CRYPT_IMPORT_PUBLIC_KEY_FLAGS(0),
                None,
                &mut key,
            )
        }
        .map_err(os("CryptImportPublicKeyInfoEx2"))?;
        Ok(Key(key))
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle came from CryptImportPublicKeyInfoEx2 and is
        // destroyed once.
        let _ = unsafe { BCryptDestroyKey(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // An RSA-2048 key made for this test with openssl, its signature
    // (`openssl dgst -sha384 -sign`) over a short message, and the
    // message's SHA-384.
    const PUBLIC_KEY: &str = include_str!("../fixtures/rsa-test.pub");
    const SIGNATURE: &str = include_str!("../fixtures/rsa-test.sig.b64");
    const DIGEST: &str = include_str!("../fixtures/rsa-test.sha384");

    fn der(pem: &str) -> Vec<u8> {
        let body: String = pem
            .lines()
            .filter(|line| !line.starts_with("-----"))
            .collect();
        decode(&body)
    }

    fn decode(text: &str) -> Vec<u8> {
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        let (mut acc, mut bits) = (0u32, 0);
        for byte in text
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace() && *byte != b'=')
        {
            let value = alphabet.iter().position(|a| *a == byte).expect("base64") as u32;
            acc = (acc << 6) | value;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        out
    }

    fn digest() -> [u8; 48] {
        let mut digest = [0u8; 48];
        for (byte, pair) in digest.iter_mut().zip(DIGEST.trim().as_bytes().chunks(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).expect("hex"), 16).expect("hex");
        }
        digest
    }

    #[test]
    fn a_good_signature_passes_and_a_changed_byte_fails() {
        let key = der(PUBLIC_KEY);
        let signature = decode(SIGNATURE);
        assert!(rsa_sha384_signed(&key, &digest(), &signature).unwrap());

        let mut changed = digest();
        changed[0] ^= 1;
        assert!(!rsa_sha384_signed(&key, &changed, &signature).unwrap());

        let mut bad = signature.clone();
        bad[10] ^= 1;
        assert!(!rsa_sha384_signed(&key, &digest(), &bad).unwrap());
        assert!(!rsa_sha384_signed(&key, &digest(), &signature[1..]).unwrap());
    }

    #[test]
    fn a_key_that_is_not_one_is_an_error() {
        assert!(rsa_sha384_signed(b"not a key", &[0; 48], &[0; 256]).is_err());
    }
}
