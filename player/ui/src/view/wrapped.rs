//! Wrapped: your listening as a story, card by card, after Spotify Wrapped 2025: near-black and off-white cards,
//! wide heavy type, op-art stripes and one loose line drawn across them, your minutes as one huge outlined number,
//! then your top artist, your top five artists and songs, and a card with all of it to keep. The cards are drawn on
//! a canvas in the units of a 393 x 852 phone screen, so they look the same at any size.

use super::El;
use crate::app::{App, Load, Message};
use crate::covers::{PX_LARGE, PX_SHELF, Slot};
use crate::fx::{self, Look};
use crate::theme::{self as th, icon};
use crate::widgets as w;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke, path::Builder};
use iced::widget::image::Handle;
use iced::widget::{Space, column, container, mouse_area, opaque, row, stack};
use iced::{Color, Length, Padding, Pixels, Point, Rectangle, Renderer, Size, Theme, alignment, mouse};
use std::time::Instant;
use tapedeck_core::Recap;

/// The card's own units.
const W: f32 = 393.0;
const H: f32 = 700.0;

/// One card of the story.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Card {
    Minutes,
    TopArtist,
    Artists,
    Songs,
    Summary,
}

impl Card {
    fn dark(self) -> bool {
        matches!(self, Card::Minutes | Card::Artists)
    }
    pub(crate) fn title(self) -> &'static str {
        match self {
            Card::Minutes => "Minutes\nlistened",
            Card::TopArtist => "Your top\nartist",
            Card::Artists => "Top five\nartists",
            Card::Songs => "Top five\nsongs",
            Card::Summary => "The whole\nstory",
        }
    }
    fn pop(self) -> Color {
        match self {
            Card::Minutes => th::WRAP_VIOLET,
            Card::TopArtist => th::WRAP_RED,
            Card::Artists | Card::Summary => th::WRAP_GOLD,
            Card::Songs => th::WRAP_VIOLET,
        }
    }
}

/// The cards this recap can fill, in order.
pub(crate) fn cards(r: &Recap) -> Vec<Card> {
    if r.plays == 0 {
        return Vec::new();
    }
    let mut v = vec![Card::Minutes];
    if !r.top_artists.is_empty() {
        v.push(Card::TopArtist);
    }
    if r.top_artists.len() > 1 {
        v.push(Card::Artists);
    }
    if !r.top_songs.is_empty() {
        v.push(Card::Songs);
    }
    v.push(Card::Summary);
    v
}

/// "That's 1 day and 14 hours." (minutes under an hour say nothing more).
pub(crate) fn that_is(minutes: u64) -> String {
    let unit = |n: u64, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
    let (d, h, m) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (d, h) {
        (0, 0) => "Every one of them counts.".to_owned(),
        (0, h) if m == 0 => format!("That's {} of music.", unit(h, "hour")),
        (0, h) => format!("That's {} and {}.", unit(h, "hour"), unit(m, "minute")),
        (d, 0) => format!("That's {} straight.", unit(d, "day")),
        (d, h) => format!("That's {} and {}.", unit(d, "day"), unit(h, "hour")),
    }
}

/// What a card draws: all of it owned, so the canvas borrows nothing.
#[derive(Debug, Clone)]
struct Art {
    card: Card,
    /// Seconds since the card came up.
    t: f32,
    label: String,
    minutes: u64,
    artists: Vec<(String, Option<Handle>, u32)>,
    songs: Vec<(String, String, Option<Handle>)>,
}

/// 0..1 for something that starts at `from` seconds and takes `d`.
fn rise(t: f32, from: f32, d: f32) -> f32 {
    th::motion::out_quart(((t - from) / d).clamp(0.0, 1.0))
}

/// Points per piece of the loose line.
const STEPS: usize = 28;

/// Point `i` of a smooth curve (Catmull-Rom) through `pts`.
fn curve(pts: &[(f32, f32)], i: usize) -> (f32, f32) {
    let n = pts.len() - 1;
    let k = (i / STEPS).min(n - 1);
    let u = (i - k * STEPS) as f32 / STEPS as f32;
    let g = |j: isize| pts[(k as isize + j).clamp(0, n as isize) as usize];
    let (a, b, c, d) = (g(-1), g(0), g(1), g(2));
    let m = |a: f32, b: f32, c: f32, d: f32| {
        0.5 * (2.0 * b + (c - a) * u + (2.0 * a - 5.0 * b + 4.0 * c - d) * u * u + (3.0 * b - a - 3.0 * c + d) * u * u * u)
    };
    (m(a.0, b.0, c.0, d.0), m(a.1, b.1, c.1, d.1))
}

