//! Self-update. The app reads `latest.json` from GitHub Releases, downloads the DMG it names, and proves the DMG
//! came from the owner before it changes anything: the size and SHA-256 must match, and a minisign (Ed25519)
//! signature must verify against the public key compiled into this app (`packaging/tapedeck-update.pub`). The
//! signature's trusted comment must name the same version and build, so an old signed DMG can't be passed off as new.
//!
//! Install: attach the DMG read-only, copy `Tapedeck.app` next to the running app as `Tapedeck.app.new`, check its
//! bundle id, version and code signature, then swap with two renames (the old app becomes `Tapedeck.app.previous`).
//! Any failure before or during the swap leaves the running app where it was. The relaunched app moves
//! `Tapedeck.app.previous` to the Trash once it has been up for a few seconds. Its first launch also picks up the
//! new server runtime: `setup::prepare` compares the bundle's runtime stamp with the installed one.
//!
//! Env (testing): `TAPEDECK_UPDATE_URL` replaces the manifest address (and allows http and checks on every launch),
//! `TAPEDECK_UPDATE_APP` names the bundle to replace instead of the running one (it is relaunched by running its
//! executable directly, so LaunchServices never registers it), `TAPEDECK_UPDATE_AUTO=1` presses Install as soon as
//! an update shows and quits after the outcome. Compile time only: `TAPEDECK_TEST_UPDATE_PUBKEY` (base64) replaces
//! the committed public key; build-dmg.sh refuses to build with it set.
use crate::{local, menu};
use iced::widget::{button, container, row, text};
use iced::{Background, Element, Length, Padding, Subscription, Task};
use minisign_verify::{PublicKey, Signature};
use sha2::{Digest, Sha256};
use std::cmp::Ordering as Cmp;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tapedeck_ui::theme::{self as th, Type};

pub const MANIFEST_URL: &str = "https://github.com/toolcallsdev/tapedeck/releases/latest/download/latest.json";
pub const RELEASES_PAGE: &str = "https://github.com/toolcallsdev/tapedeck/releases/latest";
/// The release public key (minisign, Ed25519). A placeholder until the owner runs the setup in RELEASING.md.
const PUBKEY_FILE: &str = include_str!("../../packaging/tapedeck-update.pub");
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_MANIFEST: u64 = 64 * 1024;
/// Far above a real DMG (about 160 MB); stops a bad manifest from filling the disk.
const MAX_DMG: u64 = 1 << 30;
const APP_NAME: &str = "Tapedeck.app";

const READY: &str = "is ready to install.";
const INSTALL: &str = "Install";
const LATER: &str = "Later";
const GET_IT: &str = "Open Release Page";
const UP_TO_DATE: &str = "Tapedeck is up to date.";
const NO_MANIFEST: &str = "no update information is published yet";

/// What `latest.json` says about the newest release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    pub build: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub notes_url: String,
    /// The whole `.minisig` file for the DMG.
    pub signature: String,
}

fn version_parts(v: &str) -> Option<Vec<u64>> {
    v.split('.').map(|p| p.parse().ok()).collect()
}

/// Dotted numeric version first, then the build (numbers by value when both are digits, otherwise as text).
pub fn compare(a: (&str, &str), b: (&str, &str)) -> Cmp {
    let (va, vb) = (version_parts(a.0).unwrap_or_default(), version_parts(b.0).unwrap_or_default());
    for i in 0..va.len().max(vb.len()) {
        match va.get(i).unwrap_or(&0).cmp(vb.get(i).unwrap_or(&0)) {
            Cmp::Equal => {}
            o => return o,
        }
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    if digits(a.1) && digits(b.1) {
        let (x, y) = (a.1.trim_start_matches('0'), b.1.trim_start_matches('0'));
        return x.len().cmp(&y.len()).then_with(|| x.cmp(y));
    }
    a.1.cmp(b.1)
}

pub fn is_newer(m: &Manifest, current: &Installed) -> bool {
    compare((&m.version, &m.build), (&current.version, &current.build)) == Cmp::Greater
}

pub fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("the update information is not valid JSON ({e})"))?;
    let s = |k: &str| {
        v[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| format!("the update information has no {k}"))
    };
    let m = Manifest {
        version: s("version")?,
        build: s("build")?,
        url: s("url")?,
        sha256: s("sha256")?.to_ascii_lowercase(),
        size: v["size"].as_u64().filter(|&n| n > 0).ok_or("the update information has no size")?,
        notes_url: s("notes_url")?,
        signature: s("signature")?,
    };
    if version_parts(&m.version).is_none() {
        return Err(format!("the update information has a bad version ({})", m.version));
    }
    // The build goes into a file name and the signature's trusted comment.
    if !m.build.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-') {
        return Err(format!("the update information has a bad build ({})", m.build));
    }
    if m.sha256.len() != 64 || !m.sha256.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("the update information has a bad checksum".into());
    }
    if m.size > MAX_DMG {
        return Err("the update is larger than Tapedeck accepts".into());
    }
    Ok(m)
}

/// The trusted comment release-manifest.sh signs: `tapedeck <version> <build>`.
pub fn trusted_comment(m: &Manifest) -> String {
    format!("tapedeck {} {}", m.version, m.build)
}

