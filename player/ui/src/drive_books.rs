// Audiobooks and podcasts driven as a person drives them, against a small server that answers as docs/api.md says and
// writes down everything it was asked. (Included into `app::tests`, after `drive.rs`.)

use crate::books::{Msg as Bk, go as book_msg};
use tapedeck_core::{Book, BookState};

const TIME_MACHINE: &str = "3e70cf43-9d12";
const NIGHT_SIGNALS: &str = "5a92c60c-633a";
/// Books on no shelf, for their pages: one of a hundred chapters stopped in the 73rd, one with a narrator, one with a
/// long title by several people, and one whose sign-in has ended.
const HUNDRED: &str = "a-hundred";
const NARRATED: &str = "a-narrated";
const LONG: &str = "a-long";
const ENDED: &str = "a-ended";
const LONG_TITLE: &str = "The Remarkable Voyages, Misfortunes, Opinions and Late Education of Bartholomew Quill, Lighthouse Keeper, as Told by His Sister";

/// What the small server has: a book of 10 minutes in two files with six chapters, one of three hours that nobody has
/// begun, and a show of three episodes. `at`: where they are in the first.
fn library(at: f64) -> serde_json::Value {
    let cover = |id: &str| format!("/api/books/{id}/cover?v=1");
    let book = |id: &str, title: &str, author: &str, s: f64, place: serde_json::Value| serde_json::json!({
        "id": id, "title": title, "author": author, "narrator": null, "series": null, "show": null, "published": null, "duration": s, "cover": cover(id), "place": place
    });
    let ep = |n: u32, title: &str, published: f64, s: f64, place: serde_json::Value| serde_json::json!({
        "id": format!("{NIGHT_SIGNALS}.e{n}"), "title": title, "author": "Night Signals", "show": {"id": NIGHT_SIGNALS, "title": "Night Signals"},
        "published": published, "duration": s, "cover": cover(NIGHT_SIGNALS), "place": place
    });
    let place = |at: f64, updated: f64| if at > 0.0 { serde_json::json!({"at": at, "finished": false, "updated": updated}) } else { serde_json::Value::Null };
    serde_json::json!({
        "state": "on",
        "books": [
            book(TIME_MACHINE, "The Time Machine", "H. G. Wells", 600.0, place(at, 20.0)),
            book("5e2383b2", "Alices Adventures in Wonderland", "Lewis Carroll", 250.1, serde_json::json!({"at": 250.1, "finished": true, "updated": 5.0})),
            book("7bfbf60a", "Moby-Dick", "Herman Melville", 10800.0, serde_json::Value::Null),
        ],
        "podcasts": [{"id": NIGHT_SIGNALS, "title": "Night Signals", "author": "Ada Moreno", "cover": cover(NIGHT_SIGNALS)}],
        "episodes": [
            ep(3, "A lighthouse on the moon", 1796601600.0, 75.0, serde_json::Value::Null),
            ep(2, "Static and stars", 1794787200.0, 120.0, place(50.8, 10.0)),
            ep(1, "The first broadcast", 1793577600.0, 90.0, serde_json::Value::Null),
        ],
    })
}

fn chapters() -> serde_json::Value {
    let names = ["Introduction", "The Machine", "The Time Traveller Returns", "Time Travelling", "In the Golden Age", "The Sunset of Mankind"];
    let starts = [0, 95, 205, 285, 410, 500, 600];
    names.iter().zip(starts.windows(2)).map(|(t, s)| serde_json::json!({"title": t, "start": s[0], "end": s[1]})).collect()
}

fn on_no_shelf(id: &str) -> Option<serde_json::Value> {
    let (title, author, narrator, year, length, at) = match id {
        HUNDRED => ("A Hundred Evenings by the Fire", "Tess Marlow", "Jon Abery", "1931", 60000.0, 43330.0),
        NARRATED => ("The Clockmaker of Fen Street", "Arthur Rowan Dale", "Stephen Marsh", "2017", 15000.0, 1200.0),
        LONG => (LONG_TITLE, "Edith Harrowgate, Wilfred Ambrose Penhallow, Constance Mary Underhill and Thomas Greville", "Miriam Aldous", "1894", 15000.0, 1200.0),
        _ => return None,
    };
    let n = if id == HUNDRED { 100 } else { 5 };
    let each = length / f64::from(n);
    let chapters: Vec<_> = (0..n).map(|i| serde_json::json!({"title": format!("Evening {}", i + 1), "start": f64::from(i) * each, "end": f64::from(i + 1) * each})).collect();
    Some(serde_json::json!({
        "id": id, "title": title, "author": author, "narrator": narrator, "series": null, "show": null, "published": null, "duration": length,
        "cover": format!("/api/books/{TIME_MACHINE}/cover?v=1"), "place": {"at": at, "finished": false, "updated": 3.0},
        "year": year, "description": "Made up for this test.", "chapters": chapters, "files": [{"start": 0, "duration": length}]
    }))
}

fn answer_to(path: &str, at: f64) -> Option<serde_json::Value> {
    let all = library(at);
    let list = |of: &str| all[of].as_array().unwrap().clone();
    let (books, episodes) = (list("books"), list("episodes"));
    if path == "/api/books" {
        let mut l = all.clone();
        l["episodes"] = episodes.into_iter().filter(|e| !e["place"].is_null()).collect();
        return Some(l);
    }
    if path == "/api/audiobookshelf" {
        return Some(serde_json::json!({"state": "on", "username": "sara", "ready": true, "can_choose": false, "url": null}));
    }
    if path == "/api/health" {
        return Some(serde_json::json!({"ok": true, "name": "tapedeck"}));
    }
    if path.ends_with("/place") {
        return Some(serde_json::json!({"ok": true}));
    }
    if let Some(id) = path.strip_prefix("/api/podcasts/") {
        let mut s = list("podcasts").into_iter().find(|s| s["id"] == id)?;
        s["episodes"] = episodes.into();
        s["description"] = "Stories from people who are awake when nobody else is.".into();
        return Some(s);
    }
    let id = path.strip_prefix("/api/books/")?;
    if let Some(b) = on_no_shelf(id) {
        return Some(b);
    }
    let mut b = books.into_iter().chain(episodes).find(|b| b["id"] == id)?;
    let s = b["duration"].as_f64()?;
    let time_machine = id == TIME_MACHINE;
    b["chapters"] = if time_machine { chapters() } else { serde_json::json!([]) };
    b["files"] = if time_machine { serde_json::json!([{"start": 0, "duration": 285}, {"start": 285, "duration": 315}]) } else { serde_json::json!([{"start": 0, "duration": s}]) };
    b["year"] = if time_machine { "1895".into() } else { serde_json::Value::Null };
    b["description"] = if time_machine { "A scientist builds a machine that carries him to the far end of time, and comes back with two white flowers in his pocket.\n\nOne of the first stories of travel through time.".into() } else { serde_json::Value::Null };
    Some(b)
}

