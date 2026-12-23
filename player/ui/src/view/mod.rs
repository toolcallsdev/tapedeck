//! Screens, built from `design/final/` (`screens.md`, the PNGs and `src/app.css`).
//! The shell is here: window tint, Now Playing column or capsule, the content
//! panel with its top bar, toasts and the command pane on top.

mod admin;
pub(crate) mod books;
mod detail;
mod discover;
mod history;
mod import;
mod library;
mod login;
pub(crate) mod narrow;
mod now_playing;
mod onboarding;
mod palette;
mod activity;
mod parts;
mod profile;
pub(crate) mod playlists;
mod queue;
mod wrapped;
mod search;
mod settings;
mod shell;
mod social;
mod system;
pub(crate) mod tour;

use crate::app::{App, DesktopAction, Hover, Load, Menu, Message, NowPlace, Route};
use crate::sleep::Sleep;
use crate::fx;
use crate::onboard::THIS;
use crate::theme::{self as th, icon, motion};
use crate::widgets::{self as w, Pill};
use iced::widget::{Space, button, column, container, mouse_area, opaque, row, stack, text_input};
use iced::widget::text::Wrapping;
use iced::{Background, Color, Element, Length, Padding};
use std::time::{Instant, SystemTime};
use tapedeck_core::{Repeat, Track};

pub(crate) type El<'a> = Element<'a, Message>;
#[cfg(test)]
pub(crate) use library::empty_likes_hint;
#[cfg(test)]
pub(crate) use profile::empty_playlists_hint;
pub(crate) use profile::name_field_id as profile_name_field;
pub(crate) use wrapped::story_size;

/// How many cards the Wrapped story of `r` has.
pub(crate) fn story_len(r: &tapedeck_core::Recap) -> usize {
    wrapped::cards(r).len()
}

pub(crate) const fn idle_hint(macos: bool) -> &'static str {
    w::platform_str(macos, "Pick a song in Discover or press ⌘K", "Pick a song in Discover or press Ctrl+K")
}

/// The repeat button's glyph and colour for each mode: three looks that differ.
pub(crate) fn repeat_look(mode: Repeat) -> (char, Color) {
    match mode {
        Repeat::Off => (icon::REPEAT, th::TEXT_2),
        Repeat::All => (icon::REPEAT, th::ACCENT),
        Repeat::One => (icon::REPEAT_ONCE, th::ACCENT),
    }
}

