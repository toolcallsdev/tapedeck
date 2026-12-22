//! The first-run tour: five bubbles, one at a time, each pinned to the control it explains.
//! The desktop app starts it once, after setup's "ready" card; Skip or Done ends it.
use super::El;
use crate::app::{App, Message};
use crate::coach::{Side, coach};
use crate::theme as th;
use crate::widgets as w;
use iced::widget::{Space, button, column, container, row};
use iced::{Background, Length, Padding};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    Search,
    Discover,
    Library,
    Account,
    Lyrics,
}

/// In order: the control, its title, and one or two sentences about it.
pub(crate) const fn stops(macos: bool) -> [(Stop, &'static str, &'static str); 5] {
    [
        (
            Stop::Search,
            "Search",
            w::platform_str(
                macos,
                "Find any song, album or artist, or paste a song link. Press ⌘K from anywhere.",
                "Find any song, album or artist, or paste a song link. Press Ctrl+K from anywhere.",
            ),
        ),
        (Stop::Discover, "Home", "Your home page: mixes and shelves of music picked from what you play."),
        (Stop::Library, "Your Library", "Your playlists, liked songs and downloads. The + makes a playlist or imports one."),
        (Stop::Account, "Your account", "See who's signed in, or sign out. Your phone uses the same username and password."),
        (Stop::Lyrics, "Lyrics", "Sing along: the microphone shows the words of the song that's playing."),
    ]
}

/// In order: the control, its title, and one or two sentences about it.
pub(crate) const STOPS: [(Stop, &str, &str); 5] = stops(w::IS_MACOS);

const BUBBLE_W: f32 = 300.0;
const GAP: f32 = 10.0;

impl App {
    /// The stop on screen now, if any.
    fn tour_stop(&self) -> Option<(usize, Stop, &'static str, &'static str)> {
        let i = self.tour?;
        STOPS.get(i).map(|&(stop, title, body)| (i, stop, title, body))
    }

    /// `el` with the tour bubble pinned to it when the tour is at `stop` (wide layout only).
    pub(crate) fn tour_at<'a>(&'a self, stop: Stop, side: Side, el: El<'a>) -> El<'a> {
        self.tour_at_gap(stop, side, 0.0, el)
    }

    /// As `tour_at`, with `extra` more space between the control and the bubble (for a control beside a taller one).
    pub(crate) fn tour_at_gap<'a>(&'a self, stop: Stop, side: Side, extra: f32, el: El<'a>) -> El<'a> {
        match self.tour_stop() {
            Some((i, s, title, body)) if s == stop && !self.narrow() => coach(el, bubble(i, title, body), side, GAP + extra).into(),
            _ => el,
        }
    }

    /// The narrow (390) layout has other controls, so the stop shows as a card above the player instead.
    pub(crate) fn tour_card(&self) -> Option<El<'_>> {
        let (i, _, title, body) = self.tour_stop()?;
        Some(
            container(bubble(i, title, body))
                .align_bottom(Length::Fill)
                .center_x(Length::Fill)
                .padding(Padding { bottom: 140.0, ..Padding::ZERO })
                .into(),
        )
    }
}

fn bubble<'a>(i: usize, title: &'a str, body: &'a str) -> El<'a> {
    let last = i + 1 == STOPS.len();
    let next = button(container(w::t(if last { "Done" } else { "Next" }, th::BUTTON, th::INVERSE)).center_y(32.0))
        .padding([0.0, 14.0])
        .height(32.0)
        .style(|_, status| button::Style {
            background: Some(Background::Color(match status {
                button::Status::Pressed => th::mix(th::TEXT, th::BASE, th::PRESSED_MIX),
                _ => th::TEXT,
            })),
            border: th::radius(th::R_PILL),
            ..Default::default()
        })
        .on_press(if last { Message::TourEnd } else { Message::TourNext });
    let mut actions = row![w::t(format!("{} of {}", i + 1, STOPS.len()), th::SECONDARY_SM, th::TEXT_3), Space::new().width(Length::Fill)]
        .spacing(th::S8)
        .align_y(iced::Center);
    if !last {
        actions = actions.push(
            button(container(w::t("Skip", th::BUTTON, th::TEXT_2)).center_y(32.0))
                .padding([0.0, 10.0])
                .height(32.0)
                .style(|_, status| button::Style {
                    background: matches!(status, button::Status::Hovered | button::Status::Pressed).then(|| th::FILL_2.into()),
                    border: th::radius(th::R_PILL),
                    ..Default::default()
                })
                .on_press(Message::TourEnd),
        );
    }
    actions = actions.push(next);
    container(
        column![w::t(title, th::TITLE, th::TEXT), w::t(body, th::SECONDARY, th::TEXT_2), Space::new().height(th::S4), actions]
            .spacing(th::S6),
    )
    .padding(th::S16)
    .width(BUBBLE_W)
    .style(|_| container::Style {
        background: Some(th::SOLID.into()),
        border: th::border(th::ACCENT, th::R_BOX),
        shadow: th::SHADOW_TOAST,
        ..Default::default()
    })
    .into()
}
