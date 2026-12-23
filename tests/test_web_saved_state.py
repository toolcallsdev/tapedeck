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
const server = { likes: new Set(), playlists: [], artists: [], items: [], owned: [], jobs: [], job: null, up: true, saves: true };
const held = [];
const hold = (path) => { let go; held.push([path, new Promise((r) => { go = r; })]); return go; };  // the next answer to `path` waits for go()
const song = (id = "harbour0000", title = id[0].toUpperCase() + id.slice(1).replace(/0+$/, "")) => ({ kind: "song", video_id: id, title, artists: ["Juno Vale"], liked: server.likes.has(id) });
async function fetch(path, opts = {}) {
  const k = held.findIndex(([p]) => p === path);
  if (k >= 0) await held.splice(k, 1)[0][1];
  if (!server.up) throw new TypeError("Failed to fetch");
  if (path === "/api/events") {
    if (!server.saves) return { ok: false, status: 500, json: async () => ({ error: "Something went wrong" }) };
    const { track, event } = JSON.parse(opts.body);
    server.likes[event === "like" ? "add" : "delete"](track.video_id);
  }
  const answer = { "/api/my/import": server.job, "/api/my/playlists": server.playlists, "/api/library": server.owned, "/api/jobs": server.jobs,
    "/api/likes": [...server.likes].map((id) => song(id)), "/api/my/playlists/td-1": { id: "td-1", name: "Road trip", items: server.items },
    "/api/social/playlists": { with_me: [] }, "/api/health": { name: "tapedeck", host: "mac" }, "/api/backrooms": { connected: true },
    "/api/jobs/1/undo": { removed: 1 }, "/api/whoami": { scope: "owner", role: "owner", account: "maya", display_name: "Maya" },
    "/api/profile": { playlists: [], top_artists: server.artists } }[path.split("?")[0]];
  return { ok: true, status: 200, json: async () => structuredClone(answer) };
}
const settle = async () => { for (let k = 0; k < 40; k++) await new Promise((r) => setImmediate(r)); };
const timers = new Map();
let timerId = 0;
const setInterval = (f) => { timers.set(++timerId, f); return timerId; }, clearInterval = (id) => timers.delete(id);
const setTimeout = (f) => { const id = setInterval(() => { clearInterval(id); f(); }); return id; }, clearTimeout = clearInterval;
const later = async () => { for (const f of [...timers.values()]) f(); await settle(); };

const element = () => ({ hidden: false, dataset: {}, shown: [], classList: { add() {}, remove() {}, toggle() {} }, addEventListener() {},
  querySelector: () => null, querySelectorAll: () => [], replaceChildren(...x) { this.shown = x; } });
const h = (tag, attrs = {}, ...kids) => Object.assign(element(), { text: attrs.text, shown: kids });
const words = (x) => (!x || typeof x === "string" ? x || "" : Array.isArray(x) ? x.map(words).join(" ") : `${x.text || ""} ${words(x.shown)}`);
const parts = { "#offline": { hidden: true }, "#busy": { hidden: true } }, $ = (s) => (parts[s] ||= element()), view = element();
const job = (state) => ({ state, total: 2, done: 1, playlists: 1, songs: { total: 1, done: 1, matched: 1 },
  likes: { total: 1, done: 1, matched: 1, added: 1 }, artists: { total: 0, done: 0, matched: 0 } });  // an import, as the server tells of it
