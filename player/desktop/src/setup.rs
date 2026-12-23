//! First run ("Use this Mac" / "Use this computer" or "Connect to a server"), local server start-up and upgrade, and the
//! failure screens F2–F9 from the one-click DMG plan. The player (UI crate) is unchanged: when setup is
//! done this sends it `Message::LoginDone` with the local owner token.
use crate::anywhere::{self as aw, Fix, Line, Outcome, Snapshot, Step as AwStep};
use crate::awake;
use crate::local::{self, LocalError, Mode, Paths, PortState, Progress, Unpack};
use crate::menu;
use iced::widget::{Space, button, column, container, image, row, stack, text, text_input, toggler};
use iced::{Background, Color, Element, Length, Padding, Subscription, Task};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tapedeck_ui::onboard::{self as ob, Step as OnboardStep};
use tapedeck_ui::theme::{self as th, Type};
use tapedeck_ui::{App, Message as AppMsg, Route, SessionStore};

const TITLE: &str = "Welcome to Tapedeck";
/// Written once the owner has a username and password; the warm fast path needs it, so quitting on
/// "Create your account" asks again on the next launch.
pub(crate) const ACCOUNT_OK: &str = "account-ok";

fn mark_account_ok(p: &local::Paths) {
    let _ = std::fs::create_dir_all(&p.support);
    let _ = std::fs::write(p.support.join(ACCOUNT_OK), b"");
}
const CONTINUE: &str = "Continue";
const CHANGE_FOLDER: &str = "Change Folder…";
const STEP_UNPACK: &str = "Unpacking Tapedeck…";
const STEP_CHECK: &str = "Checking Tapedeck…";
const STEP_START: &str = "Starting the server…";
const STEP_SIGN_IN: &str = "Signing you in…";
const USING_FOLDER: &str = "Using your music folder:";
const OFFLINE: &str = "You're offline. Tapedeck needs the internet to search and play. It will reconnect by itself.";
const PORT_BUSY: &str = "Other apps are using every port Tapedeck can use (4540 to 4560), so it can't start its server. Quit one of them, then click Try Again.";
const STOPPED: &str = "Tapedeck's server stopped and didn't restart.";
const SWITCHED_OFF: &str = match local::Os::CURRENT {
    local::Os::Mac => "Tapedeck's background server is turned off in System Settings → General → Login Items. Turn Tapedeck on there, then click Try Again.",
    local::Os::Windows => "Tapedeck's background server is turned off in Task Scheduler. Open Task Scheduler, enable the task \"Tapedeck Server\", then click Try Again.",
    local::Os::Linux => "Tapedeck's background server is masked in systemd. Run `systemctl --user unmask tapedeck-server`, then click Try Again.",
};
const UPGRADE_FAILED: &str =
    "The update couldn't start Tapedeck's server. Tapedeck is still running the previous version.";
const PROTECTED: &str =
    "Tapedeck can't save music there while it runs in the background. Pick a folder in Music or your home folder.";
const LOG_LINE: &str = match local::Os::CURRENT {
    local::Os::Mac => "Log: ~/Library/Logs/Tapedeck/server.log",
    local::Os::Windows => "Log: %LOCALAPPDATA%\\Tapedeck\\Logs\\server.log",
    local::Os::Linux => "Log: ~/.local/state/tapedeck-app/server.log",
};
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
const OWN_SERVER_LOGIN: &str = "This computer already runs a Tapedeck server, and the app uses that one. What you just typed was not saved: \
on your phone, sign in with the username and password that server has.";
const LOGIN_UNKNOWN: &str = "Your username and password were not saved. Tapedeck asks for them again the next time you open it.";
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
const ANYWHERE_BTN: &str = "Listen Anywhere";
const ANYWHERE: &str = "Listen anywhere";
const ANYWHERE_WHY: &str = "Tapedeck runs on this Mac, not on our servers. That's why there are no ads and no Tapedeck account. \
To play it on your phone away from home (at work, in the car, on cellular), your phone needs a private line to this Mac. \
An app called Tailscale makes that line. You sign in to Tailscale, not to us.";
const ANYWHERE_REMOTE: &str =
    "Listen Anywhere works when Tapedeck's server runs on this Mac. This Mac uses a server on another computer, so set it up there.";
const INTERNAL: &str = "Something went wrong while talking to Tailscale. Try again.";
const STEP_TITLES: [&str; 4] = ["Get Tailscale on this Mac", "Sign in to Tailscale", "Turn on your secure address", "Connect your phone"];
const INSTALL_BODY: &str = "Download Tailscale, open the file and follow its steps. This page moves on by itself once it's installed.";
const SIGN_IN_BODY: &str = "Open Tailscale and sign in. Remember which account you use: your phone signs in with the same one.";
const TURN_ON_BODY: &str = "Tailscale is installed but switched off.";
const SECURE_BODY: &str = "This gives Tapedeck a private https:// address. Only devices signed in to your Tailscale can open it.";
const HTTPS_BODY: &str = "Tailscale needs one setting on first: HTTPS certificates. Click the button, then click Enable HTTPS on the page that opens. \
This page carries on by itself when you're done.";
const PHONE_STEPS: [&str; 3] = [
    "Install Tailscale on your phone (App Store or Google Play).",
    "Sign in with the same account you used on this Mac.",
    "Point your phone's camera at this code and open the link.",
];
const WAITING: &str = "Waiting for your phone…";
const CONNECTED_TIP: &str = "Tapedeck now plays on your phone wherever you are. Tip: in Safari, tap Share › Add to Home Screen \
so Tapedeck opens like an app.";
const FUNNEL_TITLE: &str = "Listen without the Tailscale app";
const FUNNEL_BODY: &str = "For a phone that can't install Tailscale. Your address opens from anywhere on the internet, \
still behind your Tapedeck username and password. Leave it off if you don't need it.";
const FUNNEL_FIRST: &str = "Tailscale will ask you to allow this for your account the first time.";
const OFF_BODY: &str = "Stop sharing Tapedeck over Tailscale. Your phone then only works at home again.";
const FUNNEL_ASK: &str = "Anyone who finds the address can see the sign-in page and try passwords. Tapedeck slows down \
wrong guesses, but a strong password matters now. Make it public?";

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
    /// What was typed on "Create your account" was not saved, and why; shown once setup has signed in.
    AccountNotSaved(String),
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct Prepared {
    /// A hand-made tapedeck server already answers on 4540 with our env token (F4): no agent of ours.
    reused: bool,
    /// The build `current` pointed at before this run switched it (only set when the switch happened).
    previous: Option<String>,
    /// The new runtime didn't unpack, failed its import check or never answered; the previous one is still in place (F8).
    upgrade_failed: bool,
}

// The player's messages pass through here on every tick; boxing them would allocate for each one.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
// The player's own message is the big one; setup only passes it through, once per message, so boxing gains nothing.
#[allow(clippy::large_enum_variant)]
pub enum Msg {
    App(AppMsg),
    ChangeFolder,
    Continue,
    /// The welcome's "Use a Tapedeck server on another computer instead".
    ConnectRemote,
    /// The way back from there: the sign-in form's "Set up Tapedeck on this computer instead".
    SetUpHere,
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
    /// `power`: read only when the panel is open or once a minute (`pmset` is a process launch).
    Polled { healthy: Option<bool>, online: bool, disabled: bool, lan: Option<String>, devices: Option<u32>, power: Option<awake::Power> },
    MenuTick,
    /// The setup card's "Keep my music on" switch (saved on Continue).
    KeepOnToggle(bool),
    KeepOnContinue,
    /// The same switch in the "Keep My Music On…" panel (saved at once).
    SetKeepOn(bool),
    ClosePanel,
    OpenSettings,
    PowerRead(awake::Power),
    /// A native macOS menu-bar item was chosen (muda).
    #[cfg(target_os = "macos")]
    MenuEvent(muda::MenuId),
    /// macOS said it will sleep (`true`) or has woken / won't sleep after all (`false`).
    SleepChanged,
    /// Answer from the non-blocking "Remove Tapedeck Server…" confirmation dialog.
    RemoveConfirmed(Option<bool>),
    Removed(Result<(), String>),
    /// "Check for Updates…" was clicked; `main.rs` hands it to the updater.
    CheckUpdates,
    /// Listen anywhere: open the guide or the connection check.
    AnywhereOpen(View),
    AnywhereClose,
    AnywhereTick,
    /// A snapshot and the command generation it was taken in (older ones are dropped).
    AnywhereGot(u64, Box<Snapshot>),
    AnywhereFix(Fix),
    AnywhereOpenLink,
    AnywhereFunnel(bool),
    AnywhereFunnelConfirm(bool),
    AnywhereOff,
    AnywhereDone(Outcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Guide,
    Check,
}

/// The "Listen anywhere" overlay while it is open.
#[derive(Default)]
struct Anywhere {
    view: Option<View>,
    snap: Option<Snapshot>,
    gathering: bool,
    /// A Tailscale command is running; the label says which.
    busy: Option<&'static str>,
    /// A link Tailscale printed and is waiting on (turn on HTTPS or Funnel).
    link: Option<String>,
    error: Option<String>,
    /// Asking "make it public?" before Funnel goes on.
    ask_funnel: bool,
    qr: Option<(String, image::Handle)>,
    /// The last secure-address command was the public one (Funnel).
    last_public: bool,
    /// After the person turns on HTTPS, finish by ourselves, once per link.
    auto_resume: bool,
    /// Bumped when a Tailscale command finishes, so a look taken before it can't overwrite the new state.
    generation: u64,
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
    fn touched(&self) -> bool {
        !(self.username.is_empty() && self.password.is_empty() && self.again.is_empty())
    }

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
    /// "Keep my music on": the why and the switch (on by default), once, before the first sign-in.
    KeepOn(bool),
}

pub struct Setup {
    p: Paths,
    home: PathBuf,
    /// `Contents/Resources` when the app runs from a bundle (it holds the runtime archives).
    res: Option<PathBuf>,
    /// Reads the session a person signed in with. In tests there is none: they don't open the real one.
    saved: fn() -> Option<tapedeck_ui::Session>,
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
    /// "Remove Tapedeck Server…" confirmation dialog is open.
    confirming_remove: bool,
    /// "Remove Tapedeck Server…" is running.
    removing: bool,
    /// "Restart Server" is running.
    restarting: bool,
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
    /// Dev harness `TAPEDECK_ONBOARD=1|2`: the setup's onboarding screens shown for a look, with nothing behind them.
    preview: bool,
    /// "Keep my music on": `None` until the person answers (in setup, or the first launch after this update).
    keep_on: Option<bool>,
    /// Held while `awake::want(..)`; released when it turns off, and with the process on quit.
    awake: awake::Assertion,
    /// The last health check of this Mac's server.
    serving: Option<bool>,
    devices: Option<u32>,
    power: awake::Power,
    /// The "Keep My Music On…" panel (menu) is open.
    panel: bool,
    /// What the menu's status row says now (it is only set when it changes).
    status: String,
    /// The last attempt to hold the assertion failed (it is logged once, then retried quietly on each poll).
    awake_failed: bool,
    /// Polls so far; the power source is read on every 4th (about once a minute) unless the panel is open.
    polls: u32,
    /// Dev harness (`TAPEDECK_KEEP_ON`): treat this server (port, owner token) as this Mac's own.
    dev_server: Option<(u16, String)>,
    /// Dev harness (`TAPEDECK_POWER`): this power source instead of `pmset`'s.
    fake_power: Option<awake::Power>,
    anywhere: Anywhere,
    /// Dev harness: the server port and token it was handed (`TAPEDECK_URL`, `TAPEDECK_TOKEN`).
    dev_target: Option<(u16, String)>,
}

/// Run blocking work (launchctl, tar, sockets) on its own thread, never on the UI thread.
pub(crate) fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Task<Option<T>> {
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

/// The app's resources, when it runs from a package: `Contents/Resources` of the macOS bundle, or `resources/`
/// next to the executable in the Linux tarball and the Windows zip.
fn bundle_resources() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let res = if cfg!(target_os = "macos") { exe.parent()?.parent()?.join("Resources") } else { exe.parent()?.join("resources") };
    local::runtime_files(&res, std::env::consts::ARCH).is_some_and(|(_, meta)| meta.is_file()).then_some(res)
}

#[cfg(target_os = "macos")]
fn is_local_volume(dir: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) else { return true };
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid path string and `st` a properly sized out-buffer.
    if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
        return true; // not created yet: judged by its path alone
    }
    st.f_flags & (libc::MNT_LOCAL as u32) != 0
}

/// F9: folders a background job can't use without a consent prompt it cannot show. Only macOS asks for that
/// consent (TCC); Linux and Windows let the user's own service write anywhere the user can.
#[cfg(not(target_os = "macos"))]
pub fn protected(_: &Path, _: &Path) -> bool {
    false
}

