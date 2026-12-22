// The app driven as a person drives it: real wheel, move, press and drag events go through iced's own interface code
// into the real view, frame by frame, and what the widgets send back goes into `App::update`. No window is opened.
// (Included into `app::tests`.)

use iced::advanced::widget::{Id as WId, Operation};
use iced::advanced::{clipboard, mouse};
use iced_runtime::user_interface::{Cache, State as UiState, UserInterface};

/// Finds where a text, or a control that names itself (`"seek"`, `"play"`, `"card"`…), is on screen.
struct Find<'a> {
    what: &'a str,
    seen: Vec<iced::Rectangle>,
}
impl Operation for Find<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn text(&mut self, _: Option<&WId>, bounds: iced::Rectangle, text: &str) {
        if text == self.what {
            self.seen.push(bounds);
        }
    }
    fn custom(&mut self, _: Option<&WId>, bounds: iced::Rectangle, state: &mut dyn std::any::Any) {
        if state.downcast_ref::<&'static str>().is_some_and(|n| *n == self.what) {
            self.seen.push(bounds);
        }
    }
}

struct Drive {
    app: App,
    calls: Rc<RefCell<Calls>>,
    cache: Cache,
    r: iced::Renderer,
    at: mouse::Cursor,
    clock: Instant,
    /// The interface asked for another frame.
    wants_frame: bool,
    size: Size,
}

impl Drive {
    fn new(size: Size) -> Self {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::Resized(size));
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let r = rt
            .block_on(<iced::Renderer as iced::advanced::renderer::Headless>::new(th::SANS, iced::Pixels(16.0), Some("tiny-skia")))
            .expect("a renderer without a window");
        Self { app, calls, cache: Cache::new(), r, at: mouse::Cursor::Unavailable, clock: Instant::now(), wants_frame: true, size }
    }

    fn send(&mut self, events: &[Event]) {
        let mut out = Vec::new();
        let mut ui = UserInterface::build(self.app.view(), self.size, std::mem::take(&mut self.cache), &mut self.r);
        let (state, _) = ui.update(events, self.at, &mut self.r, &mut clipboard::Null, &mut out);
        self.wants_frame = match state {
            UiState::Outdated => true,
            UiState::Updated { redraw_request, .. } => redraw_request == iced::window::RedrawRequest::NextFrame,
        };
        self.cache = ui.into_cache();
        for m in out {
            let _ = self.app.update(m);
            self.wants_frame = true;
        }
    }

    fn frame(&mut self) {
        self.clock += Duration::from_millis(16);
        self.send(&[Event::Window(window::Event::RedrawRequested(self.clock))]);
    }

    /// Frames until nothing moves any more; panics when it never stops.
    fn settle(&mut self) -> usize {
        for n in 0..240 {
            self.frame();
            if !self.wants_frame {
                return n + 1;
            }
        }
        panic!("still asking for frames after 4 seconds on {:?}", self.app.route);
    }

    fn move_to(&mut self, p: Point) {
        self.at = mouse::Cursor::Available(p);
        self.send(&[Event::Mouse(iced::mouse::Event::CursorMoved { position: p })]);
    }
    fn press(&mut self) {
        self.send(&[Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left))]);
    }
    fn release(&mut self) {
        self.send(&[Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left))]);
    }
    fn click(&mut self, p: Point) {
        self.move_to(p);
        self.press();
        self.frame();
        self.release();
        self.settle();
    }
    fn wheel(&mut self, x: f32, y: f32) {
        self.send(&[Event::Mouse(iced::mouse::Event::WheelScrolled { delta: iced::mouse::ScrollDelta::Pixels { x, y } })]);
        self.frame();
    }
    fn find(&mut self, what: &str) -> Vec<iced::Rectangle> {
        let mut op = Find { what, seen: Vec::new() };
        let mut ui = UserInterface::build(self.app.view(), self.size, std::mem::take(&mut self.cache), &mut self.r);
        ui.operate(&self.r, &mut op);
        self.cache = ui.into_cache();
        op.seen
    }
    fn at_text(&mut self, what: &str) -> Point {
        self.find(what).first().unwrap_or_else(|| panic!("{what:?} is not on {:?}", self.app.route)).center()
    }
    /// A picture of what is on screen now, for looking at a hover or an open menu (`TAPEDECK_DRIVE_SHOTS=<folder>`).
    fn shot(&mut self, name: &str) {
        let Ok(dir) = std::env::var("TAPEDECK_DRIVE_SHOTS") else { return };
        let mut ui = UserInterface::build(self.app.view(), self.size, std::mem::take(&mut self.cache), &mut self.r);
        // Open menus are placed when events are handled, so handle one before drawing.
        let frame = Event::Window(window::Event::RedrawRequested(self.clock));
        let _ = ui.update(&[frame], self.at, &mut self.r, &mut clipboard::Null, &mut Vec::new());
        ui.draw(&mut self.r, &iced::Theme::Dark, &iced::advanced::renderer::Style { text_color: th::TEXT }, self.at);
        self.cache = ui.into_cache();
        let (w, h) = (self.size.width as u32, self.size.height as u32);
        let px = iced::advanced::renderer::Headless::screenshot(&mut self.r, Size::new(w, h), 1.0, th::BASE);
        let _ = std::fs::create_dir_all(&dir);
        image::RgbaImage::from_raw(w, h, px).expect("pixels").save(std::path::Path::new(&dir).join(format!("{name}.png"))).expect("saved");
    }
}

