//! Now Playing: the song in the system's media panel, and headphone buttons, media keys and the panel's own buttons
//! sent back to the app.
//!
//! One module per system does the talking (`Controls`): `macos` (MediaPlayer), `windows` (System Media Transport
//! Controls) and `linux` (MPRIS). What to publish and when, and what a command does, is decided here for all of them,
//! so they can't drift apart. A system without its module does not compile.
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use tapedeck_core::Track;
use tapedeck_ui::Message;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod sys;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod sys;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod sys;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("nowplaying needs a module for this system: without one, headphone buttons do nothing");

/// A command from the system: headphones, media keys, the media panel.
#[derive(Debug, Clone, PartialEq)]
pub enum Remote {
    Play,
    Pause,
    /// Play or pause, whichever is not now. What an AirPods stem press and most headphone buttons send.
    /// (Windows decides itself and sends Play or Pause.)
    #[cfg_attr(windows, allow(dead_code))]
    Toggle,
    Stop,
    Next,
    Prev,
    /// To this many seconds from the song's start.
    Seek(f64),
}

/// What the app does for a command, in order. A pause from here is `Pause`, never `TogglePlay`: in a jam that one pauses
/// everybody. Headphones send Play and Pause as they believe things are, so a Play
/// while playing (or a Pause while paused) changes nothing.
pub fn act(r: &Remote, now: &Now<'_>) -> Vec<Message> {
    if now.track.is_none() {
        return Vec::new();
    }
    match r {
        Remote::Toggle if now.playing => vec![Message::Pause],
        Remote::Toggle => vec![Message::TogglePlay],
        Remote::Play if !now.playing => vec![Message::TogglePlay],
        Remote::Pause if now.playing => vec![Message::Pause],
        Remote::Play | Remote::Pause => Vec::new(),
        // A book is only paused: headphones that send Stop must not lose the place in it.
        Remote::Stop if now.book.is_some() => vec![Message::Pause],
        // The next Play starts the song again (MPRIS says so, and the web player does it).
        // Pause first, also when paused: in a jam the way back to the start is then this app's own.
        Remote::Stop => vec![Message::Pause, Message::Seek(0.0)],
        Remote::Next => vec![Message::Next],
        Remote::Prev => vec![Message::Prev],
        Remote::Seek(to) if to.is_finite() => vec![Message::Seek(to.clamp(0.0, now.length().unwrap_or(f64::MAX)))],
        Remote::Seek(_) => Vec::new(),
    }
}

/// One system's media panel and keys. `start()` in each module makes it.
pub trait Controls {
    /// Keep this cover for the songs published with one from now on; false when the system can't read it (the old
    /// one is dropped too).
    fn set_art(&mut self, bytes: &[u8]) -> bool;
    /// Show this. Without a song, the panel and the keys go back to other apps.
    fn publish(&mut self, now: &Now<'_>, with_art: bool);
}

/// Tests and dev runs: the owner's real media panel must not see them.
struct Silent;

impl Controls for Silent {
    fn set_art(&mut self, bytes: &[u8]) -> bool {
        image_kind(bytes).is_some()
    }
    fn publish(&mut self, _: &Now<'_>, _: bool) {}
}

/// The covers the server sends, by their first bytes.
fn image_kind(b: &[u8]) -> Option<&'static str> {
    match b {
        [0xFF, 0xD8, 0xFF, ..] => Some("jpg"),
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        _ => None,
    }
}

/// What the system was last told.
#[derive(Debug, Clone, PartialEq, Default)]
struct Shown {
    id: Option<String>,
    book: Option<Reading>,
    playing: bool,
    duration: Option<f64>,
    has_art: bool,
}

/// What the app is doing now.
pub struct Now<'a> {
    pub track: Option<&'a Track>,
    pub playing: bool,
    pub position: f64,
    pub duration: Option<f64>,
    /// An audiobook or a podcast plays.
    pub book: Option<Reading>,
}

/// What a book has that a song has not: a line of its own under the title (its chapter, and who wrote it), and a speed.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub line: String,
    pub chapter: Option<String>,
    pub rate: f64,
}

