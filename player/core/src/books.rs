//! Audiobooks and podcasts from Audiobookshelf (docs/api.md, "Audiobooks and podcasts"): their types, and how a book
//! plays, as a pure state machine ported rule for rule from the web player (`createBooks` in
//! `src/tapedeck/web/books.js`). An episode of a podcast plays as a book does, so "book" here is either; `show` tells
//! them apart. It does no I/O: every method returns what the app must [`Do`].

use serde::Deserialize;

/// Where someone is in a book, as Audiobookshelf knows it.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Place {
    pub at: f64,
    #[serde(default)]
    pub finished: bool,
    #[serde(default)]
    pub updated: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Chapter {
    #[serde(default)]
    pub title: String,
    pub start: f64,
    pub end: f64,
}

/// One audio file of a book, and where in the whole book it begins.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct BookFile {
    pub start: f64,
    pub duration: f64,
}

/// The show an episode belongs to.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ShowName {
    pub id: String,
    pub title: String,
}

/// A book, or an episode of a podcast. `description`, `year`, `chapters` and `files` only come with one asked for by id.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Book {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub narrator: Option<String>,
    #[serde(default)]
    pub show: Option<ShowName>,
    #[serde(default)]
    pub published: Option<f64>,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub place: Option<Place>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
    #[serde(default)]
    pub files: Vec<BookFile>,
}

impl Book {
    /// They are in the middle of it.
    pub fn started(&self) -> bool {
        self.place.is_some_and(|p| !p.finished && p.at > 0.0)
    }
    /// The second Play goes on from.
    pub fn start(&self) -> f64 {
        self.place.filter(|_| self.started()).map_or(0.0, |p| p.at)
    }
    /// "5 min left", "Finished", or how long it is.
    pub fn facts(&self) -> String {
        match self.place {
            Some(p) if self.started() => format!("{} left", hours(self.duration - p.at)),
            Some(p) if p.finished => "Finished".to_owned(),
            _ => hours(self.duration),
        }
    }
    pub fn kind(&self) -> &'static str {
        if self.show.is_some() { "Podcast" } else { "Audiobook" }
    }
    /// What the server and the Backrooms call its kind.
    pub fn media(&self) -> &'static str {
        if self.show.is_some() { "podcast" } else { "book" }
    }
}

/// A podcast in a list; its page has the `description` and the `episodes` too, the newest first.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Show {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub episodes: Vec<Book>,
}

impl Show {
    /// What its Play button plays: the episode they are in the middle of, else the newest they have not begun.
    pub fn next(&self) -> Option<&Book> {
        let heard = |e: &&Book| e.place.map_or(0.0, |p| p.updated);
        let going = self.episodes.iter().filter(|e| e.started()).max_by(|a, b| heard(a).total_cmp(&heard(b)));
        going.or_else(|| self.episodes.iter().find(|e| e.place.is_none())).or(self.episodes.first())
    }
}

/// How this person's Audiobookshelf sign-in stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BookState {
    #[default]
    Off,
    On,
    /// It ended there: they must sign in again.
    Expired,
}

/// `GET /api/books`: everything there is, books in the middle of being heard first.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Shelves {
    pub state: BookState,
    #[serde(default)]
    pub books: Vec<Book>,
    #[serde(default)]
    pub podcasts: Vec<Show>,
    #[serde(default)]
    pub episodes: Vec<Book>,
}

impl Shelves {
    /// The three things they were in the middle of last.
    pub fn going(&self) -> Vec<&Book> {
        let mut v: Vec<&Book> = self.books.iter().chain(&self.episodes).filter(|b| b.started()).collect();
        v.sort_by(|a, b| b.place.map_or(0.0, |p| p.updated).total_cmp(&a.place.map_or(0.0, |p| p.updated)));
        v.truncate(3);
        v
    }
}

