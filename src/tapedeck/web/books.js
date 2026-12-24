// Audiobooks and podcasts from Audiobookshelf (docs/api.md, "Audiobooks and podcasts"): how a book plays in the one player,
// the pages of a book and a show, and the row in Settings that connects them. An episode of a podcast plays as a book does,
// so "book" here is either; b.show tells them apart. Loaded before app.js; all but createBooks uses its helpers when called.
"use strict";

/**
 * The player's side of a book. A book is one long recording kept in one file or many; everything here counts in seconds of
 * the whole book. hooks: src(id, n) is the address of file n; save(book, at, listened, last, unsure) tells the server where the
 * listener is (last: the page is closing; unsure: whether another app has gone on was not known yet); changed() when another chapter began; stopHere() asks, at the end of a chapter,
 * whether to stop there, and stops the sound itself.
 */
function createBooks({ audio, src, save, changed, stopHere = () => false }) {
  const EVERY = 15;  // seconds of listening between two reports
  let b = null, part = 0, rate = 1;
  let goTo = null;  // where in the file to start, until its length is known
  let chapter = -1, heard = 0, kept = 0;  // heard: listening not reported yet; kept: the place reported last
  let held = false, moves = 0;  // held: nothing is reported for now; moves: how often someone jumped

  const lastFrom = (list, s) => { let k = -1; while (k + 1 < list.length && list[k + 1].start <= s + 0.01) k++; return k; };
  // Never past the file's own end: the next file, and a chapter that begins with it, start when it does (ended).
  const here = () => { const next = b.files[part + 1], at = b.files[part].start + (goTo ?? audio.currentTime ?? 0); return next ? Math.min(at, next.start - 0.05) : at; };

  function speed(r) { rate = r; if (b) audio.defaultPlaybackRate = audio.playbackRate = r; }
  function cue(s, play) {
    part = Math.max(0, lastFrom(b.files, s));
    goTo = Math.max(0, s - b.files[part].start);
    b.at = s;
    chapter = lastFrom(b.chapters, s);
    audio.src = src(b.id, part);
    speed(rate);  // a new file starts at the element's default speed
    if (play) audio.play().catch(() => {});  // a newer file, or a pause, came first
  }
  function flush(last = false, unsure = false) {
    if (!b || held || (Math.abs(b.at - kept) < 0.5 && heard < 1)) return;
    const said = save(b, b.at, Math.round(heard * 10) / 10, last, unsure);
    kept = b.at;
    heard = 0;
    return said;
  }
  audio.addEventListener("loadedmetadata", () => {
    if (!b || goTo == null) return;
    const to = goTo;
    goTo = null;
    if (to > 0.05) audio.currentTime = to;
  });
  audio.addEventListener("timeupdate", () => {
    if (!b || goTo != null || audio.seeking) return;
    const at = here(), step = at - b.at;
    if (step > 0 && step < 10 * rate) heard += step / rate;  // listened to; a jump is not
    b.at = at;
    const now = lastFrom(b.chapters, at);
    if (now !== chapter) {
      const next = now === chapter + 1 && step < 10 * rate;
      chapter = now;
      if (next && stopHere()) flush();
      changed();
    }
    if (heard >= EVERY) flush();
  });
  audio.addEventListener("pause", () => { if (goTo == null) flush(); });
  audio.addEventListener("error", () => flush());  // a jump to a part that never came is still where they want to be
  audio.addEventListener("seeked", () => { if (b && goTo == null) { b.at = here(); flush(); } });

  return {
    get on() { return !!b; },
    get book() { return b; },
    get length() { return b ? b.duration : 0; },
    get at() { return b ? (goTo != null || audio.seeking ? b.at : Math.min(here(), b.duration)) : 0; },
    get chapter() { return b ? b.chapters[chapter] || null : null; },
    get rate() { return rate; },
    get moves() { return moves; },
    hold(on) { held = on; },
    speed,
    flush,
    open(book, play) { b = book; held = false; heard = 0; kept = b.at; cue(b.at, play); },
    leave() {
      if (!b) return;
      const unsure = held;
      held = false;
      const said = flush(false, unsure);
      this.drop();
      return said;
    },
    // Let go of it and tell nobody.
    drop() {
      b = goTo = null;
      held = false;
      audio.defaultPlaybackRate = audio.playbackRate = 1;
    },
    seek(s) {
      const to = Math.min(Math.max(0, s), Math.max(0, b.duration - 1)), playing = !audio.paused;
      const file = Math.max(0, lastFrom(b.files, to)), was = chapter;
      moves++;
      if (file !== part || audio.error) cue(to, playing);  // after an error nothing but a new load plays
      else {
        b.at = to;
        chapter = lastFrom(b.chapters, to);
        if (goTo != null) goTo = to - b.files[part].start; else audio.currentTime = to - b.files[part].start;
      }
      if (was !== chapter) changed();
    },
    // The file ended. True: the book goes on with its next one. At the end of the book it is cued at its start again.
    ended() {
      if (!b) return false;
      const next = b.files[part + 1];
      if (next) {
        const turn = lastFrom(b.chapters, next.start) !== chapter, stop = turn && stopHere();
        cue(next.start, !stop);
        if (turn) changed();
        if (stop) flush();
        return true;
      }
      const unsure = held;
      held = false;  // the end is told, or waits: the start it is cued at is no place to tell later
      b.at = b.duration;
      flush(false, unsure);
      cue(0, false);
      kept = 0;
      changed();
      return false;
    },
  };
}