impl Now<'_> {
    /// The line under the title.
    fn by(&self) -> String {
        self.book.as_ref().map_or_else(|| self.track.map(Track::artist_line).unwrap_or_default(), |b| b.line.clone())
    }
    /// Seconds of it that go by in a second.
    pub fn rate(&self) -> f64 {
        self.book.as_ref().map_or(1.0, |b| b.rate)
    }
    /// The song's length: as decoded, else as listed.
    fn length(&self) -> Option<f64> {
        self.duration.or(self.track?.duration.map(f64::from))
    }
}

/// Publish again when the song, play/pause, length or artwork changed, or the position jumped (a seek):
/// the system moves the time itself between updates from the rate, so ticks need no update.
fn needs_publish(shown: &Shown, at: Option<(Instant, f64)>, now: &Now<'_>, has_art: bool, t: Instant) -> bool {
    let id = now.track.and_then(Track::play_id);
    if shown.id.as_deref() != id || shown.book != now.book || shown.playing != now.playing || shown.duration != now.duration || shown.has_art != has_art {
        return true;
    }
    match at {
        Some((when, pos)) => {
            let expected = if now.playing { pos + t.duration_since(when).as_secs_f64() * now.rate() } else { pos };
            (now.position - expected).abs() > 1.5
        }
        None => now.track.is_some(),
    }
}

pub struct NowPlaying {
    shown: Shown,
    at: Option<(Instant, f64)>,
    /// The song whose artwork the system has (read once).
    art: Option<String>,
    /// The song whose artwork was asked for (so it is fetched once).
    art_asked: Option<String>,
    sys: Box<dyn Controls>,
}

impl NowPlaying {
    /// `real` joins the system's media panel and takes its keys; dev runs and tests say false.
    pub fn new(real: bool) -> Self {
        Self::on(if real && !cfg!(test) { sys::start() } else { Box::new(Silent) })
    }

    fn on(sys: Box<dyn Controls>) -> Self {
        Self { shown: Shown::default(), at: None, art: None, art_asked: None, sys }
    }

    /// The song id whose artwork should be fetched now, once each time the song comes up.
    pub fn want_art(&mut self, track: Option<&Track>) -> Option<String> {
        let id = track.and_then(|t| t.play_id().map(str::to_owned));
        // Another song (or none): a cover still on its way is dropped when it lands, so its song asks again.
        if self.art_asked != id {
            self.art_asked = None;
        }
        let id = id?;
        track?.cover.as_ref()?;
        // Back to a song whose cover the system still has: a second copy would only replace the one it shows.
        if self.art_asked.as_deref() == Some(id.as_str()) || self.art.as_deref() == Some(id.as_str()) {
            return None;
        }
        self.art_asked = Some(id.clone());
        Some(id)
    }

    /// The cover arrived: decode it once for this song (not on every pause or seek).
    pub fn set_art(&mut self, id: String, bytes: &[u8]) {
        // A cover that lands after the song changed is an old song's: it must not replace the current one.
        if self.shown.id.as_deref() != Some(id.as_str()) {
            return;
        }
        // Asked for twice: the system has this cover already.
        if self.art.as_ref() == Some(&id) {
            return;
        }
        self.art = self.sys.set_art(bytes).then_some(id);
    }

    pub fn sync(&mut self, now: &Now<'_>) {
        let id = now.track.and_then(Track::play_id);
        let has_art = id.is_some() && self.art.as_deref() == id;
        let t = Instant::now();
        if !needs_publish(&self.shown, self.at, now, has_art, t) {
            return;
        }
        HAS_SONG.store(now.track.is_some(), Ordering::Relaxed);
        self.sys.publish(now, has_art);
        self.shown = Shown { id: id.map(str::to_owned), book: now.book.clone(), playing: now.playing, duration: now.duration, has_art };
        self.at = now.track.map(|_| (t, now.position));
    }
}

