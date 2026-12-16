//! moonlight-common-c, built statically (see build.rs): the raw API in
//! [`ffi`], generated from `Limelight.h` by `tools/bindgen.sh`, and safe
//! wrappers for what needs no session.
//!
//! The library keeps one connection's state in globals: one session at a
//! time, which is all a TV plays.

use std::ffi::{c_char, CStr};

// libcrypto: moonlight-common-c's control stream and pairing use it, and
// the static link needs it after the C libraries.
use openssl_sys as _;

#[allow(non_upper_case_globals, non_camel_case_types, non_snake_case, dead_code, clippy::all)]
pub mod ffi {
    include!("bindings.rs");
}

/// A C string the library owns for its whole life.
fn static_str(s: *const c_char) -> &'static str {
    if s.is_null() {
        return "";
    }
    // SAFETY: moonlight-common-c returns pointers to string literals here.
    unsafe { CStr::from_ptr(s) }.to_str().unwrap_or("")
}

/// The name of a connection stage (`ffi::STAGE_*`), for logs and errors.
pub fn stage_name(stage: u32) -> &'static str {
    // SAFETY: any int is accepted; out of range gives "unknown".
    static_str(unsafe { ffi::LiGetStageName(stage as i32) })
}

/// What `/launch` and `/resume` must carry in their query, after the app's
/// own parameters: the protocol features this library speaks.
pub fn launch_query() -> &'static str {
    // SAFETY: a static string.
    static_str(unsafe { ffi::LiGetLaunchUrlQueryParameters() })
}

/// A pairing PIN, from a secure random source: the user types it on the PC.
pub fn pairing_pin() -> Option<String> {
    // SAFETY: freed below with its own function.
    let pin = unsafe { ffi::LiGeneratePairingPin() };
    if pin.is_null() {
        return None;
    }
    // SAFETY: a NUL-terminated string the library allocated.
    let s = unsafe { CStr::from_ptr(pin) }.to_string_lossy().into_owned();
    unsafe { ffi::LiFreePairingPin(pin) };
    Some(s)
}

/// The client's identity: a self-signed certificate and its private key,
/// in PEM, that the PC learns when pairing.
#[derive(Clone)]
pub struct ClientKeyPair {
    pub cert_pem: String,
    pub key_pem: String,
}

impl std::fmt::Debug for ClientKeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientKeyPair").field("cert_pem", &self.cert_pem).finish_non_exhaustive()
    }
}

impl ClientKeyPair {
    /// A new RSA keypair of `bits` (GeForce Experience pairs only with
    /// 2048; Sunshine takes any), its certificate valid 20 years.
    pub fn generate_rsa(bits: u32) -> Option<ClientKeyPair> {
        let parameter = std::ffi::CString::new(bits.to_string()).ok()?;
        let config = ffi::CLIENT_KEYPAIR_CONFIG { algorithm: c"RSA".as_ptr(), parameter: parameter.as_ptr(), commonName: std::ptr::null(), validityDays: 0 };
        // SAFETY: the config and its strings outlive the call; the result is
        // freed below with its own function.
        let pair = unsafe { ffi::LiGenerateClientKeyPair(&config) };
        if pair.is_null() {
            return None;
        }
        // SAFETY: both fields are NUL-terminated strings the library owns.
        let (cert, key) = unsafe { ((*pair).clientCertPem, (*pair).clientKeyPem) };
        let result = (!cert.is_null() && !key.is_null()).then(|| ClientKeyPair {
            cert_pem: unsafe { CStr::from_ptr(cert) }.to_string_lossy().into_owned(),
            key_pem: unsafe { CStr::from_ptr(key) }.to_string_lossy().into_owned(),
        });
        unsafe { ffi::LiFreeClientKeyPair(pair) };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_have_names() {
        assert_eq!(stage_name(ffi::STAGE_RTSP_HANDSHAKE), "RTSP handshake");
        assert_eq!(stage_name(ffi::STAGE_MAX + 5), "unknown");
    }

    #[test]
    fn launch_query_names_features() {
        let q = launch_query();
        assert!(q.starts_with("&corever="), "{q}");
    }

    #[test]
    fn pins_are_four_digits() {
        let pin = pairing_pin().expect("a pin");
        assert_eq!(pin.len(), 4, "{pin}");
        assert!(pin.bytes().all(|b| b.is_ascii_digit()), "{pin}");
    }

    #[test]
    fn keypairs_through_openssl() {
        let pair = ClientKeyPair::generate_rsa(2048).expect("a keypair");
        assert!(pair.cert_pem.starts_with("-----BEGIN CERTIFICATE-----"), "{}", pair.cert_pem);
        assert!(pair.key_pem.contains("PRIVATE KEY-----"));
        assert!(ClientKeyPair::generate_rsa(7).is_none());
    }
}
