//! What the app needs from a game streaming protocol, whichever it is:
//! Moonlight (Sunshine, GeForce Experience) now, others later. The screens
//! only know this; `moonlight` implements it, and `demo` for headless runs.
//!
//! Every call blocks (network): the app makes them off the UI thread.

use crate::settings::StreamConfig;
use serde::{Deserialize, Serialize};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// A PC the app knows: added by address or found on the network.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    /// The PC's own id (its `uniqueid`): the same PC whatever its address.
    pub id: String,
    pub name: String,
    /// As typed or found: a name or an IP address, with `:port` if it isn't
    /// the protocol's usual one.
    pub address: String,
    /// The PC's certificate, kept from pairing: only a PC that holds its
    /// key is talked to over TLS. `None`: not paired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_cert: Option<String>,
    /// Its network card, as it said: Wake-on-LAN wakes it by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
    /// The port for requests over TLS, as the PC said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub https_port: Option<u16>,
    /// What the app last learnt; never saved.
    #[serde(skip)]
    pub status: Status,
}

impl Host {
    pub fn paired(&self) -> bool {
        self.server_cert.is_some()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// Not asked yet since the app started.
    #[default]
    Unknown,
    /// It didn't answer: why, for the screen.
    Offline(String),
    /// It answered. `paired`: it knows this TV now (it may have forgotten
    /// it since pairing). `current_game`: the game it streams, 0 if none.
    Online { paired: bool, current_game: u32 },
}

/// A game the PC offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub id: u32,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// No answer, refused, or the connection broke.
    Network(String),
    /// The PC isn't the one paired (its certificate changed), or it refused
    /// this TV's.
    Tls(String),
    /// An answer that doesn't follow the protocol.
    Protocol(String),
    /// The PC answered with an error status.
    Refused(u32, String),
    /// The PIN typed on the PC isn't the one shown.
    WrongPin,
    /// The PC is pairing with another device.
    Busy,
    /// Another game is running on the PC: it must be quit first.
    OtherGame,
    /// The user stopped it.
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Network(e) => write!(f, "it doesn't answer ({e})"),
            Error::Tls(e) => write!(f, "it isn't the PC this TV paired with ({e})"),
            Error::Protocol(e) => write!(f, "it answered something unexpected ({e})"),
            Error::Refused(code, msg) if msg.is_empty() => write!(f, "it refused (error {code})"),
            Error::Refused(code, msg) => write!(f, "it refused: {msg} (error {code})"),
            Error::WrongPin => write!(f, "the PIN typed on the PC was wrong"),
            Error::Busy => write!(f, "it is pairing with another device"),
            Error::OtherGame => write!(f, "another game is running on it"),
            Error::Cancelled => write!(f, "cancelled"),
        }
    }
}

/// Stops a call that waits (pairing waits for the PIN as long as it
/// takes): it closes the call's connection, the call returns
/// [`Error::Cancelled`].
#[derive(Clone, Default)]
pub struct Cancel(Arc<CancelInner>);

