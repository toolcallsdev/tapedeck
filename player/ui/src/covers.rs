//! Cover art: fetched once through the server's `/api/cover` proxy at the size
//! it is drawn, decoded to RGBA off the UI thread, and kept in an LRU cache, so
//! scrolling a shelf never decodes a JPEG on the frame that draws it.
//!
//! At most [`MAX_IN_FLIGHT`] fetches run at once. Wanted covers wait in one
//! queue; covers on screen jump to its front, so what you look at loads first.

use iced::widget::image::Handle;
use lru::LruCache;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

/// Concurrent network cover requests (the server proxies each one to Google and caches hits in ~20 ms).
pub const MAX_IN_FLIGHT: usize = 12;
/// Standard in-memory cover LRU cache capacities (normal vs. low-memory mode).
pub const CAP_NORMAL: usize = 400;
pub const CAP_LOW_MEMORY: usize = 80;
pub const LARGE_CAP_NORMAL: usize = 40;
pub const LARGE_CAP_LOW_MEMORY: usize = 8;
/// How many disk-cached covers to decode in one background batch so reloads paint in 1-2 redraws
/// instead of one redraw per cover.
pub const DISK_BATCH: usize = 16;
/// A cover that failed is not asked for again before this: a page that scrolls past a dead link must not hammer it.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// Request sizes in physical pixels (2x the drawn size, rounded up to share cache entries).
/// Rows, the capsule and the pane (26 to 44 pt).
pub const PX_SMALL: u32 = 96;
/// Shelf covers (160 pt).
pub const PX_SHELF: u32 = 320;
/// Column (292 pt), full screen (416 pt) and the pane detail.
pub const PX_LARGE: u32 = 832;
/// What the tint algorithm samples.
pub const PX_TINT: u32 = 64;

/// Cache key: the cover's source URL and the pixel size requested.
pub type Key = (String, u32);

pub enum Slot {
    Ready(Handle),
    Loading,
    Missing,
}

pub struct Covers {
    ready: LruCache<Key, Handle>,
    /// Those at `PX_LARGE`, seven times the bytes of a shelf cover: counted apart, so a day of songs doesn't fill the
    /// memory with them. In a cell because drawing one counts as using it: the art of the page you left open stays.
    large: RefCell<LruCache<Key, Handle>>,
    /// Wanted and not yet requested, front first.
    pending: VecDeque<Key>,
    in_flight: HashSet<Key>,
    /// Disk-cached covers currently decoding in a background batch (do not occupy network slots).
    disk_in_flight: HashSet<Key>,
    /// Keys checked on disk and absent or corrupt while still uncached, so `take_cached` never
    /// re-stats them on every pump (or loops on corrupt files). Cleared when a network fetch settles.
    disk_skip: HashSet<Key>,
    /// Covers that could not be fetched, and when: the server or YouTube may only have been away for a moment.
    missing: HashMap<Key, Instant>,
}

impl Default for Covers {
    fn default() -> Self {
        // ~400 covers: at 2x 160 px each is ~400 KB, so this is ~160 MB worst case. A large one is ~2.8 MB: ~110 MB more.
        Self {
            ready: LruCache::new(NonZeroUsize::new(CAP_NORMAL).unwrap()),
            large: RefCell::new(LruCache::new(NonZeroUsize::new(LARGE_CAP_NORMAL).unwrap())),
            pending: VecDeque::new(),
            in_flight: HashSet::new(),
            disk_in_flight: HashSet::new(),
            disk_skip: HashSet::new(),
            missing: HashMap::new(),
        }
    }
}

impl Covers {
    /// Adjust in-memory cover LRU capacities for low-memory mode and immediately evict excess covers.
    pub fn set_low_memory(&mut self, low: bool) {
        let ready_cap = NonZeroUsize::new(if low { CAP_LOW_MEMORY } else { CAP_NORMAL }).unwrap();
        let large_cap = NonZeroUsize::new(if low { LARGE_CAP_LOW_MEMORY } else { LARGE_CAP_NORMAL }).unwrap();
        self.ready.resize(ready_cap);
        self.large.get_mut().resize(large_cap);
    }

    /// Number of standard-sized covers currently resident in memory.
    pub fn len(&self) -> usize {
        self.ready.len()
    }

