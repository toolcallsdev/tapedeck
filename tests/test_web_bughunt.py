"""Web app player bugs, run in node: each function is taken from app.js as written and called with small
stand-ins for the page (the same approach as test_web_first_hour.py)."""
import json
import re
import shutil
import subprocess
import time
from pathlib import Path

import pytest

from tapedeck.social.listening import Listening

APP = Path(__file__).parents[1] / "src/tapedeck/web/app.js"
SETTINGS = APP.with_name("settings.js")
NODE = shutil.which("node")
pytestmark = pytest.mark.skipif(not NODE, reason="node is not installed")


def fn(name: str, file: str = "app.js") -> str:
    """The source of top-level `function name(...) {...}` in app.js (it ends at the first line that is just `}`)."""
    m = re.search(rf"^(?:async )?function {name}\(.*?^}}$", (APP.parent / file).read_text(), re.MULTILINE | re.DOTALL)
    assert m, f"{file} has no function {name}"
    return m.group(0)


def const(name: str) -> str:
    """A one-line top-level `const name = ...;` from app.js."""
    m = re.search(rf"^const {name} = .*$", APP.read_text(), re.MULTILINE)
    assert m, f"app.js has no const {name}"
    return m.group(0)


def listeners(*events: str) -> str:
    """Every top-level `audio.addEventListener(event, ...)` of app.js for these events."""
    found = re.finditer(rf'^audio\.addEventListener\("(?:{"|".join(events)})", (?:.*\);(?: *//.*)?$|(?s:.*?)^\}}\);$)', APP.read_text(), re.MULTILINE)
    return "\n".join(m.group(0) for m in found)


# The rest of the page these functions speak to: nobody is in a jam and no sheet is open.
PAGE = """
Object.assign(globalThis, { jam: { on: false, hold() {}, pausedOutside() {}, stop() {} }, books: { on: false, leave() {} }, isBook: () => false, bookKeys() {}, showChapter() {}, spot: () => audio.currentTime || 0, seekTo(s) { audio.currentTime = s; }, forgetUnsent() {}, lastPlaces() {}, stopSocial() {}, updateTimer: null, closeSheet: () => false });
"""


def run(js: str):
    out = subprocess.run([NODE, "-e", PAGE + js], capture_output=True, text=True, timeout=20, check=False)
    assert out.returncode == 0, out.stderr
    return json.loads(out.stdout)


def test_pause_while_autoplay_is_fetching_keeps_the_next_song_from_starting():
    # Next on the last song asks Autoplay and plays its first pick when it lands. Pause before it lands must win.
    got = run(fn("topUp") + const("togglePlay") + """
    const REPEAT = "off";
    const handoff = { following: false, detach() {} };
    const sendDeletes = () => Promise.resolve();  // no playlist deletes waiting on Undo here
    const audio = { paused: false, pause() { this.paused = true; }, play() { this.paused = false; } };
    const P = { queue: [{ video_id: "aaaaaaaaaaa" }], i: 0, auto: new Set(), fetching: false, playWhenFetched: false, endedAt: 0 };
    let land;
    const api = () => new Promise((r) => { land = r; });
    const renderQueue = () => {};
    const loads = [];
    const load = (i) => loads.push(i);
    topUp(true);           // Next at the end of the queue
    togglePlay();          // Pause, while Autoplay is still being asked
    land([{ video_id: "bbbbbbbbbbb" }]);
    setTimeout(() => console.log(JSON.stringify({ loads, paused: audio.paused, queued: P.queue.length })), 0);
    """)
    assert got == {"loads": [], "paused": True, "queued": 2}, "the pick is queued, but nothing starts after Pause"


def media_actions() -> str:
    """The block of app.js that registers the mediaSession actions (headphones, lock screen, media keys)."""
    m = re.search(r'^if \("mediaSession" in navigator\) \{$.*?^\}$', APP.read_text(), re.MULTILINE | re.DOTALL)
    assert m, "app.js registers no mediaSession actions"
    return m.group(0)


@pytest.mark.parametrize("playing", [True, False])
def test_headphone_pause_always_means_nothing_starts(playing):
    # The last song ended by itself, so the browser already calls it paused, and Autoplay's pick is on its way.
    # Pause on the headphones must still win; Play and Pause must otherwise do only what they say.
    got = run(const("togglePlay") + """
    const did = {};
    Object.defineProperty(globalThis, "navigator", { configurable: true, value: { mediaSession: { setActionHandler: (n, f) => { did[n] = f; } } } });
    const handoff = { detach() {} };
    const next = () => {}, prev = () => {}, syncPosition = () => {};
    const audio = { paused: %s, pause() { this.paused = true; }, play() { this.paused = false; return Promise.resolve(); } };
    const P = { i: 0, playWhenFetched: true, endedAt: 1 };
    """ % ("false" if playing else "true") + const("stopHere") + media_actions() + """
    did.pause();
    const paused = { paused: audio.paused, starts: P.playWhenFetched };
    did.play(); did.play();
    const played = audio.paused;
    did.pause(); did.pause();
    console.log(JSON.stringify({ ...paused, played: !played, again: audio.paused }));
    """)
    assert got == {"paused": True, "starts": False, "played": True, "again": True}


def test_headphone_pause_in_a_jam_stops_only_this_device():
    got = run("""
    const did = {}, asked = [];
    Object.defineProperty(globalThis, "navigator", { configurable: true, value: { mediaSession: { setActionHandler: (n, f) => { did[n] = f; } } } });
    const handoff = { detach() { asked.push("left"); } }, jam = { on: true, pausedOutside() {} }, togglePlay = () => asked.push("everyone");
    const next = () => {}, prev = () => {}, syncPosition = () => {};
    const audio = { paused: false, pause() { this.paused = true; } };
    const P = { i: 0, playWhenFetched: false };
    """ + const("stopHere") + media_actions() + """
    did.pause();
    console.log(JSON.stringify({ paused: audio.paused, asked }));
    """)
    assert got == {"paused": True, "asked": []}


def test_sign_out_stops_the_music():
    got = run(fn("signOut") + """
    const els = {};
    const $ = (s) => (els[s] ||= { hidden: false });
    const handoff = { detach() {} };
    const sendDeletes = () => Promise.resolve();  // no playlist deletes waiting on Undo here
    const fetch = () => Promise.resolve();
    const busyTimer = null, S = {}, reportNow = () => {};
    const closeFs = () => {}, closeRight = () => {}, closeMenu = () => {}, endSleep = () => {};
    const PHONE = () => false, fresh = () => {}, checkSetup = () => {};
    const renderNow = () => {};
    const SWR = { clear() {} };
    globalThis.localStorage = { getItem: () => null, removeItem() {} };
    globalThis.window = {};
    let TOKEN = "tok";
    const audio = { paused: false, src: "/api/stream/aaaaaaaaaaa", pause() { this.paused = true; },
                    removeAttribute(a) { if (a === "src") this.src = ""; }, load() {} };
    const P = { queue: [{ video_id: "aaaaaaaaaaa" }, { video_id: "bbbbbbbbbbb" }], i: 0, resumeAt: null, playWhenFetched: true };
    signOut();
    console.log(JSON.stringify({ paused: audio.paused, src: audio.src, queue: P.queue.length, i: P.i, wait: P.playWhenFetched }));
    """)
    assert got == {"paused": True, "src": "", "queue": 0, "i": -1, "wait": False}


def _escape(menu_open: bool, story_open: bool, fs_open: bool, panel_open: bool):
    return run(fn("onEscape") + f"""
    const state = {{ menu: {json.dumps(menu_open)}, story: {json.dumps(story_open)}, fs: {json.dumps(fs_open)}, panel: {json.dumps(panel_open)} }};
    let focused = null;
    const $ = (s) => s === "#menu" ? {{ hidden: !state.menu }} : {{ focus() {{ focused = s; }} }};
    const right = {{ get hidden() {{ return !state.panel; }} }}, R = {{ what: "queue" }}, RIGHT_BUTTON = {{ queue: "#queue-btn" }};
    const closeMenu = () => {{ state.menu = false; }}, closeRight = () => {{ state.panel = false; }};
    const closeStory = () => {{ const was = state.story; state.story = false; return was; }};
    globalThis.window = {{ closeStory }};
    const fsOpen = () => state.fs, fsBack = () => {{ state.fs = false; }};
    onEscape();
    console.log(JSON.stringify({{ ...state, focused }}));
    """)


