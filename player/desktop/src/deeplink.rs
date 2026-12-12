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
    let mut f = file.open(endpoint)?;
    f.write_all(&listener.local_addr()?.port().to_be_bytes())?;
    f.write_all(&key)?;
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

#[cfg(windows)]
fn register() -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe()?;
    let root = r"HKCU\Software\Classes\tapedeck";
    let command = format!(r"{root}\shell\open\command");
    let run = |args: &[&str]| -> io::Result<()> {
        if std::process::Command::new("reg.exe").args(args).creation_flags(0x08000000).status()?.success() {
            Ok(())
        } else {
            Err(io::Error::other("URL registration failed"))
        }
    };
    run(&["add", root, "/ve", "/d", "URL:Tapedeck", "/f"])?;
    run(&["add", root, "/v", "URL Protocol", "/d", "", "/f"])?;
    run(&["add", &command, "/ve", "/d", &format!("\"{}\" --url \"%1\"", exe.display()), "/f"])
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
    }
}
