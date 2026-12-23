//! Small building blocks every screen shares: one-line text with an ellipsis,
//! icons, keycaps and hints, icon and pill buttons, covers and the seek rail.
//! Everything takes its values from [`crate::theme`].

use crate::app::Message;
use crate::covers::Slot;
use crate::fx;
use crate::theme::{self as th, Type, icon};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text as core_text;
use iced::advanced::widget::{self, Tree, tree};
use iced::advanced::{Widget, mouse};
use iced::alignment::Vertical;
use iced::widget::text::{LineHeight, Shaping, Wrapping};
use iced::widget::{Space, button, container, image, row, text};
use iced::{Background, Border, Color, Element, Length, Pixels, Rectangle, Shadow, Size, Theme};
use std::borrow::Cow;

// ---------------------------------------------------------------- one-line text with an ellipsis

/// One line of text cut with "…" when it does not fit (tokens: "One-line truncation
/// with an ellipsis everywhere except hero titles and lyrics").
pub struct Ellipsis<'a> {
    content: Cow<'a, str>,
    ty: Type,
    color: Color,
    width: Length,
    max_width: f32,
}

pub fn one<'a>(content: impl Into<Cow<'a, str>>, ty: Type, color: Color) -> Ellipsis<'a> {
    Ellipsis { content: content.into(), ty, color, width: Length::Fill, max_width: f32::INFINITY }
}

impl Ellipsis<'_> {
    /// Take only the width the text needs (up to the space given).
    pub fn shrink(mut self) -> Self {
        self.width = Length::Shrink;
        self
    }
    pub fn width(mut self, w: impl Into<Length>) -> Self {
        self.width = w.into();
        self
    }
    pub fn max_width(mut self, w: f32) -> Self {
        self.max_width = w;
        self
    }
}

struct EllipsisState<P: core_text::Paragraph> {
    source: String,
    max: f32,
    size: f32,
    para: core_text::paragraph::Plain<P>,
}

impl<P: core_text::Paragraph> Default for EllipsisState<P> {
    fn default() -> Self {
        Self { source: String::new(), max: -1.0, size: 0.0, para: core_text::paragraph::Plain::default() }
    }
}

fn spec(content: &str, ty: Type, width: f32) -> core_text::Text<&str, iced::Font> {
    core_text::Text {
        content,
        bounds: Size::new(width, ty.line),
        size: Pixels(ty.size),
        line_height: LineHeight::Absolute(Pixels(ty.line)),
        font: ty.font,
        align_x: core_text::Alignment::Left,
        align_y: Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    }
}

/// Width of `s` on one line in type role `ty`, as the renderer shapes it.
pub fn text_width(s: &str, ty: Type) -> f32 {
    use core_text::Paragraph;
    <iced::Renderer as core_text::Renderer>::Paragraph::with_text(spec(s, ty, f32::INFINITY)).min_width()
}

/// `s` cut with "…" to fit `max` on one line in type role `ty`.
pub fn cut(s: &str, ty: Type, max: f32) -> String {
    fit::<<iced::Renderer as core_text::Renderer>::Paragraph>(s, ty, max)
}

/// `s` broken between words to lines of `width` in type role `ty`, cut with "…" when `most` lines are not enough. Also
/// how many lines that is.
pub fn cut_lines(s: &str, ty: Type, width: f32, most: usize) -> (String, usize) {
    use core_text::Paragraph;
    // Shaped as `t` draws it, or a line could break elsewhere.
    let lines = |t: &str| {
        let text = core_text::Text { bounds: Size::new(width, f32::INFINITY), shaping: Shaping::default(), wrapping: Wrapping::Word, ..spec(t, ty, width) };
        (<iced::Renderer as core_text::Renderer>::Paragraph::with_text(text).min_bounds().height / ty.line).round() as usize
    };
    let shown = longest(s, |t| lines(t) <= most);
    let n = lines(&shown);
    (shown, n)
}

/// The longest prefix of `s` that fits `max` with "…" after it.
fn fit<P: core_text::Paragraph<Font = iced::Font>>(s: &str, ty: Type, max: f32) -> String {
    longest(s, |t| P::with_text(spec(t, ty, f32::INFINITY)).min_width() <= max + 0.5)
}

/// `s`, or the longest prefix of it that `fits` with "…" after it.
fn longest(s: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(s) {
        return s.to_owned();
    }
    let cuts: Vec<usize> = s.char_indices().map(|(i, _)| i).skip(1).collect();
    let (mut lo, mut hi) = (0usize, cuts.len());
    let cand = |n: usize| -> String {
        let end = if n == 0 { 0 } else { cuts[n - 1] };
        format!("{}…", s[..end].trim_end())
    };
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if fits(&cand(mid)) { lo = mid } else { hi = mid - 1 }
    }
    cand(lo)
}

