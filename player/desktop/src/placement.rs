//! Where this copy of Tapedeck runs from, and moving it to Applications (macOS).
//!
//! Tapedeck is ad-hoc signed, not notarized, so macOS stops the first launch of a downloaded copy ("Tapedeck" Not
//! Opened) until the person picks Open Anyway in System Settings. macOS keeps that approval on the copy itself, so it
//! can't stick to a copy that isn't on a writable disk:
//! - run straight from the opened disk image, every new mount of the image (after a restart, or a Dock item that
//!   re-opens the image) is a fresh quarantined copy, and macOS asks again;
//! - run from Downloads without moving it, macOS runs it from a random read-only folder (App Translocation).
//!
//! This module offers to move such a copy to /Applications (or ~/Applications when /Applications isn't writable),
//! takes the quarantine off the copy, reopens it from there and ejects the disk image. A copy that is already
//! installed has its quarantine taken off at launch, so once the person has opened it macOS doesn't assess it again.
//! On Windows and Linux every copy is `Place::Unbundled` and nothing here shows.
//!
//! Env (dev harness only): `TAPEDECK_PLACE=dmg|translocated` shows the prompt for a made-up place (Move then fails,
//! since nothing is there).
use crate::dialog;
use iced::widget::column;
use iced::{Element, Task};
use std::path::{Path, PathBuf};
use tapedeck_ui::theme as th;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Place {
    /// Not a Tapedeck.app: a dev build, Windows, Linux.
    Unbundled,
    /// Installed where the person can write (the quarantine comes off at launch).
    Installed(PathBuf),
    /// A read-only folder that is neither a disk image nor translocation (such as another user's folder).
    ReadOnly(PathBuf),
    /// App Translocation: `original` is where the person put it, when macOS says.
    Translocated { app: PathBuf, original: Option<PathBuf> },
    /// On a read-only volume under /Volumes; `image` when it is an attached disk image (ejected after a move).
    Volume { app: PathBuf, mount: PathBuf, image: bool },
}

impl Place {
    pub fn offers_move(&self) -> bool {
        matches!(self, Place::Translocated { .. } | Place::Volume { .. })
    }
}

/// What `here()` reads about the bundle, for `classify`. For a translocated app, `mount`, `read_only` and `image`
/// describe where the original is (macOS also translocates an app opened straight from a quarantined disk image).
#[derive(Debug, Clone, Default)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct Facts {
    /// macOS runs the bundle through App Translocation.
    pub translocated: bool,
    /// Mount point of the volume holding the bundle.
    pub mount: PathBuf,
    pub read_only: bool,
    /// This user can replace the bundle where it is (`update::writable`).
    pub writable: bool,
    /// `mount` is Tapedeck's own disk image, attached by `hdiutil` (see `ours`): only that one is ejected.
    pub image: bool,
    pub original: Option<PathBuf>,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn classify(app: &Path, f: Facts) -> Place {
    let app = app.to_path_buf();
    if f.translocated {
        // Opened from the disk image: it is the disk-image case (that sentence, and the image ejects after a move).
        if let Some(o) = &f.original
            && f.read_only
            && f.mount.parent() == Some(Path::new("/Volumes"))
        {
            return Place::Volume { app: o.clone(), mount: f.mount, image: f.image };
        }
        return Place::Translocated { app, original: f.original };
    }
    if f.read_only && f.mount.parent() == Some(Path::new("/Volumes")) {
        return Place::Volume { app, mount: f.mount, image: f.image };
    }
    if f.writable { Place::Installed(app) } else { Place::ReadOnly(app) }
}

/// Mount points of attached disk images, from `hdiutil info` (lines `/dev/disk4s1<TAB>Apple_HFS<TAB>/Volumes/X`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn image_mounts(hdiutil_info: &str) -> Vec<PathBuf> {
    hdiutil_info
        .lines()
        .filter(|l| l.starts_with("/dev/"))
        .filter_map(|l| l.split('\t').skip(1).map(str::trim).find(|f| f.starts_with('/')))
        .map(PathBuf::from)
        .collect()
}

/// One top-level item of a volume: its name, and whether it is a folder or a symlink (not followed).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub link: bool,
}

/// A volume laid out like build-dmg.sh's: `app` (a folder named Tapedeck.app) at its top, the Applications link
/// beside it, and nothing else but hidden files (`.DS_Store`, `.fseventsd`…). `top` is `None` when the volume
/// couldn't be read in full: then it is not ours. Any other disk image that holds a Tapedeck.app (an archive of the
/// person's own, one without the Applications link) is never ejected.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn ours(app: &Path, mount: &Path, top: Option<&[Entry]>) -> bool {
    let Some(top) = top else { return false };
    let has = |name: &str, dir: bool, link: bool| top.iter().any(|e| e.name == name && e.dir == dir && e.link == link);
    app.parent() == Some(mount)
        && app.file_name().is_some_and(|n| n == "Tapedeck.app")
        && has("Tapedeck.app", true, false)
        && has("Applications", false, true)
        && top.iter().all(|e| e.name == "Tapedeck.app" || e.name == "Applications" || e.name.starts_with('.'))
}

