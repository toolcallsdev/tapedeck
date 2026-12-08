//! Now Playing: the song in Control Center and the menu bar's Now Playing widget, and the media keys,
//! AirPods taps and headphone buttons sent back to the app (MediaPlayer's `MPNowPlayingInfoCenter` and
//! `MPRemoteCommandCenter`, macOS 10.12.2+, no entitlement needed).
//!
//! Apple: on macOS `playbackState` must be set every time playback starts or stops, or remote control
//! "may not work as expected", so `sync` sets it on every change.
use std::time::Instant;
use tapedeck_core::Track;

/// A command from the system: media keys, Control Center, AirPods, a Bluetooth remote.
#[derive(Debug, Clone, PartialEq)]
pub enum Remote {
    Play,
    Pause,
    Toggle,
    Next,
    Prev,
    Seek(f64),
}

/// What the system was last told.
#[derive(Debug, Clone, PartialEq, Default)]
struct Shown {
    id: Option<String>,
    playing: bool,
    duration: Option<f64>,
    has_art: bool,
}

/// What the app is doing now.
pub struct Now<'a> {
    pub track: Option<&'a Track>,
    pub playing: bool,
    pub position: f64,
    pub duration: Option<f64>,
}

/// Publish again when the song, play/pause, length or artwork changed, or the position jumped (a seek):
/// the system moves the time itself between updates from the rate, so ticks need no update.
fn needs_publish(shown: &Shown, at: Option<(Instant, f64)>, now: &Now<'_>, has_art: bool, t: Instant) -> bool {
    let id = now.track.and_then(|t| t.video_id.clone());
    if shown.id != id || shown.playing != now.playing || shown.duration != now.duration || shown.has_art != has_art {
        return true;
    }
    match at {
        Some((when, pos)) => {
            let expected = if now.playing { pos + t.duration_since(when).as_secs_f64() } else { pos };
            (now.position - expected).abs() > 1.5
        }
        None => now.track.is_some(),
    }
}

pub struct NowPlaying {
    shown: Shown,
    at: Option<(Instant, f64)>,
    /// Artwork bytes for the song with this id.
    art: Option<(String, Vec<u8>)>,
    /// The song whose artwork was asked for (so it is fetched once).
    art_asked: Option<String>,
    sys: sys::System,
}

impl NowPlaying {
    pub fn new() -> Self {
        Self { shown: Shown::default(), at: None, art: None, art_asked: None, sys: sys::System::new() }
    }

    /// The song id whose artwork should be fetched now, once per song.
    pub fn want_art(&mut self, track: Option<&Track>) -> Option<String> {
        let id = track?.video_id.clone()?;
        track?.cover.as_ref()?;
        if self.art_asked.as_deref() == Some(id.as_str()) {
            return None;
        }
        self.art_asked = Some(id.clone());
        Some(id)
    }

    pub fn set_art(&mut self, id: String, bytes: Vec<u8>) {
        self.art = Some((id, bytes));
    }

    pub fn sync(&mut self, now: &Now<'_>) {
        let id = now.track.and_then(|t| t.video_id.clone());
        let art = self.art.as_ref().filter(|(a, _)| Some(a) == id.as_ref()).map(|(_, b)| b.as_slice());
        let t = Instant::now();
        if !needs_publish(&self.shown, self.at, now, art.is_some(), t) {
            return;
        }
        self.sys.publish(now, art);
        self.shown = Shown { id, playing: now.playing, duration: now.duration, has_art: art.is_some() };
        self.at = now.track.map(|_| (t, now.position));
    }
}

/// Commands from the system as a stream (an iced subscription turns them into messages).
pub fn commands() -> iced::Subscription<Remote> {
    iced::Subscription::run(sys::stream)
}

#[cfg(target_os = "macos")]
mod sys {
    use super::{Now, Remote};
    use block2::RcBlock;
    use foundation_03::{NSData, NSNumber, NSSize, NSString};
    use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
    use objc2_06::rc::{Allocated, Retained};
    use objc2_06::runtime::AnyObject;
    use objc2_06::{Message, class, msg_send};
    use std::ptr::NonNull;
    use std::sync::Mutex;

