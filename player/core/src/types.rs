use serde::{Deserialize, Serialize};

/// Search results, feed items, album tracks and library rows all use this shape.
/// Every field but `title` is optional because the API leaves fields out by kind
/// (library rows have no `kind`, albums have no `video_id`, ...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Track {
    pub title: String,
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default)]
    pub album_id: Option<String>,
    #[serde(default)]
    pub artist_id: Option<String>,
    #[serde(default)]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub spotify_id: Option<String>,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub owned: bool,
    #[serde(default)]
    pub liked: bool,
    /// Library rows for the owner: the download job that wrote the file (for "Undo this download").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<i64>,
    /// An audiobook or an episode in the queue. It has no `video_id`, so nothing that is for songs (events, Autoplay,
    /// jams, friends, playlists) ever takes it.
    #[serde(skip)]
    pub book: Option<Box<crate::books::Book>>,
}

impl Track {
    pub fn of_book(b: crate::books::Book) -> Self {
        Self {
            title: b.title.clone(),
            artists: b.author.clone().into_iter().collect(),
            cover: b.cover.clone(),
            duration: Some(b.duration as u32),
            book: Some(Box::new(b)),
            ..Default::default()
        }
    }

    /// What tells one thing that plays from another: a song's video id, or a book's id.
    pub fn play_id(&self) -> Option<&str> {
        self.video_id.as_deref().or(self.book.as_ref().map(|b| b.id.as_str()))
    }

    pub fn artist_line(&self) -> String {
        self.artists.join(", ")
    }

