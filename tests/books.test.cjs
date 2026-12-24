// How a book plays (createBooks in src/tapedeck/web/books.js), with an audio element that does what a browser's does.
const test = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const code = readFileSync(path.join(__dirname, "../src/tapedeck/web/books.js"), "utf8");
const BOOK = () => ({ id: "b1", at: 0, duration: 250, files: [{ start: 0, duration: 60 }, { start: 60, duration: 75 }, { start: 135, duration: 115 }],
  chapters: [{ title: "One", start: 0, end: 60 }, { title: "Two", start: 60, end: 100 }, { title: "Three", start: 100, end: 135 }, { title: "Four", start: 135, end: 250 }] });

function rig(book = BOOK()) {
  const w = { saved: [], turns: 0, stop: false }, on = {};
  const fire = (name) => (on[name] || []).forEach((fn) => fn());
  const audio = { paused: true, error: null, currentTime: 0, playbackRate: 1, defaultPlaybackRate: 1, seeking: false, file: null,
    addEventListener: (name, fn) => { (on[name] = on[name] || []).push(fn); },
    set src(v) { this.error = null; this.loads = (this.loads || 0) + 1; this.file = Number(v.split("/")[1]); this.currentTime = 0; this.paused = true; this.playbackRate = this.defaultPlaybackRate; },
    play() { this.paused = false; return Promise.resolve(); }, pause() { if (!this.paused) { this.paused = true; fire("pause"); } } };
  const sandbox = { document: { addEventListener() {} }, console };
  vm.runInNewContext(`${code}\nthis.createBooks = createBooks;`, sandbox);
  const books = sandbox.createBooks({ audio, src: (id, n) => `${id}/${n}`, changed: () => { w.turns++; },
    save: (b, at, listened, last) => { w.saved.push([Math.round(at * 10) / 10, listened, last]); return Promise.resolve(); },
    stopHere: () => { if (!w.stop) return false; w.stop = false; audio.pause(); return true; } });
  const loaded = () => fire("loadedmetadata");
  // Play on for `s` seconds of the book, as a browser tells it: four times a second, and "ended" at the end of a file.
  const run = (s) => { for (let k = 0; k < s * 4 && !audio.paused; k++) {
    audio.currentTime += 0.25;
    const end = book.files[audio.file].duration;
    if (audio.currentTime >= end) { audio.currentTime = end; fire("timeupdate"); audio.pause(); w.more = books.ended(); loaded(); } else fire("timeupdate");
  } };
  return { w, audio, books, book, fire, loaded, run };
}
const start = (at = 0, r = rig()) => { r.book.at = at; r.books.open(r.book, false); r.audio.play(); r.loaded(); return r; };

