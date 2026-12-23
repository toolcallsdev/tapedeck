"""The web player adds songs to your own playlists: a song's menu, the + on a row, the playlist page, and no
playlist controls for a token the server refuses (403). Smaller parts run in node, as in test_web_bughunt.py."""
import os
import re
import shutil
import subprocess

import pytest
from test_web_bughunt import APP, NODE, const, fn, run
from test_web_repeat import find_playwright_and_chromium, repo

needs_node = pytest.mark.skipif(not NODE, reason="node is not installed")


def test_add_to_playlist_in_a_real_browser():
    core, chromium = find_playwright_and_chromium()
    if not shutil.which("node") or not core or not chromium:
        pytest.skip("needs node, playwright-core and a headless Chromium")
    result = subprocess.run(
        ["node", "tests/web_playlists.browser.cjs"], check=False, cwd=repo, capture_output=True, text=True, timeout=300,
        env={**os.environ, "PLAYWRIGHT_CORE": core, "CHROMIUM_PATH": chromium},
    )
    assert result.returncode == 0, result.stdout + result.stderr
    assert "ALL OK" in result.stdout


# The sheet that asks for a link: go() types one and presses its button. `answer` is what the server says to an import.
LINK_SHEET = """
const TOKEN = "t", asked = [], did = [];
const h = (tag, attrs = {}, ...kids) => ({ tag, kids: kids.flat(), hidden: false, value: "", isConnected: true, focus() {}, select() {}, ...attrs, textContent: attrs.text });
let sheet = null, answer = () => ({ id: "td-0123456789ab", name: "Road trip", state: "importing", total: 100, truncated: true });
const all = (el, tag) => [el, ...(el.kids || []).flatMap((k) => all(k, tag))].filter((x) => x.tag === tag);
const openSheet = (title, form) => { sheet = form; };
globalThis.closeSheet = () => { all(sheet, "input")[0].isConnected = false; sheet = null; };
const api = async (path, opts = {}) => { asked.push([opts.method || "GET", path, opts.body]); return answer(); };
const location = { hash: "#/library" }, loadPlaylists = () => {}, plainError = (e) => e.message;
const toast = (m) => did.push(m), searchFor = (q) => did.push(`looked up ${q}`), newPlaylist = null, only = (what, ...items) => items;
const go = async (link) => { all(sheet, "input")[0].value = link; await sheet.onsubmit({ preventDefault() {} }); };
const said = () => sheet && all(sheet, "p").filter((p) => !p.hidden).map((p) => p.textContent).at(-1);
const fromLibrary = () => createItems().find((i) => i[1] === "Import from a link")[2]({});
"""


def link_sheet(js: str):
    return run(LINK_SHEET + const("createItems") + fn("importLink") + "(async () => {" + js + "})();")


@needs_node
@pytest.mark.parametrize("link", ["https://music.youtube.com/playlist?list=PLabcdefghijkl0123", "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
                                  "https://music.apple.com/us/playlist/road-trip/pl.u-AbCdEf123"])
def test_import_from_a_link_makes_a_playlist_and_opens_it(link):
    got = link_sheet(f"""
    fromLibrary();
    await go(" {link} ");
    console.log(JSON.stringify({{ asked, hash: location.hash, open: !!sheet, said: did.at(-1) }}));
    """)
    assert got == {"asked": [["POST", "/api/my/playlists/import", {"link": link}]], "hash": "#/my/td-0123456789ab", "open": False,
                   "said": "Importing the first 100 songs of Road trip"}


@needs_node
def test_a_link_that_cannot_be_imported_says_why_and_can_be_corrected():
    got = link_sheet("""
    answer = () => { throw new Error("Paste a YouTube Music, Spotify or Apple Music playlist link"); };
    fromLibrary();
    await go("https://example.com/x");
    console.log(JSON.stringify({ said: said(), hash: location.hash, again: !all(sheet, "button").at(-1).disabled }));
    """)
    assert got == {"said": "Paste a YouTube Music, Spotify or Apple Music playlist link", "hash": "#/library", "again": True}


