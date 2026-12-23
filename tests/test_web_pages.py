"""The web app's pages: Home, Search, Activity, one of your playlists and Profile. Their functions run in node as written, as in
test_web_bughunt.py, over a small page in which things can be found, pressed and replaced."""
import json
import re

import pytest
from test_web_bughunt import APP, NODE, const, fn, run

pytestmark = pytest.mark.skipif(not NODE, reason="node is not installed")
UI = (APP.parent / "ui.js").read_text()
H = re.search(r"^function h\(.*?^}$", UI, re.MULTILINE | re.DOTALL)[0] + "\n" + re.search(r"^const icon = .*$", UI, re.MULTILINE)[0] + "\n"

# Elements in a tree, found by tag, .class, #id and [attribute="value"]. A disabled button takes no press.
PAGE = r"""
class El {
  nodeType = 1; children = []; parentNode = null; attrs = {}; on = {}; className = ""; words = ""; value = ""; disabled = false;
  classList = { add() {}, remove() {}, toggle() {}, replace() {} };
  constructor(tag) { this.tag = tag; }
  get textContent() { return this.words + this.children.map((k) => k.textContent).join(""); }
  set textContent(s) { this.words = String(s); this.children = []; }
  get isConnected() { return this === view || !!this.parentNode && this.parentNode.isConnected; }
  get childElementCount() { return this.children.length; }
  setAttribute(k, v) { this.attrs[k] = String(v); if (k === "disabled") this.disabled = true; }
  append(...kids) { for (const k of kids) { k.parentNode = this; this.children.push(k); } }
  replaceChildren(...kids) { for (const k of this.children) k.parentNode = null; this.children = []; this.append(...kids); }
  replaceWith(...els) {
    const up = this.parentNode;
    up.children.splice(up.children.indexOf(this), 1, ...els);
    this.parentNode = null;
    for (const el of els) el.parentNode = up;
  }
  after(el) { this.replaceWith(this, el); }
  remove() { if (this.parentNode) this.replaceWith(); }
  focus() {} select() {}
  addEventListener(name, f) { (this.on[name] ||= []).push(f); }
  fire(type) { for (const f of this.on[type] || []) f({ type, target: this, currentTarget: this, preventDefault() {}, stopPropagation() {} }); }
  click() { if (!this.disabled) this.fire("click"); }
  matches(sel) {
    const [, tag, rest] = /^(\w*)(.*)$/.exec(sel), has = this.className.split(" ");
    return (!tag || tag === this.tag) && [...rest.matchAll(/\.([\w-]+)|#([\w-]+)|\[([\w-]+)="([^"]*)"\]/g)]
      .every(([, cls, id, k, v]) => (cls ? has.includes(cls) : id ? this.attrs.id === id : this.attrs[k] === v));
  }
  closest(sel) { return this.matches(sel) ? this : this.parentNode && this.parentNode.closest(sel); }
  querySelectorAll(sel) {
    const all = (el) => el.children.flatMap((k) => (k.children ? [k, ...all(k)] : []));
    const fits = (el, [last, up]) => el.matches(last) && (!up || !!el.parentNode.closest(up));
    return all(this).filter((el) => sel.split(", ").some((s) => fits(el, s.split(" ").reverse())));
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
}
const view = new El("main"), TOKEN = "t", nothing = () => {}, el = () => new El("div");
const document = { createElement: (tag) => new El(tag), createTextNode: (s) => ({ nodeType: 3, textContent: s }),
  addEventListener: nothing, removeEventListener: nothing };
const settle = async () => { for (let k = 0; k < 20; k++) await new Promise((r) => setImmediate(r)); };
let viewSeq = 0;
"""


def page(parts: list[str], js: str):
    return run(PAGE + H + const("fresh") + "\n" + "\n".join(parts) + "\n(async () => {" + js + "\nprocess.exit(); })();")