test("it starts where they stopped, in the right file", () => {
  const { audio, books } = start(110);
  assert.deepEqual([audio.file, audio.currentTime, books.at, books.chapter.title], [1, 50, 110, "Three"]);
});
test("until the file is known the place is the one asked for, and nothing is reported", () => {
  const r = rig();
  r.book.at = 110;
  r.books.open(r.book, false);
  r.fire("timeupdate");
  assert.equal(r.books.at, 110);
  assert.deepEqual(r.w.saved, []);
});
test("the place is told every 15 seconds of listening, and when it is paused", () => {
  const { audio, run, w } = start();
  run(32);
  assert.deepEqual(w.saved, [[15, 15, false], [30, 15, false]]);
  audio.pause();
  assert.deepEqual(w.saved.at(-1), [32, 2, false]);
});
test("at double speed it counts the time that went by, not the seconds of the book", () => {
  const { books, run, w } = start();
  books.speed(2);
  run(30);
  assert.deepEqual(w.saved, [[30, 15, false]]);
});
test("the next file follows by itself, at the chosen speed", () => {
  const { audio, books, run, w } = start(55);
  books.speed(1.5);
  run(10);
  assert.deepEqual([audio.file, Math.round(books.at), books.chapter.title, audio.paused, audio.playbackRate, w.more], [1, 65, "Two", false, 1.5, true]);
});
test("a jump lands in the right file and is not counted as listening", () => {
  const { audio, books, loaded, fire, w } = start(10);
  books.seek(200);
  loaded();
  fire("seeked");
  assert.deepEqual([audio.file, audio.currentTime, audio.paused, books.chapter.title], [2, 65, false, "Four"]);
  assert.deepEqual(w.saved, [[200, 0, false]]);
  books.seek(-5);
  loaded();
  assert.equal(books.at, 0);
  books.seek(9999);
  assert.equal(books.at, 249);  // never past the end
});
test("a jump while paused stays paused", () => {
  const { audio, books, loaded } = start(10);
  audio.pause();
  books.seek(200);
  loaded();
  assert.deepEqual([audio.file, audio.paused], [2, true]);
});
test("stopping at the end of a chapter works inside a file and at the end of one", () => {
  const inside = start(95);
  inside.w.stop = true;
  inside.run(20);
  assert.deepEqual([Math.round(inside.books.at), inside.audio.paused, inside.books.chapter.title], [100, true, "Three"]);
  const edge = start(130);  // the chapter ends where the file does: it used to play on
  edge.w.stop = true;
  edge.run(20);
  assert.deepEqual([edge.books.at, edge.audio.paused, edge.audio.file, edge.books.chapter.title], [135, true, 2, "Four"]);
});
test("a jump over the end of a chapter does not count as its end", () => {
  const { audio, books, run, w } = start(95);
  w.stop = true;
  books.seek(105);
  run(5);
  assert.deepEqual([audio.paused, w.stop], [false, true]);
});
test("the end of the book is told, and it is ready to start over without losing that", () => {
  const { audio, books, run, w } = start(245);
  run(20);
  assert.deepEqual([w.more, audio.paused, audio.file, books.at], [false, true, 0, 0]);
  assert.equal(w.saved.at(-1)[0], 250);
  const n = w.saved.length;
  books.leave();
  assert.equal(w.saved.length, n);  // not told as second 0
});
test("leaving for a song tells the place and gives the song its own speed", () => {
  const { audio, books, run, w } = start(10);
  books.speed(2);
  run(4);
  assert.equal(typeof books.leave().then, "function");
  assert.deepEqual([w.saved, books.on, audio.playbackRate, audio.defaultPlaybackRate], [[[14, 2, false]], false, 1, 1]);
  run(10);
  assert.equal(w.saved.length, 1);
});
test("a closing page says so", () => {
  const { books, run, w } = start();
  run(5);
  books.flush(true);
  assert.deepEqual(w.saved, [[5, 5, true]]);
});
test("a book without chapters plays", () => {
  const r = start(0, rig({ ...BOOK(), chapters: [] }));
  r.run(70);
  assert.deepEqual([r.books.chapter, r.audio.file, Math.round(r.books.at)], [null, 1, 70]);
});
test("after the sound broke off, a jump inside the same file loads it again", () => {
  const { audio, books, loaded } = start(10);
  audio.error = { code: 2 };
  books.seek(20);
  loaded();
  assert.deepEqual([audio.loads, audio.error, audio.currentTime, audio.paused], [2, null, 20, false]);
});
test("a jump to a part that never comes is told all the same", () => {
  const { books, fire, w } = start(10);
  books.seek(200);
  fire("error");
  assert.deepEqual(w.saved, [[200, 0, false]]);
});
test("while the newer place is asked for, the old one is not told", () => {
  const { audio, books, run, w } = start(10);
  books.hold(true);
  run(5);
  audio.pause();
  assert.deepEqual(w.saved, []);
  books.hold(false);
  books.flush();
  assert.deepEqual(w.saved, [[15, 5, false]]);
});

// ---- the page around the player: what it asks the server, and when (playBook, catchUp, keepPlace) ----
function page() {
  const w = { calls: [], answers: {}, toasts: [], loads: [], timers: [] }, audio = { paused: true, error: null };
  const P = { queue: [], i: -1, movedOn: 0 }, B = { on: false, book: null, moves: 0, sought: [], held: [], hold(v) { this.held.push(v); }, seek(s) { this.sought.push(s); }, flush() { w.flushed = (w.flushed || 0) + 1; } };
  const api = (url, opts = {}) => { w.calls.push([opts.method || "GET", url, opts.body]); const a = w.answers[`${opts.method || "GET"} ${url}`]; return typeof a === "function" ? a() : a instanceof Error ? Promise.reject(a) : Promise.resolve(a || {}); };
  const box = { document: { addEventListener() {}, querySelectorAll: () => [] }, console, audio, P, books: B, api, TOKEN: "t1", PAGE_ID: 1, LIB: { books: [], episodes: [], shelf: "on" }, jam: { on: false }, handoff: { detach() {}, following: false },
    toast: (m) => w.toasts.push(m), plainError: (e) => e.message, recordSkip() {}, newChoice: () => () => true, renderLibrary() {}, togglePlay() { w.toggled = true; }, load: (i) => { w.loads.push([P.queue[i].title, P.queue[i].book.at]); B.on = true; B.book = P.queue[i].book; },
    fetch: (url, o) => { w.calls.push(["CLOSE", url, JSON.parse(o.body)]); return Promise.resolve(); }, setTimeout: (fn) => (w.timers.push(fn), w.timers.length), clearTimeout() {} };
  vm.runInNewContext(`${code}\nObject.assign(this, { playBook, catchUp, keepPlace, sendAgain, tellPlace, forgetUnsent, closeBooks, UNSENT });`, box);
  const book = (at, more = {}) => ({ id: "b1", title: "Alice", duration: 250, files: [{ start: 0, duration: 250 }], chapters: [], place: at == null ? null : { at, finished: false, updated: 1 }, ...more });
  return { w, box, P, B, audio, book, places: () => w.calls.filter(([m, u]) => m !== "GET" && u.endsWith("/place")).map(([m, , b]) => [m, b.at, b.listened]) };
}
const later = () => new Promise((done) => setImmediate(done));
const down = Object.assign(new Error("off"), { status: 502 });

