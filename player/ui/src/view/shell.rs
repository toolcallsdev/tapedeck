//! The window: a black sheet with the top bar (Home and search in the middle), Your Library on the left, the
//! page, Queue or Now playing on the right when asked for, and the player along the bottom. The layout is
//! Spotify's desktop app, panel for panel.

use super::El;
use super::books::ON_PANEL;
use super::profile;
use super::tour::Stop;
use crate::app::{App, Hover, Load, Message, NowPlace, RightPanel, Route, SideFilter, top_search_id};
use crate::coach::Side;
use crate::covers::{PX_LARGE, PX_SHELF, PX_SMALL};
use crate::fx::{self, Look, TabsLook};
use crate::theme::{self as th, icon};
use crate::widgets as w;
use iced::widget::{Space, column, container, mouse_area, row, scrollable, stack, text_input};
use iced::{Background, Color, Length, Padding};
use tapedeck_core::Track;

/// A round (or pill) button on the black bar.
fn bar_button<'a>(content: impl Into<El<'a>>, d: f32, on: Option<Message>) -> El<'a> {
    fx::press(container(content).center(d), on).fills(th::FIELD, th::FIELD_HOVER, th::FIELD, d / 2.0).grow(0.04).into()
}

/// An icon that brightens under the pointer, with no box around it (Spotify's player icons).
pub(crate) fn quiet_icon<'a>(cp: char, size: f32, on: bool, press: Option<Message>) -> El<'a> {
    let enabled = press.is_some();
    let ink = if on { th::ACCENT } else { th::TEXT_2 };
    let ink = th::fade(ink, if enabled { 1.0 } else { th::DISABLED });
    let dot: El<'a> = if on {
        container(Space::new()).width(th::S4).height(th::S4).style(|_| container::Style { background: Some(th::ACCENT.into()), border: th::radius(th::S2), ..Default::default() }).into()
    } else {
        Space::new().height(th::S4).into()
    };
    let body = stack![
        container(w::ico(cp, size, ink)).center(th::ICON_BUTTON),
        container(dot).align_bottom(th::ICON_BUTTON).center_x(th::ICON_BUTTON),
    ];
    fx::press(body, press)
        .look(move |h, _| Look { bg: Some(th::fade(th::FILL_1, h)), border: th::radius(th::R_PILL), ..Look::default() })
        .into()
}

fn panel<'a>(content: impl Into<El<'a>>) -> container::Container<'a, Message> {
    container(content).height(Length::Fill).clip(true).style(w::surface(th::PANEL, None, th::R_SHELL))
}

