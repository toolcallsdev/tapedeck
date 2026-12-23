//! Onboarding steps 3 to 6 and a replay's welcome, over the whole window (`mockups-2026-12-07`, direction 1;
//! the welcome is direction 2's cover wall). State and step logic are in `crate::onboard`.
use super::El;
use crate::app::{App, Load, Message};
use crate::covers::PX_SHELF;
use crate::onboard::{self as ob, Msg, Onboarding, Pane, Step, THIS};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Cap, Pill, Tone};
use iced::widget::{Space, button, column, container, qr_code, row, text_input};
use iced::{Length, Padding};
use tapedeck_core::{ImportStarted, Track};

fn om(m: Msg) -> Message {
    Message::Onboard(m)
}

fn source_name(source: Option<&str>) -> &'static str {
    match source {
        Some("spotify") => "Spotify",
        Some("apple") => "Apple Music",
        _ => "YouTube Music",
    }
}

impl App {
    pub(crate) fn onboarding_view<'a>(&'a self, o: &'a Onboarding) -> El<'a> {
        match o.step {
            Step::Welcome | Step::Account => {
                let tiles = self.wall_tracks().iter().map(|t| self.cover_of(t, PX_SHELF, th::WALL_TILE, th::R_SHELF_COVER)).collect();
                ob::welcome(tiles, Some(om(Msg::Next)), None)
            }
            Step::Taste => self.ob_taste(o),
            Step::Playlists => self.ob_playlists(o),
            Step::Phone => self.ob_phone(o),
            Step::Done => self.ob_done(o),
        }
    }