test("a book left paused moves to the place another app went on to", async () => {
  const { w, box, P, B, book } = page();
  w.answers["GET /api/books/b1"] = book(100);
  await box.playBook("b1");
  assert.deepEqual(w.loads, [["Alice", 100]]);
  await box.keepPlace(P.queue[0].book, 120, 15, false);
  await later();
  w.answers["GET /api/books/b1"] = book(120);
  await box.catchUp();
  assert.deepEqual([B.sought, B.held], [[], [true, false]]);  // that place is ours
  w.answers["GET /api/books/b1"] = book(200);
  await box.catchUp();
  assert.deepEqual(B.sought, [200]);
});
test("a jump made while the server was asked wins over its answer", async () => {
  const { w, box, B, book } = page();
  w.answers["GET /api/books/b1"] = book(100);
  await box.playBook("b1");
  w.answers["GET /api/books/b1"] = () => { B.moves++; return Promise.resolve(book(200)); };
  await box.catchUp();
  assert.deepEqual(B.sought, []);
});
for (const [what, change] of [["a song", (r) => { r.P.queue = [{ video_id: "x" }]; r.P.i = 0; }], ["a jam", (r) => { r.box.jam.on = true; }], ["another book", (r) => { r.w.answers["GET /api/books/b2"] = r.book(5, { id: "b2", title: "War" }); r.other = r.box.playBook("b2"); }]]) {
  test(`${what} chosen while a book was on its way stays`, async () => {
    const r = page();
    let answer;
    r.w.answers["GET /api/books/b1"] = () => new Promise((done) => { answer = done; });
    const asked = r.box.playBook("b1");
    change(r);
    await r.other;
    answer(r.book(100));
    await asked;
    assert.ok(!r.w.loads.some(([title]) => title === "Alice"));
  });
}
test("a place the server did not take is sent again, unless another app went on since", async () => {
  for (const [there, sent] of [[100, [["POST", 150, 15], ["POST", 150, 15]]], [180, [["POST", 150, 15]]]]) {
    const { w, box, P, book, places } = page();
    w.answers["GET /api/books/b1"] = book(100);
    await box.playBook("b1");
    w.answers["POST /api/books/b1/place"] = down;
    await box.keepPlace(P.queue[0].book, 150, 15, false);
    assert.equal(box.UNSENT.at, 150);
    delete w.answers["POST /api/books/b1/place"];
    w.answers["GET /api/books/b1"] = book(there);
    await box.sendAgain();
    assert.deepEqual(places(), sent);
    assert.equal(box.UNSENT.b, null);
  }
});
test("a newer place takes the listening of the one that failed with it", async () => {
  const { w, box, P, book, places } = page();
  w.answers["GET /api/books/b1"] = book(0);
  await box.playBook("b1");
  w.answers["POST /api/books/b1/place"] = down;
  await box.keepPlace(P.queue[0].book, 15, 15, false);
  delete w.answers["POST /api/books/b1/place"];
  await box.keepPlace(P.queue[0].book, 30, 15, false);
  assert.deepEqual(places(), [["POST", 15, 15], ["POST", 30, 30]]);
  assert.equal(box.UNSENT.b, null);
});
test("a late failure does not bring back a place older than the one that was taken", async () => {
  const { w, box, P, book } = page();
  w.answers["GET /api/books/b1"] = book(0);
  await box.playBook("b1");
  let fail;
  w.answers["POST /api/books/b1/place"] = () => new Promise((_, no) => { fail = no; });
  const slow = box.keepPlace(P.queue[0].book, 15, 15, false);
  delete w.answers["POST /api/books/b1/place"];
  await box.keepPlace(P.queue[0].book, 30, 15, false);
  fail(down);
  await slow;
  assert.equal(box.UNSENT.b, null);
});
// Two reports under way while Audiobookshelf wakes up: whichever way they end, the newer place is the one that counts.
for (const [first, second, waits] of [["no", "no", 550], ["no", "yes", null], ["yes", "no", 550]]) {
  for (const order of ["older first", "newer first"]) {
    test(`two places at once, older ${first}, newer ${second}, ${order}: ${waits || "nothing"} waits`, async () => {
      const { w, box, P, book } = page(), ends = [];
      w.answers["GET /api/books/b1"] = book(0);
      await box.playBook("b1");
      w.answers["POST /api/books/b1/place"] = () => new Promise((yes, no) => { ends.push({ yes: () => yes({}), no: () => no(down) }); });
      const b = P.queue[0].book, both = [box.keepPlace(b, 320, 15, false), box.keepPlace(b, 550, 5, false)];
      const end = [() => ends[0][first](), () => ends[1][second]()];
      for (const go of order === "older first" ? end : end.reverse()) { go(); await later(); }
      await Promise.all(both);
      assert.equal(box.UNSENT.b ? box.UNSENT.at : null, waits);
    });
  }
}
for (const taken of [false, true]) {
  test(`a place sent again waits for a newer one under way (that is ${taken ? "taken" : "refused"} then)`, async () => {
    const { w, box, P, book, places } = page(), ends = [];
    w.answers["GET /api/books/b1"] = () => Promise.resolve(book(0));
    await box.playBook("b1");
    w.answers["POST /api/books/b1/place"] = () => new Promise((yes, no) => { ends.push({ yes: () => yes({}), no: () => no(down) }); });
    const b = P.queue[0].book, both = [box.keepPlace(b, 320, 15, false), box.keepPlace(b, 550, 5, false)];
    ends[0].no();
    await later();
    box.sendAgain();
    await later();
    assert.deepEqual(places().map((x) => x[1]), [320, 550]);  // not a third time
    ends[1][taken ? "yes" : "no"]();
    await Promise.all(both);
    assert.equal(box.UNSENT.b ? box.UNSENT.at : null, taken ? null : 550);
  });
}
test("a song that ends while a book is on its way does not cancel the book", async () => {
  const r = page();
  Object.assign(r.P, { queue: [{ video_id: "x" }, { video_id: "y" }], i: 0 });
  let answer;
  r.w.answers["GET /api/books/b1"] = () => new Promise((done) => { answer = done; });
  const asked = r.box.playBook("b1");
  Object.assign(r.P, { i: 1, movedOn: 1 });
  answer(r.book(100));
  await asked;
  assert.deepEqual(r.w.loads, [["Alice", 100]]);
});
test("a chapter pressed on a paused book wins over the place another app went on to", async () => {
  const { w, box, B, audio, book } = page();
  w.answers["GET /api/books/b1"] = book(100);
  await box.playBook("b1");
  audio.paused = true;
  const order = [];
  box.togglePlay = () => order.push("play");
  B.seek = (s) => order.push(s);
  await box.playBook("b1", 60);
  assert.deepEqual(order, ["play", 60]);  // catchUp, which play starts, counts jumps from there on
});
test("what was not sent goes out as the page closes, and never for the next person", async () => {
  const { w, box, P, book, places } = page();
  w.answers["GET /api/books/b1"] = book(0);
  await box.playBook("b1");
  w.answers["POST /api/books/b1/place"] = down;
  await box.keepPlace(P.queue[0].book, 150, 15, false);
  box.closeBooks();
  assert.deepEqual(places().at(-1), ["CLOSE", 150, 15]);
  box.forgetUnsent();
  box.closeBooks();
  assert.equal(places().filter(([m]) => m === "CLOSE").length, 1);
});
test("a book opened again starts at the place that never got through", async () => {
  const { w, box, P, B, book } = page();
  w.answers["GET /api/books/b1"] = book(100);
  await box.playBook("b1");
  w.answers["POST /api/books/b1/place"] = down;
  await box.keepPlace(P.queue[0].book, 150, 15, false);
  Object.assign(B, { on: false, book: null });
  await box.playBook("b1");
  assert.deepEqual(w.loads.at(-1), ["Alice", 150]);
});
test("a place that never got through is over once the book is opened at another app's newer one", async () => {
  const { w, box, P, B, book, places } = page();
  w.answers["GET /api/books/b1"] = book(100);
  await box.playBook("b1");
  w.answers["POST /api/books/b1/place"] = down;
  await box.keepPlace(P.queue[0].book, 150, 15, false);
  Object.assign(B, { on: false, book: null });
  w.answers["GET /api/books/b1"] = book(200);
  await box.playBook("b1");
  assert.deepEqual(w.loads.at(-1), ["Alice", 200]);
  box.closeBooks();
  assert.deepEqual(places().filter(([m, at]) => m === "CLOSE" && at === 150), []);
});
test("a report that fails after the book was opened at another app's newer place is over too", async () => {
  for (const [there, waits] of [[200, null], [100, 150]]) {  // 100: nobody has gone on, so it is still the newest one
    const { w, box, P, B, book, places } = page();
    w.answers["GET /api/books/b1"] = book(100);
    await box.playBook("b1");
    let refuse;
    w.answers["POST /api/books/b1/place"] = () => new Promise((_, no) => { refuse = () => no(down); });
    const told = box.keepPlace(P.queue[0].book, 150, 15, false);
    Object.assign(B, { on: false, book: null });
    w.answers["GET /api/books/b1"] = book(there);
    await box.playBook("b1");
    refuse();
    await told;
    assert.equal(box.UNSENT.b ? box.UNSENT.at : null, waits);
    box.closeBooks();
    assert.deepEqual(places().filter(([m]) => m === "CLOSE").map((x) => x[1]), waits ? [waits] : []);
  }
});
test("a place that waits is sent again also when the book is opened while the server is asked about it", async () => {
  const { w, box, P, B, book, places } = page();
  w.answers["GET /api/books/b1"] = () => Promise.resolve(book(100));
  await box.playBook("b1");
  w.answers["POST /api/books/b1/place"] = down;
  await box.keepPlace(P.queue[0].book, 150, 15, false);
  let answer;
  w.answers["GET /api/books/b1"] = () => new Promise((yes) => { answer = () => yes(book(100)); });
  const again = box.sendAgain();
  w.answers["GET /api/books/b1"] = () => Promise.resolve(book(100));
  Object.assign(B, { on: false, book: null });
  await box.playBook("b1");
  w.answers["POST /api/books/b1/place"] = {};
  answer();
  await again;
  assert.deepEqual([places().at(-1), box.UNSENT.b], [["POST", 150, 15], null]);
});

