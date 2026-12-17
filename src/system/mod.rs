//! How Game Stream reaches Matte as a sandboxed app (Matte decisions 0035
//! to 0040): its Varlink APIs through `matte-sdk`, and the Slint platform
//! that draws into the shell's buffers (`crate::platform`, Matte's own).
//! Adapted from matte-jellyfin's (GPL-3.0-or-later, as this app).
//!
//! The rest of the app keeps one handle on the system, [`App`]: cheap to
//! clone, UI thread only. Every call to the system is best effort: an
//! error is logged (it ends up in `matte-appctl logs`) and the app goes on.
//!
//! Run with `--headless --script "<steps>"` it needs no system (`script`):
//! it plays the steps (remote actions by name, `wait:<ms>`, `open:<uri>`,
//! `shot:<file.png>`, and the app's own, see [`App::on_script_step`]) with
//! simulated time, and logs what it would have asked the system for. The
//! tests and the screenshots run that way.

mod script;

pub use matte_sdk::{RequestText, TextLayout, Tone};

use std::os::fd::BorrowedFd;

use crate::platform;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Where a sandboxed app's own folders are, in its container.
const DATA: &str = "/data";
const CACHE: &str = "/cache";
/// The most characters a toast may have (`org.matte.notify.v1`).
const TOAST_MAX: usize = 200;

/// A remote action meant for the app. The system keeps Home, Menu, the
/// volume and power; the media keys aren't used here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
}

impl Action {
    /// The action of a name the system sends (`"up"`, `"ok"`...).
    pub fn from_name(name: &str) -> Option<Action> {
        Some(match name {
            "up" => Action::Up,
            "down" => Action::Down,
            "left" => Action::Left,
            "right" => Action::Right,
            "ok" => Action::Ok,
            "back" => Action::Back,
            _ => return None,
        })
    }
}

/// What happens to the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Show this URI, or the start screen (`None`).
    Open(Option<String>),
    /// A remote's key. The controllers send none: they are the app's in
    /// full (permission `input.gamepad`, Matte decision 0065).
    Action(Action),
    /// On screen, or covered by the system.
    Visible(bool),
    /// The system keyboard closed: the text, or `None` if the viewer left
    /// without it. One request at a time.
    Text(Option<String>),
    /// A controller is the app's: `pad` is the system's id, `player` 1 for
    /// the first connected.
    PadAdded { pad: u64, name: String, player: u8, rumble: bool },
    /// The controller left, or the app left the screen.
    PadRemoved(u64),
    /// A controller's buttons (bits of `matte_sdk::buttons`) and axes
    /// (indexed by `matte_sdk::axes`).
    Pad { pad: u64, buttons: u32, axes: [i16; 6] },
    /// A key of a captured keyboard, as its evdev code (a position on a US
    /// keyboard), down or up (Matte decision 0069).
    Key { code: u16, pressed: bool },
    /// What the captured mice and touchpads did: motion in mouse counts,
    /// the buttons held (`matte_sdk::pointer`), the wheels in 120ths of a
    /// notch.
    Pointer { dx: i32, dy: i32, buttons: u32, wheel: i32, hwheel: i32 },
    /// Save now: the event loop ends right after.
    Stop,
}

/// The app runs a script, not under Matte: nothing reaches a PC.
pub fn headless() -> bool {
    std::env::args().any(|a| a == "--headless")
}

/// The app's handle on the system. Cheap to clone; UI thread only.
#[derive(Clone)]
pub struct App {
    inner: Rc<Inner>,
}

/// What handles the app's events.
type Handler = Box<dyn FnMut(Event)>;
/// What runs the app's own script steps; whether it knew the step.
type ScriptSteps = Box<dyn FnMut(&str) -> bool>;

struct Inner {
    /// The system's APIs; `None` in a headless run.
    sdk: Option<&'static matte_sdk::App>,
    data_dir: PathBuf,
    cache_dir: PathBuf,
    handler: RefCell<Option<Handler>>,
    script_steps: RefCell<Option<ScriptSteps>>,
}

thread_local! {
    static CURRENT: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Why the app couldn't start.
#[derive(Debug)]
pub enum Error {
    /// Not started by Matte: its API sockets aren't there.
    NotStarted(matte_sdk::Error),
    Io(std::io::Error),
    Platform(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotStarted(e) => write!(f, "not started by Matte (run it from Home, or with --headless --script): {e}"),
            Error::Io(e) => write!(f, "{e}"),
            Error::Platform(e) => write!(f, "Slint platform: {e}"),
        }
    }
}

