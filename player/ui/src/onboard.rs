//! The first-run onboarding (owner decision 2026-12-07, `mockups-2026-12-07`): six steps in a 980 x 660 window.
//!
//! Steps 1 and 2 (the cover-wall welcome and "Create your account") are drawn by the desktop setup, which runs the
//! local server. Steps 3 to 6 (taste, playlists, phone, done) run here on the signed-in App, as an overlay over the
//! player; so does a replay from the Profile page (welcome, then 3 to 6). The two-pane pieces below are generic over
//! the message type so the desktop setup draws its steps with the same parts.
use crate::app::{App, Load, Message, Route};
use crate::covers::PX_SHELF;
use crate::theme::{self as th, Type, icon};
use crate::widgets::{ico, t};
use iced::gradient::Linear;
use iced::widget::{Space, button, column, container, pin, qr_code, rich_text, row, span, stack, text_input};
use iced::{Background, Color, Element, Gradient, Length, Padding, Radians, Task, Theme};
use tapedeck_core::{ImportStarted, MyPlaylist, Pick, TasteSuggest, Track};

/// Steps in the progress dots.
pub const STEPS: usize = 6;
/// What the app calls the computer it runs on.
pub(crate) const THIS: &str = if cfg!(target_os = "macos") { "Mac" } else { "computer" };
/// How often the playlists step re-reads an import that is still matching songs.
pub const IMPORT_POLL_MS: u64 = 1500;
/// Reads of an import before the step stops watching it (about ten minutes); it keeps filling on the server.
pub const IMPORT_POLL_MAX: u32 = 400;
/// Failed reads in a row before the step says it lost touch, instead of polling a dead server forever.
pub const IMPORT_POLL_FAILS: u32 = 5;
/// ↵ within this long of a step change is taken as a double press and ignored.
pub const ENTER_SETTLE: std::time::Duration = std::time::Duration::from_millis(350);

/// Each onboarding opened gets a new id; answers to requests made by an earlier one are dropped.
static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Welcome,
    Account,
    Taste,
    Playlists,
    Phone,
    Done,
}

impl Step {
    pub const ALL: [Step; STEPS] = [Step::Welcome, Step::Account, Step::Taste, Step::Playlists, Step::Phone, Step::Done];

    /// 0-based, for the dots.
    pub fn index(self) -> usize {
        self as usize
    }

    /// `1` is the welcome, `6` is "You're all set" (the dev harness's `TAPEDECK_ONBOARD=<n>`).
    pub fn number(n: usize) -> Option<Step> {
        n.checked_sub(1).and_then(|i| Self::ALL.get(i).copied())
    }

    /// Where Continue and Skip go. The account step belongs to the desktop setup, so the App goes from the welcome
    /// (a replay) straight to taste.
    pub fn next(self) -> Option<Step> {
        match self {
            Step::Welcome | Step::Account => Some(Step::Taste),
            Step::Taste => Some(Step::Playlists),
            Step::Playlists => Some(Step::Phone),
            Step::Phone => Some(Step::Done),
            Step::Done => None,
        }
    }

    /// Where Back goes. A first run can't go back past taste: the account exists by then.
    pub fn back(self, replay: bool) -> Option<Step> {
        match self {
            Step::Taste if replay => Some(Step::Welcome),
            Step::Playlists => Some(Step::Taste),
            Step::Phone => Some(Step::Playlists),
            _ => None,
        }
    }

    pub fn skippable(self) -> bool {
        matches!(self, Step::Taste | Step::Playlists | Step::Phone)
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    /// Open the onboarding at this step; `true` for a replay from the Profile page.
    Start(Step, bool),
    Next,
    Back,
    Skip,
    /// "Open Tapedeck": close the onboarding and show Discover.
    Finish,
    Suggested(Result<TasteSuggest, String>),
    /// The "Find another artist" field.
    Query(String),
    Searched(u64, Result<Vec<Track>, String>),
    /// Pick or unpick an artist card.
    Toggle(Track),
    /// Unpick by artist id (the chip's ×).
    Unpick(String),
    Seeded(Result<(), String>),
    /// The playlist link field.
    Link(String),
    Import,
    Imported(Result<ImportStarted, String>),
    /// Re-read the playlist being imported.
    Poll,
    PlaylistLoaded(Result<MyPlaylist, String>),
    /// Copy the phone address.
    Copy,
    /// The answer to a request made by onboarding `.0`; dropped when that onboarding has closed or restarted.
    Answer(u64, Box<Msg>),
}

/// The onboarding on screen and what its steps hold.
pub(crate) struct Onboarding {
    pub id: u64,
    /// When the step last changed: a second ↵ right after one (a double press) doesn't skip the next step.
    pub changed: std::time::Instant,
    pub step: Step,
    pub replay: bool,
    /// Taste: artists to pick from, the search field and its results, the picks and the picks as last saved.
    pub suggest: Load<Vec<Track>>,
    pub query: String,
    pub seq: u64,
    pub results: Option<Load<Vec<Track>>>,
    pub picks: Vec<Pick>,
    pub saved: Vec<Pick>,
    /// Playlists: the link, the import as started, and the playlist as last read.
    pub link: String,
    pub import: Option<Load<ImportStarted>>,
    pub playlist: Option<MyPlaylist>,
    /// The link last imported (pressing ↵ again doesn't import it twice), reads made and failed in a row.
    pub imported: Option<String>,
    pub polls: u32,
    pub poll_fails: u32,
    /// Saving the picks failed: the Done step says so.
    pub seed_failed: bool,
    /// Phone: "Copied" shows after Copy; the QR code for the address it was made from.
    pub copied: bool,
    pub qr: Option<(String, qr_code::Data)>,
}

impl Onboarding {
    pub fn new(step: Step, replay: bool) -> Self {
        Self {
            changed: std::time::Instant::now(),
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            step,
            replay,
            suggest: Load::Idle,
            query: String::new(),
            seq: 0,
            results: None,
            picks: Vec::new(),
            saved: Vec::new(),
            link: String::new(),
            import: None,
            playlist: None,
            imported: None,
            polls: 0,
            poll_fails: 0,
            seed_failed: false,
            copied: false,
            qr: None,
        }
    }

