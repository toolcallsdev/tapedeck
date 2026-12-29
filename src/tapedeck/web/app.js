// tapedeck web console. Vanilla JS, no build step. Every catalog string is inserted with textContent (no innerHTML).
"use strict";

// This script in the page of 0.5.2: that version's service worker still answers the first visit after its update, and takes
// the page from its cache when the server is slow. Without that cache the reload brings the page that belongs to this script.
if (!document.querySelector('script[src^="ui.js"]')) {
  caches.delete("tapedeck-shell-v2").finally(() => location.reload());
  throw new Error("The page of an older version: loading today's");
}

// Consume once, before the phone navigation stack sees the fragment. If signed out,
// keep the link only in memory until login. Neither a resize nor Back replays it.
function takeLink() {
  const hash = location.hash;
  if (!/^#\/(play|listen-along)\//.test(hash)) return null;
  history.replaceState(null, "", "#/discover");
  return hash;
}
let pendingLink = takeLink();
window.addEventListener("hashchange", () => { pendingLink = takeLink(); });

const $ = (sel) => document.querySelector(sel);
const view = $("#view");
let TOKEN = localStorage.getItem("tapedeck.token") || "";
// "mac" when the server runs on a Mac (from /api/health): if it stops answering, that Mac is most likely asleep.
let HOST = localStorage.getItem("tapedeck.host") || "";

const fmt = (s) => (s ? `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}` : "");
const artistsOf = (t) => (t.artists || []).join(", ");

// What the server's owner lets this person do (whoami.may): what they may not is not offered. An older server allows all.
const allowed = (what) => !(ME && ME.may && ME.may[what] === false);
const only = (what, ...items) => (allowed(what) ? items : []);

// ---------- API ----------
async function api(path, opts = {}) {
  const asked = TOKEN;
  let res;
  try {
    res = await fetch(path, {
      ...opts,
      headers: { Authorization: `Bearer ${TOKEN}`, ...(opts.body ? { "Content-Type": "application/json" } : {}) },
      body: opts.body ? JSON.stringify(opts.body) : undefined,
    });
  } catch (err) {
    if (err && err.name === "AbortError") throw err;
    setOffline(true);
    throw err;
  }  // the server could not be reached at all
  // A proxy (Tailscale serve) answers 502 to 504 for a server that is gone, and so does Tapedeck when YouTube fails: ask which.
  if (res.status < 500) setOffline(false); else reachable().then((up) => setOffline(!up));
  if (res.status === 401) { if (TOKEN === asked) signOut(); throw new Error("Signed out"); }
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw Object.assign(new Error(data.error || `HTTP ${res.status}`), { status: res.status, needs: data.needs });
  return data;
}
const SWR = new Map();
// Cached answers belong to the session that fetched them: a feed fetched by one person and landing after they signed
// out (or a feed left from before) must never show to the next person on this browser.
const who = () => { let h = 0; for (const c of TOKEN) h = (h * 31 + c.charCodeAt(0)) | 0; return String(h); };
function swrRead(key, persist = false) {
  if (SWR.has(key)) { const e = SWR.get(key); return e && e.who === who() ? e.val : null; }
  if (persist) {
    try {
      const raw = localStorage.getItem(`tapedeck.swr.${key}`);
      if (raw) {
        const e = JSON.parse(raw);  // { who, val }; an untagged entry from an older version never matches
        if (e && e.who === who()) { SWR.set(key, e); return e.val; }
      }
    } catch { /* ignore */ }
  }
  return null;
}
function swrWrite(key, val, persist = false) {
  SWR.set(key, { who: who(), val });
  if (persist) {
    try { localStorage.setItem(`tapedeck.swr.${key}`, JSON.stringify({ who: who(), val })); } catch { /* quota */ }
  }
}
// A book's cover is already an address on this server; a song's is one out there that the server fetches.
const cover = (t, s = 300) => (!t || !t.cover ? "" : t.cover.startsWith("/api/books/") ? `${t.cover}&s=${s}&t=${encodeURIComponent(TOKEN)}` : `/api/cover?s=${s}&t=${encodeURIComponent(TOKEN)}&u=${encodeURIComponent(t.cover)}`);
const streamUrl = (vid) => `/api/stream/${vid}?t=${encodeURIComponent(TOKEN)}`;
// Covers load at most COVER_SLOTS at a time, and only once near the screen. A browser opens 6 connections to one
// server; a first Home asked for ~100 covers at once, so the song you tapped waited behind them (measured
// 2026-12-08 on a fresh server: 2.7-4.1 s to first sound, 0.87 s with covers blocked). Three are left for the song.
const COVER_SLOTS = 3;
const coverQueue = [];
const coverLoaded = new Set();  // what came through the line: this browser has it now
let coverBusy = 0;
function pumpCovers() {
  while (coverBusy < COVER_SLOTS && coverQueue.length) {
    const img = coverQueue.shift();
    delete img.dataset.queued;
    if (!img.isConnected) continue;
    coverSeen.unobserve(img);
    coverShown.unobserve(img);
    coverBusy += 1;
    let freed = false;
    const free = () => { if (freed) return; freed = true; coverBusy -= 1; pumpCovers(); };
    img.addEventListener("load", () => { coverLoaded.add(img.dataset.src); free(); }, { once: true });
    img.addEventListener("error", free, { once: true });
    setTimeout(free, 8000);  // a cover that never answers must not hold its slot
    img.src = img.dataset.src;
  }
}
// Queued once within 300 px of the page's scroll area (#view, so the margin applies); a cover scrolled past before
// its turn leaves the queue, so after a fast scroll the ones you stopped on come first. A sideways shelf clips its
// covers with no margin, so a cover coming into view also queues the next COVERS_AHEAD in its row.
const COVERS_AHEAD = 4;
function queueCover(img, ahead = false) {
  if (img.dataset.queued || img.getAttribute("src")) return;
  img.dataset.queued = ahead ? "ahead" : "1";
  coverQueue.push(img);
}
const coverSeen = "IntersectionObserver" in window ? new IntersectionObserver((seen) => {
  for (const { target: img, isIntersecting } of seen) {
    if (isIntersecting) {
      queueCover(img);
      const row = img.closest(".row");
      if (row) {
        const waiting = [...row.querySelectorAll("img[data-src]:not([src])")];
        waiting.slice(waiting.indexOf(img) + 1, waiting.indexOf(img) + 1 + COVERS_AHEAD).forEach((n) => queueCover(n, true));
      }
    } else if (img.dataset.queued === "1") { delete img.dataset.queued; coverQueue.splice(coverQueue.indexOf(img), 1); }
  }
  pumpCovers();
}, { root: view, rootMargin: "300px 0px" }) : null;
// Covers outside the page (Your Library, the panel, menus): when they show.
const coverShown = coverSeen && new IntersectionObserver((seen) => {
  for (const { target: img, isIntersecting } of seen) if (isIntersecting) { coverShown.unobserve(img); queueCover(img, true); }
  pumpCovers();
});
function coverImg(src, attrs = {}) {
  const img = h("img", { ...attrs, alt: "" });
  if (coverSeen) { img.dataset.src = src; coverSeen.observe(img); coverShown.observe(img); } else img.src = src;
  return img;
}

// ---------- toast ----------
function toast(msg, isError = false, action = null, ms = 3200) {
  const el = $("#toast");
  el.replaceChildren(...[isError ? icon("warning") : null, h("span", { text: msg }),
    action && h("button", { class: "pill small", type: "button", onclick: () => { el.hidden = true; action.fn(); } }, action.label)].filter(Boolean));
  el.classList.toggle("error", isError);
  if (el.hidden && !calm.matches) el.animate([{ opacity: 0, translate: "0 8px" }, { opacity: 1, translate: "0 0" }], { duration: 160, easing: OUT });
  el.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => (el.hidden = true), ms);
}
// A question in the app's own dialog, for something that can't be taken back.
function ask(title, words, yes) {
  return new Promise((done) => {
    const answer = (v) => { done(v); closeSheet(); };
    const s = openSheet(title, h("div", { class: "sheet-b" }, h("p", { class: "muted", text: words }),
      h("div", { class: "sheet-end answers" }, h("button", { type: "button", class: "pill ghost", onclick: () => answer(false) }, "Cancel"), h("button", { type: "button", class: "pill primary", onclick: () => answer(true) }, yes))));
    s.addEventListener("closed", () => done(false));
  });
}

// ---------- auth ----------
function signOut() {
  handoff.detach();
  clearTimeout(updateTimer);
  stopSocial();
  const place = lastPlaces();  // where they are in a book, while the token still works
  const tok = TOKEN;
  if (tok) {
    // A playlist deleted with Undo still showing goes now, while the token still works; logout waits for it.
    const deletes = sendDeletes(tok);
    // Clear Backrooms "Listening to…" while the token is still valid, if this page set it (see reportNow), then end the
    // session on the server.
    const now = reportNow.said && fetch("/api/backrooms/now", {
      method: "POST",
      headers: { Authorization: `Bearer ${tok}`, "Content-Type": "application/json" },
      body: JSON.stringify({ now: null }),
    }).catch(() => {});
    reportNow.said = reportNow.again = false;  // the next person who signs in here has put nothing up yet
    Promise.all([deletes, now, place]).finally(() => {
      fetch("/api/logout", { method: "POST", headers: { Authorization: `Bearer ${tok}` } }).catch(() => {});
    });
  }
  if (window.closeStory) closeStory();
  closeFs();
  closeRight();
  closeMenu();
  endSleep();
  clearTimeout(busyTimer);
  $("#busy").hidden = $("#tab-badge").hidden = true;
  S.q = "";
  $("#login-error").hidden = true;
  const saved = localStorage.getItem("tapedeck.token");
  if (!saved || saved === tok) {  // another tab may have signed in since: what is saved is that session's now
    localStorage.removeItem("tapedeck.token");
    for (const k of Object.keys(localStorage)) if (/^tapedeck\.(swr\.|recent$)/.test(k)) localStorage.removeItem(k);  // what they heard and searched for
  }
  SWR.clear();
  fresh();  // nothing still loading may draw once signed out
  if (window.caches) caches.delete("tapedeck-covers-v2").catch(() => {});  // what this person listened to
  TOKEN = "";
  P.resumeAt = null;  // nothing of this session's playback comes back after sign-out
  forgetUnsent();
  // The music stops too: the next person at this browser must not hear (or be able to resume) this account's queue.
  P.fetching = false;
  P.playWhenFetched = false;
  P.fetchSeq = (P.fetchSeq || 0) + 1;
  P.queue = [];
  P.i = -1;
  audio.pause();
  audio.removeAttribute("src");
  audio.load();
  renderNow();
  $("#app").hidden = true;
  $("#login").hidden = false;
  checkSetup();
}
// The Sign out buttons: whoever signs in next starts at Home. A session that ended by itself keeps its page, and a link
// that waits for a sign-in keeps its own.
function signOutHere() {
  localStorage.removeItem("tapedeck.token");  // also one that another tab has saved since
  signOut();
  history.replaceState(history.state, "", "#/discover");
}
// First run of a fresh install (the Docker image): no owner login yet, so this card creates one instead of signing in.
let SETUP = false;
async function checkSetup() {
  const res = await fetch("/api/setup").catch(() => null);
  const data = res && res.ok ? await res.json().catch(() => ({})) : {};
  SETUP = data.needed === true;
  $("#login h1").textContent = SETUP ? "Create your login" : "Sign in";
  $("#login-sub").textContent = SETUP ? "You become the owner of this server." : "With the username and password of your music server.";
  $("#login-btn").textContent = SETUP ? "Create login" : "Sign in";
  $("#login-hint").hidden = SETUP;
  $("#setup-hint").hidden = !SETUP;
  $("#password").autocomplete = SETUP ? "new-password" : "current-password";
  for (const el of document.querySelectorAll("#login .setup-only")) el.hidden = !SETUP;
  $("#password2").required = SETUP;
  $("#setup-code").required = SETUP;
}
$("#login-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  try {
    if (SETUP && $("#password").value !== $("#password2").value) throw new Error("The two passwords are different.");
    const res = await fetch(SETUP ? "/api/setup" : "/api/login", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ username: $("#username").value.trim(), password: $("#password").value,
                             ...(SETUP ? { code: $("#setup-code").value.trim() } : {}) }),
    });
    const data = await res.json().catch(() => ({}));
    if (SETUP && res.status === 409) checkSetup();  // someone already made the login: show the sign-in card
    if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
    TOKEN = data.token;
    $("#password").value = "";
    $("#password2").value = "";
    $("#setup-code").value = "";
    localStorage.setItem("tapedeck.token", TOKEN);
    start();
  } catch (err) {
    $("#login-error").textContent = err.message;
    $("#login-error").hidden = false;
  }
});

// ---------- player ----------
const audio = $("#audio");
const P = { queue: [], i: -1, from: "", sentPlay: false, sentFinish: false, sentSkip: false, heard: false, auto: new Set(), fetching: false, playWhenFetched: false, fetchSeq: 0, press: 0, endedAt: 0, movedOn: 0, stopAtEnd: !autoplayOn(), quiet: true };
const current = () => P.queue[P.i];

function event(track, kind) {
  if (!track || !track.video_id) return;
  api("/api/events", { method: "POST", body: { track, event: kind } }).catch(() => {});
}
const PAGE_ID = Math.random();  // two tabs of one browser are two players, and a paused song ends the one its own page had told before
// Backrooms "Listening to…": the server holds this account's link (the Mac app hands it over), checks privacy,
// passes on only changes and keeps a playing song alive while this page sleeps. Following someone (Listen
// Along) or nothing loaded shows nothing. A book goes as `book`, which the server passes on only if someone may see it there.
// One report at a time: the server takes them one by one, half a minute each while YouTube Music gives no answer, and six that
// wait would leave the browser no connection for the music. What changed meanwhile is told after it, as it is by then.
function reportNow() {
  if (!TOKEN) return;
  if (reportNow.busy) { reportNow.again = true; return; }
  reportNow.again = false;
  const t = current();
  const d = Number.isFinite(audio.duration) && audio.duration > 0 ? audio.duration : (t && t.duration) || 0;
  const book = isBook(t) && books.on && audio.src && !handoff.following ? bookNow() : null;
  const now = t && t.video_id && audio.src && !handoff.following ? {
    video_id: t.video_id, title: t.title, artist: artistsOf(t) || null, album: t.album || null,
    cover: t.cover || null,
    position_ms: Math.round((audio.currentTime || 0) * 1000), duration_ms: d ? Math.round(d * 1000) : null, paused: audio.paused,
  } : null;
  if (!now && !book && !reportNow.said) return;  // a page that played nothing has nothing to take back: another device may be playing
  reportNow.said = !!(now || book);
  reportNow.busy = true;
  api("/api/backrooms/now", { method: "POST", body: { now, page: PAGE_ID, ...(book && { book }) } }).catch(() => {}).finally(() => {
    reportNow.busy = false;
    if (reportNow.again) reportNow();
  });
}

