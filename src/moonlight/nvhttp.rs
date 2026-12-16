//! nvhttp, the PC's HTTP API (GameStream's, which Sunshine speaks): its
//! XML answers. Every one is `<root status_code="200">` with one element
//! per field; an error is another code, with a `status_message`.

use crate::backend::{Error, Game};

/// `/serverinfo`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerInfo {
    pub name: String,
    /// The PC's `uniqueid`: the same whatever its address.
    pub id: String,
    /// GameStream's protocol version, `7.1.431.-1` for Sunshine.
    pub app_version: String,
    pub https_port: u16,
    pub mac: Option<String>,
    /// `SUNSHINE_SERVER_FREE`, `…_BUSY`: whether a game is streamed.
    pub state: String,
    /// The game streamed now, 0 if none (over TLS only: the PC tells a
    /// paired client).
    pub current_game: u32,
    /// Whether the PC knows this client: true over TLS only.
    pub paired: bool,
    /// `SCM_*` flags: the codecs the PC encodes.
    pub codecs: u32,
}

/// The `<root>` of an answer, if its status is 200.
fn root(xml: &[u8]) -> Result<roxmltree::Document<'_>, Error> {
    let text = std::str::from_utf8(xml).map_err(|_| Error::Protocol("XML: not UTF-8".into()))?;
    let doc = roxmltree::Document::parse(text).map_err(|e| Error::Protocol(format!("XML: {e}")))?;
    let root = doc.root_element();
    if root.tag_name().name() != "root" {
        return Err(Error::Protocol(format!("XML: <{}> instead of <root>", root.tag_name().name())));
    }
    let code: u32 = root.attribute("status_code").and_then(|c| c.trim().parse().ok()).unwrap_or(0);
    if code != 200 {
        return Err(Error::Refused(code, root.attribute("status_message").unwrap_or_default().to_string()));
    }
    Ok(doc)
}

fn child<'a>(node: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    node.children().find(|n| n.has_tag_name(name)).and_then(|n| n.text()).map(str::trim)
}

pub fn parse_serverinfo(xml: &[u8]) -> Result<ServerInfo, Error> {
    let doc = root(xml)?;
    let r = doc.root_element();
    let text = |name| child(r, name).unwrap_or_default().to_string();
    let number = |name| child(r, name).and_then(|v| v.parse::<u32>().ok());
    let id = text("uniqueid");
    if id.is_empty() {
        return Err(Error::Protocol("serverinfo: no uniqueid".into()));
    }
    let mac = text("mac");
    Ok(ServerInfo {
        name: Some(text("hostname")).filter(|n| !n.is_empty()).unwrap_or_else(|| "PC".into()),
        id,
        app_version: text("appversion"),
        https_port: number("HttpsPort").and_then(|p| u16::try_from(p).ok()).filter(|p| *p != 0).unwrap_or(47984),
        // Sunshine hides it from an unpaired client with zeros.
        mac: (!mac.is_empty() && mac != "00:00:00:00:00:00").then_some(mac),
        state: text("state"),
        current_game: number("currentgame").unwrap_or(0),
        paired: number("PairStatus") == Some(1),
        codecs: number("ServerCodecModeSupport").unwrap_or(0),
    })
}

/// `/applist`, in the PC's order.
pub fn parse_applist(xml: &[u8]) -> Result<Vec<Game>, Error> {
    let doc = root(xml)?;
    let games = doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("App"))
        .filter_map(|app| {
            Some(Game { id: child(app, "ID")?.parse().ok()?, name: child(app, "AppTitle")?.to_string(), hdr: child(app, "IsHdrSupported") == Some("1") })
        })
        .collect();
    Ok(games)
}