    fn pane<'a>(&'a self, o: &'a Onboarding, title: El<'a>, sub: &'a str, content: El<'a>) -> Pane<'a, Message> {
        Pane {
            back: o.step.back(o.replay).map(|_| om(Msg::Back)),
            skip: o.step.skippable().then(|| om(Msg::Skip)),
            title,
            sub,
            content,
            above: None,
            cta: ob::primary("Continue", Some(om(Msg::Next)), Length::Fill, th::BUTTON_LG_H),
            step: Some(o.step),
        }
    }

    // ------------------------------------------------------------ 3 taste

    fn ob_taste<'a>(&'a self, o: &'a Onboarding) -> El<'a> {
        let chips = row(o.picks.iter().map(|p| {
            button(
                container(
                    row![w::t(p.name.as_str(), th::BUTTON, th::INVERSE), w::ico(icon::CLOSE, th::ICON_XS, th::fade(th::INVERSE, th::AUTOPLAY_ROW))]
                        .spacing(th::S6)
                        .align_y(iced::Center),
                )
                .center_y(th::NAV_PILL),
            )
            .padding([0.0, th::NAV_PILL_PAD])
            .height(th::NAV_PILL)
            .style(|_, _| button::Style { background: Some(th::TEXT.into()), border: th::radius(th::R_PILL), ..Default::default() })
            .on_press(om(Msg::Unpick(p.artist_id.clone())))
            .into()
        }))
        .spacing(th::S8)
        .wrap()
        .vertical_spacing(th::S8);
        let find = text_input("Find another artist", &o.query)
            .on_input(|s| om(Msg::Query(s)))
            .on_submit(om(Msg::Query(o.query.clone())))
            .icon(text_input::Icon {
                font: th::ICONS,
                code_point: icon::SEARCH,
                size: Some(th::ICON_SEARCH.into()),
                spacing: th::SEARCH_GAP,
                side: text_input::Side::Left,
            })
            .padding([th::FIELD_PAD_Y, th::S12])
            .size(th::BODY.size)
            .style(ob::field_style);
        let mut content = column![].spacing(th::S18);
        if !o.picks.is_empty() {
            content = content.push(chips);
        }
        let content = content.push(column![find, w::t(o.picks_line(), th::SECONDARY, th::TEXT_2)].spacing(th::S14));
        let title = ob::title(&[("What do you ", false), ("listen", true), (" to?", false)], th::PAGE_TITLE);
        let pane = self.pane(o, title, "Pick a few artists. Genius uses them to build your first Discover page.", content.into());
        ob::two_pane(pane, self.ob_artist_grid(o))
    }

    fn ob_artist_grid<'a>(&'a self, o: &'a Onboarding) -> El<'a> {
        let searching = !o.query.trim().is_empty();
        let state = if searching { o.results.as_ref().unwrap_or(&o.suggest) } else { &o.suggest };
        let cards = o.cards();
        let note = |s: String| -> El<'a> { container(w::t(s, th::SECONDARY, th::TEXT_2)).width(th::IMPORT_CARD_W).center_x(th::IMPORT_CARD_W).into() };
        match state {
            Load::Failed(_) => return note("Tapedeck couldn't load artists. Search for one on the left.".into()),
            Load::Ready(_) if cards.is_empty() && searching => return note(format!("No artists found for “{}”.", o.query.trim())),
            Load::Ready(_) if cards.is_empty() => return note("Search for an artist on the left.".into()),
            _ => {}
        }
        let box_ = th::PICK_PHOTO + 2.0 * th::PICK_HALO;
        let loading = !matches!(state, Load::Ready(_));
        let tile = |a: Option<Track>| -> El<'a> {
            let Some(a) = a else {
                let skel = container(w::skel(th::PICK_PHOTO, th::PICK_PHOTO, th::PICK_PHOTO / 2.0, 1.0)).center(box_);
                return column![skel, container(w::skel(th::SKEL_CARD_2 / 2.0, th::SKEL_LINE_2_H, th::R_KEYCAP, 1.0)).center_x(th::PICK_TILE_W)]
                    .spacing(th::S4)
                    .width(th::PICK_TILE_W)
                    .into();
            };
            let on = a.artist_id.as_deref().is_some_and(|id| o.picked(id));
            let dim = !on && !o.picks.is_empty();
            let photo = self.cover_faded(&a, PX_SHELF, th::PICK_PHOTO, th::PICK_PHOTO / 2.0, if dim { th::PICK_DIM } else { 1.0 });
            let circle = |size: f32, c: iced::Color| -> El<'a> {
                container(container(Space::new()).width(size).height(size).style(move |_| container::Style {
                    background: Some(c.into()),
                    border: th::radius(size / 2.0),
                    ..Default::default()
                }))
                .center(box_)
                .into()
            };
            let mut layers = iced::widget::stack![];
            if on {
                layers = layers.push(circle(box_, th::ACCENT_HALO)).push(circle(th::PICK_PHOTO + 2.0 * th::PICK_RING, th::ACCENT));
            }
            layers = layers.push(container(photo).center(box_));
            if on {
                let badge = container(w::ico(icon::CHECK, th::ICON_PAGER, th::ACCENT_INK)).center(th::PICK_CHECK).style(|_| container::Style {
                    background: Some(th::ACCENT.into()),
                    border: th::border(th::CHECK_RING, th::PICK_CHECK / 2.0),
                    ..Default::default()
                });
                let inset = th::PICK_HALO - th::PICK_RING;
                layers = layers.push(
                    container(badge)
                        .width(box_)
                        .height(box_)
                        .align_x(iced::alignment::Horizontal::Right)
                        .align_y(iced::alignment::Vertical::Bottom)
                        .padding(Padding { right: inset, bottom: inset, ..Padding::ZERO }),
                );
            }
            let label = container(w::one(a.title.clone(), th::LABEL, if on || o.picks.is_empty() { th::TEXT } else { th::TEXT_2 }).shrink())
                .center_x(th::PICK_TILE_W);
            button(column![layers.width(box_).height(box_), label].spacing(th::S4).align_x(iced::Center).width(th::PICK_TILE_W))
                .padding(0)
                .style(|_, _| button::Style::default())
                .on_press(om(Msg::Toggle(a)))
                .into()
        };
        let shown: Vec<Option<Track>> = if loading {
            vec![None; th::PICK_COLS * th::PICK_ROWS]
        } else {
            cards.into_iter().take(th::PICK_COLS * th::PICK_ROWS).map(Some).collect()
        };
        let rows = shown.chunks(th::PICK_COLS).map(|r| row(r.iter().map(|a| tile(a.clone()))).spacing(th::PICK_COL_GAP).into());
        column(rows).spacing(th::PICK_ROW_GAP).into()
    }

    // ------------------------------------------------------------ 4 playlists

    fn ob_playlists<'a>(&'a self, o: &'a Onboarding) -> El<'a> {
        let link = text_input("Paste a playlist link", &o.link)
            .on_input(|s| om(Msg::Link(s)))
            .on_submit(om(Msg::Import))
            .icon(text_input::Icon {
                font: th::ICONS,
                code_point: icon::LINK,
                size: Some(th::ICON_SEARCH.into()),
                spacing: th::S8,
                side: text_input::Side::Left,
            })
            .font(th::MONO)
            .padding([th::FIELD_PAD_Y, th::S12])
            .size(th::MONO_BODY.size)
            .style(ob::field_style);
        let src = |g: char, s: &'a str| -> El<'a> { row![w::ico(g, th::ICON_SEARCH, th::TEXT_2), w::t(s, th::SECONDARY, th::TEXT_2)].spacing(th::S6).align_y(iced::Center).into() };
        let sources = row![src(icon::YOUTUBE, "YouTube Music"), src(icon::SPOTIFY, "Spotify"), src(icon::APPLE, "Apple Music")].spacing(th::S16);
        let mut content = column![ob::labeled("Playlist link", link), Space::new().height(th::S12), sources];
        let status: Option<El<'a>> = match &o.import {
            None => None,
            Some(Load::Loading | Load::Idle) => Some(w::t("Reading the playlist…", th::SECONDARY, th::TEXT_2).into()),
            Some(Load::Failed(e)) => Some(w::t(e.clone(), th::SECONDARY, th::DANGER).into()),
            Some(Load::Ready(s)) => o.import_progress().map(|(n, total, done)| {
                let missed = o.playlist.as_ref().map_or(0, |p| p.missed.len());
                let head = if done { "All done" } else { "Matching songs…" };
                let frac = if total == 0 { 0.0 } else { n as f32 / total as f32 };
                let foot = if done { finished_line(s, missed) } else { "It keeps going if you continue.".to_owned() };
                column![
                    row![w::t(head, th::SECONDARY, th::TEXT), Space::new().width(Length::Fill), w::t(format!("{n} of {total}"), th::NUM, th::TEXT_2)]
                        .align_y(iced::Center),
                    Space::new().height(th::S8),
                    rail(frac),
                    Space::new().height(th::CAPTION_GAP),
                    w::t(foot, th::SECONDARY, th::TEXT_2),
                ]
                .into()
            }),
        };
        if let Some(s) = status {
            content = content.push(Space::new().height(th::S28)).push(s);
        }
        let title = ob::title(&[("Bring your ", false), ("playlists", true)], th::PAGE_TITLE);
        let pane = self.pane(o, title, "Paste a playlist link. Tapedeck finds each song in its catalog and keeps the order.", content.into());
        ob::two_pane(pane, self.ob_import_card(o))
    }

    fn ob_import_card<'a>(&'a self, o: &'a Onboarding) -> El<'a> {
        let started = o.import.as_ref().and_then(|l| l.ready());
        let items: Vec<&Track> = o.playlist.as_ref().map(|p| p.items.iter().map(|i| &i.track).collect()).unwrap_or_default();
        let importing = o.importing();
        let cover: El<'a> = match items.first() {
            Some(t) => w::shadowed(self.cover_of(t, PX_SHELF, th::COVER_DETAIL, th::R_ROW), th::R_ROW, th::SHADOW_COVER),
            None => w::skel(th::COVER_DETAIL, th::COVER_DETAIL, th::R_ROW, 1.0),
        };
        let head: El<'a> = match started {
            Some(s) => {
                let total = o.playlist.as_ref().map_or(0, |p| p.items.len() + p.missed.len()).max(s.total as usize);
                let chip = if importing { w::chip(Some(icon::CIRCLE_NOTCH), "Importing", Tone::Ok) } else { w::chip(Some(icon::CHECK), "Imported", Tone::Ok) };
                column![
                    w::one(s.name.as_str(), th::DETAIL_TITLE, th::TEXT),
                    Space::new().height(th::LINE_GAP),
                    w::t(format!("{} · {total} songs", source_name(s.source.as_deref())), th::SECONDARY, th::TEXT_2),
                    Space::new().height(th::CAPTION_GAP),
                    chip,
                ]
                .into()
            }
            None => column![
                w::t("Your playlist", th::DETAIL_TITLE, th::TEXT_3),
                Space::new().height(th::LINE_GAP),
                w::t("It fills in here as songs are found.", th::SECONDARY, th::TEXT_3),
            ]
            .into(),
        };
        let mut body = column![
            row![cover, head].spacing(th::S16).align_y(iced::Center),
            Space::new().height(th::S16),
            container(Space::new()).width(Length::Fill).height(th::LINE_W).style(|_| container::Style { background: Some(th::LINE.into()), ..Default::default() }),
            Space::new().height(th::S4),
        ];
        for t in items.iter().take(th::IMPORT_ROWS) {
            body = body.push(
                row![
                    self.cover_of(t, PX_SHELF, th::COVER_ROW, th::R_COVER_SM),
                    column![w::one(t.title.as_str(), th::TITLE, th::TEXT), w::one(t.artist_line(), th::SECONDARY, th::TEXT_2)].width(Length::Fill),
                    w::ico(icon::CHECK_CIRCLE, th::ICON_SM, th::ACCENT),
                ]
                .spacing(th::S12)
                .align_y(iced::Center)
                .height(th::IMPORT_ROW),
            );
        }
        let placeholders = if started.is_none() { th::IMPORT_ROWS - 2 } else if importing { 2 } else { 0 };
        for k in 0..placeholders.min(th::IMPORT_ROWS.saturating_sub(items.len().min(th::IMPORT_ROWS))) {
            let a = 1.0 - k as f32 * 0.2;
            body = body.push(
                row![
                    w::skel(th::COVER_ROW, th::COVER_ROW, th::R_COVER_SM, a),
                    column![
                        w::skel(th::SKEL_LINE_1 - th::SKEL_LINE_STEP * (k % 2) as f32, th::SKEL_LINE_1_H, th::R_COVER_XS, a),
                        w::skel(th::SKEL_LINE_2, th::SKEL_LINE_2_H, th::R_COVER_XS, a)
                    ]
                    .spacing(th::S6),
                ]
                .spacing(th::S12)
                .align_y(iced::Center)
                .height(th::IMPORT_ROW),
            );
        }
        let card = container(body)
            .width(th::IMPORT_CARD_W)
            .padding(Padding { top: th::S18, right: th::S18, bottom: th::S8, left: th::S18 })
            .style(|_| container::Style {
                background: Some(th::PANEL.into()),
                border: th::border(th::LINE, th::R_PANEL),
                shadow: th::SHADOW_PANE[0],
                ..Default::default()
            });
        card.into()
    }

    // ------------------------------------------------------------ 5 phone

    fn ob_phone<'a>(&'a self, o: &'a Onboarding) -> El<'a> {
        let addr = self.phone_address();
        let user = self.whoami.as_ref().and_then(|w| w.username.clone());
        let mut content = column![];
        match &addr {
            Some(a) => {
                let (scheme, rest) = a.split_once("://").map_or(("", a.as_str()), |(s, r)| (s, r));
                let shown = row![
                    w::t(if scheme.is_empty() { String::new() } else { format!("{scheme}://") }, th::MONO_FIELD, th::TEXT_2),
                    w::t(rest.to_owned(), th::MONO_FIELD, th::TEXT)
                ];
                let copy = w::pill(Some(icon::COPY), if o.copied { "Copied" } else { "Copy" }, &[], Pill::Ghost, true, Some(om(Msg::Copy)));
                let field = container(row![shown, Space::new().width(Length::Fill), copy].align_y(iced::Center))
                    .center_y(th::FIELD_H)
                    .padding(Padding { top: 0.0, right: th::S6, bottom: 0.0, left: th::S12 })
                    .style(|_| container::Style { background: Some(th::FILL_1.into()), border: th::border(th::LINE_2, th::R_FIELD), ..Default::default() });
                content = content.push(ob::labeled(format!("This {THIS}'s address on your Wi-Fi"), field));
            }
            None => {
                content = content.push(w::t(
                    format!("This {THIS} isn't on a Wi-Fi network right now. Join one, then open this tour again from your Profile page."),
                    th::BODY,
                    th::TEXT_2,
                ));
            }
        }
        let step = |n: &'a str, body: El<'a>| -> El<'a> {
            let num = container(w::t(n, th::STEP_NUM_T, th::TEXT_2)).center(th::STEP_NUM).style(|_| container::Style {
                background: Some(th::FILL_1.into()),
                border: th::border(th::LINE_2, th::R_STEP_NUM),
                ..Default::default()
            });
            row![num, body].spacing(th::S12).align_y(iced::Center).into()
        };
        let sign_in: El<'a> = match user {
            Some(u) => ob::title(&[("Sign in as ", false), (&format!("{u}."), false)], th::BODY),
            None => w::t("Sign in with your username and password.", th::BODY, th::TEXT).into(),
        };
        content = content.push(Space::new().height(th::S24)).push(
            column![
                step("1", w::t(format!("Join the same Wi-Fi as this {THIS}."), th::BODY, th::TEXT).into()),
                step("2", w::t("Point your phone's camera at the code.", th::BODY, th::TEXT).into()),
                step("3", sign_in),
            ]
            .spacing(th::S14),
        );
        if let Some(refused) = o.refused() {
            content = content.push(Space::new().height(th::S24)).push(w::t(refused, th::SECONDARY, th::WARN));
        }
        let title = ob::title(&[("Listen on your ", false), ("phone", true)], th::PAGE_TITLE);
        let pane = self.pane(o, title, "Open Tapedeck in your phone's browser. Add it to your Home Screen to use it like an app.", content.into());
        let right: El<'a> = match &o.qr {
            Some((_, data)) => {
                let code = qr_code(data).total_size(th::QR_CODE).style(|_| qr_code::Style { cell: th::BASE, background: th::TEXT });
                column![
                    w::shadow_one(
                        container(code).center(th::QR_BOX).style(|_| container::Style { background: Some(th::TEXT.into()), border: th::radius(th::R_HERO), ..Default::default() }),
                        th::R_HERO,
                        th::SHADOW_COVER[0]
                    ),
                    Space::new().height(th::S18),
                    row![w::ico(icon::WIFI, th::ICON_SEARCH, th::TEXT_2), w::t("Works on phones on the same Wi-Fi", th::SECONDARY, th::TEXT_2)]
                        .spacing(th::S6)
                        .align_y(iced::Center),
                ]
                .align_x(iced::Center)
                .into()
            }
            None => column![w::ico(icon::WIFI, th::ICON_EMPTY, th::TEXT_3), w::t("No Wi-Fi address yet", th::SECONDARY, th::TEXT_2)]
                .spacing(th::EMPTY_ICON_GAP)
                .align_x(iced::Center)
                .into(),
        };
        ob::two_pane(pane, right)
    }

    // ------------------------------------------------------------ 6 done

    fn ob_done<'a>(&'a self, o: &'a Onboarding) -> El<'a> {
        let name = self.whoami.as_ref().and_then(|w| w.username.clone());
        let title: El<'a> = match name {
            Some(n) => ob::title(&[("You're ", false), ("all set", true), (&format!(", {n}."), false)], th::HERO),
            None => ob::title(&[("You're ", false), ("all set", true), (".", false)], th::HERO),
        };
        let shelf = self.feed().and_then(|f| f.shelves.iter().find(|s| s.items.iter().any(|t| t.cover.is_some())));
        let card = |t: Option<&'a Track>| -> El<'a> {
            let Some(t) = t else {
                return column![
                    w::skel(th::DONE_COVER, th::DONE_COVER, th::R_SHELF_COVER, 1.0),
                    Space::new().height(th::CAPTION_GAP),
                    w::skel(th::SKEL_CARD_1, th::SKEL_LINE_1_H, th::R_COVER_XS, 1.0),
                    Space::new().height(th::S6),
                    w::skel(th::SKEL_CARD_2, th::SKEL_LINE_2_H, th::R_COVER_XS, 1.0),
                ]
                .width(th::DONE_COVER)
                .into();
            };
            column![
                w::shadowed(self.cover_of(t, PX_SHELF, th::DONE_COVER, th::R_SHELF_COVER), th::R_SHELF_COVER, th::SHADOW_COVER),
                Space::new().height(th::CAPTION_GAP),
                w::one(t.title.as_str(), th::TITLE, th::TEXT),
                Space::new().height(th::CAPTION_LINE_GAP),
                w::one(t.artist_line(), th::SECONDARY, th::TEXT_2),
            ]
            .width(th::DONE_COVER)
            .into()
        };
        let (head, sub, cards): (String, String, Vec<El<'a>>) = match shelf {
            Some(s) => (
                s.title.clone(),
                s.subtitle.clone().unwrap_or_default(),
                s.items.iter().filter(|t| t.cover.is_some()).take(th::DONE_COVERS).map(|t| card(Some(t))).collect(),
            ),
            None if matches!(self.feed, Load::Failed(_)) => (String::new(), String::new(), Vec::new()),
            None => ("Your first shelf".into(), "Building it from your picks…".into(), (0..th::DONE_COVERS).map(|_| card(None)).collect()),
        };
        let mut middle = column![].spacing(th::S12);
        if o.seed_failed {
            middle = middle.push(w::t("Your picks didn't save. Discover starts from YouTube Music's home until you play a few songs.", th::SECONDARY, th::WARN));
        }
        if let Some(refused) = o.refused() {
            middle = middle.push(w::t(refused, th::SECONDARY, th::WARN));
        }
        if cards.is_empty() {
            middle = middle.push(w::t("Discover fills in as soon as Tapedeck reaches YouTube Music.", th::SECONDARY, th::TEXT_2));
        }
        if !cards.is_empty() {
            middle = middle.push(
                row![w::t(head, th::SECTION, th::TEXT), w::t(sub, th::SECONDARY, th::TEXT_2)].spacing(th::SHELF_TITLE_GAP).align_y(iced::Alignment::End),
            );
            middle = middle.push(row(cards).spacing(th::SHELF_GAP));
        }
        let tip = |glyph: char, t1: &'static str, t2: &'static str, right: Option<El<'a>>| -> El<'a> {
            let glyph_box = container(w::ico(glyph, th::ICON, th::ACCENT))
                .center(th::ICON_BUTTON)
                .style(|_| container::Style { background: Some(th::FILL_2.into()), border: th::radius(th::R_ICON_BUTTON), ..Default::default() });
            let mut r = row![glyph_box, column![w::t(t1, th::TITLE, th::TEXT), w::t(t2, th::SECONDARY, th::TEXT_2)].width(Length::Fill)]
                .spacing(th::S12)
                .align_y(iced::Center);
            if let Some(x) = right {
                r = r.push(x);
            }
            container(r)
                .padding([th::S12, th::S16])
                .width(Length::Fill)
                .style(|_| container::Style { background: Some(th::FILL_1.into()), border: th::radius(th::R_TIP), ..Default::default() })
                .into()
        };
        let tips = row![
            tip(icon::SEARCH, "Search from anywhere", "Find a song, or paste a link.", Some(w::keys(&[Cap::Cmd, Cap::K("K")]))),
            tip(icon::UNDO, "See this tour again", "It's on your Profile page.", None),
        ]
        .spacing(th::S12);
        let body = column![
            Space::new().height(th::DONE_TOP),
            container(title).center_x(Length::Fill),
            Space::new().height(th::CAPTION_GAP),
            container(w::t("Your first Discover shelf is ready. It changes as you play.", th::BODY, th::TEXT_2)).center_x(Length::Fill),
            Space::new().height(th::S28),
            container(column![middle, Space::new().height(th::S24), tips].width(th::DONE_W)).center_x(Length::Fill),
            Space::new().height(Length::Fill),
            container(ob::primary("Open Tapedeck", Some(om(Msg::Finish)), Length::Fixed(th::OPEN_W), th::BUTTON_LG_H)).center_x(Length::Fill),
            container(ob::dots::<Message>(Step::Done.index())).center_x(Length::Fill).padding([th::DOTS_PAD_Y, 0.0]),
        ];
        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style { background: Some(th::BASE.into()), ..Default::default() })
            .into()
    }
}