/// A card's cover for Profile's row, drawn into a picture once: paper, stripes and the loose line. (Not a canvas:
/// iced 0.14 mixes up a canvas's shapes when one of them is scrolled out of view.)
struct Sheet {
    n: usize,
    px: Vec<[f32; 3]>,
}

impl Sheet {
    fn new(n: usize, paper: Color) -> Self {
        Self { n, px: vec![[paper.r, paper.g, paper.b]; n * n] }
    }
    fn dab(&mut self, x: usize, y: usize, c: Color, a: f32) {
        let p = &mut self.px[y * self.n + x];
        for (v, c) in p.iter_mut().zip([c.r, c.g, c.b]) {
            *v += (c - *v) * a.clamp(0.0, 1.0);
        }
    }
    /// The same stripes as [`Pen::rings`], in shares of the card's side.
    #[allow(clippy::too_many_arguments)]
    fn rings(&mut self, x: f32, y: f32, w: f32, h: f32, cx: f32, cy: f32, step: f32, ink: Color, accent: Color, pop: usize) {
        let n = self.n as f32;
        let (cx, cy, step) = (cx * n, cy * n, step * n);
        for py in (y * n) as usize..(((y + h) * n) as usize).min(self.n) {
            for px in (x * n) as usize..(((x + w) * n) as usize).min(self.n) {
                let t = ((px as f32 + 0.5 - cx).powi(2) + (py as f32 + 0.5 - cy).powi(2)).sqrt() / step;
                let ring = ((t - 1.0) / 2.0).round().max(0.0);
                let out = ((t - (2.0 * ring + 1.0)).abs() - 0.5) * step;
                if out < 0.5 {
                    self.dab(px, py, if ring as usize == pop { accent } else { ink }, 0.5 - out);
                }
            }
        }
    }
    fn line(&mut self, pts: &[(f32, f32)], c: Color, r: f32) {
        let n = self.n as f32;
        let mut cover = vec![0f32; self.n * self.n];
        let mut last = pts[0];
        for i in 1..=(pts.len() - 1) * STEPS {
            let next = curve(pts, i);
            let dabs = (((next.0 - last.0).hypot(next.1 - last.1)) * n * 2.0).ceil().max(1.0) as usize;
            for d in 0..dabs {
                let u = d as f32 / dabs as f32;
                let (x, y) = ((last.0 + (next.0 - last.0) * u) * n, (last.1 + (next.1 - last.1) * u) * n);
                for py in (y - r - 1.0).max(0.0) as usize..((y + r + 2.0).max(0.0) as usize).min(self.n) {
                    for px in (x - r - 1.0).max(0.0) as usize..((x + r + 2.0).max(0.0) as usize).min(self.n) {
                        let away = (px as f32 + 0.5 - x).hypot(py as f32 + 0.5 - y) - r;
                        let k = py * self.n + px;
                        cover[k] = cover[k].max((0.5 - away).clamp(0.0, 1.0));
                    }
                }
            }
            last = next;
        }
        for (k, a) in cover.into_iter().enumerate().filter(|(_, a)| *a > 0.0) {
            self.dab(k % self.n, k / self.n, c, a);
        }
    }
    fn into_handle(self) -> Handle {
        let bytes: Vec<u8> = self.px.iter().flat_map(|p| [(p[0] * 255.0) as u8, (p[1] * 255.0) as u8, (p[2] * 255.0) as u8, 255]).collect();
        Handle::from_rgba(self.n as u32, self.n as u32, bytes)
    }
}

fn cover_sheet(card: Card, side: usize) -> Handle {
    let (paper, ink) = if card.dark() { (th::WRAP_DARK, th::WRAP_LIGHT) } else { (th::WRAP_LIGHT, th::WRAP_DARK) };
    let pop = card.pop();
    let mut s = Sheet::new(side, paper);
    match card {
        Card::Minutes => s.rings(0.5, 0.80, 0.5, 0.2, 0.98, 1.05, 0.026, ink, pop, 6),
        Card::TopArtist => s.rings(0.0, 0.82, 1.0, 0.18, 0.2, 1.25, 0.032, ink, pop, 5),
        Card::Artists => s.rings(0.62, 0.0, 0.38, 0.24, 1.02, -0.02, 0.026, ink, pop, 4),
        Card::Songs => s.rings(0.0, 0.78, 0.44, 0.22, 0.0, 1.02, 0.026, ink, pop, 5),
        Card::Summary => s.rings(0.60, 0.76, 0.4, 0.24, 0.8, 1.0, 0.028, ink, pop, 2),
    }
    // Each card's line takes its own way.
    let line: &[(f32, f32)] = match card {
        Card::Minutes => &[(-0.03, 0.22), (0.3, 0.08), (0.62, 0.02), (0.45, 0.14), (0.1, 0.16), (0.5, -0.03)],
        Card::TopArtist => &[(-0.03, 0.10), (0.22, 0.26), (0.55, 0.20), (0.80, 0.05), (0.66, 0.02), (0.72, 0.22), (1.03, 0.18)],
        Card::Artists => &[(-0.03, 0.80), (0.20, 0.92), (0.46, 0.84), (0.34, 0.76), (0.28, 0.90), (0.60, 0.97), (1.03, 0.82)],
        Card::Songs => &[(0.40, -0.03), (0.58, 0.16), (0.86, 0.20), (0.92, 0.06), (0.74, 0.08), (0.84, 0.28), (1.03, 0.30)],
        Card::Summary => &[(-0.03, 0.30), (0.16, 0.12), (0.40, 0.18), (0.30, 0.28), (0.18, 0.18), (0.50, 0.04), (1.03, 0.14)],
    };
    s.line(line, ink, side as f32 * 0.0036);
    s.into_handle()
}

