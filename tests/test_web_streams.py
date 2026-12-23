"""Web player: what happens to a song whose stream fails, breaks off or runs dry. The player's functions run in node as
app.js has them, against an <audio> that does what Chromium's and WebKit's did when their streams were cut."""
import json
import re
import subprocess

import pytest
from test_web_bughunt import APP, NODE, const, fn, listeners, media_actions

pytestmark = pytest.mark.skipif(not NODE, reason="node is not installed")
engines = pytest.mark.parametrize("engine", ["chromium", "webkit"])


# A stream that can't be loaded: error 4, play() is refused and asks for nothing. A song cut off half way: Chromium gives
# error 2 and then only pretends to play; WebKit has no error, just a song that ran dry. Chromium pauses a failed song by
# itself (the "pause" event comes after "error"), WebKit leaves `paused` false. Only a new src gets either going again.
PAGE = """
const server = { up: true, proxy: false, song: true }, streams = [], toasts = [];
const turns = async (n) => { for (let k = 0; k < n; k++) await new Promise((r) => setImmediate(r)); };
class Media {
  constructor() { Object.assign(this, { on: {}, paused: true, error: null, readyState: 0, currentTime: 0, duration: NaN, ended: false, volume: 0.5, waiting: [], url: "", dead: false }); }
  addEventListener(name, f, o = {}) { (this.on[name] ||= []).push({ f, once: o.once }); }
  removeEventListener(name, f) { this.on[name] = (this.on[name] || []).filter((x) => x.f !== f); }
  tell(name) { for (const x of [...(this.on[name] || [])]) { if (x.once) this.removeEventListener(name, x.f); x.f({ type: name }); } }
  later(name) { setImmediate(() => this.tell(name)); }
  refuse(name) { for (const w of this.waiting.splice(0)) w.no(Object.assign(new Error(name), { name })); }
  fail(code) {
    this.error = { code };
    if (ENGINE === "chromium" && !this.paused) { this.paused = true; this.later("pause"); }
    this.tell("error");
  }
  get src() { return this.url; }
  set src(url) {
    this.refuse("AbortError");
    Object.assign(this, { url, paused: true, error: null, readyState: 0, currentTime: 0, duration: NaN, ended: false, dead: false });
    streams.push(url);
    const mine = streams.length;
    turns(5).then(() => {
      if (mine !== streams.length) return;
      if (!server.up || !server.song) { this.fail(4); return this.refuse("NotSupportedError"); }
      Object.assign(this, { readyState: 4, duration: 200 });
      this.tell("loadedmetadata"); this.tell("canplay");
      if (!this.paused) { this.waiting.splice(0).forEach((w) => w.yes()); this.tell("playing"); }
    });
  }
  play() {
    if (this.error && this.error.code === 4) return Promise.reject(Object.assign(new Error("no supported source"), { name: "NotSupportedError" }));
    if (this.paused) { this.paused = false; this.later("play"); this.later(this.readyState > 2 ? "playing" : "waiting"); }
    return this.readyState > 2 ? Promise.resolve() : new Promise((yes, no) => this.waiting.push({ yes, no }));
  }
  pause() { if (!this.paused) { this.paused = true; this.refuse("AbortError"); this.later("pause"); } }
  // The connection is cut: the song plays what it has loaded, and once that is over it stops.
  cut() { this.dead = true; this.tell("stalled"); }
  runDry() { if (ENGINE === "chromium") return this.fail(2); this.readyState = 2; this.tell("waiting"); }
  get sounds() { return !this.paused && !this.error && this.readyState > 2; }
}
const audio = new Media();
const settle = () => turns(20);
// The 5-second health check runs when the test says so, and the clock can be moved on.
const timers = new Map(), realNow = Date.now;
let timerId = 0, ahead = 0;
const setInterval = (f) => { timers.set(++timerId, f); return timerId; }, clearInterval = (id) => timers.delete(id);
const fiveSeconds = async () => { for (const f of [...timers.values()]) f(); await settle(); };
Date.now = () => realNow() + ahead;
let healths = 0;
const fetch = async (path, { body } = {}) => {
  if (path === "/api/health") healths += 1;
  if (path.startsWith("/api/jams/")) return askJam(path, body);
  if (server.refuses && path !== "/api/health") return { ok: false, status: 502, json: async () => ({ error: "YouTube refused" }) };
  if (server.up) return { ok: true, status: 200, json: async () => (path === "/api/health" ? { name: "tapedeck", host: "mac" } : []) };
  if (server.proxy) return { ok: false, status: 502, json: async () => JSON.parse("") };  // Tailscale Serve answers for it: an empty 502
  throw new TypeError("Failed to fetch");
};
const goesAway = async (at) => { audio.currentTime = at; server.up = false; audio.cut(); await settle(); };
const comesBack = async () => { server.up = true; await fiveSeconds(); };
// The rest of the page.
let TOKEN = "maya", HOST = "", healthTimer = null, healthInFlight = null, pages = 0;
const SHUFFLE = false, REPEAT = "off", AUTO_ADVANCE_MS = 15000, SLEEP_FADE_MS = 10000, SLEEP = { at: 0, endOfSong: false, from: null };
const handoff = { following: false, detach() {} };
const banner = { hidden: true }, app = { hidden: false }, broken = { on: false };
const $ = (s) => (s === "#app" ? app : banner), view = { querySelector: () => (broken.on ? {} : null) }, did = {};
Object.defineProperty(globalThis, "navigator", { configurable: true, value: { onLine: true, mediaSession: { setActionHandler: (n, f) => { did[n] = f; } } } });
globalThis.localStorage = { setItem() {} };
Object.assign(globalThis, { CHECK: null, books: { on: false, leave() {} }, isBook: () => false, bookKeys() {}, spot: () => audio.currentTime || 0, seekTo(s) { audio.currentTime = s; } });  // no book plays
globalThis.document = { body: { classList: { toggle() {} } }, querySelectorAll: () => [] };
let button = "Play";
const setPlayIcon = (on) => { button = on ? "Pause" : "Play"; }, updateProgressDisplay = () => ({ c: audio.currentTime, d: audio.duration });
const nothing = () => {}, renderNow = nothing, renderQueue = nothing, syncPosition = nothing, reportNow = nothing, setPlaybackState = nothing, offlineBannerText = nothing;
const ME = {}, loadPlaylists = nothing, loadLibrary = nothing, loadBackrooms = async () => {};  // asked again once the server is back
const route = () => { pages += 1; }, toast = (m) => toasts.push(m), streamUrl = (id) => "/api/stream/" + id;
const album = ["Harbour", "Lantern", "Meadow"].map((title) => ({ title, video_id: title.toLowerCase().padEnd(11, "0"), artists: ["Juno Vale"] }));
const now = () => ({ sounds: audio.sounds, at: audio.currentTime });
"""


