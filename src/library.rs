//! A PC's games as a library: searched, sorted, and when each was last
//! played here, kept in `/data/library.json` with the sort chosen.

use crate::backend::Game;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

const FILE: &str = "library.json";

/// How the games are ordered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Sort {
    /// The one running on the PC first, then the last played, then the
    /// others as the PC lists them.
    #[default]
    Recent,
    /// By name.
    Name,
    /// As the PC lists them (Sunshine's Applications).
    Pc,
}

impl Sort {
    pub fn label(self) -> &'static str {
        match self {
            Sort::Recent => "Recently played",
            Sort::Name => "A to Z",
            Sort::Pc => "As on the PC",
        }
    }

    /// The one after, as OK on the sort button goes round them.
    pub fn next(self) -> Sort {
        match self {
            Sort::Recent => Sort::Name,
            Sort::Name => Sort::Pc,
            Sort::Pc => Sort::Recent,
        }
    }
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub sort: Sort,
    /// When each game was last played, by PC (its id) then game: seconds
    /// since 1970.
    played: BTreeMap<String, BTreeMap<u32, u64>>,
}

impl Library {
    pub fn load(dir: &Path) -> Library {
        match std::fs::read(dir.join(FILE)) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|e| {
                log::warn!("stream: {FILE}: {e}");
                Library::default()
            }),
            Err(_) => Library::default(),
        }
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        crate::store::write_json(dir, FILE, self)
    }

    pub fn played(&mut self, host: &str, game: u32, at: u64) {
        self.played.entry(host.to_string()).or_default().insert(game, at);
    }

    /// When `game` was last played on `host`.
    pub fn last_played(&self, host: &str, game: u32) -> Option<u64> {
        self.played.get(host)?.get(&game).copied()
    }

    /// A PC forgotten: what was played from it goes too.
    pub fn forget(&mut self, host: &str) {
        self.played.remove(host);
    }

    /// The games to show: those matching `query` (every word of it, in any
    /// case, anywhere in the name), in the order chosen. `running`: the game
    /// the PC runs now, 0 if none.
    pub fn shown(&self, host: &str, games: &[Game], query: &str, running: u32) -> Vec<Game> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut shown: Vec<Game> = games
            .iter()
            .filter(|g| {
                let name = g.name.to_lowercase();
                words.iter().all(|w| name.contains(w.as_str()))
            })
            .cloned()
            .collect();
        match self.sort {
            Sort::Pc => {}
            Sort::Name => shown.sort_by_cached_key(|g| g.name.to_lowercase()),
            Sort::Recent => {
                let played = self.played.get(host);
                let when = |g: &Game| if g.id == running { u64::MAX } else { played.and_then(|p| p.get(&g.id)).copied().unwrap_or(0) };
                // Stable: those never played stay in the PC's order.
                shown.sort_by_key(|g| std::cmp::Reverse(when(g)));
            }
        }
        shown
    }
}

/// Now, in seconds since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn games() -> Vec<Game> {
        ["Desktop", "Hades II", "Celeste", "Hollow Knight: Silksong", "balatro"]
            .iter()
            .enumerate()
            .map(|(i, n)| Game { id: i as u32 + 1, name: (*n).into() })
            .collect()
    }

    fn names(games: &[Game]) -> Vec<&str> {
        games.iter().map(|g| g.name.as_str()).collect()
    }

    #[test]
    fn every_word_of_the_search_is_in_the_name() {
        let l = Library { sort: Sort::Pc, ..Default::default() };
        assert_eq!(names(&l.shown("pc", &games(), "  ", 0)), ["Desktop", "Hades II", "Celeste", "Hollow Knight: Silksong", "balatro"]);
        assert_eq!(names(&l.shown("pc", &games(), "h", 0)), ["Hades II", "Hollow Knight: Silksong"]);
        assert_eq!(names(&l.shown("pc", &games(), "SILK knight", 0)), ["Hollow Knight: Silksong"]);
        assert!(l.shown("pc", &games(), "zelda", 0).is_empty());
    }

    #[test]
    fn sorted_by_name_in_any_case() {
        let l = Library { sort: Sort::Name, ..Default::default() };
        assert_eq!(names(&l.shown("pc", &games(), "", 0)), ["balatro", "Celeste", "Desktop", "Hades II", "Hollow Knight: Silksong"]);
    }

    #[test]
    fn the_last_played_come_first_on_their_pc() {
        let mut l = Library::default();
        l.played("pc", 3, 100);
        l.played("pc", 5, 200);
        l.played("other", 2, 300);
        assert_eq!(names(&l.shown("pc", &games(), "", 0)), ["balatro", "Celeste", "Desktop", "Hades II", "Hollow Knight: Silksong"]);
        l.played("pc", 3, 400);
        assert_eq!(names(&l.shown("pc", &games(), "", 0)), ["Celeste", "balatro", "Desktop", "Hades II", "Hollow Knight: Silksong"]);
        // The game the PC runs is the one played now.
        assert_eq!(names(&l.shown("pc", &games(), "", 4)), ["Hollow Knight: Silksong", "Celeste", "balatro", "Desktop", "Hades II"]);
        l.forget("pc");
        assert_eq!(names(&l.shown("pc", &games(), "", 0)), names(&games()));
    }

    #[test]
    fn the_sort_goes_round_and_is_kept() {
        assert_eq!(Sort::Recent.next().next().next(), Sort::Recent);
        let dir = std::env::temp_dir().join(format!("matte-stream-library-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Library::load(&dir), Library::default());
        let mut l = Library { sort: Sort::Name, ..Default::default() };
        l.played("pc", 3, 100);
        l.save(&dir).unwrap();
        assert_eq!(Library::load(&dir), l);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
