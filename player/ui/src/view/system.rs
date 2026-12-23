//! System (`system.png`): two columns of boxes. Server (address, version, the signed-in
//! account with Sign out), Phone (Pair a phone: a one-time QR code the phone app scans), Library (songs, Navidrome, rules), YouTube audio (reachable
//! chip with Check now, yt-dlp, the download queue) and Genius (feed age with Refresh,
//! listening events).

use super::El;
use super::field_style;
use super::parts::{page, page_head};
use super::settings::{act, boxed, opt, sect, set_row, two_columns};
use crate::app::{App, Load, Message, Pairing, Route};
use crate::onboard::THIS;
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Pill, Tone};
use iced::widget::{Space, column, container, qr_code, row, text_input};
use iced::Length;
use tapedeck_core::Status;

/// A value on the right of a settings row (13.5, `text-2`).
fn value<'a>(v: impl iced::widget::text::IntoFragment<'a>) -> El<'a> {
    w::t(v, th::BODY_SM, th::TEXT_2).into()
}

/// "owner" → "Owner".
fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// "1 running, 1 queued", from the loaded jobs (or the status queue count).
pub(crate) fn queue_line(running: usize, queued: usize) -> String {
    match (running, queued) {
        (0, 0) => "Nothing waiting".to_owned(),
        (r, 0) => format!("{r} running"),
        (0, q) => format!("{q} queued"),
        (r, q) => format!("{r} running, {q} queued"),
    }
}