NO_JAM = "const jam = { on: false, hold() {}, pausedOutside() {} };"


def page(engine: str, js: str, more: str = "", jam: str = NO_JAM):
    """Run `js` (it ends in `return <answer>;`) on a page where an album has just started to play."""
    app = "\n".join([
        f"const ENGINE = {json.dumps(engine)};", PAGE, re.search(r"^const P = .*$", APP.read_text(), re.MULTILINE).group(0).replace("!autoplayOn()", "true"), jam,
        *(const(n) for n in ("current", "stopHere", "togglePlay", "isNow", "newChoice")), re.search(r"^const reachable = .*?^};$", APP.read_text(), re.MULTILINE | re.DOTALL).group(0),
        *(fn(n) for n in ("api", "event", "plainError", "recordSkip", "leaveCurrent", "load", "setList", "playList", "topUp", "next", "prev",
                          "streamTrouble", "setOffline", "health", "resumeStopped", "playAgain", "checkHealth", "endSleep", "sleepNow", "sleepTick")),
        listeners("play", "pause", "playing", "waiting", "timeupdate", "error", "stalled"), media_actions(), more,
        "(async () => {", js, "})().then((got) => console.log(JSON.stringify(got)));"])
    out = subprocess.run([NODE, "-e", app], capture_output=True, text=True, timeout=20, check=False)
    assert out.returncode == 0, out.stderr
    return json.loads(out.stdout)


START = 'playList(album, 0, "Night Ferry"); await settle();'
PRESS = {  # the big button (Space presses it too), the lock screen, the song's row, an album's button
    "button": "togglePlay()",
    "lock screen": "did.play()",
    "row": "row.onclick({ target: { closest: () => null } })",
    "album": "play.onclick({ stopPropagation() {} })",
}
ROWS = """
const h = (tag, attrs, ...kids) => ({ ...attrs, kids: kids.flat() }), icon = nothing, bars = nothing, playGlyph = nothing, art = nothing, heart = nothing, addButton = nothing;
const artistLink = nothing, albumLink = nothing, artistsOf = nothing, allowed = () => false, onRight = nothing, fmt = nothing, noButton = nothing;
const row = songs(album, { from: "Night Ferry", head: false }).kids.flat().find((x) => x && x["data-vid"] === album[0].video_id);
const play = playButton("Night Ferry", () => !!current() && P.from === "Night Ferry", () => playList(album, 0, "Night Ferry"));
"""


