//! A game's details for its page (what it is, who made it, its
//! achievements, its pictures), found by its name: Sunshine gives nothing
//! more. Asked of public sources that need no account, in turn: the Steam
//! Store, GOG, then Wikipedia (apps, games of other stores); Sunshine's
//! own applications are known here. Kept in `/cache/details`, with their
//! pictures made the size they're shown (`sized`); those go first, the
//! least recently seen, past `PICTURES_MAX`.

use crate::covers::{self, Cover};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::SystemTime;

/// A found entry is asked again after this long; nothing found, sooner.
const KEEP_FOUND: u64 = 30 * 24 * 3600;
const KEEP_NOTHING: u64 = 3 * 24 * 3600;
/// Achievements shown, screenshots shown.
pub const TROPHIES: usize = 8;
pub const SHOTS: usize = 3;
/// The pictures kept, at most (`/cache` holds the covers too; Matte gives
/// an app 1 GiB).
pub const PICTURES_MAX: u64 = 256 << 20;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Details {
    /// Where it comes from: "the Steam Store", "GOG", "Wikipedia".
    pub source: String,
    pub description: String,
    pub developer: String,
    pub publisher: String,
    pub released: String,
    pub genres: Vec<String>,
    /// How many achievements the game has (0: none, or not known).
    pub achievements: u32,
    /// Some of them: their names and icons' URLs.
    pub trophies: Vec<Trophy>,
    /// A wide picture for the top of the page.
    pub hero: Option<String>,
    /// Screenshots' URLs, small ones.
    pub shots: Vec<String>,
    /// The same screenshots, full size (for the viewer); kept before
    /// there was one, a page has none: `full` makes them.
    pub full: Vec<String>,
}

