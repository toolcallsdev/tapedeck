//! Audiobooks and podcasts: the page of a book (its chapters) and of a show (its episodes), the chapters in the queue
//! and the players, the controls a book has in place of a song's, and its row in Settings.

use super::El;
use super::detail::Band;
use super::parts::{empty, section_head};
use super::settings::{act, opt};
use crate::app::{App, Hover, Load, Message, Route, list_id, rows_id};
use crate::books::{Form, Msg, SPEEDS, form_id, go, page_of, password_id, url_id, username_id};
use crate::fx::{self, Look};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Pill};
use iced::widget::{Id, Space, column, container, mouse_area, row, stack, text_input};
use iced::{Color, Length, Padding};
use tapedeck_core::books::{clock_time, hours};
use tapedeck_core::{Book, BookState};

/// Where chapters are listed, so the pointer lights one row on one of them.
pub(crate) const ON_PAGE: u8 = 0;
pub(crate) const ON_PANEL: u8 = 1;
pub(crate) const ON_PLAYER: u8 = 2;

/// What scrolls on that surface, and the chapters in it.
pub(crate) fn list_of(surface: u8) -> (Id, Id) {
    match surface {
        ON_PAGE => (list_id(), rows_id()),
        ON_PANEL => (Id::new("panel-list"), Id::new("panel-rows")),
        _ => (Id::new("player-list"), Id::new("player-rows")),
    }
}

/// "1.5×"
fn times(r: f32) -> String {
    format!("{r}\u{d7}")
}

/// One line of a list of chapters or episodes.
struct Line<'a> {
    /// The surface, and the row's place on it.
    at: (u8, usize),
    mark: El<'a>,
    title: &'a str,
    sub: Option<String>,
    time: String,
    now: bool,
    press: Message,
}

