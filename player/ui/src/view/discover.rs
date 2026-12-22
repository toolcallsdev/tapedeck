//! Home: a greeting with shortcut tiles to your own things, your mixes as one row of cards, then the shelves.
//! Only the shelves in (or next to) the window are built.

use super::El;
use super::parts::shelf_row;
use super::shell::tile_art;
use crate::app::{App, Hover, Load, Menu, Message, QUICK_PICKS, Route, RowAct, discover_id, is_mix, is_rows_shelf, open_route, shelf_height};
use crate::covers::{PX_SHELF, PX_SMALL};
use crate::fx::{self, Look};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Pill};
use iced::widget::{Space, column, container, mouse_area, row, scrollable, stack};
use iced::{Color, Length, Padding};
use tapedeck_core::{Kind, Shelf, Track};

/// Left inset of shelves: the cards' own padding lines their covers up with the titles.
const SHELF_X: f32 = th::PANEL_INSET_L - th::CARD_PAD;

pub(crate) fn greeting(hour: u32) -> &'static str {
    match hour {
        5..12 => "Good morning",
        12..18 => "Good afternoon",
        _ => "Good evening",
    }
}

fn local_hour() -> u32 {
    let now = crate::when::now_secs() as i64;
    ((now + crate::when::utc_offset(now)).rem_euclid(86_400) / 3600) as u32
}

