//! The admin dashboard's state: what it has loaded, what is being typed, and the requests it sends. It is a module of
//! its own with one way in (`Msg`), so the app only routes messages to it. The server decides who may do what
//! (`AdminUser::can`); this only asks.

use crate::app::{App, Load, Message};
use crate::covers::PX_SHELF;
use iced::Task;
use serde_json::json;
use tapedeck_core::{AdminActivity, AdminJob, AdminOverview, AdminSession, AdminSettings, AdminUser, Client, May, MaySet, Track};

/// The dashboard reloads this often while it is on screen.
pub const POLL_MS: u64 = 10_000;
/// Passwords shorter than this are refused by the server.
pub const PASSWORD_MIN: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Dashboard,
    Users,
    Activity,
    Downloads,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Dashboard, Tab::Users, Tab::Activity, Tab::Downloads, Tab::Settings];
    pub fn label(self) -> &'static str {
        match self {
            Tab::Dashboard => "Dashboard",
            Tab::Users => "Users",
            Tab::Activity => "Activity",
            Tab::Downloads => "Downloads",
            Tab::Settings => "Settings",
        }
    }
}

/// Activity's filter: its label and the server's word for it.
pub const KINDS: [(&str, &str); 4] = [("Everything", "all"), ("Plays", "plays"), ("Downloads", "downloads"), ("People", "people")];

/// The "Add a person" form.
#[derive(Clone, Default, PartialEq)]
pub struct NewUser {
    pub username: String,
    pub name: String,
    pub password: String,
    pub admin: bool,
}

/// Never print what was typed as a password.
impl std::fmt::Debug for NewUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewUser").field("username", &self.username).field("admin", &self.admin).finish_non_exhaustive()
    }
}

/// A password on its way in a message: it prints as nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Username,
    Name,
}

/// What a second press confirms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Disable,
    Delete,
    SignOutAll,
    /// A new password for someone with an encrypted history: it erases that history.
    Forget,
}

/// A text setting of the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
    Name,
    Library,
    Sleep,
    NavUrl,
    NavUser,
}

/// What an account may be allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Perm {
    Download,
    Import,
    Social,
}

impl Perm {
    pub const ALL: [Perm; 3] = [Perm::Download, Perm::Import, Perm::Social];
    pub fn key(self) -> &'static str {
        match self {
            Perm::Download => "download",
            Perm::Import => "import",
            Perm::Social => "social",
        }
    }
    pub fn words(self) -> (&'static str, &'static str) {
        match self {
            Perm::Download => ("Download music", "Save songs to this server's music folder"),
            Perm::Import => ("Bring playlists over", "From Spotify, Apple Music and YouTube Music"),
            Perm::Social => ("Share and listen together", "Share playlists, see friends and join jams"),
        }
    }
    pub fn of(self, m: May) -> bool {
        match self {
            Perm::Download => m.download,
            Perm::Import => m.import,
            Perm::Social => m.social,
        }
    }
    pub fn set(self, m: MaySet) -> Option<bool> {
        match self {
            Perm::Download => m.download,
            Perm::Import => m.import,
            Perm::Social => m.social,
        }
    }
}

/// The server's settings as they are typed; what differs from the server is what Save sends.
#[derive(Clone, Default, PartialEq)]
pub struct Form {
    pub name: String,
    pub library: String,
    pub sleep: String,
    pub url: String,
    pub user: String,
    pub password: String,
}

impl Form {
    pub fn of(s: &AdminSettings) -> Self {
        Self {
            name: s.name.clone(),
            library: s.library.clone().unwrap_or_default(),
            sleep: s.sleep.clone(),
            url: s.navidrome.url.clone().unwrap_or_default(),
            user: s.navidrome.user.clone().unwrap_or_default(),
            password: String::new(),
        }
    }

    pub fn navidrome(&self) -> serde_json::Value {
        let mut v = json!({ "url": self.url.trim(), "user": self.user.trim() });
        if !self.password.is_empty() {
            v["password"] = json!(self.password);
        }
        v
    }