impl Details {
    /// The full-size picture of screenshot `i`: as found, else from the
    /// small one's URL (Steam's say their size: `.600x338.`).
    pub fn full(&self, i: usize) -> Option<String> {
        self.full.get(i).cloned().or_else(|| self.shots.get(i).map(|s| s.replace(".600x338.", ".1920x1080.")))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Trophy {
    pub name: String,
    pub icon: String,
}

/// Where the details come from: the web, or the demo's made-up ones.
pub trait Catalog: Send + Sync {
    /// `Ok(None)`: no source knows it. `Err`: some couldn't be asked (the
    /// network, or a source that refused), and none of the others knew it:
    /// worth asking again, never kept.
    fn details(&self, name: &str) -> Result<Option<Details>, String>;
    /// A picture's bytes (JPEG or PNG). `Ok(None)`: there is none there (a
    /// Steam game without a wide picture). `Err`: it couldn't be asked.
    fn picture(&self, url: &str) -> Result<Option<Vec<u8>>, String>;
}

/// The public sources, over HTTPS.
pub struct Web;

impl Catalog for Web {
    fn details(&self, name: &str) -> Result<Option<Details>, String> {
        look_up(name, &|url| crate::moonlight::http::fetch(url).map_err(|e| e.to_string()))
    }

    fn picture(&self, url: &str) -> Result<Option<Vec<u8>>, String> {
        use crate::backend::Error;
        match crate::moonlight::http::fetch(url) {
            Ok(raw) => Ok(Some(raw)),
            Err(Error::Refused(403 | 404 | 410, _)) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}

type Get<'a> = &'a dyn Fn(&str) -> Result<Vec<u8>, String>;

/// The details of `name`, from the first source that knows it (see
/// [`Catalog::details`]).
pub fn look_up(name: &str, get: Get) -> Result<Option<Details>, String> {
    let failed = std::cell::RefCell::new(None);
    let json = |url: &str| -> Option<Value> {
        let raw = get(url)
            .map_err(|e| {
                log::info!("stream: details of {name}: {e}");
                *failed.borrow_mut() = Some(e);
            })
            .ok()?;
        serde_json::from_slice(&raw).ok()
    };
    let found = steam(name, &json).or_else(|| gog(name, &json)).or_else(|| wikipedia(name, &json));
    match (found, failed.into_inner()) {
        (None, Some(e)) => Err(e),
        (found, _) => Ok(found),
    }
}

/// Sunshine's own applications, there on every PC: nothing to ask.
pub fn sunshine(name: &str) -> Option<Details> {
    let description = match norm(name).as_str() {
        "desktop" => "The PC's whole desktop, as it is: play anything on it, with the keyboard and mouse too.",
        "steam big picture" => "Steam made for the TV: your whole Steam library, the store and your friends, with a controller.",
        _ => return None,
    };
    Some(Details { source: "Sunshine".into(), description: description.into(), ..Default::default() })
}

fn steam(name: &str, json: &dyn Fn(&str) -> Option<Value>) -> Option<Details> {
    let found = json(&format!("https://store.steampowered.com/api/storesearch/?term={}&l=english&cc=US", encode(name)))?;
    let items = found["items"].as_array()?;
    let titles: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap_or_default()).collect();
    let id = items.get(best(name, &titles)?)?["id"].as_u64()?;
    let app = json(&format!("https://store.steampowered.com/api/appdetails?appids={id}&l=english"))?;
    steam_details(id, &app[id.to_string()]["data"])
}

fn steam_details(id: u64, d: &Value) -> Option<Details> {
    if d["type"].as_str() == Some("dlc") {
        return None;
    }
    let first = |v: &Value| v.as_array().and_then(|a| a.first()).and_then(Value::as_str).unwrap_or_default().to_string();
    let list = |v: &Value, key: &str| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|x| x[key].as_str().map(str::to_string)).collect() };
    let trophies = d["achievements"]["highlighted"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| Some(Trophy { name: t["name"].as_str()?.to_string(), icon: t["path"].as_str()?.to_string() }))
        .take(TROPHIES)
        .collect();
    Some(Details {
        source: "the Steam Store".into(),
        description: text(d["short_description"].as_str().unwrap_or_default()),
        developer: first(&d["developers"]),
        publisher: first(&d["publishers"]),
        released: d["release_date"]["date"].as_str().unwrap_or_default().to_string(),
        genres: list(&d["genres"], "description"),
        achievements: d["achievements"]["total"].as_u64().unwrap_or(0) as u32,
        trophies,
        hero: Some(format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}/library_hero.jpg")),
        shots: list(&d["screenshots"], "path_thumbnail").into_iter().take(SHOTS).collect(),
        full: list(&d["screenshots"], "path_full").into_iter().take(SHOTS).collect(),
    })
}

fn gog(name: &str, json: &dyn Fn(&str) -> Option<Value>) -> Option<Details> {
    let found = json(&format!("https://catalog.gog.com/v1/catalog?limit=5&query=like:{}&locale=en-US", encode(name)))?;
    let products = found["products"].as_array()?;
    let titles: Vec<&str> = products.iter().map(|p| p["title"].as_str().unwrap_or_default()).collect();
    let p = products.get(best(name, &titles)?)?;
    let id = p["id"].as_str()?;
    let product = json(&format!("https://api.gog.com/products/{id}?expand=description")).unwrap_or(Value::Null);
    Some(gog_details(p, &product))
}

fn gog_details(p: &Value, product: &Value) -> Details {
    let first = |v: &Value| v.as_array().and_then(|a| a.first()).and_then(Value::as_str).unwrap_or_default().to_string();
    let lead = product["description"]["lead"].as_str().unwrap_or_default();
    Details {
        source: "GOG".into(),
        description: text(lead),
        developer: first(&p["developers"]),
        publisher: first(&p["publishers"]),
        // "2019.10.15": the year, as the others say it.
        released: p["releaseDate"].as_str().unwrap_or_default().split('.').next().unwrap_or_default().to_string(),
        genres: p["genres"].as_array().into_iter().flatten().filter_map(|g| g["name"].as_str().map(str::to_string)).collect(),
        hero: product["images"]["background"].as_str().or_else(|| p["coverHorizontal"].as_str()).map(str::to_string),
        ..Default::default()
    }
}

fn wikipedia(name: &str, json: &dyn Fn(&str) -> Option<Value>) -> Option<Details> {
    let found = json(&format!(
        "https://en.wikipedia.org/w/api.php?action=query&format=json&prop=extracts%7Cpageimages&exintro=1&explaintext=1&exsentences=4&piprop=original&generator=search&gsrlimit=5&gsrsearch={}",
        encode(name)
    ))?;
    wikipedia_details(name, &found)
}

fn wikipedia_details(name: &str, found: &Value) -> Option<Details> {
    let mut pages: Vec<&Value> = found["query"]["pages"].as_object()?.values().collect();
    pages.sort_by_key(|p| p["index"].as_u64().unwrap_or(u64::MAX));
    // Its title, but for what tells it apart: "Celeste (video game)".
    let page = pages.into_iter().find(|p| {
        let title = p["title"].as_str().unwrap_or_default();
        norm(title.split(" (").next().unwrap_or(title)) == norm(name)
    })?;
    let picture = &page["original"];
    let wide = picture["width"].as_u64().unwrap_or(0) > picture["height"].as_u64().unwrap_or(u64::MAX);
    Some(Details {
        source: "Wikipedia".into(),
        description: text(page["extract"].as_str().unwrap_or_default()),
        hero: wide.then(|| picture["source"].as_str().map(str::to_string)).flatten(),
        ..Default::default()
    })
}

/// Words that say an entry is an edition of a game, not another game.
const EDITIONS: [&str; 10] = ["edition", "cut", "remastered", "remaster", "definitive", "goty", "deluxe", "complete", "enhanced", "anniversary"];

/// The entry of `titles` that is `name`: the same words, or the same words
/// then an edition's ("Disco Elysium - The Final Cut"; but "Hades II" isn't
/// "Hades").
fn best(name: &str, titles: &[&str]) -> Option<usize> {
    let wanted = norm(name);
    if wanted.is_empty() {
        return None;
    }
    let edition = |t: &&str| {
        let t = norm(t);
        t.strip_prefix(&format!("{wanted} ")).is_some_and(|rest| rest.split(' ').any(|w| EDITIONS.contains(&w)))
    };
    titles.iter().position(|t| norm(t) == wanted).or_else(|| titles.iter().position(edition))
}

/// A name to compare: lower case, its words only.
pub fn norm(s: &str) -> String {
    let words: String = s.chars().map(|c| if c.is_alphanumeric() { c.to_lowercase().next().unwrap_or(c) } else { ' ' }).collect();
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// HTML as plain text: tags out, entities read, the first paragraph or so.
fn text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    // A page has room for some 600 characters: cut after a sentence.
    if out.chars().count() <= 600 {
        return out;
    }
    let cut: String = out.chars().take(600).collect();
    match cut.rfind(". ") {
        Some(i) => cut[..=i].to_string(),
        None => format!("{}…", cut.trim_end()),
    }
}

/// What was found, and when it was asked.
#[derive(Serialize, Deserialize)]
struct Kept {
    at: u64,
    details: Option<Details>,
}

fn file(cache: &Path, name: &str) -> PathBuf {
    cache.join("details").join(format!("{}.json", norm(name).replace(' ', "-")))
}

/// The details kept, if they're fresh: `Some(None)` is "nothing found".
pub fn kept(cache: &Path, name: &str, now: u64) -> Option<Option<Details>> {
    let k: Kept = serde_json::from_slice(&std::fs::read(file(cache, name)).ok()?).ok()?;
    let age = now.saturating_sub(k.at);
    (age < if k.details.is_some() { KEEP_FOUND } else { KEEP_NOTHING }).then_some(k.details)
}

pub fn keep(cache: &Path, name: &str, now: u64, details: &Option<Details>) {
    let path = file(cache, name);
    if let (Some(dir), Ok(raw)) = (path.parent(), serde_json::to_vec(&Kept { at: now, details: details.clone() })) {
        let _ = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, raw));
    }
}

