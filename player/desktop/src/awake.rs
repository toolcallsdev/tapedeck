//! "Keep my music on": while this Mac serves music, it doesn't fall asleep on its own.
//!
//! An IOKit power assertion of type `PreventUserIdleSystemSleep` (IOKit/pwr_mgt/IOPMLib.h): "will prevent the
//! system from sleeping due to a period of idle user activity … The display may dim and idle sleep … The system may
//! still sleep for lid close, Apple menu, low battery, or other sleep reasons." The system (and its network) stays
//! up with the display off, on power or on battery. It needs no entitlement ("No special privileges are necessary"),
//! and it belongs to this process: turning the setting off releases it, and so does quitting (or a crash).
//!
//! What software can't change (lid, battery, the Energy/Battery settings) becomes guidance for this Mac: `steps`.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The name `pmset -g assertions` and Activity Monitor show next to Tapedeck's PID.
pub const ASSERTION_NAME: &str = "Tapedeck is playing music to your other devices";

pub const WHY: &str = "Tapedeck plays from your own computer instead of a company's servers. That's why there are no ads, no account, and nobody selling your listening. The cost is that this Mac needs to stay on while you listen elsewhere.";
pub const KEEP_ON: &str = "Keep my music on";
pub const KEEP_ON_SUB: &str =
    "While Tapedeck is open, this Mac won't fall asleep on its own, so phones keep playing. The screen can still turn off.";

/// The person's answer, `<Application Support>/Tapedeck/keep-awake`: `on` or `off`. `None`: not asked yet.
fn choice_file(support: &Path) -> PathBuf {
    support.join("keep-awake")
}

pub fn read_choice(support: &Path) -> Option<bool> {
    match std::fs::read_to_string(choice_file(support)).ok()?.trim() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

pub fn save_choice(support: &Path, on: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(support)?;
    std::fs::write(choice_file(support), if on { "on\n" } else { "off\n" })
}

/// Hold the assertion only when the person said yes, this Mac runs the server, and the server answers.
pub fn want(keep_on: Option<bool>, local: bool, serving: bool) -> bool {
    keep_on == Some(true) && local && serving
}

/// Laptop or desktop, and whether it runs on battery right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Power {
    pub laptop: bool,
    pub on_battery: bool,
}

/// `pmset -g ps`: "Now drawing from 'AC Power'" or "'Battery Power'"; a laptop also lists "-InternalBattery-0".
pub fn parse_pmset_ps(out: &str) -> Power {
    Power { laptop: out.contains("InternalBattery"), on_battery: out.contains("'Battery Power'") }
}

