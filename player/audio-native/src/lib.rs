//! Desktop audio: HTTP stream → symphonia (AAC in MP4) → ring buffer → cpal.
//!
//! Smoothness rules this file keeps:
//! - One output stream at a time. Tracks change by swapping what feeds the ring
//!   buffer, never by reopening the device; only a speaker change (picked, or the
//!   system default moving while "System default" is picked) reopens it.
//! - The audio callback never locks, allocates or waits. It only pops samples.
//! - Every gain change (pause, play, volume, seek, track change) is a short
//!   ramp, so nothing clicks.

mod source;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use source::HttpSource;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;
use tapedeck_core::AudioBackend;

const CHANNELS: usize = 2;
/// About 1.5 s of audio at 48 kHz: enough to ride over a slow decode or network blip.
const RING_SAMPLES: usize = 48_000 * CHANNELS * 3 / 2;
/// Gain ramp length in output frames (~6 ms): long enough to avoid clicks, short enough to feel instant.
const RAMP_FRAMES: f32 = 288.0;

fn f32_atomic(v: f32) -> AtomicU32 {
    AtomicU32::new(v.to_bits())
}
fn load_f32(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed))
}
fn store_f32(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Ordering::Relaxed)
}
fn load_f64(a: &AtomicU64) -> f64 {
    f64::from_bits(a.load(Ordering::Relaxed))
}
fn store_f64(a: &AtomicU64, v: f64) {
    a.store(v.to_bits(), Ordering::Relaxed)
}

/// How often the output thread looks for a new system default speaker or a lost device.
const DEVICE_CHECK: Duration = Duration::from_millis(700);

/// State shared between the UI thread, the decoder thread and the audio callback.
struct Shared {
    /// The open speaker's sample rate; changes only when the speaker does.
    out_rate: AtomicU32,
    /// The speaker's rate changed: the decoder re-seeks to where it is, with a new resampler.
    rate_changed: AtomicBool,
    playing: AtomicBool,
    volume: AtomicU32,
    /// Decoder asks the callback to drop everything buffered (seek / new track).
    flush: AtomicBool,
    /// Frames the callback has played since the last flush.
    played: AtomicU64,
    /// Track time (seconds) at the last flush.
    base: AtomicU64,
    duration: AtomicU64, // f64 bits; NaN = unknown
    eof: AtomicBool,
    finished: AtomicBool,
    error: Mutex<Option<String>>,
}

impl Shared {
    fn new(out_rate: u32) -> Self {
        Self {
            out_rate: AtomicU32::new(out_rate),
            rate_changed: AtomicBool::new(false),
            playing: AtomicBool::new(false),
            volume: f32_atomic(1.0),
            flush: AtomicBool::new(false),
            played: AtomicU64::new(0),
            base: AtomicU64::new(0f64.to_bits()),
            duration: AtomicU64::new(f64::NAN.to_bits()),
            eof: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            error: Mutex::new(None),
        }
    }

    fn position(&self) -> f64 {
        load_f64(&self.base) + self.played.load(Ordering::Relaxed) as f64 / self.out_rate.load(Ordering::Relaxed) as f64
    }
}

struct TrackHandle {
    cancel: Arc<AtomicBool>,
    seek: Arc<Mutex<Option<f64>>>,
    source: Arc<source::Shared>,
}

/// Which speaker the output thread should use, and what it uses now.
struct Speakers {
    /// Picked by name; `None` follows the system default.
    want: Mutex<Option<String>>,
    /// The device the stream is open on.
    open: Mutex<Option<String>>,
    /// Reopen now (a pick, or the device reported an error).
    reopen: AtomicBool,
}

pub struct NativePlayer {
    shared: Arc<Shared>,
    producer: Arc<Mutex<HeapProd<f32>>>,
    current: Option<TrackHandle>,
    speakers: Arc<Speakers>,
    /// The output thread, woken at once when the pick changes.
    out_thread: Option<std::thread::Thread>,
}

/// The device to play on: the picked one while it is connected, else the system default.
fn pick_device(want: Option<&str>, available: &[String], default: Option<&str>) -> Option<String> {
    want.filter(|w| available.iter().any(|a| a == w)).or(default).map(str::to_owned)
}

