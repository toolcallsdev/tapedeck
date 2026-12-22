// tapedeck web console. Vanilla JS, no build step. Every catalog string is inserted with textContent (no innerHTML).
"use strict";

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

// ---------- tiny DOM helper ----------
function h(tag, attrs = {}, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k === "class") el.className = v;
    else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "text") el.textContent = v;
    else el.setAttribute(k, v === true ? "" : v);
  }
  for (const kid of kids.flat()) if (kid != null && kid !== false) el.append(kid.nodeType ? kid : document.createTextNode(String(kid)));
  return el;
}
const icon = (name) => h("i", { class: `ph ph-${name}` });
const fmt = (s) => (s ? `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}` : "");
const artistsOf = (t) => (t.artists || []).join(", ");

// ---------- API ----------
async function api(path, opts = {}) {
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
  setOffline(false);
  if (res.status === 401) { signOut(); throw new Error("Signed out"); }
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw Object.assign(new Error(data.error || `HTTP ${res.status}`), { status: res.status });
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
const cover = (t, s = 300) => (t && t.cover ? `/api/cover?s=${s}&t=${encodeURIComponent(TOKEN)}&u=${encodeURIComponent(t.cover)}` : "");
const streamUrl = (vid) => `/api/stream/${vid}?t=${encodeURIComponent(TOKEN)}`;
// Covers load at most COVER_SLOTS at a time, and only once near the screen. A browser opens 6 connections to one
// server; a first Discover asked for ~100 covers at once, so the song you tapped waited behind them (measured
// 2026-12-08 on a fresh server: 2.7-4.1 s to first sound, 0.87 s with covers blocked). Three are left for the song.
const COVER_SLOTS = 3;
const coverQueue = [];
let coverBusy = 0;
function pumpCovers() {
  while (coverBusy < COVER_SLOTS && coverQueue.length) {
    const img = coverQueue.shift();
    delete img.dataset.queued;
    if (!img.isConnected) continue;
    coverSeen.unobserve(img);
    coverBusy += 1;
    let freed = false;
    const free = () => { if (freed) return; freed = true; coverBusy -= 1; pumpCovers(); };
    img.addEventListener("load", free, { once: true });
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
      const row = img.closest(".row, .p-shelf");
      if (row) {
        const waiting = [...row.querySelectorAll("img[data-src]:not([src])")];
        waiting.slice(waiting.indexOf(img) + 1, waiting.indexOf(img) + 1 + COVERS_AHEAD).forEach((n) => queueCover(n, true));
      }
    } else if (img.dataset.queued === "1") { delete img.dataset.queued; coverQueue.splice(coverQueue.indexOf(img), 1); }
  }
  pumpCovers();
}, { root: view, rootMargin: "300px 0px" }) : null;
function coverImg(src, attrs = {}) {
  const img = h("img", { ...attrs, alt: "" });
  if (coverSeen) { img.dataset.src = src; coverSeen.observe(img); } else img.src = src;
  return img;
}

function toast(msg, isError = false, action = null, ms = 3200) {
  const el = $("#toast");
  const act = action && h("button", { class: "p-act", type: "button", onclick: () => { el.hidden = true; action.fn(); } }, action.label);
  if (PHONE()) {
    el.replaceChildren(ficon(isError ? "warning" : "check-circle"), h("span", { text: msg }), ...(act ? [act] : []));
    el.classList.toggle("low", pOpen());  // over Now Playing there is no dock: sit at the bottom, clear of the transport
  }
  else if (act) el.replaceChildren(h("span", { text: msg }), act);
  else el.textContent = msg;
  el.classList.toggle("error", isError);
  el.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => (el.hidden = true), ms);
}

// ---------- auth ----------
function signOut() {
  handoff.detach();
  stopSocial();
  const tok = TOKEN;
  if (tok) {
    // A playlist deleted with Undo still showing goes now, while the token still works; logout waits for it.
    const deletes = sendDeletes(tok);
    // Clear Backrooms "Listening to…" while the token is still valid, then end the session on the server.
    const now = fetch("/api/backrooms/now", {
      method: "POST",
      headers: { Authorization: `Bearer ${tok}`, "Content-Type": "application/json" },
      body: JSON.stringify({ now: null }),
    }).catch(() => {});
    Promise.all([deletes, now]).finally(() => {
      fetch("/api/logout", { method: "POST", headers: { Authorization: `Bearer ${tok}` } }).catch(() => {});
    });
  }
  closeFs();
  closeQueue();
  closeMenu();
  endSleep();
  if (PHONE()) pCloseAll();
  localStorage.removeItem("tapedeck.token");
  localStorage.removeItem("tapedeck.swr.feed");
  SWR.clear();
  fresh();  // nothing still loading may draw once signed out
  if (window.caches) caches.delete("tapedeck-covers-v2").catch(() => {});  // what this person listened to
  TOKEN = "";
  P.resumeAt = null;  // nothing of this session's playback comes back after sign-out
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
// First run of a fresh install (the Docker image): no owner login yet, so this card creates one instead of signing in.
let SETUP = false;
async function checkSetup() {
  const res = await fetch("/api/setup").catch(() => null);
  const data = res && res.ok ? await res.json().catch(() => ({})) : {};
  SETUP = data.needed === true;
  $("#login-sub").textContent = SETUP ? "Welcome. Create your login." : "Sign in to your music server.";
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
const P = { queue: [], i: -1, from: "", sentPlay: false, sentFinish: false, auto: new Set(), fetching: false, playWhenFetched: false, fetchSeq: 0, endedAt: 0 };
const current = () => P.queue[P.i];

function event(track, kind) {
  if (!track || !track.video_id) return;
  api("/api/events", { method: "POST", body: { track, event: kind } }).catch(() => {});
}
// Backrooms "Listening to…": the server holds this account's link (the Mac app hands it over), checks privacy,
// passes on only changes and keeps a playing song alive while this page sleeps. Following someone (Listen
// Along) or nothing loaded shows nothing.
function reportNow() {
  if (!TOKEN) return;
  const t = current();
  const d = Number.isFinite(audio.duration) && audio.duration > 0 ? audio.duration : (t && t.duration) || 0;
  const now = t && t.video_id && audio.src && !handoff.following ? {
    video_id: t.video_id, title: t.title, artist: artistsOf(t) || null, album: t.album || null,
    cover: t.cover || null,
    position_ms: Math.round((audio.currentTime || 0) * 1000), duration_ms: d ? Math.round(d * 1000) : null, paused: audio.paused,
  } : null;
  if (!now && !reportNow.said) return;  // a page that played nothing has nothing to take back: another device may be playing
  reportNow.said = !!now;
  api("/api/backrooms/now", { method: "POST", body: { now } }).catch(() => {});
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
    box.append(h("section", { class: "play-card" }, pArt(track, 480, "", true),
      h("strong", { text: track.title }), h("span", { class: "muted", text: artistsOf(track) }),
      h("button", { class: "btn primary", onclick: play }, icon("play"),
        host ? "Tap to listen along" : seconds ? `Tap to play at ${fmt(seconds)}` : "Tap to play"),
      h("button", { class: "btn", onclick: handoff.detach }, host ? "Leave" : "Cancel")));
  },
});
$("#follow-leave").addEventListener("click", handoff.detach);
window.addEventListener("pagehide", handoff.detach);
// A page closed while a song plays takes the song down at once: otherwise the server would keep it "playing" in
// Backrooms until it ends. A paused song is left alone: the server stops renewing it, so Backrooms lets it go 1 to 3
// minutes after the pause (its activity lasts 3 minutes from the last report). `keepalive` lets the request finish
// while the page is closing.
function clearNow() {
  if (!TOKEN) return;
  fetch("/api/backrooms/now", {
    method: "POST", keepalive: true,
    headers: { Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/json" },
    body: JSON.stringify({ now: null }),
  }).catch(() => {});
}
window.addEventListener("pagehide", () => { if (!audio.paused) clearNow(); });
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
  queue(tracks, i) { P.queue = tracks; P.i = i; renderQueue(); },
  changed: () => jamChanged(),
  blocked: () => jamChanged(),
  over: (reason) => jamOver(reason),
  has: (t) => !!current() && !!audio.src && !audio.ended && current().video_id === t.video_id,
});

function leaveCurrent() {
  handoff.detach();
  recordSkip();
}

function recordSkip() {
  const t = current();
  if (!t || !P.sentPlay || P.sentFinish) return;
  const pos = audio.currentTime || 0;
  if (pos < 30) event(t, "skip");  // Spotify's rule: a listen past 30 s is a real listen, never a skip
}

// from: what the list is called ("Quick picks", an album title); the phone's Now Playing shows it.
function playList(tracks, i = 0, from = "") {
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
  load(start, autoplay);
}
// Autoplay: with two songs or fewer left, ask tapedeck what follows the last one (Up Next re-ranked by your taste).
function topUp(thenPlay = false) {
  if (handoff.following || jam.on) return;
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
    const have = new Set(P.queue.map((x) => x.video_id));
    const fresh = (more || []).filter((t) => t.video_id && !have.has(t.video_id));
    fresh.forEach((t) => P.auto.add(t.video_id));
    const atEnd = P.i + 1 >= P.queue.length;
    P.queue.push(...fresh);
    renderQueue();  // an open queue panel must show the tracks Autoplay just added
    const play = P.playWhenFetched;
    P.playWhenFetched = false;
    P.fetching = false;
    if (play && atEnd && fresh.length) load(P.i + 1);
    else if (play && !fresh.length) audio.pause();
  }).catch(() => {
    if (seq !== P.fetchSeq) return;
    if (P.playWhenFetched) audio.pause();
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
    // Add to queue never makes a second copy: if it is already queued (or playing), leave it where it is.
    if (current().video_id === t.video_id) return toast(`Already playing: ${t.title}`);
    if (P.queue.some((x, k) => k !== P.i && x.video_id === t.video_id)) return toast(`Already in the queue: ${t.title}`);
  }
  P.queue.splice(next ? P.i + 1 : P.queue.length, 0, t);
  renderQueue();
  toast(next ? `Playing next: ${t.title}` : `Added to queue: ${t.title}`);
}
// Queue editing. `to` is the final index after the move; P.i follows the track that is playing.
function moveInQueue(from, to) {
  if (from === to || from < 0 || to < 0 || from >= P.queue.length || to >= P.queue.length) return;
  if (jam.on) return jamDo(jam.move(from, to));
  const [t] = P.queue.splice(from, 1);
  P.queue.splice(to, 0, t);
  if (P.i === from) P.i = to;
  else if (from < P.i && to >= P.i) P.i--;
  else if (from > P.i && to <= P.i) P.i++;
  renderQueue();
}
function playAt(k) {
  if (jam.on) return jamDo(jam.playAt(k));
  leaveCurrent();
  load(k);
}
function playNext(from) {
  if (from === P.i || from < 0 || from >= P.queue.length) return;
  const t = P.queue[from];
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
  P.sentPlay = P.sentFinish = false;
  const t = current();
  audio.src = streamUrl(t.video_id);
  if (autoplay) {
    const upNext = P.queue.slice(i + 1, i + 3).map((x) => x.video_id).filter(Boolean);
    if (upNext.length) api("/api/prefetch", { method: "POST", body: { video_ids: upNext } }).catch(() => {});
    audio.play().catch((err) => {
      if (err.name === "AbortError") return;  // a newer load, or the sleep timer, stopped it: not a failure
      if (!PHONE()) toast(`Can't play: ${err.message}`, true);
      else toast(plainError(err), true);
    });
  } else { setPlayIcon(false); reportNow(); }  // cued, not playing: no "playing" event will say so
  renderNow();
  if (autoplay && P.queue.length - 1 - P.i <= 2) topUp();
}
// Footer + full-screen player show whatever is current (or nothing).
const UI = {
  tCur: $("#t-cur"), tDur: $("#t-dur"), seek: $("#seek"),
  fsTCur: $("#fs-t-cur"), fsTDur: $("#fs-t-dur"), fsSeek: $("#fs-seek"),
  capProg: $("#cap-prog"),
  pnpTCur: $("#pnp-t-cur"), pnpTDur: $("#pnp-t-dur"), pnpSeek: $("#pnp-seek"),
  psTCur: $("#ps-t-cur"), psTDur: $("#ps-t-dur"), psSeek: $("#ps-seek"),
};
function renderNow() {
  const t = current();
  const isPhone = PHONE();
  if (!isPhone) {
    $("#np-title").textContent = t ? t.title : "Nothing playing";
    $("#np-artist").textContent = t ? artistsOf(t) : "";
    const img = $("#np-cover");
    img.hidden = !(t && t.cover);
    if (t && t.cover) img.src = cover(t, 120);
    $("#np-like").disabled = !t;
    $("#np-add").disabled = !t;
    $("#np-like").classList.toggle("on", !!(t && t.liked));
    $("#fs-like").disabled = !t;
    $("#fs-like").classList.toggle("on", !!(t && t.liked));
    $("#fs-title").textContent = t ? t.title : "Nothing playing";
    $("#fs-artist").textContent = t ? artistsOf(t) : "";
    const art = $("#fs-art");
    art.hidden = !(t && t.cover);  // no cover: the plain panel behind it shows, never a broken image
    if (t && t.cover && !$("#fs").hidden) art.src = cover(t, 800);
  }
  document.title = t ? `${t.title} · tapedeck` : "tapedeck";
  if ("mediaSession" in navigator) {
    // Several sizes: car displays, watches and the lock screen each pick the one that fits.
    navigator.mediaSession.metadata = t ? new MediaMetadata({
      title: t.title, artist: artistsOf(t), album: t.album || "",
      artwork: t.cover ? [96, 192, 256, 512].map((s) => ({ src: cover(t, s), sizes: `${s}x${s}`, type: "image/jpeg" })) : [],
    }) : null;
    if (!t) navigator.mediaSession.playbackState = "none";
  }
  markPlaying();
  renderQueue();
  if (isPhone) pNow();
}
function setPlayIcon(playing, loading = false) {
  for (const b of [$("#toggle"), $("#fs-toggle")]) {
    b.replaceChildren(icon(playing ? "pause" : "play"));
    b.title = playing ? "Pause" : "Play";
    b.classList.toggle("loading", loading);
  }
  for (const b of document.querySelectorAll("[data-toggle]")) {
    b.replaceChildren(ficon(playing ? "pause" : "play"));
    b.setAttribute("aria-label", playing ? "Pause" : "Play");
    b.classList.toggle("loading", loading);
  }
}
function next() {
  if (jam.on) return jamDo(jam.next());
  leaveCurrent();
  if (P.i + 1 < P.queue.length) load(P.i + 1);
  else if (REPEAT === "all" && P.queue.length) load(0);  // after the last song, the first
  else topUp(true);
}
function prev() {
  if (jam.on) return jamDo(jam.previous());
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
  if (PHONE()) { pPeek(); pRenderQueue(); }  // their "what comes next" lines depend on the mode
}
document.querySelectorAll("[data-repeat]").forEach((b) => b.addEventListener("click", cycleRepeat));
renderRepeat();
function markPlaying() {
  const vid = current() && current().video_id;
  document.querySelectorAll("tr[data-vid], .p-row[data-vid], .p-card[data-vid], .p-tr[data-vid]").forEach((tr) => tr.classList.toggle("playing", tr.dataset.vid === vid));
}