@engines
@pytest.mark.parametrize("what", PRESS)
def test_play_asks_again_for_a_song_that_failed(engine, what):
    got = page(engine, "server.song = false;" + START + f"""
    const failed = {{ button, sounds: audio.sounds }};  // YouTube refused for a moment
    server.song = true;
    {PRESS[what]}; await settle();
    return {{ failed, asked: streams.length, title: current().title, ...now() }};
    """, fn("songs") + fn("playButton") + ROWS)
    assert got == {"failed": {"button": "Play", "sounds": False}, "asked": 2, "title": "Harbour", "sounds": True, "at": 0}


@engines
def test_play_takes_a_song_that_broke_off_from_where_it_was(engine):
    got = page(engine, START + """
    audio.currentTime = 100; audio.fail(2); await settle();  // the server is up: YouTube dropped the song half way
    server.song = false; togglePlay(); await settle();       // the first try fails too
    server.song = true; togglePlay(); await settle();
    return now();
    """)
    assert got == {"sounds": True, "at": 100}


def test_the_word_about_a_failure_does_not_stop_a_second_try():
    got = page("chromium", """
    let answer;
    healthInFlight = new Promise((r) => { answer = r; });  // whether the server is there takes a moment to find out
    server.song = false;""" + START + """
    server.song = true; togglePlay(); await settle();
    answer({}); await settle();
    return now();
    """)
    assert got == {"sounds": True, "at": 0}


# The server goes away half way through a song, and the song breaks off.
BREAKS_OFF = START + "await goesAway(100); audio.fail(2); await settle();"


@engines
def test_a_song_that_broke_off_goes_on_by_itself_when_the_server_is_back(engine):
    assert page(engine, BREAKS_OFF + "await comesBack(); return now();") == {"sounds": True, "at": 100}


PAUSES = {
    "button": BREAKS_OFF + 'if (button === "Pause") togglePlay(); else did.pause();',  # Chromium's button says Play by then
    "lock screen": BREAKS_OFF + "did.pause();",
    "stop on the headphones": BREAKS_OFF + "did.stop();",
    "headphones taken out": START + "await goesAway(100); audio.readyState = 2; audio.tell('waiting'); await settle(); audio.pause();",  # the phone pauses it
    "a first song that was only put ready": "server.up = false; setList(album, 0, '', false);",
    "a song that never started": "server.up = false;" + START + "did.pause();",
    "while asking for the server": START + """
        let answer;
        healthInFlight = new Promise((r) => { answer = r; }).finally(() => { healthInFlight = null; });
        await goesAway(100); audio.fail(2); did.pause(); answer(null);""",
    "paused before, and the next song was only put ready": START + "togglePlay(); await settle(); server.up = false; load(1, false);",
}


@engines
@pytest.mark.parametrize("how", PAUSES)
def test_a_song_the_person_paused_stays_paused_when_the_server_is_back(engine, how):
    got = page(engine, PAUSES[how] + "await settle(); ahead += 3600e3; await comesBack(); const silent = !audio.sounds; togglePlay(); await settle(); return { silent, ...now() };")
    assert got["silent"], "nothing may start by itself"
    assert got["sounds"], "and Play brings it back"


@engines
def test_a_sleep_timer_that_ends_while_the_server_is_away_keeps_the_song_stopped(engine):
    got = page(engine, "SLEEP.at = Date.now() + 15 * 60000;" + BREAKS_OFF + """
    ahead += 3600e3; await comesBack();
    audio.tell("timeupdate"); await settle();
    await api("/api/jams"); await settle();
    return { ...now(), timer: SLEEP.at, button };
    """)
    assert got == {"sounds": False, "at": 100, "timer": 0, "button": "Play"}