/// The compiled-in release key, or `None` while `tapedeck-update.pub` is the placeholder.
pub fn release_key() -> Option<PublicKey> {
    match option_env!("TAPEDECK_TEST_UPDATE_PUBKEY") {
        Some(b64) => PublicKey::from_base64(b64.trim()).ok(),
        None => PublicKey::decode(PUBKEY_FILE).ok(),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Size, SHA-256, then the minisign signature against `key`, reading the file once.
pub fn verify_file(path: &Path, m: &Manifest, key: &PublicKey) -> Result<(), String> {
    let sig = Signature::decode(&m.signature).map_err(|_| "the update's signature is unreadable".to_owned())?;
    if sig.trusted_comment() != trusted_comment(m) {
        return Err(format!("the signature is for \"{}\", not Tapedeck {} ({})", sig.trusted_comment(), m.version, m.build));
    }
    let mut verifier = key.verify_stream(&sig).map_err(|e| match e {
        minisign_verify::Error::UnexpectedKeyId => "the update is signed with a key Tapedeck doesn't trust".to_owned(),
        e => format!("the update's signature can't be checked ({e})"),
    })?;
    let mut f = fs::File::open(path).map_err(|e| format!("can't read the download: {e}"))?;
    let (mut sha, mut n, mut buf) = (Sha256::new(), 0u64, vec![0u8; 1 << 16]);
    loop {
        let k = f.read(&mut buf).map_err(|e| format!("can't read the download: {e}"))?;
        if k == 0 {
            break;
        }
        sha.update(&buf[..k]);
        verifier.update(&buf[..k]);
        n += k as u64;
    }
    if n != m.size {
        return Err(format!("the download is {n} bytes, not {}", m.size));
    }
    if hex(&sha.finalize()) != m.sha256 {
        return Err("the download's checksum doesn't match".into());
    }
    verifier.finalize().map_err(|_| "the update's signature doesn't match: it was not signed by Tapedeck's release key".to_owned())
}

/// The app being replaced: where it is and what it says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub path: PathBuf,
    pub version: String,
    pub build: String,
}

fn plist_value(info: &Path, key: &str) -> Option<String> {
    let out = Command::new("/usr/bin/plutil").args(["-extract", key, "raw", "-o", "-"]).arg(info).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned()).filter(|s| !s.is_empty())
}

/// Bundle id, version and build from `<app>/Contents/Info.plist`.
pub fn bundle_info(app: &Path) -> Option<(String, String, String)> {
    let info = app.join("Contents/Info.plist");
    Some((
        plist_value(&info, "CFBundleIdentifier")?,
        plist_value(&info, "CFBundleShortVersionString")?,
        plist_value(&info, "CFBundleVersion")?,
    ))
}

/// `TAPEDECK_UPDATE_APP`, or the bundle this binary runs from. Only a bundle with Tapedeck's id counts (not the
/// dev harness's quiet bundle, not `cargo run`).
fn installed(test_app: Option<PathBuf>) -> Option<Installed> {
    let path = match test_app {
        Some(p) => p,
        None => std::env::current_exe().ok()?.parent()?.parent()?.parent()?.to_path_buf(),
    };
    let (id, version, build) = bundle_info(&path)?;
    (id == local::BUNDLE_ID).then_some(Installed { path, version, build })
}

/// Can this app replace itself where it is? `Err` is a sentence for the banner.
pub fn writable(app: &Path) -> Result<(), String> {
    if app.to_string_lossy().contains("/AppTranslocation/") {
        return Err("macOS runs this copy from a temporary read-only place. Move Tapedeck to Applications to update it here.".into());
    }
    let parent = app.parent().ok_or("Tapedeck can't find its own folder")?;
    let ok = |p: &Path| {
        std::ffi::CString::new(p.as_os_str().as_encoded_bytes())
            // SAFETY: a valid NUL-terminated path; access() only reads it.
            .is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0)
    };
    if ok(parent) && ok(app) {
        Ok(())
    } else {
        Err(format!("Tapedeck can't replace itself in {}.", parent.display()))
    }
}

fn sibling(app: &Path, suffix: &str) -> PathBuf {
    let name = app.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| APP_NAME.into());
    app.with_file_name(format!("{name}{suffix}"))
}

pub fn cache_dir() -> PathBuf {
    local::home().join("Library/Caches/Tapedeck/updates")
}