@needs_node
def test_a_link_pasted_on_the_empty_downloads_page_only_lists_its_songs():
    got = link_sheet("const FILL = {" + re.search(r"^  link: .*$", APP.read_text(), re.MULTILINE)[0] + """ };
    FILL.link[2]();
    await go("https://open.spotify.com/album/x");
    console.log(JSON.stringify({ asked, did, open: !!sheet }));
    """)
    assert got == {"asked": [], "did": ["looked up https://open.spotify.com/album/x"], "open": False}


# A playlist's page, over a server that holds one playlist. A change (DELETE, PUT) is answered when the test calls answer().
# `shown` is what was drawn last; go() is what the router does when someone opens another page.
PLAYLIST_PAGE = """
const TOKEN = "t", nothing = () => {}, song = (title) => ({ title, video_id: title.padEnd(11, "0"), artists: ["Juno Vale"] });
const list = { id: "td-1", name: "Road trip", role: "owner", state: "ready", items: [{ id: 1, track: song("Harbour") }, { id: 2, track: song("Lantern") }] };
let answer = null, shown = null, viewSeq = 0, save = null;
const api = async (path, { method = "GET", body } = {}) => {
  if (method !== "GET") await new Promise((r) => { answer = r; });
  if (method === "DELETE") list.items = list.items.filter((i) => !path.endsWith(`/items/${i.id}`));
  if (method === "PUT") list.name = body.name;
  return structuredClone(list);
};
const settle = async () => { for (let k = 0; k < 10; k++) await new Promise((r) => setImmediate(r)); };
const location = { hash: "#/my/td-1" }, view = { querySelector: nothing, replaceChildren(...els) { shown = Object.assign({}, ...els); } };
const go = (hash, title) => { location.hash = hash; fresh(); view.replaceChildren({ title }); };
const SWR = new Map(), swrRead = (k) => SWR.get(k), swrWrite = (k, v) => SWR.set(k, v);
const band = (b) => [b], songs = (tracks, more) => ({ tracks: tracks.map((t) => t.title), ...more }), empty = () => ({ tracks: [] });
const moreButton = (label, open) => ({ open }), showMenu = (a, items) => items, pick = (items, label) => items.find((x) => x[1] === label)[2]();
const editTitle = (title, now, label, fn) => { save = fn; }, loadingBand = () => [{ title: "loading" }], allowed = () => true, only = () => [];
const [h, art, mosaic, byLine, songsAndTime, shuffleButton, roundButton, fillButton, backButton, failed, toast, loadPlaylists] = Array(12).fill(nothing);
"""


def playlist_page(js: str):
    parts = [const("fresh"), const("RENAME"), const("openPlaylistId"), fn("listItems"), fn("vMyPlaylist"), fn("renameHere")]
    return run(PLAYLIST_PAGE + "\n".join(parts) + "\n(async () => {" + js + "\nprocess.exit(); })();")


@needs_node
@pytest.mark.parametrize(("change", "drawn"), [
    ('pick(shown.extra(null, 0), "Remove from this playlist");', ["Road trip", ["Lantern"]]),
    ('pick(shown.controls.find((c) => c && c.open).open({}), "Rename"); save("Summer");', ["Summer", ["Harbour", "Lantern"]]),
], ids=["remove a song", "rename"])
def test_a_changed_playlist_is_drawn_again_only_while_its_page_is_open(change, drawn):
    got = playlist_page(f"""
    await vMyPlaylist("td-1");
    {change}
    await settle();
    answer();
    await settle();
    const stayed = [shown.title, shown.tracks];
    {change}
    await settle();
    go("#/discover", "Home");  // before the server has answered
    answer();
    await settle();
    console.log(JSON.stringify({{ stayed, went: shown.title }}));
    """)
    assert got == {"stayed": drawn, "went": "Home"}


