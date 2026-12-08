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
pub const UPDATES_ITEM: &str = "Check for Updates…";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    CheckUpdates,
    ShowLog,
    Restart,
    Remove,
    IntelNote,
}

/// Keeps the menu alive; dropping it would remove the items.
pub struct Bar {
    _menu: Menu,
    updates: MenuItem,
    log: MenuItem,
    restart: MenuItem,
    remove: MenuItem,
    lan: MenuItem,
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
        let updates = MenuItem::new(UPDATES_ITEM, true, None);
        let lan = MenuItem::new(format!("{PHONES} …"), false, None);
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
                &lan,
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
            app.insert(item, 3).map_err(|e| eprintln!("menu: {e}")).ok()?;
        }
        menu.append(&app).map_err(|e| eprintln!("menu: {e}")).ok()?;
        menu.init_for_nsapp();
        Some(Self { _menu: menu, updates, log, restart, remove, lan, intel })
    }

    /// Menu clicks since the last call.
    pub fn poll(&self) -> Vec<Action> {
        let mut out = Vec::new();
        while let Ok(e) = MenuEvent::receiver().try_recv() {
            if e.id == *self.updates.id() {
                out.push(Action::CheckUpdates);
            } else if e.id == *self.log.id() {
                out.push(Action::ShowLog);
            } else if e.id == *self.restart.id() {
                out.push(Action::Restart);
            } else if e.id == *self.remove.id() {
                out.push(Action::Remove);
            } else if self.intel.as_ref().is_some_and(|i| e.id == *i.id()) {
                out.push(Action::IntelNote);
            }
        }
        out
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
