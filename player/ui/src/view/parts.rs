//! Parts the phase-2 pages share (`app.css` `.hd`, `.sh`, `.lh`, `.row`, `.card`,
//! `.empty`, `.skel`): page and section headers, list headers, track rows with
//! their hover actions and row menu, cover strips, the virtual list long pages
//! scroll in, and the loading / empty states.

use super::El;
use crate::app::{App, Hover, Menu, Message, Route, RowAct, download_item, list_id, open_route};
use crate::covers::{PX_SHELF, PX_SMALL};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Pill};
use iced::widget::text::IntoFragment;
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable};
use iced::{Background, Length, Padding};
use tapedeck_core::{Kind, Track};

/// A hover action in a row's action slot (28 px each, see [`Cols::slot_w`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Act {
    Heart,
    Download,
    /// "+": opens the "Add to playlist" menu right there (Spotify's ⊕).
    AddTo,
    More,
}

/// What a 20 px state slot shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Owned,
    Liked,
}

/// Which columns a track row has (they line up with [`list_header`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cols {
    pub num: bool,
    pub state: Option<Mark>,
    pub cover: bool,
    pub album: bool,
    pub dur: bool,
    pub h: f32,
    pub acts: &'static [Act],
}

impl Cols {
    /// Search, Artist top songs: cover, title and artists, album, time.
    pub const LIST: Cols =
        Cols { num: false, state: None, cover: true, album: true, dur: true, h: th::ROW, acts: &[Act::Heart, Act::Download, Act::AddTo, Act::More] };

    /// Width of the hover action slot: one small button per act, never narrower than three.
    pub fn slot_w(&self) -> f32 {
        let n = self.acts.len() as f32;
        (n * th::BUTTON_SM_H + (n - 1.0).max(0.0) * th::S2).max(th::ACTION_SLOT)
    }
}

/// `.hd`: page title, the line beside it, and tools on the right, bottom-aligned.
pub(crate) fn page_head<'a>(title: impl IntoFragment<'a>, sub: impl IntoFragment<'a>, right: El<'a>) -> El<'a> {
    row![
        w::t(title, th::PAGE_TITLE, th::TEXT),
        container(w::t(sub, th::BODY_SM, th::TEXT_3)).padding(Padding { bottom: th::BASELINE_NUDGE, ..Padding::ZERO }),
        Space::new().width(Length::Fill),
        right,
    ]
    .spacing(th::S12)
    .align_y(iced::Alignment::End)
    .padding(Padding { top: 0.0, right: th::PANEL_INSET_R, bottom: 0.0, left: th::S8 })
    .into()
}

/// A page: header, 20 px, then the body. Content sits 20 px in so rows (8 px padding) line up at 28.
pub(crate) fn page<'a>(head: El<'a>, body: El<'a>) -> El<'a> {
    column![head, Space::new().height(th::S20), body]
        .padding(Padding { top: th::LIST_TOP, right: 0.0, bottom: 0.0, left: th::PANEL_INSET_L - th::S8 })
        .into()
}

/// `.sh`: section title (17 / 600) and tools on the right; 12 px below.
pub(crate) fn section_head<'a>(title: impl IntoFragment<'a>, tools: El<'a>) -> El<'a> {
    column![
        container(row![w::t(title, th::SECTION, th::TEXT), Space::new().width(Length::Fill), tools].align_y(iced::Center))
            .padding(Padding { top: 0.0, right: th::PANEL_INSET_R, bottom: 0.0, left: th::S8 })
            .height(th::SHELF_HEAD - th::S12)
            .center_y(th::SHELF_HEAD - th::S12),
        Space::new().height(th::S12),
    ]
    .into()
}

/// 1 px `line` rule.
pub(crate) fn rule<'a>() -> El<'a> {
    container(Space::new())
        .width(Length::Fill)
        .height(th::LINE_W)
        .style(|_| container::Style { background: Some(th::LINE.into()), ..Default::default() })
        .into()
}