const hearts = [{ dataset: { like: "harbour0000" }, on: false }];
globalThis.document = { body: element(), querySelectorAll: (s) => (s.startsWith("[data-like") ? hearts : []) };
globalThis.location = { hash: "#/discover" };
globalThis.localStorage = { setItem() {} };
Object.defineProperty(globalThis, "navigator", { configurable: true, value: { onLine: true } });
const goTo = async (hash) => { location.hash = hash; route(); await settle(); };
let sidebar = [];  // Your Library, as it was last drawn
const renderLibrary = () => { sidebar = libraryRows().map((r) => r.name); }, setHeart = (b, on) => { b.on = on; };
for (const name of ["signOut", "resumeStopped", "checkSetup", "startSocial", "updateIn", "current", "takeOffPage",
  "drawMe", "drawTiles", "showField", "markLibrary", "icon", "tile", "mosaic", "art", "withMeHref", "pageHead", "moved",
  "songs", "songsAndTime", "roundButton", "moreButton",
  "offlineBannerText", "unreachableText", "vHome", "vSearch", "vActivity", "vAnywhere", "vFriends", "vHistory", "vLibrary", "vCollection",
]) globalThis[name] = () => null;
globalThis.CSS = { escape: String };
Object.assign(globalThis, { books: { on: false, leave() {} }, isBook: () => false, bookRows: () => [], loadBooks() {}, forgetUnsent() {}, lastPlaces() {} });  // no Audiobookshelf
let TOKEN = "maya", ME = null, HOST = "", pendingLink = null, viewSeq = 0, undo = null;
let importSending = false, importTimer = null, adminTimer = null, activityTimer = null, healthTimer = null, healthInFlight = null, busyTimer = null, lastBusyAt = 0;
const said = [], toast = (words, isError = false, action = null) => { said.push(isError ? "error" : words); undo = action && action.fn; };
const likesPage = [], vLikes = () => likesPage.push(server.likes.has("harbour0000"));  // Liked Songs asks for its list: is the song in it?
let menu = [], played = [];
const showMenu = (anchor, items) => { menu = items; }, closeMenu = () => { menu = []; }, only = (what, ...items) => items;
const playAll = (tracks) => { played = tracks.map((t) => t.title); };
const band = () => [], loadingBand = band, RENAME = { id: null };
const P = { queue: [], i: -1 }, calm = { matches: true }, NAV = {}, PROFILE = {}, NO = new Set(), IMPORT_GUIDE = [], SOCIAL = { withMe: [], link: null };
const likedMenu = null, ownedMenu = null;
const n = String, plural = (x, what) => `${x} ${what}`, PHONE = () => false, allowed = () => true;
"""
CODE = "".join(map(const, (
    "MINE", "GONE", "LIB", "LIKED", "PRESSED", "SAVING", "DISLIKING", "isLiked", "shownPlaylists", "fresh", "LIBRARY_TAB", "vImport", "reachable", "isAdmin",
    "SWR", "who", "openPlaylistId", "running", "artistsOf",
))) + "".join(map(fn, (
    "api", "plainError", "loadMe", "loadPlaylists", "loadLibrary", "loadWithMe", "loadBackrooms", "resetPlaylists", "libraryRows", "start", "route",
    "importProgress", "importView", "toggleLike", "saveLike", "showLiked", "askLikes", "setOffline", "health", "checkHealth",
    "swrRead", "swrWrite", "vMyPlaylist", "listItems", "openListMenu", "dropFeedCache", "dropPlays", "pollBusy",
)))


def page(js: str):
    run = PAGE + CODE + "(async () => {\n" + js + "\n})().catch((e) => { console.error(e); process.exit(1); });"
    out = subprocess.run([NODE, "-e", run], capture_output=True, text=True, timeout=20, check=False)
    assert out.returncode == 0, out.stderr
    return json.loads(out.stdout)


@pytest.mark.parametrize("meanwhile", ["#/import", "#/discover"], ids=["waiting for it", "on another page"])
def test_what_an_import_brought_shows_as_soon_as_it_is_done(meanwhile):
    got = page("""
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


def test_the_likes_of_an_import_begun_on_an_earlier_visit_show_when_it_is_over():
    got = page("""
    server.playlists = [{ id: "td-1", name: "Road trip", count: 1, created: 1, state: "importing" }];
    start(); await settle();
    const before = LIB.likes;
    server.playlists[0].state = "ready";
    server.likes.add("harbour0000");
    await later();
    console.log(JSON.stringify({ before, likes: LIB.likes, heart: hearts[0].on, asksOn: timers.size }));
    """)
    assert got == {"before": 0, "likes": 1, "heart": True, "asksOn": 0}


