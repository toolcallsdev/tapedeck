//! Self-update. The app reads `latest.json` from GitHub Releases, downloads the release package for this OS (DMG on
//! macOS, zip on Windows, tar.gz on Linux), and proves the download came from the owner before changing anything:
//! the size and SHA-256 must match, and a minisign (Ed25519) signature must verify against the public key compiled
//! into this app (`packaging/tapedeck-update.pub`). The signature's trusted comment must name the same version and
//! build (and platform target on Windows/Linux), so an old or cross-platform signed file can't be replayed.
//!
//! Install:
//! - macOS: attach the DMG read-only, copy `Tapedeck.app` next to the running app as `.new`, check its bundle id,
//!   version and code signature, then swap with `renamex_np(RENAME_SWAP)` (or two-rename fallback with rollback).
//! - Linux: unpack `Tapedeck/` from the `.tar.gz` next to the install folder as `.new`, check its executable and
//!   `resources/runtime-x86_64.json`, then swap with `renameat2(RENAME_EXCHANGE)` (or two-rename fallback).
//! - Windows: unpack `Tapedeck/` from the `.zip` next to the install folder as `.new`, check its executable and
//!   `resources/runtime-x86_64.json`, then swap `tapedeck-player.exe` and `resources/` in place (Windows allows
//!   renaming a running `.exe` on the same volume) with full rollback on any error.
//!
//! Any failure before or during the swap leaves the running app where it was. The relaunched app moves `.previous`
//! to the Trash once it has been up for a few seconds. Its first launch also picks up the new server runtime:
//! `setup::prepare` compares the package's `runtime-*.json` stamp with the installed one.
//!
//! Env (testing): `TAPEDECK_UPDATE_URL` replaces the manifest address (and allows http and checks on every launch),
//! `TAPEDECK_UPDATE_APP` names the app bundle/folder to replace instead of the running one (on macOS, relaunched by
//! running its executable directly so LaunchServices never registers it), `TAPEDECK_UPDATE_AUTO=1` presses Install
//! as soon as an update shows and quits after the outcome. Compile time only: `TAPEDECK_TEST_UPDATE_PUBKEY` (base64)
//! replaces the committed public key; build-dmg.sh refuses to build with it set.
use crate::{dialog, local, menu};
use iced::widget::{column, container, progress_bar, scrollable};
use iced::{Element, Length, Subscription, Task};
use minisign_verify::{PublicKey, Signature};
use sha2::{Digest, Sha256};
use std::cmp::Ordering as Cmp;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tapedeck_ui::theme as th;

pub const MANIFEST_URL: &str = "https://github.com/toolcallsdev/tapedeck/releases/latest/download/latest.json";
pub const RELEASES_PAGE: &str = "https://github.com/toolcallsdev/tapedeck/releases/latest";
/// The release public key (minisign, Ed25519). A placeholder until the owner runs the setup in RELEASING.md.
const PUBKEY_FILE: &str = include_str!("../../packaging/tapedeck-update.pub");
/// A launch checks when the last check is at least this old; an open app checks this often (hourly tick).
const LAUNCH_GAP: Duration = Duration::from_secs(60 * 60);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// "Remind Me Later" keeps the update window away this long (automatic checks only).
const REMIND_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// The launch check waits this long, so it never competes with the first frame or the server starting.
const LAUNCH_CHECK_DELAY: f64 = 5.0;
/// Release notes longer than this are cut (latest.json is unsigned; the notes are plain text, shown as is).
const MAX_NOTES: usize = 6000;
/// Height of the scrolling release-notes box.
const NOTES_H: f32 = 150.0;
const MAX_MANIFEST: u64 = 64 * 1024;
/// Far above a real DMG/zip/tar.gz (100–160 MB); stops a bad manifest or archive bomb from filling the disk.
const MAX_DMG: u64 = 1 << 30;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const APP_NAME: &str = "Tapedeck.app";
/// Platform key in `latest.json` (macOS reads top-level fields; Windows and Linux read `platforms.<key>`).
#[cfg(target_os = "macos")]
pub const CURRENT_PLATFORM: Option<&str> = Some("macos");
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub const CURRENT_PLATFORM: Option<&str> = Some("windows-x86_64");
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub const CURRENT_PLATFORM: Option<&str> = Some("linux-x86_64");
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "x86_64"),
)))]
pub const CURRENT_PLATFORM: Option<&str> = None;
/// latest.json itself is not signed (only the DMG is), so its addresses must stay inside the owner's GitHub
/// releases: the DMG under `…/releases/download/`, the page the banner opens under `…/releases/`.
const DMG_PATH: &str = "/toolcallsdev/tapedeck/releases/download/";
const NOTES_PATH: &str = "/toolcallsdev/tapedeck/releases/";
/// Hosts a release download may be redirected through (`curl -I` on a v0.1.0 asset, 2026-12-08: github.com sends
/// it to release-assets.githubusercontent.com; objects.githubusercontent.com is GitHub's older asset host).
const DOWNLOAD_HOSTS: [&str; 3] = ["github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com"];

const AVAILABLE: &str = "A new version of Tapedeck is available!";
const INSTALL: &str = "Install Update";
const LATER: &str = "Remind Me Later";
const SKIP: &str = "Skip This Version";
const GET_IT: &str = "Download Page";
const NOTES: &str = "Release Notes";
const VIEW_NOTES: &str = "View release notes";
const FAILED: &str = "Tapedeck couldn't update";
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
    /// Plain-text release notes (optional `notes` in latest.json; manifests before 0.5 have none).
    pub notes: Option<String>,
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

fn loopback(u: &url::Url) -> bool {
    matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

/// `s` as an https URL on github.com whose path starts with `path` (after the parser resolves `..` and percent
/// escapes), with no user, password or port. `test` (`TAPEDECK_UPDATE_URL` is set) also allows http(s) on loopback.
/// Anything else (`file:`, `javascript:`, another app's URL scheme, another host or repo) is `None`.
pub fn release_url(s: &str, path: &str, test: bool) -> Option<url::Url> {
    let u = url::Url::parse(s).ok()?;
    if !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    if test && matches!(u.scheme(), "http" | "https") && loopback(&u) {
        return Some(u);
    }
    (u.scheme() == "https" && u.host_str() == Some("github.com") && u.port().is_none() && u.path().starts_with(path)).then_some(u)
}

/// `test`: see `release_url`.
pub fn parse_manifest(text: &str, test: bool) -> Result<Manifest, String> {
    parse_manifest_for(text, CURRENT_PLATFORM, test)
}

/// Parses `latest.json` for `platform`: `"macos"` reads top-level fields (compatible with Mac 0.2.0/0.3.0);
/// `"windows-x86_64"` and `"linux-x86_64"` read `platforms.<platform>`, falling back to top-level `version` and
/// `notes_url` when omitted in the platform object.
pub fn parse_manifest_for(text: &str, platform: Option<&str>, test: bool) -> Result<Manifest, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("the update information is not valid JSON ({e})"))?;
    let Some(plat) = platform else {
        return Err(NO_MANIFEST.into());
    };
    let src = if plat == "macos" {
        &v
    } else {
        v.get("platforms").and_then(|p| p.get(plat)).filter(|x| x.is_object()).ok_or_else(|| NO_MANIFEST.to_owned())?
    };
    let s = |obj: &serde_json::Value, k: &str| {
        obj[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| format!("the update information has no {k}"))
    };
    let version = s(src, "version").or_else(|_| s(&v, "version"))?;
    let url = release_url(&s(src, "url")?, DMG_PATH, test).ok_or("the update's download address is not in Tapedeck's GitHub releases")?;
    // Only ever opened in the browser: a bad one falls back to the releases page instead of refusing the update.
    let notes = src["notes_url"].as_str().or_else(|| v["notes_url"].as_str()).and_then(|n| release_url(n, NOTES_PATH, test));
    let text = src["notes"].as_str().or_else(|| v["notes"].as_str()).and_then(clean_notes);
    let m = Manifest {
        version,
        build: s(src, "build")?,
        url: url.to_string(),
        sha256: s(src, "sha256")?.to_ascii_lowercase(),
        size: src["size"].as_u64().filter(|&n| n > 0).ok_or("the update information has no size")?,
        notes_url: notes.map_or_else(|| RELEASES_PAGE.to_owned(), |u| u.to_string()),
        signature: s(src, "signature")?,
        notes: text,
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

/// Release notes as shown: line breaks kept, tabs as spaces, other control characters dropped, at most `MAX_NOTES`
/// characters (cut at a character boundary, with "…"). Blank notes are none.
fn clean_notes(raw: &str) -> Option<String> {
    let mut out: String = raw
        .replace("\r\n", "\n")
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|&c| c == '\n' || !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned();
    if let Some((cut, _)) = out.char_indices().nth(MAX_NOTES) {
        out.truncate(cut);
        out.push('…');
    }
    (!out.is_empty()).then_some(out)
}

/// The trusted comment release-manifest.sh signs: `tapedeck <version> <build>` on macOS,
/// `tapedeck <version> <build> <platform>` on Windows and Linux (so a signature for one OS can't replay on another).
pub fn trusted_comment_for(m: &Manifest, platform: Option<&str>) -> String {
    match platform {
        Some("macos") | None => format!("tapedeck {} {}", m.version, m.build),
        Some(p) => format!("tapedeck {} {} {p}", m.version, m.build),
    }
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
    verify_file_for(path, m, key, CURRENT_PLATFORM)
}

pub fn verify_file_for(path: &Path, m: &Manifest, key: &PublicKey, platform: Option<&str>) -> Result<(), String> {
    let sig = Signature::decode(&m.signature).map_err(|_| "the update's signature is unreadable".to_owned())?;
    let expected_comment = trusted_comment_for(m, platform);
    if sig.trusted_comment() != expected_comment {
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

#[cfg(target_os = "macos")]
fn plist_value(info: &Path, key: &str) -> Option<String> {
    let out = Command::new("/usr/bin/plutil").args(["-extract", key, "raw", "-o", "-"]).arg(info).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned()).filter(|s| !s.is_empty())
}

/// Bundle id, version and build from `<app>/Contents/Info.plist`.
#[cfg(target_os = "macos")]
pub fn bundle_info(app: &Path) -> Option<(String, String, String)> {
    let info = app.join("Contents/Info.plist");
    Some((
        plist_value(&info, "CFBundleIdentifier")?,
        plist_value(&info, "CFBundleShortVersionString")?,
        plist_value(&info, "CFBundleVersion")?,
    ))
}

/// `(os, arch, version, build)` from `<dir>/resources/runtime-x86_64.json`, when `<dir>/<exe>` is a real file.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn package_info(dir: &Path, expected_os: &str) -> Option<(String, String, String, String)> {
    let exe = if expected_os == "windows" { "tapedeck-player.exe" } else { "tapedeck-player" };
    if !fs::symlink_metadata(dir.join(exe)).ok()?.is_file() {
        return None;
    }
    let text = fs::read_to_string(dir.join("resources").join("runtime-x86_64.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let s = |k: &str| v[k].as_str().filter(|x| !x.is_empty()).map(str::to_owned);
    let (os, arch, version, build) = (s("os")?, s("arch")?, s("version")?, s("build")?);
    (os == expected_os && arch == "x86_64").then_some((os, arch, version, build))
}

/// Recover a Windows install folder if a previous run crashed mid-swap between moving `resources` / the `.exe`
/// aside and moving the new copy in. Called before `package_info` so `installed()` and `setup::prepare` recover.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn recover_windows_swap(dir: &Path) {
    let exe = dir.join("tapedeck-player.exe");
    let prev_exe = dir.join("tapedeck-player.exe.previous");
    if !exe.exists() && prev_exe.is_file() {
        let _ = fs::rename(&prev_exe, &exe);
    }
    let res = dir.join("resources");
    let prev_res = dir.join("resources.previous");
    if !res.exists() && prev_res.is_dir() {
        let _ = fs::rename(&prev_res, &res);
    }
}

/// `TAPEDECK_UPDATE_APP`, or the bundle/folder this binary runs from. Only a packaged copy counts (not `cargo run`).
fn installed(test_app: Option<PathBuf>) -> Option<Installed> {
    #[cfg(target_os = "macos")]
    {
        let path = match test_app {
            Some(p) => p,
            None => std::env::current_exe().ok()?.parent()?.parent()?.parent()?.to_path_buf(),
        };
        let (id, version, build) = bundle_info(&path)?;
        (id == local::BUNDLE_ID).then_some(Installed { path, version, build })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let path = match test_app {
            Some(p) => p,
            None => std::env::current_exe().ok()?.parent()?.to_path_buf(),
        };
        #[cfg(target_os = "windows")]
        recover_windows_swap(&path);
        let expected_os = if cfg!(target_os = "windows") { "windows" } else { "linux" };
        let (_, _, version, build) = package_info(&path, expected_os)?;
        Some(Installed { path, version, build })
    }
}

/// Can this app replace itself where it is? `Err` is a sentence for the banner.
pub fn writable(app: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if app.to_string_lossy().contains("/AppTranslocation/") {
        return Err("macOS runs this copy from a temporary read-only place. Move Tapedeck to Applications to update it here.".into());
    }
    let parent = app.parent().ok_or("Tapedeck can't find its own folder")?;
    #[cfg(unix)]
    {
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
    #[cfg(windows)]
    {
        // On Windows, `Permissions::readonly` does not reflect NTFS ACLs (such as Program Files): probe with a file.
        let probe_dir = |dir: &Path| -> bool {
            if !dir.is_dir() {
                return false;
            }
            let nonce = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let p = dir.join(format!(".tapedeck-write-probe-{}-{nonce}", std::process::id()));
            match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(f) => {
                    drop(f);
                    let _ = fs::remove_file(&p);
                    true
                }
                Err(_) => false,
            }
        };
        if probe_dir(parent) && probe_dir(app) {
            Ok(())
        } else {
            Err(format!("Tapedeck can't replace itself in {}.", parent.display()))
        }
    }
}

pub(crate) fn sibling(app: &Path, suffix: &str) -> PathBuf {
    let fallback = if cfg!(target_os = "macos") { APP_NAME } else { "Tapedeck" };
    let name = app.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| fallback.into());
    app.with_file_name(format!("{name}{suffix}"))
}

pub fn cache_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        local::home().join("Library/Caches/Tapedeck/updates")
    }
    #[cfg(target_os = "windows")]
    {
        local::paths(&local::home()).support.join("updates")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        std::env::var_os("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| local::home().join(".cache"))
            .join("tapedeck-app/updates")
    }
}

