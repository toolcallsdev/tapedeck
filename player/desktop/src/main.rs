//! tapedeck desktop player: the shared UI with native audio and the session in an owner-only file on a Mac, or the
//! system's credential store elsewhere (Windows Credential Manager, the Secret Service on Linux; what it can't keep
//! goes to that file too).
//!
//! `tapedeck-player --remove-server [--delete-data] [--quiet]` removes the local server without opening a window
//! (what the "Remove Tapedeck Server…" menu item does; Linux has no menu bar). `--quiet` only prints the result, for
//! the Windows uninstaller.
//!
//! Dev capture (for checking screens against `design/final/*.png`), all optional:
//!   TAPEDECK_URL=http://host:4540   server address (default http://localhost:4540)
//!   TAPEDECK_TOKEN=…                use this token in memory; nothing is saved
//!   TAPEDECK_ROUTE=discover|search:<q>|library|likes|history|activity|privacy|system|import|queue|now|profile|cmdk[:<q>]|album:<id>|artist:<id>|playlist:<id>|myplaylist:<id>|book:<id>|podcast:<id>|login
//!   TAPEDECK_IMPORT=<path>          on the Bring your library page, import this export zip, folder or file
//!   TAPEDECK_PLAY=<video_id>        start playing this song first
//!   TAPEDECK_IMPORT_LINK=<link>     import this playlist link as the pane's "Import as playlist" does (opens its page)
//!   TAPEDECK_PLAY_SHELF=<id>:<n>    when the feed lands, play item n of feed shelf <id> (queues the rest)
//!   TAPEDECK_SEEK=<seconds>         once audio plays, seek here
//!   TAPEDECK_QUEUE_SHELF=<id>:<n>   once audio plays, add the first n songs of feed shelf <id> to the queue
//!   TAPEDECK_BOOK=<s>:<step>,…      do these at these times after start, and print where the book is before each:
//!                                   play=<id>[@<second>], seek=<second>, forward, back, toggle, speed=<rate>,
//!                                   chapter-end (the sleep timer), queue=<video_id>, song=<video_id>, jump=<n> (in the
//!                                   queue), connect (the form in Settings), say (only print)
//!   TAPEDECK_VOLUME=<0..1>          playback volume (default 0.1 whenever the harness starts playback)
//!   TAPEDECK_FOCUS=<shelf>,<item>   put the Discover focus outline on this cover
//!   TAPEDECK_DRAG=<n>,<dy>          after the queue is staged, lift the n-th Next up row and hold it dy px away
//!   TAPEDECK_SHOT=<file.png>        capture the window (1x, plus <file>@2x.png at Retina scale), then quit
//!   TAPEDECK_SHOT_AFTER=<seconds>   wait this long before the capture (default 4)
//!   TAPEDECK_SCROLL=<px>@<seconds>  scroll the page this far down after <seconds> (to capture what is below)
//!   TAPEDECK_SCROLL_BENCH=1         auto-scroll the page for 5 s and print frame times, then quit (Discover, or a
//!                                   list page with TAPEDECK_ROUTE, e.g. library: up to 500 rows)
//!   TAPEDECK_BENCH_AFTER=<seconds>  wait before the bench starts (default 4)
//!   TAPEDECK_TOUR=<n>               show the first-run tour at stop n (1-5)
//!   TAPEDECK_ONBOARD=<n>            show onboarding step n (1 welcome, 2 account, 3 taste, 4 playlists, 5 phone,
//!                                   6 done) in its 980x660 window; 1 and 2 are previews that create nothing
//!   TAPEDECK_ONBOARD_USER=<name>    the username the account preview shows typed in
//!   TAPEDECK_ONBOARD_LINK=<link>    on the onboarding playlists step, paste this link and import it
//!   TAPEDECK_RIGHT=queue|now|friends  open the right panel
//!   TAPEDECK_STORY=<n>             open the Wrapped story at card n (0-4), with TAPEDECK_ROUTE=profile
//!   TAPEDECK_JAM=1                 start a jam from the queue; TAPEDECK_SHARE=<id>:<name> opens a playlist's Share card
//!   TAPEDECK_PERF=1                 print the time from process start to the first frame, the time from opening the
//!                                   command pane to its first presented frame, by stage, and how long each track
//!                                   change holds the UI thread
//!   TAPEDECK_PANE_AFTER=<seconds>   open the command pane this long after start (what ⌘K does)
//!   TAPEDECK_NEXT_AT=<s>,<s>,…      skip to the next track at these times after start (what ⌘→ does)
//!   TAPEDECK_ANYWHERE=guide|check[:serve|:funnel]  open Listen Anywhere on the guide or the connection check,
//!                                   then press Turn On (serve) or the public switch (funnel)
//!   TAPEDECK_TAILSCALE=<path|none>  the tailscale CLI to use (a stand-in script), or none for "not installed"
//!                                   (`player/desktop/dev/fake-tailscale` with FAKE_TS=<state> stands in for it)
//!   TAPEDECK_ANYWHERE_REACHABLE=1   treat the secure address as answering (the stand-in's address can't)
//!   TAPEDECK_SIZE=<w>x<h>           window size (default 1440x900)
//!   TAPEDECK_SPEAKER=<name>@<secs>  pick this speaker after <secs> (`-` for the system default); never saved
//!   TAPEDECK_SPEAKER_MENU=1         open the speaker menu (beside the volume) once the app is up
//!   TAPEDECK_QUIET=1                run quietly even without the variables above
//!   TAPEDECK_MEDIA_KEYS=1           join the system's media panel and take its keys in a debug build too (only release
//!                                   builds do, so a run from a checkout never stands in for the installed app)
//!   TAPEDECK_KEEP_ON=1              with TAPEDECK_TOKEN: treat the server at TAPEDECK_URL (a localhost port) as this Mac's
//!                                   own, with "Keep my music on" switched on in memory: polls it, holds the power
//!                                   assertion while it answers, shows the menu status row. Nothing is saved.
//!   TAPEDECK_SETUP=keep-on          show setup's "Keep my music on" card
//!   TAPEDECK_PANEL=power            open the "Keep My Music On…" panel
//!   TAPEDECK_POWER=desktop|laptop|battery   use this power source instead of `pmset -g ps` (the panel's steps)
//!   TAPEDECK_UPDATE_URL=<url>       macOS: read the update manifest here (allows loopback, checks on every launch)
//!   TAPEDECK_UPDATE_APP=<path.app>  macOS: update this bundle instead of the running one (update.rs)
//!   TAPEDECK_UPDATE_AUTO=1          macOS: press Install as soon as an update shows, quit after the outcome
//!   TAPEDECK_PLACE=dmg|translocated show the Move to Applications prompt for a made-up place (placement.rs)
//!
//! Any of TAPEDECK_SHOT, TAPEDECK_SCROLL_BENCH, TAPEDECK_PERF, TAPEDECK_PANE_AFTER, TAPEDECK_SPEAKER(_MENU) or
//! TAPEDECK_QUIET runs the app quietly: it re-runs itself from a background-only bundle
//! (`<temp>/tapedeck-quiet.app`, a symlink to this binary) so it never becomes the active
//! app, then turns into an accessory app (no Dock icon or menu bar) with its window kept
//! below other windows; if anything activated it anyway, focus goes back to the app that had it.
// Windows release builds are a windowed app: no console window opens next to the player.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
use iced::{Element, Size, Subscription, Task, window};
use std::time::Duration;
use tapedeck_audio_native::NativePlayer;
use tapedeck_core::{AudioBackend, Repeat};
use tapedeck_ui::onboard::{self, Step as OnboardStep};
use tapedeck_ui::app::{Menu, NowPlace, RightPanel};
use tapedeck_ui::{App, Bench, Message, Route, Session, SessionStore, theme};

/// Server address + token. On a Mac: an owner-only file (`session.rs`), so an ad-hoc-signed new build never meets a
/// Keychain password prompt and a re-downloaded app signs straight back in; the Keychain item older builds wrote is
/// read once to carry the login over and never changed. Elsewhere: one credential-store item (service "tapedeck",
/// account "session") in Windows Credential Manager or the Secret Service. A Linux desktop need not have a keyring
/// service, and its unlock prompt can be dismissed: what it can't keep goes to the same owner-only file.
struct Keychain;

impl Keychain {
    fn entry() -> Option<keyring::Entry> {
        keyring::Entry::new("tapedeck", "session").ok()
    }
    fn stored() -> Option<Session> {
        session::parse(&Self::entry()?.get_password().ok()?)
    }
}

/// A setting kept as a file with "1" or "0" in it.
fn switched_on(name: &str) -> bool {
    support_file(name).and_then(|f| std::fs::read_to_string(f).ok()).is_some_and(|s| matches!(s.trim(), "1" | "true"))
}

fn save_switch(name: &str, on: bool) {
    if quiet_mode() {
        return;
    }
    if let Some(f) = support_file(name) {
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(f, if on { "1" } else { "0" });
    }
}