impl<Message, Renderer> Widget<Message, Theme, Renderer> for Ellipsis<'_>
where
    Renderer: core_text::Renderer<Font = iced::Font>,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<EllipsisState<Renderer::Paragraph>>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(EllipsisState::<Renderer::Paragraph>::default())
    }
    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, _renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let st = tree.state.downcast_mut::<EllipsisState<Renderer::Paragraph>>();
        let max = limits.max().width.min(self.max_width);
        // Measure only when the text, the space or the size changes: layout runs every frame.
        if st.source != *self.content || (st.max - max).abs() > 0.25 || st.size != self.ty.size {
            let shown = fit::<Renderer::Paragraph>(&self.content, self.ty, max);
            let sp = spec("", self.ty, max.max(0.0));
            st.para = core_text::paragraph::Plain::new(core_text::Text {
                content: shown,
                bounds: sp.bounds,
                size: sp.size,
                line_height: sp.line_height,
                font: sp.font,
                align_x: sp.align_x,
                align_y: sp.align_y,
                shaping: sp.shaping,
                wrapping: sp.wrapping,
            });
            st.source = self.content.to_string();
            st.max = max;
            st.size = self.ty.size;
        }
        let w = match self.width {
            Length::Shrink => st.para.min_width().min(max),
            _ => max,
        };
        layout::Node::new(limits.resolve(self.width, Length::Shrink, Size::new(w, self.ty.line)))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let st = tree.state.downcast_ref::<EllipsisState<Renderer::Paragraph>>();
        renderer.fill_paragraph(st.para.raw(), layout.bounds().position(), self.color, *viewport);
    }

    fn operate(&mut self, _: &mut Tree, layout: Layout<'_>, _: &Renderer, op: &mut dyn widget::Operation) {
        op.text(None, layout.bounds(), &self.content);
    }
}

impl<'a, Message: 'a> From<Ellipsis<'a>> for Element<'a, Message> {
    fn from(e: Ellipsis<'a>) -> Self {
        Element::new(e)
    }
}

// ---------------------------------------------------------------- bringing something into view

/// A part of a scrolled page that has to be in view.
pub struct Reveal {
    /// The scrollable, and the widget in it. Without one it is only found out where the scrollable stands.
    pub list: widget::Id,
    pub what: Option<widget::Id>,
    /// The part of the widget: where it begins, and how high it is. `None`: all of it.
    pub part: Option<(f32, f32)>,
    /// How much of what comes before it shows too. `None`: as little is scrolled as it takes.
    pub above: Option<f32>,
    /// How much of the scrollable something else covers, at its top and its bottom.
    pub covered: (f32, f32),
    /// Only when it still stands here. Someone who scrolled it since is looking at something else.
    pub from: Option<f32>,
}

/// Scroll so that it is in view, when it is not. The answer is where the scrollable stands then; there is none when
/// someone else scrolled it.
pub fn reveal(r: Reveal) -> iced::Task<f32> {
    widget::operate(Revealing { r, list: None, what: None })
}

struct Revealing {
    r: Reveal,
    /// Its bounds, how high its content is, and how far it is scrolled.
    list: Option<(Rectangle, f32, f32)>,
    what: Option<Rectangle>,
}

impl Revealing {
    /// Where it stands, and where it should.
    fn places(&self) -> Option<(f32, f32)> {
        let (view, content, at) = self.list?;
        let most = (content - view.height).max(0.0);
        if self.r.from.is_some_and(|y| (y.min(most) - at).abs() > 1.0) {
            return None;
        }
        let Some(what) = self.what else { return Some((at, at)) };
        let (y, h) = self.r.part.unwrap_or((0.0, what.height));
        let y = what.y - view.y + y;
        let (top, bottom) = self.r.covered;
        // Half of what should show before it is enough to leave it where it is.
        let near = self.r.above.unwrap_or(0.0) / 2.0;
        if (at <= 0.0 || y - near >= at + top) && y + h <= at + view.height - bottom {
            return Some((at, at));
        }
        let room = (view.height - top - bottom - h).max(0.0);
        Some((at, (y - top - self.r.above.map_or(room, |a| a.min(room))).clamp(0.0, most)))
    }
}

impl widget::Operation<f32> for Revealing {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn widget::Operation<f32>)) {
        operate(self);
    }
    fn scrollable(&mut self, id: Option<&widget::Id>, bounds: Rectangle, content: Rectangle, by: iced::Vector, _: &mut dyn widget::operation::Scrollable) {
        if id == Some(&self.r.list) {
            self.list = Some((bounds, content.height, by.y));
        }
    }
    fn container(&mut self, id: Option<&widget::Id>, bounds: Rectangle) {
        if id.is_some() && id == self.r.what.as_ref() {
            self.what = Some(bounds);
        }
    }
    fn finish(&self) -> widget::operation::Outcome<f32> {
        use widget::operation::Outcome;
        match self.places() {
            None => Outcome::None,
            Some((at, to)) if at == to => Outcome::Some(at),
            Some((_, to)) => Outcome::Chain(Box::new(ScrollTo(self.r.list.clone(), to))),
        }
    }
}

