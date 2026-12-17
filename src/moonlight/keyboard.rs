//! Keyboards and mice as Moonlight sends them. Matte gives a key as its
//! Linux evdev code, a position on the keyboard (Matte decision 0069);
//! Moonlight wants a Windows virtual-key code "interpreted as keys on a US
//! English layout": a position too, so the table is fixed, and the PC
//! applies its own layout.

use moonlight_sys::ffi;

/// A key's virtual-key code, and whether it is an extended key (0xE0
/// prefix: told apart from its keypad twin, Enter from keypad Enter).
pub fn vk(code: u16) -> Option<(u16, bool)> {
    let plain = |vk: u16| Some((vk, false));
    let extended = |vk: u16| Some((vk, true));
    match code {
        1 => plain(0x1B),                   // Esc
        2..=10 => plain(0x31 + (code - 2)), // 1 to 9
        11 => plain(0x30),                  // 0
        12 => plain(0xBD),                  // - (VK_OEM_MINUS)
        13 => plain(0xBB),                  // = (VK_OEM_PLUS)
        14 => plain(0x08),                  // Backspace
        15 => plain(0x09),                  // Tab
        16..=25 => plain(b"QWERTYUIOP"[usize::from(code - 16)].into()),
        26 => plain(0xDB), // [ (VK_OEM_4)
        27 => plain(0xDD), // ] (VK_OEM_6)
        28 => plain(0x0D), // Enter
        29 => plain(0xA2), // Left Ctrl
        30..=38 => plain(b"ASDFGHJKL"[usize::from(code - 30)].into()),
        39 => plain(0xBA), // ; (VK_OEM_1)
        40 => plain(0xDE), // ' (VK_OEM_7)
        41 => plain(0xC0), // ` (VK_OEM_3)
        42 => plain(0xA0), // Left Shift
        43 => plain(0xDC), // \ (VK_OEM_5)
        44..=50 => plain(b"ZXCVBNM"[usize::from(code - 44)].into()),
        51 => plain(0xBC),                       // ,
        52 => plain(0xBE),                       // .
        53 => plain(0xBF),                       // / (VK_OEM_2)
        54 => plain(0xA1),                       // Right Shift
        55 => plain(0x6A),                       // Keypad *
        56 => plain(0xA4),                       // Left Alt
        57 => plain(0x20),                       // Space
        58 => plain(0x14),                       // Caps Lock
        59..=68 => plain(0x70 + (code - 59)),    // F1 to F10
        69 => plain(0x90),                       // Num Lock
        70 => plain(0x91),                       // Scroll Lock
        71 => plain(0x67),                       // Keypad 7
        72 => plain(0x68),                       // Keypad 8
        73 => plain(0x69),                       // Keypad 9
        74 => plain(0x6D),                       // Keypad -
        75 => plain(0x64),                       // Keypad 4
        76 => plain(0x65),                       // Keypad 5
        77 => plain(0x66),                       // Keypad 6
        78 => plain(0x6B),                       // Keypad +
        79 => plain(0x61),                       // Keypad 1
        80 => plain(0x62),                       // Keypad 2
        81 => plain(0x63),                       // Keypad 3
        82 => plain(0x60),                       // Keypad 0
        83 => plain(0x6E),                       // Keypad .
        86 => plain(0xE2),                       // < > of ISO keyboards (VK_OEM_102)
        87 => plain(0x7A),                       // F11
        88 => plain(0x7B),                       // F12
        96 => extended(0x0D),                    // Keypad Enter
        97 => extended(0xA3),                    // Right Ctrl
        98 => extended(0x6F),                    // Keypad /
        99 => extended(0x2C),                    // Print Screen
        100 => extended(0xA5),                   // Right Alt (AltGr)
        102 => extended(0x24),                   // Home
        103 => extended(0x26),                   // Up
        104 => extended(0x21),                   // Page Up
        105 => extended(0x25),                   // Left
        106 => extended(0x27),                   // Right
        107 => extended(0x23),                   // End
        108 => extended(0x28),                   // Down
        109 => extended(0x22),                   // Page Down
        110 => extended(0x2D),                   // Insert
        111 => extended(0x2E),                   // Delete
        113 => extended(0xAD),                   // Mute
        114 => extended(0xAE),                   // Volume down
        115 => extended(0xAF),                   // Volume up
        119 => plain(0x13),                      // Pause
        121 => plain(0x6C),                      // Keypad , (VK_SEPARATOR)
        125 => extended(0x5B),                   // Left Windows
        126 => extended(0x5C),                   // Right Windows
        127 => extended(0x5D),                   // Menu
        163 => extended(0xB0),                   // Next track
        164 => extended(0xB3),                   // Play/pause
        165 => extended(0xB1),                   // Previous track
        166 => extended(0xB2),                   // Stop
        183..=194 => plain(0x7C + (code - 183)), // F13 to F24
        _ => None,
    }
}