/// The details of `name`: Sunshine's own, kept ones if fresh, else the
/// catalog's (kept, unless it couldn't be asked). One look-up at a time
/// for a name: a page opened while the library asks for it waits for that
/// answer rather than asking again.
pub fn find(cache: &Path, catalog: &dyn Catalog, name: &str, now: u64) -> Result<Option<Details>, String> {
    if let Some(d) = sunshine(name) {
        return Ok(Some(d));
    }
    let _turn = Turn::take(format!("details:{}", norm(name)));
    if let Some(k) = kept(cache, name, now) {
        return Ok(k);
    }
    let found = catalog.details(name)?;
    keep(cache, name, now, &found);
    Ok(found)
}

/// Whether the details of `name` are there, fresh: nothing to ask.
pub fn known(cache: &Path, name: &str, now: u64) -> bool {
    sunshine(name).is_some() || kept(cache, name, now).is_some()
}

/// How a picture is made the size it's shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Cut to fill it exactly.
    Fill,
    /// Whole, inside it.
    Contain,
}

fn pictures(cache: &Path) -> PathBuf {
    cache.join("details").join("pictures")
}

fn sized_path(cache: &Path, url: &str, (w, h): (u32, u32), fit: Fit) -> PathBuf {
    let hash = url.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let fit = if fit == Fit::Fill { "" } else { "c" };
    pictures(cache).join(format!("{hash:016x}-{w}x{h}{fit}"))
}