    pub fn picked(&self, artist_id: &str) -> bool {
        self.picks.iter().any(|p| p.artist_id == artist_id)
    }

    /// Pick an artist card, or unpick it if it was picked. Cards without an artist id can't be picked.
    pub fn toggle(&mut self, a: &Track) {
        let Some(id) = a.artist_id.clone() else { return };
        if self.picked(&id) {
            self.picks.retain(|p| p.artist_id != id);
        } else {
            self.picks.push(Pick { artist_id: id, name: a.title.clone(), cover: a.cover.clone() });
        }
    }

    /// The artist cards the right pane shows: search results while the field has text, else the picks so far (ringed)
    /// followed by the suggestions.
    pub fn cards(&self) -> Vec<Track> {
        if let Some(r) = &self.results
            && !self.query.trim().is_empty()
        {
            return r.ready().cloned().unwrap_or_default();
        }
        let Some(suggest) = self.suggest.ready() else { return Vec::new() };
        let picked = self.saved.iter().chain(&self.picks).filter(|p| self.picked(&p.artist_id));
        let mut seen = std::collections::HashSet::new();
        picked
            .map(|p| Track {
                title: p.name.clone(),
                artist_id: Some(p.artist_id.clone()),
                cover: p.cover.clone(),
                kind: tapedeck_core::Kind::Artist,
                ..Default::default()
            })
            .chain(suggest.iter().cloned())
            .filter(|a| a.artist_id.as_ref().is_some_and(|id| seen.insert(id.clone())))
            .collect()
    }

    /// "Matching songs… 41 of 102": songs found so far and the playlist's length.
    pub fn import_progress(&self) -> Option<(usize, u32, bool)> {
        let started = self.import.as_ref()?.ready()?;
        let found = self.playlist.as_ref().map_or(0, |p| p.items.len());
        let missed = self.playlist.as_ref().map_or(0, |p| p.missed.len());
        let done = self.playlist.as_ref().is_some_and(|p| p.state != "importing");
        Some((found + missed, started.total.max((found + missed) as u32), done))
    }

    /// Keep polling while the import is still matching songs.
    pub fn importing(&self) -> bool {
        matches!(self.import, Some(Load::Ready(_)))
            && !self.import_progress().is_some_and(|(_, _, done)| done)
            && self.polls < IMPORT_POLL_MAX
    }

    /// The server refused the link (nothing was ever read of a playlist): the steps after the playlists step say so.
    pub fn refused(&self) -> Option<String> {
        match &self.import {
            Some(Load::Failed(e)) if self.polls == 0 => Some(cant_import(e)),
            _ => None,
        }
    }

