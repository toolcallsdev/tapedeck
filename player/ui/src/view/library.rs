//! Library (`library.png`) and Likes (`likes.png`): a page title with tools, a list
//! header, then 48 px rows with a 20 px state slot (owned check or liked heart).
//! Library filters on the client (⌘F); unliking on Likes fades the row out.

use super::El;
use super::detail::songs_and_time;
use super::playlists::PlaylistsAt;
use super::parts::{Act, Cols, Mark, empty, list_header, mix_button, page, page_head};
use crate::app::{App, Load, Message, library_filter_id};
use crate::theme::{self as th, icon, motion};
use crate::widgets::{self as w, Cap, Pill};
use iced::widget::{Space, column, container, row, text_input};
use iced::{Length, Padding};
use std::time::Instant;
use tapedeck_core::DownloadItem;

/// Content panel width from which the Library header has room for its subtitle (a 1280 window with the column).
const SUBTITLE_MIN_W: f32 = 930.0;

pub(crate) const fn empty_likes_hint(macos: bool) -> &'static str {
    w::platform_str(macos, "Press ⌘L while a song plays.", "Press Ctrl+L while a song plays.")
}

const LIBRARY_COLS: Cols =
    Cols { num: false, state: Some(Mark::Owned), cover: true, album: true, dur: true, h: th::ROW, acts: &[Act::Heart, Act::Queue, Act::More] };
const LIKES_COLS: Cols =
    Cols { num: false, state: Some(Mark::Liked), cover: true, album: true, dur: true, h: th::ROW, acts: &[Act::Download, Act::Queue, Act::More] };

impl App {
    pub(crate) fn library_view(&self) -> El<'_> {
        // The filter field looks like the top-bar search pill: glyph, text, ⌘F.
        let field = container(
            row![
                w::ico(icon::SEARCH, th::ICON_SEARCH, th::TEXT_3),
                text_input("Filter", &self.library_filter)
                    .id(library_filter_id())
                    .on_input(Message::LibraryFilter)
                    .size(th::BODY_SM.size)
                    .font(th::BODY_SM.font)
                    .padding(0)
                    .style(super::bare_field),
                w::keys(&[Cap::Cmd, Cap::K("F")]),
            ]
            .spacing(th::SEARCH_GAP)
            .align_y(iced::Center),
        )
        .padding(Padding { top: 0.0, right: th::SEARCH_PAD_R, bottom: 0.0, left: th::SEARCH_PAD_L })
        .center_y(th::SEARCH_H)
        .width(th::FILTER_W)
        .style(|_| container::Style { background: Some(th::FILL_1.into()), border: th::border(th::LINE, th::R_PILL), ..Default::default() });
        let rows = &self.library_shown;
        let tools = row![
            field,
            w::pill(Some(icon::PLAY), "Play all", &[], Pill::Secondary, true, (!rows.is_empty()).then_some(Message::PlayRow(0))),
            w::pill(Some(icon::DOWNLOAD), "Bring your library", &[], Pill::Ghost, true, Some(Message::Go(crate::app::Route::Import))),
        ]
            .spacing(th::S8)
            .align_y(iced::Center);
        // In a narrower panel the header has no room for the subtitle beside the tools; the button would wrap.
        let sub = if self.panel_width() >= SUBTITLE_MIN_W { "Downloaded to Navidrome, newest first" } else { "" };
        let head = page_head("Library", sub, tools.into());
        let body = match &self.library {
            Load::Ready(all) if all.is_empty() => empty(
                icon::MUSIC_NOTES,
                "Nothing downloaded yet",
                "Songs you download land in your Navidrome folder and show up here.",
                Some(w::pill(None, "Search music", &[Cap::Cmd, Cap::K("K")], Pill::Primary, false, Some(Message::CommandPalette(true)))),
            ),
            Load::Ready(_) if rows.is_empty() => {
                empty(icon::SEARCH, format!("No songs match {}", self.library_filter.trim()), "Filter looks at the title, artist and album.", None)
            }
            Load::Ready(_) => self.vlist(list_header(LIBRARY_COLS, None), th::LIST_HEAD, rows.len(), th::ROW, |i| {
                self.track_row(i, &rows[i], LIBRARY_COLS, true, None)
            }),
            Load::Failed(e) => self.failure(e, Message::Go(crate::app::Route::Library)),
            _ => column![list_header(LIBRARY_COLS, None), self.skeleton_rows(th::SKEL_ROWS)].into(),
        };
        // The Now Playing column holds the playlists when it shows; without it they sit here.
        let body = match self.playlists_at() {
            PlaylistsAt::Library => match self.library_playlists() {
                Some(strip) => column![strip, Space::new().height(th::S12), body].height(Length::Fill).into(),
                None => body,
            },
            _ => body,
        };
        page(head, body)
    }

    pub(crate) fn likes_view(&self) -> El<'_> {
        let rows: &[tapedeck_core::Track] = self.likes.ready().map_or(&[], |v| v.as_slice());
        let ids: Vec<DownloadItem> = rows.iter().filter_map(|t| t.video_id.clone()).map(DownloadItem::VideoId).collect();
        let tools = row![
            w::pill(Some(icon::PLAY), "Play all", &[], Pill::Primary, true, (!rows.is_empty()).then_some(Message::PlayRow(0))),
            w::pill(
                Some(icon::DOWNLOAD),
                "Download all",
                &[],
                Pill::Secondary,
                true,
                (!ids.is_empty()).then(|| Message::DownloadMany(ids, "your likes".to_owned())),
            ),
        ]
        .spacing(th::S8)
        .align_y(iced::Center);
        let head = page_head("Likes", songs_and_time(rows), tools.into());
        let now = self.now.max(Instant::now());
        let body = match &self.likes {
            Load::Ready(_) if rows.is_empty() => empty(icon::HEART, "No likes yet", empty_likes_hint(w::IS_MACOS), Some(mix_button())),
            Load::Ready(_) => self.vlist(list_header(LIKES_COLS, None), th::LIST_HEAD, rows.len(), th::ROW, |i| {
                let t = &rows[i];
                // An unliked row fades out over 120 ms before it leaves.
                let a = match t.video_id.as_ref().and_then(|v| self.unliked.get(v)) {
                    Some(s) => 1.0 - motion::progress(*s, now.max(*s), motion::ROW_OUT),
                    None => 1.0,
                };
                self.track_row_faded(i, t, LIKES_COLS, true, None, a)
            }),
            Load::Failed(e) => self.failure(e, Message::Go(crate::app::Route::Likes)),
            _ => column![list_header(LIKES_COLS, None), self.skeleton_rows(th::SKEL_ROWS)].into(),
        };
        page(head, body)
    }
}