/// The modifiers held, as Moonlight counts them.
#[derive(Debug, Default)]
pub struct Modifiers {
    /// Left and right Shift, Ctrl, Alt, Windows.
    held: [bool; 8],
}

impl Modifiers {
    /// Follow a key; Moonlight's modifier bits after it.
    pub fn key(&mut self, code: u16, pressed: bool) -> u8 {
        if let Some(i) = [42, 54, 29, 97, 56, 100, 125, 126].iter().position(|&c| c == code) {
            self.held[i] = pressed;
        }
        let [ls, rs, lc, rc, la, ra, lw, rw] = self.held;
        let mut bits = 0;
        for (on, bit) in [(ls || rs, ffi::MODIFIER_SHIFT), (lc || rc, ffi::MODIFIER_CTRL), (la || ra, ffi::MODIFIER_ALT), (lw || rw, ffi::MODIFIER_META)] {
            if on {
                bits |= bit;
            }
        }
        bits as u8
    }
}

/// Matte's pointer buttons (`matte_sdk::pointer`) and Moonlight's.
pub const BUTTONS: [(u32, i32); 5] = [
    (matte_sdk::pointer::LEFT, ffi::BUTTON_LEFT as i32),
    (matte_sdk::pointer::MIDDLE, ffi::BUTTON_MIDDLE as i32),
    (matte_sdk::pointer::RIGHT, ffi::BUTTON_RIGHT as i32),
    (matte_sdk::pointer::SIDE, ffi::BUTTON_X1 as i32),
    (matte_sdk::pointer::EXTRA, ffi::BUTTON_X2 as i32),
];

/// The button presses (true) and releases from `before` to `now`, in
/// Moonlight's numbers.
pub fn button_changes(before: u32, now: u32) -> Vec<(i32, bool)> {
    BUTTONS.iter().filter(|(bit, _)| (before ^ now) & bit != 0).map(|&(bit, b)| (b, now & bit != 0)).collect()
}

/// Motion in pieces Moonlight's 16-bit fields hold.
pub fn pieces(mut dx: i32, mut dy: i32) -> Vec<(i16, i16)> {
    let mut out = Vec::new();
    while dx != 0 || dy != 0 {
        let x = dx.clamp(i16::MIN.into(), i16::MAX.into());
        let y = dy.clamp(i16::MIN.into(), i16::MAX.into());
        out.push((x as i16, y as i16));
        dx -= x;
        dy -= y;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_positions_on_a_us_keyboard() {
        // Q, A, Z: where they are on a US keyboard (A on an AZERTY one is
        // Q here, and the PC types what its own layout puts there).
        assert_eq!(vk(16), Some((u16::from(b'Q'), false)));
        assert_eq!(vk(30), Some((u16::from(b'A'), false)));
        assert_eq!(vk(50), Some((u16::from(b'M'), false)));
        assert_eq!(vk(11), Some((0x30, false)));
        assert_eq!(vk(2), Some((0x31, false)));
        assert_eq!(vk(68), Some((0x79, false))); // F10
        assert_eq!(vk(194), Some((0x87, false))); // F24
                                                  // Enter and keypad Enter: the same key code, told apart.
        assert_eq!(vk(28), Some((0x0D, false)));
        assert_eq!(vk(96), Some((0x0D, true)));
        assert_eq!(vk(103), Some((0x26, true)));
        assert_eq!(vk(0x2ff), None);
    }

    #[test]
    fn modifiers_follow_both_sides() {
        let mut m = Modifiers::default();
        assert_eq!(m.key(42, true), ffi::MODIFIER_SHIFT as u8);
        assert_eq!(m.key(97, true), (ffi::MODIFIER_SHIFT | ffi::MODIFIER_CTRL) as u8);
        assert_eq!(m.key(42, false), ffi::MODIFIER_CTRL as u8);
        assert_eq!(m.key(30, true), ffi::MODIFIER_CTRL as u8);
    }

    #[test]
    fn buttons_and_big_motions() {
        use matte_sdk::pointer as p;
        assert_eq!(button_changes(0, p::LEFT | p::RIGHT), [(ffi::BUTTON_LEFT as i32, true), (ffi::BUTTON_RIGHT as i32, true)]);
        assert_eq!(button_changes(p::LEFT, p::SIDE), [(ffi::BUTTON_LEFT as i32, false), (ffi::BUTTON_X1 as i32, true)]);
        assert_eq!(pieces(40000, -3), [(32767, -3), (7233, 0)]);
        assert!(pieces(0, 0).is_empty());
    }
}