fn device_names(host: &cpal::Host) -> Vec<String> {
    host.output_devices().map(|ds| ds.filter_map(|d| d.name().ok()).collect()).unwrap_or_default()
}

impl NativePlayer {
    pub fn new() -> Result<Self, String> {
        let rb = HeapRb::<f32>::new(RING_SAMPLES);
        let (producer, consumer) = rb.split();
        let consumer = Arc::new(Mutex::new(consumer));
        let speakers = Arc::new(Speakers { want: Mutex::new(None), open: Mutex::new(None), reopen: AtomicBool::new(false) });
        let (tx, rx) = std::sync::mpsc::channel();
        let sp = speakers.clone();
        // cpal::Stream is !Send on macOS, so it lives on its own thread for the whole session.
        let handle = std::thread::Builder::new()
            .name("tapedeck-audio-out".into())
            .spawn(move || {
                let host = cpal::default_host();
                let Some(device) = host.default_output_device() else {
                    let _ = tx.send(Err("no audio output device".to_owned()));
                    return;
                };
                let shared = match output_config(&device) {
                    Ok(c) => Arc::new(Shared::new(c.sample_rate().0)),
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        return;
                    }
                };
                let first = open_stream(&device, consumer.clone(), shared.clone(), sp.clone())
                    .and_then(|(st, _)| st.play().map_err(|e| e.to_string()).map(|_| st));
                let mut stream = match first {
                    Ok(st) => Some(st),
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        return;
                    }
                };
                *sp.open.lock().unwrap() = device.name().ok();
                let _ = tx.send(Ok(shared.clone()));
                loop {
                    std::thread::park_timeout(DEVICE_CHECK);
                    let wants_list = sp.want.lock().unwrap().is_some();
                    let available = if wants_list { device_names(&host) } else { Vec::new() };
                    let default = host.default_output_device().and_then(|d| d.name().ok());
                    speaker_check(
                        &sp,
                        &available,
                        default.as_deref(),
                        &mut stream,
                        |target| host.output_devices().ok().and_then(|mut ds| ds.find(|d| d.name().ok().as_deref() == Some(target))),
                        |device| switch_to(&device, &consumer, &shared, &sp),
                    );
                }
            })
            .map_err(|e| e.to_string())?;
        let shared = rx.recv().map_err(|e| e.to_string())??;
        Ok(Self { shared, producer: Arc::new(Mutex::new(producer)), current: None, speakers, out_thread: Some(handle.thread().clone()) })
    }

    pub fn output_rate(&self) -> u32 {
        self.shared.out_rate.load(Ordering::Relaxed)
    }
}

/// One look at the speakers: reopen on the picked one (or the system default) when the pick changed, the
/// default moved, or the device reported an error. The reopen request stays set until a stream really opens,
/// so a device that is gone for a while is reopened when it comes back. Returns true when it switched.
fn speaker_check<D, S>(
    sp: &Speakers,
    available: &[String],
    default: Option<&str>,
    stream: &mut Option<S>,
    find: impl FnOnce(&str) -> Option<D>,
    open: impl FnOnce(D) -> Result<S, String>,
) -> bool {
    let want = sp.want.lock().unwrap().clone();
    let forced = sp.reopen.load(Ordering::Relaxed);
    let Some(target) = pick_device(want.as_deref(), available, default) else { return false };
    if !forced && stream.is_some() && sp.open.lock().unwrap().as_ref() == Some(&target) {
        return false;
    }
    let Some(device) = find(&target) else { return false };
    // Close the old stream first: its callback holds the ring's reader.
    drop(stream.take());
    match open(device) {
        Ok(st) => {
            *stream = Some(st);
            *sp.open.lock().unwrap() = Some(target);
            sp.reopen.store(false, Ordering::Relaxed);
            true
        }
        Err(e) => {
            // Try again on the next check (by then the system default may have moved). Say so once per
            // device, not every 0.7 s while it stays unavailable.
            if sp.open.lock().unwrap().is_some() {
                eprintln!("can't open the speaker {target}: {e}");
            }
            *sp.open.lock().unwrap() = None;
            sp.reopen.store(true, Ordering::Relaxed);
            false
        }
    }
}

