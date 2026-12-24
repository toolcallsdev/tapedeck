//! Validated desktop handoffs and the playback clock shared with Backrooms.
use url::Url;

#[derive(Clone)]
pub enum DeepLink {
    Play { id: String, seconds: u32 },
    Pair { origin: String, code: String },
    Follow { origin: String, host: String, token: String },
    /// A jam or a playlist that came through the Backrooms, by its code there.
    Jam { code: String },
    Shared { code: String },
}

// iced can print messages in debug mode. Never expose the URL, pairing code or bearer.
impl std::fmt::Debug for DeepLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeepLink")
    }
}

pub fn video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

/// A code the Backrooms gives a jam (12 long) or a playlist (22).
pub fn shared_code(code: &str, len: usize) -> bool {
    code.len() == len && code.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

pub fn trusted_origin(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    let origin = url.origin().ascii_serialization();
    let local = cfg!(any(debug_assertions, test))
        && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        && matches!(url.scheme(), "http" | "https");
    ((raw == origin || raw == format!("{origin}/")) && (origin == "https://thebackrooms.app" || local)).then_some(origin)
}

/// The link a "Pair a phone" QR code holds: `tapedeck://pair-login?server=<address>&code=<code>`. The phone opens
/// it and claims the code at `server`; it never carries a session token or a password. The Mac ignores it.
pub fn pair_login_link(server: &str, code: &str) -> String {
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    format!("tapedeck://pair-login?server={}&code={}", enc(server.trim_end_matches('/')), enc(code))
}

impl DeepLink {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 4096 || raw.bytes().any(|c| c.is_ascii_control()) {
            return None;
        }
        let u = Url::parse(raw).ok()?;
        let action = u.host_str()?;
        if u.fragment().is_some() || raw.split('?').next()? != format!("tapedeck://{action}{}", u.path()) {
            return None;
        }
        let mut q = std::collections::HashMap::new();
        for (k, v) in u.query_pairs() {
            if q.insert(k, v.into_owned()).is_some() {
                return None;
            }
        }
        let link = match (action, u.path()) {
            ("play", path) => {
                let id = path.strip_prefix('/')?;
                if !video_id(id) {
                    return None;
                }
                let seconds = q.remove("t").map(|s| s.parse()).transpose().ok()?.unwrap_or(0);
                Self::Play { id: id.into(), seconds }
            }
            ("pair", "" | "/") => {
                let origin = trusted_origin(&q.remove("origin")?)?;
                let code = q.remove("code")?;
                if code.len() != 12 || !code.bytes().all(|c| c.is_ascii_alphanumeric()) {
                    return None;
                }
                Self::Pair { origin, code }
            }
            ("listen-along", "" | "/") => {
                let origin = trusted_origin(&q.remove("origin")?)?;
                let host = q.remove("host")?;
                let token = q.remove("token")?;
                if !(3..=20).contains(&host.len())
                    || !host.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
                    || token.is_empty()
                    || !token.bytes().all(|c| c.is_ascii_graphic())
                {
                    return None;
                }
                Self::Follow { origin, host, token }
            }
            ("jam", "" | "/") => Self::Jam { code: q.remove("code").filter(|c| shared_code(c, 12))? },
            ("shared", "" | "/") => Self::Shared { code: q.remove("code").filter(|c| shared_code(c, 22))? },
            _ => return None,
        };
        q.is_empty().then_some(link)
    }
}

use std::time::Duration;

#[derive(Debug, PartialEq)]
pub enum Change {
    Publish,
    Clear,
    None,
}

/// What stands for a book in a [`Publisher`], with its chapter: another one is something new to tell. It stays here, while a
/// song's id goes to the Backrooms.
pub fn book_key(id: &str, chapter: Option<&str>) -> String {
    format!("book {id} {}", chapter.unwrap_or_default())
}

#[derive(Default)]
pub struct Publisher {
    cleared: Option<String>,
    last: Option<(String, u64, bool, Duration)>,
}

impl Publisher {
    /// This is up already, just so. `rate`: seconds of it that go by in a second.
    pub fn is_up(&self, id: &str, position: u64, paused: bool, rate: f64, now: Duration) -> bool {
        let Some((last, pos, stopped, at)) = &self.last else { return false };
        let elapsed = now.saturating_sub(*at);
        let expected = pos.saturating_add(if *stopped { 0 } else { (elapsed.as_millis() as f64 * rate) as u64 });
        last == id && paused == *stopped && expected.abs_diff(position) <= 2000 && (paused || elapsed < Duration::from_secs(120))
    }