def test_escape_closes_one_layer_at_a_time():
    # A menu closes alone, over everything else.
    assert _escape(True, True, True, True) == {"menu": False, "story": True, "fs": True, "panel": True, "focused": None}
    # Then the Wrapped story, then the full-screen player; the panel under it stays.
    assert _escape(False, True, True, True) == {"menu": False, "story": False, "fs": True, "panel": True, "focused": None}
    assert _escape(False, False, True, True) == {"menu": False, "story": False, "fs": False, "panel": True, "focused": None}
    # The right panel last, and focus goes back to the button that opened it.
    assert _escape(False, False, False, True) == {"menu": False, "story": False, "fs": False, "panel": False, "focused": "#queue-btn"}


def _space(tag: str, keyboard_focus: bool, kind: str = "", then: tuple = (), held: bool = False):
    """Space on a control that got the focus with Tab or with a click, and `then` these events. When a key goes down, Chrome calls it
    :focus-visible either way."""
    m = re.search(r"^// Space plays or pauses, except .*?^}$", APP.read_text(), re.MULTILINE | re.DOTALL)
    assert m, "app.js has no Space shortcut"
    return run(f"""
    let toggled = 0, prevented = false, keyDown = false;
    const on = {{}}, byTab = {json.dumps(keyboard_focus)}, el = {{ tagName: {json.dumps(tag)}, type: {json.dumps(kind)}, matches: (q) => q === ":focus-visible" && (byTab || keyDown) }};
    const say = (name) => (on[name] || []).forEach((f) => f({{ target: el }}));
    globalThis.document = {{ activeElement: el, addEventListener: (name, f) => (on[name] ||= []).push(f) }};
    const $ = () => ({{ click() {{ toggled++; }} }});
    const slashToSearch = () => false;
    {m.group(0)}
    if (!byTab) say("pointerdown");
    say("focusin");
    keyDown = true;
    {json.dumps(then)}.forEach(say);
    shortcutKey({{ code: "Space", key: " ", repeat: {json.dumps(held)}, preventDefault() {{ prevented = true; }} }});
    console.log(JSON.stringify({{ toggled, prevented }}));
    """)


@pytest.mark.parametrize(("own", "shared"), [(1, 1), (30, 12)])
def test_add_to_playlist_lists_every_playlist_that_takes_songs(own, shared):
    # Yours and those somebody shared with you to edit. It listed 8, and there is no other way to add a song to the rest.
    got = run(f"const OWN = {own}, SHARED = {shared};" + fn("openAddMenu") + """
    const openPlaylistId = () => "open", api = () => new Promise(() => {}), $ = () => ({ dataset: {} });
    const shownPlaylists = () => ["open", ...Array(OWN).keys()].map((n) => ({ id: `${n}`, name: "own" }));
    const SOCIAL = { withMe: [{ id: "v", name: "look only", role: "viewer" }, ...[...Array(SHARED).keys()].map((n) => ({ id: `s${n}`, name: "shared", role: "editor" }))] };
    const showMenu = (_, rows) => console.log(JSON.stringify(rows.slice(2).map((r) => r[1])));
    openAddMenu(null, { video_id: "aaaaaaaaaaa" });
    """)
    assert got == ["own"] * own + ["shared"] * shared


def test_space_presses_a_button_reached_with_the_keyboard():
    # Tab to a button or <summary>, press Space: the control acts (the browser's own Space), the music is left alone.
    assert _space("BUTTON", True) == {"toggled": 0, "prevented": False}
    assert _space("SUMMARY", True) == {"toggled": 0, "prevented": False}
    assert _space("INPUT", False, "text") == {"toggled": 0, "prevented": False}
    # A button only clicked with the mouse keeps Space as play/pause, as do the seek bar and the page itself.
    assert _space("BUTTON", False) == {"toggled": 1, "prevented": True}
    # To another window and back (the same element stays active), and a click on the button Tab had reached: clicked, both.
    assert _space("BUTTON", False, then=("focusout", "focusin")) == {"toggled": 1, "prevented": True}
    assert _space("BUTTON", True, then=("pointerdown",)) == {"toggled": 1, "prevented": True}
    assert _space("INPUT", False, "range") == {"toggled": 1, "prevented": True}
    assert _space("BODY", False) == {"toggled": 1, "prevented": True}


def test_space_held_down_plays_or_pauses_once():
    # A held key keeps sending keydown. "Hold to delete" on a playlist asks for just that, and takes only the first one for itself.
    assert _space("BUTTON", False, held=True) == {"toggled": 0, "prevented": True}
    assert _space("BODY", False, held=True) == {"toggled": 0, "prevented": True}


def test_stale_desktop_view_answers_do_not_overwrite_the_current_page():
    # Open an album, navigate away before it lands: neither a late success nor a late failure may replace the new page.
    got = run(fn("showing") + fn("vDetail") + fn("vLibrary") + """
    const TOKEN = "t", swrRead = () => null, swrWrite = () => {}, backButton = () => "back", loadingBand = () => ["loading"];
    const drawDetail = () => { draws.push("album"); }, drawArtist = drawDetail, band = () => ["band"], songs = () => "songs";
    let viewSeq = 0;
    const fresh = () => { const n = ++viewSeq; return () => n === viewSeq; };
    const draws = [];
    const view = { replaceChildren(...x) { draws.push(x.length ? x[0] : "empty"); } };
    const failed = () => "failed", tile = () => "tile", empty = () => "empty", fillButton = () => "fill", songsAndTime = () => "", shuffleButton = () => "s", roundButton = () => "r";
    let resolveAlbum, rejectLib;
    const api = (url) => url.startsWith("/api/album/")
      ? new Promise((r) => { resolveAlbum = r; })
      : new Promise((_, rej) => { rejectLib = rej; });
    const p1 = vDetail("album", "MPREa");
    fresh();  // user navigated to another page (or signed out)
    draws.length = 0;
    resolveAlbum({ title: "Old Album", tracks: [] });
    const p2 = vLibrary();
    fresh();  // navigated away again before Library failed
    const libDrawsBefore = draws.length;
    rejectLib(new Error("502"));
    Promise.all([p1, p2]).then(() => console.log(JSON.stringify({ albumDrew: draws.slice(0, libDrawsBefore - 1), libDrewAfterNav: draws.slice(libDrawsBefore) })));
    """)
    assert got == {"albumDrew": [], "libDrewAfterNav": []}


def test_stale_activity_answers_do_not_draw_or_arm_timer():
    # Signed out (hash still #/activity) or navigated away: late success must not render/arm timer, late error must not overwrite.
    got = run("let activityTimer = null;\n" + fn("vActivity") + """
    let viewSeq = 0;
    const fresh = () => { const n = ++viewSeq; return () => n === viewSeq; };
    globalThis.location = { hash: "#/activity" };
    let timers = 0;
    globalThis.setTimeout = (fn, ms) => { timers++; return timers; };
    globalThis.clearTimeout = () => {};
    const draws = [];
    const view = { replaceChildren(...x) { draws.push(x.length ? x[0] : "empty"); } };
    const h = (tag, attrs = {}) => attrs.text || tag;
    const pageHead = (t) => t, pillButton = () => "b", loadingRows = () => ["loading"], failed = () => "failed", empty = () => "empty", fillButton = () => "fill";
    const running = (jobs) => jobs, sect = () => "sect", box = () => "box", jobRow = () => "row", ME = {};
    view.querySelector = () => ({});
    let resolveJobs, rejectJobs;
    let call = 0;
    const api = () => (++call === 1 ? new Promise((r) => { resolveJobs = r; }) : new Promise((_, rej) => { rejectJobs = rej; }));
    const p1 = vActivity();
    fresh();  // signed out while location.hash is still #/activity
    resolveJobs([{ id: 1, status: "running", label: "old" }]);
    const p2 = vActivity();
    fresh();  // navigated away before /api/jobs failed
    rejectJobs(new Error("502"));
    Promise.all([p1, p2]).then(() => console.log(JSON.stringify({ draws, timers })));
    """)
    assert got == {"draws": [], "timers": 0}


def test_sleep_timer_during_autoplay_fetch_keeps_the_pick_from_starting():
    got = run(fn("topUp") + const("stopHere") + fn("sleepNow") + """
    const REPEAT = "off";
    const handoff = { following: false, detach() {} };
    const sendDeletes = () => Promise.resolve();  // no playlist deletes waiting on Undo here
    const endSleep = () => {};
    const audio = { paused: false, pause() { this.paused = true; }, play() { this.paused = false; } };
    const P = { queue: [{ video_id: "aaaaaaaaaaa" }], i: 0, auto: new Set(), fetching: false, playWhenFetched: false, endedAt: 0 };
    let land;
    const api = () => new Promise((r) => { land = r; });
    const renderQueue = () => {};
    const loads = [];
    const load = (i) => loads.push(i);
    topUp(true);           // Next at the end of the queue
    sleepNow();            // sleep timer fires while Autoplay is fetching
    land([{ video_id: "bbbbbbbbbbb" }]);
    setTimeout(() => console.log(JSON.stringify({ loads, paused: audio.paused, queued: P.queue.length })), 0);
    """)
    assert got == {"loads": [], "paused": True, "queued": 2}