@engines
def test_a_song_that_plays_on_through_a_short_drop_is_left_alone(engine):
    got = page(engine, START + """
    await goesAway(60); const banner_shown = !banner.hidden;
    audio.currentTime = 85;  // it played on from what it had loaded
    await comesBack();
    const back = { ...now(), streams: streams.length, banner: !banner.hidden };
    audio.currentTime = 120; audio.runDry(); await settle();  // that connection is dead: what was loaded is all there is
    return { banner_shown, back, later: { ...now(), streams: streams.length } };
    """)
    assert got["banner_shown"] and got["back"] == {"sounds": True, "at": 85, "streams": 1, "banner": False}
    assert got["later"] == {"sounds": True, "at": 120, "streams": 2}, "and goes on when it runs dry"


@engines
def test_a_song_that_ran_dry_while_the_server_was_away_goes_on_from_there(engine):
    got = page(engine, START + """
    await goesAway(60); audio.currentTime = 85;
    const before = healths; audio.runDry(); await settle(); const asked = healths - before;
    await comesBack(); return { asked, ...now() };""")
    # The check every 5 seconds runs already: only an error asks at once, to say what happened.
    assert got == {"asked": 1 if engine == "chromium" else 0, "sounds": True, "at": 85}


@engines
def test_play_takes_up_a_song_that_was_paused_while_the_server_was_away(engine):
    got = page(engine, START + """
    await goesAway(60); audio.runDry(); await settle(); did.pause(); await settle();
    await comesBack(); togglePlay(); await settle();
    return now();
    """)
    assert got == {"sounds": True, "at": 60}


@engines
def test_a_song_paused_before_the_server_went_away_goes_on_when_what_was_loaded_runs_out(engine):
    got = page(engine, START + """
    togglePlay(); await settle(); await goesAway(20);
    const silent = !audio.sounds;
    await comesBack(); togglePlay(); await settle();
    const loaded = { ...now(), streams: streams.length };
    audio.currentTime = 40; audio.runDry(); await settle();
    return { silent, loaded, later: { ...now(), streams: streams.length } };
    """)
    assert got == {"silent": True, "loaded": {"sounds": True, "at": 20, "streams": 1}, "later": {"sounds": True, "at": 40, "streams": 2}}


proxied = pytest.mark.parametrize("proxy", [False, True], ids=["direct", "behind a proxy"])  # Tailscale Serve: it answers 502 for a server that is gone


@engines
@proxied
def test_a_song_waits_for_a_server_that_restarts(engine, proxy):
    got = page(engine, f"server.proxy = {json.dumps(proxy)};" + BREAKS_OFF + """
    await api("/api/jams").catch(() => {}); await settle();  // an open page asks this every 10 seconds
    const away = { banner: !banner.hidden, streams: streams.length };
    await comesBack();
    return { away, ...now() };
    """)
    assert got == {"away": {"banner": True, "streams": 1}, "sounds": True, "at": 100}


# The health check finds the server back, or any other request the page makes gets through first.
@pytest.mark.parametrize("first", ["await comesBack();", 'server.up = true; await api("/api/jams"); await settle(); await fiveSeconds();'],
                         ids=["health check", "another request"])
@proxied
def test_a_page_opened_during_a_restart_loads_once_the_server_is_back(proxy, first):
    got = page("chromium", f"server.proxy = {json.dumps(proxy)}; server.up = false;" + """
    await api("/api/feed").catch(() => { broken.on = true; }); await settle();
    const away = !banner.hidden;
    """ + first + """
    return { away, pages, banner: !banner.hidden };
    """)
    assert got == {"away": True, "pages": 1, "banner": False}


def test_an_error_of_the_server_itself_does_not_count_as_away():
    got = page("chromium", """
    server.refuses = true;  // YouTube said no: a 502 from Tapedeck, whose health is fine
    const err = await api("/api/search?q=x").catch((e) => e.message); await settle();
    return { err, banner: !banner.hidden };
    """)
    assert got == {"err": "YouTube refused", "banner": False}