/// Where a move puts Tapedeck: /Applications when this user can write there, otherwise ~/Applications.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn destination(system_writable: bool, home: &Path) -> PathBuf {
    if system_writable { PathBuf::from("/Applications") } else { home.join("Applications") }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use crate::{local, update};
    use std::cmp::Ordering as Cmp;
    use std::fs;
    use std::io;
    use std::process::{Command, Stdio};

    const APP_NAME: &str = "Tapedeck.app";

    /// The Tapedeck.app this binary runs from, if it is one.
    fn own_bundle() -> Option<PathBuf> {
        let app = std::env::current_exe().ok()?.parent()?.parent()?.parent()?.to_path_buf();
        let (id, _, _) = update::bundle_info(&app)?;
        (id == local::BUNDLE_ID).then_some(app)
    }

    fn c_path(p: &Path) -> Option<std::ffi::CString> {
        std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()
    }

    /// The mount point of the volume holding `p`, and whether it is mounted read-only.
    pub fn mount_of(p: &Path) -> Option<(PathBuf, bool)> {
        use std::os::unix::ffi::OsStrExt;
        let c = c_path(p)?;
        // SAFETY: statfs fills the zeroed struct for a valid NUL-terminated path; nothing is kept.
        let mut s: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
            return None;
        }
        // SAFETY: the kernel NUL-terminates f_mntonname within its 1024 bytes.
        let name = unsafe { std::ffi::CStr::from_ptr(s.f_mntonname.as_ptr()) };
        Some((PathBuf::from(std::ffi::OsStr::from_bytes(name.to_bytes())), s.f_flags & libc::MNT_RDONLY as u32 != 0))
    }

    fn attached_images() -> Vec<PathBuf> {
        Command::new("/usr/bin/hdiutil")
            .arg("info")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| image_mounts(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default()
    }

    pub fn here() -> Place {
        let Some(app) = own_bundle() else { return Place::Unbundled };
        // macOS's own answer; the folder name when it can't give one.
        let translocated = translocate::is_translocated(&app).unwrap_or_else(|| app.to_string_lossy().contains("/AppTranslocation/"));
        let original = if translocated { translocate::original(&app) } else { None };
        // A translocated app is judged by where its original is (a disk image, Downloads…).
        let at = original.clone().unwrap_or_else(|| app.clone());
        let (mount, read_only) = mount_of(&at).unwrap_or_default();
        // Any error reading the volume (the list or one item) leaves it unverified: never ejected. Only a read-only
        // volume can be a disk image, so a normal launch from /Applications never lists the Data volume.
        let top: Option<Vec<Entry>> = read_only.then(|| fs::read_dir(&mount).ok()).flatten().and_then(|rd| {
            rd.map(|e| {
                let e = e.ok()?;
                let t = e.file_type().ok()?;
                Some(Entry { name: e.file_name().to_string_lossy().into_owned(), dir: t.is_dir(), link: t.is_symlink() })
            })
            .collect()
        });
        let image = read_only && ours(&at, &mount, top.as_deref()) && attached_images().contains(&mount);
        let facts = Facts { translocated, writable: update::writable(&app).is_ok(), image, original, mount, read_only };
        classify(&app, facts)
    }

    /// Take `com.apple.quarantine` off an installed bundle, only when some file in it has one. Returns whether it
    /// did. The person already got past Gatekeeper to run this copy; without this macOS can ask again.
    pub fn strip_installed(app: &Path) -> bool {
        if !local::quarantined_anywhere(app) {
            return false;
        }
        local::strip_quarantine(app);
        !local::quarantined_anywhere(app)
    }

    /// Copy `src` (a Tapedeck.app) to `<dir>/Tapedeck.app`: first to `Tapedeck.app.new` beside it, quarantine off,
    /// checked, then swapped in with the updater's swap (an older copy is kept as `.previous`, which the moved app
    /// trashes after launch). A newer Tapedeck already there is kept and opened instead. Any error leaves `dir` as
    /// it was.
    pub fn install_copy(src: &Path, dir: &Path, ops: &dyn update::Ops) -> Result<PathBuf, String> {
        let (_, sv, sb) = update::bundle_info(src).ok_or("this copy of Tapedeck has no readable Info.plist")?;
        fs::create_dir_all(dir).map_err(|e| format!("can't make {} ({e})", dir.display()))?;
        let dest = dir.join(APP_NAME);
        let meta = fs::symlink_metadata(&dest);
        if meta.as_ref().is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{} is a link to somewhere else, and Tapedeck won't replace a link", dest.display()));
        }
        let exists = meta.is_ok();
        if exists {
            match update::bundle_info(&dest) {
                Some((id, _, _)) if id != local::BUNDLE_ID => {
                    return Err(format!("{} holds another app named {APP_NAME}", dir.display()));
                }
                Some((_, v, b)) if update::compare((&v, &b), (&sv, &sb)) == Cmp::Greater => return Ok(dest),
                Some(_) => update::writable(&dest)?,
                None => return Err(format!("{} is in the way", dest.display())),
            }
        }
        let new = update::sibling(&dest, ".new");
        local::to_trash(&new).map_err(|e| format!("can't clear an old {}: {e}", new.display()))?;
        let r = update::run(Command::new("/usr/bin/ditto").arg(src).arg(&new), "copying Tapedeck")
            .and_then(|()| {
                local::strip_quarantine(&new);
                match update::bundle_info(&new) {
                    Some((id, v, b)) if id == local::BUNDLE_ID && (v.as_str(), b.as_str()) == (sv.as_str(), sb.as_str()) => Ok(()),
                    _ => Err("the copy doesn't read back as this Tapedeck".to_owned()),
                }
            })
            .and_then(|()| update::run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&new), "the copy's code signature"))
            .and_then(|()| {
                if exists {
                    update::swap(&dest, &new, ops)
                } else {
                    rename_excl(&new, &dest).map_err(|e| match e.kind() {
                        io::ErrorKind::AlreadyExists => format!("something appeared at {} meanwhile; nothing was replaced", dest.display()),
                        _ => format!("can't put Tapedeck in {} ({e})", dir.display()),
                    })
                }
            });
        if r.is_err() {
            let _ = fs::remove_dir_all(&new);
        }
        r.map(|()| dest)
    }

    /// Rename `from` to `to` only if nothing is at `to` (`renamex_np` with `RENAME_EXCL`), so a folder made there
    /// meanwhile is never silently replaced.
    pub fn rename_excl(from: &Path, to: &Path) -> io::Result<()> {
        rename_excl_with(from, to, |a, b| {
            // SAFETY: two valid NUL-terminated paths; the call only reads them.
            if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
        })
    }

    /// `rename_excl` with the exclusive rename passed in (tests inject a volume that can't do it). A volume without
    /// `RENAME_EXCL` (ExFAT, SMB or NFS home folders) answers ENOTSUP, ENOSYS or EINVAL, as `update::swap`'s
    /// exchange does: then whatever is at `to` is refused, and a plain rename does the rest (a folder rename can't
    /// replace a file, a link or a folder with something in it).
    pub fn rename_excl_with(
        from: &Path,
        to: &Path,
        excl: impl FnOnce(&std::ffi::CStr, &std::ffi::CStr) -> io::Result<()>,
    ) -> io::Result<()> {
        let (Some(a), Some(b)) = (c_path(from), c_path(to)) else { return Err(io::ErrorKind::InvalidInput.into()) };
        match excl(&a, &b) {
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::ENOSYS | libc::EINVAL)) || e.kind() == io::ErrorKind::Unsupported => {
                // Only "nothing there" goes ahead; anything else (it exists, or it can't be checked) stops here.
                match fs::symlink_metadata(to) {
                    Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
                    Err(e) => Err(e),
                }
            }
            r => r,
        }
    }

    /// Move this copy: where it goes, then the copy (see `install_copy`).
    pub fn move_to_applications(place: &Place) -> Result<PathBuf, String> {
        let src = match place {
            // The original is the same files the translocated copy shows; copy from it when macOS names it.
            Place::Translocated { original: Some(o), .. } if o.is_dir() => o.clone(),
            Place::Translocated { app, .. } | Place::Volume { app, .. } => app.clone(),
            _ => return Err("this copy is already installed".into()),
        };
        let system = Path::new("/Applications");
        let ok = c_path(system).is_some_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0);
        install_copy(&src, &destination(ok, &local::home()), &update::RealOps)
    }

    /// After this process exits: open `app`, then eject `image` (the disk image it came from), best effort.
    pub fn reopen_after_exit(app: &Path, image: Option<&Path>) -> io::Result<()> {
        let eject = image.map(|p| p.as_os_str().to_owned()).unwrap_or_default();
        Command::new("/bin/sh")
            .arg("-c")
            .arg(concat!(
                "while /bin/kill -0 \"$1\" 2>/dev/null; do /bin/sleep 0.2; done; /usr/bin/open \"$2\"; ",
                "[ -n \"$3\" ] || exit 0; for i in 1 2 3 4 5; do /usr/bin/hdiutil detach -quiet \"$3\" && exit 0; /bin/sleep 1; done",
            ))
            .arg("sh")
            .arg(std::process::id().to_string())
            .arg(app)
            .arg(eject)
            // Not the app's own folder: a helper sitting on the disk image would keep it busy and stop the eject.
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
    }

    /// App Translocation through Security.framework's `SecTranslocate*` calls. They are exported (listed in the SDK's
    /// Security.tbd) but have no public header, so they're looked up at run time: on a macOS without them the
    /// original is simply unknown and the move copies from the translocated folder (the same files).
    /// Signatures from Apple's open-source Security (libsecurity_translocate/lib/SecTranslocate.h, macOS 10.12+).
    pub mod translocate {
        use std::ffi::{CStr, OsStr, c_void};
        use std::os::unix::ffi::OsStrExt;
        use std::path::{Path, PathBuf};
        use std::ptr::{null, null_mut};

        type CfUrl = *const c_void;
        #[link(name = "CoreFoundation", kind = "framework")]
        unsafe extern "C" {
            fn CFURLCreateFromFileSystemRepresentation(alloc: *const c_void, buf: *const u8, len: isize, is_dir: u8) -> CfUrl;
            fn CFURLGetFileSystemRepresentation(url: CfUrl, resolve: u8, buf: *mut u8, max: isize) -> u8;
            fn CFRelease(cf: *const c_void);
        }
        /// `Boolean SecTranslocateIsTranslocatedURL(CFURLRef path, bool *isTranslocated, CFErrorRef *error)`
        /// C `bool` is one byte; it is read as a `u8` so no value macOS writes can be an invalid Rust `bool`.
        type IsTranslocated = unsafe extern "C" fn(CfUrl, *mut u8, *mut *const c_void) -> u8;
        /// `CFURLRef SecTranslocateCreateOriginalPathForURL(CFURLRef translocatedPath, CFErrorRef *error)`
        type OriginalPath = unsafe extern "C" fn(CfUrl, *mut *const c_void) -> CfUrl;

        /// Security.framework, opened once (the handle is kept as an address: a raw pointer isn't `Sync`).
        static SECURITY: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

        fn sym(name: &CStr) -> *mut c_void {
            let h = *SECURITY.get_or_init(|| {
                // SAFETY: dlopen with a NUL-terminated path; the handle is never closed (the framework stays loaded).
                unsafe { libc::dlopen(c"/System/Library/Frameworks/Security.framework/Security".as_ptr(), libc::RTLD_LAZY) as usize }
            });
            if h == 0 {
                return null_mut();
            }
            // SAFETY: a live handle and a NUL-terminated symbol name.
            unsafe { libc::dlsym(h as *mut c_void, name.as_ptr()) }
        }

        fn with_url<T>(p: &Path, f: impl FnOnce(CfUrl) -> Option<T>) -> Option<T> {
            let b = p.as_os_str().as_encoded_bytes();
            // SAFETY: a byte buffer and its length; the URL is released below.
            let url = unsafe { CFURLCreateFromFileSystemRepresentation(null(), b.as_ptr(), b.len() as isize, 1) };
            if url.is_null() {
                return None;
            }
            let r = f(url);
            // SAFETY: created above (a Create call), released once.
            unsafe { CFRelease(url) };
            r
        }

        /// Whether macOS says `p` is translocated; `None` when it can't say.
        pub fn is_translocated(p: &Path) -> Option<bool> {
            let f = sym(c"SecTranslocateIsTranslocatedURL");
            if f.is_null() {
                return None;
            }
            // SAFETY: the exported function has this signature (see the module comment).
            let f: IsTranslocated = unsafe { std::mem::transmute(f) };
            with_url(p, |url| {
                let mut yes: u8 = 0;
                // SAFETY: a live URL, a valid out-pointer, and no error out-parameter.
                (unsafe { f(url, &mut yes, null_mut()) } != 0).then_some(yes != 0)
            })
        }

        /// Where the person put a translocated app, or `None`.
        pub fn original(p: &Path) -> Option<PathBuf> {
            if is_translocated(p) != Some(true) {
                return None;
            }
            let f = sym(c"SecTranslocateCreateOriginalPathForURL");
            if f.is_null() {
                return None;
            }
            // SAFETY: the exported function has this signature (see the module comment).
            let f: OriginalPath = unsafe { std::mem::transmute(f) };
            with_url(p, |url| {
                // SAFETY: a live URL and no error out-parameter; the result is a Create'd URL released below.
                let o = unsafe { f(url, null_mut()) };
                if o.is_null() {
                    return None;
                }
                let mut buf = vec![0u8; 4096];
                // SAFETY: the buffer and its length; `o` released once.
                let ok = unsafe { CFURLGetFileSystemRepresentation(o, 1, buf.as_mut_ptr(), buf.len() as isize) } != 0;
                unsafe { CFRelease(o) };
                let s = CStr::from_bytes_until_nul(&buf).ok().filter(|_| ok)?;
                Some(PathBuf::from(OsStr::from_bytes(s.to_bytes())))
            })
        }
    }
}

