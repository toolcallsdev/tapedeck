//! The play queue as a pure state machine, ported rule for rule from the web
//! player (`src/tapedeck/web/app.js`: playList, topUp, enqueue, moveInQueue,
//! playNext, removeFromQueue, load, leaveCurrent and the audio listeners).
//! It does no I/O: every method returns the [`Effect`]s the app must run.

use crate::types::{Event, Track};
use std::collections::HashSet;

/// A listen past this many seconds is a real listen, never a skip (Spotify's rule).
pub const SKIP_BEFORE_SECS: f64 = 30.0;
/// Reaching this share of a song counts as finishing it.
pub const FINISH_AT: f64 = 0.9;
/// With this many songs or fewer left after the current one, ask Autoplay for more.
pub const TOP_UP_WHEN_LEFT: usize = 2;
/// `prev` restarts the song instead when it has played longer than this.
pub const RESTART_AFTER_SECS: f64 = 4.0;

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Start (or cue, when `play` is false) the track at `index`.
    Load { index: usize, video_id: String, play: bool },
    /// Tell the server about a listen (`POST /api/events`).
    Report(Track, Event),
    /// Warm the server's stream cache for these songs (`POST /api/prefetch`).
    Prefetch(Vec<String>),
    /// Ask `GET /api/autoplay/{after}`; answer with [`Queue::autoplay_arrived`] using `generation`.
    FetchAutoplay { after: String, exclude: Vec<String>, generation: u64 },
    Pause,
    /// The queue is empty: stop and clear the player.
    Stop,
    Toast(String),
}

/// What happens when a song ends: `Off` moves on (then Autoplay), `All` wraps to the first song after the
/// last, `One` plays the same song again. Next and Prev always move, whatever the mode.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    /// The repeat button: Off, then All, then One, then Off again.
    pub fn cycle(self) -> Self {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }
    /// The word saved in the settings file.
    pub fn as_str(self) -> &'static str {
        match self {
            Repeat::Off => "off",
            Repeat::All => "all",
            Repeat::One => "one",
        }
    }
    /// What `as_str` wrote; anything else reads as Off.
    pub fn parse(s: &str) -> Self {
        match s.trim() {
            "all" => Repeat::All,
            "one" => Repeat::One,
            _ => Repeat::Off,
        }
    }
}

#[derive(Debug, Default)]
pub struct Queue {
    tracks: Vec<Track>,
    current: Option<usize>,
    /// Video ids Autoplay added (the UI marks them).
    auto: HashSet<String>,
    /// Bumped whenever a new list replaces the queue, so stale Autoplay answers are dropped.
    generation: u64,
    fetching: bool,
    play_when_fetched: bool,
    sent_play: bool,
    sent_finish: bool,
    /// The Queue page's "Autoplay, when the queue ends" switch, off.
    autoplay_off: bool,
    repeat: Repeat,
}

fn vid(t: &Track) -> Option<&str> {
    t.video_id.as_deref()
}

