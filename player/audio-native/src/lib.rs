//! Desktop audio: HTTP stream → symphonia (AAC in MP4, MP3) → ring buffer → cpal.
//! A song (`load`) is kept whole in memory (`source`); of a book or a podcast (`load_at`) only the part around the
//! place being played is (`ranged`, `book`).
//!
//! Smoothness rules this file keeps:
//! - One output stream at a time. Tracks change by swapping what feeds the ring
//!   buffer, never by reopening the device; only a speaker change (picked, or the
//!   system default moving while "System default" is picked, or headphones back in
//!   full quality after a call) reopens it.
//! - A paused player lets the output go after a second (macOS, Windows): AirPods move to the phone only from a silent
//!   Mac, and a Windows PC goes to sleep only when no output runs.
//! - Headphones that go away pause the song (`outputs`); it never goes on by itself on the speakers.
//! - The audio callback never locks, allocates or waits. It only pops samples.
//! - Every gain change (pause, play, volume, seek, track change) is a short
//!   ramp, so nothing clicks.

mod book;
mod outputs;
mod ranged;
mod source;
#[cfg(target_os = "macos")]
mod spatial;
mod stretch;
mod tap;

use book::Book;
use cpal::traits::{DeviceTrait, StreamTrait};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use source::HttpSource;
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};
use stretch::Stretcher;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{
    CODEC_TYPE_AAC, CODEC_TYPE_ALAC, CODEC_TYPE_EAC3, CODEC_TYPE_FLAC, CODEC_TYPE_MP1, CODEC_TYPE_MP2, CODEC_TYPE_MP3,
    CODEC_TYPE_OPUS, CodecParameters, CodecType, Decoder, DecoderOptions,
};
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, Track};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;
use tapedeck_core::AudioBackend;
use tapedeck_core::audio::StreamInfo;

const CHANNELS: usize = 2;
/// Left and right on most outputs: the first two channels.
const FRONT: [usize; CHANNELS] = [0, 1];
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
/// How much is decoded ahead while the speed can change: a new speed is heard after this long.
const SPEED_LAG_MS: u32 = 400;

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

const NO_OUTPUT: &str = "no audio output device";

/// How often the output thread looks for a new system default speaker or a lost device.
const DEVICE_CHECK: Duration = Duration::from_millis(700);
/// How long a moved system default is left alone before the stream follows it: when headphones go away the default
/// moves first, and the speakers must not start before that is known.
const SETTLE: Duration = Duration::from_millis(250);
/// How many looks (one per `DEVICE_CHECK`) a newly picked speaker gets to open before the system default plays instead:
/// one just plugged in can need a moment, one that another program holds may never open.
const PICK_TRIES: u32 = 3;
/// `Speakers::failed` of a picked speaker that did open. It is asked for as long as it is connected: the song must not
/// go on out loud on the default because the headphones it played on stopped answering.
const OPENED: u32 = u32::MAX;

/// How long after a pause the output stops. Apple (WWDC23 session 10233): "avoid
/// playing silence after the user pauses audio", at most two seconds; a Mac that plays on, even silence, keeps AirPods
/// from switching to the iPhone. A running output, silent or not, also keeps a Windows PC from going to sleep. Not on
/// Linux: ALSA devices often can't stop and go on.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const REST_AFTER: Option<Duration> = Some(Duration::from_secs(1));
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const REST_AFTER: Option<Duration> = None;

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
    /// Of those, the ones handed over but not heard yet (Spatial Audio takes them early; 0 for a plain output).
    ahead: AtomicU64,
    /// Hardware output latency (device latency + safety offset) in microseconds, updated off the callback thread.
    device_latency_us: AtomicU64,
    /// Playback timeline (base position, speed paces, duration, stream info, and gapless boundaries). Never touched by the callback.
    timeline: Mutex<Timeline>,
    /// How many times as fast to play (f32 bits). Stays for the next track.
    speed: AtomicU32,
    /// Lock-free, latency-aligned PCM beat energy tap (active only when `set_tap_enabled(true)`).
    tap: tap::Tap,
    /// Next track pre-opened in the background for instant load or seamless gapless handoff.
    preload: Mutex<Option<Arc<PreloadJob>>>,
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
    /// The current song's decoder failed (set with its error by `fail`).
    track_failed: AtomicBool,
    error: Mutex<Option<String>>,
    /// There is no speaker to play on. Apart from `error`, which is the song's: only the output thread takes this back.
    no_output: AtomicBool,
    /// The output thread, once it runs.
    out: OnceLock<Thread>,
}

const NOT_FINISHED: u64 = u64::MAX;

/// From output frame `frame` (since the last flush) on, the sound is from second `at` of the track, at `speed`.
struct Pace {
    frame: u64,
    at: f64,
    speed: f64,
}

/// A queued seamless track boundary at output frame `boundary_frame` (since the last flush).
struct Transition {
    id: u64,
    boundary_frame: u64,
    url: String,
    duration: Option<f64>,
    stream_info: Option<StreamInfo>,
}

/// Track position, metadata, and seamless gapless transitions. Always a leaf lock; never locked by the audio callback.
struct Timeline {
    base: f64,
    paces: Vec<Pace>,
    duration: Option<f64>,
    stream_info: Option<StreamInfo>,
    next_tx_id: u64,
    committed_tx_id: u64,
    pending: VecDeque<Transition>,
    ready_advances: VecDeque<String>,
}

impl Timeline {
    fn new() -> Self {
        Self {
            base: 0.0,
            paces: Vec::new(),
            duration: None,
            stream_info: None,
            next_tx_id: 1,
            committed_tx_id: 0,
            pending: VecDeque::new(),
            ready_advances: VecDeque::new(),
        }
    }

    fn advance_to(&mut self, heard: u64) {
        while self.pending.front().is_some_and(|tr| heard >= tr.boundary_frame) {
            let tr = self.pending.pop_front().unwrap();
            self.committed_tx_id = tr.id;
            self.duration = tr.duration;
            self.stream_info = tr.stream_info;
            self.ready_advances.push_back(tr.url);
        }
    }
}

struct PreparedTrack {
    format: Box<dyn FormatReader>,
    track: Track,
    decoder: Box<dyn Decoder>,
    duration: Option<f64>,
    stream_info: StreamInfo,
    in_rate: u32,
}

enum PreloadState {
    Preparing,
    Ready(PreparedTrack),
    Consumed,
    Failed(String),
}

struct PreloadJob {
    url: String,
    source: HttpSource,
    cancel: Arc<AtomicBool>,
    state: Mutex<PreloadState>,
    done: Condvar,
}

impl PreloadJob {
    fn start(url: &str) -> Arc<Self> {
        let source = HttpSource::open(url, None);
        Self::from_source(url, source)
    }

    fn from_source(url: &str, source: HttpSource) -> Arc<Self> {
        let job = Arc::new(Self {
            url: url.to_owned(),
            source: source.rewind_view(),
            cancel: Arc::new(AtomicBool::new(false)),
            state: Mutex::new(PreloadState::Preparing),
            done: Condvar::new(),
        });
        let bg = job.clone();
        std::thread::Builder::new()
            .name("tapedeck-preload".into())
            .spawn(move || {
                let prepared = prepare_song(&bg.source);
                let mut st = bg.state.lock().unwrap();
                if bg.cancel.load(Ordering::Acquire) {
                    *st = PreloadState::Consumed;
                } else {
                    *st = match prepared {
                        Ok(p) => PreloadState::Ready(p),
                        Err(e) => PreloadState::Failed(e),
                    };
                }
                bg.done.notify_all();
            })
            .expect("spawn preload thread");
        job
    }

    fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        self.source.shared().cancel_now();
        let _st = self.state.lock().unwrap();
        self.done.notify_all();
    }

    fn is_alive(&self) -> bool {
        if self.cancel.load(Ordering::Acquire) || self.source.has_error() {
            return false;
        }
        !matches!(*self.state.lock().unwrap(), PreloadState::Failed(_) | PreloadState::Consumed)
    }
}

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
            ahead: AtomicU64::new(0),
            device_latency_us: AtomicU64::new(0),
            timeline: Mutex::new(Timeline::new()),
            speed: f32_atomic(1.0),
            tap: tap::Tap::new(),
            preload: Mutex::new(None),
            eof: AtomicBool::new(false),
            end_epoch: AtomicU64::new(0),
            finished_at: AtomicU64::new(NOT_FINISHED),
            end_lock: Mutex::new(()),
            track_failed: AtomicBool::new(false),
            error: Mutex::new(None),
            no_output: AtomicBool::new(false),
            out: OnceLock::new(),
        }
    }

    /// Have the output thread look now: a pick, a play or pause, or a flush while the output rests.
    fn wake_output(&self) {
        if let Some(t) = self.out.get() {
            t.unpark();
        }
    }

    /// Do a flush that was asked for: drop what is buffered and wait for a start's worth of new audio. By the
    /// callback, or by the output thread while no callback runs.
    fn flush_now(&self, cons: &mut HeapCons<f32>) {
        cons.clear();
        self.played.store(0, Ordering::Relaxed);
        // Set buffering atomically after clearing the old ring so an earlier callback can never
        // prematurely clear `buffering` against the previous track's buffered audio.
        let rate = self.out_rate.load(Ordering::Relaxed);
        self.rebuffer_samples.store(prebuffer_samples(rate, START_PREBUFFER_MS), Ordering::Relaxed);
        self.buffering.store(true, Ordering::Release);
        self.flush.store(false, Ordering::Release);
    }

    fn set_device_latency_us(&self, us: u64) {
        self.device_latency_us.store(us, Ordering::Relaxed);
    }

    fn device_latency_frames(&self) -> u64 {
        let us = self.device_latency_us.load(Ordering::Relaxed);
        let rate = u64::from(self.out_rate.load(Ordering::Relaxed));
        if us == 0 || rate == 0 {
            return 0;
        }
        (u128::from(us) * u128::from(rate) / 1_000_000u128) as u64
    }

    fn heard_frames(&self) -> u64 {
        let queued = self.ahead.load(Ordering::Relaxed).saturating_add(self.device_latency_frames());
        self.played.load(Ordering::Relaxed).saturating_sub(queued)
    }

    fn position(&self) -> f64 {
        let heard = self.heard_frames();
        let rate = self.out_rate.load(Ordering::Relaxed) as f64;
        let secs = |frames: u64| if rate > 0.0 { frames as f64 / rate } else { 0.0 };
        let mut tl = self.timeline.lock().unwrap();
        tl.advance_to(heard);
        let pos = match tl.paces.iter().rev().find(|p| p.frame <= heard) {
            Some(p) => p.at + secs(heard - p.frame) * p.speed,
            None => tl.base + secs(heard),
        };
        pos.max(0.0)
    }

    fn duration(&self) -> Option<f64> {
        let heard = self.heard_frames();
        let mut tl = self.timeline.lock().unwrap();
        tl.advance_to(heard);
        tl.duration.filter(|d| d.is_finite())
    }

    fn stream_info(&self) -> Option<StreamInfo> {
        let heard = self.heard_frames();
        let mut tl = self.timeline.lock().unwrap();
        tl.advance_to(heard);
        tl.stream_info.clone()
    }

    fn take_gapless_advance(&self) -> Option<String> {
        let heard = self.heard_frames();
        let mut tl = self.timeline.lock().unwrap();
        tl.advance_to(heard);
        tl.ready_advances.pop_front()
    }

    fn transition_crossed(&self, tx_id: u64) -> bool {
        let heard = self.heard_frames();
        let mut tl = self.timeline.lock().unwrap();
        tl.advance_to(heard);
        tl.committed_tx_id >= tx_id
    }

    fn drop_preloaded(&self) {
        if let Some(old) = self.preload.lock().unwrap().take() {
            old.cancel();
        }
    }
}

struct TrackHandle {
    cancel: Arc<AtomicBool>,
    seek: Arc<Mutex<Option<f64>>>,
    /// Active source(s) (length 1 normally, briefly 2 during a gapless tail overlap).
    sources: Arc<Mutex<Vec<Download>>>,
}

/// What feeds a decoder.
enum Source {
    Song(HttpSource),
    Preloaded(Arc<PreloadJob>),
    Book(Arc<ranged::Shared>),
}

/// The handle on its download.
#[derive(Clone)]
enum Download {
    Song(Arc<source::Shared>),
    Book(Arc<ranged::Shared>),
}

impl TrackHandle {
    fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        for source in self.sources.lock().unwrap().iter() {
            match source {
                Download::Song(s) => s.cancel_now(),
                Download::Book(s) => s.cancel(),
            }
        }
    }
}

/// Which speaker the output thread should use, and what it uses now.
struct Speakers {
    /// Picked by name; `None` follows the system default.
    want: Mutex<Option<String>>,
    /// The device the stream is open on.
    open: Mutex<Option<String>>,
    /// Reopen now (a pick, or the device reported an error).
    reopen: AtomicBool,
    /// The person just picked one.
    picked: AtomicBool,
    /// How often the picked speaker was connected but would not open, up to `PICK_TRIES`, or `OPENED`.
    failed: AtomicU32,
    /// Counts the streams opened. A left CoreAudio stream lives on (see `OpenStream`) and reports its device's end
    /// hours later: only the newest stream's error counts.
    stream: AtomicU64,
    /// The output that went away while a song played, until the app asks (`take_lost_output`).
    lost: Mutex<Option<String>>,
    /// Play through macOS's Spatial Audio on headphones that have it.
    spatial: AtomicBool,
    /// The output (its key) that gave up on Spatial Audio at once: plain stereo until it is connected again.
    no_spatial: Mutex<Option<String>>,
}

impl Speakers {
    fn new() -> Self {
        Self {
            want: Mutex::new(None),
            open: Mutex::new(None),
            reopen: AtomicBool::new(false),
            picked: AtomicBool::new(false),
            failed: AtomicU32::new(0),
            stream: AtomicU64::new(0),
            lost: Mutex::new(None),
            spatial: AtomicBool::new(false),
            no_spatial: Mutex::new(None),
        }
    }
}

/// The open output. cpal's stream on a CoreAudio device keeps itself alive (its "device lost" listener owns a copy),
/// so dropping it does not stop it: a left speaker would go on taking samples from the ring. Pausing does stop it.
enum OpenStream {
    Cpal(cpal::Stream),
    #[cfg(target_os = "macos")]
    Spatial(spatial::Spatial),
}

impl StreamTrait for OpenStream {
    fn play(&self) -> Result<(), cpal::PlayStreamError> {
        match self {
            Self::Cpal(s) => s.play(),
            #[cfg(target_os = "macos")]
            Self::Spatial(s) => {
                s.set_playing(true);
                Ok(())
            }
        }
    }

    fn pause(&self) -> Result<(), cpal::PauseStreamError> {
        match self {
            Self::Cpal(s) => s.pause(),
            #[cfg(target_os = "macos")]
            Self::Spatial(s) => {
                s.set_playing(false);
                Ok(())
            }
        }
    }
}

impl Drop for OpenStream {
    fn drop(&mut self) {
        let _ = self.pause();
    }
}

/// Stops the output a little after a pause and starts it again on play (`REST_AFTER`).
#[derive(Default)]
struct Rest {
    paused_at: Option<Instant>,
    resting: bool,
}