const handoff = createHandoff({
  audio, api,
  cue: track => setList([track], 0, "", false),
  notify: message => toast(message, true),
  status(host, prompt) {
    $("#follow").hidden = !host;
    $("#follow-label").textContent = host ? `Listening along with @${host}` : "";
    const box = $("#play-prompt");
    box.hidden = !prompt;
    box.replaceChildren();
    if (!prompt) return;
    const { track, seconds, play } = prompt;
    box.append(h("section", { class: "play-card" }, art(track, 480, "", true),
      h("strong", { text: track.title }), h("span", { class: "muted", text: artistsOf(track) }),
      h("button", { class: "pill primary", onclick: play }, ficon("play"),
        host ? "Tap to listen along" : seconds ? `Tap to play at ${fmt(seconds)}` : "Tap to play"),
      h("button", { class: "pill ghost", onclick: handoff.detach }, host ? "Leave" : "Cancel")));
  },
});
$("#follow-leave").addEventListener("click", handoff.detach);
window.addEventListener("pagehide", handoff.detach);
// A page closed while a song plays takes the song down at once: otherwise the server would keep it "playing" in
// Backrooms until it ends. A paused song is left alone: the server stops renewing it, so Backrooms lets it go 1 to 3
// minutes after the pause (its activity lasts 3 minutes from the last report). Not one whose pause the server has yet to
// hear of. `keepalive` lets the request finish while the page is closing.
function clearNow() {
  if (!TOKEN) return;
  fetch("/api/backrooms/now", {
    method: "POST", keepalive: true,
    headers: { Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/json" },
    body: JSON.stringify({ now: null }),
  }).catch(() => {});
}
window.addEventListener("pagehide", () => { if (!audio.paused || reportNow.again) clearNow(); });
window.addEventListener("pageshow", e => { if (e.persisted) reportNow(); });
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") reportNow(); });

// A jam: the server decides what plays; this page follows (jam.js) and passes the buttons on.
const jam = createJam({
  audio, api,
  load(tracks, i) {
    P.queue = tracks;
    P.from = jam.state.name;
    P.auto = new Set();
    load(i, false);
    const upNext = tracks.slice(i + 1, i + 3).map((t) => t.video_id);
    if (upNext.length) api("/api/prefetch", { method: "POST", body: { video_ids: upNext } }).catch(() => {});
  },
  again() { P.resumeAt = null; audio.src = streamUrl(current().video_id); },  // still the same listen; jam.align finds the second
  queue(tracks, i) {
    P.queue = tracks;
    P.i = i;
    if (i < 0 && audio.src) { books.leave(); audio.removeAttribute("src"); audio.load(); renderNow(); }  // the last song left the jam
    renderQueue();
  },
  changed: () => jamChanged(),
  blocked: () => jamChanged(),
  over: (reason) => jamOver(reason),
  has: (t) => !!current() && !!audio.src && !audio.ended && current().video_id === t.video_id,
});

const books = createBooks({
  audio,
  src: (id, n) => `/api/books/${id}/audio/${n}?t=${encodeURIComponent(TOKEN)}`,
  save: keepPlace,
  changed: () => { sayWho(current()); updateProgressDisplay(); turnChapter(); reportNow(); },  // the lists stay as they are, and so does the keyboard's place in them
  stopHere: () => { if (!SLEEP.endOfSong) return false; sleepNow(); return true; },
});
books.speed(Number(saved(SPEED_KEY)) || 1);
window.addEventListener("pagehide", closeBooks);

function leaveCurrent() {
  handoff.detach();
  recordSkip();
}

function recordSkip() {
  const t = current();
  if (!t || !P.sentPlay || P.sentFinish || P.sentSkip) return;  // after Next this song can play on, until Autoplay answers
  const pos = audio.currentTime || 0;
  if (pos < 30 && !P.heard) { P.sentSkip = true; event(t, "skip"); }  // Spotify's rule: a listen past 30 s is a real listen, never a skip
}

// Someone chose what plays. The function it returns says whether that is still the last choice, by the same person: a list the
// server took a while to send must not replace what was chosen since. (A guest who may only add songs to a jam replaces nothing.)
const newChoice = () => { const asked = TOKEN, press = jam.on && !jam.state.can_control ? P.press : ++P.press; return () => TOKEN === asked && P.press === press; };
// from: what the list is called ("Quick picks", an album title): the queue and the player say it, and that page's play
// button shows Pause.
function playList(tracks, i = 0, from = "") {
  newChoice();
  if (jam.on) return jamPlay(tracks, i);
  handoff.detach();
  setList(tracks, i, from, true);
}
function setList(tracks, i, from, autoplay) {
  P.endedAt = 0;  // someone chose this: never "the player moving on by itself" for the sleep timer
  const songs = tracks.filter((t) => t.video_id);
  if (!songs.length) return;
  const start = Math.max(0, songs.indexOf(tracks[i]));
  recordSkip();
  P.queue = songs;
  P.from = from;
  P.auto = new Set();
  P.playWhenFetched = false;
  P.order = null;
  if (!SHUFFLE || !autoplay || songs.length < 2) return load(start, autoplay);
  // Shuffled: the song that was picked plays first and the whole list follows it, in a random order.
  P.order = songs.map((t) => t.video_id);
  songs.unshift(...songs.splice(start, 1));
  mixFrom(1);
  load(0, true);
}
// Autoplay: with two songs or fewer left, ask tapedeck what follows the last one (Up Next re-ranked by your taste).
function topUp(thenPlay = false) {
  if (handoff.following || jam.on) return;
  if (P.stopAtEnd) { if (thenPlay) audio.pause(); return; }  // Autoplay is off (Settings)
  if (REPEAT === "all") return;  // the queue loops on itself: nothing is added, and next() wraps to the first song
  const last = P.queue[P.queue.length - 1];
  // A request already in flight plays its first new track when it lands, so Next at the end never goes nowhere.
  if (P.fetching) { if (thenPlay) P.playWhenFetched = true; return; }
  if (!last || !last.video_id) { if (thenPlay) audio.pause(); return; }
  P.fetching = true;
  P.playWhenFetched = thenPlay;
  const seq = (P.fetchSeq = (P.fetchSeq || 0) + 1);
  const exclude = P.queue.map((x) => x.video_id).slice(-150).join(",");
  const q = P.queue;
  api(`/api/autoplay/${last.video_id}?limit=10&exclude=${encodeURIComponent(exclude)}`).then((more) => {
    if (seq !== P.fetchSeq) return;
    if (q !== P.queue || P.i < 0) {
      // A new list started (or the queue was emptied) while this was in flight: these picks belong to the old one.
      P.playWhenFetched = P.fetching = false;
      if (P.i >= 0 && P.queue.length - 1 - P.i <= 2) topUp();
      return;
    }
    if (REPEAT === "all") {
      // Repeat All was switched on while this was in flight: the queue loops now, so these picks are dropped.
      const play = P.playWhenFetched;
      P.playWhenFetched = P.fetching = false;
      if (play && P.i + 1 >= P.queue.length) load(0);
      return;
    }
    if (P.stopAtEnd) { P.playWhenFetched = P.fetching = false; return; }  // Autoplay was switched off meanwhile: the same, and a song that plays goes on
    const have = new Set(P.queue.map((x) => x.video_id));
    const fresh = (more || []).filter((t) => t.video_id && !have.has(t.video_id));
    fresh.forEach((t) => P.auto.add(t.video_id));
    const atEnd = P.i + 1 >= P.queue.length;
    P.queue.push(...fresh);
    renderQueue();  // an open queue panel must show the tracks Autoplay just added
    const play = P.playWhenFetched;
    P.playWhenFetched = false;
    P.fetching = false;
    if (play && atEnd && fresh.length) { P.movedOn++; load(P.i + 1); }
    else if (play && !fresh.length) audio.pause();
  }).catch(() => {
    if (seq !== P.fetchSeq) return;
    if (P.playWhenFetched && !P.stopAtEnd) audio.pause();
    P.playWhenFetched = false;
    P.fetching = false;
  });
}
function enqueue(t, next = false) {
  if (!t.video_id) return;
  if (jam.on) return jamAdd([t], next);
  if (P.i < 0) return playList([t]);
  if (next) {
    if (current().video_id === t.video_id) return toast(`Already playing: ${t.title}`);
    const from = P.queue.findIndex((x, k) => k !== P.i && x.video_id === t.video_id);
    if (from >= 0) { playNext(from); return; }  // already queued: move it, never duplicate it
  }
  if (!next) {
    if (current().video_id === t.video_id) return toast(`Already playing: ${t.title}`);
    return toast(addToQueue([t]) ? `Added to queue: ${t.title}` : `Already in the queue: ${t.title}`);
  }
  P.auto.delete(t.video_id);
  P.queue.splice(P.i + 1, 0, t);
  renderQueue();
  toast(`Playing next: ${t.title}`);
}
// The songs on their way, the playing one included. With Repeat: all, the ones that were played come again too.
const coming = () => new Set((REPEAT === "all" && !jam.on ? P.queue : P.queue.slice(P.i)).map((t) => t.video_id));
// Where Autoplay's picks start, from `from` on (without any: the end). A pick that someone added or moved is theirs: it leaves P.auto.
const picksFrom = (from) => { const k = P.queue.findIndex((t, i) => i >= from && P.auto.has(t.video_id)); return k < 0 ? P.queue.length : k; };
// Add to queue: before Autoplay's picks, which nobody chose. It never makes a second copy: a song on its way stays where it
// is, and one that was played, or that only Autoplay picked, moves. Says how many it added.
function addToQueue(list) {
  const on = coming();
  P.queue.slice(P.i + 1).forEach((t) => { if (P.auto.has(t.video_id)) on.delete(t.video_id); });
  const add = list.filter((t) => t.video_id && !on.has(t.video_id)), ids = new Set(add.map((t) => t.video_id)), others = (t) => !ids.has(t.video_id);
  const played = P.queue.splice(0, P.i).filter(others), later = P.queue.splice(1).filter(others);
  P.queue.unshift(...played);
  P.queue.push(...later);
  P.i = played.length;
  ids.forEach((id) => P.auto.delete(id));
  if (P.order) P.order = P.order.filter((id) => !ids.has(id));  // its old place is gone: with Shuffle off it stays where it was added
  P.queue.splice(picksFrom(P.i + 1), 0, ...add);
  renderQueue();
  return add.length;
}
// Queue editing. `to` is the final index after the move; P.i follows the track that is playing.
function moveInQueue(from, to) {
  if (from === to || from < 0 || to < 0 || from >= P.queue.length || to >= P.queue.length) return;
  if (jam.on) return jamDo(jam.move(from, to));
  const [t] = P.queue.splice(from, 1);
  P.auto.delete(t.video_id);
  P.queue.splice(to, 0, t);
  if (P.i === from) P.i = to;
  else if (from < P.i && to >= P.i) P.i--;
  else if (from > P.i && to <= P.i) P.i++;
  renderQueue();
}
function playAt(k) {
  newChoice();
  if (jam.on) return jamDo(jam.playAt(k));
  leaveCurrent();
  load(k);
}
function playNext(from) {
  if (from === P.i || from < 0 || from >= P.queue.length) return;
  const t = P.queue[from];
  P.auto.delete(t.video_id);  // also when it is next already and nothing moves
  moveInQueue(from, from < P.i ? P.i : P.i + 1);
  toast(`Playing next: ${t.title}`);
}
function removeFromQueue(k) {
  if (k < 0 || k >= P.queue.length) return;
  if (jam.on) return jamDo(jam.remove(k));
  if (k !== P.i) { P.queue.splice(k, 1); if (k < P.i) P.i--; renderQueue(); return; }
  const playing = !audio.paused;
  leaveCurrent();
  P.queue.splice(k, 1);
  if (k < P.queue.length) return load(k, playing);  // the next track takes this slot; keep playing if it was playing
  if (!P.queue.length) {
    P.i = -1;
    books.leave();
    audio.pause();
    audio.removeAttribute("src");
    audio.load();
    renderNow();
    reportNow();  // already paused: no "pause" event will say that nothing plays now
    return;
  }
  if (REPEAT === "all") return load(0, playing);  // looping: the first song follows the last
  load(k - 1, false);  // nothing after it: cue the last track, and let Autoplay continue if we were playing
  if (playing) topUp(true);
}
function load(i, autoplay = true) {
  if (i < 0 || i >= P.queue.length) return;
  P.playWhenFetched = false;
  // A new load replaces any pending resume of the song that stopped when the server went away.
  P.resumeAt = null;
  if (P.seekOnLoad) { audio.removeEventListener("loadedmetadata", P.seekOnLoad); P.seekOnLoad = null; }
  P.i = i;
  P.sentPlay = P.sentFinish = P.sentSkip = false;
  const t = current();
  books.leave();
  CHECK = null;
  if (isBook(t)) openBook(t.book); else audio.src = streamUrl(t.video_id);
  bookKeys(isBook(t));
  if (autoplay) {
    const upNext = P.queue.slice(i + 1, i + 3).map((x) => x.video_id).filter(Boolean);
    if (upNext.length) api("/api/prefetch", { method: "POST", body: { video_ids: upNext } }).catch(() => {});
    audio.play().catch((err) => {
      if (err.name === "AbortError") return;  // a newer load, or the sleep timer, stopped it: not a failure
      toast(plainError(err), true);
    });
  } else { P.quiet = true; setPlayIcon(false); reportNow(); }  // cued, not playing: no "playing" event will say so
  renderNow();
  if (autoplay && P.queue.length - 1 - P.i <= 2) topUp();
}
// Everything on screen that shows the song: the player bar, the phone's mini player, the full-screen player.
const UI = {
  tCur: $("#t-cur"), tDur: $("#t-dur"), seek: $("#seek"),
  fsTCur: $("#fs-t-cur"), fsTDur: $("#fs-t-dur"), fsSeek: $("#fs-seek"), miniProg: $("#mini-prog"),
};
slider($("#seek"), true);
slider($("#fs-seek"), true);
slider($("#volume"));
slider($("#fs-volume"));
for (const b of document.querySelectorAll("[data-toggle]")) b.append(playGlyph());
const LIKED = new Set();  // like state survives a reload: /api/likes is read at the start, after an import, and when the server is back
// video id -> liked or not, as changed on this page. It wins over every answer of the server, for one may be from before the
// press; a change made on another device after it shows here once the likes are read again (askLikes).
const PRESSED = new Map();
const isLiked = (t) => !!(t && (PRESSED.get(t.video_id) ?? (t.liked || LIKED.has(t.video_id))));
// A name that leads somewhere: the artist's page, the album's.
const linked = (href, text, cls = "") => (href ? h("a", { class: `quiet ${cls}`, href, text }) : h("span", { class: cls, text }));
const artistLink = (t) => linked(t.artist_id && `#/artist/${t.artist_id}`, artistsOf(t));
const albumLink = (t, cls) => linked(t.album && t.album_id && `#/album/${t.album_id}`, t.album || "", cls);
function setCover(img, t, s) {
  const src = cover(t, s);
  if (!src) { img.removeAttribute("src"); return; }
  if (img.getAttribute("src") !== src) img.src = src;
}
// The line under the title, and what the lock screen says: who a song is by, or a book's chapter, which changes while it plays.
function sayWho(t) {
  const book = isBook(t), by = !t ? "" : book ? bookLine(t) : artistsOf(t);
  $("#mini-artist").textContent = by;
  $("#np-artist").replaceChildren(...(book ? [linked(bookPage(t.book), by)] : t ? [artistLink(t)] : []));
  $("#fs-artist").replaceChildren(...(book ? [linked(bookPage(t.book), by)] : t ? [artistLink(t), ...(t.album ? [" · ", albumLink(t)] : [])] : []));
  if (!("mediaSession" in navigator)) return;
  // Several sizes: car displays, watches and the lock screen each pick the one that fits.
  navigator.mediaSession.metadata = t ? new MediaMetadata({
    title: t.title, artist: by, album: t.album || "",
    artwork: t.cover ? [96, 192, 256, 512].map((s) => ({ src: cover(t, s), sizes: `${s}x${s}`, type: "image/jpeg" })) : [],
  }) : null;
  if (!t) navigator.mediaSession.playbackState = "none";
}
function renderNow() {
  const t = current(), on = !!t, book = isBook(t);
  for (const id of ["#np-open", "#np-add", "#np-like"]) $(id).hidden = !on;
  document.body.classList.toggle("has-book", book);
  sayJumps(book);
  $("#mini").hidden = !on;
  document.body.classList.toggle("has-song", on);
  $("#np-title").textContent = $("#mini-title").textContent = on ? t.title : "";
  $("#fs-title").textContent = on ? t.title : "Nothing playing";
  sayWho(t);
  for (const id of ["#np-cover", "#mini-cover"]) setCover($(id), t, 120);
  if (fsOpen()) showFsSong();
  for (const id of ["#prev", "#next", "#shuffle", "#fs-prev", "#fs-next", "#fs-shuffle"]) $(id).disabled = !on;
  UI.seek.disabled = UI.fsSeek.disabled = !on;
  UI.seek.max = UI.fsSeek.max = book ? Math.max(1000, Math.round(books.length)) : 1000;  // a second a step, or a long book moves half a minute at a time
  document.querySelectorAll("#player [data-like], #mini [data-like], #fs [data-like]").forEach((b) => { b.dataset.like = on ? t.video_id || "" : ""; setHeart(b, isLiked(t)); });
  tint(t);
  document.title = on ? `${t.title} · tapedeck` : "tapedeck";
  updateProgressDisplay();
  markPlaying();
  renderQueue();
  if (R.what === "now") drawRight();
  if (wantsLyrics()) loadLyrics(t);
}
// The song's colour, for the light at the top of Home, the mini player and the lyrics cards.
function tint(t) {
  const set = (rgb) => { if (current() === t) document.documentElement.style.setProperty("--tint", rgb ? css(rgb) : ""); };
  if (t && t.cover) hueOf($("#np-cover"), t.cover, set); else set(null);
}
function setPlayIcon(playing, loading = false) {
  document.body.classList.toggle("playing", playing);
  for (const b of document.querySelectorAll("[data-toggle]")) {
    b.title = playing ? "Pause" : "Play";
    b.setAttribute("aria-label", b.title);
    b.classList.toggle("playing", playing);
    b.classList.toggle("loading", loading);
  }
  syncPlays();
}
// Play buttons that belong to a page or a card show Pause while what they stand for is playing: b.plays() says so.
function syncPlays() {
  for (const b of document.querySelectorAll("[data-plays]")) {
    const on = b.plays();
    b.classList.toggle("playing", on && !audio.paused);
    b.classList.toggle("here", on);
    b.setAttribute("aria-label", `${on && !audio.paused ? "Pause" : "Play"} ${b.dataset.plays}`);
  }
}
function next() {
  if (jam.on) return jamDo(jam.next());
  if (books.on) return skipBook(JUMP.next);
  if (P.stopAtEnd && REPEAT !== "all" && P.i + 1 >= P.queue.length && !audio.ended) return;  // Autoplay is off and nothing follows: this song plays on
  leaveCurrent();
  if (P.i + 1 < P.queue.length) load(P.i + 1);
  else if (REPEAT === "all" && P.queue.length) load(0);  // after the last song, the first
  else topUp(true);
}
function prev() {
  if (jam.on) return jamDo(jam.previous());
  if (books.on) return skipBook(JUMP.prev);
  handoff.detach();
  P.playWhenFetched = false;
  if (audio.currentTime > 4) { audio.currentTime = 0; return; }
  leaveCurrent();
  load(P.i === 0 && REPEAT === "all" ? P.queue.length - 1 : Math.max(0, P.i - 1));  // looping: before the first is the last
}
// Repeat: off, all (after the last song comes the first, with no Autoplay) or one (the same song again). Next and
// Previous still move. Saved on this device, like the volume.
const REPEAT_KEY = "tapedeck.repeat";
const REPEAT_MODES = ["off", "all", "one"];
const REPEAT_LABEL = { off: "Repeat: off", all: "Repeat: all songs", one: "Repeat: this song" };
let REPEAT = (() => { try { const v = localStorage.getItem(REPEAT_KEY); return REPEAT_MODES.includes(v) ? v : "off"; } catch (e) { return "off"; } })();
function renderRepeat() {
  for (const b of document.querySelectorAll("[data-repeat]")) {
    b.classList.toggle("on", REPEAT !== "off");
    b.title = REPEAT_LABEL[REPEAT];
    b.setAttribute("aria-label", REPEAT_LABEL[REPEAT]);
    b.replaceChildren(h("i", { class: `ph ph-${REPEAT === "one" ? "repeat-once" : "repeat"}` }));  // the regular set: the filled subset has no repeat glyphs
  }
}
function cycleRepeat() {
  if (jam.on) return toast("Repeat waits until the jam is over");
  REPEAT = REPEAT_MODES[(REPEAT_MODES.indexOf(REPEAT) + 1) % REPEAT_MODES.length];
  try { localStorage.setItem(REPEAT_KEY, REPEAT); } catch (e) { /* private mode */ }
  renderRepeat();
  renderQueue();  // its last line says what comes after
}
document.querySelectorAll("[data-repeat]").forEach((b) => b.addEventListener("click", cycleRepeat));
renderRepeat();
// Shuffle: the playing song stays and what comes after it is drawn in a random order (Autoplay's picks stay at the end);
// off puts the songs still to come back in the order they had. Saved on this device. As the Mac app's queue does it.
const SHUFFLE_KEY = "tapedeck.shuffle";
let SHUFFLE = (() => { try { return localStorage.getItem(SHUFFLE_KEY) === "1"; } catch (e) { return false; } })();
function mixFrom(from) {
  for (let i = picksFrom(from) - 1; i > from; i--) {
    const j = from + Math.floor(Math.random() * (i - from + 1));
    [P.queue[i], P.queue[j]] = [P.queue[j], P.queue[i]];
  }
}
function setShuffle(on) {
  SHUFFLE = on;
  try { localStorage.setItem(SHUFFLE_KEY, on ? "1" : "0"); } catch (e) { /* private mode */ }
  if (on) { P.order = P.queue.map((t) => t.video_id).filter((id) => !P.auto.has(id)); mixFrom(P.i + 1); }
  else if (P.order) {
    // A search through the list per comparison froze the page with thousands of songs. Reversed: a song that is in it twice has its first place.
    const at = new Map(P.order.map((id, k) => [id, k]).reverse()), place = (t) => at.get(t.video_id) ?? Infinity;
    const rest = P.queue.splice(P.i + 1);
    P.queue.push(...rest.sort((a, b) => (place(a) < place(b) ? -1 : place(a) > place(b) ? 1 : 0)));
    P.order = null;
  }
  renderShuffle();
  renderQueue();
}
function toggleShuffle() {
  if (jam.on) return toast("Shuffle waits until the jam is over");
  setShuffle(!SHUFFLE);
}
function renderShuffle() {
  for (const b of document.querySelectorAll("[data-shuffle]")) {
    b.classList.toggle("on", SHUFFLE);
    b.title = SHUFFLE ? "Shuffle: on" : "Shuffle: off";
    b.setAttribute("aria-label", b.title);
    b.setAttribute("aria-pressed", String(SHUFFLE));
  }
}
document.querySelectorAll("[data-shuffle]").forEach((b) => b.addEventListener("click", toggleShuffle));
renderShuffle();
function markPlaying() {
  const vid = current() && current().video_id;
  document.querySelectorAll("#view [data-vid]").forEach((el) => el.classList.toggle("playing-now", !!vid && el.dataset.vid === vid));
  markChapter();
  syncPlays();
  markFrom();
}
// Shortcuts and library rows light up while what they stand for is what plays.
function markFrom() {
  document.querySelectorAll("#tiles [data-from]").forEach((el) => el.classList.toggle("playing-now", !!P.from && !!current() && el.dataset.from === P.from));
  markLibrary();
}

// How long after a song ended a starting song still counts as the player moving on by itself (Autoplay's
// picks can take a few seconds to arrive).
const AUTO_ADVANCE_MS = 15000;
// Lock screen, Control Center and car displays show play or pause from this, not from the <audio> element.
function setPlaybackState(s) { if ("mediaSession" in navigator) navigator.mediaSession.playbackState = s; }
// P.quiet: nothing may start by itself, because the person or the sleep timer paused, or nothing was started yet.
// audio.paused can't tell: when a stream fails, Chrome pauses the song itself and Safari goes on calling it playing.
// The person or the sleep timer stops the sound here. A failed song can be paused already and gives no "pause" event then: so the jam is told too.
const stopHere = () => { P.quiet = true; audio.pause(); jam.pausedOutside(); };
audio.addEventListener("play", () => {
  P.quiet = false;
  setPlaybackState("playing");
  if (!SLEEP.at || Date.now() < SLEEP.at) return;
  // The timer ran out while nothing was playing. The next song starting on its own after one ended (now, or
  // when Autoplay's picks land): stop as the timer said. Anything else is someone choosing music (Play, a
  // song, Next), so the timer is over, at full volume.
  if (Date.now() - P.endedAt < AUTO_ADVANCE_MS) sleepNow();
  else endSleep();
});
audio.addEventListener("pause", () => { if (!audio.error) P.quiet = true; setPlaybackState("paused"); });
audio.addEventListener("loadstart", () => { if (current()) setPlayIcon(!audio.paused, true); });
audio.addEventListener("waiting", () => { if (current()) setPlayIcon(!audio.paused, true); });  // still playing: Pause stays
audio.addEventListener("error", () => setPlayIcon(!audio.paused, false));
audio.addEventListener("loadeddata", () => { if (audio.paused) setPlayIcon(false, false); });
audio.addEventListener("canplay", () => { if (!audio.paused) setPlayIcon(true, false); });
audio.addEventListener("playing", () => {
  P.endedAt = 0;
  setPlayIcon(true, false);
  syncPosition();
  if (!P.sentPlay) { P.sentPlay = true; P.heard = false; event(current(), "play"); }
  reportNow();
});
audio.addEventListener("pause", () => { if (!audio.error) jam.pausedOutside(); setPlayIcon(false, false); syncPosition(); reportNow(); });
// Where the player is and how long that is: in a song, or in a whole book however many files it has.
const spot = () => (books.on ? books.at : audio.currentTime || 0);
const whole = () => (books.on ? books.length : Number.isFinite(audio.duration) ? audio.duration : 0);
const seekTo = (s) => { if (books.on) books.seek(s); else if (audio.duration) audio.currentTime = s; };
function updateProgressDisplay() {
  const d = whole(), c = spot(), said = books.on ? clockTime : fmt;
  const on = P.i >= 0, at = on ? said(c) || "0:00" : "-:--", all = on ? said(d) || "0:00" : "-:--", v = d ? Math.round((c / d) * UI.seek.max) : 0;
  UI.tCur.textContent = at;
  UI.tDur.textContent = all;
  UI.miniProg.style.transform = `scaleX(${d ? Math.min(1, c / d) : 0})`;
  if (!seeking) {
    UI.seek.value = v;
    UI.seek.setAttribute("aria-valuetext", `${at} of ${all}`);
  }
  if (fsOpen()) {
    UI.fsTCur.textContent = on ? at : "";
    UI.fsTDur.textContent = on && d ? `-${said(Math.max(0, d - c)) || "0:00"}` : "";
    if (!seeking) UI.fsSeek.value = v;
  }
  if (wantsLyrics()) lyricLine(c);
  return { c, d };
}
audio.addEventListener("loadedmetadata", updateProgressDisplay);
audio.addEventListener("loadedmetadata", jam.align);
audio.addEventListener("durationchange", updateProgressDisplay);
audio.addEventListener("timeupdate", () => {
  const { c, d } = updateProgressDisplay();
  if (c >= 30) P.heard = true;  // still so after it is started over
  if (d && c / d >= 0.9 && P.sentPlay && !P.sentFinish) { P.sentFinish = true; event(current(), "finish"); }
  sleepTick();
});
audio.addEventListener("ended", () => {
  if (books.on) {  // its next file; or it is over, and what was queued after it plays
    if (books.ended()) return;
    if (SLEEP.endOfSong) endSleep(); else if (P.i + 1 < P.queue.length) { P.queue.splice(P.i, 1); return load(P.i); }  // done: Repeat and Previous don't start it over
    setPlayIcon(false);
    return setPlaybackState("paused");
  }
  if (P.sentPlay && !P.sentFinish) event(current(), "finish");
  P.sentPlay = P.sentFinish = P.sentSkip = false;  // played again, by Repeat or by Play, it is a new listen
  if (SLEEP.endOfSong) { handoff.detach(); jam.hold(); endSleep(); setPlayIcon(false); setPlaybackState("paused"); return; }
  if (jam.on) return jamDo(jam.ended());
  if (handoff.following) return;
  P.endedAt = Date.now();  // the next play is the player moving on by itself (see the "play" listener)
  if (REPEAT === "one") {
    audio.currentTime = 0;
    audio.play().catch(() => {});
    return;
  }
  const was = P.i;
  next();
  P.movedOn += P.i - was;  // by itself: a book on its way is still what was chosen last (playBook)
});
// A stream that stops can mean YouTube refused it or that the server itself went away (its Mac went to sleep).
// Ask the server first; when it doesn't answer, show the banner and pick the song up where it stopped once it does.
async function streamTrouble(isError) {
  const t = current();
  if (!t) return;
  const at = spot();
  const up = await reachable();
  // Another song started, or the person signed out, while we asked: this answer is about the old state.
  if (current() !== t || !TOKEN) return;
  if (up) {
    if (P.resumeAt) return setOffline(false);  // it was away before: that is what stopped the song
    if (!isError) return;
    toast(isBook(t) ? `${t.title} didn't play. Audiobookshelf didn't send it, or this browser can't play that kind of file.` : `Stream failed for ${t.title}. The server couldn't fetch it from YouTube.`, true);
    if (audio.error) audio.pause();  // Safari still calls a failed song playing: every button must offer Play
    return;
  }
  P.resumeAt = { vid: t.video_id, at };
  setOffline(true);
}
audio.addEventListener("error", () => streamTrouble(true));
audio.addEventListener("stalled", () => streamTrouble(false));  // also while paused: Safari says it once, and then waits for that connection for ever
// It played on until the server was back, and only now has nothing left. (While the server is away, the health check looks after it.)
audio.addEventListener("waiting", () => { if (P.resumeAt && !healthTimer) streamTrouble(false); });
let seeking = false;
for (const id of ["#seek", "#fs-seek"]) {
  $(id).addEventListener("input", (e) => {
    handoff.detach();
    seeking = true;
    if (whole()) (id === "#seek" ? UI.tCur : UI.fsTCur).textContent = (books.on ? clockTime : fmt)((e.target.value / e.target.max) * whole()) || "0:00";  // where it would land
  });
  $(id).addEventListener("change", (e) => {
    const to = (e.target.value / e.target.max) * whole();
    seeking = false;
    if (!whole()) return;  // its length isn't known yet, so there is no place to go to
    if (jam.on) { if (to >= 0) jamDo(jam.seek(to)); } else seekTo(to);
  });
}
// Someone pressed Play (button, key, lock screen): never "the player moving on" for the sleep timer.
// Pause also cancels a song Autoplay was about to start (Next at the end of the queue, picks still on the way).
const togglePlay = () => { if (jam.on) { if (!audio.paused) P.quiet = true; return jamDo(jam.toggle()); } handoff.detach(); if (!audio.paused) { P.playWhenFetched = false; P.quiet = true; return audio.pause(); } if (P.i < 0) return; P.endedAt = 0; if (audio.error) return playAgain(audio.currentTime); if (books.on) catchUp(); return audio.play().catch((err) => { if (err.name !== "AbortError") toast(plainError(err), true); }); };
document.querySelectorAll("[data-toggle]").forEach((b) => b.addEventListener("click", togglePlay));
for (const id of ["#next", "#fs-next"]) $(id).addEventListener("click", next);
for (const id of ["#prev", "#fs-prev"]) $(id).addEventListener("click", prev);
// One volume: both sliders drive audio.volume, and both follow it.
for (const id of ["#volume", "#fs-volume"]) $(id).addEventListener("input", (e) => { audio.muted = false; audio.volume = e.target.value / 100; });
function showVolume() {
  const v = audio.muted ? 0 : audio.volume;
  for (const id of ["#volume", "#fs-volume"]) $(id).value = Math.round(v * 100);
  for (const b of document.querySelectorAll("[data-mute]")) {
    b.firstElementChild.className = `ph ph-speaker-${!v ? "x" : v < 0.5 ? "low" : "high"}`;
    b.title = v ? "Mute" : "Unmute";
    b.setAttribute("aria-label", b.title);
  }
}
audio.addEventListener("volumechange", showVolume);
// Mute, and back to where it was; at zero there is nothing to go back to, so it comes back at half.
document.querySelectorAll("[data-mute]").forEach((b) => b.addEventListener("click", () => {
  if (audio.muted || audio.volume) { audio.muted = !audio.muted; return; }
  audio.volume = 0.5;
}));
// The last volume you set on this device; the first time, half (as the Mac app does), never full blast.
const VOLUME_KEY = "tapedeck.volume";
// Sliders are set here too: a saved 100% equals the element's own default, so no volumechange would fire to move them.
function initVolume(saved, el, sliders) {
  const v = parseFloat(saved);
  el.volume = v >= 0 && v <= 1 ? v : 0.5;
  for (const s of sliders) s.value = Math.round(el.volume * 100);
}
initVolume((() => { try { return localStorage.getItem(VOLUME_KEY); } catch (e) { return null; } })(), audio, [$("#volume"), $("#fs-volume")]);
showVolume();
// Not while the sleep timer fades it: closing the page mid-fade would bring the next visit back near silent.
audio.addEventListener("volumechange", () => { if (SLEEP.from != null) return; try { localStorage.setItem(VOLUME_KEY, String(audio.volume)); } catch (e) { /* private mode */ } });
for (const el of document.querySelectorAll("[data-speed]")) el.addEventListener("click", (e) => { e.stopPropagation(); openSpeedMenu(e.currentTarget); });
drawSpeed();
for (const id of ["#sleep-btn", "#fs-sleep"]) $(id).addEventListener("click", (e) => { e.stopPropagation(); openSleepMenu(e.currentTarget); });
// iOS ignores audio.volume, so the full-screen volume slider would do nothing there. CSS hides it under html.ios.
if (/iPad|iPhone|iPod/.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1)) document.documentElement.classList.add("ios");
// Lock screen position bar. setPositionState throws on a non-finite duration, so guard it.
function syncPosition() {
  if (!("mediaSession" in navigator) || !navigator.mediaSession.setPositionState) return;
  const d = whole();
  if (d <= 0) return;
  try { navigator.mediaSession.setPositionState({ duration: d, position: Math.min(Math.max(spot(), 0), d), playbackRate: audio.playbackRate || 1 }); } catch (e) { /* ignore */ }
}
audio.addEventListener("durationchange", syncPosition);
audio.addEventListener("ratechange", syncPosition);
audio.addEventListener("seeked", syncPosition);
audio.addEventListener("seeked", reportNow);
// iOS 16.4+: mark our audio as media playback, so it is treated like a music app's when the screen locks.
if (navigator.audioSession) { try { navigator.audioSession.type = "playback"; } catch (e) { /* unsupported */ } }
if ("mediaSession" in navigator) {
  const ms = navigator.mediaSession, set = (n, f) => { try { ms.setActionHandler(n, f); } catch (e) { /* unsupported action */ } };
  set("nexttrack", next);
  set("previoustrack", prev);
  set("play", () => { if (audio.paused) togglePlay(); });
  // Also when the song already ended and Autoplay's pick is still on its way: Pause means nothing starts. In a jam only
  // this device stops: the others play on, and Play joins them again.
  set("pause", () => { if (!jam.on) { handoff.detach(); P.playWhenFetched = false; } stopHere(); });
  set("seekto", (d) => { if (jam.on) { if (d && Number.isFinite(d.seekTime)) jamDo(jam.seek(d.seekTime)); return; } handoff.detach(); if (d && Number.isFinite(d.seekTime)) { seekTo(d.seekTime); syncPosition(); } });
  // Headphones and car stereos send "stop". No seekbackward/seekforward: on iPhone they replace next/previous.
  set("stop", () => { stopHere(); if (jam.on || books.on) return; handoff.detach(); P.playWhenFetched = false; audio.currentTime = 0; syncPosition(); });
}
// Space plays or pauses, except on a button reached with the keyboard (Tab): there Space presses that button.
// A button only clicked with the mouse is not :focus-visible, so Space still plays or pauses after a click. Asked when the
// focus comes to it: once a key goes down, Chrome says yes for a clicked one too. An element that is still the active one
// when it loses the focus gets it back: only the window lost it. A button that Escape gives the focus back to counts as reached
// with the keyboard in Chrome, which then shows its ring.
let focused = null, tabbed = false;
document.addEventListener("focusin", (e) => { if (e.target !== focused) tabbed = e.target.matches(":focus-visible"); focused = e.target; });
document.addEventListener("focusout", (e) => { if (e.target !== document.activeElement) focused = null; });
document.addEventListener("pointerdown", () => { tabbed = false; }, true);
const inField = () => /INPUT|SELECT|TEXTAREA/.test(document.activeElement.tagName) && document.activeElement.type !== "range";
function shortcutKey(e) {
  const el = document.activeElement;
  if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k") { if (slashToSearch()) e.preventDefault(); return; }
  if (inField() || e.metaKey || e.ctrlKey || e.altKey) return;
  if (e.code === "Space") {
    if ((el.tagName === "BUTTON" || el.tagName === "SUMMARY") && tabbed) return;
    e.preventDefault();
    if (!e.repeat) $("#toggle").click();  // held down, it is still one press
  }
  else if (e.key === "/" && slashToSearch()) e.preventDefault();
}
document.addEventListener("keydown", shortcutKey);
// "/" (and Cmd or Ctrl + K) goes to the search field. Signed out there is none.
function slashToSearch() {
  if (!TOKEN || HELD.length) return false;  // nor under the full-screen player, a story or a sheet
  focusSearch();
  return true;
}
// The keyboard shortcuts, said once: on the first song this browser plays (not on a phone, which has no keys).
const TIPS_KEY = "tapedeck.shortcuts-shown";
audio.addEventListener("playing", () => {
  try {
    if (PHONE() || localStorage.getItem(TIPS_KEY)) return;
    localStorage.setItem(TIPS_KEY, "1");
  } catch (e) { return; }
  toast("Tip: Space plays or pauses, and / jumps to Search.");
});