/// F9: folders a background job can't use without a consent prompt it cannot show.
#[cfg(target_os = "macos")]
pub fn protected(home: &Path, dir: &Path) -> bool {
    let d = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let h = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let under_home = ["Desktop", "Documents", "Downloads", "Library/Mobile Documents", "Library/CloudStorage"];
    under_home.iter().any(|s| d.starts_with(h.join(s)) || dir.starts_with(home.join(s)))
        || d.starts_with("/Volumes")
        || d.starts_with("/Network")
        || !is_local_volume(&d)
}

/// Shows the log in Finder or Explorer (selected), or opens its folder (Linux file managers can't select a file).
fn show_in_finder(log: &Path) {
    let dir = log.parent().filter(|d| d.exists());
    let mut c = match local::Os::CURRENT {
        local::Os::Mac => std::process::Command::new("/usr/bin/open"),
        local::Os::Windows => std::process::Command::new("explorer"),
        local::Os::Linux => std::process::Command::new("xdg-open"),
    };
    match (local::Os::CURRENT, log.exists(), dir) {
        (local::Os::Mac, true, _) => c.arg("-R").arg(log),
        // explorer reads `/select,"<path>"` itself; Rust's quoting of the whole argument would make it ignore it.
        #[cfg(windows)]
        (local::Os::Windows, true, _) => std::os::windows::process::CommandExt::raw_arg(&mut c, format!("/select,\"{}\"", log.display())),
        (_, _, Some(dir)) => c.arg(dir),
        _ => return,
    };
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

/// Written while the app uses a server the person runs themselves (F4), so the next launch waits for that one to answer
/// before it installs ours.
fn own_server_marker(p: &Paths) -> PathBuf {
    p.support.join("own-server")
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
    let env_text = local::read_env(&p).map_err(fail)?;
    let saved = env_text.as_deref().and_then(|t| local::library_of(t, &home));
    let lib = library.or_else(|| saved.clone()).unwrap_or_else(|| home.join("Music/Tapedeck"));
    let mut port = local::port(&p);
    // The person's own server may still be starting: the app reopened at login, or the server is being upgraded.
    if own_server_marker(&p).exists() {
        let _ = local::wait_healthy(port, HEALTH_BUDGET);
    }
    let (was, mut moved) = (port, false);
    match local::port_state(port) {
        PortState::Free => {}
        // Our service's own process has it. That the service is loaded is not enough: it stays loaded while it fails to
        // start every 10 s because someone else's server has the port.
        _ if local::managed_listener(port) => {}
        // Another program holds the port: move to the next free one instead of asking the user to quit it.
        PortState::Other => {
            port = local::free_port(local::port_state).ok_or(Fault::PortBusy)?;
            // On a first run nothing was ours yet, so an address that leads to that port isn't either.
            moved = local::read_mode(&p) == Some(Mode::Local);
        }
        PortState::Tapedeck => {
            local::bootout_and_wait(&p).map_err(fail)?;
            // F4: a hand-made server for the same env file: use it and install nothing.
            if local::hand_made(&p) {
                local::save_port(&p, port).map_err(|e| fail(e.into()))?;
                local::write_mode(&p, Mode::Local).map_err(|e| fail(e.into()))?;
                // Nothing of ours will run: stop the unpack instead of leaving its runtime staged.
                if let Some(u) = &unpack {
                    u.discard();
                }
                return Ok(Prepared { reused: true, ..Default::default() });
            }
            // An address that leads to this port stays: it may well be the other Tapedeck's.
            port = local::free_port(local::port_state).ok_or(Fault::PortBusy)?;
        }
    }
    local::save_port(&p, port).map_err(|e| fail(e.into()))?;
    if moved && let Some(cli) = aw::cli() {
        std::thread::spawn(move || aw::follow(&cli, was, port)); // Tailscale can take half a minute when it hangs
    }
    // A folder already in use may be on a drive that isn't connected now. Only downloads need it, and the server copes.
    if let Err(e) = std::fs::create_dir_all(&lib)
        && saved.as_ref() != Some(&lib)
    {
        return Err(fail(e.into()));
    }
    local::write_env(&p, &lib).map_err(fail)?;
    local::write_mode(&p, Mode::Local).map_err(|e| fail(e.into()))?;
    let installed = std::fs::read_to_string(local::runtime_dir(&p).join("RUNTIME.json")).ok();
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
        if let Some(u) = &unpack {
            u.discard();
        }
        return Ok(Prepared::default());
    }
    let previous = local::current_build(&p).filter(|_| installed.is_some());
    let staged = match unpack {
        Some(u) => u.wait(),
        None => local::stage_runtime(&res, &p, std::env::consts::ARCH, &Default::default(), &Default::default()),
    };
    match staged.and_then(|s| local::activate_runtime(&p, &s)) {
        Ok(()) => Ok(Prepared { previous, ..Default::default() }),
        // Whatever went wrong (a failed check, a full disk), the installed server is still the current one: go on with it.
        Err(e) if previous.is_some() && local::current_build(&p) == previous && local::runtime_dir(&p).is_dir() => {
            eprintln!("setup: the server stays on the previous version: {e}");
            Ok(Prepared { upgrade_failed: true, ..Default::default() })
        }
        Err(e) => Err(fail(e)),
    }
}

/// Tokens, agent, health, then the owner check that `sign_in` relies on: the token goes to 127.0.0.1:4540 only
/// when this user's process (our launchd job, when it runs) is the one listening; otherwise F3.
fn start(p: Paths, prep: Prepared) -> Result<Prepared, Fault> {
    let port = local::port(&p);
    let prep = start_server(&p, prep)?;
    let marker = own_server_marker(&p);
    if prep.reused {
        let _ = std::fs::write(marker, "");
        // A service of ours from an earlier launch would fight theirs over the port at the next login.
        if p.service.is_file()
            && let Err(e) = local::remove_service(&p)
        {
            eprintln!("setup: couldn't remove the unused service: {e}");
        }
    } else {
        let _ = std::fs::remove_file(marker);
    }
    if local::token_target_ok(port) { Ok(prep) } else { Err(Fault::PortBusy) }
}

/// Rolls back to the previous runtime when a fresh upgrade never answers (F8).
fn start_server(p: &Paths, mut prep: Prepared) -> Result<Prepared, Fault> {
    if prep.reused {
        return Ok(prep);
    }
    local::init_tokens(p).map_err(|e| Fault::Failed(e.to_string()))?;
    // Ok(true): the person's own server came back while the runtime unpacked (F4).
    let launch = || -> Result<bool, Fault> {
        let port = local::port(p);
        if local::healthy(port) && local::managed_listener(port) {
            return Ok(false);
        }
        match local::bootstrap(p) {
            Ok(()) => {}
            Err(LocalError::HandMade) => return Ok(true),
            Err(LocalError::Service { disabled: true, .. }) => return Err(Fault::SwitchedOff),
            Err(e) => return Err(if local::is_disabled() { Fault::SwitchedOff } else { Fault::Failed(e.to_string()) }),
        }
        local::wait_healthy(port, HEALTH_BUDGET)
            .map(|()| false)
            .map_err(|_| if local::is_disabled() { Fault::SwitchedOff } else { Fault::Stopped })
    };
    match launch() {
        Ok(reused) => {
            prep.reused = reused;
            Ok(prep)
        }
        Err(Fault::Stopped) if prep.previous.is_some() => {
            let prev = prep.previous.take().unwrap_or_default();
            // Stopped first: Windows can't move the folder of a running server.
            local::bootout_and_wait(p).map_err(|e| Fault::Failed(e.to_string()))?;
            local::point_current(p, &prev).map_err(|e| Fault::Failed(e.to_string()))?;
            prep.reused = launch()?;
            prep.upgrade_failed = true;
            Ok(prep)
        }
        Err(f) => Err(f),
    }
}

/// True when the local runtime needs no unpack/upgrade (dev build with no bundled runtime, or stamps match).
/// `res`: the running bundle's `Contents/Resources` (`bundle_resources`). After a self-update it is the new app's,
/// so a new runtime build fails this check and setup unpacks it.
fn runtime_up_to_date(p: &Paths, res: Option<&Path>) -> bool {
    let installed = std::fs::read_to_string(local::runtime_dir(p).join("RUNTIME.json")).ok();
    let Some(res) = res else {
        return installed.is_some();
    };
    let Some((_, meta)) = local::runtime_files(res, std::env::consts::ARCH) else {
        return false;
    };
    let Ok(bundled) = std::fs::read_to_string(meta) else {
        return false;
    };
    !local::needs_runtime_update(&bundled, installed.as_deref())
}

impl Setup {
    /// `dev`: TAPEDECK_TOKEN is set (dev path, no setup). `signed_in`: the player already has a session.
    pub fn boot(dev: bool, signed_in: bool) -> (Self, Task<Msg>) {
        let (mut s, task) = Self::boot_at(local::home(), bundle_resources(), dev, signed_in);
        s.saved = || crate::Keychain.load();
        (s, task)
    }

    /// `boot` for a given home folder and `Contents/Resources` (tests use a temporary home).
    fn boot_at(home: PathBuf, res: Option<PathBuf>, dev: bool, signed_in: bool) -> (Self, Task<Msg>) {
        let p = local::paths(&home);
        let mode = local::read_mode(&p);
        let mut s = Setup {
            p,
            home,
            res,
            saved: || None,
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
            confirming_remove: false,
            removing: false,
            restarting: false,
            intel_note: None,
            upgrade_failed: false,
            username: None,
            form: AccountForm::default(),
            welcomed: false,
            covers: Vec::new(),
            preview: false,
            keep_on: None,
            awake: awake::Assertion::default(),
            serving: None,
            devices: None,
            power: awake::Power::default(),
            panel: false,
            status: String::new(),
            polls: 0,
            awake_failed: false,
            dev_server: None,
            fake_power: None,
            anywhere: Anywhere::default(),
            dev_target: None,
        };
        s.refresh_intel_note();
        awake::watch_sleep();
        if dev {
            let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
            let port = env("TAPEDECK_URL").and_then(|u| u.rsplit(':').next()?.trim_end_matches('/').parse().ok());
            s.dev_target = port.zip(env("TAPEDECK_TOKEN"));
            return (s, Task::done(Msg::MenuTick));
        }
        // "Keep my music on" is a macOS power assertion; on Windows and Linux there is nothing to ask or hold.
        s.keep_on = if cfg!(target_os = "macos") { awake::read_choice(&s.p.support) } else { Some(false) };
        // A first run that quit between "Get started" and the taste step picks the onboarding up again.
        let resume = pending_marker(&s.p).exists() && !onboarded_marker(&s.p).exists();
        let task = match mode {
            // Fast-path warm launch: local server already verified & signed in and runtime matches the bundle. A first
            // run that quit before the onboarding's taste step goes the slow way, so the onboarding picks up again.
            Some(Mode::Local) if signed_in && runtime_up_to_date(&s.p, s.res.as_deref()) && s.p.support.join(ACCOUNT_OK).exists() && !resume => {
                Task::none()
            }
            Some(Mode::Local) => {
                s.welcomed = resume;
                s.run()
            }
            Some(Mode::Remote) => Task::none(),
            None if signed_in => Task::none(),
            None => {
                s.choose();
                Task::none()
            }
        };
        (s, Task::batch([task, Task::done(Msg::MenuTick), Task::done(Msg::Poll)]))
    }

    /// The first screen. Nothing is saved before "Get started".
    fn choose(&mut self) {
        let existing = std::fs::read_to_string(&self.p.env).ok().and_then(|t| local::library_of(&t, &self.home));
        self.mode = None;
        self.stage = Stage::Choose(Choice {
            local: true,
            folder: self.home.join("Music/Tapedeck"),
            existing,
            folder_error: false,
        });
        // First run: unpack while the person reads this screen (and maybe changes the folder).
        self.unpack = self.start_unpack();
        self.welcomed = true;
        self.covers = welcome_covers();
    }

    /// Decided by the unpacked runtime's RUNTIME.json and this CPU (`local::intel_note`).
    fn refresh_intel_note(&mut self) {
        let installed = std::fs::read_to_string(local::runtime_dir(&self.p).join("RUNTIME.json")).ok();
        self.intel_note = local::intel_note(installed.as_deref(), std::env::consts::ARCH);
    }

    /// Dev harness. `server`: (port, owner token) of a dev server to treat as this Mac's own, with "Keep my music
    /// on" switched on in memory (nothing is saved). `consent`: show the setup card. `panel`: open the panel.
    pub fn harness(&mut self, server: Option<(u16, String)>, consent: bool, panel: bool, power: Option<awake::Power>) -> Task<Msg> {
        self.fake_power = power;
        if let Some(p) = power {
            self.power = p;
        }
        self.panel = panel;
        if consent {
            self.stage = Stage::KeepOn(true);
        }
        if server.is_some() {
            self.dev_server = server;
            self.keep_on = Some(true);
            return Task::done(Msg::Poll);
        }
        Task::none()
    }

    /// This Mac runs the server: a local install, or the harness's dev server.
    fn local(&self) -> bool {
        self.mode == Some(Mode::Local) || self.dev_server.is_some()
    }

