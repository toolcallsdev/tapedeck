//! First run ("Use this Mac" or "Connect to a server"), local server start-up and upgrade, and the
//! failure screens F2–F9 from the one-click DMG plan. The player (UI crate) is unchanged: when setup is
//! done this sends it `Message::LoginDone` with the local owner token.
use crate::local::{self, LocalError, Mode, Paths, PortState, Progress, Unpack};
use crate::menu;
use iced::widget::{button, column, container, image, row, stack, text, text_input};
use iced::{Background, Color, Element, Length, Padding, Subscription, Task};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tapedeck_ui::onboard::{self as ob, Step as OnboardStep};
use tapedeck_ui::theme::{self as th, Type};
use tapedeck_ui::{App, Message as AppMsg, Route, Session};

const TITLE: &str = "Welcome to Tapedeck";
const CHANGE_FOLDER: &str = "Change Folder…";
const STEP_UNPACK: &str = "Unpacking Tapedeck…";
const STEP_CHECK: &str = "Checking Tapedeck…";
const STEP_START: &str = "Starting the server…";
const STEP_SIGN_IN: &str = "Signing you in…";
const USING_FOLDER: &str = "Using your music folder:";
const OFFLINE: &str = "You're offline. Tapedeck needs the internet to search and play. It will reconnect by itself.";
const PORT_BUSY: &str = "Other apps are using every port Tapedeck can use (4540 to 4560), so it can't start its server. Quit one of them, then click Try Again.";
const STOPPED: &str = "Tapedeck's server stopped and didn't restart.";
const SWITCHED_OFF: &str = "Tapedeck's background server is turned off in System Settings → General → Login Items. Turn Tapedeck on there, then click Try Again.";
const UPGRADE_FAILED: &str =
    "The update couldn't start Tapedeck's server. Tapedeck is still running the previous version.";
const PROTECTED: &str =
    "Tapedeck can't save music there while it runs in the background. Pick a folder in Music or your home folder.";
const LOG_LINE: &str = "Log: ~/Library/Logs/Tapedeck/server.log";
const TRY_AGAIN: &str = "Try Again";
const RESTART_SERVER: &str = "Restart Server";
const SHOW_LOG: &str = "Show Log";
const ACCOUNT_SUB: &str = "You'll use this username and password to sign in to Tapedeck from your phone or another computer.";
const USERNAME: &str = "Username";
const PASSWORD: &str = "Password";
const PASSWORD_AGAIN: &str = "Password again";
const CREATE: &str = "Create Account";
const CREATING: &str = "Creating…";
const NO_USERNAME: &str = "Pick a username.";
const NO_PASSWORD: &str = "Pick a password.";
const MISMATCH: &str = "The two passwords don't match.";
const READY: &str = "Tapedeck is ready.";
const PHONES: &str = "Phones on this Wi-Fi can open";
const NO_LAN: &str = "Join a Wi-Fi network to use Tapedeck from your phone too.";
const GETTING_READY: &str = "Getting Tapedeck ready…";
const MUSIC_FOLDER: &str = "Music you keep goes to";
const USE_SERVER: &str = "Use a Tapedeck server on another computer instead";

/// The first-run welcome wall: real covers bundled with the app, because a new install's server only starts after
/// "Get started" (a replay from the Profile page uses the server's covers instead).
const WELCOME_COVERS: [&[u8]; 20] = [
    include_bytes!("../assets/welcome/01.jpg"),
    include_bytes!("../assets/welcome/02.jpg"),
    include_bytes!("../assets/welcome/03.jpg"),
    include_bytes!("../assets/welcome/04.jpg"),
    include_bytes!("../assets/welcome/05.jpg"),
    include_bytes!("../assets/welcome/06.jpg"),
    include_bytes!("../assets/welcome/07.jpg"),
    include_bytes!("../assets/welcome/08.jpg"),
    include_bytes!("../assets/welcome/09.jpg"),
    include_bytes!("../assets/welcome/10.jpg"),
    include_bytes!("../assets/welcome/11.jpg"),
    include_bytes!("../assets/welcome/12.jpg"),
    include_bytes!("../assets/welcome/13.jpg"),
    include_bytes!("../assets/welcome/14.jpg"),
    include_bytes!("../assets/welcome/15.jpg"),
    include_bytes!("../assets/welcome/16.jpg"),
    include_bytes!("../assets/welcome/17.jpg"),
    include_bytes!("../assets/welcome/18.jpg"),
    include_bytes!("../assets/welcome/19.jpg"),
    include_bytes!("../assets/welcome/20.jpg"),
];

/// F6: the server counts as down after 3 failed polls (5 s apart) and 20 s since the first failure.
const DOWN_POLLS: u32 = 3;
const DOWN_GRACE: Duration = Duration::from_secs(20);
const HEALTH_BUDGET: u64 = 45;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Unpacking,
    Starting,
    SigningIn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    PortBusy,
    SwitchedOff,
    Stopped,
    UpgradeFailed,
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct Prepared {
    /// A hand-made tapedeck server already answers on 4540 with our env token (F4): no agent of ours.
    reused: bool,
    /// The build `current` pointed at before this run switched it (only set when the switch happened).
    previous: Option<String>,
    /// The new runtime failed its import check; the previous one is still in place (F8).
    upgrade_failed: bool,
}

/// `App` carries the player's own message by value, as every `.map(Msg::App)` hands it over; boxing it would
/// change each of those call sites for no measured gain.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Msg {
    App(AppMsg),
    ChangeFolder,
    Continue,
    /// The welcome's "Use a Tapedeck server on another computer instead".
    ConnectRemote,
    Prepared(Result<Prepared, Fault>),
    Started(Result<Prepared, Fault>),
    TryAgain,
    RestartServer,
    Restarted(Result<(), Fault>),
    /// The owner's username (`None`: setup asks for one before signing in).
    LoginChecked(Result<Option<String>, Fault>),
    AccountField(Field, String),
    CreateAccount,
    AccountSaved(Result<String, String>),
    ShowLog,
    DismissFault,
    DismissReady,
    Poll,
    Polled { healthy: Option<bool>, online: bool, disabled: bool, lan: Option<String> },
    MenuTick,
    Removed(Result<(), String>),
}

#[derive(Debug, Clone, Copy)]
pub enum Field {
    Username,
    Password,
    Again,
}

/// "Create your account": the owner's username and password, saved with the server's own rules.
#[derive(Debug, Clone, Default)]
struct AccountForm {
    username: String,
    password: String,
    again: String,
    error: Option<String>,
    saving: bool,
    /// Create Account was pressed while the server was still starting: it is sent once the server answers.
    queued: bool,
}

impl AccountForm {
    /// The form's own checks before the server's: a username, and the same password twice.
    fn check(&self) -> Result<(String, String), &'static str> {
        let user = self.username.trim().to_lowercase();
        if user.is_empty() {
            return Err(NO_USERNAME);
        }
        if self.password.is_empty() {
            return Err(NO_PASSWORD);
        }
        if self.password != self.again {
            return Err(MISMATCH);
        }
        Ok((user, self.password.clone()))
    }
}