    /// A link friends can open without Tapedeck: a song goes through song.link (it opens in Spotify, Apple Music
    /// or YouTube), Spotify catalog items go to open.spotify.com, and YouTube Music items go to YouTube Music.
    pub fn share_link(&self) -> Option<String> {
        const YTM: &str = "https://music.youtube.com";
        fn spotify_web_url(raw: &str, expected_kind: &str) -> Option<String> {
            let rest = raw.strip_prefix("spotify:")?;
            let (kind, id) = rest.split_once(':')?;
            if kind == expected_kind && id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
                Some(format!("https://open.spotify.com/{kind}/{id}"))
            } else {
                None
            }
        }
        match self.kind {
            Kind::Song => self.video_id.as_ref().map(|v| format!("https://song.link/y/{v}")),
            Kind::Album => self.album_id.as_ref().map(|a| spotify_web_url(a, "album").unwrap_or_else(|| format!("{YTM}/browse/{a}"))),
            // Tapedeck's own playlists ("td-") live only on this server: there is no public link.
            Kind::Playlist => {
                let id = self.playlist_id.as_deref().filter(|id| !id.starts_with("td-"))?;
                Some(
                    spotify_web_url(id, "playlist")
                        .unwrap_or_else(|| format!("{YTM}/playlist?list={}", id.strip_prefix("VL").unwrap_or(id))),
                )
            }
            Kind::Artist => self.artist_id.as_ref().map(|a| spotify_web_url(a, "artist").unwrap_or_else(|| format!("{YTM}/channel/{a}"))),
        }
    }

    /// "Title — Artist" and the link on the next line, for pasting into a message.
    pub fn share_text(&self) -> Option<String> {
        let link = self.share_link()?;
        let by = self.artist_line();
        let line = if by.is_empty() || matches!(self.kind, Kind::Artist | Kind::Playlist) {
            self.title.clone()
        } else {
            format!("{} \u{2014} {by}", self.title)
        };
        Some(format!("{line}\n{link}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Song,
    Album,
    Artist,
    Playlist,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Feed {
    pub generated: f64,
    #[serde(default)]
    pub cold_start: bool,
    pub shelves: Vec<Shelf>,
    /// Optional "Start with a song" picks for instant radio-style launches (default empty on older servers).
    #[serde(default)]
    pub start_with_song: Vec<Track>,
}

impl Feed {
    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }

    pub fn from_json(s: &str) -> Option<Self> {
        serde_json::from_str(s).ok()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Shelf {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    pub items: Vec<Track>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct SearchAll {
    #[serde(default)]
    pub songs: Vec<Track>,
    #[serde(default)]
    pub albums: Vec<Track>,
    #[serde(default)]
    pub artists: Vec<Track>,
    #[serde(default)]
    pub playlists: Vec<Track>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Album {
    pub album_id: String,
    pub title: String,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(default)]
    pub cover: Option<String>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Artist {
    pub artist_id: String,
    pub name: String,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub songs: Vec<Track>,
    #[serde(default)]
    pub albums: Vec<Track>,
    #[serde(default)]
    pub singles: Vec<Track>,
    #[serde(default)]
    pub related: Vec<Track>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Playlist {
    pub playlist_id: String,
    pub title: String,
    #[serde(default)]
    pub cover: Option<String>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Lyrics {
    pub source: String,
    pub synced: bool,
    pub lines: Vec<LyricLine>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LyricLine {
    /// Seconds from the start, or `None` when the lyrics are not synced.
    pub t: Option<f64>,
    pub text: String,
}

impl Lyrics {
    /// Index of the line being sung at `position` seconds (synced lyrics only).
    pub fn line_at(&self, position: f64) -> Option<usize> {
        if !self.synced {
            return None;
        }
        let i = self
            .lines
            .partition_point(|l| l.t.is_some_and(|t| t <= position));
        i.checked_sub(1)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Job {
    pub id: i64,
    pub status: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub done: u32,
    /// Files the job made, which are what Undo deletes. None: an older server, which doesn't say.
    #[serde(default)]
    pub added: Option<u32>,
    #[serde(default)]
    pub failed: u32,
    #[serde(default)]
    pub created: Option<String>,
    #[serde(default)]
    pub finished: Option<String>,
}

/// `POST /api/pair`: a one-time code a phone scans to sign in to this account. Debug never prints the code.
#[derive(Clone, Deserialize)]
pub struct PairLoginCode {
    pub code: String,
    /// Seconds the code stays valid.
    pub expires_in: u64,
}

impl std::fmt::Debug for PairLoginCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PairLoginCode {{ expires_in: {} }}", self.expires_in)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Login {
    pub token: String,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Event {
    Play,
    Finish,
    Skip,
    Like,
    Unlike,
    Dislike,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadItem {
    VideoId(String),
    AlbumId(String),
    PlaylistId(String),
    Spotify(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Permissions {
    #[serde(default)]
    pub library: bool,
    #[serde(default)]
    pub feed: bool,
    #[serde(default)]
    pub likes: bool,
    #[serde(default)]
    pub download: bool,
    #[serde(default)]
    pub jobs: bool,
    /// "off" | "own" | "all"
    #[serde(default)]
    pub undo: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct WhoAmI {
    pub scope: String,
    pub account: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub permissions: Permissions,
    /// "owner", "admin", "person" or "agent"; a server without an admin page sends none.
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    /// The person's picture: a path on this server (see `Client::cover_url`).
    #[serde(default)]
    pub avatar: Option<String>,
    /// What this account may do; a server that has no such setting sends none.
    #[serde(default)]
    pub may: Option<May>,
    #[serde(default)]
    pub server_name: Option<String>,
    /// Only this person's password opens their listening history; `None`: the server can't do that.
    #[serde(default)]
    pub history_encrypted: Option<bool>,
    /// It is encrypted and this token doesn't open it (the server's own owner token): plays and likes are refused.
    #[serde(default)]
    pub history_locked: bool,
}

/// What an account may do beyond listening.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct May {
    pub download: bool,
    /// Bring playlists over from other services.
    pub import: bool,
    /// Share playlists, see friends and join jams.
    pub social: bool,
}

impl Default for May {
    fn default() -> Self {
        Self { download: true, import: true, social: true }
    }
}

/// What was set for one account; `None` follows the server's own setting.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct MaySet {
    pub download: Option<bool>,
    pub import: Option<bool>,
    pub social: Option<bool>,
}

/// `GET /api/admin/settings`. `*_locked`: set in the server's environment, so it can't be changed from here.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AdminSettings {
    pub name: String,
    pub library: Option<String>,
    pub library_ok: bool,
    pub library_locked: bool,
    /// Seconds between two downloads: "3-8".
    pub sleep: String,
    pub sleep_locked: bool,
    pub navidrome: NavidromeSettings,
    pub people: May,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct NavidromeSettings {
    pub url: Option<String>,
    pub user: Option<String>,
    pub has_password: bool,
    pub locked: bool,
}

/// One song someone asked not to be recommended.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TurnedDown {
    pub at: f64,
    pub track: Track,
}

/// `GET /api/spotify?link=`: Spotify's own data, not yet matched to YouTube Music.
#[derive(Debug, Clone, Deserialize)]
pub struct SpotifyImport {
    pub name: String,
    /// Spotify embeds stop at 100 tracks.
    #[serde(default)]
    pub truncated: bool,
    pub tracks: Vec<Track>,
}

/// One kind of thing in a library import (songs in playlists, liked songs, artists).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct ImportCount {
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub done: u64,
    #[serde(default)]
    pub matched: u64,
    /// New to Tapedeck: not already in that playlist, liked or followed.
    #[serde(default)]
    pub added: u64,
}

/// `GET /api/my/import`: where a library import is, and what it missed.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ImportJob {
    pub id: i64,
    pub service: String,
    /// "matching", "done" or "failed".
    pub state: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub done: u64,
    #[serde(default)]
    pub playlists: u64,
    #[serde(default)]
    pub songs: ImportCount,
    #[serde(default)]
    pub likes: ImportCount,
    #[serde(default)]
    pub artists: ImportCount,
    #[serde(default)]
    pub missed: Vec<String>,
    #[serde(default)]
    pub missed_count: u64,
}

impl ImportJob {
    pub fn running(&self) -> bool {
        self.state == "matching"
    }

    /// "Matching 412 of 2,031 songs", then the artists.
    pub fn progress_line(&self) -> String {
        let (done, total) = (self.songs.done + self.likes.done, self.songs.total + self.likes.total);
        if done < total {
            format!("Matching {} of {} songs", thousands(done), thousands(total))
        } else {
            format!("Finding {} of {} artists", thousands(self.artists.done), thousands(self.artists.total))
        }
    }

    pub fn fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { self.done as f32 / self.total as f32 }
    }
}

/// 2031 → "2,031".
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[derive(Debug, Clone, Deserialize)]
pub struct YoutubeReach {
    /// `None` until the server has checked once (it sends `null` and "not checked yet").
    #[serde(default)]
    pub youtube: Option<bool>,
    #[serde(default)]
    pub at: Option<f64>,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Status {
    pub version: String,
    #[serde(default)]
    pub yt_dlp: Option<String>,
    /// Songs downloaded so far. `null` for an agent without library access.
    #[serde(default)]
    pub downloads: Option<u32>,
    #[serde(default)]
    pub queue: u32,
    #[serde(default)]
    pub navidrome: bool,
    #[serde(default)]
    pub feed_age: Option<i64>,
    #[serde(default)]
    pub youtube: Option<YoutubeReach>,
    #[serde(default)]
    pub permissions: Option<Permissions>,
    // Owner-only extras.
    #[serde(default)]
    pub private_rules: Option<u32>,
    #[serde(default)]
    pub events: Option<u64>,
    /// The library folder on the server (owner only).
    #[serde(default)]
    pub library: Option<String>,
    /// Outbound proxy status (owner-admin only).
    #[serde(default)]
    pub proxy_configured: Option<bool>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    /// Optional server capability flags (`API_FEATURES`); empty on older servers.
    #[serde(default)]
    pub features: Vec<String>,
}

impl Status {
    pub fn has_feature(&self, name: &str) -> bool {
        self.features.iter().any(|f| f == name)
    }
}

/// `GET/PUT /api/privacy/settings` and `POST /api/privacy/visitor/reset`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct PrivacySettings {
    #[serde(default = "default_true")]
    pub visitor_reporting: bool,
    #[serde(default)]
    pub has_visitor_id: bool,
}

fn default_true() -> bool {
    true
}

/// `POST /api/privacy/reset-taste`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct ResetTasteResult {
    #[serde(default)]
    pub removed: u64,
    #[serde(default)]
    pub visitor_reset: bool,
}

/// `GET/PUT /api/proxy`: server's outbound HTTP/SOCKS5 proxy (password masked).
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct ProxyInfo {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub has_password: bool,
    #[serde(default)]
    pub scheme: Option<String>,
}

/// `POST /api/proxy/test`: live YouTube reachability probe through a candidate proxy.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct ProxyTestResult {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub url: Option<String>,
}

/// `GET /api/health`: answers without a token, so the login screen can check an address.
#[derive(Debug, Clone, Deserialize)]
pub struct Health {
    pub ok: bool,
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    /// Optional server capability flags (`API_FEATURES`); empty on older servers.
    #[serde(default)]
    pub features: Vec<String>,
}

impl Health {
    pub fn has_feature(&self, name: &str) -> bool {
        self.features.iter().any(|f| f == name)
    }
}

/// Agent permission names `PUT /api/permissions` accepts, one at a time from the Privacy page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Library,
    Feed,
    Likes,
    Download,
    Jobs,
}

impl Permission {
    pub const ALL: [Permission; 5] = [Permission::Library, Permission::Feed, Permission::Likes, Permission::Download, Permission::Jobs];
    pub fn key(self) -> &'static str {
        match self {
            Permission::Library => "library",
            Permission::Feed => "feed",
            Permission::Likes => "likes",
            Permission::Download => "download",
            Permission::Jobs => "jobs",
        }
    }
}

impl Permissions {
    pub fn get(&self, p: Permission) -> bool {
        match p {
            Permission::Library => self.library,
            Permission::Feed => self.feed,
            Permission::Likes => self.likes,
            Permission::Download => self.download,
            Permission::Jobs => self.jobs,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct HistoryEntry {
    pub id: i64,
    pub ts: f64,
    #[serde(default)]
    pub video_id: Option<String>,
    pub title: String,
    /// Every name in one line.
    #[serde(default)]
    pub artist: Option<String>,
    /// Each name; empty from a server that sends only the line.
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    pub event: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PrivateRule {
    pub id: i64,
    /// "song" | "artist" | "album"
    pub kind: String,
    pub key: String,
    #[serde(default)]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub created: Option<serde_json::Value>,
}

/// An artist picked while onboarding (`POST /api/taste/seed`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    pub artist_id: String,
    pub name: String,
    #[serde(default)]
    pub cover: Option<String>,
}

/// `GET /api/taste/suggest`: artists to pick from (artist cards), and the picks saved so far.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct TasteSuggest {
    #[serde(default)]
    pub artists: Vec<Track>,
    #[serde(default)]
    pub picked: Vec<Pick>,
}

/// `GET /api/my/playlists` row: one of the signed-in person's own playlists.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MyPlaylistRow {
    pub id: String,
    pub name: String,
    /// `None` (made here), "youtube", "spotify" or "apple".
    #[serde(default)]
    pub source: Option<String>,
    /// "ready", "importing" or "failed".
    pub state: String,
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub created: Option<f64>,
    #[serde(default)]
    pub updated: Option<f64>,
    /// Covers of its songs, at most four (`None` from 0.6.0 and older).
    #[serde(default)]
    pub covers: Option<Vec<String>>,
}

/// One song in a playlist; `id` is what `DELETE /api/playlists/{pid}/items/{id}` takes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MyPlaylistItem {
    pub id: i64,
    pub slot: f64,
    #[serde(default)]
    pub added: Option<f64>,
    pub track: Track,
}

/// `GET /api/my/playlists/{pid}`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MyPlaylist {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub source: Option<String>,
    /// The link it was imported from (Retry imports it again).
    #[serde(default)]
    pub source_url: Option<String>,
    pub state: String,
    /// "Title — Artist" of songs the import found no YouTube Music match for.
    #[serde(default)]
    pub missed: Vec<String>,
    #[serde(default)]
    pub created: Option<f64>,
    #[serde(default)]
    pub updated: Option<f64>,
    #[serde(default)]
    pub items: Vec<MyPlaylistItem>,
    /// "owner", "editor" or "viewer" on a server with sharing, and whose it is.
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub by: Option<Person>,
}

/// `POST /api/my/playlists` answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NewPlaylist {
    pub id: String,
    pub name: String,
}

/// `POST /api/my/playlists/import` answer: the playlist exists; its songs fill in over a few seconds.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ImportStarted {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub source: Option<String>,
    pub state: String,
    /// Songs the link listed (the page shows "n of total" while matching).
    #[serde(default)]
    pub total: u32,
    /// Songs were left out: Spotify shows apps without an account only the first 100, and Tapedeck takes at most 1,000.
    #[serde(default)]
    pub truncated: bool,
}

/// `POST /api/playlists/{pid}/items` answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NewItem {
    pub id: i64,
}

/// `GET /api/profile`.
#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    pub account: String,
    #[serde(default)]
    pub username: Option<String>,
    pub display_name: String,
    #[serde(default)]
    pub owner: bool,
    /// Devices signed in with the username and password (this Mac signs in by itself and isn't counted).
    #[serde(default)]
    pub devices: u32,
    pub stats: ProfileStats,
    #[serde(default)]
    pub top_artists: Vec<TopArtist>,
    #[serde(default)]
    pub top_songs: Vec<PlayedTrack>,
    /// How many playlists there are: `playlists` holds only the newest of them.
    #[serde(default)]
    pub playlist_count: u32,
    #[serde(default)]
    pub playlists: Vec<PlaylistCard>,
    #[serde(default)]
    pub recent: Vec<PlayedTrack>,
}