@pytest.mark.parametrize(("account", "says"), [
    ("owner", {"Night Ferry": "You", "Paper Lanterns": "An agent", "Harbour Lights": "sara", "From the first version": "You"}),
    ("sara", {"Harbour Lights": "You"}),
])
def test_activity_says_who_started_a_download(account, says):  # the owner is sent everyone's, a person only their own
    actors = {"Night Ferry": "owner", "Paper Lanterns": "agent", "Harbour Lights": "sara", "From the first version": None}
    jobs = [{"id": k, "label": label, "actor": actors[label], "status": "done", "total": 9, "done": 9} for k, label in enumerate(says)]
    parts = [const(n) for n in ("running", "when", "sect", "box", "setRow", "pillButton", "plural")] + [fn("vActivity"), fn("jobRow")]
    got = page(parts, f"""
    // The page was opened at Activity: who is signed in is not known yet.
    globalThis.ME = null;
    globalThis.activityTimer = null;
    globalThis.loadMe = async () => {{ await settle(); ME = {json.dumps({"account": account})}; }};
    Object.assign(globalThis, {{ api: async () => {json.dumps(jobs)}, pageHead: el, loadingRows: () => [el()] }});
    await vActivity();
    const rows = view.querySelectorAll(".set-t").map((x) => x.children.map((k) => k.textContent));
    console.log(JSON.stringify(Object.fromEntries(rows.map(([label, line]) => [label, line.split(" · ")[0]]))));
    """)
    assert got == says


# The Search page, where type() stops after each piece until it is answered. press() is a click on something in the results.
SEARCH = """
const kept = { "tapedeck.recent": JSON.stringify(["abba", "queen"]) };
globalThis.localStorage = { getItem: (k) => kept[k] ?? null, setItem: (k, v) => { kept[k] = v; } };
const searchOut = new El("div"), LIB = { artists: [] };
view.append(searchOut);
let searchAbort = null;
const location = { hash: "#/search" }, asked = [];
const api = async (path) => { asked.push(path); return { songs: [{ title: "One More Time" }], tracks: [], title: "Harbour" }; };
const songs = (list = []) => h("b", { class: "hit", text: list.map((t) => t.title).join() }), allResults = () => [songs()], includeVideos = () => false, allowed = () => false, tap = () => ({});
const boneRows = el, boneShelf = el, empty = el, plural = nothing;
const failed = (err) => { throw err; }, sectionHead = (title, sub, end) => h("div", {}, end);
const press = (sel) => { searchOut.querySelector(sel).click(); if (searchOut.onclick) searchOut.onclick(); searchOut.fire("click"); };
const type = async (...pieces) => { for (const q of pieces) { S.q = q; await runSearch(); } };
"""
SEARCH_PAGE = [SEARCH, *map(const, ("SPOTIFY", "S", "saveRecent")), *map(fn, ("ytLink", "recentSearches", "rememberSearch", "runSearch", "searchStart"))]


@pytest.mark.parametrize(("js", "kept"), [
    ('await type("da", "daft", "daft pu", "daft punk"); press(".hit");', ["daft punk", "abba", "queen"]),
    ('await type("da", "https://open.spotify.com/album/1"); press(".hit");', ["abba", "queen"]),
    ('await type("da", "https://youtu.be/harbour0000"); press(".hit");', ["abba", "queen"]),
    ('await type("daft", ""); press(".more-link");', []),
], ids=["a result", "a song of a pasted link", "a pasted song", "Clear"])
def test_recent_searches_keeps_only_the_search_whose_result_was_pressed(js, kept):
    assert page(SEARCH_PAGE, js + "console.log(JSON.stringify(recentSearches()));") == kept


@pytest.mark.parametrize(("shared", "opens"), [
    ('kind: "playlist", playlist_id: "PLabcdefghijkl"', "#/playlist/PLabcdefghijkl"), ('kind: "album", album_id: "MPREb_4GqZ7abcdef"', "#/album/MPREb_4GqZ7abcdef"),
    ('kind: "artist", artist_id: "UCabcdefghijklmnopqrstuv"', "#/artist/UCabcdefghijklmnopqrstuv")], ids=["playlist", "album", "artist"])
