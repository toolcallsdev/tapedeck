//! Tapedeck's own playlists: the page (`Route::MyPlaylist`, built like the playlist page in `detail.rs`:
//! hero, then the Library rows) and the Playlists section of the Now Playing column. Imports fill in
//! while the page polls; the lines under the hero say how far along they are and what was not found.

use super::El;
use super::detail::songs_and_time;
use super::parts::{Act, Cols, list_header};
use crate::app::{App, Message, Note, Route, playlist_name_id, source_label};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Cap, Pill};
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, stack, text_input};
use iced::{Length, Padding};

/// Playlist rows: number, cover, title and artists, album, action slot, time (as the YouTube Music playlist page).
const MY_COLS: Cols =
    Cols { num: true, state: None, cover: true, album: true, dur: true, h: th::ROW, acts: &[Act::Heart, Act::AddTo, Act::More] };

/// "1 song wasn't found on YouTube Music" / "n songs weren't …".
pub(crate) fn missed_line(n: usize) -> String {
    if n == 1 { "1 song wasn't found on YouTube Music".to_owned() } else { format!("{n} songs weren't found on YouTube Music") }
}

/// "Matching songs… n of total" (or "n so far" when the total is unknown).
pub(crate) fn matching_line(n: usize, total: Option<u32>) -> String {
    match total {
        Some(t) => format!("Matching songs\u{2026} {n} of {t}"),
        None => format!("Matching songs\u{2026} {n} so far"),
    }
}

/// Where the person's playlists are listed: in the Now Playing column when it shows, on the Library page when
/// it doesn't (a window under 1100 pt, the column hidden, or the phone layout), nowhere for a token that can't have playlists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlaylistsAt {
    Column,
    Library,
    Nowhere,
}

impl App {
    pub(crate) fn playlists_at(&self) -> PlaylistsAt {
        if self.playlists_forbidden() {
            PlaylistsAt::Nowhere
        } else if self.column_shown() && !self.narrow() {
            // The phone layout has no sidebar, even in a window that is 1100 pt wide but too narrow for the top bar.
            PlaylistsAt::Column
        } else {
            PlaylistsAt::Library
        }
    }