def test_an_album_is_in_your_library_once_it_is_downloaded_and_gone_once_that_is_undone():
    got = page("""
    const ask = async () => true, routeName = () => "discover", undoDownload = """ + fn("undo").strip() + """;
    start(); await settle();
    const seen = [], look = () => seen.push([LIB.owned, sidebar]);
    server.jobs = [{ id: 1, status: "running" }];
    pollBusy(true); await settle();
    look();
    server.jobs[0].status = "done";
    server.owned = [{ ...song(), album: "Night Ferry", album_id: "MPREb_1" }];
    await later();
    look();
    server.owned = [];
    await undoDownload(server.jobs[0]); await settle();
    look();
    console.log(JSON.stringify({ seen, asksOn: timers.size }));
    """)
    assert got == {"seen": [[0, ["Liked Songs", "Downloads"]], [1, ["Liked Songs", "Downloads", "Night Ferry"]], [0, ["Liked Songs", "Downloads"]]], "asksOn": 0}


def test_your_library_follows_an_undo_in_manage_server():
    got = page("""
    let press = null, refreshed = 0;
    const adminPage = (part, load, draw) => draw({ jobs: [{ id: 1, status: "done", added: 1, done: 1, can_undo: true, label: "Night Ferry" }] }, () => refreshed++);
    const box = () => null, chip = box, ago = String, setRow = element, twoClickButton = (label, sure, look, sign, fn) => { press = fn; };
    """ + fn("vAdminDownloads") + """
    server.owned = [{ ...song(), album: "Night Ferry", album_id: "MPREb_1" }];
    start(); await settle();
    const before = [LIB.owned, sidebar];
    vAdminDownloads();
    server.owned = [];
    await press(); await settle();
    console.log(JSON.stringify({ before, after: [LIB.owned, sidebar], refreshed }));
    """)
    assert got == {"before": [1, ["Liked Songs", "Downloads", "Night Ferry"]], "after": [0, ["Liked Songs", "Downloads"]], "refreshed": 1}


def test_nobody_asks_for_an_import_after_signing_out():
    assert page("""
    server.job = job("matching");
    await goTo("#/import");
    TOKEN = "";
    await later();
    console.log(timers.size);
    """) == 0


def pressed(liked: bool, js: str) -> dict:
    """One song, liked or not, after `js` pressed its heart: what the page says and what the server has."""
    return page(f"if ({json.dumps(liked)}) {{ server.likes.add('harbour0000'); LIKED.add('harbour0000'); }}" + """
    const t = song();
    """ + js + """
    await settle();
    console.log(JSON.stringify({ heart: isLiked(t), shown: hearts[0].on, count: LIB.likes, server: server.likes.has(t.video_id), said, likesPage }));
    """)


@pytest.mark.parametrize("trouble", ["up", "saves"], ids=["no answer", "an error"])
@pytest.mark.parametrize("liked", [False, True], ids=["like", "unlike"])
def test_a_heart_that_was_not_saved_goes_back_and_says_so(liked, trouble):
    got = pressed(liked, f"location.hash = '#/library/likes'; server.{trouble} = false; toggleLike(t);")
    assert (got["heart"], got["shown"], got["count"], got["server"]) == (liked, liked, int(liked), liked)
    assert got["said"][-1] == "error"
    assert got["likesPage"] == ([True] if liked else []), "a row that left Liked Songs is there again"


def test_undo_on_liked_songs_asks_for_the_list_once_the_song_is_back_in_it():
    got = pressed(True, """
    location.hash = "#/library/likes";
    toggleLike(t); await settle();
    const go = hold("/api/events");
    undo(); await settle(); go();
    """)
    assert (got["heart"], got["server"], got["likesPage"]) == (True, True, [True])


def test_two_quick_presses_reach_the_server_in_order():
    got = pressed(False, "const go = hold('/api/events'); toggleLike(t); toggleLike(t); await settle(); go();")
    assert (got["heart"], got["server"]) == (False, False)
    assert got["said"] == ["Added to Liked Songs", "Removed from Liked Songs"]


def test_two_presses_that_were_not_saved_end_where_they_began():
    got = pressed(False, "server.up = false; toggleLike(t); toggleLike(t);")
    assert (got["heart"], got["server"], got["said"][2:]) == (False, False, ["error"])


def test_an_empty_heart_likes_the_song_after_it_was_unliked_in_the_player():
    got = pressed(True, """
    const row = song();  // the same song on the page of its album: another answer of the server, so another object
    toggleLike(t); await settle();  // the heart in the player, and the row's goes empty too
    toggleLike(row);
    """)
    assert got["said"] == ["Removed from Liked Songs", "Added to Liked Songs"]
    assert (got["heart"], got["shown"], got["server"]) == (True, True, True)


