//! Queue page (`queue.png`, ⌘U): the playing row, "Next up" with drag handles,
//! then the Autoplay switch and the songs Autoplay added, dimmed. Fixed row
//! heights; only rows in the viewport are built.

use super::El;
use super::books::ON_PAGE;
use crate::app::{App, Hover, Message, list_id, queue_drop_index, queue_list_top, queue_row_y};
use crate::covers::PX_SMALL;
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Cap, Pill};
use iced::widget::{Space, column, container, mouse_area, pin, row, scrollable, stack};
use iced::{Length, Padding};
use tapedeck_core::Track;

/// "Now playing" label height (smaller than a day label in the design).
const NOW_LABEL: f32 = th::QUEUE_NOW_LABEL;
const AUTOPLAY_HEAD: f32 = th::QUEUE_AUTOPLAY_HEAD;
/// The lifted row sits a little right of the pointer column, as drawn.
const LIFT_X: f32 = th::DRAG_LIFT_X;

impl App {
    pub(crate) fn queue_view(&self) -> El<'_> {
        let tracks = self.queue.tracks();
        let start = self.queue.current_index().map_or(0, |i| i + 1);
        let upcoming = tracks.len().saturating_sub(start);
        let manual = self.manual_upcoming();
        let secs: u64 = tracks.iter().skip(start).take(manual).filter_map(|t| t.duration).map(u64::from).sum();
        let sub = if self.book_on().is_some() && manual == 0 { String::new() } else { format!("{manual} song{} · {}", if manual == 1 { "" } else { "s" }, w::fmt_total(secs)) };
        let head = row![
            w::t("Queue", th::PAGE_TITLE, th::TEXT),
            container(w::t(sub, th::BODY_SM, th::TEXT_3)).padding(Padding { bottom: th::BASELINE_NUDGE, ..Padding::ZERO }),
            Space::new().width(Length::Fill),
            w::hint("Move", &[Cap::Cmd, Cap::Up]),
            w::hint("Remove", &[Cap::K("Del")]),
            w::pill(None, "Clear queue", &[], Pill::Ghost, true, (manual > 0).then_some(Message::QueueClear)),
        ]
        .spacing(th::S12)
        .align_y(iced::Alignment::End)
        .padding(Padding { top: 0.0, right: th::PANEL_INSET_R, bottom: 0.0, left: th::S8 });

        // Visible window of upcoming rows.
        let (top, h) = self.list_view;
        let count = (h / th::QUEUE_ROW).ceil() as usize + 4;
        // Never past the last screenful, as in `vlist`.
        let first = (((top - queue_list_top(self)) / th::QUEUE_ROW).floor().max(0.0) as usize).saturating_sub(2).min(upcoming.saturating_sub(count));

