// Friends, shared playlists and jams on screen. Loaded before app.js and uses its helpers ($, h, icon, api, toast…):
// only functions live at the top level here. The jam's own playback is jam.js.
"use strict";

const BACKROOMS = "https://thebackrooms.app";
const FRIENDS_EVERY = 30000;
const SOCIAL = { friends: null, drawn: "", withMe: [], invites: [], elsewhere: null, turnedDown: new Set(), timer: null };

// ---------- people ----------
// Their picture, or the first letter of their name. `avatar` already carries ?v=, so the token goes in with &.
function face(p, cls = "", title = p.name) {
  const letter = h("span", { class: `face ${cls}`, title, text: (p.name || "?").trim().slice(0, 1).toUpperCase() });
  if (!p.avatar || !p.avatar.startsWith("/")) return letter;  // only this server's own pictures get the token
  const img = h("img", { class: `face ${cls}`, title, alt: "", src: `${p.avatar}${p.avatar.includes("?") ? "&" : "?"}t=${encodeURIComponent(TOKEN)}` });
  img.addEventListener("error", () => img.replaceWith(letter));
  return img;
}
function faces(list, most = 5) {
  const more = list.length - most;
  return h("span", { class: "faces", "aria-label": list.map((p) => p.name).join(", ") }, list.slice(0, most).map((p) => face(p)), more > 0 ? h("span", { class: "face", text: `+${more}` }) : null);
}
function ago(at, now = Date.now() / 1000) {
  const m = Math.max(0, Math.round((now - at) / 60));
  if (m < 1) return "just now";
  if (m < 60) return `${m} min ago`;
  if (m < 60 * 24) return `${Math.round(m / 60)} hr ago`;
  const d = Math.round(m / 1440);
  return `${d} ${d === 1 ? "day" : "days"} ago`;
}
const personRow = (p, sub, ...end) => h("li", { class: "who" }, face(p, "mid"), h("div", { class: "who-t" }, h("b", { text: p.name }), sub ? h("span", { class: "muted", text: sub }) : null), ...end);

// ---------- sheet: one dialog at a time, over everything but toasts ----------
function openSheet(title, ...body) {
  closeSheet();
  const back = document.activeElement;
  const scrim = h("div", { id: "sheet", onclick: (e) => { if (e.target === scrim) closeSheet(); } },
    h("section", { class: "sheet", role: "dialog", "aria-modal": "true", "aria-label": title },
      h("header", {}, h("h2", { text: title }), h("button", { class: "icon", title: "Close", "aria-label": "Close", onclick: () => closeSheet() }, icon("x"))), ...body));
  scrim.back = back;
  document.body.append(scrim);
  $("#app").inert = true;
  scrim.querySelector("header button").focus();
  return scrim;
}
function closeSheet() {
  const s = $("#sheet");
  if (!s) return false;
  s.remove();
  $("#app").inert = false;
  if (s.back && s.back.isConnected) s.back.focus();
  return true;
}

