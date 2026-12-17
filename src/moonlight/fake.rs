//! A fake Sunshine on 127.0.0.1, for tests: nvhttp over HTTP and TLS, and
//! the PC's half of pairing (as Sunshine's nvhttp.cpp does it), so the
//! client's requests, cryptography and TLS pinning are checked end to end.

use super::*;
use openssl::hash::{hash, MessageDigest};
use openssl::sign::{Signer, Verifier};
use openssl::ssl::{SslAcceptor, SslMethod, SslVerifyMode};
use openssl::symm::{Cipher, Crypter, Mode};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

pub const PC_ID: &str = "FAKE-PC-0001";

#[derive(Default)]
struct State {
    /// The PIN the user types on the PC.
    pin: String,
    key: Vec<u8>,
    client_cert: Option<X509>,
    server_secret: Vec<u8>,
    server_challenge: Vec<u8>,
    client_hash: Vec<u8>,
    /// The client certificate the PC trusts, once paired.
    trusted: Option<X509>,
    /// Hold getservercert until the client gives up (the user never types
    /// the PIN).
    never_type_the_pin: bool,
    /// Every path asked, in order (`/pair:phrase` for pairing steps).
    log: Vec<String>,
    /// Where `/launch` and `/resume` send the client for the stream.
    rtsp_url: String,
}

pub struct FakePc {
    pub http_port: u16,
    pub https_port: u16,
    cert: X509,
    key: PKey<Private>,
    pub cert_pem: String,
    state: Arc<Mutex<State>>,
}

