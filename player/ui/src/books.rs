//! Audiobooks and podcasts: what this app knows of the person's Audiobookshelf, the pages of a book and a show, and how
//! a book plays in the one player. One module with one way in (`Msg`), like `social`. While a book plays, every player
//! button and the tick go through here (`App::book_takes`, `App::book_tick`), so the controls, the media keys and the
//! system's panel need no second version. How a book plays is `tapedeck_core::books`, the web player's rules.

use crate::admin::Secret;
use crate::app::{App, Load, Message, Route, SideFilter, signed_out};
use crate::covers::{PX_LARGE, PX_SHELF};
use crate::sleep::Timer;
use iced::Task;
use iced::widget::{Id, operation};
use tapedeck_core::books::{Do, End, Place};
use tapedeck_core::{Book, BookAccount, BookPlayer, Error, Health, BookState, Shelves, Show, Track};

/// The two buttons beside Play jump in a book: back is shorter, to hear a sentence again.
pub const BACK: f64 = -15.0;
pub const FORWARD: f64 = 30.0;
pub const SPEEDS: [f32; 6] = [0.8, 1.0, 1.2, 1.5, 1.75, 2.0];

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

#[derive(Default)]
pub struct Books {
    pub player: BookPlayer,
    pub shelves: Shelves,
    /// The row in Settings. Failed: this server is older, or this is an agent, and there is no row.
    pub account: Load<BookAccount>,
    pub page: Load<Book>,
    pub show: Load<Show>,
    pub form: Option<Form>,
    /// Disconnect was pressed once.
    pub confirm: bool,
    pub speed_menu: bool,
    was_playing: bool,
    trouble: Option<Trouble>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    /// An answer asked for in session `.0`: dropped when someone else has signed in since.
    For(u64, Box<Msg>),
    /// The window came to the front: another app may have gone on with a book.
    Refresh,
    Shelves(Result<Shelves, String>),
    Page(String, Result<Box<Book>, String>),
    Show(String, Result<Show, String>),
    /// Play this one from a second of it, or (`None`) from where they stopped, in whichever app that was.
    Play(String, Option<f64>),
    /// The answer to that, for the press it belongs to.
    Fetched(u64, Option<f64>, Result<Box<Book>, String>),
    /// What the server said to a place: its status and words when it refused.
    Kept(Result<(), (u16, String)>),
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
pub(crate) fn go(m: Msg) -> Message {
    Message::Books(Box::new(m))
}
fn back(session: u64, m: Msg) -> Message {
    go(Msg::For(session, Box::new(m)))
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
        Task::perform(async move { c.book(&id).await.map(Box::new).map_err(words) }, move |r| back(s, Msg::Page(of.clone(), r)))
    }

    pub(crate) fn show_enter(&mut self, id: String) -> Task<Message> {
        if self.books.show.ready().is_none_or(|x| x.id != id) {
            self.books.show = Load::Loading;
        }
        let (s, c, of) = (self.session(), self.client().clone(), id.clone());
        Task::perform(async move { c.podcast(&id).await.map_err(words) }, move |r| back(s, Msg::Show(of.clone(), r)))
    }

    // ------------------------------------------------------------ what the views ask

    /// The book the player holds, playing or paused.
    pub(crate) fn book_on(&self) -> Option<&Book> {
        self.books.player.book()
    }

