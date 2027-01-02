// The app driven as a person drives it: real wheel, move, press and drag events go through iced's own interface code
// into the real view, frame by frame, and what the widgets send back goes into `App::update`. No window is opened.
// (Included into `app::tests`.)

use iced::advanced::widget::{Id as WId, Operation, operation::Scrollable};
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

/// Every text that is wholly in view, where it is in the window: what a scrolled page hides is left out.
#[derive(Default)]
struct InView {
    /// The scrollable whose inside comes next, and those this is inside of: their bounds, and how far they are scrolled.
    next: Option<(iced::Rectangle, iced::Vector)>,
    inside: Vec<(iced::Rectangle, iced::Vector)>,
    seen: Vec<(String, iced::Rectangle)>,
}
impl Operation for InView {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        let deeper = self.next.take().map(|n| self.inside.push(n)).is_some();
        operate(self);
        if deeper {
            self.inside.pop();
        }
    }
    fn scrollable(&mut self, _: Option<&WId>, bounds: iced::Rectangle, _: iced::Rectangle, by: iced::Vector, _: &mut dyn iced::advanced::widget::operation::Scrollable) {
        self.next = Some((bounds, by));
    }
    fn text(&mut self, _: Option<&WId>, bounds: iced::Rectangle, text: &str) {
        let mut at = bounds;
        for (view, by) in self.inside.iter().rev() {
            at = at - *by;
            if at.y < view.y - 0.5 || at.y + at.height > view.y + view.height + 0.5 {
                return;
            }
        }
        self.seen.push((text.to_owned(), at));
    }
}

/// Whether a text is in what a scrolled list shows (`Find` gives its place in the whole list).
struct InSight<'a> {
    list: WId,
    what: &'a str,
    /// Where the list is on screen, and how far it is scrolled.
    view: Option<(iced::Rectangle, iced::Vector)>,
    seen: bool,
}
impl Operation for InSight<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn scrollable(&mut self, id: Option<&WId>, at: iced::Rectangle, _: iced::Rectangle, by: iced::Vector, _: &mut dyn Scrollable) {
        if id == Some(&self.list) {
            self.view = Some((at, by));
        }
    }
    fn text(&mut self, _: Option<&WId>, bounds: iced::Rectangle, text: &str) {
        self.seen |= text == self.what && bounds.height > 0.0 && self.view.is_some_and(|(list, by)| (bounds - by).is_within(&list));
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
    /// What the app asked to be done, for a test that does it (`None`: it is thrown away).
    kept: Option<Vec<Task<Message>>>,
}

impl Drive {
    fn new(size: Size) -> Self {
        let (mut app, calls) = test_app();
        let _ = app.update(Message::Resized(size));
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let r = rt
            .block_on(<iced::Renderer as iced::advanced::renderer::Headless>::new(th::SANS, iced::Pixels(16.0), Some("tiny-skia")))
            .expect("a renderer without a window");
        Self { app, calls, cache: Cache::new(), r, at: mouse::Cursor::Unavailable, clock: Instant::now(), wants_frame: true, size, kept: None }
    }

    /// What the app went on to do for them, in units of work (a request, a clipboard read…).
    fn send(&mut self, events: &[Event]) -> usize {
        let mut out = Vec::new();
        let mut ui = UserInterface::build(self.app.view(), self.size, std::mem::take(&mut self.cache), &mut self.r);
        let (state, _) = ui.update(events, self.at, &mut self.r, &mut clipboard::Null, &mut out);
        self.wants_frame = match state {
            UiState::Outdated => true,
            UiState::Updated { redraw_request, .. } => redraw_request == iced::window::RedrawRequest::NextFrame,
        };
        self.cache = ui.into_cache();
        let mut work = 0;
        for m in out {
            let t = self.app.update(m);
            work += t.units();
            self.keep(t);
            self.wants_frame = true;
        }
        work
    }

