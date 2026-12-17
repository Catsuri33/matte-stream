//! How the app asks a PC to stream: the picture's size, its frame rate, the
//! bit rate and the video codec; and whether its statistics show over the
//! game. Chosen on the Settings screen, kept in `/data/settings.json`, used
//! for every game.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolution {
    #[serde(rename = "720p")]
    P720,
    #[default]
    #[serde(rename = "1080p")]
    P1080,
    #[serde(rename = "1440p")]
    P1440,
    #[serde(rename = "2160p")]
    P2160,
}

impl Resolution {
    pub const ALL: [Resolution; 4] = [Resolution::P720, Resolution::P1080, Resolution::P1440, Resolution::P2160];

    pub fn size(self) -> (u32, u32) {
        match self {
            Resolution::P720 => (1280, 720),
            Resolution::P1080 => (1920, 1080),
            Resolution::P1440 => (2560, 1440),
            Resolution::P2160 => (3840, 2160),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Resolution::P720 => "720p",
            Resolution::P1080 => "1080p",
            Resolution::P1440 => "1440p",
            Resolution::P2160 => "4K",
        }
    }

    /// Moonlight's own default at 60 frames a second, in kb/s.
    fn bitrate_at_60(self) -> u32 {
        match self {
            Resolution::P720 => 10_000,
            Resolution::P1080 => 20_000,
            Resolution::P1440 => 40_000,
            Resolution::P2160 => 80_000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    /// Every PC encodes it and every box decodes it.
    #[default]
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub const ALL: [Codec; 3] = [Codec::H264, Codec::Hevc, Codec::Av1];

    pub fn label(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC (H.265)",
            Codec::Av1 => "AV1",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Codec::H264 => "Plays everywhere. The safe choice.",
            Codec::Hevc => "A sharper picture for the same bit rate, if the PC's graphics card and this box both handle it.",
            Codec::Av1 => "Sharper still, with recent graphics cards and boxes only.",
        }
    }
}

pub const FRAME_RATES: [u32; 3] = [30, 60, 120];
/// The bit rates offered, in Mb/s.
pub const BITRATES: [u32; 10] = [5, 10, 15, 20, 30, 40, 50, 60, 70, 80];
const MAX_BITRATE: u32 = 80_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamConfig {
    pub resolution: Resolution,
    pub fps: u32,
    /// In kb/s; `None`: chosen from the resolution and the frame rate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    pub codec: Codec,
    /// The stream's statistics over the game (what it receives, the time
    /// each step takes): to see where it lags.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stats: bool,
}

impl Default for StreamConfig {
    fn default() -> Self {
        StreamConfig { resolution: Resolution::default(), fps: 60, bitrate_kbps: None, codec: Codec::default(), stats: false }
    }
}

impl StreamConfig {
    /// The bit rate to ask for, in kb/s.
    pub fn bitrate(&self) -> u32 {
        self.bitrate_kbps.unwrap_or_else(|| self.automatic_bitrate())
    }

    /// Moonlight's rule of thumb: its 60 fps figure, halved at 30, half as
    /// much again at 120; never past what the screen offers.
    fn automatic_bitrate(&self) -> u32 {
        let base = self.resolution.bitrate_at_60();
        let b = match self.fps {
            f if f <= 30 => base / 2,
            f if f <= 60 => base,
            _ => base * 3 / 2,
        };
        b.min(MAX_BITRATE)
    }

    /// For the PCs' screen: "1080p · 60 fps".
    pub fn summary(&self) -> String {
        format!("{} · {} fps", self.resolution.label(), self.fps)
    }

    /// One read back from a file: a frame rate it no longer offers is the
    /// default.
    fn checked(mut self) -> Self {
        if !FRAME_RATES.contains(&self.fps) {
            self.fps = StreamConfig::default().fps;
        }
        self.bitrate_kbps = self.bitrate_kbps.map(|b| b.clamp(BITRATES[0] * 1000, MAX_BITRATE));
        self
    }
}

/// One row of the Settings screen: what it shows, and its options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Resolution,
    FrameRate,
    Bitrate,
    Codec,
    Stats,
}