        let mut list = column![label("Now playing", NOW_LABEL)];
        list = list.push(match self.queue.current() {
            Some(t) => self.now_row(t),
            None => container(w::t("Nothing playing", th::BODY_SM, th::TEXT_3)).center_y(th::ROW).padding([0.0, th::S8]).into(),
        });
        // A book's chapters come between it and what was queued after it (their height is in `queue_list_top`).
        if let Some(chapters) = self.playing_chapters(ON_PAGE) {
            list = list.push(label("Chapters", th::DAY_LABEL)).push(chapters);
        }
        // Nothing follows a book by itself, so with nothing queued there is nothing more to say.
        let alone = self.book_on().is_some() && upcoming == 0;
        if !alone {
            list = list.push(label("Next up", th::DAY_LABEL));
        }
        if upcoming == 0 && !alone {
            let line = if self.queue.repeat() == tapedeck_core::Repeat::All {
                "Nothing queued. Repeat all starts the queue again."
            } else {
                "Nothing queued. Autoplay picks what comes next."
            };
            list = list.push(container(w::t(line, th::BODY_SM, th::TEXT_3)).center_y(th::ROW).padding([0.0, th::S8]));
        }
        let manual_end = start + manual;
        let vis = |k: usize| k >= start + first && k < start + first + count;
        // Manual rows (virtualised).
        let shown_manual: Vec<usize> = (start..manual_end).filter(|&k| vis(k)).collect();
        let above = shown_manual.first().map_or(0.0, |&k| (k - start) as f32 * th::QUEUE_ROW);
        let below = shown_manual.last().map_or((manual) as f32 * th::QUEUE_ROW, |&k| (manual_end - 1 - k) as f32 * th::QUEUE_ROW);
        list = list.push(Space::new().height(above));
        for k in shown_manual {
            list = list.push(match self.drag {
                Some(d) if d.from == k => slot(),
                _ => self.queue_row(k, &tracks[k], false),
            });
        }
        list = list.push(Space::new().height(below));
        // Autoplay switch and the rows it added.
        if !alone {
            list = list.push(
            container(
                row![
                    w::t("Autoplay, when the queue ends", th::LABEL, th::TEXT_3).width(Length::Fill),
                    w::toggle(self.queue.autoplay(), Some(Message::Autoplay(!self.queue.autoplay())))
                ]
                .align_y(iced::Center),
            )
                .center_y(AUTOPLAY_HEAD)
                .padding(Padding { top: 0.0, right: th::S12, bottom: 0.0, left: th::S8 }),
            );
        }
        let auto_rows = (manual_end..tracks.len()).filter(|&k| vis(k)).map(|k| self.queue_row(k, &tracks[k], true));
        let shown_auto = (manual_end..tracks.len()).filter(|&k| vis(k)).count();
        let auto_above = (manual_end..tracks.len()).take_while(|&k| !vis(k)).count() as f32 * th::QUEUE_ROW;
        let auto_below = (tracks.len() - manual_end).saturating_sub(shown_auto) as f32 * th::QUEUE_ROW - auto_above;
        list = list.push(Space::new().height(auto_above)).extend(auto_rows).push(Space::new().height(auto_below.max(0.0)));
        let bottom = if self.column_shown() { th::S24 } else { th::CAPSULE_CLEARANCE };
        list = list.push(Space::new().height(bottom));

