//! Game Stream: play the games of a PC on the TV, streamed by Sunshine (the
//! Moonlight protocol), with the box's controllers.
//!
//! The PCs (found on the network or added by address), pairing with one
//! by PIN, its games as covers, how they are streamed (Settings), and
//! playing them (`play`).

// Copied unchanged from Matte (`examples/hello-sandboxed`): kept as it is
// there (its format and lints), with the parts this app doesn't call.
#[rustfmt::skip]
#[allow(dead_code, clippy::type_complexity)]
mod platform;
// The whole of the app's handle on Matte, used more as the screens come.
#[allow(dead_code)]
mod system;

mod backend;
mod covers;
mod demo;
mod moonlight;
mod nav;
mod play;
mod settings;
mod sink;
mod store;

slint::include_modules!();

use backend::{Cancel, Discovery, Game, Host, Status, StreamBackend};
use settings::{Setting, StreamConfig};
use slint::{ComponentHandle, Image, ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use system::{Action, App, Event, RequestText, TextLayout, Tone};

/// Rows on screen at once: the list scrolls by the focus past them.
const VISIBLE_ROWS: usize = 7;
/// The games' grid: the same as `ui/games.slint`'s.
const GRID_COLUMNS: usize = 7;
/// How often held directions on the controllers are looked at.
const PAD_TICK: Duration = Duration::from_millis(30);
/// A Choice screen (Matte's `ChoiceScreen`): the height its options
/// scroll in, their heights, and the room kept under the focused one. The
/// same rule as Matte's Settings.
const CHOICE_VIEWPORT: f32 = 1080.0 - 184.0;
const CHOICE_BELOW: f32 = 120.0;
const CHOICE_PADDING: f32 = 48.0;
const CHOICE_ROW: f32 = 72.0;
const CHOICE_ROW_TALL: f32 = 96.0;
const CHOICE_GAP: f32 = 8.0;

/// A controller the app has.
struct Controller {
    /// 1 for the first connected.
    player: u8,
    name: String,
    rumble: bool,
}

/// The controllers the app has, by the system's id.
#[derive(Default)]
struct Controllers(BTreeMap<u64, Controller>);

impl Controllers {
    /// The number a game knows it by: 0 for player 1. Moonlight has 16.
    fn number(&self, pad: u64) -> Option<u8> {
        self.0.get(&pad).map(|c| c.player.saturating_sub(1)).filter(|n| *n < 16)
    }

    /// Bit n: controller number n is there.
    fn mask(&self) -> u16 {
        self.0.keys().filter_map(|p| self.number(*p)).fold(0, |m, n| m | 1 << n)
    }

    /// The system's id of controller number `n`.
    fn by_number(&self, n: u16) -> Option<u64> {
        self.0.keys().copied().find(|p| self.number(*p).map(u16::from) == Some(n))
    }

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
    /// The PCs, then "Add a PC" and the settings.
    Hosts,
    /// What can be done with a PC (Right on its row).
    HostMenu {
        host: String,
    },
    /// The PIN to type on the PC (by its id), while the app waits for it.
    Pairing {
        host: String,
        pin: String,
        cancel: Cancel,
    },
    /// A paired PC's games: `None` while asked.
    Games {
        host: String,
        games: Option<Games>,
    },
    /// A game of the grid while one runs on the PC: resume it or quit it,
    /// or quit the other one and play this. The grid, kept as it was, comes
    /// back with Back.
    GameMenu {
        host: String,
        games: Games,
        game: Game,
        /// The other game the PC runs, if it isn't this one.
        other: Option<String>,
    },
    Settings,
    /// One setting's options.
    Choice(Setting),
    /// A game, streamed: the picture under the app, which draws nothing
    /// but its menu (`overlay`) once `started`.
    Playing {
        host: String,
        game: u32,
        name: String,
        started: bool,
        overlay: bool,
    },
}

struct Stream {
    app: App,
    ui: slint::Weak<StreamWindow>,
    backend: Arc<dyn StreamBackend>,
    /// `/data`: the PCs it knows, the settings.
    dir: PathBuf,
    /// `/cache`: the covers.
    cache: PathBuf,
    hosts: Vec<Host>,
    config: StreamConfig,
    /// The addresses asked now.
    asking: HashSet<String>,
    screen: Screen,
    /// The row, the game or the option with the focus.
    focus: usize,
    controllers: Controllers,
    /// The controllers, as remotes outside a game.
    pads: nav::Pads,
    /// Repeats a direction held on a controller.
    pad_timer: slint::Timer,
    started: Instant,
    /// The covers of the games on screen, by game.
    covers: HashMap<u32, Image>,
    /// Bumped when the screen changes: an answer for an older one is late.
    epoch: u64,
    discovery: Option<Discovery>,
    /// Headless: the pairing, held until the script's `pin` step (the PIN
    /// typed on the PC).
    held: Option<Held>,
    /// The game streamed, once it started.
    session: Option<Box<dyn backend::Session>>,
    /// The player has a stream of ours open.
    stream_open: bool,
    stats: play::Stats,
    /// The keyboards and mice are ours (in a game, the menu closed), and
    /// the keys held on them.
    capturing: bool,
    keys: Vec<u16>,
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
            s.follow_capture();
            s.sync();
        }
    });
}

