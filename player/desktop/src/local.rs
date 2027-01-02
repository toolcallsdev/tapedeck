//! The local server: unpack the bundled runtime outside the app, run it as a per-user background service
//! (a launchd agent on macOS, a systemd user unit on Linux, a Scheduled Task at logon on Windows), check it, and
//! remove it again. Nothing durable points into the app bundle (it can be translocated or, as an AppImage, unmounted).
//!
//! Files (env and data are the server's own defaults, so a later CLI install shares them):
//!   macOS:   ~/Library/Application Support/Tapedeck/{mode.json, runtime/<build>-<arch>/, runtime/current -> …}
//!            ~/Library/LaunchAgents/com.tapedeck.app.server.plist, ~/Library/Logs/Tapedeck/server.log
//!   Linux:   ~/.local/share/tapedeck-app/{…same…}, ~/.config/systemd/user/tapedeck-server.service,
//!            ~/.local/state/tapedeck-app/server.log
//!   Windows: ~\AppData\Local\Tapedeck\{…same, but runtime\current is a folder and current.txt names its build…, server-task.xml},
//!            ~\AppData\Local\Tapedeck\Logs\server.log, Scheduled Task "Tapedeck Server" (`host::task`)
//!   all:     ~/.config/tapedeck/env (0600 on unix), ~/.local/share/tapedeck (or TAPEDECK_DATA)
use crate::anywhere;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use std::{fmt, fs};
use tapedeck_core::Repeat;
use tapedeck_ui::{Session, SessionStore};

pub const LABEL: &str = "com.tapedeck.app.server";
/// "Macs" in the missing-runtime error on macOS, "computers" elsewhere.
const COMPUTERS: &str = if cfg!(target_os = "macos") { "Macs" } else { "computers" };
/// The systemd user unit on Linux.
pub const UNIT: &str = "tapedeck-server.service";
/// The Scheduled Task on Windows (in the root folder: a non-admin user may not be able to make a task folder). Another
/// account of the computer may have it already: `host::task` says which name is this one's.
#[cfg_attr(not(windows), allow(dead_code))]
pub const TASK: &str = "Tapedeck Server";
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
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
    /// The service manager (launchctl, systemctl, schtasks) refused; `disabled` is true when the user switched the
    /// item off (Login Items on macOS, a masked unit on Linux, a disabled task on Windows).
    Service { disabled: bool, msg: String },
    NotHealthy,
    /// `TAPEDECK_DATA` is, or holds, the home folder or the music library, so it is not moved to the Trash.
    UnsafeData(String),
    /// The runtime unpack was stopped (the person chose "Connect to a server", or a server was already running).
    Cancelled,
    /// A server the person started themselves answers already (`hand_made`), so ours was not installed.
    HandMade,
}

impl fmt::Display for LocalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LocalError::Io(m) => write!(f, "file error: {m}"),
            LocalError::Runtime(m) => write!(f, "runtime check failed: {m}"),
            LocalError::Tokens(m) => write!(f, "token setup failed: {m}"),
            LocalError::Service { msg, .. } => write!(f, "{}: {msg}", Os::CURRENT.service_tool()),
            LocalError::NotHealthy => write!(f, "the server did not answer"),
            LocalError::UnsafeData(d) => {
                write!(f, "its data folder {d} is or holds your home folder or music folder, so nothing was removed")
            }
            LocalError::Cancelled => write!(f, "the server unpack was stopped"),
            LocalError::HandMade => {
                write!(f, "this computer's Tapedeck server wasn't started by the app; restart it the way you started it")
            }
        }
    }
}

impl From<io::Error> for LocalError {
    fn from(e: io::Error) -> Self {
        LocalError::Io(e.to_string())
    }
}

/// The three desktop systems. The layouts and service files of all three are plain functions of `Os`, so every
/// platform's tests run everywhere; only the calls into the system are compiled per platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // each build constructs only its own variant outside tests
pub enum Os {
    Mac,
    Linux,
    Windows,
}

impl Os {
    #[cfg(target_os = "macos")]
    pub const CURRENT: Os = Os::Mac;
    #[cfg(target_os = "windows")]
    pub const CURRENT: Os = Os::Windows;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub const CURRENT: Os = Os::Linux;

    fn service_tool(self) -> &'static str {
        match self {
            Os::Mac => "launchctl",
            Os::Linux => "systemctl",
            Os::Windows => "schtasks",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub support: PathBuf,
    /// `…/runtime/current` (a symlink on macOS and Linux, a real folder on Windows). Read it through `runtime_dir`,
    /// which also knows where older apps kept the build on Windows.
    pub runtime: PathBuf,
    /// The service definition: the launchd plist, the systemd unit, or the Scheduled Task XML.
    pub service: PathBuf,
    pub log: PathBuf,
    pub env: PathBuf,
    /// The server's data folder (`~/.local/share/tapedeck` unless the env file sets `TAPEDECK_DATA`).
    pub data: PathBuf,
}

/// The home folder: `HOME`, or `USERPROFILE` on Windows (Python's `Path.home()` reads the same one there).
pub fn home() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn paths(home: &Path) -> Paths {
    paths_for(Os::CURRENT, home)
}

pub fn paths_for(os: Os, home: &Path) -> Paths {
    let (support, service, log) = match os {
        Os::Mac => (
            home.join("Library/Application Support/Tapedeck"),
            home.join(format!("Library/LaunchAgents/{LABEL}.plist")),
            home.join("Library/Logs/Tapedeck/server.log"),
        ),
        // Not ~/.local/share/Tapedeck: Linux paths are case-sensitive, and the server's data is ~/.local/share/tapedeck.
        Os::Linux => (
            home.join(".local/share/tapedeck-app"),
            home.join(".config/systemd/user").join(UNIT),
            home.join(".local/state/tapedeck-app/server.log"),
        ),
        Os::Windows => {
            let support = home.join("AppData").join("Local").join("Tapedeck");
            (support.clone(), support.join("server-task.xml"), support.join("Logs").join("server.log"))
        }
    };
    Paths {
        runtime: support.join("runtime").join("current"),
        support,
        service,
        log,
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

/// Leaves a file alone that says it already: on a full disk even that can't be written again.
pub fn save_port(p: &Paths, port: u16) -> std::io::Result<()> {
    let text = format!("{port}\n");
    if fs::read_to_string(port_file(p)).is_ok_and(|old| old == text) {
        return Ok(());
    }
    fs::create_dir_all(&p.support)?;
    fs::write(port_file(p), text)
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

/// Like `save_port`, leaves a file alone that says it already.
pub fn write_mode(p: &Paths, m: Mode) -> io::Result<()> {
    if read_mode(p) == Some(m) {
        return Ok(());
    }
    fs::create_dir_all(&p.support)?;
    let s = match m {
        Mode::Local => "local",
        Mode::Remote => "remote",
    };
    fs::write(mode_file(p), format!("{{\"mode\":\"{s}\"}}\n"))
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The launchd agent. Binds 0.0.0.0 so phones on the same Wi-Fi can reach it (owner decision 2026-12-03);
/// every /api path except health and login, and /mcp, still needs a token.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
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

/// One value inside a double-quoted systemd argument: `\` and `"` escaped, `%` (specifiers) and `$` (variables)
/// doubled.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn sd_quoted(s: &str) -> String {
    sd_env_quoted(s).replace('$', "$$")
}

/// The same for `Environment=`, where `$` has no special meaning (systemd.exec) and must stay single.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn sd_env_quoted(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%")
}

/// The systemd user unit (Linux): the same server, address and restart policy as the launchd agent.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
pub fn unit_file(p: &Paths) -> String {
    let rt = p.runtime.to_string_lossy();
    let port = port(p);
    let python = sd_quoted(&format!("{rt}/bin/python3"));
    let path = sd_env_quoted(&format!("PATH={rt}/bin:/usr/local/bin:/usr/bin:/bin"));
    let cert = sd_env_quoted(&format!("SSL_CERT_FILE={rt}/lib/python3.13/site-packages/certifi/cacert.pem"));
    // WorkingDirectory and append: take the rest of the line as the path; only specifiers need escaping there.
    let support = p.support.to_string_lossy().replace('%', "%%");
    let log = p.log.to_string_lossy().replace('%', "%%");
    format!(
        "[Unit]
Description=Tapedeck server
After=network-online.target

[Service]
ExecStart=\"{python}\" -I -c \"from tapedeck.cli import main; main(['serve', '--host', '0.0.0.0', '--port', '{port}'])\"
Environment=\"{path}\" \"{cert}\"
WorkingDirectory={support}
Restart=always
RestartSec=10
StandardOutput=append:{log}
StandardError=append:{log}

[Install]
WantedBy=default.target
"
    )
}

/// The Python the Windows task runs: no console window (`pythonw.exe` has no stdout), so it sends its own output to
/// the log, and sets what the launchd plist sets in `EnvironmentVariables` (certifi's bundle, deno on PATH).
#[cfg_attr(not(windows), allow(dead_code))]
const TASK_CODE: &str = "import os, sys; sys.stdout = sys.stderr = open(sys.argv[1], 'a', buffering=1, encoding='utf-8'); p = sys.prefix; os.environ['SSL_CERT_FILE'] = os.path.join(p, 'Lib', 'site-packages', 'certifi', 'cacert.pem'); os.environ['PATH'] = os.pathsep.join([os.path.join(p, 'Scripts'), p, os.environ.get('PATH', '')]); from tapedeck.cli import main; main(['serve', '--host', '0.0.0.0', '--port', sys.argv[2]])";

/// The Scheduled Task (Windows) for `user` (`DOMAIN\name`): starts at this user's logon with the user's own rights
/// (no admin), never times out. With `keep_alive` it also starts every minute, which does nothing while the server runs
/// (IgnoreNew): RestartOnFailure only covers a program that can't be started, not one that ends with an error.
/// `runtime` is the resolved runtime folder (`runtime_dir`). Written to disk as UTF-16 (`utf16_with_bom`).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn task_xml(p: &Paths, runtime: &Path, user: &str, keep_alive: bool) -> String {
    let pythonw = xml_escape(&runtime.join("pythonw.exe").to_string_lossy());
    let args = xml_escape(&format!("-I -X utf8 -c \"{TASK_CODE}\" \"{}\" {}", p.log.to_string_lossy(), port(p)));
    let dir = xml_escape(&p.support.to_string_lossy());
    let user = xml_escape(user);
    let again = if keep_alive {
        "
    <TimeTrigger><Repetition><Interval>PT1M</Interval></Repetition><StartBoundary>2020-01-01T00:00:00</StartBoundary></TimeTrigger>"
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Tapedeck's music server. Remove it from Tapedeck's menu.</Description></RegistrationInfo>
  <Triggers>
    <LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger>{again}
  </Triggers>
  <Principals>
    <Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
    <RestartOnFailure><Interval>PT1M</Interval><Count>999</Count></RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec><Command>{pythonw}</Command><Arguments>{args}</Arguments><WorkingDirectory>{dir}</WorkingDirectory></Exec>
  </Actions>
</Task>
"#
    )
}

/// UTF-16LE with a byte-order mark: the encoding the XML declares, which `schtasks /XML` expects.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn utf16_with_bom(s: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

fn env_value<'a>(env_text: &'a str, key: &str) -> Option<&'a str> {
    // Windows editors can put a byte-order mark first; the server skips it too.
    env_text.trim_start_matches('\u{feff}').lines().filter(|l| !l.trim_start().starts_with('#')).find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim().trim_start_matches("export ").trim() == key).then(|| v.trim().trim_matches(|c| c == '"' || c == '\''))
    })
}

/// Tells the server it may sit behind `tailscale serve` (Listen anywhere), so its login limit counts the phone's
/// address from Serve's X-Forwarded-For instead of 127.0.0.1. Every server this app installs gets it, since Listen
/// anywhere can be switched on at any time; a server without it ignores those headers (anyone local could fake them).
pub const BEHIND_SERVE: &str = "TAPEDECK_BEHIND_TAILSCALE_SERVE";

/// Keeps every existing line byte for byte; adds `TAPEDECK_LIBRARY` and `TAPEDECK_BEHIND_TAILSCALE_SERVE=1` only
/// when they are missing (a value the owner set by hand stays).
pub fn merge_env(existing: Option<&str>, library: &Path) -> String {
    let mut out = existing.unwrap_or("").to_owned();
    let add = |out: &mut String, line: String| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&line);
    };
    if !env_value(&out, "TAPEDECK_LIBRARY").is_some_and(|v| !v.is_empty()) {
        add(&mut out, format!("TAPEDECK_LIBRARY={}\n", library.to_string_lossy()));
    }
    if env_value(&out, BEHIND_SERVE).is_none() {
        add(&mut out, format!("{BEHIND_SERVE}=1\n"));
    }
    out
}

/// The music folder the env file names, `~` read as the home folder like the server does.
pub fn library_of(env_text: &str, home: &Path) -> Option<PathBuf> {
    env_value(env_text, "TAPEDECK_LIBRARY").filter(|v| !v.is_empty()).map(|v| expand_user(v, home))
}

/// The server goes to YouTube through a proxy (Settings, or `TAPEDECK_PROXY` set by hand).
pub fn has_proxy(env_text: &str) -> bool {
    env_value(env_text, "TAPEDECK_PROXY").is_some_and(|v| !v.is_empty())
}

/// The runtime archive and its runtime.json in the app's resources for a CPU (`std::env::consts::ARCH`).
/// The universal Mac app carries one runtime per CPU; build-dmg.sh names them `runtime-arm64.*` and
/// `runtime-x86_64.*`. Linux and Windows carry `runtime-x86_64.tar.gz` (build-runtime.sh), unpacked in-process.
pub fn runtime_files(resources: &Path, arch: &str) -> Option<(PathBuf, PathBuf)> {
    runtime_files_for(Os::CURRENT, resources, arch)
}

pub fn runtime_files_for(os: Os, resources: &Path, arch: &str) -> Option<(PathBuf, PathBuf)> {
    let name = match (os, arch) {
        (Os::Mac, "aarch64") => "arm64",
        (_, "x86_64") => "x86_64",
        _ => return None,
    };
    let ext = if os == Os::Mac { "tar.xz" } else { "tar.gz" };
    Some((resources.join(format!("runtime-{name}.{ext}")), resources.join(format!("runtime-{name}.json"))))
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
/// the note, so a runtime/CPU mismatch cannot hide it. Never on Linux or Windows: their runtime uses the locked
/// cryptography.
pub fn intel_note(installed: Option<&str>, cpu: &str) -> Option<&'static str> {
    if Os::CURRENT != Os::Mac {
        return None;
    }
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

/// The env file's text, `None` when there is no file yet. One that can't be read still holds the person's tokens and
/// folders, so it is an error, never "no settings"; the words for another encoding are the server's own.
pub fn read_env(p: &Paths) -> Result<Option<String>, LocalError> {
    match fs::read_to_string(&p.env) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            Err(LocalError::Io(format!("{} is not saved as UTF-8. Open it in a text editor and save it as UTF-8", p.env.display())))
        }
        Err(e) => Err(e.into()),
    }
}

