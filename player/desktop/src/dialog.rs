//! The app's own modal card: the update window, the Move to Applications prompt and the Backrooms questions. Laid out
//! like the standard macOS update window (app icon on the left, a bold title, a sentence, then the buttons along the
//! bottom with the default one on the right), drawn with the player's tokens so it sits calmly over the dimmed window
//! on every OS.
use iced::keyboard::{self, key::Named};
use iced::widget::{Space, button, column, container, image, opaque, row, stack, text};
use iced::{Background, Element, Length, Padding};
use std::sync::LazyLock;
use tapedeck_ui::theme::{self as th, Type};

/// The app icon (`packaging/AppIcon.icns`, its 256-px image), loaded once.
static ICON: LazyLock<image::Handle> = LazyLock::new(|| image::Handle::from_bytes(include_bytes!("../assets/app/icon-256.png").as_slice()));

/// Wide enough for the update window's three buttons in one row (Skip This Version, Remind Me Later, Install
/// Update: about 420 px with their gaps) beside the icon column. At 540 the last one wrapped onto two lines.
pub const CARD_W: f32 = 600.0;
const ICON_SIZE: f32 = 64.0;
const R_ICON: f32 = 14.0;
const CARD_PAD: f32 = 24.0;
/// Space kept between the card and the window's edges in a narrow window.
const WINDOW_MARGIN: f32 = 16.0;

pub fn t<'a>(s: impl text::IntoFragment<'a>, ty: Type, color: iced::Color) -> text::Text<'a> {
    text(s).size(ty.size).line_height(text::LineHeight::Absolute(ty.line.into())).font(ty.font).color(color)
}

/// A dialog button: `primary` is the default action (light fill, dark ink), the rest are quiet fills.
pub fn button_<'a, M: Clone + 'a>(label: &'a str, primary: bool, on: Option<M>) -> Element<'a, M> {
    let ink = if primary { th::INVERSE } else { th::TEXT };
    // One line always: a label that wraps spills out of the pill.
    let label = t(label, th::BUTTON, ink).wrapping(text::Wrapping::None);
    let b = button(container(label).center_y(th::BUTTON_H)).padding([0.0, 16.0]).height(th::BUTTON_H).style(
        move |_, status| {
            let bg = match (primary, status) {
                (true, button::Status::Disabled) => th::fade(th::TEXT, th::DISABLED),
                (true, _) => th::TEXT,
                (false, button::Status::Hovered | button::Status::Pressed) => th::FILL_3,
                (false, _) => th::FILL_2,
            };
            button::Style { background: Some(Background::Color(bg)), text_color: ink, border: th::radius(th::R_PILL), ..Default::default() }
        },
    );
    match on {
        Some(m) => b.on_press(m).into(),
        None => b.into(),
    }
}

/// A text link in the accent colour (opens a page; never a primary action).
pub fn link<'a, M: Clone + 'a>(label: &'a str, on: M) -> Element<'a, M> {
    button(t(label, th::SECONDARY, th::ACCENT))
        .padding(0)
        .style(|_, _| button::Style { background: None, text_color: th::ACCENT, ..Default::default() })
        .on_press(on)
        .into()
}

/// Buttons along the bottom: `left` sits at the left edge (Skip This Version, Download Page), `right` at the right
/// edge with the default action last.
pub fn buttons<'a, M: 'a>(left: Vec<Element<'a, M>>, right: Vec<Element<'a, M>>) -> Element<'a, M> {
    row(left).push(Space::new().width(Length::Fill)).extend(right).spacing(th::S8).align_y(iced::Center).into()
}

/// The card: icon on the left, `body` (title, sentence, anything else) beside it, `actions` (if any) underneath, over a scrim
/// that dims the window and takes every click, so the player underneath can't be used while it shows.
pub fn modal<'a, M: 'a>(body: Element<'a, M>, actions: Option<Element<'a, M>>) -> Element<'a, M> {
    let icon = image(ICON.clone()).width(ICON_SIZE).height(ICON_SIZE).border_radius(R_ICON);
    let top = row![icon, container(body).width(Length::Fill)].spacing(th::S20);
    let under = actions.map(|a| container(a).padding(Padding { left: ICON_SIZE + th::S20, ..Padding::ZERO }));
    let card = container(column![top].push(under).spacing(th::S20))
        .padding(CARD_PAD)
        // CARD_W wide, or the window's width less a margin when the window is narrower.
        .width(Length::Fill)
        .max_width(CARD_W)
        .style(|_| container::Style {
            background: Some(th::SOLID.into()),
            border: th::border(th::LINE_2, th::R_PANEL),
            shadow: th::SHADOW_PANE[0],
            ..Default::default()
        });
    let scrim = container(Space::new().width(Length::Fill).height(Length::Fill))
        .style(|_| container::Style { background: Some(th::SCRIM.into()), ..Default::default() });
    key_trap(stack![opaque(scrim), container(opaque(card)).center(Length::Fill).padding(WINDOW_MARGIN)])
}

