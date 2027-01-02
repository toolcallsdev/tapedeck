//! Friends: what they listen to, playlists shared both ways, and jams. One module with one way in (`Msg`).
//!
//! In a jam the server holds the queue and the clock (`JamState`); this app shows that queue as its own, plays the
//! song it names, and keeps within a second of it. Every player button then asks the server instead of acting here
//! (`App::jam_takes`), so the controls, the queue panel and the media keys need no second version. Only Pause stops the
//! sound here first: a server that is gone gives no answer.

use crate::app::{App, Load, Message, RightPanel, Route, SIGNED_OUT, signed_out};
use crate::covers::{PX_SHELF, PX_SMALL};
use iced::Task;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tapedeck_core::{
    Error, Friends, JAM_DRIFT_SEEK_THRESHOLD_MS, JamCall, JamState, JamSyncAction, Jams, Person, Share, SharedList,
    Track, WithMe, compute_jam_sync_correction,
};

/// The friends list reloads this often while it can be seen.
pub const POLL_MS: u64 = 10_000;
/// Invitations are looked for on every poll, because whoever invites is waiting; the rest on every third.
const REST_EVERY: u32 = 3;
/// Hard-seek threshold (seconds) matching `JAM_DRIFT_SEEK_THRESHOLD_MS` (`450 ms`).
const SEEK_THRESHOLD_S: f64 = JAM_DRIFT_SEEK_THRESHOLD_MS / 1000.0;
/// After a jump, give the stream this long to fill before judging the clock again.
const SETTLE: Duration = Duration::from_secs(5);
/// Longest wait between tries when the server stops answering in a jam.
const RETRY_MAX_S: u64 = 15;
/// The most a jump aims ahead to make up for buffering.
const LAG_MAX_S: f64 = 4.0;

pub struct Jam {
    pub state: JamState,
    /// The smallest (our clock - the server's) seen: the answer that travelled fastest.
    offset_ms: f64,
    /// The queue item this app has loaded.
    turn: Option<i64>,
    corrected: Instant,
    fails: u32,
    /// The turn already reported as ended, and when: said once, and again only when nothing came of it.
    ended: Option<(i64, Instant)>,
    /// The music was stopped here only (the sleep timer, headphones gone, Pause). The jam goes on without this app until Play.
    held: bool,
    /// `held` by a Pause that was sent to everyone: it ends when the jam says that it is paused. A friend's server says so
    /// later than the answer, or never.
    pausing: bool,
    /// How far behind this player lands after a jump (it has to fill its buffer first), where it last jumped to, and
    /// how many corrections came in a row.
    lag: f64,
    sought: f64,
    strikes: u32,
    /// Last playback rate applied for invisible drift nudging (`0.97..=1.03`, `1.0` when held/idle).
    rate: f32,
    /// The question for news that is on its way. Asking again, or leaving, takes it back: there is never a second one.
    poll: Option<iced::task::Handle>,
}

impl Jam {
    /// Where the song should be now, in seconds.
    fn target(&self, now_ms: f64) -> f64 {
        let run = if self.state.paused { 0.0 } else { now_ms - self.offset_ms - self.state.server_now_ms };
        ((self.state.position_ms + run) / 1000.0).max(0.0)
    }
    pub fn host(&self) -> bool {
        self.state.role == "host"
    }
    /// How long to wait before judging the clock again: longer after each correction that did not hold.
    fn settle(&self) -> Duration {
        SETTLE * (1 << self.strikes.saturating_sub(1).min(3))
    }
    fn item(&self) -> Option<i64> {
        usize::try_from(self.state.index).ok().and_then(|i| self.state.queue.get(i)).map(|q| q.id)
    }
}

/// The most songs that go into a jam at once (it holds 500), and how many before the playing one come along.
const JAM_ADD: usize = 200;
const JAM_BEFORE: usize = 5;

/// The songs a new jam starts with, and which of them is playing. (Everything in the queue has a video id.)
fn jam_start(queue: &[Track], playing: Option<usize>) -> (Vec<Track>, usize) {
    let index = playing.unwrap_or(0);
    let from = index.saturating_sub(JAM_BEFORE);
    (queue.iter().skip(from).take(JAM_ADD).cloned().collect(), index - from)
}

/// A report that a song ended is repeated after this long when the jam has not moved on.
const ENDED_AGAIN: Duration = Duration::from_secs(5);

/// The open "Share playlist" card.
pub struct Sharing {
    pub pid: String,
    pub name: String,
    pub share: Load<Share>,
    pub people: Vec<Person>,
    pub busy: bool,
}

#[derive(Default)]
pub struct Social {
    pub friends: Load<Friends>,
    pub invites: Vec<JamCall>,
    /// Invites waved away: not offered again.
    waved: HashSet<String>,
    /// The jam that was just left: an answer that was on its way must not bring it back.
    left: Option<String>,
    /// The server has not answered yet that it was left.
    leaving: bool,
    /// The first answer about jams after a start or a sign-in has come.
    looked: bool,
    /// Id and name of a jam this account is in that does not play here, such as one begun on another device.
    pub elsewhere: Option<(String, String)>,
    /// Polls so far (see `REST_EVERY`).
    polls: u32,
    pub with_me: Vec<WithMe>,
    pub sharing: Option<Sharing>,
    /// A shared playlist opened by its code.
    pub open: Load<SharedList>,
    pub jam: Option<Jam>,
    /// Starting, joining or leaving a jam.
    pub busy: bool,
    /// What was last said about this device: song, playing, and where it was when.
    told: Option<(String, bool, f64, Instant)>,
    /// While the server counts a song on: the report that says it stopped.
    pub(crate) stopped: Option<Value>,
}

