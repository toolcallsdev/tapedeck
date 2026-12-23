//! Friends on the right (Spotify's Friend activity, with the jam on top), the "Share playlist" card, a playlist
//! someone shared, and Home's row of what friends play.

use super::El;
use super::detail::{Band, SONG_COLS, control, songs_and_time};
use super::shell::{quiet_icon, tile_art};
use crate::app::{App, Load, Message, Route};
use crate::covers::PX_SMALL;
use crate::fx;
use crate::social::{Jam, Msg, Sharing};
use crate::theme::{self as th, icon};
use crate::when;
use crate::widgets::{self as w, Pill};
use iced::widget::{Space, column, container, mouse_area, opaque, row, stack};
use iced::{Color, Length, Padding};
use tapedeck_core::{Friend, JamCall, Person, WithMe};

fn go(m: Msg) -> Message {
    Message::Social(Box::new(m))
}

/// "now", "4 min", "3 hr", "2 days": Friend activity's short times.
pub(crate) fn since(secs: f64) -> String {
    let m = (secs / 60.0).max(0.0) as u64;
    match m {
        0 => "now".to_owned(),
        1..60 => format!("{m} min"),
        60..1440 => format!("{} hr", m / 60),
        _ if m < 2880 => "1 day".to_owned(),
        _ => format!("{} days", m / 1440),
    }
}

fn card<'a>(content: impl Into<El<'a>>) -> El<'a> {
    container(content).padding(th::S16).width(Length::Fill).style(w::surface(th::FIELD, None, th::R_CARD)).into()
}

