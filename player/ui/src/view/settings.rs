//! Privacy (`privacy.png`) and the settings parts System shares: sections with a title
//! and a line, boxes of 56 px rows (icon, title and line, control on the right).
//! Agent permissions change one key at a time; non-owner accounts see them read-only.

use super::El;
use super::parts::{page, page_head, rule};
use crate::app::{App, Load, Message, Route, lock_form_id, settings_id};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Cap, Pill, Tone};
use iced::widget::{Space, button, column, container, row};
use iced::{Length, Padding};
use tapedeck_core::{Permission, PrivateRule};

/// The five agent permission rows: icon, title, line.
const PERMISSIONS: [(char, &str, &str, Permission); 5] = [
    (icon::MUSIC_NOTES, "Read the library", "Agents can list downloaded songs", Permission::Library),
    (icon::SPARKLE, "Read the Genius feed", "Agents can see home shelves and top artists", Permission::Feed),
    (icon::HEART, "Read likes", "Agents can see liked songs", Permission::Likes),
    (icon::DOWNLOAD, "Start downloads", "Downloads an agent starts are labelled", Permission::Download),
    (icon::LIST_CHECKS, "See download jobs", "Agents can read the Activity list", Permission::Jobs),
];
/// "Undo downloads": the three-way control's labels and values.
const UNDO: [(&str, &str); 3] = [("Off", "off"), ("Its own", "own"), ("All", "all")];

/// `.sect`: section title (17 / 600), an optional line under it, then the body 12 px below.
pub(crate) fn sect<'a>(title: &'a str, line: Option<&'a str>, body: El<'a>) -> El<'a> {
    let mut c = column![w::t(title, th::SECTION, th::TEXT)];
    if let Some(l) = line {
        c = c.push(Space::new().height(th::SECT_LINE_GAP)).push(w::t(l, th::SECONDARY, th::TEXT_3));
    }
    c.push(Space::new().height(th::S12)).push(body).push(Space::new().height(th::SECTION_GAP)).width(Length::Fill).into()
}

/// `.box`: `fill-1` with a `line` border, rows divided by 1 px rules.
pub(crate) fn boxed<'a>(rows: Vec<El<'a>>) -> El<'a> {
    let mut c = column![];
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            c = c.push(rule());
        }
        c = c.push(r);
    }
    container(c).width(Length::Fill).clip(true).style(w::surface(th::FILL_1, Some(th::LINE), th::R_BOX)).into()
}

/// `.set`: 56 px minimum, icon (18, 20 wide), title and an optional line, the control on the right.
pub(crate) fn set_row<'a>(glyph: char, title: &'a str, line: Option<String>, right: El<'a>) -> El<'a> {
    let mut text = column![w::one(title, th::TITLE, th::TEXT)];
    if let Some(l) = line {
        text = text.push(w::one(l, th::SECONDARY, th::TEXT_3));
    }
    container(
        row![container(w::ico(glyph, th::ICON, th::TEXT_2)).center_x(th::SETTINGS_ICON_W), text.width(Length::Fill), right]
            .spacing(th::S14)
            .align_y(iced::Center),
    )
    .center_y(th::SETTINGS_ROW)
    .padding([th::SETTINGS_PAD_Y, th::SETTINGS_PAD_X])
    .into()
}

/// Two columns of sections with the 24 px gap, scrolled with the page.
pub(crate) fn two_columns<'a>(left: Vec<El<'a>>, right: Vec<El<'a>>) -> El<'a> {
    container(row![column(left).width(Length::Fill), column(right).width(Length::Fill)].spacing(th::SETTINGS_GAP))
        // list_scroll already adds S16 on the right; together they make the list pages' PANEL_INSET_R.
        .padding(Padding { right: th::PANEL_INSET_R - th::S16, left: th::S8, ..Padding::ZERO })
        .into()
}

/// Settings' heading and its rows, with air under them.
pub(crate) fn group<'a>(title: &'a str, rows: Vec<El<'a>>) -> El<'a> {
    let mut c = column![w::t(title, th::SECTION, th::TEXT), Space::new().height(th::S8)];
    for r in rows {
        c = c.push(r);
    }
    c.push(Space::new().height(th::SECTION_GAP)).width(Length::Fill).into()
}

