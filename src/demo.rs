//! A made-up PC for headless runs (tests, screenshots): no network.
//!
//! - `offline.example` never answers;
//! - any other address is a Sunshine PC, `GAMING-PC` at `192.168.1.20`;
//! - pairing needs the script's `pin` step: the user typing the PIN on
//!   the PC (until then the PIN screen stays).

use crate::backend::{Cancel, Discovery, Error, Game, Host, Status, StreamBackend};
use std::sync::mpsc::Sender;

pub struct Demo;

pub const PIN: &str = "4821";

impl StreamBackend for Demo {
    fn probe(&self, address: &str, known: &[Host]) -> Result<Host, Error> {
        if address == "offline.example" {
            return Err(Error::Network("no route to host".into()));
        }
        let name = if address.starts_with("192.168.1.20") { "GAMING-PC" } else { "LIVING-ROOM" };
        let known = known.iter().find(|k| k.name == name);
        let paired = known.is_some_and(Host::paired);
        Ok(Host {
            id: format!("demo-{name}"),
            name: name.into(),
            address: address.into(),
            server_cert: known.and_then(|k| k.server_cert.clone()),
            mac: None,
            https_port: Some(47984),
            status: Status::Online { paired, current_game: if paired { 2 } else { 0 } },
        })
    }

    fn discover(&self, _found: Sender<String>) -> Result<Discovery, Error> {
        Ok(Box::new(()))
    }

    fn pairing_pin(&self) -> String {
        PIN.into()
    }

    fn pair(&self, host: &Host, pin: &str, _cancel: &Cancel) -> Result<Host, Error> {
        if pin != PIN {
            return Err(Error::WrongPin);
        }
        Ok(Host { server_cert: Some("demo".into()), status: Status::Online { paired: true, current_game: 0 }, ..host.clone() })
    }

    fn games(&self, _host: &Host) -> Result<Vec<Game>, Error> {
        let names = ["Desktop", "Steam Big Picture", "Hades II", "Forza Horizon 5", "Celeste", "Hollow Knight: Silksong"];
        Ok(names.iter().enumerate().map(|(i, n)| Game { id: i as u32 + 1, name: (*n).into(), hdr: i == 3 }).collect())
    }

    fn cover(&self, _host: &Host, _game: u32) -> Result<Vec<u8>, Error> {
        Err(Error::Refused(404, "no cover in the demo".into()))
    }

    fn forget(&self, _host: &Host) -> Result<(), Error> {
        Ok(())
    }
}