// ---------- right panel: Queue, Now playing, or Friends and jams ----------
const right = $("#right"), R = { what: null };
const RIGHT = { queue: () => "Queue", now: () => P.from || "Now playing", friends: () => "Friends" };
function openRight(what) {
  if (PHONE()) { if (what === "friends") location.hash = "#/friends"; else openFs(what === "queue" ? "queue" : null); return; }
  const was = R.what;
  R.what = what;
  right.hidden = false;
  $("#app").classList.add("with-right");
  drawRight();
  if (what === "now") loadLyrics(current(), true);
  $("#right-b").scrollTop = 0;
  showChapter($("#right-b"));
  if (!was && !calm.matches) right.animate([{ opacity: 0, transform: "translateX(16px)" }, { opacity: 1, transform: "none" }], { duration: 200, easing: OUT });
  markRight();
}
function closeRight() {
  if (right.hidden) return;
  R.what = null;
  right.hidden = true;
  $("#app").classList.remove("with-right");
  markRight();
}
const toggleRight = (what) => (R.what === what ? closeRight() : openRight(what));
function markRight() {
  $("#queue-btn").classList.toggle("on", R.what === "queue");
  $("#friends-btn").classList.toggle("on", R.what === "friends" || jam.on || SOCIAL.invites.length > 0);
}
function drawRight() {
  if (right.hidden) return;
  $("#right-t").textContent = RIGHT[R.what]();
  const b = $("#right-b");
  if (R.what === "queue") drawQueue(b);
  else b.replaceChildren(...(R.what === "now" ? nowPanel() : friendsPanel()));
}
const RIGHT_BUTTON = { queue: "#queue-btn", now: "#np-open", friends: "#friends-btn" };
$("#queue-btn").addEventListener("click", () => toggleRight("queue"));
$("#np-open").addEventListener("click", () => toggleRight("now"));
$("#friends-btn").addEventListener("click", () => toggleRight("friends"));
$("#right-close").addEventListener("click", () => { const from = RIGHT_BUTTON[R.what]; closeRight(); $(from).focus(); });
function nowPanel() {
  const t = current();
  if (!t) return [h("p", { class: "muted pad", text: "Play something and it shows here." })];
  if (isBook(t)) return [h("div", { class: "now-art", oncontextmenu: onRight((a) => openMenu(a, t)) }, art(t, 640, "", true)), h("div", { class: "now-meta" }, h("div", { class: "two" }, h("b", { text: t.title }), h("span", {}, linked(bookPage(t.book), artistsOf(t))))), ...bookChapters(t)];
  const up = P.queue[P.i + 1], line = lyricNow();
  return [
    h("div", { class: "now-art", oncontextmenu: onRight((a) => openMenu(a, t)) }, art(t, 640, "", true)),
    h("div", { class: "now-meta" }, h("div", { class: "two" }, h("b", { text: t.title }), h("span", {}, artistLink(t))), addButton(t), heart(t)),
    line ? h("button", { type: "button", class: "lyric-card", onclick: () => openFs("lyrics") }, h("b", { text: "Lyrics" }), h("span", { text: line })) : null,
    up ? h("section", { class: "now-next" }, h("div", { class: "q-h" }, h("b", { text: "Next in queue" }), h("button", { type: "button", class: "more-link", onclick: () => openRight("queue") }, "Open queue")),
      h("ol", { class: "q-list" }, queueRow(up, P.i + 1, null, P.i + 1))) : null,
  ].filter(Boolean);
}

// ---------- queue ----------
// Shown in the right panel and in the full-screen player's "Up next"; both redraw when it changes.
function renderQueue() {
  if (R.what === "queue") drawQueue($("#right-b"));
  if (R.what === "now") drawRight();
  if (fsOpen()) drawQueue($("#fs-next-up"));
}
function queueParts() {
  const t = current(), base = P.i + 1, rest = P.queue.slice(base), list = h("ol", { class: "q-list" });
  list.append(...rest.map((x, j) => queueRow(x, base + j, list, base)));
  const then = REPEAT === "all" && !jam.on ? "Then back to the first song." : P.stopAtEnd && !jam.on ? "Then the music stops. Autoplay is off in Settings." : "Then Autoplay keeps going with songs like these.";
  return [jamLine(),
    ...(t ? [h("div", { class: "q-h" }, h("b", { text: "Now playing" })), h("div", { class: "q-row now", "data-vid": t.video_id, oncontextmenu: onRight((a) => openMenu(a, t)) }, art(t, 96, "", true), h("button", { type: "button", class: "two", "aria-label": `Play or pause ${t.title}`, onclick: togglePlay }, h("b", { class: "ttl", text: t.title }), h("span", { class: "sub", text: artistsOf(t) })), bars())]
      : [h("p", { class: "muted pad", text: "Nothing queued. Play a song, or use Play next or Add to queue from a song's menu." })]),
    ...(isBook(t) ? bookChapters(t) : []),
    ...(rest.length ? [h("div", { class: "q-h" }, h("b", { text: P.from && !jam.on ? `Next from: ${P.from}` : "Next up" }), jam.on ? null : h("button", { type: "button", class: "more-link", onclick: clearQueue }, "Clear"))] : []),
    list, t && !isBook(t) ? h("p", { class: "q-then", text: then }) : null].filter(Boolean);
}
// The redraw replaces the button that was pressed (Remove): focus moves to the same button on the row now in its place
// (or the row above), so the keyboard never drops back to the top of the page.
function drawQueue(host) {
  if (host.querySelector(".dragging")) return;  // a row taken out of the page while it is held would never land: dragRow draws after the drop
  const was = host.contains(document.activeElement) && document.activeElement.closest("li") ? document.activeElement : null;
  const at = was ? [...was.closest("ol").children].indexOf(was.closest("li")) : -1;
  host.replaceChildren(...queueParts());
  if (at < 0) return;
  const rows = host.querySelector("ol").children, row = rows[Math.min(at, rows.length - 1)];
  if (!row) return $(host.id === "right-b" ? "#right-close" : "#fs-close").focus();
  ([...row.querySelectorAll("button")].find((b) => b.title === was.title) || row.querySelector("button")).focus();
}
function queueRow(t, k, list, base) {
  const grip = list && h("button", { type: "button", class: "ico small q-grip", title: "Drag to reorder (or Up and Down arrow keys)", "aria-label": `Reorder ${t.title}` }, icon("dots-six-vertical"));
  if (grip) {
    grip.addEventListener("pointerdown", (e) => dragRow(e, grip, k, list, base));
    grip.addEventListener("keydown", (e) => {
      const to = e.key === "ArrowUp" ? k - 1 : e.key === "ArrowDown" ? k + 1 : null;
      if (to == null || to < base) return;
      e.preventDefault();
      const host = grip.closest(".right-b, .fs-next-up");
      moveInQueue(k, to);
      const g = host && host.querySelectorAll(".q-grip")[Math.min(to, P.queue.length - 1) - base];
      if (g) g.focus();
    });
  }
  return h("li", { class: "q-row", "data-k": k, oncontextmenu: onRight((a) => openMenu(a, t)) },
    art(t, 96, "", coverLoaded.has(cover(t, 96))),  // the list is drawn anew at every change: a cover it had doesn't blink
    h("button", { type: "button", class: "two", title: "Play this song", "aria-label": `Play ${t.title}`, onclick: () => playAt(k) }, h("b", { class: "ttl", text: t.title }), h("span", { class: "sub", text: artistsOf(t) })),
    addedBy(k),
    !jam.on && pickedForYou(t) ? noButton(t) : null,
    h("button", { type: "button", class: "ico small q-x", title: "Remove from queue", "aria-label": `Remove ${t.title}`, onclick: () => removeFromQueue(k) }, icon("x")), grip);
}
function clearQueue() {
  const gone = P.queue.splice(P.i + 1), list = P.queue;
  renderQueue();
  toast("Queue cleared", false, { label: "Undo", fn: () => { if (P.queue === list) { P.queue.push(...gone); renderQueue(); } } });
}
// Drag with pointer events (works for mouse and touch); the row follows the pointer, the rest slide aside.
// list holds one row per queue slot starting at queue index `base` (the lists show only what is up next).
function dragRow(e, grip, qk, list, base = 0) {
  if (e.button) return;
  e.preventDefault();
  const k = qk - base, t = P.queue[qk];
  const rows = [...list.children], rects = rows.map((r) => r.getBoundingClientRect());
  const row = rows[k], startY = e.clientY, ht = rects[k].height;
  let to = k;
  grip.setPointerCapture(e.pointerId);
  row.classList.add("dragging");
  const move = (ev) => {
    const dy = ev.clientY - startY, centre = rects[k].top + ht / 2 + dy;
    row.style.transform = `translateY(${dy}px)`;
    to = rects.filter((r, j) => j !== k && r.top + r.height / 2 < centre).length;
    rows.forEach((r, j) => {
      if (j === k) return;
      r.style.transform = k < to && j > k && j <= to ? `translateY(${-ht}px)` : k > to && j >= to && j < k ? `translateY(${ht}px)` : "";
    });
  };
  const done = (ev) => {
    grip.removeEventListener("pointermove", move);
    grip.removeEventListener("pointerup", done);
    grip.removeEventListener("pointercancel", done);
    rows.forEach((r) => (r.style.transform = ""));
    row.classList.remove("dragging");
    // The queue may have changed under the held row: only the same song, still to come, moves, and never above the one that plays.
    const now = P.queue[qk];
    if (ev.type === "pointerup" && qk > P.i && now && now.video_id === t.video_id) moveInQueue(qk, Math.max(to + base, P.i + 1));
    renderQueue();  // what waited for the drop
  };
  grip.addEventListener("pointermove", move);
  grip.addEventListener("pointerup", done);
  grip.addEventListener("pointercancel", done);
}

// ---------- full-screen player ----------
// After Apple Music: cover, transport and volume on the left, lyrics that follow the song (or what is up next) on the
// right, on the cover's own colours, blurred. On a phone the left side is the page, as in Spotify, and the lyrics and the
// queue come up over it with the transport left in place (.side-open).
const fs = $("#fs"), FS = { tab: "lyrics" };
let fsReturn = null;
const fsOpen = () => !fs.hidden;
const fsTabs = tabs([["lyrics", "Lyrics"], ["queue", "Up next"]], "lyrics", (id) => fsTab(id), { look: "seg", key: "fs", label: "Beside the player" });
$("#fs-tabs").append(fsTabs);
// tab: "lyrics" or "queue" opens on it; without one, a phone starts on the player itself.
function openFs(tab = null) {
  if (P.i < 0) return;
  closeMenu();
  if (fs.closing) { fs.getAnimations().forEach((a) => a.cancel()); fs.closing = false; fs.hidden = true; fs.style.transform = ""; }  // pressed again while it goes away
  if (tab) FS.tab = tab;
  fs.classList.toggle("side-open", !!tab);
  if (fsOpen()) { fsTab(FS.tab); return; }
  fsReturn = document.activeElement;
  fs.hidden = false;
  hold(fs);
  if (!calm.matches) fs.animate(PHONE() ? [{ transform: "translateY(100%)" }, { transform: "none" }] : [{ opacity: 0, transform: "translateY(12px)" }, { opacity: 1, transform: "none" }], { duration: PHONE() ? 320 : 180, easing: SHEET });
  showFsSong();
  updateProgressDisplay();
  fsTab(FS.tab);
  drawQueue($("#fs-next-up"));
  showChapter($("#fs-next-up"));
  loadLyrics(current(), true);
  focusIn(fs, $("#fs-close"));
}
function closeFs(from = 0) {
  if (!fsOpen() || fs.closing) return;
  const done = () => { fs.closing = false; fs.hidden = true; fs.style.transform = ""; fs.classList.remove("side-open"); };
  release(fs);
  if (fsReturn && fsReturn.isConnected && fsReturn.offsetParent) fsReturn.focus();
  fsReturn = null;
  if (calm.matches || !TOKEN) return done();
  fs.closing = true;
  fs.animate(PHONE() ? [{ transform: `translateY(${typeof from === "number" ? from : 0}px)` }, { transform: "translateY(100%)" }] : [{ opacity: 1 }, { opacity: 0, transform: "translateY(12px)" }], { duration: PHONE() ? 220 : 140, easing: PHONE() ? SHEET : "ease-in", fill: "forwards" }).onfinish = (e) => { e.target.cancel(); done(); };
}
function showFsSong() {
  const t = current();
  setCover($("#fs-cover"), t, 800);
  if (fsTabs.dataset.book !== String(isBook(t))) { fsTabs.dataset.book = isBook(t); fsTab(FS.tab); }
  $("#fs-from").textContent = jam.on ? jam.state.name : isBook(t) ? kindOf(t.book) : P.from ? `Playing from ${P.from}` : "Now playing";
  const g = $("#fs-bg").getContext("2d"), small = $("#np-cover");
  const paint = () => { if (current() !== t) return; g.clearRect(0, 0, 20, 20); if (small.naturalWidth) { g.drawImage(small, 0, 0, 20, 20); veil(g); } };
  if (!t || !t.cover) g.clearRect(0, 0, 20, 20);
  else if (small.complete && small.naturalWidth) paint();
  else small.addEventListener("load", paint, { once: true });
}
// White words need a darker veil over a bright cover than over a dark one.
function veil(g) {
  const d = g.getImageData(0, 0, 20, 20).data;
  let sum = 0;
  for (let k = 0; k < d.length; k += 4) sum += 0.2126 * d[k] + 0.7152 * d[k + 1] + 0.0722 * d[k + 2];
  fs.style.setProperty("--veil", clamp(0.42 + (sum / 102000 - 0.35) * 0.62, 0.42, 0.74).toFixed(3));
}
function fsTab(tab) {
  FS.tab = tab;
  if (isBook(current())) tab = "queue";  // a book has chapters and no lyrics
  fsTabs.select(tab);
  fs.classList.toggle("tab-queue", tab === "queue");
  fs.classList.toggle("tab-lyrics", tab === "lyrics");
  if (tab === "lyrics") centreLyric(true); else showChapter($("#fs-next-up"));
}
$("#expand").addEventListener("click", () => openFs());
$("#lyrics-btn").addEventListener("click", () => openFs("lyrics"));
$("#mini-open").addEventListener("click", (e) => { if (!(performance.now() - e.currentTarget.swiped < 400)) openFs(); });
$("#fs-queue").addEventListener("click", () => openFs("queue"));
$("#fs-card").addEventListener("click", () => openFs("lyrics"));
$("#fs-friends").addEventListener("click", () => { closeFs(); location.hash = "#/friends"; });
$("#fs-close").addEventListener("click", () => fsBack());
$("#fs-artist").addEventListener("click", (e) => { if (e.target.closest("a")) closeFs(); });
for (const sel of [".np", ".fs-art", ".fs-meta", "#mini"]) $(sel).addEventListener("contextmenu", (e) => { if (current()) onRight((a) => openMenu(a, current()))(e); });
$("#fs-more").addEventListener("click", (e) => { e.stopPropagation(); const t = current(); if (t) openMenu(e.currentTarget, t); });
// The phone's way back from the lyrics or the queue is the player itself; then the player closes.
function fsBack() {
  if (PHONE() && fs.classList.contains("side-open")) { fs.classList.remove("side-open"); return; }
  closeFs();
}
swipeDown($("#fs-top"), fs, closeFs);
swipeDown($(".fs-art"), fs, closeFs);
// Mini player: swipe it left or right for the next or the previous song.
$("#mini").addEventListener("pointerdown", (e) => {
  const x0 = e.clientX, open = $("#mini-open");
  const move = (ev) => { const dx = ev.clientX - x0; if (Math.abs(dx) > 8) open.style.transform = `translateX(${dx * 0.6}px)`; };
  const up = (ev) => {
    window.removeEventListener("pointermove", move);
    for (const k of ["pointerup", "pointercancel"]) window.removeEventListener(k, up);
    const dx = ev.clientX - x0;
    if (open.style.transform && !calm.matches) open.animate([{ transform: open.style.transform }, { transform: "none" }], { duration: 200, easing: OUT });
    open.style.transform = "";
    if (ev.type !== "pointerup" || Math.abs(dx) < 60) return;
    open.swiped = performance.now();  // the click that ends this swipe opens nothing
    if (dx < 0) next(); else prev();
  };
  window.addEventListener("pointermove", move);
  for (const k of ["pointerup", "pointercancel"]) window.addEventListener(k, up);
});

// Escape closes the top layer only: a dialog, an open menu, the story, the full-screen player, then the right panel.
// Focus goes back to the button that opened it.
function onEscape() {
  if (closeSheet()) return;
  if (!$("#menu").hidden) return closeMenu(true);
  if (window.closeStory && closeStory()) return;
  if (fsOpen()) return fsBack();
  if (!right.hidden) { const from = RIGHT_BUTTON[R.what]; closeRight(); $(from).focus(); }
}
document.addEventListener("keydown", (e) => { if (e.key === "Escape") onEscape(); });

// Swipe down on `zone`: the sheet follows the finger; past 120 px or faster than 0.5 px/ms it closes, otherwise it springs
// back. Buttons inside the zone keep their taps.
function swipeDown(zone, sheet, close) {
  zone.addEventListener("pointerdown", (e) => {
    if (!PHONE() || e.button || e.target.closest("button")) return;
    const y0 = e.clientY;
    let dy = 0, lastY = y0, lastT = e.timeStamp, speed = 0;
    zone.setPointerCapture(e.pointerId);
    const move = (ev) => {
      dy = Math.max(0, ev.clientY - y0);
      if (ev.timeStamp > lastT) speed = (ev.clientY - lastY) / (ev.timeStamp - lastT);
      lastY = ev.clientY;
      lastT = ev.timeStamp;
      sheet.style.transform = `translateY(${dy}px)`;
    };
    const up = (ev) => {
      zone.removeEventListener("pointermove", move);
      for (const k of ["pointerup", "pointercancel"]) zone.removeEventListener(k, up);
      if (ev.type === "pointerup" && (dy > 120 || (dy > 24 && speed > 0.5))) return close(dy);
      sheet.style.transform = "";
      if (dy && !calm.matches) sheet.animate([{ transform: `translateY(${dy}px)` }, { transform: "none" }], { duration: 200, easing: OUT });
    };
    zone.addEventListener("pointermove", move);
    for (const k of ["pointerup", "pointercancel"]) zone.addEventListener(k, up);
  });
}

// ---------- lyrics ----------
// GET /api/lyrics/{id}. Synced: the sung line is lit and sits a third of the way down, scrolled there on a 90/18 spring; a
// press jumps the song to a line. Scrolling by hand looks around freely for 3.5 s, then it goes back to the song.
const LY = { vid: null, data: null, k: -1, look: 0, timer: null };  // data: null while loading, false when there are none
const lyrBox = $("#fs-lyrics"), lyrY = new Spring(0, 90, 18);
const wantsLyrics = () => fsOpen() || R.what === "now";
// again: the player or the right panel was just opened. "None" can also mean that nobody answered, so then the song is asked about once more.
async function loadLyrics(t, again = false) {
  if (isBook(t)) { if (LY.vid !== t.id) { Object.assign(LY, { vid: t.id, data: false, k: -1, look: 0 }); drawLyrics(); } return; }
  if (!t || (LY.vid === t.video_id && !(again && LY.data === false))) return;
  if (LY.vid !== t.video_id) {
    Object.assign(LY, { vid: t.video_id, data: null, k: -1, look: 0 });
    drawLyrics();
  }
  let data = false;
  try {
    const d = await api(`/api/lyrics/${encodeURIComponent(t.video_id)}`);
    const lines = (d.lines || []).map((l) => ({ ...l, text: (l.text || "").trim() }));
    while (lines.length && !lines[lines.length - 1].text) lines.pop();
    const kept = lines.filter((l, i) => l.text || (d.synced && i && lines[i - 1].text));  // a gap in the song is one row of dots
    if (kept.some((l) => l.text)) data = { ...d, lines: kept };
  } catch (err) { /* none for this song */ }
  if (LY.vid !== t.video_id) return;
  LY.data = data;
  drawLyrics();
}
function drawLyrics() {
  const d = LY.data;
  fs.classList.toggle("no-lyrics", d === false);
  lyrBox.classList.toggle("plain", !!d && !d.synced);
  lyrBox.replaceChildren(...(d ? [...d.lines.map((l) => (d.synced && l.t != null
    ? h("button", { type: "button", class: "ly", text: l.text || "• • •", onclick: () => jumpTo(l.t) }) : h("p", { class: "ly", text: l.text }))),
  h("p", { class: "ly-src", text: `Lyrics from ${/^lrclib$/i.test(d.source) ? "LRCLIB" : d.source}` })] : d === false ? [h("p", { class: "ly-none", text: "No lyrics for this song." })] : []));
  LY.k = -2;
  lyricLine(audio.currentTime || 0);
  centreLyric(true);
  if (R.what === "now") drawRight();
}
function jumpTo(s) {
  handoff.detach();
  if (jam.on) jamDo(jam.seek(s)); else if (audio.duration) audio.currentTime = s;
  LY.look = 0;
  lyricLine(s);
}
// The words being sung, for the small lyrics cards.
function lyricNow() {
  const d = LY.data;
  if (!d) return "";
  return d.synced ? d.lines.slice(Math.max(LY.k, 0)).filter((l) => l.text).slice(0, 2).map((l) => l.text).join("\n") : d.lines.filter((l) => l.text).slice(0, 2).map((l) => l.text).join("\n");
}
function lyricLine(c) {
  const d = LY.data;
  const card = () => { const words = lyricNow(); $("#fs-card").hidden = !words; $("#fs-card-b").textContent = words; };
  clearTimeout(LY.timer);
  if (!d || !d.synced) return card();
  let k = -1;
  d.lines.forEach((l, j) => { if (l.t != null && l.t <= c + 0.02) k = j; });
  const soon = d.lines[k + 1];
  // Between two "timeupdate"s (4 a second) the next line would light late: light it on its own time.
  if (soon && soon.t != null && !audio.paused) LY.timer = setTimeout(() => lyricLine(audio.currentTime || 0), clamp((soon.t - c) * 1000 / (audio.playbackRate || 1), 16, 60000));
  if (k === LY.k) return;
  LY.k = k;
  [...lyrBox.children].forEach((p, j) => p.classList.toggle("on", j === k));
  card();
  const small = $("#right .lyric-card span");
  if (small) small.textContent = lyricNow();
  centreLyric();
}
function centreLyric(now = false) {
  const on = lyrBox.children[Math.max(LY.k, 0)];
  if (!on || !lyrBox.clientHeight || !LY.data || !LY.data.synced || performance.now() < LY.look) return;
  lyrY.to = clamp(on.offsetTop + on.offsetHeight / 2 - lyrBox.clientHeight * 0.32, 0, lyrBox.scrollHeight);
  if (now) { lyrY.snap(lyrY.to); lyrBox.scrollTop = lyrY.x; return; }
  if (!moving.has(scrollLyric)) { lyrY.x = lyrBox.scrollTop; lyrY.v = 0; }
  move(scrollLyric);
}
const scrollLyric = (dt) => { const on = lyrY.step(dt, 0.1); lyrBox.scrollTop = lyrY.x; return on; };
for (const ev of ["wheel", "touchmove"]) lyrBox.addEventListener(ev, () => { moving.delete(scrollLyric); LY.look = performance.now() + 3500; clearTimeout(LY.back); LY.back = setTimeout(() => centreLyric(), 3550); }, { passive: true });

function toggleLike(t, b = null) {
  if (!t || !t.video_id) return;
  const on = !isLiked(t), known = PRESSED.has(t.video_id);
  showLiked(t, on, b);
  // An unliked row leaves Liked Songs 120 ms later.
  if (location.hash === "#/library/likes" && !on) takeOffPage((x) => x.video_id === t.video_id);
  toast(on ? "Added to Liked Songs" : "Removed from Liked Songs", false, { label: "Undo", fn: async () => { await toggleLike(t); if (location.hash === "#/library/likes") route(); } });
  return saveLike(t, on, known);
}
// Presses on one song are sent one after the other, so the last one is what the server keeps. When that one can't be saved,
// the heart goes back to what the server has.
// video id -> { has: liked on the server, known: a press saved it so, not just what the heart showed, last: the newest press }, while a press is on its way
const SAVING = new Map();
const DISLIKING = new Set();  // video ids whose "Don't recommend this" is on its way: it takes the like off too
function saveLike(t, on, known) {
  const asked = TOKEN, id = t.video_id, s = SAVING.get(id) || { has: !on, known, last: Promise.resolve() };
  SAVING.set(id, s);
  const mine = s.last.then(async () => {
    try {
      if (TOKEN !== asked) return;
      await api("/api/events", { method: "POST", body: { track: t, event: on ? "like" : "unlike" } });
      s.has = on;
      s.known = true;
    } catch (err) {
      if (s.last !== mine || TOKEN !== asked) return;
      showLiked(t, s.has);
      if (!s.known) PRESSED.delete(id);  // the heart may have been wrong: the server's next answer says
      if (!on && location.hash === "#/library/likes") { NAV.want = view.scrollTop; route(); }  // its row had left
      toast(plainError(err), true);
    } finally { if (s.last === mine) SAVING.delete(id); }
  });
  return (s.last = mine);
}
function showLiked(t, on, b = null) {
  t.liked = on;
  if (current() && current().video_id === t.video_id) current().liked = on;
  LIKED[on ? "add" : "delete"](t.video_id);
  PRESSED.set(t.video_id, on);
  document.querySelectorAll(`[data-like="${CSS.escape(t.video_id)}"]`).forEach((x) => setHeart(x, on, x === b));
  LIB.likes = LIKED.size;
  renderLibrary();
}
// The likes as the server has them. They overrule a press that was saved before they were asked for: the song was liked or
// unliked on another device since.
async function askLikes() {
  const asked = TOKEN, onItsWay = (id) => SAVING.has(id) || DISLIKING.has(id), saved = [...PRESSED].filter(([id]) => !onItsWay(id));
  const likes = await api("/api/likes");
  if (TOKEN !== asked) return likes;
  for (const [id, on] of saved) {
    const has = likes.some((t) => t.video_id === id);
    if (has !== on && !onItsWay(id)) showLiked({ video_id: id }, has);
  }
  return likes;
}
// Fades a row or a card out; the ones after it slide into its place.
function fold(el, done = null) {
  const gone = () => {
    const after = [];
    for (let n = el.nextElementSibling; n && after.length < 14; n = n.nextElementSibling) after.push([n, n.getBoundingClientRect()]);
    el.remove();
    if (!calm.matches) for (const [n, was] of after) { const is = n.getBoundingClientRect(); n.animate([{ transform: `translate(${was.left - is.left}px, ${was.top - is.top}px)` }, { transform: "none" }], { duration: 200, easing: OUT }); }
    if (done) done();
  };
  if (calm.matches) return gone();
  el.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 120, fill: "forwards" }).onfinish = gone;
}