/// Reads the power source (read-only `pmset -g ps`). Blocking: call it off the UI thread.
pub fn power() -> Power {
    std::process::Command::new("/usr/bin/pmset")
        .args(["-g", "ps"])
        .output()
        .map(|o| parse_pmset_ps(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    KeepOpen,
    Lid,
    PlugIn,
    Setting,
    Wake,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub kind: StepKind,
    pub title: &'static str,
    pub body: &'static str,
}

const KEEP_OPEN: Step = Step {
    kind: StepKind::KeepOpen,
    title: "Leave Tapedeck open",
    body: "Tapedeck keeps this Mac awake only while the app is open. Hide it with ⌘H instead of quitting.",
};
const LID: Step = Step {
    kind: StepKind::Lid,
    title: "Keep the lid open",
    body: "Closing the lid puts a MacBook to sleep, and no app can stop that. To close it anyway, connect power, an external display, and a keyboard or mouse first.",
};
const PLUG_IN: Step = Step {
    kind: StepKind::PlugIn,
    title: "Plug in for long listening",
    body: "This Mac is on battery. It stays awake for your music, but macOS still puts it to sleep when the battery runs low.",
};
const LAPTOP_SETTING: Step = Step {
    kind: StepKind::Setting,
    title: "For when Tapedeck is closed",
    body: "In Battery settings, click Options, then turn on “Prevent automatic sleeping on power adapter when the display is off”.",
};
const DESKTOP_SETTING: Step = Step {
    kind: StepKind::Setting,
    title: "For when Tapedeck is closed",
    body: "In Energy settings, turn on “Prevent automatic sleeping when the display is off”.",
};
const WAKE: Step = Step {
    kind: StepKind::Wake,
    title: "Optional: Wake for network access",
    body: "Also in Energy settings. It lets a sleeping Mac take some network traffic, so it can sometimes wake when a phone asks for music. Whether it works depends on your network.",
};

/// The steps that apply to this Mac, most useful first.
pub fn steps(p: Power) -> Vec<Step> {
    let mut out = vec![KEEP_OPEN];
    if p.laptop {
        out.push(LID);
        if p.on_battery {
            out.push(PLUG_IN);
        }
        out.push(LAPTOP_SETTING);
    } else {
        out.push(DESKTOP_SETTING);
        out.push(WAKE);
    }
    out
}

/// The settings pane is "Battery" on a laptop and "Energy" on a desktop (one pane, `com.apple.Battery-Settings.extension`).
pub fn settings_button(p: Power) -> &'static str {
    if p.laptop { "Open Battery Settings" } else { "Open Energy Settings" }
}

/// Opens that pane in System Settings. Only opens it: Tapedeck never changes a power setting itself.
pub fn open_settings() {
    let _ = std::process::Command::new("/usr/bin/open").arg("x-apple.systempreferences:com.apple.Battery-Settings.extension").spawn();
}

/// The power assertion. `set(true)` holds it, `set(false)` (or dropping it) releases it.
#[derive(Debug, Default)]
pub struct Assertion {
    id: Option<u32>,
}

impl Assertion {
    pub fn held(&self) -> bool {
        self.id.is_some()
    }

    /// Returns whether the assertion is held afterwards (creating it can fail; then the Mac may sleep as before).
    pub fn set(&mut self, on: bool) -> bool {
        match (on, self.id) {
            (true, None) => self.id = sys::create(ASSERTION_NAME),
            (false, Some(id)) => {
                sys::release(id);
                self.id = None;
            }
            _ => {}
        }
        self.held()
    }
}

impl Drop for Assertion {
    fn drop(&mut self) {
        self.set(false);
    }
}

static GOING_TO_SLEEP: AtomicBool = AtomicBool::new(false);
/// Where sleep/wake notices go (the app's subscription); the latest caller of `sleep_notices` wins.
static NOTICES: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>> = std::sync::Mutex::new(None);

/// A receiver that gets `()` each time `going_to_sleep()` changes.
pub fn sleep_notices() -> std::sync::mpsc::Receiver<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    if let Ok(mut g) = NOTICES.lock() {
        *g = Some(tx);
    }
    rx
}

fn set_going_to_sleep(v: bool) {
    if GOING_TO_SLEEP.swap(v, Ordering::Relaxed) != v
        && let Ok(g) = NOTICES.lock()
        && let Some(tx) = g.as_ref()
    {
        let _ = tx.send(());
    }
}

/// True from macOS's "will sleep" notice until the Mac has woken again.
pub fn going_to_sleep() -> bool {
    GOING_TO_SLEEP.load(Ordering::Relaxed)
}

/// Starts (once) a thread that listens for sleep and wake. It never vetoes sleep.
pub fn watch_sleep() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("sleep-watch".into()).spawn(sys::sleep_watch);
    });
}

#[cfg(target_os = "macos")]
mod sys {
    use super::set_going_to_sleep;
    use std::ffi::{CString, c_char, c_void};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    type CFStringRef = *const c_void;
    const UTF8: u32 = 0x0800_0100; // kCFStringEncodingUTF8
    const LEVEL_ON: u32 = 255; // kIOPMAssertionLevelOn
    // IOKit/IOMessage.h: iokit_common_msg(x) = sys_iokit (0xE0000000) | sub_iokit_common (0) | x
    const CAN_SYSTEM_SLEEP: u32 = 0xE000_0270;
    const SYSTEM_WILL_SLEEP: u32 = 0xE000_0280;
    const SYSTEM_HAS_POWERED_ON: u32 = 0xE000_0300;
    const SYSTEM_WILL_NOT_SLEEP: u32 = 0xE000_0290; // another process vetoed the idle sleep it was asked about

