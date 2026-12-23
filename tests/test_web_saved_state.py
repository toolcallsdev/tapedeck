"""What the web app shows is what the server has: an import that ends, a like that was not saved, a server that was asleep.
The page's own functions run in node as written, against a small server in memory."""
import json
import re
import shutil
import subprocess
from pathlib import Path

import pytest

WEB = Path(__file__).parents[1] / "src/tapedeck/web"
SRC = "\n".join((WEB / f).read_text() for f in ("app.js", "people.js", "social.js"))
NODE = shutil.which("node")
pytestmark = pytest.mark.skipif(not NODE, reason="node is not installed")


def fn(name: str) -> str:
    """Top-level `function name(...) {...}`, as written (it ends at the first line that is just `}`)."""
    m = re.search(rf"^(?:async )?function {name}\(.*?^}}$", SRC, re.MULTILINE | re.DOTALL)
    assert m, f"the web app has no function {name}"
    return m.group(0) + "\n"


def const(name: str) -> str:
    """A one-line top-level `const name = ...;`."""
    m = re.search(rf"^const {name} = .*$", SRC, re.MULTILINE)
    assert m, f"the web app has no const {name}"
    return m.group(0) + "\n"


# The server and the parts of the page that only draw. Timers run when a test says so.
PAGE = """
const server = { likes: new Set(), playlists: [], job: null };
const song = (id = "harbour0000") => ({ kind: "song", video_id: id, title: "Harbour", artists: ["Juno Vale"], liked: server.likes.has(id) });
async function fetch(path) {
  const answer = { "/api/my/import": server.job, "/api/my/playlists": server.playlists, "/api/likes": [...server.likes].map(song), "/api/library": [],
    "/api/social/playlists": { with_me: [] }, "/api/profile": { playlists: [], top_artists: [] } }[path.split("?")[0]];
  return { ok: true, status: 200, json: async () => structuredClone(answer) };
}
const settle = async () => { for (let k = 0; k < 40; k++) await new Promise((r) => setImmediate(r)); };
const timers = new Map();
let timerId = 0;
const setTimeout = (f) => { timers.set(++timerId, f); return timerId; }, clearTimeout = (id) => timers.delete(id);
const later = async () => { const now = [...timers.values()]; timers.clear(); for (const f of now) f(); await settle(); };

const element = () => ({ hidden: false, dataset: {}, shown: [], classList: { add() {}, remove() {}, toggle() {} }, addEventListener() {}, querySelectorAll: () => [],
  replaceChildren(...x) { this.shown = x; } });
const h = (tag, attrs = {}, ...kids) => Object.assign(element(), { text: attrs.text, shown: kids });
const words = (x) => (x == null || x === false ? "" : typeof x === "string" ? x : Array.isArray(x) ? x.map(words).join(" ") : `${x.text || ""} ${words(x.shown)}`);
const parts = {}, $ = (s) => (parts[s] ||= element()), view = element(), hearts = [{ dataset: { like: "harbour0000" }, on: false }];
globalThis.document = { body: element(), querySelectorAll: (s) => (s.startsWith("[data-like") ? hearts : []) };
globalThis.location = { hash: "#/discover" };
const goTo = async (hash) => { location.hash = hash; route(); await settle(); };
let sidebar = [];  // Your Library, as it was last drawn
const renderLibrary = () => { sidebar = libraryRows().map((r) => r.name); }, setHeart = (b, on) => { b.on = on; };
for (const name of ["setOffline", "signOut", "swrWrite", "drawTiles", "icon", "tile", "mosaic", "playlistArt", "art", "withMeHref", "pageHead", "closeMenu", "showField",
  "pollBusy", "markLibrary", "moved", "vHome", "vSearch", "vActivity", "vAnywhere", "vFriends", "vLikes", "vHistory", "vLibrary", "vCollection"]) globalThis[name] = () => null;
let TOKEN = "maya", ME = null, pendingLink = null, adminTimer = null, activityTimer = null, importSending = false, importTimer = null, viewSeq = 0;
const calm = { matches: true }, IMPORT_GUIDE = [], SOCIAL = { withMe: [] }, likedMenu = null, ownedMenu = null;
const n = String, plural = (x, what) => `${x} ${what}`, PHONE = () => false, allowed = () => true;
"""
CODE = ("".join(const(name) for name in ("MINE", "GONE", "LIB", "LIKED", "shownPlaylists", "fresh", "LIBRARY_TAB", "vImport"))
        + "".join(fn(name) for name in ("api", "loadPlaylists", "loadLibrary", "loadWithMe", "libraryRows", "importProgress", "importView", "route")))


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
