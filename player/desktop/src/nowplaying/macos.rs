//! macOS: MediaPlayer's `MPNowPlayingInfoCenter` and `MPRemoteCommandCenter` (macOS 10.12.2+, no entitlement needed):
//! Control Center, the menu bar's Now Playing, media keys, AirPods (a stem press sends toggle; taking one out sends
//! pause and putting it back sends play) and other Bluetooth headphones.
//!
//! Apple: on macOS `playbackState` must be set every time playback starts or stops, or remote control
//! "may not work as expected", so every publish sets it.
use super::{Controls, Now, Remote, Sent, send};
use block2::RcBlock;
use foundation_03::{NSData, NSNumber, NSSize, NSString};
use objc2_06::rc::{Allocated, Retained};
use objc2_06::runtime::AnyObject;
use objc2_06::{Message, class, msg_send};
use std::ptr::NonNull;

#[link(name = "MediaPlayer", kind = "framework")]
unsafe extern "C" {
    static MPMediaItemPropertyTitle: &'static NSString;
    static MPMediaItemPropertyArtist: &'static NSString;
    static MPMediaItemPropertyAlbumTitle: &'static NSString;
    static MPMediaItemPropertyPlaybackDuration: &'static NSString;
    static MPMediaItemPropertyArtwork: &'static NSString;
    static MPNowPlayingInfoPropertyElapsedPlaybackTime: &'static NSString;
    static MPNowPlayingInfoPropertyPlaybackRate: &'static NSString;
    static MPNowPlayingInfoPropertyDefaultPlaybackRate: &'static NSString;
    static MPNowPlayingInfoPropertyMediaType: &'static NSString;
}

// MPNowPlayingPlaybackState
const PLAYING: usize = 1;
const PAUSED: usize = 2;
const STOPPED: usize = 3;
// MPNowPlayingInfoMediaType
const AUDIO: f64 = 1.0;
// MPRemoteCommandHandlerStatus
const SUCCESS: isize = 0;
const NOTHING_PLAYING: isize = 110;
const COMMAND_FAILED: isize = 200;

/// What the system is told about a command it sent.
fn answer(r: Remote) -> isize {
    match send(r) {
        Sent::Delivered => SUCCESS,
        Sent::NothingToPlay => NOTHING_PLAYING,
        Sent::NoApp => COMMAND_FAILED,
    }
}

fn any<T: Message>(o: &T) -> &AnyObject {
    // SAFETY: every Objective-C object is an AnyObject.
    unsafe { &*(o as *const T as *const AnyObject) }
}

type Handler = RcBlock<dyn Fn(NonNull<AnyObject>) -> isize>;

struct MediaPlayer {
    /// The handler blocks stay alive as long as the app (the command center keeps its own copies too).
    _handlers: Vec<Handler>,
    /// The playing song's `MPMediaItemArtwork`, decoded once.
    art: Option<Retained<AnyObject>>,
}

pub fn start() -> Box<dyn Controls> {
    let mut handlers = Vec::new();
    // SAFETY: MediaPlayer class and selectors as documented by Apple; the blocks match
    // `MPRemoteCommandHandlerStatus (^)(MPRemoteCommandEvent *)`.
    unsafe {
        let center: Retained<AnyObject> = msg_send![class!(MPRemoteCommandCenter), sharedCommandCenter];
        let mut add = |command: Retained<AnyObject>, block: Handler| {
            let _: () = msg_send![&command, setEnabled: true];
            let _: Retained<AnyObject> = msg_send![&command, addTargetWithHandler: &*block];
            handlers.push(block);
        };
        let simple = |r: Remote| -> Handler { RcBlock::new(move |_| answer(r.clone())) };
        add(msg_send![&center, playCommand], simple(Remote::Play));
        add(msg_send![&center, pauseCommand], simple(Remote::Pause));
        add(msg_send![&center, togglePlayPauseCommand], simple(Remote::Toggle));
        add(msg_send![&center, stopCommand], simple(Remote::Stop));
        add(msg_send![&center, nextTrackCommand], simple(Remote::Next));
        add(msg_send![&center, previousTrackCommand], simple(Remote::Prev));
        add(
            msg_send![&center, changePlaybackPositionCommand],
            RcBlock::new(|ev: NonNull<AnyObject>| {
                let t: f64 = msg_send![ev.as_ref(), positionTime];
                answer(Remote::Seek(t))
            }),
        );
    }
    Box::new(MediaPlayer { _handlers: handlers, art: None })
}

impl Controls for MediaPlayer {
    fn set_art(&mut self, bytes: &[u8]) -> bool {
        // SAFETY: Foundation/AppKit/MediaPlayer calls with objects of the documented types.
        self.art = unsafe { artwork(bytes) };
        self.art.is_some()
    }