/// The second half of [`Revealing`].
struct ScrollTo(widget::Id, f32);

impl widget::Operation<f32> for ScrollTo {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn widget::Operation<f32>)) {
        operate(self);
    }
    fn scrollable(&mut self, id: Option<&widget::Id>, _: Rectangle, _: Rectangle, _: iced::Vector, state: &mut dyn widget::operation::Scrollable) {
        if id == Some(&self.0) {
            state.scroll_to(widget::operation::scrollable::AbsoluteOffset { x: None, y: Some(self.1) });
        }
    }
    fn finish(&self) -> widget::operation::Outcome<f32> {
        widget::operation::Outcome::Some(self.1)
    }
}

// ---------------------------------------------------------------- text, icons, keycaps

/// Wrapping text in a type role.
pub fn t<'a>(content: impl text::IntoFragment<'a>, ty: Type, color: Color) -> text::Text<'a> {
    text(content).size(ty.size).line_height(LineHeight::Absolute(Pixels(ty.line))).font(ty.font).color(color)
}

/// A Phosphor glyph, `size` px, centred in a square box of the same size.
pub fn ico<'a>(cp: char, size: f32, color: Color) -> text::Text<'a> {
    text(cp.to_string())
        .font(th::ICONS)
        .size(size)
        .line_height(LineHeight::Absolute(Pixels(size)))
        .color(color)
        .shaping(Shaping::Basic)
        .center()
        .width(size)
        .height(size)
}

/// Filled Phosphor glyph (liked heart).
pub fn ico_fill<'a>(cp: char, size: f32, color: Color) -> text::Text<'a> {
    ico(cp, size, color).font(th::ICONS_FILL)
}

/// True on macOS, where the primary command modifier is `⌘` instead of `Ctrl`.
pub(crate) const IS_MACOS: bool = cfg!(target_os = "macos");

/// Label for the `Cap::Cmd` keycap (`"⌘"` on macOS, `"Ctrl"` on Windows/Linux).
pub(crate) const fn cmd_label(macos: bool) -> &'static str {
    if macos { "⌘" } else { "Ctrl" }
}

/// Pick the macOS (`⌘`) or Windows/Linux (`Ctrl+`) variant of a UI string.
pub(crate) const fn platform_str<'a>(macos: bool, mac: &'a str, other: &'a str) -> &'a str {
    if macos { mac } else { other }
}

/// Inner content of a [`Cap::Cmd`] keycap: Phosphor `COMMAND` glyph on macOS, `"Ctrl"` elsewhere.
fn cmd_keycap<'a>(macos: bool, ink: Color) -> Element<'a, Message> {
    if macos {
        ico(icon::COMMAND, th::KEYCAP_T.size, ink).into()
    } else {
        t(cmd_label(false), th::KEYCAP_T, ink).into()
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Cap {
    Cmd,
    Shift,
    Ret,
    Up,
    Down,
    Right,
    K(&'static str),
}

fn keycap<'a>(c: Cap, fill: Color, ink: Color) -> Element<'a, Message> {
    let inner: Element<'a, Message> = match c {
        Cap::Cmd => cmd_keycap(IS_MACOS, ink),
        Cap::Shift => ico(icon::SHIFT, th::KEYCAP_T.size, ink).into(),
        Cap::Ret => ico(icon::RETURN, th::KEYCAP_T.size, ink).into(),
        Cap::Up => ico(icon::UP, th::KEYCAP_T.size, ink).into(),
        Cap::Down => ico(icon::DOWN, th::KEYCAP_T.size, ink).into(),
        Cap::Right => ico(icon::RIGHT, th::KEYCAP_T.size, ink).into(),
        Cap::K(s) => t(s, th::KEYCAP_T, ink).into(),
    };
    container(inner)
        .center_y(th::KEYCAP_SIZE)
        .center_x(Length::Shrink)
        .padding([0.0, th::R_KEYCAP])
        .width(Length::Shrink)
        .style(move |_| container::Style { background: Some(fill.into()), border: th::radius(th::R_KEYCAP), ..Default::default() })
        .into()
}

/// A row of keycaps (`⌘ K`).
pub fn keys<'a>(caps: &[Cap]) -> Element<'a, Message> {
    keys_on(caps, th::KEYCAP, th::TEXT_2)
}

pub fn keys_on<'a>(caps: &[Cap], fill: Color, ink: Color) -> Element<'a, Message> {
    let min = th::KEYCAP_SIZE;
    row(caps.iter().map(|&c| container(keycap(c, fill, ink)).center_x(Length::Shrink).width(Length::Shrink).into()))
        .spacing(th::KEYCAP_GAP)
        .height(min)
        .into()
}

/// "Label ⌘ K" hint, 12.5 / 500 in `text-2`.
pub fn hint<'a>(label: &'a str, caps: &[Cap]) -> Element<'a, Message> {
    row![t(label, th::LABEL, th::TEXT_2), keys(caps)].spacing(th::HINT_GAP).align_y(iced::Center).into()
}

