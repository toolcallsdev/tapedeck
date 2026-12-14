//! Discover (`discover.png`): quick picks as three columns of rows, then shelves
//! of 160 px covers. The page is a virtual list of fixed-height shelves: only
//! shelves in (or next to) the viewport are built.

use super::El;
use crate::app::{App, Hover, Load, Menu, Message, QUICK_PICKS, RowAct, discover_id, is_rows_shelf, open_route, shelf_height};
use crate::covers::{PX_SHELF, PX_SMALL};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Cap, Pill};
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, stack};
use iced::{Length, Padding, Shadow};
use std::time::{SystemTime, UNIX_EPOCH};
use tapedeck_core::{Kind, Shelf, Track};

/// Room around a cover for the 2 px focus outline at 3 px offset.
const RING: f32 = th::FOCUS_GAP;
/// Rows in a quick-picks column.
const QUICK_COLS: usize = 3;

impl App {
    /// Discover, with the YouTube banner above it while the server can't reach YouTube's audio.
    pub(crate) fn discover_view(&self) -> El<'_> {
        let page = self.discover_page();
        match self.youtube_blocked() {
            Some(detail) => {
                let line = if detail.is_empty() {
                    "YouTube is refusing audio to the server. Songs won't play until it answers.".to_owned()
                } else {
                    format!("YouTube is refusing audio to the server ({detail}).")
                };
                let banner = w::banner(line, Some(w::pill(None, "Open System", &[], Pill::Secondary, true, Some(Message::Go(crate::app::Route::System)))));
                column![container(banner).padding(Padding { top: th::LIST_TOP, right: th::PANEL_INSET_R, bottom: 0.0, left: th::PANEL_INSET_L }), page].into()
            }
            None => page,
        }
    }

    fn discover_page(&self) -> El<'_> {
        let feed = match &self.feed {
            Load::Ready(f) => f,
            Load::Failed(e) => return self.failure(e, Message::RefreshFeed),
            _ => {
                return column![self.skeleton_shelf(), Space::new().height(th::SECTION_GAP), self.skeleton_rows(th::SKEL_ROWS / 2)]
                    .padding(Padding { top: th::PAGE_HEAD, right: 0.0, bottom: 0.0, left: th::PANEL_INSET_L - th::S8 })
                    .into();
            }
        };
        let header = self.discover_header(feed.generated);
        let (top, h) = self.discover_view;
        let ys = &self.shelf_y.0;
        // One shelf of slack on each side so a fast scroll never shows a gap.
        let first = ys.partition_point(|&y| y + th::SHELF + th::SECTION_GAP <= top).saturating_sub(1);
        let last = (ys.partition_point(|&y| y < top + h) + 1).min(feed.shelves.len());
        let above = ys.get(first).copied().unwrap_or(th::PAGE_HEAD) - th::PAGE_HEAD;
        let below = (self.shelf_y.1 - ys.get(last).copied().unwrap_or(self.shelf_y.1)).max(0.0);
        let bottom_pad = if self.column_shown() { th::S24 } else { th::CAPSULE_CLEARANCE };
        let shelves = iced::widget::keyed_column(feed.shelves[first..last].iter().enumerate().map(|(k, s)| {
            let si = first + k;
            (
                si,
                container(if is_rows_shelf(&s.id) { self.quick_picks(si, s) } else { self.cover_shelf(si, s) })
                    .height(shelf_height(&s.id) + th::SECTION_GAP)
                    .into(),
            )
        }));
        let content = column![header, Space::new().height(above), shelves, Space::new().height(below + bottom_pad)]
            .padding(Padding { top: th::LIST_TOP, right: 0.0, bottom: 0.0, left: th::PANEL_INSET_L - th::S8 });
        scrollable(content)
            .id(discover_id())
            .on_scroll(Message::DiscoverScrolled)
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden()))
            .height(Length::Fill)
            .into()
    }

    fn discover_header(&self, generated: f64) -> El<'_> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        let mins = ((now - generated) / 60.0).max(0.0).round() as u64;
        let ago = match mins {
            0 => "Updated just now".to_owned(),
            1 => "Updated 1 min ago".to_owned(),
            m if m < 120 => format!("Updated {m} min ago"),
            m => format!("Updated {} hr ago", m / 60),
        };
        let head = container(
            row![
                w::t("Discover", th::PAGE_TITLE, th::TEXT),
                Space::new().width(Length::Fill),
                w::t(ago, th::SECONDARY, th::TEXT_3),
                if self.feed_refreshing {
                    w::pill(Some(icon::REFRESH), "Refreshing\u{2026}", &[], Pill::Ghost, true, None)
                } else {
                    w::pill(Some(icon::REFRESH), "Refresh", &[Cap::Cmd, Cap::K("R")], Pill::Ghost, true, Some(Message::RefreshFeed))
                },
            ]
            .spacing(th::S8)
            .align_y(iced::Center),
        )
        .padding(Padding { top: 0.0, right: th::PANEL_INSET_R, bottom: 0.0, left: th::S8 })
        .height(th::PAGE_HEAD - th::S20);
        column![head, Space::new().height(th::S20)].into()
    }

    fn shelf_head<'a>(&'a self, s: &'a Shelf, tools: El<'a>) -> El<'a> {
        let mut r = row![w::t(s.title.as_str(), th::SECTION, th::TEXT)].spacing(th::SHELF_TITLE_GAP).align_y(iced::Center);
        if let Some(sub) = s.subtitle.as_deref().filter(|v| !v.is_empty()) {
            r = r.push(container(w::one(sub, th::SECONDARY, th::TEXT_3).shrink()).padding(Padding { top: th::BASELINE_NUDGE, ..Padding::ZERO }));
        }
        container(r.push(Space::new().width(Length::Fill)).push(tools))
            .padding(Padding { top: 0.0, right: th::PANEL_INSET_R, bottom: 0.0, left: th::S8 })
            .height(th::SHELF_HEAD - th::S12)
            .center_y(th::SHELF_HEAD - th::S12)
            .into()
    }

    // ------------------------------------------------------------ quick picks

    fn quick_picks<'a>(&'a self, si: usize, s: &'a Shelf) -> El<'a> {
        let label = format!("Play all {}", s.items.len());
        let tools = w::pill(Some(icon::PLAY), label, &[], Pill::Secondary, true, Some(Message::PlayShelf(si, 0)));
        let items: Vec<&Track> = s.items.iter().take(QUICK_PICKS).collect();
        let cols = self.quick_cols;
        let rows = items.chunks(QUICK_COLS).enumerate().map(|(r, chunk)| {
            row(chunk.iter().enumerate().map(|(c, t)| {
                // Measured column widths once the feed is laid out; equal thirds before that.
                let w = if cols[c] > 0.0 { Length::Fixed(cols[c]) } else { Length::Fill };
                container(self.quick_row(si, r * QUICK_COLS + c, t)).width(w).into()
            }))
            .spacing(th::S14)
            .into()
        });
        let grid = container(column(rows)).padding(Padding { right: th::PANEL_INSET_R, ..Padding::ZERO });
        column![self.shelf_head(s, tools), Space::new().height(th::S12), grid].into()
    }

    /// A Quick picks song's ⋯ button and its menu ("Add to playlist" first), `size` px square.
    pub(crate) fn shelf_more<'a>(&'a self, si: usize, ii: usize, t: &'a Track, size: f32) -> El<'a> {
        let open = matches!(self.menu, Some(Menu::Shelf(a, b) | Menu::ShelfAddTo(a, b)) if (a, b) == (si, ii));
        let toggle = Message::OpenMenu(if open { None } else { Some(Menu::Shelf(si, ii)) });
        let menu = match self.menu {
            Some(Menu::ShelfAddTo(a, b)) if (a, b) == (si, ii) => Some(self.add_to_menu(t)),
            Some(Menu::Shelf(a, b)) if (a, b) == (si, ii) => {
                let item = |g: char, label: &'a str, a: RowAct| w::menu_row(g, label, th::TEXT, Message::ShelfAction(si, ii, a));
                let mut sheet = Vec::new();
                if self.can_add_to_playlist(t) {
                    sheet.push(item(icon::PLUS, "Add to playlist", RowAct::AddTo));
                }
                sheet.push(item(icon::SKIP_FORWARD, "Play next", RowAct::PlayNext));
                sheet.push(item(icon::QUEUE, "Add to queue", RowAct::AddToQueue));
                if t.video_id.is_some() {
                    sheet.push(item(icon::RADIO, "Start radio", RowAct::Radio));
                }
                if t.album_id.is_some() {
                    sheet.push(item(icon::DISC, "Go to album", RowAct::GoAlbum));
                }
                if t.artist_id.is_some() {
                    sheet.push(item(icon::USER, "Go to artist", RowAct::GoArtist));
                }
                if t.share_link().is_some() {
                    sheet.push(item(icon::EXPORT, "Copy link", RowAct::CopyLink));
                }
                Some(w::menu_box(sheet))
            }
            _ => None,
        };
        let more = w::icon_button_sized(w::ico(icon::MORE, th::ICON_SM, th::TEXT_2), size, Some(toggle));
        w::popup(more, menu, Message::OpenMenu(None)).into()
    }

    fn quick_row<'a>(&'a self, si: usize, ii: usize, t: &'a Track) -> El<'a> {
        let h = Hover::Quick(ii);
        let menu_open = matches!(self.menu, Some(Menu::Shelf(a, b) | Menu::ShelfAddTo(a, b)) if (a, b) == (si, ii));
        let hovered = self.hover == Some(h) || menu_open;
        let focused = self.focus == Some((si, ii));
        let title_c = if self.is_playing(t) { th::ACCENT } else { th::TEXT };
        let end: El<'a> = if hovered {
            row![
                self.small_heart(t),
                w::icon_button_sized(w::ico(icon::DOWNLOAD, th::ICON_SM, th::TEXT_2), th::BUTTON_SM_H, crate::app::download_item(t).map(|d| Message::Download(d, t.title.clone()))),
                self.shelf_more(si, ii, t, th::BUTTON_SM_H),
            ]
            .spacing(th::S2)
            .into()
        } else {
            w::t(t.duration.map(|d| w::fmt_time(d as f64)).unwrap_or_default(), th::NUM, th::TEXT_3).into()
        };
        let r = row![
            self.cover_of(t, PX_SMALL, th::COVER_QUICK, th::R_COVER_MD),
            column![w::one(&t.title, th::TITLE, title_c), w::one(t.artist_line(), th::SECONDARY, th::TEXT_2)].width(Length::Fill),
            end,
        ]
        .spacing(th::S12)
        .align_y(iced::Center);
        let b = button(container(r).center_y(th::QUICK_ROW))
            .padding(Padding { top: 0.0, right: th::QUICK_PAD_R, bottom: 0.0, left: th::S8 })
            .width(Length::Fill)
            .style(move |th_, st| {
                let mut s = w::row_style(false, th::R_ROW)(th_, st);
                if hovered && s.background.is_none() {
                    s.background = Some(th::FILL_1.into());
                }
                if focused {
                    s.border = iced::Border { color: th::TEXT, width: th::FOCUS_W, radius: th::R_ROW.into() };
                }
                s
            })
            .on_press(Message::PlayShelf(si, ii));
        mouse_area(b)
            .on_enter(Message::Hover(h))
            .on_exit(Message::Unhover(h))
            .on_right_press(Message::OpenMenu(Some(Menu::Shelf(si, ii))))
            .into()
    }

    fn small_heart(&self, t: &Track) -> El<'_> {
        let liked = self.is_liked(t);
        let g = if liked { w::ico_fill(icon::HEART, th::ICON_SM, th::ACCENT) } else { w::ico(icon::HEART, th::ICON_SM, th::TEXT_2) };
        w::icon_button_sized(g, th::BUTTON_SM_H, Some(Message::Like(t.clone())))
    }

    // ------------------------------------------------------------ cover shelves

    fn cover_shelf<'a>(&'a self, si: usize, s: &'a Shelf) -> El<'a> {
        let step = self.cards_per_page();
        let first = self.shelf_page.get(&si).copied().unwrap_or(0).min(s.items.len().saturating_sub(1));
        let can_back = first > 0;
        let can_fwd = first + step < s.items.len();
        let mut tools = row![].spacing(th::S14).align_y(iced::Center);
        if self.focus.is_some_and(|(f, _)| f == si) {
            tools = tools.push(w::hint("Play", &[Cap::Ret])).push(w::hint("Queue", &[Cap::Cmd, Cap::Ret]));
        }
        if s.items.len() > step {
            tools = tools.push(
                row![
                    w::pager(icon::CARET_LEFT, can_back.then_some(Message::ShelfPage(si, -1))),
                    w::pager(icon::CARET_RIGHT, can_fwd.then_some(Message::ShelfPage(si, 1))),
                ]
                .spacing(th::S6),
            );
        }
        let cards = s.items.iter().enumerate().skip(first).take(step).map(|(ii, t)| self.card(si, ii, t));
        let strip = container(row(cards).spacing(th::SHELF_GAP - 2.0 * RING))
            .padding(Padding { left: th::S8 - RING, ..Padding::ZERO })
            .width(Length::Fill)
            .clip(true);
        column![self.shelf_head(s, tools.into()), Space::new().height(th::S12 - RING), strip].into()
    }

    fn card<'a>(&'a self, si: usize, ii: usize, t: &'a Track) -> El<'a> {
        let round = t.kind == Kind::Artist;
        let r = if round { th::R_PILL } else { th::R_SHELF_COVER };
        let focused = self.focus == Some((si, ii));
        let art = self.cover_of(t, PX_SHELF, th::COVER_SHELF, r);
        let mut art_stack = stack![art];
        if focused {
            let go = container(w::ico(icon::PLAY, th::ICON_PLAY_SMALL, th::INVERSE)).center(th::PLAY_ON_COVER).style(|_| iced::widget::container::Style {
                background: Some(th::TEXT.into()),
                border: th::radius(th::R_PILL),
                shadow: th::SHADOW_PLAY,
                ..Default::default()
            });
            art_stack = art_stack.push(container(go).align_right(Length::Fill).align_bottom(Length::Fill).padding(th::S8));
        }
        // The ring is always there (transparent) so focus never moves the layout.
        let ring = container(art_stack).padding(RING).style(move |_| iced::widget::container::Style {
            border: iced::Border {
                color: if focused { th::TEXT } else { iced::Color::TRANSPARENT },
                width: th::FOCUS_W,
                radius: (r + RING).into(),
            },
            shadow: Shadow::default(),
            ..Default::default()
        });
        let ring = container(ring).padding(0);
        let on = match open_route(t) {
            Some(route) => Message::Go(route),
            None if t.kind == Kind::Song => Message::PlayShelf(si, ii),
            None => Message::Ignore,
        };
        let title_c = if self.is_playing(t) { th::ACCENT } else { th::TEXT };
        let sub = if t.kind == Kind::Artist { "Artist".to_owned() } else { t.artist_line() };
        let caption = column![
            Space::new().height(th::CAPTION_GAP - RING),
            w::one(&t.title, th::TITLE, title_c),
            Space::new().height(th::CAPTION_LINE_GAP),
            w::one(sub, th::SECONDARY, th::TEXT_2),
        ]
        .padding([0.0, RING]);
        let body = column![ring, caption].width(th::COVER_SHELF + 2.0 * RING);
        let body: El<'a> = if round { container(body).center_x(th::COVER_SHELF + 2.0 * RING).into() } else { body.into() };
        button(body)
            .padding(0)
            .style(|_, _| iced::widget::button::Style::default())
            .on_press(on)
            .into()
    }
}