impl Queue {
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }
    pub fn current_index(&self) -> Option<usize> {
        self.current
    }
    pub fn current(&self) -> Option<&Track> {
        self.current.and_then(|i| self.tracks.get(i))
    }
    pub fn is_auto(&self, video_id: &str) -> bool {
        self.auto.contains(video_id)
    }
    /// Which list the Autoplay answers belong to (an answer for another one is dropped).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_fetching(&self) -> bool {
        self.fetching
    }
    pub fn autoplay(&self) -> bool {
        !self.autoplay_off
    }

    pub fn repeat(&self) -> Repeat {
        self.repeat
    }
    pub fn set_repeat(&mut self, r: Repeat) {
        self.repeat = r;
    }

    /// Turn Autoplay on or off. Turning it on with the queue nearly done asks for more now.
    pub fn set_autoplay(&mut self, on: bool) -> Vec<Effect> {
        self.autoplay_off = !on;
        let mut out = Vec::new();
        if on && let Some(i) = self.current && self.tracks.len() - 1 - i <= TOP_UP_WHEN_LEFT {
            self.top_up(false, &mut out);
        }
        out
    }

    /// Play the queued track at `k` (click a row in Up next or the Queue page).
    pub fn jump(&mut self, k: usize, position: f64) -> Vec<Effect> {
        let mut out = Vec::new();
        if k >= self.tracks.len() || Some(k) == self.current {
            return out;
        }
        self.leave_current(position, &mut out);
        self.load(k, true, &mut out);
        out
    }

    /// Empty "Next up": everything after the playing track goes.
    pub fn clear_upcoming(&mut self) {
        if let Some(i) = self.current {
            self.tracks.truncate(i + 1);
            self.auto.retain(|v| self.tracks.iter().any(|t| vid(t) == Some(v.as_str())));
        } else {
            self.tracks.clear();
            self.auto.clear();
        }
    }

    /// Leaving the current song early (before 30 s, before it finished) reports a skip.
    fn leave_current(&mut self, position: f64, out: &mut Vec<Effect>) {
        if let Some(t) = self.current().cloned()
            && self.sent_play
            && !self.sent_finish
            && position < SKIP_BEFORE_SECS
        {
            out.push(Effect::Report(t, Event::Skip));
        }
    }

    fn load(&mut self, index: usize, play: bool, out: &mut Vec<Effect>) {
        let Some(id) = self.tracks.get(index).and_then(vid).map(str::to_owned) else { return };
        self.current = Some(index);
        self.play_when_fetched = false;
        self.sent_play = false;
        self.sent_finish = false;
        out.push(Effect::Load { index, video_id: id, play });
        if play {
            let up_next: Vec<String> =
                self.tracks.iter().skip(index + 1).take(2).filter_map(vid).map(str::to_owned).collect();
            if !up_next.is_empty() {
                out.push(Effect::Prefetch(up_next));
            }
            if self.tracks.len() - 1 - index <= TOP_UP_WHEN_LEFT {
                self.top_up(false, out);
            }
        }
    }

    fn top_up(&mut self, then_play: bool, out: &mut Vec<Effect>) {
        // Looping the queue: nothing is added, and the end wraps to the first song.
        if self.repeat == Repeat::All {
            return;
        }
        if self.autoplay_off {
            if then_play {
                out.push(Effect::Pause);
            }
            return;
        }
        // A request already in flight plays its first new track when it lands,
        // so Next at the end never goes nowhere.
        if self.fetching {
            if then_play {
                self.play_when_fetched = true;
            }
            return;
        }
        let Some(after) = self.tracks.last().and_then(vid).map(str::to_owned) else {
            if then_play {
                out.push(Effect::Pause);
            }
            return;
        };
        self.fetching = true;
        self.play_when_fetched = then_play;
        let skip = self.tracks.len().saturating_sub(150);
        let exclude = self.tracks.iter().skip(skip).filter_map(vid).map(str::to_owned).collect();
        out.push(Effect::FetchAutoplay { after, exclude, generation: self.generation });
    }

    /// Replace the queue with `tracks` (songs only) and start at `start`.
    pub fn play_list(&mut self, tracks: &[Track], start: usize, position: f64) -> Vec<Effect> {
        let mut out = Vec::new();
        let songs: Vec<Track> = tracks.iter().filter(|t| t.video_id.is_some()).cloned().collect();
        if songs.is_empty() {
            return out;
        }
        let start_id = tracks.get(start).and_then(vid);
        let start = songs.iter().position(|t| vid(t) == start_id).unwrap_or(0);
        self.leave_current(position, &mut out);
        self.tracks = songs;
        self.auto.clear();
        self.generation += 1;
        self.fetching = false;
        self.play_when_fetched = false;
        self.load(start, true, &mut out);
        out
    }

    pub fn autoplay_arrived(&mut self, generation: u64, more: Vec<Track>) -> Vec<Effect> {
        let mut out = Vec::new();
        if generation != self.generation || self.current.is_none() {
            // A new list started (or the queue emptied) while this was in flight: these picks belong to the old one.
            self.fetching = false;
            self.play_when_fetched = false;
            if let Some(i) = self.current
                && self.tracks.len() - 1 - i <= TOP_UP_WHEN_LEFT
            {
                self.top_up(false, &mut out);
            }
            return out;
        }
        if self.repeat == Repeat::All {
            // Repeat All was switched on while this was in flight: the queue loops now, so the picks are dropped.
            self.fetching = false;
            let play = std::mem::take(&mut self.play_when_fetched);
            if play && self.current.is_some_and(|i| i + 1 >= self.tracks.len()) {
                self.load(0, true, &mut out);
            }
            return out;
        }
        let have: HashSet<String> = self.tracks.iter().filter_map(vid).map(str::to_owned).collect();
        let mut seen = HashSet::new();
        let fresh: Vec<Track> = more
            .into_iter()
            .filter(|t| vid(t).is_some_and(|v| !have.contains(v) && seen.insert(v.to_owned())))
            .collect();
        let i = self.current.unwrap_or(0);
        let at_end = i + 1 >= self.tracks.len();
        for t in &fresh {
            self.auto.insert(t.video_id.clone().unwrap_or_default());
        }
        let got = !fresh.is_empty();
        self.tracks.extend(fresh);
        let play = std::mem::take(&mut self.play_when_fetched);
        self.fetching = false;
        if play && at_end && got {
            self.load(i + 1, true, &mut out);
        } else if play && !got {
            out.push(Effect::Pause);
        }
        out
    }

    pub fn autoplay_failed(&mut self, generation: u64) -> Vec<Effect> {
        if generation != self.generation {
            return Vec::new();
        }
        self.fetching = false;
        if !std::mem::take(&mut self.play_when_fetched) {
            return Vec::new();
        }
        // Under Repeat All the end of the queue goes back to the first song, answer or no answer.
        if self.repeat == Repeat::All {
            let mut out = Vec::new();
            self.load(0, true, &mut out);
            return out;
        }
        vec![Effect::Pause]
    }

    /// The user paused: an Autoplay fetch still in flight still queues its picks, but does not start playing.
    pub fn on_pause(&mut self) {
        self.play_when_fetched = false;
    }

    /// Add to the queue (`next` = play it right after the current song). Never makes a second copy.
    pub fn enqueue(&mut self, t: &Track, next: bool, position: f64) -> Vec<Effect> {
        let Some(id) = vid(t) else { return Vec::new() };
        let Some(i) = self.current else { return self.play_list(std::slice::from_ref(t), 0, position) };
        if self.current().and_then(vid) == Some(id) {
            return vec![Effect::Toast(format!("Already playing: {}", t.title))];
        }
        let found = self.tracks.iter().enumerate().position(|(k, x)| k != i && vid(x) == Some(id));
        if let Some(from) = found {
            if next {
                return self.play_next(from);
            }
            return vec![Effect::Toast(format!("Already in the queue: {}", t.title))];
        }
        let at = if next { i + 1 } else { self.tracks.len() };
        self.tracks.insert(at, t.clone());
        vec![Effect::Toast(if next { format!("Playing next: {}", t.title) } else { format!("Added to queue: {}", t.title) })]
    }

    /// Move a queued track; `to` is its final index. The playing track keeps playing.
    pub fn move_item(&mut self, from: usize, to: usize) {
        let n = self.tracks.len();
        if from == to || from >= n || to >= n {
            return;
        }
        let t = self.tracks.remove(from);
        self.tracks.insert(to, t);
        if let Some(i) = self.current {
            self.current = Some(if i == from {
                to
            } else if from < i && to >= i {
                i - 1
            } else if from > i && to <= i {
                i + 1
            } else {
                i
            });
        }
    }

    pub fn play_next(&mut self, from: usize) -> Vec<Effect> {
        let Some(i) = self.current else { return Vec::new() };
        if from == i || from >= self.tracks.len() {
            return Vec::new();
        }
        let title = self.tracks[from].title.clone();
        self.move_item(from, if from < i { i } else { i + 1 });
        vec![Effect::Toast(format!("Playing next: {title}"))]
    }

    pub fn remove(&mut self, k: usize, playing: bool, position: f64) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(i) = self.current else {
            if k < self.tracks.len() {
                self.tracks.remove(k);
            }
            return out;
        };
        if k >= self.tracks.len() {
            return out;
        }
        if k != i {
            self.tracks.remove(k);
            if k < i {
                self.current = Some(i - 1);
            }
            return out;
        }
        self.leave_current(position, &mut out);
        self.tracks.remove(k);
        if k < self.tracks.len() {
            // The next track takes this slot; keep playing if it was playing.
            self.load(k, playing, &mut out);
        } else if self.tracks.is_empty() {
            self.current = None;
            out.push(Effect::Stop);
        } else if self.repeat == Repeat::All {
            // Looping: the first song follows the last.
            self.load(0, playing, &mut out);
        } else {
            // Nothing after it: cue the last track, and let Autoplay continue if we were playing.
            self.load(k - 1, false, &mut out);
            if playing {
                self.top_up(true, &mut out);
            }
        }
        out
    }

    pub fn next(&mut self, position: f64) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(i) = self.current else { return out };
        self.leave_current(position, &mut out);
        if i + 1 < self.tracks.len() {
            self.load(i + 1, true, &mut out);
        } else if self.repeat == Repeat::All {
            self.load(0, true, &mut out);
        } else {
            self.top_up(true, &mut out);
        }
        out
    }

    /// Returns `None` when the song should just restart from 0 (played > 4 s).
    pub fn prev(&mut self, position: f64) -> Option<Vec<Effect>> {
        self.play_when_fetched = false;
        if position > RESTART_AFTER_SECS {
            return None;
        }
        let mut out = Vec::new();
        let i = self.current?;
        self.leave_current(position, &mut out);
        let to = if i == 0 && self.repeat == Repeat::All { self.tracks.len() - 1 } else { i.saturating_sub(1) };
        self.load(to, true, &mut out);
        Some(out)
    }

    /// The player started producing audio for the current song.
    pub fn on_playing(&mut self) -> Vec<Effect> {
        match self.current().cloned() {
            Some(t) if !self.sent_play => {
                self.sent_play = true;
                vec![Effect::Report(t, Event::Play)]
            }
            _ => Vec::new(),
        }
    }

    pub fn on_progress(&mut self, position: f64, duration: f64) -> Vec<Effect> {
        match self.current().cloned() {
            Some(t) if duration > 0.0 && position / duration >= FINISH_AT && !self.sent_finish => {
                self.sent_finish = true;
                vec![Effect::Report(t, Event::Finish)]
            }
            _ => Vec::new(),
        }
    }

    pub fn on_ended(&mut self) -> Vec<Effect> {
        let mut out = Vec::new();
        if let Some(t) = self.current().cloned()
            && !self.sent_finish
        {
            self.sent_finish = true;
            out.push(Effect::Report(t, Event::Finish));
        }
        if self.repeat == Repeat::One && let Some(i) = self.current {
            // The same song again, as a new listen: no Autoplay, no prefetch.
            if let Some(id) = self.tracks.get(i).and_then(vid).map(str::to_owned) {
                self.sent_play = false;
                self.sent_finish = false;
                out.push(Effect::Load { index: i, video_id: id, play: true });
            }
            return out;
        }
        out.extend(self.next(f64::MAX));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> Track {
        Track { title: id.to_uppercase(), video_id: Some(id.into()), ..Default::default() }
    }
    fn ids(q: &Queue) -> Vec<&str> {
        q.tracks().iter().map(|t| t.video_id.as_deref().unwrap()).collect()
    }
    fn fetch_gen(fx: &[Effect]) -> Option<u64> {
        fx.iter().find_map(|e| match e {
            Effect::FetchAutoplay { generation, .. } => Some(*generation),
            _ => None,
        })
    }

    #[test]
    fn play_next_moves_instead_of_duplicating() {
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b"), song("c"), song("d"), song("e")], 0, 0.0);
        q.enqueue(&song("d"), true, 0.0);
        assert_eq!(ids(&q), ["a", "d", "b", "c", "e"]);
        assert_eq!(q.enqueue(&song("a"), false, 0.0), vec![Effect::Toast("Already playing: A".into())]);
        assert_eq!(ids(&q).len(), 5);
    }

    #[test]
    fn current_index_follows_the_playing_track_through_moves() {
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b"), song("c"), song("d")], 2, 0.0);
        q.move_item(0, 3); // a moves past c
        assert_eq!(q.current().unwrap().video_id.as_deref(), Some("c"));
        q.move_item(1, 0); // c itself moves
        assert_eq!(q.current_index(), Some(0));
        assert_eq!(q.current().unwrap().video_id.as_deref(), Some("c"));
    }

    #[test]
    fn skip_only_before_30_seconds_and_only_after_play() {
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b"), song("c"), song("d")], 0, 0.0);
        assert!(!q.next(5.0).iter().any(|e| matches!(e, Effect::Report(_, Event::Skip)))); // never started
        q.on_playing();
        assert!(q.next(12.0).iter().any(|e| matches!(e, Effect::Report(t, Event::Skip) if t.title == "B")));
        q.on_playing();
        assert!(!q.next(45.0).iter().any(|e| matches!(e, Effect::Report(_, Event::Skip))));
    }

    #[test]
    fn finish_reported_once_at_90_percent() {
        let mut q = Queue::default();
        q.play_list(&[song("a")], 0, 0.0);
        assert!(q.on_progress(80.0, 100.0).is_empty());
        assert_eq!(q.on_progress(91.0, 100.0).len(), 1);
        assert!(q.on_progress(95.0, 100.0).is_empty());
        assert!(!q.on_ended().iter().any(|e| matches!(e, Effect::Report(_, Event::Finish))));
    }

    #[test]
    fn stale_autoplay_answer_is_dropped_after_a_new_list() {
        let mut q = Queue::default();
        let fx = q.play_list(&[song("a")], 0, 0.0);
        let old = fetch_gen(&fx).expect("one song left: tops up");
        q.play_list(&[song("x"), song("y"), song("z"), song("w")], 0, 0.0);
        q.autoplay_arrived(old, vec![song("old1"), song("old2")]);
        assert_eq!(ids(&q), ["x", "y", "z", "w"]);
    }

    #[test]
    fn next_at_the_end_plays_autoplays_first_pick_when_it_lands() {
        let mut q = Queue::default();
        let g = fetch_gen(&q.play_list(&[song("a")], 0, 0.0)).unwrap();
        assert!(q.next(100.0).is_empty()); // request already in flight: wait for it
        let fx = q.autoplay_arrived(g, vec![song("a"), song("b"), song("b"), song("c")]);
        assert_eq!(ids(&q), ["a", "b", "c"]); // no duplicates, nothing already queued
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 1, play: true, .. })));
        assert!(q.is_auto("b") && !q.is_auto("a"));
    }

    #[test]
    fn removing_the_last_playing_track_cues_previous_and_continues() {
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b"), song("c"), song("d")], 3, 0.0);
        q.autoplay_failed(q.generation); // clear the in-flight top-up from load
        let fx = q.remove(3, true, 10.0);
        assert_eq!(q.current_index(), Some(2));
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 2, play: false, .. })));
        assert!(fetch_gen(&fx).is_some());
        let mut solo = Queue::default();
        solo.play_list(&[song("a")], 0, 0.0);
        assert_eq!(solo.remove(0, true, 0.0).last(), Some(&Effect::Stop));
    }

    #[test]
    fn prev_restarts_after_4_seconds() {
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b")], 1, 0.0);
        assert!(q.prev(10.0).is_none());
        assert!(q.prev(2.0).unwrap().iter().any(|e| matches!(e, Effect::Load { index: 0, .. })));
    }

    #[test]
    fn jump_plays_that_row_and_reports_a_skip() {
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b"), song("c"), song("d")], 0, 0.0);
        q.on_playing();
        let fx = q.jump(2, 5.0);
        assert!(fx.iter().any(|e| matches!(e, Effect::Report(t, Event::Skip) if t.title == "A")));
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 2, play: true, .. })));
        assert_eq!(q.current_index(), Some(2));
        assert!(q.jump(2, 0.0).is_empty()); // already playing
        assert!(q.jump(9, 0.0).is_empty());
    }

    #[test]
    fn autoplay_off_stops_at_the_end_and_on_asks_again() {
        let mut q = Queue::default();
        q.set_autoplay(false);
        let fx = q.play_list(&[song("a")], 0, 0.0);
        assert!(fetch_gen(&fx).is_none());
        assert_eq!(q.next(100.0), vec![Effect::Pause]);
        assert!(fetch_gen(&q.set_autoplay(true)).is_some());
        assert!(q.autoplay());
    }

    #[test]
    fn clear_upcoming_keeps_only_what_played() {
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b"), song("c")], 1, 0.0);
        q.clear_upcoming();
        assert_eq!(ids(&q), ["a", "b"]);
        assert_eq!(q.current_index(), Some(1));
    }

    #[test]
    fn repeat_cycles_off_all_one_and_survives_a_round_trip() {
        assert_eq!(Repeat::default(), Repeat::Off);
        assert_eq!(Repeat::Off.cycle(), Repeat::All);
        assert_eq!(Repeat::All.cycle(), Repeat::One);
        assert_eq!(Repeat::One.cycle(), Repeat::Off);
        for r in [Repeat::Off, Repeat::All, Repeat::One] {
            assert_eq!(Repeat::parse(r.as_str()), r);
        }
        assert_eq!(Repeat::parse("nonsense"), Repeat::Off);
    }

    #[test]
    fn repeat_one_plays_the_same_song_again_when_it_ends() {
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b"), song("c"), song("d")], 1, 0.0);
        q.set_repeat(Repeat::One);
        q.on_playing();
        let fx = q.on_ended();
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 1, play: true, .. })), "{fx:?}");
        assert_eq!(q.current_index(), Some(1));
        // It counts as a new listen, and the finished one was reported once.
        assert!(fx.iter().any(|e| matches!(e, Effect::Report(_, Event::Finish))));
        assert!(q.on_playing().iter().any(|e| matches!(e, Effect::Report(_, Event::Play))));
        // Next still moves on.
        assert!(q.next(100.0).iter().any(|e| matches!(e, Effect::Load { index: 2, .. })));
    }

    #[test]
    fn repeat_one_on_the_last_song_replays_it_and_asks_autoplay_for_nothing() {
        let mut q = Queue::default();
        q.play_list(&[song("a")], 0, 0.0);
        q.autoplay_failed(q.generation());
        q.set_repeat(Repeat::One);
        let fx = q.on_ended();
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 0, play: true, .. })), "{fx:?}");
        assert!(fetch_gen(&fx).is_none());
    }

    #[test]
    fn repeat_all_wraps_to_the_first_song_instead_of_autoplay() {
        let mut q = Queue::default();
        q.set_repeat(Repeat::All);
        let fx = q.play_list(&[song("a"), song("b"), song("c")], 2, 0.0);
        assert!(fetch_gen(&fx).is_none(), "no Autoplay top-up while looping");
        let fx = q.on_ended();
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 0, play: true, .. })), "{fx:?}");
        assert!(fetch_gen(&fx).is_none());
        assert_eq!(q.current_index(), Some(0));
        assert_eq!(ids(&q), ["a", "b", "c"]);
        // Mid-queue it still just moves on.
        assert!(q.on_ended().iter().any(|e| matches!(e, Effect::Load { index: 1, .. })));
        // The Next button wraps too.
        q.jump(2, 0.0);
        assert!(q.next(100.0).iter().any(|e| matches!(e, Effect::Load { index: 0, play: true, .. })));
    }

    #[test]
    fn repeat_all_prev_on_the_first_song_goes_to_the_last() {
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b"), song("c")], 0, 0.0);
        q.autoplay_failed(q.generation());
        assert!(q.prev(1.0).unwrap().iter().any(|e| matches!(e, Effect::Load { index: 0, .. })), "Off stays on the first");
        q.set_repeat(Repeat::All);
        assert!(q.prev(1.0).unwrap().iter().any(|e| matches!(e, Effect::Load { index: 2, play: true, .. })));
        assert_eq!(q.current_index(), Some(2));
    }

    #[test]
    fn autoplay_asked_before_repeat_all_was_switched_on_adds_nothing() {
        let mut q = Queue::default();
        let fx = q.play_list(&[song("a"), song("b")], 1, 0.0);
        let g = fetch_gen(&fx).expect("Off: the last song asks Autoplay");
        q.set_repeat(Repeat::All);
        let fx = q.autoplay_arrived(g, vec![song("x"), song("y")]);
        assert_eq!(ids(&q), ["a", "b"], "the late picks are dropped");
        assert!(fx.is_empty() && !q.is_fetching(), "{fx:?}");
        // Next was pressed at the end while the answer was in flight: under All it wraps instead of waiting.
        let mut q = Queue::default();
        let g = fetch_gen(&q.play_list(&[song("a"), song("b")], 1, 0.0)).unwrap();
        q.next(1.0);  // asks to play the first new song when the answer lands
        q.set_repeat(Repeat::All);
        let fx = q.autoplay_arrived(g, vec![song("x")]);
        assert_eq!(ids(&q), ["a", "b"]);
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 0, play: true, .. })), "{fx:?}");
        // A failed answer under All wraps too, rather than pausing.
        let mut q = Queue::default();
        let g = fetch_gen(&q.play_list(&[song("a"), song("b")], 1, 0.0)).unwrap();
        q.next(1.0);
        q.set_repeat(Repeat::All);
        let fx = q.autoplay_failed(g);
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 0, play: true, .. })), "{fx:?}");
    }

    #[test]
    fn removing_the_last_song_under_repeat_all_goes_to_the_first() {
        let mut q = Queue::default();
        q.set_repeat(Repeat::All);
        q.play_list(&[song("a"), song("b"), song("c")], 2, 0.0);
        let fx = q.remove(2, true, 0.0);
        assert_eq!(ids(&q), ["a", "b"]);
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 0, play: true, .. })), "{fx:?}");
        assert!(fetch_gen(&fx).is_none(), "All never asks Autoplay");
        assert_eq!(q.current_index(), Some(0));
    }

    #[test]
    fn repeat_off_is_the_old_behaviour() {
        let mut q = Queue::default();
        let fx = q.play_list(&[song("a"), song("b")], 1, 0.0);
        assert!(fetch_gen(&fx).is_some());
        q.autoplay_failed(q.generation());
        let fx = q.on_ended();
        assert!(fetch_gen(&fx).is_some(), "the end of the queue asks Autoplay: {fx:?}");
        assert_eq!(q.current_index(), Some(1));
    }

    #[test]
    fn prev_restart_and_load_cancel_pending_autoplay_play() {
        let mut q = Queue::default();
        let g = fetch_gen(&q.play_list(&[song("a"), song("b")], 1, 0.0)).unwrap();
        assert!(q.next(10.0).is_empty());
        assert!(q.prev(10.0).is_none()); // >4s restarts current song
        let fx = q.autoplay_arrived(g, vec![song("c")]);
        assert!(!fx.iter().any(|e| matches!(e, Effect::Load { .. })), "restart via prev must cancel pending autoplay play");
        assert_eq!(ids(&q), ["a", "b", "c"]);

        let mut q2 = Queue::default();
        let g2 = fetch_gen(&q2.play_list(&[song("a")], 0, 0.0)).unwrap();
        assert!(q2.next(0.0).is_empty());
        assert!(q2.prev(0.0).is_some()); // calls load(0, true)
        let fx2 = q2.autoplay_arrived(g2, vec![song("b")]);
        assert!(!fx2.iter().any(|e| matches!(e, Effect::Load { .. })), "load must cancel pending autoplay play");
        assert_eq!(ids(&q2), ["a", "b"]);
    }
}
