//! A `Read + Seek` view of an HTTP stream that downloads in the background.
//! For streams with known length (`Content-Length` or `clen=`) and byte-range support,
//! fetches in 1 MB chunks with a permanently cached 64 KB `head` + bounded 4 MB window,
//! resuming at the exact byte offset (`Range: bytes={pos}-{end}`) with interruptible
//! exponential backoff on mid-stream drops while buffered bytes play.
//! Falls back cleanly to a single-stream download when ranges or length aren't available.

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Chunk size for byte-ranged song downloads (1 MB).
pub(crate) const CHUNK_BYTES: u64 = 1024 * 1024;
/// Permanently cached file head (64 KB) so re-probes and seeks to the start never re-fetch.
pub(crate) const HEAD_BYTES: usize = 64 * 1024;
/// Maximum buffered window kept in memory for chunked streams (4 MB).
pub(crate) const KEEP_BYTES: usize = 4 * 1024 * 1024;
/// Read-ahead limit during startup before `EARLY_READ` bytes have been consumed (512 KB).
const EARLY_READ: u64 = 256 * 1024;
const AHEAD_EARLY: u64 = 512 * 1024;
/// Read-ahead limit during steady playback (2 MB).
const AHEAD_STEADY: u64 = 2 * 1024 * 1024;
/// A forward read within this distance of `write_pos` waits instead of opening a new range request.
const NEAR_SEEK: u64 = 64 * 1024;

/// Waits before each reconnect after a dropped stream (5 tries, exponential backoff).
pub(crate) const RESUME_WAITS_MS: [u64; 5] = [250, 500, 1000, 2000, 4000];

/// How long the server may stay silent (no headers, or no body bytes) before the connection counts as lost.
const IDLE_TIMEOUT: Duration = Duration::from_secs(20);

struct State {
    /// Generation counter for fetch threads; incremented on out-of-window seek jumps.
    run: u64,
    /// First up to `HEAD_BYTES` bytes of the stream, kept forever.
    head: Vec<u8>,
    /// Starting byte offset of `data` in the stream.
    start: u64,
    /// Buffered bytes covering `[start .. start + data.len()]`.
    data: VecDeque<u8>,
    /// Latest reader position (used for read-ahead pacing and eviction bounds).
    read_pos: u64,
    /// True while a reader is blocked waiting for more bytes.
    waiting: bool,
    /// True once byte-range chunked mode is active (known length + range support).
    chunked: bool,
    total: Option<u64>,
    done: bool,
    error: Option<String>,
}

impl State {
    fn write_pos(&self) -> u64 {
        self.start + self.data.len() as u64
    }

    /// Every byte the server said the song has is here.
    fn complete(&self) -> bool {
        self.total.is_some_and(|t| self.write_pos() >= t)
    }

    fn append(&mut self, slice: &[u8]) {
        let wp = self.write_pos();
        if wp < HEAD_BYTES as u64 && wp <= self.head.len() as u64 {
            let skip = (self.head.len() as u64 - wp) as usize;
            let need = (HEAD_BYTES - self.head.len()).min(slice.len().saturating_sub(skip));
            if need > 0 {
                self.head.extend_from_slice(&slice[skip..skip + need]);
            }
        }
        self.data.extend(slice);
        if self.chunked && self.data.len() > KEEP_BYTES {
            let excess = self.data.len() - KEEP_BYTES;
            // Never evict unread bytes at or past `read_pos`.
            let safe = self.read_pos.saturating_sub(self.start).min(excess as u64) as usize;
            if safe > 0 {
                self.data.drain(..safe);
                self.start += safe as u64;
            }
        }
    }
}

pub struct Shared {
    url: String,
    idle: Duration,
    state: Mutex<State>,
    ready: Condvar,
    pub cancel: AtomicBool,
    /// A newer seek is waiting: a read that would have to wait for the download fails instead, so that the seek gets its
    /// turn. Set and cleared together with the seek (`NativePlayer::seek`, `decode_track`).
    pub interrupt: AtomicBool,
}

