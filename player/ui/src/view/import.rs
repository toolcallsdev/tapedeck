//! Bring your library: drop the account export Spotify, Apple or Google sent you, watch it match, read what came
//! over and what didn't. The right column says how to ask each service for its export.

use super::El;
use super::parts::{page, page_head};
use super::settings::{boxed, sect, two_columns};
use crate::app::{App, Load, Message, Route};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Pill};
use iced::widget::{Space, column, container, row};
use iced::{Length, Padding};
use tapedeck_core::{ImportJob, thousands};

/// One service's guide: name, icon, the official page, and the steps in order.
struct Guide {
    name: &'static str,
    glyph: char,
    link: &'static str,
    link_label: &'static str,
    steps: &'static [&'static str],
}

const GUIDES: [Guide; 3] = [
    Guide {
        name: "Spotify",
        glyph: icon::SPOTIFY,
        link: "https://www.spotify.com/account/privacy/",
        link_label: "Open Spotify privacy settings",
        steps: &[
            "Open your Spotify privacy settings and sign in.",
            "Under Download your data, tick Account data and ask for it.",
            "Spotify emails you a link. It can take up to 5 days.",
            "Download the zip and drop it here.",
        ],
    },
    Guide {
        name: "Apple Music",
        glyph: icon::MUSIC_NOTES,
        link: "https://privacy.apple.com/",
        link_label: "Open Apple Data and Privacy",
        steps: &[
            "Fastest: in the Music app, choose File > Library > Export Library, then drop Library.xml here.",
            "Or ask Apple Data and Privacy for a copy of Apple Media Services information.",
            "Apple emails you when it is ready. It can take up to 7 days.",
            "Download the zip and drop it here.",
        ],
    },
    Guide {
        name: "YouTube Music",
        glyph: icon::RADIO,
        link: "https://takeout.google.com/",
        link_label: "Open Google Takeout",
        steps: &[
            "Open Google Takeout. Click Deselect all, then tick YouTube and YouTube Music.",
            "Under All YouTube data included, keep music library, playlists and subscriptions. Untick videos.",
            "Google emails you a link. It can take hours or days.",
            "Download the zip and drop it here.",
        ],
    },
];

/// A line of body text that wraps (13.5, `text-2`).
fn line<'a>(s: impl iced::widget::text::IntoFragment<'a>) -> El<'a> {
    w::t(s, th::BODY_SM, th::TEXT_2).into()
}

/// A box with padding around free content (the settings boxes hold fixed-height rows).
fn panel<'a>(content: El<'a>) -> El<'a> {
    boxed(vec![container(content).padding([th::S16, th::SETTINGS_PAD_X]).width(Length::Fill).into()])
}

/// The bar under "Matching 412 of 2,031 songs".
fn bar<'a>(fraction: f32) -> El<'a> {
    let done = (fraction.clamp(0.0, 1.0) * 1000.0).round() as u16;
    let fill = |c, n: u16| -> El<'a> {
        container(Space::new()).width(Length::FillPortion(n.max(1))).height(th::S6).style(w::surface(c, None, th::R_PILL)).into()
    };
    let mut r = row![].width(Length::Fill);
    if done > 0 {
        r = r.push(fill(th::ACCENT, done));
    }
    if done < 1000 {
        r = r.push(fill(th::FILL_2, 1000 - done));
    }
    container(r).width(Length::Fill).clip(true).style(w::surface(th::FILL_2, None, th::R_PILL)).into()
}

/// What the finished import brought over, one sentence per kind.
pub(crate) fn summary_lines(j: &ImportJob) -> Vec<String> {
    let mut out = Vec::new();
    if j.playlists > 0 {
        let s = if j.playlists == 1 { "" } else { "s" };
        out.push(format!("{} playlist{s}: {} of {} songs found.", thousands(j.playlists), thousands(j.songs.matched), thousands(j.songs.total)));
    }
    if j.likes.total > 0 {
        out.push(format!(
            "Liked songs: {} of {} found, {} new likes.",
            thousands(j.likes.matched),
            thousands(j.likes.total),
            thousands(j.likes.added)
        ));
    }
    if j.artists.total > 0 {
        out.push(format!("Artists: {} of {} found. They shape your Discover feed.", thousands(j.artists.matched), thousands(j.artists.total)));
    }
    out
}