// ---------- "Don't recommend this" ----------
// The song leaves what was picked for you: Home's rows, the page of a mix, and what is still to come of a mix, a radio or
// Autoplay in the queue. It stays in playlists and in search, and what plays now plays on. The server takes it out of
// every later answer; NO holds this session's, so an answer already on its way can't bring one back.
const NO = new Set();
const songKey = (t) => `${t.title}\n${(t.artists || [])[0] || ""}`.toLowerCase();  // the same song as another upload
const unwanted = (t) => !!t.video_id && (NO.has(t.video_id) || NO.has(songKey(t)));
const wanted = (list, chosen = null) => (NO.size ? list.filter((t) => t === chosen || !unwanted(t)) : list);
const cleanFeed = (feed) => (NO.size ? { ...feed, shelves: feed.shelves.map((s) => (s.items.some(unwanted) ? { ...s, items: wanted(s.items) } : s)) } : feed);
const askFeed = async (refresh = false) => cleanFeed(await api(feedUrl(refresh)));
// Whether the queue holds what was picked for you, not a list you chose.
const pickedForYou = (t) => P.auto.has(t.video_id) || P.queue === P.radio || ((feedNow() || {}).shelves || []).some((s) => s.title === P.from);
async function dontRecommend(t) {
  if (!t || !t.video_id) return;
  const asked = TOKEN, liked = isLiked(t), known = PRESSED.has(t.video_id), before = feedNow(), queue = P.queue, out = [];
  NO.add(t.video_id).add(songKey(t));
  if (liked) showLiked(t, false);
  if (before) swrWrite("feed", cleanFeed(before), true);
  if (!jam.on) for (let k = queue.length - 1; k > P.i; k--) if (unwanted(queue[k]) && pickedForYou(queue[k])) out.unshift([k, ...queue.splice(k, 1)]);
  if (out.length) renderQueue();
  takeOffPage();
  DISLIKING.add(t.video_id);
  const sent = api("/api/events", { method: "POST", body: { track: t, event: "dislike" } }).finally(() => DISLIKING.delete(t.video_id));
  const back = () => {
    NO.delete(t.video_id); NO.delete(songKey(t));
    if (before) swrWrite("feed", before, true);
    if (P.queue === queue) { for (const [k, x] of out) queue.splice(Math.max(P.i + 1, Math.min(k, queue.length)), 0, x); renderQueue(); }
    if (liked) showLiked(t, true);
  };
  const redraw = () => { if (["discover", "mix"].includes(routeName()) || location.hash === "#/library/likes") { NAV.want = view.scrollTop; route(); } };
  toast("We won't recommend this again", false, { label: "Undo", fn: async () => {
    try { await sent; await recommendAgain(t); if (liked) await api("/api/events", { method: "POST", body: { track: t, event: "like" } }); }
    catch (err) { if (TOKEN === asked) { redraw(); toast(plainError(err), true); } return; }
    if (TOKEN !== asked) return;
    back();
    redraw();
    toast(`${t.title} can be recommended again`);
  } }, 6000);
  try { await sent; } catch (err) { if (TOKEN === asked) { back(); if (liked && !known) PRESSED.delete(t.video_id); redraw(); toast(plainError(err), true); } }  // signed out meanwhile: nothing of theirs comes back
}
// A server without /api/dislikes: "unlike" is the opinion that comes after, so the song counts as neither again.
async function recommendAgain(t) {
  const asked = TOKEN;
  try { await api(`/api/dislikes/${t.video_id}`, { method: "DELETE" }); }
  catch (err) { if (![404, 405].includes(err.status)) throw err; await api("/api/events", { method: "POST", body: { track: t, event: "unlike" } }); }
  if (TOKEN !== asked) return;
  NO.delete(t.video_id); NO.delete(songKey(t));
  dropFeedCache();
}
// off(t): the songs that go. Liked Songs also loses the ones you unlike.
function takeOffPage(off = unwanted) {
  const where = routeName(), liked = location.hash === "#/library/likes";
  if (where !== "discover" && where !== "mix" && !liked) return;
  const mine = document.activeElement;
  for (const el of view.querySelectorAll(".song, .card[data-vid]")) {
    if (el.closest("#friends") || !el.track || !off(el.track)) continue;
    if (el.contains(mine)) { const next = el.nextElementSibling || el.previousElementSibling, b = next && (next.querySelector(".no") || next); if (b) b.focus({ preventScroll: true }); }
    const list = el.closest(".songs"), quick = el.closest(".quick");
    fold(el, () => {
      if (quick) {  // the next pick takes the free place
        const s = (feedNow() || { shelves: [] }).shelves.find((x) => x.id === quick.dataset.id), shown = new Set([...list.children].map((x) => x.dataset.vid));
        const row = s && [...quickPicks(s).querySelectorAll(".song")].find((x) => !shown.has(x.dataset.vid));
        if (row) list.append(row);
      }
      if (list) list.querySelectorAll(".num").forEach((x, k) => { x.textContent = k + 1; });
      if (list && where === "mix") { const m = view.querySelector(".band-m"), left = [...list.querySelectorAll(".song")].map((x) => x.track), s = (feedNow() || { shelves: [] }).shelves.find((x) => x.title === view.querySelector(".band h1").textContent); if (m) m.textContent = mixFacts(s || {}, left); }
      if (liked && list.isConnected) { const left = songsHere(); if (left.length) view.querySelector(".band-m").textContent = songsAndTime(left); else noLikes(); }
    });
  }
}
const noButton = (t) => h("button", { type: "button", class: "ico small no", title: "Don't recommend this", "aria-label": `Don't recommend ${t.title}`, onclick: (e) => { e.stopPropagation(); dontRecommend(t); } }, icon("minus-circle"));
document.addEventListener("click", (e) => {
  const b = e.target.closest("#player [data-like], #mini [data-like], #fs [data-like]");
  if (b) toggleLike(current(), b);
});

// ---------- actions ----------
async function download(items, label) {
  try {
    const job = await api("/api/downloads", { method: "POST", body: { items, label } });
    toast(`Downloading ${job.label}`);
    pollBusy(true);  // a new job always refreshes the badge, whatever the 15 s throttle says
  } catch (err) { toast(err.message, true); }
}
async function hide(rule) {
  try {
    await api("/api/private", { method: "POST", body: rule });
    toast(`Hidden from agents: ${rule.label}`);
  } catch (err) { toast(err.message, true); }
}
const songItem = (t) => ({ video_id: t.video_id, title: t.title, artist: artistsOf(t) });

// ---------- menus ----------
// One menu at a time, next to what opened it, or as a sheet from the bottom on a phone. items: [icon, label, fn, more],
// or "hr" for a line; more: { danger, pid }. head: { t } shows the song above the items (phone), { title } a quiet line.
let menuFrom = null;
const menuButton = ([ic, label, fn, more = {}]) => h("button", { type: "button", role: "menuitem", class: more.danger ? "danger" : null, "data-pid": more.pid || null,
  // stopPropagation: an item may open another menu in this one ("Sleep timer"); the document's click handler must not
  // see this click as one outside it.
  onclick: (e) => { e.stopPropagation(); const from = menuFrom; closeMenu(); fn(from); } }, icon(ic), h("span", { text: label }));
function showMenu(anchor, items, head = {}) {
  const m = $("#menu"), top = head.t ? h("div", { class: "menu-song phone-only" }, art(head.t, 120, head.t.kind === "artist" ? "round" : "", true), h("div", { class: "two" }, h("b", { text: head.t.title }), h("span", { text: artistsOf(head.t) }))) : null;
  m.dataset.addFor = "";
  m.replaceChildren(...[h("i", { class: "grab phone-only" }), top, head.title ? h("div", { class: "menu-head", text: head.title }) : null,
    ...items.map((x) => (x === "hr" ? h("hr") : menuButton(x)))].filter(Boolean));
  placeMenu(anchor);
}
// A place to hang a menu from: where the right button was pressed.
const at = (e) => ({ x: e.clientX, y: e.clientY, back: e.currentTarget, getBoundingClientRect: () => ({ left: e.clientX, right: e.clientX, top: e.clientY, bottom: e.clientY, point: true }) });
function placeMenu(anchor) {
  const m = $("#menu"), byKeys = anchor.matches && anchor.matches(":focus-visible");
  menuFrom = anchor;
  m.getAnimations().forEach((a) => a.cancel());
  m.hidden = false;
  if (PHONE()) {  // a bottom sheet (CSS places it)
    m.style.cssText = "";
    const fresh = $("#menu-scrim").hidden;
    $("#menu-scrim").hidden = false;
    if (fresh && !calm.matches) {
      m.animate([{ transform: "translateY(100%)" }, { transform: "none" }], { duration: 280, easing: SHEET });
      $("#menu-scrim").animate([{ opacity: 0 }, { opacity: 1 }], 200);
    }
  } else {
    const r = anchor.getBoundingClientRect(), w = m.offsetWidth, tall = m.offsetHeight;
    const left = clamp(r.point || r.left < w + 12 && r.right < innerWidth / 2 ? r.left : r.right - w, 8, innerWidth - w - 8);  // right edges meet
    const below = r.bottom + 4, up = below + tall > innerHeight - 8;
    const top = up ? Math.max(8, r.top - tall - 4) : below;
    m.style.cssText = `left:${left}px;top:${top}px;transform-origin:${left + w / 2 > (r.left + r.right) / 2 ? "left" : "right"} ${up ? "bottom" : "top"}`;
    if (!calm.matches) m.animate([{ opacity: 0, transform: "scale(.94)" }, { opacity: 1, transform: "none" }], { duration: 140, easing: OUT });
  }
  if (byKeys) m.querySelector("button").focus();
}
function closeMenu(back = false) {
  const m = $("#menu");
  if (m.hidden) return;
  if (back || m.contains(document.activeElement)) { const b = menuFrom && (menuFrom.back || menuFrom); if (b && b.isConnected && b.focus) b.focus(); }
  menuFrom = null;
  $("#menu-scrim").hidden = true;
  m.hidden = true;
}
$("#menu-scrim").addEventListener("click", () => closeMenu());
$("#menu").addEventListener("keydown", (e) => {
  const all = [...$("#menu").querySelectorAll("button")], k = all.indexOf(document.activeElement);
  const to = { ArrowDown: k + 1, ArrowUp: k < 0 ? all.length - 1 : k - 1, Home: 0, End: all.length - 1 }[e.key];
  if (to == null) return;
  e.preventDefault();
  all[(to + all.length) % all.length].focus();
});
// A click on something that is no longer on the page (a menu item that swapped the menu for another, like
// "Sleep timer") is not a click outside the menu.
document.addEventListener("click", (e) => { if (e.target.isConnected && !e.target.closest("#menu") && !e.target.closest("[data-menu]")) closeMenu(); });

// The one menu of a song, an album, a playlist or an artist: its three dots and the right button both open it.
// extra: more items for this place, as [icon, label, fn]. tracks: an album's or a playlist's songs, when the page has them.
function openMenu(anchor, t, extra = [], tracks = null) {
  if (isBook(t)) return openBookMenu(anchor, t);
  const items = [], song = !!t.video_id, line = () => { if (items.length && items[items.length - 1] !== "hr") items.push("hr"); };
  const here = (hash) => location.hash === hash, list = !song && (t.kind === "album" && t.album_id || t.kind === "playlist" && t.playlist_id), all = (fn) => () => withSongs(t, tracks, fn);
  if (song) {
    if (!MINE.off) items.push(["plus", "Add to playlist", () => openAddMenu(anchor, t)]);
    items.push(["heart", isLiked(t) ? "Remove from Liked Songs" : "Like", () => toggleLike(t)], ["skip-forward", "Play next", () => enqueue(t, true)], ["queue", "Add to queue", () => enqueue(t)]);
    if (extra.length) items.push(...extra);
    line();
    items.push(["radio", "Start radio", () => startRadio(t)], ["minus-circle", "Don't recommend this", () => dontRecommend(t)]);
    line();
  } else if (list || tracks || t.kind === "artist" && t.artist_id) {  // not a song without an id: nothing to play
    items.push(["play", "Play", tracks ? () => playAll(tracks, t.title) : () => playThing(t)]);
    if (list) items.push(["queue", "Add all to the queue", all(enqueueAll)]);
  }
  if (t.artist_id && !here(`#/artist/${t.artist_id}`)) items.push(["user", "Go to artist", () => { closeFs(); location.hash = `#/artist/${t.artist_id}`; }]);
  if (t.album_id && song && !here(`#/album/${t.album_id}`)) items.push(["disc", "Go to album", () => { closeFs(); location.hash = `#/album/${t.album_id}`; }]);
  if (song) {
    items.push(["export", "Share song", () => share(t)]);
    if (!t.owned) items.push(...only("download", ["download-simple", "Download", () => download([songItem(t)])]));
  } else {
    if (t.kind === "album" && t.album_id) items.push(["export", "Share album", () => share(t)], ...only("download", ["download-simple", "Download album", () => download([{ album_id: t.album_id }], t.title)]));
    if (t.kind === "playlist" && t.playlist_id) items.push(["export", "Share playlist", () => share(t)], ...only("download", ["download-simple", "Download playlist", () => download([{ playlist_id: t.playlist_id }], t.title)]));
    if (t.kind === "artist" && t.artist_id) items.push(["export", "Share artist", () => share(t)]);
    if (list) items.push(["copy", "Copy song list", all((l) => copyText(songList(t.title, l), "Song list copied"))]);
    if (extra.length) items.push(...extra);
  }
  if (t === current()) { line(); items.push(["timer", sleepLabel(), () => openSleepMenu(anchor)], ...only("social", ["users-three", jam.on ? "Open the jam" : "Start a jam", jam.on ? openJamSheet : startJam])); }
  const artist = t.kind === "artist" ? t.title : (t.artists || [])[0], hides = [];
  if (song) hides.push(["eye-slash", "Hide song from agents", () => hide({ kind: "song", key: t.video_id, label: `${t.title} by ${artistsOf(t)}` })]);
  if (t.album_id && !song) hides.push(["eye-slash", "Hide album from agents", () => hide({ kind: "album", key: t.album_id, ref: t.title, label: t.title })]);
  if (artist && !song) hides.push(["eye-slash", `Hide ${artist} from agents`, () => hide({ kind: "artist", key: artist, ref: t.artist_id, label: artist })]);
  if (hides.length && !(ME && ME.role && ME.role !== "owner")) { line(); items.push(...hides); }
  if (items.length) showMenu(anchor, items, { t });
}
// The songs of an album or a playlist: the page's own, else asked for.
async function withSongs(t, tracks, fn) {
  try { fn(tracks || await songsOf(t)); } catch (err) { toast(plainError(err), true); }
}
async function songsOf(t) {
  const id = t.kind === "album" ? t.album_id : t.kind === "artist" ? t.artist_id : t.playlist_id, asked = TOKEN, d = await api(`/api/${t.kind}/${encodeURIComponent(id)}`);
  if (TOKEN !== asked) return [];
  swrWrite(`${t.kind}:${id}`, d);
  return d.tracks || d.songs || [];
}
// The right button on `el` opens a menu at the pointer: open(anchor).
const onRight = (open) => (e) => { if (e.target.closest("input, textarea")) return; e.preventDefault(); e.stopPropagation(); open(at(e)); };

// ---------- sharing ----------
// A song link goes through song.link, so a friend opens it in Spotify, Apple Music or YouTube without Tapedeck.
// Albums, playlists and artists link to YouTube Music, which plays in any browser without an account.
const YTM = "https://music.youtube.com";
const SPOTIFY_URI_RE = /^spotify:(album|playlist|artist):([A-Za-z0-9]{22})$/;
function shareLink(t) {
  if (t.kind === "album") {
    const m = SPOTIFY_URI_RE.exec(t.album_id || "");
    if (m) return `https://open.spotify.com/${m[1]}/${m[2]}`;
    return t.album_id ? `${YTM}/browse/${t.album_id}` : "";
  }
  // Tapedeck's own playlists ("td-") live only on this server: no public link, so Share copies the title.
  if (t.kind === "playlist") {
    const m = SPOTIFY_URI_RE.exec(t.playlist_id || "");
    if (m) return `https://open.spotify.com/${m[1]}/${m[2]}`;
    const id = (t.playlist_id || "").replace(/^VL/, "");
    return id && !id.startsWith("td-") ? `${YTM}/playlist?list=${id}` : "";
  }
  if (t.kind === "artist") {
    const m = SPOTIFY_URI_RE.exec(t.artist_id || "");
    if (m) return `https://open.spotify.com/${m[1]}/${m[2]}`;
    return t.artist_id ? `${YTM}/channel/${t.artist_id}` : "";
  }
  return t.video_id ? `https://song.link/y/${t.video_id}` : "";
}
function shareText(t) {
  const by = artistsOf(t);
  const line = by && t.kind !== "artist" && t.kind !== "playlist" ? `${t.title} — ${by}` : t.title;
  return [line, shareLink(t)].filter(Boolean).join("\n");
}
// Numbered "Title — Artist" lines, for pasting a whole album or playlist into a message.
const songList = (title, tracks) => [title, ...tracks.map((x, k) => `${k + 1}. ${x.title}${artistsOf(x) ? ` — ${artistsOf(x)}` : ""}`)].join("\n");
async function copyText(text, done = "Copied") {
  try {
    if (navigator.clipboard && window.isSecureContext) await navigator.clipboard.writeText(text);
    else {  // plain http on the home network has no clipboard API: the old select-and-copy still works
      const ta = h("textarea", { style: "position:fixed;opacity:0;top:0;left:0", readonly: true });
      ta.value = text;
      document.body.append(ta);
      ta.select();
      const ok = document.execCommand("copy");
      ta.remove();
      if (!ok) throw new Error("copy refused");
    }
    toast(done);
  } catch (err) { toast(`Couldn't copy: ${err.message}`, true); }
}
async function share(t) {
  const url = shareLink(t), text = shareText(t);
  if (navigator.share && url) {
    try { await navigator.share({ title: t.title, text: text.split("\n")[0], url }); return; }
    catch (err) { if (err.name === "AbortError") return; }  // closed the share sheet: nothing to do
  }
  copyText(text, url ? "Link copied" : "Copied");
}

// ---------- sleep timer ----------
// Stops playback after a while, or when the playing song ends. The last 10 s fade out where the browser allows it
// (iPhone ignores audio.volume, so there it just pauses on time).
const SLEEP = { at: 0, endOfSong: false, from: null, timer: null };
const SLEEP_FADE_MS = 10000;
function sleepLabel() {
  if (SLEEP.endOfSong) return `Sleep timer: end of ${playedUnit()}`;
  if (SLEEP.at) return `Sleep timer: ${Math.max(1, Math.ceil((SLEEP.at - Date.now()) / 60000))} min left`;
  return "Sleep timer";
}
// The timer is over: volume back to what it was before the fade, nothing running, buttons plain.
function endSleep() {
  clearTimeout(SLEEP.timer);
  if (SLEEP.from != null) audio.volume = SLEEP.from;
  SLEEP.at = 0; SLEEP.endOfSong = false; SLEEP.from = null;
  for (const b of document.querySelectorAll("[data-sleep]")) b.classList.remove("on");
}
function sleepNow() { handoff.detach(); jam.hold(); P.endedAt = 0; P.playWhenFetched = false; stopHere(); endSleep(); }
function setSleep(min) {
  endSleep();
  SLEEP.at = typeof min === "number" ? Date.now() + min * 60000 : 0;
  // sleepTick runs only while a song plays: a jam or a friend that is silent just then must not start the music here when they go on.
  if (SLEEP.at) SLEEP.timer = setTimeout(sleepNow, min * 60000);
  SLEEP.endOfSong = min === "end";
  for (const b of document.querySelectorAll("[data-sleep]")) b.classList.toggle("on", !!(SLEEP.at || SLEEP.endOfSong));
  toast(min === null ? "Sleep timer off" : min === "end" ? `Stopping when this ${playedUnit()} ends` : `Stopping in ${min} min`);
}
function sleepTick() {
  if (!SLEEP.at) return;
  const left = SLEEP.at - Date.now();
  if (left <= 0) {
    // Noticed long after it ran out: nothing was playing then (this runs several times a second while
    // playing). Unless a song just ended on its own, this is someone starting music: the timer is over.
    const ranOutWhileStopped = -left > 5000 && Date.now() - P.endedAt >= AUTO_ADVANCE_MS;
    return ranOutWhileStopped ? endSleep() : sleepNow();
  }
  if (left < SLEEP_FADE_MS) {
    if (SLEEP.from == null) SLEEP.from = audio.volume;
    audio.volume = SLEEP.from * (left / SLEEP_FADE_MS);
  }
}
function openSleepMenu(anchor) {
  const item = (label, min) => ["timer", label, () => setSleep(min)];
  showMenu(anchor, [...[15, 30, 45, 60].map((n) => item(`${n} minutes`, n)), item(`End of this ${playedUnit()}`, "end"), ...(SLEEP.at || SLEEP.endOfSong ? ["hr", item("Turn off", null)] : [])], { title: sleepLabel() });
}

async function startRadio(t) {
  handoff.detach();
  const last = newChoice();
  try {
    const tracks = await api(`/api/radio/${t.video_id}`);
    if (!last()) return;
    playList(tracks, 0, `${t.title} Radio`);
    P.radio = P.queue;
    toast(`Radio from ${t.title}`);
  } catch (err) { if (last()) toast(err.message, true); }
}

// ---------- your playlists ----------
// Tapedeck's own playlists (/api/my/playlists). An agent or limited token gets 403 from them: then the sidebar's playlists
// and every "Add to playlist" item and + button stay hidden (body.no-playlists) instead of showing errors.
const MINE = { list: [], off: false, timer: null };
const GONE = new Map();  // id -> timer: deleted playlists waiting out their 5 seconds of Undo before the server hears of it
const DELETE_UNDO_MS = 5000, DELETE_HOLD_MS = 1000;
const shownPlaylists = () => MINE.list.filter((p) => !GONE.has(p.id));
const PLAYLIST_END = 1e9;  // a slot past any real one: the server sorts by slot, so the song lands last
const openPlaylistId = () => (location.hash.startsWith("#/my/") ? location.hash.split("/")[2] : null);
function resetPlaylists() {  // a new session starts with nothing of the last one on screen
  MINE.list = []; MINE.off = false;
  Object.assign(LIB, { likes: null, owned: null, albums: [], artists: [], filter: null, books: [], podcasts: [], episodes: [], shelf: "off", ...(swrRead("lib", true) || {}), ...(swrRead("books", true) || {}) });
  LIKED.clear();
  PRESSED.clear();
  NO.clear();
  document.body.classList.remove("no-playlists");
  renderLibrary();
}
// look: only to see how far an import is; the lists friends shared are not asked for again.
async function loadPlaylists(look = false) {
  const asked = TOKEN, coming = (l) => l.some((p) => p.state === "importing");
  if (!look) loadWithMe().then(() => { if (TOKEN === asked) renderLibrary(); });  // may wait for the Backrooms; your own playlists don't
  try {
    const list = await api("/api/my/playlists");
    if (TOKEN !== asked) return;
    list.sort((a, b) => b.created - a.created);  // newest first, and it stays put while songs are added
    // Drawn again only when a row changes: it blinks every cover and drops a press. While songs come in, a row doesn't say how many.
    const inRows = (l) => JSON.stringify(l.map((p) => [p.id, p.name, p.state, p.covers, p.state === "importing" || p.count]));
    if (look && inRows(list) === inRows(MINE.list)) return;
    if (coming(MINE.list) && !coming(list)) loadLibrary();  // an import is over: it may have brought likes too
    MINE.list = list;
    MINE.off = false;
  } catch (err) {
    if (err.status !== 403 || TOKEN !== asked) return;  // unreachable: keep what is on screen
    MINE.list = []; MINE.off = true;
  } finally {
    if (TOKEN === asked) {
      clearTimeout(MINE.timer);  // while songs still come in, its row follows on every page
      if (coming(MINE.list)) MINE.timer = setTimeout(() => { if (TOKEN === asked) loadPlaylists(true); }, 4000);
    }
  }
  document.body.classList.toggle("no-playlists", MINE.off);
  renderLibrary();
  drawTiles();
}