impl Shared {
    fn new(url: &str, idle: Duration) -> Self {
        let clen = parse_clen(url);
        Shared {
            url: url.to_owned(),
            idle,
            state: Mutex::new(State {
                run: 1,
                head: Vec::new(),
                start: 0,
                data: VecDeque::new(),
                read_pos: 0,
                waiting: false,
                chunked: clen.is_some(),
                total: clen,
                done: false,
                error: None,
            }),
            ready: Condvar::new(),
            cancel: AtomicBool::new(false),
            interrupt: AtomicBool::new(false),
        }
    }

    /// Cancel the download and immediately wake any waiting reader or backoff sleep.
    pub fn cancel_now(&self) {
        let _s = self.state.lock().unwrap();
        self.cancel.store(true, Ordering::Release);
        self.ready.notify_all();
    }

    /// Interrupt a blocked read for a pending seek and wake immediately.
    pub fn interrupt_now(&self) {
        let _s = self.state.lock().unwrap();
        self.interrupt.store(true, Ordering::Release);
        self.ready.notify_all();
    }

    /// Total length in bytes if already known (non-blocking).
    pub fn known_len(&self) -> Option<u64> {
        self.state.lock().unwrap().total
    }

    fn over(&self, s: &State, run: u64) -> bool {
        s.run != run || self.cancel.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn held(&self) -> usize {
        self.state.lock().unwrap().data.len()
    }
}

/// Extract positive `clen=<bytes>` query parameter from a URL (e.g. YouTube/googlevideo URLs).
pub(crate) fn parse_clen(url: &str) -> Option<u64> {
    let query = url.split_once('?')?.1.split('#').next()?;
    for pair in query.split('&') {
        if let Some(val) = pair.strip_prefix("clen=") {
            let n = val.parse::<u64>().ok()?;
            return (n > 0).then_some(n);
        }
    }
    None
}

/// Parse `bytes <start>-<end>/<total>` → `(end, total)`.
fn range_end_and_total(range: &str) -> Option<(u64, Option<u64>)> {
    let (part, size) = range.trim().strip_prefix("bytes ")?.split_once('/')?;
    let end = part.split_once('-')?.1.parse::<u64>().ok()?;
    let total = if size == "*" { None } else { size.parse::<u64>().ok() };
    Some((end, total))
}

pub struct HttpSource {
    shared: Arc<Shared>,
    pos: u64,
    seekable: Arc<AtomicBool>,
}

impl HttpSource {
    pub fn open(url: &str, cancel_old: Option<&Arc<Shared>>) -> Self {
        if let Some(old) = cancel_old {
            old.cancel_now();
        }
        Self::start(Shared::new(url, IDLE_TIMEOUT))
    }

