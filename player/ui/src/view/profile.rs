//! Profile: your picture and name in the band every page has, your Wrapped as story cards (`wrapped.rs`), then the
//! artists and songs you play most, your playlists and what you played last.
use super::El;
use crate::app::{App, Hover, Load, Menu, Message, Route};
use crate::fx;
use crate::covers::{PX_SHELF, PX_SMALL, Slot};
use crate::onboard::{self as ob, Step};
use crate::theme::{self as th, icon};
use crate::when;
use crate::widgets::{self as w, Pill};
use iced::widget::{Space, column, container, image, mouse_area, row, stack, text_input};
use iced::{Length, Padding, border};
use tapedeck_core::{PlayedTrack, PlaylistCard, Profile, RecapSong, TopArtist, Track};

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

impl App {
    pub(crate) fn profile_view(&self) -> El<'_> {
        match &self.profile {
            Load::Ready(p) => self.profile_body(p),
            Load::Failed(e) => self.failure(e, Message::Go(Route::Profile)),
            _ => self.detail_state(&self.profile, Message::Go(Route::Profile)).unwrap_or_else(|| Space::new().into()),
        }
    }

    fn profile_body<'a>(&'a self, p: &'a Profile) -> El<'a> {
        let inset = |e: El<'a>| -> El<'a> { container(e).padding([0.0, th::PANEL_INSET_L]).into() };
        let mut body = column![self.profile_band(p)];

        // Wrapped: the period, then its story as cards.
        let period = row![w::t("Your Wrapped", th::SECTION, th::TEXT), Space::new().width(Length::Fill), self.period_picker()].align_y(iced::Center);
        body = body.push(inset(period.into())).push(Space::new().height(th::S16));
        body = body.push(match &self.recap {
            Load::Ready(r) if r.plays == 0 => inset(w::t(empty_line(&self.profile_period), th::BODY, th::TEXT_2).into()),
            Load::Failed(e) => inset(self.failure_line(e, Message::ProfilePeriod(self.profile_period.clone()))),
            _ => container(self.story_cards()).padding(Padding { left: th::PANEL_INSET_L, ..Padding::ZERO }).into(),
        });
        body = body.push(Space::new().height(th::SECTION_GAP + th::S8));

        let (label, artists, songs): (&str, &[TopArtist], &[RecapSong]) = match &self.recap {
            Load::Ready(r) => (r.label.as_str(), &r.top_artists, &r.top_songs),
            _ => ("", &[], &[]),
        };
        if !artists.is_empty() {
            let n = artists.len();
            let cards = row(artists.iter().map(|a| {
                let t = Track { title: a.name.clone(), cover: a.cover.clone(), kind: tapedeck_core::Kind::Artist, ..Default::default() };
                let art = self.cover_of(&t, PX_SHELF, th::COVER_SHELF, th::COVER_SHELF / 2.0);
                let text = column![w::one(a.name.as_str(), th::TITLE, th::TEXT), w::one(plural(a.plays as usize, "play"), th::SECONDARY, th::TEXT_2)];
                fx::card(art, text.into(), th::COVER_SHELF, a.artist_id.clone().map(|id| Message::Go(Route::Artist(id))), None, false, false).into()
            }));
            body = body.push(self.profile_shelf("Top artists", label, cards.into(), n));
        }
        if !songs.is_empty() {
            body = body.push(inset(section("Top songs", label))).push(container(self.top_songs(songs)).padding([0.0, th::S16])).push(Space::new().height(th::SECTION_GAP));
        }
        if p.playlists.is_empty() {
            body = body.push(inset(section("Your playlists", ""))).push(inset(w::t(empty_playlists_hint(w::IS_MACOS), th::BODY, th::TEXT_2).into())).push(Space::new().height(th::SECTION_GAP));
        } else {
            let cards = row(p.playlists.iter().map(|l| self.playlist_card(l)));
            body = body.push(self.profile_shelf("Your playlists", "", cards.into(), p.playlists.len()));
        }
        if !p.recent.is_empty() {
            body = body.push(inset(section("Recently played", ""))).push(container(self.played_rows(&p.recent)).padding([0.0, th::S16])).push(Space::new().height(th::SECTION_GAP));
        }
        // Backrooms is a setting, not a stat: it sits at the bottom, under what you listened to.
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
            let content: El<'_> = if self.panel_width() < th::NARROW_BELOW {
                column![label, controls].spacing(th::S8).into()
            } else {
                row![label, controls].align_y(iced::Center).spacing(th::S12).into()
            };
            body = body.push(inset(content)).push(Space::new().height(th::SECTION_GAP));
        }
        super::detail::plain_scroll(body.push(Space::new().height(self.list_bottom())))
    }

    fn profile_shelf<'a>(&'a self, title: &'a str, sub: &str, cards: El<'a>, n: usize) -> El<'a> {
        column![
            container(section(title, sub)).padding([0.0, th::PANEL_INSET_L]),
            container(super::parts::shelf_row(cards, n, None)).padding(Padding { left: th::PANEL_INSET_L - th::CARD_PAD, ..Padding::ZERO }),
            Space::new().height(th::SECTION_GAP),
        ]
        .into()
    }

    /// One of your playlists: a press opens it.
    fn playlist_card<'a>(&'a self, l: &'a PlaylistCard) -> El<'a> {
        let art = if l.covers.is_empty() {
            super::shell::tile_art(icon::MUSIC_NOTES, th::FILL_1.into(), th::COVER_SHELF)
        } else {
            self.mosaic(&l.covers, th::COVER_SHELF)
        };
        let text = column![w::one(l.name.as_str(), th::TITLE, th::TEXT), w::one(plural(l.count as usize, "song"), th::SECONDARY, th::TEXT_2)];
        fx::card(art, text.into(), th::COVER_SHELF, Some(Message::Go(Route::MyPlaylist(l.id.clone()))), None, false, false).into()
    }

    /// The band every page has, with the person's picture in it: press the picture to change it.
    fn profile_band<'a>(&'a self, p: &'a Profile) -> El<'a> {
        let d = th::BAND_COVER;
        let picture = self.avatar_of(self.my_avatar(), Some(&p.display_name), d, th::AVATAR_HUGE_T);
        let on = self.hover == Some(Hover::Avatar) || self.avatar_busy;
        let mut face = stack![picture];
        if on {
            let says = if self.avatar_busy { "Saving\u{2026}" } else { "Choose photo" };
            let over = column![w::ico(icon::CAMERA, th::ICON_EMPTY, th::TEXT), w::t(says, th::TILE, th::TEXT)].spacing(th::S8).align_x(iced::Center);
            face = face.push(container(over).center(d).style(move |_| container::Style {
                background: Some(th::fade(th::BASE, 0.62).into()),
                border: th::radius(d / 2.0),
                ..Default::default()
            }));
        }
        // The camera on the edge says the picture can be changed before anyone hovers it.
        let badge = container(w::ico(icon::CAMERA, th::ICON, th::TEXT)).center(th::TOUCH).style(|_| container::Style {
            background: Some(th::SOLID_2.into()),
            border: iced::Border { color: th::PANEL, width: th::S2, radius: th::R_PILL.into() },
            ..Default::default()
        });
        let face = face.push(container(badge).align_right(d).align_bottom(d).padding(th::S8));
        let face = mouse_area(fx::press(face, (!self.avatar_busy).then_some(Message::AvatarChoose)))
            .on_enter(Message::Hover(Hover::Avatar))
            .on_exit(Message::Unhover(Hover::Avatar));
        let room = self.panel_width() - 3.0 * th::S24 - d;
        let name: El<'a> = match &self.name_edit {
            Some(v) => row![
                text_input("Display name", v)
                    .id(name_field_id())
                    .on_input(|s| Message::EditName(Some(s)))
                    .on_submit(Message::SaveName)
                    .padding([th::S4, th::S12])
                    .size(th::TITLES[3].size)
                    .font(th::TITLES[3].font)
                    .width(Length::Fill)
                    .style(ob::field_style),
                w::pill(None, "Save", &[], Pill::Primary, false, (!v.trim().is_empty()).then_some(Message::SaveName)),
                w::pill(None, "Cancel", &[], Pill::Ghost, false, Some(Message::EditName(None))),
            ]
            .spacing(th::S8)
            .align_y(iced::Center)
            .into(),
            None => w::t(p.display_name.as_str(), self.title_type(&p.display_name, room), th::TEXT).into(),
        };
        let mut facts = vec![plural(p.playlists.len(), "playlist")];
        if p.stats.downloads > 0 {
            facts.push(format!("{} downloaded", plural(p.stats.downloads as usize, "song")));
        }
        if p.stats.streak_days > 1 {
            facts.push(format!("{} days in a row", p.stats.streak_days));
        }
        if p.devices > 0 {
            facts.push(plural(p.devices as usize, "device"));
        }
        let text = column![
            w::t(if p.owner { "Profile \u{b7} Owner" } else { "Profile" }, th::LABEL, th::TEXT),
            Space::new().height(th::S4),
            name,
            Space::new().height(th::S12),
            w::one(facts.join(" \u{b7} "), th::BODY, th::TEXT_2),
        ]
        .width(Length::Fill);
        let picture = self.my_avatar();
        let hue = if picture.is_some() { self.hue(picture.as_ref()) } else { th::DOWNLOADS_HUE };
        let top = container(row![face, text].spacing(th::S24).align_y(iced::Alignment::End))
            .align_bottom(th::BAND_H)
            .width(Length::Fill)
            .padding(th::S24)
            .style(move |_| container::Style { background: Some(th::down(hue, th::mix(hue, th::PANEL, 0.6))), ..Default::default() });
        let has_picture = picture.is_some();
        let more = move || {
            let mut rows = vec![
                w::menu_row(icon::CAMERA, "Choose photo", th::TEXT, Message::AvatarChoose),
                w::menu_row(icon::PENCIL, "Edit name", th::TEXT, Message::EditName(Some(p.display_name.clone()))),
            ];
            if has_picture {
                rows.push(w::menu_row(icon::TRASH, "Remove photo", th::TEXT, Message::AvatarRemove));
            }
            rows.push(w::menu_divider());
            rows.push(w::menu_row(icon::UNDO, "Replay welcome tour", th::TEXT, Message::Onboard(ob::Msg::Start(Step::Welcome, true))));
            rows
        };
        let below = container(container(self.page_menu(more)).center_y(th::PROFILE_CONTROLS).padding([0.0, th::S16]))
            .width(Length::Fill)
            .style(move |_| container::Style { background: Some(th::down(th::mix(hue, th::PANEL, 0.66), th::PANEL)), ..Default::default() });
        column![top, below].into()
    }

    /// The five songs played most, as list rows: number, cover, name, plays. A song only Spotify's history knows has
    /// no YouTube Music id, so nothing to play.
    fn top_songs<'a>(&'a self, songs: &'a [RecapSong]) -> El<'a> {
        let playable: Vec<Track> = songs.iter().filter(|s| s.video_id.is_some()).map(RecapSong::track).collect();
        column(songs.iter().take(th::RANK_ROWS).enumerate().map(|(i, s)| {
            let t = s.track();
            let on = s.video_id.as_ref().and_then(|v| playable.iter().position(|p| p.video_id.as_ref() == Some(v)));
            let r = row![
                container(w::t((i + 1).to_string(), th::BODY, th::TEXT_2)).align_right(th::NUM_COL),
                self.cover_of(&t, PX_SMALL, th::COVER_ROW, th::R_COVER_SM),
                column![w::one(s.title.clone().unwrap_or_default(), th::TITLE, if self.is_playing(&t) { th::ACCENT } else { th::TEXT }), w::one(s.artist.clone().unwrap_or_default(), th::SECONDARY, th::TEXT_2)]
                    .width(Length::Fill),
                w::t(plural(s.plays as usize, "play"), th::SECONDARY, th::TEXT_2),
            ]
            .spacing(th::S14)
            .align_y(iced::Center);
            song_row(r.into(), on.map(|k| Message::PlayList(playable.clone(), k)))
        }))
        .into()
    }

    /// This week · This month ⌄ · This year ⌄ (a year menu only when there are two years of plays).
    fn period_picker(&self) -> El<'_> {
        let period = self.profile_period.as_str();
        let (year, month) = this_month();
        let chip = |label: &'static str, on: bool, p: String| {
            w::pill(None, label, &[], if on { Pill::Secondary } else { Pill::Ghost }, true, Some(Message::ProfilePeriod(p)))
        };
        let toggle = |m: Menu| Message::OpenMenu(if self.menu == Some(m) { None } else { Some(m) });
        let month_on = is_month(period);
        let month_label = if month_on { month_name(period, year, month) } else { "This month".to_owned() };
        let months = (self.menu == Some(Menu::ProfileMonths)).then(|| {
            let rows = (1..=month).rev().map(|m| {
                let v = format!("{year}-{m:02}");
                let glyph = if v == period { icon::CHECK } else { ' ' };
                w::menu_row(glyph, month_name(&v, year, month), th::TEXT, Message::ProfilePeriod(v))
            });
            w::menu_box(rows.collect())
        });
        let months = w::popup(w::pill_menu(month_label, month_on, toggle(Menu::ProfileMonths)), months, Message::OpenMenu(None));
        let years: &[i32] = match &self.recap {
            Load::Ready(r) => &r.years,
            _ => &[],
        };
        let this_year = year.to_string();
        let year_el: El<'_> = if years.len() > 1 {
            let year_on = is_year(period);
            let label = if year_on && period != this_year { period.to_owned() } else { "This year".to_owned() };
            let menu = (self.menu == Some(Menu::ProfileYears)).then(|| {
                let rows = years.iter().map(|y| {
                    let v = y.to_string();
                    let glyph = if v == period { icon::CHECK } else { ' ' };
                    let name = if v == this_year { "This year".to_owned() } else { v.clone() };
                    w::menu_row(glyph, name, th::TEXT, Message::ProfilePeriod(v))
                });
                w::menu_box(rows.collect())
            });
            w::popup(w::pill_menu(label, year_on, toggle(Menu::ProfileYears)), menu, Message::OpenMenu(None)).into()
        } else {
            chip("This year", period == this_year, this_year.clone())
        };
        row![chip("This week", period == "week", "week".to_owned()), months, year_el].spacing(th::S8).align_y(iced::Center).into()
    }

    pub(crate) fn mosaic<'a>(&'a self, covers: &'a [String], size: f32) -> El<'a> {
        let r = if size > 2.0 * th::SIDE_COVER { th::R_SHELF_COVER } else { th::R_COVER_SM };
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

    /// Recently played, with when.
    fn played_rows<'a>(&'a self, songs: &'a [PlayedTrack]) -> El<'a> {
        let list: Vec<Track> = songs.iter().map(|s| s.track.clone()).collect();
        let now = when::now_secs();
        column(songs.iter().enumerate().map(|(i, s)| {
            let r = row![
                Space::new().width(th::NUM_COL),
                self.cover_of(&s.track, PX_SMALL, th::COVER_ROW, th::R_COVER_SM),
                column![w::one(s.track.title.as_str(), th::TITLE, th::TEXT), w::one(s.track.artist_line(), th::SECONDARY, th::TEXT_2)].width(Length::Fill),
                w::t(ago_label(now - s.ts), th::SECONDARY, th::TEXT_2),
            ]
            .spacing(th::S14)
            .align_y(iced::Center);
            song_row(r.into(), Some(Message::PlayList(list.clone(), i)))
        }))
        .into()
    }
}