// ---------- Your Library ----------
// What it lists besides playlists: likes and downloads for their counts, albums from what is downloaded, and Profile, which
// has the artists played most. The last answer is kept, so a reload shows it at once.
const LIB = { likes: null, owned: null, albums: [], artists: [], books: [], podcasts: [], episodes: [], shelf: "off", filter: null };
async function loadLibrary() {
  const asked = TOKEN;
  const [likes, owned, me] = await Promise.all([askLikes(), api("/api/library?limit=5000"), api("/api/profile")].map((p) => p.catch(() => null)));
  if (TOKEN !== asked) return;
  if (Array.isArray(likes)) {
    LIKED.clear();
    likes.forEach((t) => t.video_id && LIKED.add(t.video_id));
    PRESSED.forEach((on, id) => LIKED[on ? "add" : "delete"](id));
    LIB.likes = LIKED.size;
    // The songs on the page and in the queue came with an older answer: a press must do what their heart shows.
    for (const t of [...[...view.querySelectorAll(".song, .card[data-vid]")].map((el) => el.track), ...P.queue]) if (t && t.video_id) t.liked = LIKED.has(t.video_id);
    document.querySelectorAll("[data-like]").forEach((b) => { if (b.dataset.like) setHeart(b, LIKED.has(b.dataset.like)); });
  }
  if (Array.isArray(owned)) {
    LIB.owned = owned.length;
    const albums = new Map();
    for (const t of owned) if (t.album_id && t.album && !albums.has(t.album_id)) albums.set(t.album_id, { kind: "album", title: t.album, album_id: t.album_id, artists: t.artists, cover: t.cover });
    LIB.albums = [...albums.values()].slice(0, 60);
  }
  if (me && Array.isArray(me.top_artists)) {
    LIB.artists = me.top_artists.filter((a) => a.artist_id).map((a) => ({ kind: "artist", title: a.name, artist_id: a.artist_id, cover: a.cover }));
  }
  if (LIB.filter && LIB.filter !== "playlists" && !LIB[LIB.filter].length) LIB.filter = null;  // its chip is gone as well, and nothing else would bring the rest back
  swrWrite("lib", { likes: LIB.likes, owned: LIB.owned, albums: LIB.albums, artists: LIB.artists }, true);
  renderLibrary();
  drawTiles();
}
const LIB_KINDS = [["playlists", "Playlists"], ["books", "Audiobooks"], ["podcasts", "Podcasts"], ["albums", "Albums"], ["artists", "Artists"]];
const hasKind = (k) => k === "playlists" || LIB[k].length > 0 || (k === "books" && LIB.shelf === "expired");
// Rows of Your Library under the chosen chip, in order.
function libraryRows() {
  const f = LIB.filter, rows = [];
  if (!f || f === "playlists") {
    rows.push({ href: "#/library/likes", art: tile("heart", "liked"), name: "Liked Songs", menu: likedMenu, sub: LIB.likes ? `Playlist · ${plural(LIB.likes, "song")}` : "Playlist" },
      { href: "#/library/downloaded", art: tile("download-simple", "downloads"), name: "Downloads", menu: ownedMenu, sub: LIB.owned ? `On your server · ${plural(LIB.owned, "song")}` : "On your server" });
    if (!f) rows.push(...bookRows(null));
    if (!MINE.off) rows.push(...shownPlaylists().map((p) => ({ href: `#/my/${p.id}`, pid: p.id, art: mosaic(p.covers), name: p.name, menu: (a) => openListMenu(a, p.id), sub: p.state === "importing" ? "Playlist · importing…" : `Playlist · ${plural(p.count || 0, "song")}` })),
      ...SOCIAL.withMe.map((p) => ({ href: withMeHref(p), pid: p.id || p.code, art: mosaic(p.covers), name: p.name, menu: p.id ? (a) => openListMenu(a, p.id) : null, sub: `Playlist · ${p.by.name}` })));
  }
  if (f === "books" || f === "podcasts") rows.push(...bookRows(f));
  if (!f || f === "albums") rows.push(...LIB.albums.map((t) => ({ href: `#/album/${t.album_id}`, art: art(t, 120), name: t.title, menu: (a) => openMenu(a, t), sub: `Album · ${artistsOf(t)}` })));
  if (!f || f === "artists") rows.push(...LIB.artists.map((t) => ({ href: `#/artist/${t.artist_id}`, art: art(t, 120, "round"), name: t.title, menu: (a) => openMenu(a, t), sub: "Artist" })));
  return rows;
}
const libraryRow = (r) => h("a", { class: "lib-row", href: r.href, title: r.name, "data-pl": r.pid || null, "data-from": r.name, oncontextmenu: r.menu ? onRight(r.menu) : null }, r.art,
  h("span", { class: "two" }, h("b", { text: r.name }), h("span", { text: r.sub })), icon("speaker-high"));
function libraryChips() {
  const kinds = LIB_KINDS.filter(([k]) => hasKind(k));
  if (kinds.length < 2) return null;
  const el = tabs(kinds, LIB.filter, (k) => { LIB.filter = LIB.filter === k ? null : k; renderLibrary(); }, { key: "lib", label: "Show only" });  // a second press shows everything again
  return el;
}
function renderLibrary() {
  if (LIB.filter && !hasKind(LIB.filter)) LIB.filter = null;  // its chip is gone, so nothing could turn it off
  const key = LIB_KINDS.map(([k]) => hasKind(k)).join();
  for (const box of [$("#lib-chips"), $("#view .lib-page .lib-chips")]) {
    if (!box) continue;
    if (box.dataset.for !== key) { box.dataset.for = key; box.replaceChildren(libraryChips() || ""); }
    const chips = box.querySelector(".tabs");
    if (chips) chips.select(LIB.filter);
  }
  for (const list of [$("#side-pl"), $("#view .lib-page .lib-list")]) {
    if (!list) continue;
    const top = list.scrollTop, focused = list.contains(document.activeElement) && document.activeElement.getAttribute("href");
    list.replaceChildren(...libraryRows().map(libraryRow));
    list.scrollTop = top;
    const again = focused && [...list.children].find((a) => a.getAttribute("href") === focused);
    if (again) again.focus();
  }
  markLibrary();
}
function markLibrary() {
  const now = location.hash || "#/discover";
  document.querySelectorAll(".lib-row").forEach((a) => {
    const on = a.getAttribute("href") === now;
    a.classList.toggle("active", on);
    if (on) a.setAttribute("aria-current", "page"); else a.removeAttribute("aria-current");
    a.classList.toggle("sounding", !!P.from && a.dataset.from === P.from && !!current());
  });
}
const RAIL_KEY = "tapedeck.rail";
function setRail(on) {
  $("#app").classList.toggle("rail", on);
  const words = on ? "Open Your Library" : "Fold Your Library";
  $("#lib-fold").title = words;
  $("#lib-fold").setAttribute("aria-label", words);
  try { localStorage.setItem(RAIL_KEY, on ? "1" : "0"); } catch (e) { /* private mode */ }
}
setRail((() => { try { return localStorage.getItem(RAIL_KEY) === "1"; } catch (e) { return false; } })());
$("#lib-fold").addEventListener("click", () => setRail(!$("#app").classList.contains("rail")));
const createItems = () => [["playlist", "New playlist", () => newPlaylist()], ...only("import", ["link", "Import from a link", () => importLink()], ["download-simple", "Bring your library", () => { location.hash = "#/import"; }])];
$("#lib-add").addEventListener("click", (e) => { e.stopPropagation(); showMenu(e.currentTarget, createItems()); });
// The link becomes a playlist of yours. look: only list its songs, to download them (the empty Downloads page).
function importLink(look = false) {
  const asked = TOKEN;
  const field = h("input", { type: "text", inputmode: "url", class: "field", required: true, placeholder: "https://", "aria-label": "Playlist link", autocapitalize: "none", autocomplete: "off", spellcheck: "false" });
  const wrong = h("p", { class: "sheet-bad", role: "alert", hidden: true }), go = h("button", { type: "submit", class: "pill primary" }, look ? "Open" : "Import");
  openSheet("Import from a link", h("form", { class: "sheet-b", onsubmit: async (e) => {
    e.preventDefault();
    const link = field.value.trim();
    if (look || !link) { closeSheet(); if (link) searchFor(link); return; }
    go.disabled = wrong.hidden = true;
    go.textContent = "Reading the link…";
    try {
      const p = await api("/api/my/playlists/import", { method: "POST", body: { link } });
      if (TOKEN !== asked) return;
      toast(`Importing ${p.truncated ? `the first ${p.total} songs of ` : ""}${p.name}`);
      if (!field.isConnected) return loadPlaylists();  // closed while the link was read: they are elsewhere by now
      closeSheet();
      location.hash = `#/my/${p.id}`;
    } catch (err) {
      if (!field.isConnected) { if (TOKEN === asked) toast(plainError(err), true); return; }
      wrong.textContent = plainError(err); go.textContent = "Import"; wrong.hidden = go.disabled = false; field.select();
    }
  } }, h("p", { class: "muted", text: look ? "Paste a YouTube Music playlist, or a public Spotify playlist, album or song." : "Paste a link to a public YouTube Music, Spotify or Apple Music playlist." }), field, wrong,
  h("div", { class: "sheet-end answers" }, go)));
  field.focus();
}

const playlistPost = (pid, t) => api(`/api/playlists/${pid}/items`, { method: "POST", body: { track: t, slot: PLAYLIST_END } });
async function addToPlaylist(p, t) {
  try {
    await playlistPost(p.id, t);
    toast(`Added to ${p.name}`);
    loadPlaylists();
  } catch (err) { toast(err.message, true); }
}
// Creates "New playlist" (rename it on its page), puts the song in it if there is one, and opens it.
async function newPlaylist(t = null) {
  try {
    const p = await api("/api/my/playlists", { method: "POST", body: { name: "New playlist" } });
    if (t) await playlistPost(p.id, t);
    await loadPlaylists();
    closeFs();
    location.hash = `#/my/${p.id}`;
    if (t) toast(`Added to ${p.name}`);
  } catch (err) { toast(err.message, true); }
}
// The second menu, in the same place as the first (like the sleep timer's): New playlist, then every other one, never the open
// one. Yours come first, then those that others share with you to edit.
function openAddMenu(anchor, t) {
  const here = openPlaylistId();
  const own = shownPlaylists().filter((p) => p.id !== here), shared = SOCIAL.withMe.filter((p) => p.id && p.role === "editor" && p.id !== here);
  const lists = [...own, ...shared];
  const m = $("#menu");
  showMenu(anchor, [["plus", "New playlist", () => newPlaylist(t)], ...(lists.length ? ["hr"] : []), ...lists.map((p) => ["playlist", p.name, () => addToPlaylist(p, t), { pid: p.id }])], { title: "Add to playlist" });
  m.dataset.addFor = t.video_id || "";
  // Tick the playlists that already hold the song once the server says which (?has=); picking one then says so.
  if (t.video_id) api(`/api/my/playlists?has=${encodeURIComponent(t.video_id)}`).then((rows) => {
    if (m.hidden || m.dataset.addFor !== t.video_id) return;
    for (const r of rows) {
      const b = r.has && m.querySelector(`button[data-pid="${CSS.escape(r.id)}"]`);
      // A new button, not a new handler: h() adds listeners, so the old one would still add the song again.
      if (b) b.replaceWith(menuButton(["check", r.name, () => toast(`Already in ${r.name}`), { pid: r.id }]));
    }
  }).catch(() => {});  // no ticks when the server can't say: the picker still adds
}
// Deleting a whole playlist: hidden at once, "Deleted · Undo" for 5 seconds, and only then does the server hear of it.
function deletePlaylist(p) {
  const tok = TOKEN;  // signing out in the meantime must not lose the delete
  GONE.set(p.id, setTimeout(() => sendDelete(p.id, tok), DELETE_UNDO_MS));
  renderLibrary();
  drawTiles();
  takeOffProfile(p.id);
  if (openPlaylistId() === p.id) location.hash = PHONE() ? "#/library" : "#/discover";
  toast(`Deleted ${p.name}`, false, { label: "Undo", fn: () => {
    clearTimeout(GONE.get(p.id)); GONE.delete(p.id);  // nothing was sent: it is simply back
    renderLibrary();
    location.hash = `#/my/${p.id}`;
  } }, DELETE_UNDO_MS);
}
const deleteRequest = (id, tok) => fetch(`/api/my/playlists/${encodeURIComponent(id)}`, { method: "DELETE", keepalive: true, headers: { Authorization: `Bearer ${tok}` } });
async function sendDelete(id, tok) {
  try {
    const res = await deleteRequest(id, tok);
    if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error || `HTTP ${res.status}`);
  } catch (err) {
    GONE.delete(id);  // it is still there: show it again
    if (TOKEN === tok) { toast(err.message, true); loadPlaylists(); if (["profile", "recap"].includes(routeName())) vProfile(); }
    return;
  }
  GONE.delete(id);
  if (TOKEN === tok) { SWR.delete("profile"); loadPlaylists(); }  // Profile as it is remembered still has it
}
// The tab is closing with Undo still running: they did confirm, so send it now.
function sendDeletes(tok = TOKEN) {
  const sent = [...GONE].map(([id, timer]) => { clearTimeout(timer); return deleteRequest(id, tok).catch(() => {}); });
  GONE.clear();
  return Promise.all(sent);
}
window.addEventListener("pagehide", () => sendDeletes());
// Asks "Delete playlist?  Cancel  [Hold to delete]" in the row of controls. The red button is held for a second: a line
// fills across it, and letting go early starts over. Enter on it (no hold) confirms too; Escape or Cancel goes back.
function askDelete(p, back) {
  let hold = 0;
  const line = h("i", { class: "del-line" });
  const release = () => { clearTimeout(hold); hold = 0; line.classList.remove("on"); };
  const go = h("button", { class: "del-go", type: "button", title: "Hold to delete", "aria-label": `Delete ${p.name}: hold for one second, or press Enter` }, h("span", { text: "Hold to delete" }), line);
  const pill = h("span", { class: "del-pill", role: "group", "aria-label": "Delete playlist?" },
    h("span", { class: "del-q", text: "Delete playlist?" }), h("button", { class: "pill ghost small del-cancel", type: "button", onclick: () => leave() }, "Cancel"), go);
  const leave = () => { document.removeEventListener("keydown", esc, true); release(); pill.remove(); back.focus(); };
  const esc = (e) => {
    if (!pill.isConnected) return document.removeEventListener("keydown", esc, true);
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); leave(); }
  };
  const fire = () => { document.removeEventListener("keydown", esc, true); hold = 0; deletePlaylist(p); };
  const start = () => { if (hold) return; line.classList.add("on"); hold = setTimeout(fire, DELETE_HOLD_MS); };
  go.addEventListener("pointerdown", (e) => { if (e.button === 0) start(); });
  for (const ev of ["pointerup", "pointerleave", "pointercancel", "blur"]) go.addEventListener(ev, release);
  go.addEventListener("contextmenu", (e) => e.preventDefault());  // a long press on a phone is the hold, not a menu
  go.addEventListener("keydown", (e) => {
    if (e.repeat || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === "Enter") { e.preventDefault(); fire(); }  // keyboard users can't hold easily: a plain Enter counts
    else if (e.key === " ") { e.preventDefault(); e.stopPropagation(); start(); }  // not Play or pause as well
  });
  go.addEventListener("keyup", (e) => { if (e.key === " ") release(); });
  go.addEventListener("click", (e) => e.preventDefault());
  document.addEventListener("keydown", esc, true);
  back.after(pill);
  go.focus();
}
const addButton = (t) => h("button", { type: "button", class: "ico small", title: "Add to playlist", "aria-label": `Add ${t.title} to a playlist`, "data-menu": true, "data-add": true,
  onclick: (e) => { e.stopPropagation(); openAddMenu(e.currentTarget, t); } }, icon("plus"));
for (const id of ["#np-add", "#fs-add"]) $(id).addEventListener("click", (e) => { e.stopPropagation(); const t = current(); if (t) openAddMenu(e.currentTarget, t); });

// ---------- building blocks ----------
// A cover, or the note that stands in for one. eager: load now; otherwise through the cover queue (coverImg), so the song
// you press isn't stuck behind covers.
function art(t, size, cls = "", eager = false) {
  const src = cover(t, size), blank = () => h("span", { class: `art blank ${cls}` }, icon(t && t.kind === "artist" ? "user" : "music-notes"));
  if (!src) return blank();
  const img = eager ? h("img", { class: `art ${cls}`, src, alt: "", decoding: "async" }) : coverImg(src, { class: `art ${cls}`, decoding: "async" });
  if (t.cover) img.dataset.cover = t.cover;
  img.addEventListener("error", () => img.replaceWith(blank()));
  return img;
}
// Liked Songs and Downloads have a colour of their own.
const tile = (ic, cls) => h("span", { class: `art tile ${cls}` }, ficon(ic));
function mosaic(covers = [], size = 160) {
  if (!covers.length) return h("span", { class: "art blank" }, icon("music-notes"));
  if (covers.length < 4) return art({ cover: covers[0] }, size);
  return h("span", { class: "art four" }, covers.slice(0, 4).map((c) => art({ cover: c }, Math.max(80, size / 2))));
}
const heart = (t) => { const b = h("button", { type: "button", class: "ico small heart", "data-like": t.video_id || "", "aria-label": `Like ${t.title}`, onclick: (e) => { e.stopPropagation(); toggleLike(t, b); } }, icon("heart")); setHeart(b, isLiked(t)); return b; };
const isNow = (t) => !!(current() && t.video_id && current().video_id === t.video_id);
// A play button that shows Pause while `plays()` is true and the music runs.
function playButton(label, plays, start, cls = "") {
  const b = h("button", { type: "button", class: `play accent ${cls}`, "data-plays": label, title: `Play ${label}`, onclick: (e) => { e.stopPropagation(); if (plays()) togglePlay(); else start(); } }, playGlyph());
  b.plays = plays;
  return b;
}
const tap = (fn) => ({ role: "button", tabindex: 0, onclick: fn, onkeydown: (e) => { if ((e.key === "Enter" || e.key === " ") && e.target === e.currentTarget) { e.preventDefault(); e.stopPropagation(); fn(e); } } });

const hrefOf = (t) => (t.kind === "album" && t.album_id ? `#/album/${t.album_id}` : t.kind === "artist" && t.artist_id ? `#/artist/${t.artist_id}` : t.kind === "playlist" && t.playlist_id ? `#/playlist/${t.playlist_id}` : null);
// Plays a whole album, playlist or artist from its card, without opening its page.
async function playThing(t) {
  const last = newChoice();
  try {
    const list = await songsOf(t);
    if (!last()) return;
    if (list.length) playAll(list, t.title); else toast("No songs there", true);
  } catch (err) { if (last()) toast(err.message, true); }
}
// A list from its big play button: from the top, or anywhere in it while shuffle is on.
const playAll = (list, from) => playList(list, SHUFFLE ? Math.floor(Math.random() * list.length) : 0, from);
// A cover with its name under it. picture, sub and go replace what the item itself says.
function card(t, list, from = "", { picture = null, sub = null, go = null, play = null, plays = null, extra = [], cls = "", menu = null } = {}) {
  const to = go || hrefOf(t), song = !to && !!t.video_id;
  const start = play || (song ? () => { const l = wanted(list, t); playList(l, l.indexOf(t), from); } : to && t.kind ? () => playThing(t) : null);
  const on = plays || (song ? () => isNow(t) : () => !!current() && P.from === t.title);
  const open = () => { if (to) location.hash = to; else if (isNow(t)) togglePlay(); else if (start) start(); };
  const words = sub ?? (t.kind === "artist" ? "Artist" : t.kind === "album" ? [t.year, artistsOf(t)].filter(Boolean).join(" · ") : t.kind === "playlist" ? artistsOf(t) || "Playlist" : artistsOf(t));
  const el = h("div", { class: `card ${cls}`, "data-vid": song ? t.video_id : null, ...tap(open), oncontextmenu: menu || t.title && (song || t.kind) ? onRight(menu || ((a) => openMenu(a, t, extra))) : null },
    h("div", { class: "card-art" }, picture || art(t, 320, t.kind === "artist" ? "round" : ""), start ? playButton(t.title, on, start) : null),
    h("b", { class: "t", text: t.title }), h("span", { class: "a" }, words));
  el.track = t;
  return el;
}
function sectionHead(title, sub, end) {
  return h("div", { class: "sec-h" }, h("h2", { text: title }), sub ? h("span", { class: "sub", text: sub }) : null, end);
}
const showAll = (href) => h("a", { class: "more-link", href }, "Show all");
function shelf(s, { all = null } = {}) {
  return h("section", { class: "shelf" }, sectionHead(s.title, s.subtitle, all && showAll(all)), carousel(s.items.map((t) => card(t, s.items, s.title))));
}
const grid = (cards) => h("div", { class: "grid" }, cards);

// Rows of songs. A press on a row plays it (from: what the list is called). alone: search results aren't a playlist, so a
// song plays by itself and Autoplay picks what matches it. extra(t, i): more menu items for a row, as [icon, label, fn].
// left(): the songs still in the list, on a page whose rows can leave.
// picks: songs chosen for you, so a row has "Don't recommend this" beside its heart. by(i): who added a row, for a playlist people edit together. end(t, i): what stands in the time's place.
function songs(tracks, { from = "", covers = true, album = true, artists = true, time = true, head = true, alone = false, picks = false, left = null, extra = null, by = null, end = null } = {}) {
  const start = (i) => { const t = tracks[i], l = alone ? [t] : left ? left() : picks ? wanted(tracks, t) : tracks; if (isNow(t)) togglePlay(); else playList(l, l.indexOf(t), from); };
  const row = (t, i) => {
    const more = extra ? extra(t, i) : [], playable = !!t.video_id;
    const who = by && by(i);
    const el = h("div", { class: `song${playable ? "" : " off"}`, role: "listitem", "data-vid": t.video_id || "", onclick: (e) => { if (playable && !e.target.closest("button, a")) start(i); },
      oncontextmenu: onRight((a) => openMenu(a, t, more)) },
    h("button", { type: "button", class: "n", title: "Play", "aria-label": `Play ${t.title}`, disabled: !playable, onclick: () => start(i) }, h("span", { class: "num", text: i + 1 }), bars(), playGlyph()),
    covers ? art(t, 80) : null,
    h("div", { class: "two" }, h("b", { class: "ttl", text: t.title }), artists ? h("span", { class: "sub" }, t.owned ? h("i", { class: "ph fill ph-arrow-circle-down own", title: "In your library" }) : null, artistsOf(t) ? artistLink(t) : t.album || "Song") : null),
    album ? albumLink(t, "alb") : null,
    h("div", { class: "acts" }, who ? face(who, "small", `Added by ${who.name}`) : null,
      playable && !t.owned && allowed("download") ? h("button", { type: "button", class: "ico small dl", title: "Download", "aria-label": `Download ${t.title}`, onclick: () => download([songItem(t)]) }, icon("download-simple")) : null,
      playable ? addButton(t) : null, playable ? heart(t) : null, playable && picks ? noButton(t) : null,
      !playable && !more.length && !t.artist_id && !isOwner() ? null  // its menu would be empty
        : h("button", { type: "button", class: "ico small", title: "More", "aria-label": `More for ${t.title}`, "data-menu": true, onclick: (e) => { e.stopPropagation(); openMenu(e.currentTarget, t, more); } }, icon("dots-three"))),
    end ? end(t, i) : time ? h("span", { class: "time", text: fmt(t.duration) }) : null);
    el.track = t;
    return el;
  };
  return h("div", { class: `songs${picks ? " picks" : ""}${covers ? "" : " no-cover"}${album ? "" : " no-album"}${time || end ? "" : " no-time"}`, role: "list" },
    head ? h("div", { class: "song-h", "aria-hidden": "true" }, h("span", { text: "#" }), h("span", { class: "h-t", text: "Title" }), album ? h("span", { class: "h-a", text: "Album" }) : null, time ? h("span", { class: "h-d" }, icon("clock")) : null) : null,
    tracks.map(row));
}
const minutes = (ts) => Math.round(ts.reduce((n, t) => n + (t.duration || 0), 0) / 60);
const plural = (n, one, many = `${one}s`) => `${Number(n).toLocaleString()} ${n === 1 ? one : many}`;
function songsAndTime(ts) {
  const m = minutes(ts), hr = Math.floor(m / 60);
  return [plural(ts.length, "song"), m ? (hr ? `${hr} hr${m % 60 ? ` ${m % 60} min` : ""}` : `${m} min`) : ""].filter(Boolean).join(", ");
}

// The top of every page of songs: a band in the cover's colour with the cover and a huge title, then a row of round
// controls. Once it has scrolled away its play button and title stay in a bar at the top (.stick).
function band({ kind, title, meta = null, picture, tint: colour = "", from = title, tracks = [], left = null, controls = [], notes = [], cls = "", back = true, start = null, plays = null }) {
  const list = tracks.filter((t) => t.video_id), on = plays || (() => !!current() && P.from === from && list.some(isNow));
  const play = start || (() => playAll(wanted(left ? left() : list), from)), dots = controls.find((c) => c && c.menu), big = (c) => (list.length || start ? playButton(title, on, play, c) : null);
  const head = h("header", { class: `band ${cls}` },
    h("div", { class: "band-top", oncontextmenu: dots ? onRight(dots.menu) : null }, h("div", { class: "band-art" }, picture), h("div", { class: "band-t" }, h("span", { class: "band-k", text: kind }), h("h1", { class: "fit", text: title }), meta ? h("div", { class: "band-m" }, meta) : null)),
    h("div", { class: "band-bar" }, big("big"), ...controls.filter(Boolean)), ...notes);
  const stick = h("div", { class: "stick" }, back ? backButton("#/library") : null, big("mid"), h("b", { text: title }));
  const set = (c) => { for (const el of [head, stick]) if (c) el.style.setProperty("--hue", c); };
  set(colour);
  const img = picture && (picture.matches("img[data-cover]") ? picture : picture.querySelector("img[data-cover]"));
  if (!colour && img) hueOf(img, img.dataset.cover, (rgb) => set(css(rgb)));
  return [stick, head];
}
const roundButton = (ic, label, fn, more = {}) => h("button", { type: "button", class: "ico big", title: label, "aria-label": label, ...more, onclick: (e) => { e.stopPropagation(); fn(e.currentTarget); } }, icon(ic));
// open(anchor): the page's own menu; the right button on the top of the page opens it too.
function moreButton(label, open) {
  const b = roundButton("dots-three", `More for ${label}`, (x) => open(x), { "data-menu": true });
  b.menu = (a) => open(a, b);
  return b;
}
const shuffleButton = () => { const b = h("button", { type: "button", class: `ico big${SHUFFLE ? " on" : ""}`, "data-shuffle": true, onclick: toggleShuffle }, icon("shuffle")); b.title = `Shuffle: ${SHUFFLE ? "on" : "off"}`; b.setAttribute("aria-label", b.title); b.setAttribute("aria-pressed", String(SHUFFLE)); return b; };
// The phone's way back (it has no top bar); wide windows have the arrows.
const backButton = (parent) => h("button", { type: "button", class: "ico filled back phone-only", "aria-label": "Back", onclick: () => goBack(parent) }, icon("caret-left"));
// The title of a page without a band.
function pageHead(title, { sub = "", tools = [], back = "#/library", face: who = false } = {}) {
  return h("header", { class: "page-h" }, back ? backButton(back) : null, who ? accountButton() : null, h("h1", { text: title }), sub ? h("span", { class: "sub", text: sub }) : null, h("span", { class: "gap" }), tools);
}
// The largest size of the title that keeps it on one line; a very long one wraps at the smallest.
function fitTitle(el) {
  for (const n of [0, 1, 2, 3]) { el.dataset.fit = n; if (el.scrollWidth <= el.clientWidth) return; }
  el.dataset.fit = "wrap";
}
const titleSizes = new ResizeObserver((all) => requestAnimationFrame(() => all.forEach(({ target }) => fitTitle(target))));  // the next frame: a size changed inside its own observer is reported as an error