        // Drag overlay: the lifted row follows the pointer; a 2 px accent line marks the drop
        // (drawn last so the lifted row never hides it).
        let mut layers = stack![list.width(Length::Fill)];
        if let Some(d) = self.drag
            && let Some(t) = tracks.get(d.from)
        {
            let lifted = container(self.row_body(d.from, t, false, false))
                .style(|_| container::Style {
                    background: Some(th::SOLID_2.into()),
                    border: th::border(th::LINE_2, th::R_ROW),
                    shadow: th::SHADOW_DRAG,
                    ..Default::default()
                });
            layers = layers.push(pin(lifted).x(LIFT_X).y(d.y - d.grab).width(Length::Fill));
            if let Some(to) = queue_drop_index(self, d) {
                let y = if to <= d.from { queue_row_y(self, to) } else { queue_row_y(self, to) + th::QUEUE_ROW } - 1.0;
                layers = layers.push(
                    pin(container(Space::new()).height(th::DROP_LINE).width(Length::Fill).style(|_| container::Style {
                        background: Some(th::ACCENT.into()),
                        border: th::radius(th::DROP_LINE / 2.0),
                        ..Default::default()
                    }))
                    .y(y)
                    .x(th::S8)
                    .width(Length::Fill),
                );
            }
        }
        let mut area = mouse_area(layers);
        if self.drag.is_some() {
            area = area.on_move(Message::DragMove);
        }
        let list = scrollable(container(area).padding(Padding { top: 0.0, right: 16.0, bottom: 0.0, left: 0.0 }))
            .id(list_id())
            .on_scroll(Message::ListScrolled)
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden()))
            .height(Length::Fill);
        column![head, Space::new().height(th::S20), list]
            .padding(Padding { top: th::LIST_TOP, right: 0.0, bottom: 0.0, left: th::PANEL_INSET_L - th::S8 })
            .into()
    }

    /// Upcoming tracks before the first one Autoplay added.
    pub(crate) fn manual_upcoming(&self) -> usize {
        self.upcoming().take_while(|t| t.video_id.as_deref().is_none_or(|v| !self.queue.is_auto(v))).count()
    }

    fn now_row<'a>(&'a self, t: &'a Track) -> El<'a> {
        let mut r = row![
            // `.row .n`: 24 wide, right-aligned, the speaker at the 12 px mono size.
            container(w::ico(icon::SPEAKER, th::ICON_NOW, th::ACCENT)).align_right(th::NUM_COL).center_y(th::ROW),
            self.cover_of(t, PX_SMALL, th::COVER_ROW, th::R_COVER_SM),
            column![w::one(&t.title, th::TITLE, th::ACCENT), w::one(t.artist_line(), th::SECONDARY, th::TEXT_2)].width(Length::FillPortion(14)),
        ];
        // A book is on no album: its title has that room too.
        if t.book.is_none() {
            r = r.push(w::one(t.album.as_deref().unwrap_or(""), th::BODY_SM, th::TEXT_2).width(Length::FillPortion(10))).push(Space::new().width(th::ACTION_SLOT));
        }
        let r = r.push(
            container(w::t(t.duration.map(|d| self.play_time(d as f64)).unwrap_or_default(), th::NUM, th::TEXT_3)).align_right(if t.book.is_some() { th::TIME_COL_BOOK } else { th::TIME_COL }),
        )
        .spacing(th::S14)
        .align_y(iced::Center);
        container(r)
            .center_y(th::ROW)
            .padding(Padding { top: 0.0, right: th::S12, bottom: 0.0, left: th::S8 })
            .style(w::surface(th::FILL_2, None, th::R_ROW))
            .into()
    }

    fn row_body<'a>(&'a self, k: usize, t: &'a Track, auto: bool, hovered: bool) -> El<'a> {
        let a = if auto { th::AUTOPLAY_ROW } else { 1.0 };
        let handle: El<'a> = if auto {
            Space::new().width(th::HANDLE_W).into()
        } else {
            mouse_area(container(w::ico(icon::HANDLE, th::ICON_SM, th::TEXT_3)).center(th::HANDLE_W))
                .on_press(Message::DragStart(k, th::QUEUE_ROW / 2.0))
                .interaction(iced::mouse::Interaction::Grab)
                .into()
        };
        let acts: El<'a> = if hovered {
            container(w::icon_button_sized(w::ico(icon::CLOSE, th::ICON_SM, th::TEXT_2), th::BUTTON_SM_H, Some(Message::QueueRemove(k))))
                .align_right(th::ACTION_SLOT)
                .into()
        } else {
            Space::new().width(th::ACTION_SLOT).into()
        };
        let title_c = if self.queue_focus == Some(k) { th::TEXT } else { th::fade(th::TEXT, a) };
        container(
            row![
                handle,
                self.cover_faded(t, PX_SMALL, th::COVER_ROW, th::R_COVER_SM, a),
                column![w::one(&t.title, th::TITLE, title_c), w::one(t.artist_line(), th::SECONDARY, th::fade(th::TEXT_2, a))]
                    .width(Length::FillPortion(14)),
                w::one(t.album.as_deref().unwrap_or(""), th::BODY_SM, th::fade(th::TEXT_2, a)).width(Length::FillPortion(10)),
                acts,
                container(w::t(t.duration.map(|d| w::fmt_time(d as f64)).unwrap_or_default(), th::NUM, th::fade(th::TEXT_3, a))).align_right(th::TIME_COL),
            ]
            .spacing(th::S14)
            .align_y(iced::Center),
        )
        .center_y(th::QUEUE_ROW)
        .padding(Padding { top: 0.0, right: th::S12, bottom: 0.0, left: th::S8 })
        .into()
    }

    fn queue_row<'a>(&'a self, k: usize, t: &'a Track, auto: bool) -> El<'a> {
        let h = Hover::Queue(k);
        let hovered = self.hover == Some(h) && self.drag.is_none();
        let focused = self.queue_focus == Some(k);
        mouse_area(w::list_row(self.row_body(k, t, auto, hovered), focused, Message::QueueJump(k))).on_enter(Message::Hover(h)).on_exit(Message::Unhover(h)).into()
    }
}

fn label<'a>(s: &'a str, h: f32) -> El<'a> {
    container(w::t(s, th::LABEL, th::TEXT_3))
        .height(h)
        .align_bottom(h)
        .padding(Padding { top: 0.0, right: th::S8, bottom: th::S8, left: th::S8 })
        .into()
}

/// Where the dragged row came from. iced 0.14 draws solid borders only, so the
/// design's dashed outline is a solid `line-2` one.
fn slot<'a>() -> El<'a> {
    container(Space::new()).width(Length::Fill).height(th::QUEUE_ROW).style(|_| container::Style {
        border: th::border(th::LINE_2, th::R_ROW),
        ..Default::default()
    })
    .into()
}