@pytest.mark.parametrize("wait", ["await settle()", ""], ids=["one after the other", "two quick presses"])
def test_an_unlike_that_was_saved_stays_when_the_like_after_it_was_not(wait):
    got = pressed(True, """
    const row = song(), first = hold("/api/events"), second = hold("/api/events");
    toggleLike(t); first(); """ + wait + """;
    toggleLike(t); await settle();
    server.saves = false; second(); await settle();
    said.push(isLiked(row));  // another copy of the song, from before
    """)
    assert (got["heart"], got["shown"], got["server"]) == (False, False, False)
    assert got["said"] == ["Removed from Liked Songs", "Added to Liked Songs", "error", False]


@pytest.mark.parametrize("where", ["view.querySelectorAll = () => [{ track: t }]", "P.queue.push(t)"], ids=["on the page", "in the queue"])
def test_a_heart_that_went_empty_on_another_device_likes_the_song_again(where):
    got = pressed(True, where + """;
    await loadLibrary();
    server.likes.delete(t.video_id);  // on the phone; then this page hears of it
    await loadLibrary();
    said.push(hearts[0].on);
    toggleLike(t);
    """)
    assert got["said"] == [False, "Added to Liked Songs"]
    assert (got["heart"], got["shown"], got["server"]) == (True, True, True)


# Liked Songs as the page draws it: its rows and buttons can be found, pressed and taken away.
LIKED_SONGS = """
const inside = (el) => el.shown.flat(9).filter((x) => x && x.shown).flatMap((x) => [x, ...inside(x)]);
const h = (tag, attrs = {}, ...kids) => ({ ...element(), ...attrs, shown: kids, style: { setProperty() {} }, contains: () => false,
  matches(sel) { return sel.split(", ").includes(`.${(this.class || "").split(" ")[0]}`); },
  querySelectorAll(sel) { return inside(this).filter((x) => x.matches(sel)); },
  querySelector(sel) { return this.querySelectorAll(sel)[0]; },
  closest(sel) { return inside(view).find((x) => x.matches(sel) && inside(x).includes(this)); },
  get isConnected() { return inside(view).includes(this); },
  remove() { const up = [view, ...inside(view)].find((x) => x.shown.flat(9).includes(this)); if (up) up.shown = up.shown.flat(9).filter((x) => x !== this); },
  animate() { return (fading = {}); },
  set textContent(words) { this.text = String(words); this.shown = []; } });
let fading = null, plays = null;
const view = h("main"), calm = { matches: true }, P = { queue: [], i: -1 }, jam = { on: false }, isNow = () => false, feedNow = () => null, mark = () => h("i");
const [art, tile, bars, playGlyph, addButton, shuffleButton, backButton, fillButton, artistLink, albumLink, onRight] = Array(11).fill(mark);
const playList = (list) => { plays = list.map((t) => t.video_id); }, playAll = playList, downloadAll = playList;
const renderQueue = () => {}, failed = (err) => { throw err; }, empty = (ic, title) => h("p", { text: title });
const button = (label) => inside(view).find((x) => x["aria-label"] === label || x.title === label), press = (b) => b.onclick({ stopPropagation() {} });
const playing = (b) => { press(b); return plays; }, rows = () => view.querySelectorAll(".song");
const page = () => ({ rows: rows().map((x) => x.track.video_id), numbers: view.querySelectorAll(".num").map((x) => words(x).trim()), says: words(view.querySelector(".band-m")).trim() });
""" + "".join(map(const, ("songKey", "unwanted", "wanted", "artistsOf", "heart", "minutes", "plural", "roundButton", "routeName", "songsHere", "noLikes"))) + "".join(map(fn, (
    "songsAndTime", "playButton", "band", "songs", "showing", "vLikes", "toggleLike", "saveLike", "takeOffPage", "dontRecommend", "fold",
))) + """
const route = vLikes;
["harbour0000", "lantern0000", "meadow00000"].forEach((id) => server.likes.add(id));
location.hash = "#/library/likes";
await vLikes();
"""


@pytest.mark.parametrize("off", ["press(heart(rows()[1].track))", "toggleLike(song('lantern0000'))", "dontRecommend(rows()[1].track)"],
                         ids=["its heart", "the heart in the player", "don't recommend"])