def test_sign_out_clears_backrooms_before_logout_and_skips_unauthed_report_now():
    got = run(fn("signOut") + fn("reportNow") + """
    const els = {};
    const $ = (s) => (els[s] ||= { hidden: false });
    const handoff = { following: false, detach() {} };
    const sendDeletes = () => Promise.resolve();  // no playlist deletes waiting on Undo here
    const busyTimer = null, S = {};
    const closeFs = () => {}, closeRight = () => {}, closeMenu = () => {}, endSleep = () => {};
    const PHONE = () => false, fresh = () => {}, checkSetup = () => {}, renderNow = () => {};
    const SWR = { clear() {} };
    globalThis.localStorage = { getItem: () => null, removeItem() {} };
    globalThis.window = {};
    let TOKEN = "tok";
    const calls = [];
    const fetch = (url, opts) => {
      calls.push({ via: "fetch", url, auth: opts && opts.headers && opts.headers.Authorization, body: opts && opts.body });
      return Promise.resolve();
    };
    const api = (url, opts) => {
      calls.push({ via: "api", url, token: TOKEN, body: opts && opts.body });
      return Promise.resolve();
    };
    const P = { queue: [{ video_id: "aaaaaaaaaaa", title: "S" }], i: 0, resumeAt: null, playWhenFetched: false };
    reportNow.said = true;  // when the song began
    reportNow.again = true;  // and its pause still waits
    const current = () => P.queue[P.i];
    const artistsOf = () => "A";
    const audio = { paused: false, duration: 100, currentTime: 10, src: "/api/stream/aaaaaaaaaaa",
                    pause() { this.paused = true; reportNow(); },
                    removeAttribute(a) { if (a === "src") this.src = ""; }, load() {} };
    signOut();
    setTimeout(() => {
      const first = [...calls.splice(0), { left: reportNow.again }];
      // The next person here plays nothing: their song on another device stays up when they come back to this tab and sign out.
      TOKEN = "next";
      reportNow();
      signOut();
      setTimeout(() => console.log(JSON.stringify([first, calls])), 0);
    }, 0);
    """)
    assert got == [[
        {"via": "fetch", "url": "/api/backrooms/now", "auth": "Bearer tok", "body": '{"now":null}'},
        {"via": "fetch", "url": "/api/logout", "auth": "Bearer tok"},
        {"left": False},
    ], [{"via": "fetch", "url": "/api/logout", "auth": "Bearer next"}]]


# What the server is told about the song: `answer()` ends the report on its way. With YouTube Music silent each one takes half a minute.
REPORTS = """
const nothing = () => {}, setPlayIcon = nothing, setPlaybackState = nothing, syncPosition = nothing, event = nothing, artistsOf = nothing;
const TOKEN = "maya", handoff = { following: false }, P = { sentPlay: true }, open = [], told = [], bodies = [], say = (body, { now } = body) => { bodies.push(body); told.push(now ? `${now.title} ${now.position_ms / 1000}${now.paused ? " paused" : ""}` : "nothing"); };
const audio = { on: {}, src: "/api/stream/x", paused: false, currentTime: 0, duration: 200, addEventListener(name, f) { (this.on[name] ||= []).push(f); } };
const api = (path, { body }) => { say(body); return new Promise((yes, no) => open.push({ yes, no })); };
const window = { addEventListener: (name, f) => { window.close = f; } }, fetch = async (path, { body }) => say(JSON.parse(body));
let song;
const current = () => song, tell = (name) => audio.on[name].forEach((f) => f());
const answer = async (how = "yes") => { open.shift()[how]({}); await new Promise((r) => setTimeout(r)); };
const plays = (title) => { song = { title, video_id: title.padEnd(11, "0") }; audio.paused = false; tell("playing"); }, pause = () => { audio.paused = true; tell("pause"); };
const cued = (title) => { song = { title, video_id: title.padEnd(11, "0") }; audio.paused = true; reportNow(); };  // as load() does
"""


def reports(js: str, show: str = "told"):
    closes = re.search(r'^window\.addEventListener\("pagehide", .*clearNow.*$', APP.read_text(), re.MULTILINE).group(0)
    return run("\n".join([REPORTS, const("PAGE_ID"), fn("reportNow"), fn("clearNow"), closes, listeners("playing", "pause", "seeked")])
               + "(async () => {" + js + f"console.log(JSON.stringify({show})); }})();")


def test_what_plays_is_told_one_report_at_a_time():
    # The server takes them one after the other, and a browser has six connections for everything.
    assert reports("""
    ["Harbour", "Lantern", "Meadow"].forEach(plays);
    audio.currentTime = 60; tell("seeked");
    told.push(open.length);
    await answer("no"); pause(); await answer(); await answer();
    told.push(open.length);
    """) == ["Harbour 0", 1, "Meadow 60", "Meadow 60 paused", 0], "and the last one says what is true then"


@pytest.mark.parametrize(("js", "told", "plays_on"), [
    ("plays('Harbour'); plays('Lantern'); pause(); await answer();", ["Harbour 0", "Lantern 0 paused"], False),
    ("plays('Harbour'); pause(); cued('Lantern'); await answer();", ["Harbour 0", "Lantern 0 paused"], False),
    ("plays('Harbour'); await answer(); cued('Lantern'); plays('Lantern'); pause(); await answer();", ["Harbour 0", "Lantern 0 paused", "Lantern 0 paused"], False),
    ("plays('Harbour'); await answer(); pause(); cued('Lantern'); await answer();", ["Harbour 0", "Harbour 0 paused", "Lantern 0 paused"], False),
    ("plays('Harbour'); await answer(); cued('Lantern'); await answer(); plays('Lantern'); await answer();", ["Harbour 0", "Lantern 0 paused", "Lantern 0"], True),
], ids=["next, pause", "pause, next one cued", "a jam's next song, pause", "the pause was told", "no report was skipped"])
def test_a_pause_that_waited_takes_down_the_song_told_before_it(js, told, plays_on, deck_env):
    # The server keeps a song that plays when it hears of another one that is paused, unless both come from one page.
    said, bodies = reports(js, "[told, bodies]")
    assert said == told
    server = Listening(time.time)
    for body in bodies:
        server.report("owner", body["now"], body["page"])
    assert server.plays_another("owner", {"video_id": "another song"}) is plays_on


@pytest.mark.parametrize(("js", "told"), [
    ("plays('Harbour'); pause(); window.close();", ["Harbour 0", "nothing"]),
    ("plays('Harbour'); window.close();", ["Harbour 0", "nothing"]),
    ("plays('Harbour'); await answer(); pause(); window.close();", ["Harbour 0", "Harbour 0 paused"]),  # the server lets a paused song go by itself
], ids=["the pause still waits", "it plays", "the pause was told"])
def test_closing_the_page_takes_down_a_song_the_server_has_as_playing(js, told):
    assert reports(js) == told


def test_two_tabs_say_what_they_play_as_two_players():
    """They share the sign-in and the browser, and a paused song in one must not end what the other plays."""
    first, second = (run(fn("reportNow") + const("PAGE_ID") + """
    const TOKEN = "tok", handoff = { following: false }, audio = { paused: false, duration: 100, currentTime: 10, src: "x" };
    const current = () => ({ video_id: "aaaaaaaaaaa", title: "S" }), artistsOf = () => "A", said = [];
    const api = (url, opts) => { said.push(opts.body); return Promise.resolve(); };
    reportNow();
    audio.paused = true;
    reportNow();
    setTimeout(() => console.log(JSON.stringify(said)));
    """) for _ in range(2))
    assert [s["now"]["paused"] for s in first] == [False, True]
    assert first[0]["page"] == first[1]["page"] != second[0]["page"]


