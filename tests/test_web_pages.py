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
const api = async () => ({ songs: [{ title: "One More Time" }], tracks: [] });
const songs = () => h("b", { class: "hit" }), allResults = () => [songs()], includeVideos = () => false, allowed = () => false, tap = () => ({});
const boneRows = el, boneShelf = el, empty = el, plural = nothing;
const failed = (err) => { throw err; }, sectionHead = (title, sub, end) => h("div", {}, end);
const press = (sel) => { searchOut.querySelector(sel).click(); if (searchOut.onclick) searchOut.onclick(); searchOut.fire("click"); };
const type = async (...pieces) => { for (const q of pieces) { S.q = q; await runSearch(); } };
"""


@pytest.mark.parametrize(("js", "kept"), [
    ('await type("da", "daft", "daft pu", "daft punk"); press(".hit");', ["daft punk", "abba", "queen"]),
    ('await type("da", "https://open.spotify.com/album/1"); press(".hit");', ["abba", "queen"]),
    ('await type("daft", ""); press(".more-link");', []),
], ids=["a result", "a song of a pasted link", "Clear"])
def test_recent_searches_keeps_only_the_search_whose_result_was_pressed(js, kept):
    parts = [const(n) for n in ("SPOTIFY", "S", "saveRecent")]
    parts += [fn(n) for n in ("ytPlaylistId", "recentSearches", "rememberSearch", "runSearch", "searchStart")]
    assert page([SEARCH, *parts], js + "console.log(JSON.stringify(recentSearches()));") == kept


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