// How long after a song ended a starting song still counts as the player moving on by itself (Autoplay's
// picks can take a few seconds to arrive).
const AUTO_ADVANCE_MS = 15000;
// Lock screen, Control Center and car displays show play or pause from this, not from the <audio> element.
function setPlaybackState(s) { if ("mediaSession" in navigator) navigator.mediaSession.playbackState = s; }
audio.addEventListener("play", () => {
  setPlaybackState("playing");
  if (!SLEEP.at || Date.now() < SLEEP.at) return;
  // The timer ran out while nothing was playing. The next song starting on its own after one ended (now, or
  // when Autoplay's picks land): stop as the timer said. Anything else is someone choosing music (Play, a
  // song, Next), so the timer is over, at full volume.
  if (Date.now() - P.endedAt < AUTO_ADVANCE_MS) sleepNow();
  else endSleep();
});
audio.addEventListener("pause", () => setPlaybackState("paused"));
audio.addEventListener("loadstart", () => { if (current()) setPlayIcon(!audio.paused, true); });
audio.addEventListener("waiting", () => { if (current()) setPlayIcon(!audio.paused, true); });  // still playing: Pause stays
audio.addEventListener("error", () => setPlayIcon(!audio.paused, false));
audio.addEventListener("loadeddata", () => { if (audio.paused) setPlayIcon(false, false); });
audio.addEventListener("canplay", () => { if (!audio.paused) setPlayIcon(true, false); });
audio.addEventListener("playing", () => {
  P.endedAt = 0;
  setPlayIcon(true, false);
  syncPosition();
  if (!P.sentPlay) { P.sentPlay = true; event(current(), "play"); }
  reportNow();
});
audio.addEventListener("pause", () => { jam.pausedOutside(); setPlayIcon(false, false); syncPosition(); reportNow(); });
function updateProgressDisplay() {
  const d = Number.isFinite(audio.duration) ? audio.duration : 0, c = audio.currentTime || 0;
  const isPhone = PHONE();
  if (!isPhone) {
    const fc = fmt(c) || "0:00", fd = fmt(d) || "0:00", v = d ? Math.round((c / d) * 1000) : 0;
    UI.tCur.textContent = fc;
    UI.tDur.textContent = fd;
    if (!seeking) UI.seek.value = v;
    if (!$("#fs").hidden) {
      UI.fsTCur.textContent = fc;
      UI.fsTDur.textContent = fd;
      if (!seeking) UI.fsSeek.value = v;
    }
  } else {
    pProgress(c, d);
  }
  return { c, d };
}
audio.addEventListener("loadedmetadata", updateProgressDisplay);
audio.addEventListener("loadedmetadata", jam.align);
audio.addEventListener("durationchange", updateProgressDisplay);
audio.addEventListener("timeupdate", () => {
  const { c, d } = updateProgressDisplay();
  if (d && c / d >= 0.9 && !P.sentFinish) { P.sentFinish = true; event(current(), "finish"); }
  sleepTick();
});
audio.addEventListener("ended", () => {
  if (!P.sentFinish) { P.sentFinish = true; event(current(), "finish"); }
  if (SLEEP.endOfSong) { handoff.detach(); jam.hold(); endSleep(); setPlayIcon(false); setPlaybackState("paused"); return; }
  if (jam.on) return jamDo(jam.ended());
  if (handoff.following) return;
  P.endedAt = Date.now();  // the next play is the player moving on by itself (see the "play" listener)
  if (REPEAT === "one") {  // the same song again, counted as a new listen
    P.sentPlay = P.sentFinish = false;
    audio.currentTime = 0;
    audio.play().catch(() => {});
    return;
  }
  next();
});
// A stream that stops can mean YouTube refused it or that the server itself went away (its Mac went to sleep).
// Ask the server first; when it doesn't answer, show the banner and pick the song up where it stopped once it does.
async function streamTrouble(isError) {
  const t = current();
  if (!t) return;
  const at = audio.currentTime || 0;
  const up = await reachable();
  // Another song started, or the person signed out, while we asked: this answer is about the old state.
  if (current() !== t || !TOKEN) return;
  if (up) {
    if (isError) toast(`Stream failed for ${t.title}. The server couldn't fetch it from YouTube.`, true);
    return;
  }
  // Keep the first stop of this song (a later "stalled" reports a later time); a different song replaces it.
  if (!P.resumeAt || P.resumeAt.vid !== t.video_id) P.resumeAt = { vid: t.video_id, at };
  setOffline(true);
}
audio.addEventListener("error", () => streamTrouble(true));
audio.addEventListener("stalled", () => { if (!audio.paused) streamTrouble(false); });
let seeking = false;
for (const id of ["#seek", "#fs-seek", "#pnp-seek", "#ps-seek"]) {
  $(id).addEventListener("input", () => { handoff.detach(); seeking = true; });
  $(id).addEventListener("change", (e) => {
    const to = (e.target.value / 1000) * audio.duration;
    seeking = false;
    if (jam.on) { if (to >= 0) jamDo(jam.seek(to)); } else if (audio.duration) audio.currentTime = to;
  });
}
// Someone pressed Play (button, key, lock screen): never "the player moving on" for the sleep timer.
// Pause also cancels a song Autoplay was about to start (Next at the end of the queue, picks still on the way).
const togglePlay = () => { if (jam.on) return jamDo(jam.toggle()); handoff.detach(); if (!audio.paused) { P.playWhenFetched = false; return audio.pause(); } if (P.i < 0) return; P.endedAt = 0; return audio.play(); };
$("#toggle").addEventListener("click", togglePlay);
$("#fs-toggle").addEventListener("click", togglePlay);
$("#next").addEventListener("click", next);
$("#fs-next").addEventListener("click", next);
$("#prev").addEventListener("click", prev);
$("#fs-prev").addEventListener("click", prev);
// One volume: both sliders drive audio.volume, and both follow it.
for (const id of ["#volume", "#fs-volume"]) $(id).addEventListener("input", (e) => (audio.volume = e.target.value / 100));
audio.addEventListener("volumechange", () => { for (const id of ["#volume", "#fs-volume"]) $(id).value = Math.round(audio.volume * 100); });
// The last volume you set on this device; the first time, half (as the Mac app does), never full blast.
const VOLUME_KEY = "tapedeck.volume";
// Sliders are set here too: a saved 100% equals the element's own default, so no volumechange would fire to move them.
function initVolume(saved, el, sliders) {
  const v = parseFloat(saved);
  el.volume = v >= 0 && v <= 1 ? v : 0.5;
  for (const s of sliders) s.value = Math.round(el.volume * 100);
}
initVolume((() => { try { return localStorage.getItem(VOLUME_KEY); } catch (e) { return null; } })(), audio, [$("#volume"), $("#fs-volume")]);
// Not while the sleep timer fades it: closing the page mid-fade would bring the next visit back near silent.
audio.addEventListener("volumechange", () => { if (SLEEP.from != null) return; try { localStorage.setItem(VOLUME_KEY, String(audio.volume)); } catch (e) { /* private mode */ } });
for (const id of ["#sleep-btn", "#fs-sleep"]) $(id).addEventListener("click", (e) => { e.stopPropagation(); openSleepMenu(e.currentTarget); });
$("#np-like").addEventListener("click", () => toggleLike(current()));
$("#fs-like").addEventListener("click", () => toggleLike(current()));
// iOS ignores audio.volume, so the full-screen volume slider would do nothing there. CSS hides it under html.ios.
if (/iPad|iPhone|iPod/.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1)) document.documentElement.classList.add("ios");
// Lock screen position bar. setPositionState throws on a non-finite duration, so guard it.
function syncPosition() {
  if (!("mediaSession" in navigator) || !navigator.mediaSession.setPositionState) return;
  const d = audio.duration;
  if (!Number.isFinite(d) || d <= 0) return;
  try { navigator.mediaSession.setPositionState({ duration: d, position: Math.min(Math.max(audio.currentTime || 0, 0), d), playbackRate: audio.playbackRate || 1 }); } catch (e) { /* ignore */ }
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
  set("pause", () => { if (!jam.on) { handoff.detach(); P.playWhenFetched = false; } audio.pause(); });
  set("seekto", (d) => { if (jam.on) { if (d && Number.isFinite(d.seekTime)) jamDo(jam.seek(d.seekTime)); return; } handoff.detach(); if (d && Number.isFinite(d.seekTime)) { audio.currentTime = d.seekTime; syncPosition(); } });
  // Headphones and car stereos send "stop". No seekbackward/seekforward: on iPhone they replace next/previous.
  set("stop", () => { if (jam.on) return audio.pause(); handoff.detach(); P.playWhenFetched = false; audio.pause(); audio.currentTime = 0; syncPosition(); });
}
// Space plays or pauses, except on a button reached with the keyboard (Tab): there Space presses that button.
// A button only clicked with the mouse is not :focus-visible, so Space still plays or pauses after a click.
function shortcutKey(e) {
  const el = document.activeElement;
  if (/INPUT|SELECT|TEXTAREA/.test(el.tagName) || e.metaKey || e.ctrlKey || e.altKey) return;
  if (e.code === "Space") {
    if ((el.tagName === "BUTTON" || el.tagName === "SUMMARY") && el.matches(":focus-visible")) return;
    e.preventDefault();
    $("#toggle").click();
  }
  else if (e.key === "/" && slashToSearch()) e.preventDefault();
}
document.addEventListener("keydown", shortcutKey);
// "/" opens Search with its field focused; already on Search (no hashchange to re-render), it only focuses the field.
// Signed out there is no Search to open.
function slashToSearch() {
  if (!TOKEN) return false;
  if (location.hash.startsWith("#/search")) {
    const field = PHONE() ? $("#p-q") : view.querySelector('input[type="search"]');
    if (field) field.focus();
  } else location.hash = "#/search";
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

// ---------- queue panel ----------
const queuePanel = $("#queue"), queueList = $("#queue-list");
function openQueue() { queuePanel.hidden = false; renderQueue(); $("#queue-close").focus(); }
function closeQueue() { if (queuePanel.hidden) return; queuePanel.hidden = true; }
function toggleQueue() { if (queuePanel.hidden) openQueue(); else closeQueue(); }
function renderQueue() {
  if (PHONE()) pRenderQueue();
  if (queuePanel.hidden) return;
  $("#queue-count").textContent = P.queue.length ? `${P.queue.length - P.i - 1 < 0 ? 0 : P.queue.length - P.i - 1} up next` : "";
  // The redraw replaces the button that was pressed (Remove, Play next): focus moves to the same button on the
  // row now in its place (or the row above), so the keyboard never drops back to the top of the page.
  const was = queueList.contains(document.activeElement) ? document.activeElement : null;
  const at = was ? [...queueList.children].indexOf(was.closest("li")) : -1;
  if (!P.queue.length) {
    queueList.replaceChildren(h("li", { class: "q-empty muted", text: "Nothing queued. Play a song, or use Play next or Add to queue from a song's menu." }));
    if (was) $("#queue-close").focus();
    return;
  }
  queueList.replaceChildren(...P.queue.map((t, k) => queueRow(t, k)));
  if (at < 0) return;
  const row = queueList.children[Math.min(at, queueList.children.length - 1)];
  const same = [...row.querySelectorAll("button")].find((b) => b.title === was.title && !b.disabled);
  (same || row.querySelector("button")).focus();
}
function queueRow(t, k) {
  const grip = h("button", { class: "icon q-grip", title: "Drag to reorder (or Up and Down arrow keys)", "aria-label": `Reorder ${t.title}` }, icon("dots-six-vertical"));
  grip.addEventListener("pointerdown", (e) => dragRow(e, grip, k));
  grip.addEventListener("keydown", (e) => {
    const to = e.key === "ArrowUp" ? k - 1 : e.key === "ArrowDown" ? k + 1 : null;
    if (to == null) return;
    e.preventDefault();
    moveInQueue(k, to);
    const g = queueList.children[Math.max(0, Math.min(to, P.queue.length - 1))];
    if (g) g.querySelector(".q-grip").focus();
  });
  const thumb = t.cover ? h("img", { class: "q-thumb", src: cover(t, 80), alt: "", loading: "lazy", decoding: "async" }) : h("div", { class: "q-thumb" });
  if (t.cover) thumb.addEventListener("error", () => thumb.replaceWith(h("div", { class: "q-thumb" })));
  return h("li", { class: `q-row${k === P.i ? " now" : ""}`, "data-k": k },
    grip, thumb,
    h("button", { class: "q-text", title: "Play this track", onclick: () => { if (k !== P.i) playAt(k); else togglePlay(); } },
      h("div", { class: "ttl", text: t.title }), h("div", { class: "sub", text: artistsOf(t) })),
    addedBy(k),
    k === P.i ? h("span", { class: "pill done", text: "Now" })
      : h("button", { class: "icon", title: "Play next", "aria-label": `Play ${t.title} next`, disabled: k === P.i + 1, onclick: () => playNext(k) }, icon("skip-forward")),
    h("button", { class: "icon", title: "Remove from queue", "aria-label": `Remove ${t.title}`, onclick: () => removeFromQueue(k) }, icon("x")));
}
// Drag with pointer events (works for mouse and touch); the row follows the pointer, the rest slide aside.
// list holds one row per queue slot starting at queue index `base` (the phone sheet lists only what is up next).
function dragRow(e, grip, qk, list = queueList, base = 0) {
  if (e.button) return;
  e.preventDefault();
  const k = qk - base;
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
    if (ev.type === "pointerup") moveInQueue(qk, to + base);
  };
  grip.addEventListener("pointermove", move);
  grip.addEventListener("pointerup", done);
  grip.addEventListener("pointercancel", done);
}
$("#queue-btn").addEventListener("click", toggleQueue);
$("#fs-queue").addEventListener("click", toggleQueue);
$("#queue-close").addEventListener("click", () => { closeQueue(); (fsOpen() ? $("#fs-queue") : $("#queue-btn")).focus(); });

// ---------- full-screen player ----------
const fs = $("#fs");
let fsReturn = null;
const fsOpen = () => !fs.hidden;
function openFs() {
  if (P.i < 0 || fsOpen()) return;
  closeMenu();
  const t = current();
  if (t && t.cover) $("#fs-art").src = cover(t, 800);
  fsReturn = document.activeElement;
  fs.hidden = false;
  audio.dispatchEvent(new Event("timeupdate"));  // fill times and seek now: hidden, it skipped every update
  $("#app").inert = true;  // keep focus and clicks inside the player until it closes
  $("#fs-close").focus();
}
function closeFs() {
  if (!fsOpen()) return;
  closeQueue();
  fs.hidden = true;
  $("#app").inert = false;
  if (fsReturn && fsReturn.isConnected) fsReturn.focus();
  fsReturn = null;
}
$("#expand").addEventListener("click", openFs);
$("#np-open").addEventListener("click", openFs);
$("#fs-close").addEventListener("click", closeFs);
// Escape closes the top layer only: an open menu, then the queue (also when it is open over the full-screen
// player), then the full-screen player. Focus goes back to the button that opened the queue.
function onEscape() {
  if (closeSheet()) return;
  if (!$("#menu").hidden) return closeMenu();
  if (PHONE() && pEscape()) return;
  if (!queuePanel.hidden) {
    closeQueue();
    $(fsOpen() ? "#fs-queue" : "#queue-btn").focus();
    return;
  }
  if (fsOpen()) closeFs();
}
document.addEventListener("keydown", (e) => { if (e.key === "Escape") onEscape(); });

function toggleLike(t) {
  if (!t) return;
  t.liked = !t.liked;
  if (t.video_id) LIKED[t.liked ? "add" : "delete"](t.video_id);
  event(t, t.liked ? "like" : "unlike");
  if (PHONE() && t === current()) pNow();
  if (t === current()) { $("#np-like").classList.toggle("on", t.liked); $("#fs-like").classList.toggle("on", t.liked); }
  toast(t.liked ? `Liked ${t.title}` : `Removed like from ${t.title}`, false, { label: "Undo", fn: () => toggleLike(t) });
}

// ---------- actions ----------
async function download(items, label) {
  try {
    const job = await api("/api/downloads", { method: "POST", body: { items, label } });
    toast(`Queued download #${job.id}: ${job.label}`);
    pollBusy(true);  // a new job always refreshes the badge, whatever the 15 s throttle says
  } catch (err) { toast(err.message, true); }
}
async function hide(rule) {
  try {
    await api("/api/private", { method: "POST", body: rule });
    toast(`Hidden from agents: ${rule.label}`);
  } catch (err) { toast(err.message, true); }
}

function openMenu(anchor, t, extra = []) {
  const m = $("#menu");
  m.replaceChildren();
  // stopPropagation: an item may open another menu in this one ("Sleep timer"); the document's click
  // handler must not see this click as one outside it.
  const item = (ic, label, fn) => h("button", { onclick: (e) => { e.stopPropagation(); closeMenu(); fn(); } }, icon(ic), label);
  if (t.kind === "song" || t.video_id) {
    m.append(
      ...(MINE.off || !t.video_id ? [] : [item("plus", "Add to playlist", () => openAddMenu(anchor, t))]),
      item("play", "Play", () => playList([t])),
      item("skip-forward", "Play next", () => enqueue(t, true)),
      item("queue", "Add to queue", () => enqueue(t)),
      item("radio", "Start radio", () => startRadio(t)),
      item("heart", t.liked ? "Remove like" : "Like", () => toggleLike(t)),
      item("export", "Share song", () => share(t)),
      ...(t.owned ? [] : [item("download-simple", "Download", () => download([{ video_id: t.video_id, title: t.title, artist: artistsOf(t) }]))]),
      h("hr"),
      item("eye-slash", "Hide song from agents", () => hide({ kind: "song", key: t.video_id, label: `${t.title} by ${artistsOf(t)}` })),
    );
  }
  if (t.album_id) {
    m.append(item("export", "Share album", () => share({ kind: "album", album_id: t.album_id, title: t.album || t.title, artists: t.kind === "album" ? t.artists : [] })),
      item("download-simple", "Download album", () => download([{ album_id: t.album_id }], t.album || t.title)),
      item("eye-slash", "Hide album from agents", () => hide({ kind: "album", key: t.album_id, ref: t.album || t.title, label: t.album || t.title })));
  }
  const artist = t.kind === "artist" ? t.title : (t.artists || [])[0];
  if (artist) m.append(item("eye-slash", `Hide ${artist} from agents`, () => hide({ kind: "artist", key: artist, ref: t.artist_id, label: artist })));
  if (t.kind === "playlist" && t.playlist_id) m.append(item("export", "Share playlist", () => share(t)));
  if (t === current()) m.append(h("hr"), item("users-three", jam.on ? "Open the jam" : "Start a jam", jam.on ? openJamSheet : startJam), item("timer", sleepLabel(), () => openSleepMenu(anchor)));
  if (extra.length) m.append(h("hr"), ...extra.map(([ic, label, fn]) => item(ic, label, fn)));
  placeMenu(anchor);
}
function placeMenu(anchor) {
  const m = $("#menu");
  m.hidden = false;
  if (PHONE()) { m.style.left = m.style.top = ""; return; }  // a bottom sheet on the phone (CSS places it)
  const r = anchor.getBoundingClientRect();
  m.style.left = `${Math.max(12, Math.min(r.right - m.offsetWidth, innerWidth - m.offsetWidth - 12))}px`;  // right edge under the button
  const below = r.bottom + 4;
  m.style.top = `${below + m.offsetHeight > innerHeight - 8 ? Math.max(8, r.top - m.offsetHeight - 4) : below}px`;  // no room below: above
}
function closeMenu() { $("#menu").hidden = true; }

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
const SLEEP = { at: 0, endOfSong: false, from: null };
const SLEEP_FADE_MS = 10000;
function sleepLabel() {
  if (SLEEP.endOfSong) return "Sleep timer: end of song";
  if (SLEEP.at) return `Sleep timer: ${Math.max(1, Math.ceil((SLEEP.at - Date.now()) / 60000))} min left`;
  return "Sleep timer";
}
// The timer is over: volume back to what it was before the fade, nothing running, buttons plain.
function endSleep() {
  if (SLEEP.from != null) audio.volume = SLEEP.from;
  SLEEP.at = 0; SLEEP.endOfSong = false; SLEEP.from = null;
  for (const b of document.querySelectorAll("[data-sleep]")) b.classList.remove("on");
}
function sleepNow() { handoff.detach(); P.endedAt = 0; P.playWhenFetched = false; audio.pause(); endSleep(); }
function setSleep(min) {
  endSleep();
  SLEEP.at = typeof min === "number" ? Date.now() + min * 60000 : 0;
  SLEEP.endOfSong = min === "end";
  for (const b of document.querySelectorAll("[data-sleep]")) b.classList.toggle("on", !!(SLEEP.at || SLEEP.endOfSong));
  toast(min === null ? "Sleep timer off" : min === "end" ? "Stopping when this song ends" : `Stopping in ${min} min`);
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
  const m = $("#menu");
  const item = (label, min) => h("button", { onclick: (e) => { e.stopPropagation(); closeMenu(); setSleep(min); } }, icon("timer"), label);
  m.replaceChildren(...[15, 30, 45, 60].map((n) => item(`${n} minutes`, n)), item("End of this song", "end"),
    ...(SLEEP.at || SLEEP.endOfSong ? [h("hr"), item("Turn off", null)] : []));
  placeMenu(anchor);
}
// A click on something that is no longer on the page (a menu item that swapped the menu for another, like
// "Sleep timer") is not a click outside the menu.
document.addEventListener("click", (e) => { if (e.target.isConnected && !e.target.closest("#menu") && !e.target.closest("[data-menu]")) closeMenu(); });

async function startRadio(t) {
  handoff.detach();
  const asked = TOKEN;
  try {
    const tracks = await api(`/api/radio/${t.video_id}`);
    if (!TOKEN || TOKEN !== asked) return;
    playList(tracks, 0);
    toast(`Radio from ${t.title}`);
  } catch (err) { if (TOKEN && TOKEN === asked) toast(err.message, true); }
}

// ---------- your playlists ----------
// Tapedeck's own playlists (/api/my/playlists). An agent or limited token gets 403 from them: then the sidebar section
// and every "Add to playlist" item and + button stay hidden (body.no-playlists) instead of showing errors.
const MINE = { list: [], off: false };
const GONE = new Map();  // id -> timer: deleted playlists waiting out their 5 seconds of Undo before the server hears of it
const DELETE_UNDO_MS = 5000, DELETE_HOLD_MS = 1000;
const shownPlaylists = () => MINE.list.filter((p) => !GONE.has(p.id));
const PLAYLIST_END = 1e9;  // a slot past any real one: the server sorts by slot, so the song lands last
const openPlaylistId = () => (location.hash.startsWith("#/my/") ? location.hash.split("/")[2] : null);
function resetPlaylists() {  // a new session starts with nothing of the last one on screen
  MINE.list = []; MINE.off = false;
  document.body.classList.remove("no-playlists");
  $("#side-pl").hidden = true;
}
async function loadPlaylists() {
  const asked = TOKEN;
  try {
    const [list] = await Promise.all([api("/api/my/playlists"), loadWithMe()]);
    if (TOKEN !== asked) return;
    MINE.list = list.sort((a, b) => b.created - a.created);  // newest first, and it stays put while songs are added
    MINE.off = false;
  } catch (err) {
    if (err.status !== 403 || TOKEN !== asked) return;  // unreachable: keep what is on screen
    MINE.list = []; MINE.off = true;
  }
  document.body.classList.toggle("no-playlists", MINE.off);
  renderSidePlaylists();
}
function renderSidePlaylists() {
  const box = $("#side-pl");
  box.hidden = MINE.off;
  if (MINE.off) return;
  box.replaceChildren(
    h("div", { class: "side-h", text: "Playlists" }),
    ...shownPlaylists().map((p) => h("a", { href: `#/my/${p.id}`, "data-pl": p.id, title: p.name, class: p.id === openPlaylistId() ? "active" : null }, icon("music-notes"), h("span", { text: p.name }))),
    h("button", { type: "button", class: "side-new", onclick: () => newPlaylist() }, icon("plus"), "New playlist"), ...withMeLinks());
}
function markSidePlaylist() {
  document.querySelectorAll("[data-pl]").forEach((a) => a.classList.toggle("active", a.dataset.pl === openPlaylistId()));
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
    location.hash = `#/my/${p.id}`;
    if (t) toast(`Added to ${p.name}`);
  } catch (err) { toast(err.message, true); }
}
// The second menu, in the same place as the first (like the sleep timer's): New playlist, then up to 8, never the open one.
function openAddMenu(anchor, t) {
  const item = (ic, label, fn, pid) => h("button", { "data-pid": pid || "", onclick: (e) => { e.stopPropagation(); closeMenu(); fn(); } }, icon(ic), h("span", { text: label }));
  const here = openPlaylistId();
  const lists = [...shownPlaylists(), ...SOCIAL.withMe.filter((p) => p.id && p.role === "editor")].filter((p) => p.id !== here).slice(0, 8);
  const m = $("#menu");
  m.dataset.addFor = t.video_id || "";
  // Tick the playlists that already hold the song once the server says which (?has=); picking one then says so.
  if (t.video_id) api(`/api/my/playlists?has=${encodeURIComponent(t.video_id)}`).then((rows) => {
    if (m.hidden || m.dataset.addFor !== t.video_id) return;
    for (const r of rows) {
      const b = r.has && m.querySelector(`button[data-pid="${CSS.escape(r.id)}"]`);
      if (!b) continue;
      // A new button, not a new handler: h() adds listeners, so the old one would still add the song again.
      b.replaceWith(item("check", r.name, () => toast(`Already in ${r.name}`), r.id));
    }
  }).catch(() => {});  // no ticks when the server can't say: the picker still adds
  m.replaceChildren(
    h("div", { class: "menu-head", text: "Add to playlist" }),  // a title, so the names below read as choices
    item("plus", "New playlist", () => newPlaylist(t)),
    ...(lists.length ? [h("hr")] : []),
    ...lists.map((p) => item("playlist", p.name, () => addToPlaylist(p, t), p.id)));
  placeMenu(anchor);
}
// Deleting a whole playlist: hidden at once, "Deleted · Undo" for 5 seconds, and only then does the server hear of it.
function deletePlaylist(p) {
  const tok = TOKEN;  // signing out in the meantime must not lose the delete
  GONE.set(p.id, setTimeout(() => sendDelete(p.id, tok), DELETE_UNDO_MS));
  renderSidePlaylists();
  if (openPlaylistId() === p.id) location.hash = "#/library";
  toast(`Deleted ${p.name}`, false, { label: "Undo", fn: () => {
    clearTimeout(GONE.get(p.id)); GONE.delete(p.id);  // nothing was sent: it is simply back
    renderSidePlaylists();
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
    if (TOKEN === tok) { toast(err.message, true); loadPlaylists(); }
    return;
  }
  GONE.delete(id);
  if (TOKEN === tok) loadPlaylists();
}
// The tab is closing with Undo still running: they did confirm, so send it now.
function sendDeletes(tok = TOKEN) {
  const sent = [...GONE].map(([id, timer]) => { clearTimeout(timer); return deleteRequest(id, tok).catch(() => {}); });
  GONE.clear();
  return Promise.all(sent);
}
window.addEventListener("pagehide", sendDeletes);
// The Delete button turns into "Delete playlist?  Cancel  [Delete]". The red Delete is held for a second: a thin line
// fills across it, and letting go early starts over. Enter on it (no hold) confirms too; Escape or Cancel goes back.
function deleteControl(p) {
  const box = h("span", { class: "del" });
  const plain = () => {
    box.replaceChildren(h("button", { class: "btn danger", onclick: ask }, icon("trash"), "Delete"));
    return box.firstChild;
  };
  let hold = 0;
  const release = (line) => { clearTimeout(hold); hold = 0; line.classList.remove("on"); };
  function ask() {
    const line = h("i", { class: "del-line" });
    const go = h("button", { class: "del-go", type: "button", title: "Hold to delete", "aria-label": `Delete ${p.name}: hold for one second, or press Enter` }, h("span", { text: "Hold to delete" }), line);
    const back = () => { document.removeEventListener("keydown", esc, true); release(line); plain().focus(); };
    const esc = (e) => {
      if (!box.isConnected) return document.removeEventListener("keydown", esc, true);
      if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); back(); }
    };
    const fire = () => { document.removeEventListener("keydown", esc, true); hold = 0; deletePlaylist(p); };
    const start = () => { if (hold) return; line.classList.add("on"); hold = setTimeout(fire, DELETE_HOLD_MS); };
    go.addEventListener("pointerdown", (e) => { if (e.button === 0) start(); });
    for (const ev of ["pointerup", "pointerleave", "pointercancel", "blur"]) go.addEventListener(ev, () => release(line));
    go.addEventListener("keydown", (e) => {
      if (e.repeat || e.metaKey || e.ctrlKey || e.altKey) return;
      if (e.key === "Enter") { e.preventDefault(); fire(); }  // keyboard users can't hold easily: a plain Enter counts
      else if (e.key === " ") { e.preventDefault(); start(); }
    });
    go.addEventListener("keyup", (e) => { if (e.key === " ") release(line); });
    go.addEventListener("click", (e) => e.preventDefault());
    document.addEventListener("keydown", esc, true);
    box.replaceChildren(h("span", { class: "del-pill", role: "group", "aria-label": "Delete playlist?" },
      h("span", { class: "del-q", text: "Delete playlist?" }), h("button", { class: "del-cancel", type: "button", onclick: back }, "Cancel"), go));
    go.focus();
  }
  plain();
  return box;
}
const addButton = (t) => h("button", { class: "icon", title: "Add to playlist", "aria-label": `Add ${t.title} to a playlist`, "data-menu": true, "data-add": true,
  onclick: (e) => { e.stopPropagation(); openAddMenu(e.currentTarget, t); } }, icon("plus"));