/// Pictures the stores don't have, as they said since the app started:
/// not asked again (the next time it starts, they may have them).
static MISSING: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn missing(url: &str) -> bool {
    MISSING.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|u| u == url)
}

/// Whether there's nothing to ask for the picture at `url` at that size:
/// it's kept, or there is none.
pub fn settled(cache: &Path, url: &str, size: (u32, u32), fit: Fit) -> bool {
    missing(url) || sized_path(cache, url, size, fit).exists()
}

/// The picture at `url`, made `size` (as `fit` says): kept at that size,
/// so it's only read next time, not made again (a store's wide picture is
/// 3840 pixels wide: long to read and scale on a TV). Asked once at a time.
pub fn sized(cache: &Path, catalog: &dyn Catalog, url: &str, size: (u32, u32), fit: Fit) -> Option<Cover> {
    let path = sized_path(cache, url, size, fit);
    let _turn = Turn::take(path.to_string_lossy().into_owned());
    if let Ok(raw) = std::fs::read(&path) {
        if let Ok(picture) = image::load_from_memory(&raw) {
            // Seen now: the last to go.
            let _ = std::fs::File::options().write(true).open(&path).and_then(|f| f.set_modified(SystemTime::now()));
            let rgba = picture.into_rgba8();
            let (w, h) = rgba.dimensions();
            return Some(Cover::clone_from_slice(rgba.as_raw(), w, h));
        }
        let _ = std::fs::remove_file(&path);
    }
    if missing(url) {
        return None;
    }
    let raw = match catalog.picture(url) {
        Ok(Some(raw)) => raw,
        Ok(None) => {
            MISSING.lock().unwrap_or_else(|e| e.into_inner()).push(url.to_string());
            return None;
        }
        Err(e) => {
            log::info!("stream: {url}: {e}");
            return None;
        }
    };
    let made = match fit {
        Fit::Fill => covers::fitted(&raw, size.0, size.1),
        Fit::Contain => covers::contained(&raw, size.0, size.1),
    }?;
    if let Some(file) = to_file(&made) {
        let _ = std::fs::create_dir_all(pictures(cache)).and_then(|_| std::fs::write(&path, file));
    }
    Some(made)
}

/// A picture to keep: JPEG (the stores' own are), PNG if it has
/// transparency.
fn to_file(picture: &Cover) -> Option<Vec<u8>> {
    let rgba = image::RgbaImage::from_raw(picture.width(), picture.height(), picture.as_bytes().to_vec())?;
    let mut out = std::io::Cursor::new(Vec::new());
    if rgba.pixels().all(|p| p.0[3] == 255) {
        let rgb = image::DynamicImage::ImageRgba8(rgba).into_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90).encode_image(&rgb).ok()?;
    } else {
        rgba.write_to(&mut out, image::ImageFormat::Png).ok()?;
    }
    Some(out.into_inner())
}