// ---------------------------------------------------------------- buttons

/// Transparent until hovered (fill-1), pressed (fill-3); `selected` keeps fill-2.
pub fn row_style(selected: bool, radius: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Pressed => Some(th::FILL_3),
            _ if selected => Some(th::FILL_2),
            button::Status::Hovered => Some(th::FILL_1),
            _ => None,
        };
        button::Style {
            background: bg.map(Background::Color),
            text_color: th::TEXT,
            border: th::radius(radius),
            ..Default::default()
        }
    }
}

/// A full-width list row: its fill fades in under the pointer; `focused` draws the keyboard outline.
pub fn list_row<'a>(content: impl Into<Element<'a, Message>>, focused: bool, on: Message) -> Element<'a, Message> {
    fx::press(content, Some(on))
        .look(move |h, p| fx::Look {
            bg: Some(th::mix(th::fade(th::FILL_1, h), th::FILL_2, p)),
            border: if focused { Border { color: th::TEXT, width: th::FOCUS_W, radius: th::R_ROW.into() } } else { th::radius(th::R_ROW) },
            ..Default::default()
        })
        .dip(1.0)
        .width(Length::Fill)
        .into()
}

/// 32 x 32 round icon button.
pub fn icon_button<'a>(cp: char, size: f32, color: Color, on: Option<Message>) -> Element<'a, Message> {
    icon_button_sized(ico(cp, size, color), th::ICON_BUTTON, on)
}

pub fn icon_button_sized<'a>(content: impl Into<Element<'a, Message>>, box_size: f32, on: Option<Message>) -> Element<'a, Message> {
    fx::press(container(content).center(box_size), on).fills(Color::TRANSPARENT, th::FILL_1, th::FILL_2, box_size / 2.0).into()
}

/// White round play / pause button.
pub fn play_button<'a>(playing: bool, size: f32, glyph: f32) -> Element<'a, Message> {
    fx::play_pause(playing, size, glyph, false, Message::TogglePlay).into()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pill {
    /// White, dark text.
    Primary,
    /// fill-2.
    Secondary,
    /// No fill, `line-2` border.
    Ghost,
    /// Ghost with a `danger` label (`.btn.ghost.danger`).
    GhostDanger,
}

/// Pill button (`.btn`), 32 high or 28 when `small`.
pub fn pill<'a>(
    glyph: Option<char>,
    label: impl text::IntoFragment<'a>,
    caps: &[Cap],
    kind: Pill,
    small: bool,
    on: Option<Message>,
) -> Element<'a, Message> {
    let (h, ty, pad) = if small { (th::BUTTON_SM_H, th::BUTTON_SM, th::PILL_PAD_SM) } else { (th::BUTTON_H, th::BUTTON, th::PILL_PAD) };
    let ghost = matches!(kind, Pill::Ghost | Pill::GhostDanger);
    // Disabled (no action): 40% opacity, no hover.
    let a = if on.is_some() { 1.0 } else { th::DISABLED };
    let ink = th::fade(
        match kind {
            Pill::Primary => th::INVERSE,
            Pill::GhostDanger => th::DANGER,
            _ => th::TEXT,
        },
        a,
    );
    let mut r = row![].spacing(th::HINT_GAP).align_y(iced::Center);
    if let Some(g) = glyph {
        r = r.push(ico(g, th::ICON_XS, ink));
    }
    r = r.push(t(label, ty, ink));
    if !caps.is_empty() {
        r = r.push(if kind == Pill::Primary {
            keys_on(caps, th::KEYCAP_ON_PRIMARY, th::KEYCAP_INK_ON_PRIMARY)
        } else {
            keys(caps)
        });
    }
    let (rest, hover, held) = match kind {
        Pill::Primary => (th::TEXT, th::TEXT, th::mix(th::TEXT, th::BASE, th::PRESSED_MIX)),
        Pill::Secondary => (th::FILL_2, th::FILL_3, th::FILL_1),
        Pill::Ghost | Pill::GhostDanger => (Color::TRANSPARENT, th::FILL_1, th::FILL_1),
    };
    fx::press(container(r).center_y(h).padding([0.0, pad]), on)
        .look(move |hv, p| fx::Look {
            bg: Some(th::fade(th::mix(th::mix(rest, hover, hv), held, p), a)),
            border: if ghost { th::border(th::fade(th::mix(th::LINE_2, th::TEXT_3, hv), a), h / 2.0) } else { th::radius(h / 2.0) },
            ..Default::default()
        })
        .grow(if kind == Pill::Primary { 0.03 } else { 0.0 })
        .into()
}

