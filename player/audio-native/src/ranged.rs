//! A long file (an audiobook, a podcast) over HTTP: only the part around the place being played is downloaded and
//! kept, a few MB at most. Songs use `source`, which keeps the whole file.
//!
//! Each jump starts a new download from exactly the byte asked for, on its own thread, so one that hangs on a bad
//! connection never holds up the next. The file is asked for in pieces: a paused book holds no connection open.

use crate::source::{RESUME_WAITS_MS, Resume, resume_verdict, shared_client};
use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use symphonia::core::io::MediaSource;

/// Kept behind the reader: going back 15 or 30 s needs no download.
const BEHIND: u64 = 768 * 1024;
/// Downloaded ahead of the reader: 2 minutes at 128 kbit/s.
const AHEAD: u64 = 2 * 1024 * 1024;
/// The first piece after a jump is small, as the next jump may come at once (a file's header, then its place).
const FIRST_PIECE: u64 = 256 * 1024;
const PIECE: u64 = 1024 * 1024;
/// A read this little past what is here waits for it; further is a jump.
const NEAR: u64 = 64 * 1024;

struct State {
    /// Counts the downloads. Only the newest one may add to `data`.
    run: u64,
    /// Where in the file `data` starts.
    start: u64,
    data: VecDeque<u8>,
    /// The next byte the reader needs.
    want: u64,
    /// The reader stands still until `want` arrives.
    waiting: bool,
    /// Download ahead. Not while the header is read: the jump to the place comes right after it.
    playing: bool,
    total: Option<u64>,
    error: Option<String>,
}

impl State {
    fn end(&self) -> u64 {
        self.start + self.data.len() as u64
    }
}

pub struct Shared {
    url: String,
    state: Mutex<State>,
    changed: Condvar,
    cancel: AtomicBool,
    /// The file is open and plays: a seek may break off a read (`interrupt`).
    opened: AtomicBool,
    interrupted: AtomicBool,
}

impl Shared {
    pub fn new(url: &str) -> Arc<Self> {
        Arc::new(Self {
            url: url.to_owned(),
            state: Mutex::new(State {
                run: 0,
                start: 0,
                data: VecDeque::new(),
                want: 0,
                waiting: false,
                playing: false,
                total: None,
                error: None,
            }),
            changed: Condvar::new(),
            cancel: AtomicBool::new(false),
            opened: AtomicBool::new(false),
            interrupted: AtomicBool::new(false),
        })
    }

    /// A view from the start of the file. One is read at a time.
    pub fn reader(self: &Arc<Self>) -> Reader {
        Reader { shared: self.clone(), pos: 0, seekable: Arc::new(AtomicBool::new(true)) }
    }

    pub fn total(&self) -> Option<u64> {
        self.state.lock().unwrap().total
    }

    #[cfg(test)]
    pub fn held(&self) -> usize {
        self.state.lock().unwrap().data.len()
    }

    pub fn cancel(&self) {
        // Under the lock, or a download about to wait would miss it.
        let _s = self.state.lock().unwrap();
        self.cancel.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }

    pub fn set_opened(&self) {
        self.opened.store(true, Ordering::Release);
    }

    /// A seek came in: the read for the old place ends with an error instead of waiting for the server.
    pub fn interrupt(&self) {
        if self.opened.load(Ordering::Acquire) {
            let _s = self.state.lock().unwrap();
            self.interrupted.store(true, Ordering::Release);
            self.changed.notify_all();
        }
    }

    pub fn interrupted(&self) -> bool {
        self.interrupted.load(Ordering::Acquire)
    }

    /// The seek is being done: reads wait again.
    pub fn go_on(&self) {
        self.interrupted.store(false, Ordering::Release);
    }

    fn over(&self, s: &State, run: u64) -> bool {
        s.run != run || self.cancel.load(Ordering::Relaxed)
    }