for (const id of ["#np-add", "#pnp-add"]) $(id).addEventListener("click", (e) => { e.stopPropagation(); const t = current(); if (t) openAddMenu(e.currentTarget, t); });

// ---------- building blocks ----------
function open(t, list, from) {
  if (t.kind === "album") location.hash = `#/album/${t.album_id}`;
  else if (t.kind === "artist") location.hash = `#/artist/${t.artist_id}`;
  else if (t.kind === "playlist") location.hash = `#/playlist/${t.playlist_id}`;
  else playList(list, list.indexOf(t), from);
}
function card(t, list) {
  const play = t.video_id ? h("button", { class: "play", title: "Play", onclick: (e) => { e.stopPropagation(); open(t, list); } }, icon("play")) : null;
  return h("div", { class: `card ${t.kind}`, tabindex: 0, onclick: () => open(t, list), onkeydown: (e) => e.key === "Enter" && open(t, list),
    oncontextmenu: (e) => { e.preventDefault(); openMenu(e.currentTarget, t); } },
    h("div", { class: "art" }, t.cover ? coverImg(cover(t)) : null, play),
    h("div", { class: "t", text: t.title }),
    h("div", { class: "a", text: t.kind === "artist" ? "Artist" : t.kind === "playlist" ? (artistsOf(t) || "Playlist") : artistsOf(t) }));
}
function shelf(s) {
  return h("section", { class: "shelf" },
    h("h2", { text: s.title }), h("div", { class: "sub", text: s.subtitle || "" }),
    h("div", { class: "row" }, s.items.map((t) => card(t, s.items))));
}
// alone: search results aren't a playlist, so a song plays by itself and Autoplay picks what matches it.
// extra(t, i): more menu items for a row, as [icon, label, fn].
// by(i): who added a row, for a playlist people edit together.
function trackTable(tracks, { numbers = false, alone = false, extra = null, by = null } = {}) {
  const playAt = (i) => alone ? playList([tracks[i]]) : playList(tracks, i);
  if (!tracks.length) return empty("music-notes", "No songs here.");
  return h("table", { class: "tracks" }, h("tbody", {}, tracks.map((t, i) => {
    const more = extra ? extra(t, i) : [];
    const menuBtn = h("button", { class: "icon", title: "More", "data-menu": true, onclick: (e) => { e.stopPropagation(); openMenu(e.currentTarget, t, more); } }, icon("dots-three"));
    const dl = t.owned ? h("span", { class: "icon owned", title: "In your library" }, icon("check-circle"))
      : t.video_id ? h("button", { class: "icon", title: "Download", onclick: (e) => { e.stopPropagation(); download([{ video_id: t.video_id, title: t.title, artist: artistsOf(t) }]); } }, icon("download-simple")) : null;
    return h("tr", { "data-vid": t.video_id || "", ondblclick: () => playAt(i), oncontextmenu: (e) => { e.preventDefault(); openMenu(e.currentTarget, t, more); } },
      h("td", { class: "mono", text: numbers ? i + 1 : "" }, numbers ? null : h("button", { class: "icon", title: "Play", onclick: () => playAt(i) }, icon("play"))),
      h("td", {}, t.cover ? coverImg(cover(t, 80), { class: "thumb" }) : null),
      h("td", {}, h("div", { class: "ttl", text: t.title }), h("div", { class: "sub", text: artistsOf(t) })),
      h("td", { class: "sub hide-sm", text: t.album || "" }),
      h("td", { class: "dur mono", text: fmt(t.duration) }),
      h("td", {}, by ? face(by(i), "small", `Added by ${by(i).name}`) : null, dl, t.video_id ? addButton(t) : null, menuBtn));
  })));
}
function empty(ic, msg, ...extra) { return h("div", { class: "empty" }, icon(ic), h("div", { text: msg }), ...extra); }
const COLD_START = "Genius learns from what you play. Until it knows you, Discover shows what is popular on YouTube Music right now, with no account.";
// An empty page says what goes there and offers one button that fills it.
async function playMix() {
  handoff.detach();
  const asked = TOKEN;
  try {
    const feed = await api("/api/feed");
    if (!TOKEN || TOKEN !== asked) return;
    const s = feed.shelves.find((x) => x.items.filter((t) => t.video_id).length >= 3);
    if (!s) { toast("Nothing to play yet. Try Search.", true); return; }
    playList(s.items.filter((t) => t.video_id), 0, s.title);
  } catch (err) { if (TOKEN && TOKEN === asked) toast(err.message, true); }
}
const FILL = {
  mix: ["play", "Play a mix", playMix],
  search: ["magnifying-glass", "Search music", () => { location.hash = "#/search"; }],
  link: ["link", "Paste a playlist link", () => { location.hash = "#/search"; }],
};
const fillButton = (kind, cls = "btn primary") => { const [ic, label, fn] = FILL[kind]; return h("button", { class: cls, onclick: fn }, icon(ic), label); };
function emptyFill(ic, msg, kind) { return empty(ic, msg, h("div", { style: "margin-top:12px" }, fillButton(kind))); }
function loadingShelves() {
  return [0, 1].map(() => h("section", { class: "shelf skeleton" }, h("h2", { text: " " }),
    h("div", { class: "row" }, Array.from({ length: 6 }, () => h("div", { class: "card" }, h("div", { class: "art" }), h("div", { class: "t" }), h("div", { class: "a" }))))));
}
function failed(err, retry) {
  const el = empty("warning", err.message, h("div", { style: "margin-top:12px" }, h("button", { class: "btn", onclick: retry }, icon("arrow-clockwise"), "Try again")));
  el.classList.add("err");
  return el;
}
function page(title, ...tools) { return h("div", { class: "toolbar" }, h("h1", { text: title }), ...tools); }

// ---------- views ----------
async function vDiscover(refresh = false) {
  const live = fresh();
  const btn = h("button", { class: "btn", onclick: () => vDiscover(true) }, icon("arrow-clockwise"), "Refresh");
  const draw = (feed) => {
    const intro = feed.cold_start ? h("p", { class: "muted", text: COLD_START }) : null;
    view.replaceChildren(...[page("Discover", btn), intro, ...feed.shelves.map(shelf)].filter(Boolean));
    placeFriends();
    markPlaying();
  };
  const cached = !refresh ? swrRead("feed", true) : null;
  if (cached) draw(cached);
  else view.replaceChildren(page("Discover", btn), ...loadingShelves());
  try {
    const asked = TOKEN;
    const feed = await api(`/api/feed?tz=${new Date().getTimezoneOffset()}${refresh ? "&refresh=1" : ""}`);
    if (TOKEN !== asked) return;  // signed out (or someone else signed in) while it loaded: neither save nor draw
    swrWrite("feed", feed, true);
    if (live()) draw(feed);
  } catch (err) { if (live() && !cached) view.replaceChildren(page("Discover", btn), failed(err, () => vDiscover(true))); }
}

const SPOTIFY = /open\.spotify\.com\/|spotify:(playlist|album|track):/;
// A YouTube Music (or YouTube) playlist link, "…?list=<id>": the playlist id, else null.
function ytPlaylistId(q) {
  let u;
  try { u = new URL(String(q).trim()); } catch (e) { return null; }
  if (!/^https?:$/.test(u.protocol) || !/(^|\.)youtube\.com$|^youtu\.be$/.test(u.hostname)) return null;
  // A song link that also names a mix (watch?v=…&list=RD…) is a song, not a playlist; WL/LL need a signed-in account.
  if (u.searchParams.get("v")) return null;
  const id = u.searchParams.get("list");
  return id && /^[A-Za-z0-9_-]{12,64}$/.test(id) ? id : null;
}
let searchState = { q: "", kind: "songs", source: "youtube" };
let searchAbort = null;
function vSearch() {
  const input = h("input", { type: "search", placeholder: "Songs, albums, artists, or paste a Spotify or YouTube Music link", value: searchState.q, style: "flex:1;min-width:240px", "aria-label": "Search" });
  const sourceTabs = h("div", { class: "tabs", role: "tablist", "aria-label": "Search source" }, [
    ["youtube", "YouTube"],
    ["spotify", "Spotify"],
  ].map(([src, label]) =>
    h("button", {
      type: "button",
      role: "tab",
      "aria-selected": searchState.source === src ? "true" : "false",
      class: searchState.source === src ? "on" : "",
      "data-src": src,
      onclick: () => {
        if (searchState.source === src) return;
        searchState.q = input.value.trim();
        searchState.source = src;
        drawKinds();
        run();
      },
    }, src === "spotify" ? icon("spotify-logo") : null, label)));
  const tabs = h("div", { class: "tabs" });
  function drawKinds() {
    const kinds = ["songs", "albums", "artists", "playlists"];
    tabs.replaceChildren(...kinds.map((k) =>
      h("button", { type: "button", class: searchState.kind === k ? "on" : "", onclick: () => { searchState.q = input.value.trim(); searchState.kind = k; run(); } }, k[0].toUpperCase() + k.slice(1))));
  }
  drawKinds();
  const results = h("div", {});
  const form = h("form", { class: "toolbar", onsubmit: (e) => { e.preventDefault(); searchState.q = input.value.trim(); run(); } }, input, sourceTabs, tabs, h("button", { class: "btn primary", type: "submit" }, icon("magnifying-glass"), "Search"));
  view.replaceChildren(page("Search"), form, results);
  input.focus();
  async function run() {
    if (searchAbort) { searchAbort.abort(); searchAbort = null; }
    sourceTabs.querySelectorAll("button").forEach((b) => {
      const on = b.dataset.src === searchState.source;
      b.classList.toggle("on", on);
      b.setAttribute("aria-selected", on ? "true" : "false");
    });
    tabs.querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.textContent.toLowerCase() === searchState.kind));
    const q = searchState.q;
    if (!q) {
      const hint = searchState.source === "spotify"
        ? "Search Spotify's catalog anonymously — songs, albums, artists and playlists play via YouTube Music audio with no account."
        : "Search YouTube Music with no account, or paste a YouTube Music playlist link or a public Spotify playlist, album or track link.";
      results.replaceChildren(empty("magnifying-glass", hint));
      return;
    }
    const list = ytPlaylistId(q);
    if (list) { searchState.q = ""; location.hash = `#/playlist/${list}`; return; }  // cleared: Back returns to Search, not here again
    searchAbort = new AbortController();
    const { signal } = searchAbort;
    results.replaceChildren(h("p", { class: "muted", text: "Searching…" }));
    try {
      if (SPOTIFY.test(q)) {
        const sp = await api(`/api/spotify?link=${encodeURIComponent(q)}`, { signal });
        results.replaceChildren(
          h("div", { class: "panel" }, h("h2", {}, icon("spotify-logo"), ` ${sp.name}`),
            h("p", { text: `${sp.tracks.length} songs${sp.truncated ? " (Spotify's public page lists only the first 100)" : ""}. Each one is matched to YouTube Music on the server; songs without a confident match are skipped, never guessed.` }),
            h("div", { class: "form-row" }, h("button", { class: "btn primary", onclick: () => download([{ spotify: q }], sp.name) }, icon("download-simple"), "Download all"))),
          trackTable(sp.tracks, { numbers: true }));
        return;
      }
      const items = await api(`/api/search?q=${encodeURIComponent(q)}&kind=${searchState.kind}&limit=30&source=${searchState.source}${includeVideos() ? "&videos=1" : ""}`, { signal });
      if (!items.length) return results.replaceChildren(empty("magnifying-glass", `Nothing found for "${q}".`));
      results.replaceChildren(searchState.kind === "songs" ? trackTable(items, { alone: true }) : h("div", { class: "row", style: "grid-auto-flow:row;grid-template-columns:repeat(auto-fill,minmax(150px,1fr))" }, items.map((t) => card(t, items))));
    } catch (err) { if (!err || err.name !== "AbortError") results.replaceChildren(failed(err, run)); }
  }
  run();
}

async function vDetail(kind, id) {
  const live = fresh();
  view.replaceChildren(...loadingShelves());
  try {
    const d = await api(`/api/${kind}/${encodeURIComponent(id)}`);
    if (!live()) return;
    const tracks = d.tracks || d.songs || [];
    const title = d.title || d.name;
    const actions = h("div", { class: "actions" },
      tracks.length ? h("button", { class: "btn primary", onclick: () => playList(tracks) }, icon("play"), "Play") : null,
      kind === "album" ? h("button", { class: "btn", onclick: () => download([{ album_id: id }], title) }, icon("download-simple"), "Download album") : null,
      kind === "playlist" ? h("button", { class: "btn", onclick: () => download([{ playlist_id: id }], title) }, icon("download-simple"), "Download playlist") : null,
      kind !== "artist" ? h("button", { class: "btn", onclick: () => share({ kind, title, artists: d.artists || [], album_id: id, playlist_id: id }) }, icon("export"), "Share") : null,
      kind !== "artist" && tracks.length ? h("button", { class: "btn", onclick: () => copyText(songList(title, tracks), "Song list copied") }, icon("copy"), "Copy song list") : null,
      kind === "artist" ? h("button", { class: "btn", onclick: () => hide({ kind: "artist", key: title, ref: id, label: title }) }, icon("eye-slash"), "Hide from agents") : null);
    const sub = kind === "album" ? [ (d.artists || []).join(", "), d.year ].filter(Boolean).join(" · ") : kind === "artist" ? "Artist" : "Playlist";
    const parts = [
      h("button", { class: "btn", style: "margin-bottom:14px", onclick: () => history.back() }, icon("caret-left"), "Back"),
      h("div", { class: `hero ${kind}` }, d.cover ? h("img", { src: cover(d, 400), alt: "" }) : h("div"), h("div", {}, h("div", { class: "muted", text: sub }), h("h1", { text: title }), actions)),
      kind === "artist" ? h("h2", { class: "shelf", text: "Top songs" }) : null,
      trackTable(tracks, { numbers: kind === "album" }),
    ];
    if (kind === "artist") {
      for (const [label, items] of [["Albums", d.albums], ["Singles", d.singles], ["Fans also like", d.related]]) {
        if (items && items.length) parts.push(h("div", { style: "height:22px" }), shelf({ title: label, items }));
      }
    }
    view.replaceChildren(...parts.filter(Boolean));
    markPlaying();
  } catch (err) { if (live()) view.replaceChildren(failed(err, () => vDetail(kind, id))); }
}

// One of your own playlists. quiet: redraw in place (after a remove or rename) instead of showing the loading shelves.
async function vMyPlaylist(id, quiet = false) {
  const live = fresh();
  if (!quiet) { view.replaceChildren(...loadingShelves()); loadPlaylists(); }
  try {
    const d = await api(`/api/my/playlists/${encodeURIComponent(id)}`);
    if (!live()) return;
    const tracks = d.items.map((i) => i.track);
    const shuffled = () => tracks.map((t) => [Math.random(), t]).sort((a, b) => a[0] - b[0]).map((x) => x[1]);
    const redraw = () => { loadPlaylists(); vMyPlaylist(id, true); };
    const rename = async () => {
      const name = (prompt("Rename playlist", d.name) || "").trim();
      if (!name || name === d.name) return;
      try { await api(`/api/my/playlists/${encodeURIComponent(id)}`, { method: "PUT", body: { name } }); redraw(); } catch (err) { toast(err.message, true); }
    };
    const dropItem = (item) => async () => {
      try { await api(`/api/playlists/${encodeURIComponent(id)}/items/${item.id}`, { method: "DELETE" }); toast(`Removed from ${d.name}`); redraw(); } catch (err) { toast(err.message, true); }
    };
    const first = tracks.find((t) => t.cover);
    const mine = !d.role || d.role === "owner", canEdit = d.role !== "viewer";
    const again = () => { if (d.state === "importing") setTimeout(() => { if (live()) vMyPlaylist(id, true); }, 1500); };
    if (PHONE()) {
      pPlaylist({ title: d.name, by: mine ? null : d.by, tracks, note: d.state === "importing" ? "Still bringing in songs…" : "Playlist",
        buttons: [mine ? ["export", d.shared ? "Shared" : "Share", () => openShare(id, d.name)] : ["copy", "Save a copy", () => copyJoined(d)]],
        more: [...(tracks.length > 1 ? [["play", "Shuffle", () => playList(shuffled(), 0, d.name)]] : []),
          ...(mine ? [["playlist", "Rename", rename], ["trash", "Delete playlist", () => deletePlaylist({ id, name: d.name })]] : [["x", "Remove from your library", () => leavePlaylist(d)]])],
        extra: canEdit ? (i) => [["trash", "Remove from playlist", dropItem(d.items[i])]] : null, added: d.shared ? (i) => d.items[i].added_by || d.by : null,
        hint: canEdit ? "Press + on any song to add it here." : "" });
      again();
      return;
    }
    view.replaceChildren(
      h("div", { class: "hero playlist" }, first ? h("img", { src: cover(first, 400), alt: "" }) : h("div"),
        h("div", {}, h("div", { class: "muted", text: "Playlist" }), h("h1", { text: d.name }), mine ? null : byLine(d.by), h("div", { class: "muted", text: `${tracks.length} ${tracks.length === 1 ? "song" : "songs"}` }),
          h("div", { class: "actions" },
            tracks.length ? h("button", { class: "btn primary", onclick: () => playList(tracks, 0, d.name) }, icon("play"), "Play") : null,
            tracks.length > 1 ? h("button", { class: "btn", onclick: () => playList(shuffled(), 0, d.name) }, "Shuffle") : null,
            ...sharedActions({ ...d, role: d.role || "owner" }),
            mine ? h("button", { class: "btn", onclick: rename }, "Rename") : null,
            mine ? deleteControl({ id, name: d.name }) : null))),
      ...(d.state === "importing" ? [h("p", { class: "muted", text: "Still bringing in songs…" })] : []),
      tracks.length ? trackTable(tracks, { extra: (t, i) => canEdit ? [["trash", "Remove from playlist", dropItem(d.items[i])]] : [], by: d.shared ? (i) => d.items[i].added_by || d.by : null })
        : empty("music-notes", "No songs yet. Press + on any song, or right-click it, to add it here."));
    markPlaying();
    again();
  } catch (err) { if (live()) view.replaceChildren(failed(err, () => vMyPlaylist(id))); }
}

async function vLibrary() {
  const live = fresh();
  view.replaceChildren(page("Library"), h("p", { class: "muted", text: "Loading…" }));
  try {
    const rows = await api("/api/library?limit=500");
    if (!live()) return;
    const tracks = rows.map((r) => ({ ...r, owned: true, duration: null }));
    view.replaceChildren(page("Library", h("span", { class: "muted", text: `${rows.length} downloaded by tapedeck` }),
      h("a", { class: "btn", href: "#/import" }, icon("arrow-circle-down"), "Bring your library")),
      rows.length ? trackTable(tracks) : emptyFill("music-notes", "Songs you download show up here. Paste a Spotify or YouTube Music playlist link to bring a whole list.", "link"));
    markPlaying();
  } catch (err) { if (live()) view.replaceChildren(page("Library"), failed(err, vLibrary)); }
}

