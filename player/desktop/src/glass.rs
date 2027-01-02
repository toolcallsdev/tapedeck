//! Window occlusion, Reduce Motion, and macOS Metal drawable capping.
//!
//! - macOS caps `CAMetalLayer`'s `maximumDrawableCount` at 2 (saving a full-resolution Retina
//!   swapchain drawable of GPU memory), observes `NSWindowDidChangeOcclusionStateNotification`
//!   into an `AtomicBool`, and reads/observes `NSWorkspace.accessibilityDisplayShouldReduceMotion`.
//! - Windows queries `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)` and tracks window
//!   visibility via Win32 `IsWindowVisible`/`IsIconic` plus minimize/focus events.
//! - Linux reads `GTK_ENABLE_ANIMATIONS` / `REDUCE_MOTION` and GTK `settings.ini`, and tracks
//!   window visibility via minimize/focus events.

use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Platform window-visibility and accessibility updates delivered to the UI loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Visibility(bool),
    ReduceMotion(bool),
}

static WINDOW_VISIBLE: AtomicBool = AtomicBool::new(true);
static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);
static TELL: Mutex<Option<UnboundedSender<Event>>> = Mutex::new(None);

fn notify(ev: Event) {
    if let Some(tx) = &*TELL.lock().unwrap_or_else(|e| e.into_inner()) {
        let _ = tx.unbounded_send(ev);
    }
}

/// True while at least one app window is visible on screen (not hidden, minimized, or occluded).
pub fn window_visible() -> bool {
    WINDOW_VISIBLE.load(Ordering::Relaxed)
}

/// Update tracked window visibility and emit [`Event::Visibility`] when it changes.
pub fn set_window_visible(visible: bool) {
    let prev = WINDOW_VISIBLE.swap(visible, Ordering::Relaxed);
    if prev != visible {
        notify(Event::Visibility(visible));
    }
}

/// True when the OS "Reduce motion" accessibility preference is enabled.
pub fn reduce_motion() -> bool {
    sys::reduce_motion()
}

/// Re-query the OS Reduce Motion preference and emit [`Event::ReduceMotion`] if it changed.
pub fn refresh_reduce_motion() -> bool {
    let on = sys::reduce_motion();
    let prev = REDUCE_MOTION.swap(on, Ordering::Relaxed);
    if prev != on {
        notify(Event::ReduceMotion(on));
    }
    on
}

/// Install platform hooks (macOS Metal drawable cap and occlusion/accessibility observers).
/// Call once early in `main()` before the window and GPU surface are created.
pub fn settle() {
    metal::cap_drawables();
    REDUCE_MOTION.store(sys::reduce_motion(), Ordering::Relaxed);
    sys::settle();
}

/// Refresh visibility state from a live window handle (called on the UI thread via `window::run`).
pub fn refresh_window(w: &dyn iced::window::Window) {
    sys::refresh_window(w);
}

/// Update visibility and accessibility state when the window gains or loses focus.
pub fn on_focus(focused: bool) {
    sys::on_focus(focused);
}

/// Update visibility when winit/iced reports whether the window is minimized.
pub fn on_minimized(minimized: bool) {
    sys::on_minimized(minimized);
}

/// Stream of visibility and Reduce Motion changes for the iced subscription.
pub fn changes() -> UnboundedReceiver<Event> {
    let (tx, rx) = unbounded();
    *TELL.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    rx
}

/// Parse `gtk-enable-animations` from a GTK 3/4 `settings.ini` file.
/// Returns `Some(true)` when animations are disabled (reduce motion ON), `Some(false)` when enabled.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn parse_gtk_reduce_motion(ini: &str) -> Option<bool> {
    let mut in_settings = true;
    for raw in ini.lines() {
        let line = raw.split(['#', ';']).next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_settings = line[1..line.len() - 1].trim().eq_ignore_ascii_case("settings");
            continue;
        }
        if !in_settings {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case("gtk-enable-animations") {
            let val = v.trim();
            if val == "0" || val.eq_ignore_ascii_case("false") || val.eq_ignore_ascii_case("no") {
                return Some(true);
            }
            if val == "1" || val.eq_ignore_ascii_case("true") || val.eq_ignore_ascii_case("yes") {
                return Some(false);
            }
        }
    }
    None
}