struct Pen<'a> {
    f: &'a mut Frame<Renderer>,
    s: f32,
}

impl Pen<'_> {
    fn p(&self, x: f32, y: f32) -> Point {
        Point::new(x * self.s, y * self.s)
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        let (p, s) = (self.p(x, y), self.s);
        self.f.fill_rectangle(p, Size::new(w * s, h * s), c);
    }
    /// A box under everything drawn by the other calls. (iced paints clipped parts of a frame before its unclipped
    /// shapes, so whatever the stripes lie on has to be clipped too.)
    fn paper(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        let (p, s) = (self.p(x, y), self.s);
        let size = Size::new(w * s, h * s);
        self.f.with_clip(Rectangle::new(p, size), |f| f.fill_rectangle(p, size, c));
    }
    fn text(&mut self, s: &str, x: f32, y: f32, ty: th::Type, c: Color, centre: bool) {
        self.f.fill_text(canvas::Text {
            content: s.to_owned(),
            position: self.p(x, y),
            max_width: f32::INFINITY,
            color: c,
            size: Pixels(ty.size * self.s),
            line_height: iced::widget::text::LineHeight::Absolute(Pixels(ty.line * self.s)),
            font: ty.font,
            align_x: if centre { iced::advanced::text::Alignment::Center } else { iced::advanced::text::Alignment::Left },
            align_y: alignment::Vertical::Top,
            shaping: iced::widget::text::Shaping::Advanced,
        });
    }
    /// Text on a box of the other colour, as Wrapped labels names. Returns its width.
    fn label(&mut self, s: &str, x: f32, y: f32, ty: th::Type, ink: Color, paper: Color, max: f32) -> f32 {
        let s = w::cut(s, ty, max - 12.0);
        let tw = w::text_width(&s, ty);
        self.rect(x, y, tw + 12.0, ty.line + 6.0, paper);
        self.text(&s, x + 6.0, y + 3.0, ty, ink, false);
        tw + 12.0
    }
    /// Letters filled with `fill` and outlined with `edge`, centred on `x`.
    fn outlined(&mut self, s: &str, x: f32, y: f32, size: f32, fill: Color, edge: Color) {
        let t = canvas::Text {
            content: s.to_owned(),
            position: self.p(x, y),
            max_width: f32::INFINITY,
            color: fill,
            size: Pixels(size * self.s),
            line_height: iced::widget::text::LineHeight::Relative(1.0),
            font: th::WIDE,
            align_x: iced::advanced::text::Alignment::Center,
            align_y: alignment::Vertical::Center,
            shaping: iced::widget::text::Shaping::Advanced,
        };
        let line = 1.6 * self.s;
        let f = &mut *self.f;
        t.draw_with(|path, c| {
            f.fill(&path, c);
            f.stroke(&path, Stroke::default().with_width(line).with_color(edge).with_line_join(canvas::LineJoin::Round));
        });
    }
    fn image(&mut self, h: &Option<Handle>, x: f32, y: f32, w: f32, hh: f32, a: f32, blank: Color) {
        let at = Rectangle::new(self.p(x, y), Size::new(w * self.s, hh * self.s));
        match h {
            Some(h) => self.f.draw_image(at, canvas::Image::new(h.clone()).opacity(a)),
            None => self.f.fill_rectangle(at.position(), at.size(), blank),
        }
    }
    /// The loose line: a smooth curve through `pts`, drawn up to `t` of its length.
    fn line(&mut self, pts: &[(f32, f32)], c: Color, t: f32) {
        if t <= 0.0 {
            return;
        }
        let s = self.s;
        let end = (t.min(1.0) * ((pts.len() - 1) * STEPS) as f32) as usize;
        let path = Path::new(|b: &mut Builder| {
            b.move_to(Point::new(pts[0].0 * s, pts[0].1 * s));
            for i in 1..=end {
                let (x, y) = curve(pts, i);
                b.line_to(Point::new(x * s, y * s));
            }
        });
        self.f.stroke(&path, Stroke::default().with_width(2.2 * s).with_color(c).with_line_join(canvas::LineJoin::Round).with_line_cap(canvas::LineCap::Round));
    }
    /// Op-art stripes: rings round `(cx, cy)` seen through the window `x, y, w, h`. Ring `pop` takes the accent.
    #[allow(clippy::too_many_arguments)]
    fn rings(&mut self, x: f32, y: f32, w: f32, h: f32, cx: f32, cy: f32, step: f32, ink: Color, accent: Color, pop: usize, turn: f32) {
        let s = self.s;
        let far = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].iter().map(|(a, b)| ((a - cx).powi(2) + (b - cy).powi(2)).sqrt()).fold(0.0, f32::max);
        let n = (far / (2.0 * step)) as usize + 1;
        let centre = Point::new(cx * s, cy * s);
        self.f.with_clip(Rectangle::new(Point::new(x * s, y * s), Size::new(w * s, h * s)), |f| {
            for i in 0..n {
                let r = (2.0 * i as f32 + 1.0) * step + turn.rem_euclid(2.0 * step); // `turn` runs backwards on some cards
                f.stroke(&Path::circle(centre, r * s), Stroke::default().with_width(step * s).with_color(if i == pop { accent } else { ink }));
            }
        });
    }
}