/// The app in front of the small server.
struct Reader {
    d: Drive,
    rt: tokio::runtime::Runtime,
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    /// Where the server says they are in the first book.
    at: std::sync::Arc<std::sync::Mutex<f64>>,
    /// Audiobookshelf is away: no place is taken.
    away: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// It does not say where they are in a book either.
    mute: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Reader {
    fn new(size: Size) -> Self {
        use std::io::{BufRead, BufReader, Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let (asked, at) = (std::sync::Arc::new(std::sync::Mutex::new(Vec::new())), std::sync::Arc::new(std::sync::Mutex::new(300.0)));
        let away = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mute = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (log, place, off, quiet) = (asked.clone(), at.clone(), away.clone(), mute.clone());
        std::thread::spawn(move || {
            for socket in server.incoming().map_while(Result::ok) {
                let mut r = BufReader::new(socket);
                let mut first = String::new();
                let _ = r.read_line(&mut first);
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0; length];
                let _ = r.read_exact(&mut body);
                let mut words = first.split(' ');
                let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
                let path = target.split('?').next().unwrap_or("");
                log.lock().unwrap().push(format!("{method} {path} {}", String::from_utf8_lossy(&body)).trim().to_owned());
                let at = *place.lock().unwrap();
                let (status, said) = match answer_to(path, at) {
                    _ if path.ends_with(ENDED) => ("409 Conflict", r#"{"error":"Sign in to Audiobookshelf again in Settings"}"#.to_owned()),
                    _ if path.ends_with("/place") && off.load(std::sync::atomic::Ordering::Relaxed) => ("502 Bad Gateway", r#"{"detail":"Audiobookshelf did not answer"}"#.to_owned()),
                    _ if path == format!("/api/books/{TIME_MACHINE}") && quiet.load(std::sync::atomic::Ordering::Relaxed) => ("502 Bad Gateway", r#"{"detail":"Audiobookshelf did not answer"}"#.to_owned()),
                    Some(v) => {
                        // As Audiobookshelf does, it keeps the place it takes.
                        if path == format!("/api/books/{TIME_MACHINE}/place") {
                            let said: serde_json::Value = serde_json::from_slice(&body).unwrap();
                            *place.lock().unwrap() = said["at"].as_f64().unwrap();
                        }
                        ("200 OK", v.to_string())
                    }
                    None => ("404 Not Found", "{}".to_owned()),
                };
                let _ = write!(r.get_mut(), "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{said}", said.len());
            }
        });
        let mut d = Drive::new(size);
        d.app.client = Client::new(&base, Some("t".into())).unwrap();
        d.kept = Some(Vec::new());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let mut me = Self { d, rt, asked, at, away, mute };
        let load = me.d.app.books_load();
        me.d.keep(load);
        me.answers();
        me
    }

    /// Send what the app asked for, and give it what came back, until it asks for nothing more.
    fn answers(&mut self) {
        use iced::futures::StreamExt;
        for _ in 0..6 {
            let tasks = std::mem::take(self.d.kept.as_mut().unwrap());
            let Some(mut s) = iced_runtime::task::into_stream(Task::batch(tasks)) else { break };
            let mut got = Vec::new();
            // Timers (a toast that goes away) are not waited for.
            let d = &mut self.d;
            let _ = self.rt.block_on(async {
                tokio::time::timeout(Duration::from_millis(400), async {
                    while let Some(a) = s.next().await {
                        match a {
                            iced_runtime::Action::Output(m) => got.push(m),
                            iced_runtime::Action::Widget(op) => d.operate(op),
                            _ => {}
                        }
                    }
                })
                .await
            });
            if got.is_empty() {
                break;
            }
            for m in got {
                self.say(m);
            }
        }
        self.d.settle();
    }

    fn say(&mut self, m: Message) {
        let t = self.d.app.update(m);
        self.d.keep(t);
    }
    /// What the app asks for while `f` runs, kept back: its answers come later, or not at all.
    fn asks(&mut self, f: impl FnOnce(&mut Self)) -> Vec<Task<Message>> {
        let before = self.d.kept.replace(Vec::new());
        f(self);
        std::mem::replace(&mut self.d.kept, before).unwrap()
    }
    fn answer(&mut self, asked: Vec<Task<Message>>) {
        self.d.kept.as_mut().unwrap().extend(asked);
        self.answers();
    }
    /// Go to `s`, and the sound is there: what is told of it.
    fn jump(&mut self, s: f64) -> Vec<Task<Message>> {
        self.asks(|r| {
            r.say(Message::Seek(s));
            r.say(Message::Tick(Instant::now()));
        })
    }
    fn go(&mut self, to: Route) {
        self.say(Message::Go(to));
        self.answers();
    }
    fn resize(&mut self, size: Size) {
        self.d.size = size;
        self.say(Message::Resized(size));
        self.answers();
    }
    /// Where this text is in the window, when it is wholly in view, on the right of `x`.
    fn in_view(&mut self, x: f32, what: &str) -> Option<iced::Rectangle> {
        self.d.in_view().into_iter().find(|(t, at)| t == what && at.x > x).map(|(_, at)| at)
    }
    /// Press what says this on screen.
    fn press(&mut self, what: &str) {
        let p = self.d.at_text(what);
        self.d.click(p);
        self.answers();
    }
    /// The same on a page that is scrolled.
    fn press_in_view(&mut self, what: &str) {
        let p = self.in_view(0.0, what).unwrap_or_else(|| panic!("{what:?} is out of view")).center();
        self.d.click(p);
        self.answers();
    }
    /// The sound plays on for `s` seconds.
    fn listen(&mut self, s: f64) {
        for _ in 0..(s * 4.0) as usize {
            if self.d.app.audio_playing() {
                self.d.calls.borrow_mut().pos += 0.25;
            }
            self.say(Message::Tick(Instant::now()));
        }
        self.answers();
    }
    /// The wait before a place is sent again is over.
    fn send_again(&mut self) {
        let n = self.d.app.books.unsent.as_ref().expect("a place that waits").n;
        self.say(book_msg(Bk::Again(n)));
        self.answers();
    }
    fn away(&self, on: bool) {
        self.away.store(on, std::sync::atomic::Ordering::Relaxed);
    }
    fn mute(&self, on: bool) {
        self.mute.store(on, std::sync::atomic::Ordering::Relaxed);
    }
    fn there(&self) -> f64 {
        *self.at.lock().unwrap()
    }
    /// The wait before the server is asked again where they are is over.
    fn ask_again(&mut self) {
        let n = self.d.app.books.asking().expect("a question without an answer");
        self.say(book_msg(Bk::Recheck(n)));
        self.answers();
    }
    fn places(&self) -> Vec<String> {
        self.asked.lock().unwrap().iter().filter_map(|a| a.split_once("/place ").map(|(_, b)| b.to_owned())).collect()
    }
    fn loaded(&self) -> (String, f64) {
        let (url, at) = self.d.calls.borrow().books.last().cloned().expect("a book was loaded");
        (url.split_once("/api/books/").unwrap().1.split('?').next().unwrap().to_owned(), at)
    }
    fn at_book(size: Size) -> Self {
        let mut r = Self::new(size);
        r.say(Message::Go(Route::Book(TIME_MACHINE.into())));
        r.answers();
        r
    }
}

const WIDE: Size = Size::new(1440.0, 900.0);

#[test]
fn your_library_has_books_and_shows_and_what_they_are_in_the_middle_of() {
    let mut r = Reader::new(WIDE);
    // No chip: up to three things begun, right after Downloads. The rest is under the chips.
    let y = |r: &mut Reader, s: &str| r.d.find(s).first().map(|b| b.y);
    let (down, book, ep) = (y(&mut r, "Downloads").unwrap(), y(&mut r, "The Time Machine").unwrap(), y(&mut r, "Static and stars").unwrap());
    assert!(down < book && book < ep, "{down} {book} {ep}");
    assert_eq!((r.d.find("Audiobook \u{b7} 5 min left").len(), r.d.find("Episode \u{b7} 1 min left").len()), (1, 1));
    assert!(r.d.find("Moby-Dick").is_empty());
    let chip = |r: &Reader, f: SideFilter| r.d.app.side_filters().contains(&f);
    assert!(chip(&r, SideFilter::Books) && chip(&r, SideFilter::Podcasts));
    r.say(Message::SideFilter(SideFilter::Books));
    r.d.settle();
    assert_eq!((r.d.find("Moby-Dick").len(), r.d.find("Audiobook \u{b7} Herman Melville").len(), r.d.find("Liked Songs").len()), (1, 1, 0));
    r.say(Message::SideFilter(SideFilter::Podcasts));
    r.d.settle();
    r.press("Night Signals");
    assert_eq!(r.d.app.route, Route::Podcast(NIGHT_SIGNALS.into()));
    // Their sign-in there ended: one row, and it leads to Settings.
    let expired = tapedeck_core::Shelves { state: BookState::Expired, ..Default::default() };
    r.say(book_msg(Bk::Shelves(Ok(expired))));
    assert_eq!(r.d.app.side_filter, SideFilter::All, "the chip of the shows is gone, and so is its choice");
    r.say(Message::SideFilter(SideFilter::Books));
    r.d.settle();
    r.press("Sign in again in Settings");
    assert_eq!(r.d.app.route, Route::Settings);
    // An older server has no such route: what is not there is not shown.
    let mut old = Drive::new(WIDE);
    let _ = old.app.update(book_msg(Bk::Shelves(Err("not found".into()))));
    let _ = old.app.update(book_msg(Bk::Account(Err("not found".into()))));
    old.app.route = Route::Settings;
    old.settle();
    assert!(old.app.side_filters() == [SideFilter::Playlists] && old.find("Audiobooks and podcasts").is_empty());
}

#[test]
fn a_book_plays_in_the_one_player_with_controls_of_its_own() {
    let mut r = Reader::at_book(WIDE);
    assert_eq!(r.d.find("You stopped here, 0:15 in").len(), 1);
    assert_eq!(r.d.find("1895 \u{b7} 10 min, 5 min left").len(), 1);
    // Another app went on in the meantime: Play asks where they are now.
    *r.at.lock().unwrap() = 420.0;
    let play = r.d.find("play").into_iter().min_by(|a, b| a.y.total_cmp(&b.y)).unwrap().center();
    r.d.click(play);
    r.answers();
    assert_eq!(r.loaded(), (format!("{TIME_MACHINE}/audio/1"), 135.0));
    assert_eq!((r.d.app.position(), r.d.app.duration(), r.d.app.audio_duration()), (420.0, 600.0, Some(600.0)));
    assert_eq!(r.d.find("In the Golden Age \u{b7} H. G. Wells").len(), 1, "its chapter, then who wrote it");
    assert!(r.d.find("You stopped here, 0:15 in").is_empty(), "it plays: where they stopped is over");
    assert_eq!((r.d.find("7:00").len(), r.d.find("10:00").len()), (1, 1));
    // The buttons beside Play, and the keys and headphones, which send the same two messages.
    r.press("back-15");
    assert_eq!(r.d.app.position(), 405.0);
    assert_eq!(r.d.find("Time Travelling \u{b7} H. G. Wells").len(), 1);
    r.press("forward-30");
    assert_eq!(r.d.app.position(), 435.0);
    for (key, at) in [(Named::ArrowLeft, 420.0), (Named::ArrowRight, 450.0)] {
        let Message::Key(keyboard::Event::KeyPressed { key, modified_key, physical_key, location, text, repeat, .. }, _) = named_key(key, false) else { unreachable!() };
        r.say(Message::Key(keyboard::Event::KeyPressed { key, modified_key, physical_key, location, modifiers: Modifiers::COMMAND, text, repeat }, false));
        assert_eq!(r.d.app.position(), at);
    }
    // The rail is the whole book.
    let rail = r.d.find("seek")[0];
    r.d.click(Point::new(rail.x + rail.width * 0.25, rail.center_y()));
    assert!((r.d.app.position() - 150.0).abs() < 10.0, "{}", r.d.app.position());
    assert_eq!(r.loaded().0, format!("{TIME_MACHINE}/audio/0"), "in its other file");
    // Speed.
    r.press("speed");
    r.press("1.5\u{d7}");
    assert_eq!((r.d.calls.borrow().speed, r.d.app.play_rate()), (Some(1.5), 1.5));
    // A chapter in the list: a press on it goes there, a press on the one that plays pauses it.
    r.press("The Sunset of Mankind");
    assert_eq!(r.d.app.position(), 500.0);
    r.press_in_view("The Sunset of Mankind"); // the list went on with it
    assert!(!r.d.app.audio_playing());
    // Nothing of a song's: no heart, no playlist, no lyrics, no shuffle or repeat to press.
    for size in [WIDE, Size::new(390.0, 844.0)] {
        r.d.size = size;
        r.say(Message::Resized(size));
        r.say(Message::Go(Route::NowPlaying));
        r.d.settle();
        assert!(r.d.find("heart").is_empty() && r.d.find("Lyrics").is_empty() && r.d.find("Up next").is_empty(), "{size:?}");
        assert_eq!((r.d.find("speed").len(), r.d.find("back-15").len(), r.d.find("forward-30").len()), (1, 1, 1), "{size:?}");
        r.say(Message::Back);
    }
    // A song next: it has its own speed and buttons, and the book's next start has the chosen one.
    r.say(Message::PlayList(vec![song("s1", "c"), song("s2", "c")], 0));
    r.d.settle();
    assert_eq!((r.d.calls.borrow().speed, r.d.app.play_rate(), r.d.app.books.player.rate()), (Some(1.0), 1.0, 1.5));
    assert!(r.d.find("back-15").is_empty());
    r.say(Message::Next);
    assert_eq!(r.d.app.queue.current_index(), Some(1), "Next is the next song again");
}

/// The place goes to Audiobookshelf when the web player says it does, and nothing about a book goes anywhere else.
#[test]
fn only_the_place_leaves_the_app() {
    let mut r = Reader::at_book(WIDE);
    r.say(Message::PlayList(vec![song("s1", "c")], 0));
    r.d.calls.borrow_mut().pos = 40.0;
    r.asked.lock().unwrap().clear();
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), Some(200.0))));
    r.answers();
    r.asked.lock().unwrap().clear();
    r.listen(16.0);
    assert_eq!(r.places(), [r#"{"at":215.0,"listened":15.0}"#], "every 15 seconds of listening");
    r.say(Message::TogglePlay);
    r.answers();
    assert_eq!(r.places().last().unwrap(), r#"{"at":216.0,"listened":1.0}"#, "on pause");
    r.say(Message::TogglePlay);
    r.say(Message::Seek(100.0));
    r.d.calls.borrow_mut().pos = 100.0;
    r.say(Message::Tick(Instant::now()));
    r.answers();
    assert_eq!(r.places().last().unwrap(), r#"{"at":100.0,"listened":0.0}"#, "after a jump");
    r.listen(5.0);
    assert_eq!(r.d.app.untold_places(), [(TIME_MACHINE.to_owned(), 105.0, 5.0)], "what the app says as it quits");
    r.say(Message::PlayList(vec![song("s2", "c")], 0));
    r.answers();
    assert_eq!(r.places().last().unwrap(), r#"{"at":105.0,"listened":5.0}"#, "when something else starts");
    assert!(r.d.app.untold_places().is_empty());
    // The end: told, and what was queued while it played comes next.
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), Some(590.0))));
    r.answers();
    r.say(Message::Enqueue(song("s3", "c"), false));
    r.d.calls.borrow_mut().finished = true;
    r.asked.lock().unwrap().clear();
    r.say(Message::Tick(Instant::now()));
    assert_eq!(r.d.app.queue.current().and_then(|t| t.video_id.as_deref()), Some("s3"));
    r.answers();
    assert_eq!(r.places(), [r#"{"at":600.0,"listened":0.0}"#]);
    assert_eq!(r.d.app.books.page.ready().map(Book::facts), Some("Finished".into()), "and its page says so");
    // Signing out: before the token goes.
    r.d.calls.borrow_mut().finished = false;
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), Some(10.0))));
    r.answers();
    r.asked.lock().unwrap().clear();
    for _ in 0..12 {
        r.d.calls.borrow_mut().pos += 0.25;
        r.say(Message::Tick(Instant::now()));
    }
    r.say(Message::SignOut);
    r.answers();
    let asked = r.asked.lock().unwrap().clone();
    let at = |s: &str| asked.iter().position(|a| a.starts_with(s)).unwrap_or_else(|| panic!("{s}: {asked:?}"));
    assert!(at(&format!("POST /api/books/{TIME_MACHINE}/place")) < at("POST /api/logout"), "{asked:?}");
    assert_eq!(r.d.calls.borrow().speed, Some(1.0));
}