impl App {
    fn line<'a>(&'a self, l: Line<'a>) -> El<'a> {
        let h = Hover::Chapter(l.at.0, l.at.1);
        let playing = l.now && self.audio.is_playing();
        // As in a list of songs: the number turns into a play glyph under the pointer, and moving bars mark what plays.
        let mark: El<'a> = if self.hover == Some(h) {
            w::ico_fill(if playing { icon::PAUSE } else { icon::PLAY }, th::ICON_XS, th::TEXT).into()
        } else if l.now {
            fx::bars(playing).into()
        } else {
            l.mark
        };
        let mut text = column![w::one(l.title, th::TITLE, if l.now { th::ACCENT } else { th::TEXT })].width(Length::Fill);
        if let Some(s) = l.sub {
            text = text.push(w::one(s, th::SECONDARY, th::TEXT_2));
        }
        let body = row![container(mark).align_right(th::NUM_COL), text, w::t(l.time, th::NUM, th::TEXT_3)].spacing(th::S14).align_y(iced::Center);
        let press = fx::press(container(body).center_y(th::ROW).padding(Padding { top: 0.0, right: th::S12, bottom: 0.0, left: th::S8 }), Some(l.press))
            .fills(Color::TRANSPARENT, th::FILL_1, th::FILL_2, th::R_ROW)
            .dip(1.0)
            .width(Length::Fill);
        mouse_area(press).on_enter(Message::Hover(h)).on_exit(Message::Unhover(h)).into()
    }

    fn chapter_line<'a>(&'a self, b: &'a Book, i: usize, surface: u8) -> El<'a> {
        let c = &b.chapters[i];
        let plays = self.books.player.plays(&b.id);
        let here = self.chapter_in(b) == Some(i);
        let now = plays && here;
        self.line(Line {
            at: (surface, i),
            mark: w::t((i + 1).to_string(), th::BODY, th::TEXT_2).into(),
            title: &c.title,
            sub: (here && !plays).then(|| format!("You stopped here, {} in", clock_time(b.start() - c.start))),
            time: clock_time(c.end - c.start),
            now,
            press: if now { Message::TogglePlay } else { go(Msg::Play(b.id.clone(), Some(c.start))) },
        })
    }

    /// The chapters of the book that plays, for the queue and the players.
    pub(crate) fn playing_chapters(&self, surface: u8) -> Option<El<'_>> {
        let b = self.book_on()?;
        let n = Some(self.chapters_listed()).filter(|&n| n > 0)?;
        Some(container(column((0..n).map(|i| self.chapter_line(b, i, surface)))).id(list_of(surface).1).into())
    }

    /// How many those are: none for a song, or for one long chapter.
    pub(crate) fn chapters_listed(&self) -> usize {
        self.book_on().map(|b| b.chapters.len()).filter(|&n| n > 1).unwrap_or(0)
    }

    /// `detail_state` for these two pages: when their Audiobookshelf sign-in has ended only Settings can help.
    fn book_state<'a, T>(&'a self, l: &'a Load<T>, retry: Message) -> Option<El<'a>> {
        match l {
            Load::Failed(e) if self.books.ended => {
                let open = w::pill(None, "Open Settings", &[], Pill::Secondary, false, Some(Message::Go(Route::Settings)));
                Some(empty(icon::WARNING, "Couldn't load this page", e.as_str(), Some(open)))
            }
            _ => self.detail_state(l, retry),
        }
    }

    pub(crate) fn book_view(&self) -> El<'_> {
        let Route::Book(id) = &self.route else { return Space::new().into() };
        if let Some(s) = self.book_state(&self.books.page, Message::Go(Route::Book(id.clone()))) {
            return s;
        }
        let Some(b) = self.books.page.ready() else { return Space::new().into() };
        let heard = b.place.is_some_and(|p| p.finished) || b.started();
        let length = if heard { format!("{}, {}", hours(b.duration), b.facts().to_lowercase()) } else { hours(b.duration) };
        let facts = [b.narrator.as_ref().map(|n| format!("Read by {n}")), b.year.clone(), Some(length)];
        let n = if b.chapters.len() > 1 { b.chapters.len() } else { 0 };
        let head = (n > 0).then_some("Chapters");
        self.lines_page(self.book_band("Audiobook", &b.title, b.author.as_deref(), facts, b.cover.as_ref(), !b.files.is_empty()), head, n, |i| self.chapter_line(b, i, ON_PAGE), about("About this book", b.description.as_deref()))
    }

    pub(crate) fn podcast_view(&self) -> El<'_> {
        let Route::Podcast(id) = &self.route else { return Space::new().into() };
        if let Some(s) = self.book_state(&self.books.show, Message::Go(Route::Podcast(id.clone()))) {
            return s;
        }
        let Some(s) = self.books.show.ready() else { return Space::new().into() };
        let n = s.episodes.len();
        let band = self.book_band("Podcast", &s.title, s.author.as_deref(), [Some(super::profile::plural(n, "episode"))], s.cover.as_ref(), n > 0);
        let mut tail = about("About this podcast", s.description.as_deref());
        if n == 0 {
            let none = container(empty(icon::BROADCAST, "No episodes yet", "Download some in Audiobookshelf and they show here.", None)).height(th::EMPTY_H);
            tail = column![none, tail].into();
        }
        self.lines_page(band, None, n, |i| self.episode_line(&s.episodes[i], i), tail)
    }

    fn episode_line<'a>(&'a self, e: &'a Book, i: usize) -> El<'a> {
        let now = self.books.player.plays(&e.id);
        let date = e.published.map(crate::when::short_date);
        let sub = [date, e.place.map(|_| e.facts())].into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ");
        // A dot marks one that was never started.
        let dot = container(Space::new()).width(th::S4).height(th::S4).style(w::surface(if e.place.is_none() { th::ACCENT } else { Color::TRANSPARENT }, None, th::S2));
        self.line(Line {
            at: (ON_PAGE, i),
            mark: container(dot).padding(Padding { right: th::S4, ..Padding::ZERO }).into(),
            title: &e.title,
            sub: (!sub.is_empty()).then_some(sub),
            time: hours(e.duration),
            now,
            press: if now { Message::TogglePlay } else { go(Msg::Play(e.id.clone(), None)) },
        })
    }

    /// The band, and how high the line about the book is in it: two lines in the phone layout.
    fn book_band<'a>(&'a self, kind: &'a str, title: &'a str, author: Option<&'a str>, facts: impl IntoIterator<Item = Option<String>>, cover: Option<&'a String>, can_play: bool) -> (Band<'a>, f32) {
        let dot = " \u{b7} ";
        let room = self.panel_width() - 3.0 * th::S24 - th::BAND_COVER;
        let rest = room - w::text_width(dot, th::BODY);
        let mut all: Vec<_> = facts.into_iter().flatten().filter(|f| !f.is_empty()).collect();
        // What does not fit is cut at the end, and how much is left, the last of them, is what a listener looks for.
        if !all.is_empty() && (self.narrow() || w::text_width(&all.join(dot), th::BODY) > rest - room * th::NAMES_MIN) {
            all.rotate_right(1);
        }
        let facts = all.join(dot);
        let (meta, meta_h): (El<'a>, f32) = match author.filter(|a| !a.is_empty()) {
            None => (w::one(facts, th::BODY, th::TEXT_2).into(), th::BODY.line),
            Some(a) if self.narrow() => (column![w::one(a, th::TILE, th::TEXT), w::one(facts, th::BODY, th::TEXT_2)].into(), th::TILE.line + th::BODY.line),
            Some(a) => {
                // Many names give way, or nothing would be left for the rest.
                let names = (rest - w::text_width(&facts, th::BODY)).max(room * th::NAMES_MIN);
                (row![w::one(a, th::TILE, th::TEXT).shrink().max_width(names.floor()), w::t(dot, th::BODY, th::TEXT_2), w::one(facts, th::BODY, th::TEXT_2).shrink()].align_y(iced::Center).into(), th::BODY.line)
            }
        };
        let band = Band {
            art: self.hero_art(cover, th::BAND_COVER, th::R_SHELF_COVER),
            kind,
            title,
            field: None,
            meta,
            hue: self.hue(cover),
            controls: Vec::new(),
            notes: Vec::new(),
            notes_h: 0.0,
            can_play,
        };
        (band, meta_h)
    }

    /// A page of a book or a show: the band, `n` lines, and what is said about it under them.
    fn lines_page<'a>(&'a self, (b, meta_h): (Band<'a>, f32), head: Option<&'a str>, n: usize, line: impl Fn(usize) -> El<'a>, tail: El<'a>) -> El<'a> {
        let (hue, title, can_play) = (b.hue, b.title, b.can_play);
        let (band, after) = if self.narrow() { self.band_390(b, meta_h) } else { (self.band(b), th::BAND_H) };
        let mut top = column![band];
        let mut head_h = after + th::BAND_CONTROLS;
        if let Some(h) = head {
            top = top.push(container(section_head(h, Space::new().into())).padding([0.0, th::S16]));
            head_h += th::SHELF_HEAD;
        }
        let list = self.vlist_and(top.into(), head_h, n, th::ROW, |i| container(line(i)).padding([0.0, th::S16]).into(), tail);
        self.sticky(list, hue, title, can_play, after)
    }

    // ------------------------------------------------------------ the player's controls

    /// Back 15 or forward 30 seconds, where a song has previous and next: `d` across, its arrow `size`.
    pub(crate) fn jump_button<'a>(&'a self, back: bool, size: f32, d: f32, ink: Color) -> El<'a> {
        let (glyph, secs, on, name) = if back { (icon::UNDO, "15", Message::Prev, "back-15") } else { (icon::REFRESH, "30", Message::Next, "forward-30") };
        let ring = size * th::JUMP;
        let ty = th::Type { size: ring * th::JUMP_NUM, line: ring * th::JUMP_NUM, font: th::SANS_BOLD };
        // Space on one side moves what is centred by half of it.
        let (x, y) = (2.0 * ring * th::JUMP_X, 2.0 * ring * th::JUMP_Y);
        let off = Padding { top: y, left: if back { x } else { 0.0 }, right: if back { 0.0 } else { x }, bottom: 0.0 };
        let face = stack![container(w::ico(glyph, ring, ink)).center(d), container(w::t(secs, ty, ink)).center(d).padding(off)];
        fx::press(face, Some(on)).name(name).look(move |h, _| Look { bg: Some(th::fade(th::FILL_1, h)), border: th::radius(d / 2.0), ..Look::default() }).into()
    }

    /// The speed a book plays at, where shuffle or repeat is for a song: it opens the choices.
    pub(crate) fn speed_button(&self, ty: th::Type, d: f32) -> El<'_> {
        let open = self.books.speed_menu;
        let rate = self.books.player.rate();
        let face = container(w::t(times(rate), ty, th::TEXT_2)).center_x(self.speed_width(ty, d)).center_y(d);
        let button = fx::press(face, Some(go(Msg::SpeedMenu(!open)))).name("speed").fills(Color::TRANSPARENT, th::FILL_1, th::FILL_2, d / 2.0);
        let menu = open.then(|| {
            let choice = |r: f32| w::menu_row(if r == rate { icon::CHECK } else { icon::GAUGE }, times(r), th::TEXT, go(Msg::Speed(r)));
            w::menu_box(std::iter::once(w::menu_head("Speed")).chain(SPEEDS.map(choice)).collect())
        });
        w::popup(button, menu, go(Msg::SpeedMenu(false))).up().left().into()
    }

    pub(crate) fn speed_width(&self, ty: th::Type, d: f32) -> f32 {
        d.max((w::text_width(&times(self.books.player.rate()), ty) + th::S8).ceil())
    }

    /// Where a click on the line under a book's title goes.
    pub(crate) fn book_link(&self, b: &Book) -> (String, Option<Route>) {
        (self.book_line(b), Some(page_of(b)))
    }

    /// A time in what plays: a book's is long enough for hours.
    pub(crate) fn play_time(&self, s: f64) -> String {
        if self.books.player.on() { clock_time(s) } else { w::fmt_time(s) }
    }

    // ------------------------------------------------------------ Settings

    /// "Audiobooks and podcasts" in Settings: nothing on a server without Audiobookshelf that this person may not set up.
    pub(crate) fn books_settings(&self) -> Option<Vec<El<'_>>> {
        let a = self.books.account.ready().filter(|a| a.ready || a.can_choose)?;
        let line = match a.state {
            BookState::On => format!("Signed in as {}. Everything there is in Your Library, and your place stays the same in every app", a.username.as_deref().unwrap_or_default()),
            BookState::Expired => "Audiobookshelf signed Tapedeck out. Sign in again to go on listening".to_owned(),
            BookState::Off => "Play the audiobooks and podcasts on your own Audiobookshelf server here, from where its apps left off".to_owned(),
        };
        let mut end = row![].spacing(th::S8).align_y(iced::Center);
        if a.state != BookState::On && self.books.form.is_none() {
            end = end.push(act(if a.state == BookState::Expired { "Sign in" } else { "Connect" }, Some(go(Msg::Ask(true)))));
        }
        if a.state != BookState::Off {
            let label = if self.books.confirm { "Click again to disconnect" } else { "Disconnect" };
            end = end.push(w::pill(None, label, &[], Pill::GhostDanger, true, Some(go(Msg::Disconnect))));
        }
        let mut rows = vec![opt("Audiobookshelf", Some(line), end.into())];
        rows.extend(self.books.form.as_ref().map(sign_form));
        Some(rows)
    }
}