/// One option of a setting.
pub struct Choice {
    pub label: String,
    pub description: String,
}

impl Setting {
    pub const ALL: [Setting; 5] = [Setting::Resolution, Setting::FrameRate, Setting::Bitrate, Setting::Codec, Setting::Stats];

    pub fn label(self) -> &'static str {
        match self {
            Setting::Resolution => "Resolution",
            Setting::FrameRate => "Frame rate",
            Setting::Bitrate => "Bit rate",
            Setting::Codec => "Video codec",
            Setting::Stats => "Statistics",
        }
    }

    pub fn intro(self) -> &'static str {
        match self {
            Setting::Resolution => "The size of the picture the PC sends. Past the TV's own, it only costs bandwidth.",
            Setting::FrameRate => "Pictures a second. 120 needs a TV that shows them, and a PC that renders them.",
            Setting::Bitrate => "How much the picture may take of the network. Higher is sharper, until the network can't keep up: then the picture stutters.",
            Setting::Codec => "How the picture is compressed. The PC and this box both need to handle it.",
            Setting::Stats => "What the stream does, over the game: the picture received, the network, and the time each step takes, from the PC to the screen. To see where it lags.",
        }
    }

    pub fn value(self, c: &StreamConfig) -> String {
        match self {
            Setting::Resolution => c.resolution.label().into(),
            Setting::FrameRate => format!("{} fps", c.fps),
            Setting::Bitrate if c.bitrate_kbps.is_none() => format!("Automatic · {}", mbps(c.bitrate())),
            Setting::Bitrate => mbps(c.bitrate()),
            Setting::Codec => c.codec.label().into(),
            Setting::Stats => on_off(c.stats).into(),
        }
    }

    pub fn choices(self, c: &StreamConfig) -> Vec<Choice> {
        let choice = |label: String, description: &str| Choice { label, description: description.into() };
        match self {
            Setting::Resolution => Resolution::ALL.iter().map(|r| choice(r.label().into(), "")).collect(),
            Setting::FrameRate => FRAME_RATES.iter().map(|f| choice(format!("{f} fps"), "")).collect(),
            Setting::Bitrate => {
                let auto = StreamConfig { bitrate_kbps: None, ..*c }.bitrate();
                let mut v = vec![choice(format!("Automatic · {}", mbps(auto)), "Follows the resolution and the frame rate.")];
                v.extend(BITRATES.iter().map(|b| choice(format!("{b} Mb/s"), "")));
                v
            }
            Setting::Codec => Codec::ALL.iter().map(|k| choice(k.label().into(), k.description())).collect(),
            Setting::Stats => vec![choice("Off".into(), ""), choice("On".into(), "At the top right, during the game and its menu.")],
        }
    }

    /// The option in effect.
    pub fn selected(self, c: &StreamConfig) -> usize {
        let pos = |found: Option<usize>| found.unwrap_or(0);
        match self {
            Setting::Resolution => pos(Resolution::ALL.iter().position(|r| *r == c.resolution)),
            Setting::FrameRate => pos(FRAME_RATES.iter().position(|f| *f == c.fps)),
            Setting::Bitrate => c.bitrate_kbps.map_or(0, |b| pos(BITRATES.iter().position(|m| m * 1000 == b).map(|i| i + 1))),
            Setting::Codec => pos(Codec::ALL.iter().position(|k| *k == c.codec)),
            Setting::Stats => usize::from(c.stats),
        }
    }

    /// Choose option `i`.
    pub fn choose(self, c: &mut StreamConfig, i: usize) {
        match self {
            Setting::Resolution => c.resolution = Resolution::ALL.get(i).copied().unwrap_or(c.resolution),
            Setting::FrameRate => c.fps = FRAME_RATES.get(i).copied().unwrap_or(c.fps),
            Setting::Bitrate => c.bitrate_kbps = i.checked_sub(1).and_then(|i| BITRATES.get(i)).map(|m| m * 1000),
            Setting::Codec => c.codec = Codec::ALL.get(i).copied().unwrap_or(c.codec),
            Setting::Stats => c.stats = i == 1,
        }
    }
}