impl Rest {
    /// False when the output can't start again.
    fn step(&mut self, stream: &impl StreamTrait, shared: &Shared, cons: &Mutex<HeapCons<f32>>) -> bool {
        if shared.playing.load(Ordering::Acquire) {
            self.paused_at = None;
            if !std::mem::take(&mut self.resting) {
                return true;
            }
            // A song picked while it rested: drop the old one's sound before the stream can play it.
            if shared.flush.load(Ordering::Acquire) {
                shared.flush_now(&mut cons.lock().unwrap());
            }
            return stream.play().is_ok();
        }
        let paused_at = *self.paused_at.get_or_insert_with(Instant::now);
        if !self.resting && REST_AFTER.is_some_and(|t| paused_at.elapsed() >= t) {
            self.resting = stream.pause().is_ok();
        }
        // A seek or a new song while no callback runs to do it.
        if self.resting && shared.flush.load(Ordering::Acquire) {
            shared.flush_now(&mut cons.lock().unwrap());
        }
        true
    }
}

/// Pause when the output in use is not connected any more. The decoder and the position stay where they are.
fn pause_if_gone(tracker: &mut outputs::Tracker, look: outputs::Look, shared: &Shared, sp: &Speakers, now: Instant) {
    if let Some(gone) = tracker.step(look, now)
        && shared.playing.swap(false, Ordering::AcqRel)
    {
        *sp.lost.lock().unwrap() = Some(gone.name);
    }
}

pub struct NativePlayer {
    shared: Arc<Shared>,
    producer: Arc<Mutex<HeapProd<f32>>>,
    current: Option<TrackHandle>,
    speakers: Arc<Speakers>,
}

/// The device to play on: the picked one while it is connected, else the system default.
fn pick_device(want: Option<&str>, available: &[String], default: Option<&str>) -> Option<String> {
    want.filter(|w| available.iter().any(|a| a == w)).or(default).map(str::to_owned)
}

