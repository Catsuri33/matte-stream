//! moonlight-common-c, built statically (see build.rs): the raw API in
//! [`ffi`], generated from `Limelight.h` by `tools/bindgen.sh`, and safe
//! wrappers for what needs no session; and libopus (`opus`), which decodes
//! the sound the PC sends.//!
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

pub mod opus;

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

/// Why pairing ended without a pairing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingError {
    /// Out of memory, or a request that couldn't be made.
    Failed,
    /// The PIN typed on the PC isn't the one shown.
    IncorrectPin,
    Crypto,
    /// The PC answered something else than the protocol says.
    InvalidResponse,
    /// A request got no answer (the network, or the pairing was cancelled).
    MissingResponse,
    /// The PC is pairing with another device already.
    AlreadyInProgress,
    /// The PC refused (`paired` 0).
    ServerError,
    /// Older than the GameStream 7 generation (`appversion` major < 7).
    Other(i32),
}

impl PairingError {
    fn from_status(status: i32) -> PairingError {
        match status {
            ffi::LI_PS_FAILED => PairingError::Failed,
            ffi::LI_PS_INCORRECT_PIN => PairingError::IncorrectPin,
            ffi::LI_PS_CRYPTO_ERROR => PairingError::Crypto,
            ffi::LI_PS_INVALID_RESP => PairingError::InvalidResponse,
            ffi::LI_PS_MISSING_RESP => PairingError::MissingResponse,
            ffi::LI_PS_ALREADY_IN_PROGRESS => PairingError::AlreadyInProgress,
            ffi::LI_PS_SERVER_ERROR => PairingError::ServerError,
            other => PairingError::Other(other),
        }
    }
}

/// An HTTP request pairing needs sent to the PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingRequest {
    /// With its leading `/`: `/serverinfo`, `/pair` or `/unpair`.
    pub path: String,
    /// URL-encoded, without the `?`.
    pub query: String,
    /// To the PC's HTTPS port, with the client's certificate, and trusting
    /// only `unverified_cert` for this request.
    pub https: bool,
    /// The PC's certificate as it gave it: trusted for this request only,
    /// for good once pairing ends with [`PairingStep::Paired`].
    pub unverified_cert: Option<String>,
    /// `None`: wait as long as it takes (the PC waits for its user to type
    /// the PIN).
    pub timeout: Option<std::time::Duration>,
    /// A POST's body and content type; a GET without.
    pub body: Option<(String, Vec<u8>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingStep {
    /// Send it, and give [`Pairing::next`] the answer's body.
    Send(PairingRequest),
    Paired,
    Failed(PairingError),
}

/// Pairing with a PC by PIN: moonlight-common-c's state machine, the
/// requests sent by the caller (it owns the sockets and TLS).
pub struct Pairing(ffi::PPAIRING_CONTEXT);

// SAFETY: the context is plain heap state, used by one thread at a time
// (&mut self).
unsafe impl Send for Pairing {}

impl Pairing {
    /// `unique_id` alphanumeric; `device_name` shown by the PC (URL-safe
    /// ASCII, or the library's default).
    pub fn new(pin: &str, keys: &ClientKeyPair, unique_id: &str, device_name: &str) -> Option<Pairing> {
        let c = |s: &str| std::ffi::CString::new(s).ok();
        let (pin, cert, key, id, name) = (c(pin)?, c(&keys.cert_pem)?, c(&keys.key_pem)?, c(unique_id)?, c(device_name)?);
        let config = ffi::PAIRING_CONFIG {
            pin: pin.as_ptr(),
            clientCertPem: cert.as_ptr(),
            clientKeyPem: key.as_ptr(),
            uniqueId: id.as_ptr(),
            clientDeviceName: name.as_ptr(),
            appVersion: std::ptr::null(),
        };
        // SAFETY: the library copies every string before returning.
        let ctx = unsafe { ffi::LiAllocatePairingContext(&config) };
        (!ctx.is_null()).then_some(Pairing(ctx))
    }

    /// The next step, given the body of the last request's answer: `None`
    /// at first, and when a request failed (the PC is then told to forget
    /// the pairing, if it started).
    pub fn next(&mut self, answer: Option<&[u8]>) -> PairingStep {
        let mut request: ffi::PHTTP_REQUEST_DATA = std::ptr::null_mut();
        let (body, len) = match answer {
            Some(b) if !b.is_empty() => (b.as_ptr(), b.len()),
            _ => (std::ptr::null(), 0),
        };
        // SAFETY: the context is ours; the body outlives the call.
        let status = unsafe { ffi::LiNextPairingStep(self.0, &mut request, body, len) };
        match status {
            s if s == ffi::LI_PS_SEND_REQ as i32 && !request.is_null() => {
                // SAFETY: a request the library filled in; freed right after.
                let step = unsafe { PairingStep::Send(read_request(&*request)) };
                unsafe { ffi::LiFreeHttpRequestData(request) };
                step
            }
            s if s == ffi::LI_PS_OK as i32 => PairingStep::Paired,
            s if s == ffi::LI_PS_SEND_REQ as i32 => PairingStep::Failed(PairingError::Failed),
            s => PairingStep::Failed(PairingError::from_status(s)),
        }
    }
}

/// SAFETY: `r`'s pointers are NULL or valid, as the library fills them.
unsafe fn read_request(r: &ffi::HTTP_REQUEST_DATA) -> PairingRequest {
    let s = |p: *const c_char| (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned());
    let body = (!r.postBody.is_null()).then(|| {
        // SAFETY: postBodyLength bytes at postBody.
        let b = unsafe { std::slice::from_raw_parts(r.postBody, r.postBodyLength) }.to_vec();
        (s(r.contentType).unwrap_or_default(), b)
    });
    PairingRequest {
        path: s(r.path).unwrap_or_default(),
        query: s(r.query).unwrap_or_default(),
        https: r.useHttps,
        unverified_cert: s(r.unverifiedCertPem),
        timeout: (r.timeoutMs > 0).then(|| std::time::Duration::from_millis(r.timeoutMs.into())),
        body,
    }
}

impl Drop for Pairing {
    fn drop(&mut self) {
        // SAFETY: allocated by LiAllocatePairingContext, freed once.
        unsafe { ffi::LiFreePairingContext(self.0) }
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
    fn pairing_starts_by_asking_the_server_its_version() {
        let keys = ClientKeyPair::generate_rsa(2048).unwrap();
        let mut p = Pairing::new("1234", &keys, "0123456789ABCDEF", "matte").expect("a context");
        let PairingStep::Send(r) = p.next(None) else { panic!("a request") };
        assert_eq!(r.path, "/serverinfo");
        assert!(r.query.starts_with("uniqueid=0123456789ABCDEF&uuid="), "{}", r.query);
        assert!(!r.https && r.body.is_none());
        // No answer: nothing started on the PC, so no /unpair either.
        assert_eq!(p.next(None), PairingStep::Failed(PairingError::MissingResponse));
    }

    #[test]
    fn keypairs_through_openssl() {
        let pair = ClientKeyPair::generate_rsa(2048).expect("a keypair");
        assert!(pair.cert_pem.starts_with("-----BEGIN CERTIFICATE-----"), "{}", pair.cert_pem);
        assert!(pair.key_pem.contains("PRIVATE KEY-----"));
        assert!(ClientKeyPair::generate_rsa(7).is_none());
    }
}