    /// The music comes over this computer's own way to YouTube: its server runs here (or is being set up) without a proxy.
    /// A server elsewhere, or one with a proxy, can reach YouTube when this computer can't.
    fn needs_internet(&self) -> bool {
        let env = std::fs::read_to_string(&self.p.env).unwrap_or_default();
        (self.local() || !self.stage_is_off()) && !local::has_proxy(&env)
    }

    /// Hold or release the power assertion to match the setting and the server, then update the menu's status row.
    fn sync_awake(&mut self) {
        let want = awake::want(self.keep_on, self.local(), self.serving == Some(true));
        let held = self.awake.set(want);
        if held != want && !self.awake_failed {
            eprintln!("keep awake: couldn't hold the power assertion; this Mac may sleep");
        }
        self.awake_failed = held != want; // logged once per failure, not on every poll
        self.refresh_status();
    }

    /// The menu's status row, set only when its text changes (no timer: polls, toggles and sleep notices call this).
    fn refresh_status(&mut self) {
        let line = menu::status_line(self.status());
        if line != self.status
            && let Some(bar) = &self.menu
        {
            bar.set_status(&line);
            self.status = line;
        }
    }

    fn status(&self) -> menu::Status {
        menu::Status {
            // Before a mode is chosen (first-run setup), this Mac is about to be the server, not "your other server".
            local: self.mode != Some(Mode::Remote),
            serving: self.serving,
            awake: self.awake.held(),
            sleeping: awake::going_to_sleep(),
            devices: self.devices,
        }
    }

    fn set_keep_on(&mut self, on: bool) {
        self.keep_on = Some(on);
        if !self.dev
            && let Err(e) = awake::save_choice(&self.p.support, on)
        {
            eprintln!("keep awake: couldn't save the choice: {e}");
        }
        self.sync_awake();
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
        // The unpack started at app open (or still running after a failed attempt), or (upgrade, Try Again after
        // a failed unpack) a new one; kept here so the view shows its progress. `prepare_failed` keeps a reusable
        // one for Try Again; a successful prepare drops it.
        if self.unpack.is_none() {
            self.unpack = self.start_unpack();
        }
        let (p, home, lib, res, unpack) =
            (self.p.clone(), self.home.clone(), self.library.clone(), self.res.clone(), self.unpack.clone());
        blocking(move || prepare(p, home, lib, res, unpack)).map(|r| Msg::Prepared(r.unwrap_or_else(|| Err(internal()))))
    }

    /// A prepare step failed. An unpack that can still deliver (running, or finished and still staged) is kept, so
    /// Try Again waits on it instead of starting a second unpack next to it; a failed one is dropped so Try Again
    /// unpacks afresh.
    fn prepare_failed(&mut self, f: Fault) {
        if !self.unpack.as_ref().is_some_and(|u| u.reusable()) {
            self.unpack = None;
        }
        self.fault = Some(f);
    }

    /// One setup timing line: since Continue (first run) and since the app opened.
    fn log_step(&self, what: &str) {
        let opened = self.opened.elapsed().as_secs_f32();
        match self.continued {
            Some(t0) => eprintln!("setup: {what} {:.1} s after Continue, {opened:.1} s after the app opened", t0.elapsed().as_secs_f32()),
            None => eprintln!("setup: {what} {opened:.1} s after the app opened"),
        }
    }

    /// Asks "Keep my music on" once (first setup, or the first launch after this update), then signs in and shows
    /// the F8 notice if the runtime upgrade failed. A run that began on the welcome screen goes on to the
    /// onboarding's taste step, once per Mac.
    fn finish(&mut self, app: &mut App) -> Task<Msg> {
        if self.keep_on.is_none() {
            self.stage = Stage::KeepOn(true);
            return Task::none();
        }
        let t = self.sign_in(app);
        if self.upgrade_failed {
            self.fault = Some(Fault::UpgradeFailed);
        }
        if self.welcomed && self.mode == Some(Mode::Local) && self.stage_is_off() {
            return Task::batch([t, self.start_onboarding(app)]);
        }
        t
    }

    /// "Create your account" is filled in while the server starts, and only then it turns out that no account can be made
    /// now. Say so when something was typed.
    fn account_not_saved(&mut self, why: String) {
        if std::mem::take(&mut self.form).touched() {
            self.fault = Some(Fault::AccountNotSaved(why));
        }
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
        self.welcomed && matches!(self.stage, Stage::Choose(_) | Stage::Working(_) | Stage::Account | Stage::KeepOn(_))
    }

    /// Dev harness (`TAPEDECK_ONBOARD=1|2`): show the welcome or the account step without touching anything.
    pub fn preview(&mut self, step: OnboardStep, username: Option<String>) {
        self.welcomed = true;
        self.preview = true;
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
        let Some(session) = local::own_session(&self.p, (self.saved)()) else {
            self.fault = Some(Fault::Failed("the env file has no owner token".into()));
            return Task::none();
        };
        self.mode = Some(Mode::Local);
        self.stage = Stage::Off;
        self.ready = self.first_run;
        if let Some(t0) = self.continued.take() {
            eprintln!("setup: signed in {:.1} s after Continue", t0.elapsed().as_secs_f32());
        }
        Task::batch([app.update(AppMsg::LoginDone(Ok(session))).map(Msg::App), Task::done(Msg::Poll)])
    }