// ---------------------------------------------------------------- the prompt

const ASK: &str = "Move Tapedeck to your Applications folder?";
const MOVE: &str = "Move to Applications";
const NOT_NOW: &str = "Not Now";
const WHY: &str = "In Applications, macOS remembers that you allowed Tapedeck, so it opens without asking after a restart, and Tapedeck can update itself.";

#[derive(Debug, Clone)]
pub enum Msg {
    /// Boot: where this copy runs from (and, when installed, its quarantine already taken off).
    Found(Place),
    Move,
    NotNow,
    Moved(Result<PathBuf, String>),
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Card {
    Hidden,
    Ask,
    Moving,
    Failed(String),
}

pub struct Mover {
    place: Place,
    card: Card,
}

impl Mover {
    pub fn boot() -> (Self, Task<Msg>) {
        let m = Mover { place: Place::Unbundled, card: Card::Hidden };
        let fake = std::env::var("TAPEDECK_PLACE").ok();
        let fake = match fake.as_deref() {
            Some("dmg") => Some(Place::Volume { app: "/Volumes/Tapedeck/Tapedeck.app".into(), mount: "/Volumes/Tapedeck".into(), image: true }),
            Some("translocated") => Some(Place::Translocated { app: "/private/var/folders/x/AppTranslocation/ABC/d/Tapedeck.app".into(), original: None }),
            _ => None,
        };
        if let Some(p) = fake {
            return (m, Task::done(Msg::Found(p)));
        }
        (m, crate::setup::blocking(find).map(|p| Msg::Found(p.unwrap_or(Place::Unbundled))))
    }