#[derive(Debug, Clone)]
struct Choice {
    local: bool,
    folder: PathBuf,
    /// F10: a CLI user's env file already names a library; the folder step is skipped.
    existing: Option<PathBuf>,
    folder_error: bool,
}

#[derive(Debug, Clone)]
enum Stage {
    Off,
    Choose(Choice),
    Working(Step),
    /// The server answers and the owner has no username yet: the account form (`Setup::form`) waits.
    Account,
}

pub struct Setup {
    p: Paths,
    home: PathBuf,
    /// `Contents/Resources` when the app runs from a bundle (it holds the runtime archives).
    res: Option<PathBuf>,
    /// The runtime unpack under way: started when the first setup screen opens, so the person's reading time
    /// covers it; handed to `prepare` on Continue.
    unpack: Option<Arc<Unpack>>,
    /// When the app opened, for the setup timing lines.
    opened: Instant,
    dev: bool,
    stage: Stage,
    mode: Option<Mode>,
    library: Option<PathBuf>,
    fault: Option<Fault>,
    first_run: bool,
    ready: bool,
    continued: Option<Instant>,
    offline: bool,
    polling: bool,
    fails: u32,
    down_since: Option<Instant>,
    lan: Option<String>,
    menu: Option<menu::Bar>,
    menu_tried: bool,
    /// The Intel Mac security note, when this Mac runs (or is about to unpack) the x86_64 runtime.
    intel_note: Option<&'static str>,
    /// The runtime upgrade failed (F8); shown once setup has signed in.
    upgrade_failed: bool,
    /// The owner's username, shown on the ready card next to the phone address.
    username: Option<String>,
    /// "Create your account": filled in while the server starts (onboarding step 2) or once it answers.
    form: AccountForm,
    /// This run began on the welcome screen: onboarding steps 2 to 6 follow (`onboarded.v1` keeps it to once).
    welcomed: bool,
    /// The welcome wall's bundled covers, decoded when the welcome shows.
    covers: Vec<image::Handle>,
}

/// Run blocking work (launchctl, tar, sockets) on its own thread, never on the UI thread.
fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Task<Option<T>> {
    Task::perform(
        async move {
            let (tx, rx) = iced::futures::channel::oneshot::channel();
            std::thread::spawn(move || {
                let _ = tx.send(f());
            });
            rx.await.ok()
        },
        |x| x,
    )
}

fn internal() -> Fault {
    Fault::Failed("a background task stopped unexpectedly".into())
}

/// `Contents/Resources` of the running app, when it runs from a bundle.
fn bundle_resources() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let res = exe.parent()?.parent()?.join("Resources");
    local::runtime_files(&res, std::env::consts::ARCH).is_some_and(|(_, meta)| meta.is_file()).then_some(res)
}

fn is_local_volume(dir: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) else { return true };
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid path string and `st` a properly sized out-buffer.
    if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
        return true; // not created yet: judged by its path alone
    }
    st.f_flags & (libc::MNT_LOCAL as u32) != 0
}

/// F9: folders a background job can't use without a consent prompt it cannot show.
pub fn protected(home: &Path, dir: &Path) -> bool {
    let d = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let h = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let under_home = ["Desktop", "Documents", "Downloads", "Library/Mobile Documents", "Library/CloudStorage"];
    under_home.iter().any(|s| d.starts_with(h.join(s)) || dir.starts_with(home.join(s)))
        || d.starts_with("/Volumes")
        || d.starts_with("/Network")
        || !is_local_volume(&d)
}

fn show_in_finder(log: &Path) {
    let mut c = std::process::Command::new("/usr/bin/open");
    if log.exists() {
        c.arg("-R").arg(log);
    } else if let Some(dir) = log.parent().filter(|d| d.exists()) {
        c.arg(dir);
    } else {
        return;
    }
    let _ = c.spawn();
}

fn tour_marker(p: &Paths) -> PathBuf {
    p.support.join("tour-shown")
}

/// Written when the onboarding's steps 3 to 6 open, so they show once per Mac (the Profile page replays them).
/// Versioned: a later onboarding can show again by bumping it.
fn onboarded_marker(p: &Paths) -> PathBuf {
    p.support.join("onboarded.v1")
}

/// Written on "Get started" and removed when steps 3 to 6 open: a first run that quit in between (during the account
/// step, or before the server answered) picks the onboarding up again on the next launch. An install that never
/// started an onboarding has none, so it is never sent through one.
fn pending_marker(p: &Paths) -> PathBuf {
    p.support.join("onboarding.pending")
}

fn welcome_covers() -> Vec<image::Handle> {
    WELCOME_COVERS.iter().filter_map(|b| tapedeck_ui::covers::decode(b).ok()).collect()
}

/// Steps before the server starts: folder, port, env file, mode, runtime install or upgrade. `unpack` is the
/// runtime unpack already under way (started when the app opened); it is waited for instead of unpacking again.
fn prepare(
    p: Paths,
    home: PathBuf,
    library: Option<PathBuf>,
    res: Option<PathBuf>,
    unpack: Option<Arc<Unpack>>,
) -> Result<Prepared, Fault> {
    let fail = |e: LocalError| Fault::Failed(e.to_string());
    let env_text = std::fs::read_to_string(&p.env).ok();
    let lib = library
        .or_else(|| env_text.as_deref().and_then(local::library_of))
        .unwrap_or_else(|| home.join("Music/Tapedeck"));
    let mut port = local::port(&p);
    if !(local::is_loaded() && local::healthy(port)) {
        match local::port_state(port) {
            PortState::Free => {}
            // Another program holds the port: move to the next free one instead of asking the user to quit it.
            PortState::Other => port = local::free_port(local::port_state).ok_or(Fault::PortBusy)?,
            PortState::Tapedeck => {
                // F4: a hand-made server for the same env file: use it and install nothing.
                let token = env_text.as_deref().and_then(local::owner_token);
                if !local::is_loaded() && token.is_some_and(|t| local::token_works(port, &t)) {
                    local::save_port(&p, port).map_err(|e| fail(e.into()))?;
                    local::write_mode(&p, Mode::Local).map_err(|e| fail(e.into()))?;
                    return Ok(Prepared { reused: true, ..Default::default() });
                }
                if !local::is_loaded() {
                    port = local::free_port(local::port_state).ok_or(Fault::PortBusy)?;
                }
            }
        }
    }
    local::save_port(&p, port).map_err(|e| fail(e.into()))?;
    std::fs::create_dir_all(&lib).map_err(|e| fail(e.into()))?;
    local::write_env(&p, &lib).map_err(fail)?;
    local::write_mode(&p, Mode::Local).map_err(|e| fail(e.into()))?;
    let installed = std::fs::read_to_string(p.runtime.join("RUNTIME.json")).ok();
    let Some(res) = res else {
        return if installed.is_some() {
            Ok(Prepared::default())
        } else {
            Err(Fault::Failed("this copy of Tapedeck has no server inside; download the app again".into()))
        };
    };
    let (_, meta) = local::runtime_files(&res, std::env::consts::ARCH).ok_or_else(internal)?;
    let bundled = std::fs::read_to_string(meta).map_err(|e| fail(e.into()))?;
    if !local::needs_runtime_update(&bundled, installed.as_deref()) {
        return Ok(Prepared::default());
    }
    let previous = local::current_build(&p).filter(|_| installed.is_some());
    let staged = match unpack {
        Some(u) => u.wait(),
        None => local::stage_runtime(&res, &p, std::env::consts::ARCH, &Default::default()),
    };
    match staged.and_then(|s| local::activate_runtime(&p, &s)) {
        Ok(()) => Ok(Prepared { previous, ..Default::default() }),
        Err(LocalError::Runtime(_)) if previous.is_some() => Ok(Prepared { upgrade_failed: true, ..Default::default() }),
        Err(e) => Err(fail(e)),
    }
}

