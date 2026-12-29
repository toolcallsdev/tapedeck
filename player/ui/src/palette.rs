//! The command pane's content, independent of how it is drawn: the result items
//! for the current query and filter, and the actions (with keycaps) for each.

use crate::app::{App, Load, Route};
use crate::theme::icon;
use crate::widgets::Cap;
use tapedeck_core::{Kind, Track};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchSource {
    #[default]
    YouTube,
    Spotify,
}

impl SearchSource {
    pub const ALL: [SearchSource; 2] = [SearchSource::YouTube, SearchSource::Spotify];

    pub fn label(self) -> &'static str {
        match self {
            SearchSource::YouTube => "YouTube",
            SearchSource::Spotify => "Spotify",
        }
    }

    pub fn api_value(self) -> &'static str {
        match self {
            SearchSource::YouTube => "youtube",
            SearchSource::Spotify => "spotify",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Songs,
    Albums,
    Artists,
    Playlists,
}

impl Filter {
    pub const ALL: [Filter; 5] = [Filter::All, Filter::Songs, Filter::Albums, Filter::Artists, Filter::Playlists];
    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Songs => "Songs",
            Filter::Albums => "Albums",
            Filter::Artists => "Artists",
            Filter::Playlists => "Playlists",
        }
    }
    /// `kind=` for `/api/search`; `None` = all kinds in one call.
    pub fn kind(self) -> Option<&'static str> {
        match self {
            Filter::All => None,
            Filter::Songs => Some("songs"),
            Filter::Albums => Some("albums"),
            Filter::Artists => Some("artists"),
            Filter::Playlists => Some("playlists"),
        }
    }
    /// The next of the filters on screen (`App::search_filters`).
    pub fn next(self, of: &[Filter]) -> Filter {
        of[(self as usize + 1) % of.len()]
    }
    pub fn prev(self, of: &[Filter]) -> Filter {
        of[(self as usize + of.len() - 1) % of.len()]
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
    Playlist(usize),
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
    /// A pasted Apple Music playlist or album link (`App::palette.import`).
    AppleLink,
    /// One of Tapedeck's own playlists whose name matches the query (index into `App::my_playlists`).
    MyList(usize),
}

