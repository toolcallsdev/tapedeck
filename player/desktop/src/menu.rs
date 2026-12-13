//! The app menu (`muda`: the macOS menu bar, the window's menu bar on Windows; Linux has none, see main.rs's
//! `--remove-server`) and the native dialogs (`rfd`) for the local server.
#[cfg(any(target_os = "macos", target_os = "windows"))]
use muda::{AboutMetadata, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

pub const REMOVE_ITEM: &str = "Remove Tapedeck Server…";
pub const REMOVE_TEXT: &str = if cfg!(target_os = "macos") {
    "Remove Tapedeck's background server from this Mac? Your music folder is never touched."
} else {
    "Remove Tapedeck's background server from this computer? Your music folder is never touched."
};
pub const KEEP_DATA: &str = "Remove Server, Keep My Data";
pub const DELETE_DATA: &str = "Remove Server and My Data";
pub const REMOVED: &str = match crate::local::Os::CURRENT {
    crate::local::Os::Mac => "Tapedeck's server is removed. To finish, drag Tapedeck from Applications to the Trash.",
    // The installer's copy is removed in Settings > Apps; a copy from the zip is just its folder.
    crate::local::Os::Windows => "Tapedeck's server is removed. To finish, uninstall Tapedeck in Settings > Apps, or delete its folder if you unzipped it.",
    crate::local::Os::Linux => "Tapedeck's server is removed. To finish, delete the Tapedeck folder you unpacked.",
};
pub const NOTHING_HERE: &str = if cfg!(target_os = "macos") {
    "Nothing to remove: this Mac connects to another server."
} else {
    "Nothing to remove: this computer connects to another server."
};
#[cfg(any(target_os = "macos", target_os = "windows"))]
const PHONES: &str = "Phones on this Wi-Fi:";
pub const ANYWHERE_ITEM: &str = "Listen Anywhere…";
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const INTEL_ITEM: &str = "Intel Mac security note…";
pub const POWER_ITEM: &str = "Keep My Music On…";
/// Shown in the Tapedeck menu on macOS and Windows (Linux has no menu bar; daily checks still show the banner).
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
pub const UPDATES_ITEM: &str = "Check for Updates…";
pub const POWER_REMOTE: &str = "Your music plays from your other computer, so this Mac can sleep. Keep that computer awake instead.";

/// What the server is doing, as the menu's first row says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    /// This Mac runs the server (not "Connect to a server").
    pub local: bool,
    /// The last health check: `None` before the first one.
    pub serving: Option<bool>,
    /// The power assertion is held ("Keep my music on" is on and working).
    pub awake: bool,
    /// macOS said it is about to sleep.
    pub sleeping: bool,
    /// Other devices that played from this server in the last 10 minutes.
    pub devices: Option<u32>,
}

