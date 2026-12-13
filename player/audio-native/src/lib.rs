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
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;
use tapedeck_core::AudioBackend;

const CHANNELS: usize = 2;
/// About 4 s of audio at 48 kHz: generous headroom over decode bursts or brief network blips.
const RING_SAMPLES: usize = 48_000 * CHANNELS * 4;
/// Gain ramp length in output frames (~6 ms): long enough to avoid clicks, short enough to feel instant.
const RAMP_FRAMES: f32 = 288.0;
/// Short decay (~1.5 ms at 48 kHz) used when audio stops abruptly (flush or mid-song underrun) so the
/// waveform eases to zero instead of snapping with a pop.
const DECLICK_FRAMES: f32 = 72.0;
/// Initial prebuffer before sound starts after a load or seek (~100 ms): short enough to feel instant,
/// enough to absorb jitter between the first and second HTTP chunks.
const START_PREBUFFER_MS: u32 = 100;
/// Refill target after a mid-song underrun (~250 ms): stops rapid stutter-click loops on choppy Wi-Fi.
const UNDERRUN_PREBUFFER_MS: u32 = 250;

fn prebuffer_samples(rate: u32, ms: u32) -> u32 {
    let frames = (rate as u64 * ms as u64 / 1000).max(256);
    ((frames as usize * CHANNELS).min(RING_SAMPLES / 2)) as u32
}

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
    /// Bumped on every speaker switch to another sample rate. Each decoder keeps the count it last resampled for
    /// and re-syncs when it differs; nothing resets it, so a cancelled decoder still finishing a pass can't take
    /// a switch away from the current one (a shared "changed" flag that decoders swapped back to false could).
    rate_epoch: AtomicU64,
    playing: AtomicBool,
    volume: AtomicU32,
    /// Decoder asks the callback to drop everything buffered (seek / new track).
    flush: AtomicBool,
    /// Hold output silent until the ring accumulates `rebuffer_samples` (or `eof`) so playback never
    /// starts on a single 23 ms AAC frame or rapid-stutters on a network blip.
    buffering: AtomicBool,
    rebuffer_samples: AtomicU32,
    /// Monotonic generation bumped on every `load()`; old decode threads check this under the producer
    /// lock so cancelled tracks can never push stale samples after a flush.
    track_gen: AtomicU64,
    /// Frames the callback has played since the last flush.
    played: AtomicU64,
    /// Track time (seconds) at the last flush.
    base: AtomicU64,
    duration: AtomicU64, // f64 bits; NaN = unknown
    eof: AtomicBool,
    /// "The song is over" is the end epoch the callback saw the end in (`NOT_FINISHED` before that). Every
    /// load, stop, seek and rate switch opens a new epoch (`cancel_end`), so an end recorded under an older one
    /// never counts. One shared flag that other threads cleared after the fact raced the callback (a new song
    /// could read as finished and be skipped).
    end_epoch: AtomicU64,
    finished_at: AtomicU64,
    /// Held by the decoder's end mark and by a speaker rate switch, so the switch either clears an end marked
    /// before it or the decoder sees the new `rate_epoch` and decodes the ending again at the new rate. (A seek
    /// serializes with the end mark through the producer lock.) Lock order: producer, end_lock, seek, error.
    end_lock: Mutex<()>,
    /// The current song's decoder failed (set with its error by `fail`). Kept apart from `error`, which also
    /// carries "no audio output device" from the output thread: that is not a failed song.
    track_failed: AtomicBool,
    error: Mutex<Option<String>>,
}

const NOT_FINISHED: u64 = u64::MAX;

impl Shared {
    /// Not at the end any more: clear eof, then open a new end epoch. The bump is a release and the callback
    /// reads the epoch (acquire) before eof, so a callback that sees the new epoch also sees eof cleared.
    fn cancel_end(&self) {
        self.eof.store(false, Ordering::Relaxed);
        self.end_epoch.fetch_add(1, Ordering::AcqRel);
    }

    /// `cancel_end`, except after a failed song: it stays finished with its error (the app keeps a never-started
    /// failed song current with Retry, and moves on from one that broke later), and no decoder is left to
    /// finish it again, so clearing it would leave playback stuck silent.
    fn cancel_end_unless_failed(&self) {
        if !self.track_failed.load(Ordering::Acquire) {
            self.cancel_end();
        }
    }

    fn finished(&self) -> bool {
        self.finished_at.load(Ordering::Acquire) == self.end_epoch.load(Ordering::Acquire)
    }

    #[cfg(test)]
    fn set_finished(&self) {
        self.finished_at.store(self.end_epoch.load(Ordering::Acquire), Ordering::Release);
    }

