//! A playlist deleted with Undo still showing: the app says it is gone, so when it quits before Undo goes away the
//! server hears of it then, as it does on sign-out.
use std::sync::{Mutex, mpsc};
use std::time::Duration;
use tapedeck_ui::App;

/// Quitting waits this long for the server, and no longer.
const LIMIT: Duration = Duration::from_secs(3);

struct Waiting {
    id: String,
    go: mpsc::Sender<()>,
    done: mpsc::Receiver<()>,
}

static WAITING: Mutex<Option<Waiting>> = Mutex::new(None);

/// Asked after every message: which delete would be lost if the app quit now.
pub fn keep(app: &App) {
    let Ok(mut now) = WAITING.lock() else { return };
    let id = app.waiting_delete();
    if now.as_ref().map(|w| w.id.as_str()) == id {
        return;
    }
    *now = id.map(|id| {
        let (id, client) = (id.to_owned(), app.client().clone());
        let ((go, quitting), (tell, done)) = (mpsc::channel(), mpsc::channel());
        let gone = id.clone();
        // Its thread starts now, not at exit, when starting one may be too late.
        std::thread::spawn(move || {
            // An error: it was undone, or sent in the ordinary way.
            if quitting.recv().is_ok()
                && let Ok(runtime) = iced::executor::Default::new()
            {
                let _ = runtime.block_on(client.delete_playlist(&gone));
                let _ = tell.send(());
            }
        });
        on_exit();
        Waiting { id, go, done }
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
    use std::io::{BufRead, BufReader, Write};
    use tapedeck_ui::{Message, Route, Session};

    #[test]
    fn a_playlist_deleted_just_before_quitting_is_deleted_on_the_server() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let (told, asked) = mpsc::channel();
        std::thread::spawn(move || {
            for socket in server.incoming() {
                let mut socket = socket.unwrap();
                let mut request = String::new();
                let mut reader = BufReader::new(&mut socket);
                while reader.read_line(&mut request).unwrap() > 0 && !request.ends_with("\r\n\r\n") {}
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
                told.send(request.to_ascii_lowercase()).unwrap();
            }
        });
        let store = crate::EnvSession(Session { base: base.clone(), token: "maya-session".into() });
        let (mut app, _) = App::new(&base, Box::new(store), Box::new(crate::NoAudio("test".into())));
        let _ = app.update(Message::Go(Route::MyPlaylist("td-1".into())));
        // Undo opens the playlist again: the page's second load. Quitting asks the server only for a delete that stands.
        for (load, undone) in [(1, true), (2, false)] {
            let list = serde_json::from_value(serde_json::json!({"id": "td-1", "name": "Road trip", "state": "ready"})).unwrap();
            let _ = app.update(Message::MyPlaylistLoaded("td-1".into(), load, Ok(list)));
            let _ = app.update(Message::DeletePlaylist);
            let _ = app.update(Message::DeletePlaylist);
            assert_eq!(app.waiting_delete(), Some("td-1"));
            keep(&app);
            if undone {
                let _ = app.update(Message::DeleteUndo);
                keep(&app);
            }
            send();
            let request = asked.recv_timeout(Duration::from_millis(if undone { 300 } else { 5000 })).ok();
            assert_eq!(request.is_none(), undone, "{request:?}");
            assert!(request.is_none_or(|r| r.starts_with("delete /api/my/playlists/td-1 ") && r.contains("authorization: bearer maya-session")));
        }
    }
}
