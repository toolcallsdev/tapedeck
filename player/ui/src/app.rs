//! App state, messages and update logic. Views live in `view/`; nothing here
//! depends on how a screen looks beyond the fixed row heights lists scroll by.

use crate::covers::{self, Covers, Key, PX_LARGE, PX_SHELF, PX_SMALL, PX_TINT};
use crate::onboard::THIS;
use crate::palette::{self, Action, Filter, PItem, YtLink};
use crate::sleep::{Sleep, Step, Timer};
use crate::theme::{self as th, motion};
use iced::keyboard::{self, Key as K, Modifiers, key::Named};
use iced::widget::{Id, operation, scrollable};
use iced::{Color, Event, Point, Size, Subscription, Task, window};
use lru::LruCache;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::time::{Duration, Instant, SystemTime};
use tapedeck_core::queue::Effect;
use tapedeck_core::{
    Album, Artist, AudioBackend, BridgeResult, Client, DownloadItem, Feed, FlowDetail, FlowRecipe, FlowSummary,
    FlowTemplate, FlowsResponse, Health, HistoryEntry, ImportJob, ImportStarted, Job, Kind, Lyrics, MyPlaylist,
    MyPlaylistRow, NewPlaylist, PairLoginCode, Permission, Permissions, Playlist, PrivacySettings, PrivateRule,
    ProxyInfo, ProxyTestResult, Queue, Repeat, ResetTasteResult, SearchAll, SmartRepeatPlan, SmartRepeatScheduler,
    SpotifyImport, Status, TasteBlockItem, TasteExclusion, Track, WhoAmI, YoutubeReach,
};

/// Server address + token, kept by the platform (Keychain on desktop, localStorage on web).
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub base: String,
    pub token: String,
}

/// A pairing code on System: the link its QR code holds (`tapedeck://pair-login?server=…&code=…`, never a token), the
/// code as text for typing, and when it runs out (Unix seconds).
pub(crate) struct Pairing {
    pub(crate) code: String,
    pub(crate) qr: iced::widget::qr_code::Data,
    pub(crate) ends: f64,
}

impl Pairing {
    pub(crate) fn new(server: &str, p: PairLoginCode, now: f64) -> Option<Self> {
        let link = tapedeck_core::backrooms::pair_login_link(server, &p.code);
        let qr = iced::widget::qr_code::Data::new(link.as_bytes()).ok()?;
        Some(Self { code: p.code, qr, ends: now + p.expires_in as f64 })
    }

    /// Whole seconds left, 0 once it has run out.
    pub(crate) fn left(&self, now: f64) -> u64 {
        (self.ends - now).max(0.0).ceil() as u64
    }

    /// "ABCD-EFGH-JKMN": easier to read and type than 12 letters in a row.
    pub(crate) fn shown(&self) -> String {
        self.code.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join("-")
    }
}

pub trait SessionStore {
    fn load(&self) -> Option<Session>;
    fn save(&self, s: &Session);
    fn clear(&self);
    /// The volume (0..1) the user last set; `None` the first time.
    fn volume(&self) -> Option<f32> {
        None
    }
    fn save_volume(&self, _: f32) {}
    /// The repeat mode the user last picked (Off the first time).
    fn repeat(&self) -> Repeat {
        Repeat::Off
    }
    fn save_repeat(&self, _: Repeat) {}
    /// The speaker the user picked last (`None`: the system default).
    fn output_device(&self) -> Option<String> {
        None
    }
    fn save_output_device(&self, _: Option<&str>) {}
    /// Whether the keyboard shortcuts tip was shown already (it is shown once, ever).
    fn shortcuts_shown(&self) -> bool {
        false
    }
    fn save_shortcuts_shown(&self) {}
    /// Whether search includes user-uploaded YouTube video songs alongside official songs.
    fn include_videos(&self) -> bool {
        false
    }
    fn save_include_videos(&self, _: bool) {}
    /// How fast books play (1.0 the first time).
    fn book_speed(&self) -> Option<f32> {
        None
    }
    fn save_book_speed(&self, _: f32) {}
    /// Whether Autoplay goes on when the queue ends (it does the first time).
    fn autoplay(&self) -> bool {
        true
    }
    fn save_autoplay(&self, _: bool) {}
    /// Whether headphones with Spatial Audio may use it.
    fn spatial(&self) -> bool {
        false
    }
    fn save_spatial(&self, _: bool) {}
    /// Whether low-memory mode is enabled (smaller cover LRU cache, calmer visuals, audio tap off).
    fn low_memory(&self) -> bool {
        false
    }
    fn save_low_memory(&self, _: bool) {}
    /// Whether the floating mini-player mode is active (`false` by default).
    fn mini_player(&self) -> bool {
        false
    }
    fn save_mini_player(&self, _: bool) {}
}

/// The login form checks the address this long after typing stops.
const HEALTH_AFTER: Duration = Duration::from_millis(600);

/// The server refuses a larger profile picture.
const AVATAR_MAX: usize = 10 * 1024 * 1024;

/// First-run volume: half, never full blast.
const DEFAULT_VOLUME: f32 = 0.5;
/// A volume change is saved once it has settled this long (a drag writes once).
const VOLUME_SAVE_AFTER: Duration = Duration::from_millis(400);
/// Untimed or missing lyrics are asked for once more after this wait (or when Now Playing opens, if sooner).
const LYRICS_RETRY_AFTER: Duration = Duration::from_secs(25);

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Login,
    Discover,
    Search,
    Album(String),
    Artist(String),
    Playlist(String),
    /// One of Tapedeck's own playlists (`/api/my/playlists/{id}`).
    MyPlaylist(String),
    /// An audiobook, and a podcast with its episodes, from the person's Audiobookshelf.
    Book(String),
    Podcast(String),
    /// The downloaded songs.
    Library,
    /// Your Library as a page (the phone layout, which has no sidebar).
    Collection,
    Likes,
    History,
    Activity,
    /// Everything a person can set, in one place.
    Settings,
    /// The songs this person asked not to be recommended.
    TurnedDown,
    /// What is hidden from AI agents and what they may do (opened from Settings).
    Privacy,
    /// The server's own page, for one that has no admin pages yet.
    System,
    /// Friends as a page, in a window too narrow for the right panel.
    Friends,
    /// A playlist someone shared, by its code.
    SharedList(String),
    /// The admin dashboard: users, activity, how the server is doing.
    Admin,
    /// "Bring your library": import an account export from Spotify, Apple Music or YouTube Music.
    Import,
    Queue,
    NowPlaying,
    /// One shelf of Home as a page of songs (a mix, "Because you played …").
    Shelf(String),
    /// Your Profile page (the account menu's first row).
    Profile,
}

/// Flows sub-route state exposed for Stage 2 UI (kept separate from `Route` because `view/mod.rs`
/// exhaustively matches `Route` and belongs exclusively to Stage 2 UI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowRoute {
    List,
    Detail(String),
}

#[derive(Debug, Clone, Default)]
pub enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Load<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(t) => Some(t),
            _ => None,
        }
    }
}

/// What the pointer is over, for rows that show actions on hover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hover {
    Quick(usize),
    Column(usize),
    Queue(usize),
    Row(usize),
    /// Part `.1` of the artist · album line under the playing song's title, on surface `.0` (the wide Now
    /// Playing column, the phone-width player, the side column and the capsule are each their own).
    Sub(u8, usize),
    /// A chapter or an episode, by the surface that lists it (see `view::books`) and its place there.
    Chapter(u8, usize),
    /// The profile picture on Profile (it offers to change it).
    Avatar,
}

/// A floating menu: a list row's "more" menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Row(usize),
    /// A Quick picks row's "more" sheet on the narrow layout: shelf, item.
    Shelf(usize, usize),
    /// A list row's "Add to playlist" menu: "New playlist", then each playlist.
    AddTo(usize),
    /// A Quick picks row's "Add to playlist" menu: shelf, item.
    ShelfAddTo(usize, usize),
    /// The playing song's "Add to playlist" menu, by where its + button is (see [`NowPlace`]).
    NowAddTo(NowPlace),
    /// Profile's month menu (this year's months) and year menu (when there are two years of plays).
    ProfileMonths,
    ProfileYears,
    /// The + of Your Library: New playlist, Import from a link, Bring your library.
    Create,
    /// The ⋯ of a page's controls (album, playlist, artist).
    Page,
}

/// What the right side of the window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightPanel {
    Queue,
    NowPlaying,
    /// What friends listen to, and jams.
    Friends,
}

/// Your Library's filter chips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideFilter {
    All,
    Playlists,
    Books,
    Podcasts,
    Albums,
    Artists,
}

impl SideFilter {
    pub fn label(self) -> &'static str {
        match self {
            SideFilter::All => "All",
            SideFilter::Playlists => "Playlists",
            SideFilter::Books => "Audiobooks",
            SideFilter::Podcasts => "Podcasts",
            SideFilter::Albums => "Albums",
            SideFilter::Artists => "Artists",
        }
    }
}

/// Where a + button for the playing song sits, so only that one opens its menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NowPlace {
    Column,
    Capsule,
    Page,
}

impl Menu {
    /// The menu belongs to list row `i` (its "more" button stays lit).
    pub fn on_row(self, i: usize) -> bool {
        matches!(self, Menu::Row(j) | Menu::AddTo(j) if j == i)
    }
}

/// What a row menu can do with its song.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAct {
    PlayNext,
    AddToQueue,
    Radio,
    GoAlbum,
    GoArtist,
    Hide,
    /// Undo the download job that wrote this library song (owner only).
    Undo(i64),
    /// Copy a link friends can open without Tapedeck.
    CopyLink,
    /// "Don't recommend this".
    NotForMe,
    /// Open the "Add to playlist" menu for this row.
    AddTo,
    /// Take this row out of the open playlist.
    Remove,
}

/// A picture as plain pixels, on its way to the clipboard.
#[derive(PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}x{})", self.width, self.height)
    }
}

/// The question before the listening history is locked or opened.
#[derive(Default)]
pub struct LockForm {
    pub on: bool,
    pub password: String,
    pub busy: bool,
    pub error: Option<String>,
}

/// One line of the History list: a day label, or entry `.0` of the loaded history.
#[derive(Debug, Clone, PartialEq)]
pub enum HRow {
    Day(String),
    Entry(usize),
}

/// Full-screen player's right side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NpTab {
    #[default]
    Lyrics,
    UpNext,
}

/// A Queue row being dragged: where it came from, where the pointer grabbed it,
/// and the pointer's y in list coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    pub from: usize,
    pub grab: f32,
    pub y: f32,
}

#[derive(Debug, Clone)]
pub enum Message {
    PairInput(PairCode),
    ConnectBackrooms,
    PauseSharing,
    DisconnectBackrooms,
    /// The answer to "share your Backrooms link with this server?" on the Profile page.
    ShareWithServer(bool),
    LeaveFollow,
    // Session
    LoginField(LoginField, String),
    LoginSubmit,
    LoginDone(Result<Session, String>),
    /// Check the typed address if no newer keystroke came (`.0` is the check's number).
    CheckHealth(u64),
    /// `GET /api/health` on the typed address answered.
    LoginHealth(u64, Result<Health, String>),
    SignOut,
    /// Open or close the account menu (top-bar button).
    AccountMenu(bool),
    /// Open or close the in-app desktop menu (Windows top-bar button).
    DesktopMenu(bool),
    /// An action chosen from the in-app desktop menu; `tapedeck-desktop` handles it.
    DesktopAction(DesktopAction),
    /// The first-run tour: start at the first stop, go to the next one, or end (Skip / Done).
    TourStart,
    TourNext,
    TourEnd,
    WhoAmILoaded(u64, Result<WhoAmI, String>),
    // Navigation and data
    Go(Route),
    Back,
    Forward,
    FeedLoaded(u64, u64, Result<Feed, String>),
    RefreshFeed,
    SearchInput(String),
    SearchSource(palette::SearchSource),
    SetIncludeVideos(bool),
    SetSpatial(bool),
    /// Window visibility changed (`true` = visible, `false` = hidden, minimized, or occluded).
    VisibilityChanged(bool),
    /// OS Reduce Motion accessibility preference changed.
    ReduceMotionChanged(bool),
    /// Toggle low-memory mode (fewer cached covers, calmer visuals, audio tap disabled).
    SetLowMemory(bool),
    SearchFire(u64, String, Option<&'static str>, &'static str, bool),
    SearchDone(u64, Result<SearchAll, String>),
    AlbumLoaded(u64, Result<Album, String>),
    ArtistLoaded(u64, Result<Artist, String>),
    PlaylistLoaded(u64, Result<Playlist, String>),
    LibraryLoaded(u64, Result<Vec<Track>, String>),
    LikesLoaded(u64, Result<Vec<Track>, String>),
    LyricsLoaded(String, Result<Option<Lyrics>, String>),
    /// The wait before asking once more for a song's untimed or missing lyrics is over.
    LyricsRetry(String),
    CoverLoaded(Key, Result<iced::widget::image::Handle, String>),
    CoversBatchLoaded(u64, Vec<(Key, Result<iced::widget::image::Handle, String>)>),
    TintLoaded(String, Result<Option<(Color, Color)>, String>),
    // Playback
    PlayList(Vec<Track>, usize),
    /// Put these songs right after the playing one, in this order (album / playlist "Play next").
    PlayNextAll(Vec<Track>),
    /// Play row `.0` of the list screen and queue the rest of it.
    PlayRow(usize),
    /// Play item `.1` of feed shelf `.0` and queue the rest of the shelf.
    PlayShelf(usize, usize),
    /// An empty page's button: play the first Discover shelf with a few songs in it.
    PlayMix,
    Enqueue(Track, bool),
    QueueJump(usize),
    QueueMove(usize, usize),
    QueueRemove(usize),
    QueueClear,
    Autoplay(bool),
    Next,
    Prev,
    TogglePlay,
    /// The system asked for quiet (one AirPod out, a headphone's pause button): in a jam only this app stops.
    Pause,
    Seek(f64),
    /// The seek rail moved: show this position until it is let go.
    SeekDrag(f64),
    /// The seek rail was let go: seek to where it was dragged.
    SeekRelease,
    Volume(f32),
    /// Open or close the speaker menu beside the volume.
    SpeakerMenu(bool),
    /// Play on this speaker (`None`: the system default), and remember it.
    PickSpeaker(Option<String>),
    /// Start a sleep timer, or turn it off.
    SleepTimer(Option<Sleep>),
    /// Open or close the sleep timer menu beside the repeat button.
    SleepMenu(bool),
    /// The repeat button: Off, then All, then One, then Off again. The choice is saved.
    CycleRepeat,
    /// Copy the song's (album's, playlist's) link and title.
    CopyLink(Track),
    /// Put this on the clipboard.
    CopyText(String),
    /// Save the volume if no change came after change number `.0`.
    SaveVolume(u64),
    ToggleMute,
    Like(Track),
    /// The server's answer to a play, finish or skip.
    Reported(u64, Result<(), String>),
    /// What the server said to a like (`true`) or an unlike, tagged with the session.
    LikeSaved(u64, Box<Track>, bool, Result<(), String>),
    Download(DownloadItem, String),
    /// Download several items as one job ("Download all" on Likes).
    DownloadMany(Vec<DownloadItem>, String),
    Downloaded(Result<tapedeck_core::Job, String>),
    Radio(String),
    /// Tagged with the `play_seq` it was asked at.
    RadioLoaded(u64, Result<Vec<Track>, String>),
    Hide(Track),
    /// The server's answer to `Hide`: what is hidden now, or why it isn't.
    Hidden(Result<String, String>),
    AutoplayLoaded(u64, u64, Result<Vec<Track>, String>),
    Tick(Instant),
    Frame(Instant),
    // Chrome
    Resized(Size),
    /// Show or hide the right panel (⌘\\).
    ToggleColumn,
    /// Open the right panel on this; pressed again, close it. Too narrow for it, the page opens instead.
    ShowRight(RightPanel),
    /// Fold Your Library to its covers, or open it.
    ToggleRail,
    SideFilter(SideFilter),
    /// Typing in the top bar's search field opens the Search page and searches as you type.
    TopSearch(String),
    TopSearchSubmit,
    /// A click anywhere in the search field puts the cursor in it.
    TopSearchFocus,
    /// Your Library scrolled: load the covers now in view.
    SideScrolled(scrollable::Viewport),
    /// Shuffle what comes next, or put it back in order.
    ShuffleQueue,
    /// The empty top bar was pressed (moves the window) or double-clicked (zooms it).
    WindowDrag,
    WindowZoom,
    /// Play shelf `.0` of Home from the top, or pause and resume it while it plays.
    PlayMixCard(usize),
    /// Open the Wrapped story at card `.0`, or close it; step through it; save the card as a picture.
    Story(Option<usize>),
    StoryStep(i32),
    StorySave,
    StoryShot(window::Screenshot),
    StorySaved(Result<std::path::PathBuf, String>),
    /// The big play button of a page: play it from the top, or pause and resume it while it plays.
    PagePlay,
    Hover(Hover),
    Unhover(Hover),
    DiscoverScrolled(scrollable::Viewport),
    ListScrolled(scrollable::Viewport),
    Focus(Option<(usize, usize)>),
    NowPlayingTab(NpTab),
    QueueFocus(Option<usize>),
    DragStart(usize, f32),
    DragMove(Point),
    /// Move the dragged row by this many px (keyboard-free staging in the dev harness).
    DragBy(f32),
    DragEnd,
    // Command pane
    CommandPalette(bool),
    PaletteFilter(Filter),
    PaletteSelect(usize),
    PaletteAction(usize),
    PaletteRun,
    /// ↵ in the pane: runs the selected row once it belongs to what is typed.
    PaletteSubmit,
    PastePrompt,
    Pasted(Option<String>),
    SpotifyLoaded(String, Result<SpotifyImport, String>),
    /// The song behind a pasted YouTube Music link, tagged with the `play_seq` it was asked at.
    LinkTrack(u64, Result<Track, String>),
    Key(keyboard::Event, bool),
    ToastExpired(u64),
    /// The × on an error toast.
    ToastClose,
    /// Load the playing song again after its audio failed.
    RetryPlay,
    // Offline
    /// Once a second while the server is unreachable: run the health check when it is due.
    OfflineTick(Instant),
    /// "Retry now" on the offline banner.
    RetryNow,
    HealthChecked(Result<Health, String>),
    /// Does the server still answer by itself? Asked when a proxy in front of it may have answered for it (the session).
    StillThere(u64, bool),
    // List pages
    OpenMenu(Option<Menu>),
    RowAction(usize, RowAct),
    /// A row menu action on item `.1` of feed shelf `.0` (narrow Quick picks).
    ShelfAction(usize, usize, RowAct),
    /// A right press on a cover card: its menu, opened at that spot. `None` closes it.
    CardMenu(Option<Box<(Track, iced::Point)>>),
    CardAction(RowAct),
    /// Keep this song out of everything the app suggests, and take that back.
    NotForMe(Box<Track>),
    NotForMeUndo,
    /// What the server said to turning a song down, or to taking that back (`true`: to liked).
    TurnedDown(u64, Box<Track>, Result<(), String>),
    TakenBack(u64, Box<Track>, bool, Result<(), String>),
    /// Settings: keep this computer awake while phones play from it (the desktop shell does it).
    SetKeepOn(bool),
    /// The sign-in form: run the server on this computer after all (the desktop shell shows its first screen).
    SetUpHere,
    /// The songs turned down, for Settings and their own page.
    TurnedDownLoaded(u64, Result<Vec<tapedeck_core::TurnedDown>, String>),
    /// Recommend this one again.
    TakeBack(Box<Track>),
    /// Settings: lock (`true`) or open the listening history: asks for the password. `None` closes the question.
    LockAsk(Option<bool>),
    LockTyped(crate::admin::Secret),
    LockGo,
    LockDone(u64, bool, Result<u64, String>),
    /// The story's card, for the desktop shell: put it on the clipboard and open the Backrooms.
    StoryShare,
    StoryToBackrooms(std::sync::Arc<Picture>),
    UndoJob(i64),
    Undone(Result<u64, String>),
    /// The Library filter field changed.
    LibraryFilter(String),
    // History
    HistoryLoaded(u64, Result<Vec<HistoryEntry>, String>),
    /// Play history entry `.0`.
    PlayHistory(usize),
    /// Remove one history entry (`DELETE /api/history/{id}`).
    HistoryRemove(i64),
    /// "Clear history": the first press asks, the second clears.
    HistoryClear,
    HistoryChanged(Result<(), String>),
    // Activity
    JobsLoaded(u64, Result<Vec<Job>, String>),
    /// Reload the jobs (every 2 s while one is queued or running).
    JobsPoll(Instant),
    // Privacy
    PermissionsLoaded(u64, Result<Permissions, String>),
    RulesLoaded(u64, Result<Vec<PrivateRule>, String>),
    /// Turn one agent permission on or off (`PUT /api/permissions` with that key only).
    SetPermission(Permission, bool),
    /// Which jobs an agent may undo: "off", "own" or "all".
    SetUndo(&'static str),
    PermissionsSaved(Result<Permissions, String>),
    RemoveRule(i64),
    RuleRemoved(Result<(), String>),
    /// A hide-from-agents rule was added: reload the rules if Privacy shows them.
    RulesReload,
    PrivacySettingsLoaded(u64, Result<PrivacySettings, String>),
    SetVisitorReporting(bool),
    ResetVisitorId,
    PrivacySettingsSaved(u64, bool, Option<bool>, Result<PrivacySettings, String>),
    ExportData,
    DataExported(u64, Result<String, String>),
    ResetTaste,
    TasteReset(u64, Result<ResetTasteResult, String>),
    // System
    StatusLoaded(u64, Result<Status, String>),
    /// "Check now": ask the server to try YouTube's audio again (`POST /api/check-stream`).
    CheckStream,
    StreamChecked(Result<YoutubeReach, String>),
    ProxyLoaded(u64, Result<ProxyInfo, String>),
    ProxyInput(String),
    TestProxy,
    ProxyTested(u64, Result<ProxyTestResult, String>),
    SaveProxy,
    ClearProxy,
    ProxySaved(u64, Result<ProxyInfo, String>),
    /// "Pair a phone": ask the server for a one-time code (`POST /api/pair`) and show it as a QR code.
    PairPhone,
    PairMade(u64, Result<PairLoginCode, String>),
    /// Once a second while a pairing code shows: its countdown, and dropping it when it runs out.
    PairTick,
    /// Drop Likes rows whose fade-out has finished.
    LikesPrune,
    /// Friends, shared playlists and jams.
    Social(Box<crate::social::Msg>),
    /// Audiobooks and podcasts.
    Books(Box<crate::books::Msg>),
    /// Something on the admin dashboard.
    Admin(Box<crate::admin::Msg>),
    /// The onboarding (steps 3 to 6, and a replay from Profile).
    Onboard(crate::onboard::Msg),
    // Profile
    ProfileLoaded(u64, Result<tapedeck_core::Profile, String>),
    /// Profile's period: "week", a month ("2026-12") or a year ("2026").
    ProfilePeriod(String),
    /// Session, the period asked for, and its recap.
    RecapLoaded(u64, String, Result<tapedeck_core::Recap, String>),
    /// Edit profile: `Some` starts or types the display name, `None` cancels.
    EditName(Option<String>),
    SaveName,
    NameSaved(u64, Result<String, String>),
    /// Choose a profile picture (the desktop shell opens the file picker), send it, or take it away.
    AvatarChoose,
    AvatarPath(std::path::PathBuf),
    AvatarRemove,
    AvatarSaved(u64, Result<Option<String>, String>),
    // Tapedeck's own playlists
    /// `.0` is the fetch's number (`PlSync`): an answer to an older fetch is dropped.
    MyPlaylistsLoaded(u64, Result<Vec<MyPlaylistRow>, String>),
    MyPlaylistLoaded(String, u64, Result<MyPlaylist, String>),
    /// Every 1.5 s while an import runs: reload the list, and the open playlist.
    PlaylistPoll(Instant),
    /// Make "New playlist" (with this song in it), then open it with its name selected.
    NewPlaylist(Option<Track>),
    PlaylistCreated(u64, Option<Track>, Result<NewPlaylist, String>),
    /// Open the new playlist; `.2` is why its song could not be added.
    OpenNewPlaylist(u64, String, Option<String>),
    RenameStart,
    RenameInput(String),
    RenameSubmit,
    Renamed(Result<(), String>),
    /// The first press asks, the second deletes the open playlist.
    /// Delete: the first press asks ("Delete playlist?  Cancel  Delete"); asking again deletes (the keyboard's way).
    DeletePlaylist,
    DeleteCancel,
    /// The red Delete pressed (true) or let go (false): held for `motion::HOLD_DELETE` it deletes.
    DeleteHold(bool),
    DeleteHoldDone(u64),
    /// Undo within `motion::UNDO_STAY` brings the playlist back; after it the server deletes it.
    DeleteUndo,
    DeleteCommit(String),
    PlaylistDeleted(String, String, Result<(), String>),
    /// Show or hide the songs an import could not find.
    ToggleMissed,
    /// Import a pasted link as a playlist; `.1` is a failed playlist to fill up instead (Retry).
    ImportLink(String, Option<String>),
    /// The session, link, the failed playlist it was to fill up, and the answer.
    Imported(u64, String, Option<String>, Result<ImportStarted, String>),
    /// The sidebar's "Import from a link": the command pane with the clipboard in it.
    ImportPrompt,
    /// Append a song to playlist `.0`.
    AddToPlaylist(String, Track),
    /// Which playlists already hold this song (video id), for the picker's ticks.
    PickerHas(String, Result<Vec<String>, String>),
    /// A ticked playlist was picked: the song is already in it.
    AlreadyIn(String),
    AddedToPlaylist(String, String, Result<(), String>),
    /// Take item `.0` (`MyPlaylistItem::id`) out of the open playlist.
    RemoveFromPlaylist(i64),
    RemovedFromPlaylist(Result<(), String>),
    /// Play the open playlist in a random order.
    Shuffle,
    Ignore,
    /// Bring your library: open the file-or-folder picker (the desktop shell handles it).
    ImportChoose,
    /// A chosen or dropped export to read and send.
    ImportPath(std::path::PathBuf),
    /// A file dropped on the window (one message per file).
    FileDropped(std::path::PathBuf),
    /// The drop has settled: send everything dropped together as one import.
    DropsSettled,
    /// An upload's answer, tagged with the session it was sent in (an answer after a sign-out is dropped), and the
    /// files it left out.
    /// An error is `(from the server, text)`: only the server's answers can mean "signed out".
    ImportSent(u64, Result<(Box<ImportJob>, Vec<String>), (bool, String)>),
    /// Progress, tagged with the session it was asked in (an answer after a sign-out is dropped).
    ImportLoaded(u64, Result<Option<Box<ImportJob>>, String>),
    ImportPoll(Instant),
    /// Open a web page in the browser (the desktop shell handles it).
    OpenLink(&'static str),
    // ---- Aurral client core upgrades (wired for Stage 2 UI) --------------------------------
    /// Toggle Smart Repeat ("Infinite Jukebox") beat-jumping for the current song.
    ToggleSmartRepeat,
    /// Server answer for `GET /api/track/{id}/smart-repeat`.
    SmartRepeatLoaded(u64, String, Result<SmartRepeatPlan, String>),
    /// Track multi-select on any list screen (`toggle`: Cmd/Ctrl-click, `range`: Shift-click).
    SelectTrack { index: usize, toggle: bool, range: bool },
    ClearSelection,
    SelectionPlayNext,
    SelectionAddToQueue,
    SelectionAddToPlaylist(String),
    SelectionRemoveFromPlaylist,
    SelectionBatchDone(u64, Option<String>, Result<String, String>),
    /// Floating mini-player toggle.
    ToggleMiniPlayer,
    SetMiniPlayer(bool),
    /// Taste Exclusions & Blocklist.
    LoadTasteControls,
    TasteExclusionsLoaded(u64, Result<Vec<TasteExclusion>, String>),
    TasteBlocklistLoaded(u64, Result<Vec<TasteBlockItem>, String>),
    ToggleTrackTasteExclusion(String),
    TogglePlaylistTasteExclusion(String),
    TasteExclusionChanged(u64, String, String, bool, Result<(), String>),
    BlockArtist { key: String, label: String },
    UnblockArtist(String),
    BlockGenre { key: String, label: String },
    UnblockGenre(String),
    TasteBlocklistChanged(u64, String, String, String, bool, Result<(), String>),
    /// Editable Flows.
    OpenFlows,
    OpenFlow(String),
    CloseFlows,
    LoadFlows,
    FlowsLoaded(u64, Result<FlowsResponse, String>),
    FlowLoaded(u64, String, Result<FlowDetail, String>),
    CreateFlowFromTemplate(String),
    SaveFlow(FlowRecipe),
    FlowSaved(u64, Result<FlowDetail, String>),
    RefreshFlow(String),
    SnapshotFlowToPlaylist(String),
    FlowSnapshotted(u64, Result<NewPlaylist, String>),
    DeleteFlow(String),
    FlowDeleted(u64, String, Result<(), String>),
    /// Bridge Two Songs.
    OpenBridge,
    CloseBridge,
    BridgeSearchSeeds(String),
    BridgeSeedsLoaded(u64, Result<Vec<Track>, String>),
    BridgeSetFrom(Track),
    BridgeSetTo(Track),
    BridgeSetLength(u8),
    BridgeGenerate,
    BridgeTryAnother,
    BridgeLoaded(u64, Result<BridgeResult, String>),
    BridgePlay,
    BridgeSavePlaylist(String),
    BridgePlaylistSaved(u64, Result<NewPlaylist, String>),
    /// Discover "Start with a song": play immediately and queue radio/similar tracks.
    StartWithSong(Track),
    StartWithSongRadioLoaded(u64, String, Result<Vec<Track>, String>),
}

#[derive(Debug, Clone, Copy)]
pub enum LoginField {
    Base,
    Username,
    Password,
}

/// Adaptive frame-time thresholds (after BloodyTube's `Record.keep_pace`).
pub(crate) const PACE_LATE_S: f32 = 0.022;
pub(crate) const PACE_TIMELY_S: f32 = 0.014;
pub(crate) const PACE_DEGRADE_FRAMES: u32 = 90;
pub(crate) const PACE_RECOVER_FRAMES: u32 = 600;
/// Gaps longer than this between frame events reflect an idle period without `window::frames()`,
/// not a single stalled frame.
const PACE_MAX_GAP_S: f32 = 0.25;

/// Rolling EMA frame-time monitor that degrades ambient visuals when frames stay slow (>22 ms
/// for 90+ frames) and restores them once frames run timely (<14 ms for 600+ frames).
#[derive(Debug, Clone, Copy)]
pub(crate) struct FramePace {
    ema_s: f32,
    slow_frames: u32,
    timely_frames: u32,
    degraded: bool,
    last: Option<Instant>,
}

impl Default for FramePace {
    fn default() -> Self {
        Self { ema_s: 1.0 / 60.0, slow_frames: 0, timely_frames: 0, degraded: false, last: None }
    }
}

impl FramePace {
    pub fn degraded(&self) -> bool {
        self.degraded
    }

    pub fn reset_clock(&mut self) {
        self.last = None;
    }

    /// Record a display frame timestamp and return the elapsed `dt` in seconds (`1/60` on first
    /// frame or after an idle gap).
    pub fn record(&mut self, now: Instant) -> f32 {
        let dt = match self.last.replace(now) {
            Some(prev) => {
                let elapsed = now.saturating_duration_since(prev).as_secs_f32();
                if elapsed > PACE_MAX_GAP_S {
                    return 1.0 / 60.0;
                }
                elapsed
            }
            None => return 1.0 / 60.0,
        };
        self.sample(dt);
        dt
    }

    /// Feed a measured frame interval `dt_s` into the EMA and hysteresis counters.
    pub fn sample(&mut self, dt_s: f32) -> bool {
        let clamped = dt_s.clamp(0.0, 0.1);
        self.ema_s += (clamped - self.ema_s) * 0.05;
        if !self.degraded {
            if self.ema_s > PACE_LATE_S {
                self.slow_frames += 1;
                if self.slow_frames >= PACE_DEGRADE_FRAMES {
                    self.degraded = true;
                    self.slow_frames = 0;
                    self.timely_frames = 0;
                }
            } else {
                self.slow_frames = 0;
            }
        } else if self.ema_s < PACE_TIMELY_S {
            self.timely_frames += 1;
            if self.timely_frames >= PACE_RECOVER_FRAMES {
                self.degraded = false;
                self.timely_frames = 0;
                self.slow_frames = 0;
            }
        } else {
            self.timely_frames = 0;
        }
        self.degraded
    }
}

/// Window tint: the stops shown now cross-fade from `from` to `to`.
pub(crate) struct Tint {
    pub from: (Color, Color),
    pub to: (Color, Color),
    pub start: Instant,
    /// Cover the tint belongs to, so late answers for an old track are dropped.
    pub cover: Option<String>,
}

impl Tint {
    pub fn now(&self, now: Instant) -> (Color, Color) {
        let e = motion::out(motion::progress(self.start, now, motion::TINT));
        (th::mix(self.from.0, self.to.0, e), th::mix(self.from.1, self.to.1, e))
    }
}

/// The server stopped answering: when the next `/api/health` check runs, and whether one runs now.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Offline {
    pub next: Instant,
    pub checking: bool,
}

/// The shelf "Play a mix" plays: the first with at least three songs, and the index of its first song.
pub(crate) fn mix_shelf(feed: &Feed) -> Option<(usize, usize)> {
    feed.shelves.iter().enumerate().find_map(|(si, s)| {
        let songs = s.items.iter().filter(|t| t.kind == Kind::Song && t.video_id.is_some()).count();
        let first = s.items.iter().position(|t| t.kind == Kind::Song && t.video_id.is_some())?;
        (songs >= 3).then_some((si, first))
    })
}

/// Action chosen from the in-app desktop menu (Windows); `tapedeck-desktop` handles each one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopAction {
    CheckUpdates,
    ShowLog,
    RestartServer,
    RemoveServer,
    About,
}

/// In-app desktop menu button and popover state (enabled on Windows instead of a native Win32 menu bar).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopMenu {
    pub local: bool,
    pub lan: Option<String>,
    pub open: bool,
}

impl DesktopMenu {
    /// Subtitle under "Tapedeck" describing where phones on this Wi-Fi can reach the server.
    pub fn lan_line(&self) -> String {
        match (self.local, self.lan.as_deref()) {
            (true, Some(addr)) => format!("Phones on this Wi-Fi: {addr}"),
            (true, None) => "Phones on this Wi-Fi: not connected".to_owned(),
            (false, _) => "Using your other server".to_owned(),
        }
    }
}

/// Said once, on the first song the app plays.
pub(crate) const fn shortcuts_tip(macos: bool) -> &'static str {
    crate::widgets::platform_str(
        macos,
        "Tip: Space plays or pauses, ⌘→ skips, ⌘K searches.",
        "Tip: Space plays or pauses, Ctrl+→ skips, Ctrl+K searches.",
    )
}

/// Said once, on the first song the app plays.
pub(crate) const SHORTCUTS_TIP: &str = shortcuts_tip(crate::widgets::IS_MACOS);

/// What a failed song's row and toast say, from the audio error.
pub(crate) fn play_error(e: &str) -> &'static str {
    if e.contains("502") || e.contains("403") || e.contains("refused") {
        "YouTube refused the audio for this song"
    } else if e.contains("no audio output") {
        "There is no speaker to play on"
    } else {
        "This song could not be loaded"
    }
}

/// Messages that need the server: ignored while it is unreachable (the banner says so).
fn needs_server(m: &Message) -> bool {
    matches!(
        m,
        Message::PlayList(..)
            | Message::PlayNextAll(_)
            | Message::PlayRow(_)
            | Message::PlayShelf(..)
            | Message::PlayMix
            | Message::PlayHistory(_)
            | Message::Download(..)
            | Message::DownloadMany(..)
            | Message::Radio(_)
            | Message::SearchInput(_)
            | Message::SearchSource(_)
            | Message::SetIncludeVideos(_)
            | Message::ImportLink(..)
            | Message::ImportPrompt
            | Message::NewPlaylist(_)
            | Message::AddToPlaylist(..)
            | Message::Shuffle
            | Message::ToggleSmartRepeat
            | Message::StartWithSong(_)
            | Message::SelectionAddToPlaylist(_)
            | Message::SelectionRemoveFromPlaylist
            | Message::LoadTasteControls
            | Message::ToggleTrackTasteExclusion(_)
            | Message::TogglePlaylistTasteExclusion(_)
            | Message::BlockArtist { .. }
            | Message::UnblockArtist(_)
            | Message::BlockGenre { .. }
            | Message::UnblockGenre(_)
            | Message::OpenFlows
            | Message::OpenFlow(_)
            | Message::LoadFlows
            | Message::CreateFlowFromTemplate(_)
            | Message::SaveFlow(_)
            | Message::RefreshFlow(_)
            | Message::SnapshotFlowToPlaylist(_)
            | Message::DeleteFlow(_)
            | Message::BridgeSearchSeeds(_)
            | Message::BridgeGenerate
            | Message::BridgeTryAnother
            | Message::BridgeSavePlaylist(_)
    ) || matches!(m, Message::Books(b) if matches!(**b, crate::books::Msg::Play(..)))
}

/// One line under a playlist's hero, in order (the view draws them; the list geometry sums their heights).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Note {
    /// "Matching songs… n of total" (`None` when this session didn't start the import).
    Importing(usize, Option<u32>),
    Failed,
    Truncated,
    /// "n songs weren't found on YouTube Music": opens to one line per song.
    Missed(usize),
    MissedLine(usize),
    Empty,
}

impl Note {
    pub fn height(self) -> f32 {
        match self {
            Note::MissedLine(_) => th::NOTE_LINE,
            _ => th::NOTE_H,
        }
    }
}

/// What the playlist hero's label says.
pub(crate) fn source_label(source: Option<&str>) -> &'static str {
    match source {
        Some("spotify") => "Imported from Spotify",
        Some("apple") => "Imported from Apple Music",
        Some("youtube") => "Imported from YouTube Music",
        _ => "Playlist",
    }
}

/// `rows` in a random order (Shuffle). xorshift from the clock: no dependency for one shuffle.
pub(crate) fn shuffled(rows: &[Track], mut seed: u64) -> Vec<Track> {
    let mut out = rows.to_vec();
    seed |= 1;
    for i in (1..out.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        out.swap(i, (seed % (i as u64 + 1)) as usize);
    }
    out
}

/// Where the story's card is in a picture of the window.
fn card_in(shot: &window::Screenshot, win: Size, card: Size) -> iced::Rectangle<u32> {
    let s = shot.size.width as f32 / win.width.max(1.0);
    iced::Rectangle {
        x: ((win.width - card.width) / 2.0 * s).round().max(0.0) as u32,
        y: ((win.height - card.height) / 2.0 * s).round().max(0.0) as u32,
        width: (card.width * s).round() as u32,
        height: (card.height * s).round() as u32,
    }
}

/// Cut the story's card out of a picture of the window and write it to the Pictures folder.
fn save_story(shot: &window::Screenshot, win: Size, card: Size, label: &str, k: usize) -> Result<std::path::PathBuf, String> {
    let cut = shot.crop(card_in(shot, win, card)).map_err(err)?;
    let img = image::RgbaImage::from_raw(cut.size.width, cut.size.height, cut.rgba.to_vec()).ok_or("the picture came out empty")?;
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).ok_or("no home folder")?;
    let dir = std::path::PathBuf::from(home).join("Pictures").join("Tapedeck");
    std::fs::create_dir_all(&dir).map_err(err)?;
    let clean: String = label.chars().map(|c| if c.is_alphanumeric() || c == ' ' { c } else { '-' }).collect();
    // "This week" is the name every week, and an earlier one can't be made again.
    let path = free_path(dir.join(format!("Wrapped {clean} {k}.png")));
    img.save_with_format(&path, image::ImageFormat::Png).map_err(err)?;
    Ok(path)
}

/// `path`, or with "-1", "-2"… after its name when something is saved there already.
fn free_path(path: std::path::PathBuf) -> std::path::PathBuf {
    if !path.exists() {
        return path;
    }
    let part = |p: Option<&std::ffi::OsStr>| p.and_then(|s| s.to_str()).unwrap_or_default().to_owned();
    let (stem, ext) = (part(path.file_stem()), part(path.extension()));
    let free = (1..1000).map(|n| path.with_file_name(format!("{stem}-{n}.{ext}"))).find(|p| !p.exists());
    free.unwrap_or(path)
}

/// This computer's time zone as the server takes it (the web's getTimezoneOffset()): minutes *behind* UTC.
fn minutes_behind() -> i64 {
    -crate::when::utc_offset(crate::when::now_secs() as i64) / 60
}

/// A picture to upload, turned down by its size before any of it is read.
fn read_picture(p: &std::path::Path) -> Result<Vec<u8>, String> {
    if std::fs::metadata(p).map_err(err)?.len() > AVATAR_MAX as u64 {
        return Err("that picture is larger than 10 MB".to_owned());
    }
    std::fs::read(p).map_err(err)
}

/// A seed for one shuffle.
fn clock_seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64)
}

/// A name for a new playlist made from the sidebar or a row menu (the field opens with it selected).
pub(crate) const NEW_PLAYLIST: &str = "New playlist";

/// Keeps playlist fetches in order: each list or page fetch gets a number, and only the answer to the
/// latest one counts. A fetch is in flight while its latest number has no answer yet.
#[derive(Debug, Default)]
pub(crate) struct PlSync {
    /// (latest list fetch, latest answered); the same for the open playlist's page.
    pub list: (u64, u64),
    pub page: (u64, u64),
    /// Changes (rename, remove, delete, add) the server has not answered yet: polls wait for them.
    pub edits: u32,
    /// Failed polls in a row, and the earliest time the next poll may run (back-off).
    pub fails: u32,
    pub wait_until: Option<Instant>,
}

impl PlSync {
    fn start(slot: &mut (u64, u64)) -> u64 {
        slot.0 += 1;
        slot.0
    }
    fn busy(slot: (u64, u64)) -> bool {
        slot.0 != slot.1
    }
    /// The answer to fetch `seq` arrived: `false` when a newer fetch was started since (drop it).
    fn answered(slot: &mut (u64, u64), seq: u64) -> bool {
        if seq != slot.0 {
            return false;
        }
        slot.1 = seq;
        true
    }
    /// Fetches in flight now describe an older state: their answers are dropped.
    fn drop_pending(&mut self) {
        for s in [&mut self.list, &mut self.page] {
            s.0 += 1;
            s.1 = s.0;
        }
    }
    fn ok(&mut self) {
        self.fails = 0;
        self.wait_until = None;
    }
    /// A poll failed: wait 3 s, 6, 12 … up to 30 s before the next.
    fn failed(&mut self, now: Instant) {
        self.fails = self.fails.saturating_add(1);
        let ms = (th::PLAYLIST_POLL_MS << self.fails.min(5)).min(th::PLAYLIST_POLL_MAX_MS);
        self.wait_until = Some(now + Duration::from_millis(ms));
    }
}

/// The command pane's own state.
pub(crate) struct Palette {
    pub open: bool,
    pub opened: Instant,
    pub closed: Option<Instant>,
    pub filter: Filter,
    pub sel: usize,
    pub in_actions: bool,
    pub act: usize,
    /// A pasted Spotify link and its preview.
    pub spotify: Option<(String, Load<SpotifyImport>)>,
    /// A YouTube Music link or id in the field.
    pub link: Option<YtLink>,
    /// A playlist or album link the server can import (YouTube Music, Spotify or Apple Music).
    pub import: Option<(palette::Source, String)>,
}

/// See [`App::pane_perf`].
pub(crate) struct PanePerf {
    pub start: Instant,
    pub view: std::cell::Cell<Option<Instant>>,
    pub frame: Option<Instant>,
}

/// Scroll benchmark (dev harness): frame times while Discover auto-scrolls.
pub struct Bench {
    pub start: Option<Instant>,
    pub frames: Vec<Instant>,
    pub secs: f32,
    pub px_per_s: f32,
    pub done: bool,
}

/// What "Don't recommend this" took away, so Undo gives all of it back.
struct TurnDown {
    song: Track,
    feed: Option<Feed>,
    likes: Option<Vec<Track>>,
    liked: bool,
    /// Its place in the queue, and which list that was.
    queued: Option<(usize, u64)>,
}

#[derive(Default)]
pub struct BackroomsProfile {
    pub username: Option<String>,
    pub paused: bool,
    pub pairing: bool,
    pub code: String,
    /// The question a server that is not this computer's own waits on before it may keep the link.
    pub asking: Option<String>,
}

#[derive(Clone)]
pub struct PairCode(pub String);
impl std::fmt::Debug for PairCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("PairCode") }
}

pub struct App {
    pub backrooms: Option<BackroomsProfile>,
    pub following: Option<String>,
    /// A user command invalidates any pending link lookup, even through a keyboard shortcut.
    pub playback_intent: u64,
    /// Counts what is chosen to play, and every pause. A radio or a link's song that was asked for before the last of them
    /// comes too late: it must not start over a newer choice.
    pub(crate) play_seq: u64,
    /// The backend can pick a speaker (the desktop app; a browser can't): show the speaker button.
    pub speaker_picker: bool,
    /// The speaker menu is open with these speakers.
    pub(crate) speakers: Option<Vec<String>>,
    /// The sleep timer menu (the timer button in the player controls) is open.
    pub(crate) sleep_menu: bool,
    /// A running sleep timer, and the share of the volume it plays at now.
    pub(crate) sleep: Option<Timer>,
    sleep_gain: f32,
    /// The sleep timer stopped at the end of a song: stay there (no Autoplay, no next song) until Play.
    held_at_end: bool,
    pub(crate) client: Client,
    store: Box<dyn SessionStore>,
    pub(crate) audio: Box<dyn AudioBackend>,
    pub(crate) queue: Queue,
    pub(crate) route: Route,
    history: Vec<Route>,
    forward: Vec<Route>,
    pub(crate) login: (String, String, String, Option<String>),
    /// The server ended the session, not the person: the account it was, empty when that was not known yet. `None` again once
    /// somebody signs in.
    pub session_ended: Option<String>,
    /// Is there a tapedeck server at the typed address, and which check is the latest.
    pub(crate) login_health: Load<Health>,
    health_seq: u64,
    pub(crate) feed: Load<Feed>,
    /// True while a user-initiated feed refresh (`Refresh` / `⌘R`) is in flight.
    pub(crate) feed_refreshing: bool,
    /// Monotonic feed request counter and the sequence of the active manual refresh.
    feed_seq: u64,
    feed_refresh_seq: u64,
    /// The latest feed request has no answer yet.
    feed_out: bool,
    /// The first feed request that knows of the last change to the listening history: older answers still hold what was removed.
    feed_from: u64,
    /// Bumped on sign-out and sign-in so late feed/page/cover responses from a previous account are dropped.
    session_gen: u64,
    /// Top y of each Discover shelf in the scrolled list, and the list's total height.
    pub(crate) shelf_y: (Vec<f32>, f32),
    /// The Home rows, by feed shelf: every shelf in order, with the mixes gathered into one row of cards.
    pub(crate) home_rows: Vec<usize>,
    /// Height above Home's first shelf (the greeting and the shortcut tiles).
    pub(crate) home_head: f32,
    /// Widths of the three Quick picks columns (0 until the feed is laid out).
    pub(crate) quick_cols: [f32; 3],
    pub(crate) focus: Option<(usize, usize)>,
    pub(crate) discover_view: (f32, f32),
    pub(crate) list_view: (f32, f32),
    pub(crate) search_q: String,
    pub(crate) search_source: palette::SearchSource,
    pub(crate) include_videos: bool,
    /// Search can ask Spotify, for playlists and for videos. A server from before the privacy settings answers with
    /// YouTube's songs all the same, or refuses.
    pub(crate) full_search: bool,
    pub(crate) spatial: bool,
    pub(crate) search: Load<SearchAll>,
    search_seq: u64,
    /// The search the results on screen belong to.
    search_shown: u64,
    /// How far Your Library is scrolled, and its height.
    side_view: (f32, f32),
    pub(crate) album: Load<Album>,
    pub(crate) artist: Load<Artist>,
    pub(crate) playlist: Load<Playlist>,
    /// In-memory page caches so revisiting albums/artists/playlists opens instantly while refreshing.
    album_cache: LruCache<String, Album>,
    artist_cache: LruCache<String, Artist>,
    playlist_cache: LruCache<String, Playlist>,
    pub(crate) library: Load<Vec<Track>>,
    /// Library filter (⌘F): title, artist or album contains it; and the rows it leaves.
    pub(crate) library_filter: String,
    pub(crate) library_shown: Vec<Track>,
    pub(crate) likes: Load<Vec<Track>>,
    /// Likes rows fading out after an unlike (video id → when it started).
    pub(crate) unliked: HashMap<String, Instant>,
    /// History (owner only), its lines with day labels, the focused entry and the clear confirm.
    pub(crate) history_list: Load<Vec<HistoryEntry>>,
    pub(crate) history_rows: Vec<HRow>,
    pub(crate) history_focus: Option<usize>,
    pub(crate) history_confirm: bool,
    /// The download job whose files the next press in the open row menu deletes.
    pub(crate) undo_confirm: Option<i64>,
    /// Download jobs (`/api/jobs`): the Activity page and the nav badge.
    pub(crate) jobs: Load<Vec<Job>>,
    /// Privacy: agent permissions, hide-from-agents rules, visitor toggle, and instant data actions.
    pub(crate) permissions: Load<Permissions>,
    pub(crate) rules: Load<Vec<PrivateRule>>,
    pub(crate) privacy_settings: Load<PrivacySettings>,
    pub(crate) reset_taste_confirm: bool,
    pub(crate) exporting_data: bool,
    /// Server status (`/api/status`): System, and the YouTube banner on Discover.
    pub(crate) status: Load<Status>,
    /// Outbound HTTP/SOCKS5 proxy settings on System (owner-admin only).
    pub(crate) proxy: Load<ProxyInfo>,
    pub(crate) proxy_input: String,
    pub(crate) proxy_busy: bool,
    pub(crate) proxy_note: Option<(bool, String)>,
    /// Bring your library: the latest import (`None` before the first), and a line while a file is read and sent
    /// or why it failed (`true` = an error).
    pub(crate) import: Load<Option<ImportJob>>,
    pub(crate) import_note: Option<(bool, String)>,
    /// Files dropped in one go, gathered until the drop settles; and a progress request in flight.
    import_drops: Vec<std::path::PathBuf>,
    import_polling: bool,
    /// Files the last upload left out (too large, unreadable, not part of an export), shown under the drop zone.
    pub(crate) import_skipped: Vec<String>,
    /// Bumped at every sign-out: an upload answer from before it is dropped.
    import_session: u64,
    /// "Check now" is waiting for the server.
    pub(crate) checking: bool,
    /// System's "Pair a phone": the code on screen (None until asked, and after it expires), and a request in flight.
    pub(crate) pairing: Option<Pairing>,
    pub(crate) pairing_busy: bool,
    pub(crate) lyrics: Option<(String, Load<Option<Lyrics>>)>,
    /// Songs whose lyrics were asked for a second time (at most once per song).
    pub(crate) lyrics_retried: HashSet<String>,
    pub(crate) lyric_line: (Option<usize>, Instant),
    pub(crate) covers: Covers,
    pub(crate) tint: Tint,
    pub(crate) palette: Palette,
    pub(crate) toast: Option<(u64, String, Instant)>,
    toast_seq: u64,
    /// An error toast's Retry (it also gets a close button and stays 6 s).
    pub(crate) toast_retry: Option<Message>,
    /// Set while the server does not answer (offline banner, play / search / downloads off).
    pub(crate) offline: Option<Offline>,
    /// The account menu, open while `Some`: who is signed in.
    pub(crate) account: Option<Load<WhoAmI>>,
    /// In-app desktop menu button + popover (enabled on Windows; `None` on macOS/web).
    pub desktop_menu: Option<DesktopMenu>,
    /// Signed-in account and scope (`/api/whoami`), loaded once after sign-in.
    pub(crate) whoami: Option<WhoAmI>,
    /// Open row menu.
    pub(crate) menu: Option<Menu>,
    /// Where the playing list came from ("Late night", "Library"), for the narrow player's header.
    pub(crate) playing_from: Option<String>,
    /// Songs that failed to play (video id → what went wrong), shown on their rows.
    pub(crate) row_errors: HashMap<String, String>,
    /// The main colour of covers seen as page headers and mixes (`None`: grey), worked out once each.
    pub(crate) hues: std::cell::RefCell<HashMap<String, Option<Color>>>,
    /// Covers blurred for the full-screen player.
    pub(crate) blurs: std::cell::RefCell<HashMap<String, iced::widget::image::Handle>>,
    /// The Wrapped story on screen: which card, and since when. While its picture is taken the buttons hide.
    pub(crate) story: Option<(usize, Instant)>,
    pub(crate) story_shot: bool,
    pub(crate) story_saved: bool,
    /// The menu of a cover card: its item, where it opens, and whether it shows the playlists to add to.
    pub(crate) card_menu: Option<(Track, iced::Point, bool)>,
    /// The song last said no to, and Home as it was before, for Undo.
    not_for_me: Option<TurnDown>,
    /// Songs whose "Don't recommend" is on its way, and what to send after it if that was undone meanwhile.
    turning: HashMap<String, Option<tapedeck_core::Event>>,
    /// "Keep my music on" for a server on this computer; `None` where there is no such switch.
    pub keep_on: Option<bool>,
    /// This computer has no server of its own: the sign-in form leads back to setting one up.
    pub can_set_up_here: bool,
    pub(crate) turned_down: Load<Vec<tapedeck_core::TurnedDown>>,
    pub(crate) lock: Option<LockForm>,
    /// The next picture of the story goes to the Backrooms, not to the Pictures folder.
    story_share: bool,
    /// Which size of the huge page title fits, by title and width.
    pub(crate) title_fit: std::cell::RefCell<TitleFit>,
    /// When the app started (skeleton pulse phase).
    pub(crate) started: Instant,
    pub(crate) position: f64,
    /// Where the seek rail is held while dragging, and the song (video id) that played when the drag began. The audio seeks
    /// there on release, if that song still plays.
    seek_drag: Option<(Option<String>, f64)>,
    pub(crate) volume: f32,
    volume_seq: u64,
    muted_from: Option<f32>,
    reported_playing: bool,
    pub(crate) window: Size,
    /// The right panel is closed (it starts closed), and what it shows when open.
    pub(crate) column_hidden: bool,
    pub(crate) right: RightPanel,
    /// Your Library folded or open by hand; `None` follows the window's width.
    pub(crate) rail_pick: Option<bool>,
    pub(crate) side_filter: SideFilter,
    /// Albums and artists for Your Library: from the downloaded songs, then the artists played most.
    pub(crate) side_albums: Vec<Track>,
    pub(crate) side_artists: Vec<Track>,
    /// macOS draws the close, minimise and zoom buttons over the top bar: leave them room.
    pub traffic_lights: bool,
    pub(crate) hover: Option<Hover>,
    pub(crate) np_tab: NpTab,
    /// The tour stop on screen (`crate::view::tour::STOPS`), or `None` when no tour runs.
    pub(crate) tour: Option<usize>,
    pub(crate) queue_focus: Option<usize>,
    pub(crate) drag: Option<Drag>,
    /// Like state changed in this session (video id → liked), over what the server sent.
    pub(crate) liked: HashMap<String, bool>,
    /// Songs whose heart changed since the liked songs were last asked for (that list may be older than these), and whether a
    /// request about it is still on its way.
    hearts: HashMap<String, bool>,
    pub(crate) track_start: Instant,
    pub(crate) now: Instant,
    mods: Modifiers,
    /// Dev timing of the pane's first open (with `perf`): ⌘K, the first view that holds the
    /// pane, and the first frame event. The second frame event only comes after the first
    /// pane frame was presented, so it closes the measurement.
    pub(crate) pane_perf: Option<PanePerf>,
    /// Dev only: auto-scroll Discover and print frame times.
    pub bench: Option<Bench>,
    /// Dev only: print the time from ⌘K to the pane's first frame.
    pub perf: bool,
    pub(crate) social: crate::social::Social,
    pub(crate) books: crate::books::Books,
    pub(crate) admin: crate::admin::Admin,
    /// The onboarding on screen (it covers the whole window), if any.
    pub(crate) onboarding: Option<crate::onboard::Onboarding>,
    /// Local mode: the Wi-Fi address phones open, from the desktop app.
    pub(crate) lan: Option<String>,
    /// The Profile page (`/api/profile`) and the display name being edited.
    pub(crate) profile: Load<tapedeck_core::Profile>,
    /// The period Profile's card and ranked lists show, and its recap (Spotify history included).
    pub(crate) profile_period: String,
    pub(crate) recap: Load<tapedeck_core::Recap>,
    pub(crate) name_edit: Option<String>,
    /// A new profile picture is on its way to the server.
    pub(crate) avatar_busy: bool,
    /// Tapedeck's own playlists (the sidebar), the open one, and its songs as list rows.
    pub(crate) my_playlists: Load<Vec<MyPlaylistRow>>,
    pub(crate) my_playlist: Load<MyPlaylist>,
    pub(crate) my_rows: Vec<Track>,
    /// The open playlist's name field while renaming, and whether it takes focus once the page loads.
    pub(crate) pl_edit: Option<String>,
    pl_focus: bool,
    /// Delete asked once; the missed-songs list is open.
    pub(crate) pl_confirm: bool,
    /// When the red Delete was pressed and is still held (it deletes after `motion::HOLD_DELETE`).
    pub(crate) pl_hold: Option<Instant>,
    pl_hold_seq: u64,
    /// A deleted playlist Undo can still bring back: its row and its place in the list. The server
    /// deletes it only once Undo is gone.
    pl_undo: Option<(MyPlaylistRow, usize)>,
    /// The open "Add to playlist" picker's song (video id) and the playlists that already hold it.
    pub(crate) picker_has: Option<(String, std::collections::HashSet<String>)>,
    /// A toast's button other than Retry ("Undo"), with what it sends.
    pub(crate) toast_action: Option<(&'static str, Message)>,
    pub(crate) pl_missed: bool,
    /// Imports this session started: total songs and whether songs were cut, which only the import answer carries.
    pub(crate) imports: HashMap<String, ImportStarted>,
    /// Imports in flight, by link, and failed playlists being retried, by id: repeats are ignored.
    pub(crate) pl_busy: std::collections::HashSet<String>,
    pub(crate) pl_sync: PlSync,
    /// Dev only (with `perf`): when the playing track was loaded, until its first sound is printed.
    first_sound: Option<Instant>,
    /// The shortcuts tip was considered this run (shown, or already shown before).
    tip_said: bool,
    /// Video id of the next queued song whose HTTP stream was already pre-warmed on `audio`.
    preloaded_next: Option<String>,
    /// True while the desktop window is hidden, minimized, or completely occluded.
    pub(crate) occluded: bool,
    /// True while the OS Reduce Motion accessibility preference is enabled.
    pub(crate) reduce_motion: bool,
    /// True while the user has enabled Low memory mode in Settings.
    pub(crate) low_memory: bool,
    /// Rolling frame-time monitor used to throttle ambient visuals on slow GPUs.
    pub(crate) pace: FramePace,
    /// Smoothed playback beat energy (0.0..=1.0) for the subtle Now Playing artwork glow.
    pub(crate) beat_glow: f32,
    /// Last state pushed to `audio.set_tap_enabled` so we only notify the backend on changes.
    tap_enabled: bool,
    // ---- Aurral client core state (non-UI, consumed by Stage 2 UI) -------------------------
    /// Smart Repeat ("Infinite Jukebox") active flag and server-supplied beat/jump plan.
    pub smart_repeat: bool,
    pub smart_repeat_plan: Option<SmartRepeatPlan>,
    pub(crate) smart_repeat_loading: bool,
    smart_repeat_track: Option<String>,
    smart_repeat_scheduler: Option<SmartRepeatScheduler>,
    /// Multi-select indices into `list_rows()` on the active list route.
    pub(crate) selected_tracks: BTreeSet<usize>,
    selection_anchor: Option<usize>,
    /// Floating mini-player toggle (persisted via `SessionStore`).
    pub(crate) mini_player: bool,
    /// Taste exclusions (tracks/playlists) and blocklist (artists/genres).
    pub(crate) taste_exclusions: Load<Vec<TasteExclusion>>,
    pub(crate) taste_blocklist: Load<Vec<TasteBlockItem>>,
    /// Editable Flows state and active flow route.
    pub(crate) flow_route: Option<FlowRoute>,
    pub(crate) flows: Load<Vec<FlowSummary>>,
    pub(crate) flow_templates: Vec<FlowTemplate>,
    pub(crate) active_flow: Load<FlowDetail>,
    /// Bridge Two Songs state.
    pub(crate) bridge_open: bool,
    pub(crate) bridge_from: Option<Track>,
    pub(crate) bridge_to: Option<Track>,
    pub(crate) bridge_length: u8,
    pub(crate) bridge_avoid: Vec<String>,
    pub(crate) bridge_seeds: Load<Vec<Track>>,
    pub(crate) bridge_result: Load<BridgeResult>,
}

fn feed_cache_path(base: &str) -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME")?;
    let mut h: u64 = 0xcbf29ce484222325;
    for b in base.trim_end_matches('/').as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    Some(std::path::PathBuf::from(home).join("Library/Caches/com.tapedeck.player").join(format!("feed-{h:016x}.json")))
}

#[cfg(not(test))]
fn feed_disk_state() -> (&'static std::sync::atomic::AtomicU64, &'static std::sync::Mutex<()>) {
    static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    (&GEN, &LOCK)
}

#[cfg(not(test))]
fn load_cached_feed(base: &str) -> Option<Feed> {
    let (_, lock) = feed_disk_state();
    let _g = lock.lock().unwrap();
    let p = feed_cache_path(base)?;
    let text = std::fs::read_to_string(p).ok()?;
    Feed::from_json(&text)
}

#[cfg(test)]
fn load_cached_feed(_base: &str) -> Option<Feed> {
    None
}

#[cfg(not(test))]
fn save_cached_feed(base: &str, feed: &Feed) {
    let Some(p) = feed_cache_path(base) else { return };
    let Some(json) = feed.to_json() else { return };
    let (gen_ref, _) = feed_disk_state();
    let expected = gen_ref.load(std::sync::atomic::Ordering::Acquire);
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let _ = tokio::task::spawn_blocking(move || {
        let (gen_ref, lock) = feed_disk_state();
        let _g = lock.lock().unwrap();
        // A sign-out happened after this save was queued: never write the old account's feed to disk.
        if gen_ref.load(std::sync::atomic::Ordering::Acquire) != expected {
            return;
        }
        if let Some(dir) = p.parent()
            && std::fs::create_dir_all(dir).is_ok()
        {
            let tmp = p.with_extension(format!("tmp.{}.{seq}", std::process::id()));
            let ok = {
                #[cfg(unix)]
                {
                    use std::io::Write;
                    use std::os::unix::fs::OpenOptionsExt;
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&tmp)
                        .and_then(|mut f| f.write_all(json.as_bytes()))
                        .is_ok()
                }
                #[cfg(not(unix))]
                {
                    std::fs::write(&tmp, &json).is_ok()
                }
            };
            if ok {
                let _ = std::fs::rename(&tmp, &p);
            } else {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    });
}

#[cfg(test)]
fn save_cached_feed(_base: &str, _feed: &Feed) {}

#[cfg(not(test))]
fn clear_cached_feed(base: &str) {
    let (gen_ref, lock) = feed_disk_state();
    gen_ref.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    let _g = lock.lock().unwrap();
    if let Some(p) = feed_cache_path(base) {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
fn clear_cached_feed(_base: &str) {}

/// Write user-owned export data with owner-only permissions (0600 on Unix).
fn write_private_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(bytes)
}

/// What a background task failed with, as one line for the UI.
fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// A band's title, its room and the most lines it may take: its size (in `th::TITLES`), the words shown and their lines.
type TitleFit = HashMap<(String, u32, usize), (usize, String, usize)>;

pub(crate) fn discover_id() -> Id {
    Id::new("discover")
}
pub(crate) fn list_id() -> Id {
    Id::new("list")
}
/// The rows of the page's list, inside `list_id`.
pub(crate) fn rows_id() -> Id {
    Id::new("rows")
}
pub(crate) fn settings_id() -> Id {
    Id::new("settings")
}
/// The password question under the encryption switch.
pub(crate) fn lock_form_id() -> Id {
    Id::new("lock-form")
}
pub(crate) fn palette_input_id() -> Id {
    Id::new("palette-input")
}
pub(crate) fn pane_list_id() -> Id {
    Id::new("pane-list")
}
pub(crate) fn top_search_id() -> Id {
    Id::new("top-search")
}
pub(crate) fn library_filter_id() -> Id {
    Id::new("library-filter")
}
pub(crate) fn playlist_name_id() -> Id {
    Id::new("playlist-name")
}

/// Library rows whose title, artists or album contain `q` (any case); all rows for an empty `q`.
pub(crate) fn filter_rows(rows: &[Track], q: &str) -> Vec<Track> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return rows.to_vec();
    }
    rows.iter()
        .filter(|t| {
            t.title.to_lowercase().contains(&q)
                || t.artist_line().to_lowercase().contains(&q)
                || t.album.as_deref().is_some_and(|a| a.to_lowercase().contains(&q))
        })
        .cloned()
        .collect()
}

/// Quick-pick shelves draw as three columns of rows instead of covers.
pub(crate) fn is_rows_shelf(id: &str) -> bool {
    id == "genius-mix"
}
/// In `App::home_rows`: the row of what friends play, which is no shelf of the feed.
pub(crate) const FRIENDS_ROW: usize = usize::MAX;

/// A shelf that is one mix: Home shows it as a card in the row of mixes.
/// The server said this device is no longer signed in. The whole text, not a "401" in it: any other refusal can be the
/// server's own sentence, with a username in it.
pub(crate) fn signed_out(e: &str) -> bool {
    e == tapedeck_core::Error::Unauthorized.to_string()
}

pub(crate) const SIGNED_OUT: &str = "You were signed out. Sign in again.";

/// What to say when the server doesn't know the request at all: it is older than this app. `None`: it failed otherwise.
fn needs_update(e: &str, what: &str) -> Option<String> {
    (e.contains("not found") || e.contains("404") || e.contains("405")).then(|| format!("Update the server to {what}."))
}

pub(crate) fn is_mix(id: &str) -> bool {
    id.starts_with("mix-") || id == "moment"
}
/// Songs a rows shelf shows (3 columns x 3 rows).
pub(crate) const QUICK_PICKS: usize = 9;

impl App {
    pub fn new(default_base: &str, store: Box<dyn SessionStore>, audio: Box<dyn AudioBackend>) -> (Self, Task<Message>) {
        let session = store.load();
        let base = session.as_ref().map(|s| s.base.clone()).unwrap_or_else(|| default_base.to_owned());
        let client = Client::new(&base, session.as_ref().map(|s| s.token.clone()))
            .or_else(|_| Client::new(default_base, None))
            .expect("default server address is valid");
        let signed_in = session.is_some();
        let volume = store.volume().filter(|v| v.is_finite()).map_or(DEFAULT_VOLUME, |v| v.clamp(0.0, 1.0));
        let mut queue = Queue::default();
        queue.set_repeat(store.repeat());
        queue.set_autoplay(store.autoplay());
        let mut audio = audio;
        audio.set_volume(volume);
        if let Some(speaker) = store.output_device() {
            audio.set_output_device(Some(speaker));
        }
        let now = Instant::now();
        let fallback = (th::FALLBACK_A, th::FALLBACK_B);
        let include_videos = store.include_videos();
        let spatial = store.spatial();
        let low_memory = store.low_memory();
        let mini_player = store.mini_player();
        audio.set_spatial(spatial);
        let mut covers = Covers::default();
        if low_memory {
            covers.set_low_memory(true);
        }
        let mut app = Self {
            backrooms: None,
            following: None,
            playback_intent: 0,
            play_seq: 0,
            speaker_picker: false,
            speakers: None,
            sleep_menu: false,
            sleep: None,
            sleep_gain: 1.0,
            held_at_end: false,
            client,
            store,
            audio,
            queue,
            route: if signed_in { Route::Discover } else { Route::Login },
            history: Vec::new(),
            forward: Vec::new(),
            login: (base, String::new(), String::new(), None),
            session_ended: None,
            login_health: Load::Idle,
            health_seq: 0,
            feed: Load::Idle,
            feed_refreshing: false,
            feed_out: false,
            feed_seq: 0,
            feed_refresh_seq: 0,
            feed_from: 0,
            session_gen: 0,
            shelf_y: (Vec::new(), 0.0),
            home_rows: Vec::new(),
            home_head: th::HOME_HELLO,
            quick_cols: [0.0; 3],
            focus: None,
            discover_view: (0.0, 900.0),
            list_view: (0.0, 900.0),
            search_q: String::new(),
            search_source: palette::SearchSource::YouTube,
            include_videos,
            full_search: true,
            spatial,
            search: Load::Idle,
            search_seq: 0,
            search_shown: 0,
            side_view: (0.0, 900.0),
            album: Load::Idle,
            artist: Load::Idle,
            playlist: Load::Idle,
            album_cache: LruCache::new(NonZeroUsize::new(16).unwrap()),
            artist_cache: LruCache::new(NonZeroUsize::new(16).unwrap()),
            playlist_cache: LruCache::new(NonZeroUsize::new(16).unwrap()),
            library: Load::Idle,
            library_filter: String::new(),
            library_shown: Vec::new(),
            likes: Load::Idle,
            unliked: HashMap::new(),
            history_list: Load::Idle,
            history_rows: Vec::new(),
            history_focus: None,
            history_confirm: false,
            undo_confirm: None,
            jobs: Load::Idle,
            permissions: Load::Idle,
            rules: Load::Idle,
            privacy_settings: Load::Idle,
            reset_taste_confirm: false,
            exporting_data: false,
            status: Load::Idle,
            proxy: Load::Idle,
            proxy_input: String::new(),
            proxy_busy: false,
            proxy_note: None,
            import: Load::Idle,
            import_note: None,
            import_drops: Vec::new(),
            import_polling: false,
            import_skipped: Vec::new(),
            import_session: 0,
            checking: false,
            pairing: None,
            pairing_busy: false,
            lyrics: None,
            lyrics_retried: HashSet::new(),
            lyric_line: (None, now),
            covers,
            tint: Tint { from: fallback, to: fallback, start: now, cover: None },
            palette: Palette {
                open: false,
                opened: now,
                closed: None,
                filter: Filter::All,
                sel: 0,
                in_actions: false,
                act: 0,
                spotify: None,
                link: None,
                import: None,
            },
            account: None,
            desktop_menu: None,
            whoami: None,
            menu: None,
            playing_from: None,
            row_errors: HashMap::new(),
            hues: Default::default(),
            title_fit: Default::default(),
            blurs: Default::default(),
            story: None,
            story_shot: false,
            story_saved: false,
            card_menu: None,
            not_for_me: None,
            turning: HashMap::new(),
            keep_on: None,
            can_set_up_here: false,
            turned_down: Load::Idle,
            lock: None,
            story_share: false,
            started: now,
            toast: None,
            toast_seq: 0,
            toast_retry: None,
            offline: None,
            position: 0.0,
            seek_drag: None,
            volume,
            volume_seq: 0,
            muted_from: None,
            reported_playing: false,
            window: Size::new(1440.0, 900.0),
            column_hidden: true,
            right: RightPanel::NowPlaying,
            rail_pick: None,
            side_filter: SideFilter::All,
            side_albums: Vec::new(),
            side_artists: Vec::new(),
            traffic_lights: false,
            hover: None,
            np_tab: NpTab::Lyrics,
            tour: None,
            queue_focus: None,
            drag: None,
            liked: HashMap::new(),
            hearts: HashMap::new(),
            track_start: now,
            now,
            mods: Modifiers::default(),
            pane_perf: None,
            bench: None,
            perf: false,
            social: Default::default(),
            books: Default::default(),
            admin: Default::default(),
            onboarding: None,
            lan: None,
            profile: Load::Idle,
            profile_period: "week".to_owned(),
            recap: Load::Idle,
            name_edit: None,
            avatar_busy: false,
            my_playlists: Load::Idle,
            my_playlist: Load::Idle,
            my_rows: Vec::new(),
            pl_edit: None,
            pl_focus: false,
            pl_confirm: false,
            pl_hold: None,
            pl_hold_seq: 0,
            pl_undo: None,
            picker_has: None,
            toast_action: None,
            pl_missed: false,
            imports: HashMap::new(),
            pl_busy: Default::default(),
            pl_sync: PlSync::default(),
            first_sound: None,
            tip_said: false,
            preloaded_next: None,
            occluded: false,
            reduce_motion: false,
            low_memory,
            pace: FramePace::default(),
            beat_glow: 0.0,
            tap_enabled: false,
            smart_repeat: false,
            smart_repeat_plan: None,
            smart_repeat_loading: false,
            smart_repeat_track: None,
            smart_repeat_scheduler: None,
            selected_tracks: BTreeSet::new(),
            selection_anchor: None,
            mini_player,
            taste_exclusions: Load::Idle,
            taste_blocklist: Load::Idle,
            flow_route: None,
            flows: Load::Idle,
            flow_templates: Vec::new(),
            active_flow: Load::Idle,
            bridge_open: false,
            bridge_from: None,
            bridge_to: None,
            bridge_length: 10,
            bridge_avoid: Vec::new(),
            bridge_seeds: Load::Idle,
            bridge_result: Load::Idle,
        };
        app.restore_book_speed();
        let task = if signed_in {
            // Hydrate Discover immediately from the local disk cache (no token stored) so reopening
            // paints real shelves + cached covers on frame 1 while the fresh feed loads silently.
            let warm_covers = if let Some(cached) = load_cached_feed(&app.login.0) {
                app.feed = Load::Ready(cached);
                app.layout_shelves();
                app.layout_quick_cols();
                app.want_discover_covers()
            } else {
                Task::none()
            };
            Task::batch([
                warm_covers,
                app.load_feed(false),
                app.load_whoami(),
                app.load_jobs(),
                app.load_status(),
                app.load_my_playlists(),
                app.load_sidebar(),
                app.social_load(),
            ])
        } else {
            // First run: say at once whether the default address answers.
            app.update(Message::CheckHealth(0))
        };
        (app, task)
    }

    /// The speed books play at is this person's habit: it is there after a restart and after a sign-out.
    fn restore_book_speed(&mut self) {
        if let Some(r) = self.store.book_speed().filter(|r| (0.5..=3.0).contains(r)) {
            self.books.player.speed(r);
        }
    }

    pub(crate) fn save_book_speed(&self, r: f32) {
        self.store.save_book_speed(r);
    }

    fn load_my_playlists(&mut self) -> Task<Message> {
        if !matches!(self.my_playlists, Load::Ready(_)) {
            self.my_playlists = Load::Loading;
        }
        let seq = PlSync::start(&mut self.pl_sync.list);
        let c = self.client.clone();
        Task::perform(async move { c.my_playlists().await.map_err(err) }, move |r| Message::MyPlaylistsLoaded(seq, r))
    }

    /// Ask again for the list, which may have changed on another device. Nobody waits for it: a hiccup keeps what is shown, and an
    /// answer that a change made here or another fetch has overtaken is dropped.
    pub(crate) fn follow_playlists(&self) -> Task<Message> {
        if self.pl_sync.edits > 0 || PlSync::busy(self.pl_sync.list) {
            return Task::none();
        }
        let (seq, c) = (self.pl_sync.list.0, self.client.clone());
        Task::perform(async move { c.my_playlists().await }, move |r| r.map_or(Message::Ignore, |l| Message::MyPlaylistsLoaded(seq, Ok(l))))
    }

    fn load_my_playlist(&mut self, id: String) -> Task<Message> {
        let seq = PlSync::start(&mut self.pl_sync.page);
        let c = self.client.clone();
        let id2 = id.clone();
        Task::perform(async move { c.my_playlist(&id).await.map_err(err) }, move |r| Message::MyPlaylistLoaded(id2.clone(), seq, r))
    }

    /// The server answered a playlist change (done or refused): drop fetches started before it, then
    /// reload the list, and the playlist page if one is open (it may be another playlist by now).
    fn resync_playlists(&mut self) -> Task<Message> {
        self.pl_sync.drop_pending();
        // Signed out while the change was on its way: there is nothing to reload (it would only 401).
        if self.client.token().is_none() {
            return Task::none();
        }
        let page = match &self.route {
            Route::MyPlaylist(id) => self.load_my_playlist(id.clone()),
            _ => Task::none(),
        };
        Task::batch([page, self.load_my_playlists()])
    }

    /// A playlist change is on its way to the server: answers to fetches already out are older than it.
    fn begin_edit(&mut self) {
        self.pl_sync.drop_pending();
        self.pl_sync.edits += 1;
    }

    fn end_edit(&mut self) {
        self.pl_sync.edits = self.pl_sync.edits.saturating_sub(1);
    }

    /// Agent tokens can't have playlists (the list answers 403): no Playlists section, no "Add to playlist".
    pub(crate) fn playlists_forbidden(&self) -> bool {
        matches!(&self.my_playlists, Load::Failed(e) if e.contains("403"))
    }

    /// A playlist fetch failed: 401 signs out, no answer goes offline (polls stop until the server is back),
    /// anything else backs the next poll off.
    fn playlist_fetch_failed(&mut self, e: String, set: impl FnOnce(&mut Self, String)) -> Task<Message> {
        if !e.starts_with("network") {
            self.pl_sync.failed(Instant::now());
        }
        self.failed_or_signed_out(e, set)
    }

    /// The open playlist, when the route shows one and it has loaded.
    pub(crate) fn open_playlist(&self) -> Option<&MyPlaylist> {
        let Route::MyPlaylist(id) = &self.route else { return None };
        self.my_playlist.ready().filter(|p| p.id == *id)
    }

    /// An import is filling a playlist the screen shows (the open page or a sidebar row): poll.
    pub(crate) fn playlist_import_running(&self) -> bool {
        self.open_playlist().is_some_and(|p| p.state == "importing")
            || self.my_playlists.ready().is_some_and(|l| l.iter().any(|r| r.state == "importing"))
    }

    /// The lines under the open playlist's hero.
    pub(crate) fn playlist_notes(&self) -> Vec<Note> {
        let Some(p) = self.open_playlist() else { return Vec::new() };
        let started = self.imports.get(&p.id);
        let mut out = Vec::new();
        match p.state.as_str() {
            "importing" => out.push(Note::Importing(p.items.len(), started.map(|s| s.total))),
            "failed" => out.push(Note::Failed),
            _ => {}
        }
        if started.is_some_and(|s| s.truncated) {
            out.push(Note::Truncated);
        }
        if !p.missed.is_empty() {
            out.push(Note::Missed(p.missed.len()));
            if self.pl_missed {
                out.extend((0..p.missed.len()).map(Note::MissedLine));
            }
        }
        if p.items.is_empty() && p.state == "ready" {
            out.push(Note::Empty);
        }
        out
    }

    /// Height above the open playlist's list header: the hero and its notes.
    pub(crate) fn playlist_head_h(&self) -> f32 {
        th::BAND_H + th::BAND_CONTROLS + self.playlist_notes().iter().map(|n| n.height()).sum::<f32>()
    }

    fn load_status(&self) -> Task<Message> {
        let (c, session) = (self.client.clone(), self.session_gen);
        Task::perform(async move { c.status().await.map_err(err) }, move |r| Message::StatusLoaded(session, r))
    }

    /// The server can't reach YouTube's audio: `Some(detail)` (Discover shows a banner).
    pub(crate) fn youtube_blocked(&self) -> Option<String> {
        let y = self.status.ready()?.youtube.as_ref()?;
        (y.youtube == Some(false)).then(|| y.detail.clone().unwrap_or_default())
    }

    fn load_import(&mut self) -> Task<Message> {
        self.import_polling = true;
        let c = self.client.clone();
        let session = self.import_session;
        Task::perform(async move { c.library_import().await.map(|j| j.map(Box::new)).map_err(err) }, move |r| {
            Message::ImportLoaded(session, r)
        })
    }

    /// An import is matching on the server: polled on every page, since Your Library shows what it brings.
    pub(crate) fn import_running(&self) -> bool {
        self.import.ready().and_then(|j| j.as_ref()).is_some_and(ImportJob::running)
    }

    /// Read a chosen export off the main thread (a zip can be hundreds of MB), then send it.
    /// An upload is being read or sent right now.
    pub(crate) fn import_sending(&self) -> bool {
        matches!(self.import_note, Some((false, _)))
    }

    fn send_export(&mut self, paths: Vec<std::path::PathBuf>) -> Task<Message> {
        if self.route == Route::Login || self.client.token().is_none() || paths.is_empty() {
            return Task::none(); // signed out (perhaps while a drop settled): nothing to send it to
        }
        if self.import_sending() {
            return Task::none(); // one upload at a time: the first one's answer decides
        }
        if self.import_running() {
            self.import_note = Some((true, "An import is already running. Wait for it to finish.".to_owned()));
            return Task::none();
        }
        self.import_note = Some((false, "Reading your export…".to_owned()));
        self.import_skipped.clear();
        let (c, session) = (self.client.clone(), self.import_session);
        Task::perform(
            async move {
                let (tx, rx) = iced::futures::channel::oneshot::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(tapedeck_core::export::read_many(&paths));
                });
                let upload = rx
                    .await
                    .map_err(|_| (false, "Tapedeck stopped reading that file.".to_owned()))?
                    .map_err(|e| (false, e))?;
                let skipped = match &upload {
                    tapedeck_core::export::Upload::Files { skipped, .. } => skipped.clone(),
                    tapedeck_core::export::Upload::Zip { .. } => Vec::new(),
                };
                c.import_library(upload).await.map(|j| (Box::new(j), skipped)).map_err(|e| (true, err(e)))
            },
            move |r| Message::ImportSent(session, r),
        )
    }

    fn load_jobs(&self) -> Task<Message> {
        let (c, session) = (self.client.clone(), self.session_gen);
        Task::perform(async move { c.jobs(th::JOBS_LIMIT).await.map_err(err) }, move |r| Message::JobsLoaded(session, r))
    }

    /// Jobs still queued or running (the Activity badge).
    pub(crate) fn busy_jobs(&self) -> usize {
        self.jobs.ready().map_or(0, |j| j.iter().filter(|j| matches!(j.status.as_str(), "queued" | "running")).count())
    }

    fn load_whoami(&self) -> Task<Message> {
        let (c, session) = (self.client.clone(), self.session_gen);
        Task::perform(async move { c.whoami().await.map_err(err) }, move |r| Message::WhoAmILoaded(session, r))
    }

    /// Refused: the history may have been encrypted since the sign-in, and only a password opens it now. Or the session is over,
    /// which a song's stream only gives as a number. A proxy answers 502 and the like for a server that is gone, and so does Tapedeck
    /// when YouTube fails (500 is only ever its own): ask which.
    fn ask_if_refused(&mut self, e: &str) -> Task<Message> {
        if signed_out(e) {
            return self.session_over(SIGNED_OUT);
        }
        if e.contains("server said 5") && !e.contains("server said 500") && self.offline.is_none() {
            let (c, session) = (self.client.clone(), self.session_gen);
            return Task::perform(async move { c.health().await.is_ok() }, move |up| Message::StillThere(session, up));
        }
        if e.contains("403") || e.contains("401") { self.load_whoami() } else { Task::none() }
    }

    /// The server ended this session, nobody here did: the sign-in page says why, and a jam this person hosts goes on.
    pub(crate) fn session_over(&mut self, why: &str) -> Task<Message> {
        let who = self.account_id().unwrap_or_default().to_owned();
        self.social.jam = None;
        let out = self.update(Message::SignOut);
        self.login.3 = Some(why.to_owned());
        self.session_ended = Some(who);
        out
    }

    /// The signed-in account, once the server said which it is.
    pub fn account_id(&self) -> Option<&str> {
        self.whoami.as_ref().map(|w| w.account.as_str())
    }

    /// What this account may do here; a server without such a setting allows everything.
    pub(crate) fn may(&self) -> tapedeck_core::May {
        self.whoami.as_ref().and_then(|w| w.may).unwrap_or_default()
    }

    /// How to download this, where the person may.
    pub(crate) fn download_of(&self, t: &Track) -> Option<DownloadItem> {
        self.may().download.then(|| download_item(t)).flatten()
    }

    /// Owner scope, which every person has and an agent doesn't: their own history and data are offered.
    pub(crate) fn is_owner(&self) -> bool {
        self.whoami.as_ref().is_some_and(|w| w.scope == "owner")
    }

    pub(crate) fn search_filters(&self) -> &'static [Filter] {
        if self.full_search { &Filter::ALL } else { &[Filter::All, Filter::Songs, Filter::Albums, Filter::Artists] }
    }

    /// The server's owner, who alone hides things from agents and says what agents may do.
    pub(crate) fn owns_server(&self) -> bool {
        self.is_owner() && self.whoami.as_ref().is_some_and(|w| w.account == "owner")
    }

    /// May open the admin dashboard. A server without one sends no role.
    pub(crate) fn is_admin(&self) -> bool {
        self.whoami.as_ref().and_then(|w| w.role.as_deref()).is_some_and(|r| matches!(r, "owner" | "admin"))
    }

    pub(crate) fn nav_depth(&self) -> (usize, usize) {
        (self.history.len(), self.forward.len())
    }

    pub fn ready_for_handoff(&self) -> bool {
        self.client.token().is_some() && self.offline.is_none() && self.onboarding.is_none()
    }

    /// While this is true the jam's server says what plays here.
    pub fn in_jam(&self) -> bool {
        self.social.jam.is_some()
    }

    /// The deleted playlist whose Undo still shows: the server hasn't been asked yet.
    pub fn waiting_delete(&self) -> Option<&str> {
        self.pl_undo.as_ref().map(|(row, _)| row.id.as_str())
    }

    /// Host commands use the normal queue and audio backend without being mistaken for manual input.
    pub fn handoff(&mut self, track: Option<Track>, seconds: Option<f64>, paused: bool) -> Task<Message> {
        let load = if let Some(track) = track {
            self.play_seq += 1;
            let effects = self.queue.play_list(&[track], 0, self.position);
            self.run(effects)
        } else { Task::none() };
        if let Some(seconds) = seconds {
            self.held_at_end = false;
            self.seek_drag = None;
            self.position = seconds;
            self.audio.seek(seconds);
        }
        if paused {
            self.queue.on_pause();
        }
        if self.audio.is_playing() == paused {
            if paused { self.audio.pause(); } else { self.audio.play(); }
        }
        load
    }

    /// Which signed-in session this is: an answer from an earlier one is dropped.
    pub(crate) fn session(&self) -> u64 {
        self.session_gen
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn current_index(&self) -> Option<usize> {
        self.queue.current_index()
    }

    pub fn position(&self) -> f64 {
        self.position
    }

    /// The song playing or paused now (for the system's Now Playing).
    pub fn current_track(&self) -> Option<&Track> {
        self.queue.current()
    }

    /// The sleep timer waits for the end of the song that plays.
    pub fn sleeps_after_song(&self) -> bool {
        self.sleep == Some(Timer::EndOfSong)
    }

    /// Audio is playing (not paused).
    pub fn audio_playing(&self) -> bool {
        self.audio.is_playing()
    }

    /// The playing song's length once the audio knows it.
    pub fn audio_duration(&self) -> Option<f64> {
        if self.books.player.on() { Some(self.books.player.length()) } else { self.audio.duration() }
    }

    /// The position the seek rail and time show: where it is dragged, else where audio is.
    pub(crate) fn shown_position(&self) -> f64 {
        self.dragged_to().unwrap_or(self.position)
    }

    fn dragged_to(&self) -> Option<f64> {
        let playing = self.queue.current().and_then(|t| t.video_id.as_ref());
        self.seek_drag.as_ref().filter(|(song, _)| song.as_ref() == playing).map(|(_, s)| *s)
    }

    pub fn feed(&self) -> Option<&Feed> {
        self.feed.ready()
    }

    /// The phone layout: header, pill row, page and a small capsule.
    pub(crate) fn narrow(&self) -> bool {
        self.window.width < th::NARROW_BELOW
    }

    /// Your Library shows only its covers: picked by hand, or in a window too narrow for the full list.
    pub(crate) fn rail(&self) -> bool {
        self.rail_pick.unwrap_or(self.window.width < th::RAIL_BELOW)
    }

    /// The right panel is open: only when asked for, and in a window with room for it.
    pub(crate) fn column_shown(&self) -> bool {
        !self.column_hidden && !self.narrow() && self.window.width >= th::COLLAPSE_BELOW
    }

    pub(crate) fn right_shown(&self) -> Option<RightPanel> {
        self.column_shown().then_some(self.right)
    }

    // ------------------------------------------------------------ what `social` needs of the player

    /// Play `tracks` from `i` in this app's own queue.
    pub(crate) fn start_here(&mut self, tracks: &[Track], i: usize) -> Task<Message> {
        let fx = self.queue.play_list(tracks, i, self.position);
        self.run(fx)
    }

    pub(crate) fn seek_here(&mut self, s: f64) {
        self.held_at_end = false;
        self.audio.seek(s);
        self.position = s;
    }

    /// The song never made a sound: its stream could not be loaded. The backend calls that finished too.
    fn failed_to_start(&self) -> bool {
        !self.reported_playing && self.audio.error().is_some()
    }

    /// The song here failed, at its start or later: it has no decoder left, and only loading it again can play it.
    pub(crate) fn audio_failed(&self) -> bool {
        self.audio.error().is_some()
    }

    /// The music stopped because the last song ended, and Play has nothing to go on to. When the sleep timer stopped it, Autoplay
    /// was not asked at the end: Play does that.
    fn queue_over(&self) -> bool {
        let ended = if self.held_at_end { !self.queue.autoplay() } else { self.audio.is_finished() };
        ended && !self.audio.is_playing() && !self.failed_to_start() && self.queue.is_last()
    }

    pub(crate) fn play_state(&mut self, on: bool) {
        match (on, self.audio.is_playing()) {
            (true, false) => self.audio.play(),
            (false, true) => {
                self.audio.pause();
                if !self.books.player.on() {
                    self.audio.set_speed(1.0);
                }
                self.disable_smart_repeat();
                self.queue.on_pause();
            }
            _ => {}
        }
    }

    /// True if the connected server advertises capability `name` in `/api/status` (or `/api/health`).
    #[allow(dead_code)]
    pub(crate) fn has_feature(&self, name: &str) -> bool {
        self.status.ready().is_some_and(|s| s.has_feature(name))
            || self.login_health.ready().is_some_and(|h| h.has_feature(name))
    }

    /// Disable Smart Repeat (called on pause, track switch, stop, or Jam entry).
    pub(crate) fn disable_smart_repeat(&mut self) {
        self.smart_repeat = false;
        self.smart_repeat_loading = false;
        self.smart_repeat_scheduler = None;
    }

    /// Clear Smart Repeat and any cached plan for the previous track.
    fn clear_smart_repeat_track(&mut self) {
        self.disable_smart_repeat();
        self.smart_repeat_plan = None;
        self.smart_repeat_track = None;
    }

    pub(crate) fn is_track_taste_excluded(&self, id: &str) -> bool {
        self.taste_exclusions
            .ready()
            .is_some_and(|l| l.iter().any(|e| e.kind == "track" && e.target_id == id))
    }

    pub(crate) fn is_playlist_taste_excluded(&self, id: &str) -> bool {
        self.taste_exclusions
            .ready()
            .is_some_and(|l| l.iter().any(|e| e.kind == "playlist" && e.target_id == id))
    }

    #[allow(dead_code)]
    pub(crate) fn is_artist_blocked(&self, key: &str) -> bool {
        self.taste_blocklist
            .ready()
            .is_some_and(|l| l.iter().any(|b| b.kind == "artist" && b.key == key))
    }

    #[allow(dead_code)]
    pub(crate) fn is_genre_blocked(&self, key: &str) -> bool {
        self.taste_blocklist
            .ready()
            .is_some_and(|l| l.iter().any(|b| b.kind == "genre" && b.key == key))
    }

    pub(crate) fn load_taste_controls(&mut self) -> Task<Message> {
        let session = self.session_gen;
        let (c1, c2) = (self.client.clone(), self.client.clone());
        if !matches!(self.taste_exclusions, Load::Ready(_)) {
            self.taste_exclusions = Load::Loading;
        }
        if !matches!(self.taste_blocklist, Load::Ready(_)) {
            self.taste_blocklist = Load::Loading;
        }
        Task::batch([
            Task::perform(async move { c1.taste_exclusions().await.map_err(err) }, move |r| {
                Message::TasteExclusionsLoaded(session, r)
            }),
            Task::perform(async move { c2.taste_blocklist().await.map_err(err) }, move |r| {
                Message::TasteBlocklistLoaded(session, r)
            }),
        ])
    }

    pub(crate) fn enter_flows(&mut self) -> Task<Message> {
        self.flow_route = Some(FlowRoute::List);
        self.selected_tracks.clear();
        self.selection_anchor = None;
        self.load_flows()
    }

    pub(crate) fn enter_flow_detail(&mut self, id: String) -> Task<Message> {
        self.flow_route = Some(FlowRoute::Detail(id.clone()));
        self.selected_tracks.clear();
        self.selection_anchor = None;
        let session = self.session_gen;
        if self.active_flow.ready().is_none_or(|f| f.id != id) {
            self.active_flow = Load::Loading;
        }
        let c = self.client.clone();
        let of = id.clone();
        Task::perform(async move { c.flow(&id).await.map_err(err) }, move |r| {
            Message::FlowLoaded(session, of.clone(), r)
        })
    }

    fn load_flows(&mut self) -> Task<Message> {
        let session = self.session_gen;
        if !matches!(self.flows, Load::Ready(_)) {
            self.flows = Load::Loading;
        }
        let c = self.client.clone();
        Task::perform(async move { c.flows().await.map_err(err) }, move |r| {
            Message::FlowsLoaded(session, r)
        })
    }

    pub(crate) fn queue_tracks(&self) -> &[Track] {
        self.queue.tracks()
    }

    pub(crate) fn queue_mirror(&mut self, tracks: Vec<Track>, index: Option<usize>, auto: HashSet<String>, same: bool, paused: bool) -> Task<Message> {
        let fx = self.queue.mirror(tracks, index, auto, same, paused);
        // A new song asks for its own covers first, then these.
        let covers = if same || self.queue.current().is_none() { self.want_queue_covers(0) } else { Task::none() };
        Task::batch([self.run(fx), covers])
    }

    pub(crate) fn queue_unmirror(&mut self) {
        self.playing_from = None;
        self.queue.unmirror();
    }

    pub(crate) fn set_playing_from(&mut self, from: Option<String>) {
        self.playing_from = from;
    }

    pub(crate) fn close_menus(&mut self) {
        self.menu = None;
    }

    pub(crate) fn route_is_shared(&self, code: &str) -> bool {
        matches!(&self.route, Route::SharedList(c) if c == code)
    }

    pub(crate) fn reload_playlists(&mut self) -> Task<Message> {
        self.load_my_playlists()
    }

    pub(crate) fn relayout_home(&mut self) {
        self.layout_shelves();
    }

    pub(crate) fn open_right(&mut self, which: RightPanel) -> Task<Message> {
        if self.window.width < th::COLLAPSE_BELOW {
            return Task::none();
        }
        self.column_hidden = false;
        self.right = which;
        self.panels_moved()
    }

    /// The page got wider or narrower.
    fn panels_moved(&mut self) -> Task<Message> {
        self.layout_quick_cols();
        self.layout_shelves();
        let panel = match self.right_shown() {
            Some(RightPanel::Queue) => self.want_queue_covers(0),
            Some(RightPanel::NowPlaying) => self.want_cover(self.queue.current().and_then(|t| t.cover.clone()), PX_LARGE),
            _ => Task::none(),
        };
        Task::batch([self.want_discover_covers(), panel])
    }

    /// A number that changes when another page shows, so it can fade in (typing in Search is not another page).
    pub(crate) fn page_key(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        std::mem::discriminant(&self.route).hash(&mut h);
        if let Route::Album(id) | Route::Artist(id) | Route::Playlist(id) | Route::MyPlaylist(id) | Route::Shelf(id) | Route::SharedList(id) | Route::Book(id) | Route::Podcast(id) =
            &self.route
        {
            id.hash(&mut h);
        }
        h.finish()
    }

    /// What Your Library lists beside the playlists: downloads and likes for their counts, and Profile, which has
    /// the playlists' covers and the artists played most.
    fn load_sidebar(&mut self) -> Task<Message> {
        let session = self.session_gen;
        let a = self.client.clone();
        Task::batch([
            Task::perform(async move { a.library(5000).await.map_err(err) }, move |r| Message::LibraryLoaded(session, r)),
            self.load_likes(),
            self.load_profile(),
            self.books_load(),
        ])
    }

    fn load_profile(&self) -> Task<Message> {
        let (session, c) = (self.session_gen, self.client.clone());
        Task::perform(async move { c.profile().await.map_err(err) }, move |r| Message::ProfileLoaded(session, r))
    }

    /// What is made from the listening history: Home, and the artists played most in Your Library.
    fn load_from_history(&mut self) -> Task<Message> {
        Task::batch([self.load_feed(false), self.load_profile()])
    }

    /// The liked songs. What the answer says about a heart counts unless that heart changes from now on, or its press is
    /// still on its way.
    fn load_likes(&mut self) -> Task<Message> {
        self.hearts.retain(|_, waiting| *waiting);
        let (c, session) = (self.client.clone(), self.session_gen);
        Task::perform(async move { c.likes().await.map_err(err) }, move |r| Message::LikesLoaded(session, r))
    }

    fn set_liked(&mut self, v: &str, on: bool) {
        self.liked.insert(v.to_owned(), on);
        self.hearts.entry(v.to_owned()).or_default();
    }

    /// The server answered what was sent about this heart. False when nothing waits for that any more.
    fn heart_answered(&mut self, t: &Track) -> bool {
        t.video_id.as_ref().and_then(|v| self.hearts.get_mut(v)).is_some_and(std::mem::take)
    }

    /// Albums and artists for Your Library, from what is downloaded and what is played most.
    fn layout_sidebar(&mut self) -> Task<Message> {
        let owned = self.library.ready().map_or(&[][..], |v| v.as_slice());
        let mut albums: Vec<Track> = Vec::new();
        let mut artists: Vec<Track> = Vec::new();
        for t in owned {
            if let (Some(id), Some(name)) = (&t.album_id, &t.album)
                && !albums.iter().any(|a| a.album_id.as_ref() == Some(id))
            {
                albums.push(Track { title: name.clone(), album_id: Some(id.clone()), kind: Kind::Album, artists: t.artists.clone(), cover: t.cover.clone(), ..Default::default() });
            }
        }
        for a in self.profile.ready().map_or(&[][..], |p| p.top_artists.as_slice()) {
            if a.artist_id.is_some() {
                artists.push(Track { title: a.name.clone(), artist_id: a.artist_id.clone(), kind: Kind::Artist, cover: a.cover.clone(), ..Default::default() });
            }
        }
        self.side_albums = albums;
        self.side_artists = artists;
        self.layout_shelves();
        self.want_side_covers()
    }

    /// The covers of one of the person's playlists. An older server sends none with the list, only Profile's for the newest ones.
    pub(crate) fn playlist_covers(&self, id: &str) -> &[String] {
        let listed = self.my_playlists.ready().and_then(|l| l.iter().find(|r| r.id == id)?.covers.as_deref());
        let profile = || self.profile.ready().and_then(|p| p.playlists.iter().find(|c| c.id == id)).map(|c| c.covers.as_slice());
        listed.or_else(profile).unwrap_or(&[])
    }

    pub(crate) fn side_filters(&self) -> Vec<SideFilter> {
        let mut v = vec![SideFilter::Playlists];
        let shelves = &self.books.shelves;
        // Signed out there: one row under Audiobooks leads to Settings.
        if !shelves.books.is_empty() || shelves.state == tapedeck_core::BookState::Expired {
            v.push(SideFilter::Books);
        }
        if !shelves.podcasts.is_empty() {
            v.push(SideFilter::Podcasts);
        }
        if !self.side_albums.is_empty() {
            v.push(SideFilter::Albums);
        }
        if !self.side_artists.is_empty() {
            v.push(SideFilter::Artists);
        }
        v
    }

    /// The signed-in person's picture, as a path on the server.
    pub(crate) fn my_avatar(&self) -> Option<String> {
        self.whoami.as_ref().and_then(|w| w.avatar.clone())
    }

    /// The picture in the sizes the bar and Profile draw it.
    fn want_avatar(&mut self) -> Task<Message> {
        let Some(p) = self.my_avatar() else { return Task::none() };
        self.covers.want([(p.clone(), PX_SHELF), (p, PX_LARGE)], true);
        self.pump_covers()
    }

    /// The line being sung, for the Now playing panel (only when the lyrics are already loaded).
    pub(crate) fn lyric_preview(&self) -> Option<String> {
        let (id, Load::Ready(Some(l))) = self.lyrics.as_ref()? else { return None };
        if !l.synced || self.queue.current()?.video_id.as_ref() != Some(id) {
            return None;
        }
        let i = self.lyric_line.0.unwrap_or(0);
        let lines: Vec<&str> = l.lines.iter().skip(i).take(3).map(|x| x.text.as_str()).filter(|t| !t.trim().is_empty()).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// The open page's name, as the player's "Next from" shows it.
    pub(crate) fn page_title(&self) -> Option<String> {
        Some(match &self.route {
            Route::Library => "Downloads".to_owned(),
            Route::Likes => "Liked Songs".to_owned(),
            Route::Album(_) => self.album.ready()?.title.clone(),
            Route::Artist(_) => self.artist.ready()?.name.clone(),
            Route::Playlist(_) => self.playlist.ready()?.title.clone(),
            Route::MyPlaylist(_) => self.open_playlist()?.name.clone(),
            Route::Shelf(id) => self.shelf_of(id)?.title.clone(),
            Route::SharedList(_) => self.social.open.ready()?.name.clone(),
            Route::Search => self.search_q.trim().to_owned(),
            _ => return None,
        })
    }

    /// The song that plays came from the open page.
    pub(crate) fn page_plays(&self) -> bool {
        if matches!(self.route, Route::Book(_) | Route::Podcast(_)) {
            return self.book_page_plays();
        }
        self.queue.current().is_some()
            && self.playing_from.is_some()
            && self.playing_from == self.page_title()
            && self.list_rows().iter().any(|t| self.is_playing(t))
    }

    pub(crate) fn shelf_of(&self, id: &str) -> Option<&tapedeck_core::Shelf> {
        self.feed.ready()?.shelves.iter().find(|s| s.id == id)
    }

    pub(crate) fn is_liked(&self, t: &Track) -> bool {
        t.video_id.as_ref().and_then(|v| self.liked.get(v).copied()).unwrap_or(t.liked)
    }

    pub(crate) fn is_playing(&self, t: &Track) -> bool {
        t.video_id.is_some() && self.queue.current().is_some_and(|c| c.video_id == t.video_id)
    }

    pub(crate) fn duration(&self) -> f64 {
        self.audio_duration().or_else(|| self.queue.current().and_then(|t| t.duration).map(f64::from)).unwrap_or(0.0)
    }

    pub(crate) fn load_feed(&mut self, refresh: bool) -> Task<Message> {
        if refresh && self.feed_refreshing {
            return Task::none();
        }
        self.feed_seq += 1;
        self.feed_out = true;
        let seq = self.feed_seq;
        if refresh {
            self.feed_refreshing = true;
            self.feed_refresh_seq = seq;
        }
        if !matches!(self.feed, Load::Ready(_)) {
            self.feed = Load::Loading;
        }
        let session = self.session_gen;
        let c = self.client.clone();
        let tz = minutes_behind();
        Task::perform(async move { c.feed(refresh, tz).await.map_err(err) }, move |r| Message::FeedLoaded(session, seq, r))
    }

    /// Reload the page currently open without blanking already-shown content (⌘R).
    pub(crate) fn reload_current(&mut self) -> Task<Message> {
        let session = self.session_gen;
        match self.route.clone() {
            Route::Discover => self.load_feed(true),
            Route::Album(id) => {
                let c = self.client.clone();
                Task::perform(async move { c.album(&id).await.map_err(err) }, move |r| Message::AlbumLoaded(session, r))
            }
            Route::Artist(id) => {
                let c = self.client.clone();
                Task::perform(async move { c.artist(&id).await.map_err(err) }, move |r| Message::ArtistLoaded(session, r))
            }
            Route::Playlist(id) => {
                let c = self.client.clone();
                Task::perform(async move { c.playlist(&id).await.map_err(err) }, move |r| Message::PlaylistLoaded(session, r))
            }
            Route::MyPlaylist(id) => Task::batch([self.load_my_playlist(id), self.load_my_playlists()]),
            Route::Library => {
                let c = self.client.clone();
                Task::perform(async move { c.library(5000).await.map_err(err) }, move |r| Message::LibraryLoaded(session, r))
            }
            Route::Likes => self.load_likes(),
            Route::History => {
                let c = self.client.clone();
                Task::perform(async move { c.history(th::HISTORY_LIMIT).await.map_err(err) }, move |r| Message::HistoryLoaded(session, r))
            }
            Route::Book(id) => self.book_enter(id),
            Route::Podcast(id) => self.show_enter(id),
            Route::TurnedDown => self.load_turned_down(),
            Route::Activity => self.load_jobs(),
            Route::System => {
                let c = self.client.clone();
                Task::batch([
                    self.load_status(),
                    self.load_jobs(),
                    Task::perform(async move { c.proxy_status().await.map_err(err) }, move |r| Message::ProxyLoaded(session, r)),
                ])
            }
            Route::Privacy | Route::Settings => {
                let c = self.client.clone();
                let c2 = c.clone();
                let c3 = c.clone();
                Task::batch([
                    Task::perform(async move { c.permissions().await.map_err(err) }, move |r| Message::PermissionsLoaded(session, r)),
                    Task::perform(async move { c2.private_rules().await.map_err(err) }, move |r| Message::RulesLoaded(session, r)),
                    Task::perform(async move { c3.privacy_settings().await.map_err(err) }, move |r| Message::PrivacySettingsLoaded(session, r)),
                    self.load_status(),
                    self.load_turned_down(),
                    self.book_account_load(),
                ])
            }
            Route::Profile => {
                let c = self.client.clone();
                Task::batch([
                    Task::perform(async move { c.profile().await.map_err(err) }, move |r| Message::ProfileLoaded(session, r)),
                    self.load_recap(),
                ])
            }
            Route::Import => self.load_import(),
            Route::Shelf(_) => self.load_feed(true),
            Route::Friends => self.social_load(),
            Route::SharedList(code) => self.shared_enter(code),
            Route::Admin => self.admin_enter(),
            Route::Collection => Task::batch([self.load_my_playlists(), self.load_sidebar()]),
            Route::Login | Route::Search | Route::Queue | Route::NowPlaying => Task::none(),
        }
    }

    /// Ask for Profile's recap for `profile_period`, months ending at this Mac's midnight.
    fn load_recap(&mut self) -> Task<Message> {
        if !matches!(self.recap, Load::Ready(_)) {
            self.recap = Load::Loading;
        }
        let (session, period, c) = (self.session_gen, self.profile_period.clone(), self.client.clone());
        let tz = minutes_behind();
        Task::perform(async move { (period.clone(), c.recap(&period, tz).await.map_err(err)) }, move |(p, r)| {
            Message::RecapLoaded(session, p, r)
        })
    }

    /// Queue one cover (a page's hero art) at `px`, ahead of everything waiting.
    pub(crate) fn want_cover(&mut self, cover: Option<String>, px: u32) -> Task<Message> {
        let Some(c) = cover else { return Task::none() };
        self.covers.want([(c, px)], true);
        self.pump_covers()
    }

    /// Queue covers of `tracks` at `px`; `visible` ones go ahead of everything waiting.
    pub(crate) fn want_covers<'a>(
        &mut self,
        tracks: impl IntoIterator<Item = &'a Track>,
        px: u32,
        visible: bool,
    ) -> Task<Message> {
        let keys = tracks.into_iter().filter_map(|t| t.cover.clone()).map(|c| (c, px));
        self.covers.want(keys, visible);
        self.pump_covers()
    }

    /// Start disk-cached cover batches (zero network slots, one redraw per batch) and network fetches.
    fn pump_covers(&mut self) -> Task<Message> {
        let mut tasks: Vec<Task<Message>> = Vec::new();
        let session = self.session_gen;
        let cached = self.covers.take_cached(|k| self.client.cover_url(&k.0, k.1));
        if !cached.is_empty() {
            tasks.push(Task::perform(covers::load_cached_batch(cached), move |b| Message::CoversBatchLoaded(session, b)));
        }
        for key in self.covers.next_fetches() {
            let url = self.client.cover_url(&key.0, key.1);
            if key.1 == PX_TINT {
                tasks.push(Task::perform(covers::fetch_tint(url), move |r| Message::TintLoaded(key.0.clone(), r)));
            } else {
                tasks.push(Task::perform(covers::fetch(url), move |r| Message::CoverLoaded(key.clone(), r)));
            }
        }
        Task::batch(tasks)
    }

    /// Covers of the Home shelves in the window, first, then of the shelves just below and above it. Not the whole
    /// feed: more covers than the cache holds would push out the ones on screen.
    fn want_discover_covers(&mut self) -> Task<Message> {
        let Some(feed) = self.feed.ready() else { return Task::none() };
        let (top, h) = self.discover_view;
        let mut visible: Vec<(Track, u32)> = Vec::new();
        let mut near: Vec<(Track, u32)> = Vec::new();
        for (k, &si) in self.home_rows.iter().enumerate() {
            let Some(s) = feed.shelves.get(si) else { continue };
            let y = self.shelf_y.0.get(k).copied().unwrap_or(0.0);
            let within = |slack: f32| y < top + h + slack && y + th::SHELF + th::SECTION_GAP > top - slack;
            if !within(h) {
                continue;
            }
            let (px, items): (u32, Vec<&Track>) = if is_rows_shelf(&s.id) {
                (PX_SMALL, s.items.iter().take(QUICK_PICKS).collect())
            } else if is_mix(&s.id) {
                (PX_SHELF, feed.shelves.iter().filter(|m| is_mix(&m.id)).filter_map(|m| m.items.first()).collect())
            } else {
                (PX_SHELF, s.items.iter().collect())
            };
            let dst = if within(0.0) { &mut visible } else { &mut near };
            dst.extend(items.into_iter().map(|t| (t.clone(), px)));
        }
        let mut tasks = Vec::new();
        for (list, front) in [(&visible, true), (&near, false)] {
            for px in [PX_SMALL, PX_SHELF] {
                let v: Vec<&Track> = list.iter().filter(|(_, p)| *p == px).map(|(t, _)| t).collect();
                tasks.push(self.want_covers(v, px, front));
            }
        }
        Task::batch(tasks)
    }

    /// Covers of the Your Library rows in (and just around) its window, and of the playlists among Home's shortcuts.
    fn want_side_covers(&mut self) -> Task<Message> {
        let (top, h) = self.side_view;
        let first = ((top / th::SIDE_ITEM) as usize).saturating_sub(4);
        let n = (h / th::SIDE_ITEM) as usize + 9;
        let mut covers: Vec<String> = Vec::new();
        for r in self.side_routes().into_iter().skip(first).take(n).chain(self.home_tiles()) {
            match &r {
                Route::MyPlaylist(id) => {
                    covers.extend(self.playlist_covers(id).iter().take(4).cloned());
                    covers.extend(self.social.with_me.iter().filter(|x| x.id.as_ref() == Some(id)).flat_map(|x| x.covers.iter().take(4).cloned()));
                }
                Route::SharedList(code) => covers.extend(self.social.with_me.iter().filter(|x| x.code.as_ref() == Some(code)).flat_map(|x| x.covers.iter().take(4).cloned())),
                Route::Album(id) => covers.extend(self.side_albums.iter().filter(|t| t.album_id.as_ref() == Some(id)).filter_map(|t| t.cover.clone())),
                Route::Book(id) => covers.extend(self.books.shelves.books.iter().filter(|b| b.id == *id).filter_map(|b| b.cover.clone())),
                Route::Podcast(id) => covers.extend(self.books.shelves.podcasts.iter().filter(|s| s.id == *id).filter_map(|s| s.cover.clone())),
                Route::Artist(id) => covers.extend(self.side_artists.iter().filter(|t| t.artist_id.as_ref() == Some(id)).filter_map(|t| t.cover.clone())),
                _ => {}
            }
        }
        self.covers.want(covers.into_iter().map(|c| (c, PX_SHELF)), false);
        self.pump_covers()
    }

    /// How many cards fit side by side in the page (skeletons and grids).
    pub(crate) fn cards_per_page(&self) -> usize {
        let room = self.panel_width() - 2.0 * (th::PANEL_INSET_L - th::CARD_PAD);
        ((room / (th::COVER_SHELF + th::SHELF_GAP)).floor() as usize).max(1)
    }

    /// Quick picks columns: three, or two where three would cut every title.
    pub(crate) fn quick_n(&self) -> usize {
        if self.panel_width() >= th::TILE_COLS_WIDE { 3 } else { 2 }
    }

    /// Quick picks columns as the design's CSS grid sizes them (`repeat(3, 1fr)`, gap 14):
    /// each column at least as wide as its widest row's content, the rest shared equally.
    fn layout_quick_cols(&mut self) {
        let Some(s) = self.feed.ready().and_then(|f| f.shelves.iter().find(|s| is_rows_shelf(&s.id))) else { return };
        let items: Vec<&Track> = s.items.iter().take(QUICK_PICKS).collect();
        let mut min = [0.0f32; 3];
        for (k, t) in items.iter().enumerate() {
            let text = crate::widgets::text_width(&t.title, th::TITLE).max(crate::widgets::text_width(&t.artist_line(), th::SECONDARY));
            let time = crate::widgets::text_width(&t.duration.map(|d| crate::widgets::fmt_time(d as f64)).unwrap_or_default(), th::NUM);
            let row = th::S8 + th::COVER_QUICK + th::S12 + text + th::S12 + time + th::QUICK_PAD_R;
            min[k % 3] = min[k % 3].max(row.ceil());
        }
        let grid = self.panel_width() - (th::PANEL_INSET_L - th::S8) - th::PANEL_INSET_R - 2.0 * th::S14;
        // Two columns share the width; three size to their songs.
        self.quick_cols = if self.quick_n() == 3 { fr_columns(min, grid) } else { [0.0; 3] };
    }

    /// Width of the page: the window less Your Library, the right panel and the gaps between them.
    pub(crate) fn panel_width(&self) -> f32 {
        if self.narrow() {
            return self.window.width;
        }
        let side = if self.rail() { th::RAIL_W } else { th::SIDEBAR_W } + th::SHELL_GAP;
        let right = if self.column_shown() { th::RIGHT_W + th::SHELL_GAP } else { 0.0 };
        self.window.width - 2.0 * th::SHELL_GAP - side - right
    }

    fn layout_shelves(&mut self) {
        let tiles = self.home_tiles().len();
        let cols = self.tile_cols();
        let grid = tiles.div_ceil(cols) as f32 * (th::TILE_H + th::S8);
        self.home_head = th::HOME_HELLO + if tiles > 0 { grid + th::SECTION_GAP - th::S8 } else { 0.0 };
        let Some(feed) = self.feed.ready() else { return };
        let mut rows = Vec::with_capacity(feed.shelves.len());
        let mut mixes = false;
        for (si, s) in feed.shelves.iter().enumerate() {
            if is_mix(&s.id) && std::mem::replace(&mut mixes, true) {
                continue; // its card is in the row of mixes
            }
            rows.push(si);
        }
        // Your mixes first, as Spotify's home puts what is made for you at the top.
        if let Some(k) = rows.iter().position(|&si| is_mix(&feed.shelves[si].id)) {
            rows[..=k].rotate_right(1);
        }
        // What friends play comes right after what is made for you, when anyone shares.
        if self.social.friends.ready().is_some_and(|f| !f.friends.is_empty()) {
            rows.insert(rows.len().min(1), FRIENDS_ROW);
        }
        let mut y = self.home_head;
        let mut ys = Vec::with_capacity(rows.len());
        for &si in &rows {
            ys.push(y);
            y += feed.shelves.get(si).map_or(th::SHELF, |s| shelf_height(&s.id)) + th::SECTION_GAP;
        }
        self.shelf_y = (ys, y);
        self.home_rows = rows;
    }

    /// Home's shortcut tiles in a row.
    pub(crate) fn tile_cols(&self) -> usize {
        if self.panel_width() >= th::TILE_COLS_WIDE { 4 } else { 2 }
    }

    /// Where Home's shortcut tiles lead: Liked Songs, Downloads, the newest playlists, then today's mixes.
    pub(crate) fn home_tiles(&self) -> Vec<Route> {
        let mut v = vec![Route::Likes];
        if self.library.ready().is_some_and(|l| !l.is_empty()) {
            v.push(Route::Library);
        }
        v.extend(self.my_playlists.ready().map_or(&[][..], |l| l.as_slice()).iter().take(4).map(|p| Route::MyPlaylist(p.id.clone())));
        v.extend(self.feed.ready().map_or(&[][..], |f| f.shelves.as_slice()).iter().filter(|s| is_mix(&s.id)).map(|s| Route::Shelf(s.id.clone())));
        // Whole rows only, and never more than three of them.
        let cols = self.tile_cols();
        v.truncate(th::HOME_TILES.min(3 * cols));
        if v.len() > cols {
            v.truncate(v.len() / cols * cols);
        }
        v
    }

    pub fn toast(&mut self, text: String) -> Task<Message> {
        self.toast_for(text, motion::TOAST_STAY)
    }

    /// One with a button stays as long as an error does: there has to be time to reach it.
    fn toast_for(&mut self, text: String, stay: Duration) -> Task<Message> {
        self.toast_seq += 1;
        let id = self.toast_seq;
        self.toast = Some((id, text, Instant::now()));
        self.toast_retry = None;
        self.toast_action = None;
        Task::perform(sleep(stay), move |_| Message::ToastExpired(id))
    }

    /// A toast from the desktop shell.
    pub fn say(&mut self, text: String) -> Task<Message> {
        self.toast(text)
    }

    /// A toast with Retry and close that stays 6 s (states.png, Error).
    pub(crate) fn error_toast(&mut self, text: String, retry: Message) -> Task<Message> {
        self.toast_seq += 1;
        let id = self.toast_seq;
        self.toast = Some((id, text, Instant::now()));
        self.toast_retry = Some(retry);
        self.toast_action = None;
        Task::perform(sleep(motion::ERROR_TOAST_STAY), move |_| Message::ToastExpired(id))
    }

    /// The server stopped answering: show the banner and check `/api/health` every 5 s.
    pub(crate) fn go_offline(&mut self) {
        if self.offline.is_none() {
            self.offline = Some(Offline { next: Instant::now() + Duration::from_secs(th::OFFLINE_RETRY_S), checking: false });
        }
    }

    fn check_health_now(&mut self) -> Task<Message> {
        let Some(o) = &mut self.offline else { return Task::none() };
        o.checking = true;
        let c = self.client.clone();
        Task::perform(async move { c.health().await.map_err(err) }, Message::HealthChecked)
    }

    /// Fetch the 64 px cover for the playing track and compute its tint off the UI thread,
    /// through the cover queue (ahead of everything waiting) so it counts toward its limit.
    fn retint(&mut self) -> Task<Message> {
        let cover = self.queue.current().and_then(|t| t.cover.clone());
        if cover == self.tint.cover {
            return Task::none();
        }
        self.tint.cover = cover.clone();
        match cover {
            None => {
                self.set_tint((th::FALLBACK_A, th::FALLBACK_B));
                Task::none()
            }
            Some(c) => {
                self.covers.want([(c, PX_TINT)], true);
                self.pump_covers()
            }
        }
    }

    fn set_tint(&mut self, to: (Color, Color)) {
        let now = Instant::now();
        self.tint.from = self.tint.now(now);
        self.tint.to = to;
        self.tint.start = now;
    }

    /// Run what the queue asked for.
    pub(crate) fn run(&mut self, effects: Vec<Effect>) -> Task<Message> {
        self.run_effects(effects, None).0
    }

    /// Run queue effects; if `gapless_url` matches an `Effect::Load`'s stream URL, advance UI
    /// metadata/artwork/lyrics without re-calling `audio.load()` because the backend already
    /// swapped seamlessly into that preloaded decoder at EOF.
    fn run_effects(&mut self, effects: Vec<Effect>, gapless_url: Option<&str>) -> (Task<Message>, bool) {
        let mut tasks = Vec::new();
        let mut gapless_matched = false;
        for fx in effects {
            match fx {
                Effect::Load { video_id, play, .. } => {
                    tasks.push(self.book_leave());
                    // A new try: an old failure of this song must not keep its next failure quiet.
                    self.row_errors.remove(&video_id);
                    self.preloaded_next = None;
                    self.audio.set_speed(1.0);
                    let url = self.client.stream_url(&video_id);
                    let seamless = gapless_url.is_some_and(|g| g == url);
                    let t0 = Instant::now();
                    if seamless {
                        gapless_matched = true;
                    } else {
                        self.audio.load(&url);
                    }
                    if !play {
                        self.audio.pause();
                    }
                    tasks.push(self.track_began());
                    if seamless {
                        self.position = self.audio.position();
                    }
                    if self.perf {
                        self.first_sound = (!seamless).then_some(t0);
                        eprintln!("perf: track change took {:.2} ms on the UI thread", t0.elapsed().as_secs_f64() * 1e3);
                    }
                }
                Effect::LoadBook { play, .. } => {
                    tasks.push(self.book_leave());
                    self.preloaded_next = None;
                    tasks.push(self.track_began());
                    tasks.push(self.book_open(play));
                }
                Effect::Report(track, event) => tasks.push(self.report(*track, event)),
                Effect::Prefetch(ids) => {
                    let c = self.client.clone();
                    tasks.push(Task::perform(async move { c.prefetch(&ids).await.ok() }, |_| Message::Ignore));
                }
                Effect::FetchAutoplay { after, exclude, generation } => {
                    let session = self.session_gen;
                    let c = self.client.clone();
                    tasks.push(Task::perform(
                        async move { c.autoplay(&after, &exclude, 10).await.map_err(err) },
                        move |r| Message::AutoplayLoaded(session, generation, r),
                    ));
                }
                Effect::Pause => self.audio.pause(),
                Effect::Stop => {
                    tasks.push(self.book_leave());
                    self.clear_smart_repeat_track();
                    self.audio.set_speed(1.0);
                    // Nothing left to play: a sleep timer would otherwise fire on whatever plays next.
                    self.sleep = None;
                    self.sleep_gain = 1.0;
                    self.audio.set_volume(self.volume);
                    self.audio.pause();
                    self.position = 0.0;
                    tasks.push(self.retint());
                }
                Effect::Toast(t) => tasks.push(self.toast(t)),
            }
        }
        (Task::batch(tasks), gapless_matched)
    }

    /// Another song or book is loaded: it starts from nothing, in its own colours.
    fn track_began(&mut self) -> Task<Message> {
        // Retry would load this one, not the song the toast is about.
        if matches!(self.toast_retry, Some(Message::RetryPlay)) {
            self.toast = None;
            self.toast_retry = None;
        }
        self.clear_smart_repeat_track();
        self.held_at_end = false;
        self.position = 0.0;
        self.reported_playing = false;
        self.track_start = Instant::now();
        self.lyric_line = (None, self.track_start);
        // Each call goes ahead of the one before: this song's big cover loads before the lists'.
        let rows = self.queue_covers(0);
        self.covers.want(rows, true);
        self.covers.want(self.queue.current().and_then(|t| t.cover.clone()).map(|c| (c, PX_LARGE)), true);
        // Last in, first out of the queue: the tint colours the whole window and takes the first free slot.
        let tint = self.retint();
        let covers = self.pump_covers();
        let lyrics = if self.route == Route::NowPlaying { self.load_lyrics() } else { Task::none() };
        Task::batch([tint, covers, lyrics])
    }

    /// Tell the server what happened to a song.
    fn report(&self, track: Track, event: tapedeck_core::Event) -> Task<Message> {
        let (c, session) = (self.client.clone(), self.session_gen);
        Task::perform(async move { c.event(&track, event).await.map(|_| ()).map_err(err) }, move |r| Message::Reported(session, r))
    }

    /// Covers of what a queue list draws: the playing song and the ones after it, from the `skip`th.
    fn queue_covers(&self, skip: usize) -> Vec<Key> {
        let rows = self.queue.current().into_iter().chain(self.upcoming().skip(skip).take(th::RIGHT_ROWS));
        rows.filter_map(|t| t.cover.clone()).map(|c| (c, PX_SMALL)).collect()
    }

    /// Asked for with each song, and again when a list opens, scrolls or changes: the cache may have dropped them since.
    fn want_queue_covers(&mut self, skip: usize) -> Task<Message> {
        let rows = self.queue_covers(skip);
        self.covers.want(rows, true);
        self.pump_covers()
    }

    /// Tracks after the playing one.
    pub(crate) fn upcoming(&self) -> impl Iterator<Item = &Track> {
        let from = self.queue.current_index().map_or(0, |i| i + 1);
        self.queue.tracks().iter().skip(from)
    }

    fn load_lyrics(&mut self) -> Task<Message> {
        let Some(id) = self.queue.current().and_then(|t| t.video_id.clone()) else { return Task::none() };
        if self.lyrics.as_ref().is_some_and(|(v, _)| *v == id) {
            // Opening Now Playing again asks once more for untimed or missing lyrics (if the wait hasn't yet).
            return self.retry_lyrics();
        }
        self.lyrics = Some((id.clone(), Load::Loading));
        self.ask_lyrics(id)
    }

    fn ask_lyrics(&self, id: String) -> Task<Message> {
        let c = self.client.clone();
        let id2 = id.clone();
        Task::perform(async move { c.lyrics(&id).await.map_err(err) }, move |r| Message::LyricsLoaded(id2.clone(), r))
    }

    /// The playing song's lyrics came back untimed, empty or not at all, and were not asked for twice yet.
    /// The server keeps such an answer only when every source answered, so a second ask can find timed lyrics.
    fn lyrics_worth_retry(&self) -> Option<String> {
        let (id, l) = self.lyrics.as_ref()?;
        let weak = match l {
            Load::Ready(Some(l)) => !l.synced,
            Load::Ready(None) | Load::Failed(_) => true,
            Load::Idle | Load::Loading => false,
        };
        let playing = self.queue.current().and_then(|t| t.video_id.as_deref()) == Some(id.as_str());
        (weak && playing && !self.lyrics_retried.contains(id)).then(|| id.clone())
    }

    /// Ask once more for the playing song's lyrics; what is shown stays until the answer comes.
    fn retry_lyrics(&mut self) -> Task<Message> {
        let Some(id) = self.lyrics_worth_retry() else { return Task::none() };
        self.lyrics_retried.insert(id.clone());
        self.ask_lyrics(id)
    }

    fn go(&mut self, route: Route) -> Task<Message> {
        if route != self.route {
            self.history.push(std::mem::replace(&mut self.route, route.clone()));
            self.forward.clear();
        }
        self.close_palette();
        self.enter(route)
    }

    /// Load what a route shows.
    fn enter(&mut self, route: Route) -> Task<Message> {
        self.hover = None;
        self.menu = None;
        self.card_menu = None;
        self.account = None;
        self.lock = None; // no password stays behind on a page that was left
        self.books.form = None;
        self.books.confirm = false;
        self.books.speed_menu = false;
        self.admin.forget_typed();
        if let Some(m) = &mut self.desktop_menu {
            m.open = false;
        }
        // The sleep and speaker menus close with the page they were opened on.
        self.sleep_menu = false;
        self.speakers = None;
        // A new playlist's name takes focus only on its own page (OpenNewPlaylist sets this after entering).
        self.pl_focus = false;
        self.selected_tracks.clear();
        self.selection_anchor = None;
        self.flow_route = None;
        self.list_view.0 = 0.0;
        self.book_page_opens();
        let c = self.client.clone();
        let reset = operation::scroll_to(list_id(), scrollable::AbsoluteOffset { x: None, y: Some(0.0) });
        let load = match route {
            // The server answers an old Home at once and makes the new one behind it, for the next time it is asked. So Home asks
            // each time it is opened, and shows what it has meanwhile.
            Route::Discover if !self.feed_out => self.load_feed(false),
            Route::Shelf(_) if !self.feed_out && !matches!(self.feed, Load::Ready(_)) => self.load_feed(false),
            Route::Album(id) => {
                let session = self.session_gen;
                let cached = if let Some(a) = self.album_cache.get(&id).cloned() {
                    let cover = self.want_cover(a.cover.clone(), PX_LARGE);
                    self.album = Load::Ready(a);
                    cover
                } else {
                    self.album = Load::Loading;
                    Task::none()
                };
                Task::batch([cached, Task::perform(async move { c.album(&id).await.map_err(err) }, move |r| Message::AlbumLoaded(session, r))])
            }
            Route::Artist(id) => {
                let session = self.session_gen;
                let cached = if let Some(a) = self.artist_cache.get(&id).cloned() {
                    let photo = self.want_cover(a.cover.clone(), PX_LARGE);
                    let songs = a.songs.clone();
                    self.artist = Load::Ready(a);
                    Task::batch([photo, self.want_covers(songs.iter(), PX_SMALL, true)])
                } else {
                    self.artist = Load::Loading;
                    Task::none()
                };
                Task::batch([cached, Task::perform(async move { c.artist(&id).await.map_err(err) }, move |r| Message::ArtistLoaded(session, r))])
            }
            Route::Playlist(id) => {
                let session = self.session_gen;
                let cached = if let Some(p) = self.playlist_cache.get(&id).cloned() {
                    let t = Task::batch([self.want_cover(p.cover.clone(), PX_LARGE), self.want_covers(p.tracks.iter().take(40), PX_SMALL, true)]);
                    self.playlist = Load::Ready(p);
                    t
                } else {
                    self.playlist = Load::Loading;
                    Task::none()
                };
                Task::batch([cached, Task::perform(async move { c.playlist(&id).await.map_err(err) }, move |r| Message::PlaylistLoaded(session, r))])
            }
            Route::MyPlaylist(id) => {
                self.pl_edit = None;
                self.pl_confirm = false;
                self.pl_hold = None;
                self.pl_missed = false;
                if self.my_playlist.ready().is_none_or(|p| p.id != id) {
                    self.my_playlist = Load::Loading;
                    self.my_rows.clear();
                }
                self.load_my_playlist(id)
            }
            Route::Library => {
                let session = self.session_gen;
                if !matches!(self.library, Load::Ready(_)) {
                    self.library = Load::Loading;
                }
                Task::perform(async move { c.library(5000).await.map_err(err) }, move |r| Message::LibraryLoaded(session, r))
            }
            Route::Likes => {
                self.unliked.clear();
                if !matches!(self.likes, Load::Ready(_)) {
                    self.likes = Load::Loading;
                }
                self.load_likes()
            }
            Route::Book(id) => self.book_enter(id),
            Route::Podcast(id) => self.show_enter(id),
            Route::TurnedDown => self.load_turned_down(),
            Route::NowPlaying => {
                if self.np_tab == NpTab::UpNext {
                    let rows = self.queue_covers(0);
                    self.covers.want(rows, true);
                }
                let cover = self.queue.current().and_then(|t| t.cover.clone());
                self.covers.want(cover.map(|c| (c, PX_LARGE)), true);
                Task::batch([self.load_lyrics(), self.pump_covers()])
            }
            // Opening the login page checks the address in the form at once.
            Route::Login => self.update(Message::CheckHealth(self.health_seq)),
            Route::Search => self.want_search_covers(),
            Route::System => self.enter_system(),
            Route::Privacy | Route::Settings => {
                let session = self.session_gen;
                self.lock = None;
                self.reset_taste_confirm = false;
                self.history_confirm = false;
                if !matches!(self.permissions, Load::Ready(_)) {
                    self.permissions = Load::Loading;
                }
                if !matches!(self.rules, Load::Ready(_)) {
                    self.rules = Load::Loading;
                }
                if !matches!(self.privacy_settings, Load::Ready(_)) {
                    self.privacy_settings = Load::Loading;
                }
                let c2 = c.clone();
                let c3 = c.clone();
                Task::batch([
                    Task::perform(async move { c.permissions().await.map_err(err) }, move |r| Message::PermissionsLoaded(session, r)),
                    Task::perform(async move { c2.private_rules().await.map_err(err) }, move |r| Message::RulesLoaded(session, r)),
                    Task::perform(async move { c3.privacy_settings().await.map_err(err) }, move |r| Message::PrivacySettingsLoaded(session, r)),
                    self.load_turned_down(),
                    self.load_status(),
                    self.book_account_load(),
                ])
            }
            Route::Friends => self.social_load(),
            Route::SharedList(code) => self.shared_enter(code),
            Route::Admin => {
                self.admin.note = None;
                self.admin_enter()
            }
            Route::Activity => {
                if !matches!(self.jobs, Load::Ready(_)) {
                    self.jobs = Load::Loading;
                }
                self.load_jobs()
            }
            Route::Import => {
                if matches!(self.import_note, Some((true, _))) {
                    self.import_note = None; // an old error doesn't greet you on the way back
                }
                if !matches!(self.import, Load::Ready(_)) {
                    self.import = Load::Loading;
                }
                self.load_import()
            }
            Route::History => {
                let session = self.session_gen;
                self.history_focus = None;
                self.history_confirm = false;
                if !matches!(self.history_list, Load::Ready(_)) {
                    self.history_list = Load::Loading;
                }
                Task::perform(async move { c.history(th::HISTORY_LIMIT).await.map_err(err) }, move |r| Message::HistoryLoaded(session, r))
            }
            Route::Shelf(id) => {
                let t: Vec<Track> = self.shelf_of(&id).map_or(Vec::new(), |s| s.items.clone());
                let hero = t.first().and_then(|t| t.cover.clone());
                Task::batch([self.want_cover(hero, PX_LARGE), self.want_covers(t.iter(), PX_SMALL, true)])
            }
            Route::Queue => self.want_queue_covers(0),
            Route::Profile => {
                let session = self.session_gen;
                self.name_edit = None;
                if !matches!(self.profile, Load::Ready(_)) {
                    self.profile = Load::Loading;
                }
                Task::batch([
                    self.want_avatar(),
                    Task::perform(async move { c.profile().await.map_err(err) }, move |r| Message::ProfileLoaded(session, r)),
                    self.load_recap(),
                ])
            }
            _ => Task::none(),
        };
        Task::batch([reset, load])
    }

    fn close_palette(&mut self) {
        if self.palette.open {
            self.palette.open = false;
            self.palette.closed = Some(Instant::now());
        } else {
            self.palette.closed = None;
        }
    }

    fn expire_palette_close(&mut self) {
        if let Some(c) = self.palette.closed
            && self.now.saturating_duration_since(c) >= motion::PANE_CLOSE
        {
            self.palette.closed = None;
        }
    }

    fn open_palette(&mut self) -> Task<Message> {
        self.take_control();
        if self.offline.is_some() {
            return Task::none();
        }
        if let Some(m) = &mut self.desktop_menu {
            m.open = false;
        }
        let p = &mut self.palette;
        if !p.open {
            if self.perf {
                self.pane_perf = Some(PanePerf { start: Instant::now(), view: Default::default(), frame: None });
            }
            p.open = true;
            p.opened = Instant::now();
            p.closed = None;
            p.sel = 0;
            p.act = 0;
            p.in_actions = false;
        }
        let small: Vec<Track> = self.queue.current().into_iter().chain(self.upcoming().take(3)).cloned().collect();
        Task::batch([operation::focus(palette_input_id()), self.want_covers(small.iter(), PX_SMALL, true), self.want_selected_cover()])
    }

    /// Back to the top of the command pane's list: the first rows show, whichever is selected.
    fn pane_top(&self) -> Task<Message> {
        operation::scroll_to(pane_list_id(), scrollable::AbsoluteOffset { x: None, y: Some(0.0) })
    }

    /// Scrolls the command pane's list so that the selected row shows: a third of the way down, or where the list ends.
    fn show_selected(&self) -> Task<Message> {
        let (mut bottom, mut last) = (0.0, "");
        for item in palette::items(self).iter().take(self.palette.sel + 1) {
            let section = item.section(self);
            bottom += if section == last { th::PANE_ROW } else { th::PANE_LABEL + th::PANE_ROW };
            last = section;
        }
        operation::scroll_to(pane_list_id(), scrollable::AbsoluteOffset { x: None, y: Some((bottom - th::PANE_H / 3.0).max(0.0)) })
    }

    /// Back to the top of the page's list, because another list took its place.
    fn list_top(&mut self) -> Task<Message> {
        self.list_view.0 = 0.0;
        operation::scroll_to(list_id(), scrollable::AbsoluteOffset { x: None, y: Some(0.0) })
    }

    fn search(&mut self) -> Task<Message> {
        self.search_seq += 1;
        let seq = self.search_seq;
        let q = self.search_q.trim().to_owned();
        self.palette.sel = 0;
        self.palette.act = 0;
        self.palette.import = palette::import_link(&q).filter(|_| self.may().import);
        if matches!(self.palette.import, Some((palette::Source::Apple, _))) {
            // An Apple Music link: nothing to search for; the pane offers the import.
            self.palette.spotify = None;
            self.palette.link = None;
            self.search = Load::Idle;
            return Task::none();
        }
        // A link they may do nothing with is searched for, like any other text.
        if let Some(link) = palette::spotify_link(&q).filter(|_| self.palette.import.is_some() || self.may().download) {
            if matches!(self.search, Load::Loading | Load::Failed(_)) {
                self.search = Load::Idle; // what was typed before: its answer is dropped, and that it failed is not about this link
            }
            if self.palette.spotify.as_ref().is_none_or(|(l, _)| *l != link) {
                self.palette.spotify = Some((link.clone(), Load::Loading));
                let c = self.client.clone();
                let l2 = link.clone();
                return Task::perform(async move { c.spotify(&link).await.map_err(err) }, move |r| {
                    Message::SpotifyLoaded(l2.clone(), r)
                });
            }
            return Task::none();
        }
        self.palette.spotify = None;
        // An importable link is read in its whole form, so that both agree on what it is.
        let whole = self.palette.import.as_ref().filter(|(s, _)| *s == palette::Source::YouTube).map_or(q.as_str(), |(_, l)| l);
        self.palette.link = palette::youtube_link(whole);
        if self.palette.link.is_some() && q.contains('/') {
            // A full YouTube Music link: nothing to search for.
            self.search = Load::Idle;
            return Task::none();
        }
        if q.is_empty() {
            self.search = Load::Idle;
            return Task::none();
        }
        if !matches!(self.search, Load::Ready(_)) {
            self.search = Load::Loading;
        }
        let kind = self.palette.filter.kind();
        let source = self.search_source.api_value();
        let include_videos = self.include_videos;
        // Debounce: wait 150 ms before issuing the HTTP request; SearchFire drops stale keystrokes.
        Task::perform(sleep(Duration::from_millis(150)), move |_| Message::SearchFire(seq, q.clone(), kind, source, include_videos))
    }

    /// Run a pane action on an item; returns the follow-up task.
    fn act(&mut self, item: PItem, action: Action) -> Task<Message> {
        let track = item.track(self).cloned();
        match action {
            Action::Go(r) => self.go(r),
            Action::PlayLink => match self.palette.link.clone() {
                Some(YtLink::Song(id)) => {
                    self.close_palette();
                    self.play_seq += 1;
                    let (c, seq) = (self.client.clone(), self.play_seq);
                    Task::perform(async move { c.track(&id).await.map_err(err) }, move |r| Message::LinkTrack(seq, r))
                }
                _ => Task::none(),
            },
            Action::Paste => Task::done(Message::PastePrompt),
            Action::ImportPlaylist => match self.palette.import.take() {
                Some((_, link)) => {
                    // The link is used up: the next ⌘K opens empty instead of offering the same import.
                    self.search_q.clear();
                    self.search = Load::Idle;
                    self.palette.link = None;
                    self.palette.spotify = None;
                    self.close_palette();
                    self.update(Message::ImportLink(link, None))
                }
                None => Task::none(),
            },
            Action::DownloadAll => {
                let Some((link, _)) = &self.palette.spotify else { return Task::none() };
                let label = match &self.palette.spotify {
                    Some((_, Load::Ready(s))) => s.name.clone(),
                    _ => "Spotify link".into(),
                };
                let item = DownloadItem::Spotify(link.clone());
                self.close_palette();
                self.update(Message::Download(item, label))
            }
            Action::Open => {
                let Some(t) = track else { return Task::none() };
                match open_route(&t) {
                    Some(r) => self.go(r),
                    None => Task::none(),
                }
            }
            Action::Play => {
                self.close_palette();
                match item {
                    PItem::Queued(i) => self.update(Message::QueueJump(i)),
                    _ => match track {
                        Some(t) if t.kind == Kind::Song => {
                            let list = item.siblings(self);
                            let at = list.iter().position(|x| x.video_id == t.video_id).unwrap_or(0);
                            self.update(Message::PlayList(list, at))
                        }
                        Some(t) => match open_route(&t) {
                            Some(r) => self.go(r),
                            None => Task::none(),
                        },
                        None => Task::none(),
                    },
                }
            }
            Action::PlayNext | Action::AddToQueue => match track {
                Some(t) => self.update(Message::Enqueue(t, action == Action::PlayNext)),
                None => Task::none(),
            },
            Action::Radio => match track.and_then(|t| t.video_id) {
                Some(v) => {
                    self.close_palette();
                    self.update(Message::Radio(v))
                }
                None => Task::none(),
            },
            Action::Download => match track {
                Some(t) => match self.download_of(&t) {
                    Some(d) => self.update(Message::Download(d, t.title.clone())),
                    None => Task::none(),
                },
                None => Task::none(),
            },
            Action::Like => match track {
                Some(t) => self.update(Message::Like(t)),
                None => Task::none(),
            },
            Action::CopyLink => match track {
                Some(t) => {
                    self.close_palette();
                    self.update(Message::CopyLink(t))
                }
                None => Task::none(),
            },
            Action::GoAlbum => match track.and_then(|t| t.album_id) {
                Some(id) => self.go(Route::Album(id)),
                None => Task::none(),
            },
            Action::GoArtist => match track.and_then(|t| t.artist_id) {
                Some(id) => self.go(Route::Artist(id)),
                None => Task::none(),
            },
            Action::Hide => match track {
                Some(t) => self.update(Message::Hide(t)),
                None => Task::none(),
            },
        }
    }

    pub(crate) fn take_control(&mut self) {
        self.following = None;
        self.playback_intent += 1;
    }

    /// Quiet on this device only: others in a jam play on, and Play joins them again. Listening along ends: the friend's next
    /// song would start the music again.
    fn pause_here(&mut self) {
        self.take_control();
        self.play_seq += 1;
        self.disable_smart_repeat();
        if !self.books.player.on() {
            self.audio.set_speed(1.0);
        }
        self.audio.pause();
        self.queue.on_pause();
        self.jam_hold();
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let done = self.handle(message);
        self.sync_tap();
        match (self.book_follow(), self.chapters_follow()) {
            (None, None) => done,
            (told, shown) => Task::batch([Some(done), told, shown].into_iter().flatten()),
        }
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        if matches!(message, Message::LeaveFollow | Message::SignOut | Message::Next | Message::Prev
            | Message::TogglePlay | Message::Pause | Message::Seek(_) | Message::SeekDrag(_) | Message::SearchInput(_)
            | Message::Go(Route::Search) | Message::PlayList(..) | Message::PlayShelf(..) | Message::PlayRow(_)
            | Message::PlayMix | Message::PlayHistory(_) | Message::QueueJump(_) | Message::QueueRemove(_)
            | Message::Radio(_) | Message::RetryPlay) {
            self.take_control();
        }
        if self.offline.is_some() && needs_server(&message) {
            return Task::none();
        }
        // Here, because in a jam these two go to the server. Lists count in `start_list`, other pauses in `pause_here`.
        if matches!(message, Message::QueueJump(_)) || (matches!(message, Message::TogglePlay) && self.audio.is_playing()) {
            self.play_seq += 1;
        }
        if let Some(t) = self.jam_takes(&message).or_else(|| self.book_takes(&message)) {
            return t;
        }
        match message {
            Message::PairInput(PairCode(code)) => {
                if let Some(profile) = &mut self.backrooms {
                    profile.code = code.trim().chars().take(13).collect();
                }
                Task::none()
            }
            Message::LeaveFollow
            | Message::ConnectBackrooms
            | Message::PauseSharing
            | Message::DisconnectBackrooms
            | Message::ShareWithServer(_) => Task::none(),
            Message::LoginField(f, v) => {
                match f {
                    LoginField::Base => {
                        self.login.0 = v;
                        self.health_seq += 1;
                        self.login_health = Load::Idle;
                        let seq = self.health_seq;
                        return Task::perform(sleep(HEALTH_AFTER), move |_| Message::CheckHealth(seq));
                    }
                    LoginField::Username => self.login.1 = v,
                    LoginField::Password => self.login.2 = v,
                }
                Task::none()
            }
            Message::CheckHealth(seq) => {
                if seq != self.health_seq {
                    return Task::none();
                }
                self.login_health = Load::Loading;
                let base = self.login.0.trim().to_owned();
                Task::perform(
                    async move { Client::new(&base, None).map_err(err)?.health().await.map_err(err) },
                    move |r| Message::LoginHealth(seq, r),
                )
            }
            Message::LoginHealth(seq, r) => {
                if seq == self.health_seq {
                    self.login_health = match r {
                        Ok(h) if h.ok && h.name == "tapedeck" => Load::Ready(h),
                        Ok(_) | Err(_) => Load::Failed("No tapedeck server at this address".to_owned()),
                    };
                }
                Task::none()
            }
            Message::LoginSubmit => {
                // Saved with its scheme: Backrooms and the session file build URLs from this string.
                let (base, user, pass) =
                    (tapedeck_core::with_scheme(&self.login.0), self.login.1.clone(), self.login.2.clone());
                self.login.3 = None;
                Task::perform(
                    async move {
                        let c = Client::new(&base, None).map_err(err)?;
                        let base = c.moved_to().await.map_err(err)?.unwrap_or(base);
                        let c = Client::new(&base, None).map_err(err)?;
                        let l = c.login(&user, &pass).await.map_err(|e| match e {
                            tapedeck_core::Error::Unauthorized => "Wrong username or password".to_owned(),
                            tapedeck_core::Error::Status(429) | tapedeck_core::Error::Said(429, _) => "Too many tries. Wait 10 minutes.".to_owned(),
                            e => e.to_string(),
                        })?;
                        Ok(Session { base, token: l.token })
                    },
                    Message::LoginDone,
                )
            }
            Message::LoginDone(Ok(s)) => {
                self.session_gen += 1;
                self.session_ended = None;
                self.store.save(&s);
                self.login.0 = s.base.clone();
                self.client = Client::new(&s.base, Some(s.token)).expect("checked at login");
                self.login.2.clear();
                self.offline = None; // it answered, whatever the address used before did
                self.route = Route::Discover;
                Task::batch([self.load_feed(false), self.load_whoami(), self.load_jobs(), self.load_status(), self.load_my_playlists(), self.load_sidebar(), self.social_load()])
            }
            Message::LoginDone(Err(e)) => {
                self.login.3 = Some(e);
                Task::none()
            }
            Message::SignOut => {
                // End the session on the server too, then forget everything this account loaded.
                let jam = self.social.jam_id();
                let stopped = self.social.stopped.take();
                self.account = None;
                self.onboarding = None;
                self.pairing = None;
                self.pairing_busy = false;
                self.profile = Load::Idle;
                self.recap = Load::Idle;
                self.profile_period = "week".to_owned();
                self.picker_has = None;
                self.name_edit = None;
                self.avatar_busy = false;
                self.story = None;
                (self.story_shot, self.story_saved, self.story_share) = (false, false, false);
                self.import_session += 1;
                self.session_gen += 1;
                self.search_seq += 1;
                self.play_seq += 1;
                self.import = Load::Idle;
                self.import_note = None;
                self.import_skipped.clear();
                self.import_drops.clear();
                self.import_polling = false; // its answer will be dropped, so nothing else would clear this
                let old = self.client.clone();
                let base = self.login.0.clone();
                let places = self.untold_places();
                self.books = Default::default();
                self.restore_book_speed();
                self.store.clear();
                self.audio.stop();
                self.audio.set_speed(1.0);
                self.sleep = None;
                self.sleep_gain = 1.0;
                self.held_at_end = false;
                self.speakers = None;
                self.sleep_menu = false;
                if let Some(m) = &mut self.desktop_menu {
                    m.open = false;
                }
                self.audio.set_volume(self.volume);
                self.client = Client::new(&base, None).unwrap_or_else(|_| old.without_token());
                // The repeat and Autoplay choices are the person's, not the account's: they stay.
                let (repeat, autoplay) = (self.queue.repeat(), self.queue.autoplay());
                self.queue = Queue::default();
                self.queue.set_repeat(repeat);
                self.queue.set_autoplay(autoplay);
                self.position = 0.0;
                self.history.clear();
                self.forward.clear();
                self.route = Route::Login;
                self.feed = Load::Idle;
                self.feed_refreshing = false;
                self.feed_out = false;
                clear_cached_feed(&base);
                self.shelf_y = (Vec::new(), 0.0);
                self.focus = None;
                self.search_q.clear();
                self.search = Load::Idle;
                self.album = Load::Idle;
                self.artist = Load::Idle;
                self.playlist = Load::Idle;
                self.album_cache.clear();
                self.artist_cache.clear();
                self.playlist_cache.clear();
                self.preloaded_next = None;
                self.library = Load::Idle;
                self.library_filter.clear();
                self.library_shown.clear();
                self.likes = Load::Idle;
                self.unliked.clear();
                self.history_list = Load::Idle;
                self.history_rows.clear();
                self.history_focus = None;
                self.jobs = Load::Idle;
                self.permissions = Load::Idle;
                self.rules = Load::Idle;
                self.privacy_settings = Load::Idle;
                self.full_search = true;
                self.reset_taste_confirm = false;
                self.exporting_data = false;
                self.status = Load::Idle;
                self.proxy = Load::Idle;
                self.proxy_input.clear();
                self.proxy_busy = false;
                self.proxy_note = None;
                self.lyrics = None;
                self.lyrics_retried.clear();
                self.liked.clear();
                self.hearts.clear();
                self.whoami = None;
                self.turned_down = Load::Idle;
                self.lock = None;
                self.not_for_me = None;
                self.turning.clear();
                self.card_menu = None;
                self.admin = Default::default();
                self.social = Default::default();
                self.queue.unmirror();
                self.clear_smart_repeat_track();
                self.selected_tracks.clear();
                self.selection_anchor = None;
                self.taste_exclusions = Load::Idle;
                self.taste_blocklist = Load::Idle;
                self.flow_route = None;
                self.flows = Load::Idle;
                self.flow_templates.clear();
                self.active_flow = Load::Idle;
                self.bridge_open = false;
                self.bridge_from = None;
                self.bridge_to = None;
                self.bridge_length = 10;
                self.bridge_avoid.clear();
                self.bridge_seeds = Load::Idle;
                self.bridge_result = Load::Idle;
                self.menu = None;
                self.row_errors.clear();
                self.side_albums.clear();
                self.side_artists.clear();
                self.side_filter = SideFilter::All;
                self.home_rows.clear();
                self.covers = Covers::default();
                self.palette.open = false;
                self.palette.closed = None;
                self.palette.spotify = None;
                self.palette.import = None;
                self.my_playlists = Load::Idle;
                self.my_playlist = Load::Idle;
                self.my_rows.clear();
                self.pl_edit = None;
                self.pl_focus = false;
                self.pl_confirm = false;
                self.pl_hold = None;
                self.pl_missed = false;
                self.imports.clear();
                self.pl_busy.clear();
                // Answers to the old account's fetches are dropped; nothing of it is in flight any more.
                self.pl_sync.drop_pending();
                self.pl_sync.edits = 0;
                self.pl_sync.ok();
                self.tint.cover = None;
                self.set_tint((th::FALLBACK_A, th::FALLBACK_B));
                // A playlist deleted with Undo still showing goes now, with this account's token, before it is revoked.
                let pending = self.pl_undo.take().map(|(row, _)| row.id);
                Task::perform(
                    async move {
                        if let Some(id) = pending {
                            let _ = old.delete_playlist(&id).await;
                        }
                        // Where they are in a book, while the token still works.
                        for (id, at, listened) in places {
                            let _ = old.keep_place(&id, at, listened).await;
                        }
                        if let Some(song) = stopped {
                            let _ = old.social_now(song).await;
                        }
                        // A host who signs out ends the jam now, instead of leaving the guests waiting for them.
                        if let Some(id) = jam {
                            let _ = old.leave_jam(&id).await;
                        }
                        old.logout().await.ok()
                    },
                    |_| Message::Ignore,
                )
            }
            Message::Go(r) => self.go(r),
            Message::Back => match self.history.pop() {
                Some(r) => {
                    self.forward.push(std::mem::replace(&mut self.route, r.clone()));
                    self.enter_cached(r)
                }
                None => Task::none(),
            },
            Message::Forward => match self.forward.pop() {
                Some(r) => {
                    self.history.push(std::mem::replace(&mut self.route, r.clone()));
                    self.enter_cached(r)
                }
                None => Task::none(),
            },
            Message::RefreshFeed => self.load_feed(true),
            Message::FeedLoaded(session, ..) if session != self.session_gen => Task::none(),
            // From before the last song was taken out of the history: Home is asked for once more, now that they are gone.
            Message::FeedLoaded(_, seq, _) if seq < self.feed_from => if seq == self.feed_seq { self.load_from_history() } else { Task::none() },
            Message::FeedLoaded(_, seq, Ok(f)) => {
                if seq >= self.feed_refresh_seq {
                    self.feed_refreshing = false;
                }
                self.feed_out &= seq < self.feed_seq;
                let waited = !matches!(self.feed, Load::Ready(_));
                // An open menu goes by its song's place on Home, and an open mix may have other songs in the new one, or be gone.
                // Unless Refresh was pressed they stay as they are: Home asks again when it is opened.
                if !waited && seq != self.feed_refresh_seq && (matches!(self.route, Route::Shelf(_)) || self.menu.is_some()) {
                    return Task::none();
                }
                save_cached_feed(&self.login.0, &f);
                let outlined = self.outlined();
                self.feed = Load::Ready(f);
                if outlined.is_none() || self.outlined() != outlined {
                    self.focus = None;
                }
                self.layout_shelves();
                self.layout_quick_cols();
                // A mix that was opened without a feed asks for its covers now.
                let mix = if waited && matches!(self.route, Route::Shelf(_)) { self.enter(self.route.clone()) } else { Task::none() };
                Task::batch([mix, self.want_discover_covers(), self.onboarding_feed_landed()])
            }
            Message::FeedLoaded(_, seq, Err(e)) => {
                if seq >= self.feed_refresh_seq {
                    self.feed_refreshing = false;
                }
                self.feed_out &= seq < self.feed_seq;
                self.failed_or_signed_out(e, |a, e| {
                    if !matches!(a.feed, Load::Ready(_)) {
                        a.feed = Load::Failed(e);
                    }
                })
            }
            Message::SearchInput(q) => {
                self.search_q = q;
                Task::batch([self.pane_top(), self.search()])
            }
            Message::SearchSource(src) => {
                if self.search_source == src {
                    return Task::none();
                }
                self.search_source = src;
                self.search = Load::Idle;
                self.search()
            }
            Message::SetSpatial(on) => {
                self.spatial = on;
                self.audio.set_spatial(on);
                self.store.save_spatial(on);
                Task::none()
            }
            Message::VisibilityChanged(visible) => {
                self.occluded = !visible;
                self.pace.reset_clock();
                if self.occluded {
                    self.beat_glow = 0.0;
                } else {
                    self.now = Instant::now();
                }
                Task::none()
            }
            Message::ReduceMotionChanged(on) => {
                self.reduce_motion = on;
                if on {
                    self.beat_glow = 0.0;
                }
                Task::none()
            }
            Message::SetLowMemory(on) => {
                self.low_memory = on;
                self.store.save_low_memory(on);
                self.covers.set_low_memory(on);
                if on {
                    self.blurs.borrow_mut().clear();
                    self.beat_glow = 0.0;
                }
                Task::none()
            }
            Message::SetIncludeVideos(on) => {
                if self.include_videos == on {
                    return Task::none();
                }
                self.include_videos = on;
                self.store.save_include_videos(on);
                self.search = Load::Idle;
                if !self.search_q.trim().is_empty() {
                    self.search()
                } else {
                    Task::none()
                }
            }
            Message::SearchFire(seq, q, kind, source, include_videos) => {
                if seq != self.search_seq {
                    return Task::none();
                }
                let c = self.client.clone();
                Task::perform(
                    async move {
                        match kind {
                            None => c.search_with_options(&q, 12, source, include_videos).await.map_err(err),
                            Some(k) => c.search_kind_with_options(&q, k, 20, source, include_videos).await.map_err(err).map(|v| match k {
                                "songs" => SearchAll { songs: v, ..Default::default() },
                                "albums" => SearchAll { albums: v, ..Default::default() },
                                "playlists" => SearchAll { playlists: v, ..Default::default() },
                                _ => SearchAll { artists: v, ..Default::default() },
                            }),
                        }
                    },
                    move |r| Message::SearchDone(seq, r),
                )
            }
            Message::SearchDone(seq, r) => {
                if seq != self.search_seq {
                    return Task::none();
                }
                match r {
                    Ok(s) => {
                        let all: Vec<Track> = s.songs.iter().chain(&s.albums).chain(&s.artists).chain(&s.playlists).take(24).cloned().collect();
                        self.search = Load::Ready(s);
                        self.search_shown = seq;
                        // Start on the first song (↵ plays it), as in the design; otherwise the first row.
                        let items = palette::items(self);
                        self.palette.sel = items.iter().position(|i| matches!(i, PItem::Song(_))).unwrap_or(0);
                        let page = if self.route == Route::Search { Task::batch([self.list_top(), self.want_search_covers()]) } else { Task::none() };
                        Task::batch([self.want_covers(all.iter(), PX_SMALL, true), self.want_selected_cover(), page, self.pane_top()])
                    }
                    Err(e) => {
                        self.search = Load::Failed(e);
                        Task::none()
                    }
                }
            }
            Message::LinkTrack(seq, _) if seq != self.play_seq => Task::none(),
            Message::LinkTrack(_, r) => match r {
                Ok(t) => self.update(Message::PlayList(vec![t], 0)),
                Err(e) => self.toast(format!("Can't open that link: {e}")),
            },
            Message::Social(m) => self.social_update(*m),
            Message::Books(m) => self.books_update(*m),
            Message::Admin(m) => self.admin_update(*m),
            Message::Onboard(m) => self.onboard(m),
            Message::ProfileLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::ProfileLoaded(_, Ok(p)) => {
                let covers: Vec<Track> = p
                    .top_artists
                    .iter()
                    .map(|a| Track { cover: a.cover.clone(), ..Default::default() })
                    .chain(p.playlists.iter().flat_map(|l| l.covers.iter()).map(|c| Track { cover: Some(c.clone()), ..Default::default() }))
                    .collect();
                let rows: Vec<Track> = p.top_songs.iter().chain(&p.recent).map(|s| s.track.clone()).collect();
                self.profile = Load::Ready(p);
                Task::batch([self.layout_sidebar(), self.want_covers(covers.iter(), PX_SHELF, true), self.want_covers(rows.iter(), PX_SMALL, true)])
            }
            Message::ProfilePeriod(p) => {
                self.menu = None;
                if p != self.profile_period {
                    self.profile_period = p;
                    self.recap = Load::Loading;
                }
                self.load_recap()
            }
            Message::RecapLoaded(session, p, _) if session != self.session_gen || p != self.profile_period => Task::none(),
            Message::RecapLoaded(_, _, Ok(r)) => {
                let artists: Vec<Track> = r.top_artists.iter().map(|a| Track { cover: a.cover.clone(), ..Default::default() }).collect();
                let songs: Vec<Track> = r.top_songs.iter().map(|s| s.track()).collect();
                self.recap = Load::Ready(r);
                Task::batch([self.want_covers(artists.iter(), PX_SHELF, true), self.want_covers(songs.iter(), PX_SMALL, true)])
            }
            // The card says so in place of the numbers; the rest of Profile still shows.
            Message::RecapLoaded(_, _, Err(e)) => self.failed_or_signed_out(e, |a, e| a.recap = Load::Failed(e)),
            Message::ProfileLoaded(_, Err(e)) => self.failed_or_signed_out(e, |a, e| {
                if !matches!(a.profile, Load::Ready(_)) {
                    a.profile = Load::Failed(e);
                }
            }),
            Message::EditName(v) => {
                let starting = self.name_edit.is_none() && v.is_some();
                self.name_edit = v;
                if starting { iced::widget::operation::focus(crate::view::profile_name_field()) } else { Task::none() }
            }
            Message::SaveName => {
                let Some(name) = self.name_edit.clone().filter(|n| !n.trim().is_empty()) else { return Task::none() };
                let (c, session) = (self.client.clone(), self.session_gen);
                Task::perform(
                    async move {
                        let v = c.set_display_name(name.trim()).await.map_err(err)?;
                        Ok(v["display_name"].as_str().unwrap_or(name.trim()).to_owned())
                    },
                    move |r| Message::NameSaved(session, r),
                )
            }
            Message::NameSaved(session, _) if session != self.session_gen => Task::none(),
            Message::NameSaved(_, Ok(name)) => {
                self.name_edit = None;
                if let Some(w) = &mut self.whoami {
                    w.display_name = Some(name.clone());
                }
                if let Load::Ready(p) = &mut self.profile {
                    p.display_name = name;
                }
                Task::none()
            }
            Message::NameSaved(_, Err(e)) => self.toast(format!("Couldn't save the name: {e}")),
            Message::AvatarChoose => Task::none(),
            Message::AvatarPath(p) => {
                if self.avatar_busy {
                    return Task::none();
                }
                let (c, session) = (self.client.clone(), self.session_gen);
                self.avatar_busy = true;
                Task::perform(
                    async move {
                        let bytes = tokio::task::spawn_blocking(move || read_picture(&p)).await.map_err(err)??;
                        c.set_avatar(bytes).await.map_err(err)
                    },
                    move |r| Message::AvatarSaved(session, r),
                )
            }
            Message::AvatarRemove => {
                self.menu = None;
                let (c, session) = (self.client.clone(), self.session_gen);
                Task::perform(async move { c.remove_avatar().await.map(|_| None).map_err(err) }, move |r| Message::AvatarSaved(session, r))
            }
            Message::AvatarSaved(session, _) if session != self.session_gen => Task::none(),
            Message::AvatarSaved(_, Ok(path)) => {
                self.avatar_busy = false;
                if let Some(w) = &mut self.whoami {
                    w.avatar.clone_from(&path);
                }
                self.want_avatar()
            }
            Message::AvatarSaved(_, Err(e)) => {
                self.avatar_busy = false;
                self.toast(needs_update(&e, "use profile pictures").unwrap_or_else(|| format!("Couldn't save the picture: {e}")))
            }
            Message::TourStart => {
                self.tour = Some(0);
                self.account = None;
                Task::none()
            }
            Message::TourNext => {
                self.tour = self.tour.map(|i| i + 1).filter(|&i| i < crate::view::tour::STOPS.len());
                Task::none()
            }
            Message::TourEnd => {
                self.tour = None;
                Task::none()
            }
            Message::AccountMenu(open) => {
                if !open {
                    self.account = None;
                    return Task::none();
                }
                if let Some(m) = &mut self.desktop_menu {
                    m.open = false;
                }
                self.account = Some(self.whoami.clone().map_or(Load::Loading, Load::Ready));
                self.load_whoami()
            }
            Message::DesktopMenu(open) => {
                if let Some(m) = &mut self.desktop_menu {
                    m.open = open;
                    if open {
                        self.account = None;
                        self.menu = None;
                        self.speakers = None;
                        self.sleep_menu = false;
                        self.close_palette();
                    }
                }
                Task::none()
            }
            Message::DesktopAction(_) => {
                if let Some(m) = &mut self.desktop_menu {
                    m.open = false;
                }
                Task::none()
            }
            Message::WhoAmILoaded(session, _) if session != self.session_gen => Task::none(),
            // Playing on would lose every play and like without a word.
            Message::WhoAmILoaded(_, Ok(w)) if w.history_locked => {
                self.whoami = Some(w);
                self.session_over("Your listening history is encrypted. Sign in with your username and password to open it.")
            }
            Message::WhoAmILoaded(_, Err(e)) if signed_out(&e) => self.session_over(SIGNED_OUT),
            Message::WhoAmILoaded(session, r) => {
                let mut ask = Task::none();
                if let Ok(w) = &r {
                    self.whoami = Some(w.clone());
                    self.full_search |= w.role.is_some();
                    // Refused once is an answer too: asking again would go on for ever, because a refusal asks who this is.
                    if w.role.is_none() && !matches!(&self.privacy_settings, Load::Failed(e) if e.contains("403")) {
                        // Only this tells what it can search: 0.2.2 gives its version as 0.2.1, like the ones before it.
                        let c = self.client.clone();
                        ask = Task::perform(async move { c.privacy_settings().await.map_err(err) }, move |r| Message::PrivacySettingsLoaded(session, r));
                    }
                }
                let picture = self.want_avatar();
                if self.account.is_some() {
                    self.account = Some(r.map_or_else(Load::Failed, Load::Ready));
                }
                Task::batch([picture, ask])
            }
            Message::SpotifyLoaded(link, r) => {
                if self.palette.spotify.as_ref().is_some_and(|(l, _)| *l == link) {
                    self.palette.spotify = Some((link, r.map_or_else(Load::Failed, Load::Ready)));
                }
                Task::none()
            }
            Message::AlbumLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::AlbumLoaded(_, r) => match r {
                Ok(a) => {
                    self.album_cache.put(a.album_id.clone(), a.clone());
                    let matches_route = match &self.route {
                        Route::Album(id) => *id == a.album_id,
                        _ => true,
                    };
                    if !matches_route {
                        return Task::none();
                    }
                    let t = self.want_cover(a.cover.clone(), PX_LARGE);
                    self.album = Load::Ready(a);
                    t
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| {
                    if !matches!(a.album, Load::Ready(_)) {
                        a.album = Load::Failed(e);
                    }
                }),
            },
            Message::ArtistLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::ArtistLoaded(_, r) => match r {
                Ok(a) => {
                    self.artist_cache.put(a.artist_id.clone(), a.clone());
                    let matches_route = match &self.route {
                        Route::Artist(id) => *id == a.artist_id,
                        _ => true,
                    };
                    if !matches_route {
                        return Task::none();
                    }
                    // Photo first, then the song rows, then the shelves.
                    let shelves: Vec<Track> = a.albums.iter().chain(&a.singles).chain(&a.related).cloned().collect();
                    let songs = a.songs.clone();
                    let photo = self.want_cover(a.cover.clone(), PX_LARGE);
                    self.artist = Load::Ready(a);
                    Task::batch([photo, self.want_covers(songs.iter(), PX_SMALL, true), self.want_covers(shelves.iter(), PX_SHELF, true)])
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| {
                    if !matches!(a.artist, Load::Ready(_)) {
                        a.artist = Load::Failed(e);
                    }
                }),
            },
            Message::PlaylistLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::PlaylistLoaded(_, r) => match r {
                Ok(p) => {
                    self.playlist_cache.put(p.playlist_id.clone(), p.clone());
                    let matches_route = match &self.route {
                        Route::Playlist(id) => *id == p.playlist_id,
                        _ => true,
                    };
                    if !matches_route {
                        return Task::none();
                    }
                    let t = Task::batch([self.want_cover(p.cover.clone(), PX_LARGE), self.want_covers(p.tracks.iter().take(40), PX_SMALL, true)]);
                    self.playlist = Load::Ready(p);
                    t
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| {
                    if !matches!(a.playlist, Load::Ready(_)) {
                        a.playlist = Load::Failed(e);
                    }
                }),
            },
            Message::LibraryLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::LibraryLoaded(_, r) => match r {
                Ok(l) => {
                    self.library_shown = filter_rows(&l, &self.library_filter);
                    let shown: Vec<Track> = self.library_shown.iter().take(40).cloned().collect();
                    let t = self.want_covers(shown.iter(), PX_SMALL, true);
                    self.library = Load::Ready(l);
                    Task::batch([t, self.layout_sidebar()])
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| {
                    if !matches!(a.library, Load::Ready(_)) {
                        a.library = Load::Failed(e);
                    }
                }),
            },
            Message::LikesLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::LikesLoaded(_, r) => match r {
                Ok(l) => {
                    let t = self.want_covers(l.iter().take(40), PX_SMALL, true);
                    // Every liked song is in it: a heart changed on another device since is right again, wherever it shows.
                    let on: HashSet<&str> = l.iter().filter_map(|t| t.video_id.as_deref()).collect();
                    for (v, liked) in &mut self.liked {
                        if !self.hearts.contains_key(v) && !self.turning.contains_key(v) {
                            *liked = on.contains(v.as_str());
                        }
                    }
                    self.likes = Load::Ready(l);
                    t
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| {
                    if !matches!(a.likes, Load::Ready(_)) {
                        a.likes = Load::Failed(e);
                    }
                }),
            },
            Message::LyricsLoaded(id, r) => {
                // An answer for a song whose lyrics are no longer shown is dropped.
                let keep = match &self.lyrics {
                    // An answer that found less keeps what is shown: nothing or a failure never replaces lyrics,
                    // and untimed lyrics never replace timed ones (a late first ask can land after the retry).
                    Some((v, have)) if *v == id => match (have, &r) {
                        (Load::Ready(Some(h)), Ok(Some(n))) => h.synced && !n.synced,
                        (Load::Ready(Some(_)), _) => true,
                        _ => false,
                    },
                    _ => return Task::none(),
                };
                if !keep {
                    self.lyrics = Some((id.clone(), r.map_or_else(Load::Failed, Load::Ready)));
                }
                match self.lyrics_worth_retry() {
                    Some(_) => Task::perform(sleep(LYRICS_RETRY_AFTER), move |_| Message::LyricsRetry(id.clone())),
                    None => Task::none(),
                }
            }
            Message::LyricsRetry(id) => {
                if self.lyrics.as_ref().is_some_and(|(v, _)| *v == id) { self.retry_lyrics() } else { Task::none() }
            }
            Message::CoverLoaded(k, r) => {
                self.covers.arrived(k, r);
                self.pump_covers()
            }
            Message::CoversBatchLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::CoversBatchLoaded(_, batch) => {
                self.covers.arrived_cached(batch);
                self.pump_covers()
            }
            Message::TintLoaded(cover, r) => {
                if self.tint.cover.as_deref() == Some(cover.as_str()) {
                    self.set_tint(r.ok().flatten().unwrap_or((th::FALLBACK_A, th::FALLBACK_B)));
                }
                self.covers.done(&(cover, PX_TINT));
                self.pump_covers()
            }
            Message::PlayList(tracks, i) => {
                // Not from a page or a mix, so nothing on Home shows as playing.
                self.playing_from = None;
                self.start_list(&tracks, i)
            }
            Message::PlayNextAll(list) => {
                if let Some(sent) = self.jam_add(&list, true) {
                    return sent;
                }
                if self.queue.current().is_none() {
                    return self.update(Message::PlayList(list, 0));
                }
                // Reverse order, each as "next": the first song ends up first.
                let mut fx = Vec::new();
                for t in list.iter().rev() {
                    fx.extend(self.queue.enqueue(t, true, self.position));
                }
                fx.retain(|e| !matches!(e, Effect::Toast(_)));
                let n = list.len();
                let c = self.want_covers(list.iter(), PX_SMALL, false);
                let toast = self.toast(format!("Playing next: {n} song{}", if n == 1 { "" } else { "s" }));
                Task::batch([self.run(fx), c, toast])
            }
            Message::PlayRow(i) => {
                if let Some(v) = self.list_rows().get(i).and_then(|t| t.video_id.clone()) {
                    self.row_errors.remove(&v);
                }
                let rows = self.list_rows().to_vec();
                self.playing_from = self.page_title();
                self.start_list(&rows, i)
            }
            Message::PlayMix => match self.feed.ready().and_then(mix_shelf) {
                Some((si, ii)) => self.update(Message::PlayShelf(si, ii)),
                None => self.go(Route::Discover),
            },
            Message::PlayShelf(si, ii) => {
                let Some(s) = self.feed.ready().and_then(|f| f.shelves.get(si)) else { return Task::none() };
                let Some(t) = s.items.get(ii).cloned() else { return Task::none() };
                if t.kind != Kind::Song {
                    return match open_route(&t) {
                        Some(r) => self.go(r),
                        None => Task::none(),
                    };
                }
                let items = s.items.clone();
                self.playing_from = Some(s.title.clone());
                self.start_list(&items, ii)
            }
            Message::Enqueue(t, next) => {
                if let Some(sent) = self.jam_add(std::slice::from_ref(&t), next) {
                    return sent;
                }
                // Nothing to wait for: it starts at once, so it is a choice of what to play.
                if self.queue.current().is_none() {
                    return self.update(Message::PlayList(vec![t], 0));
                }
                let fx = self.queue.enqueue(&t, next, self.position);
                let c = self.want_covers(std::iter::once(&t), PX_SMALL, false);
                Task::batch([self.run(fx), c])
            }
            Message::QueueJump(k) => {
                let fx = self.queue.jump(k, self.position);
                self.run(fx)
            }
            Message::QueueMove(from, to) => {
                self.queue.move_item(from, to);
                Task::none()
            }
            Message::QueueRemove(k) => {
                let playing = self.queue.current_index() == Some(k);
                let fx = self.queue.remove(k, self.audio.is_playing(), self.position);
                let covers = if playing { Task::none() } else { self.want_queue_covers(0) };
                Task::batch([self.run(fx), covers])
            }
            Message::QueueClear => {
                self.queue.clear_upcoming();
                if self.preloaded_next.is_some() && self.next_preload_id() != self.preloaded_next {
                    self.audio.clear_preload();
                    self.preloaded_next = None;
                }
                self.queue_focus = None;
                self.list_top()
            }
            Message::Autoplay(on) => {
                self.store.save_autoplay(on);
                let fx = self.queue.set_autoplay(on);
                self.run(fx)
            }
            Message::Next => {
                let fx = self.queue.next(self.position);
                self.run(fx)
            }
            Message::Prev => match self.queue.prev(self.position) {
                Some(fx) => self.run(fx),
                None => {
                    self.seek_here(0.0);
                    Task::none()
                }
            },
            // Its decoder is gone: only loading it again can play it.
            Message::TogglePlay if self.failed_to_start() && !self.audio.is_playing() => self.update(Message::RetryPlay),
            Message::TogglePlay if self.queue_over() => {
                let fx = self.queue.replay();
                self.run(fx)
            }
            Message::TogglePlay if self.held_at_end && !self.audio.is_playing() => {
                // Stopped by the sleep timer at the end of a song: Play goes on to the next one.
                self.held_at_end = false;
                let fx = self.queue.next(self.position);
                self.run(fx)
            }
            Message::Pause => {
                self.pause_here();
                Task::none()
            }
            Message::TogglePlay => {
                if self.audio.is_playing() {
                    self.disable_smart_repeat();
                    if !self.books.player.on() {
                        self.audio.set_speed(1.0);
                    }
                    self.audio.pause();
                    self.queue.on_pause();
                } else if self.queue.current().is_some() {
                    self.audio.play();
                }
                Task::none()
            }
            Message::Seek(s) => {
                // Held at the end by the sleep timer, then moved back into the song: Play resumes there.
                self.held_at_end = false;
                self.audio.seek(s);
                self.position = s;
                self.seek_drag = None;
                if let Some(sched) = &mut self.smart_repeat_scheduler {
                    sched.notify_seek(s);
                }
                Task::none()
            }
            Message::SeekDrag(s) => {
                match &mut self.seek_drag {
                    Some((_, at)) => *at = s,
                    None => self.seek_drag = Some((self.queue.current().and_then(|t| t.video_id.clone()), s)),
                }
                Task::none()
            }
            Message::SeekRelease => {
                let to = self.dragged_to();
                self.seek_drag = None;
                to.map_or_else(Task::none, |s| self.update(Message::Seek(s)))
            }
            Message::SpeakerMenu(open) => {
                self.sleep_menu = false;
                self.speakers = open.then(|| self.audio.output_devices());
                Task::none()
            }
            Message::PickSpeaker(name) => {
                self.speakers = None;
                self.audio.set_output_device(name.clone());
                self.store.save_output_device(name.as_deref());
                self.toast(match name {
                    Some(n) => format!("Playing on {n}"),
                    None => format!("Playing on the {THIS}'s current speaker"),
                })
            }
            Message::SleepMenu(open) => {
                self.sleep_menu = open;
                self.speakers = None;
                Task::none()
            }
            Message::CycleRepeat => {
                let mode = self.queue.repeat().cycle();
                self.queue.set_repeat(mode);
                self.store.save_repeat(mode);
                Task::none()
            }
            Message::SleepTimer(choice) => {
                self.speakers = None;
                self.sleep_menu = false;
                if let Some(m) = &mut self.desktop_menu {
                    m.open = false;
                }
                // The timer runs on the playback tick, which only runs while something is queued.
                if choice.is_some() && self.queue.current().is_none() {
                    return self.toast("Play something first, then set the sleep timer".into());
                }
                self.sleep = choice.map(|c| Timer::start(c, SystemTime::now()));
                if self.sleep == Some(Timer::EndOfSong) && self.preloaded_next.is_some() {
                    self.audio.clear_preload();
                    self.preloaded_next = None;
                }
                self.sleep_gain = 1.0;
                self.audio.set_volume(self.volume);
                let label = self.sleep.map_or_else(|| "Sleep timer off".to_owned(), |t| t.label(SystemTime::now(), self.played_unit()));
                self.toast(label)
            }
            Message::CopyText(t) => Task::batch([iced::clipboard::write(t), self.toast("Link copied".into())]),
            Message::CopyLink(t) => match t.share_text() {
                Some(text) => Task::batch([iced::clipboard::write(text), self.toast("Link copied".into())]),
                None => self.toast("This has no link to share".into()),
            },
            Message::Volume(v) => {
                self.volume = v.clamp(0.0, 1.0);
                self.muted_from = None;
                self.audio.set_volume(self.volume);
                self.volume_seq += 1;
                let seq = self.volume_seq;
                Task::perform(sleep(VOLUME_SAVE_AFTER), move |_| Message::SaveVolume(seq))
            }
            Message::SaveVolume(seq) => {
                if seq == self.volume_seq {
                    self.store.save_volume(self.volume);
                }
                Task::none()
            }
            Message::ToggleMute => {
                match self.muted_from.take() {
                    Some(v) => self.volume = v,
                    None => {
                        self.muted_from = Some(self.volume);
                        self.volume = 0.0;
                    }
                }
                self.audio.set_volume(self.volume);
                Task::none()
            }
            // A book is no song: nothing about it is reported.
            Message::Like(t) if t.book.is_some() => Task::none(),
            Message::Like(t) => {
                let Some(v) = t.video_id.clone() else { return Task::none() };
                let was = self.is_liked(&t);
                self.set_liked(&v, !was);
                let msg = if was { format!("Removed from Likes: {}", t.title) } else { format!("Liked: {}", t.title) };
                Task::batch([self.save_like(t), self.toast(msg)])
            }
            Message::Reported(session, _) if session != self.session_gen => Task::none(),
            Message::Reported(_, r) => r.map_or_else(|e| self.ask_if_refused(&e), |()| Task::none()),
            Message::CardMenu(m) => {
                self.menu = None;
                self.card_menu = m.map(|b| (b.0, b.1, false));
                Task::none()
            }
            Message::CardAction(RowAct::AddTo) => {
                let Some((t, _, add)) = &mut self.card_menu else { return Task::none() };
                *add = true;
                let song = t.clone();
                Task::batch([self.load_my_playlists(), self.playlists_with(Some(song))])
            }
            Message::CardAction(a) => {
                let Some((t, _, _)) = self.card_menu.take() else { return Task::none() };
                self.row_act(t, a)
            }
            Message::NotForMe(t) => {
                let Some(v) = t.video_id.clone() else { return Task::none() };
                let queued = self.picked_to_come(&v).map(|k| (k, self.queue.generation()));
                let before = TurnDown { song: (*t).clone(), feed: self.feed.ready().cloned(), likes: self.likes.ready().cloned(), liked: self.is_liked(&t), queued };
                if let Some((k, _)) = queued {
                    self.queue.remove(k, false, self.position);
                }
                if let Load::Ready(f) = &mut self.feed {
                    for s in &mut f.shelves {
                        s.items.retain(|x| x.video_id.as_ref() != Some(&v));
                    }
                    f.shelves.retain(|s| !s.items.is_empty());
                    save_cached_feed(&self.login.0, f);
                    self.layout_shelves();
                }
                if let Load::Ready(l) = &mut self.likes {
                    l.retain(|x| x.video_id.as_ref() != Some(&v));
                }
                self.set_liked(&v, false);
                self.hearts.insert(v, false); // a like on its way isn't waited for any more
                self.menu = None;
                self.hover = None;
                self.focus = None;
                let (c, session) = (self.client.clone(), self.session_gen);
                let song = (*t).clone();
                self.not_for_me = Some(before);
                let said = self.toast_for("We won't recommend this again".into(), motion::ERROR_TOAST_STAY);
                self.toast_action = Some(("Undo", Message::NotForMeUndo));
                // The songs after it moved up: one of them is on screen for the first time.
                let said = Task::batch([said, self.want_discover_covers()]);
                // Said, undone and said again before the first answer: the one on its way does it.
                if t.video_id.clone().is_some_and(|v| self.turning.insert(v, None).is_some()) {
                    return said;
                }
                Task::batch([
                    said,
                    Task::perform(async move { c.event(&song, tapedeck_core::Event::Dislike).await.map(|_| ()).map_err(err) }, move |r| Message::TurnedDown(session, t.clone(), r)),
                ])
            }
            Message::TurnedDown(s, _, Err(e)) | Message::TakenBack(s, _, _, Err(e)) | Message::TurnedDownLoaded(s, Err(e)) | Message::LockDone(s, _, Err(e))
            | Message::LikeSaved(s, _, _, Err(e))
                if s == self.session_gen && signed_out(&e) =>
            {
                self.session_over(SIGNED_OUT)
            }
            Message::LikeSaved(session, _, _, _) if session != self.session_gen => Task::none(),
            Message::LikeSaved(_, t, on, r) => {
                // Not waited for any more: "Don't recommend this" came after it, and that is what counts.
                let Some(v) = t.video_id.clone().filter(|_| self.heart_answered(&t)) else { return Task::none() };
                let pressed_again = self.is_liked(&t) != on;
                let ask = r.as_ref().err().map_or_else(Task::none, |e| self.ask_if_refused(e));
                let then = match r {
                    Ok(()) if pressed_again => self.save_like(*t),
                    // Unliked: its row on the Likes page fades out, then leaves the list, which the sidebar counts.
                    Ok(()) if !on => {
                        self.unliked.insert(v, Instant::now());
                        Task::perform(sleep(motion::ROW_OUT), |_| Message::LikesPrune)
                    }
                    // It was not saved: the heart is as it was before, and the toast says so.
                    Err(e) if !pressed_again => {
                        self.set_liked(&v, !on);
                        self.error_toast(format!("Not saved: {e}"), Message::Like(*t))
                    }
                    _ => Task::none(),
                };
                Task::batch([ask, then])
            }
            Message::TurnedDown(session, _, _) if session != self.session_gen => Task::none(),
            // Undone while it was on its way: the opinion that takes it back goes after it, never before.
            Message::TurnedDown(_, t, Ok(())) => match t.video_id.as_ref().and_then(|v| self.turning.remove(v)).flatten() {
                Some(event) => self.take_back(*t, event),
                None => Task::none(),
            },
            // It was not saved: the song is back where it was, and the toast says so.
            Message::TurnedDown(_, t, Err(e)) => {
                if t.video_id.as_ref().and_then(|v| self.turning.remove(v)).flatten().is_some() {
                    return Task::none(); // it was undone already, and never saved
                }
                if self.not_for_me.as_ref().is_some_and(|n| n.song.video_id == t.video_id) {
                    self.turn_back_up();
                }
                Task::batch([self.ask_if_refused(&e), self.error_toast(format!("Not saved: {e}"), Message::NotForMe(t))])
            }
            Message::NotForMeUndo => {
                let Some((t, liked)) = self.turn_back_up() else { return Task::none() };
                self.toast = None;
                self.toast_action = None;
                // "Unlike" is the neutral word: neither liked nor turned down, on every server version.
                let event = if liked { tapedeck_core::Event::Like } else { tapedeck_core::Event::Unlike };
                if let Some(next) = t.video_id.as_ref().and_then(|v| self.turning.get_mut(v)) {
                    *next = Some(event);
                    return Task::none();
                }
                self.take_back(t, event)
            }
            Message::TakenBack(session, ..) if session != self.session_gen => Task::none(),
            Message::TakenBack(_, t, on, r) => {
                let pressed_again = self.heart_answered(&t) && self.is_liked(&t) != on;
                // The server still has it turned down: ask it what is true now.
                let Err(e) = r else { return if pressed_again { self.save_like(*t) } else { Task::none() } };
                let said = self.toast(format!("Not saved, it still isn't recommended: {e}"));
                let likes = if matches!(self.likes, Load::Ready(_)) { self.load_likes() } else { Task::none() };
                Task::batch([said, self.load_turned_down(), self.load_feed(false), likes])
            }
            Message::SetKeepOn(_) | Message::SetUpHere | Message::StoryToBackrooms(_) => Task::none(), // the desktop shell does these
            Message::TurnedDownLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::TurnedDownLoaded(_, r) => {
                self.turned_down = r.map_or_else(Load::Failed, Load::Ready);
                let covers: Vec<Track> = self.turned_down.ready().map_or(Vec::new(), |l| l.iter().map(|d| d.track.clone()).collect());
                self.want_covers(covers.iter(), crate::covers::PX_SMALL, true)
            }
            Message::TakeBack(t) => {
                if let Load::Ready(l) = &mut self.turned_down {
                    l.retain(|d| d.track.video_id != t.video_id);
                }
                // Turned down on another device, its heart may still show here: that is no press to send after this.
                if let Some(v) = &t.video_id {
                    self.set_liked(v, false);
                }
                let said = self.toast(format!("{} can be recommended again", t.title));
                Task::batch([said, self.take_back(*t, tapedeck_core::Event::Unlike)])
            }
            Message::LockAsk(on) => {
                self.lock = on.map(|on| LockForm { on, ..Default::default() });
                if self.lock.is_some() { self.show_question(lock_form_id()) } else { Task::none() }
            }
            Message::LockTyped(p) => {
                if let Some(l) = &mut self.lock {
                    l.password = p.0;
                    l.error = None;
                }
                Task::none()
            }
            Message::LockGo => {
                let Some(l) = self.lock.as_mut().filter(|l| !l.busy && !l.password.is_empty()) else { return Task::none() };
                l.busy = true;
                let (c, session, on, p) = (self.client.clone(), self.session_gen, l.on, l.password.clone());
                Task::perform(async move { c.encrypt_history(on, &p).await.map_err(err) }, move |r| Message::LockDone(session, on, r))
            }
            Message::LockDone(session, _, _) if session != self.session_gen => Task::none(),
            Message::LockDone(_, on, Ok(n)) => {
                self.lock = None;
                if let Some(w) = &mut self.whoami {
                    w.history_encrypted = Some(on);
                }
                let devices = match n {
                    0 => String::new(),
                    1 => ". 1 other device was signed out".to_owned(),
                    n => format!(". {n} other devices were signed out"),
                };
                self.toast(format!("{}{devices}", if on { "Your listening history is encrypted" } else { "Your listening history is not encrypted any more" }))
            }
            Message::LockDone(_, _, Err(e)) => {
                let Some(l) = &mut self.lock else { return self.toast(e) };
                l.busy = false;
                l.error = Some(e);
                Task::none()
            }
            Message::LikesPrune => {
                let now = Instant::now();
                let done: Vec<String> = self.unliked.iter().filter(|(_, s)| now.saturating_duration_since(**s) >= motion::ROW_OUT).map(|(v, _)| v.clone()).collect();
                if let Load::Ready(l) = &mut self.likes {
                    l.retain(|t| t.video_id.as_ref().is_none_or(|v| !done.contains(v)));
                }
                self.unliked.retain(|v, _| !done.contains(v));
                if self.route == Route::Likes {
                    self.hover = None; // the rows below moved up
                }
                Task::none()
            }
            Message::JobsLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::JobsLoaded(_, r) => match r {
                Ok(j) => {
                    self.jobs = Load::Ready(j);
                    Task::none()
                }
                // A failed poll keeps the last list; a failed first load shows on the page.
                Err(e) if matches!(self.jobs, Load::Ready(_)) => {
                    let _ = e;
                    Task::none()
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| a.jobs = Load::Failed(e)),
            },
            Message::JobsPoll(_) => self.load_jobs(),
            Message::PermissionsLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::PermissionsLoaded(_, r) => match r {
                Ok(p) => {
                    self.permissions = Load::Ready(p);
                    Task::none()
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| {
                    if e.contains("403") || !matches!(a.permissions, Load::Ready(_)) {
                        a.permissions = Load::Failed(e);
                    }
                }),
            },
            Message::RulesLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::RulesLoaded(_, r) => match r {
                Ok(list) => {
                    self.rules = Load::Ready(list);
                    Task::none()
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| {
                    if e.contains("403") || !matches!(a.rules, Load::Ready(_)) {
                        a.rules = Load::Failed(e);
                    }
                }),
            },
            Message::SetPermission(p, on) => {
                let Load::Ready(perms) = &mut self.permissions else { return Task::none() };
                set_permission(perms, p, on);
                let c = self.client.clone();
                Task::perform(async move { c.set_permission(p, on).await.map_err(err) }, Message::PermissionsSaved)
            }
            Message::SetUndo(v) => {
                let Load::Ready(perms) = &mut self.permissions else { return Task::none() };
                perms.undo = v.to_owned();
                let c = self.client.clone();
                Task::perform(async move { c.set_undo(v).await.map_err(err) }, Message::PermissionsSaved)
            }
            Message::PermissionsSaved(r) => match r {
                Ok(p) => {
                    self.permissions = Load::Ready(p);
                    Task::none()
                }
                // Show what the server has, and why the change did not stick.
                Err(e) => Task::batch([self.toast(format!("Not changed: {e}")), self.enter(Route::Privacy)]),
            },
            Message::RemoveRule(id) => {
                if let Load::Ready(rules) = &mut self.rules {
                    rules.retain(|r| r.id != id);
                }
                let c = self.client.clone();
                Task::perform(async move { c.remove_private_rule(id).await.map(|_| ()).map_err(err) }, Message::RuleRemoved)
            }
            Message::RuleRemoved(r) => match r {
                Ok(()) => Task::none(),
                Err(e) => Task::batch([self.toast(format!("Rule not removed: {e}")), self.enter(Route::Privacy)]),
            },
            Message::PrivacySettingsLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::PrivacySettingsLoaded(_, r) => match r {
                Ok(p) => {
                    self.privacy_settings = Load::Ready(p);
                    self.full_search = true;
                    Task::none()
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| {
                    if e == "not found" {
                        a.full_search = false;
                        // Chosen on another server, or before this one was known.
                        a.search_source = palette::SearchSource::YouTube;
                        if a.palette.filter == Filter::Playlists {
                            a.palette.filter = Filter::All;
                        }
                    }
                    if e.contains("403") || !matches!(a.privacy_settings, Load::Ready(_)) {
                        a.privacy_settings = Load::Failed(e);
                    }
                }),
            },
            Message::SetVisitorReporting(on) => {
                let prev = match &mut self.privacy_settings {
                    Load::Ready(p) => {
                        let old = p.visitor_reporting;
                        p.visitor_reporting = on;
                        Some(old)
                    }
                    _ => None,
                };
                let (c, session) = (self.client.clone(), self.session_gen);
                Task::perform(
                    async move { c.set_visitor_reporting(on).await.map_err(err) },
                    move |r| Message::PrivacySettingsSaved(session, false, prev, r),
                )
            }
            Message::ResetVisitorId => {
                let (c, session) = (self.client.clone(), self.session_gen);
                Task::perform(
                    async move { c.reset_visitor_id().await.map_err(err) },
                    move |r| Message::PrivacySettingsSaved(session, true, None, r),
                )
            }
            Message::PrivacySettingsSaved(session, _, _, _) if session != self.session_gen => Task::none(),
            Message::PrivacySettingsSaved(_, is_reset, prev, r) => match r {
                Ok(p) => {
                    let msg = if is_reset {
                        "Anonymous YouTube ID wiped".to_owned()
                    } else if p.visitor_reporting {
                        "YouTube personalized shelves enabled".to_owned()
                    } else {
                        "YouTube play reporting paused (local-only Genius)".to_owned()
                    };
                    self.privacy_settings = Load::Ready(p);
                    self.feed = Load::Idle;
                    clear_cached_feed(&self.login.0);
                    // Now, and not when Home opens: Home may be open already, and Back may lead to one of its mixes.
                    Task::batch([self.toast(msg), self.load_feed(false)])
                }
                Err(e) => {
                    if let (Some(old), Load::Ready(p)) = (prev, &mut self.privacy_settings) {
                        p.visitor_reporting = old;
                    }
                    self.failed_or_signed_out(e, |a, e| a.toast(format!("Not changed: {e}")))
                }
            },
            Message::ExportData => {
                if self.exporting_data {
                    return Task::none();
                }
                self.exporting_data = true;
                let (c, session) = (self.client.clone(), self.session_gen);
                Task::perform(
                    async move {
                        let (raw_name, bytes) = c.export_data_bytes().await.map_err(err)?;
                        let filename = std::path::Path::new(&raw_name)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
                            .unwrap_or("tapedeck-export.json")
                            .to_owned();
                        let home = std::env::var_os("HOME")
                            .or_else(|| std::env::var_os("USERPROFILE"))
                            .map(std::path::PathBuf::from);
                        let base_dir = home
                            .as_ref()
                            .map(|h| h.join("Downloads"))
                            .filter(|d| d.is_dir())
                            .or(home)
                            .unwrap_or_else(std::env::temp_dir);
                        let dest = free_path(base_dir.join(&filename));
                        write_private_file(&dest, &bytes).map_err(|e| e.to_string())?;
                        Ok(dest.to_string_lossy().into_owned())
                    },
                    move |r| Message::DataExported(session, r),
                )
            }
            Message::DataExported(session, _) if session != self.session_gen => Task::none(),
            Message::DataExported(_, r) => {
                self.exporting_data = false;
                match r {
                    Ok(path) => self.toast(format!("Exported to {path}")),
                    Err(e) => self.failed_or_signed_out(e, |a, e| {
                        a.toast(needs_update(&e, "download your data").unwrap_or_else(|| format!("Export failed: {e}")))
                    }),
                }
            }
            Message::ResetTaste => {
                if !self.reset_taste_confirm {
                    self.reset_taste_confirm = true;
                    return Task::none();
                }
                self.reset_taste_confirm = false;
                let (c, session) = (self.client.clone(), self.session_gen);
                Task::perform(async move { c.reset_taste().await.map_err(err) }, move |r| Message::TasteReset(session, r))
            }
            Message::TasteReset(session, _) if session != self.session_gen => Task::none(),
            Message::TasteReset(_, r) => match r {
                Ok(res) => {
                    self.history_list = Load::Ready(Vec::new());
                    self.layout_history();
                    self.feed = Load::Idle;
                    self.feed_from = self.feed_seq + 1;
                    self.not_for_me = None;
                    if let Load::Ready(l) = &mut self.turned_down {
                        l.clear();
                    }
                    clear_cached_feed(&self.login.0);
                    if let Load::Ready(p) = &mut self.privacy_settings
                        && res.visitor_reset
                    {
                        p.has_visitor_id = false;
                    }
                    let said = self.toast(format!("Taste reset ({} items removed; library & playlists kept)", res.removed));
                    Task::batch([said, self.load_from_history()])
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| {
                    a.toast(needs_update(&e, "clear your taste").unwrap_or_else(|| format!("Reset failed: {e}")))
                }),
            },
            Message::ImportChoose | Message::OpenLink(_) => Task::none(), // the desktop shell opens these
            Message::ImportPath(p) => self.send_export(vec![p]),
            // A drop on the sign-in screen, or while an upload is on its way, is not an import.
            Message::FileDropped(_) if self.route == Route::Login || self.client.token().is_none() || self.import_sending() => {
                Task::none()
            }
            Message::FileDropped(p) => {
                // Several files dropped together arrive one message each: gather them, then send one import.
                self.import_drops.push(p);
                if self.import_drops.len() > 1 {
                    return Task::none();
                }
                Task::perform(sleep(Duration::from_millis(250)), |_| Message::DropsSettled)
            }
            Message::DropsSettled => {
                // A drop anywhere is meant as an import: show the page and start.
                let paths = std::mem::take(&mut self.import_drops);
                let go = if self.route == Route::Import { Task::none() } else { self.go(Route::Import) };
                Task::batch([go, self.send_export(paths)])
            }
            Message::ImportSent(session, _) if session != self.import_session => Task::none(), // signed out since
            Message::ImportSent(_, r) => match r {
                Ok((job, skipped)) => {
                    self.import_note = None;
                    self.import_skipped = skipped;
                    self.import = Load::Ready(Some(*job));
                    // Its playlists are on the server already, still importing; `PlaylistPoll` follows them from there.
                    self.load_my_playlists()
                }
                Err((true, e)) => self.failed_or_signed_out(e, |a, e| a.import_note = Some((true, e))),
                Err((false, e)) => {
                    self.import_note = Some((true, e)); // a local file problem: its name may contain anything
                    Task::none()
                }
            },
            Message::ImportLoaded(session, _) if session != self.import_session => Task::none(), // signed out since
            Message::ImportLoaded(_, r) => {
                self.import_polling = false;
                let ran = self.import_running();
                match r {
                    Ok(j) => self.import = Load::Ready(j.map(|b| *b)),
                    // A failed poll keeps what is on screen and the next tick tries again; signed out still signs out.
                    Err(e) if matches!(self.import, Load::Ready(_)) => {
                        let keep = self.import.clone();
                        return self.failed_or_signed_out(e, move |a, _| a.import = keep);
                    }
                    Err(e) => return self.failed_or_signed_out(e, |a, e| a.import = Load::Failed(e)),
                }
                // Over: Your Library shows what it brought, the likes too.
                if ran && !self.import_running() { Task::batch([self.load_my_playlists(), self.load_sidebar()]) } else { Task::none() }
            }
            Message::ImportPoll(_) if self.import_polling => Task::none(), // the last answer hasn't come back yet
            Message::ImportPoll(_) => self.load_import(),
            Message::StatusLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::StatusLoaded(_, r) => match r {
                Ok(s) => {
                    self.status = Load::Ready(s);
                    Task::none()
                }
                Err(e) if matches!(self.status, Load::Ready(_)) => {
                    let _ = e;
                    Task::none()
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| a.status = Load::Failed(e)),
            },
            Message::CheckStream => {
                self.checking = true;
                let c = self.client.clone();
                Task::perform(async move { c.check_stream().await.map_err(err) }, Message::StreamChecked)
            }
            Message::StreamChecked(r) => {
                self.checking = false;
                match r {
                    Ok(y) => {
                        if let Load::Ready(s) = &mut self.status {
                            s.youtube = Some(y);
                        }
                        Task::none()
                    }
                    Err(e) => self.toast(format!("Check failed: {e}")),
                }
            }
            Message::ProxyLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::ProxyLoaded(_, r) => match r {
                Ok(p) => {
                    if !self.proxy_busy {
                        self.proxy_input = p.url.clone().unwrap_or_default();
                    }
                    self.proxy = Load::Ready(p);
                    Task::none()
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| {
                    if e.contains("403") || !matches!(a.proxy, Load::Ready(_)) {
                        a.proxy = Load::Failed(e);
                    }
                }),
            },
            Message::ProxyInput(v) => {
                self.proxy_input = v;
                self.proxy_note = None;
                Task::none()
            }
            Message::TestProxy => {
                if self.proxy_busy {
                    return Task::none();
                }
                self.proxy_busy = true;
                self.proxy_note = None;
                let url = {
                    let t = self.proxy_input.trim().to_owned();
                    (!t.is_empty()).then_some(t)
                };
                let (c, session) = (self.client.clone(), self.session_gen);
                Task::perform(
                    async move { c.test_proxy(url.as_deref()).await.map_err(err) },
                    move |r| Message::ProxyTested(session, r),
                )
            }
            Message::ProxyTested(session, _) if session != self.session_gen => Task::none(),
            Message::ProxyTested(_, r) => {
                self.proxy_busy = false;
                match r {
                    Ok(res) => {
                        self.proxy_note = Some((res.ok, res.detail.clone()));
                        self.toast(res.detail)
                    }
                    Err(e) => self.failed_or_signed_out(e, |a, e| {
                        a.proxy_note = Some((false, e.clone()));
                        a.toast(format!("Proxy test failed: {e}"))
                    }),
                }
            }
            Message::SaveProxy => {
                if self.proxy_busy {
                    return Task::none();
                }
                self.proxy_busy = true;
                self.proxy_note = None;
                let url = {
                    let t = self.proxy_input.trim().to_owned();
                    (!t.is_empty()).then_some(t)
                };
                let (c, session) = (self.client.clone(), self.session_gen);
                Task::perform(
                    async move { c.set_proxy(url.as_deref()).await.map_err(err) },
                    move |r| Message::ProxySaved(session, r),
                )
            }
            Message::ClearProxy => {
                if self.proxy_busy {
                    return Task::none();
                }
                self.proxy_busy = true;
                self.proxy_note = None;
                let (c, session) = (self.client.clone(), self.session_gen);
                Task::perform(
                    async move { c.set_proxy(None).await.map_err(err) },
                    move |r| Message::ProxySaved(session, r),
                )
            }
            Message::ProxySaved(session, _) if session != self.session_gen => Task::none(),
            Message::ProxySaved(_, r) => {
                self.proxy_busy = false;
                match r {
                    Ok(p) => {
                        self.proxy_input = p.url.clone().unwrap_or_default();
                        if let Load::Ready(s) = &mut self.status {
                            s.proxy_configured = Some(p.configured);
                            s.proxy_url = p.url.clone();
                        }
                        self.feed = Load::Idle;
                        clear_cached_feed(&self.login.0);
                        let msg = if p.configured {
                            "Proxy saved and applied live".to_owned()
                        } else {
                            "Proxy cleared — using direct / system VPN".to_owned()
                        };
                        self.proxy = Load::Ready(p);
                        self.proxy_note = Some((true, msg.clone()));
                        Task::batch([self.toast(msg), self.load_feed(false)])
                    }
                    Err(e) => self.failed_or_signed_out(e, |a, e| {
                        a.proxy_note = Some((false, e.clone()));
                        a.toast(format!("Proxy not saved: {e}"))
                    }),
                }
            }
            Message::PairPhone => {
                if self.pairing_busy {
                    return Task::none();
                }
                if self.phone_address().is_none() {
                    return self.toast(format!("No address a phone can reach yet. Connect this {THIS} to Wi-Fi and try again."));
                }
                self.pairing_busy = true;
                let (c, session) = (self.client.clone(), self.session_gen);
                Task::perform(async move { c.pair_code().await.map_err(err) }, move |r| Message::PairMade(session, r))
            }
            Message::PairMade(session, _) if session != self.session_gen => Task::none(),
            Message::PairMade(_, r) => {
                self.pairing_busy = false;
                match (r, self.phone_address()) {
                    (Ok(p), Some(server)) => {
                        self.pairing = Pairing::new(&server, p, crate::when::now_secs());
                        Task::none()
                    }
                    (Ok(_), None) => self.toast(format!("No address a phone can reach yet. Connect this {THIS} to Wi-Fi and try again.")),
                    (Err(e), _) => Task::batch([self.ask_if_refused(&e), self.toast(format!("Couldn't make a pairing code: {e}"))]),
                }
            }
            Message::PairTick => {
                if self.pairing.as_ref().is_some_and(|p| p.left(crate::when::now_secs()) == 0) {
                    self.pairing = None;
                }
                Task::none()
            }
            Message::RulesReload => {
                if !matches!(self.route, Route::Privacy | Route::Settings) {
                    return Task::none();
                }
                let session = self.session_gen;
                let c = self.client.clone();
                Task::perform(async move { c.private_rules().await.map_err(err) }, move |r| Message::RulesLoaded(session, r))
            }
            Message::HistoryLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::HistoryLoaded(_, r) => match r {
                Ok(list) => {
                    let covers: Vec<String> = list.iter().filter_map(|e| e.cover.clone()).collect();
                    self.history_list = Load::Ready(list);
                    self.layout_history();
                    self.covers.want(covers.into_iter().map(|c| (c, PX_SMALL)), true);
                    self.pump_covers()
                }
                Err(e) => self.failed_or_signed_out(e, |a, e| {
                    if !matches!(a.history_list, Load::Ready(_)) {
                        a.history_list = Load::Failed(e);
                    }
                }),
            },
            Message::PlayHistory(k) => match self.history_list.ready().and_then(|l| l.get(k)) {
                Some(e) => {
                    let t = history_track(e);
                    self.history_focus = Some(k);
                    self.update(Message::PlayList(vec![t], 0))
                }
                None => Task::none(),
            },
            Message::HistoryRemove(id) => {
                if let Load::Ready(l) = &mut self.history_list {
                    l.retain(|e| e.id != id);
                }
                self.layout_history();
                self.hover = None;
                let n = self.history_list.ready().map_or(0, |l| l.len());
                self.history_focus = self.history_focus.filter(|_| n > 0).map(|f| f.min(n.saturating_sub(1)));
                let c = self.client.clone();
                Task::perform(async move { c.remove_history(Some(id)).await.map(|_| ()).map_err(err) }, Message::HistoryChanged)
            }
            Message::HistoryClear => {
                if !self.history_confirm {
                    self.history_confirm = true;
                    return Task::none();
                }
                self.history_confirm = false;
                self.history_list = Load::Ready(Vec::new());
                self.layout_history();
                self.history_focus = None;
                let c = self.client.clone();
                Task::perform(async move { c.remove_history(None).await.map(|_| ()).map_err(err) }, Message::HistoryChanged)
            }
            Message::HistoryChanged(r) => match r {
                // Home is made from the history. What was removed leaves it too, on this computer's disk and in what Undo keeps.
                Ok(()) => {
                    self.feed = Load::Loading;
                    self.feed_refreshing = false;
                    self.feed_from = self.feed_seq + 1;
                    clear_cached_feed(&self.login.0);
                    if let Some(n) = &mut self.not_for_me {
                        n.feed = None;
                    }
                    // On any page: "Don't recommend this" knows the mix that plays by it. One request at a time, however many songs
                    // go: each waits in the server for a new Home. The answer to one from before asks again.
                    if self.feed_out { Task::none() } else { self.load_from_history() }
                }
                // Show the server's list again, and say why the change did not stick.
                Err(e) => Task::batch([self.toast(format!("History not changed: {e}")), self.enter(Route::History)]),
            },
            Message::LibraryFilter(q) => {
                self.library_filter = q;
                self.library_shown = self.library.ready().map(|l| filter_rows(l, &self.library_filter)).unwrap_or_default();
                self.list_view.0 = 0.0;
                let shown: Vec<Track> = self.library_shown.iter().take(40).cloned().collect();
                Task::batch([
                    operation::scroll_to(list_id(), scrollable::AbsoluteOffset { x: None, y: Some(0.0) }),
                    self.want_covers(shown.iter(), PX_SMALL, true),
                ])
            }
            Message::Download(item, label) => {
                self.menu = None;
                let c = self.client.clone();
                let t = self.toast(format!("Downloading: {label}"));
                Task::batch([t, Task::perform(async move { c.download(&[item]).await.map_err(err) }, Message::Downloaded)])
            }
            Message::DownloadMany(items, label) => {
                let c = self.client.clone();
                let t = self.toast(format!("Downloading: {label}"));
                Task::batch([t, Task::perform(async move { c.download(&items).await.map_err(err) }, Message::Downloaded)])
            }
            Message::Downloaded(r) => match r {
                // The new job shows on Activity and in its badge.
                Ok(_) => self.load_jobs(),
                Err(e) => self.toast(format!("Download failed: {e}")),
            },
            Message::Radio(v) => {
                self.play_seq += 1;
                let (c, seq) = (self.client.clone(), self.play_seq);
                Task::perform(async move { c.radio(&v).await.map_err(err) }, move |r| Message::RadioLoaded(seq, r))
            }
            Message::RadioLoaded(seq, _) if seq != self.play_seq => Task::none(),
            Message::RadioLoaded(_, r) => match r {
                Ok(list) if !list.is_empty() => {
                    self.playing_from = Some("Radio".to_owned());
                    self.start_list(&list, 0)
                }
                Ok(_) => self.toast("No radio for this song".into()),
                Err(e) => self.toast(format!("Radio failed: {e}")),
            },
            Message::Hide(t) => {
                let Some((kind, key, r#ref)) = palette::hide_rule(&t).filter(|_| self.owns_server()) else { return Task::none() };
                let label = if kind == "song" { format!("{} by {}", t.title, t.artist_line()) } else { t.title.clone() };
                let c = self.client.clone();
                Task::perform(
                    async move { c.add_private_rule(kind, &key, r#ref.as_deref(), &label).await.map(|_| label).map_err(err) },
                    Message::Hidden,
                )
            }
            Message::Hidden(Ok(label)) => Task::batch([self.toast(format!("Hidden from agents: {label}")), Task::done(Message::RulesReload)]),
            Message::Hidden(Err(e)) => self.toast(format!("Not hidden: {e}")),
            Message::AutoplayLoaded(session, _, _) if session != self.session_gen => Task::none(),
            Message::AutoplayLoaded(_, g, r) => {
                let fx = match r {
                    Ok(more) => {
                        let t = self.want_covers(more.iter(), PX_SMALL, false);
                        let fx = self.queue_goes_on(|q| q.autoplay_arrived(g, more));
                        return Task::batch([self.run(fx), t]);
                    }
                    Err(_) => self.queue.autoplay_failed(g),
                };
                self.run(fx)
            }
            Message::Tick(now) => {
                self.now = now;
                self.expire_palette_close();
                let t = self.tick();
                Task::batch([t, self.social_tell()])
            }
            Message::Frame(now) => self.frame(now),
            Message::Resized(s) => {
                self.window = s;
                self.layout_quick_cols();
                self.layout_shelves();
                self.want_discover_covers()
            }
            Message::ToggleColumn => {
                self.column_hidden = !self.column_hidden;
                self.panels_moved()
            }
            Message::ShowRight(which) => {
                if self.window.width < th::COLLAPSE_BELOW {
                    let page = match which {
                        RightPanel::Queue => Route::Queue,
                        RightPanel::NowPlaying => Route::NowPlaying,
                        RightPanel::Friends => Route::Friends,
                    };
                    return if self.route == page { self.update(Message::Back) } else { self.go(page) };
                }
                self.column_hidden = !self.column_hidden && self.right == which;
                self.right = which;
                self.panels_moved()
            }
            Message::ToggleRail => {
                self.rail_pick = Some(!self.rail());
                self.panels_moved()
            }
            Message::SideFilter(f) => {
                self.side_filter = f;
                self.side_view.0 = 0.0;
                self.want_side_covers()
            }
            Message::TopSearch(q) => {
                // A pasted link goes to the pane, which knows what to do with one.
                if let Some(l) = crate::social::link(&q) {
                    return self.open_social_link(l);
                }
                if q.starts_with("http") || q.starts_with("spotify:") {
                    self.search_q = q;
                    let find = self.search();
                    return Task::batch([find, self.open_palette()]);
                }
                if self.route != Route::Search {
                    self.palette.filter = Filter::All;
                    self.search = Load::Idle;
                    self.history.push(std::mem::replace(&mut self.route, Route::Search));
                    self.forward.clear();
                    self.hover = None;
                    self.menu = None;
                    self.list_view.0 = 0.0;
                }
                self.search_q = q;
                self.search()
            }
            Message::TopSearchFocus => operation::focus(top_search_id()),
            Message::SideScrolled(v) => {
                self.side_view = (v.absolute_offset().y, v.bounds().height);
                self.want_side_covers()
            }
            // Enter plays the first song found for what is typed (not for the search before it).
            Message::TopSearchSubmit => {
                if self.route == Route::Search && self.search_shown == self.search_seq && !self.list_rows().is_empty() { self.update(Message::PlayRow(0)) } else { Task::none() }
            }
            Message::ShuffleQueue => {
                let on = !self.queue.shuffled();
                self.queue.set_shuffle(on.then(clock_seed));
                self.want_queue_covers(0)
            }
            Message::WindowDrag => {
                self.account = None;
                window::latest().and_then(window::drag)
            }
            Message::WindowZoom => window::latest().and_then(window::toggle_maximize),
            Message::PlayMixCard(si) => {
                let Some(title) = self.feed.ready().and_then(|f| f.shelves.get(si)).map(|s| s.title.clone()) else { return Task::none() };
                if self.playing_from.as_ref() == Some(&title) && self.queue.current().is_some() && !self.queue_over() {
                    return self.update(Message::TogglePlay);
                }
                self.update(Message::PlayShelf(si, 0))
            }
            Message::Story(at) => {
                self.story_saved = false;
                self.story_shot = false;
                self.story_share = false;
                self.now = Instant::now();
                self.story = at.map(|i| (i, Instant::now()));
                let Some(r) = self.recap.ready() else { return Task::none() };
                let big = r.top_artists.first().and_then(|a| a.cover.clone());
                let rest: Vec<Track> =
                    r.top_artists.iter().map(|a| a.cover.clone()).chain(r.top_songs.iter().map(|s| s.cover.clone())).map(|cover| Track { cover, ..Default::default() }).collect();
                Task::batch([self.want_cover(big, PX_LARGE), self.want_covers(rest.iter(), PX_SHELF, true)])
            }
            Message::StoryStep(d) => {
                let n = self.recap.ready().map_or(0, |r| crate::view::story_len(r));
                let Some((i, _)) = self.story else { return Task::none() };
                let next = i as i64 + i64::from(d);
                // Past the last card the story closes; before the first it starts that card again.
                self.update(Message::Story((next < n as i64).then_some(next.max(0) as usize)))
            }
            Message::StoryShare => {
                self.story_share = true;
                self.update(Message::StorySave)
            }
            Message::StorySave => {
                // The card alone: its buttons hide for the one frame the picture is taken from, and it is shown finished.
                self.story_shot = true;
                if let Some((_, since)) = &mut self.story {
                    *since = since.checked_sub(Duration::from_secs(4)).unwrap_or(*since);
                }
                Task::perform(sleep(Duration::from_millis(80)), |_| ()).then(|()| window::latest().and_then(window::screenshot)).map(Message::StoryShot)
            }
            // Closed in the moment before the picture was taken: it would show whatever is there now.
            Message::StoryShot(_) if self.story.is_none() => {
                self.story_shot = false;
                self.story_share = false;
                Task::none()
            }
            Message::StoryShot(shot) => {
                self.story_shot = false;
                // The card's time starts again, so "Saved" can be read.
                if let Some((_, since)) = &mut self.story {
                    *since = Instant::now().checked_sub(Duration::from_secs(2)).unwrap_or(*since);
                }
                let card = crate::view::story_size(self.window);
                let name = self.recap.ready().map_or("Wrapped".to_owned(), |r| r.label.clone());
                let k = self.story.map_or(0, |(i, _)| i + 1);
                let window = self.window;
                if std::mem::take(&mut self.story_share) {
                    let cut = tokio::task::spawn_blocking(move || {
                        let c = shot.crop(card_in(&shot, window, card)).map_err(err)?;
                        Ok::<_, String>(std::sync::Arc::new(Picture { width: c.size.width, height: c.size.height, rgba: c.rgba.to_vec() }))
                    });
                    return Task::perform(async move { cut.await.map_err(err)? }, |r| r.map_or_else(|e| Message::StorySaved(Err(e)), Message::StoryToBackrooms));
                }
                Task::perform(async move { tokio::task::spawn_blocking(move || save_story(&shot, window, card, &name, k)).await.map_err(err)? }, Message::StorySaved)
            }
            Message::StorySaved(r) => match r {
                Ok(_) => {
                    self.story_saved = true;
                    Task::none()
                }
                Err(e) => self.toast(format!("Couldn't make the picture: {e}")),
            },
            Message::PagePlay if matches!(self.route, Route::Book(_) | Route::Podcast(_)) => self.book_page_play(),
            Message::PagePlay => {
                // Once the list has ended this button starts it again, not only its last song.
                if self.page_plays() && !self.queue_over() { self.update(Message::TogglePlay) } else { self.update(Message::PlayRow(0)) }
            }
            Message::Hover(h) => {
                self.hover = Some(h);
                Task::none()
            }
            Message::Unhover(h) => {
                if self.hover == Some(h) {
                    self.hover = None;
                }
                Task::none()
            }
            Message::DiscoverScrolled(v) => {
                let before = self.visible_shelves();
                self.discover_view = (v.absolute_offset().y, v.bounds().height);
                if self.visible_shelves() != before { self.want_discover_covers() } else { Task::none() }
            }
            Message::ListScrolled(v) => {
                self.list_view = (v.absolute_offset().y, v.bounds().height);
                if self.route == Route::Queue {
                    return self.want_queue_covers(((self.list_view.0 - queue_list_top(self)).max(0.0) / th::QUEUE_ROW) as usize);
                }
                let (head, row_h) = self.list_geometry();
                let first = ((self.list_view.0 - head).max(0.0) / row_h) as usize;
                let n = (self.list_view.1 / row_h) as usize + 2;
                let rows: Vec<Track> = self.list_rows().iter().skip(first).take(n).cloned().collect();
                self.want_covers(rows.iter(), PX_SMALL, true)
            }
            Message::Focus(f) => {
                // The shelf itself scrolls to keep the focused card in view.
                self.focus = f;
                Task::none()
            }
            Message::NowPlayingTab(t) => {
                self.np_tab = t;
                if t == NpTab::UpNext { self.want_queue_covers(0) } else { Task::none() }
            }
            Message::QueueFocus(f) => {
                self.queue_focus = f;
                Task::none()
            }
            Message::DragStart(from, grab) => {
                let y = queue_row_y(self, from) + grab;
                self.drag = Some(Drag { from, grab, y });
                self.queue_focus = Some(from);
                Task::none()
            }
            Message::DragMove(p) => {
                if let Some(d) = &mut self.drag {
                    d.y = p.y;
                }
                Task::none()
            }
            Message::DragBy(dy) => {
                if let Some(d) = &mut self.drag {
                    d.y += dy;
                }
                Task::none()
            }
            Message::DragEnd => {
                let Some(d) = self.drag.take() else { return Task::none() };
                let to = queue_drop_index(self, d);
                if let Some(to) = to
                    && to != d.from
                {
                    self.queue_focus = Some(to);
                    return self.update(Message::QueueMove(d.from, to));
                }
                Task::none()
            }
            Message::CommandPalette(open) => {
                if open {
                    self.open_palette()
                } else {
                    self.close_palette();
                    Task::none()
                }
            }
            Message::PaletteFilter(f) => {
                self.palette.filter = f;
                self.search()
            }
            Message::PaletteSelect(i) => {
                self.palette.sel = i;
                self.palette.in_actions = false;
                self.palette.act = 0;
                self.want_selected_cover()
            }
            // The pane fades out for 100 ms after it closes: a click or ↵ in that time does nothing.
            Message::PaletteAction(_) | Message::PaletteRun if !self.palette.open => Task::none(),
            Message::PaletteAction(i) => {
                self.palette.act = i;
                self.palette.in_actions = true;
                self.update(Message::PaletteRun)
            }
            Message::PaletteRun => {
                let items = palette::items(self);
                let Some(&item) = items.get(self.palette.sel) else { return Task::none() };
                let actions = palette::actions(self, item);
                let pick = if self.palette.in_actions {
                    actions.get(self.palette.act).map(|a| a.action.clone())
                } else if self.mods.command() && self.mods.shift() {
                    Some(Action::AddToQueue)
                } else if self.mods.command() {
                    Some(Action::PlayNext)
                } else {
                    actions.first().map(|a| a.action.clone())
                };
                match pick {
                    Some(a) => self.act(item, a),
                    None => Task::none(),
                }
            }
            Message::PaletteSubmit => if self.pane_item().is_some() { self.update(Message::PaletteRun) } else { Task::none() },
            Message::PastePrompt => iced::clipboard::read().map(Message::Pasted),
            Message::Pasted(text) => match text {
                Some(t) if !t.trim().is_empty() => {
                    self.search_q = t.trim().to_owned();
                    Task::batch([self.pane_top(), self.search(), operation::focus(palette_input_id())])
                }
                _ => self.toast("The clipboard has no link".into()),
            },
            Message::Key(e, captured) => self.key(e, captured),
            Message::ToastExpired(id) => {
                if self.toast.as_ref().is_some_and(|(t, _, _)| *t == id) {
                    self.toast = None;
                    self.toast_retry = None;
                    self.toast_action = None;
                }
                Task::none()
            }
            Message::ToastClose => {
                self.toast = None;
                self.toast_retry = None;
                self.toast_action = None;
                Task::none()
            }
            Message::RetryPlay => {
                self.toast = None;
                self.toast_retry = None;
                // A new listen: a song that broke off has its end behind it already.
                let fx = self.queue.replay();
                let load = self.run(fx);
                self.jam_join();
                load
            }
            Message::OfflineTick(now) => match self.offline {
                Some(o) if !o.checking && now >= o.next => self.check_health_now(),
                _ => Task::none(),
            },
            Message::RetryNow => self.check_health_now(),
            // Signed in meanwhile: this is the answer of the address used before.
            Message::HealthChecked(_) if self.offline.is_none() => Task::none(),
            Message::HealthChecked(r) => match r {
                Ok(_) => {
                    self.offline = None;
                    self.covers.retry();
                    self.feed_out = false; // what was asked before may never be answered
                    let t = self.toast("Connected to the server again".into());
                    let feed = if matches!(self.feed, Load::Failed(_)) { self.load_feed(false) } else { Task::none() };
                    let page = self.enter(self.route.clone());
                    let book = self.book_back();
                    // The playlists may have failed to load while the server was away (or changed meanwhile).
                    let lists = if self.playlists_forbidden() { Task::none() } else { self.load_my_playlists() };
                    // Everything asked for once at the start, in case the server was away then.
                    Task::batch([t, feed, page, book, lists, self.pump_covers(), self.load_whoami(), self.load_sidebar(), self.social_load()])
                }
                Err(_) => {
                    self.offline = Some(Offline { next: Instant::now() + Duration::from_secs(th::OFFLINE_RETRY_S), checking: false });
                    Task::none()
                }
            },
            Message::StillThere(session, up) => {
                if !up && session == self.session_gen {
                    self.go_offline();
                }
                Task::none()
            }
            Message::OpenMenu(m) => {
                self.menu = m;
                self.undo_confirm = None;
                // A playlist picker asks which playlists already hold its song, to tick them.
                let song = match m {
                    Some(Menu::AddTo(i)) => self.list_rows().get(i).cloned(),
                    Some(Menu::ShelfAddTo(si, ii)) => self.feed.ready().and_then(|f| f.shelves.get(si)?.items.get(ii).cloned()),
                    Some(Menu::NowAddTo(_)) => self.queue.current().cloned(),
                    _ => None,
                };
                // The list too: one may have been made or renamed on another device.
                let lists = if song.is_some() { self.load_my_playlists() } else { Task::none() };
                Task::batch([lists, self.playlists_with(song)])
            }
            Message::PickerHas(vid, r) => {
                // No ticks when the server can't say: the picker still adds.
                self.picker_has = r.ok().map(|ids| (vid, ids.into_iter().collect()));
                Task::none()
            }
            Message::AlreadyIn(name) => {
                self.menu = None;
                self.card_menu = None;
                self.toast(format!("Already in {name}"))
            }
            Message::RowAction(i, RowAct::AddTo) => self.update(Message::OpenMenu(Some(Menu::AddTo(i)))),
            // The row's index is only good now (the list the user clicked): send the item's own id.
            Message::RowAction(i, RowAct::Remove) => {
                match self.open_playlist().and_then(|p| p.items.get(i)).map(|it| it.id) {
                    Some(item) => self.update(Message::RemoveFromPlaylist(item)),
                    None => {
                        self.menu = None;
                        Task::none()
                    }
                }
            }
            Message::RowAction(_, RowAct::Undo(job)) if self.undo_confirm != Some(job) => {
                self.undo_confirm = Some(job); // the menu stays open and asks
                Task::none()
            }
            Message::RowAction(i, a) => {
                self.menu = None;
                let Some(t) = self.list_rows().get(i).cloned() else { return Task::none() };
                self.row_act(t, a)
            }
            Message::ShelfAction(si, ii, RowAct::AddTo) => self.update(Message::OpenMenu(Some(Menu::ShelfAddTo(si, ii)))),
            Message::ShelfAction(si, ii, a) => {
                self.menu = None;
                let Some(t) = self.feed.ready().and_then(|f| f.shelves.get(si)?.items.get(ii).cloned()) else { return Task::none() };
                self.row_act(t, a)
            }
            Message::UndoJob(id) => {
                let c = self.client.clone();
                Task::perform(async move { c.undo_job(id).await.map(|v| v["removed"].as_u64().unwrap_or(0)).map_err(err) }, Message::Undone)
            }
            Message::Undone(r) => match r {
                Ok(n) => {
                    let t = self.toast(format!("Removed {n} file{}", if n == 1 { "" } else { "s" }));
                    let reload = if matches!(self.route, Route::Library | Route::Admin) { self.enter(self.route.clone()) } else { Task::none() };
                    Task::batch([t, reload, self.load_jobs()])
                }
                Err(e) if e.contains("409") => self.toast("That download is still running. Undo it when it ends.".into()),
                Err(e) => self.toast(format!("Undo failed: {e}")),
            },
            Message::MyPlaylistsLoaded(seq, r) => {
                if !PlSync::answered(&mut self.pl_sync.list, seq) {
                    return Task::none();
                }
                match r {
                    Ok(mut l) => {
                        self.pl_sync.ok();
                        // A playlist waiting on Undo stays hidden though the server still has it.
                        if let Some((gone, _)) = &self.pl_undo {
                            l.retain(|r| r.id != gone.id);
                        }
                        self.my_playlists = Load::Ready(l);
                        self.layout_shelves();
                        self.want_side_covers()
                    }
                    // An agent token's 403 hides the section; any other failure keeps a list already shown.
                    Err(e) => self.playlist_fetch_failed(e, |a, e| {
                        if e.contains("403") || !matches!(a.my_playlists, Load::Ready(_)) {
                            a.my_playlists = Load::Failed(e);
                        }
                    }),
                }
            }
            Message::MyPlaylistLoaded(id, seq, r) => {
                if !PlSync::answered(&mut self.pl_sync.page, seq) || self.route != Route::MyPlaylist(id.clone()) {
                    return Task::none();
                }
                match r {
                    Ok(p) => {
                        self.pl_sync.ok();
                        // The sidebar row follows the page (count and state) between list reloads.
                        if let Load::Ready(rows) = &mut self.my_playlists
                            && let Some(row) = rows.iter_mut().find(|r| r.id == p.id)
                        {
                            row.count = p.items.len() as u32;
                            row.state = p.state.clone();
                            row.name = p.name.clone();
                        }
                        self.my_rows = p.items.iter().map(|i| i.track.clone()).collect();
                        let hero = p.items.first().and_then(|i| i.track.cover.clone());
                        let shown: Vec<Track> = self.my_rows.iter().take(40).cloned().collect();
                        // Its row may be out of sight in Your Library.
                        let four: Vec<Key> = self.playlist_covers(&p.id).iter().take(4).map(|c| (c.clone(), PX_SHELF)).collect();
                        self.covers.want(four, true);
                        self.my_playlist = Load::Ready(p);
                        let mut tasks = vec![self.want_cover(hero, PX_LARGE), self.want_covers(shown.iter(), PX_SMALL, true)];
                        if std::mem::take(&mut self.pl_focus) {
                            tasks.push(operation::focus(playlist_name_id()));
                            tasks.push(operation::select_all(playlist_name_id()));
                        }
                        Task::batch(tasks)
                    }
                    // Deleted somewhere else: leave its page (polling stops with it).
                    Err(e) if e == "not found" => {
                        let toast = self.toast("That playlist no longer exists".into());
                        let page = self.leave_playlist(&id);
                        Task::batch([toast, page, self.load_my_playlists()])
                    }
                    // A failed reload keeps the page already shown.
                    Err(e) => self.playlist_fetch_failed(e, move |a, e| {
                        if a.my_playlist.ready().is_none_or(|p| p.id != id) {
                            a.my_playlist = Load::Failed(e);
                        }
                    }),
                }
            }
            Message::PlaylistPoll(now) => {
                // Not while the server is away, a change is on its way, or after failures (back-off).
                let s = &self.pl_sync;
                if self.offline.is_some() || s.edits > 0 || s.wait_until.is_some_and(|t| now < t) {
                    return Task::none();
                }
                // A fetch still out is not started again: polls never stack up behind a slow server.
                let importing = self.open_playlist().filter(|p| p.state == "importing").map(|p| p.id.clone());
                let page = match importing {
                    Some(id) if !PlSync::busy(self.pl_sync.page) => self.load_my_playlist(id),
                    _ => Task::none(),
                };
                let list = if PlSync::busy(self.pl_sync.list) { Task::none() } else { self.load_my_playlists() };
                Task::batch([page, list])
            }
            Message::NewPlaylist(track) => {
                self.menu = None;
                self.card_menu = None;
                let session = self.session_gen;
                let c = self.client.clone();
                let t2 = track.clone();
                Task::perform(async move { c.create_playlist(NEW_PLAYLIST).await.map_err(err) }, move |r| {
                    Message::PlaylistCreated(session, t2.clone(), r)
                })
            }
            Message::PlaylistCreated(session, _, _) if session != self.session_gen => Task::none(),
            Message::PlaylistCreated(session, track, r) => match r {
                Ok(p) => match track {
                    // The song goes in first, so the page opens with it.
                    Some(t) => {
                        let c = self.client.clone();
                        let id = p.id.clone();
                        Task::perform(async move { c.add_to_playlist(&p.id, &t).await.map(|_| ()).map_err(err) }, move |r| {
                            Message::OpenNewPlaylist(session, id.clone(), r.err())
                        })
                    }
                    None => self.update(Message::OpenNewPlaylist(session, p.id, None)),
                },
                Err(e) => self.toast(format!("Couldn't make a playlist: {e}")),
            },
            Message::OpenNewPlaylist(session, _, _) if session != self.session_gen => Task::none(),
            Message::OpenNewPlaylist(_, id, add_failed) => {
                let t = self.go(Route::MyPlaylist(id));
                self.pl_edit = Some(NEW_PLAYLIST.to_owned());
                self.pl_focus = true;
                let toast = match add_failed {
                    Some(e) => self.toast(format!("Made the playlist, but the song wasn't added: {e}")),
                    None => Task::none(),
                };
                Task::batch([t, toast, self.load_my_playlists()])
            }
            Message::RenameStart => {
                let Some(name) = self.open_playlist().map(|p| p.name.clone()) else { return Task::none() };
                self.pl_edit = Some(name);
                self.pl_confirm = false;
                self.pl_hold = None;
                Task::batch([operation::focus(playlist_name_id()), operation::select_all(playlist_name_id())])
            }
            Message::RenameInput(v) => {
                if self.pl_edit.is_some() {
                    self.pl_edit = Some(v);
                }
                Task::none()
            }
            Message::RenameSubmit => {
                let Some(name) = self.pl_edit.take().map(|n| n.trim().to_owned()) else { return Task::none() };
                let Some(p) = self.open_playlist() else { return Task::none() };
                if name.is_empty() || name == p.name {
                    return Task::none();
                }
                let id = p.id.clone();
                if let Load::Ready(p) = &mut self.my_playlist {
                    p.name = name.clone();
                }
                if let Load::Ready(rows) = &mut self.my_playlists
                    && let Some(r) = rows.iter_mut().find(|r| r.id == id)
                {
                    r.name = name.clone();
                }
                self.begin_edit();
                let c = self.client.clone();
                Task::perform(async move { c.rename_playlist(&id, &name).await.map(|_| ()).map_err(err) }, Message::Renamed)
            }
            Message::Renamed(r) => {
                self.end_edit();
                let sync = self.resync_playlists();
                match r {
                    Ok(()) => sync,
                    Err(e) => Task::batch([self.toast(format!("Not renamed: {e}")), sync]),
                }
            }
            Message::DeletePlaylist => {
                if self.open_playlist().is_none() {
                    return Task::none();
                }
                if !self.pl_confirm {
                    self.pl_confirm = true;
                    return Task::none();
                }
                self.delete_now()
            }
            Message::DeleteCancel => {
                self.pl_confirm = false;
                self.pl_hold = None;
                Task::none()
            }
            Message::DeleteHold(true) => {
                self.pl_hold_seq += 1;
                self.pl_hold = Some(Instant::now());
                let seq = self.pl_hold_seq;
                Task::perform(sleep(motion::HOLD_DELETE), move |_| Message::DeleteHoldDone(seq))
            }
            Message::DeleteHold(false) => {
                self.pl_hold_seq += 1;
                self.pl_hold = None;
                Task::none()
            }
            Message::DeleteHoldDone(seq) => {
                if seq != self.pl_hold_seq || self.pl_hold.is_none() || !self.pl_confirm {
                    return Task::none();
                }
                self.delete_now()
            }
            Message::DeleteUndo => {
                let Some((row, at)) = self.pl_undo.take() else { return Task::none() };
                let id = row.id.clone();
                if let Load::Ready(l) = &mut self.my_playlists {
                    l.insert(at.min(l.len()), row);
                }
                self.toast = None;
                self.toast_action = None;
                self.update(Message::Go(Route::MyPlaylist(id)))
            }
            Message::DeleteCommit(id) => {
                if self.pl_undo.as_ref().is_none_or(|(r, _)| r.id != id) {
                    return Task::none();
                }
                let (row, _) = self.pl_undo.take().expect("checked above");
                self.begin_edit();
                let c = self.client.clone();
                let name = row.name;
                Task::perform(async move { c.delete_playlist(&id).await.map(|_| ()).map_err(err) }, move |r| {
                    Message::PlaylistDeleted(row.id.clone(), name.clone(), r)
                })
            }
            Message::PlaylistDeleted(_, name, r) => {
                self.end_edit();
                match r {
                    // "Deleted <name>" already showed, with Undo.
                    Ok(()) => self.resync_playlists(),
                    Err(e) => Task::batch([self.toast(format!("Not deleted {name}: {e}")), self.resync_playlists()]),
                }
            }
            Message::ToggleMissed => {
                self.pl_missed = !self.pl_missed;
                Task::none()
            }
            Message::ImportLink(link, into) => {
                // One import per link, and per failed playlist being retried, until the server answers.
                if self.pl_busy.contains(&link) || into.as_ref().is_some_and(|id| self.pl_busy.contains(id)) {
                    return Task::none();
                }
                self.pl_busy.insert(link.clone());
                self.pl_busy.extend(into.clone());
                let session = self.session_gen;
                let c = self.client.clone();
                let t = self.toast("Reading the link…".into());
                let (l2, i2) = (link.clone(), into.clone());
                Task::batch([
                    t,
                    Task::perform(async move { c.import_playlist(&l2, i2.as_deref()).await.map_err(err) }, move |r| {
                        Message::Imported(session, link.clone(), into.clone(), r)
                    }),
                ])
            }
            Message::Imported(session, _, _, _) if session != self.session_gen => Task::none(),
            Message::Imported(_, link, into, r) => {
                self.pl_busy.remove(&link);
                if let Some(pid) = into {
                    self.pl_busy.remove(&pid);
                }
                match r {
                    // Retry gets the same playlist back. An older server makes a new one; the stopped one then stays
                    // too, because only the person knows what they added to it.
                    Ok(s) => {
                        let id = s.id.clone();
                        if let Load::Ready(p) = &mut self.my_playlist
                            && p.id == id
                        {
                            p.state = s.state.clone();
                        }
                        let toast = self.toast(format!("Importing {}", s.name));
                        self.imports.insert(id.clone(), s);
                        Task::batch([toast, self.load_my_playlists(), self.go(Route::MyPlaylist(id))])
                    }
                    Err(e) => self.toast(format!("Can't import that link: {e}")),
                }
            }
            Message::ImportPrompt => Task::batch([self.open_palette(), Task::done(Message::PastePrompt)]),
            Message::AddToPlaylist(pid, t) => {
                self.menu = None;
                self.card_menu = None;
                let own = self.my_playlists.ready().and_then(|l| l.iter().find(|r| r.id == pid)).map(|r| r.name.clone());
                let shared = || self.social.with_me.iter().find(|x| x.id.as_ref() == Some(&pid)).map(|x| x.name.clone());
                let name = own.or_else(shared).unwrap_or_else(|| "playlist".to_owned());
                self.begin_edit();
                let c = self.client.clone();
                let p2 = pid.clone();
                Task::perform(async move { c.add_to_playlist(&p2, &t).await.map(|_| ()).map_err(err) }, move |r| {
                    Message::AddedToPlaylist(pid.clone(), name.clone(), r)
                })
            }
            Message::AddedToPlaylist(_, name, r) => {
                self.end_edit();
                let sync = self.resync_playlists();
                match r {
                    Ok(()) => Task::batch([self.toast(format!("Added to {name}")), sync]),
                    Err(e) => Task::batch([self.toast(format!("Not added to {name}: {e}")), sync]),
                }
            }
            Message::RemoveFromPlaylist(item) => {
                self.menu = None;
                self.hover = None;
                let Load::Ready(p) = &mut self.my_playlist else { return Task::none() };
                let Some(i) = p.items.iter().position(|it| it.id == item) else { return Task::none() };
                let gone = p.items.remove(i);
                let (pid, name) = (p.id.clone(), p.name.clone());
                self.my_rows = p.items.iter().map(|it| it.track.clone()).collect();
                if let Load::Ready(rows) = &mut self.my_playlists
                    && let Some(r) = rows.iter_mut().find(|r| r.id == pid)
                {
                    r.count = r.count.saturating_sub(1);
                }
                self.begin_edit();
                let c = self.client.clone();
                let toast = self.toast(format!("Removed from {name}: {}", gone.track.title));
                Task::batch([
                    toast,
                    Task::perform(async move { c.remove_from_playlist(&pid, gone.id).await.map(|_| ()).map_err(err) }, Message::RemovedFromPlaylist),
                ])
            }
            Message::RemovedFromPlaylist(r) => {
                self.end_edit();
                let sync = self.resync_playlists();
                match r {
                    Ok(()) => sync,
                    Err(e) => Task::batch([self.toast(format!("Not removed: {e}")), sync]),
                }
            }
            Message::Shuffle => {
                let Some(name) = self.open_playlist().map(|p| p.name.clone()) else { return Task::none() };
                if self.my_rows.is_empty() {
                    return Task::none();
                }
                let rows = shuffled(&self.my_rows, clock_seed());
                self.playing_from = Some(name);
                self.start_list(&rows, 0)
            }
            Message::Ignore => Task::none(),
            // ---- Aurral client core message handlers ---------------------------------------
            Message::ToggleSmartRepeat => {
                if self.smart_repeat {
                    self.disable_smart_repeat();
                    return Task::none();
                }
                if self.social.jam.is_some() {
                    return self.toast("Smart Repeat isn't available during a jam.".into());
                }
                if self.books.player.on() {
                    return self.toast("Smart Repeat is for songs.".into());
                }
                let Some(vid) = self.queue.current().and_then(|t| t.video_id.clone()) else {
                    return self.toast("Play a song first to enable Smart Repeat.".into());
                };
                self.smart_repeat = true;
                if self.smart_repeat_track.as_deref() == Some(vid.as_str())
                    && let Some(plan) = self.smart_repeat_plan.clone()
                {
                    if plan.available && !plan.jumps.is_empty() {
                        let mut sched = SmartRepeatScheduler::new(plan);
                        sched.notify_seek(self.position);
                        self.smart_repeat_scheduler = Some(sched);
                        return Task::none();
                    }
                    self.smart_repeat = false;
                    return self.toast("Smart Repeat isn't available for this song.".into());
                }
                self.smart_repeat_loading = true;
                let session = self.session_gen;
                let c = self.client.clone();
                let id = vid.clone();
                Task::perform(async move { c.smart_repeat(&vid).await.map_err(err) }, move |r| {
                    Message::SmartRepeatLoaded(session, id.clone(), r)
                })
            }
            Message::SmartRepeatLoaded(session, _, _) if session != self.session_gen => Task::none(),
            Message::SmartRepeatLoaded(_, vid, res) => {
                if self.queue.current().and_then(|t| t.video_id.as_deref()) != Some(vid.as_str()) {
                    return Task::none();
                }
                self.smart_repeat_loading = false;
                self.smart_repeat_track = Some(vid);
                match res {
                    Ok(plan) if plan.available && !plan.jumps.is_empty() => {
                        self.smart_repeat_plan = Some(plan.clone());
                        if self.smart_repeat {
                            let mut sched = SmartRepeatScheduler::new(plan);
                            sched.notify_seek(self.position);
                            self.smart_repeat_scheduler = Some(sched);
                        }
                        Task::none()
                    }
                    Ok(_) => {
                        self.smart_repeat_plan = None;
                        self.smart_repeat_scheduler = None;
                        if self.smart_repeat {
                            self.smart_repeat = false;
                            return self.toast("Smart Repeat isn't available for this song.".into());
                        }
                        Task::none()
                    }
                    Err(e) => {
                        self.smart_repeat_plan = None;
                        self.smart_repeat_scheduler = None;
                        if self.smart_repeat {
                            self.smart_repeat = false;
                            return self.toast(
                                needs_update(&e, "use Smart Repeat")
                                    .unwrap_or_else(|| format!("Smart Repeat unavailable: {e}")),
                            );
                        }
                        Task::none()
                    }
                }
            }
            Message::SelectTrack { index, toggle, range } => {
                let len = self.list_rows().len();
                if index >= len {
                    return Task::none();
                }
                if range && let Some(anchor) = self.selection_anchor {
                    let lo = anchor.min(index).min(len.saturating_sub(1));
                    let hi = anchor.max(index).min(len.saturating_sub(1));
                    if !toggle {
                        self.selected_tracks.clear();
                    }
                    for i in lo..=hi {
                        self.selected_tracks.insert(i);
                    }
                } else if toggle {
                    if !self.selected_tracks.remove(&index) {
                        self.selected_tracks.insert(index);
                    }
                    self.selection_anchor = Some(index);
                } else {
                    self.selected_tracks.clear();
                    self.selected_tracks.insert(index);
                    self.selection_anchor = Some(index);
                }
                Task::none()
            }
            Message::ClearSelection => {
                self.selected_tracks.clear();
                self.selection_anchor = None;
                Task::none()
            }
            Message::SelectionPlayNext => {
                let rows = self.list_rows();
                let tracks: Vec<Track> = self
                    .selected_tracks
                    .iter()
                    .filter_map(|&i| rows.get(i).cloned())
                    .filter(|t| t.video_id.is_some())
                    .collect();
                self.selected_tracks.clear();
                self.selection_anchor = None;
                if tracks.is_empty() {
                    return Task::none();
                }
                self.update(Message::PlayNextAll(tracks))
            }
            Message::SelectionAddToQueue => {
                let rows = self.list_rows();
                let tracks: Vec<Track> = self
                    .selected_tracks
                    .iter()
                    .filter_map(|&i| rows.get(i).cloned())
                    .filter(|t| t.video_id.is_some())
                    .collect();
                self.selected_tracks.clear();
                self.selection_anchor = None;
                if tracks.is_empty() {
                    return Task::none();
                }
                if let Some(sent) = self.jam_add(&tracks, false) {
                    return sent;
                }
                if self.queue.current().is_none() {
                    return self.update(Message::PlayList(tracks, 0));
                }
                let mut fx = Vec::new();
                for t in &tracks {
                    fx.extend(self.queue.enqueue(t, false, self.position));
                }
                fx.retain(|e| !matches!(e, Effect::Toast(_)));
                let n = tracks.len();
                let covers = self.want_covers(tracks.iter(), PX_SMALL, false);
                let toast = self.toast(format!("Added {n} song{} to queue", if n == 1 { "" } else { "s" }));
                Task::batch([self.run(fx), covers, toast])
            }
            Message::SelectionAddToPlaylist(pid) => {
                let rows = self.list_rows();
                let tracks: Vec<Track> = self
                    .selected_tracks
                    .iter()
                    .filter_map(|&i| rows.get(i).cloned())
                    .filter(|t| t.video_id.is_some())
                    .collect();
                self.selected_tracks.clear();
                self.selection_anchor = None;
                if tracks.is_empty() {
                    return Task::none();
                }
                let session = self.session_gen;
                let c = self.client.clone();
                let reload_pid = pid.clone();
                Task::perform(
                    async move {
                        let mut added = 0usize;
                        for t in &tracks {
                            c.add_to_playlist(&pid, t).await.map_err(err)?;
                            added += 1;
                        }
                        Ok(format!("Added {added} song{} to playlist", if added == 1 { "" } else { "s" }))
                    },
                    move |r| Message::SelectionBatchDone(session, Some(reload_pid.clone()), r),
                )
            }
            Message::SelectionRemoveFromPlaylist => {
                let Route::MyPlaylist(pid) = self.route.clone() else {
                    return Task::none();
                };
                let Some(pl) = self.my_playlist.ready() else {
                    return Task::none();
                };
                let item_ids: Vec<i64> = self
                    .selected_tracks
                    .iter()
                    .filter_map(|&i| pl.items.get(i).map(|item| item.id))
                    .collect();
                self.selected_tracks.clear();
                self.selection_anchor = None;
                if item_ids.is_empty() {
                    return Task::none();
                }
                let session = self.session_gen;
                let c = self.client.clone();
                let reload_pid = pid.clone();
                Task::perform(
                    async move {
                        let mut removed = 0usize;
                        for id in item_ids {
                            c.remove_from_playlist(&pid, id).await.map_err(err)?;
                            removed += 1;
                        }
                        Ok(format!("Removed {removed} song{} from playlist", if removed == 1 { "" } else { "s" }))
                    },
                    move |r| Message::SelectionBatchDone(session, Some(reload_pid.clone()), r),
                )
            }
            Message::SelectionBatchDone(session, _, _) if session != self.session_gen => Task::none(),
            Message::SelectionBatchDone(_, reload_pid, Ok(msg)) => {
                let reload = match reload_pid {
                    Some(pid) if self.route == Route::MyPlaylist(pid.clone()) => {
                        Task::batch([self.load_my_playlist(pid), self.load_my_playlists()])
                    }
                    Some(_) => self.load_my_playlists(),
                    None => Task::none(),
                };
                Task::batch([reload, self.toast(msg)])
            }
            Message::SelectionBatchDone(_, _, Err(e)) => self.failed_or_signed_out(e, |a, e| a.toast(e)),
            Message::ToggleMiniPlayer => {
                self.mini_player = !self.mini_player;
                self.store.save_mini_player(self.mini_player);
                Task::none()
            }
            Message::SetMiniPlayer(on) => {
                self.mini_player = on;
                self.store.save_mini_player(on);
                Task::none()
            }
            Message::LoadTasteControls => self.load_taste_controls(),
            Message::TasteExclusionsLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::TasteExclusionsLoaded(_, r) => {
                match r {
                    Ok(list) => self.taste_exclusions = Load::Ready(list),
                    Err(e) if matches!(self.taste_exclusions, Load::Ready(_)) => {
                        let _ = e;
                    }
                    Err(e) => self.taste_exclusions = Load::Failed(e),
                }
                Task::none()
            }
            Message::TasteBlocklistLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::TasteBlocklistLoaded(_, r) => {
                match r {
                    Ok(list) => self.taste_blocklist = Load::Ready(list),
                    Err(e) if matches!(self.taste_blocklist, Load::Ready(_)) => {
                        let _ = e;
                    }
                    Err(e) => self.taste_blocklist = Load::Failed(e),
                }
                Task::none()
            }
            Message::ToggleTrackTasteExclusion(target_id) => {
                self.toggle_taste_exclusion("track", target_id)
            }
            Message::TogglePlaylistTasteExclusion(target_id) => {
                self.toggle_taste_exclusion("playlist", target_id)
            }
            Message::TasteExclusionChanged(session, ..) if session != self.session_gen => Task::none(),
            Message::TasteExclusionChanged(_, kind, target_id, now_excluded, Err(e)) => {
                // Roll back optimistic state on failure.
                if let Load::Ready(list) = &mut self.taste_exclusions {
                    if now_excluded {
                        list.retain(|item| !(item.kind == kind && item.target_id == target_id));
                    } else if !list.iter().any(|item| item.kind == kind && item.target_id == target_id) {
                        list.push(TasteExclusion { id: None, kind, target_id, created: None });
                    }
                }
                self.failed_or_signed_out(e, |a, e| {
                    a.toast(needs_update(&e, "exclude items from taste").unwrap_or_else(|| format!("Not saved: {e}")))
                })
            }
            Message::TasteExclusionChanged(_, _, _, _, Ok(())) => Task::none(),
            Message::BlockArtist { key, label } => self.set_taste_block("artist", key, label, true),
            Message::UnblockArtist(key) => {
                let label = self
                    .taste_blocklist
                    .ready()
                    .and_then(|l| l.iter().find(|b| b.kind == "artist" && b.key == key).map(|b| b.label.clone()))
                    .unwrap_or_else(|| key.clone());
                self.set_taste_block("artist", key, label, false)
            }
            Message::BlockGenre { key, label } => self.set_taste_block("genre", key, label, true),
            Message::UnblockGenre(key) => {
                let label = self
                    .taste_blocklist
                    .ready()
                    .and_then(|l| l.iter().find(|b| b.kind == "genre" && b.key == key).map(|b| b.label.clone()))
                    .unwrap_or_else(|| key.clone());
                self.set_taste_block("genre", key, label, false)
            }
            Message::TasteBlocklistChanged(session, ..) if session != self.session_gen => Task::none(),
            Message::TasteBlocklistChanged(_, kind, key, label, now_blocked, Err(e)) => {
                if let Load::Ready(list) = &mut self.taste_blocklist {
                    if now_blocked {
                        list.retain(|item| !(item.kind == kind && item.key == key));
                    } else if !list.iter().any(|item| item.kind == kind && item.key == key) {
                        list.push(TasteBlockItem { id: None, kind, key, label, created: None });
                    }
                }
                self.failed_or_signed_out(e, |a, e| {
                    a.toast(needs_update(&e, "manage your taste blocklist").unwrap_or_else(|| format!("Not saved: {e}")))
                })
            }
            Message::TasteBlocklistChanged(_, _, _, _, _, Ok(())) => Task::none(),
            Message::OpenFlows => self.enter_flows(),
            Message::OpenFlow(id) => self.enter_flow_detail(id),
            Message::CloseFlows => {
                self.flow_route = None;
                Task::none()
            }
            Message::LoadFlows => self.load_flows(),
            Message::FlowsLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::FlowsLoaded(_, Ok(resp)) => {
                self.flow_templates = resp.templates;
                let covers: Vec<Track> = resp
                    .flows
                    .iter()
                    .flat_map(|f| f.covers.iter().take(4))
                    .map(|c| Track { cover: Some(c.clone()), ..Default::default() })
                    .collect();
                self.flows = Load::Ready(resp.flows);
                self.want_covers(covers.iter(), PX_SHELF, false)
            }
            Message::FlowsLoaded(_, Err(e)) => self.failed_or_signed_out(e, |a, e| {
                if !matches!(a.flows, Load::Ready(_)) {
                    a.flows = Load::Failed(e);
                }
            }),
            Message::FlowLoaded(session, _, _) if session != self.session_gen => Task::none(),
            Message::FlowLoaded(_, id, Ok(detail)) => {
                if matches!(&self.flow_route, Some(FlowRoute::Detail(cur)) if cur != &id) {
                    return Task::none();
                }
                let tracks: Vec<Track> = detail.tracks.iter().map(|t| t.track.clone()).collect();
                self.active_flow = Load::Ready(detail);
                self.want_covers(tracks.iter().take(40), PX_SMALL, true)
            }
            Message::FlowLoaded(_, _, Err(e)) => self.failed_or_signed_out(e, |a, e| {
                a.active_flow = Load::Failed(e);
            }),
            Message::CreateFlowFromTemplate(template_id) => {
                let session = self.session_gen;
                let c = self.client.clone();
                Task::perform(
                    async move { c.create_flow_from_template(&template_id).await.map_err(err) },
                    move |r| Message::FlowSaved(session, r),
                )
            }
            Message::SaveFlow(recipe) => {
                let session = self.session_gen;
                let c = self.client.clone();
                Task::perform(
                    async move {
                        match recipe.id.as_deref().filter(|id| !id.is_empty()) {
                            Some(id) => c.update_flow(id, &recipe).await.map_err(err),
                            None => c.create_flow(&recipe).await.map_err(err),
                        }
                    },
                    move |r| Message::FlowSaved(session, r),
                )
            }
            Message::FlowSaved(session, _) if session != self.session_gen => Task::none(),
            Message::FlowSaved(_, Ok(detail)) => {
                let id = detail.id.clone();
                let name = detail.name.clone();
                let tracks: Vec<Track> = detail.tracks.iter().map(|t| t.track.clone()).collect();
                self.flow_route = Some(FlowRoute::Detail(id));
                self.active_flow = Load::Ready(detail);
                let covers = self.want_covers(tracks.iter().take(40), PX_SMALL, true);
                Task::batch([self.load_flows(), covers, self.toast(format!("Saved flow {name}"))])
            }
            Message::FlowSaved(_, Err(e)) => self.failed_or_signed_out(e, |a, e| {
                a.toast(needs_update(&e, "use Flows").unwrap_or_else(|| format!("Flow not saved: {e}")))
            }),
            Message::RefreshFlow(id) => {
                let session = self.session_gen;
                let c = self.client.clone();
                let of = id.clone();
                Task::perform(async move { c.refresh_flow(&id).await.map_err(err) }, move |r| {
                    Message::FlowLoaded(session, of.clone(), r)
                })
            }
            Message::SnapshotFlowToPlaylist(id) => {
                let session = self.session_gen;
                let c = self.client.clone();
                Task::perform(async move { c.save_flow(&id, None).await.map_err(err) }, move |r| {
                    Message::FlowSnapshotted(session, r)
                })
            }
            Message::FlowSnapshotted(session, _) if session != self.session_gen => Task::none(),
            Message::FlowSnapshotted(_, Ok(pl)) => {
                let reload = self.load_my_playlists();
                Task::batch([reload, self.toast(format!("Saved playlist {}", pl.name))])
            }
            Message::FlowSnapshotted(_, Err(e)) => self.failed_or_signed_out(e, |a, e| {
                a.toast(needs_update(&e, "save a flow as a playlist").unwrap_or_else(|| format!("Not saved: {e}")))
            }),
            Message::DeleteFlow(id) => {
                let session = self.session_gen;
                let c = self.client.clone();
                let of = id.clone();
                Task::perform(async move { c.delete_flow(&id).await.map(|_| ()).map_err(err) }, move |r| {
                    Message::FlowDeleted(session, of.clone(), r)
                })
            }
            Message::FlowDeleted(session, _, _) if session != self.session_gen => Task::none(),
            Message::FlowDeleted(_, id, Ok(())) => {
                if let Load::Ready(list) = &mut self.flows {
                    list.retain(|f| f.id != id);
                }
                if self.active_flow.ready().is_some_and(|f| f.id == id) {
                    self.active_flow = Load::Idle;
                }
                if matches!(&self.flow_route, Some(FlowRoute::Detail(cur)) if cur == &id) {
                    self.flow_route = Some(FlowRoute::List);
                }
                self.toast("Flow deleted".into())
            }
            Message::FlowDeleted(_, _, Err(e)) => self.failed_or_signed_out(e, |a, e| a.toast(format!("Not deleted: {e}"))),
            Message::OpenBridge => {
                self.bridge_open = true;
                if matches!(self.bridge_result, Load::Failed(_)) {
                    self.bridge_result = Load::Idle;
                }
                Task::none()
            }
            Message::CloseBridge => {
                self.bridge_open = false;
                Task::none()
            }
            Message::BridgeSearchSeeds(q) => {
                let q = q.trim().to_owned();
                if q.is_empty() {
                    self.bridge_seeds = Load::Idle;
                    return Task::none();
                }
                self.bridge_seeds = Load::Loading;
                let session = self.session_gen;
                let c = self.client.clone();
                Task::perform(async move { c.bridge_seeds(&q).await.map_err(err) }, move |r| {
                    Message::BridgeSeedsLoaded(session, r)
                })
            }
            Message::BridgeSeedsLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::BridgeSeedsLoaded(_, Ok(seeds)) => {
                let covers = self.want_covers(seeds.iter().take(20), PX_SMALL, true);
                self.bridge_seeds = Load::Ready(seeds);
                covers
            }
            Message::BridgeSeedsLoaded(_, Err(e)) => self.failed_or_signed_out(e, |a, e| {
                a.bridge_seeds = Load::Failed(e);
            }),
            Message::BridgeSetFrom(track) => {
                self.bridge_from = Some(track);
                self.bridge_avoid.clear();
                self.bridge_result = Load::Idle;
                Task::none()
            }
            Message::BridgeSetTo(track) => {
                self.bridge_to = Some(track);
                self.bridge_avoid.clear();
                self.bridge_result = Load::Idle;
                Task::none()
            }
            Message::BridgeSetLength(len) => {
                self.bridge_length = len.clamp(5, 20);
                Task::none()
            }
            Message::BridgeGenerate => {
                self.bridge_avoid.clear();
                self.request_bridge()
            }
            Message::BridgeTryAnother => {
                let from_id = self.bridge_from.as_ref().and_then(|t| t.video_id.as_deref());
                let to_id = self.bridge_to.as_ref().and_then(|t| t.video_id.as_deref());
                if let Some(res) = self.bridge_result.ready() {
                    for t in &res.tracks {
                        if let Some(id) = t.video_id.as_deref()
                            && Some(id) != from_id
                            && Some(id) != to_id
                            && !self.bridge_avoid.iter().any(|a| a == id)
                        {
                            self.bridge_avoid.push(id.to_owned());
                        }
                    }
                }
                self.request_bridge()
            }
            Message::BridgeLoaded(session, _) if session != self.session_gen => Task::none(),
            Message::BridgeLoaded(_, Ok(res)) => {
                let covers = self.want_covers(res.tracks.iter(), PX_SMALL, true);
                self.bridge_result = Load::Ready(res);
                covers
            }
            Message::BridgeLoaded(_, Err(e)) => self.failed_or_signed_out(e, |a, e| {
                a.bridge_result = Load::Failed(needs_update(&e, "use Bridge Two Songs").unwrap_or(e));
            }),
            Message::BridgePlay => {
                let Some(tracks) = self.bridge_result.ready().map(|r| r.tracks.clone()).filter(|t| !t.is_empty()) else {
                    return Task::none();
                };
                self.playing_from = Some("Song Bridge".to_owned());
                self.start_list(&tracks, 0)
            }
            Message::BridgeSavePlaylist(name) => {
                let Some(tracks) = self.bridge_result.ready().map(|r| r.tracks.clone()).filter(|t| !t.is_empty()) else {
                    return Task::none();
                };
                let name = if name.trim().is_empty() { "Song Bridge".to_owned() } else { name.trim().to_owned() };
                let session = self.session_gen;
                let c = self.client.clone();
                Task::perform(
                    async move {
                        let pl = c.create_playlist(&name).await.map_err(err)?;
                        for t in &tracks {
                            if t.video_id.is_some() {
                                c.add_to_playlist(&pl.id, t).await.map_err(err)?;
                            }
                        }
                        Ok(pl)
                    },
                    move |r| Message::BridgePlaylistSaved(session, r),
                )
            }
            Message::BridgePlaylistSaved(session, _) if session != self.session_gen => Task::none(),
            Message::BridgePlaylistSaved(_, Ok(pl)) => {
                let reload = self.load_my_playlists();
                Task::batch([reload, self.toast(format!("Saved playlist {}", pl.name))])
            }
            Message::BridgePlaylistSaved(_, Err(e)) => self.failed_or_signed_out(e, |a, e| {
                a.toast(format!("Playlist not saved: {e}"))
            }),
            Message::StartWithSong(track) => {
                let Some(vid) = track.video_id.clone() else {
                    return self.toast("This song can't be played right now.".into());
                };
                self.playing_from = Some(format!("Radio \u{b7} {}", track.title));
                let play = self.start_list(std::slice::from_ref(&track), 0);
                let seq = self.play_seq;
                let c = self.client.clone();
                let seed_id = vid.clone();
                let radio = Task::perform(async move { c.radio(&vid).await.map_err(err) }, move |r| {
                    Message::StartWithSongRadioLoaded(seq, seed_id.clone(), r)
                });
                Task::batch([play, radio])
            }
            Message::StartWithSongRadioLoaded(seq, _, _) if seq != self.play_seq => Task::none(),
            Message::StartWithSongRadioLoaded(_, seed_id, Ok(list)) => {
                let rest: Vec<Track> = list
                    .into_iter()
                    .filter(|t| t.video_id.as_deref().is_some_and(|v| v != seed_id))
                    .collect();
                if rest.is_empty() {
                    return Task::none();
                }
                if let Some(sent) = self.jam_add(&rest, false) {
                    return sent;
                }
                let mut fx = Vec::new();
                for t in &rest {
                    fx.extend(self.queue.enqueue(t, false, self.position));
                }
                fx.retain(|e| !matches!(e, Effect::Toast(_)));
                let covers = self.want_covers(rest.iter().take(20), PX_SMALL, false);
                Task::batch([self.run(fx), covers])
            }
            Message::StartWithSongRadioLoaded(_, _, Err(_)) => Task::none(),
        }
    }

    fn toggle_taste_exclusion(&mut self, kind: &'static str, target_id: String) -> Task<Message> {
        let already = match kind {
            "track" => self.is_track_taste_excluded(&target_id),
            _ => self.is_playlist_taste_excluded(&target_id),
        };
        let now_excluded = !already;
        match &mut self.taste_exclusions {
            Load::Ready(list) => {
                if now_excluded {
                    list.push(TasteExclusion {
                        id: None,
                        kind: kind.to_owned(),
                        target_id: target_id.clone(),
                        created: None,
                    });
                } else {
                    list.retain(|item| !(item.kind == kind && item.target_id == target_id));
                }
            }
            slot => {
                *slot = Load::Ready(if now_excluded {
                    vec![TasteExclusion {
                        id: None,
                        kind: kind.to_owned(),
                        target_id: target_id.clone(),
                        created: None,
                    }]
                } else {
                    Vec::new()
                });
            }
        }
        let undo_msg = if kind == "track" {
            Message::ToggleTrackTasteExclusion(target_id.clone())
        } else {
            Message::TogglePlaylistTasteExclusion(target_id.clone())
        };
        let label = if now_excluded {
            if kind == "track" { "Song excluded from taste profile" } else { "Playlist excluded from taste profile" }
        } else if kind == "track" {
            "Song included in taste profile"
        } else {
            "Playlist included in taste profile"
        };
        let toast = self.toast_for(label.to_owned(), motion::UNDO_STAY);
        self.toast_action = Some(("Undo", undo_msg));
        let session = self.session_gen;
        let c = self.client.clone();
        let tid = target_id.clone();
        let req = Task::perform(
            async move {
                if now_excluded {
                    c.add_taste_exclusion(kind, &tid).await.map(|_| ()).map_err(err)
                } else {
                    c.remove_taste_exclusion(kind, &tid).await.map(|_| ()).map_err(err)
                }
            },
            move |r| Message::TasteExclusionChanged(session, kind.to_owned(), target_id.clone(), now_excluded, r),
        );
        Task::batch([toast, req])
    }

    fn set_taste_block(&mut self, kind: &'static str, key: String, label: String, block: bool) -> Task<Message> {
        match &mut self.taste_blocklist {
            Load::Ready(list) => {
                if block {
                    if !list.iter().any(|item| item.kind == kind && item.key == key) {
                        list.push(TasteBlockItem {
                            id: None,
                            kind: kind.to_owned(),
                            key: key.clone(),
                            label: label.clone(),
                            created: None,
                        });
                    }
                } else {
                    list.retain(|item| !(item.kind == kind && item.key == key));
                }
            }
            slot => {
                *slot = Load::Ready(if block {
                    vec![TasteBlockItem {
                        id: None,
                        kind: kind.to_owned(),
                        key: key.clone(),
                        label: label.clone(),
                        created: None,
                    }]
                } else {
                    Vec::new()
                });
            }
        }
        let undo_msg = match (kind, block) {
            ("artist", true) => Message::UnblockArtist(key.clone()),
            ("artist", false) => Message::BlockArtist { key: key.clone(), label: label.clone() },
            (_, true) => Message::UnblockGenre(key.clone()),
            (_, false) => Message::BlockGenre { key: key.clone(), label: label.clone() },
        };
        let text = match (kind, block) {
            ("artist", true) => format!("Blocked artist {label}"),
            ("artist", false) => format!("Unblocked artist {label}"),
            (_, true) => format!("Blocked genre {label}"),
            (_, false) => format!("Unblocked genre {label}"),
        };
        let toast = self.toast_for(text, motion::UNDO_STAY);
        self.toast_action = Some(("Undo", undo_msg));
        let session = self.session_gen;
        let c = self.client.clone();
        let k2 = key.clone();
        let l2 = label.clone();
        let req = Task::perform(
            async move {
                if block {
                    c.add_taste_block(kind, &k2, &l2).await.map(|_| ()).map_err(err)
                } else {
                    c.remove_taste_block(kind, &k2).await.map(|_| ()).map_err(err)
                }
            },
            move |r| Message::TasteBlocklistChanged(session, kind.to_owned(), key.clone(), label.clone(), block, r),
        );
        Task::batch([toast, req])
    }

    fn request_bridge(&mut self) -> Task<Message> {
        let Some(from_id) = self.bridge_from.as_ref().and_then(|t| t.video_id.clone()) else {
            return self.toast("Pick a starting song first.".into());
        };
        let Some(to_id) = self.bridge_to.as_ref().and_then(|t| t.video_id.clone()) else {
            return self.toast("Pick a destination song first.".into());
        };
        self.bridge_result = Load::Loading;
        let session = self.session_gen;
        let length = self.bridge_length.clamp(5, 20);
        let avoid = self.bridge_avoid.clone();
        let c = self.client.clone();
        Task::perform(
            async move { c.bridge(&from_id, &to_id, length, &avoid).await.map_err(err) },
            move |r| Message::BridgeLoaded(session, r),
        )
    }

    /// A page that no longer exists leaves Back and Forward.
    fn forget_route(&mut self, r: &Route) {
        self.history.retain(|h| h != r);
        self.forward.retain(|h| h != r);
    }

    /// The open playlist `id` was deleted: show the page before it (Discover if none).
    /// Delete the open playlist the way Undo can take back: hide it now, say "Deleted" with Undo, and ask the
    /// server only once `motion::UNDO_STAY` has passed. A delete still waiting is sent first.
    fn delete_now(&mut self) -> Task<Message> {
        self.pl_confirm = false;
        self.pl_hold = None;
        let Some((id, name)) = self.open_playlist().map(|p| (p.id.clone(), p.name.clone())) else { return Task::none() };
        let earlier = match self.pl_undo.as_ref() {
            Some((r, _)) => self.update(Message::DeleteCommit(r.id.clone())),
            None => Task::none(),
        };
        let row = match &mut self.my_playlists {
            Load::Ready(l) => l.iter().position(|r| r.id == id).map(|at| (l.remove(at), at)),
            _ => None,
        };
        let row = row.unwrap_or_else(|| {
            let state = "ready".to_owned();
            (MyPlaylistRow { id: id.clone(), name: name.clone(), source: None, state, count: 0, created: None, updated: None, covers: None }, 0)
        });
        self.pl_undo = Some(row);
        let toast = self.toast_for(format!("Deleted {name}"), motion::UNDO_STAY);
        self.toast_action = Some(("Undo", Message::DeleteUndo));
        let page = self.leave_playlist(&id);
        let commit = Task::perform(sleep(motion::UNDO_STAY), move |_| Message::DeleteCommit(id.clone()));
        Task::batch([earlier, toast, page, commit])
    }

    fn leave_playlist(&mut self, id: &str) -> Task<Message> {
        let gone = Route::MyPlaylist(id.to_owned());
        self.forget_route(&gone);
        // Only the deleted playlist's page is cleared: another playlist may be open.
        if self.route == gone || self.my_playlist.ready().is_some_and(|p| p.id == id) {
            self.my_playlist = Load::Idle;
            self.my_rows.clear();
        }
        if self.route != gone {
            return Task::none();
        }
        self.route = self.history.pop().unwrap_or(Route::Discover);
        self.enter_cached(self.route.clone())
    }

    /// What a row menu does with its song.
    fn row_act(&mut self, t: Track, a: RowAct) -> Task<Message> {
        match a {
            RowAct::PlayNext => self.update(Message::Enqueue(t, true)),
            RowAct::AddToQueue => self.update(Message::Enqueue(t, false)),
            RowAct::Radio => match t.video_id {
                Some(v) => self.update(Message::Radio(v)),
                None => Task::none(),
            },
            RowAct::GoAlbum => match t.album_id {
                Some(id) => self.go(Route::Album(id)),
                None => Task::none(),
            },
            RowAct::GoArtist => match t.artist_id {
                Some(id) => self.go(Route::Artist(id)),
                None => Task::none(),
            },
            RowAct::Hide => self.update(Message::Hide(t)),
            RowAct::Undo(job) => self.update(Message::UndoJob(job)),
            RowAct::CopyLink => self.update(Message::CopyLink(t)),
            RowAct::NotForMe => self.update(Message::NotForMe(Box::new(t))),
            // Both need the row's index; `Message::RowAction` handles them.
            RowAct::AddTo | RowAct::Remove => Task::none(),
        }
    }

    /// Ask which playlists already hold this song, to tick them in a playlist picker.
    fn playlists_with(&mut self, song: Option<Track>) -> Task<Message> {
        let Some(vid) = song.filter(|t| self.can_add_to_playlist(t)).and_then(|t| t.video_id) else { return Task::none() };
        self.picker_has = None;
        let c = self.client.clone();
        Task::perform(async move { c.playlists_holding(&vid).await.map_err(err).map(|ids| (vid, ids)) }, |r| match r {
            Ok((vid, ids)) => Message::PickerHas(vid, Ok(ids)),
            Err(e) => Message::PickerHas(String::new(), Err(e)),
        })
    }

    /// What the server's own rows show: its state, its downloads, its proxy.
    pub(crate) fn enter_system(&mut self) -> Task<Message> {
        let c = self.client.clone();
        let session = self.session_gen;
        if !matches!(self.status, Load::Ready(_)) {
            self.status = Load::Loading;
        }
        if !matches!(self.proxy, Load::Ready(_)) {
            self.proxy = Load::Loading;
        }
        Task::batch([
            self.load_status(),
            self.load_jobs(),
            Task::perform(async move { c.proxy_status().await.map_err(err) }, move |r| Message::ProxyLoaded(session, r)),
        ])
    }

    /// Where song `v` is still to come in the queue as part of a mix, a radio or Autoplay's picks. In a list they chose
    /// themselves, or a jam's, it isn't Tapedeck's to take out.
    fn picked_to_come(&self, v: &str) -> Option<usize> {
        let from = self.playing_from.as_deref();
        let mix = from == Some("Radio") || self.feed.ready().is_some_and(|f| f.shelves.iter().any(|s| from == Some(s.title.as_str())));
        if self.social.jam.is_some() || !(mix || self.queue.is_auto(v)) {
            return None;
        }
        let next = self.queue.current_index()? + 1;
        self.upcoming().position(|t| t.video_id.as_deref() == Some(v)).map(|k| next + k)
    }

    /// Everything as it was before the last "Don't recommend this": the song, and whether it was liked.
    fn turn_back_up(&mut self) -> Option<(Track, bool)> {
        let was = self.not_for_me.take()?;
        if let Some(f) = was.feed {
            save_cached_feed(&self.login.0, &f);
            self.feed = Load::Ready(f);
            self.layout_shelves();
        }
        if let Some(l) = was.likes {
            self.likes = Load::Ready(l);
        }
        if let Some(v) = &was.song.video_id {
            self.set_liked(v, was.liked);
        }
        if let Some((k, _)) = was.queued.filter(|(_, list)| *list == self.queue.generation()) {
            self.queue.put_back(was.song.clone(), k);
        }
        Some((was.song, was.liked))
    }

    /// Send the heart as it shows now. One request a song at a time: pressed again before the answer, the answer sends that.
    fn save_like(&mut self, t: Track) -> Task<Message> {
        let Some(v) = t.video_id.clone() else { return Task::none() };
        if std::mem::replace(self.hearts.entry(v).or_default(), true) {
            return Task::none();
        }
        let (c, session, on) = (self.client.clone(), self.session_gen, self.is_liked(&t));
        let event = if on { tapedeck_core::Event::Like } else { tapedeck_core::Event::Unlike };
        let song = t.clone();
        Task::perform(async move { c.event(&song, event).await.map(|_| ()).map_err(err) }, move |r| Message::LikeSaved(session, Box::new(t), on, r))
    }

    fn take_back(&mut self, t: Track, event: tapedeck_core::Event) -> Task<Message> {
        if let Some(v) = t.video_id.clone() {
            self.hearts.insert(v, true);
        }
        let (c, session, on) = (self.client.clone(), self.session_gen, matches!(event, tapedeck_core::Event::Like));
        let song = t.clone();
        Task::perform(async move { c.event(&song, event).await.map(|_| ()).map_err(err) }, move |r| Message::TakenBack(session, Box::new(t), on, r))
    }

    fn load_turned_down(&self) -> Task<Message> {
        let (c, session) = (self.client.clone(), self.session_gen);
        Task::perform(async move { c.dislikes().await.map_err(err) }, move |r| Message::TurnedDownLoaded(session, r))
    }

    /// Day labels between History entries, from each entry's local day.
    fn layout_history(&mut self) {
        let Some(list) = self.history_list.ready() else {
            self.history_rows.clear();
            return;
        };
        let now = crate::when::now_secs();
        let today = crate::when::local_day(now, crate::when::utc_offset(now as i64));
        let mut rows = Vec::with_capacity(list.len() + 8);
        let mut last = None;
        for (k, e) in list.iter().enumerate() {
            let day = crate::when::local_day(e.ts, crate::when::utc_offset(e.ts as i64));
            if last != Some(day) {
                rows.push(HRow::Day(crate::when::day_label(day, today)));
                last = Some(day);
            }
            rows.push(HRow::Entry(k));
        }
        self.history_rows = rows;
    }

    /// Covers the Search page shows: song rows, then the top result and the album, artist and playlist shelves.
    fn want_search_covers(&mut self) -> Task<Message> {
        let Some(s) = self.search.ready() else { return Task::none() };
        let songs: Vec<Track> = s.songs.clone();
        let shelf: Vec<Track> = s
            .artists
            .iter()
            .take(1)
            .chain(&s.albums)
            .chain(&s.artists)
            .chain(&s.playlists)
            .cloned()
            .collect();
        Task::batch([self.want_covers(songs.iter(), PX_SMALL, true), self.want_covers(shelf.iter(), PX_SHELF, true)])
    }

    /// A question that opens under its row in Settings comes into view.
    pub(crate) fn show_question(&self, form: Id) -> Task<Message> {
        crate::widgets::reveal(crate::widgets::Reveal { list: settings_id(), what: Some(form), part: None, above: None, covered: (0.0, self.list_bottom()), from: None }).discard()
    }

    /// The current page is waiting for its data (its skeleton pulses).
    pub(crate) fn page_loading(&self) -> bool {
        match &self.route {
            Route::Search => matches!(self.search, Load::Loading),
            Route::Album(_) => matches!(self.album, Load::Loading),
            Route::Artist(_) => matches!(self.artist, Load::Loading),
            Route::Playlist(_) => matches!(self.playlist, Load::Loading),
            Route::MyPlaylist(_) => matches!(self.my_playlist, Load::Loading),
            Route::Library => matches!(self.library, Load::Loading),
            Route::Likes => matches!(self.likes, Load::Loading),
            Route::Discover | Route::Shelf(_) => matches!(self.feed, Load::Loading),
            _ => false,
        }
    }

    /// Height above the first row and the row height of the current list page.
    pub(crate) fn list_geometry(&self) -> (f32, f32) {
        match self.route {
            Route::Album(_) | Route::Playlist(_) | Route::Shelf(_) | Route::SharedList(_) | Route::Library | Route::Likes => (th::BAND_H + th::BAND_CONTROLS + th::LIST_HEAD, th::ROW),
            Route::MyPlaylist(_) => (self.playlist_head_h() + th::LIST_HEAD, th::ROW),
            Route::Artist(_) => (th::ARTIST_BAND_H + th::BAND_CONTROLS + th::SHELF_HEAD, th::ROW),
            Route::Search => (th::LIST_HEAD, th::ROW),
            _ => (0.0, th::ROW),
        }
    }

    /// Back / forward: show the page again without refetching what is already loaded.
    fn enter_cached(&mut self, r: Route) -> Task<Message> {
        self.close_palette();
        // The page is built again from its top; a short one would never report that by scrolling.
        self.list_view.0 = 0.0;
        self.hover = None;
        self.menu = None;
        let loaded = match &r {
            Route::Album(id) => self.album.ready().filter(|a| a.album_id == *id).map(|a| a.cover.clone()),
            Route::Artist(id) => self.artist.ready().filter(|a| a.artist_id == *id).map(|a| a.cover.clone()),
            Route::Playlist(id) => self.playlist.ready().filter(|p| p.playlist_id == *id).map(|p| p.cover.clone()),
            _ => None,
        };
        match loaded {
            // All but its large cover, which may have made room for those of the songs played since.
            Some(cover) => self.want_cover(cover, PX_LARGE),
            None => self.enter(r),
        }
    }

    fn want_selected_cover(&mut self) -> Task<Message> {
        let items = palette::items(self);
        let t = items.get(self.palette.sel).and_then(|i| i.track(self)).cloned();
        self.want_covers(t.iter(), PX_LARGE, true)
    }

    fn visible_shelves(&self) -> (usize, usize) {
        let (top, h) = self.discover_view;
        let ys = &self.shelf_y.0;
        let first = ys.partition_point(|&y| y + th::SHELF + th::SECTION_GAP <= top);
        let last = ys.partition_point(|&y| y < top + h);
        (first, last)
    }

    /// The list the generic list screen (Library, Likes, Album, ...) shows.
    pub(crate) fn list_rows(&self) -> &[Track] {
        match &self.route {
            Route::Library => &self.library_shown,
            Route::Likes => self.likes.ready().map_or(&[], |v| v.as_slice()),
            Route::Album(_) => self.album.ready().map_or(&[], |a| a.tracks.as_slice()),
            Route::Artist(_) => self.artist.ready().map_or(&[], |a| a.songs.as_slice()),
            Route::Playlist(_) => self.playlist.ready().map_or(&[], |a| a.tracks.as_slice()),
            Route::MyPlaylist(_) => &self.my_rows,
            Route::Shelf(id) => self.shelf_of(id).map_or(&[], |s| s.items.as_slice()),
            Route::SharedList(_) => self.social.open.ready().map_or(&[], |l| l.tracks.as_slice()),
            Route::Search => self.search.ready().map_or(&[], |s| s.songs.as_slice()),
            _ => &[],
        }
    }

    /// A 401 anywhere means the token was revoked: go back to sign in. A toast that `set` shows is what it returns: its timer
    /// has to run.
    pub(crate) fn failed_or_signed_out<R: Into<Task<Message>>>(&mut self, e: String, set: impl FnOnce(&mut Self, String) -> R) -> Task<Message> {
        if signed_out(&e) {
            return self.session_over(SIGNED_OUT);
        }
        // No answer at all: the server is unreachable, not this page.
        if e.starts_with("network") {
            self.go_offline();
        }
        let ask = self.ask_if_refused(&e);
        Task::batch([ask, set(self, e).into()])
    }

    /// Next queued song eligible for background stream pre-warming (skips books, jam/follow, and
    /// `Sleep::EndOfSong`).
    fn next_preload_id(&self) -> Option<String> {
        if !self.audio.is_playing()
            || self.sleep == Some(Timer::EndOfSong)
            || self.following.is_some()
            || self.social.jam.is_some()
        {
            return None;
        }
        match self.queue.repeat() {
            Repeat::One => self.queue.current().and_then(|t| t.video_id.clone()),
            Repeat::All => self
                .upcoming()
                .next()
                .or_else(|| self.queue.tracks().first())
                .and_then(|t| t.video_id.clone()),
            Repeat::Off => self.upcoming().next().and_then(|t| t.video_id.clone()),
        }
    }

    fn maybe_preload_next(&mut self, immediate: bool) {
        let next_id = self.next_preload_id();
        if next_id.is_none() {
            if self.preloaded_next.is_some() {
                self.audio.clear_preload();
                self.preloaded_next = None;
            }
            return;
        }
        let dur = self.duration();
        if !immediate && !(self.position >= 8.0 || (dur > 0.0 && dur - self.position <= 25.0)) {
            if self.preloaded_next.is_some() && self.preloaded_next != next_id {
                self.audio.clear_preload();
                self.preloaded_next = None;
            }
            return;
        }
        if let Some(next_id) = next_id
            && self.preloaded_next.as_deref() != Some(next_id.as_str())
        {
            self.audio.preload(&self.client.stream_url(&next_id));
            self.preloaded_next = Some(next_id);
        }
    }

    /// True when ambient beat-reactive visuals (and the backend PCM audio tap) may run.
    pub(crate) fn ambient_visuals_allowed(&self) -> bool {
        !self.occluded && !self.reduce_motion && !self.low_memory && !self.pace.degraded()
    }

    /// True when the Now Playing ambient beat glow is actively running right now.
    pub(crate) fn beat_glow_active(&self) -> bool {
        self.route == Route::NowPlaying
            && self.queue.current().is_some()
            && self.audio.is_playing()
            && !self.books.player.on()
            && self.ambient_visuals_allowed()
    }

    /// Keep `audio.set_tap_enabled` in sync with whether live beat energy is currently shown.
    pub(crate) fn sync_tap(&mut self) {
        let want = self.beat_glow_active();
        if want != self.tap_enabled {
            self.tap_enabled = want;
            self.audio.set_tap_enabled(want);
        }
        if !want {
            self.beat_glow = 0.0;
        }
    }

    /// Decoded codec and bitrate label for the playing track (e.g. `AAC 128 kbps`), if known.
    pub(crate) fn stream_info_label(&self) -> Option<String> {
        self.queue.current()?;
        let label = self.audio.stream_info()?.label();
        (!label.trim().is_empty()).then_some(label)
    }

    /// Poll the audio backend: position, first audio, 90 % finish, gapless advance, end of track.
    fn tick(&mut self) -> Task<Message> {
        self.position = if self.books.player.on() { self.books.player.at() } else { self.audio.position() };
        // The headphones in use went away and the backend paused: the same as the person pressing pause. Paused again
        // here, because something (a jam's answer, Autoplay) may have started the song since, on the speakers.
        if let Some(name) = self.audio.take_lost_output() {
            self.pause_here();
            return self.toast(format!("Paused: {name} disconnected"));
        }
        if self.books.player.on() {
            return self.book_tick();
        }
        // Check seamless gapless decoder handoff BEFORE `is_finished()` and `on_progress()`: the
        // backend is already playing the next track, so advance queue metadata/artwork/lyrics/play
        // reporting and preload the following track without re-calling `audio.load()`.
        if let Some(gapless_url) = self.audio.take_gapless_advance() {
            if self.sleep == Some(Timer::EndOfSong) {
                self.sleep_over();
                self.audio.stop();
                self.preloaded_next = None;
                // Reload the finished song paused so dragging the seek bar back and pressing Play
                // still has a live decoder (matching main's pause-only EndOfSong path).
                if let Some(id) = self.queue.current().and_then(|t| t.video_id.clone()) {
                    self.audio.load(&self.client.stream_url(&id));
                    self.audio.pause();
                }
                self.held_at_end = true;
                return Task::none();
            }
            if self.social.jam.is_some() {
                self.audio.stop();
                self.preloaded_next = None;
                return self.jam_ended();
            }
            if self.following.is_some() {
                self.audio.stop();
                self.preloaded_next = None;
                return Task::none();
            }
            let ended = self.queue_goes_on(Queue::on_ended);
            let handled_audio = ended.iter().any(|e| {
                matches!(e, Effect::Load { .. } | Effect::LoadBook { .. } | Effect::Stop)
            });
            let (task, matched) = self.run_effects(ended, Some(&gapless_url));
            let mut tasks = vec![task];
            if matched && self.audio.is_playing() {
                self.reported_playing = true;
                let play_fx = self.queue.on_playing();
                tasks.push(self.run(play_fx));
                if let Some(v) = self.queue.current().and_then(|t| t.video_id.clone()) {
                    self.row_errors.remove(&v);
                }
                self.maybe_preload_next(true);
            } else if !matched && !handled_audio {
                // E.g. upcoming tracks were cleared (with Autoplay ON or OFF), the only upcoming
                // track was removed, or Repeat All was turned off after preload committed: tear
                // down the stale preloaded track and reload the current song paused so Play/Seek
                // never plays a removed song or hits a dropped decoder.
                self.audio.stop();
                self.preloaded_next = None;
                if let Some(id) = self.queue.current().and_then(|t| t.video_id.clone()) {
                    self.audio.load(&self.client.stream_url(&id));
                    self.audio.pause();
                }
            }
            if let Some((_, Load::Ready(Some(l)))) = &self.lyrics {
                let at = l.line_at(self.position + 0.15);
                if at != self.lyric_line.0 {
                    self.lyric_line = (at, Instant::now());
                }
            }
            return Task::batch(tasks);
        }
        if self.position > 0.0
            && let Some(t0) = self.first_sound.take()
        {
            eprintln!("perf: first sound {:.0} ms after the track was loaded", t0.elapsed().as_secs_f64() * 1e3);
        }
        let mut fx = Vec::new();
        let mut tip = Task::none();
        if !self.reported_playing && self.audio.is_playing() && self.position > 0.0 {
            self.reported_playing = true;
            fx.extend(self.queue.on_playing());
            if !self.tip_said && !self.store.shortcuts_shown() {
                self.store.save_shortcuts_shown();
                tip = self.toast(SHORTCUTS_TIP.to_owned());
            }
            self.tip_said = true; // once per run even where nothing is saved (dev runs)
            if let Some(v) = self.queue.current().and_then(|t| t.video_id.clone()) {
                self.row_errors.remove(&v);
            }
        }
        let dur = self.duration();
        fx.extend(self.queue.on_progress(self.position, dur));
        // Pre-warm the next queued song's HTTP stream once this song is underway so Next or track
        // end starts from RAM with zero network wait.
        self.maybe_preload_next(false);
        // A song that failed to load also reports finished (the native backend ends its stream on an error). It never
        // started, so it is not a play: it stays current with its red row and Retry, instead of logging "finish" and
        // starting the next song, which fails the same way while the server is refused (2026-12-12: ~110 songs at
        // ~3 a second). A song that breaks after it started still moves on, as before.
        let failed_to_start = self.failed_to_start();
        let finished = self.audio.is_finished() && !failed_to_start;
        // Sleep timer: a timed one fades, then pauses; "end of song" pauses when the song ends. Either way
        // the queue is not moved on when it ends there: the next song (or Autoplay) waits for Play.
        let mut slept = finished && self.sleep == Some(Timer::EndOfSong);
        if !slept {
            slept = self.sleep_fades();
        }
        if slept {
            self.sleep_over();
            self.held_at_end |= finished;
            return self.run(fx);
        }
        // In a jam, a song that broke off here has not ended: the others play on, and this app offers to load it again (below).
        let broke_off = finished && self.audio_failed();
        if finished && !broke_off && self.social.jam.is_some() {
            let ended = self.jam_ended();
            return Task::batch([self.run(fx), ended]);
        }
        if !broke_off {
            self.jam_tick();
        }
        // Smart Repeat beat-jump execution while playing solo music.
        if self.smart_repeat
            && self.audio.is_playing()
            && self.social.jam.is_none()
            && !self.books.player.on()
            && let Some(sched) = &mut self.smart_repeat_scheduler
            && let Some(enter) = sched.poll(self.position)
        {
            self.audio.seek(enter);
            self.position = enter;
        }
        // The backend says "finished" until the next load or seek. Paused, nothing moves on: that waits for Play.
        let moved_on = finished && self.audio.is_playing() && !self.held_at_end && self.following.is_none() && self.social.jam.is_none();
        if moved_on {
            let mut ended = self.queue_goes_on(Queue::on_ended);
            // A song that broke off was not heard to its end (one that was heard to 90 % said so above).
            if self.audio.error().is_some() {
                ended.retain(|e| !matches!(e, Effect::Report(_, tapedeck_core::Event::Finish)));
            }
            fx.extend(ended);
        }
        // Lyric line change starts its 180 ms highlight.
        if let Some((_, Load::Ready(Some(l)))) = &self.lyrics {
            let at = l.line_at(self.position + 0.15);
            if at != self.lyric_line.0 {
                self.lyric_line = (at, Instant::now());
            }
        }
        // After moving on, the error belongs to the song that just ended, not the new current one; the load clears it.
        if let Some(e) = self.audio.error().filter(|_| !moved_on) {
            // The playing song's row turns red with the reason; a toast repeats it with Retry.
            let cur = self.queue.current().cloned();
            let why = play_error(&e);
            let msg = match &cur {
                Some(t) => format!("Could not play \u{201c}{}\u{201d}. {why}.", t.title),
                None => format!("Can't play: {e}"),
            };
            // Said once per failure: the error stays until the next load, and a closed or expired toast must not
            // come back on the next tick (nor push out other toasts).
            let new = match cur.as_ref().and_then(|t| t.video_id.clone()) {
                Some(v) => self.row_errors.insert(v, why.to_owned()).is_none(),
                None => self.toast.as_ref().is_none_or(|(_, t, _)| *t != msg),
            };
            if new {
                // Silent, so shown as paused: Play then tries it again. In a jam Play and Pause are everybody's.
                if failed_to_start && self.social.jam.is_none() {
                    self.audio.pause();
                }
                return Task::batch([self.run(fx), tip, self.ask_if_refused(&e), self.error_toast(msg, Message::RetryPlay)]);
            }
        }
        Task::batch([self.run(fx), tip])
    }

    /// A timed sleep turns the sound down as it ends. True: its time is up.
    pub(crate) fn sleep_fades(&mut self) -> bool {
        match self.sleep.map(|t| t.step(SystemTime::now())) {
            Some(Step::Stop) => return true,
            Some(Step::Gain(g)) if (g - self.sleep_gain).abs() > 0.005 => {
                self.sleep_gain = g;
                self.audio.set_volume(self.volume * g);
            }
            _ => {}
        }
        false
    }

    /// The sleep timer stops the sound; the volume is back for the next Play.
    pub(crate) fn sleep_over(&mut self) {
        self.sleep = None;
        self.sleep_gain = 1.0;
        self.pause_here();
        self.audio.set_volume(self.volume);
    }

    /// The seek rail is not held any more.
    pub(crate) fn seek_let_go(&mut self) {
        self.seek_drag = None;
    }

    /// One display frame while something animates (or the scroll benchmark runs).
    fn frame(&mut self, now: Instant) -> Task<Message> {
        self.now = now;
        let dt = self.pace.record(now);
        if self.beat_glow_active() {
            let target = self.audio.beat_level().clamp(0.0, 1.0);
            let rate = if target > self.beat_glow { 18.0 } else { 7.0 };
            let k = 1.0 - (-rate * dt.clamp(0.0, 0.1)).exp();
            self.beat_glow += (target - self.beat_glow) * k;
        } else {
            self.beat_glow = 0.0;
        }
        self.expire_palette_close();
        if let Some((_, since)) = self.story
            && now.saturating_duration_since(since).as_secs_f32() >= th::STORY_SECS
            && !self.story_shot
        {
            return self.update(Message::StoryStep(1));
        }
        if let Some(p) = &mut self.pane_perf {
            match p.frame {
                None => p.frame = Some(now),
                Some(f1) => {
                    let ms = |t: Instant| (t - p.start).as_secs_f64() * 1e3;
                    let view = p.view.get().map_or(f64::NAN, ms);
                    eprintln!(
                        "perf: command pane presented {:.1} ms after ⌘K (pane view started {view:.1}, first frame event {:.1}, next frame event {:.1})",
                        ms(now), ms(f1), ms(now)
                    );
                    self.pane_perf = None;
                }
            }
        }
        let ready = if self.route == Route::Discover { self.feed.ready().is_some() } else { !self.list_rows().is_empty() };
        let (target, span) = self.bench_target();
        let Some(b) = &mut self.bench else { return Task::none() };
        if b.done || !ready {
            return Task::none();
        }
        let t0 = *b.start.get_or_insert(now);
        let el = (now - t0).as_secs_f32();
        b.frames.push(now);
        if el >= b.secs {
            b.done = true;
            report_frames(&b.frames);
            return iced::exit();
        }
        // Down and back up, so a short page still scrolls the whole time.
        let d = (el * b.px_per_s) % (2.0 * span);
        let y = if d > span { 2.0 * span - d } else { d };
        operation::scroll_to(target, scrollable::AbsoluteOffset { x: None, y: Some(y) })
    }

    /// What the scroll benchmark scrolls, and how far: Discover's shelves, or the rows of a
    /// list page (Library with 500 songs is the contract's long list).
    pub(crate) fn bench_target(&self) -> (Id, f32) {
        if self.route == Route::Discover {
            return (discover_id(), (self.shelf_y.1 - self.discover_view.1).max(1.0));
        }
        let (head, row_h) = self.list_geometry();
        let total = head + self.list_rows().len() as f32 * row_h;
        (list_id(), (total - self.list_view.1).max(1.0))
    }

    /// Something is moving: tint, pane, toast, track change, lyric line, or Now Playing beat glow.
    /// Completely disabled while the window is occluded so no display-link frames run off-screen.
    fn animating(&self) -> bool {
        if self.occluded {
            return false;
        }
        let now = self.now;
        let within = |start: Instant, d: Duration| now.saturating_duration_since(start) < d;
        within(self.tint.start, motion::TINT)
            || (self.palette.open && within(self.palette.opened, motion::PANE_OPEN))
            || self.palette.closed.is_some_and(|c| within(c, motion::PANE_CLOSE))
            || self.toast.as_ref().is_some_and(|(_, _, s)| within(*s, motion::TOAST_IN))
            || within(self.track_start, motion::TRACK_OUT + motion::TRACK_IN)
            || within(self.lyric_line.1, motion::LYRIC)
            || self.beat_glow_active()
            || self.bench.as_ref().is_some_and(|b| !b.done)
            || self.page_loading()
            || self.unliked.values().any(|s| within(*s, motion::ROW_OUT))
            || self.pl_hold.is_some()
            || self.story.is_some()
    }

    fn key(&mut self, e: keyboard::Event, captured: bool) -> Task<Message> {
        let (key, m, repeat) = match e {
            keyboard::Event::ModifiersChanged(m) => {
                self.mods = m;
                return Task::none();
            }
            keyboard::Event::KeyPressed { key, modifiers, repeat, .. } => (key, modifiers, repeat),
            _ => return Task::none(),
        };
        self.mods = m;
        let cmd = m.command();
        let shift = m.shift();
        // From field to field, on every page and form. (The command pane has one field, and keeps it.)
        if key == K::Named(Named::Tab) && !self.palette.open {
            return match (m - Modifiers::SHIFT).is_empty() {
                true if shift => operation::focus_previous(),
                true => operation::focus_next(),
                false => Task::none(),
            };
        }
        // The onboarding owns the keyboard: ↵ (outside a field) is Continue; player shortcuts wait until it closes.
        if self.onboarding.is_some() {
            return match key.as_ref() {
                K::Named(Named::Enter)
                    if !captured
                        && !cmd
                        && !repeat
                        && self.onboarding.as_ref().is_some_and(|o| o.changed.elapsed() >= crate::onboard::ENTER_SETTLE) =>
                {
                    self.onboard(crate::onboard::Msg::Next)
                }
                _ => Task::none(),
            };
        }
        if self.palette.open {
            return self.palette_key(key, m, captured);
        }
        if self.story.is_some() {
            return match key.as_ref() {
                K::Named(Named::Escape) => self.update(Message::Story(None)),
                K::Named(Named::ArrowRight | Named::Space | Named::Enter) if !cmd => self.update(Message::StoryStep(1)),
                K::Named(Named::ArrowLeft) if !cmd => self.update(Message::StoryStep(-1)),
                _ => Task::none(),
            };
        }
        if self.social.sharing.is_some() && key == K::Named(Named::Escape) {
            self.social.sharing = None;
            return Task::none();
        }
        if key == K::Named(Named::Escape) && self.palette.closed.is_some() {
            self.palette.closed = None;
        }
        // Esc in the playlist name field (the field takes the key) leaves the old name.
        if self.pl_edit.is_some() && key == K::Named(Named::Escape) {
            self.pl_edit = None;
            return Task::none();
        }
        // Keys without ⌘ only act when no text field took them.
        if captured && !cmd {
            return Task::none();
        }
        match key.as_ref() {
            K::Character("k") if cmd && !shift => self.open_palette(),
            K::Character("a") if cmd && shift => match self.selection().and_then(|t| t.album_id) {
                Some(id) => self.go(Route::Album(id)),
                None => Task::none(),
            },
            K::Character("g") if cmd && shift => match self.selection().and_then(|t| t.artist_id) {
                Some(id) => self.go(Route::Artist(id)),
                None => Task::none(),
            },
            K::Character("p") if cmd && shift => match self.selection() {
                Some(t) => self.update(Message::Hide(t)),
                None => Task::none(),
            },
            K::Character("f") if cmd && shift => self.go(Route::NowPlaying),
            K::Character("f") if cmd && self.route == Route::Library => operation::focus(library_filter_id()),
            K::Character("f") if cmd => operation::focus(top_search_id()),
            K::Character("1") if cmd => self.go(Route::Discover),
            K::Character("2") if cmd => self.go(Route::Library),
            K::Character("3") if cmd => self.go(Route::Likes),
            K::Character("4") if cmd => self.go(Route::History),
            K::Character("5") if cmd => self.go(Route::Activity),
            K::Character("6") if cmd => self.go(Route::Privacy),
            K::Character(",") if cmd => self.go(Route::Settings),
            K::Character("7") if cmd => self.go(self.manage_route().unwrap_or(Route::Settings)),
            K::Character("u") if cmd => self.update(Message::ShowRight(RightPanel::Queue)),
            K::Character("[") if cmd => self.update(Message::Back),
            K::Character("]") if cmd => self.update(Message::Forward),
            K::Character("\\") if cmd => self.update(Message::ToggleColumn),
            K::Character("r") if cmd => self.reload_current(),
            K::Character("l") if cmd => match self.selection() {
                Some(t) => self.update(Message::Like(t)),
                None => Task::none(),
            },
            K::Character("d") if cmd && self.focus.is_none() && self.page_download().is_some() => match self.page_download() {
                Some((d, label)) => self.update(Message::Download(d, label)),
                None => Task::none(),
            },
            K::Character("d") if cmd => match self.focused_track().and_then(|t| self.download_of(&t).map(|d| (d, t.title))) {
                Some((d, label)) => self.update(Message::Download(d, label)),
                None => Task::none(),
            },
            K::Character("e") if cmd && self.focus.is_none() && matches!(self.route, Route::Artist(_)) => {
                match self.artist.ready().and_then(|a| a.songs.iter().find_map(|t| t.video_id.clone())) {
                    Some(v) => self.update(Message::Radio(v)),
                    None => Task::none(),
                }
            }
            K::Character("e") if cmd => match self.focused_track().and_then(|t| t.video_id) {
                Some(v) => self.update(Message::Radio(v)),
                None => Task::none(),
            },
            K::Named(Named::ArrowUp) if cmd && self.route == Route::Queue && self.queue_focus.is_some() => self.move_focused(-1),
            K::Named(Named::ArrowDown) if cmd && self.route == Route::Queue && self.queue_focus.is_some() => self.move_focused(1),
            K::Named(Named::ArrowUp) if cmd => self.update(Message::Volume(self.volume + 0.05)),
            K::Named(Named::ArrowDown) if cmd => self.update(Message::Volume(self.volume - 0.05)),
            K::Named(Named::ArrowRight) if cmd => self.update(Message::Next),
            K::Named(Named::ArrowLeft) if cmd => self.update(Message::Prev),
            K::Named(Named::Escape) if self.desktop_menu.as_ref().is_some_and(|m| m.open) => {
                if let Some(m) = &mut self.desktop_menu {
                    m.open = false;
                }
                Task::none()
            }
            K::Named(Named::Escape) if self.menu.is_some() || self.card_menu.is_some() => {
                self.menu = None;
                self.card_menu = None;
                Task::none()
            }
            K::Named(Named::Escape) if self.sleep_menu => {
                self.sleep_menu = false;
                Task::none()
            }
            K::Named(Named::Escape) if self.books.speed_menu => {
                self.books.speed_menu = false;
                Task::none()
            }
            K::Named(Named::Escape) if self.speakers.is_some() => {
                self.speakers = None;
                Task::none()
            }
            // An open menu closes first; only then does Escape leave the full-screen player.
            K::Named(Named::Escape) if self.route == Route::NowPlaying => self.update(Message::Back),
            K::Named(Named::Escape) => {
                self.focus = None;
                self.queue_focus = None;
                self.history_focus = None;
                self.history_confirm = false;
                self.reset_taste_confirm = false;
                self.pl_confirm = false;
                self.pl_hold = None;
                self.account = None;
                Task::none()
            }
            K::Named(Named::Space) if !repeat => self.update(Message::TogglePlay),
            K::Named(Named::Enter) => self.enter_key(cmd, shift),
            K::Named(Named::Delete | Named::Backspace) if self.route == Route::History => {
                match self.history_focus.and_then(|k| self.history_list.ready()?.get(k)).map(|e| e.id) {
                    Some(id) => self.update(Message::HistoryRemove(id)),
                    None => Task::none(),
                }
            }
            K::Named(Named::Delete | Named::Backspace) if self.route == Route::Queue => match self.queue_focus {
                Some(i) => {
                    self.queue_focus = None;
                    self.update(Message::QueueRemove(i))
                }
                None => Task::none(),
            },
            K::Named(n @ (Named::ArrowUp | Named::ArrowDown | Named::ArrowLeft | Named::ArrowRight)) => self.arrow(n),
            _ => Task::none(),
        }
    }

    fn palette_key(&mut self, key: K, m: Modifiers, _captured: bool) -> Task<Message> {
        let n_items = palette::items(self).len();
        match key.as_ref() {
            K::Named(Named::Escape) => {
                self.close_palette();
                Task::none()
            }
            K::Character("k") if m.command() => {
                self.close_palette();
                Task::none()
            }
            K::Named(Named::ArrowDown) => {
                if self.palette.in_actions {
                    let n = self.selected_actions_len();
                    self.palette.act = (self.palette.act + 1).min(n.saturating_sub(1));
                    Task::none()
                } else {
                    let t = self.update(Message::PaletteSelect((self.palette.sel + 1).min(n_items.saturating_sub(1))));
                    Task::batch([t, self.show_selected()])
                }
            }
            K::Named(Named::ArrowUp) => {
                if self.palette.in_actions {
                    self.palette.act = self.palette.act.saturating_sub(1);
                    Task::none()
                } else {
                    let t = self.update(Message::PaletteSelect(self.palette.sel.saturating_sub(1)));
                    Task::batch([t, self.show_selected()])
                }
            }
            K::Named(Named::ArrowRight) if !self.palette.in_actions && n_items > 0 => {
                self.palette.in_actions = true;
                self.palette.act = 0;
                Task::none()
            }
            K::Named(Named::ArrowLeft) if self.palette.in_actions => {
                self.palette.in_actions = false;
                Task::none()
            }
            K::Named(Named::Tab) => {
                let of = self.search_filters();
                let f = if m.shift() { self.palette.filter.prev(of) } else { self.palette.filter.next(of) };
                self.update(Message::PaletteFilter(f))
            }
            // ↵ in the field arrives as the input's submit; with the field blurred it arrives here.
            K::Named(Named::Enter) if !_captured => self.update(Message::PaletteSubmit),
            K::Character(c) if m.command() => {
                let want = match (c, m.shift()) {
                    ("e", false) => Action::Radio,
                    ("d", false) => Action::Download,
                    ("l", false) => Action::Like,
                    ("a", true) => Action::GoAlbum,
                    ("g", true) => Action::GoArtist,
                    ("p", true) => Action::Hide,
                    _ => return Task::none(),
                };
                let Some(item) = self.pane_item() else { return Task::none() };
                if palette::actions(self, item).iter().any(|a| a.action == want) { self.act(item, want) } else { Task::none() }
            }
            _ => Task::none(),
        }
    }

    /// The selected row, for a key to act on. Until the results of what is typed are in, that is none of the rows the search
    /// before it left, nor "Paste a playlist link" where it is only first because nothing is found yet.
    pub(crate) fn pane_item(&self) -> Option<PItem> {
        let item = *palette::items(self).get(self.palette.sel)?;
        let needs_results = match item {
            PItem::Song(_) | PItem::Album(_) | PItem::Artist(_) | PItem::Playlist(_) => true,
            PItem::Import => self.palette.sel == 0,
            _ => false,
        };
        (!needs_results || self.search_shown == self.search_seq).then_some(item)
    }

    fn selected_actions_len(&self) -> usize {
        let items = palette::items(self);
        items.get(self.palette.sel).map_or(0, |&i| palette::actions(self, i).len())
    }

    /// What ⌘L, ⇧⌘A, ⇧⌘G and ⇧⌘P act on: the focused row or cover, else the playing song (never a book).
    fn selection(&self) -> Option<Track> {
        self.focused_track().or_else(|| self.queue.current().filter(|t| t.book.is_none()).cloned())
    }

    fn focused_track(&self) -> Option<Track> {
        if self.route == Route::Queue {
            return self.queue_focus.and_then(|i| self.queue.tracks().get(i)).cloned();
        }
        let (si, ii) = self.focus?;
        let shelf = self.feed.ready()?.shelves.get(si)?;
        if is_mix(&shelf.id) { None } else { shelf.items.get(ii).cloned() } // in the row of mixes the outline is on a mix
    }

    /// What the outline on Home is on, whatever page is open: the shelf and its song, or in the row of mixes the mix.
    fn outlined(&self) -> Option<(String, Option<Track>)> {
        let (si, ii) = self.focus?;
        let shelves = &self.feed.ready()?.shelves;
        let shelf = shelves.get(si)?;
        if !is_mix(&shelf.id) {
            return Some((shelf.id.clone(), Some(shelf.items.get(ii)?.clone())));
        }
        // The first mix stands for the row; no outline is drawn at the place of another.
        let first = !shelves[..si].iter().any(|s| is_mix(&s.id));
        shelves.iter().filter(|s| first && is_mix(&s.id)).nth(ii).map(|s| (s.id.clone(), None))
    }

    fn move_focused(&mut self, dir: i32) -> Task<Message> {
        let Some(i) = self.queue_focus else { return Task::none() };
        let cur = self.queue.current_index().unwrap_or(0);
        let to = if dir < 0 { i.saturating_sub(1) } else { i + 1 };
        // Rows stay below the playing track.
        if to <= cur || to >= self.queue.tracks().len() {
            return Task::none();
        }
        self.queue_focus = Some(to);
        self.update(Message::QueueMove(i, to))
    }

    /// What ⌘D downloads on an album or playlist page with nothing focused: the whole page.
    pub(crate) fn page_download(&self) -> Option<(DownloadItem, String)> {
        if !self.may().download {
            return None;
        }
        match &self.route {
            Route::Album(_) => self.album.ready().map(|a| (DownloadItem::AlbumId(a.album_id.clone()), a.title.clone())),
            Route::Playlist(_) => self.playlist.ready().map(|p| (DownloadItem::PlaylistId(p.playlist_id.clone()), p.title.clone())),
            _ => None,
        }
    }

    fn enter_key(&mut self, cmd: bool, shift: bool) -> Task<Message> {
        // ↵ while a playlist's name is open saves it, even when the field has lost focus.
        if !cmd && self.pl_edit.is_some() && matches!(self.route, Route::MyPlaylist(_)) {
            return self.update(Message::RenameSubmit);
        }
        // ↵ on an album, playlist or artist page plays it from the top.
        if !cmd && matches!(self.route, Route::Album(_) | Route::Playlist(_) | Route::MyPlaylist(_) | Route::Artist(_)) && !self.list_rows().is_empty() {
            return self.update(Message::PlayRow(0));
        }
        if !cmd && matches!(self.route, Route::Book(_) | Route::Podcast(_)) {
            return self.update(Message::PagePlay);
        }
        if self.route == Route::Queue {
            return match self.queue_focus {
                Some(i) => self.update(Message::QueueJump(i)),
                None => Task::none(),
            };
        }
        if self.route == Route::History {
            return match self.history_focus {
                Some(k) => self.update(Message::PlayHistory(k)),
                None => Task::none(),
            };
        }
        let Some((si, ii)) = self.focus else { return Task::none() };
        // In the row of mixes the outline is on a mix, not on a song.
        let mixes: Vec<usize> = self.feed.ready().map_or(Vec::new(), |f| (0..f.shelves.len()).filter(|&k| is_mix(&f.shelves[k].id)).collect());
        if mixes.contains(&si) {
            return match mixes.get(ii) {
                Some(&m) if !cmd => self.update(Message::PlayMixCard(m)),
                _ => Task::none(),
            };
        }
        let Some(t) = self.focused_track() else { return Task::none() };
        if cmd {
            return self.update(Message::Enqueue(t, !shift));
        }
        self.update(Message::PlayShelf(si, ii))
    }

    /// Arrow keys move the focus outline across Discover covers, or rows on the Queue page.
    fn arrow(&mut self, n: Named) -> Task<Message> {
        if self.route == Route::History {
            let len = self.history_list.ready().map_or(0, |l| l.len());
            if len == 0 {
                return Task::none();
            }
            self.history_focus = Some(match (self.history_focus, n) {
                (None, _) => 0,
                (Some(k), Named::ArrowDown) => (k + 1).min(len - 1),
                (Some(k), Named::ArrowUp) => k.saturating_sub(1),
                (Some(k), _) => k,
            });
            return Task::none();
        }
        if self.route == Route::Queue {
            let start = self.queue.current_index().map_or(0, |i| i + 1);
            let len = self.queue.tracks().len();
            if len <= start {
                return Task::none();
            }
            let f = match (self.queue_focus, n) {
                (None, _) => start,
                (Some(i), Named::ArrowDown) => (i + 1).min(len - 1),
                (Some(i), Named::ArrowUp) => i.saturating_sub(1).max(start),
                (Some(i), _) => i,
            };
            self.queue_focus = Some(f);
            return Task::none();
        }
        if self.route != Route::Discover {
            return Task::none();
        }
        let Some(feed) = self.feed.ready() else { return Task::none() };
        let len = |si: usize| {
            feed.shelves.get(si).map_or(0, |s| {
                if is_rows_shelf(&s.id) {
                    s.items.len().min(QUICK_PICKS)
                } else if is_mix(&s.id) {
                    feed.shelves.iter().filter(|m| is_mix(&m.id)).count()
                } else {
                    s.items.len()
                }
            })
        };
        let rows: Vec<usize> = self.home_rows.iter().copied().filter(|&r| r != FRIENDS_ROW).collect();
        if rows.is_empty() {
            return Task::none();
        }
        let at = self.focus.and_then(|(si, _)| rows.iter().position(|&r| r == si));
        let last = |k: usize, ii: usize| (rows[k], ii.min(len(rows[k]).saturating_sub(1)));
        let next = match (at.zip(self.focus), n) {
            (None, _) => (rows[0], 0),
            (Some((_, (si, ii))), Named::ArrowRight) => (si, (ii + 1).min(len(si).saturating_sub(1))),
            (Some((_, (si, ii))), Named::ArrowLeft) => (si, ii.saturating_sub(1)),
            (Some((k, (_, ii))), Named::ArrowDown) if k + 1 < rows.len() => last(k + 1, ii),
            (Some((k, (_, ii))), Named::ArrowUp) if k > 0 => last(k - 1, ii),
            (Some((_, f)), _) => f,
        };
        let row = self.home_rows.iter().position(|&r| r == next.0).unwrap_or(0);
        let t = self.update(Message::Focus(Some(next)));
        // Bring the focused shelf into view.
        let y = self.shelf_y.0.get(row).copied().unwrap_or(0.0);
        let (top, h) = self.discover_view;
        let scroll = if y < top || y + th::SHELF > top + h {
            operation::scroll_to(discover_id(), scrollable::AbsoluteOffset { x: None, y: Some((y - th::S12).max(0.0)) })
        } else {
            Task::none()
        };
        Task::batch([t, scroll, self.want_discover_covers()])
    }

    /// Poll interval for `Message::Tick` while a song is queued:
    /// - Occluded & paused: `None` (zero timer wakeups while hidden and silent).
    /// - Occluded & playing: 500 ms calm background tick, tightening to 25 ms in the last ~3 s or
    ///   while draining so EOF / gapless advance never stalls when hidden.
    /// - Visible: 1 Hz while paused, 10 Hz on Now Playing (synced lyrics), 4 Hz elsewhere, and
    ///   40 Hz (25 ms) during the last ~3 s or while draining at EOF.
    pub(crate) fn tick_interval_ms(&self) -> Option<u64> {
        self.queue.current()?;
        if !self.audio.is_playing() {
            return if self.occluded && self.sleep.is_none() { None } else { Some(1000) };
        }
        let failed_to_start = self.failed_to_start();
        let waiting_autoplay = self.audio.is_finished() && self.queue.is_fetching();
        let dur = self.duration();
        let near_end = !failed_to_start
            && !self.held_at_end
            && self.following.is_none()
            && !waiting_autoplay
            // In a jam the server moves on, and says so in its own time.
            && !(self.social.jam.is_some() && self.audio.is_finished())
            && (self.audio.is_draining() || self.audio.is_finished() || (dur > 0.0 && dur - self.position <= 3.0));
        Some(if near_end {
            25
        } else if self.occluded {
            500
        } else if self.route == Route::NowPlaying {
            100
        } else {
            250
        })
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let keys = iced::event::listen_with(|e, status, _| match e {
            Event::Keyboard(k) => Some(Message::Key(k, status == iced::event::Status::Captured)),
            // A drag on the Queue page ends wherever the button comes up, or the finger.
            Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left))
            | Event::Touch(iced::touch::Event::FingerLifted { .. } | iced::touch::Event::FingerLost { .. }) => Some(Message::DragEnd),
            Event::Window(window::Event::Resized(s)) => Some(Message::Resized(s)),
            Event::Window(window::Event::FileDropped(p)) => Some(Message::FileDropped(p)),
            Event::Window(window::Event::Focused) => Some(crate::books::go(crate::books::Msg::Refresh)),
            _ => None,
        });
        let mut subs = vec![keys];
        if self.import_running() && self.offline.is_none() {
            subs.push(iced::time::every(Duration::from_millis(th::IMPORT_POLL_MS)).map(Message::ImportPoll));
        }
        if let Some(ms) = self.tick_interval_ms() {
            subs.push(iced::time::every(Duration::from_millis(ms)).map(Message::Tick));
        }
        if !self.occluded && self.animating() {
            subs.push(window::frames().map(Message::Frame));
        }
        if self.has_social() && self.offline.is_none() {
            subs.push(iced::time::every(Duration::from_millis(crate::social::POLL_MS)).map(|_| Message::Social(Box::new(crate::social::Msg::Poll))));
        }
        if self.route == Route::Admin && self.is_admin() && self.offline.is_none() {
            subs.push(iced::time::every(Duration::from_millis(crate::admin::POLL_MS)).map(|_| Message::Admin(Box::new(crate::admin::Msg::Poll))));
        }
        if self.busy_jobs() > 0 {
            subs.push(iced::time::every(Duration::from_millis(th::JOBS_POLL_MS)).map(Message::JobsPoll));
        }
        if self.offline.is_some() {
            subs.push(iced::time::every(Duration::from_secs(1)).map(Message::OfflineTick));
        }
        if self.pairing.is_some() && matches!(self.route, Route::System | Route::Settings) {
            subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::PairTick));
        }
        // The onboarding's playlist import: re-read it until every song is matched.
        if self.onboarding.as_ref().is_some_and(|o| o.importing()) {
            subs.push(
                iced::time::every(Duration::from_millis(crate::onboard::IMPORT_POLL_MS)).map(|_| Message::Onboard(crate::onboard::Msg::Poll)),
            );
        }
        if self.playlist_import_running() && self.offline.is_none() {
            subs.push(iced::time::every(Duration::from_millis(th::PLAYLIST_POLL_MS)).map(Message::PlaylistPoll));
        }
        Subscription::batch(subs)
    }

    pub fn title(&self) -> String {
        match self.queue.current() {
            Some(t) if self.audio.is_playing() => format!("{} · {}", t.title, t.artist_line()),
            _ => "tapedeck".into(),
        }
    }
}

/// CSS grid `1fr` tracks with an automatic minimum: columns whose content needs more than an
/// equal share keep their minimum; the others split what is left equally.
pub(crate) fn fr_columns(min: [f32; 3], avail: f32) -> [f32; 3] {
    let mut flex = [true; 3];
    loop {
        let n = flex.iter().filter(|&&f| f).count();
        if n == 0 {
            return min;
        }
        let fixed: f32 = (0..3).filter(|&i| !flex[i]).map(|i| min[i]).sum();
        let share = ((avail - fixed) / n as f32).max(0.0);
        let mut changed = false;
        for i in 0..3 {
            if flex[i] && min[i] > share {
                flex[i] = false;
                changed = true;
            }
        }
        if !changed {
            return [0, 1, 2].map(|i| if flex[i] { share } else { min[i] });
        }
    }
}

/// One agent permission in a [`Permissions`] set.
pub(crate) fn set_permission(p: &mut Permissions, which: Permission, on: bool) {
    match which {
        Permission::Library => p.library = on,
        Permission::Feed => p.feed = on,
        Permission::Likes => p.likes = on,
        Permission::Download => p.download = on,
        Permission::Jobs => p.jobs = on,
    }
}

/// A History entry as a playable track.
pub(crate) fn history_track(e: &HistoryEntry) -> Track {
    Track {
        title: e.title.clone(),
        artists: if e.artists.is_empty() { e.artist.clone().into_iter().collect() } else { e.artists.clone() },
        album: e.album.clone(),
        video_id: e.video_id.clone(),
        cover: e.cover.clone(),
        ..Default::default()
    }
}

/// Height of one Discover shelf (without the gap after it).
pub(crate) fn shelf_height(id: &str) -> f32 {
    if is_rows_shelf(id) { th::SHELF_HEAD + 3.0 * th::QUICK_ROW } else { th::SHELF }
}

/// Where an album, artist or playlist item opens.
pub(crate) fn open_route(t: &Track) -> Option<Route> {
    match t.kind {
        Kind::Album => t.album_id.clone().map(Route::Album),
        Kind::Artist => t.artist_id.clone().map(Route::Artist),
        Kind::Playlist => t.playlist_id.clone().map(Route::Playlist),
        Kind::Song => None,
    }
}

pub(crate) fn download_item(t: &Track) -> Option<DownloadItem> {
    match t.kind {
        Kind::Song => t.video_id.clone().map(DownloadItem::VideoId),
        Kind::Album => t.album_id.clone().map(DownloadItem::AlbumId),
        Kind::Playlist => t.playlist_id.clone().map(DownloadItem::PlaylistId),
        Kind::Artist => None,
    }
}

/// Queue page geometry (list coordinates): "Now playing" label and row, a book's chapters, "Next up" label, then rows.
pub(crate) fn queue_list_top(app: &App) -> f32 {
    let n = app.chapters_listed();
    let chapters = if n > 0 { th::DAY_LABEL + n as f32 * th::ROW } else { 0.0 };
    th::QUEUE_NOW_LABEL + th::ROW + chapters + th::DAY_LABEL
}

/// Top y of queue track `k` (k after the playing one) in list coordinates.
pub(crate) fn queue_row_y(app: &App, k: usize) -> f32 {
    let start = app.queue.current_index().map_or(0, |i| i + 1);
    queue_list_top(app) + (k.saturating_sub(start)) as f32 * th::QUEUE_ROW
}

/// Final index for a dragged row, from the pointer y (rows stay after the playing one,
/// and before the Autoplay rows).
pub(crate) fn queue_drop_index(app: &App, d: Drag) -> Option<usize> {
    let start = app.queue.current_index().map_or(0, |i| i + 1);
    let upcoming = app.manual_upcoming();
    if upcoming == 0 {
        return None;
    }
    let top = d.y - d.grab;
    let slot = ((top - queue_list_top(app)) / th::QUEUE_ROW).round().max(0.0) as usize;
    Some(start + slot.min(upcoming - 1))
}

fn report_frames(frames: &[Instant]) {
    // Same as player/spike: skip the first 30 frames, then avg / p50 / p99 / max.
    let mut d: Vec<f64> = frames.windows(2).skip(30).map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0).collect();
    if d.is_empty() {
        println!("bench: no frames measured");
        return;
    }
    let avg = d.iter().sum::<f64>() / d.len() as f64;
    d.sort_by(|a, b| a.total_cmp(b));
    let p = |q: f64| d[((d.len() - 1) as f64 * q) as usize];
    let over = d.iter().filter(|&&x| x > 2.0 * p(0.5)).count();
    println!(
        "bench: frames {} | avg {:.2} ms ({:.0} fps) | p50 {:.2} | p99 {:.2} | max {:.2} ms | frames over 2x median: {}",
        d.len(),
        avg,
        1000.0 / avg,
        p(0.5),
        p(0.99),
        d[d.len() - 1],
        over
    );
}

pub(crate) async fn sleep(d: Duration) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // iced's `tokio` feature provides the runtime.
        let (tx, rx) = iced::futures::channel::oneshot::channel::<()>();
        std::thread::spawn(move || {
            std::thread::sleep(d);
            let _ = tx.send(());
        });
        let _ = rx.await;
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = d;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// What the app asked the audio backend to do.
    #[derive(Default)]
    pub(crate) struct Calls {
        pub seeks: Vec<f64>,
        pub volumes: Vec<f32>,
        pub loads: usize,
        pub last_load: Option<String>,
        pub has_decoder: bool,
        pub preloads: Vec<String>,
        pub clear_preloads: usize,
        pub pauses: usize,
        pub stops: usize,
        pub speaker: Option<String>,
        pub spatial: bool,
        pub draining: bool,
        pub finished: bool,
        pub paused: bool,
        /// What `error()` answers: the native backend reports a failed load as an error and as finished.
        pub error: Option<String>,
        /// What `position()` answers: above 0 once "audio" is sounding.
        pub pos: f64,
        /// Headphones that went away; the backend pauses by itself.
        pub lost: Option<String>,
        /// The files of books that were loaded and from which second, and the speed asked for last.
        pub books: Vec<(String, f64)>,
        pub speed: Option<f32>,
        pub stream_info: Option<tapedeck_core::audio::StreamInfo>,
        pub beat_level: f32,
        pub tap_enabled: bool,
        pub tap_changes: Vec<bool>,
        pub gapless_next: Option<String>,
    }

    struct FakeAudio(Rc<RefCell<Calls>>);

    impl AudioBackend for FakeAudio {
        fn load(&mut self, url: &str) {
            let mut c = self.0.borrow_mut();
            c.loads += 1;
            c.last_load = Some(url.to_owned());
            c.has_decoder = true;
            c.paused = false;
        }
        fn load_at(&mut self, url: &str, s: f64) {
            let mut c = self.0.borrow_mut();
            c.books.push((url.to_owned(), s));
            (c.pos, c.paused, c.finished, c.error) = (s, false, false, None);
        }
        fn set_speed(&mut self, speed: f32) {
            self.0.borrow_mut().speed = Some(speed);
        }
        fn preload(&mut self, url: &str) {
            self.0.borrow_mut().preloads.push(url.to_owned());
        }
        fn clear_preload(&mut self) {
            self.0.borrow_mut().clear_preloads += 1;
        }
        fn play(&mut self) {
            self.0.borrow_mut().paused = false;
        }
        fn pause(&mut self) {
            let mut c = self.0.borrow_mut();
            c.pauses += 1;
            c.paused = true;
        }
        fn stop(&mut self) {
            let mut c = self.0.borrow_mut();
            c.stops += 1;
            c.has_decoder = false;
            c.paused = true;
        }
        fn seek(&mut self, s: f64) {
            let mut c = self.0.borrow_mut();
            c.seeks.push(s);
            if !c.books.is_empty() {
                c.pos = s; // a song's sound is not there yet
            }
        }
        fn output_devices(&self) -> Vec<String> {
            vec!["MacBook Pro Speakers".into(), "Kitchen (AirPlay)".into()]
        }
        fn output_device(&self) -> Option<String> {
            self.0.borrow().speaker.clone()
        }
        fn set_output_device(&mut self, name: Option<String>) {
            self.0.borrow_mut().speaker = name;
        }
        fn has_spatial(&self) -> bool {
            true
        }
        fn set_spatial(&mut self, on: bool) {
            self.0.borrow_mut().spatial = on;
        }
        fn set_volume(&mut self, v: f32) {
            self.0.borrow_mut().volumes.push(v);
        }
        fn position(&self) -> f64 {
            self.0.borrow().pos
        }
        fn duration(&self) -> Option<f64> {
            Some(200.0)
        }
        fn is_playing(&self) -> bool {
            !self.0.borrow().paused
        }
        fn is_draining(&self) -> bool {
            self.0.borrow().draining
        }
        fn is_finished(&self) -> bool {
            self.0.borrow().finished
        }
        fn error(&self) -> Option<String> {
            self.0.borrow().error.clone()
        }
        fn take_lost_output(&mut self) -> Option<String> {
            self.0.borrow_mut().lost.take()
        }
        fn stream_info(&self) -> Option<tapedeck_core::audio::StreamInfo> {
            self.0.borrow().stream_info.clone()
        }
        fn beat_level(&self) -> f32 {
            self.0.borrow().beat_level
        }
        fn set_tap_enabled(&mut self, on: bool) {
            let mut c = self.0.borrow_mut();
            c.tap_enabled = on;
            c.tap_changes.push(on);
        }
        fn take_gapless_advance(&mut self) -> Option<String> {
            self.0.borrow_mut().gapless_next.take()
        }
    }

    #[derive(Default)]
    struct Store {
        volume: Option<f32>,
        saved: Rc<RefCell<Vec<f32>>>,
        speaker: Rc<RefCell<Option<String>>>,
        tip_shown: Rc<RefCell<bool>>,
        /// The repeat mode saved before this run, and every mode saved during it.
        repeat: Repeat,
        repeat_saved: Rc<RefCell<Vec<Repeat>>>,
        book_speed: Rc<RefCell<Option<f32>>>,
        /// Autoplay was switched off before this run, and every switch saved during it.
        autoplay_off: bool,
        autoplay_saved: Rc<RefCell<Vec<bool>>>,
        low_memory: bool,
        low_memory_saved: Rc<RefCell<Vec<bool>>>,
    }

    impl SessionStore for Store {
        fn load(&self) -> Option<Session> {
            // Nothing listens here; tasks are built but never run in these tests.
            Some(Session { base: "http://127.0.0.1:9".into(), token: "t".into() })
        }
        fn save(&self, _: &Session) {}
        fn clear(&self) {}
        fn volume(&self) -> Option<f32> {
            self.volume
        }
        fn save_volume(&self, v: f32) {
            self.saved.borrow_mut().push(v);
        }
        fn repeat(&self) -> Repeat {
            self.repeat
        }
        fn save_repeat(&self, r: Repeat) {
            self.repeat_saved.borrow_mut().push(r);
        }
        fn autoplay(&self) -> bool {
            !self.autoplay_off
        }
        fn save_autoplay(&self, on: bool) {
            self.autoplay_saved.borrow_mut().push(on);
        }
        fn output_device(&self) -> Option<String> {
            self.speaker.borrow().clone()
        }
        fn save_output_device(&self, name: Option<&str>) {
            *self.speaker.borrow_mut() = name.map(str::to_owned);
        }
        fn book_speed(&self) -> Option<f32> {
            *self.book_speed.borrow()
        }
        fn save_book_speed(&self, r: f32) {
            *self.book_speed.borrow_mut() = Some(r);
        }
        fn shortcuts_shown(&self) -> bool {
            *self.tip_shown.borrow()
        }
        fn save_shortcuts_shown(&self) {
            *self.tip_shown.borrow_mut() = true;
        }
        fn low_memory(&self) -> bool {
            self.low_memory
        }
        fn save_low_memory(&self, on: bool) {
            self.low_memory_saved.borrow_mut().push(on);
        }
    }

    fn test_app() -> (App, Rc<RefCell<Calls>>) {
        test_app_with(Store::default())
    }

    fn test_app_with(store: Store) -> (App, Rc<RefCell<Calls>>) {
        // The app's own fonts, as the desktop app loads them at start: without them text is measured in whatever
        // the system falls back to, which is wider on Windows and turns the 1440 search field compact.
        static FONTS: std::sync::Once = std::sync::Once::new();
        FONTS.call_once(|| {
            let mut fs = iced::advanced::graphics::text::font_system().write().unwrap_or_else(|e| e.into_inner());
            for f in th::FONTS {
                fs.load_font(std::borrow::Cow::Borrowed(f));
            }
        });
        let calls = Rc::new(RefCell::new(Calls::default()));
        let (app, _) = App::new("http://127.0.0.1:9", Box::new(store), Box::new(FakeAudio(calls.clone())));
        (app, calls)
    }

    fn song(id: &str, cover: &str) -> Track {
        Track { title: id.into(), video_id: Some(id.into()), cover: Some(cover.into()), ..Default::default() }
    }

    fn press(c: &str, m: Modifiers) -> Message {
        Message::Key(
            keyboard::Event::KeyPressed {
                key: K::Character(c.into()),
                modified_key: K::Character(c.into()),
                physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
                location: keyboard::Location::Standard,
                modifiers: m,
                text: None,
                repeat: false,
            },
            false,
        )
    }

    #[test]
    fn host_commands_use_audio_without_detaching_and_manual_controls_take_over() {
        for action in [Message::Next, Message::Prev, Message::TogglePlay, Message::SearchInput("new".into()),
            Message::Seek(9.), Message::LeaveFollow, Message::PlayList(vec![song("my choice", "c")], 0)] {
            let (mut app, calls) = test_app();
            app.following = Some("host".into());
            let _ = app.handoff(Some(song("dQw4w9WgXcQ", "c")), Some(42.), true);
            assert_eq!(app.current_track().unwrap().title, "dQw4w9WgXcQ");
            assert_eq!(calls.borrow().loads, 1);
            assert!(calls.borrow().paused);
            let _ = app.handoff(None, None, false);
            assert!(!calls.borrow().paused);
            assert_eq!(calls.borrow().seeks, [42.]);
            assert!(app.following.is_some());
            let _ = app.update(action);
            assert!(app.following.is_none());
        }
    }

    #[test]
    fn picked_speaker_is_used_and_remembered() {
        let store = Store::default();
        let saved = store.speaker.clone();
        *saved.borrow_mut() = Some("Kitchen (AirPlay)".into());
        let (mut app, calls) = test_app_with(store);
        // The saved speaker is asked for at start.
        assert_eq!(calls.borrow().speaker.as_deref(), Some("Kitchen (AirPlay)"));
        let _ = app.update(Message::SpeakerMenu(true));
        assert_eq!(app.speakers.as_ref().map(Vec::len), Some(2));
        let _ = app.update(Message::PickSpeaker(None));
        assert!(app.speakers.is_none(), "picking closes the menu");
        assert_eq!(calls.borrow().speaker, None);
        assert_eq!(*saved.borrow(), None);
        let _ = app.update(Message::PickSpeaker(Some("MacBook Pro Speakers".into())));
        assert_eq!(saved.borrow().as_deref(), Some("MacBook Pro Speakers"));
    }

    #[test]
    fn sleep_timer_fades_then_pauses_and_puts_the_volume_back() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c"), song("v2", "c")], 0));
        let _ = app.update(Message::Volume(0.8));
        let _ = app.update(Message::SleepTimer(Some(Sleep::Minutes(15))));
        assert!(app.sleep.is_some());
        // Five seconds left: half the volume.
        app.sleep = Some(Timer::At(SystemTime::now() + Duration::from_secs(5)));
        let _ = app.update(Message::Tick(Instant::now()));
        let v = *calls.borrow().volumes.last().unwrap();
        assert!((v - 0.4).abs() < 0.03, "{v}");
        assert_eq!(calls.borrow().pauses, 0);
        // Time is up.
        app.sleep = Some(Timer::At(SystemTime::now() - Duration::from_millis(1)));
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().pauses, 1);
        assert_eq!(*calls.borrow().volumes.last().unwrap(), 0.8);
        assert!(app.sleep.is_none());
        // Turned off before it ran out: nothing pauses, the volume is as set.
        let _ = app.update(Message::SleepTimer(Some(Sleep::Minutes(30))));
        let _ = app.update(Message::SleepTimer(None));
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().pauses, 1);
    }

    /// Its end is the end of listening along too, or the friend's next song would play to someone asleep.
    #[test]
    fn the_sleep_timer_ends_listening_along() {
        for timer in [Timer::EndOfSong, Timer::At(SystemTime::now())] {
            let (mut app, calls) = test_app();
            app.following = Some("host".into());
            let _ = app.handoff(Some(song("v1", "c")), Some(42.0), false);
            calls.borrow_mut().pos = 42.0;
            let _ = app.update(Message::Tick(Instant::now()));
            assert!(app.following.is_some() && app.audio.is_playing());
            app.sleep = Some(timer);
            calls.borrow_mut().finished = timer == Timer::EndOfSong;
            let _ = app.update(Message::Tick(Instant::now()));
            assert!(!app.audio.is_playing() && app.sleep.is_none());
            assert!(app.following.is_none(), "{timer:?}: the friend goes on moving this player");
        }
    }

    fn lyrics_of(synced: bool) -> Lyrics {
        Lyrics { source: "lrclib".into(), synced, lines: vec![tapedeck_core::LyricLine { t: synced.then_some(1.0), text: "la".into() }] }
    }

    /// The server does not keep untimed lyrics when a source failed, so a second ask can find timed ones.
    /// Untimed lyrics are asked for once more after a wait; timed ones are not; answers and waits for a
    /// song that is no longer the lyrics' song change nothing.
    #[test]
    fn untimed_lyrics_are_asked_for_once_more() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c"), song("v2", "c")], 0));
        let _ = app.update(Message::Go(Route::NowPlaying));
        assert!(matches!(&app.lyrics, Some((v, Load::Loading)) if v == "v1"));
        // Untimed: a wait before the second ask is scheduled.
        assert!(app.update(Message::LyricsLoaded("v1".into(), Ok(Some(lyrics_of(false))))).units() > 0);
        // The wait is over: one more ask, and the plain lyrics stay on screen meanwhile.
        assert!(app.update(Message::LyricsRetry("v1".into())).units() > 0);
        assert!(app.lyrics_retried.contains("v1"));
        assert!(matches!(&app.lyrics, Some((_, Load::Ready(Some(l)))) if !l.synced));
        // Untimed again: no third ask, by a wait or by the timer firing twice.
        assert_eq!(app.update(Message::LyricsLoaded("v1".into(), Ok(Some(lyrics_of(false))))).units(), 0);
        assert_eq!(app.update(Message::LyricsRetry("v1".into())).units(), 0);
        // A second ask that fails keeps the plain lyrics instead of "No lyrics".
        let _ = app.update(Message::LyricsLoaded("v1".into(), Err("timeout".into())));
        assert!(matches!(&app.lyrics, Some((_, Load::Ready(Some(_))))));

        // Next song, timed lyrics: nothing more is asked.
        let _ = app.update(Message::Next);
        assert!(matches!(&app.lyrics, Some((v, Load::Loading)) if v == "v2"));
        // A late answer for the previous song is dropped.
        let _ = app.update(Message::LyricsLoaded("v1".into(), Ok(Some(lyrics_of(true)))));
        assert!(matches!(&app.lyrics, Some((v, Load::Loading)) if v == "v2"));
        assert_eq!(app.update(Message::LyricsLoaded("v2".into(), Ok(Some(lyrics_of(true))))).units(), 0);
        assert_eq!(app.update(Message::LyricsRetry("v2".into())).units(), 0);
        assert!(!app.lyrics_retried.contains("v2"));

        // Untimed, then another song starts before the wait is over: the old wait asks nothing.
        let _ = app.update(Message::PlayList(vec![song("v3", "c")], 0));
        assert!(app.update(Message::LyricsLoaded("v3".into(), Ok(Some(lyrics_of(false))))).units() > 0);
        let _ = app.update(Message::PlayList(vec![song("v4", "c")], 0));
        assert_eq!(app.update(Message::LyricsRetry("v3".into())).units(), 0);
        assert!(!app.lyrics_retried.contains("v3"));
        assert!(matches!(&app.lyrics, Some((v, Load::Loading)) if v == "v4"));
    }

    /// Reopening Now Playing before the wait is over asks then; the wait ending later asks nothing more.
    #[test]
    fn untimed_answer_never_replaces_timed_lyrics() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        let _ = app.update(Message::Go(Route::NowPlaying));
        // The retry found timed lyrics; a late untimed answer from an earlier ask for the same song arrives after.
        let _ = app.update(Message::LyricsLoaded("v1".into(), Ok(Some(lyrics_of(true)))));
        let _ = app.update(Message::LyricsLoaded("v1".into(), Ok(Some(lyrics_of(false)))));
        assert!(matches!(&app.lyrics, Some((_, Load::Ready(Some(l)))) if l.synced));
        // Timed lyrics still replace untimed ones.
        let (mut app, _) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        let _ = app.update(Message::Go(Route::NowPlaying));
        let _ = app.update(Message::LyricsLoaded("v1".into(), Ok(Some(lyrics_of(false)))));
        let _ = app.update(Message::LyricsLoaded("v1".into(), Ok(Some(lyrics_of(true)))));
        assert!(matches!(&app.lyrics, Some((_, Load::Ready(Some(l)))) if l.synced));
    }

    #[test]
    fn reopening_now_playing_asks_for_failed_lyrics_once() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        let _ = app.update(Message::Go(Route::NowPlaying));
        let _ = app.update(Message::LyricsLoaded("v1".into(), Err("LRCLIB down".into())));
        let _ = app.update(Message::Back);
        assert!(app.lyrics_retried.is_empty());
        let _ = app.update(Message::Go(Route::NowPlaying));
        assert!(app.lyrics_retried.contains("v1"));
        assert!(matches!(&app.lyrics, Some((v, Load::Failed(_))) if v == "v1"));
        assert_eq!(app.update(Message::LyricsRetry("v1".into())).units(), 0);
        // The second answer is timed: it replaces the failure.
        let _ = app.update(Message::LyricsLoaded("v1".into(), Ok(Some(lyrics_of(true)))));
        assert!(matches!(&app.lyrics, Some((_, Load::Ready(Some(l)))) if l.synced));
        // Closing and opening again asks nothing.
        let _ = app.update(Message::Back);
        let _ = app.update(Message::Go(Route::NowPlaying));
        assert!(matches!(&app.lyrics, Some((_, Load::Ready(Some(l)))) if l.synced));
    }

    /// "Sleep at the end of this song" on the last song: when it ends, nothing else starts. Autoplay is not
    /// fetched (its answer would start playing), and no next song is loaded, until Play.
    #[test]
    fn end_of_song_sleep_is_not_woken_by_autoplay() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        let loads = calls.borrow().loads;
        let _ = app.update(Message::SleepTimer(Some(Sleep::EndOfSong)));
        calls.borrow_mut().finished = true;
        for _ in 0..3 {
            let _ = app.update(Message::Tick(Instant::now()));
        }
        assert!(calls.borrow().paused);
        assert!(app.sleep.is_none());
        // Autoplay's answer (to the prefetch made when the song started) lands while asleep: it must only
        // queue its songs, not start one.
        let g = app.queue.generation();
        let _ = app.update(Message::AutoplayLoaded(0, g, Ok(vec![song("auto1", "c"), song("auto2", "c")])));
        assert_eq!(calls.borrow().loads, loads, "a song started while asleep");
        assert!(calls.borrow().paused);
        // Play goes on to the next song.
        calls.borrow_mut().finished = false;
        let _ = app.update(Message::TogglePlay);
        assert_eq!(calls.borrow().loads, loads + 1);
        assert!(!calls.borrow().paused);
    }

    /// The same when Autoplay was not asked yet, as after Clear queue: Play asks it and goes on to its pick, also on the page of
    /// the list. The song starts again only when no pick came.
    #[test]
    fn play_after_a_sleep_on_the_last_song_asks_autoplay() {
        for (button, found) in [(Message::TogglePlay, true), (Message::PagePlay, true), (Message::TogglePlay, false)] {
            let (mut app, calls) = test_app();
            let _ = app.update(Message::Go(Route::Album("MPREa".into())));
            let _ = app.update(Message::AlbumLoaded(0, Ok(album())));
            let _ = app.update(Message::PagePlay);
            let _ = app.update(Message::QueueClear);
            let _ = app.update(Message::SleepTimer(Some(Sleep::EndOfSong)));
            play_to_the_end(&mut app, &calls);
            assert!(calls.borrow().paused && !app.queue.is_fetching());
            let loads = calls.borrow().loads;
            let _ = app.update(button.clone());
            assert!(calls.borrow().loads == loads && app.queue.is_fetching(), "{button:?} did not ask Autoplay");
            let g = app.queue.generation();
            let answer = if found { Ok(vec![song("auto1", "c")]) } else { Err("server said 502".into()) };
            let _ = app.update(Message::AutoplayLoaded(0, g, answer));
            if !found {
                assert!(calls.borrow().paused);
                let _ = app.update(button.clone());
            }
            assert_eq!((calls.borrow().loads, app.queue.current_index()), (loads + 1, Some(usize::from(found))), "{button:?}");
            assert!(!calls.borrow().paused);
        }
    }

    /// A Library, Likes, History or Profile answer asked for before Sign Out lands after it: it belongs to the
    /// account that left and must not show (or be cached) for whoever signs in next.
    #[test]
    fn answers_from_before_sign_out_are_dropped() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::SignOut);
        let _ = app.update(Message::LibraryLoaded(0, Ok(vec![song("old1", "c")])));
        let _ = app.update(Message::LikesLoaded(0, Ok(vec![song("old2", "c")])));
        let _ = app.update(Message::HistoryLoaded(0, Ok(Vec::new())));
        let _ = app.update(Message::ProfileLoaded(0, Ok(profile())));
        assert!(matches!(app.library, Load::Idle), "the last account's library");
        assert!(matches!(app.likes, Load::Idle), "the last account's likes");
        assert!(matches!(app.history_list, Load::Idle), "the last account's history");
        assert!(matches!(app.profile, Load::Idle), "the last account's profile");
    }

    /// The server counts a song on by itself until it ends. Signing out in the middle of one says that it stopped, while the
    /// session still works, or friends see an hour's mix for the whole hour.
    #[test]
    fn signing_out_takes_the_song_down_for_friends() {
        for shared in [true, false] {
            let (mut app, _) = test_app();
            let (client, asked) = answering("200 OK", serde_json::json!({}));
            app.client = client;
            let sharing = tapedeck_core::Sharing { server: true, backrooms: false };
            let _ = app.update(so(crate::social::Msg::Friends(Ok(tapedeck_core::Friends { sharing, ..Default::default() }))));
            let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
            let _ = app.update(Message::Tick(Instant::now()));
            if !shared {
                let _ = app.update(so(crate::social::Msg::ShareListening(false)));
            }
            let _ = run(app.update(Message::SignOut), 1);
            let sent = asked.lock().unwrap().clone();
            let lines: Vec<&str> = sent.iter().map(|(line, _)| line.as_str()).collect();
            if !shared {
                assert_eq!(lines, ["POST /api/logout"], "sharing was turned off in the middle of the song");
                continue;
            }
            assert_eq!(lines, ["POST /api/social/now", "POST /api/logout"]);
            let now = &sent[0].1["now"];
            assert!(now["video_id"] == "v1" && now["paused"] == true, "{now}");
        }
    }

    /// The Mac app's setup signs in to its own server, which may sit on 4541 to 4560 when 4540 was taken.
    /// Signing out must leave that address in the login form, not the address the app opened with.
    #[test]
    fn sign_out_keeps_the_address_the_session_used() {
        let (mut app, _) = test_app();
        let s = Session { base: "http://127.0.0.1:4541".into(), token: "owner".into() };
        let _ = app.update(Message::LoginDone(Ok(s)));
        let _ = app.update(Message::SignOut);
        assert_eq!(app.login.0, "http://127.0.0.1:4541");
        assert_eq!(app.client.url("api/health", &[]).port(), Some(4541));
    }

    /// Headphones went away and the backend paused: the app stays paused (a room it follows can't start it on the
    /// speakers, nor can Autoplay's picks) and says why.
    #[test]
    fn headphones_going_away_count_as_a_pause() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        app.following = Some("host".into());
        {
            let mut c = calls.borrow_mut();
            (c.paused, c.lost, c.pos) = (true, Some("AirPods Pro".into()), 5.0);
        }
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(app.following.is_none());
        assert!(!app.audio_playing());
        assert_eq!(app.toast.as_ref().map(|(_, t, _)| t.as_str()), Some("Paused: AirPods Pro disconnected"));
    }

    /// Review: the jam's answer lands between the headphones going and the next look at them.
    #[test]
    fn a_song_started_after_the_headphones_went_is_paused_again() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        calls.borrow_mut().lost = Some("AirPods Pro".into());
        assert!(app.audio.is_playing());
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(!app.audio.is_playing());
    }

    /// Review: one AirPod out pauses this app, not the jam. Choosing a song or pressing Play brings the sound back.
    #[test]
    fn a_pause_from_the_system_stays_out_of_the_jam() {
        use crate::social::Msg as So;
        let (mut app, _) = test_app();
        let _ = app.update(so(So::Entered(false, Ok(jam_state(1, 0, false, 1_000.0)))));
        assert_eq!(app.update(Message::Pause).units(), 0, "nothing is sent to the others");
        assert!(!app.audio.is_playing());
        assert_eq!(app.update(Message::Seek(0.0)).units(), 0, "nor does a jump made while away");
        let _ = app.update(so(So::Polled("jam-1".into(), Ok(jam_state(2, 1, false, 1_000.0)))));
        assert!(!app.audio.is_playing());
        assert!(app.update(Message::PlayList(vec![song("z", "c")], 0)).units() > 0);
        let _ = app.update(so(So::Acted(Ok(jam_state(3, 2, false, 0.0)))));
        assert!(app.audio.is_playing(), "a song chosen here is heard here");
    }

    /// The host keeps what plays to themselves. Pause is still this listener's own: it stops the music here, and Play
    /// joins the others again.
    #[test]
    fn a_guest_without_control_can_pause_their_own_speaker() {
        use crate::social::Msg as So;
        let (mut app, _) = test_app();
        let state = |rev, index, paused| tapedeck_core::JamState { can_control: false, guest_control: false, ..jam_state(rev, index, paused, 1_000.0) };
        let _ = app.update(so(So::Entered(false, Ok(state(1, 0, false)))));
        assert!(app.audio.is_playing());
        assert_eq!(app.update(Message::TogglePlay).units(), 0, "the server would only refuse it");
        assert!(!app.audio.is_playing(), "Pause stops the music here");
        let _ = app.update(so(So::Polled("jam-1".into(), Ok(state(2, 1, false)))));
        assert!(!app.audio.is_playing(), "the next song stays quiet too");
        let _ = app.update(Message::TogglePlay);
        assert!(app.audio.is_playing(), "Play joins the others again");
        // Paused for everyone: only the server can say why Play does nothing.
        let _ = app.update(so(So::Polled("jam-1".into(), Ok(state(3, 1, true)))));
        assert!(app.update(Message::TogglePlay).units() > 0);
    }

    /// Pause in a jam while the server can't be reached: this computer goes quiet all the same, and Play joins the others again.
    #[test]
    fn pause_in_a_jam_needs_no_answer_from_the_server() {
        use crate::social::Msg as So;
        for role in ["host", "guest"] {
            let (mut app, _) = test_app(); // nothing listens at its address
            let state = |rev, index, paused| tapedeck_core::JamState { role: role.into(), ..jam_state(rev, index, paused, 1_000.0) };
            let _ = app.update(so(So::Entered(role == "host", Ok(state(1, 0, false)))));
            let asks = app.update(Message::TogglePlay);
            assert!(!app.audio.is_playing(), "{role}: Pause was pressed and the music plays on");
            app.toast = None;
            refused(&mut app, asks);
            assert!(app.toast.is_some(), "{role}: nobody says why the others play on");
            let _ = app.update(so(So::Polled("jam-1".into(), Ok(state(2, 1, false)))));
            assert!(!app.audio.is_playing(), "{role}: the next song started by itself");
            assert_eq!(app.update(Message::Seek(0.0)).units(), 0, "{role}: a jump made while away moved the others");
            assert_eq!(app.update(Message::TogglePlay).units(), 0);
            assert!(app.audio.is_playing(), "{role}: Play joins the others again");
            // With an answer it is paused for everyone, and goes on for everyone.
            assert!(app.update(Message::TogglePlay).units() > 0);
            let _ = app.update(so(So::Paused(Ok(state(3, 1, true)))));
            assert!(!app.audio.is_playing());
            let _ = app.update(so(So::Polled("jam-1".into(), Ok(state(4, 1, false)))));
            assert!(app.audio.is_playing(), "{role}: someone else pressed Play");
        }
    }

    /// A jam on a friend's server: the answer to Pause is the jam as last heard, still playing. Their word that it is paused comes
    /// later, or never when their computer sleeps. It is quiet here from the press on.
    #[test]
    fn pause_in_a_friends_jam_does_not_start_the_music_again() {
        use crate::social::Msg as So;
        let (mut app, _) = test_app();
        let _ = app.update(so(So::Entered(false, Ok(jam_state(1, 0, false, 1_000.0)))));
        assert!(app.update(Message::TogglePlay).units() > 0);
        let _ = app.update(so(So::Paused(Ok(jam_state(1, 0, false, 1_000.0)))));
        assert!(!app.audio.is_playing(), "the answer started the music again");
        let _ = app.update(so(So::Polled("jam-1".into(), Ok(jam_state(2, 0, true, 1_000.0)))));
        assert!(!app.audio.is_playing());
        let _ = app.update(so(So::Polled("jam-1".into(), Ok(jam_state(3, 0, false, 1_000.0)))));
        assert!(app.audio.is_playing(), "someone else pressed Play");
    }

    /// Until the jam is known to be paused, the seek bar and Play still mean everyone: kept here, the pause would undo them.
    #[test]
    fn buttons_pressed_right_after_pause_in_a_jam_reach_the_others() {
        let told = [Message::Seek(30.0), Message::TogglePlay].map(|m| {
            let (mut app, _) = test_app();
            let _ = app.update(so(crate::social::Msg::Entered(false, Ok(jam_state(1, 0, false, 1_000.0)))));
            let _ = app.update(Message::TogglePlay);
            app.update(m).units() > 0
        });
        assert_eq!(told, [true, true], "seek, play");
    }

    #[test]
    fn a_picture_too_large_is_never_read() {
        let p = std::env::temp_dir().join(format!("tapedeck-large-{}", std::process::id()));
        std::fs::File::create(&p).unwrap().set_len(AVATAR_MAX as u64 + 1).unwrap();
        assert!(read_picture(&p).unwrap_err().contains("10 MB"));
        std::fs::File::create(&p).unwrap().set_len(3).unwrap();
        assert_eq!(read_picture(&p).unwrap().len(), 3);
        std::fs::remove_file(&p).unwrap();
    }

    /// In a jam the shared clock runs on without this listener: it must not start the song again on the speakers.
    #[test]
    fn headphones_going_away_in_a_jam_keep_this_app_quiet() {
        use crate::social::Msg as So;
        let (mut app, calls) = test_app();
        let _ = app.update(so(So::Entered(false, Ok(jam_state(1, 0, false, 1_000.0)))));
        assert!(app.audio.is_playing());
        {
            let mut c = calls.borrow_mut();
            (c.paused, c.lost, c.pos) = (true, Some("AirPods Pro".into()), 5.0);
        }
        let _ = app.update(Message::Tick(Instant::now()));
        let _ = app.update(so(So::Polled("jam-1".into(), Ok(jam_state(2, 1, false, 1_000.0)))));
        assert!(!app.audio.is_playing(), "the next song stays quiet too");
        let _ = app.update(Message::TogglePlay);
        assert!(app.audio.is_playing(), "Play joins the others again");
    }

    /// Next on the last song asks Autoplay and plays its first pick when it lands. Pause before then wins.
    #[test]
    fn pause_while_autoplay_is_fetching_keeps_the_pick_from_starting() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        let _ = app.update(Message::Next);
        let loads = calls.borrow().loads;
        let _ = app.update(Message::TogglePlay);
        assert!(calls.borrow().paused);
        let g = app.queue.generation();
        let _ = app.update(Message::AutoplayLoaded(0, g, Ok(vec![song("auto1", "c")])));
        assert_eq!(calls.borrow().loads, loads, "a song started after Pause");
        assert!(calls.borrow().paused);
        assert_eq!(app.queue.tracks().len(), 2, "the pick is still queued");
    }

    #[test]
    fn handoff_pause_cancels_pending_autoplay_play() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        let _ = app.update(Message::Next);
        let loads = calls.borrow().loads;
        let _ = app.handoff(None, None, true);
        assert!(calls.borrow().paused);
        let g = app.queue.generation();
        let _ = app.update(Message::AutoplayLoaded(0, g, Ok(vec![song("auto1", "c")])));
        assert_eq!(calls.borrow().loads, loads, "handoff pause must stop Autoplay pick from starting");
        assert!(calls.borrow().paused);
    }

    /// The song plays to its end. The native backend says "finished" from there until the next load or seek, also while
    /// paused.
    fn play_to_the_end(app: &mut App, calls: &Rc<RefCell<Calls>>) {
        calls.borrow_mut().pos = 199.0;
        let _ = app.update(Message::Tick(Instant::now()));
        calls.borrow_mut().finished = true;
        let _ = app.update(Message::Tick(Instant::now()));
    }

    /// The last song ended and Autoplay is still looking. Pause, or headphones taken off, wins: the pick waits for Play.
    #[test]
    fn a_pause_after_the_last_song_ended_keeps_autoplays_pick_from_starting() {
        for lost in [false, true] {
            let (mut app, calls) = test_app();
            let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
            play_to_the_end(&mut app, &calls);
            assert!(app.queue.is_fetching());
            if lost {
                let mut c = calls.borrow_mut();
                (c.paused, c.lost) = (true, Some("AirPods Pro".into()));
            } else {
                let _ = app.update(Message::Pause);
            }
            // The poll goes on while paused (the first one is where the app hears of the headphones).
            for _ in 0..2 {
                let _ = app.update(Message::Tick(Instant::now()));
            }
            let loads = calls.borrow().loads;
            let g = app.queue.generation();
            let _ = app.update(Message::AutoplayLoaded(0, g, Ok(vec![song("auto1", "c")])));
            let _ = app.update(Message::Tick(Instant::now()));
            assert_eq!(calls.borrow().loads, loads, "a song started while paused (headphones lost: {lost})");
            assert!(calls.borrow().paused);
            assert_eq!(app.queue.tracks().len(), 2, "the pick is still queued");
            let _ = app.update(Message::TogglePlay);
            let _ = app.update(Message::Tick(Instant::now()));
            assert_eq!((app.queue.current_index(), calls.borrow().loads), (Some(1), loads + 1), "Play goes on to it");
            assert!(!calls.borrow().paused);
        }
    }

    /// Autoplay could not be reached at the end of the queue: the app stops, and asks no more until somebody presses
    /// something. Music starting hours later, when the server is back, is nobody's wish.
    #[test]
    fn a_failed_autoplay_at_the_end_is_not_asked_again_by_itself() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        let g = app.queue.generation();
        let _ = app.update(Message::AutoplayLoaded(0, g, Err("server said 502".into())));
        play_to_the_end(&mut app, &calls);
        assert!(app.queue.is_fetching(), "the end of the queue asks once more");
        let _ = app.update(Message::AutoplayLoaded(0, g, Err("server said 502".into())));
        assert!(calls.borrow().paused, "nothing to play: paused");
        for _ in 0..3 {
            let _ = app.update(Message::Tick(Instant::now()));
            assert!(!app.queue.is_fetching(), "asked Autoplay again although nobody pressed anything");
        }
    }

    /// The queue ended and the app is paused: adding a song or switching Repeat on starts nothing.
    #[test]
    fn an_ended_queue_starts_again_only_with_play() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::Autoplay(false));
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        play_to_the_end(&mut app, &calls);
        assert!(calls.borrow().paused);
        let loads = calls.borrow().loads;
        for m in [Message::Enqueue(song("v2", "c"), false), Message::CycleRepeat] {
            let _ = app.update(m.clone());
            let _ = app.update(Message::Tick(Instant::now()));
            assert_eq!(calls.borrow().loads, loads, "{m:?} started a song");
            assert!(calls.borrow().paused);
        }
        let _ = app.update(Message::TogglePlay);
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!((app.queue.current_index(), calls.borrow().loads), (Some(1), loads + 1), "Play goes on to the added song");
    }

    /// The queue ended with nothing to follow. Play starts the last song again; the button of the album or the mix that
    /// ended starts all of it again.
    #[test]
    fn play_works_again_after_the_queue_ended() {
        for (button, want) in [(Message::TogglePlay, 19), (Message::PagePlay, 0), (Message::PlayMixCard(1), 0)] {
            let (mut app, calls) = test_app();
            let _ = app.update(Message::Autoplay(false));
            if let Message::PlayMixCard(_) = button {
                let _ = app.update(Message::FeedLoaded(0, 1, Ok(feed())));
                let _ = app.update(button.clone());
            } else {
                let _ = app.update(Message::Go(Route::Album("MPREa".into())));
                let _ = app.update(Message::AlbumLoaded(0, Ok(album())));
                let _ = app.update(Message::PagePlay);
            }
            let _ = app.update(Message::QueueJump(app.queue.tracks().len() - 1));
            play_to_the_end(&mut app, &calls);
            assert!(calls.borrow().paused, "the queue ended");
            let loads = calls.borrow().loads;
            let _ = app.update(button.clone());
            assert_eq!((calls.borrow().loads, app.queue.current_index()), (loads + 1, Some(want)), "{button:?}");
            assert!(!calls.borrow().paused);
        }
        // Autoplay is on, but its lookups failed: the same, and it is asked again for what comes after.
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        play_to_the_end(&mut app, &calls);
        let g = app.queue.generation();
        let _ = app.update(Message::AutoplayLoaded(0, g, Err("server said 502".into())));
        assert!(calls.borrow().paused);
        let loads = calls.borrow().loads;
        let _ = app.update(Message::TogglePlay);
        assert_eq!((calls.borrow().loads, calls.borrow().paused), (loads + 1, false));
        assert!(app.queue.is_fetching());
        // The sleep timer stopped at the end of the last song. A change of speaker meanwhile makes the backend say
        // "not finished" again; the song is over all the same.
        let (mut app, calls) = test_app();
        let _ = app.update(Message::Autoplay(false));
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        let _ = app.update(Message::SleepTimer(Some(Sleep::EndOfSong)));
        play_to_the_end(&mut app, &calls);
        calls.borrow_mut().finished = false;
        let loads = calls.borrow().loads;
        let _ = app.update(Message::TogglePlay);
        assert_eq!((calls.borrow().loads, calls.borrow().paused), (loads + 1, false));
    }

    #[test]
    fn privacy_keeps_ready_state_on_transient_error_and_drops_stale_session() {
        let (mut app, _) = test_app();
        let perms = Permissions { library: true, feed: false, likes: true, download: false, jobs: true, undo: "own".into() };
        let rule = PrivateRule { id: 1, kind: "song".into(), key: "k1".into(), r#ref: None, label: Some("secret".into()), created: None };
        let _ = app.update(Message::PermissionsLoaded(0, Ok(perms.clone())));
        let _ = app.update(Message::RulesLoaded(0, Ok(vec![rule.clone()])));
        let _ = app.update(Message::PermissionsLoaded(0, Err("502 Bad Gateway".into())));
        let _ = app.update(Message::RulesLoaded(0, Err("502 Bad Gateway".into())));
        assert!(matches!(app.permissions, Load::Ready(_)), "a failed refresh must not blank permissions");
        assert!(matches!(app.rules, Load::Ready(_)), "a failed refresh must not blank privacy rules");
        let _ = app.update(Message::SignOut);
        let _ = app.update(Message::PermissionsLoaded(0, Ok(perms)));
        let _ = app.update(Message::RulesLoaded(0, Ok(vec![rule])));
        assert!(matches!(app.permissions, Load::Idle), "old account's permissions must be dropped");
        assert!(matches!(app.rules, Load::Idle), "old account's privacy rules must be dropped");
    }

    #[test]
    fn sign_out_invalidates_search_radio_links_playlists_and_autoplay() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::SearchInput("tame".into()));
        let search_seq = app.search_seq;
        let _ = app.update(Message::PlayList(vec![song("a1", "c")], 0));
        let (old_gen, asked) = (app.queue.generation(), app.play_seq);
        let _ = app.update(Message::SignOut);
        let _ = app.update(Message::SearchDone(search_seq, Ok(SearchAll { songs: vec![song("s1", "c")], ..Default::default() })));
        assert!(matches!(app.search, Load::Idle), "search from before SignOut must be dropped");
        let _ = app.update(Message::RadioLoaded(asked, Ok(vec![song("r1", "c")])));
        assert!(app.queue.current().is_none(), "radio from before SignOut must not start playing");
        let _ = app.update(Message::LinkTrack(asked, Ok(song("l1", "c"))));
        assert!(app.queue.current().is_none(), "link track from before SignOut must not start playing");
        let _ = app.update(Message::OpenNewPlaylist(0, "td-9".into(), None));
        assert_eq!(app.route, Route::Login, "new playlist from before SignOut must not leave Login");
        let _ = app.update(Message::Imported(0, LINK.into(), None, Ok(started("td-1", 5, false))));
        assert_eq!(app.route, Route::Login, "import from before SignOut must not leave Login");
        assert!(app.imports.is_empty(), "import from before SignOut must not stay cached");
        // Another account signs in and plays a song: Queue::default() restarted generation at 0 -> 1.
        let s = Session { base: "http://127.0.0.1:4540".into(), token: "acct-b".into() };
        let _ = app.update(Message::LoginDone(Ok(s)));
        let _ = app.update(Message::PlayList(vec![song("b1", "c")], 0));
        assert_eq!(app.queue.generation(), old_gen, "queue generation collided across sessions");
        let _ = app.update(Message::AutoplayLoaded(0, old_gen, Ok(vec![song("a_pick", "c")])));
        assert_eq!(app.queue.tracks().len(), 1, "previous session's Autoplay pick must not enter the new queue");
    }

    /// A radio takes seconds to come and nothing says it is on its way. What is played or paused meanwhile is the newer
    /// choice, and of two radios the last one. Searching and seeking choose nothing: the radio still comes.
    #[test]
    fn a_late_radio_does_not_replace_what_was_chosen_since() {
        use crate::social::Msg as So;
        let now = |app: &App| app.queue.current().and_then(|t| t.video_id.clone()).unwrap_or_default();
        let ask = |app: &mut App| {
            let _ = app.update(Message::Radio("a".into()));
            app.play_seq
        };
        let radio = |app: &mut App, asked| app.update(Message::RadioLoaded(asked, Ok(vec![song("r1", "c"), song("r2", "c")]))).units();
        for (choice, plays, paused) in [
            (Message::PlayList(vec![song("x", "c")], 0), "x", false),
            (Message::QueueJump(1), "b", false),
            (Message::TogglePlay, "a", true),
            (Message::Pause, "a", true),
        ] {
            let (mut app, calls) = test_app();
            let _ = app.update(Message::PlayList(vec![song("a", "c"), song("b", "c")], 0));
            let asked = ask(&mut app);
            let _ = app.update(choice);
            radio(&mut app, asked);
            assert_eq!((now(&app).as_str(), calls.borrow().paused), (plays, paused));
        }
        // With nothing playing, "Play next" and "Add to queue" start the song. So does a link from the Backrooms.
        let starts: [fn(&mut App) -> Task<Message>; 3] = [
            |app| app.update(Message::Enqueue(song("x", "c"), true)),
            |app| app.update(Message::Enqueue(song("x", "c"), false)),
            |app| app.handoff(Some(song("x", "c")), None, false),
        ];
        let heard = starts.map(|start| {
            let (mut app, _) = test_app();
            let asked = ask(&mut app);
            let _ = start(&mut app);
            radio(&mut app, asked);
            now(&app)
        });
        assert_eq!(heard, ["x", "x", "x"]);
        let (mut app, _) = test_app();
        let (first, last) = (ask(&mut app), ask(&mut app));
        radio(&mut app, first);
        assert_eq!(now(&app), "", "not the one asked for before");
        let _ = app.update(Message::SearchInput("tame".into()));
        let _ = app.update(Message::Seek(9.0));
        radio(&mut app, last);
        assert_eq!(now(&app), "r1");
        // A jam joined meanwhile: everyone in it would hear the radio. One asked for in the jam is for them, until a pause.
        let asked = ask(&mut app);
        let _ = app.update(so(So::Entered(false, Ok(jam_state(1, 0, false, 1_000.0)))));
        assert_eq!(radio(&mut app, asked), 0);
        let asked = ask(&mut app);
        assert_eq!(radio(&mut app, asked), 1);
        let asked = ask(&mut app);
        let _ = app.update(Message::TogglePlay);
        assert_eq!(radio(&mut app, asked), 0);
    }

    /// The song behind a pasted link is looked up first, so it can come late too.
    #[test]
    fn a_late_link_does_not_replace_what_was_chosen_since() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::SearchInput("https://music.youtube.com/watch?v=dQw4w9WgXcQ".into()));
        for (meanwhile, plays) in [(None, "dQw4w9WgXcQ"), (Some(song("x", "c")), "x")] {
            assert_eq!(app.act(PItem::Link, Action::PlayLink).units(), 1);
            let asked = app.play_seq;
            if let Some(t) = meanwhile {
                let _ = app.update(Message::PlayList(vec![t], 0));
            }
            let _ = app.update(Message::LinkTrack(asked, Ok(song("dQw4w9WgXcQ", "c"))));
            assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some(plays));
        }
    }

    /// Held at the end by the sleep timer, then dragged back into the song: Play resumes there.
    #[test]
    fn seeking_back_after_a_sleep_hold_resumes_the_song() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c"), song("v2", "c")], 0));
        let loads = calls.borrow().loads;
        let _ = app.update(Message::SleepTimer(Some(Sleep::EndOfSong)));
        calls.borrow_mut().finished = true;
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(calls.borrow().paused);
        let _ = app.update(Message::Seek(30.0));
        calls.borrow_mut().finished = false;
        let _ = app.update(Message::TogglePlay);
        assert_eq!(calls.borrow().loads, loads, "skipped to the next song");
        assert!(!calls.borrow().paused);
    }

    /// Previous twice in a row: to the start of this song, then to the song before, also when no tick comes between the presses
    /// (one comes every 250 ms, and once a second while paused).
    #[test]
    fn previous_twice_in_a_row_goes_to_the_song_before() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c"), song("v2", "c")], 1));
        calls.borrow_mut().pos = 100.0;
        let _ = app.update(Message::Tick(Instant::now()));
        let _ = app.update(Message::Prev);
        assert_eq!(calls.borrow().seeks, [0.0], "the first press starts the song over");
        assert_eq!(app.queue.current_index(), Some(1));
        assert_eq!(app.position, 0.0, "the seek bar goes back at once");
        let _ = app.update(Message::Prev);
        assert_eq!(app.queue.current_index(), Some(0));
    }

    #[test]
    fn sleep_timer_needs_something_playing_and_closes_the_menu() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::SpeakerMenu(true));
        let _ = app.update(Message::SleepTimer(Some(Sleep::Minutes(15))));
        assert!(app.sleep.is_none(), "nothing queued: the timer would never run");
        assert!(app.speakers.is_none());
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        let _ = app.update(Message::SleepTimer(Some(Sleep::Minutes(15))));
        assert!(app.sleep.is_some());
        let _ = app.update(Message::SignOut);
        assert!(app.sleep.is_none() && app.speakers.is_none());
    }

    #[test]
    fn the_repeat_button_cycles_and_the_choice_is_saved_and_restored() {
        let saved = Rc::new(RefCell::new(Vec::new()));
        let (mut app, _) = test_app_with(Store { repeat_saved: saved.clone(), ..Default::default() });
        assert_eq!(app.queue.repeat(), Repeat::Off, "the first launch repeats nothing");
        for want in [Repeat::All, Repeat::One, Repeat::Off] {
            let _ = app.update(Message::CycleRepeat);
            assert_eq!(app.queue.repeat(), want);
        }
        assert_eq!(*saved.borrow(), [Repeat::All, Repeat::One, Repeat::Off]);
        // The next launch starts where the last one ended; signing out does not forget it.
        let (mut app, _) = test_app_with(Store { repeat: Repeat::One, ..Default::default() });
        assert_eq!(app.queue.repeat(), Repeat::One);
        let _ = app.update(Message::SignOut);
        assert_eq!(app.queue.repeat(), Repeat::One);
    }

    #[test]
    fn the_autoplay_switch_is_saved_and_restored() {
        let saved = Rc::new(RefCell::new(Vec::new()));
        let (mut app, _) = test_app_with(Store { autoplay_saved: saved.clone(), ..Default::default() });
        for on in [false, true, false] {
            let _ = app.update(Message::Autoplay(on));
        }
        assert_eq!(*saved.borrow(), [false, true, false]);
        // Off stays off in the next launch, and after signing out.
        let (mut app, _) = test_app_with(Store { autoplay_off: true, ..Default::default() });
        assert!(!app.queue.autoplay());
        let _ = app.update(Message::SignOut);
        assert!(!app.queue.autoplay());
    }

    #[test]
    fn the_three_repeat_modes_look_different() {
        let looks = [Repeat::Off, Repeat::All, Repeat::One].map(crate::view::repeat_look);
        assert_ne!(looks[0], looks[1], "off and all differ");
        assert_ne!(looks[1], looks[2], "all and one differ");
        assert_ne!(looks[0], looks[2], "off and one differ");
    }

    #[test]
    fn a_song_that_ends_repeats_the_song_or_the_queue_as_asked() {
        let ended = |app: &mut App, calls: &Rc<RefCell<Calls>>| {
            calls.borrow_mut().finished = true;
            let _ = app.update(Message::Tick(Instant::now()));
            calls.borrow_mut().finished = false;
        };
        let songs = || vec![song("v1", "c"), song("v2", "c"), song("v3", "c")];
        // Off: the next song plays.
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(songs(), 1));
        let loads = calls.borrow().loads;
        ended(&mut app, &calls);
        assert_eq!((app.queue.current_index(), calls.borrow().loads), (Some(2), loads + 1));
        // One: the same song loads again.
        let (mut app, calls) = test_app_with(Store { repeat: Repeat::One, ..Default::default() });
        let _ = app.update(Message::PlayList(songs(), 1));
        let loads = calls.borrow().loads;
        ended(&mut app, &calls);
        assert_eq!((app.queue.current_index(), calls.borrow().loads), (Some(1), loads + 1));
        // All: the last song is followed by the first, and Autoplay is never asked.
        let (mut app, calls) = test_app_with(Store { repeat: Repeat::All, ..Default::default() });
        let _ = app.update(Message::PlayList(songs(), 2));
        let loads = calls.borrow().loads;
        ended(&mut app, &calls);
        assert_eq!((app.queue.current_index(), calls.borrow().loads), (Some(0), loads + 1));
        assert!(!app.queue.is_fetching());
    }

    #[test]
    fn the_sleep_timer_has_its_own_button_with_the_same_menu() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        let _ = app.update(Message::SleepMenu(true));
        assert!(app.sleep_menu && app.speakers.is_none());
        let _ = app.view();
        // The speaker menu and the sleep menu never stand open together.
        let _ = app.update(Message::SpeakerMenu(true));
        assert!(!app.sleep_menu && app.speakers.is_some());
        let _ = app.update(Message::SleepMenu(true));
        assert!(app.sleep_menu && app.speakers.is_none());
        // A choice starts the timer through the existing message and closes the menu.
        let _ = app.update(Message::SleepTimer(Some(Sleep::Minutes(15))));
        assert!(app.sleep.is_some() && !app.sleep_menu);
        // With a timer running the menu offers to turn it off; Escape closes it.
        let _ = app.update(Message::SleepMenu(true));
        let _ = app.view();
        let _ = app.update(named_key(Named::Escape, false));
        assert!(!app.sleep_menu);
        let _ = app.update(Message::SleepMenu(true));
        let _ = app.update(Message::SleepTimer(None));
        assert!(app.sleep.is_none() && !app.sleep_menu);
    }

    /// On the full-screen player, Escape closes an open sleep menu first and only then leaves the page; leaving
    /// some other way never leaves the menu open on the page behind.
    #[test]
    fn escape_closes_the_sleep_menu_before_leaving_the_player_page() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::Go(Route::NowPlaying));
        let _ = app.update(Message::SleepMenu(true));
        let _ = app.update(named_key(Named::Escape, false));
        assert!(!app.sleep_menu, "the first Escape closes the menu");
        assert_eq!(app.route, Route::NowPlaying, "and stays on the player page");
        let _ = app.update(named_key(Named::Escape, false));
        assert_eq!(app.route, Route::Library, "the second Escape goes back");
        // The speaker menu is the same.
        let _ = app.update(Message::Go(Route::NowPlaying));
        let _ = app.update(Message::SpeakerMenu(true));
        let _ = app.update(named_key(Named::Escape, false));
        assert!(app.speakers.is_none() && app.route == Route::NowPlaying);
        // Leaving by a click or shortcut closes a menu left open.
        let _ = app.update(Message::SleepMenu(true));
        let _ = app.update(Message::Go(Route::Discover));
        assert!(!app.sleep_menu && app.speakers.is_none());
    }

    /// The sleep timer set for the end of the song wins over Repeat One and Repeat All: the song ends, nothing
    /// replays or wraps, and Play carries on from the held end.
    #[test]
    fn end_of_song_sleep_beats_repeat_one_and_all() {
        for mode in [Repeat::One, Repeat::All, Repeat::Off] {
            let (mut app, calls) = test_app_with(Store { repeat: mode, ..Default::default() });
            let _ = app.update(Message::PlayList(vec![song("v1", "c"), song("v2", "c")], 1));
            let loads = calls.borrow().loads;
            let _ = app.update(Message::SleepTimer(Some(Sleep::EndOfSong)));
            calls.borrow_mut().finished = true;
            for _ in 0..3 {
                let _ = app.update(Message::Tick(Instant::now()));
            }
            assert!(calls.borrow().paused && app.sleep.is_none(), "{mode:?}: the music stopped and the timer is spent");
            assert_eq!(calls.borrow().loads, loads, "{mode:?}: nothing replayed or wrapped while asleep");
            assert_eq!(app.queue.current_index(), Some(1), "{mode:?}");
        }
    }

    /// Removing the song that plays last, under Repeat All, goes to the first song and never asks Autoplay.
    #[test]
    fn removing_the_last_playing_song_under_repeat_all_goes_to_the_first() {
        let (mut app, _) = test_app_with(Store { repeat: Repeat::All, ..Default::default() });
        let _ = app.update(Message::PlayList(vec![song("v1", "c"), song("v2", "c"), song("v3", "c")], 2));
        let _ = app.update(Message::QueueRemove(2));
        assert_eq!(app.queue.current_index(), Some(0));
        assert!(!app.queue.is_fetching());
        assert_eq!(app.queue.tracks().len(), 2);
    }

    /// Autoplay asked while Repeat was Off, then Repeat All switched on before it answered: the answer adds nothing.
    #[test]
    fn a_late_autoplay_answer_adds_nothing_once_repeat_all_is_on() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c"), song("v2", "c")], 1));
        assert!(app.queue.is_fetching(), "the last song asked Autoplay");
        let g = app.queue.generation();
        let _ = app.update(Message::CycleRepeat);
        assert_eq!(app.queue.repeat(), Repeat::All);
        let _ = app.update(Message::AutoplayLoaded(0, g, Ok(vec![song("auto1", "c"), song("auto2", "c")])));
        assert_eq!(app.queue.tracks().len(), 2, "the late picks were dropped");
        assert!(!app.queue.is_fetching());
    }

    #[test]
    fn repeat_and_sleep_buttons_draw_in_every_player() {
        let (mut app, _) = test_app_with(Store { repeat: Repeat::One, ..Default::default() });
        let _ = app.update(Message::PlayList(vec![song("v1", "c"), song("v2", "c")], 0));
        let _ = app.update(Message::SleepTimer(Some(Sleep::EndOfSong)));
        // The column (1440), the capsule with and without room for the sleep button (900, 700), the player page, the phone.
        for (w, route) in [(1440.0, Route::Discover), (900.0, Route::Discover), (700.0, Route::Discover), (900.0, Route::NowPlaying), (390.0, Route::NowPlaying)] {
            let _ = app.update(Message::Resized(Size::new(w, 900.0)));
            let _ = app.update(Message::Go(route.clone()));
            let _ = app.view();
            let _ = app.update(Message::SleepMenu(true));
            let _ = app.view();
            assert!(app.sleep_menu, "{w} {route:?}: the sleep menu stays open while the page draws");
            let _ = app.update(Message::SleepMenu(false));
            // Repeat acts from every layout, and the page draws in each of its three looks.
            let before = app.queue.repeat();
            for _ in 0..3 {
                let _ = app.update(Message::CycleRepeat);
                let _ = app.view();
            }
            assert_eq!(app.queue.repeat(), before, "{w} {route:?}: three presses come back round");
        }
    }

    #[test]
    fn playlists_are_reachable_at_every_width() {
        let (mut app, _) = test_app();
        let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Road trip", "ready", 4), my_row("td-2", "Focus", "importing", 0)])));
        let open = |app: &App| app.side_routes();
        for w in (320..=1600).step_by(40) {
            let _ = app.update(Message::Resized(Size::new(w as f32, 900.0)));
            // The sidebar has them; the phone layout has a pill that opens the same list as a page.
            if app.narrow() {
                assert!(crate::view::narrow::PAGES.iter().any(|(_, r)| *r == Route::Collection), "width {w}");
                let _ = app.update(Message::Go(Route::Collection));
            }
            for id in ["td-1", "td-2"] {
                assert!(open(&app).contains(&Route::MyPlaylist(id.into())), "width {w}: {id}");
            }
            let _ = app.view();
        }
        // Liked Songs and Downloads always lead the list; a chip narrows it.
        assert_eq!(open(&app)[..2], [Route::Likes, Route::Library]);
        let _ = app.update(Message::SideFilter(SideFilter::Artists));
        assert!(open(&app).is_empty(), "no artists yet");
        let _ = app.update(Message::SideFilter(SideFilter::All));
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        assert_eq!(app.route, Route::MyPlaylist("td-1".into()));
        // An agent token (403) has no playlists.
        let _ = app.update(lists(&app, Err("server said 403".into())));
        assert_eq!(open(&app), [Route::Likes, Route::Library]);
    }

    /// The page never gets squeezed: whatever is folded or open, it keeps room for two shelf cards and the player
    /// keeps its three parts.
    #[test]
    fn the_page_keeps_its_room_at_every_width() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::FeedLoaded(0, 1, Ok(feed())));
        for w in (760..=2000).step_by(20) {
            for (rail, right) in [(false, false), (false, true), (true, true)] {
                let _ = app.update(Message::Resized(Size::new(w as f32, 800.0)));
                app.rail_pick = rail.then_some(true);
                app.column_hidden = !right;
                assert!(app.panel_width() >= 2.0 * (th::COVER_SHELF + th::SHELF_GAP), "width {w}: page {}", app.panel_width());
                assert_eq!(app.right_shown().is_some(), right && w as f32 >= th::COLLAPSE_BELOW, "width {w}");
                let _ = app.view();
            }
        }
        // Too narrow for the right panel: its button opens the page instead, and closes it again.
        let _ = app.update(Message::Resized(Size::new(900.0, 800.0)));
        let _ = app.update(Message::ShowRight(RightPanel::Queue));
        assert_eq!(app.route, Route::Queue);
        let _ = app.update(Message::ShowRight(RightPanel::Queue));
        assert_eq!(app.route, Route::Discover);
        let _ = app.update(Message::Resized(Size::new(1440.0, 800.0)));
        app.column_hidden = true;
        let _ = app.update(Message::ShowRight(RightPanel::Queue));
        assert_eq!((app.right_shown(), &app.route), (Some(RightPanel::Queue), &Route::Discover));
        let _ = app.update(Message::ShowRight(RightPanel::NowPlaying));
        assert_eq!(app.right_shown(), Some(RightPanel::NowPlaying), "another button switches it");
        let _ = app.update(Message::ShowRight(RightPanel::NowPlaying));
        assert_eq!(app.right_shown(), None, "the same button closes it");
    }

    /// What changes the recommendations empties Home. A page made from it asks for it again: a mix gone back to, and Home
    /// itself when it was opened before the answer came.
    #[test]
    fn home_and_its_mixes_load_again_when_the_recommendations_changed() {
        for changed in [
            Message::PrivacySettingsSaved(0, false, Some(true), Ok(PrivacySettings::default())),
            Message::TasteReset(0, Ok(Default::default())),
            Message::ProxySaved(0, Ok(Default::default())),
        ] {
            let (mut app, _) = test_app();
            let _ = app.update(Message::FeedLoaded(0, 1, Ok(feed())));
            for m in [Message::Go(Route::Shelf("moment".into())), Message::Go(Route::Settings), changed.clone(), Message::Back] {
                let _ = app.update(m);
            }
            assert!(matches!(app.feed, Load::Loading), "the mix waits for songs nobody asked for: {changed:?}");
            let _ = app.update(Message::FeedLoaded(0, 2, Ok(feed())));
            assert_eq!(app.list_rows().len(), 8);
            for m in [Message::Go(Route::Settings), Message::Go(Route::Discover), changed.clone()] {
                let _ = app.update(m);
            }
            assert!(matches!(app.feed, Load::Loading), "Home waits for songs nobody asked for: {changed:?}");
        }
    }

    /// The server answers an old Home at once and makes the new one behind it, for whoever asks next. So Home asks each time
    /// it is opened, and when the server is back, and shows what it has meanwhile.
    #[test]
    fn home_asks_again_when_it_is_opened_and_when_the_server_is_back() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(feed())));
        let asked = app.feed_seq;
        for r in [Route::Search, Route::Discover, Route::Search, Route::Discover] {
            let _ = app.update(Message::Go(r));
        }
        assert_eq!(app.feed_seq, asked + 1, "asked when it is opened, and not again before the answer");
        assert!(app.feed.ready().is_some(), "what is there stays on screen meanwhile");
        // Home came from the copy on disk because the server was away, and a request is still waiting for it.
        let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Err("network: connection refused".into())));
        assert!(app.offline.is_some());
        let _ = app.update(Message::Go(Route::Discover));
        let _ = app.update(Message::HealthChecked(Ok(Health { ok: true, name: "tapedeck".into(), version: None, features: Vec::new() })));
        assert_eq!(app.feed_seq, asked + 3, "the server is back and Home is still the old copy");
        assert!(app.feed.ready().is_some());
    }

    /// A new Home that comes by itself would change or empty the page of an open mix, or put another song under an open menu.
    #[test]
    fn a_new_home_leaves_an_open_mix_and_an_open_menu_alone() {
        let mix = || Route::Shelf("moment".into());
        // `left`: how many of the mix's 8 songs the new Home has. None: the mix is gone.
        for (page, menu, left) in [(mix(), None, 0), (mix(), None, 3), (Route::Discover, Some(Menu::Shelf(0, 2)), 0)] {
            let (mut app, _) = test_app();
            let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(feed())));
            let songs = |app: &App| app.feed.ready().map(|f| f.shelves.iter().map(|s| s.items.len()).collect::<Vec<_>>());
            let newer = || {
                let mut f = feed();
                f.shelves[1].items.truncate(left);
                f.shelves.retain(|s| !s.items.is_empty());
                f
            };
            for m in [Message::Go(Route::Discover), Message::Go(page.clone()), Message::OpenMenu(menu)] {
                let _ = app.update(m);
            }
            let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(newer())));
            assert_eq!(songs(&app), Some(vec![9, 8]), "{page:?}");
            // Refresh is pressed for a new one.
            let _ = app.update(Message::RefreshFeed);
            let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(newer())));
            assert_eq!(songs(&app), Some(if left > 0 { vec![9, left] } else { vec![9] }), "{page:?}");
        }
    }

    /// The keyboard's outline is a place on Home. With a new Home it must not end up on another song, which Return would play.
    #[test]
    fn a_new_home_does_not_move_the_outline_to_another_song() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(feed())));
        let _ = app.update(Message::Focus(Some((0, 2))));
        let _ = app.update(Message::Go(Route::Discover));
        let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(feed())));
        assert_eq!(app.focus, Some((0, 2)), "it is where it was");
        let mut newer = feed();
        newer.shelves[0].items.remove(0);
        let _ = app.update(Message::Go(Route::Discover));
        let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(newer)));
        assert_eq!(app.focus, None);
    }

    /// In the row of mixes the outline is on a mix. Return must not play another one, or one while nothing is outlined.
    #[test]
    fn a_new_home_does_not_move_the_outline_to_another_mix() {
        let shelf = |id: &&str| tapedeck_core::Shelf { id: (*id).into(), title: (*id).into(), subtitle: None, items: vec![song(id, "c")] };
        let home = |ids: &[&str]| Feed { generated: 0.0, cold_start: false, shelves: ids.iter().map(shelf).collect(), start_with_song: Vec::new() };
        let outlined = |page: Route, cleared: bool, newer: &[&str]| {
            let (mut app, _) = test_app();
            let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(home(&["genius-mix", "listen-again", "mix-a", "mix-b"]))));
            let _ = app.update(Message::Focus(Some((2, 1)))); // mix-b
            for r in [Route::Discover, page] {
                let _ = app.update(Message::Go(r));
            }
            if cleared {
                let _ = app.update(Message::TasteReset(0, Ok(Default::default())));
            }
            let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(home(newer))));
            app.focus
        };
        // The answer can also come when the queue is open, which has an outline of its own.
        for page in [Route::Discover, Route::Queue] {
            assert_eq!(outlined(page.clone(), false, &["genius-mix", "listen-again", "mix-a", "mix-b", "moment"]), Some((2, 1)), "it is where it was");
            assert_eq!(outlined(page.clone(), false, &["genius-mix", "listen-again", "mix-b", "mix-a"]), None, "the mixes changed places");
            assert_eq!(outlined(page.clone(), false, &["genius-mix", "mix-a", "mix-b"]), None, "a row before them is gone");
            assert_eq!(outlined(page, true, &["genius-mix", "mix-a", "mix-b"]), None, "Home was empty in between");
        }
    }

    /// "Don't recommend this" in Quick picks: the song that moves up into the last place has its cover.
    #[test]
    fn the_song_that_moves_into_quick_picks_gets_its_cover() {
        let (mut app, _) = test_app();
        let items = (0..12).map(|i| song(&format!("p{i}"), &format!("cover{i}"))).collect();
        let picks = tapedeck_core::Shelf { id: "genius-mix".into(), title: "Quick picks".into(), subtitle: None, items };
        let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(Feed { generated: 0.0, cold_start: false, shelves: vec![picks], start_with_song: Vec::new() })));
        let asked = |app: &App, n: usize| app.covers.is_wanted(&(format!("cover{n}"), PX_SMALL));
        assert!(asked(&app, 8) && !asked(&app, 9), "nine are on screen");
        let _ = app.update(Message::NotForMe(Box::new(song("p0", "cover0"))));
        assert!(asked(&app, 9), "the tenth is on screen now, without a cover");
    }

    #[test]
    fn home_gathers_the_mixes_into_one_row() {
        let (mut app, _) = test_app();
        let shelf = |id: &str| tapedeck_core::Shelf { id: id.into(), title: id.into(), subtitle: None, items: (0..5).map(|i| song(&format!("{id}{i}"), "c")).collect() };
        let f = Feed { generated: 0.0, cold_start: false, shelves: ["genius-mix", "listen-again", "mix-a", "mix-b", "moment", "new-releases"].map(shelf).to_vec(), start_with_song: Vec::new() };
        let _ = app.update(Message::FeedLoaded(0, 1, Ok(f)));
        assert_eq!(app.home_rows, [2, 0, 1, 5], "mixes first, once; every other shelf in its order");
        assert_eq!(app.shelf_y.0.len(), 4);
        // A mix opens as a page of songs, and its card plays it, then pauses it.
        let _ = app.update(Message::Go(Route::Shelf("mix-b".into())));
        assert_eq!(app.list_rows().len(), 5);
        let _ = app.view();
        let _ = app.update(Message::PlayMixCard(3));
        assert_eq!((app.playing_from.as_deref(), app.page_plays()), (Some("mix-b"), true));
        // The keyboard's outline is on a mix there, not on one of its songs.
        let _ = app.update(Message::Go(Route::Discover));
        app.focus = Some((2, 2));
        let _ = app.update(named_key(Named::Enter, false));
        assert_eq!(app.playing_from.as_deref(), Some("moment"));
        let _ = app.view();
    }

    #[test]
    fn typing_in_the_top_bar_searches_and_a_link_opens_the_pane() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::TopSearch("don".into()));
        assert_eq!((&app.route, app.search_q.as_str()), (&Route::Search, "don"));
        let key = app.page_key();
        let _ = app.update(Message::TopSearch("don t".into()));
        assert_eq!(app.page_key(), key, "typing is not a new page");
        assert_eq!(app.history.len(), 1, "one step back, however much was typed");
        let _ = app.update(Message::SearchDone(app.search_seq, Ok(search_result())));
        let _ = app.view();
        let _ = app.update(Message::TopSearch(String::new()));
        let _ = app.view();
        let _ = app.update(Message::Back);
        assert_eq!(app.route, Route::Discover);
        let _ = app.update(Message::TopSearch("https://music.youtube.com/playlist?list=PLx1y2abcdef".into()));
        assert!(app.palette.open && app.route == Route::Discover);
    }

    fn jam_state(rev: i64, index: i64, paused: bool, at_ms: f64) -> tapedeck_core::JamState {
        use tapedeck_core::{JamItem, JamState, Person};
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() * 1000.0;
        let sara = Person { id: "p1".into(), name: "Sara".into(), role: "host".into(), connected: true, ..Default::default() };
        let me = Person { id: "p2".into(), name: "Omar".into(), role: "guest".into(), connected: true, ..Default::default() };
        JamState {
            id: "jam-1".into(),
            rev,
            state: "live".into(),
            name: "Sara's Jam".into(),
            me: Some("p2".into()),
            role: "guest".into(),
            can_control: true,
            guest_control: true,
            queue: ["a", "b", "c"].iter().enumerate().map(|(i, v)| JamItem { id: 10 + i as i64, track: song(v, "c"), added_by: (i < 2).then(|| sara.clone()) }).collect(),
            people: vec![sara, me],
            index,
            paused,
            position_ms: at_ms,
            server_now_ms: now,
            ..Default::default()
        }
    }

    fn so(m: crate::social::Msg) -> Message {
        Message::Social(Box::new(m))
    }

    /// Someone whose use of jams is turned off while they are in one is out of it: the buttons act here again.
    #[test]
    fn a_jam_they_may_no_longer_use_lets_go_of_the_player() {
        use crate::social::Msg as So;
        let (mut app, _) = test_app();
        let _ = app.update(so(So::Entered(false, Ok(jam_state(1, 0, false, 1_000.0)))));
        assert!(app.audio.is_playing());
        let _ = app.update(so(So::Polled("jam-1".into(), Err("Ask the owner of this server to let you use jams and sharing".into()))));
        assert!(app.social.jam.is_none());
        let _ = app.update(Message::TogglePlay);
        assert!(!app.audio.is_playing());
    }

    /// In a jam the server decides: this app shows its queue, plays its song at its second, and its own buttons only ask.
    #[test]
    fn a_jam_plays_what_the_server_says() {
        use crate::social::Msg as So;
        let (mut app, calls) = test_app();
        let _ = app.update(so(So::Entered(false, Ok(jam_state(1, 0, false, 61_000.0)))));
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("a"));
        assert_eq!(app.queue.tracks().len(), 3);
        assert!((app.position - 61.0).abs() < 0.5, "starts where everyone is, not at 0: {}", app.position);
        assert_eq!(app.playing_from.as_deref(), Some("Sara's Jam"));
        assert_eq!((app.added_by(0), app.added_by(2)), (Some("Sara"), None));
        assert!(!app.queue.tracks().iter().any(|t| app.queue.is_auto(t.video_id.as_deref().unwrap_or_default())), "the host's own list is not Autoplay's");
        let _ = app.view();
        // Buttons ask the server; no song moves here until it answers.
        for m in [Message::Next, Message::TogglePlay, Message::QueueRemove(1), Message::PlayList(vec![song("z", "c")], 0), Message::Enqueue(song("y", "c"), false), Message::QueueClear] {
            assert!(app.update(m).units() > 0);
        }
        assert_eq!(app.queue.tracks().len(), 3);
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("a"));
        // It answers: the next song for everyone. A late answer from before it is ignored.
        let loads = calls.borrow().loads;
        let _ = app.update(so(So::Acted(Ok(jam_state(3, 1, false, 0.0)))));
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("b"));
        assert_eq!(calls.borrow().loads, loads + 1);
        let _ = app.update(so(So::Polled("jam-1".into(), Ok(jam_state(2, 0, false, 5_000.0)))));
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("b"));
        // The same turn again (someone joined): the song is not loaded twice.
        let _ = app.update(so(So::Polled("jam-1".into(), Ok(jam_state(4, 1, true, 2_000.0)))));
        assert_eq!(calls.borrow().loads, loads + 1);
        // Over: the songs stay, and the buttons act here again.
        let _ = app.update(so(So::Polled("jam-1".into(), Ok(tapedeck_core::JamState { state: "ended".into(), reason: Some("host_left".into()), ..jam_state(5, 1, false, 0.0) }))));
        assert!(app.social.jam.is_none());
        assert!(toast_is(&app, "Sara's Jam is over: the host ended it."));
        let _ = app.update(Message::Next);
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("c"));
    }

    /// A poll that was on its way when the jam was left must not bring it back; asking to join does, here or on another
    /// device.
    #[test]
    fn a_jam_just_left_is_not_entered_again_by_a_poll() {
        use crate::social::Msg as So;
        let so = |m: So| Message::Social(Box::new(m));
        let (mut app, _) = test_app();
        let polled = || So::Jams(Ok(tapedeck_core::Jams { jam: Some(jam_state(1, 0, true, 0.0)), invites: vec![] }));
        let _ = app.update(so(polled()));
        assert!(app.social.jam.is_some(), "another start of the app goes on with it");
        let _ = app.update(so(So::Leave));
        let _ = app.update(Message::QueueClear);
        app.queue = Default::default();
        let _ = app.update(so(polled()));
        assert!(app.social.jam.is_none() && app.social.elsewhere.is_none());
        let _ = app.update(so(So::Join("CODE".into())));
        let _ = app.update(so(So::Entered(false, Ok(jam_state(1, 0, true, 0.0)))));
        assert!(app.social.jam.is_some());
        // Asked before the server knew that it was left: not believed, also when the answer comes after that.
        let _ = app.update(so(So::Leave));
        let _ = app.update(so(So::Poll));
        let _ = app.update(so(So::Left(false, Ok(()))));
        let _ = app.update(so(polled()));
        assert!(app.social.elsewhere.is_none());
        // Asked after: this account has joined it again on another device.
        let _ = app.update(so(So::Poll));
        let _ = app.update(so(polled()));
        assert!(app.social.jam.is_none() && app.social.elsewhere.is_some(), "offered, not started");
    }

    /// Review: the end of a song is said once, a sleeping app stays asleep, and a jam that was left stays left.
    #[test]
    fn a_jam_does_not_shout_wake_up_or_come_back() {
        use crate::social::Msg as So;
        let (mut app, calls) = test_app();
        let _ = app.update(so(So::Entered(false, Ok(jam_state(1, 0, false, 0.0)))));
        calls.borrow_mut().pos = 200.0;
        calls.borrow_mut().finished = true;
        assert!(app.jam_ended().units() > 0);
        for _ in 0..3 {
            assert_eq!(app.jam_ended().units(), 0, "the same end is told once");
        }
        // Reordering asks the server too: moved here alone, every later press would hit another song.
        app.queue_focus = Some(1);
        assert!(app.move_focused(1).units() > 0);
        assert_eq!(app.queue.tracks()[1].video_id.as_deref(), Some("b"));
        // The sleep timer pauses this app; a later answer from the jam must not wake it.
        calls.borrow_mut().finished = false;
        app.sleep = Some(Timer::start(Sleep::Minutes(15), SystemTime::now() - Duration::from_secs(3600)));
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(app.sleep.is_none() && !app.audio.is_playing());
        let _ = app.update(so(So::Polled("jam-1".into(), Ok(jam_state(2, 1, false, 1_000.0)))));
        assert!(!app.audio.is_playing(), "asleep, also on the next song");
        let _ = app.update(Message::TogglePlay);
        assert!(app.audio.is_playing(), "Play joins the others again");
        // Leave, then the answer to a press from before it arrives.
        let _ = app.update(so(So::Leave));
        let _ = app.update(so(So::Acted(Ok(jam_state(3, 2, false, 0.0)))));
        assert!(app.social.jam.is_none());
        // And one that was on its way when someone else signed in.
        let old = app.session_gen;
        let _ = app.update(Message::SignOut);
        let _ = app.update(so(So::For(old, Box::new(So::Entered(false, Ok(jam_state(4, 0, false, 0.0)))))));
        assert!(app.social.jam.is_none() && app.route == Route::Login);
    }

    /// End or Leave while the server can't be reached: the jam goes on, so the app must not say that it is over.
    #[test]
    fn a_jam_the_server_did_not_end_is_not_called_ended() {
        use crate::social::Msg as So;
        use iced::futures::StreamExt;
        use std::io::{Read, Write};
        // Send the request for real and hand the app its answer.
        let leave = |app: &mut App| {
            let mut asks = iced_runtime::task::into_stream(app.update(so(So::Leave))).expect("leaving asks the server");
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let answer = rt.block_on(async {
                loop {
                    if let iced_runtime::Action::Output(m) = asks.next().await.expect("an answer") {
                        return m;
                    }
                }
            });
            let _ = app.update(answer);
        };
        for (role, said) in [("host", "You ended the jam for everyone."), ("guest", "You left the jam.")] {
            let (mut app, _) = test_app(); // nothing listens at its address
            let state = || tapedeck_core::JamState { role: role.into(), ..jam_state(1, 0, true, 0.0) };
            let _ = app.update(so(So::Entered(false, Ok(state()))));
            leave(&mut app);
            assert!(!toast_is(&app, said), "{role}: the server knows nothing of it");
            let _ = app.update(so(So::Jams(Ok(tapedeck_core::Jams { jam: Some(state()), invites: vec![] }))));
            assert!(app.social.elsewhere.is_some(), "{role}: no way back to it");
            // Its answer that the jam is over already, or that this person is out of it, is as good.
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            app.client = Client::new(&format!("http://{}", server.local_addr().unwrap()), None).unwrap();
            std::thread::spawn(move || {
                let (mut socket, _) = server.accept().unwrap();
                let _ = socket.read(&mut [0; 4096]).unwrap();
                let body = r#"{"error":"You are not in this jam"}"#;
                write!(socket, "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            });
            let _ = app.update(so(So::Entered(false, Ok(state()))));
            leave(&mut app);
            assert!(toast_is(&app, said), "{role}");
        }
    }

    /// A link copied beside this computer's own server started with 127.0.0.1: it opened nothing for whoever got it.
    #[test]
    fn a_copied_link_opens_on_other_devices() {
        let (mut app, _) = test_app();
        assert_eq!(app.link_to("/#/jam/K7QM"), ("http://127.0.0.1:9/#/jam/K7QM".to_owned(), false));
        app.set_lan_address(Some("http://192.168.1.20:4540".into()));
        assert_eq!(app.link_to("/#/jam/K7QM"), ("http://192.168.1.20:4540/#/jam/K7QM".to_owned(), true));
        // This computer's address stays known for the next one who signs in, and is never another server's.
        let _ = app.update(Message::SignOut);
        assert!(app.link_to("/x").1);
        app.client = Client::new("https://music.example.com", None).unwrap();
        assert_eq!(app.link_to("/#/jam/K7QM"), ("https://music.example.com/#/jam/K7QM".to_owned(), true));
    }

    /// Review: a jam refuses a whole list for one song without an id, or for being too long; a revoked session ends here
    /// too; and a link made for one playlist's card is not shown on another's.
    #[test]
    fn a_jam_gets_songs_it_can_take_and_answers_find_their_place() {
        use crate::social::{Msg as So, Sharing};
        let (mut app, _) = test_app();
        app.following = Some("bob".into());
        let _ = app.update(so(So::Entered(false, Err("That jam is over".into()))));
        assert!(app.following.is_some(), "no jam, so listening along goes on");
        let _ = app.update(so(So::Entered(false, Ok(jam_state(1, 0, false, 0.0)))));
        assert!(app.following.is_none(), "a jam takes over from listening along");
        assert!(app.jam_add(&[Track { video_id: None, ..song("x", "c") }], false).is_some());
        assert!(toast_is(&app, "These songs can't be played right now."));
        app.social.sharing = Some(Sharing { pid: "b".into(), name: "B".into(), share: Load::Loading, people: vec![], busy: false });
        let _ = app.update(so(So::CopyMade("a".into(), false, Ok(Default::default()))));
        assert!(matches!(app.social.sharing.as_ref().map(|s| &s.share), Some(Load::Loading)));
        app.story = Some((0, Instant::now()));
        app.avatar_busy = true;
        let _ = app.update(so(So::Polled("jam-1".into(), Err("signed out (401)".into()))));
        assert!(app.route == Route::Login && app.story.is_none() && !app.avatar_busy);
        // The same from every page this account's own requests answer to.
        for k in 0..6 {
            let (mut app, _) = test_app();
            let no = || "signed out (401)".to_owned();
            let _ = app.update(match k {
                0 => Message::TurnedDown(0, Box::new(song("x", "c")), Err(no())),
                1 => Message::TakenBack(0, Box::new(song("x", "c")), false, Err(no())),
                2 => Message::TurnedDownLoaded(0, Err(no())),
                3 => Message::LockDone(0, true, Err(no())),
                4 => Message::Admin(Box::new(crate::admin::Msg::Saved(&[], "Saved.", Err(no())))),
                _ => Message::Admin(Box::new(crate::admin::Msg::Settings(Err(no())))),
            });
            assert_eq!(app.route, Route::Login, "answer {k}");
        }
        let _ = app.update(Message::AvatarSaved(0, Ok(Some("/old".into()))));
        assert!(app.whoami.is_none());
    }

    /// Review: past the band a page grew a bar and lost its scroll position with it. The scrolled list must stay the
    /// same widget in the same place, bar or no bar.
    #[test]
    fn a_long_page_keeps_its_place_while_it_scrolls() {
        use iced::advanced::widget::Tree;
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Likes));
        let _ = app.update(Message::LikesLoaded(0, Ok((0..80).map(|i| song(&format!("r{i}"), "c")).collect())));
        let shape = |app: &App| {
            let v = app.likes_view();
            let t = Tree::new(&v);
            (t.tag, t.children.len(), t.children[0].tag)
        };
        let top = shape(&app);
        for y in [100.0, 233.0, 300.0, 2000.0] {
            app.list_view.0 = y;
            assert!(shape(&app) == top, "scrolled {y}");
        }
        // Back to another page starts at its top.
        let _ = app.update(Message::Go(Route::Library));
        app.list_view.0 = 3000.0;
        let _ = app.update(Message::Back);
        assert_eq!(app.list_view.0, 0.0);
    }

    #[test]
    fn enter_plays_a_song_of_the_search_that_is_typed() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::TopSearch("abba".into()));
        let _ = app.update(Message::SearchDone(app.search_seq, Ok(search_result())));
        let _ = app.update(Message::TopSearch("queen".into()));
        let _ = app.update(Message::TopSearchSubmit);
        assert!(app.queue.current().is_none(), "those are abba's songs");
        let _ = app.update(Message::SearchDone(app.search_seq, Ok(search_result())));
        let _ = app.update(Message::TopSearchSubmit);
        assert!(app.queue.current().is_some());
        // A song played on its own leaves no mix looking as if it played.
        app.playing_from = Some("Late night".into());
        let _ = app.update(Message::PlayList(vec![song("x", "c")], 0));
        assert_eq!(app.playing_from, None);
    }

    /// Review: in the phone layout Share and the Wrapped story opened out of sight, and friends had no way in.
    #[test]
    fn the_phone_layout_shows_what_it_opens() {
        use crate::social::Msg as So;
        let (mut app, _) = test_app();
        let _ = app.update(Message::Resized(Size::new(390.0, 844.0)));
        let _ = app.update(so(So::Friends(Ok(tapedeck_core::Friends { people: 1, ..Default::default() }))));
        let _ = app.update(so(So::OpenShare("td-1".into(), "Road trip".into())));
        assert!(app.share_overlay().is_some());
        let _ = app.view();
        let _ = app.update(so(So::CloseShare));
        app.recap = Load::Ready(tapedeck_core::Recap { plays: 3, minutes: 9, label: "2026".into(), ..Default::default() });
        let _ = app.update(Message::Story(Some(0)));
        assert!(app.story_overlay().is_some());
        let _ = app.view();
        let _ = app.update(Message::Story(None));
        app.account = Some(Load::Loading);
        let _ = app.view();
        let _ = app.update(Message::Go(Route::Friends));
        let _ = app.view();
    }

    #[test]
    fn friends_show_at_home_and_in_their_panel() {
        use crate::social::Msg as So;
        use tapedeck_core::{Friend, Friends};
        let (mut app, _) = test_app();
        let _ = app.update(Message::FeedLoaded(0, 1, Ok(feed())));
        assert!(!app.home_rows.contains(&FRIENDS_ROW));
        // An older server has none of this: nothing shows, and nothing breaks.
        let _ = app.update(so(So::Friends(Err("not found".into()))));
        assert!(!app.has_social() && app.share_control("td-1", "x").is_none());
        let sara = Friend { id: "server:sara".into(), name: "Sara".into(), playing: true, track: song("a", "c"), ..Default::default() };
        let _ = app.update(so(So::Friends(Ok(Friends { friends: vec![sara], people: 1, backrooms: "not_linked".into(), ..Default::default() }))));
        assert_eq!(app.home_rows.iter().position(|&r| r == FRIENDS_ROW), Some(1), "right after what is made for you");
        assert_eq!(app.shelf_y.0.len(), app.home_rows.len());
        let _ = app.view();
        let _ = app.update(Message::ShowRight(RightPanel::Friends));
        assert_eq!(app.right_shown(), Some(RightPanel::Friends));
        let _ = app.view();
        // The keyboard's outline steps over the friends row.
        for _ in 0..3 {
            let _ = app.update(named_key(Named::ArrowDown, false));
        }
        assert!(app.focus.is_some_and(|(si, _)| si != FRIENDS_ROW));
        let _ = app.update(Message::Resized(Size::new(900.0, 700.0)));
        let _ = app.update(Message::ShowRight(RightPanel::Friends));
        assert_eq!(app.route, Route::Friends);
        let _ = app.view();
    }

    #[test]
    fn sharing_a_playlist_opens_its_card_and_closes_on_escape() {
        use crate::social::Msg as So;
        use tapedeck_core::{Friends, Person, Share, ShareLink, SharedList};
        let (mut app, _) = test_app();
        app.set_lan_address(Some("http://192.168.1.20:4540".into()));
        let _ = app.update(so(So::Friends(Ok(Friends { people: 1, ..Default::default() }))));
        let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Road trip", "ready", 3)])));
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        let _ = app.update(page(&app, "td-1", Ok(my_list("td-1", "ready", 3, 0))));
        assert!(app.share_control("td-1", "Road trip").is_some());
        let _ = app.update(so(So::OpenShare("td-1".into(), "Road trip".into())));
        let _ = app.view();
        let sara = Person { id: "sara".into(), name: "Sara".into(), role: "editor".into(), ..Default::default() };
        let _ = app.update(so(So::People(Ok(vec![sara.clone()]))));
        let link = ShareLink { code: "AbC".into(), path: "/#/shared/AbC".into() };
        let _ = app.update(so(So::Shared("td-1".into(), Ok(Share { link: Some(link), people: vec![sara.clone()], left_out: 1, ..Default::default() }))));
        let _ = app.view();
        let _ = app.update(so(So::CopyShare(false)));
        assert!(toast_is(&app, "Link copied"));
        let _ = app.update(named_key(Named::Escape, false));
        assert!(app.social.sharing.is_none());
        // The other side: a pasted link opens the list as a page.
        let _ = app.update(Message::TopSearch("http://nas:4540/#/shared/AbC".into()));
        assert_eq!(app.route, Route::SharedList("AbC".into()));
        let open = SharedList { code: "AbC".into(), name: "Road trip".into(), by: sara, role: "viewer".into(), tracks: vec![song("a", "c"), song("b", "c")], ..Default::default() };
        let _ = app.update(so(So::List("AbC".into(), Ok(open))));
        let _ = app.view();
        let _ = app.update(Message::PagePlay);
        assert_eq!((app.queue.tracks().len(), app.playing_from.as_deref()), (2, Some("Road trip")));
    }

    /// The card may hold an invite made days ago. The server starts its 7 days again each time it is asked for one, so
    /// "Copy" asks before it says that. The link to listen never ends: that one is copied at once.
    #[test]
    fn an_invite_is_asked_for_again_before_it_is_copied() {
        use crate::social::{Msg as So, Sharing};
        use tapedeck_core::{Share, ShareLink};
        const SAID: &str = "Invite copied. It works for 7 days.";
        let link = |code: &str| Some(ShareLink { code: code.into(), path: format!("/#/shared/{code}") });
        let share = || Share { link: link("AbC"), invite: link("c0de"), ..Default::default() };
        let (mut app, _) = test_app();
        app.set_lan_address(Some("http://192.168.1.20:4540".into()));
        app.social.sharing = Some(Sharing { pid: "td-1".into(), name: "Road trip".into(), share: Load::Ready(share()), people: vec![], busy: false });
        assert!(app.update(so(So::CopyShare(true))).units() > 0);
        assert!(!toast_is(&app, SAID), "said before the server was asked");
        // What it answers is copied, without asking once more.
        let _ = app.update(so(So::CopyMade("td-1".into(), true, Ok(share()))));
        assert!(toast_is(&app, SAID));
        let _ = app.update(so(So::CopyShare(false)));
        assert!(toast_is(&app, "Link copied"));
    }

    #[test]
    fn the_admin_page_opens_for_admins_and_asks_before_it_deletes() {
        use crate::admin::{Ask, Msg as Ad, Secret, Tab};
        use tapedeck_core::{AdminCan, AdminOverview, AdminSession, AdminUser};
        let ad = |m: Ad| Message::Admin(Box::new(m));
        let (mut app, _) = test_app();
        let who = |role: Option<&str>| WhoAmI { scope: "owner".into(), account: "owner".into(), role: role.map(Into::into), ..Default::default() };
        // A server without the dashboard sends no role.
        let _ = app.update(Message::WhoAmILoaded(0, Ok(who(None))));
        assert!(!app.is_admin());
        let _ = app.update(Message::Go(Route::Admin));
        let _ = app.view();
        let _ = app.update(Message::WhoAmILoaded(0, Ok(who(Some("owner")))));
        assert!(app.is_admin());
        let _ = app.update(ad(Ad::Overview(Ok(Box::new(AdminOverview::default())))));
        let _ = app.view();
        let all = AdminCan { edit: true, password: true, role: true, disable: true, delete: true, sessions: true };
        let sara = AdminUser { account: "sara".into(), display_name: "Sara".into(), role: "person".into(), can: all, ..Default::default() };
        let _ = app.update(ad(Ad::Tab(Tab::Users)));
        let _ = app.update(ad(Ad::Users(Ok(vec![sara]))));
        let _ = app.view();
        let _ = app.update(ad(Ad::Open(Some("sara".into()))));
        let _ = app.update(ad(Ad::Sessions("sara".into(), Ok(vec![AdminSession { id: "1".into(), device: "Safari on iPhone".into(), ..Default::default() }; 2]))));
        let _ = app.view();
        // One press only asks.
        assert_eq!(app.update(ad(Ad::Ask(Some(Ask::Delete)))).units(), 0);
        assert!(!app.admin.busy);
        let _ = app.view();
        assert!(app.update(ad(Ad::Confirm)).units() > 0);
        assert!(app.admin.busy, "one change at a time");
        assert_eq!(app.update(ad(Ad::Confirm)).units(), 0);
        let _ = app.update(ad(Ad::Done(Some("sara".into()), Ok(("Sara was deleted.".into(), true)))));
        assert_eq!((app.admin.open.as_deref(), app.admin.busy), (None, false));
        // A refusal is shown in the server's words, and a username with 401 in it is not a sign-out.
        let taken = "username 'apt401' is taken";
        let _ = app.update(ad(Ad::Done(None, Err(taken.into()))));
        assert_eq!((&app.route, app.admin.note.clone()), (&Route::Admin, Some((true, taken.into()))));
        // An answer about someone whose page was left says nothing on the next one's.
        let _ = app.update(ad(Ad::Open(Some("omar".into()))));
        let _ = app.update(ad(Ad::PasswordTyped(Secret("half-typed".into()))));
        let _ = app.update(ad(Ad::Done(Some("sara".into()), Ok(("Turned off.".into(), false)))));
        assert_eq!((app.admin.note.is_none(), app.admin.password.as_deref()), (true, Some("half-typed")));
        // Nor does one from before another person signed in.
        let old = app.session_gen.wrapping_sub(1);
        let _ = app.update(ad(Ad::For(old, Box::new(Ad::Users(Err("late".into()))))));
        assert!(app.admin.users.ready().is_some());
        // A short password never leaves the app.
        let _ = app.update(ad(Ad::Open(Some("sara".into()))));
        let _ = app.update(ad(Ad::PasswordStart(true)));
        let _ = app.update(ad(Ad::PasswordTyped(Secret("abc".into()))));
        assert_eq!(app.update(ad(Ad::PasswordSave)).units(), 0);
        for t in Tab::ALL {
            let _ = app.update(ad(Ad::Tab(t)));
            let _ = app.view();
        }
        let _ = app.update(Message::SignOut);
        assert!(app.admin.users.ready().is_none(), "nothing of it stays after signing out");
    }

    #[test]
    fn the_wrapped_story_steps_and_closes() {
        let (mut app, _) = test_app();
        app.route = Route::Profile;
        app.recap = Load::Ready(tapedeck_core::Recap {
            plays: 9,
            minutes: 2302,
            label: "2026".into(),
            top_artists: vec![tapedeck_core::TopArtist { name: "A".into(), ..Default::default() }],
            ..Default::default()
        });
        let _ = app.update(Message::Story(Some(0)));
        let _ = app.view();
        assert!(app.animating(), "the story moves");
        let _ = app.update(named_key(Named::ArrowRight, false));
        assert_eq!(app.story.map(|(i, _)| i), Some(1));
        let _ = app.update(named_key(Named::ArrowLeft, false));
        let _ = app.update(named_key(Named::ArrowLeft, false));
        assert_eq!(app.story.map(|(i, _)| i), Some(0), "before the first card is the first card");
        for _ in 0..3 {
            let _ = app.view();
            let _ = app.update(Message::StoryStep(1));
        }
        assert_eq!(app.story, None, "after the last card it closes");
        let _ = app.update(Message::Story(Some(0)));
        let _ = app.update(named_key(Named::Escape, false));
        assert_eq!((app.story, &app.route), (None, &Route::Profile));
        // Left alone, a card moves on by itself.
        app.story = Some((0, Instant::now() - Duration::from_secs(20)));
        let _ = app.update(Message::Frame(Instant::now()));
        assert_eq!(app.story.map(|(i, _)| i), Some(1));
    }

    /// "This week" is the label every week: the picture of the second one must not replace the first one's.
    #[test]
    fn a_second_weeks_story_keeps_the_first_picture() {
        const INNER: &str = "TAPEDECK_TEST_STORY";
        if std::env::var_os(INNER).is_none() {
            // The Pictures folder is found through HOME, which every test here shares: this one runs again in a process with its own.
            let home = std::env::temp_dir().join(format!("tapedeck-story-{}", std::process::id()));
            std::fs::create_dir_all(&home).unwrap();
            let me = format!("{}::a_second_weeks_story_keeps_the_first_picture", module_path!().split_once("::").unwrap().1);
            let mut test = std::process::Command::new(std::env::current_exe().unwrap());
            let out = test.args(["--exact", &me, "--nocapture"]).env("HOME", &home).env(INNER, "1").output().unwrap();
            let _ = std::fs::remove_dir_all(&home);
            let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert!(out.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        let save = |shade: u8| {
            let shot = window::Screenshot::new(vec![shade; 64 * 64 * 4], Size::new(64, 64), 1.0);
            save_story(&shot, Size::new(64.0, 64.0), Size::new(32.0, 32.0), "This week", 5).unwrap()
        };
        let first = save(10);
        let before = std::fs::read(&first).unwrap();
        let second = save(200);
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), before, "last week's picture is still last week's");
    }

    /// What the server refused is said and then goes away, like every other message.
    #[test]
    fn a_refused_setting_shows_a_message_that_leaves() {
        let no = || "server said 500".to_owned();
        let mut stay = Vec::new();
        for answer in [
            Message::PrivacySettingsSaved(0, false, None, Err(no())),
            Message::DataExported(0, Err(no())),
            Message::TasteReset(0, Err(no())),
            Message::ProxyTested(0, Err(no())),
            Message::ProxySaved(0, Err(no())),
        ] {
            let (mut app, _) = test_app();
            let timer = app.update(answer).units();
            let (_, said, _) = app.toast.take().expect("a message");
            assert!(said.ends_with(": server said 500"), "{said}");
            if timer == 0 {
                stay.push(said);
            }
        }
        assert!(stay.is_empty(), "nothing takes these away: {stay:?}");
    }

    #[test]
    fn copy_link_needs_a_link() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::CopyLink(song("v1", "c")));
        assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t == "Link copied"));
        let _ = app.update(Message::CopyLink(Track { title: "x".into(), ..Default::default() }));
        assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t == "This has no link to share"));
    }

    #[test]
    fn shift_cmd_k_does_not_open_the_pane() {
        let (mut app, _) = test_app();
        let _ = app.update(press("k", Modifiers::COMMAND | Modifiers::SHIFT));
        assert!(!app.palette.open);
        let _ = app.update(press("k", Modifiers::COMMAND));
        assert!(app.palette.open);
    }

    #[test]
    fn go_and_hide_shortcuts_work_outside_the_pane() {
        let (mut app, _) = test_app();
        let t = Track { album_id: Some("MPREb_a".into()), artist_id: Some("UCx".into()), ..song("v1", "c") };
        let _ = app.update(Message::PlayList(vec![t], 0));
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        let _ = app.update(press("a", cs));
        assert_eq!(app.route, Route::Album("MPREb_a".into()));
        let _ = app.update(press("g", cs));
        assert_eq!(app.route, Route::Artist("UCx".into()));
        let who = WhoAmI { scope: "owner".into(), account: "owner".into(), ..Default::default() };
        let _ = app.update(Message::WhoAmILoaded(0, Ok(who)));
        assert!(app.update(press("p", cs)).units() > 0);
    }

    #[test]
    fn number_shortcuts_open_every_page() {
        let (mut app, _) = test_app();
        for (k, want) in [
            ("4", Route::History),
            ("5", Route::Activity),
            ("6", Route::Privacy),
            ("7", Route::Settings), // nobody signed in who manages a server
            ("1", Route::Discover),
            (",", Route::Settings),
            ("2", Route::Library),
            ("3", Route::Likes),
        ] {
            let _ = app.update(press(k, Modifiers::COMMAND));
            assert_eq!(app.route, want, "⌘{k}");
        }
    }

    #[test]
    fn youtube_music_links_open_from_the_pane() {
        for (q, want) in [
            ("https://music.youtube.com/browse/MPREb_abc123", Route::Album("MPREb_abc123".into())),
            ("https://music.youtube.com/channel/UCabcdefghijklmnopqrstuv", Route::Artist("UCabcdefghijklmnopqrstuv".into())),
            ("MPREb_abc123", Route::Album("MPREb_abc123".into())),
            ("PLx1y2abcdefgh", Route::Playlist("PLx1y2abcdefgh".into())),
        ] {
            let (mut app, _) = test_app();
            let _ = app.update(Message::CommandPalette(true));
            let _ = app.update(Message::SearchInput(q.into()));
            let _ = app.update(Message::PaletteRun);
            assert_eq!(app.route, want, "{q}");
        }
        // A pasted playlist link imports on ↵; its second action still opens the YouTube Music page.
        let (mut app, _) = test_app();
        let _ = app.update(Message::CommandPalette(true));
        let _ = app.update(Message::SearchInput("https://music.youtube.com/playlist?list=PLx1y2&si=q".into()));
        let _ = app.update(Message::PaletteAction(1));
        assert_eq!(app.route, Route::Playlist("PLx1y2".into()));
    }

    #[test]
    fn starts_at_half_volume_without_a_saved_one() {
        let (app, calls) = test_app();
        assert_eq!(app.volume, 0.5);
        assert_eq!(calls.borrow().volumes.last(), Some(&0.5));
    }

    #[test]
    fn saved_volume_comes_back_and_a_drag_saves_once() {
        let saved = Rc::new(RefCell::new(Vec::new()));
        let (mut app, calls) = test_app_with(Store { volume: Some(0.3), saved: saved.clone(), ..Default::default() });
        assert_eq!(app.volume, 0.3);
        assert_eq!(calls.borrow().volumes.last(), Some(&0.3));
        let _ = app.update(Message::Volume(0.2));
        let _ = app.update(Message::Volume(0.25));
        // The first change's timer fires after a newer change: nothing is written.
        let _ = app.update(Message::SaveVolume(1));
        assert!(saved.borrow().is_empty());
        let _ = app.update(Message::SaveVolume(2));
        assert_eq!(*saved.borrow(), [0.25]);
    }

    #[test]
    fn dragging_the_seek_rail_seeks_once_on_release() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        for i in 0..10 {
            let _ = app.update(crate::widgets::seek_moved(10.0 + i as f64));
        }
        assert!(calls.borrow().seeks.is_empty(), "seeked {} times during the drag", calls.borrow().seeks.len());
        assert_eq!(app.shown_position(), 19.0);
        let _ = app.update(Message::SeekRelease);
        assert_eq!(calls.borrow().seeks, [19.0]);
        assert_eq!(app.shown_position(), 19.0);
        // A second release with no drag in between seeks nothing more.
        let _ = app.update(Message::SeekRelease);
        assert_eq!(calls.borrow().seeks.len(), 1);
    }

    /// The next song starts while the seek bar is held: the drag was for the song before, so letting go leaves this one alone.
    #[test]
    fn a_seek_drag_ends_with_its_song() {
        use crate::social::Msg as So;
        for (jam, moves_on) in [(false, false), (false, true), (true, false), (true, true)] {
            let (mut app, calls) = test_app();
            if jam {
                let _ = app.update(so(So::Entered(false, Ok(jam_state(1, 0, false, 1_000.0)))));
            } else {
                let _ = app.update(Message::PlayList(vec![song("a", "c"), song("b", "c")], 0));
            }
            let _ = app.update(crate::widgets::seek_moved(130.0));
            assert_eq!(app.shown_position(), 130.0);
            if jam {
                let _ = app.update(so(So::Polled("jam-1".into(), Ok(jam_state(2, 1, false, 0.0)))));
            } else {
                play_to_the_end(&mut app, &calls);
            }
            assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("b"));
            // The pointer may still move before the button comes up.
            if moves_on {
                let _ = app.update(crate::widgets::seek_moved(131.0));
            }
            assert_eq!(app.shown_position(), app.position, "the bar shows the song that plays");
            let seeks = calls.borrow().seeks.clone();
            let asked = app.update(Message::SeekRelease).units();
            assert_eq!((&calls.borrow().seeks, asked), (&seeks, 0), "the next song jumped (jam: {jam}, moved: {moves_on})");
            // The next drag works as ever.
            let _ = app.update(crate::widgets::seek_moved(20.0));
            let _ = app.update(Message::SeekRelease);
            assert_eq!(calls.borrow().seeks.last(), Some(&20.0));
        }
        // Repeat One starts the same song again: going back to that place is still what the hand is doing.
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("a", "c")], 0));
        app.queue.set_repeat(Repeat::One);
        let _ = app.update(crate::widgets::seek_moved(130.0));
        play_to_the_end(&mut app, &calls);
        let _ = app.update(Message::SeekRelease);
        assert_eq!(calls.borrow().seeks, [130.0]);
    }

    #[test]
    fn row_menus_act_on_their_row() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::LibraryLoaded(0, Ok((0..5).map(|i| song(&format!("r{i}"), "c")).collect())));
        let _ = app.update(Message::PlayRow(0));
        let _ = app.update(Message::OpenMenu(Some(Menu::Row(3))));
        let _ = app.view();
        let _ = app.update(Message::RowAction(3, RowAct::PlayNext));
        assert_eq!(app.menu, None);
        let ids: Vec<&str> = app.queue.tracks().iter().filter_map(|t| t.video_id.as_deref()).collect();
        assert_eq!(&ids[..2], ["r0", "r3"]);
        // Undo answers: files removed, or 409 while the job still runs.
        let _ = app.update(Message::Undone(Ok(2)));
        assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t == "Removed 2 files"));
        let _ = app.update(Message::Undone(Err("server said 409".into())));
        assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t.starts_with("That download is still running")));
    }

    /// "Undo this download" stands in the menu of one song and deletes the files of every song that came with it: it says
    /// how many and waits for a second press.
    #[test]
    fn undoing_a_download_from_a_songs_menu_asks_first() {
        let (mut app, _) = test_app();
        let who = WhoAmI { scope: "owner".into(), account: "owner".into(), ..Default::default() };
        let _ = app.update(Message::WhoAmILoaded(0, Ok(who)));
        let _ = app.update(Message::Go(Route::Library));
        let rows = [("a", 7), ("b", 7), ("c", 8), ("d", 7)].map(|(id, job)| Track { job: Some(job), ..song(id, "c") });
        let _ = app.update(Message::LibraryLoaded(0, Ok(rows.to_vec())));
        let undo = |app: &mut App| app.update(Message::RowAction(0, RowAct::Undo(7))).units();
        // Closed and opened again, it starts over.
        for _ in 0..2 {
            let _ = app.update(Message::OpenMenu(None));
            let _ = app.update(Message::OpenMenu(Some(Menu::Row(0))));
            assert_eq!(app.undo_label(7), "Undo this download");
            assert_eq!(undo(&mut app), 0, "three files are deleted and nobody was asked");
            assert_eq!((app.menu, app.undo_label(7).as_str()), (Some(Menu::Row(0)), "Delete 3 files?"));
            let _ = app.view();
        }
        assert_eq!((undo(&mut app), app.menu), (1, None));
    }

    /// Play next on a song Autoplay had picked makes it the listener's: the Queue page keeps it and the rest of the list under
    /// "Next up", with their count, handles and Clear queue.
    #[test]
    fn play_next_on_an_autoplay_pick_keeps_the_list_under_next_up() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::PlayList(vec![song("a", "c"), song("b", "c"), song("c", "c")], 0));
        let g = app.queue.generation();
        let _ = app.update(Message::AutoplayLoaded(0, g, Ok(vec![song("p1", "c"), song("p2", "c")])));
        assert_eq!(app.manual_upcoming(), 2);
        let _ = app.update(Message::Enqueue(song("p2", "c"), true));
        assert_eq!(app.manual_upcoming(), 3, "p2, b and c");
    }

    fn search_result() -> SearchAll {
        let artist = Track { title: "Don Toliver".into(), kind: Kind::Artist, artist_id: Some("UCd".into()), ..Default::default() };
        let album = Track { title: "Love Sick".into(), kind: Kind::Album, album_id: Some("MPREa".into()), ..Default::default() };
        SearchAll {
            songs: (0..6).map(|i| song(&format!("s{i}"), "c")).collect(),
            albums: vec![album; 9],
            artists: vec![artist; 3],
            playlists: vec![],
        }
    }

    #[test]
    fn search_page_shows_results_and_strips_page() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::SearchInput("don".into()));
        let _ = app.update(Message::SearchDone(1, Ok(search_result())));
        // The pane offers the Search page after the results.
        let items = palette::items(&app);
        assert_eq!(&items[items.len() - 2..], [PItem::ShowAll, PItem::Import]);
        let _ = app.update(Message::Go(Route::Search));
        assert_eq!(app.route, Route::Search);
        let _ = app.view();
        // Each kind filter draws (songs as rows, albums and artists as a grid).
        for f in [Filter::Songs, Filter::Albums, Filter::Artists] {
            app.palette.filter = f;
            let _ = app.view();
        }
        // Switching to Spotify source clears stale results and renders playlists shelf cleanly.
        app.palette.filter = Filter::All;
        let _ = app.update(Message::SearchSource(palette::SearchSource::Spotify));
        assert_eq!(app.search_source, palette::SearchSource::Spotify);
        let pl = Track {
            title: "Late Night Vibes".into(),
            kind: Kind::Playlist,
            playlist_id: Some("spotify:playlist:4444444444444444444444".into()),
            ..Default::default()
        };
        let mut with_pl = search_result();
        with_pl.playlists = vec![pl.clone()];
        let seq = app.search_seq;
        let _ = app.update(Message::SearchDone(seq, Ok(with_pl)));
        assert_eq!(app.search.ready().map(|s| s.playlists.len()), Some(1));
        assert!(palette::items(&app).contains(&PItem::Playlist(0)));
        assert_eq!(pl.share_link().as_deref(), Some("https://open.spotify.com/playlist/4444444444444444444444"));
        let _ = app.view();
        // No results.
        let _ = app.update(Message::SearchInput("zzzz".into()));
        let _ = app.update(Message::SearchDone(2, Ok(SearchAll::default())));
        let _ = app.view();
    }

    fn album() -> Album {
        Album {
            album_id: "MPREa".into(),
            title: "HARDSTONE PSYCHO".into(),
            year: Some("2024".into()),
            artists: vec!["Don Toliver".into()],
            cover: Some("hero".into()),
            tracks: (0..20)
                .map(|i| Track { duration: Some(180), artist_id: Some("UCd".into()), owned: i == 1, ..song(&format!("a{i}"), "c") })
                .collect(),
        }
    }

    #[test]
    fn a_failed_refresh_keeps_the_page_already_shown() {
        let (mut app, _) = test_app();
        // Album: opened again from the cache, then its refresh fails (⌘R or the re-ask on entering).
        let _ = app.update(Message::Go(Route::Album("MPREa".into())));
        let _ = app.update(Message::AlbumLoaded(0, Ok(album())));
        let _ = app.update(Message::Go(Route::Discover));
        let _ = app.update(Message::Go(Route::Album("MPREa".into())));
        assert!(matches!(app.album, Load::Ready(_)), "the cached album shows at once");
        let _ = app.update(Message::AlbumLoaded(0, Err("502 Bad Gateway: upstream".into())));
        assert!(matches!(app.album, Load::Ready(_)), "a failed refresh must not blank the album");
        // Library and Likes keep their rows the same way.
        let _ = app.update(Message::LibraryLoaded(0, Ok(vec![song("r1", "c")])));
        let _ = app.update(Message::LibraryLoaded(0, Err("502 Bad Gateway".into())));
        assert!(matches!(app.library, Load::Ready(_)));
        let _ = app.update(Message::LikesLoaded(0, Ok(vec![song("l1", "c")])));
        let _ = app.update(Message::LikesLoaded(0, Err("502 Bad Gateway".into())));
        assert!(matches!(app.likes, Load::Ready(_)));
        // A first load that fails still shows the error.
        let _ = app.update(Message::Go(Route::Album("MPREother".into())));
        let _ = app.update(Message::AlbumLoaded(0, Err("404 Not Found".into())));
        assert!(matches!(app.album, Load::Failed(_)));
    }

    #[test]
    fn album_page_plays_queues_and_downloads_the_album() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Album("MPREa".into())));
        let _ = app.view();
        let _ = app.update(Message::AlbumLoaded(0, Ok(album())));
        // The hero cover is fetched first.
        assert!(app.covers.is_in_flight(&("hero".into(), PX_LARGE)));
        let _ = app.view();
        // ↵ plays the album from track 1.
        let _ = app.update(Message::Key(
            keyboard::Event::KeyPressed {
                key: K::Named(Named::Enter),
                modified_key: K::Named(Named::Enter),
                physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
                location: keyboard::Location::Standard,
                modifiers: Modifiers::default(),
                text: None,
                repeat: false,
            },
            false,
        ));
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("a0"));
        let _ = app.view();
        // ⌘D downloads the whole album.
        let _ = app.update(press("d", Modifiers::COMMAND));
        assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t == "Downloading: HARDSTONE PSYCHO"));
    }

    #[test]
    fn play_next_all_keeps_the_page_order() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::PlayList(vec![song("now", "c"), song("later", "c")], 0));
        let _ = app.update(Message::PlayNextAll(vec![song("p1", "c"), song("p2", "c"), song("p3", "c")]));
        let ids: Vec<&str> = app.queue.tracks().iter().filter_map(|t| t.video_id.as_deref()).collect();
        assert_eq!(ids, ["now", "p1", "p2", "p3", "later"]);
    }

    #[test]
    fn artist_page_loads_its_photo_and_shelves() {
        let (mut app, _) = test_app();
        let card = |i: usize| Track { title: format!("al{i}"), kind: Kind::Album, album_id: Some(format!("MPRE{i}")), cover: Some(format!("al{i}")), ..Default::default() };
        let a = Artist {
            artist_id: "UCd".into(),
            name: "Don Toliver".into(),
            cover: Some("photo".into()),
            songs: (0..5).map(|i| song(&format!("s{i}"), "c")).collect(),
            albums: (0..10).map(card).collect(),
            singles: Vec::new(),
            related: Vec::new(),
        };
        let _ = app.update(Message::Go(Route::Artist("UCd".into())));
        let _ = app.view();
        let _ = app.update(Message::ArtistLoaded(0, Ok(a)));
        assert!(app.covers.is_in_flight(&("photo".into(), PX_LARGE)));
        let _ = app.view();
        // ↵ plays the top songs.
        let _ = app.update(Message::PlayRow(0));
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("s0"));
    }

    /// A page left alone loses its large cover to those of the songs played since. Shown again, it asks for it.
    #[test]
    fn a_page_shown_again_asks_for_its_large_cover() {
        let loaded = |id: &str, m: Message, page: Route| {
            let (mut app, _) = test_app();
            let _ = app.update(Message::Go(page));
            let _ = app.update(m);
            let _ = app.update(Message::Go(Route::Discover));
            (id.to_owned(), app, Message::Back)
        };
        let artist = Artist {
            artist_id: "UCd".into(),
            name: "Don Toliver".into(),
            cover: Some("photo".into()),
            songs: Vec::new(),
            albums: Vec::new(),
            singles: Vec::new(),
            related: Vec::new(),
        };
        let list = Playlist { playlist_id: "PL1".into(), title: "Mine".into(), cover: Some("list".into()), tracks: Vec::new() };
        // A paused song, when the right column opens and in the search pane; and the person's picture.
        let paused = |then: Message| {
            let (mut app, _) = test_app();
            let _ = app.update(Message::PlayList(vec![song("v1", "playing")], 0));
            ("playing".to_owned(), app, then)
        };
        let me = serde_json::json!({ "scope": "owner", "account": "owner", "username": "maya", "role": "owner", "avatar": "face" });
        let (mut app, _) = test_app();
        let _ = app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(me).unwrap())));
        let mut missing = Vec::new();
        for (cover, mut app, then) in [
            loaded("hero", Message::AlbumLoaded(0, Ok(album())), Route::Album("MPREa".into())),
            loaded("photo", Message::ArtistLoaded(0, Ok(artist)), Route::Artist("UCd".into())),
            loaded("list", Message::PlaylistLoaded(0, Ok(list)), Route::Playlist("PL1".into())),
            paused(Message::ToggleColumn),
            paused(Message::CommandPalette(true)),
            ("face".to_owned(), app, Message::Go(Route::Profile)),
        ] {
            let large = |c: String| (c, PX_LARGE);
            for c in std::iter::once(cover.clone()).chain((0..40).map(|i| format!("since{i}"))) {
                app.covers.arrived(large(c), Ok(iced::widget::image::Handle::from_rgba(1, 1, vec![0u8; 4])));
            }
            assert!(!app.covers.is_wanted(&large(cover.clone())), "{cover} made room");
            let _ = app.update(then);
            if !app.covers.is_wanted(&large(cover.clone())) {
                missing.push(cover);
            }
        }
        assert!(missing.is_empty(), "not asked for again: {missing:?}");
    }

    #[test]
    fn library_filter_matches_title_artist_and_album() {
        let rows = vec![
            Track { title: "Let It Happen".into(), artists: vec!["Tame Impala".into()], album: Some("Currents".into()), ..song("a", "c") },
            Track { title: "Nangs".into(), artists: vec!["Tame Impala".into()], album: Some("Currents".into()), ..song("b", "c") },
            Track { title: "BAD!".into(), artists: vec!["XXXTENTACION".into()], album: Some("Skins".into()), ..song("c", "c") },
        ];
        let titles = |q: &str| filter_rows(&rows, q).into_iter().map(|t| t.title).collect::<Vec<_>>();
        assert_eq!(titles("nangs"), ["Nangs"]);
        assert_eq!(titles("TAME"), ["Let It Happen", "Nangs"]);
        assert_eq!(titles("skins"), ["BAD!"]);
        assert_eq!(titles("  "), ["Let It Happen", "Nangs", "BAD!"]);
        // The Library page plays from the filtered rows.
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::LibraryLoaded(0, Ok(rows.clone())));
        let _ = app.update(Message::LibraryFilter("skins".into()));
        let _ = app.view();
        let _ = app.update(Message::PlayRow(0));
        assert_eq!(app.queue.current().map(|t| t.title.as_str()), Some("BAD!"));
        let _ = app.update(Message::LibraryFilter("nothing like this".into()));
        let _ = app.view();
    }

    #[test]
    fn unliking_on_likes_fades_the_row_then_drops_it() {
        let (mut app, _) = test_app();
        let liked = |id: &str| Track { liked: true, ..song(id, "c") };
        let _ = app.update(Message::Go(Route::Likes));
        let _ = app.update(Message::LikesLoaded(0, Ok(vec![liked("l1"), liked("l2")])));
        let _ = app.update(Message::Like(liked("l1")));
        let _ = app.update(Message::LikeSaved(0, Box::new(liked("l1")), false, Ok(())));
        assert!(app.unliked.contains_key("l1"));
        let _ = app.view();
        // Still there while it fades.
        let _ = app.update(Message::LikesPrune);
        assert_eq!(app.likes.ready().map(|l| l.len()), Some(2));
        // After the fade it leaves the list.
        app.unliked.insert("l1".into(), Instant::now() - motion::ROW_OUT);
        let _ = app.update(Message::LikesPrune);
        assert_eq!(app.likes.ready().map(|l| l.iter().map(|t| t.title.as_str()).collect::<Vec<_>>()), Some(vec!["l2"]));
        // Gone to another page before the server had it: the sidebar's count goes down all the same, and what is pointed
        // at on that page keeps its buttons.
        let _ = app.update(Message::Like(liked("l2")));
        let _ = app.update(Message::Go(Route::Discover));
        let _ = app.update(Message::LikeSaved(0, Box::new(liked("l2")), false, Ok(())));
        app.unliked.values_mut().for_each(|since| *since -= motion::ROW_OUT);
        app.hover = Some(Hover::Quick(0));
        let _ = app.update(Message::LikesPrune);
        assert_eq!((app.likes.ready().map(Vec::len), app.hover), (Some(0), Some(Hover::Quick(0))));
    }

    /// Runs a task until the server has answered (nothing listens at the tests' address, so it refuses), and passes that on.
    fn refused(app: &mut App, task: Task<Message>) {
        use iced::futures::StreamExt;
        let mut out = iced_runtime::task::into_stream(task).expect("something to run");
        let runtime = iced::executor::Default::new().unwrap();
        loop {
            match runtime.block_on(out.next()).expect("an answer") {
                // Windows takes about as long to refuse as a toast stays.
                iced_runtime::Action::Output(Message::ToastExpired(_)) => {}
                iced_runtime::Action::Output(m) => {
                    let _ = app.update(m);
                    return;
                }
                _ => {}
            }
        }
    }

    /// A like the server never got is not shown as saved, as with "Don't recommend this": the heart goes back, the toast says
    /// so, and on Liked Songs the row stays.
    #[test]
    fn a_like_that_was_not_saved_is_taken_back() {
        for was in [false, true] {
            let (mut app, _) = test_app();
            let t = Track { liked: was, ..song("a", "c") };
            let _ = app.update(Message::Go(Route::Likes));
            let _ = app.update(Message::LikesLoaded(0, Ok(vec![t.clone(), song("b", "c")])));
            let task = app.update(Message::Like(t.clone()));
            assert_eq!(app.is_liked(&t), !was, "the heart answers at once");
            refused(&mut app, task);
            assert_eq!(app.is_liked(&t), was, "a heart for something that was lost");
            assert!(app.toast.as_ref().is_some_and(|(_, said, _)| said.starts_with("Not saved: ")), "{:?}", app.toast);
            assert!(app.unliked.is_empty(), "the row does not leave");
        }
    }

    /// One request a song at a time: a heart pressed again waits for the answer to the first, so the server ends with what
    /// the heart shows.
    #[test]
    fn a_heart_pressed_again_is_saved_as_it_shows() {
        let (mut app, _) = test_app();
        let t = song("a", "c");
        let press = |app: &mut App| app.update(Message::Like(t.clone())).units();
        let answer = |app: &mut App, on, r| app.update(Message::LikeSaved(0, Box::new(t.clone()), on, r)).units();
        assert_eq!((press(&mut app), press(&mut app)), (2, 1), "the request and the toast, then only the toast");
        assert_eq!(answer(&mut app, true, Ok(())), 1, "now the unlike goes");
        assert_eq!(answer(&mut app, false, Ok(())), 1, "nothing more goes: only the row leaves Liked Songs");
        // The first one refused: the server has what the heart shows, so there is nothing to send or to say.
        let _ = (press(&mut app), press(&mut app));
        assert_eq!(answer(&mut app, true, Err("server said 500".into())), 0);
        assert!(!app.is_liked(&t));
        // Turned down before the answer: nothing goes after that.
        let _ = press(&mut app);
        let _ = app.update(Message::NotForMe(Box::new(t.clone())));
        assert_eq!(answer(&mut app, true, Ok(())), 0);
        // The sign-in was ended elsewhere.
        let _ = press(&mut app);
        let _ = answer(&mut app, true, Err("signed out (401)".into()));
        assert_eq!(app.route, Route::Login);
        // Pressed while Undo of "Don't recommend this" is on its way: that goes first, then what the heart shows.
        let (mut app, _) = test_app();
        let _ = app.update(Message::NotForMe(Box::new(t.clone())));
        let _ = app.update(Message::TurnedDown(0, Box::new(t.clone()), Ok(())));
        assert_eq!((app.update(Message::NotForMeUndo).units(), press(&mut app)), (1, 1), "the undo, then only the toast");
        assert_eq!(app.update(Message::TakenBack(0, Box::new(t.clone()), false, Ok(()))).units(), 1, "now the like goes");
        assert_eq!(answer(&mut app, true, Ok(())), 0);
        assert!(app.is_liked(&t));
    }

    /// "Recommend again" in Settings doesn't like the song, even when its heart here is older than the "no" from the phone.
    #[test]
    fn a_song_recommended_again_is_not_liked() {
        let (mut app, _) = test_app();
        let t = song("a", "c");
        let taken_back = || Message::TakenBack(0, Box::new(t.clone()), false, Ok(()));
        let _ = app.update(Message::Like(t.clone()));
        let _ = app.update(Message::LikeSaved(0, Box::new(t.clone()), true, Ok(())));
        assert_eq!(app.update(Message::TakeBack(Box::new(t.clone()))).units(), 2, "the request and the toast");
        assert_eq!(app.update(taken_back()).units(), 0, "a like nobody pressed");
        assert!(!app.is_liked(&t));
        // A heart pressed before the answer still goes after it.
        let _ = app.update(Message::TakeBack(Box::new(t.clone())));
        assert_eq!(app.update(Message::Like(t.clone())).units(), 1, "only the toast");
        assert_eq!(app.update(taken_back()).units(), 1, "now the like goes");
        assert!(app.is_liked(&t));
    }

    /// A heart changed on the phone after it was changed here: Liked Songs from the server puts it right.
    #[test]
    fn a_like_changed_on_another_device_shows_here() {
        for on_phone in [true, false] {
            let (mut app, _) = test_app();
            let t = Track { liked: on_phone, ..song("l1", "c") };
            let list = |on: bool| Message::LikesLoaded(0, Ok(if on { vec![Track { liked: true, ..song("l1", "c") }] } else { Vec::new() }));
            let saved = || Message::LikeSaved(0, Box::new(t.clone()), !on_phone, Ok(()));
            let _ = app.update(Message::Go(Route::Likes));
            let _ = app.update(Message::Like(t.clone()));
            assert_eq!(app.is_liked(&t), !on_phone);
            // A list read before the press was saved doesn't turn the heart back, whichever answer comes first.
            let _ = app.update(list(on_phone));
            assert_eq!(app.is_liked(&t), !on_phone, "on its way");
            let _ = app.update(saved());
            let _ = app.update(list(on_phone));
            assert_eq!(app.is_liked(&t), !on_phone, "asked for before the press");
            // Changed back on the phone, and Liked Songs opened again here.
            let _ = app.update(Message::Go(Route::Discover));
            let _ = app.update(Message::Go(Route::Likes));
            let _ = app.update(list(on_phone));
            assert_eq!(app.is_liked(&t), on_phone, "the server knows better now");
        }
    }

    /// Undo of "Don't recommend this" sends the like once more: a list read before it was saved doesn't empty the heart.
    #[test]
    fn a_like_given_back_by_undo_stays() {
        let (mut app, _) = test_app();
        let t = Track { liked: true, ..song("l1", "c") };
        let without_it = || Message::LikesLoaded(0, Ok(Vec::new()));
        let _ = app.update(Message::NotForMe(Box::new(t.clone())));
        let _ = app.update(Message::TurnedDown(0, Box::new(t.clone()), Ok(())));
        let _ = app.update(Message::NotForMeUndo);
        let _ = app.update(Message::Go(Route::Likes));
        let _ = app.update(without_it());
        assert!(app.is_liked(&t), "on its way");
        let _ = app.update(Message::TakenBack(0, Box::new(t.clone()), true, Ok(())));
        let _ = app.update(Message::Go(Route::Discover));
        let _ = app.update(Message::Go(Route::Likes));
        let _ = app.update(without_it());
        assert!(!app.is_liked(&t), "unliked on another device since");
    }

    /// The owner token of the server's own computer opens no encrypted history: the app asks for the password instead
    /// of playing on while every play and like is refused.
    #[test]
    fn a_locked_history_asks_for_the_password() {
        let who = |locked: bool| -> WhoAmI {
            serde_json::from_value(serde_json::json!({
                "scope": "owner", "account": "owner", "username": "maya", "role": "owner", "history_encrypted": true, "history_locked": locked
            }))
            .unwrap()
        };
        let (mut app, calls) = test_app();
        let _ = app.update(Message::WhoAmILoaded(0, Ok(who(false))));
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        assert_eq!(app.route, Route::Discover, "signed in with the password: all is well");
        // Encrypted on the web while music plays here: the next play is refused, so the app asks what it may open.
        assert_eq!(app.update(Message::Reported(0, Ok(()))).units(), 0);
        assert_eq!(app.update(Message::Reported(0, Err("server said 403".into()))).units(), 1);
        // A page is refused for the same reason.
        assert_eq!(app.update(Message::HistoryLoaded(0, Err("server said 500".into()))).units(), 0);
        assert_eq!(app.update(Message::HistoryLoaded(0, Err("server said 403".into()))).units(), 1);
        let _ = app.update(Message::WhoAmILoaded(0, Ok(who(true))));
        assert_eq!(app.route, Route::Login);
        assert!(app.login.3.as_deref().is_some_and(|e| e.contains("encrypted")), "it says why: {:?}", app.login.3);
        assert!(app.queue.current().is_none() && calls.borrow().paused);
    }

    /// A new password, encryption or an admin ended this session from another device. What the app asks by itself while a page
    /// just stays open is enough to say so, instead of one song after the other that "could not be loaded".
    #[test]
    fn a_session_ended_elsewhere_leads_to_the_sign_in_page_and_says_why() {
        for (e, out) in [("signed out (401)", true), ("server said 500", false)] {
            for k in 0..4 {
                let (mut app, calls) = test_app();
                let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
                let _ = app.update(match k {
                    0 => Message::Reported(0, Err(e.into())),
                    1 => so(crate::social::Msg::Jams(Err(e.into()))),
                    2 => Message::WhoAmILoaded(0, Err(e.into())),
                    _ => Message::HistoryLoaded(0, Err(e.into())),
                });
                assert_eq!((app.route == Route::Login, app.login.3.is_some()), (out, out), "answer {k}: {e}");
                assert_eq!(app.queue.current().is_none() && calls.borrow().paused, out, "answer {k}: {e}");
            }
        }
        // A song's stream only gives a number, and nothing else may be asked for a while: the app asks who this is.
        let asks = |e: &str| {
            let (mut app, calls) = test_app();
            let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
            {
                let mut c = calls.borrow_mut();
                (c.error, c.finished) = (Some(e.into()), true);
            }
            app.update(Message::Tick(Instant::now())).units()
        };
        assert_eq!(asks("server said 401"), asks("server said 500") + 1);
    }

    fn entry(id: i64, ts: f64) -> HistoryEntry {
        HistoryEntry {
            id,
            ts,
            video_id: Some(format!("h{id}")),
            title: format!("song {id}"),
            artist: Some("A".into()),
            artists: vec!["A".into()],
            album: None,
            cover: Some(format!("c{id}")),
            event: "finish".into(),
        }
    }

    #[test]
    fn a_history_entry_plays_as_the_song_by_each_of_its_artists() {
        let played = |artists: &str| {
            let e = format!(r#"{{"id": 1, "ts": 0.5, "title": "Duet", "artist": "Ann, Bo"{artists}, "event": "play"}}"#);
            history_track(&serde_json::from_str(&e).unwrap()).artists
        };
        assert_eq!(played(r#", "artists": ["Ann", "Bo"]"#), ["Ann", "Bo"]);
        assert_eq!(played(""), ["Ann, Bo"], "all an older server says");
    }

    #[test]
    fn history_groups_days_and_removes_rows() {
        let (mut app, _) = test_app();
        let now = crate::when::now_secs();
        let _ = app.update(Message::Go(Route::History));
        let _ = app.view();
        let _ = app.update(Message::HistoryLoaded(0, Ok(vec![entry(3, now), entry(2, now - 1.0), entry(1, now - 3.0 * 86_400.0)])));
        assert_eq!(app.history_rows.len(), 5);
        assert_eq!(app.history_rows[0], HRow::Day("Today".into()));
        assert!(matches!(&app.history_rows[3], HRow::Day(d) if d != "Today" && d != "Yesterday"));
        let _ = app.view();
        // Arrow keys focus entries; Delete removes the focused one.
        let arrow = |n: Named| {
            Message::Key(
                keyboard::Event::KeyPressed {
                    key: K::Named(n),
                    modified_key: K::Named(n),
                    physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
                    location: keyboard::Location::Standard,
                    modifiers: Modifiers::default(),
                    text: None,
                    repeat: false,
                },
                false,
            )
        };
        let _ = app.update(arrow(Named::ArrowDown));
        let _ = app.update(arrow(Named::ArrowDown));
        assert_eq!(app.history_focus, Some(1));
        let _ = app.update(arrow(Named::Delete));
        let ids: Vec<i64> = app.history_list.ready().unwrap().iter().map(|e| e.id).collect();
        assert_eq!(ids, [3, 1]);
        // Clear asks once, then clears.
        let _ = app.update(Message::HistoryClear);
        assert!(app.history_confirm && app.history_list.ready().is_some_and(|l| l.len() == 2));
        let _ = app.update(Message::HistoryClear);
        assert!(app.history_list.ready().is_some_and(|l| l.is_empty()) && app.history_rows.is_empty());
        let _ = app.view();
    }

    /// Songs taken out of the listening history leave Home and the pages opened from it as well.
    #[test]
    fn songs_taken_out_of_the_history_leave_home() {
        let played = |cover: &str| Feed {
            generated: 0.0,
            cold_start: false,
            shelves: vec![tapedeck_core::Shelf {
                id: "recently-played".into(),
                title: "Recently played".into(),
                subtitle: None,
                items: vec![song("h1", cover), song("h2", cover)],
            }],
            start_with_song: Vec::new(),
        };
        for (change, page) in [
            (vec![Message::HistoryRemove(1)], Route::Discover),
            (vec![Message::HistoryClear, Message::HistoryClear], Route::Shelf("recently-played".into())),
        ] {
            let (mut app, _) = test_app();
            let _ = app.update(Message::FeedLoaded(0, 1, Ok(played("old"))));
            let _ = app.update(Message::NotForMe(Box::new(song("h2", "old"))));
            let _ = app.update(Message::Go(page.clone()));
            let _ = app.update(Message::Go(Route::History));
            let now = crate::when::now_secs();
            let _ = app.update(Message::HistoryLoaded(0, Ok(vec![entry(2, now), entry(1, now - 1.0)])));
            let older = app.feed_seq;
            for m in change {
                let _ = app.update(m);
            }
            let _ = app.update(Message::HistoryChanged(Ok(())));
            assert!(app.feed.ready().is_none(), "{page:?}: Home still holds them");
            // Neither the answer to an older request brings them back, nor Undo of "Don't recommend this".
            let _ = app.update(Message::FeedLoaded(0, older, Ok(played("old"))));
            let _ = app.update(Message::NotForMeUndo);
            assert!(app.feed.ready().is_none(), "{page:?}: they came back");
            let _ = app.update(Message::Back);
            assert_eq!(app.route, page);
            assert!(matches!(app.feed, Load::Loading), "{page:?}: the server is asked again");
            let _ = app.view();
            let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(played("new"))));
            assert!(app.feed.ready().is_some());
            if page != Route::Discover {
                assert!(app.covers.is_wanted(&("new".into(), PX_SMALL)), "the page's covers");
            }
        }
        // Back on Home before the server has answered.
        let (mut app, _) = test_app();
        let _ = app.update(Message::FeedLoaded(0, 1, Ok(played("old"))));
        let _ = app.update(Message::HistoryChanged(Ok(())));
        assert!(matches!(app.feed, Load::Loading));
    }

    /// The artists played most are made from the history too: what clears it takes them out of Your Library. An answer from
    /// before that, still on its way, does not bring the old Home back.
    #[test]
    fn artists_of_a_cleared_history_leave_your_library() {
        for (cleared, asked_before) in [
            (Message::HistoryChanged(Ok(())), false),
            (Message::HistoryChanged(Ok(())), true),
            (Message::TasteReset(0, Ok(Default::default())), false),
            (Message::TasteReset(0, Ok(Default::default())), true),
        ] {
            let (mut app, _) = test_app();
            let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(feed())));
            let _ = app.update(Message::ProfileLoaded(0, Ok(profile())));
            assert_eq!(app.side_artists.len(), 1);
            // The server has nothing played any more: Home and Profile both read this.
            let empty = serde_json::json!({ "account": "owner", "display_name": "rowan", "stats": {}, "generated": 0.0, "shelves": [] });
            app.client = answering("200 OK", empty).0;
            if asked_before {
                let _ = app.update(Message::RefreshFeed);
            }
            let late = Message::FeedLoaded(0, app.feed_seq, Ok(feed()));
            let work = app.update(cleared.clone());
            let then = if asked_before { app.update(late) } else { Task::none() };
            assert!(app.feed.ready().is_none(), "the Home from before is back: {cleared:?}");
            for m in run(Task::batch([work, then]), 2) {
                let _ = app.update(m);
            }
            assert!(app.side_artists.is_empty(), "SZA stays in Your Library: {cleared:?}, {asked_before}");
        }
    }

    /// Delete held on Listening history takes many songs out one after the other. Home is asked for once at a time, not after
    /// each of them: every request waits in the server for a new Home, and forty waiting ones leave it no thread for anybody.
    #[test]
    fn many_songs_taken_out_of_the_history_do_not_ask_for_home_each_time() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(feed())));
        let _ = app.update(Message::Go(Route::History));
        let now = crate::when::now_secs();
        let _ = app.update(Message::HistoryLoaded(0, Ok((1..=50).map(|i| entry(i, now - i as f64)).collect())));
        let asked = app.feed_seq;
        for id in 1..=50 {
            let _ = app.update(Message::HistoryRemove(id));
            let _ = app.update(Message::HistoryChanged(Ok(())));
        }
        assert_eq!(app.feed_seq, asked + 1, "requests for Home, all waiting at once");
        // The answer is from before the last song went: once more, and that one counts.
        let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(feed())));
        assert!(matches!(app.feed, Load::Loading), "Home still holds them");
        assert_eq!(app.feed_seq, asked + 2);
        let _ = app.update(Message::FeedLoaded(0, app.feed_seq, Ok(feed())));
        assert!(app.feed.ready().is_some());
    }

    fn jobs() -> Vec<Job> {
        let job = |id: i64, status: &str, done: u32, failed: u32, actor: &str| Job {
            id,
            status: status.into(),
            label: Some(format!("job {id}")),
            actor: Some(actor.into()),
            total: 20,
            done,
            added: None,
            failed,
            created: Some("2026-12-02T21:10:00.000000+00:00".into()),
            finished: (status != "running" && status != "queued").then(|| "2026-12-02T21:14:00+00:00".into()),
        };
        vec![job(6, "running", 7, 0, "owner"), job(5, "queued", 0, 0, "agent"), job(4, "failed", 18, 2, "owner"), job(3, "done", 20, 0, "agent"), job(2, "undone", 1, 0, "agent")]
    }

    #[test]
    fn activity_counts_busy_jobs_and_polls_only_then() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Activity));
        let _ = app.view();
        let _ = app.update(Message::JobsLoaded(app.session_gen, Ok(jobs())));
        assert_eq!(app.busy_jobs(), 2);
        let _ = app.view();
        // A failed poll keeps the list on screen.
        let _ = app.update(Message::JobsLoaded(app.session_gen, Err("network: timed out".into())));
        assert_eq!(app.busy_jobs(), 2);
        // Nothing left to wait for: no poll, no badge.
        let done: Vec<Job> = jobs().into_iter().filter(|j| j.status != "running" && j.status != "queued").collect();
        let _ = app.update(Message::JobsLoaded(app.session_gen, Ok(done)));
        assert_eq!(app.busy_jobs(), 0);
        let _ = app.view();
    }

    #[test]
    fn privacy_toggles_change_one_key_and_rules_go() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Privacy));
        let _ = app.view();
        let perms = Permissions { library: true, feed: false, likes: true, download: false, jobs: true, undo: "own".into() };
        let _ = app.update(Message::PermissionsLoaded(0, Ok(perms)));
        let rule = |id: i64, kind: &str| PrivateRule { id, kind: kind.into(), key: format!("k{id}"), r#ref: None, label: Some(format!("rule {id}")), created: None };
        let _ = app.update(Message::RulesLoaded(0, Ok(vec![rule(1, "song"), rule(2, "artist"), rule(3, "album")])));
        let _ = app.view();
        let _ = app.update(Message::SetPermission(Permission::Feed, true));
        let _ = app.update(Message::SetUndo("all"));
        let p = app.permissions.ready().unwrap();
        assert!(p.feed && p.library && !p.download && p.undo == "all");
        let _ = app.update(Message::RemoveRule(2));
        assert_eq!(app.rules.ready().unwrap().iter().map(|r| r.id).collect::<Vec<_>>(), [1, 3]);
        // An agent token gets 403 for the rules: the page still draws, read-only.
        let _ = app.update(Message::RulesLoaded(0, Err("server said 403".into())));
        let _ = app.view();
    }

    /// A server as old as the one in 0.5.2 can't clear the taste or hand out the data: the app says so, as it does for the picture.
    #[test]
    fn an_older_server_says_what_it_needs_an_update_for() {
        let (mut app, _) = test_app();
        for (answer, said) in [
            (Message::AvatarSaved(0, Err("server said 405".into())), "Update the server to use profile pictures."),
            (Message::TasteReset(0, Err("server said 405".into())), "Update the server to clear your taste."),
            (Message::DataExported(0, Err("server said 404".into())), "Update the server to download your data."),
            (Message::TasteReset(0, Err("server said 500".into())), "Reset failed: server said 500"),
            (Message::DataExported(0, Err("server said 500".into())), "Export failed: server said 500"),
        ] {
            let _ = app.update(answer);
            assert_eq!(app.toast.as_ref().map(|(_, t, _)| t.as_str()), Some(said));
        }
    }

    #[test]
    fn privacy_data_visitor_and_proxy_controls_roundtrip() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Privacy));
        let _ = app.update(Message::PrivacySettingsLoaded(
            app.session_gen,
            Ok(PrivacySettings { visitor_reporting: true, has_visitor_id: true }),
        ));
        let _ = app.update(Message::StatusLoaded(app.session_gen, Ok(status(true))));
        let _ = app.view();

        let _ = app.update(Message::SetVisitorReporting(false));
        assert_eq!(app.privacy_settings.ready().map(|p| p.visitor_reporting), Some(false));
        let _ = app.update(Message::ResetTaste);
        assert!(app.reset_taste_confirm);
        let _ = app.update(Message::ResetTaste);
        assert!(!app.reset_taste_confirm);
        let _ = app.update(Message::TasteReset(app.session_gen, Ok(ResetTasteResult { removed: 12, visitor_reset: true })));
        assert_eq!(app.privacy_settings.ready().map(|p| p.has_visitor_id), Some(false));

        // Toggling reporting when has_visitor_id == false must show the toggle toast, not "wiped".
        let _ = app.update(Message::PrivacySettingsSaved(
            app.session_gen,
            false,
            Some(true),
            Ok(PrivacySettings { visitor_reporting: false, has_visitor_id: false }),
        ));
        assert!(app.toast.as_ref().is_some_and(|(_, m, _)| m.contains("paused")));
        // A failed toggle must revert the optimistic UI switch back to its previous value.
        let _ = app.update(Message::SetVisitorReporting(true));
        assert_eq!(app.privacy_settings.ready().map(|p| p.visitor_reporting), Some(true));
        let _ = app.update(Message::PrivacySettingsSaved(
            app.session_gen,
            false,
            Some(false),
            Err("network down".into()),
        ));
        assert_eq!(app.privacy_settings.ready().map(|p| p.visitor_reporting), Some(false));

        let _ = app.update(Message::Go(Route::System));
        let _ = app.update(Message::ProxyLoaded(
            app.session_gen,
            Ok(ProxyInfo { configured: false, url: None, has_password: false, scheme: None }),
        ));
        let _ = app.update(Message::ProxyInput("socks5://127.0.0.1:1080".into()));
        let _ = app.update(Message::ProxySaved(
            app.session_gen,
            Ok(ProxyInfo {
                configured: true,
                url: Some("socks5://127.0.0.1:1080".into()),
                has_password: false,
                scheme: Some("socks5".into()),
            }),
        ));
        assert_eq!(app.status.ready().and_then(|s| s.proxy_configured), Some(true));
        let _ = app.view();
    }

    fn status(youtube: bool) -> Status {
        Status {
            version: "0.2.0".into(),
            yt_dlp: Some("2026.10.26".into()),
            downloads: Some(2),
            queue: 1,
            navidrome: true,
            feed_age: Some(240),
            youtube: Some(YoutubeReach { youtube: Some(youtube), at: Some(crate::when::now_secs() - 720.0), detail: Some("HTTP Error 403: Forbidden".into()) }),
            permissions: None,
            private_rules: Some(3),
            events: Some(214),
            library: Some("/music/tapedeck".into()),
            proxy_configured: Some(false),
            proxy_url: None,
            features: Vec::new(),
        }
    }

    #[test]
    fn system_page_and_the_youtube_banner() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::System));
        let _ = app.view();
        let _ = app.update(Message::StatusLoaded(app.session_gen, Ok(status(true))));
        assert_eq!(app.youtube_blocked(), None);
        let _ = app.view();
        let _ = app.update(Message::CheckStream);
        assert!(app.checking);
        let blocked = YoutubeReach { youtube: Some(false), at: Some(crate::when::now_secs()), detail: Some("HTTP Error 403: Forbidden".into()) };
        let _ = app.update(Message::StreamChecked(Ok(blocked)));
        assert!(!app.checking);
        assert_eq!(app.youtube_blocked().as_deref(), Some("HTTP Error 403: Forbidden"));
        let _ = app.view();
        let _ = app.update(Message::Go(Route::Discover));
        let _ = app.view();
    }

    #[test]
    fn pair_a_phone_shows_a_qr_code_with_a_countdown_until_it_runs_out() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::System));
        let _ = app.update(Message::StatusLoaded(app.session_gen, Ok(status(true))));
        // The test app's server is 127.0.0.1: no address a phone can reach, so no code is asked for.
        let _ = app.update(Message::PairPhone);
        assert!(!app.pairing_busy && app.pairing.is_none());
        app.set_lan_address(Some("http://192.168.1.20:4540".into()));
        let _ = app.update(Message::PairPhone);
        assert!(app.pairing_busy);
        let code = || Ok(PairLoginCode { code: "ABCD2345EFGH".into(), expires_in: 300 });
        // An answer from before a sign-out is dropped.
        let _ = app.update(Message::PairMade(app.session_gen + 1, code()));
        assert!(app.pairing.is_none());
        let _ = app.update(Message::PairMade(app.session_gen, code()));
        assert!(!app.pairing_busy);
        let p = app.pairing.as_ref().expect("the code shows");
        assert_eq!(p.shown(), "ABCD-2345-EFGH");
        assert!((299..=300).contains(&p.left(crate::when::now_secs())));
        let _ = app.view();
        let _ = app.update(Message::PairTick);
        assert!(app.pairing.is_some(), "still running");
        app.pairing.as_mut().unwrap().ends = crate::when::now_secs() - 1.0;
        let _ = app.update(Message::PairTick);
        assert!(app.pairing.is_none(), "an expired code leaves the screen");
        let _ = app.view();
    }

    #[test]
    fn tab_moves_between_fields_but_stays_in_the_command_pane() {
        let (mut app, _) = test_app();
        let tab = |modifiers| {
            let (key, modified_key) = (K::Named(Named::Tab), K::Named(Named::Tab));
            let physical_key = keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified);
            Message::Key(keyboard::Event::KeyPressed { key, modified_key, physical_key, location: keyboard::Location::Standard, modifiers, text: None, repeat: false }, false)
        };
        assert_eq!([Modifiers::default(), Modifiers::SHIFT, Modifiers::CTRL].map(|m| app.update(tab(m)).units()), [1, 1, 0]);
        let _ = app.update(Message::CommandPalette(true));
        assert_eq!(app.update(tab(Modifiers::default())).units(), 0);
    }

    #[test]
    fn login_checks_the_address_after_typing_stops() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::SignOut);
        assert_eq!(app.route, Route::Login);
        let _ = app.update(Message::LoginField(LoginField::Base, "http://192.168.1.2".into()));
        let _ = app.update(Message::LoginField(LoginField::Base, "http://192.168.1.20:4540".into()));
        // The first keystroke's timer fires after a newer one: no check starts.
        let _ = app.update(Message::CheckHealth(1));
        assert!(matches!(app.login_health, Load::Idle));
        let _ = app.update(Message::CheckHealth(2));
        assert!(matches!(app.login_health, Load::Loading));
        // An old answer is dropped; the latest one shows.
        let ok = || Health { ok: true, name: "tapedeck".into(), version: Some("0.2.0".into()), features: Vec::new() };
        let _ = app.update(Message::LoginHealth(1, Ok(ok())));
        assert!(matches!(app.login_health, Load::Loading));
        let _ = app.update(Message::LoginHealth(2, Ok(ok())));
        assert!(app.login_health.ready().is_some_and(|h| h.version.as_deref() == Some("0.2.0")));
        let _ = app.view();
        let _ = app.update(Message::LoginField(LoginField::Base, "http://nothing".into()));
        let _ = app.update(Message::LoginHealth(3, Err("network: refused".into())));
        assert!(matches!(&app.login_health, Load::Failed(e) if e == "No tapedeck server at this address"));
        app.login.3 = Some("Wrong username or password".into());
        let _ = app.view();
        // Opening the login page checks the address in the form at once.
        let _ = app.update(Message::Go(Route::Discover));
        let _ = app.update(Message::Go(Route::Login));
        assert!(matches!(app.login_health, Load::Loading));
    }

    /// music.example.com, typed as in a browser: a proxy there only sends http on to https. The password goes to the address that
    /// answers, never to the first one, and that address is kept. (Two ports stand in for http and https.)
    #[test]
    fn signing_in_at_an_address_that_sends_on_goes_to_the_one_that_answers() {
        let at = |c: &Client| c.url("", &[]).as_str().trim_end_matches('/').to_owned();
        let inside = at(&answering("200 OK", serde_json::json!({ "ok": true, "name": "tapedeck", "token": "tok" })).0);
        for moved in ["301 Moved Permanently", "308 Permanent Redirect"] {
            let (outside, asked) = answering(format!("{moved}\r\nLocation: {inside}/api/health").leak(), serde_json::json!({}));
            for typed in [at(&outside), inside.clone()] {
                let (mut app, _) = test_app();
                let _ = app.update(Message::SignOut);
                let _ = app.update(Message::LoginField(LoginField::Base, typed.replace("http://", "")));
                let _ = app.update(Message::LoginField(LoginField::Password, "maya-pass-1".into()));
                let Some(Message::LoginDone(Ok(s))) = run(app.update(Message::LoginSubmit), 1).pop() else { panic!("{moved}: not signed in at {typed}") };
                assert_eq!(s.base, inside, "{moved}: {typed}");
            }
            let asked = asked.lock().unwrap();
            assert!(asked.iter().all(|(line, _)| line == "GET /api/health"), "{moved}: the password went to the address that only sends on: {asked:?}");
        }
    }

    #[test]
    fn offline_blocks_play_until_the_server_answers() {
        let (mut app, calls) = test_app();
        // A bad answer is a page error, not offline.
        let _ = app.update(Message::FeedLoaded(0, 1, Err("bad answer from the server: missing field".into())));
        assert!(app.offline.is_none());
        let _ = app.update(Message::FeedLoaded(0, 2, Err("network: connection refused".into())));
        assert!(app.offline.is_some());
        let _ = app.view();
        // Play and search are off; the pane does not open.
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        assert_eq!(calls.borrow().loads, 0);
        let _ = app.update(Message::CommandPalette(true));
        assert!(!app.palette.open);
        // A failed check waits again; an answer ends offline mode.
        let _ = app.update(Message::RetryNow);
        assert!(app.offline.is_some_and(|o| o.checking));
        let _ = app.update(Message::HealthChecked(Err("network: refused".into())));
        assert!(app.offline.is_some_and(|o| !o.checking));
        let _ = app.update(Message::HealthChecked(Ok(Health { ok: true, name: "tapedeck".into(), version: None, features: Vec::new() })));
        assert!(app.offline.is_none());
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        assert_eq!(calls.borrow().loads, 1);
    }

    /// Behind Tailscale Serve, Caddy or nginx a server that is not running answers 502: it is away, as without them. Tapedeck says 502
    /// too, when YouTube refuses. Then it is there: no banner, and Play works.
    #[test]
    fn a_502_is_the_server_being_away_unless_it_still_answers() {
        for (health, away) in [("502 Bad Gateway", true), ("200 OK", false)] {
            let (mut app, _) = test_app();
            app.client = answering(health, serde_json::json!({ "ok": true, "name": "tapedeck" })).0;
            for failed in [lists(&app, Err("server said 502".into())), Message::Reported(0, Err("server said 502".into()))] {
                app.offline = None;
                let asks = app.update(failed.clone());
                assert!(app.offline.is_none(), "not before it is known: Play would do nothing");
                for m in run(asks, 1) {
                    let _ = app.update(m);
                }
                assert_eq!(app.offline.is_some(), away, "{failed:?}, and /api/health says {health}");
            }
        }
    }

    /// The server moved to another address. Signing in there is its answer: the banner goes and Play works at once.
    #[test]
    fn signing_in_at_a_new_address_ends_offline() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::FeedLoaded(0, 1, Err("network: connection refused".into())));
        // A check of the old address still waits for its answer when the person signs out and in.
        let _ = app.update(Message::RetryNow);
        assert!(app.offline.is_some_and(|o| o.checking));
        let _ = app.update(Message::SignOut);
        let _ = app.update(Message::LoginDone(Ok(Session { base: "http://127.0.0.1:10".into(), token: "t2".into() })));
        assert!(app.offline.is_none(), "it says that the address that just answered can't be reached");
        let _ = app.update(Message::HealthChecked(Err("network: timed out".into())));
        assert!(app.offline.is_none(), "the old address gave up only now");
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        assert_eq!(calls.borrow().loads, 1);
    }

    /// 2026-12-12: the server got only the first 1 MB of every song, and the app went through ~110 songs at ~3 a
    /// second, each logged as "finish". A song that fails to load stays put with its Retry toast.
    #[test]
    fn a_failed_song_does_not_count_as_finished_or_skip_ahead() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("bad", "c"), song("next", "c")], 0));
        let loads = calls.borrow().loads;
        {
            let mut c = calls.borrow_mut();
            c.error = Some("server said 502".into());
            c.finished = true;
        }
        for _ in 0..5 {
            let _ = app.update(Message::Tick(Instant::now()));
        }
        assert_eq!(calls.borrow().loads, loads, "moved on to the next song after a failed one");
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("bad"));
        assert!(app.row_errors.contains_key("bad"));
        assert!(app.toast_retry.is_some(), "no Retry offered");
        // Closed, the toast stays closed while the error is still there.
        let _ = app.update(Message::ToastClose);
        for _ in 0..3 {
            let _ = app.update(Message::Tick(Instant::now()));
        }
        assert!(app.toast.is_none(), "the error toast came back after it was closed");
        // Retry loads the same song again.
        calls.borrow_mut().error = None;
        calls.borrow_mut().finished = false;
        let _ = app.update(Message::RetryPlay);
        assert_eq!(calls.borrow().loads, loads + 1);
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("bad"));
    }

    /// Play on a computer without any speaker: the reason is the speaker, not the song.
    #[test]
    fn play_without_a_speaker_says_so() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        calls.borrow_mut().error = Some("no audio output device".into());
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(app.row_errors.get("v1").map(String::as_str), Some("There is no speaker to play on"));
        assert!(app.toast_retry.is_some(), "no Retry offered");
    }

    /// A song that fails, is left with Next, and fails again when it comes back is announced again.
    #[test]
    fn a_song_that_fails_again_is_announced_again() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("x", "c"), song("y", "c")], 0));
        let fail = |calls: &Rc<RefCell<Calls>>| {
            let mut c = calls.borrow_mut();
            c.error = Some("server said 502".into());
            c.finished = true;
        };
        fail(&calls);
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(app.toast_retry.is_some());
        let _ = app.update(Message::ToastClose);
        // Next, then back: each load clears the backend's error (as the native one does).
        for m in [Message::Next, Message::Prev] {
            {
                let mut c = calls.borrow_mut();
                c.error = None;
                c.finished = false;
            }
            let _ = app.update(m);
        }
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("x"));
        fail(&calls);
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(app.toast_retry.is_some(), "a second failure of the same song said nothing");
    }

    /// A song that can't load is not playing: the buttons, the media panel and headsets get Play, and that tries it again,
    /// also long after the toast with Retry went.
    #[test]
    fn play_tries_a_song_that_failed_to_load_again() {
        use crate::social::Msg as So;
        let fail = |app: &mut App, calls: &Rc<RefCell<Calls>>| {
            {
                let mut c = calls.borrow_mut();
                c.error = Some("server said 502".into());
                c.finished = true;
            }
            let _ = app.update(Message::Tick(Instant::now()));
            assert!(app.toast_retry.is_some());
            let _ = app.update(Message::ToastClose);
        };
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("bad", "c"), song("next", "c")], 0));
        fail(&mut app, &calls);
        assert!(!app.audio_playing(), "a song that never loaded is shown as playing");
        let loads = calls.borrow().loads;
        let _ = app.update(Message::TogglePlay);
        assert_eq!(calls.borrow().loads, loads + 1, "Play did not load the failed song again");
        assert!(app.audio_playing());
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("bad"));
        // The album's button tries it too, also when nothing follows it: the album has not ended.
        let (mut app, calls) = test_app();
        let _ = app.update(Message::Autoplay(false));
        let _ = app.update(Message::Go(Route::Album("MPREa".into())));
        let _ = app.update(Message::AlbumLoaded(0, Ok(album())));
        let _ = app.update(Message::PlayRow(19));
        fail(&mut app, &calls);
        let loads = calls.borrow().loads;
        let _ = app.update(Message::PagePlay);
        assert_eq!((calls.borrow().loads, app.queue.current_index()), (loads + 1, Some(19)));
        // In a jam that button plays and pauses for everyone, so it goes on showing what the jam does.
        let (mut app, calls) = test_app();
        let _ = app.update(so(So::Entered(false, Ok(jam_state(1, 0, false, 1_000.0)))));
        fail(&mut app, &calls);
        assert!(app.audio_playing());
    }

    /// Retry in the toast loads the song that is on. Once that is another song than the one that failed, the toast goes.
    #[test]
    fn the_retry_of_a_failed_song_goes_when_another_one_plays() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("bad", "c"), song("next", "c"), song("last", "c")], 0));
        {
            let mut c = calls.borrow_mut();
            c.error = Some("server said 502".into());
            c.finished = true;
        }
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(app.toast_retry.is_some());
        let _ = app.update(Message::Next);
        assert!(app.toast.is_none() && app.toast_retry.is_none(), "Retry would start the next song over");
        // A Retry of something else stays.
        let _ = app.error_toast("Not saved".into(), Message::NotForMe(Box::new(song("x", "c"))));
        let _ = app.update(Message::Next);
        assert!(app.toast_retry.is_some());
    }

    /// A song that breaks after it started playing still moves on to the next one, as before.
    #[test]
    fn a_song_that_breaks_after_it_started_moves_on() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c"), song("v2", "c")], 0));
        let loads = calls.borrow().loads;
        calls.borrow_mut().pos = 150.0;
        let _ = app.update(Message::Tick(Instant::now()));
        {
            let mut c = calls.borrow_mut();
            c.error = Some("stream error: connection reset".into());
            c.finished = true;
        }
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().loads, loads + 1, "stuck on a song that had played");
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("v2"));
        assert!(!app.row_errors.contains_key("v2"), "the next song was blamed for the last one's error");
    }

    /// It was not heard to the end, though: no "finish" is sent. A tick's requests can only be counted, and a clean end makes
    /// one more.
    #[test]
    fn a_song_that_breaks_in_the_middle_is_not_finished() {
        let sent = |error: Option<&str>| {
            let (mut app, calls) = test_app();
            let _ = app.update(Message::PlayList((0..6).map(|i| song(&format!("v{i}"), "c")).collect(), 0));
            calls.borrow_mut().pos = 10.0; // of 200
            let _ = app.update(Message::Tick(Instant::now()));
            {
                let mut c = calls.borrow_mut();
                c.error = error.map(str::to_owned);
                c.finished = true;
            }
            let sent = app.update(Message::Tick(Instant::now())).units();
            assert_eq!(app.queue.current_index(), Some(1), "moves on either way");
            sent
        };
        assert_eq!(sent(Some("stream error: connection lost: server said 502")) + 1, sent(None));
    }

    /// Retry on a last song that broke off is a new listen, with its own "play" and "finish".
    #[test]
    fn retry_of_a_song_that_broke_off_is_a_new_listen() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::Autoplay(false));
        let _ = app.update(Message::PlayList(vec![song("v1", "c")], 0));
        calls.borrow_mut().pos = 40.0; // of 200
        let _ = app.update(Message::Tick(Instant::now()));
        {
            let mut c = calls.borrow_mut();
            c.error = Some("stream error: connection lost: server said 502".into());
            c.finished = true;
        }
        // The first tick ends the queue, the next one says why it is silent.
        for _ in 0..2 {
            let _ = app.update(Message::Tick(Instant::now()));
        }
        assert!(matches!(app.toast_retry, Some(Message::RetryPlay)));
        let _ = app.update(Message::RetryPlay);
        assert_eq!((calls.borrow().loads, calls.borrow().paused), (2, false));
        assert!(matches!(app.queue.on_playing()[..], [Effect::Report(_, tapedeck_core::Event::Play)]));
        assert!(matches!(app.queue.on_progress(190.0, 200.0)[..], [Effect::Report(_, tapedeck_core::Event::Finish)]));
    }

    /// In a jam a song that breaks off here has not ended: the server believes a host at any second and would move everybody on.
    /// This app says what happened, and Retry or Play loads the song again where the others are.
    #[test]
    fn a_song_that_breaks_off_in_a_jam_moves_nobody_on() {
        use crate::social::Msg as So;
        let (mut app, calls) = test_app();
        let _ = app.update(so(So::Entered(true, Ok(jam_state(1, 0, false, 40_000.0)))));
        calls.borrow_mut().pos = 40.0; // of 200
        let _ = app.update(Message::Tick(Instant::now()));
        {
            let mut c = calls.borrow_mut();
            c.error = Some("stream error: connection lost: server said 502".into());
            c.finished = true;
        }
        let _ = app.update(Message::Tick(Instant::now()));
        // The same end is told once: had the tick told it, there would be nothing left to send.
        assert!(app.jam_ended().units() > 0, "everybody was moved on at 0:40 of 3:20");
        assert!(matches!(app.toast_retry, Some(Message::RetryPlay)), "silent without a word");
        let again = |app: &mut App, m: Message| {
            let before = calls.borrow().loads;
            calls.borrow_mut().seeks.clear();
            let _ = app.update(m);
            let c = calls.borrow();
            assert!(!c.paused && c.seeks.last().is_none_or(|s| *s >= 40.0), "{:?}", c.seeks);
            c.loads - before
        };
        assert_eq!(again(&mut app, Message::RetryPlay), 1);
        // News from the jam meanwhile starts nothing over.
        assert_eq!(again(&mut app, so(So::Polled("jam-1".into(), Ok(jam_state(2, 0, false, 45_000.0))))), 0);
        // The toast is gone after a while. Pause and Play do it too: for everyone, and on this computer only.
        let _ = app.update(so(So::Acted(Ok(jam_state(3, 0, true, 50_000.0)))));
        assert_eq!(again(&mut app, so(So::Acted(Ok(jam_state(4, 0, false, 50_000.0))))), 1);
        let _ = app.update(Message::Pause);
        assert_eq!(again(&mut app, Message::TogglePlay), 1);
    }

    #[test]
    fn a_failed_song_marks_its_row_and_retries() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::LibraryLoaded(0, Ok(vec![song("bad", "c"), song("ok", "c")])));
        let _ = app.update(Message::PlayRow(0));
        app.row_errors.insert("bad".into(), play_error("server said 502").to_owned());
        assert_eq!(app.row_errors.get("bad").map(String::as_str), Some("YouTube refused the audio for this song"));
        let _ = app.view();
        let _ = app.error_toast("Could not play".into(), Message::RetryPlay);
        assert!(app.toast_retry.is_some());
        let _ = app.view();
        let _ = app.update(Message::RetryPlay);
        assert!(app.row_errors.is_empty() && app.toast.is_none());
        assert_eq!(calls.borrow().loads, 2);
    }

    fn feed() -> Feed {
        let shelf = |id: &str, title: &str, n: usize| tapedeck_core::Shelf {
            id: id.into(),
            title: title.into(),
            subtitle: Some("Picked for you".into()),
            items: (0..n).map(|i| song(&format!("{id}{i}"), "c")).collect(),
        };
        Feed { generated: 0.0, cold_start: false, shelves: vec![shelf("genius-mix", "Quick picks", 9), shelf("moment", "Late night", 8)], start_with_song: Vec::new() }
    }

    #[test]
    fn narrow_layout_draws_and_its_sheet_acts() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Resized(Size::new(390.0, 844.0)));
        assert!(app.narrow() && !app.column_shown());
        let _ = app.update(Message::FeedLoaded(0, 1, Ok(feed())));
        let _ = app.view();
        // The "more" sheet on a Quick picks row.
        let _ = app.update(Message::PlayShelf(1, 0));
        assert_eq!(app.playing_from.as_deref(), Some("Late night"));
        let _ = app.update(Message::OpenMenu(Some(Menu::Shelf(0, 2))));
        let _ = app.view();
        let _ = app.update(Message::ShelfAction(0, 2, RowAct::PlayNext));
        assert_eq!(app.queue.tracks().get(1).and_then(|t| t.video_id.as_deref()), Some("genius-mix2"));
        // The player, the pane (full screen, no detail side) and a list page also draw at 390.
        let _ = app.update(Message::Go(Route::NowPlaying));
        let _ = app.view();
        let _ = app.update(Message::NowPlayingTab(NpTab::UpNext));
        let _ = app.view();
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::CommandPalette(true));
        let _ = app.view();
    }

    #[test]
    fn every_row_of_up_next_gets_its_cover() {
        let (mut app, _) = test_app();
        let list: Vec<Track> = (0..60).map(|i| song(&format!("song{i:07}"), &format!("https://img.example/{i}"))).collect();
        let _ = app.update(Message::PlayList(list, 0));
        let asked = |app: &App| app.upcoming().take(th::RIGHT_ROWS).filter(|t| app.covers.is_wanted(&(t.cover.clone().unwrap(), PX_SMALL))).count();
        assert_eq!(asked(&app), th::RIGHT_ROWS);
        assert!(app.covers.is_in_flight(&("https://img.example/0".into(), PX_LARGE)), "the playing song's own cover comes first");
        let _ = app.update(Message::ShuffleQueue);
        assert_eq!(asked(&app), th::RIGHT_ROWS, "after a shuffle too");
        app.covers = Covers::default();
        let _ = app.update(Message::NowPlayingTab(NpTab::UpNext));
        assert_eq!(asked(&app), th::RIGHT_ROWS, "and when the list opens after the cache let them go");
        app.covers = Covers::default();
        let _ = app.update(Message::Go(Route::NowPlaying));
        assert_eq!(asked(&app), th::RIGHT_ROWS);
        let big = app.queue.current().unwrap().cover.clone().unwrap();
        assert!(app.covers.is_in_flight(&(big, PX_LARGE)), "the big cover does not wait for the list's");
        for open in [Message::ShowRight(RightPanel::Queue), Message::Go(Route::Queue)] {
            app.covers = Covers::default();
            app.column_hidden = true;
            let _ = app.update(open);
            assert_eq!(asked(&app), th::RIGHT_ROWS, "the panel and the queue page too");
        }
    }

    /// Covers that were on their way when the server went away load when it is back, whatever shows them: Home and the player
    /// ask for nothing else then.
    #[test]
    fn covers_lost_with_the_server_load_when_it_is_back() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "playing")], 0));
        let _ = app.update(Message::FeedLoaded(0, 1, Ok(feed())));
        let lost = [("playing", PX_LARGE), ("c", PX_SMALL), ("c", PX_SHELF)].map(|(c, px)| -> Key { (c.to_owned(), px) });
        let wanted = |app: &App| lost.iter().filter(|k| app.covers.is_wanted(k)).count();
        assert_eq!(wanted(&app), 3);
        for k in lost.clone() {
            let _ = app.update(Message::CoverLoaded(k, Err("error sending request".into())));
        }
        assert_eq!(wanted(&app), 0, "not again at once");
        let _ = app.update(Message::FeedLoaded(0, 2, Err("network: connection refused".into())));
        let _ = app.update(Message::HealthChecked(Ok(Health { ok: true, name: "tapedeck".into(), version: None, features: Vec::new() })));
        assert_eq!(wanted(&app), 3, "they stay blank until the app is started again");
    }

    #[test]
    fn tour_walks_five_stops_and_skip_ends_it() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::FeedLoaded(0, 1, Ok(feed())));
        let _ = app.update(Message::TourStart);
        for i in 0..crate::view::tour::STOPS.len() {
            assert_eq!(app.tour, Some(i));
            let _ = app.view();
            let _ = app.update(Message::TourNext);
        }
        assert_eq!(app.tour, None, "Next on the last stop ends the tour");
        let _ = app.update(Message::TourStart);
        let _ = app.update(Message::TourEnd);
        assert_eq!(app.tour, None);
        // The narrow layout shows the stop as a card.
        let _ = app.update(Message::Resized(Size::new(390.0, 844.0)));
        let _ = app.update(Message::TourStart);
        assert!(app.tour_card().is_some());
        let _ = app.view();
    }

    #[test]
    fn scroll_bench_runs_on_a_500_row_library() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::LibraryLoaded(0, Ok((0..500).map(|i| song(&format!("r{i}"), "c")).collect())));
        let (_, span) = app.bench_target();
        // The page's band, controls and list header, then 500 rows, less the 900 px viewport.
        assert_eq!(span, th::BAND_H + th::BAND_CONTROLS + th::LIST_HEAD + 500.0 * th::ROW - 900.0);
        app.bench = Some(Bench { start: None, frames: Vec::new(), secs: 5.0, px_per_s: 1400.0, done: false });
        let t0 = Instant::now();
        let _ = app.update(Message::Frame(t0));
        let _ = app.update(Message::Frame(t0 + Duration::from_millis(8)));
        assert_eq!(app.bench.as_ref().map(|b| b.frames.len()), Some(2));
    }

    #[test]
    fn tint_fetch_waits_for_a_cover_slot() {
        let (mut app, _) = test_app();
        let cap = covers::MAX_IN_FLIGHT;
        app.covers.want((0..cap).map(|i| (format!("busy{i}"), PX_SMALL)), true);
        let _ = app.covers.next_fetches();
        assert_eq!(app.covers.in_flight(), cap);
        let _ = app.update(Message::PlayList(vec![song("v1", "tint-me")], 0));
        // All slots already run: the tint sample may not start another request.
        assert_eq!(app.covers.in_flight(), cap);
        // The first slot that frees up goes to the tint (it colours the whole window).
        let _ = app.update(Message::CoverLoaded(("busy0".into(), PX_SMALL), Err("gone".into())));
        assert!(app.covers.is_in_flight(&("tint-me".into(), PX_TINT)));
        assert_eq!(app.covers.in_flight(), cap);
        // Its answer frees the slot again.
        let _ = app.update(Message::TintLoaded("tint-me".into(), Ok(None)));
        assert!(!app.covers.is_in_flight(&("tint-me".into(), PX_TINT)));
    }

    #[test]
    fn quick_pick_columns_size_like_the_css_grid() {
        // Short titles everywhere: three equal columns.
        assert_eq!(fr_columns([200.0, 210.0, 190.0], 1020.0), [340.0, 340.0, 340.0]);
        // A long title in the middle column: it keeps its width, the others share the rest.
        assert_eq!(fr_columns([200.0, 430.0, 190.0], 1020.0), [295.0, 430.0, 295.0]);
        // Two wide columns: the first gets what is left.
        assert_eq!(fr_columns([200.0, 430.0, 380.0], 1020.0), [210.0, 430.0, 380.0]);
    }

    fn my_row(id: &str, name: &str, state: &str, count: u32) -> MyPlaylistRow {
        MyPlaylistRow { id: id.into(), name: name.into(), source: Some("spotify".into()), state: state.into(), count, created: None, updated: None, covers: None }
    }

    fn my_list(id: &str, state: &str, n: usize, missed: usize) -> MyPlaylist {
        MyPlaylist {
            id: id.into(),
            name: "Today's Top Hits".into(),
            source: Some("spotify".into()),
            source_url: Some("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".into()),
            state: state.into(),
            missed: (0..missed).map(|k| format!("Song {k} — Artist")).collect(),
            created: None,
            updated: None,
            items: (0..n)
                .map(|k| tapedeck_core::MyPlaylistItem { id: k as i64 + 1, slot: k as f64 + 1.0, added: None, track: song(&format!("p{k}"), "c") })
                .collect(),
            role: None,
            by: None,
        }
    }

    fn started(id: &str, total: u32, truncated: bool) -> ImportStarted {
        ImportStarted { id: id.into(), name: "Today's Top Hits".into(), source: Some("spotify".into()), state: "importing".into(), total, truncated }
    }

    type Asked = std::sync::Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>;

    /// A server on this computer that answers every request the same, and what it was asked: ("POST /api/…", body).
    fn answering(status: &'static str, answer: serde_json::Value) -> (Client, Asked) {
        use std::io::{BufRead, BufReader, Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = Client::new(&format!("http://{}", server.local_addr().unwrap()), Some("t".into())).unwrap();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            for socket in server.incoming() {
                let mut socket = socket.unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut head = String::new();
                while reader.read_line(&mut head).unwrap() > 0 && !head.ends_with("\r\n\r\n") {}
                let size = head.to_ascii_lowercase().lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok());
                let mut body = vec![0; size.unwrap_or(0)];
                reader.read_exact(&mut body).unwrap();
                let line = head.lines().next().unwrap_or("").trim_end_matches(" HTTP/1.1").to_owned();
                log.lock().unwrap().push((line, serde_json::from_slice(&body).unwrap_or_default()));
                let said = answer.to_string();
                write!(socket, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{said}", said.len()).unwrap();
            }
        });
        (client, asked)
    }

    /// Run a Task as the app would: the first `n` messages it sends back.
    fn run(task: Task<Message>, n: usize) -> Vec<Message> {
        use iced::futures::StreamExt;
        let Some(stream) = iced_runtime::task::into_stream(task) else { return Vec::new() };
        let sent = stream.filter_map(|a| async move {
            match a {
                iced_runtime::Action::Output(m) => Some(m),
                _ => None,
            }
        });
        iced::executor::Default::new().unwrap().block_on(sent.take(n).collect())
    }

    /// The link `my_list` was imported from.
    const LINK: &str = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M";

    /// The answer to the latest list fetch (an older fetch's answer is dropped).
    fn lists(app: &App, r: Result<Vec<MyPlaylistRow>, String>) -> Message {
        Message::MyPlaylistsLoaded(app.pl_sync.list.0, r)
    }

    /// The answer to the latest page fetch, for playlist `id`.
    fn page(app: &App, id: &str, r: Result<MyPlaylist, String>) -> Message {
        Message::MyPlaylistLoaded(id.into(), app.pl_sync.page.0, r)
    }

    /// The open playlist's songs, by video id.
    fn open_ids(app: &App) -> Vec<String> {
        app.list_rows().iter().filter_map(|t| t.video_id.clone()).collect()
    }

    fn named_key(k: Named, captured: bool) -> Message {
        Message::Key(
            keyboard::Event::KeyPressed {
                key: K::Named(k),
                modified_key: K::Named(k),
                physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
                location: keyboard::Location::Standard,
                modifiers: Modifiers::default(),
                text: None,
                repeat: false,
            },
            captured,
        )
    }

    #[test]
    fn pasting_each_playlist_link_offers_import_first() {
        for (q, second) in [
            ("https://music.youtube.com/playlist?list=PLx1y2abcdef&si=q", Some("Open")),
            ("https://www.youtube.com/playlist?list=PLx1y2abcdef", Some("Open")),
            ("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=x", Some("Download all")),
            ("https://open.spotify.com/album/1A2GTWGtFfWp7KSQTwWOyo", Some("Download all")),
            ("https://music.apple.com/us/playlist/todays-hits/pl.f4d106fed2bd41149aaacabb233eb5eb", None),
            ("https://music.apple.com/gb/album/currents/1440838039", None),
            // As people paste them: no https://, capitals, the page of a playlist, and ids of any length.
            ("music.youtube.com/playlist?list=PLx1y2&si=q", Some("Open")),
            ("HTTPS://MUSIC.YOUTUBE.COM/playlist?list=PLx1y2", Some("Open")),
            ("https://music.youtube.com/browse/VLPLabC?si=q", Some("Open")),
            ("https://music.youtube.com/browse/VLPL1234567", Some("Open")),
            ("music.apple.com/gb/album/currents/1440838039", None),
            ("Music.Apple.com/US/Album/currents/1440838039", None),
        ] {
            let (mut app, _) = test_app();
            let _ = app.update(Message::CommandPalette(true));
            let _ = app.update(Message::SearchInput(q.into()));
            let items = palette::items(&app);
            let acts = palette::actions(&app, items[0]);
            assert_eq!(acts[0].action, Action::ImportPlaylist, "{q}");
            assert_eq!(acts[0].label, "Import as playlist", "{q}");
            assert_eq!(acts.get(1).map(|a| a.label), second, "{q}");
            let _ = app.view();
            // ↵ runs the first action: the pane closes and the import starts.
            let _ = app.update(Message::PaletteRun);
            assert!(!app.palette.open, "{q}");
            assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t == "Reading the link…"), "{q}");
        }
        // A Spotify song link keeps Download all only; words still search.
        let (mut app, _) = test_app();
        let _ = app.update(Message::SearchInput("https://open.spotify.com/track/37i9dQZF1DXcBWIGoYBM5M".into()));
        let items = palette::items(&app);
        assert_eq!(palette::actions(&app, items[0]).iter().map(|a| a.label).collect::<Vec<_>>(), ["Download all"]);
        let _ = app.update(Message::SearchInput("today".into()));
        assert!(app.palette.import.is_none());
    }

    #[test]
    fn an_import_opens_its_playlist_and_a_bad_link_says_why() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Imported(0, LINK.into(), None, Ok(started("td-1", 50, true))));
        assert_eq!(app.route, Route::MyPlaylist("td-1".into()));
        assert!(matches!(app.my_playlist, Load::Loading));
        let _ = app.update(page(&app, "td-1", Ok(my_list("td-1", "importing", 0, 0))));
        assert_eq!(app.playlist_notes(), [Note::Importing(0, Some(50)), Note::Truncated]);
        let _ = app.view();
        let _ = app.update(Message::Imported(0, LINK.into(), None, Err("Paste a YouTube Music, Spotify or Apple Music playlist link".into())));
        assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t == "Can't import that link: Paste a YouTube Music, Spotify or Apple Music playlist link"));
        assert_eq!(app.route, Route::MyPlaylist("td-1".into()));
    }

    #[test]
    fn an_importing_playlist_polls_until_it_is_ready() {
        let (mut app, _) = test_app();
        let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Today's Top Hits", "importing", 0), my_row("td-2", "Mine", "ready", 4)])));
        assert!(app.playlist_import_running(), "a sidebar row is importing");
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        let _ = app.update(page(&app, "td-1", Ok(my_list("td-1", "importing", 10, 0))));
        assert!(app.playlist_import_running());
        assert_eq!(app.playlist_notes(), [Note::Importing(10, None)]);
        assert_eq!(app.my_playlists.ready().unwrap()[0].count, 10, "the sidebar count follows the page");
        let _ = app.view();
        // A failed poll keeps the page.
        let _ = app.update(page(&app, "td-1", Err("server said 502".into())));
        assert_eq!(app.list_rows().len(), 10);
        // Done: the page and its sidebar row say ready, so the poll stops.
        let _ = app.update(page(&app, "td-1", Ok(my_list("td-1", "ready", 48, 2))));
        assert!(!app.playlist_import_running());
        assert_eq!(app.my_playlists.ready().unwrap()[0].state, "ready");
        assert_eq!(app.playlist_notes(), [Note::Missed(2)]);
        let closed = app.list_geometry().0;
        let _ = app.update(Message::ToggleMissed);
        assert_eq!(app.playlist_notes(), [Note::Missed(2), Note::MissedLine(0), Note::MissedLine(1)]);
        assert_eq!(app.list_geometry().0, closed + 2.0 * th::NOTE_LINE, "the list starts under the open lines");
        let _ = app.view();
        // An answer for a page no longer shown is dropped.
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(page(&app, "td-1", Ok(my_list("td-1", "importing", 1, 0))));
        assert_eq!(app.my_playlist.ready().map(|p| p.state.as_str()), Some("ready"));
    }

    /// A stopped import is a playlist like any other: people rename it, share it and add songs. Retry has the server
    /// fill up that one. A server that makes a new one instead (an older version) doesn't cost them the first.
    #[test]
    fn retry_fills_up_the_stopped_import_and_deletes_nothing() {
        for made in ["td-old", "td-new"] {
            let (mut app, _) = test_app();
            let answer = serde_json::json!({ "id": made, "name": "Leg day", "source": "spotify", "state": "importing", "total": 50 });
            let (client, asked) = answering("201 Created", answer);
            app.client = client;
            let _ = app.update(Message::Go(Route::Library));
            let _ = app.update(Message::Go(Route::MyPlaylist("td-old".into())));
            let _ = app.update(page(&app, "td-old", Ok(my_list("td-old", "failed", 3, 0))));
            assert_eq!(app.playlist_notes(), [Note::Failed]);
            let _ = app.view();
            let retry = app.retry(app.open_playlist().unwrap()).expect("Retry is live");
            let started = run(app.update(retry), 1).remove(0);
            // The answers to the list and the page, then the toast's end.
            let _ = run(app.update(started), 3);
            let asked = asked.lock().unwrap();
            assert_eq!(asked[0], ("POST /api/my/playlists/import".to_owned(), serde_json::json!({ "link": LINK, "into": "td-old" })));
            assert!(asked.iter().all(|(line, _)| !line.starts_with("DELETE")), "{asked:?}");
            assert_eq!(app.route, Route::MyPlaylist(made.into()));
            if made == "td-old" {
                assert_eq!(app.playlist_notes(), [Note::Importing(3, Some(50))]);
            }
            let _ = app.update(Message::Back);
            assert_eq!(app.route, if made == "td-old" { Route::Library } else { Route::MyPlaylist("td-old".into()) });
        }
    }

    /// One import at a time: the refusal says what to do, and that is what the person has to read.
    #[test]
    fn a_refused_import_shows_the_servers_words() {
        const SAID: &str = "A playlist is still importing. Wait for it to finish, then paste the next link.";
        let (mut app, _) = test_app();
        app.client = answering("409 Conflict", serde_json::json!({ "error": SAID })).0;
        let refused = run(app.update(Message::ImportLink(LINK.into(), None)), 1).remove(0);
        let _ = app.update(refused);
        assert!(toast_is(&app, &format!("Can't import that link: {SAID}")), "{:?}", app.toast);
        // The first run keeps the link in its field, so it has its own words.
        let _ = app.update(Message::Onboard(Ob::Start(Step::Playlists, false)));
        app.onboarding.as_mut().unwrap().link = LINK.into();
        let refused = run(app.update(Message::Onboard(Ob::Import)), 1).remove(0);
        let _ = app.update(refused);
        let import = &app.onboarding.as_ref().unwrap().import;
        assert!(matches!(import, Some(Load::Failed(e)) if e.ends_with("then try this link again.")), "{import:?}");
    }

    #[test]
    fn rows_add_to_a_playlist_or_a_new_one() {
        let (mut app, _) = test_app();
        let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Road trip", "ready", 4)])));
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::LibraryLoaded(0, Ok((0..3).map(|i| song(&format!("r{i}"), "c")).collect())));
        let _ = app.update(Message::OpenMenu(Some(Menu::Row(1))));
        let _ = app.view();
        let _ = app.update(Message::RowAction(1, RowAct::AddTo));
        assert_eq!(app.menu, Some(Menu::AddTo(1)));
        let _ = app.view();
        let _ = app.update(Message::AddToPlaylist("td-1".into(), song("r1", "c")));
        assert_eq!(app.menu, None);
        let _ = app.update(Message::AddedToPlaylist("td-1".into(), "Road trip".into(), Ok(())));
        assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t == "Added to Road trip"));
        // "New playlist" makes one with the song, opens it and selects the name for typing.
        let _ = app.update(Message::PlaylistCreated(0, Some(song("r1", "c")), Ok(NewPlaylist { id: "td-9".into(), name: NEW_PLAYLIST.into() })));
        let _ = app.update(Message::OpenNewPlaylist(0, "td-9".into(), None));
        assert_eq!(app.route, Route::MyPlaylist("td-9".into()));
        assert_eq!(app.pl_edit.as_deref(), Some(NEW_PLAYLIST));
        assert!(app.pl_focus);
        let _ = app.update(page(&app, "td-9", Ok(MyPlaylist { name: NEW_PLAYLIST.into(), ..my_list("td-9", "ready", 1, 0) })));
        assert!(!app.pl_focus, "the field took focus once the page drew");
        assert_eq!(app.pl_edit.as_deref(), Some(NEW_PLAYLIST));
        let _ = app.view();
    }

    #[test]
    fn profile_period_picks_the_recap() {
        use tapedeck_core::Recap;
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Profile));
        assert_eq!(app.profile_period, "week", "Profile opens on this week");
        let _ = app.update(Message::ProfileLoaded(0, Ok(profile())));
        let week = Recap { label: "This week".into(), plays: 3, minutes: 12, artists: 1, years: vec![2026, 2025], ..Default::default() };
        let _ = app.update(Message::RecapLoaded(0, "week".into(), Ok(week)));
        assert!(matches!(&app.recap, Load::Ready(r) if r.plays == 3));
        let _ = app.view();
        let _ = app.update(Message::OpenMenu(Some(Menu::ProfileMonths)));
        let _ = app.view();
        let _ = app.update(Message::ProfilePeriod("2026-11".into()));
        assert_eq!((app.profile_period.as_str(), app.menu), ("2026-11", None));
        assert!(matches!(app.recap, Load::Loading));
        // A late answer for the week is dropped: November is what was asked for.
        let _ = app.update(Message::RecapLoaded(0, "week".into(), Ok(Recap::default())));
        assert!(matches!(app.recap, Load::Loading));
        let nov = Recap { label: "November 2026".into(), years: vec![2026, 2025], ..Default::default() };
        let _ = app.update(Message::RecapLoaded(0, "2026-11".into(), Ok(nov)));
        assert!(matches!(&app.recap, Load::Ready(r) if r.label == "November 2026"));
        let _ = app.view();
        // Two years of plays: the year is a menu.
        let _ = app.update(Message::OpenMenu(Some(Menu::ProfileYears)));
        let _ = app.view();
        let _ = app.update(Message::ProfilePeriod("2025".into()));
        assert_eq!(app.profile_period, "2025");
        // A failed recap for the period asked for reaches the card (Retry), not "Counting…" for ever.
        let _ = app.update(Message::RecapLoaded(0, "2025".into(), Err("server said 500".into())));
        assert!(matches!(&app.recap, Load::Failed(e) if e.contains("500")));
        let _ = app.view();
        // Signing out forgets this account's numbers and period: the next account never sees them.
        let _ = app.update(Message::SignOut);
        assert!(matches!(app.recap, Load::Idle));
        assert_eq!(app.profile_period, "week");
    }

    #[test]
    fn deleting_a_playlist_is_held_and_can_be_undone() {
        let (mut app, _) = test_app();
        let both = || vec![my_row("td-1", "Road trip", "ready", 4), my_row("td-2", "B", "ready", 0)];
        let ids = |a: &App| a.my_playlists.ready().unwrap().iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        let road = || MyPlaylist { name: "Road trip".into(), ..my_list("td-1", "ready", 4, 0) };
        let _ = app.update(lists(&app, Ok(both())));
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        let _ = app.update(page(&app, "td-1", Ok(road())));
        let _ = app.update(Message::DeletePlaylist);
        assert!(app.pl_confirm, "the first press asks");
        let _ = app.view();
        // Let go before a second: nothing is deleted.
        let _ = app.update(Message::DeleteHold(true));
        let early = app.pl_hold_seq;
        let _ = app.update(Message::DeleteHold(false));
        let _ = app.update(Message::DeleteHoldDone(early));
        assert_eq!(ids(&app), ["td-1", "td-2"]);
        assert!(app.pl_undo.is_none());
        // Held through: gone from the list and the page, "Deleted" with Undo, the server not asked yet.
        let _ = app.update(Message::DeleteHold(true));
        let _ = app.view();
        let _ = app.update(Message::DeleteHoldDone(app.pl_hold_seq));
        assert_eq!(ids(&app), ["td-2"]);
        assert!(app.toast_action.as_ref().is_some_and(|(l, m)| *l == "Undo" && matches!(m, Message::DeleteUndo)));
        assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t == "Deleted Road trip"));
        assert_ne!(app.route, Route::MyPlaylist("td-1".into()));
        let _ = app.view();
        // A list fetched meanwhile still has it on the server: it stays hidden while Undo stands.
        let _ = app.update(lists(&app, Ok(both())));
        assert_eq!(ids(&app), ["td-2"]);
        // Undo puts it back in its place and opens it; the commit that comes later does nothing.
        let _ = app.update(Message::DeleteUndo);
        assert_eq!(ids(&app), ["td-1", "td-2"]);
        assert_eq!(app.route, Route::MyPlaylist("td-1".into()));
        assert!(app.toast_action.is_none());
        let _ = app.update(Message::DeleteCommit("td-1".into()));
        assert!(app.pl_undo.is_none());
        assert_eq!(ids(&app), ["td-1", "td-2"]);
        // Signing out while Undo still shows sends that delete now, with this account's token.
        let _ = app.update(page(&app, "td-1", Ok(road())));
        let _ = app.update(Message::DeletePlaylist);
        let _ = app.update(Message::DeletePlaylist);
        assert!(app.pl_undo.is_some());
        let _ = app.update(Message::SignOut);
        assert!(app.pl_undo.is_none(), "taken by sign-out, not left for a timer that fires with no token");
        let (mut app, _) = test_app();
        let _ = app.update(lists(&app, Ok(both())));
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        // Cancel takes the question back.
        let _ = app.update(page(&app, "td-1", Ok(road())));
        let _ = app.update(Message::DeletePlaylist);
        let _ = app.update(Message::DeleteCancel);
        assert!(!app.pl_confirm && app.pl_hold.is_none());
    }

    #[test]
    fn plus_buttons_open_add_to_playlist_everywhere() {
        let (mut app, _) = test_app();
        let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Road trip", "ready", 4)])));
        // A list row's + opens the playlist picker in place.
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::LibraryLoaded(0, Ok((0..3).map(|i| song(&format!("r{i}"), "c")).collect())));
        let _ = app.update(Message::OpenMenu(Some(Menu::AddTo(2))));
        assert!(app.picker_has.is_none(), "opening asks the server afresh");
        let _ = app.view();
        // The server says Road trip already holds it: a tick, and picking it says so instead of adding again.
        let _ = app.update(Message::PickerHas("r2".into(), Ok(vec!["td-1".into()])));
        assert!(app.picker_has.as_ref().is_some_and(|(v, ids)| v == "r2" && ids.contains("td-1")));
        let _ = app.view();
        let _ = app.update(Message::AlreadyIn("Road trip".into()));
        assert_eq!(app.menu, None);
        assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t == "Already in Road trip"));
        // A failed lookup leaves no ticks; the picker still adds.
        let _ = app.update(Message::PickerHas(String::new(), Err("offline".into())));
        assert!(app.picker_has.is_none());
        // Quick picks: ⋯ opens a real menu, and its "Add to playlist" opens the picker for that song.
        let _ = app.update(Message::FeedLoaded(0, 1, Ok(feed())));
        let _ = app.update(Message::Go(Route::Discover));
        let _ = app.update(Message::OpenMenu(Some(Menu::Shelf(0, 2))));
        let _ = app.view();
        let _ = app.update(Message::ShelfAction(0, 2, RowAct::AddTo));
        assert_eq!(app.menu, Some(Menu::ShelfAddTo(0, 2)));
        let _ = app.view();
        // The playing song's + in each place it is drawn.
        for place in [NowPlace::Column, NowPlace::Capsule, NowPlace::Page] {
            let _ = app.update(Message::OpenMenu(Some(Menu::NowAddTo(place))));
            let _ = app.view();
        }
        let _ = app.update(Message::Go(Route::NowPlaying));
        let _ = app.view();
    }

    /// Every playlist shows its covers, not only the twelve that Profile lists: in Your Library, and large on its own page.
    #[test]
    fn a_playlist_profile_does_not_list_has_its_covers() {
        let row = |id: &str| -> MyPlaylistRow {
            let covers: Vec<String> = (0..4).map(|k| format!("https://x/{id}-{k}")).collect();
            serde_json::from_value(serde_json::json!({ "id": id, "name": id, "state": "ready", "count": 4, "covers": covers })).unwrap()
        };
        let (mut app, _) = test_app();
        let _ = app.update(Message::ProfileLoaded(0, Ok(profile())));
        let older = (0..60).map(|i| row(&format!("old-{i}")));
        let _ = app.update(lists(&app, Ok([my_row("td-1", "Late drive", "ready", 24), row("td-13")].into_iter().chain(older).collect())));
        assert_eq!(app.playlist_covers("td-13").len(), 4, "it shows a grey note");
        assert_eq!(app.playlist_covers("td-1").len(), 4, "an older server sends none with the list: then Profile's are used");
        assert!(app.covers.is_wanted(&("https://x/td-13-3".into(), PX_SHELF)));
        // Far down in Your Library, and opened from the command pane.
        let far: Key = ("https://x/old-59-3".into(), PX_SHELF);
        assert!(!app.covers.is_wanted(&far));
        let _ = app.update(Message::Go(Route::MyPlaylist("old-59".into())));
        let _ = app.update(page(&app, "old-59", Ok(my_list("old-59", "ready", 4, 0))));
        assert!(app.covers.is_wanted(&far));
    }

    /// The server has "Phone mix", made on the phone after this app started with no playlist at all.
    fn with_phone_mix() -> App {
        let (mut app, _) = test_app();
        let (client, _) = answering("200 OK", serde_json::json!([{ "id": "td-9", "name": "Phone mix", "source": null, "state": "ready", "count": 2 }]));
        app.client = client;
        let _ = app.update(lists(&app, Ok(Vec::new())));
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::LibraryLoaded(0, Ok(vec![song("r0", "c")])));
        app
    }

    fn list_names(app: &App) -> Vec<&str> {
        app.my_playlists.ready().unwrap().iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn add_to_playlist_offers_a_playlist_made_on_another_device() {
        let mut app = with_phone_mix();
        let opened = app.update(Message::OpenMenu(Some(Menu::AddTo(0))));
        for m in run(opened, 2) {
            let _ = app.update(m);
        }
        assert_eq!(list_names(&app), ["Phone mix"]);
    }

    #[test]
    fn your_library_follows_playlists_made_on_another_device() {
        let mut app = with_phone_mix();
        for _ in 0..3 {
            // Jams, and every third time friends, shared lists and the own playlists too.
            let polled = app.update(so(crate::social::Msg::Poll));
            for m in run(polled, 4) {
                let _ = app.update(m);
            }
        }
        assert_eq!(list_names(&app), ["Phone mix"]);
    }

    #[test]
    fn a_playlist_renames_removes_shuffles_and_deletes() {
        let (mut app, _) = test_app();
        let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Today's Top Hits", "ready", 5)])));
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        let _ = app.update(page(&app, "td-1", Ok(my_list("td-1", "ready", 5, 0))));
        // Rename: Esc keeps the old name; ↵ saves the new one, in the sidebar too.
        let _ = app.update(Message::RenameStart);
        assert_eq!(app.pl_edit.as_deref(), Some("Today's Top Hits"));
        let esc = Message::Key(
            keyboard::Event::KeyPressed {
                key: K::Named(Named::Escape),
                modified_key: K::Named(Named::Escape),
                physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
                location: keyboard::Location::Standard,
                modifiers: Modifiers::default(),
                text: None,
                repeat: false,
            },
            true,
        );
        let _ = app.update(esc);
        assert_eq!(app.pl_edit, None);
        let _ = app.update(Message::RenameStart);
        let _ = app.view();
        let _ = app.update(Message::RenameInput("  Road trip ".into()));
        let _ = app.update(Message::RenameSubmit);
        assert_eq!(app.open_playlist().map(|p| p.name.as_str()), Some("Road trip"));
        assert_eq!(app.my_playlists.ready().unwrap()[0].name, "Road trip");
        // A blank name changes nothing.
        let _ = app.update(Message::RenameStart);
        let _ = app.update(Message::RenameInput("   ".into()));
        let _ = app.update(Message::RenameSubmit);
        assert_eq!(app.open_playlist().map(|p| p.name.as_str()), Some("Road trip"));
        // Remove from the row menu.
        let _ = app.update(Message::RowAction(1, RowAct::Remove));
        assert_eq!(app.list_rows().iter().filter_map(|t| t.video_id.as_deref()).collect::<Vec<_>>(), ["p0", "p2", "p3", "p4"]);
        assert_eq!(app.my_playlists.ready().unwrap()[0].count, 4);
        // Shuffle plays every song once.
        let _ = app.update(Message::Shuffle);
        let mut ids: Vec<String> = app.queue.tracks().iter().filter_map(|t| t.video_id.clone()).collect();
        ids.sort();
        assert_eq!(ids, ["p0", "p2", "p3", "p4"]);
        assert_eq!(app.playing_from.as_deref(), Some("Road trip"));
        // Delete asks once, then goes; Back no longer leads to it.
        let _ = app.update(Message::DeletePlaylist);
        assert!(app.pl_confirm);
        let _ = app.view();
        let _ = app.update(Message::DeletePlaylist);
        assert!(!app.pl_confirm);
        let _ = app.update(Message::PlaylistDeleted("td-1".into(), "Road trip".into(), Ok(())));
        assert_eq!(app.route, Route::Library);
        assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t == "Deleted Road trip"));
        assert!(!app.history.contains(&Route::MyPlaylist("td-1".into())) && !app.forward.contains(&Route::MyPlaylist("td-1".into())));
    }

    #[test]
    fn the_sidebar_lists_playlists_and_hides_for_agents() {
        let (mut app, _) = test_app();
        let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Road trip", "importing", 3), my_row("td-2", "Mine", "failed", 0)])));
        assert!(app.side_routes().contains(&Route::MyPlaylist("td-2".into())));
        let _ = app.view();
        // Typing a playlist's name in the pane offers it.
        let _ = app.update(Message::SearchInput("road".into()));
        assert_eq!(palette::items(&app).first(), Some(&PItem::MyList(0)));
        // An agent token gets 403: no section, no "Add to playlist".
        let (mut agent, _) = test_app();
        let _ = agent.update(lists(&agent, Err("server said 403".into())));
        assert!(agent.playlists_forbidden() && agent.side_routes().len() == 2);
        let _ = agent.view();
    }

    fn toast_is(app: &App, s: &str) -> bool {
        app.toast.as_ref().is_some_and(|(_, t, _)| t == s)
    }

    /// Review finding 1: one ↵ on a pasted link is one import.
    #[test]
    fn a_pasted_link_imports_once() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::CommandPalette(true));
        let _ = app.update(Message::SearchInput(LINK.into()));
        let _ = app.update(Message::PaletteRun);
        assert!(!app.palette.open);
        assert!(app.pl_busy.contains(LINK));
        let seq = app.toast_seq;
        // The pane fades out for 100 ms: ↵ again, or a click on its action, does nothing.
        assert_eq!(app.update(Message::PaletteRun).units(), 0);
        assert_eq!(app.update(Message::PaletteAction(0)).units(), 0);
        assert_eq!(app.toast_seq, seq);
        // The link is used up: the pane reopens empty.
        assert!(app.search_q.is_empty() && app.palette.import.is_none());
        let _ = app.update(Message::CommandPalette(true));
        assert!(!palette::items(&app).iter().any(|i| matches!(i, PItem::SpotifyList | PItem::AppleLink | PItem::Link)));
        let _ = app.update(Message::CommandPalette(false));
        // The same link from anywhere else waits for the first answer.
        assert_eq!(app.update(Message::ImportLink(LINK.into(), None)).units(), 0);
        assert_eq!(app.toast_seq, seq);
        let _ = app.update(Message::Imported(0, LINK.into(), None, Err("server said 500".into())));
        assert!(app.pl_busy.is_empty());
        assert!(app.update(Message::ImportLink(LINK.into(), None)).units() > 0);
    }

    /// Review finding 1: Retry is busy while it runs.
    #[test]
    fn retry_is_busy_until_the_server_answers() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::MyPlaylist("td-old".into())));
        let _ = app.update(page(&app, "td-old", Ok(my_list("td-old", "failed", 3, 0))));
        let p = app.open_playlist().unwrap().clone();
        let retry = app.retry(&p).expect("Retry is live");
        let _ = app.update(retry);
        assert!(app.retry(&p).is_none(), "pressed once: shown busy");
        let _ = app.view();
        assert_eq!(app.update(Message::ImportLink(LINK.into(), Some("td-old".into()))).units(), 0);
        let list = app.pl_sync.list.0;
        let _ = app.update(Message::Imported(0, LINK.into(), Some("td-old".into()), Ok(started("td-old", 5, false))));
        assert_eq!(app.pl_sync.list.0, list + 1);
        assert!(app.pl_busy.is_empty());
        // A Retry whose import is refused frees the button.
        let _ = app.update(Message::ImportLink(LINK.into(), Some("td-x".into())));
        let _ = app.update(Message::Imported(0, LINK.into(), Some("td-x".into()), Err("server said 400".into())));
        assert!(app.pl_busy.is_empty());
    }

    fn importing_page(app: &mut App) {
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(lists(app, Ok(vec![my_row("td-1", "Today's Top Hits", "importing", 0)])));
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        let _ = app.update(page(app, "td-1", Ok(my_list("td-1", "importing", 2, 0))));
    }

    /// Review finding 2: polls don't stack, back off after errors, and stop on 404, 401 and no answer.
    #[test]
    fn polling_stops_when_it_should() {
        let (mut app, _) = test_app();
        importing_page(&mut app);
        let now = Instant::now();
        assert!(app.update(Message::PlaylistPoll(now)).units() > 0);
        assert_eq!(app.update(Message::PlaylistPoll(now)).units(), 0, "both fetches still out");
        // Server errors keep the page and back off.
        let _ = app.update(page(&app, "td-1", Err("server said 502".into())));
        let _ = app.update(lists(&app, Err("server said 502".into())));
        assert_eq!(app.list_rows().len(), 2);
        assert_eq!(app.update(Message::PlaylistPoll(now + Duration::from_secs(1))).units(), 0);
        assert!(app.update(Message::PlaylistPoll(now + Duration::from_secs(60))).units() > 0);
        let _ = app.update(page(&app, "td-1", Ok(my_list("td-1", "importing", 3, 0))));
        assert_eq!(app.pl_sync.fails, 0);

        // Deleted elsewhere: the page closes and nothing polls it.
        let _ = app.update(page(&app, "td-1", Err("not found".into())));
        assert_eq!(app.route, Route::Library);
        assert!(toast_is(&app, "That playlist no longer exists"));
        assert!(!app.history.contains(&Route::MyPlaylist("td-1".into())));
        let _ = app.update(lists(&app, Ok(Vec::new())));
        assert!(!app.playlist_import_running());

        // No answer: offline (the poll subscription stops; a stray tick starts nothing).
        let (mut app, _) = test_app();
        importing_page(&mut app);
        let _ = app.update(lists(&app, Err("network: connection refused".into())));
        assert!(app.offline.is_some());
        assert!(app.my_playlists.ready().is_some(), "the list shown stays");
        assert_eq!(app.update(Message::PlaylistPoll(now + Duration::from_secs(60))).units(), 0);

        // Signed out on the server: back to sign in, from the list or the page.
        for list in [true, false] {
            let (mut app, _) = test_app();
            importing_page(&mut app);
            let e = "signed out (401)".to_owned();
            let m = if list { lists(&app, Err(e)) } else { page(&app, "td-1", Err(e)) };
            let _ = app.update(m);
            assert_eq!(app.route, Route::Login, "list: {list}");
        }
    }

    /// Review finding 3: deleting playlist A keeps playlist B on screen.
    #[test]
    fn deleting_another_playlist_keeps_the_open_one() {
        let (mut app, _) = test_app();
        let _ = app.update(lists(&app, Ok(vec![my_row("td-a", "A", "ready", 1), my_row("td-b", "B", "ready", 3)])));
        let _ = app.update(Message::Go(Route::MyPlaylist("td-b".into())));
        let _ = app.update(page(&app, "td-b", Ok(my_list("td-b", "ready", 3, 0))));
        let _ = app.update(Message::PlaylistDeleted("td-a".into(), "A".into(), Ok(())));
        assert_eq!(app.route, Route::MyPlaylist("td-b".into()));
        assert_eq!(app.open_playlist().map(|p| p.id.as_str()), Some("td-b"));
        assert_eq!(app.list_rows().len(), 3);
    }

    /// Review finding 4: answers to older fetches never undo a newer state.
    #[test]
    fn old_answers_never_undo_newer_state() {
        let (mut app, _) = test_app();
        importing_page(&mut app);
        let _ = app.update(Message::PlaylistPoll(Instant::now()));
        let (old_page, old_list) = (app.pl_sync.page.0, app.pl_sync.list.0);
        // The user renames while that poll is out; ticks start nothing until the server answers.
        let _ = app.update(Message::RenameStart);
        let _ = app.update(Message::RenameInput("Road trip".into()));
        let _ = app.update(Message::RenameSubmit);
        assert_eq!(app.update(Message::PlaylistPoll(Instant::now())).units(), 0);
        let _ = app.update(Message::MyPlaylistLoaded("td-1".into(), old_page, Ok(my_list("td-1", "importing", 2, 0))));
        let _ = app.update(Message::MyPlaylistsLoaded(old_list, Ok(vec![my_row("td-1", "Today's Top Hits", "importing", 2)])));
        assert_eq!(app.open_playlist().map(|p| p.name.as_str()), Some("Road trip"));
        assert_eq!(app.my_playlists.ready().unwrap()[0].name, "Road trip");
        // The rename lands; the reload after it says ready. An older "importing" arriving late is dropped.
        let _ = app.update(Message::Renamed(Ok(())));
        let newer = app.pl_sync.page.0;
        let _ = app.update(Message::MyPlaylistLoaded("td-1".into(), newer, Ok(MyPlaylist { name: "Road trip".into(), ..my_list("td-1", "ready", 4, 0) })));
        let _ = app.update(Message::MyPlaylistLoaded("td-1".into(), newer - 1, Ok(my_list("td-1", "importing", 2, 0))));
        assert_eq!(app.open_playlist().map(|p| p.state.as_str()), Some("ready"));
        // A list fetched before a delete can't bring the deleted playlist back.
        let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Road trip", "ready", 4), my_row("td-2", "B", "ready", 0)])));
        let _ = app.update(Message::Go(Route::MyPlaylist("td-2".into())));
        let _ = app.update(page(&app, "td-2", Ok(my_list("td-2", "ready", 0, 0))));
        let _ = app.update(Message::PlaylistPoll(Instant::now()));
        let before_delete = app.pl_sync.list.0;
        let _ = app.update(Message::DeletePlaylist);
        let _ = app.update(Message::DeletePlaylist);
        let _ = app.update(Message::PlaylistDeleted("td-2".into(), "B".into(), Ok(())));
        let _ = app.update(Message::MyPlaylistsLoaded(before_delete, Ok(vec![my_row("td-1", "Road trip", "ready", 4), my_row("td-2", "B", "ready", 0)])));
        let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Road trip", "ready", 4)])));
        assert_eq!(app.my_playlists.ready().unwrap().iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["td-1"]);
    }

    /// Review finding 4: Remove names the playlist item, not a position.
    #[test]
    fn remove_takes_out_the_song_by_its_id() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        let _ = app.update(page(&app, "td-1", Ok(my_list("td-1", "ready", 5, 0))));
        // Item 3 is the third song (p2).
        let _ = app.update(Message::RemoveFromPlaylist(3));
        assert_eq!(open_ids(&app), ["p0", "p1", "p3", "p4"]);
        // A second remove of the same item (a double click) takes nothing else.
        let _ = app.update(Message::RemoveFromPlaylist(3));
        assert_eq!(open_ids(&app), ["p0", "p1", "p3", "p4"]);
        // The row menu sends the clicked row's item.
        let _ = app.update(Message::RowAction(2, RowAct::Remove));
        assert_eq!(open_ids(&app), ["p0", "p1", "p4"]);
    }

    /// Review finding 5: failures are said out loud, and undoing them reloads only what's needed.
    #[test]
    fn playlist_failures_are_reported_and_undone() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::OpenNewPlaylist(0, "td-9".into(), Some("server said 500".into())));
        assert_eq!(app.route, Route::MyPlaylist("td-9".into()));
        assert!(toast_is(&app, "Made the playlist, but the song wasn't added: server said 500"));
        // A rename or remove that fails after the user moved on: the list reloads, the page shown stays.
        for remove in [false, true] {
            let (mut app, _) = test_app();
            let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Today's Top Hits", "ready", 3)])));
            let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
            let _ = app.update(page(&app, "td-1", Ok(my_list("td-1", "ready", 3, 0))));
            if remove {
                let _ = app.update(Message::RemoveFromPlaylist(1));
            } else {
                let _ = app.update(Message::RenameStart);
                let _ = app.update(Message::RenameInput("Road trip".into()));
                let _ = app.update(Message::RenameSubmit);
            }
            let _ = app.update(Message::Go(Route::Library));
            let _ = app.update(Message::LibraryLoaded(0, Ok(vec![song("r0", "c")])));
            let list = app.pl_sync.list.0;
            app.list_view.0 = 120.0;
            let r = Err("server said 500".into());
            let _ = app.update(if remove { Message::RemovedFromPlaylist(r) } else { Message::Renamed(r) });
            // Entering a page scrolls it to the top: the Library the user moved to is left alone.
            assert_eq!(app.list_view.0, 120.0, "Library is not re-entered (remove: {remove})");
            assert!(matches!(app.library, Load::Ready(_)), "Library is not reloaded (remove: {remove})");
            assert_eq!(app.route, Route::Library);
            assert!(app.pl_sync.list.0 > list && PlSync::busy(app.pl_sync.list), "the list reloads (remove: {remove})");
            assert!(toast_is(&app, if remove { "Not removed: server said 500" } else { "Not renamed: server said 500" }));
            assert_eq!(app.pl_sync.edits, 0);
        }
    }

    /// Review finding 6: no answer at startup doesn't hide playlists; they load once the server is back.
    #[test]
    fn a_startup_network_failure_keeps_playlists() {
        let (mut app, _) = test_app();
        let _ = app.update(lists(&app, Err("network: connection refused".into())));
        assert!(app.offline.is_some());
        assert!(!app.playlists_forbidden(), "Add to playlist stays");
        let _ = app.view();
        let list = app.pl_sync.list.0;
        let _ = app.update(Message::HealthChecked(Ok(Health { ok: true, name: "tapedeck".into(), version: None, features: Vec::new() })));
        assert_eq!(app.pl_sync.list.0, list + 1, "the list reloads with the server");
        let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Road trip", "ready", 4)])));
        assert_eq!(app.my_playlists.ready().map(Vec::len), Some(1));
    }

    /// Review finding 7: the small ones.
    #[test]
    fn playlist_keys_and_small_fixes() {
        let (mut app, _) = test_app();
        // Offline: Import from a link neither opens the pane nor reads the clipboard.
        let _ = app.update(lists(&app, Err("network: connection refused".into())));
        assert_eq!(app.update(Message::ImportPrompt).units(), 0);
        assert!(!app.palette.open);
        let _ = app.update(Message::HealthChecked(Ok(Health { ok: true, name: "tapedeck".into(), version: None, features: Vec::new() })));
        assert!(app.update(Message::ImportPrompt).units() > 0);
        let _ = app.update(Message::CommandPalette(false));

        // Renaming: ↵ saves (even with the field unfocused) and doesn't play; Play hides its ↵ meanwhile.
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        let _ = app.update(page(&app, "td-1", Ok(my_list("td-1", "ready", 3, 0))));
        let _ = app.update(Message::RenameStart);
        let _ = app.update(Message::RenameInput("Road trip".into()));
        let _ = app.update(named_key(Named::Enter, false));
        assert_eq!(app.pl_edit, None);
        assert_eq!(app.open_playlist().map(|p| p.name.as_str()), Some("Road trip"));
        assert!(app.queue.tracks().is_empty(), "↵ saved, it didn't play");
        // Esc takes back a Delete that asked once.
        let _ = app.update(Message::DeletePlaylist);
        assert!(app.pl_confirm);
        let _ = app.update(named_key(Named::Escape, false));
        assert!(!app.pl_confirm);

        // A new playlist's name takes focus only on its own page, and not after signing out.
        let _ = app.update(Message::OpenNewPlaylist(0, "td-9".into(), None));
        assert!(app.pl_focus);
        let _ = app.update(Message::Go(Route::Library));
        assert!(!app.pl_focus);
        let _ = app.update(Message::OpenNewPlaylist(0, "td-9".into(), None));
        let _ = app.update(Message::SignOut);
        assert!(!app.pl_focus);

        // A pasted YouTube playlist link's row says what ↵ does.
        let (mut app, _) = test_app();
        let _ = app.update(Message::CommandPalette(true));
        let _ = app.update(Message::SearchInput("https://music.youtube.com/playlist?list=PLx1y2abcdef".into()));
        assert_eq!(palette::link_title(&app).as_deref(), Some("Import as playlist"));
        let _ = app.view();
        let _ = app.update(Message::SearchInput("https://music.youtube.com/browse/MPREb_abc123".into()));
        assert_eq!(palette::link_title(&app).as_deref(), Some("Open album"));
    }

    #[test]
    fn shuffle_keeps_every_song() {
        let rows: Vec<Track> = (0..20).map(|i| song(&format!("s{i}"), "c")).collect();
        let out = shuffled(&rows, 12345);
        assert_ne!(out, rows, "a 20-song shuffle with this seed moves something");
        let mut a: Vec<_> = out.iter().map(|t| t.title.clone()).collect();
        let mut b: Vec<_> = rows.iter().map(|t| t.title.clone()).collect();
        a.sort();
        b.sort();
        assert_eq!(a, b);
        assert!(shuffled(&[], 1).is_empty());
    }

    #[test]
    fn shelves_have_room_for_what_they_hold() {
        // A cover shelf: its title, then a card (padding, cover, two caption lines, padding) and nothing left over.
        let card = 2.0 * th::CARD_PAD + th::COVER_SHELF + th::S8 + th::TITLE.line + th::CAPTION_LINE_GAP + th::SECONDARY.line;
        assert_eq!(shelf_height("moment"), th::SHELF_HEAD + card);
        // Quick picks: its title, a small gap and three rows fit before the next shelf starts.
        let rows = th::SHELF_HEAD + th::S4 + 3.0 * th::QUICK_ROW;
        assert!(rows <= shelf_height("genius-mix") + th::SECTION_GAP - th::S16, "{rows}");
    }

    // ---------------------------------------------------------------- onboarding and Profile

    use crate::onboard::{Msg as Ob, Step};

    fn enter() -> Message {
        Message::Key(
            keyboard::Event::KeyPressed {
                key: K::Named(Named::Enter),
                modified_key: K::Named(Named::Enter),
                physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
                location: keyboard::Location::Standard,
                modifiers: Modifiers::empty(),
                text: None,
                repeat: false,
            },
            false,
        )
    }

    /// Steps 3 to 6 move by update() alone: Skip, Continue and Back, each step draws, and "Open Tapedeck" leaves
    /// the person on Discover with the onboarding gone.
    #[test]
    fn onboarding_steps_move_by_update_and_finish_on_discover() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::Onboard(Ob::Start(Step::Taste, false)));
        assert_eq!(app.onboarding_step(), Some(Step::Taste));
        let _ = app.view();
        let _ = app.update(Message::Onboard(Ob::Back));
        assert_eq!(app.onboarding_step(), Some(Step::Taste), "a first run can't go back to the account step");
        let _ = app.update(Message::Onboard(Ob::Skip));
        assert_eq!(app.onboarding_step(), Some(Step::Playlists));
        let _ = app.view();
        let _ = app.update(Message::Onboard(Ob::Next));
        assert_eq!(app.onboarding_step(), Some(Step::Phone));
        let _ = app.update(Message::Onboard(Ob::Back));
        assert_eq!(app.onboarding_step(), Some(Step::Playlists));
        let _ = app.update(Message::Onboard(Ob::Next));
        app.set_lan_address(Some("http://192.168.1.42:4540".into()));
        let _ = app.view();
        assert!(app.onboarding.as_ref().unwrap().qr.is_some(), "the phone step has a QR code for the address");
        let _ = app.update(Message::Onboard(Ob::Next));
        assert_eq!(app.onboarding_step(), Some(Step::Done));
        let _ = app.view();
        let _ = app.update(Message::Onboard(Ob::Next));
        assert_eq!(app.onboarding_step(), None);
        assert_eq!(app.route, Route::Discover);
    }

    /// ↵ outside a field is Continue; the player's shortcuts (⌘K) wait until the onboarding closes.
    #[test]
    fn enter_continues_and_player_shortcuts_wait() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Onboard(Ob::Start(Step::Playlists, false)));
        let settle = |app: &mut App| app.onboarding.as_mut().unwrap().changed = Instant::now() - Duration::from_secs(1);
        settle(&mut app);
        let _ = app.update(enter());
        assert_eq!(app.onboarding_step(), Some(Step::Phone));
        let _ = app.update(enter());
        assert_eq!(app.onboarding_step(), Some(Step::Phone), "a double press doesn't skip the next step");
        settle(&mut app);
        let _ = app.update(enter());
        assert_eq!(app.onboarding_step(), Some(Step::Done));
        let _ = app.update(press("k", Modifiers::COMMAND));
        assert!(!app.palette.open);
    }

    /// Continue on the taste step saves the picks (and only a change); Skip leaves them.
    #[test]
    fn taste_continue_saves_picks_and_skip_does_not() {
        let (mut app, _) = test_app();
        let artist = |id: &str| Track { title: id.into(), artist_id: Some(id.into()), kind: Kind::Artist, ..Default::default() };
        let _ = app.update(Message::Onboard(Ob::Start(Step::Taste, false)));
        let _ = app.update(Message::Onboard(Ob::Toggle(artist("UCa"))));
        let _ = app.update(Message::Onboard(Ob::Skip));
        assert!(app.onboarding.as_ref().unwrap().saved.is_empty(), "Skip saves nothing");
        let _ = app.update(Message::Onboard(Ob::Back));
        let _ = app.update(Message::Onboard(Ob::Toggle(artist("UCb"))));
        let _ = app.update(Message::Onboard(Ob::Next));
        let o = app.onboarding.as_ref().unwrap();
        assert_eq!(o.saved.iter().map(|p| p.artist_id.as_str()).collect::<Vec<_>>(), ["UCa", "UCb"]);
        assert_eq!(o.step, Step::Playlists);
    }

    fn answer(app: &App, m: Ob) -> Message {
        Message::Onboard(Ob::Answer(app.onboarding.as_ref().unwrap().id, Box::new(m)))
    }

    /// An answer to a request made by an earlier onboarding (closed, or replayed since) changes nothing.
    #[test]
    fn stale_onboarding_answers_are_dropped() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Onboard(Ob::Start(Step::Taste, false)));
        let old = answer(&app, Ob::Suggested(Ok(tapedeck_core::TasteSuggest {
            artists: vec![Track { title: "Old".into(), artist_id: Some("UCold".into()), ..Default::default() }],
            picked: vec![],
        })));
        let _ = app.update(Message::Onboard(Ob::Start(Step::Taste, true)));
        let _ = app.update(old);
        assert!(matches!(app.onboarding.as_ref().unwrap().suggest, Load::Loading), "the new onboarding's request is still out");
    }

    /// ↵ twice on the same link imports it once; a server that stops answering ends the watch with a message.
    #[test]
    fn an_import_runs_once_and_lost_contact_ends_visibly() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Onboard(Ob::Start(Step::Playlists, false)));
        let _ = app.update(Message::Onboard(Ob::Link("https://music.youtube.com/playlist?list=PLx".into())));
        let _ = app.update(Message::Onboard(Ob::Import));
        let started = tapedeck_core::ImportStarted { id: "td-1".into(), name: "Mix".into(), source: None, state: "importing".into(), total: 10, truncated: false };
        let _ = app.update(answer(&app, Ob::Imported(Ok(started))));
        let _ = app.update(Message::Onboard(Ob::Import));
        let o = app.onboarding.as_ref().unwrap();
        assert!(matches!(o.import, Some(Load::Ready(_))) && o.polls == 1, "no second import, one read so far");
        let read = |id: &str, state: &str| tapedeck_core::MyPlaylist {
            id: id.into(),
            name: "Mix".into(),
            source: None,
            source_url: None,
            state: state.into(),
            missed: vec![],
            created: None,
            updated: None,
            items: vec![],
            role: None,
            by: None,
        };
        let _ = app.update(answer(&app, Ob::PlaylistLoaded(Ok(read("td-0", "ready")))));
        assert!(app.onboarding.as_ref().unwrap().playlist.is_none(), "a read of another import is dropped");
        let _ = app.update(answer(&app, Ob::PlaylistLoaded(Ok(read("td-1", "importing")))));
        assert!(app.onboarding.as_ref().unwrap().importing());
        for _ in 0..crate::onboard::IMPORT_POLL_FAILS {
            let _ = app.update(answer(&app, Ob::PlaylistLoaded(Err("network: refused".into()))));
        }
        let o = app.onboarding.as_ref().unwrap();
        assert!(matches!(o.import, Some(Load::Failed(_))) && !o.importing(), "polling stops with a message");
        let _ = app.view();
        // An import the server gave up on says so instead of "All done".
        let _ = app.update(Message::Onboard(Ob::Link("https://music.youtube.com/playlist?list=PLy".into())));
        let _ = app.update(Message::Onboard(Ob::Import));
        let started = tapedeck_core::ImportStarted { id: "td-2".into(), name: "Mix".into(), source: None, state: "importing".into(), total: 10, truncated: false };
        let _ = app.update(answer(&app, Ob::Imported(Ok(started))));
        let _ = app.update(answer(&app, Ob::PlaylistLoaded(Ok(read("td-2", "failed")))));
        assert!(matches!(app.onboarding.as_ref().unwrap().import, Some(Load::Failed(_))));
    }

    /// A playlist brought over in the welcome is in Your Library when Tapedeck opens, also when the welcome was closed before
    /// the server had read the link.
    #[test]
    fn a_playlist_from_the_welcome_is_in_your_library() {
        for closed_first in [false, true] {
            let (mut app, _) = test_app();
            let _ = app.update(lists(&app, Ok(vec![]))); // read at sign-in, before the welcome opens
            let _ = app.update(Message::Onboard(Ob::Start(Step::Playlists, false)));
            let _ = app.update(Message::Onboard(Ob::Link(LINK.into())));
            let _ = app.update(Message::Onboard(Ob::Import));
            let imported = answer(&app, Ob::Imported(Ok(started("td-1", 2, false))));
            if closed_first {
                let _ = app.update(Message::Onboard(Ob::Finish));
            }
            let asked = app.pl_sync.list.0;
            let _ = app.update(imported.clone());
            assert_eq!(app.pl_sync.list.0, asked + 1, "closed first: {closed_first}");
            // Signed out since: there is nothing to ask for.
            let _ = app.update(Message::SignOut);
            let asked = app.pl_sync.list.0;
            let _ = app.update(imported);
            assert_eq!(app.pl_sync.list.0, asked);
        }
    }

    /// One playlist is done and another link is in the field: Continue brings that one over too, and no link twice.
    #[test]
    fn continue_imports_a_second_link_after_the_first_is_done() {
        const SECOND: &str = "https://open.spotify.com/playlist/37i9dQZF1DX0XUsuxWHRQd";
        let (mut app, _) = test_app();
        let _ = app.update(Message::Onboard(Ob::Start(Step::Playlists, false)));
        let _ = app.update(Message::Onboard(Ob::Link(LINK.into())));
        assert_eq!(app.update(Message::Onboard(Ob::Next)).units(), 1);
        let _ = app.update(answer(&app, Ob::Imported(Ok(started("td-1", 2, false)))));
        let _ = app.update(answer(&app, Ob::PlaylistLoaded(Ok(my_list("td-1", "ready", 2, 0)))));
        let _ = app.update(Message::Onboard(Ob::Back));
        assert_eq!(app.update(Message::Onboard(Ob::Next)).units(), 0, "that one is done");
        let _ = app.update(Message::Onboard(Ob::Back));
        let _ = app.update(Message::Onboard(Ob::Link(SECOND.into())));
        assert_eq!(app.update(Message::Onboard(Ob::Next)).units(), 1, "the second link never left the app");
        assert_eq!(app.onboarding.as_ref().unwrap().imported.as_deref(), Some(SECOND));
    }

    /// The Profile page's "Replay welcome tour" opens the welcome, which goes on to taste and back.
    #[test]
    fn replay_opens_the_welcome_and_back_returns_to_it() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Onboard(Ob::Start(Step::Welcome, true)));
        let _ = app.view();
        let _ = app.update(Message::Onboard(Ob::Next));
        assert_eq!(app.onboarding_step(), Some(Step::Taste));
        let _ = app.update(Message::Onboard(Ob::Back));
        assert_eq!(app.onboarding_step(), Some(Step::Welcome));
    }

    fn profile() -> tapedeck_core::Profile {
        use tapedeck_core::{PlayedTrack, PlaylistCard, ProfileStats, TopArtist};
        let snooze = Track { title: "Snooze".into(), artists: vec!["SZA".into()], video_id: Some("snoozeAAAAA".into()), ..Default::default() };
        tapedeck_core::Profile {
            account: "owner".into(),
            username: Some("rowan".into()),
            display_name: "rowan".into(),
            owner: true,
            devices: 1,
            stats: ProfileStats { minutes_week: 812, streak_days: 9, plays_week: 214, downloads: 63 },
            top_artists: vec![TopArtist { name: "SZA".into(), artist_id: Some("UCsza".into()), cover: Some("https://x/a".into()), plays: 97 }],
            top_songs: vec![PlayedTrack { track: snooze.clone(), plays: 27, ts: 0.0 }],
            playlist_count: 1,
            playlists: vec![PlaylistCard {
                id: "td-1".into(),
                name: "Late drive".into(),
                count: 24,
                covers: ["1", "2", "3", "4"].map(|c| format!("https://x/{c}")).to_vec(),
            }],
            recent: vec![PlayedTrack { track: snooze, plays: 0, ts: 1.0 }],
        }
    }

    #[test]
    fn profile_page_loads_draws_and_edits_the_name() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Profile));
        assert!(matches!(app.profile, Load::Loading));
        let _ = app.update(Message::ProfileLoaded(0, Ok(profile())));
        let _ = app.view();
        let _ = app.update(Message::Resized(Size::new(1280.0, 720.0)));
        let _ = app.view();
        let _ = app.update(Message::EditName(Some("Rowan M".into())));
        let _ = app.view();
        let _ = app.update(Message::NameSaved(0, Ok("Rowan M".into())));
        assert!(app.name_edit.is_none());
        assert_eq!(app.profile.ready().map(|p| p.display_name.as_str()), Some("Rowan M"));
        let _ = app.update(Message::Resized(Size::new(390.0, 844.0)));
        let _ = app.view();
    }

    #[test]
    fn play_a_mix_plays_the_first_shelf_with_songs() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayMix);
        assert_eq!(app.route, Route::Discover, "no feed yet: the button goes to Discover");
        let mut f = feed();
        let lists = tapedeck_core::Shelf {
            id: "catalog-mood-chill".into(),
            title: "Chill".into(),
            subtitle: None,
            items: vec![Track { title: "A list".into(), kind: Kind::Playlist, playlist_id: Some("RDx".into()), ..Default::default() }],
        };
        f.shelves.insert(0, lists);
        assert_eq!(mix_shelf(&f), Some((1, 0)), "a shelf of playlists is not a mix");
        app.feed = Load::Ready(f);
        let _ = app.update(Message::PlayMix);
        assert_eq!(calls.borrow().loads, 1);
        assert_eq!(app.queue.current().and_then(|t| t.video_id.clone()).as_deref(), Some("genius-mix0"));
        assert_eq!(app.playing_from.as_deref(), Some("Quick picks"));
    }

    #[test]
    fn the_shortcuts_tip_shows_on_the_first_sound_and_never_again() {
        let store = Store::default();
        let shown = store.tip_shown.clone();
        let (mut app, calls) = test_app_with(store);
        let _ = app.update(Message::PlayList(vec![song("v1", "c"), song("v2", "c")], 0));
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(app.toast.is_none(), "not before the song sounds");
        calls.borrow_mut().pos = 0.5;
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(app.toast.as_ref().is_some_and(|(_, t, _)| t == SHORTCUTS_TIP));
        assert!(*shown.borrow());
        let _ = app.update(Message::ToastClose);
        calls.borrow_mut().pos = 0.0;
        let _ = app.update(Message::Next);
        calls.borrow_mut().pos = 0.5;
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(app.toast.is_none(), "said once only");
    }

    #[test]
    fn the_first_launch_has_autoplay_on_and_half_volume() {
        let (app, calls) = test_app();
        assert!(app.queue.autoplay());
        assert_eq!(app.volume, DEFAULT_VOLUME);
        assert_eq!(calls.borrow().volumes.first(), Some(&0.5));
    }

    #[test]
    fn files_dropped_together_are_one_import_and_old_errors_clear() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::FileDropped("/x/Playlist1.json".into()));
        let _ = app.update(Message::FileDropped("/x/YourLibrary.json".into()));
        assert_eq!(app.import_drops.len(), 2, "both files wait for the drop to settle");
        let _ = app.update(Message::DropsSettled);
        assert!(app.import_drops.is_empty());
        assert_eq!(app.route, Route::Import);
        assert_eq!(app.import_note, Some((false, "Reading your export…".to_owned())), "one import started");
        app.import_note = Some((true, "That zip is larger than 1 GB.".to_owned()));
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::Go(Route::Import));
        assert_eq!(app.import_note, None);
    }

    #[test]
    fn a_progress_poll_waits_for_the_last_answer() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Import));
        assert!(app.import_polling);
        let _ = app.update(Message::ImportLoaded(0, Ok(None)));
        assert!(!app.import_polling);
    }

    fn job() -> Box<ImportJob> {
        Box::new(ImportJob {
            id: 1,
            service: "spotify".into(),
            state: "matching".into(),
            error: None,
            total: 1,
            done: 0,
            playlists: 1,
            songs: Default::default(),
            likes: Default::default(),
            artists: Default::default(),
            missed: vec![],
            missed_count: 0,
        })
    }

    #[test]
    fn a_drop_on_the_sign_in_screen_is_not_an_import() {
        let (mut app, _) = test_app();
        app.route = Route::Login;
        let _ = app.update(Message::FileDropped("/x/export.zip".into()));
        assert!(app.import_drops.is_empty());
        assert_eq!(app.route, Route::Login);
    }

    #[test]
    fn a_second_upload_waits_for_the_first() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::ImportPath("/x/a.zip".into()));
        assert!(app.import_sending());
        app.import_skipped = vec!["kept".into()];
        let _ = app.update(Message::ImportPath("/x/b.zip".into()));
        assert_eq!(app.import_skipped, vec!["kept".to_owned()], "the second upload never started");
        let _ = app.update(Message::FileDropped("/x/c.zip".into()));
        assert!(app.import_drops.is_empty(), "a drop while one is on its way is ignored");
    }

    #[test]
    fn upload_answers_sign_out_on_401_drop_after_sign_out_and_carry_the_skipped_list() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Import));
        let _ = app.update(Message::ImportSent(0, Ok((job(), vec!["cat.jpg (not part of a music export)".into()]))));
        assert_eq!(app.import_skipped, vec!["cat.jpg (not part of a music export)".to_owned()]);
        assert!(app.import_running());
        let _ = app.update(Message::ImportSent(0, Err((false, "No library file Tapedeck could read: Playlist401.json (too large).".into()))));
        assert_ne!(app.route, Route::Login, "a file name with 401 in it is not a sign-out");
        let _ = app.update(Message::ImportSent(0, Err((true, "signed out (401)".into()))));
        assert_eq!(app.route, Route::Login, "a 401 while sending signs out");
        let _ = app.update(Message::ImportSent(0, Ok((job(), vec![]))));
        assert!(matches!(app.import, Load::Idle), "an answer from before the sign-out is dropped");
        let _ = app.update(Message::ImportLoaded(0, Ok(Some(job()))));
        assert!(matches!(app.import, Load::Idle), "so is progress asked for before it");
        assert!(!app.import_polling, "and polling can start again after signing back in");
    }

    /// The server makes an export's playlists at once, still importing: Your Library shows them from the start and follows
    /// them, and when the import ends it reads them and the likes again.
    #[test]
    fn an_imported_library_shows_in_your_library() {
        let (mut app, _) = test_app();
        let _ = app.update(lists(&app, Ok(vec![])));
        let _ = app.update(Message::Go(Route::Import));
        let before = app.pl_sync.list.0;
        let _ = app.update(Message::ImportSent(0, Ok((job(), vec![]))));
        let started = app.pl_sync.list.0 - before;
        let _ = app.update(lists(&app, Ok(vec![my_row("td-1", "Road trip", "importing", 0)])));
        assert!(app.side_routes().contains(&Route::MyPlaylist("td-1".into())) && app.playlist_import_running());
        let going = app.update(Message::ImportLoaded(0, Ok(Some(job())))).units();
        let ended = app.update(Message::ImportLoaded(0, Ok(Some(finished_job())))).units();
        assert_eq!((started, going, ended > 1), (1, 0, true), "asked for at the start, while it runs, at the end");
    }

    /// Nobody waits on the Import page for thousands of songs: the import is followed wherever they are, to its end.
    #[test]
    fn an_import_is_followed_on_every_page() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::Go(Route::Import));
        let _ = app.update(Message::ImportLoaded(0, Ok(Some(job()))));
        let _ = app.update(Message::Go(Route::Library));
        let polls = app.subscription().units();
        let _ = app.update(Message::ImportLoaded(0, Ok(Some(finished_job()))));
        assert_eq!(app.subscription().units(), polls - 1, "one poll less once it is done");
    }

    fn finished_job() -> Box<ImportJob> {
        let mut j = job();
        j.state = "done".into();
        j.done = 1;
        j
    }

    #[test]
    fn refresh_dedupes_in_flight_and_clears_on_response() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::FeedLoaded(0, 1, Ok(feed())));
        assert!(!app.feed_refreshing);
        let _ = app.update(Message::RefreshFeed);
        let refresh_seq = app.feed_refresh_seq;
        assert!(app.feed_refreshing);
        // A second refresh while one is already in flight is a no-op and keeps the existing feed shown.
        let _ = app.update(Message::RefreshFeed);
        assert!(app.feed_refreshing);
        assert!(matches!(app.feed, Load::Ready(_)));
        // An older startup feed response landing during a manual refresh does not clear `feed_refreshing`.
        let _ = app.update(Message::FeedLoaded(0, refresh_seq - 1, Ok(feed())));
        assert!(app.feed_refreshing);
        // A transient error for the active refresh keeps the existing feed on screen and clears the busy flag.
        let _ = app.update(Message::FeedLoaded(0, refresh_seq, Err("server said 503".into())));
        assert!(!app.feed_refreshing);
        assert!(matches!(app.feed, Load::Ready(_)));
    }

    #[test]
    fn revisiting_cached_album_shows_immediately_and_signout_clears_cache() {
        let (mut app, _) = test_app();
        let alb = Album {
            album_id: "MPRE1".into(),
            title: "Test Album".into(),
            year: Some("2026".into()),
            cover: None,
            artists: vec!["Artist".into()],
            tracks: vec![song("v1", "c1")],
        };
        let _ = app.update(Message::Go(Route::Album("MPRE1".into())));
        assert!(matches!(app.album, Load::Loading));
        let _ = app.update(Message::AlbumLoaded(0, Ok(alb.clone())));
        let _ = app.update(Message::Go(Route::Discover));
        // Revisiting the album hydrates immediately from the LRU cache instead of flashing a blank skeleton.
        let _ = app.update(Message::Go(Route::Album("MPRE1".into())));
        assert!(app.album.ready().is_some_and(|a| a.album_id == "MPRE1"));
        // Sign out drops all cached pages and ignores late responses from the old session.
        let _ = app.update(Message::SignOut);
        assert!(app.album_cache.is_empty());
        let _ = app.update(Message::FeedLoaded(0, 99, Ok(feed())));
        assert!(matches!(app.feed, Load::Idle), "stale feed from signed-out session must be dropped");
        let _ = app.update(Message::AlbumLoaded(0, Ok(alb)));
        assert!(app.album_cache.is_empty(), "stale album from signed-out session must be dropped");
    }

    #[test]
    fn cmd_r_reloads_current_page_without_marking_discover_refreshing() {
        let (mut app, _) = test_app();
        let cmd_r = || {
            Message::Key(
                keyboard::Event::KeyPressed {
                    key: K::Character("r".into()),
                    modified_key: K::Character("r".into()),
                    physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
                    location: keyboard::Location::Standard,
                    modifiers: Modifiers::COMMAND,
                    text: None,
                    repeat: false,
                },
                false,
            )
        };
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(cmd_r());
        assert!(!app.feed_refreshing, "⌘R on Library should reload Library, not mark Discover refreshing");
        app.route = Route::Login;
        let _ = app.update(cmd_r());
        assert!(!app.feed_refreshing, "⌘R on Login must never trigger an unauthenticated feed refresh");
    }

    #[test]
    fn tick_preloads_next_track_once_underway() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c1"), song("v2", "c2")], 0));
        calls.borrow_mut().pos = 2.0;
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(calls.borrow().preloads.is_empty(), "too early to preload at 2 s");
        calls.borrow_mut().pos = 9.0;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().preloads.len(), 1);
        assert!(calls.borrow().preloads[0].contains("/api/stream/v2"));
        // Subsequent ticks do not re-preload the same track.
        calls.borrow_mut().pos = 12.0;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().preloads.len(), 1);
    }

    #[test]
    fn closing_palette_never_freezes_ghosted_after_a_frame_stall() {
        let (mut app, _) = test_app();
        // Settle startup animations and initial feed loading so only the palette drives `animating()`.
        let old = Instant::now() - Duration::from_secs(10);
        app.tint.start = old;
        app.track_start = old;
        app.lyric_line.1 = old;
        app.feed = Load::Ready(Feed { generated: 0.0, cold_start: false, shelves: Vec::new(), start_with_song: Vec::new() });
        app.now = old + Duration::from_secs(5);
        assert!(!app.animating(), "settled app must be idle before opening palette");

        // Open palette, then close it (as Enter on an Artist result does).
        let _ = app.update(Message::CommandPalette(true));
        let _ = app.update(Message::CommandPalette(false));
        assert!(!app.palette.open);
        assert!(app.palette.closed.is_some());

        // Exact frozen-Windows state: palette closed 200 ms ago (past PANE_CLOSE = 100 ms),
        // while `app.now` stalled at +40 ms after close.
        let t0 = Instant::now() - Duration::from_millis(200);
        app.palette.closed = Some(t0);
        app.now = t0 + Duration::from_millis(40);

        // 1. `animating()` must stay true until `Message::Frame` advances `app.now` past PANE_CLOSE.
        assert!(app.animating(), "window::frames() must stay subscribed while app.now lags behind PANE_CLOSE");
        // 2. `pane_alpha()` and `palette_overlay()` must not draw a ghosted overlay once PANE_CLOSE elapsed.
        assert!(app.pane_alpha().is_none(), "elapsed close animation must not draw a ghosted pane");
        assert!(app.palette_overlay().is_none(), "elapsed close animation must not trap clicks with a scrim");

        // 3. Once a frame arrives at/after t0 + PANE_CLOSE, `palette.closed` clears and `animating()` stops.
        let _ = app.update(Message::Frame(t0 + motion::PANE_CLOSE));
        assert!(app.palette.closed.is_none(), "Frame past PANE_CLOSE must clear palette.closed");
        assert!(!app.animating(), "animating() must stop once palette close finishes");
        assert!(app.pane_alpha().is_none());

        // 4. `Message::Tick` advancing past PANE_CLOSE also clears `palette.closed`.
        app.palette.closed = Some(t0);
        app.now = t0 + Duration::from_millis(40);
        let _ = app.update(Message::Tick(t0 + motion::PANE_CLOSE));
        assert!(app.palette.closed.is_none(), "Tick past PANE_CLOSE must clear palette.closed");
        assert!(!app.animating());

        // 5. Clicking the scrim (`CommandPalette(false)`) or pressing Escape while closing dismisses immediately.
        let _ = app.update(Message::CommandPalette(true));
        let _ = app.update(Message::CommandPalette(false));
        assert!(!app.palette.open && app.palette.closed.is_some());
        let _ = app.update(Message::CommandPalette(false));
        assert!(app.palette.closed.is_none(), "CommandPalette(false) while closing must dismiss immediately");
        assert!(app.pane_alpha().is_none());
        assert!(app.palette_overlay().is_none());

        let _ = app.update(Message::CommandPalette(true));
        let _ = app.update(Message::CommandPalette(false));
        assert!(app.palette.closed.is_some());
        let _ = app.update(named_key(Named::Escape, false));
        assert!(app.palette.closed.is_none(), "Escape while closing must dismiss immediately");

        // 6. Normal (unstalled) mid-fade animation still animates smoothly and clears at PANE_CLOSE.
        let _ = app.update(Message::CommandPalette(true));
        let _ = app.update(Message::CommandPalette(false));
        assert!(app.palette.closed.is_some());
        let future = Instant::now() + Duration::from_secs(1);
        app.palette.closed = Some(future);
        app.now = future + Duration::from_millis(40);
        let alpha = app.pane_alpha().expect("mid-fade alpha during PANE_CLOSE");
        assert!(alpha > 0.0 && alpha < 1.0, "expected partial fade alpha, got {alpha}");
        assert!(app.animating());
        let _ = app.update(Message::Frame(future + motion::PANE_CLOSE));
        assert!(app.palette.closed.is_none());
        assert!(app.pane_alpha().is_none());
        assert!(!app.animating());
    }

    #[test]
    fn desktop_menu_toggles_closes_on_escape_action_and_formats_lan_line() {
        let (mut app, _) = test_app();
        let _ = app.update(Message::FeedLoaded(0, 1, Ok(feed())));
        // Disabled by default (macOS / web): toggling is a no-op and no overlay renders.
        assert!(app.desktop_menu.is_none());
        let _ = app.update(Message::DesktopMenu(true));
        assert!(app.desktop_menu_overlay().is_none());

        // LAN subtitle formatting covers local+addr, local+offline, and remote.
        let local_lan = DesktopMenu { local: true, lan: Some("http://192.168.1.4:4540".into()), open: false };
        assert_eq!(local_lan.lan_line(), "Phones on this Wi-Fi: http://192.168.1.4:4540");
        assert_eq!(
            DesktopMenu { local: true, lan: None, open: false }.lan_line(),
            "Phones on this Wi-Fi: not connected"
        );
        assert_eq!(
            DesktopMenu { local: false, lan: Some("http://192.168.1.4:4540".into()), open: false }.lan_line(),
            "Using your other server"
        );

        // Enable Windows desktop menu and verify toggle + mutual exclusion with other popovers.
        app.desktop_menu = Some(local_lan);
        let _ = app.update(Message::AccountMenu(true));
        let _ = app.update(Message::SleepMenu(true));
        let _ = app.update(Message::CommandPalette(true));
        let _ = app.update(Message::DesktopMenu(true));
        assert!(app.desktop_menu.as_ref().is_some_and(|m| m.open));
        assert!(app.desktop_menu_overlay().is_some());
        assert!(app.account.is_none(), "opening desktop menu closes account menu");
        assert!(!app.sleep_menu, "opening desktop menu closes sleep menu");
        assert!(!app.palette.open, "opening desktop menu closes command palette");
        let _ = app.view();

        // Narrow (390) layout also draws cleanly with desktop menu open.
        let _ = app.update(Message::Resized(Size::new(390.0, 844.0)));
        let _ = app.view();
        let _ = app.update(Message::Resized(Size::new(1440.0, 900.0)));

        // Scrim click closes the popover.
        let _ = app.update(Message::DesktopMenu(false));
        assert!(app.desktop_menu.as_ref().is_some_and(|m| !m.open));
        assert!(app.desktop_menu_overlay().is_none());

        // Escape closes the open desktop menu first without navigating back from NowPlaying.
        let _ = app.update(Message::Go(Route::NowPlaying));
        let _ = app.update(Message::DesktopMenu(true));
        let _ = app.update(named_key(Named::Escape, false));
        assert!(app.desktop_menu.as_ref().is_some_and(|m| !m.open));
        assert_eq!(app.route, Route::NowPlaying, "Escape closed the desktop menu before leaving NowPlaying");
        let _ = app.update(Message::Go(Route::Discover));

        // Choosing a desktop action closes the popover.
        let _ = app.update(Message::DesktopMenu(true));
        let _ = app.update(Message::DesktopAction(DesktopAction::CheckUpdates));
        assert!(app.desktop_menu.as_ref().is_some_and(|m| !m.open));
        assert!(app.desktop_menu_overlay().is_none());

        // Opening AccountMenu, CommandPalette, or SignOut closes an open desktop menu while keeping it enabled.
        for msg in [Message::AccountMenu(true), Message::CommandPalette(true), Message::SignOut] {
            let _ = app.update(Message::DesktopMenu(true));
            assert!(app.desktop_menu.as_ref().is_some_and(|m| m.open));
            let _ = app.update(msg);
            assert!(app.desktop_menu.as_ref().is_some_and(|m| !m.open));
        }

        // Every desktop menu row label fits inside `w::menu_box`'s inner `th::MENU_W` column without truncation.
        let label_room = th::MENU_W - 2.0 * th::ROW_PAD_X - th::ICON_SM - th::PANE_ROW_GAP;
        for label in [
            "Check for Updates…",
            "Show Server Log",
            "Restart Server",
            "Remove Tapedeck Server…",
            "About Tapedeck",
        ] {
            let w = crate::widgets::text_width(label, th::BODY_SM);
            assert!(w <= label_room, "desktop menu label {label:?} is {w:.1} px > {label_room:.1} px room");
        }
    }

    #[test]
    fn tick_tightens_only_near_song_end_and_keeps_idle_rates() {
        let (mut app, calls) = test_app();
        // Idle (no song queued): no tick subscription at all.
        assert_eq!(app.tick_interval_ms(), None);

        let _ = app.update(Message::PlayList(vec![song("a", "ca"), song("b", "cb")], 0));
        calls.borrow_mut().pos = 30.0;
        let _ = app.update(Message::Tick(Instant::now()));
        // Mid-song keeps the normal rates (250 ms outside Now Playing, 100 ms on Now Playing, 1000 ms paused).
        assert_eq!(app.tick_interval_ms(), Some(250));
        let _ = app.update(Message::Go(Route::NowPlaying));
        assert_eq!(app.tick_interval_ms(), Some(100));
        let _ = app.update(Message::Go(Route::Discover));
        calls.borrow_mut().paused = true;
        assert_eq!(app.tick_interval_ms(), Some(1000));
        calls.borrow_mut().paused = false;

        // Within the last 3 s of the track (FakeAudio::duration is 200 s): tightens to 25 ms for prompt hand-off.
        calls.borrow_mut().pos = 197.5;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(app.tick_interval_ms(), Some(25));

        // Decoder EOF (`is_draining`) also tightens even if position/duration metadata has not caught up.
        calls.borrow_mut().pos = 50.0;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(app.tick_interval_ms(), Some(250));
        calls.borrow_mut().draining = true;
        assert_eq!(app.tick_interval_ms(), Some(25));

        // A song that failed to start stays at the normal rate instead of spinning at 25 ms.
        app.reported_playing = false;
        calls.borrow_mut().error = Some("can't read the stream".into());
        calls.borrow_mut().finished = true;
        assert_eq!(app.tick_interval_ms(), Some(250));

        // Normal song end hands off to the next track and drops back to 250 ms.
        app.reported_playing = true;
        calls.borrow_mut().error = None;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("b"));
        calls.borrow_mut().draining = false;
        calls.borrow_mut().finished = false;
        calls.borrow_mut().pos = 0.0;
        assert_eq!(app.tick_interval_ms(), Some(250));
    }

    #[test]
    fn stale_whoami_jobs_and_status_answers_are_dropped_after_sign_out() {
        let (mut app, _) = test_app();
        let old = app.session_gen;
        let _ = app.update(Message::SignOut);
        let _ = app.update(Message::LoginDone(Ok(Session { base: "http://127.0.0.1:9".into(), token: "new-tok".into() })));
        assert_ne!(app.session_gen, old);
        app.account = Some(Load::Loading);

        let old_who = WhoAmI {
            scope: "owner".into(),
            account: "old-owner".into(),
            username: Some("old".into()),
            permissions: Permissions::default(),
            ..Default::default()
        };
        let _ = app.update(Message::WhoAmILoaded(old, Ok(old_who)));
        assert!(app.whoami.is_none(), "stale WhoAmI must be dropped");
        assert!(matches!(app.account, Some(Load::Loading)), "stale WhoAmI must not populate the account menu");

        let _ = app.update(Message::JobsLoaded(old, Ok(jobs())));
        assert!(matches!(app.jobs, Load::Idle), "stale Jobs must be dropped");
        let _ = app.update(Message::JobsLoaded(old, Err("signed out (401)".into())));
        assert_eq!(app.route, Route::Discover, "stale Jobs 401 must not sign out the new session");

        let _ = app.update(Message::StatusLoaded(old, Ok(status(false))));
        assert!(matches!(app.status, Load::Idle), "stale Status must be dropped");
        let _ = app.update(Message::StatusLoaded(old, Err("signed out (401)".into())));
        assert_eq!(app.route, Route::Discover, "stale Status 401 must not sign out the new session");

        // Current-session answers still land normally.
        let cur = app.session_gen;
        let new_who = WhoAmI {
            scope: "owner".into(),
            account: "new-owner".into(),
            username: Some("new".into()),
            permissions: Permissions::default(),
            ..Default::default()
        };
        let _ = app.update(Message::WhoAmILoaded(cur, Ok(new_who)));
        let _ = app.update(Message::JobsLoaded(cur, Ok(jobs())));
        let _ = app.update(Message::StatusLoaded(cur, Ok(status(true))));
        assert_eq!(app.whoami.as_ref().map(|w| w.account.as_str()), Some("new-owner"));
        assert!(matches!(app.jobs, Load::Ready(_)));
        assert!(matches!(app.status, Load::Ready(_)));
    }

    #[test]
    fn occluded_pauses_frames_and_tap_while_preserving_eof_liveness() {
        let (mut app, calls) = test_app();
        let old = Instant::now() - Duration::from_secs(10);
        app.tint.start = old;
        app.track_start = old;
        app.lyric_line.1 = old;
        app.feed = Load::Ready(Feed { generated: 0.0, cold_start: false, shelves: Vec::new(), start_with_song: Vec::new() });
        app.now = old + Duration::from_secs(5);

        let _ = app.update(Message::PlayList(vec![song("a", "ca"), song("b", "cb")], 0));
        let _ = app.update(Message::Go(Route::NowPlaying));
        app.tint.start = old;
        app.track_start = old;
        app.lyric_line.1 = old;
        calls.borrow_mut().pos = 30.0;
        let _ = app.update(Message::Tick(Instant::now()));

        assert!(app.beat_glow_active());
        assert!(app.animating(), "Now Playing ambient beat glow subscribes to frames while visible");
        assert!(calls.borrow().tap_enabled, "PCM tap must be enabled on visible playing Now Playing");
        assert_eq!(app.tick_interval_ms(), Some(100));

        // Hide / occlude window: frames stop completely, PCM tap disables, calm 500 ms playing tick.
        let _ = app.update(Message::VisibilityChanged(false));
        assert!(app.occluded);
        assert!(!app.animating(), "window::frames() must stop completely while occluded");
        assert!(!app.beat_glow_active());
        assert!(!calls.borrow().tap_enabled, "PCM tap must disable when occluded");
        assert_eq!(app.tick_interval_ms(), Some(500), "playing occluded track uses calm 500 ms tick");

        // Near EOF or draining: still tightens to 25 ms so track handoff never stalls when hidden.
        calls.borrow_mut().pos = 197.5;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(app.tick_interval_ms(), Some(25));
        calls.borrow_mut().pos = 40.0;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(app.tick_interval_ms(), Some(500));
        calls.borrow_mut().draining = true;
        assert_eq!(app.tick_interval_ms(), Some(25));
        calls.borrow_mut().draining = false;

        // Paused while occluded: zero timer ticks.
        calls.borrow_mut().paused = true;
        assert_eq!(app.tick_interval_ms(), None, "paused occluded window must not tick at all");
        calls.borrow_mut().paused = false;

        // EOF while occluded still advances the queue cleanly.
        app.reported_playing = true;
        calls.borrow_mut().finished = true;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("b"));
        calls.borrow_mut().finished = false;

        // Returning to visible re-enables frames and PCM tap.
        let _ = app.update(Message::VisibilityChanged(true));
        assert!(!app.occluded);
        assert!(app.beat_glow_active());
        assert!(app.animating());
        assert!(calls.borrow().tap_enabled);
        assert_eq!(app.tick_interval_ms(), Some(100));
    }

    #[test]
    fn low_memory_evicts_covers_persists_and_disables_ambient_visuals_and_tap() {
        let store = Store::default();
        let saved = Rc::clone(&store.low_memory_saved);
        let (mut app, calls) = test_app_with(store);

        let pixel = || iced::widget::image::Handle::from_rgba(1, 1, vec![0u8; 4]);
        for i in 0..120 {
            app.covers.arrived((format!("c-{i}"), crate::covers::PX_SHELF), Ok(pixel()));
        }
        for i in 0..16 {
            app.covers.arrived((format!("l-{i}"), PX_LARGE), Ok(pixel()));
        }
        app.blurs.borrow_mut().insert("ca".into(), pixel());

        let _ = app.update(Message::PlayList(vec![song("a", "ca")], 0));
        let _ = app.update(Message::Go(Route::NowPlaying));
        assert!(app.beat_glow_active());
        assert!(calls.borrow().tap_enabled);

        let _ = app.update(Message::SetLowMemory(true));
        assert!(app.low_memory);
        assert_eq!(*saved.borrow(), vec![true]);
        assert_eq!(app.covers.cap(), crate::covers::CAP_LOW_MEMORY);
        assert_eq!(app.covers.len(), crate::covers::CAP_LOW_MEMORY);
        assert_eq!(app.covers.large_cap(), crate::covers::LARGE_CAP_LOW_MEMORY);
        assert_eq!(app.covers.large_len(), crate::covers::LARGE_CAP_LOW_MEMORY);
        assert!(app.blurs.borrow().is_empty(), "low memory clears cached blurred backdrops");
        assert!(!app.beat_glow_active());
        assert!(!calls.borrow().tap_enabled);

        let _ = app.update(Message::SetLowMemory(false));
        assert!(!app.low_memory);
        assert_eq!(*saved.borrow(), vec![true, false]);
        assert_eq!(app.covers.cap(), crate::covers::CAP_NORMAL);
        assert!(app.beat_glow_active());
        assert!(calls.borrow().tap_enabled);

        // Persisted low-memory preference applies immediately on cold start.
        let (booted, _) = test_app_with(Store { low_memory: true, ..Store::default() });
        assert!(booted.low_memory);
        assert_eq!(booted.covers.cap(), crate::covers::CAP_LOW_MEMORY);
        assert_eq!(booted.covers.large_cap(), crate::covers::LARGE_CAP_LOW_MEMORY);
    }

    #[test]
    fn reduce_motion_disables_ambient_visuals_and_tap() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("a", "ca")], 0));
        let _ = app.update(Message::Go(Route::NowPlaying));
        assert!(app.beat_glow_active());
        assert!(calls.borrow().tap_enabled);

        let _ = app.update(Message::ReduceMotionChanged(true));
        assert!(app.reduce_motion);
        assert!(!app.beat_glow_active());
        assert!(!calls.borrow().tap_enabled);
        assert_eq!(app.beat_glow, 0.0);

        let _ = app.update(Message::ReduceMotionChanged(false));
        assert!(!app.reduce_motion);
        assert!(app.beat_glow_active());
        assert!(calls.borrow().tap_enabled);
    }

    #[test]
    fn adaptive_frame_pace_degrades_after_slow_frames_and_recovers_after_timely_frames() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("a", "ca")], 0));
        let _ = app.update(Message::Go(Route::NowPlaying));
        calls.borrow_mut().beat_level = 0.75;
        assert!(!app.pace.degraded());
        assert!(calls.borrow().tap_enabled);

        let mut t = Instant::now();
        let _ = app.update(Message::Frame(t));
        // Brief hitch (<90 slow frames) must not degrade.
        for _ in 0..40 {
            t += Duration::from_millis(30);
            let _ = app.update(Message::Frame(t));
        }
        assert!(!app.pace.degraded(), "40 slow frames must not degrade yet");
        assert!(app.beat_glow > 0.0, "beat glow tracks audio.beat_level while healthy");

        // Sustained slow frames (>22 ms for 90+ frames) degrade ambient visuals and disable PCM tap.
        for _ in 0..90 {
            t += Duration::from_millis(30);
            let _ = app.update(Message::Frame(t));
        }
        assert!(app.pace.degraded(), "90+ slow frames must degrade ambient visuals");
        assert!(!app.beat_glow_active());
        assert!(!calls.borrow().tap_enabled);
        assert_eq!(app.beat_glow, 0.0);

        // An idle gap (>250 ms) is ignored as a burst boundary rather than poisoning EMA.
        t += Duration::from_secs(5);
        let _ = app.update(Message::Frame(t));

        // 300 timely frames (<14 ms) are not enough to recover (hysteresis needs 600+).
        for _ in 0..300 {
            t += Duration::from_millis(10);
            let _ = app.update(Message::Frame(t));
        }
        assert!(app.pace.degraded(), "must not flap back before 600 timely frames");

        // Sustained timely frames (600+ total with EMA <14 ms) restore ambient visuals and tap.
        for _ in 0..360 {
            t += Duration::from_millis(10);
            let _ = app.update(Message::Frame(t));
        }
        assert!(!app.pace.degraded(), "600+ timely frames must restore ambient visuals");
        assert!(app.beat_glow_active());
        assert!(calls.borrow().tap_enabled);
    }

    #[test]
    fn gapless_advance_updates_metadata_and_preloads_next_without_reloading() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c1"), song("v2", "c2"), song("v3", "c3")], 0));
        let _ = app.update(Message::Go(Route::NowPlaying));
        assert_eq!(calls.borrow().loads, 1);

        // Underway on v1: preloads v2.
        calls.borrow_mut().pos = 10.0;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().preloads.len(), 1);
        assert!(calls.borrow().preloads[0].contains("/api/stream/v2"));

        // Backend seamlessly transitions at EOF into preloaded v2 (even while window is occluded).
        let _ = app.update(Message::VisibilityChanged(false));
        let v2_url = app.client.stream_url("v2");
        {
            let mut c = calls.borrow_mut();
            c.gapless_next = Some(v2_url);
            c.pos = 0.05;
            c.finished = false;
        }
        let _ = app.update(Message::Tick(Instant::now()));

        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("v2"), "queue advanced to v2");
        assert_eq!(calls.borrow().loads, 1, "gapless advance must NOT re-call audio.load()");
        assert!(app.reported_playing, "v2 play event reported immediately on seamless transition");
        assert!(
            matches!(&app.lyrics, Some((id, Load::Loading)) if id == "v2"),
            "Now Playing lyrics reload for v2"
        );
        assert!(app.covers.is_wanted(&("c2".into(), PX_LARGE)), "v2 artwork queued");
        assert_eq!(calls.borrow().preloads.len(), 2, "following track v3 preloaded immediately");
        assert!(calls.borrow().preloads[1].contains("/api/stream/v3"));

        // If the queue changed after preload so gapless_next disagrees with the new next track,
        // fall back to audio.load() so audio and UI never desync.
        let _ = app.update(Message::Enqueue(song("v4", "c4"), true));
        {
            let mut c = calls.borrow_mut();
            c.gapless_next = Some(app.client.stream_url("v3"));
            c.pos = 0.05;
        }
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("v4"));
        assert_eq!(calls.borrow().loads, 2, "mismatched gapless URL must load the expected queue track");
    }

    #[test]
    fn gapless_advance_stops_stale_preloaded_track_when_queue_or_mode_changed() {
        // 1. User clears upcoming with Autoplay ON after Track B was preloaded:
        // QueueClear immediately clears preload; even if a gapless handoff had already raced,
        // stale preloaded Track B is stopped and current Track A is reloaded paused so Play/Seek
        // never hits a dropped decoder if Autoplay finds nothing.
        let (mut app, calls) = test_app();
        assert!(app.queue.autoplay());
        let _ = app.update(Message::PlayList(vec![song("v1", "c1"), song("v2", "c2")], 0));
        calls.borrow_mut().pos = 10.0;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().preloads.len(), 1);

        let _ = app.update(Message::QueueClear);
        assert_eq!(calls.borrow().clear_preloads, 1, "QueueClear must cancel stale preload");
        assert!(app.upcoming().next().is_none());
        let v2_url = app.client.stream_url("v2");
        {
            let mut c = calls.borrow_mut();
            c.gapless_next = Some(v2_url.clone());
            c.pos = 0.02;
        }
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().stops, 1, "stale preloaded v2 must be stopped while Autoplay fetches");
        assert!(!app.audio.is_playing(), "removed track must not keep playing audibly");
        assert_eq!(calls.borrow().loads, 2, "current track reloaded paused so a later Play/Seek has a live decoder");
        assert!(calls.borrow().has_decoder, "decoder must survive if Autoplay returns empty");
        assert!(app.preloaded_next.is_none());

        // 2. Sleep::EndOfSong set after preload: cancels preload immediately; even if gapless raced,
        // stops stale v2, reloads v1 paused with held_at_end=true, and seeking back + Play has a live decoder.
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c1"), song("v2", "c2")], 0));
        calls.borrow_mut().pos = 10.0;
        let _ = app.update(Message::Tick(Instant::now()));
        let _ = app.update(Message::SleepTimer(Some(Sleep::EndOfSong)));
        assert_eq!(calls.borrow().clear_preloads, 1, "EndOfSong must cancel preload immediately");
        assert!(app.preloaded_next.is_none());
        calls.borrow_mut().gapless_next = Some(app.client.stream_url("v2"));
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().stops, 1, "EndOfSong race must stop stale preloaded track");
        assert!(app.held_at_end);
        assert!(!app.audio.is_playing());
        assert!(calls.borrow().has_decoder, "EndOfSong must leave a live paused decoder for seek-back");
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("v1"));

        // Dragging back into the song and pressing Play must resume with a live decoder.
        let _ = app.update(Message::Seek(12.0));
        let _ = app.update(Message::TogglePlay);
        assert!(!app.held_at_end);
        assert!(app.audio.is_playing());
        assert!(calls.borrow().has_decoder, "Play after EndOfSong + seek must not be silent");
        assert_eq!(calls.borrow().seeks, vec![12.0]);

        // 3. Timed sleep while paused and occluded keeps a 1 Hz tick so expiration fires on time.
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c1")], 0));
        let _ = app.update(Message::VisibilityChanged(false));
        calls.borrow_mut().paused = true;
        assert_eq!(app.tick_interval_ms(), None, "paused + occluded with no sleep timer stops ticks");
        let _ = app.update(Message::SleepTimer(Some(Sleep::Minutes(15))));
        assert_eq!(app.tick_interval_ms(), Some(1000), "paused + occluded with sleep timer keeps 1 Hz tick");

        // 4. Following someone started after preload: stops stale preloaded track.
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c1"), song("v2", "c2")], 0));
        calls.borrow_mut().pos = 10.0;
        let _ = app.update(Message::Tick(Instant::now()));
        app.following = Some("friend".into());
        calls.borrow_mut().gapless_next = Some(app.client.stream_url("v2"));
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().stops, 1, "following mode must stop stale preloaded track");
        assert!(!app.audio.is_playing());

        // 5. Autoplay OFF + queue cleared after preload committed: Queue::on_ended emits Effect::Pause,
        // which must still stop stale v2 and reload v1 paused so pressing Play replays v1, not removed v2.
        let (mut app, calls) = test_app();
        let _ = app.update(Message::Autoplay(false));
        assert!(!app.queue.autoplay());
        let _ = app.update(Message::PlayList(vec![song("v1", "c1"), song("v2", "c2")], 0));
        calls.borrow_mut().pos = 10.0;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().preloads.len(), 1);
        let _ = app.update(Message::QueueClear);
        assert!(app.upcoming().next().is_none());
        calls.borrow_mut().gapless_next = Some(app.client.stream_url("v2"));
        calls.borrow_mut().pos = 0.02;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().stops, 1, "Autoplay OFF + QueueClear must stop stale preloaded v2");
        assert_eq!(calls.borrow().loads, 2, "must reload current v1 paused instead of keeping v2 decoder");
        assert!(
            calls.borrow().last_load.as_deref().is_some_and(|u| u.contains("/api/stream/v1")),
            "reloaded decoder must belong to v1, got {:?}",
            calls.borrow().last_load
        );
        assert!(!app.audio.is_playing());
        assert!(calls.borrow().has_decoder);
        let _ = app.update(Message::TogglePlay);
        assert!(app.audio.is_playing());
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("v1"));
    }

    #[test]
    fn now_playing_renders_codec_badge_and_settings_renders_low_memory_toggle() {
        for size in [Size::new(1440.0, 900.0), Size::new(1280.0, 720.0), Size::new(390.0, 844.0)] {
            let mut d = Drive::new(size);
            let _ = d.app.update(Message::PlayList(vec![song("v1", "c1")], 0));
            let _ = d.app.update(Message::Go(Route::NowPlaying));
            d.calls.borrow_mut().stream_info = Some(tapedeck_core::audio::StreamInfo {
                codec: "AAC".into(),
                kbps: Some(128),
            });
            d.calls.borrow_mut().pos = 42.0;
            let _ = d.app.update(Message::Tick(Instant::now()));

            let found = d.find("AAC 128 kbps");
            assert_eq!(found.len(), 1, "codec badge must render on Now Playing at {size:?}");
            assert!(
                found[0].x >= 0.0 && found[0].x + found[0].width <= size.width && found[0].y + found[0].height <= size.height,
                "codec badge must fit inside {size:?}, got {:?}",
                found[0]
            );

            d.calls.borrow_mut().stream_info = None;
            assert!(d.find("AAC 128 kbps").is_empty(), "badge hides when stream_info is None");
        }

        // Settings renders the Low memory toggle with its description.
        let mut d = Drive::new(Size::new(1440.0, 900.0));
        let _ = d.app.update(Message::Go(Route::Settings));
        assert_eq!(d.find("Low memory").len(), 1);
        assert_eq!(d.find("Fewer cached covers and calmer visuals").len(), 1);
    }

    #[test]
    fn smart_repeat_jumps_on_tick_and_disables_on_pause_or_track_change() {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::PlayList(vec![song("v1", "c1"), song("v2", "c2")], 0));
        let _ = app.update(Message::ToggleSmartRepeat);
        assert!(app.smart_repeat);
        assert!(app.smart_repeat_loading);

        let plan = SmartRepeatPlan {
            available: true,
            bpm: Some(120.0),
            beats: vec![10.0, 60.0],
            last_branch: Some(60.0),
            jumps: vec![tapedeck_core::SmartRepeatJump { exit: 60.0, enter: 10.0, distance: 0.1 }],
        };
        let _ = app.update(Message::SmartRepeatLoaded(app.session_gen, "v1".into(), Ok(plan)));
        assert!(app.smart_repeat);
        assert!(!app.smart_repeat_loading);
        assert!(app.smart_repeat_plan.is_some());

        calls.borrow_mut().pos = 55.0;
        let _ = app.update(Message::Tick(Instant::now()));
        assert!(calls.borrow().seeks.is_empty());

        calls.borrow_mut().pos = 60.0;
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(calls.borrow().seeks, vec![10.0]);
        assert_eq!(app.position, 10.0);

        // Pausing disables Smart Repeat.
        let _ = app.update(Message::Pause);
        assert!(!app.smart_repeat);

        // Re-enabling reuses the cached plan for the same track without reloading.
        let _ = app.update(Message::TogglePlay);
        let _ = app.update(Message::ToggleSmartRepeat);
        assert!(app.smart_repeat && !app.smart_repeat_loading);

        // Switching tracks disables Smart Repeat and clears the previous track's plan.
        let _ = app.update(Message::Next);
        assert!(!app.smart_repeat);
        assert!(app.smart_repeat_plan.is_none());
    }

    #[test]
    fn track_multi_select_supports_toggle_range_actions_and_clears_on_route_change() {
        let (mut app, _) = test_app();
        let rows: Vec<Track> = (0..5).map(|i| song(&format!("s{i}"), "c")).collect();
        let _ = app.update(Message::Go(Route::Library));
        let _ = app.update(Message::LibraryLoaded(app.session_gen, Ok(rows)));

        let _ = app.update(Message::SelectTrack { index: 1, toggle: false, range: false });
        assert_eq!(app.selected_tracks.iter().copied().collect::<Vec<_>>(), vec![1]);

        let _ = app.update(Message::SelectTrack { index: 3, toggle: false, range: true });
        assert_eq!(app.selected_tracks.iter().copied().collect::<Vec<_>>(), vec![1, 2, 3]);

        let _ = app.update(Message::SelectTrack { index: 2, toggle: true, range: false });
        assert_eq!(app.selected_tracks.iter().copied().collect::<Vec<_>>(), vec![1, 3]);

        // SelectionAddToQueue plays when nothing is playing and clears selection.
        let _ = app.update(Message::SelectionAddToQueue);
        assert!(app.selected_tracks.is_empty());
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("s1"));
        assert_eq!(app.upcoming().map(|t| t.video_id.as_deref().unwrap()).collect::<Vec<_>>(), vec!["s3"]);

        // SelectionPlayNext queues selected items right after current track.
        let _ = app.update(Message::SelectTrack { index: 4, toggle: false, range: false });
        let _ = app.update(Message::SelectionPlayNext);
        assert!(app.selected_tracks.is_empty());
        assert_eq!(app.upcoming().map(|t| t.video_id.as_deref().unwrap()).collect::<Vec<_>>(), vec!["s4", "s3"]);

        // Route change clears selection automatically.
        let _ = app.update(Message::SelectTrack { index: 0, toggle: false, range: false });
        assert!(!app.selected_tracks.is_empty());
        let _ = app.update(Message::Go(Route::Discover));
        assert!(app.selected_tracks.is_empty());
    }

    #[test]
    fn mini_player_taste_controls_flows_bridge_and_start_with_song_state() {
        let (mut app, _) = test_app();

        // Mini-player toggles cleanly.
        assert!(!app.mini_player);
        let _ = app.update(Message::ToggleMiniPlayer);
        assert!(app.mini_player);
        let _ = app.update(Message::SetMiniPlayer(false));
        assert!(!app.mini_player);

        // Capability flags check Status.
        let mut st = status(true);
        st.features = vec!["smartRepeat".into(), "songBridge".into()];
        let _ = app.update(Message::StatusLoaded(app.session_gen, Ok(st)));
        assert!(app.has_feature("smartRepeat"));
        assert!(!app.has_feature("nonexistent"));

        // Taste Exclusions & Blocklist optimistic updates + undo toasts + rollback on error.
        let _ = app.update(Message::ToggleTrackTasteExclusion("v1".into()));
        assert!(app.is_track_taste_excluded("v1"));
        assert!(app.toast_action.as_ref().is_some_and(|(l, _)| *l == "Undo"));
        let _ = app.update(Message::TasteExclusionChanged(app.session_gen, "track".into(), "v1".into(), true, Err("server said 500".into())));
        assert!(!app.is_track_taste_excluded("v1"));

        let _ = app.update(Message::BlockArtist { key: "ar1".into(), label: "Daft Punk".into() });
        assert!(app.is_artist_blocked("ar1"));
        assert!(app.toast_action.as_ref().is_some_and(|(l, m)| *l == "Undo" && matches!(m, Message::UnblockArtist(k) if k == "ar1")));
        let _ = app.update(Message::UnblockArtist("ar1".into()));
        assert!(!app.is_artist_blocked("ar1"));

        let _ = app.update(Message::BlockGenre { key: "ambient".into(), label: "Ambient".into() });
        assert!(app.is_genre_blocked("ambient"));
        let _ = app.update(Message::UnblockGenre("ambient".into()));
        assert!(!app.is_genre_blocked("ambient"));

        // Flows state transitions.
        let _ = app.update(Message::OpenFlows);
        assert_eq!(app.flow_route, Some(FlowRoute::List));
        let flow_detail = FlowDetail {
            id: "f1".into(),
            name: "Late Night".into(),
            description: None,
            recipe: FlowRecipe { id: Some("f1".into()), name: "Late Night".into(), ..Default::default() },
            tracks: vec![tapedeck_core::FlowTrack { track: song("v1", "c1"), reason: Some("Matches mood".into()), source: None }],
            refreshed_at: None,
        };
        let _ = app.update(Message::FlowSaved(app.session_gen, Ok(flow_detail)));
        assert_eq!(app.flow_route, Some(FlowRoute::Detail("f1".into())));
        assert!(app.active_flow.ready().is_some_and(|f| f.tracks.len() == 1));
        let _ = app.update(Message::FlowDeleted(app.session_gen, "f1".into(), Ok(())));
        assert_eq!(app.flow_route, Some(FlowRoute::List));

        // Bridge Two Songs state & length clamping.
        let _ = app.update(Message::OpenBridge);
        assert!(app.bridge_open);
        assert_eq!(app.bridge_length, 10);
        let _ = app.update(Message::BridgeSetLength(99));
        assert_eq!(app.bridge_length, 20);
        let _ = app.update(Message::BridgeSetLength(1));
        assert_eq!(app.bridge_length, 5);
        let _ = app.update(Message::BridgeSetFrom(song("a1", "c")));
        let _ = app.update(Message::BridgeSetTo(song("b2", "c")));
        let _ = app.update(Message::BridgeLoaded(
            app.session_gen,
            Ok(BridgeResult {
                tracks: vec![song("a1", "c"), song("m1", "c"), song("b2", "c")],
                from: Some(song("a1", "c")),
                to: Some(song("b2", "c")),
                source: Some("taste".into()),
            }),
        ));
        let _ = app.update(Message::BridgeTryAnother);
        assert_eq!(app.bridge_avoid, vec!["m1".to_owned()]);
        let _ = app.update(Message::BridgeLoaded(
            app.session_gen,
            Ok(BridgeResult {
                tracks: vec![song("a1", "c"), song("m2", "c"), song("b2", "c")],
                from: None,
                to: None,
                source: None,
            }),
        ));
        let _ = app.update(Message::BridgePlay);
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("a1"));
        let _ = app.update(Message::CloseBridge);
        assert!(!app.bridge_open);

        // Start with a song plays immediately and queues radio tracks without duplicating seed.
        let _ = app.update(Message::StartWithSong(song("seed1", "c")));
        assert_eq!(app.queue.current().and_then(|t| t.video_id.as_deref()), Some("seed1"));
        let _ = app.update(Message::StartWithSongRadioLoaded(
            app.play_seq,
            "seed1".into(),
            Ok(vec![song("seed1", "c"), song("r1", "c"), song("r2", "c")]),
        ));
        assert_eq!(app.upcoming().map(|t| t.video_id.as_deref().unwrap()).collect::<Vec<_>>(), vec!["r1", "r2"]);
    }

    include!("drive.rs");
    include!("drive_books.rs");
}
