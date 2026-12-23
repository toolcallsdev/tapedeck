//! Sleep timer: stop playing after a while, or when the playing song ends. The last
//! seconds fade out, like a radio turned down, then playback pauses and the volume is back.
use std::time::{Duration, Instant};

/// The last part of a timed sleep fades the volume to nothing.
pub const FADE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sleep {
    Minutes(u32),
    /// Or of a book's chapter, while one plays.
    EndOfSong,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Timer {
    At(Instant),
    EndOfSong,
}

/// What the player does on this tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    /// Keep playing at this share of the volume (1.0 = as set).
    Gain(f32),
    /// Time is up: pause, and put the volume back.
    Stop,
}

impl Timer {
    pub fn start(s: Sleep, now: Instant) -> Self {
        match s {
            Sleep::Minutes(m) => Timer::At(now + Duration::from_secs(u64::from(m) * 60)),
            Sleep::EndOfSong => Timer::EndOfSong,
        }
    }

    /// For a timed sleep: fade during the last `FADE`, then stop. "End of song" waits for the end.
    pub fn step(&self, now: Instant) -> Step {
        match *self {
            Timer::EndOfSong => Step::Gain(1.0),
            Timer::At(at) if now >= at => Step::Stop,
            Timer::At(at) => {
                let left = at - now;
                Step::Gain(if left < FADE { left.as_secs_f32() / FADE.as_secs_f32() } else { 1.0 })
            }
        }
    }

    /// The menu's label for a running timer. `unit`: what plays, "song" or a book's "chapter".
    pub fn label(&self, now: Instant, unit: &str) -> String {
        match *self {
            Timer::EndOfSong => format!("Stopping when this {unit} ends"),
            Timer::At(at) => {
                let mins = at.saturating_duration_since(now).as_secs().div_ceil(60).max(1);
                format!("Stopping in {mins} min")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timed_sleep_fades_the_last_ten_seconds_then_stops() {
        let t0 = Instant::now();
        let t = Timer::start(Sleep::Minutes(1), t0);
        assert_eq!(t.step(t0), Step::Gain(1.0));
        assert_eq!(t.step(t0 + Duration::from_secs(49)), Step::Gain(1.0));
        let Step::Gain(g) = t.step(t0 + Duration::from_secs(55)) else { panic!("stopped early") };
        assert!((g - 0.5).abs() < 0.01, "{g}");
        assert_eq!(t.step(t0 + Duration::from_secs(60)), Step::Stop);
        assert_eq!(t.label(t0 + Duration::from_secs(1), "song"), "Stopping in 1 min");
        assert_eq!(Timer::start(Sleep::Minutes(30), t0).label(t0, "song"), "Stopping in 30 min");
    }

    #[test]
    fn end_of_song_never_fades_on_its_own() {
        let t0 = Instant::now();
        let t = Timer::start(Sleep::EndOfSong, t0);
        assert_eq!(t.step(t0 + Duration::from_secs(36_000)), Step::Gain(1.0));
    }
}
