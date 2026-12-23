//! Temporary probe on a throwaway build machine: the real app, started as a person starts it.
#![cfg(windows)]
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible};

/// Shown for a passing test too: only print! and eprint! are captured.
fn say(s: &str) {
    let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("{s}\n").as_bytes());
}

unsafe extern "system" fn each(h: HWND, l: LPARAM) -> i32 {
    let found = unsafe { &mut *(l as *mut (u32, Vec<HWND>)) };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    if pid == found.0 && unsafe { IsWindowVisible(h) } != 0 {
        found.1.push(h);
    }
    1
}

fn window_of(pid: u32) -> Option<(RECT, MONITORINFO)> {
    let mut found: (u32, Vec<HWND>) = (pid, Vec::new());
    unsafe { EnumWindows(Some(each), &mut found as *mut _ as LPARAM) };
    found.1.into_iter().find_map(|h| {
        let mut r = RECT::default();
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            GetWindowRect(h, &mut r);
            GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m);
        }
        (r.right - r.left > 300).then_some((r, m))
    })
}

fn reg(args: &[&str]) -> String {
    let o = Command::new("reg").args(args).output().unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn run(name: &str, mode: Option<&str>) -> bool {
    let exe = Path::new(env!("CARGO_BIN_EXE_tapedeck-player"));
    let home = std::env::temp_dir().join(format!("tapedeck-probe-{name}-{}", std::process::id()));
    let support = home.join("AppData").join("Local").join("Tapedeck");
    std::fs::create_dir_all(&support).unwrap();
    if let Some(mode) = mode {
        std::fs::write(support.join("mode.json"), format!("{{\"mode\":\"{mode}\"}}\n")).unwrap();
    }
    let mut child = Command::new(exe).env("USERPROFILE", &home).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let t = Instant::now();
    while window_of(child.id()).is_none() && t.elapsed() < Duration::from_secs(90) {
        std::thread::sleep(Duration::from_millis(200));
    }
    std::thread::sleep(Duration::from_secs(6));
    let seen = window_of(child.id());
    let ended = child.try_wait();
    let _ = child.kill();
    let _ = child.wait();
    let Some((r, m)) = seen else {
        say(&format!("PROBE {name}: no window, exit {ended:?}"));
        return false;
    };
    let f = m.rcWork;
    say(&format!(
        "PROBE {name}: window {},{} to {},{}; free {},{} to {},{}; screen {}x{}",
        r.left, r.top, r.right, r.bottom, f.left, f.top, f.right, f.bottom, m.rcMonitor.right, m.rcMonitor.bottom
    ));
    r.left >= f.left && r.top >= f.top && r.right <= f.right && r.bottom <= f.bottom
}

#[test]
fn the_real_app_fits_the_screen_and_names_its_version() {
    assert_eq!(std::env::var("CI").as_deref(), Ok("true"));
    let entry = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{CAB939F6-30EE-4A73-9F7F-AA549F269A08}_is1";
    let folder = format!("{}\\", Path::new(env!("CARGO_BIN_EXE_tapedeck-player")).parent().unwrap().display());
    reg(&["add", entry, "/v", "InstallLocation", "/d", &folder, "/f"]);
    reg(&["add", entry, "/v", "DisplayVersion", "/d", "0.5.2", "/f"]);
    let player = run("player", Some("remote"));
    let shown = reg(&["query", entry, "/v", "DisplayVersion"]);
    say(&format!("PROBE apps entry: {}", shown.trim()));
    let welcome = run("welcome", None);
    reg(&["delete", entry, "/f"]);
    assert!(player && welcome && shown.contains(env!("CARGO_PKG_VERSION")), "PROBE player {player}, welcome {welcome}, entry {shown}");
}