impl PItem {
    pub fn track<'a>(&self, app: &'a App) -> Option<&'a Track> {
        let s = app.search.ready();
        match *self {
            PItem::Song(i) => s?.songs.get(i),
            PItem::Album(i) => s?.albums.get(i),
            PItem::Artist(i) => s?.artists.get(i),
            PItem::Playlist(i) => s?.playlists.get(i),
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
            PItem::Playlist(_) => "Playlists",
            PItem::Queued(i) if app.queue.current_index() == Some(*i) => "Now playing",
            PItem::Queued(_) => "Up next",
            PItem::Nav(_) => "Go to",
            PItem::ShowAll => "Search",
            PItem::Link => "YouTube Music",
            PItem::Import => "Import",
            PItem::SpotifyList | PItem::SpotifyTrack(_) => "Spotify",
            PItem::AppleLink => "Apple Music",
            PItem::MyList(_) => "Playlists",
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
    if matches!(app.palette.import, Some((Source::Apple, _))) {
        out.push(PItem::AppleLink);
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
            let n = app.queue.tracks().len();
            // Not a book: what the pane does is for songs.
            let songs = std::iter::once(i).chain((i + 1..n).take(crate::theme::PANE_UPNEXT_ROWS));
            out.extend(songs.filter(|&k| app.queue.tracks()[k].book.is_none()).map(PItem::Queued));
        }
        out.extend([Nav::Discover, Nav::Library, Nav::Likes, Nav::Queue].map(PItem::Nav));
        out.extend(app.may().import.then_some(PItem::Import));
        return out;
    }
    if app.palette.filter == Filter::All {
        out.extend(my_lists(app).into_iter().map(PItem::MyList));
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
        if matches!(f, Filter::All | Filter::Playlists) {
            out.extend((0..s.playlists.len().min(if f == Filter::All { 2 } else { 11 })).map(PItem::Playlist));
        }
        out.push(PItem::ShowAll);
    }
    if app.palette.filter == Filter::All && app.may().import {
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
    /// Make a Tapedeck playlist from the pasted link (`App::palette.import`).
    ImportPlaylist,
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

/// Actions for one result that this person may do, primary first (that is what ↵ runs).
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
    let mut rows = match item {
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
        PItem::Playlist(_) => vec![
            row(icon::PLAYLIST, "Open playlist", RET, Action::Open),
            row(icon::DOWNLOAD, "Download to library", &[Cap::Cmd, Cap::K("D")], Action::Download),
            row(icon::EXPORT, "Copy link", &[], Action::CopyLink),
        ],
        PItem::Nav(n) => vec![ActionRow { glyph: n.glyph(), label: "Open", caps: RET, action: Action::Go(n.route()) }],
        PItem::ShowAll => vec![row(icon::SEARCH, "Show all results", RET, Action::Go(Route::Search))],
        PItem::Link => {
            let mut v = Vec::new();
            if app.palette.import.is_some() {
                v.push(row(icon::PLAYLIST, IMPORT, RET, Action::ImportPlaylist));
            }
            let caps: &'static [Cap] = if v.is_empty() { RET } else { &[] };
            match &app.palette.link {
                Some(YtLink::Song(_)) => v.push(row(icon::PLAY, "Play", RET, Action::PlayLink)),
                Some(l) => v.extend(l.route().map(|r| ActionRow { glyph: l.glyph(), label: "Open", caps, action: Action::Go(r) })),
                None => {}
            }
            v
        }
        PItem::Import => vec![row(icon::LINK, "Paste a playlist link", &[Cap::Cmd, Cap::K("V")], Action::Paste)],
        PItem::SpotifyList | PItem::SpotifyTrack(_) => {
            let mut v = Vec::new();
            if app.palette.import.is_some() {
                v.push(row(icon::PLAYLIST, IMPORT, RET, Action::ImportPlaylist));
            }
            let caps: &'static [Cap] = if v.is_empty() { RET } else { &[] };
            v.push(row(icon::DOWNLOAD, "Download all", caps, Action::DownloadAll));
            v
        }
        PItem::AppleLink => vec![row(icon::PLAYLIST, IMPORT, RET, Action::ImportPlaylist)],
        PItem::MyList(i) => match app.my_playlists.ready().and_then(|l| l.get(i)) {
            Some(p) => vec![row(icon::PLAYLIST, "Open playlist", RET, Action::Go(Route::MyPlaylist(p.id.clone())))],
            None => Vec::new(),
        },
    };
    let may = app.may();
    rows.retain(|r| match r.action {
        Action::Download | Action::DownloadAll => may.download,
        Action::Hide => app.owns_server(),
        _ => true,
    });
    rows
}

const IMPORT: &str = "Import as playlist";

/// The YouTube Music link row's title: what ↵ does with it (import a playlist link, else open the page).
pub fn link_title(app: &App) -> Option<String> {
    let l = app.palette.link.as_ref()?;
    Some(if app.palette.import.is_some() { IMPORT.to_owned() } else { format!("Open {}", l.label().to_lowercase()) })
}

/// Own playlists whose name contains the query (any case), at most three.
pub fn my_lists(app: &App) -> Vec<usize> {
    let q = app.search_q.trim().to_lowercase();
    if q.is_empty() || app.palette.link.is_some() || app.palette.import.is_some() {
        return Vec::new();
    }
    let Some(l) = app.my_playlists.ready() else { return Vec::new() };
    l.iter().enumerate().filter(|(_, p)| p.name.to_lowercase().contains(&q)).map(|(i, _)| i).take(3).collect()
}

/// Where an importable link points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    YouTube,
    Spotify,
    Apple,
}