impl SessionStore for Keychain {
    fn load(&self) -> Option<Session> {
        let file = support_file("session")?;
        if cfg!(target_os = "macos") {
            return session::load(&file, Self::stored);
        }
        // There only when the credential store refused the last change, so it is the newer one.
        std::fs::read_to_string(file).map_or_else(|_| Self::stored(), |raw| session::parse(&raw))
    }
    fn save(&self, s: &Session) {
        let Some(file) = support_file("session") else { return };
        let stored = !cfg!(target_os = "macos") && Self::entry().is_some_and(|e| e.set_password(&session::to_json(s)).is_ok());
        let _ = if stored { std::fs::remove_file(file) } else { session::save(&file, s) };
    }
    fn clear(&self) {
        let Some(file) = support_file("session") else { return };
        let gone = !cfg!(target_os = "macos")
            && Self::entry().is_some_and(|e| matches!(e.delete_credential(), Ok(()) | Err(keyring::Error::NoEntry)));
        let _ = if gone { std::fs::remove_file(file) } else { session::clear(&file) };
    }
    fn volume(&self) -> Option<f32> {
        std::fs::read_to_string(volume_file()?).ok()?.trim().parse().ok()
    }
    fn save_volume(&self, v: f32) {
        // Dev-harness runs set their own quiet volume; it never becomes the saved one.
        if quiet_mode() {
            return;
        }
        if let Some(f) = volume_file() {
            if let Some(dir) = f.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(f, format!("{v}"));
        }
    }
    fn repeat(&self) -> Repeat {
        support_file("repeat").and_then(|f| std::fs::read_to_string(f).ok()).map_or(Repeat::Off, |s| Repeat::parse(&s))
    }
    fn save_repeat(&self, r: Repeat) {
        // Dev-harness runs never change the owner's saved repeat mode.
        if quiet_mode() {
            return;
        }
        if let Some(f) = support_file("repeat") {
            if let Some(dir) = f.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(f, r.as_str());
        }
    }
    fn output_device(&self) -> Option<String> {
        let name = std::fs::read_to_string(support_file("output")?).ok()?;
        Some(name.trim().to_owned()).filter(|n| !n.is_empty())
    }
    fn save_output_device(&self, name: Option<&str>) {
        // Dev-harness runs never change the owner's saved speaker.
        if quiet_mode() {
            return;
        }
        if let Some(f) = support_file("output") {
            if let Some(dir) = f.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(f, name.unwrap_or(""));
        }
    }
    fn shortcuts_shown(&self) -> bool {
        shortcuts_file().is_some_and(|f| f.exists())
    }
    fn include_videos(&self) -> bool {
        switched_on("include_videos")
    }
    fn save_include_videos(&self, on: bool) {
        save_switch("include_videos", on);
    }
    fn spatial(&self) -> bool {
        switched_on("spatial_audio")
    }
    fn save_spatial(&self, on: bool) {
        save_switch("spatial_audio", on);
    }
    fn low_memory(&self) -> bool {
        switched_on("low_memory")
    }
    fn save_low_memory(&self, on: bool) {
        save_switch("low_memory", on);
    }
    fn mini_player(&self) -> bool {
        switched_on("mini_player")
    }
    fn save_mini_player(&self, on: bool) {
        save_switch("mini_player", on);
    }
    fn book_speed(&self) -> Option<f32> {
        std::fs::read_to_string(support_file("book_speed")?).ok()?.trim().parse().ok()
    }
    fn save_book_speed(&self, r: f32) {
        // Dev-harness runs never change the owner's saved speed.
        if quiet_mode() {
            return;
        }
        if let Some(f) = support_file("book_speed") {
            if let Some(dir) = f.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(f, format!("{r}"));
        }
    }
    fn autoplay(&self) -> bool {
        support_file("autoplay").and_then(|f| std::fs::read_to_string(f).ok()).is_none_or(|s| s.trim() != "0")
    }
    fn save_autoplay(&self, on: bool) {
        save_switch("autoplay", on);
    }
    fn save_shortcuts_shown(&self) {
        if quiet_mode() {
            return;
        }
        if let Some(f) = shortcuts_file() {
            if let Some(dir) = f.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(f, "1");
        }
    }
}

/// `~/Library/Application Support/tapedeck/shortcuts-shown`: there once the keyboard tip was shown.
fn shortcuts_file() -> Option<std::path::PathBuf> {
    volume_file().map(|f| f.with_file_name("shortcuts-shown"))
}

/// The last volume, one number: `~/Library/Application Support/tapedeck/volume` on macOS, `volume` in the app's
/// support folder elsewhere (`local::paths`).
fn volume_file() -> Option<std::path::PathBuf> {
    support_file("volume")
}

/// A small setting, one value per file: `~/Library/Application Support/tapedeck/<name>` on a Mac, the app's
/// support folder elsewhere (`output`: the picked speaker's name, empty for the system default).
fn support_file(name: &str) -> Option<std::path::PathBuf> {
    if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME")?;
        return Some(std::path::Path::new(&home).join("Library/Application Support/tapedeck").join(name));
    }
    Some(local::paths(&local::home()).support.join(name))
}

/// `--remove-server [--delete-data] [--quiet]`: the menu's "Remove Tapedeck Server…" without a window. Also removes a
/// service left behind without its mode file (an earlier removal that the running app undid). The result is printed,
/// and on Windows shown in a dialog too (a release build there has no console), unless `quiet` (the uninstaller,
/// which may run silently).
fn remove_server(delete_data: bool, quiet: bool) -> ! {
    let p = local::paths(&local::home());
    let say = |ok: bool, text: &str| {
        if ok { println!("{text}") } else { eprintln!("{text}") }
        if cfg!(windows) && !quiet {
            if ok { menu::info(text) } else { menu::warn(text) }
        }
    };
    if local::read_mode(&p) != Some(local::Mode::Local) && !p.service.exists() {
        say(true, menu::NOTHING_HERE);
        std::process::exit(0);
    }
    if local::read_mode(&p) == Some(local::Mode::Local) {
        // The sign-in kept for this server would make the next start look for it.
        Keychain.clear();
    }
    match local::uninstall(&p, delete_data) {
        Ok(()) => {
            say(true, menu::REMOVED);
            std::process::exit(0)
        }
        Err(e) => {
            say(false, &format!("Tapedeck couldn't remove its server: {e}"));
            std::process::exit(1)
        }
    }
}

/// Dev only: a session from the environment that never touches the Keychain.
struct EnvSession(Session);

impl SessionStore for EnvSession {
    fn load(&self) -> Option<Session> {
        Some(self.0.clone())
    }
    fn save(&self, _: &Session) {}
    fn clear(&self) {}
}

/// Used only when no audio device opens, so the app still runs and says why.
struct NoAudio(String);

impl AudioBackend for NoAudio {
    fn load(&mut self, _: &str) {}
    fn play(&mut self) {}
    fn pause(&mut self) {}
    fn seek(&mut self, _: f64) {}
    fn set_volume(&mut self, _: f32) {}
    fn position(&self) -> f64 {
        0.0
    }
    fn duration(&self) -> Option<f64> {
        None
    }
    fn is_playing(&self) -> bool {
        false
    }
    fn is_finished(&self) -> bool {
        false
    }
    fn error(&self) -> Option<String> {
        Some(self.0.clone())
    }
}

mod anywhere;
mod awake;
mod backrooms;
mod deeplink;
/// The modal card the update window and the Move to Applications prompt share.
mod dialog;
/// Window occlusion, Reduce Motion, and macOS Metal drawable capping.
mod glass;
mod local;
mod menu;
mod nowplaying;
mod parting;
/// Where this copy runs from: Move to Applications from a disk image or App Translocation (macOS).
mod placement;
/// The place in a book, told when the app quits.
mod place;
mod session;
mod setup;
/// Self-updater across macOS (DMG + .app), Windows (zip), and Linux (tar.gz).
mod update;

struct Desktop {
    backrooms: backrooms::Bridge,
    app: App,
    setup: setup::Setup,
    updater: update::Updater,
    mover: placement::Mover,
    shot: Option<String>,
    play_shelf: Option<(String, usize)>,
    queue_shelf: Option<(String, usize)>,
    seek: Option<f64>,
    drag: Option<(usize, f32)>,
    /// The Bring your library Open panel is up.
    picking: bool,
    /// Kept while the app runs: on Linux what was copied lives in it.
    clipboard: Option<arboard::Clipboard>,
    /// Quiet mode: the app that was frontmost when this one started.
    was_front: Option<i32>,
    /// The system's media panel, media keys and headphone buttons.
    np: nowplaying::NowPlaying,
    /// `TAPEDECK_PERF`: still waiting for the first frame.
    awaiting_first_frame: bool,
    /// The window is in the onboarding's shape (980 x 660, titlebar hidden) now.
    onboard_window: bool,
    /// The player's window size, for when the onboarding closes.
    player_size: Size,
}

// The player's messages pass through here on every tick; boxing them would allocate for each one.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
enum Msg {
    Link(Option<tapedeck_core::backrooms::DeepLink>),
    Backrooms(backrooms::Event),
    App(Message),
    /// The window goes full screen (`true`), where it has no traffic lights, or comes back.
    FullScreen(bool),
    /// Window occlusion or OS Reduce Motion preference changed.
    Glass(glass::Event),
    /// Window gained or lost focus (used to refresh visibility & Reduce Motion).
    WindowFocus(window::Id, bool),
    /// Window resized (used to re-check minimize/visibility state on Windows & Linux).
    WindowResized(window::Id),
    /// Answer to `window::is_minimized` on focus loss / resize.
    Minimized(Option<bool>),
    /// Quiet mode: step back behind the app the owner was using.
    StepBack,
    Setup(setup::Msg),
    Update(update::Msg),
    Place(placement::Msg),
    Capture,
    Captured(window::Screenshot),
    StartBench,
    /// A headphone button, media key or the system's media panel.
    Remote(nowplaying::Remote),
    /// Cover bytes for the Now Playing artwork of this song.
    Art(String, Option<Vec<u8>>),
    FirstFrame,
    /// `TAPEDECK_BOOK`: this one's turn.
    BookStep(Message),
    /// `TAPEDECK_SCROLL`: this far down.
    Scroll(f32),
    /// The Bring your library picker closed: the chosen export, or nothing.
    Picked(Option<std::path::PathBuf>),
    /// The profile picture picker closed.
    PickedPicture(Option<std::path::PathBuf>),
}

/// When `main` started, for the first-frame timing.
static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn after(secs: f64, m: Msg) -> Task<Msg> {
    Task::perform(
        async move {
            let (tx, rx) = iced::futures::channel::oneshot::channel::<()>();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs_f64(secs));
                let _ = tx.send(());
            });
            let _ = rx.await;
        },
        move |_| m.clone(),
    )
}

