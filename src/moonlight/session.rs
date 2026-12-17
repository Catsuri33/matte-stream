//! A game streamed by moonlight-common-c. The library runs the connection
//! on its own threads and calls back: each picture is written into the
//! player's video pipe as IVF as soon as it is whole, the sound decoded
//! (libopus) and written as WAV, and what the UI must know (started,
//! rumble, ended) goes over a channel. Nothing here touches the UI thread.
//!
//! The library keeps one connection in globals; so does this module: one
//! session at a time, which is all a TV plays.

use super::input;
use super::keyboard::{self, Modifiers};
use super::meter::Meter;
use crate::backend::{Cancel, Error, Session, SessionEvent, Sinks, StreamStats};
use crate::sink::{Codec, Ivf, Wav};
use moonlight_sys::ffi;
use moonlight_sys::opus::{MultistreamDecoder, OpusConfig};
use std::ffi::{c_char, c_int, c_ushort, c_void, CString};
use std::fs::File;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard};

/// The PC, as the connection needs it.
pub struct Server {
    /// Its name or address, without the port.
    pub address: String,
    pub app_version: String,
    pub gfe_version: String,
    /// From `/launch` or `/resume`.
    pub rtsp_url: Option<String>,
    /// `SCM_*`: the codecs it encodes.
    pub codecs: u32,
}

/// The stream asked for.
pub struct Stream {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    /// `VIDEO_FORMAT_*` this TV takes: the library picks the best the PC
    /// has.
    pub formats: u32,
    /// The controllers' input key and IV, as given to `/launch`.
    pub key: [u8; 16],
    pub iv: [u8; 16],
}

/// Moonlight's usual packet size on a local network.
const PACKET_SIZE: c_int = 1392;
/// `MAKE_AUDIO_CONFIGURATION(2, 0x3)`: stereo.
const STEREO: c_int = (0x3 << 16) | (2 << 8) | 0xCA;

struct Video {
    /// Until the library says the codec and size: then the IVF writer.
    pipe: Option<File>,
    ivf: Option<Ivf<File>>,
}

struct Audio {
    pipe: Option<File>,
    wav: Option<Wav<File>>,
    decoder: Option<MultistreamDecoder>,
    pcm: Vec<i16>,
}

static VIDEO: Mutex<Option<Video>> = Mutex::new(None);
static AUDIO: Mutex<Option<Audio>> = Mutex::new(None);
static EVENTS: Mutex<Option<Sender<SessionEvent>>> = Mutex::new(None);
/// Why the connection didn't start: the stage that failed.
static FAILURE: Mutex<Option<String>> = Mutex::new(None);
/// A session is under way.
static ACTIVE: Mutex<bool> = Mutex::new(false);
/// What the stream does, measured (`Meter`), and what it is: apart from
/// `VIDEO`, which a write into the pipe holds as long as it blocks (the
/// player paused): the statistics never wait on it.
static MEASURED: Mutex<Option<Measured>> = Mutex::new(None);

#[derive(Default)]
struct Measured {
    meter: Meter,
    video: String,
    audio: String,
}

/// A lock, even if a callback panicked holding it (it can't unwind into C
/// anyway: the release build aborts).
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn tell(e: SessionEvent) {
    if let Some(tx) = lock(&EVENTS).as_ref() {
        let _ = tx.send(e);
    }
}

fn clear() {
    *lock(&VIDEO) = None;
    *lock(&MEASURED) = None;
    *lock(&AUDIO) = None;
    *lock(&EVENTS) = None;
}

unsafe extern "C" fn video_setup(format: c_int, width: c_int, height: c_int, rate: c_int, _ctx: *mut c_void, _flags: c_int) -> c_int {
    let f = format as u32;
    let codec = if f & ffi::VIDEO_FORMAT_MASK_H264 != 0 {
        Codec::H264
    } else if f & ffi::VIDEO_FORMAT_MASK_H265 != 0 {
        Codec::Hevc
    } else if f & ffi::VIDEO_FORMAT_MASK_AV1 != 0 {
        Codec::Av1
    } else {
        log::error!("stream: video format {format:#x}: not one the player takes");
        return -1;
    };
    log::info!("stream: {codec:?}, {width}x{height} at {rate} fps");
    if let Some(m) = lock(&MEASURED).as_mut() {
        let name = match codec {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
        };
        m.video = format!("{name} · {width}×{height} · {rate} fps");
    }
    let mut v = lock(&VIDEO);
    let Some(v) = v.as_mut() else { return -1 };
    let Some(pipe) = v.pipe.take() else { return -1 };
    match Ivf::new(pipe, codec, width as u16, height as u16, rate as u32) {
        Ok(ivf) => {
            v.ivf = Some(ivf);
            0
        }
        Err(e) => {
            log::error!("stream: the video pipe: {e}");
            -1
        }
    }
}

