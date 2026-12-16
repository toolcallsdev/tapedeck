//! Privacy (`privacy.png`) and the settings parts System shares: sections with a title
//! and a line, boxes of 56 px rows (icon, title and line, control on the right).
//! Agent permissions change one key at a time; non-owner accounts see them read-only.

use super::El;
use super::parts::{page, page_head, rule};
use crate::app::{App, Load, Message, Route};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Cap, Pill, Tone};
use iced::widget::{Space, button, column, container, row};
use iced::{Length, Padding};
use tapedeck_core::{Permission, PrivateRule};

/// The five agent permission rows: icon, title, line.
const PERMISSIONS: [(char, &str, &str, Permission); 5] = [
    (icon::MUSIC_NOTES, "Read the library", "Agents can list downloaded songs", Permission::Library),
    (icon::SPARKLE, "Read the Genius feed", "Agents can see your home shelves", Permission::Feed),
    (icon::HEART, "Read likes", "Agents can see liked songs and top artists", Permission::Likes),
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

impl App {
    pub(crate) fn privacy_view(&self) -> El<'_> {
        let owner = self.is_owner();
        let sub = if owner {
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
                w::pill(None, "Configure", &[], Pill::Secondary, true, Some(Message::Go(Route::System))),
            );
            left.push(sect("Network & proxy", None, boxed(vec![net_row])));
        }
        let perms: El<'_> = match &self.permissions {
            Load::Ready(p) => {
                let mut rows: Vec<El<'_>> = PERMISSIONS
                    .iter()
                    .map(|&(g, title, line, which)| {
                        let on = p.get(which);
                        set_row(g, title, Some(line.to_owned()), w::toggle(on, owner.then_some(Message::SetPermission(which, !on))))
                    })
                    .collect();
                let chosen = UNDO.iter().position(|(_, v)| *v == p.undo).unwrap_or(0);
                let seg = w::seg(UNDO.iter().map(|&(label, v)| (label, owner.then_some(Message::SetUndo(v)))).collect(), chosen);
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
        .on_press_maybe(owner.then_some(Message::CommandPalette(true)));
        let rules: El<'_> = match &self.rules {
            Load::Ready(r) if r.is_empty() => boxed(vec![set_row(icon::SHIELD_CHECK, "Nothing hidden", Some("Agents see your whole library.".to_owned()), Space::new().into())]),
            Load::Ready(r) => boxed(r.iter().map(|x| self.rule_row(x, owner)).collect()),
            Load::Failed(e) if e.contains("403") => {
                boxed(vec![set_row(icon::EYE_SLASH, "Only the owner can see these", Some("Agents can't read the rules, by design.".to_owned()), Space::new().into())])
            }
            Load::Failed(e) => boxed(vec![set_row(icon::WARNING, "Couldn't load the rules", Some(e.clone()), Space::new().into())]),
            _ => self.skeleton_rows(3),
        };
        let mut right_body = column![];
        if owner {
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
