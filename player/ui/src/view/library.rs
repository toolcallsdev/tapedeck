//! Downloads: the songs on this server, as a page like any playlist, with a filter (⌘F).

use super::El;
use super::detail::{Band, SONG_COLS, control, songs_and_time};
use super::parts::empty;
use super::shell::tile_art;
use crate::app::{App, Load, Message, Route, library_filter_id};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Cap, Pill};
use iced::Padding;
use iced::widget::{Space, container, row, text_input};

pub(crate) const fn empty_likes_hint(macos: bool) -> &'static str {
    w::platform_str(macos, "Press the heart on a song, or ⌘L while it plays.", "Press the heart on a song, or Ctrl+L while it plays.")
}

impl App {
    pub(crate) fn library_view(&self) -> El<'_> {
        match &self.library {
            Load::Ready(all) if all.is_empty() => {
                return empty(
                    icon::DOWNLOAD,
                    "Nothing downloaded yet",
                    "Songs you download are kept on your server and show up here.",
                    self.may().import.then(|| w::pill(None, "Bring your library", &[], Pill::Primary, false, Some(Message::Go(Route::Import)))),
                );
            }
            Load::Ready(_) => {}
            Load::Failed(e) => return self.failure(e, Message::Go(Route::Library)),
            _ => return self.detail_state(&self.library, Message::Go(Route::Library)).unwrap_or_else(|| Space::new().into()),
        }
        let field = container(
            row![
                w::ico(icon::SEARCH, th::ICON_SEARCH, th::TEXT_2),
                text_input("Find in Downloads", &self.library_filter)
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
        .style(|_| container::Style { background: Some(th::FILL_1.into()), border: th::radius(th::R_SHELL), ..Default::default() });
        let rows = &self.library_shown;
        let q = self.library_filter.trim();
        let meta = if q.is_empty() {
            format!("On your server \u{b7} {}", songs_and_time(rows))
        } else if rows.is_empty() {
            format!("No songs match \u{201c}{q}\u{201d}")
        } else {
            format!("{} match \u{201c}{q}\u{201d}", super::profile::plural(rows.len(), "song"))
        };
        let band = Band {
            art: w::shadow_one(tile_art(icon::DOWNLOAD, th::downloads_tile(), th::BAND_COVER), th::R_SHELF_COVER, th::SHADOW_HERO),
            kind: "Your server",
            title: "Downloads",
            field: None,
            meta: w::one(meta, th::BODY, th::TEXT_2).into(),
            hue: th::DOWNLOADS_HUE,
            controls: self.may().import.then(|| control(icon::PLUS, Some(Message::Go(Route::Import)))).into_iter().chain([field.into()]).collect(),
            notes: Vec::new(),
            notes_h: 0.0,
            can_play: !rows.is_empty(),
        };
        self.songs_page(band, rows, SONG_COLS, true)
    }
}