function empty(ic, title, line = "", ...extra) { return h("div", { class: "empty" }, icon(ic), h("b", { text: title }), line ? h("p", { text: line }) : null, ...extra); }
const COLD_START = "Genius learns from what you play. Until it knows you, Home shows what is popular on YouTube Music right now, with no account.";
// An empty page says what goes there and offers one button that fills it.
async function playMix() {
  handoff.detach();
  const last = newChoice();
  try {
    const feed = await api(feedUrl());
    if (!last()) return;
    const s = feed.shelves.find((x) => x.items.filter((t) => t.video_id).length >= 3);
    if (!s) { toast("Nothing to play yet. Try Search.", true); return; }
    playList(s.items.filter((t) => t.video_id), 0, s.title);
  } catch (err) { if (last()) toast(err.message, true); }
}
const FILL = {
  mix: ["play", "Play a mix", playMix],
  search: ["magnifying-glass", "Search music", () => { focusSearch(); }],
  link: ["link", "Paste a playlist link", () => importLink(true)],
};
const fillButton = (kind) => { const [ic, label, fn] = FILL[kind]; return h("button", { type: "button", class: "pill primary", onclick: fn }, icon(ic), label); };
const bone = (cls) => h("i", { class: `bone ${cls}` });
const boneRows = (n = 6) => h("div", { class: "bone-rows" }, Array.from({ length: n }, () => h("div", { class: "bone-row" }, bone("sq"), h("div", {}, bone("l1"), bone("l2")))));
const boneShelf = () => h("section", { class: "shelf skeleton" }, bone("title"), h("div", { class: "row" }, Array.from({ length: 8 }, () => h("div", { class: "card" }, bone("cover"), bone("l1"), bone("l2")))));
const loadingHome = () => [h("div", { class: "skeleton home-top" }, bone("title"), h("div", { class: "tiles" }, Array.from({ length: 8 }, () => bone("tile")))), boneShelf(), boneShelf()];
const loadingBand = () => [h("div", { class: "band skeleton" }, h("div", { class: "band-top" }, bone("band-art"), h("div", { class: "band-t" }, bone("l2"), bone("huge"), bone("l1"))), h("div", { class: "band-bar" }, bone("dot"))), boneRows()];
const loadingRows = (head) => [head, boneRows(8)];
function failed(err, retry) {
  // 409: the Audiobookshelf sign-in ended, and trying again can't mend that.
  const el = empty("warning", plainError(err), "", err.status === 409 ? pillLink("Open Settings", "#/settings") : h("button", { type: "button", class: "pill", onclick: retry }, icon("arrow-clockwise"), "Try again"));
  el.classList.add("err");
  return el;
}
// Browser errors carry engine wording ("Failed to fetch", "The request is not allowed by the user agent…"); say what to do instead.
function plainError(err) {
  if (err && err.name === "NotAllowedError") return "Tap play to start";
  if (err instanceof TypeError) return unreachableText(HOST, navigator.onLine);
  return err ? err.message : "";
}
// What to say when the server doesn't answer. Tapedeck plays from the owner's own computer, so when that is a Mac and
// this phone is online, the Mac has almost always gone to sleep. Anything else keeps the plain wording.
function unreachableText(host, online) {
  if (host === "mac" && online !== false) return "Your Mac is asleep or off. Music will come back when it wakes.";
  return "Can't reach your tapedeck server";
}
// Shows what is remembered of `key` at once, then what the server says if that is different. url: or a function that asks.
// part: what of an answer the page shows.
async function showing(key, url, draw, wait, retry, part = (d) => d) {
  const live = fresh(), asked = TOKEN, kept = swrRead(key), old = kept && part(kept);
  if (old) draw(old); else view.replaceChildren(...wait);
  try {
    const d = await (typeof url === "string" ? api(url) : url());
    if (TOKEN !== asked) return;
    const now = part(d), same = old && JSON.stringify(old) === JSON.stringify(now);
    swrWrite(key, d);
    if (live() && !same) draw(now);
  } catch (err) { if (live() && (!old || err.status === 404)) view.replaceChildren(backButton("#/library"), failed(err, retry)); }
}

// ---------- settings pages ----------
const sect = (title, line, ...rows) => h("section", { class: "sect" }, h("h2", { text: title }), line ? h("p", { class: "sect-l", text: line }) : null, ...rows);
const box = (...rows) => h("div", { class: "box" }, ...rows);
// One setting: icon, name, a quiet line, and what stands at the end. as: "label" ties the row to the control in it.
const setRow = (ic, title, line, ...end) => h("div", { class: "set" }, icon(ic), h("div", { class: "set-t" }, h("b", { text: title }), line ? h("span", {}, line) : null), end.length ? h("div", { class: "set-e" }, ...end) : null);
const pillButton = (label, fn, cls = "", ic = "") => h("button", { type: "button", class: `pill small ${cls}`, onclick: fn }, ic ? icon(ic) : null, h("span", { text: label }));
const pillLink = (label, href, cls = "") => h("a", { class: `pill small ${cls}`, href }, label);
const chip = (label, tone = "", ic = "") => h("span", { class: `state ${tone}` }, ic ? icon(ic) : null, label);
const columns = (left, right) => h("div", { class: "cols" }, h("div", {}, left), h("div", {}, right));
const choose = (options, on, pick, label) => tabs(options, on, pick, { look: "seg", key: `seg-${label}`, label });

// ---------- Home ----------
const isMix = (s) => s.id.startsWith("mix-") || s.id === "moment";
function greeting(hour = new Date().getHours()) { return hour >= 5 && hour < 12 ? "Good morning" : hour >= 12 && hour < 18 ? "Good afternoon" : "Good evening"; }
const feedNow = () => swrRead("feed", true);
const feedUrl = (refresh = false) => `/api/feed?tz=${new Date().getTimezoneOffset()}${refresh ? "&refresh=1" : ""}`;  // tz: "Tonight" follows this clock
async function vHome(refresh = false) {
  const pressed = refresh && view.querySelector('.home-top [aria-label="Refresh"]');
  if (pressed && pressed.disabled) return;  // a new Home is on its way; it brings its own button
  if (pressed) pressed.disabled = true;
  const live = fresh();
  const again = roundButton("arrow-clockwise", "Refresh", () => vHome(true));
  again.classList.replace("big", "small");
  const draw = (feed) => {
    const mixes = feed.shelves.filter((s) => isMix(s) && s.items.length), rest = feed.shelves.filter((s) => !isMix(s) && s.items.length);
    const picks = rest.filter((s) => s.id === "genius-mix"), others = rest.filter((s) => s.id !== "genius-mix");
    view.replaceChildren(...[h("div", { class: "home-top" }, homeHead(again), h("div", { id: "tiles", class: "tiles" })),
      feed.cold_start ? h("p", { class: "intro muted", text: COLD_START }) : null,
      mixes.length ? h("section", { class: "shelf" }, sectionHead("Made for you"), carousel(mixes.map(mixCard))) : null,
      h("div", { id: "friends-slot" }), ...picks.map(quickPicks), ...others.map((s) => shelf(s, { all: s.items.every((t) => t.video_id) ? `#/mix/${encodeURIComponent(s.id)}` : null })),
      mixes.length + rest.length ? null : empty("sparkle", "Nothing here yet", "Home fills in once YouTube Music answers.", fillButton("search"))].filter(Boolean));
    drawTiles();
    placeFriends();
  };
  const cached = !refresh ? feedNow() : null;
  if (cached) draw(cached);
  else if (!refresh) view.replaceChildren(...loadingHome());
  try {
    const asked = TOKEN;
    const feed = await askFeed(refresh);
    if (TOKEN !== asked) return;  // signed out (or someone else signed in) while it loaded: neither save nor draw
    const same = cached && JSON.stringify(cleanFeed(cached).shelves) === JSON.stringify(feed.shelves);
    swrWrite("feed", feed, true);
    if (live() && !same) draw(feed);
  } catch (err) {
    if (!live() || cached) return;
    if (refresh && feedNow()) { draw(feedNow()); toast(plainError(err), true); return; }
    view.replaceChildren(h("div", { class: "home-top" }, homeHead(again)), failed(err, () => vHome(true)));
  }
}
const homeHead = (tool) => pageHead(greeting(), { back: null, face: true, tools: [h("a", { class: "ico phone-only", href: "#/friends", "aria-label": "Friends and jams" }, icon("users")), tool] });
// Shortcuts: Liked Songs, Downloads, the newest playlists, then today's mixes; whole rows only.
function drawTiles() {
  const box = $("#tiles");
  if (!box) return;
  const feed = feedNow(), list = [{ href: "#/library/likes", name: "Liked Songs", art: tile("heart", "liked"), play: () => playUrl("/api/likes", "Liked Songs"), menu: likedMenu }];
  if (LIB.owned) list.push({ href: "#/library/downloaded", name: "Downloads", art: tile("download-simple", "downloads"), play: () => playUrl("/api/library?limit=5000", "Downloads"), menu: ownedMenu });
  list.push(...shownPlaylists().slice(0, 4).map((p) => ({ href: `#/my/${p.id}`, name: p.name, art: mosaic(p.covers, 160), play: () => playUrl(`/api/my/playlists/${encodeURIComponent(p.id)}`, p.name), menu: (a) => openListMenu(a, p.id) })));
  for (const s of feed ? feed.shelves.filter((x) => isMix(x) && x.items.length) : []) list.push({ href: `#/mix/${encodeURIComponent(s.id)}`, name: s.title, art: art(s.items[0], 160), play: () => playAll(wanted(s.items), s.title), menu: (a) => showMenu(a, mixItems(s)) });
  const most = PHONE() ? 6 : 8, per = PHONE() || view.clientWidth < 820 ? 2 : 4, n = Math.min(list.length, most);
  box.replaceChildren(...list.slice(0, n > per ? Math.floor(n / per) * per : n).map((x) => h("div", { class: "tile-row", "data-from": x.name, ...tap(() => { location.hash = x.href; }), oncontextmenu: onRight(x.menu) }, x.art, h("b", { text: x.name }), bars(),
    playButton(x.name, () => !!current() && P.from === x.name, x.play))));
  syncPlays();
  markFrom();
}
const songsIn = (d) => (Array.isArray(d) ? d : d.items.map((i) => i.track)).filter((t) => t.video_id);
// The menu of a list behind one address: Liked Songs and Downloads.
const urlMenu = (url, name, more = []) => (a) => {
  const then = (fn) => async () => { try { const l = songsIn(await api(url)); if (l.length) fn(l); else toast("No songs there yet"); } catch (err) { toast(plainError(err), true); } };
  showMenu(a, [["play", "Play", () => playUrl(url, name)], ["queue", "Add all to the queue", then(enqueueAll)], ...more.map(([ic, label, fn]) => [ic, label, then(fn)]), ["copy", "Copy song list", then((l) => copyText(songList(name, l), "Song list copied"))]]);
};
const likedMenu = (a) => urlMenu("/api/likes", "Liked Songs", [...only("download", ["download-simple", "Download all", (l) => downloadAll(l, "Liked Songs")])])(a), ownedMenu = urlMenu("/api/library?limit=5000", "Downloads");
async function playUrl(url, from) {
  const last = newChoice();
  try {
    const d = await api(url);
    if (!last()) return;
    const list = songsIn(d);
    if (list.length) playAll(list, from); else toast("No songs there yet");
  } catch (err) { if (last()) toast(err.message, true); }
}
// A mix: its first cover, with the mix's name on a dark foot beside a bar in the cover's colour.
function mixArt(s, size = 320) {
  const img = art(s.items[0], size), el = h("span", { class: "art mix" }, img, h("span", { class: "mix-name", text: s.title }));
  if (img.dataset.cover) hueOf(img, img.dataset.cover, (rgb) => { if (rgb) el.style.setProperty("--bar", css(rgb, 2.2)); });
  return el;
}
const mixCard = (s) => card({ title: s.title }, [], s.title, { picture: mixArt(s), sub: s.subtitle || "", go: `#/mix/${encodeURIComponent(s.id)}`, play: () => playAll(wanted(s.items), s.title), plays: () => !!current() && P.from === s.title, menu: (a) => showMenu(a, mixItems(s)) });
// A mix's menu, on its card, its shortcut and its page.
const mixItems = (s) => { const l = wanted(s.items).filter((t) => t.video_id); return [["play", "Play", () => playAll(l, s.title)], ["queue", "Add all to the queue", () => enqueueAll(l)], ...only("download", ["download-simple", "Download all", () => downloadAll(l, s.title)]), ["copy", "Copy song list", () => copyText(songList(s.title, l), "Song list copied")]]; };
const mixFacts = (s, list) => `${s.subtitle ? `${s.subtitle} · ` : ""}${songsAndTime(list)}`;
function quickPicks(s) {
  const list = s.items.filter((t) => t.video_id);
  return h("section", { class: "quick", "data-id": s.id }, sectionHead(s.title, s.subtitle, showAll(`#/mix/${encodeURIComponent(s.id)}`)),
    songs(list.slice(0, 9), { from: s.title, picks: true, album: false, head: false, end: (t) => h("span", { class: "time" }, h("span", { text: fmt(t.duration) }), bars()) }));
}
// Pull to refresh on Home: from the top of the page, drag down 70 px and let go.
let pullFrom = null;
view.addEventListener("touchstart", (e) => { pullFrom = PHONE() && view.scrollTop <= 0 && routeName() === "discover" ? e.touches[0].clientY : null; }, { passive: true });
view.addEventListener("touchend", (e) => {
  if (pullFrom != null && view.scrollTop <= 0 && e.changedTouches[0].clientY - pullFrom > 70) vHome(true);
  pullFrom = null;
}, { passive: true });
const routeName = () => location.hash.split("/")[1] || "discover";

// One of Home's shelves as a page: a mix, Quick picks, or any other row of songs.
function vMix(id) {
  const show = (feed) => {
    const s = feed.shelves.find((x) => x.id === id);
    if (!s) return view.replaceChildren(backButton("#/discover"), empty("music-notes", "This mix has changed", "Home picked new songs since you opened it.", h("a", { class: "pill primary", href: "#/discover" }, "Go to Home")));
    view.replaceChildren(...band({ kind: isMix(s) ? "Made for you" : "From Home", title: s.title, picture: isMix(s) ? mixArt(s, 600) : art(s.items[0], 600), tracks: s.items,
      meta: mixFacts(s, s.items), controls: [shuffleButton(), roundButton("queue", "Add all to the queue", () => enqueueAll(wanted(s.items))), moreButton(s.title, (a) => showMenu(a, mixItems(s)))] }), songs(s.items, { from: s.title, picks: true }));
  };
  const live = fresh(), asked = TOKEN, cached = feedNow();
  if (cached) return show(cached);
  view.replaceChildren(...loadingBand());
  askFeed().then((feed) => { if (TOKEN !== asked) return; swrWrite("feed", feed, true); if (live()) show(feed); }).catch((err) => { if (live()) view.replaceChildren(failed(err, () => vMix(id))); });
}
function enqueueAll(list) {
  if (jam.on) { const on = coming(); return jamAdd(list.filter((t) => !on.has(t.video_id))); }
  if (P.i < 0) return playList(list, 0);
  const n = addToQueue(list);
  toast(n ? `Added ${plural(n, "song")} to the queue` : "Already in the queue");
}
function downloadAll(list, label) {
  const items = list.filter((t) => !t.owned && t.video_id).map(songItem);
  if (items.length) download(items, label); else toast("Every song is already in your library");
}

// ---------- Search ----------
// One field: in the top bar, or at the top of the page on a phone. Results come as you type.
const SPOTIFY = /open\.spotify\.com\/|spotify:(playlist|album|track):/;
// What a YouTube Music (or YouTube) link opens: ["playlist", "album", "artist" or "song", its id], else null. The words Share
// copies before the link may come with it, and https:// may be missing.
function ytLink(q) {
  let u;
  q = q.trim().replace(/(^|\s)(?=((music|www|m)\.)?(youtube\.com|youtu\.be)\/\S+$)/i, "$1https://");
  try { u = new URL(/https?:\/\/\S+$/i.exec(q)[0]); } catch (e) { return null; }
  if (!/(^|\.)youtube\.com$|^youtu\.be$/.test(u.hostname)) return null;
  const [, at, page = ""] = u.pathname.split("/"), list = at === "browse" && page.startsWith("VL") ? page.slice(2) : u.searchParams.get("list");
  // A song link that also names a mix (watch?v=…&list=RD…) is a song, not a playlist; WL/LL need a signed-in account.
  const song = u.searchParams.get("v") || (u.hostname === "youtu.be" && at !== "playlist" ? at : "");
  if (song) return /^[\w-]{11}$/.test(song) ? ["song", song] : null;
  if (at === "browse" && /^MPRE[\w-]+$/.test(page)) return ["album", page];
  if (at === "channel" && /^UC[\w-]{22}$/.test(page)) return ["artist", page];
  return /^[\w-]{12,64}$/.test(list || "") ? ["playlist", list] : null;
}
const S = { q: "", kind: "all", source: "youtube" }, RECENT_KEY = "tapedeck.recent";
const SEARCH_KINDS = [["all", "All"], ["songs", "Songs"], ["albums", "Albums"], ["artists", "Artists"], ["playlists", "Playlists"]];
const field = $("#q"), searchBar = $("#searchbar"), qClear = $("#q-clear"), qKeys = $("#q-keys");  // kept: a phone's other pages have no field
let searchAbort = null, typing = null;
function recentSearches() {
  try {
    const r = JSON.parse(localStorage.getItem(RECENT_KEY) || "[]");
    return Array.isArray(r) ? r.filter((x) => typeof x === "string" && x).slice(0, 8) : [];
  } catch { return []; }
}
const saveRecent = (list) => { try { localStorage.setItem(RECENT_KEY, JSON.stringify(list.slice(0, 8))); } catch { /* private mode */ } };
function rememberSearch(q) {
  if (!q || SPOTIFY.test(q) || ytLink(q)) return;  // a pasted link is an import, not a search to repeat
  saveRecent([q, ...recentSearches().filter((x) => x.toLowerCase() !== q.toLowerCase())]);
}
function showField() {  // what was typed belongs to the Search page; elsewhere the field is empty and ready
  const on = routeName() === "search";
  if (document.activeElement !== field || !on) field.value = on ? S.q : "";
  qClear.hidden = !field.value;
  qKeys.hidden = !!field.value;
  searchBar.classList.toggle("on", on);
}
function searchFor(q, keep = true) {
  const far = /^\s*https:\/\/thebackrooms\.app\/listen\/(?:(jam)\/([A-Z2-9]{12})|playlist\/([\w-]{22}))\s*$/.exec(q);
  if (far) {  // from the Backrooms: open it, and leave the field, or Enter after pasting would search for nothing
    clearTimeout(typing);
    S.q = field.value = "";
    location.hash = far[1] ? `#/jam/br-${far[2]}` : `#/shared/br-${far[3]}`;
    field.blur();
    return showField();
  }
  S.q = q.trim();
  clearTimeout(typing);
  if (keep) rememberSearch(S.q);
  // keep is false while someone types: the field stays theirs, for a space at the end begins the next word.
  if (routeName() === "search") { if (keep) field.value = S.q; showField(); runSearch(); } else location.hash = "#/search";
}
searchBar.addEventListener("submit", (e) => { e.preventDefault(); if (PHONE()) field.blur(); searchFor(field.value); });
field.addEventListener("input", () => {
  qClear.hidden = !field.value;
  qKeys.hidden = !!field.value;
  clearTimeout(typing);
  typing = setTimeout(() => { if (field.value.trim() !== S.q || routeName() !== "search") searchFor(field.value, false); }, 250);
});
qClear.addEventListener("click", () => { field.value = ""; field.focus(); searchFor("", false); });
function focusSearch() {
  const go = () => { field.focus(); field.select(); };
  if (routeName() === "search" || !PHONE()) return go();
  window.addEventListener("hashchange", () => setTimeout(go), { once: true });  // a phone's field is on the Search page
  location.hash = "#/search";
}
let searchOut = null, searchTabs = null;
function vSearch() {
  fresh();
  searchTabs = tabs(SEARCH_KINDS, S.kind, (k) => { S.kind = k; searchTabs.select(k); runSearch(); }, { key: "search", label: "Show" });
  const source = tabs([["youtube", "YouTube"], ["spotify", "Spotify"]], S.source, (k) => { if (S.source === k) return; S.source = k; source.select(k); runSearch(); }, { look: "seg", key: "source", label: "Search source" });
  searchOut = h("div", { class: "results" });
  view.replaceChildren(...[PHONE() ? h("div", { class: "search-top" }, h("header", { class: "page-h" }, accountButton(), h("h1", { text: "Search" })), searchBar) : null,
    h("div", { class: "search-h" }, searchTabs, source), searchOut].filter(Boolean));
  showField();
  runSearch();
}
async function runSearch() {
  if (searchAbort) searchAbort.abort();
  const { signal } = (searchAbort = new AbortController());
  const out = searchOut, q = S.q, live = () => !signal.aborted && out.isConnected;
  view.classList.toggle("searching", !!q);
  if (!q) return searchStart(out);
  const [kind, id] = ytLink(q) || [];
  if (kind && kind !== "song") { S.q = ""; location.hash = `#/${kind}/${id}`; return; }  // cleared: Back returns to Search, not here again
  if (!out.childElementCount || out.querySelector(".search-start, .err")) out.replaceChildren(boneRows(4), boneShelf());
  out.classList.add("stale");
  try {
    if (kind) {
      const t = await api(`/api/track/${id}`, { signal });
      if (live()) out.replaceChildren(songs([t]));
      return;
    }
    if (SPOTIFY.test(q)) {
      const sp = await api(`/api/spotify?link=${encodeURIComponent(q)}`, { signal });
      if (!live()) return;
      out.replaceChildren(h("div", { class: "found-link" }, h("div", {}, h("h2", { text: sp.name }),
        h("p", { class: "muted", text: `${plural(sp.tracks.length, "song")}${sp.truncated ? " (the public page lists only the first 100)" : ""}. Each one is matched to YouTube Music on the server; songs without a confident match are skipped, never guessed.` })),
      allowed("download") ? h("button", { type: "button", class: "pill primary", onclick: () => download([{ spotify: q }], sp.name) }, icon("download-simple"), "Download all") : null), songs(sp.tracks, { from: sp.name }));
      return;
    }
    const got = await api(`/api/search?q=${encodeURIComponent(q)}&kind=${S.kind}&limit=30&source=${S.source}${includeVideos() ? "&videos=1" : ""}`, { signal });
    if (!live()) return;
    const none = () => empty("magnifying-glass", `No results found for “${q}”`, "Check the spelling, or use fewer or different words.");
    if (S.kind === "all") out.replaceChildren(...(Object.values(got || {}).some((l) => l && l.length) ? allResults(got, q) : [none()]));
    else out.replaceChildren(!got.length ? none() : S.kind === "songs" ? songs(got, { alone: true, from: q }) : grid(got.map((t) => card(t, got))));
  } catch (err) { if (live() && (!err || err.name !== "AbortError")) out.replaceChildren(failed(err, runSearch)); }
  finally { if (!signal.aborted) { out.classList.remove("stale"); out.onclick = () => rememberSearch(q); } }  // of what is on screen now
}
// The best match: the artist, unless the words are exactly a song's or an album's name.
function topResult({ songs: ss = [], albums = [], artists = [], playlists = [] }, q) {
  const is = (t) => t && t.title.trim().toLowerCase() === q.trim().toLowerCase();
  if (is(artists[0])) return artists[0];
  return [ss[0], albums[0]].find(is) || artists[0] || albums[0] || ss[0] || playlists[0];
}
function allResults(got, q) {
  const { songs: ss = [], albums = [], artists = [], playlists = [] } = got, top = topResult(got, q);
  const kind = { artist: "Artist", album: "Album", playlist: "Playlist" }[top.kind] || "Song", to = hrefOf(top);
  const start = () => (to ? playThing(top) : playList([top], 0, q));
  const best = h("section", { class: "top-one" }, sectionHead("Top result"), h("div", { class: "top-card", ...tap(() => { if (to) location.hash = to; else start(); }), oncontextmenu: onRight((a) => openMenu(a, top)) },
    art(top, 240, top.kind === "artist" ? "round" : ""), h("b", { text: top.title }), h("span", { text: [kind, top.kind === "artist" ? "" : artistsOf(top)].filter(Boolean).join(" · ") }), playButton(top.title, () => (to ? !!current() && P.from === top.title : isNow(top)), start)));
  const more = h("button", { type: "button", class: "more-link", onclick: () => { S.kind = "songs"; searchTabs.select("songs"); view.scrollTop = 0; runSearch(); } }, "Show all");
  return [h("div", { class: "top-row" }, best, ss.length ? h("section", {}, sectionHead("Songs", "", more), songs(ss.slice(0, 4), { alone: true, from: q, album: false, head: false })) : null),
    ...[["Artists", artists], ["Albums", albums], ["Playlists", playlists]].filter(([, l]) => l.length).map(([title, items]) => shelf({ title, items }))];
}
// Nothing typed yet: what you looked for lately, and the artists you play most.
function searchStart(out) {
  out.classList.remove("stale");
  out.onclick = null;
  const r = recentSearches();
  out.replaceChildren(h("div", { class: "search-start" }, ...[
    r.length ? h("section", {}, sectionHead("Recent searches", "", h("button", { type: "button", class: "more-link", onclick: () => { saveRecent([]); searchStart(out); } }, "Clear")),
      h("div", { class: "recent" }, r.map((q) => h("div", { class: "recent-q", ...tap(() => searchFor(q)) }, icon("clock-counter-clockwise"), h("b", { text: q }),
        h("button", { type: "button", class: "ico small", title: "Remove", "aria-label": `Remove ${q} from recent searches`, onclick: (e) => { e.stopPropagation(); saveRecent(recentSearches().filter((x) => x !== q)); searchStart(out); } }, icon("x")))))) : null,
    LIB.artists.length ? shelf({ title: "Your top artists", items: LIB.artists }) : null,
    r.length || LIB.artists.length ? null : empty("magnifying-glass", "Search for music", "Songs, albums, artists and playlists."),
    h("p", { class: "search-note" }, icon("link"), "You can paste a YouTube Music or Spotify link too.")].filter(Boolean)));
}