// ---------- friends are listening to ----------
async function loadFriends() {
  const asked = TOKEN;
  try {
    const got = await api("/api/social/friends");
    if (TOKEN !== asked || !Array.isArray(got.friends)) return;
    SOCIAL.friends = got;
    placeFriends();
  } catch { /* an older server, or no answer: the rest of the page stands on its own */ }
}
// Friends go to the top of Discover. With nobody to show, the words about it wait at the bottom, out of the way.
function placeFriends() {
  if (routeName() !== "discover" || !SOCIAL.friends || view.querySelector(".skeleton, .p-skel")) return;
  const key = JSON.stringify({ ...SOCIAL.friends, friends: SOCIAL.friends.friends.map((f) => [f.id, f.track.video_id, f.playing, f.invite, f.listen_along, ago(f.at)]) });
  const old = $("#friends");
  if (old && SOCIAL.drawn === key && old.dataset.phone === String(PHONE())) return;
  if (old && old.contains(document.activeElement)) return;  // someone is choosing: not under their fingers
  if (old) old.remove();
  SOCIAL.drawn = key;
  const box = friendsSection(SOCIAL.friends);
  box.dataset.phone = String(PHONE());
  const head = view.querySelector(".toolbar, .p-head");
  if (SOCIAL.friends.friends.length && head) head.after(box); else view.append(box);
  markPlaying();
}
function friendsSection(d) {
  const title = "Friends are listening to";
  const turnOn = h("button", { class: PHONE() ? "p-pill" : "btn", onclick: () => setSharing(true) }, icon("headphones"), "Share what I play");
  const offer = d.sharing.server || (!d.people && d.backrooms !== "ok") ? null : turnOn;
  if (!d.friends.length) {
    const nobody = !d.people && d.backrooms === "not_linked";
    const words = nobody ? "No friends here yet. Connect the Backrooms in the Tapedeck app on your computer to see what your friends play, or add people to this server."
      : d.backrooms === "unreachable" ? "The Backrooms didn't answer, and nobody on this server is sharing what they play."
        : "Nobody is sharing what they play right now.";
    const end = nobody ? h("a", { class: PHONE() ? "p-pill" : "btn", href: BACKROOMS, target: "_blank", rel: "noopener" }, "Open the Backrooms") : offer;
    return h("section", { id: "friends", class: "friends quiet" }, h("h2", { text: title }), h("div", { class: "friends-none" }, icon("users-three"), h("p", { text: words }), end));
  }
  const cards = d.friends.map(friendCard);
  if (PHONE()) return h("section", { id: "friends" }, pSec(title, null, offer), h("div", { class: "p-shelf" }, cards));
  return h("section", { id: "friends", class: "shelf friends" }, h("div", { class: "friends-h" }, h("h2", { text: title }), offer), h("div", { class: "row" }, cards));
}
function friendCard(f) {
  const t = f.track, phone = PHONE(), play = () => playList([t]);
  const when = f.playing ? "Playing now" : ago(f.at);
  const more = [...(f.invite ? [["users-three", "Join the jam", () => joinJam(f.invite)]] : []),
    ...(f.listen_along ? [["headphones", `Listen along with ${f.name}`, () => listenAlong(f)]] : [])];
  const join = f.invite ? h("button", { class: "friend-go", onclick: (e) => { e.stopPropagation(); joinJam(f.invite); } }, "Join jam")
    : f.listen_along ? h("button", { class: "friend-go", onclick: (e) => { e.stopPropagation(); listenAlong(f); } }, "Listen along") : null;
  return h("div", { class: `${phone ? "p-card" : "card"} friend${f.playing ? " live" : ""}`, "data-vid": t.video_id, ...tap(play), "aria-label": `${f.name}: ${t.title} by ${artistsOf(t)}. ${when}. Play it.`,
    oncontextmenu: (e) => { e.preventDefault(); openMenu(e.currentTarget, t, more); } },
  phone ? pArt(t, 300) : h("div", { class: "art" }, t.cover ? coverImg(cover(t)) : null, h("span", { class: "play" }, icon("play"))),
  h("div", { class: "friend-who" }, face(f, "small"), h("span", { class: "friend-name", text: f.name }), h("span", { class: "friend-when", text: when })),
  h("div", { class: "t", text: t.title }), h("div", { class: "a", text: artistsOf(t) }), join);
}
async function setSharing(on) {
  try {
    await api("/api/social/settings", { method: "PUT", body: { share_listening: on } });
    toast(on ? "People on this server see what you play from now on" : "Nobody on this server sees what you play");
    if (on) reportNow();
    loadFriends();
    return true;
  } catch (err) { toast(err.message, true); return false; }
}
async function listenAlong(f) {
  try {
    const t = await api("/api/social/follow", { method: "POST", body: { id: f.id } });
    if (jam.on) return toast("Leave the jam first", true);
    handoff.open(`#/listen-along/${t.host}?${new URLSearchParams({ token: t.token, origin: t.origin })}`);
  } catch (err) { toast(err.message, true); }
}
// Privacy page, both layouts: the switch behind "Share what I play".
function sharingPanel(phone) {
  const title = "What people on this server see", words = "Show the others on this server the song you are playing, or your last one. Songs you hide from agents never show.";
  const box = h("div", { class: phone ? "p-box" : "panel" });
  api("/api/social/settings").then((s) => {
    if (phone) {
      const sw = h("button", { class: "p-tog", role: "switch", "aria-checked": String(s.share_listening), "aria-label": "Share what I play", onclick: async () => {
        const on = sw.getAttribute("aria-checked") !== "true";
        if (await setSharing(on)) sw.setAttribute("aria-checked", String(on));
      } });
      box.append(h("div", { class: "p-set", ...tap((e) => { if (e.target !== sw) sw.click(); }) }, h("div", { class: "p-t" }, h("b", { text: "Share what I play" }), h("span", { text: words })), sw));
    } else {
      const input = h("input", { type: "checkbox", checked: s.share_listening ? true : null, onchange: async () => { if (!await setSharing(input.checked)) input.checked = !input.checked; } });
      box.append(h("h2", { text: title }), h("p", { text: words }), h("div", { class: "toggles" }, h("label", { class: "toggle" }, input, h("span", { text: "Share what I play" }))));
    }
  }).catch(() => box.remove());
  return phone ? [...pCap(title), box] : [box];
}