@pytest.mark.parametrize("copied", ["shareLink(t)", 'shareText(t).replace("\\n", "")'], ids=["the link", "all that Share copies"])  # a field drops line breaks
def test_a_link_from_share_opens_in_search_what_it_points_to(shared, opens, copied):
    got = page([*SEARCH_PAGE, *map(const, ("YTM", "SPOTIFY_URI_RE", "artistsOf")), fn("shareLink"), fn("shareText")], f"""
    const t = {{ title: "Night Ferry", artists: ["Juno Vale"], {shared} }};
    await type({copied});
    console.log(JSON.stringify([location.hash, asked]));
    """)
    assert got == [opens, []]


def test_a_song_link_pasted_in_search_shows_that_song():
    got = page(SEARCH_PAGE, """
    await type("https://music.youtube.com/watch?v=harbour0000&si=x");
    console.log(JSON.stringify([location.hash, asked, searchOut.textContent]));
    """)
    assert got == ["#/search", ["/api/track/harbour0000"], "Harbour"]


# Home, whose first answer is there at once. A refresh is answered when the test calls the next of `waiting`. No title: it failed.
HOME = """
const COLD_START = "", kept = {}, swrWrite = (k, v) => { kept[k] = v; }, feedNow = () => kept.feed || null, waiting = [];
let first = "Old picks";
const feed = (title) => ({ shelves: [{ id: "genius-mix", title, items: [{}] }] });
const askFeed = async (refresh) => {
  const title = refresh ? await new Promise((r) => waiting.push(r)) : first;
  if (!title) throw new Error("no answer");
  return feed(title);
};
const isMix = () => false, cleanFeed = (x) => x, homeHead = (tool) => h("header", {}, tool), loadingHome = () => [el()];
const quickPicks = (s) => h("section", { class: "quick", text: s.title }), failed = (err, again) => h("button", { class: "err", onclick: again });
const [drawTiles, placeFriends, toast, plainError] = Array(4).fill(nothing);
const button = () => view.querySelector('[aria-label="Refresh"]'), shown = () => (view.querySelector(".quick") || {}).textContent;
"""


@pytest.mark.parametrize(("answer", "then"), [("New picks", "New picks"), ("", "Old picks")], ids=["answered", "failed"])
def test_refresh_on_home_is_busy_until_the_new_home_is_there(answer, then):
    got = page([HOME, const("roundButton"), fn("vHome")], f"""
    await vHome();
    button().click();
    button().click();
    vHome(true);  // pulling the page down on a phone
    await settle();
    const busy = [button().disabled, waiting.length, shown()];
    waiting[0]({json.dumps(answer)});
    await settle();
    const after = [button().disabled, shown()];
    button().click();
    console.log(JSON.stringify({{ busy, after, asked: waiting.length }}));
    """)
    assert got == {"busy": [True, 1, "Old picks"], "after": [False, then], "asked": 2}


def test_try_again_on_home_works_more_than_once():
    got = page([HOME, const("roundButton"), fn("vHome")], """
    first = "";
    await vHome();
    view.querySelector(".err").click();
    waiting[0]("");
    await settle();
    view.querySelector(".err").click();
    waiting[1]("New picks");
    await settle();
    console.log(JSON.stringify(shown()));
    """)
    assert got == "New picks"