/// Two apps, one place: a book left paused here goes on from where another app went on to, and does not overwrite it.
#[test]
fn a_book_left_paused_goes_on_from_the_place_another_app_went_on_to() {
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    r.listen(16.0);
    r.say(Message::TogglePlay);
    r.answers();
    // Nobody else moved it: the server has what it was told here.
    r.say(Message::TogglePlay);
    r.answers();
    assert_eq!((r.d.app.position(), r.d.app.audio_playing()), (316.0, true));
    r.say(Message::TogglePlay);
    r.answers();
    *r.at.lock().unwrap() = 450.0;
    r.asked.lock().unwrap().clear();
    r.say(Message::TogglePlay);
    assert!(r.d.app.audio_playing(), "it plays at once");
    r.answers();
    assert_eq!((r.d.app.position(), r.d.app.audio_playing()), (450.0, true));
    r.listen(1.0);
    assert!(r.places().iter().all(|p| p.starts_with(r#"{"at":45"#)), "the older place was told: {:?}", r.places());
    // A jump made here while the server was asked is what they want.
    r.say(Message::TogglePlay);
    r.answers();
    *r.at.lock().unwrap() = 100.0;
    r.say(Message::TogglePlay);
    r.say(Message::Next);
    r.answers();
    assert_eq!(r.d.app.position(), 481.0);
    // So is a chapter chosen while it is paused.
    r.listen(1.0);
    r.say(Message::TogglePlay);
    r.answers();
    *r.at.lock().unwrap() = 100.0;
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), Some(500.0))));
    r.answers();
    assert_eq!(r.d.app.position(), 500.0);
    // The server has that jump by now, so a newer place is another app's again.
    r.listen(1.0);
    r.say(Message::TogglePlay);
    r.answers();
    r.say(Message::Prev);
    r.say(Message::Tick(Instant::now()));
    r.answers();
    *r.at.lock().unwrap() = 520.0;
    r.say(Message::TogglePlay);
    r.answers();
    assert_eq!(r.d.app.position(), 520.0);
    // Back to it from a song that was queued after it: another app may have gone on meanwhile, too.
    r.listen(1.0);
    r.say(Message::Enqueue(song("s1", "c"), false));
    r.say(Message::QueueJump(1));
    r.answers();
    *r.at.lock().unwrap() = 550.0;
    r.say(Message::QueueJump(0));
    r.answers();
    assert_eq!((r.d.app.position(), r.d.app.audio_playing()), (550.0, true));
}

/// The answer to "play this book" may be slow: what was chosen meanwhile stays.
#[test]
fn a_slow_book_does_not_replace_what_was_chosen_meanwhile() {
    let slow = |meanwhile: &dyn Fn(&mut Reader)| {
        let mut r = Reader::at_book(WIDE);
        r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
        let asked = r.d.kept.replace(Vec::new());
        meanwhile(&mut r);
        r.d.kept = asked;
        r.answers();
        r.d.app.current_track().and_then(Track::play_id).map(str::to_owned)
    };
    assert_eq!(slow(&|_| ()).as_deref(), Some(TIME_MACHINE));
    assert_eq!(slow(&|r| r.say(Message::PlayList(vec![song("s1", "c")], 0))).as_deref(), Some("s1"));
    assert_eq!(slow(&|r| r.say(Message::Enqueue(song("s1", "c"), false))).as_deref(), Some("s1"), "queued with nothing playing, it plays");
    assert_ne!(slow(&|r| r.say(so(crate::social::Msg::Entered(false, Ok(jam_state(1, 0, false, 0.0)))))).as_deref(), Some(TIME_MACHINE));
    assert_eq!(slow(&|r| r.d.app.following = Some("host".into())), None);
    assert_eq!(slow(&|r| r.say(book_msg(Bk::Play("7bfbf60a".into(), None)))), None, "the second book pressed is the one that comes");
    // A song that ends and gives way to the next one is nobody's choice; Next is.
    let song_first = |then: &dyn Fn(&mut Reader)| {
        let mut r = Reader::at_book(WIDE);
        r.say(Message::PlayList(vec![song("s1", "c"), song("s2", "c")], 0));
        r.answers();
        let asked = r.asks(|r| r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None))));
        drop(r.asks(|r| then(r)));
        r.answer(asked);
        r.d.app.current_track().and_then(Track::play_id).map(str::to_owned)
    };
    let ends = |r: &mut Reader| {
        r.d.calls.borrow_mut().finished = true;
        r.say(Message::Tick(Instant::now()));
        r.d.calls.borrow_mut().finished = false;
    };
    assert_eq!(song_first(&ends).as_deref(), Some(TIME_MACHINE));
    assert_eq!(song_first(&|r| r.say(Message::Next)).as_deref(), Some("s2"));
    // And a radio asked for before the book comes too late.
    let mut r = Reader::at_book(WIDE);
    let asked = r.d.app.play_seq;
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    assert_ne!(r.d.app.play_seq, asked);
    // Looking for something chooses nothing: the book still comes.
    assert_eq!(slow(&|r| r.say(Message::SearchInput("w".into()))).as_deref(), Some(TIME_MACHINE));
    assert_eq!(slow(&|r| r.say(Message::Go(Route::Search))).as_deref(), Some(TIME_MACHINE));
}

