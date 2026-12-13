//! Profile (`mockups-2026-12-07/direction-1/07-profile.png`): who you are, this week's numbers, this month's top
//! artists and songs, your playlists and what you played last, with "Replay welcome tour" and "Edit profile".
use super::El;
use crate::app::{App, Load, Message, Route};
use crate::covers::{PX_SHELF, PX_SMALL, Slot};
use crate::onboard::{self as ob, Step};
use crate::theme::{self as th, icon};
use crate::when;
use crate::widgets::{self as w, Pill};
use iced::widget::{Space, button, column, container, image, row, scrollable, text_input};
use iced::{Length, Padding, border};
use tapedeck_core::{PlayedTrack, PlaylistCard, Profile, TopArtist, Track};

/// The person's initial, as the account button and the Profile page show it.
pub(crate) fn initial(name: &str) -> Option<String> {
    name.trim().chars().next().map(|c| c.to_uppercase().to_string())
}

pub(crate) const fn empty_playlists_hint(macos: bool) -> &'static str {
    w::platform_str(
        macos,
        "No playlists yet. Paste a playlist link in ⌘K, or import one from the welcome tour.",
        "No playlists yet. Paste a playlist link in Ctrl+K, or import one from the welcome tour.",
    )
}

/// How many cards of `item` width fit `width` with at least `gap` between them (at most `max`).
fn fit(width: f32, item: f32, gap: f32, max: usize) -> usize {
    (((width + gap) / (item + gap)).floor() as usize).clamp(1, max)
}