let activityTimer = null;
async function vActivity() {
  const live = fresh();
  clearTimeout(activityTimer);
  try {
    const jobs = await api("/api/jobs?limit=50");
    if (!live()) return;
    const table = jobs.length ? h("table", { class: "table" },
      h("thead", {}, h("tr", {}, ["#", "Download", "Started by", "Progress", "Status", "When", ""].map((c) => h("th", { text: c })))),
      h("tbody", {}, jobs.map((j) => h("tr", {},
        h("td", { class: "mono", text: j.id }), h("td", { text: j.label || "download" }),
        h("td", {}, j.actor === "agent" ? h("span", {}, icon("robot"), " agent") : h("span", {}, icon("user-circle"), " you")),
        h("td", { class: "mono", text: `${j.done || 0}${j.total ? `/${j.total}` : ""}${j.failed ? `, ${j.failed} failed` : ""}` }),
        h("td", {}, h("span", { class: `pill ${j.status}`, text: j.status || "done", title: j.error || "" })),
        h("td", { class: "muted", text: (j.created || "").slice(0, 16).replace("T", " ") }),
        h("td", {}, j.done && j.status !== "undone" ? h("button", { class: "btn danger", onclick: () => undo(j) }, icon("arrow-counter-clockwise"), "Undo") : null)))))
      : emptyFill("list-checks", "Downloads you or an agent start show up here.", "search");
    view.replaceChildren(page("Activity", h("button", { class: "btn", onclick: vActivity }, icon("arrow-clockwise"), "Refresh")), table);
    if (jobs.some((j) => j.status === "queued" || j.status === "running")) activityTimer = setTimeout(() => live() && vActivity(), 3000);
  } catch (err) { if (live()) view.replaceChildren(page("Activity"), failed(err, vActivity)); }
}
async function undo(j) {
  if (!confirm(`Delete the ${j.done} file(s) download #${j.id} added to your library?`)) return;
  try { const r = await api(`/api/jobs/${j.id}/undo`, { method: "POST" }); toast(`Removed ${r.removed} file(s)`); (PHONE() ? pActivity : vActivity)(); }
  catch (err) { toast(err.message, true); }
}
let busyTimer = null, lastBusyAt = 0;
async function pollBusy(force = false) {
  const now = Date.now();
  if (!force && now - lastBusyAt < 15000) return;
  lastBusyAt = now;
  clearTimeout(busyTimer);
  try {
    const jobs = await api("/api/jobs?limit=20");
    const n = jobs.filter((j) => j.status === "queued" || j.status === "running").length;
    $("#busy").hidden = !n;
    $("#busy").textContent = n;
    $("#tab-badge").hidden = !n;
    $("#tab-badge").textContent = n;
    if (PHONE()) pJobs(jobs);
    if (n) busyTimer = setTimeout(() => pollBusy(true), 4000);
  } catch { /* the badge is best-effort */ }
}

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

function dropFeedCache() {
  SWR.delete("feed");
  try { localStorage.removeItem("tapedeck.swr.feed"); } catch {}
}

function dataPrivacySections(phone, pset, st, onRefresh) {
  const sections = [];
  const isAdmin = Boolean(pset && !(pset instanceof Error));
  const expBtn = h("button", { type: "button", class: phone ? "p-btn" : "btn", onclick: downloadExport }, icon("download-simple"), "Export my data (JSON)");
  const clearBtn = twoClickButton("Clear listening history", "Click again to clear", phone ? "p-btn" : "btn", "trash", async () => {
    try {
      const r = await api("/api/history", { method: "DELETE" });
      dropFeedCache();
      toast(r.removed === 1 ? "Cleared 1 play" : `Cleared ${r.removed || 0} plays`);
      onRefresh();
    } catch (err) { toast(err.message, true); }
  });
  sections.push(...sharingPanel(phone));
  const resetLabel = isAdmin ? "Reset taste & YouTube ID" : "Reset taste";
  const resetTasteBtn = twoClickButton(resetLabel, "Click again to reset", phone ? "p-btn" : "btn", "arrow-counter-clockwise", async () => {
    try {
      const r = await api("/api/privacy/reset-taste", { method: "POST" });
      dropFeedCache();
      toast(`Reset taste (${r.removed || 0} items removed; library & playlists kept)`);
      onRefresh();
    } catch (err) { toast(err.message, true); }
  });
  if (phone) {
    sections.push(...pCap("Your data", "Instant export and instant erase — downloaded files and playlists are never deleted."));
    sections.push(h("div", { class: "p-box pad" },
      h("div", { class: "p-acts", style: "display:flex;flex-direction:column;gap:8px" }, expBtn, clearBtn, resetTasteBtn)));
  } else {
    sections.push(h("div", { class: "panel" }, h("h2", { text: "Your data" }),
      h("p", { text: "Download a copy of your listening history, likes, playlists and rules right away, or erase your history and taste instantly. Downloaded .m4a files and playlists stay untouched." }),
      h("div", { class: "form-row", style: "gap:8px;flex-wrap:wrap" }, expBtn, clearBtn, resetTasteBtn)));
  }

  if (pset && !(pset instanceof Error)) {
    const toggleReport = async (next) => {
      try {
        await api("/api/privacy/settings", { method: "PUT", body: { visitor_reporting: next } });
        dropFeedCache();
        toast(next ? "YouTube personalized shelves enabled" : "YouTube play reporting paused (local-only Genius)");
        onRefresh();
      } catch (err) { toast(err.message, true); onRefresh(); }
    };
    const resetVisitor = h("button", { type: "button", class: phone ? "p-btn" : "btn", disabled: !pset.has_visitor_id, onclick: async () => {
      resetVisitor.disabled = true;
      try {
        await api("/api/privacy/visitor/reset", { method: "POST" });
        dropFeedCache();
        toast("Anonymous YouTube ID wiped");
        onRefresh();
      } catch (err) { toast(err.message, true); resetVisitor.disabled = false; }
    } }, icon("trash"), pset.has_visitor_id ? "Reset YouTube ID" : "No YouTube ID saved");

    if (phone) {
      const sw = h("button", { class: "p-tog", role: "switch", "aria-checked": pset.visitor_reporting ? "true" : "false",
        "aria-label": "YouTube Music personalized shelves", onclick: () => toggleReport(sw.getAttribute("aria-checked") !== "true") });
      sections.push(...pCap("YouTube Music personalization", "Plays are reported under one anonymous ID with no Google account. Turn off for local-only Genius."));
      sections.push(h("div", { class: "p-box" },
        h("div", { class: "p-set", ...tap((e) => { if (e.target !== sw) sw.click(); }) },
          h("div", { class: "p-t" }, h("b", { text: "Anonymous YouTube shelves" }), h("span", { text: pset.visitor_reporting ? "On · tunes YouTube home shelves" : "Off · nothing reported to YouTube" })), sw),
        h("div", { class: "p-set" },
          h("div", { class: "p-t" }, h("b", { text: "Anonymous YouTube ID" }), h("span", { text: pset.has_visitor_id ? "Saved locally on server" : "None saved" })), resetVisitor)));
    } else {
      sections.push(h("div", { class: "panel" }, h("h2", { text: "YouTube Music personalization" }),
        h("p", { text: "By default, public owner plays tune an anonymous YouTube Music visitor ID (no Google account) for YouTube home shelves. Turn this off to run local-only Genius without reporting plays, or wipe the saved ID anytime." }),
        h("div", { class: "toggles" }, h("label", { class: "toggle" },
          h("input", { type: "checkbox", checked: pset.visitor_reporting ? true : null, onchange: (e) => toggleReport(e.target.checked) }),
          h("span", { text: "Tune anonymous YouTube Music shelves (visitor_id)" }))),
        h("div", { class: "form-row", style: "margin-top:10px;align-items:center;gap:12px" },
          resetVisitor, h("span", { class: "muted", text: pset.has_visitor_id ? "Saved on server" : "No ID saved" }))));
    }
  }

  if (st && !(st instanceof Error) && typeof st.proxy_configured === "boolean") {
    const label = st.proxy_configured ? `Proxy active: ${st.proxy_url}` : "Direct (uses system VPN like Proton VPN automatically)";
    if (phone) {
      sections.push(...pCap("Network & proxy"));
      sections.push(h("a", { class: "p-box", href: "#/system", style: "display:block;text-decoration:none;color:inherit" },
        h("div", { class: "p-set" },
          h("div", { class: "p-t" }, h("b", { text: "Outbound proxy" }), h("span", { text: label })),
          h("i", { class: "ph ph-caret-right p-go" }))));
    } else {
      sections.push(h("div", { class: "panel" }, h("h2", { text: "Network & proxy" }),
        h("p", { text: label }),
        h("a", { class: "btn", href: "#/system" }, icon("gear"), "Configure in System")));
    }
  }
  return sections;
}

function proxyPanel(phone, pinfo, onRefresh) {
  if (!pinfo || pinfo instanceof Error) return null;
  const input = h("input", {
    class: phone ? "p-inp" : "",
    type: "text",
    value: pinfo.url || "",
    placeholder: "socks5://127.0.0.1:1080 or http://user:pass@host:8080",
    autocapitalize: "none",
    autocomplete: "off",
    spellcheck: "false",
    "aria-label": "Proxy URL",
    style: phone ? "" : "min-width:340px;flex:1",
  });
  const result = h("p", { class: "muted", text: pinfo.configured ? `Active: ${pinfo.url}` : "Direct connection · if Proton VPN (or another VPN) is running on this machine, Tapedeck routes through it automatically." });
  const testBtn = h("button", { type: "button", class: phone ? "p-btn" : "btn", onclick: async () => {
    testBtn.disabled = true;
    testBtn.lastChild.textContent = "Testing…";
    try {
      const r = await api("/api/proxy/test", { method: "POST", body: { url: input.value.trim() || null } });
      result.textContent = r.detail;
      toast(r.detail, !r.ok);
    } catch (err) { result.textContent = err.message; toast(err.message, true); }
    finally { testBtn.disabled = false; testBtn.lastChild.textContent = "Test connection"; }
  } }, icon("wifi-high"), h("span", { text: "Test connection" }));
  const saveBtn = h("button", { type: "submit", class: phone ? "p-btn pri" : "btn primary" }, icon("check"), "Save proxy");
  const clearBtn = pinfo.configured ? h("button", { type: "button", class: phone ? "p-btn" : "btn", onclick: async () => {
    try { await api("/api/proxy", { method: "PUT", body: { url: "" } }); dropFeedCache(); toast("Proxy cleared — using direct / system VPN"); onRefresh(); }
    catch (err) { toast(err.message, true); }
  } }, icon("x"), "Clear") : null;
  const form = h("form", {
    class: phone ? "" : "form-row",
    style: phone ? "display:flex;flex-direction:column;gap:8px" : "gap:8px;flex-wrap:wrap;align-items:center",
    onsubmit: async (e) => {
      e.preventDefault();
      saveBtn.disabled = true;
      try {
        const saved = await api("/api/proxy", { method: "PUT", body: { url: input.value.trim() || null } });
        dropFeedCache();
        toast(saved.configured ? "Proxy saved and applied" : "Proxy cleared");
        onRefresh();
      } catch (err) { toast(err.message, true); }
      finally { saveBtn.disabled = false; }
    },
  }, input, testBtn, saveBtn, clearBtn);
  return h("div", { class: phone ? "p-box pad" : "panel" },
    phone ? h("h4", {}, icon("shield-check"), "Proxy & VPN") : h("h2", {}, icon("shield-check"), " Proxy & VPN"),
    h("p", { text: "Route YouTube Music, Spotify catalog, and cover art through an HTTP or SOCKS5 proxy. Changes apply live with no restart. Leave blank to use your system VPN (such as Proton VPN)." }),
    form, result);
}

async function vPrivacy() {
  const live = fresh();
  const kind = h("select", { "aria-label": "Kind" }, ["artist", "song", "album"].map((k) => h("option", { value: k, text: k[0].toUpperCase() + k.slice(1) })));
  const key = h("input", { type: "text", placeholder: "Artist name, or a song/album id", style: "min-width:260px" });
  const add = h("form", { class: "form-row", onsubmit: async (e) => {
    e.preventDefault();
    if (!key.value.trim()) return;
    await hide({ kind: kind.value, key: key.value.trim(), label: key.value.trim() });
    vPrivacy();
  } }, h("div", { class: "field" }, h("label", { text: "Hide" }), kind), h("div", { class: "field" }, h("label", { text: "Which" }), key), h("button", { class: "btn primary", type: "submit" }, icon("eye-slash"), "Hide from agents"));
  const explain = h("div", { class: "panel" }, h("h2", { text: "What agents see" }),
    h("p", { text: "Agents (Claude over MCP, or anything using the agent token) get your feed, library, likes, top artists and download history with everything below removed. They never see file paths, play times or this list, and they can't change it." }),
    h("p", { text: "Public search results are not filtered, because an empty search would itself reveal what is hidden. Hidden songs simply show as not in your library." }),
    h("p", { text: "Hide things from any song's ⋯ menu, or add a rule here." }), add);
  const perms = h("div", { class: "panel" }, h("h2", { text: "What agents may do" }), h("p", { class: "muted", text: "Loading…" }));
  api("/api/permissions").then((p) => {
    const labels = { library: "See your library", feed: "See your feed and top artists", likes: "See your likes",
      download: "Start downloads", jobs: "See download activity" };
    const toggles = Object.entries(labels).map(([k, label]) => h("label", { class: "toggle" },
      h("input", { type: "checkbox", checked: p[k] ? true : null, onchange: (e) => savePerm({ [k]: e.target.checked }) }), h("span", { text: label })));
    const undo = h("select", { "aria-label": "Undo downloads", onchange: (e) => savePerm({ undo: e.target.value }) },
      [["off", "Never"], ["own", "Only downloads an agent started"], ["all", "Any download"]].map(([v, t]) =>
        h("option", { value: v, text: t, selected: p.undo === v ? true : null })));
    perms.replaceChildren(h("h2", { text: "What agents may do" }),
      h("p", { text: "Agents can always search the public catalog. Everything else is up to you, and agents can read these settings so they know what they're allowed." }),
      h("div", { class: "toggles" }, toggles), h("div", { class: "form-row" }, h("div", { class: "field" }, h("label", { text: "Undo downloads" }), undo)));
  }).catch((err) => perms.replaceChildren(failed(err, vPrivacy)));
  async function savePerm(change) {
    try { await api("/api/permissions", { method: "PUT", body: change }); toast("Saved"); }
    catch (err) { toast(err.message, true); vPrivacy(); }
  }
  const [rules, pset, st] = await Promise.all(["/api/private", "/api/privacy/settings", "/api/status"].map((u) => api(u).catch((err) => err)));
  if (!live()) return;
  const dataSections = dataPrivacySections(false, pset, st, vPrivacy);
  if (rules instanceof Error) {
    view.replaceChildren(page("Privacy"), ...dataSections, rules.status === 403 ? "" : failed(rules, vPrivacy));
    return;
  }
  const list = rules.length ? h("table", { class: "table" }, h("thead", {}, h("tr", {}, ["Kind", "Hidden", "Since", ""].map((c) => h("th", { text: c })))),
    h("tbody", {}, rules.map((r) => h("tr", {}, h("td", { text: r.kind }), h("td", { text: r.label || r.key }),
      h("td", { class: "muted", text: new Date(r.created * 1000).toLocaleDateString() }),
      h("td", {}, h("button", { class: "btn", onclick: async () => { await api(`/api/private/${r.id}`, { method: "DELETE" }); toast(`Agents can see ${r.label || r.key} again`); vPrivacy(); } }, icon("trash"), "Unhide"))))))
    : empty("shield-check", "Nothing hidden. Agents see your listening, minus file paths and play times.");
  view.replaceChildren(page("Privacy"), ...dataSections, perms, explain, list);
}

const INCLUDE_VIDEOS_KEY = "tapedeck_include_videos";
function includeVideos() {
  try { return localStorage.getItem(INCLUDE_VIDEOS_KEY) === "1"; } catch { return false; }
}
function setIncludeVideos(on) {
  try { localStorage.setItem(INCLUDE_VIDEOS_KEY, on ? "1" : "0"); } catch {}
}
function searchSettingsPanel(phone, redraw) {
  const on = includeVideos();
  const toggle = () => { setIncludeVideos(!on); toast(!on ? "Video songs included in search" : "Official songs only in search"); redraw(); };
  if (phone) {
    return h("div", { class: "p-box pad" },
      h("h4", {}, icon("play-circle"), "Search"),
      h("p", { text: "Include user-uploaded tracks and unreleased songs from YouTube videos in search results." }),
      h("div", { class: "p-set" },
        h("div", { class: "p-t" }, h("b", { text: "Include video songs" }), h("span", { text: on ? "Showing official songs and YouTube video uploads" : "Official YouTube Music songs only" })),
        h("button", { class: `p-btn${on ? " pri" : ""}`, onclick: toggle }, on ? "On" : "Off")));
  }
  return h("div", { class: "panel" },
    h("h2", {}, icon("play-circle"), " Search"),
    h("p", { text: "Include user-uploaded tracks, live versions and unreleased songs from YouTube videos alongside official YouTube Music songs." }),
    h("div", { class: "form-row" },
      h("button", { class: `btn${on ? " primary" : ""}`, onclick: toggle }, icon("play-circle"), on ? "Include video songs: On" : "Include video songs: Off")));
}

async function vSystem() {
  const live = fresh();
  try {
    const [s, pinfo] = await Promise.all([api("/api/status"), api("/api/proxy").catch((err) => err)]);
    if (!live()) return;
    const rows = [["tapedeck", s.version], ["yt-dlp", s.yt_dlp], ["Downloads", s.downloads], ["Queue", s.queue], ["Navidrome rescans", s.navidrome ? "on" : "off"],
      ["YouTube audio", s.youtube.youtube == null ? "not checked yet" : `${s.youtube.youtube ? "reachable" : "BLOCKED"} (${s.youtube.detail})`],
      ...(typeof s.proxy_configured === "boolean" ? [["Proxy", s.proxy_configured ? s.proxy_url : "direct / system VPN"]] : []),
      ["Listening events", s.events], ["Privacy rules", s.private_rules], ["Feed age", s.feed_age == null ? "not built yet" : `${Math.round(s.feed_age / 60)} min`], ["Library folder", s.library]];
    const mcp = `${location.origin}/mcp`;
    const check = h("button", { class: "btn", onclick: async () => {
      check.disabled = true; check.textContent = "Checking…";
      try { const r = await api("/api/check-stream", { method: "POST" }); toast(r.youtube ? "YouTube audio is reachable" : `Blocked: ${r.detail}`, !r.youtube); }
      catch (err) { toast(err.message, true); }
      vSystem();
    } }, icon("arrow-clockwise"), "Check YouTube");
    view.replaceChildren(page("System", check, h("button", { class: "btn", onclick: signOut }, "Sign out")),
      h("div", { class: "panel" }, h("h2", { text: "Status" }), h("dl", { class: "kv" }, rows.flatMap(([k, v]) => [h("dt", { text: k }), h("dd", { class: "mono", text: v ?? "" })]))),
      proxyPanel(false, pinfo, vSystem),
      searchSettingsPanel(false, vSystem),
      h("div", { class: "panel" }, h("h2", {}, icon("wifi-high"), " Listen anywhere"),
        h("p", { text: "Play Tapedeck on your phone away from home, through Tailscale." }),
        h("a", { class: "btn", href: "#/anywhere" }, "How it works")),
      pairPanel(false),
      h("div", { class: "panel" }, h("h2", {}, icon("arrow-circle-down"), " Bring your library"),
        h("p", { text: "Move your playlists, liked songs and followed artists from Spotify, Apple Music or YouTube Music." }),
        h("a", { class: "btn", href: "#/import" }, "Bring your library")),
      h("div", { class: "panel" }, h("h2", {}, icon("robot"), " Connect an agent"),
        h("p", { text: "Agents connect over MCP with the agent token, so they always get the privacy-filtered view. Print the token on the server with the command below; never give an agent the owner token." }),
        h("pre", { class: "mono", text: `tapedeck token --show agent\n\nclaude mcp add --transport http tapedeck ${mcp} \\\n  --header "Authorization: Bearer <agent token>"` })));
  } catch (err) { if (live()) view.replaceChildren(page("System"), failed(err, vSystem)); }
}

// ---------- Pair a phone ----------
// A one-time code (works once, for a few minutes) that the Tapedeck phone app scans to sign in to this account. The QR
// holds tapedeck://pair-login?server=<this address>&code=<code>: never the session token or the password.
// qrcode.js (qrcode-generator 2.0.4, MIT) loads only when a code is made.
let qrLib = null;
function loadQr() {
  qrLib = qrLib || new Promise((resolve, reject) => document.head.append(h("script", { src: "qrcode.js",
    onload: () => resolve(window.qrcode), onerror: () => { qrLib = null; reject(new Error("Could not load the QR code")); } })));
  return qrLib;
}
const pairLink = (code) => `tapedeck://pair-login?server=${encodeURIComponent(location.origin)}&code=${encodeURIComponent(code)}`;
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
function pairPanel(phone) {
  const area = h("div", { class: "pair" });
  let timer = null;
  const start = h("button", { class: phone ? "p-btn" : "btn", onclick: make }, icon("link"), h("span", { text: "Pair a phone" }));
  async function make() {
    start.disabled = true;
    clearInterval(timer);
    try {
      const [made, qrcode] = await Promise.all([api("/api/pair", { method: "POST" }), loadQr()]);
      const ends = Date.now() + made.expires_in * 1000, left = h("span");
      area.replaceChildren(qrSvg(qrcode, pairLink(made.code)),
        h("div", { class: "pair-side" }, h("p", { text: "Or type this code in the phone app:" }),
          h("p", { class: "mono pair-code", text: made.code.match(/.{1,4}/g).join("-") }),
          h("p", { class: "pair-left" }, icon("timer"), " ", left)));
      const tick = () => {
        const s = Math.max(0, Math.ceil((ends - Date.now()) / 1000));
        if (!area.isConnected || !s) clearInterval(timer);
        if (s) left.textContent = `Expires in ${fmt(s)}`;
        else area.replaceChildren(h("p", { text: "That code expired. Make a new one when the phone is ready." }));
      };
      tick();
      timer = setInterval(tick, 1000);
      start.lastChild.textContent = "New code";
    } catch (err) { toast(err.message, true); }
    finally { start.disabled = false; }
  }
  const local = ["localhost", "127.0.0.1", "[::1]"].includes(location.hostname);
  return h("div", { class: phone ? "p-box pad" : "panel" },
    phone ? h("h4", {}, icon("link"), "Pair a phone") : h("h2", {}, icon("link"), " Pair a phone"),
    h("p", { text: "Sign in on the Tapedeck phone app without a password: scan this code with the app. The code works once, for 5 minutes, and signs the phone in to this account." }),
    local ? h("p", { text: "This page is open at a local address your phone can't reach. Open it at your server's network address to make a code that points there." }) : null,
    area, start);
}

