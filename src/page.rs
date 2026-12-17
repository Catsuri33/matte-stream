//! A game's page (OK on a game of the library), as in a game library: its
//! pictures, Play (or Resume and Quit, or quitting the game the PC runs
//! first), and its details, looked for by name (`details`). Down from the
//! buttons, its screenshots; OK on one shows it full screen (the viewer:
//! Left and Right go through them, Back closes it). Also the library's
//! backdrop: the focused game's cover, blurred.
//!
//! Every picture is made the size it's shown, off the UI thread (the
//! software renderer would scale it at every frame, blocky), and kept so.
//! A page is made ready before it's opened: the focused game's once the
//! focus stays on it a moment, and the whole library's, one by one, in the
//! background. Its pictures come a few at a time; until its wide picture
//! does, the library's backdrop stands in for it.

use crate::backend::Game;
use crate::details::{self, Catalog, Details, Fit};
use crate::system::Action;
use crate::{background, covers, current, each, later, library, system, work, Fact, Games, PageButton, Screen, Stream, StreamWindow, Zone};
use slint::{Image, ModelRc, VecModel};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The sizes of `ui/page.slint`'s pictures, and of the library's backdrop.
const HERO: (u32, u32) = (1920, 680);
const COVER: (u32, u32) = (240, 320);
const TROPHY: u32 = 64;
const SHOT: (u32, u32) = (320, 180);
const BACKDROP: (u32, u32) = (1920, 1080);
/// A screenshot full screen: fitted inside it.
const FULL: (u32, u32) = (1920, 1080);
/// Backdrops kept: those of the games last focused.
const BACKDROPS: usize = 8;
/// Pictures asked at once (from one or two hosts: the stores' CDNs).
const PICTURE_THREADS: usize = 4;
/// The focus stays on a game this long: its page is made ready.
const PREFETCH_AFTER: Duration = Duration::from_millis(300);
/// Between two of the library's pages made ready, if the web was asked:
/// gentle on the stores (the Steam Store answers some 200 requests in 5
/// minutes).
const WARM_GAP: Duration = Duration::from_secs(2);

/// What a page has, as it comes.
#[derive(Default)]
pub(crate) struct Page {
    /// `None` while asked; `Some(None)`: nothing found, or nothing could
    /// be asked (`failed`).
    details: Option<Option<Details>>,
    failed: bool,
    /// The library's backdrop, until the wide picture comes.
    soft: Option<Image>,
    hero: Option<Image>,
    cover: Option<Image>,
    /// The achievements' icons, each with its place in the details' list.
    trophies: Vec<(usize, Image)>,
    /// The screenshots, small, each with its place in the details' list.
    shots: Vec<(usize, Image)>,
    /// The screenshot focused (in `shots`), and the one shown full screen.
    shot: usize,
    viewer: Option<usize>,
    /// Screenshots full size, by their place in the details' list.
    full: std::collections::HashMap<usize, Image>,
}

impl Page {
    /// Screenshot `i` came: in its place, the focus kept on the one it was
    /// on (they come a few at a time, in any order).
    fn add_shot(&mut self, i: usize, shot: Image) {
        let at = self.shots.partition_point(|(j, _)| *j < i);
        self.shots.insert(at, (i, shot));
        if self.shots.len() > 1 && at <= self.shot {
            self.shot += 1;
        }
        if let Some(v) = self.viewer.as_mut().filter(|v| at <= **v) {
            *v += 1;
        }
    }

    fn add_trophy(&mut self, i: usize, icon: Image) {
        let at = self.trophies.partition_point(|(j, _)| *j < i);
        self.trophies.insert(at, (i, icon));
    }
}

/// What a page's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Do {
    Play,
    Resume,
    Quit,
    /// Quit the game the PC runs, then play this one.
    QuitThenPlay,
}

/// A picture of a page, to ask for.
enum Picture {
    Hero(String),
    Shot(usize, String),
    Trophy(usize, String),
}

