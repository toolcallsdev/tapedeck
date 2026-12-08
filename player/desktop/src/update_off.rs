//! Windows and Linux: no self-update yet (update.rs replaces a Mac app bundle). The same small interface, so
//! `main.rs` wires the updater the same way everywhere; nothing here checks, downloads or shows anything.
use iced::{Element, Subscription, Task};

#[derive(Debug, Clone)]
pub enum Msg {
    Check {
        #[allow(dead_code)]
        manual: bool,
    },
}

pub struct Updater;

impl Updater {
    pub fn boot(_quiet: bool) -> (Self, Task<Msg>) {
        (Updater, Task::none())
    }

    pub fn update(&mut self, _m: Msg) -> Task<Msg> {
        Task::none()
    }

    pub fn view(&self) -> Option<Element<'_, Msg>> {
        None
    }

    pub fn subscription(&self) -> Subscription<Msg> {
        Subscription::none()
    }
}
