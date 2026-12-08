//! The command pane's content, independent of how it is drawn: the result items
//! for the current query and filter, and the actions (with keycaps) for each.

use crate::app::{App, Load, Route};
use crate::theme::icon;
use crate::widgets::Cap;
use tapedeck_core::{Kind, Track};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Songs,
    Albums,
    Artists,
}

impl Filter {
    pub const ALL: [Filter; 4] = [Filter::All, Filter::Songs, Filter::Albums, Filter::Artists];
    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Songs => "Songs",
            Filter::Albums => "Albums",
            Filter::Artists => "Artists",
        }
    }
    /// `kind=` for `/api/search`; `None` = all kinds in one call.
    pub fn kind(self) -> Option<&'static str> {
        match self {
            Filter::All => None,
            Filter::Songs => Some("songs"),
            Filter::Albums => Some("albums"),
            Filter::Artists => Some("artists"),
        }
    }
    pub fn next(self) -> Filter {
        Filter::ALL[(self as usize + 1) % 4]
    }
    pub fn prev(self) -> Filter {
        Filter::ALL[(self as usize + 3) % 4]
    }
}

/// Where the go-to rows lead when the query is empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Discover,
    Library,
    Likes,
    Queue,
}

impl Nav {
    pub fn label(self) -> &'static str {
        match self {
            Nav::Discover => "Discover",
            Nav::Library => "Library",
            Nav::Likes => "Likes",
            Nav::Queue => "Queue",
        }
    }
    pub fn caps(self) -> &'static [Cap] {
        match self {
            Nav::Discover => &[Cap::Cmd, Cap::K("1")],
            Nav::Library => &[Cap::Cmd, Cap::K("2")],
            Nav::Likes => &[Cap::Cmd, Cap::K("3")],
            Nav::Queue => &[Cap::Cmd, Cap::K("U")],
        }
    }
    pub fn glyph(self) -> char {
        match self {
            Nav::Discover => icon::VINYL,
            Nav::Library => icon::DOWNLOAD,
            Nav::Likes => icon::HEART,
            Nav::Queue => icon::QUEUE,
        }
    }
    fn route(self) -> Route {
        match self {
            Nav::Discover => Route::Discover,
            Nav::Library => Route::Library,
            Nav::Likes => Route::Likes,
            Nav::Queue => Route::Queue,
        }
    }
}

/// One row in the results list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PItem {
    Song(usize),
    Album(usize),
    Artist(usize),
    /// A queue track (index into the queue): "Now playing" or "Up next".
    Queued(usize),
    Nav(Nav),
    /// Open the Search page for the query.
    ShowAll,
    /// A pasted YouTube Music link or id (`App::palette.link`).
    Link,
    Import,
    /// The pasted Spotify list itself, and its tracks.
    SpotifyList,
    SpotifyTrack(usize),
}

impl PItem {
    pub fn track<'a>(&self, app: &'a App) -> Option<&'a Track> {
        let s = app.search.ready();
        match *self {
            PItem::Song(i) => s?.songs.get(i),
            PItem::Album(i) => s?.albums.get(i),
            PItem::Artist(i) => s?.artists.get(i),
            PItem::Queued(i) => app.queue.tracks().get(i),
            PItem::SpotifyTrack(i) => spotify(app)?.tracks.get(i),
            _ => None,
        }
    }

    /// The list a song plays within (the rest of its results get queued).
    pub fn siblings(&self, app: &App) -> Vec<Track> {
        match self {
            PItem::Song(_) => app.search.ready().map(|s| s.songs.clone()).unwrap_or_default(),
            _ => self.track(app).cloned().into_iter().collect(),
        }
    }

    /// Section label shown above the first row of each group.
    pub fn section(&self, app: &App) -> &'static str {
        match self {
            PItem::Song(_) => "Songs",
            PItem::Album(_) => "Albums",
            PItem::Artist(_) => "Artists",
            PItem::Queued(i) if app.queue.current_index() == Some(*i) => "Now playing",
            PItem::Queued(_) => "Up next",
            PItem::Nav(_) => "Go to",
            PItem::ShowAll => "Search",
            PItem::Link => "YouTube Music",
            PItem::Import => "Import",
            PItem::SpotifyList | PItem::SpotifyTrack(_) => "Spotify",
        }
    }
}

fn spotify(app: &App) -> Option<&tapedeck_core::SpotifyImport> {
    match &app.palette.spotify {
        Some((_, Load::Ready(s))) => Some(s),
        _ => None,
    }
}

