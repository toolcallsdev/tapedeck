"""Web app player bugs, run in node: each function is taken from app.js as written and called with small
stand-ins for the page (the same approach as test_web_first_hour.py)."""
import json
import re
import shutil
import subprocess
from pathlib import Path

import pytest

APP = Path(__file__).parents[1] / "src/tapedeck/web/app.js"
NODE = shutil.which("node")
pytestmark = pytest.mark.skipif(not NODE, reason="node is not installed")


def fn(name: str) -> str:
    """The source of top-level `function name(...) {...}` in app.js (it ends at the first line that is just `}`)."""
    m = re.search(rf"^(?:async )?function {name}\(.*?^}}$", APP.read_text(), re.MULTILINE | re.DOTALL)
    assert m, f"app.js has no function {name}"
    return m.group(0)


def const(name: str) -> str:
    """A one-line top-level `const name = ...;` from app.js."""
    m = re.search(rf"^const {name} = .*$", APP.read_text(), re.MULTILINE)
    assert m, f"app.js has no const {name}"
    return m.group(0)


# The rest of the page these functions speak to: nobody is in a jam and no sheet is open.
PAGE = """
Object.assign(globalThis, { jam: { on: false, hold() {}, pausedOutside() {}, stop() {} }, stopSocial() {}, closeSheet: () => false });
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
    const audio = { paused: %s, pause() { this.paused = true; }, play() { this.paused = false; } };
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
    const closeFs = () => {}, closeQueue = () => {}, closeMenu = () => {}, endSleep = () => {};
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


def _escape(menu_open: bool, queue_open: bool, fs_open: bool):
    return run(fn("onEscape") + f"""
    const state = {{ menu: {json.dumps(menu_open)}, queue: {json.dumps(queue_open)}, fs: {json.dumps(fs_open)} }};
    let focused = null;
    const $ = (s) => s === "#menu" ? {{ hidden: !state.menu }} : {{ focus() {{ focused = s; }} }};
    const queuePanel = {{ get hidden() {{ return !state.queue; }} }};
    const PHONE = () => false, pEscape = () => false;
    const closeMenu = () => {{ state.menu = false; }};
    const closeQueue = () => {{ state.queue = false; }};
    const fsOpen = () => state.fs;
    const closeFs = () => {{ state.queue = false; state.fs = false; }};
    onEscape();
    console.log(JSON.stringify({{ ...state, focused }}));
    """)


def test_escape_closes_one_layer_at_a_time():
    # The queue opened over the full-screen player closes alone; the player stays.
    assert _escape(False, True, True) == {"menu": False, "queue": False, "fs": True, "focused": "#fs-queue"}
    # A menu closes alone, over the queue and the player.
    assert _escape(True, True, True) == {"menu": False, "queue": True, "fs": True, "focused": None}
    # Then the player itself.
    assert _escape(False, False, True)["fs"] is False
    # Without the player, the queue closes and focus goes back to its button.
    assert _escape(False, True, False) == {"menu": False, "queue": False, "fs": False, "focused": "#queue-btn"}


def _space(tag: str, keyboard_focus: bool):
    return run(fn("shortcutKey") + f"""
    let toggled = 0, prevented = false;
    globalThis.document = {{ activeElement: {{ tagName: {json.dumps(tag)}, matches: (q) => q === ":focus-visible" && {json.dumps(keyboard_focus)} }} }};
    const $ = () => ({{ click() {{ toggled++; }} }});
    const slashToSearch = () => false;
    shortcutKey({{ code: "Space", key: " ", preventDefault() {{ prevented = true; }} }});
    console.log(JSON.stringify({{ toggled, prevented }}));
    """)


def test_space_presses_a_button_reached_with_the_keyboard():
    # Tab to a button or <summary>, press Space: the control acts (the browser's own Space), the music is left alone.
    assert _space("BUTTON", True) == {"toggled": 0, "prevented": False}
    assert _space("SUMMARY", True) == {"toggled": 0, "prevented": False}
    # A button only clicked with the mouse keeps Space as play/pause, as does the page itself.
    assert _space("BUTTON", False) == {"toggled": 1, "prevented": True}
    assert _space("BODY", False) == {"toggled": 1, "prevented": True}


QUEUE_DOM = """
const TITLES = ["Play this track", "Play next", "Remove from queue"];
function queueRow(t, k) {
  const li = { k, buttons: [] };
  for (const title of TITLES) li.buttons.push({ title, disabled: false, closest: () => li, focus() { document.activeElement = this; } });
  li.querySelectorAll = () => li.buttons;
  li.querySelector = () => li.buttons[0];
  return li;
}
globalThis.document = { activeElement: null };
const queueList = { children: [], contains(e) { return this.children.some((r) => r.buttons.includes(e)); },
                    replaceChildren(...rows) { this.children = rows.filter((r) => r.buttons); } };