    /// Number of large covers (`PX_LARGE`) currently resident in memory.
    pub fn large_len(&self) -> usize {
        self.large.borrow().len()
    }

    /// Current LRU capacity for standard-sized covers.
    pub fn cap(&self) -> usize {
        self.ready.cap().get()
    }

    /// Current LRU capacity for large covers (`PX_LARGE`).
    pub fn large_cap(&self) -> usize {
        self.large.borrow().cap().get()
    }

    /// Where a cover of this size is kept.
    fn kept(&mut self, key: &Key) -> &mut LruCache<Key, Handle> {
        if key.1 == PX_LARGE { self.large.get_mut() } else { &mut self.ready }
    }

    /// Look a cover up (views are `&self`). Only a large one moves in the LRU order.
    pub fn get(&self, key: &Key) -> Slot {
        let ready = if key.1 == PX_LARGE { self.large.borrow_mut().get(key).cloned() } else { self.ready.peek(key).cloned() };
        if let Some(h) = ready {
            Slot::Ready(h)
        } else if self.missing.contains_key(key) {
            Slot::Missing
        } else {
            Slot::Loading
        }
    }

    /// Queue keys for fetching. `visible` puts them in front of everything already
    /// waiting (in the given order); otherwise they wait behind it.
    pub fn want(&mut self, keys: impl IntoIterator<Item = Key>, visible: bool) {
        let mut front = Vec::new();
        for k in keys {
            if self.kept(&k).get(&k).is_some()
                || self.missing.get(&k).is_some_and(|at| at.elapsed() < RETRY_AFTER)
                || self.in_flight.contains(&k)
                || self.disk_in_flight.contains(&k)
            {
                continue;
            }
            if visible {
                if let Some(i) = self.pending.iter().position(|p| *p == k) {
                    self.pending.remove(i);
                }
                if !front.contains(&k) {
                    front.push(k);
                }
            } else if !self.pending.contains(&k) {
                self.pending.push_back(k);
            }
        }
        for k in front.into_iter().rev() {
            self.pending.push_front(k);
        }
    }

    /// The server is back after an outage: ask again for every cover that failed.
    pub fn retry(&mut self) {
        let lost: Vec<Key> = self.missing.drain().map(|(k, _)| k).collect();
        self.want(lost, false);
    }

    /// Pull up to [`DISK_BATCH`] pending keys whose bytes are already on disk, without consuming
    /// network [`MAX_IN_FLIGHT`] slots. The caller decodes the whole batch on a blocking worker and
    /// delivers it in one `CoversBatchLoaded` message.
    pub fn take_cached(&mut self, url_for: impl Fn(&Key) -> String) -> Vec<(Key, String)> {
        self.take_cached_with(url_for, is_cached_on_disk)
    }

    fn take_cached_with(
        &mut self,
        url_for: impl Fn(&Key) -> String,
        cached: impl Fn(&str) -> bool,
    ) -> Vec<(Key, String)> {
        let mut out = Vec::new();
        let mut remaining = VecDeque::with_capacity(self.pending.len());
        while let Some(k) = self.pending.pop_front() {
            if out.len() < DISK_BATCH && k.1 != PX_TINT && !self.disk_skip.contains(&k) {
                let url = url_for(&k);
                if cached(&url) {
                    self.disk_in_flight.insert(k.clone());
                    out.push((k, url));
                    continue;
                }
                self.disk_skip.insert(k.clone());
            }
            remaining.push_back(k);
        }
        self.pending = remaining;
        out
    }

    /// Keys to start fetching now, keeping at most [`MAX_IN_FLIGHT`] running.
    pub fn next_fetches(&mut self) -> Vec<Key> {
        let mut out = Vec::new();
        while self.in_flight.len() < MAX_IN_FLIGHT {
            let Some(k) = self.pending.pop_front() else { break };
            self.in_flight.insert(k.clone());
            out.push(k);
        }
        out
    }

    pub fn in_flight(&self) -> usize {
        self.in_flight.len()
    }

    /// A fetch whose result is not kept here (the tint sample) finished: free its slot.
    pub fn done(&mut self, key: &Key) {
        self.in_flight.remove(key);
    }

    #[cfg(test)]
    pub fn is_wanted(&self, key: &Key) -> bool {
        self.pending.contains(key) || self.in_flight.contains(key) || self.disk_in_flight.contains(key) || matches!(self.get(key), Slot::Ready(_))
    }