// ---- the real player, queue and place reports together, and another app that goes on with the book meanwhile ----
const app = readFileSync(path.join(__dirname, "../src/tapedeck/web/app.js"), "utf8");
const fnOf = (name) => { const at = app.indexOf(`\nfunction ${name}(`); return app.slice(at, app.indexOf("\n}\n", at) + 3); };
function deck() {
  const s = { at: 100, asks: true, takes: true, posts: [], timers: [], slow: null, late: null }, on = {};  // the server: the place it has, and what it answers
  const fire = (name) => (on[name] || []).forEach((fn) => fn());
  const audio = { paused: true, error: null, playbackRate: 1, defaultPlaybackRate: 1, seeking: false, t: 0,
    addEventListener: (name, fn) => { (on[name] = on[name] || []).push(fn); }, removeEventListener() {}, removeAttribute() {}, load() {},
    get currentTime() { return this.t; }, set currentTime(v) { this.t = v; fire("seeked"); },
    set src(v) { this.error = null; this.t = 0; this.paused = true; this.is = v; if (v.startsWith("b")) queueMicrotask(() => fire("loadedmetadata")); },
    play() { this.paused = false; return Promise.resolve(); }, pause() { if (!this.paused) { this.paused = true; fire("pause"); } } };
  const book = () => ({ id: "b1", title: "Alice", duration: 9000, files: [{ start: 0, duration: 9000 }], chapters: [], place: { at: s.at, finished: false, updated: 1 } });
  const down = () => Object.assign(new Error("off"), { status: 502 });
  const api = async (url, opts = {}) => {
    if (opts.method === "POST" && url.endsWith("/place")) {
      if (s.slow) await s.slow;
      if (!s.takes) throw down();
      s.posts.push(opts.body.at);
      s.page = opts.body.page;
      s.at = opts.body.at;
      return {};
    }
    if (url === "/api/books/b1") { s.asked = (s.asked || 0) + 1; if (s.no) throw Object.assign(new Error("no"), { status: s.no }); if (!s.asks) throw down(); const said = book(); if (s.late) await s.late; return said; }
    return {};
  };
  const P = { queue: [], i: -1, movedOn: 0 };
  const box = { document: { addEventListener() {}, querySelectorAll: () => [] }, navigator: {}, console, queueMicrotask, audio, P, api, REPEAT: "off", TOKEN: "t1", LIB: { books: [], episodes: [], shelf: "on" }, jam: { on: false }, handoff: { detach() {}, following: false },
    toast() {}, plainError: (e) => e.message, recordSkip() {}, newChoice: () => () => true, renderLibrary() {}, renderQueue() {}, renderNow() {}, reportNow() {}, setPlayIcon() {}, topUp() {}, updateProgressDisplay() {}, leaveCurrent() {},
    current: () => P.queue[P.i] || null, streamUrl: (v) => `song/${v}`, setTimeout: (fn) => (s.timers.push(fn), s.timers.length), clearTimeout() {}, fetch: async (_, o) => { ({ at: s.at, page: s.page } = JSON.parse(o.body)); return {}; } };
  const toggle = app.match(/^const togglePlay = .*$/m)[0];
  vm.runInNewContext(`${code}\n${app.match(/^const PAGE_ID = .*$/m)[0]}\n${fnOf("load")}\n${fnOf("removeFromQueue")}\n${fnOf("resumeStopped")}\n${fnOf("playAgain")}\nconst SLEEP = { at: 0 };\n${toggle}
    const books = createBooks({ audio, src: (id, n) => "book/" + id, save: keepPlace, changed() {} });
    Object.assign(this, { PAGE_ID, books, playBook, togglePlay, resumeStopped, sendAgain, closeBooks, lastPlaces: typeof lastPlaces === "function" ? lastPlaces : () => books.leave(), load, UNSENT, leaveAccount: typeof leaveAccount === "function" ? leaveAccount : forgetUnsent });`, box);
  const settle = async () => { for (let k = 0; k < 8; k++) await later(); };
  const listen = async (secs) => { for (let k = 0; k < secs * 4 && !audio.paused; k++) { audio.t += 0.25; fire("timeupdate"); } await settle(); };
  const wait = async () => { const all = s.timers.splice(0); all.forEach((fn) => fn()); await settle(); };  // the 20 seconds are over
  return { s, box, P, audio, fire, settle, listen, wait };
}
async function playing() { const r = deck(); await r.box.playBook("b1"); await r.settle(); await r.listen(5); return r; }

