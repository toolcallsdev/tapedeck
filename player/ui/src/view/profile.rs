//! Profile: who you are, then your week the way Spotify Wrapped shows a year: one huge number (minutes) on a
//! mint card with your #1 artist beside it, then ranked top artists and top songs with big rank numbers, then your
//! playlists and what you played last.
use super::El;
use crate::app::{App, Load, Menu, Message, Route};
use crate::covers::{PX_SHELF, PX_SMALL, Slot};
use crate::onboard::{self as ob, Step};
use crate::theme::{self as th, icon};
use crate::when;
use crate::widgets::{self as w, Pill};
use iced::widget::{Space, button, column, container, image, row, scrollable, text_input};
use iced::{Length, Padding, border};
use tapedeck_core::{PlayedTrack, PlaylistCard, Profile, Recap, RecapSong, TopArtist, Track};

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
        let (label, top_artists, top_songs): (&str, &[TopArtist], &[RecapSong]) = match &self.recap {
            Load::Ready(r) => (r.label.as_str(), &r.top_artists, &r.top_songs),
            _ => ("", &[], &[]),
        };
        let tops = column![section("Your top artists", label), self.ranked_artists(top_artists)];
        let songs = column![section("Your top songs", label), self.ranked_songs(top_songs)];
        let ranked: El<'a> = if two {
            row![tops.width(Length::FillPortion(1)), songs.width(Length::FillPortion(1))].spacing(th::PROFILE_COL_GAP).into()
        } else {
            column![tops, Space::new().height(th::S24), songs].into()
        };
        let left = column![
            section("Your playlists", &plural(p.playlists.len(), "playlist")),
            self.playlist_cards(&p.playlists, col_w),
        ];
        let right = column![section("Recently played", ""), self.played_rows(&p.recent)];
        let grid: El<'a> = if two {
            row![left.width(Length::FillPortion(1)), right.width(Length::FillPortion(1))].spacing(th::PROFILE_COL_GAP).into()
        } else {
            column![left, Space::new().height(th::S24), right].into()
        };
        let mut body = column![self.profile_head(p), Space::new().height(th::S24)]
            .push(self.period_picker())
            .push(Space::new().height(th::S12))
            .push(self.wrap_card(p, two))
            .push(Space::new().height(th::S28))
            .push(ranked)
            .push(Space::new().height(th::S28))
            .push(grid);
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
            let content: El<'_> = if wide < th::NARROW_BELOW {
                column![label, controls].spacing(th::S8).into()
            } else {
                row![label, controls].align_y(iced::Center).spacing(th::S12).into()
            };
            body = body.push(Space::new().height(th::S28)).push(content);
        }
        body.into()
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
        let downloads = match p.stats.downloads {
            0 => String::new(),
            n => format!(" · {} downloaded", plural(n as usize, "song")),
        };
        let mut sub = format!("{who}{downloads}{devices}");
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

    /// The period's minutes as one huge number, a line that says what it means, and its #1 artist beside it.
    fn wrap_card<'a>(&'a self, p: &'a Profile, wide: bool) -> El<'a> {
        let ink = th::ACCENT_INK;
        let soft = th::fade(ink, 0.72);
        let numbers: El<'a> = match &self.recap {
            Load::Ready(r) if r.plays == 0 => column![
                w::t(r.label.as_str(), th::LABEL, soft),
                Space::new().height(th::S12),
                w::t("Nothing played yet", th::WRAP_UNIT, ink),
                Space::new().height(th::S8),
                w::t(empty_line(&self.profile_period), th::WRAP_LINE, soft),
            ]
            .into(),
            Load::Ready(r) => {
                let streak = if self.profile_period == "week" { p.stats.streak_days } else { 0 };
                column![
                    w::t(r.label.as_str(), th::LABEL, soft),
                    Space::new().height(th::S8),
                    w::t(grouped(r.minutes), th::WRAP_NUM, ink),
                    w::t(if r.minutes == 1 { "minute listened" } else { "minutes listened" }, th::WRAP_UNIT, ink),
                    Space::new().height(th::S14),
                    w::t(recap_line(r, streak), th::WRAP_LINE, soft),
                ]
                .into()
            }
            Load::Failed(e) => column![
                w::t("Your numbers didn't load", th::WRAP_UNIT, ink),
                Space::new().height(th::S8),
                w::t(e.as_str(), th::WRAP_LINE, soft),
                Space::new().height(th::S12),
                w::pill(Some(icon::REFRESH), "Retry", &[], Pill::Secondary, false, Some(Message::ProfilePeriod(self.profile_period.clone()))),
            ]
            .into(),
            _ => column![w::t("Counting your minutes\u{2026}", th::WRAP_UNIT, soft)].into(),
        };
        let mut r = row![container(numbers).width(Length::Fill)].align_y(iced::Center).spacing(th::S24);
        let top = match &self.recap {
            Load::Ready(rc) => rc.top_artists.first(),
            _ => None,
        };
        if let (true, Some(a)) = (wide, top) {
            let t = Track { title: a.name.clone(), cover: a.cover.clone(), ..Default::default() };
            let top = column![
                self.cover_of(&t, PX_SHELF, th::WRAP_TOP, th::WRAP_TOP / 2.0),
                Space::new().height(th::S12),
                w::t("Your top artist", th::LABEL, soft),
                Space::new().height(th::S4),
                container(w::one(a.name.as_str(), th::COLUMN_TITLE, ink).shrink()).max_width(th::WRAP_TOP + th::S24 * 2.0),
            ]
            .align_x(iced::Center);
            let top = button(top)
                .padding(0)
                .style(|_, _| button::Style::default())
                .on_press_maybe(a.artist_id.clone().map(|id| Message::Go(Route::Artist(id))));
            r = r.push(top);
        }
        container(r)
            .padding(th::WRAP_PAD)
            .width(Length::Fill)
            .height(th::WRAP_H)
            .center_y(th::WRAP_H)
            .style(|_| container::Style { background: Some(th::wrap_card()), border: th::radius(th::R_PANEL), ..Default::default() })
            .into()
    }

    /// "Your top artists": rank, round photo, name, plays.
    fn ranked_artists<'a>(&'a self, artists: &'a [TopArtist]) -> El<'a> {
        if artists.is_empty() {
            // A line, like the song lists: `empty` fills the page, and inside this scrolling page it drew nothing.
            return w::t("Artists you play most show here.", th::SECONDARY, th::TEXT_2).into();
        }
        column(artists.iter().take(th::RANK_ROWS).enumerate().map(|(i, a)| {
            let t = Track { title: a.name.clone(), cover: a.cover.clone(), ..Default::default() };
            // PX_SHELF: the size artist photos are fetched at (PX_SMALL is never asked for, so it stayed blank).
            let art = self.cover_of(&t, PX_SHELF, th::RANK_IMG, th::RANK_IMG / 2.0);
            let on = a.artist_id.clone().map(|id| Message::Go(Route::Artist(id)));
            rank_row(i, art, a.name.as_str(), plural(a.plays as usize, "play"), on)
        }))
        .into()
    }

    /// "Your top songs": rank, cover, title, artist and plays. A click plays the list from that song; a song only
    /// Spotify's history knows has no YouTube Music id, so nothing to play.
    fn ranked_songs<'a>(&'a self, songs: &'a [RecapSong]) -> El<'a> {
        if songs.is_empty() {
            return w::t("Songs you play most show here.", th::SECONDARY, th::TEXT_2).into();
        }
        let playable: Vec<Track> = songs.iter().filter(|s| s.video_id.is_some()).map(RecapSong::track).collect();
        column(songs.iter().take(th::RANK_ROWS).enumerate().map(|(i, s)| {
            let t = s.track();
            let art = self.cover_of(&t, PX_SMALL, th::RANK_IMG, th::R_COVER_SM);
            let sub = [s.artist.clone().unwrap_or_default(), plural(s.plays as usize, "play")]
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join(" \u{b7} ");
            let on = s.video_id.as_ref().and_then(|v| playable.iter().position(|p| p.video_id.as_ref() == Some(v)));
            rank_row(i, art, s.title.as_deref().unwrap_or(""), sub, on.map(|k| Message::PlayList(playable.clone(), k)))
        }))
        .into()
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

    /// Recently played, with when.
    fn played_rows<'a>(&'a self, songs: &'a [PlayedTrack]) -> El<'a> {
        if songs.is_empty() {
            return w::t("Nothing played yet.", th::SECONDARY, th::TEXT_2).into();
        }
        let list: Vec<Track> = songs.iter().map(|s| s.track.clone()).collect();
        let now = when::now_secs();
        column(songs.iter().enumerate().map(|(i, s)| {
            let r = row![
                self.cover_of(&s.track, PX_SMALL, th::COVER_ROW, th::R_COVER_SM),
                column![w::one(s.track.title.as_str(), th::TITLE, th::TEXT), w::one(s.track.artist_line(), th::SECONDARY, th::TEXT_2)].width(Length::Fill),
                container(w::one(ago_label(now - s.ts), th::SECONDARY, th::TEXT_2).shrink()).align_right(th::UNDO_COL),
            ]
            .spacing(th::S12)
            .align_y(iced::Center);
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

/// One ranked row: a big rank number (#1 in mint), the picture, the name and a quiet second line.
fn rank_row<'a>(i: usize, art: El<'a>, name: &'a str, sub: String, on: Option<Message>) -> El<'a> {
    let n = if i == 0 { th::ACCENT } else { th::TEXT_2 };
    let r = row![
        container(w::t((i + 1).to_string(), th::RANK_T, n)).width(th::RANK_W),
        art,
        column![w::one(name, th::TITLE, th::TEXT), w::one(sub, th::SECONDARY, th::TEXT_2)].width(Length::Fill),
    ]
    .spacing(th::S14)
    .align_y(iced::Center);
    button(container(r).center_y(th::RANK_ROW))
        .padding([0.0, th::S8])
        .width(Length::Fill)
        .style(w::row_style(false, th::R_ROW))
        .on_press_maybe(on)
        .into()
}

/// 12775 -> "12,775", as Wrapped writes its big numbers.
fn grouped(n: u64) -> String {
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

/// "That's 3 hr 12 min of music · 41 songs · 12 artists · 5 days in a row": what the big number means (the web's words).
fn recap_line(r: &Recap, streak: u32) -> String {
    let (h, m) = (r.minutes / 60, r.minutes % 60);
    let time = match (h, m) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} hr"),
        (h, m) => format!("{h} hr {m} min"),
    };
    let mut parts = vec![format!("That's {time} of music")];
    if r.songs > 0 {
        parts.push(plural(r.songs as usize, "song"));
    }
    if r.artists > 0 {
        parts.push(plural(r.artists as usize, "artist"));
    }
    if streak > 1 {
        parts.push(format!("{streak} days in a row"));
    }
    parts.join(" \u{b7} ")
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
        assert_eq!(fit(420.0, th::PROFILE_PLAYLIST, th::S12, 4), 3);
        assert_eq!(fit(50.0, th::PROFILE_PLAYLIST, th::S12, 4), 1);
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
        let r = Recap { minutes: 192, plays: 60, songs: 41, artists: 12, ..Default::default() };
        assert_eq!(recap_line(&r, 5), "That's 3 hr 12 min of music \u{b7} 41 songs \u{b7} 12 artists \u{b7} 5 days in a row");
        let r = Recap { minutes: 45, plays: 1, songs: 1, artists: 1, ..Default::default() };
        assert_eq!(recap_line(&r, 1), "That's 45 min of music \u{b7} 1 song \u{b7} 1 artist");
        assert!(is_year("2026") && !is_year("week") && is_month("2026-03") && !is_month("2026-3x"));
        assert_eq!(month_name("2026-12", 2026, 12), "This month");
        assert_eq!(month_name("2026-03", 2026, 12), "March");
        assert_eq!(month_name("2025-03", 2026, 12), "March 2025");
        assert_eq!(empty_line("2026"), "Play a few songs and your year fills in here.");
        assert_eq!(empty_line("week"), "Play a few songs and your week fills in here.");
    }
}
