//! The OS hands URLs to a single player. Queue cold-start events before iced subscribes.
use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::Mutex,
    time::Duration,
};
use tapedeck_core::backrooms::DeepLink;

type Sender = UnboundedSender<Option<DeepLink>>;
static EVENTS: Mutex<Option<UnboundedReceiver<Option<DeepLink>>>> = Mutex::new(None);

pub fn links() -> iced::Subscription<Option<DeepLink>> {
    iced::Subscription::run(|| EVENTS.lock().unwrap().take().unwrap_or_else(|| unbounded().1))
}

pub fn start(args: &[String]) -> io::Result<bool> {
    let (tx, rx) = unbounded();
    let raw = args.iter().find(|s| s.starts_with("tapedeck://")).map_or("", String::as_str);
    if !primary(&crate::local::paths(&crate::local::home()).support, raw, tx.clone())? {
        return Ok(false);
    }
    *EVENTS.lock().unwrap() = Some(rx);
    if let Some(link) = DeepLink::parse(raw) {
        let _ = tx.unbounded_send(Some(link));
    }
    #[cfg(target_os = "macos")]
    apple::install(tx);
    #[cfg(not(target_os = "macos"))]
    if register().is_err() {
        eprintln!("Could not register the tapedeck URL handler");
    }
    Ok(true)
}

fn random() -> io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    #[cfg(unix)]
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptGenRandom(handle: *mut std::ffi::c_void, buf: *mut u8, len: u32, flags: u32) -> i32;
        }
        // BCRYPT_USE_SYSTEM_PREFERRED_RNG, writing exactly the buffer length.
        if unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), 32, 2) } != 0 {
            return Err(io::Error::other("system randomness unavailable"));
        }
    }
    Ok(bytes)
}