test("back in the queue at a book, it goes on from the place another app went on to", async () => {
  const { s, box, P, settle, listen } = await playing();
  P.queue.push({ video_id: "x" });
  box.load(1);
  await settle();
  assert.deepEqual(s.posts, [105]);
  s.at = 5000;
  box.load(0);
  await settle();
  assert.equal(box.books.at, 5000);
  await listen(20);
  assert.ok(s.at >= 5000, `the newer place is gone: ${s.at}`);
});
test("Play after the sound broke off asks for the newest place too", async () => {
  const { s, box, audio, fire, settle, listen } = await playing();
  audio.pause();
  audio.error = { code: 2 };
  fire("error");
  await settle();
  s.at = 5000;
  box.togglePlay();
  await settle();
  await listen(20);
  assert.ok(s.at >= 5000, `the newer place is gone: ${s.at}`);
});
test("while it is not known whether another app went on, nothing is told", async () => {
  const { s, box, audio, settle, listen, wait } = await playing();
  audio.pause();
  await settle();
  Object.assign(s, { at: 5000, asks: false });
  box.togglePlay();
  await settle();
  await listen(20);
  assert.equal(s.at, 5000);
  s.asks = true;
  await wait();
  assert.equal(box.books.at, 5000);
});
test("a song chosen before that is known does not tell the old place either", async () => {
  const { s, box, P, audio, settle, listen, wait } = await playing();
  audio.pause();
  await settle();
  Object.assign(s, { at: 5000, asks: false });
  box.togglePlay();
  await listen(5);
  P.queue.push({ video_id: "x" });
  box.load(1);
  await settle();
  await wait();
  s.asks = true;
  await wait();
  assert.equal(s.at, 5000);
  assert.equal(box.UNSENT.b, null);
});
test("a jump made while nobody can say whether another app went on is told once it is there", async () => {
  const { s, box, audio, settle, listen, wait } = await playing();
  audio.pause();
  await settle();
  s.asks = false;
  box.togglePlay();
  await settle();
  box.books.seek(700);
  await wait();
  await listen(16);
  assert.ok(s.at > 700, String(s.at));
});
test("a place is not sent again while it is not known whether another app went on", async () => {
  const { s, box, audio, settle, wait } = await playing();
  s.takes = false;
  audio.pause();
  await settle();
  Object.assign(s, { at: 5000, takes: true, asks: false });
  await wait();
  assert.deepEqual([s.at, box.UNSENT.at], [5000, 105]);
  s.asks = true;
  await wait();
  assert.deepEqual([s.at, box.UNSENT.b], [5000, null]);
});
test("a report still under way does not make the place before it look like another app's", async () => {
  const { s, box, audio, settle } = await playing();
  let arrives, answers;
  s.slow = new Promise((done) => { arrives = done; });
  s.late = new Promise((done) => { answers = done; });  // read before the report arrived, and here after it
  box.books.seek(4000);
  audio.pause();
  box.togglePlay();
  await settle();
  arrives();
  await settle();
  answers();
  await settle();
  assert.deepEqual([box.books.at, s.at], [4000, 4000]);
});
for (const [what, more] of [["alone", []], ["with a song after it", [{ video_id: "x" }]]]) {
  test(`another Audiobookshelf name does not get the place in a book left open, ${what}`, async () => {
    const { s, box, P, audio, settle, listen, wait } = await playing();
    P.queue.push(...more);
    s.at = 7000;
    box.leaveAccount();
    await settle();
    await listen(20);
    await wait();
    assert.deepEqual([s.at, box.books.on, audio.paused, P.queue.length], [7000, false, true, more.length]);
  });
}
test("a report the first name's Audiobookshelf refuses late does not wait for the second", async () => {
  const { s, box, audio, settle } = await playing();
  let refuse;
  s.slow = new Promise((_, no) => { refuse = no; });
  audio.pause();
  await settle();
  box.leaveAccount();
  refuse(Object.assign(new Error("off"), { status: 502 }));
  await settle();
  assert.equal(box.UNSENT.b, null);
});
test("after the server was away, a book that had stalled first goes on from the newest place", async () => {
  for (const newer of [null, 5000]) {
    const { s, box, P, audio, fire, settle, listen } = await playing();
    P.resumeAt = { vid: undefined, at: 105 };  // it stalled, and played on from what it had
    s.takes = false;
    await listen(8);
    audio.error = { code: 2 };
    fire("error");
    await settle();
    s.takes = true;
    if (newer) s.at = newer;
    box.resumeStopped();
    await settle();
    assert.equal(Math.round(box.books.at), newer || 113);
    await listen(20);
    assert.ok(s.at >= (newer || 113), String(s.at));
  }
});
test("a stalled book that never failed asks as well", async () => {
  const { s, box, P, settle, listen } = await playing();
  P.resumeAt = { vid: undefined, at: 105 };
  s.at = 5000;
  box.resumeStopped();
  await settle();
  await listen(20);
  assert.ok(s.at >= 5000, String(s.at));
});
test("a closing page does not send a place when nobody could say whether another app went on", async () => {
  const { s, box, audio, settle, wait } = await playing();
  s.takes = false;
  audio.pause();
  await settle();
  Object.assign(s, { at: 5000, takes: true, asks: false });
  await wait();
  box.closeBooks();
  assert.equal(s.at, 5000);
});
test("a closing page does not send the place of a book left before that was known", async () => {
  const { s, box, P, audio, settle, listen } = await playing();
  audio.pause();
  await settle();
  Object.assign(s, { at: 5000, asks: false });
  box.togglePlay();
  await listen(5);
  P.queue.push({ video_id: "x" });
  box.load(1);
  box.closeBooks();  // before the question has an answer
  assert.equal(s.at, 5000);
});
test("a book that ends before that is known is finished, unless another app went on", async () => {
  for (const newer of [null, 5000]) {
    const { s, box, audio, settle, listen, wait } = await playing();
    box.books.seek(8990);
    audio.pause();
    await settle();
    s.asks = false;
    if (newer) s.at = newer;
    box.togglePlay();
    await settle();
    await listen(5);
    audio.paused = true;
    box.books.ended();
    await settle();
    s.asks = true;
    await wait();
    await wait();
    assert.equal(s.at, newer || 9000);
  }
});
test("a book still on its way when the Audiobookshelf name changes does not open", async () => {
  const { s, box, P, settle } = deck();
  let answers;
  s.late = new Promise((done) => { answers = done; });
  const asked = box.playBook("b1");
  box.leaveAccount();
  answers();
  await asked;
  await settle();
  assert.equal(P.queue.length, 0);
});
for (const status of [404, 409]) {
  test(`${status} is an answer: places are told again`, async () => {
    const { s, box, audio, settle, listen } = await playing();
    audio.pause();
    await settle();
    s.no = status;
    box.togglePlay();
    await settle();
    await listen(16);
    assert.ok(s.at > 115, String(s.at));
  });
}
test("a report that went out while the server was asked: it is asked again", async () => {
  const { s, box, audio, settle } = await playing();
  s.takes = false;
  audio.pause();
  await settle();  // 105 waits
  s.takes = true;
  let answers;
  s.late = new Promise((done) => { answers = done; });
  box.togglePlay();
  await settle();
  const before = s.asked, late = s.late;
  s.late = null;
  await box.sendAgain();  // it arrives while the first question has no answer
  s.at = 107;
  answers();
  await late;
  await settle();
  assert.equal(s.asked, before + 2);  // sendAgain's own, and once more
});
test("signing out sends a place that waits, unless nobody could say whether another app went on", async () => {
  for (const known of [true, false]) {
    const { s, box, audio, settle, wait } = await playing();
    s.takes = false;
    audio.pause();
    await settle();
    Object.assign(s, { takes: true, asks: known });
    if (!known) { s.at = 5000; await wait(); }
    await box.lastPlaces();
    assert.equal(s.at, known ? 105 : 5000);
  }
});
test("a place says which page it comes from, as reportNow does: only that page's word keeps its book up in the Backrooms", async () => {
  const { s, box, audio, settle, listen } = await playing();
  audio.pause();
  await settle();
  assert.equal(s.page, box.PAGE_ID);
  s.page = null;
  box.togglePlay();
  await settle();
  await listen(3);
  box.closeBooks();
  assert.equal(s.page, box.PAGE_ID);
});