/// Make `name`'s page ready: its details, its wide picture (the biggest
/// to ask and to make). `Ok(true)`: the web was asked.
fn warm(cache: &Path, catalog: &dyn Catalog, name: &str) -> Result<bool, String> {
    let now = library::now();
    let mut asked = !details::known(cache, name, now);
    let found = details::find(cache, catalog, name, now)?;
    if let Some(url) = found.and_then(|d| d.hero) {
        if !details::settled(cache, &url, HERO, Fit::Fill) {
            asked = true;
            let _ = details::sized(cache, catalog, &url, HERO, Fit::Fill);
        }
    }
    Ok(asked)
}

/// What a page says when there's nothing to say about the game.
const NOTHING: &str = "Nothing found about it on the Steam Store, GOG or Wikipedia.";
const UNREACHABLE: &str = "The Steam Store, GOG and Wikipedia couldn't be reached: its details will be looked for again next time.";

/// What `follow_prefetch` waits on.
fn prefetch_key(s: &Stream) -> Option<((String, u32), String)> {
    let Screen::Games { host, .. } = &s.screen else { return None };
    if s.zone != Zone::Main {
        return None;
    }
    s.shown().get(s.focus).map(|g| ((host.clone(), g.id), g.name.clone()))
}

impl Stream {
    /// The page of `game`; its details and pictures come after.
    pub(crate) fn open_page(&mut self, host: String, games: Games, game: Game) {
        let soft = self.backdrops.get(&(host.clone(), game.id)).cloned();
        self.show(Screen::GameMenu { host: host.clone(), games, game: game.clone() }, 0);
        self.page = Page { soft, ..Page::default() };
        let epoch = self.epoch;
        let (cache, catalog) = (self.cache.clone(), self.catalog.clone());
        let name = game.name.clone();
        work(
            move || details::find(&cache, &*catalog, &name, library::now()),
            move |s, found| {
                if s.epoch != epoch {
                    return;
                }
                let found = found.unwrap_or_else(|e| {
                    log::info!("stream: details of {}: {e}", game.name);
                    s.page.failed = true;
                    None
                });
                s.page.details = Some(found.clone());
                let soft = s.page.soft.is_some();
                s.page_pictures(&host, game.id, found, soft);
            },
        );
    }

    /// The page's pictures, each as it comes: the cover, then a few at a
    /// time the hero (else the cover blurred, but for the backdrop standing
    /// in: `soft`), the screenshots, the achievements'.
    fn page_pictures(&self, host: &str, game: u32, found: Option<Details>, soft: bool) {
        let (epoch, cache, catalog) = (self.epoch, self.cache.clone(), self.catalog.clone());
        let host = host.to_string();
        background(move || {
            let set = move |f: Box<dyn FnOnce(&mut Page) + Send>| {
                later(move |s| {
                    if s.epoch == epoch {
                        f(&mut s.page);
                    }
                })
            };
            let original = covers::original(&cache, &host, game);
            if let Some(cover) = original.as_deref().and_then(|raw| covers::fitted(raw, COVER.0, COVER.1)) {
                set(Box::new(move |p| p.cover = Some(Image::from_rgba8(cover))));
            }
            let blurred = || if soft { None } else { original.as_deref().and_then(|raw| covers::blurred(raw, HERO.0, HERO.1)) };
            let Some(d) = found else {
                if let Some(hero) = blurred() {
                    set(Box::new(move |p| p.hero = Some(Image::from_rgba8(hero))));
                }
                return;
            };
            let mut jobs = Vec::new();
            match d.hero {
                Some(url) => jobs.push(Picture::Hero(url)),
                None => {
                    if let Some(hero) = blurred() {
                        set(Box::new(move |p| p.hero = Some(Image::from_rgba8(hero))));
                    }
                }
            }
            jobs.extend(d.shots.into_iter().enumerate().map(|(i, url)| Picture::Shot(i, url)));
            jobs.extend(d.trophies.into_iter().enumerate().map(|(i, t)| Picture::Trophy(i, t.icon)));
            let sized = |url: &str, size, fit| details::sized(&cache, &*catalog, url, size, fit);
            each(jobs, PICTURE_THREADS, |job| {
                // Left: the rest isn't asked.
                if !current(epoch) {
                    return;
                }
                match job {
                    Picture::Hero(url) => {
                        if let Some(hero) = sized(&url, HERO, Fit::Fill).or_else(blurred) {
                            set(Box::new(move |p| p.hero = Some(Image::from_rgba8(hero))));
                        }
                    }
                    Picture::Shot(i, url) => {
                        if let Some(shot) = sized(&url, SHOT, Fit::Fill) {
                            set(Box::new(move |p| p.add_shot(i, Image::from_rgba8(shot))));
                        }
                    }
                    Picture::Trophy(i, url) => {
                        if let Some(icon) = sized(&url, (TROPHY, TROPHY), Fit::Fill) {
                            set(Box::new(move |p| p.add_trophy(i, Image::from_rgba8(icon))));
                        }
                    }
                }
            });
        });
    }

