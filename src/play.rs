//! Playing a game: the player's stream opened on two pipes, the session
//! writing into them from its own threads, the controllers sent to the PC,
//! its rumble sent back to them, and the menu over the game (Back on the
//! remote, or Start + Select + LB + RB on a controller, as Moonlight).
//!
//! The stream ends when the game does, when the viewer disconnects or
//! quits from the menu, and when the app leaves the screen (the game goes
//! on on the PC: its tile says "Resume").

use crate::backend::{Cancel, Error, Game, Host, SessionEvent, Sinks, Status, StreamStats};
use crate::system::{PlayerEvent, Tone};
use crate::{background, later, work, Screen, SettingRow, Stream, StreamWindow};
use matte_sdk::buttons as b;
use std::os::fd::{AsFd, OwnedFd};

/// The buttons that open the menu, held together.
const MENU_COMBO: u32 = b::START | b::BACK | b::LEFT_SHOULDER | b::RIGHT_SHOULDER;
/// Ctrl+Alt+Shift+Q on a keyboard opens the menu, as in Moonlight's own
/// clients. Keys come as positions and the app doesn't know the layout, so
/// Q is either of the two places it has: KEY_Q (QWERTY, QWERTZ) and KEY_A
/// (AZERTY).
const MENU_KEYS: [u16; 2] = [16, 30];
const CTRL: [u16; 2] = [29, 97];
const ALT: [u16; 2] = [56, 100];
const SHIFT: [u16; 2] = [42, 54];

/// The menu's rows, in order.
const RESUME: usize = 0;
const DISCONNECT: usize = 1;
const QUIT: usize = 2;
/// The statistics over the game are asked for this often.
const STATS_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// What the player measures, and how the network does.
#[derive(Default)]
pub struct Stats {
    latency_us: Option<i64>,
    dropped: Option<i64>,
    poor: bool,
}

impl Stats {
    /// For the menu: "Latency 4.2 ms · 3 pictures dropped".
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        if let Some(us) = self.latency_us {
            parts.push(format!("Latency {:.1} ms", us as f64 / 1000.0));
        }
        match self.dropped {
            Some(1) => parts.push("1 picture dropped".into()),
            Some(n) if n > 0 => parts.push(format!("{n} pictures dropped")),
            _ => {}
        }
        if self.poor {
            parts.push("the network is struggling".into());
        }
        if parts.is_empty() {
            return "The game goes on while this menu is open.".into();
        }
        parts.join(" · ")
    }
}

pub fn overlay_rows() -> Vec<SettingRow> {
    let row =
        |label: &str, description: &str, tone: i32| SettingRow { label: label.into(), description: description.into(), kind: 2, tone, ..Default::default() };
    vec![
        row("Resume", "", 0),
        row("Disconnect", "The game goes on on the PC: choose it again to come back.", 0),
        row("Quit the game", "It closes on the PC: what isn't saved is lost.", 3),
    ]
}

impl Stream {
    pub(crate) fn in_game(&self) -> bool {
        matches!(self.screen, Screen::Playing { started: true, overlay: false, .. })
    }