/// Write the env file (0600, folder 0700 on unix; on Windows it inherits the user profile's private ACL) after
/// merging in the library folder.
pub fn write_env(p: &Paths, library: &Path) -> Result<(), LocalError> {
    let existing = read_env(p)?;
    let text = merge_env(existing.as_deref(), library);
    if let Some(dir) = p.env.parent() {
        fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
    }
    if existing.as_deref() != Some(text.as_str()) {
        let mut o = fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(&p.env)?.write_all(text.as_bytes())?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&p.env, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn runtime_root(p: &Paths) -> PathBuf {
    p.support.join("runtime")
}

/// Windows names the current build in this file: a symlink there needs admin rights or Developer Mode.
fn current_file(p: &Paths) -> PathBuf {
    runtime_root(p).join("current.txt")
}

/// The build folder `runtime/current` points at.
pub fn current_build(p: &Paths) -> Option<String> {
    if Os::CURRENT == Os::Windows {
        let name = fs::read_to_string(current_file(p)).ok()?.trim().to_owned();
        // Only a plain folder name inside runtime/ counts.
        return (!name.is_empty() && !name.contains(['/', '\\']) && name != "..").then_some(name);
    }
    fs::read_link(&p.runtime).ok()?.file_name()?.to_str().map(str::to_owned)
}

/// The runtime folder in use: `runtime/current`. On Windows an app up to 0.6.0 ran each build from its own folder; that
/// one is in use while the build `current.txt` names still has it.
pub fn runtime_dir(p: &Paths) -> PathBuf {
    match Os::CURRENT {
        Os::Windows => {
            current_build(p).map(|b| runtime_root(p).join(b)).filter(|d| d.is_dir()).unwrap_or_else(|| p.runtime.clone())
        }
        _ => p.runtime.clone(),
    }
}

/// `fs::rename` for Windows, tried again for up to 5 s: a server that was just stopped, or an antivirus scan of new
/// files, can still hold a file in the folder for a moment (errors 5, access denied, and 32, sharing violation). Not when
/// `to` exists: a folder in the way gives the same errors, and doesn't go away by itself.
fn rename_patiently(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 20;
    loop {
        match fs::rename(from, to) {
            Err(e) if tries > 1 && matches!(e.raw_os_error(), Some(5 | 32)) && !to.exists() => {
                tries -= 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            r => return r,
        }
    }
}

/// Point `runtime/current` at `build` in one rename, so the agent never sees a missing link. On Windows the server must
/// be stopped: there the build's folder becomes `runtime/current` itself and the one before gets its own name back, so
/// the server's program keeps the full path that Windows Firewall allowed.
pub fn point_current(p: &Paths, build: &str) -> Result<(), LocalError> {
    let name = if Os::CURRENT == Os::Windows { "current.txt.next" } else { "current.next" };
    let next = runtime_root(p).join(name);
    if fs::symlink_metadata(&next).is_ok() {
        fs::remove_file(&next)?; // our own temporary link or file, never user data
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(build, &next)?;
        fs::rename(&next, &p.runtime)?;
    }
    #[cfg(windows)]
    {
        // Until the last step `current.txt` names the old build, and `runtime_dir` finds it under either name.
        if p.runtime.exists() {
            match current_build(p).map(|b| runtime_root(p).join(b)).filter(|own| !own.exists()) {
                Some(own) => rename_patiently(&p.runtime, &own)?,
                None => to_trash(&p.runtime)?, // a leftover: the build in use has its own folder
            }
        }
        rename_patiently(&runtime_root(p).join(build), &p.runtime)?;
        fs::write(&next, format!("{build}\n"))?;
        fs::rename(&next, current_file(p))?; // replaces the old file (MoveFileEx with REPLACE_EXISTING)
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn strip_quarantine(path: &Path) {
    use std::ffi::CString;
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

/// Only macOS marks downloaded files with a quarantine attribute.
#[cfg(not(target_os = "macos"))]
pub fn strip_quarantine(_: &Path) {}

#[cfg(not(target_os = "macos"))]
fn has_quarantine(_: &Path) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn has_quarantine(path: &Path) -> bool {
    use std::ffi::CString;
    let Ok(c) = CString::new(path.as_os_str().as_encoded_bytes()) else { return false };
    // SAFETY: a null buffer with size 0 only asks for the attribute's length.
    let n = unsafe {
        libc::getxattr(c.as_ptr(), c"com.apple.quarantine".as_ptr(), std::ptr::null_mut(), 0, 0, libc::XATTR_NOFOLLOW)
    };
    n >= 0
}

pub fn quarantined_anywhere(path: &Path) -> bool {
    if has_quarantine(path) {
        return true;
    }
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
        && fs::read_dir(path).is_ok_and(|rd| rd.flatten().any(|e| quarantined_anywhere(&e.path())))
}

/// The runtime's Python: `bin/python3` (python-build-standalone on unix) or `python.exe` at the top on Windows.
pub fn python_exe(os: Os, runtime: &Path) -> PathBuf {
    match os {
        Os::Windows => runtime.join("python.exe"),
        _ => runtime.join("bin/python3"),
    }
}

/// Every Python the app starts runs in UTF-8 mode (`-X utf8`): on Windows Python otherwise reads and writes text in
/// the ANSI code page, so the env file the app writes as UTF-8 gave the server a wrong library path under a home
/// folder like `C:\Users\José Smith` (and made `token --init` fail for some names).
fn python(runtime: &Path) -> Command {
    let mut c = Command::new(python_exe(Os::CURRENT, runtime));
    c.args(["-X", "utf8"]);
    for v in AGENT_VARS {
        c.env_remove(v);
    }
    no_window(&mut c);
    c
}

/// `Command::output` with a deadline: a hung helper (a cold PowerShell, a stuck schtasks) is killed instead of
/// holding setup, or the app's start, forever.
fn output_within(mut c: Command, limit: Duration) -> io::Result<std::process::Output> {
    use std::process::Stdio;
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (mut out, mut err) = (child.stdout.take(), child.stderr.take());
    let reader = std::thread::spawn(move || {
        let mut o = Vec::new();
        if let Some(s) = out.as_mut() {
            let _ = s.read_to_end(&mut o);
        }
        o
    });
    let err_reader = std::thread::spawn(move || {
        let mut e = Vec::new();
        if let Some(s) = err.as_mut() {
            let _ = s.read_to_end(&mut e);
        }
        e
    });
    let start = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("{:?} did not finish within {limit:?}", c.get_program())));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Ok(std::process::Output { status, stdout: reader.join().unwrap_or_default(), stderr: err_reader.join().unwrap_or_default() })
}

/// Windows: a console program started from the (windowed) app would flash a console window.
#[cfg(windows)]
fn no_window(c: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    c.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn no_window(_: &mut Command) {}

pub fn to_trash(path: &Path) -> Result<(), LocalError> {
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
    #[allow(unused_mut)]
    let mut ctx = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        ctx.set_delete_method(DeleteMethod::NsFileManager);
    }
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

/// Counts the compressed bytes the decoder has read, as per mille of `total`, and stops the unpack once `cancel`
/// is set.
#[cfg(not(target_os = "macos"))]
struct Counted<'a, R> {
    inner: R,
    read: u64,
    total: u64,
    progress: &'a AtomicU32,
    cancel: &'a AtomicBool,
}

#[cfg(not(target_os = "macos"))]
impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("the unpack was stopped"));
        }
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        self.progress.store((self.read * 1000 / self.total) as u32, Ordering::Relaxed);
        Ok(n)
    }
}

/// Linux and Windows: the `.tar.gz` runtime unpacked in-process (Windows' tar.exe may not read every format, and
/// this needs no outside tool). Refuses entries that would land outside `into` (`tar::Entry::unpack_in`).
#[cfg(not(target_os = "macos"))]
fn untar_gz(archive: &Path, into: &Path, progress: &AtomicU32, cancel: &AtomicBool) -> Result<(), LocalError> {
    let total = fs::metadata(archive)?.len().max(1);
    let src = Counted { inner: io::BufReader::new(fs::File::open(archive)?), read: 0, total, progress, cancel };
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(src));
    ar.set_preserve_permissions(true);
    let bad = |e: io::Error| LocalError::Io(format!("tar: {e}"));
    for entry in ar.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        if !entry.unpack_in(into).map_err(bad)? {
            return Err(LocalError::Io(format!("tar: {} is outside the archive folder", entry.path().map_err(bad)?.display())));
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn untar(archive: &Path, into: &Path, progress: &AtomicU32, cancel: &AtomicBool) -> Result<(), LocalError> {
    match untar_gz(archive, into, progress, cancel) {
        Err(_) if cancel.load(Ordering::Relaxed) => Err(LocalError::Cancelled),
        r => r,
    }
}

/// How many of tar's last stderr lines an unpack error keeps, so the fault card's Try Again stays on screen.
#[cfg(target_os = "macos")]
const TAR_ERR_LINES: usize = 3;

/// The last `n` non-empty lines of `text`.
#[cfg(target_os = "macos")]
fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// `tar -xJf -` with the archive fed over a pipe, so `progress` can count what tar has read. (Reading from a pipe
/// also keeps tar from copying the archive's quarantine onto every file.)
#[cfg(target_os = "macos")]
fn untar(archive: &Path, into: &Path, progress: &AtomicU32, cancel: &AtomicBool) -> Result<(), LocalError> {
    let mut tar = Command::new("/usr/bin/tar");
    tar.args(["-xJf", "-", "-C"]).arg(into);
    untar_with(tar, archive, progress, cancel)
}

/// Feeds `archive` to `cmd`'s stdin. stderr is read on its own thread (a tar that fills the stderr pipe would
/// otherwise stop reading its input, and both sides would wait forever), and stdin is fed on another, so this
/// thread can kill the child as soon as `cancel` is set, even while a write is blocked.
#[cfg(target_os = "macos")]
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

/// The import check normally takes about a second; a cold first-run scan can take far longer, but not this long.
const SMOKE_LIMIT: Duration = Duration::from_secs(120);

fn checked(dir: &Path) -> bool {
    dir.join(CHECKED).is_file()
}

/// How long ago the folder's check passed (the `CHECKED` file's modified time).
fn checked_age(dir: &Path) -> Option<Duration> {
    fs::metadata(dir.join(CHECKED)).ok()?.modified().ok()?.elapsed().ok()
}

/// True for `<build>.partial` (an older app's name) and for `<build>.partial-<pid>-<n>` whose process has ended
/// (the app quit or crashed mid-unpack).
fn stale_partial(name: &str) -> bool {
    if name.ends_with(".partial") {
        return true;
    }
    let Some((_, tag)) = name.rsplit_once(".partial-") else { return false };
    match tag.split_once('-').and_then(|(pid, _)| pid.parse::<u32>().ok()) {
        Some(pid) if pid > 0 => !process_alive(pid),
        _ => true,
    }
}

/// This process counts as alive: its own unpacks remove their partial folders themselves.
#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: signal 0 sends nothing; it only asks whether the process exists.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    found || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Windows has no `kill(pid, 0)` in std: ask tasklist. When it can't tell, the process counts as alive, so a
/// running unpack's folder is never swept.
#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    let mut c = Command::new("tasklist");
    c.args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]);
    no_window(&mut c);
    match output_within(c, Duration::from_secs(10)) {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")),
        _ => true,
    }
}

/// A checked runtime of another build is kept this long: a second copy of the app (another version) may be about to
/// install it.
const OTHER_STAGED_KEEP: Duration = Duration::from_secs(24 * 3600);

/// Before an unpack: deletes leftover partial folders of ended processes, unchecked staged folders, and other builds'
/// checked staged runtimes older than `OTHER_STAGED_KEEP`. Never `current`, an installed build or a partial folder
/// another running unpack is writing. Deleted, like every copy that was never in use, because the Trash keeps the
/// space: on a full disk each try would leave less room for the next.
fn sweep_stale(root: &Path, build: &str) {
    let Ok(rd) = fs::read_dir(root) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let stale = match name.strip_suffix(".staged") {
            Some(_) if !checked(&e.path()) => true,
            Some(b) => b != build && checked_age(&e.path()).is_some_and(|age| age > OTHER_STAGED_KEEP),
            None => stale_partial(&name),
        };
        if stale {
            let _ = delete_copy(&e.path());
        }
    }
}