/// `GET /api/audiobookshelf`, for the row in Settings.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct BookAccount {
    pub state: BookState,
    #[serde(default)]
    pub username: Option<String>,
    /// The server has an Audiobookshelf address to sign in to.
    #[serde(default)]
    pub ready: bool,
    /// This person may choose that address.
    #[serde(default)]
    pub can_choose: bool,
    #[serde(default)]
    pub url: Option<String>,
}

/// "3:07", and "1:02:09" from an hour on.
pub fn clock_time(s: f64) -> String {
    let s = s.max(0.0) as u64;
    let (m, r) = (s / 60 % 60, s % 60);
    if s >= 3600 { format!("{}:{m:02}:{r:02}", s / 3600) } else { format!("{m}:{r:02}") }
}

/// "5 min", "2 hr", "3 hr 5 min"; never less than a minute.
pub fn hours(s: f64) -> String {
    let m = ((s / 60.0).round() as i64).max(1);
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} hr"),
        (h, m) => format!("{h} hr {m} min"),
    }
}

/// Seconds of listening between two reports of the place.
const EVERY: f64 = 15.0;
/// A sound that is this near to where it was sent has arrived there.
const LANDED: f64 = 3.0;
/// A sound that has gone on this long somewhere else will not arrive any more: the place is where it is.
const LOST: f64 = 10.0;

/// What the app must do.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Load file `file` of the book and start it (or cue it, when `play` is false) `at` seconds in.
    Load { file: usize, at: f64, play: bool },
    /// Go to this second of the file that is loaded.
    Seek(f64),
    Speed(f32),
    Pause,
    /// Tell the server where the listener is, after `listened` seconds of listening since the last time.
    Save { at: f64, listened: f64 },
}

/// What came of the end of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The book goes on with its next file.
    More,
    /// The chapter ended with the file, and that is where to stop.
    Stopped,
    /// The book is over, and cued at its start again.
    Over,
}

/// The player's side of a book. A book is one long recording kept in one file or many; everything here counts in seconds
/// of the whole book. `stop`, where a method takes it: the listener asked to stop at the end of this chapter.
#[derive(Debug, Default)]
pub struct BookPlayer {
    book: Option<Book>,
    at: f64,
    file: usize,
    rate: Option<f32>,
    /// Where in the file the sound was sent, until it is there.
    go_to: Option<f64>,
    /// The sound's own position while it is on its way, and how long it went on elsewhere.
    adrift: (f64, f64),
    /// None before the first one.
    chapter: Option<usize>,
    /// Listening not reported yet, and the place reported last.
    heard: f64,
    kept: f64,
    /// Nothing is told for now ([`BookPlayer::hold`]).
    held: bool,
    /// How often someone jumped.
    moves: u32,
}

/// The last of these starts that is not after `s`.
fn last_from(starts: impl Iterator<Item = f64>, s: f64) -> Option<usize> {
    starts.take_while(|&x| x <= s + 0.01).count().checked_sub(1)
}

impl BookPlayer {
    pub fn book(&self) -> Option<&Book> {
        self.book.as_ref()
    }
    pub fn on(&self) -> bool {
        self.book.is_some()
    }
    pub fn plays(&self, id: &str) -> bool {
        self.book.as_ref().is_some_and(|b| b.id == id)
    }
    /// Where the listener is, in seconds of the whole book.
    pub fn at(&self) -> f64 {
        self.at.min(self.length())
    }
    pub fn length(&self) -> f64 {
        self.book.as_ref().map_or(0.0, |b| b.duration)
    }
    pub fn chapter(&self) -> Option<(usize, &Chapter)> {
        let i = self.chapter?;
        Some((i, self.book.as_ref()?.chapters.get(i)?))
    }
    pub fn rate(&self) -> f32 {
        self.rate.unwrap_or(1.0)
    }

    pub fn speed(&mut self, rate: f32) -> Vec<Do> {
        self.rate = Some(rate);
        if self.on() { vec![Do::Speed(rate)] } else { Vec::new() }
    }

