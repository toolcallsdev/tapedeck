//! Backrooms requests never carry the Tapedeck token. The Backrooms token goes to a Tapedeck server in one place
//! only, `share_request`, and only after `scope` allows that server.
//! A single writer orders activity updates and the final clear on shutdown.
use crate::nowplaying::Now;
use iced::{Element, Task, futures::SinkExt};
use reqwest::{blocking::Client as Http, redirect::Policy};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime},
};
use tapedeck_core::{
    Client, Track,
    backrooms::{Change, DeepLink, FollowEvent, FollowStream, Frame, Publisher, book_key, video_id},
};
use tapedeck_ui::{App, Message, Session, app::BackroomsProfile};

fn http_client() -> reqwest::Result<Http> {
    Http::builder().redirect(Policy::none()).timeout(Duration::from_secs(4)).build()
}

struct Snapshot {
    id: String,
    /// "book" or "podcast". A song has none.
    media: Option<&'static str>,
    title: String,
    artist: String,
    /// A song's album, a book's chapter.
    album: Option<String>,
    position: u64,
    duration: Option<u64>,
    rate: f64,
    paused: bool,
    at: Instant,
}

/// How long one answer about what the Backrooms take is good for. What plays is looked at every 10 seconds, so a switch turned
/// on or off there counts within a minute.
const ASK_AGAIN: Duration = Duration::from_secs(30);

/// What the Backrooms were told, and what they take.
#[derive(Default)]
struct Told {
    state: Publisher,
    /// The kinds that anyone there may see, and when that was asked: by the clock on the wall, the other one stands still while
    /// the computer sleeps.
    accepts: Option<(Vec<String>, SystemTime)>,
    /// Something of this app may be up there. A book that nobody may see takes that down, and never another device's song.
    up: bool,
}

impl Told {
    /// Every answer about what plays says what they take. One from before books says nothing.
    fn hear(&mut self, answer: reqwest::blocking::Response, asked: SystemTime) {
        if let Ok(v) = answer.json::<Value>()
            && let Some(kinds) = v["accepts"].as_array()
        {
            self.accepts = Some((kinds.iter().filter_map(|k| k.as_str().map(str::to_owned)).collect(), asked));
        }
    }

    fn accepted(&self, media: &str) -> Option<bool> {
        self.accepts.as_ref().map(|(kinds, _)| kinds.iter().any(|k| k == media))
    }

    /// Whether anyone in the Backrooms may see this kind right now. No answer, or a Backrooms from before books: no.
    fn takes(&mut self, http: &Http, cred: &Session, media: &str) -> reqwest::Result<bool> {
        let fresh = self.accepts.as_ref().is_some_and(|(_, at)| at.elapsed().is_ok_and(|age| age < ASK_AGAIN));
        if !fresh {
            let asked = SystemTime::now();
            self.accepts = Some((Vec::new(), asked)); // unless the answer says otherwise
            if let Ok(answer) = http.get(format!("{}/api/integrations/activity", cred.base)).bearer_auth(&cred.token).send() {
                if answer.status() == reqwest::StatusCode::UNAUTHORIZED {
                    answer.error_for_status()?;
                } else if answer.status().is_success() {
                    self.hear(answer, asked);
                }
            }
        }
        Ok(self.accepted(media) == Some(true))
    }
}

fn label(s: &str) -> Option<String> {
    let safe = s.trim().chars().filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
    let mut out = String::new();
    let mut left = 180;
    for c in safe {
        if c.len_utf16() > left {
            break;
        }
        left -= c.len_utf16();
        out.push(c);
    }
    (!out.is_empty()).then_some(out)
}

fn delete(http: &Http, cred: &Session, path: &str) -> reqwest::Result<()> {
    http.delete(format!("{}/api/integrations/{path}", cred.base)).bearer_auth(&cred.token).send()?.error_for_status()?;
    Ok(())
}

fn publish(
    http: &Http,
    cred: &Session,
    local: &Client,
    told: &mut Told,
    snap: &Snapshot,
    now: Duration,
    current: impl Fn() -> bool,
) -> reqwest::Result<()> {
    let title = label(&snap.title);
    // Rules hide music. A book is hidden while sharing is paused, which another app may have done, and that is all the server is asked.
    let (url, hidden) = match snap.media {
        None => (local.url("api/private/check", &[("video_id", &snap.id)]), "private"),
        Some(_) => (local.url("api/backrooms", &[]), "paused"),
    };
    let mut private = local.token().and_then(|token| {
        let response = http.get(url).bearer_auth(token).timeout(Duration::from_millis(1200)).send().ok()?;
        if !response.status().is_success() || title.is_none() {
            return None;
        }
        response.json::<Value>().ok()?[hidden].as_bool()
    });
    if let (Some(media), Some(false)) = (snap.media, private) {
        // Paused, one that is up stays, and one they did not take is not asked about until it plays on.
        let up = told.state.is_up(&snap.id, snap.position, snap.paused, snap.rate, now);
        let rests = snap.paused && (up || told.accepted(media) == Some(false));
        private = Some(!if rests { up } else { told.takes(http, cred, media)? });
    }
    if !current() {
        return Ok(());
    }
    match told.state.observe(&snap.id, snap.position, snap.paused, snap.rate, private, now) {
        Change::None => Ok(()),
        Change::Clear if snap.media.is_some() && !told.up => Ok(()),
        Change::Clear => {
            delete(http, cred, "activity")?;
            told.up = false;
            Ok(())
        }
        Change::Publish => {
            let elapsed = if snap.paused { 0 } else { (snap.at.elapsed().as_millis() as f64 * snap.rate) as u64 };
            let pos = (snap.position + elapsed).min(snap.duration.unwrap_or(i32::MAX as u64));
            let mut body = json!({"kind":"listening", "title":title,
                "subtitle":label(&snap.artist), "detail":snap.album.as_deref().and_then(label),
                "positionMs":pos, "durationMs":snap.duration, "paused":snap.paused});
            match snap.media {
                None => body["itemId"] = json!(snap.id),
                Some(media) => body["media"] = json!(media), // and nothing of its id, which is of a private library
            }
            told.up = true;
            let asked = SystemTime::now();
            let sent = http.put(format!("{}/api/integrations/activity", cred.base)).bearer_auth(&cred.token).json(&body).send();
            let answer = sent.and_then(|r| r.error_for_status()).inspect_err(|_| {
                if snap.media.is_some() {
                    told.accepts = Some((Vec::new(), asked)); // not sent again before they answer
                }
            })?;
            told.hear(answer, asked);
            if snap.media.is_some_and(|media| told.accepted(media) == Some(false)) {
                // Turned off meanwhile: they kept nothing of it, nor of what was up before.
                told.state = Publisher::default();
                told.up = false;
            }
            Ok(())
        }
    }
}

use crate::{
    Msg, dialog,
    session::{self, Connection},
};

// AppKit's terminate: can exit without unwinding the iced state. Use the same
// ordered writer for the final clear, even when the user quits from the Dock.
#[cfg(target_os = "macos")]
mod quit {
    use super::*;
    use std::sync::{Mutex, Once};

    type Endpoint = (mpsc::Sender<(u64, Option<Snapshot>)>, mpsc::Receiver<()>);
    static CURRENT: Mutex<Option<Endpoint>> = Mutex::new(None);
    static INSTALL: Once = Once::new();

    extern "C" fn clear() {
        if let Ok(mut slot) = CURRENT.lock()
            && let Some((tx, done)) = slot.take()
        {
            let _ = tx.send((0, None));
            let _ = done.recv_timeout(Duration::from_secs(5));
        }
    }

    pub(super) fn register(tx: mpsc::Sender<(u64, Option<Snapshot>)>) -> mpsc::Sender<()> {
        INSTALL.call_once(|| {
            // The callback has process lifetime, takes no arguments and never unwinds.
            unsafe {
                libc::atexit(clear);
            }
        });
        let (done, rx) = mpsc::channel();
        *CURRENT.lock().unwrap() = Some((tx, rx));
        done
    }
}

struct Writer {
    connection: Connection,
    local: Client,
    tx: mpsc::Sender<(u64, Option<Snapshot>)>,
    revision: Arc<AtomicU64>,
    /// The Backrooms answered that this link has ended, here or to the server.
    over: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    observed: Publisher,
    active: bool,
    checked: Option<Instant>,
    start: Instant,
}

impl Writer {
    fn new(connection: Connection, local: Client) -> Self {
        let cred = connection.credentials.clone();
        let client = local.clone();
        let (tx, rx) = mpsc::channel::<(u64, Option<Snapshot>)>();
        let revision = Arc::new(AtomicU64::new(0));
        let latest = revision.clone();
        let over = Arc::new(AtomicBool::new(false));
        let ended = over.clone();
        let start = Instant::now();
        #[cfg(target_os = "macos")]
        let done = quit::register(tx.clone());
        let handle = std::thread::spawn(move || {
            let Ok(http) = http_client() else { return };
            let mut told = Told::default();
            while let Ok((seq, snap)) = rx.recv() {
                if seq == 0 {
                    let _ = delete(&http, &cred, "activity");
                    #[cfg(target_os = "macos")]
                    let _ = done.send(());
                    break;
                }
                told.up |= snap.as_ref().is_some_and(|s| s.media.is_none());
                let current = || latest.load(Ordering::Acquire) == seq;
                if !current() {
                    continue;
                }
                let sent = if let Some(snap) = snap {
                    publish(&http, &cred, &client, &mut told, &snap, snap.at.duration_since(start), current)
                } else {
                    told.state = Publisher::default();
                    if told.up { delete(&http, &cred, "activity").map(|()| told.up = false) } else { Ok(()) }
                };
                if let Err(e) = sent {
                    told.state = Publisher::default();
                    if e.status() == Some(reqwest::StatusCode::UNAUTHORIZED) {
                        ended.store(true, Ordering::Release);
                    }
                }
            }
        });
        Self { connection, local, tx, revision, over, handle: Some(handle), observed: Publisher::default(), active: false, checked: None, start }
    }

    fn send(&self, snapshot: Option<Snapshot>) {
        let seq = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send((seq, snapshot));
    }

    fn sync(&mut self, now: &Now<'_>, following: bool) {
        let track = now.track.filter(|_| !following && !self.connection.paused);
        let media = track.and_then(|t| t.book.as_ref()).map(|b| b.media());
        let chapter = now.book.as_ref().filter(|_| media == Some("book")).and_then(|b| b.chapter.clone());
        let what = |t: &Track| match &t.book {
            Some(b) => Some(book_key(&b.id, chapter.as_deref())),
            None => t.video_id.clone().filter(|id| video_id(id)),
        };
        let Some((t, id)) = track.and_then(|t| Some((t, what(t)?))) else {
            if self.active {
                self.observed = Publisher::default();
                self.send(None);
                self.active = false;
            }
            return;
        };
        let at = Instant::now();
        let duration = now.duration.or_else(|| t.duration.map(f64::from)).map(millis).filter(|s| *s > 0);
        let position = millis(now.position).min(duration.unwrap_or(i32::MAX as u64));
        let (paused, rate) = (!now.playing, now.rate());
        // Local rules can also change on another client, and what the Backrooms take. Re-check without
        // republishing an unchanged public song.
        if self.observed.observe(&id, position, paused, rate, Some(false), at.duration_since(self.start)) == Change::None
            && self.checked.is_some_and(|last| last.elapsed() < Duration::from_secs(10))
        {
            return;
        }
        self.active = true;
        self.checked = Some(at);
        self.send(Some(Snapshot {
            id,
            media,
            title: t.title.clone(),
            artist: t.artist_line(),
            album: if media.is_some() { chapter } else { t.album.clone() },
            position,
            duration,
            rate,
            paused,
            at,
        }));
    }
}