    /// Start `game` on the PC on screen, or go back to it.
    pub(crate) fn play(&mut self, game: Game) {
        let Some(host) = self.host_of_screen() else { return };
        let running = match host.status {
            Status::Online { current_game, .. } => current_game,
            _ => 0,
        };
        if running != 0 && running != game.id {
            self.app.notify(format!("Another game is running on {}: resume it, or quit it from the PC's options.", host.name), Tone::Warning);
            return;
        }
        let pipes = std::io::pipe().and_then(|v| std::io::pipe().map(|a| (v, a)));
        let ((video_read, video_write), (audio_read, audio_write)) = match pipes {
            Ok(p) => p,
            Err(e) => {
                log::error!("stream: pipes: {e}");
                self.app.notify("Game Stream couldn't start the game. Try again.", Tone::Warning);
                return;
            }
        };
        if let Err(e) = self.app.open_stream(video_read.as_fd(), audio_read.as_fd()) {
            log::error!("stream: the player: {e}");
            self.app.notify("Game Stream couldn't open the player. Try again.", Tone::Warning);
            return;
        }
        // The player has its own copies of the read ends.
        drop((video_read, audio_read));
        self.stream_open = true;
        self.stats = Stats::default();
        let name = game.name.clone();
        self.library.played(&host.id, game.id, crate::library::now());
        self.save_library();
        self.show(Screen::Playing { host: host.id.clone(), game: game.id, name: name.clone(), started: false, overlay: false }, 0);
        let epoch = self.epoch;
        let sinks = Sinks { video: std::fs::File::from(OwnedFd::from(video_write)), audio: std::fs::File::from(OwnedFd::from(audio_write)) };
        let (tx, rx) = std::sync::mpsc::channel();
        let (backend, config, id, game_id) = (self.backend.clone(), self.config, host.id.clone(), game.id);
        // The stream has the network to itself.
        self.stop_warming();
        let cancel = Cancel::default();
        self.starting = Some(cancel.clone());
        work(
            move || backend.start(&host, game.id, &config, sinks, tx, &cancel),
            move |s, r| match r {
                Ok(session) if s.epoch == epoch => {
                    s.starting = None;
                    s.session = Some(session);
                    // What it said while starting, then the rest as it comes.
                    while let Ok(e) = rx.try_recv() {
                        s.session_event(e);
                    }
                    std::thread::spawn(move || {
                        for e in rx {
                            later(move |s| {
                                if s.epoch == epoch {
                                    s.session_event(e);
                                }
                            });
                        }
                    });
                }
                // Left while it started.
                Ok(session) => background(move || session.stop()),
                // Back while it started: nothing to say.
                Err(Error::Cancelled) => {}
                Err(e) => {
                    log::info!("stream: {name}: {e}");
                    s.app.notify(format!("Game Stream: {name} didn't start: {e}."), Tone::Warning);
                    if s.epoch == epoch {
                        s.starting = None;
                        s.close_stream();
                        s.open_games_at(id, Some(game_id));
                    }
                }
            },
        );
    }

    pub(crate) fn session_event(&mut self, e: SessionEvent) {
        match e {
            SessionEvent::Started => {
                if let Screen::Playing { started, .. } = &mut self.screen {
                    *started = true;
                }
                for pad in self.controllers.0.keys().copied().collect::<Vec<_>>() {
                    self.pad_arrived(pad);
                }
            }
            SessionEvent::Rumble { pad, strong, weak } => {
                if let Some(id) = self.controllers.by_number(pad) {
                    self.app.rumble(id, strong, weak, 0);
                }
            }
            SessionEvent::Poor(poor) => self.stats.poor = poor,
            // The PC ended it, as asked: the game quit there (its own Quit;
            // Sunshine ends the stream when its application ends).
            SessionEvent::Ended(None) => {
                if let Screen::Playing { name, .. } = &self.screen {
                    self.app.flash(format!("{name} quit on the PC"), Tone::Success);
                }
                self.end_game(false, None);
            }
            SessionEvent::Ended(why) => self.end_game(false, why),
        }
    }

    pub(crate) fn player_event(&mut self, e: PlayerEvent) {
        if !matches!(self.screen, Screen::Playing { .. }) {
            return;
        }
        match e {
            PlayerEvent::Progress { latency_us, dropped } => {
                self.stats.latency_us = latency_us.or(self.stats.latency_us);
                self.stats.dropped = dropped.or(self.stats.dropped);
            }
            // Something else plays, or it failed: the stream is over.
            PlayerEvent::Ended(why) => {
                self.stream_open = false;
                self.end_game(false, why.map(|w| format!("the player stopped ({w})")));
            }
        }
    }

    /// A controller is there: the PC makes one like it for the game.
    pub(crate) fn pad_arrived(&self, pad: u64) {
        let (Some(session), Some(n), Some(c)) = (&self.session, self.controllers.number(pad), self.controllers.0.get(&pad)) else { return };
        session.pad_arrived(n, self.controllers.mask(), &c.name, c.rumble);
    }