    /// The line under the taste field.
    pub fn picks_line(&self) -> String {
        match self.picks.len() {
            0 => "Pick a few artists you like, or skip this for now.".to_owned(),
            1 => "1 artist picked.".to_owned(),
            n => format!("{n} artists picked."),
        }
    }
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn cant_import(why: &str) -> String {
    format!("Can't import that link: {why}")
}

impl App {
    /// The onboarding's own messages (steps 3 to 6, and a replay).
    pub(crate) fn onboard(&mut self, m: Msg) -> Task<Message> {
        if let Msg::Start(step, replay) = m {
            self.onboarding = Some(Onboarding::new(step, replay));
            self.palette.open = false;
            self.account = None;
            self.tour = None;
            return self.enter_step(step);
        }
        if let Msg::Answer(from, m) = m {
            // An import goes on without the welcome, which may have closed by now: its playlist is in Your Library either way,
            // and why a link was refused is said either way.
            let open = self.onboarding.as_ref().is_some_and(|o| o.id == from);
            let import = match &*m {
                Msg::Imported(_) if self.client.token().is_none() => Task::none(),
                Msg::Imported(Ok(s)) => {
                    self.imports.insert(s.id.clone(), s.clone()); // its page says what was left out
                    self.reload_playlists()
                }
                Msg::Imported(Err(e)) if !open => self.toast(cant_import(e)),
                _ => Task::none(),
            };
            let step = if open { self.onboard(*m) } else { Task::none() };
            return Task::batch([step, import]);
        }
        let Some(o) = self.onboarding.as_mut() else { return Task::none() };
        let c = self.client.clone();
        let id = o.id;
        let answer = move |m: Msg| Message::Onboard(Msg::Answer(id, Box::new(m)));
        match m {
            Msg::Start(..) | Msg::Answer(..) => Task::none(), // both are done above
            Msg::Next | Msg::Skip => {
                let skip = matches!(m, Msg::Skip);
                let mut tasks = Vec::new();
                match o.step {
                    // Continue saves the picks (only if they changed); Skip leaves them as they were.
                    Step::Taste if !skip && o.picks != o.saved => {
                        o.saved = o.picks.clone();
                        let picks = o.picks.clone();
                        tasks.push(Task::perform(async move { c.taste_seed(&picks).await.map(|_| ()).map_err(err) }, move |r| {
                            answer(Msg::Seeded(r))
                        }));
                    }
                    // Continue with a pasted link starts its import, unless that one is running, done, or broke off half way (Return in the
                    // field tries that again); it keeps going on the next steps.
                    Step::Playlists
                        if !skip
                            && !o.link.trim().is_empty()
                            && (o.import.is_none() || o.refused().is_some() || o.imported.as_deref() != Some(o.link.trim())) =>
                    {
                        tasks.push(self.onboard(Msg::Import));
                    }
                    Step::Done => return self.onboard(Msg::Finish),
                    _ => {}
                }
                let Some(o) = self.onboarding.as_mut() else { return Task::batch(tasks) };
                if let Some(next) = o.step.next() {
                    o.step = next;
                    o.changed = std::time::Instant::now();
                    tasks.push(self.enter_step(next));
                }
                Task::batch(tasks)
            }
            Msg::Back => match o.step.back(o.replay) {
                Some(prev) => {
                    o.step = prev;
                    o.changed = std::time::Instant::now();
                    self.enter_step(prev)
                }
                None => Task::none(),
            },
            Msg::Finish => {
                let sent_picks = !o.saved.is_empty();
                self.onboarding = None;
                let feed = if !sent_picks && matches!(self.feed, Load::Ready(_) | Load::Loading) {
                    Task::none()
                } else {
                    self.load_feed(false)
                };
                Task::batch([self.update(Message::Go(Route::Discover)), feed])
            }
            Msg::Suggested(r) => {
                match r {
                    Ok(s) => {
                        if o.picks.is_empty() && o.saved.is_empty() {
                            o.picks = s.picked.clone();
                            o.saved = s.picked;
                        }
                        o.suggest = Load::Ready(s.artists);
                    }
                    Err(e) => o.suggest = Load::Failed(e),
                }
                self.want_card_covers()
            }
            Msg::Query(q) => {
                o.query = q.clone();
                o.seq += 1;
                if q.trim().is_empty() {
                    o.results = None;
                    return Task::none();
                }
                o.results = Some(Load::Loading);
                let seq = o.seq;
                Task::perform(async move { c.search_kind(q.trim(), "artists", 12).await.map_err(err) }, move |r| {
                    answer(Msg::Searched(seq, r))
                })
            }
            Msg::Searched(seq, r) => {
                if seq != o.seq {
                    return Task::none();
                }
                o.results = Some(r.map_or_else(Load::Failed, Load::Ready));
                self.want_card_covers()
            }
            Msg::Toggle(a) => {
                o.toggle(&a);
                Task::none()
            }
            Msg::Unpick(id) => {
                o.picks.retain(|p| p.artist_id != id);
                Task::none()
            }
            // The first feed is built from the picks; it is ready (or building) by the time "You're all set" shows.
            Msg::Seeded(Ok(())) => {
                self.feed = Load::Loading;
                self.load_feed(true)
            }
            Msg::Seeded(Err(e)) => {
                eprintln!("onboarding: couldn't save the picks: {e}");
                o.seed_failed = true;
                o.saved.clear(); // Continue tries again
                Task::none()
            }
            Msg::Link(s) => {
                o.link = s;
                if !matches!(o.import, Some(Load::Ready(_) | Load::Loading)) {
                    o.import = None;
                }
                Task::none()
            }
            Msg::Import => {
                let link = o.link.trim().to_owned();
                let again = matches!(o.import, Some(Load::Ready(_))) && o.imported.as_deref() == Some(link.as_str());
                if link.is_empty() || again || matches!(o.import, Some(Load::Loading)) {
                    return Task::none();
                }
                o.import = Some(Load::Loading);
                o.imported = Some(link.clone());
                o.playlist = None;
                o.polls = 0;
                o.poll_fails = 0;
                let ask = async move {
                    c.import_playlist(&link, None).await.map_err(|e| match e {
                        // The server allows one import per person at a time (and a few on the server).
                        tapedeck_core::Error::Said(409, _) => {
                            "Another playlist is still importing. Wait for it to finish, then try this link again.".to_owned()
                        }
                        e => err(e),
                    })
                };
                Task::perform(ask, move |r| answer(Msg::Imported(r)))
            }
            Msg::Imported(r) => {
                let poll = r.is_ok();
                o.import = Some(r.map_or_else(Load::Failed, Load::Ready));
                if poll { self.onboard(Msg::Poll) } else { Task::none() }
            }
            Msg::Poll => {
                let Some(Load::Ready(s)) = &o.import else { return Task::none() };
                if o.polls >= IMPORT_POLL_MAX {
                    return Task::none();
                }
                o.polls += 1;
                let pid = s.id.clone();
                Task::perform(async move { c.my_playlist(&pid).await.map_err(err) }, move |r| answer(Msg::PlaylistLoaded(r)))
            }
            Msg::PlaylistLoaded(Ok(p)) => {
                if !matches!(&o.import, Some(Load::Ready(s)) if s.id == p.id) {
                    return Task::none(); // a read of an import started before this one
                }
                o.poll_fails = 0;
                if p.state == "failed" {
                    o.import = Some(Load::Failed("Tapedeck couldn't finish importing that playlist. Try the link again.".into()));
                }
                let shown: Vec<Track> = p.items.iter().take(th::IMPORT_ROWS).map(|i| i.track.clone()).collect();
                o.playlist = Some(p);
                self.want_covers(shown.iter(), PX_SHELF, true)
            }
            Msg::PlaylistLoaded(Err(e)) => {
                eprintln!("onboarding: couldn't read the imported playlist: {e}");
                o.poll_fails += 1;
                if o.poll_fails >= IMPORT_POLL_FAILS {
                    o.import = Some(Load::Failed(
                        "Tapedeck lost touch with the server while importing. The playlist keeps filling there.".into(),
                    ));
                }
                Task::none()
            }
            Msg::Copy => {
                let Some(addr) = self.phone_address() else { return Task::none() };
                if let Some(o) = self.onboarding.as_mut() {
                    o.copied = true;
                }
                iced::clipboard::write(addr)
            }
        }
    }

