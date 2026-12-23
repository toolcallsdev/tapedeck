//! The admin dashboard (owner and admins), laid out as Jellyfin's and Navidrome's: a first screen that says how the
//! server is doing and who is listening, then users, activity and downloads.

use super::El;
use super::detail::plain_scroll;
use super::parts::empty;
use super::settings::{act, boxed, group, opt, sect, set_row};
use crate::admin::{Ask, Field, KINDS, Msg, PASSWORD_MIN, Perm, Secret, Tab, Text, bytes, can_create, up_for};
use crate::app::{App, Load, Message};
use crate::covers::PX_SMALL;
use crate::fx::{self, TabsLook};
use crate::theme::{self as th, icon};
use crate::when;
use crate::widgets::{self as w, Pill, Tone};
use iced::widget::{Space, column, container, row, text_input};
use iced::{Color, Length, Padding};
use tapedeck_core::{AdminDisk, AdminEntry, AdminJob, AdminOverview, AdminPlaying, AdminSession, AdminUser};

fn go(m: Msg) -> Message {
    Message::Admin(Box::new(m))
}

fn ago(at: Option<f64>) -> String {
    match at {
        None => "Not seen yet".to_owned(),
        Some(t) => {
            let s = when::now_secs() - t;
            if s < 120.0 { "Just now".to_owned() } else { when::ago(s) }
        }
    }
}

fn role_word(r: &str) -> &'static str {
    match r {
        "owner" => "Owner",
        "admin" => "Admin",
        _ => "Person",
    }
}

/// A number with its name under it.
fn stat<'a>(value: String, name: &'a str, line: String) -> El<'a> {
    let body = column![
        w::t(name, th::LABEL, th::TEXT_2),
        Space::new().height(th::S6),
        w::one(value, th::TOP_RESULT, th::TEXT),
        w::one(line, th::SECONDARY, th::TEXT_2),
    ];
    container(body).padding(th::S16).width(Length::Fill).style(w::surface(th::FILL_1, None, th::R_CARD)).into()
}

fn field<'a>(hint: &str, value: impl AsRef<str>, on: impl Fn(String) -> Message + 'a, secret: bool, submit: Message) -> El<'a> {
    text_input(hint, value.as_ref())
        .on_input(on)
        .on_submit(submit)
        .secure(secret)
        .size(th::BODY.size)
        .font(th::SANS)
        .padding([th::FIELD_PAD_Y, th::S12])
        .style(super::field_style)
        .into()
}

