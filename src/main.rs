//! Game Stream: play the games of a PC on the TV, streamed by Sunshine (the
//! Moonlight protocol), with the box's controllers.
//!
//! For now the start screen only: adding a PC asks for its address. The
//! PCs, pairing, the games and the stream come next (see the README's
//! roadmap).

// Copied unchanged from Matte (`examples/hello-sandboxed`): kept as it is
// there (its format and lints), with the parts this app doesn't call.
#[rustfmt::skip]
#[allow(dead_code, clippy::type_complexity)]
mod platform;
// The whole of the app's handle on Matte, used more as the screens come.
#[allow(dead_code)]
mod system;

slint::include_modules!();

use slint::{ComponentHandle, ModelRc, VecModel};
use std::collections::BTreeMap;
use system::{Action, Event, RequestText, TextLayout};

/// The start screen's rows.
const ADD_PC: usize = 0;

/// The controllers the app has, by the system's id: their player number.
#[derive(Default)]
struct Pads(BTreeMap<u64, u8>);

impl Pads {
    fn label(&self) -> String {
        match self.0.len() {
            0 => "No controller".into(),
            1 => "1 controller".into(),
            n => format!("{n} controllers"),
        }
    }
}

fn rows() -> Vec<SettingRow> {
    vec![SettingRow { label: "Add a PC".into(), description: "Type its address: a PC running Sunshine on this network.".into(), kind: 3, ..Default::default() }]
}

fn main() {
    let app = match system::start() {
        Ok(app) => app,
        Err(e) => {
            eprintln!("stream: {e}");
            std::process::exit(1);
        }
    };
    // The protocol library is in the app from the start: this names the
    // protocol version it speaks.
    log::info!("stream: moonlight-common-c, {}", moonlight_sys::launch_query().trim_start_matches('&'));
    let ui = StreamWindow::new().expect("the window");
    ui.set_rows(ModelRc::new(VecModel::from(rows())));
    let mut pads = Pads::default();
    ui.set_controllers(pads.label().into());

    let weak = ui.as_weak();
    let handle = app.clone();
    app.on_event(move |event| {
        let Some(ui) = weak.upgrade() else { return };
        match event {
            Event::Action(Action::Up) => ui.set_focused_row((ui.get_focused_row() - 1).max(0)),
            Event::Action(Action::Down) => ui.set_focused_row((ui.get_focused_row() + 1).min(rows().len() as i32 - 1)),
            Event::Action(Action::Ok) if ui.get_focused_row() as usize == ADD_PC => {
                handle.text_input(RequestText { title: "PC address".into(), max_length: 253, layout: Some(TextLayout::Address), ..Default::default() })
            }
            Event::Action(Action::Back) => handle.close(),
            Event::Text(Some(address)) => log::info!("stream: a PC at {address} (not yet asked)"),
            Event::PadAdded { pad, name, player, .. } => {
                log::info!("stream: controller {pad}: {name} (player {player})");
                pads.0.insert(pad, player);
                ui.set_controllers(pads.label().into());
            }
            Event::PadRemoved(pad) => {
                pads.0.remove(&pad);
                ui.set_controllers(pads.label().into());
            }
            _ => {}
        }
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
    fn the_controllers_are_counted() {
        let mut pads = Pads::default();
        assert_eq!(pads.label(), "No controller");
        pads.0.insert(7, 1);
        assert_eq!(pads.label(), "1 controller");
        pads.0.insert(9, 2);
        assert_eq!(pads.label(), "2 controllers");
    }
}