// ---------- Listen anywhere (help) ----------
// The Mac app does the setup (Tapedeck menu › Listen Anywhere…); this page explains it to the phone in hand.
// A *.ts.net address means the page came through Tailscale Serve, which works away from home.
function anywhereParts() {
  const viaTs = location.hostname.endsWith(".ts.net");
  const status = viaTs
    ? h("p", { class: "aw-ok" }, icon("check-circle"), " You're connected through Tailscale. This address works anywhere your phone has internet.")
    : h("p", { class: "aw-home" }, icon("wifi-high"), " You're on your home network. This address only works at home.");
  const steps = (items) => h("ol", { class: "aw-steps" }, items.map((t) => h("li", { text: t })));
  return [
    status,
    h("p", { text: "Tapedeck runs on your own Mac, not on our servers. That's why there are no ads and no Tapedeck account. To play it away from home (at work, in the car, on cellular), your phone needs a private line to that Mac. An app called Tailscale makes that line. You sign in to Tailscale, not to us." }),
    h("h3", { text: "On your Mac" }),
    steps(["Open Tapedeck.", "In the menu bar, choose Tapedeck › Listen Anywhere…", "Follow the steps. It shows a code for your phone at the end."]),
    h("h3", { text: "On your phone" }),
    h("ol", { class: "aw-steps" },
      h("li", {}, "Install Tailscale from the ", h("a", { href: "https://apps.apple.com/us/app/tailscale/id1470499037", target: "_blank", rel: "noopener", text: "App Store" }),
        " or ", h("a", { href: "https://play.google.com/store/apps/details?id=com.tailscale.ipn", target: "_blank", rel: "noopener", text: "Google Play" }), "."),
      ["Sign in with the same account as on your Mac.", "Scan the code the Mac shows, or open the https:// address it gives you.", "Add it to your Home Screen: in Safari tap Share › Add to Home Screen. Tapedeck then opens like an app."].map((t) => h("li", { text: t }))),
    h("h3", { text: "If it stops working" }),
    h("p", { text: "Your Mac has to be on and awake, and Tailscale has to be on, both on the Mac and on your phone. On the Mac, Listen Anywhere › Check shows what's wrong, with one button to fix each thing." }),
  ];
}
function vAnywhere() {
  view.replaceChildren(page("Listen anywhere"), h("div", { class: "panel aw" }, ...anywhereParts()));
}
function pAnywhere() {
  view.classList.add("p-pg");
  view.replaceChildren(pNav("#/system"), pTitle("Listen anywhere"), h("div", { class: "p-box pad aw" }, ...anywhereParts()));
}

// ---------- Bring your library: a Spotify, Apple Music or YouTube Music account export ----------
const IMPORT_GUIDE = [
  { name: "Spotify", ic: "spotify-logo", link: "https://www.spotify.com/account/privacy/", linkText: "Spotify privacy settings",
    steps: ["Open your Spotify privacy settings and sign in.", "Under Download your data, tick Account data (and Extended streaming history, if you want your listening history too) and ask for it.",
      "Spotify emails you a link. It can take up to 5 days.", "Download the zip and drop it here."] },
  { name: "Apple Music", ic: "music-notes", link: "https://privacy.apple.com/", linkText: "Apple Data and Privacy",
    steps: ["Fastest, on a Mac: open Music, choose File > Library > Export Library, and drop the Library.xml file here.",
      "Or: on Apple Data and Privacy, ask for a copy of your data and pick Apple Media Services information.",
      "Apple emails you when it is ready. It can take up to 7 days.", "Download the zip and drop it here."] },
  { name: "YouTube Music", ic: "music-notes", link: "https://takeout.google.com/", linkText: "Google Takeout",
    steps: ["Open Google Takeout. Click Deselect all, then tick YouTube and YouTube Music.",
      "Under All YouTube data included, keep music library, playlists and subscriptions. Untick videos to keep the file small.",
      "Google emails you a link. It can take hours or days.", "Download the zip and drop it here."] },
];
// Files a browser picks out of an unpacked export folder: the library files, never play history or videos.
// Spotify's listening history is kept (it counts in your Recap); other services' play history and videos are not.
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
    job.history && job.history.added ? `${n(job.history.added)} plays from your Spotify history, now counted in your Recap` : null,
    job.history && job.history.plays && !job.history.added ? `Your Spotify history (${n(job.history.plays)} plays) was already here` : null,
    job.artists.total ? `${n(job.artists.matched)} of ${n(job.artists.total)} artists found. They shape your Discover feed.` : null,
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
async function importView(phone = false) {
  clearTimeout(importTimer);
  const live = fresh();
  const status = h("div", { class: "imp-status" });
  const note = h("p", { class: "muted imp-note", hidden: true });  // what an upload left out; progress polls don't touch it
  const zipIn = h("input", { type: "file", accept: ".zip,.xml,.json,.csv,.txt,application/zip", hidden: true, onchange: () => go([...zipIn.files]) });
  const dirIn = h("input", { type: "file", webkitdirectory: true, hidden: true, onchange: () => go([...dirIn.files]) });
  const drop = h("div", { class: "imp-drop", tabindex: "0" }, icon("arrow-circle-down"),
    h("b", { text: phone ? "Choose your export" : "Drop the zip or folder here" }),
    h("p", { class: "muted", text: "Tapedeck reads your playlists, liked songs, followed artists and Spotify listening history." }),
    h("div", { class: "imp-btns" },
      h("button", { class: phone ? "p-btn pri" : "btn primary", type: "button", onclick: () => zipIn.click() }, icon("plus"), "Choose file"),
      phone ? null : h("button", { class: "btn", type: "button", onclick: () => dirIn.click() }, icon("plus"), "Choose folder")),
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
    const redraw = () => { if (!live() && location.hash.startsWith("#/import")) importView(phone); };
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
    if (!here() || (importSending && !(job && job.state === "matching"))) return;  // keep "still uploading" up
    drop.hidden = job && job.state === "matching";
    status.replaceChildren(job ? importProgress(job) : "");
    if (job && job.state === "matching") importTimer = setTimeout(poll, 1500);
  }
  async function poll() { try { show(await api("/api/my/import")); } catch { if (here() && TOKEN) importTimer = setTimeout(poll, 5000); } }
  const guide = h("div", { class: "imp-guide" }, IMPORT_GUIDE.map((g) => h("section", { class: phone ? "p-box pad" : "panel" },
    h(phone ? "h4" : "h2", {}, icon(g.ic), ` ${g.name}`),
    h("ol", {}, g.steps.map((t) => h("li", { text: t }))),
    h("a", { href: g.link, target: "_blank", rel: "noopener", class: "imp-link" }, g.linkText, " ", icon("link")))));
  if (importSending) {  // came back while an upload from an earlier visit is still on its way
    drop.querySelectorAll("button").forEach((b) => { b.disabled = true; });
    status.replaceChildren(h("p", { class: "muted", text: "Your export is still uploading. This page updates when it lands." }));
  }
  const intro = h("p", { class: "imp-intro", text: "Leaving Spotify, Apple Music or YouTube Music? Ask the service for a copy of your data, then drop it here. Your playlists, liked songs and followed artists come over in one go." });
  const top = phone ? [pNav("#/library"), pTitle("Bring your library")] : [page("Bring your library")];
  view.replaceChildren(...top, h("div", { class: phone ? "imp phone" : "imp" }, intro, drop, status, note, guide));
  if (phone) view.classList.add("p-pg");
  try { show(await api("/api/my/import")); } catch { /* no import yet, or offline: the page still works */ }
}
const vImport = () => importView(false);
const pImport = () => importView(true);

// ---------- phone layout (below 760 px) ----------
// The desktop views above stay as they are. On a phone, route() hands each page to a p* view, and the dock
// (capsule mini player, tab pill, search button) replaces the side nav and the player bar.
const phoneQuery = matchMedia("(max-width: 760px)");
const PHONE = () => phoneQuery.matches;
const ficon = (name) => h("i", { class: `ph fill ph-${name}` });
document.body.classList.toggle("phone", PHONE());
phoneQuery.addEventListener("change", () => {
  document.body.classList.toggle("phone", PHONE());
  closeMenu();
  renderNow();  // the side that was hidden skipped its updates while the other one showed
  audio.dispatchEvent(new Event("timeupdate"));  // times and seek too, even while paused
  if (PHONE()) pNow();
  if (!$("#app").hidden) route();
});
// A phone view that finishes loading after the user moved on must not draw over the new page.
let viewSeq = 0;
const fresh = () => { const n = ++viewSeq; return () => n === viewSeq; };

function pArt(t, size, cls = "", eager = false) {
  const src = cover(t, size);
  if (!src) return h("div", { class: `p-art ${cls}` });
  // eager: load now; otherwise through the cover queue (coverImg), so the song you tap isn't stuck behind covers
  const img = eager ? h("img", { class: `p-art ${cls}`, src, alt: "", loading: "eager", decoding: "async" })
    : coverImg(src, { class: `p-art ${cls}`, decoding: "async" });
  img.addEventListener("error", () => img.replaceWith(h("div", { class: `p-art ${cls}` })));
  return img;
}
function pMore(t) {
  return h("button", { class: "p-ib", "aria-label": `More for ${t.title}`, "data-menu": true, onclick: (e) => { e.stopPropagation(); openMenu(e.currentTarget, t); } }, icon("dots-three"));
}
const tap = (fn) => ({ role: "button", tabindex: 0, onclick: fn, onkeydown: (e) => { if (e.key === "Enter" && e.target === e.currentTarget) fn(e); } });
// A song row: cover, title, sub line, and a trailing slot (the more button unless `end` is given).
function pRow(t, { sub, end, onclick, tall = false } = {}) {
  return h("div", { class: `p-row${tall ? " tall" : ""}`, "data-vid": t.video_id || "", ...tap(onclick || (() => open(t, [t]))) },
    pArt(t, tall ? 96 : 80, t.kind === "artist" ? "round" : ""),
    h("div", { class: "p-t" }, h("b", { class: "p-one", text: t.title }), h("span", { class: "p-one", text: sub ?? artistsOf(t) })),
    end === undefined ? pMore(t) : end);
}
function pCard(t, list, from) {
  const sub = t.kind === "artist" ? "Artist" : t.kind === "playlist" ? (artistsOf(t) || "Playlist") : t.kind === "album" ? (t.year || artistsOf(t) || "Album") : artistsOf(t);
  return h("div", { class: `p-card ${t.kind}`, "data-vid": t.video_id || "", ...tap(() => open(t, list, from)),
    oncontextmenu: (e) => { e.preventDefault(); openMenu(e.currentTarget, t); } },
  pArt(t, 300), h("b", { class: "p-one", text: t.title }), h("span", { class: "p-one", text: String(sub) }));
}
function pSec(title, sub, end) {
  return h("div", { class: "p-sec" }, h("div", {}, h("h2", { text: title }), sub ? h("p", { text: sub }) : null), end);
}
function pHead(title) {
  return h("header", { class: "p-head" }, h("h1", { text: title }),
    h("button", { class: "p-avatar", "aria-label": "Account", onclick: pOpenAccount }, accountFace()));
}
function pSkeleton() {
  const sk = (w, ht, r = 6) => h("i", { class: "p-sk", style: `width:${w}px;height:${ht}px;border-radius:${r}px` });
  return h("div", { class: "p-skel", "aria-busy": "true", "aria-label": "Loading" },
    h("div", {}, [0, 1, 2, 3].map(() => h("div", { class: "p-skrow" }, sk(40, 40, 7), h("div", {}, sk(150, 12), h("div", { style: "height:8px" }), sk(90, 10))))),
    h("div", { class: "p-skshelf" }, [0, 1, 2].map(() => sk(148, 148, 12))));
}
function pEmpty(ic, title, msg, ...extra) {
  return h("div", { class: "p-mt" }, icon(ic), h("b", { text: title }), msg ? h("p", { text: msg }) : null, ...extra);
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
function pFailed(title, err, retry) {
  return h("div", { class: "p-mt err" }, icon("warning"), h("b", { text: title }), h("p", { text: plainError(err) }),
    h("button", { class: "p-txtb", onclick: retry }, icon("arrow-clockwise"), "Try again"));
}

// Discover: Quick picks (Genius's "genius-mix" shelf) as four rows with Play all; every other shelf scrolls sideways.
async function pDiscover(refresh = false) {
  const live = fresh(), head = pHead("Discover");
  const draw = (feed) => {
    const parts = [head];
    if (feed.cold_start) parts.push(h("p", { class: "p-intro", text: COLD_START }));
    for (const s of feed.shelves) {
      if (!s.items.length) continue;
      if (s.id === "genius-mix") {
        const songs = s.items.filter((t) => t.video_id);
        parts.push(pSec(s.title, s.subtitle, h("button", { class: "p-pill", onclick: () => playList(songs, 0, s.title) }, ficon("play"), "Play all")),
          h("div", { class: "p-rows" }, songs.slice(0, 4).map((t, k) => pRow(t, { onclick: () => playList(songs, k, s.title) }))));
      } else parts.push(pSec(s.title, s.subtitle), h("div", { class: "p-shelf" }, s.items.map((t) => pCard(t, s.items, s.title))));
    }
    if (parts.length === 1) parts.push(pEmpty("sparkle", "Nothing here yet", "Discover fills in once YouTube Music answers. Pull down to try again."));
    view.replaceChildren(...parts);
    placeFriends();
    markPlaying();
  };
  const cached = !refresh ? swrRead("feed", true) : null;
  if (cached) draw(cached);
  else view.replaceChildren(head, pSkeleton());
  try {
    const asked = TOKEN;
    const feed = await api(`/api/feed?tz=${new Date().getTimezoneOffset()}${refresh ? "&refresh=1" : ""}`);
    if (TOKEN !== asked) return;  // signed out (or someone else signed in) while it loaded: neither save nor draw
    swrWrite("feed", feed, true);
    if (live()) draw(feed);
  } catch (err) { if (live() && !cached) view.replaceChildren(head, pFailed("Could not load Discover", err, () => pDiscover(true))); }
}
// Pull to refresh on Discover: from the top of the page, drag down 70 px and let go.
let pullFrom = null;
view.addEventListener("touchstart", (e) => { pullFrom = PHONE() && view.scrollTop <= 0 && routeName() === "discover" ? e.touches[0].clientY : null; }, { passive: true });
view.addEventListener("touchend", (e) => {
  if (pullFrom != null && view.scrollTop <= 0 && e.changedTouches[0].clientY - pullFrom > 70) pDiscover(true);
  pullFrom = null;
}, { passive: true });
const routeName = () => location.hash.split("/")[1] || "discover";

// Capsule mini player, Now Playing and its sheets; all follow the current track.
const LIKED = new Set();  // like state survives a reload: read /api/likes once at start
const isLiked = (t) => !!(t && (t.liked || LIKED.has(t.video_id)));
function pNow() {
  const t = current();
  $("#cap").hidden = !t;
  pTint(t);
  if (!t) { pCloseAll(); return; }
  for (const pre of ["cap", "pnp", "ps"]) {
    $(`#${pre}-title`).textContent = t.title;
    $(`#${pre}-artist`).textContent = artistsOf(t);
  }
  const capImg = $("#cap-cover"), capSrc = cover(t, 120);
  if (capSrc) capImg.src = capSrc; else capImg.removeAttribute("src");
  if (!pnp.hidden) {
    const s = cover(t, 700);
    if (s) $("#pnp-cover").src = s; else $("#pnp-cover").removeAttribute("src");
  }
  if (!psheet.hidden) {
    if (capSrc) $("#ps-cover").src = capSrc; else $("#ps-cover").removeAttribute("src");
  }
  $("#pnp-from").textContent = P.from ? `Playing from ${P.from}` : "Now Playing";
  const liked = isLiked(t);
  const like = $("#act-like");
  like.classList.toggle("on", liked);
  like.replaceChildren(liked ? ficon("heart") : icon("heart"), h("span", { text: liked ? "Liked" : "Like" }));
  $("#ps-like").classList.toggle("on", liked);
  $("#ps-like").replaceChildren(liked ? ficon("heart") : icon("heart"));
  $("#ps-like").setAttribute("aria-label", liked ? "Remove like" : "Like");
  const keep = $("#act-keep");
  keep.disabled = !!t.owned;
  keep.classList.toggle("on", !!t.owned);
  keep.replaceChildren(t.owned ? ficon("check-circle") : icon("download-simple"), h("span", { text: t.owned ? "In your library" : "Keep" }));
  if (pOpen()) pLoadLyrics(t);
  pPeek();
  pProgress(audio.currentTime || 0, audio.duration || 0);
}
function pProgress(c, d) {
  UI.capProg.style.transform = `scaleX(${d ? Math.min(1, c / d) : 0})`;
  const fc = fmt(c) || "0:00", fd = fmt(d) || "0:00", v = d ? Math.round((c / d) * 1000) : 0;
  if (!pnp.hidden) {
    UI.pnpTCur.textContent = fc;
    UI.pnpTDur.textContent = fd;
    if (!seeking) UI.pnpSeek.value = v;
    UI.pnpSeek.style.setProperty("--pct", `${UI.pnpSeek.value / 10}%`);
  }
  if (!psheet.hidden) {
    UI.psTCur.textContent = fc;
    UI.psTDur.textContent = fd;
    if (!seeking) UI.psSeek.value = v;
    UI.psSeek.style.setProperty("--pct", `${UI.psSeek.value / 10}%`);
  }
  if (pOpen()) pLyricLine(c);
}
for (const id of ["#pnp-seek", "#ps-seek"]) $(id).addEventListener("input", (e) => e.target.style.setProperty("--pct", `${e.target.value / 10}%`));
for (const pre of ["pnp", "ps"]) {
  $(`#${pre}-prev`).addEventListener("click", prev);
  $(`#${pre}-next`).addEventListener("click", next);
  $(`#${pre}-toggle`).addEventListener("click", togglePlay);
}
$("#act-like").addEventListener("click", () => toggleLike(current()));
$("#ps-like").addEventListener("click", () => toggleLike(current()));
$("#act-keep").addEventListener("click", () => { const t = current(); if (t) download([{ video_id: t.video_id, title: t.title, artist: artistsOf(t) }]); });
$("#act-radio").addEventListener("click", () => { const t = current(); if (t) startRadio(t); });
$("#act-hide").addEventListener("click", () => { const t = current(); if (t) hide({ kind: "song", key: t.video_id, label: `${t.title} by ${artistsOf(t)}` }); });
$("#cap-open").addEventListener("click", pOpenNow);
$("#cap-toggle").addEventListener("click", togglePlay);
$("#cap-next").addEventListener("click", next);
$("#pnp-more").addEventListener("click", (e) => { const t = current(); if (t) openMenu(e.currentTarget, t); });

// Sheets slide up from the bottom (180 ms) and down (140 ms), per tokens.md.
const calm = matchMedia("(prefers-reduced-motion: reduce)");
function slideUp(el) {
  el.hidden = false;
  if (!calm.matches) el.animate([{ transform: "translateY(100%)", opacity: 0.6 }, { transform: "none", opacity: 1 }], { duration: 180, easing: "cubic-bezier(.2,.8,.2,1)" });
}
function slideDown(el, from = 0) {
  if (el.hidden) return;
  const done = () => { el.hidden = true; el.style.transform = ""; };
  if (calm.matches) return done();
  el.animate([{ transform: `translateY(${from}px)` }, { transform: "translateY(100%)" }], { duration: 140, easing: "ease-in" }).onfinish = done;
  el.style.transform = "translateY(100%)";
}
const pnp = $("#pnp"), psheet = $("#psheet");
const pOpen = () => !pnp.hidden || !psheet.hidden;
function pOpenNow() {
  if (P.i < 0 || !pnp.hidden) return;
  closeMenu();
  const t = current();
  if (t && t.cover) $("#pnp-cover").src = cover(t, 700); else $("#pnp-cover").removeAttribute("src");
  $("#app").inert = true;
  slideUp(pnp);
  pProgress(audio.currentTime || 0, audio.duration || 0);
  $("#toast").classList.add("low");  // a toast already showing moves clear of the transport
  pLoadLyrics(t);
  $("#pnp-close").focus();
}
function pCloseNow(from = 0) {
  if (pnp.hidden) return;
  pCloseSheet();
  slideDown(pnp, from);
  $("#toast").classList.remove("low");
  $("#app").inert = false;
  $("#cap-open").focus();
}
function pOpenSheet(tab) {
  if (P.i < 0) return;
  if (tab === "lyrics" && LY.data === false) tab = "queue";
  const t = current();
  if (t && t.cover) $("#ps-cover").src = cover(t, 120); else $("#ps-cover").removeAttribute("src");
  pTab = tab;
  if (psheet.hidden) slideUp(psheet);
  pProgress(audio.currentTime || 0, audio.duration || 0);
  pSheetTab();
  $("#ps-close").focus();
}
function pCloseSheet(from = 0) { if (!psheet.hidden) slideDown(psheet, from); }
function pCloseAll() {
  psheet.hidden = pnp.hidden = $("#acct").hidden = $("#acct-scrim").hidden = true;
  psheet.style.transform = pnp.style.transform = $("#acct").style.transform = "";
  $("#app").inert = false;
}
function pEscape() {
  if (!$("#acct").hidden) { pCloseAccount(); return true; }
  if (!psheet.hidden) { pCloseSheet(); return true; }
  if (!pnp.hidden) { pCloseNow(); return true; }
  return false;
}
$("#pnp-close").addEventListener("click", () => pCloseNow());
$("#ps-close").addEventListener("click", () => pCloseSheet());
document.querySelectorAll("[data-sheet]").forEach((b) => b.addEventListener("click", () => pOpenSheet(b.dataset.sheet)));

// Swipe down on a sheet's top zone: the sheet follows the finger; past 120 px or faster than 0.5 px/ms it closes,
// otherwise it springs back in 140 ms. Buttons inside the zone keep their taps.
function swipeDown(zone, sheet, close) {
  zone.addEventListener("pointerdown", (e) => {
    if (e.button || e.target.closest("button")) return;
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
      zone.removeEventListener("pointerup", up);
      zone.removeEventListener("pointercancel", up);
      if (ev.type === "pointerup" && (dy > 120 || (dy > 24 && speed > 0.5))) return close(dy);
      sheet.style.transform = "";
      if (dy && !calm.matches) sheet.animate([{ transform: `translateY(${dy}px)` }, { transform: "none" }], { duration: 140, easing: "ease-out" });
    };
    zone.addEventListener("pointermove", move);
    zone.addEventListener("pointerup", up);
    zone.addEventListener("pointercancel", up);
  });
}
swipeDown($("#pnp-drag"), pnp, pCloseNow);
swipeDown($("#ps-drag"), psheet, pCloseSheet);
// Swipe the peek sheet up (or tap its tabs) to open the full sheet.
$("#peek").addEventListener("pointerdown", (e) => {
  if (e.button || e.target.closest("button")) return;
  const y0 = e.clientY;
  const up = (ev) => { $("#peek").removeEventListener("pointerup", up); if (y0 - ev.clientY > 40) pOpenSheet(pTab); };
  $("#peek").addEventListener("pointerup", up);
});