# A playlist that is still being imported. later() is the page's next look at it: its timers run when the test says so.
IMPORTING = """
const ID = "td-1", kept = {}, swrRead = (k) => kept[k] || null, swrWrite = (k, v) => { kept[k] = v; };
const song = (title) => ({ track: { title, video_id: title } }), list = { id: ID, name: "Road trip", state: "importing", items: [song("Harbour")] };
const may = new Set(), imports = [];  // what this person may do, and the imports they asked for
let trouble = null;
const api = async (path, { method, body } = {}) => {
  if (trouble) throw trouble;
  if (method === "PUT") list.name = body.name;
  if (method === "POST") { imports.push([path, body]); list.state = "importing"; }
  return structuredClone(list);
};
let timers = [];
const setTimeout = (f) => timers.push(f), clearTimeout = nothing;
const later = async () => { for (const f of timers.splice(0)) f(); await settle(); };
const location = { hash: `#/my/${ID}` }, allowed = (what) => may.has(what), only = () => [], loadingBand = () => [el()], empty = el;
const band = ({ title, controls, notes }) => [h("header", { class: "band" }, h("h1", { text: title }), controls, notes)];
const moreButton = (label, open) => Object.assign(h("button", { class: "more" }), { items() { return open(this); } }), showMenu = (a, items) => items;
const choose = (label) => view.querySelector(".more").items().find((x) => x[1] === label)[2]();
const songs = (tracks) => h("div", {}, tracks.map((t) => h("p", { class: "song", text: t.title })));
const rows = () => view.querySelectorAll(".song").map((x) => x.textContent), notes = () => view.querySelectorAll(".note").map((x) => x.textContent);
const [mosaic, art, songsAndTime, shuffleButton, roundButton, fillButton, loadPlaylists, toast] = Array(8).fill(nothing);
const backButton = el, failed = (err) => h("div", { class: "err", text: err.message });
"""
PEOPLE = (APP.parent / "people.js").read_text()
ACT = re.search(r"^function act\(.*?^}$", PEOPLE, re.MULTILINE | re.DOTALL)[0]
SETTINGS_OWNER = re.search(r"^const isOwner = .*$", (APP.parent / "settings.js").read_text(), re.MULTILINE)[0]
IMPORT_PAGE = [IMPORTING, *map(const, ("openPlaylistId", "RENAME", "plural", "pillButton")), ACT, *map(fn, ("listItems", "vMyPlaylist", "renameHere", "editTitle", "askDelete"))]


@pytest.mark.parametrize(("chosen", "shown", "cancel"), [
    ("Rename", ".title-edit", ".title-edit .ghost"), ("Delete playlist", ".del-pill", ".del-cancel"),
])
def test_what_you_opened_on_a_playlist_stays_while_its_songs_come_in(chosen, shown, cancel):
    got = page(IMPORT_PAGE, f"""
    await vMyPlaylist(ID);
    const looking = later();  // the server is already answering when it is chosen
    choose("{chosen}");
    await looking;
    list.items.push(song("Lantern"));
    await later();
    const open = [!!view.querySelector("{shown}"), rows()];
    list.state = "ready";
    if (open[0]) view.querySelector("{cancel}").click();
    await later();
    console.log(JSON.stringify({{ open, then: rows() }}));
    """)
    assert got == {"open": [True, ["Harbour"]], "then": ["Harbour", "Lantern"]}


def test_a_playlist_stays_when_one_look_at_its_import_fails():
    got = page(IMPORT_PAGE, """
    await vMyPlaylist(ID);
    trouble = new TypeError("Failed to fetch");
    await later();
    const away = [rows(), !!view.querySelector(".err")];
    trouble = null;
    list.items.push(song("Lantern"));
    await later();
    const back = rows();
    trouble = Object.assign(new Error("no such playlist"), { status: 404 });  // deleted on another device
    await later();
    console.log(JSON.stringify({ away, back, gone: view.textContent }));
    """)
    assert got == {"away": [["Harbour"], False], "back": ["Harbour", "Lantern"], "gone": "no such playlist"}


def test_a_playlist_can_be_renamed_from_your_library_while_its_songs_come_in():
    got = page(IMPORT_PAGE, """
    kept[`my:${ID}`] = { ...list, items: [] };  // as it was when it was last open
    RENAME.id = ID;
    await vMyPlaylist(ID);
    await later();
    const field = view.querySelector(".title-field");
    if (field) { field.value = "Summer"; view.querySelector(".title-edit").fire("submit"); }
    await settle();
    list.items.push(song("Lantern"));
    await later();
    console.log(JSON.stringify([view.querySelector(".band h1").textContent, rows()]));
    """)
    assert got == ["Summer", ["Harbour", "Lantern"]]


