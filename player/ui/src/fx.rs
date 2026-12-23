//! Controls that move. Each keeps its own animation in the widget tree and asks the shell for the next frame
//! itself, so a hover, a press or a sliding tab never sends a message or rebuilds the app's view.
//!
//! The motion is copied, not invented:
//! - [`Slider`], [`Tabs`] and [`Switch`]: the springs and stretch of animate-ui's React Aria primitives.
//! - [`heart`]: React Bits' PulseHeart (contract, swap colour, burst past full size, settle).
//! - [`Press`]: PulseHeart's press (0.97 over 160 ms) and Spotify's hover fades.
//! - [`Carousel`]: a shelf that scrolls under the trackpad and glides a page when an edge arrow is pressed.

use crate::app::Message;
use crate::theme::{self as th, Type, icon};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{Quad, Renderer as _};
use iced::advanced::text::{Paragraph as _, Renderer as _};
use iced::advanced::widget::{self, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, mouse, overlay, renderer, text as core_text};
use iced::widget::text::{LineHeight, Shaping, Wrapping};
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Pixels, Point, Rectangle, Renderer, Shadow, Size, Theme, Transformation, Vector,
    alignment, keyboard, touch, window,
};
use std::time::Instant;

type El<'a> = Element<'a, Message>;

// ---------------------------------------------------------------- time

/// A damped spring (mass 1), stepped once per frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    pub x: f32,
    pub v: f32,
    pub to: f32,
    k: f32,
    c: f32,
}

impl Spring {
    pub const fn new(x: f32, k: f32, c: f32) -> Self {
        Self { x, v: 0.0, to: x, k, c }
    }
    /// Jump there with no motion.
    pub fn snap(&mut self, x: f32) {
        self.x = x;
        self.to = x;
        self.v = 0.0;
    }
    pub fn moving(&self, eps: f32) -> bool {
        (self.x - self.to).abs() > eps || self.v.abs() > eps * 10.0
    }
    /// Advance by `dt` seconds in small steps (a stiff spring stays stable after a dropped frame).
    pub fn step(&mut self, dt: f32, eps: f32) -> bool {
        let mut left = dt.clamp(0.0, 0.064);
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            self.v += (-self.k * (self.x - self.to) - self.c * self.v) * h;
            self.x += self.v * h;
            left -= h;
        }
        if self.moving(eps) {
            true
        } else {
            self.snap(self.to);
            false
        }
    }
}

/// A 0..1 value that eases toward its target in a fixed time (hover fades, press).
#[derive(Debug, Clone, Copy, Default)]
struct Ease {
    x: f32,
    to: f32,
}

impl Ease {
    fn step(&mut self, dt: f32, secs: f32) -> bool {
        let d = dt / secs;
        self.x = if self.x < self.to { (self.x + d).min(self.to) } else { (self.x - d).max(self.to) };
        self.x != self.to
    }
    /// Eased out (cubic): fast at the start, soft at the end, in both directions.
    fn y(self) -> f32 {
        if self.to > 0.5 { th::motion::out(self.x) } else { 1.0 - th::motion::out(1.0 - self.x) }
    }
}

/// Seconds since the previous frame of one animation; the first frame counts as one 60 Hz frame.
#[derive(Debug, Clone, Copy, Default)]
struct Clock(Option<Instant>);

impl Clock {
    fn tick(&mut self, now: Instant) -> f32 {
        let dt = self.0.map_or(1.0 / 60.0, |t| now.saturating_duration_since(t).as_secs_f32());
        self.0 = Some(now);
        dt.min(0.1)
    }
    fn stop(&mut self) {
        self.0 = None;
    }
}

fn redraw_at(event: &Event) -> Option<Instant> {
    match event {
        Event::Window(window::Event::RedrawRequested(now)) => Some(*now),
        _ => None,
    }
}

/// The pointer went down, moved, was let go or was lost: the left mouse button, or a finger (Windows touch screens
/// send no mouse events for one).
fn is_down(e: &Event) -> bool {
    matches!(e, Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) | Event::Touch(touch::Event::FingerPressed { .. }))
}
fn is_move(e: &Event) -> bool {
    matches!(e, Event::Mouse(mouse::Event::CursorMoved { .. }) | Event::Touch(touch::Event::FingerMoved { .. }))
}
fn is_up(e: &Event) -> bool {
    matches!(e, Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) | Event::Touch(touch::Event::FingerLifted { .. }))
}
fn is_lost(e: &Event) -> bool {
    matches!(e, Event::Touch(touch::Event::FingerLost { .. }))
}

/// Scale by `s` around `c`.
fn around(c: Point, s: f32) -> Transformation {
    Transformation::translate(c.x, c.y) * Transformation::scale(s) * Transformation::translate(-c.x, -c.y)
}

fn quad(bounds: Rectangle, r: f32) -> Quad {
    Quad { bounds, border: th::radius(r), shadow: Shadow::default(), snap: false }
}

/// One Phosphor glyph centred on `c`.
fn glyph(r: &mut Renderer, cp: char, fill: bool, size: f32, c: Point, color: Color, clip: Rectangle) {
    r.fill_text(
        core_text::Text {
            content: cp.to_string(),
            bounds: Size::new(size * 2.0, size * 2.0),
            size: Pixels(size),
            line_height: LineHeight::Absolute(Pixels(size)),
            font: if fill { th::ICONS_FILL } else { th::ICONS },
            align_x: core_text::Alignment::Center,
            align_y: alignment::Vertical::Center,
            shaping: Shaping::Basic,
            wrapping: Wrapping::None,
        },
        c,
        color,
        clip,
    );
}

// ---------------------------------------------------------------- pressable

/// How a [`Press`] looks at hover `h` and press `p` (both 0..1, eased).
#[derive(Debug, Clone, Copy, Default)]
pub struct Look {
    pub bg: Option<Color>,
    pub border: Border,
    pub shadow: Shadow,
}

/// Anything you can press: its background fades in under the pointer and it dips to [`th::motion::PRESS_SCALE`]
/// while held. Buttons inside it get the press first.
pub struct Press<'a> {
    content: El<'a>,
    on: Option<Message>,
    on_right: Option<Message>,
    look: Box<dyn Fn(f32, f32) -> Look + 'a>,
    scale: f32,
    grow: f32,
    width: Length,
    height: Length,
    padding: Padding,
    /// What a test looks it up by.
    name: Option<&'static str>,
}

pub fn press<'a>(content: impl Into<El<'a>>, on: Option<Message>) -> Press<'a> {
    Press {
        content: content.into(),
        on,
        on_right: None,
        look: Box::new(|_, _| Look::default()),
        scale: th::motion::PRESS_SCALE,
        grow: 0.0,
        width: Length::Shrink,
        height: Length::Shrink,
        padding: Padding::ZERO,
        name: None,
    }
}

impl<'a> Press<'a> {
    pub fn name(mut self, n: &'static str) -> Self {
        self.name = Some(n);
        self
    }
    pub fn on_right(mut self, m: Option<Message>) -> Self {
        self.on_right = m;
        self
    }
    pub fn look(mut self, f: impl Fn(f32, f32) -> Look + 'a) -> Self {
        self.look = Box::new(f);
        self
    }
    /// The usual look: `from` fades to `hover`, then to `held`, on corner radius `r`.
    pub fn fills(self, from: Color, hover: Color, held: Color, r: f32) -> Self {
        self.look(move |h, p| Look { bg: Some(th::mix(th::mix(from, hover, h), held, p)), border: th::radius(r), ..Look::default() })
    }
    /// Scale while held (1.0: no dip, for wide rows).
    pub fn dip(mut self, s: f32) -> Self {
        self.scale = s;
        self
    }
    /// Extra scale while hovered (Spotify's round play buttons grow by 4%).
    pub fn grow(mut self, s: f32) -> Self {
        self.grow = s;
        self
    }
    pub fn width(mut self, w: impl Into<Length>) -> Self {
        self.width = w.into();
        self
    }
    pub fn height(mut self, h: impl Into<Length>) -> Self {
        self.height = h.into();
        self
    }
    pub fn padding(mut self, p: impl Into<Padding>) -> Self {
        self.padding = p.into();
        self
    }
}

#[derive(Debug, Default)]
struct PressState {
    hover: Ease,
    held: Ease,
    down: bool,
    clock: Clock,
}