    /// What a step loads when it opens.
    fn enter_step(&mut self, step: Step) -> Task<Message> {
        match step {
            Step::Welcome => {
                let load = if matches!(self.feed, Load::Idle | Load::Failed(_)) { self.load_feed(false) } else { Task::none() };
                Task::batch([load, self.want_wall_covers()])
            }
            Step::Taste => {
                let Some(o) = self.onboarding.as_mut() else { return Task::none() };
                if !matches!(o.suggest, Load::Idle | Load::Failed(_)) {
                    return self.want_card_covers();
                }
                o.suggest = Load::Loading;
                let c = self.client.clone();
                let id = o.id;
                Task::perform(async move { c.taste_suggest().await.map_err(err) }, move |r| {
                    Message::Onboard(Msg::Answer(id, Box::new(Msg::Suggested(r))))
                })
            }
            Step::Phone => {
                self.refresh_qr();
                Task::none()
            }
            Step::Done => {
                let load = if matches!(self.feed, Load::Idle | Load::Failed(_)) { self.load_feed(false) } else { Task::none() };
                Task::batch([load, self.onboarding_feed_landed()])
            }
            Step::Account | Step::Playlists => Task::none(),
        }
    }

    /// The feed landed while the onboarding shows: the welcome wall and the Done shelf draw from it, at their size.
    pub(crate) fn onboarding_feed_landed(&mut self) -> Task<Message> {
        match self.onboarding_step() {
            Some(Step::Welcome) => self.want_wall_covers(),
            Some(Step::Done) => {
                let first: Vec<Track> = self
                    .feed()
                    .and_then(|f| f.shelves.iter().find(|s| s.items.iter().any(|t| t.cover.is_some())))
                    .map(|s| s.items.iter().filter(|t| t.cover.is_some()).take(th::DONE_COVERS).cloned().collect())
                    .unwrap_or_default();
                self.want_covers(first.iter(), PX_SHELF, true)
            }
            _ => Task::none(),
        }
    }

    fn want_card_covers(&mut self) -> Task<Message> {
        let cards: Vec<Track> = self.onboarding.as_ref().map(|o| o.cards()).unwrap_or_default();
        self.want_covers(cards.iter().take(th::PICK_COLS * th::PICK_ROWS), PX_SHELF, true)
    }

