"""What the web app shows is what the server has: an import that ends, a like that was not saved, a server that was asleep.
The page's own functions run in node as written, against a small server in memory."""
import json
import re
import shutil
import subprocess
from pathlib import Path

import pytest

WEB = Path(__file__).parents[1] / "src/tapedeck/web"
SRC = "\n".join((WEB / f).read_text() for f in ("app.js", "people.js", "settings.js", "social.js"))
NODE = shutil.which("node")
pytestmark = pytest.mark.skipif(not NODE, reason="node is not installed")


def fn(name: str) -> str:
    """Top-level `function name(...) {...}`, as written (it ends at the first line that is just `}`)."""
    m = re.search(rf"^(?:async )?function {name}\(.*?^}}$", SRC, re.MULTILINE | re.DOTALL)
    assert m, f"the web app has no function {name}"
    return m.group(0) + "\n"


def const(name: str) -> str:
    """Top-level `const name = ...;`, as written: one line, or a block that ends at the first line that is just `};`."""
    m = re.search(rf"^const {name} = (?:[^\n]*;(?: *//[^\n]*)?$|.*?^}};$)", SRC, re.MULTILINE | re.DOTALL)
    assert m, f"the web app has no const {name}"
    return m.group(0) + "\n"


# The server and the parts of the page that only draw. Timers run when a test says so.
PAGE = """
const server = { likes: new Set(), playlists: [], job: null, up: true, saves: true };
const held = [];
const hold = (path) => { let go; held.push([path, new Promise((r) => { go = r; })]); return go; };  // the next answer to `path` waits for go()
const song = (id = "harbour0000") => ({ kind: "song", video_id: id, title: "Harbour", artists: ["Juno Vale"], liked: server.likes.has(id) });
async function fetch(path, opts = {}) {
  const k = held.findIndex(([p]) => p === path);
  if (k >= 0) await held.splice(k, 1)[0][1];
  if (!server.up) throw new TypeError("Failed to fetch");
  if (path === "/api/events") {
    if (!server.saves) return { ok: false, status: 500, json: async () => ({ error: "Something went wrong" }) };
    const { track, event } = JSON.parse(opts.body);
    server.likes[event === "like" ? "add" : "delete"](track.video_id);
  }
  const answer = { "/api/my/import": server.job, "/api/my/playlists": server.playlists, "/api/likes": [...server.likes].map(song), "/api/library": [],
    "/api/social/playlists": { with_me: [] }, "/api/health": { name: "tapedeck", host: "mac" },
    "/api/whoami": { scope: "owner", role: "owner", account: "maya", display_name: "Maya" }, "/api/backrooms": { connected: true }, "/api/profile": { playlists: [], top_artists: [] } }[path.split("?")[0]];
  return { ok: true, status: 200, json: async () => structuredClone(answer) };
}
const settle = async () => { for (let k = 0; k < 40; k++) await new Promise((r) => setImmediate(r)); };
const timers = new Map();
let timerId = 0;
const setTimeout = (f) => { const id = ++timerId; timers.set(id, () => { timers.delete(id); f(); }); return id; }, clearTimeout = (id) => timers.delete(id);
const setInterval = (f) => { timers.set(++timerId, f); return timerId; }, clearInterval = clearTimeout;
const later = async () => { for (const f of [...timers.values()]) f(); await settle(); };

const element = () => ({ hidden: false, dataset: {}, shown: [], classList: { add() {}, remove() {}, toggle() {} }, addEventListener() {}, querySelectorAll: () => [],
  replaceChildren(...x) { this.shown = x; } });
const h = (tag, attrs = {}, ...kids) => Object.assign(element(), { text: attrs.text, shown: kids });
const words = (x) => (x == null || x === false ? "" : typeof x === "string" ? x : Array.isArray(x) ? x.map(words).join(" ") : `${x.text || ""} ${words(x.shown)}`);
const parts = { "#offline": { hidden: true } }, $ = (s) => (parts[s] ||= element()), view = { ...element(), querySelector: () => null }, hearts = [{ dataset: { like: "harbour0000" }, on: false }];
globalThis.document = { body: element(), querySelectorAll: (s) => (s.startsWith("[data-like") ? hearts : []) };
globalThis.location = { hash: "#/discover" };
globalThis.localStorage = { setItem() {} };
Object.defineProperty(globalThis, "navigator", { configurable: true, value: { onLine: true } });
const goTo = async (hash) => { location.hash = hash; route(); await settle(); };
let sidebar = [];  // Your Library, as it was last drawn
const renderLibrary = () => { sidebar = libraryRows().map((r) => r.name); }, setHeart = (b, on) => { b.on = on; };
for (const name of ["signOut", "swrRead", "swrWrite", "resumeStopped", "checkSetup", "startSocial", "updateIn", "drawMe", "offlineBannerText", "drawTiles", "icon", "tile", "mosaic", "playlistArt", "art", "withMeHref", "pageHead", "closeMenu", "showField",
  "pollBusy", "markLibrary", "moved", "vHome", "vSearch", "vActivity", "vAnywhere", "vFriends", "vHistory", "vLibrary", "vCollection", "unreachableText", "fold", "current"]) globalThis[name] = () => null;
let TOKEN = "maya", ME = null, pendingLink = null, adminTimer = null, activityTimer = null, importSending = false, importTimer = null, viewSeq = 0;
const said = [], toast = (words, isError = false, action = null) => { said.push(isError ? "error" : words); undo = action && action.fn; };
const likesPage = [], vLikes = () => likesPage.push(server.likes.has("harbour0000"));  // each time Liked Songs asks for its list: is the song in it?
let undo = null;
globalThis.CSS = { escape: String };
let HOST = "", healthTimer = null, healthInFlight = null;
const calm = { matches: true }, NAV = {}, PROFILE = {}, NO = new Set(), IMPORT_GUIDE = [], SOCIAL = { withMe: [], link: null }, likedMenu = null, ownedMenu = null;
const n = String, plural = (x, what) => `${x} ${what}`, PHONE = () => false, allowed = () => true;
"""
CODE = ("".join(const(name) for name in ("MINE", "GONE", "LIB", "LIKED", "isLiked", "SAVING", "shownPlaylists", "fresh", "LIBRARY_TAB", "vImport", "reachable", "isAdmin"))
        + "".join(fn(name) for name in ("api", "loadPlaylists", "loadLibrary", "loadWithMe", "libraryRows", "importProgress", "importView", "route",
                                      "plainError", "toggleLike", "saveLike", "showLiked",
                                      "setOffline", "health", "checkHealth", "resetPlaylists", "loadMe", "loadBackrooms", "start")))