/// A small pill that opens a menu: its label, then a caret ("This month ⌄"). `on`: the period it names is shown.
pub fn pill_menu<'a>(label: impl text::IntoFragment<'a>, on: bool, press: Message) -> Element<'a, Message> {
    let ink = th::TEXT;
    let r = row![t(label, th::BUTTON_SM, ink), ico(th::icon::CARET_DOWN, th::ICON_XS, th::TEXT_2)].spacing(th::HINT_GAP).align_y(iced::Center);
    let r_h = th::BUTTON_SM_H;
    fx::press(container(r).center_y(r_h).padding([0.0, th::PILL_PAD_SM]), Some(press))
        .look(move |h, _| fx::Look {
            bg: Some(th::mix(if on { th::FILL_2 } else { Color::TRANSPARENT }, if on { th::FILL_3 } else { th::FILL_1 }, h)),
            border: if on { th::radius(r_h / 2.0) } else { th::border(th::LINE_2, r_h / 2.0) },
            ..Default::default()
        })
        .into()
}

// ---------------------------------------------------------------- surfaces

pub fn surface(bg: Color, line: Option<Color>, r: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(bg.into()),
        border: match line {
            Some(c) => th::border(c, r),
            None => th::radius(r),
        },
        ..Default::default()
    }
}

/// Wrap `content` (already rounded to `r`) in the two shadow layers of a token shadow.
pub fn shadowed<'a>(content: impl Into<Element<'a, Message>>, r: f32, s: [Shadow; 2]) -> Element<'a, Message> {
    let layer = move |sh: Shadow| {
        move |_: &Theme| container::Style {
            // A shadow needs a quad; a fully transparent background draws none, so use the base.
            background: Some(th::BASE.into()),
            border: th::radius(r),
            shadow: sh,
            ..Default::default()
        }
    };
    container(container(content).style(layer(s[1]))).style(layer(s[0])).into()
}

pub fn shadow_one<'a>(content: impl Into<Element<'a, Message>>, r: f32, s: Shadow) -> Element<'a, Message> {
    container(content)
        .style(move |_| container::Style {
            background: Some(th::BASE.into()),
            border: th::radius(r),
            shadow: s,
            ..Default::default()
        })
        .into()
}

/// A cover at `size` pt: the image, a loading shimmer, or the missing-cover box.
pub fn cover<'a>(slot: Option<Slot>, size: f32, r: f32, opacity: f32) -> Element<'a, Message> {
    match slot {
        // Cover-fit: wide artist photos fill the square (or circle) instead of letterboxing.
        Some(Slot::Ready(h)) => image(h).width(size).height(size).content_fit(iced::ContentFit::Cover).border_radius(r).opacity(opacity).into(),
        Some(Slot::Loading) => container(Space::new())
            .width(size)
            .height(size)
            .style(move |_| container::Style {
                background: Some(th::skeleton()),
                border: th::radius(r),
                ..Default::default()
            })
            .into(),
        _ => container(ico(icon::NOTE, (size * th::COVER_NOTE).round(), th::fade(th::TEXT_3, opacity)))
            .center(size)
            .style(move |_| container::Style {
                background: Some(th::fade(th::COVER_MISSING, opacity).into()),
                border: Border { color: th::LINE, width: 1.0, radius: r.into() },
                ..Default::default()
            })
            .into(),
    }
}

/// What a seek slider sends while it moves: only the shown position follows.
pub fn seek_moved(v: f64) -> Message {
    Message::SeekDrag(v)
}

// ---------------------------------------------------------------- settings controls

/// Segmented control: the highlight slides to the chosen option.
pub fn seg<'a>(options: Vec<(&'a str, Option<Message>)>, chosen: usize) -> Element<'a, Message> {
    fx::tabs(options, chosen, fx::TabsLook::Segment).into()
}

/// 36 x 22 switch: accent when on. `None` draws it read-only (40% opacity).
pub fn toggle<'a>(on: bool, press: Option<Message>) -> Element<'a, Message> {
    fx::switch(on, press).into()
}

/// One menu row (34 high): icon, label in `color` on one line (a long playlist name ends in "…").
pub fn menu_row<'a>(glyph: char, label: impl Into<Cow<'a, str>>, color: Color, on: Message) -> Element<'a, Message> {
    let body = container(row![ico(glyph, th::ICON_SM, th::TEXT_2), one(label, th::BODY_SM, color)].spacing(th::PANE_ROW_GAP).align_y(iced::Center))
        .center_y(th::MENU_ROW)
        .padding([0.0, th::ROW_PAD_X]);
    fx::press(body, Some(on)).fills(Color::TRANSPARENT, th::FILL_2, th::FILL_1, th::R_CMD_ROW).dip(1.0).width(Length::Fill).into()
}

/// A menu's quiet title row ("Add to playlist"), so the rows under it read as choices, not commands.
pub fn menu_head<'a>(label: &'a str) -> Element<'a, Message> {
    container(t(label, th::LABEL_SM, th::TEXT_3)).center_y(th::MENU_HEAD).padding([0.0, th::ROW_PAD_X]).into()
}

