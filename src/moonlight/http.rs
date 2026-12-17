//! The few HTTP GETs nvhttp needs, plain or over TLS: one request per
//! connection (`Connection: close`), as Moonlight's clients do.
//!
//! Over TLS the app shows its own certificate and trusts exactly one: the
//! PC's, as pairing kept it (no authority, no host name: a PC on a home
//! network has neither).
//!
//! `fetch` gets a public `https://` URL (the games' details, from the
//! stores), checked as a browser does: the usual authorities, the name.
//! Those connections stay open a while after an answer, for the next one.

use crate::backend::{Cancel, Error};
use openssl::pkey::{PKey, Private};
use openssl::ssl::{SslConnector, SslMethod, SslStream, SslVerifyMode};
use openssl::x509::X509;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::time::{Duration, Instant};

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
            let tls_stream = config.connect("", stream).map_err(|e| if cancel.cancelled() { Error::Cancelled } else { Error::Tls(e.to_string()) })?;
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
/// A store's connection left open after an answer, for the next request:
/// a page's pictures come from one or two hosts, each request over its own
/// TLS handshake otherwise. Servers close theirs after a while.
const IDLE_FOR: Duration = Duration::from_secs(20);
/// Connections kept open, all hosts together (the pictures are asked a few
/// at a time).
const IDLE_MAX: usize = 8;

type Idle = (String, Instant, SslStream<TcpStream>);
static IDLE: Mutex<Vec<Idle>> = Mutex::new(Vec::new());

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
        let request = format!(
            "GET {target} HTTP/1.1\r\nHost: {host}\r\nConnection: keep-alive\r\nAccept: */*\r\nUser-Agent: matte-stream/{} (a Matte TV app)\r\n\r\n",
            env!("CARGO_PKG_VERSION")
        );
        let raw = over_tls(host, &request)?;
        match redirect(&raw) {
            Some(next) if next.starts_with('/') => url = format!("https://{host}{next}"),
            Some(next) => url = next,
            None => return parse_response(&raw),
        }
    }
    Err(Error::Protocol("too many redirects".into()))
}

/// `request` to `host`, on a connection left open if there is one (if it
/// was closed meanwhile, on a new one).
fn over_tls(host: &str, request: &str) -> Result<Vec<u8>, Error> {
    if let Some(mut tls) = idle(host) {
        if let Ok((raw, open)) = ask(&mut tls, request) {
            if open {
                keep(host, tls);
            }
            return Ok(raw);
        }
    }
    let stream = connect(host, 443)?;
    stream.set_read_timeout(Some(FETCH_TIMEOUT)).map_err(net)?;
    stream.set_write_timeout(Some(CONNECT_TIMEOUT)).map_err(net)?;
    let mut tls = public_tls()?.connect(host, stream).map_err(|e| Error::Tls(e.to_string()))?;
    let (raw, open) = ask(&mut tls, request).map_err(net)?;
    if open {
        keep(host, tls);
    }
    Ok(raw)
}

fn ask(s: &mut (impl Read + Write), request: &str) -> std::io::Result<(Vec<u8>, bool)> {
    s.write_all(request.as_bytes())?;
    s.flush()?;
    read_response(s)
}

/// A connection to `host` left open, if a fresh one is.
fn idle(host: &str) -> Option<SslStream<TcpStream>> {
    let mut idle = IDLE.lock().unwrap_or_else(|e| e.into_inner());
    idle.retain(|(_, at, _)| at.elapsed() < IDLE_FOR);
    let i = idle.iter().rposition(|(h, ..)| h == host)?;
    Some(idle.swap_remove(i).2)
}

fn keep(host: &str, tls: SslStream<TcpStream>) {
    let mut idle = IDLE.lock().unwrap_or_else(|e| e.into_inner());
    if idle.len() >= IDLE_MAX {
        idle.remove(0);
    }
    idle.push((host.to_string(), Instant::now(), tls));
}

/// One whole response, read up to its end when its length is known, and
/// whether the connection can take another request after it.
fn read_response(s: &mut impl Read) -> std::io::Result<(Vec<u8>, bool)> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let mut head = None;
    loop {
        if head.is_none() {
            head = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
        }
        if let Some(h) = head {
            let (length, open) = framing(&raw[..h]);
            let whole = match length {
                Framing::Length(n) => (raw.len() >= h + n).then_some(h + n),
                Framing::Chunked => chunked_len(&raw[h..]).map(|n| h + n),
                Framing::ToTheEnd => None,
            };
            if let Some(end) = whole {
                // Anything after it isn't an answer asked for.
                let open = open && raw.len() == end;
                raw.truncate(end);
                return Ok((raw, open));
            }
        }
        if raw.len() as u64 > MAX_BODY + 64 * 1024 {
            return Err(std::io::Error::other("the answer is too big"));
        }
        let n = s.read(&mut buf)?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
    }
    if raw.is_empty() {
        // A connection left open that the server closed.
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok((raw, false))
}

