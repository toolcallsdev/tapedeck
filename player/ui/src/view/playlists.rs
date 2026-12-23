//! Tapedeck's own playlists: the page (`Route::MyPlaylist`, built like the playlist page in `detail.rs`:
//! band, controls, songs). Imports fill in
//! while the page polls; the lines under the hero say how far along they are and what was not found.

use super::El;
use super::detail::{Band, SONG_COLS, control, songs_and_time};
use crate::app::{App, Message, Note, Route, playlist_name_id, source_label};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Cap, Pill};
use iced::widget::{Space, button, container, mouse_area, row, stack, text_input};
use iced::Padding;

/// "1 song wasn't found on YouTube Music" / "n songs weren't …".
pub(crate) fn missed_line(n: usize) -> String {
    if n == 1 { "1 song wasn't found on YouTube Music".to_owned() } else { format!("{n} songs weren't found on YouTube Music") }
}

/// "Matching songs… n of total" (or "n so far" when the total is unknown). `n` counts songs the person added too.
pub(crate) fn matching_line(n: usize, total: Option<u32>) -> String {
    match total {
        Some(t) => format!("Matching songs\u{2026} {} of {t}", n.min(t as usize)),
        None => format!("Matching songs\u{2026} {n} so far"),
    }
}

/// Why an import has fewer songs than its link: Spotify's own limit, or Tapedeck's (`IMPORT_LIMIT` on the server).
pub(crate) fn truncated_line(source: Option<&str>) -> &'static str {
    match source {
        Some("spotify") => "Spotify shows only the first 100 songs to apps without an account.",
        _ => "Tapedeck imports only the first 1,000 songs of a playlist.",
    }
}

impl App {
    pub(crate) fn my_playlist_view(&self) -> El<'_> {
        let Route::MyPlaylist(id) = &self.route else { return Space::new().into() };
        if let Some(s) = self.detail_state(&self.my_playlist, Message::Go(Route::MyPlaylist(id.clone()))) {
            return s;
        }
        let Some(p) = self.open_playlist() else { return Space::new().into() };
        let rows = &self.my_rows;
        let has = !rows.is_empty();
        let field: Option<El<'_>> = self.pl_edit.as_ref().map(|v| {
            row![
                text_input("Playlist name", v)
                    .id(playlist_name_id())
                    .on_input(Message::RenameInput)
                    .on_submit(Message::RenameSubmit)
                    .size(th::TITLES[2].size)
                    .font(th::TITLES[2].font)
                    .padding([th::S4, th::S8])
                    .style(super::field_style),
                w::pill(None, "Save", &[Cap::Ret], Pill::Primary, false, Some(Message::RenameSubmit)),
            ]
            .spacing(th::S12)
            .align_y(iced::Center)
            .into()
        });
        let art = match self.playlist_covers(id) {
            c if c.len() >= 4 => w::shadow_one(self.mosaic(c, th::BAND_COVER), th::R_SHELF_COVER, th::SHADOW_HERO),
            _ => match p.items.first().and_then(|i| i.track.cover.as_ref()) {
                Some(c) => self.hero_art(Some(c), th::BAND_COVER, th::R_SHELF_COVER),
                None => super::shell::tile_art(icon::MUSIC_NOTES, th::FILL_1.into(), th::BAND_COVER),
            },
        };
        let mut controls = Vec::new();
        if self.pl_confirm {
            controls.push(self.delete_control());
        } else {
            controls.push(control(icon::SHUFFLE, has.then_some(Message::Shuffle)));
            // Yours: share, rename, delete. Someone else's: keep a copy, or take it out of your library.
            let mine = p.role.as_deref().is_none_or(|r| r == "owner");
            if mine {
                controls.extend(self.share_control(&p.id, &p.name));
            }
            controls.push(self.page_menu(move || {
                let next = w::menu_row(icon::SKIP_FORWARD, "Play next", th::TEXT, Message::PlayNextAll(rows.clone()));
                if mine {
                    vec![
                        next,
                        w::menu_row(icon::PENCIL, "Rename", th::TEXT, Message::RenameStart),
                        w::menu_divider(),
                        w::menu_row(icon::TRASH, "Delete playlist", th::DANGER, Message::DeletePlaylist),
                    ]
                } else {
                    let leave = Message::Social(Box::new(crate::social::Msg::LeaveList(p.id.clone())));
                    vec![next, w::menu_divider(), w::menu_row(icon::CLOSE, "Remove from Your Library", th::TEXT, leave)]
                }
            }));
        }
        let notes = self.playlist_notes();
        let me = self.whoami.as_ref().and_then(|w| w.display_name.clone().or_else(|| w.username.clone()));
        let who = p.by.as_ref().map(|b| b.name.clone()).or(me);
        let songs = songs_and_time(rows);
        let band = Band {
            art,
            kind: source_label(p.source.as_deref()),
            title: &p.name,
            field,
            meta: w::one(who.map_or(songs.clone(), |n| format!("{n} \u{b7} {songs}")), th::BODY, th::TEXT_2).into(),
            hue: self.hue(p.items.first().and_then(|i| i.track.cover.as_ref())),
            controls,
            notes_h: notes.iter().map(|n| n.height()).sum(),
            notes: notes.iter().map(|n| self.note(*n)).collect(),
            can_play: has,
        };
        self.songs_page(band, rows, SONG_COLS, true)
    }

    /// The question Delete asks, in place of the controls (nothing pops up): "Delete playlist?", Cancel, and a red
    /// pill you hold for a second while it fills.
    fn delete_control(&self) -> El<'_> {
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
            Note::Truncated => w::t(truncated_line(p.source.as_deref()), th::BODY_SM, th::TEXT_3).into(),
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_lines_read_well() {
        assert_eq!(missed_line(1), "1 song wasn't found on YouTube Music");
        assert_eq!(missed_line(3), "3 songs weren't found on YouTube Music");
        assert_eq!(matching_line(12, Some(50)), "Matching songs\u{2026} 12 of 50");
        assert_eq!(matching_line(60, Some(50)), "Matching songs\u{2026} 50 of 50", "ten were there before the import");
        assert_eq!(matching_line(4, None), "Matching songs\u{2026} 4 so far");
    }
}
