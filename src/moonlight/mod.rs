//! The Moonlight protocol, as Sunshine (and GeForce Experience) speak it:
//! nvhttp for finding, pairing with and asking PCs, moonlight-common-c for
//! pairing's cryptography and, later, the stream.

mod discover;
#[cfg(test)]
mod fake;
pub mod http;
pub mod nvhttp;

use crate::backend::{Cancel, Discovery, Error, Game, Host, Status, StreamBackend};
use moonlight_sys::{ClientKeyPair, Pairing, PairingError, PairingStep};
use openssl::pkey::{PKey, Private};
use openssl::x509::X509;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::time::Duration;

/// nvhttp's ports, when a PC says nothing else.
pub const HTTP_PORT: u16 = 47989;
pub const HTTPS_PORT: u16 = 47984;
/// The PC shows it in its list of paired devices.
const DEVICE_NAME: &str = "Matte";
const TIMEOUT: Duration = Duration::from_secs(10);

/// The client's identity: its certificate and key, which a PC learns when
/// pairing and checks on every request after, and its id.
pub struct Identity {
    keys: ClientKeyPair,
    cert: X509,
    key: PKey<Private>,
    unique_id: String,
}

impl Identity {
    /// The one in `dir`, or a new one written there.
    pub fn load_or_create(dir: &Path) -> std::io::Result<Identity> {
        let (cert_path, key_path, id_path) = (dir.join("client.crt"), dir.join("client.key"), dir.join("uniqueid"));
        if let (Ok(cert_pem), Ok(key_pem), Ok(id)) =
            (std::fs::read_to_string(&cert_path), std::fs::read_to_string(&key_path), std::fs::read_to_string(&id_path))
        {
            match Identity::from_parts(ClientKeyPair { cert_pem, key_pem }, id.trim().to_string()) {
                Some(i) => return Ok(i),
                None => log::warn!("stream: the client's identity in {} is broken: a new one", dir.display()),
            }
        }
        // RSA 2048: GeForce Experience pairs with nothing else.
        let keys = ClientKeyPair::generate_rsa(2048).ok_or_else(|| std::io::Error::other("can't make a client certificate"))?;
        let mut raw = [0u8; 8];
        openssl::rand::rand_bytes(&mut raw).map_err(std::io::Error::other)?;
        let unique_id: String = raw.iter().map(|b| format!("{b:02X}")).collect();
        std::fs::create_dir_all(dir)?;
        write_private(&key_path, keys.key_pem.as_bytes())?;
        std::fs::write(&cert_path, &keys.cert_pem)?;
        std::fs::write(&id_path, &unique_id)?;
        log::info!("stream: a new client identity, {unique_id}");
        Identity::from_parts(keys, unique_id).ok_or_else(|| std::io::Error::other("the new client certificate doesn't parse"))
    }

    fn from_parts(keys: ClientKeyPair, unique_id: String) -> Option<Identity> {
        let cert = X509::from_pem(keys.cert_pem.as_bytes()).ok()?;
        let key = PKey::private_key_from_pem(keys.key_pem.as_bytes()).ok()?;
        let valid_id = !unique_id.is_empty() && unique_id.bytes().all(|b| b.is_ascii_alphanumeric());
        valid_id.then_some(Identity { keys, cert, key, unique_id })
    }
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(data)
}

/// `host[:port]`, `[v6]:port` or a bare IPv6 address: the host and the
/// HTTP port.
pub fn split_address(address: &str) -> Result<(String, u16), Error> {
    let address = address.trim();
    let bad = || Error::Network(format!("{address}: not an address"));
    let (host, port) = if let Some(rest) = address.strip_prefix('[') {
        let (host, after) = rest.split_once(']').ok_or_else(bad)?;
        (host, after.strip_prefix(':'))
    } else if address.matches(':').count() == 1 {
        let (host, port) = address.split_once(':').ok_or_else(bad)?;
        (host, Some(port))
    } else {
        (address, None)
    };
    let port = match port {
        Some(p) => p.parse::<u16>().ok().filter(|p| *p != 0).ok_or_else(bad)?,
        None => HTTP_PORT,
    };
    if host.is_empty() || host.contains(|c: char| c.is_whitespace() || c == '/' || c == '?' || c == '#' || c == '@') {
        return Err(bad());
    }
    Ok((host.to_string(), port))
}