/// "Serving music · 2 devices listening", "Paused: Mac going to sleep", …
pub fn status_line(s: Status) -> String {
    if !s.local {
        return "Playing from your other server".into();
    }
    if s.sleeping {
        return "Paused: Mac going to sleep".into();
    }
    match s.serving {
        None => return "Starting the server…".into(),
        Some(false) => return "Server stopped".into(),
        Some(true) => {}
    }
    let mut parts = vec!["Serving music".to_owned()];
    match s.devices {
        Some(1) => parts.push("1 device listening".into()),
        Some(n) if n > 1 => parts.push(format!("{n} devices listening")),
        _ => {}
    }
    if !s.awake {
        parts.push("this Mac may sleep".into());
    }
    parts.join(" · ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub enum Action {
    CheckUpdates,
    Anywhere,
    ShowLog,
    Restart,
    Remove,
    IntelNote,
    Power,
}

/// Keeps the menu alive; dropping it would remove the items.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub struct Bar {
    _menu: Menu,
    log: MenuItem,
    restart: MenuItem,
    remove: MenuItem,
    lan: MenuItem,
    status: MenuItem,
    power: MenuItem,
    anywhere: MenuItem,
    /// Only on Intel Macs (`local::intel_note`).
    intel: Option<MenuItem>,
    /// "Check for Updates…": macOS and Windows.
    updates: Option<MenuItem>,
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl Bar {
    /// Builds the app menu and, on macOS, installs it on NSApp. Call on the main thread once the window exists.
    /// On Windows the menu shows once `attach` gets the window. `intel`: add the "Intel Mac security note…" item.
    #[cfg(target_os = "macos")]
    pub fn new(intel: bool) -> Option<Self> {
        let about = PredefinedMenuItem::about(
            Some("About Tapedeck"),
            Some(AboutMetadata {
                name: Some("Tapedeck".into()),
                version: Some(env!("CARGO_PKG_VERSION").into()),
                ..Default::default()
            }),
        );
        let updates = MenuItem::new(UPDATES_ITEM, true, None);
        let lan = MenuItem::new(format!("{PHONES} …"), false, None);
        let status = MenuItem::new("Starting the server…", false, None);
        let power = MenuItem::new(POWER_ITEM, true, None);
        let anywhere = MenuItem::new(ANYWHERE_ITEM, true, None);
        let log = MenuItem::new("Show Server Log", true, None);
        let restart = MenuItem::new("Restart Server", true, None);
        let remove = MenuItem::new(REMOVE_ITEM, true, None);
        let app = Submenu::with_items(
            "Tapedeck",
            true,
            &[
                &about,
                &updates,
                &PredefinedMenuItem::separator(),
                &status,
                &lan,
                &power,
                &anywhere,
                &log,
                &restart,
                &PredefinedMenuItem::separator(),
                &remove,
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::hide(None),
                &PredefinedMenuItem::hide_others(None),
                &PredefinedMenuItem::show_all(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::quit(Some("Quit Tapedeck")),
            ],
        )
        .map_err(|e| eprintln!("menu: {e}"))
        .ok()?;
        let menu = Menu::new();
        let intel = intel.then(|| MenuItem::new(INTEL_ITEM, true, None));
        if let Some(item) = &intel {
            // After About, Check for Updates… and the separator.
            app.insert(item, 3).map_err(|e| eprintln!("menu: {e}")).ok()?;
        }
        menu.append(&app).map_err(|e| eprintln!("menu: {e}")).ok()?;
        menu.init_for_nsapp();
        Some(Self { _menu: menu, log, restart, remove, lan, status, power, anywhere, intel, updates: Some(updates) })
    }

    /// Windows: one "Tapedeck" menu in the window's menu bar with the server items and About. (Hide, Show All and
    /// Quit are macOS menu-bar items; the window's close button quits.)
    #[cfg(target_os = "windows")]
    pub fn new(_intel: bool) -> Option<Self> {
        let about = PredefinedMenuItem::about(
            Some("About Tapedeck"),
            Some(AboutMetadata {
                name: Some("Tapedeck".into()),
                version: Some(env!("CARGO_PKG_VERSION").into()),
                ..Default::default()
            }),
        );
        let updates = MenuItem::new(UPDATES_ITEM, true, None);
        let lan = MenuItem::new(format!("{PHONES} …"), false, None);
        let log = MenuItem::new("Show Server Log", true, None);
        let restart = MenuItem::new("Restart Server", true, None);
        let remove = MenuItem::new(REMOVE_ITEM, true, None);
        let app = Submenu::with_items(
            "Tapedeck",
            true,
            &[
                &updates,
                &PredefinedMenuItem::separator(),
                &lan,
                &log,
                &restart,
                &PredefinedMenuItem::separator(),
                &remove,
                &PredefinedMenuItem::separator(),
                &about,
            ],
        )
        .map_err(|e| eprintln!("menu: {e}"))
        .ok()?;
        let menu = Menu::new();
        menu.append(&app).map_err(|e| eprintln!("menu: {e}")).ok()?;
        // Listen Anywhere sets up Tailscale on macOS only: the item exists but is not in the Windows menu.
        let anywhere = MenuItem::new(ANYWHERE_ITEM, false, None);
        // "Keep my music on" holds a macOS power assertion: its status row and item are macOS-only too.
        let status = MenuItem::new("", false, None);
        let power = MenuItem::new(POWER_ITEM, false, None);
        Some(Self { _menu: menu, log, restart, remove, lan, status, power, anywhere, intel: None, updates: Some(updates) })
    }

    /// Windows: show the menu in the window `hwnd` (from `iced::window::run`). Call on the window's thread.
    #[cfg(target_os = "windows")]
    pub fn attach(&self, hwnd: isize) {
        // SAFETY: `hwnd` is the app's live top-level window, and this runs on the thread that owns it.
        if let Err(e) = unsafe { self._menu.init_for_hwnd(hwnd) } {
            eprintln!("menu: {e}");
        }
    }

    /// Menu clicks since the last call.
    pub fn poll(&self) -> Vec<Action> {
        let mut out = Vec::new();
        while let Ok(e) = MenuEvent::receiver().try_recv() {
            if let Some(a) = self.match_id(&e.id) {
                out.push(a);
            }
        }
        out
    }

    pub fn set_status(&self, line: &str) {
        self.status.set_text(line);
    }

    pub fn match_id(&self, id: &muda::MenuId) -> Option<Action> {
        if self.updates.as_ref().is_some_and(|u| *id == *u.id()) {
            Some(Action::CheckUpdates)
        } else if *id == *self.anywhere.id() {
            Some(Action::Anywhere)
        } else if *id == *self.log.id() {
            Some(Action::ShowLog)
        } else if *id == *self.restart.id() {
            Some(Action::Restart)
        } else if *id == *self.remove.id() {
            Some(Action::Remove)
        } else if *id == *self.power.id() {
            Some(Action::Power)
        } else if self.intel.as_ref().is_some_and(|i| *id == *i.id()) {
            Some(Action::IntelNote)
        } else {
            None
        }
    }

    /// The address phones open, read at runtime (`local::lan_address`).
    pub fn set_lan(&self, local: bool, address: Option<&str>) {
        self.lan.set_text(match (local, address) {
            (true, Some(a)) => format!("{PHONES} {a}"),
            (true, None) => format!("{PHONES} not connected"),
            (false, _) => format!("{PHONES} uses your other server"),
        });
    }
}

/// Linux: no menu bar (muda needs a GTK window, and iced's is not one). The server actions are command-line
/// flags there (`tapedeck-player --remove-server`), and the failure screens keep their own buttons.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub struct Bar;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl Bar {
    pub fn new(_intel: bool) -> Option<Self> {
        None
    }
    pub fn poll(&self) -> Vec<Action> {
        Vec::new()
    }
    pub fn set_lan(&self, _local: bool, _address: Option<&str>) {}
    pub fn set_status(&self, _line: &str) {}
}

/// `Some(false)`: remove the server, keep data. `Some(true)`: remove data too. `None`: cancelled.
pub fn confirm_remove() -> Option<bool> {
    let r = MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title(REMOVE_ITEM)
        .set_description(REMOVE_TEXT)
        .set_buttons(MessageButtons::YesNoCancelCustom(KEEP_DATA.into(), DELETE_DATA.into(), "Cancel".into()))
        .show();
    match r {
        MessageDialogResult::Custom(s) if s == KEEP_DATA => Some(false),
        MessageDialogResult::Custom(s) if s == DELETE_DATA => Some(true),
        MessageDialogResult::Yes => Some(false),
        MessageDialogResult::No => Some(true),
        _ => None,
    }
}

pub fn info(text: &str) {
    MessageDialog::new().set_level(MessageLevel::Info).set_title("Tapedeck").set_description(text).show();
}

pub fn warn(text: &str) {
    MessageDialog::new().set_level(MessageLevel::Warning).set_title("Tapedeck").set_description(text).show();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_row_says_what_the_server_is_doing() {
        let s = Status { local: true, serving: Some(true), awake: true, sleeping: false, devices: Some(2) };
        assert_eq!(status_line(s), "Serving music · 2 devices listening");
        assert_eq!(status_line(Status { devices: Some(1), ..s }), "Serving music · 1 device listening");
        assert_eq!(status_line(Status { devices: Some(0), ..s }), "Serving music");
        assert_eq!(status_line(Status { awake: false, ..s }), "Serving music · 2 devices listening · this Mac may sleep");
        assert_eq!(status_line(Status { sleeping: true, ..s }), "Paused: Mac going to sleep");
        assert_eq!(status_line(Status { serving: Some(false), ..s }), "Server stopped");
        assert_eq!(status_line(Status { serving: None, ..s }), "Starting the server…");
        assert_eq!(status_line(Status { local: false, ..s }), "Playing from your other server");
    }
}
