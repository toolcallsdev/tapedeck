//! Album, playlist and artist pages (`album.png`, `playlist.png`, `artist.png`): a hero
//! (art, label, 44 px title, meta line, buttons), then the track list. The hero and list
//! scroll together; album and playlist rows are virtualised. The artist page adds
//! shelves of albums, singles and related artists under its top songs.

use super::El;
use super::parts::{Act, Cols, list_header, section_head};
use crate::app::{App, Load, Message, Route};
use crate::covers::PX_LARGE;
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Cap, Pill};
use iced::widget::{Space, column, container, row};
use tapedeck_core::Kind;
use iced::{Length, Padding};
use tapedeck_core::Track;

/// Album rows: number, title (artists only when they differ from the album's), action slot, time.
const ALBUM_COLS: Cols =
    Cols { num: true, state: None, cover: false, album: false, dur: true, h: th::ROW_ALBUM, acts: &[Act::Heart, Act::Download, Act::AddTo, Act::More] };
/// Playlist rows: number, cover, title and artists, album, action slot, time.
const PLAYLIST_COLS: Cols =
    Cols { num: true, state: None, cover: true, album: true, dur: true, h: th::ROW, acts: &[Act::Heart, Act::Download, Act::AddTo, Act::More] };

/// Artist top songs: number, cover, title and artists, album; no time (the route sends none).
const ARTIST_COLS: Cols =
    Cols { num: true, state: None, cover: true, album: true, dur: false, h: th::ROW, acts: &[Act::Heart, Act::Download, Act::AddTo, Act::More] };

/// "20 songs · 1 hr 4 min" from the rows' durations.
pub(crate) fn songs_and_time(tracks: &[Track]) -> String {
    let n = tracks.len();
    let secs: u64 = tracks.iter().filter_map(|t| t.duration).map(u64::from).sum();
    format!("{n} song{} · {}", if n == 1 { "" } else { "s" }, w::fmt_total(secs))
}

