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
    /// A newer seek is waiting: a read that would have to wait for the download fails instead, so that the seek gets its
    /// turn. Set and cleared together with the seek (`NativePlayer::seek`, `decode_track`).
    pub interrupt: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        Shared {
            state: Mutex::new(State { data: Vec::new(), total: None, done: false, error: None }),
            ready: Condvar::new(),
            cancel: AtomicBool::new(false),
            interrupt: AtomicBool::new(false),
        }
    }
}

impl State {
    /// Every byte the server said the song has is here.
    fn complete(&self) -> bool {
        self.total.is_some_and(|t| self.data.len() as u64 >= t)
    }
}

pub struct HttpSource {
    shared: Arc<Shared>,
    pos: u64,
    seekable: Arc<AtomicBool>,
}

impl HttpSource {
    pub fn open(url: &str, cancel_old: Option<&Arc<Shared>>) -> Self {
        if let Some(old) = cancel_old {
            old.cancel.store(true, Ordering::Relaxed);
        }
        Self::start(url, Shared::new(), IDLE_TIMEOUT)
    }

    fn start(url: &str, shared: Shared, idle: Duration) -> Self {
        let shared = Arc::new(shared);
        let bg = shared.clone();
        let url = url.to_owned();
        std::thread::Builder::new()
            .name("tapedeck-fetch".into())
            .spawn(move || fetch(&url, &bg, idle))
            .expect("spawn fetch thread");
        Self { shared, pos: 0, seekable: Arc::new(AtomicBool::new(true)) }
    }

    /// A fresh seekable view over the same background download starting at byte 0.
    pub fn rewind_view(&self) -> Self {
        Self { shared: self.shared.clone(), pos: 0, seekable: Arc::new(AtomicBool::new(true)) }
    }