@pytest.mark.parametrize(("missed", "says"), [
    (["Lantern — Juno Vale", "Meadow — Juno Vale"], "2 songs weren't found on YouTube Music"), (["Lantern — Juno Vale"], "1 song wasn't found on YouTube Music")])
def test_a_playlist_from_a_link_names_the_songs_that_were_not_found(missed, says):
    got = page(IMPORT_PAGE, f"""
    Object.assign(list, {{ state: "ready", missed: {json.dumps(missed)} }});
    await vMyPlaylist(ID);
    console.log(JSON.stringify(view.querySelectorAll(".note summary, .note li").map((x) => x.textContent)));
    """)
    assert got == [says, *missed]


RETRY = 'const retry = () => view.querySelectorAll("button").find((b) => b.textContent === "Retry");'
LINK = "https://open.spotify.com/playlist/1"


def test_an_import_that_stopped_goes_on_in_the_same_playlist():
    got = page(IMPORT_PAGE, RETRY + f"""
    may.add("import");
    Object.assign(list, {{ state: "failed", source_url: "{LINK}" }});
    await vMyPlaylist(ID);
    const stopped = notes();
    retry().click();
    retry().click();  // a second press while the link is read
    await settle();
    const going = notes();
    list.items.push(song("Lantern"));
    list.state = "ready";
    await later();
    console.log(JSON.stringify({{ stopped, imports, going, then: [rows(), notes()] }}));
    """)
    assert got == {"stopped": ["Import stopped. Retry"], "imports": [["/api/my/playlists/import", {"link": LINK, "into": "td-1"}]],
                   "going": ["Still bringing in songs…"], "then": [["Harbour", "Lantern"], []]}


@pytest.mark.parametrize(("link", "may"), [("export:spotify:3", "import"), (LINK, "social")], ids=["out of an export", "may not import"])
def test_an_import_that_stopped_offers_no_retry_the_server_would_refuse(link, may):
    got = page(IMPORT_PAGE, f"""
    may.add("{may}");
    Object.assign(list, {{ state: "failed", source_url: "{link}" }});
    await vMyPlaylist(ID);
    console.log(JSON.stringify(notes()));
    """)
    assert got == ["Import stopped."]


def away_from_home(address: str, server: str) -> str:
    """The page about listening away from home, open at `address`. server: "mac", or "" for any other (/api/health tells)."""
    here = f"const HOST = {json.dumps(server)}, location = new URL({json.dumps(address)});"
    return page([here, fn("anywhereParts")], """
    view.append(h("div", {}, ...anywhereParts()));
    console.log(JSON.stringify(view.textContent));
    """)


@pytest.mark.parametrize(("server", "address", "says", "never"), [
    ("mac", "http://192.168.1.20:4540", ["On your Mac", "Listen Anywhere"], "computer"),
    ("", "http://192.168.1.20:8080", ["On the computer that runs Tapedeck", "tailscale.com/download", "http://100.101.102.103:8080,"], "Mac"),
    ("", "http://192.168.1.20", ["http://100.101.102.103,"], "Mac"),
    ("", "https://music.example.com:8443", ["http://100.101.102.103:4540,"], "Mac"),
], ids=["a Mac", "Docker, Linux, Windows or a Chromebook", "on port 80", "behind a proxy"])
def test_the_way_to_listen_away_from_home_fits_the_server(server, address, says, never):
    text = away_from_home(address, server)
    assert all(words in text for words in says)
    assert never not in text


@pytest.mark.parametrize(("address", "says"), [
    ("http://192.168.1.20:4540", "This address only works at home."), ("http://172.20.0.5:4540", "This address only works at home."), ("http://nas.local:4540", "This address only works at home."),
    ("https://mini.tail1234.ts.net", "This address works anywhere"), ("http://100.101.102.103:4540", "This address works anywhere"),
    ("https://music.example.com", None), ("http://172.40.0.5:4540", None), ("http://nas:4540", None), ("http://localhost:4540", None),
], ids=lambda x: x and x.split("//")[-1])
def test_an_address_is_called_home_only_when_it_is(address, says):  # "nas" may be its Tailscale name
    text = away_from_home(address, "")
    assert (says in text) if says else "This address" not in text