fn http(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("Tapedeck/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .build()
        .map_err(|e| e.to_string())
}

pub fn fetch_manifest(url: &str) -> Result<Manifest, String> {
    let resp = http(Duration::from_secs(20))?.get(url).send().map_err(|e| format!("can't reach the update server ({e})"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(NO_MANIFEST.into());
    }
    if !resp.status().is_success() {
        return Err(format!("the update server answered {}", resp.status()));
    }
    let mut body = String::new();
    resp.take(MAX_MANIFEST).read_to_string(&mut body).map_err(|e| format!("can't read the update information ({e})"))?;
    parse_manifest(&body)
}

/// Phases of an install, for the banner.
const DOWNLOADING: u8 = 0;
const VERIFYING: u8 = 1;
const INSTALLING: u8 = 2;

#[derive(Debug, Default)]
pub struct Job {
    bytes: AtomicU64,
    phase: AtomicU8,
}

/// Streams the DMG to `<dir>/<name>.part`, then renames it. Never writes more than the manifest's size.
fn download(m: &Manifest, dir: &Path, job: &Job) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    let name = format!("Tapedeck-{}-{}.dmg", m.version, m.build);
    let (part, dest) = (dir.join(format!("{name}.part")), dir.join(&name));
    let mut resp = http(Duration::from_secs(60))?.get(&m.url).send().map_err(|e| format!("the download didn't start ({e})"))?;
    if !resp.status().is_success() {
        return Err(format!("the download server answered {}", resp.status()));
    }
    let mut f = fs::File::create(&part).map_err(|e| format!("can't save the download: {e}"))?;
    let (mut buf, mut n) = (vec![0u8; 1 << 16], 0u64);
    let r = loop {
        let k = match resp.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(k) => k,
            Err(e) => break Err(format!("the download stopped ({e})")),
        };
        n += k as u64;
        if n > m.size {
            break Err(format!("the download is larger than {} bytes", m.size));
        }
        if let Err(e) = f.write_all(&buf[..k]) {
            break Err(format!("can't save the download: {e}"));
        }
        job.bytes.store(n, Ordering::Relaxed);
    };
    drop(f);
    if let Err(e) = r.and_then(|()| fs::rename(&part, &dest).map_err(|e| format!("can't save the download: {e}"))) {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    Ok(dest)
}

fn run(cmd: &mut Command, what: &str) -> Result<(), String> {
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| format!("{what}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(format!("{what}: {}", err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim()))
}

/// The renames of the swap, so tests can make one fail.
pub trait Ops {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
}

pub struct RealOps;

impl Ops for RealOps {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }
}

/// `target` → `.previous`, then `new` → `target`. If the second rename fails, `.previous` goes back to `target`.
pub fn swap(target: &Path, new: &Path, ops: &dyn Ops) -> Result<(), String> {
    let prev = sibling(target, ".previous");
    local::to_trash(&prev).map_err(|e| format!("can't clear an old {}: {e}", prev.display()))?;
    ops.rename(target, &prev).map_err(|e| format!("can't move the current app aside ({e})"))?;
    if let Err(e) = ops.rename(new, target) {
        return Err(match ops.rename(&prev, target) {
            Ok(()) => format!("can't put the new app in place ({e})"),
            Err(e2) => format!("can't put the new app in place ({e}) or restore the current one ({e2}); it is at {}", prev.display()),
        });
    }
    Ok(())
}

/// The copied bundle must be Tapedeck, exactly the version the signed manifest names, with an intact signature.
fn check_new(new: &Path, m: &Manifest) -> Result<(), String> {
    let (id, version, build) = bundle_info(new).ok_or("the new app has no readable Info.plist")?;
    if id != local::BUNDLE_ID {
        return Err(format!("the new app is \"{id}\", not Tapedeck"));
    }
    if (version.as_str(), build.as_str()) != (m.version.as_str(), m.build.as_str()) {
        return Err(format!("the new app is version {version} ({build}), not {} ({})", m.version, m.build));
    }
    run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(new), "the new app's code signature")
}

/// Copy `<volume>/Tapedeck.app` next to `target` as `.new`, check it, and swap. On any error the `.new` copy goes
/// and `target` is as it was.
pub fn install_from_volume(volume: &Path, target: &Path, m: &Manifest, ops: &dyn Ops) -> Result<(), String> {
    let src = volume.join(APP_NAME);
    if !src.is_dir() {
        return Err("the disk image has no Tapedeck.app".into());
    }
    let new = sibling(target, ".new");
    local::to_trash(&new).map_err(|e| format!("can't clear an old {}: {e}", new.display()))?;
    let r = run(Command::new("/usr/bin/ditto").arg(&src).arg(&new), "copying the new app")
        .and_then(|()| {
            // Our signature already vouched for these files; quarantine would only bring Gatekeeper prompts.
            local::strip_quarantine(&new);
            check_new(&new, m)
        })
        .and_then(|()| swap(target, &new, ops));
    if r.is_err() {
        let _ = local::to_trash(&new);
    }
    r
}

fn attach(dmg: &Path, mount: &Path) -> Result<(), String> {
    fs::create_dir_all(mount).map_err(|e| format!("can't make {}: {e}", mount.display()))?;
    run(
        Command::new("/usr/bin/hdiutil").args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"]).arg(mount).arg(dmg),
        "opening the disk image",
    )
}

fn detach(mount: &Path) {
    let plain = run(Command::new("/usr/bin/hdiutil").arg("detach").arg(mount), "detach");
    if plain.is_err() {
        let _ = run(Command::new("/usr/bin/hdiutil").args(["detach", "-force"]).arg(mount), "detach");
    }
    let _ = fs::remove_dir(mount);
}

/// Download, verify, attach, install, detach. Runs on a worker thread.
pub fn install(m: &Manifest, target: &Path, cache: &Path, key: &PublicKey, allow_http: bool, job: &Job) -> Result<(), String> {
    if !allow_http && !m.url.starts_with("https://") {
        return Err("the update's address is not https".into());
    }
    let dmg = download(m, cache, job)?;
    job.phase.store(VERIFYING, Ordering::Relaxed);
    if let Err(e) = verify_file(&dmg, m, key) {
        let _ = fs::remove_file(&dmg);
        return Err(e);
    }
    job.phase.store(INSTALLING, Ordering::Relaxed);
    let mount = cache.join(format!("mount-{}", std::process::id()));
    attach(&dmg, &mount)?;
    let r = install_from_volume(&mount, target, m, &RealOps);
    detach(&mount);
    r
}

