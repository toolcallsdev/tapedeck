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
  const audio = { paused: true, currentTime: 0, playbackRate: 1, defaultPlaybackRate: 1, seeking: false, file: null,
    addEventListener: (name, fn) => { (on[name] = on[name] || []).push(fn); },
    set src(v) { this.file = Number(v.split("/")[1]); this.currentTime = 0; this.paused = true; this.playbackRate = this.defaultPlaybackRate; },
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