fn millis(seconds: f64) -> u64 {
    (seconds * 1000.).round().clamp(0., i32::MAX as f64) as u64
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        let _ = self.tx.send((0, None));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

async fn pair(origin: String, code: String) -> Option<Connection> {
    let response = reqwest::Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?
        .post(format!("{origin}/api/integrations/pair"))
        .json(&json!({"code":code,"deviceLabel":"Desktop"}))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let data = response.json::<Value>().await.ok()?;
    let token = data["token"].as_str()?.to_owned();
    let username = data["username"].as_str()?.to_owned();
    if !token.starts_with("br_app_") || username.is_empty() {
        return None;
    }
    Some(Connection { credentials: Session { base: origin, token }, username, paused: false, server_share: None, account: None })
}

fn revoke(connection: Connection) -> Task<Msg> {
    Task::perform(
        async move {
            let cred = connection.credentials;
            let Ok(http) = reqwest::Client::builder().redirect(Policy::none()).timeout(Duration::from_secs(5)).build() else {
                return false;
            };
            http.delete(format!("{}/api/integrations/pair", cred.base))
                .bearer_auth(cred.token)
                .send()
                .await
                .is_ok_and(|r| r.status().is_success() || r.status().as_u16() == 401)
        },
        |ok| Msg::Backrooms(Event::Revoked(ok)),
    )
}

/// Take what plays off the Backrooms, then give the link back, which ends the right to do so. Off the UI thread: dropping
/// a writer waits for the Backrooms, seconds when it doesn't answer.
fn part(writer: Writer) -> Task<Msg> {
    let link = writer.connection.clone();
    crate::setup::blocking(move || drop(writer)).then(move |_| revoke(link.clone()))
}

/// The signed-in Tapedeck server keeps a copy of the link, so every device that plays through it (a
/// phone's web player through Listen Anywhere) shows in Backrooms too. `None` removes the copy. Best
/// effort: a server from before this answers 404, and only this Mac shares, as before.
async fn share_request(url: url::Url, local_token: String, connection: Option<Connection>) -> Option<u16> {
    let http = reqwest::Client::builder().redirect(Policy::none()).timeout(Duration::from_secs(5)).build().ok()?;
    let request = match connection {
        Some(c) => http.put(url).json(&json!({"base": c.credentials.base, "token": c.credentials.token,
            "username": c.username, "paused": c.paused})),
        None => http.delete(url),
    };
    Some(request.bearer_auth(local_token).send().await.ok()?.status().as_u16())
}

/// Which link this app has, without giving its token away. The server compares it with its copy: this one may have ended.
fn link_id(c: &Connection) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(&c.credentials.token))
}

/// Pause or resume the copy a server has, without handing it the token. 409: it has none. 405: it is from before 0.6.0.
/// `linked` (`link_id`): the app with that link says it. A server holds any other pause against the link this app sends at
/// its next start.
async fn pause_request(mut url: url::Url, local_token: String, linked: String, paused: bool) -> Option<u16> {
    url.query_pairs_mut().append_pair("linked", &linked);
    let http = reqwest::Client::builder().redirect(Policy::none()).timeout(Duration::from_secs(5)).build().ok()?;
    Some(http.patch(url).json(&json!({"paused": paused})).bearer_auth(local_token).send().await.ok()?.status().as_u16())
}

/// Does this server keep the link of whoever is signed in? It does so for its owner's account only (`/api/whoami`), and refuses
/// everybody else's. `None`: no answer.
async fn takes_link(url: url::Url, local_token: String) -> Option<bool> {
    let http = reqwest::Client::builder().redirect(Policy::none()).timeout(Duration::from_secs(5)).build().ok()?;
    let answer = http.get(url).bearer_auth(local_token).send().await.ok().filter(|r| r.status().as_u16() < 500)?;
    let who: Value = serde_json::from_slice(&answer.bytes().await.ok()?).unwrap_or_default();
    Some(who["account"].as_str().is_none_or(|account| account == "owner"))
}

/// Where the Backrooms link may go. Whoever runs the signed-in server can read the copy it keeps, and act as you
/// on Backrooms with it.
#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    /// This computer's own server: http://127.0.0.1 on the app's own port, held by the managed server (`local::own_server`).
    Own,
    /// Another server over HTTPS: ask the user first. The answer is kept.
    Ask(String),
    /// Plain HTTP to a home-network IP address (private IPv4, Tailscale's 100.64/10, IPv6 ULA): ask first, and say the
    /// connection isn't encrypted. The answer is kept, like HTTPS (owner decision, PR #48). Holds the address.
    AskPlain(String),
    /// A loopback server this check can't vouch for (another port, or another account's process): ask every time.
    /// Who holds a local port can change, so no answer is kept for it.
    AskEachTime(String),
    /// Plain HTTP to any other machine, a hostname included (anyone on the way could read the token), any other
    /// scheme, or a server that doesn't keep this account's (`takes_link`). Never sent.
    Refuse,
}

/// A home-network address: private IPv4, Tailscale and other CGNAT (100.64/10), IPv6 unique local (fc00::/7), and
/// those written as IPv4-mapped IPv6.
fn home_network(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => v4.is_private() || (v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64),
        IpAddr::V6(v6) => v6.segments()[0] & 0xfe00 == 0xfc00 || v6.to_ipv4_mapped().is_some_and(|v4| home_network(v4.into())),
    }
}

fn scope(server: &url::Url, own_port: u16, owner_ok: impl Fn(u16) -> bool) -> Scope {
    use std::net::{IpAddr, Ipv4Addr};
    let here = |ip: IpAddr| ip.is_loopback() || ip.is_unspecified();
    // Every name for this computer. Only the exact address the app's own server is reached at can be `Own`: the server
    // binds IPv4, and lsof can't see another account's listener on [::1] or 127.0.0.2.
    let local = match server.host() {
        Some(url::Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            name == "localhost" || name.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(ip)) => here(ip.into()),
        Some(url::Host::Ipv6(ip)) => here(ip.into()) || ip.to_ipv4_mapped().is_some_and(|v4| here(v4.into())),
        None => false,
    };
    let origin = || server.origin().ascii_serialization();
    match server.scheme() {
        "http"
            if server.host() == Some(url::Host::Ipv4(Ipv4Addr::LOCALHOST))
                && server.port_or_known_default() == Some(own_port)
                && owner_ok(own_port) =>
        {
            Scope::Own
        }
        "http" | "https" if local => Scope::AskEachTime(origin()),
        "https" => Scope::Ask(origin()),
        "http" => match server.host() {
            Some(url::Host::Ipv4(ip)) if home_network(ip.into()) => Scope::AskPlain(server.host_str().unwrap_or_default().into()),
            Some(url::Host::Ipv6(ip)) if home_network(ip.into()) => Scope::AskPlain(server.host_str().unwrap_or_default().into()),
            _ => Scope::Refuse,
        },
        _ => Scope::Refuse,
    }
}

/// What a queued link does once `scope` has an answer.
#[derive(Debug, PartialEq)]
enum Step {
    Put,
    /// Pause the server's copy (`pause_request`). Without one it could not hide this listener from the people on it, and
    /// would close the jam they opened to the Backrooms.
    Pause,
    /// Take the server's copy down. A DELETE carries no Backrooms token.
    Delete,
    Nothing,
    /// The Profile page asks `question`. `keep`: the answer is saved for this music account.
    Ask { question: String, keep: bool },
}

fn question(server: &str, plain: bool) -> String {
    let unencrypted = if plain { " This connection isn't encrypted, so share only on a network you trust." } else { "" };
    format!("Share your Backrooms link with {server}?{unencrypted} Its owner could see what you play and act as you on Backrooms.")
}

fn step(scope: Scope, c: &Connection) -> Step {
    match scope {
        Scope::Own => Step::Put,
        // A server the link is not sent to may still hold a copy an older app version sent: a pause takes that down.
        Scope::Refuse if c.paused => Step::Delete,
        Scope::Ask(_) | Scope::AskPlain(_) if c.paused && c.server_share == Some(false) => Step::Delete,
        // Pausing anywhere else never hands the token over again.
        _ if c.paused => Step::Pause,
        Scope::Refuse => Step::Nothing,
        Scope::Ask(_) | Scope::AskPlain(_) if c.server_share == Some(true) => Step::Put,
        Scope::Ask(_) | Scope::AskPlain(_) if c.server_share == Some(false) => Step::Nothing,
        Scope::Ask(origin) => Step::Ask { question: question(&origin, false), keep: true },
        Scope::AskPlain(address) => Step::Ask { question: question(&address, true), keep: true },
        Scope::AskEachTime(origin) => Step::Ask { question: question(&origin, false), keep: false },
    }
}

/// What `scope` uses; tests swap in their own.
#[derive(Clone, Copy)]
struct Gate {
    own_port: fn() -> u16,
    owner_ok: fn(u16) -> bool,
}

impl Default for Gate {
    #[cfg(not(test))]
    fn default() -> Self {
        use crate::local;
        Self { own_port: || local::port(&local::paths(&local::home())), owner_ok: local::own_server }
    }
    // Tests never run lsof: nothing is this computer's own server.
    #[cfg(test)]
    fn default() -> Self {
        Self { own_port: || 0, owner_ok: |_| false }
    }
}

/// How long a server that gave no answer is left alone before the queued link is handled again.
const AGAIN: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 10_000 });

fn later(seq: u64) -> Task<Msg> {
    crate::setup::blocking(|| std::thread::sleep(AGAIN)).map(move |_| Msg::Backrooms(Event::Again(seq)))
}

/// `scope` reads the port file and runs lsof (or reads /proc, or the TCP table): off the UI thread.
async fn scope_off_thread(server: url::Url, gate: Gate) -> Scope {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(scope(&server, (gate.own_port)(), gate.owner_ok));
    });
    rx.await.unwrap_or(Scope::Refuse)
}

/// The same music account: the same server and the same token. A token alone can match on two servers.
fn same_account(a: &Client, b: &Client) -> bool {
    a.url("", &[]) == b.url("", &[]) && a.token() == b.token()
}

/// Hand the server this link. 409: the Backrooms told it that the link has ended, noted in `over` (`Writer`).
async fn share(url: url::Url, local_token: String, link: Connection, over: Arc<AtomicBool>) -> Option<u16> {
    let said = share_request(url, local_token, Some(link)).await;
    if said == Some(409) {
        over.store(true, Ordering::Release);
    }
    said
}

/// Take this link off the server. By now it may hold that of another computer, which stays.
fn unshare(local: &Client, link: &Connection) -> Task<Msg> {
    let Some(token) = local.token().map(str::to_owned) else { return Task::none() };
    Task::future(share_request(local.url("api/backrooms", &[("linked", &link_id(link))]), token, None)).discard()
}

#[derive(Clone, Debug)]
pub enum Event {
    Paired(u64, Option<Connection>),
    /// Yes or No on the card (`Question`).
    Answer(bool),
    Revoked(bool),
    Follow(u64, FollowEvent, Instant),
    Loaded(u64, String, Option<Track>),
    /// Where the queued link `.0` may go.
    Scoped(u64, Scope),
    /// The server has heard of the queued link `.0`.
    Told(u64),
    /// The server gave no answer about the queued link `.0` a while ago.
    Again(u64),
}

fn follow_stream(origin: String, host: String, token: String, generation: u64) -> impl iced::futures::Stream<Item = Event> {
    iced::stream::channel(8, async move |mut output| {
        let run = async {
            let mut response = reqwest::Client::builder()
                .redirect(Policy::none())
                .connect_timeout(Duration::from_secs(8))
                .read_timeout(Duration::from_secs(60))
                .build()
                .ok()?
                .get(format!("{origin}/api/integrations/follow/{host}"))
                .bearer_auth(token)
                .header("Accept", "text/event-stream")
                .send()
                .await
                .ok()?;
            if !response.status().is_success() {
                return None;
            }
            let mut parser = FollowStream::default();
            while let Some(bytes) = response.chunk().await.ok()? {
                for event in parser.push(&bytes) {
                    if matches!(event, FollowEvent::Ended) {
                        return None;
                    }
                    output.send(Event::Follow(generation, event, Instant::now())).await.ok()?;
                }
            }
            Some(())
        };
        let _ = run.await;
        let _ = output.send(Event::Follow(generation, FollowEvent::Ended, Instant::now())).await;
    })
}

/// Asked on a card in the window: a system message box would open behind the browser on Windows, and a Linux desktop may
/// have no program to show one.
enum Question {
    /// A website may launch a pairing URL. Show the identity before sharing any listening history.
    Connect(Connection),
    /// Any website can open a jam's link, and joining shows its host who you are and plays their music. Holds its code.
    Jam(String),
}