# The page in a jam, with the real jam.js. `news` is what the server says next; its answers name the second everyone is in.
JAM = (APP.with_name("jam.js").read_text() + re.search(r"^const jam = createJam\(.*?^}\);$", APP.read_text(), re.MULTILINE | re.DOTALL).group(0)
       + re.search(r"^const jamDo = .*$", APP.with_name("social.js").read_text(), re.MULTILINE).group(0) + """
const jamChanged = nothing, jamOver = nothing, acts = [], polls = [];
audio.addEventListener("loadedmetadata", jam.align);
const live = { id: "jam-1", rev: 1, state: "live", name: "Sara's Jam", can_control: true, queue: album.map((track, k) => ({ id: k + 1, track })), index: 0, paused: false, position_ms: 100000 };
let since = Date.now();
const say = (more = {}) => {
  const t = Date.now();
  if (!live.paused) live.position_ms += t - since;
  since = t;
  return { ...Object.assign(live, more, { rev: live.rev + 1 }), server_now_ms: t };
};
const answer = (state) => ({ ok: true, status: 200, json: async () => state });
const askJam = async (path, body) => {
  if (!body) return new Promise((r) => polls.push(r));
  if (!server.up) throw new TypeError("Failed to fetch");
  const { type } = JSON.parse(body);
  acts.push(type);
  return answer(say({ paused: type === "pause" }));
};
const news = async (more) => { polls.pop()(answer(say(more))); await settle(); };
const together = () => ({ sounds: audio.sounds, held: jam.held, off: Math.round(audio.currentTime - say().position_ms / 1000) });
""")
JOIN = "jam.enter(say()); await settle();"
REFUSED = "server.song = false;" + JOIN + "server.song = true;"  # YouTube refused the song for a moment
AWAY = JOIN + "server.up = false; await news({ index: 1, position_ms: 0 });"  # the server goes away just as the next song has to load


@engines
@pytest.mark.parametrize("press", ["button", "lock screen"])
def test_play_in_a_jam_asks_again_for_a_song_that_failed(engine, press):
    got = page(engine, REFUSED + f"""
    const failed = button;
    {PRESS[press]}; await settle();
    return {{ failed, asked: streams.length, acts, ...together() }};
    """, jam=JAM)
    assert got == {"failed": "Play", "asked": 2, "acts": [], "sounds": True, "held": False, "off": 0}, "here, and nothing changes for the others"


@engines
def test_a_song_that_broke_off_in_a_jam_is_still_one_listen(engine):
    got = page(engine, """
    const plays = [];
    event = (t, kind) => plays.push(kind);""" + JOIN + "audio.fail(2); await settle(); togglePlay(); await settle(); return { plays, ...together() };", jam=JAM)
    assert got == {"plays": ["play"], "sounds": True, "held": False, "off": 0}


@engines
def test_a_song_that_failed_in_a_jam_waits_for_play_or_the_next_song(engine):
    got = page(engine, REFUSED + """
    await news({}); await news({});  // the server answers every 25 seconds, news or not
    const same = { asked: streams.length, sounds: audio.sounds };
    await news({ index: 1, position_ms: 0 });
    return { same, title: current().title, ...together() };
    """, jam=JAM)
    assert got == {"same": {"asked": 1, "sounds": False}, "title": "Lantern", "sounds": True, "held": False, "off": 0}


@engines
def test_a_song_that_broke_off_in_a_jam_stays_at_its_place_until_play(engine):
    got = page(engine, JOIN + "const at = audio.currentTime; audio.fail(2); await settle(); ahead += 60e3; await fiveSeconds(); return audio.currentTime - at;", jam=JAM)
    assert got == 0, "the bar does not run on without sound"


@engines
def test_play_after_a_pause_in_a_jam_asks_for_the_song_once(engine):
    got = page(engine, AWAY + """did.pause(); await settle(); await comesBack();
    const before = streams.length; togglePlay(); await settle();
    return { asked: streams.length - before, ...together() };
    """, jam=JAM)
    assert got == {"asked": 1, "sounds": True, "held": False, "off": 0}


@engines
def test_a_song_that_failed_in_a_jam_plays_when_the_jam_goes_on_after_a_pause(engine):
    got = page(engine, REFUSED + "await news({ paused: true }); togglePlay(); await settle(); return { acts, ...together() };", jam=JAM)
    assert got == {"acts": ["resume"], "sounds": True, "held": False, "off": 0}


@engines
def test_a_song_goes_on_in_a_jam_when_the_server_is_back(engine):
    got = page(engine, AWAY + "ahead += 60e3; await comesBack(); return together();", jam=JAM)
    assert got == {"sounds": True, "held": False, "off": 0}, "and in the second everyone is in"


pauses = pytest.mark.parametrize("pause", ['if (button === "Pause") togglePlay(); else did.pause();', "did.pause();", "did.stop();", "sleepNow();"],
                                 ids=["button", "lock screen", "stop on the headphones", "sleep timer"])