    /// These, just loaded, with what is typed and not saved yet kept. `saved`: the fields that were just saved, which
    /// show what the server made of them.
    fn over(self, was: &Form, now: Form, saved: &[&str]) -> Form {
        let pick = |key: &str, mine: String, was: &String, now: String| if saved.contains(&key) || mine.trim() == was { now } else { mine };
        Form {
            name: pick("name", self.name, &was.name, now.name),
            library: pick("library", self.library, &was.library, now.library),
            sleep: pick("sleep", self.sleep, &was.sleep, now.sleep),
            url: pick("navidrome", self.url, &was.url, now.url),
            user: pick("navidrome", self.user, &was.user, now.user),
            password: if saved.contains(&"navidrome") { String::new() } else { self.password },
        }
    }

    /// Only what was changed: a value that is locked or untouched is never sent.
    pub fn changes(&self, s: &AdminSettings) -> serde_json::Value {
        let was = Form::of(s);
        let mut v = json!({});
        if self.name.trim() != was.name {
            v["name"] = json!(self.name.trim());
        }
        if self.library.trim() != was.library && !s.library_locked {
            v["library"] = json!(self.library.trim());
        }
        if self.sleep.trim() != was.sleep && !s.sleep_locked {
            v["sleep"] = json!(self.sleep.trim());
        }
        if (self.url.trim() != was.url || self.user.trim() != was.user || !self.password.is_empty()) && !s.navidrome.locked {
            v["navidrome"] = self.navidrome();
        }
        v
    }
}

#[derive(Default)]
pub struct Admin {
    pub settings: Load<AdminSettings>,
    pub form: Form,
    /// What Navidrome said to the last test.
    pub nav_said: Option<(bool, String)>,
    pub tab: Tab,
    pub overview: Load<AdminOverview>,
    pub users: Load<Vec<AdminUser>>,
    /// The user whose page is open, by account.
    pub open: Option<String>,
    pub sessions: Load<Vec<AdminSession>>,
    pub adding: Option<NewUser>,
    /// The name being typed for the open user.
    pub name: Option<String>,
    /// The new password being typed for the open user.
    pub password: Option<String>,
    pub ask: Option<Ask>,
    pub kind: usize,
    pub activity: Load<AdminActivity>,
    pub jobs: Load<Vec<AdminJob>>,
    /// A change is on its way; its buttons wait.
    pub busy: bool,
    /// What the last change said: `true` for an error.
    pub note: Option<(bool, String)>,
}

impl Admin {
    /// Typed passwords, and a question that would use one, go when their page is left.
    pub(crate) fn forget_typed(&mut self) {
        self.password = None;
        self.adding = None;
        self.ask = None;
        self.form.password.clear();
    }

    pub fn user(&self) -> Option<&AdminUser> {
        let id = self.open.as_ref()?;
        self.users.ready()?.iter().find(|u| u.account == *id)
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    /// An answer asked for in session `.0`: dropped when someone else has signed in since.
    For(u64, Box<Msg>),
    Tab(Tab),
    Poll,
    Overview(Result<Box<AdminOverview>, String>),
    Users(Result<Vec<AdminUser>, String>),
    Open(Option<String>),
    Sessions(String, Result<Vec<AdminSession>, String>),
    Add(bool),
    Typed(Field, String),
    AddPassword(Secret),
    AddAdmin(bool),
    Create,
    PasswordStart(bool),
    PasswordTyped(Secret),
    PasswordSave,
    /// Your own: the server's command goes on the clipboard.
    CopyPasswordCommand(String),
    Role(bool),
    /// The first press asks, the second does it.
    Ask(Option<Ask>),
    Confirm,
    Enable,
    SignOut(String),
    /// Another name for the open user.
    NameStart(bool),
    NameTyped(String),
    NameSave,
    RemovePicture,
    /// A change's answer: whose page it was made on, what to say, and whether that user is gone.
    Done(Option<String>, Result<(String, bool), String>),
    Kind(usize),
    More,
    /// The filter it was asked with, the page after which it comes (`None`: the first), and the answer.
    Activity(usize, Option<String>, Result<AdminActivity, String>),
    Jobs(Result<Vec<AdminJob>, String>),
    UndoJob(i64),
    Scan,
    Scanned(Result<String, String>),
    Settings(Result<Box<AdminSettings>, String>),
    /// The server's answer to a change of these settings: what to say, and all of them as they are now.
    Saved(&'static [&'static str], &'static str, Result<Box<AdminSettings>, String>),
    Text(Text, String),
    NavPassword(Secret),
    /// Save what is typed in these fields, and nothing else on the page.
    SaveSettings(&'static [&'static str]),
    /// What a new person may do.
    People(Perm, bool),
    NavTest,
    NavSaid(Result<(bool, String), String>),
    /// What the open person may do; `None` follows the server.
    May(Perm, Option<bool>),
}