impl App {
    pub(crate) fn admin_view(&self) -> El<'_> {
        let a = &self.admin;
        let tabs = fx::tabs(
            Tab::ALL.iter().map(|&t| (t.label(), Some(go(Msg::Tab(t))))),
            Tab::ALL.iter().position(|&t| t == a.tab).unwrap_or(0),
            TabsLook::Chips,
        );
        let mut head = column![w::t(self.whoami.as_ref().and_then(|w| w.server_name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Your server".to_owned()), th::PAGE_TITLE, th::TEXT), Space::new().height(th::S16), tabs];
        if let Some((bad, said)) = &a.note {
            let ink = if *bad { th::DANGER } else { th::ACCENT };
            let g = if *bad { icon::WARNING } else { icon::CHECK };
            head = head.push(Space::new().height(th::S16)).push(row![w::ico(g, th::ICON_SM, ink), w::t(said.as_str(), th::BODY, ink)].spacing(th::S8).align_y(iced::Center));
        }
        let body: El<'_> = match a.tab {
            Tab::Dashboard => match &a.overview {
                Load::Ready(o) => self.admin_dashboard(o),
                Load::Failed(e) => return self.failure(e, go(Msg::Tab(Tab::Dashboard))),
                _ => self.skeleton_rows(th::SKEL_ROWS),
            },
            Tab::Users => match (&a.users, a.user()) {
                (_, Some(u)) => self.admin_user(u),
                (Load::Ready(l), _) => self.admin_users_list(l),
                (Load::Failed(e), _) => return self.failure(e, go(Msg::Tab(Tab::Users))),
                _ => self.skeleton_rows(th::SKEL_ROWS),
            },
            Tab::Activity => self.admin_activity(),
            Tab::Downloads => match &a.jobs {
                Load::Ready(l) if l.is_empty() => w::t("Nothing has been downloaded or imported yet.", th::BODY, th::TEXT_2).into(),
                Load::Ready(l) => boxed(l.iter().map(|j| admin_job(j)).collect()),
                Load::Failed(e) => return self.failure(e, go(Msg::Tab(Tab::Downloads))),
                _ => self.skeleton_rows(th::SKEL_ROWS),
            },
            Tab::Settings => self.admin_settings(),
        };
        plain_scroll(container(column![head, Space::new().height(th::S24), body, Space::new().height(self.list_bottom())]).padding(Padding {
            top: th::S24,
            right: th::PANEL_INSET_R,
            bottom: 0.0,
            left: th::PANEL_INSET_L,
        }))
    }

    // ------------------------------------------------------------ settings

    /// The server's own settings, laid out as a person's are: headings, and rows with the control on the right.
    fn admin_settings(&self) -> El<'_> {
        let a = &self.admin;
        let free = !a.busy;
        let mut c = column![].max_width(th::SETTINGS_W);
        match &a.settings {
            Load::Ready(s) => {
                let f = &a.form;
                let text = |hint: &'static str, v: &'_ str, which: Text| -> El<'_> {
                    container(field(hint, v.to_owned(), move |v| go(Msg::Text(which, v)), false, go(Msg::SaveSettings(match which {
                        Text::Name => &["name"],
                        Text::Library => &["library"],
                        Text::Sleep => &["sleep"],
                        Text::NavUrl | Text::NavUser => &["navidrome"],
                    })))).width(th::ADMIN_FIELD_W).into()
                };
                // Shown, not offered: the value comes from the environment the server was started with.
                let locked = |v: &str| -> El<'_> { column![w::t(v.to_owned(), th::BODY, th::TEXT_2), w::t("Set where the server starts", th::SECONDARY, th::TEXT_3)].align_x(iced::Alignment::End).into() };
                let save = |keys: &'static [&'static str]| -> El<'_> {
                    let changes = f.changes(s);
                    let any = keys.iter().any(|k| !changes[*k].is_null());
                    act("Save", (free && any).then(|| go(Msg::SaveSettings(keys))))
                };
                c = c.push(group("Server", vec![opt(
                    "Name",
                    Some("Everyone who signs in here sees it".to_owned()),
                    row![text("My server", &f.name, Text::Name), save(&["name"])].spacing(th::S8).align_y(iced::Center).into(),
                )]));
                c = c.push(group(
                    "What people may do",
                    Perm::ALL
                        .iter()
                        .map(|&p| {
                            let (title, line) = p.words();
                            let on = p.of(s.people);
                            opt(title, Some(line.to_owned()), w::toggle(on, free.then(|| go(Msg::People(p, !on)))))
                        })
                        .collect(),
                ));
                let folder = if s.library_ok { "Downloads are saved here" } else { "This folder can't be written to" };
                c = c.push(group("Music", vec![
                    opt("Music folder", Some(folder.to_owned()), if s.library_locked { locked(&f.library) } else if self.whoami.as_ref().and_then(|w| w.role.as_deref()) != Some("owner") {
                        column![w::t(f.library.clone(), th::BODY, th::TEXT_2), w::t("Only the owner can change it", th::SECONDARY, th::TEXT_3)].align_x(iced::Alignment::End).into()
                    } else { row![text("/path/to/music", &f.library, Text::Library), save(&["library"])].spacing(th::S8).align_y(iced::Center).into() }),
                    opt("Pause between downloads", Some("Seconds, as a range. It keeps YouTube friendly".to_owned()), if s.sleep_locked { locked(&f.sleep) } else { row![text("3-8", &f.sleep, Text::Sleep), save(&["sleep"])].spacing(th::S8).align_y(iced::Center).into() }),
                ]));
                let mut nav = vec![opt("Navidrome", Some("Optional. It plays your downloaded files in other apps, and looks for new ones after each download".to_owned()), Space::new().into())];
                if s.navidrome.locked {
                    nav.push(opt("Address", None, locked(&f.url)));
                } else {
                    nav.push(opt("Address", None, text("http://192.168.1.20:4533", &f.url, Text::NavUrl)));
                    nav.push(opt("Admin user", None, text("admin", &f.user, Text::NavUser)));
                    let hint = if s.navidrome.has_password { "Saved. Type to change it" } else { "Password" };
                    let pass = container(field(hint, f.password.clone(), |v| go(Msg::NavPassword(Secret(v))), true, go(Msg::SaveSettings(&["navidrome"])))).width(th::ADMIN_FIELD_W);
                    nav.push(opt("Password", None, pass.into()));
                    // The saved password is never sent to another address.
                    let new_place = f.url.trim() != s.navidrome.url.as_deref().unwrap_or_default() && !f.url.trim().is_empty() && f.password.is_empty();
                    let said: El<'_> = match &a.nav_said {
                        _ if new_place => w::t("Type the password for this address too", th::SECONDARY, th::TEXT_2).into(),
                        Some((ok, line)) => w::t(line.as_str(), th::SECONDARY, if *ok { th::ACCENT } else { th::DANGER }).into(),
                        None => Space::new().into(),
                    };
                    nav.push(
                        row![container(said).width(Length::Fill), act("Test", (free && !new_place && !f.url.trim().is_empty()).then(|| go(Msg::NavTest))), if new_place { act("Save", None) } else { save(&["navidrome"]) }]
                            .spacing(th::S8)
                            .align_y(iced::Center)
                            .into(),
                    );
                }
                c = c.push(group("Other music apps", nav));
            }
            Load::Failed(e) => {
                let line = if e.contains("not found") || e.contains("404") { "This server can't change these settings yet. Update it to get them.".to_owned() } else { format!("These settings didn't load: {e}") };
                c = c.push(w::t(line, th::BODY, th::TEXT_2)).push(Space::new().height(th::SECTION_GAP));
            }
            _ => return self.skeleton_rows(th::SKEL_ROWS),
        }
        if let Load::Ready(st) = &self.status {
            c = c.push(group("YouTube", self.youtube_rows(st)));
            if let Some(rows) = self.proxy_rows(st) {
                c = c.push(group("Connection", rows));
            }
        }
        container(c).center_x(Length::Fill).into()
    }

    // ------------------------------------------------------------ dashboard

    fn admin_dashboard<'a>(&'a self, o: &'a AdminOverview) -> El<'a> {
        let c = &o.counts;
        let n = |v: u64| super::profile::grouped(v);
        let listening = match o.now_playing.len() {
            0 => "Nobody is listening".to_owned(),
            1 => "1 listening now".to_owned(),
            k => format!("{k} listening now"),
        };
        let off = if c.disabled > 0 { format!(", {} turned off", c.disabled) } else { String::new() };
        let stats = [
            stat(n(u64::from(c.users)), "People", format!("{listening}{off}")),
            stat(n(c.plays_week), "Plays this week", format!("{} today", n(c.plays_day))),
            stat(n(c.songs), "Songs downloaded", format!("{} albums, {} artists", n(c.albums), n(c.artists))),
            stat(
                o.storage.library_bytes.map_or("\u{2013}".to_owned(), bytes),
                "Music on disk",
                match o.storage.library_disk {
                    Some(d) => format!("{} free", bytes(d.free)),
                    None if o.storage.measuring => "Measuring\u{2026}".to_owned(),
                    None => "The music folder can't be read".to_owned(),
                },
            ),
        ];
        // Four across, or two by two in a narrow page.
        let per = if self.panel_width() >= th::ADMIN_WIDE { 4 } else { 2 };
        let mut grid = column![].spacing(th::S12);
        let mut it = stats.into_iter();
        while let Some(first) = it.next() {
            let line = std::iter::once(first).chain(it.by_ref().take(per - 1));
            grid = grid.push(row(line).spacing(th::S12));
        }

        let playing: El<'a> = if o.now_playing.is_empty() {
            w::t("Songs show here while someone plays them.", th::BODY, th::TEXT_2).into()
        } else {
            boxed(o.now_playing.iter().map(|p| self.admin_playing(p)).collect())
        };
        let nav = &o.navidrome;
        let (nav_chip, nav_line) = match (nav.configured, nav.reachable) {
            (false, _) => (w::chip(None, "Not set up", Tone::Plain), "Optional: plays your files in other apps".to_owned()),
            (_, Some(true)) => (
                w::chip(Some(icon::CHECK), if nav.scanning == Some(true) { "Scanning" } else { "Connected" }, Tone::Ok),
                format!("{} songs{}", n(nav.songs.unwrap_or(0)), nav.version.as_ref().map(|v| format!(" \u{b7} version {v}")).unwrap_or_default()),
            ),
            (_, Some(false)) => (w::chip(Some(icon::WARNING), "No answer", Tone::Bad), nav.error.clone().unwrap_or_default()),
            (_, None) => (w::chip(None, "Checking", Tone::Plain), String::new()),
        };
        let yt = match o.youtube.reachable {
            Some(true) => w::chip(Some(icon::CHECK), "Reachable", Tone::Ok),
            Some(false) => w::chip(Some(icon::WARNING), "Refusing", Tone::Bad),
            None => w::chip(None, "Not tried yet", Tone::Plain),
        };
        let some = |s: String| (!s.is_empty()).then_some(s);
        let mut health = vec![
            set_row(icon::HARD_DRIVES, "Tapedeck", some(format!("{} \u{b7} up {}", o.server.system, up_for(o.server.uptime))), w::t(o.server.version.as_str(), th::BODY, th::TEXT_2).into()),
            set_row(icon::YOUTUBE, "YouTube audio", some(o.server.yt_dlp.as_ref().map(|v| format!("yt-dlp {v}")).unwrap_or_default()), yt),
            set_row(icon::VINYL, "Navidrome", some(nav_line), nav_chip),
        ];
        let disk = |name: &'static str, d: AdminDisk| {
            let used = d.total.saturating_sub(d.free);
            set_row(icon::HARD_DRIVES, name, Some(format!("{} used of {}", bytes(used), bytes(d.total))), meter(used as f32 / d.total.max(1) as f32))
        };
        if let Some(d) = o.storage.library_disk {
            health.push(disk(if o.storage.same_disk { "Disk" } else { "Music disk" }, d));
        }
        if let Some(d) = o.storage.data_disk.filter(|_| !o.storage.same_disk) {
            health.push(disk("Database disk", d));
        }
        let missing = o.storage.missing.unwrap_or(0);
        let line = if missing > 0 { format!("{} no longer on disk", super::profile::plural(missing as usize, "downloaded song")) } else { "Look for new files and measure the folder again".to_owned() };
        let scan = w::pill(None, if o.storage.measuring { "Scanning\u{2026}" } else { "Scan now" }, &[], Pill::Secondary, true, (!o.storage.measuring).then(|| go(Msg::Scan)));
        health.push(set_row(icon::REFRESH, "Music folder", Some(line), scan));

        let recent: El<'a> = if o.activity.is_empty() {
            w::t("Nothing has happened yet.", th::BODY, th::TEXT_2).into()
        } else {
            column(o.activity.iter().map(|e| self.admin_line(e))).into()
        };
        let more = super::discover::show_all(Some(go(Msg::Tab(Tab::Activity))));
        let recent = column![
            row![w::t("Recent activity", th::SECTION, th::TEXT), Space::new().width(Length::Fill), more].align_y(iced::Center),
            Space::new().height(th::S12),
            recent,
        ];
        let listening = sect("Listening now", None, playing);
        let server = sect("Server", None, boxed(health));
        let parts: El<'a> = if self.panel_width() >= th::ADMIN_WIDE {
            row![column![listening, recent].width(Length::FillPortion(1)), container(server).width(Length::FillPortion(1))].spacing(th::SETTINGS_GAP).into()
        } else {
            column![listening, server, recent].into()
        };
        column![grid, Space::new().height(th::S28), parts].into()
    }

    fn admin_playing<'a>(&'a self, p: &'a AdminPlaying) -> El<'a> {
        let art = match &p.track {
            Some(t) => self.cover_of(t, PX_SMALL, th::COVER_ROW, th::R_COVER_SM),
            None => super::shell::tile_art(icon::EYE_SLASH, th::FILL_2.into(), th::COVER_ROW),
        };
        let (song, artist) = match &p.track {
            Some(t) => (t.title.clone(), t.artist_line()),
            None if p.user.history_encrypted => ("Listening privately".to_owned(), "Their history is encrypted".to_owned()),
            None => ("Private".to_owned(), "Hidden by the owner".to_owned()),
        };
        let who = column![w::one(p.user.display_name.as_str(), th::TILE, th::TEXT), w::one(p.device.as_str(), th::SECONDARY, th::TEXT_2)].width(Length::FillPortion(2));
        let what = column![w::one(song, th::TITLE, th::TEXT), w::one(artist, th::SECONDARY, th::TEXT_2)].width(Length::FillPortion(3));
        let face = self.avatar_of(p.user.avatar.clone(), Some(&p.user.display_name), th::COVER_ROW, th::AVATAR_T);
        container(row![face, who, art, what, fx::bars(true)].spacing(th::S12).align_y(iced::Center))
            .center_y(th::ACTIVITY_ROW)
            .padding([0.0, th::SETTINGS_PAD_X])
            .into()
    }

    // ------------------------------------------------------------ users

    fn admin_users_list<'a>(&'a self, l: &'a [AdminUser]) -> El<'a> {
        let a = &self.admin;
        let top: El<'a> = match &a.adding {
            None => {
                let line = format!("{} on this server", if l.len() == 1 { "1 person".to_owned() } else { format!("{} people", l.len()) });
                row![w::t(line, th::BODY, th::TEXT_2), Space::new().width(Length::Fill), w::pill(Some(icon::PLUS), "Add a person", &[], Pill::Primary, false, Some(go(Msg::Add(true))))]
                    .align_y(iced::Center)
                    .into()
            }
            Some(n) => {
                let ok = can_create(n) && !a.busy;
                let owner = self.whoami.as_ref().and_then(|w| w.role.as_deref()) == Some("owner");
                let mut form = column![
                    w::t("Add a person", th::PANEL_TITLE, th::TEXT),
                    w::t("They sign in with this username and password on the web, the Mac app or their phone.", th::SECONDARY, th::TEXT_2),
                    row![
                        field("Username", &n.username, |v| go(Msg::Typed(Field::Username, v)), false, go(Msg::Create)),
                        field("Name (optional)", &n.name, |v| go(Msg::Typed(Field::Name, v)), false, go(Msg::Create)),
                        field("Password, 6 characters or more", &n.password, |v| go(Msg::AddPassword(Secret(v))), true, go(Msg::Create)),
                    ]
                    .spacing(th::S8),
                ]
                .spacing(th::S12);
                // Only the owner can make admins.
                let role: El<'a> = if owner {
                    row![w::toggle(n.admin, Some(go(Msg::AddAdmin(!n.admin)))), w::t("Can manage this server", th::BODY, th::TEXT)].spacing(th::S12).align_y(iced::Center).into()
                } else {
                    Space::new().into()
                };
                form = form.push(
                    row![
                        role,
                        Space::new().width(Length::Fill),
                        w::pill(None, "Cancel", &[], Pill::Ghost, false, Some(go(Msg::Add(false)))),
                        w::pill(None, if a.busy { "Adding\u{2026}" } else { "Add" }, &[], Pill::Primary, false, ok.then(|| go(Msg::Create))),
                    ]
                    .spacing(th::S8)
                    .align_y(iced::Center),
                );
                container(form).padding(th::S16).width(Length::Fill).style(w::surface(th::FILL_1, None, th::R_CARD)).into()
            }
        };
        let label = |s: &'a str, portion: u16| container(w::t(s, th::LABEL_SM, th::TEXT_3)).width(Length::FillPortion(portion));
        let head = row![Space::new().width(th::COVER_ROW), label("Name", 6), label("Role", 2), label("Last seen", 3), label("This week", 3), label("Devices", 2)]
            .spacing(th::S14)
            .padding([th::S8, th::S12]);
        let rows = l.iter().map(|u| {
            let ink = if u.disabled { th::TEXT_3 } else { th::TEXT };
            let sub = u.username.as_ref().map_or("No sign-in yet".to_owned(), |n| format!("@{n}"));
            let cell = |s: String, portion: u16| container(w::one(s, th::BODY, th::TEXT_2)).width(Length::FillPortion(portion));
            let role: El<'a> = if u.disabled {
                w::chip(None, "Turned off", Tone::Warn)
            } else {
                w::chip(None, role_word(&u.role), if u.role == "person" { Tone::Plain } else { Tone::Ok })
            };
            let name = if u.you { format!("{} (you)", u.display_name) } else { u.display_name.clone() };
            let r = row![
                self.avatar_of(u.avatar.clone(), Some(&u.display_name), th::COVER_ROW, th::AVATAR_T),
                column![w::one(name, th::TITLE, ink), w::one(sub, th::SECONDARY, th::TEXT_2)].width(Length::FillPortion(6)),
                container(role).width(Length::FillPortion(2)),
                cell(ago(u.last_seen), 3),
                cell(u.plays_week.map_or("Private".to_owned(), |n| super::profile::plural(n as usize, "play")), 3),
                cell(u.sessions.to_string(), 2),
            ]
            .spacing(th::S14)
            .align_y(iced::Center);
            w::list_row(container(r).center_y(th::ACTIVITY_ROW).padding([0.0, th::S12]), false, go(Msg::Open(Some(u.account.clone()))))
        });
        column![top, Space::new().height(th::S16), head, super::parts::rule(), column(rows)].into()
    }

    fn admin_user<'a>(&'a self, u: &'a AdminUser) -> El<'a> {
        let a = &self.admin;
        let back = fx::press(row![w::ico(icon::CARET_LEFT, th::ICON_SM, th::TEXT_2), w::t("Users", th::LABEL, th::TEXT_2)].spacing(th::S4).align_y(iced::Center), Some(go(Msg::Open(None))));
        let n = |v: u64| super::profile::grouped(v);
        let heard = match (u.plays, u.minutes) {
            (Some(p), Some(m)) => format!("{} plays \u{b7} {} minutes", n(p), n(m)),
            _ => "listens privately".to_owned(),
        };
        let facts = format!(
            "{} \u{b7} joined {} \u{b7} {heard} \u{b7} {} playlists \u{b7} {} downloads",
            u.username.as_ref().map_or("No sign-in yet".to_owned(), |v| format!("@{v}")),
            u.created.map_or("before this was kept".to_owned(), |t| when::ago(when::now_secs() - t)),
            u.playlists,
            n(u.downloads),
        );
        let head = row![
            self.avatar_of(u.avatar.clone(), Some(&u.display_name), th::AVATAR_LG, th::AVATAR_LG_T),
            column![
                row![w::t(u.display_name.as_str(), th::PAGE_TITLE, th::TEXT), w::chip(None, role_word(&u.role), if u.role == "person" { Tone::Plain } else { Tone::Ok })]
                    .spacing(th::S12)
                    .align_y(iced::Center),
                Space::new().height(th::S4),
                w::t(facts, th::BODY, th::TEXT_2),
            ]
            .width(Length::Fill),
        ]
        .spacing(th::S20)
        .align_y(iced::Center);

        let free = !a.busy;
        let mut rows: Vec<El<'a>> = Vec::new();
        if u.can.edit {
            match &a.name {
                None => rows.push(set_row(
                    icon::USER,
                    "Name",
                    Some(u.display_name.clone()),
                    w::pill(None, "Change", &[], Pill::Secondary, true, free.then(|| go(Msg::NameStart(true)))),
                )),
                Some(n) => rows.push(
                    container(
                        row![
                            field("Name", n, |v| go(Msg::NameTyped(v)), false, go(Msg::NameSave)),
                            w::pill(None, "Cancel", &[], Pill::Ghost, false, Some(go(Msg::NameStart(false)))),
                            w::pill(None, "Save", &[], Pill::Primary, false, (free && !n.trim().is_empty()).then(|| go(Msg::NameSave))),
                        ]
                        .spacing(th::S8)
                        .align_y(iced::Center),
                    )
                    .padding(th::S12)
                    .into(),
                ),
            }
            if u.avatar.is_some() {
                rows.push(set_row(icon::CAMERA, "Picture", Some("They can choose another one".to_owned()), w::pill(None, "Remove", &[], Pill::Secondary, true, free.then(|| go(Msg::RemovePicture)))));
            }
        }
        if u.can.password {
            match &a.password {
                None => rows.push(set_row(
                    icon::PENCIL,
                    "Password",
                    Some(if u.history_encrypted {
                        "A new one erases their encrypted listening history and likes: only their own password opens those".to_owned()
                    } else {
                        "A new one signs them out everywhere".to_owned()
                    }),
                    w::pill(None, "Set a new password", &[], Pill::Secondary, true, free.then(|| go(Msg::PasswordStart(true)))),
                )),
                Some(_) if a.ask == Some(Ask::Forget) => rows.push(set_row(
                    icon::WARNING,
                    "Erase their history?",
                    Some(format!("{}'s listening history, likes and turned-down songs go for good. Nobody can bring them back", u.display_name)),
                    row![
                        w::pill(None, "Cancel", &[], Pill::Ghost, true, Some(go(Msg::Ask(None)))),
                        w::pill(None, "Erase, and set the password", &[], Pill::GhostDanger, true, free.then(|| go(Msg::Confirm))),
                    ]
                    .spacing(th::S8)
                    .into(),
                )),
                Some(p) => {
                    let ok = free && p.chars().count() >= PASSWORD_MIN;
                    let f = field("New password, 6 characters or more", p, |v| go(Msg::PasswordTyped(Secret(v))), true, go(Msg::PasswordSave));
                    rows.push(
                        container(
                            row![
                                f,
                                w::pill(None, "Cancel", &[], Pill::Ghost, false, Some(go(Msg::PasswordStart(false)))),
                                w::pill(None, "Save", &[], Pill::Primary, false, ok.then(|| go(Msg::PasswordSave))),
                            ]
                            .spacing(th::S8)
                            .align_y(iced::Center),
                        )
                        .padding(th::S12)
                        .into(),
                    );
                }
            }
        }
        if let Some(command) = u.password_command.as_ref().filter(|_| false) {
            rows.push(set_row(
                icon::PENCIL,
                "Password",
                Some("To set a new one, paste this command in a terminal on the server".to_owned()),
                w::pill(Some(icon::COPY), "Copy command", &[], Pill::Secondary, true, Some(go(Msg::CopyPasswordCommand(command.clone())))),
            ));
        }
        if u.can.role {
            let admin = u.role == "admin";
            rows.push(set_row(
                icon::SHIELD_CHECK,
                "Can manage this server",
                Some("Admins add people, reset passwords and see activity".to_owned()),
                w::toggle(admin, free.then(|| go(Msg::Role(!admin)))),
            ));
        }
        let ask = |which: Ask, yes: &'static str, start: &'static str, danger: bool| -> El<'a> {
            if a.ask == Some(which) {
                row![
                    w::pill(None, "Cancel", &[], Pill::Ghost, true, Some(go(Msg::Ask(None)))),
                    w::pill(None, yes, &[], if danger { Pill::GhostDanger } else { Pill::Primary }, true, free.then(|| go(Msg::Confirm))),
                ]
                .spacing(th::S8)
                .into()
            } else {
                w::pill(None, start, &[], if danger { Pill::GhostDanger } else { Pill::Secondary }, true, free.then(|| go(Msg::Ask(Some(which)))))
            }
        };
        if u.can.disable {
            rows.push(if u.disabled {
                set_row(icon::PROHIBIT, "Turned off", Some("They can't sign in. Everything of theirs is kept".to_owned()), w::pill(None, "Turn on again", &[], Pill::Primary, true, free.then(|| go(Msg::Enable))))
            } else {
                set_row(icon::PROHIBIT, "Turn off this account", Some("Signs them out and stops them signing in. Nothing is deleted".to_owned()), ask(Ask::Disable, "Yes, turn it off", "Turn off", false))
            });
        }
        if u.can.delete {
            let line = if a.ask == Some(Ask::Delete) {
                "Their plays, likes and playlists go for good. Songs they downloaded stay"
            } else {
                "Removes them and everything of theirs, except songs they downloaded"
            };
            rows.push(set_row(icon::TRASH, "Delete this account", Some(line.to_owned()), ask(Ask::Delete, "Yes, delete it", "Delete", true)));
        }
        let account: El<'a> = if rows.is_empty() {
            w::t("Only the owner can change this account.", th::BODY, th::TEXT_2).into()
        } else {
            boxed(rows)
        };
        let devices: El<'a> = match &a.sessions {
            Load::Ready(l) if l.is_empty() => w::t("Not signed in anywhere.", th::BODY, th::TEXT_2).into(),
            Load::Ready(l) => {
                let mut v: Vec<El<'a>> = l.iter().map(|s| self.admin_session(s, u.can.sessions && free)).collect();
                if l.len() > 1 && u.can.sessions {
                    let line = if u.you { "Keeps this device" } else { "They have to sign in again" };
                    v.push(set_row(icon::SIGN_OUT, "Sign out everywhere", Some(line.to_owned()), ask(Ask::SignOutAll, "Yes, sign out", "Sign out", false)));
                }
                boxed(v)
            }
            Load::Failed(e) => w::t(e.as_str(), th::BODY, th::TEXT_2).into(),
            _ => self.skeleton_rows(2),
        };
        let mut c = column![back, Space::new().height(th::S16), head, Space::new().height(th::S28), sect("Account", None, account)];
        if let Some(may) = u.may.filter(|_| u.role == "person") {
            let rows = Perm::ALL.iter().map(|&p| {
                let (title, line) = p.words();
                let set = p.set(u.may_set);
                let line = if set.is_none() { format!("{line}. Follows the server's setting") } else { line.to_owned() };
                let on = p.of(may);
                let mut end = row![].spacing(th::S8).align_y(iced::Center);
                if set.is_some() {
                    end = end.push(w::pill(None, "Follow the server", &[], Pill::Ghost, true, (free && u.can.edit).then(|| go(Msg::May(p, None)))));
                }
                end = end.push(w::toggle(on, (free && u.can.edit).then(|| go(Msg::May(p, Some(!on))))));
                let ic = match p {
                    Perm::Download => icon::DOWNLOAD,
                    Perm::Import => icon::PLAYLIST,
                    Perm::Social => icon::USERS,
                };
                set_row(ic, title, Some(line), end.into())
            });
            c = c.push(sect("What they may do", None, boxed(rows.collect())));
        }
        c.push(sect("Devices", None, devices)).into()
    }

    fn admin_session<'a>(&'a self, s: &'a AdminSession, can: bool) -> El<'a> {
        let phone = s.device.contains("iPhone") || s.device.contains("Android") || s.device.contains("iPad");
        let line = if s.current { "This device".to_owned() } else { format!("Last used {}", ago(s.last_seen).to_lowercase()) };
        let end = w::pill(None, "Sign out", &[], Pill::Ghost, true, (can && !s.current).then(|| go(Msg::SignOut(s.id.clone()))));
        set_row(if phone { icon::DEVICE_MOBILE } else { icon::LAPTOP }, &s.device, Some(line), end)
    }

    // ------------------------------------------------------------ activity

    fn admin_activity(&self) -> El<'_> {
        let a = &self.admin;
        let pick = w::seg(KINDS.iter().enumerate().map(|(i, (l, _))| (*l, Some(go(Msg::Kind(i))))).collect(), a.kind);
        let list: El<'_> = match &a.activity {
            Load::Ready(l) if l.activity.is_empty() => w::t("Nothing here yet.", th::BODY, th::TEXT_2).into(),
            Load::Ready(l) => {
                let mut c = column(l.activity.iter().map(|e| self.admin_line(e)));
                if l.next.is_some() {
                    c = c.push(container(w::pill(None, "Show older", &[], Pill::Secondary, true, Some(go(Msg::More)))).padding([th::S16, th::S12]));
                }
                c.into()
            }
            Load::Failed(e) => self.failure_line(e, go(Msg::Tab(Tab::Activity))),
            _ => self.skeleton_rows(th::SKEL_ROWS),
        };
        column![pick, Space::new().height(th::S16), list].into()
    }

    /// One line of activity: what happened, in the server's words, and when.
    fn admin_line<'a>(&'a self, e: &'a AdminEntry) -> El<'a> {
        let g = match e.what.as_str() {
            "play" => icon::PLAY,
            "download" => icon::DOWNLOAD,
            "download_failed" | "sign_in_failed" => icon::WARNING,
            "deleted" => icon::TRASH,
            "disabled" => icon::PROHIBIT,
            "scan" => icon::REFRESH,
            "picture" => icon::CAMERA,
            "role" | "password" => icon::SHIELD_CHECK,
            "signed_out" => icon::SIGN_OUT,
            _ => icon::USER,
        };
        let bad = e.what.ends_with("_failed");
        container(
            row![
                container(w::ico(g, th::ICON_SM, if bad { th::DANGER } else { th::TEXT_2 })).center_x(th::SETTINGS_ICON_W),
                w::one(e.text.as_str(), th::BODY, th::TEXT),
                w::t(ago(Some(e.at)), th::SECONDARY, th::TEXT_2),
            ]
            .spacing(th::S12)
            .align_y(iced::Center),
        )
        .center_y(th::ADMIN_LINE)
        .padding([0.0, th::S8])
        .into()
    }
}