pub struct Moonlight {
    id: Identity,
}

impl Moonlight {
    pub fn new(id: Identity) -> Moonlight {
        Moonlight { id }
    }

    fn query(&self, extra: &str) -> String {
        nvhttp::query(&self.id.unique_id, extra)
    }

    /// A request over TLS to a paired PC.
    fn https(&self, host: &Host, path: &str, extra: &str) -> Result<Vec<u8>, Error> {
        let pem = host.server_cert.as_deref().ok_or_else(|| Error::Protocol("not paired".into()))?;
        let server = X509::from_pem(pem.as_bytes()).map_err(|e| Error::Tls(e.to_string()))?;
        let (name, _) = split_address(&host.address)?;
        let tls = http::Tls { cert: &self.id.cert, key: &self.id.key, server: &server };
        http::get(&name, host.https_port.unwrap_or(HTTPS_PORT), path, &self.query(extra), Some(tls), Some(TIMEOUT), &Cancel::default())
    }
}

impl StreamBackend for Moonlight {
    fn probe(&self, address: &str, known: &[Host]) -> Result<Host, Error> {
        let (name, port) = split_address(address)?;
        let body = http::get(&name, port, "/serverinfo", &self.query(""), None, Some(TIMEOUT), &Cancel::default())?;
        let info = nvhttp::parse_serverinfo(&body)?;
        let known = known.iter().find(|k| k.id == info.id);
        let mut host = Host {
            id: info.id,
            name: info.name,
            address: address.trim().to_string(),
            server_cert: known.and_then(|k| k.server_cert.clone()),
            mac: info.mac.or_else(|| known.and_then(|k| k.mac.clone())),
            https_port: Some(info.https_port),
            status: Status::Online { paired: false, current_game: info.current_game },
        };
        if host.paired() {
            // Over TLS the PC says whether it still knows this TV (it may
            // have been told to forget it) and what it streams.
            match self.https(&host, "/serverinfo", "").and_then(|b| nvhttp::parse_serverinfo(&b)) {
                Ok(i) if i.paired => {
                    host.status = Status::Online { paired: true, current_game: i.current_game };
                    host.mac = i.mac.or(host.mac);
                }
                Ok(_) => log::info!("stream: {} doesn't know this TV any more", host.name),
                // Sunshine refuses the TLS handshake of a client it forgot.
                Err(e) => log::info!("stream: {} over TLS: {e}", host.name),
            }
        }
        Ok(host)
    }

    fn discover(&self, found: Sender<String>) -> Result<Discovery, Error> {
        discover::browse(found)
    }

    fn pairing_pin(&self) -> String {
        moonlight_sys::pairing_pin().unwrap_or_else(|| {
            // Never seen: the library's PIN comes from OpenSSL's random.
            let mut b = [0u8; 2];
            let _ = openssl::rand::rand_bytes(&mut b);
            format!("{:04}", u16::from_le_bytes(b) % 10000)
        })
    }