    /// The focused game of the library: its page made ready once the focus
    /// stays on it a moment (passing over games asks for none).
    pub(crate) fn follow_prefetch(&mut self) {
        let focused = prefetch_key(self);
        let key = focused.as_ref().map(|(k, _)| k.clone());
        if key == self.prefetched {
            return;
        }
        self.prefetched = key;
        self.prefetch_timer.stop();
        let Some((key, name)) = focused else { return };
        self.prefetch_timer.start(slint::TimerMode::SingleShot, PREFETCH_AFTER, move || {
            let (key, name) = (key.clone(), name.clone());
            crate::with(move |s| {
                if prefetch_key(s).is_some_and(|(k, _)| k == key) {
                    let (cache, catalog) = (s.cache.clone(), s.catalog.clone());
                    background(move || {
                        if let Err(e) = warm(&cache, &*catalog, &name) {
                            log::info!("stream: {name}'s page: {e}");
                        }
                    });
                }
            });
        });
    }

    /// The pages of the library's games (`names`, in the order shown) made
    /// ready one by one, in the background; until the network fails, or
    /// it's stopped (a game played, the app left, another library).
    pub(crate) fn warm_library(&mut self, names: Vec<String>) {
        self.stop_warming();
        let stop = Arc::new(AtomicBool::new(false));
        self.warming = stop.clone();
        let (cache, catalog) = (self.cache.clone(), self.catalog.clone());
        background(move || {
            for name in names {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                match warm(&cache, &*catalog, &name) {
                    Ok(true) if !system::headless() => std::thread::sleep(WARM_GAP),
                    Ok(_) => {}
                    // The network, or a source refusing: next time.
                    Err(e) => {
                        log::info!("stream: the library's pages, at {name}: {e}");
                        return;
                    }
                }
            }
            details::trim(&cache, details::PICTURES_MAX);
        });
    }

    pub(crate) fn stop_warming(&self) {
        self.warming.store(true, Ordering::SeqCst);
    }

    /// The page's buttons: Play; Resume or Quit; or quitting the other game
    /// first.
    fn page_actions(&self) -> Vec<(Do, String)> {
        let Screen::GameMenu { games, game, .. } = &self.screen else { return Vec::new() };
        match self.playing() {
            0 => vec![(Do::Play, "Play".into())],
            running if running == game.id => vec![(Do::Resume, "Resume".into()), (Do::Quit, "Quit the game".into())],
            running => {
                let other = games.as_ref().ok().and_then(|g| g.iter().find(|g| g.id == running)).map_or("the other game", |g| g.name.as_str());
                vec![(Do::QuitThenPlay, format!("Quit {other}, then play"))]
            }
        }
    }

    /// The focus moves: between the buttons, down to the screenshots, or
    /// to the next one in the viewer.
    pub(crate) fn page_go(&mut self, action: Action) {
        let shots = self.page.shots.len();
        let step = |at: usize, n: usize| match action {
            Action::Left => at.saturating_sub(1),
            Action::Right => (at + 1).min(n.saturating_sub(1)),
            _ => at,
        };
        if let Some(at) = self.page.viewer {
            let next = step(at, shots);
            if next != at {
                self.page.shot = next;
                self.view(next);
            }
            return;
        }
        match (self.zone, action) {
            (Zone::Below, Action::Up) => self.zone = Zone::Main,
            (Zone::Below, _) => self.page.shot = step(self.page.shot, shots),
            (_, Action::Down) if shots > 0 => {
                self.zone = Zone::Below;
                self.page.shot = self.page.shot.min(shots - 1);
            }
            _ => self.focus = step(self.focus, self.page_actions().len()),
        }
    }