    pub fn update(&mut self, m: Msg, app: &mut App) -> Task<Msg> {
        // Dev harness previews only move between the screens; nothing is written, started or created.
        if self.preview && !matches!(m, Msg::App(_) | Msg::AccountField(..) | Msg::MenuTick) {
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
            Msg::SetUpHere => {
                if self.can_set_up_here() {
                    self.choose();
                }
                Task::none()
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
                    // The runtime unpacked in the background is not needed: stop it, or delete what it staged.
                    if let Some(u) = self.unpack.take() {
                        u.discard();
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
                self.prepare_failed(f);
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
                    mark_account_ok(&self.p);
                    self.account_not_saved(OWN_SERVER_LOGIN.to_owned());
                    return self.finish(app);
                }
                let p = self.p.clone();
                blocking(move || local::owner_login(&p).map_err(|e| Fault::Failed(e.to_string())))
                    .map(|r| Msg::LoginChecked(r.unwrap_or_else(|| Err(internal()))))
            }
            Msg::LoginChecked(Ok(Some(user))) => {
                mark_account_ok(&self.p);
                // The data of an earlier install was kept, and its account with it.
                self.account_not_saved(format!(
                    "Tapedeck on this computer already has an account, {user}, and its password still counts. What you just typed was not saved: \
                     on your phone, sign in as {user}."
                ));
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
                self.account_not_saved(LOGIN_UNKNOWN.to_owned());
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
                mark_account_ok(&self.p);
                self.form = AccountForm::default(); // saved: a later run of setup must not call it lost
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
            // One restart at a time, and none while the server is being removed.
            Msg::RestartServer if self.restarting || self.removing => Task::none(),
            Msg::RestartServer => {
                self.restarting = true;
                let p = self.p.clone();
                blocking(move || {
                    let r = if local::is_loaded() { local::restart() } else { local::bootstrap(&p) };
                    r.map_err(|e| match e {
                        LocalError::Service { disabled: true, .. } => Fault::SwitchedOff,
                        e => Fault::Failed(e.to_string()),
                    })
                })
                .map(|r| Msg::Restarted(r.unwrap_or_else(|| Err(internal()))))
            }
            Msg::Restarted(Ok(())) => {
                self.restarting = false;
                // A setup that stopped on F6 continues once the server answers again.
                if matches!(self.stage, Stage::Working(_)) {
                    return self.run();
                }
                Task::none()
            }
            Msg::Restarted(Err(f)) => {
                self.restarting = false;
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
                if self.polling || (self.dev && self.dev_server.is_none()) {
                    return Task::none();
                }
                self.polling = true;
                let watch = matches!(self.stage, Stage::Off) && self.local();
                let (port, dev_token) = match &self.dev_server {
                    Some((port, token)) => (*port, Some(token.clone())),
                    None => (local::port(&self.p), None),
                };
                let env = self.p.env.clone();
                let dev = self.dev_server.is_some();
                let read_power = cfg!(target_os = "macos") && (self.panel || self.polls.is_multiple_of(4)); // polls are 15 s apart: about once a minute
                self.polls = self.polls.wrapping_add(1);
                let ask = self.needs_internet(); // where YouTube is blocked the answer takes 3 s and more
                blocking(move || {
                    let healthy = watch.then(|| local::healthy(port));
                    let disabled = !dev && healthy == Some(false) && local::is_disabled();
                    let token = dev_token.or_else(|| std::fs::read_to_string(&env).ok().as_deref().and_then(local::owner_token));
                    let devices = token.filter(|_| healthy == Some(true)).and_then(|t| local::listening_devices(port, &t, dev));
                    Msg::Polled { healthy, online: !ask || local::online(), disabled, lan: local::lan_address(port), devices, power: read_power.then(awake::power) }
                })
                .map(|m| {
                    m.unwrap_or(Msg::Polled {
                        healthy: None,
                        online: true,
                        disabled: false,
                        lan: None,
                        devices: None,
                        power: None,
                    })
                })
            }
            Msg::Polled { healthy, online, disabled, lan, devices, power } => {
                self.polling = false;
                self.offline = !online && self.needs_internet();
                // The onboarding's phone step and its QR code use the same address.
                app.set_lan_address(if self.mode == Some(Mode::Local) { lan.clone() } else { None });
                self.lan = lan;
                if let Some(p) = self.fake_power.or(power) {
                    self.power = p;
                }
                if healthy.is_some() {
                    self.serving = healthy;
                    self.devices = devices;
                }
                // Another computer serves, or setup is (re)starting the server: nothing to keep awake for yet.
                if !self.local() || !matches!(self.stage, Stage::Off) {
                    self.serving = None;
                }
                self.sync_awake();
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
                self.refresh_status();
                let actions = self.menu.as_ref().map(menu::Bar::poll).unwrap_or_default();
                let tasks: Vec<_> = actions.into_iter().map(|a| self.menu_action(a)).collect();
                Task::batch(tasks)
            }
            Msg::KeepOnToggle(on) => {
                if let Stage::KeepOn(v) = &mut self.stage {
                    *v = on;
                }
                Task::none()
            }
            Msg::KeepOnContinue => {
                let Stage::KeepOn(on) = self.stage else { return Task::none() };
                self.set_keep_on(on);
                if self.dev {
                    self.stage = Stage::Off;
                    return Task::none();
                }
                self.finish(app)
            }
            Msg::SetKeepOn(on) => {
                self.set_keep_on(on);
                Task::none()
            }
            Msg::PowerRead(p) => {
                self.power = p;
                Task::none()
            }
            Msg::ClosePanel => {
                self.panel = false;
                Task::none()
            }
            Msg::OpenSettings => {
                awake::open_settings();
                Task::none()
            }
            Msg::SleepChanged => {
                self.refresh_status();
                Task::none()
            }
            #[cfg(target_os = "macos")]
            Msg::MenuEvent(id) => {
                if let Some(a) = self.menu.as_ref().and_then(|bar| bar.match_id(&id)) {
                    self.menu_action(a)
                } else {
                    Task::none()
                }
            }
            Msg::RemoveConfirmed(choice) => {
                self.confirming_remove = false;
                match choice {
                    None => Task::none(),
                    Some(delete_data) => {
                        if self.removing || self.mode != Some(Mode::Local) {
                            return Task::none();
                        }
                        self.removing = true;
                        let p = self.p.clone();
                        blocking(move || local::uninstall(&p, delete_data).map_err(|e| e.to_string()))
                            .map(|r| Msg::Removed(r.unwrap_or_else(|| Err("a background task stopped".into()))))
                    }
                }
            }
            Msg::Removed(Ok(())) => {
                menu::info(menu::REMOVED);
                let _ = app.update(AppMsg::SignOut);
                iced::exit()
            }
            Msg::Removed(Err(e)) => {
                self.removing = false;
                Task::future(menu::warn_async(format!("Tapedeck couldn't remove its server: {e}"))).discard()
            }
            Msg::CheckUpdates => Task::none(),
            Msg::AnywhereOpen(v) => {
                self.anywhere.view = Some(v);
                self.anywhere.error = None;
                self.anywhere.ask_funnel = false;
                // The ready card stays: the overlay draws over it, and dismissing it later still starts the tour.
                self.gather()
            }
            Msg::AnywhereClose => {
                self.anywhere.view = None;
                Task::none()
            }
            Msg::AnywhereTick => self.gather(),
            Msg::AnywhereGot(generation, snap) => {
                self.anywhere.gathering = false;
                if generation != self.anywhere.generation {
                    return self.gather(); // taken before the last command finished
                }
                if let Some(url) = snap.url.clone().filter(|u| self.anywhere.qr.as_ref().is_none_or(|(q, _)| q != u)) {
                    self.anywhere.qr = aw::qr_rgba(&url, 8).map(|(side, px)| (url, image::Handle::from_rgba(side, side, px)));
                }
                // HTTPS just came on in Tailscale's settings: finish turning on the address by itself.
                let resume = self.anywhere.view.is_some()
                    && self.anywhere.auto_resume
                    && snap.ts.https
                    && snap.served().is_none()
                    && self.anywhere.busy.is_none();
                // Funnel now allowed: the link is done; the switch works on the next click.
                if self.anywhere.last_public && snap.ts.funnel_ok {
                    self.anywhere.link = None;
                }
                self.anywhere.snap = Some(*snap);
                if resume {
                    self.anywhere.auto_resume = false;
                    self.anywhere.link = None;
                    return self.serve(false);
                }
                Task::none()
            }
            // One Tailscale command at a time: a second click while one runs does nothing.
            Msg::AnywhereFix(_) | Msg::AnywhereOff | Msg::AnywhereFunnel(_) | Msg::AnywhereFunnelConfirm(true)
                if self.anywhere.busy.is_some() =>
            {
                Task::none()
            }
            Msg::AnywhereFix(fix) => match fix {
                Fix::Download => {
                    aw::open(aw::MAC_DOWNLOAD);
                    Task::none()
                }
                Fix::OpenApp => {
                    aw::open_app();
                    Task::none()
                }
                Fix::TurnOn => self.tailscale("Turning on Tailscale…", aw::turn_on),
                // Re-running keeps the address as public or private as it was.
                Fix::Serve => {
                    let public = self.anywhere.snap.as_ref().and_then(Snapshot::served).is_some_and(|s| s.funnel);
                    self.serve(public)
                }
                Fix::KeepAwake => {
                    let port = self.target().0;
                    self.anywhere.busy = Some("Keeping your Mac awake…");
                    // Only for Tapedeck's own server: the pid must be the one answering its health check.
                    blocking(move || match local::listener_pid(port).filter(|_| local::healthy(port)) {
                        Some(pid) if aw::keep_awake(pid) => Outcome::Done,
                        _ => Outcome::Failed("Tapedeck couldn't keep this Mac awake. Open System Settings › Energy and turn on \"Prevent automatic sleeping\".".into()),
                    })
                    .map(|o| Msg::AnywhereDone(o.unwrap_or(Outcome::Failed(INTERNAL.into()))))
                }
                Fix::ShowCode => {
                    self.anywhere.view = Some(View::Guide);
                    Task::none()
                }
            },
            Msg::AnywhereOpenLink => {
                aw::open(self.anywhere.link.as_deref().unwrap_or(aw::ADMIN_DNS));
                Task::none()
            }
            Msg::AnywhereFunnel(on) => {
                if on {
                    self.anywhere.ask_funnel = true;
                    Task::none()
                } else {
                    self.serve(false)
                }
            }
            Msg::AnywhereFunnelConfirm(yes) => {
                self.anywhere.ask_funnel = false;
                if yes { self.serve(true) } else { Task::none() }
            }
            Msg::AnywhereOff => {
                let (Some(cli), Some(served)) = (aw::cli(), self.anywhere.snap.as_ref().and_then(Snapshot::served)) else {
                    return Task::none();
                };
                self.anywhere.busy = Some("Turning off your secure address…");
                blocking(move || aw::serve_off(&cli, served.port))
                    .map(|o| Msg::AnywhereDone(o.unwrap_or(Outcome::Failed(INTERNAL.into()))))
            }
            Msg::AnywhereDone(o) => {
                self.anywhere.busy = None;
                self.anywhere.generation += 1;
                match o {
                    Outcome::Done => {
                        self.anywhere.link = None;
                        self.anywhere.error = None;
                    }
                    Outcome::Link(url) => {
                        // Resume by ourselves only for a fresh HTTPS link, never in a loop.
                        self.anywhere.auto_resume = !self.anywhere.last_public && self.anywhere.link.as_deref() != Some(&url);
                        self.anywhere.link = Some(url);
                    }
                    Outcome::Failed(e) => self.anywhere.error = Some(if e.is_empty() { INTERNAL.into() } else { e }),
                }
                self.gather()
            }
        }
    }

    /// The local server's port and the owner token for `/api/remote` (the harness's own when it runs).
    fn target(&self) -> (u16, Option<String>, bool) {
        match &self.dev_target {
            Some((port, token)) => (*port, Some(token.clone()), true),
            None => {
                let token = std::fs::read_to_string(&self.p.env).ok().as_deref().and_then(local::owner_token);
                (local::port(&self.p), token, false)
            }
        }
    }

    fn gather(&mut self) -> Task<Msg> {
        if self.anywhere.gathering || self.anywhere.view.is_none() {
            return Task::none();
        }
        self.anywhere.gathering = true;
        let (port, token, trusted) = self.target();
        let generation = self.anywhere.generation;
        blocking(move || aw::gather(aw::cli().as_ref(), port, token.as_deref(), trusted))
            .map(move |s| Msg::AnywhereGot(generation, Box::new(s.unwrap_or_default())))
    }

    fn tailscale(&mut self, label: &'static str, f: fn(&aw::Cli) -> Outcome) -> Task<Msg> {
        let Some(cli) = aw::cli() else { return Task::none() };
        self.anywhere.busy = Some(label);
        self.anywhere.error = None;
        blocking(move || f(&cli)).map(|o| Msg::AnywhereDone(o.unwrap_or(Outcome::Failed(INTERNAL.into()))))
    }

    /// Turn on the secure address (tailnet only), or with `public` make it reachable from the internet (Funnel).
    fn serve(&mut self, public: bool) -> Task<Msg> {
        let Some(cli) = aw::cli() else { return Task::none() };
        let local = self.target().0;
        self.anywhere.last_public = public;
        self.anywhere.busy = Some(if public { "Making it public…" } else { "Turning on your secure address…" });
        self.anywhere.error = None;
        // The port is picked inside, from a fresh look, never from a snapshot seconds old.
        blocking(move || aw::secure(&cli, local, public))
            .map(|o| Msg::AnywhereDone(o.unwrap_or(Outcome::Failed(INTERNAL.into()))))
    }

    /// A setup screen covers the window (first run, unpacking, account).
    pub fn busy(&self) -> bool {
        !matches!(self.stage, Stage::Off)
    }

    /// "Keep my music on", where this Mac is the server; `None`: no such switch here.
    pub fn keep_on_choice(&self) -> Option<bool> {
        (cfg!(target_os = "macos") && self.local()).then(|| self.keep_on == Some(true))
    }

    /// This computer has no server of its own, and none is being set up: the sign-in form offers it.
    pub fn can_set_up_here(&self) -> bool {
        !self.dev && self.mode != Some(Mode::Local) && self.stage_is_off()
    }

    /// True when this computer runs its own local server (for the Windows in-app menu).
    pub fn is_local(&self) -> bool {
        self.mode == Some(Mode::Local)
    }

    /// LAN address phones on this Wi-Fi can open, if known (for the Windows in-app menu).
    pub fn lan_address(&self) -> Option<&str> {
        self.lan.as_deref()
    }

    /// Dispatch an action chosen from the in-app desktop menu (Windows).
    pub fn desktop_action(&mut self, action: tapedeck_ui::DesktopAction) -> Task<Msg> {
        self.menu_action(map_desktop_action(action))
    }

    fn menu_action(&mut self, a: menu::Action) -> Task<Msg> {
        let local = self.mode == Some(Mode::Local);
        match a {
            menu::Action::CheckUpdates => Task::done(Msg::CheckUpdates),
            // Not over first-run setup or an error screen: it would open hidden and pop up later.
            menu::Action::Anywhere if (local || self.dev) && matches!(self.stage, Stage::Off) && self.fault.is_none() => {
                Task::done(Msg::AnywhereOpen(View::Guide))
            }
            menu::Action::Anywhere if local || self.dev => Task::none(),
            menu::Action::Anywhere => Task::future(menu::info_async(ANYWHERE_REMOTE.to_owned())).discard(),
            menu::Action::IntelNote => Task::future(menu::warn_async(self.intel_note.unwrap_or(local::INTEL_NOTE).to_owned())).discard(),
            menu::Action::Power if local || self.dev_server.is_some() => {
                // During setup the window shows setup screens, so the menu item does nothing until setup is done.
                // Otherwise open the panel and read the power source now.
                self.panel = matches!(self.stage, Stage::Off);
                if self.panel && self.fake_power.is_none() {
                    return blocking(awake::power).map(|p| Msg::PowerRead(p.unwrap_or_default()));
                }
                Task::none()
            }
            menu::Action::Power => Task::future(menu::info_async(menu::POWER_REMOTE.to_owned())).discard(),
            menu::Action::ShowLog if local => self.update_self(Msg::ShowLog),
            menu::Action::Restart if local => self.update_self(Msg::RestartServer),
            // One confirmation / removal at a time: a second click while the dialog or uninstall runs does nothing.
            menu::Action::Remove if local && (self.removing || self.confirming_remove) => Task::none(),
            menu::Action::Remove if local => {
                self.confirming_remove = true;
                Task::perform(menu::confirm_remove_async(), Msg::RemoveConfirmed)
            }
            menu::Action::About => Task::future(menu::info_async(format!("Tapedeck {}", env!("CARGO_PKG_VERSION")))).discard(),
            _ => Task::future(menu::info_async(menu::NOTHING_HERE.to_owned())).discard(),
        }
    }

    /// Messages that never touch the player.
    fn update_self(&mut self, m: Msg) -> Task<Msg> {
        Task::done(m)
    }

    pub fn subscription(&self) -> Subscription<Msg> {
        #[cfg(target_os = "macos")]
        let menu = Subscription::batch([Subscription::run(menu_events), Subscription::run(sleep_events)]);
        #[cfg(not(target_os = "macos"))]
        let menu = Subscription::run(sleep_events);
        let poll_secs = if self.fails > 0 || self.offline { 5 } else { 15 };
        let mut subs = vec![menu];
        if !self.dev || self.dev_server.is_some() {
            subs.push(iced::time::every(Duration::from_secs(poll_secs)).map(|_| Msg::Poll));
        }
        // The guide moves on by itself (Tailscale installed, signed in, a phone connected): look every 3 s.
        if self.anywhere.view.is_some() {
            subs.push(iced::time::every(Duration::from_secs(3)).map(|_| Msg::AnywhereTick));
        }
        Subscription::batch(subs)
    }
}

/// Event-driven native menu listener (macOS menu bar): blocks off the UI thread so idle CPU is 0 Hz.
#[cfg(target_os = "macos")]
fn menu_events() -> impl iced::futures::Stream<Item = Msg> {
    iced::stream::channel(8, |mut out: iced::futures::channel::mpsc::Sender<Msg>| async move {
        let (tx, mut rx) = iced::futures::channel::mpsc::channel(8);
        std::thread::spawn(move || {
            let mut tx = tx;
            while let Ok(ev) = muda::MenuEvent::receiver().recv() {
                if let Err(e) = tx.try_send(ev.id)
                    && e.is_disconnected()
                {
                    break;
                }
            }
        });
        use iced::futures::{SinkExt, StreamExt};
        while let Some(id) = rx.next().await {
            if out.send(Msg::MenuEvent(id)).await.is_err() {
                break;
            }
        }
    })
}

/// Map an in-app desktop menu action (from `tapedeck-ui`) to a desktop `menu::Action`.
fn map_desktop_action(action: tapedeck_ui::DesktopAction) -> menu::Action {
    match action {
        tapedeck_ui::DesktopAction::CheckUpdates => menu::Action::CheckUpdates,
        tapedeck_ui::DesktopAction::ShowLog => menu::Action::ShowLog,
        tapedeck_ui::DesktopAction::RestartServer => menu::Action::Restart,
        tapedeck_ui::DesktopAction::RemoveServer => menu::Action::Remove,
        tapedeck_ui::DesktopAction::About => menu::Action::About,
    }
}

/// Sleep and wake notices from `awake::watch_sleep`, forwarded the same way (a blocking thread, no timer).
fn sleep_events() -> impl iced::futures::Stream<Item = Msg> {
    iced::stream::channel(4, |mut out: iced::futures::channel::mpsc::Sender<Msg>| async move {
        let (tx, mut rx) = iced::futures::channel::mpsc::channel(4);
        let notices = awake::sleep_notices();
        std::thread::spawn(move || {
            let mut tx = tx;
            while notices.recv().is_ok() {
                if let Err(e) = tx.try_send(())
                    && e.is_disconnected()
                {
                    break;
                }
            }
        });
        use iced::futures::{SinkExt, StreamExt};
        while rx.next().await.is_some() {
            if out.send(Msg::SleepChanged).await.is_err() {
                break;
            }
        }
    })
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
        Fault::AccountNotSaved(why) => (why.as_str(), false, vec![pill("OK", true, Msg::DismissFault)]),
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

    /// Windows has no "Listen Anywhere" button here: that guide finds and drives Tailscale with macOS paths and tools
    /// (`anywhere.rs`), so on Windows it always said "not installed" and its install button did nothing. The Windows
    /// menu leaves the item out for the same reason.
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
            column![]
                .push((!cfg!(windows)).then(|| pill(ANYWHERE_BTN, true, Msg::AnywhereOpen(View::Guide))))
                .push(pill("Got it", false, Msg::DismissReady))
                .spacing(th::S8),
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

fn keep_on_switch<'a>(on: bool, msg: fn(bool) -> Msg) -> El<'a> {
    let switch = toggler(on).on_toggle(msg).size(22.0).style(|_, status| {
        let on = matches!(status, toggler::Status::Active { is_toggled: true } | toggler::Status::Hovered { is_toggled: true });
        toggler::Style {
            background: Background::Color(if on { th::ACCENT } else { th::FILL_3 }),
            background_border_width: 0.0,
            background_border_color: Color::TRANSPARENT,
            foreground: Background::Color(if on { th::INVERSE } else { th::TEXT }),
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
            text_color: None,
            border_radius: None,
            padding_ratio: 0.1,
        }
    });
    let label = column![t(awake::KEEP_ON, th::TITLE, th::TEXT), t(awake::KEEP_ON_SUB, th::SECONDARY, th::TEXT_2)].spacing(th::S4);
    container(row![label.width(Length::Fill), switch].spacing(th::S16).align_y(iced::Center))
        .padding(th::S16)
        .width(Length::Fill)
        .style(|_| container::Style { background: Some(th::FILL_1.into()), border: th::border(th::LINE_2, th::R_BOX), ..Default::default() })
        .into()
}

fn step_icon(k: awake::StepKind) -> char {
    match k {
        awake::StepKind::KeepOpen => th::icon::VINYL,
        awake::StepKind::Lid | awake::StepKind::PlugIn => th::icon::WARNING,
        awake::StepKind::Setting => th::icon::SHIELD_CHECK,
        awake::StepKind::Wake => th::icon::RADIO,
    }
}

impl Setup {
    fn keep_on_view(&self, on: bool) -> El<'_> {
        let body = column![
            row![ico(th::icon::VINYL, 26.0, th::ACCENT), t(TITLE, th::PAGE_TITLE, th::TEXT)].spacing(th::S12),
            t(awake::WHY, th::BODY, th::TEXT_2),
            keep_on_switch(on, Msg::KeepOnToggle),
            t("You can change this any time: Tapedeck menu › Keep My Music On…", th::SECONDARY_SM, th::TEXT_3),
            container(pill(CONTINUE, true, Msg::KeepOnContinue)).align_right(Length::Fill),
        ]
        .spacing(th::S16);
        card(body, 520.0)
    }

    /// "Keep My Music On…": the switch, the why, and what else this Mac needs.
    fn panel_view(&self) -> El<'_> {
        let close = button(ico(th::icon::CLOSE, 18.0, th::TEXT_2))
            .padding(6)
            .style(|_, status| button::Style {
                background: matches!(status, button::Status::Hovered | button::Status::Pressed).then_some(Background::Color(th::FILL_2)),
                border: th::radius(th::R_PILL),
                ..Default::default()
            })
            .on_press(Msg::ClosePanel);
        let head = row![t(awake::KEEP_ON, th::PAGE_TITLE, th::TEXT).width(Length::Fill), close].align_y(iced::Center);
        let steps = awake::steps(self.power).into_iter().map(|s| -> El<'_> {
            row![
                ico(step_icon(s.kind), 16.0, th::ACCENT),
                column![t(s.title, th::LABEL, th::TEXT), t(s.body, th::SECONDARY, th::TEXT_2)].spacing(th::S2).width(Length::Fill),
            ]
            .spacing(th::S12)
            .into()
        });
        let kind = if self.power.laptop { "On this MacBook" } else { "On this Mac" };
        let body = column![
            head,
            t(awake::WHY, th::BODY, th::TEXT_2),
            keep_on_switch(self.keep_on == Some(true), Msg::SetKeepOn),
            t(kind, th::TITLE, th::TEXT),
            column(steps).spacing(th::S12),
            pill(awake::settings_button(self.power), false, Msg::OpenSettings),
        ]
        .spacing(th::S16);
        // Solid, unlike `card`: the panel sits over the player's covers, not over the setup backdrop.
        container(body)
            .padding(26)
            .width(560.0)
            .style(|_| container::Style {
                background: Some(th::SOLID.into()),
                border: th::border(th::LINE, th::R_PANEL),
                ..Default::default()
            })
            .into()
    }
}