// ---------- albums, playlists, artists ----------
async function vDetail(kind, id) {
  return showing(`${kind}:${id}`, `/api/${kind}/${encodeURIComponent(id)}`, (d) => (kind === "artist" ? drawArtist(d, id) : drawDetail(kind, d, id)), loadingBand(), () => vDetail(kind, id));
}
function drawDetail(kind, d, id) {
  const tracks = d.tracks || [], title = d.title || d.name || "", album = kind === "album";
  const by = (tracks.find((t) => t.artist_id) || {}).artist_id, names = (d.artists || []).join(", ");
  const items = [album ? { album_id: id } : { playlist_id: id }], get = () => download(items, title);
  const meta = album ? [linked(by && `#/artist/${by}`, names, "strong"), [names ? "" : null, d.year, songsAndTime(tracks)].filter((x) => x != null && x !== undefined).join(" · ")] : [names ? h("span", { class: "strong", text: names }) : null, `${names ? " · " : ""}${songsAndTime(tracks)}`];
  const what = { kind, title, artists: d.artists || [], artist_id: by, album_id: album ? id : null, playlist_id: album ? null : id };
  view.replaceChildren(...band({ kind: album ? "Album" : "Playlist", title, picture: art(d, 600, "", true), tracks, meta,
    controls: [shuffleButton(), ...only("download", roundButton("download-simple", `Download ${kind}`, get)), moreButton(title, (a) => openMenu(a, what, [], tracks))],
    notes: d.truncated ? [h("p", { class: "note muted", text: "Spotify shows only the first 100 songs to apps without an account." })] : [] }),
  tracks.length ? songs(tracks, { from: title, covers: !album, album: !album }) : empty("music-notes", "No songs here"));
}
function drawArtist(d, id) {
  const list = d.songs || d.tracks || [], title = d.title || d.name || "";
  const popular = h("div", {}), draw = (n) => popular.replaceChildren(songs(list.slice(0, n), { from: title, artists: false, time: list.some((t) => t.duration), head: false }),
    ...(list.length > 5 ? [h("button", { type: "button", class: "more-link see", onclick: () => draw(n > 5 ? 5 : 10) }, n > 5 ? "Show less" : "See more")] : []));
  draw(5);
  view.replaceChildren(...band({ kind: "Artist", title, cls: "artist", picture: art(d, 1200, "", true), tracks: list,
    controls: [shuffleButton(), list.length ? roundButton("radio", "Start radio", () => startRadio(list[0])) : null,
      moreButton(title, (a) => openMenu(a, { kind: "artist", title, artist_id: id, artists: [] }, [], list))] }),
  ...(list.length ? [h("section", { class: "popular" }, sectionHead("Popular"), popular)] : []),
  ...[["Albums", d.albums], ["Singles and EPs", d.singles], ["Fans also like", d.related]].filter(([, l]) => l && l.length).map(([label, items]) => shelf({ title: label, items })),
  ...([list, d.albums, d.singles, d.related].some((l) => l && l.length) ? [] : [empty("music-notes", "No songs here")]));
}

// The menu of one of your playlists, or one shared with you. b: the page's three dots, when that page is open.
const RENAME = { id: null };  // chosen away from the page: it opens, then its title turns into the field
function listItems(d, id, b = null) {
  const tracks = d.items.map((i) => i.track), mine = !d.role || d.role === "owner", open = openPlaylistId() === id;
  return [["play", "Play", () => playAll(tracks.filter((t) => t.video_id), d.name)], ["queue", "Add all to the queue", () => enqueueAll(tracks)], ...only("download", ["download-simple", "Download all", () => downloadAll(tracks, d.name)]), ["copy", "Copy song list", () => copyText(songList(d.name, tracks), "Song list copied")], "hr",
    ...(mine ? [...only("social", ["export", "Share", () => openShare(id, d.name)]), ["pencil-simple", "Rename", () => { if (open) return renameHere(id, d.name, () => { loadPlaylists(); vMyPlaylist(id, true); }); RENAME.id = id; location.hash = `#/my/${id}`; }],
      ["trash", "Delete playlist", async () => { if (open && b && b.isConnected) return askDelete({ id, name: d.name }, b); if (await ask(`Delete ${d.name}?`, "You have 5 seconds to undo it.", "Delete")) deletePlaylist({ id, name: d.name }); }, { danger: true }]] : [["x", "Remove from your library", () => leavePlaylist(d), { danger: true }]])];
}
async function openListMenu(anchor, id) {
  closeMenu();  // another list's menu does not stay up while this one's songs are asked for
  try { const d = await api(`/api/my/playlists/${encodeURIComponent(id)}`); showMenu(anchor, listItems(d, id)); } catch (err) { toast(plainError(err), true); }
}

// One of your own playlists, or one shared with you. quiet: redraw in place (after a remove or a rename).
// look: nothing was changed here, so the redraw can wait.
async function vMyPlaylist(id, quiet = false, look = !quiet) {
  if (quiet && openPlaylistId() !== id) return;  // they went to another page while the change was saved
  const live = fresh(), asked = TOKEN, key = `my:${id}`, old = swrRead(key);
  const again = () => { loadPlaylists(); vMyPlaylist(id, true); };
  const lookAgain = () => setTimeout(() => { if (live()) vMyPlaylist(id, true, true); }, 1500);
  const draw = (d) => {
    const tracks = d.items.map((i) => i.track), mine = !d.role || d.role === "owner", canEdit = d.role !== "viewer";
    const dropItem = (item) => async () => {
      try { await api(`/api/playlists/${encodeURIComponent(id)}/items/${item.id}`, { method: "DELETE" }); toast(`Removed from ${d.name}`); again(); } catch (err) { toast(err.message, true); }
    };
    const covers = [...new Set(tracks.map((t) => t.cover).filter(Boolean))];
    const notes = [], missed = d.missed || [];
    if (d.state === "importing") notes.push(h("p", { class: "note muted", text: "Still bringing in songs…" }));
    else {
      // Retry fills up this same playlist. One that came out of an export has no link to read again.
      const canRetry = d.source_url && !d.source_url.startsWith("export:") && allowed("import");
      const retry = async () => { await api("/api/my/playlists/import", { method: "POST", body: { link: d.source_url, into: id } }); again(); };
      if (d.state === "failed") notes.push(h("p", { class: "note muted", text: "Import stopped." }, ...(canRetry ? [" ", act("", "Retry", retry)] : [])));
      if (missed.length) notes.push(h("details", { class: "note muted" }, h("summary", { text: `${plural(missed.length, "song")} ${missed.length === 1 ? "wasn't" : "weren't"} found on YouTube Music` }), h("ul", { class: "imp-miss" }, missed.map((m) => h("li", { text: m })))));
    }
    view.replaceChildren(...band({ kind: mine ? (d.shared ? "Shared playlist" : "Playlist") : d.role === "editor" ? "Playlist you can edit" : "Shared playlist", title: d.name, picture: covers.length >= 4 ? mosaic(covers, 600) : art({ cover: covers[0] }, 600), tracks,
      meta: [mine ? null : byLine(d.by), `${mine ? "" : " · "}${songsAndTime(tracks)}`],
      controls: [tracks.length > 1 ? shuffleButton() : null, mine ? (allowed("social") ? roundButton("export", d.shared ? "Shared" : "Share", () => openShare(id, d.name)) : null) : roundButton("copy", "Save a copy", () => copyJoined(d)), moreButton(d.name, (a, b = a) => showMenu(a, listItems(d, id, b)))],
      notes }),
    tracks.length ? songs(tracks, { from: d.name, extra: (t, i) => (canEdit ? [["trash", "Remove from this playlist", dropItem(d.items[i])]] : []), by: d.shared ? (i) => d.items[i].added_by || d.by : null })
      : empty("music-notes", "No songs yet", canEdit ? "Press + on any song, or right-click it, to add it here." : "", canEdit ? fillButton("search") : null));
    if (d.state === "importing") lookAgain();
    if (RENAME.id === id && mine) { RENAME.id = null; renameHere(id, d.name, again); }
  };
  if (!quiet) { if (old) draw(old); else view.replaceChildren(...loadingBand()); loadPlaylists(); }
  try {
    const d = await api(`/api/my/playlists/${encodeURIComponent(id)}`);
    if (TOKEN !== asked) return;
    const same = !quiet && old && JSON.stringify(old) === JSON.stringify(d);
    swrWrite(key, d);
    if (!live() || same) return;
    if (look && view.querySelector(".title-edit, .del-pill")) lookAgain();  // the name is being typed, or Delete held
    else draw(d);
  } catch (err) {
    if (!live()) return;
    if (!old || !look || err.status === 404) view.replaceChildren(backButton("#/library"), failed(err, () => vMyPlaylist(id)));
    else if (quiet) lookAgain();  // one look at a running import failed: the page stays, and the next one may get through
  }
}
// The name turns into a field in its own place: Enter saves, Escape leaves it as it was.
function renameHere(id, name, done) {
  const title = view.querySelector(".band h1");
  editTitle(title, name, "Playlist name", async (v) => { await api(`/api/my/playlists/${encodeURIComponent(id)}`, { method: "PUT", body: { name: v } }); done(); });
}
function editTitle(title, now, label, save) {
  const input = h("input", { type: "text", class: "field title-field", maxlength: 100, required: true, "aria-label": label, autocomplete: "off" });
  input.value = now;
  const back = () => form.replaceWith(title);
  const form = h("form", { class: "title-edit", onsubmit: async (e) => {
    e.preventDefault();
    const v = input.value.trim();
    if (!v || v === now) return back();
    try { await save(v); } catch (err) { toast(err.message, true); }
  }, onkeydown: (e) => { if (e.key === "Escape") { e.stopPropagation(); back(); } } }, input, h("button", { type: "submit", class: "pill primary" }, "Save"), h("button", { type: "button", class: "pill ghost", onclick: back }, "Cancel"));
  title.replaceWith(form);
  input.focus();
  input.select();
}

// ---------- Liked Songs, Downloads, Listening history, and Your Library as a page ----------
const songsHere = () => [...view.querySelectorAll(".song")].map((el) => el.track);  // without the ones that left since the page was drawn
const noLikes = () => view.replaceChildren(backButton("#/library"), empty("heart", "Songs you like will appear here", "Press the heart on any song.", fillButton("mix")));
function vLikes() {
  return showing("likes", askLikes, (rows) => {
    if (!rows.length) return noLikes();
    view.replaceChildren(...band({ kind: "Playlist", title: "Liked Songs", picture: tile("heart", "liked"), tint: "#4f3a94", tracks: rows, left: songsHere, meta: songsAndTime(rows),
      controls: [shuffleButton(), ...only("download", roundButton("download-simple", "Download all", () => downloadAll(songsHere(), "Liked Songs")))] }), songs(rows, { from: "Liked Songs", left: songsHere, time: rows.some((t) => t.duration) }));
  }, loadingBand(), vLikes, (all) => all.filter(isLiked));  // the answer may be from before an unlike
}
function vLibrary() {
  return showing("owned", "/api/library?limit=5000", (rows) => {
    const tracks = rows.map((r) => ({ ...r, kind: "song", owned: true }));
    view.replaceChildren(...band({ kind: "On your server", title: "Downloads", picture: tile("download-simple", "downloads"), tint: "#1d5c48", tracks, meta: tracks.length ? `${songsAndTime(tracks)} in your music folder` : "",
      controls: [tracks.length ? shuffleButton() : null, roundButton("list-checks", "Download activity", () => { location.hash = "#/activity"; })] }),
    tracks.length ? songs(tracks, { from: "Downloads", time: tracks.some((t) => t.duration) }) : empty("download-simple", "Nothing downloaded yet", "Songs you download are kept in your music folder and play without the internet.", fillButton("link")));
  }, loadingBand(), vLibrary);
}
function vCollection(filter = null) {
  fresh();
  if (filter) LIB.filter = filter;
  view.replaceChildren(h("header", { class: "page-h" }, accountButton(), h("h1", { text: "Your Library" }), h("span", { class: "gap" }),
    h("button", { type: "button", class: "ico", "aria-label": "Create or import", "data-menu": true, "data-add": true, onclick: (e) => { e.stopPropagation(); showMenu(e.currentTarget, createItems()); } }, icon("plus"))),
  h("div", { class: "lib-page" }, h("div", { class: "lib-chips" }), h("nav", { class: "lib-list", "aria-label": "Your Library" })));
  renderLibrary();
}
// History: your plays, newest first, grouped by local day.
const dayOf = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
function dayLabel(d) {
  const diff = Math.round((dayOf(new Date()) - dayOf(d)) / 86400000);
  return diff === 0 ? "Today" : diff === 1 ? "Yesterday" : d.toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "short" });
}
async function vHistory() {
  const live = fresh();
  const clear = pillButton("Clear history", async () => {
    if (!await ask("Clear your listening history?", "Likes stay, and Genius rebuilds from what is left.", "Clear history")) return;
    try { await api("/api/history", { method: "DELETE" }); dropPlays(); toast("Listening history cleared"); if (live()) vHistory(); }
    catch (err) { toast(err.message, true); }
  }, "ghost");
  const head = pageHead("Listening history", { sub: "Genius learns from what you play", tools: [clear] });
  view.replaceChildren(...loadingRows(head));
  try {
    // Plays only, and back-to-back plays of one song as one row. Its Remove deletes all of them, each with the finish or skip
    // that ended it (newest first, so that one comes before its play).
    const rows = [], ends = new Map();
    for (const r of await api("/api/history?limit=200")) {
      if (r.event === "finish" || r.event === "skip") ends.set(r.video_id, [...(ends.get(r.video_id) || []), r.id]);
      if (r.event !== "play" || !r.video_id) continue;
      const last = rows[rows.length - 1], ids = [...(ends.get(r.video_id) || []), r.id];
      ends.delete(r.video_id);
      if (last && last.video_id === r.video_id && dayOf(new Date(last.ts * 1000)) === dayOf(new Date(r.ts * 1000))) last.ids.push(...ids);
      else rows.push({ ...r, ids });
    }
    if (!live()) return;
    clear.hidden = !rows.length;
    if (!rows.length) { view.replaceChildren(head, empty("clock-counter-clockwise", "Nothing played yet", "Songs you play show up here, grouped by day.", fillButton("mix"))); return; }
    const days = new Map();
    for (const r of rows) { const k = dayLabel(new Date(r.ts * 1000)); if (!days.has(k)) days.set(k, []); days.get(k).push(r); }
    const time = (r) => { const d = new Date(r.ts * 1000); return `${d.getHours()}:${String(d.getMinutes()).padStart(2, "0")}`; };
    const forget = (r) => async () => {
      try { for (const hid of r.ids) await api(`/api/history/${hid}`, { method: "DELETE" }); dropPlays(); toast(`Removed ${r.title} from history`); if (live()) vHistory(); } catch (err) { toast(err.message, true); }
    };
    view.replaceChildren(head, ...[...days].map(([day, list]) => {
      const tracks = list.map((r) => ({ title: r.title, artists: r.artists, album: r.album, album_id: r.album_id, artist_id: r.artist_id, video_id: r.video_id, cover: r.cover, kind: "song" }));
      return h("section", { class: "day" }, h("h2", { class: "day-h", text: day }), songs(tracks, { alone: true, from: "Listening history", head: false, extra: (t, i) => [["trash", "Remove from history", forget(list[i])]], end: (t, i) => h("span", { class: "time", text: time(list[i]) }) }));
    }));
  } catch (err) { if (live()) view.replaceChildren(head, failed(err, vHistory)); }
}

// ---------- Activity: downloads into the music folder ----------
const running = (jobs) => jobs.filter((j) => j.status === "queued" || j.status === "running");
const when = (iso) => { const d = new Date(iso); return Number.isNaN(d.getTime()) ? "" : `${d.toLocaleDateString(undefined, { day: "numeric", month: "short" })}, ${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`; };
let activityTimer = null;
async function vActivity() {
  const live = fresh();
  clearTimeout(activityTimer);
  const head = pageHead("Activity", { sub: "Downloads into your music folder", tools: [pillButton("Refresh", () => vActivity(), "ghost")] });
  if (!view.querySelector(".jobs")) view.replaceChildren(...loadingRows(head));
  try {
    const [jobs] = await Promise.all([api("/api/jobs?limit=50"), ME || loadMe()]);  // the rows say which downloads are yours
    if (!live()) return;
    const run = running(jobs), rest = jobs.filter((j) => !run.includes(j));
    view.replaceChildren(head, h("div", { class: "jobs" }, ...(jobs.length ? [...(run.length ? [sect("Running", "", box(...run.map(jobRow)))] : []), ...(rest.length ? [sect("Finished", "Undo removes exactly the files a download added.", box(...rest.map(jobRow)))] : [])]
      : [empty("list-checks", "No downloads yet", "Downloads you or an agent start show up here.", fillButton("search"))])));
    if (run.length) activityTimer = setTimeout(() => live() && vActivity(), 3000);
  } catch (err) { if (live()) view.replaceChildren(head, failed(err, vActivity)); }
}
function jobRow(j) {
  const run = j.status === "queued" || j.status === "running", ic = run ? "download-simple" : j.status === "failed" ? "warning" : j.status === "undone" ? "arrow-counter-clockwise" : "check-circle";
  const done = run ? (j.total ? `${j.done || 0} of ${j.total} songs` : j.status === "queued" ? "waiting" : "starting") : `${plural(j.done || 0, "song")}${j.failed ? `, ${j.failed} failed` : j.status === "undone" ? ", undone" : ""}`;
  const row = setRow(ic, j.label || "Download", [j.actor === "agent" ? "An agent" : ME && j.actor && j.actor !== ME.account ? j.actor : "You", when(j.created), done].filter(Boolean).join(" · "),
    run && j.total ? meter((j.done || 0) / j.total) : null, !run && j.added ? pillButton("Undo", () => undo(j), "ghost") : null);
  row.title = j.error || "";
  row.classList.add(j.status);
  return row;
}
const meter = (share, full = false) => h("span", { class: `meter${full ? " full" : ""}`, role: "img", "aria-label": `${Math.round(share * 100)}%` }, h("i", { style: `width:${clamp(share) * 100}%` }));
async function undo(j) {
  if (!await ask(`Undo ${j.label || "this download"}?`, `Deletes the ${plural(j.added, "file")} it added to your library.`, "Delete files")) return;
  try { const r = await api(`/api/jobs/${j.id}/undo`, { method: "POST" }); toast(`Removed ${plural(r.removed, "file")}`); loadLibrary(); if (routeName() === "activity") vActivity(); }
  catch (err) { toast(err.message, true); }
}
let busyTimer = null, lastBusyAt = 0;
async function pollBusy(force = false) {
  const now = Date.now();
  if (!force && now - lastBusyAt < 15000) return;
  lastBusyAt = now;
  clearTimeout(busyTimer);
  const asked = TOKEN;
  try {
    const n = running(await api("/api/jobs?limit=20")).length;
    if (TOKEN !== asked) return;
    if (!n && !$("#busy").hidden) loadLibrary();  // the last download is over
    $("#busy").hidden = $("#tab-badge").hidden = !n;  // downloads running: one quiet icon, and nothing when there are none
    $("#tab-badge").textContent = n || "";
    if (n) busyTimer = setTimeout(() => pollBusy(true), 4000);
  } catch { /* the badge is best-effort */ }
}

// ---------- your data, as a file ----------
async function downloadExport() {
  try {
    const res = await fetch("/api/export", { headers: { Authorization: `Bearer ${TOKEN}` }, cache: "no-store" });
    if (res.status === 401) { signOut(); return; }
    if (!res.ok) { const d = await res.json().catch(() => ({})); throw new Error(d.error || `HTTP ${res.status}`); }
    const blob = await res.blob();
    const disp = res.headers.get("content-disposition") || "";
    const m = disp.match(/filename="([^"]+)"/);
    const filename = m ? m[1] : "tapedeck-export.json";
    const url = URL.createObjectURL(blob);
    const a = h("a", { href: url, download: filename });
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    toast("Exported your data");
  } catch (err) { toast(err.message, true); }
}

function twoClickButton(label, confirmLabel, cls, iconName, onConfirm) {
  let armed = false, timer = null;
  const btn = h("button", { type: "button", class: cls, onclick: async () => {
    if (!armed) {
      armed = true;
      btn.setAttribute("data-armed", "");
      btn.lastChild.textContent = confirmLabel;
      timer = setTimeout(() => { armed = false; btn.removeAttribute("data-armed"); btn.lastChild.textContent = label; }, 5000);
      return;
    }
    clearTimeout(timer);
    armed = false;
    btn.removeAttribute("data-armed");
    btn.disabled = true;
    try { await onConfirm(); }
    finally { btn.disabled = false; btn.lastChild.textContent = label; }
  } }, icon(iconName), h("span", { text: label }));
  return btn;
}

// ---------- QR codes ----------
// qrcode.js (qrcode-generator 2.0.4, MIT) loads only when a code is made.
let qrLib = null;
function loadQr() {
  qrLib = qrLib || new Promise((resolve, reject) => document.head.append(h("script", { src: "qrcode.js",
    onload: () => resolve(window.qrcode), onerror: () => { qrLib = null; reject(new Error("Could not load the QR code")); } })));
  return qrLib;
}
function qrSvg(qrcode, text) {
  const q = qrcode(0, "M");
  q.addData(text, "Byte");
  q.make();
  const n = q.getModuleCount(), quiet = 4, size = n + quiet * 2, NS = "http://www.w3.org/2000/svg";
  let d = "";
  for (let r = 0; r < n; r++) for (let c = 0; c < n; c++) if (q.isDark(r, c)) d += `M${c + quiet} ${r + quiet}h1v1h-1z`;
  const svg = document.createElementNS(NS, "svg"), bg = document.createElementNS(NS, "rect"), dots = document.createElementNS(NS, "path");
  for (const [k, v] of [["viewBox", `0 0 ${size} ${size}`], ["class", "pair-qr"], ["role", "img"], ["aria-label", "Pairing code for the Tapedeck phone app"], ["shape-rendering", "crispEdges"]]) svg.setAttribute(k, v);
  for (const [k, v] of [["width", size], ["height", size], ["fill", "#fff"]]) bg.setAttribute(k, v);
  dots.setAttribute("d", d);
  dots.setAttribute("fill", "#000");
  svg.append(bg, dots);
  return svg;
}
// ---------- Listen anywhere (help) ----------
// The Mac app does the setup (Tapedeck menu › Listen Anywhere…); this page explains it to the phone in hand. For any other
// server it says how to set up Tailscale by hand.
// A *.ts.net address (Tailscale Serve) and one in 100.64.0.0/10 (Tailscale's own) work away from home. A name can lead anywhere.
function anywhereParts() {
  const at = location.hostname, mac = HOST === "mac", computer = mac ? "Mac" : "computer";
  const port = location.protocol === "http:" ? location.port : 4540;  // of an https address it is a proxy's, not Tapedeck's
  const viaTs = /\.ts\.net$|^100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])(\.\d+){2}$/.test(at);
  const home = /\.local$|^(10|172\.(1[6-9]|2\d|3[01])|192\.168)(\.\d+)+$/.test(at);
  const status = viaTs
    ? h("p", { class: "aw-ok" }, icon("check-circle"), " You're connected through Tailscale. This address works anywhere your phone has internet.")
    : home ? h("p", { class: "aw-home" }, icon("wifi-high"), " You're on your home network. This address only works at home.") : null;
  const steps = (items) => h("ol", { class: "aw-steps" }, items.map((t) => h("li", { text: t })));
  return [
    status,
    h("p", { text: `Tapedeck runs on your own ${computer}, not on our servers. That's why there are no ads and no Tapedeck account. To play it away from home (at work, in the car, on cellular), your phone needs a private line to that ${computer}. An app called Tailscale makes that line. You sign in to Tailscale, not to us.` }),
    h("h3", { text: mac ? "On your Mac" : "On the computer that runs Tapedeck" }),
    steps(mac ? ["Open Tapedeck.", "In the menu bar, choose Tapedeck › Listen Anywhere…", "Follow the steps. It shows a code for your phone at the end."]
      : ["Install Tailscale from tailscale.com/download and sign in.", "Write down the address Tailscale gives the computer. It starts with 100."]),
    h("h3", { text: "On your phone" }),
    h("ol", { class: "aw-steps" },
      h("li", {}, "Install Tailscale from the ", h("a", { href: "https://apps.apple.com/us/app/tailscale/id1470499037", target: "_blank", rel: "noopener", text: "App Store" }),
        " or ", h("a", { href: "https://play.google.com/store/apps/details?id=com.tailscale.ipn", target: "_blank", rel: "noopener", text: "Google Play" }), "."),
      [`Sign in with the same account as on your ${computer}.`, mac ? "Scan the code the Mac shows, or open the https:// address it gives you."
        : `Open http://100.101.102.103${port && `:${port}`}, with your computer's address in place of 100.101.102.103.`, "Add it to your Home Screen: in Safari tap Share › Add to Home Screen. Tapedeck then opens like an app."].map((t) => h("li", { text: t }))),
    h("h3", { text: "If it stops working" }),
    h("p", { text: `Your ${computer} has to be on and awake, and Tailscale has to be on, both on the ${computer} and on your phone.${mac ? " On the Mac, Listen Anywhere › Check shows what's wrong, with one button to fix each thing." : ""}` }),
  ];
}
function vAnywhere() {
  view.replaceChildren(pageHead("Listen anywhere", { back: "#/settings" }), h("div", { class: "prose" }, ...anywhereParts()));
}

