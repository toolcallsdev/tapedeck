//! Typed client for the tapedeck HTTP API (`docs/api.md`) plus the audio seam
//! shared by the desktop and web players. No UI code lives here.

pub mod audio;
pub mod books;
pub mod client;
pub mod backrooms;
pub mod export;
pub mod queue;
pub mod types;

pub use audio::AudioBackend;
pub use books::{Book, BookAccount, BookPlayer, BookState, Shelves, Show};
pub use client::{Client, Error, PLAYLIST_END, permission_body, playlist_item_body, rejected, with_scheme};
pub use queue::{Effect, Queue, Repeat};
pub use types::*;
