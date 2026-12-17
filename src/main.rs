//! Game Stream: play the games of a PC on the TV, streamed by Sunshine (the
//! Moonlight protocol), with the box's controllers.
//!
//! The PCs (found on the network or added by address) as profiles,
//! pairing with one by PIN, its games as a library (searched, sorted), how
//! they are streamed (Settings, the gear), and playing them (`play`).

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
mod details;
mod library;
mod moonlight;
mod nav;
mod page;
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
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};
use system::{Action, App, Event, RequestText, TextLayout, Tone};

/// Rows on screen at once: the list scrolls by the focus past them.
const VISIBLE_ROWS: usize = 7;
/// The library's bar: the search, the sort, the PC, the gear.
const BAR_SEARCH: usize = 0;
const BAR_SORT: usize = 1;
const BAR_PC: usize = 2;
const BAR_GEAR: usize = 3;
/// A PC's colour, by its id.
const PC_COLORS: [u32; 8] = [0x3D6FD9, 0x7B4FD6, 0xC2457A, 0xD9793D, 0x2E9E83, 0x5B8C3A, 0xB8475A, 0x4A7FA8];
/// The games' grid: the same as `ui/games.slint`'s.
const GRID_COLUMNS: usize = 7;
/// A PC woken is asked again this often, this many times (a minute: long
/// enough for one to start from off).
const WAKE_EVERY: Duration = Duration::from_secs(3);
const WAKE_TRIES: usize = 20;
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

/// Where the focus is, on the PCs and the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
    /// The bar across the top: the PCs' gear, or the library's item.
    Top(usize),
    /// The PCs' cards, the library's games.
    Main,
    /// Under the PCs: Manage PCs.
    Below,
}

/// What the system keyboard was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    Address,
    Search,
}