fn route_from_env(v: &str) -> Option<Route> {
    let (kind, arg) = v.split_once(':').map_or((v, ""), |(k, a)| (k, a));
    Some(match kind {
        "discover" => Route::Discover,
        "search" => Route::Search,
        "library" => Route::Library,
        "likes" => Route::Likes,
        "history" => Route::History,
        "activity" => Route::Activity,
        "privacy" => Route::Privacy,
        "system" => Route::System,
        "settings" => Route::Settings,
        "admin" => Route::Admin,
        "import" => Route::Import,
        "queue" => Route::Queue,
        "now" => Route::NowPlaying,
        "login" => Route::Login,
        "profile" => Route::Profile,
        "album" => Route::Album(arg.into()),
        "artist" => Route::Artist(arg.into()),
        "playlist" => Route::Playlist(arg.into()),
        "myplaylist" => Route::MyPlaylist(arg.into()),
        "book" => Route::Book(arg.into()),
        "podcast" => Route::Podcast(arg.into()),
        _ => return None,
    })
}

fn menu_from_env(v: &str) -> Option<Menu> {
    let (kind, arg) = v.split_once(':').map_or((v, ""), |(k, a)| (k, a));
    Some(match kind {
        "row" => Menu::Row(arg.parse().ok()?),
        "add" => Menu::AddTo(arg.parse().ok()?),
        "now" => Menu::NowAddTo(NowPlace::Column),
        "capsule" => Menu::NowAddTo(NowPlace::Capsule),
        "page" => Menu::NowAddTo(NowPlace::Page),
        "create" => Menu::Create,
        "more" => Menu::Page,
        "months" => Menu::ProfileMonths,
        "years" => Menu::ProfileYears,
        "shelf" => {
            let (s, i) = arg.split_once(',')?;
            Menu::Shelf(s.trim().parse().ok()?, i.trim().parse().ok()?)
        }
        _ => return None,
    })
}

/// `TAPEDECK_SCROLL`: the page is the one scrollable that is not a side panel.
struct ScrollPage(f32);

impl iced::advanced::widget::Operation for ScrollPage {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation)) {
        operate(self);
    }
    fn scrollable(
        &mut self,
        _: Option<&iced::advanced::widget::Id>,
        bounds: iced::Rectangle,
        _: iced::Rectangle,
        _: iced::Vector,
        state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if bounds.width > window_size().0 / 2.0 {
            state.scroll_to(iced::widget::scrollable::AbsoluteOffset { x: None, y: Some(self.0) });
        }
    }
}

/// One step of `TAPEDECK_BOOK`, as the button or list row that does it sends it.
fn book_step(v: &str) -> Option<(f64, Message)> {
    use tapedeck_ui::books::Msg as Bk;
    let (secs, step) = v.trim().split_once(':')?;
    let (what, arg) = step.split_once('=').unwrap_or((step, ""));
    let book = |m| Message::Books(Box::new(m));
    let song = || tapedeck_core::Track { video_id: Some(arg.to_owned()), title: arg.to_owned(), ..Default::default() };
    let m = match what {
        "play" => {
            let (id, from) = arg.split_once('@').map_or((arg, None), |(id, s)| (id, s.parse().ok()));
            book(Bk::Play(id.to_owned(), from))
        }
        "seek" => Message::Seek(arg.parse().ok()?),
        "forward" => Message::Next,
        "back" => Message::Prev,
        "toggle" => Message::TogglePlay,
        "speed" => book(Bk::Speed(arg.parse().ok()?)),
        "chapter-end" => Message::SleepTimer(Some(tapedeck_ui::sleep::Sleep::EndOfSong)),
        "queue" => Message::Enqueue(song(), false),
        "song" => Message::PlayList(vec![song()], 0),
        "jump" => Message::QueueJump(arg.parse().ok()?),
        "connect" => book(Bk::Ask(true)),
        "say" => Message::Ignore,
        _ => return None,
    };
    Some((secs.parse().ok()?, m))
}

/// `http://localhost:4570` -> 4570.
fn port_of(base: &str) -> Option<u16> {
    base.trim_end_matches('/').rsplit(':').next()?.parse().ok()
}

fn power_from_env(v: &str) -> Option<awake::Power> {
    Some(match v {
        "desktop" => awake::Power { laptop: false, on_battery: false },
        "laptop" => awake::Power { laptop: true, on_battery: false },
        "battery" => awake::Power { laptop: true, on_battery: true },
        _ => return None,
    })
}