const queuePanel = { hidden: false };
const closeBtn = { focus() { document.activeElement = this; }, id: "close" };
const $ = (s) => s === "#queue-close" ? closeBtn : { textContent: "" };
const PHONE = () => false, h = () => ({}), pRenderQueue = () => {};
const P = { queue: ["a", "b", "c"].map((v) => ({ video_id: v })), i: 0 };
"""


def test_queue_buttons_keep_keyboard_focus_after_the_list_is_redrawn():
    got = run(fn("renderQueue") + QUEUE_DOM + """
    renderQueue();
    queueList.children[1].buttons[2].focus();     // Remove on the second row, reached with the keyboard
    P.queue.splice(1, 1);                         // removeFromQueue, then the redraw
    renderQueue();
    const a = document.activeElement;
    const first = { inList: queueList.contains(a), row: a.closest().k, title: a.title };
    // Remove the last row: focus moves to the row above it.
    P.queue.splice(1, 1);
    renderQueue();
    const b = document.activeElement;
    // Nothing left: focus goes to the panel's close button.
    P.queue = []; P.i = -1;
    renderQueue();
    console.log(JSON.stringify({ first, second: { row: b.closest().k, title: b.title }, empty: document.activeElement.id }));
    """)
    assert got == {"first": {"inList": True, "row": 1, "title": "Remove from queue"},
                   "second": {"row": 0, "title": "Remove from queue"}, "empty": "close"}


def test_stale_desktop_view_answers_do_not_overwrite_the_current_page():
    # Open an album, navigate away before it lands: neither a late success nor a late failure may replace the new page.
    got = run(fn("vDetail") + fn("vLibrary") + """
    let viewSeq = 0;
    const fresh = () => { const n = ++viewSeq; return () => n === viewSeq; };
    const draws = [];
    const view = { replaceChildren(...x) { draws.push(x.length ? x[0] : "empty"); } };
    const h = (tag, attrs = {}) => attrs.text || tag;
    const icon = () => "ic", page = (t) => t, loadingShelves = () => ["loading"], failed = () => "failed";
    const trackTable = () => "table", emptyFill = () => "empty", cover = () => "", markPlaying = () => {};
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
    const icon = () => "ic", page = (t) => t, failed = () => "failed", emptyFill = () => "empty";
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
    const closeFs = () => {}, closeQueue = () => {}, closeMenu = () => {}, endSleep = () => {};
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
    const current = () => P.queue[P.i];
    const artistsOf = () => "A";
    const audio = { paused: false, duration: 100, currentTime: 10, src: "/api/stream/aaaaaaaaaaa",
                    pause() { this.paused = true; reportNow(); },
                    removeAttribute(a) { if (a === "src") this.src = ""; }, load() {} };
    signOut();
    setTimeout(() => console.log(JSON.stringify(calls)), 0);
    """)
    assert got == [
        {"via": "fetch", "url": "/api/backrooms/now", "auth": "Bearer tok", "body": '{"now":null}'},
        {"via": "fetch", "url": "/api/logout", "auth": "Bearer tok"},
    ]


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
    const closeFs = () => {}, closeQueue = () => {}, closeMenu = () => { menuClosed = true; }, endSleep = () => { sleepEnded = true; };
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
    const closeFs = () => {}, closeQueue = () => {}, closeMenu = () => {}, endSleep = () => {};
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