fn admin_job(j: &AdminJob) -> El<'_> {
    let (word, tone) = match j.status.as_str() {
        "done" => ("Done", Tone::Ok),
        "failed" => ("Failed", Tone::Bad),
        "running" => ("Running", Tone::Plain),
        "queued" => ("Waiting", Tone::Plain),
        "undone" => ("Undone", Tone::Plain),
        _ => ("Unknown", Tone::Plain),
    };
    let label = j.label.as_deref().unwrap_or("Private download");
    let mut line = format!("{} \u{b7} {}", j.by, ago(Some(j.created)));
    if j.total > 1 {
        line = format!("{line} \u{b7} {} of {}", j.done, j.total);
    }
    if let Some(e) = &j.error {
        line = format!("{line} \u{b7} {e}");
    }
    let mut end = row![w::chip(None, word, tone)].spacing(th::S8).align_y(iced::Center);
    if j.can_undo {
        end = end.push(w::pill(None, "Undo", &[], Pill::Ghost, true, Some(go(Msg::UndoJob(j.id)))));
    }
    set_row(if j.kind == "import" { icon::PLAYLIST } else { icon::DOWNLOAD }, label, Some(line), end.into())
}

/// How full a disk is: a short bar that turns amber, then red.
fn meter<'a>(share: f32) -> El<'a> {
    let share = share.clamp(0.0, 1.0);
    let c = if share > th::DISK_FULL {
        th::DANGER
    } else if share > th::DISK_HIGH {
        th::WARN
    } else {
        th::ACCENT
    };
    let bar = |wd: f32, c: Color| container(Space::new()).width(wd).height(th::S6).style(move |_| container::Style { background: Some(c.into()), border: th::radius(th::S6 / 2.0), ..Default::default() });
    iced::widget::stack![bar(th::METER_W, th::RAIL), bar((th::METER_W * share).max(th::S6), c)].into()
}

/// The page for someone who isn't an admin (an old link, or a role taken away while it was open).
pub(crate) fn not_admin<'a>() -> El<'a> {
    empty(icon::SHIELD_CHECK, "Only admins can open this", "Ask the owner of this server if you need to manage it.", None)
}
