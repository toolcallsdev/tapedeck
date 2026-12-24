//! Audiobooks and podcasts: what this app knows of the person's Audiobookshelf, the pages of a book and a show, and how
//! a book plays in the one player. One module with one way in (`Msg`), like `social`. While a book plays, every player
//! button and the tick go through here (`App::book_takes`, `App::book_tick`), so the controls, the media keys and the
//! system's panel need no second version. How a book plays is `tapedeck_core::books`, the web player's rules.

use crate::admin::Secret;
use crate::app::{App, Load, Message, RightPanel, Route, SideFilter, SIGNED_OUT, signed_out, sleep};
use crate::covers::{PX_LARGE, PX_SHELF};
use crate::sleep::Timer;
use crate::theme as th;
use crate::view::books::{ON_PAGE, ON_PANEL, ON_PLAYER, list_of};
use crate::widgets::{Reveal, reveal};
use iced::Task;
use iced::widget::{Id, operation};
use std::collections::HashMap;
use std::time::Duration;
use tapedeck_core::books::{Do, End, Place};
use tapedeck_core::{Book, BookAccount, BookPlayer, BookState, Effect, Error, Health, Queue, Shelves, Show, Track};

/// The two buttons beside Play jump in a book: back is shorter, to hear a sentence again.
pub const BACK: f64 = -15.0;
pub const FORWARD: f64 = 30.0;
pub const SPEEDS: [f32; 6] = [0.8, 1.0, 1.2, 1.5, 1.75, 2.0];
/// A place the server did not take is sent again after this long.
const AGAIN: Duration = Duration::from_secs(20);
/// Two places nearer than this are the same one: servers and apps round.
const SAME: f64 = 2.0;

/// The question "with which Audiobookshelf name?" under its row in Settings.
#[derive(Default)]
pub struct Form {
    /// The address, for those who may choose it.
    pub url: Option<String>,
    pub username: String,
    pub password: String,
    pub busy: bool,
    pub error: Option<String>,
}

/// The sound broke off. Play loads it again from the same second.
struct Trouble {
    playing: bool,
    /// This server does not answer either: it goes on by itself when the server is back.
    offline: bool,
}

/// One report of a place to the server. `n` counts them, and stays the same for one that is sent again (`again`): it is
/// as old as it was.
#[derive(Debug, Clone)]
pub struct Report {
    pub id: String,
    pub at: f64,
    pub listened: f64,
    pub n: u64,
    again: bool,
    /// Whether another app has gone on was not known when it was made: it is only told after asking.
    unsure: bool,
}

/// The question whether another app has gone on with the book that plays. Nothing is told until it has an answer.
struct Check {
    n: u64,
    id: String,
    /// How often someone had jumped by then: a jump made since is what they want.
    moves: u32,
    /// `Books::sends` when the server was asked. `None`: it waits for a report under way.
    asked: Option<u64>,
}

/// What the server knows of the place in a book.
#[derive(Default)]
struct Known {
    /// The last place it took from here or gave us: only one that differs from it is another app's.
    at: f64,
    /// It gave us that just now, for the Play that is about to happen.
    fresh: bool,
    /// The last report it took.
    taken: u64,
    /// Reports up to this one are older than a place another app made: one that fails is not sent again.
    over: u64,
}

/// Which list of chapters is on a surface: the page or the panel it is in, whether that is the phone layout's, and the book.
type List = (Option<Route>, Option<RightPanel>, bool, String);

/// A list of chapters on screen.
struct Listed {
    list: List,
    /// The chapter it shows: the one that plays, or where they stopped.
    chapter: Option<usize>,
    /// Where it was scrolled to for that. It stands elsewhere: someone scrolled it by hand.
    put: Option<f32>,
}

#[derive(Default)]
pub struct Books {
    pub player: BookPlayer,
    pub shelves: Shelves,
    /// The row in Settings. Failed: this server is older, or this is an agent, and there is no row.
    pub account: Load<BookAccount>,
    pub page: Load<Book>,
    pub show: Load<Show>,
    /// That page did not come because their sign-in to Audiobookshelf has ended.
    pub ended: bool,
    /// The lists of chapters on the page, in the right panel and in the full player.
    listed: [Option<Listed>; 3],
    pub form: Option<Form>,
    /// Disconnect was pressed once.
    pub confirm: bool,
    pub speed_menu: bool,
    was_playing: bool,
    /// How often someone had jumped (`BookPlayer::moves`) when it was paused, or when the server took a jump made since.
    left: u32,
    trouble: Option<Trouble>,
    known: HashMap<String, Known>,
    reports: u64,
    /// Reports up to this one were another Audiobookshelf name's: what the server says to them is no news here.
    others: u64,
    /// The reports under way: book and number.
    telling: Vec<(String, u64)>,
    /// How many reports went out, with those sent again.
    sends: u64,
    check: Option<Check>,
    checks: u64,
    /// How often a book was asked for to play it.
    asks: u64,
    /// How far the queue has moved on by itself.
    moved_on: isize,
    /// The last place the server did not take. It is sent again, also after the book gave way to a song.
    pub unsent: Option<Report>,
}

/// One press of Play on a book: which one, and what was in the queue.
type Press = (u64, u64, Option<isize>);