impl<M> canvas::Program<M> for Art {
    type State = ();
    fn draw(&self, _: &(), r: &Renderer, _: &Theme, b: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut frame = Frame::new(r, b.size());
        let mut p = Pen { f: &mut frame, s: b.width / W };
        let (paper, ink) = if self.card.dark() { (th::WRAP_DARK, th::WRAP_LIGHT) } else { (th::WRAP_LIGHT, th::WRAP_DARK) };
        let pop = self.card.pop();
        p.paper(0.0, 0.0, W, H, paper);
        match self.card {
            Card::Minutes => self.draw_minutes(&mut p, ink, pop),
            Card::TopArtist => self.draw_top(&mut p, ink, paper, pop),
            Card::Artists => self.draw_five(&mut p, ink, paper, pop, true),
            Card::Songs => self.draw_five(&mut p, ink, paper, pop, false),
            Card::Summary => self.draw_summary(&mut p, ink, paper, pop),
        }
        vec![frame.into_geometry()]
    }
}

const LOOSE: [(f32, f32); 9] =
    [(-10.0, 190.0), (120.0, 140.0), (290.0, 116.0), (250.0, 170.0), (60.0, 100.0), (110.0, 20.0), (300.0, -30.0), (380.0, 60.0), (410.0, 150.0)];

impl Art {
    fn draw_minutes(&self, p: &mut Pen<'_>, ink: Color, pop: Color) {
        p.line(&LOOSE, ink, rise(self.t, 0.1, 1.6));
        p.rings(170.0, 540.0, W - 170.0, H - 540.0, W + 10.0, H + 30.0, 10.0, ink, pop, 9, self.t * 7.0);
        p.line(&[(-10.0, 610.0), (90.0, 632.0), (220.0, 596.0), (330.0, 520.0), (410.0, 478.0)], ink, rise(self.t, 0.5, 1.4));
        p.text(&self.label, W / 2.0, 56.0, th::WRAP_KICKER, ink, true);
        // Counts up, then rests on the number.
        let n = (self.minutes as f64 * f64::from(rise(self.t, 0.2, 1.5))).round() as u64;
        let full = super::profile::grouped(self.minutes);
        let ty = th::Type { size: 100.0, line: 100.0, font: th::WIDE };
        let size = (100.0 * (W - 14.0) / w::text_width(&full, ty).max(1.0)).min(118.0);
        p.outlined(&super::profile::grouped(n), W / 2.0, 330.0, size, pop, ink);
        let a = rise(self.t, 1.1, 0.6);
        let dy = (1.0 - a) * 14.0;
        let s = if self.minutes == 1 { "minute" } else { "minutes" };
        p.text(&format!("You listened for {full} {s}."), W / 2.0, 406.0 + dy, th::WRAP_BODY, th::fade(ink, a), true);
        p.text(&that_is(self.minutes), W / 2.0, 430.0 + dy, th::WRAP_BODY, th::fade(ink, a), true);
    }