impl App {
    pub fn view(&self) -> El<'_> {
        // The onboarding covers the whole window (it draws its own backgrounds).
        if let Some(o) = &self.onboarding {
            return self.onboarding_view(o);
        }
        let (a, b) = self.tint.now(self.now.max(Instant::now()));
        // The black window shows between the panels; only the sign-in, player and phone layouts are one tinted sheet.
        let tinted = matches!(self.route, Route::Login | Route::NowPlaying) || self.narrow();
        let body: El<'_> = match self.route {
            Route::Login => self.login_view(),
            Route::NowPlaying => self.over_player(if self.narrow() { self.now_playing_390() } else { self.now_playing_view() }),
            _ if self.narrow() => match self.tour_card() {
                Some(card) => stack![self.shell_390(), card].into(),
                None => self.shell_390(),
            },
            _ => self.shell(),
        };
        let body: El<'_> = if let Some(host) = &self.following {
            let bar = row![
                w::one(format!("Listening along with @{host}"), th::LABEL, th::ACCENT),
                Space::new().width(Length::Fill),
                w::pill(None, "Leave", &[], Pill::Ghost, true, Some(Message::LeaveFollow)),
            ]
            .align_y(iced::Center)
            .padding(Padding { top: th::S4, right: th::S12, bottom: th::S4, left: if self.traffic_lights { th::LIGHTS_W } else { th::S12 } });
            column![self.drag_bar(bar.into()), body].into()
        } else { body };
        // Always a stack, so the page keeps its scroll when the story opens. Over the follow bar too: `card_in` takes the
        // card from the middle of the window.
        let mut layers = stack![body];
        if !matches!(self.route, Route::Login | Route::NowPlaying) && let Some(s) = self.story_overlay() {
            layers = layers.push(s);
        }
        let body: El<'_> = layers.into();
        // The sign-in page has no bar of its own: its top edge moves the window.
        let body: El<'_> = if self.route == Route::Login { stack![body, self.drag_bar(Space::new().width(Length::Fill).height(th::BAR_ROW).into())].into() } else { body };
        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style { background: Some(if tinted { th::window(a, b) } else { th::BASE.into() }), ..Default::default() })
            .into()
    }

    /// A cover from the cache at request size `px`, drawn `size` pt.
    pub(crate) fn cover_of(&self, t: &Track, px: u32, size: f32, r: f32) -> El<'_> {
        self.cover_faded(t, px, size, r, 1.0)
    }

    pub(crate) fn cover_faded(&self, t: &Track, px: u32, size: f32, r: f32, opacity: f32) -> El<'_> {
        let slot = t.cover.as_ref().map(|c| self.covers.get(&(c.clone(), px)));
        w::cover(slot, size, r, opacity)
    }

    /// Opacity of the column / capsule track info while a new track fades in.
    pub(crate) fn track_fade(&self) -> f32 {
        // Before the first frame after a change `now` lags; never draw fully blank.
        if self.now < self.track_start {
            return 1.0;
        }
        motion::out(motion::progress(self.track_start + motion::TRACK_OUT, self.now.max(Instant::now()), motion::TRACK_IN))
    }

    /// `content` as a part of the window's titlebar: a press on its empty space moves the window, a double click zooms it.
    pub(crate) fn drag_bar<'a>(&'a self, content: El<'a>) -> El<'a> {
        mouse_area(content).on_press(Message::WindowDrag).on_double_click(Message::WindowZoom).into()
    }

    /// The panel's page for the route, with the offline banner (the wide shell and the 390 layout).
    pub(crate) fn page(&self) -> El<'_> {
        let page: El<'_> = match &self.route {
            Route::Discover => self.discover_view(),
            Route::Shelf(_) => self.shelf_view(),
            Route::SharedList(_) => self.shared_view(),
            Route::Friends => self.friends_view(),
            Route::Queue => self.queue_view(),
            Route::Search => self.search_view(),
            Route::Album(_) => self.album_view(),
            Route::Playlist(_) => self.playlist_view(),
            Route::MyPlaylist(_) => self.my_playlist_view(),
            Route::Book(_) => self.book_view(),
            Route::Podcast(_) => self.podcast_view(),
            Route::Artist(_) => self.artist_view(),
            Route::Library => self.library_view(),
            Route::Collection => self.collection_view(),
            Route::Likes => self.likes_view(),
            Route::History => self.history_view(),
            Route::Activity => self.activity_view(),
            Route::Settings => self.settings_view(),
            Route::TurnedDown => self.turned_down_view(),
            Route::Privacy => self.privacy_view(),
            Route::System => self.system_view(),
            Route::Profile => self.profile_view(),
            Route::Import => self.import_view(),
            Route::Admin if self.is_admin() => self.admin_view(),
            Route::Admin => admin::not_admin(),
            Route::Login | Route::NowPlaying => Space::new().into(),
        };
        // Offline: the banner under the top bar, and the last page dimmed to 40% and inert.
        match self.offline_banner() {
            Some(banner) => {
                let dim = container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(|_| container::Style { background: Some(th::fade(th::BASE, 1.0 - th::OFFLINE_DIM).into()), ..Default::default() });
                column![
                    container(banner).padding(Padding { top: 0.0, right: th::PANEL_INSET_R, bottom: th::S8, left: th::PANEL_INSET_L }),
                    stack![page, opaque(dim)],
                ]
                .into()
            }
            None => page,
        }
    }

    /// Account menu under the top-bar button: who is signed in, and Sign out.
    fn account_menu(&self) -> Option<El<'_>> {
        let (name, sub) = match self.account.as_ref()? {
            Load::Ready(w) => {
                let user = w.username.as_ref().unwrap_or(&w.account);
                let role = match w.role.as_deref() {
                    Some("owner") => " \u{b7} Owner",
                    Some("admin") => " \u{b7} Admin",
                    _ => "",
                };
                (w.display_name.clone().unwrap_or_else(|| user.clone()), format!("@{user}{role}"))
            }
            Load::Failed(e) => ("Account".to_owned(), e.clone()),
            _ => ("Account".to_owned(), "Checking…".to_owned()),
        };
        let head = container(column![w::one(name, th::TITLE, th::TEXT), w::one(sub, th::SECONDARY, th::TEXT_3)].spacing(th::LINE_GAP))
            .padding([th::S8, th::ROW_PAD_X]);
        let busy = self.busy_jobs();
        let activity = if busy > 0 { format!("Activity \u{b7} {busy} running") } else { "Activity".to_owned() };
        let go = |g: char, label: String, r: Route| w::menu_row(g, label, th::TEXT, Message::Go(r));
        let mut rows = vec![
            head.into(),
            w::menu_divider(),
            go(icon::USER_CIRCLE, "Profile".to_owned(), Route::Profile),
            go(icon::CLOCK_BACK, "Listening history".to_owned(), Route::History),
            go(icon::DOWNLOAD, activity, Route::Activity),
            w::menu_divider(),
            go(icon::GEAR, "Settings".to_owned(), Route::Settings),
        ];
        if let Some(r) = self.manage_route() {
            rows.push(go(icon::HARD_DRIVES, "Manage server".to_owned(), r));
        }
        // Friends and the jam have their button in the top bar; the phone layout has only this menu.
        if self.has_social() && self.narrow() {
            rows.insert(2, go(icon::USERS, "Friends and jams".to_owned(), Route::Friends));
        }
        rows.push(w::menu_divider());
        rows.push(w::menu_row(icon::SIGN_OUT, "Sign out", th::TEXT, Message::SignOut));
        let card = w::menu_box(rows);
        let scrim = mouse_area(container(Space::new()).width(Length::Fill).height(Length::Fill)).on_press(Message::AccountMenu(false));
        let placed = container(opaque(card)).align_right(Length::Fill).padding(Padding {
            top: th::TOP_BAR,
            right: th::S16,
            ..Padding::ZERO
        });
        Some(stack![opaque(scrim), placed].into())
    }

    /// In-app Tapedeck menu under the top-bar button (Windows): server controls, updates and About.
    pub(crate) fn desktop_menu_overlay(&self) -> Option<El<'_>> {
        let dm = self.desktop_menu.as_ref().filter(|m| m.open)?;
        let head: El<'_> = container(
            column![w::one("Tapedeck", th::TITLE, th::TEXT), w::t(dm.lan_line(), th::SECONDARY, th::TEXT_3)].spacing(th::LINE_GAP),
        )
        .padding([th::S8, th::ROW_PAD_X])
        .into();
        let mut rows = vec![
            head,
            w::menu_divider(),
            w::menu_row(icon::REFRESH, "Check for Updates…", th::TEXT, Message::DesktopAction(DesktopAction::CheckUpdates)),
        ];
        if dm.local {
            rows.push(w::menu_row(icon::HARD_DRIVES, "Show Server Log", th::TEXT, Message::DesktopAction(DesktopAction::ShowLog)));
            rows.push(w::menu_row(icon::REFRESH, "Restart Server", th::TEXT, Message::DesktopAction(DesktopAction::RestartServer)));
        }
        rows.push(w::menu_divider());
        rows.push(w::menu_row(icon::TRASH, "Remove Tapedeck Server…", th::DANGER, Message::DesktopAction(DesktopAction::RemoveServer)));
        rows.push(w::menu_row(icon::VINYL, "About Tapedeck", th::TEXT, Message::DesktopAction(DesktopAction::About)));
        let card = w::menu_box(rows);
        let scrim = mouse_area(container(Space::new()).width(Length::Fill).height(Length::Fill)).on_press(Message::DesktopMenu(false));
        let placed = container(opaque(card)).align_right(Length::Fill).padding(Padding {
            top: th::TOP_BAR,
            right: th::S16,
            ..Padding::ZERO
        });
        Some(stack![opaque(scrim), placed].into())
    }

    /// The playing song's + and heart, side by side. The + opens "Add to playlist" under it.
    pub(crate) fn song_buttons<'a>(&'a self, t: &'a Track, place: NowPlace, size: f32) -> El<'a> {
        // A book is not liked or put in a playlist.
        if t.book.is_some() {
            return Space::new().into();
        }
        let open = self.menu == Some(Menu::NowAddTo(place));
        let toggle = Message::OpenMenu(if open { None } else { Some(Menu::NowAddTo(place)) });
        let add = w::icon_button(icon::PLUS, size, th::TEXT_2, self.can_add_to_playlist(t).then_some(toggle));
        let add = w::popup(add, open.then(|| self.add_to_menu(t)), Message::OpenMenu(None)).up();
        row![add, self.heart_button(t, size)].spacing(th::S2).align_y(iced::Center).into()
    }

    pub(crate) fn heart_button(&self, t: &Track, size: f32) -> El<'_> {
        fx::heart(self.is_liked(t), Some(Message::Like(t.clone())), size, th::ICON_BUTTON).into()
    }

    /// Speaker button: click mutes and unmutes (⌘↑ / ⌘↓ step the volume). On the desktop the
    /// speaker picker sits beside it.
    pub(crate) fn volume_button(&self, size: f32) -> El<'_> {
        let g = if self.volume <= 0.0 {
            icon::SPEAKER_MUTE
        } else if self.volume < th::VOLUME_LOW {
            icon::SPEAKER_LOW
        } else {
            icon::SPEAKER
        };
        let mute = w::icon_button(g, size, th::TEXT_2, Some(Message::ToggleMute));
        if !self.speaker_picker {
            return mute;
        }
        row![self.speaker_button(size), mute].spacing(th::S2).align_y(iced::Center).into()
    }

    /// Pick the speaker (AirPlay, Bluetooth, USB, the Mac's own), and the sleep timer.
    fn speaker_button(&self, size: f32) -> El<'_> {
        let open = self.speakers.is_some();
        let tint = if self.sleep.is_some() { th::ACCENT } else { th::TEXT_2 };
        let anchor = w::icon_button(icon::SPEAKER_HIFI, size, tint, Some(Message::SpeakerMenu(!open)));
        self.speaker_popup(anchor)
    }

    /// `anchor` with the open speaker list on it.
    pub(crate) fn speaker_popup<'a>(&'a self, anchor: El<'a>) -> El<'a> {
        let menu = self.speakers.as_ref().map(|names| {
            let picked = self.audio.output_device();
            let mark = |on: bool| if on { icon::CHECK } else { icon::SPEAKER_HIFI };
            let mut rows = vec![w::menu_row(mark(picked.is_none()), format!("This {THIS}'s current speaker"), th::TEXT, Message::PickSpeaker(None))];
            for n in names {
                let on = picked.as_deref() == Some(n.as_str());
                rows.push(w::menu_row(mark(on), n.clone(), th::TEXT, Message::PickSpeaker(Some(n.clone()))));
            }
            if let Some(p) = picked.filter(|p| !names.contains(p)) {
                rows.push(w::menu_row(icon::WARNING, format!("{p} (not connected)"), th::TEXT_3, Message::PickSpeaker(Some(p.clone()))));
            }
            rows.push(w::menu_divider());
            rows.extend(self.sleep_rows(Message::SpeakerMenu(false)));
            w::menu_box(rows)
        });
        w::popup(anchor, menu, Message::SpeakerMenu(false)).into()
    }

    /// The sleep timer's rows: how long is left and Turn off while one runs, else the choices. `close` is what
    /// the "time left" row sends (it only closes the menu it is in).
    fn sleep_rows(&self, close: Message) -> Vec<El<'_>> {
        let mut rows = Vec::new();
        if let Some(t) = self.sleep {
            rows.push(w::menu_row(icon::TIMER, t.label(SystemTime::now(), self.played_unit()), th::ACCENT, close));
            rows.push(w::menu_row(icon::CLOSE, "Turn off sleep timer", th::TEXT, Message::SleepTimer(None)));
        } else {
            for m in [15, 30, 45, 60] {
                rows.push(w::menu_row(icon::TIMER, format!("Sleep in {m} min"), th::TEXT, Message::SleepTimer(Some(Sleep::Minutes(m)))));
            }
            // A book's unit is a longer word, and the whole line has to fit the menu.
            let unit = self.played_unit();
            let end = if unit == "song" { "Sleep at the end of this song".to_owned() } else { format!("End of this {unit}") };
            rows.push(w::menu_row(icon::TIMER, end, th::TEXT, Message::SleepTimer(Some(Sleep::EndOfSong))));
        }
        rows
    }

    /// The sleep timer button of the player controls: it opens the sleep menu, and is accent while a timer runs.
    pub(crate) fn sleep_button(&self, size: f32, hit: f32) -> El<'_> {
        let tint = if self.sleep.is_some() { th::ACCENT } else { th::TEXT_2 };
        let anchor = w::icon_button_sized(w::ico(icon::TIMER, size, tint), hit, Some(Message::SleepMenu(!self.sleep_menu)));
        let menu = self.sleep_menu.then(|| w::menu_box(self.sleep_rows(Message::SleepMenu(false))));
        w::popup(anchor, menu, Message::SleepMenu(false)).into()
    }

    /// The repeat button: grey when off, accent for the whole queue, accent with the "1" glyph for one song.
    pub(crate) fn repeat_button(&self, size: f32, hit: f32) -> El<'_> {
        let (glyph, tint) = repeat_look(self.queue.repeat());
        w::icon_button_sized(w::ico(glyph, size, tint), hit, Some(Message::CycleRepeat))
    }

    // ------------------------------------------------------------ toast

    /// "Can't reach the server at <address>. Trying again in N s." with Retry now.
    fn offline_banner(&self) -> Option<El<'_>> {
        let o = self.offline?;
        let host = self.login.0.trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/');
        let wait = o.next.saturating_duration_since(self.now.max(Instant::now())).as_secs_f32().ceil() as u64;
        let line = if o.checking {
            format!("Can't reach the server at {host}. Checking…")
        } else {
            format!("Can't reach the server at {host}. Trying again in {wait} s.")
        };
        Some(w::banner(line, Some(w::pill(None, "Retry now", &[], Pill::Secondary, true, (!o.checking).then_some(Message::RetryNow)))))
    }

    /// The full-screen player with what can open over it. A message shows at the top: the controls are below.
    fn over_player<'a>(&'a self, player: El<'a>) -> El<'a> {
        let mut layers = stack![player];
        if let Some(toast) = self.toast_view() {
            layers = layers.push(container(toast).center_x(Length::Fill).padding(Padding { top: th::BAR_ROW, ..Padding::ZERO }));
        }
        if let Some(p) = self.palette_overlay() {
            layers = layers.push(p);
        }
        layers.into()
    }

    fn toast_view(&self) -> Option<El<'_>> {
        let (_, text, start) = self.toast.as_ref()?;
        let a = if self.now < *start {
            1.0
        } else {
            motion::out(motion::progress(*start, self.now.max(Instant::now()), motion::TOAST_IN))
        };
        let content: El<'_> = match &self.toast_retry {
            // Error toast: warning glyph, the message, Retry and close.
            Some(retry) => row![
                w::ico(icon::WARNING, th::ICON, th::fade(th::DANGER, a)),
                w::t(text.as_str(), th::BODY_SM, th::fade(th::TEXT, a)),
                w::pill(None, "Retry", &[], Pill::Secondary, true, Some(retry.clone())),
                w::icon_button(icon::CLOSE, th::ICON, th::TEXT_2, Some(Message::ToastClose)),
            ]
            .spacing(th::TOAST_GAP)
            .align_y(iced::Center)
            .into(),
            None => match &self.toast_action {
                // "Deleted Road trip  Undo".
                Some((label, on)) => row![
                    w::t(text.as_str(), th::BODY_SM, th::fade(th::TEXT, a)),
                    w::pill(None, *label, &[], Pill::Secondary, true, Some(on.clone())),
                ]
                .spacing(th::TOAST_GAP)
                .align_y(iced::Center)
                .into(),
                None => w::t(text.as_str(), th::BODY_SM, th::fade(th::TEXT, a)).into(),
            },
        };
        let pad_r = if self.toast_retry.is_some() || self.toast_action.is_some() { th::TOAST_PAD_R } else { th::TOAST_PAD_L };
        let body = container(content)
            .center_y(th::TOAST_H)
            .padding(Padding { top: 0.0, right: pad_r, bottom: 0.0, left: th::TOAST_PAD_L })
            .style(move |_| container::Style {
                background: Some(Background::Color(th::fade(th::SOLID_2, a))),
                border: th::border(th::fade(th::LINE_2, a), th::R_BOX),
                shadow: iced::Shadow { color: th::fade(th::SHADOW_TOAST.color, a), ..th::SHADOW_TOAST },
                ..Default::default()
            });
        // Rises 8 px as it fades in.
        Some(container(body).padding(Padding { top: 0.0, bottom: (1.0 - a) * motion::TOAST_RISE, ..Padding::ZERO }).into())
    }

    pub(crate) fn history_is_empty(&self) -> bool {
        self.nav_depth().0 == 0
    }
    pub(crate) fn forward_is_empty(&self) -> bool {
        self.nav_depth().1 == 0
    }
}

