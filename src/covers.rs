//! The games' covers: asked of the PC once, kept in `/cache/covers`, and
//! made the size of a tile before the UI gets them (the software renderer
//! would scale them at every frame otherwise).

use crate::backend::{Host, StreamBackend};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::path::{Path, PathBuf};

/// A tile's picture, in pixels: 3:4, as Sunshine's and GameStream's box
/// art. The same as `ui/games.slint`'s.
pub const WIDTH: u32 = 208;
pub const HEIGHT: u32 = 277;

/// A cover ready for the UI thread (a `slint::Image` is made there).
pub type Cover = SharedPixelBuffer<Rgba8Pixel>;

fn path(cache: &Path, host: &str, game: u32) -> PathBuf {
    // The PC's id is its own: anything but a plain name is kept out of a path.
    let host: String = host.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    cache.join("covers").join(host).join(format!("{game}.png"))
}

/// A forgotten PC's covers go too.
pub fn forget(cache: &Path, host: &str) {
    if let Some(dir) = path(cache, host, 0).parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The cover of `game`, from the cache or the PC. `None`: it has none,
/// or it doesn't load (the tile shows the game's name).
pub fn load(cache: &Path, backend: &dyn StreamBackend, host: &Host, game: u32) -> Option<Cover> {
    let file = path(cache, &host.id, game);
    let raw = match std::fs::read(&file) {
        Ok(raw) => raw,
        Err(_) => {
            let raw = backend.cover(host, game).map_err(|e| log::info!("stream: game {game}'s cover: {e}")).ok()?;
            // Best effort: without the cache it is asked again next time.
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&file, &raw));
            }
            raw
        }
    };
    let picture = match image::load_from_memory(&raw) {
        Ok(p) => p,
        Err(e) => {
            log::info!("stream: game {game}'s cover: {e}");
            let _ = std::fs::remove_file(&file);
            return None;
        }
    };
    let fitted = picture.resize_to_fill(WIDTH, HEIGHT, image::imageops::FilterType::Triangle).into_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(fitted.as_raw(), WIDTH, HEIGHT))
}

/// The cover as the PC gave it (bigger than a tile), once it's been asked.
pub fn original(cache: &Path, host: &str, game: u32) -> Option<Vec<u8>> {
    std::fs::read(path(cache, host, game)).ok()
}

/// A picture cut to fill `width` x `height` exactly: the UI shows it at
/// its own size (scaled by the software renderer, it would be blocky).
pub fn fitted(raw: &[u8], width: u32, height: u32) -> Option<Cover> {
    let picture = image::load_from_memory(raw).map_err(|e| log::info!("stream: a picture: {e}")).ok()?;
    let fitted = picture.resize_to_fill(width, height, filter(picture.width(), width)).into_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(fitted.as_raw(), width, height))
}

/// The sharpest filter, but for a picture made half its size or less (a
/// store's 3840 pixel wide one): there the plain one looks the same and
/// takes half the time.
fn filter(from: u32, to: u32) -> image::imageops::FilterType {
    if from >= 2 * to {
        image::imageops::FilterType::Triangle
    } else {
        image::imageops::FilterType::CatmullRom
    }
}

/// A picture made to fit in `width` x `height`, whole (a screenshot shown
/// full screen): its own proportions kept.
pub fn contained(raw: &[u8], width: u32, height: u32) -> Option<Cover> {
    let picture = image::load_from_memory(raw).map_err(|e| log::info!("stream: a picture: {e}")).ok()?;
    let fitted = picture.resize(width, height, filter(picture.width(), width)).into_rgba8();
    let (w, h) = fitted.dimensions();
    Some(SharedPixelBuffer::clone_from_slice(fitted.as_raw(), w, h))
}

/// A picture as a backdrop of `width` x `height`: cut to it, blurred (at a
/// tenth of the size, then enlarged smoothly: soft, never blocky).
pub fn blurred(raw: &[u8], width: u32, height: u32) -> Option<Cover> {
    let picture = image::load_from_memory(raw).map_err(|e| log::info!("stream: a picture: {e}")).ok()?;
    let small = picture.resize_to_fill(width / 10, height / 10, image::imageops::FilterType::Triangle).into_rgba8();
    let soft = image::imageops::blur(&small, 2.5);
    let big = image::imageops::resize(&soft, width, height, image::imageops::FilterType::Triangle);
    Some(SharedPixelBuffer::clone_from_slice(big.as_raw(), width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Cancel, Discovery, Error, Game};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A PC with one cover, which counts how often it is asked.
    #[derive(Default)]
    struct OneCover(AtomicU32);

    impl StreamBackend for OneCover {
        fn probe(&self, _: &str, _: &[Host]) -> Result<Host, Error> {
            unreachable!()
        }
        fn discover(&self, _: std::sync::mpsc::Sender<String>) -> Result<Discovery, Error> {
            unreachable!()
        }
        fn pairing_pin(&self) -> String {
            unreachable!()
        }
        fn pair(&self, _: &Host, _: &str, _: &Cancel) -> Result<Host, Error> {
            unreachable!()
        }
        fn games(&self, _: &Host) -> Result<Vec<Game>, Error> {
            unreachable!()
        }
        fn cover(&self, _: &Host, game: u32) -> Result<Vec<u8>, Error> {
            self.0.fetch_add(1, Ordering::SeqCst);
            match game {
                1 => {
                    let mut png = Vec::new();
                    image::RgbImage::from_pixel(600, 800, image::Rgb([200, 40, 40]))
                        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                        .unwrap();
                    Ok(png)
                }
                2 => Ok(b"not a picture".to_vec()),
                _ => Err(Error::Refused(404, String::new())),
            }
        }
        fn forget(&self, _: &Host) -> Result<(), Error> {
            unreachable!()
        }
        fn start(
            &self,
            _: &Host,
            _: u32,
            _: &crate::settings::StreamConfig,
            _: crate::backend::Sinks,
            _: std::sync::mpsc::Sender<crate::backend::SessionEvent>,
            _: &Cancel,
        ) -> Result<Box<dyn crate::backend::Session>, Error> {
            unreachable!()
        }
        fn quit(&self, _: &Host) -> Result<(), Error> {
            unreachable!()
        }
        fn wake(&self, _: &Host) -> Result<(), Error> {
            unreachable!()
        }
    }

    #[test]
    fn covers_are_fitted_and_kept() {
        let cache = std::env::temp_dir().join(format!("matte-stream-covers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let pc = OneCover::default();
        let host = Host { id: "../PC 1".into(), ..Default::default() };
        let cover = load(&cache, &pc, &host, 1).expect("a cover");
        assert_eq!((cover.width(), cover.height()), (WIDTH, HEIGHT));
        assert_eq!(cover.as_slice()[0], Rgba8Pixel { r: 200, g: 40, b: 40, a: 255 });
        assert!(cache.join("covers/___PC_1/1.png").is_file(), "kept, under a plain name");
        assert!(load(&cache, &pc, &host, 1).is_some());
        assert_eq!(pc.0.load(Ordering::SeqCst), 1, "the second time from the cache");
        assert!(load(&cache, &pc, &host, 2).is_none());
        assert!(!cache.join("covers/___PC_1/2.png").exists(), "a broken one isn't kept");
        assert!(load(&cache, &pc, &host, 3).is_none());
        let _ = std::fs::remove_dir_all(&cache);
    }
}