    /// Controller `number` left (already out of the controllers): the PC
    /// lets go of its buttons and learns it is gone.
    pub(crate) fn pad_left(&self, number: Option<u8>) {
        if let (Some(session), Some(n)) = (&self.session, number) {
            session.send_pad(n, self.controllers.mask(), 0, &[0; 6]);
        }
    }

    /// A controller in the game: to the PC, unless it asks for the menu.
    pub(crate) fn game_pad(&mut self, pad: u64, buttons: u32, axes: &[i16; 6]) {
        let Some(n) = self.controllers.number(pad) else { return };
        if buttons & MENU_COMBO == MENU_COMBO {
            // The keys are held: what the menu sees of this controller
            // starts from them, so letting go doesn't choose anything.
            let _ = self.pads.update(pad, buttons, axes, self.started.elapsed());
            self.open_overlay();
            return;
        }
        if let Some(session) = &self.session {
            session.send_pad(n, self.controllers.mask(), buttons, axes);
        }
    }

    /// A key in the game: to the PC, unless it asks for the menu.
    pub(crate) fn game_key(&mut self, code: u16, pressed: bool) {
        self.keys.retain(|&k| k != code);
        let held = |keys: &[u16], any: [u16; 2]| keys.iter().any(|k| any.contains(k));
        if pressed && MENU_KEYS.contains(&code) && held(&self.keys, CTRL) && held(&self.keys, ALT) && held(&self.keys, SHIFT) {
            self.open_overlay();
            return;
        }
        if pressed {
            self.keys.push(code);
        }
        if let Some(session) = &self.session {
            session.send_key(code, pressed);
        }
    }

    /// Capture the keyboards and mice in a game with its menu closed, and
    /// give them back otherwise: the menu and the rest of the app go by
    /// actions, like any app. What the PC was told is held is let go.
    pub(crate) fn follow_capture(&mut self) {
        let want = self.in_game();
        if want == self.capturing {
            return;
        }
        self.capturing = want;
        self.keys.clear();
        self.app.capture_input(want, want);
        if !want {
            if let Some(session) = &self.session {
                session.release_all();
            }
        }
    }

    fn open_overlay(&mut self) {
        let Screen::Playing { overlay, started: true, .. } = &mut self.screen else { return };
        *overlay = true;
        self.focus = RESUME;
        // Nothing stays pressed in the game while the menu is open.
        if let Some(session) = &self.session {
            let mask = self.controllers.mask();
            for pad in self.controllers.0.keys() {
                if let Some(n) = self.controllers.number(*pad) {
                    session.send_pad(n, mask, 0, &[0; 6]);
                }
            }
        }
    }

    pub(crate) fn overlay_choose(&mut self) {
        let Screen::Playing { overlay: true, .. } = self.screen else { return };
        match self.focus {
            RESUME => self.overlay_back(),
            DISCONNECT => self.end_game(false, None),
            QUIT => self.end_game(true, None),
            _ => {}
        }
    }

    /// Back: the menu opens, or closes. Before the picture comes, it gives
    /// up.
    pub(crate) fn overlay_back(&mut self) {
        match &mut self.screen {
            Screen::Playing { started: false, .. } => self.end_game(false, None),
            Screen::Playing { overlay: true, .. } => {
                if let Screen::Playing { overlay, .. } = &mut self.screen {
                    *overlay = false;
                }
                // The menu's controllers start over in the game.
                self.pads = crate::nav::Pads::default();
                self.pad_timer.stop();
            }
            Screen::Playing { .. } => self.open_overlay(),
            _ => {}
        }
    }

    fn close_stream(&mut self) {
        if self.stream_open {
            self.app.close_stream();
            self.stream_open = false;
        }
    }

