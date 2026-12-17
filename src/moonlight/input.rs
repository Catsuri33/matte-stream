//! A controller, as Matte gives it (the W3C standard gamepad's buttons and
//! axes, `matte_sdk::buttons` and `axes`), as Moonlight sends it to the PC
//! (an Xbox controller's flags, sticks up positive, triggers 0 to 255).

use matte_sdk::{axes, buttons as b};
use moonlight_sys::ffi;

/// Every button Moonlight has a flag for, and Matte's for it. Guide is the
/// PC's Xbox button: pressed briefly it reaches the game (held, Matte
/// takes it back to Home).
const BUTTONS: [(u32, u32); 15] = [
    (b::SOUTH, ffi::A_FLAG),
    (b::EAST, ffi::B_FLAG),
    (b::WEST, ffi::X_FLAG),
    (b::NORTH, ffi::Y_FLAG),
    (b::LEFT_SHOULDER, ffi::LB_FLAG),
    (b::RIGHT_SHOULDER, ffi::RB_FLAG),
    (b::BACK, ffi::BACK_FLAG),
    (b::START, ffi::PLAY_FLAG),
    (b::LEFT_STICK, ffi::LS_CLK_FLAG),
    (b::RIGHT_STICK, ffi::RS_CLK_FLAG),
    (b::UP, ffi::UP_FLAG),
    (b::DOWN, ffi::DOWN_FLAG),
    (b::LEFT, ffi::LEFT_FLAG),
    (b::RIGHT, ffi::RIGHT_FLAG),
    (b::GUIDE, ffi::SPECIAL_FLAG),
];

/// One controller's state for `LiSendMultiControllerEvent`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moonlight {
    pub buttons: u32,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub left: (i16, i16),
    pub right: (i16, i16),
}

pub fn to_moonlight(buttons: u32, a: &[i16; 6]) -> Moonlight {
    let flags = BUTTONS.iter().filter(|(m, _)| buttons & m != 0).fold(0, |f, (_, l)| f | l);
    // Matte's sticks are down positive, Moonlight's up: -32768 has no
    // positive twin, it becomes the most.
    let up = |v: i16| v.checked_neg().unwrap_or(i16::MAX);
    // 0 to 32767, to 0 to 255. A trigger reported only as a button is
    // pulled all the way.
    let trigger = |v: i16, bit: u32| if buttons & bit != 0 && v == 0 { 255 } else { (v.max(0) as u32 * 255 / 32767) as u8 };
    Moonlight {
        buttons: flags,
        left_trigger: trigger(a[axes::LEFT_TRIGGER], b::LEFT_TRIGGER),
        right_trigger: trigger(a[axes::RIGHT_TRIGGER], b::RIGHT_TRIGGER),
        left: (a[axes::LEFT_X], up(a[axes::LEFT_Y])),
        right: (a[axes::RIGHT_X], up(a[axes::RIGHT_Y])),
    }
}

/// The buttons the PC is told a controller has.
pub fn supported_buttons() -> u32 {
    BUTTONS.iter().fold(0, |f, (_, l)| f | l)
}

/// The kind of controller, from its name: the PC shows the same one to
/// the game (its button glyphs, a DualSense's features).
pub fn kind(name: &str) -> u8 {
    let n = name.to_ascii_lowercase();
    // Xbox first: its pads are "Xbox Wireless Controller", and Sony's
    // DualShock 4 is plain "Wireless Controller".
    let kind = if n.contains("xbox") || n.contains("x-box") {
        ffi::LI_CTYPE_XBOX
    } else if ["dualsense", "dualshock", "playstation", "sony", "wireless controller"].iter().any(|k| n.contains(k)) {
        ffi::LI_CTYPE_PS
    } else if n.contains("nintendo") || n.contains("pro controller") || n.contains("joy-con") {
        ffi::LI_CTYPE_NINTENDO
    } else if n.contains("steam") {
        ffi::LI_CTYPE_STEAM
    } else {
        ffi::LI_CTYPE_UNKNOWN
    };
    kind as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_map_by_position() {
        let m = to_moonlight(b::SOUTH | b::NORTH | b::START | b::GUIDE | b::DOWN, &[0; 6]);
        assert_eq!(m.buttons, ffi::A_FLAG | ffi::Y_FLAG | ffi::PLAY_FLAG | ffi::SPECIAL_FLAG | ffi::DOWN_FLAG);
        assert_eq!(to_moonlight(0, &[0; 6]), Moonlight::default());
        assert_eq!(supported_buttons().count_ones(), 15);
    }

    #[test]
    fn sticks_go_up_positive_and_triggers_to_a_byte() {
        let m = to_moonlight(0, &[1000, 2000, -3000, -32768, 32767, 16384]);
        assert_eq!(m.left, (1000, -2000));
        assert_eq!(m.right, (-3000, 32767));
        assert_eq!((m.left_trigger, m.right_trigger), (255, 127));
        // A digital trigger, as some pads have.
        let m = to_moonlight(b::LEFT_TRIGGER, &[0; 6]);
        assert_eq!((m.left_trigger, m.right_trigger), (255, 0));
    }

    #[test]
    fn kinds_by_name() {
        assert_eq!(kind("Sony Interactive Entertainment DualSense Wireless Controller"), ffi::LI_CTYPE_PS as u8);
        assert_eq!(kind("Xbox Wireless Controller"), ffi::LI_CTYPE_XBOX as u8);
        assert_eq!(kind("Microsoft X-Box One pad"), ffi::LI_CTYPE_XBOX as u8);
        assert_eq!(kind("Wireless Controller"), ffi::LI_CTYPE_PS as u8);
        assert_eq!(kind("Microsoft Xbox Series S|X Controller"), ffi::LI_CTYPE_XBOX as u8);
        assert_eq!(kind("Nintendo Switch Pro Controller"), ffi::LI_CTYPE_NINTENDO as u8);
        assert_eq!(kind("Valve Steam Controller"), ffi::LI_CTYPE_STEAM as u8);
        assert_eq!(kind("8BitDo Ultimate"), ffi::LI_CTYPE_UNKNOWN as u8);
    }
}