# /api/social/playlists asks the Backrooms, which here never answers; the rest comes at once.
SILENT_BACKROOMS = """
const TOKEN = "t", MINE = { list: [], off: false }, SOCIAL = { withMe: [] }, mine = [{ id: "td-1", name: "Morning", created: 1 }];
const document = { body: { classList: { toggle() {} } } }, location = { hash: "#/discover" };
const api = (path, { method } = {}) => {
  if (path === "/api/social/playlists") return new Promise(() => {});
  if (method === "POST") mine.push({ id: "td-2", name: "New playlist", created: 2 });
  return Promise.resolve(method === "POST" ? mine[1] : [...mine]);
};
let shown = [];
const renderLibrary = () => { shown = MINE.list.map((p) => p.name); }, drawTiles = () => {}, closeFs = () => {}, toast = () => {};
"""


@needs_node
def test_your_own_playlists_do_not_wait_for_the_backrooms():
    social = (APP.parent / "social.js").read_text()
    load_with_me = re.search(r"^async function loadWithMe\(.*?^}$", social, re.MULTILINE | re.DOTALL)[0]
    got = run(SILENT_BACKROOMS + load_with_me + fn("loadPlaylists") + fn("newPlaylist") + """
    loadPlaylists();
    setTimeout(() => {
      const first = shown;
      newPlaylist();
      setTimeout(() => console.log(JSON.stringify({ first, then: shown, hash: location.hash })), 20);
    }, 20);
    """)
    assert got == {"first": ["Morning"], "then": ["New playlist", "Morning"], "hash": "#/my/td-2"}


# Your Library while playlists come in. `answers` are the server's, one for each time it is asked (null: no answer);
# later() runs the timers. rows() are the playlists as Your Library lists them.
LIBRARY = """
let TOKEN = "t", answers = [], timerId = 0;
const timers = new Map();
const LIB = { filter: "playlists" }, GONE = new Map(), SOCIAL = { withMe: [] }, asked = [];
const document = { body: { classList: { toggle() {} } } }, tile = () => null, mosaic = (covers) => covers, likedMenu = null, ownedMenu = null, withMeHref = (p) => p.id;
const setTimeout = (f) => { timers.set(++timerId, f); return timerId; }, clearTimeout = (id) => timers.delete(id);
const settle = async () => { for (let k = 0; k < 10; k++) await new Promise((r) => setImmediate(r)); };
const later = async () => { const due = [...timers.values()]; timers.clear(); for (const f of due) f(); await settle(); };
const loadWithMe = async () => { asked.push("shared"); };
const api = async () => {
  asked.push("yours");
  const got = answers.shift();
  if (!got) throw new Error("no answer");
  return [{ id: "td-1", name: "Road trip", created: 1, ...got }];
};
const loadLibrary = () => asked.push("likes");
let shown = null, draws = 0, home = null;  // home: the box of Home's shortcuts, while Home is open
const rows = () => libraryRows().slice(2).map((r) => [r.sub, r.art]), renderLibrary = () => { shown = rows(); draws++; };
const nothing = () => {}, [tap, onRight, bars, playButton, syncPlays, markFrom, feedNow] = Array(7).fill(nothing);
const $ = () => home, view = { clientWidth: 1280 }, PHONE = () => false, h = (tag, attrs, art) => ({ name: attrs["data-from"], art });
"""


def library(js: str):
    parts = [const("MINE"), const("shownPlaylists"), const("plural"), fn("loadPlaylists"), fn("libraryRows"), fn("drawTiles")]
    return run(LIBRARY + "\n".join(parts) + "\n(async () => {" + js + "\nprocess.exit(); })();")


@needs_node
def test_a_playlist_has_its_cover_in_your_library_as_soon_as_it_is_read():  # a YouTube Music link is often in at the first look
    got = library("""
    home = { replaceChildren(...tiles) { this.tiles = tiles; } };
    answers = [{ state: "ready", count: 8, covers: ["a", "b"] }];
    await loadPlaylists();
    await settle();
    console.log(JSON.stringify({ shown, shortcut: home.tiles.at(-1), again: timers.size }));
    """)
    assert got == {"shown": [["Playlist · 8 songs", ["a", "b"]]], "shortcut": {"name": "Road trip", "art": ["a", "b"]}, "again": 0}