impl App {
    pub(crate) fn system_view(&self) -> El<'_> {
        let head = page_head("Server", "Where your music lives", Space::new().into());
        let s = match &self.status {
            Load::Ready(s) => s,
            Load::Failed(e) => return page(head, self.failure(e, Message::Go(Route::System))),
            _ => return page(head, self.skeleton_rows(th::SKEL_ROWS)),
        };
        let old = self.whoami.as_ref().is_some_and(|w| w.role.is_none());
        let head = if old {
            let line = format!("This server runs {}. Update it to see the people on it, manage them and change how it works.", s.version);
            column![head, Space::new().height(th::S16), w::banner(line, None)].into()
        } else {
            head
        };
        page(head, self.list_scroll(two_columns(self.system_left(s), self.system_right(s))))
    }

    fn system_left<'a>(&'a self, s: &'a Status) -> Vec<El<'a>> {
        let (who, scope) = match &self.whoami {
            Some(w) => (w.username.clone().unwrap_or_else(|| w.account.clone()), format!("{} scope", capitalize(&w.scope))),
            None => ("…".to_owned(), String::new()),
        };
        let account = row![value(who), w::pill(None, "Sign out", &[], Pill::Ghost, true, Some(Message::SignOut))].spacing(th::S6).align_y(iced::Center);
        let server = boxed(vec![
            set_row(icon::LINK, "Address", None, w::t(self.login.0.as_str(), th::MONO_BODY, th::TEXT_2).into()),
            set_row(icon::VINYL, "Version", Some("tapedeck".to_owned()), value(s.version.as_str())),
            set_row(icon::USER_CIRCLE, "Signed in as", Some(scope), account.into()),
        ]);
        let navidrome = if s.navidrome { w::chip(Some(icon::CHECK), "Connected", Tone::Ok) } else { w::chip(Some(icon::WARNING), "Not connected", Tone::Bad) };
        let count = |n: Option<u64>| n.map_or("—".to_owned(), |n| n.to_string());
        let library = boxed(vec![
            set_row(icon::MUSIC_NOTES, "Downloaded songs", None, value(count(s.downloads.map(u64::from)))),
            set_row(icon::DISC, "Navidrome", Some("Rescans after each download and undo".to_owned()), navidrome),
            set_row(icon::SHIELD_CHECK, "Private rules", None, value(count(s.private_rules.map(u64::from)))),
        ]);
        let pair_label = if self.pairing_busy {
            "Making a code…"
        } else if self.pairing.is_some() {
            "New code"
        } else {
            "Pair a phone"
        };
        let pair = boxed(vec![set_row(
            icon::DEVICE_MOBILE,
            "Pair a phone",
            Some("Sign in on the phone app by scanning a code".to_owned()),
            w::pill(None, pair_label, &[], Pill::Secondary, true, (!self.pairing_busy).then_some(Message::PairPhone)),
        )]);
        let phone: El<'a> = match &self.pairing {
            Some(p) => column![pair, Space::new().height(th::S18), pairing_card(p)].into(),
            None => pair,
        };
        vec![sect("Server", None, server), sect("Phone", None, phone), sect("Library", None, library)]
    }

    fn system_right<'a>(&'a self, s: &'a Status) -> Vec<El<'a>> {
        let now = crate::when::now_secs();
        let (chip, line) = match &s.youtube {
            Some(y) if y.youtube == Some(true) => (
                w::chip(Some(icon::CHECK), "Reachable", Tone::Ok),
                y.at.map(|at| format!("Checked {}", crate::when::ago(now - at))),
            ),
            Some(y) if y.youtube == Some(false) => {
                (w::chip(Some(icon::WARNING), "Blocked", Tone::Bad), y.detail.clone().or_else(|| Some("YouTube refused the audio".to_owned())))
            }
            Some(y) => (w::chip(None, "Not checked", Tone::Plain), y.detail.clone()),
            None => (w::chip(None, "Not checked", Tone::Plain), None),
        };
        let check = w::pill(None, if self.checking { "Checking…" } else { "Check now" }, &[], Pill::Secondary, true, (!self.checking).then_some(Message::CheckStream));
        let (running, queued) = self.jobs.ready().map_or((0, s.queue as usize), |j| {
            (j.iter().filter(|j| j.status == "running").count(), j.iter().filter(|j| j.status == "queued").count())
        });
        let youtube = boxed(vec![
            set_row(icon::RADIO, "Reachable from this server", line, row![chip, check].spacing(th::S6).align_y(iced::Center).into()),
            set_row(
                icon::DOWNLOAD,
                "yt-dlp",
                Some("Keep it current with uv tool upgrade tapedeck".to_owned()),
                value(s.yt_dlp.clone().unwrap_or_else(|| "—".to_owned())),
            ),
            set_row(icon::LIST_CHECKS, "Download queue", None, value(queue_line(running, queued))),
        ]);
        let age = s.feed_age.map_or("—".to_owned(), |a| format!("{} min old", (a.max(0) as f64 / 60.0).round() as i64));
        let feed = row![value(age), w::pill(None, "Refresh", &[], Pill::Secondary, true, Some(Message::RefreshFeed))].spacing(th::S6).align_y(iced::Center);
        let genius = boxed(vec![
            set_row(icon::SPARKLE, "Home feed", Some("Rebuilds after 3 new plays, or every 30 min".to_owned()), feed.into()),
            set_row(icon::CLOCK_BACK, "Listening events", None, value(s.events.map_or("—".to_owned(), |n| n.to_string()))),
        ]);
        let import = boxed(vec![set_row(
            icon::DOWNLOAD,
            "Bring your library",
            Some("From Spotify, Apple Music or YouTube Music".to_owned()),
            w::pill(None, "Open", &[], Pill::Secondary, true, Some(Message::Go(Route::Import))),
        )]);
        let search = boxed(vec![set_row(
            icon::SEARCH,
            "Include video songs",
            Some("Show user-uploaded tracks and unreleased songs from YouTube videos in search".to_owned()),
            w::toggle(self.include_videos, Some(Message::SetIncludeVideos(!self.include_videos))),
        )]);
        let mut sections = vec![sect("YouTube audio", None, youtube)];
        if let Some(proxy_sect) = self.proxy_section(s) {
            sections.push(proxy_sect);
        }
        if self.full_search {
            sections.push(sect("Search", None, search));
        }
        sections.push(sect("Genius", None, genius));
        sections.push(sect("Move to Tapedeck", None, import));
        sections
    }

    /// Whether YouTube lets this server play, for the server's settings.
    pub(crate) fn youtube_rows<'a>(&'a self, s: &'a Status) -> Vec<El<'a>> {
        let now = crate::when::now_secs();
        let (chip, line) = match &s.youtube {
            Some(y) if y.youtube == Some(true) => (w::chip(Some(icon::CHECK), "Works", Tone::Ok), y.at.map(|at| format!("Checked {}", crate::when::ago(now - at)))),
            Some(y) if y.youtube == Some(false) => (w::chip(Some(icon::WARNING), "Refused", Tone::Bad), y.detail.clone()),
            _ => (w::chip(None, "Not checked yet", Tone::Plain), None),
        };
        let line = line.unwrap_or_else(|| "Songs come from YouTube Music. It sometimes refuses a network for a while".to_owned());
        let check = act(if self.checking { "Checking\u{2026}" } else { "Check now" }, (!self.checking).then_some(Message::CheckStream));
        vec![
            opt("Audio from YouTube", Some(line), row![chip, check].spacing(th::S8).align_y(iced::Center).into()),
            opt("yt-dlp", Some("The tool that fetches the audio. It is updated together with the server".to_owned()), w::t(s.yt_dlp.as_deref().unwrap_or("Unknown"), th::BODY, th::TEXT_2).into()),
        ]
    }

    /// The proxy, for the server's settings; `None` when this person may not see it.
    pub(crate) fn proxy_rows<'a>(&'a self, s: &'a Status) -> Option<Vec<El<'a>>> {
        let on = match &self.proxy {
            Load::Ready(p) => p.configured,
            Load::Failed(e) if e.contains("403") => return None,
            _ => s.proxy_configured?,
        };
        let line = match &self.proxy {
            Load::Ready(p) if p.configured => format!("On: {}", p.url.as_deref().unwrap_or("set")),
            _ => "Off. A VPN on the server's own computer is used by itself".to_owned(),
        };
        let field = text_input("socks5://127.0.0.1:1080", &self.proxy_input)
            .on_input(Message::ProxyInput)
            .on_submit(Message::SaveProxy)
            .padding([th::S8, th::S12])
            .size(th::BODY.size)
            .font(th::SANS)
            .style(field_style)
            .width(th::ADMIN_FIELD_W);
        let free = !self.proxy_busy && !self.proxy_input.trim().is_empty();
        let said: El<'a> = match &self.proxy_note {
            Some((ok, m)) => w::t(m.as_str(), th::SECONDARY, if *ok { th::ACCENT } else { th::DANGER }).into(),
            None => Space::new().into(),
        };
        let mut ends = row![container(said).width(Length::Fill)].spacing(th::S8).align_y(iced::Center);
        if on {
            ends = ends.push(w::pill(None, "Turn off", &[], Pill::Ghost, true, (!self.proxy_busy).then_some(Message::ClearProxy)));
        }
        ends = ends.push(act(if self.proxy_busy { "Testing\u{2026}" } else { "Test" }, free.then_some(Message::TestProxy))).push(act("Save", free.then_some(Message::SaveProxy)));
        Some(vec![opt("Proxy for YouTube and Spotify", Some(line), field.into()), ends.into()])
    }

    fn proxy_section<'a>(&'a self, s: &'a Status) -> Option<El<'a>> {
        let configured = match &self.proxy {
            Load::Ready(p) => p.configured,
            Load::Failed(e) if e.contains("403") => return None,
            _ => s.proxy_configured?,
        };
        let chip = if configured {
            w::chip(Some(icon::SHIELD_CHECK), "Proxy active", Tone::Ok)
        } else {
            w::chip(Some(icon::WIFI), "Direct / system VPN", Tone::Plain)
        };
        let status_line = match &self.proxy {
            Load::Ready(p) if p.configured => p.url.clone(),
            _ => Some(format!("Using Proton VPN or another VPN on this {THIS}? Tapedeck routes through it automatically — leave Proxy blank.")),
        };
        let field = text_input("socks5://127.0.0.1:1080 or http://host:8080", &self.proxy_input)
            .on_input(Message::ProxyInput)
            .on_submit(Message::SaveProxy)
            .padding([th::S8, th::S12])
            .size(th::BODY.size)
            .font(th::MONO_BODY.font)
            .style(field_style)
            .width(Length::Fill);
        let test_btn = w::pill(
            None,
            if self.proxy_busy { "Testing…" } else { "Test" },
            &[],
            Pill::Secondary,
            true,
            (!self.proxy_busy).then_some(Message::TestProxy),
        );
        let save_btn = w::pill(
            None,
            "Save",
            &[],
            Pill::Primary,
            true,
            (!self.proxy_busy).then_some(Message::SaveProxy),
        );
        let mut actions = row![test_btn, save_btn].spacing(th::S6).align_y(iced::Center);
        if configured {
            actions = actions.push(w::pill(None, "Clear", &[], Pill::Ghost, true, (!self.proxy_busy).then_some(Message::ClearProxy)));
        }
        let mut editor = column![
            row![field, actions].spacing(th::S8).align_y(iced::Center),
        ]
        .spacing(th::S8);
        if let Some((ok, msg)) = &self.proxy_note {
            editor = editor.push(w::t(msg.as_str(), th::SECONDARY, if *ok { th::ACCENT } else { th::DANGER }));
        }
        let editor_row = container(editor).padding([th::SETTINGS_PAD_Y, th::SETTINGS_PAD_X]).width(Length::Fill).into();
        let body = boxed(vec![
            set_row(icon::SHIELD_CHECK, "Outbound proxy", status_line, chip),
            editor_row,
        ]);
        Some(sect("Proxy & VPN", Some("Applies live with no restart. Supports HTTP, HTTPS, and SOCKS5."), body))
    }
}

