//! Moving the focus. The remote sends actions; the controllers don't: the
//! app has them in full (`input.gamepad`), so outside a game their D-pad,
//! left stick and buttons are turned into the same actions here, with the
//! repeat a held key has.

use crate::system::Action;
use matte_sdk::{axes, buttons};
use std::collections::HashMap;
use std::time::Duration;

/// A held direction repeats after this...
const REPEAT_DELAY: Duration = Duration::from_millis(400);
/// ...then this often.
const REPEAT_EVERY: Duration = Duration::from_millis(110);
/// The left stick counts as a direction past this, until it falls back
/// under `STICK_OFF`: no flicker at the edge.
const STICK_ON: i32 = 20_000;
const STICK_OFF: i32 = 12_000;

/// A controller's state, as far as moving the focus goes.
#[derive(Default)]
struct PadState {
    buttons: u32,
    /// The direction held, and when it acts next.
    held: Option<(Action, Duration)>,
}

/// The controllers outside a game.
#[derive(Default)]
pub struct Pads(HashMap<u64, PadState>);

impl Pads {
    /// A controller's new state at `now`: the actions it means.
    pub fn update(&mut self, pad: u64, now_buttons: u32, axes: &[i16; 6], now: Duration) -> Vec<Action> {
        let state = self.0.entry(pad).or_default();
        let pressed = now_buttons & !state.buttons;
        state.buttons = now_buttons;
        let mut out = Vec::new();
        if pressed & buttons::SOUTH != 0 {
            out.push(Action::Ok);
        }
        if pressed & (buttons::EAST | buttons::BACK) != 0 {
            out.push(Action::Back);
        }
        let held = state.held.map(|(a, _)| a);
        let dir = direction(now_buttons, axes, held);
        if dir != held {
            state.held = dir.map(|a| (a, now + REPEAT_DELAY));
            out.extend(dir);
        }
        out
    }

    /// Time went by: the held directions that repeat.
    pub fn tick(&mut self, now: Duration) -> Vec<Action> {
        let mut out = Vec::new();
        for state in self.0.values_mut() {
            if let Some((a, at)) = &mut state.held {
                if now >= *at {
                    out.push(*a);
                    *at = now + REPEAT_EVERY;
                }
            }
        }
        out
    }

    /// A direction is held somewhere: [`tick`](Self::tick) is worth calling.
    pub fn holding(&self) -> bool {
        self.0.values().any(|s| s.held.is_some())
    }

    pub fn remove(&mut self, pad: u64) {
        self.0.remove(&pad);
    }
}

/// The direction a controller holds, D-pad first. `held`: the one it held,
/// which the stick keeps until it is well back.
fn direction(b: u32, a: &[i16; 6], held: Option<Action>) -> Option<Action> {
    for (bit, action) in [(buttons::UP, Action::Up), (buttons::DOWN, Action::Down), (buttons::LEFT, Action::Left), (buttons::RIGHT, Action::Right)] {
        if b & bit != 0 {
            return Some(action);
        }
    }
    let (x, y) = (a[axes::LEFT_X] as i32, a[axes::LEFT_Y] as i32);
    let past = |v: i32, action: Action| v.abs() > if held == Some(action) { STICK_OFF } else { STICK_ON };
    // The axis pushed furthest wins: a diagonal is one direction.
    let candidates = if x.abs() >= y.abs() {
        [(x, Action::Left, Action::Right), (y, Action::Up, Action::Down)]
    } else {
        [(y, Action::Up, Action::Down), (x, Action::Left, Action::Right)]
    };
    candidates.into_iter().find_map(|(v, neg, pos)| {
        let action = if v < 0 { neg } else { pos };
        past(v, action).then_some(action)
    })
}