impl App {
    pub(crate) fn profile_view(&self) -> El<'_> {
        let body: El<'_> = match &self.profile {
            Load::Ready(p) => self.profile_body(p),
            Load::Failed(e) => self.failure(e, Message::Go(Route::Profile)),
            _ => self.skeleton_rows(th::SKEL_ROWS),
        };
        scrollable(container(body).padding(Padding {
            top: th::S6,
            right: th::PANEL_INSET_R,
            bottom: if self.column_shown() { th::S24 } else { th::CAPSULE_CLEARANCE },
            left: th::PANEL_INSET_L,
        }))
        .height(Length::Fill)
        .into()
    }

    fn profile_body<'a>(&'a self, p: &'a Profile) -> El<'a> {
        let wide = self.panel_width() - th::PANEL_INSET_L - th::PANEL_INSET_R;
        let two = !self.narrow();
        let col_w = if two { (wide - th::PROFILE_COL_GAP) / 2.0 } else { wide };
        let left = column![
            section("Top artists", "This month"),
            self.top_artists(&p.top_artists, col_w),
            Space::new().height(th::S24),
            section("Top songs", "This month"),
            self.played_rows(&p.top_songs, true),
        ];
        let right = column![
            section("Your playlists", &plural(p.playlists.len(), "playlist")),
            self.playlist_cards(&p.playlists, col_w),
            Space::new().height(th::S24),
            section("Recently played", ""),
            self.played_rows(&p.recent, false),
        ];
        let grid: El<'a> = if two {
            row![left.width(Length::FillPortion(1)), right.width(Length::FillPortion(1))].spacing(th::PROFILE_COL_GAP).into()
        } else {
            column![left, Space::new().height(th::S24), right].into()
        };
        let mut body = column![self.profile_head(p), Space::new().height(th::S24)];
        if let Some(status) = &self.backrooms {
            let (caption, controls) = if let (Some(_), Some(question)) = (&status.username, &status.asking) {
                // Mouse only, and the safe choice first: Enter or Space can't hand the token over.
                (question.clone(), row![
                    w::pill(None, "Don't share", &[], Pill::Primary, true, Some(Message::ShareWithServer(false))),
                    w::pill(None, "Share", &[], Pill::Ghost, true, Some(Message::ShareWithServer(true)))
                ])
            } else if let Some(name) = &status.username {
                let (label, suffix) = if status.paused { ("Resume sharing", " · Sharing paused") } else { ("Pause sharing", "") };
                (format!("Connected as @{name}{suffix}"), row![
                    w::pill(None, label, &[], Pill::Ghost, true, Some(Message::PauseSharing)),
                    w::pill(None, "Disconnect", &[], Pill::GhostDanger, true, Some(Message::DisconnectBackrooms))
                ])
            } else {
                let code = text_input("Pairing code", &status.code)
                    .width(th::PAIR_CODE_W).size(th::BODY.size).padding([th::S6, th::S8]).style(ob::field_style)
                    .on_input(|s| Message::PairInput(crate::app::PairCode(s)))
                    .on_submit(Message::ConnectBackrooms);
                let caption = "Get a code in Backrooms → Settings → Privacy → Connected Apps.";
                (caption.to_owned(), row![code, w::pill(None, if status.pairing { "Connecting…" } else { "Connect" },
                    &[], Pill::Primary, true, (!status.pairing).then_some(Message::ConnectBackrooms))])
            };
            let label = column![w::t("Backrooms", th::TITLE, th::TEXT), w::t(caption, th::SECONDARY, th::TEXT_2)]
                .width(Length::Fill).spacing(th::S4);
            let controls = controls.align_y(iced::Center).spacing(th::S8);
            let content: El<'_> = if wide < th::NARROW_BELOW {
                column![label, controls].spacing(th::S8).into()
            } else {
                row![label, controls].align_y(iced::Center).spacing(th::S12).into()
            };
            body = body.push(content).push(Space::new().height(th::S24));
        }
        body.push(stats(p)).push(Space::new().height(th::S28)).push(grid).into()
    }

    fn profile_head<'a>(&'a self, p: &'a Profile) -> El<'a> {
        let letter = initial(&p.display_name).unwrap_or_default();
        let avatar = container(w::t(letter, th::AVATAR_LG_T, th::ACCENT_INK)).center(th::AVATAR_LG).style(|_| container::Style {
            background: Some(th::ACCENT.into()),
            border: th::radius(th::AVATAR_LG / 2.0),
            ..Default::default()
        });
        let who = if p.owner { "Owner of this Tapedeck" } else { "A person on this Tapedeck" };
        let devices = match p.devices {
            0 => String::new(),
            1 => " · signed in on 1 other device".to_owned(),
            n => format!(" · signed in on {n} other devices"),
        };
        let mut sub = format!("{who}{devices}");
        if let Some(u) = p.username.as_deref().filter(|u| *u != p.display_name) {
            sub = format!("{sub} · signs in as {u}");
        }
        let name_line: El<'a> = match &self.name_edit {
            Some(v) => row![
                text_input("Display name", v)
                    .id(name_field_id())
                    .on_input(|s| Message::EditName(Some(s)))
                    .on_submit(Message::SaveName)
                    .padding([th::FIELD_PAD_Y, th::S12])
                    .size(th::BODY.size)
                    .width(th::NAME_FIELD_W)
                    .style(ob::field_style),
                w::pill(None, "Save", &[], Pill::Primary, false, (!v.trim().is_empty()).then_some(Message::SaveName)),
                w::pill(None, "Cancel", &[], Pill::Ghost, false, Some(Message::EditName(None))),
            ]
            .spacing(th::S8)
            .align_y(iced::Center)
            .into(),
            None => w::one(p.display_name.as_str(), th::PAGE_TITLE, th::TEXT).into(),
        };
        let buttons = row![
            w::pill(Some(icon::UNDO), "Replay welcome tour", &[], Pill::Ghost, false, Some(Message::Onboard(ob::Msg::Start(Step::Welcome, true)))),
            w::pill(Some(icon::PENCIL), "Edit profile", &[], Pill::Ghost, false, self.name_edit.is_none().then(|| Message::EditName(Some(p.display_name.clone())))),
        ]
        .spacing(th::S8);
        row![
            avatar,
            column![name_line, Space::new().height(th::S6), w::one(sub, th::BODY, th::TEXT_2), Space::new().height(th::S14), buttons].width(Length::Fill),
        ]
        .spacing(th::PROFILE_HEAD_GAP)
        .align_y(iced::Center)
        .into()
    }

    fn top_artists<'a>(&'a self, artists: &'a [TopArtist], width: f32) -> El<'a> {
        if artists.is_empty() {
            // A line, like the song lists: `empty` fills the page, and inside this scrolling page it drew nothing,
            // not even the section's title.
            return w::t("No plays this month yet. Artists you play most show here.", th::SECONDARY, th::TEXT_2).into();
        }
        let n = fit(width, th::PROFILE_ARTIST, th::S8, artists.len());
        let slots = fit(width, th::PROFILE_ARTIST, th::S8, usize::MAX);
        let cards = artists.iter().take(n).map(|a| {
            let t = Track { title: a.name.clone(), cover: a.cover.clone(), ..Default::default() };
            let card = column![
                self.cover_of(&t, PX_SHELF, th::PROFILE_ARTIST, th::PROFILE_ARTIST / 2.0),
                Space::new().height(th::S8),
                container(w::one(a.name.as_str(), th::LABEL, th::TEXT).shrink()).center_x(th::PROFILE_ARTIST),
                container(w::t(plural(a.plays as usize, "play"), th::SECONDARY_SM, th::TEXT_2)).center_x(th::PROFILE_ARTIST),
            ]
            .width(th::PROFILE_ARTIST);
            button(card)
                .padding(0)
                .style(|_, _| button::Style::default())
                .on_press_maybe(a.artist_id.clone().map(|id| Message::Go(Route::Artist(id))))
                .into()
        });
        spread(cards.collect(), slots, th::PROFILE_ARTIST)
    }

    fn playlist_cards<'a>(&'a self, lists: &'a [PlaylistCard], width: f32) -> El<'a> {
        if lists.is_empty() {
            return w::t(empty_playlists_hint(w::IS_MACOS), th::SECONDARY, th::TEXT_2).into();
        }
        let n = fit(width, th::PROFILE_PLAYLIST, th::S8, lists.len());
        let slots = fit(width, th::PROFILE_PLAYLIST, th::S8, usize::MAX);
        let cards = lists.iter().take(n).map(|p| -> El<'a> {
            column![
                self.mosaic(&p.covers, th::PROFILE_PLAYLIST),
                Space::new().height(th::CAPTION_GAP),
                w::one(p.name.as_str(), th::TITLE, th::TEXT),
                w::one(plural(p.count as usize, "song"), th::SECONDARY, th::TEXT_2),
            ]
            .width(th::PROFILE_PLAYLIST)
            .into()
        });
        spread(cards.collect(), slots, th::PROFILE_PLAYLIST)
    }

    /// One cover, or four in a square when the playlist has them.
    fn mosaic<'a>(&'a self, covers: &'a [String], size: f32) -> El<'a> {
        let r = th::R_SHELF_COVER;
        if covers.len() < 4 {
            let t = Track { cover: covers.first().cloned(), ..Default::default() };
            return self.cover_of(&t, PX_SHELF, size, r);
        }
        let half = size / 2.0;
        let corner = |i: usize| border::Radius {
            top_left: if i == 0 { r } else { 0.0 },
            top_right: if i == 1 { r } else { 0.0 },
            bottom_left: if i == 2 { r } else { 0.0 },
            bottom_right: if i == 3 { r } else { 0.0 },
        };
        let tile = |i: usize| -> El<'a> {
            match self.covers.get(&(covers[i].clone(), PX_SHELF)) {
                Slot::Ready(h) => image(h).width(half).height(half).content_fit(iced::ContentFit::Cover).border_radius(corner(i)).into(),
                _ => w::skel(half, half, 0.0, 1.0),
            }
        };
        column![row![tile(0), tile(1)], row![tile(2), tile(3)]].into()
    }

    /// Top songs (with a number and plays) or recently played (with when).
    fn played_rows<'a>(&'a self, songs: &'a [PlayedTrack], ranked: bool) -> El<'a> {
        if songs.is_empty() {
            return w::t(if ranked { "Songs you play most show here." } else { "Nothing played yet." }, th::SECONDARY, th::TEXT_2).into();
        }
        let list: Vec<Track> = songs.iter().map(|s| s.track.clone()).collect();
        let now = when::now_secs();
        column(songs.iter().enumerate().map(|(i, s)| {
            let right = if ranked { plural(s.plays as usize, "play") } else { ago_label(now - s.ts) };
            let mut r = row![].spacing(th::S12).align_y(iced::Center);
            if ranked {
                r = r.push(w::t((i + 1).to_string(), th::NUM, th::TEXT_2).width(th::S16));
            }
            r = r
                .push(self.cover_of(&s.track, PX_SMALL, th::COVER_ROW, th::R_COVER_SM))
                .push(column![w::one(s.track.title.as_str(), th::TITLE, th::TEXT), w::one(s.track.artist_line(), th::SECONDARY, th::TEXT_2)].width(Length::Fill))
                .push(container(w::one(right, th::SECONDARY, th::TEXT_2).shrink()).align_right(if ranked { th::PROFILE_PLAYS_W } else { th::UNDO_COL }));
            button(container(r).center_y(th::ROW))
                .padding([0.0, th::S8])
                .width(Length::Fill)
                .style(w::row_style(false, th::R_ROW))
                .on_press(Message::PlayList(list.clone(), i))
                .into()
        }))
        .into()
    }
}