    pub fn is_in_flight(&self, key: &Key) -> bool {
        self.in_flight.contains(key)
    }

    pub fn arrived(&mut self, key: Key, result: Result<Handle, String>) {
        self.in_flight.remove(&key);
        self.disk_in_flight.remove(&key);
        self.disk_skip.remove(&key);
        match result {
            Ok(h) => {
                self.missing.remove(&key);
                self.kept(&key).put(key, h);
            }
            Err(_) => {
                self.missing.insert(key, Instant::now());
            }
        }
    }

    pub fn arrived_cached(&mut self, batch: Vec<(Key, Result<Handle, String>)>) {
        for (key, result) in batch {
            self.disk_in_flight.remove(&key);
            match result {
                Ok(h) => {
                    self.kept(&key).put(key, h);
                }
                Err(_) => {
                    // Corrupt or evicted cache file: mark disk-skipped so `take_cached` never loops
                    // on it, then fall back to a network fetch.
                    self.disk_skip.insert(key.clone());
                    if !self.in_flight.contains(&key) && !self.pending.contains(&key) {
                        self.pending.push_front(key);
                    }
                }
            }
        }
    }
}

/// Fetch and decode one cover. Runs on the async executor, never the UI thread.
/// A cover is at most 1280 px from the server; anything bigger is refused, not decoded.
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_SIDE: u32 = 2048;

fn http_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

fn cover_cache_path(url: &str) -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME")?;
    // Strip the auth token query parameter so the cache survives session token refreshes.
    let mut key = String::with_capacity(url.len());
    if let Some((base, q)) = url.split_once('?') {
        key.push_str(base);
        for part in q.split('&') {
            if !part.starts_with("t=") {
                key.push('&');
                key.push_str(part);
            }
        }
    } else {
        key.push_str(url);
    }
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    Some(std::path::PathBuf::from(home).join("Library/Caches/com.tapedeck.player/covers").join(format!("{h:016x}")))
}

fn unique_tmp_path(p: &std::path::Path) -> std::path::PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    p.with_extension(format!("tmp.{}.{n}", std::process::id()))
}

fn is_cached_on_disk(url: &str) -> bool {
    cover_cache_path(url).is_some_and(|p| p.is_file())
}

/// Read and decode a batch of already-cached covers off the Tokio async executor in one task.
/// Removes any corrupt/empty cache file so the network fallback writes a clean copy.
pub async fn load_cached_batch(items: Vec<(Key, String)>) -> Vec<(Key, Result<Handle, String>)> {
    let fallback: Vec<(Key, Result<Handle, String>)> =
        items.iter().map(|(k, _)| (k.clone(), Err("disk decode panicked".to_owned()))).collect();
    tokio::task::spawn_blocking(move || {
        items
            .into_iter()
            .map(|(k, url)| {
                let res = match cover_cache_path(&url) {
                    None => Err("no cache dir".to_owned()),
                    Some(p) => {
                        let decoded = std::fs::read(&p).map_err(|e| e.to_string()).and_then(|bytes| {
                            if bytes.is_empty() || bytes.len() > MAX_BYTES {
                                Err("bad cached cover".to_owned())
                            } else {
                                decode(&bytes)
                            }
                        });
                        if decoded.is_err() {
                            let _ = std::fs::remove_file(&p);
                        }
                        decoded
                    }
                };
                (k, res)
            })
            .collect()
    })
    .await
    .unwrap_or(fallback)
}

pub async fn fetch(url: String) -> Result<Handle, String> {
    let bytes = fetch_bytes(&url).await?;
    let res = tokio::task::spawn_blocking(move || decode(&bytes))
        .await
        .map_err(|e| e.to_string())?;
    if res.is_err()
        && let Some(p) = cover_cache_path(&url)
    {
        let _ = std::fs::remove_file(p);
    }
    res
}

