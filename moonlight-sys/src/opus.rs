//! libopus (built by build.rs): the multistream decoder the PC's sound
//! needs, and nothing else. The three functions are declared here rather
//! than generated: libopus's API is stable.

use std::ffi::{c_int, c_uchar};

#[repr(C)]
struct OpusMSDecoder {
    _private: [u8; 0],
}

extern "C" {
    fn opus_multistream_decoder_create(
        fs: i32,
        channels: c_int,
        streams: c_int,
        coupled_streams: c_int,
        mapping: *const c_uchar,
        error: *mut c_int,
    ) -> *mut OpusMSDecoder;
    fn opus_multistream_decode(st: *mut OpusMSDecoder, data: *const c_uchar, len: i32, pcm: *mut i16, frame_size: c_int, decode_fec: c_int) -> c_int;
    fn opus_multistream_decoder_destroy(st: *mut OpusMSDecoder);
}

/// What the PC says of its sound (`OPUS_MULTISTREAM_CONFIGURATION`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpusConfig {
    pub sample_rate: u32,
    pub channels: usize,
    pub streams: u32,
    pub coupled_streams: u32,
    /// Samples per channel in a packet.
    pub samples_per_frame: usize,
    pub mapping: [u8; 8],
}

/// Decodes the PC's Opus packets into interleaved S16 samples.
pub struct MultistreamDecoder {
    raw: *mut OpusMSDecoder,
    config: OpusConfig,
}

// SAFETY: the decoder is plain memory, used from one thread at a time
// (`&mut self`).
unsafe impl Send for MultistreamDecoder {}

impl MultistreamDecoder {
    /// An error: libopus refused the configuration (its error code).
    pub fn new(config: OpusConfig) -> Result<MultistreamDecoder, i32> {
        if config.channels == 0 || config.channels > config.mapping.len() {
            return Err(-1);
        }
        let mut error = 0;
        // SAFETY: the mapping has `channels` entries (checked above); the
        // result is checked, and freed in Drop.
        let raw = unsafe {
            opus_multistream_decoder_create(
                config.sample_rate as i32,
                config.channels as c_int,
                config.streams as c_int,
                config.coupled_streams as c_int,
                config.mapping.as_ptr(),
                &mut error,
            )
        };
        if raw.is_null() || error != 0 {
            return Err(error);
        }
        Ok(MultistreamDecoder { raw, config })
    }

    pub fn config(&self) -> &OpusConfig {
        &self.config
    }

    /// One packet; `None` for a lost one (libopus fills the gap). The
    /// samples, interleaved, or libopus's error code.
    pub fn decode(&mut self, packet: Option<&[u8]>, out: &mut Vec<i16>) -> Result<(), i32> {
        let frame = self.config.samples_per_frame;
        out.resize(frame * self.config.channels, 0);
        let (data, len) = match packet {
            Some(p) => (p.as_ptr(), p.len() as i32),
            None => (std::ptr::null(), 0),
        };
        // SAFETY: `out` holds `frame` samples per channel; `data` is `len`
        // bytes, or null for a lost packet.
        let n = unsafe { opus_multistream_decode(self.raw, data, len, out.as_mut_ptr(), frame as c_int, 0) };
        if n < 0 {
            out.clear();
            return Err(n);
        }
        out.truncate(n as usize * self.config.channels);
        Ok(())
    }
}

impl Drop for MultistreamDecoder {
    fn drop(&mut self) {
        // SAFETY: made by opus_multistream_decoder_create, freed once.
        unsafe { opus_multistream_decoder_destroy(self.raw) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEREO: OpusConfig =
        OpusConfig { sample_rate: 48_000, channels: 2, streams: 1, coupled_streams: 1, samples_per_frame: 240, mapping: [0, 1, 0, 0, 0, 0, 0, 0] };

    #[repr(C)]
    struct OpusEncoder {
        _private: [u8; 0],
    }

    extern "C" {
        fn opus_encoder_create(fs: i32, channels: c_int, application: c_int, error: *mut c_int) -> *mut OpusEncoder;
        fn opus_encode(st: *mut OpusEncoder, pcm: *const i16, frame_size: c_int, data: *mut c_uchar, max: i32) -> i32;
        fn opus_encoder_destroy(st: *mut OpusEncoder);
    }

    /// A 5 ms packet of a 1 kHz tone, stereo: with one coupled stream, a
    /// multistream packet is a plain Opus packet.
    fn tone_packets(n: usize) -> Vec<Vec<u8>> {
        let mut error = 0;
        // SAFETY: checked, freed below; buffers sized for the calls.
        unsafe {
            let enc = opus_encoder_create(48_000, 2, 2049, &mut error);
            assert!(!enc.is_null() && error == 0);
            let packets = (0..n)
                .map(|k| {
                    let pcm: Vec<i16> = (0..240)
                        .flat_map(|i| {
                            let t = (k * 240 + i) as f32 / 48_000.0;
                            let s = ((t * 1000.0 * std::f32::consts::TAU).sin() * 10_000.0) as i16;
                            [s, s]
                        })
                        .collect();
                    let mut out = vec![0u8; 1500];
                    let len = opus_encode(enc, pcm.as_ptr(), 240, out.as_mut_ptr(), out.len() as i32);
                    assert!(len > 0, "opus_encode: {len}");
                    out.truncate(len as usize);
                    out
                })
                .collect();
            opus_encoder_destroy(enc);
            packets
        }
    }

    #[test]
    fn packets_are_decoded_and_a_lost_one_filled() {
        let mut d = MultistreamDecoder::new(STEREO).expect("a stereo decoder");
        let mut pcm = Vec::new();
        let mut loudest = 0;
        for p in tone_packets(20) {
            d.decode(Some(&p), &mut pcm).unwrap();
            assert_eq!(pcm.len(), 240 * 2);
            loudest = loudest.max(pcm.iter().map(|s| s.unsigned_abs()).max().unwrap());
        }
        assert!(loudest > 3_000, "the tone comes out ({loudest})");
        d.decode(None, &mut pcm).unwrap();
        assert_eq!(pcm.len(), 240 * 2);
        assert!(d.decode(Some(&[0xFF; 3]), &mut pcm).is_err());
    }

    #[test]
    fn a_configuration_libopus_refuses() {
        assert!(MultistreamDecoder::new(OpusConfig { channels: 9, ..STEREO }).is_err());
        assert!(MultistreamDecoder::new(OpusConfig { sample_rate: 44_100, ..STEREO }).is_err());
    }
}