impl NativePlayer {
    pub fn new() -> Result<Self, String> {
        // Warm default hardware latency off both the UI thread and audio callback thread.
        outputs::warm_device_latency();
        let rb = HeapRb::<f32>::new(RING_SAMPLES);
        let (producer, consumer) = rb.split();
        let consumer = Arc::new(Mutex::new(consumer));
        // Start with macOS's typical 48 kHz native rate so the UI thread never blocks on CoreAudio
        // startup; when the output thread opens the real speaker, any rate difference triggers a
        // clean resampler swap via `rate_epoch`.
        let shared = Arc::new(Shared::new(48_000));
        let speakers = Arc::new(Speakers::new());
        let sp = speakers.clone();
        let out_shared = shared.clone();
        // cpal::Stream is !Send on macOS, so it lives on its own thread for the whole session.
        std::thread::Builder::new()
            .name("tapedeck-audio-out".into())
            .spawn(move || {
                let host = cpal::default_host();
                let me = std::thread::current();
                let _ = out_shared.out.set(me.clone());
                let mut stream: Option<OpenStream> = None;
                let mut watch = outputs::Watch::start(me.clone());
                let mut tracker = outputs::Tracker::default();
                let mut moved_at: Option<Instant> = None;
                // Whether it was said, at the start, that there is no speaker at all.
                let mut said = false;
                let mut rest = Rest::default();
                loop {
                    // First, so the song is paused before another speaker opens. Not when the person just picked one:
                    // what we play on now is then no headphones going away, whatever happens to it.
                    let picked = sp.picked.swap(false, Ordering::AcqRel);
                    // ALSA gives most cards to one stream at a time: the one that failed or is left has to let go of its
                    // card first, or that card looks unplugged and can't be opened again.
                    let reopen = sp.reopen.load(Ordering::Relaxed);
                    if cfg!(target_os = "linux") && reopen {
                        stream = None;
                    }
                    let anyway = reopen || tracker.unsettled(Instant::now());
                    if !picked && let Some(look) = watch.look(anyway) {
                        pause_if_gone(&mut tracker, look, &out_shared, &sp, Instant::now());
                    }
                    let want = sp.want.lock().unwrap().clone();
                    let default = watch.default(&host);
                    let moved = want.is_none() && default.is_some() && default.as_ref().map(|d| &d.key) != watch.opened().map(|o| &o.key);
                    // Paused, this waits for Play: a new output starts, and would take AirPods from the phone.
                    let outgrown = || out_shared.playing.load(Ordering::Acquire) && watch.outgrown();
                    if stream.is_some() && !sp.reopen.load(Ordering::Relaxed) && (moved || outgrown()) {
                        let left = SETTLE.saturating_sub(moved_at.get_or_insert_with(Instant::now).elapsed());
                        if !left.is_zero() {
                            std::thread::park_timeout(left);
                            continue;
                        }
                        // Asked for by key: another speaker can have the same name. Round again first: if it moved
                        // because our headphones went, the song has to pause before the next speaker opens.
                        sp.reopen.store(true, Ordering::Relaxed);
                        continue;
                    }
                    moved_at = None;
                    let before = sp.open.lock().unwrap().clone();
                    let open = before.as_deref().filter(|_| stream.is_some());
                    // Listing speakers can be slow; only a pick needs the list.
                    let available = if want.is_some() { outputs::names(open) } else { Vec::new() };
                    let switched = speaker_check(
                        &sp,
                        &available,
                        default.as_ref().map(|d| d.name.as_str()),
                        &mut stream,
                        |target| {
                            let (device, config, pair) = watch.device(&host, target, want.is_none())?;
                            let on = sp.spatial.load(Ordering::Relaxed);
                            let may = |o: &&outputs::Output| on && sp.no_spatial.lock().unwrap().as_ref() != Some(&o.key);
                            let spatial = watch.opened().filter(may).and_then(|o| Some((o.key.clone(), spatial_uid(o)?)));
                            Some((device, config, pair, spatial))
                        },
                        |(device, config, pair, spatial)| switch_to(&device, config, pair, spatial, &consumer, &out_shared, &sp, &me),
                    );
                    if stream.is_none() {
                        sp.reopen.store(true, Ordering::Relaxed);
                        out_shared.set_device_latency_us(0);
                        let trying = (1..PICK_TRIES).contains(&sp.failed.load(Ordering::Relaxed));
                        if !trying && !std::mem::replace(&mut said, true) {
                            out_shared.no_output.store(true, Ordering::Relaxed);
                        }
                    } else {
                        said = true;
                        out_shared.no_output.store(false, Ordering::Relaxed);
                    }
                    if switched {
                        rest = Rest::default();
                        out_shared.set_device_latency_us(watch.device_latency_us());
                    }
                    if picked || switched && back_on_picked(&sp, before.as_deref()) {
                        tracker.picked();
                    }
                    if let Some(st) = &stream
                        && !rest.step(st, &out_shared, &consumer)
                    {
                        sp.reopen.store(true, Ordering::Relaxed);
                    }
                    // A new speaker: look again at once, it may be going away too.
                    if !switched {
                        std::thread::park_timeout(DEVICE_CHECK);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            shared,
            producer: Arc::new(Mutex::new(producer)),
            current: None,
            speakers,
        })
    }

    pub fn output_rate(&self) -> u32 {
        self.shared.out_rate.load(Ordering::Relaxed)
    }

    pub fn device_latency_ms(&self) -> f64 {
        self.shared.device_latency_us.load(Ordering::Relaxed) as f64 / 1000.0
    }
}

/// One look at the speakers: reopen on the picked one (or the system default) when the pick changed, the
/// default moved, or the device reported an error. The reopen request stays set until a stream really opens,
/// so a device that is gone for a while is reopened when it comes back. A picked one that is there but never opened in
/// `PICK_TRIES` counts as not connected until it is picked again or was away. Returns true when it switched.
fn speaker_check<D, S>(
    sp: &Speakers,
    available: &[String],
    default: Option<&str>,
    stream: &mut Option<S>,
    mut find: impl FnMut(&str) -> Option<D>,
    mut open: impl FnMut(D) -> Result<S, String>,
) -> bool {
    let want = sp.want.lock().unwrap().clone();
    let forced = sp.reopen.load(Ordering::Relaxed);
    let mut pick = want.as_deref();
    if !want.as_ref().is_some_and(|w| available.contains(w)) {
        sp.failed.store(0, Ordering::Relaxed);
    } else if sp.failed.load(Ordering::Relaxed) == PICK_TRIES {
        pick = None;
    }
    let Some(target) = pick_device(pick, available, default) else { return false };
    if !forced && stream.is_some() && sp.open.lock().unwrap().as_ref() == Some(&target) {
        return false;
    }
    let Some(device) = find(&target) else { return false };
    // Close the old stream first: its callback holds the ring's reader.
    drop(stream.take());
    match open(device) {
        Ok(st) => {
            *stream = Some(st);
            // Not when another one was picked meanwhile. Under the lock: a pick right after this starts its own count.
            let want = sp.want.lock().unwrap();
            if want.as_ref() == Some(&target) {
                sp.failed.store(OPENED, Ordering::Relaxed);
            }
            drop(want);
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
            let failed = sp.failed.load(Ordering::Relaxed);
            if want.as_ref() == Some(&target) && failed < PICK_TRIES {
                sp.failed.store(failed + 1, Ordering::Relaxed);
                if failed + 1 == PICK_TRIES {
                    // As if the default was picked now: leaving this one is no headphones going away.
                    sp.picked.store(true, Ordering::Release);
                    return speaker_check(sp, available, default, stream, find, open);
                }
            }
            false
        }
    }
}

/// After a switch from `before`: whether the picked speaker is connected again and took over from the one that filled in. That
/// one is left by choice, like at a pick by hand: it did not go away. (On Linux it would look so: ALSA lists the picked one
/// only, and the sound server has other names.)
fn back_on_picked(sp: &Speakers, before: Option<&str>) -> bool {
    let want = sp.want.lock().unwrap().clone();
    before.is_some() && before != want.as_deref() && *sp.open.lock().unwrap() == want
}

/// Open `device` and start it. When its rate differs, the old-rate audio is dropped before the new stream
/// plays a sample, and the decoder starts again from where the music is, resampled for the new rate.
#[allow(clippy::too_many_arguments)]
fn switch_to(
    device: &cpal::Device,
    config: cpal::SupportedStreamConfig,
    pair: [usize; CHANNELS],
    spatial: Option<(String, String)>,
    cons: &Arc<Mutex<HeapCons<f32>>>,
    shared: &Arc<Shared>,
    sp: &Arc<Speakers>,
    out: &Thread,
) -> Result<OpenStream, String> {
    let open = || open_stream(device, &config, pair, cons.clone(), shared.clone(), sp.clone(), out.clone());
    let stream = at_its_rate(shared, cons, || match spatial {
        // Never silence for want of Spatial Audio: plain stereo when macOS refuses it.
        Some((key, uid)) => open_spatial(key, uid, &config, cons, shared, sp, out).or_else(|e| {
            eprintln!("{e}: playing plain stereo");
            open()
        }),
        None => open(),
    })?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

/// Open a speaker and go over to its sample rate.
fn at_its_rate<S>(shared: &Shared, cons: &Mutex<HeapCons<f32>>, open: impl FnOnce() -> Result<(S, u32), String>) -> Result<S, String> {
    let before = shared.out_rate.load(Ordering::Relaxed);
    let (stream, rate) = open()?;
    if rate != before {
        // Asked only now, still at the old rate: opening can take seconds, and a seek or another song may have come meanwhile.
        let target_pos = shared.position();
        // The decoder may already have read to the end: what is buffered gets dropped, so the song is not
        // over yet, and the re-seek decodes the ending again. Under end_lock until `rate_epoch` is bumped, so
        // the decoder can't mark the end in between (see `Shared::end_lock`).
        let _end = shared.end_lock.lock().unwrap();
        shared.cancel_end_unless_failed();
        shared.out_rate.store(rate, Ordering::Relaxed);
        // No stream runs now, so empty the ring here rather than waiting for the new stream's first callback.
        cons.lock().unwrap().clear();
        request_flush(shared, target_pos, false);
        shared.rate_epoch.fetch_add(1, Ordering::AcqRel);
    }
    Ok(stream)
}

/// The format to open a speaker with on Windows and Linux: its own when that is stereo F32, else the nearest it has.
/// Never another sample rate than it runs at when that can be helped: our cubic resampler handles 44.1 kHz → 48 kHz.
/// (macOS asks CoreAudio itself, see `outputs/macos.rs`.)
#[cfg(not(target_os = "macos"))]
pub(crate) fn output_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, String> {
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

/// One stereo frame on an output with any number of channels: left and right on its `pair` and silence on the others
/// (centre, subwoofer, rears), or the mix of both on a single one.
#[inline]
fn write_frame(out: &mut [f32], pair: [usize; CHANNELS], [l, r]: [f32; CHANNELS]) {
    if let [one] = out {
        *one = (l + r) / 2.0;
        return;
    }
    out.fill(0.0);
    for (channel, sample) in pair.into_iter().zip([l, r]) {
        if let Some(o) = out.get_mut(channel) {
            *o = sample;
        }
    }
}

/// Real-time audio callback state: no locks, no allocations, smooth gain ramps and de-click tails.
struct CallbackState {
    /// The output's channels that are left and right.
    pair: [usize; CHANNELS],
    gain: f32,
    /// Last stereo frame emitted, decayed smoothly to 0 on flush or underrun.
    last: [f32; CHANNELS],
    /// Remaining decay factor in `0.0..=1.0` for `last` after an abrupt stop.
    declick: f32,
    /// Lock-free beat energy tap writer.
    tap: tap::TapWriter,
}

impl CallbackState {
    fn new() -> Self {
        Self { pair: FRONT, gain: 0.0, last: [0.0; CHANNELS], declick: 0.0, tap: tap::TapWriter::new() }
    }

    #[inline]
    fn write_tail(&mut self, chunk: &mut [f32]) {
        if self.declick > 0.0 {
            let decay_step = 1.0 / DECLICK_FRAMES;
            self.declick = (self.declick - decay_step).max(0.0);
            let scale = self.declick;
            write_frame(chunk, self.pair, self.last.map(|s| s * scale));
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
        let tap_on = self.tap.sync_epoch(&s.tap);
        if s.flush.load(Ordering::Acquire) {
            s.flush_now(cons);
            // Reset gain so the next track or seek fades in cleanly, and decay any held sample to 0.
            self.gain = 0.0;
            self.start_declick();
            if tap_on {
                self.tap.reset_stream(&s.tap);
            }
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
                if tap_on {
                    self.tap.push_frame(&s.tap, frame[0], frame[1]);
                }
                let l = frame[0] * self.gain;
                let r = frame[1] * self.gain;
                self.last = [l, r];
                write_frame(chunk, self.pair, self.last);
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
        if tap_on {
            if played > 0 {
                let delay = s.ahead.load(Ordering::Relaxed).saturating_add(s.device_latency_frames());
                self.tap.mark(&s.tap, delay, s.out_rate.load(Ordering::Relaxed));
            } else if !playing && self.gain == 0.0 {
                self.tap.reset_stream(&s.tap);
            }
        }
        // The epoch first, then eof (see `Shared::cancel_end`): an end seen here is recorded under the epoch it
        // belongs to, even if a load or seek lands in between. Paused, a song moved to its end waits there for Play: the
        // app starts the next one when it hears of an end.
        let epoch = s.end_epoch.load(Ordering::Acquire);
        if playing && s.eof.load(Ordering::Acquire) && cons.is_empty() {
            s.finished_at.store(epoch, Ordering::Release);
        }
    }
}

/// Build a stream on `device` that pulls from the ring, not started yet. Returns it with the device's rate;
/// `shared.out_rate` is the caller's to change, and only once this worked.
fn open_stream(
    device: &cpal::Device,
    config: &cpal::SupportedStreamConfig,
    pair: [usize; CHANNELS],
    cons: Arc<Mutex<HeapCons<f32>>>,
    shared: Arc<Shared>,
    speakers: Arc<Speakers>,
    out_thread: Thread,
) -> Result<(OpenStream, u32), String> {
    let out_channels = config.channels() as usize;
    let rate = config.sample_rate().0;
    let s = shared.clone();
    let me = speakers.stream.fetch_add(1, Ordering::AcqRel) + 1;
    let mut state = CallbackState { pair, ..CallbackState::new() };
    let stream = device
        .build_output_stream(
            &config.config(),
            move |out: &mut [f32], _| {
                // Only a speaker change or a rest holds this lock, and both stop this stream first: never waits.
                let Ok(mut cons) = cons.try_lock() else {
                    out.fill(0.0);
                    return;
                };
                state.render(out, out_channels, &mut cons, &s);
            },
            // Unplugged or gone: the output thread pauses the song and reopens on the system default.
            move |e| {
                if speakers.stream.load(Ordering::Acquire) != me {
                    return;
                }
                eprintln!("audio output error: {e}");
                speakers.reopen.store(true, Ordering::Relaxed);
                out_thread.unpark();
            },
            None,
        )
        .map_err(|e| e.to_string())?;
    Ok((OpenStream::Cpal(stream), rate))
}

/// The id to open this output with for Spatial Audio; None when it has none.
#[cfg(target_os = "macos")]
fn spatial_uid(o: &outputs::Output) -> Option<String> {
    outputs::headphones_uid(o)
}
#[cfg(not(target_os = "macos"))]
fn spatial_uid(_: &outputs::Output) -> Option<String> {
    None
}

#[cfg(target_os = "macos")]
fn open_spatial(
    key: String,
    uid: String,
    config: &cpal::SupportedStreamConfig,
    cons: &Arc<Mutex<HeapCons<f32>>>,
    shared: &Arc<Shared>,
    speakers: &Arc<Speakers>,
    out: &Thread,
) -> Result<(OpenStream, u32), String> {
    let me = speakers.stream.fetch_add(1, Ordering::AcqRel) + 1;
    let (sp, out, rate, since) = (speakers.clone(), out.clone(), config.sample_rate().0, Instant::now());
    let lost = move || {
        if sp.stream.load(Ordering::Acquire) == me {
            // It gave up at once: plain stereo on this connection, not one silent try after another.
            if since.elapsed() < Duration::from_secs(10) {
                *sp.no_spatial.lock().unwrap() = Some(key.clone());
            }
            sp.reopen.store(true, Ordering::Relaxed);
            out.unpark();
        }
    };
    let s = spatial::Spatial::open(uid, rate, cons.clone(), shared.clone(), lost)?;
    Ok((OpenStream::Spatial(s), rate))
}
#[cfg(not(target_os = "macos"))]
fn open_spatial(
    _: String,
    _: String,
    _: &cpal::SupportedStreamConfig,
    _: &Arc<Mutex<HeapCons<f32>>>,
    _: &Arc<Shared>,
    _: &Arc<Speakers>,
    _: &Thread,
) -> Result<(OpenStream, u32), String> {
    Err("no Spatial Audio on this system".to_owned())
}

/// Ask the callback to drop buffered audio, enter start prebuffering, and restart position at `base`.
/// When `clear_track` is true (load / stop), also clears track metadata and queued gapless advances.
fn request_flush(shared: &Shared, base: f64, clear_track: bool) {
    {
        let mut tl = shared.timeline.lock().unwrap();
        tl.paces.clear();
        tl.pending.clear();
        tl.base = base.max(0.0);
        if clear_track {
            tl.duration = None;
            tl.stream_info = None;
            tl.ready_advances.clear();
        }
        // The position reads `base` from now on, not the old track's time plus what it played.
        shared.played.store(0, Ordering::Relaxed);
    }
    shared.flush.store(true, Ordering::Release);
    shared.wake_output();
}

/// Put samples in the ring: how many it took, or `None` once another song has it. It takes none until a flush that was
/// asked for is done, however long the speaker needs to start: they would play after the old sound, or go with it.
fn push_for_gen(shared: &Shared, producer: &Mutex<HeapProd<f32>>, generation: u64, samples: &[f32]) -> Option<usize> {
    let mut prod = producer.lock().unwrap();
    if shared.track_gen.load(Ordering::Acquire) != generation {
        return None;
    }
    if shared.flush.load(Ordering::Acquire) {
        return Some(0);
    }
    Some(prod.push_slice(samples))
}

/// A download as symphonia reads it.
trait View: MediaSource + Sized + 'static {
    /// A fresh view over the same download, starting at byte 0.
    fn again(&self) -> Self;
    /// Shared handle controlling what `MediaSource::is_seekable` reports.
    fn seekable_flag(&self) -> Arc<AtomicBool>;
}

impl View for HttpSource {
    fn again(&self) -> Self {
        self.rewind_view()
    }
    fn seekable_flag(&self) -> Arc<AtomicBool> {
        self.seekable_flag()
    }
}

fn probe_source(source: impl View, gapless: bool) -> symphonia::core::errors::Result<Box<dyn FormatReader>> {
    // MP4 ftyp+moov+sidx+first moof fit in the first ~4 KB; a 64 KB probe/read buffer starts decoding
    // on the very first HTTP chunk instead of over-buffering 256 KB.
    let mss = MediaSourceStream::new(Box::new(source), MediaSourceStreamOptions { buffer_len: 64 * 1024 });
    symphonia::default::get_probe()
        .format(&Hint::new(), mss, &FormatOptions { enable_gapless: gapless, ..Default::default() }, &MetadataOptions::default())
        .map(|p| p.format)
}

/// Read the stream's header and get a reader for its packets.
///
/// Symphonia's ISO-MP4 reader walks every top-level atom when the source reports itself as
/// seekable, which forces a fragmented YouTube m4a (20–35 moof/mdat pairs) to finish downloading
/// before the first sample plays. Probe as non-seekable first so it stops right after `sidx`, then
/// turn seeking back on; if `moov` sits at the end of the file, fall back to a full seekable probe
/// reusing the same background download. An MP3 needs none of this, and says its length only when seekable.
fn open_format(source: impl View) -> Result<Box<dyn FormatReader>, String> {
    let fallback = source.again();
    let mut head = [0; 12];
    let mp4 = source.again().read_exact(&mut head).is_err() || book::is_mp4(&head);
    let seekable = source.seekable_flag();
    seekable.store(!mp4, Ordering::Release);
    let why = |e| format!("can't read the stream: {e}");
    match probe_source(source, true) {
        // An MP3 without its encoder's numbers: symphonia guesses the length from the first frames, and would cut
        // the sound off there.
        Ok(format) if !mp4 && format.default_track().is_some_and(|t| t.codec_params.delay.is_none()) => {
            probe_source(fallback, false).map_err(why)
        }
        Ok(format) => {
            seekable.store(true, Ordering::Release);
            Ok(format)
        }
        // I/O failure (cancelled, 404, connection lost): retrying the same download won't help.
        // Never put the URL in a message: it carries the token as `?t=`.
        Err(e @ symphonia::core::errors::Error::IoError(_)) => Err(why(e)),
        Err(_) => probe_source(fallback, true).map_err(why),
    }
}

fn codec_name(codec: CodecType) -> String {
    match codec {
        CODEC_TYPE_AAC => "AAC".to_owned(),
        CODEC_TYPE_MP3 => "MP3".to_owned(),
        CODEC_TYPE_MP2 => "MP2".to_owned(),
        CODEC_TYPE_MP1 => "MP1".to_owned(),
        CODEC_TYPE_OPUS => "Opus".to_owned(),
        CODEC_TYPE_FLAC => "FLAC".to_owned(),
        CODEC_TYPE_ALAC => "ALAC".to_owned(),
        CODEC_TYPE_EAC3 => "E-AC-3".to_owned(),
        other => symphonia::default::get_codecs()
            .get_codec(other)
            .map(|d| d.short_name.to_ascii_uppercase())
            .unwrap_or_else(|| "Audio".to_owned()),
    }
}

fn track_duration(params: &CodecParameters, in_rate: u32) -> Option<f64> {
    let n = params.n_frames.filter(|&n| n > 0)?;
    if let Some(tb) = params.time_base {
        let t = tb.calc_time(n);
        Some(t.seconds as f64 + t.frac)
    } else if in_rate > 0 {
        Some(n as f64 / f64::from(in_rate))
    } else {
        None
    }
}

fn extract_stream_info(params: &CodecParameters, byte_len: Option<u64>, duration: Option<f64>, book_kbps: Option<u32>) -> StreamInfo {
    let codec = codec_name(params.codec);
    let kbps = book_kbps
        .filter(|&k| k > 0)
        .or_else(|| {
            let bytes = byte_len?;
            let secs = duration.filter(|d| d.is_finite() && *d > 0.0)?;
            let k = ((bytes as f64 * 8.0) / (secs * 1000.0)).round() as u32;
            (k > 0).then_some(k)
        })
        .or_else(|| {
            let bits = params.bits_per_sample?;
            let rate = params.sample_rate?;
            let ch = params.channels.map(|c| c.count() as u32).unwrap_or(2);
            let k = (u64::from(rate) * u64::from(bits) * u64::from(ch) / 1000) as u32;
            (k > 0).then_some(k)
        });
    StreamInfo { codec, kbps }
}

fn prepare_song(source: &HttpSource) -> Result<PreparedTrack, String> {
    let format = open_format(source.rewind_view())?;
    let Some(track) = format.default_track().cloned() else {
        return Err("no audio track".into());
    };
    let in_rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let duration = track_duration(&track.codec_params, in_rate);
    let stream_info = extract_stream_info(&track.codec_params, source.shared().known_len(), duration, None);
    let decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("can't decode: {e}"))?;
    Ok(PreparedTrack { format, track, decoder, duration, stream_info, in_rate })
}

enum ActiveSource {
    Song(HttpSource),
    Book(Arc<ranged::Shared>),
}

impl ActiveSource {
    fn to_download(&self) -> Download {
        match self {
            Self::Song(s) => Download::Song(s.shared().clone()),
            Self::Book(b) => Download::Book(b.clone()),
        }
    }
}

struct TailTrack {
    tx_id: u64,
    /// `Some` while held as an uncrossed tail; moved out on rollback, cancelled on drop so no fetch thread leaks.
    source: Option<HttpSource>,
    format: Box<dyn FormatReader>,
    track: Track,
    decoder: Box<dyn Decoder>,
    duration: Option<f64>,
    stream_info: StreamInfo,
    in_rate: u32,
    next_url: String,
    next_source: HttpSource,
}

impl Drop for TailTrack {
    fn drop(&mut self) {
        if let Some(src) = self.source.take() {
            src.shared().cancel_now();
        }
    }
}

fn prune_sources(sources: &Mutex<Vec<Download>>, active: &ActiveSource) {
    let mut list = sources.lock().unwrap();
    list.clear();
    list.push(active.to_download());
}

fn wait_for_preload_ready(
    job: &Arc<PreloadJob>,
    max_wait: Duration,
    mut abort: impl FnMut() -> bool,
) -> Option<PreparedTrack> {
    let deadline = Instant::now() + max_wait;
    let mut st = job.state.lock().unwrap();
    loop {
        match std::mem::replace(&mut *st, PreloadState::Preparing) {
            PreloadState::Ready(p) => {
                *st = PreloadState::Consumed;
                return Some(p);
            }
            PreloadState::Preparing => {
                if abort() || job.cancel.load(Ordering::Acquire) {
                    return None;
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return None;
                }
                let slice = left.min(Duration::from_millis(15));
                st = job.done.wait_timeout(st, slice).unwrap().0;
            }
            other => {
                *st = other;
                return None;
            }
        }
    }
}

fn decode_track(
    shared: Arc<Shared>,
    producer: Arc<Mutex<HeapProd<f32>>>,
    generation: u64,
    cancel: Arc<AtomicBool>,
    seek: Arc<Mutex<Option<f64>>>,
    sources: Arc<Mutex<Vec<Download>>>,
    source: Source,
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

    let open_active = |active: &ActiveSource| -> Result<(Box<dyn FormatReader>, Option<Book>), String> {
        match active {
            ActiveSource::Song(s) => loop {
                let opened = open_format(s.rewind_view());
                // Also when it opened: an MP3 whose first bytes couldn't be looked at was opened as an MP4, without a length.
                if !s.shared().interrupt.swap(false, Ordering::Relaxed) {
                    break opened.map(|f| (f, None));
                }
            },
            ActiveSource::Book(s) => Book::open(s.clone()).map(|(f, b)| (f, Some(b))),
        }
    };

    let (mut current_source, mut format, mut track, mut decoder, book, mut in_rate, mut duration, mut stream_info) = match source {
        Source::Preloaded(job) => {
            // Wait for background preload to finish (or consume immediately if already Ready).
            let taken = {
                let mut st = job.state.lock().unwrap();
                loop {
                    match std::mem::replace(&mut *st, PreloadState::Preparing) {
                        PreloadState::Ready(p) => {
                            *st = PreloadState::Consumed;
                            break Some(Ok(p));
                        }
                        PreloadState::Failed(e) => {
                            *st = PreloadState::Failed(e.clone());
                            break Some(Err(e));
                        }
                        PreloadState::Consumed => {
                            *st = PreloadState::Consumed;
                            break None;
                        }
                        PreloadState::Preparing => {
                            if stale() {
                                drop(st);
                                job.cancel();
                                return;
                            }
                            st = job.done.wait_timeout(st, Duration::from_millis(20)).unwrap().0;
                        }
                    }
                }
            };
            if stale() {
                return;
            }
            let active = ActiveSource::Song(job.source.rewind_view());
            let interrupted = job.source.shared().interrupt.swap(false, Ordering::Relaxed);
            match (taken, interrupted) {
                (Some(Ok(p)), false) => {
                    (active, p.format, p.track, p.decoder, None, p.in_rate, p.duration, p.stream_info)
                }
                (Some(Err(e)), false) if job.source.has_error() => return fail(e),
                _ => {
                    let (fmt, bk) = match open_active(&active) {
                        Ok(f) => f,
                        Err(e) => return fail(e),
                    };
                    let Some(tr) = fmt.default_track().cloned() else { return fail("no audio track".into()) };
                    let rate = tr.codec_params.sample_rate.unwrap_or(44_100);
                    let dur = track_duration(&tr.codec_params, rate);
                    let info = extract_stream_info(&tr.codec_params, job.source.shared().known_len(), dur, None);
                    let dec = match symphonia::default::get_codecs().make(&tr.codec_params, &DecoderOptions::default()) {
                        Ok(d) => d,
                        Err(e) => return fail(format!("can't decode: {e}")),
                    };
                    (active, fmt, tr, dec, bk, rate, dur, info)
                }
            }
        }
        Source::Song(s) => {
            let active = ActiveSource::Song(s);
            let (fmt, bk) = match open_active(&active) {
                Ok(f) => f,
                Err(e) => return fail(e),
            };
            let Some(tr) = fmt.default_track().cloned() else { return fail("no audio track".into()) };
            let rate = tr.codec_params.sample_rate.unwrap_or(44_100);
            let dur = track_duration(&tr.codec_params, rate);
            let byte_len = match &active {
                ActiveSource::Song(h) => h.shared().known_len(),
                ActiveSource::Book(b) => b.total(),
            };
            let info = extract_stream_info(&tr.codec_params, byte_len, dur, None);
            let dec = match symphonia::default::get_codecs().make(&tr.codec_params, &DecoderOptions::default()) {
                Ok(d) => d,
                Err(e) => return fail(format!("can't decode: {e}")),
            };
            (active, fmt, tr, dec, bk, rate, dur, info)
        }
        Source::Book(b) => {
            let active = ActiveSource::Book(b);
            let (fmt, bk) = match open_active(&active) {
                Ok(f) => f,
                Err(e) => return fail(e),
            };
            let Some(tr) = fmt.default_track().cloned() else { return fail("no audio track".into()) };
            let rate = tr.codec_params.sample_rate.unwrap_or(44_100);
            let dur = bk.as_ref().and_then(Book::duration).or_else(|| track_duration(&tr.codec_params, rate));
            let byte_len = match &active {
                ActiveSource::Song(h) => h.shared().known_len(),
                ActiveSource::Book(b) => b.total(),
            };
            let info = extract_stream_info(&tr.codec_params, byte_len, dur, bk.as_ref().and_then(Book::kbps));
            let dec = match symphonia::default::get_codecs().make(&tr.codec_params, &DecoderOptions::default()) {
                Ok(d) => d,
                Err(e) => return fail(format!("can't decode: {e}")),
            };
            (active, fmt, tr, dec, bk, rate, dur, info)
        }
    };

    if !stale() {
        let mut tl = shared.timeline.lock().unwrap();
        tl.duration = duration;
        tl.stream_info = Some(stream_info.clone());
    }
    // How many packets were bad before the first good one.
    let mut bad = Some(0);
    // The rate and channels of the last packet, when the MP3 decoder refused it for them.
    let mut refused = None;
    let new_resampler = |in_rate: u32| Cubic::new(in_rate as f64 / shared.out_rate.load(Ordering::Relaxed) as f64);
    let mut resampler = new_resampler(in_rate);
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut stereo: Vec<f32> = Vec::with_capacity(8192);
    let mut out: Vec<f32> = Vec::with_capacity(8192);
    // Only while the speed is not 1.
    let mut stretch: Option<Stretcher> = None;
    let mut stretched: Vec<f32> = Vec::new();
    // Seconds of decoded sound still to throw away: they are before the place asked for.
    let mut skip = 0f64;
    let mut clock = Clock { pushed: 0, at: shared.position(), speed: 1.0 };
    // Previous song kept briefly after a gapless handoff until playback crosses its boundary frame.
    let mut tail: Option<TailTrack> = None;
    // Put decoded sound (at the file's rate, already at `speed`) in the ring. False: this decoder was replaced.
    let mut push = |sound: &[f32], speed: f64, ahead: Option<u32>, clock: &mut Clock, resampler: &mut Cubic| -> bool {
        let samples: &[f32] = if (resampler.ratio - 1.0).abs() < 1e-9 {
            sound
        } else {
            out.clear();
            resampler.process(sound, &mut out);
            &out
        };
        let rate = shared.out_rate.load(Ordering::Relaxed);
        let mut off = 0;
        while off < samples.len() {
            // A seek or a new speaker rate: the rest of this packet is not wanted any more.
            if stale() || seek.lock().unwrap().is_some() || rate_moved() {
                break;
            }
            let end = ahead.map_or(samples.len(), |ms| {
                let room = (prebuffer_samples(rate, ms) as usize).saturating_sub(producer.lock().unwrap().occupied_len());
                samples.len().min(off + room)
            });
            if clock.speed != speed && end > off {
                clock.speed = speed;
                // Under the producer lock, like `push_for_gen`: never for the track that came after this one.
                let _prod = producer.lock().unwrap();
                if stale() {
                    return false;
                }
                shared.timeline.lock().unwrap().paces.push(Pace { frame: clock.pushed, at: clock.at, speed });
            }
            let Some(pushed) = push_for_gen(&shared, &producer, generation, &samples[off..end]) else {
                return false;
            };
            off += pushed;
            clock.pushed += (pushed / CHANNELS) as u64;
            clock.at += (pushed / CHANNELS) as f64 / rate as f64 * speed;
            if off < samples.len() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        true
    };
    // A seek interrupted the reader, maybe in the middle of a box: a fresh one over the same bytes takes its place.
    let mut cut_off = false;
    // Where the last packet read starts.
    let mut last = 0;

    loop {
        if let Some(t) = &tail && shared.transition_crossed(t.tx_id) {
            tail = None;
            prune_sources(&sources, &current_source);
        }
        if std::mem::take(&mut cut_off) {
            format = match open_active(&current_source) {
                Ok((f, _)) => f,
                Err(e) => return fail(e),
            };
        }
        if stale() {
            return;
        }
        // With the speed changing, only a little is decoded ahead, so the next change is heard soon.
        let ahead = (book.is_some() || stretch.is_some()).then_some(SPEED_LAG_MS);
        let speed = load_f32(&shared.speed) as f64;
        match &mut stretch {
            None if speed != 1.0 => {
                stretch = Some(Stretcher::new(in_rate, speed));
                // A song has seconds of the old speed waiting: start again from where the music is.
                if ahead.is_none() && clock.pushed > 0 {
                    seek.lock().unwrap().get_or_insert_with(|| shared.position());
                }
            }
            Some(s) if speed == 1.0 => {
                stretched.clear();
                clock.at += s.finish(&mut stretched);
                stretch = None;
                if !push(&stretched, 1.0, ahead, &mut clock, &mut resampler) {
                    return;
                }
            }
            Some(s) => s.speed = speed,
            None => {}
        }
        // A new speaker with another sample rate: what is buffered was made for the old one. Start again from
        // where the music is, resampled for the new speaker.
        let rate_now = shared.rate_epoch.load(Ordering::Acquire);
        if rate_now != seen_rate.get() {
            seen_rate.set(rate_now);
            resampler = new_resampler(in_rate);
            let mut pending = seek.lock().unwrap();
            if pending.is_none() {
                *pending = Some(shared.position());
            }
        }
        // Taken out first: in an `if let` scrutinee the guard would stay held across `format.seek` (which can
        // wait on a slow download) and the flush, and `NativePlayer::seek` on the UI thread waits for this lock.
        let pending = {
            let mut slot = seek.lock().unwrap();
            for s in sources.lock().unwrap().iter() {
                match s {
                    Download::Song(h) => h.interrupt.store(false, Ordering::Relaxed),
                    Download::Book(b) => b.go_on(),
                }
            }
            slot.take()
        };
        // If a seek or rate switch arrives before the listener crosses a pending gapless boundary, roll back
        // to the outgoing song so the seek applies to what the listener actually saw and heard.
        if pending.is_some() && let Some(mut t) = tail.take() {
            if shared.transition_crossed(t.tx_id) {
                prune_sources(&sources, &current_source);
            } else {
                {
                    let mut tl = shared.timeline.lock().unwrap();
                    tl.pending.retain(|tr| tr.id < t.tx_id);
                    tl.duration = t.duration;
                    tl.stream_info = Some(t.stream_info.clone());
                }
                let old_source = t.source.take().expect("tail source present before rollback");
                current_source = ActiveSource::Song(old_source);
                format = std::mem::replace(&mut t.format, format);
                track = std::mem::replace(&mut t.track, track);
                decoder = std::mem::replace(&mut t.decoder, decoder);
                duration = t.duration;
                stream_info = t.stream_info.clone();
                in_rate = t.in_rate;
                resampler = new_resampler(in_rate);
                sample_buf = None;
                prune_sources(&sources, &current_source);
                let mut restored = false;
                if !t.next_source.has_error() {
                    let mut slot = shared.preload.lock().unwrap();
                    if slot.is_none() {
                        *slot = Some(PreloadJob::from_source(&t.next_url, t.next_source.rewind_view()));
                        restored = true;
                    }
                }
                if !restored {
                    t.next_source.shared().cancel_now();
                }
            }
        }
        // The seek went to the song's length or past its last sound: no packet is left to read.
        let mut over = false;
        if let (Some(to), Some(b)) = (pending, &book) {
            let last_sec = shared.duration().unwrap_or(f64::NAN) - 0.05;
            let to = if last_sec > 0.0 { to.clamp(0.0, last_sec) } else { to.max(0.0) };
            skip = match b.seek(&mut format, track.id, track.codec_params.time_base, to) {
                Ok(from) => (to - from).max(0.0),
                Err(symphonia::core::errors::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    over = true;
                    0.0
                }
                Err(_) if b.src.interrupted() => continue,
                Err(e) => return fail(format!("can't go to that place: {e}")),
            };
            if stale() {
                return;
            }
            decoder.reset();
            resampler.reset();
            if let Some(s) = &mut stretch {
                s.reset();
            }
            shared.cancel_end();
            request_flush(&shared, to, false);
            clock = Clock { pushed: 0, at: to, speed: 1.0 };
        } else if let Some(to) = pending {
            let to = to.max(0.0);
            let time = Time { seconds: to.trunc() as u64, frac: to.fract() };
            decoder.reset();
            resampler.reset();
            shared.cancel_end();
            // Before `format.seek`, which can wait on a slow download: the position is the one asked for meanwhile.
            request_flush(&shared, to, false);
            let landed = match format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(track.id) }) {
                Ok(s) => Some(s),
                Err(symphonia::core::errors::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    over = true;
                    None
                }
                Err(_) if seek.lock().unwrap().is_some() => {
                    cut_off = true;
                    continue;
                }
                Err(e) => {
                    // The connection was lost for good before that place came. What is here still plays.
                    eprintln!("seek failed: {e}");
                    format.seek(SeekMode::Accurate, SeekTo::TimeStamp { ts: last, track_id: track.id }).ok()
                }
            };
            if stale() {
                return;
            }
            let mut at = to;
            if let (Some(s), Some(tb)) = (landed, track.codec_params.time_base) {
                let t = tb.calc_time(s.actual_ts);
                at = t.seconds as f64 + t.frac;
                shared.timeline.lock().unwrap().base = at.max(0.0);
            }
            if let Some(s) = &mut stretch {
                s.reset();
            }
            clock = Clock { pushed: 0, at, speed: 1.0 };
        }
        let next = if over { symphonia::core::errors::end_of_stream_error() } else { format.next_packet() };
        let packet = match next {
            Ok(p) => p,
            // Broken off by a seek: go to it.
            Err(_) if book.as_ref().is_some_and(|b| b.src.interrupted()) => continue,
            Err(symphonia::core::errors::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                if let Some(s) = &mut stretch {
                    stretched.clear();
                    clock.at += s.finish(&mut stretched);
                    if !push(&stretched, 1.0, ahead, &mut clock, &mut resampler) {
                        return;
                    }
                }
                // If a short Track B hits EOF while Track A's tail hasn't crossed yet, wait briefly while
                // the ring still has headroom so the UI receives Track B's advance and can preload Track C.
                while let Some(t) = &tail {
                    if shared.transition_crossed(t.tx_id) {
                        tail = None;
                        prune_sources(&sources, &current_source);
                        break;
                    }
                    let rate = shared.out_rate.load(Ordering::Relaxed);
                    let low = producer.lock().unwrap().occupied_len() <= prebuffer_samples(rate, UNDERRUN_PREBUFFER_MS) as usize;
                    if low || stale() || seek.lock().unwrap().is_some() || rate_moved() || !shared.playing.load(Ordering::Acquire) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                // Helper to attempt a seamless gapless handoff into a ready preloaded track.
                // `from_draining`: true when called from the post-EOF wait loop (requires a >=50 ms runway still
                // buffered in the ring and clears `eof` via `cancel_end()` so `is_finished()` never triggers).
                let try_gapless = |wait_for_prepare: Duration, from_draining: bool| -> Option<(Arc<PreloadJob>, PreparedTrack, u64, f64)> {
                    let job = shared.preload.lock().unwrap().clone()?;
                    if job.cancel.load(Ordering::Acquire) {
                        return None;
                    }
                    let prepared = wait_for_preload_ready(&job, wait_for_prepare, || {
                        stale()
                            || seek.lock().unwrap().is_some()
                            || rate_moved()
                            || !shared.playing.load(Ordering::Acquire)
                    })?;
                    let removed = {
                        let mut slot = shared.preload.lock().unwrap();
                        if slot.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &job)) {
                            *slot = None;
                            true
                        } else {
                            false
                        }
                    };
                    if !removed || job.cancel.load(Ordering::Acquire) {
                        job.cancel();
                        return None;
                    }
                    // Commit seamlessly under the canonical lock order `producer -> end_lock -> seek`.
                    let committed = {
                        let prod = producer.lock().unwrap();
                        let _end = shared.end_lock.lock().unwrap();
                        let min_runway = prebuffer_samples(shared.out_rate.load(Ordering::Relaxed), 50) as usize;
                        let draining_ok = !from_draining || (!shared.finished() && prod.occupied_len() >= min_runway);
                        if draining_ok
                            && !job.cancel.load(Ordering::Acquire)
                            && !stale()
                            && seek.lock().unwrap().is_none()
                            && !rate_moved()
                            && shared.playing.load(Ordering::Acquire)
                        {
                            if from_draining {
                                shared.cancel_end();
                            }
                            let cur_speed = load_f32(&shared.speed) as f64;
                            // Register the next track's download source before releasing `producer`,
                            // so a concurrent `TrackHandle::cancel()` either sees it in `sources` or
                            // already set `cancel = true` (checked immediately below).
                            sources.lock().unwrap().push(Download::Song(job.source.shared().clone()));
                            if cancel.load(Ordering::Acquire) {
                                job.source.shared().cancel_now();
                                None
                            } else {
                                let mut tl = shared.timeline.lock().unwrap();
                                let tx_id = tl.next_tx_id;
                                tl.next_tx_id += 1;
                                tl.paces.push(Pace { frame: clock.pushed, at: 0.0, speed: cur_speed });
                                tl.pending.push_back(Transition {
                                    id: tx_id,
                                    boundary_frame: clock.pushed,
                                    url: job.url.clone(),
                                    duration: prepared.duration,
                                    stream_info: Some(prepared.stream_info.clone()),
                                });
                                Some((tx_id, cur_speed))
                            }
                        } else {
                            None
                        }
                    };
                    if let Some((tx_id, cur_speed)) = committed {
                        return Some((job, prepared, tx_id, cur_speed));
                    }
                    // Raced with seek/pause/stop/finish: restore prepared track into preload only if still valid,
                    // otherwise cancel its fetch thread so nothing leaks.
                    let mut restored = false;
                    if !job.cancel.load(Ordering::Acquire) {
                        let mut slot = shared.preload.lock().unwrap();
                        if slot.is_none() && !job.cancel.load(Ordering::Acquire) {
                            *job.state.lock().unwrap() = PreloadState::Ready(prepared);
                            *slot = Some(job.clone());
                            restored = true;
                        }
                    }
                    if !restored {
                        job.cancel();
                    }
                    None
                };

                let mut handed_off = None;
                // True gapless handoff: clean song EOF, no seek/rate switch, playing, not a book, and no uncrossed tail.
                if !over
                    && clock.pushed > 0
                    && book.is_none()
                    && tail.is_none()
                    && !stale()
                    && seek.lock().unwrap().is_none()
                    && !rate_moved()
                    && shared.playing.load(Ordering::Acquire)
                {
                    handed_off = try_gapless(Duration::from_millis(150), false);
                }
                if handed_off.is_none() {
                    mark_end(None);
                    // Stay alive so a seek after the end works, and so a preload that becomes Ready while the
                    // outgoing song is still draining out of the 4 s ring can still hand off gaplessly.
                    while !stale() && seek.lock().unwrap().is_none() && !rate_moved() {
                        if let Some(t) = &tail && shared.transition_crossed(t.tx_id) {
                            tail = None;
                            prune_sources(&sources, &current_source);
                        }
                        if !over
                            && clock.pushed > 0
                            && book.is_none()
                            && tail.is_none()
                            && !shared.finished()
                            && shared.playing.load(Ordering::Acquire)
                            && let Some(swap) = try_gapless(Duration::ZERO, true)
                        {
                            handed_off = Some(swap);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                if let Some((job, prepared, tx_id, cur_speed)) = handed_off {
                    if stale() {
                        job.source.shared().cancel_now();
                        return;
                    }
                    let next_src = job.source.rewind_view();
                    let old_source = match std::mem::replace(&mut current_source, ActiveSource::Song(next_src.rewind_view())) {
                        ActiveSource::Song(s) => s,
                        ActiveSource::Book(_) => unreachable!("gapless handoff is songs only"),
                    };
                    let old_format = std::mem::replace(&mut format, prepared.format);
                    let old_track = std::mem::replace(&mut track, prepared.track);
                    let old_decoder = std::mem::replace(&mut decoder, prepared.decoder);
                    let old_duration = std::mem::replace(&mut duration, prepared.duration);
                    let old_info = std::mem::replace(&mut stream_info, prepared.stream_info);
                    let old_in_rate = std::mem::replace(&mut in_rate, prepared.in_rate);
                    tail = Some(TailTrack {
                        tx_id,
                        source: Some(old_source),
                        format: old_format,
                        track: old_track,
                        decoder: old_decoder,
                        duration: old_duration,
                        stream_info: old_info,
                        in_rate: old_in_rate,
                        next_url: job.url.clone(),
                        next_source: next_src,
                    });
                    resampler = new_resampler(in_rate);
                    if let Some(s) = &mut stretch {
                        *s = Stretcher::new(in_rate, cur_speed);
                    }
                    sample_buf = None;
                    bad = Some(0);
                    refused = None;
                    skip = 0.0;
                    last = 0;
                    clock.at = 0.0;
                    clock.speed = cur_speed;
                    continue;
                }
                continue;
            }
            Err(_) if book.is_none() && seek.lock().unwrap().is_some() => {
                cut_off = true;
                continue;
            }
            Err(e) => return fail(format!("stream error: {e}")),
        };
        if packet.track_id() != track.id {
            continue;
        }
        last = packet.ts();
        if stream_info.kbps.is_none()
            && track.codec_params.codec == CODEC_TYPE_MP3
            && let Some(kbps) = book::mp3_kbps(packet.buf())
        {
            stream_info.kbps = Some(kbps);
            if !stale() {
                let mut tl = shared.timeline.lock().unwrap();
                match &tail {
                    Some(t) => {
                        if let Some(tr) = tl.pending.iter_mut().find(|tr| tr.id == t.tx_id) {
                            tr.stream_info = Some(stream_info.clone());
                        } else if tl.committed_tx_id >= t.tx_id {
                            tl.stream_info = Some(stream_info.clone());
                        }
                    }
                    None => tl.stream_info = Some(stream_info.clone()),
                }
            }
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(symphonia::core::errors::Error::DecodeError(e)) => {
                // A second of nothing else from the start: not damage, but a file that can't be played.
                bad = bad.map(|n| n + 1);
                if bad == Some(50) {
                    return fail(format!("can't decode: {e}"));
                }
                let lost = track
                    .codec_params
                    .time_base
                    .map_or(0.0, |tb| packet.dur() as f64 * f64::from(tb.numer) / f64::from(tb.denom));
                skip = (skip - lost).max(0.0);
                // Symphonia's MP3 decoder keeps to the rate and channels of its first packet. Two packets in a row
                // that agree on others are no damage: another recording begins here.
                let spec = *decoder.last_decoded().spec();
                let other = book::mp3_spec(packet.buf())
                    .filter(|s| track.codec_params.codec == CODEC_TYPE_MP3 && *s != (spec.rate, spec.channels.count()));
                if other.is_some() && other == refused {
                    decoder = match symphonia::default::get_codecs()
                        .make(&track.codec_params, &DecoderOptions::default())
                        .map_err(|e| format!("can't decode: {e}"))
                    {
                        Ok(d) => d,
                        Err(e) => return fail(e),
                    };
                }
                refused = other;
                continue; // one bad packet: skip it
            }
            Err(e) => return fail(format!("decode error: {e}")),
        };
        bad = None;
        refused = None;
        let spec = *decoded.spec();
        if spec.rate != in_rate {
            // What the stretcher still holds is at the old rate.
            if let Some(s) = &mut stretch {
                stretched.clear();
                clock.at += s.finish(&mut stretched);
                let speed = s.speed;
                if !push(&stretched, 1.0, ahead, &mut clock, &mut resampler) {
                    return;
                }
                stretch = Some(Stretcher::new(spec.rate, speed));
            }
            in_rate = spec.rate;
            resampler = new_resampler(in_rate);
        }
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
        let early = ((skip * f64::from(in_rate)).round() as usize).min(stereo.len() / CHANNELS);
        skip = (skip - early as f64 / f64::from(in_rate)).max(0.0);
        let sound = &stereo[early * CHANNELS..];
        let ok = match &mut stretch {
            None => push(sound, 1.0, ahead, &mut clock, &mut resampler),
            Some(s) => {
                stretched.clear();
                s.process(sound, &mut stretched);
                push(&stretched, s.speed, ahead, &mut clock, &mut resampler)
            }
        };
        if !ok {
            return;
        }
    }
}

/// What the decoder put in the ring since the last flush.
struct Clock {
    /// Output frames.
    pushed: u64,
    /// The second of the track the next one is from.
    at: f64,
    /// The speed of the last ones (`Shared::paces`).
    speed: f64,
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

impl NativePlayer {
    /// Play what `open` gives from second `at` on.
    fn start(&mut self, at: Option<f64>, open: impl FnOnce(&mut Self) -> Source) {
        if let Some(old) = self.current.take() {
            old.cancel();
        }
        let s = self.shared.clone();
        // Serialize generation bump + flush request against `push_for_gen` so an old decode thread
        // that just passed its generation check finishes its ~µs ring memcpy before `flush` is raised.
        let generation = {
            let _prod = self.producer.lock().unwrap();
            let g = s.track_gen.fetch_add(1, Ordering::AcqRel) + 1;
            *s.error.lock().unwrap() = None;
            s.track_failed.store(false, Ordering::Release);
            s.cancel_end();
            request_flush(&s, at.unwrap_or(0.0), true);
            g
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let source = open(self);
        let download = match &source {
            Source::Song(h) => Download::Song(h.shared().clone()),
            Source::Preloaded(j) => Download::Song(j.source.shared().clone()),
            Source::Book(b) => Download::Book(b.clone()),
        };
        let sources = Arc::new(Mutex::new(vec![download]));
        let seek = Arc::new(Mutex::new(at));
        self.current = Some(TrackHandle { cancel: cancel.clone(), seek: seek.clone(), sources: sources.clone() });
        let (shared, producer) = (s.clone(), self.producer.clone());
        std::thread::Builder::new()
            .name("tapedeck-decode".into())
            .spawn(move || decode_track(shared, producer, generation, cancel, seek, sources, source))
            .expect("spawn decode thread");
        s.playing.store(true, Ordering::Release);
        s.wake_output();
    }

    fn drop_preloaded(&mut self) {
        self.shared.drop_preloaded();
    }
}

impl AudioBackend for NativePlayer {
    fn load(&mut self, stream_url: &str) {
        self.start(None, |me| {
            // Reuse the pre-opened decoder when it matches this track and hasn't failed; else open fresh.
            let matched = {
                let mut slot = me.shared.preload.lock().unwrap();
                slot.take_if(|job| job.url == stream_url && job.is_alive())
            };
            if let Some(job) = matched {
                return Source::Preloaded(job);
            }
            me.drop_preloaded();
            Source::Song(HttpSource::open(stream_url, None))
        });
    }
    fn load_at(&mut self, stream_url: &str, seconds: f64) {
        let at = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
        self.start(Some(at), |me| {
            me.drop_preloaded();
            Source::Book(ranged::Shared::new(stream_url))
        });
    }
    fn set_speed(&mut self, speed: f32) {
        if speed.is_finite() {
            let speed = speed.clamp(0.5, 3.0);
            store_f32(&self.shared.speed, if (speed - 1.0).abs() < 0.005 { 1.0 } else { speed });
        }
    }
    fn preload(&mut self, stream_url: &str) {
        let keep = {
            let slot = self.shared.preload.lock().unwrap();
            slot.as_ref().is_some_and(|job| job.url == stream_url && job.is_alive())
        };
        if keep {
            return;
        }
        self.drop_preloaded();
        *self.shared.preload.lock().unwrap() = Some(PreloadJob::start(stream_url));
    }
    fn clear_preload(&mut self) {
        self.drop_preloaded();
    }
    fn play(&mut self) {
        self.shared.playing.store(true, Ordering::Release);
        self.shared.wake_output();
    }
    fn pause(&mut self) {
        self.shared.playing.store(false, Ordering::Relaxed);
        self.shared.wake_output();
    }
    fn stop(&mut self) {
        self.shared.playing.store(false, Ordering::Relaxed);
        if let Some(old) = self.current.take() {
            old.cancel();
        }
        self.drop_preloaded();
        let _prod = self.producer.lock().unwrap();
        self.shared.track_gen.fetch_add(1, Ordering::AcqRel);
        // Nothing plays after a stop, so nothing is ending or failed: like `load`.
        *self.shared.error.lock().unwrap() = None;
        self.shared.track_failed.store(false, Ordering::Release);
        self.shared.cancel_end();
        request_flush(&self.shared, 0.0, true);
    }
    fn seek(&mut self, seconds: f64) {
        if let Some(t) = &self.current {
            // Under the producer lock, against the decoder's "no seek pending, so this is the end" (`mark_end`).
            let _prod = self.producer.lock().unwrap();
            // While the seek is held, so the decoder can't take it before the read for the old place ends.
            {
                let mut slot = t.seek.lock().unwrap();
                *slot = Some(seconds);
                for src in t.sources.lock().unwrap().iter() {
                    match src {
                        Download::Song(s) => s.interrupt_now(),
                        Download::Book(b) => b.interrupt(),
                    }
                }
            }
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
        self.shared.duration()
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
        let song = self.shared.error.lock().unwrap().clone();
        song.or_else(|| self.shared.no_output.load(Ordering::Relaxed).then(|| NO_OUTPUT.to_owned()))
    }
    fn output_devices(&self) -> Vec<String> {
        let works = !self.speakers.reopen.load(Ordering::Relaxed);
        let open = self.speakers.open.lock().unwrap().clone().filter(|_| works);
        outputs::names(open.as_deref())
    }
    fn output_device(&self) -> Option<String> {
        self.speakers.want.lock().unwrap().clone()
    }
    fn set_output_device(&mut self, name: Option<String>) {
        *self.speakers.want.lock().unwrap() = name;
        self.speakers.failed.store(0, Ordering::Relaxed);
        self.speakers.picked.store(true, Ordering::Release);
        self.speakers.reopen.store(true, Ordering::Relaxed);
        self.shared.wake_output();
    }
    fn has_spatial(&self) -> bool {
        cfg!(target_os = "macos")
    }
    fn set_spatial(&mut self, on: bool) {
        if self.speakers.spatial.swap(on, Ordering::Relaxed) != on {
            *self.speakers.no_spatial.lock().unwrap() = None;
            self.speakers.reopen.store(true, Ordering::Relaxed);
            self.shared.wake_output();
        }
    }
    fn take_lost_output(&mut self) -> Option<String> {
        self.speakers.lost.lock().unwrap().take()
    }
    fn stream_info(&self) -> Option<StreamInfo> {
        self.shared.stream_info()
    }
    fn beat_level(&self) -> f32 {
        self.shared.tap.beat_level()
    }
    fn set_tap_enabled(&mut self, on: bool) {
        self.shared.tap.set_enabled(on);
    }
    fn take_gapless_advance(&mut self) -> Option<String> {
        self.shared.take_gapless_advance()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_returns_without_waiting_for_the_output() {
        // No output stream here, so nothing ever acknowledges a flush. The UI thread calls
        // `load` on every track change; it must not wait for the audio callback.
        let (producer, _consumer) = HeapRb::<f32>::new(64).split();
        let mut p = NativePlayer {
            shared: Arc::new(Shared::new(44_100)),
            producer: Arc::new(Mutex::new(producer)),
            current: None,
            speakers: Arc::new(Speakers::new()),
        };
        for _ in 0..3 {
            let t = Instant::now();
            p.load("http://127.0.0.1:9/never");
            // The request still pending shows `load` did not wait. The time bound is loose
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
            speakers: Arc::new(Speakers::new()),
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
            speakers: Arc::new(Speakers::new()),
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
        let sp = Speakers { want: Mutex::new(Some("DAC".into())), open: Mutex::new(Some("DAC".into())), reopen: AtomicBool::new(true), ..Speakers::new() };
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
        let sp = Speakers { open: Mutex::new(Some("Speakers".into())), reopen: AtomicBool::new(true), ..Speakers::new() };
        let mut stream = Some(1);
        assert!(!speaker_check(&sp, &[], Some("Speakers"), &mut stream, |_| Some(()), |_| Err::<i32, _>("busy".into())));
        assert_eq!(stream, None);
        assert!(sp.reopen.load(Ordering::Relaxed));
        assert!(speaker_check(&sp, &[], Some("Speakers"), &mut stream, |_| Some(()), |_| Ok(2)));
        assert_eq!(stream, Some(2));
    }

    /// A picked speaker that is connected but will not open (another program holds it): a few tries, then the system
    /// default plays, and goes on without being closed for another try. A new pick, or plugging it in again, tries again.
    #[test]
    fn a_picked_speaker_that_will_not_open_leaves_the_default_playing() {
        let (mut p, _speaker) = player_and_speaker();
        let look = |p: &NativePlayer, listed: &[&str], stream: &mut Option<String>, busy: bool| {
            let listed: Vec<String> = listed.iter().map(|n| n.to_string()).collect();
            let open = |name: String| if busy && name == "DAC" { Err("busy".to_owned()) } else { Ok(name) };
            speaker_check(&p.speakers, &listed, Some("Speakers"), stream, |name| Some(name.to_owned()), open)
        };
        let both = ["Speakers", "DAC"];
        let mut stream = None;
        assert!(look(&p, &both, &mut stream, true));
        for again in ["a new pick", "plugged in again"] {
            p.set_output_device(Some("DAC".into()));
            for _ in 0..5 {
                look(&p, &both, &mut stream, true);
            }
            assert_eq!(stream.as_deref(), Some("Speakers"), "no speaker is open");
            assert!(!look(&p, &both, &mut stream, true), "the working speaker was closed for another try");
            if again == "a new pick" {
                p.set_output_device(Some("DAC".into()));
            } else {
                look(&p, &both[..1], &mut stream, false);
            }
            assert!(look(&p, &both, &mut stream, false), "{again}");
            assert_eq!(stream.as_deref(), Some("DAC"));
        }
        // It played, and stops answering: no jump to the speakers, it is asked for until it is back.
        p.speakers.reopen.store(true, Ordering::Relaxed);
        for _ in 0..5 {
            look(&p, &both, &mut stream, true);
        }
        assert_eq!(stream, None);
        assert!(look(&p, &both, &mut stream, false));
        assert_eq!(stream.as_deref(), Some("DAC"));
        // Unplugged and plugged in again it starts over: held by another program now, it leaves the default playing.
        look(&p, &both[..1], &mut stream, false);
        for _ in 0..5 {
            look(&p, &both, &mut stream, true);
        }
        assert_eq!(stream.as_deref(), Some("Speakers"), "no speaker is open");
    }

    /// Bluetooth headphones take a moment to open, and meanwhile another speaker is picked that will not open: that the
    /// first one opened says nothing about the second.
    #[test]
    fn a_speaker_picked_while_another_opens_gets_its_own_tries() {
        let (mut p, _speaker) = player_and_speaker();
        let (sp, listed) = (p.speakers.clone(), ["Speakers", "AirPods", "DAC"].map(str::to_owned));
        p.set_output_device(Some("AirPods".into()));
        let mut stream = None;
        for _ in 0..5 {
            speaker_check(&sp, &listed, Some("Speakers"), &mut stream, |name| Some(name.to_owned()), |name| match name.as_str() {
                "DAC" => Err("busy".to_owned()),
                "AirPods" => {
                    p.set_output_device(Some("DAC".into()));
                    Ok(name)
                }
                _ => Ok(name),
            });
        }
        assert_eq!(stream.as_deref(), Some("Speakers"), "no speaker is open");
    }

    /// ALSA gives most sound cards to one program at a time, and cpal lists speakers by opening them: the one we play on
    /// is missing from its list. The song stays on it, and the menu shows it as connected, until its stream fails.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_picked_speaker_that_opens_only_once_stays_open() {
        let (mut p, _speaker) = player_and_speaker();
        // Made up, so cpal can't open it either.
        let dac = "plughw:CARD=DAC,DEV=0";
        p.set_output_device(Some(dac.into()));
        let mut stream = None;
        assert!(speaker_check(&p.speakers, &[dac.to_owned()], Some("default"), &mut stream, |name| Some(name.to_owned()), Ok));
        let listed = p.output_devices();
        assert!(!speaker_check(&p.speakers, &listed, Some("default"), &mut stream, |name| Some(name.to_owned()), Ok), "moved to {stream:?}");
        assert!(listed.iter().any(|n| n == dac), "the menu says it is not connected: {listed:?}");
        p.speakers.reopen.store(true, Ordering::Relaxed);
        assert!(!p.output_devices().iter().any(|n| n == dac), "still listed after its stream failed");
    }

    /// A computer without any speaker: Play has to say why nothing is heard, so a new song doesn't clear the reason.
    #[test]
    fn a_new_song_without_any_speaker_still_says_why() {
        let (mut p, _speaker) = player_and_speaker();
        p.shared.no_output.store(true, Ordering::Relaxed);
        p.load("http://127.0.0.1:9/never");
        assert_eq!(p.error().as_deref(), Some(NO_OUTPUT));
    }

    /// The whole decision in one place: the song pauses, the app hears which output went, and only while it played.
    #[test]
    fn an_output_going_away_pauses_and_says_which() {
        use outputs::{Look, Output, Tracker};
        let out = |n: &str| Output { key: n.into(), name: n.into() };
        let with = |here: &[&str]| Look { ours: Some(out("AirPods")), here: here.iter().map(|n| out(n)).collect() };
        let (shared, sp) = (Shared::new(48_000), Speakers::new());
        for (playing, lost) in [(true, Some("AirPods")), (false, None)] {
            let mut t = Tracker::default();
            shared.playing.store(playing, Ordering::Relaxed);
            pause_if_gone(&mut t, with(&["AirPods", "Speakers"]), &shared, &sp, Instant::now());
            assert_eq!(shared.playing.load(Ordering::Relaxed), playing);
            pause_if_gone(&mut t, with(&["Speakers"]), &shared, &sp, Instant::now());
            assert!(!shared.playing.load(Ordering::Relaxed));
            assert_eq!(sp.lost.lock().unwrap().take().as_deref(), lost);
        }
    }

    #[test]
    fn picking_a_speaker_asks_the_output_thread_to_reopen() {
        let (producer, _consumer) = HeapRb::<f32>::new(64).split();
        let mut p = NativePlayer {
            shared: Arc::new(Shared::new(44_100)),
            producer: Arc::new(Mutex::new(producer)),
            current: None,
            speakers: Arc::new(Speakers::new()),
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
        s.playing.store(true, Ordering::Release);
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
        // Having no speaker is not a failed song: a switch when one comes back still clears the end.
        s.no_output.store(true, Ordering::Relaxed);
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
        request_flush(&s, 0.0, false);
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

    /// Spatial Audio takes the sound early, and a book has a speed: the place is that of what is heard, at the speed it is
    /// heard at.
    #[test]
    fn the_place_is_what_is_heard_with_spatial_audio_and_a_speed() {
        let s = Shared::new(48_000);
        {
            let mut tl = s.timeline.lock().unwrap();
            tl.base = 10.0;
            tl.paces.extend([Pace { frame: 0, at: 10.0, speed: 1.0 }, Pace { frame: 96_000, at: 12.0, speed: 2.0 }]);
        }
        s.played.store(144_000, Ordering::Relaxed);
        assert_eq!(s.position(), 14.0, "a plain output: all of it is heard");
        s.ahead.store(24_000, Ordering::Relaxed);
        assert_eq!(s.position(), 13.0, "half a second is still to come, at double speed");
        s.ahead.store(72_000, Ordering::Relaxed);
        assert_eq!(s.position(), 11.5, "the new speed is handed over and not heard yet");
    }

    /// A 7.1 receiver or an audio interface plays stereo on two of its outputs only, the first two unless its owner chose
    /// others; a one-channel output (a speakerphone) gets both sides.
    #[test]
    fn stereo_plays_on_one_pair_and_mono_gets_both_sides() {
        // One frame of sound, then one of the decay after it.
        let two_frames = |channels: usize, pair: [usize; CHANNELS]| {
            let (mut prod, mut cons) = HeapRb::<f32>::new(64).split();
            let s = Shared::new(48_000);
            s.playing.store(true, Ordering::Relaxed);
            let mut cb = CallbackState { pair, gain: 1.0, ..CallbackState::new() };
            prod.push_slice(&[0.5, -0.25]);
            let mut out = vec![9.0f32; channels * 2];
            cb.render(&mut out, channels, &mut cons, &s);
            out
        };
        let stereo = two_frames(2, FRONT);
        assert_eq!(stereo[..2], [0.5, -0.25]);
        for (channels, at) in [(4, 0), (6, 0), (8, 0), (8, 2)] {
            for (frame, pair) in two_frames(channels, [at, at + 1]).chunks(channels).zip(stereo.chunks(2)) {
                assert_eq!(&frame[at..at + 2], pair, "the pair at {at} of {channels}: {frame:?}");
                assert_eq!(frame.iter().filter(|&&v| v != 0.0).count(), 2, "the other speakers of {channels}: {frame:?}");
            }
        }
        for (one, pair) in two_frames(1, FRONT).iter().zip(stereo.chunks(2)) {
            assert!((one - (pair[0] + pair[1]) / 2.0).abs() < 1e-6, "one channel got {one} of {pair:?}");
        }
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
            speakers: Arc::new(Speakers::new()),
        };
        p.preload("http://127.0.0.1:9/next");
        let pre_shared = p.shared.preload.lock().unwrap().as_ref().unwrap().source.shared().clone();
        // Matching load consumes the preloaded source instead of cancelling it.
        p.load("http://127.0.0.1:9/next");
        assert!(p.shared.preload.lock().unwrap().is_none());
        assert!(!pre_shared.cancel.load(Ordering::Relaxed));
        let active_sources = p.current.as_ref().unwrap().sources.lock().unwrap();
        assert!(matches!(active_sources.first(), Some(Download::Song(s)) if Arc::ptr_eq(s, &pre_shared)));
        drop(active_sources);
        // Mismatched load cancels the unused preloaded source.
        p.preload("http://127.0.0.1:9/other");
        let unused = p.shared.preload.lock().unwrap().as_ref().unwrap().source.shared().clone();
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

    fn wait(what: &str, secs: f64, mut ok: impl FnMut() -> bool) -> Duration {
        let t = Instant::now();
        while !ok() {
            assert!(t.elapsed().as_secs_f64() < secs, "waited {secs} s for: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
        t.elapsed()
    }

    /// A player whose speaker is the test: each call plays 5 ms (a step of `wait`) and returns them.
    fn player_and_speaker() -> (NativePlayer, impl FnMut() -> Vec<f32>) {
        let (producer, mut consumer) = HeapRb::<f32>::new(RING_SAMPLES).split();
        let p = NativePlayer {
            shared: Arc::new(Shared::new(44_100)),
            producer: Arc::new(Mutex::new(producer)),
            current: None,
            speakers: Arc::new(Speakers::new()),
        };
        let (shared, mut cb) = (p.shared.clone(), CallbackState::new());
        let speaker = move || {
            let mut out = vec![0.0f32; 220 * CHANNELS];
            cb.render(&mut out, CHANNELS, &mut consumer, &shared);
            out
        };
        (p, speaker)
    }

    /// Next, another song or sign-out while the decoder waits for bytes that don't come: the old song's threads end.
    #[test]
    fn a_song_left_while_it_waits_for_the_network_ends() {
        let (mut p, mut speaker) = player_and_speaker();
        // The first second and a part of the next one's sound, then the connection drops for good.
        p.load(&serve(FRAGMENTED, 6000, Duration::ZERO));
        wait("the first second", 10.0, || {
            speaker();
            p.position() > 0.9
        });
        std::thread::sleep(Duration::from_millis(200));
        let song = {
            let sources = p.current.as_ref().unwrap().sources.lock().unwrap();
            let Download::Song(song) = &sources[0] else { panic!("a song") };
            Arc::downgrade(song)
        };
        p.stop();
        wait("the old song's threads to end", 5.0, || song.upgrade().is_none());
    }

    /// The seek bar dragged to its right edge asks for exactly the song's length: the song is over, and a seek back
    /// still plays.
    #[test]
    fn a_seek_to_the_very_end_ends_the_song() {
        let (mut p, mut speaker) = player_and_speaker();
        p.load(&serve(FRAGMENTED, FRAGMENTED.len(), Duration::ZERO));
        wait("sound", 5.0, || {
            speaker();
            p.position() > 0.2
        });
        p.seek(p.duration().expect("the length is known once it plays"));
        // Playing on instead, from at most the ring (4.4 s) ahead, would take 3 s or more.
        wait("the song to end", 1.5, || {
            speaker();
            p.is_finished()
        });
        p.seek(1.0);
        wait("the song to play from there", 5.0, || {
            speaker();
            (1.1..2.0).contains(&p.position())
        });
        assert!(!p.is_finished());
    }

    /// The same while paused: the song waits at its end, or the app would go on to the next one out loud. Play ends it.
    #[test]
    fn a_paused_song_moved_to_its_end_is_over_only_after_play() {
        let (mut p, mut speaker) = player_and_speaker();
        p.load(&serve(FRAGMENTED, FRAGMENTED.len(), Duration::ZERO));
        wait("sound", 5.0, || {
            speaker();
            p.position() > 0.2
        });
        p.pause();
        p.seek(p.duration().expect("the length is known once it plays"));
        wait("the seek to the end", 5.0, || {
            speaker();
            p.is_draining()
        });
        for _ in 0..20 {
            speaker();
            assert!(!p.is_finished(), "the paused song ended by itself");
        }
        p.play();
        wait("the song to end", 1.5, || {
            speaker();
            p.is_finished()
        });
    }

    /// Another song is picked while no callback runs (AirPods still waking up, or the only headset switched off): once
    /// the output is there the new song starts from its beginning, not with what was left of the old one.
    #[test]
    fn a_song_picked_before_the_output_is_up_does_not_start_with_the_old_one() {
        let (mut p, mut speaker) = player_and_speaker();
        // A second of the old song is still buffered: loud, where the new one is a very quiet tone (peak 0.013).
        p.producer.lock().unwrap().push_slice(&vec![0.5f32; 44_100 * CHANNELS]);
        p.load(&serve(FRAGMENTED, FRAGMENTED.len(), Duration::ZERO));
        std::thread::sleep(Duration::from_millis(1000));
        let mut loudest = 0.0f32;
        wait("half a second of sound", 10.0, || {
            loudest = speaker().iter().fold(loudest, |m, s| m.max(s.abs()));
            p.position() > 0.5
        });
        assert!(loudest < 0.1, "the old song's sound came out under the new song: peak {loudest}");
    }

    /// A slow link: a seek past what has arrived waits for the download, and the position is the one asked for. A seek
    /// back into what is already here replaces it at once.
    #[test]
    fn a_seek_back_replaces_one_that_waits_for_the_download() {
        let (mut p, mut speaker) = player_and_speaker();
        // Two of the eight seconds are here; the rest does not come while this runs.
        p.load(&serve(FRAGMENTED, 7722, Duration::from_secs(20)));
        wait("a second of the song", 10.0, || {
            speaker();
            p.position() > 1.0
        });
        p.seek(7.0);
        std::thread::sleep(Duration::from_millis(400));
        speaker();
        let shown = p.position();
        p.seek(0.2);
        wait("the seek back into what is already here", 3.0, || {
            speaker();
            (0.3..0.9).contains(&p.position())
        });
        assert_eq!(shown, 7.0, "the position while the first seek waited");
    }

    /// Headphones with another sample rate are still connecting, and in that silence the person moves the seek bar, or a song
    /// starts in its middle (a jam, Listen Along): the music goes on from there once they are open.
    #[test]
    fn a_place_asked_for_while_a_speaker_with_another_rate_opens_is_kept() {
        for new_song in [false, true] {
            let (mut p, mut speaker) = player_and_speaker();
            p.load(&serve(FRAGMENTED, FRAGMENTED.len(), Duration::ZERO));
            wait("sound", 5.0, || {
                speaker();
                p.position() > 0.5
            });
            // The speaker's own ring is emptied by its next call.
            let (shared, (_, ring)) = (p.shared.clone(), HeapRb::<f32>::new(64).split());
            at_its_rate(&shared, &Mutex::new(ring), || {
                if new_song {
                    p.load(&serve(FRAGMENTED, FRAGMENTED.len(), Duration::ZERO));
                }
                p.seek(5.0);
                wait("the seek", 5.0, || (p.position() - 5.0).abs() < 0.1);
                Ok(((), 48_000))
            })
            .unwrap();
            let from = p.position();
            wait("sound", 5.0, || {
                speaker();
                p.position() > from + 0.2
            });
            assert!((5.1..6.0).contains(&p.position()), "asked for 5.0, went on from {from} (new song: {new_song})");
        }
    }

    /// Paused, or nothing played yet: the output stops after a second, or a Windows PC never goes to sleep and headphones
    /// stay with this computer. A seek meanwhile lands, and Play starts the output again.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_paused_player_stops_its_output() {
        struct Output(Cell<bool>);
        impl StreamTrait for Output {
            fn play(&self) -> Result<(), cpal::PlayStreamError> {
                self.0.set(true);
                Ok(())
            }
            fn pause(&self) -> Result<(), cpal::PauseStreamError> {
                self.0.set(false);
                Ok(())
            }
        }
        let (_producer, consumer) = HeapRb::<f32>::new(64).split();
        let (shared, consumer) = (Shared::new(48_000), Mutex::new(consumer));
        let (output, mut rest) = (Output(Cell::new(true)), Rest::default());
        assert!(rest.step(&output, &shared, &consumer) && output.0.get(), "stopped before the sound faded out");
        wait("the output to stop", 2.0, || {
            rest.step(&output, &shared, &consumer);
            !output.0.get()
        });
        request_flush(&shared, 30.0, false);
        rest.step(&output, &shared, &consumer);
        assert!(!shared.flush.load(Ordering::Acquire) && !output.0.get());
        shared.playing.store(true, Ordering::Release);
        assert!(rest.step(&output, &shared, &consumer) && output.0.get(), "Play did not start the output");
    }

    const TONE_MP3: &[u8] = include_bytes!("../tests/fixtures/tone.mp3");
    const STEREO_MP3: &[u8] = include_bytes!("../tests/fixtures/tone-stereo.mp3");

    /// Multi-request offline HTTP server supporting 200 and 206 byte ranges for fault-injection & gapless tests.
    fn serve_ranged(body: &'static [u8]) -> (String, Arc<AtomicU64>) {
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/track?clen={}", l.local_addr().unwrap(), body.len());
        let reqs = Arc::new(AtomicU64::new(0));
        let reqs_bg = reqs.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let reqs_c = reqs_bg.clone();
                std::thread::spawn(move || {
                    let mut c = c;
                    reqs_c.fetch_add(1, Ordering::AcqRel);
                    let mut r = BufReader::new(c.try_clone().unwrap());
                    let mut range: Option<(usize, Option<usize>)> = None;
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=")
                            && let Some((lo_s, hi_s)) = v.trim().split_once('-')
                            && let Ok(lo) = lo_s.parse::<usize>()
                        {
                            let hi = if hi_s.is_empty() { None } else { hi_s.parse::<usize>().ok() };
                            range = Some((lo, hi));
                        }
                    }
                    match range {
                        Some((lo, hi_opt)) if lo < body.len() => {
                            let hi = hi_opt.unwrap_or(body.len() - 1).min(body.len() - 1);
                            let slice = &body[lo..=hi];
                            let head = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {lo}-{hi}/{}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                                slice.len(),
                                body.len()
                            );
                            let _ = c.write_all(head.as_bytes());
                            let _ = c.write_all(slice);
                        }
                        _ => {
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = c.write_all(head.as_bytes());
                            let _ = c.write_all(body);
                        }
                    }
                });
            }
        });
        (url, reqs)
    }

    #[test]
    fn device_latency_subtracts_from_position_and_clamps_to_zero() {
        let s = Shared::new(48_000);
        s.played.store(48_000, Ordering::Relaxed); // 1.0 s handed to output
        assert_eq!(s.position(), 1.0);

        // 100 ms hardware latency -> 0.9 s heard.
        s.set_device_latency_us(100_000);
        assert!((s.position() - 0.9).abs() < 1e-6, "got {}", s.position());

        // Combined with 50 ms Spatial Audio `ahead` -> 0.85 s heard.
        s.ahead.store(2_400, Ordering::Relaxed);
        assert!((s.position() - 0.85).abs() < 1e-6, "got {}", s.position());

        // Early startup: played (50 ms) < hardware latency (100 ms) -> clamped to 0.0, never negative.
        s.ahead.store(0, Ordering::Relaxed);
        s.played.store(2_400, Ordering::Relaxed);
        assert_eq!(s.position(), 0.0);
    }

    #[test]
    fn stream_info_extracted_for_aac_and_mp3_fixtures() {
        assert_eq!(StreamInfo { codec: "AAC".into(), kbps: Some(128) }.label(), "AAC 128 kbps");
        assert_eq!(StreamInfo { codec: "MP3".into(), kbps: Some(0) }.label(), "MP3");
        assert_eq!(StreamInfo { codec: "Opus".into(), kbps: None }.label(), "Opus");
        for (name, body, want_codec) in [
            ("fragmented.m4a", FRAGMENTED, "AAC"),
            ("moov-at-end.m4a", MOOV_AT_END, "AAC"),
            ("tone.mp3", TONE_MP3, "MP3"),
            ("tone-stereo.mp3", STEREO_MP3, "MP3"),
        ] {
            let (url, _) = serve_ranged(body);
            let (mut p, mut speaker) = player_and_speaker();
            p.load(&url);
            wait(&format!("stream_info for {name}"), 5.0, || {
                speaker();
                p.stream_info().is_some_and(|i| i.kbps.is_some())
            });
            let info = p.stream_info().unwrap();
            assert_eq!(info.codec, want_codec, "{name}: {info:?}");
            assert!(info.kbps.is_some_and(|k| k > 0), "{name}: {info:?}");
            assert!(info.label().contains("kbps"), "{name}: {}", info.label());
            p.stop();
        }
    }

    #[test]
    fn pcm_tap_disabled_enabled_and_pause_end_to_end() {
        let (url, _) = serve_ranged(STEREO_MP3);
        let (mut p, mut speaker) = player_and_speaker();
        // Tap is off by default: beat_level stays 0 while audio plays.
        p.set_volume(0.0);
        p.load(&url);
        wait("audio playing", 5.0, || {
            speaker();
            p.position() > 0.2
        });
        assert_eq!(p.beat_level(), 0.0, "tap disabled must report 0.0");

        // Enable tap: energy becomes > 0 and <= 1.0 (pre-gain, works even at volume 0).
        p.set_tap_enabled(true);
        wait("tap energy", 3.0, || {
            speaker();
            p.beat_level() > 0.05
        });
        let level = p.beat_level();
        assert!(level > 0.05 && level <= 1.0, "unexpected beat_level {level}");

        // Pause: once callback sees pause and stops consuming, beat_level drops to 0.
        p.pause();
        for _ in 0..10 {
            speaker();
        }
        assert_eq!(p.beat_level(), 0.0, "paused player must report 0.0 beat_level");

        // Resume and then disable tap: immediately 0.
        p.play();
        wait("tap energy after resume", 3.0, || {
            speaker();
            p.beat_level() > 0.05
        });
        p.set_tap_enabled(false);
        assert_eq!(p.beat_level(), 0.0);
        p.stop();
    }

    #[test]
    fn stalled_server_cancel_and_seek_unblock_under_200ms() {
        // Part 1: server accepts TCP and never sends headers; stop + load good track unblocks fast.
        let stall_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stall_url = format!("http://{}/hang", stall_listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in stall_listener.incoming().flatten() {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(10));
                    drop(c);
                });
            }
        });
        let (good_url, _) = serve_ranged(MOOV_AT_END);
        let (mut p, mut speaker) = player_and_speaker();
        p.load(&stall_url);
        std::thread::sleep(Duration::from_millis(40));
        let t_stop = Instant::now();
        p.stop();
        assert!(t_stop.elapsed() < Duration::from_millis(200), "stop took {:?}", t_stop.elapsed());
        p.load(&good_url);
        wait("good track after stalled cancel", 3.0, || {
            speaker();
            p.position() > 0.1
        });
        p.stop();

        // Part 2: server serves 2 s of FRAGMENTED then stalls for 15 s; seek into stalled tail then back to 0.2 s.
        let (mut p, mut speaker) = player_and_speaker();
        p.load(&serve(FRAGMENTED, 7722, Duration::from_secs(15)));
        wait("first second", 5.0, || {
            speaker();
            p.position() > 0.8
        });
        p.seek(7.0);
        std::thread::sleep(Duration::from_millis(80));
        let t_seek = Instant::now();
        p.seek(0.2);
        assert!(t_seek.elapsed() < Duration::from_millis(200), "seek() blocked for {:?}", t_seek.elapsed());
        // Each `wait()` iteration pumps 5 ms of simulated audio and sleeps 5 ms, so reaching 0.25 s
        // after 100 ms prebuffer takes ~15 iterations (~150-300 ms on a loaded CI runner), which is
        // still far below the 15 s stall.
        let took = wait("seek back from stalled region", 2.0, || {
            speaker();
            (0.25..0.9).contains(&p.position())
        });
        assert!(took < Duration::from_secs(2), "seek back took {:?} (total {:?})", took, t_seek.elapsed());
        p.stop();
    }

    #[test]
    fn gapless_handoff_transitions_seamlessly_from_a_to_b() {
        // Track A: 8 s fragmented AAC (44.1 kHz, longer than the 4 s ring so live EOF handoff runs).
        // Track B: MP3 (22.05 kHz mono) — exercises cross-codec & cross-rate handoff!
        let (url_a, _) = serve_ranged(FRAGMENTED);
        let (url_b, reqs_b) = serve_ranged(TONE_MP3);
        let (mut p, mut speaker) = player_and_speaker();

        p.load(&url_a);
        wait("Track A playing", 5.0, || {
            speaker();
            p.position() > 0.3 && p.stream_info().is_some_and(|i| i.codec == "AAC")
        });
        let dur_a = p.duration().expect("Track A duration");
        assert!((dur_a - 8.0).abs() < 0.2, "dur_a={dur_a}");

        // Seek near end (6.5 s) so the test finishes quickly while still exercising live decode -> EOF -> handoff.
        p.seek(6.5);
        wait("Track A at 6.5 s", 5.0, || {
            speaker();
            p.position() >= 6.55 && !p.shared.flush.load(Ordering::Acquire)
        });

        // Preload Track B (may either stay Ready in slot or immediately hand off once Track A decodes its last 1.5 s).
        p.preload(&url_b);
        wait("Track B preloaded or queued", 5.0, || {
            let ready = p
                .shared
                .preload
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|j| matches!(*j.state.lock().unwrap(), PreloadState::Ready(_)));
            ready || !p.shared.timeline.lock().unwrap().pending.is_empty()
        });
        assert!(reqs_b.load(Ordering::Acquire) >= 1);

        // Pump speaker continuously through Track A's EOF into Track B.
        let mut saw_advance: Option<String> = None;
        let mut saw_finished_before_advance = false;
        let mut saw_flush = false;
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(10) {
            speaker();
            if p.shared.flush.load(Ordering::Acquire) {
                saw_flush = true;
            }
            if saw_advance.is_none() && p.is_finished() {
                saw_finished_before_advance = true;
            }
            if let Some(next) = p.take_gapless_advance() {
                assert!(saw_advance.is_none(), "take_gapless_advance must return Some only once");
                saw_advance = Some(next);
            }
            if saw_advance.is_some() && p.position() > 0.3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }

        assert_eq!(saw_advance.as_deref(), Some(url_b.as_str()), "must seamlessly hand off to Track B");
        assert!(!saw_finished_before_advance, "is_finished() must never become true for outgoing Track A");
        assert!(!saw_flush, "gapless handoff must not flush the ring buffer");
        assert_eq!(p.take_gapless_advance(), None, "second poll must return None");
        assert_eq!(p.stream_info().map(|i| i.codec).as_deref(), Some("MP3"), "StreamInfo must update to Track B");
        assert!(p.position() > 0.3 && p.position() < 1.5, "position must advance inside Track B, got {}", p.position());

        // Track B itself has no Track C preloaded, so it finishes cleanly at its own EOF.
        wait("Track B finishes cleanly", 10.0, || {
            speaker();
            p.is_finished()
        });
        p.stop();
    }

    #[test]
    fn manual_load_consumes_ready_preloaded_decoder_immediately() {
        let (url_b, reqs_b) = serve_ranged(MOOV_AT_END);
        let (mut p, mut speaker) = player_and_speaker();
        p.preload(&url_b);
        wait("preload ready", 5.0, || {
            let slot = p.shared.preload.lock().unwrap();
            slot.as_ref().is_some_and(|j| matches!(*j.state.lock().unwrap(), PreloadState::Ready(_)))
        });
        let reqs_before = reqs_b.load(Ordering::Acquire);
        p.load(&url_b);
        assert!(p.shared.preload.lock().unwrap().is_none(), "preload slot should be consumed");
        wait("preloaded track playing", 3.0, || {
            speaker();
            p.position() > 0.2
        });
        assert_eq!(reqs_b.load(Ordering::Acquire), reqs_before, "manual load must reuse pre-opened decoder without re-fetching");
        assert_eq!(p.stream_info().map(|i| i.codec).as_deref(), Some("AAC"));
        p.stop();
    }

    #[test]
    fn gapless_does_not_swap_when_paused_at_eof() {
        let (url_a, _) = serve_ranged(MOOV_AT_END);
        let (url_b, _) = serve_ranged(TONE_MP3);
        let (mut p, mut speaker) = player_and_speaker();
        p.load(&url_a);
        wait("Track A playing", 5.0, || {
            speaker();
            p.position() > 0.2
        });
        p.pause();
        p.preload(&url_b);
        wait("Track B ready while paused", 5.0, || {
            let slot = p.shared.preload.lock().unwrap();
            slot.as_ref().is_some_and(|j| matches!(*j.state.lock().unwrap(), PreloadState::Ready(_)))
        });
        // Decoder finishes Track A while paused: must mark eof, NOT swap to Track B.
        wait("draining while paused", 5.0, || {
            speaker();
            p.is_draining()
        });
        std::thread::sleep(Duration::from_millis(40));
        speaker();
        assert_eq!(p.take_gapless_advance(), None);
        assert!(p.shared.preload.lock().unwrap().is_some(), "paused player must not consume preload");
        assert!(!p.is_finished());
        assert_eq!(p.stream_info().map(|i| i.codec).as_deref(), Some("AAC"));
        p.stop();
    }

    #[test]
    fn seek_before_gapless_boundary_rolls_back_to_outgoing_track() {
        let (url_a, _) = serve_ranged(MOOV_AT_END);
        let (url_b, _) = serve_ranged(TONE_MP3);
        let (mut p, mut speaker) = player_and_speaker();
        p.load(&url_a);
        wait("Track A at 0.5 s", 5.0, || {
            speaker();
            p.position() > 0.5
        });
        p.preload(&url_b);
        // Wait for decoder to consume Track B while Track A drains and queue Track B in `pending`
        // while speaker has only played ~0.5 s of Track A!
        wait("gapless transition queued in tail", 5.0, || {
            !p.shared.timeline.lock().unwrap().pending.is_empty()
        });
        let first_tx_id = p.shared.timeline.lock().unwrap().pending[0].id;
        assert_eq!(p.take_gapless_advance(), None, "not crossed yet");
        assert_eq!(p.stream_info().map(|i| i.codec).as_deref(), Some("AAC"));

        // Seek back to 0.1 s inside Track A BEFORE crossing into Track B: must stay on Track A, cancel the first
        // uncrossed transition, and restore Track B for a fresh gapless handoff when Track A reaches EOF again.
        p.seek(0.1);
        wait("rolled back to 0.1 s of Track A", 5.0, || {
            speaker();
            !p.shared.flush.load(Ordering::Acquire) && (0.1..0.25).contains(&p.position())
        });
        for _ in 0..40 {
            speaker();
        }
        assert_eq!(p.take_gapless_advance(), None, "rollback must not advance to Track B");
        assert_eq!(p.stream_info().map(|i| i.codec).as_deref(), Some("AAC"), "must stay on Track A");
        assert!((0.25..0.6).contains(&p.position()), "must play Track A from 0.1 s, got {}", p.position());
        let restored = p.shared.preload.lock().unwrap().is_some()
            || p.shared.timeline.lock().unwrap().pending.iter().any(|tr| tr.id > first_tx_id);
        assert!(restored, "Track B must be restored for a fresh gapless handoff");
        p.stop();
    }

    #[test]
    fn cancelled_preload_is_not_committed_and_tail_fetch_is_cancelled_on_crossing() {
        // Part 1: a cancelled PreloadJob still sitting in the slot must never be committed or cause a stream error.
        let (url_a, _) = serve_ranged(MOOV_AT_END);
        let (url_b, _) = serve_ranged(TONE_MP3);
        let (mut p, mut speaker) = player_and_speaker();
        p.load(&url_a);
        wait("Track A playing", 5.0, || {
            speaker();
            p.position() > 0.2
        });
        // Pause while preloading Track B, wait until Ready, mark it cancelled (simulating an in-flight cancel race),
        // then resume: Track A must finish cleanly without ever advancing to Track B or setting an error.
        p.pause();
        p.preload(&url_b);
        wait("Track B ready", 5.0, || {
            p.shared
                .preload
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|j| matches!(*j.state.lock().unwrap(), PreloadState::Ready(_)))
        });
        p.shared.preload.lock().unwrap().as_ref().unwrap().cancel();
        p.play();
        wait("Track A finishes without committing cancelled preload", 8.0, || {
            speaker();
            p.is_finished()
        });
        assert_eq!(p.take_gapless_advance(), None, "cancelled preload must never commit");
        assert_eq!(p.error(), None, "cancelled preload must not trigger a stream error");
        p.stop();

        // Part 2: once playback crosses a gapless boundary, the outgoing tail's fetch source is cancelled cleanly.
        let (url_a2, _) = serve_ranged(MOOV_AT_END);
        let (url_b2, _) = serve_ranged(FRAGMENTED);
        let (mut p, mut speaker) = player_and_speaker();
        p.load(&url_a2);
        wait("Track A2 started", 5.0, || {
            speaker();
            p.position() > 0.2
        });
        let track_a_shared = {
            let sources = p.current.as_ref().unwrap().sources.lock().unwrap();
            let Download::Song(s) = &sources[0] else { panic!("song") };
            s.clone()
        };
        p.preload(&url_b2);
        wait("gapless advance to B2", 10.0, || {
            speaker();
            p.take_gapless_advance().as_deref() == Some(url_b2.as_str())
        });
        // Keep playing briefly so the decoder notices the crossing and drops `tail`.
        wait("outgoing Track A2 fetch cancelled", 3.0, || {
            speaker();
            track_a_shared.cancel.load(Ordering::Acquire)
        });
        p.stop();
    }

    /// The owner's bug: AirPods go back in the case and the song goes on, out loud, on the speakers. On this
    /// computer's real sound system, with headphones that really come and go. Silent: at volume 0 the position still
    /// moves. (Not on Windows: its build machines have no sound device at all.)
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    #[ignore = "opens this computer's real output (silently)"]
    fn headphones_taken_away_pause_the_song_and_coming_back_does_not_start_it() {
        use real::{TestHeadphones, picks};
        let name = "Tapedeck Test Headphones";
        let on = TestHeadphones::connect(name);
        let mut p = NativePlayer::new().unwrap();
        p.set_volume(0.0);
        if picks() {
            wait("the headphones in the speaker menu", 2.0, || p.output_devices().iter().any(|n| n == name));
            p.set_output_device(Some(name.into()));
        }
        if cfg!(target_os = "macos") {
            wait("the headphones to open", 5.0, || p.speakers.open.lock().unwrap().as_deref() == Some(name));
        }
        p.load(&serve(FRAGMENTED, FRAGMENTED.len(), Duration::ZERO));
        wait("sound", 5.0, || p.position() > 0.5);
        on.disconnect();
        let took = wait("the pause", 2.0, || !p.is_playing());
        println!("paused {} ms after the headphones went away", took.as_millis());
        assert_eq!(p.take_lost_output().as_deref(), Some(name));
        let at = p.position();
        std::thread::sleep(Duration::from_millis(800));
        assert!((p.position() - at).abs() < 0.3, "the position moved from {at} to {}", p.position());
        let on = TestHeadphones::connect(name);
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!p.is_playing(), "coming back started the song");
        p.play();
        wait("the song to go on from where it was", 5.0, || p.position() > at + 0.2);
        assert!(p.is_playing() && p.take_lost_output().is_none());
        if picks() {
            // Back to the speakers in Tapedeck's menu, and the headphones straight into their case: plays on.
            p.set_output_device(None);
            wait("the speakers to open", 5.0, || p.speakers.open.lock().unwrap().as_deref().is_some_and(|o| o != name));
            on.disconnect();
            std::thread::sleep(Duration::from_millis(1000));
            assert!(p.is_playing() && p.take_lost_output().is_none(), "leaving the headphones by choice paused the song");
        } else {
            on.disconnect();
        }
    }