/// Tokens, agent, health, then the owner check that `sign_in` relies on: the token goes to 127.0.0.1:4540 only
/// when this user's process (our launchd job, when it runs) is the one listening; otherwise F3.
fn start(p: Paths, prep: Prepared) -> Result<Prepared, Fault> {
    let port = local::port(&p);
    let prep = start_server(p, prep)?;
    if local::token_target_ok(port) { Ok(prep) } else { Err(Fault::PortBusy) }
}

/// Rolls back to the previous runtime when a fresh upgrade never answers (F8).
fn start_server(p: Paths, mut prep: Prepared) -> Result<Prepared, Fault> {
    if prep.reused {
        return Ok(prep);
    }
    local::init_tokens(&p).map_err(|e| Fault::Failed(e.to_string()))?;
    let launch = |p: &Paths| -> Result<(), Fault> {
        if local::is_loaded() && local::healthy(local::port(p)) {
            return Ok(());
        }
        match local::bootstrap(p) {
            Ok(()) => {}
            Err(LocalError::Launchd { disabled: true, .. }) => return Err(Fault::SwitchedOff),
            Err(e) => return Err(if local::is_disabled() { Fault::SwitchedOff } else { Fault::Failed(e.to_string()) }),
        }
        local::wait_healthy(local::port(p), HEALTH_BUDGET)
            .map_err(|_| if local::is_disabled() { Fault::SwitchedOff } else { Fault::Stopped })
    };
    match launch(&p) {
        Ok(()) => Ok(prep),
        Err(Fault::Stopped) if prep.previous.is_some() => {
            let prev = prep.previous.take().unwrap_or_default();
            local::point_current(&p, &prev).map_err(|e| Fault::Failed(e.to_string()))?;
            local::bootout_and_wait(&p).map_err(|e| Fault::Failed(e.to_string()))?;
            launch(&p)?;
            prep.upgrade_failed = true;
            Ok(prep)
        }
        Err(f) => Err(f),
    }
}

impl Setup {
    /// `dev`: TAPEDECK_TOKEN is set (dev path, no setup). `signed_in`: the player already has a session.
    pub fn boot(dev: bool, signed_in: bool) -> (Self, Task<Msg>) {
        Self::boot_at(local::home(), bundle_resources(), dev, signed_in)
    }

    /// `boot` for a given home folder and `Contents/Resources` (tests use a temporary home).
    fn boot_at(home: PathBuf, res: Option<PathBuf>, dev: bool, signed_in: bool) -> (Self, Task<Msg>) {
        let p = local::paths(&home);
        let mode = local::read_mode(&p);
        let mut s = Setup {
            p,
            home,
            res,
            unpack: None,
            opened: Instant::now(),
            dev,
            stage: Stage::Off,
            mode,
            library: None,
            fault: None,
            first_run: false,
            ready: false,
            continued: None,
            offline: false,
            polling: false,
            fails: 0,
            down_since: None,
            lan: None,
            menu: None,
            menu_tried: false,
            intel_note: None,
            upgrade_failed: false,
            username: None,
            form: AccountForm::default(),
            welcomed: false,
            covers: Vec::new(),
        };
        s.refresh_intel_note();
        if dev {
            return (s, Task::none());
        }
        let task = match mode {
            Some(Mode::Local) => {
                s.welcomed = pending_marker(&s.p).exists() && !onboarded_marker(&s.p).exists();
                s.run()
            }
            Some(Mode::Remote) => Task::none(),
            None if signed_in => Task::none(),
            None => {
                let existing = std::fs::read_to_string(&s.p.env).ok().as_deref().and_then(local::library_of);
                s.stage = Stage::Choose(Choice {
                    local: true,
                    folder: s.home.join("Music/Tapedeck"),
                    existing,
                    folder_error: false,
                });
                // First run: unpack while the person reads this screen (and maybe changes the folder).
                s.unpack = s.start_unpack();
                s.welcomed = true;
                s.covers = welcome_covers();
                Task::none()
            }
        };
        (s, Task::batch([task, Task::done(Msg::Poll)]))
    }

    /// Decided by the unpacked runtime's RUNTIME.json and this CPU (`local::intel_note`).
    fn refresh_intel_note(&mut self) {
        let installed = std::fs::read_to_string(self.p.runtime.join("RUNTIME.json")).ok();
        self.intel_note = local::intel_note(installed.as_deref(), std::env::consts::ARCH);
    }

    /// A background unpack of the bundled runtime, when the bundle's differs from the installed one.
    fn start_unpack(&self) -> Option<Arc<Unpack>> {
        let res = self.res.as_ref()?;
        let arch = std::env::consts::ARCH;
        local::runtime_needed(res, &self.p, arch).then(|| Unpack::start(res.clone(), self.p.clone(), arch))
    }

    fn run(&mut self) -> Task<Msg> {
        self.stage = Stage::Working(Step::Unpacking);
        self.fault = None;
        // The unpack started at app open, or (upgrade, Try Again) a new one; kept here so the view shows its
        // progress, and dropped when `prepare` returns.
        if self.unpack.is_none() {
            self.unpack = self.start_unpack();
        }
        let (p, home, lib, res, unpack) =
            (self.p.clone(), self.home.clone(), self.library.clone(), self.res.clone(), self.unpack.clone());
        blocking(move || prepare(p, home, lib, res, unpack)).map(|r| Msg::Prepared(r.unwrap_or_else(|| Err(internal()))))
    }

    /// One setup timing line: since Continue (first run) and since the app opened.
    fn log_step(&self, what: &str) {
        let opened = self.opened.elapsed().as_secs_f32();
        match self.continued {
            Some(t0) => eprintln!("setup: {what} {:.1} s after Continue, {opened:.1} s after the app opened", t0.elapsed().as_secs_f32()),
            None => eprintln!("setup: {what} {opened:.1} s after the app opened"),
        }
    }

    /// Signs in, then shows the F8 notice if the runtime upgrade failed. A run that began on the welcome screen goes
    /// on to the onboarding's taste step, once per Mac.
    fn finish(&mut self, app: &mut App) -> Task<Msg> {
        let t = self.sign_in(app);
        if self.upgrade_failed {
            self.fault = Some(Fault::UpgradeFailed);
        }
        if self.welcomed && self.mode == Some(Mode::Local) && self.stage_is_off() {
            return Task::batch([t, self.start_onboarding(app)]);
        }
        t
    }

    fn stage_is_off(&self) -> bool {
        matches!(self.stage, Stage::Off)
    }