    pub fn open(&mut self, book: Book, at: f64, play: bool) -> Vec<Do> {
        self.book = Some(book);
        self.held = false;
        self.heard = 0.0;
        self.kept = at;
        let mut out = vec![Do::Speed(self.rate())];
        self.cue(at, play, &mut out);
        out
    }

    /// The sound broke off: load it again where the listener is.
    pub fn again(&mut self, play: bool) -> Vec<Do> {
        let mut out = Vec::new();
        self.cue(self.at, play, &mut out);
        out
    }

    /// While the server is asked for a newer place nothing is told, or the old one could overwrite it.
    pub fn hold(&mut self, on: bool) {
        self.held = on;
    }
    pub fn moves(&self) -> u32 {
        self.moves
    }

    /// Something else plays now: tell the place, and give a song its own speed.
    pub fn leave(&mut self) -> Vec<Do> {
        self.held = false;
        let mut out = self.flush();
        out.extend(self.drop_it());
        out
    }

    /// Let go of the book and tell nobody.
    pub fn drop_it(&mut self) -> Vec<Do> {
        self.held = false;
        self.go_to = None;
        if self.book.take().is_some() { vec![Do::Speed(1.0)] } else { Vec::new() }
    }

    fn chapter_at(&self, s: f64) -> Option<usize> {
        last_from(self.book.as_ref()?.chapters.iter().map(|c| c.start), s)
    }

    fn cue(&mut self, s: f64, play: bool, out: &mut Vec<Do>) {
        let Some(b) = &self.book else { return };
        self.file = last_from(b.files.iter().map(|f| f.start), s).unwrap_or(0);
        let at = (s - b.files.get(self.file).map_or(0.0, |f| f.start)).max(0.0);
        self.at = s;
        self.chapter = self.chapter_at(s);
        self.go_to = Some(at);
        self.adrift = (0.0, 0.0);
        out.push(Do::Load { file: self.file, at, play });
    }

    /// What there is to tell and was not told yet: the place, and the listening since the last time.
    pub fn untold(&self) -> Option<(f64, f64)> {
        let told = (self.at - self.kept).abs() < 0.5 && self.heard < 1.0;
        (self.on() && !self.held && !told).then_some((self.at, (self.heard * 10.0).round() / 10.0))
    }

    /// Tell the place now, also one the sound never came to.
    pub fn flush(&mut self) -> Vec<Do> {
        let Some((at, listened)) = self.untold() else { return Vec::new() };
        self.kept = at;
        self.heard = 0.0;
        vec![Do::Save { at, listened }]
    }

    /// The sound was paused.
    pub fn paused(&mut self) -> Vec<Do> {
        if self.go_to.is_none() { self.flush() } else { Vec::new() }
    }

    /// A position in this file as one of the whole book. Never past the file's own end: the next file, and a chapter that
    /// begins with it, start when it does ([`BookPlayer::ended`]).
    fn whole(&self, pos: f64) -> f64 {
        let files = self.book.as_ref().map_or(&[][..], |b| b.files.as_slice());
        let at = files.get(self.file).map_or(0.0, |f| f.start) + pos;
        files.get(self.file + 1).map_or(at, |next| at.min(next.start - 0.05))
    }