    fn keep(&mut self, t: Task<Message>) {
        if let Some(k) = &mut self.kept {
            k.push(t);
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
    /// Do what the app asked of its widgets: a focus, a scroll.
    fn operate(&mut self, op: Box<dyn Operation>) {
        let mut ui = UserInterface::build(self.app.view(), self.size, std::mem::take(&mut self.cache), &mut self.r);
        let mut next = Some(op);
        while let Some(mut op) = next.take() {
            ui.operate(&self.r, op.as_mut());
            if let iced::advanced::widget::operation::Outcome::Chain(o) = op.finish() {
                next = Some(o);
            }
        }
        self.cache = ui.into_cache();
    }
    fn in_view(&mut self) -> Vec<(String, iced::Rectangle)> {
        let mut op = InView::default();
        let mut ui = UserInterface::build(self.app.view(), self.size, std::mem::take(&mut self.cache), &mut self.r);
        ui.operate(&self.r, &mut op);
        self.cache = ui.into_cache();
        op.seen
    }
    fn at_text(&mut self, what: &str) -> Point {
        self.find(what).first().unwrap_or_else(|| panic!("{what:?} is not on {:?}", self.app.route)).center()
    }
    fn in_sight(&mut self, list: &'static str, what: &str) -> bool {
        let mut op = InSight { list: WId::new(list), what, view: None, seen: false };
        let mut ui = UserInterface::build(self.app.view(), self.size, std::mem::take(&mut self.cache), &mut self.r);
        ui.operate(&self.r, &mut op);
        self.cache = ui.into_cache();
        op.seen
    }
    /// Gives the app a message, and does what it asks of the interface at once: scroll there, focus that.
    fn tell(&mut self, m: Message) {
        use iced::futures::{FutureExt, StreamExt};
        let Some(asked) = iced_runtime::task::into_stream(self.app.update(m)) else { return };
        let mut ui = UserInterface::build(self.app.view(), self.size, std::mem::take(&mut self.cache), &mut self.r);
        let r = &self.r;
        iced::executor::Default::new().unwrap().block_on(async {
            let mut asked = asked;
            // Answers and timers, which take time, are not waited for.
            while let Some(Some(action)) = asked.next().now_or_never() {
                if let iced_runtime::Action::Widget(mut op) = action {
                    ui.operate(r, &mut *op);
                }
            }
        });
        self.cache = ui.into_cache();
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
    let f = Feed { generated: 0.0, cold_start: false, shelves: vec![shelf("genius-mix", "Quick picks", 9), shelf("mix-a", "A Mix", 8), shelf("listen-again", "Listen again", 20), shelf("more", "More", 20)], start_with_song: Vec::new() };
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

/// "Save picture" cuts the card out of a picture of the window, so the cut has to be where the card is drawn.
#[test]
fn the_story_is_cut_out_where_it_is_drawn() {
    for (w, h, following) in [(1440.0, 900.0, false), (390.0, 900.0, false), (500.0, 900.0, false), (1440.0, 900.0, true)] {
        let what = format!("{w} x {h}, following: {following}");
        let mut d = Drive::new(Size::new(w, h));
        d.app.route = Route::Profile;
        d.app.recap = Load::Ready(tapedeck_core::Recap { plays: 3, minutes: 9, label: "This week".into(), ..Default::default() });
        d.app.following = following.then(|| "maya".to_owned());
        let _ = d.app.update(Message::Story(Some(1)));
        // The button stands in the middle of the card, 20 px above its lower edge.
        let save = d.at_text("Save picture");
        let (middle, bottom) = (save.x, save.y + th::BAR_FIELD_H / 2.0 + th::S20);
        let shot = window::Screenshot::new(vec![0u8; (w * h) as usize * 4], Size::new(w as u32, h as u32), 1.0);
        let cut = card_in(&shot, d.app.window, crate::view::story_size(d.app.window));
        assert!(shot.crop(cut).is_ok(), "{what}: {cut:?} is not inside the picture");
        assert!((cut.x as f32 + cut.width as f32 / 2.0 - middle).abs() <= 1.5, "{what}: {cut:?}, the card's middle is {middle}");
        assert!(((cut.y + cut.height) as f32 - bottom).abs() <= 1.5, "{what}: {cut:?}, the card ends at {bottom}");
    }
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

/// What the app hears of an event anywhere in its window.
fn heard(app: &App, event: Event) -> Vec<Message> {
    use iced::advanced::subscription::{Event as Sub, into_recipes};
    use iced::futures::{StreamExt, stream};
    let listener = into_recipes(app.subscription()).into_iter().next().expect("it listens");
    let e = Sub::Interaction { window: window::Id::unique(), event, status: iced::event::Status::Ignored };
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    rt.block_on(listener.stream(stream::iter([e]).boxed()).collect())
}

/// A song of the queue that is dragged with a finger drops when the finger is gone.
#[test]
fn a_song_dragged_with_a_finger_drops_when_it_is_lifted() {
    use iced::touch::Event as Touch;
    let id = iced::touch::Finger(1);
    for lost in [false, true] {
        let mut d = Drive::new(Size::new(1440.0, 900.0));
        let _ = d.app.update(Message::PlayList((0..6).map(|i| song(&format!("q{i}"), "c")).collect(), 0));
        let _ = d.app.update(Message::Go(Route::Queue));
        d.settle();
        let from = d.at_text(&th::icon::HANDLE.to_string());
        let position = Point::new(from.x, from.y + 2.0 * th::QUEUE_ROW);
        d.at = mouse::Cursor::Available(from);
        d.send(&[Event::Touch(Touch::FingerPressed { id, position: from })]);
        assert!(d.app.drag.is_some(), "the finger picks the song up");
        d.frame();
        d.at = mouse::Cursor::Available(position);
        d.send(&[Event::Touch(Touch::FingerMoved { id, position })]);
        let gone = Event::Touch(if lost { Touch::FingerLost { id, position } } else { Touch::FingerLifted { id, position } });
        d.send(std::slice::from_ref(&gone));
        for m in heard(&d.app, gone) {
            let _ = d.app.update(m);
        }
        let queued: Vec<_> = d.app.upcoming().filter_map(|t| t.video_id.clone()).collect();
        assert_eq!((d.app.drag.is_some(), &queued[..3]), (false, &["q2", "q3", "q1"].map(String::from)[..]), "lost: {lost}");
    }
}

/// A tap beside an open menu closes it and does nothing else, as a click does.
#[test]
fn a_tap_beside_an_open_menu_only_closes_it() {
    let mut d = home(Size::new(1440.0, 900.0));
    let row = d.at_text("genius-mix5");
    d.move_to(row);
    d.send(&[Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Right))]);
    d.settle();
    assert!(d.app.menu.is_some());
    // Another song, in the first column: the menu hangs under the third one.
    let (id, position) = (iced::touch::Finger(1), d.at_text("genius-mix0"));
    d.at = mouse::Cursor::Available(position);
    d.send(&[Event::Touch(iced::touch::Event::FingerPressed { id, position })]);
    d.send(&[Event::Touch(iced::touch::Event::FingerLifted { id, position })]);
    assert_eq!((d.app.menu.is_some(), d.app.queue.current().is_some()), (false, false), "(menu open, a song plays)");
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

/// New search results are drawn from their first song, however far the list before them was scrolled.
#[test]
fn new_search_results_start_at_their_first_song() {
    let mut d = Drive::new(Size::new(1440.0, 900.0));
    let found = |p: &str, n: usize| {
        let list = Track { title: "Hits".into(), kind: Kind::Playlist, playlist_id: Some("PLa".into()), ..Default::default() };
        SearchAll { songs: (0..n).map(|i| song(&format!("{p}{i}"), "c")).collect(), playlists: vec![list], ..search_result() }
    };
    let to_the_end = |d: &mut Drive| {
        d.settle();
        d.move_to(Point::new(800.0, 600.0));
        for _ in 0..12 {
            d.wheel(0.0, -60.0);
        }
        assert!(d.app.list_view.0 > 400.0, "{:?}", d.app.list_view);
    };
    let mut seen = Vec::new();
    d.tell(Message::TopSearch("love".into()));
    d.tell(Message::SearchDone(d.app.search_seq, Ok(found("a", 10))));
    to_the_end(&mut d);
    // "Songs" is pressed: until its own answer is here, it lists the songs that are.
    d.tell(Message::PaletteFilter(Filter::Songs));
    d.settle();
    seen.push(!d.find("a0").is_empty());
    d.tell(Message::SearchDone(d.app.search_seq, Ok(found("b", 20))));
    to_the_end(&mut d);
    d.tell(Message::TopSearch("love me".into()));
    d.tell(Message::SearchDone(d.app.search_seq, Ok(found("c", 20))));
    d.settle();
    seen.push(d.in_sight("list", "c0"));
    to_the_end(&mut d);
    d.tell(Message::SearchSource(palette::SearchSource::Spotify));
    d.settle();
    d.tell(Message::SearchDone(d.app.search_seq, Ok(found("d", 10))));
    d.settle();
    seen.push(d.in_sight("list", "d0"));
    assert_eq!(seen, [true; 3], "after another filter, other words, and another source with fewer songs");
    // The covers of a filter too: a press where the first album belongs opens that one.
    let albums = |p: &str| {
        let album = |i: usize| Track { title: format!("{p}{i}"), kind: Kind::Album, album_id: Some(format!("{p}{i}")), ..Default::default() };
        SearchAll { albums: (0..20).map(album).collect(), ..Default::default() }
    };
    d.tell(Message::PaletteFilter(Filter::Albums));
    d.tell(Message::SearchDone(d.app.search_seq, Ok(albums("e"))));
    d.settle();
    d.move_to(Point::new(800.0, 600.0));
    for _ in 0..12 {
        d.wheel(0.0, -60.0);
    }
    d.tell(Message::TopSearch("love you".into()));
    d.tell(Message::SearchDone(d.app.search_seq, Ok(albums("f"))));
    d.settle();
    let first = d.at_text("f0");
    d.move_to(first);
    d.press();
    d.release();
    assert_eq!(d.app.route, Route::Album("f0".into()));
}

/// A queue that became short is drawn, also when the long one before it was scrolled to its end.
#[test]
fn a_short_queue_after_a_long_one_is_drawn() {
    let mut d = Drive::new(Size::new(1440.0, 900.0));
    let songs = |p: &str, n: usize| -> Vec<Track> { (0..n).map(|i| song(&format!("{p}{i}"), "c")).collect() };
    let long = |d: &mut Drive| {
        let _ = d.app.update(Message::PlayList(songs("o", 100), 0));
        d.settle();
        d.move_to(Point::new(800.0, 600.0));
        for _ in 0..50 {
            d.wheel(0.0, -120.0);
        }
        assert!(d.app.list_view.0 > 3000.0, "{:?}", d.app.list_view);
    };
    let _ = d.app.update(Message::Go(Route::Queue));
    long(&mut d);
    // Another song is picked in the command pane, over this page.
    d.tell(Message::PlayList(songs("n", 4), 0));
    d.settle();
    let played = d.in_sight("list", "n1");
    long(&mut d);
    d.tell(Message::QueueClear);
    d.settle();
    for t in songs("m", 30) {
        let _ = d.app.update(Message::Enqueue(t, false));
    }
    d.settle();
    assert_eq!((played, d.in_sight("list", "m0")), (true, true), "the first song after (another list, \"Clear queue\")");
}

/// The songs found first can be read in every window: beside the top result only where there is room for them.
#[test]
fn the_songs_under_a_top_result_keep_their_titles() {
    let mut narrow = Vec::new();
    for w in [390.0, 1100.0, 1200.0, 1280.0, 1440.0] {
        let mut d = Drive::new(Size::new(w, 800.0));
        let _ = d.app.open_right(crate::app::RightPanel::Queue);
        let _ = d.app.update(Message::SearchInput("don".into()));
        let _ = d.app.update(Message::SearchDone(d.app.search_seq, Ok(search_result())));
        let _ = d.app.update(Message::Go(Route::Search));
        d.settle();
        assert_eq!(d.app.column_shown(), w >= th::COLLAPSE_BELOW, "{w}: the queue is open beside the page");
        let title = d.find("s0")[0].width;
        if title < 90.0 {
            narrow.push((w, title));
        }
    }
    assert!(narrow.is_empty(), "(window, px for a title): {narrow:?}");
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

/// A song is turned down where it is seen: by the button on a hovered row, or by a right press on its card. It leaves
/// Home at once, and Undo puts it back where it was.
#[test]
fn a_song_can_be_turned_down_and_taken_back() {
    let ids = |d: &Drive, si: usize| -> Vec<String> { d.app.feed().unwrap().shelves[si].items.iter().filter_map(|t| t.video_id.clone()).collect() };
    let mut d = home(Size::new(1440.0, 900.0));
    // On a card, through its menu, which opens at the pointer.
    d.move_to(Point::new(800.0, 700.0));
    for _ in 0..6 {
        d.wheel(0.0, -60.0);
    }
    let y = d.app.discover_view.0;
    let card = d.find("listen-again1")[0];
    let over = Point::new(card.center_x(), card.y - y - 80.0);
    d.move_to(over);
    d.send(&[Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Right))]);
    d.settle();
    d.shot("card-menu");
    let no = d.at_text("Don't recommend this");
    assert!((no.x - over.x).abs() < th::MENU_W && (no.y - over.y).abs() < 400.0, "opens where it was pressed: {no:?} {over:?}");
    d.click(no);
    assert!(d.app.card_menu.is_none());
    assert_eq!(ids(&d, 2)[..2], ["listen-again0", "listen-again2"]);
    d.shot("turned-down");
    let undo = d.at_text("Undo");
    d.click(undo);
    assert_eq!(ids(&d, 2)[..2], ["listen-again0", "listen-again1"]);
    assert!(d.app.toast.is_none());
    // A press anywhere else only closes the menu: nothing plays.
    d.move_to(over);
    d.send(&[Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Right))]);
    d.settle();
    d.click(Point::new(20.0, 880.0));
    assert!(d.app.card_menu.is_none() && d.app.queue.current().is_none());
}

/// The menu of a cover opens under the pointer, however far the page and the shelf are scrolled.
#[test]
fn the_menu_of_a_cover_opens_under_the_pointer() {
    let mut d = home(Size::new(1440.0, 900.0));
    d.move_to(Point::new(800.0, 700.0));
    for _ in 0..6 {
        d.wheel(0.0, -60.0);
    }
    let card = d.find("listen-again1")[0];
    let over = Point::new(card.center_x(), card.y - d.app.discover_view.0 - 80.0);
    d.move_to(over);
    let mut off = Vec::new();
    for sideways in [0.0, 2.0 * (th::COVER_SHELF + 2.0 * th::CARD_PAD)] {
        d.wheel(-sideways, 0.0);
        d.settle();
        d.send(&[Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Right))]);
        let at = d.app.card_menu.as_ref().expect("the menu opened").1;
        off.push((at - over).x.abs().max((at - over).y.abs()));
        let _ = d.app.update(Message::CardMenu(None));
    }
    assert!(off.iter().all(|&px| px < 1.0), "px from the pointer, before and after the shelf moved: {off:?}");
}

