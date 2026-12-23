//! Pages of songs: album, playlist (YouTube Music's and your own), a mix, Liked Songs, Downloads and artist. All
//! are Spotify's page: a band in the cover's colour with the cover and a huge title, a row of round controls,
//! then the songs. Once the band has scrolled away its play button and title stay in a bar at the top.

use super::El;
use super::parts::{Act, Cols, list_header, section_head};
use super::shell::tile_art;
use crate::app::{App, Load, Menu, Message, Route};
use crate::covers::{PX_LARGE, Slot};
use crate::fx;
use crate::theme::{self as th, icon, motion};
use crate::widgets as w;
use iced::widget::text::Wrapping;
use iced::widget::{Id, Space, button, column, container, image, opaque, row, scrollable, stack};
use iced::{Color, Length};
use tapedeck_core::{DownloadItem, Kind, Track};

/// Album rows: number, title and artists, time (the band shows the cover).
const ALBUM_COLS: Cols =
    Cols { num: true, cover: false, album: false, dur: true, h: th::ROW, acts: &[Act::Download, Act::AddTo, Act::Heart, Act::More] };
/// Every other list: number, cover, title and artists, album, time.
pub(crate) const SONG_COLS: Cols =
    Cols { num: true, cover: true, album: true, dur: true, h: th::ROW, acts: &[Act::Download, Act::AddTo, Act::Heart, Act::More] };
/// Artist top songs: no time (the route sends none).
const ARTIST_COLS: Cols =
    Cols { num: true, cover: true, album: true, dur: false, h: th::ROW, acts: &[Act::Download, Act::AddTo, Act::Heart, Act::More] };

/// "20 songs, 1 hr 4 min" from the rows' durations.
pub(crate) fn songs_and_time(tracks: &[Track]) -> String {
    let n = tracks.len();
    let secs: u64 = tracks.iter().filter_map(|t| t.duration).map(u64::from).sum();
    let songs = format!("{n} song{}", if n == 1 { "" } else { "s" });
    if secs == 0 { songs } else { format!("{songs}, {}", w::fmt_total(secs)) }
}

/// Everything a page of songs shows above its rows.
pub(crate) struct Band<'a> {
    pub art: El<'a>,
    /// "Playlist", "Album", …
    pub kind: &'a str,
    /// The page's name, or what stands in its place (the name field while renaming).
    pub title: &'a str,
    pub field: Option<El<'a>>,
    pub meta: El<'a>,
    pub hue: Color,
    /// Round controls after the play button.
    pub controls: Vec<El<'a>>,
    /// Rows of notes under the controls, and their total height.
    pub notes: Vec<El<'a>>,
    pub notes_h: f32,
    pub can_play: bool,
}

/// A 40 pt round control with no box (download, more, …).
pub(crate) fn control<'a>(g: char, on: Option<Message>) -> El<'a> {
    let ink = th::fade(th::TEXT_2, if on.is_some() { 1.0 } else { th::DISABLED });
    fx::press(container(w::ico(g, th::ICON_NP_390, ink)).center(th::TOUCH), on)
        .fills(Color::TRANSPARENT, th::FILL_1, th::FILL_1, th::TOUCH / 2.0)
        .grow(0.04)
        .into()
}

impl App {
    /// The colour of a page whose cover is `cover`: worked out from its pixels once, grey until it has loaded.
    pub(crate) fn hue(&self, cover: Option<&String>) -> Color {
        let Some(c) = cover else { return th::GREY_HUE };
        if let Some(h) = self.hues.borrow().get(c) {
            return h.unwrap_or(th::GREY_HUE);
        }
        for px in [PX_LARGE, crate::covers::PX_SHELF, crate::covers::PX_SMALL] {
            if let Slot::Ready(iced::widget::image::Handle::Rgba { width, height, pixels, .. }) = self.covers.get(&(c.clone(), px)) {
                let h = crate::tint::hue(&pixels, width, height);
                self.hues.borrow_mut().insert(c.clone(), h);
                return h.unwrap_or(th::GREY_HUE);
            }
        }
        th::GREY_HUE
    }

    /// The largest title size that keeps `title` on one line in `room`; a very long one wraps at the smallest.
    pub(crate) fn title_type(&self, title: &str, room: f32) -> th::Type {
        self.title_lines(title, room, usize::MAX).0
    }