    pub(crate) fn my_playlist_view(&self) -> El<'_> {
        let Route::MyPlaylist(id) = &self.route else { return Space::new().into() };
        if let Some(s) = self.detail_state(&self.my_playlist, Message::Go(Route::MyPlaylist(id.clone()))) {
            return self.detail_page(s);
        }
        let Some(p) = self.open_playlist() else { return Space::new().into() };
        let rows = &self.my_rows;
        let has = !rows.is_empty();
        let title: El<'_> = match &self.pl_edit {
            Some(v) => text_input("Playlist name", v)
                .id(playlist_name_id())
                .on_input(Message::RenameInput)
                .on_submit(Message::RenameSubmit)
                .size(th::HERO.size)
                .font(th::HERO.font)
                .padding([th::S4, th::S8])
                .style(super::field_style)
                .into(),
            None => w::t(p.name.as_str(), th::HERO, th::TEXT).into(),
        };
        let rename = match self.pl_edit {
            Some(_) => w::pill(Some(icon::CHECK), "Save", &[Cap::Ret], Pill::Secondary, false, Some(Message::RenameSubmit)),
            None => w::pill(Some(icon::PENCIL), "Rename", &[], Pill::Secondary, false, Some(Message::RenameStart)),
        };
        let play_caps: &[Cap] = if self.play_has_return() { &[Cap::Ret] } else { &[] };
        let buttons = vec![
            w::pill(Some(icon::PLAY), "Play", play_caps, Pill::Primary, false, has.then_some(Message::PlayRow(0))),
            w::pill(Some(icon::SHUFFLE), "Shuffle", &[], Pill::Secondary, false, has.then_some(Message::Shuffle)),
            rename,
            self.delete_control(),
        ];
        let cover = p.items.first().and_then(|i| i.track.cover.as_ref());
        let art = self.hero_art(cover, th::COVER_HERO, th::R_HERO);
        let hero = self.hero_with(art, source_label(p.source.as_deref()), title, Some(songs_and_time(rows)), buttons, th::HERO_BLOCK);
        let notes = self.playlist_notes();
        let mut head = column![hero];
        for n in &notes {
            head = head.push(self.note(*n));
        }
        let head = head.push(list_header(MY_COLS, None));
        let head_h = self.playlist_head_h() + th::LIST_HEAD;
        let list = self.vlist(head.into(), head_h, rows.len(), th::ROW, |i| self.track_row(i, &rows[i], MY_COLS, true, None));
        self.detail_page(list)
    }

    /// Delete, or once pressed the question in its place (the button becomes the question, nothing pops up):
    /// "Delete playlist?", Cancel, and a red pill you hold for a second while it fills.
    fn delete_control(&self) -> El<'_> {
        if !self.pl_confirm {
            return w::pill(Some(icon::TRASH), "Delete", &[], Pill::GhostDanger, false, Some(Message::DeletePlaylist));
        }
        let held = self.pl_hold.map_or(0.0, |s| {
            (self.now.max(std::time::Instant::now()).saturating_duration_since(s).as_secs_f32() / th::motion::HOLD_DELETE.as_secs_f32()).min(1.0)
        });
        let r = th::radius(th::R_PILL);
        let h = th::BUTTON_H - 2.0 * th::S2;
        let base = container(Space::new()).width(th::HOLD_PILL_W).height(h).style(move |_| container::Style {
            background: Some(th::fade(th::DANGER, 0.14).into()),
            border: r,
            ..Default::default()
        });
        let fill = container(Space::new()).width(th::HOLD_PILL_W * held).height(h).style(move |_| container::Style {
            background: Some(th::fade(th::DANGER, 0.38).into()),
            border: r,
            ..Default::default()
        });
        let label = container(w::t(if held > 0.0 { "Keep holding\u{2026}" } else { "Hold to delete" }, th::BUTTON, th::DANGER))
            .center_x(th::HOLD_PILL_W)
            .center_y(h);
        let hold = mouse_area(stack![base, fill, label])
            .on_press(Message::DeleteHold(true))
            .on_release(Message::DeleteHold(false))
            .on_exit(Message::DeleteHold(false))
            .interaction(iced::mouse::Interaction::Pointer);
        // One outlined pill holds the question, Cancel and the red hold button (uilibrary.dev "Delete pill").
        let cancel = button(container(w::t("Cancel", th::BUTTON, th::TEXT)).center_y(h))
            .padding([0.0, th::S12])
            .style(|_, st| button::Style {
                background: matches!(st, button::Status::Hovered).then(|| th::FILL_1.into()),
                border: th::radius(th::R_PILL),
                ..Default::default()
            })
            .on_press(Message::DeleteCancel);
        container(
            row![container(w::t("Delete playlist?", th::BUTTON, th::TEXT)).padding([0.0, th::S12]), cancel, hold]
                .spacing(th::S2)
                .align_y(iced::Center),
        )
        .padding(th::S2)
        .style(|_| container::Style { border: th::border(th::fade(th::DANGER, 0.45), th::R_PILL), ..Default::default() })
        .into()
    }

    /// Play shows ↵ except while the name is open: then ↵ saves it (the Save pill shows the key).
    pub(crate) fn play_has_return(&self) -> bool {
        self.pl_edit.is_none()
    }

    /// What a failed playlist's Retry sends: `None` while a Retry of it (or an import of its link) is in flight.
    pub(crate) fn retry(&self, p: &tapedeck_core::MyPlaylist) -> Option<Message> {
        let link = p.source_url.clone()?;
        if self.pl_busy.contains(&p.id) || self.pl_busy.contains(&link) {
            return None;
        }
        Some(Message::ImportLink(link, Some(p.id.clone())))
    }

    /// One line under the hero, exactly `n.height()` high.
    fn note(&self, n: Note) -> El<'_> {
        let Some(p) = self.open_playlist() else { return Space::new().into() };
        let line = |glyph: char, color: iced::Color, text: String| -> El<'static> {
            row![w::ico(glyph, th::ICON_XS, color), w::t(text, th::BODY_SM, th::TEXT_2)].spacing(th::HINT_GAP).align_y(iced::Center).into()
        };
        let body: El<'_> = match n {
            Note::Importing(k, total) => line(icon::REFRESH, th::ACCENT, matching_line(k, total)),
            Note::Failed => row![
                line(icon::WARNING, th::DANGER, "Import stopped.".to_owned()),
                match self.retry(p) {
                    Some(on) => w::pill(Some(icon::REFRESH), "Retry", &[], Pill::Secondary, true, Some(on)),
                    // A Retry already on its way: shown busy, and a second press does nothing.
                    None => w::pill(Some(icon::REFRESH), "Retrying\u{2026}", &[], Pill::Secondary, true, None),
                },
            ]
            .spacing(th::S12)
            .align_y(iced::Center)
            .into(),
            Note::Truncated => {
                w::t("Spotify shows only the first 100 songs to apps without an account.", th::BODY_SM, th::TEXT_3).into()
            }
            Note::Missed(k) => {
                let caret = if self.pl_missed { icon::CARET_DOWN } else { icon::CARET_RIGHT };
                button(row![w::t(missed_line(k), th::BODY_SM, th::TEXT_3), w::ico(caret, th::ICON_PAGER, th::TEXT_3)].spacing(th::S6).align_y(iced::Center))
                    .padding(0)
                    .style(|_, _| button::Style::default())
                    .on_press(Message::ToggleMissed)
                    .into()
            }
            Note::MissedLine(k) => container(w::one(p.missed.get(k).map_or("", String::as_str), th::SECONDARY, th::TEXT_3))
                .padding(Padding { left: th::S14, ..Padding::ZERO })
                .into(),
            Note::Empty => w::t("No songs yet. Press + on any song, or right-click it, to add it here.", th::BODY_SM, th::TEXT_3).into(),
        };
        container(body).center_y(n.height()).padding(Padding { left: th::S8, ..Padding::ZERO }).into()
    }

    /// What the Library page's Playlists strip holds, in order: New playlist, Import from a link, then one chip
    /// per playlist. Empty for a token that can't have playlists.
    pub(crate) fn library_playlist_chips(&self) -> Vec<(char, String, Message, Pill)> {
        if self.playlists_forbidden() {
            return Vec::new();
        }
        let mut chips = vec![
            (icon::PLUS, "New playlist".to_owned(), Message::NewPlaylist(None), Pill::Primary),
            (icon::LINK, "Import from a link".to_owned(), Message::ImportPrompt, Pill::Ghost),
        ];
        let rows: &[tapedeck_core::MyPlaylistRow] = self.my_playlists.ready().map_or(&[], |v| v.as_slice());
        for p in rows {
            let label = match p.state.as_str() {
                "importing" => format!("{} \u{b7} importing", p.name),
                "failed" => format!("{} \u{b7} stopped", p.name),
                _ => format!("{} \u{b7} {}", p.name, p.count),
            };
            chips.push((icon::PLAYLIST, label, Message::Go(Route::MyPlaylist(p.id.clone())), Pill::Secondary));
        }
        chips
    }

    /// The Playlists strip of the Library page, for windows too narrow for the Now Playing column: the chips in
    /// a row that scrolls sideways.
    pub(crate) fn library_playlists(&self) -> Option<El<'_>> {
        let chips = self.library_playlist_chips();
        if chips.is_empty() {
            return None;
        }
        let chips = row(chips.into_iter().map(|(glyph, label, on, kind)| w::pill(Some(glyph), label, &[], kind, true, Some(on))))
            .spacing(th::S8)
            .align_y(iced::Center);
        let strip = scrollable(container(chips).padding(Padding { right: th::PANEL_INSET_R, ..Padding::ZERO }))
            .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::hidden()))
            .width(Length::Fill);
        Some(
            row![w::t("Playlists", th::LABEL, th::TEXT_2), strip]
                .spacing(th::S12)
                .align_y(iced::Center)
                .padding(Padding { left: th::S8, ..Padding::ZERO })
                .height(th::BUTTON_SM_H)
                .into(),
        )
    }

    /// The Playlists section of the Now Playing column: each playlist, "New playlist" and "Import from a link".
    /// `None` for a token that can't have playlists (agents get 403); a list that failed for another reason
    /// shows New and Import until it reloads.
    pub(crate) fn column_playlists(&self) -> Option<El<'_>> {
        if self.playlists_forbidden() {
            return None;
        }
        let rows: &[tapedeck_core::MyPlaylistRow] = self.my_playlists.ready().map_or(&[], |v| v.as_slice());
        // New and import stay on the label line, so a short window that scrolls the list still shows them.
        let small = |g: char, on: Message| w::icon_button_sized(w::ico(g, th::ICON_SM, th::TEXT_2), th::BUTTON_SM_H, Some(on));
        let head = row![
            w::t("Playlists", th::LABEL, th::TEXT_2),
            Space::new().width(Length::Fill),
            small(icon::LINK, Message::ImportPrompt),
            small(icon::PLUS, Message::NewPlaylist(None)),
        ]
        .spacing(th::S2)
        .align_y(iced::Center)
        .padding(Padding { top: 0.0, right: th::S4, bottom: th::S2, left: th::S12 });
        let item = |glyph: char, label: String, color: iced::Color, end: El<'static>, on: Message, selected: bool| -> El<'static> {
            button(
                container(
                    row![w::ico(glyph, th::ICON_SM, th::TEXT_2), w::one(label, th::TITLE_SM, color).width(Length::Fill), end]
                        .spacing(th::S12)
                        .align_y(iced::Center),
                )
                .center_y(th::SIDE_ROW),
            )
            .padding([0.0, th::S12])
            .width(Length::Fill)
            .style(w::row_style(selected, th::R_ROW))
            .on_press(on)
            .into()
        };
        let mut list = column![];
        for p in rows {
            let end: El<'static> = match p.state.as_str() {
                "importing" => w::t("Importing\u{2026}", th::SECONDARY_SM, th::TEXT_3).into(),
                "failed" => w::t("Stopped", th::SECONDARY_SM, th::TEXT_3).into(),
                _ => w::t(p.count.to_string(), th::NUM, th::TEXT_3).into(),
            };
            let route = Route::MyPlaylist(p.id.clone());
            let selected = self.route == route;
            list = list.push(item(icon::PLAYLIST, p.name.clone(), th::TEXT, end, Message::Go(route), selected));
        }
        // Only the playlists scroll: New and Import stay pinned below them, so a short window never hides them.
        let none = || -> El<'static> { Space::new().into() };
        let pinned = column![
            item(icon::PLUS, "New playlist".to_owned(), th::TEXT_2, none(), Message::NewPlaylist(None), false),
            item(icon::LINK, "Import from a link".to_owned(), th::TEXT_2, none(), Message::ImportPrompt, false),
        ];
        let scroll = scrollable(list).direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden()));
        // Capped, so the pinned rows below it always stay inside the box.
        let scroll = container(scroll).max_height(self.column_scroll_max());
        Some(
            container(column![head, scroll, pinned])
                .padding(Padding { top: th::S8, right: th::S12, bottom: th::S12, left: th::S12 })
                .max_height(self.column_lists_max())
                .into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_lines_read_well() {
        assert_eq!(missed_line(1), "1 song wasn't found on YouTube Music");
        assert_eq!(missed_line(3), "3 songs weren't found on YouTube Music");
        assert_eq!(matching_line(12, Some(50)), "Matching songs\u{2026} 12 of 50");
        assert_eq!(matching_line(4, None), "Matching songs\u{2026} 4 so far");
    }
}