def test_a_song_that_leaves_liked_songs_leaves_its_count_and_play_too(off):
    got = page(LIKED_SONGS + off + """; await settle();
    console.log(JSON.stringify({ ...page(), play: playing(button("Play Liked Songs")), row: playing(rows()[0].querySelector(".n")), download: playing(button("Download all")) }));
    """)
    left = ["harbour0000", "meadow00000"]
    assert got == {"rows": left, "numbers": ["1", "2"], "says": "2 songs", "play": left, "row": left, "download": left}


@pytest.mark.parametrize("off", ["press(heart(rows()[0].track))", "dontRecommend(rows()[0].track)"], ids=["unliked", "don't recommend"])
def test_a_song_that_left_liked_songs_stays_away_when_the_next_unlike_is_not_saved(off):
    got = page(LIKED_SONGS + off + """; await settle();
    server.up = false;
    press(heart(rows()[0].track)); await settle();
    console.log(JSON.stringify(page()));
    """)
    assert got == {"rows": ["lantern0000", "meadow00000"], "numbers": ["1", "2"], "says": "2 songs"}


def test_a_song_whose_unlike_is_on_its_way_stays_away_when_another_unlike_is_not_saved():
    got = page(LIKED_SONGS + """
    const go = hold("/api/events");
    press(heart(rows()[0].track)); await settle();
    server.saves = false;
    press(heart(rows()[0].track)); await settle();
    const meanwhile = page();
    server.saves = true; go(); await settle();
    console.log(JSON.stringify([meanwhile, page()]));
    """)
    assert got == [{"rows": ["lantern0000", "meadow00000"], "numbers": ["1", "2"], "says": "2 songs"}] * 2


LEAVES = pytest.mark.parametrize("off", ["press(heart(rows()[1].track))", "toggleLike(song('lantern0000'))", "dontRecommend(rows()[1].track)"],
                                 ids=["its heart", "the heart in the player", "don't recommend"])


@LEAVES
@pytest.mark.parametrize("read", ["await vLikes(); count = LIB.likes;", "await loadLibrary(); count = LIB.likes; await vLikes();"], ids=["Liked Songs is opened", "Your Library is read"])
def test_a_song_liked_again_on_another_device_is_back_in_liked_songs(off, read):
    got = page(LIKED_SONGS + "await loadLibrary();" + off + """; await settle();
    const away = [LIB.likes, server.likes.size];
    server.likes = new Set(["harbour0000", "lantern0000", "meadow00000"]);  // on the phone
    let count;
    """ + read + """
    console.log(JSON.stringify({ away, count, ...page(), heart: isLiked(song("lantern0000")) }));
    """)
    assert got == {"away": [2, 2], "count": 3, "rows": ["harbour0000", "lantern0000", "meadow00000"], "numbers": ["1", "2", "3"], "says": "3 songs", "heart": True}


@LEAVES
def test_a_song_on_its_way_out_of_liked_songs_stays_away_when_the_page_is_opened_again(off):
    got = page(LIKED_SONGS + """
    const go = hold("/api/events");
    """ + off + """; await settle();
    await vLikes();  // the server still has it as liked
    const meanwhile = page().rows;
    go(); await settle();
    await vLikes();
    console.log(JSON.stringify([meanwhile, page().rows]));
    """)
    assert got == [["harbour0000", "meadow00000"]] * 2


def test_likes_read_between_two_quick_presses_do_not_undo_the_last_one():
    got = pressed(True, """
    toggleLike(t); await settle();
    const read = hold("/api/likes"), loading = loadLibrary(), first = hold("/api/events"), second = hold("/api/events");
    toggleLike(t); toggleLike(t); first(); await settle();
    read(); await loading;  // the server has the first of the two
    second();
    """)
    assert (got["heart"], got["shown"], got["count"], got["server"]) == (False, False, 0, False)


def test_likes_read_before_an_unlike_was_saved_do_not_bring_the_heart_back():
    got = pressed(True, """
    const ask = fetch;
    let answer;
    fetch = async (path, opts) => {  // the server reads the likes when asked, and they arrive with answer()
      const r = await ask(path, opts);
      if (path === "/api/likes") await new Promise((go) => { answer = go; });
      return r;
    };
    const saved = hold("/api/events");
    toggleLike(t); await settle();
    const loading = loadLibrary(); await settle();
    saved(); await settle();
    answer(); await loading;
    """)
    assert (got["heart"], got["shown"], got["count"], got["server"]) == (False, False, 0, False)


