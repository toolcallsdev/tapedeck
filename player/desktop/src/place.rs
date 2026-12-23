//! The place in the book that plays, told to the server as the app quits: up to 15 seconds of listening were not told
//! yet (`tapedeck_core::books`), or the server did not take the last place, and the app's own requests end with its window.
use std::sync::{Mutex, mpsc};
use std::time::Duration;
use tapedeck_core::client::{place_body, place_path};
use tapedeck_ui::App;

/// Quitting waits this long for the server, never longer.
const WAIT: Duration = Duration::from_secs(3);

struct Last {
    url: String,
    token: String,
    body: serde_json::Value,
}

static LAST: Mutex<Vec<Last>> = Mutex::new(Vec::new());

/// After every message: what would have to be told if the app quit now.
pub fn remember(app: &App) {
    #[cfg(target_os = "macos")]
    dock::watch();
    let c = app.client();
    let last = app.untold_places().into_iter().filter_map(|(id, at, listened)| {
        Some(Last { url: c.url(&place_path(&id), &[]).into(), token: c.token()?.to_owned(), body: place_body(at, listened) })
    });
    if let Ok(mut l) = LAST.lock() {
        *l = last.collect();
    }
}

/// The app is quitting. Told once, however often this is called.
pub fn tell() {
    let last = LAST.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default();
    if last.is_empty() {
        return;
    }
    let (done, told) = mpsc::channel();
    std::thread::spawn(move || {
        let http = reqwest::blocking::Client::builder().timeout(WAIT).build();
        for last in last {
            let sent = http.as_ref().map(|h| {
                h.post(last.url).bearer_auth(last.token).header("Content-Type", "application/json").body(last.body.to_string()).send()
            });
            if let Ok(Err(e)) = sent {
                eprintln!("the place in the book was not told: {}", e.without_url());
            }
        }
        let _ = done.send(());
    });
    let _ = told.recv_timeout(WAIT);
}

/// Quit from the Dock or with Cmd-Q: AppKit ends the process without returning to `main`.
#[cfg(target_os = "macos")]
mod dock {
    extern "C" fn quit() {
        super::tell();
    }

    pub fn watch() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            // SAFETY: the callback lives as long as the process, takes no arguments and never unwinds.
            unsafe {
                libc::atexit(quit);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};

    #[test]
    fn quitting_tells_the_place_once() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let c = tapedeck_core::Client::new(&format!("http://{}", server.local_addr().unwrap()), Some("secret".into())).unwrap();
        let peer = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut head = Vec::new();
            let mut length = 0;
            for line in (&mut reader).lines().map(Result::unwrap).take_while(|l| !l.is_empty()) {
                if let Some(n) = line.to_lowercase().strip_prefix("content-length: ") {
                    length = n.parse().unwrap();
                }
                head.push(line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").unwrap();
            (head, String::from_utf8(body).unwrap())
        });
        *LAST.lock().unwrap() = vec![Last { url: c.url(&place_path("b-1"), &[]).into(), token: "secret".into(), body: place_body(61.234, 1.2 + 3.3000000001) }];
        tell();
        let (head, body) = peer.join().unwrap();
        assert!(head[0].starts_with("POST /api/books/b-1/place "), "{head:?}");
        assert!(head.iter().any(|l| l.eq_ignore_ascii_case("authorization: Bearer secret")));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&body).unwrap(), serde_json::json!({ "at": 61.2, "listened": 4.5 }));
        // Nobody answers any more: a second call has nothing to say and returns at once.
        assert!(LAST.lock().unwrap().is_empty());
        tell();
    }
}