    /// Steps 3 to 6 run in the player (`tapedeck_ui::onboard`). The marker is written as they open, like the tour's,
    /// so quitting half way doesn't bring them back; the Profile page replays them. They take the place of the ready
    /// card and the five-stop tour, which they cover (`tour-shown` is written too).
    fn start_onboarding(&mut self, app: &mut App) -> Task<Msg> {
        self.welcomed = false;
        let _ = std::fs::remove_file(pending_marker(&self.p));
        let marker = onboarded_marker(&self.p);
        if marker.exists() {
            return Task::none(); // this Mac was onboarded before (a reinstall): the ready card shows as it did
        }
        let _ = std::fs::create_dir_all(&self.p.support);
        if std::fs::write(&marker, "").is_err() {
            return Task::none();
        }
        let _ = std::fs::write(tour_marker(&self.p), "");
        self.ready = false;
        app.set_lan_address(self.lan.clone());
        app.update(AppMsg::Onboard(ob::Msg::Start(OnboardStep::Taste, false))).map(Msg::App)
    }

    /// The window shows an onboarding screen of the setup's own (the welcome, or the account step of a first run):
    /// the desktop gives it the onboarding's 980 x 660 window with the titlebar hidden.
    pub fn covers_window(&self) -> bool {
        self.welcomed && matches!(self.stage, Stage::Choose(_) | Stage::Working(_) | Stage::Account)
    }

    /// Dev harness (`TAPEDECK_ONBOARD=1|2`): show the welcome or the account step without touching anything.
    pub fn preview(&mut self, step: OnboardStep, username: Option<String>) {
        self.welcomed = true;
        match step {
            OnboardStep::Welcome => {
                self.covers = welcome_covers();
                self.stage = Stage::Choose(Choice {
                    local: true,
                    folder: self.home.join("Music/Tapedeck"),
                    existing: None,
                    folder_error: false,
                });
            }
            _ => {
                self.stage = Stage::Working(Step::Starting);
                self.form.username = username.unwrap_or_default();
            }
        }
    }

    fn sign_in(&mut self, app: &mut App) -> Task<Msg> {
        self.stage = Stage::Working(Step::SigningIn);
        let token = std::fs::read_to_string(&self.p.env).ok().as_deref().and_then(local::owner_token);
        let Some(token) = token else {
            self.fault = Some(Fault::Failed("the env file has no owner token".into()));
            return Task::none();
        };
        self.mode = Some(Mode::Local);
        self.stage = Stage::Off;
        self.ready = self.first_run;
        if let Some(t0) = self.continued.take() {
            eprintln!("setup: signed in {:.1} s after Continue", t0.elapsed().as_secs_f32());
        }
        let session = Session { base: local::local_base(local::port(&self.p)), token };
        Task::batch([app.update(AppMsg::LoginDone(Ok(session))).map(Msg::App), Task::done(Msg::Poll)])
    }