    /// Covers for the replay's welcome wall: the feed's, as many as the wall shows.
    pub(crate) fn wall_tracks(&self) -> Vec<Track> {
        let Some(f) = self.feed() else { return Vec::new() };
        let mut seen = std::collections::HashSet::new();
        f.shelves
            .iter()
            .flat_map(|s| s.items.iter())
            .filter(|t| t.cover.as_ref().is_some_and(|c| seen.insert(c.clone())))
            .take(WALL_ROWS * WALL_COLS)
            .cloned()
            .collect()
    }

    fn want_wall_covers(&mut self) -> Task<Message> {
        let wall = self.wall_tracks();
        self.want_covers(wall.iter(), PX_SHELF, true)
    }

    /// The address another device opens this server at: its own, or for a server on this computer the one on the
    /// network, which the desktop tells the App.
    pub(crate) fn phone_address(&self) -> Option<String> {
        let base = self.client.url("", &[]);
        match base.host_str().unwrap_or("") {
            "localhost" | "127.0.0.1" | "::1" | "[::1]" => self.lan.clone(),
            "" => None,
            _ => Some(base.as_str().trim_end_matches('/').to_owned()),
        }
    }

    /// The QR code for the phone address, made once per address.
    fn refresh_qr(&mut self) {
        let addr = self.phone_address();
        let Some(o) = self.onboarding.as_mut() else { return };
        match addr {
            Some(a) if o.qr.as_ref().is_none_or(|(have, _)| *have != a) => {
                o.qr = qr_code::Data::new(a.as_bytes()).ok().map(|d| (a, d));
            }
            Some(_) => {}
            None => o.qr = None,
        }
    }

    /// Local mode: the Wi-Fi address phones open (`http://<ip>:<port>`), from the desktop's network check.
    pub fn set_lan_address(&mut self, lan: Option<String>) {
        if self.lan != lan {
            self.lan = lan;
            self.refresh_qr();
        }
    }

    /// Whether the onboarding covers the window now.
    pub fn onboarding_step(&self) -> Option<Step> {
        self.onboarding.as_ref().map(|o| o.step)
    }
}

// ---------------------------------------------------------------- shared parts (generic over the message)

/// Rows and columns of the welcome's cover wall that show in the window.
pub const WALL_ROWS: usize = 5;
pub const WALL_COLS: usize = 4;

fn fill<'a>(c: Color) -> impl Fn(&Theme) -> container::Style + 'a {
    move |_| container::Style { background: Some(c.into()), ..Default::default() }
}

fn line<'a, M: 'a>(w: Length, h: Length) -> Element<'a, M> {
    container(Space::new()).width(w).height(h).style(fill(th::LINE)).into()
}

/// A title whose `true` parts are in the accent colour ("Create your **account**").
pub fn title<'a, M: 'a>(parts: &[(&str, bool)], ty: Type) -> Element<'a, M> {
    let spans: Vec<_> =
        parts.iter().map(|&(s, accent)| span(s.to_owned()).color(if accent { th::ACCENT } else { th::TEXT })).collect();
    rich_text(spans)
        .size(ty.size)
        .line_height(iced::widget::text::LineHeight::Absolute(ty.line.into()))
        .font(ty.font)
        .on_link_click(iced::never)
        .into()
}

fn keycap<'a, M: 'a>(fill_c: Color, ink: Color) -> Element<'a, M> {
    container(ico(icon::RETURN, th::KEYCAP_T.size, ink))
        .center(th::KEYCAP_SIZE)
        .style(move |_| container::Style { background: Some(fill_c.into()), border: th::radius(th::R_KEYCAP), ..Default::default() })
        .into()
}

/// The white Continue button with its ↵ keycap; `None` shows it disabled.
pub fn primary<'a, M: Clone + 'a>(label: impl Into<String>, on: Option<M>, width: Length, height: f32) -> Element<'a, M> {
    let a = if on.is_some() { 1.0 } else { th::DISABLED };
    let body = row![
        t(label.into(), th::BUTTON, th::fade(th::INVERSE, a)),
        keycap(th::fade(th::KEYCAP_ON_PRIMARY, a), th::fade(th::KEYCAP_INK_ON_PRIMARY, a))
    ]
    .spacing(th::HINT_GAP)
    .align_y(iced::Center);
    button(container(body).center_x(Length::Fill).center_y(height))
        .padding([0.0, th::PILL_PAD_LG])
        .width(width)
        .height(height)
        .style(move |_, status| button::Style {
            background: Some(Background::Color(th::fade(
                match status {
                    button::Status::Pressed => th::mix(th::TEXT, th::BASE, th::PRESSED_MIX),
                    _ => th::TEXT,
                },
                a,
            ))),
            border: th::radius(th::R_PILL),
            ..Default::default()
        })
        .on_press_maybe(on)
        .into()
}