    fn new(out_rate: u32) -> Self {
        Self {
            out_rate: AtomicU32::new(out_rate),
            rate_epoch: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            volume: f32_atomic(1.0),
            flush: AtomicBool::new(false),
            buffering: AtomicBool::new(false),
            rebuffer_samples: AtomicU32::new(prebuffer_samples(out_rate, START_PREBUFFER_MS)),
            track_gen: AtomicU64::new(0),
            played: AtomicU64::new(0),
            base: AtomicU64::new(0f64.to_bits()),
            duration: AtomicU64::new(f64::NAN.to_bits()),
            eof: AtomicBool::new(false),
            end_epoch: AtomicU64::new(0),
            finished_at: AtomicU64::new(NOT_FINISHED),
            end_lock: Mutex::new(()),
            track_failed: AtomicBool::new(false),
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
    /// Next track's HTTP stream warmed in the background so `load` starts with zero network wait.
    preloaded: Option<(String, HttpSource)>,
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
        // Start with macOS's typical 48 kHz native rate so the UI thread never blocks on CoreAudio
        // startup; when the output thread opens the real speaker, any rate difference triggers a
        // clean resampler swap via `rate_epoch`.
        let shared = Arc::new(Shared::new(48_000));
        let speakers = Arc::new(Speakers { want: Mutex::new(None), open: Mutex::new(None), reopen: AtomicBool::new(false) });
        let sp = speakers.clone();
        let out_shared = shared.clone();
        // cpal::Stream is !Send on macOS, so it lives on its own thread for the whole session.
        let handle = std::thread::Builder::new()
            .name("tapedeck-audio-out".into())
            .spawn(move || {
                let host = cpal::default_host();
                let mut stream: Option<cpal::Stream> = None;
                // Open the initial output right away (respecting any speaker already requested).
                let open_now = |stream: &mut Option<cpal::Stream>| {
                    let wants_list = sp.want.lock().unwrap().is_some();
                    let available = if wants_list { device_names(&host) } else { Vec::new() };
                    let default = host.default_output_device().and_then(|d| d.name().ok());
                    speaker_check(
                        &sp,
                        &available,
                        default.as_deref(),
                        stream,
                        |target| {
                            if sp.want.lock().unwrap().is_none() {
                                host.default_output_device()
                                    .filter(|d| d.name().ok().as_deref() == Some(target))
                                    .or_else(|| host.output_devices().ok().and_then(|mut ds| ds.find(|d| d.name().ok().as_deref() == Some(target))))
                            } else {
                                host.output_devices().ok().and_then(|mut ds| ds.find(|d| d.name().ok().as_deref() == Some(target)))
                            }
                        },
                        |device| switch_to(&device, &consumer, &out_shared, &sp),
                    );
                };
                open_now(&mut stream);
                if stream.is_none() {
                    *out_shared.error.lock().unwrap() = Some("no audio output device".to_owned());
                    sp.reopen.store(true, Ordering::Relaxed);
                }
                loop {
                    std::thread::park_timeout(DEVICE_CHECK);
                    open_now(&mut stream);
                    if stream.is_some() {
                        let mut err = out_shared.error.lock().unwrap();
                        if err.as_deref() == Some("no audio output device") {
                            *err = None;
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            shared,
            producer: Arc::new(Mutex::new(producer)),
            current: None,
            preloaded: None,
            speakers,
            out_thread: Some(handle.thread().clone()),
        })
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
    // Snapshot track generation and position at the old rate before blocking on CoreAudio open.
    let gen_before = shared.track_gen.load(Ordering::Acquire);
    let pos = shared.position();
    let before = shared.out_rate.load(Ordering::Relaxed);
    let (stream, rate) = open_stream(device, cons.clone(), shared.clone(), sp.clone())?;
    if rate != before {
        // If a new track loaded while `open_stream` blocked, never seek the new track to the old
        // track's timestamp; start it cleanly at 0.0 instead.
        let target_pos = if shared.track_gen.load(Ordering::Acquire) == gen_before { pos } else { 0.0 };
        // The decoder may already have read to the end: what is buffered gets dropped, so the song is not
        // over yet, and the re-seek decodes the ending again. Under end_lock until `rate_epoch` is bumped, so
        // the decoder can't mark the end in between (see `Shared::end_lock`).
        let _end = shared.end_lock.lock().unwrap();
        shared.cancel_end_unless_failed();
        shared.out_rate.store(rate, Ordering::Relaxed);
        // No stream runs now, so empty the ring here rather than trusting the new stream's first callback
        // (a slow Bluetooth start could outlast the decoder's flush wait and play old-rate audio).
        cons.lock().unwrap().clear();
        request_flush(shared, target_pos);
        shared.rate_epoch.fetch_add(1, Ordering::AcqRel);
    }
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

/// The format to open a speaker with. Prefer the device's native default config when it is stereo
/// F32 so CoreAudio never probes AUHAL formats (`supported_output_configs` triggers repeated
/// `SelectDevice` / `AudioConverter` churn on macOS) or fights the hardware sample rate (e.g.
/// forcing 44.1 kHz onto 48 kHz speakers or Bluetooth AirPods, which causes `StartIO` error 35
/// stalls). Our cubic resampler handles 44.1 kHz → 48 kHz cleanly in-process.
fn output_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, String> {
    if let Ok(def) = device.default_output_config()
        && def.channels() as usize == CHANNELS
        && def.sample_format() == cpal::SampleFormat::F32
    {
        return Ok(def);
    }
    device
        .supported_output_configs()
        .map_err(|e| e.to_string())?
        .filter(|c| c.channels() as usize == CHANNELS && c.sample_format() == cpal::SampleFormat::F32)
        .find(|c| (c.min_sample_rate().0..=c.max_sample_rate().0).contains(&48_000))
        .map(|c| c.with_sample_rate(cpal::SampleRate(48_000)))
        .or_else(|| {
            device
                .supported_output_configs()
                .ok()?
                .find(|c| c.channels() as usize == CHANNELS && c.sample_format() == cpal::SampleFormat::F32)
                .map(|c| c.with_max_sample_rate())
        })
        .or_else(|| device.default_output_config().ok())
        .ok_or_else(|| "no usable output format".to_owned())
}

/// Real-time audio callback state: no locks, no allocations, smooth gain ramps and de-click tails.
struct CallbackState {
    gain: f32,
    /// Last output sample emitted per channel, decayed smoothly to 0 on flush or underrun.
    last: [f32; CHANNELS],
    /// Remaining decay factor in `0.0..=1.0` for `last` after an abrupt stop.
    declick: f32,
}

impl CallbackState {
    fn new() -> Self {
        Self { gain: 0.0, last: [0.0; CHANNELS], declick: 0.0 }
    }

    #[inline]
    fn write_tail(&mut self, chunk: &mut [f32]) {
        if self.declick > 0.0 {
            let decay_step = 1.0 / DECLICK_FRAMES;
            self.declick = (self.declick - decay_step).max(0.0);
            let scale = self.declick;
            for (i, o) in chunk.iter_mut().enumerate() {
                *o = self.last[i.min(CHANNELS - 1)] * scale;
            }
            if self.declick == 0.0 {
                self.last = [0.0; CHANNELS];
            }
        } else {
            chunk.fill(0.0);
        }
    }

    fn start_declick(&mut self) {
        if self.declick > 0.0 {
            // Preserve the current decayed amplitude if a second stop arrives mid-tail so it never jumps up.
            self.last = [self.last[0] * self.declick, self.last[1] * self.declick];
        }
        if self.last[0] != 0.0 || self.last[1] != 0.0 {
            self.declick = 1.0;
        }
    }

    fn render(&mut self, out: &mut [f32], out_channels: usize, cons: &mut HeapCons<f32>, s: &Shared) {
        let step = 1.0 / RAMP_FRAMES;
        let mut frame = [0f32; CHANNELS];
        if s.flush.load(Ordering::Acquire) {
            cons.clear();
            s.played.store(0, Ordering::Relaxed);
            // Set buffering atomically after clearing the old ring so an earlier callback can never
            // prematurely clear `buffering` against the previous track's buffered audio.
            let rate = s.out_rate.load(Ordering::Relaxed);
            s.rebuffer_samples.store(prebuffer_samples(rate, START_PREBUFFER_MS), Ordering::Relaxed);
            s.buffering.store(true, Ordering::Release);
            s.flush.store(false, Ordering::Release);
            // Reset gain so the next track or seek fades in cleanly, and decay any held sample to 0.
            self.gain = 0.0;
            self.start_declick();
        }
        if s.buffering.load(Ordering::Acquire) {
            let need = s.rebuffer_samples.load(Ordering::Relaxed) as usize;
            if cons.occupied_len() >= need || s.eof.load(Ordering::Acquire) {
                s.buffering.store(false, Ordering::Release);
            } else {
                for chunk in out.chunks_mut(out_channels) {
                    self.write_tail(chunk);
                }
                return;
            }
        }
        let playing = s.playing.load(Ordering::Relaxed);
        let target = if playing { load_f32(&s.volume) } else { 0.0 };
        let mut played = 0u64;
        let mut underran = false;
        for chunk in out.chunks_mut(out_channels) {
            if underran {
                self.write_tail(chunk);
                continue;
            }
            let next_gain = if self.gain < target { (self.gain + step).min(target) } else { (self.gain - step).max(target) };
            // Fully faded out while paused: stop consuming, so the position holds still.
            if !playing && next_gain == 0.0 {
                self.gain = 0.0;
                self.write_tail(chunk);
                continue;
            }
            if cons.pop_slice(&mut frame) == CHANNELS {
                self.gain = next_gain;
                self.declick = 0.0;
                played += 1;
                let l = frame[0] * self.gain;
                let r = frame[1] * self.gain;
                self.last = [l, r];
                for (i, o) in chunk.iter_mut().enumerate() {
                    *o = if i == 0 { l } else { r };
                }
            } else {
                // Mid-song underrun (not EOF): decay the last sample smoothly to zero and rebuffer
                // ~250 ms before ramping back in, eliminating hard-zero click/stutter loops.
                underran = true;
                self.gain = 0.0;
                self.start_declick();
                if !s.eof.load(Ordering::Acquire) {
                    let rate = s.out_rate.load(Ordering::Relaxed);
                    s.rebuffer_samples.store(prebuffer_samples(rate, UNDERRUN_PREBUFFER_MS), Ordering::Relaxed);
                    s.buffering.store(true, Ordering::Release);
                }
                self.write_tail(chunk);
            }
        }
        s.played.fetch_add(played, Ordering::Relaxed);
        // The epoch first, then eof (see `Shared::cancel_end`): an end seen here is recorded under the epoch it
        // belongs to, even if a load or seek lands in between.
        let epoch = s.end_epoch.load(Ordering::Acquire);
        if s.eof.load(Ordering::Acquire) && cons.is_empty() {
            s.finished_at.store(epoch, Ordering::Release);
        }
    }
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
    let mut state = CallbackState::new();
    let stream = device
        .build_output_stream(
            &config.config(),
            move |out: &mut [f32], _| {
                // Only a speaker change holds this lock, and it closes this stream first: never waits.
                let Ok(mut cons) = cons.try_lock() else {
                    out.fill(0.0);
                    return;
                };
                state.render(out, out_channels, &mut cons, &s);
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

/// Ask the callback to drop buffered audio, enter start prebuffering, and restart position at `base`.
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

fn push_for_gen(shared: &Shared, producer: &Mutex<HeapProd<f32>>, generation: u64, samples: &[f32]) -> Option<usize> {
    let mut prod = producer.lock().unwrap();
    if shared.track_gen.load(Ordering::Acquire) != generation {
        return None;
    }
    Some(prod.push_slice(samples))
}

fn probe_source(source: HttpSource) -> symphonia::core::errors::Result<Box<dyn FormatReader>> {
    // MP4 ftyp+moov+sidx+first moof fit in the first ~4 KB; a 64 KB probe/read buffer starts decoding
    // on the very first HTTP chunk instead of over-buffering 256 KB.
    let mss = MediaSourceStream::new(Box::new(source), MediaSourceStreamOptions { buffer_len: 64 * 1024 });
    let mut hint = Hint::new();
    hint.with_extension("m4a").mime_type("audio/mp4");
    symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions { enable_gapless: true, ..Default::default() }, &MetadataOptions::default())
        .map(|p| p.format)
}

/// Read the stream's header and get a reader for its packets.
///
/// Symphonia's ISO-MP4 reader walks every top-level atom when the source reports itself as
/// seekable, which forces a fragmented YouTube m4a (20–35 moof/mdat pairs) to finish downloading
/// before the first sample plays. Probe as non-seekable first so it stops right after `sidx`, then
/// turn seeking back on; if `moov` sits at the end of the file, fall back to a full seekable probe
/// reusing the same background download.
fn open_format(source: HttpSource) -> Result<Box<dyn FormatReader>, String> {
    let fallback = source.rewind_view();
    let seekable = source.seekable_flag();
    seekable.store(false, Ordering::Release);
    match probe_source(source) {
        Ok(format) => {
            seekable.store(true, Ordering::Release);
            Ok(format)
        }
        // I/O failure (cancelled, 404, connection lost): retrying the same download won't help.
        // Never put the URL in a message: it carries the token as `?t=`.
        Err(symphonia::core::errors::Error::IoError(e)) => Err(format!("can't read the stream: {e}")),
        Err(_) => probe_source(fallback).map_err(|e| format!("can't read the stream: {e}")),
    }
}

fn decode_track(
    shared: Arc<Shared>,
    producer: Arc<Mutex<HeapProd<f32>>>,
    generation: u64,
    cancel: Arc<AtomicBool>,
    seek: Arc<Mutex<Option<f64>>>,
    source: HttpSource,
) {
    let stale = || cancel.load(Ordering::Relaxed) || shared.track_gen.load(Ordering::Acquire) != generation;
    // The speaker rate this decoder resamples for, as a `rate_epoch` count. Read before `out_rate` (below): a
    // switch after this read shows up as a new count and re-syncs.
    let seen_rate = Cell::new(shared.rate_epoch.load(Ordering::Acquire));
    let rate_moved = || shared.rate_epoch.load(Ordering::Acquire) != seen_rate.get();
    // Under the producer lock, like `push_for_gen`: `load`/`stop` bump the generation and clear eof under it,
    // so a decoder that is replaced can't set eof (or an error) again after they cleared it.
    // The end of the stream is not the end when a seek came in after this pass's seek check: `seek` asks for it
    // under the same lock, so either this sees it (and the loop goes to it) or the seek clears this eof after.
    // The same for a speaker rate switch (`rate_epoch`, bumped under end_lock): the loop re-decodes the ending.
    let mark_end = |msg: Option<String>| {
        let _prod = producer.lock().unwrap();
        let _end = shared.end_lock.lock().unwrap();
        if stale() {
            return;
        }
        match msg {
            Some(msg) => {
                *shared.error.lock().unwrap() = Some(msg);
                shared.track_failed.store(true, Ordering::Release);
            }
            None if seek.lock().unwrap().is_some() || rate_moved() => return,
            None => {}
        }
        shared.eof.store(true, Ordering::Release);
    };
    let fail = |msg: String| mark_end(Some(msg));
    // `load` asked for the flush; nothing of this track is pushed until the callback did it.
    wait_flushed(&shared, &cancel);
    if stale() {
        return;
    }
    let mut format = match open_format(source) {
        Ok(f) => f,
        Err(e) => return fail(e),
    };
    let Some(track) = format.default_track().cloned() else { return fail("no audio track".into()) };
    let params = &track.codec_params;
    let in_rate = params.sample_rate.unwrap_or(44_100);
    if !stale() {
        let n_frames = params.n_frames.filter(|&n| n > 0);
        if let (Some(n), Some(tb)) = (n_frames, params.time_base) {
            let t = tb.calc_time(n);
            store_f64(&shared.duration, t.seconds as f64 + t.frac);
        } else if let Some(n) = n_frames {
            store_f64(&shared.duration, n as f64 / in_rate as f64);
        }
    }
    let mut decoder = match symphonia::default::get_codecs().make(params, &DecoderOptions::default()) {
        Ok(d) => d,
        Err(e) => return fail(format!("can't decode: {e}")),
    };
    let mut ratio = in_rate as f64 / shared.out_rate.load(Ordering::Relaxed) as f64;
    let mut resampler = Cubic::new(ratio);
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut stereo: Vec<f32> = Vec::with_capacity(8192);
    let mut out: Vec<f32> = Vec::with_capacity(8192);

    loop {
        if stale() {
            return;
        }
        // A new speaker with another sample rate: what is buffered was made for the old one. Start again from
        // where the music is, resampled for the new speaker.
        let rate_now = shared.rate_epoch.load(Ordering::Acquire);
        if rate_now != seen_rate.get() {
            seen_rate.set(rate_now);
            ratio = in_rate as f64 / shared.out_rate.load(Ordering::Relaxed) as f64;
            resampler = Cubic::new(ratio);
            let mut pending = seek.lock().unwrap();
            if pending.is_none() {
                *pending = Some(shared.position());
            }
        }
        // Taken out first: in an `if let` scrutinee the guard would stay held across `format.seek` (which can
        // wait on a slow download) and the flush, and `NativePlayer::seek` on the UI thread waits for this lock.
        let pending = seek.lock().unwrap().take();
        if let Some(to) = pending {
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
            if stale() {
                return;
            }
            decoder.reset();
            resampler.reset();
            shared.cancel_end();
            flush_and_wait(&shared, landed.unwrap_or(to), &cancel);
        }
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(symphonia::core::errors::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                mark_end(None);
                // Stay alive so a seek after the end still works.
                while !stale()
                    && seek.lock().unwrap().is_none()
                    && !rate_moved()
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
            if stale() || seek.lock().unwrap().is_some() || rate_moved() {
                break;
            }
            let Some(pushed) = push_for_gen(&shared, &producer, generation, &samples[off..]) else {
                return;
            };
            off += pushed;
            if off < samples.len() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

/// Stereo 4-point Catmull-Rom cubic resampler: C1-continuous across packet boundaries and far
/// cleaner than linear interpolation when converting 44.1 kHz AAC to macOS's native 48 kHz output.
struct Cubic {
    ratio: f64,
    pos: f64,
    /// Last 3 stereo frames before the current input buffer (`[t-3, t-2, t-1]`).
    hist: [[f32; 2]; 3],
    primed: bool,
}

impl Cubic {
    fn new(ratio: f64) -> Self {
        Self { ratio, pos: 0.0, hist: [[0.0; 2]; 3], primed: false }
    }
    fn reset(&mut self) {
        self.pos = 0.0;
        self.hist = [[0.0; 2]; 3];
        self.primed = false;
    }
    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let frames = input.len() / 2;
        if frames == 0 {
            return;
        }
        if !self.primed {
            let first = [input[0], input[1]];
            self.hist = [first; 3];
            self.primed = true;
        }
        let sample_at = |idx: isize, c: usize, hist: &[[f32; 2]; 3]| -> f32 {
            if idx < 0 {
                hist[(3 + idx).clamp(0, 2) as usize][c]
            } else {
                let k = (idx as usize).min(frames - 1);
                input[k * 2 + c]
            }
        };
        // Stop with 2 frames of lookahead (`i + 2 < frames`) so `y3` is always a real sample from
        // this packet and never clamped at packet boundaries; `self.hist` holds 3 trailing frames
        // (`[t-3, t-2, t-1]`), so the next packet continues seamlessly from `pos` in `[-2.0, -1.0)`.
        let limit = frames as f64;
        while self.pos + 2.0 < limit {
            let i = self.pos.floor() as isize;
            let t = (self.pos - i as f64) as f32;
            for c in 0..2 {
                let y0 = sample_at(i - 1, c, &self.hist);
                let y1 = sample_at(i, c, &self.hist);
                let y2 = sample_at(i + 1, c, &self.hist);
                let y3 = sample_at(i + 2, c, &self.hist);
                let a0 = -0.5 * y0 + 1.5 * y1 - 1.5 * y2 + 0.5 * y3;
                let a1 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
                let a2 = -0.5 * y0 + 0.5 * y2;
                let a3 = y1;
                out.push(((a0 * t + a1) * t + a2) * t + a3);
            }
            self.pos += self.ratio;
        }
        self.pos -= frames as f64;
        for k in 0..3 {
            let src = frames as isize - 3 + k as isize;
            self.hist[k] = [sample_at(src, 0, &self.hist), sample_at(src, 1, &self.hist)];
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
        // Serialize generation bump + flush request against `push_for_gen` so an old decode thread
        // that just passed its generation check finishes its ~µs ring memcpy before `flush` is raised.
        let generation = {
            let _prod = self.producer.lock().unwrap();
            let g = s.track_gen.fetch_add(1, Ordering::AcqRel) + 1;
            *s.error.lock().unwrap() = None;
            s.track_failed.store(false, Ordering::Release);
            s.cancel_end();
            store_f64(&s.duration, f64::NAN);
            request_flush(s, 0.0);
            g
        };
        let cancel = Arc::new(AtomicBool::new(false));
        // Reuse the pre-warmed HTTP stream when it matches this track and hasn't failed; else open fresh.
        let source = match self.preloaded.take() {
            Some((u, src)) if u == stream_url && !src.has_error() => src,
            Some((_, old)) => {
                old.shared().cancel.store(true, Ordering::Relaxed);
                HttpSource::open(stream_url, None)
            }
            None => HttpSource::open(stream_url, None),
        };
        let seek = Arc::new(Mutex::new(None));
        self.current = Some(TrackHandle { cancel: cancel.clone(), seek: seek.clone(), source: source.shared().clone() });
        let (shared, producer) = (s.clone(), self.producer.clone());
        std::thread::Builder::new()
            .name("tapedeck-decode".into())
            .spawn(move || decode_track(shared, producer, generation, cancel, seek, source))
            .expect("spawn decode thread");
        s.playing.store(true, Ordering::Relaxed);
    }
    fn preload(&mut self, stream_url: &str) {
        if self.preloaded.as_ref().is_some_and(|(u, src)| u == stream_url && !src.has_error()) {
            return;
        }
        if let Some((_, old)) = self.preloaded.take() {
            old.shared().cancel.store(true, Ordering::Relaxed);
        }
        self.preloaded = Some((stream_url.to_owned(), HttpSource::open(stream_url, None)));
    }
    fn play(&mut self) {
        self.shared.playing.store(true, Ordering::Relaxed);
    }
    fn pause(&mut self) {
        self.shared.playing.store(false, Ordering::Relaxed);
    }
    fn stop(&mut self) {
        self.shared.playing.store(false, Ordering::Relaxed);
        if let Some(old) = self.current.take() {
            old.cancel.store(true, Ordering::Relaxed);
            old.source.cancel.store(true, Ordering::Relaxed);
        }
        if let Some((_, old)) = self.preloaded.take() {
            old.shared().cancel.store(true, Ordering::Relaxed);
        }
        let _prod = self.producer.lock().unwrap();
        self.shared.track_gen.fetch_add(1, Ordering::AcqRel);
        // Nothing plays after a stop, so nothing is ending or failed: like `load`.
        *self.shared.error.lock().unwrap() = None;
        self.shared.track_failed.store(false, Ordering::Release);
        self.shared.cancel_end();
        request_flush(&self.shared, 0.0);
    }
    fn seek(&mut self, seconds: f64) {
        if let Some(t) = &self.current {
            // Under the producer lock, against the decoder's "no seek pending, so this is the end" (`mark_end`).
            let _prod = self.producer.lock().unwrap();
            *t.seek.lock().unwrap() = Some(seconds);
            // Not at the end any more from now on: the app must not see "finished" (and move to the next
            // song) in the moment before the decoder gets to the seek.
            self.shared.cancel_end_unless_failed();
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
    fn is_draining(&self) -> bool {
        self.shared.eof.load(Ordering::Acquire)
    }
    fn is_finished(&self) -> bool {
        self.shared.finished()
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
            preloaded: None,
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
            preloaded: None,
            speakers: Arc::new(Speakers { want: Mutex::new(None), open: Mutex::new(None), reopen: AtomicBool::new(false) }),
            out_thread: None,
        };
        p.load("http://127.0.0.1:9/never");
        // A song that failed to load (what the decoder's `fail` leaves): it stays finished with its error (the
        // app keeps a never-started failed song current with Retry), and no decoder is left to set it again,
        // so a seek must not clear it. (The decoder here is
        // still retrying the dead address for many seconds, so it doesn't touch these meanwhile.)
        *p.shared.error.lock().unwrap() = Some("can't read the stream".into());
        p.shared.track_failed.store(true, Ordering::Release);
        p.shared.set_finished();
        p.seek(30.0);
        assert!(p.is_finished(), "a seek after a failed load would leave playback stuck");
        // A song that plays: a seek back clears it at once.
        *p.shared.error.lock().unwrap() = None;
        p.shared.track_failed.store(false, Ordering::Release);
        p.shared.eof.store(true, Ordering::Relaxed);
        p.seek(30.0);
        assert!(!p.is_finished());
    }

    #[test]
    fn is_draining_reflects_decoder_eof_until_seek_or_load() {
        let (producer, _consumer) = HeapRb::<f32>::new(64).split();
        let mut p = NativePlayer {
            shared: Arc::new(Shared::new(44_100)),
            producer: Arc::new(Mutex::new(producer)),
            current: None,
            preloaded: None,
            speakers: Arc::new(Speakers { want: Mutex::new(None), open: Mutex::new(None), reopen: AtomicBool::new(false) }),
            out_thread: None,
        };
        assert!(!p.is_draining());
        p.load("http://127.0.0.1:9/never");
        assert!(!p.is_draining());
        p.shared.eof.store(true, Ordering::Release);
        assert!(p.is_draining());
        p.seek(10.0);
        assert!(!p.is_draining());
        p.shared.eof.store(true, Ordering::Release);
        assert!(p.is_draining());
        p.load("http://127.0.0.1:9/next");
        assert!(!p.is_draining());
        // A stop at the end of a song: neither draining nor finished afterwards.
        p.shared.eof.store(true, Ordering::Release);
        p.shared.set_finished();
        assert!(p.is_draining());
        assert!(p.is_finished());
        p.stop();
        assert!(!p.is_draining());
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
            preloaded: None,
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
        let mut r = Cubic::new(44_100.0 / 48_000.0);
        let input = vec![0.5f32; 441 * 2];
        let mut out = Vec::new();
        r.process(&input, &mut out);
        r.process(&input, &mut out);
        let frames = out.len() / 2;
        assert!((956..=962).contains(&frames), "{frames}");
        assert!(out.iter().all(|s| (s - 0.5).abs() < 1e-5));
    }

    #[test]
    fn resampler_is_exact_across_packet_boundaries() {
        // Chunked packet-by-packet resampling of a sine wave must match single-buffer resampling
        // sample-for-sample (no boundary clamping artifacts on y3).
        let total_frames = 2048usize;
        let mut full = Vec::with_capacity(total_frames * 2);
        for i in 0..total_frames {
            let v = (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 44_100.0).sin() as f32;
            full.push(v);
            full.push(-v);
        }
        let mut whole = Cubic::new(44_100.0 / 48_000.0);
        let mut out_whole = Vec::new();
        whole.process(&full, &mut out_whole);

        let mut chunked = Cubic::new(44_100.0 / 48_000.0);
        let mut out_chunked = Vec::new();
        for pkt in full.chunks(512) {
            chunked.process(pkt, &mut out_chunked);
        }
        assert_eq!(out_whole.len(), out_chunked.len());
        let max_diff = out_whole
            .iter()
            .zip(&out_chunked)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_diff < 1e-5, "packet boundary discontinuity: max_diff={max_diff}");
    }

    /// The race the end epoch closes: a callback reads the epoch, `load` clears eof and opens a new epoch, and
    /// only then does the callback record "finished" (under the old epoch). The new song must not read as
    /// finished; its own end, seen by a later callback, must.
    #[test]
    fn a_finished_recorded_under_an_old_epoch_never_counts() {
        let s = Shared::new(48_000);
        s.eof.store(true, Ordering::Release);
        let seen_by_callback = s.end_epoch.load(Ordering::Acquire);
        s.cancel_end();
        s.finished_at.store(seen_by_callback, Ordering::Release);
        assert!(!s.finished(), "an end from before the load counted for the new song");
        s.eof.store(true, Ordering::Release);
        let (_prod, mut cons) = HeapRb::<f32>::new(64).split();
        let mut cb = CallbackState::new();
        let mut out = vec![0.0f32; 64];
        cb.render(&mut out, 2, &mut cons, &s);
        assert!(s.finished(), "the new song's own end must count");
        // A speaker switch (or seek) after a failed song keeps it finished: no decoder is left to end it again.
        s.track_failed.store(true, Ordering::Release);
        s.cancel_end_unless_failed();
        assert!(s.finished(), "a rate switch after a failed song would leave playback stuck");
        s.track_failed.store(false, Ordering::Release);
        // "No audio output device" is not a failed song: a switch when the speaker comes back still clears the end.
        *s.error.lock().unwrap() = Some("no audio output device".into());
        s.cancel_end_unless_failed();
        assert!(!s.finished());
    }

    #[test]
    fn callback_prebuffers_and_fades_in_without_click() {
        let rb = HeapRb::<f32>::new(2048);
        let (mut prod, mut cons) = rb.split();
        let s = Shared::new(48_000);
        s.playing.store(true, Ordering::Relaxed);
        s.rebuffer_samples.store(400, Ordering::Relaxed);
        s.buffering.store(true, Ordering::Release);
        let mut cb = CallbackState::new();
        // Fewer than 400 samples buffered: stays silent and holds position at 0.
        prod.push_slice(&vec![0.8f32; 200]);
        let mut out = vec![0.0f32; 128];
        cb.render(&mut out, 2, &mut cons, &s);
        assert!(out.iter().all(|&v| v == 0.0));
        assert_eq!(s.played.load(Ordering::Relaxed), 0);
        assert!(s.buffering.load(Ordering::Acquire));
        // Reach threshold: begins playing with a smooth ramp from ~0 (never jumping straight to 0.8).
        prod.push_slice(&vec![0.8f32; 300]);
        cb.render(&mut out, 2, &mut cons, &s);
        assert!(!s.buffering.load(Ordering::Acquire));
        assert!(out[0] > 0.0 && out[0] < 0.02, "first sample must ramp in, got {}", out[0]);
        assert!(out[out.len() - 2] > out[0], "ramp must climb smoothly");
    }

    #[test]
    fn callback_declicks_and_rebuffers_on_mid_song_underrun() {
        let rb = HeapRb::<f32>::new(2048);
        let (mut prod, mut cons) = rb.split();
        let s = Shared::new(48_000);
        s.playing.store(true, Ordering::Relaxed);
        let mut cb = CallbackState::new();
        cb.gain = 1.0;
        // Only 10 stereo frames in the ring: mid-song underrun inside a 64-frame callback.
        prod.push_slice(&vec![0.8f32; 20]);
        let mut out = vec![0.0f32; 128];
        cb.render(&mut out, 2, &mut cons, &s);
        assert!(s.buffering.load(Ordering::Acquire), "must enter rebuffer mode on underrun");
        assert_eq!(cb.gain, 0.0, "gain must reset so recovery ramps back in");
        // Right after the last real sample (index 18, value 0.8), the next frame (index 20) must decay
        // smoothly rather than snapping straight to 0.0.
        assert!((out[18] - 0.8).abs() < 1e-5);
        assert!(out[20] > 0.7 && out[20] < 0.8, "underrun must decay smoothly, got {}", out[20]);
        assert!(out[out.len() - 2] < out[20], "decay tail must fall toward zero");
    }

    #[test]
    fn callback_flush_resets_gain_and_declicks() {
        let rb = HeapRb::<f32>::new(1024);
        let (mut prod, mut cons) = rb.split();
        let s = Shared::new(48_000);
        s.playing.store(true, Ordering::Relaxed);
        let mut cb = CallbackState::new();
        cb.gain = 1.0;
        cb.last = [0.6, 0.6];
        prod.push_slice(&vec![0.6f32; 200]);
        request_flush(&s, 0.0);
        let mut out = vec![0.0f32; 64];
        cb.render(&mut out, 2, &mut cons, &s);
        assert!(!s.flush.load(Ordering::Acquire));
        assert!(cons.is_empty());
        assert_eq!(cb.gain, 0.0);
        assert!(out[0] > 0.5 && out[0] < 0.6, "flush must decay last sample smoothly, got {}", out[0]);
    }

    #[test]
    fn volume_zero_advances_position_and_stays_silent() {
        let rb = HeapRb::<f32>::new(2048);
        let (mut prod, mut cons) = rb.split();
        let s = Shared::new(48_000);
        s.playing.store(true, Ordering::Relaxed);
        store_f32(&s.volume, 0.0);
        let mut cb = CallbackState::new();
        prod.push_slice(&vec![0.8f32; 256]);
        let mut out = vec![1.0f32; 128];
        cb.render(&mut out, 2, &mut cons, &s);
        assert!(out.iter().all(|&v| v == 0.0), "muted playback must output silence");
        assert_eq!(s.played.load(Ordering::Relaxed), 64, "volume 0 must keep advancing position");
        assert_eq!(cons.occupied_len(), 128, "muted playback must consume buffered samples");
        // Pausing still freezes position once faded out.
        s.playing.store(false, Ordering::Relaxed);
        cb.render(&mut out, 2, &mut cons, &s);
        assert_eq!(s.played.load(Ordering::Relaxed), 64, "paused playback must hold position still");
        assert_eq!(cons.occupied_len(), 128, "paused playback must stop consuming samples");
    }

    #[test]
    fn stale_track_generation_is_rejected_by_producer() {
        let rb = HeapRb::<f32>::new(256);
        let (prod, cons) = rb.split();
        let prod = Mutex::new(prod);
        let s = Shared::new(48_000);
        s.track_gen.store(2, Ordering::Release);
        assert_eq!(push_for_gen(&s, &prod, 1, &[0.5, 0.5]), None);
        assert!(cons.is_empty());
        assert_eq!(push_for_gen(&s, &prod, 2, &[0.5, 0.5]), Some(2));
        assert_eq!(cons.occupied_len(), 2);
    }

    #[test]
    fn preload_reuses_matching_source_and_cancels_mismatched() {
        let (producer, _consumer) = HeapRb::<f32>::new(64).split();
        let mut p = NativePlayer {
            shared: Arc::new(Shared::new(48_000)),
            producer: Arc::new(Mutex::new(producer)),
            current: None,
            preloaded: None,
            speakers: Arc::new(Speakers { want: Mutex::new(None), open: Mutex::new(None), reopen: AtomicBool::new(false) }),
            out_thread: None,
        };
        p.preload("http://127.0.0.1:9/next");
        let pre_shared = p.preloaded.as_ref().unwrap().1.shared().clone();
        // Matching load consumes the preloaded source instead of cancelling it.
        p.load("http://127.0.0.1:9/next");
        assert!(p.preloaded.is_none());
        assert!(!pre_shared.cancel.load(Ordering::Relaxed));
        assert!(Arc::ptr_eq(&p.current.as_ref().unwrap().source, &pre_shared));
        // Mismatched load cancels the unused preloaded source.
        p.preload("http://127.0.0.1:9/other");
        let unused = p.preloaded.as_ref().unwrap().1.shared().clone();
        p.load("http://127.0.0.1:9/different");
        assert!(unused.cancel.load(Ordering::Relaxed));
    }

    /// Laid out like YouTube's m4a: ftyp, moov, sidx, then eight 1 s moof+mdat fragments (a quiet 440 Hz tone).
    const FRAGMENTED: &[u8] = include_bytes!("../tests/fixtures/fragmented.m4a");
    /// A plain MP4 with its index (moov) after the audio, as ffmpeg writes by default.
    const MOOV_AT_END: &[u8] = include_bytes!("../tests/fixtures/moov-at-end.m4a");

    /// A one-connection server: says the whole length, sends the first `send` bytes, then keeps the connection
    /// open and silent for `hold` (a slow link that has not delivered the rest yet).
    fn serve(body: &'static [u8], send: usize, hold: Duration) -> String {
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/s", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut line = String::new();
            while r.read_line(&mut line).is_ok_and(|n| n > 0) && line.trim() != "" {
                line.clear();
            }
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\n\r\n", body.len());
            let _ = c.write_all(head.as_bytes());
            let _ = c.write_all(&body[..send]);
            let _ = c.flush();
            std::thread::sleep(hold);
        });
        url
    }

    /// First packet decoded, and the seconds the reader says the song lasts.
    fn first_sound(source: HttpSource) -> Result<(usize, f64), String> {
        let mut format = open_format(source)?;
        let track = format.default_track().cloned().ok_or("no track")?;
        let tb = track.codec_params.time_base.ok_or("no time base")?;
        let t = tb.calc_time(track.codec_params.n_frames.ok_or("no length")?);
        let mut dec = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(|e| e.to_string())?;
        loop {
            let packet = format.next_packet().map_err(|e| e.to_string())?;
            let frames = dec.decode(&packet).map_err(|e| e.to_string())?.frames();
            if frames > 0 {
                return Ok((frames, t.seconds as f64 + t.frac));
            }
        }
    }

    /// On a slow link the first sound must not wait for the whole song: YouTube's m4a has its fragment headers spread
    /// over the file, and reading all of them first meant downloading all of it (12 s on a 2.4 Mbit/s link).
    #[test]
    fn sound_starts_before_the_whole_song_arrives() {
        // ftyp + moov + sidx + the first two fragments; the other six are still on their way.
        let url = serve(FRAGMENTED, 7722, Duration::from_secs(10));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(first_sound(HttpSource::open(&url, None))));
        let got = rx.recv_timeout(Duration::from_secs(3)).expect("waited for the rest of the song before playing");
        let (frames, secs) = got.expect("the first fragment decodes");
        assert!(frames > 0);
        assert!((secs - 8.0).abs() < 0.2, "length {secs}");
    }

    /// A file with its index at the end can only be read by looking at the end: that still works.
    #[test]
    fn a_file_with_its_index_at_the_end_still_plays() {
        let url = serve(MOOV_AT_END, MOOV_AT_END.len(), Duration::ZERO);
        let (frames, secs) = first_sound(HttpSource::open(&url, None)).expect("moov after mdat still opens");
        assert!(frames > 0);
        assert!((secs - 2.0).abs() < 0.2, "length {secs}");
    }

    /// After the quick start, seeking inside the song still lands where asked.
    #[test]
    fn a_quick_start_can_still_seek() {
        let url = serve(FRAGMENTED, FRAGMENTED.len(), Duration::ZERO);
        let mut format = open_format(HttpSource::open(&url, None)).unwrap();
        let track = format.default_track().cloned().unwrap();
        for to in [5.0f64, 1.5, 6.5] {
            let time = Time { seconds: to.trunc() as u64, frac: to.fract() };
            let s = format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(track.id) }).expect("seek");
            let t = track.codec_params.time_base.unwrap().calc_time(s.actual_ts);
            let landed = t.seconds as f64 + t.frac;
            assert!((landed - to).abs() < 0.1, "asked {to}, landed {landed}");
            assert!(format.next_packet().is_ok(), "a packet follows the seek to {to}");
        }
    }

    /// After the quick start, playing straight through a fragmented m4a reaches EOF cleanly.
    #[test]
    fn a_quick_start_plays_to_the_end() {
        let url = serve(FRAGMENTED, FRAGMENTED.len(), Duration::ZERO);
        let mut format = open_format(HttpSource::open(&url, None)).unwrap();
        let track = format.default_track().cloned().unwrap();
        let rate = track.codec_params.sample_rate.unwrap() as f64;
        let mut dec = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).unwrap();
        let mut total_frames = 0usize;
        loop {
            match format.next_packet() {
                Ok(packet) => {
                    total_frames += dec.decode(&packet).unwrap().frames();
                }
                Err(symphonia::core::errors::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    break;
                }
                Err(e) => panic!("unexpected error before EOF: {e}"),
            }
        }
        let secs = total_frames as f64 / rate;
        assert!((secs - 8.0).abs() < 0.3, "decoded {secs:.2} s from an 8 s fixture");
    }
}