/// How a response's body ends.
#[derive(Debug, PartialEq, Eq)]
enum Framing {
    Length(usize),
    Chunked,
    /// When the server closes the connection.
    ToTheEnd,
}

/// From a response's headers: how its body ends, and whether the server
/// keeps the connection open.
fn framing(head: &[u8]) -> (Framing, bool) {
    let head = String::from_utf8_lossy(head);
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or_default();
    let code: u32 = status.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let mut open = status.starts_with("HTTP/1.1");
    let mut framing = Framing::ToTheEnd;
    for (name, value) in lines.filter_map(|l| l.split_once(':')) {
        let value = value.trim();
        if name.eq_ignore_ascii_case("transfer-encoding") && value.eq_ignore_ascii_case("chunked") {
            framing = Framing::Chunked;
        } else if name.eq_ignore_ascii_case("content-length") && framing != Framing::Chunked {
            if let Ok(n) = value.parse() {
                framing = Framing::Length(n);
            }
        } else if name.eq_ignore_ascii_case("connection") {
            open = !value.eq_ignore_ascii_case("close");
        }
    }
    // These never have a body.
    if code < 200 || code == 204 || code == 304 {
        framing = Framing::Length(0);
    }
    if framing == Framing::ToTheEnd {
        open = false;
    }
    (framing, open)
}

/// The length of a whole chunked body at the start of `data`, trailers
/// included; `None` while it isn't all there.
fn chunked_len(data: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        let eol = at + data[at..].windows(2).position(|w| w == b"\r\n")?;
        let size = std::str::from_utf8(&data[at..eol]).ok()?.split(';').next()?.trim();
        let size = usize::from_str_radix(size, 16).ok()?;
        at = eol + 2;
        if size == 0 {
            // Trailers, if any, then an empty line.
            let rest = &data[at..];
            if rest.starts_with(b"\r\n") {
                return Some(at + 2);
            }
            return rest.windows(4).position(|w| w == b"\r\n\r\n").map(|i| at + i + 4);
        }
        at += size + 2;
        if at > data.len() {
            return None;
        }
    }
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

    /// What a server sends, a few bytes at a time (as the network gives it).
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len().min(self.0.len()).min(7);
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    #[test]
    fn a_response_is_read_to_its_end_and_the_connection_kept() {
        // By length: kept for the next request.
        let (raw, open) = read_response(&mut Trickle(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")).unwrap();
        assert!(open);
        assert_eq!(parse_response(&raw).unwrap(), b"hello");
        // Bytes after it, never asked for: not kept, they'd be taken for
        // the next answer.
        let (raw, open) = read_response(&mut Trickle(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello, and more")).unwrap();
        assert!(!open);
        assert_eq!(parse_response(&raw).unwrap(), b"hello");
        // By chunks, with a trailer.
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\nX-T: 1\r\n\r\n";
        let (raw, open) = read_response(&mut Trickle(chunked)).unwrap();
        assert_eq!((parse_response(&raw).unwrap(), open), (b"hello".to_vec(), true));
        // The server says it closes, or the body goes to the end: not kept.
        let (_, open) = read_response(&mut Trickle(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\nhi")).unwrap();
        assert!(!open);
        let (raw, open) = read_response(&mut Trickle(b"HTTP/1.0 200 OK\r\n\r\nto the end")).unwrap();
        assert_eq!((parse_response(&raw).unwrap(), open), (b"to the end".to_vec(), false));
        // A redirect without a body.
        let (_, open) = read_response(&mut Trickle(b"HTTP/1.1 304 Not Modified\r\n\r\n")).unwrap();
        assert!(open);
        // A kept connection the server closed: nothing at all.
        assert!(read_response(&mut Trickle(b"")).is_err());
    }

    #[test]
    fn chunked_bodies_end_where_they_say() {
        assert_eq!(chunked_len(b"5\r\nhello\r\n0\r\n\r\n"), Some(15));
        assert_eq!(chunked_len(b"5\r\nhello\r\n0\r\nA: b\r\n\r\nmore"), Some(21));
        assert_eq!(chunked_len(b"5\r\nhel"), None);
        assert_eq!(chunked_len(b"5\r\nhello\r\n0\r\n"), None);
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