fn boot() -> (Desktop, Task<Msg>) {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let base = env("TAPEDECK_URL").unwrap_or_else(|| "http://localhost:4540".into());
    perf_mark("window open, boot starts");
    let audio: Box<dyn AudioBackend> = match NativePlayer::new() {
        Ok(p) => Box::new(p),
        Err(e) => Box::new(NoAudio(format!("no audio output: {e}"))),
    };
    perf_mark("audio output open");
    let store: Box<dyn SessionStore> = match env("TAPEDECK_TOKEN") {
        Some(token) => Box::new(EnvSession(Session { base: base.clone(), token })),
        None => Box::new(local::DesktopStore::new(Box::new(Keychain))),
    };
    let picker = audio.error().is_none();
    let (mut app, first) = App::new(&base, store, audio);
    perf_mark("session loaded");
    app.speaker_picker = picker;
    let mut tasks = vec![first.map(Msg::App)];
    app.traffic_lights = cfg!(target_os = "macos");
    app.perf = env("TAPEDECK_PERF").is_some();
    tasks.push(app.update(Message::ReduceMotionChanged(glass::reduce_motion())).map(Msg::App));
    if !quiet_mode() {
        tasks.push(app.update(Message::VisibilityChanged(glass::window_visible())).map(Msg::App));
    }
    let route = env("TAPEDECK_ROUTE");
    match route.as_deref().map(|r| r.split_once(':').map_or((r, ""), |(k, a)| (k, a))) {
        Some(("cmdk", q)) => {
            tasks.push(app.update(Message::CommandPalette(true)).map(Msg::App));
            if !q.is_empty() {
                tasks.push(app.update(Message::SearchInput(q.to_owned())).map(Msg::App));
            }
        }
        // The Search page for a query (search-results.png).
        Some(("search", q)) if !q.is_empty() => {
            tasks.push(app.update(Message::SearchInput(q.to_owned())).map(Msg::App));
            tasks.push(app.update(Message::Go(Route::Search)).map(Msg::App));
        }
        _ => {
            if let Some(r) = route.as_deref().and_then(route_from_env) {
                tasks.push(app.update(Message::Go(r)).map(Msg::App));
            }
        }
    }
    let shelf_arg = |k: &str| {
        env(k).and_then(|v| {
            let (id, n) = v.rsplit_once(':')?;
            Some((id.to_owned(), n.parse::<usize>().ok()?))
        })
    };
    let play_shelf = shelf_arg("TAPEDECK_PLAY_SHELF");
    let queue_shelf = shelf_arg("TAPEDECK_QUEUE_SHELF");
    let plays = play_shelf.is_some() || env("TAPEDECK_PLAY").is_some() || env("TAPEDECK_BOOK").is_some();
    // It may be the middle of the night: the harness never plays loud.
    if let Some(v) = env("TAPEDECK_VOLUME").and_then(|v| v.parse::<f32>().ok()).or(plays.then_some(0.1)) {
        tasks.push(app.update(Message::Volume(v.min(0.15))).map(Msg::App));
    }
    if let Some((si, ii)) = env("TAPEDECK_FOCUS").and_then(|v| {
        let (a, b) = v.split_once(',')?;
        Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
    }) {
        tasks.push(app.update(Message::Focus(Some((si, ii)))).map(Msg::App));
    }
    if let Some(link) = env("TAPEDECK_IMPORT_LINK") {
        tasks.push(app.update(Message::ImportLink(link, None)).map(Msg::App));
    }
    if let Some(which) = env("TAPEDECK_RIGHT") {
        let which = match which.as_str() {
            "queue" => RightPanel::Queue,
            "friends" => RightPanel::Friends,
            _ => RightPanel::NowPlaying,
        };
        tasks.push(Task::done(Msg::App(Message::ShowRight(which))));
    }
    // Staged a little after the start, once the page's data is there.
    if let Some(n) = env("TAPEDECK_STORY").and_then(|s| s.parse::<usize>().ok()) {
        tasks.push(after(4.0, Msg::App(Message::Story(Some(n)))));
    }
    if env("TAPEDECK_JAM").is_some() {
        tasks.push(after(4.0, Msg::App(Message::Social(Box::new(tapedeck_ui::social::Msg::Start)))));
    }
    if let Some((id, name)) = env("TAPEDECK_SHARE").and_then(|v| v.split_once(':').map(|(a, b)| (a.to_owned(), b.to_owned()))) {
        tasks.push(after(4.0, Msg::App(Message::Social(Box::new(tapedeck_ui::social::Msg::OpenShare(id, name))))));
    }
    if let Some(n) = env("TAPEDECK_TOUR").and_then(|s| s.parse::<usize>().ok()) {
        tasks.push(app.update(Message::TourStart).map(Msg::App));
        for _ in 1..n {
            tasks.push(app.update(Message::TourNext).map(Msg::App));
        }
    }
    if let Some(secs) = env("TAPEDECK_PANE_AFTER").and_then(|s| s.parse::<f64>().ok()) {
        tasks.push(after(secs, Msg::App(Message::CommandPalette(true))));
    }
    for secs in env("TAPEDECK_NEXT_AT").iter().flat_map(|v| v.split(',')).filter_map(|v| v.trim().parse::<f64>().ok()) {
        tasks.push(after(secs, Msg::App(Message::Next)));
    }
    for (secs, m) in env("TAPEDECK_BOOK").iter().flat_map(|v| v.split(',')).filter_map(book_step) {
        tasks.push(after(secs, Msg::BookStep(m)));
    }
    if let Some((name, secs)) = env("TAPEDECK_SPEAKER").and_then(|v| {
        let (n, s) = v.rsplit_once('@')?;
        Some(((n != "-").then(|| n.to_owned()), s.parse::<f64>().ok()?))
    }) {
        tasks.push(after(secs, Msg::App(Message::PickSpeaker(name))));
    }
    if env("TAPEDECK_SPEAKER_MENU").is_some() {
        tasks.push(after(1.0, Msg::App(Message::SpeakerMenu(true))));
    }
    // Screenshots of a menu: `row:3` (a row's ⋯), `add:3` (a row's +), `now`, `capsule`, `page`, `shelf:0,2`, `delete`,
    // `months`, `years` (Profile's period menus).
    let menu_after: f64 = env("TAPEDECK_MENU_AFTER").and_then(|s| s.parse().ok()).unwrap_or(3.0);
    if let Some(m) = env("TAPEDECK_MENU").as_deref().and_then(menu_from_env) {
        tasks.push(after(menu_after, Msg::App(Message::OpenMenu(Some(m)))));
    }
    // Profile's period for a capture: `week`, `2026-11`, `2025`.
    if let Some(p) = env("TAPEDECK_PERIOD") {
        tasks.push(after((menu_after - 1.0).max(0.5), Msg::App(Message::ProfilePeriod(p))));
    }
    // `TAPEDECK_MENU=delete` on a playlist page: Delete's question ("Delete playlist?"), never the delete itself.
    if env("TAPEDECK_MENU").as_deref() == Some("delete") {
        tasks.push(after(menu_after, Msg::App(Message::DeletePlaylist)));
    }
    if let Some((px, secs)) = env("TAPEDECK_SCROLL").and_then(|v| v.split_once('@').and_then(|(px, s)| Some((px.parse().ok()?, s.parse().ok()?)))) {
        tasks.push(after(secs, Msg::Scroll(px)));
    }
    if env("TAPEDECK_SCROLL_BENCH").is_some() {
        let secs: f64 = env("TAPEDECK_BENCH_AFTER").and_then(|s| s.parse().ok()).unwrap_or(4.0);
        tasks.push(after(secs, Msg::StartBench));
    }
    if let Some(p) = env("TAPEDECK_IMPORT") {
        tasks.push(app.update(Message::ImportPath(p.into())).map(Msg::App));
    }
    if let Some(id) = env("TAPEDECK_PLAY") {
        let c = app.client().clone();
        tasks.push(Task::perform(async move { c.track(&id).await.ok() }, |t| match t {
            Some(t) => Msg::App(Message::PlayList(vec![t], 0)),
            None => Msg::App(Message::Ignore),
        }));
    }
    if quiet_mode() {
        // Become an accessory app (the window can show, no Dock icon) once launching has
        // finished; repeat in case anything activated the app meanwhile (harmless if not).
        for secs in [0.05, 0.4, 1.0] {
            tasks.push(after(secs, Msg::StepBack));
        }
    }
    let shot = env("TAPEDECK_SHOT");
    if shot.is_some() {
        let secs: f64 = env("TAPEDECK_SHOT_AFTER").and_then(|s| s.parse().ok()).unwrap_or(4.0);
        tasks.push(after(secs, Msg::Capture));
    }
    let seek = env("TAPEDECK_SEEK").and_then(|s| s.parse().ok());
    let drag = env("TAPEDECK_DRAG").and_then(|v| {
        let (n, dy) = v.split_once(',')?;
        Some((n.trim().parse().ok()?, dy.trim().parse().ok()?))
    });
    let was_front = if quiet_mode() { WAS_FRONT.get().copied().flatten() } else { None };
    let dev = env("TAPEDECK_TOKEN").is_some();
    let (mut setup, setup_task) = setup::Setup::boot(dev, app.client().token().is_some());
    perf_mark("setup checked");
    app.keep_on = setup.keep_on_choice();
    app.can_set_up_here = setup.can_set_up_here();
    #[cfg(target_os = "windows")]
    {
        app.desktop_menu = Some(tapedeck_ui::DesktopMenu {
            local: setup.is_local(),
            lan: setup.lan_address().map(str::to_owned),
            open: false,
        });
    }
    tasks.push(setup_task.map(Msg::Setup));
    let dev_server = env("TAPEDECK_KEEP_ON").filter(|v| v != "0").and_then(|_| Some((port_of(&base)?, env("TAPEDECK_TOKEN")?)));
    let power = env("TAPEDECK_POWER").and_then(|v| power_from_env(&v));
    let consent = env("TAPEDECK_SETUP").as_deref() == Some("keep-on");
    let panel = env("TAPEDECK_PANEL").as_deref() == Some("power");
    tasks.push(setup.harness(dev_server, consent, panel, power).map(Msg::Setup));
    if let Some(v) = env("TAPEDECK_ANYWHERE") {
        let (screen, press) = v.split_once(':').map_or((v.as_str(), ""), |(a, b)| (a, b));
        let mut open = |view| tasks.push(Task::done(Msg::Setup(setup::Msg::AnywhereOpen(view))));
        match screen {
            "guide" => open(setup::View::Guide),
            "check" => open(setup::View::Check),
            _ => {}
        }
        // Press a button once the first look at Tailscale is in (`guide:serve`, `check:funnel`).
        match press {
            "serve" => tasks.push(after(1.5, Msg::Setup(setup::Msg::AnywhereFix(anywhere::Fix::Serve)))),
            "funnel" => tasks.push(after(1.5, Msg::Setup(setup::Msg::AnywhereFunnel(true)))),
            _ => {}
        }
    }
    // Onboarding previews: 1-2 are the setup's own screens, 3-6 run on the signed-in player.
    if let Some(step) = onboard_from_env() {
        if dev {
            // The phone step's address: this Mac's Wi-Fi IP with the dev server's port (read-only).
            app.set_lan_address(local::lan_address(port_of(&base).unwrap_or(local::DEFAULT_PORT)));
        }
        match step {
            OnboardStep::Welcome | OnboardStep::Account => setup.preview(step, env("TAPEDECK_ONBOARD_USER")),
            _ => {
                tasks.push(app.update(Message::Onboard(onboard::Msg::Start(step, false))).map(Msg::App));
                if let Some(link) = env("TAPEDECK_ONBOARD_LINK").filter(|_| step == OnboardStep::Playlists) {
                    tasks.push(app.update(Message::Onboard(onboard::Msg::Link(link))).map(Msg::App));
                    tasks.push(app.update(Message::Onboard(onboard::Msg::Import)).map(Msg::App));
                }
            }
        }
    }
    let (updater, update_task) = update::Updater::boot(quiet_mode());
    perf_mark("updater checked");
    tasks.push(update_task.map(Msg::Update));
    let (mover, place_task) = placement::Mover::boot();
    tasks.push(place_task.map(Msg::Place));
    let np = nowplaying::NowPlaying::new(!dev && !quiet_mode() && (!cfg!(debug_assertions) || env("TAPEDECK_MEDIA_KEYS").is_some()));
    let awaiting_first_frame = app.perf;
    let onboard_window = starts_onboarding();
    if !onboard_window {
        tasks.push(window::latest().and_then(|id| window::run(id, |w| chrome::hidden_titlebar(w, true)).discard()));
    }
    tasks.push(window::latest().and_then(|id| window::run(id, screen::keep_inside).discard()));
    tasks.push(window::latest().and_then(|id| window::run(id, glass::refresh_window).discard()));
    let (w, h) = window_size();
    let player_size = if onboard_window && (w, h) == (theme::ONBOARD_W, theme::ONBOARD_H) { Size::new(1440.0, 900.0) } else { Size::new(w, h) };
    let d = Desktop {
        backrooms: backrooms::Bridge::new(&mut app, !dev && !quiet_mode()),
        app,
        setup,
        updater,
        mover,
        shot,
        play_shelf,
        queue_shelf,
        seek,
        drag,
        picking: false,
        clipboard: None,
        was_front,
        np,
        awaiting_first_frame,
        onboard_window,
        player_size,
    };
    (d, Task::batch(tasks))
}

fn onboard_from_env() -> Option<OnboardStep> {
    std::env::var("TAPEDECK_ONBOARD").ok().and_then(|v| v.trim().parse().ok()).and_then(OnboardStep::number)
}

/// The window opens in the onboarding's shape: a dev preview, or a first run (no mode chosen, no session), which
/// opens on the welcome.
fn starts_onboarding() -> bool {
    if onboard_from_env().is_some() {
        return true;
    }
    if std::env::var_os("TAPEDECK_TOKEN").is_some() {
        return false;
    }
    local::read_mode(&local::paths(&local::home())).is_none() && Keychain.load().is_none()
}

/// Mirror setup's local-server mode and LAN address into the in-app desktop menu (Windows only; no-op elsewhere).
fn sync_desktop_menu(app: &mut App, setup: &setup::Setup) {
    if let Some(dm) = &mut app.desktop_menu {
        dm.local = setup.is_local();
        dm.lan = setup.lan_address().map(str::to_owned);
    }
}

/// Give the window the onboarding's shape while an onboarding screen shows, and the player's back after.
fn sync_window(d: &mut Desktop) -> Task<Msg> {
    let want = d.setup.covers_window() || d.app.onboarding_step().is_some();
    if want == d.onboard_window {
        return Task::none();
    }
    d.onboard_window = want;
    let size = if want { Size::new(theme::ONBOARD_W, theme::ONBOARD_H) } else { d.player_size };
    window::latest().and_then(move |id| {
        let resize = window::resize(id, size).chain(window::run(id, screen::keep_inside).discard());
        Task::batch([window::run(id, move |w| chrome::hidden_titlebar(w, !want)).discard(), resize])
    })
}

fn update(d: &mut Desktop, m: Msg) -> Task<Msg> {
    let ui_only = matches!(
        m,
        Msg::App(
            Message::Frame(_)
                | Message::Hover(_)
                | Message::Unhover(_)
                | Message::CoverLoaded(_, _)
                | Message::CoversBatchLoaded(_, _)
                | Message::DiscoverScrolled(_)
                | Message::ListScrolled(_)
        )
    );
    let rules_changed = matches!(m, Msg::App(Message::RulesReload | Message::RuleRemoved(Ok(()))));
    let card_was_up = card_up(d);
    let mut t = update_inner(d, m);
    if ui_only {
        return t;
    }
    place::remember(&d.app);
    parting::keep(&d.app);
    let handoff = d.backrooms.sync(&mut d.app, !d.setup.busy(), rules_changed);
    if !card_was_up && card_up(d) {
        t = Task::batch([t, dialog::unfocus_underneath()]);
    }
    Task::batch([t, handoff, sync_window(d), now_playing(d)])
}