    fn draw_top(&self, p: &mut Pen<'_>, ink: Color, paper: Color, pop: Color) {
        let Some((name, photo, plays)) = self.artists.first() else { return };
        p.rings(0.0, 96.0, W, 150.0, W * 0.15, 330.0, 11.0, ink, pop, 6, -self.t * 7.0);
        p.line(&[(-10.0, 560.0), (70.0, 470.0), (40.0, 380.0), (180.0, 520.0), (330.0, 560.0), (400.0, 470.0)], ink, rise(self.t, 0.3, 1.5));
        p.label("Your top artist", 26.0, 52.0, th::WRAP_TITLE, paper, ink, W - 52.0);
        let e = rise(self.t, 0.15, 0.7);
        let d = 292.0;
        let (x, y) = ((W - d) / 2.0, 150.0 + (1.0 - e) * 40.0);
        p.rect(x - 4.0, y - 4.0, d + 8.0, d + 8.0, ink);
        p.image(photo, x, y, d, d, 1.0, th::GREY_HUE);
        let a = rise(self.t, 0.6, 0.6);
        let ty = [th::WRAP_NAME, th::WRAP_TITLE].into_iter().find(|t| w::text_width(name, *t) <= W - 60.0).unwrap_or(th::WRAP_TITLE);
        let shown = w::cut(name, ty, W - 60.0);
        let tw = w::text_width(&shown, ty) + 12.0;
        p.label(&shown, (W - tw) / 2.0, 474.0 + (1.0 - a) * 14.0, ty, th::fade(paper, a), th::fade(ink, a), W - 40.0);
        let line = format!("{} of their songs played", super::profile::grouped(u64::from(*plays)));
        p.text(&line, W / 2.0, 536.0 + (1.0 - a) * 14.0, th::WRAP_BODY, th::fade(ink, a), true);
    }

    /// The five artists (or songs): numbers, a strip of pictures in one frame, names in boxes.
    fn draw_five(&self, p: &mut Pen<'_>, ink: Color, paper: Color, pop: Color, artists: bool) {
        if artists {
            p.rings(0.0, 66.0, 174.0, 118.0, -40.0, 260.0, 11.0, ink, pop, 7, self.t * 6.0);
            p.rings(296.0, 420.0, W - 296.0, H - 420.0, W + 90.0, H + 40.0, 10.0, ink, pop, 7, -self.t * 6.0);
            p.line(&[(410.0, 80.0), (300.0, 110.0), (200.0, 150.0), (290.0, 20.0), (360.0, -10.0)], ink, rise(self.t, 0.3, 1.3));
        } else {
            p.rings(230.0, 40.0, W - 230.0, 120.0, W, 220.0, 10.0, ink, pop, 8, self.t * 6.0);
            p.rings(0.0, 560.0, 120.0, H - 560.0, -10.0, H + 20.0, 10.0, ink, pop, 5, -self.t * 6.0);
            p.line(&[(-10.0, 90.0), (90.0, 40.0), (180.0, 100.0), (110.0, 150.0), (60.0, 60.0), (200.0, -10.0)], ink, rise(self.t, 0.3, 1.3));
        }
        let title = if artists { "Your top artists" } else { "Your top songs" };
        let tw = w::text_width(title, th::WRAP_TITLE) + 12.0;
        p.label(title, (W - tw) / 2.0, 100.0, th::WRAP_TITLE, paper, ink, W - 40.0);
        let rows: Vec<(&str, String, &Option<Handle>)> = if artists {
            self.artists.iter().map(|(n, h, _)| (n.as_str(), String::new(), h)).collect()
        } else {
            self.songs.iter().map(|(n, a, h)| (n.as_str(), a.clone(), h)).collect()
        };
        let (d, gap, x, y) = (90.0, 2.0, 60.0, 148.0);
        let n = rows.len().min(5) as f32;
        let shown = rise(self.t, 0.1, 0.8);
        let tall = n * d + (n + 1.0) * gap;
        p.rect(x - gap, y - gap, d + 2.0 * gap, tall * shown, ink);
        for (i, (name, sub, h)) in rows.into_iter().take(th::RANK_ROWS).enumerate() {
            let e = rise(self.t, 0.25 + i as f32 * 0.12, 0.6);
            if e <= 0.0 {
                continue;
            }
            let top = y + i as f32 * (d + gap);
            p.image(h, x, top, d, d, e, th::GREY_HUE);
            let mid = top + d / 2.0;
            p.text(&(i + 1).to_string(), 32.0, mid - th::WRAP_NAME.line / 2.0, th::WRAP_NAME, th::fade(ink, e), true);
            let lx = x + d + 16.0 + (1.0 - e) * 36.0;
            let max = W - (x + d + 16.0) - 14.0;
            if sub.is_empty() {
                p.label(name, lx, mid - 15.0, th::WRAP_ROW, th::fade(paper, e), th::fade(ink, e), max);
            } else {
                p.label(name, lx, mid - 26.0, th::WRAP_ROW, th::fade(paper, e), th::fade(ink, e), max);
                let sub = w::cut(&sub, th::WRAP_SMALL, max - 12.0);
                let sw = w::text_width(&sub, th::WRAP_SMALL) + 12.0;
                p.rect(lx, mid + 6.0, sw, th::WRAP_SMALL.line + 4.0, th::fade(paper, e));
                p.text(&sub, lx + 6.0, mid + 8.0, th::WRAP_SMALL, th::fade(ink, e), false);
            }
        }
    }