unsafe extern "C" fn video_submit(unit: ffi::PDECODE_UNIT) -> c_int {
    // SAFETY: the library hands a valid unit whose buffers live through the
    // call.
    let unit = unsafe { &*unit };
    // SAFETY: a plain call, the library's own clock (its units' times).
    let now = unsafe { ffi::LiGetMicroseconds() };
    let key = unit.frameType == ffi::FRAME_TYPE_IDR as c_int;
    let queued = now.saturating_sub(unit.enqueueTimeUs);
    // Behind: refused, the library skips to the next key frame and asks
    // the PC for one (`meter`).
    let behind = lock(&MEASURED).as_mut().is_some_and(|m| m.meter.behind(now, unit.enqueueTimeUs, unit.frameNumber, key));
    if behind {
        log::info!("stream: {} ms behind: on to the next key frame", queued / 1000);
        return ffi::DR_NEED_IDR;
    }
    let mut parts: Vec<&[u8]> = Vec::new();
    let mut entry = unit.bufferList;
    while !entry.is_null() {
        // SAFETY: a list the library made: each entry valid, `length` bytes.
        let e = unsafe { &*entry };
        parts.push(unsafe { std::slice::from_raw_parts(e.data as *const u8, e.length.max(0) as usize) });
        entry = e.next;
    }
    let mut v = lock(&VIDEO);
    let Some(v) = v.as_mut() else { return ffi::DR_OK as c_int };
    if let Some(ivf) = v.ivf.as_mut() {
        let writing = std::time::Instant::now();
        if let Err(e) = ivf.picture(parts.iter().copied()) {
            // The player closed it: the stream is over.
            log::info!("stream: the video pipe: {e}");
            v.ivf = None;
            tell(SessionEvent::Ended(Some("the picture stopped".into())));
        }
        let written = writing.elapsed().as_micros() as u64;
        if let Some(m) = lock(&MEASURED).as_mut() {
            m.meter.picture(now, unit.frameNumber, unit.fullLength.max(0) as usize, unit.frameHostProcessingLatency, queued, written);
        }
    }
    ffi::DR_OK as c_int
}

unsafe extern "C" fn audio_init(_config: c_int, opus: ffi::POPUS_MULTISTREAM_CONFIGURATION, _ctx: *mut c_void, _flags: c_int) -> c_int {
    // SAFETY: the library's configuration, valid through the call.
    let o = unsafe { &*opus };
    let config = OpusConfig {
        sample_rate: o.sampleRate as u32,
        channels: o.channelCount.max(0) as usize,
        streams: o.streams as u32,
        coupled_streams: o.coupledStreams as u32,
        samples_per_frame: o.samplesPerFrame.max(0) as usize,
        mapping: o.mapping,
    };
    let mut a = lock(&AUDIO);
    let Some(a) = a.as_mut() else { return -1 };
    let decoder = match MultistreamDecoder::new(config) {
        Ok(d) => d,
        Err(e) => {
            log::error!("stream: libopus refused {config:?} ({e})");
            return -1;
        }
    };
    if let Some(m) = lock(&MEASURED).as_mut() {
        let channels = match config.channels {
            1 => "mono".to_string(),
            2 => "stereo".to_string(),
            n => format!("{n} channels"),
        };
        m.audio = format!("Opus · {} kHz · {channels}", config.sample_rate / 1000);
    }
    let Some(pipe) = a.pipe.take() else { return -1 };
    match Wav::new(pipe, config.sample_rate, config.channels as u16) {
        Ok(wav) => {
            a.wav = Some(wav);
            a.decoder = Some(decoder);
            0
        }
        Err(e) => {
            log::error!("stream: the sound pipe: {e}");
            -1
        }
    }
}