    #[link(name = "MediaPlayer", kind = "framework")]
    unsafe extern "C" {
        static MPMediaItemPropertyTitle: &'static NSString;
        static MPMediaItemPropertyArtist: &'static NSString;
        static MPMediaItemPropertyAlbumTitle: &'static NSString;
        static MPMediaItemPropertyPlaybackDuration: &'static NSString;
        static MPMediaItemPropertyArtwork: &'static NSString;
        static MPNowPlayingInfoPropertyElapsedPlaybackTime: &'static NSString;
        static MPNowPlayingInfoPropertyPlaybackRate: &'static NSString;
    }

    // MPNowPlayingPlaybackState
    const PLAYING: usize = 1;
    const PAUSED: usize = 2;
    const STOPPED: usize = 3;
    // MPRemoteCommandHandlerStatus
    const SUCCESS: isize = 0;
    const COMMAND_FAILED: isize = 200;

    static TX: Mutex<Option<UnboundedSender<Remote>>> = Mutex::new(None);

    fn send(r: Remote) -> isize {
        match TX.lock().ok().and_then(|g| g.as_ref().map(|tx| tx.unbounded_send(r).is_ok())) {
            Some(true) => SUCCESS,
            _ => COMMAND_FAILED,
        }
    }

    pub fn stream() -> UnboundedReceiver<Remote> {
        let (tx, rx) = unbounded();
        if let Ok(mut g) = TX.lock() {
            *g = Some(tx);
        }
        rx
    }

    fn any<T: Message>(o: &T) -> &AnyObject {
        // SAFETY: every Objective-C object is an AnyObject.
        unsafe { &*(o as *const T as *const AnyObject) }
    }

    pub struct System {
        /// The handler blocks stay alive as long as the app (the command center keeps its own copies too).
        _handlers: Vec<RcBlock<dyn Fn(NonNull<AnyObject>) -> isize>>,
    }

    impl System {
        pub fn new() -> Self {
            let mut handlers = Vec::new();
            // SAFETY: MediaPlayer class and selectors as documented by Apple; the blocks match
            // `MPRemoteCommandHandlerStatus (^)(MPRemoteCommandEvent *)`.
            unsafe {
                let center: Retained<AnyObject> = msg_send![class!(MPRemoteCommandCenter), sharedCommandCenter];
                let mut add = |command: Retained<AnyObject>, block: RcBlock<dyn Fn(NonNull<AnyObject>) -> isize>| {
                    let _: () = msg_send![&command, setEnabled: true];
                    let _: Retained<AnyObject> = msg_send![&command, addTargetWithHandler: &*block];
                    handlers.push(block);
                };
                let simple = |r: Remote| -> RcBlock<dyn Fn(NonNull<AnyObject>) -> isize> { RcBlock::new(move |_| send(r.clone())) };
                add(msg_send![&center, playCommand], simple(Remote::Play));
                add(msg_send![&center, pauseCommand], simple(Remote::Pause));
                add(msg_send![&center, togglePlayPauseCommand], simple(Remote::Toggle));
                add(msg_send![&center, nextTrackCommand], simple(Remote::Next));
                add(msg_send![&center, previousTrackCommand], simple(Remote::Prev));
                add(
                    msg_send![&center, changePlaybackPositionCommand],
                    RcBlock::new(|ev: NonNull<AnyObject>| {
                        let t: f64 = msg_send![ev.as_ref(), positionTime];
                        send(Remote::Seek(t))
                    }),
                );
            }
            Self { _handlers: handlers }
        }

        pub fn publish(&mut self, now: &Now<'_>, art: Option<&[u8]>) {
            // SAFETY: documented MediaPlayer / Foundation calls with objects of the documented types.
            unsafe {
                let info_center: Retained<AnyObject> = msg_send![class!(MPNowPlayingInfoCenter), defaultCenter];
                let Some(t) = now.track else {
                    let none: Option<&AnyObject> = None;
                    let _: () = msg_send![&info_center, setNowPlayingInfo: none];
                    let _: () = msg_send![&info_center, setPlaybackState: STOPPED];
                    return;
                };
                let dict: Retained<AnyObject> = msg_send![class!(NSMutableDictionary), new];
                let put = |key: &NSString, value: &AnyObject| {
                    let _: () = msg_send![&dict, setObject: value, forKey: key];
                };
                put(MPMediaItemPropertyTitle, any(&*NSString::from_str(&t.title)));
                put(MPMediaItemPropertyArtist, any(&*NSString::from_str(&t.artist_line())));
                if let Some(album) = &t.album {
                    put(MPMediaItemPropertyAlbumTitle, any(&*NSString::from_str(album)));
                }
                if let Some(d) = now.duration.or(t.duration.map(f64::from)) {
                    put(MPMediaItemPropertyPlaybackDuration, any(&*NSNumber::new_f64(d)));
                }
                put(MPNowPlayingInfoPropertyElapsedPlaybackTime, any(&*NSNumber::new_f64(now.position.max(0.0))));
                put(MPNowPlayingInfoPropertyPlaybackRate, any(&*NSNumber::new_f64(if now.playing { 1.0 } else { 0.0 })));
                if let Some(artwork) = art.and_then(|b| artwork(b)) {
                    put(MPMediaItemPropertyArtwork, &artwork);
                }
                let _: () = msg_send![&info_center, setNowPlayingInfo: &*dict];
                let _: () = msg_send![&info_center, setPlaybackState: if now.playing { PLAYING } else { PAUSED }];
            }
        }
    }

