//! Lock-free, latency-aligned PCM beat energy tap.
//! Active only when enabled (`set_enabled(true)`); zero locks, zero allocations on the audio callback.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

/// Frames averaged into one energy bucket (~0.67 ms at 48 kHz).
pub(crate) const BUCKET_FRAMES: usize = 32;
/// Ring buffer length in buckets (2048 * 32 = 65536 frames ≈ 1.36 s at 48 kHz, 8 KB RAM).
const BUCKETS: usize = 2048;
const BUCKET_MASK: usize = BUCKETS - 1;
/// Integration window for instantaneous energy (~21 ms at 48 kHz).
const WINDOW_BUCKETS: i64 = 32;
/// After this long without fresh callback renders, energy drops to 0.
const STALE_SECS: i64 = 1;

pub(crate) struct Tap {
    enabled: AtomicBool,
    /// Bumped when enabled toggles so the callback writer resets cleanly.
    epoch: AtomicU64,
    /// Seqlock counter: odd while writer updates timeline metadata, even when consistent.
    seq: AtomicU64,
    /// Total complete buckets written since the last reset.
    put_buckets: AtomicU64,
    /// Bucket index reaching the listener's ears at `at_ns` (`put_buckets - delay_buckets`).
    /// Signed so early startup (when `put_buckets < delay_buckets`) waits for hardware latency.
    heard_buckets: AtomicI64,
    /// Nanoseconds since `origin` when `heard_buckets` was recorded (0 = inactive/flushed/paused).
    at_ns: AtomicU64,
    /// Output sample rate when `heard_buckets` was recorded.
    rate: AtomicU32,
    /// Per-bucket mean-square mono sample energy (`f32::to_bits()`).
    ring: Box<[AtomicU32; BUCKETS]>,
    origin: Instant,
}

/// Callback-thread writer state for `Tap`: never shared, never locks, never allocates.
pub(crate) struct TapWriter {
    seen_epoch: u64,
    sum_sq: f32,
    count: usize,
    put: u64,
}

impl TapWriter {
    pub(crate) fn new() -> Self {
        Self { seen_epoch: 0, sum_sq: 0.0, count: 0, put: 0 }
    }

    #[inline]
    pub(crate) fn sync_epoch(&mut self, tap: &Tap) -> bool {
        if !tap.enabled.load(Ordering::Relaxed) {
            return false;
        }
        let ep = tap.epoch.load(Ordering::Acquire);
        if ep != self.seen_epoch {
            self.seen_epoch = ep;
            self.sum_sq = 0.0;
            self.count = 0;
            self.put = 0;
            tap.clear_mark();
        }
        true
    }

    #[inline]
    pub(crate) fn push_frame(&mut self, tap: &Tap, l: f32, r: f32) {
        let mono = (l + r) * 0.5;
        self.sum_sq += mono * mono;
        self.count += 1;
        if self.count == BUCKET_FRAMES {
            let ms = self.sum_sq / BUCKET_FRAMES as f32;
            tap.ring[(self.put as usize) & BUCKET_MASK].store(ms.to_bits(), Ordering::Relaxed);
            self.put += 1;
            self.sum_sq = 0.0;
            self.count = 0;
        }
    }

    #[inline]
    pub(crate) fn mark(&mut self, tap: &Tap, delay_frames: u64, rate: u32) {
        // Flush a partial bucket if this is the very first short buffer so small bursts register.
        let put = self.put;
        if put == 0 && self.count > 0 {
            let ms = self.sum_sq / self.count as f32;
            tap.ring[0].store(ms.to_bits(), Ordering::Relaxed);
            let delay_buckets = (delay_frames / BUCKET_FRAMES as u64) as i64;
            tap.publish_mark(1, 1 - delay_buckets, rate);
            return;
        }
        if put > 0 {
            let delay_buckets = (delay_frames / BUCKET_FRAMES as u64) as i64;
            tap.publish_mark(put, put as i64 - delay_buckets, rate);
        }
    }

    #[inline]
    pub(crate) fn reset_stream(&mut self, tap: &Tap) {
        self.sum_sq = 0.0;
        self.count = 0;
        self.put = 0;
        tap.clear_mark();
    }
}

impl Tap {
    pub(crate) fn new() -> Self {
        let ring: Vec<AtomicU32> = (0..BUCKETS).map(|_| AtomicU32::new(0)).collect();
        let ring: Box<[AtomicU32; BUCKETS]> = ring.try_into().ok().expect("bucket count matches");
        Self {
            enabled: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            seq: AtomicU64::new(0),
            put_buckets: AtomicU64::new(0),
            heard_buckets: AtomicI64::new(0),
            at_ns: AtomicU64::new(0),
            rate: AtomicU32::new(0),
            ring,
            origin: Instant::now(),
        }
    }