/// "Don't recommend this" on the only song of a shelf takes that shelf away and changes nothing else on Home; Undo brings it
/// back, also when Home was laid out in between.
#[test]
fn turning_down_the_only_song_of_a_shelf_takes_only_the_shelf_away() {
    let mut d = home(Size::new(1440.0, 1200.0));
    let mut f = d.app.feed().unwrap().clone();
    f.shelves[2].items.truncate(1);
    let _ = d.app.update(Message::FeedLoaded(0, 2, Ok(f)));
    let rows = |d: &mut Drive| {
        d.settle();
        ["Listen again", "More", "Friends are listening to"].map(|title| d.find(title).len())
    };
    let before = rows(&mut d);
    let _ = d.app.update(Message::NotForMe(Box::new(song("listen-again0", "c"))));
    let without = rows(&mut d);
    let _ = d.app.update(Message::Resized(d.size));
    let _ = d.app.update(Message::NotForMeUndo);
    assert_eq!([before, without, rows(&mut d)], [[1, 1, 0], [0, 1, 0], [1, 1, 0]]);
}

/// Settings is one place: every group is on it, and it reaches the server only through "Manage server".
#[test]
fn settings_are_in_one_place() {
    let mut d = Drive::new(Size::new(1440.0, 1500.0));
    let _ = d.app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(serde_json::json!({
        "scope": "owner", "account": "owner", "username": "maya", "role": "owner", "display_name": "Maya"
    })).unwrap())));
    d.app.keep_on = Some(true);
    d.app.speaker_picker = true;
    d.app.backrooms = Some(BackroomsProfile { username: Some("maya".into()), paused: false, pairing: false, code: String::new(), asking: None });
    d.app.privacy_settings = Load::Ready(Default::default());
    d.app.route = Route::Settings;
    d.settle();
    for group in ["Account", "Playback", "Recommendations", "Friends", "Privacy", "Your devices and library", "About"] {
        assert_eq!(d.find(group).len(), 1, "{group}");
    }
    d.shot("settings");
    let before = d.app.queue.autoplay();
    let row = d.find("Autoplay")[0];
    let toggle = d.find("switch").into_iter().find(|s| (s.center_y() - row.center_y()).abs() < 30.0).expect("its switch");
    d.click(toggle.center());
    assert_ne!(d.app.queue.autoplay(), before);
    let row = d.find("Spatial Audio")[0];
    let toggle = d.find("switch").into_iter().find(|s| (s.center_y() - row.center_y()).abs() < 30.0).expect("its switch");
    d.click(toggle.center());
    assert!(d.app.spatial && d.calls.borrow().spatial, "the switch reaches the sound");
    let _ = d.app.update(Message::AccountMenu(true));
    d.settle();
    d.shot("account-menu");
    for gone in ["Server", "Admin dashboard"] {
        assert!(d.find(gone).iter().all(|r| r.x < 1100.0), "{gone} is not in the menu");
    }
    assert_eq!(d.find("Manage server").len(), 1);
    assert_eq!((d.find("Maya").len(), d.find("@maya \u{b7} Owner").len()), (2, 1), "it says who is signed in, in plain words");
    // Choosing something takes you there, and the menu is gone: the next click is the page's own.
    let there = d.find("Listening history").into_iter().find(|r| r.x > 1100.0).expect("in the menu").center();
    d.click(there);
    assert_eq!(d.app.route, Route::History);
    assert!(d.app.account.is_none());
}

/// A new name shows on Settings at once, not after the next start.
#[test]
fn a_new_name_shows_on_settings_too() {
    let mut d = Drive::new(Size::new(1440.0, 1500.0));
    let _ = d.app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(serde_json::json!({
        "scope": "owner", "account": "owner", "username": "maya", "role": "owner", "display_name": "Maya"
    })).unwrap())));
    let _ = d.app.update(Message::ProfileLoaded(0, Ok(tapedeck_core::Profile { display_name: "Maya".into(), ..profile() })));
    let _ = d.app.update(Message::NameSaved(0, Ok("Maya Rivers".into())));
    d.app.route = Route::Settings;
    d.settle();
    assert_eq!((d.find("Maya Rivers").len(), d.find("Maya").len()), (1, 0));
    // The same for a name changed under Manage server.
    let me = tapedeck_core::AdminUser { account: "owner".into(), display_name: "Maya R".into(), you: true, ..Default::default() };
    let _ = d.app.update(Message::Admin(Box::new(crate::admin::Msg::Users(Ok(vec![me])))));
    d.settle();
    assert_eq!((d.find("Maya R").len(), d.find("Maya Rivers").len()), (1, 0));
}

/// Locking the history asks for the password first, says what follows, and does nothing on its own.
#[test]
fn encrypting_the_history_asks_first() {
    let mut d = Drive::new(Size::new(1440.0, 1500.0));
    let _ = d.app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(serde_json::json!({
        "scope": "owner", "account": "sara", "username": "sara", "role": "person", "history_encrypted": false
    })).unwrap())));
    d.app.route = Route::Settings;
    d.settle();
    let row = d.find("Encrypt my listening history")[0];
    let toggle = d.find("switch").into_iter().find(|s| (s.center_y() - row.center_y()).abs() < 30.0).expect("its switch");
    d.click(toggle.center());
    assert!(d.app.lock.as_ref().is_some_and(|l| l.on && !l.busy));
    assert_eq!(d.find("If you forget your password, your history is gone. Nobody can bring it back.").len(), 1);
    d.shot("encrypt");
    let _ = d.app.update(Message::LockGo);
    assert!(d.app.lock.as_ref().is_some_and(|l| !l.busy), "not without a password");
    let _ = d.app.update(Message::LockTyped(crate::admin::Secret("hunter22".into())));
    let _ = d.app.update(Message::LockGo);
    assert!(d.app.lock.as_ref().is_some_and(|l| l.busy));
    let _ = d.app.update(Message::LockDone(0, true, Err("That password isn't right".into())));
    assert_eq!(d.find("That password isn't right").len(), 1);
    let _ = d.app.update(Message::LockDone(0, true, Ok(2)));
    assert!(d.app.lock.is_none() && d.app.whoami.as_ref().unwrap().history_encrypted == Some(true));
    assert!(toast_is(&d.app, "Your listening history is encrypted. 2 other devices were signed out"));
    // Left half typed: the password doesn't wait there.
    let _ = d.app.update(Message::LockAsk(Some(false)));
    let _ = d.app.update(Message::LockTyped(crate::admin::Secret("hunter22".into())));
    let _ = d.app.update(Message::Go(Route::Likes));
    assert!(d.app.lock.is_none());
}