// The lock lasts exactly as long as the listener. The owner-only rendezvous file holds
// only an ephemeral port and random key. Authenticate the listener before sending any URL.
fn primary(dir: &Path, raw: &str, tx: Sender) -> io::Result<bool> {
    fs::create_dir_all(dir)?;
    let lock = fs::File::options().read(true).write(true).create(true).truncate(false).open(dir.join("player.lock"))?;
    let endpoint = dir.join("player.ipc");
    match lock.try_lock() {
        Ok(()) => (),
        Err(fs::TryLockError::Error(e)) => return Err(e),
        Err(fs::TryLockError::WouldBlock) => {
            // The first launch may still be binding the port.
            for _ in 0..20 {
                if forward(&endpoint, raw).is_ok() {
                    return Ok(false);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            return Err(io::Error::other("The running player is unavailable"));
        }
    }
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let key = random()?;
    let mut file = fs::File::options();
    file.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
    let port = listener.local_addr()?.port().to_be_bytes();
    // Without it (a full disk) only links from a second launch can't get here: no reason not to open.
    if let Err(e) = file.open(endpoint).and_then(|mut f| f.write_all(&port).and_then(|()| f.write_all(&key))) {
        eprintln!("tapedeck:// links can't reach this player: {e}");
    }
    std::thread::spawn(move || {
        let _lock = lock;
        for mut socket in listener.incoming().flatten() {
            if let Ok(raw) = receive(&mut socket, &key) {
                if raw.is_empty() {
                    let _ = tx.unbounded_send(None);
                } else if let Some(link) = DeepLink::parse(&raw) {
                    let _ = tx.unbounded_send(Some(link));
                }
            }
        }
    });
    Ok(true)
}

fn receive(socket: &mut TcpStream, key: &[u8; 32]) -> io::Result<String> {
    socket.set_read_timeout(Some(Duration::from_secs(1)))?;
    let mut challenge = [0; 32];
    socket.read_exact(&mut challenge)?;
    socket.write_all(&Sha256::new().chain_update(key).chain_update(challenge).finalize())?;
    let mut proof = [0; 32];
    socket.read_exact(&mut proof)?;
    if proof != *key {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut raw = String::new();
    socket.take(4097).read_to_string(&mut raw)?;
    Ok(raw)
}

fn forward(endpoint: &Path, raw: &str) -> io::Result<()> {
    let mut info = [0; 34];
    fs::File::open(endpoint)?.read_exact(&mut info)?;
    let port = u16::from_be_bytes([info[0], info[1]]);
    let key = &info[2..];
    let mut socket = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))?;
    socket.set_read_timeout(Some(Duration::from_secs(1)))?;
    let challenge = random()?;
    socket.write_all(&challenge)?;
    let mut proof = [0; 32];
    socket.read_exact(&mut proof)?;
    if proof[..] != Sha256::new().chain_update(key).chain_update(challenge).finalize()[..] {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    socket.write_all(key)?;
    socket.write_all(raw.as_bytes())
}

#[cfg(target_os = "macos")]
mod apple {
    use super::*;
    use foundation_03::NSString;
    use objc2_06::{
        class, msg_send,
        rc::Retained,
        runtime::{AnyObject, ClassBuilder, Sel},
        sel,
    };
    static SENDER: std::sync::OnceLock<Sender> = std::sync::OnceLock::new();

    extern "C-unwind" fn open(_: &AnyObject, _: Sel, event: &AnyObject, _: *mut AnyObject) {
        // kAEGetURL carries an Apple event descriptor in keyDirectObject.
        unsafe {
            let desc: Option<Retained<AnyObject>> = msg_send![event, paramDescriptorForKeyword: u32::from_be_bytes(*b"----")];
            let Some(desc) = desc else { return };
            let value: Option<Retained<NSString>> = msg_send![&*desc, stringValue];
            if let Some(link) = value.and_then(|s| DeepLink::parse(&s.to_string()))
                && let Some(tx) = SENDER.get()
            {
                let _ = tx.unbounded_send(Some(link));
            }
        }
    }

    #[test]
    fn apple_event_extracts_the_direct_object_url() {
        let (tx, mut rx) = unbounded();
        SENDER.set(tx).unwrap();
        // Exercise Foundation's real Apple event descriptors without installing
        // the app or claiming the user's URL scheme.
        unsafe {
            let value = NSString::from_str("tapedeck://play/dQw4w9WgXcQ?t=42");
            let desc: Retained<AnyObject> = msg_send![class!(NSAppleEventDescriptor), descriptorWithString: &*value];
            let gurl = u32::from_be_bytes(*b"GURL");
            let event: Retained<AnyObject> = msg_send![class!(NSAppleEventDescriptor),
                appleEventWithEventClass: gurl, eventID: gurl, targetDescriptor: std::ptr::null::<AnyObject>(),
                returnID: -1i16, transactionID: 0i32];
            let _: () = msg_send![&*event, setParamDescriptor: &*desc, forKeyword: u32::from_be_bytes(*b"----")];
            open(&event, sel!(handleURL:withReplyEvent:), &event, std::ptr::null_mut());
        }
        assert!(matches!(rx.try_recv(), Ok(Some(DeepLink::Play { seconds: 42, .. }))));
    }

    pub(super) fn install(tx: Sender) {
        let _ = SENDER.set(tx);
        let mut class = ClassBuilder::new(c"TapedeckURLHandler", class!(NSObject)).unwrap();
        let selector = sel!(handleURL:withReplyEvent:);
        let gurl = u32::from_be_bytes(*b"GURL");
        // Registered once on the main thread, independently of winit's NSApplicationDelegate.
        unsafe {
            class.add_method(selector, open as extern "C-unwind" fn(_, _, _, _));
            let handler: Retained<AnyObject> = msg_send![class.register(), new];
            let manager: Retained<AnyObject> = msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
            let _: () = msg_send![&*manager, setEventHandler: &*handler, andSelector: selector, forEventClass: gurl, andEventID: gurl];
            std::mem::forget(handler); // process lifetime
        }
    }
}

/// The `tapedeck://` handler under HKEY_CURRENT_USER as (subkey, value name, data); an empty name is the key's
/// default value. `packaging/windows/Tapedeck.iss` writes the same values, so its uninstaller removes them.
#[cfg_attr(not(windows), allow(dead_code))]
fn handler_values(command: &str) -> [(&'static str, &'static str, String); 3] {
    [
        (r"Software\Classes\tapedeck", "", "URL:Tapedeck".into()),
        (r"Software\Classes\tapedeck", "URL Protocol", String::new()),
        (r"Software\Classes\tapedeck\shell\open\command", "", command.into()),
    ]
}

/// Written with the registry API at every start: three `reg.exe` runs here held the window back.
#[cfg(windows)]
fn register() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    for (key, name, value) in handler_values(&format!("\"{}\" --url \"%1\"", exe.display())) {
        set_user_value(key, name, &value)?;
    }
    if let Some(folder) = exe.parent() {
        show_version(APPS_ENTRY, folder);
    }
    Ok(())
}

/// What Setup wrote for Settings > Apps: `AppId` in `packaging/windows/Tapedeck.iss`, then `_is1`.
#[cfg_attr(not(windows), allow(dead_code))]
const APPS_ENTRY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{CAB939F6-30EE-4A73-9F7F-AA549F269A08}_is1";

/// Setup writes the version in Settings > Apps once and an update doesn't run Setup, so the app writes its own at every
/// start. Only when Setup installed this very folder: an unzipped copy has no entry and leaves the installed one's alone.
#[cfg(windows)]
fn show_version(entry: &str, folder: &Path) {
    let installed = read_user_value(entry, "InstallLocation").and_then(|at| fs::canonicalize(at).ok());
    if installed.is_some() && installed == fs::canonicalize(folder).ok() {
        let _ = set_user_value(entry, "DisplayVersion", env!("CARGO_PKG_VERSION"));
    }
}

/// One REG_SZ value under HKEY_CURRENT_USER, creating the key when missing.
#[cfg(windows)]
fn set_user_value(subkey: &str, name: &str, value: &str) -> io::Result<()> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, name, data) = (wide(subkey), wide(name), wide(value));
    // SAFETY: three NUL-terminated UTF-16 strings that outlive the call; the length counts `data`'s bytes.
    let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) };
    if r == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(r as i32)) }
}