def test_prev_and_load_clear_pending_autoplay_play():
    got = run(fn("prev") + fn("load") + """
    const REPEAT = "off";
    const handoff = { detach() {} };
    const sendDeletes = () => Promise.resolve();  // no playlist deletes waiting on Undo here
    const leaveCurrent = () => {}, renderNow = () => {}, reportNow = () => {}, setPlayIcon = () => {}, topUp = () => {};
    const streamUrl = (v) => `/api/stream/${v}`;
    const api = () => Promise.resolve();
    const audio = { currentTime: 10, src: "", play() { return Promise.resolve(); } };
    const P = { queue: [{ video_id: "aaaaaaaaaaa" }, { video_id: "bbbbbbbbbbb" }], i: 1, playWhenFetched: true, resumeAt: null, seekOnLoad: null };
    const current = () => P.queue[P.i];
    prev();  // >4s: restarts the current song from 0
    const afterPrev = P.playWhenFetched;
    P.playWhenFetched = true;
    load(0, false);
    const afterLoad = P.playWhenFetched;
    console.log(JSON.stringify({ afterPrev, afterLoad, time: audio.currentTime }));
    """)
    assert got == {"afterPrev": False, "afterLoad": False, "time": 0}


def test_sign_out_closes_menu_ends_sleep_and_drops_radio_and_mix():
    got = run(const("newChoice") + "\n" + fn("signOut") + fn("startRadio") + fn("playMix") + """
    const els = {};
    const $ = (s) => (els[s] ||= { hidden: false });
    const handoff = { detach() {} };
    const sendDeletes = () => Promise.resolve();  // no playlist deletes waiting on Undo here
    let menuClosed = false, sleepEnded = false, played = 0, toasts = 0;
    const busyTimer = null, S = {}, reportNow = () => {};
    const closeFs = () => {}, closeRight = () => {}, closeMenu = () => { menuClosed = true; }, endSleep = () => { sleepEnded = true; };
    const PHONE = () => false, fresh = () => {}, checkSetup = () => {}, renderNow = () => {};
    const SWR = { clear() {} };
    const playList = () => { played++; };
    const toast = () => { toasts++; };
    globalThis.localStorage = { getItem: () => null, removeItem() {} };
    globalThis.window = {};
    const fetch = () => Promise.resolve();
    let TOKEN = "tok";
    const P = { queue: [], i: -1, press: 0, resumeAt: null, playWhenFetched: false };
    const audio = { paused: true, pause() {}, removeAttribute() {}, load() {} };
    let landRadio, landFeed;
    const feedUrl = () => "/api/feed";
    const api = (url) => url.startsWith("/api/radio/")
      ? new Promise((r) => { landRadio = r; })
      : new Promise((r) => { landFeed = r; });
    const p1 = startRadio({ video_id: "aaaaaaaaaaa", title: "S" });
    const p2 = playMix();
    signOut();
    landRadio([{ video_id: "bbbbbbbbbbb" }]);
    landFeed({ shelves: [{ title: "Mix", items: [{ video_id: "a" }, { video_id: "b" }, { video_id: "c" }] }] });
    Promise.all([p1, p2]).then(() => console.log(JSON.stringify({ menuClosed, sleepEnded, played, toasts })));
    """)
    assert got == {"menuClosed": True, "sleepEnded": True, "played": 0, "toasts": 0}


def test_sign_out_resets_fetching_so_next_account_autoplay_is_not_blocked():
    got = run(fn("signOut") + fn("topUp") + """
    const els = {};
    const $ = (s) => (els[s] ||= { hidden: false });
    const REPEAT = "off";
    const handoff = { following: false, detach() {} };
    const sendDeletes = () => Promise.resolve();  // no playlist deletes waiting on Undo here
    const busyTimer = null, S = {}, reportNow = () => {};
    const closeFs = () => {}, closeRight = () => {}, closeMenu = () => {}, endSleep = () => {};
    const PHONE = () => false, fresh = () => {}, checkSetup = () => {}, renderNow = () => {}, renderQueue = () => {};
    const SWR = { clear() {} };
    globalThis.localStorage = { getItem: () => null, removeItem() {} };
    globalThis.window = {};
    const fetch = () => Promise.resolve();
    let TOKEN = "tok-a";
    const audio = { paused: false, src: "/api/stream/aaaaaaaaaaa", pause() { this.paused = true; },
                    removeAttribute(a) { if (a === "src") this.src = ""; }, load() {} };
    const P = { queue: [{ video_id: "aaaaaaaaaaa" }], i: 0, auto: new Set(), fetching: false, playWhenFetched: false, resumeAt: null, endedAt: 0 };
    const calls = [];
    const handlers = [];
    const api = (url) => {
      calls.push(url);
      return new Promise((resolve, reject) => handlers.push({ resolve, reject }));
    };
    const loads = [];
    const load = (i) => loads.push(i);

    // Account A starts an Autoplay fetch, then signs out before it settles.
    topUp(true);
    signOut();
    const fetchingAfterSignOut = P.fetching;

    // Account B signs in and triggers Autoplay immediately; A's stale rejection must not clobber B.
    TOKEN = "tok-b";
    audio.paused = false;
    P.queue = [{ video_id: "bbbbbbbbbbb" }];
    P.i = 0;
    topUp(true);
    handlers[0].reject(new Error("401"));
    setTimeout(() => {
      const pausedAfterStaleReject = audio.paused;
      const fetchingAfterStaleReject = P.fetching;
      if (handlers[1]) handlers[1].resolve([{ video_id: "ccccccccccc" }]);
      setTimeout(() => console.log(JSON.stringify({
        fetchingAfterSignOut,
        calls: calls.length,
        pausedAfterStaleReject,
        fetchingAfterStaleReject,
        loads,
        queued: P.queue.map((t) => t.video_id),
      })), 0);
    }, 0);
    """)
    assert got == {
        "fetchingAfterSignOut": False,
        "calls": 2,
        "pausedAfterStaleReject": False,
        "fetchingAfterStaleReject": True,
        "loads": [1],
        "queued": ["bbbbbbbbbbb", "ccccccccccc"],
    }


# The buttons that take plays out of the history, on their two pages.
FORGET = {"clear history": 'buttons["Clear history"]()', "remove one song": 'menus["Remove from history"]()',
          "clear in settings": "buttons.Clear()", "reset taste": "buttons.Reset()"}


def _forget(button: str) -> dict:
    """One song heard to its end and then skipped (the server keeps a play and a finish, a play and a skip), then `button`, as
    written on its page. The like and the other song's finish are not part of those listens."""
    in_settings = re.findall(r'^.*?(twoClickButton\("(?:Clear|Reset)", .*?^      \}\))', SETTINGS.read_text(), re.MULTILINE | re.DOTALL)
    assert len(in_settings) == 2, "settings.js has no Clear and Reset"
    return run(fn("vHistory") + fn("loadLibrary") + fn("askLikes") + fn("dropFeedCache", "settings.js") + fn("dropPlays", "settings.js") + const("plural") + """
    const said = [], buttons = {}, menus = {}, el = () => ({ replaceChildren() {}, querySelectorAll: () => [] }), view = el();
    // What the page remembers of that play, in memory and in this browser.
    const SWR = new Map([["feed", {}], ["profile", {}]]), saved = new Set(["tapedeck.swr.feed"]), LIB = { artists: [{ title: "Ada Lane" }] };
    globalThis.localStorage = { removeItem: (k) => saved.delete(k) };
    globalThis.document = { querySelectorAll: () => [] };
    const TOKEN = "tok", LIKED = new Set(), PRESSED = new Map(), P = { queue: [] }, swrWrite = () => {}, renderLibrary = () => {}, drawTiles = () => {}, setHeart = () => {};
    const song = { video_id: "aaaaaaaaaaa", title: "First Snow", artist: "Ada Lane", artist_id: "UC1", ts: 1 };
    let events = [{ ...song, id: 6, event: "skip" }, { ...song, id: 5, event: "play" }, { ...song, id: 4, event: "finish", video_id: "bbbbbbbbbbb" }, { ...song, id: 3, event: "like" }, { ...song, id: 2, event: "finish" }, { ...song, id: 1, event: "play" }];
    const api = async (url, { method = "GET" } = {}) => {
      if (url === "/api/profile") return { playlists: [], top_artists: events.some((e) => e.event === "play") ? [{ name: "Ada Lane", artist_id: "UC1" }] : [] };
      if (method === "GET") return url.startsWith("/api/history") ? events : [];
      const before = events.length, id = Number(url.split("/api/history/")[1]);
      events = events.filter((e) => id && e.id !== id);
      if (id && events.length === before) throw new Error("No such history entry");
      return { removed: before - events.length };
    };
    const pillButton = (label, press) => { buttons[label] = press; return el(); }, twoClickButton = (label, again, cls, ic, press) => { buttons[label] = press; };
    const songs = (tracks, { extra }) => { tracks.forEach((t, i) => extra(t, i).forEach(([, label, press]) => { menus[label] = press; })); return el(); };
    const toast = (words) => said.push(words), ask = async () => true, live = () => true, fresh = () => live, vAllSettings = () => {};
    const dayOf = () => 0, dayLabel = () => "Today", loadingRows = () => [], pageHead = el, empty = el, fillButton = el, h = el, failed = (err) => { throw err; };
    """ + ";\n".join(in_settings) + """;
    (async () => {
      await vHistory();
      await """ + FORGET[button] + """;
      setTimeout(() => console.log(JSON.stringify({ said, events: events.map((e) => e.id), kept: [...SWR.keys(), ...saved, ...LIB.artists.map((a) => a.title)] })), 0);
    })();
    """)