/// A link `POST /api/my/playlists/import` reads, as the server's `importer.classify` does: a YouTube Music or
/// YouTube playlist (`/playlist?list=`, `/browse/VL`), a Spotify playlist or album, or an Apple Music playlist or
/// album. `https://` may be missing; the link that comes back has it. A song's link that names a playlist too is a song.
pub fn import_link(q: &str) -> Option<(Source, String)> {
    let q = q.trim();
    if q.contains(char::is_whitespace) {
        return None;
    }
    let after = |scheme: &str| q.get(..scheme.len()).filter(|s| s.eq_ignore_ascii_case(scheme)).map(|s| &q[s.len()..]);
    let (host, path) = after("https://").or_else(|| after("http://")).unwrap_or(q).split_once('/').unwrap_or_default();
    let host = host.to_ascii_lowercase();
    if ["youtube.com", "music.youtube.com", "www.youtube.com", "m.youtube.com"].contains(&host.as_str()) {
        if let Some(list) = path.strip_prefix("browse/VL").and_then(list_id) {
            return Some((Source::YouTube, format!("https://music.youtube.com/playlist?list={list}")));
        }
        path.strip_prefix("playlist?")?.split(['?', '#']).next()?.split('&').find_map(|p| p.strip_prefix("list=").and_then(list_id))?;
        return Some((Source::YouTube, format!("https://{host}/{path}")));
    }
    let spotify = q
        .split_once("open.spotify.com/")
        .map(|(_, r)| r.strip_prefix("intl-").map_or(r, |r| r.split_once('/').map_or("", |(_, r)| r)))
        .or_else(|| q.strip_prefix("spotify:"));
    if let Some(r) = spotify {
        let (kind, id) = r.split_once(['/', ':'])?;
        let id = id.split(['?', '#', '/']).next().unwrap_or("");
        let ok = matches!(kind, "playlist" | "album") && id.len() == 22 && id.chars().all(|c| c.is_ascii_alphanumeric());
        return ok.then(|| (Source::Spotify, q.to_owned()));
    }
    if !matches!(host.as_str(), "music.apple.com" | "embed.music.apple.com") {
        return None;
    }
    // The name between the kind and the id is optional, and the country may be in upper case.
    let mut seg = path.split(['?', '#']).next()?.split('/');
    let (cc, kind, first) = (seg.next()?, seg.next()?, seg.next()?);
    let small = kind.to_ascii_lowercase();
    let ok = cc.len() == 2 && cc.chars().all(|c| c.is_ascii_alphabetic()) && matches!(small.as_str(), "playlist" | "album") && !first.is_empty();
    ok.then(|| (Source::Apple, format!("https://{host}/{cc}/{small}{}", &path[cc.len() + 1 + kind.len()..])))
}