    /// The stream ends (`quit`: the game too); back to the PC's games. Any
    /// rumble stops. `why`: it ended by itself, and the viewer hears why.
    pub(crate) fn end_game(&mut self, quit: bool, why: Option<String>) {
        let Screen::Playing { host, game, name, .. } = &self.screen else { return };
        // Still starting: it stops where it is (asking the PC, connecting).
        if let Some(starting) = self.starting.take() {
            starting.cancel();
        }
        let (id, game, name) = (host.clone(), *game, name.clone());
        // First: the session's writes blocked on a pipe fail, so it stops.
        self.close_stream();
        for pad in self.controllers.0.keys() {
            self.app.rumble(*pad, 0, 0, 0);
        }
        if let Some(why) = why {
            self.app.notify(format!("Game Stream: {name} stopped: {why}."), Tone::Warning);
        }
        let session = self.session.take();
        let host = self.host(&id).cloned();
        let backend = self.backend.clone();
        self.open_games_at(id, Some(game));
        work(
            move || {
                if let Some(s) = session {
                    s.stop();
                }
                match (quit, &host) {
                    (true, Some(h)) => backend.quit(h).map(|_| h.address.clone()),
                    (_, Some(h)) => Ok(h.address.clone()),
                    (_, None) => Err(Error::Cancelled),
                }
            },
            move |s, r| match r {
                // The PC says again what it runs: the tiles follow.
                Ok(address) => s.probe(address, false),
                Err(Error::Cancelled) => {}
                Err(e) => s.app.notify(format!("Game Stream: {name} didn't quit: {e}."), Tone::Warning),
            },
        );
    }

    /// Quit the game a PC runs, from its options.
    pub(crate) fn quit_game(&mut self, host: Host) {
        let backend = self.backend.clone();
        let name = host.name.clone();
        work(
            move || backend.quit(&host).map(|_| host.address.clone()),
            move |s, r| match r {
                Ok(address) => {
                    s.app.flash(format!("The game on {name} quit"), Tone::Success);
                    s.probe(address, false);
                }
                Err(e) => s.app.notify(format!("Game Stream: the game on {name} didn't quit: {e}."), Tone::Warning),
            },
        );
        let id = self.host_of_screen().map(|h| h.id).unwrap_or_default();
        self.show_hosts(&id);
    }

    /// Quit the game PC `host` runs (`running`), from its games; then play
    /// `next`, or show the games again, without it running. Left meanwhile:
    /// the PC is only asked again.
    pub(crate) fn quit_then(&mut self, host: String, running: u32, next: Option<Game>) {
        let Some(h) = self.host(&host).cloned() else { return };
        let (backend, epoch, name) = (self.backend.clone(), self.epoch, h.name.clone());
        work(
            move || backend.quit(&h).map(|_| h.address.clone()),
            move |s, r| match r {
                Ok(address) => {
                    // What the PC runs, as it will say when asked again.
                    if let Some(Status::Online { current_game, .. }) = s.hosts.iter_mut().find(|x| x.id == host).map(|x| &mut x.status) {
                        *current_game = 0;
                    }
                    if s.epoch != epoch {
                        s.probe(address, false);
                        return;
                    }
                    match next {
                        Some(game) => s.play(game),
                        None => {
                            s.app.flash(format!("The game on {name} quit"), Tone::Success);
                            s.open_games_at(host, Some(running));
                        }
                    }
                }
                Err(e) => s.app.notify(format!("Game Stream: the game on {name} didn't quit: {e}."), Tone::Warning),
            },
        );
    }

    /// The playing screen's own properties.
    pub(crate) fn sync_play(&self, ui: &StreamWindow) {
        let (started, overlay, name) = match &self.screen {
            Screen::Playing { started, overlay, name, .. } => (*started, *overlay, name.as_str()),
            _ => (false, false, ""),
        };
        ui.set_started(started);
        ui.set_overlay(overlay);
        ui.set_poor(self.stats.poor);
        ui.set_starting(format!("Starting {name}…").into());
        let rows = self.live.as_ref().map(|live| stats_rows(live, &self.stats)).unwrap_or_default();
        let labels: Vec<&str> = rows.iter().map(|r| r.0).collect();
        let values: Vec<&str> = rows.iter().map(|r| r.1.as_str()).collect();
        ui.set_stats_labels(labels.join("\n").into());
        ui.set_stats_values(values.join("\n").into());
    }

    /// The statistics over the game, if chosen: asked of the session every
    /// second while it streams.
    pub(crate) fn follow_stats(&mut self) {
        let want = self.config.stats && self.session.is_some() && matches!(self.screen, Screen::Playing { started: true, .. });
        if want == self.stats_timer.running() {
            return;
        }
        if want {
            self.refresh_stats();
            self.stats_timer.start(slint::TimerMode::Repeated, STATS_EVERY, || crate::with(Stream::refresh_stats));
        } else {
            self.stats_timer.stop();
            self.live = None;
        }
    }