impl Setup {
    fn anywhere_view(&self, v: View) -> El<'_> {
        let a = &self.anywhere;
        let tab = |label: &'static str, this: View| -> El<'_> {
            let on = this == v;
            button(t(label, th::BUTTON, if on { th::TEXT } else { th::TEXT_2 }))
                .padding([6.0, 14.0])
                .style(move |_, _| button::Style {
                    background: on.then_some(Background::Color(th::FILL_3)),
                    border: th::radius(th::R_PILL),
                    ..Default::default()
                })
                .on_press(Msg::AnywhereOpen(this))
                .into()
        };
        let head = row![
            ico(th::icon::LINK, 24.0, th::ACCENT),
            t(ANYWHERE, th::PAGE_TITLE, th::TEXT).width(Length::Fill),
            tab("Set up", View::Guide),
            tab("Check", View::Check),
            pill("Done", false, Msg::AnywhereClose),
        ]
        .spacing(th::S12)
        .align_y(iced::Center);
        let mut body = column![head].spacing(th::S20);
        let Some(snap) = &a.snap else {
            return card(body.push(t("Looking for Tailscale…", th::BODY, th::TEXT_2)), 640.0);
        };
        body = match v {
            View::Guide => body.push(t(ANYWHERE_WHY, th::BODY, th::TEXT_2)).push(self.guide(snap)),
            View::Check => body.push(self.check_view(snap)),
        };
        if let Some(b) = a.busy {
            body = body.push(row![ico(th::icon::REFRESH, 16.0, th::ACCENT), t(b, th::BODY, th::TEXT)].spacing(th::S8));
        }
        if let Some(e) = &a.error {
            body = body.push(row![ico(th::icon::WARNING, 16.0, th::WARN), t(e.as_str(), th::BODY_SM, th::TEXT).width(Length::Fill)].spacing(th::S8));
        }
        card(body, 640.0)
    }

    fn guide<'a>(&'a self, snap: &'a Snapshot) -> El<'a> {
        let step = aw::step(snap);
        let at = match step {
            AwStep::Install => 0,
            AwStep::SignIn | AwStep::TurnOn => 1,
            AwStep::Secure => 2,
            AwStep::Phone | AwStep::Connected => 3,
        };
        let done_all = step == AwStep::Connected;
        let lines = STEP_TITLES.iter().enumerate().map(|(i, title)| -> El<'a> {
            let (glyph, color, ink) = if i < at || done_all {
                (th::icon::CHECK_CIRCLE, th::ACCENT, th::TEXT_2)
            } else if i == at {
                (th::icon::CARET_RIGHT, th::ACCENT, th::TEXT)
            } else {
                (th::icon::NOTE, th::TEXT_3, th::TEXT_3)
            };
            row![ico(glyph, 16.0, color), t(format!("{}. {title}", i + 1), th::TITLE, ink)].spacing(th::S12).into()
        });
        let busy = self.anywhere.busy.is_some();
        let act = |label: &'a str, m: Msg| if busy { pill(label, true, Msg::AnywhereTick) } else { pill(label, true, m) };
        let now: El<'a> = match step {
            AwStep::Install => column![t(INSTALL_BODY, th::BODY, th::TEXT), act("Download Tailscale", Msg::AnywhereFix(Fix::Download))]
                .spacing(th::S12)
                .into(),
            AwStep::SignIn => column![t(SIGN_IN_BODY, th::BODY, th::TEXT), act("Open Tailscale", Msg::AnywhereFix(Fix::OpenApp))]
                .spacing(th::S12)
                .into(),
            AwStep::TurnOn => column![t(TURN_ON_BODY, th::BODY, th::TEXT), act("Turn On Tailscale", Msg::AnywhereFix(Fix::TurnOn))]
                .spacing(th::S12)
                .into(),
            AwStep::Secure if self.anywhere.link.is_some() => column![
                t(HTTPS_BODY, th::BODY, th::TEXT),
                row![pill("Open Tailscale Settings", true, Msg::AnywhereOpenLink), pill("Try Again", false, Msg::AnywhereFix(Fix::Serve))]
                    .spacing(th::S8)
            ]
            .spacing(th::S12)
            .into(),
            AwStep::Secure => column![t(SECURE_BODY, th::BODY, th::TEXT), act("Turn On", Msg::AnywhereFix(Fix::Serve))].spacing(th::S12).into(),
            AwStep::Phone => self.phone_view(snap),
            AwStep::Connected => {
                let device = snap.visit.as_ref().map_or("phone", |v| v.device.as_str());
                let device = if device == "computer" { "device" } else { device };
                column![
                    row![ico(th::icon::SPARKLE, 28.0, th::ACCENT), t(format!("Your {device} is connected!"), th::PAGE_TITLE, th::TEXT)]
                        .spacing(th::S12)
                        .align_y(iced::Center),
                    t(CONNECTED_TIP, th::BODY, th::TEXT_2),
                    row![pill("Done", true, Msg::AnywhereClose), pill("Check Connection", false, Msg::AnywhereOpen(View::Check))].spacing(th::S8),
                ]
                .spacing(th::S12)
                .into()
            }
        };
        let panel = container(now).padding(th::S16).width(Length::Fill).style(|_| container::Style {
            background: Some(th::FILL_1.into()),
            border: th::border(th::LINE_2, th::R_BOX),
            ..Default::default()
        });
        column![column(lines).spacing(th::S8), panel].spacing(th::S16).into()
    }

    fn phone_view<'a>(&'a self, snap: &'a Snapshot) -> El<'a> {
        let code: El<'a> = match &self.anywhere.qr {
            Some((_, h)) => container(image(h.clone()).width(208).height(208)).padding(6).style(|_| container::Style {
                background: Some(Color::WHITE.into()),
                border: th::radius(th::R_BOX),
                ..Default::default()
            })
            .into(),
            None => Space::new().width(220).height(220).into(),
        };
        let steps = PHONE_STEPS.iter().enumerate().map(|(i, s)| -> El<'a> {
            row![t(format!("{}", i + 1), th::TITLE, th::ACCENT).width(14), t(*s, th::BODY, th::TEXT).width(Length::Fill)].spacing(th::S8).into()
        });
        let url = snap.url.as_deref().unwrap_or("");
        let side = column![t("On your phone:", th::TITLE, th::TEXT)]
            .extend(steps)
            .push(t(url, th::SECONDARY, th::ACCENT).font(th::MONO))
            .push(row![ico(th::icon::REFRESH, 14.0, th::TEXT_3), t(WAITING, th::SECONDARY, th::TEXT_3)].spacing(th::S8))
            .push(snap.visit_error.map(|code| {
                t(format!("Tapedeck can't tell when your phone connects (its server answered {code}). Restart the server from the Tapedeck menu."), th::SECONDARY, th::WARN)
            }))
            .push((!snap.ts.phones.is_empty()).then(|| {
                t(format!("{} is on Tailscale. Now scan the code.", snap.ts.phones.join(", ")), th::SECONDARY, th::TEXT_2)
            }))
            .spacing(th::S8)
            .width(Length::Fill);
        row![code, side].spacing(th::S20).align_y(iced::Center).into()
    }

    fn check_view<'a>(&'a self, snap: &'a Snapshot) -> El<'a> {
        let busy = self.anywhere.busy.is_some();
        let lines = aw::check(snap).into_iter().map(|l| -> El<'a> {
            let (glyph, color, msg, fix) = match l {
                Line::Good(m) => (th::icon::CHECK_CIRCLE, th::ACCENT, m, None),
                Line::Bad(m, f) => (th::icon::WARNING, th::WARN, m, Some(f)),
            };
            let label = |f: &Fix| match f {
                Fix::Download => "Get Tailscale",
                Fix::OpenApp => "Open Tailscale",
                Fix::TurnOn => "Turn On",
                Fix::Serve => "Turn On",
                Fix::KeepAwake => "Keep Awake",
                Fix::ShowCode => "Show Code",
            };
            row![ico(glyph, 18.0, color), t(msg, th::BODY, th::TEXT).width(Length::Fill)]
                .push(fix.filter(|_| !busy).map(|f| pill(label(&f), false, Msg::AnywhereFix(f))))
                .spacing(th::S12)
                .align_y(iced::Center)
                .into()
        });
        let mut col = column(lines).spacing(th::S14);
        if let Some(served) = snap.served() {
            let state = if served.funnel { "On" } else { "Off" };
            let toggle = pill(state, served.funnel, Msg::AnywhereFunnel(!served.funnel));
            let mut adv = column![
                row![t(FUNNEL_TITLE, th::TITLE, th::TEXT).width(Length::Fill), toggle].align_y(iced::Center),
                t(FUNNEL_BODY, th::SECONDARY, th::TEXT_2)
            ]
            .spacing(th::S6);
            if self.anywhere.ask_funnel {
                adv = adv.push(
                    container(
                        column![
                            row![ico(th::icon::WARNING, 16.0, th::WARN), t(FUNNEL_ASK, th::BODY_SM, th::TEXT).width(Length::Fill)].spacing(th::S8),
                            row![pill("Make It Public", true, Msg::AnywhereFunnelConfirm(true)), pill("Cancel", false, Msg::AnywhereFunnelConfirm(false))]
                                .spacing(th::S8)
                        ]
                        .spacing(th::S12),
                    )
                    .padding(th::S12)
                    .style(|_| container::Style {
                        background: Some(th::FILL_1.into()),
                        border: th::border(th::fade(th::WARN, 0.5), th::R_BOX),
                        ..Default::default()
                    }),
                );
            }
            if !snap.ts.funnel_ok && !served.funnel {
                adv = adv.push(t(FUNNEL_FIRST, th::SECONDARY_SM, th::TEXT_3));
            }
            if self.anywhere.link.is_some() {
                adv = adv.push(pill("Open Tailscale Settings", false, Msg::AnywhereOpenLink));
            }
            adv = adv.push(
                row![t(OFF_BODY, th::SECONDARY, th::TEXT_2).width(Length::Fill), pill("Turn Off", false, Msg::AnywhereOff)]
                    .spacing(th::S12)
                    .align_y(iced::Center),
            );
            col = col.push(container(Space::new().height(1)).width(Length::Fill).style(|_| container::Style {
                background: Some(th::LINE.into()),
                ..Default::default()
            }));
            col = col.push(t("Advanced", th::SECONDARY_SM, th::TEXT_3)).push(adv);
        }
        col.into()
    }
}

