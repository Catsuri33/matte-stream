//! Game Stream: play the games of a PC on the TV, streamed by Sunshine (the
//! Moonlight protocol), with the box's controllers.
//!
//! The PCs (found on the network or added by address), pairing with one
//! by PIN, and its games. Playing them comes next (see the README's
//! roadmap).

// Copied unchanged from Matte (`examples/hello-sandboxed`): kept as it is
// there (its format and lints), with the parts this app doesn't call.
#[rustfmt::skip]
#[allow(dead_code, clippy::type_complexity)]
mod platform;
// The whole of the app's handle on Matte, used more as the screens come.
#[allow(dead_code)]
mod system;

mod backend;
mod demo;
mod moonlight;
mod store;

slint::include_modules!();

use backend::{Cancel, Discovery, Game, Host, Status, StreamBackend};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use system::{Action, App, Event, RequestText, TextLayout, Tone};

/// Rows on screen at once: the list scrolls by the focus past them.
const VISIBLE_ROWS: usize = 7;

/// The controllers the app has, by the system's id: their player number.
#[derive(Default)]
struct Pads(BTreeMap<u64, u8>);

impl Pads {
    fn label(&self) -> String {
        match self.0.len() {
            0 => "No controller".into(),
            1 => "1 controller".into(),
            n => format!("{n} controllers"),
        }
    }
}

/// A PC's games, or why there are none.
type Games = Result<Vec<Game>, String>;

enum Screen {
    /// The PCs, then "Add a PC".
    Hosts,
    /// The PIN to type on the PC (by its id), while the app waits for it.
    Pairing { host: String, pin: String, cancel: Cancel },
    /// A paired PC's games: `None` while asked.
    Games { host: String, games: Option<Games> },
}

struct Stream {
    app: App,
    ui: slint::Weak<StreamWindow>,
    backend: Arc<dyn StreamBackend>,
    /// `/data`: the PCs it knows.
    dir: PathBuf,
    hosts: Vec<Host>,
    /// The addresses asked now.
    asking: HashSet<String>,
    screen: Screen,
    focus: usize,
    pads: Pads,
    /// Bumped when the screen changes: an answer for an older one is late.
    epoch: u64,
    discovery: Option<Discovery>,
    /// Headless: the pairing, held until the script's `pin` step (the PIN
    /// typed on the PC).
    held: Option<Held>,
}

/// Work that waits for a script step.
type Held = Box<dyn FnOnce(&mut Stream)>;

thread_local! {
    static STREAM: RefCell<Option<Stream>> = const { RefCell::new(None) };
}

fn with(f: impl FnOnce(&mut Stream)) {
    STREAM.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            f(s);
            s.sync();
        }
    });
}

/// Run `f` on the app's state from any thread (on the UI thread, later).
fn later(f: impl FnOnce(&mut Stream) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

/// `job` off the UI thread (it talks to a PC), then `then` on it. Headless
/// the job runs at once (the demo never blocks) and `then` at the next
/// frame, so scripts see the same order every run.
fn work<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(&mut Stream, T) + Send + 'static) {
    if system::headless() {
        let r = job();
        later(move |s| then(s, r));
    } else {
        std::thread::spawn(move || {
            let r = job();
            later(move |s| then(s, r));
        });
    }
}

impl Stream {
    fn host(&self, id: &str) -> Option<&Host> {
        self.hosts.iter().find(|h| h.id == id)
    }

    fn row_count(&self) -> usize {
        match &self.screen {
            Screen::Hosts => self.hosts.len() + 1,
            Screen::Pairing { .. } => 0,
            Screen::Games { games: Some(Ok(g)), .. } if !g.is_empty() => g.len(),
            Screen::Games { .. } => 1,
        }
    }