/// The question under the row: whose Audiobookshelf, and with which name.
fn sign_form(f: &Form) -> El<'_> {
    let label = |s: &'static str| container(w::t(s, th::LABEL, th::TEXT_2)).padding(Padding { top: th::S8, ..Padding::ZERO });
    let field = |hint: &'static str, value: &str| text_input(hint, value).size(th::BODY.size).font(th::SANS).padding([th::S8, th::S12]).style(super::field_style).width(Length::Fill);
    let mut c = column![w::t("With your own Audiobookshelf username and password. Tapedeck uses the password once and does not keep it.", th::SECONDARY, th::TEXT_2)].spacing(th::S6);
    if let Some(url) = &f.url {
        c = c.push(label("Address")).push(field("http://192.168.1.20:13378", url).id(url_id()).on_input(|v| go(Msg::Url(v))).on_submit(go(Msg::SignIn)));
    }
    c = c.push(label("Username")).push(field("", &f.username).id(username_id()).on_input(|v| go(Msg::Username(v))).on_submit(go(Msg::SignIn)));
    let secret = field("", &f.password).id(password_id()).secure(true).on_input(|v| go(Msg::Password(crate::admin::Secret(v)))).on_submit(go(Msg::SignIn));
    c = c.push(label("Password")).push(secret);
    if let Some(e) = &f.error {
        c = c.push(w::t(e.as_str(), th::SECONDARY, th::DANGER));
    }
    let sign = w::pill(None, if f.busy { "Signing in\u{2026}" } else { "Sign in" }, &[], Pill::Primary, false, (!f.busy && f.ready()).then(|| go(Msg::SignIn)));
    let end = row![Space::new().width(Length::Fill), w::pill(None, "Cancel", &[], Pill::Ghost, false, Some(go(Msg::Ask(false)))), sign].spacing(th::S8).align_y(iced::Center);
    c = c.push(Space::new().height(th::S4)).push(end);
    let card = container(c).padding(th::S16).width(Length::Fill).style(w::surface(th::FILL_1, None, th::R_CARD));
    container(card).id(form_id()).padding(Padding { top: th::S4, bottom: th::S12, ..Padding::ZERO }).into()
}

fn about<'a>(title: &'a str, text: Option<&'a str>) -> El<'a> {
    let Some(text) = text.filter(|t| !t.trim().is_empty()) else { return Space::new().into() };
    let body = container(w::t(text, th::ABOUT, th::TEXT_2)).max_width(th::ABOUT_W).padding([0.0, th::S8]);
    container(column![section_head(title, Space::new().into()), body]).padding(Padding { top: th::SECTION_GAP, right: th::S16, bottom: 0.0, left: th::S16 }).into()
}