/// A hairline between groups of menu rows.
pub fn menu_divider<'a>() -> Element<'a, Message> {
    container(container(iced::widget::Space::new()).width(Length::Fill).height(th::LINE_W).style(|_| container::Style {
        background: Some(th::LINE.into()),
        ..Default::default()
    }))
    .padding([th::S4, 0.0])
    .into()
}

/// The menu surface (`solid`, `line-2` border, toast shadow), as the account menu draws it.
pub fn menu_box<'a>(rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    container(iced::widget::column(rows).width(th::MENU_W))
        .padding(th::S4)
        .style(|_| container::Style {
            background: Some(th::SOLID.into()),
            border: th::border(th::LINE, th::R_MENU),
            shadow: th::SHADOW_TOAST,
            ..Default::default()
        })
        .into()
}

// ---------------------------------------------------------------- anchored popup

/// `anchor` drawn in place; while `menu` is set it floats on top, right-aligned under the
/// anchor (or above it when there is no room below). A press outside it sends `dismiss`.
/// iced 0.14 has no context menu, and `pick_list` sizes its menu to the button.
pub struct Popup<'a> {
    anchor: Element<'a, Message>,
    menu: Option<Element<'a, Message>>,
    dismiss: Message,
    up: bool,
    left: bool,
}

pub fn popup<'a>(anchor: impl Into<Element<'a, Message>>, menu: Option<Element<'a, Message>>, dismiss: Message) -> Popup<'a> {
    Popup { anchor: anchor.into(), menu, dismiss, up: false, left: false }
}

impl Popup<'_> {
    /// Open above the anchor when there is room (a menu under the player's + would cover its controls).
    pub fn up(mut self) -> Self {
        self.up = true;
        self
    }
    /// Line the menu up with the anchor's left edge instead of its right.
    pub fn left(mut self) -> Self {
        self.left = true;
        self
    }
}

impl Widget<Message, Theme, iced::Renderer> for Popup<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<fx::Pop>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(fx::Pop::default())
    }
    fn children(&self) -> Vec<Tree> {
        let mut v = vec![Tree::new(&self.anchor)];
        if let Some(m) = &self.menu {
            v.push(Tree::new(m));
        }
        v
    }
    fn diff(&self, tree: &mut Tree) {
        match &self.menu {
            Some(m) => tree.diff_children(&[self.anchor.as_widget(), m.as_widget()]),
            None => {
                *tree.state.downcast_mut::<fx::Pop>() = fx::Pop::default();
                tree.diff_children(&[self.anchor.as_widget()]);
            }
        }
    }
    fn size(&self) -> Size<Length> {
        self.anchor.as_widget().size()
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        self.anchor.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.anchor.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.anchor.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.anchor.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
    }
    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer, op: &mut dyn widget::Operation) {
        self.anchor.as_widget_mut().operate(&mut tree.children[0], layout, renderer, op);
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        _renderer: &iced::Renderer,
        _viewport: &Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, Theme, iced::Renderer>> {
        let menu = self.menu.as_mut()?;
        let anchor = layout.bounds() + translation;
        Some(iced::advanced::overlay::Element::new(Box::new(PopupOverlay {
            menu,
            tree: &mut tree.children[1],
            pop: tree.state.downcast_mut::<fx::Pop>(),
            anchor,
            dismiss: self.dismiss.clone(),
            up: self.up,
            left: self.left,
        })))
    }
}

struct PopupOverlay<'a, 'b> {
    menu: &'b mut Element<'a, Message>,
    tree: &'b mut Tree,
    pop: &'b mut fx::Pop,
    anchor: Rectangle,
    dismiss: Message,
    up: bool,
    left: bool,
}

impl iced::advanced::overlay::Overlay<Message, Theme, iced::Renderer> for PopupOverlay<'_, '_> {
    fn layout(&mut self, renderer: &iced::Renderer, bounds: Size) -> layout::Node {
        let node = self.menu.as_widget_mut().layout(self.tree, renderer, &layout::Limits::new(Size::ZERO, bounds));
        let size = node.size();
        let gap = th::S4;
        let x = if self.left { self.anchor.x } else { self.anchor.x + self.anchor.width - size.width };
        let x = x.clamp(gap, (bounds.width - size.width - gap).max(gap));
        let below = self.anchor.y + self.anchor.height + gap;
        let above = self.anchor.y - gap - size.height;
        let y = if self.up && above >= 0.0 {
            above
        } else if below + size.height <= bounds.height {
            below
        } else {
            above.max(0.0)
        };
        node.move_to(iced::Point::new(x, y))
    }
    fn draw(&self, renderer: &mut iced::Renderer, theme: &Theme, style: &renderer::Style, layout: Layout<'_>, cursor: mouse::Cursor) {
        use iced::advanced::Renderer as _;
        let b = layout.bounds();
        // It grows out of the corner next to its button.
        let x = self.anchor.center_x().clamp(b.x, b.x + b.width);
        let y = if b.y >= self.anchor.y { b.y } else { b.y + b.height };
        renderer.with_transformation(self.pop.transform(iced::Point::new(x, y)), |r| {
            self.menu.as_widget().draw(self.tree, r, theme, style, layout, cursor, &b);
        });
    }
    fn update(
        &mut self,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
    ) {
        let b = layout.bounds();
        self.pop.step(event, shell);
        if let iced::Event::Mouse(mouse::Event::ButtonPressed(_)) | iced::Event::Touch(iced::touch::Event::FingerPressed { .. }) = event
            && !cursor.is_over(b)
        {
            shell.publish(self.dismiss.clone());
            shell.capture_event();
            return;
        }
        self.menu.as_widget_mut().update(self.tree, event, layout, cursor, renderer, clipboard, shell, &b);
    }
    fn operate(&mut self, layout: Layout<'_>, renderer: &iced::Renderer, op: &mut dyn widget::Operation) {
        self.menu.as_widget_mut().operate(self.tree, layout, renderer, op);
    }
    fn mouse_interaction(&self, layout: Layout<'_>, cursor: mouse::Cursor, renderer: &iced::Renderer) -> mouse::Interaction {
        let b = layout.bounds();
        self.menu.as_widget().mouse_interaction(self.tree, layout, cursor, &b, renderer)
    }
}

