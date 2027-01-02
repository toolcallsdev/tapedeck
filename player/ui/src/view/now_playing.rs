//! Full-screen player, after Apple Music: the cover, title, seek, transport and volume on the left, large lyrics
//! that follow the song on the right, on the cover's own colours, blurred.

use super::El;
use super::books::ON_PLAYER;
use crate::app::{App, Load, Message, NowPlace, NpTab};
use crate::covers::{PX_LARGE, PX_SMALL, Slot};
use crate::fx::{self, Look, TabsLook};
use crate::theme::{self as th, icon, motion};
use crate::widgets as w;
use iced::widget::{Space, column, container, image, mouse_area, row, stack};
use iced::{Color, Length, Padding, Shadow, Vector};
use std::time::Instant;

impl App {
    pub(crate) fn now_playing_view(&self) -> El<'_> {
        let lyrics = self.lyrics.as_ref().map(|(_, l)| l);
        let no_lyrics = matches!(lyrics, Some(Load::Ready(None)) | Some(Load::Failed(_)));
        let d = self.full_cover();
        let side = self.window.width * th::FULL_SIDE;
        let tab = self.shown_tab();
        // A book has chapters and no lyrics; one long recording with nothing queued after it has neither.
        let book = self.book_on().is_some();
        let bare = book && self.chapters_listed() == 0 && self.upcoming().next().is_none();
        let body: El<'_> = if (tab == NpTab::Lyrics && no_lyrics) || bare {
            // Nothing to sing along to: the cover takes the middle, as in Apple Music.
            container(self.full_left(d)).center(Length::Fill).into()
        } else {
            let right: El<'_> = match tab {
                NpTab::Lyrics => self.lyrics_block(),
                NpTab::UpNext => self.full_up_next(),
            };
            row![
                container(self.full_left(d)).width(side).height(Length::Fill).center_x(side).center_y(Length::Fill),
                container(right).width(Length::Fill).height(Length::Fill).padding(Padding { left: th::S24, right: side * th::FULL_RIGHT, ..Padding::ZERO }),
            ]
            .into()
        };
        let round = |g: char, on: Message| -> El<'_> {
            fx::press(container(w::ico(g, th::ICON, th::TEXT)).center(th::ICON_BUTTON), Some(on)).fills(th::FILL_2, th::FILL_3, th::FILL_1, th::R_PILL).into()
        };
        let tabs: El<'_> = if book {
            Space::new().into()
        } else {
            fx::tabs(
                [("Lyrics", Some(Message::NowPlayingTab(NpTab::Lyrics))), ("Up next", Some(Message::NowPlayingTab(NpTab::UpNext)))],
                usize::from(self.np_tab == NpTab::UpNext),
                TabsLook::Segment,
            )
            .into()
        };
        let top = row![
            Space::new().width(if self.traffic_lights { th::LIGHTS_W } else { th::S8 }),
            round(icon::CARET_DOWN, Message::Back),
            Space::new().width(Length::Fill),
            tabs,
        ]
        .align_y(iced::Center)
        .height(th::BAR_ROW)
        .padding([0.0, th::S12]);
        let top = mouse_area(container(top).width(Length::Fill)).on_press(Message::WindowDrag).on_double_click(Message::WindowZoom);
        stack![self.backdrop(), body, top].into()
    }

    /// What the full-screen player shows beside the cover: a book has no lyrics.
    pub(crate) fn shown_tab(&self) -> NpTab {
        if self.book_on().is_some() { NpTab::UpNext } else { self.np_tab }
    }

    /// Side of the cover: what the window's height leaves above the controls, inside the left half.
    fn full_cover(&self) -> f32 {
        let tall = self.window.height - th::FULL_CONTROLS - 2.0 * th::BAR_ROW;
        let wide = self.window.width * th::FULL_SIDE - 2.0 * th::FULL_INSET;
        tall.min(wide).clamp(th::BAND_COVER, th::FULL_MAX)
    }

    /// The cover's colours, blurred over the whole window, with a veil that keeps the words readable.
    fn backdrop(&self) -> El<'_> {
        let fill = |a: f32| {
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style { background: Some(th::fade(th::BASE, a).into()), ..Default::default() })
        };
        if self.low_memory {
            return fill(0.0).into();
        }
        let Some(cover) = self.queue.current().and_then(|t| t.cover.as_ref()) else { return fill(0.0).into() };
        let ready = self.blurs.borrow().get(cover).cloned();
        let handle = ready.or_else(|| {
            let Slot::Ready(iced::widget::image::Handle::Rgba { width, height, pixels, .. }) =
                [PX_LARGE, PX_SMALL].into_iter().map(|px| self.covers.get(&(cover.clone(), px))).find(|s| matches!(s, Slot::Ready(_)))?
            else {
                return None;
            };
            let (d, px) = crate::tint::backdrop(&pixels, width, height)?;
            let h = iced::widget::image::Handle::from_rgba(d, d, px);
            let mut all = self.blurs.borrow_mut();
            if all.len() > 24 {
                all.clear();
            }
            all.insert(cover.clone(), h.clone());
            Some(h)
        });
        match handle {
            Some(h) => {
                let art = image(h).width(Length::Fill).height(Length::Fill).content_fit(iced::ContentFit::Cover).opacity(self.track_fade());
                stack![art, fill(th::FULL_VEIL)].into()
            }
            None => fill(0.0).into(),
        }
    }

    /// Subtle Apple Music-style codec/bitrate pill (e.g. `AAC 128 kbps`), shown when the backend
    /// reports decoded stream info.
    pub(crate) fn codec_badge(&self) -> Option<El<'_>> {
        let label = self.stream_info_label()?;
        let body = row![
            w::ico(icon::SPEAKER_HIFI, th::ICON_NOW, th::TEXT_2),
            w::t(label, th::CODEC_BADGE_T, th::TEXT_2),
        ]
        .spacing(th::S4)
        .align_y(iced::Center);
        Some(
            container(body)
                .center_y(th::CODEC_BADGE_H)
                .padding([0.0, th::S8])
                .style(|_| container::Style {
                    background: Some(th::FILL_1.into()),
                    border: th::border(th::LINE, th::R_PILL),
                    ..Default::default()
                })
                .into(),
        )
    }

    /// Wrap the full-screen artwork in its standard drop shadow plus a subtle, latency-aligned
    /// tinted glow when ambient beat visuals are active.
    fn cover_with_glow<'a>(&self, cover: El<'a>) -> El<'a> {
        let base = w::shadowed(cover, th::R_CARD, th::SHADOW_FULL_COVER);
        if !self.beat_glow_active() {
            return base;
        }
        let level = self.beat_glow.clamp(0.0, 1.0);
        let (a, _) = self.tint.now(self.now);
        let hue = th::lift(a, th::GLOW_LIFT);
        let glow = Shadow {
            color: th::fade(hue, th::GLOW_ALPHA_MIN + level * th::GLOW_ALPHA_SPAN),
            offset: Vector::ZERO,
            blur_radius: th::GLOW_BLUR_MIN + level * th::GLOW_BLUR_SPAN,
        };
        container(base)
            .style(move |_| container::Style {
                background: Some(th::BASE.into()),
                border: th::radius(th::R_CARD),
                shadow: glow,
                ..Default::default()
            })
            .into()
    }

    fn full_left(&self, d: f32) -> El<'_> {
        let cur = self.queue.current();
        let fade = self.track_fade();
        let cover: El<'_> = match cur {
            Some(t) => self.cover_faded(t, PX_LARGE, d, th::R_CARD, fade),
            None => w::cover(None, d, th::R_CARD, 1.0),
        };
        let (title, sub): (String, El<'_>) = match cur {
            Some(t) => (t.title.clone(), self.sub_links(t, th::FULL_SUB, fade, true, 0)),
            None => ("Nothing playing".to_owned(), Space::new().height(th::FULL_SUB.line).into()),
        };
        let heart: El<'_> = match cur {
            Some(t) => self.song_buttons(t, NowPlace::Page, th::ICON_390),
            None => Space::new().width(th::ICON_BUTTON).into(),
        };
        let dur = self.duration();
        let has = cur.is_some();
        let book = self.book_on().is_some();
        let step = |g: char, on: Message| -> El<'_> {
            if book {
                return self.jump_button(matches!(on, Message::Prev), th::ICON_TRANSPORT_390, th::TOUCH_TRANSPORT, th::TEXT);
            }
            fx::press(container(w::ico_fill(g, th::ICON_TRANSPORT_390, th::fade(th::TEXT, if has { 1.0 } else { th::DISABLED }))).center(th::TOUCH_TRANSPORT), has.then_some(on))
                .look(|h, _| Look { bg: Some(th::fade(th::FILL_1, h)), border: th::radius(th::TOUCH_TRANSPORT / 2.0), ..Look::default() })
                .into()
        };
        let time = |s: String| w::t(s, th::SECONDARY_SM, th::TEXT_2);
        let left = (dur - self.shown_position()).max(0.0);
        let times: El<'_> = match self.codec_badge() {
            Some(badge) => row![
                time(if has { self.play_time(self.shown_position()) } else { String::new() }),
                Space::new().width(Length::Fill),
                badge,
                Space::new().width(Length::Fill),
                time(if has && dur > 0.0 { format!("-{}", self.play_time(left)) } else { String::new() }),
            ]
            .align_y(iced::Center)
            .into(),
            None => row![
                time(if has { self.play_time(self.shown_position()) } else { String::new() }),
                Space::new().width(Length::Fill),
                time(if has && dur > 0.0 { format!("-{}", self.play_time(left)) } else { String::new() }),
            ]
            .into(),
        };
        column![
            self.cover_with_glow(cover),
            Space::new().height(th::S24),
            row![column![w::one(title, th::TOP_LINE, th::fade(th::TEXT, fade)), sub].width(Length::Fill), heart].align_y(iced::Center),
            Space::new().height(th::S12),
            w::seek(self.shown_position(), dur),
            times,
            Space::new().height(th::S4),
            row![
                if book { self.speed_button(th::BRAND, th::TOUCH) } else { self.repeat_button(th::ICON_390, th::TOUCH) },
                Space::new().width(Length::Fill),
                step(icon::SKIP_BACK, Message::Prev),
                Space::new().width(th::S16),
                fx::play_pause(self.audio.is_playing(), th::PLAY_390, th::ICON_PLAY_390, false, Message::TogglePlay),
                Space::new().width(th::S16),
                step(icon::SKIP_FORWARD, Message::Next),
                Space::new().width(Length::Fill),
                self.sleep_button(th::ICON_390, th::TOUCH),
            ]
            .align_y(iced::Center),
            Space::new().height(th::S12),
            row![w::ico_fill(icon::SPEAKER_LOW, th::ICON_SM, th::TEXT_2), w::volume(self.volume), self.volume_button(th::ICON)].spacing(th::S12).align_y(iced::Center),
        ]
        .width(d)
        .into()
    }

    fn lyrics_block(&self) -> El<'_> {
        let Some((_, Load::Ready(Some(l)))) = &self.lyrics else {
            return Space::new().into();
        };
        let ty = if self.window.width >= th::FULL_LYRIC_FROM { th::LYRIC_CURRENT } else { th::LYRIC };
        let source = format!("{} lyrics from {}", if l.synced { "Synced" } else { "Plain" }, source_name(&l.source));
        if !l.synced {
            let text = l.lines.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("\n");
            return super::detail::plain_scroll(column![
                Space::new().height(th::LYRIC_PAD),
                w::t(text, th::COLUMN_TITLE, th::fade(th::TEXT, th::LYRIC_PLAIN)),
                Space::new().height(th::S24),
                w::t(source, th::SECONDARY_SM, th::TEXT_2),
                Space::new().height(th::LYRIC_PAD),
            ]);
        }
        let cur = self.lyric_line.0;
        // The new line lights up as the one before it dims.
        let e = if self.now < self.lyric_line.1 { 1.0 } else { motion::out(motion::progress(self.lyric_line.1, self.now.max(Instant::now()), motion::LYRIC)) };
        let ink = |i: usize| -> Color {
            let rest = th::fade(th::TEXT, th::LYRIC_REST);
            match cur {
                Some(c) if c == i => th::mix(rest, th::TEXT, e),
                Some(c) if c == i + 1 => th::mix(th::TEXT, rest, e),
                _ => rest,
            }
        };
        let mut lines: Vec<El<'_>> = l
            .lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                let words = if line.text.trim().is_empty() { "\u{2022} \u{2022} \u{2022}" } else { line.text.as_str() };
                let body = container(w::t(words, ty, ink(i)).width(Length::Fill)).padding([th::S8, th::S12]);
                fx::press(body, line.t.map(Message::Seek))
                    .look(|h, _| Look { bg: Some(th::fade(th::FILL_1, h)), border: th::radius(th::R_CARD), ..Look::default() })
                    .dip(0.985)
                    .width(Length::Fill)
                    .into()
            })
            .collect();
        lines.push(container(w::t(source, th::SECONDARY_SM, th::TEXT_2)).padding([th::S24, th::S12]).into());
        fx::lyrics(lines, cur, th::S8).into()
    }

    fn full_up_next(&self) -> El<'_> {
        let start = self.queue.current_index().map_or(0, |i| i + 1);
        let rows = self.queue.tracks().iter().enumerate().skip(start).take(th::RIGHT_ROWS).map(|(k, t)| {
            let body = row![
                self.cover_of(t, PX_SMALL, th::SIDE_COVER, th::R_COVER_SM),
                column![w::one(&t.title, th::TITLE, th::TEXT), w::one(t.artist_line(), th::SECONDARY, th::TEXT_2)].width(Length::Fill),
                w::t(t.duration.map(|d| w::fmt_time(d as f64)).unwrap_or_default(), th::NUM, th::TEXT_2),
            ]
            .spacing(th::S14)
            .align_y(iced::Center);
            fx::press(container(body).center_y(th::SIDE_ITEM).padding([0.0, th::S12]), Some(Message::QueueJump(k)))
                .fills(Color::TRANSPARENT, th::FILL_1, th::FILL_2, th::R_ROW)
                .dip(1.0)
                .width(Length::Fill)
                .into()
        });
        let head = container(w::t("Up next", th::SECTION, th::TEXT)).padding(Padding { left: th::S12, bottom: th::S12, ..Padding::ZERO });
        let empty: El<'_> = if self.queue.tracks().len() <= start {
            container(w::t("Nothing queued. Autoplay picks what comes next.", th::BODY, th::TEXT_2)).padding([0.0, th::S12]).into()
        } else {
            Space::new().into()
        };
        // A book's chapters come first, and what was queued after it only when something was.
        let mut list = column![Space::new().height(th::LYRIC_PAD)];
        if let Some(chapters) = self.playing_chapters(ON_PLAYER) {
            list = list.push(container(w::t("Chapters", th::SECTION, th::TEXT)).padding(Padding { left: th::S12, bottom: th::S12, ..Padding::ZERO })).push(chapters).push(Space::new().height(th::S24));
        }
        if self.book_on().is_none() || self.queue.tracks().len() > start {
            list = list.push(head).push(empty).push(column(rows));
        }
        super::detail::named_scroll(super::books::list_of(ON_PLAYER).0, list.push(Space::new().height(th::S24)))
    }
}

/// "lrclib" → "LRCLIB"; other sources as the server names them.
fn source_name(s: &str) -> String {
    if s.eq_ignore_ascii_case("lrclib") { "LRCLIB".into() } else { s.to_owned() }
}