/// The focus in a grid of `count` items, `columns` wide, after `action`;
/// `None`: it doesn't move (an edge).
pub fn grid(focus: usize, count: usize, columns: usize, action: Action) -> Option<usize> {
    let (row, col) = (focus / columns, focus % columns);
    match action {
        Action::Left if col > 0 => Some(focus - 1),
        Action::Right if col + 1 < columns && focus + 1 < count => Some(focus + 1),
        Action::Up if row > 0 => Some(focus - columns),
        // To the item below, or the last one if the next row is shorter.
        Action::Down if (row + 1) * columns < count => Some((focus + columns).min(count - 1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REST: [i16; 6] = [0; 6];
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn buttons_act_once_per_press() {
        let mut p = Pads::default();
        assert_eq!(p.update(1, buttons::SOUTH, &REST, ms(0)), vec![Action::Ok]);
        assert_eq!(p.update(1, buttons::SOUTH | buttons::NORTH, &REST, ms(10)), vec![]);
        assert_eq!(p.update(1, 0, &REST, ms(20)), vec![]);
        assert_eq!(p.update(1, buttons::EAST, &REST, ms(30)), vec![Action::Back]);
        assert_eq!(p.update(1, buttons::BACK, &REST, ms(40)), vec![Action::Back]);
        // Another controller is another state.
        assert_eq!(p.update(2, buttons::SOUTH, &REST, ms(50)), vec![Action::Ok]);
        assert!(!p.holding());
    }

    #[test]
    fn a_held_direction_repeats() {
        let mut p = Pads::default();
        assert_eq!(p.update(1, buttons::DOWN, &REST, ms(0)), vec![Action::Down]);
        assert!(p.holding());
        assert_eq!(p.tick(ms(300)), vec![]);
        assert_eq!(p.tick(ms(400)), vec![Action::Down]);
        assert_eq!(p.tick(ms(450)), vec![]);
        assert_eq!(p.tick(ms(510)), vec![Action::Down]);
        // Another direction starts over; letting go stops.
        assert_eq!(p.update(1, buttons::LEFT, &REST, ms(520)), vec![Action::Left]);
        assert_eq!(p.tick(ms(700)), vec![]);
        assert_eq!(p.update(1, 0, &REST, ms(710)), vec![]);
        assert!(!p.holding());
        assert_eq!(p.tick(ms(2000)), vec![]);
    }

    #[test]
    fn the_stick_moves_too_without_flicker() {
        let mut p = Pads::default();
        let stick = |x: i16, y: i16| [x, y, 0, 0, 0, 0];
        assert_eq!(p.update(1, 0, &stick(0, 15_000), ms(0)), vec![], "not far enough");
        assert_eq!(p.update(1, 0, &stick(3_000, 25_000), ms(10)), vec![Action::Down]);
        assert_eq!(p.update(1, 0, &stick(0, 14_000), ms(20)), vec![], "still held");
        assert_eq!(p.update(1, 0, &stick(0, 9_000), ms(30)), vec![]);
        assert!(!p.holding());
        assert_eq!(p.update(1, 0, &stick(-30_000, 21_000), ms(40)), vec![Action::Left], "the furthest axis");
        // The D-pad wins over the stick.
        assert_eq!(p.update(1, buttons::UP, &stick(-30_000, 0), ms(50)), vec![Action::Up]);
    }

    #[test]
    fn a_grid() {
        // 6 columns, 8 items: a full row, then 2.
        let g = |f, a| grid(f, 8, 6, a);
        assert_eq!(g(0, Action::Right), Some(1));
        assert_eq!(g(0, Action::Left), None);
        assert_eq!(g(5, Action::Right), None, "the row's end");
        assert_eq!(g(7, Action::Right), None, "the last item");
        assert_eq!(g(1, Action::Down), Some(7));
        assert_eq!(g(4, Action::Down), Some(7), "the shorter row's last");
        assert_eq!(g(7, Action::Down), None);
        assert_eq!(g(7, Action::Up), Some(1));
        assert_eq!(g(3, Action::Up), None);
        assert_eq!(grid(2, 3, 6, Action::Down), None, "a single row");
    }
}
