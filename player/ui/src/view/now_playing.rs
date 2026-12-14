//! Full-screen player (`now-playing.png`, ⇧⌘F or the lyrics button): cover block
//! on the left, eight synced lyric lines on the right, on the tint gradient.

use super::El;
use crate::app::{App, Load, Message, NowPlace, NpTab, Route};
use crate::covers::{PX_LARGE, PX_SMALL};
use crate::theme::{self as th, icon, motion};
use crate::widgets::{self as w, Cap};
use iced::widget::{Space, button, column, container, row, scrollable, stack};
use iced::{Length, Padding};
use std::time::Instant;

/// Lines shown: three before the current one, the current one and four after.
const BEFORE: usize = 3;
const AFTER: usize = 4;
/// Left block: 560 wide from x 72 (`.fs` grid), lyrics start 24 px into the right column.
const LEFT_X: f32 = th::FULL_LEFT_X;
const LEFT_W: f32 = th::FULL_LEFT_W;
const RIGHT_PAD: f32 = th::FULL_RIGHT_PAD;

impl App {
    pub(crate) fn now_playing_view(&self) -> El<'_> {
        let lyrics = self.lyrics.as_ref().map(|(_, l)| l);
        let no_lyrics = matches!(lyrics, Some(Load::Ready(None)) | Some(Load::Failed(_)));
        let left = self.full_left();
        let body: El<'_> = if self.np_tab == NpTab::Lyrics && no_lyrics {
            container(column![left, Space::new().height(th::S20), w::t("No lyrics for this song", th::BODY, th::TEXT_2)].align_x(iced::Center))
                .center(Length::Fill)
                .into()
        } else {
            let right: El<'_> = match self.np_tab {
                NpTab::Lyrics => self.lyrics_block(),
                NpTab::UpNext => self.full_up_next(),
            };
            row![
                container(left).width(LEFT_W).height(Length::Fill).center_y(Length::Fill),
                container(right).width(Length::Fill).height(Length::Fill).padding(Padding { left: th::S24, ..Padding::ZERO }),
            ]
            .padding(Padding { top: 0.0, right: RIGHT_PAD, bottom: 0.0, left: LEFT_X })
            .into()
        };
        let seg = container(
            row([(NpTab::Lyrics, "Lyrics"), (NpTab::UpNext, "Up next")].map(|(tab, label)| {
                let on = self.np_tab == tab;
                button(w::t(label, th::LABEL, if on { th::TEXT } else { th::TEXT_2 }))
                    .padding([th::SEGMENT_PAD_Y, th::S12])
                    .style(move |_, _| button::Style {
                        background: on.then_some(th::FILL_3.into()),
                        border: th::radius(th::R_SEGMENT),
                        ..Default::default()
                    })
                    .on_press(Message::NowPlayingTab(tab))
                    .into()
            })),
        )
        .padding(th::S2)
        .style(w::surface(th::FILL_1, Some(th::LINE), th::R_ICON_BUTTON));
        let close = button(w::hint("Close", &[Cap::K("esc")])).padding(0).style(|_, _| button::Style::default()).on_press(Message::Back);
        let top = row![
            w::icon_button(icon::CARET_DOWN, th::ICON, th::TEXT_2, Some(Message::Back)),
            Space::new().width(Length::Fill),
            seg,
            Space::new().width(th::S8),
            close,
        ]
        .align_y(iced::Center)
        .padding(Padding { top: th::S18, right: th::S20, bottom: 0.0, left: th::S20 });
        stack![body, top].into()
    }

    fn full_left(&self) -> El<'_> {
        let cur = self.queue.current();
        let fade = self.track_fade();
        let cover: El<'_> = match cur {
            Some(t) => self.cover_faded(t, PX_LARGE, th::COVER_FULL, th::R_FULL_COVER, fade),
            None => w::cover(None, th::COVER_FULL, th::R_FULL_COVER, 1.0),
        };
        let (title, sub): (String, El<'_>) = match cur {
            Some(t) => (t.title.clone(), self.sub_links(t, th::FULL_SUB, fade, true, 0)),
            None => ("Nothing playing".to_owned(), Space::new().height(th::FULL_SUB.line).into()),
        };
        let heart: El<'_> = match cur {
            Some(t) => self.song_buttons(t, NowPlace::Page, th::ICON),
            None => Space::new().width(th::ICON_BUTTON).into(),
        };
        let dur = self.duration();
        column![
            w::shadowed(cover, th::R_FULL_COVER, th::SHADOW_FULL_COVER),
            Space::new().height(th::FULL_COVER_GAP),
            row![
                column![
                    w::one(title, th::FULL_TITLE, th::fade(th::TEXT, fade)),
                    Space::new().height(th::LINE_GAP),
                    sub,
                ]
                .width(Length::Fill),
                heart,
            ],
            Space::new().height(th::S16),
            w::seek(self.shown_position(), dur),
            Space::new().height(th::S4),
            row![
                w::t(w::fmt_time(self.shown_position()), th::NUM, th::TEXT_2),
                Space::new().width(Length::Fill),
                w::t(if cur.is_some() { w::fmt_time(dur) } else { String::new() }, th::NUM, th::TEXT_2),
            ],
            Space::new().height(th::S6),
            // Two small groups of the same width on both sides, so Play stays in the middle (the volume group
            // grows by the speaker button when there is one).
            row![
                container(
                    row![
                        w::icon_button(icon::QUEUE, th::ICON, th::TEXT_2, Some(Message::NowPlayingTab(NpTab::UpNext))),
                        self.repeat_button(th::ICON, th::ICON_BUTTON),
                    ]
                    .spacing(th::S2),
                )
                .width(th::TRANSPORT_SIDE_W),
                Space::new().width(Length::Fill),
                w::icon_button(icon::SKIP_BACK, th::ICON_TRANSPORT, th::TEXT, Some(Message::Prev)),
                Space::new().width(Length::Fill),
                w::play_button(self.audio.is_playing(), th::PLAY_FULL, th::ICON_PLAY_FULL),
                Space::new().width(Length::Fill),
                w::icon_button(icon::SKIP_FORWARD, th::ICON_TRANSPORT, th::TEXT, Some(Message::Next)),
                Space::new().width(Length::Fill),
                container(
                    row![self.sleep_button(th::ICON, th::ICON_BUTTON), self.volume_button(th::ICON)].spacing(th::S2),
                )
                .width(th::TRANSPORT_SIDE_W)
                .align_x(iced::alignment::Horizontal::Right),
            ]
            .align_y(iced::Center),
        ]
        .width(th::COVER_FULL)
        .into()
    }

    fn lyrics_block(&self) -> El<'_> {
        let Some((_, Load::Ready(Some(l)))) = &self.lyrics else {
            return Space::new().into();
        };
        let source = format!("{} lyrics from {}", if l.synced { "Synced" } else { "Plain" }, source_name(&l.source));
        if !l.synced {
            let text = l.lines.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("\n");
            return scrollable(
                column![
                    Space::new().height(th::LYRIC_PAD),
                    w::t(text, th::COLUMN_TITLE, th::TEXT_2).font(th::SANS),
                    Space::new().height(th::S12),
                    w::t(source, th::SECONDARY_SM, th::TEXT_2),
                    Space::new().height(th::LYRIC_PAD),
                ],
            )
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden()))
            .height(Length::Fill)
            .into();
        }
        let cur = self.lyric_line.0;
        let e = if self.now < self.lyric_line.1 {
            1.0
        } else {
            motion::out_quart(motion::progress(self.lyric_line.1, self.now.max(Instant::now()), motion::LYRIC))
        };
        let centre = cur.unwrap_or(0);
        let first = centre.saturating_sub(BEFORE);
        let last = (first + BEFORE + 1 + AFTER).min(l.lines.len());
        let lines = (first..last).map(|i| {
            let line = &l.lines[i];
            let is_cur = Some(i) == cur;
            let dist = cur.map_or(usize::MAX, |c| c.abs_diff(i));
            let (ty, color) = if is_cur {
                // The new line grows 30 → 34 and brightens over 180 ms.
                let size = th::LYRIC.size + (th::LYRIC_CURRENT.size - th::LYRIC.size) * e;
                let line_h = th::LYRIC.line + (th::LYRIC_CURRENT.line - th::LYRIC.line) * e;
                (th::Type { size, line: line_h, font: th::LYRIC.font }, th::mix(th::LYRIC_NEAR, th::TEXT, e))
            } else if dist == 1 {
                (th::LYRIC, th::LYRIC_NEAR)
            } else {
                (th::LYRIC, th::LYRIC_FAR)
            };
            let words = if line.text.trim().is_empty() { "♪" } else { line.text.as_str() };
            button(w::t(words, ty, color))
                .padding(0)
                .style(|_, _| button::Style::default())
                .on_press_maybe(line.t.map(Message::Seek))
                .into()
        });
        // The list starts one line lower and slides up with the highlight (180 ms, out-quart).
        // Top padding moves a vertically centred block down by half its size, so it is doubled.
        let shift = lyric_shift(cur, e);
        container(
            column![column(lines).spacing(th::S18), Space::new().height(th::LYRIC_SOURCE_GAP), w::t(source, th::SECONDARY_SM, th::TEXT_2)]
                .width(Length::Fill),
        )
        .padding(Padding { top: 2.0 * shift, ..Padding::ZERO })
        .center_y(Length::Fill)
        .into()
    }

    fn full_up_next(&self) -> El<'_> {
        let start = self.queue.current_index().map_or(0, |i| i + 1);
        let rows = self.queue.tracks().iter().enumerate().skip(start).take(th::FULL_UPNEXT_ROWS).map(|(k, t)| {
            button(
                container(
                    row![
                        self.cover_of(t, PX_SMALL, th::COVER_ROW, th::R_COVER_SM),
                        column![w::one(&t.title, th::TITLE, th::TEXT), w::one(t.artist_line(), th::SECONDARY, th::TEXT_2)].width(Length::Fill),
                        w::t(t.duration.map(|d| w::fmt_time(d as f64)).unwrap_or_default(), th::NUM, th::TEXT_2),
                    ]
                    .spacing(th::S14)
                    .align_y(iced::Center),
                )
                .center_y(th::ROW),
            )
            .padding([0.0, th::S12])
            .width(Length::Fill)
            .style(w::row_style(false, th::R_ROW))
            .on_press(Message::QueueJump(k))
            .into()
        });
        let head = row![
            w::t("Up next", th::SECTION, th::TEXT),
            Space::new().width(Length::Fill),
            button(w::hint("Queue", &[Cap::Cmd, Cap::K("U")])).padding(0).style(|_, _| button::Style::default()).on_press(Message::Go(Route::Queue)),
        ]
        .align_y(iced::Center)
        .padding([0.0, th::S12]);
        container(column![head, Space::new().height(th::S12), column(rows)].width(Length::Fill)).center_y(Length::Fill).into()
    }
}