    /// Forget what is here and download from `from`.
    fn jump(self: &Arc<Self>, s: &mut State, from: u64) {
        s.run += 1;
        s.data.clear();
        s.start = from;
        s.error = None;
        self.changed.notify_all();
        let (me, run) = (self.clone(), s.run);
        std::thread::Builder::new()
            .name("tapedeck-fetch".into())
            .spawn(move || me.fill(run))
            .expect("spawn fetch thread");
    }

    /// Keep the reader supplied from where the last jump went, until the end of the file or the next jump.
    fn fill(&self, run: u64) {
        let fail = |why: String| {
            let mut s = self.state.lock().unwrap();
            if !self.over(&s, run) {
                s.error = Some(why);
                self.changed.notify_all();
            }
        };
        let client = match shared_client() {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        let mut piece = FIRST_PIECE;
        let mut retries_left = RESUME_WAITS_MS.len();
        loop {
            let (from, total) = {
                let mut s = self.state.lock().unwrap();
                loop {
                    if self.over(&s, run) || s.total.is_some_and(|t| s.end() >= t) {
                        return;
                    }
                    if s.end() < s.want + if s.playing { AHEAD } else { 1 } {
                        break (s.end(), s.total);
                    }
                    s = self.changed.wait(s).unwrap();
                }
            };
            let to = total.map_or(from + piece, |t| t.min(from + piece)) - 1;
            let answer = client.get(&self.url).header(reqwest::header::RANGE, format!("bytes={from}-{to}")).send();
            let lost = match answer {
                // Never put the URL in a message: it carries the token as `?t=`.
                Err(e) => e.without_url().to_string(),
                Ok(resp) => match self.take(run, from, total, resp) {
                    Took::All => {
                        piece = PIECE;
                        retries_left = RESUME_WAITS_MS.len();
                        continue;
                    }
                    Took::Over => return,
                    Took::Refused(why) => return fail(why),
                    Took::Lost(why) => why,
                },
            };
            let mut s = self.state.lock().unwrap();
            if s.end() > from {
                retries_left = RESUME_WAITS_MS.len(); // progress resets the budget
            }
            if retries_left == 0 {
                if s.waiting {
                    drop(s);
                    return fail(format!("connection lost: {lost}"));
                }
                // There is still audio to play: keep trying meanwhile.
                retries_left = 1;
            }
            let until = Instant::now() + Duration::from_millis(RESUME_WAITS_MS[RESUME_WAITS_MS.len() - retries_left]);
            retries_left -= 1;
            while !self.over(&s, run) {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                s = self.changed.wait_timeout(s, left).unwrap().0;
            }
        }
    }

    /// Add the server's answer to a request for the bytes from `from` on.
    fn take(&self, run: u64, from: u64, total: Option<u64>, mut resp: reqwest::blocking::Response) -> Took {
        let code = resp.status().as_u16();
        // A server that ignores Range sends the whole file: what comes before `from` is thrown away as it arrives.
        let whole = code == 200;
        let (mut at, until) = if whole {
            let len = resp.content_length();
            self.state.lock().unwrap().total = len;
            (0, len)
        } else if total.is_none() && !resp.status().is_success() {
            // The first answer is a real one (not found, signed out), not a network blip.
            return Took::Refused(format!("server said {code}"));
        } else {
            let range = resp.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok());
            match resume_verdict(code, range, from, total) {
                Resume::Stream => {}
                Resume::Done => return Took::All,
                Resume::Retry(why) => return Took::Lost(why),
                Resume::Fail(why) => return Took::Refused(why),
            }
            let Some((last, size)) = range.and_then(last_and_size) else {
                return Took::Refused("server did not say which part it sent".into());
            };
            self.state.lock().unwrap().total = Some(size);
            (from, Some(last + 1))
        };
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match resp.read(&mut buf) {
                Ok(0) if until.is_none() => {
                    self.state.lock().unwrap().total = Some(at.max(from));
                    self.changed.notify_all();
                    return Took::All;
                }
                Ok(0) if until.is_some_and(|u| at < u) => return Took::Lost("connection closed early".into()),
                Ok(0) => return Took::All,
                Ok(n) => {
                    let mut s = self.state.lock().unwrap();
                    if self.over(&s, run) {
                        return Took::Over;
                    }
                    let skip = from.saturating_sub(at).min(n as u64) as usize;
                    at += n as u64;
                    s.data.extend(&buf[skip..n]);
                    let old = s.want.saturating_sub(BEHIND).saturating_sub(s.start).min(s.data.len() as u64);
                    s.data.drain(..old as usize);
                    s.start += old;
                    self.changed.notify_all();
                    // A piece ends by itself; a whole file is held back here.
                    while whole && s.end() >= s.want + AHEAD + PIECE {
                        s = self.changed.wait(s).unwrap();
                        if self.over(&s, run) {
                            return Took::Over;
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // The connection broke after the last byte arrived: nothing is missing.
                Err(_) if until.is_some_and(|u| at >= u) => return Took::All,
                Err(e) => return Took::Lost(e.kind().to_string()),
            }
        }
    }
}

enum Took {
    /// Everything asked for is here.
    All,
    /// A newer download took over, or the book was closed.
    Over,
    Lost(String),
    Refused(String),
}

/// `bytes 100-299/300` → the last byte and the size of the file.
fn last_and_size(range: &str) -> Option<(u64, u64)> {
    let (part, size) = range.trim().strip_prefix("bytes ")?.split_once('/')?;
    Some((part.split_once('-')?.1.parse().ok()?, size.parse().ok()?))
}

pub struct Reader {
    shared: Arc<Shared>,
    pos: u64,
    seekable: Arc<AtomicBool>,
}

impl crate::View for Reader {
    fn again(&self) -> Self {
        self.shared.reader()
    }
    fn seekable_flag(&self) -> Arc<AtomicBool> {
        self.seekable.clone()
    }
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let sh = &self.shared;
        let mut s: MutexGuard<State> = sh.state.lock().unwrap();
        s.playing = sh.opened.load(Ordering::Acquire);
        loop {
            if sh.cancel.load(Ordering::Relaxed) || sh.interrupted() {
                return Err(io::Error::other("cancelled"));
            }
            if out.is_empty() || s.total.is_some_and(|t| self.pos >= t) {
                return Ok(0);
            }
            if (s.start..s.end()).contains(&self.pos) {
                let skip = (self.pos - s.start) as usize;
                let (a, b) = s.data.as_slices();
                let part = if skip < a.len() { &a[skip..] } else { &b[skip - a.len()..] };
                let n = out.len().min(part.len());
                out[..n].copy_from_slice(&part[..n]);
                self.pos += n as u64;
                s.want = self.pos;
                s.waiting = false;
                sh.changed.notify_all();
                return Ok(n);
            }
            s.want = self.pos;
            s.waiting = true;
            if s.run == 0 || self.pos < s.start || self.pos > s.end() + NEAR {
                sh.jump(&mut s, self.pos);
            } else if let Some(e) = &s.error {
                return Err(io::Error::other(e.clone()));
            } else {
                // The download may stand still with enough ahead of where the reader was.
                sh.changed.notify_all();
            }
            s = sh.changed.wait(s).unwrap();
        }
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = match to {
            SeekFrom::Start(n) => Some(n),
            // Saturating: symphonia skips an MP4 box that "runs to the end of the file" by nearly i64::MAX.
            SeekFrom::Current(d) if d > 0 => Some(self.pos.saturating_add_signed(d)),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => {
                self.shared.total().ok_or_else(|| io::Error::other("unknown length"))?.checked_add_signed(d)
            }
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?;
        Ok(self.pos)
    }
}

impl MediaSource for Reader {
    fn is_seekable(&self) -> bool {
        self.seekable.load(Ordering::Acquire)
    }
    fn byte_len(&self) -> Option<u64> {
        self.shared.total()
    }
}