@needs_node
def test_your_library_follows_an_import_to_its_end_on_any_page():
    got = library("""
    answers = [{ state: "importing", count: 0, covers: [] }, null, { state: "ready", count: 20, covers: ["a"] }];
    await loadPlaylists();
    await settle();
    const first = shown;
    await later();  // the network was away for a moment
    const kept = shown;
    await later();
    console.log(JSON.stringify({ first, kept, shown, asked, again: timers.size }));
    """)
    coming = [["Playlist · importing…", []]]
    assert got == {"first": coming, "kept": coming, "shown": [["Playlist · 20 songs", ["a"]]], "again": 0,
                   "asked": ["shared", "yours", "yours", "yours", "likes"]}, "the likes it brought are, the lists friends shared are not"


@needs_node
def test_your_library_is_drawn_again_during_an_import_only_when_a_row_changes():  # a redraw blinks every cover and drops a press
    got = library("""
    const drawn = [], look = async () => { draws = 0; await later(); drawn.push(draws); };
    answers = [{ state: "importing", count: 0, updated: 1, covers: ["a"] }, { state: "importing", count: 20, updated: 2, covers: ["a"] },
      { state: "importing", count: 40, updated: 3, covers: ["a", "b"] }, { state: "ready", count: 40, updated: 4, covers: ["a", "b"] }];
    await loadPlaylists();
    await settle();
    for (let k = 0; k < 3; k++) await look();
    console.log(JSON.stringify({ drawn, shown }));
    """)
    assert got == {"drawn": [0, 1, 1], "shown": [["Playlist · 40 songs", ["a", "b"]]]}, "more songs, another cover, the end"


@needs_node
def test_an_import_is_not_followed_after_signing_out():
    got = library("""
    answers = [{ state: "importing", count: 0, covers: [] }];
    await loadPlaylists();
    TOKEN = "";
    await later();
    console.log(JSON.stringify(asked));
    """)
    assert got == ["shared", "yours"]


@needs_node
def test_a_shared_playlist_you_remove_leaves_your_library_at_once():  # the lists friends shared can take seconds to come again
    social = (APP.parent / "social.js").read_text()
    got = library(re.search(r"^async function leavePlaylist\(.*?^}$", social, re.MULTILINE | re.DOTALL)[0] + """
    const location = { hash: "#/my/td-9" }, PHONE = () => false, said = [], toast = (m) => said.push([m, shown]);
    SOCIAL.withMe = [{ id: "td-9", name: "Mix", by: { name: "Omar" }, covers: [] }];
    answers = [{}, { state: "ready", count: 8, covers: ["a"] }];  // the removal, then your own playlists
    await leavePlaylist({ id: "td-9", name: "Mix" });
    console.log(JSON.stringify(said));
    """)
    assert got == [["Mix is out of your library", [["Playlist · 8 songs", ["a"]]]]]


@needs_node
def test_a_late_answer_does_not_bring_back_a_shared_playlist_you_removed():  # each answer waits until the test lets it through
    social = (APP.parent / "social.js").read_text()
    load_with_me = re.search(r"^async function loadWithMe\(.*?^}$", social, re.MULTILINE | re.DOTALL)[0]
    got = run("""
    const TOKEN = "t", SOCIAL = { withMe: [] }, waiting = [], api = () => new Promise((resolve, reject) => waiting.push({ resolve, reject }));
    """ + load_with_me + """
    (async () => {
      const calls = [loadWithMe(), loadWithMe(), loadWithMe()];
      waiting[2].resolve({ with_me: ["Lake"] });
      await calls[2];
      waiting[0].resolve({ with_me: ["Lake", "Removed"] });
      await calls[0];
      const late = SOCIAL.withMe;
      waiting[1].reject(new Error("no answer"));
      await calls[1];
      console.log(JSON.stringify([late, SOCIAL.withMe]));
    })();
    """)
    assert got == [["Lake"], ["Lake"]]