/// Where commands go: the subscription below, while the app runs.
static TX: Mutex<Option<UnboundedSender<Remote>>> = Mutex::new(None);
/// There is a song a command could act on.
static HAS_SONG: AtomicBool = AtomicBool::new(false);

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, PartialEq)]
enum Sent {
    Delivered,
    NothingToPlay,
    NoApp,
}

/// A command from the system, on whatever thread it came.
fn send(r: Remote) -> Sent {
    if !HAS_SONG.load(Ordering::Relaxed) {
        return Sent::NothingToPlay;
    }
    match TX.lock().ok().and_then(|g| g.as_ref().map(|tx| tx.unbounded_send(r).is_ok())) {
        Some(true) => Sent::Delivered,
        _ => Sent::NoApp,
    }
}

fn stream() -> UnboundedReceiver<Remote> {
    let (tx, rx) = unbounded();
    if let Ok(mut g) = TX.lock() {
        *g = Some(tx);
    }
    rx
}

/// Commands from the system as a stream (an iced subscription turns them into messages).
pub fn commands() -> iced::Subscription<Remote> {
    iced::Subscription::run(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    pub(super) fn song(id: &str) -> Track {
        serde_json::from_value(serde_json::json!({ "title": "T", "artists": ["A"], "video_id": id })).unwrap()
    }

    #[test]
    fn publishes_on_changes_and_seeks_but_not_on_ticks() {
        let a = song("aaaaaaaaaaa");
        let t0 = Instant::now();
        let now = |playing, position| Now { track: Some(&a), playing, position, duration: Some(200.0), book: None };
        let shown = Shown { id: Some("aaaaaaaaaaa".into()), book: None, playing: true, duration: Some(200.0), has_art: false };
        let at = Some((t0, 10.0));
        let later = t0 + Duration::from_secs(5);
        // Five seconds of normal playback: the system moved the time itself.
        assert!(!needs_publish(&shown, at, &now(true, 15.0), false, later));
        // A seek.
        assert!(needs_publish(&shown, at, &now(true, 90.0), false, later));
        // Paused.
        assert!(needs_publish(&shown, at, &now(false, 15.0), false, later));
        // The artwork arrived.
        assert!(needs_publish(&shown, at, &now(true, 15.0), true, later));
        // Another song.
        let b = song("bbbbbbbbbbb");
        assert!(needs_publish(&shown, at, &Now { track: Some(&b), playing: true, position: 0.0, duration: None, book: None }, false, later));
        // Stopped: nothing playing any more.
        assert!(needs_publish(&shown, at, &Now { track: None, playing: false, position: 0.0, duration: None, book: None }, false, later));
        // Paused and still: no update.
        let paused = Shown { playing: false, ..shown };
        assert!(!needs_publish(&paused, at, &now(false, 10.0), false, later));
    }

    /// A book at 1.5×: its place moves faster than the clock, its line follows the chapter, and Stop keeps the place.
    #[test]
    fn a_book_shows_its_chapter_and_keeps_its_place() {
        let t = Track::of_book(serde_json::from_value(serde_json::json!({ "id": "b1", "title": "B", "author": "W", "duration": 7200.0, "cover": "/api/books/b1/cover?v=1" })).unwrap());
        let now = |position, line: &str| Now { track: Some(&t), playing: true, position, duration: Some(7200.0), book: Some(Reading { line: line.into(), chapter: None, rate: 1.5 }) };
        let (mut np, told) = panel();
        np.sync(&now(100.0, "One \u{b7} W"));
        assert_eq!(np.shown.id.as_deref(), Some("b1"));
        assert_eq!(np.want_art(Some(&t)).as_deref(), Some("b1"));
        np.at = np.at.map(|(t, p)| (t.checked_sub(Duration::from_secs(10)).unwrap_or(t), p));
        np.sync(&now(115.0, "One \u{b7} W"));
        assert_eq!(told.borrow().shown.len(), 1, "ten seconds at 1.5 are fifteen of the book");
        np.sync(&now(115.0, "Two \u{b7} W"));
        assert_eq!(told.borrow().shown.len(), 2, "another chapter");
        assert_eq!(now(1.0, "Two \u{b7} W").by(), "Two \u{b7} W");
        assert_eq!(format!("{:?}", act(&Remote::Stop, &now(115.0, ""))), "[Pause]");
    }

    #[test]
    fn artwork_is_asked_once_per_song() {
        let mut np = NowPlaying::new(false);
        let mut a = song("aaaaaaaaaaa");
        assert_eq!(np.want_art(Some(&a)), None, "no cover, nothing to fetch");
        a.cover = Some("https://lh3.googleusercontent.com/x".into());
        assert_eq!(np.want_art(Some(&a)).as_deref(), Some("aaaaaaaaaaa"));
        assert_eq!(np.want_art(Some(&a)), None);
    }

    pub(super) fn png() -> Vec<u8> {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 30, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    /// A media panel that writes down what it was told: (playing, position, with a cover), or None without a song.
    #[derive(Default)]
    struct Told {
        shown: Vec<Option<(bool, f64, bool)>>,
        covers: usize,
    }
    struct Fake(std::rc::Rc<std::cell::RefCell<Told>>);
    impl Controls for Fake {
        fn set_art(&mut self, bytes: &[u8]) -> bool {
            self.0.borrow_mut().covers += 1;
            image_kind(bytes).is_some()
        }
        fn publish(&mut self, now: &Now<'_>, with_art: bool) {
            self.0.borrow_mut().shown.push(now.track.map(|_| (now.playing, now.position, with_art)));
        }
    }
    fn panel() -> (NowPlaying, std::rc::Rc<std::cell::RefCell<Told>>) {
        let told = std::rc::Rc::default();
        (NowPlaying::on(Box::new(Fake(std::rc::Rc::clone(&told)))), told)
    }

    /// Pause, play and seek republish the info, but the cover is read once per song.
    #[test]
    fn cover_is_read_once_not_on_every_pause_or_seek() {
        let (mut np, told) = panel();
        let a = song("aaaaaaaaaaa");
        np.sync(&Now { track: Some(&a), playing: true, position: 0.0, duration: Some(200.0), book: None });
        np.set_art("aaaaaaaaaaa".into(), &png());
        for (playing, position) in [(true, 1.0), (false, 1.0), (true, 1.0), (true, 90.0)] {
            np.sync(&Now { track: Some(&a), playing, position, duration: Some(200.0), book: None });
            assert_eq!(told.borrow().shown.last(), Some(&Some((playing, position, true))));
        }
        assert_eq!(told.borrow().covers, 1);
        // Another song: no cover until its own arrives.
        let b = song("bbbbbbbbbbb");
        np.sync(&Now { track: Some(&b), playing: true, position: 0.0, duration: None, book: None });
        assert_eq!(told.borrow().shown.last(), Some(&Some((true, 0.0, false))));
        // The old song's cover landing late is dropped: it is not this song's.
        np.set_art("aaaaaaaaaaa".into(), &png());
        assert_eq!(told.borrow().covers, 1);
        // Bytes the system can't read: no cover.
        np.set_art("bbbbbbbbbbb".into(), b"not an image");
        np.sync(&Now { track: Some(&b), playing: false, position: 0.0, duration: None, book: None });
        assert_eq!(told.borrow().shown.last(), Some(&Some((false, 0.0, false))));
        // And the first song's is gone with it, so it is asked for again.
        assert!(np.want_art(Some(&Track { cover: Some("https://lh3.googleusercontent.com/x".into()), ..a })).is_some());
    }

    /// Next and straight back, before the other song's cover came: the cover is still there and is not fetched again
    /// (the new copy would take the place of the file or object the system is showing).
    #[test]
    fn going_back_to_a_song_keeps_the_cover_the_system_has() {
        let (mut np, told) = panel();
        let with_cover = |id: &str| Track { cover: Some("https://lh3.googleusercontent.com/x".into()), ..song(id) };
        let (a, b) = (with_cover("aaaaaaaaaaa"), with_cover("bbbbbbbbbbb"));
        let now = |t| Now { track: Some(t), playing: true, position: 0.0, duration: None, book: None };
        np.sync(&now(&a));
        assert!(np.want_art(Some(&a)).is_some());
        np.set_art("aaaaaaaaaaa".into(), &png());
        np.sync(&now(&b));
        assert!(np.want_art(Some(&b)).is_some());
        np.sync(&now(&a));
        assert_eq!(np.want_art(Some(&a)), None);
        assert_eq!(told.borrow().shown.last(), Some(&Some((true, 0.0, true))));
    }

    /// Next, straight back, and Next again: the second song's cover came while the first one showed and was dropped, or
    /// its request failed (then nothing comes here), so it is asked for again. The first song keeps its own cover.
    #[test]
    fn a_cover_that_was_dropped_is_asked_for_again() {
        for (first_has_cover, came) in [(true, true), (true, false), (false, true), (false, false)] {
            let (mut np, told) = panel();
            let with_cover = |id: &str| Track { cover: Some("https://lh3.googleusercontent.com/x".into()), ..song(id) };
            let (a, b) = (if first_has_cover { with_cover("aaaaaaaaaaa") } else { song("aaaaaaaaaaa") }, with_cover("bbbbbbbbbbb"));
            let now = |t| Now { track: Some(t), playing: true, position: 0.0, duration: None, book: None };
            np.sync(&now(&a));
            if let Some(id) = np.want_art(Some(&a)) {
                np.set_art(id, &png());
            }
            np.sync(&now(&b));
            assert!(np.want_art(Some(&b)).is_some());
            np.sync(&now(&a));
            assert_eq!(np.want_art(Some(&a)), None);
            assert_eq!(told.borrow().shown.last(), Some(&Some((true, 0.0, first_has_cover))));
            if came {
                np.set_art("bbbbbbbbbbb".into(), &png());
            }
            let covers = usize::from(first_has_cover);
            assert_eq!(told.borrow().covers, covers, "the second song's cover is not shown for the first");
            np.sync(&now(&b));
            assert_eq!(np.want_art(Some(&b)).as_deref(), Some("bbbbbbbbbbb"), "the second song stays without a cover ({first_has_cover}, {came})");
            // Both requests answered: the system gets the cover once.
            np.set_art("bbbbbbbbbbb".into(), &png());
            np.set_art("bbbbbbbbbbb".into(), &png());
            assert_eq!(told.borrow().covers, covers + 1);
            np.sync(&now(&b));
            assert_eq!(told.borrow().shown.last(), Some(&Some((true, 0.0, true))));
        }
    }

    /// Paused for an hour: the app keeps saying "paused" at the same place, so Play from headphones still comes here,
    /// and an emptied queue gives the keys back.
    #[test]
    fn a_long_pause_stays_published_and_an_empty_queue_lets_go() {
        let (mut np, told) = panel();
        let a = song("aaaaaaaaaaa");
        np.sync(&Now { track: Some(&a), playing: true, position: 30.0, duration: Some(200.0), book: None });
        let paused = Now { track: Some(&a), playing: false, position: 30.2, duration: Some(200.0), book: None };
        np.sync(&paused);
        np.at = np.at.map(|(t, p)| (t.checked_sub(Duration::from_secs(3600)).unwrap_or(t), p));
        np.sync(&paused);
        assert_eq!(told.borrow().shown, [Some((true, 30.0, false)), Some((false, 30.2, false))]);
        np.sync(&Now { track: None, playing: false, position: 0.0, duration: None, book: None });
        assert_eq!(told.borrow().shown.last(), Some(&None));
    }

    /// What every button does, on every system.
    #[test]
    fn each_command_does_one_thing() {
        let a = song("aaaaaaaaaaa");
        let does = |r: Remote, track, playing| format!("{:?}", act(&r, &Now { track, playing, position: 50.0, duration: Some(200.0), book: None }));
        let (yes, no) = (true, false);
        for (r, playing, want) in [
            (Remote::Toggle, yes, "[Pause]"),
            (Remote::Toggle, no, "[TogglePlay]"),
            (Remote::Play, no, "[TogglePlay]"),
            (Remote::Play, yes, "[]"),
            (Remote::Pause, yes, "[Pause]"),
            (Remote::Pause, no, "[]"),
            (Remote::Stop, yes, "[Pause, Seek(0.0)]"),
            (Remote::Stop, no, "[Pause, Seek(0.0)]"),
            (Remote::Next, no, "[Next]"),
            (Remote::Prev, yes, "[Prev]"),
            (Remote::Seek(12.5), yes, "[Seek(12.5)]"),
            (Remote::Seek(-3.0), yes, "[Seek(0.0)]"),
            (Remote::Seek(900.0), yes, "[Seek(200.0)]"),
            (Remote::Seek(f64::NAN), yes, "[]"),
        ] {
            assert_eq!(does(r.clone(), Some(&a), playing), want, "{r:?} while playing={playing}");
            // Before the first song, and with an empty queue.
            assert_eq!(does(r.clone(), None, no), "[]", "{r:?} with no song");
        }
    }
}

/// The real media panel of this system, asked from outside as another program would: does it see the song, and do its
/// buttons arrive? CI runs it on Windows and Linux. Not on a Mac: there the only panel is the owner's own.
#[cfg(all(test, not(target_os = "macos")))]
mod contract {
    use super::tests::{png, song};
    use super::*;
    use std::time::Duration;

    #[derive(Debug, PartialEq)]
    pub struct Seen {
        pub title: Option<String>,
        pub status: String,
        pub length: Option<f64>,
        pub position: f64,
        pub art: Option<Vec<u8>>,
    }

    pub trait System {
        fn seen(&self) -> Seen;
        fn press(&self, r: &Remote);
    }

    fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
        let t = Instant::now();
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "waited 10 s for {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    #[ignore = "joins this computer's media panel"]
    fn the_system_shows_the_song_and_its_buttons_arrive() {
        let mut heard = stream();
        let mut np = NowPlaying::on(sys::start());
        let a = song("a-b_c123456");
        let now = |playing, position| Now { track: Some(&a), playing, position, duration: Some(200.0), book: None };
        np.sync(&now(true, 10.0));
        np.set_art("a-b_c123456".into(), &png());
        np.sync(&now(true, 10.0));
        let system = until("the system to list Tapedeck", sys::outside::connect);
        let seen = until("the song with its cover", || Some(system.seen()).filter(|s| s.title.is_some() && s.art.is_some()));
        assert_eq!((seen.title.as_deref(), seen.status.as_str(), seen.length), (Some("T"), "Playing", Some(200.0)));
        assert_eq!(seen.art, Some(png()), "the cover's own bytes");
        assert!((10.0..20.0).contains(&seen.position), "{}", seen.position);

        np.sync(&now(false, 12.0));
        let seen = until("paused", || Some(system.seen()).filter(|s| s.status == "Paused"));
        assert_eq!(seen.position, 12.0);

        // A headset's button while paused, then the rest, with the app answering each as it does: Windows and headsets
        // send Pause only to a player that says it plays.
        let mut playing = false;
        for r in [Remote::Play, Remote::Pause, Remote::Toggle, Remote::Next, Remote::Prev, Remote::Stop, Remote::Seek(77.0)] {
            system.press(&r);
            let got = until(&format!("{r:?}"), || heard.try_recv().ok());
            // Windows has no toggle of its own: it sends Play to a paused player.
            let same = got == r || (cfg!(windows) && r == Remote::Toggle && got == Remote::Play);
            assert!(same, "pressed {r:?}, the app got {got:?}");
            println!("{r:?} arrived as {got:?}");
            for m in act(&got, &now(playing, 12.0)) {
                playing = match m {
                    Message::TogglePlay => !playing,
                    Message::Pause => false,
                    _ => playing,
                };
            }
            np.sync(&now(playing, 12.0));
            let want = if playing { "Playing" } else { "Paused" };
            until(want, || (system.seen().status == want).then_some(()));
        }

        // No song: nothing to press.
        np.sync(&Now { track: None, playing: false, position: 0.0, duration: None, book: None });
        until("the panel to let go", || match sys::outside::connect() {
            None => Some(()),
            Some(s) => (s.seen().status == "Stopped").then_some(()),
        });
    }
}