# Rows of songs with their real menu. menu(k): what the menu of row k offers, from the right button and from its three dots.
ROWS = """
const MINE = { off: false }, location = { hash: "#/search" }, current = () => null, allowed = () => true, only = (what, ...items) => items;
const [art, bars, playGlyph, heart, addButton] = Array(5).fill(el), [artistLink, albumLink, fmt] = Array(3).fill(nothing);
let shown = null;
const showMenu = (anchor, items) => { shown = items.filter((x) => x !== "hr").map((x) => x[1]); };
const open = (b, how) => { shown = null; b.fire(how); return shown; };
const menu = (k) => { const row = view.querySelectorAll(".song")[k], dots = row.querySelector('[data-menu=""]'); return [open(row, "contextmenu"), dots ? open(dots, "click") || "opens nothing" : null]; };
"""


@pytest.mark.parametrize(("role", "left"), [("owner", ["Hide Juno Vale from agents"]), ("person", None)])
def test_a_song_that_cant_be_played_has_no_play_in_its_menu(role, left):
    parts = [ROWS, *map(const, ("artistsOf", "at", "onRight", "isLiked")), *map(fn, ("openMenu", "songs")), SETTINGS_OWNER]
    got = page(parts, f"""
    globalThis.ME = {{ role: "{role}" }};
    globalThis.PRESSED = new Map(); globalThis.LIKED = new Set();
    const song = (title, video_id) => ({{ kind: "song", title, artists: ["Juno Vale"], video_id }});
    view.append(songs([song("Lantern", null), song("Harbour", "harbour0000")]));  // Lantern: of a Spotify playlist, not looked up yet
    console.log(JSON.stringify([menu(0), menu(1).map((items) => items[2])]));
    """)
    assert got == [[left, left], ["Play next", "Play next"]]


# Profile over a server with two playlists, and `more` that it only counts. later(): the 5 seconds of Undo are over, and the server is asked to delete.
PROFILE = """
const SWR = new Map(), swrRead = (k) => SWR.get(k), swrWrite = (k, v) => SWR.set(k, v), $ = (sel) => view.querySelector(sel);
let lists = [{ id: "td-2", name: "Quiet", count: 3 }, { id: "td-1", name: "Road trip", count: 8 }], refuses = false, timers = [], more = 0;
const api = async () => structuredClone({ display_name: "Maya", role: "person", stats: { downloads: 9 }, playlist_count: lists.length + more, playlists: lists, recent: [] });
const fetch = async (url) => {
  if (!refuses) lists = lists.filter((l) => !url.endsWith(l.id));
  return { ok: !refuses, json: async () => ({ error: "not now" }) };
};
const setTimeout = (f) => timers.push(f), later = async () => { for (const f of timers.splice(0)) f(); await settle(); };
const location = { hash: "#/profile" }, PHONE = () => false, PROFILE = {}, recapMonths = () => [[]], loadingBand = () => [el()];
const band = ({ meta }) => [h("p", { class: "band-m" }, meta)], carousel = (cards) => h("div", { class: "row" }, cards);
const [face, mosaic, playButton, moreButton] = Array(4).fill(el);
const [onRight, drawWrapped, renderLibrary, drawTiles, loadPlaylists, toast] = Array(6).fill(nothing);
const seen = () => [($(".band-m") || {}).textContent, view.querySelectorAll("h2, .card .t").map((x) => x.textContent)];
"""