unsafe extern "C" fn audio_sample(data: *mut c_char, len: c_int) {
    let mut a = lock(&AUDIO);
    let Some(Audio { wav: Some(wav), decoder: Some(decoder), pcm, .. }) = a.as_mut() else { return };
    // None: a lost packet, which libopus fills.
    let packet = (!data.is_null() && len > 0).then(|| {
        // SAFETY: `len` bytes the library owns through the call.
        unsafe { std::slice::from_raw_parts(data as *const u8, len as usize) }
    });
    if decoder.decode(packet, pcm).is_err() {
        return;
    }
    if let Err(e) = wav.samples(pcm) {
        log::info!("stream: the sound pipe: {e}");
        if let Some(a) = a.as_mut() {
            a.wav = None;
        }
    }
}

unsafe extern "C" fn stage_failed(stage: c_int, error: c_int) {
    let what = format!("{} failed (error {error})", moonlight_sys::stage_name(stage as u32));
    log::warn!("stream: {what}");
    *lock(&FAILURE) = Some(what);
}

unsafe extern "C" fn connection_started() {
    tell(SessionEvent::Started);
}

unsafe extern "C" fn connection_terminated(error: c_int) {
    tell(SessionEvent::Ended(termination(error)));
}

unsafe extern "C" fn rumble(pad: c_ushort, strong: c_ushort, weak: c_ushort) {
    tell(SessionEvent::Rumble { pad, strong, weak });
}

unsafe extern "C" fn status(status: c_int) {
    tell(SessionEvent::Poor(status as u32 == ffi::CONN_STATUS_POOR));
}

/// Why the connection ended, for the viewer; `None`: the PC ended it (the
/// game quit).
fn termination(error: c_int) -> Option<String> {
    Some(match error {
        e if e == ffi::ML_ERROR_GRACEFUL_TERMINATION as c_int => return None,
        ffi::ML_ERROR_NO_VIDEO_TRAFFIC => "no picture came: something on the network (a firewall?) blocks the PC's UDP ports 47998 to 48000".into(),
        ffi::ML_ERROR_NO_VIDEO_FRAME => "the picture stopped coming: the network may be too slow for the bit rate".into(),
        ffi::ML_ERROR_UNEXPECTED_EARLY_TERMINATION => "the PC ended it at once: its encoder may not handle these settings".into(),
        ffi::ML_ERROR_PROTECTED_CONTENT => "the PC is showing protected content".into(),
        ffi::ML_ERROR_FRAME_CONVERSION => "the PC couldn't convert the picture".into(),
        e => format!("the connection broke (error {e})"),
    })
}

/// The session under way; it ends when stopped.
pub struct MoonlightSession {
    // The library is given pointers into these.
    _strings: Vec<CString>,
    /// The keyboard and mouse as the PC has them.
    held: Mutex<Held>,
}

/// What the PC was told is held.
#[derive(Debug, Default)]
struct Held {
    modifiers: Modifiers,
    keys: Vec<u16>,
    buttons: u32,
}

