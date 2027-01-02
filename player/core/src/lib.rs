//! Typed client for the tapedeck HTTP API (`docs/api.md`) plus the audio seam
//! shared by the desktop and web players. No UI code lives here.

pub mod audio;
pub mod books;
pub mod client;
pub mod backrooms;
pub mod export;
pub mod jam;
pub mod queue;
pub mod smart_repeat;
pub mod types;

pub use audio::AudioBackend;
pub use books::{Book, BookAccount, BookPlayer, BookState, Shelves, Show};
pub use client::{Client, Error, PLAYLIST_END, permission_body, playlist_item_body, rejected, with_scheme};
pub use jam::{
    JAM_DRIFT_MAX_RATE_DELTA, JAM_DRIFT_NUDGE_MIN_MS, JAM_DRIFT_SEEK_THRESHOLD_MS, JamSyncAction,
    compute_jam_sync_correction,
};
pub use queue::{Effect, Queue, Repeat};
pub use smart_repeat::{
    SMART_REPEAT_CHANCE_DELTA, SMART_REPEAT_MAX_CHANCE, SMART_REPEAT_MIN_CHANCE, SmartRepeatJump, SmartRepeatPlan,
    SmartRepeatScheduler,
};
pub use types::*;