/// `.lh`: 30 px header (rule included) and 4 px under it; columns as [`Cols`].
pub(crate) fn list_header<'a>(c: Cols, extra: Option<(&'a str, f32)>) -> El<'a> {
    let lbl = |s: &'a str| w::t(s, th::LABEL_SM, th::TEXT_3);
    let mut r = row![].spacing(th::S14).align_y(iced::Center);
    if c.num {
        r = r.push(container(lbl("#")).align_right(th::NUM_COL));
    }
    if c.state.is_some() {
        r = r.push(Space::new().width(th::STATE_SLOT));
    }
    if c.cover {
        r = r.push(Space::new().width(th::COVER_ROW));
    }
    r = r.push(container(lbl("Title")).width(Length::FillPortion(14)));
    if c.album {
        r = r.push(container(lbl("Album")).width(Length::FillPortion(10)));
    }
    if let Some((s, wd)) = extra {
        r = r.push(container(lbl(s)).width(wd));
    }
    r = r.push(Space::new().width(c.slot_w()));
    if c.dur {
        r = r.push(container(lbl("Time")).align_right(th::TIME_COL));
    }
    column![
        container(r).center_y(th::LIST_HEADER - th::LINE_W).padding(Padding { top: 0.0, right: th::S12, bottom: 0.0, left: th::S8 }),
        rule(),
        Space::new().height(th::LIST_HEAD - th::LIST_HEADER),
    ]
    .into()
}

/// Duration, right-aligned in the 44 px time column.
pub(crate) fn time_text<'a>(d: Option<u32>) -> El<'a> {
    container(w::t(d.map(|d| w::fmt_time(d as f64)).unwrap_or_default(), th::NUM, th::TEXT_3)).align_right(th::TIME_COL).into()
}