enum Screen {
    /// The PCs, then "Add a PC"; the gear above them, Manage PCs under.
    Hosts,
    /// What can be done with a PC (chosen while managing them).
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
    /// A game's page (`page`): play it; or resume it or quit it, if the PC
    /// runs it; or quit the other one the PC runs, and play it. The grid,
    /// kept as it was, comes back with Back.
    GameMenu {
        host: String,
        games: Games,
        game: Game,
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
    /// The PCs woken, by address, until they answer.
    waking: HashSet<String>,
    screen: Screen,
    /// The row, the PC, the game or the option with the focus.
    focus: usize,
    /// On the PCs and the library: the bar, the cards or games, or under.
    zone: Zone,
    /// The PCs' cards open their options.
    managing: bool,
    /// The library: what it's searched for, how it's sorted, what was played.
    query: String,
    library: library::Library,
    asked: Asked,
    /// The library left for the settings (its PC and games), to come back to.
    kept: Option<(String, Games)>,
    /// Where games' details come from.
    catalog: Arc<dyn details::Catalog>,
    /// The page on screen.
    page: page::Page,
    /// The library's backdrops (by PC and game), and those asked.
    backdrops: HashMap<(String, u32), Image>,
    backdrop_asked: HashSet<(String, u32)>,
    /// The focused game whose page is made ready (`page::follow_prefetch`),
    /// once the focus stays on it a moment.
    prefetched: Option<(String, u32)>,
    prefetch_timer: slint::Timer,
    /// Stops the library's pages being made ready one by one, in the
    /// background (`page::warm_library`).
    warming: Arc<AtomicBool>,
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
    /// Stops the game being started (Back before its picture comes).
    starting: Option<Cancel>,
    /// The game streamed, once it started.
    session: Option<Box<dyn backend::Session>>,
    /// The player has a stream of ours open.
    stream_open: bool,
    stats: play::Stats,
    /// The statistics over the game (Settings > Statistics): the
    /// session's, asked every second.
    live: Option<backend::StreamStats>,
    stats_timer: slint::Timer,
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
            s.follow_backdrop();
            s.follow_prefetch();
            s.follow_stats();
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

/// `job` for each of `items`, `threads` at a time, in their order (each
/// thread takes the next): pictures from the web come faster together.
/// Headless, one after the other: scripts see the same order every run.
fn each<T: Send>(items: Vec<T>, threads: usize, job: impl Fn(T) + Sync) {
    if system::headless() || threads <= 1 || items.len() <= 1 {
        items.into_iter().for_each(job);
        return;
    }
    let n = threads.min(items.len());
    let queue = std::sync::Mutex::new(items.into_iter());
    std::thread::scope(|s| {
        for _ in 0..n {
            s.spawn(|| loop {
                let Some(item) = queue.lock().unwrap_or_else(|e| e.into_inner()).next() else { break };
                job(item);
            });
        }
    });
}

/// The screen's epoch (`Stream::epoch`), for work off the UI thread: what
/// is for a screen left stops.
static EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether the screen `epoch` was made for is still the one on screen.
fn current(epoch: u64) -> bool {
    EPOCH.load(std::sync::atomic::Ordering::SeqCst) == epoch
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

    /// The library's games, as shown: searched, sorted.
    fn shown(&self) -> Vec<Game> {
        match &self.screen {
            Screen::Games { host, games: Some(Ok(g)) } => self.library.shown(host, g, &self.query, self.playing()),
            _ => Vec::new(),
        }
    }

    /// The PCs' cards: "Add a PC" after them, but while managing them.
    fn cards(&self) -> usize {
        self.hosts.len() + usize::from(!self.managing)
    }

    /// What the focus can land on.
    fn count(&self) -> usize {
        match &self.screen {
            Screen::Pairing { .. } | Screen::Playing { overlay: false, .. } => 0,
            Screen::Choice(s) => s.choices(&self.config).len(),
            Screen::Hosts => self.cards(),
            Screen::Games { .. } => self.shown().len(),
            _ => self.rows().len(),
        }
    }

    fn rows(&self) -> Vec<SettingRow> {
        let row = |label: &str, description: &str, kind: i32| SettingRow { label: label.into(), description: description.into(), kind, ..Default::default() };
        match &self.screen {
            Screen::HostMenu { host } => {
                let Some(h) = self.host(host) else { return Vec::new() };
                let first = match h.status {
                    Status::Online { paired: true, .. } => row("Games", "See its games, and play one.", 3),
                    Status::Online { paired: false, .. } => row("Pair", "Shows a PIN to type on the PC.", 3),
                    Status::Offline(_) if h.mac.is_some() => row("Wake it", "Wakes the PC over the network, then asks it again.", 2),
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
            Screen::Playing { overlay: true, .. } => play::overlay_rows(),
            Screen::Hosts | Screen::Games { .. } | Screen::GameMenu { .. } | Screen::Pairing { .. } | Screen::Choice(_) | Screen::Playing { .. } => Vec::new(),
        }
    }

    /// The PC is streaming a game (to this TV or another).
    fn running_game(&self, h: &Host) -> bool {
        matches!(h.status, Status::Online { paired: true, current_game } if current_game != 0)
    }

    /// The game running on the PC on screen, 0 if none.
    fn playing(&self) -> u32 {
        let (Screen::Games { host, .. } | Screen::GameMenu { host, .. }) = &self.screen else { return 0 };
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
            Screen::Games { .. } => 2,
            Screen::Choice(_) => 3,
            Screen::Playing { .. } => 4,
            Screen::Hosts => 5,
            Screen::GameMenu { .. } => 6,
            _ => 0,
        };
        ui.set_mode(mode);
        ui.set_controllers(self.controllers.label().into());
        let top = |zone: Zone| match zone {
            Zone::Top(i) => i as i32,
            _ => -1,
        };
        match mode {
            6 => self.sync_page(&ui),
            0 | 4 => {
                let start = (self.focus + 1).saturating_sub(VISIBLE_ROWS);
                let shown: Vec<SettingRow> = self.rows().into_iter().skip(start).take(VISIBLE_ROWS).collect();
                ui.set_rows(ModelRc::new(VecModel::from(shown)));
                ui.set_focused_row((self.focus - start) as i32);
            }
            2 => {
                let Screen::Games { host, games } = &self.screen else { unreachable!() };
                let playing = self.playing();
                let shown = self.shown();
                let tiles: Vec<GameTile> = shown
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
                ui.set_bar(top(self.zone));
                ui.set_query(self.query.clone().into());
                ui.set_sort(self.library.sort.label().into());
                let pc = self.host(host);
                ui.set_pc(pc.map(|h| h.name.clone()).unwrap_or_default().into());
                ui.set_pc_color(pc_color(host));
                let running = games.as_ref().and_then(|g| g.as_ref().ok()).and_then(|g| g.iter().find(|g| g.id == playing));
                ui.set_pc_status(running.map_or_else(|| "Paired".to_string(), |g| format!("Playing {}", g.name)).into());
                let n = shown.len();
                ui.set_grid_heading(if self.query.is_empty() { "All games".into() } else { format!("Results for “{}”", self.query).into() });
                ui.set_grid_count(
                    match n {
                        0 => String::new(),
                        1 => "1 game".into(),
                        n => format!("{n} games"),
                    }
                    .into(),
                );
                let pc_name = pc.map_or("the PC", |h| h.name.as_str());
                let (busy, empty) = match games {
                    None => (true, format!("Asking {pc_name} for its games…")),
                    Some(Err(e)) => (false, format!("{pc_name}: {e}.")),
                    Some(Ok(g)) if g.is_empty() => (false, "No games yet: add some in Sunshine's web page, under Applications.".to_string()),
                    Some(Ok(_)) if n == 0 => (false, format!("No game matches “{}”.", self.query)),
                    Some(Ok(_)) => (false, String::new()),
                };
                ui.set_busy(busy);
                ui.set_empty(empty.into());
                let backdrop = self.backdrop_key().and_then(|k| self.backdrops.get(&k));
                ui.set_has_backdrop(backdrop.is_some());
                ui.set_backdrop(backdrop.cloned().unwrap_or_default());
            }
            5 => {
                let cards: Vec<PcCard> = self
                    .hosts
                    .iter()
                    .map(|h| pc_card(h, self.asking.contains(&h.address), self.waking.contains(&h.address)))
                    .chain((!self.managing).then(|| PcCard { name: "Add a PC".into(), add: true, ..Default::default() }))
                    .collect();
                ui.set_pcs(ModelRc::new(VecModel::from(cards)));
                ui.set_focused_row(self.focus as i32);
                ui.set_zone(match self.zone {
                    Zone::Top(_) => 0,
                    Zone::Main => 1,
                    Zone::Below => 2,
                });
                ui.set_managing(self.managing);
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
                ("Game Stream".to_string(), "Play the games of a PC running Sunshine, with your controllers. Add your PC to start.".to_string(), "", "", "")
            }
            Screen::Hosts if self.managing => ("Manage PCs".into(), "Choose a PC to pair it again, quit its game, or forget it.".into(), "", "", ""),
            Screen::Hosts => ("Play from which PC?".into(), String::new(), "", "", ""),
            Screen::HostMenu { host } => (name(host), self.host(host).map(|h| h.address.clone()).unwrap_or_default(), "", "Choose", "PCs"),
            Screen::Pairing { host, pin, .. } => (
                format!("Pair with {}", self.host(host).map(|h| h.name.as_str()).unwrap_or("the PC")),
                "Once paired, this TV plays from the PC without asking again.".into(),
                pin.as_str(),
                "",
                "Cancel",
            ),
            Screen::Games { host, .. } => (name(host), String::new(), "", "", ""),
            Screen::GameMenu { game, .. } => (game.name.clone(), String::new(), "", "", ""),
            Screen::Settings => (
                "Settings".into(),
                "How the PCs stream their games to this TV. The PC needs to handle what's chosen.".into(),
                "",
                "Change",
                if self.kept.is_some() { "Games" } else { "PCs" },
            ),
            Screen::Choice(s) => (s.label().into(), String::new(), "", "Choose", "Streaming settings"),
            Screen::Playing { name, started: true, .. } => (name.clone(), self.stats.line(), "", "Choose", "Resume"),
            Screen::Playing { name, .. } => (name.clone(), String::new(), "", "", "Cancel"),
        };
        let info = match self.screen {
            Screen::Settings => format!(
                "Game Stream {}\nMoonlight's protocol, to play from Sunshine on Windows, Linux or macOS.\n\nOn a game, Ctrl+Alt+Shift+Q or Start + Select + LB + RB open its menu.",
                env!("CARGO_PKG_VERSION")
            ),
            _ => String::new(),
        };
        ui.set_info(info.into());
        ui.set_heading(title.into());
        ui.set_subtitle(subtitle.into());
        ui.set_pin(pin.into());
        ui.set_ok_hint(ok.into());
        ui.set_back_hint(back.into());
        self.sync_play(&ui);
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Open(_) | Event::Visible(true) => self.look(),
            Event::Visible(false) | Event::Stop => self.away(),
            Event::Action(a) => self.action(a),
            Event::Text(Some(text)) => self.typed(text.trim().to_string()),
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

    /// The focus moves.
    fn go(&mut self, action: Action) {
        let count = self.count();
        match (&self.screen, self.zone, action) {
            // The PCs: the gear above the cards, Manage PCs under them.
            (Screen::Hosts, Zone::Main, Action::Left) => self.focus = self.focus.saturating_sub(1),
            (Screen::Hosts, Zone::Main, Action::Right) => self.focus = (self.focus + 1).min(count.saturating_sub(1)),
            (Screen::Hosts, Zone::Main, Action::Up) => self.zone = Zone::Top(0),
            (Screen::Hosts, Zone::Main, Action::Down) if !self.hosts.is_empty() => self.zone = Zone::Below,
            (Screen::Hosts, Zone::Top(_), Action::Down) | (Screen::Hosts, Zone::Below, Action::Up) => self.zone = Zone::Main,
            (Screen::Hosts, ..) => {}
            // The library: its bar above the games.
            (Screen::Games { .. }, Zone::Top(i), Action::Left) => self.zone = Zone::Top(i.saturating_sub(1)),
            (Screen::Games { .. }, Zone::Top(i), Action::Right) => self.zone = Zone::Top((i + 1).min(BAR_GEAR)),
            (Screen::Games { .. }, Zone::Top(_), Action::Down) if count > 0 => self.zone = Zone::Main,
            (Screen::Games { .. }, Zone::Top(_), _) => {}
            (Screen::Games { .. }, _, _) => match nav::grid(self.focus, count, GRID_COLUMNS, action) {
                Some(f) => self.focus = f,
                None if action == Action::Up => self.zone = Zone::Top(BAR_SEARCH),
                None => {}
            },
            (Screen::GameMenu { .. }, ..) => self.page_go(action),
            (_, _, Action::Up) => self.focus = self.focus.saturating_sub(1),
            (_, _, Action::Down) => self.focus = (self.focus + 1).min(count.saturating_sub(1)),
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
        self.stop_warming();
        self.prefetch_timer.stop();
        self.prefetched = None;
        self.pads = nav::Pads::default();
        self.pad_timer.stop();
        self.end_game(false, None);
        if let Screen::Pairing { cancel, .. } = &self.screen {
            cancel.cancel();
            self.screen = Screen::Hosts;
            self.bump();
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

    /// Wake a PC that doesn't answer (Wake-on-LAN), then ask it again every
    /// few seconds until it does: a PC takes a while to start.
    fn wake(&mut self, host: Host) {
        if !self.waking.insert(host.address.clone()) {
            return;
        }
        let (backend, known) = (self.backend.clone(), self.hosts.clone());
        let (address, name) = (host.address.clone(), host.name.clone());
        work(
            move || {
                backend.wake(&host)?;
                // Headless, the demo's PCs answer at once or never.
                let tries = if system::headless() { 1 } else { WAKE_TRIES };
                let mut answer = Err(backend::Error::Network("no answer".into()));
                for i in 0..tries {
                    if i > 0 {
                        std::thread::sleep(WAKE_EVERY);
                    }
                    answer = backend.probe(&host.address, &known);
                    if answer.is_ok() {
                        break;
                    }
                }
                answer
            },
            move |s, r| {
                s.waking.remove(&address);
                match r {
                    Ok(host) => {
                        s.upsert(host);
                        s.save();
                        s.app.flash(format!("{name} is awake"), Tone::Success);
                    }
                    Err(e) => {
                        log::info!("stream: waking {name}: {e}");
                        s.app.notify(format!("Game Stream: {name} didn't wake up: {e}. Is Wake-on-LAN on in its settings?"), Tone::Warning);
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

    /// A new epoch: what was asked for the screen before is late.
    fn bump(&mut self) {
        self.epoch += 1;
        EPOCH.store(self.epoch, std::sync::atomic::Ordering::SeqCst);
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
        self.bump();
        self.held = None;
        // Managing the PCs goes on in a PC's options, not further.
        if !matches!(screen, Screen::Hosts | Screen::HostMenu { .. }) {
            self.managing = false;
        }
        self.screen = screen;
        self.focus = focus;
        self.zone = Zone::Main;
    }

    /// The PCs, with the focus on this one.
    fn show_hosts(&mut self, at: &str) {
        let focus = self.hosts.iter().position(|h| h.id == at).unwrap_or(0);
        self.show(Screen::Hosts, focus);
    }

    fn choose(&mut self) {
        let n = self.hosts.len();
        match &self.screen {
            Screen::Hosts if self.zone == Zone::Top(0) => {
                self.kept = None;
                self.show(Screen::Settings, 0);
            }
            Screen::Hosts if self.zone == Zone::Below => {
                self.managing = !self.managing;
                self.zone = Zone::Main;
                self.focus = 0;
            }
            Screen::Hosts if self.focus >= n => {
                self.asked = Asked::Address;
                self.app.text_input(RequestText { title: "PC address".into(), max_length: 253, layout: Some(TextLayout::Address), ..Default::default() })
            }
            Screen::Hosts if self.managing => {
                let host = self.hosts[self.focus].id.clone();
                self.show(Screen::HostMenu { host }, 0);
            }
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
            Screen::Games { .. } if self.zone == Zone::Top(BAR_SEARCH) => {
                self.asked = Asked::Search;
                let initial = (!self.query.is_empty()).then(|| self.query.clone());
                self.app.text_input(RequestText {
                    title: "Search games".into(),
                    max_length: 100,
                    initial,
                    done_label: Some("Search".into()),
                    ..Default::default()
                });
            }
            Screen::Games { .. } if self.zone == Zone::Top(BAR_SORT) => {
                self.library.sort = self.library.sort.next();
                self.save_library();
                self.focus = 0;
            }
            Screen::Games { host, .. } if self.zone == Zone::Top(BAR_PC) => {
                let host = host.clone();
                self.show_hosts(&host);
            }
            Screen::Games { host, games: Some(games) } if self.zone == Zone::Top(BAR_GEAR) => {
                self.kept = Some((host.clone(), games.clone()));
                self.show(Screen::Settings, 0);
            }
            Screen::Games { host, games: Some(games) } => {
                let Some(game) = self.shown().get(self.focus).cloned() else { return };
                let (host, games) = (host.clone(), games.clone());
                self.open_page(host, games, game);
            }
            Screen::GameMenu { .. } => self.page_choose(),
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
            // Off or asleep, and it said how to wake it.
            Status::Offline(_) if host.mac.is_some() => {
                self.show_hosts(&host.id);
                self.wake(host);
            }
            // Asked again: it may be up now.
            _ => {
                self.show_hosts(&host.id);
                self.probe(host.address, true);
            }
        }
    }

    fn back(&mut self) {
        // On a page, a screenshot full screen closes first.
        if matches!(self.screen, Screen::GameMenu { .. }) && self.page_back() {
            return;
        }
        match &self.screen {
            Screen::Hosts if self.managing => {
                self.managing = false;
                self.zone = Zone::Below;
            }
            Screen::Hosts => self.app.close(),
            Screen::Pairing { host, cancel, .. } => {
                cancel.cancel();
                let host = host.clone();
                self.show_hosts(&host);
            }
            // A search is let go first.
            Screen::Games { .. } if !self.query.is_empty() => {
                self.query.clear();
                self.focus = 0;
                self.zone = Zone::Main;
            }
            Screen::HostMenu { host } | Screen::Games { host, .. } => {
                let host = host.clone();
                self.show_hosts(&host);
            }
            Screen::GameMenu { host, games, game, .. } => {
                let (host, games, id) = (host.clone(), games.clone(), game.id);
                self.show(Screen::Games { host, games: Some(games) }, 0);
                self.focus = self.shown().iter().position(|g| g.id == id).unwrap_or(0);
            }
            // Back where the gear was.
            Screen::Settings => match self.kept.take() {
                Some((host, games)) => {
                    self.show(Screen::Games { host, games: Some(games) }, 0);
                    self.zone = Zone::Top(BAR_GEAR);
                }
                None => {
                    self.show(Screen::Hosts, 0);
                    self.zone = Zone::Top(0);
                }
            },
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
        self.library.forget(&host.id);
        self.save_library();
        if self.hosts.is_empty() {
            self.managing = false;
        }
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
        self.query.clear();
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
                if let Screen::Games { games, .. } = &mut s.screen {
                    *games = Some(r);
                }
                // Their pages made ready behind, in the order shown.
                let names = s.shown().into_iter().map(|g| g.name).collect();
                s.warm_library(names);
                if let Some(game) = game {
                    s.focus = s.shown().iter().position(|g| g.id == game).unwrap_or(0);
                }
            },
        );
    }

    /// What was typed on the system keyboard: a PC's address, or a search
    /// (empty: none).
    fn typed(&mut self, text: String) {
        match self.asked {
            Asked::Address if !text.is_empty() => self.probe(text, true),
            Asked::Address => {}
            Asked::Search if matches!(self.screen, Screen::Games { .. }) => {
                self.query = text;
                self.focus = 0;
                if !self.shown().is_empty() {
                    self.zone = Zone::Main;
                }
            }
            Asked::Search => {}
        }
    }

    fn save_library(&self) {
        if let Err(e) = self.library.save(&self.dir) {
            log::warn!("stream: can't save the library: {e}");
        }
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

    /// Script steps of its own: `pin` (typed on the PC), `pc-quit` (the
    /// game quit on the PC, which ends the stream), `text:<address>`
    /// (typed on the system keyboard), `pad-added:<name>` (a controller,
    /// player 1, `_` for spaces), `pad:<button>` (pressed and let go on it:
    /// `south`, `east`, `back`, `up`, `down`, `left`, `right`, or `menu`,
    /// the in-game menu's four), `key:<code>` (a keyboard key pressed, or
    /// let go with `key:<code>:up`; evdev codes), `mouse:<dx>,<dy>[,<buttons>[,<wheel>]]`.
    fn script_step(&mut self, step: &str) -> bool {
        // The PC ends the stream: the game quit there.
        if step == "pc-quit" {
            self.session_event(backend::SessionEvent::Ended(None));
            return true;
        }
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

/// A PC's card: its name, where it stands, its colour.
fn pc_card(h: &Host, asking: bool, waking: bool) -> PcCard {
    let (status, tone, playing) = match &h.status {
        _ if waking => ("Waking…".to_string(), 0, false),
        _ if asking => ("Asking…".to_string(), 0, false),
        Status::Unknown => (h.address.clone(), 0, false),
        Status::Offline(_) => ("No answer".into(), 2, false),
        Status::Online { paired: true, current_game } if *current_game != 0 => ("Paired".into(), 1, true),
        Status::Online { paired: true, .. } => ("Paired".into(), 1, false),
        Status::Online { paired: false, .. } => ("Not paired".into(), 0, false),
    };
    PcCard { name: h.name.clone().into(), status: status.into(), tone, color: pc_color(&h.id), playing, busy: asking || waking, add: false }
}

/// A PC's colour: always the same for its id.
fn pc_color(id: &str) -> slint::Color {
    let hash = id.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    slint::Color::from_argb_encoded(0xFF00_0000 | PC_COLORS[hash as usize % PC_COLORS.len()])
}

/// The app's icon, for the bar.
fn logo() -> Image {
    let Ok(icon) = image::load_from_memory(include_bytes!("../stream-icon.png")) else { return Image::default() };
    let icon = icon.resize_exact(56, 56, image::imageops::FilterType::Triangle).into_rgba8();
    Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(icon.as_raw(), 56, 56))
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
    ui.set_logo(logo());
    let stream = Stream {
        app: app.clone(),
        ui: ui.as_weak(),
        backend,
        hosts: store::load_hosts(&dir),
        config: settings::load(&dir),
        library: library::Library::load(&dir),
        cache: app.cache_dir().to_path_buf(),
        dir,
        asking: HashSet::new(),
        waking: HashSet::new(),
        screen: Screen::Hosts,
        focus: 0,
        zone: Zone::Main,
        managing: false,
        query: String::new(),
        asked: Asked::Address,
        kept: None,
        catalog: if system::headless() { Arc::new(demo::DemoCatalog) } else { Arc::new(details::Web) },
        page: page::Page::default(),
        backdrops: HashMap::new(),
        backdrop_asked: HashSet::new(),
        prefetched: None,
        prefetch_timer: slint::Timer::default(),
        warming: Arc::new(AtomicBool::new(false)),
        controllers: Controllers::default(),
        pads: nav::Pads::default(),
        pad_timer: slint::Timer::default(),
        started: Instant::now(),
        covers: HashMap::new(),
        epoch: 0,
        discovery: None,
        held: None,
        starting: None,
        session: None,
        stream_open: false,
        stats: play::Stats::default(),
        live: None,
        stats_timer: slint::Timer::default(),
        capturing: false,
        keys: Vec::new(),
    };
    // The pictures kept by the pages: down to their room, now and then.
    let cache = stream.cache.clone();
    background(move || details::trim(&cache, details::PICTURES_MAX));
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
    fn a_pcs_card_says_where_it_stands() {
        let mut h = Host { id: "PC1".into(), name: "GAMING-PC".into(), address: "192.168.1.20".into(), ..Default::default() };
        let card = |h: &Host| {
            let c = pc_card(h, false, false);
            (c.status.to_string(), c.tone, c.playing)
        };
        assert_eq!(card(&h), ("192.168.1.20".into(), 0, false));
        h.status = Status::Offline("it doesn't answer".into());
        assert_eq!(card(&h), ("No answer".into(), 2, false));
        h.status = Status::Online { paired: false, current_game: 0 };
        assert_eq!(card(&h), ("Not paired".into(), 0, false));
        h.status = Status::Online { paired: true, current_game: 0 };
        assert_eq!(card(&h), ("Paired".into(), 1, false));
        h.status = Status::Online { paired: true, current_game: 7 };
        assert_eq!(card(&h), ("Paired".into(), 1, true));
        let asked = pc_card(&h, true, false);
        assert!(asked.busy && asked.status == "Asking…");
        // Its colour is its own, every time.
        assert_eq!(pc_color("PC1"), pc_card(&h, false, false).color);
        let woken = pc_card(&h, false, true);
        assert!(woken.busy && woken.status == "Waking…");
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