    /// Everything on one card, to keep: the picture, both lists and the minutes.
    fn draw_summary(&self, p: &mut Pen<'_>, ink: Color, paper: Color, pop: Color) {
        let e = rise(self.t, 0.0, 0.7);
        let (x, y, cw, ch) = (34.0, 54.0 + (1.0 - e) * 30.0, W - 68.0, 560.0);
        p.paper(x - 1.5, y - 1.5, cw + 3.0, ch + 3.0, ink);
        p.paper(x, y, cw, ch, paper);
        // The year stands on its side in the gold strip.
        p.paper(x, y, 66.0, 262.0, pop);
        p.rings(x + 66.0, y, cw - 66.0, 262.0, x + cw, y + 262.0, 11.0, ink, ink, 99, self.t * 5.0);
        let year: String = self.label.chars().filter(|c| c.is_ascii_digit()).collect();
        let tall = if year.len() == 4 { year } else { self.label.clone() };
        let ty = th::Type { size: 60.0, line: 60.0, font: th::WIDE };
        let size = (60.0 * 250.0 / w::text_width(&tall, ty).max(1.0)).min(66.0);
        let (s, at) = (p.s, p.p(x + 33.0, y + 131.0));
        p.f.with_save(|f| {
            f.translate(iced::Vector::new(at.x, at.y));
            f.rotate(-std::f32::consts::FRAC_PI_2);
            let mut q = Pen { f, s };
            q.outlined(&tall, 0.0, 0.0, size, paper, ink);
        });
        let d = 222.0;
        let (px, py) = (x + cw - d - 14.0, y + 14.0);
        p.rect(px - 2.0, py - 2.0, d + 4.0, d + 4.0, ink);
        let hero = self.artists.first().and_then(|a| a.1.clone()).or_else(|| self.songs.first().and_then(|s| s.2.clone()));
        p.image(&hero, px, py, d, d, 1.0, th::GREY_HUE);
        let half = cw / 2.0 - 24.0;
        let mut list = |head: &str, names: Vec<&str>, lx: f32| {
            p.text(head, lx, y + 282.0, th::WRAP_SMALL, ink, false);
            for (i, n) in names.into_iter().take(th::RANK_ROWS).enumerate() {
                let line = w::cut(&format!("{} {n}", i + 1), th::WRAP_LIST, half);
                p.text(&line, lx, y + 304.0 + i as f32 * th::WRAP_LIST.line, th::WRAP_LIST, ink, false);
            }
        };
        list("Top artists", self.artists.iter().map(|a| a.0.as_str()).collect(), x + 18.0);
        list("Top songs", self.songs.iter().map(|s| s.0.as_str()).collect(), x + cw / 2.0 + 6.0);
        p.text("Minutes listened", x + 18.0, y + 432.0, th::WRAP_SMALL, ink, false);
        p.text(&super::profile::grouped(self.minutes), x + 18.0, y + 450.0, th::WRAP_NAME, ink, false);
        p.text("Period", x + cw / 2.0 + 6.0, y + 432.0, th::WRAP_SMALL, ink, false);
        p.text(&w::cut(&self.label, th::WRAP_ROW, half), x + cw / 2.0 + 6.0, y + 454.0, th::WRAP_ROW, ink, false);
        p.text("tapedeck", x + 18.0, y + ch - 38.0, th::WRAP_ROW, ink, false);
    }
}