    pub fn update(&mut self, m: Msg, app: &mut App) -> Task<Msg> {
        // Dev harness previews only move between the screens; nothing is written, started or created.
        if self.dev && !matches!(m, Msg::App(_) | Msg::AccountField(..) | Msg::MenuTick) {
            if matches!(m, Msg::Continue) && matches!(self.stage, Stage::Choose(_)) {
                self.stage = Stage::Working(Step::Starting);
            }
            return Task::none();
        }
        match m {
            Msg::App(m) => app.update(m).map(Msg::App),
            Msg::ConnectRemote => {
                if let Stage::Choose(c) = &mut self.stage {
                    c.local = false;
                }
                self.update(Msg::Continue, app)
            }
            Msg::ChangeFolder => {
                let Stage::Choose(c) = &mut self.stage else { return Task::none() };
                let music = self.home.join("Music");
                loop {
                    let picked = rfd::FileDialog::new()
                        .set_title(CHANGE_FOLDER)
                        .set_directory(if music.is_dir() { &music } else { &self.home })
                        .set_can_create_directories(true)
                        .pick_folder();
                    let Some(dir) = picked else { break };
                    if protected(&self.home, &dir) {
                        c.folder_error = true;
                        menu::warn(PROTECTED);
                        continue; // the picker opens again
                    }
                    c.folder = dir;
                    c.folder_error = false;
                    break;
                }
                Task::none()
            }
            Msg::Continue => {
                let Stage::Choose(c) = &self.stage else { return Task::none() };
                if !c.local {
                    if let Err(e) = local::write_mode(&self.p, Mode::Remote) {
                        self.fault = Some(Fault::Failed(e.to_string()));
                        return Task::none();
                    }
                    self.mode = Some(Mode::Remote);
                    self.stage = Stage::Off;
                    self.welcomed = false;
                    // The runtime unpacked in the background is not needed: Trash it once the unpack ends.
                    if let Some(u) = self.unpack.take() {
                        std::thread::spawn(move || {
                            if let Ok(s) = u.wait() {
                                let _ = local::discard_staged(&s);
                            }
                        });
                    }
                    return app.update(AppMsg::Go(Route::Login)).map(Msg::App);
                }
                if c.existing.is_none() && protected(&self.home, &c.folder) {
                    if let Stage::Choose(c) = &mut self.stage {
                        c.folder_error = true;
                    }
                    return Task::none();
                }
                self.library = Some(c.existing.clone().unwrap_or_else(|| c.folder.clone()));
                self.first_run = true;
                self.continued = Some(Instant::now());
                if !onboarded_marker(&self.p).exists() {
                    let _ = std::fs::create_dir_all(&self.p.support);
                    let _ = std::fs::write(pending_marker(&self.p), "");
                }
                self.run()
            }
            Msg::Prepared(Err(f)) => {
                self.unpack = None;
                self.fault = Some(f);
                Task::none()
            }
            Msg::Started(Err(f)) => {
                self.fault = Some(f);
                Task::none()
            }
            Msg::Prepared(Ok(prep)) => {
                self.unpack = None;
                self.log_step("runtime ready");
                self.stage = Stage::Working(Step::Starting);
                let p = self.p.clone();
                blocking(move || start(p, prep)).map(|r| Msg::Started(r.unwrap_or_else(|| Err(internal()))))
            }
            Msg::Started(Ok(prep)) => {
                self.log_step("server answering");
                self.refresh_intel_note();
                self.upgrade_failed = prep.upgrade_failed;
                if prep.reused {
                    // F4: a hand-made server set up from the command line; its owner manages logins there.
                    return self.finish(app);
                }
                let p = self.p.clone();
                blocking(move || local::owner_login(&p).map_err(|e| Fault::Failed(e.to_string())))
                    .map(|r| Msg::LoginChecked(r.unwrap_or_else(|| Err(internal()))))
            }
            Msg::LoginChecked(Ok(Some(user))) => {
                self.username = Some(user);
                self.finish(app)
            }
            Msg::LoginChecked(Ok(None)) => {
                self.stage = Stage::Account;
                // Pressed while the server was starting: send it now.
                if std::mem::take(&mut self.form.queued) {
                    return self.update(Msg::CreateAccount, app);
                }
                Task::none()
            }
            Msg::LoginChecked(Err(f)) => {
                // The owner token still works: sign in and ask for the account on a later launch.
                eprintln!("setup: couldn't check the owner login: {f:?}");
                self.finish(app)
            }
            Msg::AccountField(field, v) => {
                if matches!(self.stage, Stage::Account | Stage::Working(_)) && !self.form.saving && !self.form.queued {
                    let form = &mut self.form;
                    match field {
                        Field::Username => form.username = v,
                        Field::Password => form.password = v,
                        Field::Again => form.again = v,
                    }
                    form.error = None;
                }
                Task::none()
            }
            Msg::CreateAccount => {
                let ready = matches!(self.stage, Stage::Account);
                if !(ready || matches!(self.stage, Stage::Working(_))) {
                    return Task::none();
                }
                let form = &mut self.form;
                if form.saving {
                    return Task::none();
                }
                let (user, pass) = match form.check() {
                    Ok(pair) => pair,
                    Err(e) => {
                        form.error = Some(e.to_owned());
                        return Task::none();
                    }
                };
                form.error = None;
                if !ready {
                    form.queued = true; // the server is still starting: sent when it answers
                    return Task::none();
                }
                form.saving = true;
                let p = self.p.clone();
                blocking(move || local::set_owner_login(&p, &user, &pass).map(|()| user))
                    .map(|r| Msg::AccountSaved(r.unwrap_or_else(|| Err("Tapedeck couldn't save the account".into()))))
            }
            Msg::AccountSaved(Ok(user)) => {
                self.username = Some(user);
                // An install from before accounts gets the ready card (phone address and login) and the tour too.
                self.first_run = true;
                self.finish(app)
            }
            Msg::AccountSaved(Err(e)) => {
                self.form.saving = false;
                self.form.error = Some(e);
                Task::none()
            }
            Msg::TryAgain => self.run(),
            Msg::RestartServer => {
                let p = self.p.clone();
                blocking(move || {
                    let r = if local::is_loaded() { local::restart() } else { local::bootstrap(&p) };
                    r.map_err(|e| match e {
                        LocalError::Launchd { disabled: true, .. } => Fault::SwitchedOff,
                        e => Fault::Failed(e.to_string()),
                    })
                })
                .map(|r| Msg::Restarted(r.unwrap_or_else(|| Err(internal()))))
            }
            Msg::Restarted(Ok(())) => {
                // A setup that stopped on F6 continues once the server answers again.
                if matches!(self.stage, Stage::Working(_)) {
                    return self.run();
                }
                Task::none()
            }
            Msg::Restarted(Err(f)) => {
                self.fault = Some(f);
                Task::none()
            }
            Msg::ShowLog => {
                show_in_finder(&self.p.log);
                Task::none()
            }
            Msg::DismissFault => {
                self.fault = None;
                Task::none()
            }
            Msg::DismissReady => {
                self.ready = false;
                // The tour runs once per Mac: the marker is written when it starts.
                let marker = tour_marker(&self.p);
                if marker.exists() || std::fs::write(&marker, "").is_err() {
                    return Task::none();
                }
                app.update(AppMsg::TourStart).map(Msg::App)
            }
            Msg::Poll => {
                if self.polling || self.dev {
                    return Task::none();
                }
                self.polling = true;
                let watch = matches!(self.stage, Stage::Off) && self.mode == Some(Mode::Local);
                let port = local::port(&self.p);
                blocking(move || {
                    let healthy = watch.then(|| local::healthy(port));
                    let disabled = healthy == Some(false) && local::is_disabled();
                    Msg::Polled { healthy, online: local::online(), disabled, lan: local::lan_address(port) }
                })
                .map(|m| m.unwrap_or(Msg::Polled { healthy: None, online: true, disabled: false, lan: None }))
            }
            Msg::Polled { healthy, online, disabled, lan } => {
                self.polling = false;
                self.offline = !online;
                // The onboarding's phone step and its QR code use the same address.
                app.set_lan_address(if self.mode == Some(Mode::Local) { lan.clone() } else { None });
                self.lan = lan;
                if let Some(bar) = &self.menu {
                    bar.set_lan(self.mode == Some(Mode::Local), self.lan.as_deref());
                }
                match healthy {
                    Some(true) => {
                        self.fails = 0;
                        self.down_since = None;
                        if matches!(self.fault, Some(Fault::Stopped | Fault::SwitchedOff)) {
                            self.fault = None;
                        }
                    }
                    Some(false) => {
                        self.fails += 1;
                        let since = *self.down_since.get_or_insert_with(Instant::now);
                        if self.fault.is_none() && self.fails >= DOWN_POLLS && since.elapsed() >= DOWN_GRACE {
                            self.fault = Some(if disabled { Fault::SwitchedOff } else { Fault::Stopped });
                        }
                    }
                    None => {}
                }
                Task::none()
            }
            Msg::MenuTick => {
                if !self.menu_tried {
                    self.menu_tried = true;
                    self.menu = menu::Bar::new(self.intel_note.is_some());
                    if let Some(bar) = &self.menu {
                        bar.set_lan(self.mode == Some(Mode::Local), self.lan.as_deref());
                    }
                }
                let actions = self.menu.as_ref().map(menu::Bar::poll).unwrap_or_default();
                let tasks: Vec<_> = actions.into_iter().map(|a| self.menu_action(a)).collect();
                Task::batch(tasks)
            }
            Msg::Removed(Ok(())) => {
                menu::info(menu::REMOVED);
                let _ = app.update(AppMsg::SignOut);
                iced::exit()
            }
            Msg::Removed(Err(e)) => {
                menu::warn(&format!("Tapedeck couldn't remove its server: {e}"));
                Task::none()
            }
        }
    }

    fn menu_action(&mut self, a: menu::Action) -> Task<Msg> {
        let local = self.mode == Some(Mode::Local);
        match a {
            menu::Action::IntelNote => {
                menu::warn(self.intel_note.unwrap_or(local::INTEL_NOTE));
                Task::none()
            }
            menu::Action::ShowLog if local => self.update_self(Msg::ShowLog),
            menu::Action::Restart if local => self.update_self(Msg::RestartServer),
            menu::Action::Remove if local => match menu::confirm_remove() {
                None => Task::none(),
                Some(delete_data) => {
                    let p = self.p.clone();
                    blocking(move || local::uninstall(&p, delete_data).map_err(|e| e.to_string()))
                        .map(|r| Msg::Removed(r.unwrap_or_else(|| Err("a background task stopped".into()))))
                }
            },
            _ => {
                menu::info(menu::NOTHING_HERE);
                Task::none()
            }
        }
    }

    /// Messages that never touch the player.
    fn update_self(&mut self, m: Msg) -> Task<Msg> {
        Task::done(m)
    }

    pub fn subscription(&self) -> Subscription<Msg> {
        let menu = iced::time::every(Duration::from_millis(250)).map(|_| Msg::MenuTick);
        if self.dev {
            return menu;
        }
        Subscription::batch([menu, iced::time::every(Duration::from_secs(5)).map(|_| Msg::Poll)])
    }
}

// ---------------------------------------------------------------- views

type El<'a> = Element<'a, Msg>;

fn t<'a>(s: impl text::IntoFragment<'a>, ty: Type, color: Color) -> text::Text<'a> {
    text(s).size(ty.size).line_height(text::LineHeight::Absolute(ty.line.into())).font(ty.font).color(color)
}