/// One setting: what it is, a quiet line when that is not enough, and its control on the right.
pub(crate) fn opt<'a>(title: impl iced::widget::text::IntoFragment<'a>, line: Option<String>, right: El<'a>) -> El<'a> {
    let mut text = column![w::t(title, th::BODY, th::TEXT)].spacing(th::S2);
    if let Some(l) = line {
        text = text.push(w::t(l, th::SECONDARY, th::TEXT_2));
    }
    container(row![text.width(Length::Fill), right].spacing(th::S24).align_y(iced::Center)).padding([th::S8, 0.0]).into()
}

pub(crate) fn act<'a>(label: &'a str, on: Option<Message>) -> El<'a> {
    w::pill(None, label, &[], Pill::Secondary, true, on)
}

/// The password question under the encryption switch, with what follows from a yes.
fn lock_form(l: &crate::app::LockForm) -> El<'_> {
    let says: &[&str] = if l.on {
        &[
            "Your other devices are signed out.",
            "If you forget your password, your history is gone. Nobody can bring it back.",
            "Older backups of the server stay as they are.",
        ]
    } else {
        &["Your history can be read by whoever runs this server again."]
    };
    let mut c = column(says.iter().map(|s| row![w::ico(icon::WARNING, th::ICON_SM, th::WARN), w::t(*s, th::SECONDARY, th::TEXT_2)].spacing(th::S8).align_y(iced::Center).into())).spacing(th::S6);
    let field = iced::widget::text_input("Your password", &l.password)
        .on_input(|v| Message::LockTyped(crate::admin::Secret(v)))
        .on_submit(Message::LockGo)
        .secure(true)
        .size(th::BODY.size)
        .font(th::SANS)
        .padding([th::S8, th::S12])
        .style(super::field_style)
        .width(Length::Fill);
    let go = w::pill(None, if l.busy { "Working\u{2026}" } else if l.on { "Encrypt" } else { "Stop encrypting" }, &[], Pill::Primary, false, (!l.busy && !l.password.is_empty()).then_some(Message::LockGo));
    c = c.push(Space::new().height(th::S4)).push(row![field, w::pill(None, "Cancel", &[], Pill::Ghost, false, Some(Message::LockAsk(None))), go].spacing(th::S8).align_y(iced::Center));
    if let Some(e) = &l.error {
        c = c.push(w::t(e.as_str(), th::SECONDARY, th::DANGER));
    }
    let card = container(c).padding(th::S16).width(Length::Fill).style(w::surface(th::FILL_1, None, th::R_CARD));
    container(card).id(lock_form_id()).padding(Padding { top: th::S4, bottom: th::S12, ..Padding::ZERO }).into()
}