fn song_row<'a>(body: El<'a>, on: Option<Message>) -> El<'a> {
    fx::press(container(body).center_y(th::ROW).padding(Padding { left: th::S8, right: th::S12, ..Padding::ZERO }), on)
        .fills(iced::Color::TRANSPARENT, th::FILL_1, th::FILL_2, th::R_ROW)
        .dip(1.0)
        .width(Length::Fill)
        .into()
}

pub(crate) fn name_field_id() -> iced::widget::Id {
    iced::widget::Id::new("profile-name")
}

/// "Recently played" times: minutes and hours, then "Yesterday", then days.
fn ago_label(secs: f64) -> String {
    let hours = secs / 3600.0;
    if (24.0..48.0).contains(&hours) { "Yesterday".to_owned() } else { when::ago(secs) }
}

pub(crate) fn plural(n: usize, one: &str) -> String {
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

/// 12775 -> "12,775", as Wrapped writes its big numbers.
pub(crate) fn grouped(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "Play a few songs and your week fills in here." for the period picked.
fn empty_line(period: &str) -> String {
    let what = if is_year(period) {
        "year"
    } else if is_month(period) {
        "month"
    } else {
        "week"
    };
    format!("Play a few songs and your {what} fills in here.")
}

/// "2026" (not "week", which is four letters too).
fn is_year(p: &str) -> bool {
    p.len() == 4 && p.bytes().all(|b| b.is_ascii_digit())
}

/// "2026-12".
fn is_month(p: &str) -> bool {
    p.len() == 7 && p.as_bytes()[4] == b'-' && is_year(&p[..4]) && p[5..].bytes().all(|b| b.is_ascii_digit())
}

/// This Mac's year and month now.
fn this_month() -> (i64, u32) {
    let now = when::now_secs();
    let (y, m, _) = when::civil(when::local_day(now, when::utc_offset(now as i64)));
    (y, m)
}

/// "2026-11" -> "November"; this month is "This month".
fn month_name(period: &str, year: i64, month: u32) -> String {
    const NAMES: [&str; 12] =
        ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let m: u32 = period.get(5..7).and_then(|v| v.parse().ok()).unwrap_or(0);
    let y: i64 = period.get(..4).and_then(|v| v.parse().ok()).unwrap_or(0);
    if (y, m) == (year, month) {
        return "This month".to_owned();
    }
    let name = NAMES.get(m.wrapping_sub(1) as usize).copied().unwrap_or("");
    if y == year { name.to_owned() } else { format!("{name} {y}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_and_times_read_well() {
        assert_eq!(initial(" rowan"), Some("R".into()));
        assert_eq!(ago_label(30.0 * 3600.0), "Yesterday");
        assert_eq!(ago_label(12.0 * 60.0), "12 min ago");
    }

    #[test]
    fn the_big_number_reads_like_wrapped() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(12775), "12,775");
        assert_eq!(grouped(1234567), "1,234,567");
        assert!(is_year("2026") && !is_year("week") && is_month("2026-03") && !is_month("2026-3x"));
        assert_eq!(month_name("2026-12", 2026, 12), "This month");
        assert_eq!(month_name("2026-03", 2026, 12), "March");
        assert_eq!(month_name("2025-03", 2026, 12), "March 2025");
        assert_eq!(empty_line("2026"), "Play a few songs and your year fills in here.");
        assert_eq!(empty_line("week"), "Play a few songs and your week fills in here.");
    }
}
