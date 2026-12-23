//! The command pane (`cmdk.png`): search field with the kind filter, sectioned
//! results (500 wide), the selected result's detail with its actions and keycaps,
//! and the key-hint footer. Opens on a scrim over any screen.

use super::{El, bare_field};
use crate::app::{App, Load, Message, palette_input_id, pane_list_id};
use crate::covers::{PX_LARGE, PX_SMALL};
use crate::palette::{self, PItem, SearchSource};
use crate::theme::{self as th, icon, motion};
use crate::widgets::{self as w, Cap};
use iced::widget::{Space, button, column, container, mouse_area, opaque, row, scrollable, stack, text_input};
use iced::{Background, Color, Length, Padding};
use std::time::Instant;

impl App {
    /// Opacity of the pane: 0 → 1 over 140 ms when it opens, → 0 over 100 ms when it closes.
    pub(crate) fn pane_alpha(&self) -> Option<f32> {
        let p = &self.palette;
        let now = self.now.max(Instant::now());
        if p.open {
            if self.now < p.opened {
                return Some(1.0);
            }
            Some(motion::out(motion::progress(p.opened, now, motion::PANE_OPEN)))
        } else {
            let c = p.closed?;
            let t = motion::progress(c, now.max(c), motion::PANE_CLOSE);
            (t < 1.0).then(|| 1.0 - motion::out(t))
        }
    }

