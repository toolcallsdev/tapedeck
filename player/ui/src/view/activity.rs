//! Activity (`activity.png`): download jobs as 60 px rows with a status icon, the label
//! and who started it, a progress bar or status chips, the time, and Undo for finished
//! jobs. The list reloads every 2 s while a job is queued or running.

use super::El;
use super::parts::{empty, page, page_head};
use crate::app::{App, Hover, Load, Message, Route};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Cap, Pill, Tone};
use iced::widget::{Space, column, container, mouse_area, row};
use iced::{Background, Length, Padding};
use tapedeck_core::Job;

/// Status icon and its colour.
pub(crate) fn status_glyph(status: &str) -> (char, iced::Color) {
    match status {
        "running" => (icon::REFRESH, th::TEXT_3),
        "queued" => (icon::CLOCK_BACK, th::TEXT_3),
        "done" => (icon::CHECK_CIRCLE, th::ACCENT),
        "failed" => (icon::WARNING, th::DANGER),
        "undone" => (icon::UNDO, th::TEXT_3),
        _ => (icon::CLOCK_BACK, th::TEXT_3),
    }
}

/// "Started by sara · 1 song": the server's owner is "owner", and so is a job from before jobs had names.
fn started_line(j: &Job) -> String {
    let who = match j.actor.as_deref() {
        Some("agent") => "an agent",
        who => who.unwrap_or("owner"),
    };
    format!("Started by {who} · {} song{}", j.total, if j.total == 1 { "" } else { "s" })
}

/// The time column: relative while the job is active, its local date and time after.
pub(crate) fn job_time(j: &Job, now: f64) -> String {
    let created = j.created.as_deref().and_then(crate::when::parse_iso);
    match (j.status.as_str(), created) {
        ("queued", _) => "Waiting".to_owned(),
        ("running", Some(c)) => format!("Started {}", crate::when::ago(now - c)),
        (_, Some(c)) => crate::when::date_time(c),
        _ => String::new(),
    }
}

/// Undo is for finished jobs that made files. The server refuses it while a job runs (409).
fn can_undo(j: &Job) -> bool {
    matches!(j.status.as_str(), "done" | "failed") && j.added != Some(0)
}