/// A place the server did not take is kept and sent again, whatever plays by then, but never over a newer one.
#[test]
fn a_place_that_was_not_taken_is_sent_again() {
    let paused_at_316_while_away = || {
        let mut r = Reader::at_book(WIDE);
        r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
        r.answers();
        r.away(true);
        r.listen(16.0);
        r.say(Message::TogglePlay);
        r.answers();
        r.asked.lock().unwrap().clear();
        r
    };
    let mut r = paused_at_316_while_away();
    r.say(Message::PlayList(vec![song("s1", "c")], 0));
    r.answers();
    r.send_again();
    assert_eq!(r.d.app.untold_places(), [(TIME_MACHINE.to_owned(), 316.0, 16.0)], "still away: it waits, and the app says it as it quits");
    r.asked.lock().unwrap().clear();
    r.away(false);
    r.send_again();
    assert_eq!(r.places(), [r#"{"at":316.0,"listened":16.0}"#], "with the listening of both that failed, and once");
    assert!(r.d.app.untold_places().is_empty());
    // Another app has gone on since: its place is the newer one.
    let mut r = paused_at_316_while_away();
    *r.at.lock().unwrap() = 500.0;
    r.away(false);
    r.send_again();
    assert!(r.places().is_empty(), "{:?}", r.places());
    // Played again before it got through: from there, not from the server's older place.
    let mut r = paused_at_316_while_away();
    r.say(Message::PlayList(vec![song("s1", "c")], 0));
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    assert_eq!(r.d.app.position(), 316.0);
    // Played again after another app went on: what waits is the older one, and over. Nothing may send it now, nor as the app quits.
    let mut r = paused_at_316_while_away();
    r.say(Message::PlayList(vec![song("s1", "c")], 0));
    *r.at.lock().unwrap() = 500.0;
    r.away(false);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    assert_eq!((r.d.app.position(), r.d.app.untold_places()), (500.0, Vec::new()));
    // The same for a report that was still under way then, and fails only now.
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    r.listen(4.0);
    let report = r.asks(|r| r.say(Message::TogglePlay));
    r.say(Message::PlayList(vec![song("s1", "c")], 0));
    *r.at.lock().unwrap() = 500.0;
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    r.away(true);
    r.answer(report);
    assert_eq!((r.d.app.position(), r.d.app.untold_places()), (500.0, Vec::new()));
    // Signing out tells it while the token still works, and it is never told for the next person.
    let mut r = paused_at_316_while_away();
    r.away(false);
    r.d.kept = Some(Vec::new());
    r.say(Message::SignOut);
    r.answers();
    assert_eq!(r.places(), [r#"{"at":316.0,"listened":16.0}"#]);
}

/// Whether another app has gone on is not known as long as the server does not say it: until then nothing is told.
#[test]
fn an_old_place_is_not_told_while_nobody_knows_of_a_newer_one() {
    let played_on_unknown = || {
        let mut r = Reader::at_book(WIDE);
        r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
        r.answers();
        r.listen(4.0);
        r.say(Message::TogglePlay);
        r.answers();
        *r.at.lock().unwrap() = 500.0;
        r.mute(true);
        r.say(Message::TogglePlay);
        r.answers();
        r.listen(20.0);
        assert_eq!((r.there(), r.d.app.audio_playing()), (500.0, true));
        r
    };
    let mut r = played_on_unknown();
    r.ask_again();
    assert_eq!(r.there(), 500.0, "still not known");
    r.mute(false);
    r.ask_again();
    assert_eq!((r.d.app.position(), r.there()), (500.0, 500.0));
    // A song was chosen before it was known: the place left here is told only after asking.
    let mut r = played_on_unknown();
    r.say(Message::PlayList(vec![song("s1", "c")], 0));
    r.answers();
    assert!(r.d.app.untold_places().is_empty(), "nor as the app quits");
    r.send_again();
    assert_eq!(r.there(), 500.0);
    r.mute(false);
    r.send_again();
    assert_eq!((r.there(), r.d.app.books.unsent.is_none()), (500.0, true));
    // A jump made here meanwhile is what they want.
    let mut r = played_on_unknown();
    drop(r.jump(100.0));
    r.ask_again();
    r.listen(16.0);
    assert!((100.0..120.0).contains(&r.there()), "{}", r.there());
    // The same for a place that waits to be sent again.
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    r.away(true);
    r.listen(16.0);
    r.say(Message::TogglePlay);
    r.answers();
    *r.at.lock().unwrap() = 500.0;
    r.away(false);
    r.mute(true);
    r.send_again();
    assert_eq!(r.there(), 500.0);
    r.mute(false);
    r.send_again();
    assert_eq!((r.there(), r.d.app.books.unsent.is_none()), (500.0, true));
}

/// What waits is not told as the app quits when nobody could say whether another app has gone on; and the end of a book that
/// came before that was known makes it finished, unless one has.
#[test]
fn what_is_told_last_never_beats_a_newer_place() {
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    r.away(true);
    r.listen(16.0);
    r.say(Message::TogglePlay);
    r.answers();
    assert_eq!(r.d.app.untold_places().len(), 1);
    r.away(false);
    r.mute(true);
    r.send_again();
    assert!(r.d.app.untold_places().is_empty() && r.d.app.books.unsent.is_some());
    for (newer, then) in [(None, 600.0), (Some(400.0), 400.0)] {
        let mut r = Reader::at_book(WIDE);
        r.say(book_msg(Bk::Play(TIME_MACHINE.into(), Some(590.0))));
        r.answers();
        r.listen(4.0);
        r.say(Message::TogglePlay);
        r.answers();
        if let Some(at) = newer {
            *r.at.lock().unwrap() = at;
        }
        r.mute(true);
        r.say(Message::TogglePlay);
        r.answers();
        r.d.calls.borrow_mut().finished = true;
        r.say(Message::Tick(Instant::now()));
        r.d.calls.borrow_mut().finished = false;
        r.answers();
        r.mute(false);
        r.send_again();
        assert_eq!(r.there(), then);
    }
}

/// A book cued again after a song asks for the newest place when Play is pressed, whatever was jumped to before.
#[test]
fn an_old_jump_does_not_keep_a_cued_book_from_asking() {
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    r.say(Message::Enqueue(song("s1", "c"), false));
    let told = r.jump(350.0);
    r.answer(told);
    r.say(Message::QueueJump(1));
    r.answers();
    r.say(Message::TogglePlay);
    r.say(Message::QueueRemove(1));
    r.answers();
    assert!(r.d.app.book_on().is_some() && !r.d.app.audio_playing());
    *r.at.lock().unwrap() = 500.0;
    r.say(Message::TogglePlay);
    r.answers();
    assert_eq!(r.d.app.position(), 500.0);
}

/// Asked before a report arrived, the server's answer would hold our own older place, and look like another app's.
#[test]
fn the_newest_place_is_asked_for_after_the_reports_under_way() {
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    r.listen(4.0);
    let report = r.jump(550.0);
    let asked = |r: &Reader| r.asked.lock().unwrap().iter().filter(|a| **a == format!("GET /api/books/{TIME_MACHINE}")).count();
    let before = asked(&r);
    let press = r.asks(|r| {
        r.say(Message::TogglePlay);
        r.say(Message::TogglePlay);
    });
    r.answer(press);
    assert_eq!(asked(&r), before);
    r.answer(report);
    assert_eq!((asked(&r), r.d.app.position(), r.there()), (before + 1, 550.0, 550.0));
}

/// The same when it is asked again after no answer: a place sent again just then puts the question off, and does not end it.
#[test]
fn a_question_asked_again_waits_for_the_report_under_way() {
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    r.away(true);
    r.listen(16.0);
    r.say(Message::TogglePlay);
    r.answers();
    r.mute(true);
    r.say(Message::TogglePlay);
    r.answers();
    let n = r.d.app.books.unsent.as_ref().expect("a place that waits").n;
    assert!(r.d.app.books.asking().is_some());
    r.away(false);
    r.mute(false);
    // Nobody has gone on since: the place that waited is on its way when the question comes up again.
    let mut b = r.d.app.book_on().unwrap().clone();
    b.place = Some(tapedeck_core::books::Place { at: 300.0, finished: false, updated: 0.0 });
    let report = r.asks(|r| r.say(book_msg(Bk::Asked(n, Ok(Box::new(b))))));
    r.ask_again();
    r.answer(report);
    assert_eq!((r.d.app.books.asking(), r.there()), (None, 316.0));
}

/// A book left open is the first name's: the next one's place in it stays as it is.
#[test]
fn a_book_that_is_open_goes_with_its_audiobookshelf_name() {
    let account = |name: Option<&str>| -> tapedeck_core::BookAccount {
        serde_json::from_value(serde_json::json!({"state": if name.is_some() { "on" } else { "off" }, "username": name, "ready": true, "can_choose": false, "url": null})).unwrap()
    };
    for (next, queued) in [(Some("omar"), false), (None, true)] {
        let mut r = Reader::at_book(WIDE);
        r.say(book_msg(Bk::Account(Ok(account(Some("sara"))))));
        r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
        r.answers();
        r.listen(4.0);
        if queued {
            r.say(Message::Enqueue(song("s1", "c"), false));
        }
        *r.at.lock().unwrap() = 20.0;
        let a = Ok(account(next));
        r.say(book_msg(if next.is_some() { Bk::SignedIn(a) } else { Bk::Disconnected(a) }));
        r.listen(20.0);
        assert_eq!((r.there(), r.d.app.book_on().is_some(), r.d.app.audio_playing()), (20.0, false, false));
        assert_eq!(r.d.app.current_track().and_then(Track::play_id), queued.then_some("s1"));
        assert_eq!(r.d.calls.borrow().speed, Some(1.0));
    }
}

/// The same for one that is still on its way.
#[test]
fn a_book_on_its_way_does_not_open_for_another_name() {
    let account = |name: &str| -> tapedeck_core::BookAccount {
        serde_json::from_value(serde_json::json!({"state": "on", "username": name, "ready": true, "can_choose": false, "url": null})).unwrap()
    };
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Account(Ok(account("sara")))));
    let asked = r.asks(|r| r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None))));
    r.say(book_msg(Bk::SignedIn(Ok(account("omar")))));
    r.answer(asked);
    assert!(r.d.app.book_on().is_none());
}