/// Keeps the keyboard away from the layers under `content`. `opaque` stops only mouse presses, and a text field that
/// had focus before the card appeared (⌘K, a playlist name, the sign-in form) would otherwise still take typing and
/// Return. Key presses and releases and input-method text are marked captured here, so the stack under the card never
/// receives them; the window's key subscription still does, which is how Escape reaches the card (`card_key`).
/// Modifier changes pass, so the player doesn't keep a stale ⌘ or ⇧.
pub fn key_trap<'a, M, Theme, Renderer>(
    content: impl Into<iced::Element<'a, M, Theme, Renderer>>,
) -> iced::Element<'a, M, Theme, Renderer>
where
    M: 'a,
    Theme: 'a,
    Renderer: iced::advanced::Renderer + 'a,
{
    iced::Element::new(KeyTrap { content: content.into(), trap: true, overlays: true })
}

/// The player while a card is over it: its overlays (the first-run tour's bubble, an open popup menu) aren't drawn,
/// since iced draws overlays above every layer, the card included. They come back as they were once the card closes.
pub fn without_overlays<'a, M, Theme, Renderer>(
    content: impl Into<iced::Element<'a, M, Theme, Renderer>>,
) -> iced::Element<'a, M, Theme, Renderer>
where
    M: 'a,
    Theme: 'a,
    Renderer: iced::advanced::Renderer + 'a,
{
    iced::Element::new(KeyTrap { content: content.into(), trap: false, overlays: false })
}

/// The window: `base` (the player, or setup's screens) with `card` over it when one shows. Always a stack with `base`
/// first, and the wrapper forwards its tag, state, children and diff to `base`, so opening or closing a card only adds
/// or drops the stack's second child: iced keeps every widget's state underneath (scroll positions, a field's text
/// and focus) instead of rebuilding it, which would jump Library, Discover or the queue back to the top.
pub fn over<'a, M, Theme, Renderer>(
    base: iced::Element<'a, M, Theme, Renderer>,
    card: Option<iced::Element<'a, M, Theme, Renderer>>,
) -> iced::Element<'a, M, Theme, Renderer>
where
    M: 'a,
    Theme: 'a,
    Renderer: iced::advanced::Renderer + 'a,
{
    match card {
        Some(card) => stack![without_overlays(base), card].into(),
        None => stack![base].into(),
    }
}

/// A pass-through wrapper: `trap` keeps keys from the layers underneath (`key_trap`), `overlays: false` hides the
/// content's overlays (`without_overlays`).
struct KeyTrap<'a, M, Theme, Renderer> {
    content: iced::Element<'a, M, Theme, Renderer>,
    trap: bool,
    overlays: bool,
}