fn on_off(on: bool) -> &'static str {
    if on {
        "On"
    } else {
        "Off"
    }
}

fn mbps(kbps: u32) -> String {
    format!("{} Mb/s", kbps / 1000)
}

const FILE: &str = "settings.json";

pub fn load(dir: &std::path::Path) -> StreamConfig {
    match std::fs::read(dir.join(FILE)) {
        Ok(raw) => serde_json::from_slice::<StreamConfig>(&raw).map(StreamConfig::checked).unwrap_or_else(|e| {
            log::warn!("stream: {FILE}: {e}: the default settings");
            StreamConfig::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => StreamConfig::default(),
        Err(e) => {
            log::warn!("stream: {FILE}: {e}");
            StreamConfig::default()
        }
    }
}

pub fn save(dir: &std::path::Path, c: &StreamConfig) -> std::io::Result<()> {
    crate::store::write_json(dir, FILE, c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_automatic_bitrate_follows_the_picture() {
        let at = |resolution, fps| StreamConfig { resolution, fps, ..Default::default() }.bitrate();
        assert_eq!(at(Resolution::P1080, 60), 20_000);
        assert_eq!(at(Resolution::P720, 30), 5_000);
        assert_eq!(at(Resolution::P1440, 120), 60_000);
        assert_eq!(at(Resolution::P2160, 120), 80_000, "never past the most offered");
        let fixed = StreamConfig { bitrate_kbps: Some(15_000), ..Default::default() };
        assert_eq!(fixed.bitrate(), 15_000);
    }

    #[test]
    fn every_option_chosen_is_the_one_in_effect() {
        for s in Setting::ALL {
            let mut c = StreamConfig::default();
            for i in 0..s.choices(&c).len() {
                s.choose(&mut c, i);
                assert_eq!(s.selected(&c), i, "{s:?} option {i}");
            }
        }
    }

    #[test]
    fn values_for_the_screen() {
        let mut c = StreamConfig::default();
        assert_eq!(Setting::Bitrate.value(&c), "Automatic · 20 Mb/s");
        assert_eq!(c.summary(), "1080p · 60 fps");
        Setting::Bitrate.choose(&mut c, 3);
        assert_eq!(Setting::Bitrate.value(&c), "15 Mb/s");
        Setting::Bitrate.choose(&mut c, 0);
        assert_eq!(c.bitrate_kbps, None);
        assert_eq!(Setting::Resolution.choices(&c)[3].label, "4K");
        assert_eq!(Setting::Stats.value(&c), "Off");
        Setting::Stats.choose(&mut c, 1);
        assert_eq!((Setting::Stats.value(&c), c.stats), ("On".to_string(), true));
    }

    #[test]
    fn kept_and_checked() {
        let dir = std::env::temp_dir().join(format!("matte-stream-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load(&dir), StreamConfig::default());
        let c = StreamConfig { resolution: Resolution::P2160, fps: 120, bitrate_kbps: Some(50_000), codec: Codec::Hevc, stats: true };
        save(&dir, &c).unwrap();
        assert_eq!(load(&dir), c);
        std::fs::write(dir.join(FILE), r#"{"resolution":"720p","fps":75,"bitrate_kbps":900000}"#).unwrap();
        let back = load(&dir);
        assert_eq!((back.resolution, back.fps, back.bitrate_kbps, back.codec), (Resolution::P720, 60, Some(80_000), Codec::H264));
        std::fs::write(dir.join(FILE), "{ broken").unwrap();
        assert_eq!(load(&dir), StreamConfig::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