/// After this process exits, start `app`: with `open` normally, or its executable directly (test copies, so
/// LaunchServices never registers them).
pub fn relaunch_after_exit(app: &Path, direct: bool) -> io::Result<()> {
    let launch = if direct {
        let exe = plist_value(&app.join("Contents/Info.plist"), "CFBundleExecutable").unwrap_or_else(|| "tapedeck-player".into());
        format!("exec \"$2/Contents/MacOS/{}\"", exe.replace('"', ""))
    } else {
        "exec /usr/bin/open \"$2\"".to_owned()
    };
    Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("while /bin/kill -0 \"$1\" 2>/dev/null; do /bin/sleep 0.2; done; {launch}"))
        .arg("sh")
        .arg(std::process::id().to_string())
        .arg(app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

/// Run once the new app has been up a while: the kept old app goes to the Trash, and the downloads go.
pub fn cleanup_after_launch(app: &Path, cache: &Path) {
    for leftover in [sibling(app, ".previous"), sibling(app, ".new")] {
        if let Err(e) = local::to_trash(&leftover) {
            eprintln!("update: couldn't move {} to the Trash: {e}", leftover.display());
        }
    }
    for e in fs::read_dir(cache).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".dmg") || name.ends_with(".dmg.part") {
            let _ = fs::remove_file(e.path());
        }
    }
}

fn last_check(cache: &Path) -> Option<SystemTime> {
    let secs: u64 = fs::read_to_string(cache.join("last-check")).ok()?.trim().parse().ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(secs))
}

fn save_last_check(cache: &Path) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let _ = fs::create_dir_all(cache).and_then(|()| fs::write(cache.join("last-check"), format!("{now}\n")));
}

pub fn due(last: Option<SystemTime>, now: SystemTime) -> bool {
    last.is_none_or(|t| now.duration_since(t).map_or(true, |d| d >= CHECK_EVERY))
}

fn open_url(url: &str) {
    let _ = Command::new("/usr/bin/open").arg(url).spawn();
}

// ---------------------------------------------------------------- the banner

#[derive(Debug, Clone)]
pub enum Msg {
    /// Hourly: check if the last check is a day old.
    Tick,
    Check { manual: bool },
    Checked { manual: bool, result: Result<Manifest, String> },
    Install,
    Later,
    OpenPage,
    /// Repaint the download progress.
    Progress,
    Installed(Result<(), String>),
    Cleanup,
}

#[derive(Debug, Clone)]
enum Banner {
    None,
    /// Installable here.
    Ready(Manifest),
    /// Newer, but this copy can't replace itself: the reason, and the page to get it from.
    Elsewhere(Manifest, String),
    Working(Manifest),
    Failed(String),
}

pub struct Updater {
    url: String,
    allow_http: bool,
    test_app: bool,
    auto: bool,
    cache: PathBuf,
    current: Option<Installed>,
    checking: bool,
    banner: Banner,
    job: Arc<Job>,
}

impl Updater {
    /// `quiet`: the dev harness is driving this run; it never checks unless `TAPEDECK_UPDATE_URL` is set.
    pub fn boot(quiet: bool) -> (Self, Task<Msg>) {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let url_override = env("TAPEDECK_UPDATE_URL");
        let test_app = env("TAPEDECK_UPDATE_APP").map(PathBuf::from);
        let u = Updater {
            allow_http: url_override.is_some(),
            url: url_override.clone().unwrap_or_else(|| MANIFEST_URL.into()),
            test_app: test_app.is_some(),
            auto: env("TAPEDECK_UPDATE_AUTO").is_some_and(|v| v != "0"),
            cache: cache_dir(),
            current: installed(test_app),
            checking: false,
            banner: Banner::None,
            job: Arc::default(),
        };
        let mut tasks = vec![];
        if u.current.is_some() {
            tasks.push(delay(10.0, Msg::Cleanup));
        }
        // A bundled app checks once a day; a dev or harness run only when pointed at a test manifest.
        let launch_check = match (&url_override, quiet, &u.current) {
            (Some(_), _, _) => true,
            (None, false, Some(_)) => due(last_check(&u.cache), SystemTime::now()),
            _ => false,
        };
        if launch_check {
            tasks.push(Task::done(Msg::Check { manual: false }));
        }
        (u, Task::batch(tasks))
    }

    fn version_line(&self) -> String {
        match &self.current {
            Some(c) => format!("version {} ({})", c.version, c.build),
            None => format!("version {}", env!("CARGO_PKG_VERSION")),
        }
    }