    pub fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Found(place) => {
                if place.offers_move() {
                    self.card = Card::Ask;
                }
                self.place = place;
                Task::none()
            }
            Msg::Move if self.card == Card::Ask => {
                self.card = Card::Moving;
                let place = self.place.clone();
                crate::setup::blocking(move || move_to_applications(&place))
                    .map(|r| Msg::Moved(r.unwrap_or_else(|| Err("the move stopped unexpectedly".into()))))
            }
            Msg::Moved(Ok(dest)) => {
                let image = match &self.place {
                    Place::Volume { mount, image: true, .. } => Some(mount.clone()),
                    _ => None,
                };
                match reopen_after_exit(&dest, image.as_deref()) {
                    Ok(()) => {
                        eprintln!("placement: moved to {}; reopening it", dest.display());
                        iced::exit()
                    }
                    Err(e) => {
                        let dir = dest.parent().unwrap_or(Path::new("/Applications")).display().to_string();
                        self.card = Card::Failed(format!(
                            "Tapedeck is in {dir} now, but couldn't reopen from there ({e}). Quit Tapedeck and open it from {dir}."
                        ));
                        Task::none()
                    }
                }
            }
            Msg::Moved(Err(e)) => {
                eprintln!("placement: move failed: {e}");
                self.card = Card::Failed(format!(
                    "Tapedeck couldn't move itself: {e}. It keeps running from here; you can drag it to Applications in Finder."
                ));
                Task::none()
            }
            Msg::NotNow if self.card == Card::Ask => {
                self.card = Card::Hidden;
                Task::none()
            }
            Msg::Close if matches!(self.card, Card::Failed(_)) => {
                self.card = Card::Hidden;
                Task::none()
            }
            Msg::Move | Msg::NotNow | Msg::Close => Task::none(),
        }
    }

    /// The move card is up.
    pub fn showing(&self) -> bool {
        self.card != Card::Hidden
    }

    /// Escape: Not Now on the question, Close on a failure, nothing while the move runs.
    pub fn escape(&mut self) -> Task<Msg> {
        match self.card {
            Card::Ask => self.update(Msg::NotNow),
            Card::Failed(_) => self.update(Msg::Close),
            Card::Moving | Card::Hidden => Task::none(),
        }
    }

    pub fn view(&self) -> Option<Element<'_, Msg>> {
        let line = match &self.place {
            Place::Volume { .. } => "Tapedeck is running from its disk image.",
            _ => "macOS is running Tapedeck from a temporary read-only copy.",
        };
        let (body, actions): (Element<'_, Msg>, Option<Element<'_, Msg>>) = match &self.card {
            Card::Hidden => return None,
            Card::Ask => (
                dialog::heading(ASK, line).push(dialog::t(WHY, th::BODY_SM, th::TEXT_2)).into(),
                Some(dialog::buttons(vec![], vec![dialog::button_(NOT_NOW, false, Some(Msg::NotNow)), dialog::button_(MOVE, true, Some(Msg::Move))])),
            ),
            Card::Moving => (dialog::heading("Moving Tapedeck to Applications…", "It reopens from there in a moment.").into(), None),
            Card::Failed(e) => (
                column![dialog::t("Tapedeck stayed where it is", th::SECTION, th::TEXT), dialog::t(e.as_str(), th::BODY_SM, th::TEXT_2)]
                    .spacing(th::S6)
                    .into(),
                Some(dialog::buttons(vec![], vec![dialog::button_("Close", true, Some(Msg::Close))])),
            ),
        };
        Some(dialog::modal(body, actions))
    }
}