/// How far below its resting place the lyric list draws at animation progress `e`: one line
/// pitch when the highlight just moved and the shown window moved with it, 0 at the end.
/// The window only moves once the current line is past the first `BEFORE` lines.
pub(crate) fn lyric_shift(cur: Option<usize>, e: f32) -> f32 {
    match cur {
        Some(c) if c > BEFORE => (1.0 - e.clamp(0.0, 1.0)) * (th::LYRIC.line + th::S18),
        _ => 0.0,
    }
}

/// "lrclib" → "LRCLIB"; other sources as the server names them.
fn source_name(s: &str) -> String {
    if s.eq_ignore_ascii_case("lrclib") { "LRCLIB".into() } else { s.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lyric_list_slides_one_line_up() {
        let pitch = th::LYRIC.line + th::S18;
        // The window moved (line 5 is centred now): start one line lower, end at rest.
        assert_eq!(lyric_shift(Some(5), 0.0), pitch);
        assert_eq!(lyric_shift(Some(5), 0.5), pitch / 2.0);
        assert_eq!(lyric_shift(Some(5), 1.0), 0.0);
        // The first lines only move the highlight, not the window.
        assert_eq!(lyric_shift(Some(3), 0.0), 0.0);
        assert_eq!(lyric_shift(None, 0.0), 0.0);
    }
}