/// Every request's query: the client's id, a fresh request id, then
/// `extra` (already URL-encoded).
pub fn query(unique_id: &str, extra: &str) -> String {
    let mut uuid = [0u8; 16];
    let _ = openssl::rand::rand_bytes(&mut uuid);
    let uuid: String = uuid.iter().map(|b| format!("{b:02x}")).collect();
    if extra.is_empty() {
        format!("uniqueid={unique_id}&uuid={uuid}")
    } else {
        format!("uniqueid={unique_id}&uuid={uuid}&{extra}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Sunshine answers a paired client over TLS.
    const SERVERINFO: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<root status_code="200"><hostname>GAMING-PC</hostname><appversion>7.1.431.-1</appversion><GfeVersion>3.23.0.74</GfeVersion><uniqueid>A7C1E5D2-0F5B-4E2E-9C61-3B2D3C1F9E10</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><MaxLumaPixelsHEVC>1869449984</MaxLumaPixelsHEVC><mac>a8:a1:59:12:34:56</mac><LocalIP>192.168.1.20</LocalIP><ServerCodecModeSupport>3843</ServerCodecModeSupport><PairStatus>1</PairStatus><currentgame>881448767</currentgame><state>SUNSHINE_SERVER_BUSY</state></root>"#;

    #[test]
    fn a_paired_serverinfo() {
        let i = parse_serverinfo(SERVERINFO.as_bytes()).unwrap();
        assert_eq!(i.name, "GAMING-PC");
        assert_eq!(i.id, "A7C1E5D2-0F5B-4E2E-9C61-3B2D3C1F9E10");
        assert_eq!(i.app_version, "7.1.431.-1");
        assert_eq!((i.https_port, i.current_game, i.paired, i.codecs), (47984, 881448767, true, 3843));
        assert_eq!(i.mac.as_deref(), Some("a8:a1:59:12:34:56"));
    }

    #[test]
    fn an_unpaired_serverinfo_hides_things() {
        let xml =
            r#"<root status_code="200"><hostname>GAMING-PC</hostname><uniqueid>X1</uniqueid><mac>00:00:00:00:00:00</mac><PairStatus>0</PairStatus></root>"#;
        let i = parse_serverinfo(xml.as_bytes()).unwrap();
        assert_eq!((i.paired, i.mac, i.https_port, i.current_game), (false, None, 47984, 0));
    }

    #[test]
    fn errors_say_why() {
        let xml = r#"<root status_code="401" status_message="The client is not authorized. Certificate verification failed."/>"#;
        assert_eq!(parse_serverinfo(xml.as_bytes()), Err(Error::Refused(401, "The client is not authorized. Certificate verification failed.".into())));
        assert!(matches!(parse_serverinfo(b"<html>nope</html>"), Err(Error::Protocol(_))));
        assert!(matches!(parse_serverinfo(br#"<root status_code="200"/>"#), Err(Error::Protocol(_))));
        assert!(matches!(parse_serverinfo(b"<root"), Err(Error::Protocol(_))));
    }

    #[test]
    fn the_games() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<root status_code="200"><App><IsHdrSupported>0</IsHdrSupported><AppTitle>Desktop</AppTitle><ID>881448767</ID></App><App><IsHdrSupported>1</IsHdrSupported><AppTitle>Steam Big Picture</AppTitle><ID>1093255277</ID></App><App><AppTitle>No id</AppTitle></App></root>"#;
        let games = parse_applist(xml.as_bytes()).unwrap();
        assert_eq!(
            games,
            vec![Game { id: 881448767, name: "Desktop".into(), hdr: false }, Game { id: 1093255277, name: "Steam Big Picture".into(), hdr: true },]
        );
    }

    #[test]
    fn queries_name_the_client_and_the_request() {
        let q = query("0123456789ABCDEF", "appid=7");
        assert!(q.starts_with("uniqueid=0123456789ABCDEF&uuid="), "{q}");
        assert!(q.ends_with("&appid=7"));
        assert_eq!(q.len(), "uniqueid=0123456789ABCDEF&uuid=".len() + 32 + "&appid=7".len());
        assert_ne!(query("a", ""), query("a", ""));
    }
}