    /// The sound is at `pos` seconds of its file. The answer's second half: it was stopped at the end of a chapter.
    pub fn progress(&mut self, pos: f64, stop: bool) -> (Vec<Do>, bool) {
        if !self.on() {
            return (Vec::new(), false);
        }
        let mut out = Vec::new();
        if let Some(to) = self.go_to {
            let landed = (pos - to).abs() <= LANDED;
            if !landed {
                let step = pos - self.adrift.0;
                self.adrift = (pos, self.adrift.1 + if step > 0.0 && step < LANDED { step } else { 0.0 });
                if self.adrift.1 < LOST {
                    return (out, false);
                }
            }
            self.go_to = None;
            if !landed {
                self.at = self.whole(pos);
                self.chapter = self.chapter_at(self.at);
            }
            out = self.flush();
        }
        let rate = f64::from(self.rate());
        let mut at = self.whole(pos);
        // A decoder lands on the nearest packet, a moment before the second asked for: that is no step back.
        if at < self.at && self.at - at < 1.0 {
            at = self.at;
        }
        let step = at - self.at;
        let listened = step > 0.0 && step < 10.0 * rate; // a jump is not listened to
        if listened {
            self.heard += step / rate;
        }
        self.at = at;
        let now = self.chapter_at(at);
        let mut stopped = false;
        if now != self.chapter {
            let next = now == Some(self.chapter.map_or(0, |c| c + 1)) && listened;
            self.chapter = now;
            if next && stop {
                stopped = true;
                out.push(Do::Pause);
                out.extend(self.flush());
            }
        }
        if self.heard >= EVERY {
            out.extend(self.flush());
        }
        (out, stopped)
    }

    /// Go to second `s` of the book; `playing`: the sound is on; `broken`: it broke off, so nothing but a new load plays.
    pub fn seek(&mut self, s: f64, playing: bool, broken: bool) -> Vec<Do> {
        let Some(b) = &self.book else { return Vec::new() };
        let to = s.clamp(0.0, (b.duration - 1.0).max(0.0));
        let file = last_from(b.files.iter().map(|f| f.start), to).unwrap_or(0);
        let mut out = Vec::new();
        self.moves += 1;
        if file != self.file || broken {
            self.cue(to, playing, &mut out);
        } else {
            let at = to - b.files.get(file).map_or(0.0, |f| f.start);
            self.at = to;
            self.chapter = self.chapter_at(to);
            self.go_to = Some(at);
            self.adrift = (at, 0.0);
            out.push(Do::Seek(at));
        }
        out
    }

    /// The file ended.
    pub fn ended(&mut self, stop: bool) -> (Vec<Do>, End) {
        let mut out = Vec::new();
        let Some(b) = &self.book else { return (out, End::Over) };
        if let Some(next) = b.files.get(self.file + 1).map(|f| f.start) {
            let stop = stop && self.chapter_at(next) != self.chapter;
            self.cue(next, !stop, &mut out);
            if stop {
                out.extend(self.flush());
            }
            return (out, if stop { End::Stopped } else { End::More });
        }
        self.at = b.duration;
        self.held = false; // the end is told, or waits: the start it is cued at is no place to tell later
        out.extend(self.flush());
        self.cue(0.0, false, &mut out);
        self.kept = 0.0; // the end was told; its new start is not a place
        self.heard = 0.0;
        (out, End::Over)
    }
}

#[cfg(test)]
mod tests {
    //! The tests of tests/books.test.cjs, with a sound that does what the app's does.
    use super::*;

    fn book() -> Book {
        let file = |start, duration| BookFile { start, duration };
        let ch = |title: &str, start, end| Chapter { title: title.into(), start, end };
        Book {
            id: "b1".into(),
            duration: 250.0,
            files: vec![file(0.0, 60.0), file(60.0, 75.0), file(135.0, 115.0)],
            chapters: vec![ch("One", 0.0, 60.0), ch("Two", 60.0, 100.0), ch("Three", 100.0, 135.0), ch("Four", 135.0, 250.0)],
            ..Default::default()
        }
    }

    struct Rig {
        books: BookPlayer,
        book: Book,
        saved: Vec<(f64, f64)>,
        paused: bool,
        pos: f64,
        rate: f32,
        file: usize,
        stop: bool,
        end: Option<End>,
    }