    fn rows(&self) -> Vec<SettingRow> {
        match &self.screen {
            Screen::Hosts => {
                let mut rows: Vec<SettingRow> = self.hosts.iter().map(|h| host_row(h, self.asking.contains(&h.address))).collect();
                rows.push(SettingRow {
                    label: "Add a PC".into(),
                    description: "Type its address: a PC running Sunshine on this network.".into(),
                    kind: 3,
                    ..Default::default()
                });
                rows
            }
            Screen::Pairing { .. } => Vec::new(),
            Screen::Games { host, games } => {
                let playing = match self.host(host).map(|h| &h.status) {
                    Some(Status::Online { current_game, .. }) => *current_game,
                    _ => 0,
                };
                let note = |label: &str, description: String, busy: bool| SettingRow {
                    label: label.into(),
                    description: description.into(),
                    kind: 2,
                    busy,
                    ..Default::default()
                };
                match games {
                    None => vec![note("Asking for the games…", String::new(), true)],
                    Some(Err(e)) => vec![note("No games", format!("The PC: {e}."), false)],
                    Some(Ok(g)) if g.is_empty() => vec![note("No games", "Add some in Sunshine's web page, under Applications.".into(), false)],
                    Some(Ok(g)) => g
                        .iter()
                        .map(|g| SettingRow {
                            label: g.name.clone().into(),
                            value: if g.id == playing { "Playing".into() } else { Default::default() },
                            description: if g.id == playing { "Running on the PC: choose it to go back to it.".into() } else { Default::default() },
                            tone: if g.id == playing { 1 } else { 0 },
                            kind: 3,
                            ..Default::default()
                        })
                        .collect(),
                }
            }
        }
    }

