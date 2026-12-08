//! Typed client for the tapedeck HTTP API (`docs/api.md`) plus the audio seam
//! shared by the desktop and web players. No UI code lives here.

pub mod audio;
pub mod client;
pub mod export;
pub mod queue;
pub mod types;

pub use audio::AudioBackend;
pub use client::{Client, Error, permission_body};
pub use queue::{Effect, Queue};
pub use types::*;