/// Audiobookshelf may take half a minute to say no, so two reports can be under way at a time.
#[test]
fn of_two_places_under_way_the_newer_one_wins() {
    let two = || {
        let mut r = Reader::at_book(WIDE);
        r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
        r.answers();
        r.listen(4.0);
        let (older, newer) = (r.jump(320.0), r.jump(550.0));
        r.asked.lock().unwrap().clear();
        r.away(true);
        (r, older, newer)
    };
    // Neither is taken, whichever is refused first: the newer one waits, with the listening of both.
    for newer_first in [false, true] {
        let (mut r, older, newer) = two();
        let (a, b) = if newer_first { (newer, older) } else { (older, newer) };
        r.answer(a);
        r.answer(b);
        assert_eq!(r.d.app.untold_places(), [(TIME_MACHINE.to_owned(), 550.0, 4.0)], "newer first: {newer_first}");
        r.away(false);
        r.send_again();
        assert_eq!((*r.at.lock().unwrap(), r.places().last().unwrap().as_str()), (550.0, r#"{"at":550.0,"listened":4.0}"#));
    }
    // Only the newer one is taken: the older one is over.
    let (mut r, older, newer) = two();
    r.answer(older);
    assert_eq!(r.d.app.untold_places().first().map(|p| p.1), Some(320.0));
    r.away(false);
    r.answer(newer);
    assert!(r.d.app.untold_places().is_empty(), "{:?}", r.d.app.untold_places());
    assert_eq!(*r.at.lock().unwrap(), 550.0);
}

/// A place that is sent again is as old as it was: it never drops or outruns a newer one that is still under way.
#[test]
fn a_place_sent_again_never_beats_a_newer_one() {
    for newer_is_taken in [false, true] {
        let mut r = Reader::at_book(WIDE);
        r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
        r.answers();
        r.listen(4.0);
        let (older, newer) = (r.jump(320.0), r.jump(550.0));
        r.away(true);
        r.answer(older);
        r.asked.lock().unwrap().clear();
        // Twenty seconds later the newer one still has no answer.
        r.away(false);
        r.send_again();
        assert!(r.places().is_empty(), "it waits for the newer one: {:?}", r.places());
        r.away(!newer_is_taken);
        r.answer(newer);
        r.away(false);
        assert_eq!(r.d.app.untold_places().first().map(|p| p.1), (!newer_is_taken).then_some(550.0));
        if !newer_is_taken {
            r.send_again();
        }
        assert_eq!(*r.at.lock().unwrap(), 550.0, "newer taken: {newer_is_taken}");
    }
}

/// A place that waits is this Audiobookshelf name's, never the next one's.
#[test]
fn a_place_that_waits_is_not_told_for_another_name() {
    let account = |name: Option<&str>| -> tapedeck_core::BookAccount {
        serde_json::from_value(serde_json::json!({"state": if name.is_some() { "on" } else { "off" }, "username": name, "ready": true, "can_choose": false, "url": null})).unwrap()
    };
    let waiting = || {
        let mut r = Reader::at_book(WIDE);
        r.say(book_msg(Bk::Account(Ok(account(Some("sara"))))));
        r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
        r.answers();
        r.away(true);
        r.listen(16.0);
        r.say(Message::TogglePlay);
        r.answers();
        assert_eq!(r.d.app.untold_places().len(), 1);
        r.away(false);
        r.asked.lock().unwrap().clear();
        // The other name never began it.
        *r.at.lock().unwrap() = 0.0;
        r
    };
    let mut r = waiting();
    r.say(book_msg(Bk::SignedIn(Ok(account(Some("omar"))))));
    r.answers();
    assert!(r.d.app.untold_places().is_empty() && r.places().is_empty(), "{:?} {:?}", r.d.app.untold_places(), r.places());
    let mut r = waiting();
    // One still under way when they disconnect, and refused after that.
    let late = r.jump(400.0);
    r.say(book_msg(Bk::Disconnected(Ok(account(None)))));
    assert!(r.d.app.books.unsent.is_none());
    r.away(true);
    r.answer(late);
    assert!(r.d.app.books.unsent.is_none(), "{:?}", r.d.app.books.unsent);
    // The same name again, after its sign-in had ended: the place is still theirs.
    let mut r = waiting();
    r.say(book_msg(Bk::SignedIn(Ok(account(Some("sara"))))));
    assert_eq!(r.d.app.untold_places().len(), 1);
}

/// Every list of chapters opens where the listener is, and goes on with the book until they look around in it themselves.
#[test]
fn a_list_of_chapters_shows_the_one_that_plays() {
    // The first x a list's rows can be at: the panel is on the right of the page.
    let there = |r: &mut Reader, x: f32, n: usize, what: &str| {
        let size = r.d.size;
        let row = r.in_view(x, &format!("Evening {n}")).unwrap_or_else(|| panic!("{what} at {size:?}: chapter {n} is out of view"));
        let above = r.in_view(x, &format!("Evening {}", n - 1)).unwrap_or_else(|| panic!("{what} at {size:?}: nothing above chapter {n}"));
        assert!(above.y < row.y);
        row.y
    };
    for size in [WIDE, Size::new(1280.0, 720.0), Size::new(1024.0, 700.0), Size::new(390.0, 844.0)] {
        let mut r = Reader::new(size);
        let narrow = size.width < 760.0;
        let panel = size.width - 330.0;
        r.go(Route::Book(HUNDRED.into()));
        there(&mut r, 0.0, 73, "the page, stopped");
        r.say(book_msg(Bk::Play(HUNDRED.into(), None)));
        r.answers();
        r.go(Route::Queue);
        there(&mut r, 0.0, 73, "the queue");
        r.go(Route::NowPlaying);
        there(&mut r, 0.0, 73, "the player");
        // It goes on by itself, a row at a time, and by a jump.
        for (at, n) in [(73.0 * 600.0 + 1.0, 74), (89.0 * 600.0 + 1.0, 90), (99.0 * 600.0 + 1.0, 100), (3.0 * 600.0 + 1.0, 4)] {
            r.say(Message::Seek(at));
            r.answers();
            there(&mut r, 0.0, n, "the player, later");
        }
        r.say(Message::Back);
        r.answers();
        there(&mut r, 0.0, 4, "the queue, later");
        if size.width >= th::COLLAPSE_BELOW && !narrow {
            r.go(Route::Likes);
            for p in [RightPanel::Queue, RightPanel::NowPlaying] {
                r.say(Message::Seek(72.0 * 600.0 + 1.0));
                r.answers();
                r.say(Message::ShowRight(p));
                r.answers();
                there(&mut r, panel, 73, "the panel");
                r.say(Message::Seek(40.0 * 600.0 + 1.0));
                r.answers();
                there(&mut r, panel, 41, "the panel, later");
                r.say(Message::ToggleColumn);
                r.answers();
            }
        }
        // Someone who scrolled a list by hand is left alone, until it is opened again.
        r.go(Route::Book(HUNDRED.into()));
        let y = there(&mut r, 0.0, if size.width >= th::COLLAPSE_BELOW { 41 } else { 4 }, "the page, playing");
        r.d.move_to(Point::new(size.width / 2.0, y));
        for _ in 0..12 {
            r.d.wheel(0.0, -60.0);
        }
        r.d.settle();
        let at = r.d.app.list_view.0;
        r.say(Message::Seek(80.0 * 600.0 + 1.0));
        r.answers();
        assert_eq!(r.d.app.list_view.0, at, "scrolled by hand at {size:?}");
        r.go(Route::Likes);
        r.say(Message::Back);
        r.answers();
        there(&mut r, 0.0, 81, "the page, opened again");
    }
    // What is in view already stays where it is: a page opened in its first chapters keeps its cover and title.
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), Some(100.0))));
    r.answers();
    assert_eq!(r.d.app.list_view.0, 0.0);
}