impl App {
    pub(crate) fn activity_view(&self) -> El<'_> {
        let head = page_head("Activity", "Downloads into your Navidrome library", Space::new().into());
        let body = match &self.jobs {
            Load::Ready(j) if j.is_empty() => {
                empty(
                    icon::DOWNLOAD,
                    "No downloads yet",
                    "Downloads you or an agent start show up here.",
                    Some(w::pill(None, "Search music", &[Cap::Cmd, Cap::K("K")], Pill::Primary, false, Some(Message::CommandPalette(true)))),
                )
            }
            Load::Ready(j) => {
                let now = crate::when::now_secs();
                let rows = column(j.iter().enumerate().map(|(k, job)| self.job_row(k, job, now)));
                self.list_scroll(rows.push(Space::new().height(self.list_bottom())).into())
            }
            Load::Failed(e) => self.failure(e, Message::Go(Route::Activity)),
            _ => self.skeleton_rows(th::SKEL_ROWS),
        };
        page(head, body)
    }

    fn job_row<'a>(&'a self, k: usize, j: &'a Job, now: f64) -> El<'a> {
        let hv = Hover::Row(k);
        let hovered = self.hover == Some(hv);
        let (glyph, gc) = status_glyph(&j.status);
        let who: El<'a> = if j.actor.as_deref() == Some("agent") {
            row![w::ico(icon::ROBOT, th::ICON_CHIP, th::TEXT_2), w::t(started_line(j), th::SECONDARY, th::TEXT_2)]
                .spacing(th::CHIP_GAP)
                .align_y(iced::Center)
                .into()
        } else {
            w::one(started_line(j), th::SECONDARY, th::TEXT_2).into()
        };
        let status: El<'a> = match j.status.as_str() {
            "running" => {
                let part = if j.total == 0 { 0.0 } else { (j.done as f32 / j.total as f32).clamp(0.0, 1.0) };
                let bar = row![
                    container(Space::new()).width(th::PROGRESS_W * part).height(th::SEEK_H).style(w::surface(th::ACCENT, None, th::SEEK_H / 2.0)),
                    Space::new().width(th::PROGRESS_W * (1.0 - part)),
                ];
                row![
                    container(bar).style(w::surface(th::RAIL, None, th::SEEK_H / 2.0)),
                    w::t(format!("{} / {}", j.done, j.total), th::NUM, th::TEXT_3),
                ]
                .spacing(th::CAPSULE_GAP)
                .align_y(iced::Center)
                .into()
            }
            s => {
                let (label, tone) = match s {
                    "queued" => ("Queued", Tone::Plain),
                    "done" => ("Done", Tone::Ok),
                    "failed" => ("Failed", Tone::Bad),
                    "undone" => ("Undone", Tone::Plain),
                    _ => ("Unknown", Tone::Plain),
                };
                let mut chips = row![w::chip(None, label, tone)].spacing(th::S6);
                if j.failed > 0 {
                    chips = chips.push(w::chip(None, format!("{} failed", j.failed), Tone::Bad));
                }
                chips.into()
            }
        };
        let undo: El<'a> = if can_undo(j) {
            container(w::pill(None, "Undo", &[], if hovered { Pill::Secondary } else { Pill::Ghost }, true, Some(Message::UndoJob(j.id))))
                .align_right(th::UNDO_COL)
                .into()
        } else {
            Space::new().width(th::UNDO_COL).into()
        };
        let r = row![
            container(w::ico(glyph, th::ICON_SM, gc)).center(th::STATE_SLOT),
            column![w::one(j.label.as_deref().unwrap_or("Download"), th::TITLE, th::TEXT), who].width(Length::FillPortion(16)),
            container(status).width(Length::FillPortion(10)),
            container(w::t(job_time(j, now), th::SECONDARY, th::TEXT_3)).align_right(th::ACTIVITY_TIME_COL),
            undo,
        ]
        .spacing(th::S14)
        .align_y(iced::Center);
        let body = container(r)
            .center_y(th::ACTIVITY_ROW)
            .width(Length::Fill)
            .padding(Padding { top: 0.0, right: th::S12, bottom: 0.0, left: th::S8 })
            .style(move |_| container::Style {
                background: hovered.then_some(Background::Color(th::FILL_1)),
                border: th::radius(th::R_ROW),
                ..Default::default()
            });
        mouse_area(body).on_enter(Message::Hover(hv)).on_exit(Message::Unhover(hv)).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_names_who_started_it() {
        let line = |job| started_line(&serde_json::from_value(job).unwrap());
        assert_eq!(line(serde_json::json!({"id": 4, "status": "done", "actor": "owner", "total": 20})), "Started by owner · 20 songs");
        assert_eq!(line(serde_json::json!({"id": 3, "status": "done", "actor": "agent", "total": 50})), "Started by an agent · 50 songs");
        assert_eq!(line(serde_json::json!({"id": 2, "status": "done", "actor": "sara", "total": 1})), "Started by sara · 1 song");
        assert_eq!(line(serde_json::json!({"id": 1, "status": "done", "actor": null, "total": 2})), "Started by owner · 2 songs");
    }

    #[test]
    fn job_times_follow_the_status() {
        let job = |status: &str| Job {
            id: 1,
            status: status.into(),
            label: None,
            actor: None,
            total: 1,
            done: 0,
            added: None,
            failed: 0,
            created: Some("2026-12-02T21:10:00+00:00".into()),
            finished: None,
        };
        let created = crate::when::parse_iso("2026-12-02T21:10:00+00:00").unwrap();
        assert_eq!(job_time(&job("queued"), created + 60.0), "Waiting");
        assert_eq!(job_time(&job("running"), created + 120.0), "Started 2 min ago");
        assert_eq!(job_time(&job("done"), created), crate::when::date_time(created));
        assert_eq!(status_glyph("failed"), (icon::WARNING, th::DANGER));
        // Nothing to undo when every song was in the library already. An older server doesn't say.
        assert_eq!([None, Some(0), Some(2)].map(|added| can_undo(&Job { added, ..job("done") })), [true, false, true]);
        assert!(!can_undo(&job("running")));
    }
}