/// Run `f` on the app's state from any thread (on the UI thread, later).
fn later(f: impl FnOnce(&mut Stream) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

/// `job` off the UI thread (it talks to a PC). Headless it runs at once
/// (the demo never blocks), so scripts see the same order every run.
fn background(job: impl FnOnce() + Send + 'static) {
    if system::headless() {
        job();
    } else {
        std::thread::spawn(job);
    }
}

/// `job` off the UI thread, then `then` on it (at the next frame, headless).
fn work<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(&mut Stream, T) + Send + 'static) {
    background(move || {
        let r = job();
        later(move |s| then(s, r));
    });
}

impl Stream {
    fn host(&self, id: &str) -> Option<&Host> {
        self.hosts.iter().find(|h| h.id == id)
    }

    /// The games on screen, if there are any to show as a grid.
    fn grid(&self) -> Option<&[Game]> {
        match &self.screen {
            Screen::Games { games: Some(Ok(g)), .. } if !g.is_empty() => Some(g),
            _ => None,
        }
    }

    /// What the focus can land on.
    fn count(&self) -> usize {
        match &self.screen {
            Screen::Pairing { .. } | Screen::Playing { overlay: false, .. } => 0,
            Screen::Choice(s) => s.choices(&self.config).len(),
            _ => self.grid().map_or_else(|| self.rows().len(), <[Game]>::len),
        }
    }

    fn rows(&self) -> Vec<SettingRow> {
        let row = |label: &str, description: &str, kind: i32| SettingRow { label: label.into(), description: description.into(), kind, ..Default::default() };
        match &self.screen {
            Screen::Hosts => {
                let mut rows: Vec<SettingRow> = self.hosts.iter().map(|h| host_row(h, self.asking.contains(&h.address))).collect();
                rows.push(row("Add a PC", "Type its address: a PC running Sunshine on this network.", 3));
                rows.push(SettingRow { value: self.config.summary().into(), ..row("Streaming settings", "", 3) });
                rows
            }
            Screen::HostMenu { host } => {
                let Some(h) = self.host(host) else { return Vec::new() };
                let first = match h.status {
                    Status::Online { paired: true, .. } => row("Games", "See its games, and play one.", 3),
                    Status::Online { paired: false, .. } => row("Pair", "Shows a PIN to type on the PC.", 3),
                    _ => row("Try again", "Ask the PC again: it may be on now.", 2),
                };
                let mut rows = vec![first];
                if self.running_game(h) {
                    rows.push(row("Quit the game it's running", "It closes on the PC: what isn't saved is lost.", 2));
                }
                rows.push(SettingRow { tone: 3, ..row("Forget this PC", "This TV and the PC forget each other: playing from it again takes a new PIN.", 2) });
                rows
            }
            Screen::Settings => Setting::ALL.iter().map(|s| SettingRow { value: s.value(&self.config).into(), ..row(s.label(), "", 3) }).collect(),
            Screen::GameMenu { other: None, .. } => vec![
                row("Resume", "Back in the game, where you left it.", 2),
                SettingRow { tone: 3, ..row("Quit the game", "It closes on the PC: what isn't saved is lost.", 2) },
            ],
            Screen::GameMenu { other: Some(other), game, .. } => vec![SettingRow {
                tone: 3,
                ..row(&format!("Quit {other}, then play"), &format!("{other} closes on the PC: what isn't saved is lost. Then {} starts.", game.name), 2)
            }],
            Screen::Playing { overlay: true, .. } => play::overlay_rows(),
            Screen::Pairing { .. } | Screen::Choice(_) | Screen::Playing { .. } => Vec::new(),
            Screen::Games { games, .. } => {
                let note = |label: &str, description: String, busy: bool| SettingRow { busy, ..row(label, &description, 2) };
                match games {
                    None => vec![note("Asking for the games…", String::new(), true)],
                    Some(Err(e)) => vec![note("No games", format!("The PC: {e}."), false)],
                    Some(Ok(_)) => vec![note("No games", "Add some in Sunshine's web page, under Applications.".into(), false)],
                }
            }
        }
    }