// Lyrics: GET /api/lyrics/{id}; when synced, the line with the largest t at or below currentTime is lit, and a tap seeks there.
const LY = { vid: null, data: null, k: -1 };  // data: null while loading, false when there are none
let pTab = "lyrics";
async function pLoadLyrics(t) {
  if (!t || LY.vid === t.video_id) return;
  Object.assign(LY, { vid: t.video_id, data: null, k: -1 });
  pLyricsUi();
  let data = false;
  try {
    const d = await api(`/api/lyrics/${encodeURIComponent(t.video_id)}`);
    const lines = (d.lines || []).filter((l) => l.text && l.text.trim());
    if (lines.length) data = { ...d, lines };
  } catch (err) { /* none for this song */ }
  if (LY.vid !== t.video_id) return;
  LY.data = data;
  if (data && psheet.hidden) pTab = "lyrics";
  if (!data && pOpen()) toast("No lyrics for this song", true);
  pLyricsUi();
}
function pLyricsUi() {
  const none = LY.data === false;
  document.querySelectorAll('[data-sheet="lyrics"]').forEach((b) => (b.hidden = none));
  if (none && pTab === "lyrics") pTab = "queue";
  const box = $("#ps-lyrics"), d = LY.data;
  box.classList.toggle("plain", !!(d && !d.synced));
  box.replaceChildren(...(d ? d.lines.map((l) => h("p", { text: l.text, onclick: () => { if (d.synced && l.t != null && audio.duration) { handoff.detach(); audio.currentTime = l.t; } } })) : []));
  $("#ps-src").textContent = d ? `Lyrics from ${d.source}${d.synced ? " · tap a line to jump there" : ""}` : "";
  LY.k = -1;
  pLyricLine(audio.currentTime || 0);
  pSheetTab();
  pPeek();
}
function pLyricLine(c) {
  const d = LY.data;
  if (!d || !d.synced) return;
  let k = -1;
  d.lines.forEach((l, j) => { if (l.t != null && l.t <= c) k = j; });
  if (k === LY.k) return;
  LY.k = k;
  const box = $("#ps-lyrics");
  [...box.children].forEach((p, j) => { p.classList.toggle("on", j === k); p.classList.toggle("past", j < k); });
  const on = box.children[Math.max(k, 0)];
  if (on && !psheet.hidden) box.scrollTo({ top: Math.max(0, on.offsetTop - box.clientHeight * 0.3), behavior: calm.matches ? "auto" : "smooth" });
  pPeek();
}
function pSheetTab() {
  document.querySelectorAll("[data-sheet]").forEach((b) => b.classList.toggle("on", b.dataset.sheet === pTab));
  $("#ps-lyrics").hidden = $("#ps-src").hidden = pTab !== "lyrics";
  $("#ps-queue").hidden = pTab !== "queue";
  if (pTab === "queue") pRenderQueue();
  else { const on = $("#ps-lyrics").children[Math.max(LY.k, 0)]; if (on) $("#ps-lyrics").scrollTop = Math.max(0, on.offsetTop - $("#ps-lyrics").clientHeight * 0.3); }
}
// Peek sheet under the transport: the lit lyric line and the next one, or the next two songs.
function pPeek() {
  const body = $("#peek-body"), d = LY.data;
  if (pTab === "lyrics" && d) {
    const k = d.synced ? Math.max(LY.k, 0) : 0;
    body.replaceChildren(...d.lines.slice(k, k + 2).map((l, j) => h("p", { class: j || !d.synced ? "" : "on", text: l.text })));
  } else if (pTab === "lyrics" && d === null) body.replaceChildren(h("p", { text: "Loading lyrics…" }));
  else {
    const nextUp = P.queue.slice(P.i + 1, P.i + 3);
    body.replaceChildren(...(nextUp.length ? nextUp.map((t) => pRow(t, { end: null, onclick: () => pOpenSheet("queue") })) : [h("p", { text: REPEAT === "all" ? "Repeat all starts this queue again." : "Autoplay picks what comes next." })]));
  }
  document.querySelectorAll('#peek [data-sheet]').forEach((b) => b.classList.toggle("on", b.dataset.sheet === pTab));
}

// Up next: the playing song, then the rest of the queue with remove and a grip to reorder (dragRow).
function pRenderQueue() {
  const box = $("#ps-queue");
  if (psheet.hidden || box.hidden) return;
  const t = current();
  const jamBox = h("div", { class: "p-jam" }, jamHead());
  if (!t) { box.replaceChildren(jamBox, pEmpty("queue", "Nothing queued", "Play a song, or use Play next from a song's menu.")); return; }
  const base = P.i + 1, rest = P.queue.slice(base);
  const list = h("ol", { class: "p-qrows" });
  list.append(...rest.map((x, j) => pQueueRow(x, base + j, list, base)));
  box.replaceChildren(jamBox,
    h("div", { class: "p-qcap", text: "Now playing" }),
    h("div", { class: "p-q cur" }, pArt(t, 80, "", true), h("div", { class: "p-t" }, h("b", { class: "p-one", text: t.title }), h("span", { class: "p-one", text: artistsOf(t) })),
      h("span", { class: "p-ib sp" }, ficon("speaker-high"))),
    h("div", { class: "p-qcap" }, P.from ? `Next from ${P.from}` : "Up next", h("span", { text: `${rest.length} song${rest.length === 1 ? "" : "s"}` })),
    list,
    h("div", { class: "p-qcap", text: REPEAT === "all" && !jam.on ? "Then back to the first song" : "Then Autoplay keeps going with songs like these" }));
}
function pQueueRow(t, k, list, base) {
  const grip = h("button", { class: "p-ib grip", "aria-label": `Reorder ${t.title}` }, icon("dots-six-vertical"));
  grip.addEventListener("pointerdown", (e) => dragRow(e, grip, k, list, base));
  grip.addEventListener("keydown", (e) => {
    const to = e.key === "ArrowUp" ? k - 1 : e.key === "ArrowDown" ? k + 1 : null;
    if (to == null || to < base) return;
    e.preventDefault();
    moveInQueue(k, to);
  });
  return h("li", { class: "p-q", "data-k": k },
    pArt(t, 80, "", true),  // eager: the cover queue only watches the page, and this sheet lies over it
    h("button", { class: "p-t", "aria-label": `Play ${t.title}`, onclick: () => playAt(k) },
      h("b", { class: "p-one", text: t.title }), h("span", { class: "p-one", text: artistsOf(t) })),
    addedBy(k),
    h("button", { class: "p-ib", "aria-label": `Remove ${t.title}`, onclick: () => removeFromQueue(k) }, icon("x")),
    grip);
}
async function pLoadLikes() {
  try { (await api("/api/likes")).forEach((t) => t.video_id && LIKED.add(t.video_id)); if (current()) pNow(); } catch { /* best effort */ }
}

// Cover tint (tokens.md): 16x16 read of the cover, two hue bins by saturation weight, clamped dark.
const TINT_FALLBACK = ["#1B2427", "#0F1416"], tints = new Map();
function pTint(t) {
  const set = ([a, b]) => { document.documentElement.style.setProperty("--tint-a", a); document.documentElement.style.setProperty("--tint-b", b); };
  if (!t || !t.cover) return set(TINT_FALLBACK);
  if (tints.has(t.cover)) return set(tints.get(t.cover));
  const img = new Image();
  img.onload = () => {
    let c = TINT_FALLBACK;
    try { c = tintOf(img); } catch (e) { /* unreadable cover: keep the fallback */ }
    tints.set(t.cover, c);
    if (current() === t) set(c);
  };
  img.src = cover(t, 64);
}
function rgbToHls(r, g, b) {
  const mx = Math.max(r, g, b), mn = Math.min(r, g, b), l = (mx + mn) / 2;
  if (mx === mn) return [0, l, 0];
  const d = mx - mn, s = l <= 0.5 ? d / (mx + mn) : d / (2 - mx - mn);
  const hh = mx === r ? (g - b) / d + (g < b ? 6 : 0) : mx === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return [hh / 6, l, s];
}
function hlsToHex(hh, l, s) {
  const q = l < 0.5 ? l * (1 + s) : l + s - l * s, p = 2 * l - q;
  const ch = (x) => { x = (x + 1) % 1; return x < 1 / 6 ? p + (q - p) * 6 * x : x < 0.5 ? q : x < 2 / 3 ? p + (q - p) * (2 / 3 - x) * 6 : p; };
  const rgb = s ? [ch(hh + 1 / 3), ch(hh), ch(hh - 1 / 3)] : [l, l, l];
  return { rgb, hex: "#" + rgb.map((v) => Math.round(v * 255).toString(16).padStart(2, "0")).join("").toUpperCase() };
}
function tintOf(img) {
  const c = document.createElement("canvas");
  c.width = c.height = 16;
  const g = c.getContext("2d", { willReadFrequently: true });
  g.drawImage(img, 0, 0, 16, 16);
  const d = g.getImageData(0, 0, 16, 16).data, px = [];
  for (let k = 0; k < d.length; k += 4) px.push(rgbToHls(d[k] / 255, d[k + 1] / 255, d[k + 2] / 255));
  if (px.reduce((n, p) => n + p[2], 0) / px.length < 0.06) return TINT_FALLBACK;  // greyscale cover
  let keep = px.filter((p) => p[1] >= 0.08 && p[1] <= 0.92);
  if (keep.length < 0.2 * px.length) keep = px;
  const bins = new Map();
  for (const [hh, , s] of keep) { const k = Math.floor(hh * 12) % 12; if (!bins.has(k)) bins.set(k, []); bins.get(k).push([hh, s]); }
  const weight = (k) => bins.get(k).reduce((n, [, s]) => n + s, 0);
  const mean = (k) => { const v = bins.get(k), tot = weight(k) || 1; return [v.reduce((n, [hh, s]) => n + hh * s, 0) / tot, weight(k) / v.length]; };
  const keys = [...bins.keys()], heaviest = (ks) => ks.reduce((a, b) => (weight(b) > weight(a) ? b : a));
  const a = heaviest(keys), A = mean(a);
  const far = keys.filter((k) => Math.min(Math.abs(k - a), 12 - Math.abs(k - a)) >= 2);
  const B = far.length ? mean(heaviest(far)) : A;
  const lum = ([r, g2, b]) => [r, g2, b].map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((n, v, k) => n + v * [0.2126, 0.7152, 0.0722][k], 0);
  let L = 0.2;
  while (L > 0 && lum(hlsToHex(A[0], L, Math.min(A[1], 0.45)).rgb) > 0.05) L -= 0.01;
  return [hlsToHex(A[0], L, Math.min(A[1], 0.45)).hex, hlsToHex(B[0], 0.08, Math.min(B[1], 0.35)).hex];
}

// Search: the field lives in the dock. Empty field: recent searches (localStorage, last 8), top artists and the Spotify hint.
// "Top results" uses kind=all (artist first, then album, then songs); the other scopes ask for one kind.
const PS = { q: "", scope: "all", source: "youtube" }, RECENT_KEY = "tapedeck.recent";
let pSearchAbort = null;
function pSourceTabs() {
  return h("div", { class: "p-scopes", role: "tablist", "aria-label": "Search source", style: "padding-bottom:6px" }, [
    ["youtube", "YouTube"],
    ["spotify", "Spotify"],
  ].map(([src, label]) =>
    h("button", {
      class: PS.source === src ? "on" : "",
      role: "tab",
      "aria-selected": PS.source === src ? "true" : "false",
      onclick: () => {
        if (PS.source === src) return;
        const typed = ($("#p-q") && $("#p-q").value || "").trim();
        if (typed) PS.q = typed;
        PS.source = src;
        pSearch();
      },
    }, label)));
}
function recentSearches() {
  try {
    const r = JSON.parse(localStorage.getItem(RECENT_KEY) || "[]");
    return Array.isArray(r) ? r.filter((x) => typeof x === "string" && x).slice(0, 8) : [];
  } catch { return []; }
}
const saveRecent = (list) => localStorage.setItem(RECENT_KEY, JSON.stringify(list.slice(0, 8)));
function rememberSearch(q) {
  if (SPOTIFY.test(q) || ytPlaylistId(q)) return;  // a pasted link is an import, not a search to repeat
  saveRecent([q, ...recentSearches().filter((x) => x.toLowerCase() !== q.toLowerCase())]);
}
function pSearchFor(q) {
  PS.q = q.trim();
  if (PS.q) rememberSearch(PS.q);
  pSearch();
}
function pSearch() {
  const live = fresh();
  $("#p-q").value = PS.q;
  $("#p-q-clear").hidden = !PS.q;
  if (PS.q) pResults(live); else pSearchHome(live);
}
const artistCovers = new Map();
function pSearchHome(live) {
  const r = recentSearches(), artists = h("div", {});
  const parts = [h("div", { class: "p-ttl", style: "padding-top:2px" }, h("h1", { text: "Search" })), pSourceTabs()];
  if (r.length) {
    parts.push(pSec("Recent", "", h("button", { class: "p-link", onclick: () => { saveRecent([]); pSearch(); } }, "Clear")),
      h("div", { style: "padding-top:4px" }, r.map((q) => h("div", { class: "p-rec", ...tap(() => pSearchFor(q)) },
        icon("clock-counter-clockwise"), h("b", { class: "p-one", text: q }),
        h("button", { class: "p-ib", "aria-label": `Remove ${q} from recent searches`, onclick: (e) => { e.stopPropagation(); saveRecent(recentSearches().filter((x) => x !== q)); pSearch(); } }, icon("x"))))));
  }
  parts.push(artists, h("div", { class: "p-note" }, icon("spotify-logo"), h("span", { text: "Paste a public Spotify playlist, album or track link to import it." })));
  view.replaceChildren(...parts);
  api("/api/taste").then(async (taste) => {
    const top = (taste || []).filter((a) => a.artist_id).slice(0, 3);
    if (!top.length) return;
    await Promise.all(top.map(async (a) => {
      if (!artistCovers.has(a.artist_id)) artistCovers.set(a.artist_id, await api(`/api/artist/${encodeURIComponent(a.artist_id)}`).then((d) => d.cover || "").catch(() => ""));
    }));
    if (!live()) return;
    artists.replaceChildren(pSec("Your top artists"), h("div", { class: "p-circles" }, top.map((a) =>
      h("div", { ...tap(() => (location.hash = `#/artist/${a.artist_id}`)) }, pArt({ cover: artistCovers.get(a.artist_id) }, 240), h("b", { class: "p-one", text: a.name })))));
  }).catch(() => { /* the top artists are a bonus */ });
}
function pResultRow(t) {
  if (t.video_id) {
    const own = t.owned ? h("span", { class: "p-ib on", title: "In your library" }, ficon("check-circle"))
      : h("button", { class: "p-ib", "aria-label": `Download ${t.title}`, onclick: (e) => { e.stopPropagation(); download([{ video_id: t.video_id, title: t.title, artist: artistsOf(t) }]); } }, icon("download-simple"));
    return pRow(t, { tall: true, sub: ["Song", artistsOf(t), fmt(t.duration)].filter(Boolean).join(" · "), end: [own, pMore(t)], onclick: () => playList([t]) });
  }
  const sub = t.kind === "artist" ? "Artist" : t.kind === "album" ? ["Album", artistsOf(t)].filter(Boolean).join(" · ") : ["Playlist", artistsOf(t)].filter(Boolean).join(" · ");
  return pRow(t, { tall: true, sub, end: h("span", { class: "p-ib" }, icon("caret-right")) });
}
async function pResults(live) {
  const q = PS.q, box = h("div", { class: "p-rows" }, pSkeleton());
  const list = ytPlaylistId(q);
  if (list) { PS.q = ""; location.hash = `#/playlist/${list}`; return; }
  if (SPOTIFY.test(q)) {
    view.replaceChildren(box);
    try {
      const sp = await api(`/api/spotify?link=${encodeURIComponent(q)}`);
      if (!live()) return;
      view.replaceChildren(h("div", { class: "p-ttl" }, h("h1", { class: "p-one", text: sp.name }),
        h("p", { text: `${sp.tracks.length} songs from Spotify${sp.truncated ? " (its public page lists only the first 100)" : ""}. Each is matched to YouTube Music on the server; songs without a confident match are skipped, never guessed.` })),
      h("div", { class: "p-btns" }, h("button", { class: "p-btn pri", onclick: () => download([{ spotify: q }], sp.name) }, icon("download-simple"), "Download all")),
      h("div", { class: "p-rows", style: "padding-top:10px" }, sp.tracks.map((t) => pRow(t, { end: null, onclick: () => {} }))));
    } catch (err) { if (live()) box.replaceChildren(pFailed("Could not read that Spotify link", err, pSearch)); }
    return;
  }
  const scopeDefs = [["all", "Top results"], ["songs", "Songs"], ["albums", "Albums"], ["artists", "Artists"], ["playlists", "Playlists"]];
  const scopes = h("div", { class: "p-scopes", role: "tablist" }, scopeDefs.map(([k, label]) =>
    h("button", { class: PS.scope === k ? "on" : "", role: "tab", "aria-selected": PS.scope === k ? "true" : "false", onclick: () => { PS.scope = k; pSearch(); } }, label)));
  view.replaceChildren(pSourceTabs(), scopes, box);
  if (pSearchAbort) pSearchAbort.abort();
  pSearchAbort = new AbortController();
  const { signal } = pSearchAbort;
  try {
    const res = await api(`/api/search?q=${encodeURIComponent(q)}&kind=${PS.scope}&limit=30&source=${PS.source}${includeVideos() ? "&videos=1" : ""}`, { signal });
    if (!live()) return;
    let items = res;
    if (PS.scope === "all") {
      const { songs = [], albums = [], artists = [], playlists = [] } = res || {};
      items = [artists[0], albums[0], playlists[0], ...songs.slice(0, 5), ...playlists.slice(1, 3), albums[1], artists[1], ...songs.slice(5), ...playlists.slice(3), ...albums.slice(2), ...artists.slice(2)].filter(Boolean);
    }
    box.replaceChildren(...(items.length ? items.map(pResultRow) : [pEmpty("magnifying-glass", `Nothing found for "${q}"`, "Try another spelling, or paste a Spotify or YouTube Music link.")]));
    markPlaying();
  } catch (err) { if (live() && (!err || err.name !== "AbortError")) box.replaceChildren(pFailed("Search failed", err, pSearch)); }
}
$("#searchbar").addEventListener("submit", (e) => { e.preventDefault(); $("#p-q").blur(); pSearchFor($("#p-q").value); });
$("#p-q").addEventListener("input", () => ($("#p-q-clear").hidden = !$("#p-q").value));
$("#p-q-clear").addEventListener("click", () => { PS.q = ""; pSearch(); $("#p-q").focus(); });
$("#p-q").addEventListener("focus", () => $("#dock").classList.add("typing"));
$("#p-q").addEventListener("blur", () => $("#dock").classList.remove("typing"));
// Keep the dock (and its search field) above the software keyboard: it shrinks the visual viewport only.
if (window.visualViewport) {
  const vv = window.visualViewport;
  const place = () => {
    const gap = PHONE() ? Math.max(0, innerHeight - vv.height - vv.offsetTop) : 0;
    $("#dock").style.bottom = gap ? `${Math.round(gap)}px` : "";
  };
  vv.addEventListener("resize", place);
  vv.addEventListener("scroll", place);
}