#[derive(Debug, Clone, Copy, Deserialize, Default)]
pub struct ProfileStats {
    #[serde(default)]
    pub minutes_week: u64,
    #[serde(default)]
    pub streak_days: u32,
    #[serde(default)]
    pub plays_week: u32,
    #[serde(default)]
    pub downloads: u32,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct TopArtist {
    pub name: String,
    #[serde(default)]
    pub artist_id: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub plays: u32,
}

/// `GET /api/recap`: a week, month or year of listening, Spotify history included.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Recap {
    #[serde(default)]
    pub period: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub plays: u32,
    #[serde(default)]
    pub songs: u32,
    #[serde(default)]
    pub artists: u32,
    #[serde(default)]
    pub minutes: u64,
    #[serde(default)]
    pub top_songs: Vec<RecapSong>,
    #[serde(default)]
    pub top_artists: Vec<TopArtist>,
    /// Every year from the first play to this one, newest first (the year menu shows when there are two).
    #[serde(default)]
    pub years: Vec<i32>,
}

/// A recap's top song: a song only Spotify's history knows has no `video_id` and nothing to play.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct RecapSong {
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub plays: u32,
}

impl RecapSong {
    /// As a track the rows can draw and play ("Lithe, Don Toliver" back into two artists).
    pub fn track(&self) -> Track {
        Track {
            video_id: self.video_id.clone(),
            title: self.title.clone().unwrap_or_default(),
            artists: self.artist.as_deref().map(|a| a.split(", ").map(str::to_owned).collect()).unwrap_or_default(),
            cover: self.cover.clone(),
            ..Default::default()
        }
    }
}