impl App {
    pub(crate) fn right_friends(&self) -> El<'_> {
        let s = &self.social;
        let mut col = column![].spacing(th::S12);
        col = match (&s.jam, &s.elsewhere) {
            (Some(j), _) => col.push(self.jam_card(j)),
            // The server lets this account into no other jam meanwhile, so there is no other to join or start.
            (None, Some((_, name))) => col.push(card(column![
                w::one(name.as_str(), th::PANEL_TITLE, th::TEXT),
                Space::new().height(th::S4),
                w::t("You are in this jam, but it isn't playing here.", th::SECONDARY, th::TEXT_2),
                Space::new().height(th::S12),
                w::pill(None, "Listen here", &[], Pill::Primary, true, (!s.busy).then(|| go(Msg::Here))),
            ])),
            (None, None) => {
                let mut c = col;
                for i in &s.invites {
                    c = c.push(self.jam_call(i));
                }
                let start = w::pill(None, if s.busy { "Starting\u{2026}" } else { "Start a Jam" }, &[], Pill::Primary, true, (!s.busy).then(|| go(Msg::Start)));
                c.push(card(column![
                    w::t("Listen together", th::PANEL_TITLE, th::TEXT),
                    Space::new().height(th::S4),
                    w::t("A Jam plays the same song for everyone at once. Anyone you invite can add songs.", th::SECONDARY, th::TEXT_2),
                    Space::new().height(th::S12),
                    start,
                ]))
            }
        };
        if let Load::Ready(f) = &s.friends {
            let list: El<'_> = if f.friends.is_empty() {
                let nobody = f.people == 0 && f.backrooms == "not_linked";
                let (title, line) = if nobody {
                    ("No friends here yet", "Connect the Backrooms to see what your friends there play, or add people to this server.")
                } else {
                    ("It's quiet", "Nobody is sharing what they play right now.")
                };
                let mut c = column![w::t(title, th::TILE, th::TEXT), w::t(line, th::SECONDARY, th::TEXT_2)].spacing(th::S4);
                if nobody && self.is_owner() {
                    c = c.push(Space::new().height(th::S8)).push(w::pill(None, "Connect the Backrooms", &[], Pill::Secondary, true, Some(Message::Go(Route::Settings))));
                }
                container(c).padding([th::S8, th::S8]).into()
            } else {
                column(f.friends.iter().map(|x| self.friend_row(x))).into()
            };
            col = col.push(list);
            let sharing = row![
                column![w::t("Share what I play", th::TILE, th::TEXT), w::t("People on this server see it. Songs you hide never show.", th::SECONDARY_SM, th::TEXT_2)].width(Length::Fill),
                w::toggle(f.sharing.server, Some(go(Msg::ShareListening(!f.sharing.server)))),
            ]
            .spacing(th::S12)
            .align_y(iced::Center);
            col = col.push(container(sharing).padding([th::S8, th::S8]));
        }
        col.padding(Padding { left: th::S8, right: th::S8, bottom: th::S16, ..Padding::ZERO }).into()
    }

    /// Friends as a page of its own, where the window has no room for the panel.
    pub(crate) fn friends_view(&self) -> El<'_> {
        let body = container(self.right_friends()).max_width(th::NARROW_BELOW);
        super::detail::plain_scroll(column![
            container(w::t("Friends", th::PAGE_TITLE, th::TEXT)).padding([th::S24, th::S16]),
            body,
            Space::new().height(self.list_bottom())
        ])
    }

    fn friend_row<'a>(&'a self, f: &'a Friend) -> El<'a> {
        let t = &f.track;
        let when: El<'a> = if f.playing { fx::bars(true).into() } else { w::t(since(when::now_secs() - f.at), th::SECONDARY_SM, th::TEXT_3).into() };
        let text = column![
            row![w::one(f.name.as_str(), th::TILE, th::TEXT), when].spacing(th::S8).align_y(iced::Center),
            w::one(t.title.as_str(), th::SECONDARY, if f.playing { th::TEXT } else { th::TEXT_2 }),
            w::one(t.artist_line(), th::SECONDARY_SM, th::TEXT_2),
        ]
        .width(Length::Fill);
        let face = self.avatar_of(f.avatar.clone(), Some(&f.name), th::SIDE_COVER, th::PANEL_TITLE);
        let mut r = row![face, text, self.cover_of(t, PX_SMALL, th::COVER_ROW, th::R_COVER_SM)].spacing(th::S12).align_y(iced::Center);
        if let Some(code) = &f.invite {
            r = r.push(w::pill(None, "Join", &[], Pill::Primary, true, Some(go(Msg::Join(code.clone())))));
        }
        let play = t.video_id.is_some().then(|| Message::PlayList(vec![t.clone()], 0));
        fx::press(container(r).padding(th::S8), play).fills(Color::TRANSPARENT, th::FILL_1, th::CARD_HELD, th::R_ROW).dip(1.0).width(Length::Fill).into()
    }

    fn jam_call<'a>(&'a self, i: &'a JamCall) -> El<'a> {
        let who = row![
            self.avatar_of(i.host.avatar.clone(), Some(&i.host.name), th::COVER_ROW, th::TILE),
            column![w::one(i.name.as_str(), th::TILE, th::TEXT), w::one(format!("{} invited you", i.host.name), th::SECONDARY, th::TEXT_2)].width(Length::Fill),
        ]
        .spacing(th::S12)
        .align_y(iced::Center);
        let buttons = row![
            w::pill(None, "Join", &[], Pill::Primary, true, (!self.social.busy).then(|| go(Msg::Join(i.code.clone())))),
            w::pill(None, "Not now", &[], Pill::Ghost, true, Some(go(Msg::Wave(i.code.clone())))),
        ]
        .spacing(th::S8);
        card(column![who, Space::new().height(th::S12), buttons])
    }

    /// The running jam: whose it is, who is in it, the invite, and the way out.
    fn jam_card<'a>(&'a self, j: &'a Jam) -> El<'a> {
        let s = &j.state;
        let host = j.host();
        let line = if s.host_away { "The host lost connection. The music goes on." } else if s.can_control { "Everyone hears the same song at once" } else { "The host picks what plays. You can add songs" };
        let people = column(s.people.iter().map(|p| {
            let me = s.me.as_ref() == Some(&p.id);
            let name = if me { format!("{} (you)", p.name) } else { p.name.clone() };
            let sub = if !p.connected { "Reconnecting\u{2026}" } else if p.role == "host" { "Host" } else { "Listening" };
            let end: El<'a> = if host && !me { quiet_icon(icon::CLOSE, th::ICON_SM, false, Some(go(Msg::Kick(p.id.clone())))) } else { Space::new().into() };
            row![
                self.avatar_of(p.avatar.clone(), Some(&p.name), th::COVER_ROW, th::TILE),
                column![w::one(name, th::TILE, th::TEXT), w::one(sub, th::SECONDARY, th::TEXT_2)].width(Length::Fill),
                end,
            ]
            .spacing(th::S12)
            .align_y(iced::Center)
            .height(th::SIDE_ITEM - th::S8)
            .into()
        }));
        let mut c = column![
            row![w::ico_fill(icon::BROADCAST, th::ICON, th::ACCENT), w::one(s.name.as_str(), th::PANEL_TITLE, th::TEXT)].spacing(th::S8).align_y(iced::Center),
            w::t(line, th::SECONDARY, th::TEXT_2),
            people,
        ]
        .spacing(th::S8);
        if host {
            c = c.push(
                row![w::t("Guests can change what plays", th::BODY_SM, th::TEXT).width(Length::Fill), w::toggle(s.guest_control, Some(go(Msg::GuestControl(!s.guest_control))))]
                    .align_y(iced::Center),
            );
        }
        let mut buttons = row![w::pill(Some(icon::LINK), "Copy invite", &[], Pill::Primary, true, s.invite.is_some().then(|| go(Msg::CopyInvite)))].spacing(th::S8);
        // Only where the Backrooms can take a jam.
        let can_abroad = self.social.friends.ready().is_some_and(|f| f.backrooms == "ok");
        if host && can_abroad && s.invite.as_ref().is_some_and(|i| i.url.is_none()) {
            buttons = buttons.push(w::pill(None, "Backrooms", &[], Pill::Secondary, true, Some(go(Msg::InviteBackrooms))));
        }
        let buttons = buttons.push(w::pill(None, if host { "End" } else { "Leave" }, &[], Pill::GhostDanger, true, Some(go(Msg::Leave))));
        card(c.push(buttons))
    }

    /// Who added queue row `k`, in a jam (nobody: it was on the host's list, or Autoplay picked it).
    pub(crate) fn added_by(&self, k: usize) -> Option<&str> {
        let j = self.social.jam.as_ref()?;
        j.state.queue.get(k)?.added_by.as_ref().map(|p| p.name.as_str())
    }

    // ------------------------------------------------------------ playlists shared with you

    pub(crate) fn with_me_row<'a>(&'a self, x: &'a WithMe, size: f32) -> (El<'a>, String) {
        let art = if x.covers.is_empty() { tile_art(icon::MUSIC_NOTES, th::FILL_1.into(), size) } else { self.mosaic(&x.covers, size) };
        (art, format!("Playlist \u{b7} {}", x.by.name))
    }

    pub(crate) fn shared_view(&self) -> El<'_> {
        let l = match &self.social.open {
            Load::Ready(l) => l,
            Load::Failed(e) => return super::parts::empty(icon::LINK, "This link doesn't work any more", e.as_str(), None),
            _ => return self.detail_state(&self.social.open, Message::Ignore).unwrap_or_else(|| Space::new().into()),
        };
        let cover = l.tracks.first().and_then(|t| t.cover.as_ref());
        let mut controls = Vec::new();
        // From the Backrooms only a copy can be kept.
        let abroad = l.source == "backrooms";
        // Someone who only looks at it so far can still take an invite to edit.
        let editor = self.social.with_me.iter().any(|x| x.id == l.playlist_id && x.role == "editor");
        if !l.mine && !abroad && (!l.joined || (l.role == "editor" && !editor)) {
            controls.push(w::pill(None, if l.role == "editor" { "Join and edit" } else { "Add to Your Library" }, &[], Pill::Primary, false, Some(go(Msg::Keep))));
        }
        controls.push(w::pill(None, "Save a copy", &[], Pill::Secondary, false, Some(go(Msg::SaveCopy))));
        let band = Band {
            art: self.hero_art(cover, th::BAND_COVER, th::R_SHELF_COVER),
            kind: "Shared playlist",
            title: &l.name,
            field: None,
            meta: w::one(format!("{} \u{b7} {}", l.by.name, songs_and_time(&l.tracks)), th::BODY, th::TEXT_2).into(),
            hue: self.hue(cover),
            controls,
            notes: Vec::new(),
            notes_h: 0.0,
            can_play: !l.tracks.is_empty(),
        };
        self.songs_page(band, &l.tracks, SONG_COLS, true)
    }

    // ------------------------------------------------------------ sharing one of yours

    /// The Share control of a playlist's page.
    pub(crate) fn share_control(&self, pid: &str, name: &str) -> Option<El<'_>> {
        self.has_social().then(|| control(icon::SHARE, Some(go(Msg::OpenShare(pid.to_owned(), name.to_owned())))))
    }

    pub(crate) fn share_overlay(&self) -> Option<El<'_>> {
        let s = self.social.sharing.as_ref()?;
        let body: El<'_> = match &s.share {
            Load::Ready(v) => {
                let mut c = column![
                    share_row(icon::LINK, "Copy link", "Anyone with it can play and save the playlist", w::pill(None, "Copy", &[], Pill::Primary, true, Some(go(Msg::CopyShare(false))))),
                    share_row(icon::PENCIL, "Invite to edit", "They can change the songs. Lasts 7 days", w::pill(None, "Copy", &[], Pill::Secondary, true, Some(go(Msg::CopyShare(true))))),
                ];
                let abroad = self.social.friends.ready().map_or("", |f| f.backrooms.as_str());
                if abroad == "ok" {
                    let end = match &v.backrooms.url {
                        Some(url) => w::pill(None, "Copy link", &[], Pill::Secondary, true, Some(Message::CopyText(url.clone()))),
                        None => w::pill(None, "Send", &[], Pill::Secondary, true, (!s.busy).then(|| go(Msg::ToBackrooms))),
                    };
                    c = c.push(share_row(icon::USERS, "Backrooms", "Friends there open it in their own Tapedeck", end));
                }
                if !s.people.is_empty() {
                    c = c.push(Space::new().height(th::S12)).push(container(w::t("People on this server", th::LABEL, th::TEXT_2)).padding([th::S4, 0.0]));
                    c = c.extend(s.people.iter().map(|p| self.share_person(p, s, v.people.iter().find(|x| x.id == p.id).map(|x| x.role.as_str()))));
                }
                if v.left_out > 0 {
                    let n = super::profile::plural(v.left_out as usize, "song");
                    c = c.push(container(w::t(format!("{n} you keep private stay out of what others see."), th::SECONDARY, th::TEXT_2)).padding([th::S12, 0.0]));
                }
                let shared = v.link.is_some() || v.invite.is_some() || !v.people.is_empty() || v.backrooms.url.is_some();
                if shared {
                    c = c.push(Space::new().height(th::S12)).push(w::pill(None, "Stop sharing", &[], Pill::GhostDanger, true, (!s.busy).then(|| go(Msg::StopSharing))));
                }
                c.into()
            }
            Load::Failed(e) => w::t(e.as_str(), th::BODY, th::TEXT_2).into(),
            _ => self.skeleton_rows(2),
        };
        let head = row![
            column![w::t("Share playlist", th::SECTION, th::TEXT), w::one(s.name.as_str(), th::BODY, th::TEXT_2)].width(Length::Fill),
            quiet_icon(icon::CLOSE, th::ICON, false, Some(go(Msg::CloseShare))),
        ]
        .align_y(iced::Alignment::Start);
        let sheet = container(column![head, Space::new().height(th::S16), body]).width(th::SHEET_W).padding(th::S24).style(|_| container::Style {
            background: Some(th::SOLID.into()),
            border: th::radius(th::R_BOX),
            shadow: th::SHADOW_TOAST,
            ..Default::default()
        });
        let scrim = mouse_area(
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_| container::Style { background: Some(th::SCRIM.into()), ..Default::default() }),
        )
        .on_press(go(Msg::CloseShare));
        Some(opaque(stack![scrim, container(opaque(sheet)).center(Length::Fill)]))
    }

    fn share_person<'a>(&'a self, p: &'a Person, s: &'a Sharing, role: Option<&str>) -> El<'a> {
        let at = match role {
            Some("editor") => 2,
            Some(_) => 1,
            None => 0,
        };
        let pick = |r: Option<&'static str>| (!s.busy).then(|| go(Msg::SetPerson(p.id.clone(), r)));
        let seg = w::seg(vec![("Off", pick(None)), ("Can play", pick(Some("viewer"))), ("Can edit", pick(Some("editor")))], at);
        row![self.avatar_of(p.avatar.clone(), Some(&p.name), th::COVER_ROW, th::TILE), w::one(p.name.as_str(), th::TITLE, th::TEXT), seg]
            .spacing(th::S12)
            .align_y(iced::Center)
            .height(th::ROW)
            .into()
    }

    // ------------------------------------------------------------ Home's row

    /// "Friends are listening to": the song's cover with the friend's face on it.
    pub(crate) fn friends_shelf(&self) -> El<'_> {
        let list = self.social.friends.ready().map_or(&[][..], |f| f.friends.as_slice());
        let cards = row(list.iter().map(|f| {
            let t = &f.track;
            let d = th::COVER_SHELF;
            let face = container(self.avatar_of(f.avatar.clone(), Some(&f.name), th::COVER_ROW, th::TILE)).padding(th::S2).style(|_| container::Style {
                background: Some(th::PANEL.into()),
                border: th::radius(th::COVER_ROW),
                ..Default::default()
            });
            let art = stack![self.cover_of(t, crate::covers::PX_SHELF, d, th::R_SHELF_COVER), container(face).padding(th::S8)];
            let when = if f.playing { "listening now".to_owned() } else { format!("{} ago", since(when::now_secs() - f.at)) };
            let text = column![
                w::one(t.title.as_str(), th::TITLE, th::TEXT),
                Space::new().height(th::CAPTION_LINE_GAP),
                w::one(format!("{} \u{b7} {when}", f.name), th::SECONDARY, if f.playing { th::ACCENT } else { th::TEXT_2 }),
            ];
            let play = t.video_id.is_some().then(|| if self.is_playing(t) { Message::TogglePlay } else { Message::PlayList(vec![t.clone()], 0) });
            fx::card(art.into(), text.into(), d, play.clone(), play, self.is_playing(t) && self.audio.is_playing(), false).into()
        }));
        let head = container(row![w::t("Friends are listening to", th::SECTION, th::TEXT), Space::new().width(Length::Fill), super::discover::show_all(Some(Message::ShowRight(crate::app::RightPanel::Friends)))].align_y(iced::Center))
            .padding(Padding { left: th::PANEL_INSET_L, right: th::PANEL_INSET_R, ..Padding::ZERO })
            .center_y(th::SHELF_HEAD);
        column![head, container(super::parts::shelf_row(cards.into(), list.len(), None)).padding(Padding { left: th::PANEL_INSET_L - th::CARD_PAD, ..Padding::ZERO })].into()
    }
}

fn share_row<'a>(g: char, title: &'a str, line: &'a str, end: El<'a>) -> El<'a> {
    let face = container(w::ico(g, th::ICON, th::TEXT)).center(th::COVER_ROW).style(|_| container::Style { background: Some(th::FILL_1.into()), border: th::radius(th::R_PILL), ..Default::default() });
    let body = row![face, column![w::one(title, th::TITLE, th::TEXT), w::one(line, th::SECONDARY, th::TEXT_2)].width(Length::Fill), end].spacing(th::S12).align_y(iced::Center);
    container(body).center_y(th::SIDE_ITEM).into()
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_times() {
        let s = super::since;
        assert_eq!((s(20.0), s(250.0), s(7300.0), s(90_000.0), s(200_000.0)), ("now".into(), "4 min".into(), "2 hr".into(), "1 day".into(), "2 days".into()));
    }
}
