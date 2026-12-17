//! The few HTTP GETs nvhttp needs, plain or over TLS: one request per
//! connection (`Connection: close`), as Moonlight's clients do.
//!
//! Over TLS the app shows its own certificate and trusts exactly one: the
//! PC's, as pairing kept it (no authority, no host name: a PC on a home
//! network has neither).
//!
//! `fetch` gets a public `https://` URL (the games' details, from the
//! stores), checked as a browser does: the usual authorities, the name.

use crate::backend::{Cancel, Error};
use openssl::pkey::{PKey, Private};
use openssl::ssl::{SslConnector, SslMethod, SslVerifyMode};
use openssl::x509::X509;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// The longest answer taken: a game's cover is the biggest.
const MAX_BODY: u64 = 32 << 20;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// The client's certificate and key, and the PC's certificate to trust.
pub struct Tls<'a> {
    pub cert: &'a X509,
    pub key: &'a PKey<Private>,
    pub server: &'a X509,
}

/// `GET path?query` from `host:port`. `timeout`: for each read, `None` to
/// wait as long as it takes (the connection itself times out after 5 s).
pub fn get(host: &str, port: u16, path: &str, query: &str, tls: Option<Tls>, timeout: Option<Duration>, cancel: &Cancel) -> Result<Vec<u8>, Error> {
    let stream = connect(host, port)?;
    cancel.watch(&stream);
    stream.set_read_timeout(timeout).map_err(net)?;
    stream.set_write_timeout(Some(CONNECT_TIMEOUT)).map_err(net)?;
    let target = if query.is_empty() { path.to_string() } else { format!("{path}?{query}") };
    let authority = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    let request = format!("GET {target} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nAccept: */*\r\n\r\n");
    let raw = match tls {
        None => exchange(stream, &request),
        Some(tls) => {
            let connector = connector(&tls)?;
            let mut config = connector.configure().map_err(tls_err)?;
            config.set_verify_hostname(false);
            config.set_use_server_name_indication(false);
            let tls_stream = config.connect("", stream).map_err(|e| Error::Tls(e.to_string()))?;
            exchange(tls_stream, &request)
        }
    };
    let raw = raw.map_err(|e| if cancel.cancelled() { Error::Cancelled } else { net(e) })?;
    if cancel.cancelled() {
        return Err(Error::Cancelled);
    }
    parse_response(&raw)
}

/// The longest a store's answer may take, per read.
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// `GET` a public `https://` URL (`//host/...` too, as GOG writes them),
/// following a few redirects.
pub fn fetch(url: &str) -> Result<Vec<u8>, Error> {
    let mut url = url.to_string();
    for _ in 0..4 {
        let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("//")).ok_or_else(|| Error::Protocol(format!("not https: {url}")))?;
        let (host, target) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let stream = connect(host, 443)?;
        stream.set_read_timeout(Some(FETCH_TIMEOUT)).map_err(net)?;
        stream.set_write_timeout(Some(CONNECT_TIMEOUT)).map_err(net)?;
        let tls = public_tls()?.connect(host, stream).map_err(|e| Error::Tls(e.to_string()))?;
        let request = format!(
            "GET {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: */*\r\nUser-Agent: matte-stream/{} (a Matte TV app)\r\n\r\n",
            env!("CARGO_PKG_VERSION")
        );
        let raw = exchange(tls, &request).map_err(net)?;
        match redirect(&raw) {
            Some(next) if next.starts_with('/') => url = format!("https://{host}{next}"),
            Some(next) => url = next,
            None => return parse_response(&raw),
        }
    }
    Err(Error::Protocol("too many redirects".into()))
}

/// Where a 3xx answer sends to.
fn redirect(raw: &[u8]) -> Option<String> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let code: u32 = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    if !(300..400).contains(&code) {
        return None;
    }
    lines.filter_map(|l| l.split_once(':')).find(|(n, _)| n.eq_ignore_ascii_case("location")).map(|(_, v)| v.trim().to_string())
}

/// A connector that trusts the usual authorities, built once.
fn public_tls() -> Result<&'static SslConnector, Error> {
    static CONNECTOR: std::sync::OnceLock<Result<SslConnector, String>> = std::sync::OnceLock::new();
    let built = CONNECTOR.get_or_init(|| {
        let mut b = SslConnector::builder(SslMethod::tls_client()).map_err(|e| e.to_string())?;
        let mut store = openssl::x509::store::X509StoreBuilder::new().map_err(|e| e.to_string())?;
        for root in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
            if let Ok(cert) = X509::from_der(root.as_ref()) {
                let _ = store.add_cert(cert);
            }
        }
        b.set_verify_cert_store(store.build()).map_err(|e| e.to_string())?;
        Ok(b.build())
    });
    built.as_ref().map_err(|e| Error::Tls(e.clone()))
}