// ---------- shared playlists ----------
const pageLink = (path) => location.origin + path;
// A link made at localhost opens on this computer only: say so instead of handing out a dead link.
const localNote = () => isLocalHost() ? h("p", { class: "sheet-note" }, icon("warning"), "You opened Tapedeck at a local address, so these links only work on this computer. Open it at your server's network address first.") : "";
const canBackrooms = () => !!SOCIAL.friends && SOCIAL.friends.backrooms === "ok";
async function loadWithMe() {
  const asked = TOKEN;
  try {
    const got = await api("/api/social/playlists");
    if (TOKEN !== asked) return;
    SOCIAL.withMe = got.with_me || [];
  } catch { SOCIAL.withMe = []; }
}
const withMeHref = (p) => (p.id ? `#/my/${p.id}` : `#/shared/${encodeURIComponent(p.code)}`);
const withMeLinks = () => SOCIAL.withMe.length ? [h("div", { class: "side-h", style: "margin-top:12px", text: "Shared with you" }),
  ...SOCIAL.withMe.map((p) => h("a", { href: withMeHref(p), "data-pl": p.id || p.code, title: `${p.name}, by ${p.by.name}`, class: p.id && p.id === openPlaylistId() ? "active" : null }, icon("users-three"), h("span", { text: p.name })))] : [];