impl FakePc {
    pub fn start(pin: &str) -> Arc<FakePc> {
        let keys = ClientKeyPair::generate_rsa(2048).unwrap();
        let http = TcpListener::bind("127.0.0.1:0").unwrap();
        let https = TcpListener::bind("127.0.0.1:0").unwrap();
        let pc = Arc::new(FakePc {
            http_port: http.local_addr().unwrap().port(),
            https_port: https.local_addr().unwrap().port(),
            cert: X509::from_pem(keys.cert_pem.as_bytes()).unwrap(),
            key: PKey::private_key_from_pem(keys.key_pem.as_bytes()).unwrap(),
            cert_pem: keys.cert_pem,
            state: Arc::new(Mutex::new(State { pin: pin.into(), ..Default::default() })),
        });
        let p = pc.clone();
        std::thread::spawn(move || {
            for s in http.incoming().flatten() {
                let p = p.clone();
                std::thread::spawn(move || p.serve(s, None));
            }
        });
        let p = pc.clone();
        let mut acceptor = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls_server()).unwrap();
        acceptor.set_certificate(&pc.cert).unwrap();
        acceptor.set_private_key(&pc.key).unwrap();
        // Any client certificate: whether it is the paired one is checked
        // per request, as Sunshine does.
        acceptor.set_verify_callback(SslVerifyMode::PEER | SslVerifyMode::FAIL_IF_NO_PEER_CERT, |_, _| true);
        let acceptor = acceptor.build();
        std::thread::spawn(move || {
            for s in https.incoming().flatten() {
                let (p, acceptor) = (p.clone(), acceptor.clone());
                std::thread::spawn(move || {
                    if let Ok(tls) = acceptor.accept(s) {
                        let peer = tls.ssl().peer_certificate();
                        p.serve(tls, Some(peer));
                    }
                });
            }
        });
        pc
    }

    pub fn address(&self) -> String {
        format!("127.0.0.1:{}", self.http_port)
    }

    pub fn log(&self) -> Vec<String> {
        self.state.lock().unwrap().log.clone()
    }

    pub fn never_type_the_pin(&self) {
        self.state.lock().unwrap().never_type_the_pin = true;
    }

    /// Where `/launch` and `/resume` send the stream.
    pub fn stream_to(&self, url: &str) {
        self.state.lock().unwrap().rtsp_url = url.into();
    }

    /// `tls`: the client's certificate, over TLS.
    fn serve<S: std::io::Read + Write>(&self, mut s: S, tls: Option<Option<X509>>) {
        let mut line = String::new();
        {
            let mut r = BufReader::new(&mut s);
            if r.read_line(&mut line).is_err() {
                return;
            }
            // The headers: nothing in them matters here.
            let mut h = String::new();
            while r.read_line(&mut h).is_ok_and(|n| n > 2) {
                h.clear();
            }
        }
        let target = line.split(' ').nth(1).unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let q: HashMap<&str, &str> = query.split('&').filter_map(|kv| kv.split_once('=')).collect();
        assert!(q.get("uniqueid").is_some_and(|u| !u.is_empty()), "{target}");
        assert_eq!(q.get("uuid").map(|u| u.len()), Some(32), "{target}");
        let entry = match q.get("phrase") {
            Some(p) => format!("{path}:{p}"),
            None if path == "/pair" => {
                format!("/pair:{}", ["clientchallenge", "serverchallengeresp", "clientpairingsecret"].iter().find(|k| q.contains_key(*k)).unwrap_or(&"?"))
            }
            None if path == "/launch" || path == "/resume" => {
                // The controllers' key, as moonlight-common-c needs it.
                assert!(q.get("rikey").is_some_and(|k| k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit())), "{target}");
                assert!(q.get("rikeyid").is_some_and(|k| k.parse::<i32>().is_ok()), "{target}");
                assert!(q.contains_key("corever"), "the library's own parameters: {target}");
                format!("{path}:{}", q.get("appid").unwrap_or(&"-"))
            }
            None => path.to_string(),
        };
        self.state.lock().unwrap().log.push(format!("{}{entry}", if tls.is_some() { "tls " } else { "" }));
        let (status, body) = match tls {
            None => self.plain(path, &q),
            Some(peer) => {
                let trusted = self.state.lock().unwrap().trusted.clone();
                let known = matches!((&peer, &trusted), (Some(p), Some(t)) if p.to_der().unwrap() == t.to_der().unwrap());
                if known {
                    self.secure(path, &q)
                } else {
                    (401, root(401, "<!-- not paired -->"))
                }
            }
        };
        let head = format!("HTTP/1.1 {status} X\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let _ = s.write_all(head.as_bytes());
        let _ = s.write_all(&body);
    }

    fn plain(&self, path: &str, q: &HashMap<&str, &str>) -> (u32, Vec<u8>) {
        match path {
            "/serverinfo" => (200, self.serverinfo(false)),
            "/unpair" => {
                self.state.lock().unwrap().trusted = None;
                (200, root(200, ""))
            }
            "/pair" => (200, self.pair(q)),
            _ => (404, root(404, "")),
        }
    }

    fn secure(&self, path: &str, q: &HashMap<&str, &str>) -> (u32, Vec<u8>) {
        let rtsp = self.state.lock().unwrap().rtsp_url.clone();
        match path {
            "/launch" => (200, root(200, &format!("<sessionUrl0>{rtsp}</sessionUrl0><gamesession>{}</gamesession>", u8::from(q.contains_key("mode"))))),
            "/resume" => (200, root(200, &format!("<sessionUrl0>{rtsp}</sessionUrl0><resume>1</resume>"))),
            "/cancel" => (200, root(200, "<cancel>1</cancel>")),
            "/serverinfo" => (200, self.serverinfo(true)),
            "/pair" => (200, root(200, "<paired>1</paired>")),
            "/applist" => (200, root(200, "<App><AppTitle>Desktop</AppTitle><ID>881448767</ID><IsHdrSupported>0</IsHdrSupported></App><App><AppTitle>Steam Big Picture</AppTitle><ID>1093255277</ID><IsHdrSupported>1</IsHdrSupported></App>")),
            "/appasset" => (200, b"\x89PNG fake cover".to_vec()),
            _ => (404, root(404, "")),
        }
    }

    fn serverinfo(&self, paired: bool) -> Vec<u8> {
        let mac = if paired { "a8:a1:59:12:34:56" } else { "00:00:00:00:00:00" };
        root(
            200,
            &format!(
                "<hostname>FAKE-PC</hostname><appversion>7.1.431.-1</appversion><GfeVersion>3.23.0.74</GfeVersion><ServerCodecModeSupport>3843</ServerCodecModeSupport><uniqueid>{PC_ID}</uniqueid><HttpsPort>{}</HttpsPort><mac>{mac}</mac><PairStatus>{}</PairStatus><currentgame>{}</currentgame><state>SUNSHINE_SERVER_FREE</state>",
                self.https_port,
                u8::from(paired),
                if paired { 881448767 } else { 0 }
            ),
        )
    }

    /// The PC's side of each pairing step.
    fn pair(&self, q: &HashMap<&str, &str>) -> Vec<u8> {
        let hex = |k: &str| q.get(k).map(|v| unhex(v));
        if q.get("phrase") == Some(&"getservercert") {
            if self.state.lock().unwrap().never_type_the_pin {
                // The client times out or is cancelled; it may never come
                // back for an answer.
                std::thread::sleep(Duration::from_secs(30));
                return root(200, "<paired>0</paired>");
            }
            let mut st = self.state.lock().unwrap();
            let salt = hex("salt").unwrap();
            let cert = X509::from_pem(&hex("clientcert").unwrap()).unwrap();
            let salted: Vec<u8> = salt.iter().copied().chain(st.pin.bytes()).collect();
            st.key = hash(MessageDigest::sha256(), &salted).unwrap()[..16].to_vec();
            st.client_cert = Some(cert);
            return root(200, &format!("<paired>1</paired><plaincert>{}</plaincert>", to_hex(self.cert_pem.as_bytes())));
        }
        let mut st = self.state.lock().unwrap();
        if let Some(challenge) = hex("clientchallenge") {
            let challenge = aes(&st.key, Mode::Decrypt, &challenge);
            st.server_secret = random(16);
            st.server_challenge = random(16);
            let mut input = challenge;
            input.extend_from_slice(self.cert.signature().as_slice());
            input.extend_from_slice(&st.server_secret);
            let mut plain = hash(MessageDigest::sha256(), &input).unwrap().to_vec();
            plain.extend_from_slice(&st.server_challenge);
            let response = aes(&st.key, Mode::Encrypt, &plain);
            return root(200, &format!("<paired>1</paired><challengeresponse>{}</challengeresponse>", to_hex(&response)));
        }
        if let Some(resp) = hex("serverchallengeresp") {
            st.client_hash = aes(&st.key, Mode::Decrypt, &resp);
            let mut signer = Signer::new(MessageDigest::sha256(), &self.key).unwrap();
            signer.update(&st.server_secret).unwrap();
            let mut secret = st.server_secret.clone();
            secret.extend(signer.sign_to_vec().unwrap());
            return root(200, &format!("<paired>1</paired><pairingsecret>{}</pairingsecret>", to_hex(&secret)));
        }
        if let Some(secret) = hex("clientpairingsecret") {
            let cert = st.client_cert.clone().unwrap();
            let (client_secret, signature) = secret.split_at(16);
            let public = cert.public_key().unwrap();
            let mut verifier = Verifier::new(MessageDigest::sha256(), &public).unwrap();
            verifier.update(client_secret).unwrap();
            let signed = verifier.verify(signature).unwrap();
            let mut input = st.server_challenge.clone();
            input.extend_from_slice(cert.signature().as_slice());
            input.extend_from_slice(client_secret);
            let expected = hash(MessageDigest::sha256(), &input).unwrap();
            let ok = signed && st.client_hash.get(..32) == Some(&expected[..]);
            if ok {
                st.trusted = Some(cert);
            }
            return root(200, &format!("<paired>{}</paired>", u8::from(ok)));
        }
        root(400, "")
    }
}