/// The whole window: the setup screens while setup runs, otherwise the player with any overlay on top.
pub fn frame<'a, M: 'a>(s: &'a Setup, player: impl FnOnce() -> Element<'a, M>, wrap: fn(Msg) -> M) -> Element<'a, M> {
    let screen: Option<El<'a>> = match &s.stage {
        Stage::Off => None,
        Stage::Choose(c) => Some(s.welcome_view(c)),
        // A first run fills in its account while the server starts; other launches show the short working card.
        Stage::Working(_) if s.welcomed => Some(s.account_view()),
        Stage::Working(step) => Some(backdrop(s.working_view(*step))),
        Stage::Account => Some(s.account_view()),
        Stage::KeepOn(on) => Some(backdrop(s.keep_on_view(*on))),
    };
    let mut layers = match screen {
        Some(sc) => stack![sc.map(wrap)],
        None => {
            let mut l = stack![player()];
            if let Some(f) = &s.fault {
                let scrim = container(card(fault_body(f, false), 520.0))
                    .center(Length::Fill)
                    .style(|_| container::Style { background: Some(th::SCRIM.into()), ..Default::default() });
                l = l.push(El::from(scrim).map(wrap));
            } else if s.panel {
                let scrim = container(s.panel_view())
                    .center(Length::Fill)
                    .style(|_| container::Style { background: Some(th::SCRIM.into()), ..Default::default() });
                l = l.push(El::from(scrim).map(wrap));
            } else if let Some(v) = s.anywhere.view {
                        // Over the live player, so the card is solid (PANEL is see-through and covers on a plain backdrop only).
                let solid = container(s.anywhere_view(v)).style(|_| container::Style {
                    background: Some(th::SOLID.into()),
                    border: th::border(th::LINE_2, th::R_PANEL),
                    ..Default::default()
                });
                let scrim = container(solid)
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

    #[cfg(target_os = "macos")]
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
    /// passes the import check. Nothing here touches launchd or the real home. Unix only: the fake python is a
    /// shell script.
    #[cfg(unix)]
    fn fake_bundle(name: &str) -> (PathBuf, PathBuf) {
        fake_bundle_build(name, "t1")
    }

    /// `fake_bundle` whose runtime has build `build`.
    #[cfg(unix)]
    fn fake_bundle_build(name: &str, build: &str) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("tapedeck-setup-test-{}-{name}", std::process::id()));
        let (home, res, src) = (base.join("home"), base.join("Resources"), base.join("runtime"));
        for d in [&home, &res, &src.join("bin")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let py = src.join("bin/python3");
        std::fs::write(&py, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&py, std::fs::Permissions::from_mode(0o755)).unwrap();
        let json = format!(r#"{{"version":"0.1.0","build":"{build}","arch":"test"}}"#);
        let json = json.as_str();
        std::fs::write(src.join("RUNTIME.json"), json).unwrap();
        let (archive, meta) = local::runtime_files(&res, std::env::consts::ARCH).unwrap();
        let flags = if local::Os::CURRENT == local::Os::Mac { "-cJf" } else { "-czf" };
        let ok = std::process::Command::new("tar").arg(flags).arg(&archive).arg("-C").arg(&src).arg(".").status();
        assert!(ok.unwrap().success());
        std::fs::write(meta, json).unwrap();
        (home, res)
    }

    /// The tester's "slow to load": the runtime used to unpack only after Continue. It now unpacks while the
    /// first screen shows, and nothing is switched or started until the person continues.
    #[cfg(unix)]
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
        assert!(!p.service.exists() && local::read_mode(&p).is_none(), "no agent and no mode before Continue");
    }

    #[cfg(unix)]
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

    /// After a self-update the relaunched app reads the runtime from its own (new) bundle: a new build unpacks on
    /// launch, the same build doesn't. Only `boot_at` runs; its tasks (the service, the server) are never driven.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_updated_app_unpacks_its_new_runtime_on_launch() {
        let (home, old_res) = fake_bundle_build("update-old", "t1");
        let p = local::paths(&home);
        // The runtime the old app installed (written by hand: activate_runtime would talk to launchd).
        std::fs::create_dir_all(local::runtime_dir(&p)).unwrap();
        let meta = local::runtime_files(&old_res, std::env::consts::ARCH).unwrap().1;
        std::fs::copy(meta, local::runtime_dir(&p).join("RUNTIME.json")).unwrap();
        local::write_mode(&p, Mode::Local).unwrap();
        // A warm launch: signed in, account set up. The fast path skips setup only while the runtime matches.
        std::fs::write(p.support.join(ACCOUNT_OK), "").unwrap();
        let (s, _) = Setup::boot_at(home.clone(), Some(old_res), false, true);
        assert!(s.unpack.is_none() && matches!(s.stage, Stage::Off), "same build: the warm fast path, nothing to unpack");
        let (_, new_res) = fake_bundle_build("update-new", "t2");
        let (s, _) = Setup::boot_at(home, Some(new_res), false, true);
        let staged = s.unpack.expect("the new bundle's runtime unpacks on the first launch after the update").wait().unwrap();
        assert!(staged.build.starts_with("t2-"), "{}", staged.build);
    }

    /// A person who quit on the first screen gets the finished unpack back instead of a second tar.
    #[cfg(unix)]
    #[test]
    fn a_finished_unpack_is_reused_and_can_be_discarded() {
        let (home, res) = fake_bundle("reuse");
        let p = local::paths(&home);
        let first = Unpack::start(res.clone(), p.clone(), std::env::consts::ARCH).wait().unwrap();
        std::fs::write(first.dir.join("marker"), "").unwrap();
        let again = local::stage_runtime(&res, &p, std::env::consts::ARCH, &Default::default(), &Default::default()).unwrap();
        assert_eq!(again, first);
        assert!(again.dir.join("marker").exists(), "reused, not unpacked again");
        local::discard_staged(&again).unwrap();
        assert!(!again.dir.exists());
    }

    /// The runtime an older app installed (written by hand: activate_runtime would talk to the service manager).
    #[cfg(unix)]
    fn installed_runtime(p: &Paths, build: &str) {
        let dir = p.runtime.parent().unwrap().join(format!("{build}-test"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("RUNTIME.json"), format!(r#"{{"version":"0.1.0","build":"{build}","arch":"test"}}"#)).unwrap();
        local::point_current(p, &format!("{build}-test")).unwrap();
    }

    /// An env file with both tokens, so nothing here starts Python to make them.
    #[cfg(unix)]
    fn write_tokens(p: &Paths) {
        std::fs::create_dir_all(p.env.parent().unwrap()).unwrap();
        std::fs::write(&p.env, "TAPEDECK_OWNER_TOKEN=owner-token-0123456789\nTAPEDECK_AGENT_TOKEN=agent-token-0123456789\n").unwrap();
    }

    /// A Tapedeck server that is not our service; it goes away when dropped.
    #[cfg(unix)]
    struct OtherServer {
        port: u16,
        stop: Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    #[cfg(unix)]
    impl Drop for OtherServer {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            self.thread.take().unwrap().join().unwrap();
        }
    }

    /// Answers on the first free port of `ports` (each test has its own); takes the owner token when `for_us`.
    #[cfg(unix)]
    fn other_server(mut ports: std::ops::RangeInclusive<u16>, for_us: bool) -> OtherServer {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicBool, Ordering};
        let listener = ports.find_map(|n| std::net::TcpListener::bind(("127.0.0.1", n)).ok()).expect("a free port");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                let Ok((mut s, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                s.set_nonblocking(false).unwrap();
                let (mut req, mut buf) = (Vec::new(), [0u8; 512]);
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let refused = !for_us && String::from_utf8_lossy(&req).contains("/api/whoami");
                let status = if refused { "401 Unauthorized" } else { "200 OK" };
                let _ = s.write_all(format!("HTTP/1.0 {status}\r\n\r\n{{\"ok\":true,\"name\":\"tapedeck\"}}").as_bytes());
            }
        });
        OtherServer { port, stop, thread: Some(thread) }
    }

    /// The person's own server came up while the app unpacked its runtime (`prepare` had found the port free): the app
    /// uses it and installs no service next to it.
    #[cfg(unix)]
    #[test]
    fn a_server_that_already_answers_gets_no_second_one_next_to_it() {
        if local::is_loaded() {
            return; // a developer's computer that runs the real service
        }
        let (home, _) = fake_bundle("own-server-is-back");
        let p = local::paths(&home);
        write_tokens(&p);
        let theirs = other_server(4553..=4555, true);
        local::save_port(&p, theirs.port).unwrap();
        // No runtime is unpacked in this home, so installing a service stops before launchd or systemd hears of it.
        let started = start(p.clone(), Prepared::default());
        assert!(matches!(&started, Ok(prep) if prep.reused), "the app tried to start a second server: {started:?}");
        assert!(!p.service.exists());
    }

    /// The app has used the person's own server before, and opens again while that one is still starting (after a
    /// restart of the computer, or during an upgrade): it waits for it instead of installing its own.
    #[cfg(unix)]
    #[test]
    fn setup_waits_for_the_server_the_person_runs() {
        if local::is_loaded() {
            return; // a developer's computer that runs the real service
        }
        let (home, res) = fake_bundle("own-server-starts-late");
        let p = local::paths(&home);
        write_tokens(&p);
        let theirs = other_server(4550..=4552, true);
        let port = theirs.port;
        local::save_port(&p, port).unwrap();
        let prep = prepare(p.clone(), home.clone(), None, Some(res.clone()), None).unwrap();
        assert!(start(p.clone(), prep).unwrap().reused, "their server is used");
        drop(theirs);
        let back = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            other_server(port..=port, true)
        });
        let prep = prepare(p.clone(), home, None, Some(res), None);
        let _theirs = back.join().unwrap();
        assert!(matches!(&prep, Ok(prep) if prep.reused), "{prep:?}");
        assert!(!p.runtime.exists(), "no server of ours was installed");
    }

    /// Runs `test` again in a process of its own and checks that it passes there: a stand-in command needs an
    /// environment that the other tests, which run at the same time, must not see. True in that process.
    #[cfg(unix)]
    fn in_own_process(test: &str, var: &str, value: &std::ffi::OsStr) -> bool {
        const MARK: &str = "TAPEDECK_TEST_OWN_PROCESS";
        if std::env::var_os(MARK).is_some() {
            return true;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("setup::tests::{test}"), "--nocapture"])
            .env(MARK, "1")
            .env(var, value)
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
        false
    }

    /// A folder of its own for `test`, with `text` as the shell script `name` in it.
    #[cfg(unix)]
    fn stand_in(test: &str, name: &str, text: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("tapedeck-setup-test-{}-{test}-bin", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), text).unwrap();
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    /// `in_own_process` with a stand-in `systemctl`: our service is loaded but has no process (its port is taken, so
    /// it starts again every 10 s) until it is stopped. Linux only: `launchctl` is not looked up on PATH.
    #[cfg(target_os = "linux")]
    fn with_a_failing_service(test: &str) -> bool {
        let sh = "#!/bin/sh\nstate=\"${0%/*}/state\"\ncase \"$2\" in\nis-active) cat \"$state\";;\nstop) echo inactive > \"$state\";;\nesac\n";
        let dir = stand_in(test, "systemctl", sh);
        std::fs::write(dir.join("state"), "activating\n").unwrap();
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap_or_default());
        in_own_process(test, "PATH", path.as_ref())
    }

    /// An earlier launch installed our service next to the person's own server, where it only fails over and over.
    /// Setup takes it away and uses theirs.
    #[cfg(target_os = "linux")]
    #[test]
    fn our_failing_service_makes_way_for_the_server_the_person_runs() {
        if !with_a_failing_service("our_failing_service_makes_way_for_the_server_the_person_runs") {
            return;
        }
        let (home, _) = fake_bundle("own-server-and-ours");
        let p = local::paths(&home);
        write_tokens(&p);
        installed_runtime(&p, "t1");
        std::fs::create_dir_all(p.service.parent().unwrap()).unwrap();
        std::fs::write(&p.service, "[Service]\n").unwrap();
        let theirs = other_server(4547..=4549, true);
        local::save_port(&p, theirs.port).unwrap();
        assert!(local::is_loaded(), "the stand-in systemctl is in use");
        let prep = prepare(p.clone(), home, None, None, None).unwrap();
        let prep = start(p.clone(), prep).unwrap();
        assert!(prep.reused, "their server is used");
        assert_eq!(local::port(&p), theirs.port);
        assert!(!local::is_loaded() && !p.service.exists(), "ours would fight it over the port again at the next login");
    }

    /// Two people share the computer and both apps saved the same port. The other person's server has it now, and
    /// ours is loaded but only fails to start: ours moves to the next free port. (A test can't run a server as another
    /// user; one that refuses our token takes the same way.)
    #[cfg(target_os = "linux")]
    #[test]
    fn our_server_moves_when_another_persons_has_its_port() {
        if !with_a_failing_service("our_server_moves_when_another_persons_has_its_port") {
            return;
        }
        let (home, _) = fake_bundle("shared-computer");
        let p = local::paths(&home);
        write_tokens(&p);
        installed_runtime(&p, "t1");
        let theirs = other_server(4544..=4546, false);
        local::save_port(&p, theirs.port).unwrap();
        assert!(local::is_loaded(), "the stand-in systemctl is in use");
        let prep = prepare(p.clone(), home, None, None, None).unwrap();
        assert!(!prep.reused, "it isn't this person's server");
        assert_ne!(local::port(&p), theirs.port, "every try would end in the same \"port in use\" card");
    }

    /// A settings file that isn't UTF-8 (written by hand on Windows, in its own code page) is not "no settings yet": it
    /// holds the person's tokens, folders and proxy. Setup says what is wrong with it before it changes anything, the port
    /// included: Try Again would install a second server next to theirs.
    #[cfg(unix)] // uses `other_server`
    #[test]
    fn a_settings_file_that_is_not_utf8_is_never_replaced() {
        if local::is_loaded() {
            return; // a developer's computer that runs the real service
        }
        let (p, home) = home_with_env("code-page", "");
        let env = b"TAPEDECK_LIBRARY=/m/M\xfasica\nTAPEDECK_OWNER_TOKEN=owner-token-0123456789\nTAPEDECK_PROXY=socks5h://127.0.0.1:1080\n";
        std::fs::write(&p.env, env).unwrap();
        let theirs = other_server(4541..=4543, true);
        local::save_port(&p, theirs.port).unwrap();
        let r = prepare(p.clone(), home.clone(), None, None, None);
        let written = local::write_env(&p, &home);
        assert_eq!(std::fs::read(&p.env).unwrap(), env, "their settings are gone");
        assert!(matches!(&r, Err(Fault::Failed(m)) if m.contains("UTF-8")), "setup has to say why it stops: {r:?}");
        assert!(written.is_err());
        assert_eq!(local::port(&p), theirs.port);
    }

    /// Another program of this person's took our port before our service started, which then has no process, only a new
    /// try every 10 s. That program is not our server: it gets no token, and the app goes through setup, which moves the
    /// server to a free port, instead of opening and saying "server stopped" for good.
    #[cfg(unix)]
    #[test]
    fn a_program_on_our_port_is_not_our_server_while_ours_cannot_start() {
        let test = "a_program_on_our_port_is_not_our_server_while_ours_cannot_start";
        let home = std::env::temp_dir().join(format!("tapedeck-setup-test-{}-{test}", std::process::id()));
        if !in_own_process(test, "HOME", home.as_os_str()) || local::is_loaded() {
            return; // (loaded: a developer's computer that runs the real service)
        }
        let home = local::home();
        let p = local::paths(&home);
        write_tokens(&p);
        installed_runtime(&p, "t1");
        local::write_mode(&p, Mode::Local).unwrap();
        mark_account_ok(&p);
        std::fs::create_dir_all(p.service.parent().unwrap()).unwrap();
        std::fs::write(&p.service, "").unwrap();
        // It accepts and hangs up, so it isn't a Tapedeck.
        let other = (4541..=4543u16).find_map(|n| std::net::TcpListener::bind(("127.0.0.1", n)).ok()).expect("a free port");
        local::save_port(&p, other.local_addr().unwrap().port()).unwrap();
        std::thread::spawn(move || other.incoming().for_each(drop));
        let elsewhere = tapedeck_ui::Session { base: "http://nas.example:4540".into(), token: "nas-session".into() };
        let session = local::DesktopStore::new(Box::new(crate::EnvSession(elsewhere))).load();
        let (s, _) = Setup::boot_at(home, None, false, session.is_some());
        assert!(matches!(s.stage, Stage::Working(_)), "setup is skipped, so the server never leaves the taken port");
    }

    /// The new version's server can't be unpacked (a full disk, an archive that can't be read). The old one is still
    /// installed, so the app opens with it and says so, as it does when the new one fails its check (F8).
    #[cfg(unix)]
    #[test]
    fn an_update_that_cannot_unpack_keeps_the_server_that_works() {
        use std::os::unix::fs::PermissionsExt;
        let (home, _) = fake_bundle_build("full-disk-old", "t1");
        let p = local::paths(&home);
        installed_runtime(&p, "t1");
        local::save_port(&p, 4560).unwrap(); // not the default: a developer's own server may answer there
        local::write_mode(&p, Mode::Local).unwrap();
        // With no space at all even these can't be written again, and needn't be: they say it already. (Read-only stands in.)
        for f in ["port", "mode.json"] {
            std::fs::set_permissions(p.support.join(f), std::fs::Permissions::from_mode(0o444)).unwrap();
        }
        let (_, res) = fake_bundle_build("full-disk-new", "t2");
        let (archive, _) = local::runtime_files(&res, std::env::consts::ARCH).unwrap();
        std::fs::write(archive, vec![7u8; 1000]).unwrap(); // the unpack fails with the kind of error a full disk gives
        let r = prepare(p.clone(), home, None, Some(res), None);
        assert_eq!(local::current_build(&p).as_deref(), Some("t1-test"), "the old server is still the one in use");
        assert!(matches!(&r, Ok(prep) if prep.upgrade_failed), "the app stops at the setup screen: {r:?}");
    }

    /// Listen anywhere's address (here a public one) belongs to our server: it follows the server to another port, and
    /// goes when the server is removed. It would show whatever program uses the old port next.
    #[cfg(unix)]
    #[test]
    fn the_secure_address_follows_the_server_and_goes_with_it() {
        let sh = "#!/bin/sh\nhere=\"${0%/*}\"\necho \"$*\" >> \"$here/calls\"\nif [ \"$1 $2\" = 'serve status' ]; then cat \"$here/serve.json\"; fi\n";
        let test = "the_secure_address_follows_the_server_and_goes_with_it";
        let cli = stand_in(test, "tailscale", sh).join("tailscale");
        if !in_own_process(test, "TAPEDECK_TAILSCALE", cli.as_os_str()) || local::is_loaded() {
            return; // (loaded: a developer's computer that runs the real service, which uninstall() would stop)
        }
        let dir = PathBuf::from(std::env::var_os("TAPEDECK_TAILSCALE").unwrap()).parent().unwrap().to_path_buf();
        let serving = |port: u16| {
            let json = format!(
                r#"{{"TCP":{{"443":{{"HTTPS":true}}}},"Web":{{"m.ts.net:443":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:{port}"}}}}}}}},"AllowFunnel":{{"m.ts.net:443":true}}}}"#
            );
            std::fs::write(dir.join("serve.json"), json).unwrap();
        };
        let asked = |want: &str| std::fs::read_to_string(dir.join("calls")).unwrap_or_default().lines().any(|l| l == want);
        let (home, _) = fake_bundle("secure-address");
        let p = local::paths(&home);
        installed_runtime(&p, "t1");
        local::write_mode(&p, Mode::Local).unwrap();
        // Another program took the port our server had. It accepts and hangs up, so it isn't a Tapedeck.
        let other = (4556..=4559u16).find_map(|n| std::net::TcpListener::bind(("127.0.0.1", n)).ok()).expect("a free port");
        let was = other.local_addr().unwrap().port();
        std::thread::spawn(move || other.incoming().for_each(drop));
        local::save_port(&p, was).unwrap();
        serving(was);
        prepare(p.clone(), home, None, None, None).unwrap();
        let now = local::port(&p);
        assert_ne!(now, was, "the server moves to a free port");
        let follow = format!("funnel --bg --https=443 http://127.0.0.1:{now}");
        let t0 = Instant::now();
        while !asked(&follow) && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50)); // it runs on a thread of its own
        }
        let followed = asked(&follow);

        serving(now);
        // A server the person runs by hand still answers behind the address: it isn't ours to turn off.
        let theirs = other_server(now..=now, true);
        local::uninstall(&p, false).unwrap();
        let kept = !asked("serve --https=443 off");
        drop(theirs);
        local::save_port(&p, now).unwrap();
        local::uninstall(&p, false).unwrap();
        let off = asked("serve --https=443 off");
        assert_eq!((followed, kept, off), (true, true, true), "(followed, kept for a server that still runs, turned off)");
    }

    fn test_app() -> App {
        let session = tapedeck_ui::Session { base: "http://127.0.0.1:9".into(), token: "t".into() };
        App::new("http://127.0.0.1:9", Box::new(crate::EnvSession(session)), Box::new(crate::NoAudio("test".into()))).0
    }

    /// A temporary home whose settings file holds `env`.
    fn home_with_env(name: &str, env: &str) -> (Paths, PathBuf) {
        let home = std::env::temp_dir().join(format!("tapedeck-setup-test-{}-{name}", std::process::id()));
        let p = local::paths(&home);
        std::fs::create_dir_all(p.env.parent().unwrap()).unwrap();
        std::fs::write(&p.env, env).unwrap();
        local::save_port(&p, 4560).unwrap(); // not the default: a developer's own server may answer there
        (p, home)
    }

    /// "You're offline" is about this computer's own way to YouTube. Only a server on this computer goes that way, and
    /// one with a proxy doesn't either.
    #[test]
    fn the_offline_banner_is_only_for_a_server_that_uses_this_computers_own_internet() {
        let no_way_to_youtube =
            || Msg::Polled { healthy: None, online: false, disabled: false, lan: None, devices: None, power: None };
        let mut app = test_app();
        let (p, home) = home_with_env("offline", "TAPEDECK_PROXY=http://127.0.0.1:8080\n");
        let (mut s, _) = Setup::boot_at(home.clone(), None, true, true);
        for (mode, who) in [(Some(Mode::Remote), "a server elsewhere"), (None, "one signed in to on the login page"), (Some(Mode::Local), "a proxy")] {
            s.mode = mode;
            let _ = s.update(no_way_to_youtube(), &mut app);
            assert!(!s.offline, "{who}: the music plays, and the banner says it can't");
        }
        std::fs::write(&p.env, "# TAPEDECK_PROXY=\n").unwrap();
        let _ = s.update(no_way_to_youtube(), &mut app);
        assert!(s.offline, "this computer's own server without a proxy");
        let (mut first_run, _) = Setup::boot_at(home, None, false, false);
        let _ = first_run.update(no_way_to_youtube(), &mut app);
        assert!(first_run.offline, "the first screen");
    }

    /// The settings file that ships for the command line says `~/Music/navidrome`. The server reads `~` as the home
    /// folder, so the app must too: a Mac app runs in `/`, where it can't make a folder named "~".
    #[test]
    fn a_music_folder_written_with_a_tilde_is_in_the_home_folder() {
        let env = "TAPEDECK_LIBRARY=~/Music/navidrome\n";
        let (p, home) = home_with_env("tilde", env);
        let music = home.join("Music/navidrome");
        let (s, _) = Setup::boot_at(home.clone(), None, false, false);
        let Stage::Choose(c) = &s.stage else { panic!("the first screen is up") };
        assert_eq!(c.existing.as_deref(), Some(music.as_path()), "the folder \"Get started\" uses");
        if cfg!(windows) {
            assert_eq!(local::library_of("TAPEDECK_LIBRARY=~\\Music\\navidrome", &home), Some(music.clone()));
        }
        // Later launches read the file themselves. This copy has no server inside, so setup stops after the folder.
        assert!(prepare(p.clone(), home, None, None, None).is_err());
        assert!(music.is_dir());
        assert!(std::fs::read_to_string(&p.env).unwrap().starts_with(env), "their own line stays as they wrote it");
    }

    /// Setup runs again after an update. The drive with the music folder may not be connected just then: only downloads
    /// need it. A folder picked on the first screen that can't be made is still an error.
    #[test]
    fn an_installed_app_starts_without_the_drive_its_music_is_on() {
        let (p, home) = home_with_env("no-drive", "");
        let drives = home.join("drives");
        std::fs::write(&drives, "a file, so no folder can be made below it").unwrap();
        let music = drives.join("USB").join("Music");
        let r = prepare(p.clone(), home.clone(), Some(music.clone()), None, None);
        assert!(matches!(&r, Err(Fault::Failed(m)) if m.starts_with("file error")), "a first run: {r:?}");
        std::fs::write(&p.env, format!("TAPEDECK_LIBRARY={}\n", music.display())).unwrap();
        std::fs::create_dir_all(&p.runtime).unwrap();
        std::fs::write(p.runtime.join("RUNTIME.json"), r#"{"version":"0.6.0","build":"t1","arch":"test"}"#).unwrap();
        let r = prepare(p, home, None, None, None);
        assert!(r.is_ok(), "the app stops at the setup screen: {r:?}");
    }

    /// A first run (it began on the welcome) goes from sign-in to the onboarding's taste step, and writes the
    /// marker; the next launch of the same install shows no welcome and no onboarding.
    #[cfg(unix)] // uses `fake_bundle`, whose fake python is a shell script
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
        // On a Mac, "Keep my music on" is asked once before the first sign-in, in the onboarding's window too.
        if matches!(s.stage, Stage::KeepOn(_)) {
            assert!(s.covers_window());
            let _ = s.update(Msg::KeepOnToggle(false), &mut app); // "off" holds no power assertion in a test
            let _ = s.update(Msg::KeepOnContinue, &mut app);
        }
        assert_eq!(app.onboarding_step(), Some(OnboardStep::Taste));
        assert!(onboarded_marker(&p).exists() && tour_marker(&p).exists());
        assert!(!s.ready, "no ready card: the onboarding covers it");
        assert!(!s.covers_window(), "the setup's own screens are done; the player's onboarding has the window");

        assert_eq!(app.client().token(), Some("owner-token-0123456789"));

        let (mut again, _) = Setup::boot_at(home, Some(res), false, true);
        assert!(!again.welcomed && !again.covers_window(), "an existing install is never sent through it");
        // Its person signed in with a password: that session is used, not the env file's token.
        again.saved = || Some(tapedeck_ui::Session { base: local::local_base(local::DEFAULT_PORT), token: "rowan-session".into() });
        let _ = again.sign_in(&mut app);
        assert_eq!(app.client().token(), Some("rowan-session"));
    }

    /// A first run that quit after "Get started" picks the onboarding up again; an install that never started one
    /// (an existing user) is not sent through it.
    #[cfg(unix)] // uses `fake_bundle`, whose fake python is a shell script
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

    /// "Use a Tapedeck server on another computer instead" is one press on the first screen, and later starts show only the
    /// sign-in form. That form leads back to the first screen, for someone who wants the server on this computer after all.
    #[cfg(unix)] // uses `fake_bundle`, whose fake python is a shell script
    #[test]
    fn a_server_elsewhere_can_be_given_up_for_one_on_this_computer() {
        let (home, res) = fake_bundle("elsewhere");
        let (mut s, _) = Setup::boot_at(home.clone(), Some(res.clone()), false, false);
        let mut app = test_app();
        assert!(!s.can_set_up_here(), "the first screen is up");
        let _ = s.update(Msg::ConnectRemote, &mut app);
        assert!(!s.busy() && s.can_set_up_here(), "the sign-in form shows");

        let (mut again, _) = Setup::boot_at(home.clone(), Some(res), false, false);
        assert!(!again.busy() && again.can_set_up_here(), "and at the next start");
        let _ = again.update(Msg::SetUpHere, &mut app);
        assert!(matches!(&again.stage, Stage::Choose(c) if c.local) && again.covers_window(), "the first screen, as on a first start");
        assert!(!again.can_set_up_here());
        let _ = again.update(Msg::Continue, &mut app);
        assert!(matches!(again.stage, Stage::Working(_)), "\"Get started\" sets this computer up");

        local::write_mode(&local::paths(&home), Mode::Local).unwrap();
        let (own, _) = Setup::boot_at(home, None, false, false);
        assert!(!own.can_set_up_here(), "this computer has its own server");
    }

    /// Create Account pressed while the server still starts is kept, and sent once the server answers.
    #[cfg(unix)] // uses `fake_bundle`, whose fake python is a shell script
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

    /// The account form is filled in while the server starts. When it turns out that there is a login already (the data of an
    /// earlier install, a server of the person's own), or that nobody can say, what was typed is not dropped without a word.
    #[cfg(unix)] // uses `fake_bundle`, whose fake python is a shell script
    #[test]
    fn a_username_and_password_that_were_not_saved_are_not_dropped_without_a_word() {
        let (home, _) = fake_bundle("kept-login");
        let p = local::paths(&home);
        write_tokens(&p);
        let own_server = || Msg::Started(Ok(Prepared { reused: true, ..Default::default() }));
        let kept = || Msg::LoginChecked(Ok(Some("maya".into())));
        let unknown = || Msg::LoginChecked(Err(internal()));
        let setup = |typed: &[(Field, &str)], sent: bool, answer: Msg| {
            let (mut s, _) = Setup::boot_at(home.clone(), None, false, false);
            let mut app = test_app();
            s.keep_on = Some(false); // the question about sleep is another page
            s.stage = Stage::Working(Step::Starting);
            for (f, v) in typed {
                let _ = s.update(Msg::AccountField(*f, (*v).into()), &mut app);
            }
            if sent {
                let _ = s.update(Msg::CreateAccount, &mut app);
                assert!(s.form.queued, "the button says Creating");
            }
            let _ = s.update(answer, &mut app);
            assert!(!s.busy() && !s.form.touched(), "signed in, and no password is kept");
            match s.fault {
                Some(Fault::AccountNotSaved(why)) => Some(why),
                other => {
                    assert_eq!(other, None);
                    None
                }
            }
        };
        let whole = [(Field::Username, "rowan"), (Field::Password, "secret1"), (Field::Again, "secret1")];
        let why = setup(&whole, true, kept()).expect("rowan's password was neither saved nor refused");
        assert!(why.contains("sign in as maya"), "{why}");
        assert!(setup(&whole[..1], false, kept()).is_some(), "the page went away while they typed");
        assert_eq!(setup(&whole, true, own_server()).as_deref(), Some(OWN_SERVER_LOGIN));
        assert_eq!(setup(&whole, true, unknown()).as_deref(), Some(LOGIN_UNKNOWN));
        for answer in [kept(), own_server(), unknown()] {
            assert_eq!(setup(&[], false, answer), None, "nothing was typed");
        }

        // Saved, and setup runs again later (Try Again on a card about the server): nothing was lost, so nothing is said.
        let (mut s, _) = Setup::boot_at(home, None, false, false);
        let mut app = test_app();
        s.keep_on = Some(false);
        s.stage = Stage::Account;
        for (f, v) in whole {
            let _ = s.update(Msg::AccountField(f, v.into()), &mut app);
        }
        let _ = s.update(Msg::CreateAccount, &mut app);
        assert!(s.form.saving);
        let _ = s.update(Msg::AccountSaved(Ok("rowan".into())), &mut app);
        for answer in [Msg::LoginChecked(Ok(Some("rowan".into()))), unknown()] {
            let _ = s.update(Msg::TryAgain, &mut app);
            let _ = s.update(answer, &mut app);
            assert!(!s.busy());
            assert_eq!(s.fault, None, "rowan's password was saved");
        }
    }

    /// Try Again (or a second copy of the app) can unpack the same build while the first unpack runs: both finish
    /// with the one checked folder, and no half-written folder is left.
    #[cfg(unix)]
    #[test]
    fn two_unpacks_of_the_same_build_both_finish() {
        // The overlap is a few milliseconds wide, so the race runs 20 times, each in a fresh home.
        for i in 0..20 {
            let (home, res) = fake_bundle(&format!("twin-{i}"));
            let p = local::paths(&home);
            let a = Unpack::start(res.clone(), p.clone(), std::env::consts::ARCH);
            let b = Unpack::start(res, p.clone(), std::env::consts::ARCH);
            let (a, b) = (a.wait().unwrap(), b.wait().unwrap());
            assert_eq!(a, b);
            assert!(a.dir.join("bin/python3").is_file() && a.dir.join("RUNTIME.json").is_file());
            let root = a.dir.parent().unwrap();
            let partials: Vec<_> = std::fs::read_dir(root).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().contains(".partial")).collect();
            assert!(partials.is_empty(), "run {i} left behind: {partials:?}");
        }
    }

    /// Review finding 2: a prepare step that fails before it waits on the unpack (port busy, say) keeps the unpack,
    /// so Try Again waits on the same one instead of starting a second tar next to it. A failed unpack is dropped,
    /// so Try Again unpacks afresh.
    #[cfg(unix)]
    #[test]
    fn try_again_reuses_the_running_unpack() {
        let (home, res) = fake_bundle("try-again");
        let (mut s, _) = Setup::boot_at(home, Some(res), false, false);
        let first = s.unpack.clone().expect("unpack started at boot");
        s.prepare_failed(Fault::PortBusy);
        assert!(s.unpack.as_ref().is_some_and(|u| Arc::ptr_eq(u, &first)), "kept after an early fault");
        let _ = s.run();
        assert!(s.unpack.as_ref().is_some_and(|u| Arc::ptr_eq(u, &first)), "Try Again reuses it");
        first.wait().unwrap();
        s.prepare_failed(Fault::PortBusy);
        assert!(s.unpack.as_ref().is_some_and(|u| Arc::ptr_eq(u, &first)), "a finished, still staged unpack is kept");

        let (home, res) = fake_bundle("try-again-broken");
        let (archive, _) = local::runtime_files(&res, std::env::consts::ARCH).unwrap();
        std::fs::write(archive, vec![7u8; 1000]).unwrap();
        let (mut s, _) = Setup::boot_at(home, Some(res), false, false);
        assert!(s.unpack.clone().unwrap().wait().is_err());
        s.prepare_failed(Fault::Failed("tar".into()));
        assert!(s.unpack.is_none(), "a failed unpack is not reused");
    }

    #[test]
    fn desktop_actions_map_to_menu_actions_and_sync_state() {
        use tapedeck_ui::DesktopAction as D;
        assert_eq!(map_desktop_action(D::CheckUpdates), menu::Action::CheckUpdates);
        assert_eq!(map_desktop_action(D::ShowLog), menu::Action::ShowLog);
        assert_eq!(map_desktop_action(D::RestartServer), menu::Action::Restart);
        assert_eq!(map_desktop_action(D::RemoveServer), menu::Action::Remove);
        assert_eq!(map_desktop_action(D::About), menu::Action::About);

        let home = std::env::temp_dir().join(format!("tapedeck-setup-desktop-menu-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&home);
        let (mut s, _) = Setup::boot_at(home, None, true, true);
        assert!(!s.is_local());
        assert_eq!(s.lan_address(), None);
        s.mode = Some(Mode::Local);
        s.lan = Some("http://192.168.1.9:4540".into());
        assert!(s.is_local());
        assert_eq!(s.lan_address(), Some("http://192.168.1.9:4540"));
        assert!(s.desktop_action(D::CheckUpdates).units() > 0);
        // About and remote Remove run asynchronously (non-blocking task returned without opening a modal here).
        assert!(s.desktop_action(D::About).units() > 0);

        // Local Remove confirms asynchronously, guards duplicate clicks, and honors cancel vs confirm.
        assert!(!s.confirming_remove && !s.removing);
        assert!(s.desktop_action(D::RemoveServer).units() > 0);
        assert!(s.confirming_remove && !s.removing);
        assert_eq!(s.desktop_action(D::RemoveServer).units(), 0, "second click while dialog is open is ignored");

        let mut app = test_app();
        assert_eq!(s.update(Msg::RemoveConfirmed(None), &mut app).units(), 0, "cancel leaves server alone");
        assert!(!s.confirming_remove && !s.removing);

        assert!(s.desktop_action(D::RemoveServer).units() > 0);
        assert!(s.confirming_remove);
        assert!(s.update(Msg::RemoveConfirmed(Some(false)), &mut app).units() > 0, "confirm starts uninstall task");
        assert!(!s.confirming_remove && s.removing);
        assert_eq!(s.desktop_action(D::RemoveServer).units(), 0, "second click while removing is ignored");

        // Remote mode: Remove returns an async info task without setting confirming_remove or removing.
        s.mode = Some(Mode::Remote);
        s.removing = false;
        assert!(s.desktop_action(D::RemoveServer).units() > 0);
        assert!(!s.confirming_remove && !s.removing);
        // So do the menu bar's own notes, and an uninstall that failed.
        for a in [menu::Action::Power, menu::Action::IntelNote] {
            assert!(s.menu_action(a).units() > 0, "{a:?}");
        }
        assert!(s.update(Msg::Removed(Err("denied".into())), &mut app).units() > 0);
    }
}
