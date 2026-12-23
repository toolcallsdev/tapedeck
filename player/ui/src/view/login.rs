//! Login / first run (`login.png`): the wordmark, then a card with the address (checked
//! with `/api/health` after typing stops: a green "tapedeck 0.2.0" chip or "No tapedeck
//! server at this address"), username, password, a full-width Sign in button and the
//! recovery hint. Wrong password and rate-limit errors show under the password.

use super::{El, bare_field, field_style};
use crate::app::{App, Load, LoginField, Message};
use crate::theme::{self as th, icon};
use crate::widgets::{self as w, Cap, Tone};
use iced::widget::{Space, button, column, container, row, text_input};
use iced::{Background, Length, Padding};

/// `label`: 12.5 / 500 `text-2`, 14 above and 6 below.
fn label<'a>(s: &'a str) -> El<'a> {
    column![Space::new().height(th::LABEL_TOP), w::t(s, th::LABEL, th::TEXT_2), Space::new().height(th::LABEL_GAP)].into()
}

impl App {
    pub(crate) fn login_view(&self) -> El<'_> {
        let (base, user, pass, error) = &self.login;
        let brand = row![w::ico(icon::VINYL, th::ICON_LOGO, th::TEXT), w::t("tapedeck", th::LOGIN_BRAND, th::TEXT)]
            .spacing(th::BRAND_GAP)
            .align_y(iced::Center);
        // Address: mono text with the health chip at the right end of the same field.
        let chip: El<'_> = match &self.login_health {
            // "v0.2.0", not "tapedeck 0.2.0": the shorter chip leaves room for a full LAN address
            // such as http://192.168.100.200:4540 in the 400 px card.
            Load::Ready(h) => w::chip(Some(icon::CHECK), h.version.as_deref().map(|v| format!("v{v}")).unwrap_or_default(), Tone::Ok),
            Load::Loading => w::chip(None, "Checking…", Tone::Plain),
            _ => Space::new().into(),
        };
        let address = container(
            row![
                text_input("http://192.168.1.20:4540", base)
                    .on_input(|s| Message::LoginField(LoginField::Base, s))
                    .font(th::MONO_FIELD.font)
                    .size(th::MONO_FIELD.size)
                    .padding(0)
                    .style(bare_field),
                chip,
            ]
            .spacing(th::S8)
            .align_y(iced::Center),
        )
        .center_y(th::FIELD_H)
        .padding([0.0, th::S12])
        .style(|_| container::Style { background: Some(th::FILL_1.into()), border: th::border(th::LINE_2, th::R_FIELD), ..Default::default() });
        let username = text_input("owner", user)
            .on_input(|s| Message::LoginField(LoginField::Username, s))
            .padding([th::FIELD_PAD_Y, th::S12])
            .size(th::BODY.size)
            .style(field_style);
        let password = text_input("Password", pass)
            .on_input(|s| Message::LoginField(LoginField::Password, s))
            .on_submit(Message::LoginSubmit)
            .secure(true)
            .padding([th::FIELD_PAD_Y, th::S12])
            .size(th::BODY.size)
            .style(field_style);
        let sign_in = button(
            container(row![w::t("Sign in", th::BUTTON, th::INVERSE), w::keys_on(&[Cap::Ret], th::KEYCAP_ON_PRIMARY, th::KEYCAP_INK_ON_PRIMARY)].spacing(th::HINT_GAP).align_y(iced::Center))
                .center_x(Length::Fill)
                .center_y(th::FIELD_H),
        )
        .padding(0)
        .width(Length::Fill)
        .style(|_, status| button::Style {
            background: Some(Background::Color(match status {
                button::Status::Pressed => th::mix(th::TEXT, th::BASE, th::PRESSED_MIX),
                _ => th::TEXT,
            })),
            border: th::radius(th::R_FIELD),
            ..Default::default()
        })
        .on_press(Message::LoginSubmit);
        let mut card = column![
            w::t("Connect to your server", th::LOGIN_TITLE, th::TEXT),
            Space::new().height(th::S6),
            w::t("Tapedeck plays from the server you run at home.", th::BODY_SM, th::TEXT_3),
            label("Server address"),
            address,
        ];
        if let Load::Failed(e) = &self.login_health {
            card = card.push(Space::new().height(th::S6)).push(w::t(e.as_str(), th::SECONDARY, th::DANGER));
        }
        card = card.push(label("Username")).push(username).push(label("Password")).push(password);
        if let Some(e) = error {
            card = card.push(Space::new().height(th::S6)).push(w::t(e.as_str(), th::SECONDARY, th::DANGER));
        }
        let hint = row![
            w::t("Forgot the password? On the server, run ", th::SECONDARY_SM, th::TEXT_3),
            w::t("tapedeck account password owner", th::NUM, th::TEXT_2),
            w::t("Or, in the Tapedeck app on that computer, open Manage server, Users and your name.", th::SECONDARY_SM, th::TEXT_3),
        ]
        .align_y(iced::Center)
        .wrap();
        let mut card = card.push(Space::new().height(th::LOGIN_BUTTON_GAP)).push(sign_in).push(Space::new().height(th::LOGIN_HINT_GAP)).push(hint);
        if self.can_set_up_here {
            let link = crate::onboard::quiet("Set up Tapedeck on this computer instead", false, Message::SetUpHere);
            card = card.push(Space::new().height(th::LOGIN_HINT_GAP)).push(link);
        }
        let panel = container(card)
            .padding(Padding { top: th::LOGIN_PAD, right: th::LOGIN_PAD, bottom: th::LOGIN_PAD_BOTTOM, left: th::LOGIN_PAD })
            .style(w::surface(th::PANEL, Some(th::LINE), th::R_PANEL));
        container(column![brand, Space::new().height(th::LOGIN_BRAND_GAP), panel].width(th::LOGIN_W)).center(Length::Fill).into()
    }
}
