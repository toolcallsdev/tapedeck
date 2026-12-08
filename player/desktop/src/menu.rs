//! The macOS app menu (`muda`) and the native dialogs (`rfd`) for the local server.
use muda::{AboutMetadata, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

pub const REMOVE_ITEM: &str = "Remove Tapedeck Server…";
pub const REMOVE_TEXT: &str = "Remove Tapedeck's background server from this Mac? Your music folder is never touched.";
pub const KEEP_DATA: &str = "Remove Server, Keep My Data";
pub const DELETE_DATA: &str = "Remove Server and My Data";
pub const REMOVED: &str = "Tapedeck's server is removed. To finish, drag Tapedeck from Applications to the Trash.";
pub const NOTHING_HERE: &str = "Nothing to remove: this Mac connects to another server.";
const PHONES: &str = "Phones on this Wi-Fi:";
pub const INTEL_ITEM: &str = "Intel Mac security note…";
pub const POWER_ITEM: &str = "Keep My Music On…";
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
pub enum Action {
    ShowLog,
    Restart,
    Remove,
    IntelNote,
    Power,
}

/// Keeps the menu alive; dropping it would remove the items.
pub struct Bar {
    _menu: Menu,
    log: MenuItem,
    restart: MenuItem,
    remove: MenuItem,
    lan: MenuItem,
    status: MenuItem,
    power: MenuItem,
    /// Only on Intel Macs (`local::intel_note`).
    intel: Option<MenuItem>,
}

impl Bar {
    /// Builds the app menu and installs it on NSApp. Call on the main thread once the window exists.
    /// `intel`: add the "Intel Mac security note…" item.
    pub fn new(intel: bool) -> Option<Self> {
        let about = PredefinedMenuItem::about(
            Some("About Tapedeck"),
            Some(AboutMetadata {
                name: Some("Tapedeck".into()),
                version: Some(env!("CARGO_PKG_VERSION").into()),
                ..Default::default()
            }),
        );
        let lan = MenuItem::new(format!("{PHONES} …"), false, None);
        let status = MenuItem::new("Starting the server…", false, None);
        let power = MenuItem::new(POWER_ITEM, true, None);
        let log = MenuItem::new("Show Server Log", true, None);
        let restart = MenuItem::new("Restart Server", true, None);
        let remove = MenuItem::new(REMOVE_ITEM, true, None);
        let app = Submenu::with_items(
            "Tapedeck",
            true,
            &[
                &about,
                &PredefinedMenuItem::separator(),
                &status,
                &lan,
                &power,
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
            app.insert(item, 2).map_err(|e| eprintln!("menu: {e}")).ok()?;
        }
        menu.append(&app).map_err(|e| eprintln!("menu: {e}")).ok()?;
        menu.init_for_nsapp();
        Some(Self { _menu: menu, log, restart, remove, lan, status, power, intel })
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
        if *id == *self.log.id() {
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