/// Open `device` and start it. When its rate differs, the old-rate audio is dropped before the new stream
/// plays a sample, and the decoder starts again from where the music is, resampled for the new rate.
fn switch_to(
    device: &cpal::Device,
    cons: &Arc<Mutex<HeapCons<f32>>>,
    shared: &Arc<Shared>,
    sp: &Arc<Speakers>,
) -> Result<cpal::Stream, String> {
    // Where the music is, counted at the old rate (the new one would misread the frames played).
    let pos = shared.position();
    let before = shared.out_rate.load(Ordering::Relaxed);
    let (stream, rate) = open_stream(device, cons.clone(), shared.clone(), sp.clone())?;
    if rate != before {
        // The decoder may already have read to the end: what is buffered gets dropped, so the song is not
        // over yet, and the re-seek decodes the ending again.
        shared.eof.store(false, Ordering::Relaxed);
        shared.finished.store(false, Ordering::Relaxed);
        shared.out_rate.store(rate, Ordering::Relaxed);
        // No stream runs now, so empty the ring here rather than trusting the new stream's first callback
        // (a slow Bluetooth start could outlast the decoder's flush wait and play old-rate audio).
        cons.lock().unwrap().clear();
        request_flush(shared, pos);
        shared.rate_changed.store(true, Ordering::Release);
    }
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

/// The format to open a speaker with. YouTube AAC is 44.1 kHz; opening the device at that rate means no
/// resampling at all.
fn output_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, String> {
    device
        .supported_output_configs()
        .map_err(|e| e.to_string())?
        .filter(|c| c.channels() as usize == CHANNELS && c.sample_format() == cpal::SampleFormat::F32)
        .find(|c| (c.min_sample_rate().0..=c.max_sample_rate().0).contains(&44_100))
        .map(|c| c.with_sample_rate(cpal::SampleRate(44_100)))
        .or_else(|| device.default_output_config().ok())
        .ok_or_else(|| "no usable output format".to_owned())
}

/// Build a stream on `device` that pulls from the ring, not started yet. Returns it with the device's rate;
/// `shared.out_rate` is the caller's to change, and only once this worked.
fn open_stream(
    device: &cpal::Device,
    cons: Arc<Mutex<HeapCons<f32>>>,
    shared: Arc<Shared>,
    speakers: Arc<Speakers>,
) -> Result<(cpal::Stream, u32), String> {
    let config = output_config(device)?;
    let out_channels = config.channels() as usize;
    let rate = config.sample_rate().0;
    let s = shared.clone();
    let mut gain = 0.0f32;
    let step = 1.0 / RAMP_FRAMES;
    let mut frame = [0f32; CHANNELS];
    let stream = device
        .build_output_stream(
            &config.config(),
            move |out: &mut [f32], _| {
                // Only a speaker change holds this lock, and it closes this stream first: never waits.
                let Ok(mut cons) = cons.try_lock() else {
                    out.fill(0.0);
                    return;
                };
                if s.flush.load(Ordering::Acquire) {
                    cons.clear();
                    s.played.store(0, Ordering::Relaxed);
                    s.flush.store(false, Ordering::Release);
                }
                let target = if s.playing.load(Ordering::Relaxed) { load_f32(&s.volume) } else { 0.0 };
                let mut played = 0u64;
                for chunk in out.chunks_mut(out_channels) {
                    gain = if gain < target { (gain + step).min(target) } else { (gain - step).max(target) };
                    // Fully faded out while paused: stop consuming, so the position holds still.
                    if gain == 0.0 && target == 0.0 {
                        chunk.fill(0.0);
                        continue;
                    }
                    if cons.pop_slice(&mut frame) == CHANNELS {
                        played += 1;
                        for (i, o) in chunk.iter_mut().enumerate() {
                            *o = frame[i.min(CHANNELS - 1)] * gain;
                        }
                    } else {
                        chunk.fill(0.0);
                    }
                }
                s.played.fetch_add(played, Ordering::Relaxed);
                if s.eof.load(Ordering::Relaxed) && cons.is_empty() {
                    s.finished.store(true, Ordering::Relaxed);
                }
            },
            // Unplugged or gone: the output thread reopens on the system default at its next check.
            move |e| {
                eprintln!("audio output error: {e}");
                speakers.reopen.store(true, Ordering::Relaxed);
            },
            None,
        )
        .map_err(|e| e.to_string())?;
    Ok((stream, rate))
}

/// Ask the callback to drop buffered audio and restart the position at `base`. Returns at once.
fn request_flush(shared: &Shared, base: f64) {
    store_f64(&shared.base, base);
    // The position reads `base` from now on, not the old track's time plus what it played.
    shared.played.store(0, Ordering::Relaxed);
    shared.flush.store(true, Ordering::Release);
}

/// Wait (briefly) until the callback has done the flush, so samples pushed afterwards are
/// never thrown away. Only decode threads call this, never the UI thread.
fn wait_flushed(shared: &Shared, cancel: &AtomicBool) {
    for _ in 0..200 {
        if !shared.flush.load(Ordering::Acquire) || cancel.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    // Output stalled (device gone?): drop the request so position math stays sane.
    shared.flush.store(false, Ordering::Release);
}

fn flush_and_wait(shared: &Shared, base: f64, cancel: &AtomicBool) {
    request_flush(shared, base);
    wait_flushed(shared, cancel);
}

fn decode_track(
    shared: Arc<Shared>,
    producer: Arc<Mutex<HeapProd<f32>>>,
    cancel: Arc<AtomicBool>,
    seek: Arc<Mutex<Option<f64>>>,
    source: HttpSource,
) {
    let fail = |msg: String| {
        if !cancel.load(Ordering::Relaxed) {
            *shared.error.lock().unwrap() = Some(msg);
            shared.eof.store(true, Ordering::Relaxed);
        }
    };
    // `load` asked for the flush; nothing of this track is pushed until the callback did it.
    wait_flushed(&shared, &cancel);
    let mss = MediaSourceStream::new(Box::new(source), MediaSourceStreamOptions { buffer_len: 256 * 1024 });
    let mut hint = Hint::new();
    hint.with_extension("m4a").mime_type("audio/mp4");
    let probed = match symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions { enable_gapless: true, ..Default::default() },
        &MetadataOptions::default(),
    ) {
        Ok(p) => p,
        // Never put `url` in a message: it carries the token as `?t=`.
        Err(e) => return fail(format!("can't read the stream: {e}")),
    };
    let mut format = probed.format;
    let Some(track) = format.default_track().cloned() else { return fail("no audio track".into()) };
    let params = &track.codec_params;
    let in_rate = params.sample_rate.unwrap_or(44_100);
    if let (Some(n), Some(tb)) = (params.n_frames, params.time_base) {
        let t = tb.calc_time(n);
        store_f64(&shared.duration, t.seconds as f64 + t.frac);
    } else if let Some(n) = params.n_frames {
        store_f64(&shared.duration, n as f64 / in_rate as f64);
    }
    let mut decoder = match symphonia::default::get_codecs().make(params, &DecoderOptions::default()) {
        Ok(d) => d,
        Err(e) => return fail(format!("can't decode: {e}")),
    };
    let mut ratio = in_rate as f64 / shared.out_rate.load(Ordering::Relaxed) as f64;
    let mut resampler = Linear::new(ratio);
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut stereo: Vec<f32> = Vec::with_capacity(8192);
    let mut out: Vec<f32> = Vec::with_capacity(8192);

    loop {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        // A new speaker with another sample rate: what is buffered was made for the old one. Start again from
        // where the music is, resampled for the new speaker.
        if shared.rate_changed.swap(false, Ordering::AcqRel) {
            ratio = in_rate as f64 / shared.out_rate.load(Ordering::Relaxed) as f64;
            resampler = Linear::new(ratio);
            let mut pending = seek.lock().unwrap();
            if pending.is_none() {
                *pending = Some(shared.position());
            }
        }
        if let Some(to) = seek.lock().unwrap().take() {
            let to = to.max(0.0);
            let time = Time { seconds: to.trunc() as u64, frac: to.fract() };
            let landed = match format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(track.id) }) {
                Ok(s) => track.codec_params.time_base.map(|tb| {
                    let t = tb.calc_time(s.actual_ts);
                    t.seconds as f64 + t.frac
                }),
                Err(e) => {
                    eprintln!("seek failed: {e}");
                    None
                }
            };
            decoder.reset();
            resampler.reset();
            shared.eof.store(false, Ordering::Relaxed);
            shared.finished.store(false, Ordering::Relaxed);
            flush_and_wait(&shared, landed.unwrap_or(to), &cancel);
        }
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(symphonia::core::errors::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                shared.eof.store(true, Ordering::Relaxed);
                // Stay alive so a seek after the end still works.
                while !cancel.load(Ordering::Relaxed)
                    && seek.lock().unwrap().is_none()
                    && !shared.rate_changed.load(Ordering::Acquire)
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                continue;
            }
            Err(e) => return fail(format!("stream error: {e}")),
        };
        if packet.track_id() != track.id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(symphonia::core::errors::Error::DecodeError(_)) => continue, // one bad packet: skip it
            Err(e) => return fail(format!("decode error: {e}")),
        };
        let spec = *decoded.spec();
        let ch = spec.channels.count().max(1);
        let sb = sample_buf.get_or_insert_with(|| SampleBuffer::new(decoded.capacity() as u64, spec));
        if sb.capacity() < decoded.capacity() * ch {
            *sb = SampleBuffer::new(decoded.capacity() as u64, spec);
        }
        sb.copy_interleaved_ref(decoded);
        stereo.clear();
        for f in sb.samples().chunks(ch) {
            let l = f[0];
            let r = if ch > 1 { f[1] } else { l };
            stereo.extend_from_slice(&[l, r]);
        }
        let samples: &[f32] = if (ratio - 1.0).abs() < 1e-9 {
            &stereo
        } else {
            out.clear();
            resampler.process(&stereo, &mut out);
            &out
        };
        let mut off = 0;
        while off < samples.len() {
            // A seek or a new speaker rate: the rest of this packet is not wanted any more.
            if cancel.load(Ordering::Relaxed) || seek.lock().unwrap().is_some() || shared.rate_changed.load(Ordering::Acquire) {
                break;
            }
            let pushed = producer.lock().unwrap().push_slice(&samples[off..]);
            off += pushed;
            if off < samples.len() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

/// Stereo linear-interpolation resampler, used only when the device can't run at the track's rate.
struct Linear {
    ratio: f64,
    pos: f64,
    last: [f32; 2],
}

impl Linear {
    fn new(ratio: f64) -> Self {
        Self { ratio, pos: 0.0, last: [0.0; 2] }
    }
    fn reset(&mut self) {
        self.pos = 0.0;
        self.last = [0.0; 2];
    }
    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let frames = input.len() / 2;
        let at = |i: isize, c: usize, last: &[f32; 2]| if i < 0 { last[c] } else { input[i as usize * 2 + c] };
        while self.pos < frames as f64 {
            let i = self.pos.floor() as isize;
            let t = (self.pos - i as f64) as f32;
            for c in 0..2 {
                let a = at(i - 1, c, &self.last);
                let b = at(i, c, &self.last);
                out.push(a + (b - a) * t);
            }
            self.pos += self.ratio;
        }
        self.pos -= frames as f64;
        if frames > 0 {
            self.last = [input[(frames - 1) * 2], input[(frames - 1) * 2 + 1]];
        }
    }
}