/// One REG_SZ value under HKEY_CURRENT_USER.
#[cfg(windows)]
fn read_user_value(subkey: &str, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, name) = (wide(subkey), wide(name));
    let mut buf = vec![0u16; 4096];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: NUL-terminated names; `buf` holds `len` bytes and Windows writes at most that many.
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
    (r == 0).then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
}

#[cfg(target_os = "linux")]
fn register() -> io::Result<()> {
    let home = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| crate::local::home().join(".local/share"));
    let dir = home.join("applications");
    fs::create_dir_all(&dir)?;
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .filter(|p| !p.contains(['\n', '\r']))
        .ok_or(io::ErrorKind::InvalidInput)?
        .replace('\\', "\\\\\\\\")
        .replace('"', "\\\\\"")
        .replace('$', "\\\\$")
        .replace('`', "\\\\`")
        .replace('%', "%%");
    let name = "tapedeck-player.desktop";
    fs::write(
        dir.join(name),
        format!(
            "[Desktop Entry]\nType=Application\nName=Tapedeck\nExec=\"{exe}\" %u\nMimeType=x-scheme-handler/tapedeck;\nNoDisplay=true\n"
        ),
    )?;
    if !std::process::Command::new("xdg-mime").args(["default", name, "x-scheme-handler/tapedeck"]).status()?.success() {
        return Err(io::Error::other("URL registration failed"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::StreamExt;

    #[test]
    fn second_launch_routes_into_the_first_process() {
        let dir = std::env::temp_dir().join(format!("tapedeck-ipc-{}", std::process::id()));
        let (tx, mut rx) = unbounded();
        assert!(primary(&dir, "", tx.clone()).unwrap());
        assert!(!primary(&dir, "tapedeck://play/dQw4w9WgXcQ?t=42", tx).unwrap());
        assert!(matches!(iced::futures::executor::block_on(rx.next()), Some(Some(DeepLink::Play { seconds: 42, .. }))));
    }

    /// `player.ipc` only hands a second launch's link to the first one: on a full disk, where it can't be written, the app
    /// still opens. (A folder in its place makes the same open fail.)
    #[test]
    fn the_app_opens_when_the_file_for_links_cannot_be_written() {
        let dir = std::env::temp_dir().join(format!("tapedeck-ipc-full-{}", std::process::id()));
        fs::create_dir_all(dir.join("player.ipc")).unwrap();
        let (tx, _rx) = unbounded();
        let first = primary(&dir, "", tx);
        assert!(matches!(first, Ok(true)), "the only player running did not open: {first:?}");
    }

    /// CI only (it writes this user's tapedeck:// handler): what registering the handler costs each start.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn url_registration_timing() {
        assert_eq!(std::env::var("CI").as_deref(), Ok("true"), "this changes the real user's link handler: CI only");
        for run in ["first", "again"] {
            let t0 = std::time::Instant::now();
            register().unwrap();
            eprintln!("startup: tapedeck:// registration ({run}): {:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
        }
        let want = format!("\"{}\" --url \"%1\"", std::env::current_exe().unwrap().display());
        assert_eq!(read_user_value(r"Software\Classes\tapedeck\shell\open\command", "").as_deref(), Some(want.as_str()));
        assert_eq!(read_user_value(r"Software\Classes\tapedeck", "URL Protocol").as_deref(), Some(""));
    }

    /// A value written with the registry API reads back unchanged, accents and quotes included (under a throwaway key).
    #[cfg(windows)]
    #[test]
    fn registry_values_are_written_as_given() {
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
        let key = format!(r"Software\TapedeckTest-{}", std::process::id());
        let value = r#""C:\Users\José Smith\AppData\Local\Programs\Tapedeck\tapedeck-player.exe" --url "%1""#;
        set_user_value(&format!(r"{key}\shell\open\command"), "", value).unwrap();
        set_user_value(&key, "URL Protocol", "").unwrap();
        let got = (read_user_value(&format!(r"{key}\shell\open\command"), ""), read_user_value(&key, "URL Protocol"));
        let wide: Vec<u16> = key.encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated key name under HKEY_CURRENT_USER that this test made.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide.as_ptr()) };
        assert_eq!(got, (Some(value.to_owned()), Some(String::new())));
    }

    /// An update doesn't run Setup, so the updated app puts its version in Settings > Apps itself (under a throwaway key).
    #[cfg(windows)]
    #[test]
    fn settings_shows_the_version_an_update_put_in_place() {
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
        let entry = format!(r"Software\TapedeckTest-apps-{}", std::process::id());
        let dir = std::env::temp_dir().join(format!("tapedeck-apps-{}", std::process::id()));
        let (installed, unzipped) = (dir.join("Installed"), dir.join("unzipped"));
        fs::create_dir_all(&installed).unwrap();
        fs::create_dir_all(&unzipped).unwrap();
        show_version(&entry, &unzipped);
        let without_setup = read_user_value(&entry, "DisplayVersion");
        // What Setup wrote: its folder, with a backslash at the end.
        set_user_value(&entry, "InstallLocation", &format!("{}\\", installed.display()).to_lowercase()).unwrap();
        set_user_value(&entry, "DisplayVersion", "0.5.2").unwrap();
        show_version(&entry, &unzipped);
        let from_another_copy = read_user_value(&entry, "DisplayVersion");
        show_version(&entry, &installed);
        let updated = read_user_value(&entry, "DisplayVersion");
        let wide: Vec<u16> = entry.encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated key name under HKEY_CURRENT_USER that this test made.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide.as_ptr()) };
        assert_eq!(without_setup, None, "a copy Setup didn't install gets no entry");
        assert_eq!(from_another_copy.as_deref(), Some("0.5.2"), "another copy leaves the installed one's entry alone");
        assert_eq!(updated.as_deref(), Some(env!("CARGO_PKG_VERSION")));
    }

    /// The installer writes the handler the app writes (so the uninstaller removes it).
    #[test]
    fn the_installer_registers_the_same_link_handler() {
        let iss = include_str!("../../packaging/windows/Tapedeck.iss").replace("\r\n", "\n");
        for (key, name, value) in handler_values("CMD") {
            let data = if value == "CMD" { r#""""{app}\tapedeck-player.exe"" --url ""%1""""#.to_owned() } else { format!("\"{value}\"") };
            let line = format!(r#"Subkey: "{key}"; ValueType: string; ValueName: "{name}"; ValueData: {data}"#);
            assert!(iss.contains(&line), "Tapedeck.iss lacks: {line}");
        }
        let id = APPS_ENTRY.rsplit('\\').next().and_then(|e| e.strip_suffix("_is1")).unwrap();
        assert!(iss.lines().any(|l| l == format!("AppId={{{id}")), "AppId matches the entry in Settings > Apps");
    }
}