/// Unpack and check the bundled runtime into `runtime/<build>.staged` without touching the running server or
/// `current`, so it can run while the person is still on the first setup screen. Each unpack writes its own
/// `<build>.partial-<pid>-<n>` folder; a checked `.staged` folder (from an earlier run, or from another unpack that
/// finished first) is used as it is. `cancel` stops the unpack and deletes its partial folder.
pub fn stage_runtime(
    bundle_resources: &Path,
    p: &Paths,
    arch: &str,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Staged, LocalError> {
    let (archive, meta) = runtime_files(bundle_resources, arch)
        .ok_or_else(|| LocalError::Io(format!("this copy of Tapedeck has no server for {arch} {}", COMPUTERS)))?;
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
    // A folder per unpack: a Try Again (or a second copy of the app) may unpack the same build at the same time.
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let partial = root.join(format!("{}.partial-{}-{}", staged.build, std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    to_trash(&partial)?;
    fs::create_dir_all(&partial)?;
    if let Err(e) = fill_partial(&archive, &partial, progress, cancel) {
        let _ = fs::remove_dir_all(&partial);
        return Err(e);
    }
    if let Err(e) = rename_patiently(&partial, &staged.dir) {
        if checked(&staged.dir) {
            // Another unpack of the same build finished first: use its checked folder.
            let _ = fs::remove_dir_all(&partial);
        } else {
            // An unchecked leftover the sweep couldn't move (a file held open on Windows): try once more.
            let retried = to_trash(&staged.dir).is_ok() && rename_patiently(&partial, &staged.dir).is_ok();
            if !retried {
                let _ = fs::remove_dir_all(&partial);
                if !staged.dir.exists() {
                    return Err(e.into()); // nothing is in the way: a new file stayed open
                }
                return Err(LocalError::Io(format!(
                    "could not replace {} ({e}); move it to the Trash and try again",
                    staged.dir.display()
                )));
            }
        }
    }
    progress.store(STAGED, Ordering::Relaxed);
    Ok(staged)
}

/// Unpack into `partial`, strip the quarantine, run the import check, then write `CHECKED`.
fn fill_partial(archive: &Path, partial: &Path, progress: &AtomicU32, cancel: &AtomicBool) -> Result<(), LocalError> {
    untar(archive, partial, progress, cancel)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(LocalError::Cancelled);
    }
    progress.store(CHECKING, Ordering::Relaxed);
    strip_quarantine(partial);
    if quarantined_anywhere(partial) {
        return Err(LocalError::Io("could not remove quarantine from the runtime".into()));
    }
    // ETXTBSY (Linux): another thread's child, forked while this unpack still had a file open for writing, can
    // briefly hold that descriptor; the exec then fails for a moment. Retry that one error.
    let mut tries = 0;
    let smoke = loop {
        let mut check = python(partial);
        check.args(["-I", "-c", "import tapedeck.server"]);
        // A deadline, so a Python that hangs (a stalled first-run scan, a broken runtime) fails the check instead of
        // leaving setup on "Checking" forever.
        match output_within(check, SMOKE_LIMIT) {
            Err(e) if e.raw_os_error() == Some(26) && cfg!(target_os = "linux") && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                return Err(LocalError::Runtime(format!("the server's Python check did not finish within {SMOKE_LIMIT:?}")))
            }
            // A runtime that cannot even start Python failed its check too, so F8 keeps the previous one.
            Err(e) => return Err(LocalError::Runtime(format!("could not start the server's Python: {e}"))),
            Ok(out) => break out,
        }
    };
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

/// Deletes a staged runtime nobody will use (the person chose "Connect to a server").
pub fn discard_staged(s: &Staged) -> Result<(), LocalError> {
    Ok(delete_copy(&s.dir)?)
}

/// Deletes a runtime that was never in use. `CHECKED` goes first: the app may quit before the rest is gone.
fn delete_copy(dir: &Path) -> io::Result<()> {
    let _ = fs::remove_file(dir.join(CHECKED));
    fs::remove_dir_all(dir)
}

/// True when the bundle carries a runtime for this CPU that differs from the installed one.
pub fn runtime_needed(bundle_resources: &Path, p: &Paths, arch: &str) -> bool {
    let Some((_, meta)) = runtime_files(bundle_resources, arch) else { return false };
    let Ok(bundled) = fs::read_to_string(meta) else { return false };
    needs_runtime_update(&bundled, fs::read_to_string(runtime_dir(p).join("RUNTIME.json")).ok().as_deref())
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

    /// Stops a running unpack (tar is killed, its partial folder is deleted), and deletes a finished one's staged
    /// runtime, on its own thread because an import check under way can take a few seconds.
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
    rename_patiently(&staged.dir, &dest)?;
    point_current(p, &build)?;
    for e in fs::read_dir(&root)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // A partial folder another running unpack (a second copy of the app) is writing is left alone.
        let live_partial = name.contains(".partial-") && !stale_partial(&name);
        let keep = name == "current"
            || name == "current.txt"
            || name == build
            || Some(&name) == previous.as_ref()
            || live_partial;
        // The switch is done: an old build that can't move to the Trash now (a file still open, an antivirus scan)
        // is left for the next upgrade instead of reporting the upgrade as failed.
        if !keep && let Err(err) = to_trash(&e.path()) {
            eprintln!("setup: left {} in place: {err}", e.path().display());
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
    let out = python(&runtime_dir(p))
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
    let mut c = python(&runtime_dir(p));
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

/// Stop and wait: shared by every host, so `activate_runtime` never replaces files a running server uses.
pub fn bootout_and_wait(p: &Paths) -> Result<(), LocalError> {
    if !host::is_armed() {
        return Ok(());
    }
    host::stop(p);
    // launchd's `bootout` returns before the job is gone (bootstrapping too early fails with exit 5); systemd and
    // Task Scheduler can take a moment to end the process too. Windows calls the task ended while the process still
    // answers; once `runtime_dir` is another folder, that one would pass for a server the person runs.
    let start = Instant::now();
    while managed_listener(port(p)) || is_loaded() {
        if start.elapsed() > Duration::from_secs(30) {
            return Err(LocalError::Service { disabled: false, msg: "the old server did not stop within 30 s".into() });
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

/// Writes the service definition for this OS and starts it (the launchd `bootstrap`).
pub fn bootstrap(p: &Paths) -> Result<(), LocalError> {
    // Next to a server that answers, ours could only fail to get the port, again every 10 s.
    if hand_made(p) {
        return Err(LocalError::HandMade);
    }
    // After a removal (the runtime is in the Trash) a service would only crash and restart forever.
    if !python_exe(Os::CURRENT, &runtime_dir(p)).exists() {
        return Err(LocalError::Runtime("Tapedeck's server isn't installed; set it up again from the first screen".into()));
    }
    bootout_and_wait(p)?;
    for dir in [p.service.parent(), p.log.parent()].into_iter().flatten() {
        fs::create_dir_all(dir)?;
    }
    host::install(p)
}

pub use host::{is_disabled, is_loaded, restart};

/// Turns the service off for good and removes its definition (uninstall).
pub fn remove_service(p: &Paths) -> Result<(), LocalError> {
    bootout_and_wait(p)?;
    host::unregister(p)?;
    to_trash(&p.service)
}

fn service_error(o: &std::process::Output, what: &str) -> LocalError {
    LocalError::Service {
        disabled: is_disabled(),
        msg: format!("{what} exit {:?}: {}", o.status.code(), String::from_utf8_lossy(&o.stderr).trim()),
    }
}

#[cfg(target_os = "macos")]
mod host {
    use super::*;

    pub fn uid() -> u32 {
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

    /// launchd starts a loaded job again by itself.
    pub use is_loaded as is_armed;

    pub fn stop(_: &Paths) {
        let _ = launchctl(&["bootout", &service()]);
    }

    pub fn install(p: &Paths) -> Result<(), LocalError> {
        use std::os::unix::fs::PermissionsExt;
        fs::write(&p.service, agent_plist(p))?;
        fs::set_permissions(&p.service, fs::Permissions::from_mode(0o644))?;
        let o = launchctl(&["bootstrap", &format!("gui/{}", uid()), &p.service.to_string_lossy()])?;
        if o.status.success() { Ok(()) } else { Err(service_error(&o, "bootstrap")) }
    }

    /// `bootout` (in `remove_service`) already unloaded the agent; its plist goes to the Trash after this.
    pub fn unregister(_: &Paths) -> Result<(), LocalError> {
        Ok(())
    }

    pub fn restart() -> Result<(), LocalError> {
        let o = launchctl(&["kickstart", "-k", &service()])?;
        if o.status.success() {
            Ok(())
        } else {
            Err(LocalError::Service { disabled: is_disabled(), msg: String::from_utf8_lossy(&o.stderr).trim().to_owned() })
        }
    }

    /// The PID of our launchd job while it runs.
    pub fn job_pid() -> Option<i32> {
        let o = launchctl(&["print", &service()]).ok().filter(|o| o.status.success())?;
        parse_job_pid(&String::from_utf8_lossy(&o.stdout))
    }

    /// Who listens on `port`. Run as a normal user, `lsof` only sees this user's processes, so a listener owned by
    /// another account shows up as nothing at all. (libc has `proc_pidfdinfo` but no `socket_fdinfo` to read it with.)
    pub fn listeners(port: u16) -> Vec<Listener> {
        Command::new("/usr/sbin/lsof")
            .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fpu"])
            .output()
            .map(|o| parse_lsof(&String::from_utf8_lossy(&o.stdout), uid()))
            .unwrap_or_default()
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod host {
    use super::*;

    pub fn uid() -> u32 {
        // SAFETY: getuid has no preconditions.
        unsafe { libc::getuid() }
    }

    fn systemctl(args: &[&str]) -> io::Result<std::process::Output> {
        Command::new("systemctl").arg("--user").args(args).output().map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => io::Error::new(
                e.kind(),
                "this Linux has no systemd (systemctl was not found), so Tapedeck can't run its server in the background",
            ),
            _ => e,
        })
    }

    fn checked(args: &[&str]) -> Result<(), LocalError> {
        let o = systemctl(args).map_err(|e| LocalError::Service { disabled: false, msg: e.to_string() })?;
        if o.status.success() { Ok(()) } else { Err(service_error(&o, &format!("systemctl --user {}", args.join(" ")))) }
    }

    /// Running, starting, or waiting to restart after a crash (launchd's "loaded").
    pub fn is_loaded() -> bool {
        systemctl(&["is-active", UNIT]).is_ok_and(|o| unit_running(&String::from_utf8_lossy(&o.stdout)))
    }

    /// A masked unit can't start: the user (or an admin) switched it off.
    pub fn is_disabled() -> bool {
        systemctl(&["is-enabled", UNIT]).is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim().starts_with("masked"))
    }

    /// systemd starts an active unit again by itself.
    pub use is_loaded as is_armed;

    pub fn stop(_: &Paths) {
        let _ = systemctl(&["stop", UNIT]);
    }

    /// Writes the unit, then enables it (starts at every login) and starts it now.
    pub fn install(p: &Paths) -> Result<(), LocalError> {
        fs::write(&p.service, unit_file(p))?;
        checked(&["daemon-reload"])?;
        checked(&["enable", UNIT])?;
        checked(&["restart", UNIT])
    }

    pub fn unregister(_: &Paths) -> Result<(), LocalError> {
        let _ = systemctl(&["disable", UNIT]);
        Ok(())
    }

    pub fn restart() -> Result<(), LocalError> {
        checked(&["restart", UNIT])
    }

    pub fn job_pid() -> Option<i32> {
        let o = systemctl(&["show", "-p", "MainPID", "--value", UNIT]).ok()?;
        String::from_utf8_lossy(&o.stdout).trim().parse().ok().filter(|&p: &i32| p > 0)
    }

    /// Listening sockets on `port` from /proc/net/tcp and tcp6 (each line names the socket's owner uid), and the
    /// PID that holds each one, found through this user's /proc/<pid>/fd links (another user's are unreadable,
    /// and their uid already fails the check).
    pub fn listeners(port: u16) -> Vec<Listener> {
        let me = uid();
        let mut found = Vec::new();
        for f in ["/proc/net/tcp", "/proc/net/tcp6"] {
            if let Ok(t) = fs::read_to_string(f) {
                found.extend(parse_proc_net_tcp(&t, port));
            }
        }
        found.into_iter().map(|(uid, inode)| Listener { pid: socket_pid(inode).unwrap_or(0), mine: uid == me }).collect()
    }

    fn socket_pid(inode: u64) -> Option<i32> {
        let want = format!("socket:[{inode}]");
        fs::read_dir("/proc").ok()?.flatten().find_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let fds = fs::read_dir(e.path().join("fd")).ok()?;
            fds.flatten().any(|fd| fs::read_link(fd.path()).is_ok_and(|l| l.as_os_str() == want.as_str())).then_some(pid)
        })
    }
}

#[cfg(windows)]
mod host {
    use super::*;

    fn schtasks(args: &[&str]) -> io::Result<std::process::Output> {
        let mut c = Command::new("schtasks");
        c.args(args);
        no_window(&mut c);
        output_within(c, Duration::from_secs(30))
    }

    /// The XML of the task `name`; `None` when there is none, or none this account may see (another standard account's).
    fn task_def(name: &str) -> Option<String> {
        let o = schtasks(&["/Query", "/TN", name, "/XML"]).ok().filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&o.stdout).into_owned())
    }

    /// The name of this account's task. All accounts of a computer share one list, so "Tapedeck Server" may be another
    /// one's; this account's has its SID in the name then. (Windows writes the account a task runs as as a SID.)
    fn task() -> String {
        let Some(sid) = win::account_sid() else { return TASK.into() };
        let own = format!("{TASK} {sid}");
        let theirs = |xml: String| xml.contains("<UserId>S-1-") && !xml.contains(&format!("<UserId>{sid}</UserId>"));
        if task_def(&own).is_some() || task_def(TASK).is_some_and(theirs) { own } else { TASK.into() }
    }

    /// PowerShell for what must not depend on the display language: `schtasks` and `netstat` print translated
    /// words ("Wird ausgeführt", "ABHÖREN"); ScheduledTask.State and NetTCPConnection.State are enum names.
    /// Every error stops the script, even one PowerShell would step past (a command or module that can't load, a
    /// script blocked by Constrained Language Mode, AppLocker or WDAC): it exits 1 and this is `None`, as is a
    /// PowerShell that can't start or doesn't finish in 20 s. Only a script that ran to the end gives its output.
    pub(super) fn powershell(script: &str) -> Option<String> {
        // UTF-8 out: redirected Windows PowerShell otherwise writes the OEM code page. Setting it is inside the
        // `try`, since Constrained Language Mode refuses it.
        let script = format!(
            "$ErrorActionPreference = 'Stop'; try {{ [Console]::OutputEncoding = [Text.Encoding]::UTF8; {script} }} catch {{ exit 1 }}"
        );
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]);
        no_window(&mut c);
        let o = output_within(c, Duration::from_secs(20)).ok()?;
        if !o.status.success() {
            eprintln!("powershell failed ({}): {}", o.status, String::from_utf8_lossy(&o.stderr).trim());
            return None;
        }
        Some(String::from_utf8_lossy(&o.stdout).into_owned())
    }

    /// The state script, with `list` as the command that lists every task (a test passes one that doesn't exist).
    /// It lists them all and picks ours from the root folder: asking for the root folder alone fails on a computer
    /// whose root folder is empty.
    pub(super) fn task_script(list: &str) -> String {
        format!(
            "$t = {list} | Where-Object {{ $_.TaskPath -eq '\\' -and $_.TaskName -eq '{}' }}; \"task`t$(if ($t) {{ [string]$t.State }})\"",
            task()
        )
    }

    /// What Task Scheduler says about our task, or `None` when PowerShell gave no answer (it could not start, failed
    /// at any point, or timed out). A task missing from a list that worked is `TaskState::Missing`.
    fn ask_task() -> Option<TaskState> {
        parse_task_state(&powershell(&task_script("Get-ScheduledTask"))?)
    }

    /// "Ready", "Running", "Disabled", "Queued", or `None` when the task is not registered or nobody could tell.
    fn state() -> Option<String> {
        match ask_task()? {
            TaskState::Is(s) => Some(s),
            TaskState::Missing => None,
        }
    }

    /// `DOMAIN\name`: the account the task runs as.
    pub fn user() -> String {
        let name = std::env::var("USERNAME").unwrap_or_default();
        match std::env::var("USERDOMAIN") {
            Ok(d) if !d.is_empty() => format!("{d}\\{name}"),
            _ => name,
        }
    }

    pub fn is_loaded() -> bool {
        matches!(state().as_deref(), Some("Running" | "Queued"))
    }

    /// Disabled in Task Scheduler.
    pub fn is_disabled() -> bool {
        state().as_deref() == Some("Disabled")
    }

    pub fn is_armed() -> bool {
        armed_or_unknown(ask_task())
    }

    /// Ends the server. First its task loses the trigger that would start it again within a minute; `install` brings that
    /// back.
    pub fn stop(p: &Paths) {
        if let Err(e) = register(p, false) {
            eprintln!("setup: the stopped server may start again: {e}");
        }
        let _ = schtasks(&["/End", "/TN", &task()]);
    }

    /// Makes the task, or replaces it.
    pub(super) fn register(p: &Paths, keep_alive: bool) -> Result<(), LocalError> {
        fs::write(&p.service, utf16_with_bom(&task_xml(p, &runtime_dir(p), &user(), keep_alive)))?;
        let file = p.service.to_string_lossy().into_owned();
        let create = |name: &str| schtasks(&["/Create", "/TN", name, "/XML", &file, "/F"]);
        let name = task();
        let mut o = create(&name)?;
        // Refused, and there is no such task to be seen: another account has one of that name.
        if !o.status.success() && task_def(&name).is_none() && let Some(sid) = win::account_sid() {
            o = create(&format!("{TASK} {sid}"))?;
        }
        if o.status.success() { Ok(()) } else { Err(service_error(&o, "schtasks /Create")) }
    }

    /// Writes the task (re-made at every start, so it names the runtime folder in use now), then
    /// starts it. A task the user disabled stays disabled: setup shows the "switched off" screen instead, as
    /// launchd refuses a job switched off in Login Items.
    pub fn install(p: &Paths) -> Result<(), LocalError> {
        if is_disabled() {
            return Err(LocalError::Service { disabled: true, msg: format!("the task \"{}\" is disabled", task()) });
        }
        register(p, true)?;
        run() // nothing to end first: `bootstrap` stopped the server, and the task may already be starting it again
    }

    pub fn unregister(_: &Paths) -> Result<(), LocalError> {
        let o = schtasks(&["/Delete", "/TN", &task(), "/F"])?;
        if o.status.success() || state().is_none() { Ok(()) } else { Err(service_error(&o, "schtasks /Delete")) }
    }

    /// `/End` returns before the process has gone; a new instance started at once could find the port still held.
    pub fn restart() -> Result<(), LocalError> {
        let _ = schtasks(&["/End", "/TN", &task()]);
        let start = Instant::now();
        while is_loaded() && start.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(250));
        }
        run()
    }

    fn run() -> Result<(), LocalError> {
        let o = schtasks(&["/Run", "/TN", &task()])?;
        if o.status.success() { Ok(()) } else { Err(service_error(&o, "schtasks /Run")) }
    }

    /// Task Scheduler names no PID; `listeners` checks the program instead.
    pub fn job_pid() -> Option<i32> {
        None
    }

    /// Listeners on `port` (IPv4 and IPv6), read from Windows' TCP table, each with whether it runs as this user and
    /// its program (`win`). This runs before the window opens (the session check), so it starts no process: the
    /// PowerShell + CIM query it replaced took seconds there. The task's state is asked only when a listener of this
    /// user's is not our server's pythonw (`listener_mine`), and a state nobody could read counts as running, so
    /// such a listener is not trusted with the owner token.
    pub fn listeners(port: u16) -> Vec<Listener> {
        let ours = runtime_dir(&paths(&home())).join("pythonw.exe");
        let mut running = None;
        win::listening_pids(port)
            .into_iter()
            .map(|pid| {
                let (user, exe) = win::process(pid).unwrap_or_default();
                let mine = listener_mine(user, &exe, &ours, || *running.get_or_insert_with(|| running_or_unknown(ask_task())));
                Listener { pid: pid as i32, mine }
            })
            .collect()
    }
}

/// Windows: a listener is ours when it runs as this user and is our server's program (compared without case, as
/// Windows paths are). Another program of this user's counts only while our task is not running (a server the owner
/// started by hand, F4); `task_running` is asked only in that case, since it starts PowerShell.
#[cfg_attr(not(windows), allow(dead_code))]
fn listener_mine(user: bool, exe: &Path, ours: &Path, task_running: impl FnOnce() -> bool) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
    user && (norm(exe) == norm(ours) || !task_running())
}

/// Our Scheduled Task as PowerShell reported it.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum TaskState {
    /// The task list was read and ours is not in it.
    Missing,
    /// "Ready", "Running", "Disabled", "Queued", …
    Is(String),
}

/// The state script's `task<TAB><state>` line (an empty state: no such task). No such line is no answer (`None`):
/// PowerShell failed before it printed one.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_task_state(out: &str) -> Option<TaskState> {
    let state = out.lines().find_map(|l| l.trim_end_matches('\r').strip_prefix("task\t"))?.trim();
    Some(if state.is_empty() { TaskState::Missing } else { TaskState::Is(state.to_owned()) })
}

/// For the listener check: our task runs, or nobody could tell. Failing closed keeps the owner token from a
/// listener that is not our server whenever Task Scheduler can't be asked.
#[cfg_attr(not(windows), allow(dead_code))]
fn running_or_unknown(state: Option<TaskState>) -> bool {
    match state {
        Some(TaskState::Missing) => false,
        Some(TaskState::Is(s)) => matches!(s.as_str(), "Running" | "Queued"),
        None => true,
    }
}