/// Redirects stay on https GitHub hosts (`test`: loopback too), at most 10.
pub fn redirect_ok(u: &url::Url, test: bool) -> bool {
    (test && loopback(u))
        || (u.scheme() == "https" && u.port().is_none() && u.host_str().is_some_and(|h| DOWNLOAD_HOSTS.contains(&h)))
}

fn http(timeout: Duration, test: bool) -> Result<reqwest::blocking::Client, String> {
    let policy = reqwest::redirect::Policy::custom(move |a| {
        if !redirect_ok(a.url(), test) {
            let to = a.url().host_str().unwrap_or("?").to_owned();
            a.error(format!("redirected to {to}, which is not GitHub"))
        } else if a.previous().len() >= 10 {
            a.error("too many redirects")
        } else {
            a.follow()
        }
    });
    reqwest::blocking::Client::builder()
        .user_agent(concat!("Tapedeck/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .redirect(policy)
        .build()
        .map_err(|e| e.to_string())
}

/// `test`: `TAPEDECK_UPDATE_URL` is set (see `release_url`).
pub fn fetch_manifest(url: &str, test: bool) -> Result<Manifest, String> {
    let resp = http(Duration::from_secs(20), test)?.get(url).send().map_err(|e| format!("can't reach the update server ({e})"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(NO_MANIFEST.into());
    }
    if !resp.status().is_success() {
        return Err(format!("the update server answered {}", resp.status()));
    }
    let mut body = String::new();
    resp.take(MAX_MANIFEST).read_to_string(&mut body).map_err(|e| format!("can't read the update information ({e})"))?;
    parse_manifest(&body, test)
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

/// Download filename in `cache_dir()` for this platform.
fn download_name(m: &Manifest) -> String {
    match CURRENT_PLATFORM {
        Some("macos") => format!("Tapedeck-{}-{}.dmg", m.version, m.build),
        Some("windows-x86_64") => format!("Tapedeck-{}-{}-windows-x86_64.zip", m.version, m.build),
        Some("linux-x86_64") => format!("Tapedeck-{}-{}-linux-x86_64.tar.gz", m.version, m.build),
        _ => format!("Tapedeck-{}-{}.bin", m.version, m.build),
    }
}

/// Streams the update archive to `<dir>/<name>.part`, then renames it. Never writes more than the manifest's size.
fn download(m: &Manifest, dir: &Path, job: &Job, test: bool) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    let name = download_name(m);
    let (part, dest) = (dir.join(format!("{name}.part")), dir.join(&name));
    let mut resp = http(Duration::from_secs(60), test)?.get(&m.url).send().map_err(|e| format!("the download didn't start ({e})"))?;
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

/// How long one hdiutil, ditto or codesign may take before the install gives up (a 160 MB app copies in seconds).
#[cfg(target_os = "macos")]
const TOOL_DEADLINE: Duration = Duration::from_secs(300);

/// Runs a tool with no input and a deadline; `Err` names the step and the tool's last error line.
#[cfg(target_os = "macos")]
pub(crate) fn run(cmd: &mut Command, what: &str) -> Result<(), String> {
    run_within(cmd, what, TOOL_DEADLINE)
}

#[cfg(target_os = "macos")]
fn run_within(cmd: &mut Command, what: &str, deadline: Duration) -> Result<(), String> {
    let mut child =
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{what}: {e}"))?;
    // stderr is read on its own thread so a chatty tool can't fill the pipe and stall.
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = e.take(64 * 1024).read_to_string(&mut s);
        }
        s
    });
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if start.elapsed() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("{what}: no answer after {} s", deadline.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => break Err(format!("{what}: {e}")),
        }
    };
    let err = reader.join().unwrap_or_default();
    if status?.success() {
        return Ok(());
    }
    Err(format!("{what}: {}", err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim()))
}

/// The renames of the swap, so tests can make one fail.
pub trait Ops {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Swap two paths in one step (`renamex_np` on macOS, `renameat2` on Linux); on error nothing has moved.
    fn exchange(&self, a: &Path, b: &Path) -> io::Result<()>;
}

pub struct RealOps;

impl Ops for RealOps {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        #[cfg(windows)]
        {
            // Windows Defender often briefly holds a freshly unpacked `.exe` open (sharing violation / access denied).
            const ERROR_ACCESS_DENIED: i32 = 5;
            const ERROR_SHARING_VIOLATION: i32 = 32;
            let mut last = None;
            for attempt in 0..5 {
                match fs::rename(from, to) {
                    Ok(()) => return Ok(()),
                    Err(e) if matches!(e.raw_os_error(), Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)) && attempt < 4 => {
                        last = Some(e);
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    Err(e) => return Err(e),
                }
            }
            return Err(last.unwrap_or_else(|| io::Error::other("rename failed")));
        }
        #[cfg(not(windows))]
        fs::rename(from, to)
    }

    fn exchange(&self, a: &Path, b: &Path) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).map_err(io::Error::other);
            let (a, b) = (c(a)?, c(b)?);
            // SAFETY: two valid NUL-terminated paths that outlive the call.
            if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
        #[cfg(target_os = "linux")]
        {
            let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).map_err(io::Error::other);
            let (a, b) = (c(a)?, c(b)?);
            const RENAME_EXCHANGE: libc::c_uint = 2;
            // SAFETY: two valid NUL-terminated paths that outlive the syscall.
            if unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), RENAME_EXCHANGE) } == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (a, b);
            Err(io::Error::new(io::ErrorKind::Unsupported, "atomic exchange is not supported on this OS"))
        }
    }
}

/// Errors from `exchange` that mean "this volume can't", not "this failed".
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn exchange_unsupported(e: &io::Error) -> bool {
    #[cfg(unix)]
    if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::ENOSYS | libc::EINVAL)) {
        return true;
    }
    e.kind() == io::ErrorKind::Unsupported
}

/// Puts `new` at `target` and keeps the old app as `.previous`. First choice: one atomic exchange of `new` and
/// `target` (APFS/HFS+ on macOS, ext4/btrfs/xfs on Linux), so a crash or quit at any moment leaves a runnable app;
/// the old app, now at `.new`, is then renamed to `.previous` (if that fails, the cleanup after the next launch
/// trashes `.new`). Volumes without exchange: `target` → `.previous`, then `new` → `target`, and `.previous` goes
/// back if the second rename fails.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn swap(target: &Path, new: &Path, ops: &dyn Ops) -> Result<(), String> {
    let prev = sibling(target, ".previous");
    local::to_trash(&prev).map_err(|e| format!("can't clear an old {}: {e}", prev.display()))?;
    match ops.exchange(new, target) {
        Ok(()) => {
            if let Err(e) = ops.rename(new, &prev) {
                eprintln!("update: the old app stays at {} until the next launch ({e})", new.display());
            }
            return Ok(());
        }
        // Only a volume that can't exchange takes the two-rename path (it has a moment with no app folder).
        Err(e) if exchange_unsupported(&e) => {}
        Err(e) => return Err(format!("can't put the new app in place ({e})")),
    }
    ops.rename(target, &prev).map_err(|e| format!("can't move the current app aside ({e})"))?;
    if let Err(e) = ops.rename(new, target) {
        return Err(match ops.rename(&prev, target) {
            Ok(()) => format!("can't put the new app in place ({e})"),
            Err(e2) => format!("can't put the new app in place ({e}) or restore the current one ({e2}); it is at {}", prev.display()),
        });
    }
    Ok(())
}

/// Windows cannot rename a folder holding a running `.exe`, but it allows renaming the running `.exe` itself on the
/// same volume. Swap `tapedeck-player.exe` and `resources/` in place, keeping the previous copies as `.previous`
/// until the relaunched app trashes them; any failure rolls back every completed step. The new program first moves
/// into the folder as `.new`: Windows Defender can hold it for a moment (`RealOps::rename` waits), and an app closed
/// in that moment must leave a program to start. Then the two renames follow each other directly.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn swap_windows(target: &Path, new: &Path, ops: &dyn Ops) -> Result<(), String> {
    let cur_exe = target.join("tapedeck-player.exe");
    let prev_exe = target.join("tapedeck-player.exe.previous");
    let new_exe = new.join("tapedeck-player.exe");
    let next_exe = target.join("tapedeck-player.exe.new");
    let cur_res = target.join("resources");
    let prev_res = target.join("resources.previous");
    let new_res = new.join("resources");

    local::to_trash(&prev_exe).map_err(|e| format!("can't clear an old {}: {e}", prev_exe.display()))?;
    local::to_trash(&prev_res).map_err(|e| format!("can't clear an old {}: {e}", prev_res.display()))?;

    ops.rename(&new_exe, &next_exe).map_err(|e| format!("can't put the new app in place ({e})"))?;
    if let Err(e) = ops.rename(&cur_exe, &prev_exe) {
        let _ = fs::remove_file(&next_exe);
        return Err(format!("can't move the current app aside ({e})"));
    }
    if let Err(e) = ops.rename(&next_exe, &cur_exe) {
        let _ = fs::remove_file(&next_exe);
        return Err(match ops.rename(&prev_exe, &cur_exe) {
            Ok(()) => format!("can't put the new app in place ({e})"),
            Err(e2) => format!("can't put the new app in place ({e}) or restore the current one ({e2}); it is at {}", prev_exe.display()),
        });
    }
    if let Err(e) = ops.rename(&cur_res, &prev_res) {
        let rb = ops.rename(&cur_exe, &new_exe).and_then(|()| ops.rename(&prev_exe, &cur_exe));
        return Err(match rb {
            Ok(()) => format!("can't move the current resources aside ({e})"),
            Err(e2) => format!("can't move the current resources aside ({e}) or restore the current one ({e2}); it is at {}", prev_exe.display()),
        });
    }
    if let Err(e) = ops.rename(&new_res, &cur_res) {
        let rb = ops.rename(&prev_res, &cur_res).and_then(|()| ops.rename(&cur_exe, &new_exe)).and_then(|()| ops.rename(&prev_exe, &cur_exe));
        return Err(match rb {
            Ok(()) => format!("can't put the new resources in place ({e})"),
            Err(e2) => format!("can't put the new resources in place ({e}) or restore the current one ({e2}); it is at {}", prev_exe.display()),
        });
    }
    let _ = fs::remove_dir_all(new);
    Ok(())
}

/// Validates an archive entry path: must stay inside the top-level `Tapedeck/` folder with no traversal or prefixes.
/// Returns `Ok(None)` for the `Tapedeck/` directory entry itself.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn safe_package_rel(raw: &Path) -> Result<Option<PathBuf>, String> {
    let mut parts = Vec::new();
    for c in raw.components() {
        match c {
            Component::CurDir => {}
            Component::Normal(p) => parts.push(p),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("the update archive has an unsafe path ({})", raw.display()));
            }
        }
    }
    match parts.first().and_then(|p| p.to_str()) {
        Some("Tapedeck") => {}
        _ => return Err(format!("the update archive has an unexpected path ({})", raw.display())),
    }
    if parts.len() == 1 {
        return Ok(None);
    }
    let mut rel = PathBuf::new();
    for p in &parts[1..] {
        rel.push(p);
    }
    Ok(Some(rel))
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn copy_capped<R: Read, W: Write>(reader: &mut R, writer: &mut W, total: &mut u64) -> Result<(), String> {
    let mut buf = [0u8; 1 << 16];
    loop {
        let k = reader.read(&mut buf).map_err(|e| format!("can't unpack the update: {e}"))?;
        if k == 0 {
            return Ok(());
        }
        *total = total.saturating_add(k as u64);
        if *total > MAX_DMG {
            return Err("the unpacked update is larger than Tapedeck accepts".into());
        }
        writer.write_all(&buf[..k]).map_err(|e| format!("can't write the unpacked update: {e}"))?;
    }
}

