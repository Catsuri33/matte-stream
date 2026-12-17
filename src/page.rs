//! A game's page (OK on a game of the library), as in a game library: its
//! pictures, Play (or Resume and Quit, or quitting the game the PC runs
//! first), and its details, looked for by name (`details`). Down from the
//! buttons, its screenshots; OK on one shows it full screen (the viewer:
//! Left and Right go through them, Back closes it). Also the library's
//! backdrop: the focused game's cover, blurred.
//!
//! Every picture is made the size it's shown, off the UI thread: the
//! software renderer would scale it at every frame, blocky.

use crate::backend::Game;
use crate::details::{self, Details};
use crate::system::Action;
use crate::{background, covers, later, library, work, Fact, Games, PageButton, Screen, Stream, StreamWindow, Zone};
use slint::{Image, ModelRc, VecModel};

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

/// What a page has, as it comes.
#[derive(Default)]
pub(crate) struct Page {
    /// `None` while asked; `Some(None)`: nothing found.
    details: Option<Option<Details>>,
    hero: Option<Image>,
    cover: Option<Image>,
    trophies: Vec<Image>,
    /// The screenshots, small, each with its place in the details' list.
    shots: Vec<(usize, Image)>,
    /// The screenshot focused (in `shots`), and the one shown full screen.
    shot: usize,
    viewer: Option<usize>,
    /// Screenshots full size, by their place in the details' list.
    full: std::collections::HashMap<usize, Image>,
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

impl Stream {
    /// The page of `game`; its details and pictures come after.
    pub(crate) fn open_page(&mut self, host: String, games: Games, game: Game) {
        self.show(Screen::GameMenu { host: host.clone(), games, game: game.clone() }, 0);
        self.page = Page::default();
        let epoch = self.epoch;
        let (cache, catalog) = (self.cache.clone(), self.catalog.clone());
        let name = game.name.clone();
        work(
            move || {
                let now = library::now();
                details::sunshine(&name).map(Some).or_else(|| details::kept(&cache, &name, now)).unwrap_or_else(|| {
                    let found = catalog.details(&name);
                    details::keep(&cache, &name, now, &found);
                    found
                })
            },
            move |s, found| {
                if s.epoch == epoch {
                    s.page.details = Some(found.clone());
                    s.page_pictures(&host, game.id, found);
                }
            },
        );
    }

    /// The page's pictures, each as it comes: the cover, the hero (else the
    /// cover blurred), the achievements', the screenshots.
    fn page_pictures(&self, host: &str, game: u32, found: Option<Details>) {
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
            let picture = |url: &str| details::picture(&cache, &*catalog, url);
            let hero = found
                .as_ref()
                .and_then(|d| d.hero.as_deref())
                .and_then(picture)
                .and_then(|raw| covers::fitted(&raw, HERO.0, HERO.1))
                .or_else(|| original.as_deref().and_then(|raw| covers::blurred(raw, HERO.0, HERO.1)));
            if let Some(hero) = hero {
                set(Box::new(move |p| p.hero = Some(Image::from_rgba8(hero))));
            }
            let Some(d) = found else { return };
            for t in &d.trophies {
                if let Some(icon) = picture(&t.icon).and_then(|raw| covers::fitted(&raw, TROPHY, TROPHY)) {
                    set(Box::new(move |p| p.trophies.push(Image::from_rgba8(icon))));
                }
            }
            for (i, url) in d.shots.iter().enumerate() {
                if let Some(shot) = picture(url).and_then(|raw| covers::fitted(&raw, SHOT.0, SHOT.1)) {
                    set(Box::new(move |p| p.shots.push((i, Image::from_rgba8(shot)))));
                }
            }
        });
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
            let Some(full) = details::picture(&cache, &*catalog, &url).and_then(|raw| covers::contained(&raw, FULL.0, FULL.1)) else { return };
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
                _ => "Nothing found about it on the Steam Store, GOG or Wikipedia.".into(),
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
        ui.set_has_hero(self.page.hero.is_some());
        ui.set_hero(self.page.hero.clone().unwrap_or_default());
        ui.set_has_cover(self.page.cover.is_some());
        ui.set_cover(self.page.cover.clone().unwrap_or_default());
        ui.set_trophies(ModelRc::new(VecModel::from(self.page.trophies.clone())));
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