/// For stopping the server: it runs, or its task will start it (one that crashed is only down until the next minute), or
/// nobody could tell. Ending a task that doesn't run does nothing.
#[cfg_attr(not(windows), allow(dead_code))]
fn armed_or_unknown(state: Option<TaskState>) -> bool {
    match state {
        Some(TaskState::Missing) => false,
        Some(TaskState::Is(s)) => s != "Disabled",
        None => true,
    }
}

/// PIDs listening on `port` from the IPv4 and IPv6 tables, as (port, pid) rows. Without the IPv4 table there is no
/// answer at all: the app talks to the server over 127.0.0.1, and the IPv6 table alone can't say who holds that.
#[cfg_attr(not(windows), allow(dead_code))]
fn pids_on(port: u16, v4: Option<Vec<(u16, u32)>>, v6: Option<Vec<(u16, u32)>>) -> Vec<u32> {
    let Some(v4) = v4 else { return Vec::new() };
    let mut pids: Vec<u32> = v4.into_iter().chain(v6.unwrap_or_default()).filter(|&(p, _)| p == port).map(|(_, pid)| pid).collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// A port as Windows' TCP tables store it: network byte order in the low 16 bits of a u32.
#[cfg_attr(not(windows), allow(dead_code))]
fn table_port(dw: u32) -> u16 {
    u16::from_be(dw as u16)
}

/// Windows facts the app asks at every start, read from Win32 directly: starting `powershell` (with CIM) for them
/// took seconds before the window could open.
#[cfg(windows)]
mod win {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    };
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    /// The listening-socket table for one address family: a u32 count, then the rows (u32-aligned).
    fn table(af: u32) -> Option<Vec<u32>> {
        let mut size = 0u32;
        // SAFETY: a null table with size 0 only asks for the size needed.
        unsafe { GetExtendedTcpTable(null_mut(), &mut size, 0, af, TCP_TABLE_OWNER_PID_LISTENER, 0) };
        for _ in 0..4 {
            let mut buf = vec![0u32; (size as usize).div_ceil(4) + 1];
            let mut len = (buf.len() * 4) as u32;
            // SAFETY: `buf` is `len` writable bytes, aligned for the table's u32 fields.
            let r = unsafe { GetExtendedTcpTable(buf.as_mut_ptr().cast(), &mut len, 0, af, TCP_TABLE_OWNER_PID_LISTENER, 0) };
            match r {
                0 => return Some(buf),
                ERROR_INSUFFICIENT_BUFFER => size = len, // a socket opened meanwhile
                _ => return None,
            }
        }
        None
    }

    /// The rows after the count, at most as many as fit in `buf`.
    fn rows<T: Copy>(buf: &[u32]) -> Vec<T> {
        let Some((&count, rest)) = buf.split_first() else { return Vec::new() };
        let n = (count as usize).min(rest.len() * 4 / std::mem::size_of::<T>());
        let first = rest.as_ptr().cast::<T>();
        // SAFETY: `n` rows of `T` fit after the count; read_unaligned needs no alignment.
        (0..n).map(|i| unsafe { first.add(i).read_unaligned() }).collect()
    }

    /// PIDs listening on TCP `port`, IPv4 and IPv6; none when the IPv4 table can't be read (`pids_on`).
    pub fn listening_pids(port: u16) -> Vec<u32> {
        let v4 = table(AF_INET).map(|t| {
            rows::<MIB_TCPROW_OWNER_PID>(&t).iter().map(|r| (super::table_port(r.dwLocalPort), r.dwOwningPid)).collect()
        });
        let v6 = table(AF_INET6).map(|t| {
            rows::<MIB_TCP6ROW_OWNER_PID>(&t).iter().map(|r| (super::table_port(r.dwLocalPort), r.dwOwningPid)).collect()
        });
        super::pids_on(port, v4, v6)
    }

    /// The user a process runs as: its token's TOKEN_USER (the SID inside it), in a u64-aligned buffer.
    fn token_user(process: HANDLE) -> Option<Vec<u64>> {
        let mut token: HANDLE = null_mut();
        // SAFETY: `process` is a live process handle (or the current-process pseudo handle); `token` is written.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let mut len = 0u32;
        // SAFETY: a null buffer with length 0 only asks for the length needed.
        unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &mut len) };
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: `buf` holds `buf.len() * 8` writable bytes, aligned for TOKEN_USER.
        let ok = unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut len) } != 0;
        // SAFETY: `token` came from OpenProcessToken and is closed once.
        unsafe { CloseHandle(token) };
        ok.then_some(buf)
    }

    /// This account's SID as text ("S-1-5-21-…"), which no other account has and a rename doesn't change.
    pub fn account_sid() -> Option<String> {
        // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing.
        let user = token_user(unsafe { GetCurrentProcess() })?;
        let mut text = null_mut();
        // SAFETY: `user` holds a TOKEN_USER whose SID points inside it; `text` is then a NUL-ended string, freed once.
        unsafe {
            if ConvertSidToStringSidW((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text) == 0 {
                return None;
            }
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            Some(sid)
        }
    }

    /// For `pid`: does it run as this user, and its program. `None` when Windows won't open it (another user's
    /// process, or one that has ended).
    pub fn process(pid: u32) -> Option<(bool, PathBuf)> {
        // SAFETY: plain call; a null handle means no access.
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h.is_null() {
            return None;
        }
        let mut name = vec![0u16; 32_768];
        let mut len = name.len() as u32;
        // SAFETY: `name` holds `len` UTF-16 units; Windows writes at most that many and sets `len`.
        let exe = (unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, name.as_mut_ptr(), &mut len) } != 0)
            .then(|| PathBuf::from(OsString::from_wide(&name[..len as usize])));
        // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing.
        let mine = match (token_user(h), token_user(unsafe { GetCurrentProcess() })) {
            (Some(theirs), Some(ours)) => {
                let sid = |b: &[u64]| unsafe { (*b.as_ptr().cast::<TOKEN_USER>()).User.Sid };
                // SAFETY: both buffers hold a TOKEN_USER whose SID points inside the same buffer, alive here.
                unsafe { EqualSid(sid(&theirs), sid(&ours)) != 0 }
            }
            _ => false,
        };
        // SAFETY: `h` came from OpenProcess and is closed once.
        unsafe { CloseHandle(h) };
        Some((mine, exe?))
    }
}

/// `is-active` output that counts as loaded.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn unit_running(is_active: &str) -> bool {
    matches!(is_active.trim(), "active" | "activating" | "reloading" | "deactivating")
}

/// (uid, inode) of each socket listening on `port` (state 0A) in /proc/net/tcp or tcp6.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn parse_proc_net_tcp(table: &str, port: u16) -> Vec<(u32, u64)> {
    table
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let local_port = u16::from_str_radix(f.get(1)?.rsplit_once(':')?.1, 16).ok()?;
            (local_port == port && *f.get(3)? == "0A").then(|| Some((f.get(7)?.parse().ok()?, f.get(9)?.parse().ok()?)))?
        })
        .collect()
}

/// One small HTTP/1.0 request over loopback. `None` when nothing answers.
fn http_get(addr: SocketAddr, path: &str, token: Option<&str>) -> Option<(u16, String)> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(3))).ok()?;
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: {addr}\r\n{auth}Connection: close\r\n\r\n").as_bytes()).ok()?;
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

/// A process listening on a TCP port. `mine`: it runs as this user (uid on unix, the account on Windows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listener {
    pub pid: i32,
    pub mine: bool,
}

/// `lsof -F pu` output; `me` is this user's uid.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_lsof(out: &str, me: u32) -> Vec<Listener> {
    let mut found = Vec::new();
    let mut pid = None;
    for l in out.lines() {
        if let Some(p) = l.strip_prefix('p') {
            pid = p.parse().ok();
        } else if let (Some(u), Some(pid)) = (l.strip_prefix('u'), pid)
            && let Ok(uid) = u.parse::<u32>()
        {
            found.push(Listener { pid, mine: uid == me });
        }
    }
    found
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_job_pid(print: &str) -> Option<i32> {
    print.lines().find_map(|l| l.trim().strip_prefix("pid = ")?.trim().parse().ok())
}

/// The owner token may only go to a listener this user runs, and to our service's process when the service
/// manager names one (launchd, systemd). Nothing found (nothing listening, or another account's process) is a no.
pub fn listener_is_ours(found: &[Listener], job: Option<i32>) -> bool {
    !found.is_empty() && found.iter().all(|l| l.mine && job.is_none_or(|j| l.pid == j))
}

/// Checked before anything sends the owner token to `port`. Blocking (runs lsof/launchctl, reads /proc and runs
/// systemctl, or runs netstat/tasklist).
pub fn token_target_ok(port: u16) -> bool {
    listener_is_ours(&host::listeners(port), host::job_pid())
}

/// The same for the session the app opens with. A service of ours that can't get its port has no process most of the time,
/// so once it is installed only its own process counts, not any program of this user's.
fn session_target_ok(port: u16) -> bool {
    if paths(&home()).service.is_file() { managed_listener(port) } else { token_target_ok(port) }
}

/// The app's own managed server holds `port`: Local mode, the saved port, and every listener is the service's process.
/// Stricter than `token_target_ok`, which also trusts any process of this user's while no managed job runs (an
/// `ssh -L` tunnel, a server started by hand). Blocking, like `token_target_ok`.
pub fn own_server(port: u16) -> bool {
    let p = paths(&home());
    read_mode(&p) == Some(Mode::Local) && port == self::port(&p) && managed_listener(port)
}

/// launchd and systemd name the job's PID: every listener must be that process, run by this user.
#[cfg(not(windows))]
pub fn managed_listener(port: u16) -> bool {
    job_owns(&host::listeners(port), host::job_pid())
}

#[cfg_attr(windows, allow(dead_code))]
fn job_owns(found: &[Listener], job: Option<i32>) -> bool {
    job.is_some() && listener_is_ours(found, job)
}

/// Task Scheduler names no PID: every listener must be our runtime's pythonw, run by this user.
#[cfg(windows)]
pub fn managed_listener(port: u16) -> bool {
    let ours = runtime_dir(&paths(&home())).join("pythonw.exe");
    let pids = win::listening_pids(port);
    !pids.is_empty()
        && pids.iter().all(|&pid| win::process(pid).is_some_and(|(user, exe)| listener_mine(user, &exe, &ours, || true)))
}

/// True when the server on `port` accepts this token (`/api/whoami` → 200). The token is sent only when the
/// listener passes `token_target_ok`.
pub fn token_works(port: u16, token: &str) -> bool {
    token_works_if(port, token, token_target_ok)
}

fn token_works_if(port: u16, token: &str, owner_ok: impl Fn(u16) -> bool) -> bool {
    owner_ok(port) && http_get(loopback(port), "/api/whoami", Some(token)).is_some_and(|(code, _)| code == 200)
}

/// The PID listening on `port` (this user's processes only), for the keep-awake assertion.
pub fn listener_pid(port: u16) -> Option<i32> {
    host::listeners(port).first().map(|l| l.pid)
}

/// GET `path` from the local server with the owner token. The token goes only to a listener that passes
/// `token_target_ok`, unless `trusted` (the dev harness, which was handed its own server and token).
pub fn owner_get(port: u16, path: &str, token: &str, trusted: bool) -> Option<(u16, String)> {
    if !trusted && !token_target_ok(port) {
        return None;
    }
    http_get(loopback(port), path, Some(token))
}

pub fn healthy(port: u16) -> bool {
    is_tapedeck_health(port)
}

/// F4: a Tapedeck that isn't our service answers on the saved port and takes this env file's owner token, so the person
/// runs it themselves.
pub fn hand_made(p: &Paths) -> bool {
    let port = port(p);
    healthy(port)
        && !managed_listener(port)
        && fs::read_to_string(&p.env).ok().as_deref().and_then(owner_token).is_some_and(|t| token_works(port, &t))
}

/// Other devices that played from the server in the last 10 minutes (`/api/listeners`, owner token). Blocking.
/// Like `owner_get`: the token goes only to a listener that passes `token_target_ok`, unless `trusted` (the dev
/// harness, which was handed its own server and token).
pub fn listening_devices(port: u16, token: &str, trusted: bool) -> Option<u32> {
    devices_if(port, token, |p| trusted || token_target_ok(p))
}

fn devices_if(port: u16, token: &str, owner_ok: impl Fn(u16) -> bool) -> Option<u32> {
    owner_ok(port).then(|| devices_at(loopback(port), token)).flatten()
}