/// Connect to the system (or set up a scripted run) and install the
/// platform Slint draws with. Call it once, first thing in `main`, before
/// the first Slint component is made.
pub fn start() -> Result<App, Error> {
    logger::init();
    let (sdk, data_dir, cache_dir) = match script::args() {
        Some((steps, data)) => {
            std::fs::create_dir_all(&data).map_err(Error::Io)?;
            script::install(steps).map_err(|e| Error::Platform(e.to_string()))?;
            // The cache next to it: what a scripted run cached is its own.
            let cache = PathBuf::from(format!("{}-cache", data.display()));
            (None, data, cache)
        }
        None => {
            let sdk: &'static matte_sdk::App = Box::leak(Box::new(matte_sdk::App::connect().map_err(Error::NotStarted)?));
            platform::install(sdk);
            platform::on_event(from_system);
            (Some(sdk), PathBuf::from(DATA), PathBuf::from(CACHE))
        }
    };
    let app = App { inner: Rc::new(Inner { sdk, data_dir, cache_dir, handler: RefCell::new(None), script_steps: RefCell::new(None) }) };
    CURRENT.with(|c| *c.borrow_mut() = Some(app.clone()));
    Ok(app)
}

/// What the system says, for the app (UI thread, from the platform). Frame
/// bookkeeping stays with the platform.
fn from_system(e: matte_sdk::Event) {
    use matte_sdk::Event as E;
    match e {
        E::Open(uri) => deliver(Event::Open(uri)),
        E::Action(name) => {
            if let Some(a) = Action::from_name(&name) {
                deliver(Event::Action(a));
            }
        }
        E::Text(t) => deliver(Event::Text(t)),
        E::Visible(v) => deliver(Event::Visible(v)),
        // Suspended: off screen as far as a game goes.
        E::Suspend => deliver(Event::Visible(false)),
        E::PadAdded { pad, name, player, rumble } => deliver(Event::PadAdded { pad, name, player, rumble }),
        E::PadRemoved(pad) => deliver(Event::PadRemoved(pad)),
        E::Pad { pad, buttons, axes } => deliver(Event::Pad { pad, buttons, axes }),
        E::Key { code, pressed } => deliver(Event::Key { code, pressed }),
        E::Pointer { dx, dy, buttons, wheel, hwheel } => deliver(Event::Pointer { dx, dy, buttons, wheel, hwheel }),
        E::Stop => deliver(Event::Stop),
        _ => {}
    }
}

/// Hand an event to the app's handler (UI thread).
fn deliver(event: Event) {
    let Some(app) = CURRENT.with(|c| c.borrow().clone()) else { return };
    // Taken out while it runs: it may call back into the App.
    let taken = app.inner.handler.borrow_mut().take();
    if let Some(mut h) = taken {
        h(event);
        let mut slot = app.inner.handler.borrow_mut();
        if slot.is_none() {
            *slot = Some(h);
        }
    }
}

/// A script step the platform doesn't know, for the app's own: whether it
/// knew it.
fn script_step(step: &str) -> bool {
    let Some(app) = CURRENT.with(|c| c.borrow().clone()) else { return false };
    let taken = app.inner.script_steps.borrow_mut().take();
    let Some(mut f) = taken else { return false };
    let known = f(step);
    *app.inner.script_steps.borrow_mut() = Some(f);
    known
}

/// Log a call's failure; the app goes on.
fn logged(what: &str, r: Result<(), matte_sdk::Error>) {
    if let Err(e) = r {
        log::warn!("stream: {what}: {e:?}");
    }
}

/// What a headless run would have asked the system for, as one line of
/// JSON for the tests: `{"type": <kind>, ...the request}`.
fn log_request(kind: &str, request: serde_json::Value) {
    let mut line = serde_json::Map::new();
    line.insert("type".into(), kind.into());
    match request {
        serde_json::Value::Object(o) => line.extend(o),
        v => {
            line.insert("value".into(), v);
        }
    }
    log::info!("request: {}", serde_json::Value::Object(line));
}

/// `text` cut to what a toast may hold.
fn toast_text(text: String) -> String {
    if text.chars().count() <= TOAST_MAX {
        return text;
    }
    let mut t: String = text.chars().take(TOAST_MAX - 1).collect();
    t.push('…');
    t
}

impl App {
    /// The app's own folder: `/data` in its container, kept until it is
    /// uninstalled (the client's key and certificate, the paired PCs).
    pub fn data_dir(&self) -> &Path {
        &self.inner.data_dir
    }

    /// What the app can fetch again (`/cache`: the games' covers). The
    /// system may empty it.
    pub fn cache_dir(&self) -> &Path {
        &self.inner.cache_dir
    }

    /// Set what handles [`Event`]s (replacing any before).
    pub fn on_event(&self, f: impl FnMut(Event) + 'static) {
        *self.inner.handler.borrow_mut() = Some(Box::new(f));
    }

    /// Steps of its own a headless script may use: `f` gets each step the
    /// platform doesn't know and says whether it knew it.
    pub fn on_script_step(&self, f: impl FnMut(&str) -> bool + 'static) {
        *self.inner.script_steps.borrow_mut() = Some(Box::new(f));
    }

    /// Run until the system stops the app. Show a window first.
    pub fn run(&self) -> Result<(), Error> {
        slint::run_event_loop().map_err(|e| Error::Platform(e.to_string()))
    }

    /// The viewer is done with the app (Back on its first screen).
    pub fn close(&self) {
        match self.inner.sdk {
            Some(s) => logged("quit", s.request_quit()),
            None => log_request("close", serde_json::json!({})),
        }
    }