    type PowerCallback = extern "C" fn(*mut c_void, u32, u32, *mut c_void);

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, encoding: u32) -> CFStringRef;
        fn CFRelease(cf: *const c_void);
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: CFStringRef);
        fn CFRunLoopRun();
        static kCFRunLoopDefaultMode: CFStringRef;
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(kind: CFStringRef, level: u32, name: CFStringRef, id: *mut u32) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
        fn IORegisterForSystemPower(refcon: *mut c_void, port: *mut *mut c_void, cb: PowerCallback, notifier: *mut u32) -> u32;
        fn IONotificationPortGetRunLoopSource(port: *mut c_void) -> *mut c_void;
        fn IOAllowPowerChange(kernel_port: u32, notification_id: isize) -> i32;
    }

    fn cfstr(s: &str) -> Option<CFStringRef> {
        let c = CString::new(s).ok()?;
        // SAFETY: `c` is a valid NUL-terminated UTF-8 string; the result is released by the caller.
        let r = unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8) };
        (!r.is_null()).then_some(r)
    }

    pub fn create(name: &str) -> Option<u32> {
        let kind = cfstr("PreventUserIdleSystemSleep")?; // kIOPMAssertPreventUserIdleSystemSleep
        let Some(label) = cfstr(name) else {
            // SAFETY: `kind` came from CFStringCreateWithCString above.
            unsafe { CFRelease(kind) };
            return None;
        };
        let mut id = 0u32;
        // SAFETY: valid CFStrings and an out-pointer to a u32; both strings are released after the call.
        let r = unsafe {
            let r = IOPMAssertionCreateWithName(kind, LEVEL_ON, label, &mut id);
            CFRelease(kind);
            CFRelease(label);
            r
        };
        if r == 0 {
            Some(id)
        } else {
            eprintln!("keep awake: IOPMAssertionCreateWithName failed ({r:#x})");
            None
        }
    }

    pub fn release(id: u32) {
        // SAFETY: `id` came from IOPMAssertionCreateWithName and is released once.
        unsafe { IOPMAssertionRelease(id) };
    }

    static ROOT_PORT: AtomicU32 = AtomicU32::new(0);

    extern "C" fn on_power(_: *mut c_void, _: u32, message: u32, arg: *mut c_void) {
        let allow = || {
            // SAFETY: the root port from IORegisterForSystemPower and the notification id macOS passed in.
            unsafe { IOAllowPowerChange(ROOT_PORT.load(Ordering::Relaxed), arg as isize) };
        };
        match message {
            CAN_SYSTEM_SLEEP => allow(),
            SYSTEM_WILL_SLEEP => {
                set_going_to_sleep(true);
                std::thread::sleep(Duration::from_millis(300)); // lets the menu say "Paused" first
                allow();
            }
            SYSTEM_HAS_POWERED_ON | SYSTEM_WILL_NOT_SLEEP => set_going_to_sleep(false),
            _ => {}
        }
    }

    pub fn sleep_watch() {
        let mut port: *mut c_void = std::ptr::null_mut();
        let mut notifier = 0u32;
        // SAFETY: out-pointers to locals; the callback is a plain extern fn; the run loop belongs to this thread,
        // which never returns, so `port` stays valid.
        unsafe {
            let root = IORegisterForSystemPower(std::ptr::null_mut(), &mut port, on_power, &mut notifier);
            if root == 0 || port.is_null() {
                eprintln!("keep awake: couldn't listen for sleep");
                return;
            }
            ROOT_PORT.store(root, Ordering::Relaxed);
            CFRunLoopAddSource(CFRunLoopGetCurrent(), IONotificationPortGetRunLoopSource(port), kCFRunLoopDefaultMode);
            CFRunLoopRun();
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod sys {
    pub fn create(_: &str) -> Option<u32> {
        None
    }
    pub fn release(_: u32) {}
    pub fn sleep_watch() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_notices_fire_only_when_the_state_changes() {
        let rx = sleep_notices();
        set_going_to_sleep(true);
        set_going_to_sleep(true);
        assert!(going_to_sleep());
        set_going_to_sleep(false);
        assert!(!going_to_sleep());
        assert_eq!(rx.try_iter().count(), 2, "one notice per change, none for a repeat");
    }

    #[test]
    fn holds_only_with_consent_a_local_server_and_one_that_answers() {
        assert!(want(Some(true), true, true));
        assert!(!want(None, true, true), "not asked yet: the Mac sleeps as before");
        assert!(!want(Some(false), true, true), "turned off");
        assert!(!want(Some(true), false, true), "another computer is the server");
        assert!(!want(Some(true), true, false), "the server is down");
    }

    #[test]
    fn the_choice_is_saved_and_read_back() {
        let dir = std::env::temp_dir().join(format!("tapedeck-awake-{}", std::process::id()));
        assert_eq!(read_choice(&dir), None);
        save_choice(&dir, true).unwrap();
        assert_eq!(read_choice(&dir), Some(true));
        save_choice(&dir, false).unwrap();
        assert_eq!(read_choice(&dir), Some(false));
        std::fs::write(dir.join("keep-awake"), "maybe").unwrap();
        assert_eq!(read_choice(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pmset_tells_a_laptop_on_battery_from_a_desktop() {
        let desktop = "Now drawing from 'AC Power'\n";
        let laptop_ac = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=4653155)\t100%; charged; 0:00 remaining present: true\n";
        let laptop_batt = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=4653155)\t81%; discharging; 6:12 remaining present: true\n";
        assert_eq!(parse_pmset_ps(desktop), Power { laptop: false, on_battery: false });
        assert_eq!(parse_pmset_ps(laptop_ac), Power { laptop: true, on_battery: false });
        assert_eq!(parse_pmset_ps(laptop_batt), Power { laptop: true, on_battery: true });
    }

    #[test]
    fn guidance_shows_only_the_steps_for_this_mac() {
        let kinds = |p| steps(p).iter().map(|s| s.kind).collect::<Vec<_>>();
        use StepKind::*;
        assert_eq!(kinds(Power { laptop: false, on_battery: false }), [KeepOpen, Setting, Wake]);
        assert_eq!(kinds(Power { laptop: true, on_battery: false }), [KeepOpen, Lid, Setting]);
        assert_eq!(kinds(Power { laptop: true, on_battery: true }), [KeepOpen, Lid, PlugIn, Setting]);
        // Apple's names for the setting differ: Energy on a desktop, Battery → Options on a laptop.
        assert!(steps(Power::default())[1].body.contains("Prevent automatic sleeping when the display is off"));
        assert!(steps(Power { laptop: true, on_battery: false })[2].body.contains("on power adapter"));
        assert_eq!(settings_button(Power::default()), "Open Energy Settings");
        assert_eq!(settings_button(Power { laptop: true, on_battery: true }), "Open Battery Settings");
    }

    /// The real assertion, checked with `pmset -g assertions` (read-only): listed under this PID while held, gone after.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_assertion_shows_in_pmset_while_held_and_is_gone_after() {
        let mine = || {
            let out = std::process::Command::new("/usr/bin/pmset").args(["-g", "assertions"]).output().unwrap();
            let pid = format!("pid {}(", std::process::id());
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|l| l.contains(&pid) && l.contains("PreventUserIdleSystemSleep") && l.contains(ASSERTION_NAME))
        };
        let mut a = Assertion::default();
        assert!(a.set(true));
        assert!(mine(), "pmset should list the assertion while it is held");
        assert!(!a.set(false));
        assert!(!mine(), "pmset should not list it after release");
        a.set(true);
        drop(a);
        assert!(!mine(), "dropping it releases it too");
    }
}