impl<'a> From<Popup<'a>> for Element<'a, Message> {
    fn from(p: Popup<'a>) -> Self {
        Element::new(p)
    }
}

/// The colour of a chip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tone {
    Plain,
    Ok,
    Bad,
    Warn,
}

/// 22 px chip (`.chip`): `fill-2` and `text-2`, or a state colour on its 13% tint.
pub fn chip<'a>(glyph: Option<char>, label: impl text::IntoFragment<'a>, tone: Tone) -> Element<'a, Message> {
    let (ink, bg) = match tone {
        Tone::Plain => (th::TEXT_2, th::FILL_2),
        Tone::Ok => (th::ACCENT, th::fade(th::ACCENT, th::CHIP_ALPHA)),
        Tone::Bad => (th::DANGER, th::fade(th::DANGER, th::CHIP_ALPHA)),
        Tone::Warn => (th::WARN, th::fade(th::WARN, th::CHIP_ALPHA)),
    };
    let mut r = row![].spacing(th::CHIP_GAP).align_y(iced::Center);
    if let Some(g) = glyph {
        r = r.push(ico(g, th::ICON_CHIP, ink));
    }
    container(r.push(t(label, th::LABEL_SM, ink)))
        .center_y(th::CHIP_H)
        .padding([0.0, th::S8])
        .style(move |_| container::Style { background: Some(bg.into()), border: th::radius(th::R_PILL), ..Default::default() })
        .into()
}

/// `.banner`: a 44 px amber strip with a warning glyph, the message and an optional button.
pub fn banner<'a>(message: impl text::IntoFragment<'a>, action: Option<Element<'a, Message>>) -> Element<'a, Message> {
    let mut r = row![ico(icon::WARNING, th::ICON, th::WARN), t(message, th::BUTTON, th::WARN).width(Length::Fill)]
        .spacing(th::BANNER_GAP)
        .align_y(iced::Center);
    if let Some(a) = action {
        r = r.push(a);
    }
    container(r)
        .center_y(th::BANNER_H)
        .width(Length::Fill)
        .padding(iced::Padding { top: 0.0, right: th::BANNER_PAD_R, bottom: 0.0, left: th::BANNER_PAD_L })
        .style(|_| container::Style { background: Some(th::BANNER_BG.into()), border: th::border(th::BANNER_LINE, th::R_BANNER), ..Default::default() })
        .into()
}

/// A skeleton block (`.skel`) at `alpha` (the loading pulse runs 1 → 0.6 → 1).
pub fn skel<'a>(w: f32, h: f32, r: f32, alpha: f32) -> Element<'a, Message> {
    container(Space::new())
        .width(w)
        .height(h)
        .style(move |_| container::Style {
            background: Some(Background::Gradient(iced::Gradient::Linear(
                iced::gradient::Linear::new(iced::Radians(90f32.to_radians()))
                    .add_stop(0.0, th::fade(th::SKELETON[0], alpha))
                    .add_stop(0.5, th::fade(th::SKELETON[1], alpha))
                    .add_stop(1.0, th::fade(th::SKELETON[2], alpha)),
            ))),
            border: th::radius(r),
            ..Default::default()
        })
        .into()
}

/// Skeleton pulse: opacity 1 → 0.6 → 1 over 200 ms each way (ease-in-out), `ms` after the start.
pub fn pulse(ms: f32) -> f32 {
    let d = th::motion::SKELETON.as_millis() as f32;
    let t = (ms.max(0.0) % (2.0 * d)) / d;
    let x = if t > 1.0 { 2.0 - t } else { t };
    let e = if x < 0.5 { 2.0 * x * x } else { 1.0 - (-2.0 * x + 2.0).powi(2) / 2.0 };
    1.0 - (1.0 - th::SKELETON_LOW) * e
}

