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

#[test]
fn the_start_screen_offers_to_add_a_pc() {
    let (p, _) = render("start", "");
    // The row's white fill: it has the focus. The margin is ground.
    assert_eq!(pixel(&p, 200, 270), FOCUS, "Add a PC has the focus");
    assert_eq!(pixel(&p, 40, 900), GROUND);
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
    // The new PC's row, first, has the focus; Add a PC is below it.
    assert_eq!(pixel(&p, 200, 270), FOCUS);
    assert_ne!(pixel(&p, 200, 366), FOCUS);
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
    // No row: the PIN instead, and no "Paired" yet.
    assert_ne!(pixel(&p, 200, 270), FOCUS);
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
    let [r, g, b] = pixel(&p, 700, 230);
    assert!(r > 100 && g < 60 && b < 60, "{:?}", [r, g, b]);
    assert!(dir().join("data-covers-cache/covers/demo-GAMING-PC/3.png").is_file());
    assert!(!dir().join("data-covers-cache/covers/demo-GAMING-PC/1.png").exists(), "the demo's Desktop has none");
}

#[test]
fn controllers_move_the_focus_outside_a_game() {
    // Down to the settings, A opens them, B comes back: the focus is on
    // the settings' row again.
    let (p, log) = render("pad", "pad:down pad:south pad:east");
    assert_eq!(pixel(&p, 200, 366), FOCUS);
    assert_ne!(pixel(&p, 200, 270), FOCUS);
    assert!(!log.contains(r#""type":"close""#), "{log}");
    // Back (View, Select) on the first screen leaves, as the remote's.
    let (_, log) = render("pad-back", "pad:back");
    assert!(log.contains(r#""type":"close""#), "{log}");
}

#[test]
fn a_setting_chosen_is_kept() {
    // Settings, Bit rate, its fourth option (15 Mb/s).
    let (p, _) = render("settings", "down ok down down ok down down down ok");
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
    // Right on the PC: its options; Forget is the second.
    let (_, log) = render("forget", "ok text:192.168.1.20 right down ok");
    assert!(log.contains(r#""text":"GAMING-PC forgotten""#), "{log}");
    assert_eq!(hosts("forget"), serde_json::json!([]));
}

#[test]
fn back_cancels_pairing() {
    let (p, log) = render("cancel", "ok text:192.168.1.20 ok back pin");
    assert!(!log.contains("Paired with"), "{log}");
    assert!(hosts("cancel")[0].get("server_cert").is_none());
    // Back on the PCs, the PC has the focus.
    assert_eq!(pixel(&p, 200, 270), FOCUS);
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
/// second game (Steam Big Picture), as a PC left playing.
fn paired(name: &str) -> PathBuf {
    let data = dir().join(format!("data-{name}"));
    let _ = std::fs::remove_dir_all(&data);
    let _ = std::fs::remove_dir_all(format!("{}-cache", data.display()));
    run(&format!("{name}-pair"), &data, "ok text:192.168.1.20 ok pin");
    data
}

#[test]
fn a_game_plays_in_a_realtime_stream_with_the_controllers() {
    // Paired just now, the PC runs nothing: the third game starts.
    let (p, log) = render("play", "pad-added:Xbox_Wireless_Controller ok text:192.168.1.20 ok pin right right ok pad:south");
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
    let (p, log) = run("menu-play", &data, "pad-added:DualSense ok right ok ok pad:menu");
    assert!(log.contains("demo: start 2 at"), "{log}");
    assert!(!log.contains("demo: pad 0 buttons 0x3"), "the combo isn't sent: {log}");
    // Right of its label.
    assert_eq!(pixel(&p, 900, 270), FOCUS);
    // Back on the remote closes it.
    let (p, _) = run("menu-closed", &data, "pad-added:DualSense ok right ok ok back back");
    assert_eq!(pixel(&p, 900, 270), [0, 0, 0]);
}

#[test]
fn a_keyboard_and_a_mouse_play_the_game() {
    let data = paired("keyboard");
    // A key before the game: the app's, as an action (not captured yet).
    let (_, log) = run("keyboard", &data, "key:30 key:30:up ok right ok ok key:17 key:17:up mouse:5,-3 mouse:0,0,1 mouse:0,0,0,120");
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
    let (p, log) = run("keyboard-menu", &data, "ok right ok ok key:29 key:56 key:42 key:16");
    assert!(!log.contains("demo: key 16"), "Q isn't sent: {log}");
    // The menu takes the keyboard back, and the PC lets go of what was held.
    let given = log.find(r#"{"keyboard":false,"mouse":false,"type":"capture_input"}"#).expect("given back");
    assert!(log.find(r#"{"keyboard":true,"mouse":true,"type":"capture_input"}"#).is_some_and(|t| t < given), "{log}");
    assert!(log.contains("demo: released the keyboard and mouse"), "{log}");
    assert_eq!(pixel(&p, 900, 270), FOCUS);
    // On an AZERTY keyboard Q is where QWERTY has A (KEY_A, 30).
    let (_, log) = run("keyboard-menu-azerty", &data, "ok right ok ok key:29 key:56 key:42 key:30");
    assert!(log.contains("demo: released the keyboard and mouse") && !log.contains("demo: key 30"), "{log}");
    // Closed with Back, the game has them again.
    let (_, log) = run("keyboard-menu-closed", &data, "ok right ok ok key:29 key:56 key:42 key:16 back key:57");
    assert!(log.contains("demo: key 57 down"), "{log}");
}

#[test]
fn disconnecting_keeps_the_game_on_the_pc() {
    let data = paired("disconnect");
    let (p, log) = run("disconnect", &data, "ok right ok ok back down ok");
    assert!(log.contains(r#""type":"close_stream""#) && log.contains("demo: stopped"), "{log}");
    assert!(!log.contains("demo: quit"), "{log}");
    // Back on the games, on the one played (the second).
    assert_eq!(pixel(&p, 335, 350), FOCUS);
}

#[test]
fn quitting_from_the_menu_quits_the_game() {
    let data = paired("quit");
    let (_, log) = run("quit", &data, "ok right ok ok back down down ok");
    assert!(log.contains("demo: stopped") && log.contains("demo: quit the game on GAMING-PC"), "{log}");
}

#[test]
fn the_running_game_resumes_or_quits_from_the_games() {
    let data = paired("game-menu");
    // OK on the game the PC runs (the second): Resume first.
    let (p, log) = run("game-menu", &data, "ok right ok");
    assert!(!log.contains(r#""type":"stream""#), "nothing starts yet: {log}");
    assert_eq!(pixel(&p, 900, 270), FOCUS);
    // Back: the games as they were, on that game; OK, OK resumes it.
    let (_, log) = run("game-menu-back", &data, "ok right ok back ok ok");
    assert!(log.contains("demo: start 2 at"), "{log}");
    // Quit the game: it quits on the PC, and the games come back.
    let (_, log) = run("game-menu-quit", &data, "ok right ok down ok");
    assert!(log.contains("demo: quit the game on GAMING-PC"), "{log}");
    assert!(log.contains(r#""text":"The game on GAMING-PC quit""#), "{log}");
    assert!(!log.contains(r#""type":"stream""#), "{log}");
}

#[test]
fn another_game_quits_the_running_one_first() {
    let data = paired("other");
    // The third game while the second runs: one row, quit it then play.
    let (_, log) = run("other", &data, "ok right right ok");
    assert!(!log.contains("demo: quit"), "not before it's chosen: {log}");
    let (_, log) = run("other-play", &data, "ok right right ok ok");
    let quit = log.find("demo: quit the game on GAMING-PC").expect("quit");
    assert!(log.find("demo: start 3 at").is_some_and(|start| start > quit), "{log}");
}

#[test]
fn a_pcs_running_game_can_be_quit_from_its_options() {
    let data = paired("quit-from-options");
    // Its options: Games, Quit the game it's running, Forget.
    let (_, log) = run("quit-from-options", &data, "right down ok");
    assert!(log.contains("demo: quit the game on GAMING-PC"), "{log}");
    assert!(log.contains(r#""text":"The game on GAMING-PC quit""#), "{log}");
}