    /// `MPMediaItemArtwork` for an image file's bytes, or None if AppKit can't read them.
    unsafe fn artwork(bytes: &[u8]) -> Option<Retained<AnyObject>> {
        unsafe {
            let data = NSData::with_bytes(bytes);
            let alloc: Allocated<AnyObject> = msg_send![class!(NSImage), alloc];
            let image: Option<Retained<AnyObject>> = msg_send![alloc, initWithData: &*data];
            let image = image?;
            let size: NSSize = msg_send![&image, size];
            if size.width <= 0.0 || size.height <= 0.0 {
                return None;
            }
            // The system asks for a size and shows what comes back; the one image scales fine.
            let keep = image.clone();
            let handler = RcBlock::new(move |_: NSSize| -> *mut AnyObject { Retained::as_ptr(&keep) as *mut AnyObject });
            let alloc: Allocated<AnyObject> = msg_send![class!(MPMediaItemArtwork), alloc];
            msg_send![alloc, initWithBoundsSize: size, requestHandler: &*handler]
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod sys {
    use super::{Now, Remote};
    pub struct System;
    impl System {
        pub fn new() -> Self {
            Self
        }
        pub fn publish(&mut self, _: &Now<'_>, _: Option<&[u8]>) {}
    }
    pub fn stream() -> iced::futures::stream::Empty<Remote> {
        iced::futures::stream::empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn song(id: &str) -> Track {
        serde_json::from_value(serde_json::json!({ "title": "T", "artists": ["A"], "video_id": id })).unwrap()
    }

    #[test]
    fn publishes_on_changes_and_seeks_but_not_on_ticks() {
        let a = song("aaaaaaaaaaa");
        let t0 = Instant::now();
        let now = |playing, position| Now { track: Some(&a), playing, position, duration: Some(200.0) };
        let shown = Shown { id: Some("aaaaaaaaaaa".into()), playing: true, duration: Some(200.0), has_art: false };
        let at = Some((t0, 10.0));
        let later = t0 + Duration::from_secs(5);
        // Five seconds of normal playback: the system moved the time itself.
        assert!(!needs_publish(&shown, at, &now(true, 15.0), false, later));
        // A seek.
        assert!(needs_publish(&shown, at, &now(true, 90.0), false, later));
        // Paused.
        assert!(needs_publish(&shown, at, &now(false, 15.0), false, later));
        // The artwork arrived.
        assert!(needs_publish(&shown, at, &now(true, 15.0), true, later));
        // Another song.
        let b = song("bbbbbbbbbbb");
        assert!(needs_publish(&shown, at, &Now { track: Some(&b), playing: true, position: 0.0, duration: None }, false, later));
        // Stopped: nothing playing any more.
        assert!(needs_publish(&shown, at, &Now { track: None, playing: false, position: 0.0, duration: None }, false, later));
        // Paused and still: no update.
        let paused = Shown { playing: false, ..shown };
        assert!(!needs_publish(&paused, at, &now(false, 10.0), false, later));
    }

    #[test]
    fn artwork_is_asked_once_per_song() {
        let mut np = NowPlaying { shown: Shown::default(), at: None, art: None, art_asked: None, sys: sys::System::new() };
        let mut a = song("aaaaaaaaaaa");
        assert_eq!(np.want_art(Some(&a)), None, "no cover, nothing to fetch");
        a.cover = Some("https://lh3.googleusercontent.com/x".into());
        assert_eq!(np.want_art(Some(&a)).as_deref(), Some("aaaaaaaaaaa"));
        assert_eq!(np.want_art(Some(&a)), None);
    }
}