impl App {
    /// The songs turned down, each with a way back.
    pub(crate) fn turned_down_view(&self) -> El<'_> {
        let head = column![w::t("Songs you don't want recommended", th::PAGE_TITLE, th::TEXT), Space::new().height(th::S20)];
        let body: El<'_> = match &self.turned_down {
            Load::Ready(l) if l.is_empty() => w::t("There are none. Right-click a song to turn it down.", th::BODY, th::TEXT_2).into(),
            Load::Ready(l) => column(l.iter().map(|d| {
                let t = &d.track;
                container(
                    row![
                        self.cover_of(t, crate::covers::PX_SMALL, th::COVER_ROW, th::R_COVER_SM),
                        column![w::one(&t.title, th::TITLE, th::TEXT), w::one(t.artist_line(), th::SECONDARY, th::TEXT_2)].width(Length::Fill),
                        act("Recommend again", Some(Message::TakeBack(Box::new(t.clone())))),
                    ]
                    .spacing(th::S14)
                    .align_y(iced::Center),
                )
                .padding([th::S6, 0.0])
                .into()
            }))
            .into(),
            Load::Failed(e) => self.failure(e, Message::Go(Route::TurnedDown)),
            _ => self.skeleton_rows(th::SKEL_ROWS),
        };
        let c = container(column![head, body, Space::new().height(self.list_bottom())]).max_width(th::SETTINGS_W);
        super::detail::plain_scroll(container(c).center_x(Length::Fill).padding(Padding { top: th::S24, right: th::PANEL_INSET_R, bottom: 0.0, left: th::PANEL_INSET_L }))
    }

    /// Where "Manage server" goes: the admin pages, or the server's own page on one that has none yet (its owner only).
    pub(crate) fn manage_route(&self) -> Option<Route> {
        if self.is_admin() {
            return Some(Route::Admin);
        }
        let w = self.whoami.as_ref()?;
        (w.role.is_none() && self.owns_server()).then_some(Route::System)
    }

    pub(crate) fn settings_view(&self) -> El<'_> {
        let owner = self.is_owner();
        let mut c = column![w::t("Settings", th::PAGE_TITLE, th::TEXT), Space::new().height(th::S28)];

        let who = self.whoami.as_ref();
        let name = who.and_then(|w| w.display_name.clone()).or_else(|| who.and_then(|w| w.username.clone())).unwrap_or_else(|| "You".to_owned());
        c = c.push(group("Account", vec![
            opt(name, who.and_then(|w| w.username.as_ref()).map(|u| format!("Signed in as {u}")), act("Edit profile", Some(Message::Go(Route::Profile)))),
            opt(who.and_then(|w| w.server_name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Server".to_owned()), Some(self.login.0.clone()), act("Sign out", Some(Message::SignOut))),
        ]));

        let mut playback = vec![
            opt("Autoplay", Some("When your music ends, play songs like it".to_owned()), w::toggle(self.queue.autoplay(), Some(Message::Autoplay(!self.queue.autoplay())))),
        ];
        if self.speaker_picker {
            let on = self.audio.output_device().unwrap_or_else(|| "Follows this computer".to_owned());
            let change = act("Change", Some(Message::SpeakerMenu(true)));
            // The phone layout has no speaker button for the list to open on.
            playback.push(opt("Speaker", Some(on), if self.narrow() { self.speaker_popup(change) } else { change }));
        }
        if self.audio.has_spatial() {
            playback.push(opt(
                "Spatial Audio",
                Some("Your AirPods place the music around you. Choose how in Control Center while it plays".to_owned()),
                w::toggle(self.spatial, Some(Message::SetSpatial(!self.spatial))),
            ));
        }
        if self.full_search {
            playback.push(opt(
                "Show videos in search",
                Some("Songs people uploaded to YouTube, and ones that were never released".to_owned()),
                w::toggle(self.include_videos, Some(Message::SetIncludeVideos(!self.include_videos))),
            ));
        }
        playback.push(opt(
            "Low memory",
            Some("Fewer cached covers and calmer visuals".to_owned()),
            w::toggle(self.low_memory, Some(Message::SetLowMemory(!self.low_memory))),
        ));
        c = c.push(group("Playback", playback));

        let mut taste = Vec::new();
        if let Load::Ready(l) = &self.turned_down {
            let n = match l.len() {
                0 => "None so far. Right-click a song to turn it down".to_owned(),
                1 => "1 song".to_owned(),
                n => format!("{n} songs"),
            };
            taste.push(opt("Songs you don't want recommended", Some(n), act("Open", (!l.is_empty()).then_some(Message::Go(Route::TurnedDown)))));
        }
        if let Load::Ready(p) = &self.privacy_settings {
            taste.push(opt(
                "Suggestions from YouTube Music",
                Some("Reports what you play to one anonymous visitor, never to a Google account".to_owned()),
                w::toggle(p.visitor_reporting, owner.then_some(Message::SetVisitorReporting(!p.visitor_reporting))),
            ));
            if p.has_visitor_id {
                taste.push(opt("Forget the anonymous visitor", Some("YouTube Music starts from nothing again".to_owned()), act("Forget", owner.then_some(Message::ResetVisitorId))));
            }
        }
        taste.push(opt(
            "Start over",
            Some("Clears your plays, the songs you turned down and the artists you picked. Your library and playlists stay".to_owned()),
            w::pill(None, if self.reset_taste_confirm { "Click again to clear" } else { "Clear my taste" }, &[], Pill::GhostDanger, true, owner.then_some(Message::ResetTaste)),
        ));
        c = c.push(group("Recommendations", taste));

        if let Some(rows) = self.books_settings() {
            c = c.push(group("Audiobooks and podcasts", rows));
        }

        let mut friends = Vec::new();
        if let Some(f) = self.social.friends.ready() {
            friends.push(opt(
                "Share what I play",
                Some("People on this server see it. Songs you hide never show".to_owned()),
                w::toggle(f.sharing.server, Some(Message::Social(Box::new(crate::social::Msg::ShareListening(!f.sharing.server))))),
            ));
        }
        if let Some(s) = &self.backrooms {
            friends.push(self.backrooms_row(s));
        }
        if !friends.is_empty() {
            c = c.push(group("Friends", friends));
        }

        let hidden = self.rules.ready().map(|r| match r.len() {
            0 => "Nothing is hidden".to_owned(),
            1 => "1 thing is hidden".to_owned(),
            n => format!("{n} things are hidden"),
        });
        let mut privacy = Vec::new();
        if let Some(on) = who.and_then(|w| w.history_encrypted) {
            let books = if self.books.shelves.state == tapedeck_core::BookState::Off { "" } else { ". Your place in audiobooks is kept by Audiobookshelf, not here" };
            privacy.push(opt(
                "Encrypt my listening history",
                Some(format!("Only your password opens it. Not this server's owner, not an AI agent{books}")),
                w::toggle(on, Some(Message::LockAsk(if self.lock.is_some() { None } else { Some(!on) }))),
            ));
            if let Some(l) = &self.lock {
                privacy.push(lock_form(l));
            }
        }
        if self.owns_server() {
            privacy.push(opt("Hidden songs, and what AI agents may do", hidden, act("Open", Some(Message::Go(Route::Privacy)))));
        }
        privacy.push(opt("Listening history", Some("See it, or take single songs out".to_owned()), act("Open", Some(Message::Go(Route::History)))));
        privacy.push(opt(
            "Clear listening history",
            Some("Your downloads, likes and playlists stay".to_owned()),
            w::pill(None, if self.history_confirm { "Click again to clear" } else { "Clear" }, &[], Pill::GhostDanger, true, owner.then_some(Message::HistoryClear)),
        ));
        privacy.push(opt(
            "Download my data",
            Some("Your history, likes, playlists and rules, as one file".to_owned()),
            act(if self.exporting_data { "Saving\u{2026}" } else { "Download" }, (owner && !self.exporting_data).then_some(Message::ExportData)),
        ));
        c = c.push(group("Privacy", privacy));

        let pair = if self.pairing_busy { "Making a code\u{2026}" } else if self.pairing.is_some() { "New code" } else { "Show a code" };
        let mut here = Vec::new();
        if let Some(on) = self.keep_on {
            here.push(opt("Keep my music on", Some("This computer stays awake while it is plugged in, so your phone can always play".to_owned()), w::toggle(on, Some(Message::SetKeepOn(!on)))));
        }
        here.push(opt("Add your phone", Some("Scan a code with the phone app to sign in".to_owned()), act(pair, (!self.pairing_busy).then_some(Message::PairPhone))));
        if let Some(p) = &self.pairing {
            here.push(super::system::pairing_card(p));
        }
        if self.may().import {
            here.push(opt("Bring your library", Some("From Spotify, Apple Music or YouTube Music".to_owned()), act("Open", Some(Message::Go(Route::Import)))));
        }
        c = c.push(group("Your devices and library", here));

        let server = self.status.ready().map(|s| format!("Server {}", s.version));
        c = c.push(group("About", vec![
            opt(format!("Tapedeck {}", env!("CARGO_PKG_VERSION")), server, act("Check for updates", Some(Message::DesktopAction(crate::app::DesktopAction::CheckUpdates)))),
        ]));

        let c = container(c.push(Space::new().height(self.list_bottom()))).max_width(th::SETTINGS_W);
        super::detail::named_scroll(settings_id(), container(c).center_x(Length::Fill).padding(Padding { top: th::S24, right: th::PANEL_INSET_R, bottom: 0.0, left: th::PANEL_INSET_L }))
    }

    /// The Backrooms link: connect with a code, pause, disconnect, or answer whether this server may keep it.
    fn backrooms_row<'a>(&'a self, s: &'a crate::app::BackroomsProfile) -> El<'a> {
        let (line, controls) = if let (Some(_), Some(question)) = (&s.username, &s.asking) {
            // Mouse only, and the safe choice first: Enter or Space can't hand the token over.
            (question.clone(), row![
                w::pill(None, "Don't share", &[], Pill::Primary, true, Some(Message::ShareWithServer(false))),
                w::pill(None, "Share", &[], Pill::Ghost, true, Some(Message::ShareWithServer(true))),
            ])
        } else if let Some(name) = &s.username {
            let (label, more) = if s.paused { ("Resume sharing", ". Sharing is paused") } else { ("Pause sharing", "") };
            (format!("Connected as @{name}{more}"), row![
                act(label, Some(Message::PauseSharing)),
                w::pill(None, "Disconnect", &[], Pill::GhostDanger, true, Some(Message::DisconnectBackrooms)),
            ])
        } else {
            let code = iced::widget::text_input("Pairing code", &s.code)
                .width(th::PAIR_CODE_W)
                .size(th::BODY.size)
                .padding([th::S6, th::S8])
                .style(super::field_style)
                .on_input(|v| Message::PairInput(crate::app::PairCode(v)))
                .on_submit(Message::ConnectBackrooms);
            let go = w::pill(None, if s.pairing { "Connecting\u{2026}" } else { "Connect" }, &[], Pill::Primary, true, (!s.pairing).then_some(Message::ConnectBackrooms));
            ("Get a code there: Settings, Privacy, Connected Apps".to_owned(), row![code, go])
        };
        opt("Backrooms", Some(line), controls.spacing(th::S8).align_y(iced::Center).into())
    }

    pub(crate) fn privacy_view(&self) -> El<'_> {
        let (owner, owns_server) = (self.is_owner(), self.owns_server());
        let sub = if owns_server {
            "Control your data, YouTube personalization, and what AI agents can see and do."
        } else {
            "Control your data, and see what AI agents can access."
        };
        let head = page_head("Privacy", sub, Space::new().into());
        let is_admin = matches!(self.privacy_settings, Load::Ready(_));
        let export_pill = w::pill(
            Some(icon::DOWNLOAD),
            if self.exporting_data { "Exporting…" } else { "Export JSON" },
            &[],
            Pill::Secondary,
            true,
            (owner && !self.exporting_data).then_some(Message::ExportData),
        );
        let clear_pill = w::pill(
            Some(icon::TRASH),
            if self.history_confirm { "Click again to clear" } else { "Clear history" },
            &[],
            Pill::GhostDanger,
            true,
            owner.then_some(Message::HistoryClear),
        );
        let reset_label = if is_admin { "Reset taste & ID" } else { "Reset taste" };
        let reset_title = if is_admin { "Reset taste & YouTube ID" } else { "Reset taste" };
        let reset_line = if is_admin {
            "Clears history, dislikes, picks and anonymous YouTube ID; keeps library"
        } else {
            "Clears history, dislikes and picks; keeps library and playlists"
        };
        let reset_pill = w::pill(
            Some(icon::UNDO),
            if self.reset_taste_confirm { "Click again to reset" } else { reset_label },
            &[],
            Pill::GhostDanger,
            true,
            owner.then_some(Message::ResetTaste),
        );
        let your_data = boxed(vec![
            set_row(icon::DOWNLOAD, "Export my data", Some("Instant JSON copy of your history, likes, playlists and rules".to_owned()), export_pill),
            set_row(icon::TRASH, "Clear listening history", Some("Wipes plays immediately; keeps downloaded files and playlists".to_owned()), clear_pill),
            set_row(icon::UNDO, reset_title, Some(reset_line.to_owned()), reset_pill),
        ]);
        let mut left = vec![sect("Your data", Some("Everything lives locally in SQLite. Export or erase in zero seconds."), your_data)];
        if let Load::Ready(ps) = &self.privacy_settings {
            let toggle_row = set_row(
                icon::YOUTUBE,
                "Anonymous YouTube shelves",
                Some(
                    if ps.visitor_reporting {
                        "On · public plays tune one anonymous visitor ID (no Google account)".to_owned()
                    } else {
                        "Off · local-only Genius, nothing reported to YouTube".to_owned()
                    },
                ),
                w::toggle(ps.visitor_reporting, owner.then_some(Message::SetVisitorReporting(!ps.visitor_reporting))),
            );
            let reset_vid = w::pill(
                Some(icon::TRASH),
                if ps.has_visitor_id { "Reset YouTube ID" } else { "No ID saved" },
                &[],
                Pill::Secondary,
                true,
                (owner && ps.has_visitor_id).then_some(Message::ResetVisitorId),
            );
            let id_row = set_row(
                icon::SHIELD_CHECK,
                "Anonymous YouTube ID",
                Some(if ps.has_visitor_id { "Saved locally on server".to_owned() } else { "None saved".to_owned() }),
                reset_vid,
            );
            left.push(sect("YouTube Music personalization", Some("Turn off to stop reporting plays; toggling off keeps your ID until you reset it."), boxed(vec![toggle_row, id_row])));
        }
        if let Load::Ready(st) = &self.status
            && let Some(configured) = st.proxy_configured
        {
            let line = if configured {
                st.proxy_url.clone().unwrap_or_else(|| "Proxy active".to_owned())
            } else {
                "Direct (uses Proton VPN or system VPN automatically)".to_owned()
            };
            let net_row = set_row(
                icon::WIFI,
                "Outbound proxy",
                Some(line),
                w::pill(None, "Configure", &[], Pill::Secondary, true, self.manage_route().map(Message::Go)),
            );
            left.push(sect("Network & proxy", None, boxed(vec![net_row])));
        }
        let perms: El<'_> = match &self.permissions {
            Load::Ready(p) => {
                let mut rows: Vec<El<'_>> = PERMISSIONS
                    .iter()
                    .map(|&(g, title, line, which)| {
                        let on = p.get(which);
                        set_row(g, title, Some(line.to_owned()), w::toggle(on, owns_server.then_some(Message::SetPermission(which, !on))))
                    })
                    .collect();
                let chosen = UNDO.iter().position(|(_, v)| *v == p.undo).unwrap_or(0);
                let seg = w::seg(UNDO.iter().map(|&(label, v)| (label, owns_server.then_some(Message::SetUndo(v)))).collect(), chosen);
                rows.push(set_row(icon::UNDO, "Undo downloads", Some("Which jobs an agent may undo".to_owned()), seg));
                boxed(rows)
            }
            Load::Failed(e) => boxed(vec![set_row(icon::WARNING, "Couldn't load the permissions", Some(e.clone()), Space::new().into())]),
            _ => self.skeleton_rows(PERMISSIONS.len() + 1),
        };
        left.push(sect("Agent permissions", Some("Applies to every agent that connects with the agent token."), perms));
        // "Add" opens the command pane; ⇧⌘P (Hide from agents) on a result adds the rule.
        let add = button(
            container(
                row![
                    w::ico(icon::PLUS, th::ICON_SM, th::TEXT_2),
                    w::t("Add a song, artist or album", th::BODY, th::TEXT_3).width(Length::Fill),
                    w::keys(&[Cap::Cmd, Cap::K("K")]),
                ]
                .spacing(th::S8)
                .align_y(iced::Center),
            )
            .center_y(th::FIELD_H)
            .padding([0.0, th::S12]),
        )
        .padding(0)
        .width(Length::Fill)
        .style(|_, _| button::Style { background: Some(th::FILL_1.into()), border: th::border(th::LINE_2, th::R_FIELD), ..Default::default() })
        .on_press_maybe(owns_server.then_some(Message::CommandPalette(true)));
        let rules: El<'_> = match &self.rules {
            Load::Ready(r) if r.is_empty() => boxed(vec![set_row(icon::SHIELD_CHECK, "Nothing hidden", Some("Agents see your whole library.".to_owned()), Space::new().into())]),
            Load::Ready(r) => boxed(r.iter().map(|x| self.rule_row(x, owns_server)).collect()),
            Load::Failed(e) if e.contains("403") => {
                boxed(vec![set_row(icon::EYE_SLASH, "Only the owner can see these", Some("Agents can't read the rules, by design.".to_owned()), Space::new().into())])
            }
            Load::Failed(e) => boxed(vec![set_row(icon::WARNING, "Couldn't load the rules", Some(e.clone()), Space::new().into())]),
            _ => self.skeleton_rows(3),
        };
        let mut right_body = column![];
        if owns_server {
            right_body = right_body.push(add).push(Space::new().height(th::S12));
        }
        let right = vec![sect("Hidden from agents", Some("Agents never see these in your library, feed, likes, taste or jobs."), right_body.push(rules).into())];
        page(head, self.list_scroll(two_columns(left, right)))
    }

    fn rule_row<'a>(&'a self, r: &'a PrivateRule, owner: bool) -> El<'a> {
        let (glyph, kind, line) = match r.kind.as_str() {
            "artist" => (icon::USER, "Artist", "Every song by this artist"),
            "album" => (icon::DISC, "Album", "Every song on this album"),
            _ => (icon::NOTE, "Song", "This song"),
        };
        let title = r.label.as_deref().filter(|l| !l.is_empty()).unwrap_or(r.key.as_str());
        let right = row![
            w::chip(None, kind, Tone::Plain),
            w::icon_button(icon::CLOSE, th::ICON, th::TEXT_2, owner.then_some(Message::RemoveRule(r.id))),
        ]
        .spacing(th::S8)
        .align_y(iced::Center);
        set_row(glyph, title, Some(line.to_owned()), right.into())
    }
}