impl App {
    /// Home, with the YouTube banner above it while the server can't reach YouTube's audio.
    pub(crate) fn discover_view(&self) -> El<'_> {
        let page = self.discover_page();
        match self.youtube_blocked() {
            Some(detail) => {
                let line = if detail.is_empty() {
                    "YouTube is refusing audio to the server. Songs won't play until it answers.".to_owned()
                } else {
                    format!("YouTube is refusing audio to the server ({detail}).")
                };
                let banner = w::banner(line, Some(w::pill(None, "Open Server", &[], Pill::Secondary, true, Some(Message::Go(self.manage_route().unwrap_or(Route::Settings))))));
                column![container(banner).padding(Padding { top: th::S16, right: th::PANEL_INSET_R, bottom: 0.0, left: th::PANEL_INSET_L }), page].into()
            }
            None => page,
        }
    }

    fn discover_page(&self) -> El<'_> {
        let feed = match &self.feed {
            Load::Ready(f) => f,
            Load::Failed(e) => return self.failure(e, Message::RefreshFeed),
            _ => {
                return column![self.skeleton_shelf(), Space::new().height(th::SECTION_GAP), self.skeleton_shelf()]
                    .padding(Padding { top: th::S24, right: 0.0, bottom: 0.0, left: th::PANEL_INSET_L - th::S8 })
                    .into();
            }
        };
        let (top, h) = self.discover_view;
        let (ys, end) = (&self.shelf_y.0, self.shelf_y.1);
        // One shelf of slack on each side so a fast scroll never shows a gap.
        let first = ys.partition_point(|&y| y + th::SHELF + th::SECTION_GAP <= top).saturating_sub(1);
        let last = (ys.partition_point(|&y| y < top + h) + 1).min(self.home_rows.len());
        let above = ys.get(first).copied().unwrap_or(self.home_head) - self.home_head;
        let below = (end - ys.get(last).copied().unwrap_or(end)).max(0.0);
        let shelves = iced::widget::keyed_column(self.home_rows[first.min(last)..last].iter().map(|&si| {
            let Some(s) = feed.shelves.get(si) else {
                return (si, container(self.friends_shelf()).height(th::SHELF + th::SECTION_GAP).into());
            };
            let body = if is_rows_shelf(&s.id) {
                self.quick_picks(si, s)
            } else if is_mix(&s.id) {
                self.mixes(si)
            } else {
                self.cover_shelf(si, s)
            };
            (si, container(body).height(shelf_height(&s.id) + th::SECTION_GAP).into())
        }));
        let content = column![self.home_top(), Space::new().height(above), shelves, Space::new().height(below + self.list_bottom())];
        // The top of the page is lit in the colour of the song that plays, fading out behind the tiles.
        let (a, _) = self.tint.now(self.now.max(std::time::Instant::now()));
        let glow = container(Space::new())
            .width(Length::Fill)
            .height(self.home_head)
            .style(move |_| container::Style { background: Some(th::down(th::lift(a, 1.5), th::PANEL)), ..Default::default() });
        scrollable(stack![content].push_under(glow))
            .id(discover_id())
            .on_scroll(Message::DiscoverScrolled)
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden()))
            .height(Length::Fill)
            .into()
    }

    /// The greeting and the shortcut tiles, exactly `home_head` high.
    fn home_top(&self) -> El<'_> {
        let refresh = fx::press(
            container(w::ico(icon::REFRESH, th::ICON_SM, th::fade(th::TEXT_2, if self.feed_refreshing { th::DISABLED } else { 1.0 }))).center(th::ICON_BUTTON),
            (!self.feed_refreshing).then_some(Message::RefreshFeed),
        )
        .fills(Color::TRANSPARENT, th::FILL_1, th::FILL_1, th::R_PILL);
        let hello = container(row![w::t(greeting(local_hour()), th::PAGE_TITLE, th::TEXT), Space::new().width(Length::Fill), refresh].align_y(iced::Center))
            .center_y(th::HOME_HELLO);
        let cols = self.tile_cols();
        let tiles = self.home_tiles();
        let mut grid = column![].spacing(th::S8);
        for chunk in tiles.chunks(cols) {
            let mut line = row![].spacing(th::S8);
            for t in chunk {
                line = line.push(self.home_tile(t.clone()));
            }
            // A short last line keeps the tiles' width.
            for _ in chunk.len()..cols {
                line = line.push(Space::new().width(Length::Fill));
            }
            grid = grid.push(line);
        }
        container(column![hello, grid]).height(self.home_head).padding([0.0, th::PANEL_INSET_L]).into()
    }

    /// One shortcut: cover on the left, name, and a play button that fades in under the pointer.
    fn home_tile(&self, to: Route) -> El<'_> {
        let shelf = |id: &str| self.feed.ready().and_then(|f| f.shelves.iter().position(|s| s.id == id).map(|i| (i, &f.shelves[i])));
        let (art, name): (El<'_>, String) = match &to {
            Route::Likes => (tile_art(icon::HEART, th::liked_tile(), th::TILE_H), "Liked Songs".to_owned()),
            Route::Library => (tile_art(icon::DOWNLOAD, th::downloads_tile(), th::TILE_H), "Downloads".to_owned()),
            Route::MyPlaylist(id) => {
                let name = self.my_playlists.ready().and_then(|l| l.iter().find(|p| p.id == *id)).map(|p| p.name.clone());
                (self.playlist_art(id, th::TILE_H), name.unwrap_or_default())
            }
            Route::Shelf(id) => match shelf(id) {
                Some((_, s)) => {
                    let art = match s.items.first() {
                        Some(t) => self.cover_of(t, PX_SHELF, th::TILE_H, th::R_TILE),
                        None => w::cover(None, th::TILE_H, th::R_TILE, 1.0),
                    };
                    (art, s.title.clone())
                }
                None => (Space::new().into(), String::new()),
            },
            _ => (Space::new().into(), String::new()),
        };
        let playing = self.playing_from.as_deref() == Some(name.as_str()) && self.audio.is_playing();
        let ink = if playing { th::ACCENT } else { th::TEXT };
        let end: El<'_> = if playing { fx::bars(true).into() } else { Space::new().into() };
        let body = row![art, container(w::one(name, th::TILE, ink)).width(Length::Fill), end].spacing(th::S12).align_y(iced::Center);
        fx::press(container(body).center_y(th::TILE_H).padding(Padding { right: th::S16, ..Padding::ZERO }), Some(Message::Go(to)))
            .look(|h, p| Look { bg: Some(th::mix(th::mix(th::FILL_1, th::FILL_3, h), th::FILL_2, p)), border: th::radius(th::R_TILE), ..Look::default() })
            .dip(0.985)
            .width(Length::Fill)
            .into()
    }

    /// A shelf's title (22 bold) with its quiet line under the same baseline, and "Show all".
    fn shelf_head<'a>(&'a self, title: &'a str, sub: Option<&'a str>, all: Option<Message>) -> El<'a> {
        let mut r = row![w::t(title, th::SECTION, th::TEXT)].spacing(th::SHELF_TITLE_GAP).align_y(iced::Center);
        if let Some(sub) = sub.filter(|v| !v.is_empty()) {
            r = r.push(container(w::one(sub, th::SECONDARY, th::TEXT_3).shrink()).padding(Padding { top: th::S4, ..Padding::ZERO }));
        }
        r = r.push(Space::new().width(Length::Fill));
        if all.is_some() {
            r = r.push(show_all(all));
        }
        container(r).padding(Padding { top: 0.0, right: th::PANEL_INSET_R, bottom: 0.0, left: th::PANEL_INSET_L }).center_y(th::SHELF_HEAD).into()
    }

    // ------------------------------------------------------------ your mixes

    /// Every mix as a card: its first cover with the mix's name on it, as Spotify draws "Your top mixes".
    fn mixes(&self, first: usize) -> El<'_> {
        let Some(feed) = self.feed.ready() else { return Space::new().into() };
        let list: Vec<(usize, &Shelf)> = feed.shelves.iter().enumerate().filter(|(_, s)| is_mix(&s.id)).collect();
        let n = list.len();
        let focus = self.focus.filter(|(si, _)| *si == first).map(|(_, ii)| ii);
        let cards = row(list.into_iter().enumerate().map(|(k, (si, s))| {
            let on = self.playing_from.as_deref() == Some(s.title.as_str());
            let caption = column![
                w::one(s.title.as_str(), th::TITLE, if on { th::ACCENT } else { th::TEXT }),
                Space::new().height(th::CAPTION_LINE_GAP),
                w::one(s.subtitle.as_deref().unwrap_or(""), th::SECONDARY, th::TEXT_2),
            ];
            fx::card(
                self.mix_art(s, th::COVER_SHELF, PX_SHELF),
                caption.into(),
                th::COVER_SHELF,
                Some(Message::Go(Route::Shelf(s.id.clone()))),
                Some(Message::PlayMixCard(si)),
                on && self.audio.is_playing(),
                focus == Some(k),
            )
            .into()
        }));
        column![self.shelf_head("Made for you", None, None), container(shelf_row(cards.into(), n, focus)).padding(Padding { left: SHELF_X, ..Padding::ZERO })].into()
    }

    /// A mix's cover: its first song's art, a dark foot, and the mix's name beside a bar in the art's colour.
    pub(crate) fn mix_art<'a>(&'a self, s: &'a Shelf, size: f32, px: u32) -> El<'a> {
        let r = th::R_SHELF_COVER;
        let art = match s.items.first() {
            Some(t) => self.cover_of(t, px, size, r),
            None => w::cover(None, size, r, 1.0),
        };
        if !is_mix(&s.id) {
            return art;
        }
        let hue = th::lift(self.hue(s.items.first().and_then(|t| t.cover.as_ref())), 2.2);
        let foot = container(Space::new()).width(size).height(size / 2.0).style(move |_| container::Style {
            background: Some(th::down(th::fade(th::BASE, 0.0), th::fade(th::BASE, 0.88))),
            border: iced::Border { radius: iced::border::Radius { bottom_left: r, bottom_right: r, ..Default::default() }, ..Default::default() },
            ..Default::default()
        });
        let ty = if size > th::COVER_SHELF { th::TOP_LINE } else { th::PANEL_TITLE };
        let bar = container(Space::new()).width(th::S4).height(ty.line).style(move |_| container::Style { background: Some(hue.into()), ..Default::default() });
        let label = row![bar, w::one(s.title.as_str(), ty, th::TEXT).width(size - th::S28)].spacing(th::S8).align_y(iced::Center);
        // Drawn in a layer of their own: images are drawn above boxes otherwise.
        stack![art, container(foot).align_bottom(size), container(label).align_bottom(size).padding(Padding { bottom: th::S12, ..Padding::ZERO })].into()
    }

    // ------------------------------------------------------------ quick picks

    fn quick_picks<'a>(&'a self, si: usize, s: &'a Shelf) -> El<'a> {
        let n = self.quick_n();
        let items: Vec<&Track> = s.items.iter().take(QUICK_PICKS / 3 * n).collect();
        let cols = self.quick_cols;
        let rows = items.chunks(n).enumerate().map(|(r, chunk)| {
            row(chunk.iter().enumerate().map(|(c, t)| {
                // Measured column widths once the feed is laid out; equal shares otherwise.
                let w = if cols[c] > 0.0 { Length::Fixed(cols[c]) } else { Length::Fill };
                container(self.quick_row(si, r * n + c, t)).width(w).into()
            }))
            .spacing(th::S14)
            .into()
        });
        let grid = container(column(rows)).padding(Padding { left: th::PANEL_INSET_L - th::S8, right: th::PANEL_INSET_R, ..Padding::ZERO });
        column![self.shelf_head(&s.title, s.subtitle.as_deref(), Some(Message::Go(Route::Shelf(s.id.clone())))), Space::new().height(th::S4), grid].into()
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
                if self.can_turn_down(t) {
                    sheet.push(item(icon::PROHIBIT, "Don't recommend this", RowAct::NotForMe));
                }
                if let Some(d) = self.download_of(t) {
                    sheet.push(w::menu_row(icon::DOWNLOAD, "Download", th::TEXT, Message::Download(d, t.title.clone())));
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
        let playing = self.is_playing(t);
        let end: El<'a> = if hovered {
            let heart = fx::heart(self.is_liked(t), Some(Message::Like(t.clone())), th::ICON_SM, th::BUTTON_SM_H);
            // Said right where a suggestion is seen, as Spotify's minus button does.
            let no = w::icon_button_sized(w::ico(icon::PROHIBIT, th::ICON_SM, th::TEXT_2), th::BUTTON_SM_H, self.can_turn_down(t).then(|| Message::NotForMe(Box::new(t.clone()))));
            row![no, heart, self.shelf_more(si, ii, t, th::BUTTON_SM_H)].spacing(th::S2).into()
        } else if playing {
            fx::bars(self.audio.is_playing()).into()
        } else {
            w::t(t.duration.map(|d| w::fmt_time(d as f64)).unwrap_or_default(), th::NUM, th::TEXT_3).into()
        };
        let r = row![
            self.cover_of(t, PX_SMALL, th::COVER_QUICK, th::R_COVER_MD),
            column![w::one(&t.title, th::TITLE, if playing { th::ACCENT } else { th::TEXT }), w::one(t.artist_line(), th::SECONDARY, th::TEXT_2)].width(Length::Fill),
            end,
        ]
        .spacing(th::S12)
        .align_y(iced::Center);
        let rest = if menu_open { th::FILL_1 } else { Color::TRANSPARENT };
        let body = container(r).center_y(th::QUICK_ROW).padding(Padding { top: 0.0, right: th::QUICK_PAD_R, bottom: 0.0, left: th::S8 });
        let press = fx::press(body, Some(if playing { Message::TogglePlay } else { Message::PlayShelf(si, ii) }))
            .look(move |h, p| Look {
                bg: Some(th::mix(th::mix(rest, th::FILL_1, h), th::FILL_2, p)),
                border: if focused { iced::Border { color: th::TEXT, width: th::FOCUS_W, radius: th::R_ROW.into() } } else { th::radius(th::R_ROW) },
                ..Look::default()
            })
            .dip(1.0)
            .width(Length::Fill)
            .on_right(Some(Message::OpenMenu(Some(Menu::Shelf(si, ii)))));
        mouse_area(press).on_enter(Message::Hover(h)).on_exit(Message::Unhover(h)).into()
    }

    // ------------------------------------------------------------ cover shelves

    fn cover_shelf<'a>(&'a self, si: usize, s: &'a Shelf) -> El<'a> {
        let songs = s.items.iter().all(|t| t.kind == Kind::Song);
        let all = songs.then(|| Message::Go(Route::Shelf(s.id.clone())));
        let focus = self.focus.filter(|(f, _)| *f == si).map(|(_, ii)| ii);
        let cards = row(s.items.iter().enumerate().map(|(ii, t)| {
            let sub = if t.kind == Kind::Artist { "Artist".to_owned() } else { t.artist_line() };
            let song = t.kind == Kind::Song;
            let play = song.then(|| if self.is_playing(t) { Message::TogglePlay } else { Message::PlayShelf(si, ii) });
            let open = open_route(t).map(Message::Go).or_else(|| play.clone());
            self.cover_card(t, sub, open, play, focus == Some(ii))
        }));
        column![
            self.shelf_head(&s.title, s.subtitle.as_deref(), all),
            container(shelf_row(cards.into(), s.items.len(), focus)).padding(Padding { left: SHELF_X, ..Padding::ZERO }),
        ]
        .into()
    }
}

/// The quiet "Show all" at the end of a shelf's title line.
pub(crate) fn show_all<'a>(on: Option<Message>) -> El<'a> {
    fx::press(container(w::t("Show all", th::LABEL, th::TEXT_2)).padding([th::S4, th::S8]), on)
        .look(|h, _| Look { bg: Some(th::fade(th::FILL_1, h)), border: th::radius(th::R_PILL), ..Look::default() })
        .into()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_greeting_follows_the_clock() {
        let g = |h| super::greeting(h);
        assert_eq!((g(4), g(5), g(11), g(12), g(17), g(18), g(23)), ("Good evening", "Good morning", "Good morning", "Good afternoon", "Good afternoon", "Good evening", "Good evening"));
    }
}