def test_a_dont_recommend_that_was_not_saved_leaves_the_heart_to_the_server():
    got = page(LIKED_SONGS + """
    await loadLibrary();
    server.likes.delete("harbour0000");  // on the phone, which this page has not heard of
    server.up = false;
    await dontRecommend(rows()[0].track);
    const away = [hearts[0].on, LIB.likes];
    server.up = true;
    await later();
    console.log(JSON.stringify([away, [hearts[0].on, LIB.likes]]));
    """)
    assert got == [[True, 3], [False, 2]]


def test_liked_songs_says_it_is_empty_after_the_last_one_left():
    got = page(LIKED_SONGS + """
    for (const row of rows()) press(heart(row.track));
    await settle();
    console.log(JSON.stringify(words(view)));
    """)
    assert "Songs you like will appear here" in got


def test_the_last_song_that_leaves_liked_songs_leaves_the_next_page_alone():
    got = page(LIKED_SONGS + """
    for (const row of rows().slice(1)) press(heart(row.track));
    calm.matches = false;
    press(heart(rows()[0].track));
    view.replaceChildren(h("p", { text: "Home" }));  // opened while the row still fades
    fading.onfinish();
    console.log(JSON.stringify(words(view).trim()));
    """)
    assert got == "Home"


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


def test_a_heart_pressed_while_the_server_slept_shows_what_is_saved_when_it_wakes():
    got = pressed(False, """
    server.likes.add(t.video_id);  // liked before, which a page opened now can't know
    server.up = false;
    start(); await settle();
    toggleLike(t); await settle();
    said.push(hearts[0].on);
    server.up = true;
    await later();
    """)
    assert got["said"] == ["Added to Liked Songs", "error", False]
    assert (got["heart"], got["shown"], got["count"], got["server"]) == (True, True, 1, True)


def test_a_heart_stays_as_the_page_drew_it_while_the_likes_can_not_be_read():
    got = pressed(True, """
    hearts[0].on = isLiked(t);  // Home, drawn from its remembered answer
    server.up = false;
    start(); await settle();
    """)
    assert (got["heart"], got["shown"]) == (True, True), "a press does what the heart shows"


@pytest.mark.parametrize("liked", [False, True], ids=["like", "unlike"])
@pytest.mark.parametrize("when", ["after the likes were read", "still on its way to the server"])
def test_a_heart_pressed_while_the_library_loads_stays_as_pressed(liked, when):
    got = pressed(liked, """
    const press = async () => { toggleLike(t); await settle(); };
    if (""" + json.dumps(when.startswith("after")) + """) {
      const profile = hold("/api/profile"), loading = loadLibrary();  // pictures of artists can take the server seconds
      await settle(); await press(); profile(); await loading;
    } else {
      const saved = hold("/api/events");
      await press(); await loadLibrary(); saved();
    }
    """)
    assert (got["heart"], got["shown"], got["count"], got["server"]) == (not liked, not liked, int(not liked), not liked)


def test_the_menu_of_a_playlist_plays_the_songs_that_are_in_it_now():
    assert page("""
    server.items = [{ id: 1, track: song() }];
    await goTo("#/my/td-1"); await goTo("#/discover");  // its page was open once
    server.items.push({ id: 2, track: song("lantern0000", "Lantern") });  // from another page, or on another device
    showMenu({}, ["the menu of another list"]);
    const go = hold("/api/my/playlists/td-1"), opening = openListMenu({}, "td-1");
    const meanwhile = menu;
    go(); await opening;
    menu.find((item) => item[1] === "Play")[2]();
    console.log(JSON.stringify([meanwhile, played]));
    """) == [[], ["Harbour", "Lantern"]]


def test_the_next_person_to_sign_in_sees_all_of_their_library_and_only_their_hearts():
    got = page("""
    start(); await settle();
    LIB.filter = "artists"; renderLibrary();  // Maya presses the Artists chip, then signs out
    toggleLike(song()); await settle();
    const maya = [sidebar, hearts[0].on];
    server.playlists = [{ id: "td-2", name: "Gym", count: 3, created: 1, state: "ready" }];
    server.likes.clear();
    TOKEN = "sara"; start(); await settle();
    console.log(JSON.stringify([maya, [sidebar, hearts[0].on]]));
    """)
    assert got == [[[], True], [["Liked Songs", "Downloads", "Gym"], False]]