    pub(crate) fn set_enabled(&self, on: bool) {
        if self.enabled.swap(on, Ordering::AcqRel) != on {
            self.clear_mark();
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
    }

    #[inline]
    fn now_ns(&self) -> u64 {
        // Never returns 0 (0 is the sentinel for inactive/cleared).
        (Instant::now().saturating_duration_since(self.origin).as_nanos() as u64).max(1)
    }

    #[inline]
    fn clear_mark(&self) {
        self.at_ns.store(0, Ordering::Release);
    }

    #[inline]
    fn publish_mark(&self, put: u64, heard: i64, rate: u32) {
        let now = self.now_ns();
        self.seq.fetch_add(1, Ordering::Relaxed);
        std::sync::atomic::fence(Ordering::Release);
        self.put_buckets.store(put, Ordering::Relaxed);
        self.heard_buckets.store(heard, Ordering::Relaxed);
        self.rate.store(rate, Ordering::Relaxed);
        self.at_ns.store(now, Ordering::Relaxed);
        self.seq.fetch_add(1, Ordering::Release);
    }

    /// Latency-aligned instantaneous playback energy in `0.0..=1.0`, or `0.0` when disabled/paused/silent.
    pub(crate) fn beat_level(&self) -> f32 {
        if !self.enabled.load(Ordering::Acquire) {
            return 0.0;
        }
        let now = self.now_ns();
        for _ in 0..8 {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 & 1 != 0 {
                std::hint::spin_loop();
                continue;
            }
            let at_ns = self.at_ns.load(Ordering::Relaxed);
            let put = self.put_buckets.load(Ordering::Relaxed);
            let heard = self.heard_buckets.load(Ordering::Relaxed);
            let rate = self.rate.load(Ordering::Relaxed);
            if at_ns == 0 || put == 0 || rate == 0 {
                std::sync::atomic::fence(Ordering::Acquire);
                if self.seq.load(Ordering::Relaxed) == s1 {
                    return 0.0;
                }
                continue;
            }
            let elapsed_ns = now.saturating_sub(at_ns);
            let gone = ((u128::from(elapsed_ns) * u128::from(rate)) / (1_000_000_000u128 * BUCKET_FRAMES as u128)) as i64;
            let stale = (i64::from(rate) * STALE_SECS) / BUCKET_FRAMES as i64;
            if gone > stale {
                std::sync::atomic::fence(Ordering::Acquire);
                if self.seq.load(Ordering::Relaxed) == s1 {
                    return 0.0;
                }
                continue;
            }
            let end = (heard + gone).min(put as i64);
            if end <= 0 {
                std::sync::atomic::fence(Ordering::Acquire);
                if self.seq.load(Ordering::Relaxed) == s1 {
                    return 0.0;
                }
                continue;
            }
            let oldest = (put as i64 - BUCKETS as i64).max(0);
            let start = (end - WINDOW_BUCKETS).max(oldest);
            if start >= end {
                std::sync::atomic::fence(Ordering::Acquire);
                if self.seq.load(Ordering::Relaxed) == s1 {
                    return 0.0;
                }
                continue;
            }
            let mut sum = 0.0f32;
            for i in start..end {
                let bits = self.ring[(i as usize) & BUCKET_MASK].load(Ordering::Relaxed);
                sum += f32::from_bits(bits);
            }
            std::sync::atomic::fence(Ordering::Acquire);
            if self.seq.load(Ordering::Relaxed) == s1 {
                let rms = (sum / (end - start) as f32).max(0.0).sqrt();
                if rms <= 0.0 {
                    return 0.0;
                }
                return (rms * 2.5).powf(0.75).clamp(0.0, 1.0);
            }
        }
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn disabled_tap_returns_zero_even_with_loud_audio() {
        let tap = Tap::new();
        let mut w = TapWriter::new();
        assert!(!w.sync_epoch(&tap));
        assert_eq!(tap.beat_level(), 0.0);
    }

    #[test]
    fn enabled_tap_measures_energy_and_clamps_to_unit_range() {
        let tap = Tap::new();
        let mut w = TapWriter::new();
        tap.set_enabled(true);
        assert!(w.sync_epoch(&tap));
        // Silence -> 0.0
        for _ in 0..512 {
            w.push_frame(&tap, 0.0, 0.0);
        }
        w.mark(&tap, 0, 48_000);
        assert_eq!(tap.beat_level(), 0.0);

        // Moderate tone -> strictly in (0, 1)
        for i in 0..1024 {
            let s = (i as f32 * 0.1).sin() * 0.2;
            w.push_frame(&tap, s, s);
        }
        w.mark(&tap, 0, 48_000);
        let mid = tap.beat_level();
        assert!(mid > 0.1 && mid < 1.0, "moderate tone energy: {mid}");

        // Full-scale -> clamped <= 1.0
        for _ in 0..1024 {
            w.push_frame(&tap, 1.0, 1.0);
        }
        w.mark(&tap, 0, 48_000);
        let loud = tap.beat_level();
        assert!(loud > mid && loud <= 1.0, "loud energy {loud} vs mid {mid}");

        // Disabling returns 0 immediately.
        tap.set_enabled(false);
        assert_eq!(tap.beat_level(), 0.0);
    }

    #[test]
    fn tap_aligns_energy_to_hardware_latency() {
        let tap = Tap::new();
        let mut w = TapWriter::new();
        tap.set_enabled(true);
        assert!(w.sync_epoch(&tap));
        // 100 ms of silence followed by 100 ms of loud audio, with 100 ms output latency.
        let delay_frames = 4_800u64; // 100 ms at 48 kHz
        for _ in 0..delay_frames {
            w.push_frame(&tap, 0.0, 0.0);
        }
        for _ in 0..delay_frames {
            w.push_frame(&tap, 0.8, 0.8);
        }
        w.mark(&tap, delay_frames, 48_000);
        // Right now the listener is still hearing the silence!
        let before = tap.beat_level();
        assert!(before < 0.05, "loud burst showed up before hardware latency elapsed: {before}");

        // After 110 ms, the loud burst has reached the listener's ears.
        std::thread::sleep(Duration::from_millis(110));
        let after = tap.beat_level();
        assert!(after > 0.5, "loud burst did not appear after latency elapsed: {after}");
    }

    #[test]
    fn reset_stream_clears_energy_immediately() {
        let tap = Tap::new();
        let mut w = TapWriter::new();
        tap.set_enabled(true);
        w.sync_epoch(&tap);
        for _ in 0..512 {
            w.push_frame(&tap, 0.5, 0.5);
        }
        w.mark(&tap, 0, 48_000);
        assert!(tap.beat_level() > 0.1);
        w.reset_stream(&tap);
        assert_eq!(tap.beat_level(), 0.0);
    }
}