impl App {
    /// One track row of a list page: `i` indexes [`App::list_rows`]. `artists` adds the artist line;
    /// `extra` is an extra column before the action slot.
    pub(crate) fn track_row<'a>(&'a self, i: usize, t: &'a Track, c: Cols, artists: bool, extra: Option<El<'a>>) -> El<'a> {
        self.track_row_faded(i, t, c, artists, extra, 1.0)
    }

    /// [`App::track_row`] drawn at opacity `a` (an unliked row fading out).
    pub(crate) fn track_row_faded<'a>(&'a self, i: usize, t: &'a Track, c: Cols, artists: bool, extra: Option<El<'a>>, a: f32) -> El<'a> {
        let h = Hover::Row(i);
        let menu_open = self.menu.is_some_and(|m| m.on_row(i));
        let hovered = self.hover == Some(h) || menu_open;
        let playing = self.is_playing(t);
        let error = t.video_id.as_ref().and_then(|v| self.row_errors.get(v));
        let title_c = th::fade(if playing { th::ACCENT } else { th::TEXT }, a);
        let mut r = row![].spacing(th::S14).align_y(iced::Center);
        if c.num {
            let n: El<'a> = if playing {
                w::ico(icon::SPEAKER, th::ICON_NOW, th::ACCENT).into()
            } else {
                w::t((i + 1).to_string(), th::NUM, th::TEXT_3).into()
            };
            r = r.push(container(n).align_right(th::NUM_COL));
        }
        if let Some(m) = c.state {
            let g: El<'a> = match m {
                Mark::Owned => w::ico(icon::CHECK_CIRCLE, th::ICON_SM, th::fade(th::ACCENT, a)).into(),
                Mark::Liked => {
                    let liked = self.is_liked(t);
                    let glyph = if liked {
                        w::ico_fill(icon::HEART, th::ICON_SM, th::fade(th::ACCENT, a))
                    } else {
                        w::ico(icon::HEART, th::ICON_SM, th::fade(th::TEXT_3, a))
                    };
                    // Clicking the heart unlikes (Likes page); the row fades out.
                    button(glyph).padding(0).style(|_, _| button::Style::default()).on_press(Message::Like(t.clone())).into()
                }
            };
            r = r.push(container(g).center(th::STATE_SLOT));
        }
        if c.cover {
            let o = if error.is_some() { th::ERROR_COVER } else { a };
            r = r.push(self.cover_faded(t, PX_SMALL, th::COVER_ROW, th::R_COVER_SM, o));
        }
        let mut title = column![w::one(&t.title, th::TITLE, title_c)];
        match error {
            Some(e) => title = title.push(w::one(e.as_str(), th::SECONDARY, th::DANGER)),
            None if artists => title = title.push(w::one(t.artist_line(), th::SECONDARY, th::fade(th::TEXT_2, a))),
            None => {}
        }
        r = r.push(title.width(Length::FillPortion(14)));
        if c.album {
            r = r.push(w::one(t.album.as_deref().unwrap_or(""), th::BODY_SM, th::fade(th::TEXT_2, a)).width(Length::FillPortion(10)));
        }
        if let Some(x) = extra {
            r = r.push(x);
        }
        let slot: El<'a> = if error.is_some() {
            container(w::pill(None, "Retry", &[], Pill::Secondary, true, Some(Message::PlayRow(i)))).align_right(c.slot_w()).into()
        } else if hovered {
            let has_add = c.acts.contains(&Act::AddTo);
            container(row(c.acts.iter().map(|&act| self.row_act_button(i, t, act, has_add))).spacing(th::S2))
                .align_right(c.slot_w())
                .into()
        } else if t.owned && c.state.is_none() {
            container(w::ico(icon::CHECK_CIRCLE, th::ICON_SM, th::fade(th::ACCENT, a))).align_right(c.slot_w()).into()
        } else {
            Space::new().width(c.slot_w()).into()
        };
        r = r.push(slot);
        if c.dur {
            r = r.push(time_text(t.duration));
        }
        let on = match open_route(t) {
            Some(route) => Message::Go(route),
            None => Message::PlayRow(i),
        };
        let failed = error.is_some();
        let b = button(container(r).center_y(c.h))
            .padding(Padding { top: 0.0, right: th::S12, bottom: 0.0, left: th::S8 })
            .width(Length::Fill)
            .style(move |th_, st| {
                let mut s = w::row_style(false, th::R_ROW)(th_, st);
                if failed {
                    s.background = Some(Background::Color(th::ERROR_ROW));
                } else if hovered && s.background.is_none() {
                    s.background = Some(Background::Color(th::FILL_1));
                }
                s
            })
            .on_press(on);
        // Right-click opens the row's menu, as in every desktop music app.
        let area = mouse_area(b).on_enter(Message::Hover(h)).on_exit(Message::Unhover(h));
        let area = if failed { area } else { area.on_right_press(Message::OpenMenu(Some(Menu::Row(i)))) };
        area.into()
    }

    /// Whether this song can go in a playlist: a song with an id, for a person (agent tokens get 403).
    pub(crate) fn can_add_to_playlist(&self, t: &Track) -> bool {
        t.kind == Kind::Song && t.video_id.is_some() && !self.playlists_forbidden()
    }

    /// `has_add`: the row has its own + button, so the "Add to playlist" menu opens there, not under ⋯.
    fn row_act_button<'a>(&'a self, i: usize, t: &'a Track, a: Act, has_add: bool) -> El<'a> {
        let small = |g: char, on: Option<Message>| w::icon_button_sized(w::ico(g, th::ICON_SM, th::TEXT_2), th::BUTTON_SM_H, on);
        match a {
            Act::Heart => {
                let liked = self.is_liked(t);
                let g = if liked { w::ico_fill(icon::HEART, th::ICON_SM, th::ACCENT) } else { w::ico(icon::HEART, th::ICON_SM, th::TEXT_2) };
                w::icon_button_sized(g, th::BUTTON_SM_H, t.video_id.is_some().then(|| Message::Like(t.clone())))
            }
            Act::Download => small(icon::DOWNLOAD, download_item(t).map(|d| Message::Download(d, t.title.clone()))),
            Act::AddTo => {
                let open = self.menu == Some(Menu::AddTo(i));
                let toggle = Message::OpenMenu(if open { None } else { Some(Menu::AddTo(i)) });
                let menu = open.then(|| self.add_to_menu(t));
                w::popup(small(icon::PLUS, self.can_add_to_playlist(t).then_some(toggle)), menu, Message::OpenMenu(None)).into()
            }
            Act::More => {
                let open = self.menu == Some(Menu::Row(i));
                let toggle = Message::OpenMenu(if open { None } else { Some(Menu::Row(i)) });
                let menu = match self.menu {
                    Some(Menu::AddTo(j)) if j == i && !has_add => Some(self.add_to_menu(t)),
                    Some(Menu::Row(j)) if j == i => Some(self.row_menu(i, t)),
                    _ => None,
                };
                w::popup(small(icon::MORE, Some(toggle)), menu, Message::OpenMenu(None)).into()
            }
        }
    }

    /// The row's "more" menu: what applies to this song.
    fn row_menu<'a>(&'a self, i: usize, t: &'a Track) -> El<'a> {
        let mut rows = Vec::new();
        let item = |g: char, label: &'a str, a: RowAct| w::menu_row(g, label, th::TEXT, Message::RowAction(i, a));
        // First, as in Spotify and Apple Music.
        if self.can_add_to_playlist(t) {
            rows.push(item(icon::PLUS, "Add to playlist", RowAct::AddTo));
        }
        if t.kind == Kind::Song {
            rows.push(item(icon::SKIP_FORWARD, "Play next", RowAct::PlayNext));
            rows.push(item(icon::QUEUE, "Add to queue", RowAct::AddToQueue));
            if t.video_id.is_some() {
                rows.push(item(icon::RADIO, "Start radio", RowAct::Radio));
            }
        }
        if t.album_id.is_some() && t.kind != Kind::Album {
            rows.push(item(icon::DISC, "Go to album", RowAct::GoAlbum));
        }
        if t.share_link().is_some() {
            rows.push(item(icon::EXPORT, "Copy link", RowAct::CopyLink));
        }
        if t.artist_id.is_some() {
            rows.push(item(icon::USER, "Go to artist", RowAct::GoArtist));
        }
        if matches!(self.route, Route::MyPlaylist(_)) {
            rows.push(w::menu_row(icon::TRASH, "Remove from playlist", th::DANGER, Message::RowAction(i, RowAct::Remove)));
        }
        if self.is_owner() {
            rows.push(item(icon::EYE_SLASH, "Hide from agents", RowAct::Hide));
        }
        if let Some(job) = t.job.filter(|_| self.is_owner()) {
            rows.push(w::menu_row(icon::UNDO, "Undo this download", th::DANGER, Message::RowAction(i, RowAct::Undo(job))));
        }
        w::menu_box(rows)
    }

    /// "Add to playlist": "New playlist" (made with this song in it), then the newest playlists.
    pub(crate) fn add_to_menu<'a>(&'a self, t: &'a Track) -> El<'a> {
        let lists = self.my_playlists.ready().map_or(&[][..], |v| v.as_slice());
        let here = match &self.route {
            Route::MyPlaylist(id) => Some(id.as_str()),
            _ => None,
        };
        let mut rows: Vec<El<'a>> = vec![
            w::menu_head("Add to playlist"),
            w::menu_row(icon::PLUS, "New playlist", th::TEXT, Message::NewPlaylist(Some(t.clone()))),
        ];
        if lists.iter().any(|p| Some(p.id.as_str()) != here) {
            rows.push(w::menu_divider());
        }
        rows.extend(
            lists
                .iter()
                .filter(|p| Some(p.id.as_str()) != here)
                .take(th::ADD_MENU_ROWS)
                .map(|p| {
                    // Already holds this song: a tick, and picking it says so instead of adding it twice.
                    let held = self.picker_has.as_ref().is_some_and(|(v, ids)| t.video_id.as_ref() == Some(v) && ids.contains(&p.id));
                    if held {
                        w::menu_row(icon::CHECK, p.name.as_str(), th::TEXT, Message::AlreadyIn(p.name.clone()))
                    } else {
                        w::menu_row(icon::PLAYLIST, p.name.as_str(), th::TEXT, Message::AddToPlaylist(p.id.clone(), t.clone()))
                    }
                }),
        );
        w::menu_box(rows)
    }

    /// A 160 px cover card (`.card`) that opens its album, artist or playlist (a song plays).
    pub(crate) fn page_card<'a>(&'a self, t: &'a Track, sub: Option<&'a str>) -> El<'a> {
        let round = t.kind == Kind::Artist;
        let r = if round { th::R_PILL } else { th::R_SHELF_COVER };
        let sub: String = match sub {
            Some(s) => s.to_owned(),
            None if round => "Artist".to_owned(),
            None => t.artist_line(),
        };
        let title_c = if self.is_playing(t) { th::ACCENT } else { th::TEXT };
        let caption = column![
            Space::new().height(th::CAPTION_GAP),
            w::one(&t.title, th::TITLE, title_c),
            Space::new().height(th::CAPTION_LINE_GAP),
            w::one(sub, th::SECONDARY, th::TEXT_2),
        ];
        let caption: El<'a> = if round { container(caption.align_x(iced::Center)).center_x(th::COVER_SHELF).into() } else { caption.into() };
        let body = column![self.cover_of(t, PX_SHELF, th::COVER_SHELF, r), caption].width(th::COVER_SHELF);
        let on = match open_route(t) {
            Some(route) => Some(Message::Go(route)),
            None if t.kind == Kind::Song => Some(Message::PlayList(vec![t.clone()], 0)),
            None => None,
        };
        button(body).padding(0).style(|_, _| button::Style::default()).on_press_maybe(on).into()
    }

    /// A titled shelf of cards that pages sideways (`key` names its page in `strip_page`).
    pub(crate) fn strip<'a>(&'a self, key: &'static str, title: &'a str, items: &'a [Track], sub: Option<&'a str>) -> El<'a> {
        let step = self.cards_per_page();
        let first = self.strip_page.get(key).copied().unwrap_or(0).min(items.len().saturating_sub(1));
        let tools: El<'a> = if items.len() > step {
            row![
                w::pager(icon::CARET_LEFT, (first > 0).then_some(Message::StripPage(key, -1))),
                w::pager(icon::CARET_RIGHT, (first + step < items.len()).then_some(Message::StripPage(key, 1))),
            ]
            .spacing(th::S6)
            .into()
        } else {
            Space::new().into()
        };
        let cards = items.iter().skip(first).take(step + 1).map(|t| self.page_card(t, sub));
        let strip = container(row(cards).spacing(th::SHELF_GAP))
            .padding(Padding { left: th::S8, ..Padding::ZERO })
            .width(Length::Fill)
            .clip(true);
        container(column![section_head(title, tools), strip]).height(th::SHELF + th::SECTION_GAP).into()
    }

    /// A virtual list: `head` (exactly `head_h` high) then `n` rows of `row_h`, scrolled
    /// together; only rows in or near the viewport are built. Uses `keyed_column` so scrolling
    /// keeps each visible row's `EllipsisState` text-shaping cache intact.
    pub(crate) fn vlist<'a>(&'a self, head: El<'a>, head_h: f32, n: usize, row_h: f32, build: impl Fn(usize) -> El<'a>) -> El<'a> {
        let (top, h) = self.list_view;
        let first = ((((top - head_h) / row_h).floor().max(0.0)) as usize).saturating_sub(4).min(n);
        let count = ((h / row_h).ceil() as usize + 8).min(n - first);
        let rows = iced::widget::keyed_column((first..first + count).map(|i| (i, build(i))));
        let list = column![
            container(head).height(head_h),
            Space::new().height(first as f32 * row_h),
            rows,
            Space::new().height((n - first - count) as f32 * row_h + self.list_bottom()),
        ];
        self.list_scroll(list.into())
    }

    /// The scrollable every list page uses (its offset drives the virtual window and covers).
    pub(crate) fn list_scroll<'a>(&'a self, content: El<'a>) -> El<'a> {
        scrollable(container(content).padding(Padding { right: th::S16, ..Padding::ZERO }))
            .id(list_id())
            .on_scroll(Message::ListScrolled)
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden()))
            .height(Length::Fill)
            .into()
    }

    /// Space under the last row: room for the capsule when it shows.
    pub(crate) fn list_bottom(&self) -> f32 {
        if self.column_shown() { th::S24 } else { th::CAPSULE_CLEARANCE }
    }

    /// Skeleton pulse for this frame.
    pub(crate) fn pulse(&self) -> f32 {
        w::pulse(self.now.saturating_duration_since(self.started).as_millis() as f32)
    }

    /// Loading: skeleton rows in the exact place of the list rows (cover, two lines, time).
    pub(crate) fn skeleton_rows<'a>(&'a self, n: usize) -> El<'a> {
        let a = self.pulse();
        column((0..n).map(|k| {
            row![
                w::skel(th::COVER_ROW, th::COVER_ROW, th::R_COVER_SM, a),
                column![
                    w::skel(th::SKEL_LINE_1 - (k % 3) as f32 * th::SKEL_LINE_STEP, th::SKEL_LINE_1_H, th::R_COVER_SM, a),
                    Space::new().height(th::S6),
                    w::skel(th::SKEL_LINE_2, th::SKEL_LINE_2_H, th::R_COVER_SM, a),
                ]
                .width(Length::Fill),
                w::skel(th::SKEL_TIME_W, th::SKEL_LINE_2_H, th::R_COVER_SM, a),
            ]
            .spacing(th::S12)
            .align_y(iced::Center)
            .height(th::ROW)
            .padding(Padding { top: 0.0, right: th::S12 + th::ROW_PAD_X, bottom: 0.0, left: th::S8 })
            .into()
        }))
        .into()
    }

    /// Loading: skeleton of one cover shelf (title, then covers with two caption lines).
    pub(crate) fn skeleton_shelf<'a>(&'a self) -> El<'a> {
        let a = self.pulse();
        let cards = (0..self.cards_per_page()).map(|_| {
            column![
                w::skel(th::COVER_SHELF, th::COVER_SHELF, th::R_SHELF_COVER, a),
                Space::new().height(th::S12),
                w::skel(th::SKEL_CARD_1, th::SKEL_LINE_1_H, th::R_COVER_SM, a),
                Space::new().height(th::S6),
                w::skel(th::SKEL_CARD_2, th::SKEL_LINE_2_H, th::R_COVER_SM, a),
            ]
            .into()
        });
        column![
            container(w::skel(th::SKEL_TITLE_W, th::SKEL_TITLE_H, th::R_COVER_SM, a)).padding(Padding { left: th::S8, ..Padding::ZERO }),
            Space::new().height(th::S14),
            container(row(cards).spacing(th::SHELF_GAP)).padding(Padding { left: th::S8, ..Padding::ZERO }).clip(true),
        ]
        .into()
    }

    /// A failure that blocks the whole page: the empty-state layout with the server's words and Retry. Whole pages
    /// only: like `empty`, it fills its parent, and in one column of a row inside a scrolling page that column lays
    /// out to nothing. A section uses `failure_line`.
    pub(crate) fn failure<'a>(&'a self, e: &'a str, retry: Message) -> El<'a> {
        if e.contains("403") {
            return empty(icon::EYE_SLASH, "Only the owner can see this", "This account signed in with a token that can't open this page.", None);
        }
        empty(icon::WARNING, "Couldn't load this page", e, Some(w::pill(Some(icon::REFRESH), "Retry", &[], Pill::Secondary, false, Some(retry))))
    }

    /// A section's failure, as tall as its words: the server's words and Retry on one line.
    pub(crate) fn failure_line<'a>(&'a self, e: &'a str, retry: Message) -> El<'a> {
        if e.contains("403") {
            return w::t("Only the owner can see this.", th::SECONDARY, th::TEXT_2).into();
        }
        row![
            w::t(format!("Couldn't load this: {e}"), th::SECONDARY, th::TEXT_2).width(Length::Fill),
            w::pill(Some(icon::REFRESH), "Retry", &[], Pill::Secondary, false, Some(retry)),
        ]
        .spacing(th::S12)
        .align_y(iced::Center)
        .into()
    }
}