    pub fn update(&mut self, m: Msg) -> Task<Msg> {
        match m {
            Msg::Tick => {
                if self.current.is_some() && due(last_check(&self.cache), SystemTime::now()) {
                    return self.update(Msg::Check { manual: false });
                }
                Task::none()
            }
            Msg::Check { manual } => {
                if self.checking || matches!(self.banner, Banner::Working(_)) {
                    return Task::none();
                }
                self.checking = true;
                let url = self.url.clone();
                crate::setup::blocking(move || fetch_manifest(&url)).map(move |r| Msg::Checked {
                    manual,
                    result: r.unwrap_or_else(|| Err("the check stopped unexpectedly".into())),
                })
            }
            Msg::Checked { manual, result } => {
                self.checking = false;
                save_last_check(&self.cache);
                let m = match result {
                    Ok(m) => m,
                    Err(e) => {
                        eprintln!("update: check failed: {e}");
                        if manual {
                            menu::info(&format!("Tapedeck couldn't check for updates: {e}."));
                        }
                        return self.auto_exit();
                    }
                };
                let newer = self.current.as_ref().map_or_else(
                    || compare((&m.version, &m.build), (env!("CARGO_PKG_VERSION"), "")) == Cmp::Greater,
                    |c| is_newer(&m, c),
                );
                if !newer {
                    eprintln!("update: {} is current (latest {} {})", self.version_line(), m.version, m.build);
                    if manual {
                        menu::info(&format!("{UP_TO_DATE} You have {}.", self.version_line()));
                    }
                    return self.auto_exit();
                }
                eprintln!("update: Tapedeck {} ({}) is available", m.version, m.build);
                self.banner = match self.installable() {
                    Ok(_) => Banner::Ready(m),
                    Err(why) => Banner::Elsewhere(m, why),
                };
                if self.auto {
                    return self.update(Msg::Install);
                }
                Task::none()
            }
            Msg::Install => {
                let Banner::Ready(m) = self.banner.clone() else { return self.auto_exit() };
                let (target, key) = match self.installable().and_then(|t| Ok((t, release_key().ok_or("This copy of Tapedeck has no update key.")?))) {
                    Ok(pair) => pair,
                    Err(why) => {
                        self.banner = Banner::Elsewhere(m, why);
                        return self.auto_exit();
                    }
                };
                self.job = Arc::default();
                self.banner = Banner::Working(m.clone());
                let (cache, job, http) = (self.cache.clone(), Arc::clone(&self.job), self.allow_http);
                crate::setup::blocking(move || install(&m, &target, &cache, &key, http, &job))
                    .map(|r| Msg::Installed(r.unwrap_or_else(|| Err("the install stopped unexpectedly".into()))))
            }
            Msg::Installed(Ok(())) => {
                let Some(target) = self.current.as_ref().map(|c| c.path.clone()) else { return Task::none() };
                eprintln!("update: installed; relaunching {}", target.display());
                if let Err(e) = relaunch_after_exit(&target, self.test_app) {
                    self.banner = Banner::Failed(format!("The update is installed, but Tapedeck couldn't reopen ({e}). Open it again yourself."));
                    return Task::none();
                }
                iced::exit()
            }
            Msg::Installed(Err(e)) => {
                eprintln!("update: install failed: {e}");
                self.banner = Banner::Failed(e);
                self.auto_exit()
            }
            Msg::Later => {
                self.banner = Banner::None;
                Task::none()
            }
            Msg::OpenPage => {
                let page = match &self.banner {
                    Banner::Elsewhere(m, _) | Banner::Ready(m) => m.notes_url.clone(),
                    _ => RELEASES_PAGE.to_owned(),
                };
                open_url(&page);
                self.banner = Banner::None;
                Task::none()
            }
            Msg::Progress => Task::none(),
            Msg::Cleanup => {
                if let Some(c) = &self.current
                    && !matches!(self.banner, Banner::Working(_))
                {
                    let (app, cache) = (c.path.clone(), self.cache.clone());
                    return crate::setup::blocking(move || cleanup_after_launch(&app, &cache)).map(|_| Msg::Progress);
                }
                Task::none()
            }
        }
    }

    /// The bundle to replace, if this copy can update itself.
    fn installable(&self) -> Result<PathBuf, String> {
        let c = self.current.as_ref().ok_or("This copy of Tapedeck isn't running from Tapedeck.app.")?;
        if release_key().is_none() {
            return Err("This copy of Tapedeck has no update key.".into());
        }
        writable(&c.path)?;
        Ok(c.path.clone())
    }

    /// `TAPEDECK_UPDATE_AUTO`: the e2e run ends once the outcome is known.
    fn auto_exit(&self) -> Task<Msg> {
        if self.auto {
            if let Banner::Elsewhere(_, why) = &self.banner {
                eprintln!("update: can't install here: {why}");
            }
            return iced::exit();
        }
        Task::none()
    }

    pub fn subscription(&self) -> Subscription<Msg> {
        let tick = iced::time::every(Duration::from_secs(60 * 60)).map(|_| Msg::Tick);
        if matches!(self.banner, Banner::Working(_)) {
            return Subscription::batch([tick, iced::time::every(Duration::from_millis(250)).map(|_| Msg::Progress)]);
        }
        tick
    }

    fn working_line(&self, m: &Manifest) -> String {
        match self.job.phase.load(Ordering::Relaxed) {
            DOWNLOADING => {
                let pct = self.job.bytes.load(Ordering::Relaxed).saturating_mul(100) / m.size.max(1);
                format!("Downloading Tapedeck {}… {}%", m.version, pct.min(100))
            }
            VERIFYING => format!("Checking Tapedeck {}…", m.version),
            _ => format!("Installing Tapedeck {}…", m.version),
        }
    }