    impl Rig {
        fn new(book: Book) -> Self {
            Self { books: BookPlayer::default(), book, saved: Vec::new(), paused: true, pos: 0.0, rate: 1.0, file: 9, stop: false, end: None }
        }
        fn run(&mut self, all: Vec<Do>) {
            for d in all {
                match d {
                    Do::Load { file, at, play } => (self.file, self.pos, self.paused) = (file, at, !play),
                    Do::Seek(to) => self.pos = to,
                    Do::Speed(r) => self.rate = r,
                    Do::Pause => self.paused = true,
                    Do::Save { at, listened } => self.saved.push(((at * 10.0).round() / 10.0, listened)),
                }
            }
        }
        fn tell(&mut self) {
            let (d, stopped) = self.books.progress(self.pos, self.stop);
            self.run(d);
            self.stop &= !stopped;
        }
        fn pause(&mut self) {
            self.paused = true;
            let d = self.books.paused();
            self.run(d);
        }
        fn seek(&mut self, s: f64) {
            let d = self.books.seek(s, !self.paused, false);
            self.run(d);
            self.tell();
        }
        fn speed(&mut self, r: f32) {
            let d = self.books.speed(r);
            self.run(d);
        }
        /// Play on for `s` seconds of the book, told four times a second, and the end of a file at its end.
        fn play_on(&mut self, s: f64) {
            for _ in 0..(s * 4.0) as usize {
                if self.paused {
                    return;
                }
                self.pos += 0.25;
                let end = self.book.files[self.file].duration;
                if self.pos >= end {
                    self.pos = end;
                    self.tell();
                    let (d, end) = self.books.ended(self.stop);
                    self.stop &= end != End::Stopped;
                    self.end = Some(end);
                    self.run(d);
                }
                self.tell();
            }
        }
        fn chapter(&self) -> &str {
            self.books.chapter().map_or("", |(_, c)| c.title.as_str())
        }
    }

    fn start_of(book: Book, at: f64) -> Rig {
        let mut r = Rig::new(book.clone());
        let d = r.books.open(book, at, true);
        r.run(d);
        r.tell();
        r
    }
    fn start(at: f64) -> Rig {
        start_of(book(), at)
    }

    #[test]
    fn it_starts_where_they_stopped_in_the_right_file() {
        let r = start(110.0);
        assert_eq!((r.file, r.pos, r.books.at(), r.chapter()), (1, 50.0, 110.0, "Three"));
        assert!(r.saved.is_empty());
    }

    #[test]
    fn until_the_sound_is_there_the_place_is_the_one_asked_for_and_nothing_is_told() {
        let mut r = Rig::new(book());
        let d = r.books.open(book(), 110.0, false);
        r.run(d);
        r.pos = 0.0; // still loading
        r.tell();
        r.pause();
        assert_eq!((r.books.at(), r.saved.len()), (110.0, 0));
        // A jump in the same file: the old place still sounds for a moment.
        let mut r = start(10.0);
        let d = r.books.seek(50.0, true, false);
        r.run(d);
        for old in [10.25, 10.5] {
            r.pos = old;
            r.tell();
        }
        assert_eq!((r.books.at(), r.saved.len()), (50.0, 0));
        r.pos = 49.98; // the nearest packet
        r.tell();
        assert_eq!((r.books.at(), &r.saved[..]), (50.0, &[(50.0, 0.0)][..]));
    }

    #[test]
    fn a_sound_that_never_arrives_is_believed_in_the_end() {
        let mut r = start(10.0);
        let d = r.books.seek(50.0, true, false);
        r.run(d);
        r.pos = 10.0;
        r.play_on(11.0);
        assert!((r.books.at() - 21.0).abs() < 1.0, "{}", r.books.at());
    }

    #[test]
    fn the_place_is_told_every_15_seconds_of_listening_and_when_it_is_paused() {
        let mut r = start(0.0);
        r.play_on(32.0);
        assert_eq!(r.saved, [(15.0, 15.0), (30.0, 15.0)]);
        r.pause();
        assert_eq!(r.saved.last(), Some(&(32.0, 2.0)));
    }