// ---------- times ----------
const clockTime = (s) => { s = Math.floor(s || 0); const m = Math.floor(s / 60) % 60, two = (n) => String(n).padStart(2, "0"); return s >= 3600 ? `${Math.floor(s / 3600)}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`; };
const hoursOf = (s) => { const m = Math.max(1, Math.round(s / 60)), hr = Math.floor(m / 60); return hr ? `${hr} hr${m % 60 ? ` ${m % 60} min` : ""}` : `${m} min`; };
const started = (b) => !!(b.place && !b.place.finished && b.place.at > 0);
const bookFacts = (b) => (started(b) ? `${hoursOf(b.duration - b.place.at)} left` : b.place && b.place.finished ? "Finished" : hoursOf(b.duration));

// ---------- playing ----------
const kindOf = (b) => (b.show ? "Podcast" : "Audiobook");
const bookPage = (b) => (b.show ? `#/podcast/${b.show.id}` : `#/book/${b.id}`);
const isBook = (t) => !!t && t.kind === "book";
const bookPlays = (id) => books.on && books.book.id === id;
const bookTrack = (b) => ({ kind: "book", id: b.id, title: b.title, artists: b.author ? [b.author] : [], cover: b.cover, duration: b.duration, book: b });
// What stands under the title while a book plays: its chapter, then who wrote it.
const bookLine = (t) => [books.on && books.book === t.book && books.chapter && books.chapter.title, artistsOf(t)].filter(Boolean).join(" · ");
// What the server is told of it for the Backrooms (reportNow). Its id stays out.
const bookNow = (b = books.book) => ({ media: b.show ? "podcast" : "book", title: b.title, author: b.author || null, chapter: (!b.show && books.chapter && books.chapter.title) || null,
  position_ms: Math.round(books.at * 1000), duration_ms: Math.round(b.duration * 1000) || null, rate: books.rate, paused: audio.paused });