impl Social {
    pub fn jam_id(&self) -> Option<String> {
        self.jam.as_ref().map(|j| j.state.id.clone())
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    /// An answer asked for in session `.0`: dropped when someone else has signed in since.
    For(u64, Box<Msg>),
    Poll,
    Friends(Result<Friends, String>),
    ShareListening(bool),
    Listening(bool, Result<(), String>),
    WithMe(Result<Vec<WithMe>, String>),
    // Sharing a playlist
    OpenShare(String, String),
    CloseShare,
    People(Result<Vec<Person>, String>),
    Shared(String, Result<Share, String>),
    /// Copy a link: `true` for the invite to edit. It is made first when there is none.
    CopyShare(bool),
    CopyMade(String, bool, Result<Share, String>),
    SetPerson(String, Option<&'static str>),
    ToBackrooms,
    StopSharing,
    // A playlist someone shared
    List(String, Result<SharedList, String>),
    Keep,
    SaveCopy,
    Kept(Result<(String, &'static str), String>),
    LeaveList(String),
    LeftList(Result<(), String>),
    // Jams
    Jams(Result<Jams, String>),
    Start,
    Join(String),
    /// Listen on this device too, to the jam of `Social::elsewhere`.
    Here,
    Wave(String),
    Entered(bool, Result<JamState, String>),
    Polled(String, Result<JamState, String>),
    Again(String),
    Acted(Result<JamState, String>),
    /// The answer to Pause.
    Paused(Result<JamState, String>),
    GuestControl(bool),
    Kick(String),
    CopyInvite,
    InviteBackrooms,
    Leave,
    Left(bool, Result<(), String>),
}

fn words<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}
fn go(m: Msg) -> Message {
    Message::Social(Box::new(m))
}
/// As [`go`], for the answer to a request: it only counts in the session that asked.
fn back(session: u64, m: Msg) -> Message {
    go(Msg::For(session, Box::new(m)))
}
fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// The code in a link to a shared playlist or a jam, on any address (`…/#/shared/<code>`, `…/#/jam/<code>`) or from
/// the Backrooms (`https://thebackrooms.app/listen/jam/<code>`).
pub fn link(q: &str) -> Option<Link> {
    use tapedeck_core::backrooms::shared_code;
    if let Some((kind, code)) = q.trim().strip_prefix("https://thebackrooms.app/listen/").and_then(|r| r.split_once('/')) {
        return match kind {
            "jam" if shared_code(code, 12) => Some(Link::Jam(format!("br-{code}"))),
            "playlist" if shared_code(code, 22) => Some(Link::List(format!("br-{code}"))),
            _ => None,
        };
    }
    let (_, rest) = q.trim().split_once("#/")?;
    let (kind, code) = rest.split_once('/')?;
    let code: String = code.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
    match kind {
        _ if code.is_empty() => None,
        "shared" => Some(Link::List(code)),
        "jam" => Some(Link::Jam(code)),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    List(String),
    Jam(String),
}

/// Why a jam ended, in words.
pub fn over(reason: Option<&str>, name: &str) -> String {
    match reason {
        Some("host_left") => format!("{name} is over: the host ended it."),
        Some("host_lost") => format!("{name} is over: the host lost connection."),
        Some("removed") => format!("You were removed from {name}."),
        _ => format!("{name} is over."),
    }
}

impl App {
    /// This server has the social features and this is a person (agents and older servers don't).
    pub(crate) fn has_social(&self) -> bool {
        matches!(self.social.friends, Load::Ready(_)) && self.may().social
    }

    pub(crate) fn social_load(&self) -> Task<Message> {
        let s_ = self.session();
        let (a, b) = (self.client().clone(), self.client().clone());
        Task::batch([
            Task::perform(async move { a.friends().await.map_err(words) }, move |r| back(s_, Msg::Friends(r))),
            Task::perform(async move { b.shared_with_me().await.map_err(words) }, move |r| back(s_, Msg::WithMe(r))),
            self.jams_load(),
        ])
    }

    fn jams_load(&self) -> Task<Message> {
        let (s_, c) = (self.session(), self.client().clone());
        Task::perform(async move { c.jams().await.map_err(words) }, move |r| back(s_, Msg::Jams(r)))
    }

    pub(crate) fn shared_enter(&mut self, code: String) -> Task<Message> {
        let s_ = self.session();
        self.social.open = Load::Loading;
        let c = self.client().clone();
        let of = code.clone();
        Task::perform(async move { c.shared_list(&code).await.map_err(words) }, move |r| back(s_, Msg::List(of.clone(), r)))
    }

    /// Follow a pasted link to a shared playlist or a jam.
    pub(crate) fn open_social_link(&mut self, l: Link) -> Task<Message> {
        match l {
            Link::List(code) => self.update(Message::Go(Route::SharedList(code))),
            Link::Jam(code) => self.social_update(Msg::Join(code)),
        }
    }

    // ------------------------------------------------------------ saying what plays here

    /// Tell the server what this device plays when that changes: another song, play, pause, stop or a jump. Between
    /// those the server counts the position on by itself. Nobody here sees a book: the server is told so that a song paused on
    /// another device does not take its place in the Backrooms.
    pub(crate) fn social_tell(&mut self) -> Task<Message> {
        if !self.social.friends.ready().is_some_and(|f| f.sharing.server) {
            return Task::none();
        }
        let playing = self.audio_playing();
        let track = self.current_track().filter(|t| t.play_id().is_some()).cloned();
        let id = track.as_ref().and_then(|t| t.play_id()).unwrap_or_default().to_owned();
        let (at, rate) = (self.position(), f64::from(self.play_rate()));
        if let Some((was, was_playing, from, when)) = &self.social.told {
            let expected = if *was_playing { from + when.elapsed().as_secs_f64() * rate } else { *from };
            if *was == id && *was_playing == playing && (at - expected).abs() < 3.0 {
                return Task::none();
            }
        } else if id.is_empty() {
            return Task::none();
        }
        self.social.told = Some((id, playing, at, Instant::now()));
        let length = self.duration();
        let said = |paused: bool| {
            let (position, duration) = ((at * 1000.0) as i64, (length * 1000.0) as i64);
            match track.as_ref().map(|t| (t, &t.book)) {
                None => json!({ "now": null }),
                Some((_, Some(b))) => json!({ "now": null, "book": { "media": b.media(), "title": b.title, "author": b.author,
                    "position_ms": position, "duration_ms": duration, "rate": rate, "paused": paused } }),
                Some((t, None)) => json!({ "now": { "video_id": t.video_id, "title": t.title, "artist": t.artist_line(), "album": t.album, "cover": t.cover,
                    "position_ms": position, "duration_ms": duration, "paused": paused } }),
            }
        };
        // As paused, not `null`: that would also take down what another device of this person plays.
        self.social.stopped = (track.is_some() && playing).then(|| said(true));
        let body = said(!playing);
        let c = self.client().clone();
        Task::perform(async move { c.social_now(body).await.ok() }, |_| Message::Ignore)
    }

    /// The last report to send when the app ends in the middle of a song (`Client::social_now`). Without it the server
    /// counts the song on until it ends.
    pub fn stopped_report(&self) -> Option<&Value> {
        self.social.stopped.as_ref()
    }

    // ------------------------------------------------------------ jams

    /// In a jam, a player action goes to the server and comes back to everyone. `None`: not one of those.
    pub(crate) fn jam_takes(&mut self, m: &Message) -> Option<Task<Message>> {
        // A Pause still on its way to everyone: what is pressed after it is for everyone too.
        let pausing = self.social.jam.as_ref().is_some_and(|j| j.pausing);
        if matches!(m, Message::TogglePlay) && self.social.jam.as_ref().is_some_and(|j| j.held) {
            // Back from a pause on this device only.
            if self.audio_failed() {
                return Some(self.update(Message::RetryPlay));
            }
            self.jam_join();
            return Some(if pausing { self.jam_act(json!({ "type": "resume" })) } else { Task::none() });
        }
        let jam = self.social.jam.as_ref()?;
        if matches!(m, Message::TogglePlay) && !jam.state.paused {
            // It stops on this device at once. A guest who may not pause it for everyone leaves it at that.
            let asks = jam.state.can_control;
            let here = self.update(Message::Pause);
            if !asks {
                return Some(here);
            }
            if let Some(j) = &mut self.social.jam {
                j.pausing = true;
            }
            return Some(self.jam_ask(json!({ "type": "pause" }), Msg::Paused));
        }
        let (item, jam_held) = (jam.item(), jam.held);
        let id = |k: usize| jam.state.queue.get(k).map(|q| q.id);
        let act = match m {
            Message::TogglePlay => json!({ "type": "resume" }),
            Message::Next => json!({ "type": "next", "item": item }),
            Message::Prev => json!({ "type": "previous", "item": item }),
            Message::Seek(s) => {
                let s = *s;
                self.seek_here(s);
                if jam_held && !pausing {
                    return Some(Task::none());
                }
                return Some(self.jam_act(json!({ "type": "seek", "position_ms": (s * 1000.0) as i64 })));
            }
            Message::QueueJump(k) => json!({ "type": "play", "item": id(*k)? }),
            Message::QueueRemove(k) => json!({ "type": "remove", "item": id(*k)? }),
            Message::QueueMove(from, to) => json!({ "type": "move", "item": id(*from)?, "to": to }),
            Message::QueueClear | Message::ShuffleQueue | Message::Autoplay(_) | Message::CycleRepeat => {
                return Some(self.toast("In a jam everyone shares the queue.".into()));
            }
            _ => return None,
        };
        Some(self.jam_act(act))
    }

    /// Play a list from `i`: here, or for everyone in the jam.
    pub(crate) fn start_list(&mut self, tracks: &[Track], i: usize) -> Task<Message> {
        self.play_seq += 1;
        if self.social.jam.is_some() {
            self.jam_unhold();
            let list: Vec<Track> = tracks.iter().skip(i).filter(|t| t.video_id.is_some()).take(100).cloned().collect();
            return self.jam_act(json!({ "type": "play_now", "tracks": list }));
        }
        self.start_here(tracks, i)
    }

    pub(crate) fn jam_add(&mut self, tracks: &[Track], next: bool) -> Option<Task<Message>> {
        let jam = self.social.jam.as_ref()?;
        // Guests without control may still add, at the end.
        let next = next && jam.state.can_control;
        // One song that can't be played, or a list longer than a jam holds, would have all of them refused.
        let tracks: Vec<&Track> = tracks.iter().filter(|t| t.video_id.is_some()).take(JAM_ADD).collect();
        if tracks.is_empty() {
            return Some(self.toast("These songs can't be played right now.".into()));
        }
        Some(self.jam_act(json!({ "type": "add", "tracks": tracks, "next": next })))
    }

    fn jam_act(&mut self, action: Value) -> Task<Message> {
        self.jam_ask(action, Msg::Acted)
    }

    fn jam_ask(&mut self, action: Value, answer: fn(Result<JamState, String>) -> Msg) -> Task<Message> {
        let Some(jam) = &self.social.jam else { return Task::none() };
        let s_ = self.session();
        let (c, id) = (self.client().clone(), jam.state.id.clone());
        Task::perform(async move { c.jam_act(&id, action).await.map_err(words) }, move |r| back(s_, answer(r)))
    }

    /// The song here ended: tell the jam, which moves everybody on.
    pub(crate) fn jam_ended(&mut self) -> Task<Message> {
        let Some(j) = &mut self.social.jam else { return Task::none() };
        let Some(item) = j.item() else { return Task::none() };
        if j.held || j.ended.is_some_and(|(told, at)| told == item && at.elapsed() < ENDED_AGAIN) {
            return Task::none();
        }
        j.ended = Some((item, Instant::now()));
        self.jam_act(json!({ "type": "ended", "item": item }))
    }

    /// Paused on this device only (sleep timer, headphones gone, Pause): it stays paused whatever the jam does, until Play.
    pub(crate) fn jam_hold(&mut self) {
        self.jam_reset_rate();
        if let Some(j) = &mut self.social.jam {
            (j.held, j.pausing) = (true, false);
        }
    }

    fn jam_set_rate(&mut self, rate: f32) {
        if let Some(j) = &mut self.social.jam {
            if (j.rate - rate).abs() <= 1e-4 {
                return;
            }
            j.rate = rate;
        }
        if !self.books.player.on() {
            self.audio.set_speed(rate);
        }
    }

    pub(crate) fn jam_reset_rate(&mut self) {
        let changed = self.social.jam.as_mut().is_none_or(|j| {
            let was = j.rate;
            j.rate = 1.0;
            (was - 1.0).abs() > 1e-4
        });
        if changed && !self.books.player.on() {
            self.audio.set_speed(1.0);
        }
    }

    /// Play was pressed here: join the others where they are now.
    pub(crate) fn jam_join(&mut self) {
        self.jam_unhold();
        let Some(j) = self.social.jam.as_ref().filter(|j| j.item().is_some()) else { return };
        let (paused, target) = (j.state.paused, j.target(now_ms()));
        self.play_state(!paused);
        self.jam_seek(target);
    }

    /// A song was chosen here: it is meant to be heard here.
    pub(crate) fn jam_unhold(&mut self) {
        if let Some(j) = &mut self.social.jam {
            (j.held, j.pausing) = (false, false);
        }
    }

    fn jam_poll(&mut self) -> Task<Message> {
        let (s_, c) = (self.session(), self.client().clone());
        let Some(jam) = &mut self.social.jam else { return Task::none() };
        let (id, rev) = (jam.state.id.clone(), jam.state.rev);
        let of = id.clone();
        let (ask, handle) = Task::perform(async move { c.jam(&id, rev).await.map_err(words) }, move |r| back(s_, Msg::Polled(of.clone(), r))).abortable();
        jam.poll = Some(handle.abort_on_drop());
        ask
    }

    /// Take a new state of the jam: show its queue, load its song, follow its clock.
    /// Only entering a jam (`new`) makes one: a late answer must not bring back one that was left.
    fn jam_follow(&mut self, s: JamState, new: bool) -> Task<Message> {
        let offset = now_ms() - s.server_now_ms;
        let ended = s.state == "ended";
        if new && !ended {
            self.take_control(); // Listen Along would go on moving the player too
            self.disable_smart_repeat();
            self.play_seq += 1; // and a radio still on its way would play for everyone here
        }
        match &mut self.social.jam {
            Some(j) if j.state.id == s.id => {
                // An answer that took longer than one already here is older news.
                if s.rev < j.state.rev && !ended {
                    return Task::none();
                }
                j.offset_ms = j.offset_ms.min(offset);
                j.fails = 0;
                j.state = s;
                // Paused for everyone now, not only here: whoever presses Play starts it here too.
                if j.state.paused && j.pausing {
                    (j.held, j.pausing) = (false, false);
                }
            }
            slot if new => {
                *slot = Some(Jam {
                    state: s,
                    offset_ms: offset,
                    turn: None,
                    corrected: Instant::now(),
                    fails: 0,
                    ended: None,
                    held: false,
                    pausing: false,
                    lag: 0.0,
                    sought: -1.0,
                    strikes: 0,
                    rate: 1.0,
                    poll: None,
                });
            }
            _ => return Task::none(),
        }
        let Some(jam) = &self.social.jam else { return Task::none() };
        if ended {
            let said = over(jam.state.reason.as_deref(), &jam.state.name);
            self.jam_reset_rate();
            self.social.jam = None;
            self.queue_unmirror();
            return self.toast(said);
        }
        let item = jam.item();
        let playing_id = self.current_track().and_then(|t| t.video_id.clone());
        let index = usize::try_from(jam.state.index).ok();
        let next_id = index.and_then(|i| jam.state.queue.get(i)).and_then(|q| q.track.video_id.clone());
        // The same turn, or the first state of a jam started from the song that already plays here.
        let same = item.is_some() && (item == jam.turn || (jam.turn.is_none() && playing_id.is_some() && playing_id == next_id));
        let tracks: Vec<Track> = jam.state.queue.iter().map(|q| q.track.clone()).collect();
        let (paused, target) = (jam.state.paused || jam.held, jam.target(now_ms()) + if jam.state.paused { 0.0 } else { jam.lag });
        // Someone pressed Play after a pause: one that broke off here is loaded again.
        let same = same && (paused || self.audio_playing() || !self.audio_failed());
        let name = jam.state.name.clone();
        if let Some(j) = &mut self.social.jam {
            j.turn = item;
        }
        if !same || paused {
            self.jam_reset_rate();
        }
        self.set_playing_from(Some(name));
        // Nobody's name on a song: it was on the host's list or Autoplay picked it. The jam doesn't say which.
        let load = self.queue_mirror(tracks, index, HashSet::new(), same, paused);
        if item.is_some() {
            self.play_state(!paused);
            // A new turn starts where the others are. In the same turn only a real jump (someone moved the seek bar) is
            // followed at once; small drift is `jam_tick`'s.
            if !same || (self.position() - target).abs() > SEEK_THRESHOLD_S + LAG_MAX_S || paused {
                self.jam_seek(target);
            }
        }
        load
    }

    fn jam_seek(&mut self, to: f64) {
        self.jam_reset_rate();
        self.seek_here(to);
        if let Some(j) = &mut self.social.jam {
            j.corrected = Instant::now();
            j.sought = to;
        }
    }

    /// Each tick in a jam: converge invisibly via `±3%` playback-rate nudging for `80..=450 ms` drift,
    /// restoring `1.0x` inside `< 80 ms` and hard-seeking only beyond `450 ms` (with settle window).
    pub(crate) fn jam_tick(&mut self) {
        let (playing, at, end) = (self.audio_playing(), self.position(), self.duration());
        let expected_s = {
            let Some(j) = &self.social.jam else { return };
            if j.held || j.state.paused || !playing {
                None
            } else if at <= 0.0 || j.corrected.elapsed() < j.settle() {
                return;
            } else if (at - j.sought).abs() < 0.2 && j.corrected.elapsed() < 4 * j.settle() {
                // Still filling its buffer after the last jump: another jump would only start that over.
                return;
            } else {
                Some(j.target(now_ms()))
            }
        };
        let Some(expected_s) = expected_s else {
            self.jam_reset_rate();
            return;
        };
        match compute_jam_sync_correction(at * 1000.0, expected_s * 1000.0) {
            JamSyncAction::Hold => {
                if let Some(j) = &mut self.social.jam {
                    j.strikes = 0;
                }
                self.jam_set_rate(1.0);
            }
            JamSyncAction::NudgeRate(rate) => {
                if let Some(j) = &mut self.social.jam {
                    j.strikes = 0;
                }
                self.jam_set_rate(rate);
            }
            JamSyncAction::Seek(target_s) => {
                let to = {
                    let Some(j) = &mut self.social.jam else { return };
                    let behind = expected_s - at;
                    j.strikes += 1;
                    j.lag = (j.lag + behind).clamp(0.0, LAG_MAX_S);
                    target_s + j.lag
                };
                self.jam_reset_rate();
                if end <= 0.0 || to < end - 1.0 {
                    self.jam_seek(to);
                }
            }
        }
    }

    // ------------------------------------------------------------ messages

    pub(crate) fn social_update(&mut self, m: Msg) -> Task<Message> {
        let s_ = self.session();
        let c = self.client().clone();
        match m {
            Msg::For(session, m) => if session == s_ { self.social_update(*m) } else { Task::none() },
            Msg::Poll => {
                self.social.polls = self.social.polls.wrapping_add(1);
                if !self.social.leaving {
                    self.social.left = None; // asked from here on, an answer with that jam means it was joined again elsewhere
                }
                if self.social.polls % REST_EVERY == 0 { Task::batch([self.social_load(), self.follow_playlists()]) } else { self.jams_load() }
            }
            Msg::Friends(Ok(f)) => {
                let songs: Vec<Track> = f.friends.iter().map(|x| x.track.clone()).collect();
                let faces: Vec<Track> = f.friends.iter().filter(|x| x.avatar.is_some()).map(|x| Track { cover: x.avatar.clone(), ..Default::default() }).collect();
                self.social.friends = Load::Ready(f);
                self.relayout_home();
                Task::batch([self.want_covers(songs.iter(), PX_SHELF, false), self.want_covers(songs.iter(), PX_SMALL, false), self.want_covers(faces.iter(), PX_SHELF, false)])
            }
            // An older server, or an agent: the features stay out of sight. A hiccup keeps what is shown.
            Msg::Friends(Err(e)) => {
                if !self.has_social() {
                    self.social.friends = Load::Failed(e);
                }
                Task::none()
            }
            Msg::ShareListening(on) => {
                if let Load::Ready(f) = &mut self.social.friends {
                    f.sharing.server = on;
                }
                self.social.told = None;
                self.social.stopped = None;
                Task::perform(async move { c.share_listening(on).await.map(|_| ()).map_err(words) }, move |r| back(s_, Msg::Listening(on, r)))
            }
            Msg::Listening(on, Ok(())) => {
                let said = if on { "People on this server see what you play from now on." } else { "Nobody sees what you play now." };
                self.toast(said.into())
            }
            Msg::Listening(on, Err(e)) => {
                if let Load::Ready(f) = &mut self.social.friends {
                    f.sharing.server = !on;
                }
                self.toast(format!("Not changed: {e}"))
            }
            Msg::WithMe(r) => {
                if let Ok(l) = r {
                    let covers: Vec<Track> = l.iter().flat_map(|w| w.covers.iter().take(4)).map(|c| Track { cover: Some(c.clone()), ..Default::default() }).collect();
                    self.social.with_me = l;
                    return self.want_covers(covers.iter(), PX_SHELF, false);
                }
                Task::none()
            }

            Msg::OpenShare(pid, name) => {
                self.close_menus();
                self.social.sharing = Some(Sharing { pid: pid.clone(), name, share: Load::Loading, people: Vec::new(), busy: false });
                let c2 = c.clone();
                let of = pid.clone();
                Task::batch([
                    Task::perform(async move { c.share(&pid).await.map_err(words) }, move |r| back(s_, Msg::Shared(of.clone(), r))),
                    Task::perform(async move { c2.people().await.map_err(words) }, move |r| back(s_, Msg::People(r))),
                ])
            }
            Msg::CloseShare => {
                self.social.sharing = None;
                Task::none()
            }
            Msg::People(r) => {
                if let (Some(s), Ok(l)) = (&mut self.social.sharing, r) {
                    let faces: Vec<Track> = l.iter().filter(|x| x.avatar.is_some()).map(|x| Track { cover: x.avatar.clone(), ..Default::default() }).collect();
                    s.people = l;
                    return self.want_covers(faces.iter(), PX_SHELF, true);
                }
                Task::none()
            }
            Msg::Shared(pid, r) => {
                let Some(s) = self.social.sharing.as_mut().filter(|s| s.pid == pid) else { return Task::none() };
                s.busy = false;
                match r {
                    Ok(v) => {
                        s.share = Load::Ready(v);
                        Task::none()
                    }
                    Err(e) if matches!(s.share, Load::Ready(_)) => self.toast(e),
                    Err(e) => {
                        s.share = Load::Failed(e);
                        Task::none()
                    }
                }
            }
            Msg::CopyShare(edit) => {
                let Some(s) = &self.social.sharing else { return Task::none() };
                // An invite is asked for each time: that starts its 7 days again.
                let have = s.share.ready().and_then(|v| v.link.as_ref()).filter(|_| !edit);
                if let Some(l) = have {
                    return self.copy_link(&l.path.clone(), "Link copied");
                }
                let pid = s.pid.clone();
                let role = if edit { "editor" } else { "viewer" };
                let of = pid.clone();
                Task::perform(async move { c.share_with(&pid, json!({ "role": role })).await.map_err(words) }, move |r| back(s_, Msg::CopyMade(of.clone(), edit, r)))
            }
            Msg::CopyMade(pid, edit, Ok(v)) => {
                // Its card was closed: the clipboard is not for a link nobody waits for.
                let Some(s) = self.social.sharing.as_mut().filter(|s| s.pid == pid) else { return Task::none() };
                let made = if edit { v.invite.clone() } else { v.link.clone() };
                s.share = Load::Ready(v);
                let said = if edit { "Invite copied. It works for 7 days." } else { "Link copied" };
                made.map_or_else(Task::none, |l| self.copy_link(&l.path, said))
            }
            Msg::CopyMade(_, _, Err(e)) => self.toast(e),
            Msg::SetPerson(who, role) => self.share_change(|c, pid| async move { c.share_person(&pid, &who, role).await }),
            Msg::ToBackrooms => self.share_change(|c, pid| async move { c.share_with(&pid, json!({ "to": "backrooms", "friends": null })).await }),
            Msg::StopSharing => self.share_change(|c, pid| async move { c.stop_sharing(&pid).await }),

            Msg::List(code, r) => {
                if self.route_is_shared(&code) {
                    self.social.open = r.map_or_else(Load::Failed, Load::Ready);
                    let songs: Vec<Track> = self.social.open.ready().map_or(Vec::new(), |l| l.tracks.clone());
                    let hero = songs.first().and_then(|t| t.cover.clone());
                    return Task::batch([self.want_cover(hero, crate::covers::PX_LARGE), self.want_covers(songs.iter().take(40), PX_SMALL, true)]);
                }
                Task::none()
            }
            Msg::Keep => {
                let Some(l) = self.social.open.ready() else { return Task::none() };
                let code = l.code.clone();
                Task::perform(async move { c.join_shared(&code).await.map(|id| (id, "Added to Your Library")).map_err(words) }, move |r| back(s_, Msg::Kept(r)))
            }
            Msg::SaveCopy => {
                let Some(l) = self.social.open.ready() else { return Task::none() };
                let code = l.code.clone();
                Task::perform(async move { c.copy_shared(&code).await.map(|p| (p.id, "Saved as your own playlist")).map_err(words) }, move |r| back(s_, Msg::Kept(r)))
            }
            Msg::Kept(Ok((id, said))) => {
                let lists = self.reload_playlists();
                Task::batch([self.update(Message::Go(Route::MyPlaylist(id))), lists, self.social_load(), self.toast(said.into())])
            }
            Msg::Kept(Err(e)) => self.toast(e),
            Msg::LeaveList(pid) => Task::perform(async move { c.leave_shared(&pid).await.map(|_| ()).map_err(words) }, move |r| back(s_, Msg::LeftList(r))),
            Msg::LeftList(Ok(())) => {
                let home = self.update(Message::Go(Route::Discover));
                Task::batch([home, self.social_load(), self.toast("Removed from Your Library".into())])
            }
            Msg::LeftList(Err(e)) => self.toast(e),

            Msg::Jams(Ok(j)) => {
                self.social.invites = j.invites.into_iter().filter(|i| !self.social.waved.contains(&i.code)).collect();
                let first = !std::mem::replace(&mut self.social.looked, true);
                let jam = j.jam.filter(|s| self.social.jam.is_none() && s.state != "ended" && self.social.left.as_ref() != Some(&s.id));
                match jam {
                    // Starting or joining one: that answer says which jam it is, and until then the panel stays as it is.
                    _ if self.social.busy => Task::none(),
                    // Another start of the app: go on with it when nothing plays here. Any other time it was begun on
                    // another device, and playing it here is this person's to choose.
                    Some(s) if first && self.current_track().is_none() => self.social_update(Msg::Entered(false, Ok(s))),
                    jam => {
                        self.social.elsewhere = jam.map(|s| (s.id, s.name));
                        Task::none()
                    }
                }
            }
            // Asked every 10 seconds, also while nothing plays: the first to hear that the session is over.
            Msg::Jams(Err(e)) if signed_out(&e) => self.session_over(SIGNED_OUT),
            Msg::Jams(Err(_)) => Task::none(),
            Msg::Start if self.book_on().is_some() => self.toast("Jams play music. Play a song first".into()),
            Msg::Start => {
                if self.social.jam.is_some() || std::mem::replace(&mut self.social.busy, true) {
                    return Task::none();
                }
                let (songs, index) = jam_start(self.queue_tracks(), self.current_index());
                let (at, paused) = (self.position() * 1000.0, !self.audio_playing());
                Task::perform(async move { c.start_jam(&songs, index, at, paused).await.map_err(words) }, move |r| back(s_, Msg::Entered(true, r)))
            }
            Msg::Join(code) if self.social.jam.as_ref().is_some_and(|j| j.state.invite.as_ref().is_some_and(|i| i.code == code)) => self.open_right(RightPanel::Friends),
            Msg::Join(code) => {
                if std::mem::replace(&mut self.social.busy, true) {
                    return Task::none();
                }
                self.social.left = None;
                self.social.invites.retain(|i| i.code != code);
                Task::perform(async move { c.join_jam(&code).await.map_err(words) }, move |r| back(s_, Msg::Entered(false, r)))
            }
            Msg::Here => {
                let Some((id, _)) = self.social.elsewhere.clone() else { return Task::none() };
                if std::mem::replace(&mut self.social.busy, true) {
                    return Task::none();
                }
                // No rev is -1, so the answer comes at once: where the jam is now.
                let state = async move {
                    match c.jam(&id, -1).await {
                        Ok(s) if s.state == "ended" => Err(over(s.reason.as_deref(), &s.name)),
                        r => r.map_err(words),
                    }
                };
                Task::perform(state, move |r| back(s_, Msg::Entered(false, r)))
            }
            Msg::Wave(code) => {
                self.social.invites.retain(|i| i.code != code);
                self.social.waved.insert(code);
                Task::none()
            }
            Msg::Entered(started, r) => {
                self.social.busy = false;
                match r {
                    Ok(s) => {
                        self.social.elsewhere = None;
                        let left_out = s.left_out;
                        let follow = self.jam_follow(s, true);
                        let said = match (started, left_out) {
                            (true, 0) => "Your jam has started. Invite people with its link.".to_owned(),
                            (true, n) => format!("Your jam has started. {n} hidden song{} stayed out.", if n == 1 { "" } else { "s" }),
                            (false, _) => format!("You joined {}", self.social.jam.as_ref().map_or("the jam", |j| j.state.name.as_str())),
                        };
                        // The jam's card: who is here, and the link to invite more.
                        let panel = self.open_right(RightPanel::Friends);
                        Task::batch([follow, self.jam_poll(), panel, self.toast(said)])
                    }
                    // It may be over, or this account is in another one: look again, so the panel shows what is true.
                    Err(e) => Task::batch([self.toast(e), self.jams_load()]),
                }
            }
            Msg::Polled(id, _) if self.social.jam.as_ref().is_none_or(|j| j.state.id != id) => Task::none(),
            Msg::Polled(_, Ok(s)) => {
                let follow = self.jam_follow(s, false);
                Task::batch([follow, self.jam_poll()])
            }
            Msg::Polled(_, Err(e)) if signed_out(&e) => self.session_over(SIGNED_OUT),
            Msg::Polled(id, Err(e)) => {
                // The last one: they may not use jams any more (a 403).
                if e.contains("not found") || e.contains("not in") || e.contains("let you use jams") {
                    self.jam_reset_rate();
                    self.social.jam = None;
                    self.queue_unmirror();
                    return self.toast("That jam is over.".into());
                }
                let fails = self.social.jam.as_mut().map_or(0, |j| {
                    j.fails += 1;
                    j.fails
                });
                // The queue already here keeps playing meanwhile.
                let wait = (1u64 << fails.min(4).saturating_sub(1)).min(RETRY_MAX_S);
                Task::perform(async move { tokio::time::sleep(Duration::from_secs(wait)).await }, move |()| back(s_, Msg::Again(id.clone())))
            }
            Msg::Again(id) if self.social.jam.as_ref().is_some_and(|j| j.state.id == id) => self.jam_poll(),
            Msg::Again(_) => Task::none(),
            Msg::Acted(Ok(s)) | Msg::Paused(Ok(s)) => self.jam_follow(s, false),
            Msg::Paused(Err(e)) => {
                if let Some(j) = &mut self.social.jam {
                    j.pausing = false; // the others play on: this pause is only for here
                }
                self.toast(e)
            }
            Msg::Acted(Err(e)) => self.toast(e),
            Msg::GuestControl(on) => self.jam_act(json!({ "type": "guest_control", "on": on })),
            Msg::Kick(p) => self.jam_act(json!({ "type": "kick", "person": p })),
            Msg::CopyInvite => {
                let Some(i) = self.social.jam.as_ref().and_then(|j| j.state.invite.clone()) else { return Task::none() };
                match i.url {
                    Some(url) => Task::batch([iced::clipboard::write(url), self.toast("Backrooms invite copied".into())]),
                    None => self.copy_link(&i.path, "Invite copied"),
                }
            }
            Msg::InviteBackrooms => {
                let Some(jam) = &self.social.jam else { return Task::none() };
                let id = jam.state.id.clone();
                Task::perform(async move { c.jam_invite(&id, json!({ "to": "backrooms" })).await.map_err(words) }, move |r| back(s_, Msg::Acted(r)))
            }
            Msg::Leave => {
                self.jam_reset_rate();
                let Some(jam) = self.social.jam.take() else { return Task::none() };
                self.queue_unmirror();
                let (id, host) = (jam.state.id.clone(), jam.host());
                self.social.left = Some(id.clone());
                self.social.leaving = true;
                let leave = async move {
                    match c.leave_jam(&id).await {
                        // 404: it is over, or this person is out of it, already.
                        Ok(_) | Err(Error::NotFound | Error::Said(404, _)) => Ok(()),
                        Err(e) => Err(words(e)),
                    }
                };
                Task::perform(leave, move |r| back(s_, Msg::Left(host, r)))
            }
            Msg::Left(host, Ok(())) => {
                self.social.leaving = false;
                self.toast(if host { "You ended the jam for everyone." } else { "You left the jam." }.into())
            }
            Msg::Left(_, Err(e)) => {
                self.social.leaving = false;
                self.social.left = None; // so the next poll leads back to it
                self.toast(format!("You are still in the jam: {e}"))
            }
        }
    }

    fn share_change<F>(&mut self, f: impl FnOnce(tapedeck_core::Client, String) -> F) -> Task<Message>
    where
        F: Future<Output = Result<Share, tapedeck_core::Error>> + Send + 'static,
    {
        let (c, session) = (self.client().clone(), self.session());
        let Some(s) = &mut self.social.sharing else { return Task::none() };
        if std::mem::replace(&mut s.busy, true) {
            return Task::none();
        }
        let s_ = session;
        let of = s.pid.clone();
        let work = f(c, s.pid.clone());
        Task::perform(async move { work.await.map_err(words) }, move |r| back(s_, Msg::Shared(of.clone(), r)))
    }

    /// The link to `path` for someone else. This computer's own server is asked over 127.0.0.1, which opens nothing
    /// anywhere else: they get its address on the network. `false`: none is known, so it works here only.
    pub(crate) fn link_to(&self, path: &str) -> (String, bool) {
        let out = self.phone_address();
        let base = out.clone().unwrap_or_else(|| self.client().url("", &[]).to_string());
        (format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/')), out.is_some())
    }

    /// Put the link to `path` on the clipboard.
    fn copy_link(&mut self, path: &str, said: &str) -> Task<Message> {
        let (link, out) = self.link_to(path);
        let said = if out { said.to_owned() } else { "Copied, but this link only opens on this computer.".to_owned() };
        Task::batch([iced::clipboard::write(link), self.toast(said)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_to_lists_and_jams_are_read_on_any_address() {
        assert_eq!(link("http://192.168.1.5:4540/#/shared/AbC-12_x"), Some(Link::List("AbC-12_x".into())));
        assert_eq!(link("https://music.example.com/#/jam/K7QMZ2XH4PNA?x=1"), Some(Link::Jam("K7QMZ2XH4PNA".into())));
        assert_eq!(link("https://thebackrooms.app/listen/jam/K7QMZ2XH4PNA"), Some(Link::Jam("br-K7QMZ2XH4PNA".into())));
        assert_eq!(link(" https://thebackrooms.app/listen/playlist/abcdefghijk-lmnop_qrst"), Some(Link::List("br-abcdefghijk-lmnop_qrst".into())));
        for no in ["https://thebackrooms.app/listen/bob/K7QMZ2XH4PNA", "https://thebackrooms.app/listen/jam/short", "https://music.youtube.com/playlist?list=PL1", "http://h/#/shared/", "http://h/#/library/x", "jam"] {
            assert_eq!(link(no), None, "{no}");
        }
    }

    /// A list may hold a song twice: the jam goes on from the copy that plays, not from the first one.
    #[test]
    fn a_jam_starts_at_the_copy_that_plays() {
        let song = |i: usize| Track { video_id: Some(if i == 39 { "v2".into() } else { format!("v{i}") }), ..Default::default() };
        let queue: Vec<Track> = (0..50).map(song).collect();
        for (playing, first) in [(39, "v34"), (2, "v0")] {
            let (songs, index) = jam_start(&queue, Some(playing));
            let ids: Vec<&str> = songs.iter().filter_map(|t| t.video_id.as_deref()).collect();
            assert_eq!((ids[0], ids[index], ids[index + 1]), (first, "v2", format!("v{}", playing + 1).as_str()));
        }
        assert_eq!(jam_start(&[], None).1, 0);
    }

    #[test]
    fn the_jams_clock_runs_from_the_fastest_answer() {
        let s = JamState { position_ms: 10_000.0, server_now_ms: 1_000_000.0, ..Default::default() };
        let mut j = Jam { state: s, offset_ms: 500.0, turn: None, corrected: Instant::now(), fails: 0, ended: None, held: false, pausing: false, lag: 0.0, sought: 0.0, strikes: 0, rate: 1.0, poll: None };
        // 3 s after the server said 10 s, on a clock 500 ms ahead of it.
        assert_eq!(j.target(1_003_500.0), 13.0);
        j.state.paused = true;
        assert_eq!(j.target(1_003_500.0), 10.0);
        // Corrections that don't hold come further and further apart.
        let waits: Vec<u64> = (0..6).map(|n| { j.strikes = n; j.settle().as_secs() }).collect();
        assert_eq!(waits, [5, 5, 10, 20, 40, 40]);
    }
}