    #[test]
    fn at_double_speed_it_counts_the_time_that_went_by() {
        let mut r = start(0.0);
        r.speed(2.0);
        r.play_on(30.0);
        assert_eq!(r.saved, [(30.0, 15.0)]);
    }

    #[test]
    fn the_next_file_follows_by_itself_at_the_chosen_speed() {
        let mut r = start(55.0);
        r.speed(1.5);
        r.play_on(10.0);
        assert_eq!((r.file, r.books.at().round(), r.chapter(), r.paused, r.rate, r.end), (1, 65.0, "Two", false, 1.5, Some(End::More)));
    }

    #[test]
    fn a_jump_lands_in_the_right_file_and_is_not_counted_as_listening() {
        let mut r = start(10.0);
        r.seek(200.0);
        assert_eq!((r.file, r.pos, r.paused, r.chapter()), (2, 65.0, false, "Four"));
        assert_eq!(r.saved, [(200.0, 0.0)]);
        r.seek(-5.0);
        assert_eq!(r.books.at(), 0.0);
        r.seek(9999.0);
        assert_eq!(r.books.at(), 249.0, "never past the end");
    }

    #[test]
    fn a_jump_while_paused_stays_paused() {
        let mut r = start(10.0);
        r.pause();
        r.seek(200.0);
        assert_eq!((r.file, r.paused), (2, true));
    }

    #[test]
    fn stopping_at_the_end_of_a_chapter_works_inside_a_file_and_at_the_end_of_one() {
        let mut inside = start(95.0);
        inside.stop = true;
        inside.play_on(20.0);
        assert_eq!((inside.books.at().round(), inside.paused, inside.chapter(), inside.stop), (100.0, true, "Three", false));
        let mut edge = start(130.0);
        edge.stop = true;
        edge.play_on(20.0);
        assert_eq!((edge.books.at(), edge.paused, edge.file, edge.chapter(), edge.end), (135.0, true, 2, "Four", Some(End::Stopped)));
        assert_eq!(edge.saved.last().map(|s| s.0), Some(135.0));
    }

    #[test]
    fn a_jump_over_the_end_of_a_chapter_does_not_count_as_its_end() {
        let mut r = start(95.0);
        r.stop = true;
        r.seek(105.0);
        r.play_on(5.0);
        assert_eq!((r.paused, r.stop), (false, true));
    }

    #[test]
    fn the_end_of_the_book_is_told_and_it_is_ready_to_start_over_without_losing_that() {
        let mut r = start(245.0);
        r.play_on(20.0);
        assert_eq!((r.end, r.paused, r.file, r.books.at()), (Some(End::Over), true, 0, 0.0));
        assert_eq!(r.saved.last().map(|s| s.0), Some(250.0));
        let n = r.saved.len();
        let d = r.books.leave();
        r.run(d);
        assert_eq!(r.saved.len(), n, "not told as second 0");
    }

    #[test]
    fn leaving_for_a_song_tells_the_place_and_gives_the_song_its_own_speed() {
        let mut r = start(10.0);
        r.speed(2.0);
        r.play_on(4.0);
        let d = r.books.leave();
        r.run(d);
        assert_eq!((&r.saved[..], r.books.on(), r.rate), (&[(14.0, 2.0)][..], false, 1.0));
        r.play_on(10.0);
        assert_eq!(r.saved.len(), 1);
        assert_eq!(r.books.rate(), 2.0, "the next book has it again");
    }

    #[test]
    fn a_closing_app_knows_what_is_not_told_yet() {
        let mut r = start(0.0);
        assert_eq!(r.books.untold(), None);
        r.play_on(5.0);
        assert_eq!(r.books.untold(), Some((5.0, 5.0)));
        r.pause();
        assert_eq!(r.books.untold(), None);
    }