    /// What stands under the title while a book plays: its chapter, then who wrote it.
    pub fn book_line(&self, b: &Book) -> String {
        let chapter = self.books.player.chapter().filter(|_| self.books.player.plays(&b.id)).map(|(_, c)| c.title.clone());
        [chapter, b.author.clone()].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{b7} ")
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

    /// The place in the book that plays which the server was not told yet: for the moment the app quits.
    pub fn untold_place(&self) -> Option<(String, f64, f64)> {
        let (at, listened) = self.books.player.untold()?;
        Some((self.book_on()?.id.clone(), at, listened))
    }

    // ------------------------------------------------------------ playing

    /// Do what the book's player asks of the sound and the server.
    fn book_do(&mut self, all: Vec<Do>) -> Task<Message> {
        let Some(b) = self.book_on().filter(|_| !all.is_empty()).cloned() else { return Task::none() };
        self.book_do_of(&b, all)
    }

    fn book_do_of(&mut self, b: &Book, all: Vec<Do>) -> Task<Message> {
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
                Do::Save { at, listened } => tasks.push(self.keep_place(b, at, listened)),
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
        let all = self.books.player.leave();
        self.book_do_of(&b, all)
    }

    /// Open the queue's current book. The caller has let go of what played before.
    pub(crate) fn book_open(&mut self, play: bool) -> Task<Message> {
        let Some(b) = self.current_track().and_then(|t| t.book.as_deref()).cloned() else { return Task::none() };
        let at = b.start();
        let all = self.books.player.open(b, at, play);
        self.book_do(all)
    }

    /// Remember the place everywhere it shows, and tell the server.
    fn keep_place(&mut self, b: &Book, at: f64, listened: f64) -> Task<Message> {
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
        let (s, c, id) = (self.session(), self.client().clone(), b.id.clone());
        Task::perform(async move { c.keep_place(&id, at, listened).await }, move |r| {
            back(s, Msg::Kept(match r {
                Ok(_) => Ok(()),
                Err(Error::Said(code, said)) => Err((code, said)),
                Err(e) => Err((0, e.to_string())),
            }))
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
        let playing = self.audio.is_playing();
        let all = self.books.player.seek(s, playing);
        // A sound that broke has nothing to seek in: Play loads it at the new place.
        let all = if self.books.trouble.is_some() { Vec::new() } else { all };
        self.position = self.books.player.at();
        self.book_do(all)
    }

    fn book_again(&mut self, play: bool) -> Task<Message> {
        let all = self.books.player.again(play);
        self.book_do(all)
    }

    /// After every message: a book that was just paused, by whatever paused it, has its place told.
    pub(crate) fn book_follow(&mut self) -> Option<Task<Message>> {
        let playing = self.audio.is_playing();
        let paused = std::mem::replace(&mut self.books.was_playing, playing) && !playing;
        if !paused || !self.books.player.on() {
            return None;
        }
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
            let (all, end) = self.books.player.ended(stop);
            let told = self.book_do(all);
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
        let (s, c) = (self.session(), self.client().clone());
        Task::perform(async move { c.health().await.map_err(words) }, move |r| back(s, Msg::Checked(id.clone(), r)))
    }

    /// The server answers again: a book it cut off goes on from the same second.
    pub(crate) fn book_back(&mut self) -> Task<Message> {
        match self.books.trouble {
            Some(Trouble { playing, offline: true }) => self.book_again(playing),
            _ => Task::none(),
        }
    }

    // ------------------------------------------------------------ messages

    pub(crate) fn books_update(&mut self, m: Msg) -> Task<Message> {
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
            Msg::Shelves(Err(e)) => if signed_out(&e) { self.update(Message::SignOut) } else { Task::none() },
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
                    Err(e) => self.failed_or_signed_out(e, |a, e| if a.books.page.ready().is_none() { a.books.page = Load::Failed(e) }),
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
                    Err(e) => self.failed_or_signed_out(e, |a, e| if a.books.show.ready().is_none() { a.books.show = Load::Failed(e) }),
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
                let press = self.playback_intent;
                Task::perform(async move { c.book(&id).await.map(Box::new).map_err(words) }, move |r| back(s, Msg::Fetched(press, from, r)))
            }
            // Something else was played, or a jam joined, while this was on its way.
            Msg::Fetched(press, _, _) if press != self.playback_intent || self.social.jam.is_some() => Task::none(),
            Msg::Fetched(_, _, Err(e)) => {
                let said = if e.starts_with("network") { Task::none() } else { self.toast(e.clone()) };
                Task::batch([said, self.failed_or_signed_out(e, |_, _| {})])
            }
            Msg::Fetched(_, _, Ok(b)) if b.files.is_empty() => self.toast(format!("{} has no audio", b.title)),
            Msg::Fetched(_, from, Ok(mut b)) => {
                if let Some(at) = from {
                    b.place = Some(Place { at, finished: false, updated: crate::when::now_secs() });
                }
                let named = b.show.as_ref().map_or_else(|| b.title.clone(), |s| s.title.clone());
                self.set_playing_from(Some(named));
                let fx = self.queue.play_book(*b, self.position);
                self.run(fx)
            }
            Msg::Kept(Ok(())) => Task::none(),
            // Their sign-in there ended: say it, and let Your Library lead to Settings.
            Msg::Kept(Err((409, said))) => Task::batch([self.toast(said), self.books_load()]),
            Msg::Kept(Err((_, e))) => self.failed_or_signed_out(e, |_, _| {}),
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
                Ok(a) => {
                    self.books.account = Load::Ready(a);
                    Task::none()
                }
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
                operation::focus(id)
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
                self.books.account = Load::Ready(a);
                self.books.form = None;
                Task::batch([self.books_load(), self.toast("Your audiobooks and podcasts are in Your Library".into())])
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
                self.books.account = Load::Ready(a);
                Task::batch([self.books_load(), self.toast("Disconnected from Audiobookshelf".into())])
            }
            Msg::Disconnected(Err(e)) => Task::batch([self.toast(e.clone()), self.failed_or_signed_out(e, |_, _| {})]),
        }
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
