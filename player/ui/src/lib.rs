//! The one shared UI: desktop (native audio) and web (`<audio>`) both run this.
//! Platform crates only supply an [`AudioBackend`](tapedeck_core::AudioBackend)
//! and a [`SessionStore`](app::SessionStore).

pub mod admin;
pub mod app;
pub mod books;
mod coach;
pub mod covers;
pub mod fx;
pub mod onboard;
mod palette;
pub mod sleep;
pub mod social;
pub mod theme;
mod tint;
mod view;
mod when;
mod widgets;

pub use app::{App, Bench, DesktopAction, DesktopMenu, Message, Route, Session, SessionStore};
