//! Wake-on-LAN: the magic packet (six 0xFF, then the PC's MAC address 16
//! times) sent over UDP, as Moonlight's clients send it: to the whole
//! network and to the PC's own address, on the usual port and on
//! GameStream's (a router may forward those to a sleeping PC).

use crate::backend::Error;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};

const PORTS: [u16; 7] = [9, 7, 47998, 47999, 48000, 48002, 48010];

/// The packet for `mac` ("a8:a1:59:12:34:56", or with dashes).
pub fn packet(mac: &str) -> Result<Vec<u8>, Error> {
    let bytes: Vec<u8> = mac.split([':', '-']).map(|b| u8::from_str_radix(b, 16)).collect::<Result<_, _>>().map_err(|_| bad(mac))?;
    if bytes.len() != 6 {
        return Err(bad(mac));
    }
    let mut p = vec![0xFF; 6];
    for _ in 0..16 {
        p.extend_from_slice(&bytes);
    }
    Ok(p)
}

/// Send the packet for `mac` to the network and to `host` (a name or an
/// address, as known). Fine if at least one went out.
pub fn send(mac: &str, host: &str) -> Result<(), Error> {
    let packet = packet(mac)?;
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(net)?;
    socket.set_broadcast(true).map_err(net)?;
    let mut to: Vec<SocketAddr> = PORTS.iter().map(|p| SocketAddr::from((Ipv4Addr::BROADCAST, *p))).collect();
    // The PC's address too: a PC asleep keeps it, and the network may not
    // pass a broadcast. Its name may not resolve any more: then only the
    // broadcast.
    if let Ok(addrs) = (host, 0).to_socket_addrs() {
        for a in addrs.filter(SocketAddr::is_ipv4) {
            to.extend(PORTS.iter().map(|p| SocketAddr::new(a.ip(), *p)));
        }
    }
    let mut last = None;
    let mut sent = 0;
    for addr in to {
        match socket.send_to(&packet, addr) {
            Ok(_) => sent += 1,
            Err(e) => last = Some(e),
        }
    }
    match (sent, last) {
        (0, Some(e)) => Err(net(e)),
        _ => Ok(()),
    }
}

fn bad(mac: &str) -> Error {
    Error::Protocol(format!("not a MAC address: {mac}"))
}

fn net(e: std::io::Error) -> Error {
    Error::Network(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_magic_packet() {
        let p = packet("a8:a1:59:12:34:56").unwrap();
        assert_eq!(p.len(), 6 + 16 * 6);
        assert_eq!(&p[..6], &[0xFF; 6]);
        assert_eq!(&p[6..12], &[0xa8, 0xa1, 0x59, 0x12, 0x34, 0x56]);
        assert_eq!(&p[96..], &[0xa8, 0xa1, 0x59, 0x12, 0x34, 0x56]);
        assert_eq!(packet("A8-A1-59-12-34-56"), Ok(p));
        assert!(packet("a8:a1:59").is_err());
        assert!(packet("not:a:mac:at:all:zz").is_err());
    }

    #[test]
    fn it_goes_out_to_the_pc_at_least() {
        // A host without a network to broadcast on still has the PC's
        // address (here, this one's).
        assert_eq!(send("01:02:03:04:05:06", "127.0.0.1"), Ok(()));
        assert!(matches!(send("nope", "127.0.0.1"), Err(Error::Protocol(_))));
    }
}