def page(js: str):
    run = PAGE + CODE + "(async () => {\n" + js + "\n})().catch((e) => { console.error(e); process.exit(1); });"
    out = subprocess.run([NODE, "-e", run], capture_output=True, text=True, timeout=20, check=False)
    assert out.returncode == 0, out.stderr
    return json.loads(out.stdout)


@pytest.mark.parametrize("meanwhile", ["#/import", "#/discover"], ids=["waiting for it", "on another page"])
def test_what_an_import_brought_shows_as_soon_as_it_is_done(meanwhile):
    got = page("""
    const job = (state) => ({ state, total: 2, done: 1, playlists: 1, songs: { total: 1, done: 1, matched: 1 }, likes: { total: 1, done: 1, matched: 1, added: 1 },
      artists: { total: 0, done: 0, matched: 0 }, history: null, missed: [], missed_count: 0 });
    loadPlaylists(); loadLibrary(); await settle();  // the page opens on an empty account
    const before = sidebar;
    server.job = job("matching");
    await goTo("#/import");
    if (location.hash !== """ + json.dumps(meanwhile) + ") await goTo(" + json.dumps(meanwhile) + """);
    await later();
    server.job = job("done");
    server.playlists = [{ id: "td-1", name: "Road trip", count: 1, created: 1, state: "ready" }];
    server.likes.add("harbour0000");
    await later();
    console.log(JSON.stringify({ before, says: words(view), sidebar, likes: LIB.likes, heart: hearts[0].on, asksOn: timers.size }));
    """)
    assert got["before"] == ["Liked Songs", "Downloads"]
    if meanwhile == "#/import":
        assert "Done." in got["says"]
    assert got["sidebar"] == ["Liked Songs", "Downloads", "Road trip"]
    assert (got["likes"], got["heart"]) == (1, True)
    assert got["asksOn"] == 0, "and nobody asks for the import any more"