/// A quiet text button: "‹ Back", "Skip for now".
pub fn quiet<'a, M: Clone + 'a>(label: &'a str, back: bool, on: M) -> Element<'a, M> {
    let mut r = row![].spacing(th::S4).align_y(iced::Center);
    if back {
        r = r.push(ico(icon::CARET_LEFT, th::KEYCAP_T.size, th::TEXT_2));
    }
    r = r.push(t(label, th::SECONDARY, th::TEXT_2));
    button(r)
        .padding(0)
        .style(|_, status| button::Style {
            text_color: if matches!(status, button::Status::Hovered | button::Status::Pressed) { th::TEXT } else { th::TEXT_2 },
            ..Default::default()
        })
        .on_press(on)
        .into()
}

/// The progress capsules under Continue: done, current (wide, accent) and to come, then "3 of 6".
pub fn dots<'a, M: 'a>(step: usize) -> Element<'a, M> {
    let mut r = row![].spacing(th::DOT_GAP).align_y(iced::Center);
    for i in 0..STEPS {
        let (w, c) = if i == step {
            (th::DOT_CURRENT_W, th::ACCENT)
        } else if i < step {
            (th::DOT, th::TEXT_3)
        } else {
            (th::DOT, th::FILL_3)
        };
        r = r.push(container(Space::new()).width(w).height(th::DOT).style(move |_| container::Style {
            background: Some(c.into()),
            border: th::radius(th::DOT / 2.0),
            ..Default::default()
        }));
    }
    row![r, t(format!("{} of {STEPS}", step + 1), th::CAPTION, th::TEXT_2)].spacing(th::S12).align_y(iced::Center).into()
}

/// A text field as the mockups draw it (fill-1, line-2, 10 radius, 40 high).
pub fn field_style(_: &Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(th::FILL_1),
        border: th::border(if focused { th::FILL_3 } else { th::LINE_2 }, th::R_FIELD),
        icon: th::TEXT_3,
        placeholder: th::TEXT_3,
        value: th::TEXT,
        selection: th::SELECTION,
    }
}

/// A field label (12.5 / 500, text-2) with the field under it.
pub fn labeled<'a, M: 'a>(label: impl iced::widget::text::IntoFragment<'a>, field: impl Into<Element<'a, M>>) -> Element<'a, M> {
    column![t(label, th::LABEL, th::TEXT_2), field.into()].spacing(th::LABEL_GAP).into()
}

/// The left pane of a two-pane step.
pub struct Pane<'a, M> {
    pub back: Option<M>,
    pub skip: Option<M>,
    pub title: Element<'a, M>,
    pub sub: &'a str,
    pub content: Element<'a, M>,
    /// A line just above Continue (the server progress on the account step).
    pub above: Option<Element<'a, M>>,
    pub cta: Element<'a, M>,
    /// The step the dots show; `None` hides them (an older install that only needs an account).
    pub step: Option<Step>,
}

/// Direction 1's two panes: copy, controls, Continue and the dots on the left (500 wide, `solid`), the step's
/// live object on the right (on the window gradient).
pub fn two_pane<'a, M: Clone + 'a>(p: Pane<'a, M>, right: Element<'a, M>) -> Element<'a, M> {
    let bar = row![
        match p.back {
            Some(m) => quiet("Back", true, m),
            None => Space::new().into(),
        },
        Space::new().width(Length::Fill),
        match p.skip {
            Some(m) => quiet("Skip for now", false, m),
            None => Space::new().into(),
        },
    ]
    .height(th::ONBOARD_BAR_H)
    .align_y(iced::Center);
    let mut left = column![
        Space::new().height(th::ONBOARD_BAR_TOP),
        bar,
        Space::new().height(Length::Fill),
        p.title,
        Space::new().height(th::S8),
        t(p.sub, th::BODY, th::TEXT_2),
        Space::new().height(th::S24),
        p.content,
        Space::new().height(Length::Fill),
    ];
    if let Some(a) = p.above {
        left = left.push(a).push(Space::new().height(th::S14));
    }
    let foot: Element<'a, M> = match p.step {
        Some(s) => container(dots(s.index())).center_x(Length::Fill).padding([th::DOTS_PAD_Y, 0.0]).into(),
        None => Space::new().height(th::DOTS_PAD_Y * 2.0 + th::DOT).into(),
    };
    let left = left
        .push(p.cta)
        .push(foot)
        .padding(Padding { top: 0.0, right: th::ONBOARD_PAD_X, bottom: 0.0, left: th::ONBOARD_PAD_X })
        .width(th::ONBOARD_LEFT_W - th::LINE_W)
        .height(Length::Fill);
    let left = container(left).height(Length::Fill).style(fill(th::SOLID));
    let right = container(right)
        .center(Length::Fill)
        .clip(true)
        .style(|_| container::Style { background: Some(th::window(th::FALLBACK_A, th::FALLBACK_B)), ..Default::default() });
    row![left, line(Length::Fixed(th::LINE_W), Length::Fill), right].height(Length::Fill).into()
}