fn ico<'a>(cp: char, size: f32, color: Color) -> text::Text<'a> {
    text(cp.to_string()).font(th::ICONS).size(size).color(color).center().width(size).height(size)
}

fn pill<'a>(label: &'a str, primary: bool, on: Msg) -> El<'a> {
    let ink = if primary { th::INVERSE } else { th::TEXT };
    button(container(t(label, th::BUTTON, ink)).center_y(th::BUTTON_H))
        .padding([0.0, 16.0])
        .height(th::BUTTON_H)
        .style(move |_, status| {
            let bg = match (primary, status) {
                (true, _) => th::TEXT,
                (false, button::Status::Hovered | button::Status::Pressed) => th::FILL_3,
                (false, _) => th::FILL_2,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: ink,
                border: th::radius(th::R_PILL),
                ..Default::default()
            }
        })
        .on_press(on)
        .into()
}

fn card<'a>(body: impl Into<El<'a>>, width: f32) -> El<'a> {
    container(body)
        .padding(26)
        .width(width)
        .style(move |_| container::Style {
            background: Some(th::PANEL.into()),
            border: th::border(th::LINE, th::R_PANEL),
            ..Default::default()
        })
        .into()
}




fn backdrop<'a>(body: El<'a>) -> El<'a> {
    container(body)
        .center(Length::Fill)
        .style(|_| container::Style { background: Some(th::window(th::FALLBACK_A, th::FALLBACK_B)), ..Default::default() })
        .into()
}

fn offline_banner<'a>() -> El<'a> {
    let b = container(row![ico(th::icon::WARNING, 16.0, th::WARN), t(OFFLINE, th::BODY_SM, th::TEXT)].spacing(th::S8))
        .padding([10.0, 16.0])
        .style(|_| container::Style {
            background: Some(th::SOLID_2.into()),
            border: th::border(th::fade(th::WARN, 0.5), th::R_PILL),
            ..Default::default()
        });
    container(b).center_x(Length::Fill).padding(Padding { top: 18.0, ..Padding::ZERO }).into()
}

/// The Intel Mac security note, shown under the setup title so it is visible without scrolling.
fn intel_note_box<'a>(note: Option<&'static str>) -> Option<El<'a>> {
    let note = note?;
    let body = row![ico(th::icon::WARNING, 16.0, th::WARN), t(note, th::SECONDARY, th::TEXT).width(Length::Fill)].spacing(th::S8);
    Some(
        container(body)
            .padding([10.0, 12.0])
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(th::FILL_1.into()),
                border: th::border(th::fade(th::WARN, 0.5), th::R_BOX),
                ..Default::default()
            })
            .into(),
    )
}

fn fault_body<'a>(f: &'a Fault, in_setup: bool) -> El<'a> {
    let (msg, log, buttons): (&str, bool, Vec<El<'a>>) = match f {
        Fault::PortBusy => (PORT_BUSY, false, vec![pill(TRY_AGAIN, true, Msg::TryAgain)]),
        Fault::SwitchedOff => (SWITCHED_OFF, false, vec![pill(TRY_AGAIN, true, Msg::TryAgain)]),
        Fault::Stopped => {
            (STOPPED, true, vec![pill(RESTART_SERVER, true, Msg::RestartServer), pill(SHOW_LOG, false, Msg::ShowLog)])
        }
        Fault::UpgradeFailed => {
            (UPGRADE_FAILED, true, vec![pill("OK", true, Msg::DismissFault), pill(SHOW_LOG, false, Msg::ShowLog)])
        }
        Fault::Failed(e) => {
            let again = if in_setup { Msg::TryAgain } else { Msg::DismissFault };
            (e.as_str(), true, vec![pill(TRY_AGAIN, true, again), pill(SHOW_LOG, false, Msg::ShowLog)])
        }
    };
    let head = row![ico(th::icon::WARNING, 20.0, th::WARN), t(msg, th::BODY, th::TEXT).width(Length::Fill)].spacing(th::S12);
    let mut c = column![head].spacing(th::S16);
    if log {
        c = c.push(t(LOG_LINE, th::SECONDARY_SM, th::TEXT_3).font(th::MONO));
    }
    c.push(row(buttons).spacing(th::S8)).into()
}

/// `~/Music/Tapedeck` for a folder in the home folder.
fn tilde(home: &Path, dir: &Path) -> String {
    match dir.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => dir.display().to_string(),
    }
}