    pub fn observe(&mut self, id: &str, position: u64, paused: bool, rate: f64, private: Option<bool>, now: Duration) -> Change {
        let hidden = !(video_id(id) || id.starts_with("book ")) || private != Some(false);
        if !hidden && self.is_up(id, position, paused, rate, now) {
            return Change::None;
        }
        if hidden {
            if self.cleared.as_deref() == Some(id) {
                return Change::None;
            }
            self.last = None;
            self.cleared = Some(id.to_owned());
            return Change::Clear;
        }
        self.cleared = None;
        self.last = Some((id.to_owned(), position, paused, now));
        Change::Publish
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub item_id: String,
    pub server_now_ms: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub paused: bool,
}

impl Frame {
    /// positionMs is already advanced to serverNowMs. Anchor that instant at
    /// receipt on the monotonic clock, including any time spent loading audio.
    pub fn target(&self, elapsed: Duration) -> u64 {
        let delta = if self.paused { 0 } else { elapsed.as_millis() as u64 };
        self.position_ms.saturating_add(delta).min(self.duration_ms.unwrap_or(u64::MAX))
    }

    pub fn seek(&self, local_ms: u64, elapsed: Duration) -> Option<f64> {
        let target = self.target(elapsed);
        (target.abs_diff(local_ms) > 2500).then_some(target as f64 / 1000.)
    }
}

#[derive(Debug, Clone)]
pub enum FollowEvent {
    Activity(Frame),
    Ended,
}

#[derive(Default)]
pub struct FollowStream {
    buffer: Vec<u8>,
}

impl FollowStream {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<FollowEvent> {
        let mut events = Vec::new();
        for &byte in chunk {
            if byte == b'\r' {
                continue;
            }
            self.buffer.push(byte);
            if self.buffer.len() > 64 * 1024 {
                events.push(FollowEvent::Ended);
                break;
            }
            if self.buffer.ends_with(b"\n\n") {
                let mut event = "";
                let mut data = String::new();
                for line in std::str::from_utf8(&self.buffer).unwrap_or("").lines() {
                    if let Some(v) = line.strip_prefix("event:") {
                        event = v.trim();
                    }
                    if let Some(v) = line.strip_prefix("data:") {
                        data.push_str(v);
                        data.push('\n');
                    }
                }
                match event {
                    "activity" => match serde_json::from_str::<Frame>(&data) {
                        Ok(f) if video_id(&f.item_id) => events.push(FollowEvent::Activity(f)),
                        _ => events.push(FollowEvent::Ended),
                    },
                    "ended" => events.push(FollowEvent::Ended),
                    _ => (),
                }
                self.buffer.clear();
                if matches!(events.last(), Some(FollowEvent::Ended)) {
                    break;
                }
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_login_link_holds_the_server_and_code_only_and_the_mac_ignores_it() {
        let link = pair_login_link("http://192.168.1.20:4540/", "ABCD2345EFGH");
        assert_eq!(link, "tapedeck://pair-login?server=http%3A%2F%2F192.168.1.20%3A4540&code=ABCD2345EFGH");
        let u = Url::parse(&link).unwrap();
        let q: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
        assert_eq!((u.host_str(), q.len()), (Some("pair-login"), 2));
        assert_eq!(q["server"], "http://192.168.1.20:4540");
        assert!(DeepLink::parse(&link).is_none(), "the phone handles pair-login, the Mac doesn't");
        let odd = pair_login_link("https://mac.tail1234.ts.net", "A&B=C D");
        assert!(odd.ends_with("&code=A%26B%3DC+D"), "{odd}");
    }

    #[test]
    fn publish_only_transitions_and_playing_heartbeats_and_clear_on_unknown_privacy() {
        let mut state = Publisher::default();
        let mut step = |sec: u64, pos: u64, paused, private| state.observe("dQw4w9WgXcQ", pos, paused, 1., private, Duration::from_secs(sec));
        assert_eq!(step(0, 0, false, Some(false)), Change::Publish);
        assert_eq!(step(1, 3000, false, Some(false)), Change::None);
        assert_eq!(step(2, 4001, false, Some(false)), Change::Publish);
        assert_eq!(step(121, 123001, false, Some(false)), Change::None);
        assert_eq!(step(122, 124001, false, Some(false)), Change::Publish);
        assert_eq!(step(123, 125001, true, Some(false)), Change::Publish);
        assert_eq!(step(250, 125001, true, Some(false)), Change::None);
        assert_eq!(step(251, 125001, true, Some(true)), Change::Clear);
        assert_eq!(step(251, 125001, true, Some(true)), Change::None);
        assert_eq!(step(252, 125001, false, Some(false)), Change::Publish);
        assert_eq!(step(253, 126001, false, None), Change::Clear);
        assert_eq!(state.observe("M7lc1UVf-VE", 0, false, 1., Some(true), Duration::from_secs(254)), Change::Clear);
    }

    #[test]
    fn a_book_is_told_again_at_another_chapter_and_not_for_its_speed() {
        let mut state = Publisher::default();
        let (one, two) = (book_key("b1", Some("One")), book_key("b1", Some("Two")));
        let mut step = |sec: u64, id: &str, pos, rate| state.observe(id, pos, false, rate, Some(false), Duration::from_secs(sec));
        assert_eq!(step(0, &one, 0, 2.), Change::Publish);
        assert_eq!(step(60, &one, 120_000, 2.), Change::None);
        assert_eq!(step(61, &two, 122_000, 2.), Change::Publish);
        assert_eq!(step(100, &two, 200_000, 1.), Change::Publish, "the speed changed since");
        assert_eq!(step(101, "../b1", 0, 1.), Change::Clear);
    }

    #[test]
    fn fragmented_follow_stream_uses_elapsed_time_since_receipt_and_ends() {
        let mut sse = FollowStream::default();
        assert!(sse.push(b": ping\r\n\r\nevent: activity\r\ndata: {\"itemId\":\"dQw4w9WgXcQ\",").is_empty());
        let events = sse
            .push(b"\"serverNowMs\":12000,\"positionMs\":42000,\"durationMs\":120000,\"paused\":false}\r\n\r\nevent: ended\ndata: {}\n\n");
        let [FollowEvent::Activity(frame), FollowEvent::Ended] = &events[..] else { panic!() };
        assert_eq!(frame.target(Duration::from_secs(3)), 45000);
        assert_eq!(frame.target(Duration::from_secs(100)), 120000);
        assert_eq!(frame.seek(42500, Duration::from_secs(3)), None);
        assert_eq!(frame.seek(42499, Duration::from_secs(3)), Some(45.0));
        let mut paused = frame.clone();
        paused.paused = true;
        assert_eq!(paused.target(Duration::from_secs(3)), 42000);
        assert!(matches!(&sse.push(b"event: activity\ndata: {\"itemId\":\"../\"}\n\n")[..], [FollowEvent::Ended]));
    }

    #[test]
    fn links_accept_only_authorized_origins_and_one_valid_action() {
        assert!(matches!(DeepLink::parse("tapedeck://play/dQw4w9WgXcQ?t=42"), Some(DeepLink::Play { seconds: 42, .. })));
        let pair = "tapedeck://pair?code=aBc123xyz456&origin=https%3A%2F%2Fthebackrooms.app";
        assert!(matches!(DeepLink::parse(pair), Some(DeepLink::Pair { .. })));
        let follow = "tapedeck://listen-along?host=bob&origin=http://127.0.0.1:3000&token=synthetic";
        let link = DeepLink::parse(follow).unwrap();
        assert!(matches!(link, DeepLink::Follow { .. }));
        assert!(!format!("{link:?}").contains("synthetic"));
        assert!(matches!(DeepLink::parse("tapedeck://jam?code=K7QMZ2XH4PNA"), Some(DeepLink::Jam { code }) if code == "K7QMZ2XH4PNA"));
        assert!(matches!(DeepLink::parse("tapedeck://shared?code=abcdefghijk-lmnop_qrst"), Some(DeepLink::Shared { .. })));
        for bad in [
            pair.replace("pair?", "pair:9000?"),
            pair.replace("pair?", "pair/../?"),
            pair.replace("app", "app.example"),
            pair.replace("https", "http"),
            pair.replace("aBc123xyz456", "short"),
            format!("{pair}&code=bBc123xyz456"),
            follow.replace("bob", "%2F.."),
            follow.replace("127.0.0.1", "localhost.example"),
            follow.replace("127.0.0.1", "user@localhost"),
            follow.replace("synthetic", ""),
            "tapedeck://jam?code=K7QMZ2XH4PN".into(),
            "tapedeck://jam?code=K7QMZ2XH%2FPNA".into(),
            "tapedeck://jam?code=K7QMZ2XH4PNA&go=1".into(),
            "tapedeck://shared?code=K7QMZ2XH4PNA".into(),
            "tapedeck://play/..%2Fanything".into(),
            "tapedeck://play/dQw4w9WgXcQ?t=-1".into(),
            "tapedeck://play/dQw4w9WgXcQ?t=NaN".into(),
            "tapedeck://play/dQw4w9WgXcQ?t=1&t=2".into(),
        ] {
            assert!(DeepLink::parse(&bad).is_none());
        }
    }
}