/// The line under the playing song's title, `artists · album` (album left out when unknown), in parts,
/// each with the page a click on it opens (`None`: the id is unknown, plain text).
pub(crate) fn sub_parts(t: &Track) -> Vec<(String, Option<Route>)> {
    // `artist_id` is the first artist's, so a line naming several artists is not a link to one of them.
    let artist = t.artist_id.clone().filter(|_| t.artists.len() <= 1).map(Route::Artist);
    let mut parts = vec![(t.artist_line(), artist)];
    if let Some(a) = t.album.as_ref().filter(|a| !a.is_empty()) {
        parts.push((a.clone(), t.album_id.clone().map(Route::Album)));
    }
    parts
}

impl App {
    /// The `sub_parts` line where the artists open the artist page and the album the album page (`album`
    /// false: artists only); a part brightens to the title colour under the pointer. Parts without an id
    /// stay plain text.
    pub(crate) fn sub_links(&self, t: &Track, ty: th::Type, fade: f32, album: bool, surface: u8) -> El<'_> {
        // Each part takes the width it needs out of what is left, so a long line still ends in "…".
        let mut r = row![].align_y(iced::Center);
        // A book has its chapter and who wrote it there, and the line opens its page.
        let parts = t.book.as_ref().map_or_else(|| sub_parts(t), |b| vec![self.book_link(b)]);
        for (k, (label, route)) in parts.into_iter().take(if album { 2 } else { 1 }).enumerate() {
            if k > 0 {
                // One line always: squeezed by a long artist, a wrapping separator grew the row glyph by glyph.
                r = r.push(w::t(" · ", ty, th::fade(th::TEXT_2, fade)).wrapping(Wrapping::None));
            }
            let part: El<'_> = match route {
                Some(route) => {
                    let h = Hover::Sub(surface, k);
                    let color = if self.hover == Some(h) { th::TEXT } else { th::TEXT_2 };
                    let b = button(w::one(label, ty, th::fade(color, fade)).shrink())
                        .padding(0)
                        .style(|_, _| button::Style::default())
                        .on_press(Message::Go(route));
                    mouse_area(b).on_enter(Message::Hover(h)).on_exit(Message::Unhover(h)).into()
                }
                None => w::one(label, ty, th::fade(th::TEXT_2, fade)).shrink().into(),
            };
            r = r.push(part);
        }
        r.into()
    }
}