    /// The banner over the player, or nothing.
    pub fn view(&self) -> Option<Element<'_, Msg>> {
        let (glyph, color, line, buttons): (char, _, String, Vec<Element<'_, Msg>>) = match &self.banner {
            Banner::None => return None,
            Banner::Ready(m) => (
                th::icon::DOWNLOAD,
                th::ACCENT,
                format!("Tapedeck {} {READY}", m.version),
                vec![pill(LATER, false, Msg::Later), pill(INSTALL, true, Msg::Install)],
            ),
            Banner::Elsewhere(m, why) => (
                th::icon::DOWNLOAD,
                th::ACCENT,
                format!("Tapedeck {} is out. {why}", m.version),
                vec![pill(LATER, false, Msg::Later), pill(GET_IT, true, Msg::OpenPage)],
            ),
            Banner::Working(m) => (th::icon::REFRESH, th::ACCENT, self.working_line(m), vec![]),
            Banner::Failed(e) => (
                th::icon::WARNING,
                th::WARN,
                format!("The update didn't install: {e}. Tapedeck is unchanged."),
                vec![pill(GET_IT, false, Msg::OpenPage), pill("OK", true, Msg::Later)],
            ),
        };
        let body = row![ico(glyph, 18.0, color), t(line, th::BODY_SM, th::TEXT).width(Length::Fill), row(buttons).spacing(th::S8)]
            .spacing(th::S12)
            .align_y(iced::Center);
        let card = container(body).padding(Padding { top: 10.0, bottom: 10.0, left: 16.0, right: 10.0 }).width(560).style(|_| {
            container::Style {
                background: Some(th::SOLID_2.into()),
                border: th::border(th::LINE_2, th::R_BOX),
                shadow: th::SHADOW_TOAST,
                ..Default::default()
            }
        });
        Some(container(card).center_x(Length::Fill).padding(Padding { top: th::TOP_BAR + th::S8, ..Padding::ZERO }).into())
    }
}

fn delay(secs: f64, m: Msg) -> Task<Msg> {
    crate::setup::blocking(move || std::thread::sleep(Duration::from_secs_f64(secs))).map(move |_| m.clone())
}

fn t<'a>(s: impl text::IntoFragment<'a>, ty: Type, color: iced::Color) -> text::Text<'a> {
    text(s).size(ty.size).line_height(text::LineHeight::Absolute(ty.line.into())).font(ty.font).color(color)
}

fn ico<'a>(cp: char, size: f32, color: iced::Color) -> text::Text<'a> {
    text(cp.to_string()).font(th::ICONS).size(size).color(color).center().width(size).height(size)
}