    /// The PC is streaming a game (to this TV or another).
    fn running_game(&self, h: &Host) -> bool {
        matches!(h.status, Status::Online { paired: true, current_game } if current_game != 0)
    }

    /// The game running on the PC on screen, 0 if none.
    fn playing(&self) -> u32 {
        let Screen::Games { host, .. } = &self.screen else { return 0 };
        match self.host(host).map(|h| &h.status) {
            Some(Status::Online { current_game, .. }) => *current_game,
            _ => 0,
        }
    }

    /// The screen, from the state.
    fn sync(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let mode = match &self.screen {
            Screen::Pairing { .. } => 1,
            Screen::Choice(_) => 3,
            Screen::Playing { .. } => 4,
            _ if self.grid().is_some() => 2,
            _ => 0,
        };
        ui.set_mode(mode);
        ui.set_controllers(self.controllers.label().into());
        match mode {
            0 | 4 => {
                let start = (self.focus + 1).saturating_sub(VISIBLE_ROWS);
                let shown: Vec<SettingRow> = self.rows().into_iter().skip(start).take(VISIBLE_ROWS).collect();
                ui.set_rows(ModelRc::new(VecModel::from(shown)));
                ui.set_focused_row((self.focus - start) as i32);
            }
            2 => {
                let playing = self.playing();
                let tiles: Vec<GameTile> = self
                    .grid()
                    .unwrap_or_default()
                    .iter()
                    .map(|g| {
                        let cover = self.covers.get(&g.id);
                        GameTile {
                            name: g.name.clone().into(),
                            has_cover: cover.is_some(),
                            cover: cover.cloned().unwrap_or_default(),
                            playing: g.id == playing,
                        }
                    })
                    .collect();
                ui.set_games(ModelRc::new(VecModel::from(tiles)));
                ui.set_focused_game(self.focus as i32);
            }
            3 => {
                let Screen::Choice(s) = &self.screen else { unreachable!() };
                let choices = s.choices(&self.config);
                let selected = s.selected(&self.config);
                ui.set_choice_scroll(choice_scroll(&choices, self.focus));
                let rows: Vec<ChoiceRow> = choices
                    .into_iter()
                    .enumerate()
                    .map(|(i, c)| ChoiceRow { label: c.label.into(), description: c.description.into(), available: true, selected: i == selected })
                    .collect();
                ui.set_choices(ModelRc::new(VecModel::from(rows)));
                ui.set_focused_choice(self.focus as i32);
                ui.set_choice_parent("Streaming settings".into());
                ui.set_choice_intro(s.intro().into());
            }
            _ => {}
        }
        let name = |id: &str| self.host(id).map(|h| h.name.clone()).unwrap_or_default();
        let (title, subtitle, pin, ok, back) = match &self.screen {
            Screen::Hosts if self.hosts.is_empty() => {
                ("Game Stream".to_string(), "Play the games of a PC running Sunshine, with your controllers.".to_string(), "", "Choose", "Leave")
            }
            Screen::Hosts => ("Game Stream".into(), "Choose the PC to play from.".into(), "", "Choose", "Leave"),
            Screen::HostMenu { host } => (name(host), self.host(host).map(|h| h.address.clone()).unwrap_or_default(), "", "Choose", "PCs"),
            Screen::Pairing { host, pin, .. } => (
                format!("Pair with {}", self.host(host).map(|h| h.name.as_str()).unwrap_or("the PC")),
                "Once paired, this TV plays from the PC without asking again.".into(),
                pin.as_str(),
                "",
                "Cancel",
            ),
            Screen::Games { host, .. } => {
                let ok = match self.grid() {
                    Some(g) if g.get(self.focus).is_some_and(|g| g.id == self.playing()) => "Resume",
                    Some(_) => "Play",
                    None => "",
                };
                (name(host), "Choose a game.".into(), "", ok, "PCs")
            }
            Screen::GameMenu { host, game, other, .. } => {
                let pc = name(host);
                let subtitle = match other {
                    None => format!("Running on {pc}."),
                    Some(other) => format!("{other} is running on {pc}: it quits first."),
                };
                (game.name.clone(), subtitle, "", "Choose", "Games")
            }
            Screen::Settings => {
                ("Streaming settings".into(), "How the PCs stream their games to this TV. The PC needs to handle what's chosen.".into(), "", "Change", "PCs")
            }
            Screen::Choice(s) => (s.label().into(), String::new(), "", "Choose", "Streaming settings"),
            Screen::Playing { name, started: true, .. } => (name.clone(), self.stats.line(), "", "Choose", "Resume"),
            Screen::Playing { name, .. } => (name.clone(), String::new(), "", "", "Cancel"),
        };
        let right = matches!(self.screen, Screen::Hosts) && self.focus < self.hosts.len();
        ui.set_heading(title.into());
        ui.set_subtitle(subtitle.into());
        ui.set_pin(pin.into());
        ui.set_ok_hint(ok.into());
        ui.set_back_hint(back.into());
        ui.set_right_hint(if right { "Options".into() } else { Default::default() });
        self.sync_play(&ui);
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Open(_) | Event::Visible(true) => self.look(),
            Event::Visible(false) | Event::Stop => self.away(),
            Event::Action(a) => self.action(a),
            Event::Text(Some(address)) if !address.trim().is_empty() => self.probe(address.trim().to_string(), true),
            Event::PadAdded { pad, name, player, rumble } => {
                log::info!("stream: controller {pad}: {name} (player {player})");
                self.controllers.0.insert(pad, Controller { player, name, rumble });
                self.pad_arrived(pad);
            }
            Event::PadRemoved(pad) => {
                let number = self.controllers.number(pad);
                self.controllers.0.remove(&pad);
                self.pads.remove(pad);
                self.pad_left(number);
            }
            // In a game, the controllers are the game's.
            Event::Pad { pad, buttons, axes } if self.in_game() => self.game_pad(pad, buttons, &axes),
            Event::Key { code, pressed } if self.in_game() => self.game_key(code, pressed),
            Event::Pointer { dx, dy, buttons, wheel, hwheel } if self.in_game() => {
                if let Some(session) = &self.session {
                    session.send_pointer(dx, dy, buttons, wheel, hwheel);
                }
            }
            Event::Pad { pad, buttons, axes } => {
                for a in self.pads.update(pad, buttons, &axes, self.started.elapsed()) {
                    self.action(a);
                }
                self.watch_pads();
            }
            _ => {}
        }
    }

    fn action(&mut self, action: Action) {
        match action {
            Action::Ok => self.choose(),
            Action::Back => self.back(),
            _ => self.go(action),
        }
    }

    /// The focus moves (or a PC's options open, to its right).
    fn go(&mut self, action: Action) {
        if let Some(g) = self.grid() {
            if let Some(f) = nav::grid(self.focus, g.len(), GRID_COLUMNS, action) {
                self.focus = f;
            }
            return;
        }
        match action {
            Action::Up => self.focus = self.focus.saturating_sub(1),
            Action::Down => self.focus = (self.focus + 1).min(self.count().saturating_sub(1)),
            Action::Right if matches!(self.screen, Screen::Hosts) && self.focus < self.hosts.len() => {
                let host = self.hosts[self.focus].id.clone();
                self.show(Screen::HostMenu { host }, 0);
            }
            _ => {}
        }
    }

    /// A direction held on a controller repeats: a timer while one is.
    fn watch_pads(&mut self) {
        if !self.pads.holding() {
            self.pad_timer.stop();
        } else if !self.pad_timer.running() {
            self.pad_timer.start(slint::TimerMode::Repeated, PAD_TICK, || with(Stream::pad_tick));
        }
    }

    fn pad_tick(&mut self) {
        for a in self.pads.tick(self.started.elapsed()) {
            self.action(a);
        }
        self.watch_pads();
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

    /// Off screen: no more looking, the controllers are the system's, a
    /// pairing under way stops (the PC is told), and so does a game's
    /// stream (the game goes on on the PC, to come back to).
    fn away(&mut self) {
        self.discovery = None;
        self.pads = nav::Pads::default();
        self.pad_timer.stop();
        self.end_game(false, None);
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

    /// Another screen, the focus on `focus`; what was asked for the one
    /// before is late now.
    fn show(&mut self, screen: Screen, focus: usize) {
        self.epoch += 1;
        self.held = None;
        self.screen = screen;
        self.focus = focus;
    }

    /// The PCs, with the focus on this one.
    fn show_hosts(&mut self, at: &str) {
        let focus = self.hosts.iter().position(|h| h.id == at).unwrap_or(0);
        self.show(Screen::Hosts, focus);
    }

    fn choose(&mut self) {
        let n = self.hosts.len();
        match &self.screen {
            Screen::Hosts if self.focus == n => {
                self.app.text_input(RequestText { title: "PC address".into(), max_length: 253, layout: Some(TextLayout::Address), ..Default::default() })
            }
            Screen::Hosts if self.focus == n + 1 => self.show(Screen::Settings, 0),
            Screen::Hosts => self.open_host(self.hosts[self.focus].clone()),
            Screen::HostMenu { host } => {
                let Some(h) = self.host(host).cloned() else { return };
                let quit_row = self.running_game(&h).then_some(1);
                if self.focus == 0 {
                    self.open_host(h);
                } else if Some(self.focus) == quit_row {
                    self.quit_game(h);
                } else {
                    self.forget(h);
                }
            }
            Screen::Pairing { .. } => {}
            Screen::Games { host, games: Some(games) } if self.grid().is_some() => {
                let Some(game) = self.grid().and_then(|g| g.get(self.focus)).cloned() else { return };
                let running = self.playing();
                if running == 0 {
                    self.play(game);
                    return;
                }
                let other = (running != game.id).then(|| {
                    let named = games.as_ref().ok().and_then(|g| g.iter().find(|g| g.id == running));
                    named.map_or_else(|| "The game it's running".to_string(), |g| g.name.clone())
                });
                let (host, games) = (host.clone(), games.clone());
                self.show(Screen::GameMenu { host, games, game, other }, 0);
            }
            Screen::GameMenu { host, game, other, .. } => {
                let (host, game) = (host.clone(), game.clone());
                match (other.is_none(), self.focus) {
                    (true, 0) => self.play(game),
                    (true, _) => self.quit_then(host, game.id, None),
                    (false, _) => {
                        let id = game.id;
                        self.quit_then(host, id, Some(game));
                    }
                }
            }
            Screen::Playing { .. } => self.overlay_choose(),
            Screen::Games { .. } => {}
            Screen::Settings => {
                let s = Setting::ALL[self.focus];
                self.show(Screen::Choice(s), s.selected(&self.config));
            }
            Screen::Choice(s) => {
                let s = *s;
                s.choose(&mut self.config, self.focus);
                if let Err(e) = settings::save(&self.dir, &self.config) {
                    log::error!("stream: can't save the settings: {e}");
                    self.app.notify("Game Stream couldn't save its settings. Try again.", Tone::Warning);
                }
                self.back();
            }
        }
    }

    /// What choosing a PC does: its games, pairing, or asking it again.
    fn open_host(&mut self, host: Host) {
        match host.status {
            Status::Online { paired: true, .. } => self.open_games(host.id),
            Status::Online { paired: false, .. } => self.pair(host),
            // Asked again: it may be up now.
            _ => {
                self.show_hosts(&host.id);
                self.probe(host.address, true);
            }
        }
    }

    fn back(&mut self) {
        match &self.screen {
            Screen::Hosts => self.app.close(),
            Screen::Pairing { host, cancel, .. } => {
                cancel.cancel();
                let host = host.clone();
                self.show_hosts(&host);
            }
            Screen::HostMenu { host } | Screen::Games { host, .. } => {
                let host = host.clone();
                self.show_hosts(&host);
            }
            Screen::GameMenu { host, games, game, .. } => {
                let at = games.as_ref().ok().and_then(|g| g.iter().position(|x| x.id == game.id)).unwrap_or(0);
                let screen = Screen::Games { host: host.clone(), games: Some(games.clone()) };
                self.show(screen, at);
            }
            Screen::Settings => self.show(Screen::Hosts, self.hosts.len() + 1),
            Screen::Choice(s) => {
                let row = Setting::ALL.iter().position(|x| x == s).unwrap_or(0);
                self.show(Screen::Settings, row);
            }
            Screen::Playing { .. } => self.overlay_back(),
        }
    }

    /// The PC goes, and its covers; it is told to forget this TV too (best
    /// effort: it may be off).
    fn forget(&mut self, host: Host) {
        // The focus goes to the row that takes its place.
        let row = self.hosts.iter().position(|h| h.id == host.id).unwrap_or(0);
        self.hosts.retain(|h| h.id != host.id);
        self.save();
        covers::forget(&self.cache, &host.id);
        self.app.flash(format!("{} forgotten", host.name), Tone::Success);
        self.show(Screen::Hosts, row);
        if host.paired() {
            let backend = self.backend.clone();
            background(move || {
                if let Err(e) = backend.forget(&host) {
                    log::info!("stream: {} wasn't told to forget this TV: {e}", host.name);
                }
            });
        }
    }

    fn pair(&mut self, host: Host) {
        let pin = self.backend.pairing_pin();
        let cancel = Cancel::default();
        self.show(Screen::Pairing { host: host.id.clone(), pin: pin.clone(), cancel: cancel.clone() }, 0);
        let epoch = self.epoch;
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
        self.open_games_at(id, None);
    }

    /// A PC's games, the focus on `game` once they come (the one just
    /// played).
    fn open_games_at(&mut self, id: String, game: Option<u32>) {
        let Some(host) = self.host(&id).cloned() else { return };
        self.show(Screen::Games { host: id, games: None }, 0);
        self.covers.clear();
        let epoch = self.epoch;
        let backend = self.backend.clone();
        work(
            move || backend.games(&host).map_err(|e| e.to_string()),
            move |s, r| {
                if s.epoch != epoch {
                    return;
                }
                if let (Ok(games), Some(host)) = (&r, s.host_of_screen()) {
                    s.fetch_covers(host, games.iter().map(|g| g.id).collect());
                }
                if let (Ok(games), Some(game)) = (&r, game) {
                    s.focus = games.iter().position(|g| g.id == game).unwrap_or(0);
                }
                if let Screen::Games { games, .. } = &mut s.screen {
                    *games = Some(r);
                }
            },
        );
    }

    fn host_of_screen(&self) -> Option<Host> {
        match &self.screen {
            Screen::Games { host, .. } | Screen::GameMenu { host, .. } | Screen::HostMenu { host } | Screen::Pairing { host, .. } => self.host(host).cloned(),
            _ => None,
        }
    }

    /// The covers, one by one as they come (off the UI thread: the PC is
    /// asked for those not in the cache).
    fn fetch_covers(&self, host: Host, games: Vec<u32>) {
        let (backend, cache, epoch) = (self.backend.clone(), self.cache.clone(), self.epoch);
        background(move || {
            for game in games {
                if let Some(cover) = covers::load(&cache, &*backend, &host, game) {
                    later(move |s| {
                        if s.epoch == epoch {
                            s.covers.insert(game, Image::from_rgba8(cover));
                        }
                    });
                }
            }
        });
    }

    /// Script steps of its own: `pin` (typed on the PC), `text:<address>`
    /// (typed on the system keyboard), `pad-added:<name>` (a controller,
    /// player 1, `_` for spaces), `pad:<button>` (pressed and let go on it:
    /// `south`, `east`, `back`, `up`, `down`, `left`, `right`, or `menu`,
    /// the in-game menu's four), `key:<code>` (a keyboard key pressed, or
    /// let go with `key:<code>:up`; evdev codes), `mouse:<dx>,<dy>[,<buttons>[,<wheel>]]`.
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
        if let Some(key) = step.strip_prefix("key:") {
            let (code, pressed) = match key.strip_suffix(":up") {
                Some(code) => (code, false),
                None => (key, true),
            };
            let Ok(code) = code.parse() else { return false };
            self.event(Event::Key { code, pressed });
            return true;
        }
        if let Some(motion) = step.strip_prefix("mouse:") {
            let Ok(n) = motion.split(',').map(str::parse).collect::<Result<Vec<i32>, _>>() else { return false };
            let at = |i: usize| n.get(i).copied().unwrap_or(0);
            if n.len() < 2 {
                return false;
            }
            self.event(Event::Pointer { dx: at(0), dy: at(1), buttons: at(2) as u32, wheel: at(3), hwheel: 0 });
            return true;
        }
        if let Some(name) = step.strip_prefix("pad-added:") {
            self.event(Event::PadAdded { pad: 1, name: name.replace('_', " "), player: 1, rumble: true });
            return true;
        }
        if let Some(name) = step.strip_prefix("pad:") {
            use matte_sdk::buttons as b;
            let bit = match name {
                "menu" => b::START | b::BACK | b::LEFT_SHOULDER | b::RIGHT_SHOULDER,
                "south" => b::SOUTH,
                "east" => b::EAST,
                "back" => b::BACK,
                "up" => b::UP,
                "down" => b::DOWN,
                "left" => b::LEFT,
                "right" => b::RIGHT,
                _ => return false,
            };
            for buttons in [bit, 0] {
                self.event(Event::Pad { pad: 1, buttons, axes: [0; 6] });
            }
            return true;
        }
        false
    }
}