impl Widget<Message, Theme, Renderer> for Press<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PressState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(PressState::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }
    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }
    fn layout(&mut self, tree: &mut Tree, r: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::padded(limits, self.width, self.height, self.padding, |l| self.content.as_widget_mut().layout(&mut tree.children[0], r, l))
    }
    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, r: &Renderer, op: &mut dyn widget::Operation) {
        if let Some(mut name) = self.name {
            op.custom(None, layout.bounds(), &mut name);
        }
        op.container(None, layout.bounds());
        op.traverse(&mut |op| {
            self.content.as_widget_mut().operate(&mut tree.children[0], layout.children().next().unwrap(), r, op);
        });
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        r: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(&mut tree.children[0], event, layout.children().next().unwrap(), cursor, r, clipboard, shell, viewport);
        let st = tree.state.downcast_mut::<PressState>();
        let over = cursor.is_over(layout.bounds()) && (self.on.is_some() || self.on_right.is_some());
        if !shell.is_event_captured() {
            match event {
                e if is_down(e) && (over && self.on.is_some()) => {
                    st.down = true;
                    shell.capture_event();
                }
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) if over => {
                    if let Some(m) = &self.on_right {
                        shell.publish(m.clone());
                        shell.capture_event();
                    }
                }
                e if is_up(e) && (st.down) => {
                    st.down = false;
                    if over && let Some(m) = &self.on {
                        shell.publish(m.clone());
                    }
                    shell.capture_event();
                }
                _ => {}
            }
        } else if is_up(event) {
            st.down = false;
        }
        if is_lost(event) {
            st.down = false;
        }
        st.hover.to = f32::from(over);
        st.held.to = f32::from(st.down && over);
        if let Some(now) = redraw_at(event) {
            let dt = st.clock.tick(now);
            let a = st.hover.step(dt, th::motion::HOVER_FADE);
            let b = st.held.step(dt, if st.held.to > 0.5 { th::motion::PRESS_IN } else { th::motion::PRESS });
            if a || b {
                shell.request_redraw();
            } else {
                st.clock.stop();
            }
        } else if st.hover.x != st.hover.to || st.held.x != st.held.to {
            shell.request_redraw();
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        r: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        if !b.intersects(viewport) {
            return;
        }
        let st = tree.state.downcast_ref::<PressState>();
        let (h, p) = (st.hover.y(), st.held.y());
        let look = (self.look)(h, p);
        let s = (1.0 + self.grow * h) * (1.0 - (1.0 - self.scale) * p);
        let paint = |r: &mut Renderer| {
            if look.bg.is_some_and(|c| c.a > 0.0) || look.border.width > 0.0 || look.shadow.color.a > 0.0 {
                r.fill_quad(Quad { bounds: b, border: look.border, shadow: look.shadow, snap: false }, look.bg.unwrap_or(Color::TRANSPARENT));
            }
            self.content.as_widget().draw(&tree.children[0], r, theme, style, layout.children().next().unwrap(), cursor, viewport);
        };
        if (s - 1.0).abs() < 1e-4 { paint(r) } else { r.with_transformation(around(b.center(), s), paint) }
    }
    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, r: &Renderer) -> mouse::Interaction {
        let inner = self.content.as_widget().mouse_interaction(&tree.children[0], layout.children().next().unwrap(), cursor, viewport, r);
        if inner != mouse::Interaction::None {
            inner
        } else if self.on.is_some() && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        r: &Renderer,
        viewport: &Rectangle,
        t: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout.children().next().unwrap(), r, viewport, t)
    }
}

impl<'a> From<Press<'a>> for El<'a> {
    fn from(p: Press<'a>) -> Self {
        Element::new(p)
    }
}

// ---------------------------------------------------------------- cover card with a play button that rises on hover

/// A cover whose round play button fades in and rises while the pointer is over the card (Spotify's shelf card).
/// `over` reads the hover of the whole card: the widget is given the card's full size.
pub struct Card<'a> {
    art: El<'a>,
    caption: El<'a>,
    play: Option<Message>,
    open: Option<Message>,
    on_right: Option<Box<dyn Fn(Point) -> Message + 'a>>,
    width: f32,
    pad: f32,
    /// The song (or list) of this card plays now: its button stays and shows Pause.
    playing: bool,
    focused: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn card<'a>(art: El<'a>, caption: El<'a>, width: f32, open: Option<Message>, play: Option<Message>, playing: bool, focused: bool) -> Card<'a> {
    Card { art, caption, play, open, on_right: None, width, pad: th::CARD_PAD, playing, focused }
}

impl<'a> Card<'a> {
    /// A right press, and where in the window it was: its menu opens there.
    pub fn on_right(mut self, f: impl Fn(Point) -> Message + 'a) -> Self {
        self.on_right = Some(Box::new(f));
        self
    }
    fn button_at(&self, art: Rectangle, rise: f32) -> Rectangle {
        let d = th::PLAY_ON_CARD;
        Rectangle::new(Point::new(art.x + art.width - d - th::S8, art.y + art.height - d - th::S8 + rise), Size::new(d, d))
    }
}

#[derive(Debug, Default)]
struct CardState {
    hover: Ease,
    held: Ease,
    on_play: Ease,
    /// What was pressed: `Some(true)` the play button, `Some(false)` the card.
    down: Option<bool>,
    /// From a point on the page to where it is in the window: how far the page and the shelf are scrolled.
    scrolled: Vector,
    clock: Clock,
}

impl Widget<Message, Theme, Renderer> for Card<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<CardState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(CardState::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.art), Tree::new(&self.caption)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.art, &self.caption]);
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.width + 2.0 * self.pad), Length::Shrink)
    }
    fn layout(&mut self, tree: &mut Tree, r: &Renderer, _: &layout::Limits) -> layout::Node {
        let l = layout::Limits::new(Size::ZERO, Size::new(self.width, f32::INFINITY));
        let art = self.art.as_widget_mut().layout(&mut tree.children[0], r, &l).move_to(Point::new(self.pad, self.pad));
        let y = self.pad + art.size().height + th::S8;
        let cap = self.caption.as_widget_mut().layout(&mut tree.children[1], r, &l).move_to(Point::new(self.pad, y));
        let h = y + cap.size().height + self.pad;
        layout::Node::with_children(Size::new(self.width + 2.0 * self.pad, h), vec![art, cap])
    }
    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, r: &Renderer, op: &mut dyn widget::Operation) {
        op.custom(None, layout.bounds(), &mut "card");
        op.traverse(&mut |op| {
            let mut kids = layout.children();
            self.art.as_widget_mut().operate(&mut tree.children[0], kids.next().unwrap(), r, op);
            self.caption.as_widget_mut().operate(&mut tree.children[1], kids.next().unwrap(), r, op);
        });
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let st = tree.state.downcast_mut::<CardState>();
        if is_lost(event) {
            st.down = None;
        }
        let art = layout.children().next().unwrap().bounds();
        let over = cursor.is_over(layout.bounds()) && cursor.is_over(*viewport);
        let on_play = over && self.play.is_some() && cursor.is_over(self.button_at(art, 0.0));
        if !shell.is_event_captured() {
            match event {
                e if is_down(e) && (over) => {
                    st.down = Some(on_play);
                    shell.capture_event();
                }
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) if over => {
                    if let (Some(f), Some(at)) = (&self.on_right, cursor.position()) {
                        shell.publish(f(at + st.scrolled));
                        shell.capture_event();
                    }
                }
                e if is_up(e) => {
                    if let Some(play) = st.down.take()
                        && over
                        && play == on_play
                        && let Some(m) = if play { &self.play } else { &self.open }
                    {
                        shell.publish(m.clone());
                        shell.capture_event();
                    }
                }
                _ => {}
            }
        }
        st.hover.to = f32::from(over);
        st.on_play.to = f32::from(on_play);
        st.held.to = f32::from(st.down.is_some() && over);
        if let Some(now) = redraw_at(event) {
            let dt = st.clock.tick(now);
            let a = st.hover.step(dt, th::motion::CARD_HOVER);
            let b = st.on_play.step(dt, th::motion::HOVER_FADE);
            let c = st.held.step(dt, th::motion::PRESS);
            if a || b || c { shell.request_redraw() } else { st.clock.stop() }
        } else if st.hover.x != st.hover.to || st.on_play.x != st.on_play.to || st.held.x != st.held.to {
            shell.request_redraw();
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        r: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let Some(clip) = b.intersection(viewport) else { return };
        let st = tree.state.downcast_ref::<CardState>();
        let h = st.hover.y();
        let bg = th::fade(th::CARD_HOVER, h);
        if bg.a > 0.0 || self.focused {
            let mut q = quad(b, th::R_CARD);
            if self.focused {
                q.border = Border { color: th::TEXT, width: th::FOCUS_W, radius: th::R_CARD.into() };
            }
            r.fill_quad(q, th::mix(bg, th::CARD_HELD, st.held.y()));
        }
        let mut kids = layout.children();
        let art = kids.next().unwrap();
        self.art.as_widget().draw(&tree.children[0], r, theme, style, art, cursor, viewport);
        self.caption.as_widget().draw(&tree.children[1], r, theme, style, kids.next().unwrap(), cursor, viewport);
        let show = if self.playing { 1.0 } else { h };
        if self.play.is_some() && show > 0.0 {
            let at = self.button_at(art.bounds(), (1.0 - show) * th::S8);
            // Its own layer: images draw above quads of the same layer.
            r.with_layer(clip, |r| play_circle(r, at, show, st.on_play.y(), self.playing, clip));
        }
    }
    fn mouse_interaction(&self, _: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, _: &Renderer) -> mouse::Interaction {
        if self.open.is_some() && cursor.is_over(layout.bounds()) && cursor.is_over(*viewport) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }
    /// No overlay of its own: iced asks for one before it hands out events, and only here says how far all is scrolled.
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        _: Layout<'b>,
        _: &Renderer,
        _: &Rectangle,
        t: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        tree.state.downcast_mut::<CardState>().scrolled = t;
        None
    }
}

