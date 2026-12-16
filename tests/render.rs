//! Game Stream, run headless (no shell, no PC): what it draws and what it
//! asks the system for.

use std::path::{Path, PathBuf};
use std::process::Command;

const FOCUS: [u8; 3] = [0xFF, 0xFF, 0xFF];
const GROUND: [u8; 3] = [0x0E, 0x0D, 0x0C];

/// Run `script` and shoot the screen: the picture and what the app logged
/// (what it asked the system for).
fn render(name: &str, script: &str) -> (PathBuf, String) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream-render");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{name}.png"));
    let data = dir.join(format!("data-{name}"));
    let _ = std::fs::remove_dir_all(&data);
    let run = Command::new(env!("CARGO_BIN_EXE_matte-stream"))
        .args(["--headless", "--data", &data.to_string_lossy()])
        .args(["--script", &format!("{script} shot:{}", out.display())])
        .output()
        .expect("run matte-stream");
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    (out, String::from_utf8_lossy(&run.stderr).into_owned())
}

fn pixel(png_path: &Path, x: u32, y: u32) -> [u8; 3] {
    let shot = image::open(png_path).unwrap().into_rgb8();
    assert_eq!(shot.dimensions(), (1920, 1080));
    shot.get_pixel(x, y).0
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
fn back_leaves_the_app() {
    let (_, log) = render("back", "back");
    assert!(log.contains(r#""type":"close""#), "{log}");
}