// ---- what the server hears of a book for the Backrooms, from the real player and its listeners ----
const block = (from, to) => { const at = app.indexOf(from); assert.ok(at >= 0, from); return app.slice(at, app.indexOf(to, at) + to.length); };
function reporting(more = {}) {
  const told = [], { audio, fire } = (() => { const on = {}; const f = (name) => (on[name] || []).forEach((fn) => fn()); return { fire: f, audio: { paused: true, error: null, currentTime: 0, duration: 60, playbackRate: 1, defaultPlaybackRate: 1, seeking: false,
    addEventListener: (name, fn) => { (on[name] = on[name] || []).push(fn); }, set src(v) { this.is = v; this.currentTime = 0; this.paused = true; }, get src() { return this.is; },
    play() { this.paused = false; f("playing"); return Promise.resolve(); }, pause() { if (!this.paused) { this.paused = true; f("pause"); } } } }; })();
  const P = { queue: [], i: 0, sentPlay: true }, nothing = () => {};
  const box = { document: { addEventListener() {}, querySelectorAll: () => [] }, localStorage: { setItem() {} }, console, audio, P, TOKEN: "t1", handoff: { following: false }, jam: { on: false, pausedOutside() {} }, SLEEP: {},
    current: () => P.queue[P.i] || null, artistsOf: (t) => (t.artists || []).join(", "), sayWho: nothing, updateProgressDisplay: nothing, setPlayIcon: nothing, syncPosition: nothing, event: nothing, sleepNow: nothing,
    api: async (url, { body }) => { if (url === "/api/backrooms/now") told.push(JSON.parse(JSON.stringify(body))); return {}; }, ...more };
  vm.runInNewContext(`${code}\nturnChapter = keepPlace = () => {};\n${app.match(/^const PAGE_ID = .*$/m)[0]}\n${fnOf("reportNow")}\n${block("const books = createBooks({", "\n});")}
    ${block('audio.addEventListener("playing"', "\n});")}\n${app.match(/^audio\.addEventListener\("pause".*reportNow.*$/m)[0]}\n${app.match(/^audio\.addEventListener\("seeked", reportNow\);$/m)[0]}
    Object.assign(this, { books, bookTrack, reportNow, setSpeed });`, box);
  const settle = async () => { for (let k = 0; k < 4; k++) await later(); };
  const open = (b) => { P.queue = [box.bookTrack(b)]; box.books.open(P.queue[0].book, false); audio.play(); fire("loadedmetadata"); };
  return { told, audio, fire, box, P, settle, open };
}
const SHELF = () => ({ ...BOOK(), title: "Alice", author: "Lewis Carroll", narrator: "Someone", show: null, at: 50 });