HEART = "console.log(JSON.stringify({ heart: isLiked(t), shown: hearts[0].on, count: LIB.likes, server: server.likes.has(t.video_id), said, likesPage }));"


def pressed(liked: bool, js: str) -> dict:
    return page(f"if ({json.dumps(liked)}) {{ server.likes.add('harbour0000'); LIKED.add('harbour0000'); }}\nconst t = song();" + js + "await settle();" + HEART)


@pytest.mark.parametrize("trouble", ["up", "saves"], ids=["no answer", "an error"])
@pytest.mark.parametrize("liked", [False, True], ids=["like", "unlike"])
def test_a_heart_that_was_not_saved_goes_back_and_says_so(liked, trouble):
    got = pressed(liked, f"location.hash = '#/library/likes'; server.{trouble} = false; toggleLike(t);")
    assert (got["heart"], got["shown"], got["count"], got["server"]) == (liked, liked, int(liked), liked)
    assert got["said"][-1] == "error"
    assert got["likesPage"] == ([True] if liked else []), "a row that left Liked Songs is there again"


def test_undo_on_liked_songs_asks_for_the_list_once_the_song_is_back_in_it():
    got = pressed(True, "location.hash = '#/library/likes'; toggleLike(t); await settle(); const go = hold('/api/events'); undo(); await settle(); go();")
    assert (got["heart"], got["server"], got["likesPage"]) == (True, True, [True])


def test_two_quick_presses_reach_the_server_in_order():
    got = pressed(False, "const go = hold('/api/events'); toggleLike(t); toggleLike(t); await settle(); go();")
    assert (got["heart"], got["server"]) == (False, False)
    assert got["said"] == ["Added to Liked Songs", "Removed from Liked Songs"]


def test_two_presses_that_were_not_saved_end_where_they_began():
    got = pressed(False, "server.up = false; toggleLike(t); toggleLike(t);")
    assert (got["heart"], got["server"], got["said"][2:]) == (False, False, ["error"])


# The health check finds the server back, or any other request the page makes gets through first.
@pytest.mark.parametrize("first", ["later()", "api('/api/jams')"], ids=["health check", "another request"])
def test_opened_while_the_server_sleeps_everything_is_there_when_it_wakes(first):
    got = page("""
    const shown = () => ({ banner: !$("#offline").hidden, sidebar, heart: hearts[0].on, admin: isAdmin(), backrooms: !!SOCIAL.link });
    server.playlists = [{ id: "td-1", name: "Road trip", count: 1, created: 1, state: "ready" }];
    server.likes.add("harbour0000");
    server.up = false;
    start(); await settle();
    const asleep = shown();
    server.up = true;
    await """ + first + """; await settle();
    console.log(JSON.stringify({ asleep, awake: shown() }));
    """)
    assert got["asleep"] == {"banner": True, "sidebar": ["Liked Songs", "Downloads"], "heart": False, "admin": False, "backrooms": False}
    assert got["awake"] == {"banner": False, "sidebar": ["Liked Songs", "Downloads", "Road trip"], "heart": True, "admin": True, "backrooms": True}