/// Determine Linux Reduce Motion from environment variables first, then GTK `settings.ini` files.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn linux_reduce_motion_from(env: impl Fn(&str) -> Option<String>, ini_paths: &[PathBuf]) -> bool {
    if let Some(v) = env("GTK_ENABLE_ANIMATIONS") {
        let v = v.trim();
        if v == "0" || v.eq_ignore_ascii_case("false") {
            return true;
        }
        if v == "1" || v.eq_ignore_ascii_case("true") {
            return false;
        }
    }
    if let Some(v) = env("REDUCE_MOTION") {
        let v = v.trim();
        if v == "1" || v.eq_ignore_ascii_case("true") {
            return true;
        }
        if v == "0" || v.eq_ignore_ascii_case("false") {
            return false;
        }
    }
    for path in ini_paths {
        if let Ok(raw) = std::fs::read_to_string(path)
            && let Some(reduced) = parse_gtk_reduce_motion(&raw)
        {
            return reduced;
        }
    }
    false
}

#[cfg(target_os = "macos")]
mod metal {
    use objc2_06::ffi::{class_getInstanceMethod, method_getImplementation, method_setImplementation};
    use objc2_06::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2_06::sel;
    use std::ffi::c_void;
    use std::sync::Once;
    use std::sync::atomic::{AtomicPtr, Ordering};

    #[link(name = "QuartzCore", kind = "framework")]
    unsafe extern "C" {}

    static ORIG_SET_MAX_DRAWABLE_COUNT: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

    type SetCountFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, usize);

    unsafe extern "C-unwind" fn capped_set_max_drawable_count(layer: *mut AnyObject, cmd: Sel, count: usize) {
        let orig = ORIG_SET_MAX_DRAWABLE_COUNT.load(Ordering::Acquire);
        if !orig.is_null() {
            // SAFETY: `orig` was captured from `-[CAMetalLayer setMaximumDrawableCount:]` before
            // swapping the IMP, so its ABI is `void (*)(id, SEL, NSUInteger)`.
            let f: SetCountFn = unsafe { std::mem::transmute(orig) };
            unsafe { f(layer, cmd, count.min(2)) };
        }
    }

    /// Cap `CAMetalLayer.maximumDrawableCount` at 2 (double buffering instead of triple buffering)
    /// to cut Metal swapchain VRAM usage on Retina displays. Idempotent and thread-safe.
    pub fn cap_drawables() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let Some(cls) = AnyClass::get(c"CAMetalLayer") else { return };
            let selector = sel!(setMaximumDrawableCount:);
            // SAFETY: `cls` is the live `CAMetalLayer` Objective-C class from QuartzCore.
            let method = unsafe { class_getInstanceMethod(cls as *const AnyClass, selector) };
            if method.is_null() {
                return;
            }
            // SAFETY: `method` is a valid non-null Objective-C Method pointer.
            let Some(orig) = (unsafe { method_getImplementation(method) }) else { return };
            let replacement: SetCountFn = capped_set_max_drawable_count;
            let replacement_ptr = replacement as *const () as *mut c_void;
            if orig as *const () as *mut c_void == replacement_ptr {
                return;
            }
            // Store the original IMP with Release ordering BEFORE publishing the new IMP so any
            // concurrent invocation of `capped_set_max_drawable_count` sees a valid target.
            ORIG_SET_MAX_DRAWABLE_COUNT.store(orig as *const () as *mut c_void, Ordering::Release);
            // SAFETY: `replacement` matches `-[CAMetalLayer setMaximumDrawableCount:]` ABI and is
            // valid for the entire lifetime of the process.
            let imp: Imp = unsafe { std::mem::transmute(replacement) };
            unsafe {
                let _ = method_setImplementation(method, imp);
            }
        });
    }
}

#[cfg(not(target_os = "macos"))]
mod metal {
    pub fn cap_drawables() {}
}

#[cfg(target_os = "macos")]
mod sys {
    use block2::RcBlock;
    use foundation_03::{NSNotification, NSNotificationCenter, NSOperationQueue, NSString};
    use objc2_06::msg_send;
    use objc2_06::rc::Retained;
    use objc2_06::runtime::{AnyClass, AnyObject};
    use std::ptr::NonNull;
    use std::sync::Once;

    /// `NSWindowOcclusionStateVisible` (AppKit/NSWindow.h: `1UL << 1`).
    const OCCLUSION_VISIBLE: usize = 1 << 1;