impl App {
    pub(crate) fn import_view(&self) -> El<'_> {
        let head = page_head("Bring your library", "Playlists, liked songs and artists from another service", Space::new().into());
        let left = vec![self.import_drop(), self.import_status()];
        let right: Vec<El<'_>> = GUIDES.iter().map(guide).collect();
        page(head, self.list_scroll(two_columns(left, right)))
    }

    fn import_drop(&self) -> El<'_> {
        let busy = self.import_running() || self.import_sending();
        let note: El<'_> = match &self.import_note {
            Some((true, e)) => row![w::ico(icon::WARNING, th::ICON_SM, th::DANGER), w::t(e.as_str(), th::BODY_SM, th::DANGER)]
                .spacing(th::S8)
                .align_y(iced::Center)
                .into(),
            Some((false, n)) => line(n.as_str()),
            None if !self.import_skipped.is_empty() => {
                w::t(format!("Left out: {}", self.import_skipped.join(", ")), th::SECONDARY, th::TEXT_3).align_x(iced::Center).into()
            }
            None => Space::new().into(),
        };
        let body = column![
            w::ico(icon::DOWNLOAD, th::ICON_EMPTY, th::TEXT_2),
            Space::new().height(th::S12),
            w::t("Drop the zip or folder here", th::SECTION, th::TEXT),
            Space::new().height(th::S6),
            container(
                w::t(
                    "Leaving Spotify, Apple Music or YouTube Music? Ask the service for a copy of your data, then drop it here. \
                     Tapedeck reads only your playlists, liked songs, followed artists and Spotify listening history.",
                    th::BODY_SM,
                    th::TEXT_3
                )
                .align_x(iced::Center)
            )
            .max_width(th::EMPTY_LINE_W),
            Space::new().height(th::S16),
            w::pill(Some(icon::PLUS), "Choose file or folder…", &[], Pill::Primary, false, (!busy).then_some(Message::ImportChoose)),
            Space::new().height(th::S12),
            note,
        ]
        .align_x(iced::Center);
        let zone = container(body)
            .padding([th::S24, th::S16])
            .width(Length::Fill)
            .center_x(Length::Fill)
            .style(w::surface(th::FILL_1, Some(th::LINE_2), th::R_BOX));
        sect("Your export", None, zone.into())
    }

    fn import_status(&self) -> El<'_> {
        let job = match &self.import {
            Load::Ready(Some(j)) => j,
            Load::Failed(e) => return sect("Last import", None, self.failure_line(e, Message::Go(Route::Import))),
            _ => return Space::new().into(),
        };
        if job.running() {
            let body = column![
                w::t(job.progress_line(), th::TITLE, th::TEXT),
                Space::new().height(th::S12),
                bar(job.fraction()),
                Space::new().height(th::S12),
                line("This runs on your server. You can leave this page; it keeps going, even after a restart."),
            ];
            return sect("Importing", None, panel(body.into()));
        }
        let failed = job.state == "failed";
        let (glyph, color, title) = if failed {
            (icon::WARNING, th::DANGER, job.error.clone().unwrap_or_else(|| "The import stopped.".to_owned()))
        } else {
            (icon::CHECK_CIRCLE, th::ACCENT, "Done. Your library is in Tapedeck.".to_owned())
        };
        let mut body = column![row![w::ico(glyph, th::ICON, color), w::t(title, th::TITLE, th::TEXT)].spacing(th::S8).align_y(iced::Center)];
        for l in summary_lines(job) {
            body = body.push(Space::new().height(th::S6)).push(line(l));
        }
        if job.missed_count > 0 {
            body = body.push(Space::new().height(th::S16)).push(w::t(
                format!("{} not found on YouTube Music", thousands(job.missed_count)),
                th::BODY_SM,
                th::TEXT,
            ));
            for m in job.missed.iter().take(MISSED_SHOWN) {
                body = body.push(w::one(m.as_str(), th::SECONDARY, th::TEXT_3));
            }
            let more = job.missed_count.saturating_sub(MISSED_SHOWN as u64);
            if more > 0 {
                body = body.push(w::t(format!("and {} more", thousands(more)), th::SECONDARY, th::TEXT_3));
            }
        }
        body = body.push(Space::new().height(th::S16)).push(line("Importing the same export again adds only what is new."));
        sect(if failed { "Import stopped" } else { "Last import" }, None, panel(body.into()))
    }
}

/// Missed songs listed on the page; the rest is a count.
const MISSED_SHOWN: usize = 40;

fn guide(g: &Guide) -> El<'_> {
    let mut steps = column![].spacing(th::S6);
    for (i, s) in g.steps.iter().enumerate() {
        steps = steps.push(
            row![container(w::t(format!("{}.", i + 1), th::BODY_SM, th::TEXT_3)).width(th::S20), w::t(*s, th::BODY_SM, th::TEXT_2).width(Length::Fill)]
                .spacing(th::S6),
        );
    }
    let body = column![
        row![w::ico(g.glyph, th::ICON, th::TEXT), w::t(g.name, th::TITLE, th::TEXT)].spacing(th::S8).align_y(iced::Center),
        Space::new().height(th::S12),
        steps,
        Space::new().height(th::S14),
        w::pill(Some(icon::LINK), g.link_label, &[], Pill::Ghost, true, Some(Message::OpenLink(g.link))),
    ];
    container(panel(body.into())).padding(Padding { bottom: th::S12, ..Padding::ZERO }).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tapedeck_core::ImportCount;

    fn job(state: &str) -> ImportJob {
        ImportJob {
            id: 1,
            service: "spotify".into(),
            state: state.into(),
            error: None,
            total: 2051,
            done: 412,
            playlists: 12,
            songs: ImportCount { total: 2031, done: 412, matched: 400, added: 400 },
            likes: ImportCount::default(),
            artists: ImportCount { total: 20, done: 0, matched: 0, added: 0 },
            missed: vec![],
            missed_count: 12,
        }
    }

    #[test]
    fn progress_counts_songs_then_artists() {
        let mut j = job("matching");
        assert_eq!(j.progress_line(), "Matching 412 of 2,031 songs");
        j.songs.done = 2031;
        j.artists.done = 5;
        assert_eq!(j.progress_line(), "Finding 5 of 20 artists");
    }

    #[test]
    fn summary_says_what_came_over() {
        assert_eq!(
            summary_lines(&job("done")),
            vec!["12 playlists: 400 of 2,031 songs found.".to_owned(), "Artists: 0 of 20 found. They shape your Discover feed.".to_owned()]
        );
    }
}