/// Connect, and stream into `sinks` until stopped. Blocks through the
/// connection's stages (a few seconds).
pub fn start(server: Server, stream: Stream, sinks: Sinks, events: Sender<SessionEvent>, cancel: &Cancel) -> Result<MoonlightSession, Error> {
    {
        let mut active = lock(&ACTIVE);
        if *active {
            return Err(Error::Protocol("a game is already streaming".into()));
        }
        *active = true;
    }
    *lock(&VIDEO) = Some(Video { pipe: Some(sinks.video), ivf: None });
    *lock(&AUDIO) = Some(Audio { pipe: Some(sinks.audio), wav: None, decoder: None, pcm: Vec::new() });
    *lock(&EVENTS) = Some(events);
    *lock(&FAILURE) = None;
    *lock(&MEASURED) = Some(Measured::default());

    let text = |s: &str| CString::new(s).map_err(|_| Error::Protocol(format!("{s:?}: a NUL inside")));
    let fail = |e: Error| {
        clear();
        *lock(&ACTIVE) = false;
        e
    };
    let address = text(&server.address).map_err(fail)?;
    let app_version = text(&server.app_version).map_err(fail)?;
    let gfe_version = text(&server.gfe_version).map_err(fail)?;
    let rtsp = server.rtsp_url.as_deref().map(text).transpose().map_err(fail)?;

    // SAFETY: plain C structs, filled by the library's own initialisers
    // before ours; the strings outlive the session (kept in it).
    unsafe {
        let mut si: ffi::SERVER_INFORMATION = std::mem::zeroed();
        ffi::LiInitializeServerInformation(&mut si);
        si.address = address.as_ptr();
        si.serverInfoAppVersion = app_version.as_ptr();
        si.serverInfoGfeVersion = gfe_version.as_ptr();
        si.rtspSessionUrl = rtsp.as_ref().map_or(std::ptr::null(), |r| r.as_ptr());
        si.serverCodecModeSupport = server.codecs as c_int;

        let mut sc: ffi::STREAM_CONFIGURATION = std::mem::zeroed();
        ffi::LiInitializeStreamConfiguration(&mut sc);
        sc.width = stream.width as c_int;
        sc.height = stream.height as c_int;
        sc.fps = stream.fps as c_int;
        sc.bitrate = stream.bitrate_kbps as c_int;
        sc.packetSize = PACKET_SIZE;
        sc.streamingRemotely = ffi::STREAM_CFG_AUTO as c_int;
        sc.audioConfiguration = STEREO;
        sc.supportedVideoFormats = stream.formats as c_int;
        sc.clientRefreshRateX100 = (stream.fps * 100) as c_int;
        sc.colorSpace = ffi::COLORSPACE_REC_709 as c_int;
        sc.colorRange = ffi::COLOR_RANGE_LIMITED as c_int;
        sc.encryptionFlags = ffi::ENCFLG_AUDIO as c_int;
        for i in 0..16 {
            sc.remoteInputAesKey[i] = stream.key[i] as c_char;
            sc.remoteInputAesIv[i] = stream.iv[i] as c_char;
        }

        let mut dr: ffi::DECODER_RENDERER_CALLBACKS = std::mem::zeroed();
        ffi::LiInitializeVideoCallbacks(&mut dr);
        dr.setup = Some(video_setup);
        dr.submitDecodeUnit = Some(video_submit);

        let mut ar: ffi::AUDIO_RENDERER_CALLBACKS = std::mem::zeroed();
        ffi::LiInitializeAudioCallbacks(&mut ar);
        ar.init = Some(audio_init);
        ar.decodeAndPlaySample = Some(audio_sample);

        let mut cl: ffi::CONNECTION_LISTENER_CALLBACKS = std::mem::zeroed();
        ffi::LiInitializeConnectionCallbacks(&mut cl);
        cl.stageFailed = Some(stage_failed);
        cl.connectionStarted = Some(connection_started);
        cl.connectionTerminated = Some(connection_terminated);
        cl.rumble = Some(rumble);
        cl.connectionStatusUpdate = Some(status);

        // Cancelled while connecting: the library stops at its next wait
        // (it only sets a flag: safe from any thread).
        // Checked first, as starting clears what interrupts it.
        if cancel.cancelled() {
            return Err(fail(Error::Cancelled));
        }
        cancel.on_cancel(Some(Box::new(|| ffi::LiInterruptConnection())));
        let r = ffi::LiStartConnection(&mut si, &mut sc, &mut cl, &mut dr, &mut ar, std::ptr::null_mut(), 0, std::ptr::null_mut(), 0);
        cancel.on_cancel(None);
        if r != 0 && cancel.cancelled() {
            return Err(fail(Error::Cancelled));
        }
        if r != 0 {
            let why = lock(&FAILURE).take().unwrap_or_else(|| format!("the connection failed (error {r})"));
            return Err(fail(Error::Network(why)));
        }
    }
    let mut strings = vec![address, app_version, gfe_version];
    strings.extend(rtsp);
    Ok(MoonlightSession { _strings: strings, held: Mutex::default() })
}

/// A key to the PC, if Moonlight has it.
fn send_key(code: u16, pressed: bool, modifiers: u8) {
    let Some((vk, extended)) = keyboard::vk(code) else { return };
    let action = if pressed { ffi::KEY_ACTION_DOWN } else { ffi::KEY_ACTION_UP };
    let flags = if extended { ffi::MODIFIER_EXTENDED as u8 } else { 0 };
    // The high byte 0x80, as Moonlight's own clients send it (GFE wants
    // it, Sunshine reads the low byte).
    let key = (0x8000 | vk) as i16;
    // SAFETY: plain values; the library checks the connection.
    unsafe { ffi::LiSendKeyboardEvent(key, action as c_char, (modifiers | flags) as c_char) };
}