/// The server's settings: what is typed is saved only when Save is pressed, and a locked value has no field.
#[test]
fn a_server_is_changed_from_its_settings_tab() {
    use crate::admin::{Msg, Tab};
    let mut d = Drive::new(Size::new(1440.0, 1700.0));
    let _ = d.app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(serde_json::json!({
        "scope": "owner", "account": "owner", "username": "maya", "role": "owner", "server_name": "Maya's music"
    })).unwrap())));
    d.app.route = Route::Admin;
    d.app.admin.tab = Tab::Settings;
    let s: tapedeck_core::AdminSettings = serde_json::from_value(serde_json::json!({
        "name": "Maya's music", "library": "/srv/music", "library_ok": true, "sleep": "3-8", "sleep_locked": true,
        "navidrome": {"url": null, "user": null, "has_password": false, "locked": false},
        "people": {"download": true, "import": true, "social": true}
    })).unwrap();
    let _ = d.app.update(Message::Admin(Box::new(Msg::Settings(Ok(Box::new(s))))));
    d.app.status = Load::Ready(serde_json::from_value(serde_json::json!({"version": "0.5.2"})).unwrap());
    d.settle();
    d.shot("server-settings");
    assert_eq!(d.find("Set where the server starts").len(), 1, "the pause is locked");
    for personal in ["Search", "Genius", "Bring your library", "Include video songs"] {
        assert!(d.find(personal).is_empty(), "{personal} is a person's setting, not the server's");
    }
    let save = d.find("Save")[0].center();
    d.click(save);
    assert!(!d.app.admin.busy, "nothing changed, nothing sent");
    let _ = d.app.update(Message::Admin(Box::new(Msg::Text(crate::admin::Text::Name, "Home".into()))));
    d.settle();
    d.click(save);
    assert!(d.app.admin.busy);
    // The field shows what the server made of it, also when the answer comes after a look at another tab.
    let _ = d.app.update(Message::Admin(Box::new(Msg::Tab(Tab::Users))));
    let made: tapedeck_core::AdminSettings = serde_json::from_value(serde_json::json!({
        "name": "Home server", "library": "/srv/music", "library_ok": true, "sleep": "3-8", "sleep_locked": true, "navidrome": {}, "people": {"download": true}
    })).unwrap();
    let _ = d.app.update(Message::Admin(Box::new(Msg::Saved(&["name"], "Saved.", Ok(Box::new(made))))));
    assert_eq!((d.app.admin.form.name.as_str(), d.app.admin.busy, d.app.admin.note.is_none()), ("Home server", false, true));
    d.app.admin.tab = Tab::Settings;
    // Another setting is saved and the page loads again: what is typed and not saved yet stays.
    let typed = |d: &mut Drive, t, v: &str| drop(d.app.update(Message::Admin(Box::new(Msg::Text(t, v.into())))));
    typed(&mut d, crate::admin::Text::NavUrl, "http://nas:4533");
    let new = serde_json::from_value(serde_json::json!({
        "name": "Home", "library": "/srv/music", "library_ok": true, "sleep": "3-8", "navidrome": {}, "people": {"download": false}
    }));
    let _ = d.app.update(Message::Admin(Box::new(Msg::Settings(Ok(Box::new(new.unwrap()))))));
    assert_eq!((d.app.admin.form.name.as_str(), d.app.admin.form.url.as_str()), ("Home", "http://nas:4533"));
    d.settle();
    assert_eq!(d.find("Home").len(), 1, "the page has the new name at once");
    // An admin who isn't the owner reads the music folder, and can't type in it.
    if let Some(w) = &mut d.app.whoami {
        w.role = Some("admin".into());
    }
    d.settle();
    assert_eq!(d.find("Only the owner can change it").len(), 1);
}

/// The review's worst find: saving a new password for someone with an encrypted history erased it without a word.
#[test]
fn a_new_password_never_erases_a_history_unasked() {
    use crate::admin::{Ask, Msg, Secret, Tab};
    let mut d = Drive::new(Size::new(1440.0, 1700.0));
    let say = |d: &mut Drive, m: Msg| d.app.update(Message::Admin(Box::new(m))).units();
    let _ = d.app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(serde_json::json!({
        "scope": "owner", "account": "owner", "username": "maya", "role": "owner"
    })).unwrap())));
    d.app.route = Route::Admin;
    d.app.admin.tab = Tab::Users;
    let person = |encrypted: bool| -> tapedeck_core::AdminUser {
        serde_json::from_value(serde_json::json!({
            "account": "sara", "username": "sara", "display_name": "Sara", "role": "person", "history_encrypted": encrypted,
            "can": {"edit": true, "password": true, "role": true, "disable": true, "delete": true, "sessions": true}
        }))
        .unwrap()
    };
    for encrypted in [true, false] {
        d.app.admin.busy = false;
        d.app.admin.users = Load::Ready(vec![person(encrypted)]);
        d.app.admin.open = Some("sara".into());
        say(&mut d, Msg::PasswordStart(true));
        say(&mut d, Msg::PasswordTyped(Secret("longer-than-six".into())));
        let sent = say(&mut d, Msg::PasswordSave);
        assert_eq!((sent, d.app.admin.busy), if encrypted { (0, false) } else { (1, true) });
        if encrypted {
            d.settle();
            d.shot("erase-history");
            assert_eq!(d.find("Erase their history?").len(), 1);
            let no = d.find("Cancel").into_iter().next_back().unwrap().center();
            d.click(no);
            assert!(d.app.admin.ask.is_none() && !d.app.admin.busy);
            say(&mut d, Msg::PasswordSave);
            let yes = d.at_text("Erase, and set the password");
            d.click(yes);
            assert!(d.app.admin.busy && d.app.admin.ask != Some(Ask::Forget));
        }
    }
}

/// "Listening now" doesn't put someone's own encryption down to the owner.
#[test]
fn listening_now_says_whose_choice_it_is_that_a_song_is_not_shown() {
    let mut d = Drive::new(Size::new(1440.0, 1700.0));
    let _ = d.app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(serde_json::json!({
        "scope": "owner", "account": "ali", "username": "ali", "role": "admin"
    })).unwrap())));
    d.app.route = Route::Admin;
    let mut shown = |now: serde_json::Value| {
        let o = serde_json::from_value(serde_json::json!({ "now_playing": [{ "user": now, "device": "Tapedeck on Mac", "private": true, "track": null }] }));
        d.app.admin.overview = Load::Ready(o.unwrap());
        d.frame();
        ["Hidden by the owner", "Listening privately", "Their history is encrypted"].map(|words| d.find(words).len())
    };
    assert_eq!(shown(serde_json::json!({ "account": "sara", "display_name": "Sara", "history_encrypted": true })), [0, 1, 1]);
    assert_eq!(shown(serde_json::json!({ "account": "owner", "display_name": "Maya", "history_encrypted": false })), [1, 0, 0]);
    assert_eq!(shown(serde_json::json!({ "account": "owner", "display_name": "Maya" })), [1, 0, 0], "a server that doesn't say yet");
}

/// "Don't recommend this" on a song you like: Undo gives the like back, and so does a server that refuses.
#[test]
fn turning_a_liked_song_down_can_be_taken_back_whole() {
    let mut d = home(Size::new(1440.0, 900.0));
    let t = song("genius-mix4", "c");
    let _ = d.app.update(Message::LikesLoaded(0, Ok(vec![song("r1", "c"), t.clone()])));
    let _ = d.app.update(Message::Like(t.clone()));
    assert!(d.app.is_liked(&t));
    let here = |d: &Drive| (d.app.is_liked(&t), d.app.likes.ready().unwrap().len(), d.app.feed.ready().unwrap().shelves[0].items.len());
    for refused in [false, true] {
        let _ = d.app.update(Message::NotForMe(Box::new(t.clone())));
        assert_eq!(here(&d), (false, 1, 8));
        let _ = d.app.update(if refused { Message::TurnedDown(0, Box::new(t.clone()), Err("no answer".into())) } else { Message::NotForMeUndo });
        assert_eq!(here(&d), (true, 2, 9));
    }
    assert!(toast_is(&d.app, "Not saved: no answer"));
    // Undone while the first word is still on its way: it is taken back after that one, and per song.
    let other = song("genius-mix5", "c");
    let sent = |d: &mut Drive, m: Message| d.app.update(m).units();
    let _ = sent(&mut d, Message::NotForMe(Box::new(t.clone())));
    assert_eq!(sent(&mut d, Message::NotForMeUndo), 0, "not before the first has arrived");
    let _ = sent(&mut d, Message::NotForMe(Box::new(other.clone())));
    assert_eq!(sent(&mut d, Message::TurnedDown(0, Box::new(other), Ok(()))), 0);
    assert_eq!(sent(&mut d, Message::TurnedDown(0, Box::new(t.clone()), Ok(()))), 1);
    // The server has it and Undo fails: the page asks the server what is true.
    assert!(sent(&mut d, Message::TakenBack(0, Box::new(t.clone()), true, Err("no answer".into()))) > 2);
    // "Clear my taste" clears that list too.
    d.app.turned_down = Load::Ready(vec![Default::default()]);
    let _ = d.app.update(Message::TasteReset(0, Ok(Default::default())));
    assert_eq!(d.app.turned_down.ready().map(Vec::len), Some(0));
}