@pytest.mark.parametrize("button", ["clear history", "clear in settings"])
def test_clearing_the_history_does_not_call_every_event_a_play(button):
    assert _forget(button)["said"] == ["Listening history cleared"]


@pytest.mark.parametrize("button", FORGET)
def test_songs_taken_out_of_the_history_leave_home_profile_and_top_artists(button):
    assert _forget(button)["kept"] == []


def test_a_song_removed_from_the_history_takes_its_finish_and_skip_along():
    # The page lists plays only, and Genius and Home learn more from the finish than from the play.
    assert _forget("remove one song")["events"] == [4, 3]


def test_the_update_window_waits_until_nobody_is_typing():
    # It comes by a timer. The next key meant for the search field would go to it, and Space there presses Close: a day without it.
    got = run(const("inField") + "\n" + const("UPDATE_COMMAND") + "\n" + const("updateIn") + "\n" + fn("lookForUpdate") + """
    let opened = 0, next, wait;
    const setTimeout = (fn, ms) => { next = fn; wait = ms; }, clearTimeout = () => {};
    const TOKEN = "tok", HELD = [], $ = () => ({ hidden: true }), isChromeOS = () => true, isLocalHost = () => true, h = () => ({});
    const openSheet = () => { opened += 1; return { addEventListener() {} }; };
    globalThis.localStorage = { getItem: () => null };
    globalThis.document = { activeElement: { tagName: "BODY" } };
    let answered = () => { document.activeElement = { tagName: "INPUT", type: "search" }; };  // they begin while the server is asked
    const api = async () => { answered(); return { version: "99.0.0" }; };
    (async () => {
      await lookForUpdate();
      const typed = [opened, wait];
      answered = () => { document.activeElement = { tagName: "INPUT", type: "range" }; };  // the volume slider: nobody types there
      await next();
      console.log(JSON.stringify({ typed, opened }));
    })();
    """)
    assert got == {"typed": [0, 60000], "opened": 1}


@pytest.mark.parametrize("opens", ['openFs("lyrics")', 'openRight("now")'])
def test_lyrics_that_could_not_be_fetched_are_asked_for_again_when_the_player_opens_again(opens):
    # The full-screen player, and the Now playing panel on the right.
    got = run(const("LY") + "\n" + fn("openFs") + fn("openRight") + fn("loadLyrics") + """
    globalThis.document = { activeElement: null };
    const fs = { hidden: true, classList: { toggle() {} } }, FS = { tab: "lyrics" }, fsOpen = () => !fs.hidden, calm = { matches: true }, $ = () => ({ classList: { add() {} } });
    const nothing = () => {}, [closeMenu, hold, showFsSong, updateProgressDisplay, fsTab, drawQueue, focusIn, drawRight, markRight] = Array(9).fill(nothing);
    const right = {}, R = {}, PHONE = () => false, asked = [];
    let fsReturn, song = "a";
    const P = { i: 0 }, current = () => ({ video_id: song });
    const api = async (url) => { if (asked.push(url.split("/").pop()) < 2) throw Object.assign(new Error("YouTube Music didn't answer"), { status: 502 }); return { lines: [{ t: null, text: `Words of ${song}` }] }; };
    const drawn = [], drawLyrics = () => drawn.push(LY.data && LY.data.lines[0].text);
    (async () => {
      for (const s of ["a", "a", "a", "b"]) {  // b came on while nothing showed lyrics
        song = s;
        """ + opens + """;
        await new Promise((r) => setTimeout(r, 0));
        fs.hidden = true;
      }
      console.log(JSON.stringify({ asked, drawn }));
    })();
    """)
    # "None" stands until the second answer, lyrics that came are not asked for again, and another song gets its own.
    assert got == {"asked": ["a", "a", "b"], "drawn": [None, False, "Words of a", None, "Words of b"]}


def test_pair_a_phone_asks_only_for_what_the_phone_app_can_do():
    # The phone app reads the code with its camera; it has no field to type it in.
    got = run(fn("pairRows", "settings.js") + """
    const words = [], TOKEN = "tok", h = (tag, at = {}) => { if (at.text) words.push(at.text); return { lastChild: {}, isConnected: true, replaceChildren() {} }; };
    let press;
    const pillButton = (label, make) => { press = make; return h("button"); }, pref = h, icon = h, qrSvg = h, pairLink = () => "", isLocalHost = () => false, fmt = String;
    const loadQr = async () => null, api = async () => ({ code: "ABCD2345EFGH", expires_in: 300 }), toast = (m) => { throw new Error(m); }, plainError = String;
    pairRows();
    press().then(() => { console.log(JSON.stringify(words)); process.exit(); });  // the seconds would count on
    """)
    assert got == ["Scan this in the phone app", "ABCD-2345-EFGH"]


# The open queue panel. As in a browser, a row taken out of the page while it is dragged hears no more of the pointer.
QUEUE_PANEL = """
const song = (title) => ({ title, video_id: title.toLowerCase().padEnd(11, "0") });
const P = { queue: ["Harbour", "Lantern", "Meadow", "Paper"].map(song), i: 0, auto: new Set() }, R = { what: "queue" };
let rows = [], drawn = 0;
const part = { classList: { toggle() {} }, replaceChildren() {} };
const panel = { ...part, contains: () => false, querySelector: () => rows.find((r) => r.held), replaceChildren(...now) { rows = now; drawn += 1; } };
const $ = (s) => (s === "#right-b" ? panel : part);
function queueParts() {
  const base = P.i + 1, list = { children: [] };
  P.queue.slice(base).forEach((t, j) => {
    const row = { title: t.title, held: false, style: {}, hears: {}, getBoundingClientRect: () => ({ top: j * 50, height: 50 }) };
    row.classList = { add() { row.held = true; }, remove() { row.held = false; } };
    row.grip = { setPointerCapture() {}, addEventListener(name, f) { row.hears[name] = f; }, removeEventListener(name) { delete row.hears[name]; } };
    row.take = () => dragRow({ clientY: 0, pointerId: 1, preventDefault() {} }, row.grip, base + j, list, base);
    list.children.push(row);
  });
  return list.children;
}
const pointer = (row, type, clientY) => { if (rows.includes(row) && row.hears[type]) row.hears[type]({ type, clientY }); };
Object.assign(globalThis, { document: { body: part }, fsOpen: () => false, markRight() {}, drawFriends() {} });
Object.assign(globalThis, { icon() {}, ficon() {}, h() {}, face() {}, pillButton() {} });
const SOCIAL = { invites: [], elsewhere: null, turnedDown: new Set() }, TOKEN = "maya";
const answer = { jam: null, invites: [] }, api = async () => structuredClone(answer);
""" + "".join(map(fn, ("renderQueue", "drawQueue", "dragRow", "moveInQueue"))) + fn("jamChanged", "social.js") + fn("loadJams", "social.js")


@pytest.mark.parametrize(("song", "to", "meanwhile", "queue"), [
    ("Lantern", 110, "await loadJams();", ["Harbour", "Meadow", "Paper", "Lantern"]),
    ("Lantern", 110, "P.queue.push(song('Quarry')); renderQueue();", ["Harbour", "Meadow", "Paper", "Lantern", "Quarry"]),
    ("Paper", -110, "P.i = 1; renderQueue();", ["Harbour", "Lantern", "Paper", "Meadow"]),
    ("Lantern", 110, "P.i = 1; renderQueue();", ["Harbour", "Lantern", "Meadow", "Paper"]),
    ("Meadow", 60, "P.queue = ['Harbour', 'Meadow', 'Paper', 'Quarry'].map(song); renderQueue();", ["Harbour", "Meadow", "Paper", "Quarry"]),
], ids=["the 10-second check for jams", "Autoplay adds a song", "the next song begins", "the dragged song begins", "a song leaves the jam"])
def test_a_song_dragged_in_the_queue_lands_where_it_is_dropped(song, to, meanwhile, queue):
    got = run(QUEUE_PANEL + f"(async () => {{ renderQueue(); const row = rows.find((r) => r.title === '{song}'), to = {to};" + """
    row.take();
    pointer(row, "pointermove", to / 2);
    """ + meanwhile + """
    pointer(row, "pointermove", to);
    pointer(row, "pointerup", to);
    const titles = (list) => list.map((t) => t.title);
    console.log(JSON.stringify({ queue: titles(P.queue), next: titles(P.queue.slice(P.i + 1)), shown: titles(rows) }));
    })();""")
    assert got["queue"] == queue
    assert got["shown"] == got["next"], "and the panel shows what came in while the row was held"