impl Setup {
    /// Onboarding step 1 (direction 2): the cover wall, "Get started" (this Mac runs Tapedeck), and quiet choices for
    /// the music folder and for using a server on another computer.
    fn welcome_view<'a>(&'a self, c: &'a Choice) -> El<'a> {
        let folder: El<'a> = match &c.existing {
            Some(lib) => t(format!("{USING_FOLDER} {}", tilde(&self.home, lib)), th::SECONDARY, th::TEXT_2).into(),
            None => row![
                t(format!("{MUSIC_FOLDER} {}", tilde(&self.home, &c.folder)), th::SECONDARY, th::TEXT_2),
                ob::quiet(CHANGE_FOLDER, false, Msg::ChangeFolder),
            ]
            .spacing(th::S8)
            .into(),
        };
        let mut extra = column![folder].spacing(th::S8);
        if c.folder_error {
            extra = extra.push(t(PROTECTED, th::SECONDARY, th::DANGER));
        }
        extra = extra.push(ob::quiet(USE_SERVER, false, Msg::ConnectRemote));
        if let Some(n) = intel_note_box(self.intel_note) {
            extra = extra.push(n);
        }
        if let Some(f) = &self.fault {
            extra = extra.push(fault_body(f, false));
        }
        let tiles = self
            .covers
            .iter()
            .map(|h| {
                image(h.clone())
                    .width(th::WALL_TILE)
                    .height(th::WALL_TILE)
                    .content_fit(iced::ContentFit::Cover)
                    .border_radius(th::R_SHELF_COVER)
                    .into()
            })
            .collect();
        ob::welcome(tiles, Some(Msg::Continue), Some(extra.into()))
    }

    /// The server line on the account step: lane B's unpack percentage, then starting, signing in, ready.
    fn server_line(&self) -> El<'_> {
        let (label, stage, frac, done) = match &self.stage {
            Stage::Working(Step::Unpacking) => match self.unpack.as_ref().map(|u| u.progress()) {
                Some(Progress::Unpacking(pct)) => (format!("{GETTING_READY} {pct}%"), "1 of 3", 0.6 * pct as f32 / 100.0, false),
                Some(Progress::Checking) => (GETTING_READY.to_owned(), "1 of 3", 0.65, false),
                _ => (GETTING_READY.to_owned(), "1 of 3", 0.1, false),
            },
            Stage::Working(Step::Starting) => (STEP_START.to_owned(), "2 of 3", 0.8, false),
            Stage::Working(Step::SigningIn) => (STEP_SIGN_IN.to_owned(), "3 of 3", 0.95, false),
            _ => (READY.to_owned(), "3 of 3", 1.0, true),
        };
        ob::progress_line(label, stage, frac, done)
    }

    /// Onboarding step 2 (direction 1): the username and password, typed while the server starts.
    fn account_view(&self) -> El<'_> {
        let f = &self.form;
        let locked = f.saving || f.queued;
        let field = |label: &'static str, value: &str, which: Field, secure: bool| -> El<'_> {
            let mut input = text_input("", value)
                .padding([th::FIELD_PAD_Y, th::S12])
                .size(th::BODY.size)
                .secure(secure)
                .on_submit(Msg::CreateAccount)
                .style(ob::field_style);
            if !locked {
                input = input.on_input(move |s| Msg::AccountField(which, s));
            }
            ob::labeled(label, input)
        };
        let mut content = column![
            field(USERNAME, &f.username, Field::Username, false),
            field(PASSWORD, &f.password, Field::Password, true),
            field(PASSWORD_AGAIN, &f.again, Field::Again, true),
        ]
        .spacing(th::S14);
        if let Some(e) = &f.error {
            content = content.push(t(e.as_str(), th::SECONDARY, th::DANGER));
        }
        let above = match &self.fault {
            Some(fault) => fault_body(fault, true),
            None => self.server_line(),
        };
        let label = if locked { CREATING } else { CREATE };
        let pane = ob::Pane {
            back: None,
            skip: None,
            title: ob::title(&[("Create your ", false), ("account", true)], th::PAGE_TITLE),
            sub: ACCOUNT_SUB,
            content: content.into(),
            above: Some(above),
            cta: ob::primary(label, (!locked).then_some(Msg::CreateAccount), Length::Fill, th::BUTTON_LG_H),
            step: self.welcomed.then_some(OnboardStep::Account),
        };
        ob::two_pane(pane, ob::account_art(&f.username))
    }

    /// "Unpacking Tapedeck… 42%" while tar reads the archive, then "Checking Tapedeck…" during the import check.
    fn unpack_label(&self) -> String {
        match self.unpack.as_ref().map(|u| u.progress()) {
            Some(Progress::Unpacking(pct)) => format!("{STEP_UNPACK} {pct}%"),
            Some(Progress::Checking) => STEP_CHECK.to_owned(),
            Some(Progress::Done) | None => STEP_UNPACK.to_owned(),
        }
    }

    fn working_view(&self, step: Step) -> El<'_> {
        let line = |s: Step, label: String| -> El<'_> {
            let order = |x: Step| x as u8;
            let (glyph, color) = if order(s) < order(step) {
                (th::icon::CHECK_CIRCLE, th::ACCENT)
            } else if s == step {
                (th::icon::REFRESH, if self.fault.is_some() { th::DANGER } else { th::ACCENT })
            } else {
                (th::icon::NOTE, th::TEXT_3)
            };
            let ink = if order(s) <= order(step) { th::TEXT } else { th::TEXT_3 };
            row![ico(glyph, 16.0, color), t(label, th::BODY, ink)].spacing(th::S12).into()
        };
        let mut body = column![row![ico(th::icon::VINYL, 26.0, th::ACCENT), t(TITLE, th::PAGE_TITLE, th::TEXT)].spacing(th::S12)]
            .push(intel_note_box(self.intel_note))
            .push(column![
                line(Step::Unpacking, self.unpack_label()),
                line(Step::Starting, STEP_START.to_owned()),
                line(Step::SigningIn, STEP_SIGN_IN.to_owned())
            ]
                .spacing(th::S12))
        .spacing(th::S20);
        if let Some(f) = &self.fault {
            body = body.push(fault_body(f, true));
        }
        card(body, 520.0)
    }

    fn ready_card(&self) -> El<'_> {
        let lan: El<'_> = match &self.lan {
            Some(a) => column![t(PHONES, th::SECONDARY, th::TEXT_2), t(a.as_str(), th::TITLE, th::ACCENT).font(th::MONO)]
                .push(self.username.as_deref().map(|u| t(format!("and sign in as {u}"), th::SECONDARY, th::TEXT_2)))
                .spacing(th::S2)
                .into(),
            None => t(NO_LAN, th::SECONDARY, th::TEXT_2).into(),
        };
        let body = row![
            ico(th::icon::CHECK_CIRCLE, 20.0, th::ACCENT),
            column![t(READY, th::TITLE, th::TEXT), lan].spacing(th::S4).width(Length::Fill),
            pill("Got it", false, Msg::DismissReady),
        ]
        .spacing(th::S12)
        .align_y(iced::Center);
        let c = container(body).padding(th::S16).width(460).style(|_| container::Style {
            background: Some(th::SOLID.into()),
            border: th::border(th::LINE_2, th::R_BOX),
            ..Default::default()
        });
        container(c).align_bottom(Length::Fill).center_x(Length::Fill).padding(Padding { bottom: 96.0, ..Padding::ZERO }).into()
    }
}