/// The events `KeyTrap` keeps from the layers underneath.
/// Input-method events that only clear a composition (`Closed`, an empty `Preedit`) pass: a field underneath that was
/// composing (Japanese, or a dead key such as ⌥E) when the card opened must still hear that it ended, or its
/// half-typed text stays painted over the card. They change no text and submit nothing.
fn trapped(e: &iced::Event) -> bool {
    use iced::advanced::input_method::Event as Ime;
    match e {
        iced::Event::Keyboard(keyboard::Event::KeyPressed { .. } | keyboard::Event::KeyReleased { .. }) => true,
        iced::Event::InputMethod(Ime::Closed) => false,
        iced::Event::InputMethod(Ime::Preedit(text, _)) => !text.is_empty(),
        iced::Event::InputMethod(Ime::Opened | Ime::Commit(_)) => true,
        _ => false,
    }
}

/// Run when a card appears: whatever had keyboard focus underneath (a search field, a rename) lets go, so the
/// system's input method turns off while the card is up.
pub fn unfocus_underneath<M: Send + 'static>() -> iced::Task<M> {
    iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus::<()>()).discard()
}

impl<M, Theme, Renderer> iced::advanced::Widget<M, Theme, Renderer> for KeyTrap<'_, M, Theme, Renderer>
where
    Renderer: iced::advanced::Renderer,
{
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> iced::Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> iced::Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.content.as_widget().draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content.as_widget_mut().operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, M>,
        viewport: &iced::Rectangle,
    ) {
        self.content.as_widget_mut().update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
        if self.trap && trapped(event) {
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &Renderer,
    ) -> iced::advanced::mouse::Interaction {
        self.content.as_widget().mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &Renderer,
        viewport: &iced::Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, M, Theme, Renderer>> {
        if !self.overlays {
            return None;
        }
        self.content.as_widget_mut().overlay(tree, layout, renderer, viewport, translation)
    }
}

/// Title and sentence, the top of every card.
pub fn heading<'a, M: 'a>(title: impl text::IntoFragment<'a>, line: impl text::IntoFragment<'a>) -> iced::widget::Column<'a, M> {
    column![t(title, th::SECTION, th::TEXT), t(line, th::BODY_SM, th::TEXT_2)].spacing(th::S6)
}

/// What a key does while a card shows. `opaque` only stops the mouse, so the window's keys are checked here before
/// they reach the dimmed player: Escape is the card's safe way out, other presses go nowhere (Enter included, so a
/// stray Return can't start an install on a window that just popped up), modifier changes pass so the player
/// doesn't keep a stale ⌘ or ⇧ after the card closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardKey {
    Escape,
    Swallow,
    Pass,
}