/// However long the title is, who wrote it and the time left stand under it, and what is cut says so.
#[test]
fn a_long_title_leaves_room_for_the_line_under_it() {
    for (size, panel) in [(WIDE, false), (WIDE, true), (Size::new(1280.0, 720.0), true), (Size::new(1024.0, 700.0), false), (Size::new(390.0, 844.0), false)] {
        let mut r = Reader::new(size);
        if panel {
            r.say(Message::ShowRight(RightPanel::Queue));
        }
        let narrow = size.width < 760.0;
        r.go(Route::Book(NARRATED.into()));
        let left = |r: &mut Reader| r.d.in_view().into_iter().find(|(t, _)| t.contains("3 hr 50 min left"));
        // At the top: a page opens where they stopped.
        let top = |r: &mut Reader| {
            r.d.move_to(Point::new(size.width / 2.0, 400.0));
            for _ in 0..30 {
                r.d.wheel(0.0, 60.0);
            }
            r.d.settle();
        };
        top(&mut r);
        let (first, ordinary) = left(&mut r).expect("an ordinary title");
        r.go(Route::Book(LONG.into()));
        top(&mut r);
        let (facts, at) = left(&mut r).unwrap_or_else(|| panic!("no time left at {size:?}, panel {panel}"));
        let band = r.d.app.panel_width();
        let titles: Vec<_> = r.d.in_view().into_iter().filter(|(t, b)| t.starts_with("The Remarkable") && b.height > 80.0).collect();
        assert_eq!(titles.len(), 1, "{titles:?}");
        for (facts, at) in [(&first, ordinary), (&facts, at)] {
            let left = &facts[..facts.find("left").unwrap() + 4];
            let cut = if left == facts { "" } else { "\u{2026}" };
            assert!(at.width + 1.0 >= crate::widgets::text_width(&format!("{left}{cut}"), th::BODY), "{facts:?} is cut at {} at {size:?}", at.width);
        }
        let (title, on) = &titles[0];
        assert!(on.y + on.height <= at.y, "{on:?} {at:?}");
        if narrow {
            assert_eq!(on.height, 3.0 * 44.0);
        } else {
            assert_eq!(at.y, ordinary.y, "the line stands where it always does");
        }
        // It ends in "…" when it is cut, after as many words as there is room for.
        let whole = title == LONG_TITLE;
        assert!(whole || title.ends_with('\u{2026}') && title.len() > 40, "{title:?} in {band}");
        assert!(!whole || size == WIDE && !panel, "{size:?} {panel}");
    }
}

/// In a narrow window a book's line is two: who wrote it, and then, the time left first, the rest.
#[test]
fn a_narrow_page_says_how_much_is_left() {
    for (id, author) in [(NARRATED, "Arthur Rowan Dale"), (LONG, "Edith Harrowgate, Wilfred Ambrose Penhallow, Constance Mary Underhill and Thomas Greville")] {
        let mut r = Reader::new(Size::new(390.0, 844.0));
        r.go(Route::Book(id.into()));
        let (who, facts) = (r.d.find(author)[0], r.d.find("4 hr 10 min, 3 hr 50 min left \u{b7} Read by Stephen Marsh \u{b7} 2017").into_iter().chain(r.d.find("4 hr 10 min, 3 hr 50 min left \u{b7} Read by Miriam Aldous \u{b7} 1894")).next());
        let facts = facts.expect("the time left first");
        assert!(facts.y >= who.y + who.height, "{who:?} {facts:?}");
        assert!(facts.width >= crate::widgets::text_width("4 hr 10 min, 3 hr 50 min left \u{2026}", th::BODY), "{facts:?}");
        assert!(r.d.find(" \u{b7} ").is_empty(), "no dot with nothing after it");
    }
}

/// A page that is open and asked for again (its row in Your Library, the title in the player) opens at the chapter again, and
/// goes on following the book.
#[test]
fn a_page_asked_for_twice_opens_at_the_chapter() {
    for route in [Route::Book(HUNDRED.into()), Route::Queue] {
        let mut r = Reader::new(WIDE);
        r.say(book_msg(Bk::Play(HUNDRED.into(), None)));
        r.answers();
        r.go(route.clone());
        r.go(route.clone());
        assert!(r.in_view(0.0, "Evening 73").is_some(), "{route:?}");
        r.say(Message::Seek(80.0 * 600.0 + 1.0));
        r.answers();
        assert!(r.in_view(0.0, "Evening 81").is_some(), "{route:?} after a jump");
    }
}

/// A question in Settings that opens under the last row on screen comes into view.
#[test]
fn a_form_that_opens_in_settings_is_in_view() {
    let mut r = Reader::new(Size::new(1280.0, 720.0));
    let _ = r.d.app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(serde_json::json!({"scope": "owner", "account": "owner", "username": "tester", "role": "owner", "history_encrypted": false})).unwrap())));
    r.go(Route::Settings);
    r.say(book_msg(Bk::Account(Ok(serde_json::from_value(serde_json::json!({"state": "off", "username": null, "ready": true, "can_choose": true, "url": null})).unwrap()))));
    r.answers();
    r.d.move_to(Point::new(800.0, 400.0));
    // Until this row is the last one on screen.
    let last = |r: &mut Reader, what: &str| {
        r.d.wheel(0.0, 9999.0);
        for _ in 0..100 {
            if r.in_view(300.0, what).is_some() {
                return;
            }
            r.d.wheel(0.0, -20.0);
        }
        panic!("no {what}");
    };
    last(&mut r, "Connect");
    r.press_in_view("Connect");
    for what in ["Address", "Username", "Password", "Cancel", "Sign in"] {
        assert!(r.in_view(300.0, what).is_some(), "{what} is out of view");
    }
    r.say(book_msg(Bk::Ask(false)));
    last(&mut r, "Encrypt my listening history");
    r.say(Message::LockAsk(Some(true)));
    r.answers();
    for what in ["Your other devices are signed out.", "Cancel", "Encrypt"] {
        assert!(r.in_view(300.0, what).is_some(), "{what} is out of view");
    }
}

/// Their Audiobookshelf sign-in ended: trying again can't help, signing in does.
#[test]
fn a_page_whose_sign_in_has_ended_leads_to_settings() {
    for page in [Route::Book(ENDED.into()), Route::Podcast(ENDED.into())] {
        let mut r = Reader::new(WIDE);
        r.go(page.clone());
        assert_eq!(r.d.find("Sign in to Audiobookshelf again in Settings").len(), 1);
        assert!(r.d.find("Retry").is_empty(), "{page:?}");
        r.press("Open Settings");
        assert_eq!(r.d.app.route, Route::Settings);
    }
    // Any other fault: Retry.
    let mut r = Reader::new(WIDE);
    r.go(Route::Book("nowhere".into()));
    assert_eq!((r.d.find("Retry").len(), r.d.find("Open Settings").len()), (1, 0));
}

/// The seconds in the two round arrows touch neither the arrowhead nor the ring.
#[test]
fn the_seconds_stand_clear_of_their_arrow() {
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    r.say(Message::TogglePlay);
    for size in [WIDE, Size::new(390.0, 844.0)] {
        r.resize(size);
        for route in [Route::Book(TIME_MACHINE.into()), Route::NowPlaying] {
            r.go(route.clone());
            for (glyph, secs, back) in [(th::icon::UNDO, "15", true), (th::icon::REFRESH, "30", false)] {
                let Some(ring) = r.d.find(&glyph.to_string()).first().copied() else {
                    assert!(back && size != WIDE, "{glyph} on {route:?}"); // the small player has only the way forward
                    continue;
                };
                let text = r.d.find(secs)[0];
                // In shares of the arrow's own box, measured from its middle; the arrowhead on the left, as on "back".
                let g = ring.width;
                let side = if back { 1.0 } else { -1.0 };
                let (x, y) = ((text.center_x() - ring.center_x()) * side / g, (text.center_y() - ring.center_y()) / g);
                let (half, cap) = (text.width / 2.0 / g, text.height * 0.71 / 2.0 / g);
                // The foot of the arrowhead ends 0.06 above the middle, the ring's inside is 0.31 away from it.
                assert!(y - cap > -0.05, "{secs} on {route:?} at {size:?} runs into the arrowhead: {}", y - cap);
                for (cx, cy) in [(x - half, y + cap), (x + half, y + cap)] {
                    assert!(cx.hypot(cy) < 0.31, "{secs} touches the ring: {cx} {cy}");
                }
                assert!(text.height >= 9.0, "{secs} is {} px", text.height);
            }
            r.say(Message::Back);
        }
    }
}

#[test]
fn a_book_is_no_song_to_the_server_or_to_friends() {
    let mut r = Reader::at_book(WIDE);
    r.d.app.social.friends = Load::Ready(serde_json::from_value(serde_json::json!({"friends": [], "sharing": {"server": true, "backrooms": false}, "people": 1, "backrooms": "not_linked"})).unwrap());
    r.asked.lock().unwrap().clear();
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    r.answers();
    r.listen(20.0);
    // "Like what plays", by its key and from the command pane: there is no song to like.
    r.say(press("l", Modifiers::COMMAND));
    r.say(Message::Like(r.d.app.current_track().unwrap().clone()));
    assert!(!palette::items(&r.d.app).contains(&PItem::Queued(0)));
    r.answers();
    let friends = "POST /api/social/now"; // only that a book plays: nobody sees which (`Listening` in social/listening.py)
    for a in r.asked.lock().unwrap().iter() {
        assert!(a.contains("/api/books/") || (a.starts_with(friends) && a.contains(r#""now":null"#)), "{a}");
    }
    // A jam plays music: neither starts one with a book, nor a book in one.
    r.say(so(crate::social::Msg::Start));
    assert!(toast_is(&r.d.app, "Jams play music. Play a song first") && !r.d.app.social.busy);
    r.say(so(crate::social::Msg::Entered(false, Ok(jam_state(1, 0, false, 0.0)))));
    r.d.settle();
    assert!(r.d.app.book_on().is_none(), "the jam's song took the player");
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), None)));
    assert!(toast_is(&r.d.app, "Leave the jam first. Jams play music") && r.d.app.book_on().is_none());
}