let bookAsk = 0;
// from: a second of the book, or null for where they stopped, in whichever app that was: so the place is asked for now.
async function playBook(id, from = null) {
  if (jam.on) return toast("Leave the jam first. Jams play music", true);
  // Play first, then the jump: a chapter chosen now wins over the place another app went on to (catchUp).
  if (bookPlays(id)) { if (audio.paused || audio.error) togglePlay(); if (from != null) books.seek(from); return; }
  handoff.detach();
  const asked = TOKEN, last = newChoice(), mine = ++bookAsk, q = P.queue, i = P.i - P.movedOn;
  try {
    const b = await api(`/api/books/${id}`);
    if (!last() || mine !== bookAsk || P.queue !== q || P.i - P.movedOn !== i || jam.on || handoff.following) return;  // something else was chosen meanwhile
    if (!b.files.length) return toast(`${b.title} has no audio`, true);
    b.told = b.place ? b.place.at : 0;
    b.fresh = true;  // the server was asked just now (openBook)
    OPENED.set(b.id, b);
    b.at = from ?? (started(b) ? b.place.at : 0);
    // The last place here never reached the server, and no other app has gone on since: it is the newest one.
    if (waits(b) && Math.abs(b.told - UNSENT.b.told) < 2) {
      UNSENT.b = b;
      if (from == null) b.at = UNSENT.at < b.duration - 1 ? UNSENT.at : 0;
    } else if (waits(b)) UNSENT.b = null;  // another app has: it is the older one now
    recordSkip();
    Object.assign(P, { endedAt: 0, queue: [bookTrack(b)], from: b.show ? b.show.title : b.title, auto: new Set(), order: null, playWhenFetched: false });
    load(0, true);
  } catch (err) { if (TOKEN === asked) toast(plainError(err), true); }
}
// The two buttons beside Play jump in a book, as they do on the lock screen: back is shorter, to hear a sentence again.
const JUMP = { prev: -15, next: 30 };
const skipBook = (by) => { handoff.detach(); books.seek(books.at + by); updateProgressDisplay(); };
function sayJumps(book) {
  for (const x of ["", "fs-"]) for (const [id, song, jump] of [["prev", "Previous", "Back 15 seconds"], ["next", "Next", "Forward 30 seconds"]]) {
    const b = $(`#${x}${id}`);
    b.title = book ? jump : song;
    b.setAttribute("aria-label", b.title);
  }
}
// Only while a book plays: on an iPhone these two take the place of next and previous.
function bookKeys(on) {
  if (!("mediaSession" in navigator)) return;
  for (const [name, by] of [["seekbackward", JUMP.prev], ["seekforward", JUMP.next]]) {
    try { navigator.mediaSession.setActionHandler(name, on ? () => skipBook(by) : null); } catch { /* unsupported action */ }
  }
}
const playedUnit = () => (!books.on ? "song" : books.chapter ? "chapter" : books.book.show ? "episode" : "book");
// Play on a book that was paused here. Another app may have gone on with it since, so the server is asked, and the book moves
// to the newer place. It plays at once all the same: a phone allows that only within the press. b.told is the last place the
// server took from here or gave us: only a place that differs from it is someone else's.
// Until the server has said it, nothing is told: the old place could overwrite the newer one.
let CHECK = null;  // the question on its way: {b, n: how often they had jumped by then}
async function catchUp() {
  const b = books.book, mine = CHECK = { b, n: CHECK && CHECK.b === b ? CHECK.n : books.moves }, over = () => CHECK !== mine || books.book !== b;
  let d, sure = false;
  books.hold(true);
  while (!sure) {
    await Promise.all([...TELLING].filter((x) => x.id === b.id).map((x) => x.done));  // asked before a report arrived, our own older place would look like another app's
    if (over()) return;
    const n = sends;
    d = await api(`/api/books/${b.id}`).catch((err) => { sure = err.status === 404 || err.status === 409; return null; });  // no book, or signed out there: a report says so
    if (over()) return;
    if (books.moves !== mine.n) break;  // a jump made here is what they want
    if (n !== sends) continue;
    sure = sure || !!d;
    if (!sure) await new Promise((done) => setTimeout(done, 20000));
    if (over()) return;
  }
  CHECK = null;
  books.hold(false);
  if (!d || !d.place || d.place.finished || Math.abs(d.place.at - b.told) < 2 || books.moves !== mine.n) { if (audio.paused) books.flush(); return; }  // paused again meanwhile: that was not told
  if (waits(b)) UNSENT.b = null;
  b.told = d.place.at;
  books.seek(d.place.at);
}
// The queue came to a book. Unless playBook has just asked, another app may have gone on with it since it was here.
function openBook(b) {
  books.open(b, false);
  if (!b.fresh) catchUp();
  b.fresh = false;
}
// Another Audiobookshelf name, or none: the book that is open, and a place that waits, were the first one's.
function leaveAccount() {
  forgetUnsent();
  bookAsk++;  // one still on its way is the first name's too
  CHECK = null;
  books.drop();
  const k = P.queue.findIndex(isBook);
  if (k < 0) return;
  if (k === P.i) audio.pause();
  removeFromQueue(k);
}
const SPEED_KEY = "tapedeck.book-speed", SPEEDS = [0.8, 1, 1.2, 1.5, 1.75, 2];
function setSpeed(r) {
  books.speed(r);
  try { localStorage.setItem(SPEED_KEY, String(r)); } catch { /* private mode */ }
  drawSpeed();
  reportNow();
}
function drawSpeed() {
  for (const el of document.querySelectorAll("[data-speed]")) { el.textContent = `${books.rate}×`; el.title = `Speed: ${books.rate}×`; el.setAttribute("aria-label", el.title); }
}
const openSpeedMenu = (anchor) => showMenu(anchor, SPEEDS.map((r) => [r === books.rate ? "check" : "gauge", `${r}×`, () => setSpeed(r)]), { title: "Speed" });
function keepPlace(b, at, listened, last, unsure) {
  let it = [...LIB.books, ...LIB.episodes].find((x) => x.id === b.id);
  if (!it && b.show) LIB.episodes.unshift(it = { ...b, place: null });
  b.place = { at, finished: at >= b.duration - 1, updated: Date.now() / 1000 };
  if (it) { const was = bookFacts(it); it.place = b.place; if (was !== bookFacts(it)) renderLibrary(); }
  if (waits(b)) { listened += UNSENT.listened; UNSENT.b = null; }  // this one is newer
  if (last) return placeAtClose(b, at, listened);
  if (unsure && !(CHECK && CHECK.n !== books.moves)) { Object.assign(UNSENT, { b, at, listened, n: ++reports, unsure }); return sendAgain(); }  // which asks first
  return tellPlace(b, at, listened);
}
// A place the server did not take is kept and sent again, also after the book gave way to a song. Only the last one.
const UNSENT = { b: null, at: 0, listened: 0, n: 0, unsure: false, timer: null };  // n: which report it was, of all
let reports = 0, sends = 0, others = 0;  // sends: with those sent again; others: reports up to this one were another Audiobookshelf name's
const TELLING = new Set();  // the reports under way: {id, n, done}
const OPENED = new Map();  // each book as the server last gave it to play
const waits = (b) => !!UNSENT.b && UNSENT.b.id === b.id;
// The book was opened anew since this report of it was made, and at another place than was known then: that one is newer.
const outdated = (b) => { const now = OPENED.get(b.id); return !!now && now !== b && Math.abs(now.told - b.told) >= 2; };
const placeBody = (at, listened) => ({ at: Math.round(at * 10) / 10, listened, page: PAGE_ID });  // the page as in reportNow: its book is still on
// n: a report that is sent again keeps its number, for it is as old as it was.
async function tellPlace(b, at, listened, again = 0) {
  const asked = TOKEN, n = again || ++reports, mine = { id: b.id, n };
  mine.done = new Promise((done) => { mine.over = done; });
  TELLING.add(mine);
  sends++;
  try {
    await api(`/api/books/${b.id}/place`, { method: "POST", body: placeBody(at, listened) });
    if (n <= others) return;
    b.told = at;
    b.taken = n;
    if (bookPlays(b.id)) books.book.told = at;  // it may have been fetched anew since
    if (waits(b) && UNSENT.n < n) UNSENT.b = null;  // two were under way, and the older one was refused
  } catch (err) {
    if (TOKEN !== asked || n <= others || err.status === 404 || b.taken > n || outdated(b) || (waits(b) && UNSENT.n > n)) return;  // the book is gone, or a newer place was taken or waits
    if (err.status === 409 && !again) toast(err.message, true);
    Object.assign(UNSENT, { b, at, n, unsure: false, listened: listened + (waits(b) ? UNSENT.listened : 0) });
    sendLater();
  } finally { TELLING.delete(mine); mine.over(); }
}
function sendLater() { clearTimeout(UNSENT.timer); UNSENT.timer = setTimeout(sendAgain, 20000); }
async function sendAgain() {
  const { b, at, listened, n } = UNSENT, asked = TOKEN;
  if (!b) return;
  if ([...TELLING].some((x) => x.id === b.id)) return sendLater();  // sent now, it could get there after a newer one
  let gone = false;
  const d = await api(`/api/books/${b.id}`).catch((err) => { gone = err.status === 404; return null; });
  if (TOKEN !== asked || !UNSENT.b || UNSENT.n !== n) return;
  if (!d && !gone) { UNSENT.unsure = true; return sendLater(); }  // whether another app has gone on is not known
  UNSENT.b = null;
  if (gone || d.place && Math.abs(d.place.at - b.told) > 2) return;  // another app has gone on since: its place is the newer one
  return tellPlace(b, at, listened, n);
}
function forgetUnsent() { UNSENT.b = null; others = reports; clearTimeout(UNSENT.timer); }  // never told for the next person at this browser, or for another Audiobookshelf name
// As the page closes only a request marked keepalive still gets out.
function placeAtClose(b, at, listened) {
  return fetch(`/api/books/${b.id}/place`, { method: "POST", keepalive: true, headers: { Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/json" }, body: JSON.stringify(placeBody(at, listened)) }).catch(() => {});
}
// Signing out: the place in the book that is open, and one that waits to be sent again.
function lastPlaces() {
  const said = books.leave();
  return Promise.all([said, UNSENT.b && !UNSENT.unsure && placeAtClose(UNSENT.b, UNSENT.at, UNSENT.listened)]);
}
function closeBooks() {
  books.flush(true);
  if (UNSENT.b && !UNSENT.unsure) placeAtClose(UNSENT.b, UNSENT.at, UNSENT.listened);
}
function openBookMenu(anchor, t) {
  const now = current() === t, page = bookPage(t.book);
  showMenu(anchor, [bookPlays(t.id) ? null : ["play", "Play", () => playBook(t.id)],
    location.hash === page ? null : [t.book.show ? "radio" : "books", t.book.show ? "Go to podcast" : "Go to book", () => { closeFs(); location.hash = page; }],
    ...(now ? [["gauge", `Speed: ${books.rate}×`, () => openSpeedMenu(anchor)], ["timer", sleepLabel(), () => openSleepMenu(anchor)]] : [])].filter(Boolean), { t });
}

// ---------- the library and the page of a book ----------
async function loadBooks() {
  const asked = TOKEN;
  const d = await api("/api/books").catch(() => null);  // Audiobookshelf is off or slow: the books known so far stay
  if (TOKEN !== asked || !d || !Array.isArray(d.books)) return;
  const got = { books: d.books, podcasts: d.podcasts, episodes: d.episodes, shelf: d.state };
  Object.assign(LIB, got);
  swrWrite("books", got, true);
  renderLibrary();
}
const bookRow = (b) => ({ href: bookPage(b), art: art(b, 120), name: b.title, menu: (a) => openBookMenu(a, bookTrack(b)), sub: `${b.show ? "Episode" : "Audiobook"} · ${started(b) ? bookFacts(b) : b.author || bookFacts(b)}` });
const showRow = (s) => ({ href: `#/podcast/${s.id}`, art: art(s, 120), name: s.title, sub: ["Podcast", s.author].filter(Boolean).join(" · ") });
// Without a chip only what someone is in the middle of; under a chip every one.
function bookRows(chip) {
  if (LIB.shelf === "expired") return chip === "books" ? [{ href: "#/settings", art: tile("books", "books"), name: "Audiobookshelf", sub: "Sign in again in Settings" }] : [];
  if (chip) return chip === "books" ? LIB.books.map(bookRow) : LIB.podcasts.map(showRow);
  return [...LIB.books, ...LIB.episodes].filter(started).sort((a, b) => b.place.updated - a.place.updated).slice(0, 3).map(bookRow);
}
const bookChapters = (t) => (t.book.chapters.length > 1 ? chapterList(t.book, h("div", { class: "q-h" }, h("b", { text: "Chapters" }))) : []);
function chapterList(b, heading = null) {
  const at = started(b) && !bookPlays(b.id) ? b.place.at : -1, on = books.on && books.chapter;
  const rows = b.chapters.map((c, i) => h("div", { class: `song chapter${on && bookPlays(b.id) && on.start === c.start ? " playing-now" : ""}`, role: "listitem", "data-start": c.start, "data-book": b.id, onclick: () => (bookPlays(b.id) && books.chapter && books.chapter.start === c.start ? togglePlay() : playBook(b.id, c.start)) },
    h("button", { type: "button", class: "n", title: "Play", "aria-label": `Play ${c.title}` }, h("span", { class: "num", text: i + 1 }), bars(), playGlyph()),
    h("div", { class: "two" }, h("b", { class: "ttl", text: c.title }), at >= c.start && at < c.end ? h("span", { class: "sub", text: `You stopped here, ${clockTime(at - c.start)} in` }) : null),
    h("span", { class: "time", text: clockTime(c.end - c.start) })));
  return [heading, h("div", { class: "songs chapters", role: "list" }, rows)].filter(Boolean);
}
function markChapter() {
  const c = books.on && books.chapter;
  document.querySelectorAll(".chapter").forEach((el) => {
    const mine = bookPlays(el.dataset.book), episode = el.classList.contains("episode"), stopped = mine && !episode && el.querySelector(".sub");
    el.classList.toggle("playing-now", mine && (episode || (!!c && Number(el.dataset.start) === c.start)));
    if (stopped) stopped.remove();  // it plays: where they stopped is over
  });
}
// A list of chapters beside the player opens at the one that plays, with two rows above it, and goes along with it as long as
// it is in view: someone who scrolled away is looking for another.
const chapterBoxes = () => ["#right-b", "#fs-next-up"].map((x) => $(x)).filter((x) => x.clientHeight);
const chapterRow = (box) => { const el = box.querySelector(".chapter.playing-now"); return el && { el, y: el.getBoundingClientRect().top - box.getBoundingClientRect().top }; };
function showChapter(box) { const row = chapterRow(box); if (row) box.scrollTop += row.y - 2 * row.el.offsetHeight; }
function turnChapter() {
  const follow = chapterBoxes().filter((box) => { const row = chapterRow(box); return !row || (row.y > -row.el.offsetHeight && row.y < box.clientHeight); });
  markChapter();
  follow.forEach(showChapter);
}
function vBook(id) {
  return showing(`book:${id}`, `/api/books/${encodeURIComponent(id)}`, (b) => {
    const t = bookTrack(b), dot = () => " · ";
    // The line is cut at its end where there is little room, so the time left stands before the reader and the year.
    const meta = [b.author ? h("span", { class: "strong", text: b.author }) : null, [b.author ? "" : null, started(b) || (b.place && b.place.finished) ? `${hoursOf(b.duration)}, ${bookFacts(b).toLowerCase()}` : hoursOf(b.duration), b.narrator && `Read by ${b.narrator}`, b.year].filter((x) => x != null && x !== false).join(dot())];
    view.replaceChildren(...band({ kind: "Audiobook", title: b.title, picture: art(b, 600, "", true), meta, start: () => playBook(id), plays: () => bookPlays(id), controls: [moreButton(b.title, (a) => openBookMenu(a, t))] }),
      ...(b.chapters.length > 1 ? chapterList(b, sectionHead("Chapters")) : []),
      ...(b.description ? [h("section", { class: "shelf" }, sectionHead("About this book"), h("p", { class: "book-about", text: b.description }))] : []));
  }, loadingBand(), () => vBook(id));
}

document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible" && TOKEN && LIB.shelf === "on") loadBooks(); });  // another app may have gone on with a book

// A show: its episodes, the newest first. A dot marks one that was never started. The big button goes on with the episode they
// are in the middle of, else plays the newest they have not finished.
function vPodcast(id) {
  return showing(`podcast:${id}`, `/api/podcasts/${encodeURIComponent(id)}`, (d) => {
    const next = d.episodes.filter(started).sort((a, b) => b.place.updated - a.place.updated)[0] || d.episodes.find((e) => !e.place) || d.episodes[0];
    const day = (s) => new Date(s * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" });
    const row = (e) => h("div", { class: "song chapter episode", role: "listitem", "data-start": "", "data-book": e.id, onclick: () => (bookPlays(e.id) ? togglePlay() : playBook(e.id)), oncontextmenu: onRight((a) => openBookMenu(a, bookTrack(e))) },
      h("button", { type: "button", class: "n", title: "Play", "aria-label": `Play ${e.title}` }, h("span", { class: "num", text: e.place ? "" : "•" }), bars(), playGlyph()),
      h("div", { class: "two" }, h("b", { class: "ttl", text: e.title }), h("span", { class: "sub", text: [e.published && day(e.published), started(e) || e.place ? bookFacts(e) : null].filter(Boolean).join(" · ") })),
      h("span", { class: "time", text: hoursOf(e.duration) }));
    view.replaceChildren(...band({ kind: "Podcast", title: d.title, picture: art(d, 600, "", true), meta: [d.author ? h("span", { class: "strong", text: d.author }) : null, `${d.author ? " · " : ""}${plural(d.episodes.length, "episode")}`],
      start: next ? () => playBook(next.id) : null, plays: () => books.on && !!books.book.show && books.book.show.id === id }),
    d.episodes.length ? h("div", { class: "songs chapters", role: "list" }, d.episodes.map(row)) : empty("radio", "No episodes yet", "Download some in Audiobookshelf and they show here."),
    ...(d.description ? [h("section", { class: "shelf" }, sectionHead("About this podcast"), h("p", { class: "book-about", text: d.description }))] : []));
    markChapter();
  }, loadingBand(), () => vPodcast(id));
}

// ---------- Settings: connect Audiobookshelf ----------
function audiobooksSection() {
  const row = pref("Audiobookshelf", ""), section = prefs("Audiobooks and podcasts", row), asked = TOKEN;
  section.hidden = !!ME && ME.role === "person";  // until it is known whether this server has one to sign in to
  const draw = (s) => {
    if (TOKEN !== asked) return [];
    section.hidden = !s.ready && !s.can_choose;
    say(row, s.state === "on" ? `Signed in as ${s.username}. Everything there is in Your Library, and your place stays the same in every app`
      : s.state === "expired" ? "Audiobookshelf signed Tapedeck out. Sign in again to go on listening"
        : "Play the audiobooks and podcasts on your own Audiobookshelf server here, from where its apps left off");
    const again = (next) => { row.querySelector(".pref-e").replaceChildren(...draw(next)); loadBooks(); };
    const sign = pillButton(s.state === "expired" ? "Sign in" : "Connect", () => askBooks(s, (next) => { if (next.username !== s.username || next.url !== s.url) leaveAccount(); again(next); toast("Your audiobooks and podcasts are in Your Library"); }), "ghost");
    const off = twoClickButton("Disconnect", "Click again to disconnect", "pill small danger", "x", async () => { try { const next = await api("/api/audiobookshelf", { method: "DELETE" }); leaveAccount(); again(next); toast("Disconnected from Audiobookshelf"); } catch (err) { toast(plainError(err), true); } });
    return s.state === "on" ? [off] : s.state === "expired" ? [sign, off] : [sign];
  };
  later(row, api("/api/audiobookshelf"), draw);
  return section;
}
function askBooks(s, done) {
  const field = (type, more) => h("input", { type, class: "field", required: true, autocapitalize: "none", spellcheck: "false", autocomplete: "off", ...more });
  const url = s.can_choose ? field("url", { placeholder: "http://192.168.1.20:13378", value: s.url || "" }) : null, user = field("text", { value: s.username || "" }), pw = field("password");
  const wrong = h("p", { class: "sheet-bad", role: "alert", hidden: true }), go = h("button", { type: "submit", class: "pill primary" }, "Sign in"), asked = TOKEN;
  openSheet("Connect Audiobookshelf", h("form", { class: "sheet-b book-sign", onsubmit: async (e) => {
    e.preventDefault();
    go.disabled = true;
    wrong.hidden = true;
    try {
      const next = await api("/api/audiobookshelf", { method: "PUT", body: { ...(url ? { url: url.value.trim() } : {}), username: user.value.trim(), password: pw.value } });
      if (TOKEN !== asked) return;
      closeSheet();
      done(next);
    } catch (err) { if (TOKEN !== asked) return; wrong.textContent = plainError(err); wrong.hidden = false; go.disabled = false; }
  } }, h("p", { class: "muted", text: "With your own Audiobookshelf username and password. Tapedeck uses the password once and does not keep it." }),
  url ? labelled("Address", url) : null, labelled("Username", user), labelled("Password", pw), wrong,
  h("div", { class: "sheet-end answers" }, h("button", { type: "button", class: "pill ghost", onclick: () => closeSheet() }, "Cancel"), go)));
}