#[derive(Default)]
pub struct Bridge {
    writer: Option<Writer>,
    restore: Option<fn(&Client) -> Option<(Connection, bool)>>,
    /// The link of a session that the server ended. It goes on when the same account signs in again.
    waiting: Option<Connection>,
    persist: bool,
    pending: Option<DeepLink>,
    generation: u64,
    intent: u64,
    stream: Option<iced::task::Handle>,
    frame: Option<(Frame, Instant)>,
    loading: Option<String>,
    play_at: u32,
    pair_seq: u64,
    /// The link to hand the server on the next sync (attach and Pause sharing happen outside a Task), with the
    /// server it was queued for: a sign-in change before the sync must not send it somewhere else.
    share: Option<(Client, Connection)>,
    /// That link was queued by Resume.
    resumed: bool,
    gate: Gate,
    /// The queued link until the server has heard of it, numbered so a newer one (or a disconnect) makes its answer stale.
    checking: Option<(u64, Client, Connection)>,
    check_seq: u64,
    /// The link waiting for the Profile page's answer, and whether that answer is kept.
    asking: Option<(Client, bool)>,
    /// The card that is up, and the account it was asked for.
    question: Option<(Client, Question)>,
}

impl Bridge {
    pub fn new(app: &mut App, persist: bool) -> Self {
        let mut bridge = Self { persist, restore: persist.then_some(session::load_connection), ..Self::default() };
        app.backrooms = Some(BackroomsProfile::default());
        bridge.restore_after_login(app);
        bridge
    }

    fn restore_after_login(&mut self, app: &mut App) {
        if app.client().token().is_some()
            && let Some(load) = self.restore.take()
            && let Some((connection, ours)) = load(app.client())
        {
            if ours { self.attach(app, connection) } else { self.waiting = Some(connection) }
        }
    }

    /// Once the server has said who is signed in, that is saved with the link: a waiting one goes on when it is the same account.
    fn settle_account(&mut self, app: &mut App) {
        let unnamed = self.writer.as_ref().is_some_and(|w| w.connection.account.is_none());
        if !unnamed && self.waiting.is_none() {
            return;
        }
        let Some(who) = app.account_id().and_then(|id| session::person(app.client(), id)) else { return };
        if let Some(link) = self.waiting.take_if(|c| c.account.as_ref() == Some(&who)) {
            self.attach(app, link);
        } else if !unnamed {
            return;
        }
        if let Some(writer) = &mut self.writer {
            writer.connection.account = Some(who);
            if self.persist {
                session::save_connection(&writer.local, Some(&writer.connection));
            }
        }
    }

    fn attach(&mut self, app: &mut App, c: Connection) {
        self.waiting = None;
        app.backrooms = Some(BackroomsProfile { username: Some(c.username.clone()), paused: c.paused, ..Default::default() });
        self.share = Some((app.client().clone(), c.clone()));
        self.resumed = false;
        self.asking = None;
        self.writer = Some(Writer::new(c, app.client().clone()));
    }

    fn detach(&mut self, app: &mut App) {
        self.generation += 1;
        self.intent = app.playback_intent;
        self.stream = None;
        self.frame = None;
        self.loading = None;
        app.following = None;
    }

    pub fn enqueue(&mut self, link: DeepLink) {
        self.pending = Some(link);
    }

    pub fn controls(&mut self, app: &mut App, message: Message) -> Task<Msg> {
        let Some(profile) = &mut app.backrooms else { return Task::none() };
        match message {
            Message::ConnectBackrooms if !profile.pairing => {
                let code = std::mem::take(&mut profile.code);
                if code.is_empty() {
                    let _ = crate::open_browser("https://thebackrooms.app");
                } else if code.len() == 12 && code.bytes().all(|c| c.is_ascii_alphanumeric()) {
                    self.enqueue(DeepLink::Pair { origin: "https://thebackrooms.app".into(), code });
                } else {
                    return notice(app, "Enter the 12-character code from Backrooms.");
                }
            }
            Message::PauseSharing => {
                if let Some(writer) = &mut self.writer {
                    let c = &mut writer.connection;
                    c.paused = !c.paused;
                    profile.paused = c.paused;
                    profile.asking = None;
                    self.asking = None;
                    self.share = Some((writer.local.clone(), c.clone()));
                    self.resumed = !c.paused;
                    if self.persist && !session::save_connection(&writer.local, Some(c)) {
                        return self.disconnect(app);
                    }
                }
            }
            Message::DisconnectBackrooms => return self.disconnect(app),
            Message::ShareWithServer(answer) => {
                profile.asking = None;
                let Some((server, keep)) = self.asking.take() else { return Task::none() };
                let Some(writer) = self.writer.as_mut().filter(|w| same_account(&w.local, &server)) else {
                    return Task::none();
                };
                if keep {
                    writer.connection.server_share = Some(answer);
                    if self.persist {
                        session::save_connection(&writer.local, Some(&writer.connection));
                    }
                }
                if answer && let Some(token) = server.token().map(str::to_owned) {
                    let url = server.url("api/backrooms", &[]);
                    let (seq, said) = (self.check_seq, share(url, token, writer.connection.clone(), writer.over.clone()));
                    return Task::future(said).map(move |_| Msg::Backrooms(Event::Told(seq)));
                }
            }
            _ => (),
        }
        Task::none()
    }

    fn disconnect(&mut self, app: &mut App) -> Task<Msg> {
        let unanswered = self.answer(app, false);
        self.restore = None;
        self.pair_seq += 1;
        app.backrooms = Some(BackroomsProfile::default());
        self.share = None;
        self.checking = None;
        self.asking = None;
        if let Some(writer) = self.writer.take() {
            if self.persist {
                session::save_connection(app.client(), None);
            }
            // The server the link was shared with: after a sign-in change app.client() is someone else's.
            let unshare = unshare(&writer.local, &writer.connection);
            return Task::batch([unanswered, part(writer), unshare]);
        }
        unanswered
    }

    /// The link was ended in the Backrooms or in the web page, or another computer connected since.
    fn ended(&mut self, app: &mut App) -> Task<Msg> {
        let Some(writer) = self.writer.take() else { return Task::none() };
        self.asking = None;
        if self.persist {
            session::save_connection(&writer.local, None);
        }
        if let Some(p) = &mut app.backrooms {
            (p.username, p.paused, p.asking) = (None, false, None); // a new link that is pairing goes on
        }
        let stopped = crate::setup::blocking(move || drop(writer)).discard();
        Task::batch([stopped, notice(app, "Backrooms disconnected this computer. Connect again in Settings.")])
    }

    pub fn sync(&mut self, app: &mut App, ready: bool, rules_changed: bool) -> Task<Msg> {
        if self.intent != app.playback_intent || (self.stream.is_some() && app.following.is_none()) {
            self.detach(app);
        }
        let account = self.writer.as_ref().map(|w| &w.local).or(self.question.as_ref().map(|(asked, _)| asked));
        if account.is_some_and(|a| !same_account(a, app.client())) {
            let Some(writer) = self.writer.take_if(|_| app.session_ended.is_some()) else { return self.disconnect(app) };
            // Nobody pressed Sign out, and every device of the account uses this link: it waits, and is not given back.
            let mut link = writer.connection.clone();
            link.account = app.session_ended.as_deref().and_then(|id| session::person(&writer.local, id)).or(link.account);
            self.waiting = Some(link);
            let rest = self.disconnect(app); // what belongs to the session alone, such as a question that is up
            return Task::batch([rest, crate::setup::blocking(move || drop(writer)).discard()]);
        }
        if app.client().token().is_none() && app.backrooms.as_ref().is_some_and(|p| p.pairing) {
            return self.disconnect(app);
        }
        // A pause goes out first: the server shares what the phone plays, through the link that took the place of this one too.
        let on_its_way = self.share.is_some() || self.checking.is_some();
        if !on_its_way && self.writer.as_ref().is_some_and(|w| w.over.load(Ordering::Acquire)) {
            return self.ended(app);
        }
        self.restore_after_login(app);
        self.settle_account(app);
        if rules_changed && let Some(writer) = &mut self.writer {
            writer.checked = None;
        }
        let check = self.share.take().map_or_else(Task::none, |(server, c)| self.check(server, c));
        Task::batch([check, self.open_link(app, ready)])
    }

    /// Find out off the UI thread where the queued link may go; `Event::Scoped` acts on it.
    fn check(&mut self, server: Client, c: Connection) -> Task<Msg> {
        self.check_seq += 1;
        let (seq, gate) = (self.check_seq, self.gate);
        let url = server.url("", &[]);
        let takes = takes_link(server.url("api/whoami", &[]), server.token().unwrap_or_default().to_owned());
        self.checking = Some((seq, server, c));
        Task::future(async move { Some(if takes.await? { scope_off_thread(url, gate).await } else { Scope::Refuse }) })
            .then(move |scope| scope.map_or_else(|| later(seq), |scope| Task::done(Msg::Backrooms(Event::Scoped(seq, scope)))))
    }

    fn scoped(&mut self, app: &mut App, seq: u64, scope: Scope) -> Task<Msg> {
        if !self.checking.as_ref().is_some_and(|(at, ..)| *at == seq) {
            return Task::none();
        }
        let Some((_, server, c)) = self.checking.take() else { return Task::none() };
        let Some(writer) = self.writer.as_ref().filter(|w| same_account(&w.local, &server)) else { return Task::none() };
        let over = writer.over.clone();
        let Some(token) = server.token().map(str::to_owned) else { return Task::none() };
        let url = server.url("api/backrooms", &[]);
        let linked = link_id(&c);
        let resumed = std::mem::take(&mut self.resumed);
        match step(scope.clone(), &c) {
            // The copy the server kept through the pause goes on, without the token and without a question. Only when it has
            // none does this link take the way of a new one.
            Step::Put | Step::Ask { .. } if resumed && scope != Scope::Own => {
                self.checking = Some((seq, server, c));
                Task::future(async move {
                    let goes_on = matches!(pause_request(url, token, linked, false).await, Some(200..=299));
                    Msg::Backrooms(if goes_on { Event::Told(seq) } else { Event::Scoped(seq, scope) })
                })
            }
            // The server shares what the phone plays until it has heard of the pause: said again while it gives no answer.
            way @ (Step::Put | Step::Pause | Step::Delete) => {
                self.checking = Some((seq, server, c.clone()));
                Task::future(async move {
                    if way == Step::Put {
                        return share(url, token, c, over).await;
                    }
                    let mut said = if way == Step::Pause { pause_request(url.clone(), token.clone(), linked, true).await } else { Some(405) };
                    if said == Some(405) {
                        said = share_request(url, token, None).await;
                    }
                    said
                })
                .then(move |said| if said.is_some_and(|s| s < 500) { Task::done(Msg::Backrooms(Event::Told(seq))) } else { later(seq) })
            }
            Step::Nothing => Task::none(),
            Step::Ask { question, keep } => {
                self.asking = Some((server, keep));
                if let Some(profile) = &mut app.backrooms {
                    profile.asking = Some(question);
                }
                notice(app, "Backrooms: choose in Settings whether this server may keep your link.")
            }
        }
    }

    fn open_link(&mut self, app: &mut App, ready: bool) -> Task<Msg> {
        if !ready || !app.ready_for_handoff() {
            return Task::none();
        }
        // One question at a time. While a new link pairs, its question is on the way.
        let pairing = app.backrooms.as_ref().is_some_and(|p| p.pairing);
        if self.question.is_some() || (pairing && matches!(self.pending, Some(DeepLink::Jam { .. }))) {
            return Task::none();
        }
        let Some(link) = self.pending.take() else { return Task::none() };
        if app.in_jam() && matches!(link, DeepLink::Play { .. } | DeepLink::Follow { .. }) {
            return notice(app, "Leave the jam first.");
        }
        match link {
            DeepLink::Pair { origin, code } => {
                if app.backrooms.as_ref().is_some_and(|p| p.pairing) {
                    return Task::none();
                }
                if let Some(p) = &mut app.backrooms {
                    p.pairing = true;
                }
                self.pair_seq += 1;
                let seq = self.pair_seq;
                Task::perform(pair(origin, code), move |c| Msg::Backrooms(Event::Paired(seq, c)))
            }
            DeepLink::Play { id, seconds } => {
                self.detach(app);
                self.play_at = seconds;
                self.lookup(app, id)
            }
            DeepLink::Follow { origin, host, token } => {
                self.detach(app);
                app.following = Some(host.clone());
                let (task, handle) = Task::run(follow_stream(origin, host, token, self.generation), Msg::Backrooms).abortable();
                self.stream = Some(handle.abort_on_drop());
                task
            }
            DeepLink::Jam { code } => {
                self.question = Some((app.client().clone(), Question::Jam(code)));
                Task::none()
            }
            // As if its link was pasted: `br-` says that it came through the Backrooms.
            DeepLink::Shared { code } => app.update(Message::TopSearch(format!("#/shared/br-{code}"))).map(Msg::App),
        }
    }

