//! A `Read + Seek` view of an HTTP stream that downloads in the background.
//! Reads block only until the bytes they need have arrived, so playback starts
//! after the first chunk and seeking inside the downloaded part is instant.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

struct State {
    data: Vec<u8>,
    total: Option<u64>,
    done: bool,
    error: Option<String>,
}

pub struct Shared {
    state: Mutex<State>,
    ready: Condvar,
    pub cancel: AtomicBool,
}

pub struct HttpSource {
    shared: Arc<Shared>,
    pos: u64,
}

impl HttpSource {
    pub fn open(url: &str, cancel_old: Option<&Arc<Shared>>) -> Self {
        if let Some(old) = cancel_old {
            old.cancel.store(true, Ordering::Relaxed);
        }
        let shared = Arc::new(Shared {
            state: Mutex::new(State { data: Vec::new(), total: None, done: false, error: None }),
            ready: Condvar::new(),
            cancel: AtomicBool::new(false),
        });
        let bg = shared.clone();
        let url = url.to_owned();
        std::thread::Builder::new()
            .name("tapedeck-fetch".into())
            .spawn(move || fetch(&url, &bg))
            .expect("spawn fetch thread");
        Self { shared, pos: 0 }
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Total length in bytes, once the server has said it.
    pub fn wait_len(&self) -> Option<u64> {
        let mut s = self.shared.state.lock().unwrap();
        while s.total.is_none() && !s.done {
            s = self.shared.ready.wait(s).unwrap();
        }
        s.total
    }
}

fn fetch(url: &str, shared: &Shared) {
    let finish = |err: Option<String>| {
        let mut s = shared.state.lock().unwrap();
        s.done = true;
        s.error = err;
        shared.ready.notify_all();
    };
    let client = match reqwest::blocking::Client::builder()
        .timeout(None)
        .connect_timeout(Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => return finish(Some(e.without_url().to_string())),
    };
    let mut buf = vec![0u8; 64 * 1024];
    // A Wi-Fi blip drops the connection; reconnect and ask only for the bytes still missing, so the song keeps
    // playing from the buffer instead of stopping. Waits grow 0.25 s → 8 s (about 15 s in all).
    let mut retries_left = RESUME_WAITS_MS.len();
    loop {
        if shared.cancel.load(Ordering::Relaxed) {
            return finish(None);
        }
        let have = shared.state.lock().unwrap().data.len() as u64;
        let mut req = client.get(url);
        if have > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let lost = match req.send() {
            // A resume must be answered with the missing part (206); a full 200 would repeat bytes already played.
            Ok(r) if have > 0 && r.status().as_u16() != 206 => {
                return finish(Some(format!("server could not resume ({})", r.status().as_u16())));
            }
            Ok(r) if r.status().is_success() => {
                if have == 0 {
                    let mut s = shared.state.lock().unwrap();
                    s.total = r.content_length();
                    if let Some(n) = s.total {
                        s.data.reserve_exact(n as usize);
                    }
                    shared.ready.notify_all();
                }
                let mut resp = r;
                loop {
                    if shared.cancel.load(Ordering::Relaxed) {
                        return finish(None);
                    }
                    match resp.read(&mut buf) {
                        Ok(0) => {
                            let s = shared.state.lock().unwrap();
                            let short = s.total.is_some_and(|t| (s.data.len() as u64) < t);
                            drop(s);
                            if !short {
                                return finish(None);
                            }
                            break "connection closed early".to_owned();
                        }
                        Ok(n) => {
                            let mut s = shared.state.lock().unwrap();
                            s.data.extend_from_slice(&buf[..n]);
                            shared.ready.notify_all();
                            retries_left = RESUME_WAITS_MS.len(); // progress resets the budget
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => break format!("{}", e.kind()),
                    }
                }
            }
            // 4xx/5xx on the first request is a real answer (not found, signed out), not a network blip.
            Ok(r) if have == 0 => return finish(Some(format!("server said {}", r.status().as_u16()))),
            Ok(r) => format!("server said {}", r.status().as_u16()),
            Err(e) => e.without_url().to_string(),
        };
        if retries_left == 0 {
            return finish(Some(format!("connection lost: {lost}")));
        }
        let wait = RESUME_WAITS_MS[RESUME_WAITS_MS.len() - retries_left];
        retries_left -= 1;
        // Sleep in small steps so skipping to another song is not held up by a pending retry.
        let until = std::time::Instant::now() + Duration::from_millis(wait);
        while std::time::Instant::now() < until {
            if shared.cancel.load(Ordering::Relaxed) {
                return finish(None);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Waits before each reconnect after a dropped stream.
const RESUME_WAITS_MS: [u64; 6] = [250, 500, 1000, 2000, 4000, 8000];

impl Read for HttpSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut s = self.shared.state.lock().unwrap();
        loop {
            if self.shared.cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            let have = s.data.len() as u64;
            if self.pos < have {
                let start = self.pos as usize;
                let n = out.len().min(s.data.len() - start);
                out[..n].copy_from_slice(&s.data[start..start + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            if s.done {
                return match &s.error {
                    Some(e) => Err(io::Error::other(e.clone())),
                    None => Ok(0),
                };
            }
            s = self.shared.ready.wait_timeout(s, Duration::from_millis(100)).unwrap().0;
        }
    }
}

impl Seek for HttpSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let len = self.wait_len().map(|n| n as i64);
        let new = match to {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(d) => len.ok_or_else(|| io::Error::other("unknown length"))? + d,
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = new as u64;
        Ok(self.pos)
    }
}

impl symphonia::core::io::MediaSource for HttpSource {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        self.wait_len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// A server that cuts the first response off halfway, then answers a `Range: bytes=N-` request with the rest.
    /// This is what a Wi-Fi drop looks like to the player.
    fn flaky_server(body: Vec<u8>) -> (String, std::thread::JoinHandle<Vec<Option<usize>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/s", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let mut ranges = Vec::new();
            for (n, conn) in l.incoming().take(2).enumerate() {
                let mut c = conn.unwrap();
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut range = None;
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = Some(v.trim().trim_end_matches('-').parse::<usize>().unwrap());
                    }
                }
                ranges.push(range);
                if n == 0 {
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\n\r\n", body.len());
                    c.write_all(head.as_bytes()).unwrap();
                    c.write_all(&body[..body.len() / 2]).unwrap();
                    // The connection drops here, mid-body.
                } else {
                    let from = range.unwrap_or(0);
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\n\r\n",
                        body.len() - from,
                        from,
                        body.len() - 1,
                        body.len()
                    );
                    c.write_all(head.as_bytes()).unwrap();
                    c.write_all(&body[from..]).unwrap();
                }
            }
            ranges
        });
        (url, h)
    }

    #[test]
    fn a_dropped_connection_resumes_where_it_stopped() {
        let body: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let (url, server) = flaky_server(body.clone());
        let mut src = HttpSource::open(&url, None);
        let mut got = Vec::new();
        src.read_to_end(&mut got).expect("the stream should survive one dropped connection");
        assert_eq!(got.len(), body.len());
        assert!(got == body, "resumed bytes must line up with the first part");
        let ranges = server.join().unwrap();
        assert_eq!(ranges[1], Some(body.len() / 2), "the retry asks only for the missing bytes");
    }
}