#[derive(Debug, Clone)]
pub enum Msg {
    /// An answer asked for in session `.0`: dropped when someone else has signed in since.
    For(u64, Box<Msg>),
    /// The window came to the front: another app may have gone on with a book.
    Refresh,
    Shelves(Result<Shelves, String>),
    Page(String, Result<Box<Book>, (u16, String)>),
    Show(String, Result<Show, (u16, String)>),
    /// The list of chapters on surface `.0` is scrolled to `.1` for the chapter it shows.
    Listed(u8, f32),
    /// Play this one from a second of it, or (`None`) from where they stopped, in whichever app that was.
    Play(String, Option<f64>),
    /// The answer to that, for the press it belongs to (`App::book_press`).
    Fetched(Press, Option<f64>, Result<Box<Book>, String>),
    /// Where the server says they are in the book that plays on here, for question `.0` (`Check`); and time to ask it again.
    Caught(u64, Result<Box<Book>, (u16, String)>),
    Recheck(u64),
    /// What the server said to a place: its status and words when it refused.
    Kept(Report, Result<(), (u16, String)>),
    /// Time to send the place of report `.0` again; and the server's own place, asked for first.
    Again(u64),
    Asked(u64, Result<Box<Book>, (u16, String)>),
    /// Whether this server answers, after the sound of this book broke off.
    Checked(String, Result<Health, String>),
    Speed(f32),
    SpeedMenu(bool),
    // Settings
    Account(Result<BookAccount, String>),
    Ask(bool),
    Url(String),
    Username(String),
    Password(Secret),
    SignIn,
    SignedIn(Result<BookAccount, String>),
    Disconnect,
    Disconnected(Result<BookAccount, String>),
}

fn words<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}
/// The status and the words of a refusal (0: it did not come from the server).
fn refused(e: Error) -> (u16, String) {
    let code = match e {
        Error::NotFound => 404,
        Error::Said(code, _) => code,
        _ => 0,
    };
    (code, e.to_string())
}
pub(crate) fn go(m: Msg) -> Message {
    Message::Books(Box::new(m))
}
fn back(session: u64, m: Msg) -> Message {
    go(Msg::For(session, Box::new(m)))
}
pub(crate) fn form_id() -> Id {
    Id::new("book-form")
}
pub(crate) fn url_id() -> Id {
    Id::new("book-url")
}
pub(crate) fn username_id() -> Id {
    Id::new("book-username")
}
pub(crate) fn password_id() -> Id {
    Id::new("book-password")
}

/// The page of a book, or of the show an episode belongs to.
pub fn page_of(b: &Book) -> Route {
    match &b.show {
        Some(s) => Route::Podcast(s.id.clone()),
        None => Route::Book(b.id.clone()),
    }
}

#[cfg(test)]
impl Books {
    /// The question that has no answer yet.
    pub(crate) fn asking(&self) -> Option<u64> {
        self.check.as_ref().map(|q| q.n)
    }
}

impl App {
    pub(crate) fn books_load(&self) -> Task<Message> {
        let (s, c) = (self.session(), self.client().clone());
        Task::perform(async move { c.books().await.map_err(words) }, move |r| back(s, Msg::Shelves(r)))
    }

    pub(crate) fn book_account_load(&self) -> Task<Message> {
        let (s, c) = (self.session(), self.client().clone());
        Task::perform(async move { c.book_account().await.map_err(words) }, move |r| back(s, Msg::Account(r)))
    }

    pub(crate) fn book_enter(&mut self, id: String) -> Task<Message> {
        if self.books.page.ready().is_none_or(|b| b.id != id) {
            self.books.page = Load::Loading;
        }
        let (s, c, of) = (self.session(), self.client().clone(), id.clone());
        Task::perform(async move { c.book(&id).await.map(Box::new).map_err(refused) }, move |r| back(s, Msg::Page(of.clone(), r)))
    }

    pub(crate) fn show_enter(&mut self, id: String) -> Task<Message> {
        if self.books.show.ready().is_none_or(|x| x.id != id) {
            self.books.show = Load::Loading;
        }
        let (s, c, of) = (self.session(), self.client().clone(), id.clone());
        Task::perform(async move { c.podcast(&id).await.map_err(refused) }, move |r| back(s, Msg::Show(of.clone(), r)))
    }

    // ------------------------------------------------------------ what the views ask

    /// The book the player holds, playing or paused.
    pub(crate) fn book_on(&self) -> Option<&Book> {
        self.books.player.book()
    }

    /// The chapter that plays, when this book does.
    pub fn book_chapter(&self, b: &Book) -> Option<String> {
        self.books.player.chapter().filter(|_| self.books.player.plays(&b.id)).map(|(_, c)| c.title.clone())
    }

    /// What stands under the title while a book plays: its chapter, then who wrote it.
    pub fn book_line(&self, b: &Book) -> String {
        [self.book_chapter(b), b.author.clone()].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{b7} ")
    }

