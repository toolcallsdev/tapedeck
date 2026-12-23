"""Web app player bugs, run in node: each function is taken from app.js as written and called with small
stand-ins for the page (the same approach as test_web_first_hour.py)."""
import json
import re
import shutil
import subprocess
from pathlib import Path

import pytest

APP = Path(__file__).parents[1] / "src/tapedeck/web/app.js"
SETTINGS = APP.with_name("settings.js")
NODE = shutil.which("node")
pytestmark = pytest.mark.skipif(not NODE, reason="node is not installed")


def fn(name: str, file: Path = APP) -> str:
    """The source of top-level `function name(...) {...}` in app.js (it ends at the first line that is just `}`)."""
    m = re.search(rf"^(?:async )?function {name}\(.*?^}}$", file.read_text(), re.MULTILINE | re.DOTALL)
    assert m, f"{file.name} has no function {name}"
    return m.group(0)


def const(name: str) -> str:
    """A one-line top-level `const name = ...;` from app.js."""
    m = re.search(rf"^const {name} = .*$", APP.read_text(), re.MULTILINE)
    assert m, f"app.js has no const {name}"
    return m.group(0)


# The rest of the page these functions speak to: nobody is in a jam and no sheet is open.
PAGE = """
Object.assign(globalThis, { jam: { on: false, hold() {}, pausedOutside() {}, stop() {} }, stopSocial() {}, updateTimer: null, closeSheet: () => false });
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
    const handoff = { detach() {} }, jam = { on: false };
    const next = () => {}, prev = () => {}, syncPosition = () => {};
    const audio = { paused: %s, pause() { this.paused = true; }, play() { this.paused = false; return Promise.resolve(); } };
    const P = { i: 0, playWhenFetched: true, endedAt: 1 };
    """ % ("false" if playing else "true") + media_actions() + """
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
    const handoff = { detach() { asked.push("left"); } }, jam = { on: true }, togglePlay = () => asked.push("everyone");
    const next = () => {}, prev = () => {}, syncPosition = () => {};
    const audio = { paused: false, pause() { this.paused = true; } };
    const P = { i: 0, playWhenFetched: false };
    """ + media_actions() + """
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
    globalThis.localStorage = { removeItem() {} };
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
    const running = (jobs) => jobs, sect = () => "sect", box = () => "box", jobRow = () => "row";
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
    got = run(fn("topUp") + fn("sleepNow") + """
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
    globalThis.localStorage = { removeItem() {} };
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
    const current = () => P.queue[P.i];
    const artistsOf = () => "A";
    const audio = { paused: false, duration: 100, currentTime: 10, src: "/api/stream/aaaaaaaaaaa",
                    pause() { this.paused = true; reportNow(); },
                    removeAttribute(a) { if (a === "src") this.src = ""; }, load() {} };
    signOut();
    setTimeout(() => {
      const first = calls.splice(0);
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
    ], [{"via": "fetch", "url": "/api/logout", "auth": "Bearer next"}]]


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
    got = run(fn("signOut") + fn("startRadio") + fn("playMix") + """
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
    globalThis.localStorage = { removeItem() {} };
    globalThis.window = {};
    const fetch = () => Promise.resolve();
    let TOKEN = "tok";
    const P = { queue: [], i: -1, resumeAt: null, playWhenFetched: false };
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
    globalThis.localStorage = { removeItem() {} };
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
    return run(fn("vHistory") + fn("loadLibrary") + fn("dropFeedCache", SETTINGS) + fn("dropPlays", SETTINGS) + const("plural") + """
    const said = [], buttons = {}, menus = {}, el = () => ({ replaceChildren() {} }), view = el();
    // What the page remembers of that play, in memory and in this browser.
    const SWR = new Map([["feed", {}], ["profile", {}]]), saved = new Set(["tapedeck.swr.feed"]), LIB = { artists: [{ title: "Ada Lane" }] };
    globalThis.localStorage = { removeItem: (k) => saved.delete(k) };
    globalThis.document = { querySelectorAll: () => [] };
    const TOKEN = "tok", LIKED = new Set(), swrWrite = () => {}, renderLibrary = () => {}, drawTiles = () => {}, setHeart = () => {};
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
    got = run(fn("pairRows", SETTINGS) + """
    const words = [], TOKEN = "tok", h = (tag, at = {}) => { if (at.text) words.push(at.text); return { lastChild: {}, isConnected: true, replaceChildren() {} }; };
    let press;
    const pillButton = (label, make) => { press = make; return h("button"); }, pref = h, icon = h, qrSvg = h, pairLink = () => "", isLocalHost = () => false, fmt = String;
    const loadQr = async () => null, api = async () => ({ code: "ABCD2345EFGH", expires_in: 300 }), toast = (m) => { throw new Error(m); }, plainError = String;
    pairRows();
    press().then(() => { console.log(JSON.stringify(words)); process.exit(); });  // the seconds would count on
    """)
    assert got == ["Scan this in the phone app", "ABCD-2345-EFGH"]