pub fn card_key(e: &keyboard::Event) -> CardKey {
    match e {
        keyboard::Event::KeyPressed { key: keyboard::Key::Named(Named::Escape), repeat: false, .. } => CardKey::Escape,
        keyboard::Event::KeyPressed { .. } | keyboard::Event::KeyReleased { .. } => CardKey::Swallow,
        keyboard::Event::ModifiersChanged(_) => CardKey::Pass,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::{Key, Location, Modifiers, key::NativeCode, key::Physical};

    fn press(key: Key, repeat: bool) -> keyboard::Event {
        keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: Physical::Unidentified(NativeCode::Unidentified),
            location: Location::Standard,
            modifiers: Modifiers::default(),
            text: None,
            repeat,
        }
    }

    #[test]
    fn a_card_takes_escape_and_holds_back_every_other_key() {
        assert_eq!(card_key(&press(Key::Named(Named::Escape), false)), CardKey::Escape);
        assert_eq!(card_key(&press(Key::Named(Named::Escape), true)), CardKey::Swallow, "a held Escape acts once");
        for k in [Key::Named(Named::Enter), Key::Named(Named::Space), Key::Named(Named::Delete), Key::Character("k".into())] {
            assert_eq!(card_key(&press(k.clone(), false)), CardKey::Swallow, "{k:?} must not reach the player");
        }
        let up = keyboard::Event::KeyReleased {
            key: Key::Named(Named::Space),
            modified_key: Key::Named(Named::Space),
            physical_key: Physical::Unidentified(NativeCode::Unidentified),
            location: Location::Standard,
            modifiers: Modifiers::default(),
        };
        assert_eq!(card_key(&up), CardKey::Swallow);
        assert_eq!(card_key(&keyboard::Event::ModifiersChanged(Modifiers::COMMAND)), CardKey::Pass);
    }

    /// A stateful stand-in for a player widget (its state is a number), with an overlay like a popup menu's.
    #[cfg(target_os = "macos")]
    struct Stateful;

    #[cfg(target_os = "macos")]
    struct Popup;

    #[cfg(target_os = "macos")]
    impl iced::advanced::Overlay<(), iced::Theme, ()> for Popup {
        fn layout(&mut self, _: &(), _: iced::Size) -> iced::advanced::layout::Node {
            iced::advanced::layout::Node::new(iced::Size::ZERO)
        }
        fn draw(
            &self,
            _: &mut (),
            _: &iced::Theme,
            _: &iced::advanced::renderer::Style,
            _: iced::advanced::Layout<'_>,
            _: iced::advanced::mouse::Cursor,
        ) {
        }
    }

    #[cfg(target_os = "macos")]
    impl iced::advanced::Widget<(), iced::Theme, ()> for Stateful {
        fn tag(&self) -> iced::advanced::widget::tree::Tag {
            iced::advanced::widget::tree::Tag::of::<u32>()
        }
        fn state(&self) -> iced::advanced::widget::tree::State {
            iced::advanced::widget::tree::State::new(0u32)
        }
        fn size(&self) -> iced::Size<Length> {
            iced::Size::new(Length::Fill, Length::Fill)
        }
        fn layout(
            &mut self,
            _: &mut iced::advanced::widget::Tree,
            _: &(),
            limits: &iced::advanced::layout::Limits,
        ) -> iced::advanced::layout::Node {
            iced::advanced::layout::Node::new(limits.max())
        }
        fn draw(
            &self,
            _: &iced::advanced::widget::Tree,
            _: &mut (),
            _: &iced::Theme,
            _: &iced::advanced::renderer::Style,
            _: iced::advanced::Layout<'_>,
            _: iced::advanced::mouse::Cursor,
            _: &iced::Rectangle,
        ) {
        }
        fn overlay<'b>(
            &'b mut self,
            _: &'b mut iced::advanced::widget::Tree,
            _: iced::advanced::Layout<'b>,
            _: &(),
            _: &iced::Rectangle,
            _: iced::Vector,
        ) -> Option<iced::advanced::overlay::Element<'b, (), iced::Theme, ()>> {
            Some(iced::advanced::overlay::Element::new(Box::new(Popup)))
        }
    }

    /// Opening and closing a card keeps the state of every widget underneath (the player's scroll positions):
    /// the tree under the stack's first child is diffed in place, not rebuilt.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_card_opening_and_closing_keeps_the_players_state() {
        use iced::advanced::widget::Tree;
        let view = |card: bool| -> iced::Element<'static, (), iced::Theme, ()> {
            over(iced::Element::new(Stateful), card.then(|| Space::new().into()))
        };
        let player_state = |t: &Tree| *t.children[0].state.downcast_ref::<u32>();
        let plain = view(false);
        let mut tree = Tree::new(plain.as_widget());
        *tree.children[0].state.downcast_mut::<u32>() = 7; // the player scrolled somewhere
        let with_card = view(true);
        tree.diff(with_card.as_widget());
        assert_eq!(tree.children.len(), 2, "the card is the stack's second layer");
        assert_eq!(player_state(&tree), 7, "a card opening keeps the player's state");
        let plain = view(false);
        tree.diff(plain.as_widget());
        assert_eq!(tree.children.len(), 1);
        assert_eq!(player_state(&tree), 7, "a card closing keeps it too");
    }

    /// Under a card the player's overlays (tour bubble, popup menu) aren't drawn; `key_trap` keeps them.
    #[cfg(target_os = "macos")]
    #[test]
    fn under_a_card_the_players_overlays_are_held_back() {
        use iced::advanced::widget::Tree;
        use iced::advanced::{Layout, layout};
        let node = layout::Node::new(iced::Size::new(100.0, 100.0));
        let viewport = iced::Rectangle::with_size(iced::Size::new(100.0, 100.0));
        let has_overlay = |mut el: iced::Element<'static, (), iced::Theme, ()>| {
            let mut tree = Tree::new(el.as_widget());
            let found = el.as_widget_mut().overlay(&mut tree, Layout::new(&node), &(), &viewport, iced::Vector::ZERO).is_some();
            found
        };
        assert!(has_overlay(iced::Element::new(Stateful)), "the stand-in has a popup");
        assert!(has_overlay(key_trap(iced::Element::new(Stateful))), "the card's own layer keeps overlays");
        assert!(!has_overlay(without_overlays(iced::Element::new(Stateful))), "the player under a card draws none");
    }

    /// What the card's layer keeps from the layers underneath: key presses, releases and input-method text;
    /// modifier changes and the mouse pass.
    #[test]
    fn the_card_layer_traps_keys_and_typed_text() {
        assert!(trapped(&iced::Event::Keyboard(press(Key::Character("a".into()), false))));
        assert!(trapped(&iced::Event::Keyboard(press(Key::Named(Named::Enter), false))));
        use iced::advanced::input_method::Event as Ime;
        assert!(trapped(&iced::Event::InputMethod(Ime::Commit("あ".into()))), "typed text stays with the card");
        assert!(trapped(&iced::Event::InputMethod(Ime::Opened)));
        assert!(trapped(&iced::Event::InputMethod(Ime::Preedit("か".into(), Some(0..3)))), "a new composition");
        // Endings pass, so a field that was composing when the card opened clears its half-typed text.
        assert!(!trapped(&iced::Event::InputMethod(Ime::Closed)));
        assert!(!trapped(&iced::Event::InputMethod(Ime::Preedit(String::new(), None))));
        assert!(!trapped(&iced::Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::SHIFT))));
        assert!(!trapped(&iced::Event::Mouse(iced::advanced::mouse::Event::CursorLeft)));
    }

    /// The card's layer marks those events as captured, which is what stops a `stack` from passing them to the
    /// layers underneath (a text field that had focus). Runs the widget itself with iced's null renderer, which this
    /// build has on macOS only.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_card_keeps_typing_from_the_layers_underneath() {
        use iced::advanced::widget::Tree;
        use iced::advanced::{Layout, Shell, clipboard, layout, mouse};
        let mut el: iced::Element<'_, (), iced::Theme, ()> = key_trap(Space::new());
        let mut tree = Tree::new(el.as_widget());
        let size = iced::Size::new(100.0, 100.0);
        let node = el.as_widget_mut().layout(&mut tree, &(), &layout::Limits::new(iced::Size::ZERO, size));
        let mut captured = |event: iced::Event| {
            let mut out = vec![];
            let mut shell = Shell::new(&mut out);
            el.as_widget_mut().update(
                &mut tree,
                &event,
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &(),
                &mut clipboard::Null,
                &mut shell,
                &iced::Rectangle::with_size(size),
            );
            shell.is_event_captured()
        };
        assert!(captured(iced::Event::Keyboard(press(Key::Character("a".into()), false))), "typing");
        assert!(captured(iced::Event::Keyboard(press(Key::Named(Named::Enter), false))), "Return can't submit a field");
        assert!(captured(iced::Event::InputMethod(iced::advanced::input_method::Event::Commit("あ".into()))), "IME text");
        assert!(!captured(iced::Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::SHIFT))));
        assert!(!captured(iced::Event::Mouse(mouse::Event::CursorLeft)));
    }
}
