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
  const box = { document: { addEventListener() {}, querySelectorAll: () => [] }, console, audio, P, books: B, api, TOKEN: "t1", LIB: { books: [], episodes: [], shelf: "on" }, jam: { on: false }, handoff: { detach() {}, following: false },
    toast: (m) => w.toasts.push(m), plainError: (e) => e.message, recordSkip() {}, renderLibrary() {}, togglePlay() { w.toggled = true; }, load: (i) => { w.loads.push([P.queue[i].title, P.queue[i].book.at]); B.on = true; B.book = P.queue[i].book; },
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
