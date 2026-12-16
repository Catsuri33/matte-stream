//! PCs on the network: Sunshine (and GeForce Experience) announce
//! `_nvstream._tcp` over mDNS, with the HTTP port.

use crate::backend::{Discovery, Error};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use std::net::IpAddr;
use std::sync::mpsc::Sender;

const SERVICE: &str = "_nvstream._tcp.local.";

struct Browse(ServiceDaemon);

impl Drop for Browse {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}

pub fn browse(found: Sender<String>) -> Result<Discovery, Error> {
    let daemon = ServiceDaemon::new().map_err(|e| Error::Network(format!("mDNS: {e}")))?;
    let events = daemon.browse(SERVICE).map_err(|e| Error::Network(format!("mDNS: {e}")))?;
    std::thread::Builder::new()
        .name("mdns".into())
        .spawn(move || {
            // Ends when the daemon shuts down (the Browse dropped).
            while let Ok(event) = events.recv() {
                if let ServiceEvent::ServiceResolved(service) = event {
                    let ips: Vec<IpAddr> = service.addresses.iter().map(|a| a.to_ip_addr()).collect();
                    if let Some(address) = address(&ips, service.port) {
                        log::info!("stream: found {} at {address}", service.fullname);
                        if found.send(address).is_err() {
                            break;
                        }
                    }
                }
            }
        })
        .map_err(|e| Error::Network(e.to_string()))?;
    Ok(Box::new(Browse(daemon)))
}

/// The address to reach a PC at: IPv4 first (a link-local IPv6 needs its
/// interface, which an address string can't carry here), the port only if
/// it isn't the usual one.
fn address(ips: &[IpAddr], port: u16) -> Option<String> {
    let usable = |ip: &&IpAddr| !ip.is_loopback() && !ip.is_unspecified();
    let ip = ips.iter().filter(usable).min_by_key(|ip| match ip {
        IpAddr::V4(_) => 0,
        IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) != 0xfe80 => 1,
        IpAddr::V6(_) => 2,
    })?;
    let usual = port == super::HTTP_PORT || port == 0;
    Some(match (ip, usual) {
        (IpAddr::V4(v4), true) => v4.to_string(),
        (IpAddr::V4(v4), false) => format!("{v4}:{port}"),
        (IpAddr::V6(v6), true) => v6.to_string(),
        (IpAddr::V6(v6), false) => format!("[{v6}]:{port}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_first_and_the_port_if_unusual() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(address(&[ip("fe80::1"), ip("fd00::20"), ip("192.168.1.20")], 47989).as_deref(), Some("192.168.1.20"));
        assert_eq!(address(&[ip("fe80::1"), ip("fd00::20")], 48000).as_deref(), Some("[fd00::20]:48000"));
        assert_eq!(address(&[ip("127.0.0.1")], 47989), None);
        assert_eq!(address(&[ip("10.0.0.5")], 48000).as_deref(), Some("10.0.0.5:48000"));
    }
}