    /// The screen, from the state.
    fn sync(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let rows = self.rows();
        let start = (self.focus + 1).saturating_sub(VISIBLE_ROWS);
        let shown: Vec<SettingRow> = rows.into_iter().skip(start).take(VISIBLE_ROWS).collect();
        ui.set_rows(ModelRc::new(VecModel::from(shown)));
        ui.set_focused_row((self.focus - start) as i32);
        let (title, subtitle, pin, ok, back) = match &self.screen {
            Screen::Hosts if self.hosts.is_empty() => {
                ("Game Stream".to_string(), "Play the games of a PC running Sunshine, with your controllers.", "", "Choose", "Leave")
            }
            Screen::Hosts => ("Game Stream".to_string(), "Choose the PC to play from.", "", "Choose", "Leave"),
            Screen::Pairing { host, pin, .. } => {
                let name = self.host(host).map(|h| h.name.as_str()).unwrap_or("the PC");
                (format!("Pair with {name}"), "Once paired, this TV plays from the PC without asking again.", pin.as_str(), "", "Cancel")
            }
            Screen::Games { host, .. } => (self.host(host).map(|h| h.name.clone()).unwrap_or_default(), "Choose a game.", "", "Play", "PCs"),
        };
        ui.set_heading(title.into());
        ui.set_subtitle(subtitle.into());
        ui.set_pin(pin.into());
        ui.set_ok_hint(ok.into());
        ui.set_back_hint(back.into());
        ui.set_controllers(self.pads.label().into());
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Open(_) | Event::Visible(true) => self.look(),
            Event::Visible(false) | Event::Stop => self.away(),
            Event::Action(Action::Up) => self.focus = self.focus.saturating_sub(1),
            Event::Action(Action::Down) => self.focus = (self.focus + 1).min(self.row_count().saturating_sub(1)),
            Event::Action(Action::Ok) => self.choose(),
            Event::Action(Action::Back) => self.back(),
            Event::Text(Some(address)) if !address.trim().is_empty() => self.probe(address.trim().to_string(), true),
            Event::PadAdded { pad, name, player, .. } => {
                log::info!("stream: controller {pad}: {name} (player {player})");
                self.pads.0.insert(pad, player);
            }
            Event::PadRemoved(pad) => {
                self.pads.0.remove(&pad);
            }
            _ => {}
        }
    }

    /// On screen: a fresh look at the PCs, and for new ones.
    fn look(&mut self) {
        for address in self.hosts.iter().map(|h| h.address.clone()).collect::<Vec<_>>() {
            self.probe(address, false);
        }
        if self.discovery.is_none() && !system::headless() {
            let (tx, rx) = std::sync::mpsc::channel();
            match self.backend.discover(tx) {
                Ok(d) => {
                    self.discovery = Some(d);
                    std::thread::spawn(move || {
                        for address in rx {
                            later(move |s| s.found(address));
                        }
                    });
                }
                Err(e) => log::warn!("stream: can't look for PCs: {e}"),
            }
        }
    }

    /// Off screen: no more looking, and a pairing under way stops (the PC
    /// is told).
    fn away(&mut self) {
        self.discovery = None;
        if let Screen::Pairing { cancel, .. } = &self.screen {
            cancel.cancel();
            self.screen = Screen::Hosts;
            self.epoch += 1;
        }
    }

    fn found(&mut self, address: String) {
        if !self.asking.contains(&address) && !self.hosts.iter().any(|h| h.address == address) {
            self.probe(address, false);
        }
    }

    /// Ask a PC who it is. `by_hand`: the user typed it, and hears how it
    /// went.
    fn probe(&mut self, address: String, by_hand: bool) {
        if !self.asking.insert(address.clone()) {
            return;
        }
        let (backend, known) = (self.backend.clone(), self.hosts.clone());
        let asked = address.clone();
        work(
            move || backend.probe(&asked, &known),
            move |s, r| {
                s.asking.remove(&address);
                match r {
                    Ok(host) => {
                        let name = host.name.clone();
                        let i = s.upsert(host);
                        s.save();
                        if by_hand && matches!(s.screen, Screen::Hosts) {
                            s.focus = i;
                            s.app.flash(format!("{name} added"), Tone::Success);
                        }
                    }
                    Err(e) => {
                        log::info!("stream: {address}: {e}");
                        if let Some(h) = s.hosts.iter_mut().find(|h| h.address == address) {
                            h.status = Status::Offline(e.to_string());
                        }
                        if by_hand {
                            s.app.notify(format!("Game Stream: the PC at {address}: {e}."), Tone::Warning);
                        }
                    }
                }
            },
        );
    }

    /// The PC, new or known (by its id: its address may have changed). Its
    /// row.
    fn upsert(&mut self, host: Host) -> usize {
        // Another entry at the same address is the PC it replaced there.
        self.hosts.retain(|h| h.id == host.id || h.address != host.address);
        match self.hosts.iter().position(|h| h.id == host.id) {
            Some(i) => {
                self.hosts[i] = host;
                i
            }
            None => {
                self.hosts.push(host);
                self.hosts.len() - 1
            }
        }
    }

    fn save(&self) {
        if let Err(e) = store::save_hosts(&self.dir, &self.hosts) {
            log::error!("stream: can't save the PCs: {e}");
            self.app.notify("Game Stream couldn't save its PCs. Try again.", Tone::Warning);
        }
    }

    fn choose(&mut self) {
        match &self.screen {
            Screen::Hosts if self.focus == self.hosts.len() => {
                self.app.text_input(RequestText { title: "PC address".into(), max_length: 253, layout: Some(TextLayout::Address), ..Default::default() })
            }
            Screen::Hosts => {
                let host = self.hosts[self.focus].clone();
                match host.status {
                    Status::Online { paired: true, .. } => self.open_games(host.id),
                    Status::Online { paired: false, .. } => self.pair(host),
                    // Asked again: it may be up now.
                    _ => self.probe(host.address, true),
                }
            }
            Screen::Pairing { .. } => {}
            Screen::Games { games: Some(Ok(g)), .. } if !g.is_empty() => {
                self.app.flash("Playing comes with the next version of Game Stream.", Tone::Info);
            }
            Screen::Games { .. } => {}
        }
    }

    fn back(&mut self) {
        let host = match &self.screen {
            Screen::Hosts => {
                self.app.close();
                return;
            }
            Screen::Pairing { host, cancel, .. } => {
                cancel.cancel();
                host.clone()
            }
            Screen::Games { host, .. } => host.clone(),
        };
        self.epoch += 1;
        self.screen = Screen::Hosts;
        self.held = None;
        self.focus = self.hosts.iter().position(|h| h.id == host).unwrap_or(0);
    }

    fn pair(&mut self, host: Host) {
        let pin = self.backend.pairing_pin();
        let cancel = Cancel::default();
        self.epoch += 1;
        let epoch = self.epoch;
        self.screen = Screen::Pairing { host: host.id.clone(), pin: pin.clone(), cancel: cancel.clone() };
        let backend = self.backend.clone();
        let start = move |_: &mut Stream| {
            let name = host.name.clone();
            work(
                move || backend.pair(&host, &pin, &cancel),
                move |s, r| match r {
                    Ok(host) => {
                        let id = host.id.clone();
                        s.upsert(host);
                        s.save();
                        s.app.flash(format!("Paired with {name}"), Tone::Success);
                        if s.epoch == epoch {
                            s.open_games(id);
                        }
                    }
                    Err(backend::Error::Cancelled) => {}
                    Err(e) => {
                        s.app.notify(format!("Game Stream: pairing with {name} failed: {e}."), Tone::Warning);
                        if s.epoch == epoch {
                            s.back();
                        }
                    }
                },
            )
        };
        if system::headless() {
            self.held = Some(Box::new(start));
        } else {
            start(self);
        }
    }

    fn open_games(&mut self, id: String) {
        let Some(host) = self.host(&id).cloned() else { return };
        self.epoch += 1;
        let epoch = self.epoch;
        self.screen = Screen::Games { host: id, games: None };
        self.focus = 0;
        let backend = self.backend.clone();
        work(
            move || backend.games(&host).map_err(|e| e.to_string()),
            move |s, r| {
                if s.epoch != epoch {
                    return;
                }
                if let Screen::Games { games, .. } = &mut s.screen {
                    *games = Some(r);
                }
            },
        );
    }

    /// Script steps of its own: `pin` (typed on the PC), `text:<address>`
    /// (typed on the system keyboard).
    fn script_step(&mut self, step: &str) -> bool {
        if step == "pin" {
            if let Some(start) = self.held.take() {
                start(self);
            }
            return true;
        }
        if let Some(text) = step.strip_prefix("text:") {
            self.event(Event::Text(Some(text.to_string())));
            return true;
        }
        false
    }
}