// Pushed pages get a round back button: iOS gives a Home Screen app no edge swipe back.
// The stack tells an in-app back (history.back) from a page opened directly (go to its parent instead).
const hashStack = [location.hash || "#/discover"];
window.addEventListener("hashchange", () => {
  const hsh = location.hash || "#/discover";
  if (hashStack.length > 1 && hashStack[hashStack.length - 2] === hsh) hashStack.pop(); else hashStack.push(hsh);
});
function pBack(parent) { if (hashStack.length > 1) history.back(); else location.hash = parent; }
function pNav(parent, ...right) {
  return h("div", { class: "p-nav" }, h("button", { class: "p-rb", "aria-label": "Back", onclick: () => pBack(parent) }, icon("caret-left")), h("span", { class: "p-sp" }), ...right);
}
const pTitle = (title, sub) => h("div", { class: "p-ttl" }, h("h1", { class: "p-one", text: title }), sub ? h("p", { text: sub }) : null);
const plural = (n, one, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

// Library hub: Downloaded, Liked songs, History, Artists, Activity, then the two newest downloads.
const running = (jobs) => jobs.filter((j) => j.status === "queued" || j.status === "running");
function pActivityRow(jobs) {
  const j = running(jobs)[0];
  if (!j) return h("a", { class: "p-li", id: "lib-activity", href: "#/activity" }, icon("list-checks"), h("b", { text: "Activity" }),
    h("span", { class: "p-n", text: `${jobs.filter((x) => x.status === "done").length} finished` }), h("i", { class: "ph ph-caret-right p-go" }));
  const pct = j.total ? Math.round(((j.done || 0) / j.total) * 100) : 0;
  return h("a", { class: "p-li two", id: "lib-activity", href: "#/activity" }, icon("list-checks"),
    h("div", { class: "p-lt" }, h("b", { text: "Activity" }), h("small", { class: "p-one", text: `${j.status === "queued" ? "Waiting to download" : "Downloading"} ${j.label || ""}`.trim() }),
      h("div", { class: "p-pbar", style: "margin-top:5px" }, h("i", { style: `width:${pct}%` }))),
    h("span", { class: "p-live", text: j.total ? `${j.done || 0} of ${j.total}` : j.status }), h("i", { class: "ph ph-caret-right p-go" }));
}
function pJobs(jobs) {
  const row = $("#lib-activity");
  if (row) row.replaceWith(pActivityRow(jobs));
}
async function pLibrary() {
  const live = fresh(), head = pHead("Library");
  view.replaceChildren(head, pSkeleton());
  const li = (ic, label, href, n) => h("a", { class: "p-li", href }, icon(ic), h("b", { text: label }), n == null ? null : h("span", { class: "p-n", text: n }), h("i", { class: "ph ph-caret-right p-go" }));
  const [lib, likes, taste, jobs] = await Promise.all(["/api/library?limit=500", "/api/likes", "/api/taste", "/api/jobs?limit=50"].map((u) => api(u).catch((err) => err)));
  if (!live()) return;
  const count = (x, cap) => (Array.isArray(x) ? (cap && x.length >= cap ? `${cap}+` : x.length) : null);
  const parts = [head, h("div", { class: "p-list" },
    li("arrow-circle-down", "Downloaded", "#/library/downloaded", count(lib, 500)),
    li("heart", "Liked songs", "#/library/likes", count(likes)),
    li("clock-counter-clockwise", "History", "#/library/history"),
    li("microphone-stage", "Artists", "#/library/artists", count(taste)),
    ...(SOCIAL.withMe.length ? [li("users-three", "Shared with you", "#/shared", SOCIAL.withMe.length)] : []),
    pActivityRow(Array.isArray(jobs) ? jobs : []),
    li("arrow-circle-down", "Bring your library", "#/import"))];
  if (Array.isArray(lib) && lib.length) {
    const tracks = lib.slice(0, 2).map((r) => ({ ...r, kind: "song", owned: true }));
    parts.push(pSec("Recently downloaded"), h("div", { class: "p-grid" }, tracks.map((t) => pCard(t, tracks, "Downloaded"))));
  }
  view.replaceChildren(...parts);
  markPlaying();
}
// A list of songs behind the hub: title, Play plus one more button, rows with a trailing mark.
async function pSongList({ title, url, sub, mark, second, empty, from, map = (x) => x }) {
  const live = fresh(), nav = pNav("#/library", h("a", { class: "p-rb", href: "#/search", "aria-label": "Search" }, icon("magnifying-glass")));
  view.replaceChildren(nav, pTitle(title), pSkeleton());
  try {
    const tracks = (await api(url)).map(map);
    if (!live()) return;
    if (!tracks.length) { const [ic, head, msg, fill] = empty; view.replaceChildren(nav, pTitle(title), pEmpty(ic, head, msg, fillButton(fill, "p-btn pri"))); return; }
    view.replaceChildren(nav, pTitle(title, sub(tracks)),
      h("div", { class: "p-btns" }, h("button", { class: "p-btn pri", onclick: () => playList(tracks, 0, from) }, ficon("play"), "Play"), second(tracks)),
      h("div", { class: "p-rows", style: "padding-top:10px" }, tracks.map((t, k) => pRow(t, { onclick: () => playList(tracks, k, from), end: [h("span", { class: "p-ib on" }, ficon(mark)), pMore(t)] }))));
    markPlaying();
  } catch (err) { if (live()) view.replaceChildren(nav, pTitle(title), pFailed(`Could not load ${title}`, err, route)); }
}
const pLikes = () => pSongList({
  title: "Liked songs", url: "/api/likes", mark: "heart", from: "Liked songs",
  sub: (ts) => plural(ts.length, "song"),
  second: (ts) => h("button", { class: "p-btn", onclick: () => {
    const items = ts.filter((t) => !t.owned && t.video_id).map((t) => ({ video_id: t.video_id, title: t.title, artist: artistsOf(t) }));
    if (items.length) download(items, "Liked songs"); else toast("Every liked song is already in your library");
  } }, icon("download-simple"), "Download all"),
  empty: ["heart", "No liked songs yet", "Tap Like on a song and it shows up here.", "mix"],
});
const pDownloaded = () => pSongList({
  title: "Downloaded", url: "/api/library?limit=500", mark: "check-circle", from: "Downloaded",
  map: (r) => ({ ...r, kind: "song", owned: true }),
  sub: (ts) => `${plural(ts.length, "song")} · in your music folder on the server`,
  second: () => h("a", { class: "p-btn", href: "#/activity" }, icon("list-checks"), "Activity"),
  empty: ["arrow-circle-down", "Nothing downloaded yet", "Paste a Spotify or YouTube Music playlist link to bring a whole list.", "link"],
});
// History: your plays, newest first, grouped by local day. Clear and per-row remove use DELETE /api/history.
const dayOf = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
function dayLabel(d) {
  const diff = Math.round((dayOf(new Date()) - dayOf(d)) / 86400000);
  return diff === 0 ? "Today" : diff === 1 ? "Yesterday" : d.toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "short" });
}
async function pHistory() {
  const live = fresh(), title = pTitle("History", "What you played. Genius learns from this list.");
  const clear = h("button", { class: "p-txtb", onclick: async () => {
    if (!confirm("Clear your listening history? Likes stay, and Genius rebuilds from what is left.")) return;
    try { const r = await api("/api/history", { method: "DELETE" }); toast(r.removed === 1 ? "Cleared 1 entry" : `Cleared ${r.removed || 0} entries`); pHistory(); }
    catch (err) { toast(err.message, true); }
  } }, "Clear history");
  const nav = pNav("#/library", clear);
  view.replaceChildren(nav, title, pSkeleton());
  try {
    // Plays only, and back-to-back plays of one song as one row (its Remove deletes all of them).
    const rows = [];
    for (const r of await api("/api/history?limit=100")) {
      if (r.event !== "play" || !r.video_id) continue;
      const last = rows[rows.length - 1];
      if (last && last.video_id === r.video_id && dayOf(new Date(last.ts * 1000)) === dayOf(new Date(r.ts * 1000))) last.ids.push(r.id);
      else rows.push({ ...r, ids: [r.id] });
    }
    if (!live()) return;
    clear.hidden = !rows.length;
    if (!rows.length) { view.replaceChildren(nav, title, pEmpty("clock-counter-clockwise", "Nothing played yet", "Songs you play show up here, grouped by day.", fillButton("mix", "p-btn pri"))); return; }
    const tracks = rows.map((r) => ({ title: r.title, artists: r.artist ? [r.artist] : [], album: r.album, album_id: r.album_id, artist_id: r.artist_id, video_id: r.video_id, cover: r.cover, kind: "song" }));
    const parts = [nav, title];
    let day = null, box = null;
    rows.forEach((r, k) => {
      const d = new Date(r.ts * 1000), label = dayLabel(d);
      if (label !== day) { day = label; box = h("div", { class: "p-rows", style: "padding-top:0" }); parts.push(h("div", { class: "p-day", text: label }), box); }
      const t = tracks[k], more = h("button", { class: "p-ib", "aria-label": `More for ${t.title}`, "data-menu": true, onclick: (e) => {
        e.stopPropagation();
        openMenu(e.currentTarget, t, [["trash", "Remove from history", async () => {
          try {
            for (const hid of r.ids) await api(`/api/history/${hid}`, { method: "DELETE" });
            toast(`Removed ${t.title} from history`);
            pHistory();
          } catch (err) { toast(err.message, true); }
        }]]);
      } }, icon("dots-three"));
      box.append(pRow(t, { onclick: () => playList([t]), end: [h("span", { class: "p-when", text: `${d.getHours()}:${String(d.getMinutes()).padStart(2, "0")}` }), more] }));
    });
    view.replaceChildren(...parts);
    markPlaying();
  } catch (err) { if (live()) view.replaceChildren(nav, title, pFailed("Could not load History", err, pHistory)); }
}
// Artists: your top artists (Genius taste), each opens its artist page.
async function pArtists() {
  const live = fresh(), nav = pNav("#/library"), title = pTitle("Artists", "The artists you play most. Genius ranks them.");
  view.replaceChildren(nav, title, pSkeleton());
  try {
    const taste = await api("/api/taste");
    if (!live()) return;
    const go = (a) => {
      if (a.artist_id) { location.hash = `#/artist/${a.artist_id}`; return; }
      Object.assign(PS, { q: a.name, scope: "artists" });  // no catalog id: look the name up instead
      location.hash = "#/search";
    };
    view.replaceChildren(nav, title, taste.length ? h("div", { class: "p-list" }, taste.map((a) => h("div", { class: "p-li", ...tap(() => go(a)) },
      icon("microphone-stage"), h("b", { class: "p-one", text: a.name }), h("i", { class: "ph ph-caret-right p-go" }))))
      : pEmpty("microphone-stage", "No artists yet", "Play a few songs and your top artists show up here."));
  } catch (err) { if (live()) view.replaceChildren(nav, title, pFailed("Could not load Artists", err, pArtists)); }
}

// Album, playlist and artist pages: same data as the desktop, phone heroes.
const minutes = (ts) => Math.round(ts.reduce((n, t) => n + (t.duration || 0), 0) / 60);
async function pDetail(kind, id) {
  const live = fresh(), back = "#/discover";
  view.replaceChildren(pNav(back), pSkeleton());
  try {
    const d = await api(`/api/${kind}/${encodeURIComponent(id)}`);
    if (!live()) return;
    const tracks = d.tracks || d.songs || [], title = d.title || d.name || "";
    const from = title, playAt = (k) => playList(tracks, k, from);
    const menuItem = { kind, title, artists: d.artists || [], album_id: kind === "album" ? id : null, artist_id: kind === "artist" ? id : null, album: kind === "album" ? title : null, playlist_id: kind === "playlist" ? id : null };
    const more = h("button", { class: "p-rb", "aria-label": `More for ${title}`, "data-menu": true, onclick: (e) => openMenu(e.currentTarget, menuItem) }, icon("dots-three"));
    const play = tracks.length ? h("button", { class: "p-btn pri", onclick: () => playAt(0) }, ficon("play"), "Play") : null;
    const nav = pNav(back, more);
    if (kind === "artist") {
      const parts = [h("div", { class: "p-ahero" }, pArt(d, 800)), nav,
        h("div", { class: "p-aname" }, h("small", { text: "Artist" }), h("h1", { class: "p-one", text: title })),
        h("div", { class: "p-btns" }, play, h("button", { class: "p-btn", onclick: () => hide({ kind: "artist", key: title, ref: id, label: title }) }, icon("eye-slash"), "Hide from agents"))];
      if (tracks.length) parts.push(pSec("Top songs"), h("div", { class: "p-rows" }, tracks.slice(0, 3).map((t, k) => pRow(t, { sub: t.album || artistsOf(t), onclick: () => playAt(k) }))));
      for (const [label, items] of [["Albums", d.albums], ["Singles", d.singles], ["Fans also like", d.related]]) {
        if (items && items.length) parts.push(pSec(label), h("div", { class: "p-shelf" }, items.map((t) => pCard(t, items, label))));
      }
      view.replaceChildren(...parts);
    } else {
      const covers = tracks.filter((t) => t.cover).slice(0, 4);
      const art = kind === "playlist" && covers.length === 4 ? h("div", { class: "p-quad" }, covers.map((t) => pArt(t, 220))) : pArt(d, 500);
      const count = [plural(tracks.length, "song"), tracks.some((t) => t.duration) ? `${minutes(tracks)} min` : null].filter(Boolean).join(", ");
      const meta = kind === "album" ? ["Album", d.year, count].filter(Boolean).join(" · ") : ["Playlist", count].join(" · ");
      const dl = kind === "album" ? h("button", { class: "p-btn", onclick: () => download([{ album_id: id }], title) }, icon("download-simple"), "Download album")
        : h("button", { class: "p-btn", onclick: () => download([{ playlist_id: id }], title) }, icon("download-simple"), "Download all");
      const rows = kind === "album"
        ? tracks.map((t, k) => h("div", { class: "p-tr", "data-vid": t.video_id || "", ...tap(() => playAt(k)) },
          h("span", { class: "p-no" }, h("span", { text: k + 1 }), ficon("speaker-high")), h("b", { class: "p-one", text: t.title }),
          h("span", { class: "p-d", text: fmt(t.duration) }), pMore(t)))
        : tracks.map((t, k) => pRow(t, { onclick: () => playAt(k), end: [h("span", { class: "p-when", text: fmt(t.duration) }), pMore(t)] }));
      view.replaceChildren(nav,
        h("div", { class: "p-hero" }, art, h("h1", { class: "p-one", text: title }),
          kind === "album" && d.artists && d.artists.length ? h("p", {}, h("b", { text: d.artists.join(", ") })) : null, h("p", { text: meta })),
        h("div", { class: "p-btns" }, play, dl,
          h("button", { class: "p-btn", "aria-label": `Share ${title}`, onclick: () => share({ kind, title, artists: d.artists || [], album_id: id, playlist_id: id }) }, icon("export"), "Share")),
        h("div", { class: "p-rows", style: "padding-top:12px" }, rows.length ? rows : pEmpty("music-notes", "No songs here", "")));
    }
    markPlaying();
  } catch (err) { if (live()) view.replaceChildren(pNav(back), pFailed(`Could not load this ${kind}`, err, () => pDetail(kind, id))); }
}

// Account sheet: who is signed in, then Activity, Privacy and System, then Sign out. Avatar opens it;
// the X, the scrim, Escape or a swipe down closes it.
const when = (iso) => { const d = new Date(iso); return Number.isNaN(d.getTime()) ? "" : `${d.getDate()} ${d.toLocaleString(undefined, { month: "short" })}, ${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`; };
const goRow = (ic, title, sub, href, ...end) => h("a", { class: "p-set", href, onclick: () => pCloseAccount() }, icon(ic),
  h("div", { class: "p-t" }, h("b", { text: title }), sub ? h("span", { text: sub }) : null), ...end, h("i", { class: "ph ph-caret-right p-go" }));
async function pOpenAccount() {
  const body = $("#acct-body");
  body.replaceChildren(pSkeleton());
  $("#acct-scrim").hidden = false;
  $("#app").inert = true;
  slideUp($("#acct"));
  $("#acct-close").focus();
  const [who, jobs, st] = await Promise.all(["/api/whoami", "/api/jobs?limit=50", "/api/status"].map((u) => api(u).catch(() => null)));
  const run = running(jobs || []), done = (jobs || []).filter((j) => j.status === "done").length;
  const yt = st && st.youtube ? st.youtube.youtube : null;
  body.replaceChildren(...[
    h("div", { class: "p-box" }, h("a", { class: "p-set", href: "#/profile", onclick: () => pCloseAccount() }, face(who || ME, 36),
      h("div", { class: "p-t" }, h("b", { text: (who && (who.display_name || who.username || who.account)) || "Signed in" }), h("span", { text: "Your profile and picture" })), h("i", { class: "ph ph-caret-right p-go" }))),
    isAdmin() ? h("div", { class: "p-box" }, goRow("gauge", "Admin", "Users, server and activity", "#/admin")) : null,
    h("div", { class: "p-box" },
      goRow("list-checks", "Activity", run.length ? `${run.length} downloading now` : `${plural(done, "download")} finished, none running`, "#/activity",
        run.length && run[0].total ? h("span", { class: "p-chip", text: `${run[0].done || 0} of ${run[0].total}` }) : null),
      goRow("calendar-blank", "Your recap", "Top songs and artists, by month or year", "#/recap"),
      goRow("shield-check", "Privacy", "What agents see and what they may do", "#/privacy"),
      goRow("gear", "System", st ? `tapedeck ${st.version}` : "Status and agent setup", "#/system",
        yt == null ? null : h("span", { class: `p-chip${yt ? "" : " bad"}`, text: yt ? "YouTube reachable" : "YouTube blocked" }))),
    h("div", { class: "p-box" }, h("button", { class: "p-set danger", onclick: () => { pCloseAccount(); signOut(); } }, icon("sign-out"), h("div", { class: "p-t" }, h("b", { text: "Sign out" }))))].filter(Boolean));
}
function pCloseAccount(from = 0) {
  if ($("#acct").hidden) return;
  $("#acct-scrim").hidden = true;
  slideDown($("#acct"), from);
  $("#app").inert = false;
}
$("#acct-close").addEventListener("click", () => pCloseAccount());
$("#acct-scrim").addEventListener("click", () => pCloseAccount());
swipeDown($("#acct-drag"), $("#acct"), pCloseAccount);

// Activity: job rows in two groups. Polls every 3 s while something runs, like the desktop page.
const pCap = (title, sub) => [h("div", { class: "p-cap2", text: title }), ...(sub ? [h("p", { text: sub })] : [])];
function pJobRow(j) {
  const run = j.status === "queued" || j.status === "running";
  const ic = run ? icon("arrow-circle-down") : j.status === "failed" ? h("i", { class: "ph fill ph-warning p-bad" }) : j.status === "undone" ? icon("arrow-counter-clockwise") : h("i", { class: "ph fill ph-check-circle p-ok" });
  const songs = run ? (j.total ? `${j.done || 0} of ${j.total} songs` : j.status === "queued" ? "waiting" : "starting") : plural(j.done || 0, "song");
  const extra = j.failed ? `, ${j.failed} failed` : j.status === "undone" ? ", undone" : "";
  return h("div", { class: "p-job", title: j.error || "" }, ic,
    h("div", { class: "p-t" }, h("b", { class: "p-one", text: j.label || "Download" }),
      h("span", { text: [j.actor === "agent" ? "An agent" : "You", when(j.created), songs + extra].filter(Boolean).join(" · ") }),
      run ? h("div", { class: "p-pbar" }, h("i", { style: `width:${j.total ? Math.round(((j.done || 0) / j.total) * 100) : 0}%` })) : null),
    !run && j.done && j.status !== "undone" ? h("button", { class: "p-undo", onclick: () => undo(j) }, icon("arrow-counter-clockwise"), "Undo") : null);
}
async function pActivity() {
  clearTimeout(activityTimer);
  const live = fresh(), nav = pNav("#/library", h("button", { class: "p-rb", "aria-label": "Refresh", onclick: pActivity }, icon("arrow-clockwise")));
  const title = pTitle("Activity", "Downloads into your music folder. Undo removes exactly the files a download added.");
  if (!view.querySelector(".p-job")) view.replaceChildren(nav, title, pSkeleton());
  try {
    const jobs = await api("/api/jobs?limit=50");
    if (!live()) return;
    const run = running(jobs), rest = jobs.filter((j) => !run.includes(j));
    view.classList.add("p-pg");
    view.replaceChildren(nav, title, ...(jobs.length ? [
      ...(run.length ? [...pCap("Running"), h("div", { class: "p-box" }, run.map(pJobRow))] : []),
      ...(rest.length ? [...pCap("Finished"), h("div", { class: "p-box" }, rest.map(pJobRow))] : []),
    ] : [pEmpty("list-checks", "No downloads yet", "Keep a song, or download an album or a Spotify link, and it shows up here.", fillButton("search", "p-btn pri"))]));
    if (run.length) activityTimer = setTimeout(() => { if (routeName() === "activity" && PHONE()) pActivity(); }, 3000);
  } catch (err) { if (live()) view.replaceChildren(nav, title, pFailed("Could not load Activity", err, pActivity)); }
}