/// How far a Choice screen's options scroll for the focused one to show.
fn choice_scroll(choices: &[settings::Choice], focus: usize) -> f32 {
    let height = |c: &settings::Choice| if c.description.is_empty() { CHOICE_ROW } else { CHOICE_ROW_TALL };
    let below = |n: usize| choices.iter().take(n).map(|c| height(c) + CHOICE_GAP).sum::<f32>();
    let bottom = below(focus) + choices.get(focus).map_or(0.0, height);
    let content = below(choices.len()) + CHOICE_PADDING;
    (bottom + CHOICE_BELOW - CHOICE_VIEWPORT).clamp(0.0, (content - CHOICE_VIEWPORT).max(0.0))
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
        config: settings::load(&dir),
        cache: app.cache_dir().to_path_buf(),
        dir,
        asking: HashSet::new(),
        screen: Screen::Hosts,
        focus: 0,
        controllers: Controllers::default(),
        pads: nav::Pads::default(),
        pad_timer: slint::Timer::default(),
        started: Instant::now(),
        covers: HashMap::new(),
        epoch: 0,
        discovery: None,
        held: None,
        session: None,
        stream_open: false,
        stats: play::Stats::default(),
        capturing: false,
        keys: Vec::new(),
    };
    stream.sync();
    STREAM.with(|s| *s.borrow_mut() = Some(stream));
    app.on_event(|event| with(|s| s.event(event)));
    app.on_player(|e| later(move |s| s.player_event(e)));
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
    fn the_controllers_are_counted_and_numbered() {
        let pad = |player| Controller { player, name: "Pad".into(), rumble: true };
        let mut c = Controllers::default();
        assert_eq!((c.label(), c.mask()), ("No controller".into(), 0));
        c.0.insert(7, pad(1));
        assert_eq!(c.label(), "1 controller");
        c.0.insert(9, pad(3));
        assert_eq!(c.label(), "2 controllers");
        assert_eq!((c.number(7), c.number(9), c.number(8)), (Some(0), Some(2), None));
        assert_eq!(c.mask(), 0b101);
        assert_eq!((c.by_number(2), c.by_number(1)), (Some(9), None));
        // Past what a game knows: left out.
        c.0.insert(11, pad(17));
        assert_eq!(c.mask(), 0b101);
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

    #[test]
    fn a_long_choice_scrolls_to_its_focus() {
        let c = StreamConfig::default();
        let bitrates = Setting::Bitrate.choices(&c);
        assert_eq!(choice_scroll(&bitrates, 0), 0.0);
        // The last of 11 options: the first is tall (it says what it does).
        let last = choice_scroll(&bitrates, bitrates.len() - 1);
        // Scrolled to the end: the list's own bottom padding under it.
        assert_eq!(last, CHOICE_ROW_TALL + 11.0 * CHOICE_GAP + 10.0 * CHOICE_ROW + CHOICE_PADDING - CHOICE_VIEWPORT);
        assert!(last > 0.0);
        assert!(choice_scroll(&bitrates, 5) < last);
        assert_eq!(choice_scroll(&Setting::Codec.choices(&c), 2), 0.0);
    }
}