/// The whole window: the setup screens while setup runs, otherwise the player with any overlay on top.
pub fn frame<'a, M: 'a>(s: &'a Setup, player: Element<'a, M>, wrap: fn(Msg) -> M) -> Element<'a, M> {
    let screen: Option<El<'a>> = match &s.stage {
        Stage::Off => None,
        Stage::Choose(c) => Some(s.welcome_view(c)),
        // A first run fills in its account while the server starts; other launches show the short working card.
        Stage::Working(_) if s.welcomed => Some(s.account_view()),
        Stage::Working(step) => Some(backdrop(s.working_view(*step))),
        Stage::Account => Some(s.account_view()),
    };
    let mut layers = match screen {
        Some(sc) => stack![sc.map(wrap)],
        None => {
            let mut l = stack![player];
            if let Some(f) = &s.fault {
                let scrim = container(card(fault_body(f, false), 520.0))
                    .center(Length::Fill)
                    .style(|_| container::Style { background: Some(th::SCRIM.into()), ..Default::default() });
                l = l.push(El::from(scrim).map(wrap));
            } else if s.ready {
                l = l.push(s.ready_card().map(wrap));
            }
            l
        }
    };
    if s.offline {
        layers = layers.push(offline_banner().map(wrap));
    }
    layers.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_folders_are_refused() {
        let home = Path::new("/Users/jane");
        for bad in ["Desktop/m", "Documents/Music", "Downloads", "Library/Mobile Documents/com~apple~CloudDocs/m"] {
            assert!(protected(home, &home.join(bad)), "{bad} should be refused");
        }
        assert!(protected(home, Path::new("/Volumes/USB/music")));
        assert!(!protected(home, &home.join("Music/Tapedeck")));
        assert!(!protected(home, &home.join("Tapedeck Music")));
    }

    #[test]
    fn account_form_needs_a_username_and_the_same_password_twice() {
        let form = |u: &str, p: &str, a: &str| AccountForm { username: u.into(), password: p.into(), again: a.into(), ..Default::default() };
        assert_eq!(form("  ", "secret1", "secret1").check(), Err(NO_USERNAME));
        assert_eq!(form("ak", "", "").check(), Err(NO_PASSWORD));
        assert_eq!(form("ak", "secret1", "secret2").check(), Err(MISMATCH));
        assert_eq!(form(" AK ", "secret1", "secret1").check(), Ok(("ak".to_owned(), "secret1".to_owned())));
    }

    /// A temporary home, and a `Contents/Resources` holding a tiny runtime for this CPU whose `bin/python3`
    /// passes the import check. Nothing here touches launchd or the real home.
    fn fake_bundle(name: &str) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("tapedeck-setup-test-{}-{name}", std::process::id()));
        let (home, res, src) = (base.join("home"), base.join("Resources"), base.join("runtime"));
        for d in [&home, &res, &src.join("bin")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let py = src.join("bin/python3");
        std::fs::write(&py, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&py, std::fs::Permissions::from_mode(0o755)).unwrap();
        let json = r#"{"version":"0.1.0","build":"t1","arch":"test"}"#;
        std::fs::write(src.join("RUNTIME.json"), json).unwrap();
        let (archive, meta) = local::runtime_files(&res, std::env::consts::ARCH).unwrap();
        let ok = std::process::Command::new("/usr/bin/tar").arg("-cJf").arg(&archive).arg("-C").arg(&src).arg(".").status();
        assert!(ok.unwrap().success());
        std::fs::write(meta, json).unwrap();
        (home, res)
    }

    /// The tester's "slow to load": the runtime used to unpack only after Continue. It now unpacks while the
    /// first screen shows, and nothing is switched or started until the person continues.
    #[test]
    fn first_run_unpacks_while_the_choose_screen_shows() {
        let (home, res) = fake_bundle("boot");
        let (s, _) = Setup::boot_at(home.clone(), Some(res), false, false);
        assert!(matches!(s.stage, Stage::Choose(_)), "the first screen is up");
        let u = s.unpack.clone().expect("the unpack starts when the app opens, before Continue");
        let staged = u.wait().unwrap();
        assert_eq!(u.progress(), Progress::Done);
        assert!(staged.dir.join("bin/python3").is_file() && staged.dir.join("RUNTIME.json").is_file());
        let p = local::paths(&home);
        assert_eq!(local::current_build(&p), None, "nothing is switched before Continue");
        assert!(!p.plist.exists() && local::read_mode(&p).is_none(), "no agent and no mode before Continue");
    }

    #[test]
    fn no_unpack_without_a_first_run_screen() {
        let (home, res) = fake_bundle("no-boot");
        for (dev, signed_in) in [(true, false), (false, true)] {
            let (s, _) = Setup::boot_at(home.clone(), Some(res.clone()), dev, signed_in);
            assert!(s.unpack.is_none(), "dev={dev} signed_in={signed_in}");
        }
        local::write_mode(&local::paths(&home), Mode::Remote).unwrap();
        let (s, _) = Setup::boot_at(home.clone(), Some(res), false, false);
        assert!(s.unpack.is_none(), "remote mode");
        let (s, _) = Setup::boot_at(home, None, false, false);
        assert!(s.unpack.is_none(), "no bundle (cargo run)");
    }

    /// A person who quit on the first screen gets the finished unpack back instead of a second tar.
    #[test]
    fn a_finished_unpack_is_reused_and_can_be_discarded() {
        let (home, res) = fake_bundle("reuse");
        let p = local::paths(&home);
        let first = Unpack::start(res.clone(), p.clone(), std::env::consts::ARCH).wait().unwrap();
        std::fs::write(first.dir.join("marker"), "").unwrap();
        let again = local::stage_runtime(&res, &p, std::env::consts::ARCH, &Default::default()).unwrap();
        assert_eq!(again, first);
        assert!(again.dir.join("marker").exists(), "reused, not unpacked again");
        local::discard_staged(&again).unwrap();
        assert!(!again.dir.exists());
    }

    fn test_app() -> App {
        let session = Session { base: "http://127.0.0.1:9".into(), token: "t".into() };
        App::new("http://127.0.0.1:9", Box::new(crate::EnvSession(session)), Box::new(crate::NoAudio("test".into()))).0
    }

    /// A first run (it began on the welcome) goes from sign-in to the onboarding's taste step, and writes the
    /// marker; the next launch of the same install shows no welcome and no onboarding.
    #[test]
    fn onboarding_opens_once_after_a_first_run_and_never_for_an_existing_install() {
        let (home, res) = fake_bundle("onboard");
        let p = local::paths(&home);
        let (mut s, _) = Setup::boot_at(home.clone(), Some(res.clone()), false, false);
        assert!(s.welcomed && s.covers_window(), "a first run opens on the welcome, in the onboarding window");
        assert_eq!(s.covers.len(), WELCOME_COVERS.len(), "every bundled cover decodes");
        std::fs::create_dir_all(p.env.parent().unwrap()).unwrap();
        std::fs::write(&p.env, "TAPEDECK_OWNER_TOKEN=owner-token-0123456789\n").unwrap();
        local::write_mode(&p, Mode::Local).unwrap();
        s.stage = Stage::Working(Step::SigningIn);
        let mut app = test_app();
        let _ = s.update(Msg::LoginChecked(Ok(Some("rowan".into()))), &mut app);
        assert_eq!(app.onboarding_step(), Some(OnboardStep::Taste));
        assert!(onboarded_marker(&p).exists() && tour_marker(&p).exists());
        assert!(!s.ready, "no ready card: the onboarding covers it");
        assert!(!s.covers_window(), "the setup's own screens are done; the player's onboarding has the window");

        let (again, _) = Setup::boot_at(home, Some(res), false, true);
        assert!(!again.welcomed && !again.covers_window(), "an existing install is never sent through it");
    }

    /// A first run that quit after "Get started" picks the onboarding up again; an install that never started one
    /// (an existing user) is not sent through it.
    #[test]
    fn a_quit_first_run_resumes_and_an_existing_install_does_not_start() {
        let (home, _) = fake_bundle("resume");
        let p = local::paths(&home);
        local::write_mode(&p, Mode::Local).unwrap();
        let (existing, _) = Setup::boot_at(home.clone(), None, false, true);
        assert!(!existing.welcomed, "an existing install");
        std::fs::create_dir_all(&p.support).unwrap();
        std::fs::write(pending_marker(&p), "").unwrap();
        let (resumed, _) = Setup::boot_at(home.clone(), None, false, true);
        assert!(resumed.welcomed, "quit between Get started and the taste step");
        std::fs::write(onboarded_marker(&p), "").unwrap();
        let (done, _) = Setup::boot_at(home, None, false, true);
        assert!(!done.welcomed, "already onboarded");
    }

    /// Create Account pressed while the server still starts is kept, and sent once the server answers.
    #[test]
    fn create_account_waits_for_the_server() {
        let (home, _) = fake_bundle("queued");
        let (mut s, _) = Setup::boot_at(home, None, false, false);
        let mut app = test_app();
        s.stage = Stage::Working(Step::Starting);
        for (f, v) in [(Field::Username, "rowan"), (Field::Password, "secret1"), (Field::Again, "secret1")] {
            let _ = s.update(Msg::AccountField(f, v.into()), &mut app);
        }
        let _ = s.update(Msg::CreateAccount, &mut app);
        assert!(s.form.queued && !s.form.saving);
        let _ = s.update(Msg::LoginChecked(Ok(None)), &mut app);
        assert!(matches!(s.stage, Stage::Account));
        assert!(!s.form.queued && s.form.saving, "sent once the server answered");
    }

}