/// The account step's right pane: the person's initial in an accent circle, their name, and how each device signs in.
pub fn account_art<'a, M: 'a>(username: &str) -> Element<'a, M> {
    let name = username.trim().to_lowercase();
    let initial: Element<'a, M> = match name.chars().next() {
        Some(ch) => t(ch.to_uppercase().to_string(), th::AVATAR_XL_T, th::ACCENT_INK).into(),
        None => ico(icon::USER, th::AVATAR_XL_T.size, th::ACCENT_INK).into(),
    };
    let avatar = container(initial).center(th::AVATAR_XL).style(|_| container::Style {
        background: Some(th::ACCENT.into()),
        border: th::radius(th::AVATAR_XL / 2.0),
        shadow: th::SHADOW_COVER[0],
        ..Default::default()
    });
    let shown = if name.is_empty() { "Your username".to_owned() } else { name };
    let device = |glyph: char, title: String, sub: &'a str| -> Element<'a, M> {
        row![ico(glyph, th::ICON, th::TEXT_2), column![t(title, th::TITLE, th::TEXT), t(sub, th::SECONDARY, th::TEXT_2)]]
            .spacing(th::S12)
            .align_y(iced::Center)
            .padding([th::S12, th::S16])
            .into()
    };
    let card = container(column![
        device(icon::LAPTOP, format!("This {THIS}"), "Signs in by itself"),
        container(line(Length::Fill, Length::Fixed(th::LINE_W))).padding([0.0, th::S16]),
        device(icon::DEVICE_MOBILE, "Your phone, other computers".into(), "Sign in with this username"),
    ])
    .width(th::ACCOUNT_CARD_W)
    .style(|_| container::Style { background: Some(th::PANEL.into()), border: th::border(th::LINE, th::R_BOX), ..Default::default() });
    column![
        avatar,
        Space::new().height(th::S18),
        t(shown, th::FULL_TITLE, th::TEXT),
        Space::new().height(th::S4),
        t("Owner of this Tapedeck", th::SECONDARY, th::TEXT_2),
        Space::new().height(th::S28),
        card,
    ]
    .align_x(iced::Center)
    .width(th::ACCOUNT_CARD_W)
    .into()
}