/// The accent circle with a dark play (or pause) glyph, at opacity `a`, 4% larger under the pointer.
fn play_circle(r: &mut Renderer, at: Rectangle, a: f32, hover: f32, playing: bool, clip: Rectangle) {
    let s = 1.0 + 0.04 * hover;
    r.with_transformation(around(at.center(), s), |r| {
        r.fill_quad(
            Quad {
                bounds: at,
                border: th::radius(at.width / 2.0),
                shadow: Shadow { color: th::fade(th::SHADOW_PLAY.color, a), ..th::SHADOW_PLAY },
                snap: false,
            },
            th::fade(th::mix(th::ACCENT, th::ACCENT_BRIGHT, hover), a),
        );
        let g = if playing { icon::PAUSE } else { icon::PLAY };
        glyph(r, g, true, at.width * th::PLAY_GLYPH, at.center(), th::fade(th::ACCENT_INK, a), clip);
    });
}

impl<'a> From<Card<'a>> for El<'a> {
    fn from(c: Card<'a>) -> Self {
        Element::new(c)
    }
}

// ---------------------------------------------------------------- slider

/// animate-ui's slider: a white thumb that grows while held, stretches along the track as it is thrown and
/// springs back; a press on the track glides the thumb there; a drag follows the pointer exactly.
pub struct Slider<'a> {
    value: f64,
    max: f64,
    change: Box<dyn Fn(f64) -> Message + 'a>,
    release: Option<Message>,
    width: Length,
    /// The thumb shows only under the pointer (the seek bar); otherwise always (volume).
    quiet: bool,
    enabled: bool,
}

pub fn slider<'a>(value: f64, max: f64, change: impl Fn(f64) -> Message + 'a) -> Slider<'a> {
    let max = if max.is_finite() && max > 0.0 { max } else { 1.0 };
    Slider { value: value.clamp(0.0, max), max, change: Box::new(change), release: None, width: Length::Fill, quiet: false, enabled: true }
}

impl Slider<'_> {
    pub fn on_release(mut self, m: Message) -> Self {
        self.release = Some(m);
        self
    }
    pub fn width(mut self, w: impl Into<Length>) -> Self {
        self.width = w.into();
        self
    }
    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    fn share(&self) -> f32 {
        (self.value / self.max) as f32
    }
}

#[derive(Debug)]
struct SliderState {
    /// Thumb centre as a share of the travel.
    pos: Spring,
    /// Extra thumb width, as a share of its size.
    stretch: Spring,
    size: Spring,
    hover: Ease,
    drag: bool,
    last: f32,
    clock: Clock,
}

impl SliderState {
    fn at(x: f32) -> Self {
        Self {
            pos: Spring::new(x, 400.0, 32.0),
            stretch: Spring::new(0.0, 400.0, 32.0),
            size: Spring::new(th::THUMB, 400.0, 32.0),
            hover: Ease::default(),
            drag: false,
            last: x,
            clock: Clock::default(),
        }
    }
}

/// Where a pointer at `x` puts the thumb, as a share of its travel inside `b`.
fn slider_share(b: Rectangle, x: f32) -> f32 {
    ((x - b.x - th::THUMB / 2.0) / (b.width - th::THUMB).max(1.0)).clamp(0.0, 1.0)
}

