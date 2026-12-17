//! A made-up PC for headless runs (tests, screenshots): no network.
//!
//! - `offline.example` never answers;
//! - any other address is a Sunshine PC, `GAMING-PC` at `192.168.1.20`;
//! - pairing needs the script's `pin` step: the user typing the PIN on
//!   the PC (until then the PIN screen stays).

use crate::backend::{Cancel, Discovery, Error, Game, Host, Session, SessionEvent, Sinks, Status, StreamBackend};
use crate::settings::StreamConfig;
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
        let names =
            ["Desktop", "Steam Big Picture", "Hades II", "Forza Horizon 5", "Celeste", "Hollow Knight: Silksong", "Balatro", "Stardew Valley", "It Takes Two"];
        Ok(names.iter().enumerate().map(|(i, n)| Game { id: i as u32 + 1, name: (*n).into(), hdr: i == 3 }).collect())
    }

    /// A gradient for the games, none for Desktop and Steam Big Picture:
    /// the screenshots show both kinds of tile.
    fn cover(&self, _host: &Host, game: u32) -> Result<Vec<u8>, Error> {
        const COLOURS: [([u8; 3], [u8; 3]); 7] = [
            ([122, 38, 28], [240, 150, 60]),
            ([20, 60, 110], [80, 200, 230]),
            ([40, 30, 90], [200, 120, 220]),
            ([20, 70, 50], [150, 210, 120]),
            ([90, 20, 40], [230, 90, 110]),
            ([30, 80, 40], [230, 200, 90]),
            ([60, 40, 20], [120, 180, 240]),
        ];
        let Some((top, bottom)) = (game as usize).checked_sub(3).and_then(|i| COLOURS.get(i)) else {
            return Err(Error::Refused(404, "no cover".into()));
        };
        let picture = image::RgbImage::from_fn(300, 400, |_, y| {
            let t = y as f32 / 399.0;
            image::Rgb(std::array::from_fn(|c| (top[c] as f32 + (bottom[c] as f32 - top[c] as f32) * t) as u8))
        });
        let mut png = Vec::new();
        picture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| Error::Protocol(e.to_string()))?;
        Ok(png)
    }

    fn forget(&self, _host: &Host) -> Result<(), Error> {
        Ok(())
    }

    /// Started at once, nothing written: the pipes are dropped (a headless
    /// run has no player). What the controllers send is logged.
    fn start(&self, host: &Host, game: u32, config: &StreamConfig, _sinks: Sinks, events: Sender<SessionEvent>) -> Result<Box<dyn Session>, Error> {
        let playing = match host.status {
            Status::Online { current_game, .. } => current_game,
            _ => 0,
        };
        if playing != 0 && playing != game {
            return Err(Error::OtherGame);
        }
        log::info!("demo: start {game} at {}, {} kb/s", config.summary(), config.bitrate());
        let _ = events.send(SessionEvent::Started);
        Ok(Box::new(DemoSession))
    }

    fn quit(&self, host: &Host) -> Result<(), Error> {
        log::info!("demo: quit the game on {}", host.name);
        Ok(())
    }
}

struct DemoSession;

impl Session for DemoSession {
    fn pad_arrived(&self, n: u8, pads: u16, name: &str, rumble: bool) {
        log::info!("demo: pad {n} arrived ({name}, rumble {rumble}), pads {pads:#b}");
    }

    fn send_pad(&self, n: u8, pads: u16, buttons: u32, axes: &[i16; 6]) {
        log::info!("demo: pad {n} buttons {buttons:#x} axes {axes:?}, pads {pads:#b}");
    }

    fn send_key(&self, code: u16, pressed: bool) {
        log::info!("demo: key {code} {}", if pressed { "down" } else { "up" });
    }

    fn send_pointer(&self, dx: i32, dy: i32, buttons: u32, wheel: i32, hwheel: i32) {
        log::info!("demo: mouse {dx} {dy} buttons {buttons:#x} wheel {wheel} {hwheel}");
    }

    fn release_all(&self) {
        log::info!("demo: released the keyboard and mouse");
    }

    fn stop(self: Box<Self>) {
        log::info!("demo: stopped");
    }
}