/// Where this copy runs from; an installed copy loses its quarantine on the way.
fn find() -> Place {
    let p = here();
    #[cfg(target_os = "macos")]
    if let Place::Installed(app) = &p
        && mac::strip_installed(app)
    {
        eprintln!("placement: took the download quarantine off {}", app.display());
    }
    p
}

#[cfg(target_os = "macos")]
use mac::{here, move_to_applications, reopen_after_exit};

#[cfg(not(target_os = "macos"))]
fn here() -> Place {
    Place::Unbundled
}

#[cfg(not(target_os = "macos"))]
fn move_to_applications(_: &Place) -> Result<PathBuf, String> {
    Err("only macOS moves apps to Applications".into())
}

#[cfg(not(target_os = "macos"))]
fn reopen_after_exit(_: &Path, _: Option<&Path>) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(mount: &str, read_only: bool, writable: bool) -> Facts {
        Facts { translocated: false, mount: mount.into(), read_only, writable, image: true, original: None }
    }

    #[test]
    fn places_are_told_apart_by_path_and_volume() {
        let app = Path::new("/Applications/Tapedeck.app");
        // /Applications sits on the writable Data volume (statfs names /System/Volumes/Data).
        assert_eq!(classify(app, facts("/System/Volumes/Data", false, true)), Place::Installed(app.into()));
        assert_eq!(classify(app, facts("/System/Volumes/Data", false, false)), Place::ReadOnly(app.into()));
        let dmg = Path::new("/Volumes/Tapedeck/Tapedeck.app");
        let p = classify(dmg, facts("/Volumes/Tapedeck", true, false));
        assert_eq!(p, Place::Volume { app: dmg.into(), mount: "/Volumes/Tapedeck".into(), image: true });
        assert!(p.offers_move());
        // A writable external drive is a normal install; the read-only system volume is not a disk image.
        let usb = Path::new("/Volumes/1tb HD/Apps/Tapedeck.app");
        assert_eq!(classify(usb, facts("/Volumes/1tb HD", false, true)), Place::Installed(usb.into()));
        assert!(!classify(Path::new("/Tapedeck.app"), facts("/", true, false)).offers_move());
        let tr = Path::new("/private/var/folders/x/T/AppTranslocation/ABC-1/d/Tapedeck.app");
        let orig = Some(PathBuf::from("/Users/jane/Downloads/Tapedeck.app"));
        let p = classify(tr, Facts { translocated: true, original: orig.clone(), ..facts("/private/var/folders/x/T/AppTranslocation/ABC-1", true, false) });
        assert_eq!(p, Place::Translocated { app: tr.into(), original: orig });
        assert!(p.offers_move());
        // Opened from the quarantined disk image, macOS translocates too: that is still the disk-image case, so the
        // copy comes from the image, the image ejects, and the prompt says "disk image".
        let from_dmg = Facts { translocated: true, original: Some(dmg.into()), ..facts("/Volumes/Tapedeck", true, false) };
        assert_eq!(classify(tr, from_dmg), Place::Volume { app: dmg.into(), mount: "/Volumes/Tapedeck".into(), image: true });
        // macOS couldn't name the original: plain translocation.
        let unknown = classify(tr, Facts { translocated: true, ..facts("/Volumes/Tapedeck", true, false) });
        assert_eq!(unknown, Place::Translocated { app: tr.into(), original: None });
        assert!(!Place::Unbundled.offers_move() && !Place::Installed(app.into()).offers_move());
    }

    /// Only Tapedeck's own disk image is ejected: the app at its top, beside the Applications link and hidden files.
    #[test]
    fn only_our_own_disk_image_counts_as_ours() {
        let (app, mount) = (Path::new("/Volumes/Tapedeck/Tapedeck.app"), Path::new("/Volumes/Tapedeck"));
        // (name, folder, link)
        let top = |items: &[(&str, bool, bool)]| {
            items.iter().map(|(n, dir, link)| Entry { name: n.to_string(), dir: *dir, link: *link }).collect::<Vec<_>>()
        };
        let app_dir = ("Tapedeck.app", true, false);
        let apps_link = ("Applications", false, true);
        let layout = top(&[app_dir, apps_link, (".DS_Store", false, false), (".fseventsd", true, false)]);
        assert!(ours(app, mount, Some(layout.as_slice())));
        assert!(!ours(app, mount, None), "a volume that couldn't be read in full is not ours");
        assert!(!ours(app, mount, Some(&[][..])), "an empty listing is not ours");
        assert!(!ours(app, mount, Some(&top(&[app_dir])[..])), "a person's own image without the Applications link");
        assert!(!ours(app, mount, Some(&top(&[app_dir, apps_link, ("Photos 2019", true, false)])[..])), "someone's archive");
        assert!(!ours(app, mount, Some(&top(&[app_dir, ("Applications", true, false)])[..])), "a real Applications folder");
        assert!(!ours(app, mount, Some(&top(&[("Tapedeck.app", false, true), apps_link])[..])), "Tapedeck.app as a link");
        let deep = Path::new("/Volumes/Backup/Apps/Tapedeck.app");
        assert!(!ours(deep, Path::new("/Volumes/Backup"), Some(&top(&[("Apps", true, false), apps_link])[..])), "not at the top");
    }

    #[test]
    fn disk_image_mounts_come_from_hdiutil_info() {
        let info = "framework       : 683\n================================================\nimage-path      : /Users/j/Downloads/Tapedeck-0.4.0-1.dmg\n/dev/disk15\tGUID_partition_scheme\t\n/dev/disk15s1\tApple_HFS\t/Volumes/Tapedeck\n/dev/disk16\tGUID_partition_scheme\t\n/dev/disk16s1\t41504653-0000-11AA-AA11-00306543ECAC\t/Volumes/Tapedeck 1\n";
        assert_eq!(image_mounts(info), vec![PathBuf::from("/Volumes/Tapedeck"), PathBuf::from("/Volumes/Tapedeck 1")]);
        assert!(image_mounts("images : 0\n").is_empty());
    }

    #[test]
    fn a_move_goes_to_applications_or_the_home_applications_folder() {
        let home = Path::new("/Users/jane");
        assert_eq!(destination(true, home), PathBuf::from("/Applications"));
        assert_eq!(destination(false, home), PathBuf::from("/Users/jane/Applications"));
    }

    /// The prompt shows only for a disk image or translocation; Not Now hides it; a failed move says why and keeps
    /// running.
    #[test]
    fn the_prompt_shows_only_where_a_move_helps() {
        let mut m = Mover { place: Place::Unbundled, card: Card::Hidden };
        let _ = m.update(Msg::Found(Place::Installed("/Applications/Tapedeck.app".into())));
        assert!(m.view().is_none());
        let _ = m.update(Msg::Move);
        assert_eq!(m.card, Card::Hidden, "Move does nothing without the prompt");
        let _ = m.update(Msg::Found(Place::Volume { app: "/Volumes/T/Tapedeck.app".into(), mount: "/Volumes/T".into(), image: true }));
        assert_eq!(m.card, Card::Ask);
        let _ = m.update(Msg::NotNow);
        assert_eq!(m.card, Card::Hidden);
        m.card = Card::Moving;
        let _ = m.update(Msg::Moved(Err("can't make /Applications (denied)".into())));
        let Card::Failed(e) = &m.card else { panic!("{:?}", m.card) };
        assert!(e.contains("denied") && e.contains("keeps running from here"), "{e}");
        let _ = m.update(Msg::Close);
        assert_eq!(m.card, Card::Hidden);
        // Escape: Not Now on the question, nothing while moving, Close on a failure.
        m.card = Card::Ask;
        assert!(m.showing());
        let _ = m.escape();
        assert_eq!(m.card, Card::Hidden);
        m.card = Card::Moving;
        let _ = m.escape();
        assert_eq!(m.card, Card::Moving, "the move can't be stopped half way");
        m.card = Card::Failed("x".into());
        let _ = m.escape();
        assert!(!m.showing());
    }

    #[cfg(target_os = "macos")]
    mod mac_fs {
        use super::super::mac::*;
        use super::super::*;
        use crate::{local, update};
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        fn tmp(name: &str) -> PathBuf {
            let d = std::env::temp_dir().join(format!("tapedeck-placement-test-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            d
        }

        /// A fake Tapedeck.app, ad-hoc signed like build-dmg.sh does.
        fn fake_app(dir: &Path, id: &str, version: &str, build: &str) -> PathBuf {
            let app = dir.join("Tapedeck.app");
            fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            let plist = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n<key>CFBundleIdentifier</key><string>{id}</string>\n<key>CFBundleExecutable</key><string>tapedeck-player</string>\n<key>CFBundlePackageType</key><string>APPL</string>\n<key>CFBundleShortVersionString</key><string>{version}</string>\n<key>CFBundleVersion</key><string>{build}</string>\n</dict></plist>\n"
            );
            fs::write(app.join("Contents/Info.plist"), plist).unwrap();
            let exe = app.join("Contents/MacOS/tapedeck-player");
            fs::write(&exe, format!("#!/bin/sh\necho {version}\n")).unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            let ok = Command::new("/usr/bin/codesign").args(["--force", "--sign", "-", "--identifier", id]).arg(&app).output().unwrap();
            assert!(ok.status.success(), "codesign: {}", String::from_utf8_lossy(&ok.stderr));
            app
        }

        fn quarantine(p: &Path) {
            let st = Command::new("/usr/bin/xattr").args(["-w", "com.apple.quarantine", "0083;674d1c2a;Safari;"]).arg(p).status().unwrap();
            assert!(st.success());
        }

        fn has_q(p: &Path) -> bool {
            Command::new("/usr/bin/xattr").args(["-p", "com.apple.quarantine"]).arg(p).output().unwrap().status.success()
        }

        fn version_of(app: &Path) -> String {
            update::bundle_info(app).map(|(_, v, b)| format!("{v} {b}")).unwrap_or_default()
        }

        /// A quarantined copy is copied to the Applications folder without its quarantine, still signed; an older
        /// Tapedeck there is replaced (kept as .previous); a newer one is kept.
        #[test]
        fn a_quarantined_copy_moves_in_without_its_quarantine() {
            let d = tmp("move");
            let (vol, apps) = (d.join("volume"), d.join("Applications"));
            fs::create_dir_all(&vol).unwrap();
            let src = fake_app(&vol, local::BUNDLE_ID, "0.5.0", "2");
            quarantine(&src);
            quarantine(&src.join("Contents/MacOS/tapedeck-player"));
            // Nothing there yet: the folder is made and the copy lands.
            let dest = install_copy(&src, &apps, &update::RealOps).unwrap();
            assert_eq!(dest, apps.join("Tapedeck.app"));
            assert_eq!(version_of(&dest), "0.5.0 2");
            assert!(!local::quarantined_anywhere(&dest), "the copy has no quarantine");
            assert!(has_q(&src), "the original is left alone");
            assert!(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&dest).status().unwrap().success());
            assert!(!apps.join("Tapedeck.app.new").exists());
            // An older Tapedeck is replaced and kept as .previous.
            let old = tmp("move-old");
            let src2 = fake_app(&old, local::BUNDLE_ID, "0.6.0", "3");
            install_copy(&src2, &apps, &update::RealOps).unwrap();
            assert_eq!(version_of(&dest), "0.6.0 3");
            assert_eq!(version_of(&apps.join("Tapedeck.app.previous")), "0.5.0 2");
            // A newer Tapedeck stays; the move opens it.
            assert_eq!(install_copy(&src, &apps, &update::RealOps).unwrap(), dest);
            assert_eq!(version_of(&dest), "0.6.0 3");
        }

        #[test]
        fn another_app_in_the_way_is_left_alone() {
            let d = tmp("move-other");
            let (vol, apps) = (d.join("volume"), d.join("Applications"));
            fs::create_dir_all(&vol).unwrap();
            fs::create_dir_all(&apps).unwrap();
            let src = fake_app(&vol, local::BUNDLE_ID, "0.5.0", "2");
            fake_app(&apps, "com.example.other", "9.0.0", "1");
            let e = install_copy(&src, &apps, &update::RealOps).unwrap_err();
            assert!(e.contains("another app"), "{e}");
            assert_eq!(update::bundle_info(&apps.join("Tapedeck.app")).unwrap().0, "com.example.other");
            // A read-only Applications folder: the move fails and says so; nothing is left behind.
            let ro = d.join("ro");
            fs::create_dir_all(&ro).unwrap();
            fs::set_permissions(&ro, fs::Permissions::from_mode(0o555)).unwrap();
            let r = install_copy(&src, &ro, &update::RealOps);
            fs::set_permissions(&ro, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(r.is_err());
            assert!(fs::read_dir(&ro).unwrap().next().is_none());
        }

        /// A link at the destination is refused (the folder it points to stays as it was); the last step never
        /// replaces something that appeared at the destination meanwhile.
        #[test]
        fn a_linked_or_newly_appeared_destination_is_left_alone() {
            let d = tmp("move-link");
            let (vol, apps, elsewhere) = (d.join("volume"), d.join("Applications"), d.join("elsewhere"));
            fs::create_dir_all(&vol).unwrap();
            fs::create_dir_all(&apps).unwrap();
            fs::create_dir_all(&elsewhere).unwrap();
            let src = fake_app(&vol, local::BUNDLE_ID, "0.5.0", "2");
            let target = fake_app(&elsewhere, local::BUNDLE_ID, "0.4.0", "1");
            std::os::unix::fs::symlink(&target, apps.join("Tapedeck.app")).unwrap();
            let e = install_copy(&src, &apps, &update::RealOps).unwrap_err();
            assert!(e.contains("link"), "{e}");
            assert!(fs::symlink_metadata(apps.join("Tapedeck.app")).unwrap().file_type().is_symlink(), "the link stays");
            assert_eq!(version_of(&target), "0.4.0 1", "what it points to stays");
            assert!(!apps.join("Tapedeck.app.new").exists());
            // rename_excl refuses to replace a folder that is there, and keeps both.
            let (a, b) = (d.join("a"), d.join("b"));
            fs::create_dir_all(&a).unwrap();
            fs::create_dir_all(&b).unwrap();
            assert_eq!(rename_excl(&a, &b).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
            assert!(a.is_dir() && b.is_dir());
            rename_excl(&a, &d.join("c")).unwrap();
            assert!(!a.exists() && d.join("c").is_dir());
            // A volume without RENAME_EXCL (ENOTSUP): something already there is still refused, else a plain rename.
            let unsupported = |_: &std::ffi::CStr, _: &std::ffi::CStr| -> std::io::Result<()> { Err(std::io::Error::from_raw_os_error(libc::ENOTSUP)) };
            let (c, e) = (d.join("c"), d.join("e"));
            assert_eq!(rename_excl_with(&c, &b, unsupported).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
            assert!(c.is_dir() && b.is_dir(), "both stay");
            // A destination that can't be checked (its folder is a file) is an error, not a go-ahead.
            let file = d.join("a-file");
            fs::write(&file, b"x").unwrap();
            let err = rename_excl_with(&c, &file.join("x"), unsupported).unwrap_err();
            assert_eq!(err.raw_os_error(), Some(libc::ENOTDIR), "{err}");
            assert!(c.is_dir());
            rename_excl_with(&c, &e, unsupported).unwrap();
            assert!(!c.exists() && e.is_dir(), "the fallback renames");
            let other = |_: &std::ffi::CStr, _: &std::ffi::CStr| -> std::io::Result<()> { Err(std::io::Error::from_raw_os_error(libc::EACCES)) };
            assert_eq!(rename_excl_with(&e, &d.join("f"), other).unwrap_err().raw_os_error(), Some(libc::EACCES), "other errors pass through");
            assert!(e.is_dir());
        }

        /// An installed copy loses its quarantine at launch (every file, only when there is one).
        #[test]
        fn an_installed_copy_loses_its_quarantine() {
            let d = tmp("strip");
            let app = fake_app(&d, local::BUNDLE_ID, "0.5.0", "2");
            assert!(!strip_installed(&app), "nothing to do without a quarantine");
            quarantine(&app);
            quarantine(&app.join("Contents/Info.plist"));
            assert!(strip_installed(&app));
            assert!(!has_q(&app) && !has_q(&app.join("Contents/Info.plist")));
            assert!(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&app).status().unwrap().success());
        }

        /// statfs names the volume and its read-only flag; Security.framework answers for a plain folder.
        #[test]
        fn this_mac_answers_the_volume_and_translocation_questions() {
            let d = tmp("probe");
            let (mount, ro) = mount_of(&d).unwrap();
            assert!(!ro, "the temp folder is writable");
            assert!(mount.is_dir(), "{} on {}", d.display(), mount.display());
            // /Applications is firmlinked to the writable Data volume: never a read-only volume under /Volumes.
            let (apps, apps_ro) = mount_of(Path::new("/Applications")).unwrap();
            assert!(!apps_ro && apps.parent() != Some(Path::new("/Volumes")), "/Applications on {}", apps.display());
            assert_eq!(translocate::is_translocated(&d), Some(false));
            assert_eq!(translocate::original(&d), None);
        }
    }
}