fn root(status: u32, inner: &str) -> Vec<u8> {
    format!(r#"<?xml version="1.0" encoding="utf-8"?><root status_code="{status}">{inner}</root>"#).into_bytes()
}

fn aes(key: &[u8], mode: Mode, data: &[u8]) -> Vec<u8> {
    let mut c = Crypter::new(Cipher::aes_128_ecb(), mode, key, None).unwrap();
    c.pad(false);
    let mut out = vec![0; data.len() + 16];
    let n = c.update(data, &mut out).unwrap();
    let m = c.finalize(&mut out[n..]).unwrap();
    out.truncate(n + m);
    out
}

fn random(n: usize) -> Vec<u8> {
    let mut b = vec![0; n];
    openssl::rand::rand_bytes(&mut b).unwrap();
    b
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> Moonlight {
        let dir = std::env::temp_dir().join(format!("matte-stream-fake-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        Moonlight::new(Identity::load_or_create(&dir).unwrap())
    }

    #[test]
    fn probe_pair_then_list_the_games() {
        let pc = FakePc::start("4821");
        let ml = client();
        let host = ml.probe(&pc.address(), &[]).unwrap();
        assert_eq!((host.id.as_str(), host.name.as_str(), host.https_port), (PC_ID, "FAKE-PC", Some(pc.https_port)));
        assert_eq!(host.status, Status::Online { paired: false, current_game: 0 });
        assert!(!host.paired());
        // Not paired: no games.
        assert!(ml.games(&host).is_err());

        let paired = ml.pair(&host, "4821", &Cancel::default()).unwrap();
        assert_eq!(paired.server_cert.as_deref(), Some(pc.cert_pem.as_str()), "the PC's certificate is pinned");
        assert_eq!(
            pc.log(),
            [
                "/serverinfo",
                "/serverinfo",
                "/pair:getservercert",
                "/pair:clientchallenge",
                "/pair:serverchallengeresp",
                "/pair:clientpairingsecret",
                "tls /pair:pairchallenge"
            ]
        );

        // A fresh look knows it is paired, over TLS.
        let again = ml.probe(&pc.address(), std::slice::from_ref(&paired)).unwrap();
        assert_eq!(again.status, Status::Online { paired: true, current_game: 881448767 });
        assert_eq!(again.mac.as_deref(), Some("a8:a1:59:12:34:56"));
        let games = ml.games(&again).unwrap();
        assert_eq!(games.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Desktop", "Steam Big Picture"]);
        assert_eq!(ml.cover(&again, 881448767).unwrap(), b"\x89PNG fake cover");

        // Told to forget this TV: TLS is refused, the app sees it unpaired.
        ml.forget(&again).unwrap();
        let after = ml.probe(&pc.address(), std::slice::from_ref(&again)).unwrap();
        assert_eq!(after.status, Status::Online { paired: false, current_game: 0 });
    }

    #[test]
    fn a_wrong_pin_is_said_and_undone() {
        let pc = FakePc::start("1111");
        let ml = client();
        let host = ml.probe(&pc.address(), &[]).unwrap();
        assert_eq!(ml.pair(&host, "2222", &Cancel::default()), Err(Error::WrongPin));
        assert_eq!(pc.log().last().map(String::as_str), Some("/unpair"), "the PC is told to drop the half-made pairing");
    }

    #[test]
    fn a_pc_that_isnt_the_paired_one_is_refused() {
        let pc = FakePc::start("4821");
        let other = FakePc::start("4821");
        let ml = client();
        let host = ml.probe(&pc.address(), &[]).unwrap();
        let mut paired = ml.pair(&host, "4821", &Cancel::default()).unwrap();
        // Same address, another certificate: the pinned one doesn't match.
        paired.https_port = Some(other.https_port);
        assert!(matches!(ml.games(&paired), Err(Error::Tls(_))), "{:?}", ml.games(&paired));
        assert!(!other.log().iter().any(|l| l.starts_with("tls")), "no request reached it");
    }

    #[test]
    fn pairing_can_be_cancelled_while_the_pc_waits_for_the_pin() {
        let pc = FakePc::start("4821");
        pc.never_type_the_pin();
        let ml = client();
        let host = ml.probe(&pc.address(), &[]).unwrap();
        let cancel = Cancel::default();
        let c = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c.cancel();
        });
        let started = std::time::Instant::now();
        assert_eq!(ml.pair(&host, "4821", &cancel), Err(Error::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(pc.log().last().map(String::as_str), Some("/unpair"));
    }

    #[test]
    fn a_paired_pc_at_a_new_address_is_still_paired() {
        let pc = FakePc::start("4821");
        let ml = client();
        let host = ml.probe(&pc.address(), &[]).unwrap();
        let paired = ml.pair(&host, "4821", &Cancel::default()).unwrap();
        // Found again under another address (a new DHCP lease, mDNS).
        let moved = ml.probe(&format!("localhost:{}", pc.http_port), std::slice::from_ref(&paired)).unwrap();
        assert_eq!(moved.address, format!("localhost:{}", pc.http_port));
        assert_eq!(moved.server_cert, paired.server_cert);
        assert_eq!(moved.status, Status::Online { paired: true, current_game: 881448767 });
    }

    #[test]
    fn starting_a_game_resumes_it_then_connects() {
        use std::os::fd::OwnedFd;
        let pc = FakePc::start("4821");
        let ml = client();
        let host = ml.pair(&ml.probe(&pc.address(), &[]).unwrap(), "4821", &Cancel::default()).unwrap();
        // Nothing listens there: the connection fails at its RTSP stage.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        pc.stream_to(&format!("rtsp://127.0.0.1:{closed}"));
        let sinks = || {
            let (_, video) = std::io::pipe().unwrap();
            let (_, audio) = std::io::pipe().unwrap();
            Sinks { video: std::fs::File::from(OwnedFd::from(video)), audio: std::fs::File::from(OwnedFd::from(audio)) }
        };
        let (tx, _rx) = std::sync::mpsc::channel();
        let config = StreamConfig::default();
        // The PC runs Desktop: another game is refused before asking it.
        assert_eq!(ml.start(&host, 1093255277, &config, sinks(), tx.clone(), &Cancel::default()).err(), Some(Error::OtherGame));
        assert!(!pc.log().iter().any(|l| l.contains("/launch")));
        // Desktop is resumed, then the stream can't connect.
        let err = ml.start(&host, 881448767, &config, sinks(), tx.clone(), &Cancel::default()).err().expect("nothing to stream from");
        assert!(matches!(err, Error::Network(ref why) if why.contains("RTSP")), "{err:?}");
        assert!(pc.log().contains(&"tls /resume:-".to_string()), "{:?}", pc.log());
        // Cancelled (Back while it starts): nothing more is asked of the PC.
        let cancel = Cancel::default();
        cancel.cancel();
        let asked = pc.log().len();
        assert_eq!(ml.start(&host, 881448767, &config, sinks(), tx, &cancel).err(), Some(Error::Cancelled));
        assert_eq!(pc.log().len(), asked, "{:?}", pc.log());
        ml.quit(&host).unwrap();
        assert_eq!(pc.log().last().map(String::as_str), Some("tls /cancel"));
    }

    #[test]
    fn a_pc_that_doesnt_answer() {
        let ml = client();
        // Nothing listens there.
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(matches!(ml.probe(&format!("127.0.0.1:{port}"), &[]), Err(Error::Network(_))));
    }
}