    fn start(shared: Shared) -> Self {
        let shared = Arc::new(shared);
        let run = shared.state.lock().unwrap().run;
        spawn_fetch(shared.clone(), run);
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
        while s.total.is_none() && !s.done && !self.shared.cancel.load(Ordering::Acquire) {
            s = self.shared.ready.wait_timeout(s, Duration::from_millis(20)).unwrap().0;
        }
        s.total
    }
}

fn spawn_fetch(shared: Arc<Shared>, run: u64) {
    std::thread::Builder::new()
        .name("tapedeck-fetch".into())
        .spawn(move || fetch(shared, run))
        .expect("spawn fetch thread");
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

fn fetch(shared: Arc<Shared>, run: u64) {
    let finish = |err: Option<String>| {
        let mut s = shared.state.lock().unwrap();
        if s.run == run {
            s.done = true;
            s.error = err;
            shared.ready.notify_all();
        }
    };
    let client = if shared.idle == IDLE_TIMEOUT {
        match shared_client() {
            Ok(c) => c,
            Err(e) => return finish(Some(e)),
        }
    } else {
        match reqwest::blocking::Client::builder()
            .timeout(shared.idle)
            .connect_timeout(Duration::from_secs(10))
            .build()
        {
            Ok(c) => c,
            Err(e) => return finish(Some(e.without_url().to_string())),
        }
    };
    let mut buf = vec![0u8; 64 * 1024];
    let mut retries_left = RESUME_WAITS_MS.len();
    let mut made_request = false;
    'outer: loop {
        let (pos, total, chunked) = {
            let mut s = shared.state.lock().unwrap();
            loop {
                if shared.over(&s, run) {
                    if s.run == run {
                        s.done = true;
                        s.error = None;
                        shared.ready.notify_all();
                    }
                    return;
                }
                if made_request && s.total.is_some_and(|t| s.write_pos() >= t) {
                    s.done = true;
                    s.error = None;
                    shared.ready.notify_all();
                    return;
                }
                let ahead_limit = if s.read_pos < EARLY_READ { AHEAD_EARLY } else { AHEAD_STEADY };
                let buffered = s.write_pos().saturating_sub(s.read_pos);
                if !s.chunked || buffered < ahead_limit {
                    break (s.write_pos(), s.total, s.chunked);
                }
                s = shared.ready.wait_timeout(s, Duration::from_millis(20)).unwrap().0;
            }
        };

        let use_range = pos > 0 || chunked;
        let mut req = client.get(&shared.url);
        if use_range {
            let header = match total {
                Some(t) if pos < t => {
                    let end = (pos + CHUNK_BYTES).min(t) - 1;
                    format!("bytes={pos}-{end}")
                }
                _ => format!("bytes={pos}-"),
            };
            req = req.header(reqwest::header::RANGE, header);
        }
        made_request = true;

        let lost = match req.send() {
            Err(e) => e.without_url().to_string(),
            // 4xx/5xx on the first request is a real answer (not found, signed out), not a network blip.
            Ok(r) if pos == 0 && !r.status().is_success() => {
                return finish(Some(format!("server said {}", r.status().as_u16())));
            }
            Ok(mut resp) => 'resp: {
                let code = resp.status().as_u16();
                let range_hdr = resp.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).map(str::to_owned);
                let accepts_ranges = resp
                    .headers()
                    .get(reqwest::header::ACCEPT_RANGES)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.to_ascii_lowercase().contains("bytes"));
                let (expected_end, chunk_cap): (Option<u64>, Option<u64>) = if pos > 0 {
                    match resume_verdict(code, range_hdr.as_deref(), pos, total) {
                        Resume::Stream => {
                            let parsed = range_hdr.as_deref().and_then(range_end_and_total);
                            if let Some((_, Some(sz))) = parsed {
                                let mut s = shared.state.lock().unwrap();
                                if s.run == run {
                                    s.total = Some(sz);
                                    shared.ready.notify_all();
                                }
                            }
                            (parsed.map(|(end, _)| end + 1), None)
                        }
                        Resume::Done => return finish(None),
                        Resume::Retry(why) => break 'resp why,
                        Resume::Fail(why) => return finish(Some(why)),
                    }
                } else if code == 206 {
                    let parsed = range_hdr.as_deref().and_then(range_end_and_total);
                    if !range_hdr.as_deref().is_some_and(|v| v.trim().starts_with("bytes 0-")) {
                        return finish(Some(format!(
                            "server could not resume (asked from byte 0, got {})",
                            range_hdr.as_deref().unwrap_or("no Content-Range")
                        )));
                    }
                    let mut s = shared.state.lock().unwrap();
                    if s.run != run {
                        return;
                    }
                    if let Some((_, Some(sz))) = parsed {
                        s.total = Some(sz);
                    } else if s.total.is_none() {
                        s.total = resp.content_length();
                    }
                    if s.total.is_some() {
                        s.chunked = true;
                    }
                    shared.ready.notify_all();
                    (parsed.map(|(end, _)| end + 1), None)
                } else {
                    // 200 OK at byte 0.
                    let cl = resp.content_length();
                    let mut s = shared.state.lock().unwrap();
                    if s.run != run {
                        return;
                    }
                    if cl.is_some() {
                        s.total = cl;
                    }
                    // If we asked for a byte range (via `clen=`) and got 200 OK, server ignores Range: fall back cleanly.
                    let can_chunk = !use_range && accepts_ranges && s.total.is_some();
                    s.chunked = can_chunk;
                    let cap = if can_chunk && s.total.is_some_and(|t| t > CHUNK_BYTES) { Some(CHUNK_BYTES) } else { None };
                    if !s.chunked && let Some(n) = s.total {
                        s.data.reserve((n as usize).min(KEEP_BYTES));
                    }
                    shared.ready.notify_all();
                    (None, cap)
                };

                let mut chunk_read = 0u64;
                loop {
                    {
                        let s = shared.state.lock().unwrap();
                        if shared.over(&s, run) {
                            return;
                        }
                    }
                    if chunk_cap.is_some_and(|cap| chunk_read >= cap) {
                        retries_left = RESUME_WAITS_MS.len();
                        continue 'outer;
                    }
                    let max_read = chunk_cap.map_or(buf.len(), |cap| buf.len().min((cap - chunk_read) as usize));
                    match resp.read(&mut buf[..max_read]) {
                        Ok(0) => {
                            let got_pos = pos + chunk_read;
                            if expected_end.is_some_and(|end| got_pos < end) {
                                break 'resp "connection closed early".to_owned();
                            }
                            let s = shared.state.lock().unwrap();
                            if shared.over(&s, run) {
                                return;
                            }
                            if expected_end.is_some() {
                                // This ranged chunk finished cleanly.
                                let done = s.complete();
                                drop(s);
                                if done {
                                    return finish(None);
                                }
                                retries_left = RESUME_WAITS_MS.len();
                                continue 'outer;
                            }
                            let short = s.total.is_some() && !s.complete();
                            drop(s);
                            if !short {
                                return finish(None);
                            }
                            break 'resp "connection closed early".to_owned();
                        }
                        Ok(n) => {
                            let mut s = shared.state.lock().unwrap();
                            if shared.over(&s, run) {
                                return;
                            }
                            s.append(&buf[..n]);
                            shared.ready.notify_all();
                            chunk_read += n as u64;
                            retries_left = RESUME_WAITS_MS.len(); // progress resets the budget
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => {
                            let got_pos = pos + chunk_read;
                            let s = shared.state.lock().unwrap();
                            if shared.over(&s, run) {
                                return;
                            }
                            if s.complete() {
                                drop(s);
                                return finish(None);
                            }
                            if expected_end.is_some_and(|end| got_pos >= end) {
                                drop(s);
                                retries_left = RESUME_WAITS_MS.len();
                                continue 'outer;
                            }
                            break 'resp format!("{}", e.kind());
                        }
                    }
                }
            }
        };