impl Widget<Message, Theme, Renderer> for Slider<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SliderState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(SliderState::at(self.share()))
    }
    fn diff(&self, tree: &mut Tree) {
        let st = tree.state.downcast_mut::<SliderState>();
        let x = self.share();
        if x != st.last {
            // Playback creeps: follow it exactly. A jump (a seek, a new song, mute) glides.
            if (x - st.last).abs() < th::SLIDER_JUMP && !st.pos.moving(0.002) && !st.drag {
                st.pos.snap(x);
            } else if !st.drag {
                st.pos.to = x;
            }
            st.last = x;
        }
    }
    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Fixed(th::SLIDER_H))
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, self.width, th::SLIDER_H)
    }
    fn operate(&mut self, _: &mut Tree, layout: Layout<'_>, _: &Renderer, op: &mut dyn widget::Operation) {
        op.custom(None, layout.bounds(), &mut (if self.quiet { "seek" } else { "volume" }));
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let st = tree.state.downcast_mut::<SliderState>();
        if is_lost(event) {
            st.drag = false;
            st.size.to = th::THUMB;
            st.stretch.to = 0.0;
        }
        let b = layout.bounds();
        let over = self.enabled && cursor.is_over(b);
        match event {
            e if is_down(e) && (over) => {
                if let Some(p) = cursor.position() {
                    let x = slider_share(b, p.x);
                    st.drag = true;
                    st.pos.to = x;
                    st.stretch.to = if (x - st.pos.x).abs() * b.width > th::THUMB { th::THUMB_STRETCH } else { 0.0 };
                    st.size.to = th::THUMB_HELD;
                    st.last = x;
                    shell.publish((self.change)(f64::from(x) * self.max));
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            e if is_move(e) && st.drag => {
                if let Some(p) = cursor.land().position() {
                    let x = slider_share(b, p.x);
                    let moved = (x - st.pos.x).abs() * b.width;
                    st.pos.snap(x);
                    st.stretch.to = (moved / th::THUMB).min(1.0) * th::THUMB_STRETCH;
                    st.last = x;
                    shell.publish((self.change)(f64::from(x) * self.max));
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            e if is_up(e) && (st.drag) => {
                st.drag = false;
                st.size.to = th::THUMB;
                st.stretch.to = 0.0;
                if let Some(m) = &self.release {
                    shell.publish(m.clone());
                }
                shell.request_redraw();
            }
            _ => {}
        }
        st.hover.to = f32::from(over || st.drag);
        if let Some(now) = redraw_at(event) {
            let dt = st.clock.tick(now);
            let mut on = st.pos.step(dt, 0.0005);
            // Once the thumb has caught up the stretch lets go.
            if !on {
                st.stretch.to = 0.0;
            }
            on |= st.stretch.step(dt, 0.001);
            on |= st.size.step(dt, 0.01);
            on |= st.hover.step(dt, th::motion::HOVER_FADE);
            if on { shell.request_redraw() } else { st.clock.stop() }
        } else if st.hover.x != st.hover.to || st.pos.moving(0.0005) {
            shell.request_redraw();
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        r: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let st = tree.state.downcast_ref::<SliderState>();
        let b = layout.bounds();
        let h = st.hover.y();
        let cy = b.center_y();
        // The track sits inside the thumb's travel, so the thumb never overhangs a full or empty bar.
        let shown = if self.quiet { h } else { 1.0 };
        let inset = if self.quiet { 0.0 } else { th::THUMB / 2.0 - th::TRACK_H / 2.0 };
        let cx = b.x + th::THUMB / 2.0 + st.pos.x * (b.width - th::THUMB);
        let track = Rectangle::new(Point::new(b.x + inset, cy - th::TRACK_H / 2.0), Size::new(b.width - 2.0 * inset, th::TRACK_H));
        let a = if self.enabled { 1.0 } else { th::DISABLED };
        r.fill_quad(quad(track, th::TRACK_H / 2.0), th::fade(th::RAIL, a));
        // With no thumb showing the fill runs the bar's whole width; as the thumb appears its end meets the thumb.
        let plain = track.x + st.pos.x * track.width;
        let end = plain + (cx - plain) * shown;
        let fill = Rectangle { width: (end - track.x).max(0.0), ..track };
        if fill.width > 0.0 {
            let c = if self.quiet { th::mix(th::TEXT, th::ACCENT, h) } else { th::TEXT };
            r.fill_quad(quad(fill, th::TRACK_H / 2.0), th::fade(c, a));
        }
        if shown > 0.0 {
            let d = st.size.x * if self.quiet { 0.75 + 0.25 * h } else { 1.0 };
            let w = d * (1.0 + st.stretch.x.max(0.0));
            let thumb = Rectangle::new(Point::new(cx - w / 2.0, cy - d / 2.0), Size::new(w, d));
            r.fill_quad(
                Quad {
                    bounds: thumb,
                    border: th::radius(d / 2.0),
                    shadow: Shadow { color: th::fade(th::SHADOW_THUMB.color, shown), ..th::SHADOW_THUMB },
                    snap: false,
                },
                th::fade(th::KNOB_ON, shown * a),
            );
        }
    }
    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, _: &Rectangle, _: &Renderer) -> mouse::Interaction {
        let st = tree.state.downcast_ref::<SliderState>();
        if st.drag || (self.enabled && cursor.is_over(layout.bounds())) { mouse::Interaction::Pointer } else { mouse::Interaction::None }
    }
}

impl<'a> From<Slider<'a>> for El<'a> {
    fn from(s: Slider<'a>) -> Self {
        Element::new(s)
    }
}

// ---------------------------------------------------------------- tabs

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabsLook {
    /// A grey box with the chosen option raised in it.
    Segment,
    /// Spotify's filter chips: every option is a grey pill, the chosen one white.
    Chips,
}

/// Options with one highlight that slides between them (animate-ui's tabs: spring 300 / 30).
pub struct Tabs {
    labels: Vec<String>,
    on: Vec<Option<Message>>,
    sel: usize,
    look: TabsLook,
}

pub fn tabs<S: Into<String>>(options: impl IntoIterator<Item = (S, Option<Message>)>, sel: usize, look: TabsLook) -> Tabs {
    let (labels, on) = options.into_iter().map(|(l, m)| (l.into(), m)).unzip();
    Tabs { labels, on, sel, look }
}

impl Tabs {
    fn ty(&self) -> Type {
        th::BUTTON_SM
    }
    fn height(&self) -> f32 {
        match self.look {
            TabsLook::Segment => th::SEGMENT_H,
            TabsLook::Chips => th::CHIP_TAB_H,
        }
    }
    fn pad(&self) -> f32 {
        th::S12
    }
    fn gap(&self) -> f32 {
        match self.look {
            TabsLook::Segment => 0.0,
            TabsLook::Chips => th::S8,
        }
    }
    fn edge(&self) -> f32 {
        match self.look {
            TabsLook::Segment => th::S2,
            TabsLook::Chips => 0.0,
        }
    }
}

type Para = <Renderer as core_text::Renderer>::Paragraph;

#[derive(Default)]
struct TabsState {
    paras: Vec<core_text::paragraph::Plain<Para>>,
    labels: Vec<String>,
    /// Left and width of each option.
    spots: Vec<(f32, f32)>,
    x: Option<(Spring, Spring)>,
    sel: usize,
    hover: Vec<Ease>,
    down: Option<usize>,
    clock: Clock,
}

impl Widget<Message, Theme, Renderer> for Tabs {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<TabsState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(TabsState::default())
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Fixed(self.height()))
    }
    fn layout(&mut self, tree: &mut Tree, _: &Renderer, _: &layout::Limits) -> layout::Node {
        let ty = self.ty();
        let st = tree.state.downcast_mut::<TabsState>();
        if st.labels != self.labels {
            st.paras = self
                .labels
                .iter()
                .map(|l| {
                    core_text::paragraph::Plain::new(core_text::Text {
                        content: l.clone(),
                        bounds: Size::new(f32::INFINITY, ty.line),
                        size: Pixels(ty.size),
                        line_height: LineHeight::Absolute(Pixels(ty.line)),
                        font: ty.font,
                        align_x: core_text::Alignment::Left,
                        align_y: alignment::Vertical::Top,
                        shaping: Shaping::Advanced,
                        wrapping: Wrapping::None,
                    })
                })
                .collect();
            st.labels.clone_from(&self.labels);
            st.hover = vec![Ease::default(); self.labels.len()];
            st.x = None;
        }
        let mut x = self.edge();
        st.spots.clear();
        for p in &st.paras {
            let w = p.raw().min_bounds().width.ceil() + 2.0 * self.pad();
            st.spots.push((x, w));
            x += w + self.gap();
        }
        let width = (x - self.gap() + self.edge()).max(0.0);
        match (st.spots.get(self.sel).copied(), &mut st.x) {
            (Some((sx, sw)), Some((a, b))) => {
                a.to = sx;
                b.to = sw;
            }
            (Some((sx, sw)), none) => *none = Some((Spring::new(sx, 300.0, 30.0), Spring::new(sw, 300.0, 30.0))),
            // Nothing chosen: no highlight.
            (None, x) => *x = None,
        }
        st.sel = self.sel;
        layout::Node::new(Size::new(width, self.height()))
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let st = tree.state.downcast_mut::<TabsState>();
        if is_lost(event) {
            st.down = None;
        }
        let b = layout.bounds();
        let hit = cursor.position_over(b).and_then(|p| st.spots.iter().position(|&(x, w)| (x..x + w).contains(&(p.x - b.x))));
        match event {
            e if is_down(e) && (hit.is_some()) => {
                st.down = hit;
                shell.capture_event();
            }
            e if is_up(e) => {
                if let Some(i) = st.down.take()
                    && hit == Some(i)
                    && let Some(m) = self.on.get(i).cloned().flatten()
                {
                    shell.publish(m);
                    shell.capture_event();
                }
            }
            _ => {}
        }
        for (i, h) in st.hover.iter_mut().enumerate() {
            h.to = f32::from(hit == Some(i));
        }
        let still = st.hover.iter().all(|h| h.x == h.to) && st.x.is_none_or(|(a, b)| !a.moving(0.05) && !b.moving(0.05));
        if let Some(now) = redraw_at(event) {
            if still {
                st.clock.stop();
                return;
            }
            let dt = st.clock.tick(now);
            if let Some((a, b)) = &mut st.x {
                a.step(dt, 0.05);
                b.step(dt, 0.05);
            }
            for h in &mut st.hover {
                h.step(dt, th::motion::HOVER_FADE);
            }
            shell.request_redraw();
        } else if !still {
            shell.request_redraw();
        }
    }
    fn draw(&self, tree: &Tree, r: &mut Renderer, _: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, viewport: &Rectangle) {
        let st = tree.state.downcast_ref::<TabsState>();
        let b = layout.bounds();
        let (e, h) = (self.edge(), self.height());
        let radius = match self.look {
            TabsLook::Segment => th::R_SEGMENT,
            TabsLook::Chips => h / 2.0,
        };
        let spot = |x: f32, w: f32| Rectangle::new(Point::new(b.x + x, b.y + e), Size::new(w, h - 2.0 * e));
        match self.look {
            TabsLook::Segment => r.fill_quad(quad(b, th::R_ICON_BUTTON), th::FILL_1),
            TabsLook::Chips => {
                for (&(x, w), hv) in st.spots.iter().zip(&st.hover) {
                    r.fill_quad(quad(spot(x, w), radius), th::mix(th::FILL_2, th::FILL_3, hv.y()));
                }
            }
        }
        let (ind, ink) = match self.look {
            TabsLook::Segment => (th::FILL_3, th::TEXT),
            TabsLook::Chips => (th::TEXT, th::INVERSE),
        };
        if let Some((x, w)) = st.x {
            r.fill_quad(quad(spot(x.x, w.x), radius), ind);
        }
        let ty = self.ty();
        for (i, (p, &(px, pw))) in st.paras.iter().zip(&st.spots).enumerate() {
            // The label takes the highlight's ink by how much of it the highlight covers.
            let cover = st.x.map_or(0.0, |(x, w)| ((x.x + w.x).min(px + pw) - x.x.max(px)).max(0.0) / pw);
            let rest = th::mix(if self.look == TabsLook::Chips { th::TEXT } else { th::TEXT_2 }, th::TEXT, st.hover[i].y());
            let at = Point::new(b.x + px + self.pad(), b.y + (h - ty.line) / 2.0);
            r.fill_paragraph(p.raw(), at, th::mix(rest, ink, cover.min(1.0)), *viewport);
        }
    }
    fn mouse_interaction(&self, _: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, _: &Rectangle, _: &Renderer) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) { mouse::Interaction::Pointer } else { mouse::Interaction::None }
    }
}

impl<'a> From<Tabs> for El<'a> {
    fn from(t: Tabs) -> Self {
        Element::new(t)
    }
}

// ---------------------------------------------------------------- switch

/// animate-ui's switch: the knob springs across (stiffness 300, damping 25) and stretches by 3/16 while held.
pub struct Switch {
    on: bool,
    press: Option<Message>,
}

pub fn switch(on: bool, press: Option<Message>) -> Switch {
    Switch { on, press }
}

#[derive(Debug)]
struct SwitchState {
    x: Spring,
    wide: Spring,
    down: bool,
    clock: Clock,
}

