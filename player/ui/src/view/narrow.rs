//! The 390 px layout (`discover-390.png`, `now-playing-390.png`), for a phone browser:
//! a 52 px header (wordmark, search, account), the page pills in one sideways row, the
//! page, and a 370 × 60 capsule 12 px above the bottom that opens the player. Discover
//! has its own narrow page; other routes reuse the wide page. The player is one column
//! with a bottom panel for the current lyric lines or Up next.

use super::El;
use super::books::ON_PLAYER;
use crate::app::{App, Load, Message, NpTab, QUICK_PICKS, Route, is_rows_shelf, open_route};
use crate::covers::{PX_LARGE, PX_SHELF, PX_SMALL};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Pill};
use iced::widget::{Space, button, column, container, row, scrollable, stack};
use iced::{Background, Length, Padding};
use tapedeck_core::{Kind, Shelf, Track};

/// The page pills.
pub(crate) const PAGES: [(&str, Route); 5] = [
    ("Home", Route::Discover),
    ("Library", Route::Collection),
    ("History", Route::History),
    ("Activity", Route::Activity),
    ("Settings", Route::Settings),
];

/// A transparent button around `content` (whole-area taps).
fn tap<'a>(content: impl Into<El<'a>>, on: Message) -> El<'a> {
    button(content).padding(0).style(|_, _| button::Style::default()).on_press(on).into()
}