        // Exponential backoff (up to 5 tries), interruptible immediately on cancel or seek jump.
        let mut s = shared.state.lock().unwrap();
        if shared.over(&s, run) {
            return;
        }
        let wait_ms = if retries_left == 0 {
            if s.waiting || s.write_pos() <= s.read_pos {
                s.done = true;
                s.error = Some(format!("connection lost: {lost}"));
                shared.ready.notify_all();
                return;
            }
            // Buffered bytes are still playing: keep retrying calmly at max backoff until reader needs more.
            *RESUME_WAITS_MS.last().unwrap()
        } else {
            let w = RESUME_WAITS_MS[RESUME_WAITS_MS.len() - retries_left];
            retries_left -= 1;
            w
        };
        let until = Instant::now() + Duration::from_millis(wait_ms);
        while !shared.over(&s, run) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let slice = left.min(Duration::from_millis(20));
            s = shared.ready.wait_timeout(s, slice).unwrap().0;
        }
    }
}

impl Read for HttpSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut s = self.shared.state.lock().unwrap();
        loop {
            if self.shared.cancel.load(Ordering::Acquire) {
                // Not `ErrorKind::Interrupted`: that means "try again", which symphonia's packet read does without end.
                return Err(io::Error::other("cancelled"));
            }
            if out.is_empty() || s.total.is_some_and(|t| self.pos >= t) {
                s.waiting = false;
                return Ok(0);
            }
            // Fast path: permanently cached 64 KB head serves seeks back to the start with zero network I/O.
            if self.pos < s.head.len() as u64 {
                let start = self.pos as usize;
                let n = out.len().min(s.head.len() - start);
                out[..n].copy_from_slice(&s.head[start..start + n]);
                self.pos += n as u64;
                s.read_pos = self.pos;
                s.waiting = false;
                self.shared.ready.notify_all();
                return Ok(n);
            }
            // Active sliding window `[s.start .. s.write_pos()]`.
            let wp = s.write_pos();
            if self.pos >= s.start && self.pos < wp {
                let skip = (self.pos - s.start) as usize;
                let (a, b) = s.data.as_slices();
                let part = if skip < a.len() { &a[skip..] } else { &b[skip - a.len()..] };
                let n = out.len().min(part.len());
                out[..n].copy_from_slice(&part[..n]);
                self.pos += n as u64;
                s.read_pos = self.pos;
                s.waiting = false;
                self.shared.ready.notify_all();
                return Ok(n);
            }
            // Out-of-window jump on a chunked ranged stream: start a fresh fetch from `self.pos`
            // so even a stalled earlier connection never holds up a seek.
            if s.chunked && (self.pos < s.start || self.pos > wp + NEAR_SEEK) {
                s.run += 1;
                s.start = self.pos;
                s.data.clear();
                s.read_pos = self.pos;
                s.waiting = true;
                s.done = false;
                s.error = None;
                let run = s.run;
                self.shared.ready.notify_all();
                spawn_fetch(self.shared.clone(), run);
            } else if s.done {
                s.waiting = false;
                return match &s.error {
                    Some(e) => Err(io::Error::other(e.clone())),
                    None => Ok(0),
                };
            } else {
                s.read_pos = self.pos;
                s.waiting = true;
                self.shared.ready.notify_all();
            }
            if self.shared.interrupt.load(Ordering::Acquire) {
                s.waiting = false;
                return Err(io::Error::other("interrupted by a seek"));
            }
            s = self.shared.ready.wait_timeout(s, Duration::from_millis(20)).unwrap().0;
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

    type Step = Box<dyn FnOnce(TcpStream, Option<(usize, Option<usize>)>) + Send>;

    /// A local server that answers its n-th connection with `steps[n]`, then stops listening (so a further
    /// reconnect is refused). Returns the `Range: bytes=lo-hi` start each request asked for.
    fn scripted_server(steps: Vec<Step>) -> (String, std::thread::JoinHandle<Vec<Option<usize>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/s", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let mut ranges = Vec::new();
            for step in steps {
                let (c, _) = l.accept().unwrap();
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut range: Option<(usize, Option<usize>)> = None;
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        let (lo_s, hi_s) = v.trim().split_once('-').unwrap();
                        let lo = lo_s.parse::<usize>().unwrap();
                        let hi = if hi_s.is_empty() { None } else { Some(hi_s.parse::<usize>().unwrap()) };
                        range = Some((lo, hi));
                    }
                }
                ranges.push(range.map(|(lo, _)| lo));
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

    /// A correct answer to `Range: bytes=lo-hi` (or `bytes=lo-`).
    fn the_rest(body: Vec<u8>) -> Step {
        Box::new(move |mut c, range| {
            let (from, to_incl) = match range {
                Some((lo, Some(hi))) => (lo, hi.min(body.len() - 1)),
                Some((lo, None)) => (lo, body.len() - 1),
                None => (0, body.len() - 1),
            };
            let slice = &body[from..=to_incl];
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                slice.len(),
                from,
                to_incl,
                body.len()
            );
            c.write_all(head.as_bytes()).unwrap();
            c.write_all(slice).unwrap();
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
        let shared = Shared::new(url, idle);
        {
            let mut s = shared.state.lock().unwrap();
            s.head = body[..have.min(HEAD_BYTES)].to_vec();
            s.data = body[..have].iter().copied().collect();
            s.total = Some(body.len() as u64);
        }
        HttpSource::start(shared)
    }

    #[test]
    fn parse_clen_extracts_positive_query_param() {
        assert_eq!(parse_clen("https://example.test/videoplayback?mime=audio&clen=4194304&dur=240"), Some(4_194_304));
        assert_eq!(parse_clen("https://example.test/s?clen=12345#frag"), Some(12_345));
        assert_eq!(parse_clen("https://example.test/s?my_clen=12345"), None);
        assert_eq!(parse_clen("https://example.test/s?clen=0"), None);
        assert_eq!(parse_clen("https://example.test/s"), None);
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
        let (url, server) = scripted_server(vec![half_then_drop(body.clone()), status(502), the_rest(body.clone())]);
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
        let mut src = HttpSource::start(Shared::new(&url, Duration::from_millis(300)));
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
        let mut src = HttpSource::start(Shared::new(&url, Duration::from_millis(300)));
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
    fn chunked_1mb_fetches_resume_mid_chunk_keep_bounded_buffer_and_cache_64kb_head() {
        // 5.5 MB payload: exceeds the 4 MB bounded buffer so eviction and 64 KB head cache are both exercised.
        let total = 5 * 1024 * 1024 + 512 * 1024;
        let body: Vec<u8> = (0..total).map(|i: usize| ((i.wrapping_mul(131)) & 0xff) as u8).collect();
        let body_arc = Arc::new(body.clone());
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/stream?clen={total}", l.local_addr().unwrap());
        let ranges_log = Arc::new(Mutex::new(Vec::<(usize, usize)>::new()));
        let log_bg = ranges_log.clone();
        let dropped_once = Arc::new(AtomicBool::new(false));
        let drop_bg = dropped_once.clone();

        std::thread::spawn(move || {
            for conn in l.incoming().flatten() {
                let (mut c, data, log, drop_flag) = (conn, body_arc.clone(), log_bg.clone(), drop_bg.clone());
                std::thread::spawn(move || {
                    let mut r = BufReader::new(c.try_clone().unwrap());
                    let mut range = None;
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                            let (lo_s, hi_s) = v.trim().split_once('-').unwrap();
                            let lo = lo_s.parse::<usize>().unwrap();
                            let hi = if hi_s.is_empty() { data.len() - 1 } else { hi_s.parse::<usize>().unwrap().min(data.len() - 1) };
                            range = Some((lo, hi));
                        }
                    }
                    let Some((lo, hi)) = range else { return };
                    log.lock().unwrap().push((lo, hi));
                    let slice = &data[lo..=hi];
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {lo}-{hi}/{}\r\nConnection: close\r\n\r\n",
                        slice.len(),
                        data.len()
                    );
                    if c.write_all(head.as_bytes()).is_err() {
                        return;
                    }
                    // Inject a mid-chunk TCP drop halfway through the second 1 MB chunk.
                    if lo == CHUNK_BYTES as usize && !drop_flag.swap(true, Ordering::AcqRel) {
                        let _ = c.write_all(&slice[..300_000]);
                        return;
                    }
                    let _ = c.write_all(slice);
                });
            }
        });

        let mut src = HttpSource::open(&url, None);
        let mut got = Vec::with_capacity(total);
        let mut tmp = vec![0u8; 64 * 1024];
        loop {
            let n = src.read(&mut tmp).expect("chunked stream should survive mid-chunk drop");
            if n == 0 {
                break;
            }
            got.extend_from_slice(&tmp[..n]);
            assert!(
                src.shared().held() <= KEEP_BYTES + 64 * 1024,
                "bounded buffer exceeded 4 MB: held={}",
                src.shared().held()
            );
        }
        assert_eq!(got.len(), body.len());
        assert!(got == body, "reconstructed bytes must match byte-for-byte");

        let reqs_before_head = ranges_log.lock().unwrap().clone();
        // First request must be 1 MB chunk [0..1MB-1].
        assert_eq!(reqs_before_head[0], (0, CHUNK_BYTES as usize - 1));
        // Second request was dropped at +300_000, so third must resume at exact offset CHUNK_BYTES + 300_000.
        assert_eq!(reqs_before_head[1], (CHUNK_BYTES as usize, (2 * CHUNK_BYTES) as usize - 1));
        assert_eq!(reqs_before_head[2].0, CHUNK_BYTES as usize + 300_000);

        // Seeking back to byte 0..64 KB must hit the permanently cached `head` with ZERO extra HTTP requests!
        let count_before = reqs_before_head.len();
        src.seek(SeekFrom::Start(0)).unwrap();
        let mut head_again = vec![0u8; HEAD_BYTES];
        src.read_exact(&mut head_again).unwrap();
        assert!(head_again == body[..HEAD_BYTES]);
        assert_eq!(ranges_log.lock().unwrap().len(), count_before, "64 KB head cache should avoid re-fetching");
    }

    #[test]
    fn single_stream_fallback_when_ranges_and_length_absent() {
        let body = song();
        let fallback_step: Step = {
            let body = body.clone();
            Box::new(move |mut c, _| {
                // Unknown length, no Accept-Ranges: pure single-stream 200 OK.
                let head = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n";
                c.write_all(head.as_bytes()).unwrap();
                c.write_all(&body).unwrap();
            })
        };
        let (url, server) = scripted_server(vec![fallback_step]);
        let mut src = HttpSource::open(&url, None);
        let mut got = Vec::new();
        src.read_to_end(&mut got).expect("single-stream fallback must succeed");
        assert!(got == body);
        assert_eq!(server.join().unwrap(), vec![None]);
    }

    #[test]
    fn clen_falls_back_cleanly_when_server_ignores_range_with_200() {
        let body = song();
        let ignore_range: Step = {
            let body = body.clone();
            Box::new(move |mut c, _| {
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                c.write_all(head.as_bytes()).unwrap();
                c.write_all(&body).unwrap();
            })
        };
        let (base, server) = scripted_server(vec![ignore_range]);
        let url = format!("{base}?clen={}", body.len());
        let mut src = HttpSource::open(&url, None);
        let mut got = Vec::new();
        src.read_to_end(&mut got).expect("200 fallback on clen URL must succeed");
        assert!(got == body);
        assert_eq!(server.join().unwrap(), vec![Some(0)]);
    }

    #[test]
    fn cancel_during_backoff_or_stall_unblocks_under_100ms() {
        // Server accepts and stalls before sending any headers.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/stall", l.local_addr().unwrap());
        std::thread::spawn(move || {
            if let Ok((_c, _)) = l.accept() {
                std::thread::sleep(Duration::from_secs(10));
            }
        });
        let mut src = HttpSource::open(&url, None);
        let shared = src.shared().clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            let res = src.read(&mut buf);
            let _ = tx.send(res.is_err());
        });
        std::thread::sleep(Duration::from_millis(30));
        let t0 = Instant::now();
        shared.cancel_now();
        assert_eq!(rx.recv_timeout(Duration::from_millis(200)), Ok(true));
        assert!(t0.elapsed() < Duration::from_millis(100), "cancel took {:?}", t0.elapsed());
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
