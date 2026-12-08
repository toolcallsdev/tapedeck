//! The local server: unpack the bundled runtime outside the app, run it as a per-user launchd agent,
//! check it, and remove it again. Nothing durable points into the app bundle (it can be translocated).
//!
//! Files (the server's own defaults, so a later CLI install shares them):
//!   ~/Library/Application Support/Tapedeck/{mode.json, runtime/<build>-<arch>/, runtime/current -> <build>-<arch>}
//!   ~/Library/LaunchAgents/com.tapedeck.app.server.plist
//!   ~/Library/Logs/Tapedeck/server.log
//!   ~/.config/tapedeck/env (0600), ~/.local/share/tapedeck (or TAPEDECK_DATA)
use std::ffi::CString;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use std::{fmt, fs};
use tapedeck_ui::{Session, SessionStore};

pub const LABEL: &str = "com.tapedeck.app.server";
pub const BUNDLE_ID: &str = "com.tapedeck.player";
/// The port setup tries first. When another program holds it (Tailscale `serve` on the same port, for example),
/// setup takes the next free port up to `LAST_PORT` and saves it in Application Support, so the agent, the app and
/// the address phones open all keep using it.
pub const DEFAULT_PORT: u16 = 4540;
pub const LAST_PORT: u16 = 4560;
/// Child env names that make the CLI treat the caller as an agent (`cli.py` `scope()`).
const AGENT_VARS: [&str; 3] = ["CLAUDECODE", "AI_AGENT", "TAPEDECK_SCOPE"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Local,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortState {
    Free,
    Tapedeck,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalError {
    Io(String),
    /// The unpacked runtime failed its import check; nothing was switched.
    Runtime(String),
    Tokens(String),
    /// `launchctl` refused; `disabled` is true when the user switched the item off in Login Items.
    Launchd { disabled: bool, msg: String },
    NotHealthy,
    /// `TAPEDECK_DATA` is, or holds, the home folder or the music library, so it is not moved to the Trash.
    UnsafeData(String),
    /// The runtime unpack was stopped (the person chose "Connect to a server", or a server was already running).
    Cancelled,
}

impl fmt::Display for LocalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LocalError::Io(m) => write!(f, "file error: {m}"),
            LocalError::Runtime(m) => write!(f, "runtime check failed: {m}"),
            LocalError::Tokens(m) => write!(f, "token setup failed: {m}"),
            LocalError::Launchd { msg, .. } => write!(f, "launchctl: {msg}"),
            LocalError::NotHealthy => write!(f, "the server did not answer"),
            LocalError::UnsafeData(d) => {
                write!(f, "its data folder {d} is or holds your home folder or music folder, so nothing was removed")
            }
            LocalError::Cancelled => write!(f, "the server unpack was stopped"),
        }
    }
}

impl From<io::Error> for LocalError {
    fn from(e: io::Error) -> Self {
        LocalError::Io(e.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub support: PathBuf,
    /// `…/runtime/current`
    pub runtime: PathBuf,
    pub plist: PathBuf,
    pub log: PathBuf,
    pub env: PathBuf,
    /// The server's data folder (`~/.local/share/tapedeck` unless the env file sets `TAPEDECK_DATA`).
    pub data: PathBuf,
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn paths(home: &Path) -> Paths {
    let support = home.join("Library/Application Support/Tapedeck");
    Paths {
        runtime: support.join("runtime/current"),
        support,
        plist: home.join(format!("Library/LaunchAgents/{LABEL}.plist")),
        log: home.join("Library/Logs/Tapedeck/server.log"),
        env: home.join(".config/tapedeck/env"),
        data: home.join(".local/share/tapedeck"),
    }
}

fn port_file(p: &Paths) -> PathBuf {
    p.support.join("port")
}

/// The saved port, or `DEFAULT_PORT` before the first setup (or when the file holds anything else).
pub fn port(p: &Paths) -> u16 {
    fs::read_to_string(port_file(p))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|n| (DEFAULT_PORT..=LAST_PORT).contains(n))
        .unwrap_or(DEFAULT_PORT)
}

pub fn save_port(p: &Paths, port: u16) -> std::io::Result<()> {
    fs::create_dir_all(&p.support)?;
    fs::write(port_file(p), format!("{port}\n"))
}

/// The first port from `DEFAULT_PORT` to `LAST_PORT` that `state` reports free.
pub fn free_port(state: impl Fn(u16) -> PortState) -> Option<u16> {
    (DEFAULT_PORT..=LAST_PORT).find(|&n| state(n) == PortState::Free)
}

/// The app always talks to the server over loopback; phones use the LAN address.
pub fn local_base(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn mode_file(p: &Paths) -> PathBuf {
    p.support.join("mode.json")
}

pub fn read_mode(p: &Paths) -> Option<Mode> {
    let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(mode_file(p)).ok()?).ok()?;
    match v["mode"].as_str()? {
        "local" => Some(Mode::Local),
        "remote" => Some(Mode::Remote),
        _ => None,
    }
}

pub fn write_mode(p: &Paths, m: Mode) -> io::Result<()> {
    fs::create_dir_all(&p.support)?;
    let s = match m {
        Mode::Local => "local",
        Mode::Remote => "remote",
    };
    fs::write(mode_file(p), format!("{{\"mode\":\"{s}\"}}\n"))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The launchd agent. Binds 0.0.0.0 so phones on the same Wi-Fi can reach it (owner decision 2026-12-03);
/// every /api path except health and login, and /mcp, still needs a token.
pub fn agent_plist(p: &Paths) -> String {
    let rt = xml_escape(&p.runtime.to_string_lossy());
    let support = xml_escape(&p.support.to_string_lossy());
    let log = xml_escape(&p.log.to_string_lossy());
    let port = port(p);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>AssociatedBundleIdentifiers</key><string>{BUNDLE_ID}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{rt}/bin/python3</string>
    <string>-I</string>
    <string>-c</string>
    <string>from tapedeck.cli import main; main(["serve", "--host", "0.0.0.0", "--port", "{port}"])</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>{rt}/bin:/usr/bin:/bin</string>
    <key>SSL_CERT_FILE</key><string>{rt}/lib/python3.13/site-packages/certifi/cacert.pem</string>
  </dict>
  <key>WorkingDirectory</key><string>{support}</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>10</integer>
  <key>StandardOutPath</key><string>{log}</string>
  <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>
"#
    )
}

fn env_value<'a>(env_text: &'a str, key: &str) -> Option<&'a str> {
    env_text.lines().filter(|l| !l.trim_start().starts_with('#')).find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim().trim_start_matches("export ").trim() == key).then(|| v.trim().trim_matches(|c| c == '"' || c == '\''))
    })
}

/// Keeps every existing line byte for byte; adds `TAPEDECK_LIBRARY` only when it is missing.
pub fn merge_env(existing: Option<&str>, library: &Path) -> String {
    let mut out = existing.unwrap_or("").to_owned();
    if env_value(&out, "TAPEDECK_LIBRARY").is_some_and(|v| !v.is_empty()) {
        return out;
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!("TAPEDECK_LIBRARY={}\n", library.to_string_lossy()));
    out
}

pub fn library_of(env_text: &str) -> Option<PathBuf> {
    env_value(env_text, "TAPEDECK_LIBRARY").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The runtime archive and its runtime.json in `Contents/Resources` for a CPU (`std::env::consts::ARCH`).
/// The universal app carries one runtime per CPU; build-dmg.sh names them `runtime-arm64.*` and `runtime-x86_64.*`.
pub fn runtime_files(resources: &Path, arch: &str) -> Option<(PathBuf, PathBuf)> {
    let name = match arch {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        _ => return None,
    };
    Some((resources.join(format!("runtime-{name}.tar.xz")), resources.join(format!("runtime-{name}.json"))))
}

/// `<build>-<arch>`: the installed runtime's folder name and the stamp `needs_runtime_update` compares, so a Mac that
/// changes CPU (a Migration Assistant move from Intel to Apple silicon) unpacks its own runtime again.
pub fn runtime_stamp(runtime_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(runtime_json).ok()?;
    let build = v["build"].as_str().filter(|b| !b.is_empty())?;
    let arch = v["arch"].as_str().filter(|a| !a.is_empty())?;
    Some(format!("{build}-{arch}"))
}

/// Shown to Intel Macs only (owner decision 2026-12-03): the x86_64 runtime carries cryptography 48.0.1.
pub const INTEL_NOTE: &str = "Intel Mac note: newer versions of a security library that Tapedeck uses (cryptography) no longer support Intel Macs, so this copy uses version 48.0.1. That version has known security advisories. Your music and server stay on your own network, but on an Apple Silicon Mac Tapedeck uses the current version.";

/// `installed`: the unpacked runtime's RUNTIME.json; `cpu`: `std::env::consts::ARCH`. Either one being x86_64 shows
/// the note, so a runtime/CPU mismatch cannot hide it.
pub fn intel_note(installed: Option<&str>, cpu: &str) -> Option<&'static str> {
    let runtime_arch = installed
        .and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok())
        .and_then(|v| v["arch"].as_str().map(str::to_owned));
    (cpu == "x86_64" || runtime_arch.as_deref() == Some("x86_64")).then_some(INTEL_NOTE)
}

/// True when nothing is installed, or the bundled runtime is a different build or for a different CPU.
pub fn needs_runtime_update(bundled: &str, installed: Option<&str>) -> bool {
    match (runtime_stamp(bundled), installed.and_then(runtime_stamp)) {
        (Some(b), Some(i)) => b != i,
        _ => true,
    }
}