#[test]
fn the_sleep_timer_stops_at_the_end_of_the_chapter() {
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), Some(200.0))));
    r.answers();
    r.say(Message::SleepMenu(true));
    r.d.settle();
    r.press("End of this chapter");
    assert!(toast_is(&r.d.app, "Stopping when this chapter ends"));
    r.listen(10.0);
    assert!(!r.d.app.audio_playing() && r.d.app.sleep.is_none());
    assert!((r.d.app.position() - 205.0).abs() < 0.5, "{}", r.d.app.position());
    // Play goes on from there, not to another song.
    r.say(Message::TogglePlay);
    assert!(r.d.app.audio_playing() && r.d.app.book_on().is_some());
    // A timed one fades and stops as it does for a song.
    r.d.app.sleep = Some(Timer::At(SystemTime::now() - Duration::from_millis(1)));
    r.listen(0.25);
    assert!(!r.d.app.audio_playing() && r.d.app.sleep.is_none());
    // An episode without chapters stops at its own end.
    r.say(book_msg(Bk::Play(format!("{NIGHT_SIGNALS}.e2"), None)));
    r.answers();
    assert_eq!(r.d.app.played_unit(), "episode");
    r.say(Message::Enqueue(song("after", "c"), false));
    r.say(Message::SleepTimer(Some(Sleep::EndOfSong)));
    r.d.calls.borrow_mut().finished = true;
    r.say(Message::Tick(Instant::now()));
    assert!(!r.d.app.audio_playing() && r.d.app.book_on().is_some(), "what is queued waits");
}

/// The next file of a book follows by itself, and a sound that breaks off goes on from the same second.
#[test]
fn a_book_goes_on_through_its_files_and_after_a_broken_line() {
    let mut r = Reader::at_book(WIDE);
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), Some(280.0))));
    r.answers();
    r.listen(4.0);
    r.d.calls.borrow_mut().finished = true;
    r.say(Message::Tick(Instant::now()));
    assert_eq!(r.loaded(), (format!("{TIME_MACHINE}/audio/1"), 0.0));
    assert!(r.d.app.audio_playing());
    r.listen(20.0);
    assert_eq!(r.d.app.position(), 305.0);
    // Audiobookshelf stops sending (this server still answers): it says so, and Retry goes on from the same second.
    let broke = |r: &mut Reader| {
        r.d.calls.borrow_mut().error = Some("stream error: 502".into());
        r.d.calls.borrow_mut().finished = true;
        r.say(Message::Tick(Instant::now()));
        r.say(Message::Tick(Instant::now()));
    };
    let n = r.d.calls.borrow().books.len();
    broke(&mut r);
    assert!(!r.d.app.audio_playing());
    r.answers();
    assert!(toast_is(&r.d.app, "The Time Machine didn't play. Audiobookshelf didn't send it, or Tapedeck can't play that kind of file."));
    assert_eq!(r.d.calls.borrow().books.len(), n, "not the next file, nor over and over");
    r.press("Retry");
    assert_eq!((r.loaded(), r.d.app.audio_playing()), ((format!("{TIME_MACHINE}/audio/1"), 20.0), true));
    // A jump while it is broken loads it at the new place, playing as it was. So does a chapter.
    broke(&mut r);
    r.answers();
    r.say(Message::Next);
    assert_eq!((r.loaded().1, r.d.app.audio_playing()), (50.0, true));
    broke(&mut r);
    r.answers();
    r.say(book_msg(Bk::Play(TIME_MACHINE.into(), Some(500.0))));
    assert_eq!((r.loaded().1, r.d.app.audio_playing()), (215.0, true));
    r.say(Message::Seek(335.0));
    // This whole server is gone: the banner says so, and when it is back the book goes on by itself.
    r.d.calls.borrow_mut().error = Some("stream error: refused".into());
    r.say(Message::Tick(Instant::now()));
    r.d.kept = Some(Vec::new());
    r.say(book_msg(Bk::Checked(TIME_MACHINE.into(), Err("network: refused".into()))));
    assert!(r.d.app.offline.is_some() && !r.d.app.audio_playing());
    r.say(Message::HealthChecked(Ok(Health { ok: true, name: "tapedeck".into(), version: None, features: Vec::new() })));
    assert_eq!((r.loaded().1, r.d.app.audio_playing(), r.d.app.position()), (50.0, true, 335.0));
}

#[test]
fn a_show_lists_its_episodes_and_goes_on_with_the_one_begun() {
    let mut r = Reader::new(WIDE);
    r.say(Message::Go(Route::Podcast(NIGHT_SIGNALS.into())));
    r.answers();
    for (what, n) in [("Dec 7, 2026", 1), ("Nov 16, 2026 \u{b7} 1 min left", 1), ("Nov 2, 2026", 1), ("3 episodes", 1)] {
        assert_eq!(r.d.find(what).len(), n, "{what}");
    }
    r.say(Message::PagePlay);
    r.answers();
    assert_eq!(r.loaded(), (format!("{NIGHT_SIGNALS}.e2/audio/0"), 50.8));
    assert!(r.d.app.page_plays() && r.d.app.book_line(r.d.app.book_on().unwrap()) == "Night Signals");
    r.say(Message::PagePlay);
    assert!(!r.d.app.audio_playing(), "the page's button pauses it");
    // One never begun starts at its beginning, and is one they are in the middle of from then on.
    r.press("The first broadcast");
    assert_eq!(r.loaded(), (format!("{NIGHT_SIGNALS}.e1/audio/0"), 0.0));
    r.listen(30.0);
    assert!(r.d.app.books.shelves.going().iter().any(|e| e.id.ends_with(".e1")));
}