fn words<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// The answer to a request: it only counts in the session that asked.
fn back(session: u64, m: Msg) -> Message {
    Message::Admin(Box::new(Msg::For(session, Box::new(m))))
}

impl App {
    /// Load what the open tab shows (on entering the page, and every `POLL_MS` for the dashboard).
    pub(crate) fn admin_enter(&mut self) -> Task<Message> {
        let (c, s) = (self.client().clone(), self.session());
        match self.admin.tab {
            Tab::Dashboard => {
                if !matches!(self.admin.overview, Load::Ready(_)) {
                    self.admin.overview = Load::Loading;
                }
                Task::perform(async move { c.admin_overview().await.map(Box::new).map_err(words) }, move |r| back(s, Msg::Overview(r)))
            }
            Tab::Users => self.admin_users(),
            Tab::Activity => {
                self.admin.activity = Load::Loading;
                let k = self.admin.kind;
                let kind = KINDS[k].1;
                Task::perform(async move { c.admin_activity(kind, None).await.map_err(words) }, move |r| back(s, Msg::Activity(k, None, r)))
            }
            Tab::Downloads => {
                if !matches!(self.admin.jobs, Load::Ready(_)) {
                    self.admin.jobs = Load::Loading;
                }
                Task::perform(async move { c.admin_jobs().await.map_err(words) }, move |r| back(s, Msg::Jobs(r)))
            }
            Tab::Settings => {
                if !matches!(self.admin.settings, Load::Ready(_)) {
                    self.admin.settings = Load::Loading;
                }
                self.admin.nav_said = None;
                // The rows under it (YouTube, proxy, Home) are the server page's own.
                let rows = self.enter_system();
                Task::batch([rows, Task::perform(async move { c.admin_settings().await.map(Box::new).map_err(words) }, move |r| back(s, Msg::Settings(r)))])
            }
        }
    }

    fn admin_users(&mut self) -> Task<Message> {
        if !matches!(self.admin.users, Load::Ready(_)) {
            self.admin.users = Load::Loading;
        }
        let (c, s) = (self.client().clone(), self.session());
        let list = Task::perform(async move { c.admin_users().await.map_err(words) }, move |r| back(s, Msg::Users(r)));
        match self.admin.open.clone() {
            Some(id) => Task::batch([list, self.admin_sessions(id)]),
            None => list,
        }
    }

    fn admin_sessions(&self, id: String) -> Task<Message> {
        let (c, s) = (self.client().clone(), self.session());
        let of = id.clone();
        Task::perform(async move { c.admin_sessions(&id).await.map_err(words) }, move |r| back(s, Msg::Sessions(of.clone(), r)))
    }

    /// Send one change to the open user, then say what happened.
    fn admin_change<F, T>(&mut self, said: String, gone: bool, f: impl FnOnce(Client, String) -> F) -> Task<Message>
    where
        F: Future<Output = Result<T, tapedeck_core::Error>> + Send + 'static,
        T: Send + 'static,
    {
        let Some(id) = self.admin.open.clone() else { return Task::none() };
        if std::mem::replace(&mut self.admin.busy, true) {
            return Task::none();
        }
        self.admin.note = None;
        let (s, of) = (self.session(), Some(id.clone()));
        let work = f(self.client().clone(), id);
        Task::perform(async move { work.await.map(|_| (said, gone)).map_err(words) }, move |r| back(s, Msg::Done(of.clone(), r)))
    }