async function openShare(pid, name) {
  const base = `/api/social/playlists/${encodeURIComponent(pid)}`;
  let s, others;
  try { [s, others] = await Promise.all([api(`${base}/share`), api("/api/social/people")]); } catch (err) { return toast(err.message, true); }
  const body = h("div", { class: "sheet-b" });
  openSheet(`Share ${name}`, body);
  const change = async (path, opts, done) => {
    try { s = await api(`${base}${path}`, opts); draw(); if (done) done(); } catch (err) { toast(err.message, true); draw(); }
  };
  const copyLink = (role, said) => change("/share", { method: "POST", body: { role } }, () => copyText(pageLink((role === "editor" ? s.invite : s.link).path), said));
  function row(p) {
    const now = (s.people.find((x) => x.id === p.id) || {}).role || "none";
    const pick = h("select", { "aria-label": `What ${p.name} can do`, onchange: () => change(`/people/${encodeURIComponent(p.id)}`,
      pick.value === "none" ? { method: "DELETE" } : { method: "PUT", body: { role: pick.value } }) },
    [["none", "Not shared"], ["viewer", "Can play"], ["editor", "Can edit"]].map(([v, t]) => h("option", { value: v, text: t, selected: v === now ? true : null })));
    return personRow(p, null, pick);
  }
  function draw() {
    const shared = s.link || s.invite || s.people.length || s.backrooms.url;
    const far = s.backrooms, able = far.state === "ok" && canBackrooms();
    body.replaceChildren(
      localNote(),
      s.left_out ? h("p", { class: "sheet-note" }, icon("eye-slash"), `${plural(s.left_out, "song")} you hid from agents ${s.left_out === 1 ? "is" : "are"} left out for everyone else.`) : "",
      h("div", { class: "sheet-row" }, h("div", {}, h("b", { text: "Link to play" }), h("p", { class: "muted", text: "Anyone signed in to this server can play it and save a copy." })),
        h("button", { class: "btn primary", onclick: () => copyLink("viewer", "Link copied") }, icon("link"), "Copy link")),
      h("div", { class: "sheet-row" }, h("div", {}, h("b", { text: "Invite to edit" }), h("p", { class: "muted", text: "Add and remove songs together. The link works for 7 days." })),
        h("button", { class: "btn", onclick: () => copyLink("editor", "Invite copied. It works for 7 days") }, icon("user-plus"), "Copy invite")),
      others.length ? h("div", { class: "sheet-part" }, h("h3", { text: "People on this server" }), h("ul", { class: "who-list" }, others.map(row))) : "",
      h("div", { class: "sheet-row" }, h("div", {}, h("b", { text: "The Backrooms" }), h("p", { class: "muted", text: able ? "For friends with a Tapedeck of their own. Paste the link in any chat."
        : far.state === "not_linked" ? "Connect the Backrooms in the Tapedeck app on your computer to share with friends who have their own server."
          : far.state === "in_app" ? "Only the owner of this server can share through the Backrooms."
            : SOCIAL.friends && SOCIAL.friends.backrooms === "unreachable" ? "The Backrooms didn't answer. Try again in a moment." : "The Backrooms can't take playlists yet." })),
      able ? h("button", { class: "btn", onclick: () => far.url ? copyText(far.url, "Backrooms link copied") : change("/share", { method: "POST", body: { to: "backrooms", friends: null } }, () => copyText(s.backrooms.url, "Backrooms link copied")) }, icon("link"), "Copy link") : ""),
      shared ? h("div", { class: "sheet-end" }, twoClickButton("Stop sharing", "Click again to stop for everyone", "btn danger", "x", () => change("/share", { method: "DELETE" }, () => toast("No longer shared. Copies people saved stay theirs")))) : "");
  }
  draw();
}
async function saveCopy(path) {
  try {
    const p = await api(path, { method: "POST" });
    await loadPlaylists();
    location.hash = `#/my/${p.id}`;
    toast(`Saved ${p.name} to your playlists`);
  } catch (err) { toast(err.message, true); }
}
const byLine = (p) => h("div", { class: "by" }, face(p, "small"), h("span", { text: p.name }));

