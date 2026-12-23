//! The play queue as a pure state machine, ported rule for rule from the web
//! player (`src/tapedeck/web/app.js`: playList, topUp, enqueue, moveInQueue,
//! playNext, removeFromQueue, load, leaveCurrent and the audio listeners).
//! It does no I/O: every method returns the [`Effect`]s the app must run.

use crate::books::{Book, Place};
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
    /// Open the book at `index` (see [`crate::books`]).
    LoadBook { index: usize, play: bool },
    /// Tell the server about a listen (`POST /api/events`).
    Report(Box<Track>, Event),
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
    /// Where the song was when Next found nothing after it: it plays on, and is left once Autoplay's pick starts.
    left_at: f64,
    sent_play: bool,
    sent_finish: bool,
    /// This listen got past `SKIP_BEFORE_SECS`: leaving it is no skip, also after it was started over.
    heard: bool,
    /// The Queue page's "Autoplay, when the queue ends" switch, off.
    autoplay_off: bool,
    repeat: Repeat,
    /// Shuffle: the seed of the next draw while on, and the order the songs had before (video ids).
    shuffle: Option<u64>,
    unshuffled: Vec<String>,
    /// A jam's queue is shown here: the server decides what plays next, so nothing is added or moved on locally.
    mirrored: bool,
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

    /// Show a jam's queue as this one: `tracks` with song `index` playing. The song is loaded only when it is another
    /// one than now (`same`: the caller knows it is the same turn). `auto` are the songs Autoplay added.
    pub fn mirror(&mut self, tracks: Vec<Track>, index: Option<usize>, auto: HashSet<String>, same: bool, paused: bool) -> Vec<Effect> {
        let mut out = Vec::new();
        self.mirrored = true;
        self.generation += 1;
        self.fetching = false;
        self.play_when_fetched = false;
        self.shuffle = None;
        self.unshuffled.clear();
        self.tracks = tracks;
        self.auto = auto;
        self.current = index.filter(|&i| i < self.tracks.len());
        match self.current {
            Some(i) if !same => self.load(i, !paused, &mut out),
            Some(_) => {}
            None => out.push(Effect::Stop),
        }
        out
    }

    /// The jam is over: the songs stay, and this queue runs itself again.
    pub fn unmirror(&mut self) {
        self.mirrored = false;
    }

    pub fn shuffled(&self) -> bool {
        self.shuffle.is_some()
    }

    /// Turn shuffle on (with a random `seed`) or off. The playing song stays; what comes after it is drawn in a
    /// random order, and off puts the songs still to come back in the order they had. A list played while shuffle
    /// is on starts shuffled.
    pub fn set_shuffle(&mut self, seed: Option<u64>) {
        let was = self.shuffle.is_some();
        self.shuffle = seed.map(|s| s | 1);
        match (was, seed.is_some()) {
            (false, true) => self.draw(),
            (true, false) => {
                let from = self.current.map_or(0, |i| i + 1);
                let place = |t: &Track| {
                    vid(t).filter(|v| !self.auto.contains(*v)).and_then(|v| self.unshuffled.iter().position(|u| u == v)).unwrap_or(usize::MAX)
                };
                let mut rest: Vec<(usize, Track)> = self.tracks.split_off(from).into_iter().map(|t| (place(&t), t)).collect();
                // Stable: songs added while shuffled keep their order after the list's own, and Autoplay's picks stay last.
                rest.sort_by_key(|(p, _)| *p);
                self.tracks.extend(rest.into_iter().map(|(_, t)| t));
                self.unshuffled.clear();
            }
            _ => {}
        }
    }

    /// Remember the order, then shuffle what is still to come (Autoplay's picks stay at the end, as they came).
    fn draw(&mut self) {
        let Some(mut seed) = self.shuffle else { return };
        self.unshuffled = self.tracks.iter().filter_map(vid).map(str::to_owned).collect();
        let from = self.current.map_or(0, |i| i + 1);
        let auto = self.tracks.iter().skip(from).position(|t| vid(t).is_some_and(|v| self.auto.contains(v))).map_or(self.tracks.len(), |k| from + k);
        for i in (from + 1..auto).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            self.tracks.swap(i, from + (seed % (i - from + 1) as u64) as usize);
        }
        self.shuffle = Some(seed | 1);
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
        if let Some(t) = self.current().filter(|t| t.book.is_none()).cloned()
            && self.sent_play
            && !self.sent_finish
            && !self.heard
            && position < SKIP_BEFORE_SECS
        {
            out.push(Effect::Report(Box::new(t), Event::Skip));
        }
    }

    fn load(&mut self, index: usize, play: bool, out: &mut Vec<Effect>) {
        // A book: nothing about it is reported, warmed up on the server or followed by Autoplay.
        if self.tracks.get(index).is_some_and(|t| t.book.is_some()) {
            self.current = Some(index);
            self.play_when_fetched = false;
            out.push(Effect::LoadBook { index, play });
            return;
        }
        let Some(id) = self.tracks.get(index).and_then(vid).map(str::to_owned) else { return };
        self.current = Some(index);
        self.play_when_fetched = false;
        self.left_at = f64::MAX;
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
        if self.mirrored {
            return;
        }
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
        // The place of the picked row, not the first row with its id: a playlist may hold a song twice.
        let playable = tracks.get(start).is_some_and(|t| t.video_id.is_some());
        let start = if playable { tracks[..start].iter().filter(|t| t.video_id.is_some()).count() } else { 0 };
        self.leave_current(position, &mut out);
        self.tracks = songs;
        self.auto.clear();
        self.generation += 1;
        self.fetching = false;
        self.play_when_fetched = false;
        let start = if self.shuffle.is_some() {
            // The picked song plays first and the whole list follows it, shuffled.
            self.unshuffled.clear();
            let order: Vec<String> = self.tracks.iter().filter_map(vid).map(str::to_owned).collect();
            let first = self.tracks.remove(start);
            self.tracks.insert(0, first);
            self.current = Some(0);
            self.draw();
            self.unshuffled = order;
            0
        } else {
            start
        };
        self.load(start, true, &mut out);
        out
    }

    /// Play a book in place of the queue. What is queued from here on plays after it.
    pub fn play_book(&mut self, b: Book, position: f64) -> Vec<Effect> {
        let mut out = Vec::new();
        self.leave_current(position, &mut out);
        self.tracks = vec![Track::of_book(b)];
        self.auto.clear();
        self.unshuffled.clear();
        self.generation += 1;
        self.fetching = false;
        self.load(0, true, &mut out);
        out
    }

    /// The book that played is over: it leaves the queue and what was queued after it plays, else it waits at its start.
    pub fn book_over(&mut self) -> Vec<Effect> {
        let mut out = Vec::new();
        if let Some(i) = self.current.filter(|i| i + 1 < self.tracks.len()) {
            self.tracks.remove(i); // done: Repeat all and Previous do not start it over
            self.load(i, true, &mut out);
        }
        out
    }

    /// Where the listener is now in a queued book, for when it is opened again.
    pub fn keep_place(&mut self, id: &str, place: Place) {
        for b in self.tracks.iter_mut().filter_map(|t| t.book.as_mut()).filter(|b| b.id == id) {
            b.place = Some(place);
        }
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
                self.leave_current(self.left_at, &mut out);
                self.load(0, true, &mut out);
            }
            return out;
        }
        if self.autoplay_off {
            // Autoplay was switched off while this was in flight: the picks are dropped, and the music stops after the queue.
            self.fetching = false;
            self.play_when_fetched = false;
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
            self.leave_current(self.left_at, &mut out);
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
            self.leave_current(self.left_at, &mut out);
            self.load(0, true, &mut out);
            return out;
        }
        // Switched off while Next waited: nothing follows, and this song plays on.
        if self.autoplay_off { Vec::new() } else { vec![Effect::Pause] }
    }

    /// The user paused: an Autoplay fetch still in flight still queues its picks, but does not start playing.
    pub fn on_pause(&mut self) {
        self.play_when_fetched = false;
    }

    /// Add to the queue (`next` = play it right after the current song). Never makes a second copy.
    pub fn enqueue(&mut self, t: &Track, next: bool, position: f64) -> Vec<Effect> {
        let Some(id) = vid(t) else { return Vec::new() };
        let Some(mut i) = self.current else { return self.play_list(std::slice::from_ref(t), 0, position) };
        if self.current().and_then(vid) == Some(id) {
            return vec![Effect::Toast(format!("Already playing: {}", t.title))];
        }
        // Only a song still to come is in the queue already: one before the playing song never comes by itself.
        let found = (i + 1..self.tracks.len()).chain(0..i).find(|&k| vid(&self.tracks[k]) == Some(id));
        if found.is_some_and(|k| k > i) && !next {
            return vec![Effect::Toast(format!("Already in the queue: {}", t.title))];
        }
        // Chosen by hand, so it is the listener's from now on, also when Autoplay had picked it.
        self.auto.remove(id);
        if let Some(from) = found {
            if next {
                return self.play_next(from);
            }
            // Taken out from before the playing song and added like a new one, also for when shuffle goes off.
            self.tracks.remove(from);
            i -= 1;
            self.current = Some(i);
            self.unshuffled.retain(|v| v != id);
        }
        // Behind the listener's own songs and before Autoplay's picks, which are for when the queue ends.
        let own = self.tracks.iter().rposition(|t| vid(t).is_none_or(|v| !self.auto.contains(v))).map_or(0, |k| k + 1);
        let at = if next { i + 1 } else { own.max(i + 1) };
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

    /// Put a song that was removed back at its place `k`, or right after the current song when that is past it.
    pub fn put_back(&mut self, t: Track, k: usize) {
        if let Some(i) = self.current {
            self.tracks.insert(k.clamp(i + 1, self.tracks.len()), t);
        }
    }

    pub fn next(&mut self, position: f64) -> Vec<Effect> {
        // Autoplay is off and nothing follows: this song plays on.
        if self.autoplay_off && self.is_last() { Vec::new() } else { self.move_on(position) }
    }

    fn move_on(&mut self, position: f64) -> Vec<Effect> {
        let mut out = Vec::new();
        let Some(i) = self.current else { return out };
        if i + 1 < self.tracks.len() {
            self.leave_current(position, &mut out);
            self.load(i + 1, true, &mut out);
        } else if self.repeat == Repeat::All {
            self.leave_current(position, &mut out);
            self.load(0, true, &mut out);
        } else {
            self.left_at = position;
            self.top_up(true, &mut out);
        }
        out
    }

    /// Nothing follows the current song now: no song is queued after it, and no pick of Autoplay's is on its way. With Autoplay on,
    /// its end still asks for one.
    pub fn is_last(&self) -> bool {
        self.current.is_some_and(|i| i + 1 >= self.tracks.len()) && self.repeat != Repeat::All && (self.autoplay_off || !self.fetching)
    }

    /// Play the current song again from its start, as a new listen.
    pub fn replay(&mut self) -> Vec<Effect> {
        let mut out = Vec::new();
        if let Some(i) = self.current {
            self.load(i, true, &mut out);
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
        match self.current().filter(|t| t.book.is_none()).cloned() {
            Some(t) if !self.sent_play => {
                self.sent_play = true;
                self.heard = false;
                vec![Effect::Report(Box::new(t), Event::Play)]
            }
            _ => Vec::new(),
        }
    }

    pub fn on_progress(&mut self, position: f64, duration: f64) -> Vec<Effect> {
        self.heard |= position >= SKIP_BEFORE_SECS;
        match self.current().filter(|t| t.book.is_none()).cloned() {
            Some(t) if duration > 0.0 && position / duration >= FINISH_AT && !self.sent_finish => {
                self.sent_finish = true;
                vec![Effect::Report(Box::new(t), Event::Finish)]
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
            out.push(Effect::Report(Box::new(t), Event::Finish));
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
        out.extend(self.move_on(f64::MAX));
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

    /// Autoplay's picks are for when the queue ends: what the listener adds plays before them, in the order it was added.
    #[test]
    fn added_songs_play_before_autoplays_picks() {
        let mut q = Queue::default();
        let g = fetch_gen(&q.play_list(&[song("a"), song("b")], 0, 0.0)).unwrap();
        q.autoplay_arrived(g, vec![song("p1"), song("p2"), song("p3")]);
        assert_eq!(q.enqueue(&song("x"), false, 0.0), vec![Effect::Toast("Added to queue: X".into())]);
        q.enqueue(&song("y"), false, 0.0);
        assert_eq!(ids(&q), ["a", "b", "x", "y", "p1", "p2", "p3"]);
        // A pick chosen by hand is the listener's from then on: with Play next, or taken out and added again.
        q.enqueue(&song("p3"), true, 0.0);
        q.remove(6, true, 0.0);
        q.enqueue(&song("p2"), false, 0.0);
        q.enqueue(&song("z"), false, 0.0);
        assert_eq!(ids(&q), ["a", "p3", "b", "x", "y", "p2", "z", "p1"]);
        assert!(!q.is_auto("p3") && !q.is_auto("p2") && q.is_auto("p1"));
        // Shuffle off puts the list back in its order, the added songs after it, and the picks last.
        q.set_shuffle(Some(42));
        q.enqueue(&song("w"), false, 0.0);
        q.set_shuffle(None);
        assert_eq!(ids(&q), ["a", "p3", "b", "x", "y", "p2", "z", "w", "p1"]);
        // While a pick plays, an added song comes right after it.
        let mut q = Queue::default();
        let g = fetch_gen(&q.play_list(&[song("a")], 0, 0.0)).unwrap();
        q.autoplay_arrived(g, vec![song("p1"), song("p2"), song("p3")]);
        q.jump(1, 100.0);
        q.enqueue(&song("x"), false, 0.0);
        assert_eq!(ids(&q), ["a", "p1", "x", "p2", "p3"]);
    }

    /// Only a song still to come is "already in the queue". One before the playing song was heard, or the list was started
    /// below it: it never comes by itself, so it is added like a new one.
    #[test]
    fn a_song_before_the_playing_one_can_be_added_again() {
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b"), song("c"), song("d"), song("e")], 2, 0.0);
        assert_eq!(q.enqueue(&song("a"), false, 0.0), vec![Effect::Toast("Added to queue: A".into())]);
        assert_eq!(ids(&q), ["b", "c", "d", "e", "a"], "still one copy");
        assert_eq!(q.current().unwrap().title, "C", "the playing song plays on");
        assert_eq!(q.enqueue(&song("a"), false, 0.0), vec![Effect::Toast("Already in the queue: A".into())]);
        assert_eq!(q.enqueue(&song("d"), false, 0.0), vec![Effect::Toast("Already in the queue: D".into())]);
        // A list may hold a song twice: the copy still to come is the one that counts.
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b"), song("a"), song("c")], 1, 0.0);
        assert_eq!(q.enqueue(&song("a"), false, 0.0), vec![Effect::Toast("Already in the queue: A".into())]);
        q.enqueue(&song("a"), true, 0.0);
        assert_eq!(ids(&q), ["a", "b", "a", "c"], "not twice in a row");
        // Autoplay's pick, heard and added again: the listener's own now, before the other picks.
        let mut q = Queue::default();
        let g = fetch_gen(&q.play_list(&[song("a")], 0, 0.0)).unwrap();
        q.autoplay_arrived(g, vec![song("p1"), song("p2"), song("p3")]);
        q.jump(2, 100.0);
        q.enqueue(&song("p1"), false, 0.0);
        assert_eq!(ids(&q), ["a", "p2", "p1", "p3"]);
        // Shuffle off leaves it where it was added, not at its old place in the list.
        let mut q = Queue::default();
        q.set_shuffle(Some(42));
        q.play_list(&[song("a"), song("b"), song("c"), song("d"), song("e")], 0, 0.0);
        q.jump(1, 100.0);
        q.enqueue(&song("a"), false, 0.0);
        q.set_shuffle(None);
        assert_eq!(ids(&q)[4], "a", "{:?}", ids(&q));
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

    /// Heard for two minutes and started over (Previous, or the seek bar): it was a real listen, wherever it is when it is left.
    #[test]
    fn a_song_started_over_after_30_seconds_is_no_skip() {
        let skips = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::Report(_, Event::Skip))).count();
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b"), song("c")], 1, 0.0);
        q.on_playing();
        q.on_progress(125.0, 240.0);
        assert!(q.prev(125.0).is_none(), "the first press starts it over");
        q.on_progress(0.4, 240.0);
        let fx = q.prev(0.4).unwrap();
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 0, .. })));
        assert_eq!(skips(&fx), 0);
        // The next song is a listen of its own.
        q.on_playing();
        q.on_progress(12.0, 240.0);
        assert_eq!(skips(&q.next(12.0)), 1);
    }

    /// Next on the last song waits for Autoplay and people press it again: the song is left once, when the pick starts.
    #[test]
    fn next_on_the_last_song_is_one_skip_and_only_when_it_is_left() {
        let skips = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::Report(_, Event::Skip))).count();
        let mut q = Queue::default();
        let g = fetch_gen(&q.play_list(&[song("a")], 0, 0.0)).unwrap();
        q.on_playing();
        let mut fx = q.next(5.0);
        fx.extend(q.next(6.0));
        fx.extend(q.next(7.0));
        fx.extend(q.autoplay_arrived(g, vec![song("b")]));
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 1, play: true, .. })), "{fx:?}");
        assert_eq!(skips(&fx), 1, "{fx:?}");
        // No pick came: this song was not left, and can still be heard to its end.
        q.on_playing();
        let mut fx = q.next(5.0);
        fx.extend(q.autoplay_failed(g));
        assert_eq!(fx, [Effect::Pause]);
        // Autoplay is off and nothing follows: the song plays on, also when it was switched off while Next waited for it.
        assert_eq!(fetch_gen(&q.next(5.0)), Some(g));
        q.set_autoplay(false);
        assert!(q.autoplay_failed(g).is_empty(), "the song was paused in the middle");
        assert!(q.next(6.0).is_empty());
        // Repeat All, switched on while Next waits, goes on to the first song: this one is left then.
        for failed in [false, true] {
            let mut q = Queue::default();
            let g = fetch_gen(&q.play_list(&[song("a"), song("b")], 1, 0.0)).unwrap();
            q.on_playing();
            let mut fx = q.next(5.0);
            q.set_repeat(Repeat::All);
            fx.extend(if failed { q.autoplay_failed(g) } else { q.autoplay_arrived(g, vec![song("c")]) });
            assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 0, play: true, .. })), "{fx:?}");
            assert_eq!(skips(&fx), 1, "{fx:?}");
        }
        // The last song was removed and the one before it started meanwhile: Autoplay's pick ends that one, not the listener.
        let mut q = Queue::default();
        let g = fetch_gen(&q.play_list(&[song("a"), song("b")], 1, 0.0)).unwrap();
        q.remove(1, true, 0.0);
        q.on_playing();
        let fx = q.autoplay_arrived(g, vec![song("c")]);
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { index: 1, play: true, .. })), "{fx:?}");
        assert_eq!(skips(&fx), 0, "{fx:?}");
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

    /// A playlist may hold a song twice (an imported one keeps doubles): the music goes on from the copy that was picked.
    /// Rows that can't be played are left out of the queue and don't move the start.
    #[test]
    fn a_list_goes_on_from_the_copy_that_was_picked() {
        let gone = || Track { title: "gone".into(), ..Default::default() };
        let list = [gone(), song("a"), song("b"), gone(), song("a"), song("d")];
        let mut q = Queue::default();
        let fx = q.play_list(&list, 4, 0.0);
        assert!(matches!(&fx[0], Effect::Load { index: 2, video_id, play: true } if video_id == "a"), "{fx:?}");
        let fx = q.next(100.0);
        assert!(fx.iter().any(|e| matches!(e, Effect::Load { video_id, .. } if video_id == "d")), "{fx:?}");
        for (picked, index) in [(1, 0), (2, 1), (3, 0), (99, 0)] {
            q.play_list(&list, picked, 0.0);
            assert_eq!(q.current_index(), Some(index), "row {picked}");
        }
    }

    #[test]
    fn autoplay_off_stops_at_the_end_and_on_asks_again() {
        let mut q = Queue::default();
        q.set_autoplay(false);
        let fx = q.play_list(&[song("a")], 0, 0.0);
        assert!(fetch_gen(&fx).is_none());
        assert_eq!(q.on_ended().last(), Some(&Effect::Pause));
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
    fn the_last_song_is_last_only_when_nothing_can_follow() {
        let mut q = Queue::default();
        assert!(!q.is_last() && q.replay().is_empty(), "nothing is queued");
        let g = fetch_gen(&q.play_list(&[song("a"), song("b")], 1, 0.0)).unwrap();
        assert!(!q.is_last(), "Autoplay may still bring a song");
        q.set_autoplay(false);
        assert!(q.is_last(), "switched off, it brings none");
        q.set_autoplay(true);
        q.autoplay_failed(g);
        assert!(q.is_last());
        q.set_repeat(Repeat::All);
        assert!(!q.is_last(), "the first song follows");
        q.set_repeat(Repeat::Off);
        q.on_playing();
        q.on_progress(95.0, 100.0);
        assert!(q.replay().iter().any(|e| matches!(e, Effect::Load { index: 1, play: true, .. })));
        assert!(q.on_playing().iter().any(|e| matches!(e, Effect::Report(_, Event::Play))), "a new listen");
        q.jump(0, 0.0);
        q.autoplay_failed(g);
        assert!(!q.is_last(), "b follows");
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
    fn autoplay_asked_before_it_was_switched_off_adds_nothing() {
        let mut q = Queue::default();
        let g = fetch_gen(&q.play_list(&[song("a"), song("b")], 1, 0.0)).expect("the last song asks Autoplay");
        q.set_autoplay(false);
        let fx = q.autoplay_arrived(g, vec![song("x"), song("y")]);
        assert_eq!(ids(&q), ["a", "b"], "the late picks are dropped");
        assert!(fx.is_empty() && !q.is_fetching(), "{fx:?}");
        assert_eq!(q.on_ended().last(), Some(&Effect::Pause), "the music stops after the queue");
        // Next was pressed at the end while the answer was in flight: its pick does not start.
        let mut q = Queue::default();
        let g = fetch_gen(&q.play_list(&[song("a"), song("b")], 1, 0.0)).unwrap();
        q.next(1.0);
        q.set_autoplay(false);
        let fx = q.autoplay_arrived(g, vec![song("x")]);
        assert_eq!(ids(&q), ["a", "b"]);
        assert!(fx.is_empty(), "{fx:?}");
        assert!(fetch_gen(&q.set_autoplay(true)).is_some(), "on again asks again");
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

    #[test]
    fn a_mirrored_queue_only_plays_what_it_is_told() {
        let list = |ids: &[&str]| ids.iter().map(|v| Track { title: (*v).into(), video_id: Some((*v).into()), ..Default::default() }).collect::<Vec<_>>();
        let mut q = Queue::default();
        q.play_list(&list(&["a", "b"]), 0, 0.0);
        // Starting a jam from your own queue: the same song goes on, nothing is loaded.
        assert!(q.mirror(list(&["a", "b"]), Some(0), HashSet::new(), true, false).is_empty());
        // The next turn loads its song, and never asks Autoplay for more (the server does that).
        let fx = q.mirror(list(&["a", "b"]), Some(1), HashSet::new(), false, false);
        assert!(matches!(&fx[0], Effect::Load { video_id, play: true, .. } if video_id == "b"));
        assert!(!fx.iter().any(|e| matches!(e, Effect::FetchAutoplay { .. })), "{fx:?}");
        assert!(matches!(q.mirror(Vec::new(), None, HashSet::new(), false, false)[..], [Effect::Stop]));
        // Over: the queue is the listener's again.
        q.mirror(list(&["a", "b"]), Some(1), HashSet::new(), false, true);
        q.unmirror();
        assert!(q.set_autoplay(true).iter().any(|e| matches!(e, Effect::FetchAutoplay { .. })));
    }

    #[test]
    fn shuffle_keeps_the_playing_song_and_off_restores_the_order() {
        let ids = |q: &Queue| q.tracks().iter().map(|t| t.video_id.clone().unwrap()).collect::<Vec<_>>();
        let list: Vec<Track> =
            (0..12).map(|i| Track { title: format!("s{i}"), video_id: Some(format!("s{i}")), ..Default::default() }).collect();
        let sorted: Vec<String> = (0..12).map(|i| format!("s{i}")).collect();
        let mut q = Queue::default();
        q.play_list(&list, 3, 0.0);
        q.set_shuffle(Some(42));
        assert!(q.shuffled());
        assert_eq!(ids(&q)[..4], sorted[..4], "what played and what plays stay");
        assert_ne!(ids(&q)[4..], sorted[4..]);
        let mut same = ids(&q);
        same.sort_by_key(|s| s[1..].parse::<u32>().unwrap());
        assert_eq!(same, sorted, "no song lost or doubled");
        q.set_shuffle(None);
        assert_eq!(ids(&q), sorted);
        // A list started while shuffle is on: the picked song first, every other song after it.
        q.set_shuffle(Some(7));
        q.play_list(&list, 5, 0.0);
        assert_eq!((q.current_index(), ids(&q)[0].as_str(), q.tracks().len()), (Some(0), "s5", 12));
        q.set_shuffle(None);
        assert_eq!(ids(&q)[1..5], ["s0", "s1", "s2", "s3"], "back in the list's order after the song that plays");
    }

    /// A book plays from the same queue, and nothing about it leaves this app but its place.
    #[test]
    fn a_book_is_never_reported_warmed_up_or_followed_by_autoplay() {
        let book = Book { id: "b1".into(), title: "B".into(), duration: 600.0, ..Default::default() };
        let mut q = Queue::default();
        q.play_list(&[song("a"), song("b")], 0, 0.0);
        q.on_playing();
        let fx = q.play_book(book, 5.0);
        // The song that was cut off was skipped, as when another song starts.
        assert!(matches!(&fx[..], [Effect::Report(t, Event::Skip), Effect::LoadBook { index: 0, play: true }] if t.title == "A"), "{fx:?}");
        assert_eq!(q.current().and_then(Track::play_id), Some("b1"));
        assert!(q.on_playing().is_empty() && q.on_progress(599.0, 600.0).is_empty());
        assert!(q.set_autoplay(true).is_empty(), "no Autoplay after a book");
        assert!(q.book_over().is_empty(), "it waits at its start");
        // What is queued while it plays comes after it, and then Autoplay goes on from that song.
        q.enqueue(&song("c"), false, 0.0);
        q.keep_place("b1", Place { at: 90.0, finished: false, updated: 1.0 });
        let fx = q.next(90.0);
        assert!(fx.iter().any(|e| matches!(e, Effect::FetchAutoplay { after, exclude, .. } if after == "c" && exclude == &["c"])));
        // Back to it: from where they were.
        assert!(matches!(q.prev(0.0).unwrap()[..], [Effect::LoadBook { index: 0, play: true }]));
        assert_eq!(q.current().unwrap().book.as_ref().unwrap().start(), 90.0);
        // Over, it leaves the queue: Repeat all and Previous do not start it again.
        let fx = q.book_over();
        assert!(matches!(&fx[0], Effect::Load { video_id, .. } if video_id == "c"));
        assert_eq!((ids(&q), q.current_index()), (vec!["c"], Some(0)));
    }
}