/// "Don't recommend this" also takes the song out of what is still to come of a mix, a radio or Autoplay, as in the web
/// player. What plays now plays on, a list you chose keeps the song, and Undo or a server that refuses puts it back.
#[test]
fn a_song_turned_down_leaves_what_is_still_to_come() {
    let queued = |d: &Drive| d.app.queue.tracks().iter().filter_map(|t| t.video_id.clone()).collect::<Vec<_>>();
    let no = |d: &mut Drive, v: &str| drop(d.app.update(Message::NotForMe(Box::new(song(v, "c")))));
    let mut d = home(Size::new(1440.0, 900.0));
    let _ = d.app.update(Message::PlayShelf(0, 0));
    let all = queued(&d);
    for refused in [false, true] {
        no(&mut d, "genius-mix2");
        assert_eq!(queued(&d), [&all[..2], &all[3..]].concat(), "it would play two songs later");
        let _ = d.app.update(if refused { Message::TurnedDown(0, Box::new(song("genius-mix2", "c")), Err("no answer".into())) } else { Message::NotForMeUndo });
        assert_eq!(queued(&d), all, "back where it was");
    }
    // Undone when the music is past its place: it comes next.
    no(&mut d, "genius-mix2");
    let _ = d.app.update(Message::QueueJump(4));
    let _ = d.app.update(Message::NotForMeUndo);
    assert_eq!(queued(&d)[4..6], ["genius-mix5", "genius-mix2"]);
    // Undone when something else plays: that list stays as it is.
    no(&mut d, "genius-mix2");
    let _ = d.app.update(Message::PlayList(vec![song("z", "c"), song("y", "c")], 0));
    let _ = d.app.update(Message::NotForMeUndo);
    assert_eq!(queued(&d), ["z", "y"]);
    // Autoplay's pick goes, a song of the list itself stays.
    let picks = Message::AutoplayLoaded(0, d.app.queue.generation(), Ok(vec![song("p1", "c"), song("p2", "c")]));
    let _ = d.app.update(picks);
    no(&mut d, "p1");
    no(&mut d, "y");
    assert_eq!(queued(&d), ["z", "y", "p2"]);
    // A radio. The song that plays is turned down too: it plays on.
    let mut d = home(Size::new(1440.0, 900.0));
    let _ = d.app.update(Message::RadioLoaded(0, Ok(vec![song("r1", "c"), song("r2", "c"), song("r3", "c")])));
    no(&mut d, "r2");
    no(&mut d, "r1");
    assert_eq!(queued(&d), ["r1", "r3"]);
    // A song was taken out of the listening history while the mix plays: Home, and with it the mix, is asked for again.
    let mut d = home(Size::new(1440.0, 900.0));
    let made_again = d.app.feed.ready().cloned().unwrap();
    let _ = d.app.update(Message::PlayShelf(0, 0));
    let _ = d.app.update(Message::Go(Route::History));
    assert_eq!(d.app.update(Message::HistoryChanged(Ok(()))).units(), 2, "the server is asked for Home and Profile at once");
    let _ = d.app.update(Message::FeedLoaded(0, d.app.feed_seq, Ok(made_again)));
    no(&mut d, "genius-mix2");
    assert_eq!(queued(&d), [&all[..2], &all[3..]].concat(), "it is still known as a song of that mix");
}

/// Where this computer has no server of its own, the sign-in form leads back to setting one up on it.
#[test]
fn the_sign_in_form_leads_back_to_a_server_on_this_computer() {
    let link = "Set up Tapedeck on this computer instead";
    let mut d = Drive::new(Size::new(1440.0, 900.0));
    d.app.route = Route::Login;
    d.settle();
    assert!(d.find(link).is_empty(), "it has one");
    d.app.can_set_up_here = true;
    d.settle();
    d.shot("sign-in");
    let mut out = Vec::new();
    d.at = mouse::Cursor::Available(d.at_text(link));
    let mut ui = UserInterface::build(d.app.view(), d.size, std::mem::take(&mut d.cache), &mut d.r);
    for e in [iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left), iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)] {
        let _ = ui.update(&[Event::Mouse(e)], d.at, &mut d.r, &mut clipboard::Null, &mut out);
    }
    d.cache = ui.into_cache();
    assert!(matches!(out[..], [Message::SetUpHere]), "{out:?}");
}

/// Continue with a link the server refuses (a playlist that is still private) goes on, and the next steps say why nothing was
/// imported. Tapedeck itself says it when the welcome was closed before the answer.
#[test]
fn a_link_refused_after_continue_is_said() {
    let said = "YouTube Music won't show this playlist: it's private or it doesn't exist. In YouTube Music, set its privacy to Public or Unlisted.";
    let line = format!("Can't import that link: {said}");
    for closed_first in [false, true] {
        let mut d = Drive::new(Size::new(980.0, 660.0));
        d.app.client = answering("400 Bad Request", serde_json::json!({ "error": said })).0;
        let _ = d.app.update(Message::Onboard(Ob::Start(Step::Playlists, false)));
        let _ = d.app.update(Message::Onboard(Ob::Link(LINK.into())));
        let refused = run(d.app.update(Message::Onboard(Ob::Next)), 1).remove(0);
        if closed_first {
            let _ = d.app.update(Message::Onboard(Ob::Finish));
            let _ = d.app.update(refused);
            assert!(toast_is(&d.app, &line), "{:?}", d.app.toast);
            continue;
        }
        let _ = d.app.update(refused);
        for step in [Step::Phone, Step::Done] {
            assert_eq!(d.app.onboarding_step(), Some(step));
            d.frame();
            d.shot(&format!("refused-{step:?}"));
            assert_eq!(d.find(&line).len(), 1, "{step:?}");
            let _ = d.app.update(Message::Onboard(Ob::Next));
        }
    }
}

/// Spotify shows an app without an account the first 100 songs of a playlist: the welcome doesn't call that every song, and
/// the playlist's page says it too, like for one imported from the search pane.
#[test]
fn a_cut_off_playlist_from_the_welcome_says_so() {
    let mut d = Drive::new(Size::new(980.0, 660.0));
    let _ = d.app.update(Message::Onboard(Ob::Start(Step::Playlists, false)));
    let _ = d.app.update(Message::Onboard(Ob::Link(LINK.into())));
    let _ = d.app.update(Message::Onboard(Ob::Import));
    let _ = d.app.update(answer(&d.app, Ob::Imported(Ok(started("td-1", 100, true)))));
    for (missed, line) in [
        (0, "The first 100 songs are in your playlist. Spotify shows only the first 100 songs to apps without an account."),
        (2, "2 of them aren't in the catalog; the rest are in your playlist. Spotify shows only the first 100 songs to apps without an account."),
    ] {
        let _ = d.app.update(answer(&d.app, Ob::PlaylistLoaded(Ok(my_list("td-1", "ready", 100 - missed, missed)))));
        d.frame();
        d.shot(&format!("cut-off-{missed}"));
        assert_eq!(d.find(line).len(), 1, "{line}");
    }
    let _ = d.app.update(Message::Onboard(Ob::Finish));
    let _ = d.app.update(Message::Go(Route::MyPlaylist("td-1".into())));
    let _ = d.app.update(page(&d.app, "td-1", Ok(my_list("td-1", "ready", 100, 0))));
    assert_eq!(d.app.playlist_notes(), [Note::Truncated]);
}

/// The app's own server has no `tapedeck` command to type: your own page under Manage server hands out the one that works.
#[test]
fn your_own_page_hands_out_the_command_that_sets_your_password() {
    let mut d = Drive::new(Size::new(1440.0, 900.0));
    let _ = d.app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(serde_json::json!({
        "scope": "owner", "account": "owner", "username": "maya", "role": "owner"
    })).unwrap())));
    d.app.route = Route::Admin;
    d.app.admin.tab = crate::admin::Tab::Users;
    d.app.admin.open = Some("owner".into());
    for (command, buttons) in [(None, 0), (Some("tapedeck account password owner"), 1)] {
        let me = serde_json::json!({ "account": "owner", "display_name": "Maya", "role": "owner", "you": true, "can": {"edit": true}, "password_command": command });
        d.app.admin.users = Load::Ready(vec![serde_json::from_value(me).unwrap()]);
        d.settle();
        assert_eq!(d.find("Copy command").len(), buttons, "an older server sends no command");
    }
    d.shot("own-page");
    let copy = d.at_text("Copy command");
    d.click(copy);
    assert!(toast_is(&d.app, "Command copied"), "{:?}", d.app.toast);
}

