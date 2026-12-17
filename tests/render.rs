//! Game Stream, run headless (no shell, no PC: the demo's made-up one,
//! `src/demo.rs`): what it draws, what it asks the system for, and what it
//! keeps.

use std::path::{Path, PathBuf};
use std::process::Command;

const FOCUS: [u8; 3] = [0xFF, 0xFF, 0xFF];
const GROUND: [u8; 3] = [0x0E, 0x0D, 0x0C];

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream-render");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run `script` on a fresh data folder and shoot the screen.
fn render(name: &str, script: &str) -> (PathBuf, String) {
    let data = dir().join(format!("data-{name}"));
    let _ = std::fs::remove_dir_all(&data);
    let _ = std::fs::remove_dir_all(format!("{}-cache", data.display()));
    run(name, &data, script)
}

/// Run `script` on `data` as it is: the picture and what the app logged
/// (what it asked the system for).
fn run(name: &str, data: &Path, script: &str) -> (PathBuf, String) {
    let out = dir().join(format!("{name}.png"));
    let run = Command::new(env!("CARGO_BIN_EXE_matte-stream"))
        .args(["--headless", "--data", &data.to_string_lossy()])
        .args(["--script", &format!("{script} shot:{}", out.display())])
        .output()
        .expect("run matte-stream");
    let log = String::from_utf8_lossy(&run.stderr).into_owned();
    assert!(run.status.success(), "{log}");
    (out, log)
}

fn pixel(png_path: &Path, x: u32, y: u32) -> [u8; 3] {
    let shot = image::open(png_path).unwrap().into_rgb8();
    assert_eq!(shot.dimensions(), (1920, 1080));
    shot.get_pixel(x, y).0
}

fn hosts(name: &str) -> serde_json::Value {
    let raw = std::fs::read(dir().join(format!("data-{name}/hosts.json"))).expect("hosts.json");
    serde_json::from_slice(&raw).unwrap()
}

/// The ring left of a PC's card when focused: the first of one card, or
/// of two.
const ONE_CARD: (u32, u32) = (843, 530);
const FIRST_OF_TWO: (u32, u32) = (703, 530);
const SECOND_OF_TWO: (u32, u32) = (983, 530);
/// The library's first game's ring, and the gear's fill.
const FIRST_GAME: (u32, u32) = (82, 350);
const GEAR: (u32, u32) = (1765, 80);
/// A game's page: its first button (Play, Resume...).
const PAGE_ROW: (u32, u32) = (500, 420);

fn at(p: &Path, (x, y): (u32, u32)) -> [u8; 3] {
    pixel(p, x, y)
}

#[test]
fn the_start_screen_offers_to_add_a_pc() {
    let (p, _) = render("start", "");
    // The card's ring: it has the focus; the gear hasn't.
    assert_eq!(at(&p, ONE_CARD), FOCUS, "Add a PC has the focus");
    assert_ne!(at(&p, GEAR), FOCUS);
    assert_eq!(pixel(&p, 40, 1070), GROUND);
}