// Privacy: rules first, then Add a rule, then what agents may do. Same API calls as the desktop page.
function pChoose(options, current, onPick) {
  const m = $("#menu");
  m.replaceChildren(...options.map(([v, label]) => h("button", { onclick: () => { closeMenu(); onPick(v); } }, v === current ? ficon("check-circle") : h("i", { class: "ph" }), label)));
  m.hidden = false;
  m.style.left = m.style.top = "";
}
async function pPrivacy() {
  const live = fresh(), nav = pNav("#/library");
  const title = pTitle("Privacy", "Control your data, YouTube personalization, and what agents see.");
  view.replaceChildren(nav, title, pSkeleton());
  const [rules, perms, pset, st] = await Promise.all(["/api/private", "/api/permissions", "/api/privacy/settings", "/api/status"].map((u) => api(u).catch((err) => err)));
  if (!live()) return;
  view.classList.add("p-pg");
  const parts = [nav, title, ...dataPrivacySections(true, pset, st, pPrivacy), ...pCap("Hidden from agents")];
  if (rules instanceof Error) parts.push(pFailed("Could not load the rules", rules, pPrivacy));
  else parts.push(h("div", { class: "p-box" }, rules.length ? rules.map((r) => h("div", { class: "p-set" },
    h("div", { class: "p-t" }, h("b", { class: "p-one", text: r.label || r.key }), h("span", { text: `${r.kind[0].toUpperCase()}${r.kind.slice(1)} · hidden since ${new Date(r.created * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short" })}` })),
    h("button", { class: "p-unhide", onclick: async () => {
      try { await api(`/api/private/${r.id}`, { method: "DELETE" }); toast(`Agents can see ${r.label || r.key} again`); pPrivacy(); } catch (err) { toast(err.message, true); }
    } }, "Unhide")))
    : h("div", { class: "p-set" }, h("div", { class: "p-t" }, h("b", { text: "Nothing hidden" }), h("span", { text: "Hide things from any song's more menu, or add a rule below." })))));
  let kind = "artist";
  const hints = { artist: "Artist name", song: "Song id (11 characters)", album: "Album id (MPRE…)" };
  const key = h("input", { class: "p-inp", type: "text", placeholder: hints.artist, autocapitalize: "none", autocomplete: "off", spellcheck: "false", "aria-label": "Which" });
  const seg = h("div", { class: "p-seg wide", role: "tablist" }, ["artist", "song", "album"].map((k) => h("button", { type: "button", class: k === kind ? "on" : "", onclick: (e) => {
    kind = k;
    seg.querySelectorAll("button").forEach((b) => b.classList.toggle("on", b === e.currentTarget));
    key.placeholder = hints[k];
  } }, k[0].toUpperCase() + k.slice(1))));
  parts.push(h("form", { class: "p-box pad", onsubmit: async (e) => {
    e.preventDefault();
    const v = key.value.trim();
    if (!v) return;
    await hide({ kind, key: v, label: v });
    pPrivacy();
  } }, h("h4", { text: "Add a rule" }), seg, key, h("button", { class: "p-btn pri", type: "submit" }, icon("eye-slash"), "Hide from agents")));
  parts.push(...pCap("What agents may do", "Agents can always search the public catalog."));
  if (perms instanceof Error) parts.push(pFailed("Could not load the permissions", perms, pPrivacy));
  else {
    const save = async (change) => {
      try { await api("/api/permissions", { method: "PUT", body: change }); toast("Saved"); }
      catch (err) { toast(err.message, true); pPrivacy(); }
    };
    const labels = { library: "See your library", feed: "See your feed and top artists", likes: "See your likes", download: "Start downloads", jobs: "See download activity" };
    const undoLabels = { off: "Never", own: "Only their own", all: "Any download" };
    const undoValue = h("span", { class: "p-v sans", text: undoLabels[perms.undo] || perms.undo });
    parts.push(h("div", { class: "p-box" }, Object.entries(labels).map(([k, label]) => {
      const sw = h("button", { class: "p-tog", role: "switch", "aria-checked": perms[k] ? "true" : "false", "aria-label": label, onclick: () => {
        const on = sw.getAttribute("aria-checked") !== "true";
        sw.setAttribute("aria-checked", String(on));
        save({ [k]: on });
      } });
      return h("div", { class: "p-set", ...tap((e) => { if (e.target !== sw) sw.click(); }) }, h("div", { class: "p-t" }, h("b", { text: label })), sw);
    }), h("div", { class: "p-set", "data-menu": true, ...tap(() => pChoose(Object.entries(undoLabels), perms.undo, (v) => { perms.undo = v; undoValue.textContent = undoLabels[v]; save({ undo: v }); })) },
      h("div", { class: "p-t" }, h("b", { text: "Undo downloads" })), undoValue, h("i", { class: "ph ph-caret-right p-go" }))));
  }
  view.replaceChildren(...parts.filter(Boolean));
}

// System: key and value rows, Check YouTube, and the command that connects an agent.
async function pSystem() {
  const live = fresh(), check = h("button", { class: "p-txtb", onclick: async () => {
    check.disabled = true;
    check.lastChild.textContent = "Checking…";
    try { const r = await api("/api/check-stream", { method: "POST" }); toast(r.youtube ? "YouTube audio is reachable" : `Blocked: ${r.detail}`, !r.youtube); }
    catch (err) { toast(err.message, true); }
    pSystem();
  } }, icon("arrow-clockwise"), h("span", { text: "Check YouTube" }));
  const nav = pNav("#/library", check), title = pTitle("System");
  view.replaceChildren(nav, title, pSkeleton());
  try {
    const [st, pinfo] = await Promise.all([api("/api/status"), api("/api/proxy").catch((err) => err)]);
    if (!live()) return;
    view.classList.add("p-pg");
    const yt = st.youtube || {};
    const kv = (k, v) => h("div", { class: "p-set kv" }, h("div", { class: "p-t" }, h("b", { text: k })), v && v.nodeType ? v : h("span", { class: "p-v", text: v ?? "" }));
    const cmd = `tapedeck token --show agent\n\nclaude mcp add --transport http \\\n  tapedeck ${location.origin}/mcp \\\n  --header \\\n  "Authorization: Bearer <agent token>"`;
    view.replaceChildren(nav, title,
      h("div", { class: "p-box" }, kv("tapedeck", st.version), kv("yt-dlp", st.yt_dlp),
        kv("YouTube audio", yt.youtube == null ? "not checked yet" : h("span", { class: `p-chip${yt.youtube ? "" : " bad"}`, title: yt.detail || "", text: yt.youtube ? "Reachable" : "Blocked" })),
        typeof st.proxy_configured === "boolean" ? kv("Proxy", st.proxy_configured ? st.proxy_url : "direct / system VPN") : null,
        kv("Downloads", st.downloads), kv("Queue", st.queue), kv("Navidrome rescans", st.navidrome ? "on" : "off"),
        kv("Feed age", st.feed_age == null ? "not built yet" : `${Math.round(st.feed_age / 60)} min`)),
      proxyPanel(true, pinfo, pSystem),
      searchSettingsPanel(true, pSystem),
      h("div", { class: "p-box pad" }, h("h4", {}, icon("wifi-high"), "Listen anywhere"),
        h("p", { text: "Play Tapedeck on your phone away from home, through Tailscale." }),
        h("a", { class: "p-btn", href: "#/anywhere" }, icon("caret-right"), "How it works")),
      pairPanel(true),
      h("a", { class: "p-box pad imp-row", href: "#/import" }, h("h4", {}, icon("arrow-circle-down"), "Bring your library"),
        h("p", { text: "Move your playlists, liked songs and artists from Spotify, Apple Music or YouTube Music." })),
      h("div", { class: "p-box pad" }, h("h4", {}, icon("robot"), "Connect an agent"),
        h("p", { text: "Agents connect over MCP with the agent token, so they always get the privacy-filtered view. Never give an agent the owner token." }),
        h("pre", { class: "p-pre", text: cmd }),
        h("button", { class: "p-btn", onclick: async () => {
          // The clipboard API exists only on HTTPS or localhost; on a plain-HTTP LAN address the command is selectable instead.
          try { await navigator.clipboard.writeText(cmd); toast("Copied the command"); }
          catch { toast("Copying needs HTTPS here. Press and hold the command to select it.", true); }
        } }, icon("link"), "Copy command")));
  } catch (err) { if (live()) view.replaceChildren(nav, title, pFailed("Could not load System", err, pSystem)); }
}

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
  document.body.classList.toggle("offline", off);  // moves the page below the banner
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
// The song that stopped when the server went away carries on from there, unless the person paused it meanwhile
// (paused with no error), started another song, or signed out. Runs whenever the server answers again
// (`setOffline(false)`: the health retry, or any API call that got through first).
function resumeStopped() {
  const r = P.resumeAt;
  P.resumeAt = null;
  const t = current();
  const stopped = audio.error || !audio.paused;
  if (!(r && t && t.video_id === r.vid && TOKEN && stopped)) return;
  audio.src = streamUrl(t.video_id);
  P.seekOnLoad = () => { P.seekOnLoad = null; if (current() === t) audio.currentTime = r.at; };
  audio.addEventListener("loadedmetadata", P.seekOnLoad, { once: true });
  audio.play().catch((err) => { if (err.name !== "AbortError") toast(plainError(err), true); });
}
async function checkHealth() {
  if (!(await reachable())) return;  // still unreachable
  setOffline(false);
  if (!$("#app").hidden && view.querySelector(".p-mt.err, .empty.err")) route();
  else if (!$("#login").hidden) checkSetup();
}
window.addEventListener("offline", () => setOffline(true));
window.addEventListener("online", checkHealth);

// Phone router: returns false for a page that still uses the desktop view.
const LIBRARY_TAB = ["library", "activity", "privacy", "system", "import", "anywhere", "admin", "profile"];
function pRoute(name, id) {
  const tab = LIBRARY_TAB.includes(name) ? "library" : "discover";
  document.querySelectorAll("[data-tab]").forEach((a) => {
    const on = a.dataset.tab === tab;
    a.classList.toggle("on", on);
    a.querySelector(".ph").classList.toggle("fill", on);
  });
  view.classList.remove("p-pg");
  clearTimeout(activityTimer);
  pollBusy();  // the Library badge must also show jobs started elsewhere (an agent, another device)
  $("#tabbar").hidden = name === "search";
  $("#searchbar").hidden = name !== "search";
  const sub = { downloaded: pDownloaded, likes: pLikes, history: pHistory, artists: pArtists };
  const views = {
    discover: () => pDiscover(), search: () => { pSearch(); $("#p-q").focus(); },
    library: () => (sub[id] || pLibrary)(),
    album: () => pDetail("album", id), artist: () => pDetail("artist", id), playlist: () => pDetail("playlist", id),
    activity: pActivity, privacy: pPrivacy, system: pSystem, import: pImport, anywhere: pAnywhere,
  };
  const fn = views[name] || (name ? null : views.discover);
  if (!fn) return false;
  fn();
  return true;
}

// ---------- recap ----------
// Your month or year in Tapedeck (GET /api/recap), with a picture to save or send.
const pad2 = (n) => String(n).padStart(2, "0");
// The month picker: this month, then this year's earlier months, newest first ([label, "2026-12"]).
function recapMonths(now = new Date()) {
  const y = now.getFullYear(), m = now.getMonth() + 1;
  return Array.from({ length: m }, (_, k) => m - k).map((mm) =>
    [mm === m ? "This month" : new Date(y, mm - 1, 1).toLocaleDateString(undefined, { month: "long" }), `${y}-${pad2(mm)}`]);
}
let recapPeriod = "";
let recapYears = [new Date().getFullYear()];  // the server's `years`: from the first play (Spotify history included) to now
// This week · This month ▾ · This year ▾ (a year menu only when there is more than one year to pick).
function recapPicker(period) {
  const thisYear = `${new Date().getFullYear()}`;
  const pick = (opts, isOn, label) => {
    const on = opts.some(([, v]) => v === period);
    const sel = h("select", { class: `chip pick${on ? " on" : ""}`, "aria-label": label, onchange: (e) => vRecap(e.target.value) },
      ...(on ? [] : [h("option", { value: "", text: opts[0][0], selected: true, disabled: true, hidden: true })]),
      ...opts.map(([l, v]) => h("option", { value: v, text: l, selected: v === period })));
    return sel;
  };
  const years = recapYears.map((y) => [`${y}` === thisYear ? "This year" : `${y}`, `${y}`]);
  return h("div", { class: "recap-chips" },
    h("button", { class: `chip${period === "week" ? " on" : ""}`, onclick: () => vRecap("week") }, "This week"),
    pick(recapMonths(), null, "Pick a month"),
    years.length > 1 ? pick(years, null, "Pick a year")
      : h("button", { class: `chip${period === thisYear ? " on" : ""}`, onclick: () => vRecap(thisYear) }, "This year"));
}
// "212 hr 55 min": the parts that are not zero.
const hoursMinutes = (min) => [min >= 60 ? `${Math.floor(min / 60).toLocaleString()} hr` : "", min % 60 ? `${min % 60} min` : ""].filter(Boolean).join(" ");
// The big card (Spotify Wrapped style): the minutes as one huge number, and your number one artist beside it.
function recapHero(r) {
  const top = r.top_artists[0];
  if (!r.plays && !r.minutes) return h("section", { class: "rc-hero" }, h("div", { class: "rc-main" },
    h("div", { class: "rc-label", text: r.label }), h("div", { class: "rc-empty", text: "Nothing played yet" }),
    h("div", { class: "rc-line", text: "Play a few songs and your month fills in here." })));
  const count = (n, one) => `${n.toLocaleString()} ${one}${n === 1 ? "" : "s"}`;
  const line = [r.minutes ? `That's ${hoursMinutes(r.minutes)} of music` : "", r.songs ? count(r.songs, "song") : "", r.artists ? count(r.artists, "artist") : "",
    r.untimed ? `${count(r.untimed, "song")} of unknown length` : ""].filter(Boolean).join(" · ");
  return h("section", { class: "rc-hero" },
    h("div", { class: "rc-main" }, h("div", { class: "rc-label", text: r.label }),
      h("div", { class: "rc-big", text: r.minutes.toLocaleString() }), h("div", { class: "rc-unit", text: "minutes listened" }),
      line ? h("div", { class: "rc-line", text: line }) : null),
    top ? h("div", { class: "rc-top" },
      top.cover ? h("img", { class: "rc-photo", src: cover(top, 336), alt: "" }) : h("div", { class: "rc-photo", "aria-hidden": "true", text: (top.name || "?").trim().charAt(0).toUpperCase() }),
      h("div", { class: "rc-top-l", text: "Your top artist" }), h("div", { class: "rc-top-n", text: top.name })) : null);
}
async function vRecap(period = recapPeriod || recapMonths()[0][1]) {
  const live = fresh();
  recapPeriod = period;
  const show = (...kids) => view.replaceChildren(h("div", { class: "recap" }, ...kids));
  let chips = recapPicker(period);
  show(page("Your recap"), chips, ...loadingShelves());
  try {
    const r = await api(`/api/recap?period=${period}&tz=${new Date().getTimezoneOffset()}`);
    if (!live() || !location.hash.startsWith("#/recap") || recapPeriod !== period) return;
    if (Array.isArray(r.years) && r.years.length) { recapYears = r.years; chips = recapPicker(period); }  // a year menu once there are two
    const tracks = r.top_songs.map((t) => ({ ...t, artists: t.artist ? t.artist.split(", ") : [] }));
    // One ranked row: rank, picture, name, a second line. The first rank is mint, the rest are quiet.
    const row = (k, art, name, sub, onclick) => h("li", { class: `rc-row${onclick ? " play" : ""}`, ...(onclick ? { onclick, tabindex: 0, role: "button", onkeydown: (e) => { if (e.key === "Enter") onclick(); } } : {}) },
      h("span", { class: `rc-no${k ? "" : " first"}`, text: k + 1 }), art,
      h("span", { class: "rc-t" }, h("b", { class: "ttl", text: name }), h("span", { class: "sub", text: sub })));
    const songRow = (t, k) => row(k, t.cover ? coverImg(cover(t, 120), { class: "rc-art" }) : h("span", { class: "rc-art" }),
      t.title || t.video_id, [t.artist, plural(t.plays, "play")].filter(Boolean).join(" · "),
      // A song only Spotify's history knows has no YouTube Music id: nothing to play.
      t.video_id ? () => { const ok = tracks.filter((x) => x.video_id); playList(ok, ok.indexOf(t), `Recap · ${r.label}`); } : null);
    const artistRow = (a, k) => row(k, a.cover ? coverImg(cover(a, 120), { class: "rc-art round" }) : h("span", { class: "rc-art round", text: (a.name || "?").trim().charAt(0).toUpperCase() }),
      a.name, plural(a.plays, "play"));
    const busy = r.busiest_day ? new Date(`${r.busiest_day.date}T12:00:00`).toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long" }) : "";
    show(page("Your recap"), chips, recapHero(r),
      r.plays ? h("div", { class: "rc-cols" },
        h("section", {}, h("h2", { class: "rc-h" }, "Your top artists", h("span", { class: "rc-when", text: r.label })), h("ol", { class: "rc-list" }, r.top_artists.map(artistRow))),
        h("section", {}, h("h2", { class: "rc-h" }, "Your top songs", h("span", { class: "rc-when", text: r.label })), h("ol", { class: "rc-list" }, tracks.map(songRow)))) : null,
      r.plays ? h("div", { class: "rc-foot" },
        busy ? h("p", { class: "muted recap-busy", text: `Busiest day: ${busy}, ${plural(r.busiest_day.plays, "play")}.` }) : null,
        h("button", { class: "btn", onclick: () => recapImage(r) }, icon("image"), "Save image")) : null);
  } catch (err) { if (live()) show(page("Your recap"), chips, failed(err, () => vRecap(period))); }
}
// A 1080 x 1350 picture (the size Instagram and Messages show whole): covers come through /api/cover, same origin,
// so the canvas stays readable and can be saved.
let recapBusy = false;  // a double click must not make two pictures (or two share sheets)
async function recapImage(r) {
  if (recapBusy) return;
  recapBusy = true;
  try { await drawRecap(r); } finally { recapBusy = false; }
}
async function drawRecap(r) {
  const W = 1080, H = 1350, c = h("canvas", { width: W, height: H }), g = c.getContext("2d");
  const bg = g.createLinearGradient(0, 0, W, H);
  bg.addColorStop(0, "#0b0d0f"); bg.addColorStop(1, "#173a2e");
  g.fillStyle = bg; g.fillRect(0, 0, W, H);
  const font = (px, w = 600) => `${w} ${px}px system-ui, -apple-system, sans-serif`;
  const fit = (text, max) => { let t = text || ""; while (t && g.measureText(t).width > max) t = t.slice(0, -2); return t === (text || "") ? t : `${t}…`; };
  g.fillStyle = "#5fd4a8"; g.font = font(34); g.fillText("tapedeck", 80, 110);
  g.fillStyle = "#e6e8eb"; g.font = font(64, 700); g.fillText(fit(`Your ${r.label}`, W - 160), 80, 200);
  const stats = [[r.minutes, "minutes"], [r.plays, "plays"], [r.artists, "artists"]];
  stats.forEach(([n, label], k) => {
    const x = 80 + k * 320;
    g.fillStyle = "#e6e8eb"; g.font = font(72, 700); g.fillText(n.toLocaleString(), x, 330);
    g.fillStyle = "#9aa3ad"; g.font = font(30, 500); g.fillText(label, x, 375);
  });
  g.fillStyle = "#9aa3ad"; g.font = font(30, 600); g.fillText("TOP SONGS", 80, 470);
  const load = (src) => new Promise((ok) => { const im = new Image(); im.onload = () => ok(im); im.onerror = () => ok(null); im.src = src; });
  const arts = await Promise.all(r.top_songs.map((t) => (t.cover ? load(cover(t, 240)) : null)));
  r.top_songs.forEach((t, k) => {
    const y = 510 + k * 128;
    if (arts[k]) g.drawImage(arts[k], 80, y, 104, 104); else { g.fillStyle = "#22262b"; g.fillRect(80, y, 104, 104); }
    g.fillStyle = "#e6e8eb"; g.font = font(40, 650); g.fillText(fit(`${k + 1}. ${t.title || ""}`, W - 320), 214, y + 46);
    g.fillStyle = "#9aa3ad"; g.font = font(30, 500); g.fillText(fit(t.artist || "", W - 320), 214, y + 90);
  });
  if (r.top_artists.length) {
    g.fillStyle = "#9aa3ad"; g.font = font(30, 600); g.fillText("TOP ARTIST", 80, H - 120);
    g.fillStyle = "#e6e8eb"; g.font = font(48, 700); g.fillText(fit(r.top_artists[0].name, W - 160), 80, H - 64);
  }
  const blob = await new Promise((ok) => c.toBlob(ok, "image/png"));
  if (!blob) return toast("Couldn't make the picture", true);
  const name = `tapedeck-recap-${r.period}.png`, file = new File([blob], name, { type: "image/png" });
  if (navigator.canShare && navigator.canShare({ files: [file] })) {
    try { await navigator.share({ files: [file], title: `My ${r.label} in Tapedeck` }); return; }
    catch (err) { if (err.name === "AbortError") return; }
  }
  const a = h("a", { href: URL.createObjectURL(blob), download: name });
  document.body.append(a); a.click(); a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 10000);
  toast("Picture saved");
}

// ---------- router ----------
function route() {
  if (!TOKEN) return;
  if (pendingLink) {
    if (jam.on) toast("Leave the jam first", true);
    else handoff.open(pendingLink);
    pendingLink = null;
  }
  fresh();  // every page change makes earlier in-flight views stale, desktop pages included
  closeMenu();
  const plain = (part) => { try { return part && decodeURIComponent(part); } catch { return part; /* keep raw */ } };
  const [, name = "discover", rawId, rawSub] = location.hash.split("/");
  const id = plain(rawId), sub = plain(rawSub);
  if (name === "search") handoff.detach();
  document.querySelectorAll("[data-nav]").forEach((a) => a.classList.toggle("active", a.dataset.nav === name));
  markSidePlaylist();
  view.scrollTop = 0;
  clearTimeout(importTimer);
  clearTimeout(adminTimer);
  if (PHONE() && pRoute(name, id)) return;
  ({
    discover: () => vDiscover(), search: vSearch, library: vLibrary, activity: vActivity, privacy: vPrivacy, system: vSystem, recap: () => vRecap(), import: vImport, anywhere: vAnywhere,
    album: () => vDetail("album", id), artist: () => vDetail("artist", id), playlist: () => vDetail("playlist", id), my: () => vMyPlaylist(id),
    profile: vProfile, admin: () => vAdmin(id, sub),
    shared: () => vShared(id), jam: () => vJam(id),
  }[name] || vDiscover)();
}
window.addEventListener("hashchange", route);

function start() {
  ME = null;  // whoever was signed in before
  loadMe();
  health();  // learns whether the server is a Mac, for the banner above
  $("#login").hidden = true;
  $("#app").hidden = false;
  resetPlaylists();
  route();
  loadPlaylists();
  startSocial();
  pollBusy(true);
  if (PHONE()) pLoadLikes();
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