pub(crate) fn field_style(_: &iced::Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(th::FILL_1),
        border: th::border(if focused { th::TEXT } else { th::LINE_2 }, th::R_FIELD),
        icon: th::TEXT_3,
        placeholder: th::TEXT_3,
        value: th::TEXT,
        selection: th::SELECTION,
    }
}

/// A transparent text field (the command pane's query).
pub(crate) fn bare_field(_: &iced::Theme, _: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: iced::Border::default(),
        icon: th::TEXT_3,
        placeholder: th::TEXT_3,
        value: th::TEXT,
        selection: th::SELECTION,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(artist_id: Option<&str>, album: Option<&str>, album_id: Option<&str>) -> Track {
        Track {
            title: "Sail".into(),
            artists: vec!["Don Toliver".into()],
            album: album.map(Into::into),
            artist_id: artist_id.map(Into::into),
            album_id: album_id.map(Into::into),
            ..Default::default()
        }
    }

    /// "Don Toliver · NITROUS" under the title: the artist opens the artist page, the album the album page.
    #[test]
    fn sub_line_parts_open_artist_and_album() {
        let t = track(Some("UC1"), Some("NITROUS"), Some("MPRE1"));
        assert_eq!(
            sub_parts(&t),
            vec![
                ("Don Toliver".to_owned(), Some(Route::Artist("UC1".into()))),
                ("NITROUS".to_owned(), Some(Route::Album("MPRE1".into()))),
            ]
        );
        // A missing id leaves that part as plain text.
        let t = track(None, Some("NITROUS"), None);
        assert_eq!(sub_parts(&t), vec![("Don Toliver".to_owned(), None), ("NITROUS".to_owned(), None)]);
        let t = track(Some("UC1"), Some("NITROUS"), None);
        assert_eq!(sub_parts(&t)[1], ("NITROUS".to_owned(), None));
        // No album: only the artist part.
        let t = track(Some("UC1"), None, Some("MPRE1"));
        assert_eq!(sub_parts(&t), vec![("Don Toliver".to_owned(), Some(Route::Artist("UC1".into())))]);
        // Several artists share one id (the first's): the joined names are not a link to one of them.
        let mut t = track(Some("UC1"), Some("NITROUS"), Some("MPRE1"));
        t.artists.push("Ye".into());
        assert_eq!(sub_parts(&t)[0], ("Don Toliver, Ye".to_owned(), None));
        assert_eq!(sub_parts(&t)[1].1, Some(Route::Album("MPRE1".into())));
    }
}
