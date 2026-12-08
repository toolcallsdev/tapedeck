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
}

impl Track {
    pub fn artist_line(&self) -> String {
        self.artists.join(", ")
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

#[derive(Debug, Clone, Deserialize)]
pub struct Feed {
    pub generated: f64,
    #[serde(default)]
    pub cold_start: bool,
    pub shelves: Vec<Shelf>,
}

#[derive(Debug, Clone, Deserialize)]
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
    #[serde(default)]
    pub failed: u32,
    #[serde(default)]
    pub created: Option<String>,
    #[serde(default)]
    pub finished: Option<String>,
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

#[derive(Debug, Clone, Deserialize)]
pub struct WhoAmI {
    pub scope: String,
    pub account: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub permissions: Permissions,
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
}

/// `GET /api/health`: answers without a token, so the login screen can check an address.
#[derive(Debug, Clone, Deserialize)]
pub struct Health {
    pub ok: bool,
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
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
    #[serde(default)]
    pub artist: Option<String>,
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

/// `POST /api/my/playlists/import`: the playlist was read and is filling in the background.
#[derive(Debug, Clone, Deserialize)]
pub struct ImportStarted {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub truncated: bool,
}

/// `GET /api/my/playlists/{id}`: one of Tapedeck's own playlists. `state`: "importing", "ready" or "failed".
#[derive(Debug, Clone, Deserialize)]
pub struct MyPlaylist {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub state: String,
    /// Songs the import couldn't find in the catalog ("Title — Artist").
    #[serde(default)]
    pub missed: Vec<String>,
    #[serde(default)]
    pub items: Vec<PlaylistEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlaylistEntry {
    pub id: i64,
    pub track: Track,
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

#[derive(Debug, Clone, Deserialize)]
pub struct TopArtist {
    pub name: String,
    #[serde(default)]
    pub artist_id: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub plays: u32,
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
}