#[test]
fn audiobookshelf_is_connected_and_left_in_settings() {
    let mut r = Reader::new(Size::new(1440.0, 1900.0));
    let account = |state: &str, choose: bool| -> tapedeck_core::BookAccount {
        serde_json::from_value(serde_json::json!({"state": state, "username": if state == "off" { None } else { Some("sara") }, "ready": true, "can_choose": choose, "url": if choose { Some("http://nas:13378") } else { None }})).unwrap()
    };
    r.d.app.route = Route::Settings;
    for (state, line, press) in [("on", "Signed in as sara. Everything there is in Your Library, and your place stays the same in every app", "Disconnect"), ("expired", "Audiobookshelf signed Tapedeck out. Sign in again to go on listening", "Sign in"), ("off", "Play the audiobooks and podcasts on your own Audiobookshelf server here, from where its apps left off", "Connect")] {
        r.say(book_msg(Bk::Account(Ok(account(state, false)))));
        r.d.settle();
        assert_eq!((r.d.find("Audiobooks and podcasts").len(), r.d.find(line).len(), r.d.find(press).len()), (1, 1, 1), "{state}");
    }
    // Only those who may choose the address are asked for it.
    r.press("Connect");
    assert!(r.d.find("Address").is_empty() && r.d.find("Username").len() == 1);
    r.press("Cancel");
    r.say(book_msg(Bk::Account(Ok(account("off", true)))));
    r.d.settle();
    r.press("Connect");
    assert_eq!(r.d.find("Address").len(), 1);
    r.say(book_msg(Bk::Username("sara".into())));
    let typed = Bk::Password(crate::admin::Secret("hunter22".into()));
    assert!(!format!("{typed:?}").contains("hunter22"), "never in a log");
    r.say(book_msg(typed));
    r.d.settle();
    r.asked.lock().unwrap().clear();
    r.d.kept = Some(Vec::new());
    let go = r.d.at_text("Sign in");
    r.d.click(go);
    let f = r.d.app.books.form.as_ref().unwrap();
    assert!(f.busy && f.password.is_empty(), "the password went with the request and is nowhere else");
    r.answers();
    assert_eq!(r.asked.lock().unwrap()[0], r#"PUT /api/audiobookshelf {"password":"hunter22","url":"http://nas:13378","username":"sara"}"#);
    assert!(r.d.app.books.form.is_none() && r.d.app.books.shelves.state == BookState::On);
    // The server's own words when it does not work.
    r.say(book_msg(Bk::Account(Ok(account("off", false)))));
    r.say(book_msg(Bk::Ask(true)));
    r.say(book_msg(Bk::SignedIn(Err("Audiobookshelf says that username or password is wrong".into()))));
    r.d.settle();
    assert_eq!(r.d.find("Audiobookshelf says that username or password is wrong").len(), 1);
    // Half typed and left: it does not wait there.
    r.say(book_msg(Bk::Password(crate::admin::Secret("half".into()))));
    r.say(Message::Go(Route::Likes));
    assert!(r.d.app.books.form.is_none());
    // Disconnect asks once.
    r.say(Message::Go(Route::Settings));
    r.answers();
    r.asked.lock().unwrap().clear();
    r.press("Disconnect");
    assert!(r.asked.lock().unwrap().is_empty());
    r.press("Click again to disconnect");
    assert_eq!(r.asked.lock().unwrap()[0], "DELETE /api/audiobookshelf");
}

/// The chosen speed is this person's habit: it is there the next time.
#[test]
fn the_speed_is_remembered() {
    let store = Store { book_speed: Rc::new(RefCell::new(Some(1.75))), ..Default::default() };
    let saved = store.book_speed.clone();
    let (mut app, calls) = test_app_with(store);
    assert_eq!((app.books.player.rate(), calls.borrow().speed), (1.75, None));
    let _ = app.update(book_msg(Bk::Speed(1.2)));
    assert_eq!(*saved.borrow(), Some(1.2));
    assert_eq!(calls.borrow().speed, None, "nothing that plays now is a book");
}

/// A cover for the pictures: a colour, a disc, and a band for the title.
fn drawn(bg: [u8; 3], ink: [u8; 3]) -> iced::widget::image::Handle {
    let d = 416i32;
    let px = (0..d * d).flat_map(|i| {
        let (x, y) = (i % d, i / d);
        let on = y > 270 || (x - 208).pow(2) + (y - 145).pow(2) < 78 * 78;
        let c = if on { ink } else { bg };
        [c[0], c[1], c[2], 255]
    });
    iced::widget::image::Handle::from_rgba(d as u32, d as u32, px.collect::<Vec<u8>>())
}

/// Every page and panel of a book at three sizes, for looking at (`TAPEDECK_DRIVE_SHOTS=<folder>`). It also has to come
/// to rest on each of them.
#[test]
fn every_page_of_a_book_is_drawn_and_comes_to_rest() {
    for size in [WIDE, Size::new(1280.0, 720.0), Size::new(390.0, 844.0)] {
        let mut r = Reader::new(size);
        let colours = [(TIME_MACHINE, [122, 58, 18], [217, 140, 61]), ("5e2383b2", [28, 84, 112], [84, 168, 164]), ("7bfbf60a", [18, 38, 72], [62, 112, 176]), (NIGHT_SIGNALS, [28, 20, 66], [143, 124, 255])];
        for (id, bg, ink) in colours {
            for px in [PX_SMALL, PX_SHELF, PX_LARGE] {
                r.d.app.covers.arrived((format!("/api/books/{id}/cover?v=1"), px), Ok(drawn(bg, ink)));
            }
        }
        let _ = r.d.app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(serde_json::json!({"scope": "owner", "account": "owner", "username": "tester", "role": "owner"})).unwrap())));
        let shot = |r: &mut Reader, name: &str| {
            assert!(r.d.settle() < 60, "{name} at {size:?}");
            r.d.shot(&format!("{}x{}-{name}", size.width, size.height));
        };
        let narrow = size.width < 760.0;
        if narrow {
            r.say(Message::Go(Route::Collection));
        }
        shot(&mut r, "01-library");
        r.say(Message::SideFilter(SideFilter::Books));
        shot(&mut r, "02-library-audiobooks");
        r.say(Message::Go(Route::Book(TIME_MACHINE.into())));
        r.answers();
        shot(&mut r, "03-book");
        r.say(Message::Go(Route::Podcast(NIGHT_SIGNALS.into())));
        r.answers();
        r.d.app.side_filter = SideFilter::Podcasts;
        shot(&mut r, "04-show");
        r.say(Message::Go(Route::Book(TIME_MACHINE.into())));
        r.say(book_msg(Bk::Play(TIME_MACHINE.into(), Some(224.0))));
        r.answers();
        r.say(book_msg(Bk::Speed(1.5)));
        r.d.app.side_filter = SideFilter::Books;
        // Bars move while it plays, so it is at rest when it is paused.
        r.say(Message::TogglePlay);
        shot(&mut r, "05-playing");
        if !narrow {
            r.say(Message::ShowRight(RightPanel::Queue));
            shot(&mut r, "06-queue-panel");
            r.say(Message::ShowRight(RightPanel::NowPlaying));
            shot(&mut r, "07-now-panel");
            r.press("speed");
            shot(&mut r, "08-speed");
            r.say(book_msg(Bk::SpeedMenu(false)));
            r.say(Message::SleepMenu(true));
            shot(&mut r, "09-sleep");
            r.say(Message::ToggleColumn);
        }
        r.say(Message::Go(Route::Queue));
        shot(&mut r, "10-queue-page");
        r.say(Message::Enqueue(song("A song after it", "none"), false));
        shot(&mut r, "11-queue-page-with-a-song");
        r.say(Message::Go(Route::NowPlaying));
        shot(&mut r, "12-full-screen");
        r.say(book_msg(Bk::Play("7bfbf60a".into(), Some(3729.0))));
        r.answers();
        r.say(Message::TogglePlay);
        shot(&mut r, "13-full-screen-three-hours");
        r.say(Message::Go(Route::Book("5e2383b2".into())));
        r.answers();
        shot(&mut r, "14-long-title");
        r.say(Message::Go(Route::Settings));
        r.say(book_msg(Bk::Account(Ok(serde_json::from_value(serde_json::json!({"state": "off", "username": null, "ready": true, "can_choose": true, "url": null})).unwrap()))));
        r.d.move_to(Point::new(size.width * 0.6, size.height * 0.5));
        for _ in 0..if narrow { 14 } else { 10 } {
            r.d.wheel(0.0, -60.0);
        }
        shot(&mut r, "15-settings-off");
        r.say(book_msg(Bk::Ask(true)));
        r.say(book_msg(Bk::Url("http://nas:13378".into())));
        r.say(book_msg(Bk::Username("sara".into())));
        r.say(book_msg(Bk::SignedIn(Err("Audiobookshelf says that username or password is wrong".into()))));
        shot(&mut r, "16-settings-wrong");
        r.say(book_msg(Bk::Ask(false)));
        for state in ["expired", "on"] {
            r.say(book_msg(Bk::Account(Ok(serde_json::from_value(serde_json::json!({"state": state, "username": "sara", "ready": true, "can_choose": true, "url": null})).unwrap()))));
            shot(&mut r, &format!("17-settings-{state}"));
        }
        r.say(book_msg(Bk::Shelves(Ok(tapedeck_core::Shelves { state: BookState::Expired, ..Default::default() }))));
        r.say(Message::SideFilter(SideFilter::Books));
        if narrow {
            r.say(Message::Go(Route::Collection));
        }
        shot(&mut r, "18-library-expired");
    }
}

/// The pages the reviews changed, with a hundred chapters, long names, a narrator and an ended sign-in, and an album and
/// a playlist beside them, whose band is the same (`TAPEDECK_DRIVE_SHOTS=<folder>`).
#[test]
fn the_pages_of_hard_books_are_drawn() {
    for size in [WIDE, Size::new(1280.0, 720.0), Size::new(1024.0, 700.0), Size::new(390.0, 844.0)] {
        let mut r = Reader::new(size);
        for px in [PX_SMALL, PX_SHELF, PX_LARGE] {
            r.d.app.covers.arrived((format!("/api/books/{TIME_MACHINE}/cover?v=1"), px), Ok(drawn([122, 58, 18], [217, 140, 61])));
        }
        let _ = r.d.app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(serde_json::json!({"scope": "owner", "account": "owner", "username": "tester", "role": "owner", "history_encrypted": false})).unwrap())));
        let shot = |r: &mut Reader, name: &str| {
            r.answers();
            r.d.move_to(Point::new(2.0, 2.0));
            assert!(r.d.settle() < 60, "{name} at {size:?}");
            r.d.shot(&format!("after-{}x{}-{name}", size.width, size.height));
        };
        let up = |r: &mut Reader| {
            r.d.move_to(Point::new(size.width / 2.0, 400.0));
            for _ in 0..90 {
                r.d.wheel(0.0, 60.0);
            }
        };
        let (wide, panel) = (size.width >= 760.0, size.width >= th::COLLAPSE_BELOW);
        for (name, title, n) in [("album", "Rooms by the Sea", 9), ("album-two-lines", "Slow Weather for the Northern Towns", 9)] {
            r.say(Message::Go(Route::Album(name.into())));
            let tracks = (0..n).map(|i| Track { duration: Some(200 + i), ..song(&format!("Song {i}"), "none") }).collect();
            r.say(Message::AlbumLoaded(0, Ok(Album { album_id: name.into(), title: title.into(), year: Some("2019".into()), artists: vec!["Ada Lind".into()], cover: None, tracks })));
            shot(&mut r, name);
        }
        r.go(Route::Book(HUNDRED.into()));
        shot(&mut r, "page-stopped");
        r.go(Route::Book(NARRATED.into()));
        up(&mut r);
        shot(&mut r, "page-narrator");
        r.go(Route::Book(LONG.into()));
        up(&mut r);
        shot(&mut r, "page-long-title");
        r.go(Route::Book(HUNDRED.into()));
        r.say(book_msg(Bk::Play(HUNDRED.into(), None)));
        r.answers();
        // Bars move while it plays.
        r.say(Message::TogglePlay);
        shot(&mut r, "page-playing");
        if panel {
            r.say(Message::ShowRight(RightPanel::Queue));
            shot(&mut r, "panel-queue");
            r.say(Message::ShowRight(RightPanel::NowPlaying));
            shot(&mut r, "panel-now");
            r.go(Route::Book(LONG.into()));
            up(&mut r);
            shot(&mut r, "page-long-title-with-panel");
            r.say(Message::ToggleColumn);
        }
        r.go(Route::Queue);
        shot(&mut r, "queue");
        r.go(Route::NowPlaying);
        shot(&mut r, "player");
        r.go(Route::Book(ENDED.into()));
        shot(&mut r, "page-sign-in-ended");
        r.go(Route::Settings);
        r.say(book_msg(Bk::Account(Ok(serde_json::from_value(serde_json::json!({"state": "off", "username": null, "ready": true, "can_choose": true, "url": null})).unwrap()))));
        r.answers();
        r.d.move_to(Point::new(size.width * 0.6, 400.0));
        for (what, ask) in [("Audiobookshelf", book_msg(Bk::Ask(true))), ("Encrypt my listening history", Message::LockAsk(Some(true)))] {
            for _ in 0..100 {
                if r.in_view(if wide { 300.0 } else { 0.0 }, what).is_some() {
                    break;
                }
                r.d.wheel(0.0, -20.0);
            }
            r.say(ask);
            shot(&mut r, if what == "Audiobookshelf" { "form" } else { "password" });
            r.say(book_msg(Bk::Ask(false)));
        }
    }
}