/// The pictures kept, down to `max` bytes: the least recently seen go
/// first. Pictures kept as they came (before they were kept at their
/// size) go too: nothing reads them any more.
pub fn trim(cache: &Path, max: u64) {
    let Ok(dir) = std::fs::read_dir(pictures(cache)) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in dir.flatten() {
        let path = entry.path();
        if !entry.file_name().to_string_lossy().contains('-') {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            files.push((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len(), path));
        }
    }
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.0);
    for (_, len, path) in files {
        if total <= max {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// The keys being worked on (a game's details, a picture), and a wake-up
/// when one is done.
static WORKING: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static DONE: Condvar = Condvar::new();

/// A key's turn: one thread at a time has it (the library warming its
/// pages, a page opened, its pictures). Given back when dropped.
struct Turn(String);

impl Turn {
    fn take(key: String) -> Turn {
        let mut working = WORKING.lock().unwrap_or_else(|e| e.into_inner());
        while working.get_or_insert_with(HashSet::new).contains(&key) {
            working = DONE.wait(working).unwrap_or_else(|e| e.into_inner());
        }
        working.get_or_insert_with(HashSet::new).insert(key.clone());
        Turn(key)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut working = WORKING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(w) = working.as_mut() {
            w.remove(&self.0);
        }
        DONE.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_match_in_any_case_and_with_an_edition() {
        assert_eq!(norm("Hollow Knight: Silksong™"), "hollow knight silksong");
        let titles = ["DREDGE - The Iron Rig", "DREDGE", "Dredge Wars"];
        assert_eq!(best("Dredge", &titles), Some(1));
        assert_eq!(best("Disco Elysium", &["Disco Elysium - The Final Cut"]), Some(0));
        assert_eq!(best("Hades", &["Hades II"]), None);
        assert_eq!(best("", &["Hades II"]), None);
        assert_eq!(encode("Hades II: été"), "Hades%20II%3A%20%C3%A9t%C3%A9");
    }

    #[test]
    fn html_becomes_text() {
        assert_eq!(text("A <b>sinister</b> &quot;fishing&quot; game &amp; more.<br>"), "A sinister \"fishing\" game & more.");
        let long = "One sentence here. ".repeat(50);
        let t = text(&long);
        assert!(t.len() <= 600 && t.ends_with('.'), "{t}");
    }

    #[test]
    fn a_steam_apps_details() {
        let d = steam_details(
            1562430,
            &json!({
                "type": "game",
                "short_description": "DREDGE is a single-player fishing adventure &amp; more.",
                "developers": ["Black Salt Games"], "publishers": ["Team17"],
                "release_date": {"date": "30 Mar, 2023"},
                "genres": [{"description": "Adventure"}, {"description": "RPG"}],
                "achievements": {"total": 60, "highlighted": [{"name": "Lifted From the Deep", "path": "https://x/1.jpg"}]},
                "screenshots": [{"path_thumbnail": "https://x/s1.jpg", "path_full": "https://x/f1.jpg"}, {"path_thumbnail": "https://x/s2.jpg"}, {"path_thumbnail": "https://x/s3.jpg"}, {"path_thumbnail": "https://x/s4.jpg"}]
            }),
        )
        .unwrap();
        assert_eq!(d.description, "DREDGE is a single-player fishing adventure & more.");
        assert_eq!((d.developer.as_str(), d.publisher.as_str(), d.released.as_str()), ("Black Salt Games", "Team17", "30 Mar, 2023"));
        assert_eq!(d.genres, ["Adventure", "RPG"]);
        assert_eq!((d.achievements, d.trophies[0].name.as_str()), (60, "Lifted From the Deep"));
        assert_eq!(d.shots.len(), SHOTS);
        assert_eq!(d.full(0).as_deref(), Some("https://x/f1.jpg"));
        // Kept before full sizes were: made from the small one's URL.
        let old = Details { shots: vec!["https://x/ss_1.600x338.jpg".into()], ..Default::default() };
        assert_eq!(old.full(0).as_deref(), Some("https://x/ss_1.1920x1080.jpg"));
        assert_eq!(old.full(1), None);
        assert!(d.hero.unwrap().ends_with("/1562430/library_hero.jpg"));
        assert!(steam_details(1, &json!({"type": "dlc"})).is_none());
    }

    #[test]
    fn a_gog_games_details() {
        let p = json!({"id": "1771589310", "title": "Disco Elysium - The Final Cut", "developers": ["ZA/UM"], "publishers": ["ZA/UM"], "releaseDate": "2019.10.15", "genres": [{"name": "Role-playing"}], "coverHorizontal": "https://x/h.png"});
        let product =
            json!({"description": {"lead": "You’re a detective.<br>\n<p><img src=\"x\"></p>"}, "images": {"background": "//images-2.gog-statics.com/bg.jpg"}});
        let d = gog_details(&p, &product);
        assert_eq!((d.description.as_str(), d.released.as_str()), ("You’re a detective.", "2019"));
        assert_eq!(d.genres, ["Role-playing"]);
        assert_eq!(d.hero.as_deref(), Some("//images-2.gog-statics.com/bg.jpg"));
    }

    #[test]
    fn a_wikipedia_page_by_its_title() {
        let found = json!({"query": {"pages": {
            "2": {"index": 2, "title": "Celeste 64: Fragments of the Mountain", "extract": "No."},
            "1": {"index": 1, "title": "Celeste (video game)", "extract": "Celeste is a 2018 platform video game. ", "original": {"source": "https://x/box.png", "width": 2600, "height": 4168}}
        }}});
        let d = wikipedia_details("Celeste", &found).unwrap();
        assert_eq!(d.description, "Celeste is a 2018 platform video game.");
        assert_eq!(d.hero, None, "box art is tall: no hero");
        assert!(wikipedia_details("Zelda", &found).is_none());
    }

    #[test]
    fn sunshines_own_and_the_order_of_the_sources() {
        assert_eq!(sunshine("DESKTOP").unwrap().source, "Sunshine");
        assert!(sunshine("Hades II").is_none());
        // Steam doesn't know it; GOG does.
        let get = |url: &str| -> Result<Vec<u8>, String> {
            let body = if url.contains("storesearch") {
                json!({"items": []})
            } else if url.contains("catalog.gog.com") {
                json!({"products": [{"id": "7", "title": "Some Game", "developers": ["Them"]}]})
            } else if url.contains("api.gog.com") {
                json!({"description": {"lead": "From GOG."}})
            } else {
                return Err(format!("not asked: {url}"));
            };
            Ok(body.to_string().into_bytes())
        };
        let d = look_up("Some game", &get).unwrap().unwrap();
        assert_eq!((d.source.as_str(), d.description.as_str(), d.developer.as_str()), ("GOG", "From GOG.", "Them"));
    }

    /// Asks the real sources: `cargo test -- --ignored the_real_sources`.
    #[test]
    #[ignore = "asks the Steam Store, GOG and Wikipedia"]
    fn the_real_sources() {
        for (name, source) in [("DREDGE", "the Steam Store"), ("Fortnite", "Wikipedia"), ("Celeste", "the Steam Store"), ("Kodi", "Wikipedia")] {
            let d = Web.details(name).unwrap().unwrap_or_else(|| panic!("{name}: nothing"));
            eprintln!("{name}: {} · {} · {} · {:?} · {} achievements · hero {:?}", d.source, d.developer, d.released, d.genres, d.achievements, d.hero);
            eprintln!("  {}", d.description);
            assert_eq!(d.source, source, "{name}");
            assert!(!d.description.is_empty(), "{name}");
        }
        let hero = Web.details("DREDGE").unwrap().and_then(|d| d.hero).unwrap();
        assert!(Web.picture(&hero).unwrap().is_some_and(|raw| crate::covers::fitted(&raw, 1920, 680).is_some()));
    }

    #[test]
    fn kept_until_stale() {
        let dir = std::env::temp_dir().join(format!("matte-stream-details-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept(&dir, "Hades II", 0), None);
        keep(&dir, "Hades II", 100, &Some(Details { source: "GOG".into(), ..Default::default() }));
        assert_eq!(kept(&dir, "hades ii", 200).unwrap().unwrap().source, "GOG");
        assert_eq!(kept(&dir, "Hades II", 100 + KEEP_FOUND), None);
        keep(&dir, "Nothing", 100, &None);
        assert_eq!(kept(&dir, "Nothing", 200), Some(None));
        assert_eq!(kept(&dir, "Nothing", 100 + KEEP_NOTHING), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A catalog that counts what it's asked, and fails while `down`.
    #[derive(Default)]
    struct Counting {
        asked: std::sync::atomic::AtomicU32,
        pictures: std::sync::atomic::AtomicU32,
        down: std::sync::atomic::AtomicBool,
    }

    impl Catalog for Counting {
        fn details(&self, name: &str) -> Result<Option<Details>, String> {
            use std::sync::atomic::Ordering;
            self.asked.fetch_add(1, Ordering::SeqCst);
            // Slow, so that a second caller comes while it's asked.
            std::thread::sleep(std::time::Duration::from_millis(50));
            if self.down.load(Ordering::SeqCst) {
                return Err("no network".into());
            }
            Ok((name == "Known").then(|| Details { source: "GOG".into(), ..Default::default() }))
        }

        fn picture(&self, url: &str) -> Result<Option<Vec<u8>>, String> {
            self.pictures.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if url.ends_with("none.jpg") {
                return Ok(None);
            }
            let picture = image::RgbImage::from_fn(400, 200, |x, _| image::Rgb([(x % 256) as u8, 80, 160]));
            let mut png = Vec::new();
            picture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
            Ok(Some(png))
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("matte-stream-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn found_once_and_not_kept_when_it_couldnt_be_asked() {
        use std::sync::atomic::Ordering;
        let dir = scratch("find");
        let c = Counting::default();
        c.down.store(true, Ordering::SeqCst);
        // No network: said, and not kept as "nothing found".
        assert_eq!(find(&dir, &c, "Known", 100), Err("no network".into()));
        assert!(!known(&dir, "Known", 100));
        c.down.store(false, Ordering::SeqCst);
        // Two at once (the library warming, a page opened): asked once.
        std::thread::scope(|s| {
            let a = s.spawn(|| find(&dir, &c, "Known", 100));
            let b = s.spawn(|| find(&dir, &c, "Known", 100));
            assert_eq!(a.join().unwrap().unwrap().unwrap().source, "GOG");
            assert_eq!(b.join().unwrap().unwrap().unwrap().source, "GOG");
        });
        assert_eq!(c.asked.load(Ordering::SeqCst), 2, "once down, then once");
        assert!(known(&dir, "Known", 100) && known(&dir, "Desktop", 100));
        // Nothing found is kept too.
        assert_eq!(find(&dir, &c, "Unknown", 100), Ok(None));
        assert!(known(&dir, "Unknown", 100));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pictures_are_kept_at_their_size_then_trimmed() {
        use std::sync::atomic::Ordering;
        let dir = scratch("sized");
        let c = Counting::default();
        let first = sized(&dir, &c, "https://x/a.jpg", (100, 40), Fit::Fill).unwrap();
        assert_eq!((first.width(), first.height()), (100, 40));
        assert!(settled(&dir, "https://x/a.jpg", (100, 40), Fit::Fill));
        assert!(!settled(&dir, "https://x/a.jpg", (100, 40), Fit::Contain));
        // Next time: read, not asked.
        let again = sized(&dir, &c, "https://x/a.jpg", (100, 40), Fit::Fill).unwrap();
        assert_eq!((again.width(), again.height()), (100, 40));
        assert_eq!(c.pictures.load(Ordering::SeqCst), 1);
        // Whole inside: its own proportions.
        let whole = sized(&dir, &c, "https://x/a.jpg", (100, 100), Fit::Contain).unwrap();
        assert_eq!((whole.width(), whole.height()), (100, 50));
        // A picture kept as it came, before: it goes. Then the oldest seen.
        std::fs::write(pictures(&dir).join("0123456789abcdef"), b"old").unwrap();
        let older = sized_path(&dir, "https://x/a.jpg", (100, 100), Fit::Contain);
        std::fs::File::options().write(true).open(&older).unwrap().set_modified(SystemTime::UNIX_EPOCH).unwrap();
        let newer = std::fs::metadata(sized_path(&dir, "https://x/a.jpg", (100, 40), Fit::Fill)).unwrap().len();
        trim(&dir, newer);
        assert!(!pictures(&dir).join("0123456789abcdef").exists());
        assert!(!older.exists());
        // None there: asked once, then settled for this run.
        assert!(sized(&dir, &c, "https://x/none.jpg", (100, 40), Fit::Fill).is_none());
        assert!(sized(&dir, &c, "https://x/none.jpg", (100, 40), Fit::Fill).is_none());
        assert!(settled(&dir, "https://x/none.jpg", (100, 40), Fit::Fill));
        assert_eq!(c.pictures.load(Ordering::SeqCst), 3);
        assert!(settled(&dir, "https://x/a.jpg", (100, 40), Fit::Fill));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