#[test]
fn adding_a_pc_asks_for_its_address() {
    let (_, log) = render("address", "ok");
    assert!(log.contains(r#""title":"PC address""#) && log.contains(r#""layout":"address""#), "{log}");
}

#[test]
fn a_pc_added_by_address_is_asked_and_kept() {
    let (p, log) = render("added", "ok text:192.168.1.20");
    assert!(log.contains(r#""text":"GAMING-PC added""#), "{log}");
    // The new PC's card, first, has the focus; Add a PC is after it.
    assert_eq!(at(&p, FIRST_OF_TWO), FOCUS);
    assert_ne!(at(&p, SECOND_OF_TWO), FOCUS);
    let h = hosts("added");
    assert_eq!(h[0]["name"], "GAMING-PC");
    assert_eq!(h[0]["address"], "192.168.1.20");
    assert!(h[0].get("server_cert").is_none(), "not paired");
}

#[test]
fn a_pc_that_doesnt_answer_is_said() {
    let (_, log) = render("offline", "ok text:offline.example");
    assert!(log.contains("the PC at offline.example: it doesn't answer (no route to host)"), "{log}");
    assert!(log.contains(r#""tone":"warning""#), "{log}");
}

#[test]
fn choosing_an_unpaired_pc_shows_the_pin() {
    let (p, log) = render("pin", "ok text:192.168.1.20 ok");
    // No card: the PIN instead, and no "Paired" yet.
    assert_ne!(at(&p, FIRST_OF_TWO), FOCUS);
    assert!(!log.contains("Paired with"), "{log}");
}

#[test]
fn pairing_then_the_games() {
    let (p, log) = render("games", "ok text:192.168.1.20 ok pin down");
    assert!(log.contains(r#""text":"Paired with GAMING-PC""#), "{log}");
    assert!(hosts("games")[0]["server_cert"].is_string(), "the PC's certificate is kept");
    // A grid: down goes to the second row's first game, whose focus ring is
    // drawn left of it; the first's isn't.
    assert_eq!(pixel(&p, 82, 700), FOCUS);
    assert_ne!(pixel(&p, 82, 350), FOCUS);
}

#[test]
fn the_grid_moves_sideways_and_shows_the_covers() {
    let (p, _) = render("covers", "ok text:192.168.1.20 ok pin right");
    // The second game's ring.
    assert_eq!(pixel(&p, 335, 350), FOCUS);
    assert_ne!(pixel(&p, 82, 350), FOCUS);
    // The third game's cover (the demo's: dark red at the top), not a
    // plain tile; and it is kept for next time.
    let [r, g, b] = pixel(&p, 700, 260);
    assert!(r > 100 && g < 60 && b < 60, "{:?}", [r, g, b]);
    assert!(dir().join("data-covers-cache/covers/demo-GAMING-PC/3.png").is_file());
    assert!(!dir().join("data-covers-cache/covers/demo-GAMING-PC/1.png").exists(), "the demo's Desktop has none");
}

#[test]
fn controllers_move_the_focus_outside_a_game() {
    // Up to the gear, A opens the settings, B comes back: the focus is on
    // the gear again.
    let (p, log) = render("pad", "pad:up pad:south pad:east");
    assert_eq!(at(&p, GEAR), FOCUS);
    assert_ne!(at(&p, ONE_CARD), FOCUS);
    assert!(!log.contains(r#""type":"close""#), "{log}");
    // Back (View, Select) on the first screen leaves, as the remote's.
    let (_, log) = render("pad-back", "pad:back");
    assert!(log.contains(r#""type":"close""#), "{log}");
}

#[test]
fn a_setting_chosen_is_kept() {
    // The gear, Bit rate, its fourth option (15 Mb/s).
    let (p, _) = render("settings", "up ok down down ok down down down ok");
    let raw = std::fs::read(dir().join("data-settings/settings.json")).expect("settings.json");
    let settings: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(settings["bitrate_kbps"], 15000);
    assert_eq!(settings["resolution"], "1080p");
    // Back on the settings, on Bit rate (the third row: rows without a
    // description are lower).
    assert_eq!(pixel(&p, 200, 420), FOCUS);
    assert_ne!(pixel(&p, 200, 270), FOCUS);
}

#[test]
fn a_pc_can_be_forgotten() {
    // Manage PCs, the PC: its options; Forget is the second.
    let (_, log) = render("forget", "ok text:192.168.1.20 down ok ok down ok");
    assert!(log.contains(r#""text":"GAMING-PC forgotten""#), "{log}");
    assert_eq!(hosts("forget"), serde_json::json!([]));
}

#[test]
fn back_cancels_pairing() {
    let (p, log) = render("cancel", "ok text:192.168.1.20 ok back pin");
    assert!(!log.contains("Paired with"), "{log}");
    assert!(hosts("cancel")[0].get("server_cert").is_none());
    // Back on the PCs, the PC has the focus.
    assert_eq!(at(&p, FIRST_OF_TWO), FOCUS);
}

#[test]
fn the_pcs_are_there_next_time() {
    let data = dir().join("data-again");
    let _ = std::fs::remove_dir_all(&data);
    run("again-1", &data, "ok text:192.168.1.20 ok pin");
    // Paired: OK opens its games straight away.
    let (_, log) = run("again-2", &data, "ok");
    assert!(!log.contains("PC address"), "{log}");
}

#[test]
fn back_leaves_the_app() {
    let (_, log) = render("back", "back");
    assert!(log.contains(r#""type":"close""#), "{log}");
}

/// Pair with the demo's PC in `data`: once paired, it says it runs its
/// second game (Steam Big Picture), as a PC left playing. Recently played
/// first, the library shows it first.
fn paired(name: &str) -> PathBuf {
    let data = dir().join(format!("data-{name}"));
    let _ = std::fs::remove_dir_all(&data);
    let _ = std::fs::remove_dir_all(format!("{}-cache", data.display()));
    run(&format!("{name}-pair"), &data, "ok text:192.168.1.20 ok pin");
    data
}

#[test]
fn a_game_plays_in_a_realtime_stream_with_the_controllers() {
    // Paired just now, the PC runs nothing: the third game's page, Play.
    let (p, log) = render("play", "pad-added:Xbox_Wireless_Controller ok text:192.168.1.20 ok pin right right ok ok pad:south");
    assert!(log.contains(r#"{"audio":"wav","realtime":true,"type":"stream","video":"ivf"}"#), "{log}");
    assert!(log.contains("demo: start 3 at 1080p · 60 fps, 20000 kb/s"), "{log}");
    assert!(log.contains("demo: pad 0 arrived (Xbox Wireless Controller, rumble true), pads 0b1"), "{log}");
    // A, then let go: to the PC, not to the app.
    assert!(log.contains("demo: pad 0 buttons 0x1 "), "{log}");
    // The app draws nothing: the player's picture shows (black here).
    assert_eq!(pixel(&p, 960, 540), [0, 0, 0]);
    assert_eq!(pixel(&p, 200, 270), [0, 0, 0]);
}

#[test]
fn the_menu_over_the_game() {
    let data = paired("menu-play");
    // The game running on the PC: resumed. The four buttons open the menu,
    // Resume first; the game hears nothing held meanwhile.
    let (p, log) = run("menu-play", &data, "pad-added:DualSense ok ok ok pad:menu");
    assert!(log.contains("demo: start 2 at"), "{log}");
    assert!(!log.contains("demo: pad 0 buttons 0x3"), "the combo isn't sent: {log}");
    // Right of its label.
    assert_eq!(pixel(&p, 900, 270), FOCUS);
    // Back on the remote closes it.
    let (p, _) = run("menu-closed", &data, "pad-added:DualSense ok ok ok back back");
    assert_eq!(pixel(&p, 900, 270), [0, 0, 0]);
}

#[test]
fn a_keyboard_and_a_mouse_play_the_game() {
    let data = paired("keyboard");
    // A key before the game: the app's, as an action (not captured yet).
    let (_, log) = run("keyboard", &data, "key:30 key:30:up ok ok ok key:17 key:17:up mouse:5,-3 mouse:0,0,1 mouse:0,0,0,120");
    assert!(log.contains(r#"{"keyboard":true,"mouse":true,"type":"capture_input"}"#), "{log}");
    assert!(!log.contains("demo: key 30"), "a key outside the game stays with the app: {log}");
    assert!(log.contains("demo: key 17 down") && log.contains("demo: key 17 up"), "{log}");
    assert!(log.contains("demo: mouse 5 -3 buttons 0x0 wheel 0 0"), "{log}");
    assert!(log.contains("demo: mouse 0 0 buttons 0x1 wheel 0 0"), "{log}");
    assert!(log.contains("demo: mouse 0 0 buttons 0x0 wheel 120 0"), "{log}");
}

#[test]
fn ctrl_alt_shift_q_opens_the_menu() {
    let data = paired("keyboard-menu");
    let (p, log) = run("keyboard-menu", &data, "ok ok ok key:29 key:56 key:42 key:16");
    assert!(!log.contains("demo: key 16"), "Q isn't sent: {log}");
    // The menu takes the keyboard back, and the PC lets go of what was held.
    let given = log.find(r#"{"keyboard":false,"mouse":false,"type":"capture_input"}"#).expect("given back");
    assert!(log.find(r#"{"keyboard":true,"mouse":true,"type":"capture_input"}"#).is_some_and(|t| t < given), "{log}");
    assert!(log.contains("demo: released the keyboard and mouse"), "{log}");
    assert_eq!(pixel(&p, 900, 270), FOCUS);
    // On an AZERTY keyboard Q is where QWERTY has A (KEY_A, 30).
    let (_, log) = run("keyboard-menu-azerty", &data, "ok ok ok key:29 key:56 key:42 key:30");
    assert!(log.contains("demo: released the keyboard and mouse") && !log.contains("demo: key 30"), "{log}");
    // Closed with Back, the game has them again.
    let (_, log) = run("keyboard-menu-closed", &data, "ok ok ok key:29 key:56 key:42 key:16 back key:57");
    assert!(log.contains("demo: key 57 down"), "{log}");
}

#[test]
fn disconnecting_keeps_the_game_on_the_pc() {
    let data = paired("disconnect");
    let (p, log) = run("disconnect", &data, "ok ok ok back down ok");
    assert!(log.contains(r#""type":"close_stream""#) && log.contains("demo: stopped"), "{log}");
    assert!(!log.contains("demo: quit"), "{log}");
    // Back on the games, on the one played (first: it runs).
    assert_eq!(at(&p, FIRST_GAME), FOCUS);
}

#[test]
fn quitting_from_the_menu_quits_the_game() {
    let data = paired("quit");
    let (_, log) = run("quit", &data, "ok ok ok back down down ok");
    assert!(log.contains("demo: stopped") && log.contains("demo: quit the game on GAMING-PC"), "{log}");
}

#[test]
fn the_running_game_resumes_or_quits_from_the_games() {
    let data = paired("game-menu");
    // OK on the game the PC runs (first): its page, Resume first.
    let (p, log) = run("game-menu", &data, "ok ok");
    assert!(!log.contains(r#""type":"stream""#), "nothing starts yet: {log}");
    assert_eq!(at(&p, PAGE_ROW), FOCUS);
    // Back: the games as they were, on that game; OK, OK resumes it.
    let (_, log) = run("game-menu-back", &data, "ok ok back ok ok");
    assert!(log.contains("demo: start 2 at"), "{log}");
    // Quit the game: it quits on the PC, and the games come back.
    let (_, log) = run("game-menu-quit", &data, "ok ok right ok");
    assert!(log.contains("demo: quit the game on GAMING-PC"), "{log}");
    assert!(log.contains(r#""text":"The game on GAMING-PC quit""#), "{log}");
    assert!(!log.contains(r#""type":"stream""#), "{log}");
}

#[test]
fn another_game_quits_the_running_one_first() {
    let data = paired("other");
    // The third game while the second (first: it runs) does: one row, quit
    // it then play.
    let (_, log) = run("other", &data, "ok right right ok");
    assert!(!log.contains("demo: quit"), "not before it's chosen: {log}");
    let (_, log) = run("other-play", &data, "ok right right ok ok");
    let quit = log.find("demo: quit the game on GAMING-PC").expect("quit");
    assert!(log.find("demo: start 3 at").is_some_and(|start| start > quit), "{log}");
}

#[test]
fn a_pcs_running_game_can_be_quit_from_its_options() {
    let data = paired("quit-from-options");
    // Manage PCs, the PC's options: Games, Quit the game it's running,
    // Forget.
    let (_, log) = run("quit-from-options", &data, "down ok ok down ok");
    assert!(log.contains("demo: quit the game on GAMING-PC"), "{log}");
    assert!(log.contains(r#""text":"The game on GAMING-PC quit""#), "{log}");
}

#[test]
fn the_library_is_searched() {
    let data = paired("search");
    // Up to the search field: the system keyboard asks.
    let (_, log) = run("search-ask", &data, "ok up ok");
    assert!(log.contains(r#""title":"Search games""#), "{log}");
    // Found: the focus is on the first found.
    let (p, _) = run("search", &data, "ok up ok text:KNIGHT");
    assert_eq!(at(&p, FIRST_GAME), FOCUS);
    // Nothing found: the focus stays on the field (white).
    let (p, _) = run("search-none", &data, "ok up ok text:zelda");
    assert_eq!(pixel(&p, 400, 80), FOCUS);
    assert_ne!(at(&p, FIRST_GAME), FOCUS);
    // Back lets the search go, not the PC: the games again, the first one
    // focused.
    let (p, log) = run("search-back", &data, "ok up ok text:zelda back");
    assert_eq!(at(&p, FIRST_GAME), FOCUS);
    assert!(!log.contains(r#""type":"close""#), "{log}");
}

#[test]
fn the_library_is_sorted_and_remembers_what_was_played() {
    let data = paired("sort");
    // The sort, right of the search: A to Z, kept.
    run("sort", &data, "ok up right ok");
    let raw = std::fs::read(data.join("library.json")).expect("library.json");
    let library: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(library["sort"], "name");
    // A game played is kept, by PC.
    let data = paired("played");
    run("played", &data, "ok right right ok ok");
    let raw = std::fs::read(data.join("library.json")).expect("library.json");
    let library: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert!(library["played"].as_object().unwrap().values().any(|games| games.get("3").is_some()), "{library}");
}

#[test]
fn the_gear_opens_the_settings_and_back_comes_back() {
    let data = paired("gear");
    let (p, log) = run("gear", &data, "ok up right right right ok back");
    assert!(!log.contains(r#""type":"close""#), "{log}");
    // On the library again, the gear focused.
    assert_eq!(at(&p, GEAR), FOCUS);
    assert_ne!(at(&p, FIRST_GAME), FOCUS);
}

#[test]
fn managing_the_pcs_ends_with_back() {
    let data = paired("manage");
    let (_, log) = run("manage", &data, "down ok back back");
    // Back once: done managing; twice: the app leaves.
    assert_eq!(log.matches(r#""type":"close""#).count(), 1, "{log}");
    let (_, log) = run("manage-once", &data, "down ok back");
    assert!(!log.contains(r#""type":"close""#), "{log}");
}

#[test]
fn a_games_page_has_its_details() {
    let data = paired("page");
    // Hades II: the demo's details, as the Steam Store's.
    let (p, _) = run("page", &data, "ok right right ok");
    // The button: Quit the other game, then play; the first achievement's
    // icon (gold); kept for next time.
    assert_eq!(at(&p, PAGE_ROW), FOCUS);
    let [r, g, b] = pixel(&p, 1230, 680);
    assert!(r > 150 && g > 100 && b < 80, "{:?}", [r, g, b]);
    let cache = PathBuf::from(format!("{}-cache", data.display()));
    let kept = std::fs::read_to_string(cache.join("details/hades-ii.json")).expect("kept");
    assert!(kept.contains("Supergiant Games"), "{kept}");
    // Back: the library, on Hades II.
    let (p, _) = run("page-back", &data, "ok right right ok back");
    assert_eq!(pixel(&p, 588, 350), FOCUS);
}

#[test]
fn a_game_quit_on_the_pc_ends_the_stream() {
    let data = paired("pc-quit");
    // Resumed, then quit in the game itself: the PC ends the stream.
    let (p, log) = run("pc-quit", &data, "ok ok ok pc-quit");
    assert!(log.contains(r#""text":"Steam Big Picture quit on the PC""#), "{log}");
    assert!(log.contains(r#""type":"close_stream""#) && log.contains("demo: stopped"), "{log}");
    assert!(!log.contains("demo: quit"), "nothing more to quit: {log}");
    // Back on the games, on that one.
    assert_eq!(at(&p, FIRST_GAME), FOCUS);
}

#[test]
fn a_pages_screenshots_are_focused_and_seen_full_screen() {
    let data = paired("shots");
    // Down from the button: the first screenshot, in its ring; the button
    // isn't focused any more.
    let (p, _) = run("shots", &data, "ok right right ok down right");
    assert_eq!(pixel(&p, 444, 950), FOCUS, "the second's ring");
    assert_ne!(at(&p, PAGE_ROW), FOCUS);
    // OK: the first full screen (the demo's is 1920 x 1080: it fills the
    // screen); Right goes to the second.
    let (p, _) = run("shots-full", &data, "ok right right ok down ok right");
    assert_ne!(pixel(&p, 960, 300), [0, 0, 0]);
    assert_ne!(pixel(&p, 444, 950), FOCUS);
    // Back closes it: the page, the one last seen focused; Up, the button
    // again.
    let (p, _) = run("shots-back", &data, "ok right right ok down ok right back");
    assert_eq!(pixel(&p, 444, 950), FOCUS, "the second's ring");
    let (p, log) = run("shots-up", &data, "ok right right ok down ok back up");
    assert_eq!(at(&p, PAGE_ROW), FOCUS);
    assert!(!log.contains(r#""type":"close""#), "{log}");
}

#[test]
fn the_librarys_pages_are_made_ready_before_theyre_opened() {
    let data = paired("warm");
    // The library, no page opened: their details are kept already, but
    // for It Takes Two's, which couldn't be asked (the demo's has no
    // network): asked again next time, not kept as "nothing found".
    let (_, log) = run("warm", &data, "ok");
    let details = PathBuf::from(format!("{}-cache", data.display())).join("details");
    assert!(details.join("celeste.json").exists(), "{log}");
    assert!(details.join("hades-ii.json").exists(), "{log}");
    assert!(!details.join("it-takes-two.json").exists(), "{log}");
    // Hades II's wide picture too, made its size.
    let pictures = std::fs::read_dir(details.join("pictures")).map(|d| d.count()).unwrap_or(0);
    assert!(pictures >= 1, "{log}");
}

#[test]
fn a_page_whose_details_couldnt_be_asked_says_so() {
    let data = paired("unreachable");
    // It Takes Two: last of the library, under Stardew Valley.
    let (_, log) = run("unreachable", &data, "ok down right ok");
    assert!(log.contains("details of It Takes Two: the Steam Store doesn't answer"), "{log}");
    let cache = PathBuf::from(format!("{}-cache", data.display()));
    assert!(!cache.join("details/it-takes-two.json").exists());
}

#[test]
fn a_pc_that_sleeps_is_woken() {
    let data = dir().join("data-wake");
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).unwrap();
    // A PC that said its MAC address once, and doesn't answer now.
    let pc = serde_json::json!([{"id": "OLD", "name": "OLD-PC", "address": "offline.example", "server_cert": "demo", "mac": "a8:a1:59:12:34:56"}]);
    std::fs::write(data.join("hosts.json"), pc.to_string()).unwrap();
    let (_, log) = run("wake", &data, "ok");
    assert!(log.contains("demo: wake OLD-PC (a8:a1:59:12:34:56)"), "{log}");
    // It still doesn't answer: said, with what to check.
    assert!(log.contains("OLD-PC didn't wake up"), "{log}");
}

/// Light pixels in the top right corner, where the statistics show.
fn light_top_right(p: &Path) -> usize {
    let shot = image::open(p).unwrap().into_rgb8();
    (1300..1880).flat_map(|x| (40..400).map(move |y| (x, y))).filter(|&(x, y)| shot.get_pixel(x, y).0.iter().all(|c| *c > 150)).count()
}

#[test]
fn the_statistics_show_over_the_game_if_chosen() {
    // Off, as by default: the game alone.
    let data = paired("stats-off");
    let (p, _) = run("stats-off", &data, "ok ok ok");
    assert_eq!(light_top_right(&p), 0);
    // On (Settings > Statistics): the stream's, the demo's made-up ones.
    let data = paired("stats-on");
    std::fs::write(data.join("settings.json"), r#"{"stats": true}"#).unwrap();
    let (p, _) = run("stats-on", &data, "ok ok ok");
    assert!(light_top_right(&p) > 100, "the statistics' text");
    // And still over the menu.
    let (p, _) = run("stats-menu", &data, "ok ok ok back");
    assert!(light_top_right(&p) > 100);
}