    /// What "the end of this …" is for the sleep timer.
    pub(crate) fn played_unit(&self) -> &'static str {
        match self.book_on() {
            None => "song",
            Some(_) if self.books.player.chapter().is_some() => "chapter",
            Some(b) if b.show.is_some() => "episode",
            Some(_) => "book",
        }
    }

    /// The open page is the page of what plays.
    pub(crate) fn book_page_plays(&self) -> bool {
        match &self.route {
            Route::Book(id) => self.books.player.plays(id),
            Route::Podcast(id) => self.book_on().and_then(|b| b.show.as_ref()).is_some_and(|s| s.id == *id),
            _ => false,
        }
    }

    /// The page's big button.
    pub(crate) fn book_page_play(&mut self) -> Task<Message> {
        if self.book_page_plays() {
            return self.update(Message::TogglePlay);
        }
        let id = match &self.route {
            Route::Book(id) => Some(id.clone()),
            _ => self.books.show.ready().and_then(Show::next).map(|e| e.id.clone()),
        };
        id.map_or_else(Task::none, |id| self.update(go(Msg::Play(id, None))))
    }

    /// The speed a book plays at, for the system's media panel (a song: as recorded).
    pub fn play_rate(&self) -> f32 {
        if self.books.player.on() { self.books.player.rate() } else { 1.0 }
    }

    /// The places the server does not have yet (book, second, listened): for sign-out and the moment the app quits.
    pub fn untold_places(&self) -> Vec<(String, f64, f64)> {
        let mut all: Vec<_> = self.books.unsent.iter().filter(|u| !u.unsure).map(|u| (u.id.clone(), u.at, u.listened)).collect();
        if let (Some(b), Some((at, listened))) = (self.book_on(), self.books.player.untold()) {
            let before = all.pop_if(|u| u.0 == b.id).map_or(0.0, |u| u.2);
            all.push((b.id.clone(), at, listened + before));
        }
        all
    }

    // ------------------------------------------------------------ playing

    /// Do what the book's player asks of the sound and the server.
    fn book_do(&mut self, all: Vec<Do>) -> Task<Message> {
        let Some(b) = self.book_on().filter(|_| !all.is_empty()).cloned() else { return Task::none() };
        self.book_do_of(&b, all, false)
    }

    fn book_do_of(&mut self, b: &Book, all: Vec<Do>, unsure: bool) -> Task<Message> {
        let mut tasks = Vec::new();
        for d in all {
            match d {
                Do::Load { file, at, play } => {
                    self.books.trouble = None;
                    self.audio.load_at(&self.client.book_audio_url(&b.id, file), at);
                    if !play {
                        self.audio.pause();
                    }
                }
                Do::Seek(to) => self.audio.seek(to),
                Do::Speed(r) => self.audio.set_speed(r),
                Do::Pause => self.audio.pause(),
                Do::Save { at, listened } => tasks.push(self.keep_place(b, at, listened, unsure)),
            }
        }
        if self.books.player.on() {
            self.position = self.books.player.at();
        }
        Task::batch(tasks)
    }

    /// Something else is about to play: the book's place is told, and it lets go of the player.
    pub(crate) fn book_leave(&mut self) -> Task<Message> {
        let Some(b) = self.book_on().cloned() else { return Task::none() };
        self.books.trouble = None;
        self.books.speed_menu = false;
        let moves = self.books.player.moves();
        let unsure = self.books.check.take().is_some_and(|c| c.moves == moves);
        let all = self.books.player.leave();
        self.book_do_of(&b, all, unsure)
    }

    /// Open the queue's current book. The caller has let go of what played before.
    pub(crate) fn book_open(&mut self, play: bool) -> Task<Message> {
        let Some(b) = self.current_track().and_then(|t| t.book.as_deref()).cloned() else { return Task::none() };
        let (id, at) = (b.id.clone(), b.start());
        let all = self.books.player.open(b, at, play);
        let opened = self.book_do(all);
        self.books.was_playing = self.audio.is_playing();
        self.books.left = self.books.player.moves(); // jumps from before it was opened say nothing about it now
        // Back to it in the queue: another app may have gone on with it since.
        self.books.check = None;
        let fresh = self.books.known.get_mut(&id).is_some_and(|k| std::mem::take(&mut k.fresh));
        let newer = if fresh { Task::none() } else { self.book_catch_up() };
        Task::batch([opened, newer])
    }

    /// Play on a book that was left here. Another app may have gone on with it since, so the server is asked, and the book
    /// moves to the newer place. It plays at once all the same.
    fn book_catch_up(&mut self) -> Task<Message> {
        let Some(id) = self.book_on().map(|b| b.id.clone()) else { return Task::none() };
        self.books.player.hold(true);
        // Not answered since an earlier Play: a jump made after that one counts.
        let moves = self.books.check.take().filter(|c| c.id == id).map_or(self.books.player.moves(), |c| c.moves);
        self.books.checks += 1;
        self.books.check = Some(Check { n: self.books.checks, id, moves, asked: None });
        self.book_check()
    }

    /// Ask it, once no report is under way: asked before one arrived, our own older place would look like another app's.
    fn book_check(&mut self) -> Task<Message> {
        let k = &mut self.books;
        let Some(q) = k.check.as_mut() else { return Task::none() };
        q.asked = (!k.telling.iter().any(|(of, _)| *of == q.id)).then_some(k.sends);
        if q.asked.is_none() {
            return Task::none();
        }
        let (n, id) = (q.n, q.id.clone());
        let (s, c) = (self.session(), self.client().clone());
        Task::perform(async move { c.book(&id).await.map(Box::new).map_err(refused) }, move |r| back(s, Msg::Caught(n, r)))
    }

    /// What tells one press of Play from the next, and whether something else was chosen since. A song that ended and gave way
    /// to the next one is nobody's choice.
    fn book_press(&self) -> Press {
        (self.books.asks, self.queue.generation(), self.queue.current_index().map(|i| i as isize - self.books.moved_on))
    }

    /// What the queue does by itself: at the end of a song, and when Autoplay's songs arrive for one that ended.
    pub(crate) fn queue_goes_on(&mut self, f: impl FnOnce(&mut Queue) -> Vec<Effect>) -> Vec<Effect> {
        let was = self.queue.current_index();
        let fx = f(&mut self.queue);
        if let (Some(a), Some(b)) = (was, self.queue.current_index()) {
            self.books.moved_on += b as isize - a as isize;
        }
        fx
    }

    /// The page is opened, also when it was open already: its list of chapters starts at the one that plays again.
    pub(crate) fn book_page_opens(&mut self) {
        self.books.listed[usize::from(ON_PAGE)] = None;
    }

    /// Remember the place everywhere it shows, and tell the server.
    fn keep_place(&mut self, b: &Book, at: f64, listened: f64, unsure: bool) -> Task<Message> {
        let place = Place { at, finished: at >= b.duration - 1.0, updated: crate::when::now_secs() };
        let k = &mut self.books;
        // An episode begun here is one they are in the middle of from now on.
        if b.show.is_some() && !k.shelves.episodes.iter().any(|e| e.id == b.id) {
            k.shelves.episodes.insert(0, b.clone());
        }
        let page = if let Load::Ready(p) = &mut k.page { Some(p) } else { None };
        let show = if let Load::Ready(s) = &mut k.show { s.episodes.as_mut_slice() } else { &mut [] };
        for x in k.shelves.books.iter_mut().chain(&mut k.shelves.episodes).chain(page).chain(show).filter(|x| x.id == b.id) {
            x.place = Some(place);
        }
        self.queue.keep_place(&b.id, place);
        // This one is newer than the one that waits.
        let before = self.books.unsent.take_if(|u| u.id == b.id).map_or(0.0, |u| u.listened);
        self.books.reports += 1;
        let r = Report { id: b.id.clone(), at, listened: listened + before, n: self.books.reports, again: false, unsure };
        if unsure {
            // Another app may have gone on: ask first.
            let n = r.n;
            self.books.unsent = Some(r);
            return self.books_update(Msg::Again(n));
        }
        self.tell(r)
    }

    fn tell(&mut self, r: Report) -> Task<Message> {
        self.books.telling.push((r.id.clone(), r.n));
        self.books.sends += 1;
        let (s, c, id, at, listened) = (self.session(), self.client().clone(), r.id.clone(), r.at, r.listened);
        Task::perform(async move { c.keep_place(&id, at, listened).await }, move |said| {
            back(s, Msg::Kept(r.clone(), said.map(|_| ()).map_err(refused)))
        })
    }

    /// While a book plays the player's buttons mean something else. `None`: not one of those.
    pub(crate) fn book_takes(&mut self, m: &Message) -> Option<Task<Message>> {
        if !self.books.player.on() {
            return None;
        }
        let at = self.books.player.at();
        Some(match m {
            Message::Next => self.book_seek(at + FORWARD),
            Message::Prev => self.book_seek(at + BACK),
            Message::Seek(s) => self.book_seek(*s),
            Message::RetryPlay => {
                self.toast = None;
                self.toast_retry = None;
                self.book_again(true)
            }
            Message::TogglePlay if self.books.trouble.is_some() => self.book_again(true),
            _ => return None,
        })
    }

    fn book_seek(&mut self, s: f64) -> Task<Message> {
        self.seek_let_go();
        // A sound that broke has nothing to seek in: it is loaded again at the new place, and plays on if it did.
        let broke = self.books.trouble.as_ref().map(|t| t.playing);
        let all = self.books.player.seek(s, broke.unwrap_or(self.audio.is_playing()), broke.is_some());
        self.book_do(all)
    }

    fn book_again(&mut self, play: bool) -> Task<Message> {
        let all = self.books.player.again(play);
        self.book_do(all)
    }

    /// After every message: a book that was just paused, by whatever paused it, has its place told, and one that plays
    /// again goes on from the newest place. A jump made here since the pause is what they want.
    pub(crate) fn book_follow(&mut self) -> Option<Task<Message>> {
        let playing = self.audio.is_playing();
        if std::mem::replace(&mut self.books.was_playing, playing) == playing || !self.books.player.on() {
            return None;
        }
        if playing {
            return (self.books.left == self.books.player.moves()).then(|| self.book_catch_up());
        }
        self.books.left = self.books.player.moves();
        let all = self.books.player.paused();
        Some(self.book_do(all))
    }

    /// The tick while a book plays, in place of a song's.
    pub(crate) fn book_tick(&mut self) -> Task<Message> {
        if self.audio.error().is_some() {
            return self.book_trouble();
        }
        // "The end of this chapter" is told from the sound; a timed sleep fades as over a song.
        let stop = self.sleep == Some(Timer::EndOfSong);
        if self.audio.is_finished() {
            let Some(b) = self.book_on().cloned() else { return Task::none() };
            let moves = self.books.player.moves();
            let unsure = self.books.check.as_ref().is_some_and(|q| q.moves == moves);
            let (all, end) = self.books.player.ended(stop);
            let told = self.book_do_of(&b, all, unsure);
            if stop && end != End::More {
                self.sleep_over();
            } else if end == End::Over {
                let fx = self.queue.book_over();
                return Task::batch([told, self.run(fx)]);
            }
            return told;
        }
        let (all, stopped) = self.books.player.progress(self.audio.position(), stop);
        let told = self.book_do(all);
        self.position = self.books.player.at();
        if stopped || self.sleep_fades() {
            self.sleep_over();
        }
        told
    }

    /// The sound failed, or broke off after the audio engine's own tries. Is it the book, or this whole server?
    fn book_trouble(&mut self) -> Task<Message> {
        let Some(id) = self.book_on().map(|b| b.id.clone()).filter(|_| self.books.trouble.is_none()) else { return Task::none() };
        self.books.trouble = Some(Trouble { playing: self.audio.is_playing(), offline: false });
        self.audio.pause();
        // A jump to a part that never came is still where they want to be.
        let all = self.books.player.flush();
        let told = self.book_do(all);
        let (s, c) = (self.session(), self.client().clone());
        Task::batch([told, Task::perform(async move { c.health().await.map_err(words) }, move |r| back(s, Msg::Checked(id.clone(), r)))])
    }

    /// The server answers again: a book it cut off goes on from the same second.
    pub(crate) fn book_back(&mut self) -> Task<Message> {
        match self.books.trouble {
            Some(Trouble { playing, offline: true }) => self.book_again(playing),
            _ => Task::none(),
        }
    }

    // ------------------------------------------------------------ the lists of chapters

    /// The chapter of `b` that plays, or the one they stopped in.
    pub(crate) fn chapter_in(&self, b: &Book) -> Option<usize> {
        if self.books.player.plays(&b.id) {
            return self.books.player.chapter().map(|(i, _)| i);
        }
        let at = b.start();
        b.chapters.iter().position(|c| b.started() && (c.start..c.end).contains(&at))
    }

    /// The lists of chapters on screen, by surface, and the chapter each of them has to show.
    fn chapter_lists(&self) -> [Option<(List, Option<usize>)>; 3] {
        let of = |b: &Book, route, panel| ((route, panel, self.narrow(), b.id.clone()), self.chapter_in(b));
        let playing = self.book_on().filter(|_| self.chapters_listed() > 0);
        let page = match &self.route {
            Route::Queue => playing,
            Route::Book(id) => self.books.page.ready().filter(|b| b.id == *id && b.chapters.len() > 1),
            _ => None,
        };
        let full = self.route == Route::NowPlaying;
        let panel = self.right_shown().filter(|p| !full && *p != RightPanel::Friends);
        [
            page.map(|b| of(b, Some(self.route.clone()), None)),
            playing.zip(panel).map(|(b, p)| of(b, None, Some(p))),
            playing.filter(|_| full).map(|b| of(b, None, None)),
        ]
    }

    /// After every message: a list of chapters that just opened shows the one that plays, or where they stopped, and goes
    /// on with the book as long as nobody scrolled it by hand.
    pub(crate) fn chapters_follow(&mut self) -> Option<Task<Message>> {
        let mut tasks = Vec::new();
        for ((surface, now), was) in [ON_PAGE, ON_PANEL, ON_PLAYER].into_iter().zip(self.chapter_lists()).zip(&mut self.books.listed) {
            let Some((list, chapter)) = now else {
                *was = None;
                continue;
            };
            let from = match was {
                Some(l) if l.list == list => {
                    if std::mem::replace(&mut l.chapter, chapter) == chapter {
                        continue;
                    }
                    l.put
                }
                _ => {
                    *was = Some(Listed { list, chapter, put: None });
                    None
                }
            };
            tasks.push((surface, chapter, from));
        }
        let all = tasks.into_iter().map(|(surface, chapter, from)| self.show_chapter(surface, chapter, from));
        Some(all.collect::<Vec<_>>()).filter(|t| !t.is_empty()).map(Task::batch)
    }

    fn show_chapter(&self, surface: u8, chapter: Option<usize>, from: Option<f32>) -> Task<Message> {
        let (list, rows) = list_of(surface);
        // The bar with the title lies over a book's page, and the small player over the end of a narrow one.
        let bar = if matches!(self.route, Route::Book(_)) { th::STICKY_H } else { 0.0 };
        let covered = if surface == ON_PAGE { (bar, self.list_bottom()) } else { (0.0, 0.0) };
        let part = chapter.map(|i| (i as f32 * th::ROW, th::ROW));
        reveal(Reveal { list, what: part.map(|_| rows), part, above: Some(2.0 * th::ROW), covered, from }).map(move |y| go(Msg::Listed(surface, y)))
    }

    // ------------------------------------------------------------ messages

    pub(crate) fn books_update(&mut self, m: Msg) -> Task<Message> {
        if let Msg::Kept(r, _) = &m {
            self.books.telling.retain(|(_, n)| *n != r.n);
            if self.books.check.as_ref().is_some_and(|q| q.asked.is_none()) {
                let kept = self.books_take(m);
                return Task::batch([kept, self.book_check()]);
            }
        }
        self.books_take(m)
    }

    fn books_take(&mut self, m: Msg) -> Task<Message> {
        let s = self.session();
        let c = self.client().clone();
        match m {
            Msg::For(session, m) => if session == s { self.books_update(*m) } else { Task::none() },
            Msg::Refresh => if self.books.shelves.state == BookState::On { self.books_load() } else { Task::none() },
            Msg::Shelves(Ok(l)) => {
                self.books.shelves = l;
                // Its chip is gone, so nothing could turn it off.
                if self.side_filter != SideFilter::All && !self.side_filters().contains(&self.side_filter) {
                    self.side_filter = SideFilter::All;
                }
                let l = &self.books.shelves;
                let covers: Vec<Track> = l.going().into_iter().chain(&l.books).map(|b| b.cover.clone()).chain(l.podcasts.iter().map(|p| p.cover.clone())).map(art).collect();
                self.want_covers(covers.iter(), PX_SHELF, false)
            }
            // Audiobookshelf is off or slow, or this server is older: what is known so far stays.
            Msg::Shelves(Err(e)) => if signed_out(&e) { self.session_over(SIGNED_OUT) } else { Task::none() },
            Msg::Page(id, r) => {
                if self.route != Route::Book(id) {
                    return Task::none();
                }
                match r {
                    Ok(b) => {
                        let hero = b.cover.clone();
                        self.books.page = Load::Ready(*b);
                        self.want_cover(hero, PX_LARGE)
                    }
                    Err((code, e)) => {
                        self.books.ended = code == 409;
                        self.failed_or_signed_out(e, |a, e| if a.books.page.ready().is_none() { a.books.page = Load::Failed(e) })
                    }
                }
            }
            Msg::Show(id, r) => {
                if self.route != Route::Podcast(id) {
                    return Task::none();
                }
                match r {
                    Ok(x) => {
                        let hero = x.cover.clone();
                        self.books.show = Load::Ready(x);
                        self.want_cover(hero, PX_LARGE)
                    }
                    Err((code, e)) => {
                        self.books.ended = code == 409;
                        self.failed_or_signed_out(e, |a, e| if a.books.show.ready().is_none() { a.books.show = Load::Failed(e) })
                    }
                }
            }
            Msg::Play(id, from) => {
                if self.social.jam.is_some() {
                    return self.toast("Leave the jam first. Jams play music".into());
                }
                if self.books.player.plays(&id) {
                    let moved = from.map_or_else(Task::none, |s| self.update(Message::Seek(s)));
                    let play = if self.audio.is_playing() { Task::none() } else { self.update(Message::TogglePlay) };
                    return Task::batch([moved, play]);
                }
                self.take_control();
                self.play_seq += 1; // a radio or a link still on its way comes too late now
                self.books.asks += 1;
                let press = self.book_press();
                Task::perform(async move { c.book(&id).await.map(Box::new).map_err(words) }, move |r| back(s, Msg::Fetched(press, from, r)))
            }
            // Something else was played, or a jam or a friend joined, while this was on its way.
            Msg::Fetched(press, _, _) if press != self.book_press() || self.social.jam.is_some() || self.following.is_some() => Task::none(),
            Msg::Fetched(_, _, Err(e)) => {
                let said = if e.starts_with("network") { Task::none() } else { self.toast(e.clone()) };
                Task::batch([said, self.failed_or_signed_out(e, |_, _| {})])
            }
            Msg::Fetched(_, _, Ok(b)) if b.files.is_empty() => self.toast(format!("{} has no audio", b.title)),
            Msg::Fetched(_, from, Ok(mut b)) => {
                let there = b.place.map_or(0.0, |p| p.at);
                let k = self.books.known.entry(b.id.clone()).or_default();
                let ours = (there - k.at).abs() < SAME;
                (k.at, k.fresh) = (there, true);
                if !ours {
                    k.over = self.books.reports;
                    self.books.unsent.take_if(|u| u.id == b.id);
                }
                // The last place here never reached the server. Unless another app has gone on since, it is the newest one.
                let unsent = self.books.unsent.as_ref().filter(|u| u.id == b.id).map(|u| if u.at < b.duration - 1.0 { u.at } else { 0.0 });
                if let Some(at) = from.or(unsent) {
                    b.place = Some(Place { at, finished: false, updated: crate::when::now_secs() });
                }
                let named = b.show.as_ref().map_or_else(|| b.title.clone(), |s| s.title.clone());
                self.set_playing_from(Some(named));
                let fx = self.queue.play_book(*b, self.position);
                self.run(fx)
            }
            Msg::Recheck(n) => if self.books.check.as_ref().is_some_and(|q| q.n == n) { self.book_check() } else { Task::none() },
            Msg::Caught(n, r) => {
                let Some(q) = self.books.check.take_if(|q| q.n == n) else { return Task::none() };
                if !self.books.player.plays(&q.id) {
                    return Task::none();
                }
                let moved = self.books.player.moves() != q.moves;
                if !moved && q.asked != Some(self.books.sends) {
                    // A report went out meanwhile: the answer may be from before it.
                    self.books.check = Some(Check { asked: None, ..q });
                    return self.book_check();
                }
                // No book, or signed out there: a report says so. Else it is not known, and nothing is told.
                if let Err((code, e)) = &r && !moved && !matches!(code, 404 | 409) {
                    let e = e.clone();
                    self.books.check = Some(q);
                    let again = Task::perform(sleep(AGAIN), move |_| back(s, Msg::Recheck(n)));
                    return Task::batch([again, self.failed_or_signed_out(e, |_, _| {})]);
                }
                let id = q.id;
                self.books.player.hold(false);
                let known = self.books.known.entry(id).or_default();
                let newer = r.as_ref().ok().and_then(|b| b.place).filter(|p| !moved && !p.finished && (p.at - known.at).abs() >= SAME);
                if let Some(p) = newer {
                    known.at = p.at;
                    self.books.unsent.take_if(|u| self.books.player.plays(&u.id));
                    let go = self.book_seek(p.at);
                    self.books.left = self.books.player.moves();
                    return go;
                }
                // What was not told meanwhile.
                let all = if moved || !self.audio.is_playing() { self.books.player.flush() } else { Vec::new() };
                let told = self.book_do(all);
                match r {
                    Err((_, e)) => Task::batch([told, self.failed_or_signed_out(e, |_, _| {})]),
                    Ok(_) => told,
                }
            }
            Msg::Listed(surface, y) => {
                // The page may have gone to its top and back here within one frame. It does not tell that it scrolled then, and
                // the rows are drawn for where the app takes it to be.
                if surface == ON_PAGE {
                    self.list_view.0 = y;
                }
                if let Some(l) = &mut self.books.listed[usize::from(surface)] {
                    l.put = Some(y);
                }
                Task::none()
            }
            Msg::Kept(r, _) if r.n <= self.books.others => Task::none(),
            Msg::Kept(r, Ok(())) => {
                let known = self.books.known.entry(r.id.clone()).or_default();
                if r.n > known.taken {
                    (known.at, known.taken) = (r.at, r.n);
                }
                // An older one that waits is over: it would take them back.
                self.books.unsent.take_if(|u| u.id == r.id && u.n < r.n);
                // A jump made while it was paused: it is there now, so a newer place is another app's.
                if self.books.player.plays(&r.id) && !self.audio.is_playing() && (self.books.player.at() - r.at).abs() < SAME {
                    self.books.left = self.books.player.moves();
                }
                Task::none()
            }
            Msg::Kept(mut r, Err((code, e))) => {
                if signed_out(&e) {
                    return self.session_over(SIGNED_OUT);
                }
                // The book is gone, or a newer place was taken.
                if code == 404 || self.books.known.get(&r.id).is_some_and(|k| k.taken > r.n || k.over >= r.n) {
                    return Task::none();
                }
                // Of two that were not taken the newer one waits, with the listening of both.
                let waits = self.books.unsent.as_mut().filter(|u| u.id == r.id);
                let first = waits.is_none();
                if let Some(u) = waits {
                    if u.n > r.n {
                        u.listened += r.listened;
                        return Task::none();
                    }
                    r.listened += u.listened;
                }
                // Their sign-in there ended: say it, once, and let Your Library lead to Settings.
                let said = if code == 409 && first && !r.again { Task::batch([self.toast(e), self.books_load()]) } else { Task::none() };
                let n = r.n;
                self.books.unsent = Some(r);
                Task::batch([said, Task::perform(sleep(AGAIN), move |_| back(s, Msg::Again(n)))])
            }
            Msg::Again(n) => {
                let Some(id) = self.books.unsent.as_ref().filter(|u| u.n == n).map(|u| u.id.clone()) else { return Task::none() };
                // Another one is still under way: sent now, this one could get there after a newer one.
                if self.books.telling.iter().any(|(of, _)| *of == id) {
                    return Task::perform(sleep(AGAIN), move |_| back(s, Msg::Again(n)));
                }
                Task::perform(async move { c.book(&id).await.map(Box::new).map_err(refused) }, move |r| back(s, Msg::Asked(n, r)))
            }
            // Whether another app has gone on is not known: it waits on.
            Msg::Asked(n, Err((code, e))) if code != 404 => {
                let Some(u) = self.books.unsent.as_mut().filter(|u| u.n == n) else { return Task::none() };
                u.unsure = true;
                let again = Task::perform(sleep(AGAIN), move |_| back(s, Msg::Again(n)));
                Task::batch([again, self.failed_or_signed_out(e, |_, _| {})])
            }
            Msg::Asked(n, r) => {
                let Some(u) = self.books.unsent.take_if(|u| u.n == n) else { return Task::none() };
                let known = self.books.known.get(&u.id).map_or(0.0, |k| k.at);
                // The book is gone, or another app has gone on since: its place is the newer one.
                if r.map_or(true, |b| b.place.is_some_and(|p| (p.at - known).abs() >= SAME)) {
                    return Task::none();
                }
                self.tell(Report { again: true, unsure: false, ..u })
            }
            Msg::Checked(id, r) => {
                let title = self.book_on().filter(|b| b.id == id).map(|b| b.title.clone());
                let (Some(title), Some(t)) = (title, &mut self.books.trouble) else { return Task::none() };
                if r.is_err() {
                    t.offline = true;
                    self.go_offline();
                    return Task::none();
                }
                let said = format!("{title} didn't play. Audiobookshelf didn't send it, or Tapedeck can't play that kind of file.");
                self.error_toast(said, Message::RetryPlay)
            }
            Msg::Speed(r) => {
                self.books.speed_menu = false;
                self.save_book_speed(r);
                let all = self.books.player.speed(r);
                self.book_do(all)
            }
            Msg::SpeedMenu(open) => {
                self.books.speed_menu = open;
                Task::none()
            }

            Msg::Account(r) => match r {
                Ok(a) => self.book_account_is(a),
                Err(e) => self.failed_or_signed_out(e, |a, e| if a.books.account.ready().is_none() { a.books.account = Load::Failed(e) }),
            },
            Msg::Ask(open) => {
                self.books.confirm = false;
                self.books.form = None;
                let Some(a) = self.books.account.ready().filter(|_| open) else { return Task::none() };
                let form = Form { url: a.can_choose.then(|| a.url.clone().unwrap_or_default()), username: a.username.clone().unwrap_or_default(), ..Default::default() };
                // The first field that is still empty.
                let id = if form.url.as_ref().is_some_and(String::is_empty) { url_id() } else if form.username.is_empty() { username_id() } else { password_id() };
                self.books.form = Some(form);
                Task::batch([operation::focus(id), self.show_question(form_id())])
            }
            Msg::Url(v) => self.typed(|f| if f.url.is_some() { f.url = Some(v) }),
            Msg::Username(v) => self.typed(|f| f.username = v),
            Msg::Password(Secret(v)) => self.typed(|f| f.password = v),
            Msg::SignIn => {
                let Some(f) = self.books.form.as_mut().filter(|f| !f.busy && f.ready()) else { return Task::none() };
                f.busy = true;
                f.error = None;
                // It leaves the form with the request: nothing here holds it after that.
                let password = std::mem::take(&mut f.password);
                let (url, name) = (f.url.as_ref().map(|u| u.trim().to_owned()), f.username.trim().to_owned());
                Task::perform(async move { c.book_sign_in(url.as_deref(), &name, &password).await.map_err(words) }, move |r| back(s, Msg::SignedIn(r)))
            }
            Msg::SignedIn(Ok(a)) => {
                let left = self.book_account_is(a);
                self.books.form = None;
                Task::batch([left, self.books_load(), self.toast("Your audiobooks and podcasts are in Your Library".into())])
            }
            Msg::SignedIn(Err(e)) => {
                let Some(f) = &mut self.books.form else { return Task::none() };
                f.busy = false;
                f.error = Some(e.clone());
                Task::batch([operation::focus(password_id()), self.failed_or_signed_out(e, |_, _| {})])
            }
            Msg::Disconnect => {
                if !std::mem::replace(&mut self.books.confirm, true) {
                    return Task::none();
                }
                self.books.confirm = false;
                Task::perform(async move { c.book_sign_out().await.map_err(words) }, move |r| back(s, Msg::Disconnected(r)))
            }
            Msg::Disconnected(Ok(a)) => {
                let left = self.book_account_is(a);
                Task::batch([left, self.books_load(), self.toast("Disconnected from Audiobookshelf".into())])
            }
            Msg::Disconnected(Err(e)) => Task::batch([self.toast(e.clone()), self.failed_or_signed_out(e, |_, _| {})]),
        }
    }

    /// Whose Audiobookshelf this is now. Another name, another server or none: a place that waits, and the book that is open,
    /// are not theirs.
    fn book_account_is(&mut self, a: BookAccount) -> Task<Message> {
        let k = &mut self.books;
        let other = k.account.ready().is_some_and(|b| (&b.username, &b.url) != (&a.username, &a.url));
        k.account = Load::Ready(a);
        if !other {
            return Task::none();
        }
        k.unsent = None;
        k.known.clear();
        k.others = k.reports;
        k.check = None;
        k.asks += 1; // one still on its way is the first name's too
        k.trouble = None;
        k.speed_menu = false;
        if k.player.on() {
            self.audio.pause();
            for d in self.books.player.drop_it() {
                if let Do::Speed(r) = d {
                    self.audio.set_speed(r);
                }
            }
        }
        let Some(i) = self.queue.tracks().iter().position(|t| t.book.is_some()) else { return Task::none() };
        let fx = self.queue.remove(i, false, self.position);
        self.run(fx)
    }

    fn typed(&mut self, set: impl FnOnce(&mut Form)) -> Task<Message> {
        if let Some(f) = &mut self.books.form {
            set(f);
            f.error = None;
        }
        Task::none()
    }
}

impl Form {
    pub fn ready(&self) -> bool {
        !self.username.trim().is_empty() && !self.password.is_empty() && self.url.as_ref().is_none_or(|u| !u.trim().is_empty())
    }
}

fn art(cover: Option<String>) -> Track {
    Track { cover, ..Default::default() }
}
