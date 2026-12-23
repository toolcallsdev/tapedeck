//! What the server still has to hear when the app quits, as it does on sign-out. A playlist deleted with Undo still showing
//! is deleted: the app says it is gone. The song playing here stopped: the server counts it on by itself until it ends, and
//! people on this server see that.
use iced::futures::future::join;
use serde_json::Value;
use std::sync::{Mutex, mpsc};
use std::time::Duration;
use tapedeck_ui::App;

/// Quitting waits this long for the server, and no longer.
const LIMIT: Duration = Duration::from_secs(3);

struct Waiting {
    delete: Option<String>,
    stopped: Option<Value>,
    go: mpsc::Sender<()>,
    done: mpsc::Receiver<()>,
}

static WAITING: Mutex<Option<Waiting>> = Mutex::new(None);

/// Asked after every message: what the server would never hear if the app quit now.
pub fn keep(app: &App) {
    let Ok(mut now) = WAITING.lock() else { return };
    let (delete, stopped) = (app.waiting_delete(), app.stopped_report().filter(|_| app.waiting_delete().is_none()));
    if now.as_ref().map_or((None, None), |w| (w.delete.as_deref(), w.stopped.as_ref())) == (delete, stopped) {
        return;
    }
    *now = (delete.is_some() || stopped.is_some()).then(|| {
        let (delete, stopped, client) = (delete.map(str::to_owned), stopped.cloned(), app.client().clone());
        let ((go, quitting), (tell, done)) = (mpsc::channel(), mpsc::channel());
        let (gone, last) = (delete.clone(), stopped.clone());
        // Its thread starts now, not at exit, when starting one may be too late.
        std::thread::spawn(move || {
            // An error: it was undone, sent in the ordinary way, or something newer took its place.
            if quitting.recv().is_ok()
                && let Ok(runtime) = iced::executor::Default::new()
            {
                let delete = async {
                    if let Some(id) = &gone {
                        let _ = client.delete_playlist(id).await;
                    }
                };
                let stop = async {
                    if let Some(song) = last {
                        let _ = client.social_now(Some(song)).await;
                    }
                };
                // Both at once: a slow answer to one doesn't use up the other's time.
                runtime.block_on(join(delete, stop));
                let _ = tell.send(());
            }
        });
        on_exit();
        Waiting { delete, stopped, go, done }
    });
}

/// The app is quitting.
pub extern "C" fn send() {
    let Some(w) = WAITING.lock().ok().and_then(|mut now| now.take()) else { return };
    let _ = w.go.send(());
    let _ = w.done.recv_timeout(LIMIT);
}