    pub fn publish(&mut self, now: &Now<'_>, following: bool) {
        if let Some(writer) = &mut self.writer {
            writer.sync(now, following);
        }
    }

    fn lookup(&mut self, app: &App, id: String) -> Task<Msg> {
        if self.loading.as_ref() == Some(&id) {
            return Task::none();
        }
        self.loading = Some(id.clone());
        let client = app.client().clone();
        let generation = self.generation;
        Task::perform(
            async move {
                let track = client.track(&id).await.ok().filter(|t| t.video_id.as_ref() == Some(&id));
                Event::Loaded(generation, id, track)
            },
            Msg::Backrooms,
        )
    }

    pub fn update(&mut self, app: &mut App, event: Event) -> Task<Msg> {
        match event {
            Event::Paired(seq, result) => {
                if seq != self.pair_seq {
                    return result.map_or_else(Task::none, revoke);
                }
                if let Some(p) = &mut app.backrooms {
                    p.pairing = false;
                }
                let Some(c) = result else {
                    return notice(app, "Could not connect. Get a fresh Backrooms code.");
                };
                self.question = Some((app.client().clone(), Question::Connect(c)));
                Task::none()
            }
            Event::Answer(yes) => self.answer(app, yes),
            Event::Scoped(seq, scope) => self.scoped(app, seq, scope),
            // Unless a newer press is queued or on its way: a late pause must not undo a Resume.
            Event::Again(seq) if seq == self.check_seq && self.share.is_none() => {
                self.share = self.writer.as_ref().map(|w| (w.local.clone(), w.connection.clone()));
                Task::none()
            }
            Event::Told(seq) => {
                self.checking.take_if(|(at, ..)| *at == seq);
                Task::none()
            }
            Event::Revoked(false) => notice(app, "Sharing stopped. Check Connected Apps in Backrooms to finish disconnecting."),
            Event::Follow(seq, event, received) if seq == self.generation && self.stream.is_some() => {
                let FollowEvent::Activity(frame) = event else {
                    self.detach(app);
                    return notice(app, "Listen Along ended.");
                };
                if self.frame.as_ref().is_some_and(|(old, _)| old.server_now_ms > frame.server_now_ms) {
                    return Task::none();
                }
                let id = frame.item_id.clone();
                let playing = app.current_track().and_then(|t| t.video_id.as_ref());
                let current = playing == Some(&id);
                // "Sleep at the end of this song": the friend is mostly a moment ahead. This one plays to its end, without them.
                if !current && app.sleeps_after_song() && self.frame.as_ref().is_some_and(|(old, _)| playing == Some(&old.item_id)) {
                    self.detach(app);
                    return Task::none();
                }
                self.frame = Some((frame, received));
                if !current {
                    return self.lookup(app, id);
                }
                self.loading = None;
                self.apply(app, None)
            }
            Event::Loaded(seq, id, track) if seq == self.generation && self.loading.as_ref() == Some(&id) => {
                self.loading = None;
                if track.is_none() {
                    self.detach(app);
                    return notice(app, "Could not load this song.");
                }
                self.apply(app, track)
            }
            _ => Task::none(),
        }
    }

    fn answer(&mut self, app: &mut App, yes: bool) -> Task<Msg> {
        match self.question.take() {
            Some((_, Question::Connect(c))) if yes => {
                if self.persist && !session::save_connection(app.client(), Some(&c)) {
                    return Task::batch([revoke(c), notice(app, "Could not save this connection.")]);
                }
                let previous = self.writer.take().map_or_else(Task::none, part);
                self.attach(app, c);
                Task::batch([previous, notice(app, "Connected to Backrooms.")])
            }
            Some((_, Question::Connect(c))) => revoke(c),
            Some((_, Question::Jam(code))) if yes => app.update(Message::TopSearch(format!("#/jam/br-{code}"))).map(Msg::App),
            Some((_, Question::Jam(_))) | None => Task::none(),
        }
    }

    /// A question is up.
    pub fn showing(&self) -> bool {
        self.question.is_some()
    }

    pub fn view(&self) -> Option<Element<'_, Event>> {
        let (title, line) = match &self.question.as_ref()?.1 {
            Question::Connect(c) => {
                ("Connect Backrooms", format!("Share your public listening activity with @{} on {}?", c.username, c.credentials.base))
            }
            Question::Jam(_) => ("Join this jam?", "You hear what the jam plays, and the people in it see your Backrooms name.".to_owned()),
        };
        let answers = vec![dialog::button_("No", false, Some(Event::Answer(false))), dialog::button_("Yes", true, Some(Event::Answer(true)))];
        Some(dialog::modal(dialog::heading(title, line).into(), Some(dialog::buttons(vec![], answers))))
    }

    fn apply(&self, app: &mut App, track: Option<Track>) -> Task<Msg> {
        let (seek, paused) = match &self.frame {
            Some((frame, at)) => {
                let seek = if track.is_some() {
                    Some(frame.target(at.elapsed()) as f64 / 1000.)
                } else {
                    frame.seek(millis(app.position()), at.elapsed())
                };
                (seek, frame.paused)
            }
            None => (Some(f64::from(self.play_at)), false),
        };
        let seek = seek.map(|s| s.min(track.as_ref().and_then(|t| t.duration).map_or(2147483., f64::from)));
        app.handoff(track, seek, paused).map(Msg::App)
    }
}