    fn refresh_stats(&mut self) {
        self.live = self.session.as_ref().map(|s| s.stats());
    }
}

/// The statistics' lines: the stream from the PC to the screen, then what
/// went missing on the way.
fn stats_rows(live: &StreamStats, player: &Stats) -> Vec<(&'static str, String)> {
    let or_dash = |s: Option<String>| s.unwrap_or_else(|| "—".into());
    let mut network = or_dash(live.rtt_ms.map(|(rtt, var)| format!("{rtt} ms round trip, ± {var}")));
    if player.poor {
        network.push_str(" · struggling");
    }
    let mut screen = or_dash(player.latency_us.map(|us| format!("{:.1} ms to the screen", us as f64 / 1000.0)));
    if let Some(d) = player.dropped.filter(|d| *d > 0) {
        screen.push_str(&format!(" · {d} dropped"));
    }
    let caught_up = match live.catch_ups {
        0 => "never".to_string(),
        1 => format!("once · {} pictures skipped", live.skipped),
        n => format!("{n} times · {} pictures skipped", live.skipped),
    };
    vec![
        ("Video", or_dash(Some(live.video.clone()).filter(|v| !v.is_empty()))),
        ("Received", format!("{:.1} fps · {:.1} Mb/s", live.fps, live.kbps as f64 / 1000.0)),
        ("Network", network),
        ("PC", or_dash(live.host_ms.map(|ms| format!("{ms:.1} ms to capture and encode")))),
        ("This box", format!("{:.1} ms waiting · {:.1} ms to the player", live.queue_ms, live.write_ms)),
        ("Player", screen),
        ("Lost", format!("{} pictures", live.lost)),
        ("Caught up", caught_up),
        ("Sound", format!("{} · {} ms waiting", or_dash(Some(live.audio.clone()).filter(|a| !a.is_empty())), live.audio_queued_ms)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menus_line() {
        let mut s = Stats::default();
        assert_eq!(s.line(), "The game goes on while this menu is open.");
        s.latency_us = Some(4_230);
        s.dropped = Some(1);
        assert_eq!(s.line(), "Latency 4.2 ms · 1 picture dropped");
        s.dropped = Some(12);
        s.poor = true;
        assert_eq!(s.line(), "Latency 4.2 ms · 12 pictures dropped · the network is struggling");
        assert_eq!(overlay_rows().len(), 3);
        assert_eq!(overlay_rows()[QUIT].tone, 3);
    }

    #[test]
    fn the_statistics_lines() {
        let live = StreamStats {
            video: "H.264 · 1920×1080 · 60 fps".into(),
            fps: 59.94,
            kbps: 18_400,
            rtt_ms: Some((3, 1)),
            host_ms: None,
            queue_ms: 0.8,
            write_ms: 12.0,
            lost: 2,
            catch_ups: 3,
            skipped: 41,
            audio: String::new(),
            audio_queued_ms: 20,
        };
        let player = Stats { latency_us: Some(12_300), dropped: Some(4), poor: true };
        let rows = stats_rows(&live, &player);
        let at = |label: &str| rows.iter().find(|r| r.0 == label).map(|r| r.1.clone()).unwrap();
        assert_eq!(at("Received"), "59.9 fps · 18.4 Mb/s");
        assert_eq!(at("Network"), "3 ms round trip, ± 1 · struggling");
        assert_eq!(at("PC"), "—", "it didn't say");
        assert_eq!(at("This box"), "0.8 ms waiting · 12.0 ms to the player");
        assert_eq!(at("Player"), "12.3 ms to the screen · 4 dropped");
        assert_eq!(at("Caught up"), "3 times · 41 pictures skipped");
        assert_eq!(at("Sound"), "— · 20 ms waiting");
        assert_eq!(stats_rows(&StreamStats::default(), &Stats::default()).iter().find(|r| r.0 == "Caught up").unwrap().1, "never");
    }
}
