//! Where the sound comes out, and noticing when that place goes away: headphones put back in their case, switched off
//! or unplugged. The song then pauses instead of going on out loud on the speakers, as Apple Music and Spotify do.
//!
//! cpal can't tell: it reports a lost device on some systems and never says what else is connected. Each system has
//! one module (`sys`) that lists the connected outputs and wakes the output thread when they change. What a change
//! means is decided once, in `Tracker`.
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
#[path = "outputs/linux.rs"]
mod sys;
#[cfg(target_os = "macos")]
#[path = "outputs/macos.rs"]
mod sys;
#[cfg(target_os = "windows")]
#[path = "outputs/windows.rs"]
mod sys;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("outputs needs a module for this system: without one, headphones going away play on out loud");

pub(crate) use sys::{Watch, names, warm_device_latency};
#[cfg(target_os = "macos")]
pub(crate) use sys::headphones_uid;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use sys::any_uid;

/// One place sound can come out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Output {
    /// The same for as long as it stays connected.
    pub key: String,
    /// What people call it.
    pub name: String,
}

/// What a `Watch` saw at one look.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Look {
    /// The output our sound goes to.
    pub ours: Option<Output>,
    /// Every output connected now.
    pub here: Vec<Output>,
}

/// Headphones going away can move the system's default first and leave the list a moment later. A speaker we left this
/// recently still counts as the one in use.
const GRACE: Duration = Duration::from_secs(2);

/// Remembers where the sound comes out, and says when that place is gone.
#[derive(Default)]
pub(crate) struct Tracker {
    ours: Option<Output>,
    left: Option<(Output, Instant)>,
    /// The last one reported gone, until it is back: with no other output our stream stays on it.
    told: Option<String>,
}

impl Tracker {
    /// The output that was in use and is not connected any more, once.
    pub fn step(&mut self, look: Look, now: Instant) -> Option<Output> {
        let gone = |o: &Output| !look.here.iter().any(|h| h.key == o.key);
        if self.told.as_ref().is_some_and(|k| look.here.iter().any(|h| h.key == *k)) {
            self.told = None;
        }
        let left = self.left.take().filter(|(_, t)| now.duration_since(*t) < GRACE);
        let before = std::mem::replace(&mut self.ours, look.ours);
        let moved = before.filter(|b| self.ours.as_ref().is_none_or(|o| o.key != b.key) || gone(b));
        for (o, t) in moved.map(|b| (b, now)).into_iter().chain(left) {
            if gone(&o) {
                let news = self.told.as_ref() != Some(&o.key);
                self.told = Some(o.key.clone());
                return news.then_some(o);
            }
            if self.left.is_none() {
                self.left = Some((o, t));
            }
        }
        None
    }

    /// The person chose where to play: the speaker they leave may go away without a pause. Call it once the new one
    /// is open, before the next look.
    pub fn picked(&mut self) {
        *self = Self::default();
    }

    /// Whether to look again soon: a speaker was left moments ago.
    pub fn unsettled(&self, now: Instant) -> bool {
        self.left.as_ref().is_some_and(|(_, t)| now.duration_since(*t) < GRACE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(name: &str) -> Output {
        Output { key: format!("id-{name}"), name: name.into() }
    }
    fn look(ours: &str, here: &[&str]) -> Look {
        Look { ours: Some(out(ours)), here: here.iter().map(|n| out(n)).collect() }
    }
    fn name(o: Option<Output>) -> Option<String> {
        o.map(|o| o.name)
    }

    #[test]
    fn headphones_that_go_away_are_noticed_once() {
        let mut t = Tracker::default();
        let t0 = Instant::now();
        assert_eq!(t.step(look("AirPods", &["Speakers", "AirPods"]), t0), None);
        // Still open on them, but they are not connected any more.
        assert_eq!(name(t.step(look("AirPods", &["Speakers"]), t0)).as_deref(), Some("AirPods"));
        // The speakers took over; nothing else went.
        assert_eq!(t.step(look("Speakers", &["Speakers"]), t0), None);
        // Back again: not a loss.
        assert_eq!(t.step(look("Speakers", &["Speakers", "AirPods"]), t0), None);
    }

    #[test]
    fn the_default_moving_first_still_counts() {
        let mut t = Tracker::default();
        let t0 = Instant::now();
        t.step(look("AirPods", &["Speakers", "AirPods"]), t0);
        assert_eq!(t.step(look("Speakers", &["Speakers", "AirPods"]), t0), None);
        assert!(t.unsettled(t0));
        let soon = t0 + Duration::from_millis(400);
        assert_eq!(name(t.step(look("Speakers", &["Speakers"]), soon)).as_deref(), Some("AirPods"));
        assert_eq!(t.step(look("Speakers", &["Speakers"]), soon), None);
    }

    #[test]
    fn another_speaker_chosen_keeps_playing_even_when_the_old_one_goes_later() {
        let mut t = Tracker::default();
        let t0 = Instant::now();
        // In the system's sound menu; the AirPods go in their case a minute later.
        t.step(look("AirPods", &["Speakers", "AirPods"]), t0);
        t.step(look("Speakers", &["Speakers", "AirPods"]), t0);
        assert_eq!(t.step(look("Speakers", &["Speakers"]), t0 + Duration::from_secs(60)), None);
        // In Tapedeck's own menu: at once.
        let mut t = Tracker::default();
        t.step(look("AirPods", &["Speakers", "AirPods"]), t0);
        t.picked();
        assert_eq!(t.step(look("Speakers", &["Speakers"]), t0), None);
    }

    #[test]
    fn a_speaker_we_do_not_use_can_go() {
        let mut t = Tracker::default();
        let t0 = Instant::now();
        t.step(look("Speakers", &["Speakers", "HDMI"]), t0);
        assert_eq!(t.step(look("Speakers", &["Speakers"]), t0), None);
    }

    #[test]
    fn the_only_output_can_go_too() {
        let mut t = Tracker::default();
        let t0 = Instant::now();
        t.step(look("DAC", &["DAC"]), t0);
        // The stream can't move anywhere, so it stays "ours": said once, and a Play meanwhile is left alone.
        let unplugged = Look { ours: Some(out("DAC")), here: vec![] };
        assert_eq!(name(t.step(unplugged.clone(), t0)).as_deref(), Some("DAC"));
        assert_eq!(t.step(unplugged.clone(), t0), None);
        assert_eq!(t.step(unplugged.clone(), t0 + Duration::from_secs(9)), None);
        // Back, and unplugged again.
        assert_eq!(t.step(look("DAC", &["DAC"]), t0), None);
        assert_eq!(name(t.step(unplugged, t0)).as_deref(), Some("DAC"));
    }
}