/// Results rows for the current query, filter and paste, top to bottom.
pub fn items(app: &App) -> Vec<PItem> {
    let mut out = Vec::new();
    if let Some((_, l)) = &app.palette.spotify {
        out.push(PItem::SpotifyList);
        if let Load::Ready(s) = l {
            out.extend((0..s.tracks.len().min(10)).map(PItem::SpotifyTrack));
        }
        return out;
    }
    if app.palette.link.is_some() {
        out.push(PItem::Link);
        // A full link is only that; a bare id may also be a search word, so results follow.
        if app.search_q.contains('/') {
            return out;
        }
    }
    if app.search_q.trim().is_empty() {
        if let Some(i) = app.queue.current_index() {
            out.push(PItem::Queued(i));
            let n = app.queue.tracks().len();
            out.extend((i + 1..n).take(crate::theme::PANE_UPNEXT_ROWS).map(PItem::Queued));
        }
        out.extend([Nav::Discover, Nav::Library, Nav::Likes, Nav::Queue].map(PItem::Nav));
        out.push(PItem::Import);
        return out;
    }
    if let Some(s) = app.search.ready() {
        let f = app.palette.filter;
        let (ar, so, al) = if f == Filter::All { (1, 4, 2) } else { (11, 11, 11) };
        if matches!(f, Filter::All | Filter::Artists) {
            out.extend((0..s.artists.len().min(ar)).map(PItem::Artist));
        }
        if matches!(f, Filter::All | Filter::Songs) {
            out.extend((0..s.songs.len().min(so)).map(PItem::Song));
        }
        if matches!(f, Filter::All | Filter::Albums) {
            out.extend((0..s.albums.len().min(al)).map(PItem::Album));
        }
        out.push(PItem::ShowAll);
    }
    if app.palette.filter == Filter::All {
        out.push(PItem::Import);
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Play,
    PlayNext,
    AddToQueue,
    Radio,
    Download,
    Like,
    GoAlbum,
    GoArtist,
    Hide,
    Open,
    /// Fetch the linked song and play it.
    PlayLink,
    Go(Route),
    Paste,
    DownloadAll,
    /// Copy a link friends can open without Tapedeck.
    CopyLink,
}

pub struct ActionRow {
    pub glyph: char,
    pub label: &'static str,
    pub caps: &'static [Cap],
    pub action: Action,
}

const fn row(glyph: char, label: &'static str, caps: &'static [Cap], action: Action) -> ActionRow {
    ActionRow { glyph, label, caps, action }
}

const RET: &[Cap] = &[Cap::Ret];

/// Actions for one result, primary first (that is what ↵ runs).
pub fn actions(app: &App, item: PItem) -> Vec<ActionRow> {
    let song = |t: Option<&Track>| {
        let mut v = vec![
            row(icon::PLAY, "Play", RET, Action::Play),
            row(icon::QUEUE, "Play next", &[Cap::Cmd, Cap::Ret], Action::PlayNext),
            row(icon::PLUS, "Add to queue", &[Cap::Shift, Cap::Cmd, Cap::Ret], Action::AddToQueue),
            row(icon::RADIO, "Start radio", &[Cap::Cmd, Cap::K("E")], Action::Radio),
            row(icon::DOWNLOAD, "Download to library", &[Cap::Cmd, Cap::K("D")], Action::Download),
            row(icon::HEART, if t.is_some_and(|t| app.is_liked(t)) { "Unlike" } else { "Like" }, &[Cap::Cmd, Cap::K("L")], Action::Like),
        ];
        if t.is_some_and(|t| t.album_id.is_some()) {
            v.push(row(icon::DISC, "Go to album", &[Cap::Shift, Cap::Cmd, Cap::K("A")], Action::GoAlbum));
        }
        if t.is_some_and(|t| t.artist_id.is_some()) {
            v.push(row(icon::USER, "Go to artist", &[Cap::Shift, Cap::Cmd, Cap::K("G")], Action::GoArtist));
        }
        v.push(row(icon::EXPORT, "Copy link", &[], Action::CopyLink));
        v.push(row(icon::EYE_SLASH, "Hide from agents", &[Cap::Shift, Cap::Cmd, Cap::K("P")], Action::Hide));
        v
    };
    match item {
        PItem::Song(_) | PItem::Queued(_) => song(item.track(app)),
        PItem::Album(_) => {
            let t = item.track(app);
            let mut v = vec![
                row(icon::DISC, "Open album", RET, Action::Open),
                row(icon::DOWNLOAD, "Download to library", &[Cap::Cmd, Cap::K("D")], Action::Download),
                row(icon::EXPORT, "Copy link", &[], Action::CopyLink),
            ];
            if t.is_some_and(|t| t.artist_id.is_some()) {
                v.push(row(icon::USER, "Go to artist", &[Cap::Shift, Cap::Cmd, Cap::K("G")], Action::GoArtist));
            }
            v.push(row(icon::EYE_SLASH, "Hide from agents", &[Cap::Shift, Cap::Cmd, Cap::K("P")], Action::Hide));
            v
        }
        PItem::Artist(_) => vec![
            row(icon::USER, "Open artist", RET, Action::Open),
            row(icon::EYE_SLASH, "Hide from agents", &[Cap::Shift, Cap::Cmd, Cap::K("P")], Action::Hide),
        ],
        PItem::Nav(n) => vec![ActionRow { glyph: n.glyph(), label: "Open", caps: RET, action: Action::Go(n.route()) }],
        PItem::ShowAll => vec![row(icon::SEARCH, "Show all results", RET, Action::Go(Route::Search))],
        PItem::Link => match &app.palette.link {
            Some(YtLink::Song(_)) => vec![row(icon::PLAY, "Play", RET, Action::PlayLink)],
            Some(l) => l.route().map(|r| vec![ActionRow { glyph: l.glyph(), label: "Open", caps: RET, action: Action::Go(r) }]).unwrap_or_default(),
            None => Vec::new(),
        },
        PItem::Import => vec![row(icon::SPOTIFY, "Paste a Spotify link", &[Cap::Cmd, Cap::K("V")], Action::Paste)],
        PItem::SpotifyList | PItem::SpotifyTrack(_) => {
            vec![row(icon::DOWNLOAD, "Download all", RET, Action::DownloadAll)]
        }
    }
}

/// A pasted Spotify link (`open.spotify.com/...` or `spotify:...`), trimmed.
pub fn spotify_link(q: &str) -> Option<String> {
    let q = q.trim();
    (q.contains("open.spotify.com/") || q.starts_with("spotify:")).then(|| q.to_owned())
}

/// A YouTube Music song, album, artist or playlist, from a pasted link or a bare id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YtLink {
    Song(String),
    Album(String),
    Artist(String),
    Playlist(String),
}