/// AppKit's terminate: (Cmd-Q, Quit in the Dock) ends the process without coming back to `main`.
fn on_exit() {
    #[cfg(target_os = "macos")]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        // SAFETY: `send` lives as long as the process, takes no arguments and never unwinds.
        ONCE.call_once(|| unsafe {
            libc::atexit(send);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::MutexGuard;
    use std::time::Instant;
    use tapedeck_core::{AudioBackend, Friends, Sharing, Track};
    use tapedeck_ui::{Message, Route, Session, social};

    /// A process quits once: these tests take turns.
    fn turn() -> MutexGuard<'static, ()> {
        static TURN: Mutex<()> = Mutex::new(());
        TURN.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A server that says yes to everything, and what it was asked: the head in lower case, and the body.
    fn server() -> (String, mpsc::Receiver<(String, Value)>) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let (told, asked) = mpsc::channel();
        std::thread::spawn(move || {
            for socket in server.incoming() {
                let mut socket = socket.unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut head = String::new();
                while reader.read_line(&mut head).unwrap() > 0 && !head.ends_with("\r\n\r\n") {}
                let head = head.to_ascii_lowercase();
                let length = head.lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok());
                let mut body = vec![0; length.unwrap_or(0)];
                reader.read_exact(&mut body).unwrap();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
                if told.send((head, serde_json::from_slice::<Value>(&body).unwrap_or_default())).is_err() {
                    return;
                }
            }
        });
        (base, asked)
    }

    fn signed_in(base: &str) -> App {
        let store = crate::EnvSession(Session { base: base.to_owned(), token: "maya-session".into() });
        App::new(base, Box::new(store), Box::new(Sounding(false))).0
    }

    /// The page of a playlist, and Delete pressed twice there. `load`: Undo opens the playlist again, the page's next load.
    fn delete_playlist(app: &mut App, load: u64) {
        let list = serde_json::from_value(serde_json::json!({"id": "td-1", "name": "Road trip", "state": "ready"})).unwrap();
        let _ = app.update(Message::MyPlaylistLoaded("td-1".into(), load, Ok(list)));
        let _ = app.update(Message::DeletePlaylist);
        let _ = app.update(Message::DeletePlaylist);
        assert_eq!(app.waiting_delete(), Some("td-1"));
    }

    /// A song that friends see.
    fn play_shared(app: &mut App) {
        let friends = Friends { sharing: Sharing { server: true, backrooms: false }, ..Default::default() };
        let _ = app.update(Message::Social(Box::new(social::Msg::Friends(Ok(friends)))));
        let mix = Track { title: "An hour of rain".into(), video_id: Some("dQw4w9WgXcQ".into()), ..Default::default() };
        let _ = app.update(Message::PlayList(vec![mix], 0));
    }

    /// Audio that sounds until it is paused.
    struct Sounding(bool);
    impl AudioBackend for Sounding {
        fn load(&mut self, _: &str) {
            self.0 = true;
        }
        fn play(&mut self) {
            self.0 = true;
        }
        fn pause(&mut self) {
            self.0 = false;
        }
        fn seek(&mut self, _: f64) {}
        fn set_volume(&mut self, _: f32) {}
        fn position(&self) -> f64 {
            0.0
        }
        fn duration(&self) -> Option<f64> {
            Some(3600.0)
        }
        fn is_playing(&self) -> bool {
            self.0
        }
        fn is_finished(&self) -> bool {
            false
        }
        fn error(&self) -> Option<String> {
            None
        }
    }

    #[test]
    fn a_playlist_deleted_just_before_quitting_is_deleted_on_the_server() {
        let _turn = turn();
        let (base, asked) = server();
        let mut app = signed_in(&base);
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        // Quitting asks the server only for a delete that stands.
        for (load, undone) in [(1, true), (2, false)] {
            delete_playlist(&mut app, load);
            keep(&app);
            if undone {
                let _ = app.update(Message::DeleteUndo);
                keep(&app);
            }
            send();
            let request = asked.recv_timeout(Duration::from_millis(if undone { 300 } else { 5000 })).ok();
            assert_eq!(request.is_none(), undone, "{request:?}");
            assert!(request.is_none_or(|(r, _)| r.starts_with("delete /api/my/playlists/td-1 ") && r.contains("authorization: bearer maya-session")));
        }
    }

    #[test]
    fn quitting_in_the_middle_of_a_song_says_that_it_stopped() {
        let _turn = turn();
        let (base, asked) = server();
        let mut app = signed_in(&base);
        play_shared(&mut app);
        // Paused, the server counts nothing on, so there is nothing to say and nothing to wait for.
        for playing in [true, false] {
            if !playing {
                let _ = app.update(Message::TogglePlay);
            }
            let _ = app.update(Message::Tick(Instant::now()));
            assert_eq!(app.stopped_report().is_some(), playing);
            keep(&app);
            send();
            let Ok((head, body)) = asked.recv_timeout(Duration::from_millis(if playing { 5000 } else { 300 })) else {
                assert!(!playing, "friends still see the song");
                continue;
            };
            assert!(playing, "{body}");
            assert!(head.starts_with("post /api/social/now ") && head.contains("authorization: bearer maya-session"), "{head}");
            assert!(body["now"]["video_id"] == "dQw4w9WgXcQ" && body["now"]["paused"] == true, "{body}");
        }
    }

    /// A delete that joins a song already playing must not take the song's report away, and the other way round.
    #[test]
    fn quitting_with_a_delete_and_a_song_says_both() {
        let _turn = turn();
        let (base, asked) = server();
        let mut app = signed_in(&base);
        play_shared(&mut app);
        let _ = app.update(Message::Tick(Instant::now()));
        keep(&app);
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        delete_playlist(&mut app, 1);
        keep(&app);
        send();
        let mut asks = [(); 2].map(|()| asked.recv_timeout(Duration::from_secs(5)).expect("both are sent").0);
        asks.sort();
        assert!(asks[0].starts_with("delete /api/my/playlists/td-1 ") && asks[1].starts_with("post /api/social/now "), "{asks:?}");
    }
}