/// An empty page's "Play a mix" button.
pub(crate) fn mix_button<'a>() -> El<'a> {
    w::pill(Some(icon::PLAY), "Play a mix", &[], Pill::Primary, false, Some(Message::PlayMix))
}

/// `.empty`: icon, title, one sentence, and an optional button, centred.
/// Whole pages only: it fills its parent (see `failure`); a section inside a two-column page uses a line of text.
pub(crate) fn empty<'a>(glyph: char, title: impl IntoFragment<'a>, line: impl IntoFragment<'a>, action: Option<El<'a>>) -> El<'a> {
    let mut c = column![
        w::ico(glyph, th::ICON_EMPTY, th::TEXT_3),
        Space::new().height(th::EMPTY_ICON_GAP),
        w::t(title, th::EMPTY_TITLE, th::TEXT),
        Space::new().height(th::EMPTY_GAP),
        container(w::t(line, th::BODY_SM, th::TEXT_3).align_x(iced::Center)).max_width(th::EMPTY_LINE_W),
    ]
    .align_x(iced::Center);
    if let Some(a) = action {
        c = c.push(Space::new().height(th::EMPTY_BUTTON_GAP)).push(a);
    }
    container(c).center(Length::Fill).padding(Padding { bottom: th::EMPTY_LIFT, ..Padding::ZERO }).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_slot_fits_every_button() {
        // Search, Album and Artist rows have four buttons (heart, download, +, more): 4 x 28 + 3 x 2.
        assert_eq!(Cols::LIST.slot_w(), 118.0);
        let three = Cols { acts: &[Act::Heart, Act::AddTo, Act::More], ..Cols::LIST };
        assert_eq!(three.slot_w(), th::ACTION_SLOT);
    }
}