impl App {
    pub(crate) fn shell_390(&self) -> El<'_> {
        let mut header = row![
            Space::new().width(if self.traffic_lights { th::LIGHTS_W - th::HEADER_PAD_L_390 } else { 0.0 }),
            w::ico(icon::VINYL, th::ICON_LOGO, th::TEXT),
            Space::new().width(th::BRAND_GAP),
            w::t("tapedeck", th::BRAND, th::TEXT),
            Space::new().width(Length::Fill),
            w::icon_button_sized(w::ico(icon::SEARCH, th::ICON_390, th::TEXT_2), th::TOUCH, Some(Message::CommandPalette(true))),
            w::icon_button_sized(w::ico(icon::USER, th::ICON_390, th::TEXT_2), th::TOUCH, Some(Message::AccountMenu(self.account.is_none()))),
        ]
        .align_y(iced::Center)
        .height(th::HEADER_390)
        .padding(Padding { top: 0.0, right: th::HEADER_PAD_R_390, bottom: 0.0, left: th::HEADER_PAD_L_390 });
        if let Some(dm) = &self.desktop_menu {
            header = header.push(w::icon_button_sized(
                w::ico(icon::MORE, th::ICON_390, th::TEXT_2),
                th::TOUCH,
                Some(Message::DesktopMenu(!dm.open)),
            ));
        }
        let pills = row(PAGES.iter().map(|(label, route)| {
            let on = *route == self.route;
            button(container(w::t(*label, th::BUTTON, if on { th::INVERSE } else { th::TEXT_2 })).center_y(th::NAV_PILL_390))
                .padding([0.0, th::NAV_PILL_PAD])
                .height(th::NAV_PILL_390)
                .style(move |_, _| button::Style {
                    background: on.then_some(Background::Color(th::TEXT)),
                    border: th::radius(th::R_PILL),
                    ..Default::default()
                })
                .on_press(Message::Go(route.clone()))
                .into()
        }))
        .spacing(th::S4);
        let pills = scrollable(container(pills).padding(Padding { left: th::S12, right: th::S12, ..Padding::ZERO }))
            .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::hidden()))
            .width(Length::Fill);
        let page: El<'_> = if self.route == Route::Discover { self.discover_390() } else { self.page() };
        let mut layers = stack![column![self.drag_bar(header.into()), pills, page].width(Length::Fill).height(Length::Fill)];
        layers = layers.push(
            container(self.capsule_390())
                .align_bottom(Length::Fill)
                .width(Length::Fill)
                .padding(Padding { top: 0.0, right: th::CAPSULE_SIDE_390, bottom: th::CAPSULE_BOTTOM_390, left: th::CAPSULE_SIDE_390 }),
        );
        if let Some(toast) = self.toast_view() {
            layers = layers.push(
                container(toast)
                    .align_bottom(Length::Fill)
                    .center_x(Length::Fill)
                    .padding(Padding { bottom: th::CAPSULE_BOTTOM_390 + th::CAPSULE_H_390 + th::S12, ..Padding::ZERO }),
            );
        }
        if let Some(m) = self.account_menu() {
            layers = layers.push(m);
        }
        if let Some(m) = self.card_menu_overlay() {
            layers = layers.push(m);
        }
        if let Some(m) = self.desktop_menu_overlay() {
            layers = layers.push(m);
        }
        if let Some(p) = self.palette_overlay() {
            layers = layers.push(p);
        }
        if let Some(s) = self.share_overlay() {
            layers = layers.push(s);
        }
        layers.into()
    }

    /// Discover at 390: title, four Quick picks rows with a "more" sheet, then shelves of
    /// 148 px covers that scroll sideways.
    fn discover_390(&self) -> El<'_> {
        let feed = match &self.feed {
            Load::Ready(f) => f,
            Load::Failed(e) => return self.failure(e, Message::RefreshFeed),
            _ => return self.skeleton_rows(th::QUICK_ROWS_390),
        };
        let mut page = column![
            Space::new().height(th::TITLE_TOP_390),
            w::t("Home", th::PAGE_TITLE_390, th::TEXT),
            Space::new().height(th::TITLE_GAP_390),
        ];
        for (si, s) in feed.shelves.iter().enumerate() {
            page = page.push(if is_rows_shelf(&s.id) { self.quick_390(si, s) } else { self.shelf_390(si, s) });
        }
        let page = page.push(Space::new().height(th::CAPSULE_H_390 + th::CAPSULE_BOTTOM_390 + th::S24));
        scrollable(container(page).padding(Padding { left: th::PAGE_INSET_390, ..Padding::ZERO }))
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden()))
            .height(Length::Fill)
            .into()
    }

    fn quick_390<'a>(&'a self, si: usize, s: &'a Shelf) -> El<'a> {
        let head = row![
            w::t(s.title.as_str(), th::SECTION, th::TEXT),
            Space::new().width(Length::Fill),
            w::pill(Some(icon::PLAY), "Play all", &[], Pill::Secondary, true, Some(Message::PlayShelf(si, 0))),
        ]
        .align_y(iced::Center)
        .padding(Padding { right: th::PAGE_INSET_390, ..Padding::ZERO });
        let rows = s.items.iter().take(QUICK_PICKS.min(th::QUICK_ROWS_390)).enumerate().map(|(ii, t)| self.quick_row_390(si, ii, t));
        column![head, Space::new().height(th::S12), column(rows), Space::new().height(th::QUICK_GAP_390)].into()
    }

    fn quick_row_390<'a>(&'a self, si: usize, ii: usize, t: &'a Track) -> El<'a> {
        let more = self.shelf_more(si, ii, t, th::TOUCH);
        let title_c = if self.is_playing(t) { th::ACCENT } else { th::TEXT };
        let body = row![
            self.cover_of(t, PX_SMALL, th::COVER_ROW_390, th::R_COVER_MD),
            column![w::one(&t.title, th::TITLE, title_c), w::one(t.artist_line(), th::SECONDARY, th::TEXT_2)].width(Length::Fill),
        ]
        .spacing(th::S12)
        .align_y(iced::Center);
        let r = row![
            button(container(body).center_y(th::QUICK_ROW_390))
                .padding(0)
                .width(Length::Fill)
                .style(|_, _| button::Style::default())
                .on_press(Message::PlayShelf(si, ii)),
            more,
        ]
        .align_y(iced::Center)
        .padding(Padding { right: th::S8, ..Padding::ZERO });
        r.into()
    }

    fn shelf_390<'a>(&'a self, si: usize, s: &'a Shelf) -> El<'a> {
        let mut head = column![w::t(s.title.as_str(), th::SECTION, th::TEXT)];
        if let Some(sub) = s.subtitle.as_deref().filter(|v| !v.is_empty()) {
            head = head.push(Space::new().height(th::S4)).push(w::one(sub, th::SECONDARY, th::TEXT_3));
        }
        let cards = row(s.items.iter().enumerate().map(|(ii, t)| self.card_390(si, ii, t))).spacing(th::SHELF_GAP_390);
        let strip = scrollable(container(cards).padding(Padding { right: th::PAGE_INSET_390, ..Padding::ZERO }))
            .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::hidden()))
            .width(Length::Fill);
        column![head, Space::new().height(th::S12), strip, Space::new().height(th::SHELF_GAP_Y_390)].into()
    }

    fn card_390<'a>(&'a self, si: usize, ii: usize, t: &'a Track) -> El<'a> {
        let round = t.kind == Kind::Artist;
        let r = if round { th::R_PILL } else { th::R_SHELF_COVER };
        let title_c = if self.is_playing(t) { th::ACCENT } else { th::TEXT };
        let sub = if round { "Artist".to_owned() } else { t.artist_line() };
        let body = column![
            self.cover_of(t, PX_SHELF, th::COVER_SHELF_390, r),
            Space::new().height(th::CAPTION_GAP),
            w::one(&t.title, th::TITLE, title_c),
            Space::new().height(th::CAPTION_LINE_GAP),
            w::one(sub, th::SECONDARY, th::TEXT_2),
        ]
        .width(th::COVER_SHELF_390);
        let on = match open_route(t) {
            Some(route) => Message::Go(route),
            None => Message::PlayShelf(si, ii),
        };
        tap(body, on)
    }

    /// 370 × 60: cover, title and artists, pause, next, and a 2 px progress line; a tap opens the player.
    fn capsule_390(&self) -> El<'_> {
        let cur = self.queue.current();
        let fade = self.track_fade();
        let cover: El<'_> = match cur {
            Some(t) => self.cover_faded(t, PX_SMALL, th::COVER_CAPSULE_390, th::R_CAPSULE_COVER_390, fade),
            None => w::cover(None, th::COVER_CAPSULE_390, th::R_CAPSULE_COVER_390, 1.0),
        };
        let info = column![
            w::one(cur.map_or("Nothing playing", |t| t.title.as_str()), th::TITLE, th::fade(th::TEXT, fade)),
            w::one(cur.map(|t| t.book.as_ref().map_or_else(|| t.artist_line(), |b| self.book_line(b))).unwrap_or_default(), th::SECONDARY, th::fade(th::TEXT_2, fade)),
        ]
        .width(Length::Fill);
        let playing = self.audio.is_playing();
        let body = row![
            tap(row![cover, info].spacing(th::S12).align_y(iced::Center).width(Length::Fill), Message::Go(Route::NowPlaying)),
            w::icon_button_sized(w::ico(if playing { icon::PAUSE } else { icon::PLAY }, th::ICON_CAPSULE_390, th::TEXT), th::TOUCH, Some(Message::TogglePlay)),
            if self.book_on().is_some() {
                self.jump_button(false, th::ICON_390, th::TOUCH, th::TEXT)
            } else {
                w::icon_button_sized(w::ico(icon::SKIP_FORWARD, th::ICON_CAPSULE_390, th::TEXT), th::TOUCH, Some(Message::Next))
            },
        ]
        .spacing(th::S12)
        .align_y(iced::Center);
        let dur = self.duration();
        let part = if dur > 0.0 { (self.shown_position() / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let progress = row![
            container(Space::new()).width(Length::FillPortion(((part * 1000.0) as u16).max(1))).height(th::CAPSULE_LINE_390).style(w::surface(th::TEXT, None, 0.0)),
            container(Space::new())
                .width(Length::FillPortion((((1.0 - part) * 1000.0) as u16).max(1)))
                .height(th::CAPSULE_LINE_390)
                .style(w::surface(th::RAIL_390, None, 0.0)),
        ]
        .padding(Padding { left: th::CAPSULE_LINE_INSET_390, right: th::CAPSULE_LINE_INSET_390, ..Padding::ZERO });
        let card = container(column![container(body).center_y(th::CAPSULE_H_390 - th::CAPSULE_LINE_390).padding([0.0, th::S8]), progress])
            .width(Length::Fill)
            .height(th::CAPSULE_H_390)
            .clip(true)
            .style(|_| container::Style {
                background: Some(th::SOLID_2.into()),
                border: th::border(th::LINE_2, th::R_CAPSULE_390),
                shadow: th::SHADOW_CAPSULE_390,
                ..Default::default()
            });
        card.into()
    }

    /// The player at 390: header, 342 px cover, title and like, seek, transport, and a
    /// bottom panel with the Lyrics / Up next switch.
    pub(crate) fn now_playing_390(&self) -> El<'_> {
        let cur = self.queue.current();
        let fade = self.track_fade();
        let book = self.book_on();
        let from = match &self.playing_from {
            _ if book.is_some() => book.map_or_else(String::new, |b| b.kind().to_owned()),
            Some(f) => format!("Playing from {f}"),
            None => "Now playing".to_owned(),
        };
        let header = row![
            Space::new().width(if self.traffic_lights { th::LIGHTS_W - th::NP_INSET_390 } else { 0.0 }),
            w::icon_button_sized(w::ico(icon::CARET_DOWN, th::ICON_CAPSULE_390, th::TEXT_2), th::TOUCH_NP, Some(Message::Back)),
            container(w::one(from, th::LABEL, th::TEXT_2).shrink()).center_x(Length::Fill),
            w::icon_button_sized(w::ico(icon::MORE, th::ICON_CAPSULE_390, th::TEXT_2), th::TOUCH_NP, Some(Message::Go(Route::Queue))),
        ]
        .align_y(iced::Center)
        .height(th::NP_HEADER_390);
        let header = self.drag_bar(header.into());
        let cover: El<'_> = match cur {
            Some(t) => self.cover_faded(t, PX_LARGE, th::COVER_NP_390, th::R_NP_COVER_390, fade),
            None => w::cover(None, th::COVER_NP_390, th::R_NP_COVER_390, 1.0),
        };
        let (title, sub): (String, El<'_>) = match cur {
            Some(t) => (t.title.clone(), self.sub_links(t, th::NP_SUB_390, fade, true, 1)),
            None => ("Nothing playing".to_owned(), Space::new().height(th::NP_SUB_390.line).into()),
        };
        let heart: El<'_> = match cur.filter(|t| t.book.is_none()) {
            Some(t) => {
                let liked = self.is_liked(t);
                let g = if liked { w::ico_fill(icon::HEART, th::ICON_NP_390, th::ACCENT) } else { w::ico(icon::HEART, th::ICON_NP_390, th::TEXT_2) };
                w::icon_button_sized(g, th::TOUCH_NP, Some(Message::Like(t.clone())))
            }
            None => Space::new().width(th::TOUCH_NP).into(),
        };
        let meta = row![
            column![w::one(title, th::NP_TITLE_390, th::fade(th::TEXT, fade)), sub].width(Length::Fill),
            heart,
        ]
        .align_y(iced::Center);
        let dur = self.duration();
        let times: El<'_> = match self.codec_badge() {
            Some(badge) => row![
                w::t(self.play_time(self.shown_position()), th::NUM, th::TEXT_2),
                Space::new().width(Length::Fill),
                badge,
                Space::new().width(Length::Fill),
                w::t(if cur.is_some() { self.play_time(dur) } else { String::new() }, th::NUM, th::TEXT_2),
            ]
            .align_y(iced::Center)
            .into(),
            None => row![
                w::t(self.play_time(self.shown_position()), th::NUM, th::TEXT_2),
                Space::new().width(Length::Fill),
                w::t(if cur.is_some() { self.play_time(dur) } else { String::new() }, th::NUM, th::TEXT_2),
            ]
            .into(),
        };
        let step = |g: char, back: bool| -> El<'_> {
            if book.is_some() {
                return self.jump_button(back, th::ICON_TRANSPORT_390, th::TOUCH_TRANSPORT, th::TEXT);
            }
            w::icon_button_sized(w::ico(g, th::ICON_TRANSPORT_390, th::TEXT), th::TOUCH_TRANSPORT, Some(if back { Message::Prev } else { Message::Next }))
        };
        let transport = row![
            self.sleep_button(th::ICON_NP_390, th::TOUCH_TRANSPORT),
            Space::new().width(Length::Fill),
            step(icon::SKIP_BACK, true),
            Space::new().width(Length::Fill),
            w::play_button(self.audio.is_playing(), th::PLAY_390, th::ICON_PLAY_390),
            Space::new().width(Length::Fill),
            step(icon::SKIP_FORWARD, false),
            Space::new().width(Length::Fill),
            if book.is_some() { self.speed_button(th::BRAND, th::TOUCH_TRANSPORT) } else { self.repeat_button(th::ICON_NP_390, th::TOUCH_TRANSPORT) },
        ]
        .align_y(iced::Center);
        let top = column![
            header,
            Space::new().height(th::NP_COVER_TOP_390),
            w::shadow_one(cover, th::R_NP_COVER_390, th::SHADOW_NP_COVER_390),
            Space::new().height(th::NP_META_TOP_390),
            meta,
            Space::new().height(th::NP_SEEK_TOP_390),
            w::seek(self.shown_position(), dur),
            Space::new().height(th::S4),
            times,
            Space::new().height(th::S8),
            transport,
            Space::new().height(th::NP_PANEL_TOP_390),
        ]
        .padding([0.0, th::NP_INSET_390]);
        let tabs = w::seg(
            vec![("Lyrics", Some(Message::NowPlayingTab(NpTab::Lyrics))), ("Up next", Some(Message::NowPlayingTab(NpTab::UpNext)))],
            if self.np_tab == NpTab::Lyrics { 0 } else { 1 },
        );
        let lines: Vec<El<'_>> = match self.shown_tab() {
            NpTab::Lyrics => self.lyric_lines_390(),
            NpTab::UpNext => self
                .upcoming()
                .take(th::NP_LYRIC_LINES_390)
                .map(|t| column![w::one(&t.title, th::TITLE, th::TEXT), w::one(t.artist_line(), th::SECONDARY, th::TEXT_2)].into())
                .collect(),
        };
        let chapters = self.playing_chapters(ON_PLAYER);
        // One long recording with nothing queued after it: no empty box under the player.
        if book.is_some() && chapters.is_none() && lines.is_empty() {
            return top.into();
        }
        let inside: El<'_> = if chapters.is_none() && book.is_none() {
            column![tabs, Space::new().height(th::S12), column(lines).spacing(th::NP_LYRIC_GAP_390)].into()
        } else {
            // A book: its chapters, then what was queued after it.
            super::detail::named_scroll(super::books::list_of(ON_PLAYER).0, column(chapters).extend(lines))
        };
        let panel = container(inside)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding { top: th::NP_PANEL_PAD_TOP_390, right: th::NP_PANEL_PAD_X_390, bottom: 0.0, left: th::NP_PANEL_PAD_X_390 })
            .style(|_| container::Style {
                background: Some(th::PANEL.into()),
                border: iced::Border { color: th::LINE, width: th::LINE_W, radius: th::radius_top(th::R_CAPSULE_390) },
                ..Default::default()
            });
        let panel = container(panel).padding([0.0, th::NP_INSET_390 - th::NP_PANEL_OUT_390]).height(Length::Fill);
        column![top, panel].width(Length::Fill).height(Length::Fill).into()
    }

    /// The current lyric line and the next two (plain lyrics: the first three lines).
    fn lyric_lines_390(&self) -> Vec<El<'_>> {
        let Some((_, Load::Ready(Some(l)))) = &self.lyrics else {
            return vec![w::t("No lyrics for this song", th::BODY, th::TEXT_2).into()];
        };
        let first = self.lyric_line.0.unwrap_or(0);
        l.lines
            .iter()
            .skip(first)
            .take(th::NP_LYRIC_LINES_390)
            .enumerate()
            .map(|(k, line)| {
                let color = if k == 0 && l.synced { th::TEXT } else { th::LYRIC_NEXT_390 };
                let words = if line.text.trim().is_empty() { "♪" } else { line.text.as_str() };
                w::t(words, th::LYRIC_390, color).into()
            })
            .collect()
    }
}