impl App {
    pub(crate) fn shell(&self) -> El<'_> {
        let mut page = stack![fx::enter(self.page(), self.page_key(), th::PANEL)];
        if let Some(toast) = self.toast_view() {
            page = page.push(container(toast).align_bottom(Length::Fill).center_x(Length::Fill).padding(Padding { bottom: th::S16, ..Padding::ZERO }));
        }
        let mut middle = row![self.sidebar(), panel(page).width(Length::Fill)].spacing(th::SHELL_GAP);
        if let Some(which) = self.right_shown() {
            middle = middle.push(panel(self.right_panel(which)).width(th::RIGHT_W));
        }
        let body = column![
            self.top_bar(),
            container(middle).padding([0.0, th::SHELL_GAP]).height(Length::Fill),
            self.player_bar(),
        ];
        let mut layers = stack![body];
        if let Some(m) = self.account_menu() {
            layers = layers.push(m);
        }
        if let Some(m) = self.card_menu_overlay() {
            layers = layers.push(m);
        }
        if let Some(m) = self.desktop_menu_overlay() {
            layers = layers.push(m);
        }
        if let Some(p) = self.palette_overlay() {
            layers = layers.push(p);
        }
        if let Some(s) = self.share_overlay() {
            layers = layers.push(s);
        }
        if let Some(s) = self.story_overlay() {
            layers = layers.push(s);
        }
        layers.into()
    }

    // ------------------------------------------------------------ top bar

    fn top_bar(&self) -> El<'_> {
        let arrow = |g: char, on: Option<Message>| -> El<'_> {
            let ink = th::fade(th::TEXT_2, if on.is_some() { 1.0 } else { th::DISABLED });
            fx::press(container(w::ico(g, th::ICON, ink)).center(th::ICON_BUTTON), on).fills(Color::TRANSPARENT, th::FILL_1, th::FILL_1, th::R_PILL).into()
        };
        let left = row![
            Space::new().width(if self.traffic_lights { th::LIGHTS_W } else { th::S8 }),
            arrow(icon::CARET_LEFT, (!self.history_is_empty()).then_some(Message::Back)),
            arrow(icon::CARET_RIGHT, (!self.forward_is_empty()).then_some(Message::Forward)),
        ]
        .align_y(iced::Center);

        // What was typed belongs to the Search page; elsewhere the field is empty and ready.
        let typed = if self.route == Route::Search { self.search_q.as_str() } else { "" };
        let home_on = self.route == Route::Discover;
        let house = if home_on { w::ico_fill(icon::HOUSE, th::ICON_390, th::TEXT) } else { w::ico(icon::HOUSE, th::ICON_390, th::TEXT_2) };
        let home = bar_button(house, th::BAR_FIELD_H, Some(Message::Go(Route::Discover)));
        let input = text_input("What do you want to play?", typed)
            .id(top_search_id())
            .on_input(Message::TopSearch)
            .on_submit(Message::TopSearchSubmit)
            .size(th::TITLE.size)
            .font(th::SANS)
            .padding(0)
            .style(super::bare_field);
        let mut field = row![w::ico(icon::SEARCH, th::ICON_390, th::TEXT_2), input].spacing(th::S12).align_y(iced::Center);
        if typed.is_empty() {
            field = field.push(w::keys(&[w::Cap::Cmd, w::Cap::K("K")]));
        } else {
            field = field.push(w::icon_button_sized(w::ico(icon::CLOSE, th::ICON_SM, th::TEXT_2), th::BUTTON_SM_H, Some(Message::TopSearch(String::new()))));
        }
        let searching = self.route == Route::Search;
        // The whole field takes the click, not only the line of text in it.
        let field = fx::press(container(field).center_y(th::BAR_FIELD_H).padding([0.0, th::S12]).width(self.bar_field_w()), Some(Message::TopSearchFocus))
            .name("search-field")
            .dip(1.0)
            .look(move |h, _| Look {
                bg: Some(if searching { th::FIELD_HOVER } else { th::mix(th::FIELD, th::FIELD_HOVER, h) }),
                border: th::radius(th::BAR_FIELD_H / 2.0),
                ..Look::default()
            });
        let centre = row![self.tour_at(Stop::Discover, Side::Below, home), self.tour_at(Stop::Search, Side::Below, field.into())]
            .spacing(th::S8)
            .align_y(iced::Center);

        let mut right = row![].spacing(th::S8).align_y(iced::Center);
        if self.busy_jobs() > 0 {
            // Downloads running: one quiet icon that opens Activity, and nothing when there are none.
            right = right.push(quiet_icon(icon::DOWNLOAD, th::ICON, true, Some(Message::Go(Route::Activity))));
        }
        if self.has_social() {
            // Lit while a jam runs, or when someone has invited you to one.
            let lit = self.social.jam.is_some() || !self.social.invites.is_empty() || self.right_shown() == Some(RightPanel::Friends);
            right = right.push(quiet_icon(icon::USERS, th::ICON_390, lit, Some(Message::ShowRight(RightPanel::Friends))));
        }
        if let Some(dm) = &self.desktop_menu {
            right = right.push(quiet_icon(icon::MORE, th::ICON, false, Some(Message::DesktopMenu(!dm.open))));
        }
        let ring = container(self.avatar(th::ICON_BUTTON, th::AVATAR_T)).center(th::BAR_FIELD_H).style(|_| container::Style {
            background: Some(th::FIELD.into()),
            border: th::radius(th::R_PILL),
            ..Default::default()
        });
        let who = fx::press(ring, Some(Message::AccountMenu(self.account.is_none()))).grow(0.04).into();
        right = right.push(self.tour_at(Stop::Account, Side::Below, who));

        // The middle stays in the middle of the window whatever is on the sides.
        let bar = stack![
            container(centre).center_x(Length::Fill).center_y(th::BAR_ROW),
            row![left, Space::new().width(Length::Fill), right].align_y(iced::Center).height(th::BAR_ROW).padding(Padding { right: th::S16, left: th::S8, ..Padding::ZERO }),
        ];
        // The empty part of the bar moves the window, as a titlebar does.
        self.drag_bar(container(bar).height(th::TOP_BAR).width(Length::Fill).into())
    }

    /// The person's picture, or their initial on the accent colour, `d` pt across.
    pub(crate) fn avatar(&self, d: f32, ty: th::Type) -> El<'_> {
        let name = self.whoami.as_ref().and_then(|w| w.username.as_deref());
        self.avatar_of(self.my_avatar(), name, d, ty)
    }

    /// Anyone's picture or initial.
    pub(crate) fn avatar_of<'a>(&'a self, picture: Option<String>, name: Option<&str>, d: f32, ty: th::Type) -> El<'a> {
        if let Some(p) = picture {
            let slot = self.covers.get(&(p, if d > th::AVATAR_LG { PX_LARGE } else { PX_SHELF }));
            if let crate::covers::Slot::Ready(_) = slot {
                return w::cover(Some(slot), d, d / 2.0, 1.0);
            }
        }
        let letter = name.and_then(profile::initial);
        let known = letter.is_some();
        let face: El<'a> = match letter {
            Some(l) => w::t(l, ty, th::ACCENT_INK).into(),
            None => w::ico(icon::USER, d / 2.0, th::TEXT_2).into(),
        };
        container(face)
            .center(d)
            .style(move |_| container::Style {
                background: Some(if known { th::ACCENT } else { th::FILL_2 }.into()),
                border: th::radius(d / 2.0),
                ..Default::default()
            })
            .into()
    }

    // ------------------------------------------------------------ Your Library

    fn sidebar(&self) -> El<'_> {
        let rail = self.rail();
        let fold = |g: char| {
            fx::press(container(w::ico(g, th::ICON_390, th::TEXT_2)).center(th::ICON_BUTTON), Some(Message::ToggleRail))
                .fills(Color::TRANSPARENT, th::FILL_1, th::FILL_1, th::R_PILL)
        };
        let new = |d: f32| -> El<'_> {
            let open = self.menu == Some(crate::app::Menu::Create);
            let toggle = Message::OpenMenu(if open { None } else { Some(crate::app::Menu::Create) });
            let plus = fx::press(container(w::ico(icon::PLUS, th::ICON, th::TEXT_2)).center(d), (!self.playlists_forbidden()).then_some(toggle))
                .fills(th::FILL_1, th::FILL_2, th::FILL_1, d / 2.0)
                .grow(0.04);
            let menu = open.then(|| {
                let mut rows = vec![w::menu_row(icon::PLAYLIST, "New playlist", th::TEXT, Message::NewPlaylist(None))];
                if self.may().import {
                    rows.push(w::menu_row(icon::LINK, "Import from a link", th::TEXT, Message::ImportPrompt));
                    rows.push(w::menu_row(icon::DOWNLOAD, "Bring your library", th::TEXT, Message::Go(Route::Import)));
                }
                w::menu_box(rows)
            });
            let menu = w::popup(plus, menu, Message::OpenMenu(None));
            if rail { menu.left().into() } else { menu.into() }
        };
        if rail {
            let head = column![fold(icon::LIBRARY), new(th::ICON_BUTTON)].spacing(th::S12).align_x(iced::Center).padding([th::S12, 0.0]);
            let head = self.tour_at(Stop::Library, Side::Below, container(head).center_x(th::RAIL_W).into());
            let body = column![head, self.side_list(true)];
            return panel(body).width(th::RAIL_W).into();
        }
        let title = row![
            fold(icon::LIBRARY),
            w::t("Your Library", th::PANEL_TITLE, th::TEXT),
            Space::new().width(Length::Fill),
            new(th::ICON_BUTTON),
        ]
        .spacing(th::S4)
        .align_y(iced::Center)
        .padding(Padding { top: th::S12, right: th::S14, bottom: th::S12, left: th::S14 });
        let head: El<'_> = self.tour_at(Stop::Library, Side::Below, title.into());
        let mut body = column![head];
        if self.side_filters().len() > 1 {
            body = body.push(self.side_chips(th::SIDEBAR_W));
        }
        panel(body.push(self.side_list(false))).width(th::SIDEBAR_W).into()
    }

    /// Your Library's chips in a list `width` across: a second row when one can't hold them all.
    fn side_chips(&self, width: f32) -> El<'_> {
        let mut rows: Vec<Vec<SideFilter>> = vec![Vec::new()];
        let mut x = 0.0;
        for f in self.side_filters() {
            let w = w::text_width(f.label(), th::BUTTON_SM).ceil() + 2.0 * th::S12;
            if x > 0.0 && x + th::S8 + w > width - th::S16 - th::S8 {
                rows.push(Vec::new());
                x = 0.0;
            }
            x += w + if x > 0.0 { th::S8 } else { 0.0 };
            if let Some(r) = rows.last_mut() {
                r.push(f);
            }
        }
        let chips = rows.into_iter().map(|r| {
            let sel = r.iter().position(|f| *f == self.side_filter).unwrap_or(usize::MAX);
            let options = r.into_iter().map(|f| {
                // A second press on the chosen chip shows everything again.
                let to = if f == self.side_filter { SideFilter::All } else { f };
                (f.label(), Some(Message::SideFilter(to)))
            });
            fx::tabs(options, sel, TabsLook::Chips).into()
        });
        container(column(chips).spacing(th::S8)).padding(Padding { left: th::S16, bottom: th::S8, ..Padding::ZERO }).into()
    }

    /// What Your Library lists under the chosen chip, in order.
    pub(crate) fn side_routes(&self) -> Vec<Route> {
        let f = self.side_filter;
        let mut v = Vec::new();
        if matches!(f, SideFilter::All | SideFilter::Playlists) {
            v.extend([Route::Likes, Route::Library]);
            v.extend(self.my_playlists.ready().map_or(&[][..], |l| l.as_slice()).iter().map(|p| Route::MyPlaylist(p.id.clone())));
            v.extend(self.social.with_me.iter().filter_map(|x| x.id.clone().map(Route::MyPlaylist).or_else(|| x.code.clone().map(Route::SharedList))));
        }
        if f == SideFilter::Books {
            v.extend(self.books.shelves.books.iter().map(|b| Route::Book(b.id.clone())));
            if self.books.shelves.state == tapedeck_core::BookState::Expired {
                v.push(Route::Settings);
            }
        }
        if f == SideFilter::Podcasts {
            v.extend(self.books.shelves.podcasts.iter().map(|s| Route::Podcast(s.id.clone())));
        }
        if matches!(f, SideFilter::All | SideFilter::Albums) {
            v.extend(self.side_albums.iter().filter_map(|t| t.album_id.clone()).map(Route::Album));
        }
        if matches!(f, SideFilter::All | SideFilter::Artists) {
            v.extend(self.side_artists.iter().filter_map(|t| t.artist_id.clone()).map(Route::Artist));
        }
        v
    }

    fn side_list(&self, rail: bool) -> El<'_> {
        let mut rows: Vec<El<'_>> = self.side_routes().into_iter().filter_map(|r| self.side_row(rail, r)).collect();
        // With no chip chosen, what they are in the middle of comes after Liked Songs and Downloads.
        if self.side_filter == SideFilter::All {
            let at = rows.len().min(2);
            rows.splice(at..at, self.books.shelves.going().into_iter().map(|b| self.side_book(rail, b)));
        }
        let list = column(rows);
        scrollable(container(list).padding(Padding { left: th::S8, right: th::S8, bottom: self.list_bottom() - th::S16, ..Padding::ZERO }))
            .on_scroll(Message::SideScrolled)
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden()))
            .height(Length::Fill)
            .into()
    }

    fn side_row(&self, rail: bool, r: Route) -> Option<El<'_>> {
        let count = |l: &Load<Vec<Track>>| l.ready().filter(|l| !l.is_empty()).map(|l| profile::plural(l.len(), "song"));
        let d = th::SIDE_COVER;
        Some(match &r {
            Route::Likes => {
                let sub = count(&self.likes).map_or("Playlist".to_owned(), |n| format!("Playlist \u{b7} {n}"));
                self.side_item(rail, tile_art(icon::HEART, th::liked_tile(), d), "Liked Songs", sub, r)
            }
            Route::Library => {
                let sub = count(&self.library).map_or("On your server".to_owned(), |n| format!("On your server \u{b7} {n}"));
                self.side_item(rail, tile_art(icon::DOWNLOAD, th::downloads_tile(), d), "Downloads", sub, r)
            }
            Route::SharedList(code) => {
                let x = self.social.with_me.iter().find(|x| x.code.as_ref() == Some(code))?;
                let (art, sub) = self.with_me_row(x, d);
                self.side_item(rail, art, &x.name, sub, r)
            }
            Route::MyPlaylist(id) if self.social.with_me.iter().any(|x| x.id.as_ref() == Some(id)) => {
                let x = self.social.with_me.iter().find(|x| x.id.as_ref() == Some(id))?;
                let (art, sub) = self.with_me_row(x, d);
                self.side_item(rail, art, &x.name, sub, r)
            }
            Route::MyPlaylist(id) => {
                let p = self.my_playlists.ready()?.iter().find(|p| p.id == *id)?;
                let sub = match p.state.as_str() {
                    "importing" => "Playlist \u{b7} importing\u{2026}".to_owned(),
                    "failed" => "Playlist \u{b7} import stopped".to_owned(),
                    _ => format!("Playlist \u{b7} {}", profile::plural(p.count as usize, "song")),
                };
                self.side_item(rail, self.playlist_art(id, d), p.name.as_str(), sub, r)
            }
            Route::Album(id) => {
                let t = self.side_albums.iter().find(|t| t.album_id.as_ref() == Some(id))?;
                self.side_item(rail, self.cover_of(t, PX_SHELF, d, th::R_COVER_SM), &t.title, format!("Album \u{b7} {}", t.artist_line()), r)
            }
            Route::Book(id) => self.side_book(rail, self.books.shelves.books.iter().find(|b| b.id == *id)?),
            Route::Podcast(id) => {
                let s = self.books.shelves.podcasts.iter().find(|s| s.id == *id)?;
                let sub = s.author.as_ref().map_or("Podcast".to_owned(), |a| format!("Podcast \u{b7} {a}"));
                self.side_item(rail, self.side_cover(s.cover.as_ref()), &s.title, sub, r)
            }
            // Signed out of Audiobookshelf: the way back is in Settings.
            Route::Settings => self.side_item(rail, tile_art(icon::LIBRARY, th::books_tile(), d), "Audiobookshelf", "Sign in again in Settings".to_owned(), r),
            Route::Artist(id) => {
                let t = self.side_artists.iter().find(|t| t.artist_id.as_ref() == Some(id))?;
                self.side_item(rail, self.cover_of(t, PX_SHELF, d, d / 2.0), &t.title, "Artist".to_owned(), r)
            }
            _ => return None,
        })
    }

    /// A book, or an episode they are in the middle of: how much is left of it, else who wrote it.
    fn side_book<'a>(&'a self, rail: bool, b: &'a tapedeck_core::Book) -> El<'a> {
        let kind = if b.show.is_some() { "Episode" } else { "Audiobook" };
        let more = b.author.clone().filter(|_| !b.started()).unwrap_or_else(|| b.facts());
        self.side_item(rail, self.side_cover(b.cover.as_ref()), &b.title, format!("{kind} \u{b7} {more}"), crate::books::page_of(b))
    }

    fn side_cover(&self, cover: Option<&String>) -> El<'_> {
        w::cover(cover.map(|c| self.covers.get(&(c.clone(), PX_SHELF))), th::SIDE_COVER, th::R_COVER_SM, 1.0)
    }

    /// Your Library as a page of its own, for the phone layout (no sidebar there).
    pub(crate) fn collection_view(&self) -> El<'_> {
        let head = row![
            w::t("Your Library", th::PAGE_TITLE_390, th::TEXT),
            Space::new().width(Length::Fill),
            w::icon_button(icon::LINK, th::ICON_390, th::TEXT_2, (!self.playlists_forbidden() && self.may().import).then_some(Message::ImportPrompt)),
            w::icon_button(icon::PLUS, th::ICON_390, th::TEXT_2, (!self.playlists_forbidden()).then_some(Message::NewPlaylist(None))),
        ]
        .align_y(iced::Center);
        let mut page = column![container(head).padding([th::S12, th::S16])];
        // Books and shows nobody has begun are only under their chips.
        if self.side_filters().iter().any(|f| matches!(f, SideFilter::Books | SideFilter::Podcasts)) {
            page = page.push(self.side_chips(self.window.width));
        }
        page.push(self.side_list(false)).into()
    }

    fn side_item<'a>(&'a self, rail: bool, art: El<'a>, name: &'a str, sub: String, route: Route) -> El<'a> {
        let on = self.route == route;
        let body: El<'a> = if rail {
            container(art).center(th::RAIL_W - 2.0 * th::S8).height(th::SIDE_ITEM).into()
        } else {
            let text = column![w::one(name, th::TITLE, if on { th::ACCENT } else { th::TEXT }), w::one(sub, th::SECONDARY, th::TEXT_2)].width(Length::Fill);
            container(row![art, text].spacing(th::S12).align_y(iced::Center)).center_y(th::SIDE_ITEM).padding([0.0, th::S8]).into()
        };
        let rest = if on { th::FILL_1 } else { Color::TRANSPARENT };
        let press = fx::press(body, Some(Message::Go(route))).fills(rest, th::FILL_1, th::CARD_HELD, th::R_ROW).dip(1.0).width(Length::Fill);
        press.into()
    }

    /// A playlist's own cover: four of its songs, one, or a note.
    pub(crate) fn playlist_art(&self, id: &str, size: f32) -> El<'_> {
        let covers = self.playlist_covers(id);
        if covers.is_empty() { tile_art(icon::MUSIC_NOTES, th::FILL_1.into(), size) } else { self.mosaic(covers, size) }
    }

    // ------------------------------------------------------------ right panel

    fn right_panel(&self, which: RightPanel) -> El<'_> {
        let title = match which {
            RightPanel::Queue => "Queue".to_owned(),
            RightPanel::NowPlaying => self.playing_from.clone().unwrap_or_else(|| "Now playing".to_owned()),
            RightPanel::Friends => "Friends".to_owned(),
        };
        let head = row![
            w::one(title, th::PANEL_TITLE, th::TEXT),
            quiet_icon(icon::CLOSE, th::ICON_SM, false, Some(Message::ToggleColumn)),
        ]
        .align_y(iced::Center)
        .padding(Padding { top: th::S12, right: th::S12, bottom: th::S8, left: th::S16 });
        let body = match which {
            RightPanel::Queue => self.right_queue(),
            RightPanel::NowPlaying => self.right_now(),
            RightPanel::Friends => self.right_friends(),
        };
        column![
            head,
            scrollable(body).direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden())).height(Length::Fill)
        ]
        .into()
    }

    fn right_queue(&self) -> El<'_> {
        let label = |s: String| container(w::one(s, th::TILE, th::TEXT)).padding([th::S8, th::S8]);
        let mut col = column![label("Now playing".to_owned())];
        let start = match self.queue.current_index() {
            Some(i) => {
                col = col.push(self.right_row(i, &self.queue.tracks()[i], true));
                i + 1
            }
            None => {
                col = col.push(container(w::t("Nothing playing", th::BODY_SM, th::TEXT_2)).padding([th::S8, th::S8]));
                0
            }
        };
        let chapters = self.playing_chapters(ON_PANEL);
        if !chapters.is_empty() {
            col = col.push(Space::new().height(th::S16)).push(label("Chapters".to_owned())).push(column(chapters));
        }
        // Nothing follows a book by itself: with nothing queued the list ends here.
        if self.book_on().is_some() && self.queue.tracks().len() <= start {
            return col.padding(Padding { left: th::S8, right: th::S8, bottom: th::S16, ..Padding::ZERO }).into();
        }
        let next = self.queue.tracks().iter().enumerate().skip(start).take(th::RIGHT_ROWS);
        let from = self.playing_from.as_deref().map_or("Next up".to_owned(), |f| format!("Next from: {f}"));
        // Edit opens the whole queue: reorder, clear, Autoplay. Always there, or an empty queue has no way in.
        let open = fx::press(w::t("Edit", th::LABEL, th::TEXT_2), Some(Message::Go(Route::Queue)));
        col = col.push(Space::new().height(th::S16)).push(row![label(from), open].align_y(iced::Center).padding(Padding { right: th::S8, ..Padding::ZERO }));
        if self.queue.tracks().len() > start {
            col = col.extend(next.map(|(k, t)| self.right_row(k, t, false)));
        } else {
            let line = if self.queue.autoplay() { "Autoplay picks what comes next." } else { "Nothing queued." };
            col = col.push(container(w::t(line, th::BODY_SM, th::TEXT_2)).padding([th::S8, th::S8]));
        }
        col.padding(Padding { left: th::S8, right: th::S8, bottom: th::S16, ..Padding::ZERO }).into()
    }

    fn right_row<'a>(&'a self, k: usize, t: &'a Track, now: bool) -> El<'a> {
        let h = Hover::Column(k);
        let end: El<'a> = if !now && self.hover == Some(h) {
            quiet_icon(icon::CLOSE, th::ICON_SM, false, Some(Message::QueueRemove(k)))
        } else {
            Space::new().width(th::ICON_BUTTON).into()
        };
        // In a jam each song says who put it there.
        let sub = match self.added_by(k) {
            Some(who) => format!("{} \u{b7} {who}", t.artist_line()),
            None => t.artist_line(),
        };
        let body = row![
            self.cover_of(t, PX_SMALL, th::SIDE_COVER, th::R_COVER_SM),
            column![w::one(&t.title, th::TITLE, if now { th::ACCENT } else { th::TEXT }), w::one(sub, th::SECONDARY, th::TEXT_2)].width(Length::Fill),
            end,
        ]
        .spacing(th::S12)
        .align_y(iced::Center);
        let press = fx::press(container(body).center_y(th::SIDE_ITEM).padding([0.0, th::S8]), Some(if now { Message::TogglePlay } else { Message::QueueJump(k) }))
            .fills(Color::TRANSPARENT, th::FILL_1, th::CARD_HELD, th::R_ROW)
            .dip(1.0)
            .width(Length::Fill);
        mouse_area(press).on_enter(Message::Hover(h)).on_exit(Message::Unhover(h)).into()
    }

    fn right_now(&self) -> El<'_> {
        let Some(t) = self.queue.current() else {
            return container(w::t(super::idle_hint(w::IS_MACOS), th::BODY, th::TEXT_2)).padding(th::S16).into();
        };
        let fade = self.track_fade();
        let d = th::RIGHT_W - 2.0 * th::S16;
        let meta = row![
            column![w::one(t.title.as_str(), th::TOP_LINE, th::fade(th::TEXT, fade)), self.sub_links(t, th::BODY, fade, false, 2)].width(Length::Fill),
            self.song_buttons(t, NowPlace::Column, th::ICON),
        ]
        .align_y(iced::Center);
        let mut col = column![self.cover_faded(t, PX_LARGE, d, th::R_CARD, fade), Space::new().height(th::S16), meta, Space::new().height(th::S20)];
        if let Some(line) = self.lyric_preview() {
            let card = column![w::t("Lyrics", th::TILE, th::TEXT), Space::new().height(th::S8), w::t(line, th::LYRIC_390, th::TEXT)];
            let (a, _) = self.tint.to;
            col = col
                .push(
                    fx::press(container(card).padding(th::S16).width(Length::Fill), Some(Message::Go(Route::NowPlaying)))
                        .look(move |h, _| Look { bg: Some(th::lift(a, 1.6 + 0.2 * h)), border: th::radius(th::R_CARD), ..Look::default() })
                        .width(Length::Fill),
                )
                .push(Space::new().height(th::S16));
        }
        let chapters = self.playing_chapters(ON_PANEL);
        if !chapters.is_empty() {
            // The rows' own padding hangs over the panel's inset, so they line up with the title.
            let rows = container(column(chapters)).padding(Padding { right: -th::S8, left: -th::S8, ..Padding::ZERO });
            col = col.push(w::t("Chapters", th::TILE, th::TEXT)).push(Space::new().height(th::S8)).push(rows).push(Space::new().height(th::S16));
        }
        if let Some((k, n)) = self.queue.current_index().and_then(|i| self.queue.tracks().get(i + 1).map(|n| (i + 1, n))) {
            let head = row![
                w::t("Next in queue", th::TILE, th::TEXT),
                Space::new().width(Length::Fill),
                fx::press(w::t("Open queue", th::LABEL, th::TEXT_2), Some(Message::ShowRight(RightPanel::Queue))),
            ]
            .align_y(iced::Center);
            let card = column![container(head).padding([th::S4, th::S8]), self.right_row(k, n, false)];
            col = col.push(container(card).padding(th::S8).width(Length::Fill).style(w::surface(th::FIELD, None, th::R_CARD)));
        }
        col.padding(Padding { left: th::S16, right: th::S16, bottom: th::S16, top: th::S4 }).into()
    }

    // ------------------------------------------------------------ player

    fn player_bar(&self) -> El<'_> {
        let cur = self.queue.current();
        let fade = self.track_fade();
        let left: El<'_> = match cur {
            Some(t) => {
                let art = fx::press(self.cover_faded(t, PX_SMALL, th::PLAYER_COVER, th::R_COVER_SM, fade), Some(Message::ShowRight(RightPanel::NowPlaying)));
                let text = column![w::one(t.title.as_str(), th::TILE, th::fade(th::TEXT, fade)).shrink(), self.sub_links(t, th::SECONDARY_SM, fade, false, 3)].spacing(th::S2);
                row![art, container(text).max_width(self.player_text_w()), self.song_buttons(t, NowPlace::Capsule, th::ICON)].spacing(th::S12).align_y(iced::Center).into()
            }
            None => Space::new().into(),
        };
        let dur = self.duration();
        let has = cur.is_some();
        let step = |g: char, on: Message| -> El<'_> {
            let ink = th::fade(th::TEXT_2, if has { 1.0 } else { th::DISABLED });
            fx::press(container(w::ico_fill(g, th::ICON_390, ink)).center(th::ICON_BUTTON), has.then_some(on))
                .look(|h, _| Look { bg: Some(th::fade(th::FILL_1, h)), border: th::radius(th::R_PILL), ..Look::default() })
                .into()
        };
        let (rep, _) = super::repeat_look(self.queue.repeat());
        let play = fx::play_pause(self.audio.is_playing(), th::PLAYER_PLAY, th::ICON, false, Message::TogglePlay);
        let book = self.book_on().is_some();
        let transport = if book {
            row![
                self.speed_button(th::TILE, th::ICON_BUTTON),
                self.jump_button(true, th::ICON_390, th::ICON_BUTTON, th::TEXT_2),
                play,
                self.jump_button(false, th::ICON_390, th::ICON_BUTTON, th::TEXT_2),
                // Repeat is for songs; its place keeps Play in the middle.
                Space::new().width(self.speed_width(th::TILE, th::ICON_BUTTON)),
            ]
        } else {
            row![
                quiet_icon(icon::SHUFFLE, th::ICON, self.queue.shuffled(), has.then_some(Message::ShuffleQueue)),
                step(icon::SKIP_BACK, Message::Prev),
                play,
                step(icon::SKIP_FORWARD, Message::Next),
                quiet_icon(rep, th::ICON, self.queue.repeat() != tapedeck_core::Repeat::Off, Some(Message::CycleRepeat)),
            ]
        }
        .spacing(th::S8)
        .align_y(iced::Center);
        let time = |s: String| container(w::t(s, th::SECONDARY_SM, th::TEXT_2)).width(if book { th::TIME_COL_BOOK } else { th::TIME_COL });
        let seek = row![
            time(if has { self.play_time(self.shown_position()) } else { "-:--".to_owned() }).align_x(iced::alignment::Horizontal::Right),
            w::seek(self.shown_position(), dur),
            time(if has { self.play_time(dur) } else { "-:--".to_owned() }),
        ]
        .spacing(th::S8)
        .align_y(iced::Center);
        let centre = column![transport, seek].align_x(iced::Center).max_width(th::PLAYER_SEEK_MAX);

        let right_on = self.right_shown();
        let lyrics: El<'_> = if book { Space::new().into() } else { quiet_icon(icon::MIC, th::ICON, false, Some(Message::Go(Route::NowPlaying))) };
        let mut right = row![
            self.tour_at(Stop::Lyrics, Side::Above, lyrics),
            quiet_icon(icon::QUEUE, th::ICON, right_on == Some(RightPanel::Queue) || self.route == Route::Queue, Some(Message::ShowRight(RightPanel::Queue))),
            self.sleep_button(th::ICON, th::ICON_BUTTON),
            self.volume_button(th::ICON),
        ]
        .align_y(iced::Center);
        if self.window.width >= th::PLAYER_VOLUME_FROM {
            right = right.push(w::volume(self.volume).width(th::PLAYER_VOLUME)).push(Space::new().width(th::S4));
        }
        right = right.push(quiet_icon(icon::EXPAND, th::ICON, false, Some(Message::Go(Route::NowPlaying))));

        let side = self.window.width * th::PLAYER_SIDE;
        let bar = row![
            container(left).width(side).clip(true),
            container(centre).center_x(Length::Fill),
            container(right).width(side).align_x(iced::alignment::Horizontal::Right),
        ]
        .align_y(iced::Center)
        .height(th::PLAYER_H)
        .padding([0.0, th::S16]);
        container(bar).width(Length::Fill).style(|_| container::Style { background: Some(Background::Color(th::BASE)), ..Default::default() }).into()
    }

    /// Room for the playing song's title in the player: the left side less its cover, buttons and gaps.
    fn player_text_w(&self) -> f32 {
        (self.window.width * th::PLAYER_SIDE - th::S16 - th::PLAYER_COVER - 2.0 * th::ICON_BUTTON - th::S2 - 2.0 * th::S12).max(th::S24)
    }

    /// Width of the search field: as wide as the space between the two sides allows, up to its full width.
    fn bar_field_w(&self) -> f32 {
        let side = th::S8 + th::LIGHTS_W + 2.0 * th::ICON_BUTTON + th::S16;
        (self.window.width - 2.0 * side - th::BAR_FIELD_H - th::S8).clamp(th::BAR_FIELD_MIN, th::BAR_FIELD_W)
    }
}

/// A glyph on a coloured square (Liked Songs, Downloads, a playlist with no songs).
pub(crate) fn tile_art<'a>(g: char, bg: Background, size: f32) -> El<'a> {
    let r = if size > th::SIDE_COVER * 2.0 { th::R_SHELF_COVER } else { th::R_COVER_SM };
    container(w::ico_fill(g, (size * th::TILE_GLYPH).round(), th::TEXT))
        .center(size)
        .style(move |_| container::Style { background: Some(bg), border: th::radius(r), ..Default::default() })
        .into()
}
