//! What a session writes into the player's pipes (Matte's
//! `docs/apps/game-streaming.md`): the pictures in IVF, each as soon as it
//! is whole; the sound as PCM S16LE in WAV, with 64 KiB of silence first so
//! the player starts at once. No pacing, no buffering: the player shows the
//! newest picture and drops sound that runs ahead.

use std::io::{self, Write};

/// The silence FFmpeg's WAV reader takes before the stream starts.
const WAV_PRIMING: usize = 64 * 1024;

/// IVF's fourcc for each codec a PC sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    fn fourcc(self) -> &'static [u8; 4] {
        match self {
            Codec::H264 => b"H264",
            Codec::Hevc => b"HEVC",
            Codec::Av1 => b"AV01",
        }
    }
}

/// The pictures, in IVF.
pub struct Ivf<W: Write> {
    out: W,
    pictures: u64,
}

impl<W: Write> Ivf<W> {
    /// Its 32-byte header: the codec, the size (the decoder reads the real
    /// one from the stream) and the rate.
    pub fn new(mut out: W, codec: Codec, width: u16, height: u16, fps: u32) -> io::Result<Self> {
        let mut h = [0u8; 32];
        h[0..4].copy_from_slice(b"DKIF");
        h[6..8].copy_from_slice(&32u16.to_le_bytes());
        h[8..12].copy_from_slice(codec.fourcc());
        h[12..14].copy_from_slice(&width.to_le_bytes());
        h[14..16].copy_from_slice(&height.to_le_bytes());
        h[16..20].copy_from_slice(&fps.max(1).to_le_bytes());
        h[20..24].copy_from_slice(&1u32.to_le_bytes());
        out.write_all(&h)?;
        out.flush()?;
        Ok(Ivf { out, pictures: 0 })
    }

    /// One picture, from its parts (all the PC sent for it), in one write:
    /// the player has it whole at once. An error: the stream is over.
    pub fn picture<'a>(&mut self, parts: impl IntoIterator<Item = &'a [u8]> + Clone) -> io::Result<()> {
        let len: usize = parts.clone().into_iter().map(<[u8]>::len).sum();
        let mut frame = Vec::with_capacity(12 + len);
        frame.extend_from_slice(&(len as u32).to_le_bytes());
        frame.extend_from_slice(&self.pictures.to_le_bytes());
        for p in parts {
            frame.extend_from_slice(p);
        }
        self.out.write_all(&frame)?;
        self.pictures += 1;
        Ok(())
    }
}

/// The sound, PCM S16LE in WAV.
pub struct Wav<W: Write> {
    out: W,
    bytes: Vec<u8>,
}

impl<W: Write> Wav<W> {
    /// The header `org.matte.audio.v1` takes, then the silence.
    pub fn new(mut out: W, rate: u32, channels: u16) -> io::Result<Self> {
        let block = channels as u32 * 2;
        let mut h = [0u8; 44];
        h[0..4].copy_from_slice(b"RIFF");
        // Lengths unknown: the most there can be.
        h[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        h[8..16].copy_from_slice(b"WAVEfmt ");
        h[16..20].copy_from_slice(&16u32.to_le_bytes());
        h[20..22].copy_from_slice(&1u16.to_le_bytes());
        h[22..24].copy_from_slice(&channels.to_le_bytes());
        h[24..28].copy_from_slice(&rate.to_le_bytes());
        h[28..32].copy_from_slice(&(rate * block).to_le_bytes());
        h[32..34].copy_from_slice(&(block as u16).to_le_bytes());
        h[34..36].copy_from_slice(&16u16.to_le_bytes());
        h[36..40].copy_from_slice(b"data");
        h[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        out.write_all(&h)?;
        out.write_all(&[0; WAV_PRIMING])?;
        Ok(Wav { out, bytes: Vec::new() })
    }

    /// Interleaved samples, written at once. An error: the stream is over.
    pub fn samples(&mut self, pcm: &[i16]) -> io::Result<()> {
        self.bytes.clear();
        self.bytes.extend(pcm.iter().flat_map(|s| s.to_le_bytes()));
        self.out.write_all(&self.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ivf_header_then_whole_pictures() {
        let mut ivf = Ivf::new(Vec::new(), Codec::Hevc, 1920, 1080, 60).unwrap();
        ivf.picture([&[0, 0, 0, 1, 0x40][..], &[0, 0, 1, 0x26, 7]]).unwrap();
        ivf.picture([&[9u8][..]]).unwrap();
        let out = ivf.out;
        assert_eq!(&out[0..4], b"DKIF");
        assert_eq!(&out[8..12], b"HEVC");
        assert_eq!(u16::from_le_bytes([out[12], out[13]]), 1920);
        assert_eq!(u32::from_le_bytes(out[16..20].try_into().unwrap()), 60);
        // The first picture: 10 bytes, number 0, its parts together.
        assert_eq!(u32::from_le_bytes(out[32..36].try_into().unwrap()), 10);
        assert_eq!(u64::from_le_bytes(out[36..44].try_into().unwrap()), 0);
        assert_eq!(&out[44..54], &[0, 0, 0, 1, 0x40, 0, 0, 1, 0x26, 7]);
        assert_eq!(u64::from_le_bytes(out[58..66].try_into().unwrap()), 1);
        assert_eq!(out.len(), 32 + 12 + 10 + 12 + 1);
    }

    #[test]
    fn wav_header_silence_then_samples() {
        let mut wav = Wav::new(Vec::new(), 48_000, 2).unwrap();
        wav.samples(&[1, -2]).unwrap();
        let out = wav.out;
        assert_eq!(&out[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(out[24..28].try_into().unwrap()), 48_000);
        assert_eq!(u16::from_le_bytes([out[22], out[23]]), 2);
        assert!(out[44..44 + WAV_PRIMING].iter().all(|b| *b == 0));
        assert_eq!(&out[44 + WAV_PRIMING..], &[1, 0, 0xFE, 0xFF]);
    }
}