pub fn owner_token(env_text: &str) -> Option<String> {
    env_value(env_text, "TAPEDECK_OWNER_TOKEN").filter(|v| !v.is_empty()).map(str::to_owned)
}

/// Write the env file (0600, folder 0700) after merging in the library folder.
pub fn write_env(p: &Paths, library: &Path) -> Result<(), LocalError> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let existing = fs::read_to_string(&p.env).ok();
    let text = merge_env(existing.as_deref(), library);
    if let Some(dir) = p.env.parent() {
        fs::create_dir_all(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    if existing.as_deref() != Some(text.as_str()) {
        let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&p.env)?;
        f.write_all(text.as_bytes())?;
    }
    fs::set_permissions(&p.env, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

fn runtime_root(p: &Paths) -> PathBuf {
    p.support.join("runtime")
}

/// The build folder `runtime/current` points at.
pub fn current_build(p: &Paths) -> Option<String> {
    fs::read_link(&p.runtime).ok()?.file_name()?.to_str().map(str::to_owned)
}

/// Point `runtime/current` at `build` in one rename, so the agent never sees a missing link.
pub fn point_current(p: &Paths, build: &str) -> Result<(), LocalError> {
    let next = runtime_root(p).join("current.next");
    if fs::symlink_metadata(&next).is_ok() {
        fs::remove_file(&next)?; // our own temporary link, never user data
    }
    std::os::unix::fs::symlink(build, &next)?;
    fs::rename(&next, &p.runtime)?;
    Ok(())
}

fn strip_quarantine(path: &Path) {
    // `/usr/bin/tar` copies the archive's quarantine onto every file and the target folder (U0, 2026-12-03).
    if let Ok(c) = CString::new(path.as_os_str().as_encoded_bytes()) {
        // SAFETY: both arguments are valid NUL-terminated strings for the call's duration.
        unsafe { libc::removexattr(c.as_ptr(), c"com.apple.quarantine".as_ptr(), libc::XATTR_NOFOLLOW) };
    }
    if let Ok(md) = fs::symlink_metadata(path)
        && md.is_dir()
        && let Ok(rd) = fs::read_dir(path)
    {
        for e in rd.flatten() {
            strip_quarantine(&e.path());
        }
    }
}

fn has_quarantine(path: &Path) -> bool {
    let Ok(c) = CString::new(path.as_os_str().as_encoded_bytes()) else { return false };
    // SAFETY: a null buffer with size 0 only asks for the attribute's length.
    let n = unsafe {
        libc::getxattr(c.as_ptr(), c"com.apple.quarantine".as_ptr(), std::ptr::null_mut(), 0, 0, libc::XATTR_NOFOLLOW)
    };
    n >= 0
}

fn quarantined_anywhere(path: &Path) -> bool {
    if has_quarantine(path) {
        return true;
    }
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
        && fs::read_dir(path).is_ok_and(|rd| rd.flatten().any(|e| quarantined_anywhere(&e.path())))
}

fn python(runtime: &Path) -> Command {
    let mut c = Command::new(runtime.join("bin/python3"));
    for v in AGENT_VARS {
        c.env_remove(v);
    }
    c
}

fn to_trash(path: &Path) -> Result<(), LocalError> {
    if fs::symlink_metadata(path).is_err() {
        return Ok(());
    }
    if cfg!(test) {
        // Tests never fill the real Trash: they delete, and only inside the temp folder.
        let tmp = fs::canonicalize(std::env::temp_dir())?;
        assert!(resolved(path).starts_with(&tmp), "test tried to trash {}", path.display());
        if fs::symlink_metadata(path)?.is_dir() { fs::remove_dir_all(path)? } else { fs::remove_file(path)? }
        return Ok(());
    }
    use trash::macos::{DeleteMethod, TrashContextExtMacos};
    let mut ctx = trash::TrashContext::default();
    ctx.set_delete_method(DeleteMethod::NsFileManager);
    ctx.delete(path).map_err(|e| LocalError::Io(format!("{}: {e}", path.display())))
}

/// Installing the runtime for `arch` (`std::env::consts::ARCH`) is two steps: `stage_runtime` unpacks and checks it
/// (safe to run before the person continues), then `activate_runtime` stops the old server, moves it to
/// `runtime/<build>-<arch>`, switches `current`, and keeps only the previous build. The old server keeps running if
/// the new runtime fails its check.
///
/// A runtime unpacked and checked in `runtime/<build>.staged`, not yet in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub build: String,
    pub dir: PathBuf,
}

/// `Unpack::progress` values past the unpack's 0..=1000 (per mille of the archive read by tar).
const CHECKING: u32 = 1001;
const STAGED: u32 = 1002;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Percent of the archive tar has read.
    Unpacking(u8),
    /// The import check (the first run of the new files, which macOS scans).
    Checking,
    Done,
}

fn progress_of(v: u32) -> Progress {
    match v {
        CHECKING => Progress::Checking,
        STAGED.. => Progress::Done,
        n => Progress::Unpacking((n.min(1000) / 10) as u8),
    }
}

/// How many of tar's last stderr lines an unpack error keeps, so the fault card's Try Again stays on screen.
const TAR_ERR_LINES: usize = 3;

/// The last `n` non-empty lines of `text`.
fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// `tar -xJf -` with the archive fed over a pipe, so `progress` can count what tar has read. (Reading from a pipe
/// also keeps tar from copying the archive's quarantine onto every file.)
fn untar(archive: &Path, into: &Path, progress: &AtomicU32, cancel: &AtomicBool) -> Result<(), LocalError> {
    let mut tar = Command::new("/usr/bin/tar");
    tar.args(["-xJf", "-", "-C"]).arg(into);
    untar_with(tar, archive, progress, cancel)
}