impl Widget<Message, Theme, Renderer> for Switch {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SwitchState>()
    }
    fn state(&self) -> tree::State {
        let x = f32::from(self.on);
        tree::State::new(SwitchState { x: Spring::new(x, 300.0, 25.0), wide: Spring::new(0.0, 300.0, 25.0), down: false, clock: Clock::default() })
    }
    fn diff(&self, tree: &mut Tree) {
        tree.state.downcast_mut::<SwitchState>().x.to = f32::from(self.on);
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(th::TOGGLE_W), Length::Fixed(th::TOGGLE_H))
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, _: &layout::Limits) -> layout::Node {
        layout::Node::new(Size::new(th::TOGGLE_W, th::TOGGLE_H))
    }
    fn operate(&mut self, _: &mut Tree, layout: Layout<'_>, _: &Renderer, op: &mut dyn widget::Operation) {
        op.custom(None, layout.bounds(), &mut "switch");
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let st = tree.state.downcast_mut::<SwitchState>();
        if is_lost(event) {
            st.down = false;
            st.wide.to = 0.0;
        }
        let over = self.press.is_some() && cursor.is_over(layout.bounds());
        match event {
            e if is_down(e) && (over) => {
                st.down = true;
                st.wide.to = 1.0;
                shell.capture_event();
            }
            e if is_up(e) && (st.down) => {
                st.down = false;
                st.wide.to = 0.0;
                if over && let Some(m) = &self.press {
                    shell.publish(m.clone());
                    shell.capture_event();
                }
            }
            _ => {}
        }
        let moving = st.x.moving(0.002) || st.wide.moving(0.002);
        if let Some(now) = redraw_at(event) {
            if moving {
                let dt = st.clock.tick(now);
                st.x.step(dt, 0.002);
                st.wide.step(dt, 0.002);
                shell.request_redraw();
            } else {
                st.clock.stop();
            }
        } else if moving {
            shell.request_redraw();
        }
    }
    fn draw(&self, tree: &Tree, r: &mut Renderer, _: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, _: &Rectangle) {
        let st = tree.state.downcast_ref::<SwitchState>();
        let b = layout.bounds();
        let a = if self.press.is_some() { 1.0 } else { th::DISABLED };
        let x = st.x.x.clamp(0.0, 1.0);
        r.fill_quad(quad(b, b.height / 2.0), th::fade(th::mix(th::FILL_3, th::ACCENT, x), a));
        let pad = (th::TOGGLE_H - th::TOGGLE_KNOB) / 2.0;
        let w = th::TOGGLE_KNOB + st.wide.x.max(0.0) * th::TOGGLE_KNOB * 3.0 / 16.0;
        let kx = b.x + pad + st.x.x.clamp(-0.05, 1.05) * (b.width - 2.0 * pad - w);
        let knob = Rectangle::new(Point::new(kx, b.y + pad), Size::new(w, th::TOGGLE_KNOB));
        r.fill_quad(Quad { bounds: knob, border: th::radius(th::TOGGLE_KNOB / 2.0), shadow: th::SHADOW_THUMB, snap: false }, th::fade(th::KNOB_ON, a));
    }
    fn mouse_interaction(&self, _: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, _: &Rectangle, _: &Renderer) -> mouse::Interaction {
        if self.press.is_some() && cursor.is_over(layout.bounds()) { mouse::Interaction::Pointer } else { mouse::Interaction::None }
    }
}

impl<'a> From<Switch> for El<'a> {
    fn from(s: Switch) -> Self {
        Element::new(s)
    }
}

// ---------------------------------------------------------------- heart

/// React Bits' PulseHeart: how far the heart has shrunk at `t` (0..1 of the pulse). 1 is smallest, below 0 is past
/// full size. It contracts over the first 40%, then springs out past its size and settles.
pub(crate) fn pulse(t: f32) -> f32 {
    const OUT: f32 = 0.4;
    const OVER: f32 = 1.7;
    if t < OUT {
        1.0 - (1.0 - t / OUT).powi(3)
    } else {
        let k = (t - OUT) / (1.0 - OUT) - 1.0;
        1.0 - (1.0 + (OVER + 1.0) * k.powi(3) + OVER * k * k)
    }
}

/// The like button.
pub struct Heart {
    liked: bool,
    on: Option<Message>,
    size: f32,
    hit: f32,
    fade: f32,
}

pub fn heart(liked: bool, on: Option<Message>, size: f32, hit: f32) -> Heart {
    Heart { liked, on, size, hit, fade: 1.0 }
}

impl Heart {
    pub fn fade(mut self, a: f32) -> Self {
        self.fade = a;
        self
    }
}

#[derive(Debug)]
struct HeartState {
    liked: bool,
    /// Seconds into the pulse, while it runs.
    t: Option<f32>,
    hover: Ease,
    held: Ease,
    down: bool,
    clock: Clock,
}

impl Widget<Message, Theme, Renderer> for Heart {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<HeartState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(HeartState { liked: self.liked, t: None, hover: Ease::default(), held: Ease::default(), down: false, clock: Clock::default() })
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.hit), Length::Fixed(self.hit))
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, _: &layout::Limits) -> layout::Node {
        layout::Node::new(Size::new(self.hit, self.hit))
    }
    fn operate(&mut self, _: &mut Tree, layout: Layout<'_>, _: &Renderer, op: &mut dyn widget::Operation) {
        op.custom(None, layout.bounds(), &mut "heart");
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let st = tree.state.downcast_mut::<HeartState>();
        if is_lost(event) {
            st.down = false;
        }
        let over = self.on.is_some() && cursor.is_over(layout.bounds());
        match event {
            e if is_down(e) && (over) => {
                st.down = true;
                shell.capture_event();
            }
            e if is_up(e) && (st.down) => {
                st.down = false;
                if over && let Some(m) = &self.on {
                    st.t = Some(0.0);
                    shell.publish(m.clone());
                }
                shell.capture_event();
            }
            _ => {}
        }
        if st.liked != self.liked && st.t.is_none() {
            // Another song in the same place, or a like from somewhere else: no pulse.
            st.liked = self.liked;
            shell.request_redraw();
        }
        st.hover.to = f32::from(over);
        st.held.to = f32::from(st.down && over);
        if let Some(now) = redraw_at(event) {
            let dt = st.clock.tick(now);
            let mut on = st.hover.step(dt, th::motion::HOVER_FADE) | st.held.step(dt, th::motion::PRESS);
            if let Some(t) = &mut st.t {
                *t += dt;
                if *t >= th::motion::HEART * 0.4 {
                    st.liked = self.liked;
                }
                on = true;
                if *t >= th::motion::HEART {
                    st.t = None;
                }
            }
            if on { shell.request_redraw() } else { st.clock.stop() }
        } else if st.t.is_some() || st.hover.x != st.hover.to || st.held.x != st.held.to {
            shell.request_redraw();
        }
    }
    fn draw(&self, tree: &Tree, r: &mut Renderer, _: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, viewport: &Rectangle) {
        let st = tree.state.downcast_ref::<HeartState>();
        let b = layout.bounds();
        let s = st.t.map_or(0.0, |t| pulse(t / th::motion::HEART));
        let scale = (1.0 - (1.0 - th::HEART_DOT) * s) * (1.0 - (1.0 - th::motion::PRESS_SCALE) * st.held.y());
        let color = if st.liked { th::HEART } else { th::mix(th::TEXT_2, th::TEXT, st.hover.y()) };
        let a = self.fade * if self.on.is_some() { 1.0 } else { th::DISABLED };
        r.with_transformation(around(b.center(), scale), |r| {
            glyph(r, icon::HEART, st.liked, self.size, b.center(), th::fade(color, a), *viewport);
        });
    }
    fn mouse_interaction(&self, _: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, _: &Rectangle, _: &Renderer) -> mouse::Interaction {
        if self.on.is_some() && cursor.is_over(layout.bounds()) { mouse::Interaction::Pointer } else { mouse::Interaction::None }
    }
}

impl<'a> From<Heart> for El<'a> {
    fn from(h: Heart) -> Self {
        Element::new(h)
    }
}

// ---------------------------------------------------------------- play / pause

/// The round play button: its glyph shrinks away as the other grows in.
pub struct PlayPause {
    playing: bool,
    d: f32,
    size: f32,
    accent: bool,
    on: Message,
}

pub fn play_pause(playing: bool, d: f32, size: f32, accent: bool, on: Message) -> PlayPause {
    PlayPause { playing, d, size, accent, on }
}

#[derive(Debug)]
struct PlayState {
    mix: Ease,
    hover: Ease,
    held: Ease,
    down: bool,
    clock: Clock,
}