    pub(crate) fn admin_update(&mut self, m: Msg) -> Task<Message> {
        let (c, s) = (self.client().clone(), self.session());
        match m {
            Msg::For(session, m) => if session == s { self.admin_update(*m) } else { Task::none() },
            Msg::Overview(Err(e)) | Msg::Users(Err(e)) | Msg::Done(_, Err(e)) | Msg::Settings(Err(e)) | Msg::Saved(_, _, Err(e)) | Msg::NavSaid(Err(e))
                if crate::app::signed_out(&e) =>
            {
                self.session_over(crate::app::SIGNED_OUT)
            }
            Msg::Tab(t) => {
                self.admin.forget_typed();
                self.admin.tab = t;
                self.admin.open = None;
                self.admin.adding = None;
                self.admin.note = None;
                self.admin_enter()
            }
            // Only the dashboard keeps itself fresh; a list under the pointer doesn't move by itself.
            Msg::Poll if self.admin.tab == Tab::Dashboard => self.admin_enter(),
            Msg::Poll => Task::none(),
            Msg::Overview(Ok(o)) => {
                let covers: Vec<Track> = o.now_playing.iter().filter_map(|p| p.track.clone()).collect();
                let faces: Vec<Option<String>> = o.now_playing.iter().map(|p| p.user.avatar.clone()).collect();
                self.admin.overview = Load::Ready(*o);
                Task::batch([self.want_covers(covers.iter(), crate::covers::PX_SMALL, true), self.want_faces(faces)])
            }
            Msg::Overview(Err(e)) => {
                if !matches!(self.admin.overview, Load::Ready(_)) {
                    self.admin.overview = Load::Failed(e);
                }
                Task::none()
            }
            Msg::Users(Ok(l)) => {
                let faces = l.iter().map(|u| u.avatar.clone()).collect();
                // Your own name or picture may have been changed here.
                if let (Some(w), Some(me)) = (&mut self.whoami, l.iter().find(|u| u.you)) {
                    w.display_name = Some(me.display_name.clone());
                    w.avatar.clone_from(&me.avatar);
                }
                self.admin.users = Load::Ready(l);
                if self.admin.user().is_none() {
                    self.admin.open = None;
                }
                self.want_faces(faces)
            }
            Msg::Users(Err(e)) => {
                self.admin.users = Load::Failed(e);
                Task::none()
            }
            Msg::Open(id) => {
                self.admin.open = id.clone();
                self.admin.password = None;
                self.admin.name = None;
                self.admin.ask = None;
                self.admin.note = None;
                self.admin.sessions = Load::Loading;
                id.map_or(Task::none(), |id| self.admin_sessions(id))
            }
            Msg::Sessions(of, r) => {
                if self.admin.open.as_ref() == Some(&of) {
                    self.admin.sessions = r.map_or_else(Load::Failed, Load::Ready);
                }
                Task::none()
            }
            Msg::Add(on) => {
                self.admin.adding = on.then(NewUser::default);
                self.admin.note = None;
                Task::none()
            }
            Msg::Typed(f, v) => {
                if let Some(n) = &mut self.admin.adding {
                    match f {
                        // The server takes a-z, 0-9, - and _; upper case is lowered as it is typed.
                        Field::Username => n.username = v.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).take(32).collect(),
                        Field::Name => n.name = v.chars().take(40).collect(),
                    }
                }
                Task::none()
            }
            Msg::AddPassword(p) => {
                if let Some(n) = &mut self.admin.adding {
                    n.password = p.0;
                }
                Task::none()
            }
            Msg::AddAdmin(on) => {
                if let Some(n) = &mut self.admin.adding {
                    n.admin = on;
                }
                Task::none()
            }
            Msg::Create => {
                let Some(n) = self.admin.adding.clone().filter(can_create) else { return Task::none() };
                if std::mem::replace(&mut self.admin.busy, true) {
                    return Task::none();
                }
                self.admin.note = None;
                Task::perform(
                    async move {
                        let role = if n.admin { "admin" } else { "person" };
                        let u = c.admin_create_user(&n.username, &n.password, n.name.trim(), role).await.map_err(words)?;
                        Ok((format!("{} can sign in now, with the username and password you chose.", u.display_name), false))
                    },
                    move |r| back(s, Msg::Done(None, r)),
                )
            }
            Msg::PasswordStart(on) => {
                self.admin.password = on.then(String::new);
                self.admin.ask = None;
                Task::none()
            }
            Msg::PasswordTyped(p) => {
                self.admin.password = Some(p.0);
                self.admin.ask = None;
                Task::none()
            }
            Msg::PasswordSave => {
                let Some(p) = self.admin.password.clone().filter(|p| p.chars().count() >= PASSWORD_MIN) else { return Task::none() };
                // Their history opens only with the old password, so a new one erases it: asked first, and never sent unasked.
                if self.admin.user().is_some_and(|u| u.history_encrypted) {
                    self.admin.ask = Some(Ask::Forget);
                    return Task::none();
                }
                self.admin_change("New password set. They were signed out everywhere.".into(), false, move |c, id| async move { c.admin_set_password(&id, &p, false).await })
            }
            Msg::Role(admin) => {
                let said = if admin { "They can manage this server now." } else { "They no longer manage this server." };
                self.admin_change(said.into(), false, move |c, id| async move { c.admin_change_user(&id, json!({ "role": if admin { "admin" } else { "person" } })).await })
            }
            Msg::Ask(a) => {
                self.admin.ask = a;
                Task::none()
            }
            Msg::Confirm => match self.admin.ask.take() {
                Some(Ask::Disable) => {
                    self.admin_change("Turned off. Nothing of theirs was deleted.".into(), false, |c, id| async move { c.admin_change_user(&id, json!({ "disabled": true })).await })
                }
                Some(Ask::Delete) => {
                    let name = self.admin.user().map_or(String::new(), |u| u.display_name.clone());
                    self.admin_change(format!("{name} was deleted."), true, |c, id| async move { c.admin_delete_user(&id).await })
                }
                Some(Ask::Forget) => {
                    let Some(p) = self.admin.password.clone().filter(|p| p.chars().count() >= PASSWORD_MIN) else { return Task::none() };
                    let said = "New password set. Their listening history and likes were erased, and they were signed out everywhere.";
                    self.admin_change(said.into(), false, move |c, id| async move { c.admin_set_password(&id, &p, true).await })
                }
                Some(Ask::SignOutAll) => self.admin_change("Signed out everywhere.".into(), false, |c, id| async move { c.admin_sign_out(&id, None).await }),
                None => Task::none(),
            },
            Msg::Enable => self.admin_change("Turned on again.".into(), false, |c, id| async move { c.admin_change_user(&id, json!({ "disabled": false })).await }),
            Msg::SignOut(session) => self.admin_change("That device was signed out.".into(), false, |c, id| async move { c.admin_sign_out(&id, Some(&session)).await }),
            Msg::Done(of, r) => {
                self.admin.busy = false;
                // The answer to a change on a page that has been left since: only the list is news.
                let here = of == self.admin.open;
                match r {
                    Ok((said, gone)) => {
                        if here {
                            self.admin.adding = None;
                            self.admin.name = None;
                            self.admin.password = None;
                            self.admin.ask = None;
                            if gone {
                                self.admin.open = None;
                            }
                            self.admin.note = Some((false, said));
                        }
                        if self.admin.tab == Tab::Users { self.admin_users() } else { self.admin_enter() }
                    }
                    Err(e) => {
                        self.admin.note = Some((true, e));
                        Task::none()
                    }
                }
            }
            // Not `Done`: whatever is open or half typed on another tab by now is not this one's.
            Msg::Scanned(r) => {
                self.admin.note = Some(r.map_or_else(|e| (true, e), |said| (false, said)));
                if self.admin.tab == Tab::Users { Task::none() } else { self.admin_enter() }
            }
            Msg::NameStart(on) => {
                self.admin.name = on.then(|| self.admin.user().map_or(String::new(), |u| u.display_name.clone()));
                self.admin.ask = None;
                Task::none()
            }
            Msg::NameTyped(v) => {
                self.admin.name = Some(v.chars().take(40).collect());
                Task::none()
            }
            Msg::NameSave => {
                let Some(n) = self.admin.name.clone().map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()) else { return Task::none() };
                self.admin_change("Name changed.".into(), false, move |c, id| async move { c.admin_change_user(&id, json!({ "display_name": n })).await })
            }
            Msg::CopyPasswordCommand(command) => Task::batch([iced::clipboard::write(command), self.toast("Command copied".into())]),
            Msg::RemovePicture => self.admin_change("Picture removed.".into(), false, |c, id| async move { c.admin_remove_avatar(&id).await }),
            Msg::Kind(k) => {
                self.admin.kind = k.min(KINDS.len() - 1);
                self.admin_enter()
            }
            Msg::More => {
                let Some(next) = self.admin.activity.ready().and_then(|a| a.next.clone()) else { return Task::none() };
                let k = self.admin.kind;
                let kind = KINDS[k].1;
                let after = next.clone();
                Task::perform(async move { c.admin_activity(kind, Some(&next)).await.map_err(words) }, move |r| back(s, Msg::Activity(k, Some(after.clone()), r)))
            }
            // Another filter was picked meanwhile, or this page is on the list already (a double click on Show older).
            Msg::Activity(k, _, _) if k != self.admin.kind => Task::none(),
            Msg::Activity(_, Some(after), _) if self.admin.activity.ready().is_none_or(|a| a.next.as_ref() != Some(&after)) => Task::none(),
            Msg::Activity(_, after, Ok(mut a)) => {
                if after.is_some() && let Load::Ready(have) = &mut self.admin.activity {
                    have.activity.append(&mut a.activity);
                    have.next = a.next;
                } else {
                    self.admin.activity = Load::Ready(a);
                }
                Task::none()
            }
            Msg::Activity(_, _, Err(e)) => {
                self.admin.activity = Load::Failed(e);
                Task::none()
            }
            Msg::Jobs(r) => {
                self.admin.jobs = r.map_or_else(Load::Failed, Load::Ready);
                Task::none()
            }
            Msg::Settings(Ok(new)) => {
                self.admin_shows(*new, &[]);
                Task::none()
            }
            Msg::Saved(fields, said, r) => {
                self.admin.busy = false;
                let here = self.admin.tab == Tab::Settings;
                match r {
                    Ok(new) => self.admin_shows(*new, fields),
                    Err(e) if here => self.admin.note = Some((true, e)),
                    Err(e) => return self.toast(e),
                }
                if here && self.admin.note.is_none() {
                    self.admin.note = Some((false, said.to_owned()));
                }
                Task::none()
            }
            Msg::Settings(Err(e)) => {
                self.admin.settings = Load::Failed(e);
                Task::none()
            }
            Msg::Text(which, v) => {
                if matches!(which, Text::NavUrl | Text::NavUser) {
                    self.admin.nav_said = None;
                }
                let f = &mut self.admin.form;
                *match which {
                    Text::Name => &mut f.name,
                    Text::Library => &mut f.library,
                    Text::Sleep => &mut f.sleep,
                    Text::NavUrl => &mut f.url,
                    Text::NavUser => &mut f.user,
                } = v;
                self.admin.note = None;
                Task::none()
            }
            Msg::NavPassword(p) => {
                self.admin.form.password = p.0;
                self.admin.nav_said = None;
                Task::none()
            }
            Msg::SaveSettings(fields) => {
                let Some(mut change) = self.admin.settings.ready().map(|s| self.admin.form.changes(s)) else { return Task::none() };
                if let Some(o) = change.as_object_mut() {
                    o.retain(|k, _| fields.contains(&k.as_str()));
                }
                self.admin_set(change, fields, "Saved.")
            }
            Msg::People(p, on) => self.admin_set(json!({ "people": { p.key(): on } }), &[], "Saved. It counts for everyone without a setting of their own."),
            Msg::NavTest => {
                self.admin.nav_said = None;
                self.admin.busy = true;
                let body = self.admin.form.navidrome();
                Task::perform(async move { c.admin_test_navidrome(body).await.map_err(words) }, move |r| back(s, Msg::NavSaid(r)))
            }
            Msg::NavSaid(r) => {
                self.admin.busy = false;
                self.admin.nav_said = Some(r.unwrap_or_else(|e| (false, e)));
                Task::none()
            }
            Msg::May(p, on) => self.admin_change("Saved.".into(), false, move |c, id| async move { c.admin_change_user(&id, json!({ "may": { p.key(): on } })).await }),
            // The list loads again when the undo has answered (`Message::Undone`).
            Msg::UndoJob(id) => self.update(Message::UndoJob(id)),
            Msg::Scan => {
                self.admin.note = None;
                Task::perform(
                    async move {
                        let v = c.admin_scan().await.map_err(words)?;
                        Ok(match v["navidrome"].as_str() {
                            Some("started") => "Navidrome is looking for new files.".to_owned(),
                            Some("failed") => "The folder is being measured, but Navidrome did not answer.".to_owned(),
                            _ => "The music folder is being measured.".to_owned(),
                        })
                    },
                    move |r: Result<_, String>| back(s, Msg::Scanned(r)),
                )
            }
        }
    }

    /// Change the server's settings; the answer replaces what is shown.
    fn admin_set(&mut self, change: serde_json::Value, fields: &'static [&'static str], said: &'static str) -> Task<Message> {
        if change.as_object().is_none_or(|o| o.is_empty()) || std::mem::replace(&mut self.admin.busy, true) {
            return Task::none();
        }
        self.admin.note = None;
        let (c, s) = (self.client().clone(), self.session());
        Task::perform(async move { c.admin_change_settings(change).await.map(Box::new).map_err(words) }, move |r| back(s, Msg::Saved(fields, said, r)))
    }

    /// Show the server's settings as they are now; `saved`: the fields this came from.
    fn admin_shows(&mut self, new: AdminSettings, saved: &[&str]) {
        let mine = std::mem::take(&mut self.admin.form);
        self.admin.form = match self.admin.settings.ready() {
            Some(was) => mine.over(&Form::of(was), Form::of(&new), saved),
            None => Form::of(&new),
        };
        if let Some(w) = &mut self.whoami {
            w.server_name = Some(new.name.clone());
        }
        self.admin.settings = Load::Ready(new);
    }

    fn want_faces(&mut self, faces: Vec<Option<String>>) -> Task<Message> {
        let t: Vec<Track> = faces.into_iter().filter(Option::is_some).map(|cover| Track { cover, ..Default::default() }).collect();
        self.want_covers(t.iter(), PX_SHELF, true)
    }
}