/// The menu on a card closes when a playlist was picked in it, and on Escape.
#[test]
fn the_menu_on_a_card_closes() {
    let mut d = home(Size::new(1440.0, 900.0));
    let t = song("more1", "c");
    let open = |d: &mut Drive| {
        let _ = d.app.update(Message::CardMenu(Some(Box::new((song("more1", "c"), Point::new(400.0, 400.0))))));
        let _ = d.app.update(Message::CardAction(RowAct::AddTo));
        assert!(d.app.card_menu.is_some());
    };
    for m in [Message::AddToPlaylist("td-1".into(), t.clone()), Message::AlreadyIn("Road trip".into()), Message::NewPlaylist(Some(t))] {
        open(&mut d);
        let _ = d.app.update(m);
        assert!(d.app.card_menu.is_none());
    }
    open(&mut d);
    let physical_key = keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified);
    let (key, modified_key) = (K::Named(Named::Escape), K::Named(Named::Escape));
    let _ = d.app.update(Message::Key(keyboard::Event::KeyPressed { key, modified_key, physical_key, location: keyboard::Location::Standard, modifiers: Modifiers::default(), text: None, repeat: false }, false));
    assert!(d.app.card_menu.is_none());
}

/// "Add to playlist" offers the playlists someone shared for editing, also to a person with many of their own, and never
/// one shared for listening only.
#[test]
fn a_playlist_shared_for_editing_is_in_the_add_menu() {
    use crate::social::Msg as So;
    let shared = |id: &str, name: &str, role: &str| tapedeck_core::WithMe { id: Some(id.into()), name: name.into(), role: role.into(), ..Default::default() };
    for own in [1, 12] {
        let mut d = home(Size::new(1440.0, 900.0));
        let mine = lists(&d.app, Ok((0..own).map(|i| my_row(&format!("td-{i}"), &format!("Mine {i}"), "ready", 4)).collect()));
        let _ = d.app.update(mine);
        let _ = d.app.update(so(So::WithMe(Ok(vec![shared("td-s", "Road trip", "editor"), shared("td-v", "Look only", "viewer")]))));
        let _ = d.app.update(Message::CardMenu(Some(Box::new((song("more1", "c"), Point::new(400.0, 400.0))))));
        let _ = d.app.update(Message::CardAction(RowAct::AddTo));
        d.settle();
        // The sidebar lists these names too: only what is inside the menu counts.
        let mut in_menu = |what: &str| d.find(what).iter().any(|r| r.x > 400.0 && r.x < 400.0 + th::MENU_W && r.y > 400.0);
        assert!(in_menu("Road trip"), "beside {own} of their own");
        assert!(!in_menu("Look only"), "the server refuses songs from someone who may only listen");
        assert_eq!((0..own).filter(|i| in_menu(&format!("Mine {i}"))).count(), own);
        let added = run(d.app.update(Message::AddToPlaylist("td-s".into(), song("more1", "c"))), 1);
        assert!(matches!(&added[..], [Message::AddedToPlaylist(_, name, _)] if name == "Road trip"), "{added:?}");
    }
}

/// The "Add to playlist" menu holds every playlist. It gets no taller for that: the older ones are a scroll away.
#[test]
fn an_older_playlist_is_a_scroll_away_in_the_add_menu() {
    let mut d = home(Size::new(1440.0, 900.0));
    let mine = lists(&d.app, Ok((0..30).map(|i| my_row(&format!("td-{i}"), &format!("Mine {i}"), "ready", 4)).collect()));
    let _ = d.app.update(mine);
    let _ = d.app.update(Message::CardMenu(Some(Box::new((song("more1", "c"), Point::new(400.0, 400.0))))));
    let _ = d.app.update(Message::CardAction(RowAct::AddTo));
    d.settle();
    d.shot("add-menu-30");
    let _ = d.app.update(Message::PickerHas("more1".into(), Ok(vec!["td-29".into()])));
    // Home and the sidebar have these names too: below and right of where the menu opened are only its own.
    let mut row = |what: &str| d.find(what).into_iter().find(|r| r.x > 400.0 && r.y > 400.0).unwrap_or_else(|| panic!("{what} can't get a song")).center();
    let (newest, oldest) = (row("Mine 0"), row("Mine 29"));
    d.move_to(newest);
    d.wheel(0.0, -5000.0);
    d.shot("add-menu-30-end");
    // At its end the last row is where the menu ends.
    d.click(Point::new(oldest.x, 400.0 + (th::ADD_MENU_ROWS as f32 + 1.0) * th::MENU_ROW));
    assert_eq!(d.app.toast.as_ref().map(|(_, t, _)| t.as_str()), Some("Already in Mine 29"));
}

/// In the phone layout too a press shows what it opens: the menu of a cover, and the speakers from Settings.
#[test]
fn a_narrow_window_shows_the_menus_it_opens() {
    let mut d = Drive::new(Size::new(720.0, 1500.0));
    assert!(d.app.narrow());
    let album = Track { kind: Kind::Album, video_id: None, album_id: Some("a1".into()), ..song("First album", "c") };
    d.app.search_q = "first".into();
    d.app.palette.filter = Filter::Albums;
    d.app.search = Load::Ready(SearchAll { albums: vec![album], ..Default::default() });
    d.app.route = Route::Search;
    d.settle();
    let card = d.find("card")[0].center();
    d.move_to(card);
    d.send(&[Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Right))]);
    assert!(d.app.card_menu.is_some());
    assert_eq!(d.find("Open album").len(), 1, "its menu is on the screen");
    let _ = d.app.update(Message::CardMenu(None));

    d.app.speaker_picker = true;
    d.calls.borrow_mut().speaker = Some("Kitchen (AirPlay)".into());
    d.app.route = Route::Settings;
    d.settle();
    let change = d.at_text("Change");
    d.click(change);
    d.shot("speakers-720");
    // The list opens under the button; its first line goes back to the computer's own speaker.
    let first = th::BUTTON_SM_H / 2.0 + 2.0 * th::S4 + th::MENU_ROW / 2.0;
    d.click(Point::new(change.x, change.y + first));
    assert_eq!((d.calls.borrow().speaker.clone(), d.app.speakers.is_none()), (None, true), "a press in the list picks it");
}

/// What the server's owner does not allow is not offered.
#[test]
fn what_a_person_may_not_do_is_not_shown() {
    let mut d = home(Size::new(1440.0, 900.0));
    let who = |may: bool| -> tapedeck_core::WhoAmI {
        serde_json::from_value(serde_json::json!({
            "scope": "owner", "account": "sara", "username": "sara", "role": "person",
            "may": {"download": may, "import": may, "social": may}
        }))
        .unwrap()
    };
    let t = song("x", "c");
    for may in [true, false] {
        let _ = d.app.update(Message::WhoAmILoaded(0, Ok(who(may))));
        assert_eq!(d.app.download_of(&t).is_some(), may);
        d.app.route = Route::Settings;
        d.settle();
        assert_eq!(!d.find("Bring your library").is_empty(), may);
        assert!(d.find("Hidden songs, and what AI agents may do").is_empty(), "those are the server owner's");
        assert!(d.find("Manage server").is_empty() && d.app.manage_route().is_none());
        d.app.social.friends = Load::Ready(Default::default());
        assert_eq!(d.app.has_social(), may);
        d.app.route = Route::Album("a".into());
        d.app.album = Load::Ready(serde_json::from_value(serde_json::json!({"album_id": "a", "title": "A", "tracks": []})).unwrap());
        assert_eq!(d.app.page_download().is_some(), may);
    }
}