    /// Shared handle controlling what `MediaSource::is_seekable` reports.
    pub fn seekable_flag(&self) -> Arc<AtomicBool> {
        self.seekable.clone()
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// True if the background download has already finished with an error (do not reuse a dead preload).
    pub fn has_error(&self) -> bool {
        let s = self.shared.state.lock().unwrap();
        s.done && s.error.is_some()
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

/// What to do with the server's answer to a resume request (`Range: bytes={have}-`).
#[derive(Debug, PartialEq)]
pub(crate) enum Resume {
    /// The missing part, starting at the right byte: keep reading.
    Stream,
    /// Nothing is missing: the song is complete.
    Done,
    /// A temporary server problem: wait and ask again.
    Retry(String),
    /// The server can't send just the missing part; playing on would repeat or skip audio.
    Fail(String),
}

pub(crate) fn resume_verdict(code: u16, content_range: Option<&str>, have: u64, total: Option<u64>) -> Resume {
    match code {
        206 => {
            if content_range.is_some_and(|v| v.trim().starts_with(&format!("bytes {have}-"))) {
                Resume::Stream
            } else {
                Resume::Fail(format!(
                    "server could not resume (asked from byte {have}, got {})",
                    content_range.unwrap_or("no Content-Range")
                ))
            }
        }
        416 if total == Some(have) => Resume::Done,
        429 | 500..=599 => Resume::Retry(format!("server said {code}")),
        _ => Resume::Fail(format!("server could not resume ({code})")),
    }
}

/// Shared blocking HTTP client for production streams (`idle == IDLE_TIMEOUT`), so tracks reuse warm
/// keep-alive connections instead of spawning a fresh Tokio runtime + TLS stack per song.
///
/// In reqwest's blocking client, `ClientBuilder::timeout` applies to each read wait on its own (headers,
/// then every body `read`), not to the whole download. Tests that pass a custom short `idle` build a
/// dedicated client with that per-read timeout so steady streams aren't cut off.
pub(crate) fn shared_client() -> Result<reqwest::blocking::Client, String> {
    static CLIENT: Mutex<Option<reqwest::blocking::Client>> = Mutex::new(None);
    let mut guard = CLIENT.lock().unwrap();
    if let Some(c) = guard.as_ref() {
        return Ok(c.clone());
    }
    let c = reqwest::blocking::Client::builder()
        .timeout(IDLE_TIMEOUT)
        .connect_timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(4)
        .build()
        .map_err(|e| e.without_url().to_string())?;
    *guard = Some(c.clone());
    Ok(c)
}

fn fetch(url: &str, shared: &Shared, idle: Duration) {
    let finish = |err: Option<String>| {
        let mut s = shared.state.lock().unwrap();
        s.done = true;
        s.error = err;
        shared.ready.notify_all();
    };
    let client = if idle == IDLE_TIMEOUT {
        match shared_client() {
            Ok(c) => c,
            Err(e) => return finish(Some(e)),
        }
    } else {
        match reqwest::blocking::Client::builder()
            .timeout(idle)
            .connect_timeout(Duration::from_secs(10))
            .build()
        {
            Ok(c) => c,
            Err(e) => return finish(Some(e.without_url().to_string())),
        }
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
            Err(e) => e.without_url().to_string(),
            // 4xx/5xx on the first request is a real answer (not found, signed out), not a network blip.
            Ok(r) if have == 0 && !r.status().is_success() => {
                return finish(Some(format!("server said {}", r.status().as_u16())));
            }
            Ok(mut resp) => 'resp: {
                if have > 0 {
                    let total = shared.state.lock().unwrap().total;
                    let range = resp.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok());
                    match resume_verdict(resp.status().as_u16(), range, have, total) {
                        Resume::Stream => {}
                        Resume::Done => return finish(None),
                        Resume::Retry(why) => break 'resp why,
                        Resume::Fail(why) => return finish(Some(why)),
                    }
                } else {
                    let mut s = shared.state.lock().unwrap();
                    s.total = resp.content_length();
                    if let Some(n) = s.total {
                        s.data.reserve_exact(n as usize);
                    }
                    shared.ready.notify_all();
                }
                loop {
                    if shared.cancel.load(Ordering::Relaxed) {
                        return finish(None);
                    }
                    match resp.read(&mut buf) {
                        Ok(0) => {
                            let s = shared.state.lock().unwrap();
                            let short = s.total.is_some() && !s.complete();
                            drop(s);
                            if !short {
                                return finish(None);
                            }
                            break 'resp "connection closed early".to_owned();
                        }
                        Ok(n) => {
                            let mut s = shared.state.lock().unwrap();
                            s.data.extend_from_slice(&buf[..n]);
                            shared.ready.notify_all();
                            retries_left = RESUME_WAITS_MS.len(); // progress resets the budget
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        // The connection broke after the last byte arrived: nothing is missing.
                        Err(_) if shared.state.lock().unwrap().complete() => return finish(None),
                        Err(e) => break 'resp format!("{}", e.kind()),
                    }
                }
            }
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
pub(crate) const RESUME_WAITS_MS: [u64; 6] = [250, 500, 1000, 2000, 4000, 8000];

/// How long the server may stay silent (no headers, or no body bytes) before the connection counts as lost.
const IDLE_TIMEOUT: Duration = Duration::from_secs(20);

impl Read for HttpSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut s = self.shared.state.lock().unwrap();
        loop {
            if self.shared.cancel.load(Ordering::Relaxed) {
                // Not `ErrorKind::Interrupted`: that means "try again", which symphonia's packet read does without end.
                return Err(io::Error::other("cancelled"));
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
            if self.shared.interrupt.load(Ordering::Relaxed) {
                return Err(io::Error::other("interrupted by a seek"));
            }
            s = self.shared.ready.wait_timeout(s, Duration::from_millis(100)).unwrap().0;
        }
    }
}

impl Seek for HttpSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        // i128: an MP4 box that "runs to the end of the file" has symphonia skip by nearly i64::MAX, which would
        // overflow i64 arithmetic. A position past the end just reads as the end of the song.
        let new = match to {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::Current(d) => i128::from(self.pos) + i128::from(d),
            SeekFrom::End(d) => {
                i128::from(self.wait_len().ok_or_else(|| io::Error::other("unknown length"))?) + i128::from(d)
            }
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = u64::try_from(new).unwrap_or(u64::MAX);
        Ok(self.pos)
    }
}

impl symphonia::core::io::MediaSource for HttpSource {
    fn is_seekable(&self) -> bool {
        self.seekable.load(Ordering::Acquire)
    }
    fn byte_len(&self) -> Option<u64> {
        self.wait_len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Instant;

    type Step = Box<dyn FnOnce(TcpStream, Option<usize>) + Send>;

    /// A local server that answers its n-th connection with `steps[n]`, then stops listening (so a further
    /// reconnect is refused). Returns the `Range: bytes=N-` start each request asked for.
    fn scripted_server(steps: Vec<Step>) -> (String, std::thread::JoinHandle<Vec<Option<usize>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/s", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let mut ranges = Vec::new();
            for step in steps {
                let (c, _) = l.accept().unwrap();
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
                step(c, range);
            }
            ranges
        });
        (url, h)
    }

    fn song() -> Vec<u8> {
        (0..300_000u32).map(|i| (i % 251) as u8).collect()
    }

    /// 200 with the full length, then the connection drops halfway: what a Wi-Fi drop looks like to the player.
    fn half_then_drop(body: Vec<u8>) -> Step {
        Box::new(move |mut c, _| {
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\n\r\n", body.len());
            c.write_all(head.as_bytes()).unwrap();
            c.write_all(&body[..body.len() / 2]).unwrap();
        })
    }

    /// A correct answer to `Range: bytes=N-`.
    fn the_rest(body: Vec<u8>) -> Step {
        Box::new(move |mut c, range| {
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
        })
    }

    fn status(code: u16) -> Step {
        Box::new(move |mut c, _| {
            let head = format!("HTTP/1.1 {code} Status\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            c.write_all(head.as_bytes()).unwrap();
        })
    }

    /// A source whose first `have` bytes of `body` already arrived, as after a drop.
    fn resumed(url: &str, body: &[u8], have: usize, idle: Duration) -> HttpSource {
        let shared = Shared::new();
        {
            let mut s = shared.state.lock().unwrap();
            s.data = body[..have].to_vec();
            s.total = Some(body.len() as u64);
        }
        HttpSource::start(url, shared, idle)
    }

    #[test]
    fn a_huge_relative_seek_lands_at_the_end_instead_of_overflowing() {
        let body = song();
        let (url, _server) = scripted_server(vec![the_rest(body.clone())]);
        let mut src = HttpSource::open(&url, None);
        let mut head = vec![0u8; 100_000];
        src.read_exact(&mut head).unwrap();
        let at = src.seek(SeekFrom::Current(i64::MAX - 65_536)).expect("a skip past the end is not an error");
        assert!(at > body.len() as u64);
        let mut rest = Vec::new();
        assert_eq!(src.read_to_end(&mut rest).unwrap(), 0, "past the end reads as the end of the song");
    }

    #[test]
    fn a_dropped_connection_resumes_where_it_stopped() {
        let body = song();
        let (url, server) = scripted_server(vec![half_then_drop(body.clone()), the_rest(body.clone())]);
        let mut src = HttpSource::open(&url, None);
        let mut got = Vec::new();
        src.read_to_end(&mut got).expect("the stream should survive one dropped connection");
        assert_eq!(got.len(), body.len());
        assert!(got == body, "resumed bytes must line up with the first part");
        let ranges = server.join().unwrap();
        assert_eq!(ranges[1], Some(body.len() / 2), "the retry asks only for the missing bytes");
    }

    #[test]
    fn a_server_error_on_resume_is_retried() {
        let body = song();
        let (url, server) =
            scripted_server(vec![half_then_drop(body.clone()), status(502), the_rest(body.clone())]);
        let mut src = HttpSource::open(&url, None);
        let mut got = Vec::new();
        src.read_to_end(&mut got).expect("a 502 while resuming is a blip; the next try gets the rest");
        assert!(got == body);
        let half = Some(body.len() / 2);
        assert_eq!(server.join().unwrap(), vec![None, half, half]);
    }

    #[test]
    fn a_416_when_every_byte_is_here_finishes_the_song() {
        let body = song();
        let (url, server) = scripted_server(vec![status(416)]);
        let mut src = resumed(&url, &body, body.len(), IDLE_TIMEOUT);
        let mut got = Vec::new();
        src.read_to_end(&mut got).expect("416 for bytes=N- with N = the full length means nothing is missing");
        assert!(got == body);
        assert_eq!(server.join().unwrap(), vec![Some(body.len())]);
    }

    #[test]
    fn a_206_from_the_wrong_byte_is_refused() {
        let body = song();
        let wrong: Step = {
            let body = body.clone();
            Box::new(move |mut c, _| {
                // Ignores the Range and sends the song from the start, labelled as a partial answer.
                let n = body.len();
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {n}\r\nContent-Range: bytes 0-{}/{n}\r\n\r\n",
                    n - 1
                );
                // The player hangs up partway; the write errors are expected.
                let _ = c.write_all(head.as_bytes());
                let _ = c.write_all(&body);
            })
        };
        let (url, server) = scripted_server(vec![half_then_drop(body.clone()), wrong]);
        let mut src = HttpSource::open(&url, None);
        let mut got = Vec::new();
        let err = src.read_to_end(&mut got).expect_err("bytes from the wrong place would repeat audio");
        assert!(err.to_string().contains("could not resume"), "{err}");
        assert_eq!(got.len(), body.len() / 2, "nothing from the bad answer is kept");
        server.join().unwrap();
    }

    #[test]
    fn a_break_after_the_last_byte_still_finishes_the_song() {
        let body = song();
        let have = body.len() - 10;
        let rest: Step = {
            let body = body.clone();
            Box::new(move |mut c, _| {
                // Promises 20 bytes but only 10 are left, then closes: the read errors after the song is complete.
                let n = body.len();
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: 20\r\nContent-Range: bytes {have}-{}/{n}\r\n\r\n",
                    n - 1
                );
                c.write_all(head.as_bytes()).unwrap();
                c.write_all(&body[have..]).unwrap();
            })
        };
        let (url, server) = scripted_server(vec![rest]);
        let mut src = resumed(&url, &body, have, IDLE_TIMEOUT);
        let mut got = Vec::new();
        src.read_to_end(&mut got).expect("every byte arrived, so the error after them does not matter");
        assert!(got == body);
        server.join().unwrap();
    }