impl Widget<Message, Theme, Renderer> for PlayPause {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PlayState>()
    }
    fn state(&self) -> tree::State {
        let x = f32::from(self.playing);
        tree::State::new(PlayState { mix: Ease { x, to: x }, hover: Ease::default(), held: Ease::default(), down: false, clock: Clock::default() })
    }
    fn diff(&self, tree: &mut Tree) {
        tree.state.downcast_mut::<PlayState>().mix.to = f32::from(self.playing);
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.d), Length::Fixed(self.d))
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, _: &layout::Limits) -> layout::Node {
        layout::Node::new(Size::new(self.d, self.d))
    }
    fn operate(&mut self, _: &mut Tree, layout: Layout<'_>, _: &Renderer, op: &mut dyn widget::Operation) {
        op.custom(None, layout.bounds(), &mut "play");
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let st = tree.state.downcast_mut::<PlayState>();
        if is_lost(event) {
            st.down = false;
        }
        let over = cursor.is_over(layout.bounds());
        match event {
            e if is_down(e) && (over) => {
                st.down = true;
                shell.capture_event();
            }
            e if is_up(e) && (st.down) => {
                st.down = false;
                if over {
                    shell.publish(self.on.clone());
                }
                shell.capture_event();
            }
            _ => {}
        }
        st.hover.to = f32::from(over);
        st.held.to = f32::from(st.down && over);
        if let Some(now) = redraw_at(event) {
            let dt = st.clock.tick(now);
            let a = st.mix.step(dt, th::motion::MORPH);
            let b = st.hover.step(dt, th::motion::HOVER_FADE);
            let c = st.held.step(dt, th::motion::PRESS);
            if a || b || c { shell.request_redraw() } else { st.clock.stop() }
        } else if st.mix.x != st.mix.to || st.hover.x != st.hover.to || st.held.x != st.held.to {
            shell.request_redraw();
        }
    }
    fn draw(&self, tree: &Tree, r: &mut Renderer, _: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, viewport: &Rectangle) {
        let st = tree.state.downcast_ref::<PlayState>();
        let b = layout.bounds();
        let h = st.hover.y();
        let (bg, ink) = if self.accent { (th::mix(th::ACCENT, th::ACCENT_BRIGHT, h), th::ACCENT_INK) } else { (th::TEXT, th::INVERSE) };
        let s = (1.0 + 0.04 * h) * (1.0 - 0.06 * st.held.y());
        r.with_transformation(around(b.center(), s), |r| {
            r.fill_quad(quad(b, b.width / 2.0), bg);
            let (pause, play) = (st.mix.x, 1.0 - st.mix.x);
            for (g, a) in [(icon::PAUSE, pause), (icon::PLAY, play)] {
                if a > 0.02 {
                    glyph(r, g, true, self.size * (0.5 + 0.5 * a), b.center(), th::fade(ink, a), *viewport);
                }
            }
        });
    }
    fn mouse_interaction(&self, _: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, _: &Rectangle, _: &Renderer) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) { mouse::Interaction::Pointer } else { mouse::Interaction::None }
    }
}

impl<'a> From<PlayPause> for El<'a> {
    fn from(p: PlayPause) -> Self {
        Element::new(p)
    }
}

// ---------------------------------------------------------------- carousel

/// One shelf of cards that scrolls sideways: a trackpad (or Shift + wheel) moves it exactly, the round arrows that
/// fade in at its ends glide it by a page, and its edges fade out where there is more.
pub struct Carousel<'a> {
    row: El<'a>,
    /// Card pitch (a card and its gap) and how many there are.
    pitch: f32,
    n: usize,
    /// Keyboard focus on this card: keep it in view.
    focus: Option<usize>,
    /// What the shelf sits on (its edges fade to this).
    ground: Color,
    /// Middle of the artwork, for the arrows.
    arrow_y: f32,
}

pub fn carousel<'a>(row: El<'a>, pitch: f32, n: usize, focus: Option<usize>, arrow_y: f32) -> Carousel<'a> {
    Carousel { row, pitch, n, focus, ground: th::PANEL, arrow_y }
}

#[derive(Debug)]
struct CarouselState {
    x: Spring,
    left: Ease,
    right: Ease,
    hot: [Ease; 2],
    down: Option<usize>,
    focus: Option<usize>,
    shift: bool,
    clock: Clock,
}

impl Carousel<'_> {
    fn arrows(&self, b: Rectangle) -> [Rectangle; 2] {
        let d = th::SHELF_ARROW;
        let y = b.y + self.arrow_y - d / 2.0;
        [Rectangle::new(Point::new(b.x + th::S8, y), Size::new(d, d)), Rectangle::new(Point::new(b.x + b.width - d - th::S16, y), Size::new(d, d))]
    }
}

/// Where the arrow takes a shelf: a page on (or back) from `x`, landing on a whole card, inside `max`.
pub(crate) fn page_to(x: f32, view: f32, pitch: f32, max: f32, dir: f32) -> f32 {
    let per = (view / pitch).floor().max(1.0);
    let card = (x / pitch).round();
    ((card + dir * per) * pitch).clamp(0.0, max)
}