/// The id a playlist link has at `v`, which ends at `#`, `&` or `/`: `list=` or `list=#x` has none.
fn list_id(v: &str) -> Option<String> {
    let id = v.split(['?', '&', '#', '/']).next()?;
    (id.len() >= 2 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then(|| id.to_owned())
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
    let small = q.to_ascii_lowercase(); // a host may have capitals, an id means them
    if small.contains("youtube.com/") || small.contains("youtu.be/") {
        let param = |name: &str| {
            q.split(['?', '&']).skip(1).find_map(|p| p.strip_prefix(name)).map(seg).filter(|v| !v.is_empty())
        };
        if let Some(v) = param("v=") {
            return Some(YtLink::Song(v));
        }
        if let Some(at) = small.find("youtu.be/") {
            return Some(YtLink::Song(seg(&q[at + "youtu.be/".len()..]))).filter(|l| !l.id().is_empty());
        }
        if let Some(rest) = q.split("/browse/").nth(1) {
            return match rest.strip_prefix("VL") {
                Some(list) => list_id(list).map(YtLink::Playlist),
                None => bare_id(&seg(rest)),
            };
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
        assert_eq!(Filter::All.next(&Filter::ALL), Filter::Songs);
        assert_eq!(Filter::Playlists.next(&Filter::ALL), Filter::All);
        assert_eq!(Filter::All.prev(&Filter::ALL), Filter::Playlists);
        assert_eq!(Filter::Songs.kind(), Some("songs"));
        assert_eq!(Filter::Playlists.kind(), Some("playlists"));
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
        assert_eq!(youtube_link("https://music.youtube.com/browse/VLPL1234567"), Some(YtLink::Playlist("PL1234567".into())));
        assert_eq!(youtube_link("YouTu.be/dQw4w9WgXcQ?si=abc"), song("dQw4w9WgXcQ"));
        assert_eq!(youtube_link("Music.YouTube.com/playlist?list=PLabC"), Some(YtLink::Playlist("PLabC".into())));
        // Words and other links still search.
        assert_eq!(youtube_link("don toliver"), None);
        assert_eq!(youtube_link("beyonceeeee"), None);
        assert_eq!(youtube_link("https://open.spotify.com/track/1"), None);
        assert_eq!(youtube_link("https://music.youtube.com/"), None);
    }

    #[test]
    fn importable_links_match_the_server() {
        let src = |q: &str| import_link(q).map(|(s, _)| s);
        assert_eq!(src("https://music.youtube.com/playlist?list=PLx1y2&si=q"), Some(Source::YouTube));
        assert_eq!(src("https://www.youtube.com/playlist?list=PLabc"), Some(Source::YouTube));
        assert_eq!(src("https://youtube.com/playlist?list=PLabc"), Some(Source::YouTube));
        assert_eq!(src(" https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=x "), Some(Source::Spotify));
        assert_eq!(src("https://open.spotify.com/intl-de/album/1A2GTWGtFfWp7KSQTwWOyo"), Some(Source::Spotify));
        assert_eq!(src("spotify:album:1A2GTWGtFfWp7KSQTwWOyo"), Some(Source::Spotify));
        assert_eq!(src("https://music.apple.com/us/playlist/todays-hits/pl.f4d106fed2bd41149aaacabb233eb5eb"), Some(Source::Apple));
        assert_eq!(src("https://music.apple.com/gb/album/currents/1440838039?i=1"), Some(Source::Apple));
        assert_eq!(src("https://music.apple.com/us/playlist/pl.u-AbCdEf123"), Some(Source::Apple));
        assert_eq!(src("https://music.apple.com/US/playlist/my-mix/pl.u-AbCdEf123?l=en"), Some(Source::Apple));
        // As people paste them; an older server wants the whole address, so it gets that.
        let sent = |q: &str| import_link(q).map(|(_, l)| l);
        assert_eq!(sent("music.youtube.com/playlist?list=PLabc&si=q").as_deref(), Some("https://music.youtube.com/playlist?list=PLabc&si=q"));
        assert_eq!(sent("HTTP://YouTube.com/playlist?list=PLabC").as_deref(), Some("https://youtube.com/playlist?list=PLabC"));
        assert_eq!(sent("https://music.youtube.com/browse/VLPLabC?si=q").as_deref(), Some("https://music.youtube.com/playlist?list=PLabC"));
        assert_eq!(sent("music.apple.com/gb/album/currents/1440838039").as_deref(), Some("https://music.apple.com/gb/album/currents/1440838039"));
        assert_eq!(sent("Music.Apple.com/US/Album/Currents/1440838039?l=en").as_deref(), Some("https://music.apple.com/US/album/Currents/1440838039?l=en"));
        assert_eq!(src("open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"), Some(Source::Spotify));
        for other in ["notyoutube.com/playlist?list=PLabc", "https://a.example/youtube.com/playlist?list=PLabc", "https://a.example/?music.apple.com/us/album/x/1",
            "music.youtube.com/browse/VL", "music.youtube.com/browse/VL..", "music.youtube.com/playlist?list=é",
            "music.youtube.com/playlist?a=1#b&list=PLabc", "music.youtube.com/browse/MPREb_x1", "youtube.com", "ftp://youtube.com/playlist?list=PLabc"] {
            assert_eq!(import_link(other), None, "{other}");
        }
        // Songs, other pages and words are not playlists.
        assert_eq!(src("https://open.spotify.com/track/37i9dQZF1DXcBWIGoYBM5M"), None);
        assert_eq!(src("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMVM"), None);
        assert_eq!(src("https://music.apple.com/us/artist/tame-impala/462715"), None);
        assert_eq!(src("https://music.apple.com/us/playlist/?l=en"), None);
        assert_eq!(src("today's hits"), None);
    }

    #[test]
    fn an_empty_or_fragment_list_is_not_importable() {
        // Same reading as `youtube_link`: no list id, no import.
        for q in [
            "https://music.youtube.com/playlist?list=",
            "https://music.youtube.com/playlist?list=&si=q",
            "https://music.youtube.com/playlist?list=#PLabcdef",
            "https://www.youtube.com/playlist?list=#",
        ] {
            assert_eq!(import_link(q), None, "{q}");
            assert_eq!(youtube_link(q), None, "{q}");
        }
        assert_eq!(import_link("https://music.youtube.com/playlist?list=PLabc#t=1").map(|(s, _)| s), Some(Source::YouTube));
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