def test_the_check_for_jams_draws_only_what_is_new():
    got = run(QUEUE_PANEL + """(async () => {
    const draws = [], check = async () => { const was = drawn; await loadJams(); draws.push(drawn - was); };
    await loadJams(true);
    await check();
    answer.invites = [{ code: "k3", name: "Sara's jam", host: { name: "Sara" }, people: 1 }];
    await check(); await check();
    answer.invites = [];
    answer.jam = { id: "j1", name: "Maya's jam", server_now_ms: 1000 };  // on another device; its clock is new each time
    await check(); answer.jam.server_now_ms += 10000; await check();
    console.log(JSON.stringify(draws));
    })();""")
    assert got == [0, 1, 0, 1, 0]


@pytest.mark.parametrize(("link", "opens"), [
    ("#/play/dQw4w9WgXcQ", {"jam": False, "plays": "The song of the link", "following": False, "offered": "Maya's jam"}),
    ("#/listen-along/sara?token=t.t.t&origin=https%3A%2F%2Fthebackrooms.app", {"jam": False, "plays": None, "following": True, "offered": "Maya's jam"}),
    (None, {"jam": True, "plays": None, "following": False, "offered": None}),  # a reload: straight back in
], ids=["a song", "listen along", "no link"])
def test_a_link_opens_although_you_are_in_a_jam_on_another_device(link, opens):
    got = run("""
    const audio = Object.assign(new EventTarget(), { duration: NaN, paused: true, play: async () => {}, pause() {} });
    const TOKEN = "maya", P = { i: -1 }, SOCIAL = { invites: [], elsewhere: null }, jamChanged = () => {}, newChoice = () => {};
    jam.enter = () => { jam.on = true; };
    let track, plays = null;  // the server knows its jams; the song it asks YouTube Music for
    const api = (path, { signal } = {}) => (path === "/api/jams" ? Promise.resolve({ jam: { name: "Maya's jam" }, invites: [] })
      : new Promise((yes, no) => { track = () => yes({ video_id: "dQw4w9WgXcQ", title: "The song of the link" }); signal.addEventListener("abort", () => no(new Error("aborted"))); }));
    globalThis.fetch = () => new Promise(() => {});  // the Backrooms: the stream is open, nothing said yet
    """ + APP.with_name("handoff.js").read_text() + fn("enterJam", "social.js") + fn("loadJams", "social.js") + """
    const handoff = createHandoff({ audio, api, cue(t) { P.i = 0; plays = t.title; }, status() {}, notify() {} });
    (async () => {
      const link = """ + json.dumps(link) + """;
      if (link) handoff.open(link);  // as route() does at the start, just before the jams are asked for
      await loadJams(true);
      if (track) track();
      setTimeout(() => { console.log(JSON.stringify({ jam: jam.on, plays, following: handoff.following, offered: (SOCIAL.elsewhere || {}).name || null })); process.exit(0); });
    })();""")
    assert got == opens


# A long list plays and this browser has none of its covers. `asks` holds the covers being fetched, `land` answers them all.
COVERS = """
const asks = [], shows = new Set(), coverSeen = { observe() {}, unobserve() {} }, coverShown = { observe: (img) => shows.add(img), unobserve: (img) => shows.delete(img) };
class El {
  constructor() { Object.assign(this, { dataset: {}, on: {}, isConnected: true, classList: { add() {}, toggle() {} } }); }
  addEventListener(name, f) { this.on[name] = f; }
  append() {}
  getAttribute(name) { return this[name]; }
  set src(url) { this.url = url; asks.push(this); }
  get src() { return this.url; }
}
const h = (tag, attrs) => { const el = new El(); if (attrs && attrs.src) el.src = attrs.src; return el; };
const TOKEN = "maya", REPEAT = "off", icon = h, bars = h, onRight = (f) => f, jamLine = h, addedBy = h, artistsOf = h, pickedForYou = () => false, togglePlay = 0, clearQueue = 0;
const P = { i: 0, queue: Array.from({ length: 1000 }, (_, k) => ({ video_id: "v" + k, title: "Song", cover: "https://img.example/" + k })) };
const comeIntoView = (n) => { for (const img of [...shows].slice(0, n)) { coverShown.unobserve(img); queueCover(img, true); } pumpCovers(); };
const land = () => { while (asks.length) asks.shift().on.load?.(); };
const setTimeout = () => {};
"""


def test_a_long_queue_asks_for_its_covers_in_turn():
    slots = re.search(r"^const COVER_SLOTS = .*?(?=^function pumpCovers)", APP.read_text(), re.MULTILINE | re.DOTALL).group(0)
    got = run(COVERS + slots + "\n".join([const("cover"), const("current"), *map(fn, ("pumpCovers", "queueCover", "coverImg", "art", "queueRow", "queueParts"))]) + """
    queueParts();
    const drawn = asks.length; land();
    comeIntoView(10);
    const together = asks.length; land();
    P.i = 1; shows.clear(); queueParts();  // the next song: every row is drawn again
    console.log(JSON.stringify({ drawn, together, again: asks.length }));
    """)
    assert got == {"drawn": 1, "together": 3, "again": 10}, "only the playing song's at once; the ones already here don't blink"


# An album of three: the first two were heard, the third plays. Autoplay's picks land when the test says so.
QUEUE = """
const toasts = [], toast = (m) => toasts.push(m), nothing = () => {}, renderQueue = nothing, renderNow = nothing, reportNow = nothing, renderShuffle = nothing, handoff = { following: false, detach() {} };
let REPEAT = "off", SHUFFLE = false, land;
const song = (title) => ({ title, video_id: title.toLowerCase().padEnd(11, "0") });
const [harbour, lantern, meadow, paper, tundra] = ["Harbour", "Lantern", "Meadow", "Paper", "Tundra"].map(song), PICKS = [1, 2, 3].map((n) => song("Pick" + n));
const jamAdd = (songs) => toast("for the jam: " + songs.map((t) => t.title));
const P = { queue: [harbour, lantern, meadow], i: 2, auto: new Set(), fetching: false, fetchSeq: 0 };
const api = () => new Promise((r) => { land = () => { r(PICKS); return new Promise((done) => setTimeout(done)); }; });
"""


def queue(js: str) -> dict:
    functions = ("enqueue", "enqueueAll", "addToQueue", "moveInQueue", "playNext", "topUp", "mixFrom", "setShuffle")
    return run(const("current") + "\n" + const("plural") + "\n" + const("coming") + "\n" + const("picksFrom") + "\n" + "\n".join(map(fn, functions)) + QUEUE + "(async () => {" + js + """
    console.log(JSON.stringify({ next: P.queue.slice(P.i + 1).map((t) => t.title).join(" "), playing: current().title, said: toasts.at(-1), copies: P.queue.length - new Set(P.queue).size })); })();""")


@pytest.mark.parametrize("add,next_up,said", [
    ("enqueue(harbour);", "Harbour", "Added to queue: Harbour"),
    ("enqueueAll([harbour, lantern, paper]);", "Harbour Lantern Paper", "Added 3 songs to the queue"),
    ("enqueue(paper); enqueue(paper);", "Paper", "Already in the queue: Paper"),  # still to come: no second copy
    ("enqueue(paper); enqueueAll([meadow, paper]);", "Paper", "Already in the queue"),
    ("REPEAT = 'all'; enqueue(harbour);", "", "Already in the queue: Harbour"),  # the whole list comes again
    ("jam.on = true; enqueueAll([harbour, meadow]);", "", "for the jam: Harbour"),
])
def test_add_to_queue_brings_back_a_song_that_was_played(add, next_up, said):
    assert queue(add) == {"next": next_up, "playing": "Meadow", "said": said, "copies": 0}