impl App {
    /// `.hero`: art, then label, wrapping 44 px title, meta line and buttons, bottom-aligned.
    pub(crate) fn hero<'a>(
        &'a self,
        art: El<'a>,
        label: &'a str,
        title: &'a str,
        meta: Option<String>,
        buttons: Vec<El<'a>>,
        block: f32,
    ) -> El<'a> {
        self.hero_with(art, label, w::t(title, th::HERO, th::TEXT).into(), meta, buttons, block)
    }

    /// [`App::hero`] with any title element (a playlist's name field while renaming).
    pub(crate) fn hero_with<'a>(
        &'a self,
        art: El<'a>,
        label: &'a str,
        title: El<'a>,
        meta: Option<String>,
        buttons: Vec<El<'a>>,
        block: f32,
    ) -> El<'a> {
        let mut text = column![
            w::t(label, th::LABEL, th::TEXT_2),
            Space::new().height(th::HERO_TOP),
            title,
            Space::new().height(th::HERO_TITLE_GAP),
        ]
        .width(Length::Fill);
        if let Some(m) = meta {
            text = text.push(w::one(m, th::BODY, th::TEXT_2));
        }
        let text = text.push(Space::new().height(th::S18)).push(row(buttons).spacing(th::S8));
        container(row![art, text].spacing(th::HERO_GAP).align_y(iced::Alignment::End))
            .padding(Padding { top: th::HERO_TOP, right: th::PANEL_INSET_R, bottom: th::HERO_BOTTOM, left: th::S8 })
            .height(block)
            .clip(true)
            .into()
    }

    /// Hero art from a page's own cover (`/api/cover` at the large size).
    pub(crate) fn hero_art(&self, cover: Option<&String>, size: f32, r: f32) -> El<'_> {
        let slot = cover.map(|c| self.covers.get(&(c.clone(), PX_LARGE)));
        w::shadow_one(w::cover(slot, size, r, 1.0), r, th::SHADOW_HERO)
    }

    /// What a detail page shows while it loads or after it failed (`None` once it has data).
    pub(crate) fn detail_state<'a, T>(&'a self, l: &'a Load<T>, retry: Message) -> Option<El<'a>> {
        match l {
            Load::Ready(_) => None,
            Load::Failed(e) => Some(self.failure(e, retry)),
            _ => Some(
                column![
                    container(w::skel(th::COVER_HERO, th::COVER_HERO, th::R_HERO, self.pulse()))
                        .padding(Padding { top: th::HERO_TOP, bottom: th::HERO_BOTTOM, left: th::S8, ..Padding::ZERO }),
                    self.skeleton_rows(th::SKEL_ROWS),
                ]
                .into(),
            ),
        }
    }

    pub(crate) fn detail_page<'a>(&'a self, body: El<'a>) -> El<'a> {
        container(body).padding(Padding { top: th::LIST_TOP, left: th::PANEL_INSET_L - th::S8, ..Padding::ZERO }).into()
    }

    pub(crate) fn album_view(&self) -> El<'_> {
        let Route::Album(id) = &self.route else { return Space::new().into() };
        if let Some(s) = self.detail_state(&self.album, Message::Go(Route::Album(id.clone()))) {
            return self.detail_page(s);
        }
        let Some(a) = self.album.ready() else { return Space::new().into() };
        let mut meta = a.artists.join(", ");
        if let Some(y) = a.year.as_deref().filter(|y| !y.is_empty()) {
            meta = format!("{meta} · {y}");
        }
        let meta = format!("{meta} · {}", songs_and_time(&a.tracks));
        let artist = a.tracks.iter().find_map(|t| t.artist_id.clone());
        let has = !a.tracks.is_empty();
        let buttons = vec![
            w::pill(Some(icon::PLAY), "Play", &[Cap::Ret], Pill::Primary, false, has.then_some(Message::PlayRow(0))),
            w::pill(Some(icon::QUEUE), "Play next", &[], Pill::Secondary, false, has.then(|| Message::PlayNextAll(a.tracks.clone()))),
            w::pill(
                Some(icon::DOWNLOAD),
                "Download album",
                &[Cap::Cmd, Cap::K("D")],
                Pill::Secondary,
                false,
                Some(Message::Download(tapedeck_core::DownloadItem::AlbumId(a.album_id.clone()), a.title.clone())),
            ),
            w::pill(Some(icon::USER), "Go to artist", &[], Pill::Secondary, false, artist.map(|id| Message::Go(Route::Artist(id)))),
        ];
        let hero = self.hero(self.hero_art(a.cover.as_ref(), th::COVER_HERO, th::R_HERO), "Album", &a.title, Some(meta), buttons, th::HERO_BLOCK);
        let album_artists = a.artists.join(", ");
        let head = column![hero, list_header(ALBUM_COLS, None)].into();
        let list = self.vlist(head, th::HERO_BLOCK + th::LIST_HEAD, a.tracks.len(), th::ROW_ALBUM, |i| {
            let t = &a.tracks[i];
            let differs = !t.artists.is_empty() && t.artist_line() != album_artists;
            self.track_row(i, t, ALBUM_COLS, differs, None)
        });
        self.detail_page(list)
    }

    pub(crate) fn playlist_view(&self) -> El<'_> {
        let Route::Playlist(id) = &self.route else { return Space::new().into() };
        if let Some(s) = self.detail_state(&self.playlist, Message::Go(Route::Playlist(id.clone()))) {
            return self.detail_page(s);
        }
        let Some(p) = self.playlist.ready() else { return Space::new().into() };
        let has = !p.tracks.is_empty();
        let buttons = vec![
            w::pill(Some(icon::PLAY), "Play", &[Cap::Ret], Pill::Primary, false, has.then_some(Message::PlayRow(0))),
            w::pill(Some(icon::QUEUE), "Play next", &[], Pill::Secondary, false, has.then(|| Message::PlayNextAll(p.tracks.clone()))),
            w::pill(
                Some(icon::DOWNLOAD),
                "Download playlist",
                &[Cap::Cmd, Cap::K("D")],
                Pill::Secondary,
                false,
                Some(Message::Download(tapedeck_core::DownloadItem::PlaylistId(p.playlist_id.clone()), p.title.clone())),
            ),
        ];
        let meta = Some(songs_and_time(&p.tracks));
        let hero = self.hero(self.hero_art(p.cover.as_ref(), th::COVER_HERO, th::R_HERO), "Playlist", &p.title, meta, buttons, th::HERO_BLOCK);
        let head = column![hero, list_header(PLAYLIST_COLS, None)].into();
        let list = self.vlist(head, th::HERO_BLOCK + th::LIST_HEAD, p.tracks.len(), th::ROW, |i| self.track_row(i, &p.tracks[i], PLAYLIST_COLS, true, None));
        self.detail_page(list)
    }

    pub(crate) fn artist_view(&self) -> El<'_> {
        let Route::Artist(id) = &self.route else { return Space::new().into() };
        if let Some(s) = self.detail_state(&self.artist, Message::Go(Route::Artist(id.clone()))) {
            return self.detail_page(s);
        }
        let Some(a) = self.artist.ready() else { return Space::new().into() };
        let first_song = a.songs.iter().find_map(|t| t.video_id.clone());
        let mut buttons = vec![
            w::pill(Some(icon::PLAY), "Play", &[Cap::Ret], Pill::Primary, false, (!a.songs.is_empty()).then_some(Message::PlayRow(0))),
            w::pill(Some(icon::RADIO), "Start radio", &[Cap::Cmd, Cap::K("E")], Pill::Secondary, false, first_song.map(Message::Radio)),
        ];
        if self.is_owner() {
            let rule = Track { title: a.name.clone(), kind: Kind::Artist, artist_id: Some(a.artist_id.clone()), ..Default::default() };
            buttons.push(w::pill(Some(icon::EYE_SLASH), "Hide from agents", &[], Pill::Secondary, false, Some(Message::Hide(rule))));
        }
        let hero = self.hero(self.hero_art(a.cover.as_ref(), th::COVER_ARTIST, th::R_PILL), "Artist", &a.name, None, buttons, th::ARTIST_HERO_BLOCK);
        let mut page = column![hero];
        if !a.songs.is_empty() {
            page = page
                .push(section_head("Top songs", Space::new().into()))
                .extend(a.songs.iter().enumerate().map(|(i, t)| self.track_row(i, t, ARTIST_COLS, true, None)))
                .push(Space::new().height(th::SECTION_GAP));
        }
        for (key, title, items, sub) in [
            ("artist-albums", "Albums", &a.albums, Some("Album")),
            ("artist-singles", "Singles", &a.singles, Some("Single")),
            ("artist-related", "Related artists", &a.related, None),
        ] {
            if !items.is_empty() {
                page = page.push(self.strip(key, title, items, sub));
            }
        }
        let body = self.list_scroll(page.push(Space::new().height(self.list_bottom())).into());
        self.detail_page(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_line_counts_songs_and_time() {
        let t = |d| Track { duration: Some(d), ..Default::default() };
        assert_eq!(songs_and_time(&[t(1200), t(2640)]), "2 songs · 1 hr 4 min");
        assert_eq!(songs_and_time(&[t(60)]), "1 song · 1 min");
    }
}