/// Unpacks a Linux release `.tar.gz` (`Tapedeck/...`) into `dest` in-process, rejecting symlinks, traversal, and bombs.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("can't make {}: {e}", dest.display()))?;
    let f = fs::File::open(archive).map_err(|e| format!("can't open the update archive: {e}"))?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(f));
    let mut total = 0u64;
    for entry in ar.entries().map_err(|e| format!("can't read the update archive: {e}"))? {
        let mut entry = entry.map_err(|e| format!("can't read the update archive: {e}"))?;
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() {
            return Err("the update archive contains a link, which Tapedeck refuses".into());
        }
        if !(kind.is_file() || kind.is_dir()) {
            continue;
        }
        let path = entry.path().map_err(|e| format!("bad path in the update archive: {e}"))?.into_owned();
        let Some(rel) = safe_package_rel(&path)? else { continue };
        let out = dest.join(&rel);
        if kind.is_dir() {
            fs::create_dir_all(&out).map_err(|e| format!("can't create folder {}: {e}", out.display()))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("can't create folder {}: {e}", parent.display()))?;
        }
        let mut dst = fs::File::create(&out).map_err(|e| format!("can't write {}: {e}", out.display()))?;
        copy_capped(&mut entry, &mut dst, &mut total)?;
        drop(dst);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = entry.header().mode().unwrap_or(0o644);
            let perms = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
            let _ = fs::set_permissions(&out, fs::Permissions::from_mode(perms));
        }
    }
    Ok(())
}

/// Unpacks a Windows release `.zip` (`Tapedeck/...`) into `dest` in-process, rejecting symlinks, traversal, and bombs.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn extract_zip(archive: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("can't make {}: {e}", dest.display()))?;
    let f = fs::File::open(archive).map_err(|e| format!("can't open the update archive: {e}"))?;
    let mut zip = zip::ZipArchive::new(f).map_err(|e| format!("can't read the update zip: {e}"))?;
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| format!("can't read the update zip: {e}"))?;
        if entry.is_symlink() {
            return Err("the update archive contains a link, which Tapedeck refuses".into());
        }
        let enclosed = entry.enclosed_name().ok_or_else(|| "the update archive has an unsafe path".to_owned())?;
        let Some(rel) = safe_package_rel(&enclosed)? else { continue };
        let out = dest.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| format!("can't create folder {}: {e}", out.display()))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("can't create folder {}: {e}", parent.display()))?;
        }
        let mut dst = fs::File::create(&out).map_err(|e| format!("can't write {}: {e}", out.display()))?;
        copy_capped(&mut entry, &mut dst, &mut total)?;
    }
    Ok(())
}

/// Checks an unpacked Windows/Linux package folder against the signed manifest before swapping.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn check_new_package(new: &Path, m: &Manifest, expected_os: &str) -> Result<(), String> {
    let (_, _, version, build) =
        package_info(new, expected_os).ok_or("the new package is missing Tapedeck files or is for another system")?;
    if (version.as_str(), build.as_str()) != (m.version.as_str(), m.build.as_str()) {
        return Err(format!("the new app is version {version} ({build}), not {} ({})", m.version, m.build));
    }
    if !fs::symlink_metadata(new.join("resources").join("runtime-x86_64.tar.gz")).is_ok_and(|md| md.is_file()) {
        return Err("the new package has no server runtime".into());
    }
    #[cfg(unix)]
    if expected_os == "linux" {
        use std::os::unix::fs::PermissionsExt;
        let exe = new.join("tapedeck-player");
        let _ = fs::set_permissions(&exe, fs::Permissions::from_mode(0o755));
    }
    Ok(())
}

/// Unpack a verified Windows `.zip` or Linux `.tar.gz` next to `target` as `.new`, check it, and swap. On any error
/// the `.new` folder is removed and `target` is unchanged.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn install_from_archive(archive: &Path, target: &Path, m: &Manifest, expected_os: &str, ops: &dyn Ops) -> Result<(), String> {
    let new = sibling(target, ".new");
    local::to_trash(&new).map_err(|e| format!("can't clear an old {}: {e}", new.display()))?;
    let r = (if expected_os == "windows" { extract_zip(archive, &new) } else { extract_tar_gz(archive, &new) })
        .and_then(|()| check_new_package(&new, m, expected_os))
        .and_then(|()| if expected_os == "windows" { swap_windows(target, &new, ops) } else { swap(target, &new, ops) });
    if r.is_err() {
        let _ = fs::remove_dir_all(&new);
    }
    r
}

/// The copied bundle must be Tapedeck, exactly the version the signed manifest names, with an intact signature.
#[cfg(target_os = "macos")]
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
#[cfg(target_os = "macos")]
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
        // Our own copy (the swap never moved the old app here when it fails): deleted, not trashed, so a full
        // disk doesn't fill the Trash with partial apps.
        let _ = fs::remove_dir_all(&new);
    }
    r
}

#[cfg(target_os = "macos")]
fn attach(dmg: &Path, mount: &Path) -> Result<(), String> {
    fs::create_dir_all(mount).map_err(|e| format!("can't make {}: {e}", mount.display()))?;
    run(
        Command::new("/usr/bin/hdiutil").args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"]).arg(mount).arg(dmg),
        "opening the disk image",
    )
}

#[cfg(target_os = "macos")]
fn detach(mount: &Path) {
    let plain = run(Command::new("/usr/bin/hdiutil").arg("detach").arg(mount), "detach");
    if plain.is_err() {
        let _ = run(Command::new("/usr/bin/hdiutil").args(["detach", "-force"]).arg(mount), "detach");
    }
    let _ = fs::remove_dir(mount);
}

/// Download, verify, unpack/attach, install, clean up. Runs on a worker thread.
/// `test`: `TAPEDECK_UPDATE_URL` is set (see `release_url`).
pub fn install(m: &Manifest, target: &Path, cache: &Path, key: &PublicKey, test: bool, job: &Job) -> Result<(), String> {
    // parse_manifest checked this already; checked again so no other caller can skip it.
    if release_url(&m.url, DMG_PATH, test).is_none() {
        return Err("the update's download address is not in Tapedeck's GitHub releases".into());
    }
    let archive = download(m, cache, job, test)?;
    job.phase.store(VERIFYING, Ordering::Relaxed);
    if let Err(e) = verify_file(&archive, m, key) {
        let _ = fs::remove_file(&archive);
        return Err(e);
    }
    job.phase.store(INSTALLING, Ordering::Relaxed);
    #[cfg(target_os = "macos")]
    let r = {
        let mount = cache.join(format!("mount-{}", std::process::id()));
        let r = attach(&archive, &mount).and_then(|()| {
            let r = install_from_volume(&mount, target, m, &RealOps);
            detach(&mount);
            r
        });
        let _ = fs::remove_dir(&mount);
        r
    };
    #[cfg(not(target_os = "macos"))]
    let r = {
        let expected_os = if cfg!(target_os = "windows") { "windows" } else { "linux" };
        install_from_archive(&archive, target, m, expected_os, &RealOps)
    };
    let _ = fs::remove_file(&archive);
    r
}

/// After this process exits, start `app`: on macOS with `open` (or direct executable in test mode), on Linux by
/// executing `<app>/tapedeck-player`, on Windows via a hidden PowerShell waiter that launches `<app>\tapedeck-player.exe`.
pub fn relaunch_after_exit(app: &Path, direct: bool) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let exe = plist_value(&app.join("Contents/Info.plist"), "CFBundleExecutable").unwrap_or_else(|| "tapedeck-player".into());
        let launch = if direct { "exec \"$2/Contents/MacOS/$3\"" } else { "exec /usr/bin/open \"$2\"" };
        Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("while /bin/kill -0 \"$1\" 2>/dev/null; do /bin/sleep 0.2; done; {launch}"))
            .arg("sh")
            .arg(std::process::id().to_string())
            .arg(app)
            .arg(exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = direct;
        let exe = app.join("tapedeck-player");
        Command::new("/bin/sh")
            .arg("-c")
            .arg("while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec \"$2\"")
            .arg("sh")
            .arg(std::process::id().to_string())
            .arg(&exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = direct;
        let exe = app.join("tapedeck-player.exe");
        let ps = std::env::var_os("SystemRoot")
            .map(|r| PathBuf::from(r).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from("powershell"));
        let mut cmd = Command::new(ps);
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-Command",
            "Wait-Process -Id ([int]$env:TAPEDECK_WAIT_PID) -ErrorAction SilentlyContinue; Start-Process -FilePath $env:TAPEDECK_RELAUNCH_EXE -WorkingDirectory (Split-Path -Parent $env:TAPEDECK_RELAUNCH_EXE)",
        ])
        .env("TAPEDECK_WAIT_PID", std::process::id().to_string())
        .env("TAPEDECK_RELAUNCH_EXE", &exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
        cmd.spawn().map(|_| ())
    }
}

/// Run once the new app has been up a while: the kept old app goes to the Trash, and downloads (and macOS disk-image
/// mounts) left by earlier runs go. Only files from before `launched` are touched, and never this process's own
/// mount, so an install started meanwhile keeps its download.
pub fn cleanup_after_launch(app: &Path, cache: &Path, launched: SystemTime) {
    let mut leftovers = vec![sibling(app, ".previous"), sibling(app, ".new")];
    if cfg!(windows) || app.join("tapedeck-player.exe.previous").exists() || app.join("resources.previous").exists() {
        leftovers.push(app.join("tapedeck-player.exe.previous"));
        leftovers.push(app.join("tapedeck-player.exe.new"));
        leftovers.push(app.join("resources.previous"));
    }
    for leftover in leftovers {
        if let Err(e) = local::to_trash(&leftover) {
            eprintln!("update: couldn't move {} to the Trash: {e}", leftover.display());
        }
    }
    let own_mount = format!("mount-{}", std::process::id());
    for e in fs::read_dir(cache).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < launched);
        if !old || name == own_mount {
            continue;
        }
        let is_download = [".dmg", ".dmg.part", ".zip", ".zip.part", ".tar.gz", ".tar.gz.part"]
            .iter()
            .any(|ext| name.ends_with(ext));
        if is_download {
            let _ = fs::remove_file(e.path());
        } else if name.starts_with("mount-") {
            #[cfg(target_os = "macos")]
            detach(&e.path());
        }
    }
}

fn last_check(cache: &Path) -> Option<SystemTime> {
    let secs: u64 = fs::read_to_string(cache.join("last-check")).ok()?.trim().parse().ok()?;
    unix_secs(secs)
}

/// A time saved as unix seconds; `None` for a value too large to be a time (a damaged file must not crash launch).
fn unix_secs(secs: u64) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_secs(secs))
}

fn save_last_check(cache: &Path) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let _ = fs::create_dir_all(cache).and_then(|()| fs::write(cache.join("last-check"), format!("{now}\n")));
}

/// The last check is at least `every` old (or there was none, or the clock went back).
pub fn due(last: Option<SystemTime>, now: SystemTime, every: Duration) -> bool {
    last.is_none_or(|t| now.duration_since(t).map_or(true, |d| d >= every))
}

/// What the person chose in earlier update windows, kept in the update cache folder: the release they skipped
/// (`skipped-version`: "<version> <build>") and when "Remind Me Later" runs out (`remind-after`: unix seconds).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choices {
    pub skipped: Option<(String, String)>,
    pub remind_after: Option<SystemTime>,
}

