//! History (`history.png`, owner only): day labels, then 48 px rows with cover, title
//! and artist, album, the event as a chip, a remove button on hover and the local time.
//! Only lines in or near the viewport are built.

use super::El;
use super::parts::{empty, mix_button, page, page_head};
use crate::app::{App, HRow, Hover, Load, Message, Route};
use crate::covers::PX_SMALL;
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Pill, Tone};
use iced::widget::{Space, button, column, container, mouse_area, row};
use iced::{Background, Length, Padding};
use tapedeck_core::HistoryEntry;

/// Chip label and colour of an event (`play`, `finish`, `skip`, `like`, `unlike`, `dislike`).
pub(crate) fn event_chip(event: &str) -> (&'static str, Tone) {
    match event {
        "play" => ("Played", Tone::Plain),
        "finish" => ("Finished", Tone::Plain),
        "skip" => ("Skipped", Tone::Warn),
        "like" => ("Liked", Tone::Ok),
        "unlike" => ("Unliked", Tone::Plain),
        "dislike" => ("Disliked", Tone::Bad),
        _ => ("Played", Tone::Plain),
    }
}

impl App {
    pub(crate) fn history_view(&self) -> El<'_> {
        let has = self.history_list.ready().is_some_and(|l| !l.is_empty());
        let clear = if self.history_confirm { "Click again to clear" } else { "Clear history" };
        let tools = w::pill(Some(icon::TRASH), clear, &[], Pill::GhostDanger, true, has.then_some(Message::HistoryClear));
        let head = page_head("History", "What you played. Genius learns from it.", tools);
        let body = match &self.history_list {
            Load::Ready(l) if l.is_empty() => empty(icon::CLOCK_BACK, "Nothing played yet", "Songs you play show up here, by day.", Some(mix_button())),
            Load::Ready(l) => self.history_lines(l),
            Load::Failed(e) => self.failure(e, Message::Go(Route::History)),
            _ => self.skeleton_rows(th::SKEL_ROWS),
        };
        page(head, body)
    }

    /// Day labels (36) and rows (48), built only near the viewport.
    fn history_lines<'a>(&'a self, list: &'a [HistoryEntry]) -> El<'a> {
        let (top, h) = self.list_view;
        let (lo, hi) = (top - 4.0 * th::ROW, top + h + 4.0 * th::ROW);
        let mut col = column![];
        let (mut y, mut gap) = (0.0, 0.0);
        for line in &self.history_rows {
            let lh = if matches!(line, HRow::Day(_)) { th::DAY_LABEL } else { th::ROW };
            if y + lh < lo || y > hi {
                gap += lh;
            } else {
                if gap > 0.0 {
                    col = col.push(Space::new().height(gap));
                    gap = 0.0;
                }
                col = col.push(match line {
                    HRow::Day(d) => day_label(d),
                    HRow::Entry(k) => match list.get(*k) {
                        Some(e) => self.history_row(*k, e),
                        None => Space::new().height(th::ROW).into(),
                    },
                });
            }
            y += lh;
        }
        self.list_scroll(col.push(Space::new().height(gap + self.list_bottom())).into())
    }

    fn history_row<'a>(&'a self, k: usize, e: &'a HistoryEntry) -> El<'a> {
        let hv = Hover::Row(k);
        let hovered = self.hover == Some(hv);
        let focused = self.history_focus == Some(k);
        let playing = e.video_id.is_some() && self.queue.current().is_some_and(|c| c.video_id == e.video_id);
        let slot = e.cover.as_ref().map(|c| self.covers.get(&(c.clone(), PX_SMALL)));
        let (label, tone) = event_chip(&e.event);
        let off = crate::when::utc_offset(e.ts as i64);
        let acts: El<'a> = if hovered {
            container(w::icon_button_sized(w::ico(icon::CLOSE, th::ICON_SM, th::TEXT_2), th::BUTTON_SM_H, Some(Message::HistoryRemove(e.id))))
                .align_right(th::ACTION_SLOT)
                .into()
        } else {
            Space::new().width(th::ACTION_SLOT).into()
        };
        let r = row![
            w::cover(slot, th::COVER_ROW, th::R_COVER_SM, 1.0),
            column![
                w::one(&e.title, th::TITLE, if playing { th::ACCENT } else { th::TEXT }),
                w::one(e.artist.as_deref().unwrap_or(""), th::SECONDARY, th::TEXT_2),
            ]
            .width(Length::FillPortion(14)),
            w::one(e.album.as_deref().unwrap_or(""), th::BODY_SM, th::TEXT_2).width(Length::FillPortion(10)),
            container(w::chip(None, label, tone)).width(th::EVENT_COL),
            acts,
            container(w::t(crate::when::clock(e.ts, off), th::NUM, th::TEXT_3)).align_right(th::TIME_COL),
        ]
        .spacing(th::S14)
        .align_y(iced::Center);
        let b = button(container(r).center_y(th::ROW))
            .padding(Padding { top: 0.0, right: th::S12, bottom: 0.0, left: th::S8 })
            .width(Length::Fill)
            .style(move |th_, st| {
                let mut s = w::row_style(false, th::R_ROW)(th_, st);
                if hovered && s.background.is_none() {
                    s.background = Some(Background::Color(th::FILL_1));
                }
                if focused {
                    s.border = iced::Border { color: th::TEXT, width: th::FOCUS_W, radius: th::R_ROW.into() };
                }
                s
            })
            .on_press(Message::PlayHistory(k));
        mouse_area(b).on_enter(Message::Hover(hv)).on_exit(Message::Unhover(hv)).into()
    }
}

/// `.day`: 36 high, the label at the bottom with 8 px under it.
fn day_label(d: &str) -> El<'_> {
    container(w::t(d, th::LABEL, th::TEXT_3))
        .height(th::DAY_LABEL)
        .align_bottom(th::DAY_LABEL)
        .padding(Padding { top: 0.0, right: th::S8, bottom: th::S8, left: th::S8 })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_map_to_the_design_chips() {
        assert_eq!(event_chip("skip"), ("Skipped", Tone::Warn));
        assert_eq!(event_chip("like"), ("Liked", Tone::Ok));
        assert_eq!(event_chip("finish"), ("Finished", Tone::Plain));
        assert_eq!(event_chip("dislike"), ("Disliked", Tone::Bad));
    }
}