/// One HTTP client for cover art (one TLS setup, a time limit so a stuck fetch can't pile up).
fn art_client() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap_or_default())
}

fn now(app: &App) -> nowplaying::Now<'_> {
    let book = app.current_track().and_then(|t| t.book.as_ref()).map(|b| nowplaying::Reading { line: app.book_line(b), chapter: app.book_chapter(b), rate: f64::from(app.play_rate()) });
    nowplaying::Now { track: app.current_track(), playing: app.audio_playing(), position: app.position(), duration: app.audio_duration(), book }
}

/// Tell the system what plays now (only when something changed), and fetch the song's cover once.
fn now_playing(d: &mut Desktop) -> Task<Msg> {
    let app = &d.app;
    let now = now(app);
    let track = now.track;
    d.np.sync(&now);
    d.backrooms.publish(&now, app.following.is_some());
    let Some(id) = d.np.want_art(track) else { return Task::none() };
    let Some(url) = track.and_then(|t| t.cover.as_deref()).map(|c| app.client().cover_url(c, 600)) else { return Task::none() };
    Task::perform(
        async move {
            let r = art_client().get(url).send().await.ok()?.error_for_status().ok()?;
            r.bytes().await.ok().map(|b| b.to_vec())
        },
        move |bytes| Msg::Art(id.clone(), bytes),
    )
}

fn update_inner(d: &mut Desktop, m: Msg) -> Task<Msg> {
    match m {
        Msg::Link(link) => {
            if let Some(link) = link { d.backrooms.enqueue(link); }
            window::latest().and_then(|id| window::minimize(id, false).chain(window::gain_focus(id)))
        }
        Msg::Backrooms(event) => d.backrooms.update(&mut d.app, event),
        Msg::App(m @ (Message::ConnectBackrooms | Message::PauseSharing | Message::DisconnectBackrooms | Message::ShareWithServer(_))) => {
            d.backrooms.controls(&mut d.app, m)
        }
        Msg::Setup(setup::Msg::CheckUpdates) => d.updater.update(update::Msg::Check { manual: true }).map(Msg::Update),
        Msg::Remote(r) => {
            let act = nowplaying::act(&r, &now(&d.app));
            Task::batch(act.into_iter().map(|m| d.app.update(m).map(Msg::App)))
        }
        Msg::Scroll(px) => iced::advanced::widget::operate(ScrollPage(px)).discard(),
        Msg::BookStep(m) => {
            let (what, a) = (format!("{m:?}"), &d.app);
            let line = a.current_track().map(|t| t.book.as_ref().map_or_else(|| t.title.clone(), |b| format!("{} [{}]", b.title, a.book_line(b))));
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |t| t.as_secs_f64() % 1000.0);
            println!("{now:.2} {line:?} at {:.2} of {:?}, playing {}, speed {} -> {what}", a.position(), a.audio_duration(), a.audio_playing(), a.play_rate());
            d.app.update(m).map(Msg::App)
        }
        Msg::Art(id, bytes) => {
            if let Some(b) = bytes {
                d.np.set_art(id, &b);
            }
            Task::none()
        }
        Msg::Setup(m) => {
            let t = d.setup.update(m, &mut d.app).map(Msg::Setup);
            sync_desktop_menu(&mut d.app, &d.setup);
            d.app.keep_on = d.setup.keep_on_choice();
            d.app.can_set_up_here = d.setup.can_set_up_here();
            t
        }
        Msg::App(Message::SetUpHere) => update_inner(d, Msg::Setup(setup::Msg::SetUpHere)),
        Msg::App(Message::StoryToBackrooms(p)) => {
            let copied = (|| {
                if d.clipboard.is_none() {
                    d.clipboard = Some(arboard::Clipboard::new()?);
                }
                let bytes = std::borrow::Cow::Borrowed(p.rgba.as_slice());
                d.clipboard.as_mut().expect("just made").set_image(arboard::ImageData { width: p.width as usize, height: p.height as usize, bytes })
            })();
            let said = match copied {
                Ok(()) => match open_browser("https://thebackrooms.app/?story=card") {
                    Ok(()) => "Copied. Press Paste card in the Backrooms.".to_owned(),
                    Err(e) => format!("Copied, but the Backrooms couldn't be opened: {e}"),
                },
                Err(e) => format!("Couldn't copy the card: {e}"),
            };
            d.app.say(said).map(Msg::App)
        }
        Msg::FullScreen(on) => {
            d.app.traffic_lights = !on;
            // An idle app sleeps through the window's last new size: ask for it now.
            window::latest().and_then(window::size).map(|s| Msg::App(Message::Resized(s)))
        }
        Msg::Glass(glass::Event::Visibility(visible)) => {
            if visible || !quiet_mode() {
                d.app.update(Message::VisibilityChanged(visible)).map(Msg::App)
            } else {
                Task::none()
            }
        }
        Msg::Glass(glass::Event::ReduceMotion(on)) => {
            d.app.update(Message::ReduceMotionChanged(on)).map(Msg::App)
        }
        Msg::WindowFocus(id, focused) => {
            glass::on_focus(focused);
            if focused {
                window::run(id, glass::refresh_window).discard()
            } else {
                Task::batch([
                    window::run(id, glass::refresh_window).discard(),
                    window::is_minimized(id).map(Msg::Minimized),
                ])
            }
        }
        Msg::WindowResized(id) => Task::batch([
            window::run(id, glass::refresh_window).discard(),
            window::is_minimized(id).map(Msg::Minimized),
        ]),
        Msg::Minimized(Some(minimized)) => {
            glass::on_minimized(minimized);
            Task::none()
        }
        Msg::Minimized(None) => Task::none(),
        Msg::App(Message::SetKeepOn(on)) => {
            let t = d.setup.update(setup::Msg::SetKeepOn(on), &mut d.app).map(Msg::Setup);
            d.app.keep_on = d.setup.keep_on_choice();
            t
        }
        Msg::App(Message::DesktopAction(action)) => {
            let close = d.app.update(Message::DesktopAction(action)).map(Msg::App);
            let run = d.setup.desktop_action(action).map(Msg::Setup);
            Task::batch([close, run])
        }
        Msg::Update(m) => d.updater.update(m).map(Msg::Update),
        Msg::Place(m) => d.mover.update(m).map(Msg::Place),
        // Native parts of Bring your library: the file-or-folder picker, and the guides' links in the browser.
        // The Open panel runs off update(): playback ticks and redraws go on while it is open, and a second click
        // while it is open does nothing.
        Msg::App(Message::ImportChoose) => {
            if begin_pick(&mut d.picking) { Task::perform(choose_export(), Msg::Picked) } else { Task::none() }
        }
        Msg::App(Message::AvatarChoose) => {
            if begin_pick(&mut d.picking) { Task::perform(choose_picture(), Msg::PickedPicture) } else { Task::none() }
        }
        Msg::PickedPicture(p) => {
            d.picking = false;
            match p {
                Some(p) => d.app.update(Message::AvatarPath(p)).map(Msg::App),
                None => Task::none(),
            }
        }
        Msg::Picked(p) => {
            d.picking = false;
            match p {
                Some(p) => d.app.update(Message::ImportPath(p)).map(Msg::App),
                None => Task::none(),
            }
        }
        // A card (move, question, update) is over the player: its keys stay with the card (see `dialog::card_key`).
        Msg::App(Message::Key(e, _)) if card_up(d) && dialog::card_key(&e) != dialog::CardKey::Pass => {
            match dialog::card_key(&e) {
                dialog::CardKey::Escape if d.mover.showing() => d.mover.escape().map(Msg::Place),
                dialog::CardKey::Escape if d.backrooms.showing() => d.backrooms.update(&mut d.app, backrooms::Event::Answer(false)),
                dialog::CardKey::Escape => d.updater.escape().map(Msg::Update),
                _ => Task::none(),
            }
        }
        Msg::App(Message::OpenLink(url)) => {
            if let Err(e) = open_browser(url) {
                eprintln!("couldn't open {url}: {e}");
            }
            Task::none()
        }
        Msg::App(m) => {
            if let Message::Resized(s) = &m
                && !d.onboard_window
            {
                d.player_size = *s;
            }
            let feed_landed = matches!(m, Message::FeedLoaded(_, _, Ok(_)));
            let ticked = matches!(m, Message::Tick(_));
            let mut t = d.app.update(m).map(Msg::App);
            if feed_landed && let Some((id, n)) = d.play_shelf.take() {
                match d.app.feed().and_then(|f| f.shelves.iter().position(|s| s.id == id)) {
                    Some(si) => t = Task::batch([t, d.app.update(Message::PlayShelf(si, n)).map(Msg::App)]),
                    None => eprintln!("harness: no feed shelf with id {id}"),
                }
            }
            if ticked && d.app.position() > 0.2 && let Some(s) = d.seek.take() {
                t = Task::batch([t, d.app.update(Message::Seek(s)).map(Msg::App)]);
            }
            if ticked && d.app.position() > 0.2 && d.app.feed().is_some() && let Some((id, n)) = d.queue_shelf.take() {
                let songs: Vec<_> = d
                    .app
                    .feed()
                    .and_then(|f| f.shelves.iter().find(|s| s.id == id))
                    .map(|s| s.items.iter().filter(|t| t.video_id.is_some()).take(n).cloned().collect())
                    .unwrap_or_default();
                // "Play next" in reverse keeps shelf order and lands before Autoplay's picks.
                let adds = songs.into_iter().rev().map(|s| d.app.update(Message::Enqueue(s, true)).map(Msg::App));
                t = Task::batch(std::iter::once(t).chain(adds));
                if let Some((n, dy)) = d.drag.take()
                    && let Some(cur) = d.app.current_index()
                {
                    let _ = d.app.update(Message::DragStart(cur + n, 26.0));
                    let _ = d.app.update(Message::DragBy(dy));
                }
            }
            t
        }
        Msg::StepBack => {
            quiet::step_back(d.was_front);
            Task::none()
        }
        Msg::StartBench => {
            d.app.bench = Some(Bench { start: None, frames: Vec::with_capacity(2000), secs: 5.0, px_per_s: 1400.0, done: false });
            Task::none()
        }
        Msg::FirstFrame => {
            if std::mem::take(&mut d.awaiting_first_frame)
                && let Some(t0) = STARTED.get()
            {
                eprintln!("perf: first frame {:.0} ms after start", t0.elapsed().as_secs_f64() * 1e3);
            }
            Task::none()
        }
        Msg::Capture => window::latest().and_then(window::screenshot).map(Msg::Captured),
        Msg::Captured(s) => {
            if let Some(path) = &d.shot {
                save_shot(path, &s);
            }
            iced::exit()
        }
    }
}

