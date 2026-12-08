//! Cover art: fetched once through the server's `/api/cover` proxy at the size
//! it is drawn, decoded to RGBA off the UI thread, and kept in an LRU cache, so
//! scrolling a shelf never decodes a JPEG on the frame that draws it.
//!
//! At most [`MAX_IN_FLIGHT`] fetches run at once. Wanted covers wait in one
//! queue; covers on screen jump to its front, so what you look at loads first.

use iced::widget::image::Handle;
use lru::LruCache;
use std::collections::{HashSet, VecDeque};
use std::num::NonZeroUsize;

/// Concurrent cover requests (the server proxies each one to Google).
pub const MAX_IN_FLIGHT: usize = 6;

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
    /// Wanted and not yet requested, front first.
    pending: VecDeque<Key>,
    in_flight: HashSet<Key>,
    missing: HashSet<Key>,
}

impl Default for Covers {
    fn default() -> Self {
        // ~400 covers: at 2x 160 px each is ~400 KB, so this is ~160 MB worst case.
        Self {
            ready: LruCache::new(NonZeroUsize::new(400).unwrap()),
            pending: VecDeque::new(),
            in_flight: HashSet::new(),
            missing: HashSet::new(),
        }
    }
}

impl Covers {
    /// Look a cover up without changing LRU order (views are `&self`).
    pub fn get(&self, key: &Key) -> Slot {
        if let Some(h) = self.ready.peek(key) {
            Slot::Ready(h.clone())
        } else if self.missing.contains(key) {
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
            if self.ready.get(&k).is_some() || self.missing.contains(&k) || self.in_flight.contains(&k) {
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

    pub fn is_in_flight(&self, key: &Key) -> bool {
        self.in_flight.contains(key)
    }

    pub fn arrived(&mut self, key: Key, result: Result<Handle, String>) {
        self.in_flight.remove(&key);
        match result {
            Ok(h) => {
                self.ready.put(key, h);
            }
            Err(_) => {
                self.missing.insert(key);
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

pub async fn fetch(url: String) -> Result<Handle, String> {
    let bytes = fetch_bytes(&url).await?;
    decode(&bytes)
}

/// Fetch the 64 px cover and run the tint algorithm on it, all off the UI thread.
/// `Ok(None)` means a greyscale cover: use the fallback tint.
pub async fn fetch_tint(url: String) -> Result<Option<(iced::Color, iced::Color)>, String> {
    let bytes = fetch_bytes(&url).await?;
    let img = decode_rgba(&bytes)?;
    Ok(crate::tint::from_rgba(&img))
}

async fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    let cache_path = cover_cache_path(url);
    if let Some(p) = &cache_path
        && let Ok(bytes) = std::fs::read(p)
        && !bytes.is_empty()
        && bytes.len() <= MAX_BYTES
    {
        return Ok(bytes);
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
    // The caller decodes it next anyway, so it isn't decoded twice here.
    if let Some(p) = cache_path
        && image::guess_format(&bytes).is_ok_and(|f| matches!(f, image::ImageFormat::Jpeg | image::ImageFormat::Png))
        && let Some(dir) = p.parent()
        && std::fs::create_dir_all(dir).is_ok()
    {
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, &bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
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
        c.want([a, b], true);
        assert!(c.next_fetches().is_empty());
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

    #[test]
    fn visible_covers_jump_the_queue_in_order() {
        let mut c = Covers::default();
        let off: Vec<Key> = (0..10).map(|i| k(&format!("off{i}"))).collect();
        c.want(off.clone(), false);
        // Two on screen now, one of them already waiting at the back.
        c.want([k("on1"), off[9].clone()], true);
        let first = c.next_fetches();
        assert_eq!(first[..2], [k("on1"), off[9].clone()]);
        assert_eq!(first[2..], off[..4]);
        // The moved key is not fetched twice.
        let mut rest = Vec::new();
        for key in first {
            c.arrived(key, Err("x".into()));
            rest.extend(c.next_fetches());
        }
        assert_eq!(rest.iter().filter(|x| **x == off[9]).count(), 0);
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
}