    #[test]
    fn a_sound_that_broke_goes_on_from_the_same_second() {
        let mut r = start(100.0);
        r.play_on(12.5);
        let d = r.books.again(true);
        assert_eq!(d, [Do::Load { file: 1, at: 52.5, play: true }]);
        r.run(d);
        assert_eq!(r.books.at(), 112.5);
    }

    #[test]
    fn after_the_sound_broke_off_a_jump_inside_the_same_file_loads_it_again() {
        let mut r = start(10.0);
        assert_eq!(r.books.seek(20.0, true, true), [Do::Load { file: 0, at: 20.0, play: true }]);
        // And one to a part that never comes is told all the same.
        let _ = r.books.seek(200.0, true, false);
        assert_eq!(r.books.flush(), [Do::Save { at: 200.0, listened: 0.0 }]);
    }

    #[test]
    fn while_the_newer_place_is_asked_for_the_old_one_is_not_told() {
        let mut r = start(10.0);
        r.books.hold(true);
        r.play_on(5.0);
        r.pause();
        assert!(r.saved.is_empty() && r.books.untold().is_none());
        r.books.hold(false);
        let d = r.books.flush();
        r.run(d);
        assert_eq!(r.saved, [(15.0, 5.0)]);
    }

    #[test]
    fn a_book_without_chapters_plays() {
        let mut r = start_of(Book { chapters: Vec::new(), ..book() }, 0.0);
        r.play_on(70.0);
        assert_eq!((r.books.chapter(), r.file, r.books.at().round()), (None, 1, 70.0));
    }

    #[test]
    fn times_and_facts_read_as_in_the_web_player() {
        assert_eq!((clock_time(67.9), clock_time(-1.0), clock_time(3729.0)), ("1:07".into(), "0:00".into(), "1:02:09".into()));
        assert_eq!((hours(10.0), hours(3600.0), hours(11_100.0)), ("1 min".into(), "1 hr".into(), "3 hr 5 min".into()));
        let at = |at, finished| Book { duration: 600.0, place: Some(Place { at, finished, updated: 1.0 }), ..Default::default() };
        assert_eq!((at(300.0, false).facts(), at(600.0, true).facts(), book().facts()), ("5 min left".into(), "Finished".into(), "4 min".into()));
        assert_eq!((at(300.0, false).start(), at(600.0, true).start()), (300.0, 0.0));
    }

    /// The answers of a real server (docs/api.md): an episode, one never started, and what a show goes on with.
    #[test]
    fn a_show_goes_on_with_what_they_are_in_the_middle_of() {
        let ep = |id: &str, place: &str| format!(r#"{{"id":"s.{id}","title":"{id}","author":"S","show":{{"id":"s","title":"S"}},"published":1796601600.0,"duration":75.02,"cover":null,"place":{place}}}"#);
        let show = |places: [&str; 3]| -> Show {
            let eps: Vec<String> = ["c", "b", "a"].iter().zip(places).map(|(id, p)| ep(id, p)).collect();
            serde_json::from_str(&format!(r#"{{"id":"s","title":"S","author":null,"cover":null,"description":null,"episodes":[{}]}}"#, eps.join(","))).unwrap()
        };
        let going = r#"{"at":5,"finished":false,"updated":2.5}"#;
        let done = r#"{"at":75,"finished":true,"updated":9}"#;
        assert_eq!(show(["null", going, "null"]).next().unwrap().id, "s.b");
        assert_eq!(show([done, "null", going]).next().unwrap().id, "s.a");
        assert_eq!(show([done, "null", "null"]).next().unwrap().id, "s.b");
        assert_eq!(show([done, done, done]).next().unwrap().id, "s.c");
        let all = Shelves { episodes: show([going, "null", "null"]).episodes, books: vec![Book { id: "x".into(), place: Some(Place { at: 1.0, finished: false, updated: 3.0 }), ..book() }], ..Default::default() };
        assert_eq!(all.going().iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), ["x", "s.c"]);
    }
}
