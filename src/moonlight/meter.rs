//! The pictures' way through the app, measured (the statistics over the
//! game), and the app catching up when it falls behind.
//!
//! The player shows the newest picture it has decoded and skips the late
//! ones, but it decodes every one: a box (or a VM) that decodes slower than
//! the PC sends falls behind, the pipe fills, and the pictures wait in the
//! library's queue, later and later. Past `LAG_US` of wait, the app refuses
//! the picture (`DR_NEED_IDR`): the library drops the queue, skips to the
//! next key frame and asks the PC for one, and the stream is live again.
//! Never more than once a `CATCH_UP_EVERY_US`: a key frame is big, and a
//! PC asked for them back to back would send nothing else.

/// A picture waiting longer than this once whole: the app is behind.
pub const LAG_US: u64 = 60_000;
/// The least time between two catch-ups.
pub const CATCH_UP_EVERY_US: u64 = 1_000_000;
/// Rates and times are measured over this long.
const WINDOW_US: u64 = 1_000_000;

/// What a second of pictures made.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Window {
    pub fps: f32,
    pub kbps: u32,
    pub host_ms: Option<f32>,
    pub queue_ms: f32,
    pub write_ms: f32,
}

#[derive(Debug, Default)]
pub struct Meter {
    start: Option<u64>,
    frames: u32,
    bytes: u64,
    host_tenths: u64,
    host_frames: u32,
    queue_us: u64,
    write_us: u64,
    /// The last second measured, and when it ended.
    last: Window,
    last_at: u64,
    /// The number of the last picture seen (taken or refused).
    number: Option<i32>,
    /// A catch-up under way: the pictures missing until the next one came
    /// were skipped, not lost.
    catching_up: bool,
    caught_up_at: Option<u64>,
    pub lost: u64,
    pub skipped: u64,
    pub catch_ups: u64,
}

impl Meter {
    /// Whether to refuse picture `number`, whole at `queued_at` and handed
    /// to the app at `now` (the library's clock, µs), to catch up. A key
    /// frame is never refused: it is what catching up waits for.
    pub fn behind(&mut self, now: u64, queued_at: u64, number: i32, key: bool) -> bool {
        if key || now.saturating_sub(queued_at) < LAG_US {
            return false;
        }
        if self.caught_up_at.is_some_and(|at| now.saturating_sub(at) < CATCH_UP_EVERY_US) {
            return false;
        }
        self.caught_up_at = Some(now);
        self.catch_ups += 1;
        self.skipped += 1;
        self.seen(number);
        self.catching_up = true;
        true
    }

    /// Picture `number` handed to the player at `now`: `bytes` long, the PC
    /// took `host_tenths` tenths of a ms for it (0: it doesn't say), it
    /// waited `queue_us` once whole and took `write_us` to write.
    pub fn picture(&mut self, now: u64, number: i32, bytes: usize, host_tenths: u16, queue_us: u64, write_us: u64) {
        let gap = self.seen(number);
        if std::mem::take(&mut self.catching_up) {
            self.skipped += gap;
        } else {
            self.lost += gap;
        }
        let start = *self.start.get_or_insert(now);
        self.frames += 1;
        self.bytes += bytes as u64;
        if host_tenths > 0 {
            self.host_tenths += u64::from(host_tenths);
            self.host_frames += 1;
        }
        self.queue_us += queue_us;
        self.write_us += write_us;
        let span = now.saturating_sub(start);
        if span >= WINDOW_US {
            let n = self.frames.max(1) as f32;
            self.last = Window {
                fps: self.frames as f32 * 1e6 / span as f32,
                kbps: (self.bytes * 8 * 1000 / span) as u32,
                host_ms: (self.host_frames > 0).then(|| self.host_tenths as f32 / 10.0 / self.host_frames as f32),
                queue_ms: self.queue_us as f32 / 1000.0 / n,
                write_ms: self.write_us as f32 / 1000.0 / n,
            };
            self.last_at = now;
            self.start = Some(now);
            self.frames = 0;
            self.bytes = 0;
            self.host_tenths = 0;
            self.host_frames = 0;
            self.queue_us = 0;
            self.write_us = 0;
        }
    }

    /// The last second measured, at `now`: none if no picture came for
    /// two (the stream stalls).
    pub fn window(&self, now: u64) -> Window {
        if now.saturating_sub(self.last_at) > 2 * WINDOW_US {
            return Window::default();
        }
        self.last
    }

    /// Picture `number` seen: how many are missing before it.
    fn seen(&mut self, number: i32) -> u64 {
        let gap = match self.number {
            Some(last) if number > last => (number - last - 1) as u64,
            _ => 0,
        };
        self.number = Some(number);
        gap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_of_pictures() {
        let mut m = Meter::default();
        // 60 pictures of 5 000 bytes, a 60th of a second apart.
        for i in 0..=60u64 {
            m.picture(1_000_000 + i * 16_667, i as i32, 5_000, 42, 1_000, 2_000);
        }
        let w = m.window(2_000_000);
        assert!((w.fps - 61.0).abs() < 0.5, "{w:?}");
        assert!((2_400..=2_450).contains(&w.kbps), "{w:?}");
        assert!(w.host_ms.is_some_and(|ms| (ms - 4.2).abs() < 0.01), "{w:?}");
        assert_eq!((w.queue_ms, w.write_ms), (1.0, 2.0));
        assert_eq!((m.lost, m.skipped, m.catch_ups), (0, 0, 0));
        // Nothing for long: no rate.
        assert_eq!(m.window(5_000_000), Window::default());
    }

    #[test]
    fn pictures_missing_are_lost() {
        let mut m = Meter::default();
        m.picture(0, 1, 10, 0, 0, 0);
        m.picture(10, 4, 10, 0, 0, 0);
        assert_eq!(m.lost, 2);
        // The PC doesn't say: no time for it.
        m.picture(WINDOW_US, 5, 10, 0, 0, 0);
        assert_eq!(m.window(WINDOW_US).host_ms, None);
    }

    #[test]
    fn behind_it_catches_up_on_the_next_key_frame_once_a_second() {
        let mut m = Meter::default();
        m.picture(0, 1, 10, 0, 0, 0);
        // On time: taken.
        assert!(!m.behind(100_000, 90_000, 2, false));
        m.picture(100_000, 2, 10, 0, 10_000, 0);
        // Waited too long: refused, then the key frame after a few the
        // library dropped is taken: skipped, not lost.
        assert!(m.behind(200_000, 100_000, 3, false));
        assert!(!m.behind(300_000, 200_000, 8, true), "a key frame is always taken");
        m.picture(300_000, 8, 10, 0, 0, 0);
        assert_eq!((m.catch_ups, m.skipped, m.lost), (1, 5, 0));
        // Behind again at once: not before a second.
        assert!(!m.behind(400_000, 300_000, 9, false));
        assert!(m.behind(1_300_000, 1_200_000, 10, false));
        assert_eq!(m.catch_ups, 2);
    }
}
