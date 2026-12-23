//! Linux: the song and the controls on D-Bus as an MPRIS media player (https://specifications.freedesktop.org/mpris-spec/).
//! GNOME, KDE and playerctl show it and send media keys to it; a Bluetooth headset's buttons arrive as media keys.
//!
//! The connection lives on its own thread, so a slow or missing session bus never holds up the window.
use super::{Controls, Now, Remote, image_kind, send};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;
use zbus::blocking::{Connection, connection::Builder};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::{block_on, interface};

const PATH: &str = "/org/mpris/MediaPlayer2";
const NAME: &str = "org.mpris.MediaPlayer2.tapedeck";

/// What the bus shows now.
#[derive(Clone, Default)]
struct State {
    /// The song, or nothing to play.
    song: Option<Song>,
    playing: bool,
    /// Seconds of the song in a second: a book's speed (0 before the first song).
    rate: f64,
    /// The position, and when it was that.
    position: f64,
    at: Option<Instant>,
}

#[derive(Clone, PartialEq)]
struct Song {
    id: String,
    title: String,
    artist: String,
    album: Option<String>,
    duration: Option<f64>,
    art: Option<PathBuf>,
}

impl State {
    fn now(&self) -> f64 {
        let run = self.at.filter(|_| self.playing).map_or(0.0, |t| t.elapsed().as_secs_f64() * self.rate);
        let pos = self.position + run;
        self.song.as_ref().and_then(|s| s.duration).map_or(pos, |d| pos.min(d))
    }
}

struct Mpris {
    to_bus: Sender<State>,
    art: Option<PathBuf>,
    covers: usize,
}

pub fn start() -> Box<dyn Controls> {
    let (to_bus, updates) = channel();
    let spawned = std::thread::Builder::new().name("tapedeck-mpris".into()).spawn(move || {
        if let Err(e) = serve(updates) {
            eprintln!("media keys are off: no MPRIS on the session bus ({e})");
        }
    });
    if let Err(e) = spawned {
        eprintln!("media keys are off: {e}");
    }
    Box::new(Mpris { to_bus, art: None, covers: 0 })
}

impl Controls for Mpris {
    /// Desktops read the cover from a file. Never the server's cover address: it carries the sign-in token.
    fn set_art(&mut self, bytes: &[u8]) -> bool {
        let old = self.art.take();
        if let Some(kind) = image_kind(bytes) {
            self.covers += 1;
            let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
            // A new name for each cover: desktops keep the picture they loaded for a name.
            let file = dir.join(format!("tapedeck-cover-{}-{}.{kind}", std::process::id(), self.covers));
            // Never through a file or link someone else left under this name.
            let write = std::fs::File::create_new(&file).and_then(|mut f| std::io::Write::write_all(&mut f, bytes));
            match write {
                Ok(()) => self.art = Some(file),
                Err(e) => eprintln!("can't write the cover for the media panel: {e}"),
            }
        }
        if let Some(old) = old {
            let _ = std::fs::remove_file(old);
        }
        self.art.is_some()
    }

    fn publish(&mut self, now: &Now<'_>, with_art: bool) {
        let song = now.track.map(|t| Song {
            id: t.play_id().unwrap_or_default().to_owned(),
            title: t.title.clone(),
            artist: now.by(),
            album: t.album.clone(),
            duration: now.length(),
            art: self.art.clone().filter(|_| with_art),
        });
        let _ = self.to_bus.send(State { song, playing: now.playing, rate: now.rate(), position: now.position.max(0.0), at: Some(Instant::now()) });
    }
}

impl Drop for Mpris {
    fn drop(&mut self) {
        if let Some(f) = self.art.take() {
            let _ = std::fs::remove_file(f);
        }
    }
}

fn connect(name: &str) -> zbus::Result<Connection> {
    Builder::session()?.serve_at(PATH, Root)?.serve_at(PATH, Player(State::default()))?.name(name)?.build()
}

fn serve(updates: Receiver<State>) -> zbus::Result<()> {
    // The spec's name for one more copy of a player that is already on the bus.
    let bus = connect(NAME).or_else(|_| connect(&format!("{NAME}.instance{}", std::process::id())))?;
    let player = bus.object_server().interface::<_, Player>(PATH)?;
    while let Ok(new) = updates.recv() {
        let to = player.signal_emitter();
        let mut p = player.get_mut();
        let old = std::mem::replace(&mut p.0, new);
        let same_song = old.song.as_ref().map(|s| &s.id) == p.0.song.as_ref().map(|s| &s.id);
        let jumped = same_song && (old.now() - p.0.position).abs() > 1.5;
        let sent: zbus::Result<()> = block_on(async {
            if old.song != p.0.song {
                p.metadata_changed(to).await?;
            }
            if old.song.is_some() != p.0.song.is_some() {
                p.can_play_changed(to).await?;
                p.can_pause_changed(to).await?;
                p.can_seek_changed(to).await?;
                p.can_go_next_changed(to).await?;
                p.can_go_previous_changed(to).await?;
            }
            if (old.playing, old.song.is_some()) != (p.0.playing, p.0.song.is_some()) {
                p.playback_status_changed(to).await?;
            }
            if old.rate != p.0.rate {
                p.rate_changed(to).await?;
            }
            if jumped {
                Player::seeked(to, micros(p.0.position)).await?;
            }
            Ok(())
        });
        if let Err(e) = sent {
            eprintln!("can't tell the desktop what plays: {e}");
        }
    }
    Ok(())
}

fn micros(secs: f64) -> i64 {
    (secs * 1e6) as i64
}