    fn scan_occlusion() {
        // SAFETY: Called on the main thread (from mainQueue observer or `window::run`).
        // Reads `NSApp.windows` and each window's `occlusionState` bitmask.
        let visible = unsafe {
            let Some(app_cls) = AnyClass::get(c"NSApplication") else { return };
            let app: Option<Retained<AnyObject>> = msg_send![app_cls, sharedApplication];
            let Some(app) = app else { return };
            let windows: Option<Retained<AnyObject>> = msg_send![&app, windows];
            let Some(windows) = windows else { return };
            let count: usize = msg_send![&windows, count];
            if count == 0 {
                return;
            }
            let mut any_visible = false;
            for i in 0..count {
                let win: *const AnyObject = msg_send![&windows, objectAtIndex: i];
                if win.is_null() {
                    continue;
                }
                let state: usize = msg_send![win, occlusionState];
                if (state & OCCLUSION_VISIBLE) != 0 {
                    any_visible = true;
                    break;
                }
            }
            any_visible
        };
        super::set_window_visible(visible);
    }

    pub fn reduce_motion() -> bool {
        // SAFETY: Plain AppKit getter on `NSWorkspace.sharedWorkspace`.
        unsafe {
            let Some(cls) = AnyClass::get(c"NSWorkspace") else { return false };
            let ws: Option<Retained<AnyObject>> = msg_send![cls, sharedWorkspace];
            ws.is_some_and(|w| msg_send![&w, accessibilityDisplayShouldReduceMotion])
        }
    }

    pub fn settle() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let queue = NSOperationQueue::mainQueue();

            // Observe window occlusion state changes on the default notification center.
            let occ_block = RcBlock::new(move |_n: NonNull<NSNotification>| {
                scan_occlusion();
            });
            let default_nc = NSNotificationCenter::defaultCenter();
            let occ_name = NSString::from_str("NSWindowDidChangeOcclusionStateNotification");
            // SAFETY: Block runs on the main queue and lives for the process lifetime.
            let occ_token = unsafe {
                default_nc.addObserverForName_object_queue_usingBlock(Some(&occ_name), None, Some(&queue), &occ_block)
            };
            std::mem::forget(occ_token);

            // Observe live Reduce Motion toggles on NSWorkspace's notification center.
            // SAFETY: `NSWorkspace.sharedWorkspace.notificationCenter` returns a valid NSNotificationCenter.
            let ws_nc: Option<Retained<NSNotificationCenter>> = unsafe {
                AnyClass::get(c"NSWorkspace").and_then(|cls| {
                    let ws: Option<Retained<AnyObject>> = msg_send![cls, sharedWorkspace];
                    ws.and_then(|w| msg_send![&w, notificationCenter])
                })
            };
            if let Some(ws_nc) = ws_nc {
                let motion_block = RcBlock::new(move |_n: NonNull<NSNotification>| {
                    super::refresh_reduce_motion();
                });
                let motion_name = NSString::from_str("NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification");
                // SAFETY: Block runs on the main queue and lives for the process lifetime.
                let motion_token = unsafe {
                    ws_nc.addObserverForName_object_queue_usingBlock(Some(&motion_name), None, Some(&queue), &motion_block)
                };
                std::mem::forget(motion_token);
            }
        });
    }

    pub fn refresh_window(_: &dyn iced::window::Window) {
        scan_occlusion();
    }

    pub fn on_focus(focused: bool) {
        super::refresh_reduce_motion();
        if focused {
            super::set_window_visible(true);
        } else {
            scan_occlusion();
        }
    }

    pub fn on_minimized(minimized: bool) {
        if minimized {
            super::set_window_visible(false);
        } else {
            scan_occlusion();
        }
    }
}