@pytest.mark.parametrize(("refuses", "after"), [
    (False, ["1 playlist · 9 songs downloaded", ["Your playlists", "Quiet"]]),
    (True, ["2 playlists · 9 songs downloaded", ["Your playlists", "Quiet", "Road trip"]]),
], ids=["deleted", "refused"])
def test_a_playlist_deleted_from_its_card_leaves_profile_at_once(refuses, after):
    profile = [m[0] for m in re.finditer(r"^(?:async )?function \w*Profile\(.*?^}$", PEOPLE, re.MULTILINE | re.DOTALL)]
    parts = [const(n) for n in ("GONE", "DELETE_UNDO_MS", "openPlaylistId", "deleteRequest", "tap", "hrefOf", "plural", "routeName")]
    parts += [fn(n) for n in ("showing", "card", "sectionHead", "deletePlaylist", "sendDelete")]
    got = page([PROFILE, *parts, *profile], f"""
    refuses = {json.dumps(refuses)};
    await vProfile();
    deletePlaylist({{ id: "td-1", name: "Road trip" }});
    const during = seen();
    await vProfile();  // they went elsewhere and came back before the 5 seconds were over
    const back = seen();
    await later();
    const after = seen();
    const opened = vProfile(), remembered = seen()[1].includes("Road trip");  // before the server answers
    await opened;
    for (const l of lists) deletePlaylist(l);
    console.log(JSON.stringify({{ during, back, after, remembered, none: seen() }}));
    """)
    left = ["1 playlist · 9 songs downloaded", ["Your playlists", "Quiet"]]
    assert got == {"during": left, "back": left, "after": after, "remembered": refuses, "none": ["0 playlists · 9 songs downloaded", []]}


def test_profile_counts_every_playlist_though_it_shows_the_last_ones():
    profile = [m[0] for m in re.finditer(r"^(?:async )?function \w*Profile\(.*?^}$", PEOPLE, re.MULTILINE | re.DOTALL)]
    parts = [const(n) for n in ("GONE", "DELETE_UNDO_MS", "openPlaylistId", "deleteRequest", "tap", "hrefOf", "plural", "routeName")]
    parts += [fn(n) for n in ("showing", "card", "sectionHead", "deletePlaylist", "sendDelete")]
    got = page([PROFILE, *parts, *profile], """
    more = 18;
    await vProfile();
    const counts = [seen()[0]];
    deletePlaylist({ id: "td-1", name: "Road trip" });
    counts.push(seen()[0]);
    await later();
    deletePlaylist({ id: "td-7", name: "One without a card here" });
    counts.push(seen()[0]);
    await vProfile();
    counts.push(seen()[0]);
    console.log(JSON.stringify(counts.map((x) => x.split(" ")[0])));
    """)
    assert got == ["20", "19", "18", "18"]


@pytest.mark.parametrize(("more", "says"), [(True, "Spotify shows only the first 100 songs to apps without an account."), (False, "")])
def test_a_spotify_playlist_with_more_songs_than_spotify_shows_says_so(more, says):
    beside = """const band = ({ notes = [] }) => notes, songsAndTime = () => "", only = () => [];
    const songs = el, art = el, shuffleButton = el, roundButton = el, moreButton = el;"""
    got = page([const("linked"), fn("drawDetail"), beside], f"""
    drawDetail("playlist", {{ title: "Big list", tracks: [{{ title: "One" }}], truncated: {json.dumps(more)} }}, "spotify:playlist:1");
    console.log(JSON.stringify(view.textContent));
    """)
    assert got == says


@pytest.mark.parametrize(("albums", "says"), [([], "No songs here"), ([{"title": "LP"}], "")], ids=["nothing", "albums"])
def test_an_artist_page_with_nothing_on_it_says_so(albums, says):
    beside = """const band = () => [], songs = el, art = el, shuffleButton = el, roundButton = el, moreButton = el, shelf = el,
      empty = (_, words) => h("p", { text: words });"""
    got = page([fn("drawArtist"), beside], f"""
    drawArtist({{ name: "Somebody", songs: [], albums: {json.dumps(albums)} }}, "spotify:artist:1");
    console.log(JSON.stringify(view.textContent));
    """)
    assert got == says