impl YtLink {
    pub fn route(&self) -> Option<Route> {
        match self {
            YtLink::Song(_) => None,
            YtLink::Album(id) => Some(Route::Album(id.clone())),
            YtLink::Artist(id) => Some(Route::Artist(id.clone())),
            YtLink::Playlist(id) => Some(Route::Playlist(id.clone())),
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            YtLink::Song(_) => "Song",
            YtLink::Album(_) => "Album",
            YtLink::Artist(_) => "Artist",
            YtLink::Playlist(_) => "Playlist",
        }
    }
    pub fn glyph(&self) -> char {
        match self {
            YtLink::Song(_) => icon::NOTE,
            YtLink::Album(_) => icon::DISC,
            YtLink::Artist(_) => icon::USER,
            YtLink::Playlist(_) => icon::QUEUE,
        }
    }
    pub fn id(&self) -> &str {
        match self {
            YtLink::Song(id) | YtLink::Album(id) | YtLink::Artist(id) | YtLink::Playlist(id) => id,
        }
    }
}

/// `music.youtube.com`, `youtube.com` and `youtu.be` links, or a bare id: `MPRE…` album,
/// `UC…` artist (24 chars), a playlist id (`PL`, `VL`, `OLAK5uy_`, `RD`), or an 11-char
/// video id with a digit, `-` or `_` in it (so plain 11-letter words still search).
pub fn youtube_link(q: &str) -> Option<YtLink> {
    let q = q.trim();
    let seg = |s: &str| s.split(['?', '&', '#', '/']).next().unwrap_or("").to_owned();
    if q.contains("youtube.com/") || q.contains("youtu.be/") {
        let param = |name: &str| {
            q.split(['?', '&']).skip(1).find_map(|p| p.strip_prefix(name)).map(seg).filter(|v| !v.is_empty())
        };
        if let Some(v) = param("v=") {
            return Some(YtLink::Song(v));
        }
        if let Some(rest) = q.split("youtu.be/").nth(1) {
            return Some(YtLink::Song(seg(rest))).filter(|l| !l.id().is_empty());
        }
        if let Some(rest) = q.split("/browse/").nth(1) {
            return bare_id(&seg(rest));
        }
        if let Some(rest) = q.split("/channel/").nth(1) {
            return Some(YtLink::Artist(seg(rest))).filter(|l| !l.id().is_empty());
        }
        return param("list=").map(YtLink::Playlist);
    }
    bare_id(q)
}

