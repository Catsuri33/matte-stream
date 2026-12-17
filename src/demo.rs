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
        Ok(names.iter().enumerate().map(|(i, n)| Game { id: i as u32 + 1, name: (*n).into() }).collect())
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
    fn start(
        &self,
        host: &Host,
        game: u32,
        config: &StreamConfig,
        _sinks: Sinks,
        events: Sender<SessionEvent>,
        cancel: &Cancel,
    ) -> Result<Box<dyn Session>, Error> {
        if cancel.cancelled() {
            return Err(Error::Cancelled);
        }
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

    fn wake(&self, host: &Host) -> Result<(), Error> {
        log::info!("demo: wake {} ({})", host.name, host.mac.as_deref().unwrap_or("no MAC address"));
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

    /// A stream that caught up once, the same every run.
    fn stats(&self) -> crate::backend::StreamStats {
        crate::backend::StreamStats {
            video: "H.264 · 1920×1080 · 60 fps".into(),
            fps: 59.9,
            kbps: 18_400,
            rtt_ms: Some((3, 1)),
            host_ms: Some(4.2),
            queue_ms: 0.8,
            write_ms: 1.1,
            lost: 2,
            catch_ups: 1,
            skipped: 7,
            audio: "Opus · 48 kHz · stereo".into(),
            audio_queued_ms: 20,
        }
    }

    fn stop(self: Box<Self>) {
        log::info!("demo: stopped");
    }
}

/// Made-up details for headless runs: Hades II has a full page (as a Steam
/// game), Celeste a short one, It Takes Two can't be asked (as with no
/// network), the others none.
pub struct DemoCatalog;

impl crate::details::Catalog for DemoCatalog {
    fn details(&self, name: &str) -> Result<Option<crate::details::Details>, String> {
        use crate::details::{Details, Trophy};
        Ok(match name {
            "It Takes Two" => return Err("the Steam Store doesn't answer".into()),
            "Hades II" => Some(Details {
                source: "the Steam Store".into(),
                description: "Battle beyond the Underworld using dark sorcery to take on the Titan of Time in this bewitching sequel to the award-winning rogue-like dungeon crawler.".into(),
                developer: "Supergiant Games".into(),
                publisher: "Supergiant Games".into(),
                released: "25 Sep, 2025".into(),
                genres: vec!["Action".into(), "Indie".into(), "RPG".into()],
                achievements: 49,
                trophies: (0..crate::details::TROPHIES).map(|i| Trophy { name: format!("Trophy {i}"), icon: format!("demo:trophy:{i}") }).collect(),
                hero: Some("demo:hero".into()),
                shots: (0..crate::details::SHOTS).map(|i| format!("demo:shot:{i}")).collect(),
                full: (0..crate::details::SHOTS).map(|i| format!("demo:full:{i}")).collect(),
            }),
            "Celeste" => Some(Details { source: "Wikipedia".into(), description: "Celeste is a 2018 platform video game.".into(), ..Default::default() }),
            _ => None,
        })
    }

    /// Gradients, the size the stores give.
    fn picture(&self, url: &str) -> Result<Option<Vec<u8>>, String> {
        let n: u8 = url.rsplit(':').next().and_then(|n| n.parse().ok()).unwrap_or(0);
        let (w, h, top, bottom) = match url {
            "demo:hero" => (1920, 620, [60u8, 20, 30], [200u8, 90, 40]),
            u if u.starts_with("demo:trophy:") => (64, 64, [200, 160 - n * 15, 40], [90, 50, 20 + n * 20]),
            u if u.starts_with("demo:shot:") => (600, 338, [30, 40 + n * 40, 90], [180, 100, 60 + n * 30]),
            u if u.starts_with("demo:full:") => (1920, 1080, [30, 40 + n * 40, 90], [180, 100, 60 + n * 30]),
            _ => return Ok(None),
        };
        let picture = image::RgbImage::from_fn(w, h, |x, y| {
            let t = (x + y) as f32 / (w + h) as f32;
            image::Rgb(std::array::from_fn(|c| (top[c] as f32 + (bottom[c] as f32 - top[c] as f32) * t) as u8))
        });
        let mut png = Vec::new();
        picture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
        Ok(Some(png))
    }
}