test("play, the next chapter, a jump, another speed and a pause are told, without the book's id", async () => {
  const { told, audio, fire, box, settle, open } = reporting();
  open(SHELF());
  await settle();
  const { page, ...first } = told[0];
  assert.deepEqual(first, { now: null, book: { media: "book", title: "Alice", author: "Lewis Carroll", chapter: "One", position_ms: 50000, duration_ms: 250000, rate: 1, paused: false } });
  assert.equal(typeof page, "number");
  box.books.seek(99.5);
  fire("loadedmetadata"); fire("seeked"); await settle();
  assert.deepEqual([told.at(-1).book.chapter, told.at(-1).book.position_ms], ["Two", 99500]);
  audio.currentTime += 1; fire("timeupdate"); await settle();  // it plays on into the next one
  assert.equal(told.at(-1).book.chapter, "Three");
  box.setSpeed(1.5); await settle();
  assert.equal(told.at(-1).book.rate, 1.5);
  audio.pause(); await settle();
  assert.equal(told.at(-1).book.paused, true);
  assert.ok(!JSON.stringify(told).includes("b1") && !JSON.stringify(told).includes("Someone"));
});
test("an episode is told with its show and no chapter", async () => {
  const { told, settle, open } = reporting();
  open({ ...SHELF(), title: "Lighthouses", author: "Night Signals", show: { id: "s1", title: "Night Signals" } });
  await settle();
  assert.deepEqual([told[0].book.media, told[0].book.title, told[0].book.author, told[0].book.chapter], ["podcast", "Lighthouses", "Night Signals", null]);
});
test("a song after a book is told as a song, and nothing as nothing", async () => {
  const { told, audio, box, P, settle, open } = reporting();
  open(SHELF()); await settle();
  box.books.leave();
  P.queue = [{ video_id: "aaaaaaaaaaa", title: "S" }];
  audio.src = "/api/stream/aaaaaaaaaaa"; audio.play(); await settle();
  assert.deepEqual([told.at(-1).now.title, "book" in told.at(-1)], ["S", false]);
  P.queue = []; box.reportNow(); await settle();
  assert.deepEqual([told.at(-1).now, "book" in told.at(-1)], [null, false]);
});
test("a book that is taken away is told as nothing, once", async () => {
  const { told, audio, box, P, settle, open } = reporting();
  open(SHELF()); await settle();
  P.queue = []; box.books.leave(); audio.pause(); await settle();
  assert.deepEqual([told.at(-1).now, "book" in told.at(-1)], [null, false]);
  const n = told.length;
  box.reportNow(); await settle();
  assert.equal(told.length, n);
});
test("while they listen along with someone no book is told", async () => {
  const { told, settle, open } = reporting({ handoff: { following: true } });
  open(SHELF()); await settle();
  assert.deepEqual(told, []);
});