pub(crate) fn name_field_id() -> iced::widget::Id {
    iced::widget::Id::new("profile-name")
}

/// "Recently played" times: minutes and hours, then "Yesterday", then days.
fn ago_label(secs: f64) -> String {
    let hours = secs / 3600.0;
    if (24.0..48.0).contains(&hours) { "Yesterday".to_owned() } else { when::ago(secs) }
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// "Top artists  This month": section title with its quiet subtitle, 12 below.
fn section<'a>(title: &'a str, sub: &str) -> El<'a> {
    column![
        row![w::t(title, th::SECTION, th::TEXT), w::t(sub.to_owned(), th::SECONDARY, th::TEXT_2)]
            .spacing(th::SHELF_TITLE_GAP)
            .align_y(iced::Alignment::End),
        Space::new().height(th::S12),
    ]
    .into()
}

/// Cards spread across the column (`justify-content: space-between`) over `slots` places of `item` width: fewer
/// cards than places keep the full row's spacing from the left, instead of two cards pushed to opposite edges.
fn spread<'a>(cards: Vec<El<'a>>, slots: usize, item: f32) -> El<'a> {
    let blanks = placeholders(cards.len(), slots);
    let all: Vec<El<'a>> = cards.into_iter().chain((0..blanks).map(|_| Space::new().width(item).into())).collect();
    let n = all.len();
    let mut r = row![].align_y(iced::Alignment::Start);
    for (i, c) in all.into_iter().enumerate() {
        r = r.push(c);
        if i + 1 < n {
            r = r.push(Space::new().width(Length::Fill));
        }
    }
    r.into()
}