// ---------- Bring your library: a Spotify, Apple Music or YouTube Music account export ----------
const IMPORT_GUIDE = [
  { name: "Spotify", link: "https://www.spotify.com/account/privacy/", linkText: "Spotify privacy settings",
    steps: ["Open your Spotify privacy settings and sign in.", "Under Download your data, tick Account data (and Extended streaming history, if you want your listening history too) and ask for it.",
      "Spotify emails you a link. It can take up to 5 days.", "Download the zip and drop it here."] },
  { name: "Apple Music", link: "https://privacy.apple.com/", linkText: "Apple Data and Privacy",
    steps: ["Fastest, on a Mac: open Music, choose File > Library > Export Library, and drop the Library.xml file here.",
      "Or: on Apple Data and Privacy, ask for a copy of your data and pick Apple Media Services information.",
      "Apple emails you when it is ready. It can take up to 7 days.", "Download the zip and drop it here."] },
  { name: "YouTube Music", link: "https://takeout.google.com/", linkText: "Google Takeout",
    steps: ["Open Google Takeout. Click Deselect all, then tick YouTube and YouTube Music.",
      "Under All YouTube data included, keep music library, playlists and subscriptions. Untick videos to keep the file small.",
      "Google emails you a link. It can take hours or days.", "Download the zip and drop it here."] },
];
// Files a browser picks out of an unpacked export folder: the library files, never play history or videos.
// Spotify's listening history is kept (it counts in your Wrapped); other services' play history and videos are not.
const IMPORT_SKIP = /(watch-history|search-history|play activity|container activity|comments|live chats)/i;
const IMPORT_FILE_MAX = 50 * 1024 * 1024, IMPORT_SEND_MAX = 140 * 1024 * 1024, IMPORT_FILES_MAX = 20000;
const IMPORT_ZIP_MAX = 4 * 1024 ** 3;  // the server's limit for one zip
let importSending = false;  // one upload at a time, across visits to the page
// The skip words are matched inside the export only: the chosen folder's own name ("my comments export") hides nothing.
const insidePath = (f) => (f.webkitRelativePath && f.webkitRelativePath.includes("/") ? f.webkitRelativePath.split("/").slice(1).join("/") : f.name);
const libraryLike = (f) => /\.(json|csv|xml|txt|zip)$/i.test(f.name) && !IMPORT_SKIP.test(insidePath(f));
const wantedFile = (f) => libraryLike(f) && f.size <= IMPORT_FILE_MAX;
const base64 = async (f) => {  // bytes that must arrive exactly: zips inside an export, UTF-16 text exports
  const bytes = new Uint8Array(await f.arrayBuffer());
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(bin);
};
const n = (x) => Number(x || 0).toLocaleString();

// What a folder upload sends, decided from names and sizes only, before any file is read.
function planExport(files) {
  if (files.length > IMPORT_FILES_MAX) throw new Error("That folder has too many files to be a music export. Choose the folder your music service sent you.");
  const picked = files.filter(wantedFile);
  const skipped = files.filter((f) => libraryLike(f) && f.size > IMPORT_FILE_MAX).map((f) => f.webkitRelativePath || f.name);
  if (!picked.length && skipped.length) throw new Error(`${skipped.join(", ")}: too large to send like this. Choose the zip your music service sent you, or zip the file and choose that.`);
  if (!picked.length) throw new Error("No library files in that folder. Choose the folder or zip your music service sent you.");
  const size = picked.reduce((a, f) => a + f.size, 0);
  if (size > IMPORT_SEND_MAX) throw new Error("Those files are too large to be a music library. Choose the zip your music service sent you instead.");
  return { picked, skipped };
}

async function sendExport(files) {
  let res, skipped = [];
  if (files.length === 1 && /\.zip$/i.test(files[0].name)) {
    if (files[0].size > IMPORT_ZIP_MAX) throw new Error("That file is larger than 4 GB. In Google Takeout, untick videos and export again.");
    res = await fetch("/api/my/import", { method: "POST", body: files[0], headers: { Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/zip" } });
  } else {
    const plan = planExport(files);
    skipped = plan.skipped;
    const out = {}, raw = {}, zips = {};
    for (const f of plan.picked) {
      const path = f.webkitRelativePath || f.name;
      if (/\.zip$/i.test(f.name)) zips[path] = await base64(f);
      else if (/\.txt$/i.test(f.name)) raw[path] = await base64(f);  // the Music app writes these in UTF-16
      else out[path] = await f.text();
    }
    res = await fetch("/api/my/import", { method: "POST", body: JSON.stringify({ files: out, raw, zips }), headers: { Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/json" } });
  }
  if (res.status === 401) { signOut(); throw new Error("Signed out"); }
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
  return { job: data, skipped };
}

// Every file in a dropped folder (drag and drop gives entries, not files).
async function droppedFiles(dt) {
  const entries = [...dt.items].map((i) => i.webkitGetAsEntry && i.webkitGetAsEntry()).filter(Boolean);
  if (!entries.some((e) => e.isDirectory)) return [...dt.files];
  const out = [];
  async function walk(entry, path, depth = 0) {
    if (out.length > IMPORT_FILES_MAX || depth > 12) throw new Error("That folder has too many files to be a music export. Choose the folder your music service sent you.");
    if (entry.isFile) {
      const f = await new Promise((ok, bad) => entry.file(ok, bad));
      Object.defineProperty(f, "webkitRelativePath", { value: path + f.name });
      out.push(f);
    } else if (entry.isDirectory) {
      const reader = entry.createReader();
      for (;;) {
        const batch = await new Promise((ok, bad) => reader.readEntries(ok, bad));
        if (!batch.length) break;
        for (const e of batch) await walk(e, `${path}${entry.name}/`, depth + 1);
      }
    }
  }
  for (const e of entries) await walk(e, "");
  return out;
}

function importProgress(job) {
  const songs = job.songs.total + job.likes.total, doneSongs = job.songs.done + job.likes.done;
  const pct = job.total ? Math.round((job.done / job.total) * 100) : 0;
  if (job.state === "matching") {
    const what = doneSongs < songs ? `Matching ${n(doneSongs)} of ${n(songs)} songs` : `Finding ${n(job.artists.done)} of ${n(job.artists.total)} artists`;
    return h("div", { class: "imp-run", role: "status" }, h("b", { text: what }),
      h("div", { class: "imp-bar" }, h("span", { style: `width:${pct}%` })),
      h("p", { class: "muted", text: "This runs on the server. You can close this page; it keeps going, even after a restart." }));
  }
  const failed = job.state === "failed";
  const lines = [
    job.playlists ? `${n(job.playlists)} playlist${job.playlists === 1 ? "" : "s"}, ${n(job.songs.matched)} of ${n(job.songs.total)} songs found` : null,
    job.likes.total ? `${n(job.likes.matched)} of ${n(job.likes.total)} liked songs found, ${n(job.likes.added)} new likes` : null,
    job.history && job.history.added ? `${n(job.history.added)} plays from your Spotify history, now counted in your Wrapped` : null,
    job.history && job.history.plays && !job.history.added ? `Your Spotify history (${n(job.history.plays)} plays) was already here` : null,
    job.artists.total ? `${n(job.artists.matched)} of ${n(job.artists.total)} artists found. They shape your Home page.` : null,
  ].filter(Boolean);
  const missed = job.missed || [];
  return h("div", { class: "imp-sum", role: "status" },
    h("b", {}, icon(failed ? "warning" : "check-circle"), failed ? ` Stopped. ${job.error || ""}` : " Done."),
    h("ul", {}, lines.map((l) => h("li", { text: l }))),
    job.missed_count ? h("details", {}, h("summary", { text: `${n(job.missed_count)} not found on YouTube Music` }),
      h("ul", { class: "imp-miss" }, missed.map((m) => h("li", { text: m }))),
      job.missed_count > missed.length ? h("p", { class: "muted", text: `and ${n(job.missed_count - missed.length)} more` }) : null) : null,
    h("p", { class: "muted", text: "Importing the same export again adds only what is new." }));
}

let importTimer = null;
async function importView() {
  clearTimeout(importTimer);
  const live = fresh(), asked = TOKEN;
  const status = h("div", { class: "imp-status" });
  const note = h("p", { class: "muted imp-note", hidden: true });  // what an upload left out; progress polls don't touch it
  const zipIn = h("input", { type: "file", accept: ".zip,.xml,.json,.csv,.txt,application/zip", hidden: true, onchange: () => go([...zipIn.files]) });
  const dirIn = h("input", { type: "file", webkitdirectory: true, hidden: true, onchange: () => go([...dirIn.files]) });
  const drop = h("div", { class: "imp-drop", tabindex: "0" }, icon("arrow-circle-down"),
    h("b", { text: PHONE() ? "Choose your export" : "Drop the zip or folder here" }),
    h("p", { class: "muted", text: "Tapedeck reads your playlists, liked songs, followed artists and Spotify listening history." }),
    h("div", { class: "imp-btns" },
      h("button", { class: "pill primary", type: "button", onclick: () => zipIn.click() }, "Choose file"),
      PHONE() ? null : h("button", { class: "pill", type: "button", onclick: () => dirIn.click() }, "Choose folder")),
    zipIn, dirIn);
  drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("over"); });
  drop.addEventListener("dragleave", () => drop.classList.remove("over"));
  drop.addEventListener("drop", async (e) => {
    e.preventDefault();
    drop.classList.remove("over");
    if (importSending) return;
    try { go(await droppedFiles(e.dataTransfer)); }
    catch (err) { status.replaceChildren(h("p", { class: "error", text: err.message })); }
  });
  function busy(on) {
    importSending = on;
    drop.classList.toggle("busy", on);
    drop.querySelectorAll("button").forEach((b) => { b.disabled = on; });
  }
  async function go(files) {
    if (!files.length || importSending) return;
    busy(true);
    note.hidden = true;
    status.replaceChildren(h("p", { class: "muted", text: "Reading your export…" }));
    // Left the page and came back while uploading: that visit is a new page, so redraw it once this one lands.
    const redraw = () => { if (!live() && location.hash.startsWith("#/import")) importView(); };
    try {
      const { job, skipped } = await sendExport(files);
      busy(false);
      redraw();
      show(job);
      if (skipped.length && here()) { note.textContent = `Skipped as too large: ${skipped.join(", ")}`; note.hidden = false; }
    } catch (err) {
      busy(false);
      redraw();
      if (here()) status.replaceChildren(h("p", { class: "error", text: err.message }));
    }
    zipIn.value = ""; dirIn.value = "";
  }
  const here = () => live() && location.hash.startsWith("#/import");
  function show(job) {
    const matching = job && job.state === "matching";
    if (matching) importTimer = setTimeout(poll, here() ? 1500 : 5000);
    else if (job && TOKEN === asked) { loadPlaylists(); loadLibrary(); }  // it is over: Your Library has what came over
    if (!here() || (importSending && !matching)) return;  // keep "still uploading" up
    drop.hidden = matching;
    status.replaceChildren(job ? importProgress(job) : "");
  }
  // Goes on after the page is left, until the import is over, the person signs out, or a new visit asks for itself.
  async function poll() {
    if (TOKEN !== asked || (!live() && location.hash.startsWith("#/import"))) return;
    try { show(await api("/api/my/import")); } catch { importTimer = setTimeout(poll, 5000); }
  }
  const guide = h("div", { class: "imp-guide" }, IMPORT_GUIDE.map((g) => h("section", { class: "box pad" },
    h("h2", { text: g.name }),
    h("ol", {}, g.steps.map((t) => h("li", { text: t }))),
    h("a", { href: g.link, target: "_blank", rel: "noopener", class: "imp-link" }, g.linkText))));
  if (importSending) {  // came back while an upload from an earlier visit is still on its way
    drop.querySelectorAll("button").forEach((b) => { b.disabled = true; });
    status.replaceChildren(h("p", { class: "muted", text: "Your export is still uploading. This page updates when it lands." }));
  }
  const intro = h("p", { class: "imp-intro", text: "Leaving Spotify, Apple Music or YouTube Music? Ask the service for a copy of your data, then drop it here. Your playlists, liked songs and followed artists come over in one go." });
  view.replaceChildren(pageHead("Bring your library"), h("div", { class: "imp" }, intro, drop, status, note, guide));
  try { show(await api("/api/my/import")); } catch { /* no import yet, or offline: the page still works */ }
}
const vImport = () => (allowed("import") ? importView() : view.replaceChildren(pageHead("Bring your library"), empty("download-simple", "Not for you yet", "Ask the owner of this server to let you import playlists.")));

// Offline banner: shown when a request cannot reach the server or the browser goes offline;
// /api/health is retried every 5 s, and a page that failed loads again once it answers.
let healthTimer = null;
function isChromeOS() {
  const plat = (navigator.userAgentData && navigator.userAgentData.platform) || "";
  return /CrOS/.test(navigator.userAgent || "") || /chrome\s*os/i.test(plat);
}
function isLocalHost() {
  const h = (typeof location !== "undefined" && location.hostname) || "";
  return h === "localhost" || h === "127.0.0.1" || h === "::1" || h === "[::1]";
}
function offlineBannerText(host, online) {
  if (host !== "mac" && online !== false && isChromeOS() && isLocalHost()) {
    return "Can't reach your tapedeck server — open Start Tapedeck first";
  }
  return unreachableText(host, online);
}
function setOffline(off) {
  const banner = $("#offline");
  if (off) $("#offline-msg").textContent = offlineBannerText(HOST, navigator.onLine);
  if (off && !healthTimer) healthTimer = setInterval(checkHealth, 5000);
  if (!off) { clearInterval(healthTimer); healthTimer = null; resumeStopped(); }  // every "server is back" path
  if (banner.hidden === !off) return;
  banner.hidden = !off;
  document.body.classList.toggle("offline-on", off);  // moves the page below the banner
  if (!off && !$("#app").hidden && view.querySelector(".empty.err")) route();  // the page that failed loads again
  if (off || !TOKEN) return;
  if (!ME) loadMe();  // start() asked for all of this once: a page opened while the server slept has none of it yet
  loadPlaylists();
  loadLibrary();
  loadBackrooms().catch(() => {});
}
// /api/health within 4 s; a sleeping Mac never answers, so a plain fetch could hang for a minute.
async function health() {
  try {
    const signal = AbortSignal.timeout ? AbortSignal.timeout(4000) : undefined;  // iOS before 16 has no timeout()
    const r = await fetch("/api/health", { cache: "no-store", signal });
    if (r.status >= 500) return null;  // a proxy in front (Tailscale serve) answers 502/504 when the server is gone
    const d = await r.json().catch(() => null);
    if (d && d.name === "tapedeck") {
      HOST = d.host || "";
      localStorage.setItem("tapedeck.host", HOST);
    }
    return d || {};  // any other answer: something is there, so it isn't asleep
  } catch { return null; }
}
// One health request at a time: "stalled" can fire again and again, and without timeout() a request can hang.
let healthInFlight = null;
const reachable = async () => {
  healthInFlight = healthInFlight || health().finally(() => { healthInFlight = null; });
  return (await healthInFlight) !== null;
};
// The song that stopped when the server went away carries on from there, unless the person paused it, started another
// song, or signed out, or the sleep timer ran out meanwhile. Runs whenever the server answers again
// (`setOffline(false)`: the health retry, or any API call that got through first).
function resumeStopped() {
  const r = P.resumeAt, t = current();
  if (!(r && t && t.video_id === r.vid && TOKEN && !P.quiet && !jam.held)) return;
  if (!audio.error && audio.readyState > 2) return;  // still playing what it had loaded; once that runs out, "waiting" asks again
  if (SLEEP.at && Date.now() >= SLEEP.at) return sleepNow();
  playAgain(audio.currentTime || r.at);
}
// The playing song from `at`, loaded anew: an <audio> whose stream failed never plays again without that.
function playAgain(at) {
  const t = current();
  P.resumeAt = null;
  if (isBook(t)) { books.hold(true); return load(P.i); }  // from where it was heard last; another app may have gone on meanwhile
  audio.src = streamUrl(t.video_id);
  if (!P.seekOnLoad) {  // one is still waiting when the last try failed before it got there: that is where the song was
    P.seekOnLoad = () => { P.seekOnLoad = null; if (current() === t && !jam.on) audio.currentTime = at; };  // a jam has its own second: jam.align
    audio.addEventListener("loadedmetadata", P.seekOnLoad, { once: true });
  }
  audio.play().catch((err) => { if (err.name !== "AbortError") toast(plainError(err), true); });
}
async function checkHealth() {
  if (!(await reachable())) return;  // still unreachable
  setOffline(false);
  if (!$("#login").hidden) checkSetup();
}
window.addEventListener("offline", () => setOffline(true));
window.addEventListener("online", checkHealth);

// ---------- account menu ----------
const accountButton = () => h("button", { type: "button", class: "me phone-only", "aria-label": "Account", "aria-haspopup": "menu", "data-menu": true, onclick: (e) => { e.stopPropagation(); openAccount(e.currentTarget); } }, accountFace());
function openAccount(anchor) {
  const go = (hash) => () => { location.hash = hash; };
  showMenu(anchor, [["user", "Profile", go("#/profile")], ["clock-counter-clockwise", "Listening history", go("#/library/history")], ["list-checks", "Activity", go("#/activity")], ["gear", "Settings", go("#/settings")],
    ...(isAdmin() ? [["gauge", "Manage server", go("#/admin")]] : []), "hr", ["sign-out", "Sign out", signOutHere]]);
  if (ME) $("#menu .grab").after(h("div", { class: "menu-song phone-only" }, face(ME, "mid"), h("div", { class: "two" }, h("b", { text: ME.display_name || ME.account }), h("span", { text: [ME.username && `@${ME.username}`, ROLE[ME.role]].filter(Boolean).join(" · ") }))));
}
$("#me").addEventListener("click", (e) => { e.stopPropagation(); if ($("#menu").hidden || menuFrom !== e.currentTarget) openAccount(e.currentTarget); else closeMenu(true); });

// ---------- where you are: Back, Forward, and how far down a page was ----------
// Each entry of the browser's history carries its number, so Back and Forward know whether they lead anywhere and a page
// comes back at the height it was left.
const NAV = { n: (history.state && history.state.n) || 0, last: 0, tops: new Map(), want: 0 };
NAV.last = NAV.n;
history.replaceState({ n: NAV.n }, "");
window.addEventListener("hashchange", () => {
  NAV.tops.set(NAV.n, view.scrollTop);
  const n = history.state && history.state.n;
  if (n == null) { NAV.n += 1; NAV.last = NAV.n; NAV.want = 0; history.replaceState({ n: NAV.n }, ""); }
  else { NAV.want = NAV.tops.get(n) || 0; NAV.n = n; }
  $("#back").disabled = NAV.n < 1;
  $("#fwd").disabled = NAV.n >= NAV.last;
});
$("#back").disabled = NAV.n < 1;
$("#back").addEventListener("click", () => history.back());
$("#fwd").addEventListener("click", () => history.forward());
function goBack(parent) { if (NAV.n > 0) history.back(); else location.hash = parent; }  // a page opened directly goes to its parent
// A page that moves on by itself (an old address, your own share link): the next one takes its place, and its number.
const moveOn = (hash) => { location.replace(hash); history.replaceState({ n: NAV.n }, ""); };
for (const ev of ["wheel", "touchstart", "keydown"]) view.addEventListener(ev, () => { NAV.want = 0; }, { passive: true });
// After every redraw of the page: what is playing, the size of the title, the bar at the top, the height it was left at.
new MutationObserver(() => {
  markPlaying();
  view.querySelectorAll("h1.fit:not([data-fit])").forEach((el) => { fitTitle(el); titleSizes.observe(el); });
  if (NAV.want && view.scrollHeight - view.clientHeight >= NAV.want) { view.scrollTop = NAV.want; NAV.want = 0; }
  sticky();
}).observe(view, { childList: true, subtree: true });  // the whole tree: Search, Profile and the server's pages draw inside a box of their own
function sticky() {
  const bar = view.querySelector(".stick"), top = view.querySelector(".band-top");
  if (!bar || !top) return;
  const y = view.scrollTop, tall = top.offsetHeight;
  bar.style.setProperty("--s", clamp((y - tall + 64) / 64).toFixed(3));
  bar.classList.toggle("on", y > tall - 8);
}
view.addEventListener("scroll", sticky, { passive: true });

// ---------- phone or not ----------
// One page for every width (CSS lays it out). Below 760 px the bars are the phone's: tabs and the mini player at the
// bottom, the search field on its own page, menus as sheets.
const phoneQuery = matchMedia("(max-width: 760px)");
const PHONE = () => phoneQuery.matches;
function layout() {
  document.body.classList.toggle("phone", PHONE());
  if (!PHONE()) $("#top-c").append(searchBar);
}
layout();
phoneQuery.addEventListener("change", () => {
  layout();
  closeMenu();
  if (PHONE()) closeRight();
  fs.classList.remove("side-open");
  if (!$("#app").hidden) route();
});
// A page that finishes loading after the user moved on must not draw over the new one.
let viewSeq = 0;
const fresh = () => { const n = ++viewSeq; return () => n === viewSeq; };

// ---------- router ----------
const LIBRARY_TAB = ["library", "book", "podcast", "my", "shared", "activity", "settings", "import", "anywhere", "admin", "profile", "recap"];
const moved = () => moveOn("#/settings");  // Privacy and Server, as they were: old links still lead somewhere
function route() {
  if (!TOKEN) return;
  if (pendingLink) {
    if (jam.on) toast("Leave the jam first", true);
    else handoff.open(pendingLink);
    pendingLink = null;
  }
  fresh();  // every page change makes earlier in-flight views stale
  closeMenu();
  const plain = (part) => { try { return part && decodeURIComponent(part); } catch { return part; /* keep raw */ } };
  const [, name = "discover", rawId, rawSub] = location.hash.split("/");
  const id = plain(rawId), sub = plain(rawSub);
  if (name === "search") handoff.detach();
  document.querySelectorAll("[data-nav]").forEach((a) => a.classList.toggle("active", a.dataset.nav === name));
  $("#home .ph").classList.toggle("fill", name === "discover");
  const tab = name === "search" ? "search" : LIBRARY_TAB.includes(name) ? "library" : "discover";
  document.querySelectorAll("[data-tab]").forEach((a) => {
    const on = a.dataset.tab === tab;
    if (a.closest("#tabbar")) { a.classList.toggle("on", on); a.querySelector(".ph").classList.toggle("fill", on && tab !== "search"); if (on) a.setAttribute("aria-current", "page"); else a.removeAttribute("aria-current"); }
  });
  view.className = `view v-${name}`;
  view.scrollTop = 0;
  showField();
  clearTimeout(adminTimer);
  clearTimeout(activityTimer);
  pollBusy();  // the badge must also show jobs started elsewhere (an agent, another device)
  if (!calm.matches) view.animate([{ opacity: 0, transform: "translateY(10px)" }, { opacity: 1, transform: "none" }], { duration: 240, easing: OUT });
  const library = { likes: vLikes, history: vHistory, downloaded: vLibrary, artists: () => vCollection("artists") }[id] || (PHONE() ? () => vCollection() : vLibrary);
  const pages = {
    discover: () => vHome(), search: vSearch, library, mix: () => vMix(id), activity: vActivity, settings: () => vSettings(id), privacy: moved, system: moved, import: vImport, anywhere: vAnywhere,
    album: () => vDetail("album", id), artist: () => vDetail("artist", id), playlist: () => vDetail("playlist", id), my: () => vMyPlaylist(id), book: () => vBook(id), podcast: () => vPodcast(id),
    profile: () => vProfile(), recap: () => vProfile(true), admin: () => vAdmin(id, sub),
    shared: () => vShared(id), friends: vFriends, jam: () => vJam(id),
  };
  (Object.hasOwn(pages, name) ? pages[name] : vHome)();
  markLibrary();
}
window.addEventListener("hashchange", route);

// A Chromebook has no app window that offers updates, and a page can't run the installer: it says so and hands over the
// command. "Later" waits a day, like the app's update window.
const UPDATE_COMMAND = "curl -fsSL https://gettapedeck.pages.dev/chromebook.sh | sh";
let updateTimer = null;
const updateIn = (ms) => { clearTimeout(updateTimer); updateTimer = setTimeout(lookForUpdate, ms); };
async function lookForUpdate() {
  updateIn(6 * 36e5);
  const asked = TOKEN;
  if (!TOKEN || !isChromeOS() || !isLocalHost() || Date.now() < Number(localStorage.getItem("update-later") || 0)) return;
  const { version } = await api("/api/update").catch(() => ({}));
  if (!version || TOKEN !== asked || HELD.length || !$("#play-prompt").hidden) return;
  if (inField()) return updateIn(60000);  // it would take their next keys, and Space would press Close
  const later = () => localStorage.setItem("update-later", String(Date.now() + 864e5));
  openSheet("Update Tapedeck", h("div", { class: "sheet-b upd" },
    h("p", { class: "muted" }, `Tapedeck ${version} is out. `, h("a", { href: "https://github.com/toolcallsdev/tapedeck/releases/latest", target: "_blank", rel: "noopener", text: "See what's new" })),
    h("p", { class: "muted", text: "Open Terminal, paste this and press Enter. Your music, playlists and history stay." }),
    h("p", { class: "code", text: UPDATE_COMMAND }),
    h("div", { class: "sheet-end answers" }, h("button", { type: "button", class: "pill ghost", onclick: () => closeSheet() }, "Later"),
      h("button", { type: "button", class: "pill primary", onclick: () => copyText(UPDATE_COMMAND) }, "Copy command")))).addEventListener("closed", later);
}

function start() {
  ME = null;  // whoever was signed in before
  Object.assign(PROFILE, { period: "", years: [] });
  loadMe();
  health();  // learns whether the server is a Mac, for the banner above
  $("#login").hidden = true;
  $("#app").hidden = false;
  resetPlaylists();
  route();
  loadPlaylists();
  loadLibrary();
  loadBooks();
  startSocial();
  pollBusy(true);
  updateIn(5000);
}
if ("serviceWorker" in navigator) {
  navigator.serviceWorker.register("sw.js").catch(() => {});
}
// Chrome/ChromeOS PWA install button: shown only on desktop-width layouts where the sidebar is visible,
// so narrow windows and Android phones keep Chrome's native install banner.
let installPrompt = null;
const installBtn = $("#install-app");
const hideInstallBtn = () => {
  if (!installBtn) return;
  const hadFocus = document.activeElement === installBtn;
  installBtn.hidden = true;
  if (hadFocus && view) view.focus();
};
window.addEventListener("beforeinstallprompt", (e) => {
  if (!installBtn || PHONE()) return;  // phones keep Chrome's own install banner
  e.preventDefault();
  installPrompt = e;
  installBtn.hidden = false;
});
window.addEventListener("appinstalled", () => {
  installPrompt = null;
  hideInstallBtn();
});
if (installBtn) {
  installBtn.addEventListener("click", async () => {
    if (!installPrompt) return;
    const p = installPrompt;
    installPrompt = null;
    hideInstallBtn();
    try {
      await p.prompt();
      await p.userChoice;
    } catch { /* ignore */ }
  });
}
if (TOKEN) {
  start();
} else signOut();