/// What a finished import brought over, and why that isn't the whole playlist.
fn finished_line(s: &ImportStarted, missed: usize) -> String {
    let line = match missed {
        0 if s.truncated => format!("The first {} songs are in your playlist.", super::profile::grouped(s.total.into())),
        0 => "Every song is in your playlist.".to_owned(),
        n => format!("{n} of them aren't in the catalog; the rest are in your playlist."),
    };
    if s.truncated { format!("{line} {}", super::playlists::truncated_line(s.source.as_deref())) } else { line }
}

/// A 4 px rail filled `frac` of the way in the accent (import progress). Neither part is ever 0: a part of 0 is laid out
/// over the whole width, and the rail shows the opposite.
fn rail<'a>(frac: f32) -> El<'a> {
    let frac = frac.clamp(0.0, 1.0);
    let part = |n: f32, c: iced::Color| container(Space::new()).width(Length::FillPortion((n * 1000.0).round().max(1.0) as u16)).height(th::SEEK_H).style(move |_| container::Style {
        background: Some(c.into()),
        border: th::radius(th::SEEK_H / 2.0),
        ..Default::default()
    });
    row![part(frac, th::ACCENT), part(1.0 - frac, th::RAIL)].into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::advanced::{layout::Limits, renderer::Headless, widget::Tree};
    use iced::Size;

    /// How much of a bar 400 px wide is filled. The setup's has a line of text above it.
    fn filled(mut bar: El<'_>, under_text: bool) -> f32 {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let r = rt.block_on(<iced::Renderer as Headless>::new(th::SANS, iced::Pixels(16.0), Some("tiny-skia"))).expect("a renderer without a window");
        let mut tree = Tree::new(&bar);
        let node = bar.as_widget_mut().layout(&mut tree, &r, &Limits::new(Size::ZERO, Size::new(400.0, 100.0)));
        let bar = if under_text { &node.children()[1] } else { &node };
        bar.children()[0].size().width
    }

    /// The bars of the welcome are empty at the start and full at the end.
    #[test]
    fn a_bar_is_empty_at_the_start_and_full_at_the_end() {
        for (frac, px) in [(0.0, 0.0), (0.5, 200.0), (1.0, 400.0)] {
            let setup = ob::progress_line("Getting Tapedeck ready".into(), "", frac, frac >= 1.0);
            for (name, got) in [("import", filled(rail(frac), false)), ("setup", filled(setup, true))] {
                assert!((got - px).abs() <= 1.0, "{name} at {frac}: {got} of 400 px");
            }
        }
    }
}