@engines
@pauses
def test_a_pause_in_a_jam_holds_when_the_server_is_back(engine, pause):
    got = page(engine, AWAY + pause + """await settle();
    await comesBack(); await news({});
    const back = { sounds: audio.sounds, held: jam.held };
    await news({ index: 2, position_ms: 0 });
    const following = { sounds: audio.sounds, held: jam.held };
    togglePlay(); await settle();
    return { back, following, acts, ...together() };
    """, jam=JAM)
    quiet = {"sounds": False, "held": True}
    assert got == {"back": quiet, "following": quiet, "acts": [], "sounds": True, "held": False, "off": 0}


# A clock for the sleep timer: `minutes` go by, and what was due in them runs.
CLOCK = """
const due = new Map();
globalThis.setTimeout = (f, ms = 0) => { due.set(++timerId, { f, at: Date.now() + ms }); return timerId; };
globalThis.clearTimeout = (id) => due.delete(id);
const minutes = async (n) => { ahead += n * 60e3; for (const [id, d] of [...due]) if (d.at <= Date.now()) { due.delete(id); d.f(); } await settle(); };
"""
SILENCES = {  # the sleep timer's 30 minutes run out while nothing plays, and then the others go on
    "the host paused": (JOIN + "setSleep(30); await minutes(25); await news({ paused: true }); await minutes(10);", "await news({ paused: false });", JAM),
    "between two songs of a jam": (JOIN + "setSleep(30); await minutes(29.9); audio.ended = audio.paused = true; audio.tell('ended'); await minutes(0.2);",
                                   "await news({ index: 1, position_ms: 0 });", JAM),
    # handoff.js starts the song again for as long as it follows the friend
    "the friend you listen along with paused": (START + "handoff.following = true; handoff.detach = () => { handoff.following = false; }; setSleep(30); await minutes(28); audio.pause(); await minutes(2.5);",
                                                "if (handoff.following) audio.play();", NO_JAM),
}


@engines
@pytest.mark.parametrize("silence", SILENCES)
def test_a_sleep_timer_that_ends_in_a_silence_keeps_this_speaker_silent(engine, silence):
    before, goes_on, jam = SILENCES[silence]
    got = page(engine, before + "const quiet = !audio.sounds;" + goes_on + """await settle();
    const later = { sounds: audio.sounds, timer: SLEEP.at };
    togglePlay(); await settle();
    return { quiet, later, sounds: audio.sounds };
    """, CLOCK + fn("setSleep") + listeners("ended"), jam=jam)
    assert got == {"quiet": True, "later": {"sounds": False, "timer": 0}, "sounds": True}, "until Play"


def test_a_sleep_timer_set_anew_or_turned_off_leaves_the_music_on():
    got = page("chromium", START + """
    setSleep(15); setSleep(60); await minutes(20);
    const anew = audio.sounds;
    setSleep(null); await minutes(60);
    return { anew, off: audio.sounds };
    """, CLOCK + fn("setSleep"))
    assert got == {"anew": True, "off": True}


OVER = {  # a server that was away for minutes ends the jam, or no longer knows it
    "ended": 'polls.pop()(answer({ ...say(), state: "ended", reason: "host_lost" }));',
    "forgotten": 'polls.pop()({ ok: false, status: 404, json: async () => ({ error: "No such jam" }) });',
    "left": "jam.leave();",
}


@engines
@pauses
@pytest.mark.parametrize("over", OVER)
def test_a_pause_in_a_jam_holds_when_the_jam_is_over(engine, pause, over):
    got = page(engine, AWAY + pause + f"""await settle(); await comesBack();
    {OVER[over]} await settle();
    await api("/api/jams"); await settle();  // an open page asks this every 10 seconds
    const after = {{ jam: jam.on, sounds: audio.sounds }};
    togglePlay(); await settle();
    return {{ after, sounds: audio.sounds }};
    """, jam=JAM)
    assert got == {"after": {"jam": False, "sounds": False}, "sounds": True}, "silent until Play"


@engines
def test_a_paused_jam_stays_silent_when_the_server_is_back(engine):
    got = page(engine, START + """
    server.up = false; jam.enter(say({ index: 1, paused: true })); await settle();  // your own music played until you joined
    await comesBack();
    const back = audio.sounds;
    await news({ paused: false });
    return { back, ...together() };
    """, jam=JAM)
    assert got == {"back": False, "sounds": True, "held": False, "off": 0}, "until the jam goes on"