/// What AI agents may see is the server's owner's to say. The server refuses everyone else, an admin too, so nobody else
/// is offered it, and nothing is called hidden before the server has agreed.
#[test]
fn only_the_servers_owner_is_offered_what_agents_may_see() {
    let mut d = Drive::new(Size::new(1440.0, 1500.0));
    d.app.permissions = Load::Ready(Permissions::default());
    d.app.rules = Load::Ready(Vec::new());
    d.app.route = Route::Privacy;
    // A server without the admin pages sends no role.
    for (account, role, owns) in [("sara", Some("person"), false), ("omar", Some("admin"), false), ("sara", None, false), ("owner", None, true), ("owner", Some("owner"), true)] {
        let who = serde_json::json!({"scope": "owner", "account": account, "role": role});
        let _ = d.app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(who).unwrap())));
        for item in [PItem::Song(0), PItem::Album(0), PItem::Artist(0)] {
            assert_eq!(palette::actions(&d.app, item).iter().any(|a| a.action == Action::Hide), owns, "{account}, {role:?}: {item:?}");
        }
        assert_eq!(d.app.update(Message::Hide(song("x", "c"))).units() > 0, owns, "{account}, {role:?}");
        assert!(d.app.toast.is_none(), "{account}, {role:?}: the server hasn't answered");
        d.settle();
        assert_eq!(d.find("Add a song, artist or album").len(), usize::from(owns), "{account}, {role:?}");
        let likes = |d: &Drive| d.app.permissions.ready().unwrap().likes;
        let (before, row) = (likes(&d), d.at_text("Read likes"));
        let toggle = d.find("switch").into_iter().find(|s| (s.center_y() - row.y).abs() < 30.0).expect("its switch");
        d.click(toggle.center());
        assert_eq!(likes(&d) != before, owns, "{account}, {role:?}");
    }
    let _ = d.app.update(Message::Hidden(Ok("x by Artist X".into())));
    assert!(toast_is(&d.app, "Hidden from agents: x by Artist X"));
    let _ = d.app.update(Message::Hidden(Err("server said 403".into())));
    assert!(toast_is(&d.app, "Not hidden: server said 403"));
}

/// Nor in the command pane, where a pasted link is read too.
#[test]
fn the_command_pane_offers_only_what_a_person_may_do() {
    const SPOTIFY: &str = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M";
    const YOUTUBE: &str = "https://music.youtube.com/playlist?list=PLx1y2abcdef";
    let person = |download: bool, import: bool| {
        let (mut app, _) = test_app();
        let who = serde_json::json!({
            "scope": "owner", "account": "sara", "username": "sara", "role": "person",
            "may": {"download": download, "import": import, "social": true}
        });
        let _ = app.update(Message::WhoAmILoaded(0, Ok(serde_json::from_value(who).unwrap())));
        let _ = app.update(Message::PlayList(vec![song("x", "c")], 0));
        let _ = app.update(Message::CommandPalette(true));
        app
    };
    let mut wrong = Vec::new();
    for (download, import) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut app = person(download, import);
        for (typed, action, may) in [
            ("", Action::Download, download),
            ("", Action::Paste, import),
            ("abba", Action::Download, download),
            ("abba", Action::Paste, import),
            (SPOTIFY, Action::DownloadAll, download),
            (SPOTIFY, Action::ImportPlaylist, import),
            (YOUTUBE, Action::ImportPlaylist, import),
            ("https://music.apple.com/gb/album/currents/1440838039", Action::ImportPlaylist, import),
        ] {
            let _ = app.update(Message::SearchInput(typed.into()));
            if typed == "abba" {
                let list = Track { title: "Hits".into(), kind: Kind::Playlist, playlist_id: Some("PLa".into()), ..Default::default() };
                let _ = app.update(Message::SearchDone(app.search_seq, Ok(SearchAll { playlists: vec![list], ..search_result() })));
            }
            let _ = app.view();
            let rows: Vec<_> = palette::items(&app).into_iter().map(|i| palette::actions(&app, i)).collect();
            // A row that does nothing is no better than one that is refused.
            if rows.iter().flatten().any(|a| a.action == action) != may || rows.iter().any(Vec::is_empty) {
                wrong.push((download, import, typed, action));
            }
        }
    }
    assert!(wrong.is_empty(), "(may download, may import, typed, action): {wrong:#?}");
    // A YouTube Music playlist still opens: looking at it brings nothing over. The row says so, and Return does it.
    let mut app = person(true, false);
    let _ = app.update(Message::SearchInput(YOUTUBE.into()));
    assert_eq!(palette::link_title(&app).as_deref(), Some("Open playlist"));
    let first = palette::actions(&app, PItem::Link).remove(0);
    assert!(matches!((first.action, first.caps), (Action::Go(Route::Playlist(_)), [crate::widgets::Cap::Ret])));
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

/// A server as old as the one in 0.5.2 answers a search on Spotify with YouTube's songs, and refuses one for playlists.
/// Neither is offered there, nor still asked for when it was chosen on another server. 0.2.2 can do both, though it sends no
/// role either and gives its version as 0.2.1, like the older ones: what it has more is the privacy settings.
#[test]
fn an_older_server_is_not_asked_for_spotify_or_playlists() {
    for (role, privacy_settings) in [(Some("owner"), "200 OK"), (None, "200 OK"), (None, "403 Forbidden"), (None, "404 Not Found")] {
        let new = privacy_settings != "404 Not Found";
        let mut d = home(Size::new(1440.0, 900.0));
        (d.app.client, _) = answering(privacy_settings, serde_json::json!({"visitor_reporting": true, "has_visitor_id": false}));
        d.app.search_source = palette::SearchSource::Spotify;
        d.app.palette.filter = Filter::Playlists;
        let who = tapedeck_core::WhoAmI { scope: "owner".into(), account: "owner".into(), role: role.map(Into::into), ..Default::default() };
        for answer in run(d.app.update(Message::WhoAmILoaded(0, Ok(who.clone()))), 1) {
            let _ = d.app.update(answer);
        }
        if privacy_settings.starts_with("403") {
            // A refusal asks who this is once more. That answer must not ask for the settings again, and so on for ever.
            assert_eq!(d.app.update(Message::WhoAmILoaded(0, Ok(who))).units(), 0);
        }
        let asks = (d.app.search_source.api_value(), d.app.palette.filter.kind());
        assert_eq!(asks, if new { ("spotify", Some("playlists")) } else { ("youtube", None) }, "{role:?}, {privacy_settings}");
        d.app.route = Route::Settings;
        d.settle();
        assert_eq!(!d.find("Show videos in search").is_empty(), new, "{role:?}, {privacy_settings}");
        d.app.route = Route::NowPlaying; // no page behind the pane that has these words
        let _ = d.app.update(Message::CommandPalette(true));
        d.settle();
        assert!(!d.find("Albums").is_empty(), "the pane is open");
        for word in ["Spotify", "Playlists"] {
            assert_eq!(!d.find(word).is_empty(), new, "{word}, newer server: {new}");
        }
        d.app.palette.filter = Filter::Artists;
        let physical_key = keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified);
        let (key, modified_key) = (K::Named(Named::Tab), K::Named(Named::Tab));
        let _ = d.app.update(Message::Key(keyboard::Event::KeyPressed { key, modified_key, physical_key, location: keyboard::Location::Standard, modifiers: Modifiers::default(), text: None, repeat: false }, false));
        assert_eq!(d.app.palette.filter, if new { Filter::Playlists } else { Filter::All }, "\u{21e5} goes on to the next filter on screen");
    }
}

/// Return in the command pane is for what is typed: before its results are in, it neither pastes what is on the clipboard
/// over it nor opens what the search before it found. The pane's shortcuts wait too.
#[test]
fn return_in_the_pane_waits_for_the_search_that_is_typed() {
    let mut d = home(Size::new(1440.0, 900.0));
    let Message::Key(enter, _) = enter() else { unreachable!() };
    let enter = [Event::Keyboard(enter)];
    let _ = d.app.update(Message::CommandPalette(true));
    d.click(Point::new((d.size.width - th::PANE_W) / 2.0 + 150.0, th::PANE_TOP + th::PANE_FIELD / 2.0));
    // Nothing found yet, or the search failed: the only row is "Paste a playlist link".
    let _ = d.app.update(Message::SearchInput("abba".into()));
    let offered = d.find("Run").len();
    let mut pasted = d.send(&enter);
    let _ = d.app.update(Message::SearchDone(d.app.search_seq, Err("server said 502".into())));
    pasted += d.send(&enter);
    // Typed on: the rows are still abba's.
    let _ = d.app.update(Message::SearchDone(d.app.search_seq, Ok(search_result())));
    let _ = d.app.update(Message::SearchInput("queen".into()));
    let hidden = d.app.update(press("p", Modifiers::COMMAND | Modifiers::SHIFT)).units();
    d.app.mods = Modifiers::default();
    d.send(&enter);
    assert_eq!((pasted, hidden, &d.app.route), (0, 0, &Route::Discover));
    assert_eq!(offered, 0, "the footer offers a Return that does nothing");
    // Now they are queen's: Return plays the first song.
    let _ = d.app.update(Message::SearchDone(d.app.search_seq, Ok(search_result())));
    d.send(&enter);
    assert!(d.app.queue.current().is_some() && !d.app.palette.open);
}

