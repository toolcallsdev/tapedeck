//! Windows: System Media Transport Controls, the media panel by the clock and the lock screen, and where Windows
//! sends media keys and a Bluetooth headset's buttons.
//!
//! A desktop app gets them for a window (`ISystemMediaTransportControlsInterop::GetForWindow`), which must be a
//! top-level one. Like Chromium and Firefox this uses a hidden window of its own, on its own thread: nothing depends
//! on when the player's window opens, and Windows' slow moments never hold it up.
use super::{Controls, Now, Remote, image_kind, send};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs, SystemMediaTransportControls,
    SystemMediaTransportControlsButton as Button, SystemMediaTransportControlsButtonPressedEventArgs,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, TranslateMessage, WINDOW_EX_STYLE,
    WM_APP, WS_POPUP,
};
use windows::core::{HSTRING, Ref, w};

enum Update {
    /// The cover for the songs from now on, or none.
    Art(Option<Vec<u8>>),
    Show(Option<Song>),
}

struct Song {
    title: String,
    artist: String,
    album: String,
    duration: f64,
    position: f64,
    playing: bool,
    rate: f64,
    with_art: bool,
}

struct Smtc {
    updates: Sender<Update>,
    /// The thread that waits for them, once it can be woken.
    thread: Arc<OnceLock<u32>>,
}

pub fn start() -> Box<dyn Controls> {
    let (updates, rx) = channel();
    let thread = Arc::new(OnceLock::new());
    let id = thread.clone();
    let spawned = std::thread::Builder::new().name("tapedeck-smtc".into()).spawn(move || {
        if let Err(e) = run(&rx, &id) {
            eprintln!("media keys are off: no media controls from Windows ({e})");
        }
    });
    if let Err(e) = spawned {
        eprintln!("media keys are off: {e}");
    }
    Box::new(Smtc { updates, thread })
}

impl Smtc {
    fn tell(&self, u: Update) {
        let _ = self.updates.send(u);
        if let Some(&id) = self.thread.get() {
            // SAFETY: a message with no pointers, to a thread of this process that has a message queue.
            let _ = unsafe { PostThreadMessageW(id, WM_APP, WPARAM(0), LPARAM(0)) };
        }
    }
}

impl Controls for Smtc {
    fn set_art(&mut self, bytes: &[u8]) -> bool {
        let ok = image_kind(bytes).is_some();
        self.tell(Update::Art(ok.then(|| bytes.to_vec())));
        ok
    }

    fn publish(&mut self, now: &Now<'_>, with_art: bool) {
        self.tell(Update::Show(now.track.map(|t| Song {
            title: t.title.clone(),
            artist: now.by(),
            album: t.album.clone().unwrap_or_default(),
            duration: now.length().unwrap_or(0.0),
            position: now.position.max(0.0),
            playing: now.playing,
            rate: now.rate(),
            with_art,
        })));
    }
}

/// Seconds to WinRT's 100 ns units.
fn span(secs: f64) -> TimeSpan {
    TimeSpan { Duration: (secs * 1e7) as i64 }
}