/// True when the Open panel may open now (none is up); marks it up.
fn begin_pick(picking: &mut bool) -> bool {
    !std::mem::replace(picking, true)
}

/// Explorer splits its command line at `=` and `,` outside double quotes, and then opens a folder instead of the browser.
/// Rust quotes only an argument with a space in it.
#[cfg(windows)]
fn add_address(c: &mut std::process::Command, url: &str) {
    std::os::windows::process::CommandExt::raw_arg(c, format!("\"{url}\""));
}

#[cfg(not(windows))]
fn add_address(c: &mut std::process::Command, url: &str) {
    c.arg(url);
}

/// Open a static https guide URL in the default browser on macOS, Windows, and Linux.
fn open_browser(url: &str) -> std::io::Result<()> {
    if !url.starts_with("https://") {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "only https URLs may open in a browser"));
    }
    let mut c = match local::Os::CURRENT {
        local::Os::Mac => {
            let mut cmd = std::process::Command::new("/usr/bin/open");
            cmd.arg("--");
            cmd
        }
        local::Os::Windows => std::process::Command::new("explorer"),
        local::Os::Linux => std::process::Command::new("xdg-open"),
    };
    add_address(&mut c, url);
    let mut child = c.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// The picker behind "Choose file or folder…": a zip, a Library.xml, or an unpacked export folder.
async fn choose_export() -> Option<std::path::PathBuf> {
    let downloads = Some(local::home().join("Downloads")).filter(|d| d.is_dir());
    let mut dialog = rfd::AsyncFileDialog::new().set_title("Choose your music export");
    if let Some(d) = &downloads {
        dialog = dialog.set_directory(d);
    }
    #[cfg(target_os = "macos")]
    let picked = dialog.pick_file_or_folder().await;
    #[cfg(not(target_os = "macos"))]
    let picked = dialog.pick_file().await;
    picked.map(|h| h.path().to_path_buf())
}

/// The picker behind "Choose photo" on Profile.
async fn choose_picture() -> Option<std::path::PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title("Choose a profile picture").add_filter("Pictures", &["jpg", "jpeg", "png", "webp"]);
    if let Some(d) = Some(local::home().join("Pictures")).filter(|d| d.is_dir()) {
        dialog = dialog.set_directory(d);
    }
    dialog.pick_file().await.map(|h| h.path().to_path_buf())
}

/// Save the capture at 1x (the design size) and, on a Retina screen, the full 2x too.
fn save_shot(path: &str, s: &window::Screenshot) {
    let (w, h) = (s.size.width, s.size.height);
    let Some(img) = image::RgbaImage::from_raw(w, h, s.rgba.to_vec()) else {
        eprintln!("capture failed: bad buffer");
        return;
    };
    let scale = s.scale_factor;
    let one_x = if scale > 1.01 {
        let hi = path.strip_suffix(".png").map_or_else(|| format!("{path}@2x.png"), |p| format!("{p}@2x.png"));
        match img.save(&hi) {
            Ok(()) => println!("captured {w}x{h} to {hi}"),
            Err(e) => eprintln!("capture failed: {e}"),
        }
        let (lw, lh) = ((w as f32 / scale).round() as u32, (h as f32 / scale).round() as u32);
        image::imageops::resize(&img, lw, lh, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };
    match one_x.save(path) {
        Ok(()) => println!("captured {}x{} to {path}", one_x.width(), one_x.height()),
        Err(e) => eprintln!("capture failed: {e}"),
    }
}

/// 1440 x 900 by default; `TAPEDECK_SIZE=<w>x<h>` for other captures (the 390 layout).
fn window_size() -> (f32, f32) {
    std::env::var("TAPEDECK_SIZE")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
        })
        .unwrap_or((1440.0, 900.0))
}

/// A card shows over the player (the same test `view` uses).
fn card_up(d: &Desktop) -> bool {
    !d.setup.busy() && (d.mover.showing() || d.backrooms.showing() || d.updater.showing())
}

fn view(d: &Desktop) -> Element<'_, Msg> {
    let frame = setup::frame(&d.setup, || d.app.view().map(Msg::App), Msg::Setup);
    // Not over setup's own screens (it may be unpacking the server). The move comes first: it ends this run. Then the
    // question about a link somebody just opened.
    let card = d.mover.view().map(|c| c.map(Msg::Place));
    let card = card.or_else(|| d.backrooms.view().map(|c| c.map(Msg::Backrooms))).or_else(|| d.updater.view().map(|c| c.map(Msg::Update)));
    dialog::over(frame, card.filter(|_| !d.setup.busy()))
}

fn subscription(d: &Desktop) -> Subscription<Msg> {
    let mut subs = vec![
        d.app.subscription().map(Msg::App),
        d.setup.subscription().map(Msg::Setup),
        d.updater.subscription().map(Msg::Update),
        nowplaying::commands().map(Msg::Remote),
        deeplink::links().map(Msg::Link),
        Subscription::run(chrome::full_screen_changes).map(Msg::FullScreen),
        Subscription::run(glass::changes).map(Msg::Glass),
        iced::event::listen_with(|e, _, id| match e {
            iced::Event::Window(window::Event::Focused) => Some(Msg::WindowFocus(id, true)),
            iced::Event::Window(window::Event::Unfocused) => Some(Msg::WindowFocus(id, false)),
            iced::Event::Window(window::Event::Resized(_)) => Some(Msg::WindowResized(id)),
            _ => None,
        }),
    ];
    if d.awaiting_first_frame {
        subs.push(window::frames().map(|_| Msg::FirstFrame));
    }
    Subscription::batch(subs)
}

/// The dev harness is driving this run (captures, benches, timings), or the caller asked for quiet.
fn quiet_mode() -> bool {
    quiet_from(|k| std::env::var(k).ok())
}

fn quiet_from(env: impl Fn(&str) -> Option<String>) -> bool {
    ["TAPEDECK_SHOT", "TAPEDECK_SCROLL_BENCH", "TAPEDECK_PERF", "TAPEDECK_PANE_AFTER", "TAPEDECK_QUIET", "TAPEDECK_SPEAKER", "TAPEDECK_SPEAKER_MENU"]
        .iter()
        .any(|k| env(k).is_some_and(|v| !v.is_empty() && v != "0"))
}

/// Frontmost app before launch (read before winit activates this one).
static WAS_FRONT: std::sync::OnceLock<Option<i32>> = std::sync::OnceLock::new();