impl Session for MoonlightSession {
    fn pad_arrived(&self, n: u8, pads: u16, name: &str, rumble: bool) {
        let mut caps = ffi::LI_CCAP_ANALOG_TRIGGERS;
        if rumble {
            caps |= ffi::LI_CCAP_RUMBLE;
        }
        // SAFETY: plain values; the library checks the connection.
        unsafe { ffi::LiSendControllerArrivalEvent(n, pads, input::kind(name), input::supported_buttons(), caps as u16) };
    }

    fn send_pad(&self, n: u8, pads: u16, buttons: u32, axes: &[i16; 6]) {
        let m = input::to_moonlight(buttons, axes);
        // SAFETY: plain values; the library checks the connection.
        unsafe {
            ffi::LiSendMultiControllerEvent(n, pads, m.buttons as c_int, m.left_trigger, m.right_trigger, m.left.0, m.left.1, m.right.0, m.right.1);
        }
    }

    fn send_key(&self, code: u16, pressed: bool) {
        let mut held = lock(&self.held);
        held.keys.retain(|&k| k != code);
        if pressed {
            held.keys.push(code);
        }
        let modifiers = held.modifiers.key(code, pressed);
        send_key(code, pressed, modifiers);
    }

    fn send_pointer(&self, dx: i32, dy: i32, buttons: u32, wheel: i32, hwheel: i32) {
        let mut held = lock(&self.held);
        // SAFETY (all four): plain values; the library checks the connection.
        for (x, y) in keyboard::pieces(dx, dy) {
            unsafe { ffi::LiSendMouseMoveEvent(x, y) };
        }
        for (button, down) in keyboard::button_changes(held.buttons, buttons) {
            let action = if down { ffi::BUTTON_ACTION_PRESS } else { ffi::BUTTON_ACTION_RELEASE };
            unsafe { ffi::LiSendMouseButtonEvent(action as c_char, button) };
        }
        held.buttons = buttons;
        if wheel != 0 {
            unsafe { ffi::LiSendHighResScrollEvent(wheel.clamp(i16::MIN.into(), i16::MAX.into()) as i16) };
        }
        if hwheel != 0 {
            unsafe { ffi::LiSendHighResHScrollEvent(hwheel.clamp(i16::MIN.into(), i16::MAX.into()) as i16) };
        }
    }

    fn release_all(&self) {
        let mut held = lock(&self.held);
        for code in std::mem::take(&mut held.keys).into_iter().rev() {
            let modifiers = held.modifiers.key(code, false);
            send_key(code, false, modifiers);
        }
        for (button, _) in keyboard::button_changes(held.buttons, 0) {
            // SAFETY: plain values; the library checks the connection.
            unsafe { ffi::LiSendMouseButtonEvent(ffi::BUTTON_ACTION_RELEASE as c_char, button) };
        }
        held.buttons = 0;
    }

    fn stats(&self) -> StreamStats {
        // SAFETY: plain calls, between the connection's start and its stop
        // (the session lives that long).
        let (now, rtt, audio_queued) = unsafe {
            let (mut rtt, mut variance) = (0u32, 0u32);
            let rtt = ffi::LiGetEstimatedRttInfo(&mut rtt, &mut variance).then_some((rtt, variance));
            (ffi::LiGetMicroseconds(), rtt, ffi::LiGetPendingAudioDuration())
        };
        let measured = lock(&MEASURED);
        let Some(m) = measured.as_ref() else { return StreamStats::default() };
        let w = m.meter.window(now);
        StreamStats {
            video: m.video.clone(),
            fps: w.fps,
            kbps: w.kbps,
            rtt_ms: rtt,
            host_ms: w.host_ms,
            queue_ms: w.queue_ms,
            write_ms: w.write_ms,
            lost: m.meter.lost,
            catch_ups: m.meter.catch_ups,
            skipped: m.meter.skipped,
            audio: m.audio.clone(),
            audio_queued_ms: audio_queued.max(0) as u32,
        }
    }

    fn stop(self: Box<Self>) {
        // SAFETY: the connection this session started; it waits for the
        // library's threads (they don't wait on us: the pipes' read ends
        // are closed first, so a blocked write fails).
        unsafe { ffi::LiStopConnection() };
        clear();
        *lock(&ACTIVE) = false;
        log::info!("stream: stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endings_say_why() {
        assert_eq!(termination(0), None);
        assert!(termination(ffi::ML_ERROR_NO_VIDEO_TRAFFIC).unwrap().contains("UDP"));
        assert_eq!(termination(-7).unwrap(), "the connection broke (error -7)");
    }
}