/// The quiet server line on the account step: "Getting Tapedeck ready… 42%" over a thin rail.
pub fn progress_line<'a, M: 'a>(label: String, stage: &'a str, frac: f32, done: bool) -> Element<'a, M> {
    let glyph = if done { ico(icon::CHECK_CIRCLE, th::ICON_XS, th::ACCENT) } else { ico(icon::CIRCLE_NOTCH, th::ICON_XS, th::TEXT_2) };
    let head = row![glyph, t(label, th::SECONDARY, th::TEXT_2).width(Length::Fill), t(stage, th::NUM, th::TEXT_3)]
        .spacing(th::S8)
        .align_y(iced::Center);
    let frac = frac.clamp(0.0, 1.0);
    let rail = row![
        // Never 0: a part of 0 is laid out over the whole width, and the bar shows the opposite.
        container(Space::new()).width(Length::FillPortion(((frac * 1000.0) as u16).max(1))).height(th::RAIL_THIN).style(fill(
            if done { th::ACCENT } else { th::TEXT_2 }
        )),
        container(Space::new()).width(Length::FillPortion((((1.0 - frac) * 1000.0) as u16).max(1))).height(th::RAIL_THIN).style(fill(th::RAIL)),
    ];
    column![head, rail].spacing(th::S8).into()
}

/// Direction 2's welcome: a full-bleed wall of real covers behind "Every song you love. No ads.", and a capsule
/// with the step name, the dots and Get started. `tiles` are 150 pt covers in reading order (rows of four);
/// `extra` sits under the three facts (the desktop's folder and "connect to a server" choices).
pub fn welcome<'a, M: Clone + 'a>(tiles: Vec<Element<'a, M>>, start: Option<M>, extra: Option<Element<'a, M>>) -> Element<'a, M> {
    let mut wall = column![].spacing(th::WALL_GAP);
    let mut tiles = tiles.into_iter();
    for _ in 0..WALL_ROWS {
        let mut r = row![].spacing(th::WALL_GAP);
        for _ in 0..WALL_COLS {
            r = r.push(tiles.next().unwrap_or_else(|| {
                container(Space::new())
                    .width(th::WALL_TILE)
                    .height(th::WALL_TILE)
                    .style(|_| container::Style { background: Some(th::COVER_MISSING.into()), border: th::radius(th::R_SHELF_COVER), ..Default::default() })
                    .into()
            }));
        }
        wall = wall.push(r);
    }
    let fade = |angle: f32, stops: &[(f32, f32)]| {
        let mut g = Linear::new(Radians(angle.to_radians()));
        for &(at, a) in stops {
            g = g.add_stop(at, th::fade(th::BASE, a));
        }
        let g = Background::Gradient(Gradient::Linear(g));
        container(Space::new()).width(Length::Fill).height(Length::Fill).style(move |_| container::Style { background: Some(g), ..Default::default() })
    };
    let logo = row![ico(icon::VINYL, th::ICON_LOGO, th::TEXT), t("tapedeck", th::BRAND, th::TEXT)].spacing(th::BRAND_GAP).align_y(iced::Center);
    let fact = |glyph: char, s: String| -> Element<'a, M> {
        row![ico(glyph, th::ICON, th::ACCENT), t(s, th::BODY, th::TEXT)].spacing(th::S12).align_y(iced::Center).height(th::WELCOME_FACT_H).into()
    };
    let mut copy = column![
        title(&[("Every song you love. ", false), ("No ads.", true)], th::HERO),
        Space::new().height(th::S14),
        t(format!("Tapedeck plays the whole YouTube Music catalog, from your own {THIS}."), th::BODY, th::TEXT_2)
            .width(th::WELCOME_SUB_W),
        Space::new().height(th::S20),
        fact(icon::PROHIBIT, "No ads, ever".into()),
        fact(icon::USER_CIRCLE, "No Google, Spotify or Apple account".into()),
        fact(icon::HARD_DRIVES, format!("Music you keep is saved on this {THIS}")),
    ]
    .width(th::WELCOME_COPY_W);
    if let Some(e) = extra {
        copy = copy.push(Space::new().height(th::S20)).push(e);
    }
    let mut step_dots = row![].spacing(th::STEP_DOT_GAP).align_y(iced::Center);
    for i in 0..STEPS {
        let (w, c) = if i == 0 { (th::STEP_DOT_CURRENT_W, th::ACCENT) } else { (th::STEP_DOT, th::FILL_3) };
        step_dots = step_dots.push(container(Space::new()).width(w).height(th::STEP_DOT).style(move |_| container::Style {
            background: Some(c.into()),
            border: th::radius(th::STEP_DOT / 2.0),
            ..Default::default()
        }));
    }
    let capsule = container(
        row![
            column![t("Welcome", th::TITLE_SM, th::TEXT), t(format!("Step 1 of {STEPS}"), th::SECONDARY_SM, th::TEXT_2)],
            Space::new().width(Length::Fill),
            step_dots,
            Space::new().width(th::S12),
            primary("Get started", start, Length::Shrink, th::STEP_BUTTON_H),
        ]
        .spacing(th::S14)
        .align_y(iced::Center),
    )
    .padding([0.0, th::S14])
    .width(th::STEP_CAPSULE_W)
    .center_y(th::CAPSULE_H)
    .style(|_| container::Style {
        background: Some(th::fade(th::SOLID, 0.86).into()),
        border: th::border(th::LINE, th::R_CAPSULE),
        shadow: th::SHADOW_CAPSULE[0],
        ..Default::default()
    });
    stack![
        container(Space::new()).width(Length::Fill).height(Length::Fill).style(fill(th::BASE)),
        pin(wall).x(th::WALL_X).y(th::WALL_Y),
        fade(90.0, &th::WALL_FADE),
        fade(180.0, &[(0.6, 0.0), (1.0, th::WALL_FADE_BOTTOM)]),
        pin(logo).x(th::ONBOARD_PAD_X).y(th::WELCOME_LOGO_TOP),
        pin(copy).x(th::ONBOARD_PAD_X).y(th::WELCOME_COPY_TOP),
        container(capsule).align_bottom(Length::Fill).center_x(Length::Fill).padding(Padding { bottom: th::CAPSULE_BOTTOM, ..Padding::ZERO }),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_go_forward_and_back() {
        assert_eq!(Step::number(1), Some(Step::Welcome));
        assert_eq!(Step::number(6), Some(Step::Done));
        assert_eq!(Step::number(7), None);
        assert_eq!(Step::Welcome.next(), Some(Step::Taste), "the App's welcome is a replay: the account exists");
        assert_eq!(Step::Phone.next(), Some(Step::Done));
        assert_eq!(Step::Taste.back(false), None, "a first run can't go back to the account step");
        assert_eq!(Step::Taste.back(true), Some(Step::Welcome));
        assert!(Step::Playlists.skippable() && !Step::Done.skippable());
    }

    #[test]
    fn toggling_picks_and_unpicks() {
        let mut o = Onboarding::new(Step::Taste, false);
        let a = Track { title: "SZA".into(), artist_id: Some("UCsza".into()), ..Default::default() };
        let no_id = Track { title: "Nobody".into(), ..Default::default() };
        o.toggle(&a);
        o.toggle(&no_id);
        assert_eq!(o.picks, vec![Pick { artist_id: "UCsza".into(), name: "SZA".into(), cover: None }]);
        assert_eq!(o.picks_line(), "1 artist picked.");
        o.toggle(&a);
        assert!(o.picks.is_empty());
    }
}