/// The pairing QR code, drawn like the onboarding's phone step, with the code as text and its countdown under it.
pub(crate) fn pairing_card(p: &Pairing) -> El<'_> {
    let code = qr_code(&p.qr).total_size(th::QR_CODE).style(|_| qr_code::Style { cell: th::BASE, background: th::TEXT });
    let left = p.left(crate::when::now_secs());
    column![
        w::shadow_one(
            container(code).center(th::QR_BOX).style(|_| container::Style { background: Some(th::TEXT.into()), border: th::radius(th::R_HERO), ..Default::default() }),
            th::R_HERO,
            th::SHADOW_COVER[0]
        ),
        Space::new().height(th::S18),
        w::t(p.shown(), th::MONO_FIELD, th::TEXT),
        Space::new().height(th::S6),
        row![w::ico(icon::TIMER, th::ICON_SEARCH, th::TEXT_2), w::t(format!("Works once. Expires in {}:{:02}", left / 60, left % 60), th::SECONDARY, th::TEXT_2)]
            .spacing(th::S6)
            .align_y(iced::Center),
    ]
    .align_x(iced::Center)
    .width(iced::Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_line_reads_like_the_design() {
        assert_eq!(queue_line(1, 1), "1 running, 1 queued");
        assert_eq!(queue_line(0, 0), "Nothing waiting");
        assert_eq!(queue_line(0, 3), "3 queued");
        assert_eq!(capitalize("owner"), "Owner");
        assert_eq!(capitalize(""), "");
    }
}
