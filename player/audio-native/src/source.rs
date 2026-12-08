//! A `Read + Seek` view of an HTTP stream that downloads in the background.
//! Reads block only until the bytes they need have arrived, so playback starts
//! after the first chunk and seeking inside the downloaded part is instant.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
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

fn http_client() -> Result<&'static reqwest::blocking::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .timeout(None)
                .connect_timeout(Duration::from_secs(10))
                .build()
                .map_err(|e| e.without_url().to_string())
        })
        .as_ref()
        .map_err(|e| e.clone())
}

fn fetch(url: &str, shared: &Shared) {
    let finish = |err: Option<String>| {
        let mut s = shared.state.lock().unwrap();
        s.done = true;
        s.error = err;
        shared.ready.notify_all();
    };
    let client = match http_client() {
        Ok(c) => c,
        Err(e) => return finish(Some(e)),
    };
    let mut resp = match client.get(url).send() {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => return finish(Some(format!("server said {}", r.status().as_u16()))),
        Err(e) => return finish(Some(e.without_url().to_string())),
    };
    {
        let mut s = shared.state.lock().unwrap();
        s.total = resp.content_length();
        if let Some(n) = s.total {
            s.data.reserve_exact(n as usize);
        }
        shared.ready.notify_all();
    }
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if shared.cancel.load(Ordering::Relaxed) {
            return finish(None);
        }
        match resp.read(&mut buf) {
            Ok(0) => return finish(None),
            Ok(n) => {
                let mut s = shared.state.lock().unwrap();
                s.data.extend_from_slice(&buf[..n]);
                shared.ready.notify_all();
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return finish(Some(format!("connection lost: {}", e.kind()))),
        }
    }
}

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