/// Empty places that keep the spacing of a full row.
fn placeholders(cards: usize, slots: usize) -> usize {
    slots.saturating_sub(cards)
}

/// Four numbers in one box, split by hairlines.
fn stats<'a>(p: &Profile) -> El<'a> {
    let s = p.stats;
    let cells = [
        (s.minutes_week.to_string(), "Minutes this week"),
        (s.streak_days.to_string(), if s.streak_days == 1 { "Day in a row" } else { "Days in a row" }),
        (s.plays_week.to_string(), "Songs played this week"),
        (s.downloads.to_string(), "Songs downloaded"),
    ];
    let mut r = row![];
    for (i, (v, k)) in cells.into_iter().enumerate() {
        if i > 0 {
            r = r.push(container(Space::new()).width(th::LINE_W).height(Length::Fill).style(|_| container::Style {
                background: Some(th::LINE.into()),
                ..Default::default()
            }));
        }
        r = r.push(
            container(column![w::t(v, th::STAT_T, th::TEXT), Space::new().height(th::S4), w::t(k, th::LABEL, th::TEXT_2)])
                .padding([th::S16, th::STAT_PAD_X])
                .width(Length::FillPortion(1)),
        );
    }
    container(r.height(Length::Shrink))
        .width(Length::Fill)
        .style(|_| container::Style { background: Some(th::FILL_1.into()), border: th::border(th::LINE, th::R_BOX), ..Default::default() })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two playlists in a column that fits four keep the four-card spacing (the 0.5.0 capture had them at opposite
    /// edges with the middle empty).
    #[test]
    fn a_short_row_keeps_the_full_rows_spacing() {
        let slots = fit(520.0, th::PROFILE_PLAYLIST, th::S8, usize::MAX);
        assert!(slots >= 3, "{slots}");
        assert_eq!(placeholders(2, slots), slots - 2);
        assert_eq!(placeholders(slots, slots), 0);
        assert_eq!(placeholders(slots + 3, slots), 0);
    }

    #[test]
    fn cards_fit_the_column() {
        assert_eq!(fit(500.0, th::PROFILE_ARTIST, th::S12, 5), 5);
        assert_eq!(fit(420.0, th::PROFILE_ARTIST, th::S12, 5), 4);
        assert_eq!(fit(420.0, th::PROFILE_PLAYLIST, th::S12, 4), 3);
        assert_eq!(fit(50.0, th::PROFILE_PLAYLIST, th::S12, 4), 1);
        assert_eq!(initial(" rowan"), Some("R".into()));
        assert_eq!(ago_label(30.0 * 3600.0), "Yesterday");
        assert_eq!(ago_label(12.0 * 60.0), "12 min ago");
    }
}