    /// The same, with the title as it is shown: cut with "…" when `most` lines are not enough. Also how many lines it takes.
    fn title_lines(&self, title: &str, room: f32, most: usize) -> (th::Type, String, usize) {
        let key = (title.to_owned(), room as u32, most);
        if let Some((i, shown, n)) = self.title_fit.borrow().get(&key) {
            return (th::TITLES[*i], shown.clone(), *n);
        }
        let one = th::TITLES.iter().position(|t| w::text_width(title, *t) <= room);
        let i = one.unwrap_or(th::TITLES_FIT - 1);
        let (shown, n) = if one.is_some() { (title.to_owned(), 1) } else { w::cut_lines(title, th::TITLES[i], room, most) };
        let mut fit = self.title_fit.borrow_mut();
        if fit.len() > 200 {
            fit.clear();
        }
        fit.insert(key, (i, shown.clone(), n));
        (th::TITLES[i], shown, n)
    }

    /// Hero art from a page's own cover.
    pub(crate) fn hero_art(&self, cover: Option<&String>, size: f32, r: f32) -> El<'_> {
        let slot = cover.map(|c| self.covers.get(&(c.clone(), PX_LARGE)));
        w::shadow_one(w::cover(slot, size, r, 1.0), r, th::SHADOW_HERO)
    }

    /// What a detail page shows while it loads or after it failed (`None` once it has data).
    pub(crate) fn detail_state<'a, T>(&'a self, l: &'a Load<T>, retry: Message) -> Option<El<'a>> {
        match l {
            Load::Ready(_) => None,
            Load::Failed(e) => Some(self.failure(e, retry)),
            _ => {
                let a = self.pulse();
                let text = column![
                    w::skel(th::SKEL_LINE_2, th::SKEL_LINE_1_H, th::R_COVER_SM, a),
                    Space::new().height(th::S16),
                    w::skel(th::SKEL_LINE_1 * 1.6, th::S28 * 2.0, th::R_COVER_SM, a),
                    Space::new().height(th::S16),
                    w::skel(th::SKEL_LINE_1, th::SKEL_LINE_1_H, th::R_COVER_SM, a),
                ];
                let band = container(row![w::skel(th::BAND_COVER, th::BAND_COVER, th::R_SHELF_COVER, a), text].spacing(th::S24).align_y(iced::Alignment::End))
                    .align_bottom(th::BAND_H)
                    .width(Length::Fill)
                    .padding(th::S24)
                    .style(|_| container::Style { background: Some(th::down(th::fade(th::GREY_HUE, 0.5), th::PANEL)), ..Default::default() });
                let rows = container(self.skeleton_rows(th::SKEL_ROWS)).padding([0.0, th::S16]);
                Some(column![band, Space::new().height(th::S24), rows].into())
            }
        }
    }

    /// The band, the controls and the notes, exactly `BAND_H + BAND_CONTROLS + notes_h` high.
    pub(super) fn band<'a>(&'a self, b: Band<'a>) -> El<'a> {
        let room = self.panel_width() - 3.0 * th::S24 - th::BAND_COVER;
        // As many lines as leave the line under them its place.
        let most = (th::BAND_H - 2.0 * th::S24 - th::LABEL.line - th::S4 - th::S12 - th::BODY.line) / th::TITLES[th::TITLES_FIT - 1].line;
        let title: El<'a> = b.field.unwrap_or_else(|| {
            let (ty, title, _) = self.title_lines(b.title, room, most as usize);
            w::t(title, ty, th::TEXT).into()
        });
        let text = column![w::t(b.kind, th::LABEL, th::TEXT), Space::new().height(th::S4), title, Space::new().height(th::S12), b.meta].width(Length::Fill);
        let top = container(row![b.art, text].spacing(th::S24).align_y(iced::Alignment::End))
            .align_bottom(th::BAND_H)
            .width(Length::Fill)
            .padding(th::S24)
            .clip(true)
            .style(move |_| container::Style { background: Some(th::down(b.hue, th::mix(b.hue, th::PANEL, 0.6))), ..Default::default() });
        column![top, self.band_controls(b.hue, b.can_play, b.controls, b.notes, b.notes_h)].into()
    }

    /// The row of round controls under a band, and the notes under those.
    fn band_controls<'a>(&'a self, hue: Color, can_play: bool, more: Vec<El<'a>>, notes: Vec<El<'a>>, notes_h: f32) -> El<'a> {
        let mut controls = row![fx::play_pause(self.page_plays() && self.audio.is_playing(), th::BAND_PLAY, th::ICON_NP_390, true, Message::PagePlay)]
            .spacing(th::S12)
            .align_y(iced::Center);
        if !can_play {
            controls = row![].spacing(th::S12).align_y(iced::Center);
        }
        let controls = container(controls.extend(more)).center_y(th::BAND_CONTROLS).padding([0.0, th::S24]);
        container(column![controls, container(column(notes)).padding([0.0, th::S24]).height(notes_h)])
            .width(Length::Fill)
            .style(move |_| container::Style { background: Some(th::down(th::mix(hue, th::PANEL, 0.66), th::PANEL)), ..Default::default() })
            .into()
    }

    /// The band in the phone layout: the title under the cover, not squeezed beside it. Also how high it is, without its
    /// controls: a long title takes up to three lines. `meta_h`: how high its line about the thing is, which may be two.
    pub(super) fn band_390<'a>(&'a self, b: Band<'a>, meta_h: f32) -> (El<'a>, f32) {
        let room = self.panel_width() - 2.0 * th::S24;
        let (ty, title, n) = self.title_lines(b.title, room, 3);
        // Lines break between words, so they are never quite full.
        let lines = if w::text_width(b.title, ty) <= room { 1.0 } else { (w::text_width(b.title, ty) * 1.15 / room).ceil().clamp(2.0, 3.0).max(n as f32) };
        // One that just fits stays on its line whatever the renderer rounds to.
        let wrap = if lines > 1.0 { Wrapping::Word } else { Wrapping::None };
        let title = container(w::t(title, ty, th::TEXT).wrapping(wrap)).height(lines * ty.line).clip(true);
        let h = th::S20 + th::BAND_COVER + th::S16 + th::LABEL.line + th::S4 + lines * ty.line + th::S8 + meta_h + th::S12;
        let body = column![b.art, Space::new().height(th::S16), w::t(b.kind, th::LABEL, th::TEXT), Space::new().height(th::S4), title, Space::new().height(th::S8), b.meta];
        let top = container(body)
            .height(h)
            .width(Length::Fill)
            .padding(iced::Padding { top: th::S20, right: th::S24, bottom: 0.0, left: th::S24 })
            .clip(true)
            .style(move |_| container::Style { background: Some(th::down(b.hue, th::mix(b.hue, th::PANEL, 0.6))), ..Default::default() });
        (column![top, self.band_controls(b.hue, b.can_play, b.controls, b.notes, b.notes_h)].into(), h)
    }

    /// A whole page of songs: the band, then `rows`, with the bar that stays when the band is gone.
    pub(crate) fn songs_page<'a>(&'a self, b: Band<'a>, rows: &'a [Track], cols: Cols, artists: bool) -> El<'a> {
        let (hue, title, can_play) = (b.hue, b.title, b.can_play);
        let head_h = th::BAND_H + th::BAND_CONTROLS + b.notes_h + th::LIST_HEAD;
        let head = column![self.band(b), container(list_header(cols, None)).padding([0.0, th::S16])];
        let list = self.vlist(head.into(), head_h, rows.len(), cols.h, |i| {
            container(self.track_row_faded(i, &rows[i], cols, artists, None, self.row_alpha(&rows[i]))).padding([0.0, th::S16]).into()
        });
        self.sticky(list, hue, title, can_play, th::BAND_H)
    }

    /// An unliked row on Liked Songs fades out over 120 ms before it leaves.
    fn row_alpha(&self, t: &Track) -> f32 {
        match t.video_id.as_ref().and_then(|v| self.unliked.get(v)) {
            Some(s) => 1.0 - motion::progress(*s, self.now.max(std::time::Instant::now()).max(*s), motion::ROW_OUT),
            None => 1.0,
        }
    }

    /// `list` with the bar that slides in once `after` px have scrolled away: the play button and the name.
    pub(super) fn sticky<'a>(&'a self, list: El<'a>, hue: Color, title: &'a str, can_play: bool, after: f32) -> El<'a> {
        let y = self.list_view.0;
        // Always a stack of two: a page that changed shape here would lose its scroll position and jump to the top.
        if y <= after - th::STICKY_H {
            return stack![list, Space::new()].into();
        }
        let a = ((y - after + th::STICKY_H) / th::STICKY_H).clamp(0.0, 1.0);
        let mut bar = row![].spacing(th::S12).align_y(iced::Center);
        // The button joins when the page's own one has gone under the bar.
        if can_play && y > after {
            bar = bar.push(fx::play_pause(self.page_plays() && self.audio.is_playing(), th::STICKY_PLAY, th::ICON_390, true, Message::PagePlay));
        }
        let bar = bar.push(w::one(title, th::SECTION, th::fade(th::TEXT, a)));
        let bg = th::fade(th::mix(hue, th::PANEL, 0.5), a);
        let bar = container(bar)
            .center_y(th::STICKY_H)
            .width(Length::Fill)
            .padding([0.0, th::S24])
            .style(move |_| container::Style { background: Some(bg.into()), ..Default::default() });
        // Solid to the pointer: a press on the bar is not a press on the song under it.
        stack![list, opaque(bar)].into()
    }

    /// The ⋯ of a page's controls.
    pub(crate) fn page_menu<'a>(&'a self, rows: impl FnOnce() -> Vec<El<'a>>) -> El<'a> {
        let open = self.menu == Some(Menu::Page);
        let toggle = Message::OpenMenu(if open { None } else { Some(Menu::Page) });
        w::popup(control(icon::MORE, Some(toggle)), open.then(|| w::menu_box(rows())), Message::OpenMenu(None)).left().into()
    }

    pub(crate) fn album_view(&self) -> El<'_> {
        let Route::Album(id) = &self.route else { return Space::new().into() };
        if let Some(s) = self.detail_state(&self.album, Message::Go(Route::Album(id.clone()))) {
            return s;
        }
        let Some(a) = self.album.ready() else { return Space::new().into() };
        let artist = a.tracks.iter().find_map(|t| t.artist_id.clone());
        let by = button(w::t(a.artists.join(", "), th::TILE, th::TEXT))
            .padding(0)
            .style(|_, _| button::Style::default())
            .on_press_maybe(artist.clone().map(|id| Message::Go(Route::Artist(id))));
        let year = a.year.as_deref().filter(|y| !y.is_empty()).map(|y| format!(" \u{b7} {y}")).unwrap_or_default();
        let meta = row![by, w::t(format!("{year} \u{b7} {}", songs_and_time(&a.tracks)), th::BODY, th::TEXT_2)].align_y(iced::Center);
        let has = !a.tracks.is_empty();
        let download = Message::Download(DownloadItem::AlbumId(a.album_id.clone()), a.title.clone());
        let get = download.clone();
        let may = self.may().download;
        let more = move || {
            let mut rows = vec![w::menu_row(icon::SKIP_FORWARD, "Play next", th::TEXT, Message::PlayNextAll(a.tracks.clone()))];
            if may {
                rows.push(w::menu_row(icon::DOWNLOAD, "Download album", th::TEXT, get));
            }
            if let Some(id) = artist {
                rows.push(w::menu_row(icon::USER, "Go to artist", th::TEXT, Message::Go(Route::Artist(id))));
            }
            rows
        };
        let band = Band {
            art: self.hero_art(a.cover.as_ref(), th::BAND_COVER, th::R_SHELF_COVER),
            kind: "Album",
            title: &a.title,
            field: None,
            meta: meta.into(),
            hue: self.hue(a.cover.as_ref()),
            controls: may.then(|| control(icon::DOWNLOAD, Some(download))).into_iter().chain([self.page_menu(more)]).collect(),
            notes: Vec::new(),
            notes_h: 0.0,
            can_play: has,
        };
        self.songs_page(band, &a.tracks, ALBUM_COLS, true)
    }

    pub(crate) fn playlist_view(&self) -> El<'_> {
        let Route::Playlist(id) = &self.route else { return Space::new().into() };
        if let Some(s) = self.detail_state(&self.playlist, Message::Go(Route::Playlist(id.clone()))) {
            return s;
        }
        let Some(p) = self.playlist.ready() else { return Space::new().into() };
        let download = Message::Download(DownloadItem::PlaylistId(p.playlist_id.clone()), p.title.clone());
        let get = download.clone();
        let may = self.may().download;
        let more = move || {
            let mut rows = vec![w::menu_row(icon::SKIP_FORWARD, "Play next", th::TEXT, Message::PlayNextAll(p.tracks.clone()))];
            if may {
                rows.push(w::menu_row(icon::DOWNLOAD, "Download playlist", th::TEXT, get));
            }
            rows
        };
        let band = Band {
            art: self.hero_art(p.cover.as_ref(), th::BAND_COVER, th::R_SHELF_COVER),
            kind: "Playlist",
            title: &p.title,
            field: None,
            meta: w::t(songs_and_time(&p.tracks), th::BODY, th::TEXT_2).into(),
            hue: self.hue(p.cover.as_ref()),
            controls: may.then(|| control(icon::DOWNLOAD, Some(download))).into_iter().chain([self.page_menu(more)]).collect(),
            notes: Vec::new(),
            notes_h: 0.0,
            can_play: !p.tracks.is_empty(),
        };
        self.songs_page(band, &p.tracks, SONG_COLS, true)
    }

    /// A mix, or any other shelf of Home, as a page.
    pub(crate) fn shelf_view(&self) -> El<'_> {
        let Route::Shelf(id) = &self.route else { return Space::new().into() };
        let Some(s) = self.shelf_of(id) else {
            return self.detail_state(&self.feed, Message::RefreshFeed).unwrap_or_else(|| {
                super::parts::empty(icon::MUSIC_NOTES, "This mix has changed", "Home picked new songs since you opened it.", None)
            });
        };
        let cover = s.items.first().and_then(|t| t.cover.as_ref());
        let line = s.subtitle.clone().unwrap_or_default();
        let songs = songs_and_time(&s.items);
        let meta = if line.is_empty() { songs } else { format!("{line} \u{b7} {songs}") };
        let art = w::shadow_one(self.mix_art(s, th::BAND_COVER, PX_LARGE), th::R_SHELF_COVER, th::SHADOW_HERO);
        let band = Band {
            art,
            kind: if crate::app::is_mix(&s.id) { "Made for you" } else { "From Home" },
            title: &s.title,
            field: None,
            meta: w::one(meta, th::BODY, th::TEXT_2).into(),
            hue: self.hue(cover),
            controls: vec![control(icon::QUEUE, Some(Message::PlayNextAll(s.items.clone())))],
            notes: Vec::new(),
            notes_h: 0.0,
            can_play: !s.items.is_empty(),
        };
        self.songs_page(band, &s.items, SONG_COLS, true)
    }

    pub(crate) fn likes_view(&self) -> El<'_> {
        let rows: &[Track] = match &self.likes {
            Load::Ready(v) => v,
            Load::Failed(e) => return self.failure(e, Message::Go(Route::Likes)),
            _ => return self.detail_state(&self.likes, Message::Go(Route::Likes)).unwrap_or_else(|| Space::new().into()),
        };
        if rows.is_empty() {
            return super::parts::empty(icon::HEART, "Songs you like will appear here", super::library::empty_likes_hint(w::IS_MACOS), Some(super::parts::mix_button()));
        }
        let ids: Vec<DownloadItem> = rows.iter().filter_map(|t| t.video_id.clone()).map(DownloadItem::VideoId).collect();
        let band = Band {
            art: w::shadow_one(tile_art(icon::HEART, th::liked_tile(), th::BAND_COVER), th::R_SHELF_COVER, th::SHADOW_HERO),
            kind: "Playlist",
            title: "Liked Songs",
            field: None,
            meta: w::t(songs_and_time(rows), th::BODY, th::TEXT_2).into(),
            hue: th::LIKED_HUE,
            controls: if self.may().download { vec![control(icon::DOWNLOAD, (!ids.is_empty()).then(|| Message::DownloadMany(ids, "your likes".to_owned())))] } else { Vec::new() },
            notes: Vec::new(),
            notes_h: 0.0,
            can_play: true,
        };
        self.songs_page(band, rows, SONG_COLS, true)
    }

    pub(crate) fn artist_view(&self) -> El<'_> {
        let Route::Artist(id) = &self.route else { return Space::new().into() };
        if let Some(s) = self.detail_state(&self.artist, Message::Go(Route::Artist(id.clone()))) {
            return s;
        }
        let Some(a) = self.artist.ready() else { return Space::new().into() };
        let hue = self.hue(a.cover.as_ref());
        // The photo fills the band's width, darkened at the bottom for the name.
        let photo: El<'_> = match a.cover.as_ref().map(|c| self.covers.get(&(c.clone(), PX_LARGE))) {
            Some(Slot::Ready(h)) => image(h).width(Length::Fill).height(th::ARTIST_BAND_H).content_fit(iced::ContentFit::Cover).into(),
            _ => container(Space::new())
                .width(Length::Fill)
                .height(th::ARTIST_BAND_H)
                .style(move |_| container::Style { background: Some(th::down(hue, th::mix(hue, th::PANEL, 0.5))), ..Default::default() })
                .into(),
        };
        let shade = container(Space::new())
            .width(Length::Fill)
            .height(th::ARTIST_BAND_H)
            .style(|_| container::Style { background: Some(th::down(th::fade(th::BASE, 0.05), th::fade(th::BASE, 0.62))), ..Default::default() });
        let name = w::t(a.name.as_str(), self.title_type(&a.name, self.panel_width() - 2.0 * th::S24), th::TEXT);
        let band = stack![photo, shade, container(name).align_bottom(th::ARTIST_BAND_H).padding(th::S24)];
        let first_song = a.songs.iter().find_map(|t| t.video_id.clone());
        let mut controls = row![].spacing(th::S12).align_y(iced::Center);
        if !a.songs.is_empty() {
            controls = controls.push(fx::play_pause(self.page_plays() && self.audio.is_playing(), th::BAND_PLAY, th::ICON_NP_390, true, Message::PagePlay));
        }
        controls = controls.push(control(icon::RADIO, first_song.clone().map(Message::Radio)));
        let owner = self.owns_server();
        if first_song.is_some() || owner {
            controls = controls.push(self.page_menu(move || {
                let mut rows = Vec::new();
                if let Some(v) = first_song {
                    rows.push(w::menu_row(icon::RADIO, "Start radio", th::TEXT, Message::Radio(v)));
                }
                if owner {
                    let rule = Track { title: a.name.clone(), kind: Kind::Artist, artist_id: Some(a.artist_id.clone()), ..Default::default() };
                    rows.push(w::menu_row(icon::EYE_SLASH, "Hide from agents", th::TEXT, Message::Hide(rule)));
                }
                rows
            }));
        }
        let below = container(container(controls).center_y(th::BAND_CONTROLS).padding([0.0, th::S24]))
            .width(Length::Fill)
            .style(move |_| container::Style { background: Some(th::down(th::mix(hue, th::PANEL, 0.6), th::PANEL)), ..Default::default() });
        let mut page = column![band, below];
        let mut rest = column![];
        if !a.songs.is_empty() {
            rest = rest
                .push(section_head("Popular", Space::new().into()))
                .extend(a.songs.iter().enumerate().map(|(i, t)| self.track_row(i, t, ARTIST_COLS, false, None)))
                .push(Space::new().height(th::SECTION_GAP));
        }
        for (title, items, sub) in [("Albums", &a.albums, Some("Album")), ("Singles and EPs", &a.singles, Some("Single")), ("Fans also like", &a.related, None)] {
            if !items.is_empty() {
                rest = rest.push(self.strip(title, items, sub));
            }
        }
        page = page.push(container(rest).padding([0.0, th::S16])).push(Space::new().height(self.list_bottom()));
        self.sticky(self.list_scroll(page.into()), hue, &a.name, !a.songs.is_empty(), th::ARTIST_BAND_H)
    }
}

/// A page body that scrolls and isn't a list.
pub(crate) fn plain_scroll<'a>(content: impl Into<El<'a>>) -> El<'a> {
    down(content).into()
}

/// The same with a name, so that something in it can be brought into view (`w::reveal`).
pub(crate) fn named_scroll<'a>(id: Id, content: impl Into<El<'a>>) -> El<'a> {
    down(content).id(id).into()
}

fn down<'a>(content: impl Into<El<'a>>) -> scrollable::Scrollable<'a, Message> {
    scrollable(content).direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden())).height(Length::Fill)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_line_counts_songs_and_time() {
        let t = |d| Track { duration: Some(d), ..Default::default() };
        assert_eq!(songs_and_time(&[t(1200), t(2640)]), "2 songs, 1 hr 4 min");
        assert_eq!(songs_and_time(&[t(60)]), "1 song, 1 min");
        // No times known: no "0 min".
        assert_eq!(songs_and_time(&[Track::default()]), "1 song");
    }
}