impl Widget<Message, Theme, Renderer> for Carousel<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<CarouselState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(CarouselState {
            x: Spring::new(0.0, 170.0, 26.0),
            left: Ease::default(),
            right: Ease::default(),
            hot: [Ease::default(); 2],
            down: None,
            focus: None,
            shift: false,
            clock: Clock::default(),
        })
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.row)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.row));
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }
    fn layout(&mut self, tree: &mut Tree, r: &Renderer, limits: &layout::Limits) -> layout::Node {
        let l = layout::Limits::new(Size::ZERO, Size::new(f32::INFINITY, limits.max().height));
        let row = self.row.as_widget_mut().layout(&mut tree.children[0], r, &l);
        let size = Size::new(limits.max().width, row.size().height);
        let max = (row.size().width - size.width).max(0.0);
        let st = tree.state.downcast_mut::<CarouselState>();
        st.x.to = st.x.to.clamp(0.0, max);
        if st.focus != self.focus {
            st.focus = self.focus;
            if let Some(i) = self.focus.filter(|&i| i < self.n) {
                let (lo, hi) = (i as f32 * self.pitch, (i + 1) as f32 * self.pitch);
                if lo < st.x.to {
                    st.x.to = lo;
                } else if hi > st.x.to + size.width {
                    st.x.to = (hi - size.width).min(max);
                }
            }
        }
        layout::Node::with_children(size, vec![row])
    }
    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, r: &Renderer, op: &mut dyn widget::Operation) {
        op.traverse(&mut |op| self.row.as_widget_mut().operate(&mut tree.children[0], layout.children().next().unwrap(), r, op));
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        r: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let row = layout.children().next().unwrap();
        let max = (row.bounds().width - b.width).max(0.0);
        let st = tree.state.downcast_mut::<CarouselState>();
        if is_lost(event) {
            st.down = None;
        }
        let over = cursor.is_over(b) && cursor.is_over(*viewport);
        let (can_l, can_r) = (st.x.to > 1.0, st.x.to < max - 1.0);
        let arrows = self.arrows(b);
        let hit = [can_l, can_r].iter().zip(arrows).position(|(&can, a)| can && over && cursor.is_over(a));
        match event {
            e if is_down(e) && (hit.is_some()) => {
                st.down = hit;
                shell.capture_event();
            }
            e if is_up(e) && (st.down.is_some()) => {
                if st.down.take() == hit
                    && let Some(i) = hit
                {
                    st.x.to = page_to(st.x.to, b.width, self.pitch, max, if i == 0 { -1.0 } else { 1.0 });
                }
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => st.shift = m.shift(),
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if over && max > 0.0 => {
                let (dx, dy) = match *delta {
                    mouse::ScrollDelta::Lines { x, y } => (x * th::WHEEL_LINE, y * th::WHEEL_LINE),
                    mouse::ScrollDelta::Pixels { x, y } => (x, y),
                };
                // Shift turns the wheel sideways (macOS has done it already). Without it an up-down scroll is the page's.
                let dx = if st.shift && dx == 0.0 { dy } else { dx };
                if dx.abs() > dy.abs() || (st.shift && dx != 0.0) {
                    st.x.snap((st.x.x - dx).clamp(0.0, max));
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            _ => {}
        }
        st.left.to = f32::from(over && can_l);
        st.right.to = f32::from(over && can_r);
        for (i, h) in st.hot.iter_mut().enumerate() {
            h.to = f32::from(hit == Some(i));
        }
        let still = !st.x.moving(0.1) && st.left.x == st.left.to && st.right.x == st.right.to && st.hot.iter().all(|h| h.x == h.to);
        if let Some(now) = redraw_at(event) {
            if still {
                st.clock.stop();
            } else {
                let dt = st.clock.tick(now);
                st.x.step(dt, 0.1);
                st.left.step(dt, th::motion::CARD_HOVER);
                st.right.step(dt, th::motion::CARD_HOVER);
                for h in &mut st.hot {
                    h.step(dt, th::motion::HOVER_FADE);
                }
                shell.request_redraw();
            }
        } else if !still {
            shell.request_redraw();
        }
        if shell.is_event_captured() {
            return;
        }
        // An arrow sits on top: the card under it does not light up.
        let off = Vector::new(st.x.x, 0.0);
        let cursor = if over && hit.is_none() { cursor + off } else { mouse::Cursor::Unavailable };
        let view = Rectangle { x: b.x + off.x, ..b };
        self.row.as_widget_mut().update(&mut tree.children[0], event, row, cursor, r, clipboard, shell, &view);
    }
    fn draw(
        &self,
        tree: &Tree,
        r: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let Some(clip) = b.intersection(viewport) else { return };
        let st = tree.state.downcast_ref::<CarouselState>();
        let row = layout.children().next().unwrap();
        let max = (row.bounds().width - b.width).max(0.0);
        let off = Vector::new(st.x.x, 0.0);
        let view = Rectangle { x: clip.x + off.x, ..clip };
        r.with_layer(clip, |r| {
            r.with_translation(-off, |r| self.row.as_widget().draw(&tree.children[0], r, theme, style, row, cursor + off, &view));
        });
        if max <= 0.0 {
            return;
        }
        let edge = |on: bool, share: f32| if on { share.min(1.0) } else { 0.0 };
        let (fl, fr) = (edge(true, st.x.x / th::SHELF_FADE), edge(true, (max - st.x.x) / th::SHELF_FADE));
        r.with_layer(clip, |r| {
            for (a, right) in [(fl, false), (fr, true)] {
                if a <= 0.01 {
                    continue;
                }
                let w = th::SHELF_FADE;
                let at = Rectangle::new(Point::new(if right { b.x + b.width - w } else { b.x }, b.y), Size::new(w, b.height));
                let (c0, c1) = (th::fade(self.ground, a), th::fade(self.ground, 0.0));
                let (from, to) = if right { (c1, c0) } else { (c0, c1) };
                r.fill_quad(quad(at, 0.0), Background::from(iced::gradient::Linear::new(iced::Radians(90f32.to_radians())).add_stop(0.0, from).add_stop(1.0, to)));
            }
            for (i, a) in self.arrows(b).into_iter().enumerate() {
                let show = [st.left, st.right][i].y();
                if show <= 0.01 {
                    continue;
                }
                let hot = st.hot[i].y();
                r.with_transformation(around(a.center(), (0.8 + 0.2 * show) * (1.0 + 0.04 * hot)), |r| {
                    r.fill_quad(
                        Quad {
                            bounds: a,
                            border: th::radius(a.width / 2.0),
                            shadow: Shadow { color: th::fade(th::SHADOW_PLAY.color, show), ..th::SHADOW_PLAY },
                            snap: false,
                        },
                        th::fade(th::mix(th::SOLID_2, th::SOLID_3, hot), show),
                    );
                    let g = if i == 0 { icon::CARET_LEFT } else { icon::CARET_RIGHT };
                    glyph(r, g, false, th::ICON_SM, a.center(), th::fade(th::TEXT, show), clip);
                });
            }
        });
    }
    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, r: &Renderer) -> mouse::Interaction {
        let b = layout.bounds();
        if !cursor.is_over(b) || !cursor.is_over(*viewport) {
            return mouse::Interaction::None;
        }
        let st = tree.state.downcast_ref::<CarouselState>();
        let shown = [st.left.to > 0.0, st.right.to > 0.0];
        if self.arrows(b).into_iter().zip(shown).any(|(a, on)| on && cursor.is_over(a)) {
            return mouse::Interaction::Pointer;
        }
        let off = Vector::new(st.x.x, 0.0);
        let view = Rectangle { x: b.x + off.x, ..b };
        self.row.as_widget().mouse_interaction(&tree.children[0], layout.children().next().unwrap(), cursor + off, &view, r)
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        r: &Renderer,
        viewport: &Rectangle,
        t: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let x = tree.state.downcast_ref::<CarouselState>().x.x;
        self.row.as_widget_mut().overlay(&mut tree.children[0], layout.children().next().unwrap(), r, viewport, t - Vector::new(x, 0.0))
    }
}

impl<'a> From<Carousel<'a>> for El<'a> {
    fn from(c: Carousel<'a>) -> Self {
        Element::new(c)
    }
}

// ---------------------------------------------------------------- page change

/// The page area: when `key` changes the new page fades in from the panel colour and rises a few px.
pub struct Enter<'a> {
    content: El<'a>,
    key: u64,
    ground: Color,
    rise: f32,
}

pub fn enter<'a>(content: impl Into<El<'a>>, key: u64, ground: Color) -> Enter<'a> {
    Enter { content: content.into(), key, ground, rise: th::motion::PAGE_RISE }
}

#[derive(Debug)]
struct EnterState {
    key: u64,
    t: Ease,
    clock: Clock,
}

impl Widget<Message, Theme, Renderer> for Enter<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<EnterState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(EnterState { key: self.key, t: Ease { x: 1.0, to: 1.0 }, clock: Clock::default() })
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        let st = tree.state.downcast_mut::<EnterState>();
        if st.key != self.key {
            st.key = self.key;
            st.t.x = 0.0;
            // A new page starts with fresh widgets: no hover or scroll left over from the last one.
            tree.children = vec![Tree::new(&self.content)];
        } else {
            tree.diff_children(std::slice::from_ref(&self.content));
        }
    }
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn layout(&mut self, tree: &mut Tree, r: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], r, limits)
    }
    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, r: &Renderer, op: &mut dyn widget::Operation) {
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, r, op);
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        r: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, r, clipboard, shell, viewport);
        let st = tree.state.downcast_mut::<EnterState>();
        if st.t.x < 1.0 {
            if let Some(now) = redraw_at(event) {
                let dt = st.clock.tick(now);
                if !st.t.step(dt, th::motion::PAGE) {
                    st.clock.stop();
                }
            }
            shell.request_redraw();
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        r: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let st = tree.state.downcast_ref::<EnterState>();
        let e = th::motion::out(st.t.x);
        let content = |r: &mut Renderer| self.content.as_widget().draw(&tree.children[0], r, theme, style, layout, cursor, viewport);
        if st.t.x >= 1.0 {
            content(r);
            return;
        }
        r.with_translation(Vector::new(0.0, (1.0 - e) * self.rise), content);
        let b = layout.bounds();
        r.with_layer(b, |r| r.fill_quad(quad(b, 0.0), th::fade(self.ground, 1.0 - e)));
    }
    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, r: &Renderer) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, r)
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        r: &Renderer,
        viewport: &Rectangle,
        t: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout, r, viewport, t)
    }
}

impl<'a> From<Enter<'a>> for El<'a> {
    fn from(e: Enter<'a>) -> Self {
        Element::new(e)
    }
}

// ---------------------------------------------------------------- lyrics

/// Synced lyrics that scroll on a spring to keep the sung line a third of the way down (Apple Music). A wheel or
/// trackpad scroll looks around freely; the list goes back to the song a few seconds after it stops.
pub struct Lyrics<'a> {
    lines: Vec<El<'a>>,
    current: Option<usize>,
    gap: f32,
}

pub fn lyrics<'a>(lines: Vec<El<'a>>, current: Option<usize>, gap: f32) -> Lyrics<'a> {
    Lyrics { lines, current, gap }
}

#[derive(Debug)]
struct LyricsState {
    y: Spring,
    current: Option<usize>,
    /// Looking around until then.
    free: Option<Instant>,
    placed: bool,
    clock: Clock,
}