impl App {
    fn story_art(&self, card: Card, r: &Recap, t: f32) -> Art {
        let photo = |c: &Option<String>| {
            let c = c.as_ref()?;
            [PX_LARGE, PX_SHELF, crate::covers::PX_SMALL].into_iter().find_map(|px| match self.covers.get(&(c.clone(), px)) {
                Slot::Ready(h) => Some(h),
                _ => None,
            })
        };
        let small = |c: &Option<String>| {
            let c = c.as_ref()?;
            [PX_SHELF, PX_LARGE, crate::covers::PX_SMALL].into_iter().find_map(|px| match self.covers.get(&(c.clone(), px)) {
                Slot::Ready(h) => Some(h),
                _ => None,
            })
        };
        Art {
            card,
            t,
            label: r.label.clone(),
            minutes: r.minutes,
            artists: r.top_artists.iter().take(th::RANK_ROWS).enumerate().map(|(i, a)| (a.name.clone(), if i == 0 { photo(&a.cover) } else { small(&a.cover) }, a.plays)).collect(),
            songs: r.top_songs.iter().take(th::RANK_ROWS).map(|s| (s.title.clone().unwrap_or_default(), s.artist.clone().unwrap_or_default(), small(&s.cover))).collect(),
        }
    }

    /// Profile's row of story cards; a press opens the story there.
    pub(crate) fn story_cards(&self) -> El<'_> {
        let Load::Ready(r) = &self.recap else {
            let a = self.pulse();
            return row((0..3).map(|_| w::skel(th::STORY_CARD, th::STORY_CARD, th::R_CARD, a))).spacing(th::S16).into();
        };
        let list = cards(r);
        let n = list.len();
        let line = row(list.into_iter().enumerate().map(|(i, c)| {
            let key = format!("story:{c:?}");
            let ready = self.blurs.borrow().get(&key).cloned();
            let sheet = ready.unwrap_or_else(|| {
                let h = cover_sheet(c, (th::STORY_CARD * 2.0) as usize);
                self.blurs.borrow_mut().insert(key, h.clone());
                h
            });
            let d = th::STORY_CARD;
            let ink = if c.dark() { th::WRAP_LIGHT } else { th::WRAP_DARK };
            let title = container(w::t(c.title(), th::WRAP_COVER, ink).align_x(iced::Center)).center(d);
            let framed = stack![iced::widget::image(sheet).width(d).height(d).border_radius(th::R_CARD), title];
            fx::press(framed, Some(Message::Story(Some(i)))).grow(0.015).padding(Padding { right: th::S16, ..Padding::ZERO }).into()
        }));
        fx::carousel(line.into(), th::STORY_CARD + th::S16, n, None, th::STORY_CARD / 2.0).into()
    }

    /// The story over the whole window: the card, the bars that say how far along it is, arrows, and Save.
    pub(crate) fn story_overlay(&self) -> Option<El<'_>> {
        let (i, since) = self.story?;
        let r = self.recap.ready()?;
        let list = cards(r);
        let card = *list.get(i)?;
        let now = self.now.max(Instant::now());
        let t = now.saturating_duration_since(since).as_secs_f32();
        let size = story_size(self.window);
        let art = canvas::Canvas::new(self.story_art(card, r, t)).width(size.width).height(size.height);
        let ink = if card.dark() { th::WRAP_LIGHT } else { th::WRAP_DARK };
        let bars = row((0..list.len()).map(|k| {
            let share = match k.cmp(&i) {
                std::cmp::Ordering::Less => 1.0,
                std::cmp::Ordering::Equal => (t / th::STORY_SECS).min(1.0),
                std::cmp::Ordering::Greater => 0.0,
            };
            let fill = (share * 1000.0) as u16;
            let part = |portion: u16, c: Color| -> El<'_> {
                container(Space::new()).width(Length::FillPortion(portion.max(1))).height(th::S4 - th::LINE_W).style(move |_| container::Style { background: Some(c.into()), ..Default::default() }).into()
            };
            let inner: El<'_> = match fill {
                0 => part(1, th::fade(ink, 0.28)),
                1000 => part(1, ink),
                f => row![part(f, ink), part(1000 - f, th::fade(ink, 0.28))].into(),
            };
            container(inner).width(Length::Fill).into()
        }))
        .spacing(th::S4);
        let save = {
            let paper = if card.dark() { th::WRAP_DARK } else { th::WRAP_LIGHT };
            let label = if self.story_saved { "Saved in your Pictures folder" } else { "Save picture" };
            fx::press(container(w::t(label, th::TILE, paper)).padding([0.0, th::S24]).center_y(th::BAR_FIELD_H), (!self.story_saved).then_some(Message::StorySave))
                .look(move |_, _| Look { bg: Some(ink), border: th::radius(th::BAR_FIELD_H / 2.0), ..Look::default() })
                .grow(0.03)
        };
        // Pressing the left third goes back, the rest goes on, as in every story.
        let taps = row![
            mouse_area(Space::new().width(Length::FillPortion(1)).height(Length::Fill)).on_press(Message::StoryStep(-1)),
            mouse_area(Space::new().width(Length::FillPortion(2)).height(Length::Fill)).on_press(Message::StoryStep(1)),
        ];
        let mut layers = stack![art, taps];
        if !self.story_shot {
            layers = layers.push(container(bars).padding(th::S12));
            let mut ends = column![save].spacing(th::S8).align_x(iced::Center);
            // The Backrooms opens with the card on the clipboard: its picture never passes a server unlocked.
            if self.backrooms.as_ref().is_some_and(|b| b.username.is_some() && b.asking.is_none()) {
                let paper = if card.dark() { th::WRAP_DARK } else { th::WRAP_LIGHT };
                ends = ends.push(
                    fx::press(container(w::t("Add to Backrooms story", th::TILE, paper)).padding([0.0, th::S20]).center_y(th::BAR_FIELD_H), Some(Message::StoryShare))
                        .look(move |_, _| Look { bg: Some(ink), border: th::radius(th::BAR_FIELD_H / 2.0), ..Look::default() })
                        .grow(0.03),
                );
            }
            layers = layers.push(container(ends).align_bottom(Length::Fill).center_x(Length::Fill).padding(Padding { bottom: th::S20, ..Padding::ZERO }));
        }
        let framed = container(layers.width(size.width).height(size.height)).clip(true);
        let arrow = |g: char, on: Option<Message>| -> El<'_> {
            if on.is_none() {
                return Space::new().width(th::SHELF_ARROW).into();
            }
            fx::press(container(w::ico(g, th::ICON_390, th::TEXT)).center(th::SHELF_ARROW), on).fills(th::FILL_2, th::FILL_3, th::FILL_1, th::R_PILL).grow(0.04).into()
        };
        let body = row![
            arrow(icon::CARET_LEFT, (i > 0).then_some(Message::StoryStep(-1))),
            framed,
            arrow(icon::CARET_RIGHT, (i + 1 < list.len()).then_some(Message::StoryStep(1))),
        ]
        .spacing(th::S24)
        .align_y(iced::Center);
        let close = container(fx::press(container(w::ico(icon::CLOSE, th::ICON, th::TEXT)).center(th::SHELF_ARROW), Some(Message::Story(None))).fills(th::FILL_1, th::FILL_3, th::FILL_1, th::R_PILL))
            .align_right(Length::Fill)
            .padding(th::S20);
        let scrim = mouse_area(
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_| container::Style { background: Some(th::fade(th::BASE, 0.88).into()), ..Default::default() }),
        )
        .on_press(Message::Story(None));
        Some(opaque(stack![scrim, container(body).center(Length::Fill), column![close]]))
    }
}