/// Feeds `archive` to `cmd`'s stdin. stderr is read on its own thread (a tar that fills the stderr pipe would
/// otherwise stop reading its input, and both sides would wait forever), and stdin is fed on another, so this
/// thread can kill the child as soon as `cancel` is set, even while a write is blocked.
fn untar_with(mut cmd: Command, archive: &Path, progress: &AtomicU32, cancel: &AtomicBool) -> Result<(), LocalError> {
    use std::process::Stdio;
    let total = fs::metadata(archive)?.len().max(1);
    let mut src = fs::File::open(archive)?;
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
    let (stdin, stderr) = (child.stdin.take(), child.stderr.take());
    let (status, feed_err, err_text) = std::thread::scope(|s| {
        let drain = s.spawn(move || {
            let mut text = Vec::new();
            if let Some(mut e) = stderr {
                let _ = e.read_to_end(&mut text);
            }
            text
        });
        let feed = s.spawn(move || -> Option<io::Error> {
            let mut stdin = stdin?;
            let mut buf = vec![0u8; 1 << 16];
            let mut sent = 0u64;
            while !cancel.load(Ordering::Relaxed) {
                let n = match src.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) => return Some(e),
                };
                // A tar that stopped early closes the pipe; its own message says why.
                if stdin.write_all(&buf[..n]).is_err() {
                    break;
                }
                sent += n as u64;
                progress.store((sent * 1000 / total) as u32, Ordering::Relaxed);
            }
            None
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Ok(st),
                Ok(None) if cancel.load(Ordering::Relaxed) => {
                    let _ = child.kill();
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(e);
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        (status, feed.join().ok().flatten(), drain.join().unwrap_or_default())
    });
    let status = status?;
    if cancel.load(Ordering::Relaxed) {
        return Err(LocalError::Cancelled);
    }
    // A failed read of the archive cut tar's input short; tar's complaint about that is only a symptom.
    if let Some(e) = feed_err {
        return Err(LocalError::Io(format!("reading the server archive: {e}")));
    }
    if !status.success() {
        let tail = last_lines(&String::from_utf8_lossy(&err_text), TAR_ERR_LINES);
        return Err(LocalError::Io(if tail.is_empty() { format!("tar: {status}") } else { format!("tar: {tail}") }));
    }
    Ok(())
}

/// Written inside a staged runtime only after it unpacked, lost its quarantine and passed the import check. A
/// `.staged` folder without it is never used.
const CHECKED: &str = ".checked";
static PARTIAL_SEQ: AtomicU32 = AtomicU32::new(0);

fn checked(dir: &Path) -> bool {
    dir.join(CHECKED).is_file()
}

/// True for `<build>.partial` (the name before each unpack had its own folder) and for
/// `<build>.partial.<pid>-<n>` whose process has ended (the app quit or crashed mid-unpack).
fn stale_partial(name: &str) -> bool {
    if name.ends_with(".partial") {
        return true;
    }
    let Some((_, tag)) = name.rsplit_once(".partial.") else { return false };
    match tag.split_once('-').and_then(|(pid, _)| pid.parse::<i32>().ok()) {
        Some(pid) if pid > 0 => !process_alive(pid),
        _ => true,
    }
}

/// This process counts as alive: its own unpacks remove their partial folders themselves.
fn process_alive(pid: i32) -> bool {
    if u32::try_from(pid) == Ok(std::process::id()) {
        return true;
    }
    // SAFETY: signal 0 sends nothing; it only asks whether the process exists.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    found || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Before an unpack: moves leftover partial folders of ended processes, other builds' staged runtimes, and this
/// build's staged folder when it lacks `CHECKED` to the Trash. Never `current`, an installed build or a partial
/// folder another running unpack is writing.
fn sweep_stale(root: &Path, build: &str) {
    let Ok(rd) = fs::read_dir(root) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let stale = match name.strip_suffix(".staged") {
            Some(b) => b != build || !checked(&e.path()),
            None => stale_partial(&name),
        };
        if stale {
            let _ = to_trash(&e.path());
        }
    }
}

/// Unpack and check the bundled runtime into `runtime/<build>.staged` without touching the running server or
/// `current`, so it can run while the person is still on the first setup screen. Each unpack writes its own
/// `<build>.partial.<pid>-<n>` folder; a checked `.staged` folder (from an earlier run, or from another unpack that
/// finished first) is used as it is. `cancel` stops the unpack and moves its partial folder to the Trash.
pub fn stage_runtime(
    bundle_resources: &Path,
    p: &Paths,
    arch: &str,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Staged, LocalError> {
    let (archive, meta) = runtime_files(bundle_resources, arch)
        .ok_or_else(|| LocalError::Io(format!("this copy of Tapedeck has no server for {arch} Macs")))?;
    let meta = fs::read_to_string(meta)?;
    let build = runtime_stamp(&meta).ok_or_else(|| LocalError::Runtime("runtime json has no build or arch".into()))?;
    let root = runtime_root(p);
    fs::create_dir_all(&root)?;
    let staged = Staged { dir: root.join(format!("{build}.staged")), build };
    if checked(&staged.dir) {
        progress.store(STAGED, Ordering::Relaxed);
        return Ok(staged);
    }
    sweep_stale(&root, &staged.build);
    let seq = PARTIAL_SEQ.fetch_add(1, Ordering::Relaxed);
    let partial = root.join(format!("{}.partial.{}-{seq}", staged.build, std::process::id()));
    fs::create_dir_all(&partial)?;
    if let Err(e) = fill_partial(&archive, &partial, progress, cancel) {
        let _ = to_trash(&partial);
        return Err(e);
    }
    if let Err(e) = fs::rename(&partial, &staged.dir) {
        // Another unpack (Try Again, a second copy of the app) finished first: keep its folder, drop ours.
        let _ = to_trash(&partial);
        if !checked(&staged.dir) {
            return Err(e.into());
        }
    }
    progress.store(STAGED, Ordering::Relaxed);
    Ok(staged)
}

/// Unpack into `partial`, strip the quarantine, run the import check, then write `CHECKED`.
fn fill_partial(archive: &Path, partial: &Path, progress: &AtomicU32, cancel: &AtomicBool) -> Result<(), LocalError> {
    untar(archive, partial, progress, cancel)?;
    progress.store(CHECKING, Ordering::Relaxed);
    strip_quarantine(partial);
    if quarantined_anywhere(partial) {
        return Err(LocalError::Io("could not remove quarantine from the runtime".into()));
    }
    // A runtime that cannot even start Python failed its check too, so F8 keeps the previous one.
    let smoke = python(partial)
        .args(["-I", "-c", "import tapedeck.server"])
        .output()
        .map_err(|e| LocalError::Runtime(format!("could not start the server's Python: {e}")))?;
    if !smoke.status.success() {
        let err = String::from_utf8_lossy(&smoke.stderr);
        return Err(LocalError::Runtime(err.lines().last().unwrap_or("import failed").to_owned()));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(LocalError::Cancelled);
    }
    fs::write(partial.join(CHECKED), "")?;
    Ok(())
}

/// Moves a staged runtime nobody will use (the person chose "Connect to a server") to the Trash.
pub fn discard_staged(s: &Staged) -> Result<(), LocalError> {
    to_trash(&s.dir)
}

/// True when the bundle carries a runtime for this CPU that differs from the installed one.
pub fn runtime_needed(bundle_resources: &Path, p: &Paths, arch: &str) -> bool {
    let Some((_, meta)) = runtime_files(bundle_resources, arch) else { return false };
    let Ok(bundled) = fs::read_to_string(meta) else { return false };
    needs_runtime_update(&bundled, fs::read_to_string(p.runtime.join("RUNTIME.json")).ok().as_deref())
}

/// `stage_runtime` on its own thread: started when the app opens, waited for once the person clicks Continue.
pub struct Unpack {
    progress: AtomicU32,
    cancel: AtomicBool,
    result: Mutex<Option<Result<Staged, LocalError>>>,
    done: Condvar,
    pub started: Instant,
}

impl Unpack {
    pub fn start(bundle_resources: PathBuf, p: Paths, arch: &'static str) -> Arc<Self> {
        let u = Arc::new(Unpack {
            progress: AtomicU32::new(0),
            cancel: AtomicBool::new(false),
            result: Mutex::new(None),
            done: Condvar::new(),
            started: Instant::now(),
        });
        let worker = Arc::clone(&u);
        std::thread::spawn(move || {
            let r = stage_runtime(&bundle_resources, &p, arch, &worker.progress, &worker.cancel);
            let took = worker.started.elapsed().as_secs_f32();
            let what = match &r {
                Ok(_) => "unpacked and checked",
                Err(LocalError::Cancelled) => "unpack stopped",
                Err(_) => "unpack failed",
            };
            eprintln!("setup: runtime {what} in {took:.1} s");
            *worker.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            worker.done.notify_all();
        });
        u
    }

    pub fn progress(&self) -> Progress {
        progress_of(self.progress.load(Ordering::Relaxed))
    }

    /// Blocks until the unpack ends. Run it off the UI thread.
    pub fn wait(&self) -> Result<Staged, LocalError> {
        let mut r = self.result.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(r) = r.as_ref() {
                return r.clone();
            }
            r = self.done.wait(r).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// True while a later `wait` can still give a usable runtime: the unpack runs, or it finished and its checked
    /// folder is still staged. Try Again waits on such an unpack instead of starting a second one.
    pub fn reusable(&self) -> bool {
        if self.cancel.load(Ordering::Relaxed) {
            return false;
        }
        match &*self.result.lock().unwrap_or_else(|e| e.into_inner()) {
            None => true,
            Some(Ok(s)) => checked(&s.dir),
            Some(Err(_)) => false,
        }
    }

    /// Stops a running unpack (tar is killed, its partial folder goes to the Trash), and moves a finished one's
    /// staged runtime to the Trash, on its own thread because an import check under way can take a few seconds.
    pub fn discard(self: &Arc<Self>) -> std::thread::JoinHandle<()> {
        self.cancel.store(true, Ordering::Relaxed);
        let u = Arc::clone(self);
        std::thread::spawn(move || {
            if let Ok(s) = u.wait() {
                let _ = discard_staged(&s);
            }
        })
    }
}

/// Stop the old server, move the staged runtime to `runtime/<build>`, switch `current`, and keep only the
/// previous build.
pub fn activate_runtime(p: &Paths, staged: &Staged) -> Result<(), LocalError> {
    let (root, build) = (runtime_root(p), staged.build.clone());
    let dest = root.join(&build);
    let previous = current_build(p);
    if previous.as_deref() != Some(build.as_str()) {
        to_trash(&dest)?;
    }
    // The server must not run from files that are being replaced (it would keep a deleted certifi path).
    bootout_and_wait(p)?;
    if previous.as_deref() == Some(build.as_str()) {
        to_trash(&dest)?;
    }
    fs::rename(&staged.dir, &dest)?;
    point_current(p, &build)?;
    for e in fs::read_dir(&root)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let live_partial = name.contains(".partial.") && !stale_partial(&name);
        let keep = name == "current" || name == build || Some(&name) == previous.as_ref() || live_partial;
        if !keep {
            to_trash(&e.path())?;
        }
    }
    Ok(())
}

/// Runs `tapedeck token --init` with the runtime: adds missing tokens to the env file, never prints them.
/// Skips spawning Python when the env file already has an owner token.
/// Both tokens set, at least 16 characters, and different: what `tapedeck serve` needs to start.
fn tokens_complete(env_text: &str) -> bool {
    match (owner_token(env_text), env_value(env_text, "TAPEDECK_AGENT_TOKEN")) {
        (Some(o), Some(a)) => o.len() >= 16 && a.len() >= 16 && o != a,
        _ => false,
    }
}

pub fn init_tokens(p: &Paths) -> Result<(), LocalError> {
    if let Ok(text) = fs::read_to_string(&p.env)
        && tokens_complete(&text)
    {
        return Ok(());
    }
    let out = python(&p.runtime)
        .args(["-I", "-c", "from tapedeck.cli import main; main(['token','--init'])"])
        .output()?;
    if !out.status.success() {
        return Err(LocalError::Tokens(String::from_utf8_lossy(&out.stderr).trim().to_owned()));
    }
    let text = fs::read_to_string(&p.env)?;
    if owner_token(&text).is_none() {
        return Err(LocalError::Tokens("no owner token in the env file".into()));
    }
    Ok(())
}

/// Loads the env file the app wrote (it may move the data folder), then runs `body` with the server's Store.
const STORE_PRELUDE: &str = "import sys\nfrom pathlib import Path\nfrom tapedeck import config\nconfig.load_env_file(Path(sys.argv[1]))\nfrom tapedeck.store import Store\n";

/// Python for the two login helpers: the launchd server reads only the env file, so these must too.
fn store_python(p: &Paths) -> Command {
    let mut c = python(&p.runtime);
    c.env_remove("TAPEDECK_DATA").env_remove("TAPEDECK_LIBRARY");
    c
}

/// The owner's sign-in username, or `None` while the owner has no username and password yet.
pub fn owner_login(p: &Paths) -> Result<Option<String>, LocalError> {
    let code = format!("{STORE_PRELUDE}print(Store().login_for('owner') or '')");
    let out = store_python(p).args(["-I", "-c", &code]).arg(&p.env).output()?;
    if !out.status.success() {
        return Err(LocalError::Tokens(String::from_utf8_lossy(&out.stderr).trim().to_owned()));
    }
    let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Ok((!name.is_empty()).then_some(name))
}

/// Gives the owner account a username and password with the server's own rules. `Err` is a sentence to show
/// under the form ("username 'x' is taken", "passwords need at least 6 characters"). The password goes over
/// stdin, never on the command line.
pub fn set_owner_login(p: &Paths, username: &str, password: &str) -> Result<(), String> {
    use std::io::Write;
    let code = format!(
        "{STORE_PRELUDE}try:\n    Store().set_login('owner', sys.argv[2], sys.stdin.readline().rstrip('\\n'))\nexcept ValueError as e:\n    sys.exit(str(e))"
    );
    let mut child = store_python(p)
        .args(["-I", "-c", &code])
        .arg(&p.env)
        .arg(username)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        // A Python that died on start-up closes stdin early; its stderr below says why, not "Broken pipe".
        let _ = stdin.write_all(format!("{password}\n").as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let line = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Tapedeck couldn't save the account").trim();
    let mut msg = line.to_owned();
    if let Some(first) = msg.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    Err(msg)
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }
}

fn launchctl(args: &[&str]) -> io::Result<std::process::Output> {
    Command::new("/bin/launchctl").args(args).output()
}

fn service() -> String {
    format!("gui/{}/{LABEL}", uid())
}

pub fn is_loaded() -> bool {
    launchctl(&["print", &service()]).is_ok_and(|o| o.status.success())
}

/// True when the user switched the background item off in System Settings → General → Login Items.
pub fn is_disabled() -> bool {
    let Ok(o) = launchctl(&["print-disabled", &format!("gui/{}", uid())]) else { return false };
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .any(|l| l.contains(&format!("\"{LABEL}\"")) && (l.contains("disabled") || l.contains("true")) && !l.contains("enabled"))
}

pub fn bootout_and_wait(_p: &Paths) -> Result<(), LocalError> {
    if !is_loaded() {
        return Ok(());
    }
    let _ = launchctl(&["bootout", &service()]);
    // `bootout` returns before the job is gone; bootstrapping too early fails with exit 5.
    let start = Instant::now();
    while is_loaded() {
        if start.elapsed() > Duration::from_secs(30) {
            return Err(LocalError::Launchd { disabled: false, msg: "the old server did not stop within 30 s".into() });
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

pub fn bootstrap(p: &Paths) -> Result<(), LocalError> {
    use std::os::unix::fs::PermissionsExt;
    bootout_and_wait(p)?;
    if let Some(dir) = p.plist.parent() {
        fs::create_dir_all(dir)?;
    }
    if let Some(dir) = p.log.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&p.plist, agent_plist(p))?;
    fs::set_permissions(&p.plist, fs::Permissions::from_mode(0o644))?;
    let o = launchctl(&["bootstrap", &format!("gui/{}", uid()), &p.plist.to_string_lossy()])?;
    if o.status.success() {
        return Ok(());
    }
    Err(LocalError::Launchd {
        disabled: is_disabled(),
        msg: format!("bootstrap exit {:?}: {}", o.status.code(), String::from_utf8_lossy(&o.stderr).trim()),
    })
}

pub fn restart() -> Result<(), LocalError> {
    let o = launchctl(&["kickstart", "-k", &service()])?;
    if o.status.success() {
        Ok(())
    } else {
        Err(LocalError::Launchd { disabled: is_disabled(), msg: String::from_utf8_lossy(&o.stderr).trim().to_owned() })
    }
}

/// One small HTTP/1.0 request over loopback. `None` when nothing answers.
fn http_get(addr: SocketAddr, path: &str, token: Option<&str>) -> Option<(u16, String)> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(3))).ok()?;
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    write!(s, "GET {path} HTTP/1.0\r\nHost: {addr}\r\n{auth}Connection: close\r\n\r\n").ok()?;
    let mut buf = Vec::new();
    s.take(1 << 20).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let code = head.split_whitespace().nth(1)?.parse().ok()?;
    Some((code, body.to_owned()))
}

fn loopback(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

fn is_tapedeck_health(port: u16) -> bool {
    http_get(loopback(port), "/api/health", None).is_some_and(|(code, body)| {
        code == 200
            && serde_json::from_str::<serde_json::Value>(&body).is_ok_and(|v| v["name"].as_str() == Some("tapedeck"))
    })
}

/// A process listening on a TCP port, as `lsof -F pu` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listener {
    pub pid: i32,
    pub uid: u32,
}

fn parse_lsof(out: &str) -> Vec<Listener> {
    let mut found = Vec::new();
    let mut pid = None;
    for l in out.lines() {
        if let Some(p) = l.strip_prefix('p') {
            pid = p.parse().ok();
        } else if let (Some(u), Some(pid)) = (l.strip_prefix('u'), pid)
            && let Ok(uid) = u.parse()
        {
            found.push(Listener { pid, uid });
        }
    }
    found
}

/// Who listens on `port`. Run as a normal user, `lsof` only sees this user's processes, so a listener owned by
/// another account shows up as nothing at all. (libc has `proc_pidfdinfo` but no `socket_fdinfo` to read it with.)
fn listeners(port: u16) -> Vec<Listener> {
    Command::new("/usr/sbin/lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fpu"])
        .output()
        .map(|o| parse_lsof(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

fn parse_job_pid(print: &str) -> Option<i32> {
    print.lines().find_map(|l| l.trim().strip_prefix("pid = ")?.trim().parse().ok())
}

/// The PID of our launchd job while it runs.
fn job_pid() -> Option<i32> {
    let o = launchctl(&["print", &service()]).ok().filter(|o| o.status.success())?;
    parse_job_pid(&String::from_utf8_lossy(&o.stdout))
}

/// The owner token may only go to a listener this user runs, and to our launchd job when that job runs.
/// Nothing found (nothing listening, or another account's process) is a no.
pub fn listener_is_ours(found: &[Listener], me: u32, job: Option<i32>) -> bool {
    !found.is_empty() && found.iter().all(|l| l.uid == me && job.is_none_or(|j| l.pid == j))
}

/// Checked before anything sends the owner token to `port`. Blocking (runs `lsof` and `launchctl`).
pub fn token_target_ok(port: u16) -> bool {
    listener_is_ours(&listeners(port), uid(), job_pid())
}

/// True when the server on `port` accepts this token (`/api/whoami` → 200). The token is sent only when the
/// listener passes `token_target_ok`.
pub fn token_works(port: u16, token: &str) -> bool {
    token_works_if(port, token, token_target_ok)
}

fn token_works_if(port: u16, token: &str, owner_ok: impl Fn(u16) -> bool) -> bool {
    owner_ok(port) && http_get(loopback(port), "/api/whoami", Some(token)).is_some_and(|(code, _)| code == 200)
}

pub fn healthy(port: u16) -> bool {
    is_tapedeck_health(port)
}

/// Poll `/api/health` until it says tapedeck, for at most `secs`. Blocking: run it off the UI thread.
pub fn wait_healthy(port: u16, secs: u64) -> Result<(), LocalError> {
    let start = Instant::now();
    let mut step_ms = 25u64;
    loop {
        if is_tapedeck_health(port) {
            return Ok(());
        }
        if start.elapsed() >= Duration::from_secs(secs) {
            return Err(LocalError::NotHealthy);
        }
        // A cold server answers ~1.5 s after launch; a 500 ms poll added up to half a second to setup, so the
        // backoff stops at 100 ms.
        std::thread::sleep(Duration::from_millis(step_ms));
        step_ms = (step_ms * 2).min(100);
    }
}

pub fn port_state(port: u16) -> PortState {
    if TcpStream::connect_timeout(&loopback(port), Duration::from_millis(500)).is_ok() {
        return if is_tapedeck_health(port) { PortState::Tapedeck } else { PortState::Other };
    }
    // Nothing on loopback; something could still hold the port on another address.
    match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
        Ok(_) => PortState::Free,
        Err(_) => PortState::Other,
    }
}

/// Moves the agent, its plist, the runtime and the logs to the Trash. With `delete_data`, also the env file
/// and the server's data folder. The music folder is never touched.
pub fn uninstall(p: &Paths, delete_data: bool) -> Result<(), LocalError> {
    let data = if delete_data { Some(data_to_trash(p, &home())?) } else { None };
    bootout_and_wait(p)?;
    to_trash(&p.plist)?;
    to_trash(&p.support)?;
    if let Some(logs) = p.log.parent() {
        to_trash(logs)?;
    }
    if let Some(data) = data {
        to_trash(&p.env)?;
        to_trash(&data)?;
    }
    Ok(())
}

/// The server's data folder that "Remove Server and My Data" moves to the Trash: `TAPEDECK_DATA` from the env
/// file, read the way the server reads it (`~` expanded like Python's `expanduser`, a relative path taken from the
/// agent's working folder). Refused when it is, or holds, the home folder, or when it is, holds or sits inside
/// the music library.
fn data_to_trash(p: &Paths, home: &Path) -> Result<PathBuf, LocalError> {
    let env = fs::read_to_string(&p.env).unwrap_or_default();
    let from_env = |key| env_value(&env, key).filter(|v| !v.is_empty()).map(|v| p.support.join(expand_user(v, home)));
    let data = from_env("TAPEDECK_DATA").unwrap_or_else(|| p.data.clone());
    let library = from_env("TAPEDECK_LIBRARY");
    let (d, h) = (resolved(&data), resolved(home));
    let unsafe_dir = within(&h, &d) || library.map(|l| resolved(&l)).is_some_and(|l| within(&l, &d) || within(&d, &l));
    if unsafe_dir {
        return Err(LocalError::UnsafeData(data.display().to_string()));
    }
    Ok(data)
}

/// Python's `os.path.expanduser`: `~` and `~/…` use `home`, `~name/…` uses that user's home folder, and a path
/// whose user does not exist is returned as it is.
fn expand_user(v: &str, home: &Path) -> PathBuf {
    let Some(rest) = v.strip_prefix('~') else { return PathBuf::from(v) };
    let (name, tail) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let base = if name.is_empty() { Some(home.to_path_buf()) } else { user_home(name) };
    match base {
        Some(b) => {
            let joined = format!("{}{tail}", b.to_string_lossy().trim_end_matches('/'));
            PathBuf::from(if joined.is_empty() { "/" } else { &joined })
        }
        None => PathBuf::from(v),
    }
}

fn user_home(name: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let c = CString::new(name).ok()?;
    let mut buf = vec![0 as libc::c_char; 4096];
    // SAFETY: getpwnam_r writes only into `pw` and `buf` (both outlive the call); `out` is null or points at `pw`.
    unsafe {
        let mut pw: libc::passwd = std::mem::zeroed();
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        if libc::getpwnam_r(c.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) != 0 || out.is_null() || pw.pw_dir.is_null() {
            return None;
        }
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(std::ffi::CStr::from_ptr(pw.pw_dir).to_bytes())))
    }
}