fn host_row(h: &Host, asking: bool) -> SettingRow {
    let (value, tone, description) = match &h.status {
        Status::Unknown => ("", 0, h.address.clone()),
        Status::Offline(e) => ("No answer", 2, format!("{}: {e}. Is it on, with Sunshine running?", h.address)),
        Status::Online { paired: true, current_game } if *current_game != 0 => ("Playing", 1, format!("{} · a game is running on it", h.address)),
        Status::Online { paired: true, .. } => ("Paired", 1, h.address.clone()),
        Status::Online { paired: false, .. } => ("Not paired", 0, format!("{} · choose it to pair this TV with it", h.address)),
    };
    SettingRow { label: h.name.clone().into(), value: value.into(), description: description.into(), tone, kind: 0, busy: asking, ..Default::default() }
}

fn main() {
    let app = match system::start() {
        Ok(app) => app,
        Err(e) => {
            eprintln!("stream: {e}");
            std::process::exit(1);
        }
    };
    log::info!("stream: moonlight-common-c, {}", moonlight_sys::launch_query().trim_start_matches('&'));
    let dir = app.data_dir().to_path_buf();
    // Headless runs (tests, screenshots) never reach a PC: the demo's.
    let backend: Arc<dyn StreamBackend> = if system::headless() {
        Arc::new(demo::Demo)
    } else {
        match moonlight::Identity::load_or_create(&dir.join("moonlight")) {
            Ok(id) => Arc::new(moonlight::Moonlight::new(id)),
            Err(e) => {
                eprintln!("stream: the client's identity: {e}");
                std::process::exit(1);
            }
        }
    };
    let ui = StreamWindow::new().expect("the window");
    let stream = Stream {
        app: app.clone(),
        ui: ui.as_weak(),
        backend,
        hosts: store::load_hosts(&dir),
        dir,
        asking: HashSet::new(),
        screen: Screen::Hosts,
        focus: 0,
        pads: Pads::default(),
        epoch: 0,
        discovery: None,
        held: None,
    };
    stream.sync();
    STREAM.with(|s| *s.borrow_mut() = Some(stream));
    app.on_event(|event| with(|s| s.event(event)));
    app.on_script_step(|step| {
        let mut known = false;
        with(|s| known = s.script_step(step));
        known
    });
    if let Err(e) = app.run() {
        eprintln!("stream: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controllers_are_counted() {
        let mut pads = Pads::default();
        assert_eq!(pads.label(), "No controller");
        pads.0.insert(7, 1);
        assert_eq!(pads.label(), "1 controller");
        pads.0.insert(9, 2);
        assert_eq!(pads.label(), "2 controllers");
    }

    #[test]
    fn a_pcs_row_says_where_it_stands() {
        let mut h = Host { name: "GAMING-PC".into(), address: "192.168.1.20".into(), ..Default::default() };
        let row = |h: &Host| {
            let r = host_row(h, false);
            (r.value.to_string(), r.tone)
        };
        assert_eq!(row(&h), ("".into(), 0));
        h.status = Status::Offline("it doesn't answer".into());
        assert_eq!(row(&h), ("No answer".into(), 2));
        h.status = Status::Online { paired: false, current_game: 0 };
        assert_eq!(row(&h), ("Not paired".into(), 0));
        h.status = Status::Online { paired: true, current_game: 0 };
        assert_eq!(row(&h), ("Paired".into(), 1));
        h.status = Status::Online { paired: true, current_game: 7 };
        assert_eq!(row(&h), ("Playing".into(), 1));
        assert!(host_row(&h, true).busy);
    }
}