/// The card's size in a window: as tall as fits beside its two arrows, never more than its natural size and a bit.
pub(crate) fn story_size(window: Size) -> Size {
    let beside = window.width - 2.0 * (th::SHELF_ARROW + th::S24);
    let h = (window.height - th::STORY_MARGIN).min(beside * H / W).clamp(320.0, th::STORY_MAX);
    Size::new((h * W / H).round(), h.round())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tapedeck_core::{RecapSong, TopArtist};

    #[test]
    fn the_story_only_has_cards_it_can_fill() {
        assert!(cards(&Recap::default()).is_empty(), "nothing played: no story");
        let mut r = Recap { plays: 3, minutes: 9, ..Default::default() };
        assert_eq!(cards(&r), [Card::Minutes, Card::Summary]);
        r.top_songs = vec![RecapSong::default()];
        r.top_artists = vec![TopArtist { name: "A".into(), ..Default::default() }];
        assert_eq!(cards(&r), [Card::Minutes, Card::TopArtist, Card::Songs, Card::Summary]);
        r.top_artists.push(TopArtist { name: "B".into(), ..Default::default() });
        assert_eq!(cards(&r).len(), 5);
    }

    #[test]
    fn minutes_read_as_days_and_hours() {
        assert_eq!(that_is(12_775), "That's 8 days and 20 hours.");
        assert_eq!(that_is(2_302), "That's 1 day and 14 hours.");
        assert_eq!(that_is(125), "That's 2 hours and 5 minutes.");
        assert_eq!(that_is(60), "That's 1 hour of music.");
        assert_eq!(that_is(1440), "That's 1 day straight.");
        assert_eq!(that_is(12), "Every one of them counts.");
    }

    #[test]
    fn the_card_keeps_its_shape() {
        for (w, h) in [(1280.0, 720.0), (1440.0, 900.0), (2560.0, 1440.0)] {
            let s = story_size(Size::new(w, h));
            assert!((s.width / s.height - W / H).abs() < 0.01 && s.height <= h - 40.0, "{s:?}");
        }
    }
}