fn devices_at(addr: SocketAddr, token: &str) -> Option<u32> {
    let (code, body) = http_get(addr, "/api/listeners", Some(token))?;
    let v: serde_json::Value = serde_json::from_str(&body).ok().filter(|_| code == 200)?;
    v["devices"].as_u64().and_then(|n| u32::try_from(n).ok())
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
        std::thread::sleep(Duration::from_millis(step_ms));
        step_ms = (step_ms * 2).min(250);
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

/// `to_trash`, retried for up to 5 s on Windows, where a server that was just stopped can still hold its runtime's
/// files for a moment. Each refusal is printed (the uninstaller logs it).
#[cfg_attr(not(windows), allow(dead_code))]
fn to_trash_patiently(path: &Path) -> Result<(), LocalError> {
    let mut tries = if cfg!(windows) { 20 } else { 1 };
    loop {
        match to_trash(path) {
            Err(e) if tries > 1 => {
                eprintln!("couldn't move {} to the Recycle Bin yet: {e}", path.display());
                tries -= 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            r => return r,
        }
    }
}

/// The running app's single-instance files (`deeplink.rs`), kept open in the support folder while it runs.
#[cfg_attr(not(windows), allow(dead_code))]
const LIVE_FILES: [&str; 2] = ["player.lock", "player.ipc"];

/// One of `LIVE_FILES`, compared without case as Windows names are.
#[cfg_attr(not(windows), allow(dead_code))]
fn live_file(name: &std::ffi::OsStr) -> bool {
    LIVE_FILES.iter().any(|f| name.to_string_lossy().eq_ignore_ascii_case(f))
}

/// Windows: the support folder's contents go to the Recycle Bin one by one, all but `LIVE_FILES`, because Windows
/// won't move a folder with a file open in it, and the app that removes its server from its menu holds
/// `player.lock`. Those two are then deleted, and the folder too once it is empty (the app quits right after).
#[cfg_attr(not(windows), allow(dead_code))]
fn trash_support(support: &Path) -> Result<(), LocalError> {
    let Ok(entries) = fs::read_dir(support) else { return Ok(()) };
    for e in entries.flatten() {
        if !live_file(&e.file_name()) {
            to_trash_patiently(&e.path())?;
        }
    }
    for f in LIVE_FILES {
        let _ = fs::remove_file(support.join(f));
    }
    let _ = fs::remove_dir(support);
    Ok(())
}

/// Moves the agent, its plist, the runtime and the logs to the Trash, and turns off the server's secure address
/// (Listen anywhere). With `delete_data`, also the env file and the server's data folder. The music folder is never
/// touched.
pub fn uninstall(p: &Paths, delete_data: bool) -> Result<(), LocalError> {
    let data = if delete_data { Some(data_to_trash(p, &home())?) } else { None };
    let port = port(p); // read before its folder goes
    remove_service(p)?;
    // A Tapedeck that still answers there isn't ours (started by hand, or another account's), and neither is its address.
    if !healthy(port)
        && let Some(cli) = anywhere::cli()
    {
        anywhere::release(&cli, port);
    }
    if cfg!(windows) { trash_support(&p.support)? } else { to_trash(&p.support)? }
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
    let env = read_env(p)?.unwrap_or_default();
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
    let (name, tail) = rest.split_at(rest.find(std::path::is_separator).unwrap_or(rest.len()));
    let base = if name.is_empty() { Some(home.to_path_buf()) } else { user_home(name) };
    match base {
        Some(b) => {
            let joined = format!("{}{tail}", b.to_string_lossy().trim_end_matches('/'));
            PathBuf::from(if joined.is_empty() { "/" } else { &joined })
        }
        None => PathBuf::from(v),
    }
}

#[cfg(windows)]
fn user_home(_: &str) -> Option<PathBuf> {
    None // Python's expanduser on Windows treats `~name` as a sibling of this home; too rare to follow here.
}

#[cfg(unix)]
fn user_home(name: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(name).ok()?;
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

/// Can this computer itself reach YouTube Music, without the server's proxy? (TCP to music.youtube.com:443, 3 s.) Blocking.
pub fn online() -> bool {
    let Ok(addrs) = ("music.youtube.com", 443).to_socket_addrs() else { return false };
    addrs.into_iter().any(|a| TcpStream::connect_timeout(&a, Duration::from_secs(3)).is_ok())
}

/// Windows has no getifaddrs: the address a UDP socket would send from toward a private address. `connect` on
/// UDP only picks a route; nothing is sent.
#[cfg(windows)]
pub fn lan_ip() -> Option<Ipv4Addr> {
    let s = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((Ipv4Addr::new(192, 168, 255, 255), 9)).or_else(|_| s.connect((Ipv4Addr::new(10, 255, 255, 255), 9))).ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() && !ip.is_link_local() => Some(ip),
        _ => None,
    }
}

/// This computer's Wi-Fi/Ethernet IPv4 address, read from the interfaces at runtime (private ranges first).
#[cfg(unix)]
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
    pick_lan(found, Os::CURRENT)
}

/// The phone address among (interface, address) pairs. macOS: `en*` first, then private ranges (as before).
/// Linux also prefers Wi-Fi (`wl*`) and `eth*`, and skips container and VM bridges (`docker0`, `br-…`, `virbr0`,
/// `veth…`), which phones cannot reach.
#[cfg_attr(windows, allow(dead_code))]
fn pick_lan(mut found: Vec<(String, Ipv4Addr)>, os: Os) -> Option<Ipv4Addr> {
    if os == Os::Linux {
        let virtual_if = |n: &str| ["docker", "br-", "virbr", "veth", "lxc", "cni", "flannel", "podman", "tailscale"].iter().any(|p| n.starts_with(p));
        found.retain(|(n, _)| !virtual_if(n));
    }
    let physical = |n: &str| n.starts_with("en") || (os == Os::Linux && (n.starts_with("wl") || n.starts_with("eth")));
    found.sort_by_key(|(name, ip)| (!physical(name), !ip.is_private(), name.clone()));
    found.first().map(|(_, ip)| *ip)
}

/// What a phone on the same Wi-Fi opens, e.g. `http://<lan ip>:4540`.
pub fn lan_address(port: u16) -> Option<String> {
    lan_ip().map(|ip| format!("http://{ip}:{port}"))
}

/// The session for this computer's own server: the one its person signed in with here (`saved`), else the owner token
/// from the env file. That token opens no encrypted listening history, so a password sign-in has to outlive the app.
pub fn own_session(p: &Paths, saved: Option<Session>) -> Option<Session> {
    let base = local_base(port(p));
    saved.filter(|s| s.base == base).or_else(|| {
        let token = owner_token(&fs::read_to_string(&p.env).ok()?)?;
        Some(Session { base, token })
    })
}

/// Remote mode: the saved session (a file on a Mac, elsewhere the credential store, or that file when the store can't
/// keep it). Local mode: `own_session`; the env file's token is never copied into the Keychain, and signing out forgets
/// it for this run only. No session is handed out while our port is held by a process that fails `session_target_ok`;
/// setup then runs, and moves the server to a free port when it has to.
pub struct DesktopStore {
    inner: Box<dyn SessionStore>,
    paths: Paths,
    signed_out: AtomicBool,
    owner_ok: fn(u16) -> bool,
}

impl DesktopStore {
    pub fn new(inner: Box<dyn SessionStore>) -> Self {
        Self { inner, paths: paths(&home()), signed_out: AtomicBool::new(false), owner_ok: session_target_ok }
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
        own_session(&self.paths, self.inner.load())
    }
    fn save(&self, s: &Session) {
        if self.local() {
            self.signed_out.store(false, Ordering::Relaxed);
            // Only what a person signed in with to this server is kept.
            if own_session(&self.paths, None).is_none_or(|own| own.base != s.base || own.token == s.token) {
                return;
            }
        }
        self.inner.save(s);
    }
    fn clear(&self) {
        if self.local() {
            self.signed_out.store(true, Ordering::Relaxed);
        }
        self.inner.clear();
    }
    // Settings kept beside the session, the same in local and remote mode: without these the trait's defaults ran,
    // so the volume was never kept and the shortcuts tip showed on every launch.
    fn volume(&self) -> Option<f32> {
        self.inner.volume()
    }
    fn save_volume(&self, v: f32) {
        self.inner.save_volume(v)
    }
    fn repeat(&self) -> Repeat {
        self.inner.repeat()
    }
    fn save_repeat(&self, r: Repeat) {
        self.inner.save_repeat(r)
    }
    fn output_device(&self) -> Option<String> {
        self.inner.output_device()
    }
    fn save_output_device(&self, name: Option<&str>) {
        self.inner.save_output_device(name)
    }
    fn shortcuts_shown(&self) -> bool {
        self.inner.shortcuts_shown()
    }
    fn save_shortcuts_shown(&self) {
        self.inner.save_shortcuts_shown()
    }
    fn include_videos(&self) -> bool {
        self.inner.include_videos()
    }
    fn save_include_videos(&self, on: bool) {
        self.inner.save_include_videos(on)
    }
    fn autoplay(&self) -> bool {
        self.inner.autoplay()
    }
    fn save_autoplay(&self, on: bool) {
        self.inner.save_autoplay(on)
    }
    fn spatial(&self) -> bool {
        self.inner.spatial()
    }
    fn save_spatial(&self, on: bool) {
        self.inner.save_spatial(on)
    }
    fn low_memory(&self) -> bool {
        self.inner.low_memory()
    }
    fn save_low_memory(&self, on: bool) {
        self.inner.save_low_memory(on)
    }
    fn mini_player(&self) -> bool {
        self.inner.mini_player()
    }
    fn save_mini_player(&self, on: bool) {
        self.inner.save_mini_player(on)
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

    /// One canned HTTP answer from a throwaway listener; returns its address and the request it got.
    fn answer_once(answer: &'static str) -> (SocketAddr, std::thread::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            // Read the whole request first: answering and closing early would reset the client's connection.
            let mut req = Vec::new();
            let mut buf = [0u8; 2048];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
            }
            s.write_all(answer.as_bytes()).unwrap();
            String::from_utf8_lossy(&req).into_owned()
        });
        (addr, h)
    }

    #[test]
    fn listeners_reads_the_device_count_with_the_owner_token() {
        let (addr, h) = answer_once("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"devices\": 2}");
        assert_eq!(devices_at(addr, "tok-123"), Some(2));
        let req = h.join().unwrap();
        assert!(req.starts_with("GET /api/listeners ") && req.contains("Authorization: Bearer tok-123"), "{req}");
        let (addr, h) = answer_once("HTTP/1.0 403 Forbidden\r\n\r\n{\"devices\": 9}");
        assert_eq!(devices_at(addr, "agent"), None, "a refused request is no count");
        h.join().unwrap();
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
    #[cfg(unix)]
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

    /// Removing the server while the app runs: everything in the support folder goes except the app's open lock,
    /// which Windows would not let the whole folder move with. (Tests never use the real Recycle Bin, so the
    /// sharing violation itself is checked in CI by `installer-check.ps1`.)
    #[test]
    fn removing_the_server_leaves_the_running_apps_lock_alone() {
        let d = tmp("support-lock");
        fs::create_dir_all(d.join("runtime").join("b1-x86_64")).unwrap();
        fs::write(d.join("port"), "4540\n").unwrap();
        fs::write(d.join("player.ipc"), [0u8; 34]).unwrap();
        let lock = fs::File::options().read(true).write(true).create(true).truncate(false).open(d.join("player.lock")).unwrap();
        lock.try_lock().unwrap();
        trash_support(&d).unwrap();
        assert!(!d.join("runtime").exists() && !d.join("port").exists(), "the runtime and settings went");
        drop(lock);
        assert!(trash_support(&d.join("missing")).is_ok(), "no folder: nothing to do");
        assert!(live_file("PLAYER.LOCK".as_ref()) && live_file("player.ipc".as_ref()));
        assert!(!live_file("player.lock.old".as_ref()) && !live_file("port".as_ref()));
    }

    /// The real state script on Windows: when its list command can't run (a module that won't load looks the same
    /// to PowerShell), the answer is "unknown", which the listener check treats as our task running. Before every
    /// error stopped the script, it printed an empty state here, read as "no task", and trusted the listener.
    #[cfg(windows)]
    #[test]
    fn windows_task_state_fails_closed_when_powershell_cannot_list_tasks() {
        let broken = host::powershell(&host::task_script("Get-TapedeckNoSuchCommand")).and_then(|o| parse_task_state(&o));
        assert_eq!(broken, None, "a failed list is no answer");
        assert!(running_or_unknown(broken), "no answer counts as our task running");
        let real = host::powershell(&host::task_script("Get-ScheduledTask")).and_then(|o| parse_task_state(&o));
        assert!(real.is_some(), "the real list answers (Missing or a state)");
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
        // Which folder a file in another encoding names, nobody can tell: the usual one isn't taken in its place.
        fs::write(&p.env, b"TAPEDECK_LIBRARY=/m/M\xfasica\nTAPEDECK_DATA=/srv/tapedeck\n").unwrap();
        assert!(data_to_trash(&p, &home).is_err(), "a settings file that can't be read was taken for an empty one");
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
    #[cfg(unix)]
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

    /// `~root` is /var/root on macOS.
    #[cfg(target_os = "macos")]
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

    /// Unix only: on Windows `Path::join` writes `\`, so these unix path strings would not appear.
    #[cfg(unix)]
    #[test]
    fn plist_runs_from_application_support_on_all_interfaces() {
        let home = Path::new("/Users/jane");
        let x = agent_plist(&paths_for(Os::Mac, home));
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

    /// Unix only: on Windows `Path::join` writes `\`, so these unix path strings would not appear.
    #[cfg(unix)]
    #[test]
    fn plist_escapes_home_path() {
        let home = Path::new("/Users/a&b<c");
        let x = agent_plist(&paths_for(Os::Mac, home));
        assert!(x.contains("/Users/a&amp;b&lt;c/Library/Application Support/Tapedeck/runtime/current/bin/python3"));
        assert!(!x.contains("a&b<c"));
    }

    #[test]
    fn merge_env_keeps_existing_lines_byte_for_byte() {
        let old = "# mine\nTAPEDECK_LIBRARY=/Volumes/music\nTAPEDECK_OWNER_TOKEN=abcdefghijklmnopqrstuvwx\nexport X='y'";
        let merged = merge_env(Some(old), Path::new("/Users/jane/Music/Tapedeck"));
        assert_eq!(merged, format!("{old}\nTAPEDECK_BEHIND_TAILSCALE_SERVE=1\n"), "old lines untouched, the flag added");
        assert_eq!(merge_env(Some(&merged), Path::new("/x")), merged, "a second run changes nothing");
        let tokens = "TAPEDECK_OWNER_TOKEN=abcdefghijklmnopqrstuvwx\nTAPEDECK_AGENT_TOKEN=zyxwvutsrqponmlkjihgfedc";
        let merged = merge_env(Some(tokens), Path::new("/Users/jane/Music/Tapedeck"));
        assert!(merged.starts_with(&format!("{tokens}\n")));
        assert!(merged.ends_with("\nTAPEDECK_LIBRARY=/Users/jane/Music/Tapedeck\nTAPEDECK_BEHIND_TAILSCALE_SERVE=1\n"));
    }

    #[test]
    fn merge_env_keeps_a_hand_set_serve_flag() {
        let mine = "TAPEDECK_LIBRARY=/m\nTAPEDECK_BEHIND_TAILSCALE_SERVE=0\n";
        assert_eq!(merge_env(Some(mine), Path::new("/m")), mine);
    }

    #[test]
    fn merge_env_adds_library_when_missing() {
        assert_eq!(
            merge_env(None, Path::new("/Users/Jane Doe/Music/Tapedeck")),
            "TAPEDECK_LIBRARY=/Users/Jane Doe/Music/Tapedeck\nTAPEDECK_BEHIND_TAILSCALE_SERVE=1\n"
        );
        assert_eq!(
            merge_env(Some("# TAPEDECK_LIBRARY=/old\nTAPEDECK_LIBRARY=\n"), Path::new("/m")),
            "# TAPEDECK_LIBRARY=/old\nTAPEDECK_LIBRARY=\nTAPEDECK_LIBRARY=/m\nTAPEDECK_BEHIND_TAILSCALE_SERVE=1\n"
        );
        assert_eq!(library_of(&merge_env(None, Path::new("/m/T")), Path::new("/h")), Some(PathBuf::from("/m/T")));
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

    #[cfg(target_os = "macos")]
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
        let mac = |a| runtime_files_for(Os::Mac, r, a);
        assert_eq!(mac("aarch64"), Some((r.join("runtime-arm64.tar.xz"), r.join("runtime-arm64.json"))));
        assert_eq!(mac("x86_64"), Some((r.join("runtime-x86_64.tar.xz"), r.join("runtime-x86_64.json"))));
        assert_eq!(mac("powerpc"), None);
        let r = Path::new("/opt/tapedeck/resources");
        for os in [Os::Linux, Os::Windows] {
            let gz = Some((r.join("runtime-x86_64.tar.gz"), r.join("runtime-x86_64.json")));
            assert_eq!(runtime_files_for(os, r, "x86_64"), gz, "{os:?}");
            assert_eq!(runtime_files_for(os, r, "aarch64"), None, "no ARM runtime is built for {os:?}");
        }
    }

    #[test]
    fn owner_token_ignores_comments() {
        let env = "# TAPEDECK_OWNER_TOKEN=commented\nTAPEDECK_AGENT_TOKEN=agent-token-123456\nTAPEDECK_OWNER_TOKEN=owner-token-abcdefgh\n";
        assert_eq!(owner_token(env).as_deref(), Some("owner-token-abcdefgh"));
        assert_eq!(owner_token("# TAPEDECK_OWNER_TOKEN=x\n"), None);
        assert_eq!(owner_token("TAPEDECK_OWNER_TOKEN='quoted-owner-token'\n").as_deref(), Some("quoted-owner-token"));
    }

    /// Notepad and PowerShell can put a byte-order mark in front of a UTF-8 file. The server skips it, so the app has to as
    /// well: otherwise it finds no owner token and setup never ends, or it takes a later one the server doesn't use.
    #[test]
    fn a_byte_order_mark_does_not_hide_the_first_setting() {
        let env = "\u{feff}TAPEDECK_OWNER_TOKEN=owner-token-0123456789\nTAPEDECK_AGENT_TOKEN=agent-token-0123456789\n";
        assert!(tokens_complete(env));
        let twice = format!("{env}TAPEDECK_OWNER_TOKEN=a-later-token-0123456789\n");
        assert_eq!(owner_token(&twice).as_deref(), Some("owner-token-0123456789"));
        let library = "\u{feff}TAPEDECK_LIBRARY=/srv/music\nTAPEDECK_BEHIND_TAILSCALE_SERVE=1\n";
        assert_eq!(merge_env(Some(library), Path::new("/m")), library, "the file stays as it is");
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

    #[cfg(unix)]
    #[test]
    fn write_env_is_private_and_keeps_tokens() {
        use std::os::unix::fs::PermissionsExt;
        let p = paths(&tmp("env"));
        fs::create_dir_all(p.env.parent().unwrap()).unwrap();
        fs::write(&p.env, "TAPEDECK_OWNER_TOKEN=owner-token-abcdefgh\n").unwrap();
        write_env(&p, Path::new("/Users/x/Music/Tapedeck")).unwrap();
        let text = fs::read_to_string(&p.env).unwrap();
        assert_eq!(
            text,
            "TAPEDECK_OWNER_TOKEN=owner-token-abcdefgh\nTAPEDECK_LIBRARY=/Users/x/Music/Tapedeck\nTAPEDECK_BEHIND_TAILSCALE_SERVE=1\n"
        );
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

    /// Windows Firewall allows a program by its full path, so the server keeps one path across updates: with a new one
    /// the person's "Allow access" no longer counts, and phones are blocked until somebody answers again.
    #[test]
    fn every_build_runs_from_the_same_path() {
        let p = paths(&tmp("one-path"));
        for b in ["b0", "b1", "b2"] {
            fs::create_dir_all(runtime_root(&p).join(b)).unwrap();
            fs::write(runtime_root(&p).join(b).join("build"), b).unwrap();
        }
        if cfg!(windows) {
            // As an app up to 0.6.0 left it: the build runs from its own folder until the next one takes over.
            fs::write(current_file(&p), "b0\n").unwrap();
            assert_eq!(runtime_dir(&p), runtime_root(&p).join("b0"));
        }
        // Two updates, then the way back after one that didn't start.
        for b in ["b1", "b2", "b1"] {
            point_current(&p, b).unwrap();
            assert_eq!(runtime_dir(&p), p.runtime, "{b} has a path of its own");
            assert_eq!(fs::read_to_string(p.runtime.join("build")).unwrap(), b);
            assert_eq!(current_build(&p).as_deref(), Some(b));
        }
        assert!(runtime_root(&p).join("b2/build").is_file(), "the other build is kept under its own name");
    }

    #[cfg(target_os = "macos")]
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

    /// Only a password sign-in opens an encrypted history, so on the server's own computer it is still the one in use
    /// after the app is closed and opened. The env file's token takes over again once that session is signed out.
    #[test]
    fn a_password_sign_in_on_the_servers_computer_outlives_the_app() {
        /// Stands in for the Keychain store: it outlives the app, as a file does.
        #[derive(Clone, Default)]
        struct Saved(std::sync::Arc<std::sync::Mutex<Option<Session>>>);
        impl SessionStore for Saved {
            fn load(&self) -> Option<Session> {
                self.0.lock().unwrap().clone()
            }
            fn save(&self, s: &Session) {
                *self.0.lock().unwrap() = Some(s.clone());
            }
            fn clear(&self) {
                *self.0.lock().unwrap() = None;
            }
        }
        let p = paths(&tmp("own-session"));
        write_mode(&p, Mode::Local).unwrap();
        fs::create_dir_all(p.env.parent().unwrap()).unwrap();
        fs::write(&p.env, "TAPEDECK_OWNER_TOKEN=owner-token-abcdefgh\n").unwrap();
        let saved = Saved::default();
        let launch =
            || DesktopStore { inner: Box::new(saved.clone()), paths: p.clone(), signed_out: AtomicBool::new(false), owner_ok: |_| true };
        let token = |s: &DesktopStore| s.load().map(|s| s.token);
        let session = |base: &str, token: &str| Session { base: base.into(), token: token.into() };
        let app = launch();
        assert_eq!(token(&app).as_deref(), Some("owner-token-abcdefgh"), "nobody signed in yet");
        app.save(&app.load().unwrap());
        assert_eq!(saved.load(), None, "the env file's token stays in the env file");
        app.clear();
        app.save(&session(&local_base(DEFAULT_PORT), "maya-session"));
        assert_eq!(token(&launch()).as_deref(), Some("maya-session"));
        let app = launch();
        app.clear();
        assert_eq!(token(&app), None);
        assert_eq!(token(&launch()).as_deref(), Some("owner-token-abcdefgh"));
        // Another server's session is not sent to this one.
        saved.save(&session("http://nas.example:4540", "nas-session"));
        assert_eq!(token(&launch()).as_deref(), Some("owner-token-abcdefgh"));
    }

    /// The volume and the picked speaker belong to this Mac: the store in front of the Keychain must pass
    /// them through, or the app forgets both on every launch.
    #[test]
    fn desktop_store_remembers_volume_and_speaker() {
        use std::sync::Mutex;
        #[derive(Default)]
        struct Mem(Mutex<(Option<f32>, Option<String>)>);
        impl SessionStore for Mem {
            fn load(&self) -> Option<Session> {
                None
            }
            fn save(&self, _: &Session) {}
            fn clear(&self) {}
            fn volume(&self) -> Option<f32> {
                self.0.lock().unwrap().0
            }
            fn save_volume(&self, v: f32) {
                self.0.lock().unwrap().0 = Some(v);
            }
            fn output_device(&self) -> Option<String> {
                self.0.lock().unwrap().1.clone()
            }
            fn save_output_device(&self, name: Option<&str>) {
                self.0.lock().unwrap().1 = name.map(str::to_owned);
            }
        }
        let s = DesktopStore {
            inner: Box::new(Mem::default()),
            paths: paths(&tmp("store-dev")),
            signed_out: AtomicBool::new(false),
            owner_ok: |_| true,
        };
        s.save_volume(0.3);
        s.save_output_device(Some("AirPods"));
        assert_eq!(s.volume(), Some(0.3));
        assert_eq!(s.output_device().as_deref(), Some("AirPods"));
        s.save_output_device(None);
        assert_eq!(s.output_device(), None);
    }

    #[test]
    fn desktop_store_keeps_volume_and_the_shortcuts_tip_in_both_modes() {
        use std::sync::Mutex;
        #[derive(Default)]
        struct Kept {
            volume: Mutex<Option<f32>>,
            tip: AtomicBool,
            autoplay_off: AtomicBool,
        }
        /// Stands in for the Keychain store (which writes under the real home): it keeps what it is given.
        struct Shared(std::sync::Arc<Kept>);
        impl SessionStore for Shared {
            fn load(&self) -> Option<Session> {
                None
            }
            fn save(&self, _: &Session) {}
            fn clear(&self) {}
            fn volume(&self) -> Option<f32> {
                *self.0.volume.lock().unwrap()
            }
            fn save_volume(&self, v: f32) {
                *self.0.volume.lock().unwrap() = Some(v);
            }
            fn shortcuts_shown(&self) -> bool {
                self.0.tip.load(Ordering::Relaxed)
            }
            fn save_shortcuts_shown(&self) {
                self.0.tip.store(true, Ordering::Relaxed);
            }
            fn autoplay(&self) -> bool {
                !self.0.autoplay_off.load(Ordering::Relaxed)
            }
            fn save_autoplay(&self, on: bool) {
                self.0.autoplay_off.store(!on, Ordering::Relaxed);
            }
        }
        let p = paths(&tmp("kept"));
        for local in [false, true] {
            if local {
                write_mode(&p, Mode::Local).unwrap();
            }
            let kept = std::sync::Arc::new(Kept::default());
            let s = DesktopStore {
                inner: Box::new(Shared(kept.clone())),
                paths: p.clone(),
                signed_out: AtomicBool::new(false),
                owner_ok: |_| true,
            };
            assert!(!s.shortcuts_shown() && s.volume().is_none());
            s.save_volume(0.3);
            s.save_shortcuts_shown();
            s.save_autoplay(false);
            assert!(!s.autoplay(), "local mode {local}: Autoplay stays off");
            assert_eq!(s.volume(), Some(0.3), "local mode {local}: the volume is kept");
            assert!(s.shortcuts_shown(), "local mode {local}: the tip is said once, not on every launch");
        }
    }

    #[test]
    fn listener_must_be_this_user_and_our_job() {
        let mine = |pid| Listener { pid, mine: true };
        assert!(listener_is_ours(&[mine(40)], None));
        assert!(listener_is_ours(&[mine(40)], Some(40)));
        assert!(!listener_is_ours(&[Listener { pid: 40, mine: false }], None));
        assert!(!listener_is_ours(&[mine(40), Listener { pid: 41, mine: false }], None));
        assert!(!listener_is_ours(&[mine(40)], Some(39)));
        assert!(!listener_is_ours(&[], None));
    }

    #[test]
    fn only_the_named_job_is_the_own_server() {
        let mine = |pid| Listener { pid, mine: true };
        // No managed job (an ssh tunnel or a hand-started server of this user's): not the own server.
        assert!(!job_owns(&[mine(40)], None));
        assert!(job_owns(&[mine(40)], Some(40)));
        assert!(!job_owns(&[mine(40), mine(41)], Some(40)));
        assert!(!job_owns(&[], Some(40)));
    }

    #[test]
    fn lsof_and_launchctl_output_parse() {
        let out = "p575\nu501\nf15\nf16\np579\nu0\nf12\n";
        assert_eq!(parse_lsof(out, 501), vec![Listener { pid: 575, mine: true }, Listener { pid: 579, mine: false }]);
        assert_eq!(parse_lsof("", 501), vec![]);
        let print = "gui/501/com.tapedeck.app.server = {\n\tactive count = 1\n\tstate = running\n\tpid = 851\n}\n";
        assert_eq!(parse_job_pid(print), Some(851));
        assert_eq!(parse_job_pid("gui/501/x = {\n\tstate = not running\n}\n"), None);
    }

    #[test]
    fn token_is_not_sent_to_another_users_listener() {
        let (port, seen) = serve("{}");
        let other_user = |_: u16| listener_is_ours(&[Listener { pid: 77, mine: false }], None);
        assert!(!token_works_if(port, "owner-token-secret", other_user));
        assert!(seen.recv_timeout(Duration::from_millis(300)).is_err(), "a request reached the other user's listener");
        let same_user = |_: u16| listener_is_ours(&[Listener { pid: 77, mine: true }], None);
        assert!(token_works_if(port, "owner-token-secret", same_user));
        assert!(seen.recv_timeout(Duration::from_secs(2)).unwrap().contains("Authorization: Bearer owner-token-secret"));
    }

    #[test]
    fn device_count_is_not_asked_of_another_users_listener() {
        let (port, seen) = serve("{\"devices\": 3}");
        let other_user = |_: u16| listener_is_ours(&[Listener { pid: 77, mine: false }], None);
        assert_eq!(devices_if(port, "owner-token-secret", other_user), None);
        assert!(seen.recv_timeout(Duration::from_millis(300)).is_err(), "a request reached the other user's listener");
        let same_user = |_: u16| listener_is_ours(&[Listener { pid: 77, mine: true }], None);
        assert_eq!(devices_if(port, "owner-token-secret", same_user), Some(3));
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
        assert!(!runtime_root(&p).join("bad-test.staged").exists());
        let partials = fs::read_dir(runtime_root(&p)).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".partial")).count();
        assert_eq!(partials, 0, "the failed unpack's folder was removed");
    }

    /// Names in `dir`, sorted.
    #[cfg(unix)]
    fn entries(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    /// A `Resources` folder under a fresh temp folder holding a runtime for this CPU (stamp `t1-test`): `bin/python3`
    /// passes the import check when `with_python`, and `pad` bytes of noise make the unpack take a while. Unix only:
    /// the fake python is a shell script.
    #[cfg(unix)]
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
        let noise: Vec<u8> = (0..pad)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        fs::write(src.join("pad"), noise).unwrap();
        let json = r#"{"version":"0.1.0","build":"t1","arch":"test"}"#;
        fs::write(src.join("RUNTIME.json"), json).unwrap();
        let (archive, meta) = runtime_files(&res, std::env::consts::ARCH).unwrap();
        let flags = if Os::CURRENT == Os::Mac { "-cJf" } else { "-czf" };
        let ok = Command::new("tar").arg(flags).arg(&archive).arg("-C").arg(&src).arg(".").status();
        assert!(ok.unwrap().success());
        fs::write(meta, json).unwrap();
        (home, res)
    }

    #[cfg(unix)]
    fn stage(res: &Path, p: &Paths, cancel: bool) -> Result<Staged, LocalError> {
        stage_runtime(res, p, std::env::consts::ARCH, &AtomicU32::new(0), &AtomicBool::new(cancel))
    }

    /// Runs `f` on a thread and fails the test if it has not returned within `secs` (a hang, not a slow run).
    #[cfg(target_os = "macos")]
    fn within_secs<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(Duration::from_secs(secs)).expect("still running: it hung")
    }

    #[cfg(target_os = "macos")]
    fn sh(script: &str) -> Command {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", script]);
        c
    }

    /// Review finding 1: a tar that writes a lot to stderr before reading its input used to deadlock the feed.
    #[cfg(target_os = "macos")]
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
    #[cfg(target_os = "macos")]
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
    #[cfg(target_os = "macos")]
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
    #[cfg(unix)]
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
    #[cfg(unix)]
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
    #[cfg(unix)]
    #[test]
    fn a_cancelled_stage_leaves_no_partial() {
        let (home, res) = bundle("stage-cancel", true, 0);
        let p = paths(&home);
        assert_eq!(stage(&res, &p, true), Err(LocalError::Cancelled));
        assert_eq!(entries(&runtime_root(&p)), Vec::<String>::new());
    }

    /// Review finding 3: leftovers of ended runs and other builds go; `current`, installed builds and a partial
    /// folder another running unpack writes stay.
    #[cfg(unix)]
    #[test]
    fn stage_sweeps_stale_partials_and_other_builds() {
        let (home, res) = bundle("stage-sweep", true, 0);
        let p = paths(&home);
        let root = runtime_root(&p);
        let live = format!("t1-test.partial-{}-999999", std::process::id());
        let dead = format!("t1-test.partial-{}-0", i32::MAX);
        for d in ["b0-test", "t1-test.partial", "old-test.staged", "new-test.staged", "raw-test.staged", &live, &dead] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        // Another build's checked runtime: kept while fresh (a second copy of the app may install it), swept once old.
        fs::write(root.join("new-test.staged").join(CHECKED), "").unwrap();
        let old = fs::File::create(root.join("old-test.staged").join(CHECKED)).unwrap();
        old.set_modified(std::time::SystemTime::now() - OTHER_STAGED_KEEP - Duration::from_secs(60)).unwrap();
        std::os::unix::fs::symlink("b0-test", root.join("current")).unwrap();
        stage(&res, &p, false).unwrap();
        assert_eq!(
            entries(&root),
            vec!["b0-test".to_owned(), "current".into(), "new-test.staged".into(), live, "t1-test.staged".into()]
        );
    }

    /// Review finding 5: a runtime whose Python can't start fails its check (so F8 can keep the old one), and its
    /// partial folder is removed.
    #[cfg(unix)]
    #[test]
    fn a_missing_python_is_a_runtime_error_and_leaves_no_partial() {
        let (home, res) = bundle("stage-no-python", false, 0);
        let p = paths(&home);
        let err = stage(&res, &p, false).unwrap_err();
        assert!(matches!(&err, LocalError::Runtime(m) if m.contains("could not start")), "{err:?}");
        assert_eq!(entries(&runtime_root(&p)), Vec::<String>::new());
    }

    /// "Connect to a server" and a reused command-line server discard the unpack: a running one stops, a finished one's
    /// staged folder is deleted.
    #[cfg(unix)]
    #[test]
    fn discard_cancels_a_running_unpack_and_deletes_a_finished_one() {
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

    /// An app that quits while it deletes an unused runtime leaves a part of it. That part no longer counts as checked:
    /// setup would install it with files missing. (Folders that can't be emptied stand in for the quit.)
    #[cfg(unix)]
    #[test]
    fn a_half_deleted_runtime_is_not_used() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp("half-deleted").join("t1-test.staged");
        let locked: Vec<PathBuf> = (0..30).map(|n| dir.join(format!("lib{n}"))).collect();
        for d in &locked {
            fs::create_dir_all(d).unwrap();
            fs::write(d.join("file"), "").unwrap();
            fs::set_permissions(d, fs::Permissions::from_mode(0o500)).unwrap();
        }
        fs::write(dir.join(CHECKED), "").unwrap();
        let _ = discard_staged(&Staged { dir: dir.clone(), build: "t1-test".into() });
        assert!(!checked(&dir));
        for d in &locked {
            let _ = fs::set_permissions(d, fs::Permissions::from_mode(0o700));
        }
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
    fn phone_address_skips_container_bridges_on_linux() {
        let ip = |a, b, c, d| Ipv4Addr::new(a, b, c, d);
        let ifs = vec![
            ("docker0".to_owned(), ip(172, 17, 0, 1)),
            ("virbr0".to_owned(), ip(192, 168, 122, 1)),
            ("wlp3s0".to_owned(), ip(192, 168, 1, 40)),
        ];
        assert_eq!(pick_lan(ifs.clone(), Os::Linux), Some(ip(192, 168, 1, 40)));
        assert_eq!(pick_lan(vec![("docker0".into(), ip(172, 17, 0, 1))], Os::Linux), None);
        let mac = vec![("bridge100".to_owned(), ip(192, 168, 2, 1)), ("en0".to_owned(), ip(10, 0, 0, 5))];
        assert_eq!(pick_lan(mac, Os::Mac), Some(ip(10, 0, 0, 5)), "macOS keeps en* first");
    }

    /// After a removal the runtime is gone: starting a service would only crash and restart forever.
    #[test]
    fn bootstrap_refuses_without_a_runtime() {
        let p = paths(&tmp("no-runtime"));
        let err = bootstrap(&p).unwrap_err();
        assert!(matches!(&err, LocalError::Runtime(m) if m.contains("isn't installed")), "{err:?}");
        assert!(!p.service.exists(), "no service definition was written");
    }

    /// Held by the tests that use this user's real "Tapedeck Server" task: there is only one.
    #[cfg(windows)]
    static THE_TASK: Mutex<()> = Mutex::new(());

    /// A server that ended with an error (its port was taken at sign-in, the memory ran out) runs again within about a
    /// minute without anybody touching the computer, as it does under launchd and systemd. Once the app has stopped it,
    /// to replace its files say, it stays off.
    #[cfg(windows)]
    #[test]
    fn a_server_that_died_starts_again_by_itself() {
        if std::env::var("CI").as_deref() != Ok("true") {
            return; // it registers the real task
        }
        let _task = THE_TASK.lock().unwrap_or_else(|e| e.into_inner());
        let p = paths(&tmp("died"));
        fs::create_dir_all(&p.runtime).unwrap();
        // This test program stands in for the server: it doesn't know the server's arguments, so it ends at once with
        // an error (101).
        fs::copy(std::env::current_exe().unwrap(), p.runtime.join("pythonw.exe")).unwrap();
        // The last exit code and when it started, asked until `ok` or for 90 s.
        let last_run = |ok: &dyn Fn(&str) -> bool| {
            let ask = format!("$i = Get-ScheduledTaskInfo -TaskName '{TASK}'; \"$($i.LastTaskResult) $($i.LastRunTime.Ticks)\"");
            let t0 = Instant::now();
            loop {
                let run = host::powershell(&ask).unwrap_or_default().trim().to_owned();
                if ok(&run) || t0.elapsed() > Duration::from_secs(90) {
                    return run;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        };
        host::install(&p).unwrap();
        let died = last_run(&|r| r.starts_with("101 "));
        let again = last_run(&|r| r.starts_with("101 ") && r != died);
        bootout_and_wait(&p).unwrap();
        let triggers = host::powershell(&format!("@((Get-ScheduledTask -TaskName '{TASK}').Triggers).Count"));
        host::unregister(&p).unwrap();
        assert!(died.starts_with("101 "), "the stand-in ended with an error: {died}");
        assert_ne!(again, died, "nobody started the server again");
        assert_eq!(triggers.as_deref().map(str::trim), Some("1"), "only the next sign-in starts a server the app stopped");
    }

    /// All accounts of a computer share one list of tasks, and a standard account can neither see nor replace a task another
    /// one made. The second person to set up Tapedeck gets a task with a name of their own. So does an administrator who
    /// could replace the first person's (UAC is off, as on the CI machine): that one stays.
    #[cfg(windows)]
    #[test]
    fn a_second_account_on_the_computer_gets_a_task_of_its_own() {
        const MARK: &str = "TAPEDECK_TEST_OWN_PROCESS";
        if std::env::var_os(MARK).is_some() {
            // One of the two accounts made below.
            let p = paths(&home());
            fs::create_dir_all(&p.support).unwrap();
            assert_eq!(host::register(&p, false), Ok(()));
            assert!(host::is_armed(), "the account finds its task");
            if host::user().ends_with("second") {
                assert_eq!(host::unregister(&p), Ok(()));
                assert!(!host::is_armed(), "its task is gone");
            }
            return;
        }
        if std::env::var("CI").as_deref() != Ok("true") {
            return; // it makes accounts and registers real tasks
        }
        let _task = THE_TASK.lock().unwrap_or_else(|e| e.into_inner());
        let ps = |script: &str| {
            let o = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script]).output().unwrap();
            format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
        };
        // Every account can read this folder and make files in it.
        let shared = PathBuf::from(std::env::var_os("PUBLIC").unwrap()).join("tapedeck-accounts");
        fs::create_dir_all(&shared).unwrap();
        let exe = shared.join("test.exe");
        fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        // Makes a standard account that runs this test in a process of its own, and returns what it said.
        let set_up = |name: &str| {
            let home = shared.join(name);
            fs::create_dir_all(&home).unwrap();
            let (h, exe) = (home.display(), exe.display());
            let run = format!(
                "/c \"set USERNAME={name}&&set USERPROFILE={h}&&set TMP={h}&&set {MARK}=1&&{exe} --exact \
                 local::tests::a_second_account_on_the_computer_gets_a_task_of_its_own --nocapture >{h}\\log.txt 2>&1\""
            );
            let said = ps(&format!(
                "$pass = ConvertTo-SecureString 'Td-4540-accounts' -AsPlainText -Force; \
                 New-LocalUser '{name}' -Password $pass | Out-Null; Add-LocalGroupMember -SID S-1-5-32-545 -Member '{name}'; \
                 $who = [PSCredential]::new('{name}', $pass); \
                 Start-Process cmd.exe '{run}' -Credential $who -LoadUserProfile -WorkingDirectory '{h}' -Wait"
            ));
            format!("{said}{}", fs::read_to_string(home.join("log.txt")).unwrap_or_default())
        };
        let (first, second) = (set_up("tapedeck-first"), set_up("tapedeck-second"));
        let p = paths(&tmp("accounts"));
        fs::create_dir_all(&p.support).unwrap();
        let third = host::register(&p, false).and_then(|()| host::unregister(&p));
        let left = ps("Get-ScheduledTask 'Tapedeck Server*' | ForEach-Object { $_.TaskName + '=' + $_.Principal.UserId }");
        ps("Unregister-ScheduledTask 'Tapedeck Server*' -Confirm:$false; Remove-LocalUser 'tapedeck-first'; Remove-LocalUser 'tapedeck-second'");
        assert!(first.contains("1 passed"), "the first account: {first}");
        assert!(second.contains("1 passed"), "the second account: {second}");
        assert_eq!(third, Ok(()));
        assert_eq!(left.trim(), "Tapedeck Server=tapedeck-first", "the first account's task stays as it was");
    }

    /// An antivirus scan that still reads one of the new files doesn't fail the update: by then the old server is
    /// already stopped.
    #[cfg(windows)]
    #[test]
    fn a_file_that_is_still_being_scanned_does_not_fail_the_switch() {
        use std::os::windows::fs::OpenOptionsExt;
        if std::env::var("CI").as_deref() != Ok("true") {
            return; // it would stop the real task
        }
        let _task = THE_TASK.lock().unwrap_or_else(|e| e.into_inner());
        let p = paths(&tmp("scanned"));
        let staged = Staged { dir: runtime_root(&p).join("b2-x86_64.staged"), build: "b2-x86_64".into() };
        fs::create_dir_all(&staged.dir).unwrap();
        fs::write(staged.dir.join("python.exe"), "").unwrap();
        // The switch asks PowerShell for the task's state before it renames; the first PowerShell takes the longest.
        let _ = is_loaded();
        let scan = fs::File::options().read(true).share_mode(1).open(staged.dir.join("python.exe")).unwrap();
        let scanner = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            drop(scan);
        });
        let switched = activate_runtime(&p, &staged);
        scanner.join().unwrap();
        assert_eq!(switched, Ok(()));
        assert_eq!(current_build(&p).as_deref(), Some("b2-x86_64"));
    }

    /// An update from 0.6.0, which ran each build from a folder of its own, while its server runs. The old server is gone
    /// before the new one starts: from its old folder it would pass for a server the person runs, and setup would then
    /// remove ours. The same on a computer where PowerShell is blocked, so nobody can tell what the task does.
    #[cfg(windows)]
    #[test]
    fn an_update_from_0_6_0_replaces_the_running_server() {
        const MARK: &str = "TAPEDECK_TEST_OWN_PROCESS";
        if let Ok(powershell) = std::env::var(MARK) {
            return update_from_0_6_0(powershell == "answers");
        }
        if std::env::var("CI").as_deref() != Ok("true") {
            return; // it registers the real task
        }
        let _task = THE_TASK.lock().unwrap_or_else(|e| e.into_inner());
        let python = Command::new("python").args(["-c", "import sys; print(sys.base_prefix)"]).output().unwrap();
        let python = String::from_utf8_lossy(&python.stdout).trim().to_owned();
        let mut failed = Vec::new();
        for (powershell, port) in [("answers", 4551), ("is blocked", 4552)] {
            // A home of its own, by its long name: Windows reports the server's program that way.
            let home = fs::canonicalize(tmp(&format!("from-0.6.0-{port}"))).unwrap();
            let home = PathBuf::from(home.to_string_lossy().trim_start_matches(r"\\?\"));
            let p = paths(&home);
            for build in ["b0", "b1.staged"] {
                stand_in_server(&python, &runtime_root(&p).join(build));
            }
            save_port(&p, port).unwrap();
            fs::create_dir_all(p.env.parent().unwrap()).unwrap();
            fs::write(&p.env, "TAPEDECK_OWNER_TOKEN=owner-token-0123456789\n").unwrap();
            let mut c = Command::new(std::env::current_exe().unwrap());
            c.args(["--exact", "local::tests::an_update_from_0_6_0_replaces_the_running_server", "--nocapture"]);
            c.env(MARK, powershell).env("USERPROFILE", &home);
            if powershell == "is blocked" {
                c.env("PATH", r"C:\Windows\System32"); // schtasks is there, PowerShell is in a folder below it
            }
            let out = c.output().unwrap();
            if !out.status.success() {
                failed.push(format!("PowerShell {powershell}: {}", String::from_utf8_lossy(&out.stderr)));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// `dir` gets this computer's Python with a `tapedeck` in it that answers every request like a healthy server.
    #[cfg(windows)]
    fn stand_in_server(python: &str, dir: &Path) {
        let copied = Command::new("robocopy")
            .args([python, dir.to_str().unwrap(), "/E", "/NFL", "/NDL", "/NJH", "/NJS", "/XD"])
            .args(["test", "__pycache__", "site-packages", "tcl", "Doc", "include", "libs"])
            .output()
            .unwrap();
        assert!(dir.join("pythonw.exe").is_file(), "robocopy: {}", String::from_utf8_lossy(&copied.stdout));
        let package = dir.join("Lib").join("site-packages").join("tapedeck");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("__init__.py"), "").unwrap();
        let cli = r#"
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
class Answer(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b'{"ok":true,"name":"tapedeck"}')
def main(args):
    ThreadingHTTPServer(('0.0.0.0', int(args[-1])), Answer).serve_forever()
"#;
        fs::write(package.join("cli.py"), cli).unwrap();
    }

    #[cfg(windows)]
    fn update_from_0_6_0(powershell: bool) {
        assert_eq!(host::powershell("'yes'").is_some(), powershell);
        let p = paths(&home());
        let port = port(&p);
        fs::create_dir_all(p.log.parent().unwrap()).unwrap();
        fs::write(current_file(&p), "b0\n").unwrap();
        bootstrap(&p).unwrap();
        let before = (wait_healthy(port, 60), managed_listener(port), runtime_dir(&p));
        let updated = activate_runtime(&p, &Staged { dir: runtime_root(&p).join("b1.staged"), build: "b1".into() });
        let still_there = healthy(port);
        let started = bootstrap(&p);
        let after = (wait_healthy(port, 60), managed_listener(port), runtime_dir(&p));
        host::stop(&p);
        host::unregister(&p).unwrap();
        assert_eq!(before, (Ok(()), true, runtime_root(&p).join("b0")));
        assert_eq!((updated, still_there, started), (Ok(()), false, Ok(())), "(updated, the old server still answers, started)");
        assert_eq!(after, (Ok(()), true, p.runtime.clone()));
    }

    #[test]
    fn lan_ip_is_not_loopback() {
        if let Some(ip) = lan_ip() {
            assert!(!ip.is_loopback() && !ip.is_unspecified());
        }
    }

    #[test]
    fn paths_follow_the_os() {
        let h = Path::new("/home/jane");
        let l = paths_for(Os::Linux, h);
        assert_eq!(l.support, h.join(".local/share/tapedeck-app"));
        assert_eq!(l.runtime, h.join(".local/share/tapedeck-app/runtime/current"));
        assert_eq!(l.service, h.join(".config/systemd/user/tapedeck-server.service"));
        assert_eq!(l.log, h.join(".local/state/tapedeck-app/server.log"));
        let w = paths_for(Os::Windows, Path::new("/Users/jane"));
        let local = Path::new("/Users/jane/AppData/Local/Tapedeck");
        assert_eq!((w.support.as_path(), w.service.clone()), (local, local.join("server-task.xml")));
        assert_eq!(w.log, local.join("Logs").join("server.log"));
        let m = paths_for(Os::Mac, Path::new("/Users/jane"));
        assert_eq!(m.service, Path::new("/Users/jane/Library/LaunchAgents/com.tapedeck.app.server.plist"));
        assert_eq!(m.support, Path::new("/Users/jane/Library/Application Support/Tapedeck"));
        for p in [&l, &w, &m] {
            // The server's own defaults, so a CLI install shares the env file and data.
            assert!(p.env.ends_with(".config/tapedeck/env") && p.data.ends_with(".local/share/tapedeck"));
            assert!(!p.data.starts_with(&p.support) && !p.support.starts_with(&p.data), "data and support never nest");
        }
        assert_eq!(paths(h).support, paths_for(Os::CURRENT, h).support);
    }

    /// Unix only: on Windows `Path::join` writes `\`, so these unix path strings would not appear.
    #[cfg(unix)]
    #[test]
    fn unit_file_runs_the_runtime_on_all_interfaces() {
        let p = paths_for(Os::Linux, Path::new("/home/jane"));
        let u = unit_file(&p);
        assert!(u.contains("ExecStart=\"/home/jane/.local/share/tapedeck-app/runtime/current/bin/python3\" -I -c"));
        assert!(u.contains("'serve', '--host', '0.0.0.0', '--port', '4540'"));
        assert!(u.contains("SSL_CERT_FILE=/home/jane/.local/share/tapedeck-app/runtime/current/lib/python3.13/site-packages/certifi/cacert.pem"));
        assert!(u.contains("Restart=always") && u.contains("WantedBy=default.target"));
        assert!(u.contains("StandardOutput=append:/home/jane/.local/state/tapedeck-app/server.log"));
        assert!(u.contains("WorkingDirectory=/home/jane/.local/share/tapedeck-app\n"));
        save_port(&paths_for(Os::Linux, &tmp("unit-port")), DEFAULT_PORT + 2).unwrap();
        assert!(unit_file(&paths_for(Os::Linux, &tmp("unit-port"))).contains(&format!("'--port', '{}'", DEFAULT_PORT + 2)));
    }

    /// Unix only: on Windows `Path::join` writes `\`, so these unix path strings would not appear.
    #[cfg(unix)]
    #[test]
    fn unit_file_escapes_specifiers_quotes_and_dollars() {
        let u = unit_file(&paths_for(Os::Linux, Path::new("/home/a%b$c\"d")));
        assert!(u.contains("ExecStart=\"/home/a%%b$$c\\\"d/.local/share/tapedeck-app/runtime/current/bin/python3\""), "{u}");
        assert!(u.contains("WorkingDirectory=/home/a%%b$c\"d/.local/share/tapedeck-app\n"), "{u}");
        assert!(u.contains("Environment=\"PATH=/home/a%%b$c\\\"d/.local/share/tapedeck-app/runtime/current/bin:"), "$ stays single in Environment=: {u}");
        assert!(!u.contains("a%b"));
    }

    #[test]
    fn task_xml_runs_pythonw_at_this_users_logon_without_admin() {
        let p = paths_for(Os::Windows, Path::new("C:/Users/jane"));
        let rt = Path::new("C:/Users/jane/AppData/Local/Tapedeck/runtime/b1-x86_64");
        let x = task_xml(&p, rt, "PC\\jane", true);
        assert!(x.starts_with("<?xml version=\"1.0\" encoding=\"UTF-16\"?>"));
        assert!(x.contains("<LogonTrigger><Enabled>true</Enabled><UserId>PC\\jane</UserId></LogonTrigger>"));
        assert!(x.contains("<LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel>"));
        assert!(x.contains(&format!("<Command>{}</Command>", rt.join("pythonw.exe").display())));
        assert!(x.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>") && x.contains("<RestartOnFailure>"));
        assert!(x.contains("server.log&quot; 4540</Arguments>"), "{x}");
        assert!(x.contains("<Arguments>-I -X utf8 -c "), "the server reads and writes text as UTF-8: {x}");
        assert!(x.contains("main(['serve', '--host', '0.0.0.0', '--port', sys.argv[2]])"));
        assert!(!TASK_CODE.contains('"'), "the code sits inside one double-quoted Windows argument");
        let odd = task_xml(&paths_for(Os::Windows, Path::new("C:/Users/a&b")), rt, "PC\\a&b", true);
        assert!(odd.contains("<UserId>PC\\a&amp;b</UserId>") && !odd.contains("a&b"));
        let bytes = utf16_with_bom("<a/>");
        assert_eq!(bytes, vec![0xFF, 0xFE, b'<', 0, b'a', 0, b'/', 0, b'>', 0]);
    }

    #[test]
    fn service_manager_output_parses() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 00000000:11BC 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 52311 1 0000000000000000 100 0 0 10 0\n   1: 0100007F:11BC 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 52399 1\n   2: 00000000:11BD 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1001        0 52400 1\n";
        assert_eq!(parse_proc_net_tcp(tcp, 4540), vec![(1000, 52311)], "only LISTEN (0A) on 4540 (0x11BC)");
        assert_eq!(parse_proc_net_tcp(tcp, 4541), vec![(1001, 52400)]);
        assert_eq!(parse_proc_net_tcp("header only\n", 4540), vec![]);
        let ours = Path::new("C:/Users/jane/AppData/Local/Tapedeck/runtime/b1-x86_64/pythonw.exe");
        let server = Path::new(r"C:\USERS\Jane\AppData\Local\Tapedeck\runtime\b1-x86_64\pythonw.exe");
        let other = Path::new(r"C:\Python313\python.exe");
        let never = || -> bool { panic!("the task's state is not needed for our own server") };
        assert!(listener_mine(true, server, ours, never), "this user's process running our pythonw is ours");
        assert!(!listener_mine(false, server, ours, || true), "another user's process is never ours");
        assert!(!listener_mine(true, other, ours, || true), "while our task runs, only its pythonw counts");
        assert!(listener_mine(true, other, ours, || false), "no task: this user's own server counts (F4)");
        assert!(!listener_mine(false, other, ours, || false));
        // Task Scheduler unreachable (PowerShell blocked, failed or timed out): another program of this user's on the
        // port is not trusted, as if our task ran. A list without our task, or a stopped task, trusts it (F4).
        let no_answer = parse_task_state("");
        assert_eq!(no_answer, None);
        assert!(!listener_mine(true, other, ours, || running_or_unknown(no_answer.clone())), "no answer fails closed");
        assert!(!listener_mine(true, other, ours, || running_or_unknown(parse_task_state("garbage\r\n"))));
        assert_eq!(parse_task_state("task\t\r\n"), Some(TaskState::Missing));
        assert!(listener_mine(true, other, ours, || running_or_unknown(parse_task_state("task\t\r\n"))));
        assert_eq!(parse_task_state("task\tRunning\r\n"), Some(TaskState::Is("Running".into())));
        assert!(!listener_mine(true, other, ours, || running_or_unknown(parse_task_state("task\tRunning"))));
        assert!(listener_mine(true, other, ours, || running_or_unknown(parse_task_state("task\tReady"))));
        // An update stops the server unless its task surely won't run: a crashed one starts again within a minute.
        assert!(armed_or_unknown(None) && armed_or_unknown(parse_task_state("task\tReady")));
        assert!(!armed_or_unknown(parse_task_state("task\t")) && !armed_or_unknown(parse_task_state("task\tDisabled")));
        // The IPv4 table could not be read: no listener is reported, so nothing gets the token, even when the IPv6
        // table shows a process on the port.
        assert_eq!(pids_on(4540, None, Some(vec![(4540, 812)])), Vec::<u32>::new());
        assert_eq!(pids_on(4540, Some(vec![(4540, 812), (4541, 9)]), Some(vec![(4540, 812), (4540, 77)])), vec![77, 812]);
        // 4540 is 0x11BC; Windows keeps it in network byte order in the low 16 bits: bytes 11 BC 00 00.
        assert_eq!(table_port(u32::from_le_bytes([0x11, 0xBC, 0, 0])), 4540);
        assert!(unit_running("activating\n") && unit_running("active") && !unit_running("inactive") && !unit_running("failed"));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_gzip_runtime_unpacks_in_process_with_progress() {
        let d = fs::canonicalize(tmp("untar-gz")).unwrap();
        let archive = d.join("rt.tar.gz");
        {
            let gz = flate2::write::GzEncoder::new(fs::File::create(&archive).unwrap(), flate2::Compression::fast());
            let mut b = tar::Builder::new(gz);
            let body = vec![b'x'; 200_000];
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, "bin/python3", body.as_slice()).unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        let into = d.join("out");
        fs::create_dir_all(&into).unwrap();
        let progress = AtomicU32::new(0);
        untar_gz(&archive, &into, &progress, &AtomicBool::new(false)).unwrap();
        assert_eq!(fs::read(into.join("bin/python3")).unwrap().len(), 200_000);
        assert_eq!(progress.load(Ordering::Relaxed), 1000, "every compressed byte was counted");
        fs::write(d.join("bad.tar.gz"), vec![7u8; 1000]).unwrap();
        let err = untar_gz(&d.join("bad.tar.gz"), &into, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap_err();
        assert!(matches!(&err, LocalError::Io(m) if m.starts_with("tar:")), "{err:?}");
    }

    /// Small HTTP/1.0 JSON request over loopback for the CI service smoke check.
    fn http_json(addr: SocketAddr, method: &str, path: &str, token: &str, body: Option<&str>) -> Option<(u16, String)> {
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        s.set_write_timeout(Some(Duration::from_secs(5))).ok()?;
        let payload = body.unwrap_or("");
        let extra = if body.is_some() {
            format!("Content-Type: application/json\r\nContent-Length: {}\r\n", payload.len())
        } else {
            String::new()
        };
        let req = format!(
            "{method} {path} HTTP/1.0\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n{extra}Connection: close\r\n\r\n{payload}"
        );
        s.write_all(req.as_bytes()).ok()?;
        let mut buf = Vec::new();
        s.take(1 << 20).read_to_end(&mut buf).ok()?;
        let text = String::from_utf8_lossy(&buf);
        let (head, resp_body) = text.split_once("\r\n\r\n")?;
        let code = head.split_whitespace().nth(1)?.parse().ok()?;
        Some((code, resp_body.to_owned()))
    }

    /// CI only, on a throwaway machine: installs the real runtime from `TAPEDECK_SERVICE_TEST_RES` (build-runtime.sh's
    /// resources folder) as this user's service under the real home, the way setup does, then checks it answers,
    /// that the owner token may go to it, that current playlist/import/profile routes work, that it restarts, that it
    /// answers again after an update, and that it stops and unregisters.
    /// `cargo test -p tapedeck-desktop real_service_round_trip -- --ignored --nocapture` with `CI=true`.
    /// Runs `f`, printing how long it took as a `startup:` line (the workflow prints these as self-measured timings).
    fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
        let t0 = Instant::now();
        let r = f();
        eprintln!("startup: {what}: {:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
        r
    }

    /// The first-run install the way setup does it, timed step by step: unpack and check, switch, tokens, service,
    /// health. Returns the port.
    fn install_service_for_real(res: &Path, p: &Paths) -> u16 {
        assert_eq!(std::env::var("CI").as_deref(), Ok("true"), "this installs a service for the real user: CI only");
        assert!(read_mode(p).is_none() && !p.service.exists(), "the CI machine already has a Tapedeck server");
        let port = DEFAULT_PORT + 7;
        save_port(p, port).unwrap();
        // As setup's `prepare` does: the music folder, then the env file naming it.
        fs::create_dir_all(home().join("Music/Tapedeck")).unwrap();
        write_env(p, &home().join("Music/Tapedeck")).unwrap();
        let staged = timed("first run: unpack and check the runtime", || {
            stage_runtime(res, p, std::env::consts::ARCH, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap()
        });
        timed("first run: switch to the new runtime", || activate_runtime(p, &staged).unwrap());
        assert!(runtime_dir(p).join("RUNTIME.json").is_file(), "current points at the new build");
        let files: Vec<PathBuf> = walk(&runtime_dir(p));
        let ext = |e: &str| files.iter().filter(|f| f.extension().is_some_and(|x| x == e)).count();
        eprintln!("startup: runtime has {} files ({} .py, {} .pyc)", files.len(), ext("py"), ext("pyc"));
        let root_len = runtime_dir(p).to_string_lossy().chars().count();
        let deepest = files.iter().map(|f| f.to_string_lossy().chars().count() - root_len).max().unwrap_or(0);
        eprintln!("startup: deepest runtime file is {deepest} characters below {} ({root_len} characters)", runtime_dir(p).display());
        timed("first run: make tokens", || init_tokens(p).unwrap());
        let t0 = Instant::now();
        timed("service: register and start", || bootstrap(p).unwrap());
        wait_healthy(port, 120).unwrap_or_else(|e| panic!("{e}; log:\n{}", fs::read_to_string(&p.log).unwrap_or_default()));
        eprintln!("service answered {:.1} s after bootstrap", t0.elapsed().as_secs_f32());
        port
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) { out.extend(walk(&path)) } else { out.push(path) }
        }
        out
    }

    /// The checks every launch of the app runs against a running server, timed.
    fn time_launch_checks(p: &Paths, port: u16) {
        assert!(timed("launch: is the service running", is_loaded));
        assert!(!timed("launch: is the service switched off", is_disabled));
        assert!(timed("launch: is the listener ours (session check)", || token_target_ok(port)), "the listener is this user's service process");
        timed("launch: health", || assert!(healthy(port)));
        timed("launch: owner login (Python)", || owner_login(p).unwrap());
        let py = |what: &str| timed(what, || {
            let o = python(&runtime_dir(p)).args(["-I", "-c", "import tapedeck.server"]).output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        });
        py("python: import tapedeck.server");
        py("python: import tapedeck.server again");
    }

    #[test]
    #[ignore]
    fn real_service_round_trip() {
        let res = PathBuf::from(std::env::var("TAPEDECK_SERVICE_TEST_RES").expect("TAPEDECK_SERVICE_TEST_RES"));
        let p = paths(&home());
        let port = install_service_for_real(&res, &p);
        assert!(is_loaded() && !is_disabled());
        time_launch_checks(&p, port);
        let token = owner_token(&fs::read_to_string(&p.env).unwrap()).unwrap();
        assert!(token_target_ok(port), "the listener is this user's service process");
        assert!(token_works(port, &token));
        // Guard against bundling an outdated server (e.g. POST /api/my/playlists falling through to StaticFiles -> 405).
        let addr = loopback(port);
        assert_eq!(http_json(addr, "GET", "/api/my/playlists", &token, None).map(|(c, _)| c), Some(200));
        let (code, body) = http_json(addr, "POST", "/api/my/playlists", &token, Some(r#"{"name":"CI smoke"}"#))
            .expect("POST /api/my/playlists answered");
        assert_eq!(code, 201, "POST /api/my/playlists failed: {body}");
        let created: serde_json::Value = serde_json::from_str(&body).expect("playlist JSON");
        let pid = created["id"].as_str().expect("playlist id");
        let (imp_code, imp_body) = http_json(addr, "POST", "/api/my/playlists/import", &token, Some(r#"{"link":"not-a-link"}"#))
            .expect("POST /api/my/playlists/import answered");
        assert_eq!(imp_code, 400, "POST /api/my/playlists/import should reject invalid link with 400, not 405: {imp_body}");
        assert_eq!(http_json(addr, "DELETE", &format!("/api/my/playlists/{pid}"), &token, None).map(|(c, _)| c), Some(200));
        assert_eq!(http_json(addr, "GET", "/api/my/import", &token, None).map(|(c, _)| c), Some(200));
        assert_eq!(http_json(addr, "GET", "/api/profile", &token, None).map(|(c, _)| c), Some(200));
        restart().unwrap();
        wait_healthy(port, 120).unwrap();
        // An update: the running server stops and the next build takes its place, on Windows its very folder.
        let staged = stage_runtime(&res, &p, std::env::consts::ARCH, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        activate_runtime(&p, &Staged { build: format!("{}-next", staged.build), dir: staged.dir }).unwrap();
        bootstrap(&p).unwrap();
        wait_healthy(port, 120).unwrap();
        assert!(token_target_ok(port), "the updated server is this user's service process");
        // uninstall() without the Trash (tests never use the real Trash): stop and unregister the service.
        bootout_and_wait(&p).unwrap();
        host::unregister(&p).unwrap();
        assert!(!is_loaded());
        let gone = Instant::now();
        while healthy(port) && gone.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(250));
        }
        assert!(!healthy(port), "the server stopped with its service");
    }

    /// CI only: the install `real_service_round_trip` makes, left running as a finished setup leaves it (mode Local,
    /// the account marked set up), so the workflow can time a warm launch of the installed app; the uninstaller's
    /// `--remove-server` removes it. `TAPEDECK_SERVICE_TEST_RES` is the installed app's `resources` folder.
    #[test]
    #[ignore]
    fn real_service_left_running() {
        let res = PathBuf::from(std::env::var("TAPEDECK_SERVICE_TEST_RES").expect("TAPEDECK_SERVICE_TEST_RES"));
        let p = paths(&home());
        let port = install_service_for_real(&res, &p);
        write_mode(&p, Mode::Local).unwrap();
        fs::write(p.support.join(crate::setup::ACCOUNT_OK), "").unwrap();
        time_launch_checks(&p, port);
    }

    /// CI only, with the real runtime: a home folder with a space and an accent (`C:\Users\José Smith` on Windows,
    /// whose default code page is not UTF-8). The runtime unpacks and runs from it, and the library path the app
    /// writes to the env file (UTF-8) reaches the server's Python unchanged.
    #[test]
    #[ignore]
    fn real_runtime_under_a_unicode_home() {
        let res = PathBuf::from(std::env::var("TAPEDECK_SERVICE_TEST_RES").expect("TAPEDECK_SERVICE_TEST_RES"));
        let home = tmp("unicode-home").join("José Smith");
        let p = paths_for(Os::CURRENT, &home);
        let library = home.join("Music").join("Tapedeck");
        write_env(&p, &library).unwrap();
        let staged = stage_runtime(&res, &p, std::env::consts::ARCH, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        activate_runtime(&p, &staged).unwrap();
        let code = "import os, sys\nfrom pathlib import Path\nfrom tapedeck import config\nconfig.load_env_file(Path(sys.argv[1]))\nsys.stdout.buffer.write(os.environ['TAPEDECK_LIBRARY'].encode('utf-8'))";
        // What the server read before the app started Python in UTF-8 mode (`-X utf8=0` turns it off again).
        let mut old = Command::new(python_exe(Os::CURRENT, &runtime_dir(&p)));
        let old = old.env_remove("TAPEDECK_LIBRARY").args(["-X", "utf8=0", "-I", "-c", code]).arg(&p.env).output().unwrap();
        eprintln!(
            "unicode home: without UTF-8 mode the server's Python read {:?} (exit {:?}); the app wrote {:?}",
            String::from_utf8_lossy(&old.stdout),
            old.status.code(),
            library.to_string_lossy()
        );
        let out = python(&runtime_dir(&p)).env_remove("TAPEDECK_LIBRARY").args(["-I", "-c", code]).arg(&p.env).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), library.to_string_lossy(), "the server's Python read the library path");
        let _ = fs::remove_dir_all(home.parent().unwrap());
    }

    /// The Win32 lookup behind the session check: this test's own listener (IPv4 and IPv6) is found, runs as this
    /// user, and is this test's program.
    #[cfg(windows)]
    #[test]
    fn windows_finds_who_listens_on_a_port() {
        let me = std::process::id();
        let v4 = TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(win::listening_pids(v4.local_addr().unwrap().port()).contains(&me), "IPv4 listener found");
        if let Ok(v6) = TcpListener::bind("[::1]:0") {
            assert!(win::listening_pids(v6.local_addr().unwrap().port()).contains(&me), "IPv6 listener found");
        }
        let (mine, exe) = win::process(me).expect("this process opens");
        assert!(mine, "this process runs as this user");
        assert_eq!(fs::canonicalize(exe).unwrap(), fs::canonicalize(std::env::current_exe().unwrap()).unwrap());
        drop(v4);
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(!win::listening_pids(free).contains(&me), "a closed port has no listener of ours");
    }
}