    pub(crate) fn palette_overlay(&self) -> Option<El<'_>> {
        let a = self.pane_alpha()?;
        if let Some(p) = &self.pane_perf
            && p.view.get().is_none()
        {
            p.view.set(Some(std::time::Instant::now()));
        }
        let items = palette::items(self);
        let sel = self.palette.sel.min(items.len().saturating_sub(1));
        let scrim = mouse_area(
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style { background: Some(th::fade(th::SCRIM, a).into()), ..Default::default() }),
        )
        .on_press(Message::CommandPalette(false));
        // On the 390 layout the pane fills the window and drops the detail side.
        let narrow = self.narrow();
        let (pw, ph, top, r) =
            if narrow { (self.window.width, self.window.height, 0.0, 0.0) } else { (th::PANE_W, th::PANE_H, th::PANE_TOP, th::R_PANEL) };
        let pane = container(
            column![self.pane_field(a), line(a), self.pane_body(&items, sel, a), line(a), self.pane_footer(&items, sel, a)]
                .width(pw)
                .height(ph),
        )
        .clip(true)
        .style(move |_| container::Style {
            background: Some(th::fade(th::SOLID, a).into()),
            border: th::border(th::fade(th::LINE_2, a), r),
            shadow: iced::Shadow { color: th::fade(th::SHADOW_PANE[0].color, a), ..th::SHADOW_PANE[0] },
            ..Default::default()
        });
        let pane = container(pane).style(move |_| container::Style {
            background: Some(th::fade(th::SOLID, a).into()),
            border: th::radius(r),
            shadow: iced::Shadow { color: th::fade(th::SHADOW_PANE[1].color, a), ..th::SHADOW_PANE[1] },
            ..Default::default()
        });
        let placed = container(opaque(pane)).center_x(Length::Fill).padding(Padding { top, ..Padding::ZERO });
        Some(stack![opaque(scrim), placed].into())
    }

    fn pane_field(&self, a: f32) -> El<'_> {
        let input = text_input("Search songs, albums, artists, or paste a link", &self.search_q)
            .id(palette_input_id())
            .on_input(Message::SearchInput)
            .on_submit(Message::PaletteSubmit)
            .size(th::COMMAND_FIELD.size)
            .line_height(iced::widget::text::LineHeight::Absolute(th::COMMAND_FIELD.line.into()))
            .font(th::COMMAND_FIELD.font)
            .padding(0)
            .style(move |t, s| {
                let mut st = bare_field(t, s);
                st.value = th::fade(st.value, a);
                st.placeholder = th::fade(st.placeholder, a);
                st
            });
        let src_seg = container(
            row(SearchSource::ALL.iter().map(|&src| {
                let on = self.search_source == src;
                button(w::t(src.label(), th::LABEL, th::fade(if on { th::TEXT } else { th::TEXT_2 }, a)))
                    .padding([th::SEGMENT_PAD_Y, th::S8])
                    .style(move |_, st| iced::widget::button::Style {
                        background: if on {
                            Some(th::fade(th::FILL_3, a).into())
                        } else if matches!(st, iced::widget::button::Status::Hovered) {
                            Some(th::fade(th::FILL_1, a).into())
                        } else {
                            None
                        },
                        border: th::radius(th::R_SEGMENT),
                        ..Default::default()
                    })
                    .on_press(Message::SearchSource(src))
                    .into()
            })),
        )
        .padding(th::S2)
        .style(move |_| container::Style {
            background: Some(th::fade(th::FILL_1, a).into()),
            border: th::border(th::fade(th::LINE, a), th::R_ICON_BUTTON),
            ..Default::default()
        });
        let src_seg: Option<El<'_>> = self.full_search.then(|| src_seg.into());
        let seg = container(
            row(self.search_filters().iter().map(|&f| {
                let on = self.palette.filter == f;
                button(w::t(f.label(), th::LABEL, th::fade(if on { th::TEXT } else { th::TEXT_2 }, a)))
                    .padding([th::SEGMENT_PAD_Y, th::S12])
                    .style(move |_, st| iced::widget::button::Style {
                        background: if on {
                            Some(th::fade(th::FILL_3, a).into())
                        } else if matches!(st, iced::widget::button::Status::Hovered) {
                            Some(th::fade(th::FILL_1, a).into())
                        } else {
                            None
                        },
                        border: th::radius(th::R_SEGMENT),
                        ..Default::default()
                    })
                    .on_press(Message::PaletteFilter(f))
                    .into()
            })),
        )
        .padding(th::S2)
        .style(move |_| container::Style {
            background: Some(th::fade(th::FILL_1, a).into()),
            border: th::border(th::fade(th::LINE, a), th::R_ICON_BUTTON),
            ..Default::default()
        });
        if self.narrow() {
            return container(
                column![
                    row![w::ico(icon::SEARCH, th::ICON_PANE_SEARCH, th::fade(th::TEXT_3, a)), input]
                        .spacing(th::S8)
                        .align_y(iced::Center),
                    row![src_seg, seg].spacing(th::S8).align_y(iced::Center),
                ]
                .spacing(th::S8),
            )
            .padding(Padding { top: th::S12, right: th::S16, bottom: th::S12, left: th::S20 })
            .into();
        }
        container(
            row![w::ico(icon::SEARCH, th::ICON_PANE_SEARCH, th::fade(th::TEXT_3, a)), input, src_seg, seg].spacing(th::S8).align_y(iced::Center),
        )
        .padding(Padding { top: 0.0, right: th::S16, bottom: 0.0, left: th::S20 })
        .center_y(th::PANE_FIELD - 1.0)
        .into()
    }

    fn pane_body<'a>(&'a self, items: &[PItem], sel: usize, a: f32) -> El<'a> {
        let mut list = column![].padding([th::S4, th::S8]);
        let mut last = "";
        for (i, &it) in items.iter().enumerate() {
            let sec = it.section(self);
            if sec != last {
                list = list.push(
                    container(w::t(sec, th::LABEL_SM, th::fade(th::TEXT_3, a)))
                        .height(th::PANE_LABEL)
                        .align_bottom(th::PANE_LABEL)
                        .padding(Padding { top: 0.0, right: th::ROW_PAD_X, bottom: th::S6, left: th::ROW_PAD_X }),
                );
                last = sec;
            }
            list = list.push(self.pane_row(i, it, i == sel, a));
        }
        if items.is_empty() || matches!(self.search, Load::Failed(_)) || matches!(self.search, Load::Loading) && items.len() <= 1 {
            let msg = match &self.search {
                Load::Loading => "Searching…".to_owned(),
                Load::Failed(e) => format!("Search failed: {e}"),
                _ => format!("No results for {}", self.search_q.trim()),
            };
            list = list.push(container(w::t(msg, th::BODY_SM, th::fade(th::TEXT_3, a))).padding([th::S12, th::ROW_PAD_X]));
        }
        let list = scrollable(list)
            .id(pane_list_id())
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden()))
            .height(Length::Fill);
        if self.narrow() {
            return container(list).width(Length::Fill).height(Length::Fill).clip(true).into();
        }
        let results = container(list).width(th::PANE_RESULTS_W).height(Length::Fill).clip(true);
        let divider = container(Space::new())
            .width(th::LINE_W)
            .height(Length::Fill)
            .style(move |_| container::Style { background: Some(th::fade(th::LINE, a).into()), ..Default::default() });
        let detail = match items.get(sel) {
            Some(&it) => self.pane_detail(it, a),
            None => Space::new().into(),
        };
        row![results, divider, container(detail).width(Length::Fill).height(Length::Fill).clip(true)].height(Length::Fill).into()
    }

    fn pane_row<'a>(&'a self, i: usize, it: PItem, selected: bool, a: f32) -> El<'a> {
        let c2 = th::fade(th::TEXT_2, a);
        let c3 = th::fade(th::TEXT_3, a);
        let glyph_box = |g: char| -> El<'a> {
            container(w::ico(g, th::ICON_SM, c2)).center(th::COVER_PANE).into()
        };
        let content: El<'a> = match it {
            PItem::Nav(n) => row![
                glyph_box(n.glyph()),
                w::one(n.label(), th::TITLE, th::fade(th::TEXT, a)).shrink(),
                Space::new().width(Length::Fill),
                w::keys_on(n.caps(), th::fade(th::KEYCAP, a), c2),
            ]
            .spacing(th::PANE_ROW_GAP)
            .align_y(iced::Center)
            .into(),
            PItem::Link => {
                let (Some(l), Some(title)) = (&self.palette.link, palette::link_title(self)) else { return Space::new().into() };
                row![
                    glyph_box(l.glyph()),
                    w::one(title, th::TITLE, th::fade(th::TEXT, a)).shrink(),
                    w::one(l.id(), th::NUM, c2),
                ]
                .spacing(th::PANE_ROW_GAP)
                .align_y(iced::Center)
                .into()
            }
            PItem::ShowAll => row![
                glyph_box(icon::SEARCH),
                w::one(format!("Show all results for \u{201c}{}\u{201d}", self.search_q.trim()), th::TITLE, th::fade(th::TEXT, a)),
                w::keys_on(&[Cap::Ret], th::fade(th::KEYCAP, a), c2),
            ]
            .spacing(th::PANE_ROW_GAP)
            .align_y(iced::Center)
            .into(),
            PItem::Import => row![
                glyph_box(icon::LINK),
                w::one("Paste a playlist link", th::TITLE, th::fade(th::TEXT, a)).shrink(),
                w::one("Spotify, Apple Music, YouTube Music", th::BODY, c2),
                w::keys_on(&[Cap::Cmd, Cap::K("V")], th::fade(th::KEYCAP, a), c2),
            ]
            .spacing(th::PANE_ROW_GAP)
            .align_y(iced::Center)
            .into(),
            PItem::AppleLink => row![
                glyph_box(icon::PLAYLIST),
                w::one("Apple Music link", th::TITLE, th::fade(th::TEXT, a)).shrink(),
                w::one("Import it as a playlist", th::BODY, c2),
            ]
            .spacing(th::PANE_ROW_GAP)
            .align_y(iced::Center)
            .into(),
            PItem::MyList(k) => {
                let Some(p) = self.my_playlists.ready().and_then(|l| l.get(k)) else { return Space::new().into() };
                row![
                    glyph_box(icon::PLAYLIST),
                    w::one(p.name.as_str(), th::TITLE, th::fade(th::TEXT, a)).shrink().max_width(th::PANE_TITLE_MAX),
                    w::one(format!("{} song{}", p.count, if p.count == 1 { "" } else { "s" }), th::BODY, c2),
                ]
                .spacing(th::PANE_ROW_GAP)
                .align_y(iced::Center)
                .into()
            }
            PItem::SpotifyList => {
                let (name, sub) = match &self.palette.spotify {
                    Some((_, Load::Ready(s))) => (
                        s.name.clone(),
                        format!("{} tracks{}", s.tracks.len(), if s.truncated { ", first 100" } else { "" }),
                    ),
                    Some((_, Load::Failed(e))) => ("Couldn't read that link".to_owned(), e.clone()),
                    _ => ("Reading the Spotify link…".to_owned(), String::new()),
                };
                row![glyph_box(icon::SPOTIFY), w::one(name, th::TITLE, th::fade(th::TEXT, a)).shrink().max_width(th::PANE_TITLE_MAX), w::one(sub, th::BODY, c2)]
                    .spacing(th::PANE_ROW_GAP)
                    .align_y(iced::Center)
                    .into()
            }
            _ => {
                let Some(t) = it.track(self) else { return Space::new().into() };
                let round = matches!(it, PItem::Artist(_));
                let art: El<'a> = if matches!(it, PItem::SpotifyTrack(_)) && t.cover.is_none() {
                    glyph_box(icon::NOTE)
                } else {
                    self.cover_faded(t, PX_SMALL, th::COVER_PANE, if round { th::R_PILL } else { th::R_COVER_XS }, a)
                };
                let sub = if round { String::new() } else { t.artist_line() };
                let title_c = if self.is_playing(t) { th::ACCENT } else { th::TEXT };
                row![
                    art,
                    w::one(&t.title, th::TITLE, th::fade(title_c, a)).shrink().max_width(th::PANE_TITLE_MAX),
                    w::one(sub, th::BODY, c2),
                    w::t(t.duration.map(|d| w::fmt_time(d as f64)).unwrap_or_default(), th::NUM, c3),
                ]
                .spacing(th::PANE_ROW_GAP)
                .align_y(iced::Center)
                .into()
            }
        };
        let on = if selected { Message::PaletteRun } else { Message::PaletteSelect(i) };
        button(container(content).center_y(th::PANE_ROW))
            .padding([0.0, th::ROW_PAD_X])
            .width(Length::Fill)
            .style(move |t, st| {
                let mut s = w::row_style(selected, th::R_CMD_ROW)(t, st);
                s.background = s.background.map(|b| match b {
                    Background::Color(c) => Background::Color(th::fade(c, a)),
                    b => b,
                });
                s
            })
            .on_press(on)
            .into()
    }

    fn pane_detail<'a>(&'a self, it: PItem, a: f32) -> El<'a> {
        let c1 = th::fade(th::TEXT, a);
        let c2 = th::fade(th::TEXT_2, a);
        let c3 = th::fade(th::TEXT_3, a);
        let big_glyph = |g: char| -> El<'a> {
            container(w::ico(g, th::ICON_DETAIL, c2)).center(th::COVER_DETAIL).style(move |_| container::Style {
                background: Some(th::fade(th::FILL_1, a).into()),
                border: th::border(th::fade(th::LINE, a), th::R_ROW),
                ..Default::default()
            })
            .into()
        };
        let (art, title, l2, l3): (El<'a>, String, String, String) = match it {
            PItem::Nav(n) => (big_glyph(n.glyph()), n.label().to_owned(), "Go to page".to_owned(), String::new()),
            PItem::Link => match &self.palette.link {
                Some(l) => (big_glyph(l.glyph()), format!("YouTube Music {}", l.label().to_lowercase()), l.id().to_owned(), String::new()),
                None => return Space::new().into(),
            },
            PItem::ShowAll => (
                big_glyph(icon::SEARCH),
                "Show all results".to_owned(),
                self.search_q.trim().to_owned(),
                "Songs, albums and artists on one page".to_owned(),
            ),
            PItem::Import => (
                big_glyph(icon::LINK),
                "Import a playlist".to_owned(),
                "Paste a Spotify, Apple Music or YouTube Music link".to_owned(),
                "It becomes a playlist here".to_owned(),
            ),
            PItem::AppleLink => (
                big_glyph(icon::PLAYLIST),
                "Apple Music link".to_owned(),
                "Its songs are matched to YouTube Music".to_owned(),
                "and become a playlist here".to_owned(),
            ),
            PItem::MyList(k) => match self.my_playlists.ready().and_then(|l| l.get(k)) {
                Some(p) => (
                    big_glyph(icon::PLAYLIST),
                    p.name.clone(),
                    format!("{} song{}", p.count, if p.count == 1 { "" } else { "s" }),
                    crate::app::source_label(p.source.as_deref()).to_owned(),
                ),
                None => return Space::new().into(),
            },
            PItem::SpotifyList | PItem::SpotifyTrack(_) => match &self.palette.spotify {
                Some((_, Load::Ready(s))) => (
                    big_glyph(icon::SPOTIFY),
                    s.name.clone(),
                    format!("{} tracks from Spotify", s.tracks.len()),
                    if s.truncated { "Spotify shows the first 100".to_owned() } else { String::new() },
                ),
                _ => (big_glyph(icon::SPOTIFY), "Spotify link".to_owned(), String::new(), String::new()),
            },
            _ => {
                let Some(t) = it.track(self) else { return Space::new().into() };
                let round = matches!(it, PItem::Artist(_));
                let art = w::shadow_one(
                    self.cover_faded(t, PX_LARGE, th::COVER_DETAIL, if round { th::R_PILL } else { th::R_ROW }, a),
                    if round { th::R_PILL } else { th::R_ROW },
                    iced::Shadow { color: th::fade(th::SHADOW_DETAIL_COVER.color, a), ..th::SHADOW_DETAIL_COVER },
                );
                let l3 = match (&t.album, t.duration) {
                    (Some(al), Some(d)) => format!("{al} · {}", w::fmt_time(d as f64)),
                    (Some(al), None) => al.clone(),
                    (None, Some(d)) => w::fmt_time(d as f64),
                    _ => String::new(),
                };
                let l2 = if round { "Artist".to_owned() } else { t.artist_line() };
                (art, t.title.clone(), l2, l3)
            }
        };
        let head = row![
            art,
            column![
                w::t(title, th::DETAIL_TITLE, c1),
                Space::new().height(th::LINE_GAP),
                w::one(l2, th::BODY_SM, c2),
                w::one(l3, th::BODY_SM, c3),
            ]
            .width(Length::Fill),
        ]
        .spacing(th::S16)
        .align_y(iced::Center);
        let acts = palette::actions(self, it);
        let act_sel = self.palette.act.min(acts.len().saturating_sub(1));
        let rows = acts.iter().enumerate().map(|(k, r)| {
            let on = k == act_sel;
            button(
                container(
                    row![
                        w::ico(r.glyph, th::ICON_SM, c2),
                        w::t(r.label, th::BODY_SM, c1).width(Length::Fill),
                        w::keys_on(r.caps, th::fade(th::KEYCAP, a), c2),
                    ]
                    .spacing(th::PANE_ROW_GAP)
                    .align_y(iced::Center),
                )
                .center_y(th::PANE_ACTION_ROW),
            )
            .padding([0.0, th::ROW_PAD_X])
            .width(Length::Fill)
            .style(move |t, st| {
                let mut s = w::row_style(on, th::R_CMD_ROW)(t, st);
                s.background = s.background.map(|b| match b {
                    Background::Color(c) => Background::Color(th::fade(c, a)),
                    b => b,
                });
                s
            })
            .on_press(Message::PaletteAction(k))
            .into()
        });
        let label = container(w::t("Actions", th::LABEL_SM, c3))
            .height(th::PANE_LABEL)
            .align_bottom(th::PANE_LABEL)
            .padding(Padding { top: 0.0, right: th::ROW_PAD_X, bottom: th::S6, left: th::ROW_PAD_X });
        // Action rows reach 10 px past the detail's 22 px inset (`.al{margin:6px -10px 0}`).
        column![
            container(head).padding([0.0, th::ROW_PAD_X]),
            Space::new().height(th::S6),
            column![label].extend(rows),
        ]
        .padding(Padding { top: th::S20, right: th::S12, bottom: 0.0, left: th::S12 })
        .into()
    }

    fn pane_footer<'a>(&'a self, items: &[PItem], sel: usize, a: f32) -> El<'a> {
        let run = items.get(sel).filter(|_| self.pane_item().is_some());
        let primary = run.and_then(|&it| palette::actions(self, it).into_iter().next());
        let hint = move |label: &'a str, caps: &[Cap]| -> El<'a> {
            row![w::t(label, th::LABEL, th::fade(th::TEXT_2, a)), w::keys_on(caps, th::fade(th::KEYCAP, a), th::fade(th::TEXT_2, a))]
                .spacing(th::HINT_GAP)
                .align_y(iced::Center)
                .into()
        };
        container(
            row![
                hint("Navigate", &[Cap::Up, Cap::Down]),
                hint("Actions", &[Cap::Right]),
                hint("Filter", &[Cap::K("Tab")]),
                Space::new().width(Length::Fill),
                primary.map(|r| hint(r.label, &[Cap::Ret])),
                hint("Close", &[Cap::K("esc")]),
            ]
            .spacing(th::S16)
            .align_y(iced::Center),
        )
        .padding(Padding { top: 0.0, right: th::S12, bottom: 0.0, left: th::S16 })
        .center_y(th::PANE_FOOT - 1.0)
        .width(Length::Fill)
        .style(move |_| container::Style { background: Some(th::fade(th::FOOTER, a).into()), ..Default::default() })
        .into()
    }
}

fn line<'a>(a: f32) -> El<'a> {
    container(Space::new())
        .width(Length::Fill)
        .height(th::LINE_W)
        .style(move |_| container::Style { background: Some(Color { a: th::LINE.a * a, ..th::LINE }.into()), ..Default::default() })
        .into()
}