fn connect(host: &str, port: u16) -> Result<TcpStream, Error> {
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs().map_err(|e| Error::Network(format!("{host}: {e}")))?.collect();
    let mut last = Error::Network(format!("{host}: no address"));
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(s) => return Ok(s),
            Err(e) => last = net(e),
        }
    }
    Err(last)
}

fn connector(tls: &Tls) -> Result<SslConnector, Error> {
    let mut b = SslConnector::builder(SslMethod::tls_client()).map_err(tls_err)?;
    b.set_certificate(tls.cert).map_err(tls_err)?;
    b.set_private_key(tls.key).map_err(tls_err)?;
    let pinned = tls.server.to_der().map_err(tls_err)?;
    // The PC's certificate is self-signed: OpenSSL's own check fails, and
    // only one thing matters: the certificate it shows is the pinned one
    // (the handshake proves it has its key). Certificates above it in a
    // chain, if it sends some, don't matter.
    b.set_verify_callback(SslVerifyMode::PEER, move |_, store| {
        if store.error_depth() > 0 {
            return true;
        }
        store.current_cert().and_then(|c| c.to_der().ok()).is_some_and(|der| der == pinned)
    });
    Ok(b.build())
}

fn exchange(mut s: impl Read + Write, request: &str) -> std::io::Result<Vec<u8>> {
    s.write_all(request.as_bytes())?;
    s.flush()?;
    let mut raw = Vec::new();
    // Headers on top of the biggest body.
    s.take(MAX_BODY + 64 * 1024).read_to_end(&mut raw)?;
    Ok(raw)
}

/// The body of a whole HTTP/1.1 response, if its status is 200.
pub fn parse_response(raw: &[u8]) -> Result<Vec<u8>, Error> {
    let bad = |what: &str| Error::Protocol(format!("HTTP: {what}"));
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| bad("no end of headers"))?;
    let head = std::str::from_utf8(&raw[..end]).map_err(|_| bad("headers not text"))?;
    let body = &raw[end + 4..];
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let (version, code) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    if !version.starts_with("HTTP/1.") {
        return Err(bad(status_line));
    }
    let code: u32 = code.parse().map_err(|_| bad(status_line))?;
    let mut chunked = false;
    let mut length = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if name.eq_ignore_ascii_case("transfer-encoding") && value.eq_ignore_ascii_case("chunked") {
            chunked = true;
        } else if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.parse::<usize>().map_err(|_| bad("Content-Length"))?);
        }
    }
    let body = if chunked {
        dechunk(body).ok_or_else(|| bad("broken chunks"))?
    } else if let Some(n) = length {
        body.get(..n).ok_or_else(|| bad("body cut short"))?.to_vec()
    } else {
        body.to_vec()
    };
    if code != 200 {
        return Err(Error::Refused(code, String::new()));
    }
    Ok(body)
}

fn dechunk(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = data.windows(2).position(|w| w == b"\r\n")?;
        let size = std::str::from_utf8(&data[..eol]).ok()?.split(';').next()?.trim();
        let size = usize::from_str_radix(size, 16).ok()?;
        data = &data[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(data.get(..size)?);
        data = data.get(size + 2..)?;
    }
}

fn net(e: std::io::Error) -> Error {
    Error::Network(e.to_string())
}

fn tls_err(e: impl std::fmt::Display) -> Error {
    Error::Tls(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_by_length_and_by_chunks() {
        let r = b"HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: 5\r\n\r\nhello, and more";
        assert_eq!(parse_response(r).unwrap(), b"hello");
        let r = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n5\r\nhello\r\n7;x=1\r\n, world\r\n0\r\n\r\n";
        assert_eq!(parse_response(r).unwrap(), b"hello, world");
        let r = b"HTTP/1.0 200 OK\r\n\r\nto the end";
        assert_eq!(parse_response(r).unwrap(), b"to the end");
    }

    #[test]
    fn redirects_are_followed_where_they_say() {
        assert_eq!(redirect(b"HTTP/1.1 302 Found\r\nlocation: https://cdn.example/a.jpg\r\n\r\n").as_deref(), Some("https://cdn.example/a.jpg"));
        assert_eq!(redirect(b"HTTP/1.1 200 OK\r\nLocation: /b\r\n\r\nbody"), None);
    }

    #[test]
    fn errors_and_garbage() {
        assert_eq!(parse_response(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"), Err(Error::Refused(404, String::new())));
        assert!(matches!(parse_response(b"SSH-2.0-OpenSSH\r\n"), Err(Error::Protocol(_))));
        assert!(matches!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort"), Err(Error::Protocol(_))));
        assert!(matches!(parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n"), Err(Error::Protocol(_))));
    }
}