    fn pair(&self, host: &Host, pin: &str, cancel: &Cancel) -> Result<Host, Error> {
        let mut pairing = Pairing::new(pin, &self.id.keys, &self.id.unique_id, DEVICE_NAME).ok_or_else(|| Error::Protocol("pairing can't start".into()))?;
        let (name, port) = split_address(&host.address)?;
        let mut answer: Option<Vec<u8>> = None;
        let mut server_cert = None;
        let mut last_error = None;
        loop {
            match pairing.next(answer.as_deref()) {
                PairingStep::Send(req) => {
                    let unpair = req.path == "/unpair";
                    if cancel.cancelled() && !unpair {
                        // No answer: the library tells the PC to forget it.
                        answer = None;
                        continue;
                    }
                    if req.unverified_cert.is_some() {
                        server_cert.clone_from(&req.unverified_cert);
                    }
                    // /unpair goes out even when cancelled: the PC must hear it.
                    let quiet = Cancel::default();
                    let watch = if unpair { &quiet } else { cancel };
                    let result = if req.https {
                        let pem = req.unverified_cert.as_deref().unwrap_or_default();
                        X509::from_pem(pem.as_bytes()).map_err(|e| Error::Tls(e.to_string())).and_then(|server| {
                            let tls = http::Tls { cert: &self.id.cert, key: &self.id.key, server: &server };
                            http::get(&name, host.https_port.unwrap_or(HTTPS_PORT), &req.path, &req.query, Some(tls), req.timeout, watch)
                        })
                    } else {
                        http::get(&name, port, &req.path, &req.query, None, req.timeout, watch)
                    };
                    answer = match result {
                        Ok(body) => Some(body),
                        Err(e) => {
                            log::info!("stream: pairing with {}: {}: {e}", host.name, req.path);
                            last_error = Some(e);
                            None
                        }
                    };
                }
                PairingStep::Paired => {
                    log::info!("stream: paired with {}", host.name);
                    let current_game = match host.status {
                        Status::Online { current_game, .. } => current_game,
                        _ => 0,
                    };
                    return Ok(Host { server_cert, status: Status::Online { paired: true, current_game }, ..host.clone() });
                }
                PairingStep::Failed(e) => {
                    log::info!("stream: pairing with {} failed: {e:?}", host.name);
                    if cancel.cancelled() {
                        return Err(Error::Cancelled);
                    }
                    return Err(match e {
                        PairingError::IncorrectPin => Error::WrongPin,
                        PairingError::AlreadyInProgress => Error::Busy,
                        PairingError::ServerError => Error::Refused(0, "the PC refused to pair".into()),
                        PairingError::MissingResponse => last_error.unwrap_or_else(|| Error::Network("no answer".into())),
                        other => Error::Protocol(format!("pairing: {other:?}")),
                    });
                }
            }
        }
    }

    fn games(&self, host: &Host) -> Result<Vec<Game>, Error> {
        nvhttp::parse_applist(&self.https(host, "/applist", "")?)
    }

    fn cover(&self, host: &Host, game: u32) -> Result<Vec<u8>, Error> {
        self.https(host, "/appasset", &format!("appid={game}&AssetType=2&AssetIdx=0"))
    }

    fn forget(&self, host: &Host) -> Result<(), Error> {
        let (name, port) = split_address(&host.address)?;
        http::get(&name, port, "/unpair", &self.query(""), None, Some(TIMEOUT), &Cancel::default()).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let ok = |a: &str| split_address(a).unwrap();
        assert_eq!(ok("192.168.1.20"), ("192.168.1.20".into(), 47989));
        assert_eq!(ok(" gaming-pc.lan:48000 "), ("gaming-pc.lan".into(), 48000));
        assert_eq!(ok("[fe80::1]:47989"), ("fe80::1".into(), 47989));
        assert_eq!(ok("[fd00::20]"), ("fd00::20".into(), 47989));
        assert_eq!(ok("fd00::20"), ("fd00::20".into(), 47989));
        for bad in ["", ":47989", "pc:0", "pc:99999", "pc:http", "http://pc/", "a b", "[fd00::1"] {
            assert!(split_address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_identity_is_kept() {
        let dir = std::env::temp_dir().join(format!("matte-stream-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = Identity::load_or_create(&dir).unwrap();
        assert_eq!(first.unique_id.len(), 16);
        let again = Identity::load_or_create(&dir).unwrap();
        assert_eq!(again.unique_id, first.unique_id);
        assert_eq!(again.keys.cert_pem, first.keys.cert_pem);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dir.join("client.key")).unwrap().permissions().mode() & 0o777, 0o600);
        // A broken one is replaced.
        std::fs::write(dir.join("client.crt"), "not a certificate").unwrap();
        let fresh = Identity::load_or_create(&dir).unwrap();
        assert_ne!(fresh.unique_id, first.unique_id);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
