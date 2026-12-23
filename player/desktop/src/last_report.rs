//! The people on this server see what plays here, and the server counts a song on by itself until it ends. An app that
//! quits in the middle of one says that it stopped, as it does on sign-out.
use serde_json::Value;
use std::sync::{Mutex, mpsc};
use std::time::Duration;
use tapedeck_ui::App;

/// Quitting waits this long for the server, and no longer.
const LIMIT: Duration = Duration::from_secs(3);

struct Waiting {
    report: Value,
    go: mpsc::Sender<()>,
    done: mpsc::Receiver<()>,
}

static WAITING: Mutex<Option<Waiting>> = Mutex::new(None);

/// Asked after every message: what the server would have to hear if the app quit now.
pub fn keep(app: &App) {
    let Ok(mut now) = WAITING.lock() else { return };
    let report = app.stopped_report();
    if now.as_ref().map(|w| &w.report) == report {
        return;
    }
    *now = report.map(|report| {
        let (client, last) = (app.client().clone(), report.clone());
        let ((go, quitting), (tell, done)) = (mpsc::channel(), mpsc::channel());
        // Its thread starts now, not at exit, when starting one may be too late.
        std::thread::spawn(move || {
            // An error: another report took its place.
            if quitting.recv().is_ok()
                && let Ok(runtime) = iced::executor::Default::new()
            {
                let _ = runtime.block_on(client.social_now(Some(last)));
                let _ = tell.send(());
            }
        });
        on_exit();
        Waiting { report: report.clone(), go, done }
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
    use std::time::Instant;
    use tapedeck_core::{AudioBackend, Friends, Sharing, Track};
    use tapedeck_ui::{Message, Session, social};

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
    fn quitting_in_the_middle_of_a_song_says_that_it_stopped() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let (told, asked) = mpsc::channel();
        std::thread::spawn(move || {
            for socket in server.incoming() {
                let mut socket = socket.unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut head = String::new();
                while reader.read_line(&mut head).unwrap() > 0 && !head.ends_with("\r\n\r\n") {}
                let length = head.to_ascii_lowercase().lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok());
                let mut body = vec![0; length.unwrap_or(0)];
                reader.read_exact(&mut body).unwrap();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
                told.send((head, serde_json::from_slice::<Value>(&body).unwrap_or_default())).unwrap();
            }
        });
        let store = crate::EnvSession(Session { base: base.clone(), token: "maya-session".into() });
        let (mut app, _) = App::new(&base, Box::new(store), Box::new(Sounding(false)));
        let friends = Friends { sharing: Sharing { server: true, backrooms: false }, ..Default::default() };
        let _ = app.update(Message::Social(Box::new(social::Msg::Friends(Ok(friends)))));
        let mix = Track { title: "An hour of rain".into(), video_id: Some("dQw4w9WgXcQ".into()), ..Default::default() };
        let _ = app.update(Message::PlayList(vec![mix], 0));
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
            let head = head.to_ascii_lowercase();
            assert!(head.starts_with("post /api/social/now ") && head.contains("authorization: bearer maya-session"), "{head}");
            assert!(body["now"]["video_id"] == "dQw4w9WgXcQ" && body["now"]["paused"] == true, "{body}");
        }
    }
}