    fn publish(&mut self, now: &Now<'_>, with_art: bool) {
        let art = self.art.as_deref().filter(|_| with_art);
        // SAFETY: documented MediaPlayer calls with objects of the documented types.
        unsafe {
            let center: Retained<AnyObject> = msg_send![class!(MPNowPlayingInfoCenter), defaultCenter];
            let info = info(now, art);
            let _: () = msg_send![&center, setNowPlayingInfo: info.as_deref()];
            let _: () = msg_send![&center, setPlaybackState: state(now)];
        }
    }
}

fn state(now: &Now<'_>) -> usize {
    match (now.track, now.playing) {
        (None, _) => STOPPED,
        (Some(_), true) => PLAYING,
        (Some(_), false) => PAUSED,
    }
}

/// The song as `nowPlayingInfo`'s dictionary; none when there is no song.
unsafe fn info(now: &Now<'_>, art: Option<&AnyObject>) -> Option<Retained<AnyObject>> {
    let t = now.track?;
    // SAFETY: documented Foundation calls; the keys are MediaPlayer's constants.
    unsafe {
        let dict: Retained<AnyObject> = msg_send![class!(NSMutableDictionary), new];
        let put = |key: &NSString, value: &AnyObject| {
            let _: () = msg_send![&dict, setObject: value, forKey: key];
        };
        let number = |key: &NSString, v: f64| put(key, any(&*NSNumber::new_f64(v)));
        put(MPMediaItemPropertyTitle, any(&*NSString::from_str(&t.title)));
        put(MPMediaItemPropertyArtist, any(&*NSString::from_str(&now.by())));
        if let Some(album) = &t.album {
            put(MPMediaItemPropertyAlbumTitle, any(&*NSString::from_str(album)));
        }
        if let Some(d) = now.length() {
            number(MPMediaItemPropertyPlaybackDuration, d);
        }
        number(MPNowPlayingInfoPropertyMediaType, AUDIO);
        number(MPNowPlayingInfoPropertyElapsedPlaybackTime, now.position.max(0.0));
        number(MPNowPlayingInfoPropertyDefaultPlaybackRate, now.rate());
        number(MPNowPlayingInfoPropertyPlaybackRate, if now.playing { now.rate() } else { 0.0 });
        if let Some(art) = art {
            put(MPMediaItemPropertyArtwork, art);
        }
        Some(dict)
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
        // The system asks for a size and shows what comes back; the one image scales fine. It may call
        // this on a background queue while the main thread replaces the info (and drops this block),
        // so hand back our own +1 reference, autoreleased (Cocoa's return-value convention), never a
        // pointer only the block keeps alive.
        let keep = image.clone();
        let handler = RcBlock::new(move |_: NSSize| -> *mut AnyObject { Retained::autorelease_return(keep.clone()) });
        let alloc: Allocated<AnyObject> = msg_send![class!(MPMediaItemArtwork), alloc];
        msg_send![alloc, initWithBoundsSize: size, requestHandler: &*handler]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nowplaying::tests::{png, song};

    fn number(d: &AnyObject, key: &NSString) -> f64 {
        // SAFETY: the dictionary's numbers are NSNumbers.
        unsafe {
            let n: Option<Retained<NSNumber>> = msg_send![d, objectForKey: key];
            n.expect("a number").as_f64()
        }
    }

    /// Builds what a pause publishes, without the real Now Playing centre: headphones only send Play to an app that
    /// says it is paused, so the state, the rate and the held position all have to be there.
    #[test]
    fn a_pause_says_paused_at_the_position_it_holds() {
        let a = song("aaaaaaaaaaa");
        let now = |playing| Now { track: Some(&a), playing, position: 42.0, duration: Some(200.0), book: None };
        // SAFETY: Foundation objects of the documented types.
        unsafe {
            let d = info(&now(false), None).unwrap();
            assert_eq!(number(&d, MPNowPlayingInfoPropertyPlaybackRate), 0.0);
            assert_eq!(number(&d, MPNowPlayingInfoPropertyElapsedPlaybackTime), 42.0);
            assert_eq!(number(&d, MPMediaItemPropertyPlaybackDuration), 200.0);
            assert_eq!(number(&info(&now(true), None).unwrap(), MPNowPlayingInfoPropertyPlaybackRate), 1.0);
        }
        assert_eq!((state(&now(false)), state(&now(true))), (2, 1));
        let none = Now { track: None, playing: false, position: 0.0, duration: None, book: None };
        assert_eq!(state(&none), 3);
        // SAFETY: as above.
        assert!(unsafe { info(&none, None) }.is_none());
    }

    #[test]
    fn a_cover_is_read_and_broken_bytes_are_not() {
        // SAFETY: plain bytes in, an object or nothing out.
        unsafe {
            assert!(artwork(&png()).is_some());
            assert!(artwork(b"not an image").is_none());
        }
    }
}