/// Fetch the 64 px cover and run the tint algorithm on it, all off the UI thread.
/// `Ok(None)` means a greyscale cover: use the fallback tint.
pub async fn fetch_tint(url: String) -> Result<Option<(iced::Color, iced::Color)>, String> {
    let bytes = fetch_bytes(&url).await?;
    tokio::task::spawn_blocking(move || {
        let img = decode_rgba(&bytes)?;
        Ok(crate::tint::from_rgba(&img))
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    let cache_path = cover_cache_path(url);
    if let Some(p) = cache_path.clone()
        && let Ok(Ok(bytes)) = tokio::task::spawn_blocking(move || std::fs::read(&p)).await
    {
        if !bytes.is_empty()
            && bytes.len() <= MAX_BYTES
            && image::guess_format(&bytes).is_ok_and(|f| matches!(f, image::ImageFormat::Jpeg | image::ImageFormat::Png))
        {
            return Ok(bytes);
        }
        if let Some(bad) = cache_path.clone() {
            let _ = tokio::task::spawn_blocking(move || std::fs::remove_file(bad)).await;
        }
    }
    let mut resp = http_client().get(url).send().await.map_err(|e| e.without_url().to_string())?;
    if !resp.status().is_success() {
        return Err(format!("cover: {}", resp.status().as_u16()));
    }
    if resp.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
        return Err("cover too large".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.without_url().to_string())? {
        if bytes.len() + chunk.len() > MAX_BYTES {
            return Err("cover too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    // Only a JPEG/PNG (by its magic bytes) is kept: a captive portal's HTML page must not become the cover forever.
    // Persist off the async executor with a unique temp file so concurrent writes never collide.
    if let Some(p) = cache_path
        && image::guess_format(&bytes).is_ok_and(|f| matches!(f, image::ImageFormat::Jpeg | image::ImageFormat::Png))
    {
        let to_save = bytes.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(dir) = p.parent()
                && std::fs::create_dir_all(dir).is_ok()
            {
                let tmp = unique_tmp_path(&p);
                if std::fs::write(&tmp, &to_save).is_ok() {
                    let _ = std::fs::rename(&tmp, &p);
                }
            }
        });
    }
    Ok(bytes)
}

/// A JPEG or PNG decoded to RGBA (bundled art too: the desktop's first-run welcome wall).
pub fn decode(bytes: &[u8]) -> Result<Handle, String> {
    let img = decode_rgba(bytes)?;
    let (w, h) = img.dimensions();
    Ok(Handle::from_rgba(w, h, img.into_raw()))
}

fn decode_rgba(bytes: &[u8]) -> Result<image::RgbaImage, String> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(64 * 1024 * 1024);
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    reader.limits(limits);
    Ok(reader.decode().map_err(|e| e.to_string())?.into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(s: &str) -> Key {
        (s.into(), 64)
    }

    #[test]
    fn want_dedupes_and_respects_ready_and_missing() {
        let mut c = Covers::default();
        let (a, b) = (k("a"), k("b"));
        c.want([a.clone(), a.clone(), b.clone()], false);
        assert_eq!(c.next_fetches(), vec![a.clone(), b.clone()]);
        c.want([a.clone()], true); // already in flight
        assert!(c.next_fetches().is_empty());
        c.arrived(a.clone(), Ok(Handle::from_rgba(1, 1, vec![0u8; 4])));
        c.arrived(b.clone(), Err("404".into()));
        assert!(matches!(c.get(&a), Slot::Ready(_)));
        assert!(matches!(c.get(&b), Slot::Missing));
        c.want([a, b.clone()], true);
        assert!(c.next_fetches().is_empty());
        // Missing is not for ever: after a while it is asked for again, once.
        c.missing.insert(b.clone(), Instant::now() - RETRY_AFTER);
        c.want([b.clone(), b.clone()], true);
        assert_eq!(c.next_fetches(), vec![b.clone()]);
        c.arrived(b.clone(), Ok(Handle::from_rgba(1, 1, vec![0u8; 4])));
        assert!(matches!(c.get(&b), Slot::Ready(_)));
    }

    #[test]
    fn at_most_six_in_flight_and_each_arrival_frees_one_slot() {
        let mut c = Covers::default();
        let keys: Vec<Key> = (0..20).map(|i| k(&i.to_string())).collect();
        c.want(keys.clone(), false);
        assert_eq!(c.next_fetches(), keys[..MAX_IN_FLIGHT].to_vec());
        assert!(c.next_fetches().is_empty());
        assert_eq!(c.in_flight(), MAX_IN_FLIGHT);
        c.arrived(keys[0].clone(), Err("x".into()));
        assert_eq!(c.next_fetches(), vec![keys[MAX_IN_FLIGHT].clone()]);
        assert_eq!(c.in_flight(), MAX_IN_FLIGHT);
    }

    /// Every song played brings its cover at 832 px, 2.8 MB decoded. A day of them doesn't stay in memory, and what is on
    /// the screen all the time does.
    #[test]
    fn a_day_of_songs_does_not_fill_the_memory() {
        let mut c = Covers::default();
        let page: [Key; 2] = [("album".into(), PX_LARGE), ("shelf".into(), PX_SHELF)];
        for key in &page {
            c.arrived(key.clone(), Ok(Handle::from_rgba(1, 1, vec![0u8; 4])));
        }
        let Handle::Rgba { pixels, .. } = Handle::from_rgba(PX_LARGE, PX_LARGE, vec![0u8; (PX_LARGE * PX_LARGE * 4) as usize]) else {
            unreachable!("made from pixels")
        };
        let songs: Vec<Key> = (0..200).map(|i| (format!("song{i}"), PX_LARGE)).collect(); // about twelve hours
        for key in &songs {
            // The same pixels each time, not a copy: the test itself stays small.
            let cover = Ok(Handle::from_rgba(PX_LARGE, PX_LARGE, pixels.clone()));
            if key.0.ends_with('5') { c.arrived_cached(vec![(key.clone(), cover)]) } else { c.arrived(key.clone(), cover) }
            assert!(page.iter().all(|k| matches!(c.get(k), Slot::Ready(_))), "gone from the open page after {}", key.0);
        }
        let held = songs.iter().filter(|k| matches!(c.get(k), Slot::Ready(_))).count() * pixels.len();
        assert!(held < 160_000_000, "{} MB of large covers", held / 1_000_000);
        assert!(matches!(c.get(&songs[199]), Slot::Ready(_)), "the playing song has its cover");
    }

    #[test]
    fn visible_covers_jump_the_queue_in_order() {
        let mut c = Covers::default();
        let off: Vec<Key> = (0..20).map(|i| k(&format!("off{i}"))).collect();
        c.want(off.clone(), false);
        // Two on screen now, one of them already waiting at the back.
        c.want([k("on1"), off[19].clone()], true);
        let first = c.next_fetches();
        assert_eq!(first[..2], [k("on1"), off[19].clone()]);
        assert_eq!(first[2..], off[..MAX_IN_FLIGHT - 2]);
        // The moved key is not fetched twice.
        let mut rest = Vec::new();
        for key in first {
            c.arrived(key, Err("x".into()));
            rest.extend(c.next_fetches());
        }
        assert_eq!(rest.iter().filter(|x| **x == off[19]).count(), 0);
    }

    #[test]
    fn decodes_a_real_png() {
        // 1x1 red PNG.
        let png = [
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0, 0, 0,
            1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8,
            0xCF, 0xC0, 0xF0, 0x1F, 0, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0, 0, 0, 0, 0x49, 0x45, 0x4E,
            0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        assert!(decode(&png).is_ok());
        assert!(decode(b"not an image").is_err());
        // A PNG header claiming 100000x1 px is refused by the size limit, not decoded.
        let mut huge = png;
        huge[16..20].copy_from_slice(&100_000u32.to_be_bytes());
        assert!(decode(&huge).is_err());
    }

    #[test]
    fn corrupt_disk_cache_falls_back_to_network_without_spinning() {
        let mut c = Covers::default();
        let key = k("corrupt");
        c.want([key.clone()], true);
        // Simulate a failed disk batch: key must be marked disk-skipped and queued for network fetch.
        c.disk_in_flight.insert(key.clone());
        c.pending.clear();
        c.arrived_cached(vec![(key.clone(), Err("bad cached cover".into()))]);
        assert!(c.disk_skip.contains(&key));
        assert!(c.take_cached(|k| format!("http://x/{}", k.0)).is_empty(), "must not re-enter disk path");
        assert_eq!(c.next_fetches(), vec![key], "must fall back to network fetch");
    }

    #[test]
    fn disk_skip_clears_after_network_arrival_so_evicted_cover_reads_from_disk() {
        let mut c = Covers::default();
        let key: Key = ("cover-a".into(), PX_SHELF);
        let url_for = |k: &Key| format!("http://x/{}", k.0);

        // First request misses disk cache and records the key in `disk_skip`.
        c.want([key.clone()], true);
        assert!(c.take_cached_with(url_for, |_| false).is_empty());
        assert!(c.disk_skip.contains(&key));
        assert_eq!(c.next_fetches(), vec![key.clone()]);

        // Network fetch succeeds (and writes the bytes to disk), clearing `disk_skip`.
        c.arrived(key.clone(), Ok(Handle::from_rgba(1, 1, vec![0u8; 4])));
        assert!(!c.disk_skip.contains(&key));

        // Once evicted from the in-memory LRU, wanting it again must read from the disk cache.
        assert!(c.ready.pop(&key).is_some());
        c.want([key.clone()], true);
        assert_eq!(
            c.take_cached_with(url_for, |_| true),
            vec![(key.clone(), "http://x/cover-a".to_owned())],
            "evicted cover written to disk by an earlier fetch must load via disk batch"
        );

        // A corrupt disk decode still skips disk during the immediate fallback, then clears once
        // the replacement network fetch settles.
        c.arrived_cached(vec![(key.clone(), Err("bad cached cover".into()))]);
        assert!(c.disk_skip.contains(&key));
        assert!(c.take_cached_with(url_for, |_| true).is_empty(), "must not spin on corrupt disk file");
        assert_eq!(c.next_fetches(), vec![key.clone()]);
        c.arrived(key.clone(), Ok(Handle::from_rgba(1, 1, vec![0u8; 4])));
        assert!(!c.disk_skip.contains(&key));

        // Failed network fetch also drops the key from `disk_skip` (it lives in `missing` now).
        let miss: Key = ("cover-miss".into(), PX_SMALL);
        c.want([miss.clone()], true);
        assert!(c.take_cached_with(url_for, |_| false).is_empty());
        assert!(c.disk_skip.contains(&miss));
        assert_eq!(c.next_fetches(), vec![miss.clone()]);
        c.arrived(miss.clone(), Err("404".into()));
        assert!(!c.disk_skip.contains(&miss));
        assert!(matches!(c.get(&miss), Slot::Missing));
    }

    #[test]
    fn low_memory_lowers_cap_and_immediately_evicts_excess_covers() {
        let mut c = Covers::default();
        assert_eq!(c.cap(), CAP_NORMAL);
        assert_eq!(c.large_cap(), LARGE_CAP_NORMAL);

        let pixel = || Handle::from_rgba(1, 1, vec![0u8; 4]);
        for i in 0..150 {
            c.arrived((format!("shelf-{i}"), PX_SHELF), Ok(pixel()));
        }
        for i in 0..20 {
            c.arrived((format!("large-{i}"), PX_LARGE), Ok(pixel()));
        }
        assert_eq!(c.len(), 150);
        assert_eq!(c.large_len(), 20);

        // Switching to low-memory immediately shrinks capacity and evicts the oldest entries.
        c.set_low_memory(true);
        assert_eq!(c.cap(), CAP_LOW_MEMORY);
        assert_eq!(c.large_cap(), LARGE_CAP_LOW_MEMORY);
        assert_eq!(c.len(), CAP_LOW_MEMORY);
        assert_eq!(c.large_len(), LARGE_CAP_LOW_MEMORY);
        assert!(matches!(c.get(&("shelf-0".into(), PX_SHELF)), Slot::Loading), "oldest cover evicted");
        assert!(matches!(c.get(&("shelf-149".into(), PX_SHELF)), Slot::Ready(_)), "most recent cover kept");
        assert!(matches!(c.get(&("large-0".into(), PX_LARGE)), Slot::Loading), "oldest large cover evicted");
        assert!(matches!(c.get(&("large-19".into(), PX_LARGE)), Slot::Ready(_)), "most recent large cover kept");

        // Turning low-memory back off restores the standard cache caps without losing kept entries.
        c.set_low_memory(false);
        assert_eq!(c.cap(), CAP_NORMAL);
        assert_eq!(c.large_cap(), LARGE_CAP_NORMAL);
        assert_eq!(c.len(), CAP_LOW_MEMORY);
        assert_eq!(c.large_len(), LARGE_CAP_LOW_MEMORY);
    }
}