fn bare_id(id: &str) -> Option<YtLink> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    if id.starts_with("MPRE") {
        Some(YtLink::Album(id.to_owned()))
    } else if id.starts_with("UC") && id.len() == 24 {
        Some(YtLink::Artist(id.to_owned()))
    } else if ["PL", "VL", "OLAK5uy_", "RD"].iter().any(|p| id.starts_with(p)) && id.len() > 12 {
        Some(YtLink::Playlist(id.strip_prefix("VL").unwrap_or(id).to_owned()))
    } else if id.len() == 11 && id.chars().any(|c| c.is_ascii_digit() || c == '-' || c == '_') {
        Some(YtLink::Song(id.to_owned()))
    } else {
        None
    }
}

/// `POST /api/private` body parts for a result, as the web player sends them.
pub fn hide_rule(t: &Track) -> Option<(&'static str, String, Option<String>)> {
    match t.kind {
        Kind::Song => Some(("song", t.video_id.clone()?, None)),
        Kind::Album => Some(("album", t.album_id.clone()?, Some(t.album.clone().unwrap_or_else(|| t.title.clone())))),
        Kind::Artist => Some(("artist", t.title.clone(), t.artist_id.clone())),
        Kind::Playlist => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_cycles_both_ways() {
        assert_eq!(Filter::All.next(), Filter::Songs);
        assert_eq!(Filter::Artists.next(), Filter::All);
        assert_eq!(Filter::All.prev(), Filter::Artists);
        assert_eq!(Filter::Songs.kind(), Some("songs"));
        assert_eq!(Filter::All.kind(), None);
    }

    #[test]
    fn spotify_links_are_recognised() {
        assert!(spotify_link(" https://open.spotify.com/playlist/37i9dQZF1DX0XUsuxWHRQd?si=x ").is_some());
        assert!(spotify_link("spotify:album:1").is_some());
        assert!(spotify_link("don toliver").is_none());
        assert!(spotify_link("https://music.youtube.com/watch?v=abc").is_none());
    }

    #[test]
    fn youtube_links_and_ids_are_recognised() {
        let song = |s: &str| Some(YtLink::Song(s.into()));
        assert_eq!(youtube_link("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMVM"), song("dQw4w9WgXcQ"));
        assert_eq!(youtube_link("https://www.youtube.com/watch?feature=x&v=dQw4w9WgXcQ"), song("dQw4w9WgXcQ"));
        assert_eq!(youtube_link("https://youtu.be/dQw4w9WgXcQ?si=abc"), song("dQw4w9WgXcQ"));
        assert_eq!(youtube_link("dQw4w9WgXcQ"), song("dQw4w9WgXcQ"));
        assert_eq!(youtube_link("https://music.youtube.com/browse/MPREb_x1"), Some(YtLink::Album("MPREb_x1".into())));
        assert_eq!(youtube_link("https://music.youtube.com/browse/VLPLabcdefghijkl"), Some(YtLink::Playlist("PLabcdefghijkl".into())));
        assert_eq!(youtube_link("https://music.youtube.com/playlist?list=OLAK5uy_abc"), Some(YtLink::Playlist("OLAK5uy_abc".into())));
        assert_eq!(
            youtube_link("UCabcdefghijklmnopqrstuv"),
            Some(YtLink::Artist("UCabcdefghijklmnopqrstuv".into()))
        );
        // Words and other links still search.
        assert_eq!(youtube_link("don toliver"), None);
        assert_eq!(youtube_link("beyonceeeee"), None);
        assert_eq!(youtube_link("https://open.spotify.com/track/1"), None);
        assert_eq!(youtube_link("https://music.youtube.com/"), None);
    }

    #[test]
    fn hide_rules_match_the_web_player() {
        let song = Track { title: "T".into(), video_id: Some("v".into()), ..Default::default() };
        assert_eq!(hide_rule(&song), Some(("song", "v".into(), None)));
        let artist = Track { title: "Don".into(), kind: Kind::Artist, artist_id: Some("UC1".into()), ..Default::default() };
        assert_eq!(hide_rule(&artist), Some(("artist", "Don".into(), Some("UC1".into()))));
        let album = Track { title: "Love Sick".into(), kind: Kind::Album, album_id: Some("MPRE1".into()), ..Default::default() };
        assert_eq!(hide_rule(&album), Some(("album", "MPRE1".into(), Some("Love Sick".into()))));
    }
}