def test_your_library_shows_everything_again_when_the_artists_it_was_down_to_are_gone():
    got = page("""
    server.artists = [{ name: "Juno Vale", artist_id: "UC1" }];
    start(); await settle();
    LIB.filter = "artists"; renderLibrary();  // the Artists chip; it goes away with the last artist
    const before = sidebar;
    server.artists = [];
    dropPlays(); await settle();  // the listening history was cleared
    console.log(JSON.stringify([before, sidebar]));
    """)
    assert got == [["Juno Vale"], ["Liked Songs", "Downloads"]]


@pytest.mark.parametrize("chip", ["playlists", "artists"])
def test_your_library_keeps_the_chosen_kind_while_it_has_something(chip):
    got = page("""
    server.artists = [{ name: "Juno Vale", artist_id: "UC1" }];
    start(); await settle();
    LIB.filter = """ + json.dumps(chip) + """;
    dropPlays(); await settle();  // one song was removed from the history
    console.log(JSON.stringify(sidebar));
    """)
    assert got == (["Juno Vale"] if chip == "artists" else ["Liked Songs", "Downloads"])


# Signing out as it is, in a browser that keeps what is saved for every tab.
SIGN_OUT = """
globalThis.localStorage = Object.create({ getItem(k) { return this[k] ?? null; }, setItem(k, v) { this[k] = v; }, removeItem(k) { delete this[k]; } });
globalThis.window = {};
const nothing = () => {}, handoff = { detach: nothing }, audio = { pause: nothing, removeAttribute: nothing, load: nothing }, P = {}, S = {};
const updateTimer = null, busyTimer = null, sendDeletes = async () => {};
const [stopSocial, closeFs, closeRight, endSleep, renderNow, reportNow] = Array(6).fill(nothing);
""" + fn("signOut") + "globalThis.signOut = signOut;\n"


@pytest.mark.parametrize(("token", "left"), [("newer", ["tapedeck.token", "tapedeck.recent"]), ("maya", [])], ids=["another tab signed in again", "the only session"])
def test_a_session_that_ended_clears_only_what_it_saved(token, left):
    got = page(SIGN_OUT + f"Object.assign(localStorage, {{ 'tapedeck.token': '{token}', 'tapedeck.recent': '[]' }});" + """
    location.hash = "#/shared/AbC";
    fetch = async () => ({ status: 401, ok: false, json: async () => ({}) });  // this page still asks with its old token
    await api("/api/jams").catch(nothing);
    console.log(JSON.stringify({ here: TOKEN, saved: Object.keys(localStorage), page: location.hash }));
    """)
    assert got == {"here": "", "saved": left, "page": "#/shared/AbC"}, "and the link that was open waits for the next sign-in"


SETTINGS_BUTTON = re.search(r'pillButton\("Sign out", .*?"ghost"\)', SRC).group(0)


@pytest.mark.parametrize("button", ["(openAccount({}), menu.find((item) => item[1] === 'Sign out')[2])", SETTINGS_BUTTON], ids=["the account menu", "Settings"])
def test_after_sign_out_the_next_person_starts_at_home(button):
    got = page(SIGN_OUT + fn("signOutHere") + fn("openAccount") + """
    const drawn = [], pillButton = (label, press) => press;
    globalThis.vAdmin = (part) => drawn.push(`admin ${part}`);
    globalThis.vHome = () => drawn.push("home");
    globalThis.history = { state: { n: 3 }, replaceState(state, title, to) { this.state = state; location.hash = to; } };
    localStorage.setItem("tapedeck.token", "newer");  // another tab signed in since: Sign out still means this browser
    await goTo("#/admin/users");
    (""" + button + """)();
    const left = Object.keys(localStorage);
    TOKEN = "ben"; start(); await settle();
    console.log(JSON.stringify({ drawn, left, n: history.state.n }));
    """)
    assert got == {"drawn": ["admin users", "home"], "left": [], "n": 3}