    #[test]
    fn a_silent_connection_times_out_and_resumes() {
        let body = song();
        let stall: Step = {
            let body = body.clone();
            Box::new(move |mut c, _| {
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
                c.write_all(head.as_bytes()).unwrap();
                c.write_all(&body[..body.len() / 2]).unwrap();
                // A Wi-Fi blackhole: the connection stays open and nothing more arrives.
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(5));
                    drop(c);
                });
            })
        };
        let (url, server) = scripted_server(vec![stall, the_rest(body.clone())]);
        let started = Instant::now();
        let mut src = HttpSource::start(&url, Shared::new(), Duration::from_millis(300));
        let mut got = Vec::new();
        src.read_to_end(&mut got).expect("a stalled stream reconnects");
        assert!(got == body);
        assert!(started.elapsed() < Duration::from_secs(3), "took {:?}: the stall was not cut off", started.elapsed());
        assert_eq!(server.join().unwrap(), vec![None, Some(body.len() / 2)]);
    }

    #[test]
    fn a_slow_but_steady_stream_is_not_cut_off() {
        let body = song();
        let trickle: Step = {
            let body = body.clone();
            Box::new(move |mut c, _| {
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
                c.write_all(head.as_bytes()).unwrap();
                // 8 pieces 150 ms apart: 1.2 s in all, far longer than the 300 ms idle limit, never silent that long.
                for piece in body.chunks(body.len() / 8 + 1) {
                    c.write_all(piece).unwrap();
                    c.flush().unwrap();
                    std::thread::sleep(Duration::from_millis(150));
                }
            })
        };
        let (url, server) = scripted_server(vec![trickle]);
        let mut src = HttpSource::start(&url, Shared::new(), Duration::from_millis(300));
        let mut got = Vec::new();
        src.read_to_end(&mut got).expect("a steady stream must not be cut off by the idle limit");
        assert!(got == body);
        assert_eq!(server.join().unwrap(), vec![None], "one connection, no reconnect");
    }

    /// Skipping a song that is still arriving ends the read. (`Interrupted` made `read_exact` try again forever.)
    #[test]
    fn a_cancelled_read_ends() {
        let (url, _server) = scripted_server(vec![Box::new(|mut c, _| {
            c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nabc").unwrap();
            std::thread::sleep(Duration::from_secs(3));
        })]);
        let mut src = HttpSource::open(&url, None);
        let shared = src.shared().clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(src.read_exact(&mut [0; 1000]).is_err()));
        std::thread::sleep(Duration::from_millis(100));
        shared.cancel.store(true, Ordering::Relaxed);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(true));
    }

    #[test]
    fn resume_answers() {
        let range = Some("bytes 100-299/300");
        assert_eq!(resume_verdict(206, range, 100, Some(300)), Resume::Stream);
        assert!(matches!(resume_verdict(206, Some("bytes 1000-1299/1300"), 100, Some(1300)), Resume::Fail(_)));
        assert!(matches!(resume_verdict(206, None, 100, Some(300)), Resume::Fail(_)));
        assert_eq!(resume_verdict(416, None, 300, Some(300)), Resume::Done);
        assert!(matches!(resume_verdict(416, None, 100, Some(300)), Resume::Fail(_)));
        assert!(matches!(resume_verdict(429, None, 100, Some(300)), Resume::Retry(_)));
        assert!(matches!(resume_verdict(503, None, 100, Some(300)), Resume::Retry(_)));
        assert!(matches!(resume_verdict(200, None, 100, Some(300)), Resume::Fail(_)));
        assert!(matches!(resume_verdict(404, None, 100, Some(300)), Resume::Fail(_)));
    }
}