/// A song with how often (top songs) or when (recently played) it was played.
#[derive(Debug, Clone, Deserialize)]
pub struct PlayedTrack {
    #[serde(flatten)]
    pub track: Track,
    #[serde(default)]
    pub plays: u32,
    #[serde(default)]
    pub ts: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlaylistCard {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub covers: Vec<String>,
}// ---- Admin dashboard (`/api/admin/*`, owner and admins only) --------------------------------

/// What the signed-in admin may do to a user; the server decides, the page only shows or hides buttons.
#[derive(Debug, Clone, Copy, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct AdminCan {
    pub edit: bool,
    pub password: bool,
    pub role: bool,
    pub disable: bool,
    pub delete: bool,
    pub sessions: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminUser {
    /// The permanent id, for URLs (the username can change).
    pub account: String,
    pub username: Option<String>,
    pub display_name: String,
    pub avatar: Option<String>,
    /// "owner", "admin" or "person".
    pub role: String,
    pub disabled: bool,
    pub you: bool,
    pub created: Option<f64>,
    pub last_seen: Option<f64>,
    pub sessions: u32,
    /// Numbers are `None` for someone whose history only they can open.
    pub plays: Option<u64>,
    pub minutes: Option<u64>,
    pub plays_week: Option<u64>,
    pub minutes_week: Option<u64>,
    pub downloads: u64,
    pub playlists: u32,
    pub can: AdminCan,
    pub may: Option<May>,
    pub may_set: MaySet,
    pub history_encrypted: bool,
    /// On yourself only: what sets your password, run in a terminal on the server.
    pub password_command: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminSession {
    pub id: String,
    pub device: String,
    pub created: Option<f64>,
    pub last_seen: Option<f64>,
    /// The session making the request.
    pub current: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminPerson {
    pub account: String,
    pub display_name: String,
    pub avatar: Option<String>,
    /// Said of someone who is playing: nobody else sees what.
    pub history_encrypted: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminPlaying {
    pub user: AdminPerson,
    pub device: String,
    pub started: f64,
    /// The owner has hidden this song from other admins, or `user` encrypts their history (`track` is then `None`).
    pub private: bool,
    pub track: Option<Track>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminEntry {
    pub at: f64,
    pub what: String,
    pub text: String,
    pub user: Option<AdminPerson>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminActivity {
    pub activity: Vec<AdminEntry>,
    pub next: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminJob {
    pub kind: String,
    pub id: i64,
    pub label: Option<String>,
    pub status: String,
    pub total: u32,
    pub done: u32,
    pub failed: u32,
    pub error: Option<String>,
    pub created: f64,
    pub by: String,
    pub can_undo: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(default)]
pub struct AdminDisk {
    pub total: u64,
    pub free: u64,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminServer {
    pub version: String,
    pub yt_dlp: Option<String>,
    pub system: String,
    pub uptime: f64,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminStorage {
    pub library_path: Option<String>,
    pub library_disk: Option<AdminDisk>,
    pub data_disk: Option<AdminDisk>,
    pub same_disk: bool,
    pub database_bytes: Option<u64>,
    pub library_bytes: Option<u64>,
    pub library_files: Option<u64>,
    /// Downloaded songs whose file is gone.
    pub missing: Option<u64>,
    pub measuring: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(default)]
pub struct AdminCounts {
    pub songs: u64,
    pub albums: u64,
    pub artists: u64,
    pub users: u32,
    pub disabled: u32,
    pub playlists: u32,
    pub plays_day: u64,
    pub plays_week: u64,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminNavidrome {
    pub configured: bool,
    pub reachable: Option<bool>,
    pub version: Option<String>,
    pub scanning: Option<bool>,
    pub songs: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminYoutube {
    pub reachable: Option<bool>,
    pub checked: Option<f64>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(default)]
pub struct AdminJobCounts {
    pub running: u32,
    pub queued: u32,
    pub failed_day: u32,
}

/// `GET /api/admin/overview`: the dashboard's first screen in one answer.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AdminOverview {
    pub server: AdminServer,
    pub storage: AdminStorage,
    pub counts: AdminCounts,
    pub navidrome: AdminNavidrome,
    pub youtube: AdminYoutube,
    pub jobs: AdminJobCounts,
    pub now_playing: Vec<AdminPlaying>,
    pub activity: Vec<AdminEntry>,
}

// ---- Friends, shared playlists and jams (`/api/social/*`, `/api/jams`) -----------------------

#[derive(Debug, Clone, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Person {
    /// Their account on this server (people lists) or their place in a jam (`p1`).
    pub id: String,
    pub name: String,
    pub username: Option<String>,
    pub avatar: Option<String>,
    /// Jam: "host" or "guest". Shared playlist: "editor" or "viewer".
    pub role: String,
    pub connected: bool,
}

/// Someone who lets you see what they play: the song playing now, or the last one.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Friend {
    pub id: String,
    pub source: String,
    pub name: String,
    pub username: Option<String>,
    pub avatar: Option<String>,
    pub playing: bool,
    pub track: Track,
    /// Unix seconds: when it started, or was last played.
    pub at: f64,
    /// A code to join the jam they invited you to.
    pub invite: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(default)]
pub struct Sharing {
    pub server: bool,
    pub backrooms: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Friends {
    pub friends: Vec<Friend>,
    pub sharing: Sharing,
    /// Other accounts on this server.
    pub people: u32,
    /// "ok", "not_linked", "in_app", "unsupported" or "unreachable".
    pub backrooms: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct ShareLink {
    pub code: String,
    /// Added to the server's address.
    pub path: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct ShareAbroad {
    pub state: String,
    pub url: Option<String>,
}

/// How one of your playlists is shared.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Share {
    pub link: Option<ShareLink>,
    pub invite: Option<ShareLink>,
    pub people: Vec<Person>,
    pub backrooms: ShareAbroad,
    /// Songs your privacy rules hide: nobody else gets them.
    pub left_out: u32,
}

/// A playlist someone shared, behind its code.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct SharedList {
    pub code: String,
    pub playlist_id: Option<String>,
    pub name: String,
    pub by: Person,
    pub role: String,
    pub mine: bool,
    pub joined: bool,
    pub tracks: Vec<Track>,
    pub source: String,
}

/// A row of the playlists others share with you.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct WithMe {
    pub id: Option<String>,
    pub code: Option<String>,
    pub name: String,
    pub count: u32,
    pub by: Person,
    pub role: String,
    pub covers: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct JamItem {
    pub id: i64,
    pub track: Track,
    /// `None`: Autoplay added it.
    pub added_by: Option<Person>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct JamInvite {
    pub code: String,
    pub path: String,
    pub url: Option<String>,
}

/// A jam as its server sees it: everyone plays song `index` at the same second.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct JamState {
    pub id: String,
    pub rev: i64,
    /// "live" or "ended", and then why.
    pub state: String,
    pub reason: Option<String>,
    pub name: String,
    /// `None` before the host's server has let you in, and once it has put you out.
    pub me: Option<String>,
    pub role: String,
    pub can_control: bool,
    pub guest_control: bool,
    pub people: Vec<Person>,
    pub queue: Vec<JamItem>,
    /// -1 with an empty queue.
    pub index: i64,
    pub paused: bool,
    /// Where the song is at `server_now_ms`.
    pub position_ms: f64,
    pub server_now_ms: f64,
    pub host_away: bool,
    pub invite: Option<JamInvite>,
    /// Only in the answer to starting one: songs your privacy rules kept out.
    pub left_out: u32,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct JamCall {
    pub code: String,
    pub name: String,
    pub host: Person,
    pub people: u32,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Jams {
    pub jam: Option<JamState>,
    pub invites: Vec<JamCall>,
}

// ---- Aurral client upgrades: Taste Exclusions/Blocklist, Editable Flows, Song Bridge --------

/// `GET/POST/DELETE /api/taste/exclusions`: exclude a track or playlist from taste profile calculations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TasteExclusion {
    pub id: Option<i64>,
    /// `"track"` | `"playlist"`
    pub kind: String,
    pub target_id: String,
    pub created: Option<f64>,
}

/// `GET/POST/DELETE /api/taste/blocklist`: block an artist or genre from recommendations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TasteBlockItem {
    pub id: Option<i64>,
    /// `"artist"` | `"genre"`
    pub kind: String,
    pub key: String,
    pub label: String,
    pub created: Option<f64>,
}

/// Relative mix weights for an editable Flow (`lib/flows.ts` `FlowMix`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowMixWeights {
    pub discover: f32,
    pub mix: f32,
    pub trending: f32,
    pub focus: f32,
    #[serde(alias = "newReleases")]
    pub new_releases: f32,
    pub favorites: f32,
}

impl Default for FlowMixWeights {
    fn default() -> Self {
        Self {
            discover: 34.0,
            mix: 33.0,
            trending: 33.0,
            focus: 0.0,
            new_releases: 0.0,
            favorites: 0.0,
        }
    }
}

/// Editable Flow recipe (`POST /api/flows`, `PUT /api/flows/{id}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowRecipe {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    pub size: u32,
    pub mix: FlowMixWeights,
    pub genres: Vec<String>,
    pub artists: Vec<String>,
    #[serde(alias = "excludeArtists")]
    pub exclude_artists: Vec<String>,
    #[serde(alias = "yearFrom")]
    pub year_from: Option<i32>,
    #[serde(alias = "yearTo")]
    pub year_to: Option<i32>,
    #[serde(alias = "scheduleDays")]
    pub schedule_days: Vec<u8>,
    #[serde(alias = "scheduleTime")]
    pub schedule_time: Option<String>,
}

impl Default for FlowRecipe {
    fn default() -> Self {
        Self {
            id: None,
            name: String::new(),
            description: None,
            template: None,
            size: 30,
            mix: FlowMixWeights::default(),
            genres: Vec::new(),
            artists: Vec::new(),
            exclude_artists: Vec::new(),
            year_from: None,
            year_to: None,
            schedule_days: Vec::new(),
            schedule_time: None,
        }
    }
}

/// Summary row in `GET /api/flows`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FlowSummary {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub template: Option<String>,
    pub count: u32,
    pub covers: Vec<String>,
    #[serde(alias = "refreshedAt")]
    pub refreshed_at: Option<f64>,
    pub recipe: Option<FlowRecipe>,
}

/// One track inside a Flow, with an optional human-readable explanation (`reason`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FlowTrack {
    #[serde(flatten)]
    pub track: Track,
    pub reason: Option<String>,
    pub source: Option<String>,
}

/// Full Flow payload (`GET/POST/PUT /api/flows/{id}`, `POST /api/flows/{id}/refresh`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FlowDetail {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub recipe: FlowRecipe,
    pub tracks: Vec<FlowTrack>,
    #[serde(alias = "refreshedAt")]
    pub refreshed_at: Option<f64>,
}

/// A starter template returned alongside flows for one-click Flow creation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FlowTemplate {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub recipe: FlowRecipe,
}

/// Response for `GET /api/flows` (supports both `{ flows, templates }` and bare `[FlowSummary]`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlowsResponse {
    pub flows: Vec<FlowSummary>,
    pub templates: Vec<FlowTemplate>,
}

/// Request payload for `POST /api/bridge`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BridgeRequest {
    pub from_id: String,
    pub to_id: String,
    pub length: u8,
    #[serde(default)]
    pub avoid: Vec<String>,
}

/// Result of `POST /api/bridge`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BridgeResult {
    pub tracks: Vec<Track>,
    pub from: Option<Track>,
    pub to: Option<Track>,
    pub source: Option<String>,
}
