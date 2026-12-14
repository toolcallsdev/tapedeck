//! Screens, built from `design/final/` (`screens.md`, the PNGs and `src/app.css`).
//! The shell is here: window tint, Now Playing column or capsule, the content
//! panel with its top bar, toasts and the command pane on top.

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
mod search;
mod settings;
mod system;
pub(crate) mod tour;

use crate::app::{App, DesktopAction, Hover, Load, Menu, Message, NowPlace, Route};
use crate::sleep::Sleep;
use crate::coach::Side;
use tour::Stop;
use crate::covers::{PX_LARGE, PX_SMALL};
use crate::theme::{self as th, icon, motion};
use crate::widgets::{self as w, Cap, Pill};
use iced::widget::{Space, button, column, container, mouse_area, opaque, row, stack, text_input};
use iced::widget::text::Wrapping;
use iced::{Background, Color, Element, Length, Padding};
use std::time::Instant;
use tapedeck_core::{Repeat, Track};

pub(crate) type El<'a> = Element<'a, Message>;
#[cfg(test)]
pub(crate) use library::empty_likes_hint;
#[cfg(test)]
pub(crate) use profile::empty_playlists_hint;
pub(crate) use profile::name_field_id as profile_name_field;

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
        let body: El<'_> = match self.route {
            Route::Login => self.login_view(),
            Route::NowPlaying if self.narrow() => self.now_playing_390(),
            Route::NowPlaying => self.now_playing_view(),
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
            ].align_y(iced::Center).padding([th::S4, th::S12]);
            column![bar, body].into()
        } else { body };
        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style { background: Some(th::window(a, b)), ..Default::default() })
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

    fn shell(&self) -> El<'_> {
        let column_shown = self.column_shown();
        let page = self.page();
        let mut panel = stack![column![self.top_bar(), page].width(Length::Fill).height(Length::Fill)];
        if !column_shown {
            panel = panel.push(
                container(self.capsule())
                    .align_bottom(Length::Fill)
                    .center_x(Length::Fill)
                    .padding(Padding { bottom: th::CAPSULE_BOTTOM, ..Padding::ZERO }),
            );
        }
        if let Some(toast) = self.toast_view() {
            let lift = th::CAPSULE_BOTTOM + if column_shown { th::S8 } else { th::CAPSULE_H + th::S12 };
            panel = panel.push(
                container(toast).align_bottom(Length::Fill).center_x(Length::Fill).padding(Padding { bottom: lift, ..Padding::ZERO }),
            );
        }
        let panel = container(panel)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .style(w::surface(th::PANEL, Some(th::LINE), th::R_PANEL));
        let inset = th::WINDOW_INSET;
        let shell: El<'_> = if column_shown {
            row![self.now_column(), panel]
                .padding(Padding { top: inset, right: inset, bottom: inset, left: 0.0 })
                .height(Length::Fill)
                .into()
        } else {
            container(panel).padding(inset).into()
        };
        let mut layers = stack![shell];
        if let Some(m) = self.account_menu() {
            layers = layers.push(m);
        }
        if let Some(m) = self.desktop_menu_overlay() {
            layers = layers.push(m);
        }
        if let Some(p) = self.palette_overlay() {
            layers = layers.push(p);
        }
        layers.into()
    }

    /// The panel's page for the route, with the offline banner (the wide shell and the 390 layout).
    fn page(&self) -> El<'_> {
        let page: El<'_> = match &self.route {
            Route::Discover => self.discover_view(),
            Route::Queue => self.queue_view(),
            Route::Search => self.search_view(),
            Route::Album(_) => self.album_view(),
            Route::Playlist(_) => self.playlist_view(),
            Route::MyPlaylist(_) => self.my_playlist_view(),
            Route::Artist(_) => self.artist_view(),
            Route::Library => self.library_view(),
            Route::Likes => self.likes_view(),
            Route::History => self.history_view(),
            Route::Activity => self.activity_view(),
            Route::Privacy => self.privacy_view(),
            Route::System => self.system_view(),
            Route::Profile => self.profile_view(),
            Route::Import => self.import_view(),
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
            Load::Ready(w) => (w.username.clone().unwrap_or_else(|| w.account.clone()), format!("Signed in, {} scope", w.scope)),
            Load::Failed(e) => ("Account".to_owned(), e.clone()),
            _ => ("Account".to_owned(), "Checking…".to_owned()),
        };
        let head = container(column![w::one(name, th::TITLE, th::TEXT), w::one(sub, th::SECONDARY, th::TEXT_3)].spacing(th::LINE_GAP))
            .padding([th::S8, th::ROW_PAD_X]);
        let divider = container(Space::new())
            .width(Length::Fill)
            .height(th::LINE_W)
            .style(|_| container::Style { background: Some(th::LINE.into()), ..Default::default() });
        let profile = button(
            container(
                row![w::ico(icon::USER_CIRCLE, th::ICON_SM, th::TEXT_2), w::t("Profile", th::BODY_SM, th::TEXT)]
                    .spacing(th::PANE_ROW_GAP)
                    .align_y(iced::Center),
            )
            .center_y(th::MENU_ROW),
        )
        .padding([0.0, th::ROW_PAD_X])
        .width(Length::Fill)
        .style(w::row_style(false, th::R_CMD_ROW))
        .on_press(Message::Go(Route::Profile));
        let sign_out = button(
            container(
                row![w::ico(icon::SIGN_OUT, th::ICON_SM, th::TEXT_2), w::t("Sign out", th::BODY_SM, th::TEXT)]
                    .spacing(th::PANE_ROW_GAP)
                    .align_y(iced::Center),
            )
            .center_y(th::MENU_ROW),
        )
        .padding([0.0, th::ROW_PAD_X])
        .width(Length::Fill)
        .style(w::row_style(false, th::R_CMD_ROW))
        .on_press(Message::SignOut);
        let card = container(column![head, container(divider).padding([th::S4, 0.0]), profile, sign_out])
            .width(th::MENU_W)
            .padding(th::S6)
            .style(|_| container::Style {
                background: Some(th::SOLID.into()),
                border: th::border(th::LINE_2, th::R_BOX),
                shadow: th::SHADOW_TOAST,
                ..Default::default()
            });
        let scrim = mouse_area(container(Space::new()).width(Length::Fill).height(Length::Fill)).on_press(Message::AccountMenu(false));
        let placed = container(opaque(card)).align_right(Length::Fill).padding(Padding {
            top: th::WINDOW_INSET + th::TOP_BAR - th::S6,
            right: th::WINDOW_INSET + th::S14,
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
            top: th::WINDOW_INSET + th::TOP_BAR - th::S6,
            right: th::WINDOW_INSET + th::S14,
            ..Padding::ZERO
        });
        Some(stack![opaque(scrim), placed].into())
    }

    // ------------------------------------------------------------ Now Playing column

    fn now_column(&self) -> El<'_> {
        let cur = self.queue.current();
        let fade = self.track_fade();
        let playing = self.audio.is_playing();
        let brand = row![
            w::ico(icon::VINYL, th::ICON_LOGO, th::TEXT),
            Space::new().width(th::BRAND_GAP),
            w::t("tapedeck", th::BRAND, th::TEXT),
            Space::new().width(Length::Fill),
            w::icon_button(icon::SIDEBAR, th::ICON, th::TEXT_2, Some(Message::ToggleColumn)),
        ]
        .align_y(iced::Center)
        .height(th::ICON_BUTTON);

        let cover: El<'_> = match cur {
            Some(t) => self.cover_faded(t, PX_LARGE, th::COLUMN_COVER, th::R_PANEL, fade),
            None => w::cover(None, th::COLUMN_COVER, th::R_PANEL, 1.0),
        };
        let cover = w::shadowed(cover, th::R_PANEL, th::SHADOW_COVER);

        let (title, sub): (String, El<'_>) = match cur {
            Some(t) => (t.title.clone(), self.sub_links(t, th::BODY, fade, true, 2)),
            None => ("Nothing playing".to_owned(), w::one(idle_hint(w::IS_MACOS), th::BODY, th::fade(th::TEXT_2, fade)).into()),
        };
        let heart: El<'_> = match cur {
            Some(t) => self.song_buttons(t, NowPlace::Column, th::ICON),
            None => Space::new().width(th::ICON_BUTTON).into(),
        };
        let meta = row![
            column![
                w::one(title, th::COLUMN_TITLE, th::fade(th::TEXT, fade)),
                Space::new().height(th::LINE_GAP),
                sub,
            ]
            .width(Length::Fill),
            heart,
        ]
        .align_y(iced::Alignment::Start);

        let dur = self.duration();
        let times = row![
            w::t(w::fmt_time(self.shown_position()), th::NUM, th::TEXT_2),
            Space::new().width(Length::Fill),
            w::t(if cur.is_some() { w::fmt_time(dur) } else { String::new() }, th::NUM, th::TEXT_2),
        ];
        let transport = row![
            // The play button stands (PLAY_COLUMN - ICON_BUTTON) / 2 above the mic, so the bubble clears it.
            self.tour_at_gap(
                Stop::Lyrics,
                Side::Above,
                (th::PLAY_COLUMN - th::ICON_BUTTON) / 2.0,
                w::icon_button(icon::MIC, th::ICON, th::TEXT_2, Some(Message::Go(Route::NowPlaying))),
            ),
            Space::new().width(Length::Fill),
            w::icon_button(icon::SKIP_BACK, th::ICON_TRANSPORT, th::TEXT, Some(Message::Prev)),
            Space::new().width(Length::Fill),
            w::play_button(playing, th::PLAY_COLUMN, th::ICON_PLAY_COLUMN),
            Space::new().width(Length::Fill),
            w::icon_button(icon::SKIP_FORWARD, th::ICON_TRANSPORT, th::TEXT, Some(Message::Next)),
            Space::new().width(Length::Fill),
            self.volume_button(th::ICON),
        ]
        .align_y(iced::Center);
        let volume = row![
            self.repeat_button(th::ICON, th::ICON_BUTTON),
            self.sleep_button(th::ICON, th::ICON_BUTTON),
            w::ico(icon::SPEAKER_LOW, th::ICON_SM, th::TEXT_3),
            w::volume(self.volume).width(Length::Fill),
            w::ico(icon::SPEAKER, th::ICON_SM, th::TEXT_3),
        ]
        .spacing(th::S8)
        .align_y(iced::Center);

        let top = column![
            brand,
            Space::new().height(th::S12),
            cover,
            Space::new().height(th::S18),
            meta,
            Space::new().height(th::S12),
            w::seek(self.shown_position(), dur),
            Space::new().height(th::S4),
            times,
            Space::new().height(th::S2),
            transport,
            Space::new().height(th::S6),
            volume,
        ]
        .padding(Padding { top: th::S14, right: th::COLUMN_INSET, bottom: 0.0, left: th::COLUMN_INSET });

        let head = row![
            w::t("Up next", th::LABEL, th::TEXT_2),
            Space::new().width(Length::Fill),
            button(w::hint("Queue", &[Cap::Cmd, Cap::K("U")])).padding(0).style(|_, _| button::Style::default()).on_press(Message::Go(Route::Queue)),
        ]
        .align_y(iced::Center)
        .padding(Padding { top: 0.0, right: th::S12, bottom: th::S6, left: th::S12 });
        let start = self.queue.current_index().map_or(0, |i| i + 1);
        let fit = self.column_upnext_fit();
        let rows = self.queue.tracks().iter().enumerate().skip(start).take(fit).map(|(k, t)| self.column_row(k, t));
        let up = column![head, column(rows)]
            .padding(Padding { top: th::S14, right: th::S12, bottom: 0.0, left: th::S12 })
            .height(Length::Fill);
        let mut col = column![top, container(up).clip(true).height(Length::Fill)];
        if let Some(lists) = self.column_playlists() {
            col = col.push(lists);
        }
        container(col)
            .width(th::COLUMN_W)
            .height(Length::Fill)
            .into()
    }

    fn column_row<'a>(&'a self, k: usize, t: &'a Track) -> El<'a> {
        let h = Hover::Column(k);
        let r = row![
            self.cover_of(t, PX_SMALL, th::COVER_ROW, th::R_COVER_MD),
            column![w::one(&t.title, th::TITLE_SM, th::TEXT), w::one(t.artist_line(), th::SECONDARY_SM, th::TEXT_2)]
                .width(Length::Fill),
            w::t(t.duration.map(|d| w::fmt_time(d as f64)).unwrap_or_default(), th::NUM, th::TEXT_2),
        ]
        .spacing(th::S12)
        .align_y(iced::Center);
        let b = button(container(r).center_y(th::ROW))
            .padding([0.0, th::S12])
            .width(Length::Fill)
            .style(w::row_style(false, th::R_ROW))
            .on_press(Message::QueueJump(k));
        mouse_area(b).on_enter(Message::Hover(h)).on_exit(Message::Unhover(h)).into()
    }

    /// The playing song's + and heart, side by side. The + opens "Add to playlist" under it.
    pub(crate) fn song_buttons<'a>(&'a self, t: &'a Track, place: NowPlace, size: f32) -> El<'a> {
        let open = self.menu == Some(Menu::NowAddTo(place));
        let toggle = Message::OpenMenu(if open { None } else { Some(Menu::NowAddTo(place)) });
        let add = w::icon_button(icon::PLUS, size, th::TEXT_2, self.can_add_to_playlist(t).then_some(toggle));
        let add = w::popup(add, open.then(|| self.add_to_menu(t)), Message::OpenMenu(None)).up();
        row![add, self.heart_button(t, size)].spacing(th::S2).align_y(iced::Center).into()
    }

    pub(crate) fn heart_button(&self, t: &Track, size: f32) -> El<'_> {
        let liked = self.is_liked(t);
        let glyph = if liked { w::ico_fill(icon::HEART, size, th::ACCENT) } else { w::ico(icon::HEART, size, th::TEXT_2) };
        w::icon_button_sized(glyph, th::ICON_BUTTON, Some(Message::Like(t.clone())))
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
        let menu = self.speakers.as_ref().map(|names| {
            let picked = self.audio.output_device();
            let mark = |on: bool| if on { icon::CHECK } else { icon::SPEAKER_HIFI };
            let mut rows = vec![w::menu_row(mark(picked.is_none()), "This Mac's current speaker", th::TEXT, Message::PickSpeaker(None))];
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
            rows.push(w::menu_row(icon::TIMER, t.label(Instant::now()), th::ACCENT, close));
            rows.push(w::menu_row(icon::CLOSE, "Turn off sleep timer", th::TEXT, Message::SleepTimer(None)));
        } else {
            for m in [15, 30, 45, 60] {
                rows.push(w::menu_row(icon::TIMER, format!("Sleep in {m} min"), th::TEXT, Message::SleepTimer(Some(Sleep::Minutes(m)))));
            }
            rows.push(w::menu_row(icon::TIMER, "Sleep at the end of this song", th::TEXT, Message::SleepTimer(Some(Sleep::EndOfSong))));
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

    // ------------------------------------------------------------ top bar

    fn top_bar(&self) -> El<'_> {
        let busy = self.busy_jobs();
        let nav = |label: &'static str, route: Option<Route>| -> El<'_> {
            let on = route.as_ref() == Some(&self.route);
            let mut pill = row![w::t(label, th::BUTTON, if on { th::INVERSE } else { th::TEXT_2 })].spacing(th::HINT_GAP).align_y(iced::Center);
            // Activity counts the jobs still queued or running (`.tab .cnt`).
            if route == Some(Route::Activity) && busy > 0 {
                pill = pill.push(
                    container(w::t(busy.to_string(), th::BADGE, th::ACCENT_INK))
                        .center_y(th::BADGE_H)
                        .center_x(Length::Shrink)
                        .padding([0.0, th::BADGE_PAD])
                        .style(|_| container::Style { background: Some(th::ACCENT.into()), border: th::radius(th::R_PILL), ..Default::default() }),
                );
            }
            button(container(pill).center_y(th::NAV_PILL))
                .padding([0.0, th::NAV_PILL_PAD])
                .height(th::NAV_PILL)
                .style(move |_, status| button::Style {
                    background: if on {
                        Some(th::TEXT.into())
                    } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                        Some(th::FILL_1.into())
                    } else {
                        None
                    },
                    text_color: th::TEXT_2,
                    border: th::radius(th::R_PILL),
                    ..Default::default()
                })
                .on_press_maybe(route.map(Message::Go))
                .into()
        };
        let back_on = !self.history_is_empty();
        let hist = row![
            w::icon_button(icon::CARET_LEFT, th::ICON, th::fade(th::TEXT_2, if back_on { 1.0 } else { th::DISABLED }), back_on.then_some(Message::Back)),
            w::icon_button(
                icon::CARET_RIGHT,
                th::ICON,
                th::fade(th::TEXT_2, if self.forward_is_empty() { th::DISABLED } else { 1.0 }),
                (!self.forward_is_empty()).then_some(Message::Forward)
            ),
        ];
        let divider = container(Space::new())
            .width(th::LINE_W)
            .height(th::NAV_DIVIDER_H)
            .style(|_| container::Style { background: Some(th::LINE_2.into()), ..Default::default() });
        let search = if self.search_is_compact() {
            // Too narrow for the full field: a round search button the size of the account button, so the
            // account button stays on screen.
            button(container(w::ico(icon::SEARCH, th::ICON_SEARCH, th::TEXT_2)).center(th::SEARCH_H - 2.0 * th::LINE_W))
                .padding(0)
                .width(th::SEARCH_H)
                .height(th::SEARCH_H)
                .style(|_, status| button::Style {
                    background: Some(if matches!(status, button::Status::Hovered) { th::FILL_2 } else { th::FILL_1 }.into()),
                    border: th::border(th::LINE, th::R_PILL),
                    ..Default::default()
                })
                .on_press(Message::CommandPalette(true))
        } else {
            button(
            row![
                w::ico(icon::SEARCH, th::ICON_SEARCH, th::TEXT_3),
                w::t("Search or paste a link", th::BODY_SM, th::TEXT_3).width(Length::Fill),
                w::keys(&[Cap::Cmd, Cap::K("K")]),
            ]
            .spacing(th::SEARCH_GAP)
            .height(Length::Fill)
            .align_y(iced::Center),
        )
        .padding(Padding { top: 0.0, right: th::SEARCH_PAD_R, bottom: 0.0, left: th::SEARCH_PAD_L })
        .width(th::SEARCH_W)
        .height(th::SEARCH_H)
        .style(|_, status| button::Style {
            background: Some(if matches!(status, button::Status::Hovered) { th::FILL_2 } else { th::FILL_1 }.into()),
            border: th::border(th::LINE, th::R_PILL),
            ..Default::default()
        })
        .on_press(Message::CommandPalette(true))
        };
        // Signed in with a username: the person's initial on an accent circle (ringed on their Profile page).
        let letter = self.whoami.as_ref().and_then(|w| w.username.as_deref()).and_then(profile::initial);
        let on_profile = self.route == Route::Profile;
        let face: El<'_> = match &letter {
            Some(l) => w::t(l.clone(), th::AVATAR_T, th::ACCENT_INK).into(),
            None => w::ico(icon::USER, th::ICON_ACCOUNT, th::TEXT_2).into(),
        };
        let lettered = letter.is_some();
        let who = button(container(face).center(th::SEARCH_H - 2.0 * th::LINE_W))
            .padding(0)
            .width(th::SEARCH_H)
            .height(th::SEARCH_H)
            .style(move |_, _| button::Style {
                background: Some(if lettered { th::ACCENT } else { th::FILL_1 }.into()),
                border: if lettered && on_profile {
                    th::border(th::FOCUS_RING, th::R_PILL)
                } else if lettered {
                    th::radius(th::R_PILL)
                } else {
                    th::border(th::LINE, th::R_PILL)
                },
                ..Default::default()
            })
            .on_press(Message::AccountMenu(self.account.is_none()));
        let mut bar = row![
            hist,
            Space::new().width(th::S6),
            self.tour_at(Stop::Discover, Side::Below, nav("Discover", Some(Route::Discover))),
            self.tour_at(Stop::Library, Side::Below, nav("Library", Some(Route::Library))),
            nav("Likes", Some(Route::Likes)),
            nav("History", Some(Route::History)),
            container(divider).padding([0.0, th::S8]),
            nav("Activity", Some(Route::Activity)),
            nav("Privacy", Some(Route::Privacy)),
            nav("System", Some(Route::System)),
            Space::new().width(Length::Fill),
            self.tour_at(Stop::Search, Side::Below, search.into()),
            Space::new().width(th::S8),
            self.tour_at(Stop::Account, Side::Below, who.into()),
        ]
        .spacing(th::S4)
        .align_y(iced::Center)
        .padding([0.0, th::S14])
        .height(th::TOP_BAR);
        if let Some(dm) = &self.desktop_menu {
            let open = dm.open;
            let more = button(container(w::ico(icon::MORE, th::ICON_ACCOUNT, th::TEXT_2)).center(th::SEARCH_H - 2.0 * th::LINE_W))
                .padding(0)
                .width(th::SEARCH_H)
                .height(th::SEARCH_H)
                .style(move |_, status| button::Style {
                    background: Some(if open || matches!(status, button::Status::Hovered) { th::FILL_2 } else { th::FILL_1 }.into()),
                    border: th::border(th::LINE, th::R_PILL),
                    ..Default::default()
                })
                .on_press(Message::DesktopMenu(!open));
            bar = bar.push(more);
        }
        bar.into()
    }

    // ------------------------------------------------------------ capsule

    fn capsule(&self) -> El<'_> {
        let cur = self.queue.current();
        let fade = self.track_fade();
        let dur = self.duration();
        let panel_w = self.window.width - 2.0 * th::WINDOW_INSET;
        let width = th::CAPSULE_W.min(panel_w - 2.0 * th::S24).max(th::CAPSULE_MIN_W);
        let cover: El<'_> = match cur {
            Some(t) => self.cover_faded(t, PX_SMALL, th::COVER_CAPSULE, th::R_CAPSULE_COVER, fade),
            None => w::cover(None, th::COVER_CAPSULE, th::R_CAPSULE_COVER, 1.0),
        };
        let info = column![
            w::one(cur.map_or("Nothing playing", |t| t.title.as_str()), th::TITLE, th::fade(th::TEXT, fade)),
            match cur {
                Some(t) => self.sub_links(t, th::SECONDARY, fade, false, 3),
                None => Space::new().height(th::SECONDARY.line).into(),
            },
        ]
        .width(th::CAPSULE_INFO_W);
        let transport = row![
            w::icon_button(icon::SKIP_BACK, th::ICON, th::TEXT, Some(Message::Prev)),
            w::play_button(self.audio.is_playing(), th::PLAY_CAPSULE, th::ICON_PLAY_SMALL),
            w::icon_button(icon::SKIP_FORWARD, th::ICON, th::TEXT, Some(Message::Next)),
            self.repeat_button(th::ICON, th::ICON_BUTTON),
        ]
        .spacing(th::S8)
        .align_y(iced::Center);
        let seek = row![
            w::t(w::fmt_time(self.shown_position()), th::NUM, th::TEXT_3),
            w::seek(self.shown_position(), dur),
            w::t(if cur.is_some() { w::fmt_time(dur) } else { String::new() }, th::NUM, th::TEXT_3),
        ]
        .spacing(th::CAPSULE_GAP)
        .align_y(iced::Center)
        .width(Length::Fill);
        let heart: El<'_> = match cur {
            Some(t) => self.song_buttons(t, NowPlace::Capsule, th::ICON),
            None => w::icon_button(icon::HEART, th::ICON, th::TEXT_2, None),
        };
        let end = row![
            heart,
            self.tour_at(Stop::Lyrics, Side::Above, w::icon_button(icon::MIC, th::ICON, th::TEXT_2, Some(Message::Go(Route::NowPlaying)))),
            w::icon_button(icon::QUEUE, th::ICON, th::TEXT_2, Some(Message::Go(Route::Queue))),
            self.volume_button(th::ICON),
        ]
        .spacing(th::S2)
        .align_y(iced::Center);
        // The sleep timer button needs the room the volume slider needs; narrower, it is on the player page.
        let end = if width >= th::CAPSULE_VOLUME_MIN_W {
            end.push(self.sleep_button(th::ICON, th::ICON_BUTTON)).push(w::volume(self.volume).width(th::VOLUME_W))
        } else {
            end
        };
        let end = end
            .push(Space::new().width(th::S2))
            .push(w::icon_button(icon::SIDEBAR, th::ICON, th::TEXT_2, Some(Message::ToggleColumn)));
        let body = container(
            row![cover, info, transport, seek, end]
                .spacing(th::S14)
                .align_y(iced::Center)
                .padding(Padding { top: 0.0, right: th::S12, bottom: 0.0, left: th::CAPSULE_PAD_L }),
        )
        .center_y(th::CAPSULE_H)
        .width(width)
        .style(w::surface(th::SOLID_2, Some(th::LINE_2), th::R_CAPSULE));
        w::shadowed(body, th::R_CAPSULE, th::SHADOW_CAPSULE)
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
        for (k, (label, route)) in sub_parts(t).into_iter().take(if album { 2 } else { 1 }).enumerate() {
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

/// Width of the capsule's parts that never shrink (everything but the seek bar), as `capsule` lays them out:
/// padding, cover, title block, transport, the buttons at the end and the gaps between the five groups. Keep in
/// step with `capsule`; a test checks they leave the seek bar room at the narrowest capsule and where the
/// volume slider and sleep button join.
#[cfg(test)]
fn capsule_fixed_w(with_volume: bool, speaker_picker: bool) -> f32 {
    let pad = th::CAPSULE_PAD_L + th::S12;
    // Previous, Next and Repeat are 32 wide, Play is its own size, with S8 between the four.
    let transport = 3.0 * th::ICON_BUTTON + th::PLAY_CAPSULE + 3.0 * th::S8;
    // Heart, lyrics, queue and the volume button (plus the speaker button when there is one); then the sleep
    // button and the slider when there is room; then a small spacer and the sidebar button; S2 between them all.
    let volume_btn = th::ICON_BUTTON + if speaker_picker { th::S2 + th::ICON_BUTTON } else { 0.0 };
    let mut items = vec![th::ICON_BUTTON, th::ICON_BUTTON, th::ICON_BUTTON, volume_btn];
    if with_volume {
        items.extend([th::ICON_BUTTON, th::VOLUME_W]);
    }
    items.extend([th::S2, th::ICON_BUTTON]);
    let end = items.iter().sum::<f32>() + (items.len() - 1) as f32 * th::S2;
    pad + th::COVER_CAPSULE + th::CAPSULE_INFO_W + transport + end + 4.0 * th::S14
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

    /// The capsule's fixed parts leave the seek bar its minimum room at the
    /// narrowest capsule, and again where the sleep button and volume slider join (with and without a speaker button).
    #[test]
    fn the_capsule_leaves_the_seek_bar_room() {
        let need = th::CAPSULE_SEEK_MIN;
        for picker in [false, true] {
            let room = th::CAPSULE_MIN_W - capsule_fixed_w(false, picker);
            assert!(room >= need, "narrowest capsule, speaker button {picker}: {room} left, {need} needed");
            let room = th::CAPSULE_VOLUME_MIN_W - capsule_fixed_w(true, picker);
            assert!(room >= need, "where the volume slider joins, speaker button {picker}: {room} left, {need} needed");
        }
        // The sleep button and slider join at a width that is itself a real capsule width.
        assert!(th::CAPSULE_VOLUME_MIN_W <= th::CAPSULE_W && th::CAPSULE_MIN_W < th::CAPSULE_VOLUME_MIN_W);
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