    fn toast(&self, text: String, tone: Tone, history: bool) {
        let text = toast_text(text);
        match self.inner.sdk {
            Some(s) => logged("toast", s.notify(&text, tone, history)),
            None => log_request("notify", serde_json::json!({ "text": text, "tone": tone, "history": history })),
        }
    }

    /// A toast for an answer to the key just pressed.
    pub fn flash(&self, text: impl Into<String>, tone: Tone) {
        self.toast(text.into(), tone, false)
    }

    /// A toast also kept in Quick settings: failures, and what the viewer
    /// may have missed.
    pub fn notify(&self, text: impl Into<String>, tone: Tone) {
        self.toast(text.into(), tone, true)
    }

    /// Ask for text with the system keyboard; [`Event::Text`] answers.
    pub fn text_input(&self, request: RequestText) {
        match self.inner.sdk {
            Some(s) => logged("keyboard", s.request_text_with(&request)),
            None => log_request("text_input", serde_json::to_value(&request).unwrap_or_default()),
        }
    }

    /// Rumble controller `pad`: the low-frequency (strong) and
    /// high-frequency (weak) motors, for `duration_ms` or until the next
    /// call if 0.
    pub fn rumble(&self, pad: u64, strong: u16, weak: u16, duration_ms: u32) {
        match self.inner.sdk {
            Some(s) => logged("rumble", s.rumble(pad, strong, weak, duration_ms)),
            None => log_request("rumble", serde_json::json!({ "pad": pad, "strong": strong, "weak": weak, "duration_ms": duration_ms })),
        }
    }

    /// Have the keyboards (and the mice and touchpads) as they are while on
    /// screen, or give them back (Matte decision 0069).
    pub fn capture_input(&self, keyboard: bool, mouse: bool) {
        match self.inner.sdk {
            Some(s) => logged("capture input", s.capture_input(keyboard, mouse)),
            None => log_request("capture_input", serde_json::json!({ "keyboard": keyboard, "mouse": mouse })),
        }
    }

    /// Open a realtime stream (Matte decision 0066) on these pipes' read
    /// ends, IVF pictures and WAV sound, and play it. Only while on screen.
    pub fn open_stream(&self, video: BorrowedFd<'_>, audio: BorrowedFd<'_>) -> Result<(), String> {
        use matte_sdk::{player, StreamOptions};
        let Some(s) = self.inner.sdk else {
            log_request("stream", serde_json::json!({ "video": "ivf", "audio": "wav", "realtime": true }));
            return Ok(());
        };
        let options = StreamOptions { video_format: player::VideoFormat::Ivf, audio_format: player::AudioFormat::Wav, audio_offset_ms: 0, realtime: true };
        s.open_stream_with(Some(video), Some(audio), &options).map_err(|e| format!("{e:?}"))?;
        // It opens paused.
        s.stream_play().map_err(|e| format!("{e:?}"))
    }

    /// End the stream: the player closes its read ends.
    pub fn close_stream(&self) {
        match self.inner.sdk {
            Some(s) => logged("close stream", s.close_stream()),
            None => log_request("close_stream", serde_json::json!({})),
        }
    }

    /// What the player says of the app's stream, to `f` on another thread
    /// for as long as the app runs. Headless: nothing.
    pub fn on_player(&self, f: impl Fn(PlayerEvent) + Send + 'static) {
        use matte_sdk::player;
        let Some(s) = self.inner.sdk else { return };
        let events = match s.player_events() {
            Ok(e) => e,
            Err(e) => {
                log::warn!("stream: no player events: {e:?}");
                return;
            }
        };
        std::thread::spawn(move || {
            for e in events.filter(|e| e.url == player::STREAM_URL) {
                f(match e.kind {
                    player::EventKind::Progress => PlayerEvent::Progress { latency_us: e.latency_us, dropped: e.dropped_frames },
                    player::EventKind::Ended => PlayerEvent::Ended(e.error),
                });
            }
        });
    }
}

/// The player's news of the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerEvent {
    /// Every second: from a picture's bytes to the screen (median, µs),
    /// and the pictures never shown since the start.
    Progress { latency_us: Option<i64>, dropped: Option<i64> },
    /// It stopped, and why if it failed.
    Ended(Option<String>),
}

/// The log, on stderr: Matte keeps an app's stderr (`matte-appctl logs`).
mod logger {
    struct Stderr;

    impl log::Log for Stderr {
        fn enabled(&self, m: &log::Metadata) -> bool {
            m.level() <= log::Level::Info
        }

        fn log(&self, r: &log::Record) {
            if self.enabled(r.metadata()) {
                eprintln!("{} {}", r.level(), r.args());
            }
        }

        fn flush(&self) {}
    }

    pub fn init() {
        if log::set_logger(&Stderr).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toasts_fit_what_the_system_takes() {
        assert_eq!(toast_text("PC paired".into()), "PC paired");
        let long = toast_text("é".repeat(300));
        assert_eq!(long.chars().count(), TOAST_MAX);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn only_the_actions_the_app_uses_are_known() {
        assert_eq!(Action::from_name("ok"), Some(Action::Ok));
        assert_eq!(Action::from_name("back"), Some(Action::Back));
        assert_eq!(Action::from_name("play-pause"), None);
    }
}