fn home(size: Size) -> Drive {
    let mut d = Drive::new(size);
    let shelf = |id: &str, title: &str, n: usize| tapedeck_core::Shelf {
        id: id.into(),
        title: title.into(),
        subtitle: None,
        items: (0..n).map(|i| song(&format!("{id}{i}"), "c")).collect(),
    };
    let f = Feed { generated: 0.0, cold_start: false, shelves: vec![shelf("genius-mix", "Quick picks", 9), shelf("mix-a", "A Mix", 8), shelf("listen-again", "Listen again", 20), shelf("more", "More", 20)] };
    let _ = d.app.update(Message::FeedLoaded(0, 1, Ok(f)));
    d.settle();
    d
}

/// The review's worst find: a long page jumped back to its top at 232 px, again and again.
#[test]
fn a_long_list_scrolls_all_the_way() {
    let mut d = Drive::new(Size::new(1440.0, 900.0));
    let _ = d.app.update(Message::Go(Route::Likes));
    let _ = d.app.update(Message::LikesLoaded(0, Ok((0..120).map(|i| song(&format!("r{i}"), "c")).collect())));
    d.settle();
    d.move_to(Point::new(800.0, 600.0));
    let mut last = 0.0;
    for n in 0..40 {
        d.wheel(0.0, -60.0);
        let y = d.app.list_view.0;
        assert!(y > last, "step {n}: {last} -> {y}");
        last = y;
    }
    assert_eq!(last, 2400.0);
    d.settle();
    d.shot("scrolled-list");
    // The bar that stays is solid: a press on it does not play the song under it.
    d.click(Point::new(1000.0, 90.0));
    assert!(d.app.queue.current().is_none());
}

#[test]
fn cards_rows_and_the_player_work_under_the_mouse_and_a_finger() {
    let mut d = home(Size::new(1440.0, 900.0));
    // A row plays; its menu opens on the right button.
    let row = d.at_text("genius-mix4");
    d.click(row);
    assert_eq!(d.app.queue.current().and_then(|t| t.video_id.as_deref()), Some("genius-mix4"));
    let next = d.at_text("genius-mix5");
    d.move_to(next);
    d.settle();
    d.shot("row-hover");
    d.send(&[Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Right))]);
    assert!(d.app.menu.is_some());
    d.settle();
    d.shot("row-menu");
    // A press outside only closes the menu.
    d.click(Point::new(700.0, 880.0));
    assert!(d.app.menu.is_none());
    // The round play button, by mouse and by finger (Windows touch screens send no mouse events).
    let play = d.at_text("play");
    let was = d.app.audio.is_playing();
    d.click(play);
    assert_ne!(d.app.audio.is_playing(), was);
    let finger = iced::touch::Finger(1);
    d.at = mouse::Cursor::Available(play);
    d.send(&[Event::Touch(iced::touch::Event::FingerPressed { id: finger, position: play })]);
    d.send(&[Event::Touch(iced::touch::Event::FingerLifted { id: finger, position: play })]);
    assert_eq!(d.app.audio.is_playing(), was, "a tap is a press");
    d.send(&[Event::Touch(iced::touch::Event::FingerPressed { id: finger, position: play })]);
    d.send(&[Event::Touch(iced::touch::Event::FingerLost { id: finger, position: play })]);
    d.send(&[Event::Touch(iced::touch::Event::FingerLifted { id: finger, position: play })]);
    assert_eq!(d.app.audio.is_playing(), was, "a tap the system took back is not");
}