impl AudioBackend for NativePlayer {
    fn load(&mut self, stream_url: &str) {
        if let Some(old) = self.current.take() {
            old.cancel.store(true, Ordering::Relaxed);
            old.source.cancel.store(true, Ordering::Relaxed);
        }
        let s = &self.shared;
        *s.error.lock().unwrap() = None;
        s.eof.store(false, Ordering::Relaxed);
        s.finished.store(false, Ordering::Relaxed);
        store_f64(&s.duration, f64::NAN);
        let cancel = Arc::new(AtomicBool::new(false));
        request_flush(s, 0.0);
        let source = HttpSource::open(stream_url, None);
        let seek = Arc::new(Mutex::new(None));
        self.current = Some(TrackHandle { cancel: cancel.clone(), seek: seek.clone(), source: source.shared().clone() });
        let (shared, producer) = (s.clone(), self.producer.clone());
        std::thread::Builder::new()
            .name("tapedeck-decode".into())
            .spawn(move || decode_track(shared, producer, cancel, seek, source))
            .expect("spawn decode thread");
        s.playing.store(true, Ordering::Relaxed);
    }
    fn play(&mut self) {
        self.shared.playing.store(true, Ordering::Relaxed);
    }
    fn pause(&mut self) {
        self.shared.playing.store(false, Ordering::Relaxed);
    }
    fn seek(&mut self, seconds: f64) {
        if let Some(t) = &self.current {
            *t.seek.lock().unwrap() = Some(seconds);
            // Not at the end any more from now on: the app must not see "finished" (and move to the next
            // song) in the moment before the decoder gets to the seek. Not after a failed load, though: no
            // decoder is left to finish it again, so playback would stick silent.
            if self.shared.error.lock().unwrap().is_none() {
                self.shared.finished.store(false, Ordering::Relaxed);
                self.shared.eof.store(false, Ordering::Relaxed);
            }
        }
    }
    fn set_volume(&mut self, volume: f32) {
        store_f32(&self.shared.volume, volume.clamp(0.0, 1.0));
    }
    fn position(&self) -> f64 {
        self.shared.position()
    }
    fn duration(&self) -> Option<f64> {
        let d = load_f64(&self.shared.duration);
        d.is_finite().then_some(d)
    }
    fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }
    fn is_finished(&self) -> bool {
        self.shared.finished.load(Ordering::Relaxed)
    }
    fn error(&self) -> Option<String> {
        self.shared.error.lock().unwrap().clone()
    }
    fn output_devices(&self) -> Vec<String> {
        device_names(&cpal::default_host())
    }
    fn output_device(&self) -> Option<String> {
        self.speakers.want.lock().unwrap().clone()
    }
    fn set_output_device(&mut self, name: Option<String>) {
        *self.speakers.want.lock().unwrap() = name;
        self.speakers.reopen.store(true, Ordering::Relaxed);
        if let Some(t) = &self.out_thread {
            t.unpark();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn load_returns_without_waiting_for_the_output() {
        // No output stream here, so nothing ever acknowledges a flush. The UI thread calls
        // `load` on every track change; it must not wait for the audio callback.
        let (producer, _consumer) = HeapRb::<f32>::new(64).split();
        let mut p = NativePlayer {
            shared: Arc::new(Shared::new(44_100)),
            producer: Arc::new(Mutex::new(producer)),
            current: None,
            speakers: Arc::new(Speakers { want: Mutex::new(None), open: Mutex::new(None), reopen: AtomicBool::new(false) }),
            out_thread: None,
        };
        for _ in 0..3 {
            let t = Instant::now();
            p.load("http://127.0.0.1:9/never");
            // Waiting would have run into the 200 ms flush timeout, which clears the request;
            // the request still pending shows `load` did not wait. The time bound is loose
            // because this is a debug test on a shared machine (the app measures 0.05 ms).
            assert!(p.shared.flush.load(Ordering::Acquire), "load waited for the flush");
            assert!(t.elapsed() < Duration::from_millis(100), "load took {:?}", t.elapsed());
        }
        // Even when the old track had played a while.
        p.shared.played.store(44_100 * 90, Ordering::Relaxed);
        p.load("http://127.0.0.1:9/never");
        assert_eq!(p.position(), 0.0);
    }

    /// At the end of a song the app checks "finished" 20 times a second; a seek back must clear it at once,
    /// or the app moves on to the next song before the decoder gets to the seek.
    #[test]
    fn a_seek_is_not_finished_any_more() {
        let (producer, _consumer) = HeapRb::<f32>::new(64).split();
        let mut p = NativePlayer {
            shared: Arc::new(Shared::new(44_100)),
            producer: Arc::new(Mutex::new(producer)),
            current: None,
            speakers: Arc::new(Speakers { want: Mutex::new(None), open: Mutex::new(None), reopen: AtomicBool::new(false) }),
            out_thread: None,
        };
        p.load("http://127.0.0.1:9/never");
        // A song that failed to load (what the decoder's `fail` leaves): its "finished" is what moves the
        // queue on, and no decoder is left to set it again, so a seek must not clear it. (The decoder here is
        // still retrying the dead address for many seconds, so it doesn't touch these meanwhile.)
        *p.shared.error.lock().unwrap() = Some("can't read the stream".into());
        p.shared.finished.store(true, Ordering::Relaxed);
        p.seek(30.0);
        assert!(p.is_finished(), "a seek after a failed load would leave playback stuck");
        // A song that plays: a seek back clears it at once.
        *p.shared.error.lock().unwrap() = None;
        p.shared.eof.store(true, Ordering::Relaxed);
        p.seek(30.0);
        assert!(!p.is_finished());
    }

    #[test]
    fn picked_speaker_while_connected_else_the_system_default() {
        let have = vec!["MacBook Pro Speakers".to_owned(), "AirPods".to_owned()];
        let default = Some("MacBook Pro Speakers");
        assert_eq!(pick_device(Some("AirPods"), &have, default).as_deref(), Some("AirPods"));
        assert_eq!(pick_device(None, &have, default).as_deref(), Some("MacBook Pro Speakers"));
        // The AirPods went back in their case: play on the default, keep the pick for when they return.
        assert_eq!(pick_device(Some("AirPods"), &have[..1], default).as_deref(), Some("MacBook Pro Speakers"));
        assert_eq!(pick_device(None, &[], None), None);
    }

    /// A USB DAC is unplugged on a Mac with no other output: its error asks for a reopen, but there is
    /// nothing to open. The request must survive until the DAC comes back, and then reopen on it.
    #[test]
    fn a_lost_speaker_is_reopened_when_it_comes_back() {
        let sp = Speakers { want: Mutex::new(Some("DAC".into())), open: Mutex::new(Some("DAC".into())), reopen: AtomicBool::new(true) };
        let mut stream = Some("dead stream");
        let mut opened = 0;
        // Gone, and no system default either.
        assert!(!speaker_check(&sp, &[], None, &mut stream, |_| Some(()), |_| unreachable!()));
        // Listed for a moment but not openable yet.
        let have = vec!["DAC".to_owned()];
        assert!(!speaker_check(&sp, &have, None, &mut stream, |_| None::<()>, |_| unreachable!()));
        assert!(sp.reopen.load(Ordering::Relaxed), "the reopen request was dropped");
        // Back.
        assert!(speaker_check(&sp, &have, None, &mut stream, |_| Some(()), |_| {
            opened += 1;
            Ok("new stream")
        }));
        assert_eq!((stream, opened), (Some("new stream"), 1));
        assert!(!sp.reopen.load(Ordering::Relaxed));
        // Nothing changed since: no reopen.
        assert!(!speaker_check(&sp, &have, None, &mut stream, |_| Some(()), |_| unreachable!()));
    }

    #[test]
    fn a_failed_open_keeps_asking() {
        let sp = Speakers { want: Mutex::new(None), open: Mutex::new(Some("Speakers".into())), reopen: AtomicBool::new(true) };
        let mut stream = Some(1);
        assert!(!speaker_check(&sp, &[], Some("Speakers"), &mut stream, |_| Some(()), |_| Err::<i32, _>("busy".into())));
        assert_eq!(stream, None);
        assert!(sp.reopen.load(Ordering::Relaxed));
        assert!(speaker_check(&sp, &[], Some("Speakers"), &mut stream, |_| Some(()), |_| Ok(2)));
        assert_eq!(stream, Some(2));
    }

    #[test]
    fn picking_a_speaker_asks_the_output_thread_to_reopen() {
        let (producer, _consumer) = HeapRb::<f32>::new(64).split();
        let mut p = NativePlayer {
            shared: Arc::new(Shared::new(44_100)),
            producer: Arc::new(Mutex::new(producer)),
            current: None,
            speakers: Arc::new(Speakers { want: Mutex::new(None), open: Mutex::new(None), reopen: AtomicBool::new(false) }),
            out_thread: None,
        };
        p.set_output_device(Some("AirPods".into()));
        assert_eq!(p.output_device().as_deref(), Some("AirPods"));
        assert!(p.speakers.reopen.load(Ordering::Relaxed));
        p.set_output_device(None);
        assert_eq!(p.output_device(), None);
    }

    #[test]
    fn resampler_keeps_length_and_dc_level() {
        // 44.1k -> 48k: 441 input frames of a constant become ~480 output frames of that constant.
        let mut r = Linear::new(44_100.0 / 48_000.0);
        let input = vec![0.5f32; 441 * 2];
        let mut out = Vec::new();
        r.process(&input, &mut out);
        r.process(&input, &mut out);
        let frames = out.len() / 2;
        assert!((958..=962).contains(&frames), "{frames}");
        assert!(out[4..].iter().all(|s| (s - 0.5).abs() < 1e-6));
    }
}