fn load_choices(cache: &Path) -> Choices {
    let skipped = fs::read_to_string(cache.join("skipped-version"))
        .ok()
        .and_then(|s| s.trim().split_once(' ').map(|(v, b)| (v.to_owned(), b.to_owned())));
    let remind_after = fs::read_to_string(cache.join("remind-after"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .and_then(unix_secs);
    Choices { skipped, remind_after }
}

fn save_choice(cache: &Path, name: &str, value: String) {
    if let Err(e) = fs::create_dir_all(cache).and_then(|()| fs::write(cache.join(name), format!("{value}\n"))) {
        eprintln!("update: couldn't save {name}: {e}");
    }
}

/// Show the update window for `m` now? A check from the menu always shows it. An automatic check doesn't for a
/// skipped release, or until "Remind Me Later" runs out. A remind time more than `REMIND_AFTER` ahead means the
/// clock went back since it was saved: it counts as run out, so the window isn't held back for days.
pub fn prompt_now(m: &Manifest, manual: bool, c: &Choices, now: SystemTime) -> bool {
    if manual {
        return true;
    }
    let skipped = c.skipped.as_ref().is_some_and(|(v, b)| (v.as_str(), b.as_str()) == (m.version.as_str(), m.build.as_str()));
    let waiting = c.remind_after.is_some_and(|t| t > now && t.duration_since(now).is_ok_and(|ahead| ahead <= REMIND_AFTER));
    !skipped && !waiting
}

/// "34 of 160 MB" (decimal megabytes, as Finder counts).
fn progress_line(bytes: u64, size: u64) -> String {
    let mb = |n: u64| (n + 500_000) / 1_000_000;
    format!("{} of {} MB", mb(bytes.min(size)), mb(size))
}

/// `url` comes from `release_url` (https github.com, or loopback in tests) or is `RELEASES_PAGE`.
fn open_url(url: &str) {
    let mut c = match local::Os::CURRENT {
        local::Os::Mac => {
            let mut cmd = Command::new("/usr/bin/open");
            cmd.arg("--");
            cmd
        }
        local::Os::Windows => Command::new("explorer"),
        local::Os::Linux => Command::new("xdg-open"),
    };
    if let Ok(mut child) = c.arg(url).spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

// ---------------------------------------------------------------- the update window

#[derive(Debug, Clone)]
pub enum Msg {
    /// Hourly: check if the last check is `CHECK_EVERY` old.
    Tick,
    Check { manual: bool },
    Checked { manual: bool, result: Result<Manifest, String> },
    Install,
    /// "Remind Me Later": hide it, and keep automatic checks quiet for `REMIND_AFTER`.
    Later,
    /// "Skip This Version": hide it, and never show this release after an automatic check again.
    Skip,
    /// Close a failure without doing anything else.
    Close,
    /// "Download Page": open the release page and hide the window.
    OpenPage,
    /// "View release notes" (a manifest without notes): open the release page, keep the window.
    OpenNotes,
    /// Repaint the download progress.
    Progress,
    Installed(Result<(), String>),
    /// Try the failed install again with the same release.
    Retry,
    Cleanup,
    /// Boot: the bundle this copy would replace, read off the UI thread.
    Found(Option<Installed>),
}

/// What the update window shows (one centred card over the dimmed player).
#[derive(Debug, Clone)]
enum Banner {
    None,
    /// Installable here.
    Ready(Manifest),
    /// Newer, but this copy can't replace itself: the reason, and the page to get it from.
    Elsewhere(Manifest, String),
    Working(Manifest),
    /// The whole sentence to show, and the release to try again with (none when retrying can't help).
    Failed(String, Option<Manifest>),
}

pub struct Updater {
    url: String,
    /// `TAPEDECK_UPDATE_URL` is set: loopback http(s) addresses are allowed (`release_url`).
    test_manifest: bool,
    test_app: bool,
    auto: bool,
    /// The dev harness is driving this run: no automatic checks.
    quiet: bool,
    cache: PathBuf,
    /// Filled by `Msg::Found` shortly after launch.
    current: Option<Installed>,
    checking: bool,
    /// "Check for Updates…" was clicked while an automatic check was under way: its answer gets a dialog.
    manual_pending: bool,
    launched: SystemTime,
    banner: Banner,
    job: Arc<Job>,
}

/// The banner sentence for a failed install. Only a failed restore can leave the app missing.
fn failure_text(e: &str) -> String {
    if e.contains("restore the current one") {
        format!("The update didn't install: {e}. Download Tapedeck again from the release page.")
    } else {
        format!("The update didn't install: {e}. Tapedeck is unchanged.")
    }
}

impl Updater {
    /// `quiet`: the dev harness is driving this run; it never checks unless `TAPEDECK_UPDATE_URL` is set.
    pub fn boot(quiet: bool) -> (Self, Task<Msg>) {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let url_override = env("TAPEDECK_UPDATE_URL");
        let test_app = env("TAPEDECK_UPDATE_APP").map(PathBuf::from);
        let u = Updater {
            test_manifest: url_override.is_some(),
            url: url_override.unwrap_or_else(|| MANIFEST_URL.into()),
            test_app: test_app.is_some(),
            auto: env("TAPEDECK_UPDATE_AUTO").is_some_and(|v| v != "0"),
            quiet,
            cache: cache_dir(),
            current: None,
            checking: false,
            manual_pending: false,
            launched: SystemTime::now(),
            banner: Banner::None,
            job: Arc::default(),
        };
        // Three plutil runs: kept off the UI thread so they never delay the first frame.
        let find = crate::setup::blocking(move || installed(test_app)).map(|c| Msg::Found(c.flatten()));
        (u, find)
    }

    fn version_line(&self) -> String {
        match &self.current {
            Some(c) => format!("version {} ({})", c.version, c.build),
            None => format!("version {}", env!("CARGO_PKG_VERSION")),
        }
    }

    pub fn update(&mut self, m: Msg) -> Task<Msg> {
        match m {
            Msg::Found(current) => {
                self.current = current;
                let mut tasks = vec![];
                if self.current.is_some() {
                    tasks.push(delay(10.0, Msg::Cleanup));
                }
                // A bundled app checks shortly after every launch unless it checked in the last hour; a dev or
                // harness run only when pointed at a test manifest (at once, for the e2e run).
                let launch = !self.quiet && self.current.is_some() && due(last_check(&self.cache), SystemTime::now(), LAUNCH_GAP);
                if self.test_manifest {
                    tasks.push(self.update(Msg::Check { manual: false }));
                } else if launch {
                    tasks.push(delay(LAUNCH_CHECK_DELAY, Msg::Check { manual: false }));
                }
                Task::batch(tasks)
            }
            Msg::Tick => {
                if !self.quiet && self.current.is_some() && due(last_check(&self.cache), SystemTime::now(), CHECK_EVERY) {
                    return self.update(Msg::Check { manual: false });
                }
                Task::none()
            }
            Msg::Check { manual } => {
                if matches!(self.banner, Banner::Working(_)) {
                    if manual {
                        return Task::future(menu::info_async("Tapedeck is installing an update right now.".into())).discard();
                    }
                    return Task::none();
                }
                if self.checking {
                    self.manual_pending |= manual;
                    return Task::none();
                }
                self.checking = true;
                let (url, test) = (self.url.clone(), self.test_manifest);
                crate::setup::blocking(move || fetch_manifest(&url, test)).map(move |r| Msg::Checked {
                    manual,
                    result: r.unwrap_or_else(|| Err("the check stopped unexpectedly".into())),
                })
            }
            Msg::Checked { manual, result } => {
                self.checking = false;
                let manual = manual || std::mem::take(&mut self.manual_pending);
                // Only an answer counts as today's check: offline at launch, the hourly tick tries again.
                if result.is_ok() {
                    save_last_check(&self.cache);
                }
                // A check that was under way when Install was pressed: the install's banner stays.
                if matches!(self.banner, Banner::Working(_)) {
                    return Task::none();
                }
                let m = match result {
                    Ok(m) => m,
                    Err(e) => {
                        eprintln!("update: check failed: {e}");
                        if manual {
                            let said = menu::info_async(format!("Tapedeck couldn't check for updates: {e}."));
                            return Task::batch([Task::future(said).discard(), self.auto_exit()]);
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
                        let said = menu::info_async(format!("{UP_TO_DATE} You have {}.", self.version_line()));
                        return Task::batch([Task::future(said).discard(), self.auto_exit()]);
                    }
                    return self.auto_exit();
                }
                eprintln!("update: Tapedeck {} ({}) is available", m.version, m.build);
                // The e2e run (`TAPEDECK_UPDATE_AUTO`) installs whatever the person chose in the real cache.
                if !prompt_now(&m, manual || self.auto, &load_choices(&self.cache), SystemTime::now()) {
                    eprintln!("update: not showing it (skipped, or Remind Me Later)");
                    return self.auto_exit();
                }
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
                let (cache, job, http) = (self.cache.clone(), Arc::clone(&self.job), self.test_manifest);
                crate::setup::blocking(move || install(&m, &target, &cache, &key, http, &job))
                    .map(|r| Msg::Installed(r.unwrap_or_else(|| Err("the install stopped unexpectedly".into()))))
            }
            Msg::Installed(Ok(())) => {
                let reopen = self.current.as_ref().map(|c| c.path.clone()).ok_or_else(|| "no app path".to_owned());
                match reopen.and_then(|t| relaunch_after_exit(&t, self.test_app).map(|()| t).map_err(|e| e.to_string())) {
                    Ok(target) => {
                        eprintln!("update: installed; relaunching {}", target.display());
                        iced::exit()
                    }
                    Err(e) => {
                        self.banner = Banner::Failed(
                            format!("The update is installed, but Tapedeck couldn't reopen itself ({e}). Quit and open Tapedeck again."),
                            None,
                        );
                        self.auto_exit()
                    }
                }
            }
            Msg::Installed(Err(e)) => {
                eprintln!("update: install failed: {e}");
                let retry = match &self.banner {
                    Banner::Working(m) => Some(m.clone()),
                    _ => None,
                };
                self.banner = Banner::Failed(failure_text(&e), retry);
                self.auto_exit()
            }
            Msg::Retry => {
                if let Banner::Failed(_, Some(m)) = &self.banner {
                    self.banner = Banner::Ready(m.clone());
                    return self.update(Msg::Install);
                }
                Task::none()
            }
            Msg::Later => {
                if let Banner::Ready(m) | Banner::Elsewhere(m, _) = &self.banner {
                    // Skipped once, then shown from the menu and put off: remind about it after all.
                    if load_choices(&self.cache).skipped == Some((m.version.clone(), m.build.clone())) {
                        let _ = fs::remove_file(self.cache.join("skipped-version"));
                    }
                    let until = SystemTime::now() + REMIND_AFTER;
                    save_choice(&self.cache, "remind-after", until.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0).to_string());
                    self.banner = Banner::None;
                }
                Task::none()
            }
            Msg::Skip => {
                if let Banner::Ready(m) | Banner::Elsewhere(m, _) = &self.banner {
                    save_choice(&self.cache, "skipped-version", format!("{} {}", m.version, m.build));
                    self.banner = Banner::None;
                }
                Task::none()
            }
            Msg::Close => {
                if matches!(self.banner, Banner::Failed(..)) {
                    self.banner = Banner::None;
                }
                Task::none()
            }
            Msg::OpenPage | Msg::OpenNotes => {
                let page = match &self.banner {
                    Banner::Elsewhere(m, _) | Banner::Ready(m) => m.notes_url.clone(),
                    Banner::Failed(_, Some(m)) => m.notes_url.clone(),
                    Banner::Working(_) => return Task::none(),
                    _ => RELEASES_PAGE.to_owned(),
                };
                open_url(&page);
                if matches!(m, Msg::OpenPage) {
                    self.banner = Banner::None;
                }
                Task::none()
            }
            Msg::Progress => Task::none(),
            Msg::Cleanup => {
                if let Some(c) = &self.current
                    && !matches!(self.banner, Banner::Working(_))
                {
                    let (app, cache, launched) = (c.path.clone(), self.cache.clone(), self.launched);
                    return crate::setup::blocking(move || cleanup_after_launch(&app, &cache, launched)).map(|_| Msg::Progress);
                }
                Task::none()
            }
        }
    }

    /// The update window is up.
    pub fn showing(&self) -> bool {
        !matches!(self.banner, Banner::None)
    }

    /// Escape: Remind Me Later on an offer, Close on a failure, nothing while an install runs.
    pub fn escape(&mut self) -> Task<Msg> {
        match self.banner {
            Banner::Ready(_) | Banner::Elsewhere(..) => self.update(Msg::Later),
            Banner::Failed(..) => self.update(Msg::Close),
            Banner::Working(_) | Banner::None => Task::none(),
        }
    }

    /// The bundle or folder to replace, if this copy can update itself.
    fn installable(&self) -> Result<PathBuf, String> {
        let missing = if cfg!(target_os = "macos") {
            "This copy of Tapedeck isn't running from Tapedeck.app."
        } else {
            "This copy of Tapedeck isn't running from a packaged Tapedeck folder."
        };
        let c = self.current.as_ref().ok_or(missing)?;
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

    fn you_have(&self) -> String {
        self.current.as_ref().map_or_else(|| env!("CARGO_PKG_VERSION").to_owned(), |c| c.version.clone())
    }

    /// Title, the line under the bar, and how full the bar is, for an install under way.
    fn working(&self, m: &Manifest) -> (&'static str, String, f32) {
        match self.job.phase.load(Ordering::Relaxed) {
            DOWNLOADING => {
                let bytes = self.job.bytes.load(Ordering::Relaxed);
                ("Downloading update…", progress_line(bytes, m.size), (bytes as f64 / m.size.max(1) as f64).min(1.0) as f32)
            }
            VERIFYING => ("Checking update…", format!("Tapedeck {} reopens when it's done.", m.version), 1.0),
            _ => ("Installing…", format!("Tapedeck {} reopens when it's done.", m.version), 1.0),
        }
    }

    /// "Release Notes" and the notes in a scrolling box, or a link to the release page when the manifest has none.
    fn notes<'a>(m: &'a Manifest) -> Element<'a, Msg> {
        match &m.notes {
            Some(n) => {
                let body = scrollable(container(dialog::t(n.as_str(), th::SECONDARY, th::TEXT)).padding([10.0, 12.0]).width(Length::Fill))
                    .height(NOTES_H)
                    .width(Length::Fill);
                let boxed = container(body).width(Length::Fill).style(|_| container::Style {
                    background: Some(th::FILL_1.into()),
                    border: th::border(th::LINE, th::R_BOX),
                    ..Default::default()
                });
                column![dialog::t(NOTES, th::LABEL, th::TEXT_2), boxed].spacing(th::S6).into()
            }
            None => dialog::link(VIEW_NOTES, Msg::OpenNotes),
        }
    }

    /// The update window over the dimmed player, or nothing.
    pub fn view(&self) -> Option<Element<'_, Msg>> {
        let offer = |m: &Manifest| format!("Tapedeck {} is now available — you have {}.", m.version, self.you_have());
        let (body, actions): (Element<'_, Msg>, Option<Element<'_, Msg>>) = match &self.banner {
            Banner::None => return None,
            Banner::Ready(m) => (
                column![dialog::heading(AVAILABLE, format!("{} Would you like to install it now?", offer(m))), Self::notes(m)].spacing(th::S14).into(),
                Some(dialog::buttons(
                    vec![dialog::button_(SKIP, false, Some(Msg::Skip))],
                    vec![dialog::button_(LATER, false, Some(Msg::Later)), dialog::button_(INSTALL, true, Some(Msg::Install))],
                )),
            ),
            Banner::Elsewhere(m, why) => (
                column![dialog::heading(AVAILABLE, offer(m)).push(dialog::t(why.as_str(), th::BODY_SM, th::TEXT)), Self::notes(m)]
                    .spacing(th::S14)
                    .into(),
                Some(dialog::buttons(
                    vec![dialog::button_(SKIP, false, Some(Msg::Skip))],
                    vec![dialog::button_(LATER, false, Some(Msg::Later)), dialog::button_(GET_IT, true, Some(Msg::OpenPage))],
                )),
            ),
            Banner::Working(m) => {
                let (title, line, done) = self.working(m);
                let bar = progress_bar(0.0..=1.0, done).girth(6).style(|_| progress_bar::Style {
                    background: th::FILL_2.into(),
                    bar: th::ACCENT.into(),
                    border: th::radius(th::R_PILL),
                });
                (
                    column![dialog::t(title, th::SECTION, th::TEXT), bar, dialog::t(line, th::SECONDARY, th::TEXT_2)].spacing(th::S12).into(),
                    // No buttons: an install can't be stopped half way, and the app reopens itself when it's done.
                    None,
                )
            }
            Banner::Failed(text, retry) => {
                let mut right = vec![];
                if retry.is_some() {
                    right.push(dialog::button_("Try Again", false, Some(Msg::Retry)));
                }
                right.push(dialog::button_("Close", true, Some(Msg::Close)));
                (
                    column![dialog::t(FAILED, th::SECTION, th::TEXT), dialog::t(text.as_str(), th::BODY_SM, th::TEXT_2)].spacing(th::S6).into(),
                    Some(dialog::buttons(vec![dialog::button_(GET_IT, false, Some(Msg::OpenPage))], right)),
                )
            }
        };
        Some(dialog::modal(body, actions))
    }
}

fn delay(secs: f64, m: Msg) -> Task<Msg> {
    crate::setup::blocking(move || std::thread::sleep(Duration::from_secs_f64(secs))).map(move |_| m.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    const PAYLOAD: &[u8] = include_bytes!("../fixtures/update/payload.bin");
    const SIG: &str = include_str!("../fixtures/update/payload.bin.minisig");
    const SIG_OTHER_KEY: &str = include_str!("../fixtures/update/payload.other-key.minisig");
    const TEST_PUB: &str = include_str!("../fixtures/update/test.pub");
    const SIG_LINUX: &str = include_str!("../fixtures/update/payload.linux.minisig");
    const LINUX_PUB: &str = include_str!("../fixtures/update/linux.pub");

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
            url: format!("https://github.com{DMG_PATH}v0.2.0/Tapedeck-0.2.0-20261207000000.dmg"),
            sha256: sha(PAYLOAD),
            size: PAYLOAD.len() as u64,
            notes_url: format!("https://github.com{NOTES_PATH}tag/v0.2.0"),
            signature: SIG.into(),
            notes: None,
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
        let f = fixture_manifest();
        let good = serde_json::json!({
            "version": "0.2.0", "build": "20261207000000", "url": f.url,
            "sha256": sha(PAYLOAD).to_uppercase(), "size": 95, "notes_url": f.notes_url, "signature": SIG,
        });
        let m = parse_manifest_for(&good.to_string(), Some("macos"), false).unwrap();
        assert_eq!((m.version.as_str(), m.size, m.sha256.as_str()), ("0.2.0", 95, sha(PAYLOAD).as_str()));
        assert_eq!((m.url.as_str(), m.notes_url.as_str(), m.signature.as_str()), (f.url.as_str(), f.notes_url.as_str(), SIG));
        let with = |k: &str, v: serde_json::Value| {
            let mut j = good.clone();
            j[k] = v;
            parse_manifest_for(&j.to_string(), Some("macos"), false)
        };
        assert!(with("sha256", "abc".into()).unwrap_err().contains("checksum"));
        assert!(with("version", "v0.2".into()).unwrap_err().contains("version"));
        assert!(with("build", "../../x".into()).unwrap_err().contains("build"));
        assert!(with("size", 0.into()).unwrap_err().contains("size"));
        assert!(with("size", (MAX_DMG + 1).into()).unwrap_err().contains("larger"));
        assert!(with("signature", serde_json::Value::Null).unwrap_err().contains("signature"));
        assert!(parse_manifest_for("<html>", Some("macos"), false).is_err());
    }

    #[test]
    fn manifest_parses_windows_and_linux_platforms_and_handles_missing_platform() {
        let f = fixture_manifest();
        let win_url = format!("https://github.com{DMG_PATH}v0.3.1/Tapedeck-0.3.1-windows-x86_64.zip");
        let lin_url = format!("https://github.com{DMG_PATH}v0.3.1/Tapedeck-0.3.1-linux-x86_64.tar.gz");
        let multi = serde_json::json!({
            "version": "0.3.1",
            "build": "20261211180000",
            "url": f.url,
            "sha256": sha(PAYLOAD),
            "size": 95,
            "notes_url": f.notes_url,
            "signature": SIG,
            "platforms": {
                "windows-x86_64": {
                    "build": "20261211175500",
                    "url": win_url,
                    "sha256": sha(PAYLOAD),
                    "size": 95,
                    "signature": SIG,
                },
                "linux-x86_64": {
                    "version": "0.3.1",
                    "build": "20261211175512",
                    "url": lin_url,
                    "sha256": sha(PAYLOAD),
                    "size": 95,
                    "signature": SIG,
                }
            }
        });
        let win = parse_manifest_for(&multi.to_string(), Some("windows-x86_64"), false).unwrap();
        assert_eq!((win.version.as_str(), win.build.as_str(), win.url.as_str()), ("0.3.1", "20261211175500", win_url.as_str()));
        assert_eq!(win.notes_url, f.notes_url, "inherits top-level notes_url");
        let lin = parse_manifest_for(&multi.to_string(), Some("linux-x86_64"), false).unwrap();
        assert_eq!((lin.version.as_str(), lin.build.as_str(), lin.url.as_str()), ("0.3.1", "20261211175512", lin_url.as_str()));
        let mac = parse_manifest_for(&multi.to_string(), Some("macos"), false).unwrap();
        assert_eq!(mac.build, "20261211180000");

        // An older Mac-only manifest has no `platforms` object: Windows/Linux treat it as NO_MANIFEST, not an error.
        let mac_only = serde_json::json!({
            "version": "0.3.0", "build": "20261209134305", "url": f.url,
            "sha256": sha(PAYLOAD), "size": 95, "notes_url": f.notes_url, "signature": SIG,
        });
        assert_eq!(parse_manifest_for(&mac_only.to_string(), Some("windows-x86_64"), false).unwrap_err(), NO_MANIFEST);
        assert_eq!(parse_manifest_for(&mac_only.to_string(), Some("linux-x86_64"), false).unwrap_err(), NO_MANIFEST);
        assert_eq!(parse_manifest_for(&multi.to_string(), None, false).unwrap_err(), NO_MANIFEST);

        // Trusted comments bind Windows/Linux signatures to their platform.
        assert_eq!(trusted_comment_for(&mac, Some("macos")), "tapedeck 0.3.1 20261211180000");
        assert_eq!(trusted_comment_for(&win, Some("windows-x86_64")), "tapedeck 0.3.1 20261211175500 windows-x86_64");
        assert_eq!(trusted_comment_for(&lin, Some("linux-x86_64")), "tapedeck 0.3.1 20261211175512 linux-x86_64");
    }

    /// latest.json is not signed: its two addresses must stay in the owner's GitHub releases. A bad download
    /// address refuses the manifest; a bad page address falls back to the releases page (it is only opened).
    #[test]
    fn manifest_addresses_outside_tapedecks_github_releases_are_refused() {
        let f = fixture_manifest();
        let manifest = |url: &str, notes: &str| {
            let j = serde_json::json!({
                "version": "0.2.0", "build": "20261207000000", "url": url, "sha256": sha(PAYLOAD),
                "size": 95, "notes_url": notes, "signature": SIG,
            });
            parse_manifest_for(&j.to_string(), Some("macos"), false)
        };
        let bad = [
            "file:///Applications/Calculator.app",
            "javascript:alert(1)",
            "x-apple.systempreferences:com.apple.preference.security",
            "vnc://evil.example",
            "http://github.com/toolcallsdev/tapedeck/releases/download/v0.2.0/T.dmg",
            "https://evil.example/toolcallsdev/tapedeck/releases/download/v0.2.0/T.dmg",
            "https://github.com.evil.example/toolcallsdev/tapedeck/releases/download/v0.2.0/T.dmg",
            "https://github.com@evil.example/toolcallsdev/tapedeck/releases/download/v0.2.0/T.dmg",
            "https://user@github.com/toolcallsdev/tapedeck/releases/download/v0.2.0/T.dmg",
            "https://github.com:8443/toolcallsdev/tapedeck/releases/download/v0.2.0/T.dmg",
            "https://github.com/someone/else/releases/download/v0.2.0/T.dmg",
            "https://github.com/toolcallsdev/tapedeck/releases/download/../../../../someone/else/T.dmg",
            "https://github.com/toolcallsdev/tapedeck/releases/download/%2e%2e/%2e%2e/%2e%2e/%2e%2e/x/y/T.dmg",
            "http://127.0.0.1:8000/T.dmg",
        ];
        for b in bad {
            let e = manifest(b, &f.notes_url).unwrap_err();
            assert!(e.contains("not in Tapedeck's GitHub releases"), "{b}: {e}");
            let m = manifest(&f.url, b).unwrap();
            assert_eq!(m.notes_url, RELEASES_PAGE, "{b}");
        }
        // The page may be any release page; the download must be a release asset.
        assert!(manifest(&format!("https://github.com{NOTES_PATH}tag/v0.2.0"), &f.notes_url).is_err());
        assert_eq!(manifest(&f.url, "https://github.com/toolcallsdev/tapedeck/releases").unwrap().notes_url, RELEASES_PAGE);
        // A test manifest (TAPEDECK_UPDATE_URL) may use loopback, and still nothing else.
        let local = |url: &str| {
            let j = serde_json::json!({
                "version": "0.2.0", "build": "1", "url": url, "sha256": sha(PAYLOAD), "size": 95, "notes_url": url,
                "signature": SIG,
            });
            parse_manifest_for(&j.to_string(), Some("macos"), true)
        };
        assert_eq!(local("http://127.0.0.1:8000/good/T.dmg").unwrap().notes_url, "http://127.0.0.1:8000/good/T.dmg");
        assert!(local("file:///tmp/T.dmg").is_err());
        assert!(local("http://evil.example/T.dmg").is_err());
    }

    #[test]
    fn downloads_only_follow_redirects_to_github() {
        let ok = |s: &str, test: bool| redirect_ok(&url::Url::parse(s).unwrap(), test);
        assert!(ok("https://release-assets.githubusercontent.com/github-production-release-asset/1/x?sig=y", false));
        assert!(ok("https://github.com/toolcallsdev/tapedeck/releases/download/v0.2.0/latest.json", false));
        assert!(!ok("http://release-assets.githubusercontent.com/x", false));
        assert!(!ok("https://evil.example/x", false));
        assert!(!ok("file:///etc/passwd", false));
        assert!(!ok("http://127.0.0.1:8000/x", false));
        assert!(ok("http://127.0.0.1:8000/x", true));
    }

    #[test]
    fn signature_from_the_minisign_cli_verifies() {
        let d = tmp("sig-ok");
        let f = write(&d, "u.dmg", PAYLOAD);
        verify_file_for(&f, &fixture_manifest(), &test_key(), Some("macos")).unwrap();
        // The same macOS-signed file cannot be replayed as a Windows or Linux update.
        let e = verify_file_for(&f, &fixture_manifest(), &test_key(), Some("windows-x86_64")).unwrap_err();
        assert!(e.contains("signature is for"), "{e}");
        let e = verify_file_for(&f, &fixture_manifest(), &test_key(), Some("linux-x86_64")).unwrap_err();
        assert!(e.contains("signature is for"), "{e}");

        // A real platform-bound signature (`tapedeck 0.2.0 20261207000000 linux-x86_64`) verifies only for linux-x86_64.
        let lin_key = PublicKey::decode(LINUX_PUB).unwrap();
        let lin_m = Manifest { signature: SIG_LINUX.into(), ..fixture_manifest() };
        verify_file_for(&f, &lin_m, &lin_key, Some("linux-x86_64")).unwrap();
        assert!(verify_file_for(&f, &lin_m, &lin_key, Some("windows-x86_64")).unwrap_err().contains("signature is for"));
        assert!(verify_file_for(&f, &lin_m, &lin_key, Some("macos")).unwrap_err().contains("signature is for"));
    }

    /// The attacker controls latest.json too: a changed file with a matching size and checksum must still fail.
    #[test]
    fn a_tampered_file_is_refused_even_with_a_matching_checksum() {
        let d = tmp("sig-tampered");
        let mut bytes = PAYLOAD.to_vec();
        bytes[10] ^= 1;
        let f = write(&d, "u.dmg", &bytes);
        let m = Manifest { sha256: sha(&bytes), ..fixture_manifest() };
        let e = verify_file_for(&f, &m, &test_key(), Some("macos")).unwrap_err();
        assert!(e.contains("signature doesn't match"), "{e}");
    }

    #[test]
    fn a_signature_from_another_key_is_refused() {
        let d = tmp("sig-other");
        let f = write(&d, "u.dmg", PAYLOAD);
        let m = Manifest { signature: SIG_OTHER_KEY.into(), ..fixture_manifest() };
        let e = verify_file_for(&f, &m, &test_key(), Some("macos")).unwrap_err();
        assert!(e.contains("key Tapedeck doesn't trust"), "{e}");
        // The other key's own signature is good, so the refusal is about the key, not the file.
        let other = PublicKey::from_base64("RWT0Z8UrszPl98WEo/yP4ymkTg7XFB/5lXff5ea5y0ktcT+z9NKEBtwi").unwrap();
        verify_file_for(&f, &m, &other, Some("macos")).unwrap();
    }

    /// A good signature for another release (an older file replayed under a newer version number) is refused.
    #[test]
    fn a_signature_for_another_version_is_refused() {
        let d = tmp("sig-version");
        let f = write(&d, "u.dmg", PAYLOAD);
        let m = Manifest { version: "9.0.0".into(), ..fixture_manifest() };
        let e = verify_file_for(&f, &m, &test_key(), Some("macos")).unwrap_err();
        assert!(e.contains("signature is for"), "{e}");
    }

    #[test]
    fn size_and_checksum_must_match() {
        let d = tmp("sig-size");
        let f = write(&d, "u.dmg", PAYLOAD);
        let e = verify_file_for(&f, &Manifest { size: 5, ..fixture_manifest() }, &test_key(), Some("macos")).unwrap_err();
        assert!(e.contains("bytes, not 5"), "{e}");
        let e = verify_file_for(&f, &Manifest { sha256: "0".repeat(64), ..fixture_manifest() }, &test_key(), Some("macos")).unwrap_err();
        assert!(e.contains("checksum"), "{e}");
    }

    /// The committed key is either the placeholder (no self-install) or a real minisign Ed25519 key.
    #[test]
    fn the_committed_release_key_is_a_placeholder_or_valid() {
        let placeholder = PUBKEY_FILE.contains("PLACEHOLDER");
        assert_eq!(PublicKey::decode(PUBKEY_FILE).is_err(), placeholder);
    }

    /// A fake Tapedeck.app: Info.plist, a shell-script executable, ad-hoc signed like build-dmg.sh does.
    #[cfg(target_os = "macos")]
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

    #[cfg(target_os = "macos")]
    fn version_of(app: &Path) -> String {
        bundle_info(app).map(|(_, v, b)| format!("{v} {b}")).unwrap_or_default()
    }

    /// An "installed" app at version 0.1.0 and a volume holding `new` (id, version, build).
    #[cfg(target_os = "macos")]
    fn installed_and_volume(name: &str, new: (&str, &str, &str)) -> (PathBuf, PathBuf) {
        let d = tmp(name);
        let (apps, vol) = (d.join("Applications"), d.join("volume"));
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&vol).unwrap();
        let target = fake_app(&apps, local::BUNDLE_ID, "0.1.0", "20261205120000");
        fake_app(&vol, new.0, new.1, new.2);
        (target, vol)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_good_update_swaps_the_app_and_keeps_the_previous_one() {
        let (target, vol) = installed_and_volume("swap-ok", (local::BUNDLE_ID, "0.2.0", "20261207000000"));
        install_from_volume(&vol, &target, &fixture_manifest(), &RealOps).unwrap();
        assert_eq!(version_of(&target), "0.2.0 20261207000000");
        assert_eq!(version_of(&sibling(&target, ".previous")), "0.1.0 20261205120000");
        assert!(!sibling(&target, ".new").exists());
        cleanup_after_launch(&target, &target.with_file_name("no-cache"), SystemTime::now());
        assert!(!sibling(&target, ".previous").exists(), "the old app goes once the new one has launched");
        assert_eq!(version_of(&target), "0.2.0 20261207000000");
    }

    #[cfg(target_os = "macos")]
    fn assert_untouched(target: &Path) {
        assert_eq!(version_of(target), "0.1.0 20261205120000", "the installed app is unchanged");
        assert!(!sibling(target, ".new").exists(), "the copy is gone");
        assert!(!sibling(target, ".previous").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn another_apps_bundle_is_refused() {
        let (target, vol) = installed_and_volume("swap-id", ("com.example.other", "0.2.0", "20261207000000"));
        let e = install_from_volume(&vol, &target, &fixture_manifest(), &RealOps).unwrap_err();
        assert!(e.contains("not Tapedeck"), "{e}");
        assert_untouched(&target);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_bundle_of_another_version_is_refused() {
        let (target, vol) = installed_and_volume("swap-version", (local::BUNDLE_ID, "0.0.9", "20261207000000"));
        let e = install_from_volume(&vol, &target, &fixture_manifest(), &RealOps).unwrap_err();
        assert!(e.contains("not 0.2.0"), "{e}");
        assert_untouched(&target);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_bundle_changed_after_signing_is_refused() {
        let (target, vol) = installed_and_volume("swap-codesign", (local::BUNDLE_ID, "0.2.0", "20261207000000"));
        fs::write(vol.join("Tapedeck.app/Contents/MacOS/tapedeck-player"), "#!/bin/sh\necho changed\n").unwrap();
        let e = install_from_volume(&vol, &target, &fixture_manifest(), &RealOps).unwrap_err();
        assert!(e.contains("code signature"), "{e}");
        assert_untouched(&target);
    }

    /// The real operations, except that the calls numbered in `fail` (1-based, exchanges and renames together)
    /// fail without doing anything, with Unsupported (what a volume without exchange answers). Counts calls.
    struct FailOn(&'static [usize], Cell<usize>);

    impl FailOn {
        fn next(&self) -> io::Result<()> {
            self.1.set(self.1.get() + 1);
            if self.0.contains(&self.1.get()) {
                Err(io::Error::new(io::ErrorKind::Unsupported, "simulated failure"))
            } else {
                Ok(())
            }
        }
    }

    /// The exchange fails for a reason other than "unsupported" (a permission error); renames are counted.
    #[cfg(unix)]
    struct ExchangeDenied(Cell<usize>);

    #[cfg(unix)]
    impl Ops for ExchangeDenied {
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.0.set(self.0.get() + 1);
            RealOps.rename(from, to)
        }
        fn exchange(&self, _: &Path, _: &Path) -> io::Result<()> {
            Err(io::Error::from_raw_os_error(libc::EPERM))
        }
    }

    /// Only "this volume can't exchange" takes the two-rename path, which has a moment with no Tapedeck.app.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_refused_exchange_does_not_fall_back_to_two_renames() {
        let (target, vol) = installed_and_volume("swap-eperm", (local::BUNDLE_ID, "0.2.0", "20261207000000"));
        let ops = ExchangeDenied(Cell::new(0));
        let e = install_from_volume(&vol, &target, &fixture_manifest(), &ops).unwrap_err();
        assert!(e.contains("can't put the new app in place"), "{e}");
        assert_eq!(ops.0.get(), 0, "no renames");
        assert_untouched(&target);
    }

    impl Ops for FailOn {
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.next()?;
            RealOps.rename(from, to)
        }
        fn exchange(&self, a: &Path, b: &Path) -> io::Result<()> {
            self.next()?;
            RealOps.exchange(a, b)
        }
    }

    /// The temp folder's volume (APFS) supports the one-step exchange the real install uses.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_swap_is_one_atomic_exchange_on_apfs() {
        let (target, vol) = installed_and_volume("swap-exchange", (local::BUNDLE_ID, "0.2.0", "20261207000000"));
        let ops = FailOn(&[], Cell::new(0));
        install_from_volume(&vol, &target, &fixture_manifest(), &ops).unwrap();
        assert_eq!(ops.1.get(), 2, "exchange, then the old app to .previous");
        assert_eq!(version_of(&target), "0.2.0 20261207000000");
        assert_eq!(version_of(&sibling(&target, ".previous")), "0.1.0 20261205120000");
    }

    /// A quit or crash right after the exchange: Tapedeck.app is the new version and runs; the old one waits at
    /// `.new` and the cleanup after the next launch removes it.
    #[cfg(target_os = "macos")]
    #[test]
    fn stopping_after_the_exchange_leaves_a_runnable_app() {
        let (target, vol) = installed_and_volume("swap-stop", (local::BUNDLE_ID, "0.2.0", "20261207000000"));
        install_from_volume(&vol, &target, &fixture_manifest(), &FailOn(&[2], Cell::new(0))).unwrap();
        assert_eq!(version_of(&target), "0.2.0 20261207000000");
        assert_eq!(version_of(&sibling(&target, ".new")), "0.1.0 20261205120000");
        cleanup_after_launch(&target, &target.with_file_name("no-cache"), SystemTime::now());
        assert!(!sibling(&target, ".new").exists() && !sibling(&target, ".previous").exists());
        assert_eq!(version_of(&target), "0.2.0 20261207000000");
    }

    /// Volumes without the exchange use two renames; a failed second rename puts the current app back.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_failed_swap_puts_the_current_app_back() {
        let (target, vol) = installed_and_volume("swap-rollback", (local::BUNDLE_ID, "0.2.0", "20261207000000"));
        let ops = FailOn(&[1, 3], Cell::new(0));
        let e = install_from_volume(&vol, &target, &fixture_manifest(), &ops).unwrap_err();
        assert!(e.contains("can't put the new app in place"), "{e}");
        assert_eq!(ops.1.get(), 4, "exchange (unsupported), aside, (fail), back");
        assert_untouched(&target);
        // The first rename failing touches nothing either.
        let ops = FailOn(&[1, 2], Cell::new(0));
        assert!(install_from_volume(&vol, &target, &fixture_manifest(), &ops).unwrap_err().contains("move the current app aside"));
        assert_untouched(&target);
        // And with both renames working, the fallback installs.
        install_from_volume(&vol, &target, &fixture_manifest(), &FailOn(&[1], Cell::new(0))).unwrap();
        assert_eq!(version_of(&target), "0.2.0 20261207000000");
        assert_eq!(version_of(&sibling(&target, ".previous")), "0.1.0 20261205120000");
    }

    /// A fake Windows or Linux packaged Tapedeck folder (`tapedeck-player(.exe)` + `resources/runtime-x86_64.*`).
    fn fake_package(dir: &Path, os: &str, version: &str, build: &str, marker: &[u8]) -> PathBuf {
        let app = dir.join("Tapedeck");
        fs::create_dir_all(app.join("resources")).unwrap();
        let exe = if os == "windows" { "tapedeck-player.exe" } else { "tapedeck-player" };
        fs::write(app.join(exe), marker).unwrap();
        let meta = serde_json::json!({
            "version": version, "build": build, "arch": "x86_64", "os": os, "python": "3.13.18", "yt_dlp": "2026.11.23"
        });
        fs::write(app.join("resources/runtime-x86_64.json"), meta.to_string()).unwrap();
        fs::write(app.join("resources/runtime-x86_64.tar.gz"), marker).unwrap();
        app
    }

    fn make_tar_gz(path: &Path, files: &[(&str, &[u8], u32)]) {
        let gz = flate2::write::GzEncoder::new(fs::File::create(path).unwrap(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        for (name, bytes, mode) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(bytes.len() as u64);
            h.set_mode(*mode);
            h.set_cksum();
            b.append_data(&mut h, name, *bytes).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap();
    }

    fn make_zip(path: &Path, files: &[(&str, &[u8])]) {
        let mut zw = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in files {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(bytes).unwrap();
        }
        zw.finish().unwrap();
    }

    #[test]
    fn linux_tar_gz_installs_swaps_and_rejects_bad_archives() {
        let d = tmp("linux-pkg");
        let target = fake_package(&d.join("install"), "linux", "0.1.0", "20261205120000", b"old-linux");
        let meta_new = serde_json::json!({"version": "0.2.0", "build": "20261207000000", "arch": "x86_64", "os": "linux"}).to_string();
        let good = d.join("good.tar.gz");
        make_tar_gz(
            &good,
            &[
                ("Tapedeck/tapedeck-player", b"new-linux", 0o755),
                ("Tapedeck/resources/runtime-x86_64.json", meta_new.as_bytes(), 0o644),
                ("Tapedeck/resources/runtime-x86_64.tar.gz", b"rt-new", 0o644),
            ],
        );

        // Wrong OS or wrong version in runtime json is rejected before touching target.
        let wrong_os = d.join("wrong-os.tar.gz");
        let meta_win = serde_json::json!({"version": "0.2.0", "build": "20261207000000", "arch": "x86_64", "os": "windows"}).to_string();
        make_tar_gz(
            &wrong_os,
            &[
                ("Tapedeck/tapedeck-player", b"x", 0o755),
                ("Tapedeck/resources/runtime-x86_64.json", meta_win.as_bytes(), 0o644),
                ("Tapedeck/resources/runtime-x86_64.tar.gz", b"x", 0o644),
            ],
        );
        assert!(install_from_archive(&wrong_os, &target, &fixture_manifest(), "linux", &RealOps).is_err());
        assert_eq!(fs::read(target.join("tapedeck-player")).unwrap(), b"old-linux");

        // Symlink inside tar.gz is rejected.
        let sym = d.join("sym.tar.gz");
        {
            let gz = flate2::write::GzEncoder::new(fs::File::create(&sym).unwrap(), flate2::Compression::fast());
            let mut b = tar::Builder::new(gz);
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            h.set_cksum();
            b.append_link(&mut h, "Tapedeck/evil", "/etc/passwd").unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        assert!(install_from_archive(&sym, &target, &fixture_manifest(), "linux", &RealOps).unwrap_err().contains("link"));

        // Path traversal / outside Tapedeck/ is rejected.
        assert!(safe_package_rel(Path::new("../outside")).is_err());
        assert!(safe_package_rel(Path::new("Tapedeck/../escape")).is_err());
        assert!(safe_package_rel(Path::new("OtherDir/tapedeck-player")).is_err());

        // Good archive swaps cleanly (two-rename path works on every OS).
        install_from_archive(&good, &target, &fixture_manifest(), "linux", &FailOn(&[1], Cell::new(0))).unwrap();
        assert_eq!(fs::read(target.join("tapedeck-player")).unwrap(), b"new-linux");
        #[cfg(unix)]
        {
            let mode = fs::metadata(target.join("tapedeck-player")).unwrap().permissions().mode();
            assert_ne!(mode & 0o111, 0, "extracted linux binary must stay executable");
        }
        assert_eq!(package_info(&target, "linux").unwrap().2, "0.2.0");
        assert_eq!(fs::read(sibling(&target, ".previous").join("tapedeck-player")).unwrap(), b"old-linux");
        cleanup_after_launch(&target, &d.join("no-cache"), SystemTime::now());
        assert!(!sibling(&target, ".previous").exists());
    }

    /// Real Linux `RealOps` path (exercises `renameat2(RENAME_EXCHANGE)` or fallback on the real kernel).
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_real_ops_swaps_and_sets_executable_bit() {
        let d = tmp("linux-real-ops");
        let target = fake_package(&d.join("install"), "linux", "0.1.0", "20261205120000", b"old-linux");
        let meta_new = serde_json::json!({"version": "0.2.0", "build": "20261207000000", "arch": "x86_64", "os": "linux"}).to_string();
        let good = d.join("good.tar.gz");
        make_tar_gz(
            &good,
            &[
                ("Tapedeck/tapedeck-player", b"new-linux", 0o644),
                ("Tapedeck/resources/runtime-x86_64.json", meta_new.as_bytes(), 0o644),
                ("Tapedeck/resources/runtime-x86_64.tar.gz", b"rt-new", 0o644),
            ],
        );
        install_from_archive(&good, &target, &fixture_manifest(), "linux", &RealOps).unwrap();
        assert_eq!(fs::read(target.join("tapedeck-player")).unwrap(), b"new-linux");
        let mode = fs::metadata(target.join("tapedeck-player")).unwrap().permissions().mode();
        assert_ne!(mode & 0o111, 0, "check_new_package enforces executable bit on linux");
        assert_eq!(fs::read(sibling(&target, ".previous").join("tapedeck-player")).unwrap(), b"old-linux");
        cleanup_after_launch(&target, &d.join("no-cache"), SystemTime::now());
        assert!(!sibling(&target, ".previous").exists());
    }

    #[test]
    fn windows_zip_installs_swaps_and_rolls_back_on_every_step() {
        let d = tmp("win-pkg");
        let target = fake_package(&d.join("install"), "windows", "0.1.0", "20261205120000", b"old-win");
        let meta_new = serde_json::json!({"version": "0.2.0", "build": "20261207000000", "arch": "x86_64", "os": "windows"}).to_string();
        let good = d.join("good.zip");
        make_zip(
            &good,
            &[
                ("Tapedeck/tapedeck-player.exe", b"new-win"),
                ("Tapedeck/resources/runtime-x86_64.json", meta_new.as_bytes()),
                ("Tapedeck/resources/runtime-x86_64.tar.gz", b"rt-new"),
            ],
        );

        // Path traversal, absolute paths, backslash traversal, and drive prefixes inside zip are rejected.
        for bad_entry in ["Tapedeck/../../escape.txt", "/etc/passwd", r"Tapedeck\..\escape.txt", "C:escape.txt"] {
            let evil = d.join("evil.zip");
            make_zip(&evil, &[(bad_entry, b"boom")]);
            assert!(
                install_from_archive(&evil, &target, &fixture_manifest(), "windows", &RealOps).is_err(),
                "must reject {bad_entry}"
            );
            assert_eq!(fs::read(target.join("tapedeck-player.exe")).unwrap(), b"old-win");
        }

        // Symlink inside zip is rejected.
        let sym_zip = d.join("sym.zip");
        {
            let mut zw = zip::ZipWriter::new(fs::File::create(&sym_zip).unwrap());
            zw.add_symlink("Tapedeck/evil", "/etc/passwd", zip::write::SimpleFileOptions::default()).unwrap();
            zw.finish().unwrap();
        }
        assert!(install_from_archive(&sym_zip, &target, &fixture_manifest(), "windows", &RealOps).unwrap_err().contains("link"));

        // Crash recovery restores missing resources or exe from `.previous`.
        let crash_dir = fake_package(&d.join("crash"), "windows", "0.1.0", "20261205120000", b"old-win");
        fs::rename(crash_dir.join("resources"), crash_dir.join("resources.previous")).unwrap();
        assert!(package_info(&crash_dir, "windows").is_none());
        recover_windows_swap(&crash_dir);
        assert_eq!(package_info(&crash_dir, "windows").unwrap().2, "0.1.0");
        fs::rename(crash_dir.join("tapedeck-player.exe"), crash_dir.join("tapedeck-player.exe.previous")).unwrap();
        recover_windows_swap(&crash_dir);
        assert_eq!(fs::read(crash_dir.join("tapedeck-player.exe")).unwrap(), b"old-win");

        // Failing any of the 5 renames in swap_windows rolls back cleanly so target stays at 0.1.0.
        for step in [1usize, 2, 3, 4, 5] {
            let ops = FailOn(match step { 1 => &[1], 2 => &[2], 3 => &[3], 4 => &[4], _ => &[5] }, Cell::new(0));
            let err = install_from_archive(&good, &target, &fixture_manifest(), "windows", &ops).unwrap_err();
            assert!(!err.contains("restore the current one"), "step {step} rollback must succeed: {err}");
            assert_eq!(fs::read(target.join("tapedeck-player.exe")).unwrap(), b"old-win", "step {step} exe restored");
            assert_eq!(package_info(&target, "windows").unwrap().2, "0.1.0", "step {step} resources restored");
            assert!(!sibling(&target, ".new").exists(), "step {step} staging cleaned");
            assert!(!target.join("tapedeck-player.exe.new").exists(), "step {step} new program cleaned");
        }

        // Good swap moves old exe + resources to .previous, installs new ones, and cleanup removes .previous.
        install_from_archive(&good, &target, &fixture_manifest(), "windows", &RealOps).unwrap();
        assert_eq!(fs::read(target.join("tapedeck-player.exe")).unwrap(), b"new-win");
        assert_eq!(package_info(&target, "windows").unwrap().2, "0.2.0");
        assert_eq!(fs::read(target.join("tapedeck-player.exe.previous")).unwrap(), b"old-win");
        assert!(target.join("resources.previous").is_dir());
        assert!(!sibling(&target, ".new").exists());
        // Left by an update that was interrupted.
        fs::write(target.join("tapedeck-player.exe.new"), b"new-win").unwrap();
        cleanup_after_launch(&target, &d.join("no-cache"), SystemTime::now());
        assert!(!target.join("tapedeck-player.exe.previous").exists());
        assert!(!target.join("tapedeck-player.exe.new").exists());
        assert!(!target.join("resources.previous").exists());
    }

    /// Windows Defender can hold the freshly unpacked program for a moment, and the person can close the app in that
    /// moment. The Start menu must still find a program: `recover_windows_swap` runs inside it, so it can't bring it back.
    #[test]
    fn closing_the_app_while_the_new_program_is_held_leaves_one_to_start() {
        /// The process ends at the first touch of the unpacked program.
        struct ClosedWhileHeld(PathBuf);
        impl Ops for ClosedWhileHeld {
            fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
                assert!(from != self.0, "the app was closed here");
                fs::rename(from, to)
            }
            fn exchange(&self, _: &Path, _: &Path) -> io::Result<()> {
                Err(io::ErrorKind::Unsupported.into())
            }
        }
        let d = tmp("win-closed-mid-swap");
        let target = fake_package(&d.join("install"), "windows", "0.1.0", "20261205120000", b"old-win");
        let new = fake_package(&d.join("unpacked"), "windows", "0.2.0", "20261207000000", b"new-win");
        let ops = ClosedWhileHeld(new.join("tapedeck-player.exe"));
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| swap_windows(&target, &new, &ops)));
        assert!(ended.is_err(), "the swap never touched the unpacked program");
        assert_eq!(fs::read(target.join("tapedeck-player.exe")).ok().as_deref(), Some(&b"old-win"[..]), "no program is left to start");
    }

    /// Real Windows OS proof: while `target\tapedeck-player.exe` is an actively executing image (cannot be deleted
    /// or its parent folder renamed), `install_from_archive` still swaps in the new binary and resources cleanly.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_swaps_an_actively_running_executable() {
        let d = tmp("win-live-exe");
        let target = fake_package(&d.join("install"), "windows", "0.1.0", "20261205120000", b"placeholder");
        let ping = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
            .join(r"System32\ping.exe");
        let cur_exe = target.join("tapedeck-player.exe");
        fs::copy(&ping, &cur_exe).unwrap();

        let mut running = Command::new(&cur_exe)
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn running copy of tapedeck-player.exe");
        std::thread::sleep(Duration::from_millis(200));
        // Prove the OS genuinely holds the executing image locked against deletion.
        assert!(fs::remove_file(&cur_exe).is_err(), "running exe should be locked on Windows");

        let meta_new = serde_json::json!({"version": "0.2.0", "build": "20261207000000", "arch": "x86_64", "os": "windows"}).to_string();
        let good = d.join("good.zip");
        make_zip(
            &good,
            &[
                ("Tapedeck/tapedeck-player.exe", b"new-win-binary"),
                ("Tapedeck/resources/runtime-x86_64.json", meta_new.as_bytes()),
                ("Tapedeck/resources/runtime-x86_64.tar.gz", b"rt-new"),
            ],
        );
        let swap_res = install_from_archive(&good, &target, &fixture_manifest(), "windows", &RealOps);
        let _ = running.kill();
        let _ = running.wait();
        swap_res.expect("swap_windows succeeds while the old exe is running");
        assert_eq!(fs::read(&cur_exe).unwrap(), b"new-win-binary");
        assert_eq!(package_info(&target, "windows").unwrap().2, "0.2.0");
        assert!(target.join("tapedeck-player.exe.previous").is_file());
        cleanup_after_launch(&target, &d.join("no-cache"), SystemTime::now());
        assert!(!target.join("tapedeck-player.exe.previous").exists());
        assert!(!target.join("resources.previous").exists());
    }

    /// An updater whose installed app is a path that doesn't exist (so nothing can be installed or relaunched).
    fn updater(name: &str, banner: Banner) -> Updater {
        Updater {
            url: "http://127.0.0.1:9/latest.json".into(),
            test_manifest: true,
            test_app: true,
            auto: false,
            quiet: true,
            cache: tmp(&format!("updater-{name}")),
            current: Some(Installed { path: "/nonexistent/Tapedeck.app".into(), version: "0.1.0".into(), build: "1".into() }),
            checking: false,
            manual_pending: false,
            launched: SystemTime::now(),
            banner,
            job: Arc::default(),
        }
    }

    /// Install pressed twice, Check pressed during a check or an install: the second press does nothing.
    #[test]
    fn repeated_presses_while_busy_do_nothing() {
        let mut u = updater("repeat-install", Banner::Working(fixture_manifest()));
        let job = Arc::clone(&u.job);
        let _ = u.update(Msg::Install);
        assert!(matches!(u.banner, Banner::Working(_)) && Arc::ptr_eq(&job, &u.job), "no second install");
        let _ = u.update(Msg::Check { manual: false });
        assert!(!u.checking, "no check during an install");
        let _ = u.update(Msg::Retry);
        assert!(matches!(u.banner, Banner::Working(_)), "Try Again only acts on a failed install");
        let mut u = updater("repeat-check", Banner::None);
        let _ = u.update(Msg::Check { manual: false });
        assert!(u.checking && !u.manual_pending);
        let _ = u.update(Msg::Check { manual: true });
        assert!(u.checking && u.manual_pending, "the menu click joins the running check and still gets its answer");
    }

    /// A check that answers after Install was pressed must not bring back the Install button.
    #[test]
    fn a_late_check_answer_keeps_the_install_banner() {
        let mut u = updater("late", Banner::Working(fixture_manifest()));
        u.checking = true;
        let _ = u.update(Msg::Checked { manual: false, result: Ok(fixture_manifest()) });
        assert!(matches!(u.banner, Banner::Working(_)));
        assert!(!u.checking);
        // Without an install under way, the same answer shows the update (this copy can't install: no app).
        let mut u = updater("late-none", Banner::None);
        let _ = u.update(Msg::Checked { manual: false, result: Ok(fixture_manifest()) });
        assert!(matches!(u.banner, Banner::Elsewhere(..)));
        assert!(last_check(&u.cache).is_some(), "an answer counts as today's check");
    }

    /// A launch check that fails stays quiet, starts nothing, and doesn't count: the hourly tick tries again.
    #[test]
    fn a_failed_check_is_quiet_and_retried_by_the_hourly_tick() {
        let mut u = updater("check-fail", Banner::None);
        let _ = u.update(Msg::Checked { manual: false, result: Err("the update server answered 503".into()) });
        assert!(matches!(u.banner, Banner::None) && !u.checking);
        assert!(last_check(&u.cache).is_none());
        assert!(due(last_check(&u.cache), SystemTime::now(), CHECK_EVERY));
    }

    /// The window's loop also starts the next song, so an answer from the menu must not hold it until OK.
    #[test]
    fn the_answer_to_check_for_updates_does_not_hold_the_player_up() {
        let current = Manifest { version: "0.1.0".into(), build: "1".into(), ..fixture_manifest() };
        for (banner, m) in [
            (Banner::None, Msg::Checked { manual: true, result: Ok(current) }),
            (Banner::None, Msg::Checked { manual: true, result: Err("the update server answered 503".into()) }),
            (Banner::Working(fixture_manifest()), Msg::Check { manual: true }),
        ] {
            let what = format!("{m:?}");
            assert!(updater("says", banner).update(m).units() > 0, "answered inside update(): {what}");
        }
    }

    /// A failed install says so in one sentence, keeps the release for Try Again, and a failed restore doesn't
    /// claim the app is unchanged.
    #[test]
    fn a_failed_install_offers_try_again() {
        let mut u = updater("install-fail", Banner::Working(fixture_manifest()));
        let _ = u.update(Msg::Installed(Err("the download stopped (timed out)".into())));
        let Banner::Failed(text, Some(m)) = &u.banner else { panic!("{:?}", u.banner) };
        assert_eq!(text, "The update didn't install: the download stopped (timed out). Tapedeck is unchanged.");
        assert_eq!(m, &fixture_manifest());
        // Try Again goes back through Install; this copy has no app to replace, so it ends on the release page.
        let _ = u.update(Msg::Retry);
        assert!(matches!(u.banner, Banner::Elsewhere(..)), "{:?}", u.banner);
        let t = failure_text("can't put the new app in place (x) or restore the current one (y); it is at /A.previous");
        assert!(!t.contains("unchanged") && t.contains("release page"), "{t}");
        // An install that worked but can't reopen the app says that, not "didn't install".
        let mut u = updater("reopen-fail", Banner::Working(fixture_manifest()));
        u.current = None;
        let _ = u.update(Msg::Installed(Ok(())));
        let Banner::Failed(text, None) = &u.banner else { panic!("{:?}", u.banner) };
        assert!(text.starts_with("The update is installed"), "{text}");
    }

    /// The cleanup removes what earlier runs left, never a download this run started.
    #[test]
    fn cleanup_keeps_this_runs_download() {
        let d = tmp("cleanup");
        let (app, cache) = (d.join("Tapedeck.app"), d.join("cache"));
        fs::create_dir_all(&cache).unwrap();
        let old = write(&cache, "Tapedeck-0.1.9-1.dmg", b"old");
        let launched = SystemTime::now() + Duration::from_secs(1);
        std::thread::sleep(Duration::from_millis(1100));
        let fresh = write(&cache, "Tapedeck-0.2.0-2.dmg.part", b"new");
        cleanup_after_launch(&app, &cache, launched);
        assert!(!old.exists(), "an earlier run's download goes");
        assert!(fresh.exists(), "this run's download stays");
    }

    /// A tool that never answers is stopped; the install reports it instead of hanging.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_hung_tool_is_stopped() {
        let t = std::time::Instant::now();
        let e = run_within(Command::new("/bin/sleep").arg("30"), "opening the disk image", Duration::from_millis(300)).unwrap_err();
        assert!(e.contains("no answer"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(5));
        let e = run_within(Command::new("/bin/sh").args(["-c", "echo first >&2; echo 'last line' >&2; exit 3"]), "x", TOOL_DEADLINE)
            .unwrap_err();
        assert_eq!(e, "x: last line");
        run_within(&mut Command::new("/usr/bin/true"), "x", TOOL_DEADLINE).unwrap();
    }

    #[cfg(target_os = "macos")]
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

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn writable_accepts_a_user_owned_package_folder() {
        let d = tmp("writable-pkg");
        let os = if cfg!(target_os = "windows") { "windows" } else { "linux" };
        let target = fake_package(&d, os, "0.1.0", "1", b"x");
        writable(&target).unwrap();
        assert!(writable(&d.join("missing/Tapedeck")).is_err());
    }

    /// CI only (`packaging/windows/installer-check.ps1`): the folder the Windows installer made is one this app
    /// recognises as its own package and may replace in place, so it updates itself there as from the zip.
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore]
    fn the_installed_app_can_update_itself() {
        let app = PathBuf::from(std::env::var("TAPEDECK_INSTALLED_APP").expect("TAPEDECK_INSTALLED_APP"));
        let found = installed(Some(app.clone())).expect("installed() reads the installer's folder");
        assert_eq!(found.version, env!("CARGO_PKG_VERSION"));
        writable(&app).expect("writable() accepts the installer's folder");
        eprintln!("updater: {} is version {} ({}) and replaceable", app.display(), found.version, found.build);
    }

    /// A launch checks if the last check is an hour old; an open app every six hours; a clock that went back
    /// still checks.
    #[test]
    fn launch_checks_hourly_and_an_open_app_every_six_hours() {
        let now = SystemTime::now();
        let ago = |mins: u64| Some(now - Duration::from_secs(mins * 60));
        assert!(due(None, now, LAUNCH_GAP));
        assert!(!due(ago(30), now, LAUNCH_GAP), "checked half an hour ago: the launch doesn't check");
        assert!(due(ago(61), now, LAUNCH_GAP), "an hour ago: the launch checks");
        assert!(!due(ago(5 * 60), now, CHECK_EVERY), "an open app waits six hours");
        assert!(due(ago(6 * 60), now, CHECK_EVERY));
        assert!(due(Some(now + Duration::from_secs(60)), now, CHECK_EVERY), "a clock that went back still checks");
    }

    /// Skip This Version keeps that release away from automatic checks for good; Remind Me Later for a day; a check
    /// from the menu always shows it; a newer release shows again.
    #[test]
    fn skip_and_remind_hold_back_only_automatic_prompts() {
        let (m, now) = (fixture_manifest(), SystemTime::now());
        let none = Choices::default();
        assert!(prompt_now(&m, false, &none, now));
        let skipped = Choices { skipped: Some((m.version.clone(), m.build.clone())), ..Default::default() };
        assert!(!prompt_now(&m, false, &skipped, now));
        assert!(!prompt_now(&m, false, &skipped, now + Duration::from_secs(365 * 24 * 3600)), "skipped for good");
        assert!(prompt_now(&m, true, &skipped, now), "the menu's check still shows it");
        let newer = Manifest { version: "0.2.1".into(), ..fixture_manifest() };
        assert!(prompt_now(&newer, false, &skipped, now), "a newer release shows again");
        let later = Choices { remind_after: Some(now + REMIND_AFTER), ..Default::default() };
        assert!(!prompt_now(&m, false, &later, now + Duration::from_secs(23 * 3600)));
        assert!(prompt_now(&m, false, &later, now + REMIND_AFTER), "a day later it shows again");
        assert!(prompt_now(&m, true, &later, now));
    }

    /// The buttons save the choice in the cache folder, and the next automatic check honours it.
    #[test]
    fn the_buttons_save_skip_and_remind() {
        let mut u = updater("skip", Banner::Ready(fixture_manifest()));
        let _ = u.update(Msg::Skip);
        assert!(matches!(u.banner, Banner::None));
        let saved = load_choices(&u.cache);
        assert_eq!(saved.skipped, Some(("0.2.0".to_owned(), "20261207000000".to_owned())));
        let _ = u.update(Msg::Checked { manual: false, result: Ok(fixture_manifest()) });
        assert!(matches!(u.banner, Banner::None), "an automatic check doesn't show the skipped release");
        let _ = u.update(Msg::Checked { manual: true, result: Ok(fixture_manifest()) });
        assert!(matches!(u.banner, Banner::Elsewhere(..)), "Check for Updates… does: {:?}", u.banner);

        let mut u = updater("remind", Banner::Ready(fixture_manifest()));
        let before = SystemTime::now();
        let _ = u.update(Msg::Later);
        assert!(matches!(u.banner, Banner::None));
        let until = load_choices(&u.cache).remind_after.expect("Remind Me Later is saved");
        assert!(until >= before + REMIND_AFTER - Duration::from_secs(1) && until <= SystemTime::now() + REMIND_AFTER);
        let _ = u.update(Msg::Checked { manual: false, result: Ok(fixture_manifest()) });
        assert!(matches!(u.banner, Banner::None), "an automatic check stays quiet for a day");

        // Skipped, then shown from the menu and put off with Remind Me Later: the skip goes, the reminder counts.
        let mut u = updater("skip-then-later", Banner::Ready(fixture_manifest()));
        let _ = u.update(Msg::Skip);
        let _ = u.update(Msg::Checked { manual: true, result: Ok(fixture_manifest()) });
        let _ = u.update(Msg::Later);
        let c = load_choices(&u.cache);
        assert_eq!(c.skipped, None, "Remind Me Later replaces the skip for that release");
        assert!(prompt_now(&fixture_manifest(), false, &c, SystemTime::now() + REMIND_AFTER), "a day later it reminds");

        // Close only closes a failure; Skip and Remind do nothing while an install runs.
        let mut u = updater("close", Banner::Working(fixture_manifest()));
        let _ = u.update(Msg::Skip);
        let _ = u.update(Msg::Later);
        let _ = u.update(Msg::Close);
        assert!(matches!(u.banner, Banner::Working(_)));
        assert_eq!(load_choices(&u.cache), Choices::default());
        let mut u = updater("close-failed", Banner::Failed("x".into(), None));
        let _ = u.update(Msg::Close);
        assert!(matches!(u.banner, Banner::None));
    }

    /// `notes` in latest.json is optional plain text: old manifests still parse, control characters go, long notes
    /// are cut, and Windows/Linux read their own notes or the top-level ones.
    #[test]
    fn release_notes_are_optional_plain_text() {
        let base = r#""version":"0.2.0","build":"1","url":"https://github.com/toolcallsdev/tapedeck/releases/download/v0.2.0/T.dmg","sha256":"0000000000000000000000000000000000000000000000000000000000000000","size":5,"signature":"s""#;
        let m = parse_manifest_for(&format!("{{{base}}}"), Some("macos"), false).unwrap();
        assert_eq!(m.notes, None, "a manifest without notes still works");
        let m = parse_manifest_for(&format!("{{{base},\"notes\":\"Faster start.\\r\\n- Fix\\tone\\u001b[31m\"}}"), Some("macos"), false).unwrap();
        assert_eq!(m.notes.as_deref(), Some("Faster start.\n- Fix one[31m"));
        let m = parse_manifest_for(&format!("{{{base},\"notes\":\"  \"}}"), Some("macos"), false).unwrap();
        assert_eq!(m.notes, None, "blank notes are none");
        let long = "é".repeat(MAX_NOTES + 50);
        let m = parse_manifest_for(&format!("{{{base},\"notes\":\"{long}\"}}"), Some("macos"), false).unwrap();
        let n = m.notes.unwrap();
        assert_eq!(n.chars().count(), MAX_NOTES + 1);
        assert!(n.ends_with('…'));
        // Blank lines around the notes don't count towards the limit.
        let exact = "a".repeat(MAX_NOTES);
        let m = parse_manifest_for(&format!("{{{base},\"notes\":\"\\n\\n   {exact}  \\n\"}}"), Some("macos"), false).unwrap();
        assert_eq!(m.notes.as_deref(), Some(exact.as_str()), "trimmed first, so nothing is cut");
        let plat = r#""build":"2","url":"https://github.com/toolcallsdev/tapedeck/releases/download/v0.2.0/T.zip","sha256":"0000000000000000000000000000000000000000000000000000000000000000","size":5,"signature":"s""#;
        let both = format!("{{{base},\"notes\":\"top\",\"platforms\":{{\"windows-x86_64\":{{{plat}}},\"linux-x86_64\":{{{plat},\"notes\":\"linux\"}}}}}}");
        assert_eq!(parse_manifest_for(&both, Some("windows-x86_64"), false).unwrap().notes.as_deref(), Some("top"));
        assert_eq!(parse_manifest_for(&both, Some("linux-x86_64"), false).unwrap().notes.as_deref(), Some("linux"));
    }

    /// Escape is Remind Me Later on an offer and Close on a failure; it can't stop an install.
    #[test]
    fn escape_puts_the_window_off_safely() {
        let mut u = updater("esc-offer", Banner::Ready(fixture_manifest()));
        assert!(u.showing());
        let _ = u.escape();
        assert!(!u.showing());
        assert!(load_choices(&u.cache).remind_after.is_some(), "Escape is Remind Me Later");
        let mut u = updater("esc-working", Banner::Working(fixture_manifest()));
        let _ = u.escape();
        assert!(matches!(u.banner, Banner::Working(_)), "an install keeps its window");
        let mut u = updater("esc-failed", Banner::Failed("x".into(), None));
        let _ = u.escape();
        assert!(!u.showing());
    }

    /// A damaged cache file (a number too large to be a time) reads as no value instead of crashing the launch, and
    /// a remind time far in the future (the clock went back) doesn't hold the window back.
    #[test]
    fn damaged_times_and_a_clock_that_went_back_are_harmless() {
        let d = tmp("damaged");
        let huge = format!("{}\n", u64::MAX);
        fs::write(d.join("last-check"), &huge).unwrap();
        fs::write(d.join("remind-after"), &huge).unwrap();
        assert_eq!(last_check(&d), None);
        assert_eq!(load_choices(&d).remind_after, None);
        assert!(due(last_check(&d), SystemTime::now(), LAUNCH_GAP), "an unreadable last check means check now");
        let (m, now) = (fixture_manifest(), SystemTime::now());
        let far = Choices { remind_after: Some(now + REMIND_AFTER * 30), ..Default::default() };
        assert!(prompt_now(&m, false, &far, now), "a month ahead: the clock went back, the reminder has run out");
        let day = Choices { remind_after: Some(now + REMIND_AFTER), ..Default::default() };
        assert!(!prompt_now(&m, false, &day, now), "exactly a day ahead is a real Remind Me Later");
    }

    #[test]
    fn download_progress_reads_in_megabytes() {
        assert_eq!(progress_line(34_000_000, 160_000_000), "34 of 160 MB");
        assert_eq!(progress_line(0, 160_400_000), "0 of 160 MB");
        assert_eq!(progress_line(999_999_999, 160_000_000), "160 of 160 MB", "never more than the whole");
    }
}