    /// Screenshot `at` (in `shots`) full screen, once it's come.
    fn view(&mut self, at: usize) {
        self.page.viewer = Some(at);
        let Some(&(i, _)) = self.page.shots.get(at) else { return };
        let Some(url) = self.page.details.as_ref().and_then(Option::as_ref).and_then(|d| d.full(i)) else { return };
        if self.page.full.contains_key(&i) {
            return;
        }
        // The two next to it stay: going back and forth is instant.
        self.page.full.retain(|k, _| k.abs_diff(i) <= 1);
        let (epoch, cache, catalog) = (self.epoch, self.cache.clone(), self.catalog.clone());
        background(move || {
            let Some(full) = details::sized(&cache, &*catalog, &url, FULL, Fit::Contain) else { return };
            later(move |s| {
                if s.epoch == epoch {
                    s.page.full.insert(i, Image::from_rgba8(full));
                }
            });
        });
    }

    /// Back on a page: the viewer closes, if open. `false`: it wasn't.
    pub(crate) fn page_back(&mut self) -> bool {
        self.page.viewer.take().is_some()
    }

    pub(crate) fn page_choose(&mut self) {
        if self.page.viewer.is_some() {
            return;
        }
        if self.zone == Zone::Below {
            self.view(self.page.shot);
            return;
        }
        let Screen::GameMenu { host, game, .. } = &self.screen else { return };
        let (host, game) = (host.clone(), game.clone());
        match self.page_actions().get(self.focus).map(|a| a.0) {
            Some(Do::Play | Do::Resume) => self.play(game),
            Some(Do::Quit) => self.quit_then(host, game.id, None),
            Some(Do::QuitThenPlay) => self.quit_then(host, game.id, Some(game)),
            None => {}
        }
    }