/// The seek bar: the thumb shows under the pointer. Audio seeks once, on release.
pub fn seek<'a>(value: f64, max: f64) -> Element<'a, Message> {
    let known = max > 1.0;
    fx::slider(value, max.max(1.0), seek_moved).on_release(Message::SeekRelease).quiet().enabled(known).into()
}

/// The volume slider, 0..1; it sends `Volume` while it moves, so the level changes as you drag.
pub fn volume<'a>(value: f32) -> fx::Slider<'a> {
    fx::slider(f64::from(value.clamp(0.0, 1.0)), 1.0, |v| Message::Volume(v as f32))
}

pub fn fmt_time(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// `1 hr 4 min` / `19 min`, as the Queue header shows it.
pub fn fmt_total(secs: u64) -> String {
    let mins = (secs as f64 / 60.0).round() as u64;
    let (h, m) = (mins / 60, mins % 60);
    if h > 0 { format!("{h} hr {m} min") } else { format!("{m} min") }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review finding 7: "Add to playlist" lists playlist names; a long one stays on its 34 px line, cut with "…".
    #[test]
    fn menu_rows_cut_long_names_on_one_line() {
        type P = <iced::Renderer as core_text::Renderer>::Paragraph;
        let label_w = th::MENU_W - 2.0 * th::S6 - 2.0 * th::ROW_PAD_X - th::ICON_SM - th::PANE_ROW_GAP;
        let name = "Songs I keep coming back to on long night drives along the coast in the summer";
        let shown = fit::<P>(name, th::BODY_SM, label_w);
        assert!(shown.ends_with('…') && shown.len() < name.len(), "{shown}");
        assert!(text_width(&shown, th::BODY_SM) <= label_w + 0.5);
        assert_eq!(fit::<P>("Road trip", th::BODY_SM, label_w), "Road trip");
        // `menu_row` draws its label with that one-line text, not wrapping `t(…)`.
        let src = include_str!("widgets.rs").replace("\r\n", "\n"); // Windows checks out CRLF
        let body = &src[src.find("pub fn menu_row").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        assert!(body.contains("one(label, th::BODY_SM, color)") && !body.contains("t(label"), "{body}");
    }

    #[test]
    fn skeleton_pulse_runs_one_to_low_and_back() {
        assert_eq!(pulse(0.0), 1.0);
        assert!((pulse(200.0) - th::SKELETON_LOW).abs() < 1e-5);
        assert!((pulse(400.0) - 1.0).abs() < 1e-5);
        assert!(pulse(100.0) < 1.0 && pulse(100.0) > th::SKELETON_LOW);
    }

    #[test]
    fn totals_and_times() {
        assert_eq!(fmt_time(67.9), "1:07");
        assert_eq!(fmt_time(-3.0), "0:00");
        assert_eq!(fmt_total(19 * 60 + 10), "19 min");
        assert_eq!(fmt_total(3600 + 4 * 60), "1 hr 4 min");
        assert_eq!(fmt_total(3570), "1 hr 0 min");
        assert_eq!(fmt_total(7199), "2 hr 0 min");
    }

    #[test]
    fn command_keycap_and_copy_adapt_to_platform() {
        assert_eq!(cmd_label(true), "⌘");
        assert_eq!(cmd_label(false), "Ctrl");
        let _ = cmd_keycap(true, th::TEXT_2);
        let _ = cmd_keycap(false, th::TEXT_2);
        assert_eq!(platform_str(true, "⌘K", "Ctrl+K"), "⌘K");
        assert_eq!(platform_str(false, "⌘K", "Ctrl+K"), "Ctrl+K");

        // All five user-facing shortcut strings use ⌘ on macOS and Ctrl+ on Windows/Linux.
        let cases = [
            (crate::app::shortcuts_tip(true), crate::app::shortcuts_tip(false)),
            (crate::view::idle_hint(true), crate::view::idle_hint(false)),
            (crate::view::empty_likes_hint(true), crate::view::empty_likes_hint(false)),
            (crate::view::empty_playlists_hint(true), crate::view::empty_playlists_hint(false)),
            (crate::view::tour::stops(true)[0].2, crate::view::tour::stops(false)[0].2),
        ];
        for (mac, other) in cases {
            assert!(mac.contains('⌘') && !mac.contains("Ctrl+"), "mac copy: {mac}");
            assert!(!other.contains('⌘') && other.contains("Ctrl+"), "non-mac copy: {other}");
        }
        for (_, _, body) in crate::view::tour::stops(false) {
            assert!(!body.contains('⌘'), "non-mac tour stop leaked ⌘: {body}");
        }
        assert!(crate::view::empty_playlists_hint(true).starts_with("No playlists yet."));
        assert!(crate::view::empty_playlists_hint(false).starts_with("No playlists yet."));
    }
}