// A menu of your own items, in the same place and look as a song's: [icon, label, fn].
function openItems(anchor, items) {
  $("#menu").replaceChildren(...items.map(([ic, label, fn]) => h("button", { onclick: (e) => { e.stopPropagation(); closeMenu(); fn(); } }, icon(ic), label)));
  placeMenu(anchor);
}
// The phone's page for one playlist, yours or shared: buttons are [icon, label, fn], more is the same for the ⋯ menu,
// extra(i) adds items to a row's menu, by(i) says who added a row.
function pPlaylist({ title, by, tracks, note, buttons = [], more = [], extra = null, added = null, hint }) {
  const covers = tracks.filter((t) => t.cover).slice(0, 4), playAt = (k) => playList(tracks, k, title);
  const art = covers.length === 4 ? h("div", { class: "p-quad" }, covers.map((t) => pArt(t, 220))) : covers.length ? pArt(covers[0], 500) : h("div", { class: "p-art" });
  const count = [plural(tracks.length, "song"), tracks.some((t) => t.duration) ? `${minutes(tracks)} min` : null].filter(Boolean).join(", ");
  const row = (t, k) => pRow(t, { onclick: () => playAt(k), end: [added ? face(added(k), "small", `Added by ${added(k).name}`) : null, h("span", { class: "p-when", text: fmt(t.duration) }),
    h("button", { class: "p-ib", "aria-label": `More for ${t.title}`, "data-menu": true, onclick: (e) => { e.stopPropagation(); openMenu(e.currentTarget, t, extra ? extra(k) : []); } }, icon("dots-three"))] });
  view.replaceChildren(
    pNav("#/library", more.length ? h("button", { class: "p-rb", "aria-label": `More for ${title}`, "data-menu": true, onclick: (e) => { e.stopPropagation(); openItems(e.currentTarget, more); } }, icon("dots-three")) : null),
    h("div", { class: "p-hero" }, art, h("h1", { class: "p-one", text: title }), by ? byLine(by) : null, h("p", { text: [note, count].filter(Boolean).join(" · ") })),
    h("div", { class: "p-btns" }, tracks.length ? h("button", { class: "p-btn pri", onclick: () => playAt(0) }, ficon("play"), "Play") : null,
      buttons.map(([ic, label, fn]) => h("button", { class: "p-btn", onclick: fn }, icon(ic), label))),
    h("div", { class: "p-rows", style: "padding-top:12px" }, tracks.length ? tracks.map(row) : pEmpty("music-notes", "No songs yet", hint)));
  markPlaying();
}

// #/shared/<code>: what a link opens. #/shared alone: everything shared with you (the phone's Library links here).
async function vShared(code) {
  const live = fresh();
  if (!code) {
    await loadWithMe();
    if (!live()) return;
    view.replaceChildren(...(PHONE() ? [pNav("#/library"), pTitle("Shared with you")] : [page("Shared with you")]), SOCIAL.withMe.length ? h("div", { class: "who-list" }, SOCIAL.withMe.map((p) => h("a", { class: "who", href: withMeHref(p) },
      p.covers.length ? coverImg(cover({ cover: p.covers[0] }, 80), { class: "thumb" }) : h("span", { class: "thumb" }),
      h("div", { class: "who-t" }, h("b", { text: p.name }), h("span", { class: "muted", text: `${p.by.name} · ${plural(p.count, "song")}${p.role === "editor" ? " · you can edit" : ""}` })), icon("caret-right"))))
      : empty("users-three", "Nothing yet. A playlist someone shares with you shows up here."));
    return;
  }
  view.replaceChildren(...loadingShelves());
  try {
    const d = await api(`/api/social/shared/${encodeURIComponent(code)}`);
    if (!live()) return;
    if (d.mine && d.playlist_id) { location.replace(`#/my/${d.playlist_id}`); return; }
    const first = d.tracks.find((t) => t.cover), at = `/api/social/shared/${encodeURIComponent(code)}`;
    const save = () => saveCopy(`${at}/copy`);
    const keep = async () => {
      try { const j = await api(`${at}/join`, { method: "POST" }); await loadPlaylists(); location.hash = `#/my/${j.playlist_id}`; } catch (err) { toast(err.message, true); }
    };
    if (PHONE()) {
      const joins = d.source === "server" && !d.joined;
      return pPlaylist({ title: d.name, by: d.by, tracks: d.tracks, note: d.role === "editor" ? "You're invited to edit" : "Shared playlist",
        buttons: [d.joined ? ["playlist", "Open", () => { location.hash = `#/my/${d.playlist_id}`; }] : joins ? ["plus", d.role === "editor" ? "Join and edit" : "Add to library", keep] : ["copy", "Save a copy", save]],
        more: d.joined || joins ? [["copy", "Save a copy", save]] : [] });
    }
    view.replaceChildren(
      h("div", { class: "hero playlist" }, first ? h("img", { src: cover(first, 400), alt: "" }) : h("div"),
        h("div", {}, h("div", { class: "muted", text: d.role === "editor" ? "You're invited to edit" : "Shared playlist" }), h("h1", { text: d.name }), byLine(d.by), h("div", { class: "muted", text: plural(d.count, "song") }),
          h("div", { class: "actions" },
            d.tracks.length ? h("button", { class: "btn primary", onclick: () => playList(d.tracks, 0, d.name) }, icon("play"), "Play") : null,
            d.joined ? h("a", { class: "btn", href: `#/my/${d.playlist_id}` }, "Open in your library")
              : d.source === "server" ? h("button", { class: "btn", onclick: keep }, icon("plus"), d.role === "editor" ? "Join and edit" : "Add to your library") : null,
            h("button", { class: "btn", onclick: save }, icon("copy"), "Save a copy")))),
      trackTable(d.tracks));
    markPlaying();
  } catch (err) { if (live()) view.replaceChildren(err.status === 404 ? empty("link", err.message) : failed(err, () => vShared(code))); }
}
// The parts a playlist page adds when it is shared: whose it is, and what you can do with it.
const copyJoined = (d) => saveCopy(`/api/social/playlists/${encodeURIComponent(d.id)}/copy`);
async function leavePlaylist(d) {
  try {
    await api(`/api/social/playlists/${encodeURIComponent(d.id)}/membership`, { method: "DELETE" });
    await loadPlaylists();
    location.hash = PHONE() ? "#/shared" : "#/library";
    toast(`${d.name} is out of your library`);
  } catch (err) { toast(err.message, true); }
}
function sharedActions(d) {
  if (d.role === "owner") return [h("button", { class: "btn", onclick: () => openShare(d.id, d.name) }, icon("export"), d.shared ? "Shared" : "Share")];
  return [h("button", { class: "btn", onclick: () => copyJoined(d) }, icon("copy"), "Save a copy"), twoClickButton("Remove", "Click again to remove", "btn", "x", () => leavePlaylist(d))];
}