    /// Paused: the Mac stops sending sound within the two seconds Apple asks for, so AirPods can go to the phone; a
    /// seek meanwhile lands, and Play goes on from there.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "opens this computer's real output (silently)"]
    fn a_paused_player_lets_the_headphones_go() {
        let name = "Tapedeck Rest Headphones";
        let on = real::TestHeadphones::connect(name);
        let mut p = NativePlayer::new().unwrap();
        p.set_volume(0.0);
        p.set_output_device(Some(name.into()));
        wait("the headphones to open", 5.0, || p.speakers.open.lock().unwrap().as_deref() == Some(name));
        p.load(&serve(FRAGMENTED, FRAGMENTED.len(), Duration::ZERO));
        wait("sound", 5.0, || p.position() > 0.5);
        assert!(on.running());
        p.pause();
        let took = wait("the output to stop", 2.0, || !on.running());
        println!("silent {} ms after the pause", took.as_millis());
        p.seek(4.0);
        wait("the seek", 2.0, || (p.position() - 4.0).abs() < 0.2);
        assert!(!on.running());
        p.play();
        let took = wait("the song to go on from there", 3.0, || p.position() > 4.3);
        println!("300 ms of sound {} ms after Play", took.as_millis());
        assert!(on.running() && p.position() < 5.5);
        on.disconnect();
    }