#[cfg(target_os = "macos")]
mod quiet {
    use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};
    use objc2_foundation::MainThreadMarker;
    use std::os::unix::process::CommandExt;

    pub fn frontmost() -> Option<i32> {
        // SAFETY: plain AppKit getters with no arguments.
        unsafe { NSWorkspace::sharedWorkspace().frontmostApplication().map(|a| a.processIdentifier()) }
    }

    /// winit makes an unbundled binary a regular app and activates it when launching
    /// finishes, which takes focus from the owner. It leaves the policy alone for a bundled
    /// app, so a quiet run re-runs itself (same PID, same arguments and environment) from a
    /// minimal background-only bundle: winit's activation then does nothing, and
    /// `step_back` makes it an accessory so the window can show.
    pub fn rerun_in_bundle() {
        // SAFETY: a LaunchServices getter with no arguments.
        let bundled = unsafe { NSRunningApplication::currentApplication().bundleIdentifier() }.is_some();
        if bundled || std::env::var_os(RERUN).is_some() {
            return;
        }
        match bundle_exe() {
            Ok(exe) => {
                let e = std::process::Command::new(exe).args(std::env::args_os().skip(1)).env(RERUN, "1").exec();
                eprintln!("quiet mode: could not re-run from the bundle ({e}); continuing unbundled");
            }
            Err(e) => eprintln!("quiet mode: could not make the bundle ({e}); continuing unbundled"),
        }
    }

    const RERUN: &str = "TAPEDECK_QUIET_BUNDLE";
    const PLIST: &str = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<plist version="1.0"><dict>"#,
        r#"<key>CFBundleIdentifier</key><string>app.tapedeck.player.quiet</string>"#,
        r#"<key>CFBundleExecutable</key><string>tapedeck-player</string>"#,
        r#"<key>LSBackgroundOnly</key><true/>"#,
        r#"</dict></plist>"#,
    );

    /// `<temp>/tapedeck-quiet.app/Contents/MacOS/tapedeck-player`, a symlink to this binary.
    fn bundle_exe() -> std::io::Result<std::path::PathBuf> {
        let exe = std::env::current_exe()?;
        let contents = std::env::temp_dir().join("tapedeck-quiet.app").join("Contents");
        let dir = contents.join("MacOS");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(contents.join("Info.plist"), PLIST)?;
        let link = dir.join("tapedeck-player");
        if std::fs::read_link(&link).ok().as_deref() != Some(exe.as_path()) {
            // Point the link at this build: make it beside the old one, then rename over it.
            let tmp = dir.join(format!(".tapedeck-player.{}", std::process::id()));
            std::os::unix::fs::symlink(&exe, &tmp)?;
            std::fs::rename(&tmp, &link)?;
        }
        Ok(link)
    }

    /// Accessory policy (no Dock icon, no menu bar), then give focus back if it was taken.
    pub fn step_back(was_front: Option<i32>) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        // SAFETY: AppKit calls on the main thread (checked above) with no pointer arguments.
        unsafe {
            if !app.isActive() {
                return;
            }
            let me = std::process::id() as i32;
            match was_front.filter(|&p| p != me).and_then(|p| NSRunningApplication::runningApplicationWithProcessIdentifier(p)) {
                Some(prev) => {
                    prev.activateWithOptions(NSApplicationActivationOptions::empty());
                }
                None => app.deactivate(),
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod chrome {
    use iced::window::raw_window_handle::RawWindowHandle;
    use objc2_app_kit::{NSTitlebarSeparatorStyle, NSToolbar, NSView, NSWindow, NSWindowStyleMask, NSWindowTitleVisibility, NSWindowToolbarStyle};
    use objc2_foundation::MainThreadMarker;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// The window has its toolbar whenever it is not full screen.
    static BAR: AtomicBool = AtomicBool::new(false);
    static FULL: AtomicBool = AtomicBool::new(false);

    /// Where a change to or from full screen is told.
    static TELL: std::sync::Mutex<Option<iced::futures::channel::mpsc::UnboundedSender<bool>>> = std::sync::Mutex::new(None);

    fn tell() {
        if let Some(tx) = &*TELL.lock().unwrap_or_else(|e| e.into_inner()) {
            let _ = tx.unbounded_send(FULL.load(Ordering::Relaxed));
        }
    }

    pub fn full_screen_changes() -> impl iced::futures::Stream<Item = bool> {
        let (tx, rx) = iced::futures::channel::mpsc::unbounded();
        *TELL.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        rx
    }

    fn set_bar(win: &NSWindow, bar: bool) {
        let toolbar = bar.then(|| {
            // SAFETY: a plain init on the main thread; the window retains the toolbar.
            let mtm = unsafe { MainThreadMarker::new_unchecked() };
            unsafe { NSToolbar::init(mtm.alloc()) }
        });
        // SAFETY: main thread, live window, and a toolbar that shows nothing.
        unsafe { win.setToolbar(toolbar.as_deref()) };
    }

    /// In full screen AppKit draws even an empty toolbar as a grey strip of its own over the top of the window, which
    /// hid the player's whole top bar. So it goes before the window grows, and comes back once it has shrunk.
    fn watch_full_screen() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            // `later`: once AppKit is done with the change. A new toolbar in the middle of it swallowed the window's last
            // new size, and the page stayed drawn for the old one.
            let on = |name: &str, later: bool, then: fn(&NSWindow)| {
                let block = block2::RcBlock::new(move |n: std::ptr::NonNull<foundation_03::NSNotification>| {
                    // SAFETY: AppKit posts these on the main thread, with the window as their object.
                    let Some(win) = (unsafe { n.as_ref() }).object() else { return };
                    then(unsafe { &*objc2_06::rc::Retained::as_ptr(&win).cast::<NSWindow>() });
                });
                let centre = foundation_03::NSNotificationCenter::defaultCenter();
                let queue = later.then(foundation_03::NSOperationQueue::mainQueue);
                // SAFETY: both ways the block runs on the main thread. The observer lives as long as the app.
                let seen = unsafe {
                    centre.addObserverForName_object_queue_usingBlock(Some(&foundation_03::NSString::from_str(name)), None, queue.as_deref(), &block)
                };
                std::mem::forget(seen);
            };
            on("NSWindowWillEnterFullScreenNotification", false, |win| {
                FULL.store(true, Ordering::Relaxed);
                set_bar(win, false);
                tell();
            });
            on("NSWindowDidEnterFullScreenNotification", true, |_| tell());
            on("NSWindowWillExitFullScreenNotification", false, |_| {
                FULL.store(false, Ordering::Relaxed);
                tell();
            });
            on("NSWindowDidExitFullScreenNotification", true, |win| {
                set_bar(win, BAR.load(Ordering::Relaxed));
                tell();
            });
        });
    }

    /// Content under a transparent titlebar with no title: the traffic lights sit over the page. `bar` gives the
    /// window an empty unified toolbar, so AppKit centres them in the player's 52 pt top bar (as Spotify and Music
    /// have them) and keeps them there through resizes.
    pub fn hidden_titlebar(w: &dyn iced::window::Window, bar: bool) {
        let Ok(h) = w.window_handle() else { return };
        let RawWindowHandle::AppKit(h) = h.as_raw() else { return };
        // SAFETY: winit's AppKit handle points at the window's live content view, and iced runs window
        // callbacks on the main thread, where AppKit must be used.
        let view: &NSView = unsafe { h.ns_view.cast::<NSView>().as_ref() };
        let Some(win) = view.window() else { return };
        let mut mask = win.styleMask();
        mask.insert(NSWindowStyleMask::FullSizeContentView);
        win.setStyleMask(mask);
        win.setTitlebarAppearsTransparent(true);
        win.setTitleVisibility(NSWindowTitleVisibility::NSWindowTitleHidden);
        // SAFETY: main thread and a live window.
        unsafe {
            win.setToolbarStyle(NSWindowToolbarStyle::Unified);
            win.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::None);
        }
        watch_full_screen();
        BAR.store(bar, Ordering::Relaxed);
        set_bar(&win, bar && !FULL.load(Ordering::Relaxed));
    }
}

#[cfg(not(target_os = "macos"))]
mod chrome {
    pub fn hidden_titlebar(_: &dyn iced::window::Window, _: bool) {}
    pub fn full_screen_changes() -> impl iced::futures::Stream<Item = bool> {
        iced::futures::stream::pending()
    }
}

/// Windows opens a window as large as it is asked to, and the player's 1440 x 900 is more than most laptop screens have
/// at their usual scale: its bottom, with the play controls, would lie under the taskbar.
#[cfg(windows)]
mod screen {
    use iced::window::raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};

    /// Move and shrink the window into the free part of its screen. Dev-harness runs keep the size they ask for.
    pub fn keep_inside(w: &dyn iced::window::Window) {
        if !super::quiet_mode() && let Ok(h) = w.window_handle() && let RawWindowHandle::Win32(h) = h.as_raw() {
            fit(h.hwnd.get() as HWND);
        }
    }

    /// Where the window is, and the part of its screen that is free (the taskbar is not).
    pub fn placed(hwnd: HWND) -> Option<(RECT, RECT)> {
        let mut window = RECT::default();
        let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: the calls only write into the two structs above, which outlive them; `cbSize` tells the second one's size.
        let ok = unsafe {
            GetWindowRect(hwnd, &mut window) != 0 && GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut screen) != 0
        };
        ok.then_some((window, screen.rcWork))
    }

    pub fn fit(hwnd: HWND) {
        let Some((r, free)) = placed(hwnd) else { return };
        let (w, h) = ((r.right - r.left).min(free.right - free.left), (r.bottom - r.top).min(free.bottom - free.top));
        let (x, y) = (r.left.min(free.right - w).max(free.left), r.top.min(free.bottom - h).max(free.top));
        // SAFETY: only numbers, for a window of this process on its own thread.
        unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
    }
}

#[cfg(not(windows))]
mod screen {
    pub fn keep_inside(_: &dyn iced::window::Window) {}
}

#[cfg(not(target_os = "macos"))]
mod quiet {
    pub fn frontmost() -> Option<i32> {
        None
    }
    pub fn rerun_in_bundle() {}
    pub fn step_back(_: Option<i32>) {}
}

/// `--remove-server [--delete-data] [--quiet]`, in that order and nothing else: (delete data, quiet).
fn removal_mode(args: &[String]) -> Option<(bool, bool)> {
    let (first, rest) = args.split_first()?;
    if first != "--remove-server" {
        return None;
    }
    match rest.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => Some((false, false)),
        ["--delete-data"] => Some((true, false)),
        ["--quiet"] => Some((false, true)),
        ["--delete-data", "--quiet"] => Some((true, true)),
        _ => None,
    }
}

/// Windows: a named mutex held while the player runs. The installer and uninstaller (`AppMutex` in
/// `packaging/windows/Tapedeck.iss`) look for it and ask to close the app first, so no file they replace or remove
/// is in use. Released by Windows when the process ends.
#[cfg_attr(not(windows), allow(dead_code))]
const APP_MUTEX: &str = "TapedeckPlayer";

#[cfg(windows)]
fn hold_app_mutex() {
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = APP_MUTEX.encode_utf16().chain([0]).collect();
    // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call; null attributes mean the defaults.
    // The handle is kept open (never closed) for the life of the process on purpose.
    let _ = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
}