#[test]
fn the_seek_bar_and_the_volume_follow_a_drag() {
    let mut d = home(Size::new(1440.0, 900.0));
    let _ = d.app.update(Message::PlayList(vec![Track { duration: Some(200), ..song("v", "c") }], 0));
    d.settle();
    let bar = d.find("seek")[0];
    d.move_to(Point::new(bar.x + bar.width * 0.25, bar.center_y()));
    d.press();
    d.move_to(Point::new(bar.x + bar.width * 0.5, bar.center_y() + 40.0));
    assert!((d.app.shown_position() - 100.0).abs() < 1.5, "follows the pointer: {}", d.app.shown_position());
    assert!(d.calls.borrow().seeks.is_empty(), "the audio jumps once, when it is let go");
    d.release();
    assert_eq!(d.calls.borrow().seeks.len(), 1);
    d.settle();
    let v = d.find("volume")[0];
    d.move_to(v.center());
    d.press();
    d.move_to(Point::new(v.x + v.width + 60.0, v.center_y()));
    d.release();
    assert_eq!(d.app.volume, 1.0, "past the end is the end");
}

#[test]
fn a_shelf_moves_sideways_and_leaves_the_page_alone() {
    let mut d = home(Size::new(1440.0, 900.0));
    // Down to the first shelf of covers.
    d.move_to(Point::new(800.0, 700.0));
    for _ in 0..6 {
        d.wheel(0.0, -60.0);
    }
    let y = d.app.discover_view.0;
    assert_eq!(y, 360.0, "an up-down scroll over the page scrolls the page");
    let card = d.find("listen-again0")[0];
    let over = Point::new(card.center_x(), card.y - y - 80.0);
    d.click(over);
    assert_eq!(d.app.queue.current().and_then(|t| t.video_id.as_deref()), Some("listen-again0"), "a card plays");
    // Two cards further by trackpad: the same spot is another song now, and the page stayed where it was.
    d.wheel(-2.0 * (th::COVER_SHELF + 2.0 * th::CARD_PAD), 0.0);
    d.settle();
    d.click(over);
    assert_eq!(d.app.queue.current().and_then(|t| t.video_id.as_deref()), Some("listen-again2"));
    assert_eq!(d.app.discover_view.0, y);
    d.shot("shelf-scrolled");
}

#[test]
fn a_click_anywhere_in_the_search_field_lands_in_it() {
    let mut d = home(Size::new(1440.0, 900.0));
    let field = d.find("search-field")[0];
    // On the glass, above the line of text: the field, not the window behind it.
    let mut out = Vec::new();
    d.move_to(Point::new(field.x + 20.0, field.y + 4.0));
    let mut ui = UserInterface::build(d.app.view(), d.size, std::mem::take(&mut d.cache), &mut d.r);
    for e in [iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left), iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)] {
        let _ = ui.update(&[Event::Mouse(e)], d.at, &mut d.r, &mut clipboard::Null, &mut out);
    }
    d.cache = ui.into_cache();
    assert!(matches!(out[..], [Message::TopSearchFocus]), "{out:?}");
}

/// Search opened over the full-screen player took every key and showed nothing; messages never showed there.
#[test]
fn search_and_messages_show_over_the_full_screen_player() {
    for size in [Size::new(1440.0, 900.0), Size::new(390.0, 844.0)] {
        let mut d = home(size);
        d.app.route = Route::NowPlaying;
        let _ = d.app.update(Message::AvatarSaved(0, Err("too big".into())));
        d.settle();
        assert_eq!(d.find("Couldn't save the picture: too big").len(), 1);
        let _ = d.app.update(Message::CommandPalette(true));
        d.settle();
        d.shot(&format!("player-search-{}", size.width));
        assert!(d.app.palette_overlay().is_some());
        assert!(!d.find("Playlists").is_empty(), "its filters are on the screen");
    }
}

/// Nothing on a resting page asks for another frame: an idle app costs no power.
#[test]
fn every_page_comes_to_rest() {
    for size in [Size::new(1440.0, 900.0), Size::new(1000.0, 700.0), Size::new(390.0, 844.0)] {
        let mut d = home(size);
        let _ = d.app.update(Message::LikesLoaded(0, Ok((0..30).map(|i| song(&format!("r{i}"), "c")).collect())));
        let _ = d.app.update(Message::LibraryLoaded(0, Ok(vec![song("own", "c")])));
        let _ = d.app.update(Message::ProfileLoaded(0, Ok(profile())));
        d.app.recap = Load::Ready(tapedeck_core::Recap { plays: 3, minutes: 9, label: "2026".into(), ..Default::default() });
        for r in [Route::Discover, Route::Likes, Route::Library, Route::Profile, Route::Shelf("mix-a".into()), Route::Queue, Route::Search, Route::NowPlaying] {
            d.app.route = r.clone();
            let n = d.settle();
            assert!(n < 60, "{size:?} {r:?}: {n} frames to rest");
            // The pointer passing over it wakes it for a moment only.
            d.move_to(Point::new(size.width * 0.6, size.height * 0.6));
            assert!(d.settle() < 60, "{size:?} {r:?} after a hover");
            d.shot(&format!("{}-{:?}", size.width, std::mem::discriminant(&r)).replace(['(', ')', ' '], ""));
        }
    }
}