fn notice(app: &mut App, text: &str) -> Task<Msg> {
    app.toast(text.into()).map(Msg::App)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};

    #[test]
    fn the_link_goes_to_the_signed_in_server_with_its_own_token() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let peer = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            while reader.read_line(&mut request).unwrap() > 0 && !request.ends_with("\r\n\r\n") {}
            let length = request
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap()))
                .unwrap_or(0);
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
            request + &String::from_utf8(body).unwrap()
        });
        let connection = Connection {
            credentials: Session { base: "https://thebackrooms.app".into(), token: "br_app_fixture".into() },
            username: "alice".into(),
            paused: true,
            server_share: None,
            account: None,
        };
        let url = url::Url::parse(&format!("{origin}/api/backrooms")).unwrap();
        let runtime = iced::executor::Default::new().unwrap();
        assert_eq!(runtime.block_on(share_request(url, "local-only".into(), Some(connection))), Some(200));
        let request = peer.join().unwrap();
        assert!(request.starts_with("PUT /api/backrooms "));
        assert!(request.to_ascii_lowercase().contains("authorization: bearer local-only"));
        let body: Value = serde_json::from_str(request.rsplit("\r\n\r\n").next().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({"base": "https://thebackrooms.app", "token": "br_app_fixture", "username": "alice", "paused": true})
        );
    }

    #[test]
    fn connecting_or_pausing_queues_the_link_for_the_server_and_disconnect_drops_it() {
        let base = "http://127.0.0.1:9";
        let store = crate::EnvSession(Session { base: base.into(), token: "fixture".into() });
        let (mut app, _) = App::new(base, Box::new(store), Box::new(crate::NoAudio(String::new())));
        let mut bridge = Bridge::new(&mut app, false);
        let connection = Connection { credentials: Session { base: base.into(), token: "fixture".into() }, ..fixture_link() };
        bridge.attach(&mut app, connection);
        assert!(bridge.share.as_ref().is_some_and(|(_, c)| !c.paused));
        let _ = bridge.sync(&mut app, false, false);
        assert!(bridge.share.is_none());
        let _ = bridge.controls(&mut app, Message::PauseSharing);
        assert!(bridge.share.as_ref().is_some_and(|(_, c)| c.paused));
        let _ = bridge.controls(&mut app, Message::DisconnectBackrooms);
        assert!(bridge.share.is_none() && bridge.writer.is_none());
    }

    #[test]
    fn only_this_computers_own_server_gets_the_link_without_asking() {
        let url = |s: &str| url::Url::parse(s).unwrap();
        let ours = |port: u16| port == 4540;
        assert_eq!(scope(&url("http://127.0.0.1:4540/"), 4540, ours), Scope::Own);
        // Another account's process holds the port, or it is not the app's own port, or https: ask every time.
        let each = |s: &str| Scope::AskEachTime(s.into());
        assert_eq!(scope(&url("http://127.0.0.1:4540/"), 4540, |_| false), each("http://127.0.0.1:4540"));
        assert_eq!(scope(&url("http://127.0.0.1:4541/"), 4540, |_| true), each("http://127.0.0.1:4541"));
        assert_eq!(scope(&url("https://127.0.0.1:4540/"), 4540, ours), each("https://127.0.0.1:4540"));
        // Other names for this computer never count as its own server, whoever holds the port.
        for (raw, origin) in [
            ("http://localhost:4540/", "http://localhost:4540"),
            ("http://LOCALHOST:4540/", "http://localhost:4540"),
            ("http://localhost.:4540/", "http://localhost.:4540"),
            ("http://tapedeck.localhost:4540/", "http://tapedeck.localhost:4540"),
            ("https://localhost:4540/", "https://localhost:4540"),
            ("http://127.0.0.2:4540/", "http://127.0.0.2:4540"),
            ("http://0.0.0.0:4540/", "http://0.0.0.0:4540"),
            ("http://[::1]:4540/", "http://[::1]:4540"),
            ("http://[::]:4540/", "http://[::]:4540"),
            ("http://[::ffff:127.0.0.1]:4540/", "http://[::ffff:7f00:1]:4540"),
            ("http://[::ffff:0.0.0.0]:4540/", "http://[::ffff:0:0]:4540"),
        ] {
            assert_eq!(scope(&url(raw), 4540, |_| true), each(origin), "{raw}");
        }
        assert_eq!(scope(&url("https://friend.example/"), 4540, ours), Scope::Ask("https://friend.example".into()));
        // Plain HTTP to a home-network address: asked, and the answer kept (owner decision, PR #48).
        for (raw, address) in [
            ("http://10.1.2.3:4540/", "10.1.2.3"),
            ("http://172.16.0.1:4540/", "172.16.0.1"),
            ("http://172.31.255.254:4540/", "172.31.255.254"),
            ("http://192.168.1.210:4540/", "192.168.1.210"),
            ("http://100.64.0.1:4540/", "100.64.0.1"),
            ("http://100.127.255.254:4540/", "100.127.255.254"),
            ("http://[fd00::1]:4540/", "[fd00::1]"),
            ("http://[fc00::1]:4540/", "[fc00::1]"),
            ("http://[::ffff:192.168.1.2]:4540/", "[::ffff:c0a8:102]"),
            ("http://[::ffff:100.64.0.1]:4540/", "[::ffff:6440:1]"),
        ] {
            assert_eq!(scope(&url(raw), 4540, ours), Scope::AskPlain(address.into()), "{raw}");
        }
        // Plain HTTP anywhere else (public addresses and every hostname), look-alikes, and other schemes: never.
        for raw in [
            "http://172.32.0.1:4540/",
            "http://172.15.255.255:4540/",
            "http://100.128.0.1:4540/",
            "http://100.63.255.255:4540/",
            "http://11.0.0.1:4540/",
            "http://8.8.8.8:4540/",
            "http://[2001:db8::1]:4540/",
            "http://[fe80::1]:4540/",
            "http://[::ffff:8.8.8.8]:4540/",
            "http://mini.local:4540/",
            "http://192.168.1.210.nip.io:4540/",
            "http://mini.tail1234.ts.net:4540/",
            "http://localhost@evil.com:4540/",
            "http://localhost.evil.com:4540/",
            "http://127.0.0.1.evil.com:4540/",
            "ftp://127.0.0.1:4540/",
            "ws://127.0.0.1:4540/",
        ] {
            assert_eq!(scope(&url(raw), 4540, ours), Scope::Refuse, "{raw}");
        }
    }

    fn fixture_link() -> Connection {
        Connection {
            // Port 9 refuses at once: a test's writer never reaches a real Backrooms.
            credentials: Session { base: "http://127.0.0.1:9".into(), token: "br_app_fixture".into() },
            username: "alice".into(),
            paused: false,
            server_share: None,
            account: None,
        }
    }

    /// Run a Task to the end, as the app would, and keep the Backrooms events it produces.
    fn run(task: Task<Msg>) -> Vec<Event> {
        use iced::futures::StreamExt;
        let Some(stream) = iced_runtime::task::into_stream(task) else { return Vec::new() };
        let runtime = iced::executor::Default::new().unwrap();
        let actions = runtime.block_on(stream.collect::<Vec<_>>());
        actions
            .into_iter()
            .filter_map(|a| match a {
                iced_runtime::Action::Output(Msg::Backrooms(e)) => Some(e),
                _ => None,
            })
            .collect()
    }

    /// The next sync's check, run, then acted on until nothing more comes of it.
    fn settle(bridge: &mut Bridge, app: &mut App) {
        let mut events = run(bridge.sync(app, false, false));
        while let Some(event) = events.pop() {
            events.extend(run(bridge.update(app, event)));
        }
    }

    fn signed_in(base: &str) -> App {
        let store = crate::EnvSession(Session { base: base.into(), token: "fixture".into() });
        App::new(base, Box::new(store), Box::new(crate::NoAudio(String::new()))).0
    }

    #[test]
    fn another_server_with_the_same_token_is_another_account() {
        let mut app = signed_in("https://friend.example");
        let mut bridge = Bridge::new(&mut app, false);
        bridge.attach(&mut app, fixture_link());
        // Signing in to another server before the next sync: the link was this account's, so it goes nowhere.
        let own = Session { base: "http://127.0.0.1:4540".into(), token: "fixture".into() };
        let _ = app.update(Message::LoginDone(Ok(own)));
        let _ = bridge.sync(&mut app, false, false);
        assert!(bridge.writer.is_none() && bridge.share.is_none() && bridge.checking.is_none());
    }

    #[test]
    fn what_a_queued_link_does_once_the_server_is_known() {
        let link = |paused, server_share| Connection { paused, server_share, ..fixture_link() };
        let ask = |keep| Step::Ask { question: question("https://friend.example", false), keep };
        let https = || Scope::Ask("https://friend.example".into());
        let local = || Scope::AskEachTime("https://friend.example".into());
        assert_eq!(step(Scope::Own, &link(false, None)), Step::Put);
        assert_eq!(step(Scope::Own, &link(true, None)), Step::Put);
        assert_eq!(step(Scope::Refuse, &link(false, Some(true))), Step::Nothing);
        assert_eq!(step(Scope::Refuse, &link(true, Some(true))), Step::Delete);
        assert_eq!(step(https(), &link(false, None)), ask(true));
        assert_eq!(step(https(), &link(false, Some(true))), Step::Put);
        assert_eq!(step(https(), &link(false, Some(false))), Step::Nothing);
        // A saved yes never stands in for the own-server check on a local port.
        assert_eq!(step(local(), &link(false, Some(true))), ask(false));
        // A home-network address over plain HTTP: asked once, saying so; then the kept answer decides.
        let plain = || Scope::AskPlain("192.168.1.210".into());
        let asked = step(plain(), &link(false, None));
        assert_eq!(asked, Step::Ask { question: question("192.168.1.210", true), keep: true });
        assert!(matches!(&asked, Step::Ask { question, .. } if question.contains("isn't encrypted")));
        assert_eq!(step(plain(), &link(false, Some(true))), Step::Put);
        assert_eq!(step(plain(), &link(false, Some(false))), Step::Nothing);
        // Pausing never hands the token over again, and never asks. A server that may not have the link loses its copy.
        for scope in [https(), local(), plain(), Scope::Refuse] {
            for saved in [None, Some(true), Some(false)] {
                let refused = scope == Scope::Refuse || (saved == Some(false) && scope != local());
                assert_eq!(step(scope.clone(), &link(true, saved)), if refused { Step::Delete } else { Step::Pause }, "{scope:?} {saved:?}");
            }
        }
    }

    #[test]
    fn the_wire_sees_the_link_only_after_a_yes_or_from_the_own_server() {
        use std::sync::{
            Mutex,
            atomic::{AtomicBool, AtomicU16},
        };
        static PORT: AtomicU16 = AtomicU16::new(0);
        static OWN: AtomicBool = AtomicBool::new(false);
        static OLD: AtomicBool = AtomicBool::new(false);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        PORT.store(server.local_addr().unwrap().port(), Ordering::SeqCst);
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for socket in server.incoming() {
                let mut socket = socket.unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut head = String::new();
                while reader.read_line(&mut head).unwrap() > 0 && !head.ends_with("\r\n\r\n") {}
                let length = head
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap()))
                    .unwrap_or(0);
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let line = head.lines().next().unwrap().split(' ').take(2).collect::<Vec<_>>().join(" ");
                let status = if OLD.load(Ordering::SeqCst) && line.starts_with("PATCH ") { "405 Method Not Allowed" } else { "200 OK" };
                if line != "GET /api/whoami" {
                    log.lock().unwrap().push(format!("{line} {}", String::from_utf8_lossy(&body)));
                }
                write!(socket, "HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
            }
        });
        let requests = || std::mem::take(&mut *seen.lock().unwrap());
        let mut app = signed_in(&format!("http://127.0.0.1:{}", PORT.load(Ordering::SeqCst)));
        let mut bridge = Bridge::new(&mut app, false);
        bridge.gate = Gate { own_port: || PORT.load(Ordering::SeqCst), owner_ok: |_| OWN.load(Ordering::SeqCst) };

        // Not vouched for: nothing goes out until the Profile page's answer, and No sends nothing.
        bridge.attach(&mut app, fixture_link());
        settle(&mut bridge, &mut app);
        assert!(requests().is_empty());
        let origin = format!("http://127.0.0.1:{}", PORT.load(Ordering::SeqCst));
        assert!(app.backrooms.as_ref().unwrap().asking.as_ref().is_some_and(|q| q.contains(&origin)));
        let _ = run(bridge.controls(&mut app, Message::ShareWithServer(false)));
        assert!(requests().is_empty() && app.backrooms.as_ref().unwrap().asking.is_none());
        // A local port's answer is not kept: the next queue asks again, and Share sends it once.
        bridge.share = Some((app.client().clone(), bridge.writer.as_ref().unwrap().connection.clone()));
        settle(&mut bridge, &mut app);
        assert!(requests().is_empty());
        let _ = run(bridge.controls(&mut app, Message::ShareWithServer(true)));
        let sent = requests();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].starts_with("PUT /api/backrooms ") && sent[0].contains("br_app_fixture"), "{sent:?}");
        assert_eq!(bridge.writer.as_ref().unwrap().connection.server_share, None);

        // Pausing and resuming leave the server its copy: only with it can the server hide what plays from the people on it
        // and keep a jam open to the Backrooms. No token goes along, only the SHA-256 of it, and there is no question.
        let patch = |paused: bool| {
            let linked = "92e0c6541593957f614203ba7417f9116c86777bf078e8d55b0c16c7b0cfdb16";
            format!(r#"PATCH /api/backrooms?linked={linked} {{"paused":{paused}}}"#)
        };
        for paused in [true, false] {
            let _ = bridge.controls(&mut app, Message::PauseSharing);
            settle(&mut bridge, &mut app);
            assert_eq!(requests(), [patch(paused)]);
            assert!(app.backrooms.as_ref().unwrap().asking.is_none());
            assert!(bridge.checking.is_none(), "the server has heard: a link that ends now is dropped at once");
        }
        // A server from before 0.6.0 can't be told: its copy is taken down, and resuming asks again.
        OLD.store(true, Ordering::SeqCst);
        let _ = bridge.controls(&mut app, Message::PauseSharing);
        settle(&mut bridge, &mut app);
        assert_eq!(requests(), [patch(true), "DELETE /api/backrooms ".into()]);
        assert!(app.backrooms.as_ref().unwrap().asking.is_none());
        let _ = bridge.controls(&mut app, Message::PauseSharing);
        settle(&mut bridge, &mut app);
        assert_eq!(requests(), [patch(false)]);
        assert!(app.backrooms.as_ref().unwrap().asking.is_some());

        // The own server gets it straight away, paused state and all.
        OWN.store(true, Ordering::SeqCst);
        for paused in [true, false] {
            let _ = bridge.controls(&mut app, Message::PauseSharing);
            settle(&mut bridge, &mut app);
            let sent = requests();
            assert_eq!(sent.len(), 1);
            assert!(sent[0].starts_with("PUT /api/backrooms ") && sent[0].contains(&format!(r#""paused":{paused}"#)), "{sent:?}");
        }
    }

    #[test]
    fn a_stale_check_or_a_disconnect_sends_nothing() {
        let mut app = signed_in(&both(|_| ("200 OK", "{}")).0);
        let mut bridge = Bridge::new(&mut app, false);
        bridge.attach(&mut app, Connection { server_share: Some(true), ..fixture_link() });
        let first = run(bridge.sync(&mut app, false, false));
        let _ = bridge.controls(&mut app, Message::PauseSharing);
        let _second = bridge.sync(&mut app, false, false);
        // The first answer arrives after a newer link was queued: it does nothing.
        for event in first {
            assert!(run(bridge.update(&mut app, event)).is_empty());
        }
        assert!(bridge.checking.is_some());
        // Nor is it handled again after a server that gave no answer.
        let _ = bridge.update(&mut app, Event::Again(1));
        assert!(bridge.share.is_none());
        let _ = bridge.controls(&mut app, Message::DisconnectBackrooms);
        assert!(bridge.checking.is_none() && bridge.asking.is_none());
        let _ = bridge.update(&mut app, Event::Again(2));
        assert!(bridge.share.is_none());
    }

    #[test]
    fn follow_authenticates_without_url_secrets_and_stops_on_ended() {
        use iced::futures::StreamExt;
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let remote = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            while reader.read_line(&mut request).unwrap() > 0 && !request.ends_with("\r\n\r\n") {}
            let body = "event: activity\ndata: {\"itemId\":\"dQw4w9WgXcQ\",\"serverNowMs\":123,\"positionMs\":7200,\"paused\":true}\n\nevent: ended\ndata: {}\n\n";
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            request
        });
        let runtime = iced::executor::Default::new().unwrap();
        let events = runtime.block_on(follow_stream(origin, "alice".into(), "fixture".into(), 7).collect::<Vec<_>>());
        assert!(matches!(
            &events[..],
            [
                Event::Follow(7, FollowEvent::Activity(Frame { paused: true, position_ms: 7200, .. }), _),
                Event::Follow(7, FollowEvent::Ended, _)
            ]
        ));
        let request = remote.join().unwrap();
        assert!(request.starts_with("GET /api/integrations/follow/alice HTTP/1.1\r\n"));
        assert!(request.contains("Bearer fixture"));
    }

    #[test]
    fn delayed_login_restores_paused_connection_once() {
        let base = "http://127.0.0.1:9";
        let session = Session { base: base.into(), token: "fixture".into() };
        let store = crate::EnvSession(session.clone());
        let (mut app, _) = App::new(base, Box::new(store), Box::new(crate::NoAudio(String::new())));
        let _ = app.update(Message::SignOut);
        assert!(app.client().token().is_none());
        let mut bridge = Bridge::new(&mut app, true);
        // Restore is handed in below; nothing may write the real saved connection.
        bridge.persist = false;
        bridge.restore = Some(|client| {
            assert_eq!(client.token(), Some("fixture"));
            Some((Connection { paused: true, ..fixture_link() }, true))
        });
        let _ = bridge.sync(&mut app, false, false);
        assert!(bridge.writer.is_none());
        let _ = app.update(Message::LoginDone(Ok(session)));
        let _ = bridge.sync(&mut app, true, false);
        let profile = app.backrooms.as_ref().unwrap();
        assert_eq!(profile.username.as_deref(), Some("alice"));
        assert!(profile.paused);
        assert!(bridge.writer.is_some());
        let _ = bridge.controls(&mut app, Message::DisconnectBackrooms);
        let _ = bridge.sync(&mut app, true, false);
        assert!(bridge.writer.is_none());
        assert!(app.backrooms.as_ref().unwrap().username.is_none());
    }

    #[test]
    fn leaving_aborts_the_subscription_and_late_metadata_cannot_replace_the_queue() {
        let base = "http://127.0.0.1:9";
        let store = crate::EnvSession(Session { base: base.into(), token: "fixture".into() });
        let (mut app, _) = App::new(base, Box::new(store), Box::new(crate::NoAudio(String::new())));
        let mut bridge = Bridge::new(&mut app, false);
        bridge.enqueue(DeepLink::Follow { origin: base.into(), host: "alice".into(), token: "fixture".into() });
        let _stream = bridge.sync(&mut app, true, false);
        assert_eq!(app.following.as_deref(), Some("alice"));
        let seq = bridge.generation;
        let id = "dQw4w9WgXcQ".to_owned();
        let frame = Frame { item_id: id.clone(), server_now_ms: 50, duration_ms: None, position_ms: 9000, paused: true };
        let _load = bridge.update(&mut app, Event::Follow(seq, FollowEvent::Activity(frame), Instant::now()));
        let _ = app.update(Message::Next);
        let _ = bridge.sync(&mut app, true, false);
        assert!(bridge.stream.is_none());
        let t = Track { video_id: Some(id.clone()), ..Default::default() };
        let _ = bridge.update(&mut app, Event::Loaded(seq, id, Some(t)));
        assert!(app.current_track().is_none());
        assert!(app.following.is_none());
    }

    /// "Sleep at the end of this song" while listening along: the friend's next song is mostly known here before this one is
    /// over, and the timer would wait for the end of that one, and so on all night.
    #[test]
    fn the_friends_next_song_waits_when_the_sleep_timer_is_set_to_this_one() {
        use tapedeck_ui::sleep::Sleep;
        let song = |id: &str| Track { title: id.into(), video_id: Some(id.into()), ..Default::default() };
        let frame = |id: &str, at| Frame { item_id: id.into(), server_now_ms: at, duration_ms: None, position_ms: 9000, paused: false };
        let (this, next) = ("aaaaaaaaaaa", "bbbbbbbbbbb");
        for timer in [None, Some(Sleep::EndOfSong)] {
            let mut app = signed_in("http://127.0.0.1:9");
            let mut bridge = Bridge::new(&mut app, false);
            bridge.enqueue(DeepLink::Follow { origin: "http://127.0.0.1:9".into(), host: "alice".into(), token: "fixture".into() });
            let _stream = bridge.sync(&mut app, true, false);
            let seq = bridge.generation;
            for (at, id) in [(1, this), (2, next)] {
                let _ = bridge.update(&mut app, Event::Follow(seq, FollowEvent::Activity(frame(id, at)), Instant::now()));
                let _ = bridge.update(&mut app, Event::Loaded(seq, id.into(), Some(song(id))));
                let _ = app.update(Message::SleepTimer(timer));
            }
            let playing = app.current_track().and_then(|t| t.video_id.as_deref());
            assert_eq!(playing, Some(if timer.is_some() { this } else { next }));
            assert_eq!(app.following.is_none() && bridge.stream.is_none(), timer.is_some());
        }
    }

    /// One listener stands for the signed-in Tapedeck and for the Backrooms: `answer` picks status and body by a request's first line.
    /// Without a status it hangs up.
    fn both(answer: fn(&str) -> (&'static str, &'static str)) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for socket in server.incoming() {
                let mut socket = socket.unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut head = String::new();
                while reader.read_line(&mut head).unwrap() > 0 && !head.ends_with("\r\n\r\n") {}
                let length = head.to_ascii_lowercase().lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok());
                reader.read_exact(&mut vec![0; length.unwrap_or(0)]).unwrap();
                let Some(line) = head.lines().next().map(|l| l.trim_end_matches(" HTTP/1.1").to_owned()) else { continue };
                let (status, body) = answer(&line);
                log.lock().unwrap().push(line);
                if status.is_empty() {
                    continue;
                }
                write!(socket, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        (origin, seen)
    }

    fn link_at(origin: &str) -> Connection {
        Connection { credentials: Session { base: origin.into(), token: "br_app_fixture".into() }, ..fixture_link() }
    }

    /// The owner encrypted their history on the web, or set a new password there, and this app asks for the password again. Nobody
    /// ended the link that every device of the account uses, nor the jam that goes on on their phone.
    #[test]
    fn a_session_the_server_ended_keeps_the_backrooms_link_and_the_jam() {
        use tapedeck_core::{JamState, WhoAmI};
        use tapedeck_ui::social::Msg as So;
        let who = |account: &str, locked: bool| -> WhoAmI {
            let v = json!({"scope": "owner", "account": account, "role": "owner", "history_encrypted": true, "history_locked": locked});
            serde_json::from_value(v).unwrap()
        };
        for (locked, next) in [(true, "owner"), (false, "owner"), (true, "sara")] {
            let (origin, seen) = both(|_| ("200 OK", "{}"));
            let mut app = signed_in(&origin);
            let mut bridge = Bridge::new(&mut app, false);
            bridge.attach(&mut app, link_at(&origin));
            bridge.share = None;
            let jam = JamState { id: "jam-1".into(), state: "live".into(), role: "host".into(), ..Default::default() };
            let _ = app.update(Message::Social(Box::new(So::Entered(false, Ok(jam)))));
            let out = if locked {
                app.update(Message::WhoAmILoaded(0, Ok(who("owner", true))))
            } else {
                let _ = app.update(Message::WhoAmILoaded(0, Ok(who("owner", false))));
                let _ = bridge.sync(&mut app, true, false);
                app.update(Message::Reported(0, Err("signed out (401)".into())))
            };
            let _ = run(out.map(Msg::App));
            assert!(app.client().token().is_none(), "it asks for the password");
            let _ = run(bridge.sync(&mut app, true, false));
            let sent = seen.lock().unwrap().clone();
            let ended = |l: &String| l == "DELETE /api/integrations/pair" || l.starts_with("DELETE /api/backrooms") || l.ends_with("/leave");
            assert!(!sent.iter().any(ended), "{sent:?}");
            // The same account signs in and has it again, with its new session. Nobody else gets it.
            let _ = app.update(Message::LoginDone(Ok(Session { base: origin, token: "password-session".into() })));
            let _ = bridge.sync(&mut app, true, false);
            assert!(bridge.writer.is_none(), "the server has not said who this is");
            let _ = app.update(Message::WhoAmILoaded(2, Ok(who(next, false))));
            let _ = bridge.sync(&mut app, true, false);
            assert_eq!(app.backrooms.as_ref().unwrap().username.as_deref(), (next == "owner").then_some("alice"));
        }
    }

    /// Disconnect in the web page ends the link, and so does connecting another computer: the Backrooms keeps one per person. The app
    /// says so instead of "Connected" for good, and never takes the other computer's link off the server.
    #[test]
    fn a_link_that_has_ended_is_dropped_here_and_the_servers_stays() {
        use std::sync::atomic::AtomicU16;
        static PORT: AtomicU16 = AtomicU16::new(0);
        let (origin, seen) = both(|line| match line {
            l if l.starts_with("GET /api/private/check") => ("200 OK", r#"{"private":false}"#),
            l if l.contains(" /api/integrations/") => ("401 Unauthorized", "{}"),
            "PUT /api/backrooms" => ("409 Conflict", "{}"),
            _ => ("200 OK", "{}"),
        });
        PORT.store(origin.rsplit(':').next().unwrap().parse().unwrap(), Ordering::SeqCst);
        let mut app = signed_in(&origin);
        let mut bridge = Bridge::new(&mut app, false);
        bridge.gate = Gate { own_port: || PORT.load(Ordering::SeqCst), owner_ok: |_| true };
        let connected = |app: &App| app.backrooms.as_ref().unwrap().username.is_some();
        // The Backrooms refuses the song that plays.
        bridge.attach(&mut app, link_at(&origin));
        bridge.share = None;
        let track = Track { video_id: Some("dQw4w9WgXcQ".into()), title: "public".into(), ..Default::default() };
        bridge.publish(&Now { track: Some(&track), position: 1., duration: Some(120.), playing: true, book: None }, false);
        let started = Instant::now();
        while connected(&app) && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
            let _ = bridge.sync(&mut app, false, false);
        }
        assert!(!connected(&app), "refused by the Backrooms: {:?}", seen.lock().unwrap());
        // Or the server refuses the link, at the next start of the app.
        bridge.attach(&mut app, link_at(&origin));
        settle(&mut bridge, &mut app);
        let _ = bridge.sync(&mut app, false, false);
        assert!(!connected(&app), "refused by the server: {:?}", seen.lock().unwrap());
        assert!(!seen.lock().unwrap().iter().any(|l| l.starts_with("DELETE /api/backrooms")));
        // Disconnect before the app noticed: it says whose link it is about.
        bridge.attach(&mut app, link_at(&origin));
        let _ = run(bridge.controls(&mut app, Message::DisconnectBackrooms));
        let forget: Vec<String> = seen.lock().unwrap().iter().filter(|l| l.starts_with("DELETE /api/backrooms")).cloned().collect();
        assert_eq!(forget, [format!("DELETE /api/backrooms?linked={}", link_id(&link_at(&origin)))]);
    }

    /// A server keeps the link of its owner's account only and refuses everybody else's: they are not asked for it, and it stays here.
    #[test]
    fn only_the_servers_owner_is_asked_for_the_link() {
        use std::sync::atomic::AtomicU16;
        static PORT: AtomicU16 = AtomicU16::new(0);
        static OWNER: AtomicBool = AtomicBool::new(false);
        let (origin, seen) = both(|line| match line {
            "GET /api/whoami" if OWNER.load(Ordering::SeqCst) => ("200 OK", r#"{"scope":"owner","account":"owner","role":"owner"}"#),
            "GET /api/whoami" => ("200 OK", r#"{"scope":"owner","account":"rowan","role":"person"}"#),
            _ => ("200 OK", "{}"),
        });
        PORT.store(origin.rsplit(':').next().unwrap().parse().unwrap(), Ordering::SeqCst);
        for (owner, own_computer, asked, sent) in [(false, false, false, 0), (false, true, false, 0), (true, false, true, 0), (true, true, false, 1)] {
            OWNER.store(owner, Ordering::SeqCst);
            let mut app = signed_in(&origin);
            let mut bridge = Bridge::new(&mut app, false);
            if own_computer {
                bridge.gate = Gate { own_port: || PORT.load(Ordering::SeqCst), owner_ok: |_| true };
            }
            bridge.attach(&mut app, link_at(&origin));
            settle(&mut bridge, &mut app);
            let puts = seen.lock().unwrap().drain(..).filter(|l| l.starts_with("PUT ")).count();
            assert_eq!((app.backrooms.as_ref().unwrap().asking.is_some(), puts), (asked, sent), "owner: {owner}, on the server's computer: {own_computer}");
        }
    }

    /// Pause sharing pressed while the server can't be reached: until it hears of it, it shares what the phone plays.
    #[test]
    fn a_pause_the_server_did_not_get_is_sent_again() {
        use std::sync::atomic::AtomicUsize;
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        static HEARD: AtomicBool = AtomicBool::new(false);
        let (origin, seen) = both(|line| match ASKED.fetch_add(1, Ordering::SeqCst) {
            0 => ("", ""),
            2 => ("502 Bad Gateway", ""),
            _ => {
                HEARD.fetch_or(line.starts_with("PATCH "), Ordering::SeqCst);
                ("200 OK", "{}")
            }
        });
        let mut app = signed_in(&origin);
        let mut bridge = Bridge::new(&mut app, false);
        bridge.attach(&mut app, Connection { server_share: Some(true), ..fixture_link() });
        bridge.share = None; // the server has its copy
        let _ = bridge.controls(&mut app, Message::PauseSharing);
        for _ in 0..3 {
            settle(&mut bridge, &mut app);
        }
        assert!(app.backrooms.as_ref().unwrap().paused && HEARD.load(Ordering::SeqCst), "Settings says paused, the server heard {:?}", seen.lock().unwrap());
        let asked = seen.lock().unwrap().len();
        settle(&mut bridge, &mut app);
        assert_eq!(seen.lock().unwrap().len(), asked, "once it has heard, nothing more goes");
    }

    /// The pause itself can show that this app's link has ended, before a server that is slow or away has heard of it. That server
    /// shares what the phone plays through the link of another computer until it does. Its own computer's sends the link along.
    #[test]
    fn a_pause_on_its_way_to_the_server_outlives_the_link_that_ended() {
        use std::sync::atomic::{AtomicU16, AtomicUsize};
        static PORT: AtomicU16 = AtomicU16::new(0);
        static ENDED: AtomicBool = AtomicBool::new(false);
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let (origin, seen) = both(|line| match line {
            l if l.starts_with("GET /api/private/check") => ("200 OK", r#"{"private":false}"#),
            "DELETE /api/integrations/activity" if ENDED.load(Ordering::SeqCst) => ("401 Unauthorized", "{}"),
            l if l.contains(" /api/integrations/") => ("200 OK", "{}"),
            // Away when it is asked who is signed in, and once more when it gets the pause.
            _ => match ASKED.fetch_add(1, Ordering::SeqCst) {
                0 => ("", ""),
                2 => ("502 Bad Gateway", ""),
                _ if line == "PUT /api/backrooms" && ENDED.load(Ordering::SeqCst) => ("409 Conflict", "{}"),
                _ => ("200 OK", "{}"),
            },
        });
        PORT.store(origin.rsplit(':').next().unwrap().parse().unwrap(), Ordering::SeqCst);
        let mut got = Vec::new();
        for (own_computer, ended) in [(false, true), (true, true), (true, false)] {
            ENDED.store(ended, Ordering::SeqCst);
            ASKED.store(0, Ordering::SeqCst);
            seen.lock().unwrap().clear();
            let mut app = signed_in(&origin);
            let mut bridge = Bridge::new(&mut app, false);
            if own_computer {
                bridge.gate = Gate { own_port: || PORT.load(Ordering::SeqCst), owner_ok: |_| true };
            }
            bridge.attach(&mut app, link_at(&origin));
            bridge.share = None; // the server has a link
            let track = Track { video_id: Some("dQw4w9WgXcQ".into()), title: "public".into(), ..Default::default() };
            let now = Now { track: Some(&track), position: 1., duration: Some(120.), playing: true, book: None };
            bridge.publish(&now, false);
            let _ = bridge.controls(&mut app, Message::PauseSharing);
            let mut events = run(bridge.sync(&mut app, false, false));
            bridge.publish(&now, false);
            let started = Instant::now();
            while ended && !bridge.writer.as_ref().unwrap().over.load(Ordering::Acquire) {
                assert!(started.elapsed() < Duration::from_secs(5), "the Backrooms heard {:?}", seen.lock().unwrap());
                std::thread::sleep(Duration::from_millis(20));
            }
            // As in the app: every message, the clock's too, is followed by a sync.
            events.extend(run(bridge.sync(&mut app, false, false)));
            while let Some(event) = events.pop() {
                events.extend(run(bridge.update(&mut app, event)));
                events.extend(run(bridge.sync(&mut app, false, false)));
            }
            let pause = if own_computer { "PUT /api/backrooms" } else { "PATCH /api/backrooms?" };
            let said = seen.lock().unwrap().iter().filter(|l| l.starts_with(pause)).count();
            got.push((said, app.backrooms.as_ref().unwrap().username.is_some()));
        }
        assert_eq!(got, [(2, false), (2, false), (2, true)], "how often the pause was sent until it was heard, and is the link still here");
    }

    /// In a jam its server says what plays. A song or Listen Along link opened meanwhile must not play over it.
    #[test]
    fn a_song_link_does_not_play_over_a_jam() {
        use tapedeck_core::{JamItem, JamState};
        use tapedeck_ui::social::Msg as So;
        let song = |id: &str| Track { title: id.into(), video_id: Some(id.into()), ..Default::default() };
        let mut app = signed_in("http://127.0.0.1:9");
        let mut bridge = Bridge::new(&mut app, false);
        let queue = vec![JamItem { id: 10, track: song("aaaaaaaaaaa"), added_by: None }];
        let state = JamState { id: "jam-1".into(), state: "live".into(), queue, ..Default::default() };
        let _ = app.update(Message::Social(Box::new(So::Entered(false, Ok(state)))));
        let playing = |app: &App| app.current_track().and_then(|t| t.video_id.clone());
        assert_eq!(playing(&app).as_deref(), Some("aaaaaaaaaaa"));

        let id = "dQw4w9WgXcQ".to_owned();
        bridge.enqueue(DeepLink::Play { id: id.clone(), seconds: 0 });
        let _ = bridge.sync(&mut app, true, false);
        let seq = bridge.generation;
        let _ = bridge.update(&mut app, Event::Loaded(seq, id.clone(), Some(song(&id))));
        assert_eq!(playing(&app).as_deref(), Some("aaaaaaaaaaa"), "the link's song plays over the jam");

        bridge.enqueue(DeepLink::Follow { origin: "http://127.0.0.1:9".into(), host: "alice".into(), token: "fixture".into() });
        let _ = bridge.sync(&mut app, true, false);
        assert!(app.following.is_none() && bridge.stream.is_none(), "nor does the app listen along to someone meanwhile");
    }

    /// Nothing waits for the answer, no other program has to be there to ask, and only a yes connects or joins.
    #[test]
    fn a_new_link_and_a_jam_are_asked_about_on_the_card_one_at_a_time() {
        let mut app = signed_in("http://127.0.0.1:9");
        let mut bridge = Bridge::new(&mut app, false);
        for yes in [false, true] {
            let paired = Event::Paired(bridge.pair_seq, Some(fixture_link()));
            assert!(run(bridge.update(&mut app, paired)).is_empty(), "the link is given back only after a no");
            assert!(bridge.view().is_some() && bridge.writer.is_none());
            // A jam's link opened meanwhile waits for its turn.
            bridge.enqueue(DeepLink::Jam { code: "K7QMZ2XH4PNA".into() });
            let _ = bridge.sync(&mut app, true, false);
            assert!(matches!(bridge.question, Some((_, Question::Connect(_)))));
            let answered = bridge.update(&mut app, Event::Answer(yes));
            assert_eq!(bridge.writer.is_some(), yes);
            assert!(yes || matches!(run(answered)[..], [Event::Revoked(_)]));
            let _ = bridge.sync(&mut app, true, false);
            assert!(matches!(bridge.question, Some((_, Question::Jam(_)))) && bridge.view().is_some());
            assert_eq!(bridge.update(&mut app, Event::Answer(yes)).units() > 0, yes, "only a yes asks the server to join");
            assert!(bridge.view().is_none());
        }
    }

    #[test]
    fn signing_out_takes_the_question_away_and_gives_the_link_back() {
        let mut app = signed_in("http://127.0.0.1:9");
        let mut bridge = Bridge::new(&mut app, false);
        let _ = bridge.update(&mut app, Event::Paired(0, Some(fixture_link())));
        let _ = app.update(Message::SignOut);
        assert!(matches!(run(bridge.sync(&mut app, true, false))[..], [Event::Revoked(_)]));
        assert!(bridge.view().is_none());
    }

    /// Disconnect runs on the window's thread: a Backrooms that is slow to answer must not hold it.
    #[test]
    fn disconnecting_waits_for_the_backrooms_in_the_background() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut link = fixture_link();
        link.credentials.base = format!("http://{}", server.local_addr().unwrap());
        let peer = std::thread::spawn(move || {
            [2, 0].map(|wait| {
                let (mut socket, _) = server.accept().unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut request = String::new();
                while reader.read_line(&mut request).unwrap() > 0 && !request.ends_with("\r\n\r\n") {}
                std::thread::sleep(Duration::from_secs(wait));
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
                request.lines().next().unwrap().to_owned()
            })
        });
        let mut app = signed_in("http://127.0.0.1:9");
        let mut bridge = Bridge::new(&mut app, false);
        bridge.attach(&mut app, link);
        let pressed = Instant::now();
        let after = bridge.controls(&mut app, Message::DisconnectBackrooms);
        let held = pressed.elapsed();
        assert!(held < Duration::from_secs(1), "the window was held for {held:?}");
        assert!(matches!(run(after)[..], [Event::Revoked(true)]));
        // In this order: the link can't clear anything once it is given back.
        assert_eq!(peer.join().unwrap(), ["DELETE /api/integrations/activity HTTP/1.1", "DELETE /api/integrations/pair HTTP/1.1"]);
    }

    #[test]
    fn follower_and_paused_sharing_send_no_track_and_quit_clears() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let remote = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            while reader.read_line(&mut request).unwrap() > 0 && !request.ends_with("\r\n\r\n") {}
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
            request
        });
        let client = Client::new(&origin, Some("local-only".into())).unwrap();
        let connection = Connection { credentials: Session { base: origin, token: "fixture".into() }, ..fixture_link() };
        let mut writer = Writer::new(connection, client);
        let track = Track { video_id: Some("dQw4w9WgXcQ".into()), title: "hidden".into(), ..Default::default() };
        let now = Now { track: Some(&track), position: 42., duration: Some(120.), playing: true, book: None };
        writer.sync(&now, true);
        writer.connection.paused = true;
        writer.sync(&now, false);
        assert!(!writer.active);
        drop(writer);
        let request = remote.join().unwrap();
        assert!(request.starts_with("DELETE /api/integrations/activity "));
        assert!(!request.contains("hidden") && !request.contains("local-only"));
    }

    #[test]
    fn pairing_uses_the_scoped_token_and_redacts_the_result() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let peer = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            while reader.read_line(&mut request).unwrap() > 0 && !request.ends_with("\r\n\r\n") {}
            let body = r#"{"username":"alice","token":"br_app_fixture","audience":"close_friends"}"#;
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            request
        });
        let runtime = iced::executor::Default::new().unwrap();
        let connection = runtime.block_on(pair(origin, "ABC123XYZ456".into())).unwrap();
        assert_eq!(connection.username, "alice");
        assert!(!format!("{connection:?}").contains("fixture"));
        assert!(peer.join().unwrap().starts_with("POST /api/integrations/pair "));
    }

    #[test]
    fn only_an_explicit_public_answer_allows_metadata_over_the_wire() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let remote = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for body in [r#"{"private":false}"#, "{}", r#"{"private":true}"#, "{}", "{}", "{}"] {
                let (mut socket, _) = server.accept().unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut request = String::new();
                let mut size = 0;
                while reader.read_line(&mut request).unwrap() > 0 && !request.ends_with("\r\n\r\n") {
                    if let Some(n) = request.lines().last().unwrap().to_lowercase().strip_prefix("content-length: ") {
                        size = n.parse().unwrap();
                    }
                }
                let mut data = vec![0; size];
                reader.read_exact(&mut data).unwrap();
                requests.push(request + &String::from_utf8(data).unwrap());
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            requests
        });
        let client = Client::new(&origin, Some("local-only".into())).unwrap();
        let cred = Session { base: origin, token: "scoped".into() };
        let http = http_client().unwrap();
        let mut told = Told::default();
        for (title, id) in [("public", "dQw4w9WgXcQ"), ("hidden", "dQw4w9WgXcQ"), ("unverified", "M7lc1UVf-VE")] {
            let snap = Snapshot {
                id: id.into(),
                media: None,
                title: title.into(),
                artist: "artist".into(),
                album: None,
                position: 42000,
                duration: Some(180000),
                rate: 1.,
                paused: false,
                at: Instant::now(),
            };
            publish(&http, &cred, &client, &mut told, &snap, Duration::ZERO, || true).unwrap();
        }
        let req = remote.join().unwrap();
        assert!(req[0].starts_with("GET /api/private/check?video_id=dQw4w9WgXcQ "));
        assert!(req[0].contains("Bearer local-only"));
        assert!(req[1].starts_with("PUT /api/integrations/activity "));
        assert!(req[1].contains("Bearer scoped") && req[1].contains("public"));
        for i in [3, 5] {
            assert!(req[i].starts_with("DELETE /api/integrations/activity "));
            assert!(!req[i].contains("artist"));
        }
        assert!(!req.join("").contains("hidden") && !req.join("").contains("unverified"));
    }

    /// The Backrooms' side of what plays, and the signed-in server's answers beside it. `takes`: the kinds that anyone may see.
    #[derive(Default)]
    struct Room {
        takes: Vec<&'static str>,
        /// From before books.
        old: bool,
        away: bool,
        /// Sharing was paused in another app: the signed-in server knows.
        paused: bool,
        /// What is up, every request about it, and every body sent.
        live: Option<Value>,
        asked: Vec<String>,
        heard: Vec<Value>,
    }

    impl Room {
        fn answer(&mut self, method: &str, path: &str, body: Value) -> Option<(u16, Value)> {
            if !path.starts_with("/api/integrations/") {
                return Some((200, json!({"private": false, "paused": self.paused})));
            }
            self.asked.push(method.to_owned());
            if !body.is_null() {
                self.heard.push(body.clone());
            }
            let media = body["media"].as_str().unwrap_or("music").to_owned();
            if self.away {
                return None;
            }
            match method {
                "DELETE" => self.live = None,
                _ if self.old && (method == "GET" || media != "music") => return Some((405, json!({}))),
                "PUT" => {
                    let mut fields: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
                    fields.sort_unstable();
                    let own = if media == "music" { "itemId" } else { "media" };
                    let mut wanted = vec![own, "detail", "durationMs", "kind", "paused", "positionMs", "subtitle", "title"];
                    wanted.sort_unstable();
                    if fields != wanted {
                        return Some((400, json!({})));
                    }
                    self.live = self.takes.contains(&media.as_str()).then_some(body);
                }
                _ => (),
            }
            Some((200, if self.old { json!({"ok": true}) } else { json!({"ok": true, "accepts": self.takes}) }))
        }
        fn shows(&self) -> Option<&str> {
            self.live.as_ref()?["title"].as_str()
        }
        /// Nothing is up, and these words never came.
        fn never_heard(&self, words: &str) -> bool {
            self.live.is_none() && !self.told(words)
        }
        fn told(&self, words: &str) -> bool {
            self.heard.iter().any(|b| b.to_string().contains(words))
        }
    }

    type Shared = Arc<std::sync::Mutex<Room>>;

    fn room(takes: &[&'static str]) -> (String, Shared) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let room = Shared::default();
        room.lock().unwrap().takes = takes.to_vec();
        let theirs = room.clone();
        std::thread::spawn(move || {
            for socket in server.incoming() {
                let mut socket = socket.unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut head = String::new();
                while reader.read_line(&mut head).unwrap() > 0 && !head.ends_with("\r\n\r\n") {}
                let length = head.to_ascii_lowercase().lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok());
                let mut body = vec![0; length.unwrap_or(0)];
                reader.read_exact(&mut body).unwrap();
                let mut line = head.split(' ');
                let (Some(method), Some(path)) = (line.next(), line.next()) else { continue };
                let answer = theirs.lock().unwrap().answer(method, path, serde_json::from_slice(&body).unwrap_or_default());
                let Some((status, body)) = answer.map(|(s, b)| (s, b.to_string())) else { continue };
                write!(socket, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        (origin, room)
    }

    /// What the writer's thread does, one report at a time, with the time that went by in the test's hands.
    struct Desk {
        http: Http,
        cred: Session,
        client: Client,
        told: Told,
        room: Shared,
        at: u64,
    }

    impl Desk {
        fn new(takes: &[&'static str]) -> Self {
            let (origin, room) = room(takes);
            let client = Client::new(&origin, Some("local-only".into())).unwrap();
            let cred = Session { base: origin, token: "scoped".into() };
            Self { http: http_client().unwrap(), cred, client, told: Told::default(), room, at: 0 }
        }
        /// So many seconds later. The answer they had gets as much older.
        fn later(&mut self, secs: u64) {
            self.at += secs;
            if let Some((_, at)) = &mut self.told.accepts {
                *at -= Duration::from_secs(secs);
            }
        }
        /// `media` "" is a song. The position goes on with the time.
        fn tell(&mut self, media: &'static str, chapter: &str, paused: bool) {
            let book = !media.is_empty();
            let snap = Snapshot {
                id: if book { book_key("private-library-id", Some(chapter)) } else { "dQw4w9WgXcQ".into() },
                media: book.then_some(media),
                title: if book { "The Time Machine" } else { "Never Gonna" }.into(),
                artist: "H. G. Wells".into(),
                album: (!chapter.is_empty()).then(|| chapter.into()),
                position: self.at * 1000,
                duration: Some(9_000_000),
                rate: 1.,
                paused,
                at: Instant::now(),
            };
            self.told.up |= !book;
            if publish(&self.http, &self.cred, &self.client, &mut self.told, &snap, Duration::from_secs(self.at), || true).is_err() {
                self.told.state = Publisher::default();
            }
        }
        fn room(&self) -> std::sync::MutexGuard<'_, Room> {
            self.room.lock().unwrap()
        }
    }

    #[test]
    fn a_book_someone_may_see_goes_up_like_a_song_and_without_its_id() {
        let mut d = Desk::new(&["music", "book"]);
        d.tell("book", "Chapter 2", false);
        {
            let room = d.room();
            let mut body = room.live.clone().expect("it is up");
            assert!(body["positionMs"].as_u64().unwrap() < 1000);
            body["positionMs"] = json!(0);
            assert_eq!(
                body,
                json!({"kind": "listening", "media": "book", "title": "The Time Machine", "subtitle": "H. G. Wells", "detail": "Chapter 2",
                       "positionMs": 0, "durationMs": 9_000_000, "paused": false})
            );
        }
        for _ in 0..13 {
            d.later(10);
            d.tell("book", "Chapter 2", false);
        }
        assert_eq!(d.room().heard.len(), 2, "kept alive every two minutes");
        d.tell("book", "Chapter 3", false);
        d.tell("book", "Chapter 3", true);
        let room = d.room();
        assert!(room.heard.len() == 4 && room.live.as_ref().unwrap()["paused"] == true && !room.told("private-library-id"));
    }

    #[test]
    fn a_title_nobody_may_see_never_leaves_this_app() {
        // Turned off, only the other kind on, from before books, and no answer.
        for (takes, old, away) in [(vec!["music"], false, false), (vec!["music", "podcast"], false, false), (vec!["music"], true, false), (vec!["music", "book"], false, true)] {
            let mut d = Desk::new(&takes);
            d.room().old = old;
            d.tell("", "", false);
            assert_eq!(d.room().shows(), Some("Never Gonna"));
            d.later(61);
            d.room().away = away;
            d.tell("book", "Chapter 2", false);
            assert!(d.room().live.is_none() || away, "the song before it is over");
            d.later(10);
            d.tell("book", "Chapter 3", false);
            d.tell("book", "Chapter 3", true);
            assert!(!d.room().told("Time Machine"), "takes {takes:?}, old: {old}, away: {away}");
        }
    }

    /// Another device of this person may have put a song up.
    #[test]
    fn a_book_nobody_may_see_takes_down_only_what_this_app_put_up() {
        let mut d = Desk::new(&["music"]);
        d.tell("book", "One", false);
        d.tell("book", "Two", true);
        assert_eq!(d.room().asked, ["GET"]);
        d.later(3600);
        d.tell("book", "Two", true);
        assert_eq!(d.room().asked, ["GET"], "nor is a paused one asked about all day");
        d.tell("book", "Two", false);
        assert_eq!(d.room().asked, ["GET", "GET"]);
    }

    #[test]
    fn a_switch_counts_within_a_minute_and_an_old_answer_does_not() {
        let mut d = Desk::new(&["music"]);
        let minute = |d: &mut Desk| {
            for _ in 0..5 {
                d.later(10);
                d.tell("book", "One", false);
            }
        };
        d.tell("book", "One", false);
        d.room().takes = vec!["music", "book"];
        minute(&mut d);
        assert_eq!(d.room().shows(), Some("The Time Machine"));
        d.room().takes = vec!["music"];
        let sent = d.room().heard.len();
        minute(&mut d);
        assert!(d.room().live.is_none());
        assert_eq!(d.room().heard.len(), sent);
        // Paused for a night. What they said before it is not what they say now.
        d.room().takes = vec!["music", "book"];
        minute(&mut d);
        d.tell("book", "One", true);
        d.room().takes = vec!["music"];
        d.later(8 * 3600);
        d.tell("book", "Two", false);
        assert!(d.room().never_heard("Two"));
    }

    /// The one report that crosses the switch: they keep nothing of it, and the next one is not sent.
    #[test]
    fn a_no_in_the_answer_to_a_report_counts_at_once() {
        let mut d = Desk::new(&["music", "book"]);
        d.tell("book", "One", false);
        d.room().takes = vec!["music"];
        d.tell("book", "Two", false);
        d.tell("book", "Three", false);
        assert!(d.room().never_heard("Three"));
        assert_eq!(d.room().asked, ["GET", "PUT", "PUT"]);
    }

    #[test]
    fn a_pause_made_in_another_app_hides_a_book_too() {
        let mut d = Desk::new(&["music", "book"]);
        d.tell("book", "One", false);
        d.room().paused = true;
        d.later(10);
        d.tell("book", "Two", false);
        assert!(d.room().never_heard("Two"));
        d.room().paused = false;
        d.tell("book", "Two", false);
        assert_eq!(d.room().shows(), Some("The Time Machine"));
    }

    /// From the player to the Backrooms: a song, a book, its next chapter, an episode, Pause sharing, Listen Along and the end.
    #[test]
    fn the_app_tells_the_books_and_episodes_it_plays() {
        use crate::nowplaying::Reading;
        let (origin, room) = room(&["music", "book", "podcast"]);
        let client = Client::new(&origin, Some("local-only".into())).unwrap();
        let mut writer = Writer::new(link_at(&origin), client);
        let of = |v: Value| Track::of_book(serde_json::from_value(v).unwrap());
        let song = Track { video_id: Some("dQw4w9WgXcQ".into()), title: "Never Gonna".into(), ..Default::default() };
        let book = of(json!({"id": "b1", "title": "Alice", "author": "Lewis Carroll", "duration": 9000.0}));
        let episode = of(json!({"id": "s1.e1", "title": "Lighthouses", "author": "Night Signals", "show": {"id": "s1", "title": "Night Signals"}, "duration": 1800.0}));
        let until = |what: &str, seen: &dyn Fn(&Room) -> bool| {
            let started = Instant::now();
            while !seen(&room.lock().unwrap()) {
                assert!(started.elapsed() < Duration::from_secs(5), "{what}: {:?}", room.lock().unwrap().heard);
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let now = |t, chapter: Option<&str>| Now { track: Some(t), playing: true, position: 5., duration: None,
            book: chapter.map(|c| Reading { line: "a line".into(), chapter: Some(c.into()), rate: 1.5 }) };
        let is = |r: &Room, title: &str, detail: Value| r.live.as_ref().is_some_and(|l| l["title"] == title && l["detail"] == detail);
        writer.sync(&now(&song, None), false);
        until("a song", &|r| is(r, "Never Gonna", Value::Null));
        writer.sync(&now(&book, Some("One")), false);
        until("a book", &|r| is(r, "Alice", json!("One")));
        writer.sync(&now(&book, Some("Two")), false);
        until("its next chapter", &|r| is(r, "Alice", json!("Two")));
        writer.sync(&now(&episode, Some("Intro")), false);
        until("an episode", &|r| is(r, "Lighthouses", Value::Null) && r.live.as_ref().unwrap()["media"] == "podcast");
        writer.sync(&now(&book, Some("Two")), true);
        until("Listen Along", &|r| r.live.is_none());
        writer.sync(&now(&book, Some("Two")), false);
        until("the book again", &|r| is(r, "Alice", json!("Two")));
        writer.connection.paused = true;
        writer.sync(&now(&book, Some("Three")), false);
        until("Pause sharing", &|r| r.live.is_none());
        writer.connection.paused = false;
        writer.sync(&now(&book, Some("Four")), false);
        until("Resume", &|r| is(r, "Alice", json!("Four")));
        drop(writer);
        assert!(room.lock().unwrap().never_heard("Three"), "quitting takes it down");
    }
}