/// Every row of the command pane can be reached, also when it lists more than fits: the wheel goes on to the last ones, and
/// the arrow keys take the list along.
#[test]
fn every_row_of_the_command_pane_can_be_reached() {
    let mut d = Drive::new(Size::new(1440.0, 900.0));
    let of = |kind: Kind, n: usize| -> Vec<Track> { (0..n).map(|i| Track { title: format!("{kind:?} {i}"), kind, ..song("x", "c") }).collect() };
    let found = || SearchAll { songs: of(Kind::Song, 4), albums: of(Kind::Album, 2), artists: of(Kind::Artist, 1), playlists: of(Kind::Playlist, 2) };
    d.tell(Message::CommandPalette(true));
    d.tell(Message::SearchInput("abba".into()));
    d.tell(Message::SearchDone(d.app.search_seq, Ok(found())));
    d.settle();
    d.move_to(Point::new((d.size.width - th::PANE_W) / 2.0 + 150.0, th::PANE_TOP + 300.0));
    d.wheel(0.0, -600.0);
    let all = "Show all results for \u{201c}abba\u{201d}";
    let last = "Paste a playlist link";
    assert_eq!([all, last].map(|row| d.in_sight("pane-list", row)), [true, true], "by the wheel");
    // New results: the list starts at its top again.
    d.tell(Message::SearchDone(d.app.search_seq, Ok(found())));
    assert!(d.in_sight("pane-list", "Artist 0"), "new results");
    let mut missed = Vec::new();
    d.tell(named_key(Named::ArrowUp, false));
    for row in ["Artist 0", "Song 0", "Song 1", "Song 2", "Song 3", "Album 0", "Album 1", "Playlist 0", "Playlist 1", all, last] {
        if !d.in_sight("pane-list", row) {
            missed.push(row);
        }
        d.tell(named_key(Named::ArrowDown, false));
    }
    assert!(missed.is_empty(), "selected and not to be seen: {missed:?}");
    // Their own playlists stand above the first song, which is selected: both are in sight for new results, and as they type on.
    d.app.my_playlists = Load::Ready(["abba 1", "abba 2", "abba 3"].map(|name| my_row(name, name, "ready", 3)).into());
    d.tell(Message::SearchDone(d.app.search_seq, Ok(found())));
    let new = ["abba 1", "Song 0"].map(|row| d.in_sight("pane-list", row));
    d.wheel(0.0, -600.0);
    let scrolled = !d.in_sight("pane-list", "abba 1");
    d.tell(Message::SearchInput("abb".into()));
    let typed = d.in_sight("pane-list", "abba 1");
    d.wheel(0.0, -600.0);
    d.tell(Message::Pasted(Some("abba".into())));
    let pasted = d.in_sight("pane-list", "abba 1");
    assert_eq!((new, scrolled, typed, pasted), ([true; 2], true, true, true), "(new results, by the wheel, typing on, pasting)");
}

/// A search that failed says so in the command pane, also where "Paste a playlist link" is in the list.
#[test]
fn a_failed_search_says_so_in_the_pane() {
    const SAID: &str = "Search failed: YouTube Music didn't answer";
    let mut d = home(Size::new(1440.0, 900.0));
    let _ = d.app.update(Message::CommandPalette(true));
    let _ = d.app.update(Message::SearchInput("abba".into()));
    let _ = d.app.update(Message::SearchDone(d.app.search_seq, Err("YouTube Music didn't answer".into())));
    d.settle();
    d.shot("pane-failed");
    assert!(!d.find("Paste a playlist link").is_empty());
    assert_eq!(d.find(SAID).len(), 1);
    // Not under a link that is pasted next: nothing is searched for then.
    let _ = d.app.update(Message::SearchInput("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".into()));
    d.settle();
    assert!(d.find(SAID).is_empty());
}

/// A link pasted on the Search page opens the pane and asks for no search. The page behind it, seen once the pane has
/// closed and after Back, shows results or that there are none, never the grey rows of a search on its way.
#[test]
fn the_search_page_does_not_wait_for_a_pasted_link() {
    for (link, found_before) in [
        ("https://music.youtube.com/browse/MPREb_x1", true),
        ("https://music.apple.com/gb/album/currents/1440838039", true),
        // The search typed before it is still on its way: its answer is dropped.
        ("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M", false),
    ] {
        let mut d = Drive::new(Size::new(1440.0, 900.0));
        let _ = d.app.update(Message::TopSearch("abba".into()));
        let abba = Message::SearchDone(d.app.search_seq, Ok(search_result()));
        if found_before {
            let _ = d.app.update(abba.clone());
        }
        let _ = d.app.update(Message::TopSearch(link.into()));
        assert!(d.app.palette.open && d.app.route == Route::Search);
        let _ = d.app.update(Message::CommandPalette(false));
        let _ = d.app.update(abba);
        assert_eq!(d.find("Search for music").len(), 1, "{link}");
        let _ = d.app.update(Message::Go(Route::Likes));
        let _ = d.app.update(Message::Back);
        assert_eq!(d.find("Search for music").len(), 1, "{link}, after Back");
    }
}

/// The server sends Profile twelve playlists and how many there are: that number is the one under the name.
#[test]
fn profile_says_how_many_playlists_there_are() {
    let mut d = Drive::new(Size::new(1440.0, 900.0));
    let cards: Vec<_> = (0..12).map(|n| serde_json::json!({ "id": format!("td-{n}"), "name": format!("Mix {n}"), "count": 1 })).collect();
    let sent = serde_json::json!({ "account": "sara", "display_name": "Sara", "stats": {}, "playlist_count": 40, "playlists": cards });
    d.app.route = Route::Profile;
    let _ = d.app.update(Message::ProfileLoaded(0, Ok(serde_json::from_value(sent).unwrap())));
    d.settle();
    assert_eq!(d.find("40 playlists").len(), 1, "it says {} times 12 playlists", d.find("12 playlists").len());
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

/// The server cuts every import at 1,000 songs. Only a Spotify playlist may be explained with Spotify's own limit.
#[test]
fn a_long_youtube_playlist_is_not_blamed_on_spotify() {
    const SPOTIFY_LIMIT: &str = "Spotify shows only the first 100 songs to apps without an account.";
    for (source, says_spotify) in [("spotify", true), ("youtube", false)] {
        let mut d = Drive::new(Size::new(1440.0, 900.0));
        let _ = d.app.update(Message::Imported(0, LINK.into(), None, Ok(started("td-1", 1000, true))));
        let list = MyPlaylist { source: Some(source.into()), ..my_list("td-1", "ready", 3, 0) };
        let loaded = page(&d.app, "td-1", Ok(list));
        let _ = d.app.update(loaded);
        d.frame();
        assert_eq!(!d.find(SPOTIFY_LIMIT).is_empty(), says_spotify, "{source}");
        assert_eq!(!d.find("Tapedeck imports only the first 1,000 songs of a playlist.").is_empty(), !says_spotify, "{source}");
    }
}

/// The app was open and idle when this account began a jam on another device: that jam does not start playing here by
/// itself. The Friends panel offers it, because the server lets this account into no other jam meanwhile.
#[test]
fn a_jam_begun_on_another_device_is_offered_and_not_started() {
    use crate::social::Msg as So;
    let mut d = Drive::new(Size::new(1440.0, 900.0));
    let _ = d.app.open_right(crate::app::RightPanel::Friends);
    let polled = |jam| so(So::Jams(Ok(tapedeck_core::Jams { jam, invites: vec![] })));
    let _ = d.app.update(polled(None)); // the first look after a start: in no jam
    let _ = d.app.update(polled(Some(jam_state(1, 0, false, 0.0))));
    assert_eq!(d.calls.borrow().loads, 0, "a song was put on by itself");
    assert!(d.app.social.jam.is_none());
    d.settle();
    assert!(!d.find("Sara's Jam").is_empty() && d.find("Start a Jam").is_empty());
    let p = d.at_text("Listen here");
    d.click(p);
    assert!(d.app.social.busy, "asks the server where the jam is now");
    let _ = d.app.update(polled(Some(jam_state(1, 0, false, 0.0))));
    assert!(!d.find("Listen here").is_empty(), "the card stays until that answer is here");
    let failed = d.app.update(so(So::Entered(false, Err("Sara's Jam is over: the host ended it.".into()))));
    assert_eq!(failed.units(), 2, "says so, and looks for jams again at once");
    let _ = d.app.update(so(So::Entered(false, Ok(jam_state(2, 1, false, 0.0)))));
    assert_eq!(d.app.queue.current().and_then(|t| t.video_id.as_deref()), Some("b"));
    let _ = d.app.update(so(So::Leave));
    assert!(d.find("Listen here").is_empty(), "left, so there is nothing to offer");
}