/// The song's D-Bus path: only letters, digits and `_` are allowed in one, and a song id can hold `-`.
fn track_path(id: &str) -> ObjectPath<'static> {
    let hex: String = id.bytes().map(|b| format!("{b:02x}")).collect();
    ObjectPath::try_from(format!("/com/tapedeck/track/x{hex}")).expect("letters and digits")
}

struct Root;

#[interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {}
    fn quit(&self) {}
    #[zbus(property)]
    fn can_quit(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn identity(&self) -> &str {
        "Tapedeck"
    }
    /// The file `deeplink.rs` registers, without its extension.
    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        "tapedeck-player"
    }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct Player(State);

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn play(&self) {
        send(Remote::Play);
    }
    fn pause(&self) {
        send(Remote::Pause);
    }
    fn play_pause(&self) {
        send(Remote::Toggle);
    }
    fn stop(&self) {
        send(Remote::Stop);
    }
    fn next(&self) {
        send(Remote::Next);
    }
    fn previous(&self) {
        send(Remote::Prev);
    }
    /// By this much from here.
    fn seek(&self, offset: i64) {
        send(Remote::Seek(self.0.now() + offset as f64 / 1e6));
    }
    /// The spec: ignored for another song than the current one, or a time outside it.
    fn set_position(&self, track: ObjectPath<'_>, position: i64) {
        let Some(song) = &self.0.song else { return };
        let to = position as f64 / 1e6;
        if track_path(&song.id) == track && to >= 0.0 && song.duration.is_none_or(|d| to <= d) {
            send(Remote::Seek(to));
        }
    }
    fn open_uri(&self, _uri: String) {}

    #[zbus(signal)]
    async fn seeked(to: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> &str {
        match (&self.0.song, self.0.playing) {
            (None, _) => "Stopped",
            (Some(_), true) => "Playing",
            (Some(_), false) => "Paused",
        }
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let mut m = HashMap::new();
        let mut put = |k: &str, v: Value<'_>| {
            if let Ok(v) = v.try_to_owned() {
                m.insert(k.to_owned(), v);
            }
        };
        if let Some(s) = &self.0.song {
            put("mpris:trackid", track_path(&s.id).into());
            put("xesam:title", s.title.as_str().into());
            put("xesam:artist", vec![s.artist.as_str()].into());
            if let Some(a) = &s.album {
                put("xesam:album", a.as_str().into());
            }
            if let Some(d) = s.duration {
                put("mpris:length", micros(d).into());
            }
            if let Some(url) = s.art.as_ref().and_then(|f| url::Url::from_file_path(f).ok()) {
                put("mpris:artUrl", url.as_str().into());
            }
        }
        m
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        micros(self.0.now())
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        if self.0.rate > 0.0 { self.0.rate } else { 1.0 }
    }
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        self.rate().min(1.0)
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        self.rate().max(1.0)
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        self.0.song.is_some()
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        self.0.song.is_some()
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.0.song.is_some()
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.0.song.is_some()
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.0.song.is_some()
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn can_control(&self) -> bool {
        true
    }
}

#[cfg(test)]
pub mod outside {
    //! Another program on the session bus, as a desktop or `playerctl` is.
    use super::*;
    use crate::nowplaying::contract::{Seen, System};

    pub struct Desktop(zbus::blocking::Proxy<'static>);

    pub fn connect() -> Option<Desktop> {
        let bus = Connection::session().expect("a session bus");
        // No cache: ask the player each time, as playerctl does.
        let player = || -> zbus::Result<zbus::blocking::Proxy<'static>> {
            zbus::blocking::proxy::Builder::new(&bus)
                .destination(NAME)?
                .path(PATH)?
                .interface("org.mpris.MediaPlayer2.Player")?
                .cache_properties(zbus::proxy::CacheProperties::No)
                .build()
        };
        let p = player().ok()?;
        p.get_property::<String>("PlaybackStatus").ok()?;
        Some(Desktop(p))
    }

    impl System for Desktop {
        fn seen(&self) -> Seen {
            let m: HashMap<String, OwnedValue> = self.0.get_property("Metadata").unwrap();
            let text = |k: &str| m.get(k).and_then(|v| <&str>::try_from(v).ok()).map(str::to_owned);
            let art = text("mpris:artUrl").map(|u| url::Url::parse(&u).unwrap().to_file_path().unwrap());
            Seen {
                title: text("xesam:title"),
                status: self.0.get_property("PlaybackStatus").unwrap(),
                length: m.get("mpris:length").and_then(|v| i64::try_from(v).ok()).map(|n| n as f64 / 1e6),
                position: self.0.get_property::<i64>("Position").unwrap() as f64 / 1e6,
                art: art.and_then(|f| std::fs::read(f).ok()),
            }
        }
        fn press(&self, r: &Remote) {
            let call = |m: &str| self.0.call_method(m, &()).map(|_| ());
            match r {
                Remote::Play => call("Play"),
                Remote::Pause => call("Pause"),
                Remote::Toggle => call("PlayPause"),
                Remote::Stop => call("Stop"),
                Remote::Next => call("Next"),
                Remote::Prev => call("Previous"),
                Remote::Seek(s) => {
                    let m: HashMap<String, OwnedValue> = self.0.get_property("Metadata").unwrap();
                    let id = ObjectPath::try_from(m["mpris:trackid"].try_clone().unwrap()).unwrap();
                    self.0.call_method("SetPosition", &(id, micros(*s))).map(|_| ())
                }
            }
            .unwrap();
        }
    }
}