#[cfg(target_os = "windows")]
mod sys {
    use iced::window::raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindowVisible, SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };

    pub fn reduce_motion() -> bool {
        let mut animations: i32 = 1;
        // SAFETY: `animations` is a valid stack `BOOL` (`i32`) outliving the call.
        let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animations).cast(), 0) };
        ok != 0 && animations == 0
    }

    pub fn settle() {
        super::refresh_reduce_motion();
    }

    pub fn refresh_window(w: &dyn iced::window::Window) {
        if let Ok(h) = w.window_handle()
            && let RawWindowHandle::Win32(h) = h.as_raw()
        {
            let hwnd = h.hwnd.get() as HWND;
            // SAFETY: `hwnd` is a live window owned by this process on the UI thread.
            let visible = unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 };
            super::set_window_visible(visible);
        }
    }

    pub fn on_focus(focused: bool) {
        if focused {
            super::set_window_visible(true);
            super::refresh_reduce_motion();
        }
    }

    pub fn on_minimized(minimized: bool) {
        super::set_window_visible(!minimized);
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use std::path::PathBuf;

    fn gtk_settings_paths() -> Vec<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
        match base {
            Some(dir) => vec![dir.join("gtk-4.0/settings.ini"), dir.join("gtk-3.0/settings.ini")],
            None => Vec::new(),
        }
    }

    pub fn reduce_motion() -> bool {
        super::linux_reduce_motion_from(|k| std::env::var(k).ok(), &gtk_settings_paths())
    }

    pub fn settle() {
        super::refresh_reduce_motion();
    }

    pub fn refresh_window(_: &dyn iced::window::Window) {
        super::refresh_reduce_motion();
    }

    pub fn on_focus(focused: bool) {
        if focused {
            super::set_window_visible(true);
            super::refresh_reduce_motion();
        }
    }

    pub fn on_minimized(minimized: bool) {
        super::set_window_visible(!minimized);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_updates_atomic_and_emits_only_on_change() {
        let mut rx = changes();
        set_window_visible(true);
        // Drain any initial flip if a prior test left it false.
        while rx.try_recv().is_ok() {}
        assert!(window_visible());

        set_window_visible(true);
        assert!(rx.try_recv().is_err(), "no duplicate event when visibility is unchanged");

        set_window_visible(false);
        assert!(!window_visible());
        assert_eq!(rx.try_recv().ok(), Some(Event::Visibility(false)));

        set_window_visible(false);
        assert!(rx.try_recv().is_err());

        set_window_visible(true);
        assert!(window_visible());
        assert_eq!(rx.try_recv().ok(), Some(Event::Visibility(true)));
    }

    #[test]
    fn linux_reduce_motion_parses_env_and_gtk_ini() {
        assert_eq!(parse_gtk_reduce_motion("[Settings]\ngtk-enable-animations=false\n"), Some(true));
        assert_eq!(parse_gtk_reduce_motion("[Settings]\ngtk-enable-animations = 0 # off\n"), Some(true));
        assert_eq!(parse_gtk_reduce_motion("[Settings]\ngtk-enable-animations = true\n"), Some(false));
        assert_eq!(parse_gtk_reduce_motion("[Other]\ngtk-enable-animations = false\n"), None);

        let dir = std::env::temp_dir().join(format!("tapedeck-glass-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ini = dir.join("settings.ini");
        std::fs::write(&ini, "[Settings]\ngtk-enable-animations = false\n").unwrap();

        assert!(linux_reduce_motion_from(|_| None, std::slice::from_ref(&ini)));
        assert!(!linux_reduce_motion_from(|k| (k == "GTK_ENABLE_ANIMATIONS").then(|| "1".into()), std::slice::from_ref(&ini)));
        assert!(linux_reduce_motion_from(|k| (k == "GTK_ENABLE_ANIMATIONS").then(|| "0".into()), &[]));
        assert!(linux_reduce_motion_from(|k| (k == "REDUCE_MOTION").then(|| "1".into()), &[]));
        assert!(!linux_reduce_motion_from(|_| None, &[]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_metal_swizzle_caps_maximum_drawable_count_at_two() {
        use objc2_06::msg_send;
        use objc2_06::rc::Retained;
        use objc2_06::runtime::{AnyClass, AnyObject};

        metal::cap_drawables();
        // Calling twice is idempotent and must not recurse or corrupt the original IMP.
        metal::cap_drawables();

        let cls = AnyClass::get(c"CAMetalLayer").expect("CAMetalLayer class loaded from QuartzCore");
        // SAFETY: Allocates a fresh CAMetalLayer, exercises its property setter/getter, and releases it.
        unsafe {
            let layer: Retained<AnyObject> = msg_send![cls, layer];
            let _: () = msg_send![&layer, setMaximumDrawableCount: 3usize];
            let got: usize = msg_send![&layer, maximumDrawableCount];
            assert_eq!(got, 2, "CAMetalLayer.maximumDrawableCount must be capped at 2");
        }
        // `settle()` and `reduce_motion()` must succeed cleanly and be idempotent.
        settle();
        settle();
        let _ = reduce_motion();
    }
}