fn run(updates: &Receiver<Update>, thread: &OnceLock<u32>) -> windows::core::Result<()> {
    // SAFETY: plain Win32 calls: a hidden window of a built-in class, owned by this thread for the app's life.
    let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Tapedeck media keys"), WS_POPUP, 0, 0, 0, 0, None, None, None, None)? };
    let interop = windows::core::factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
    // SAFETY: `hwnd` is the live window made above.
    let smtc: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd)? };
    smtc.SetIsEnabled(false)?;
    // Play and Pause both stay on: a headset sends the one it thinks is next.
    smtc.SetIsPlayEnabled(true)?;
    smtc.SetIsPauseEnabled(true)?;
    smtc.SetIsStopEnabled(true)?;
    smtc.SetIsNextEnabled(true)?;
    smtc.SetIsPreviousEnabled(true)?;
    smtc.ButtonPressed(&TypedEventHandler::new(
        |_, args: Ref<'_, SystemMediaTransportControlsButtonPressedEventArgs>| {
            let r = match args.ok()?.Button()? {
                Button::Play => Remote::Play,
                Button::Pause => Remote::Pause,
                Button::Stop => Remote::Stop,
                Button::Next => Remote::Next,
                Button::Previous => Remote::Prev,
                _ => return Ok(()),
            };
            send(r);
            Ok(())
        },
    ))?;
    smtc.PlaybackPositionChangeRequested(&TypedEventHandler::new(
        |_, args: Ref<'_, PlaybackPositionChangeRequestedEventArgs>| {
            send(Remote::Seek(args.ok()?.RequestedPlaybackPosition()?.Duration as f64 / 1e7));
            Ok(())
        },
    ))?;

    let mut art = None;
    let mut msg = MSG::default();
    // SAFETY: `msg` is ours to write. The peek makes this thread's message queue, so it can be posted to from now on.
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let _ = thread.set(GetCurrentThreadId());
    }
    loop {
        // What came before the thread could be woken is waiting here; later ones each post a message.
        while let Ok(u) = updates.try_recv() {
            let done = match u {
                Update::Art(bytes) => {
                    art = bytes.and_then(|b| thumbnail(&b).inspect_err(|e| eprintln!("no cover in the media panel: {e}")).ok());
                    Ok(())
                }
                Update::Show(song) => show(&smtc, song.as_ref(), art.as_ref()),
            };
            if let Err(e) = done {
                eprintln!("can't tell Windows what plays: {e}");
            }
        }
        // A top-level window must answer its messages (broadcasts wait for it), so wait in GetMessage.
        // SAFETY: `msg` is ours; None means every message of this thread.
        unsafe {
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                return Ok(());
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn show(smtc: &SystemMediaTransportControls, song: Option<&Song>, art: Option<&RandomAccessStreamReference>) -> windows::core::Result<()> {
    let display = smtc.DisplayUpdater()?;
    display.ClearAll()?;
    let Some(s) = song else {
        // Nothing to play: leave the panel, so the keys go to another app.
        display.Update()?;
        smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
        return smtc.SetIsEnabled(false);
    };
    smtc.SetIsEnabled(true)?;
    display.SetType(MediaPlaybackType::Music)?;
    let music = display.MusicProperties()?;
    music.SetTitle(&HSTRING::from(&s.title))?;
    music.SetArtist(&HSTRING::from(&s.artist))?;
    music.SetAlbumTitle(&HSTRING::from(&s.album))?;
    if let Some(a) = art.filter(|_| s.with_art) {
        display.SetThumbnail(a)?;
    }
    display.Update()?;
    let time = SystemMediaTransportControlsTimelineProperties::new()?;
    time.SetEndTime(span(s.duration))?;
    time.SetMaxSeekTime(span(s.duration))?;
    time.SetPosition(span(s.position.min(s.duration)))?;
    smtc.UpdateTimelineProperties(&time)?;
    smtc.SetPlaybackRate(s.rate)?;
    smtc.SetPlaybackStatus(if s.playing { MediaPlaybackStatus::Playing } else { MediaPlaybackStatus::Paused })
}

/// The cover as a stream in memory. Never the server's cover address: it carries the sign-in token.
fn thumbnail(bytes: &[u8]) -> windows::core::Result<RandomAccessStreamReference> {
    let stream = InMemoryRandomAccessStream::new()?;
    let w = DataWriter::CreateDataWriter(&stream)?;
    w.WriteBytes(bytes)?;
    w.StoreAsync()?.join()?;
    w.DetachStream()?;
    stream.Seek(0)?;
    RandomAccessStreamReference::CreateFromStream(&stream)
}

#[cfg(test)]
pub mod outside {
    //! Another program asking Windows what plays: the same list and the same commands the media panel uses.
    use super::*;
    use crate::nowplaying::contract::{Seen, System};
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };
    use windows::Storage::Streams::DataReader;

    pub struct Panel(Session);

    pub fn connect() -> Option<Panel> {
        let all = Manager::RequestAsync().unwrap().join().unwrap().GetSessions().unwrap();
        println!("media sessions: {}", all.Size().unwrap());
        (0..all.Size().unwrap()).map(|i| all.GetAt(i).unwrap()).find(|s| {
            // The test program's own session: other apps may have one too.
            let id = s.SourceAppUserModelId().unwrap().to_string();
            println!("media session: {id}");
            id.contains("tapedeck")
        }).map(Panel)
    }

    impl System for Panel {
        fn seen(&self) -> Seen {
            let m = self.0.TryGetMediaPropertiesAsync().unwrap().join().unwrap();
            let t = self.0.GetTimelineProperties().unwrap();
            let secs = |s: TimeSpan| s.Duration as f64 / 1e7;
            Seen {
                title: Some(m.Title().unwrap().to_string()).filter(|t| !t.is_empty()),
                status: match self.0.GetPlaybackInfo().unwrap().PlaybackStatus().unwrap() {
                    Status::Playing => "Playing",
                    Status::Paused => "Paused",
                    _ => "Stopped",
                }
                .into(),
                length: Some(secs(t.EndTime().unwrap())),
                position: secs(t.Position().unwrap()),
                art: m.Thumbnail().ok().map(|r| {
                    let s = r.OpenReadAsync().unwrap().join().unwrap();
                    let mut b = vec![0; s.Size().unwrap() as usize];
                    let read = DataReader::CreateDataReader(&s).unwrap();
                    read.LoadAsync(b.len() as u32).unwrap().join().unwrap();
                    read.ReadBytes(&mut b).unwrap();
                    b
                }),
            }
        }
        fn press(&self, r: &Remote) {
            let s = &self.0;
            let ok = match r {
                Remote::Play => s.TryPlayAsync(),
                Remote::Pause => s.TryPauseAsync(),
                Remote::Toggle => s.TryTogglePlayPauseAsync(),
                Remote::Stop => s.TryStopAsync(),
                Remote::Next => s.TrySkipNextAsync(),
                Remote::Prev => s.TrySkipPreviousAsync(),
                Remote::Seek(to) => s.TryChangePlaybackPositionAsync(span(*to).Duration),
            };
            assert!(ok.unwrap().join().unwrap(), "Windows refused {r:?}");
        }
    }
}
