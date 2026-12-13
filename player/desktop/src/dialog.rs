//! The app's own modal card: the update window and the Move to Applications prompt. Laid out like the standard
//! macOS update window (app icon on the left, a bold title, a sentence, then the buttons along the bottom with the
//! default one on the right), drawn with the player's tokens so it sits calmly over the dimmed window on every OS.
use iced::widget::{Space, button, column, container, image, opaque, row, stack, text};
use iced::{Background, Element, Length, Padding};
use std::sync::LazyLock;
use tapedeck_ui::theme::{self as th, Type};

/// The app icon (`packaging/AppIcon.icns`, its 256-px image), loaded once.
static ICON: LazyLock<image::Handle> = LazyLock::new(|| image::Handle::from_bytes(include_bytes!("../assets/app/icon-256.png").as_slice()));

pub const CARD_W: f32 = 540.0;
const ICON_SIZE: f32 = 64.0;
const R_ICON: f32 = 14.0;
const CARD_PAD: f32 = 24.0;

pub fn t<'a>(s: impl text::IntoFragment<'a>, ty: Type, color: iced::Color) -> text::Text<'a> {
    text(s).size(ty.size).line_height(text::LineHeight::Absolute(ty.line.into())).font(ty.font).color(color)
}

/// A dialog button: `primary` is the default action (light fill, dark ink), the rest are quiet fills.
pub fn button_<'a, M: Clone + 'a>(label: &'a str, primary: bool, on: Option<M>) -> Element<'a, M> {
    let ink = if primary { th::INVERSE } else { th::TEXT };
    let b = button(container(t(label, th::BUTTON, ink)).center_y(th::BUTTON_H)).padding([0.0, 16.0]).height(th::BUTTON_H).style(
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
        .width(CARD_W)
        .style(|_| container::Style {
            background: Some(th::SOLID.into()),
            border: th::border(th::LINE_2, th::R_PANEL),
            shadow: th::SHADOW_PANE[0],
            ..Default::default()
        });
    let scrim = container(Space::new().width(Length::Fill).height(Length::Fill))
        .style(|_| container::Style { background: Some(th::SCRIM.into()), ..Default::default() });
    stack![opaque(scrim), container(opaque(card)).center(Length::Fill)].into()
}

/// Title and sentence, the top of every card.
pub fn heading<'a, M: 'a>(title: impl text::IntoFragment<'a>, line: impl text::IntoFragment<'a>) -> iced::widget::Column<'a, M> {
    column![t(title, th::SECTION, th::TEXT), t(line, th::BODY_SM, th::TEXT_2)].spacing(th::S6)
}