/// `TAPEDECK_PERF`: when a step before the first frame finished, so a slow start can be traced to its step.
fn perf_mark(step: &str) {
    if std::env::var_os("TAPEDECK_PERF").is_some_and(|v| !v.is_empty() && v != "0")
        && let Some(t0) = STARTED.get()
    {
        eprintln!("perf: {step} at {:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
    }
}

fn main() -> iced::Result {
    let _ = STARTED.set(std::time::Instant::now());
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some((delete_data, quiet)) = removal_mode(&args) {
        remove_server(delete_data, quiet);
    }
    if args.first().is_some_and(|arg| arg == "--url")
        && !(args.len() == 2 && args[1].starts_with("tapedeck://"))
    {
        return Ok(());
    }
    let quiet = quiet_mode();
    if quiet {
        quiet::rerun_in_bundle();
    }
    if !quiet {
        match deeplink::start(&args) {
            Ok(true) => (),
            Ok(false) => return Ok(()),
            Err(_) => {
                menu::warn("Could not reach the Tapedeck player. Please try opening it again.");
                return Ok(());
            }
        }
    }
    #[cfg(windows)]
    hold_app_mutex();
    glass::settle();
    perf_mark("single-instance check");
    let _ = WAS_FRONT.set(if quiet { quiet::frontmost() } else { None });
    let onboarding = starts_onboarding();
    perf_mark("window shape chosen");
    let size = if onboarding { (theme::ONBOARD_W, theme::ONBOARD_H) } else { window_size() };
    let mut a = iced::application(boot, update, view)
        .title(|d: &Desktop| d.app.title())
        .subscription(subscription)
        .theme(|_: &Desktop| iced::Theme::Dark)
        .default_font(theme::SANS)
        // Smooth edges on Wrapped's drawn lines and rings.
        .antialiasing(true)
        .window(window::Settings {
            size: Size::new(size.0, size.1),
            // The app draws under a hidden titlebar, with the traffic lights over its top bar.
            #[cfg(target_os = "macos")]
            platform_specific: window::settings::PlatformSpecific {
                title_hidden: true,
                titlebar_transparent: true,
                fullsize_content_view: true,
            },
            ..window::Settings::default()
        });
    if quiet {
        a = a.level(window::Level::AlwaysOnBottom);
    }
    for f in theme::FONTS {
        a = a.font(f);
    }
    let ended = a.run();
    place::tell();
    parting::send();
    ended
}

#[cfg(test)]
mod tests {
    #[test]
    fn url_launches_never_select_server_removal() {
        let mode = |args: &[&str]| super::removal_mode(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(mode(&["tapedeck://x", "--remove-server", "--delete-data"]), None);
        assert_eq!(mode(&["--remove-server", "tapedeck://x"]), None);
        assert_eq!(mode(&["--url", "--remove-server", "--delete-data"]), None);
        assert_eq!(mode(&["--remove-server", "--delete-data", "extra"]), None);
        assert_eq!(mode(&["--remove-server"]), Some((false, false)));
        assert_eq!(mode(&["--remove-server", "--delete-data"]), Some((true, false)));
        // The Windows uninstaller's call (Tapedeck.iss): keeps the data, shows no dialog.
        assert_eq!(mode(&["--remove-server", "--quiet"]), Some((false, true)));
        assert_eq!(mode(&["--remove-server", "--delete-data", "--quiet"]), Some((true, true)));
        assert_eq!(mode(&["--remove-server", "--quiet", "--delete-data"]), None);
        assert_eq!(mode(&["--quiet", "--remove-server"]), None);
    }

    /// The installer and the app agree: its uninstaller removes the server with the data kept and no dialog, and it
    /// waits for the mutex the running app holds.
    #[test]
    fn the_windows_uninstaller_removes_the_server_quietly_and_keeps_the_data() {
        let iss = include_str!("../../packaging/windows/Tapedeck.iss").replace("\r\n", "\n");
        let line = iss.lines().find(|l| l.starts_with("Filename:") && l.contains("--remove-server")).expect("[UninstallRun] calls --remove-server");
        let params = line.split("Parameters: \"").nth(1).and_then(|r| r.split('"').next()).expect("Parameters");
        let args: Vec<String> = params.split_whitespace().map(str::to_owned).collect();
        assert_eq!(super::removal_mode(&args), Some((false, true)), "{line}");
        assert!(iss.lines().any(|l| l == format!("AppMutex={}", super::APP_MUTEX)), "AppMutex matches the app's mutex");
    }

    use super::*;

    /// Sway, i3 or Hyprland without a keyring service: the login to a server on another computer is there at the next start, and so is
    /// the link to the Backrooms.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_login_and_the_backrooms_link_are_kept_without_a_keyring_service() {
        const CHILD: &str = "TAPEDECK_TEST_NO_KEYRING";
        if std::env::var_os(CHILD).is_none() {
            // In a process of its own: an empty home folder and a session bus nobody answers on.
            let home = std::env::temp_dir().join(format!("tapedeck-no-keyring-{}", std::process::id()));
            std::fs::create_dir_all(&home).unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tests::the_login_and_the_backrooms_link_are_kept_without_a_keyring_service"])
                .env(CHILD, "1")
                .env("HOME", &home)
                .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", home.join("no-bus").display()))
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        let login = Session { base: "http://192.168.1.20:4540".into(), token: "fixture".into() };
        Keychain.save(&login);
        assert_eq!(Keychain.load(), Some(login), "the next start finds the login");
        Keychain.clear();
        assert_eq!(Keychain.load(), None, "signed out");

        let client = tapedeck_core::Client::new("http://192.168.1.20:4540", Some("fixture".into())).unwrap();
        let credentials = Session { base: "https://thebackrooms.app".into(), token: "br_app_fixture".into() };
        let link = session::Connection { credentials, username: "alice".into(), paused: false, server_share: None, account: None };
        assert!(session::save_connection(&client, Some(&link)), "the app gives the new link back");
        assert!(session::load_connection(&client).is_some(), "the next start finds the link");
        let mode = std::fs::metadata(support_file("backrooms").unwrap()).unwrap().permissions();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777, 0o600);
        assert!(session::save_connection(&client, None), "disconnected");
        assert!(session::load_connection(&client).is_none());
    }

    /// The player asks for more room than many laptop screens have beside the taskbar.
    #[cfg(windows)]
    #[test]
    fn a_window_larger_than_the_screen_is_brought_inside_it() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_OVERLAPPEDWINDOW};
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let (no, none) = (std::ptr::null_mut(), std::ptr::null());
        // SAFETY: a hidden window of a built-in class, made, measured and destroyed on this thread.
        let hwnd = unsafe { CreateWindowExW(0, class.as_ptr(), none, WS_OVERLAPPEDWINDOW, 200, 200, 20_000, 20_000, no, no, no, none.cast()) };
        assert!(!hwnd.is_null());
        let (before, free) = screen::placed(hwnd).unwrap();
        screen::fit(hwnd);
        let (r, _) = screen::placed(hwnd).unwrap();
        unsafe { DestroyWindow(hwnd) };
        assert!(before.right > free.right && before.bottom > free.bottom, "it starts larger than the screen");
        assert_eq!((r.left, r.top, r.right, r.bottom), (free.left, free.top, free.right, free.bottom));
    }

    #[test]
    fn a_second_click_while_the_open_panel_is_up_does_nothing() {
        let mut picking = false;
        assert!(begin_pick(&mut picking), "the first click opens the panel");
        assert!(!begin_pick(&mut picking), "a second click while it is up opens nothing");
        picking = false; // the panel closed (Msg::Picked)
        assert!(begin_pick(&mut picking));
    }

    #[cfg(windows)]
    #[test]
    fn explorer_gets_an_address_with_an_equals_sign_in_quotes() {
        // `echo` shows its command line as it is.
        let mut c = std::process::Command::new("cmd");
        c.args(["/c", "echo"]);
        add_address(&mut c, "https://example.com/page?story=card");
        let said = String::from_utf8(c.output().unwrap().stdout).unwrap();
        assert_eq!(said.trim(), "\"https://example.com/page?story=card\"");
    }

    #[test]
    fn harness_routes_cover_every_page() {
        for (v, want) in [
            ("history", Route::History),
            ("activity", Route::Activity),
            ("privacy", Route::Privacy),
            ("system", Route::System),
            ("album:MPREb_x", Route::Album("MPREb_x".into())),
            ("myplaylist:td-31baa18e9403", Route::MyPlaylist("td-31baa18e9403".into())),
        ] {
            assert_eq!(route_from_env(v), Some(want), "{v}");
        }
    }

    #[test]
    fn harness_reads_the_dev_server_port_and_power_source() {
        assert_eq!(port_of("http://localhost:4570"), Some(4570));
        assert_eq!(port_of("http://127.0.0.1:4571/"), Some(4571));
        assert_eq!(port_of("http://localhost"), None);
        assert_eq!(power_from_env("battery"), Some(awake::Power { laptop: true, on_battery: true }));
        assert_eq!(power_from_env("tablet"), None);
    }

    /// Harness runs (captures, benches, timings, quiet) never save the volume they set.
    #[test]
    fn harness_runs_count_as_quiet() {
        let only = |key: &'static str, val: &'static str| move |k: &str| (k == key).then(|| val.to_owned());
        assert!(quiet_from(only("TAPEDECK_SHOT", "/x.png")));
        assert!(quiet_from(only("TAPEDECK_QUIET", "1")));
        // Speaker harness runs pick speakers; they must never become the saved one.
        assert!(quiet_from(only("TAPEDECK_SPEAKER", "AirPods@3")));
        assert!(quiet_from(only("TAPEDECK_SPEAKER_MENU", "1")));
        assert!(!quiet_from(only("TAPEDECK_QUIET", "0")));
        assert!(!quiet_from(|_: &str| None));
    }

    #[test]
    fn open_browser_rejects_non_https_urls() {
        for bad in ["http://example.com", "file:///etc/passwd", r"\\server\share", "/select,C:\\Windows"] {
            let err = open_browser(bad).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{bad}");
        }
    }

    #[test]
    fn sync_desktop_menu_mirrors_setup_local_and_lan_without_enabling_on_macos() {
        let session = Session { base: "http://127.0.0.1:9".into(), token: "t".into() };
        let (mut app, _) = App::new("http://127.0.0.1:9", Box::new(EnvSession(session)), Box::new(NoAudio("test".into())));
        let (setup, _) = setup::Setup::boot(true, true);
        // Remains None when disabled (macOS/Linux).
        sync_desktop_menu(&mut app, &setup);
        assert!(app.desktop_menu.is_none());

        // Updates local + lan while preserving open when enabled (Windows).
        app.desktop_menu = Some(tapedeck_ui::DesktopMenu { local: true, lan: Some("old".into()), open: true });
        sync_desktop_menu(&mut app, &setup);
        assert_eq!(
            app.desktop_menu,
            Some(tapedeck_ui::DesktopMenu { local: setup.is_local(), lan: setup.lan_address().map(str::to_owned), open: true })
        );
    }
}
