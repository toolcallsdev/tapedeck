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
Object.assign(globalThis, { jam: { on: false, hold() {}, pausedOutside() {}, stop() {} }, books: { on: false, leave() {} }, isBook: () => false, bookKeys() {}, forgetUnsent() {}, stopSocial() {}, updateTimer: null, closeSheet: () => false });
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
    const busyTimer = null, S = {};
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


def _space(tag: str, keyboard_focus: bool):
    return run(fn("shortcutKey") + f"""
    let toggled = 0, prevented = false;
    globalThis.document = {{ activeElement: {{ tagName: {json.dumps(tag)}, matches: (q) => q === ":focus-visible" && {json.dumps(keyboard_focus)} }} }};
    const $ = () => ({{ click() {{ toggled++; }} }});
    const slashToSearch = () => false;
    shortcutKey({{ code: "Space", key: " ", preventDefault() {{ prevented = true; }} }});
    console.log(JSON.stringify({{ toggled, prevented }}));
    """)


@pytest.mark.parametrize(("own", "shared", "listed"), [(1, 1, (1, 1)), (12, 1, (7, 1)), (12, 12, (4, 4)), (2, 12, (2, 6))])
def test_add_to_playlist_always_has_room_for_the_ones_shared_to_edit(own, shared, listed):
    # The menu holds 8. With 8 or more playlists of your own, one that somebody shared with you to edit was never in it.
    got = run(f"const OWN = {own}, SHARED = {shared};" + fn("openAddMenu") + """
    const openPlaylistId = () => "open", api = () => new Promise(() => {}), $ = () => ({ dataset: {} });
    const shownPlaylists = () => ["open", ...Array(OWN).keys()].map((n) => ({ id: `${n}`, name: "own" }));
    const SOCIAL = { withMe: [{ id: "v", name: "look only", role: "viewer" }, ...[...Array(SHARED).keys()].map((n) => ({ id: `s${n}`, name: "shared", role: "editor" }))] };
    const showMenu = (_, rows) => console.log(JSON.stringify(rows.slice(2).map((r) => r[1])));
    openAddMenu(null, { video_id: "aaaaaaaaaaa" });
    """)
    assert got == ["own"] * listed[0] + ["shared"] * listed[1]


def test_space_presses_a_button_reached_with_the_keyboard():
    # Tab to a button or <summary>, press Space: the control acts (the browser's own Space), the music is left alone.
    assert _space("BUTTON", True) == {"toggled": 0, "prevented": False}
    assert _space("SUMMARY", True) == {"toggled": 0, "prevented": False}
    # A button only clicked with the mouse keeps Space as play/pause, as does the page itself.
    assert _space("BUTTON", False) == {"toggled": 1, "prevented": True}
    assert _space("BODY", False) == {"toggled": 1, "prevented": True}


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
    const busyTimer = null, S = {};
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
    const busyTimer = null, S = {};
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


@pytest.mark.parametrize(("state", "note"), [
    ("failed", ["Import stopped."]), ("importing", ["Still bringing in songs…"]), ("ready", [])])
def test_a_playlist_whose_import_stopped_says_so(state, note):
    got = run(f"const STATE = {json.dumps(state)};" + fn("vMyPlaylist") + """
    let notes;
    const TOKEN = "t", RENAME = { id: null }, view = { replaceChildren() {} };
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
    const pillButton = (label, press) => ({ label, press });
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