/// Symlinks resolved when the path exists; otherwise `.` and `..` removed by hand.
fn resolved(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        let mut out = PathBuf::new();
        for c in path.components() {
            match c {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    out.pop();
                }
                c => out.push(c),
            }
        }
        out
    })
}

/// `inner` is `outer` or sits inside it. Compared without case: the Mac's disks usually ignore case.
fn within(inner: &Path, outer: &Path) -> bool {
    let lower = |p: &Path| p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
    lower(inner).starts_with(&lower(outer))
}

/// Can this Mac reach YouTube Music? (TCP to music.youtube.com:443, 3 s.) Blocking.
pub fn online() -> bool {
    let Ok(addrs) = ("music.youtube.com", 443).to_socket_addrs() else { return false };
    addrs.into_iter().any(|a| TcpStream::connect_timeout(&a, Duration::from_secs(3)).is_ok())
}

fn is_private(ip: Ipv4Addr) -> bool {
    ip.is_private()
}

/// This Mac's Wi-Fi/Ethernet IPv4 address, read from the interfaces at runtime (private ranges first).
pub fn lan_ip() -> Option<Ipv4Addr> {
    let mut found: Vec<(String, Ipv4Addr)> = Vec::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `ifap` with a list we walk read-only and free once with freeifaddrs.
    unsafe {
        if libc::getifaddrs(&mut ifap) != 0 {
            return None;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null() && i32::from((*ifa.ifa_addr).sa_family) == libc::AF_INET {
                let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                let up = ifa.ifa_flags & (libc::IFF_UP as u32) != 0;
                if up && !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified() {
                    found.push((name, ip));
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    found.sort_by_key(|(name, ip)| (!name.starts_with("en"), !is_private(*ip), name.clone()));
    found.first().map(|(_, ip)| *ip)
}

/// What a phone on the same Wi-Fi opens, e.g. `http://<lan ip>:4540`.
pub fn lan_address(port: u16) -> Option<String> {
    lan_ip().map(|ip| format!("http://{ip}:{port}"))
}

/// Remote mode: the Keychain, as before. Local mode: the owner token from the env file, never copied
/// into the Keychain; signing out forgets it for this run only. No session is handed out while port 4540 is held
/// by a process that fails `token_target_ok`; setup then shows the port-busy screen.
pub struct DesktopStore {
    inner: Box<dyn SessionStore>,
    paths: Paths,
    signed_out: AtomicBool,
    owner_ok: fn(u16) -> bool,
}

impl DesktopStore {
    pub fn new(inner: Box<dyn SessionStore>) -> Self {
        Self { inner, paths: paths(&home()), signed_out: AtomicBool::new(false), owner_ok: token_target_ok }
    }

    fn local(&self) -> bool {
        read_mode(&self.paths) == Some(Mode::Local)
    }
}

impl SessionStore for DesktopStore {
    fn load(&self) -> Option<Session> {
        if !self.local() {
            return self.inner.load();
        }
        let port = port(&self.paths);
        if self.signed_out.load(Ordering::Relaxed) || !(self.owner_ok)(port) {
            return None;
        }
        let token = owner_token(&fs::read_to_string(&self.paths.env).ok()?)?;
        Some(Session { base: local_base(port), token })
    }
    fn save(&self, s: &Session) {
        if self.local() {
            self.signed_out.store(false, Ordering::Relaxed);
        } else {
            self.inner.save(s);
        }
    }
    fn clear(&self) {
        if self.local() {
            self.signed_out.store(true, Ordering::Relaxed);
        } else {
            self.inner.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tapedeck-local-test-{}-{name}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A fake home with an env file; returns (home, paths, library).
    fn data_home(name: &str) -> (PathBuf, Paths, PathBuf) {
        let home = fs::canonicalize(tmp(name)).unwrap();
        let p = paths(&home);
        let library = home.join("Music/Tapedeck");
        fs::create_dir_all(&library).unwrap();
        fs::create_dir_all(p.env.parent().unwrap()).unwrap();
        fs::write(&p.env, format!("TAPEDECK_LIBRARY={}\n", library.display())).unwrap();
        (home, p, library)
    }

    /// Runs the real server code from the repo's `.venv` (skipped where there is none) against a fake home.
    #[test]
    fn owner_login_is_set_with_the_servers_rules() {
        let venv = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.venv");
        if !venv.join("bin/python3").exists() {
            eprintln!("skipped: no .venv with the server");
            return;
        }
        let (home, p, _) = data_home("owner-login");
        let mut env = fs::read_to_string(&p.env).unwrap();
        env.push_str(&format!("TAPEDECK_DATA={}\n", home.join("data").display()));
        fs::write(&p.env, env).unwrap();
        fs::create_dir_all(p.runtime.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(fs::canonicalize(&venv).unwrap(), &p.runtime).unwrap();

        assert_eq!(owner_login(&p).unwrap(), None);
        let short = set_owner_login(&p, "ak", "abc").unwrap_err();
        assert!(short.starts_with("Passwords need at least"), "{short}");
        let bad = set_owner_login(&p, "a b", "secret1").unwrap_err();
        assert!(bad.starts_with("Usernames are"), "{bad}");
        set_owner_login(&p, "ak", "secret1").unwrap();
        assert_eq!(owner_login(&p).unwrap().as_deref(), Some("ak"));
        assert!(home.join("data").is_dir(), "the env file's data folder was used");
    }

    #[test]
    fn data_to_trash_refuses_home_and_music() {
        let (home, p, library) = data_home("data-guard");
        let parent = home.parent().unwrap().to_path_buf();
        for bad in [
            "~".to_owned(),
            "~/".to_owned(),
            home.display().to_string(),
            parent.display().to_string(),
            "/".to_owned(),
            "~/Music".to_owned(),
            "~/Music/Tapedeck".to_owned(),
            library.display().to_string(),
            "~/Music/Tapedeck/server".to_owned(),
            format!("{}/../Tapedeck", library.display()),
            home.display().to_string().to_uppercase(),
        ] {
            fs::write(&p.env, format!("TAPEDECK_LIBRARY={}\nTAPEDECK_DATA={bad}\n", library.display())).unwrap();
            assert!(data_to_trash(&p, &home).is_err(), "TAPEDECK_DATA={bad} was accepted");
        }
        // The library written with ~ is expanded too.
        fs::write(&p.env, "TAPEDECK_LIBRARY=~/Music/Tapedeck\nTAPEDECK_DATA=~/Music/Tapedeck/x\n").unwrap();
        assert!(data_to_trash(&p, &home).is_err(), "data inside a ~ library was accepted");
    }

    /// Only the home clause can refuse these: the library is outside home, so no library check matches.
    #[test]
    fn data_to_trash_refuses_home_when_library_is_elsewhere() {
        let (home, p, _) = data_home("data-home-lib-elsewhere");
        let library = fs::canonicalize(tmp("data-home-lib-elsewhere-music")).unwrap().join("Tapedeck");
        fs::create_dir_all(&library).unwrap();
        for bad in ["~".to_owned(), home.display().to_string(), home.parent().unwrap().display().to_string()] {
            fs::write(&p.env, format!("TAPEDECK_LIBRARY={}\nTAPEDECK_DATA={bad}\n", library.display())).unwrap();
            assert!(data_to_trash(&p, &home).is_err(), "TAPEDECK_DATA={bad} accepted with the library outside home");
        }
    }

    /// Symlinks are resolved before the compare: a link to the home folder is the home folder.
    #[test]
    fn data_to_trash_refuses_a_symlink_to_home() {
        let (home, p, _) = data_home("data-link-home");
        let links = fs::canonicalize(tmp("data-link-home-links")).unwrap();
        let library = links.join("Tapedeck");
        fs::create_dir_all(&library).unwrap();
        let data = links.join("data-link");
        if fs::symlink_metadata(&data).is_err() {
            std::os::unix::fs::symlink(&home, &data).unwrap();
        }
        fs::write(&p.env, format!("TAPEDECK_LIBRARY={}\nTAPEDECK_DATA={}\n", library.display(), data.display())).unwrap();
        assert!(data_to_trash(&p, &home).is_err(), "TAPEDECK_DATA=<symlink to home> was accepted");
    }

    /// canonicalize fails on a missing path, so only the case-insensitive compare can match these.
    #[test]
    fn data_to_trash_refuses_a_missing_case_variant() {
        let (home, p, library) = data_home("data-case");
        let upper = |s: &Path| s.display().to_string().to_uppercase();
        for bad in [format!("{}/NOT-THERE", upper(&library)), format!("{}/NO-SUCH/../..", upper(&home))] {
            assert!(fs::canonicalize(&bad).is_err(), "{bad} is present on disk");
            fs::write(&p.env, format!("TAPEDECK_LIBRARY={}\nTAPEDECK_DATA={bad}\n", library.display())).unwrap();
            assert!(data_to_trash(&p, &home).is_err(), "TAPEDECK_DATA={bad} was accepted");
        }
    }

    #[test]
    fn data_to_trash_expands_tilde_like_python() {
        let (home, p, library) = data_home("data-ok");
        assert_eq!(data_to_trash(&p, &home).unwrap(), home.join(".local/share/tapedeck"));
        for (v, want) in [
            ("~/td-data", home.join("td-data")),
            ("~root/td-data", PathBuf::from("/var/root/td-data")),
            ("~no-such-user-zq/td-data", p.support.join("~no-such-user-zq/td-data")),
            ("/Volumes/x/td-data", PathBuf::from("/Volumes/x/td-data")),
        ] {
            fs::write(&p.env, format!("TAPEDECK_LIBRARY={}\nTAPEDECK_DATA={v}\n", library.display())).unwrap();
            assert_eq!(data_to_trash(&p, &home).unwrap(), want, "TAPEDECK_DATA={v}");
        }
    }

    #[test]
    fn plist_runs_from_application_support_on_all_interfaces() {
        let home = Path::new("/Users/jane");
        let x = agent_plist(&paths(home));
        assert!(x.contains("<key>Label</key><string>com.tapedeck.app.server</string>"));
        assert!(x.contains("<key>AssociatedBundleIdentifiers</key><string>com.tapedeck.player</string>"));
        assert!(x.contains(r#""--host", "0.0.0.0", "--port", "4540""#));
        assert!(x.contains("<string>/Users/jane/Library/Application Support/Tapedeck/runtime/current/bin/python3</string>"));
        assert!(x.contains("/Users/jane/Library/Logs/Tapedeck/server.log"));
        assert!(x.contains("runtime/current/lib/python3.13/site-packages/certifi/cacert.pem"));
        assert!(x.contains("<key>KeepAlive</key><true/>") && x.contains("<key>RunAtLoad</key><true/>"));
        for bad in ["/Applications/", "/Volumes/", "AppTranslocation", "127.0.0.1"] {
            assert!(!x.contains(bad), "plist mentions {bad}");
        }
    }

    #[test]
    fn plist_escapes_home_path() {
        let home = Path::new("/Users/a&b<c");
        let x = agent_plist(&paths(home));
        assert!(x.contains("/Users/a&amp;b&lt;c/Library/Application Support/Tapedeck/runtime/current/bin/python3"));
        assert!(!x.contains("a&b<c"));
    }

    #[test]
    fn merge_env_keeps_existing_lines_byte_for_byte() {
        let old = "# mine\nTAPEDECK_LIBRARY=/Volumes/music\nTAPEDECK_OWNER_TOKEN=abcdefghijklmnopqrstuvwx\nexport X='y'";
        assert_eq!(merge_env(Some(old), Path::new("/Users/jane/Music/Tapedeck")), old);
        let tokens = "TAPEDECK_OWNER_TOKEN=abcdefghijklmnopqrstuvwx\nTAPEDECK_AGENT_TOKEN=zyxwvutsrqponmlkjihgfedc";
        let merged = merge_env(Some(tokens), Path::new("/Users/jane/Music/Tapedeck"));
        assert!(merged.starts_with(&format!("{tokens}\n")));
        assert!(merged.ends_with("\nTAPEDECK_LIBRARY=/Users/jane/Music/Tapedeck\n"));
    }

    #[test]
    fn merge_env_adds_library_when_missing() {
        assert_eq!(merge_env(None, Path::new("/Users/Jane Doe/Music/Tapedeck")), "TAPEDECK_LIBRARY=/Users/Jane Doe/Music/Tapedeck\n");
        assert_eq!(
            merge_env(Some("# TAPEDECK_LIBRARY=/old\nTAPEDECK_LIBRARY=\n"), Path::new("/m")),
            "# TAPEDECK_LIBRARY=/old\nTAPEDECK_LIBRARY=\nTAPEDECK_LIBRARY=/m\n"
        );
        assert_eq!(library_of(&merge_env(None, Path::new("/m/T"))), Some(PathBuf::from("/m/T")));
    }

    #[test]
    fn runtime_update_follows_the_build() {
        let a = r#"{"version":"0.1.0","build":"20261203","arch":"arm64","python":"3.13.18","yt_dlp":"2026.10.26"}"#;
        let b = r#"{"version":"0.1.0","build":"20261204","arch":"arm64","python":"3.13.18","yt_dlp":"2026.10.26"}"#;
        assert!(needs_runtime_update(b, Some(a)));
        assert!(!needs_runtime_update(a, Some(a)));
        assert!(needs_runtime_update(a, None));
        assert!(needs_runtime_update(a, Some("not json")));
    }

    #[test]
    fn runtime_update_follows_the_architecture() {
        let arm = r#"{"version":"0.1.0","build":"u1","arch":"arm64","python":"3.13.18","yt_dlp":"2026.11.23"}"#;
        let x86 = r#"{"version":"0.1.0","build":"u1","arch":"x86_64","python":"3.13.18","yt_dlp":"2026.11.23"}"#;
        let no_arch = r#"{"version":"0.1.0","build":"u1","python":"3.13.18","yt_dlp":"2026.11.23"}"#;
        assert!(needs_runtime_update(arm, Some(x86)), "an Intel runtime moved to Apple silicon is unpacked again");
        assert!(needs_runtime_update(x86, Some(arm)));
        assert!(needs_runtime_update(arm, Some(no_arch)), "a runtime from before the universal DMG names no arch");
        assert!(!needs_runtime_update(x86, Some(x86)));
        assert_ne!(runtime_stamp(arm), runtime_stamp(x86));
        assert_eq!(runtime_stamp(x86).as_deref(), Some("u1-x86_64"));
    }

    #[test]
    fn intel_note_follows_the_installed_runtime() {
        let arm = r#"{"version":"0.1.0","build":"u1","arch":"arm64"}"#;
        let x86 = r#"{"version":"0.1.0","build":"u1","arch":"x86_64"}"#;
        assert_eq!(intel_note(Some(x86), "x86_64"), Some(INTEL_NOTE));
        assert_eq!(intel_note(Some(x86), "aarch64"), Some(INTEL_NOTE), "the installed x86_64 runtime decides, not only the CPU");
        assert_eq!(intel_note(None, "x86_64"), Some(INTEL_NOTE), "before the first unpack the CPU decides");
        assert_eq!(intel_note(Some(arm), "x86_64"), Some(INTEL_NOTE));
        assert_eq!(intel_note(Some(arm), "aarch64"), None);
        assert_eq!(intel_note(None, "aarch64"), None);
        assert!(INTEL_NOTE.contains("48.0.1") && INTEL_NOTE.contains("known security advisories"));
    }

    #[test]
    fn warm_start_needs_both_tokens_valid() {
        let both = "TAPEDECK_OWNER_TOKEN=owner-token-abcdefgh\nTAPEDECK_AGENT_TOKEN=agent-token-12345678\n";
        assert!(tokens_complete(both));
        assert!(!tokens_complete("TAPEDECK_OWNER_TOKEN=owner-token-abcdefgh\n"), "no agent token: run token --init");
        assert!(!tokens_complete("TAPEDECK_OWNER_TOKEN=owner-token-abcdefgh\nTAPEDECK_AGENT_TOKEN=short\n"));
        assert!(!tokens_complete("TAPEDECK_OWNER_TOKEN=same-token-abcdefgh\nTAPEDECK_AGENT_TOKEN=same-token-abcdefgh\n"));
    }

    #[test]
    fn runtime_archive_follows_the_cpu() {
        let r = Path::new("/Applications/Tapedeck.app/Contents/Resources");
        assert_eq!(runtime_files(r, "aarch64"), Some((r.join("runtime-arm64.tar.xz"), r.join("runtime-arm64.json"))));
        assert_eq!(runtime_files(r, "x86_64"), Some((r.join("runtime-x86_64.tar.xz"), r.join("runtime-x86_64.json"))));
        assert_eq!(runtime_files(r, "powerpc"), None);
    }

    #[test]
    fn owner_token_ignores_comments() {
        let env = "# TAPEDECK_OWNER_TOKEN=commented\nTAPEDECK_AGENT_TOKEN=agent-token-123456\nTAPEDECK_OWNER_TOKEN=owner-token-abcdefgh\n";
        assert_eq!(owner_token(env).as_deref(), Some("owner-token-abcdefgh"));
        assert_eq!(owner_token("# TAPEDECK_OWNER_TOKEN=x\n"), None);
        assert_eq!(owner_token("TAPEDECK_OWNER_TOKEN='quoted-owner-token'\n").as_deref(), Some("quoted-owner-token"));
    }

    /// A JSON endpoint on a free loopback port. It hands every request it reads to the test.
    fn serve(body: &'static str) -> (u16, std::sync::mpsc::Receiver<String>) {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for s in l.incoming().take(4) {
                let Ok(mut s) = s else { continue };
                // Read the whole request first: closing with unread bytes resets the connection.
                let mut req = Vec::new();
                let mut buf = [0u8; 512];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&req).into_owned());
                let _ = write!(
                    s,
                    "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (port, rx)
    }

    fn serve_once(body: &'static str) -> u16 {
        serve(body).0
    }

    #[test]
    fn port_state_tells_tapedeck_from_other() {
        let td = serve_once(r#"{"ok":true,"name":"tapedeck","version":"0.1.0"}"#);
        assert_eq!(port_state(td), PortState::Tapedeck);
        let other = serve_once(r#"{"ok":true,"name":"something-else"}"#);
        assert_eq!(port_state(other), PortState::Other);
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        assert_eq!(port_state(free), PortState::Free);
    }

    #[test]
    fn free_port_skips_ports_other_programs_hold() {
        let busy = [DEFAULT_PORT, DEFAULT_PORT + 1];
        let state = |n: u16| if busy.contains(&n) { PortState::Other } else { PortState::Free };
        assert_eq!(free_port(state), Some(DEFAULT_PORT + 2));
        assert_eq!(free_port(|_| PortState::Other), None);
    }

    #[test]
    fn saved_port_drives_the_agent_and_falls_back_to_the_default() {
        let p = paths(&tmp("port"));
        assert_eq!(port(&p), DEFAULT_PORT);
        save_port(&p, DEFAULT_PORT + 3).unwrap();
        assert_eq!(port(&p), DEFAULT_PORT + 3);
        assert!(agent_plist(&p).contains(&format!(r#""--port", "{}""#, DEFAULT_PORT + 3)));
        assert_eq!(local_base(port(&p)), format!("http://127.0.0.1:{}", DEFAULT_PORT + 3));
        fs::write(p.support.join("port"), "80\n").unwrap();
        assert_eq!(port(&p), DEFAULT_PORT);
    }

    #[test]
    fn mode_round_trips() {
        let p = paths(&tmp("mode"));
        assert_eq!(read_mode(&p), None);
        write_mode(&p, Mode::Remote).unwrap();
        assert_eq!(fs::read_to_string(p.support.join("mode.json")).unwrap(), "{\"mode\":\"remote\"}\n");
        assert_eq!(read_mode(&p), Some(Mode::Remote));
        write_mode(&p, Mode::Local).unwrap();
        assert_eq!(read_mode(&p), Some(Mode::Local));
    }

    #[test]
    fn write_env_is_private_and_keeps_tokens() {
        use std::os::unix::fs::PermissionsExt;
        let p = paths(&tmp("env"));
        fs::create_dir_all(p.env.parent().unwrap()).unwrap();
        fs::write(&p.env, "TAPEDECK_OWNER_TOKEN=owner-token-abcdefgh\n").unwrap();
        write_env(&p, Path::new("/Users/x/Music/Tapedeck")).unwrap();
        let text = fs::read_to_string(&p.env).unwrap();
        assert_eq!(text, "TAPEDECK_OWNER_TOKEN=owner-token-abcdefgh\nTAPEDECK_LIBRARY=/Users/x/Music/Tapedeck\n");
        assert_eq!(fs::metadata(&p.env).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn current_link_swaps() {
        let p = paths(&tmp("link"));
        fs::create_dir_all(runtime_root(&p).join("b1")).unwrap();
        fs::create_dir_all(runtime_root(&p).join("b2")).unwrap();
        point_current(&p, "b1").unwrap();
        assert_eq!(current_build(&p).as_deref(), Some("b1"));
        point_current(&p, "b2").unwrap();
        assert_eq!(current_build(&p).as_deref(), Some("b2"));
    }

    #[test]
    fn quarantine_is_stripped_from_the_whole_tree() {
        let d = tmp("xattr");
        fs::create_dir_all(d.join("bin")).unwrap();
        fs::write(d.join("bin/f"), "x").unwrap();
        for p in [d.clone(), d.join("bin"), d.join("bin/f")] {
            let st = Command::new("/usr/bin/xattr").args(["-w", "com.apple.quarantine", "0083;0;Safari;"]).arg(&p).status();
            assert!(st.unwrap().success());
        }
        assert!(quarantined_anywhere(&d));
        strip_quarantine(&d);
        assert!(!quarantined_anywhere(&d));
    }

    #[test]
    fn desktop_store_local_mode_uses_env_token() {
        // DesktopStore reads HOME; build one by hand on a temp home instead.
        struct Never;
        impl SessionStore for Never {
            fn load(&self) -> Option<Session> {
                Some(Session { base: "http://remote".into(), token: "kc".into() })
            }
            fn save(&self, _: &Session) {}
            fn clear(&self) {}
        }
        let p = paths(&tmp("store"));
        let s =
            DesktopStore { inner: Box::new(Never), paths: p.clone(), signed_out: AtomicBool::new(false), owner_ok: |_| true };
        assert_eq!(s.load().map(|x| x.token).as_deref(), Some("kc"));
        write_mode(&p, Mode::Local).unwrap();
        fs::create_dir_all(p.env.parent().unwrap()).unwrap();
        fs::write(&p.env, "TAPEDECK_OWNER_TOKEN=owner-token-abcdefgh\n").unwrap();
        let got = s.load().unwrap();
        assert_eq!((got.base.as_str(), got.token.as_str()), (local_base(DEFAULT_PORT).as_str(), "owner-token-abcdefgh"));
        s.clear();
        assert_eq!(s.load(), None);
        // Port 4540 held by another account: no session, so the player never sends the token there.
        let squatted =
            DesktopStore { inner: Box::new(Never), paths: p.clone(), signed_out: AtomicBool::new(false), owner_ok: |_| false };
        assert_eq!(squatted.load(), None);
    }

    #[test]
    fn listener_must_be_this_user_and_our_job() {
        let me = 501;
        assert!(listener_is_ours(&[Listener { pid: 40, uid: me }], me, None));
        assert!(listener_is_ours(&[Listener { pid: 40, uid: me }], me, Some(40)));
        assert!(!listener_is_ours(&[Listener { pid: 40, uid: 502 }], me, None));
        assert!(!listener_is_ours(&[Listener { pid: 40, uid: me }, Listener { pid: 41, uid: 0 }], me, None));
        assert!(!listener_is_ours(&[Listener { pid: 40, uid: me }], me, Some(39)));
        assert!(!listener_is_ours(&[], me, None));
    }

    #[test]
    fn lsof_and_launchctl_output_parse() {
        let out = "p575\nu501\nf15\nf16\np579\nu0\nf12\n";
        assert_eq!(parse_lsof(out), vec![Listener { pid: 575, uid: 501 }, Listener { pid: 579, uid: 0 }]);
        assert_eq!(parse_lsof(""), vec![]);
        let print = "gui/501/com.tapedeck.app.server = {\n\tactive count = 1\n\tstate = running\n\tpid = 851\n}\n";
        assert_eq!(parse_job_pid(print), Some(851));
        assert_eq!(parse_job_pid("gui/501/x = {\n\tstate = not running\n}\n"), None);
    }

    #[test]
    fn token_is_not_sent_to_another_users_listener() {
        let me = 501;
        let (port, seen) = serve("{}");
        let other_user = |_: u16| listener_is_ours(&[Listener { pid: 77, uid: me + 1 }], me, None);
        assert!(!token_works_if(port, "owner-token-secret", other_user));
        assert!(seen.recv_timeout(Duration::from_millis(300)).is_err(), "a request reached the other user's listener");
        let same_user = |_: u16| listener_is_ours(&[Listener { pid: 77, uid: me }], me, None);
        assert!(token_works_if(port, "owner-token-secret", same_user));
        assert!(seen.recv_timeout(Duration::from_secs(2)).unwrap().contains("Authorization: Bearer owner-token-secret"));
    }

    #[test]
    fn progress_reads_percent_then_checking_then_done() {
        assert_eq!(progress_of(0), Progress::Unpacking(0));
        assert_eq!(progress_of(425), Progress::Unpacking(42));
        assert_eq!(progress_of(1000), Progress::Unpacking(100));
        assert_eq!(progress_of(CHECKING), Progress::Checking);
        assert_eq!(progress_of(STAGED), Progress::Done);
    }

    #[test]
    fn a_broken_archive_fails_the_unpack_and_leaves_nothing_staged() {
        let home = fs::canonicalize(tmp("broken-archive")).unwrap();
        let res = home.join("Resources");
        fs::create_dir_all(&res).unwrap();
        let (archive, meta) = runtime_files(&res, std::env::consts::ARCH).unwrap();
        fs::write(&archive, vec![7u8; 300_000]).unwrap();
        fs::write(meta, r#"{"build":"bad","arch":"test"}"#).unwrap();
        let p = paths(&home);
        let err = Unpack::start(res, p.clone(), std::env::consts::ARCH).wait().unwrap_err();
        assert!(matches!(&err, LocalError::Io(m) if m.starts_with("tar:")), "{err:?}");
        assert_eq!(entries(&runtime_root(&p)), Vec::<String>::new(), "nothing staged, no partial left");
    }

    /// Names in `dir`, sorted.
    fn entries(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    /// A `Contents/Resources` under a fresh temp folder holding a runtime for this CPU (build stamp `t1-test`):
    /// `bin/python3` passes the import check when `with_python`, and `pad` bytes of noise make tar take a while.
    fn bundle(name: &str, with_python: bool, pad: usize) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let base = fs::canonicalize(tmp(name)).unwrap();
        let (home, res, src) = (base.join("home"), base.join("Resources"), base.join("src"));
        for d in [&home, &res, &src.join("bin")] {
            fs::create_dir_all(d).unwrap();
        }
        if with_python {
            let py = src.join("bin/python3");
            fs::write(&py, "#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(&py, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let noise: Vec<u8> = (0..pad).map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        }).collect();
        fs::write(src.join("pad"), noise).unwrap();
        let json = r#"{"version":"0.1.0","build":"t1","arch":"test"}"#;
        fs::write(src.join("RUNTIME.json"), json).unwrap();
        let (archive, meta) = runtime_files(&res, std::env::consts::ARCH).unwrap();
        let ok = Command::new("/usr/bin/tar").args(["-cJf"]).arg(&archive).arg("-C").arg(&src).arg(".").status();
        assert!(ok.unwrap().success());
        fs::write(meta, json).unwrap();
        (home, res)
    }

    fn stage(res: &Path, p: &Paths, cancel: bool) -> Result<Staged, LocalError> {
        stage_runtime(res, p, std::env::consts::ARCH, &AtomicU32::new(0), &AtomicBool::new(cancel))
    }

    /// Runs `f` on a thread and fails the test if it has not returned within `secs` (a hang, not a slow run).
    fn within_secs<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(Duration::from_secs(secs)).expect("still running: it hung")
    }

    fn sh(script: &str) -> Command {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", script]);
        c
    }

    /// Review finding 1: a tar that writes a lot to stderr before reading its input used to deadlock the feed.
    #[test]
    fn untar_drains_stderr_while_feeding() {
        let d = fs::canonicalize(tmp("untar-stderr")).unwrap();
        let archive = d.join("a");
        fs::write(&archive, vec![1u8; 1 << 20]).unwrap();
        let r = within_secs(20, move || {
            let flood = sh("head -c 2000000 /dev/zero | tr '\\0' x >&2; exec cat >/dev/null");
            untar_with(flood, &archive, &AtomicU32::new(0), &AtomicBool::new(false))
        });
        assert_eq!(r, Ok(()));
    }

    /// Review finding 3: cancel kills a tar even while it is not reading (the feed is blocked on a full pipe).
    #[test]
    fn untar_cancel_stops_a_tar_that_does_not_read() {
        let d = fs::canonicalize(tmp("untar-cancel")).unwrap();
        let archive = d.join("a");
        fs::write(&archive, vec![1u8; 1 << 20]).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            flag.store(true, Ordering::Relaxed);
        });
        let r = within_secs(10, move || untar_with(sh("exec sleep 30"), &archive, &AtomicU32::new(0), &cancel));
        assert_eq!(r, Err(LocalError::Cancelled));
    }

    /// Review finding 6: a failed read of the archive is the cause, reported ahead of tar's complaint; tar's own
    /// message keeps only its last lines.
    #[test]
    fn untar_reports_a_read_error_before_tar_and_only_the_last_lines() {
        let d = fs::canonicalize(tmp("untar-errors")).unwrap();
        let noisy = "cat >/dev/null; i=1; while [ $i -le 40 ]; do echo \"tar line $i\" >&2; i=$((i+1)); done; exit 1";
        // Reading a folder fails (EISDIR) after open succeeds: the archive "can't be read".
        let err = untar_with(sh(noisy), &d, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap_err();
        assert!(matches!(&err, LocalError::Io(m) if m.starts_with("reading the server archive:")), "{err:?}");
        let archive = d.join("a");
        fs::write(&archive, b"x").unwrap();
        let err = untar_with(sh(noisy), &archive, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap_err();
        assert_eq!(err, LocalError::Io("tar: tar line 38\ntar line 39\ntar line 40".into()));
    }

    /// Review finding 2: two unpacks at once (Try Again while the first still runs, or two copies of the app)
    /// each write their own partial folder and end on one checked staged folder.
    #[test]
    fn concurrent_stages_share_one_complete_staged_folder() {
        let (home, res) = bundle("stage-race", true, 6 << 20);
        let p = paths(&home);
        let gate = Arc::new(std::sync::Barrier::new(2));
        let runs: Vec<_> = (0..2)
            .map(|_| {
                let (res, p, gate) = (res.clone(), p.clone(), Arc::clone(&gate));
                std::thread::spawn(move || {
                    gate.wait();
                    stage(&res, &p, false)
                })
            })
            .collect();
        let got: Vec<_> = runs.into_iter().map(|h| h.join().unwrap()).collect();
        let (a, b) = (got[0].clone().unwrap(), got[1].clone().unwrap());
        assert_eq!(a, b);
        assert!(checked(&a.dir) && a.dir.join("bin/python3").is_file() && fs::metadata(a.dir.join("pad")).unwrap().len() == 6 << 20);
        assert_eq!(entries(&runtime_root(&p)), vec!["t1-test.staged".to_owned()], "no partial folder left");
    }

    /// Review finding 2: a `.staged` folder without the marker (half-written) is unpacked again, not trusted.
    #[test]
    fn a_staged_folder_without_the_marker_is_not_trusted() {
        let (home, res) = bundle("stage-unmarked", true, 0);
        let p = paths(&home);
        let half = runtime_root(&p).join("t1-test.staged");
        fs::create_dir_all(half.join("bin")).unwrap();
        let s = stage(&res, &p, false).unwrap();
        assert_eq!(s.dir, half);
        assert!(checked(&s.dir) && s.dir.join("bin/python3").is_file() && s.dir.join("RUNTIME.json").is_file());
    }

    /// Review finding 3: a cancelled unpack leaves neither a partial nor a staged folder.
    #[test]
    fn a_cancelled_stage_leaves_no_partial() {
        let (home, res) = bundle("stage-cancel", true, 0);
        let p = paths(&home);
        assert_eq!(stage(&res, &p, true), Err(LocalError::Cancelled));
        assert_eq!(entries(&runtime_root(&p)), Vec::<String>::new());
    }

    /// Review finding 3: leftovers of ended runs and other builds go; `current`, installed builds and a partial
    /// folder another running unpack writes stay.
    #[test]
    fn stage_sweeps_stale_partials_and_other_builds() {
        let (home, res) = bundle("stage-sweep", true, 0);
        let p = paths(&home);
        let root = runtime_root(&p);
        let live = format!("t1-test.partial.{}-999999", std::process::id());
        let dead = format!("t1-test.partial.{}-0", i32::MAX);
        for d in ["b0-test", "t1-test.partial", "old-test.staged", &live, &dead] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::write(root.join("old-test.staged").join(CHECKED), "").unwrap();
        std::os::unix::fs::symlink("b0-test", root.join("current")).unwrap();
        stage(&res, &p, false).unwrap();
        assert_eq!(entries(&root), vec!["b0-test".to_owned(), "current".into(), live, "t1-test.staged".into()]);
    }

    /// Review finding 5: a runtime whose Python can't start fails its check (so F8 can keep the old one), and its
    /// partial folder is removed.
    #[test]
    fn a_missing_python_is_a_runtime_error_and_leaves_no_partial() {
        let (home, res) = bundle("stage-no-python", false, 0);
        let p = paths(&home);
        let err = stage(&res, &p, false).unwrap_err();
        assert!(matches!(&err, LocalError::Runtime(m) if m.contains("could not start")), "{err:?}");
        assert_eq!(entries(&runtime_root(&p)), Vec::<String>::new());
    }

    /// Review findings 3 and 4: "Connect to a server" and a reused CLI server discard the unpack: a running one
    /// stops, a finished one's staged folder goes to the Trash.
    #[test]
    fn discard_cancels_a_running_unpack_and_trashes_a_finished_one() {
        let (home, res) = bundle("discard", true, 6 << 20);
        let p = paths(&home);
        let running = Unpack::start(res.clone(), p.clone(), std::env::consts::ARCH);
        running.discard().join().unwrap();
        assert!(!running.reusable());
        assert_eq!(entries(&runtime_root(&p)), Vec::<String>::new(), "stopped mid-unpack: nothing left");

        let finished = Unpack::start(res, p.clone(), std::env::consts::ARCH);
        let s = finished.wait().unwrap();
        assert!(finished.reusable() && checked(&s.dir));
        finished.discard().join().unwrap();
        assert!(!finished.reusable());
        assert_eq!(entries(&runtime_root(&p)), Vec::<String>::new());
    }

    /// Timing only: `TAPEDECK_PERF_RES=<folder with runtime-<arch>.tar.xz/.json> cargo test -p tapedeck-desktop
    /// stage_real_runtime -- --ignored --nocapture`. Unpacks into `TAPEDECK_PERF_HOME` (a temporary home).
    #[test]
    #[ignore]
    fn stage_real_runtime() {
        let res = PathBuf::from(std::env::var("TAPEDECK_PERF_RES").expect("TAPEDECK_PERF_RES"));
        let home = PathBuf::from(std::env::var("TAPEDECK_PERF_HOME").expect("TAPEDECK_PERF_HOME"));
        assert!(home.join("Library").exists() || fs::read_dir(&home).map(|mut d| d.next().is_none()).unwrap_or(true));
        let p = paths(&home);
        let u = Unpack::start(res, p.clone(), std::env::consts::ARCH);
        let mut last = None;
        while u.progress() != Progress::Done {
            let now = u.progress();
            if last != Some(now) && (matches!(now, Progress::Unpacking(n) if n % 10 == 0) || now == Progress::Checking) {
                eprintln!("{:6.2} s  {now:?}", u.started.elapsed().as_secs_f32());
                last = Some(now);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let staged = u.wait().unwrap();
        eprintln!("{:6.2} s  staged {}", u.started.elapsed().as_secs_f32(), staged.dir.display());
        assert!(!quarantined_anywhere(&staged.dir));
    }

    #[test]
    fn lan_ip_is_not_loopback() {
        if let Some(ip) = lan_ip() {
            assert!(!ip.is_loopback() && !ip.is_unspecified());
        }
    }
}