    /// Headphones run in telephone quality while a call uses their microphone. Opened then, the song plays in full quality
    /// once the call is over, without a pause, and goes on through the next call. (Changes the sample rate of this Mac's own
    /// output for a moment.)
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "opens this computer's real output (silently)"]
    fn headphones_back_from_a_call_are_opened_again() {
        let name = "Tapedeck Call Headphones";
        let on = real::TestHeadphones::connect(name);
        {
            let back = real::PutBack(&on, on.rate());
            let other = [44_100, 48_000, 88_200, 96_000].into_iter().find(|&r| r != back.1 && on.set_rate(r)).expect("a second sample rate");
            let (call, music) = (back.1.min(other), back.1.max(other));
            let runs_at = |rate: u32| {
                on.set_rate(rate);
                wait("the headphones' new rate", 5.0, || on.rate() == rate);
            };
            runs_at(call);
            let mut p = NativePlayer::new().unwrap();
            p.set_volume(0.0);
            p.set_output_device(Some(name.into()));
            wait("the headphones to open", 5.0, || p.speakers.open.lock().unwrap().as_deref() == Some(name));
            assert_eq!(p.output_rate(), call);
            p.load(&serve(FRAGMENTED, FRAGMENTED.len(), Duration::ZERO));
            wait("sound", 5.0, || p.position() > 0.5);
            runs_at(music);
            let took = wait("full quality", 3.0, || p.output_rate() == music);
            println!("in full quality {} ms after the call", took.as_millis());
            let at = p.position();
            wait("the song to go on", 5.0, || p.position() > at + 0.5);
            runs_at(call);
            let at = p.position();
            wait("the song to go on through the next call", 5.0, || p.position() > at + 1.0);
            assert_eq!(p.output_rate(), music);
            assert!(p.is_playing() && p.take_lost_output().is_none());
        }
        on.disconnect();
    }

    /// Nothing picked: the system's own speaker opens and plays.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    #[ignore = "opens this computer's real output (silently)"]
    fn the_system_default_plays() {
        let mut p = NativePlayer::new().unwrap();
        p.set_volume(0.0);
        p.load(&serve(FRAGMENTED, FRAGMENTED.len(), Duration::ZERO));
        wait("sound", 5.0, || p.position() > 0.5);
        assert!(p.is_playing() && p.error().is_none());
    }

    /// Headphones that can be put on and taken off for real: a sink of the sound server, made the default as the
    /// desktop does with Bluetooth headphones. Another sink stands in for the speakers.
    #[cfg(target_os = "linux")]
    mod real {
        pub struct TestHeadphones(String);

        pub fn picks() -> bool {
            false
        }

        fn pactl(args: &[&str]) -> String {
            let out = std::process::Command::new("pactl").args(args).output().expect("pactl");
            assert!(out.status.success(), "pactl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        }

        impl TestHeadphones {
            pub fn connect(name: &str) -> Self {
                if !pactl(&["list", "short", "sinks"]).contains("td_speakers") {
                    pactl(&["load-module", "module-null-sink", "sink_name=td_speakers"]);
                }
                let shown = format!("sink_properties='device.description=\"{name}\"'");
                let module = pactl(&["load-module", "module-null-sink", "sink_name=td_headphones", &shown]);
                pactl(&["set-default-sink", "td_headphones"]);
                Self(module)
            }
            pub fn disconnect(self) {
                pactl(&["unload-module", &self.0]);
            }
        }
    }

    /// Headphones that can be put on and taken off for real: a CoreAudio aggregate device over this Mac's own output,
    /// private to this process (no other app and no setting sees it).
    #[cfg(target_os = "macos")]
    mod real {
        use core_foundation::{base::TCFType, boolean::CFBoolean, dictionary::CFDictionary, string::CFString};
        use coreaudio_sys::*;

        pub struct TestHeadphones(AudioObjectID);

        const RATE: AudioObjectPropertyAddress =
            AudioObjectPropertyAddress { mSelector: kAudioDevicePropertyNominalSampleRate, mScope: kAudioObjectPropertyScopeGlobal, mElement: 0 };

        /// Picked in Tapedeck's menu, so the test leaves a Mac's own sound settings alone. A build machine sets
        /// `TAPEDECK_TEST_SYSTEM_DEFAULT` and gets the other way in: the headphones become the system's output.
        pub fn picks() -> bool {
            std::env::var_os("TAPEDECK_TEST_SYSTEM_DEFAULT").is_none()
        }

        /// Gives the headphones (and the output they are made of) this rate again, also when the test fails.
        pub struct PutBack<'a>(pub &'a TestHeadphones, pub u32);
        impl Drop for PutBack<'_> {
            fn drop(&mut self) {
                self.0.set_rate(self.1);
            }
        }

        impl TestHeadphones {
            pub fn connect(name: &str) -> Self {
                let key = |k: &[u8]| CFString::new(std::str::from_utf8(k).unwrap().trim_end_matches('\0'));
                let uid = CFString::new(&format!("com.tapedeck.test.{}.{name}", std::process::id()));
                let sub = CFDictionary::from_CFType_pairs(&[(key(kAudioSubDeviceUIDKey), CFString::new(&default_uid()))]);
                let list = core_foundation::array::CFArray::from_CFTypes(&[sub]);
                let desc = CFDictionary::from_CFType_pairs(&[
                    (key(kAudioAggregateDeviceUIDKey), uid.as_CFType()),
                    (key(kAudioAggregateDeviceNameKey), CFString::new(name).as_CFType()),
                    (key(kAudioAggregateDeviceSubDeviceListKey), list.as_CFType()),
                    (key(kAudioAggregateDeviceIsPrivateKey), CFBoolean::from(picks()).as_CFType()),
                ]);
                let mut id = 0;
                // SAFETY: a description dictionary as documented for AudioHardwareCreateAggregateDevice.
                let st = unsafe { AudioHardwareCreateAggregateDevice(desc.as_concrete_TypeRef() as _, &mut id) };
                assert_eq!(st, 0, "create the test headphones");
                if !picks() {
                    let a = AudioObjectPropertyAddress { mSelector: kAudioHardwarePropertyDefaultOutputDevice, mScope: kAudioObjectPropertyScopeGlobal, mElement: 0 };
                    // A new device needs a moment before it can be the default.
                    super::wait("the test headphones as the system's output", 5.0, || {
                        // SAFETY: a device id, the property's type.
                        let set = unsafe { AudioObjectSetPropertyData(kAudioObjectSystemObject, &a, 0, std::ptr::null(), 4, (&raw const id).cast()) };
                        let now = super::outputs::Watch::start(std::thread::current()).default(&cpal::default_host());
                        set == 0 && now.is_some_and(|d| d.name == name)
                    });
                }
                Self(id)
            }
            /// This process is sending it sound (silence too).
            pub fn running(&self) -> bool {
                let a = AudioObjectPropertyAddress { mSelector: kAudioDevicePropertyDeviceIsRunning, mScope: kAudioObjectPropertyScopeGlobal, mElement: 0 };
                let (mut on, mut size) = (0u32, 4);
                // SAFETY: `on` is the four bytes the property has.
                assert_eq!(unsafe { AudioObjectGetPropertyData(self.0, &a, 0, std::ptr::null(), &mut size, (&raw mut on).cast()) }, 0);
                on != 0
            }
            pub fn rate(&self) -> u32 {
                let (mut rate, mut size) = (0f64, 8);
                // SAFETY: `rate` is the eight bytes the property has.
                assert_eq!(unsafe { AudioObjectGetPropertyData(self.0, &RATE, 0, std::ptr::null(), &mut size, (&raw mut rate).cast()) }, 0);
                rate as u32
            }
            /// False when it has no such rate.
            pub fn set_rate(&self, rate: u32) -> bool {
                let rate = f64::from(rate);
                // SAFETY: the property's type.
                unsafe { AudioObjectSetPropertyData(self.0, &RATE, 0, std::ptr::null(), 8, (&raw const rate).cast()) == 0 }
            }
            pub fn disconnect(self) {
                // SAFETY: the id this test created.
                assert_eq!(unsafe { AudioHardwareDestroyAggregateDevice(self.0) }, 0);
            }
        }

        fn default_uid() -> String {
            let get = |object, selector, out: *mut std::ffi::c_void, mut size: u32| {
                let a = AudioObjectPropertyAddress { mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: 0 };
                // SAFETY: `out` points at `size` writable bytes of the property's documented type.
                assert_eq!(unsafe { AudioObjectGetPropertyData(object, &a, 0, std::ptr::null(), &mut size, out) }, 0);
            };
            let mut id: AudioObjectID = 0;
            get(kAudioObjectSystemObject, kAudioHardwarePropertyDefaultOutputDevice, (&raw mut id).cast(), 4);
            assert_ne!(id, 0, "this Mac has no output device");
            let mut uid: core_foundation::string::CFStringRef = std::ptr::null();
            get(id, kAudioDevicePropertyDeviceUID, (&raw mut uid).cast(), 8);
            // SAFETY: the property returns a string this process owns.
            unsafe { CFString::wrap_under_create_rule(uid) }.to_string()
        }
    }
}