fn pill<'a>(label: &'a str, primary: bool, on: Msg) -> Element<'a, Msg> {
    let ink = if primary { th::INVERSE } else { th::TEXT };
    button(container(t(label, th::BUTTON_SM, ink)).center_y(th::BUTTON_SM_H))
        .padding([0.0, 14.0])
        .height(th::BUTTON_SM_H)
        .style(move |_, status| {
            let bg = match (primary, status) {
                (true, _) => th::TEXT,
                (false, button::Status::Hovered | button::Status::Pressed) => th::FILL_3,
                (false, _) => th::FILL_2,
            };
            button::Style { background: Some(Background::Color(bg)), text_color: ink, border: th::radius(th::R_PILL), ..Default::default() }
        })
        .on_press(on)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt;

    const PAYLOAD: &[u8] = include_bytes!("../fixtures/update/payload.bin");
    const SIG: &str = include_str!("../fixtures/update/payload.bin.minisig");
    const SIG_OTHER_KEY: &str = include_str!("../fixtures/update/payload.other-key.minisig");
    const TEST_PUB: &str = include_str!("../fixtures/update/test.pub");

    fn test_key() -> PublicKey {
        PublicKey::decode(TEST_PUB).unwrap()
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tapedeck-update-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn sha(bytes: &[u8]) -> String {
        hex(&Sha256::digest(bytes))
    }

    /// The manifest for the signed fixture (version 0.2.0, build 20261207000000).
    fn fixture_manifest() -> Manifest {
        Manifest {
            version: "0.2.0".into(),
            build: "20261207000000".into(),
            url: "https://example.invalid/Tapedeck-0.2.0-20261207000000.dmg".into(),
            sha256: sha(PAYLOAD),
            size: PAYLOAD.len() as u64,
            notes_url: "https://example.invalid/notes".into(),
            signature: SIG.into(),
        }
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn versions_compare_by_number_then_build() {
        use Cmp::*;
        assert_eq!(compare(("0.1.1", "1"), ("0.1.0", "20261205120000")), Greater);
        assert_eq!(compare(("0.1.0", "20261207000000"), ("0.1.0", "20261205120000")), Greater);
        assert_eq!(compare(("0.1.0", "20261205120000"), ("0.1.0", "20261205120000")), Equal);
        assert_eq!(compare(("0.10.0", "1"), ("0.9.9", "9")), Greater, "numbers, not text");
        assert_eq!(compare(("0.1", "10"), ("0.1.0", "9")), Greater, "missing parts are 0; builds by value");
        assert_eq!(compare(("0.1.0", "1"), ("0.1.0", "")), Greater, "a cargo-run build (no build id) is oldest");
        assert_eq!(compare(("0.0.9", "99999999999999"), ("0.1.0", "1")), Less);
        let cur = Installed { path: "/x".into(), version: "0.2.0".into(), build: "20261207000000".into() };
        assert!(!is_newer(&fixture_manifest(), &cur), "the same release is not an update");
        let older = Installed { build: "20261206000000".into(), ..cur };
        assert!(is_newer(&fixture_manifest(), &older));
    }

    #[test]
    fn manifest_parses_and_rejects_bad_fields() {
        let good = serde_json::json!({
            "version": "0.2.0", "build": "20261207000000", "url": "https://x/T.dmg",
            "sha256": sha(PAYLOAD).to_uppercase(), "size": 95, "notes_url": "https://x/n", "signature": SIG,
        });
        let m = parse_manifest(&good.to_string()).unwrap();
        assert_eq!((m.version.as_str(), m.size, m.sha256.as_str()), ("0.2.0", 95, sha(PAYLOAD).as_str()));
        assert_eq!(m.signature, SIG);
        let with = |k: &str, v: serde_json::Value| {
            let mut j = good.clone();
            j[k] = v;
            parse_manifest(&j.to_string())
        };
        assert!(with("sha256", "abc".into()).unwrap_err().contains("checksum"));
        assert!(with("version", "v0.2".into()).unwrap_err().contains("version"));
        assert!(with("build", "../../x".into()).unwrap_err().contains("build"));
        assert!(with("size", 0.into()).unwrap_err().contains("size"));
        assert!(with("size", (MAX_DMG + 1).into()).unwrap_err().contains("larger"));
        assert!(with("signature", serde_json::Value::Null).unwrap_err().contains("signature"));
        assert!(parse_manifest("<html>").is_err());
    }

    #[test]
    fn signature_from_the_minisign_cli_verifies() {
        let d = tmp("sig-ok");
        let f = write(&d, "u.dmg", PAYLOAD);
        verify_file(&f, &fixture_manifest(), &test_key()).unwrap();
    }

    /// The attacker controls latest.json too: a changed DMG with a matching size and checksum must still fail.
    #[test]
    fn a_tampered_file_is_refused_even_with_a_matching_checksum() {
        let d = tmp("sig-tampered");
        let mut bytes = PAYLOAD.to_vec();
        bytes[10] ^= 1;
        let f = write(&d, "u.dmg", &bytes);
        let m = Manifest { sha256: sha(&bytes), ..fixture_manifest() };
        let e = verify_file(&f, &m, &test_key()).unwrap_err();
        assert!(e.contains("signature doesn't match"), "{e}");
    }

    #[test]
    fn a_signature_from_another_key_is_refused() {
        let d = tmp("sig-other");
        let f = write(&d, "u.dmg", PAYLOAD);
        let m = Manifest { signature: SIG_OTHER_KEY.into(), ..fixture_manifest() };
        let e = verify_file(&f, &m, &test_key()).unwrap_err();
        assert!(e.contains("key Tapedeck doesn't trust"), "{e}");
        // The other key's own signature is good, so the refusal is about the key, not the file.
        let other = PublicKey::from_base64("RWT0Z8UrszPl98WEo/yP4ymkTg7XFB/5lXff5ea5y0ktcT+z9NKEBtwi").unwrap();
        verify_file(&f, &m, &other).unwrap();
    }

    /// A good signature for another release (an older DMG replayed under a newer version number) is refused.
    #[test]
    fn a_signature_for_another_version_is_refused() {
        let d = tmp("sig-version");
        let f = write(&d, "u.dmg", PAYLOAD);
        let m = Manifest { version: "9.0.0".into(), ..fixture_manifest() };
        let e = verify_file(&f, &m, &test_key()).unwrap_err();
        assert!(e.contains("signature is for"), "{e}");
    }

    #[test]
    fn size_and_checksum_must_match() {
        let d = tmp("sig-size");
        let f = write(&d, "u.dmg", PAYLOAD);
        let e = verify_file(&f, &Manifest { size: 5, ..fixture_manifest() }, &test_key()).unwrap_err();
        assert!(e.contains("bytes, not 5"), "{e}");
        let e = verify_file(&f, &Manifest { sha256: "0".repeat(64), ..fixture_manifest() }, &test_key()).unwrap_err();
        assert!(e.contains("checksum"), "{e}");
    }

    /// The committed key is either the placeholder (no self-install) or a real minisign Ed25519 key.
    #[test]
    fn the_committed_release_key_is_a_placeholder_or_valid() {
        let placeholder = PUBKEY_FILE.contains("PLACEHOLDER");
        assert_eq!(PublicKey::decode(PUBKEY_FILE).is_err(), placeholder);
    }

    /// A fake Tapedeck.app: Info.plist, a shell-script executable, ad-hoc signed like build-dmg.sh does.
    fn fake_app(dir: &Path, id: &str, version: &str, build: &str) -> PathBuf {
        let app = dir.join("Tapedeck.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleExecutable</key><string>tapedeck-player</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
<key>CFBundleVersion</key><string>{build}</string>
</dict></plist>
"#
        );
        fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        let exe = app.join("Contents/MacOS/tapedeck-player");
        fs::write(&exe, format!("#!/bin/sh\necho {version}\n")).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let ok = Command::new("/usr/bin/codesign").args(["--force", "--sign", "-", "--identifier", id]).arg(&app).output().unwrap();
        assert!(ok.status.success(), "codesign: {}", String::from_utf8_lossy(&ok.stderr));
        app
    }

    fn version_of(app: &Path) -> String {
        bundle_info(app).map(|(_, v, b)| format!("{v} {b}")).unwrap_or_default()
    }

    /// An "installed" app at version 0.1.0 and a volume holding `new` (id, version, build).
    fn installed_and_volume(name: &str, new: (&str, &str, &str)) -> (PathBuf, PathBuf) {
        let d = tmp(name);
        let (apps, vol) = (d.join("Applications"), d.join("volume"));
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&vol).unwrap();
        let target = fake_app(&apps, local::BUNDLE_ID, "0.1.0", "20261205120000");
        fake_app(&vol, new.0, new.1, new.2);
        (target, vol)
    }

    #[test]
    fn a_good_update_swaps_the_app_and_keeps_the_previous_one() {
        let (target, vol) = installed_and_volume("swap-ok", (local::BUNDLE_ID, "0.2.0", "20261207000000"));
        install_from_volume(&vol, &target, &fixture_manifest(), &RealOps).unwrap();
        assert_eq!(version_of(&target), "0.2.0 20261207000000");
        assert_eq!(version_of(&sibling(&target, ".previous")), "0.1.0 20261205120000");
        assert!(!sibling(&target, ".new").exists());
        cleanup_after_launch(&target, &target.with_file_name("no-cache"));
        assert!(!sibling(&target, ".previous").exists(), "the old app goes once the new one has launched");
        assert_eq!(version_of(&target), "0.2.0 20261207000000");
    }

    fn assert_untouched(target: &Path) {
        assert_eq!(version_of(target), "0.1.0 20261205120000", "the installed app is unchanged");
        assert!(!sibling(target, ".new").exists(), "the copy is gone");
        assert!(!sibling(target, ".previous").exists());
    }

    #[test]
    fn another_apps_bundle_is_refused() {
        let (target, vol) = installed_and_volume("swap-id", ("com.example.other", "0.2.0", "20261207000000"));
        let e = install_from_volume(&vol, &target, &fixture_manifest(), &RealOps).unwrap_err();
        assert!(e.contains("not Tapedeck"), "{e}");
        assert_untouched(&target);
    }

    #[test]
    fn a_bundle_of_another_version_is_refused() {
        let (target, vol) = installed_and_volume("swap-version", (local::BUNDLE_ID, "0.0.9", "20261207000000"));
        let e = install_from_volume(&vol, &target, &fixture_manifest(), &RealOps).unwrap_err();
        assert!(e.contains("not 0.2.0"), "{e}");
        assert_untouched(&target);
    }

    #[test]
    fn a_bundle_changed_after_signing_is_refused() {
        let (target, vol) = installed_and_volume("swap-codesign", (local::BUNDLE_ID, "0.2.0", "20261207000000"));
        fs::write(vol.join("Tapedeck.app/Contents/MacOS/tapedeck-player"), "#!/bin/sh\necho changed\n").unwrap();
        let e = install_from_volume(&vol, &target, &fixture_manifest(), &RealOps).unwrap_err();
        assert!(e.contains("code signature"), "{e}");
        assert_untouched(&target);
    }

    /// Fails the n-th rename (1-based) and counts calls.
    struct FailOn(usize, Cell<usize>);

    impl Ops for FailOn {
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.1.set(self.1.get() + 1);
            if self.1.get() == self.0 {
                return Err(io::Error::other("injected"));
            }
            fs::rename(from, to)
        }
    }

    #[test]
    fn a_failed_swap_puts_the_current_app_back() {
        let (target, vol) = installed_and_volume("swap-rollback", (local::BUNDLE_ID, "0.2.0", "20261207000000"));
        let ops = FailOn(2, Cell::new(0));
        let e = install_from_volume(&vol, &target, &fixture_manifest(), &ops).unwrap_err();
        assert!(e.contains("can't put the new app in place"), "{e}");
        assert_eq!(ops.1.get(), 3, "aside, (fail), back");
        assert_untouched(&target);
        // The first rename failing touches nothing either.
        let ops = FailOn(1, Cell::new(0));
        assert!(install_from_volume(&vol, &target, &fixture_manifest(), &ops).unwrap_err().contains("move the current app aside"));
        assert_untouched(&target);
    }

    #[test]
    fn an_app_in_a_read_only_place_says_so() {
        let d = tmp("writable");
        let target = fake_app(&d, local::BUNDLE_ID, "0.1.0", "1");
        writable(&target).unwrap();
        assert!(writable(Path::new("/private/var/folders/x/AppTranslocation/ABC/d/Tapedeck.app")).unwrap_err().contains("Applications"));
        fs::set_permissions(&d, fs::Permissions::from_mode(0o555)).unwrap();
        let r = writable(&target);
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(r.unwrap_err().contains("can't replace itself"));
    }

    #[test]
    fn checks_run_once_a_day() {
        let now = SystemTime::now();
        assert!(due(None, now));
        assert!(!due(Some(now - Duration::from_secs(3600)), now));
        assert!(due(Some(now - CHECK_EVERY), now));
        assert!(due(Some(now + Duration::from_secs(60)), now), "a clock that went back still checks");
    }
}