/// What stops the call when it is cancelled, besides its connection.
type Hook = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct CancelInner {
    cancelled: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
    /// A library's own wait (a stream's connection being made).
    hook: Mutex<Option<Hook>>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        if let Some(s) = self.0.socket.lock().unwrap().take() {
            let _ = s.shutdown(Shutdown::Both);
        }
        let hook = self.0.hook.lock().unwrap().take();
        if let Some(stop) = hook {
            stop();
        }
    }

    /// What stops the wait under way, if it is cancelled (at once if it
    /// already is); `None` once there is nothing to stop.
    pub fn on_cancel(&self, stop: Option<Hook>) {
        *self.0.hook.lock().unwrap() = stop;
        if self.cancelled() {
            let hook = self.0.hook.lock().unwrap().take();
            if let Some(stop) = hook {
                stop();
            }
        }
    }

    pub fn cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    /// The connection a call waits on: shut when cancelled.
    pub fn watch(&self, socket: &TcpStream) {
        let clone = socket.try_clone().ok();
        *self.0.socket.lock().unwrap() = clone;
        if self.cancelled() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

/// Stops looking for PCs when dropped.
pub type Discovery = Box<dyn Send>;

pub trait StreamBackend: Send + Sync {
    /// Ask a PC who it is and whether it knows this TV. `known`: the PCs
    /// the app knows; the one with the same id gives what pairing kept,
    /// whatever address it had.
    fn probe(&self, address: &str, known: &[Host]) -> Result<Host, Error>;

    /// Look for PCs on the network: each one found is sent as an address
    /// to [`probe`](Self::probe), until the result is dropped.
    fn discover(&self, found: Sender<String>) -> Result<Discovery, Error>;

    /// A PIN for the user to type on the PC.
    fn pairing_pin(&self) -> String;

    /// Pair with the PC (it waits for the PIN to be typed there): the host,
    /// with what pairing gave.
    fn pair(&self, host: &Host, pin: &str, cancel: &Cancel) -> Result<Host, Error>;

    /// The games of a paired PC.
    fn games(&self, host: &Host) -> Result<Vec<Game>, Error>;

    /// A game's cover (PNG), from a paired PC.
    fn cover(&self, host: &Host, game: u32) -> Result<Vec<u8>, Error>;

    /// Tell the PC to forget this TV (best effort: the app forgets it
    /// anyway).
    fn forget(&self, host: &Host) -> Result<(), Error>;

    /// Start `game` (or go back to it, if the PC is playing it) and stream
    /// it into `sinks`, as `config` says. Blocks until the picture is about
    /// to come, or `cancel` stops it ([`Error::Cancelled`]); then `events`
    /// hears from the session.
    fn start(
        &self,
        host: &Host,
        game: u32,
        config: &StreamConfig,
        sinks: Sinks,
        events: Sender<SessionEvent>,
        cancel: &Cancel,
    ) -> Result<Box<dyn Session>, Error>;

    /// Quit the game the PC is playing.
    fn quit(&self, host: &Host) -> Result<(), Error>;

    /// Wake a PC that sleeps or is off (Wake-on-LAN, to its `mac`). Best
    /// effort: nothing answers, the PC is asked again after.
    fn wake(&self, host: &Host) -> Result<(), Error>;
}

/// Where a session writes what the PC sends: the write ends of the
/// player's pipes (a realtime stream, Matte decision 0066).
pub struct Sinks {
    /// IVF: each picture as soon as it is whole.
    pub video: std::fs::File,
    /// WAV, PCM S16LE.
    pub audio: std::fs::File,
}

/// What a session says, from its own threads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    /// Connected: the picture comes.
    Started,
    /// Rumble controller `pad` (0 for player 1): the strong (low
    /// frequency) and weak motors, until told otherwise.
    Rumble { pad: u16, strong: u16, weak: u16 },
    /// The network can't keep up (`true`), or it can again.
    Poor(bool),
    /// Over: `None` if the game ended on the PC, or why it stopped.
    Ended(Option<String>),
}

/// What a stream does, as its session measures it (the player measures the
/// rest: `PlayerEvent::Progress`). Rates and times are over the last second.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamStats {
    /// "H.264 · 1920×1080 · 60 fps", as the PC sends it.
    pub video: String,
    /// Pictures received a second, and the bit rate they make.
    pub fps: f32,
    pub kbps: u32,
    /// The network's round trip and its variation, in ms, if known.
    pub rtt_ms: Option<(u32, u32)>,
    /// The PC's time to capture and encode a picture, if it says.
    pub host_ms: Option<f32>,
    /// A picture's wait once whole, before the app takes it, and the time
    /// to hand it to the player (long: the player is behind).
    pub queue_ms: f32,
    pub write_ms: f32,
    /// Pictures the network lost, since the start.
    pub lost: u64,
    /// The app catching up with the PC: how often, and the pictures skipped.
    pub catch_ups: u64,
    pub skipped: u64,
    /// "Opus · 48 kHz · 2 channels", and the sound waiting to be decoded.
    pub audio: String,
    pub audio_queued_ms: u32,
}

/// A game being played. Controllers are numbered from 0 (player 1), and
/// `pads` has bit n set for each one there.
pub trait Session: Send {
    /// A controller came: the PC makes one of the same kind for the game.
    fn pad_arrived(&self, n: u8, pads: u16, name: &str, rumble: bool);

    /// A controller's state, Matte's way (`matte_sdk::buttons`, `axes`).
    fn send_pad(&self, n: u8, pads: u16, buttons: u32, axes: &[i16; 6]);

    /// A key of the keyboard, as Matte gives it (its evdev code), down or
    /// up. Modifiers are followed by the session.
    fn send_key(&self, code: u16, pressed: bool);

    /// The mouse moved by `dx`, `dy` with `buttons` held (`matte_sdk::pointer`)
    /// and its wheels turned by `wheel`, `hwheel` (120ths of a notch).
    fn send_pointer(&self, dx: i32, dy: i32, buttons: u32, wheel: i32, hwheel: i32);

    /// Let go of every key and button held: the keyboard and mouse left.
    fn release_all(&self);

    /// What the stream does now, for the statistics over the game.
    fn stats(&self) -> StreamStats;

    /// End the stream; the game goes on on the PC. Blocks a moment.
    fn stop(self: Box<Self>);
}
