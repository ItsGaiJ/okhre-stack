// SPDX-License-Identifier: GPL-3.0-or-later

//! The current user's trusted root certificates (the `ROOT` store), where
//! Ochre's CA goes. No admin rights; Windows asks the user itself before a
//! root is added or removed.

use std::ffi::c_void;

use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::Security::Cryptography::{
    CERT_CONTEXT, CERT_NAME_SIMPLE_DISPLAY_TYPE, CERT_OPEN_STORE_FLAGS, CERT_QUERY_ENCODING_TYPE,
    CERT_STORE_ADD_REPLACE_EXISTING, CERT_STORE_OPEN_EXISTING_FLAG, CERT_STORE_PROV_SYSTEM_W,
    CERT_STORE_READONLY_FLAG, CERT_SYSTEM_STORE_CURRENT_USER, CertAddEncodedCertificateToStore,
    CertCloseStore, CertDeleteCertificateFromStore, CertDuplicateCertificateContext,
    CertEnumCertificatesInStore, CertFreeCertificateContext, CertGetNameStringW, CertOpenStore,
    HCERTSTORE, X509_ASN_ENCODING,
};
use windows::core::w;

use crate::PlatformError;

/// A certificate in the user's root store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootCert {
    pub der: Vec<u8>,
    /// The subject's common name, or another name Windows shows for it.
    pub name: String,
}

/// Every certificate in the current user's root store. It also shows the
/// machine's roots, which this user cannot remove.
pub fn user_roots() -> Result<Vec<RootCert>, PlatformError> {
    let store = Store::open(true)?;
    let mut roots = Vec::new();
    let mut previous: *mut CERT_CONTEXT = std::ptr::null_mut();
    loop {
        // SAFETY: `store` is open; `previous` is null or the context the last
        // call returned, which this call frees.
        let context = unsafe { CertEnumCertificatesInStore(store.0, Some(previous)) };
        if context.is_null() {
            break;
        }
        // SAFETY: a non-null context from the store is valid until the next
        // enumeration call frees it.
        roots.push(unsafe { root_cert(context) });
        previous = context;
    }
    Ok(roots)
}

/// Adds a certificate to the current user's root store; Windows shows its
/// own confirmation first. `Cancelled` when the user says no.
pub fn add_user_root(der: &[u8]) -> Result<(), PlatformError> {
    let store = Store::open(false)?;
    // SAFETY: `store` is open for writing; `der` is read only during the call.
    unsafe {
        CertAddEncodedCertificateToStore(
            Some(store.0),
            X509_ASN_ENCODING,
            der,
            CERT_STORE_ADD_REPLACE_EXISTING,
            None,
        )
    }
    .map_err(store_error("CertAddEncodedCertificateToStore"))
}

/// Removes the certificate with exactly these bytes from the current user's
/// root store; Windows asks first. False when it was not there.
pub fn remove_user_root(der: &[u8]) -> Result<bool, PlatformError> {
    let store = Store::open(false)?;
    let mut previous: *mut CERT_CONTEXT = std::ptr::null_mut();
    loop {
        // SAFETY: as in `user_roots`.
        let context = unsafe { CertEnumCertificatesInStore(store.0, Some(previous)) };
        if context.is_null() {
            return Ok(false);
        }
        // SAFETY: `context` is valid until freed below or by the next call.
        if unsafe { encoded(context) } == der {
            // SAFETY: the delete consumes (and frees) the duplicate, whatever
            // its outcome; the enumerated context is freed once, here, since
            // the enumeration stops.
            let deleted = unsafe {
                let duplicate = CertDuplicateCertificateContext(Some(context));
                let deleted = CertDeleteCertificateFromStore(duplicate);
                let _ = CertFreeCertificateContext(Some(context));
                deleted
            };
            return deleted
                .map(|()| true)
                .map_err(store_error("CertDeleteCertificateFromStore"));
        }
        previous = context;
    }
}

struct Store(HCERTSTORE);

impl Store {
    fn open(read_only: bool) -> Result<Store, PlatformError> {
        let mut flags = CERT_OPEN_STORE_FLAGS(CERT_SYSTEM_STORE_CURRENT_USER);
        if read_only {
            flags = flags | CERT_STORE_READONLY_FLAG | CERT_STORE_OPEN_EXISTING_FLAG;
        }
        // SAFETY: the system store provider takes the store's name as a
        // NUL-terminated UTF-16 string, here a static one.
        let store = unsafe {
            CertOpenStore(
                CERT_STORE_PROV_SYSTEM_W,
                CERT_QUERY_ENCODING_TYPE(0),
                None,
                flags,
                Some(w!("ROOT").as_ptr().cast::<c_void>()),
            )
        }
        .map_err(store_error("CertOpenStore"))?;
        Ok(Store(store))
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: the store was opened by `open` and is closed exactly once.
        unsafe {
            let _ = CertCloseStore(Some(self.0), 0);
        }
    }
}

/// # Safety
/// `context` must be a valid certificate context.
unsafe fn encoded<'a>(context: *const CERT_CONTEXT) -> &'a [u8] {
    // SAFETY: a valid context points to `cbCertEncoded` encoded bytes.
    unsafe {
        let context = &*context;
        std::slice::from_raw_parts(context.pbCertEncoded, context.cbCertEncoded as usize)
    }
}

/// # Safety
/// `context` must be a valid certificate context.
unsafe fn root_cert(context: *const CERT_CONTEXT) -> RootCert {
    // SAFETY: the caller guarantees `context`; the first call asks for the
    // length, the second fills a buffer of that length.
    let name = unsafe {
        let len = CertGetNameStringW(context, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, None);
        let mut buf = vec![0u16; len as usize];
        CertGetNameStringW(
            context,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            None,
            Some(&mut buf),
        );
        String::from_utf16_lossy(&buf)
            .trim_end_matches('\0')
            .to_owned()
    };
    RootCert {
        // SAFETY: as above.
        der: unsafe { encoded(context) }.to_vec(),
        name,
    }
}

fn store_error(call: &'static str) -> impl FnOnce(windows::core::Error) -> PlatformError {
    move |err| {
        if err.code() == ERROR_CANCELLED.to_hresult() {
            PlatformError::Cancelled
        } else {
            PlatformError::Os {
                call,
                source: err.into(),
            }
        }
    }
}