@pytest.mark.parametrize("add,next_up", [
    ("enqueue(paper); enqueue(tundra);", "Paper Tundra Pick1 Pick2 Pick3"),
    ("enqueueAll([paper, tundra]);", "Paper Tundra Pick1 Pick2 Pick3"),
    ("enqueue(PICKS[2], true); enqueue(paper);", "Pick3 Paper Pick1 Pick2"),  # a pick you moved up is yours now
    ("moveInQueue(5, 3); enqueue(paper);", "Pick3 Paper Pick1 Pick2"),
    ("P.queue.pop(); enqueue(PICKS[2], true); enqueue(paper);", "Pick3 Paper Pick1 Pick2"),  # also when you had removed it before
    ("P.i = 4; enqueue(PICKS[0]); enqueue(paper);", "Pick1 Paper Pick3"),  # and so is one you heard and asked for again
    ("playNext(P.i + 1); enqueue(paper);", "Pick1 Paper Pick2 Pick3"),  # also when it was next already
    ("enqueue(PICKS[2]); enqueue(paper);", "Pick3 Paper Pick1 Pick2"),  # and one you add although it was on its way
    ("enqueueAll([PICKS[1], paper]); enqueueAll([PICKS[1]]);", "Pick2 Paper Pick1 Pick3"),
    ("P.i = 3; enqueueAll([PICKS[0], PICKS[2]]);", "Pick3 Pick2"),  # the first pick plays: it stays
    ("setShuffle(true); enqueue(paper); setShuffle(false);", "Paper Pick1 Pick2 Pick3"),
])
def test_what_you_add_plays_before_the_songs_autoplay_picked(add, next_up):
    assert queue("topUp(); await land();" + add)["next"] == next_up


def test_a_song_added_again_stays_where_you_added_it_when_shuffle_is_turned_off():
    got = queue("P.queue.push(paper, tundra); setShuffle(true); enqueue(harbour); setShuffle(false);")
    assert got["next"] == "Paper Tundra Harbour"


def test_autoplays_picks_land_after_what_you_added():
    assert queue("topUp(); enqueue(paper); await land();")["next"] == "Paper Pick1 Pick2 Pick3"


def test_shuffle_off_with_a_very_long_list_answers_at_once():
    got = run(const("picksFrom") + "\n" + fn("mixFrom") + "\n" + fn("setShuffle") + """
    const localStorage = { setItem() {} }, SHUFFLE_KEY = "", renderShuffle = () => {}, renderQueue = () => {};
    let SHUFFLE = false;
    const twice = { video_id: "twice" }, songs = Array.from({ length: 10000 }, (_, k) => ({ video_id: String(k * 7919) }));
    songs.splice(5000, 0, twice), songs.push(twice);  // all of Liked Songs, and one song that is in the list twice
    const P = { queue: [...songs], i: 0, auto: new Set() };
    setShuffle(true);
    const mixed = P.queue.some((t, k) => t !== songs[k]), from = process.cpuUsage();  // the work itself, however busy the machine is
    setShuffle(false);
    const { user, system } = process.cpuUsage(from), back = songs.slice(0, -1);
    back.splice(5000, 0, twice);  // both copies come back at the first one's place
    console.log(JSON.stringify({ mixed, restored: P.queue.every((t, k) => t === back[k]), quick: user + system < 1e6 }));
    """)
    assert got == {"mixed": True, "restored": True, "quick": True}


# A song search found, so it plays alone and Autoplay is asked at once: `land` is its answer. The <audio> does what the HTML standard
# says about the end: it is paused then, and play() starts it from the beginning.
LISTENS = """
const nothing = () => {}, renderNow = nothing, renderQueue = nothing, reportNow = nothing, setPlayIcon = nothing, syncPosition = nothing, setPlaybackState = nothing, sleepTick = nothing, toast = nothing;
const SHUFFLE = false, SLEEP = { at: 0, endOfSong: false }, endSleep = () => { SLEEP.endOfSong = false; }, handoff = { following: false, detach() {} };
const updateProgressDisplay = () => ({ c: audio.currentTime, d: audio.duration }), streamUrl = (id) => "/api/stream/" + id;
let REPEAT = "off", TOKEN = "maya", answer;
const on = {}, tell = (name) => on[name].forEach((f) => f());
const audio = { currentTime: 0, duration: 200, paused: true, ended: false, addEventListener(name, f) { (on[name] ||= []).push(f); },
  set src(url) { Object.assign(this, { currentTime: 0, paused: true, ended: false }); },
  pause() { this.paused = true; },
  play() { if (this.ended) this.at(0); this.paused = false; tell("playing"); return Promise.resolve(); },
  at(seconds) { this.currentTime = seconds; this.ended = seconds === this.duration; if (this.ended) this.paused = true; tell("timeupdate"); if (this.ended) tell("ended"); } };
const sent = [], api = (path, { body } = {}) => {
  if (path === "/api/events") sent.push(`${body.event} ${body.track.title}`);
  return new Promise((r) => { if (path.startsWith("/api/autoplay/")) answer = r; });
};
const land = async (picks) => { answer(picks); await new Promise((r) => setTimeout(r)); };
const [harbour, lantern] = ["Harbour", "Lantern"].map((title) => ({ title, video_id: title.toLowerCase().padEnd(11, "0") }));
const AUTOPLAY_KEY = "", keep = nothing;
"""


def listens(js: str) -> list[str]:
    """What the server is told while someone hears `Harbour`."""
    functions = ("event", "leaveCurrent", "recordSkip", "playList", "setList", "topUp", "load", "next", "prev")
    state = re.search(r"^const P = .*$", APP.read_text(), re.MULTILINE).group(0).replace("!autoplayOn()", "false")
    return run("\n".join([LISTENS, state, const("current"), const("togglePlay"), const("newChoice"), *map(fn, functions), fn("setAutoplay", "settings.js"), listeners("playing", "timeupdate", "ended")])
               + "(async () => { playList([harbour]);" + js + "console.log(JSON.stringify(sent)); })();")


@pytest.mark.parametrize("js,sent", [
    ("audio.at(10); next(); next(); next();", ["play Harbour", "skip Harbour"]),  # Autoplay takes seconds: nothing seems to happen
    ("audio.at(10); next(); next(); await land([lantern]); audio.at(10); next(); next();", ["play Harbour", "skip Harbour", "play Lantern", "skip Lantern"]),
    ("audio.at(10); next(); await land([]); togglePlay(); audio.at(200);", ["play Harbour", "skip Harbour", "finish Harbour"]),  # nothing came
])
def test_next_pressed_again_while_autoplay_looks_is_one_skip(js, sent):
    assert listens(js) == sent


@pytest.mark.parametrize("stops", ["P.stopAtEnd = true", "SLEEP.endOfSong = true"], ids=["Autoplay is off", "the sleep timer's End of this song"])
def test_the_last_song_played_again_counts_again(stops):
    once = f"{stops}; audio.at(200); audio.at(190); audio.at(200);"  # moving the bar on a song that has ended is no listen
    assert listens(once + "togglePlay();" + once + "togglePlay();") == ["play Harbour", "finish Harbour"] * 2 + ["play Harbour"]


def test_a_song_that_was_skipped_and_then_heard_can_be_skipped_again():
    got = listens("audio.at(10); next(); await land([]); togglePlay(); audio.at(200); await land([]); togglePlay(); audio.at(10); next();")
    assert got == ["play Harbour", "skip Harbour", "finish Harbour", "play Harbour", "skip Harbour"]


@pytest.mark.parametrize("back", ["prev();", "audio.at(0);"], ids=["Previous starts it over", "the seek bar is dragged to the start"])
def test_a_song_heard_for_two_minutes_and_started_over_is_no_skip(back):
    # Previous again leaves it, here for itself: it is the only song.
    heard = listens(f"audio.at(125); {back} audio.at(1); prev();")
    assert heard == ["play Harbour", "play Harbour"]
    assert listens(f"audio.at(125); {back} audio.at(1); prev(); audio.at(10); next();") == [*heard, "skip Harbour"]


def test_repeat_one_counts_every_time():
    assert listens("REPEAT = 'one'; audio.at(200); audio.at(200);") == ["play Harbour", "finish Harbour"] * 2 + ["play Harbour"]