    pub(crate) fn sync_page(&self, ui: &StreamWindow) {
        let Screen::GameMenu { host, games, game } = &self.screen else { return };
        let pc = self.host(host).map_or("the PC", |h| h.name.as_str());
        let buttons: Vec<PageButton> = self
            .page_actions()
            .into_iter()
            .map(|(what, label)| PageButton {
                label: label.into(),
                play: matches!(what, Do::Play | Do::Resume),
                danger: matches!(what, Do::Quit | Do::QuitThenPlay),
            })
            .collect();
        ui.set_buttons(ModelRc::new(VecModel::from(buttons)));
        let on_shots = self.zone == Zone::Below;
        ui.set_focused_row(if on_shots { -1 } else { self.focus as i32 });
        ui.set_focused_shot(if on_shots { self.page.shot as i32 } else { -1 });
        let viewed = self.page.viewer.and_then(|at| self.page.shots.get(at)).map(|&(i, _)| i);
        let full = viewed.and_then(|i| self.page.full.get(&i));
        ui.set_viewer(self.page.viewer.is_some());
        ui.set_has_full(full.is_some());
        ui.set_full(full.cloned().unwrap_or_default());
        ui.set_viewer_count(self.page.viewer.map(|at| format!("{} of {}", at + 1, self.page.shots.len())).unwrap_or_default().into());
        let running = self.playing();
        let status = if running == game.id {
            format!("Running on {pc}")
        } else if running != 0 {
            let other = games.as_ref().ok().and_then(|g| g.iter().find(|g| g.id == running)).map_or("Another game", |g| g.name.as_str());
            format!("{other} is running on {pc}")
        } else {
            match self.library.last_played(host, game.id) {
                Some(at) => format!("Last played {}", ago(library::now().saturating_sub(at))),
                None => "Not played on this TV yet".into(),
            }
        };
        ui.set_status(status.into());
        let found = self.page.details.as_ref();
        let d = found.and_then(Option::as_ref);
        ui.set_page_busy(found.is_none());
        ui.set_about(
            match d {
                Some(d) if !d.description.is_empty() => d.description.clone(),
                _ if self.page.failed => UNREACHABLE.into(),
                _ => NOTHING.into(),
            }
            .into(),
        );
        let genres = d.map(|d| d.genres.iter().take(3).cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
        ui.set_page_info(if genres.is_empty() { format!("On {pc}") } else { genres }.into());
        ui.set_achievements(d.filter(|d| d.achievements > 0).map(|d| d.achievements.to_string()).unwrap_or_default().into());
        let facts: Vec<Fact> = d
            .map(|d| [("Developer", &d.developer), ("Publisher", &d.publisher), ("Released", &d.released)])
            .into_iter()
            .flatten()
            .filter(|(_, v)| !v.is_empty())
            .map(|(label, value)| Fact { label: label.into(), value: value.clone().into() })
            .chain(std::iter::once(Fact { label: "PC".into(), value: pc.into() }))
            .collect();
        ui.set_facts(ModelRc::new(VecModel::from(facts)));
        ui.set_source(d.map(|d| d.source.clone()).unwrap_or_default().into());
        ui.set_has_soft(self.page.soft.is_some());
        ui.set_soft(self.page.soft.clone().unwrap_or_default());
        ui.set_has_hero(self.page.hero.is_some());
        ui.set_hero(self.page.hero.clone().unwrap_or_default());
        ui.set_has_cover(self.page.cover.is_some());
        ui.set_cover(self.page.cover.clone().unwrap_or_default());
        ui.set_trophies(ModelRc::new(VecModel::from(self.page.trophies.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>())));
        ui.set_shots(ModelRc::new(VecModel::from(self.page.shots.iter().map(|(_, s)| s.clone()).collect::<Vec<_>>())));
    }

    /// The library's backdrop, for the focused game: made once its cover
    /// is there.
    pub(crate) fn follow_backdrop(&mut self) {
        let Screen::Games { host, .. } = &self.screen else { return };
        let Some(game) = self.shown().get(self.focus).map(|g| g.id) else { return };
        let key = (host.clone(), game);
        if self.backdrops.contains_key(&key) || !self.covers.contains_key(&game) || !self.backdrop_asked.insert(key.clone()) {
            return;
        }
        let cache = self.cache.clone();
        background(move || {
            let backdrop = covers::original(&cache, &key.0, key.1).and_then(|raw| covers::blurred(&raw, BACKDROP.0, BACKDROP.1));
            later(move |s| {
                let Some(backdrop) = backdrop else { return };
                // Those of the games focused before go, but the one on screen.
                if s.backdrops.len() >= BACKDROPS {
                    let current = s.backdrop_key();
                    s.backdrops.retain(|k, _| Some(k) == current.as_ref());
                    s.backdrop_asked.retain(|k| Some(k) == current.as_ref());
                }
                s.backdrops.insert(key, Image::from_rgba8(backdrop));
            });
        });
    }

    /// The focused game of the library, by PC: its backdrop's key.
    pub(crate) fn backdrop_key(&self) -> Option<(String, u32)> {
        let Screen::Games { host, .. } = &self.screen else { return None };
        self.shown().get(self.focus).map(|g| (host.clone(), g.id))
    }
}

/// How long ago, said simply.
fn ago(seconds: u64) -> String {
    const DAY: u64 = 24 * 3600;
    match seconds / DAY {
        0 => "today".into(),
        1 => "yesterday".into(),
        n @ 2..=13 => format!("{n} days ago"),
        n @ 14..=59 => format!("{} weeks ago", n / 7),
        n @ 60..=729 => format!("{} months ago", n / 30),
        n => format!("{} years ago", n / 365),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_long_ago() {
        assert_eq!(ago(3600), "today");
        assert_eq!(ago(30 * 3600), "yesterday");
        assert_eq!(ago(5 * 86400), "5 days ago");
        assert_eq!(ago(20 * 86400), "2 weeks ago");
        assert_eq!(ago(100 * 86400), "3 months ago");
        assert_eq!(ago(800 * 86400), "2 years ago");
    }
}