// ---------- jams ----------
const JAM_OVER = { host_left: "The host ended the jam", host_lost: "The jam ended: the host lost connection", removed: "The host removed you from the jam", lost: "You're no longer in the jam" };
const jamDo = (p) => { if (p) p.catch((err) => toast(err.message, true)); };
function jamAdd(tracks, next = false) {
  const songs = tracks.filter((t) => t.video_id).slice(0, 200);
  if (songs.length) jamDo(jam.act("add", { tracks: songs, next: next && jam.state.can_control }).then(() => toast(songs.length === 1 ? `Added to the jam: ${songs[0].title}` : `Added ${songs.length} songs to the jam`)));
}
// Choosing a song or a list while in a jam: it plays for everyone, or joins the queue when only the host may choose.
function jamPlay(tracks, i) {
  if (!jam.state.can_control) return jamAdd([tracks[i]]);
  const songs = tracks.slice(i).filter((t) => t.video_id).slice(0, 200);
  if (songs.length) jamDo(jam.act("play_now", { tracks: songs }));
}
function enterJam(state) {
  SOCIAL.elsewhere = null;
  handoff.detach();
  if (P.fetching) { P.fetchSeq += 1; P.fetching = P.playWhenFetched = false; }
  jam.enter(state);
}
async function startJam() {
  try {
    const at = Math.max(0, P.i), from = Math.max(0, at - 5), queue = P.queue.slice(from, from + 200);
    const made = await api("/api/jams", { method: "POST", body: { queue, index: queue.length ? at - from : -1, position_ms: Math.round((audio.currentTime || 0) * 1000), paused: audio.paused } });
    enterJam(made);
    if (made.left_out) toast(`${plural(made.left_out, "song")} you hid from agents stayed out of the jam`);
    openJamSheet();
  } catch (err) { toast(err.message, true); }
}
async function joinJam(code) {
  try {
    const state = await api("/api/jams/join", { method: "POST", body: { code } });
    SOCIAL.invites = SOCIAL.invites.filter((i) => i.code !== code);
    if (location.hash.startsWith("#/jam/")) location.replace("#/discover");
    enterJam(state);
    toast(`You joined ${state.name}`);
    if (!PHONE()) openQueue();
  } catch (err) { toast(err.message, true); }
}
function leaveJam() {
  const host = jam.state.role === "host";
  closeSheet();
  jam.leave().then(() => toast(host ? "Jam ended" : "You left the jam")).catch((err) => toast(err.message, true));
  jamChanged();
}
function jamOver(reason) {
  closeSheet();
  jamChanged();
  toast(JAM_OVER[reason] || "The jam is over");
}
// Everything on screen that says something about the jam.
function jamChanged() {
  const s = jam.state, away = !s && SOCIAL.elsewhere, invite = !s && !away && SOCIAL.invites.find((i) => !SOCIAL.turnedDown.has(i.code));
  document.body.classList.toggle("jamming", !!s);
  const bar = $("#jam-bar");
  bar.hidden = !s && !away && !invite;
  if (s) {
    const words = jam.held && !s.paused ? "Paused on this device" : s.host_away ? "The host lost connection" : s.name;
    bar.replaceChildren(icon("users-three"), h("span", { text: words }), faces(s.people, 3),
      jam.held && !s.paused ? h("button", { class: "btn primary", onclick: () => jam.toggle() }, icon("play"), "Catch up") : h("button", { class: "btn", onclick: openJamSheet }, "Open"));
  } else if (away) {
    bar.replaceChildren(icon("users-three"), h("span", { text: `${away.name}, on your other device` }), h("button", { class: "btn primary", onclick: () => { SOCIAL.elsewhere = null; enterJam(away); } }, "Listen here"));
  } else if (invite) {
    bar.replaceChildren(face(invite.host, "small"), h("span", { text: `${invite.host.name} invited you to a jam` }),
      h("button", { class: "btn primary", onclick: () => joinJam(invite.code) }, "Join"),
      h("button", { class: "icon", title: "Not now", "aria-label": "Not now", onclick: () => { SOCIAL.turnedDown.add(invite.code); jamChanged(); } }, icon("x")));
  }
  const head = $("#queue-jam");
  head.replaceChildren(jamHead());
  if (SOCIAL.drawSheet) SOCIAL.drawSheet();
}
// Top of the queue: start one, or whose it is.
function jamHead() {
  const s = jam.state;
  if (!s) return h("button", { class: "btn", onclick: startJam }, icon("users-three"), "Start a jam");
  return h("div", { class: "jam-head" }, h("div", {}, h("b", { text: s.name }), faces(s.people)), h("button", { class: "btn", onclick: openJamSheet }, icon("user-plus"), "Invite"),
    h("button", { class: "btn", onclick: leaveJam }, s.role === "host" ? "End" : "Leave"));
}
const addedBy = (k) => { const q = jam.on && jam.state.queue[k]; return q && q.added_by ? face(q.added_by, "small", `Added by ${q.added_by.name}`) : null; };
async function openJamSheet() {
  if (!jam.on) return;
  const others = await api("/api/social/people").catch(() => []);
  const asked = new Set();
  const body = h("div", { class: "sheet-b" });
  if (!jam.on) return;
  openSheet(jam.state.name, body);
  const qr = h("div", { class: "jam-qr" });
  let qrFor = "";
  const invite = (what) => api(`/api/jams/${jam.state.id}/invite`, { method: "POST", body: what });
  SOCIAL.drawSheet = () => {
    if (!body.isConnected) { SOCIAL.drawSheet = null; return; }
    const s = jam.state;
    if (!s) return;
    const host = s.role === "host", link = s.source === "backrooms" ? `${BACKROOMS}/listen/jam/${s.invite.code.replace(/^br-/, "")}` : pageLink(s.invite.path);
    if (qrFor !== link && s.source === "server") { qrFor = link; loadQr().then((lib) => { const svg = qrSvg(lib, link); svg.setAttribute("aria-label", "QR code that opens the jam"); qr.replaceChildren(svg); }).catch(() => qr.remove()); }
    const here = new Set(s.people.map((p) => p.username || p.name));
    const ask = s.source === "server" ? others.filter((p) => !here.has(p.username || p.name)) : [];
    const control = h("input", { type: "checkbox", checked: s.guest_control ? true : null, onchange: () => jamDo(jam.act("guest_control", { on: control.checked })) });
    body.replaceChildren(s.source === "server" ? localNote() : "",
      h("div", { class: "jam-invite" }, s.source === "server" ? qr : "", h("div", {}, h("p", { class: "muted", text: s.source === "server" ? "Anyone signed in to this server can join. Scan the code or send the link." : "This jam came through the Backrooms." }),
        h("button", { class: "btn primary", onclick: () => copyText(link, "Link copied") }, icon("link"), "Copy link"),
        host && s.source === "server" && canBackrooms() ? h("button", { class: "btn", onclick: async () => {
          try { const url = s.invite.url || (await invite({ to: "backrooms" })).invite.url; copyText(url, "Backrooms link copied. Paste it in any chat"); } catch (err) { toast(err.message, true); }
        } }, icon("link"), "Copy Backrooms link") : "")),
      h("div", { class: "sheet-part" }, h("h3", { text: plural(s.people.length, "person").replace("persons", "people") }), h("ul", { class: "who-list" }, s.people.map((p) => personRow(p, p.role === "host" ? "Host" : p.connected ? null : "Reconnecting…",
        host && p.id !== s.me ? h("button", { class: "btn", onclick: () => jamDo(jam.act("kick", { person: p.id })) }, "Remove") : null)),
      ask.map((p) => personRow(p, asked.has(p.id) ? "Invited" : null, h("button", { class: "btn", disabled: asked.has(p.id), onclick: () => {
        asked.add(p.id); invite({ people: [p.id] }).then(SOCIAL.drawSheet).catch((err) => { asked.delete(p.id); toast(err.message, true); SOCIAL.drawSheet(); });
      } }, "Invite"))))),
      host ? h("label", { class: "toggle" }, control, h("span", { text: "Let others change what's playing" })) : s.can_control ? "" : h("p", { class: "muted", text: "Only the host changes what's playing. You can add songs." }),
      h("div", { class: "sheet-end" }, h("button", { class: `btn${host ? " danger" : ""}`, onclick: leaveJam }, host ? "End the jam for everyone" : "Leave the jam")));
  };
  SOCIAL.drawSheet();
}
// #/jam/<code>: the click on Join is also what lets the browser start the sound.
function vJam(code) {
  fresh();
  const known = SOCIAL.invites.find((i) => i.code === code);
  if (jam.on && jam.state.invite.code === code) { location.replace("#/discover"); return; }
  view.replaceChildren(h("div", { class: "empty jam-door" }, icon("users-three"), h("h1", { text: known ? `Join ${known.name}?` : "Join this jam?" }),
    h("p", { text: "One queue for everyone, and everyone hears the same second of the same song." }), h("button", { class: "btn primary", onclick: () => joinJam(code) }, "Join")));
}

// ---------- once a session ----------
async function loadJams(first = false) {
  const asked = TOKEN;
  try {
    const got = await api("/api/jams");
    if (TOKEN !== asked) return;
    SOCIAL.invites = got.invites || [];
    // Back after a reload: straight in. With something else on, or a jam begun on another device: ask first.
    if (!jam.on) { if (got.jam && first && P.i < 0) enterJam(got.jam); else SOCIAL.elsewhere = got.jam; }
    jamChanged();
  } catch { /* an older server: no jams */ }
}
function startSocial() {
  stopSocial();
  loadJams(true);
  loadFriends();
  SOCIAL.timer = setInterval(() => {
    if (document.visibilityState !== "visible" || !TOKEN) return;
    if (!jam.on) loadJams();
    if (routeName() === "discover") loadFriends();
  }, FRIENDS_EVERY);
}
function stopSocial() {
  clearInterval(SOCIAL.timer);
  jam.stop();
  Object.assign(SOCIAL, { friends: null, drawn: "", withMe: [], invites: [], elsewhere: null });
  SOCIAL.turnedDown.clear();
  closeSheet();
  jamChanged();
}