@pytest.mark.parametrize("js,sent", [
    ("setAutoplay(false); await land([lantern]); audio.at(200);", ["play Harbour", "finish Harbour"]),
    ("audio.at(200); setAutoplay(false); await land([lantern]);", ["play Harbour", "finish Harbour"]),  # it had ended and waited for them
    ("setAutoplay(false); setAutoplay(true); await land([lantern]); audio.at(200);", ["play Harbour", "finish Harbour", "play Lantern"]),
    ("audio.at(10); next(); setAutoplay(false); await land(Promise.reject(new Error('no answer'))); sent.push(audio.paused);", ["play Harbour", "skip Harbour", False]),  # it plays on
])
def test_autoplay_switched_off_drops_the_songs_it_was_looking_for(js, sent):
    assert listens(js) == sent


# Lists that take the server a while: `answer(path)` is its answer. `started` is what began to play.
CHOICES = """
const SHUFFLE = false, handoff = { detach() {}, open(link) { started.push(link.split("?")[0]); } }, SOCIAL = {}, recordSkip = () => {}, swrWrite = () => {}, feedUrl = () => "/api/feed";
let TOKEN = "maya";
const P = { queue: [], i: -1, press: 0, fetching: false }, started = [], toasts = [], toast = (m) => toasts.push(m);
const load = (i) => { P.i = i; started.push(P.queue[i].title); }, jamAdd = (songs) => started.push(...songs.map((t) => t.title)), leaveCurrent = () => {};
const song = (title) => ({ title, video_id: title }), album = (title) => ({ kind: "album", album_id: title, title });
const ANSWERS = { "/api/album/One": { tracks: [song("One")] }, "/api/album/Two": { tracks: [song("Two")] }, "/api/radio/Seed": [song("Radio")], "/api/likes": [song("Liked")],
  "/api/feed": { shelves: [{ title: "Mix", items: [song("Mix"), song("b"), song("c")] }] }, "/api/social/follow": { host: "sam", token: "", origin: "" } };
const asked = {}, api = (path) => new Promise((yes, no) => { asked[path] = { yes, no }; });
const settle = () => new Promise((r) => setTimeout(r)), answer = (path) => { asked[path].yes(ANSWERS[path]); return settle(); }, fail = (path) => { asked[path].no(new Error("no answer")); return settle(); };
const jamDo = () => {};
Object.assign(jam, { enter() { jam.on = true; jam.state = { can_control: true }; }, act(type, { tracks }) { started.push(`${tracks[0].title} for everyone`); }, playAt(k) { started.push(`${k} for everyone`); } });
"""


def chosen(js: str) -> dict:
    social = APP.with_name("social.js").read_text()
    functions = [fn(n) for n in ("playList", "setList", "playAt", "songsOf", "playThing", "startRadio", "playMix", "playUrl")]
    functions += [re.search(rf"^(?:async )?function {n}\(.*?^}}$", social, re.MULTILINE | re.DOTALL).group(0) for n in ("listenAlong", "enterJam", "jamPlay")]
    return run("\n".join([*(const(n) for n in ("newChoice", "playAll", "songsIn")), *functions, CHOICES])
               + "(async () => {" + js + "console.log(JSON.stringify({ started, toasts })); })();")


SLOW = {
    'playThing(album("One"));': "/api/album/One",
    'startRadio(song("Seed"));': "/api/radio/Seed",
    'playUrl("/api/likes", "Liked Songs");': "/api/likes",
    "playMix();": "/api/feed",
    'listenAlong({ id: "sam" });': "/api/social/follow",
}


@pytest.mark.parametrize("press", SLOW)
@pytest.mark.parametrize("comes", ["answer", "fail"])
def test_a_list_that_answers_late_does_not_replace_what_was_chosen_since(press, comes):
    assert chosen(f'{press} await settle(); playList([song("Chosen")]); await {comes}("{SLOW[press]}");') == {"started": ["Chosen"], "toasts": []}


@pytest.mark.parametrize("press", SLOW)
def test_a_list_plays_when_nothing_else_was_chosen(press):
    assert len(chosen(f'{press} await answer("{SLOW[press]}");')["started"]) == 1


@pytest.mark.parametrize("js,started", [
    # Of two albums the second plays, whichever answers first.
    ('playThing(album("One")); playThing(album("Two")); await answer("/api/album/One"); await answer("/api/album/Two");', ["Two"]),
    ('playThing(album("One")); playThing(album("Two")); await answer("/api/album/Two"); await answer("/api/album/One");', ["Two"]),
    ('playList([song("a"), song("b")]); playThing(album("One")); playAt(1); await answer("/api/album/One");', ["a", "b"]),  # a song in the queue panel
    ('enterJam({}); playThing(album("One")); playAt(1); await answer("/api/album/One");', ["1 for everyone"]),
    ('playThing(album("One")); enterJam({}); await answer("/api/album/One");', []),  # it would play for everyone in that jam
    # A guest who may only add songs replaces nothing: both are added.
    ('jam.on = true; jam.state = { can_control: false }; playThing(album("One")); playThing(album("Two")); await answer("/api/album/Two"); await answer("/api/album/One");', ["Two", "One"]),
])
def test_the_last_thing_chosen_is_what_plays(js, started):
    assert chosen(js)["started"] == started


@pytest.mark.parametrize(("state", "note"), [
    ("failed", ["Import stopped."]), ("importing", ["Still bringing in songs…"]), ("ready", [])])
def test_a_playlist_whose_import_stopped_says_so(state, note):
    got = run(f"const STATE = {json.dumps(state)};" + fn("vMyPlaylist") + """
    let notes;
    const TOKEN = "t", RENAME = { id: null }, view = { replaceChildren() {} }, openPlaylistId = () => "td-1";
    const h = (tag, attrs) => attrs.text, band = (b) => { notes = b.notes; return []; };
    const fresh = () => () => true, swrRead = () => null, swrWrite = () => {}, loadPlaylists = () => {}, allowed = () => true;
    const art = () => null, songsAndTime = () => "", roundButton = () => null, moreButton = () => null, empty = () => null, fillButton = () => null;
    const api = async () => ({ name: "Road trip", items: [], state: STATE });
    vMyPlaylist("td-1", true).then(() => { console.log(JSON.stringify(notes)); process.exit(); });  // or it looks again soon
    """)
    assert got == note


def test_a_song_on_the_history_page_keeps_each_of_its_artists():
    got = run(fn("vHistory") + """
    const part = () => ({ querySelector: () => null, replaceChildren() {} });
    const fresh = () => () => true, pillButton = part, pageHead = part, h = part, view = part(), loadingRows = () => [], dayLabel = () => "Today";
    const failed = (err) => { throw err; };
    const api = async () => [{ id: 1, ts: 1, event: "play", video_id: "aaaaaaaaaaa", title: "Duet", artist: "Ann, Bo", artists: ["Ann", "Bo"] }];
    let tracks;
    const songs = (list) => { tracks = list; };
    vHistory().then(() => console.log(JSON.stringify(tracks)));
    """)
    assert [t["artists"] for t in got] == [["Ann", "Bo"]], "played from here, it counts for both"


def test_activity_offers_undo_for_the_files_a_download_added():
    # `done` counts songs that were in the library already too; Undo deletes only what the download added.
    got = run(fn("jobRow") + fn("undo") + const("when") + const("plural") + """
    const setRow = (ic, title, line, ...end) => ({ classList: { add() {} }, end: end.filter(Boolean) });
    const pillButton = (label, press) => ({ label, press }), ME = {};
    const questions = [];
    const ask = async (title, text) => { questions.push(text); return false; };  // read it, then Cancel
    (async () => {
      for (const [done, added] of [[12, 12], [12, 2], [12, 0]]) {
        const b = jobRow({ id: 1, status: "done", total: 12, done, added, failed: 0 }).end.find((x) => x.label === "Undo");
        if (b) await b.press(); else questions.push(null);
      }
      console.log(JSON.stringify(questions));
    })();
    """)
    assert got == ["Deletes the 12 files it added to your library.", "Deletes the 2 files it added to your library.", None]


def test_the_admin_page_names_the_files_undo_deletes():
    people = (APP.parent / "people.js").read_text()
    page = re.search(r"^function vAdminDownloads\(.*?^}$", people, re.MULTILINE | re.DOTALL).group(0)
    got = run(page + const("plural") + """
    const setRow = (ic, title, line, ...end) => ({ classList: { add() {} }, end: end.filter(Boolean) });
    const chip = () => null, ago = () => "", box = (...rows) => rows;
    const twoClickButton = (label, sure) => sure;
    const adminPage = (on, load, draw) => draw({ jobs: [{ id: 1, status: "done", total: 12, done: 12, added: 2, failed: 0, can_undo: true }] });
    console.log(JSON.stringify(vAdminDownloads()[0].end));
    """)
    assert got == ["Delete 2 files"]