impl Widget<Message, Theme, Renderer> for Lyrics<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<LyricsState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(LyricsState { y: Spring::new(0.0, 90.0, 18.0), current: None, free: None, placed: false, clock: Clock::default() })
    }
    fn children(&self) -> Vec<Tree> {
        self.lines.iter().map(Tree::new).collect()
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.lines);
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }
    fn layout(&mut self, tree: &mut Tree, r: &Renderer, limits: &layout::Limits) -> layout::Node {
        let size = limits.max();
        let l = layout::Limits::new(Size::ZERO, Size::new(size.width, f32::INFINITY));
        let mut y = 0.0;
        let mut nodes = Vec::with_capacity(self.lines.len());
        for (line, t) in self.lines.iter_mut().zip(&mut tree.children) {
            let n = line.as_widget_mut().layout(t, r, &l).move_to(Point::new(0.0, y));
            y += n.size().height + self.gap;
            nodes.push(n);
        }
        let st = tree.state.downcast_mut::<LyricsState>();
        let focus = self.current.unwrap_or(0);
        if st.free.is_none()
            && let Some(n) = nodes.get(focus)
        {
            let to = n.bounds().center_y() - size.height * th::LYRIC_AT;
            if st.placed { st.y.to = to } else { st.y.snap(to) }
            st.placed = true;
        }
        st.current = self.current;
        layout::Node::with_children(size, nodes)
    }
    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, r: &Renderer, op: &mut dyn widget::Operation) {
        op.traverse(&mut |op| {
            for ((line, t), l) in self.lines.iter_mut().zip(&mut tree.children).zip(layout.children()) {
                line.as_widget_mut().operate(t, l, r, op);
            }
        });
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        r: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let b = layout.bounds();
        let st = tree.state.downcast_mut::<LyricsState>();
        let over = cursor.is_over(b);
        if let Event::Mouse(mouse::Event::WheelScrolled { delta }) = event
            && over
        {
            let dy = match *delta {
                mouse::ScrollDelta::Lines { y, .. } => y * th::WHEEL_LINE,
                mouse::ScrollDelta::Pixels { y, .. } => y,
            };
            let end = layout.children().last().map_or(0.0, |c| c.bounds().y + c.bounds().height - b.y);
            st.y.snap((st.y.x - dy).clamp(-b.height * th::LYRIC_AT, (end - b.height * th::LYRIC_AT).max(0.0)));
            let until = Instant::now() + th::motion::LYRIC_LOOK;
            st.free = Some(until);
            shell.capture_event();
            shell.request_redraw();
            shell.request_redraw_at(until);
        }
        if let Some(now) = redraw_at(event) {
            if st.free.is_some_and(|t| now >= t) {
                st.free = None;
                shell.invalidate_layout();
                shell.request_redraw();
            } else if let Some(t) = st.free {
                shell.request_redraw_at(t);
            }
            if st.y.moving(0.1) {
                let dt = st.clock.tick(now);
                st.y.step(dt, 0.1);
                shell.request_redraw();
            } else {
                st.clock.stop();
            }
        } else if st.y.moving(0.1) {
            shell.request_redraw();
        }
        let off = Vector::new(0.0, st.y.x);
        let cursor = if over { cursor + off } else { mouse::Cursor::Unavailable };
        let view = Rectangle { y: b.y + off.y, ..b };
        for ((line, t), l) in self.lines.iter_mut().zip(&mut tree.children).zip(layout.children()) {
            line.as_widget_mut().update(t, event, l, cursor, r, clipboard, shell, &view);
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        r: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let Some(clip) = b.intersection(viewport) else { return };
        let st = tree.state.downcast_ref::<LyricsState>();
        let off = Vector::new(0.0, st.y.x);
        let view = Rectangle { y: clip.y + off.y, ..clip };
        r.with_layer(clip, |r| {
            r.with_translation(-off, |r| {
                for ((line, t), l) in self.lines.iter().zip(&tree.children).zip(layout.children()) {
                    if l.bounds().intersects(&view) {
                        line.as_widget().draw(t, r, theme, style, l, cursor + off, &view);
                    }
                }
            });
        });
    }
    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, _: &Rectangle, r: &Renderer) -> mouse::Interaction {
        let b = layout.bounds();
        if !cursor.is_over(b) {
            return mouse::Interaction::None;
        }
        let off = Vector::new(0.0, tree.state.downcast_ref::<LyricsState>().y.x);
        let view = Rectangle { y: b.y + off.y, ..b };
        self.lines
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((line, t), l)| line.as_widget().mouse_interaction(t, l, cursor + off, &view, r))
            .max()
            .unwrap_or_default()
    }
}

impl<'a> From<Lyrics<'a>> for El<'a> {
    fn from(l: Lyrics<'a>) -> Self {
        Element::new(l)
    }
}

// ---------------------------------------------------------------- playing bars

/// Four bars that dance beside the playing song (still while paused).
pub struct Bars {
    playing: bool,
}

pub fn bars(playing: bool) -> Bars {
    Bars { playing }
}

/// Height of bar `i` (0..1) at `t` seconds.
fn bar_h(i: usize, t: f32) -> f32 {
    const F: [f32; 4] = [2.1, 2.9, 2.4, 3.3];
    let a = (t * F[i] * std::f32::consts::TAU / 2.0 + i as f32 * 1.7).sin().abs();
    0.25 + 0.75 * a
}

impl Widget<Message, Theme, Renderer> for Bars {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<(f32, Clock)>()
    }
    fn state(&self) -> tree::State {
        tree::State::new((0.0f32, Clock::default()))
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(th::ICON_XS), Length::Fixed(th::ICON_XS))
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, _: &layout::Limits) -> layout::Node {
        layout::Node::new(Size::new(th::ICON_XS, th::ICON_XS))
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Some(now) = redraw_at(event)
            && self.playing
            && layout.bounds().intersects(viewport)
        {
            let (t, clock) = tree.state.downcast_mut::<(f32, Clock)>();
            *t += clock.tick(now);
            // A dozen steps a second read as motion and leave the machine alone.
            shell.request_redraw_at(now + th::motion::BARS);
        }
    }
    fn draw(&self, tree: &Tree, r: &mut Renderer, _: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, _: &Rectangle) {
        let (t, _) = tree.state.downcast_ref::<(f32, Clock)>();
        let b = layout.bounds();
        let w = b.width / 7.0;
        for i in 0..4 {
            let h = b.height * if self.playing { bar_h(i, *t) } else { 0.3 };
            let at = Rectangle::new(Point::new(b.x + i as f32 * 2.0 * w, b.y + b.height - h), Size::new(w, h));
            r.fill_quad(quad(at, 0.0), th::ACCENT);
        }
    }
}

impl<'a> From<Bars> for El<'a> {
    fn from(b: Bars) -> Self {
        Element::new(b)
    }
}

// ---------------------------------------------------------------- menus

/// How a menu pops open: from 94% of its size, out of the corner nearest its button.
#[derive(Debug, Default)]
pub(crate) struct Pop {
    t: Ease,
    clock: Clock,
}

impl Pop {
    pub(crate) fn step(&mut self, event: &Event, shell: &mut Shell<'_, Message>) {
        self.t.to = 1.0;
        if self.t.x >= 1.0 {
            return;
        }
        if let Some(now) = redraw_at(event) {
            let dt = self.clock.tick(now);
            self.t.step(dt, th::motion::MENU);
        }
        shell.request_redraw();
    }
    pub(crate) fn transform(&self, origin: Point) -> Transformation {
        around(origin, 0.94 + 0.06 * th::motion::out(self.t.x))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(s: &mut Spring, secs: f32) -> f32 {
        let mut top = s.x;
        for _ in 0..(secs * 60.0) as usize {
            s.step(1.0 / 60.0, 0.0005);
            top = top.max(s.x);
        }
        top
    }

    /// The slider's spring overshoots by about 1.5% and rests exactly on its target.
    #[test]
    fn springs_land_on_the_target() {
        let mut s = Spring::new(0.0, 400.0, 32.0);
        s.to = 1.0;
        let top = settle(&mut s, 1.0);
        assert_eq!((s.x, s.v), (1.0, 0.0));
        assert!((1.005..1.03).contains(&top), "overshoot {top}");
        // A long stall never throws it off.
        let mut s = Spring::new(0.0, 550.0, 30.0);
        s.to = 1.0;
        s.step(5.0, 0.0005);
        assert!(s.x.is_finite() && s.x.abs() < 3.0, "{}", s.x);
    }

    #[test]
    fn hearts_contract_then_burst_past_full_size() {
        assert_eq!(pulse(0.0), 0.0);
        assert!((pulse(0.3999) - 1.0).abs() < 1e-3, "smallest at 40%");
        assert!((pulse(0.4) - 1.0).abs() < 1e-3, "no jump at the colour swap");
        assert!((0..100).map(|i| pulse(i as f32 / 100.0)).fold(0.0, f32::min) < -0.05, "goes past full size");
        assert!(pulse(1.0).abs() < 1e-5);
    }

    #[test]
    fn a_shelf_pages_by_whole_cards_and_stops_at_its_end() {
        assert_eq!(page_to(0.0, 700.0, 180.0, 2000.0, 1.0), 540.0);
        assert_eq!(page_to(540.0, 700.0, 180.0, 2000.0, -1.0), 0.0);
        assert_eq!(page_to(1800.0, 700.0, 180.0, 2000.0, 1.0), 2000.0);
        // Half-way through a card after a trackpad scroll: it lands on a card again.
        assert_eq!(page_to(250.0, 700.0, 180.0, 2000.0, 1.0) % 180.0, 0.0);
        // A window narrower than one card still moves on.
        assert_eq!(page_to(0.0, 100.0, 180.0, 2000.0, 1.0), 180.0);
    }

    #[test]
    fn the_thumb_reaches_both_ends_of_the_bar() {
        let b = Rectangle::new(Point::new(100.0, 0.0), Size::new(216.0, 20.0));
        assert_eq!(slider_share(b, 90.0), 0.0);
        assert_eq!(slider_share(b, 100.0 + 108.0), 0.5);
        assert_eq!(slider_share(b, 400.0), 1.0);
    }
}