/// The form has what the server needs.
pub fn can_create(n: &NewUser) -> bool {
    n.username.starts_with(|c: char| c.is_ascii_alphanumeric()) && n.password.chars().count() >= PASSWORD_MIN
}

/// "3.4 GB" (decimal, as macOS counts).
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u < 2 || v >= 100.0 { format!("{v:.0} {}", UNITS[u]) } else { format!("{v:.1} {}", UNITS[u]) }
}

/// "3 days", "5 hr", "12 min": how long the server has been up.
pub fn up_for(secs: f64) -> String {
    let m = (secs / 60.0) as u64;
    match (m / 1440, m / 60) {
        (0, 0) => format!("{m} min"),
        (0, h) => format!("{h} hr"),
        (1, _) => "1 day".to_owned(),
        (d, _) => format!("{d} days"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_times_read_well() {
        assert_eq!((bytes(0), bytes(1500), bytes(73_400_320_000), bytes(340_000_000_000)), ("0 B".into(), "2 KB".into(), "73.4 GB".into(), "340 GB".into()));
        assert_eq!((up_for(60.0 * 12.0), up_for(3600.0 * 5.0), up_for(86400.0), up_for(86400.0 * 3.4)), ("12 min".into(), "5 hr".into(), "1 day".into(), "3 days".into()));
    }

    #[test]
    fn a_new_person_needs_a_username_and_a_real_password() {
        let n = |u: &str, p: &str| NewUser { username: u.into(), password: p.into(), ..Default::default() };
        assert!(can_create(&n("sara", "sixsix")));
        assert!(!can_create(&n("sara", "five5")) && !can_create(&n("", "sixsix")) && !can_create(&n("-x", "sixsix")));
    }

    /// Save sends what was changed and nothing else: never a locked value, and a password only when one was typed.
    #[test]
    fn only_changes_are_sent() {
        let s = AdminSettings { name: "Home".into(), library: Some("/music".into()), sleep: "3-8".into(), sleep_locked: true, ..Default::default() };
        let mut f = Form::of(&s);
        assert_eq!(f.changes(&s), json!({}));
        f.name = " Living room ".into();
        f.sleep = "1-2".into();
        assert_eq!(f.changes(&s), json!({ "name": "Living room" }));
        f.url = "http://nas:4533".into();
        assert_eq!(f.changes(&s)["navidrome"], json!({ "url": "http://nas:4533", "user": "" }));
        f.password = "hunter22".into();
        assert_eq!(f.changes(&s)["navidrome"]["password"], "hunter22");
    }

    #[test]
    fn passwords_never_print() {
        let n = NewUser { username: "sara".into(), password: "hunter22".into(), ..Default::default() };
        let all = format!("{n:?} {:?} {:?}", Msg::AddPassword(Secret("hunter22".into())), Msg::PasswordTyped(Secret("hunter22".into())));
        assert!(all.contains("sara") && !all.contains("hunter22"), "{all}");
    }
}
