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
    // The second game has the focus.
    assert_eq!(pixel(&p, 200, 366), FOCUS);
    assert_ne!(pixel(&p, 200, 270), FOCUS);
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
