// Friends, shared playlists and jams on screen. Loaded before app.js and uses its helpers ($, api, toast, card, band…):
// only functions live at the top level here. The jam's own playback is jam.js.
"use strict";

const BACKROOMS = "https://thebackrooms.app";
const FRIENDS_EVERY = 30000, INVITES_EVERY = 10000;  // whoever invites you is waiting
const SOCIAL = { link: null, friends: null, drawn: "", withMe: [], invites: [], elsewhere: null, turnedDown: new Set(), timer: null };

// ---------- people ----------
function faces(list, most = 5) {
  const more = list.length - most;
  return h("span", { class: "faces", "aria-label": list.map((p) => p.name).join(", ") }, list.slice(0, most).map((p) => face(p)), more > 0 ? h("span", { class: "face", text: `+${more}` }) : null);
}
// "now", "4 min", "3 hr", "2 days": short times beside a friend's song.
function since(at, now = Date.now() / 1000) {
  const m = Math.max(0, Math.floor((now - at) / 60));
  return m < 1 ? "now" : m < 60 ? `${m} min` : m < 1440 ? `${Math.floor(m / 60)} hr` : m < 2880 ? "1 day" : `${Math.floor(m / 1440)} days`;
}
const personRow = (p, sub, ...end) => h("li", { class: "who" }, face(p, "mid", ""), h("div", { class: "two" }, h("b", { text: p.name }), sub ? h("span", { text: sub }) : null), ...end);

// ---------- dialog: one at a time, over everything but toasts; a sheet from the bottom on a phone ----------
function openSheet(title, ...body) {
  closeSheet();
  const back = document.activeElement;
  const scrim = h("div", { id: "sheet", onclick: (e) => { if (e.target === scrim) closeSheet(); } },
    h("section", { class: "sheet", role: "dialog", "aria-modal": "true", "aria-label": title }, h("i", { class: "grab phone-only" }),
      h("header", {}, h("h2", { text: title }), h("button", { type: "button", class: "ico", title: "Close", "aria-label": "Close", onclick: () => closeSheet() }, icon("x"))), ...body));
  scrim.back = back;
  document.body.append(scrim);
  hold(scrim);
  if (!calm.matches) {
    scrim.animate([{ opacity: 0 }, { opacity: 1 }], 160);
    scrim.firstChild.animate(PHONE() ? [{ transform: "translateY(100%)" }, { transform: "none" }] : [{ transform: "scale(.96)" }, { transform: "none" }], { duration: PHONE() ? 280 : 160, easing: PHONE() ? SHEET : OUT });
  }
  focusIn(scrim.firstChild, scrim.querySelector("header button"));
  return scrim;
}
function closeSheet() {
  const s = $("#sheet");
  if (!s) return false;
  s.remove();
  release(s);
  if (s.back && s.back.isConnected) s.back.focus();
  s.dispatchEvent(new Event("closed"));
  return true;
}

// ---------- what friends play ----------
async function loadFriends() {
  const asked = TOKEN;
  try {
    const got = await api("/api/social/friends");
    if (TOKEN !== asked || !Array.isArray(got.friends)) return;
    SOCIAL.friends = got;
    placeFriends();
    drawFriends();
  } catch { /* an older server, or no answer: the rest of the page stands on its own */ }
}
// Home's row, under your mixes. With nobody to show it is not there: the Friends panel says why.
function placeFriends() {
  const slot = $("#friends-slot"), d = SOCIAL.friends;
  if (!slot || !d) return;
  const key = JSON.stringify(d.friends.map((f) => [f.id, f.track.video_id, f.playing, f.invite, f.listen_along, since(f.at)]));
  if (slot.childElementCount && SOCIAL.drawn === key) return;
  if (slot.contains(document.activeElement)) return;  // someone is choosing: not under their fingers
  SOCIAL.drawn = key;
  slot.replaceChildren(...(d.friends.length ? [h("section", { id: "friends", class: "shelf" }, sectionHead("Friends are listening to", "", h("button", { type: "button", class: "more-link", onclick: () => openRight("friends") }, "Show all")), carousel(d.friends.map(friendCard)))] : []));
  markPlaying();
}
const friendItems = (f) => [...(f.invite ? [["users-three", "Join the jam", () => joinJam(f.invite)]] : []), ...(f.listen_along ? [["headphones", `Listen along with ${f.name}`, () => listenAlong(f)]] : [])];
function friendCard(f) {
  const t = f.track, words = f.playing ? "listening now" : `${since(f.at)}${f.at > Date.now() / 1000 - 60 ? "" : " ago"}`;
  const el = card(t, [t], "", { cls: `friend${f.playing ? " live" : ""}`, picture: h("span", { class: "with-face" }, art(t, 320), face(f, "mid", "")), sub: `${f.name} · ${words}`, extra: friendItems(f) });
  el.setAttribute("aria-label", `${f.name}: ${t.title} by ${artistsOf(t)}, ${words}. Play it.`);
  return el;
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
  const last = newChoice();
  try {
    const t = await api("/api/social/follow", { method: "POST", body: { id: f.id } });
    if (!last()) return;
    if (jam.on) return toast("Leave the jam first", true);
    handoff.open(`#/listen-along/${t.host}?${new URLSearchParams({ token: t.token, origin: t.origin })}`);
  } catch (err) { if (last()) toast(err.message, true); }
}
// Friends and jams: the right panel on a wide window, a page on a phone. The jam (or how to start one) is on top.
function friendsPanel() {
  if (!allowed("social")) return [h("div", { class: "side-none" }, h("b", { text: "Jams and sharing are off for you" }), h("p", { text: "Ask the owner of this server to let you use them." }))];
  const d = SOCIAL.friends, out = [];
  if (jam.on) out.push(jamCard());
  else {
    out.push(...SOCIAL.invites.map((i) => h("div", { class: "side-card" }, h("div", { class: "who" }, face(i.host, "mid", ""), h("div", { class: "two" }, h("b", { text: i.name }), h("span", { text: `${i.host.name} invited you` }))),
      h("div", { class: "side-acts" }, pillButton("Join", () => joinJam(i.code), "primary")))));
    out.push(h("div", { class: "side-card" }, h("b", { text: "Listen together" }), h("p", { text: "A jam plays the same song for everyone at once. Anyone you invite can add songs." }), h("div", { class: "side-acts" }, pillButton("Start a jam", startJam, "primary"))));
  }
  if (!d) return out;
  if (d.friends.length) out.push(h("ul", { class: "friend-list" }, d.friends.map(friendRow)));
  else {
    const nobody = !d.people && d.backrooms === "not_linked";
    out.push(h("div", { class: "side-none" }, h("b", { text: nobody ? "No friends here yet" : "It's quiet" }), h("p", { text: nobody ? "Connect the Backrooms in the Tapedeck app on your computer to see what your friends play, or add people to this server."
      : d.backrooms === "unreachable" ? "The Backrooms didn't answer, and nobody on this server is sharing what they play." : "Nobody is sharing what they play right now." }), nobody ? h("a", { class: "pill small", href: BACKROOMS, target: "_blank", rel: "noopener" }, "Open the Backrooms") : null));
  }
  out.push(h("div", { class: "side-share" }, h("div", { class: "two" }, h("b", { text: "Share what I play" }), h("span", { text: "People on this server see it. Songs you hide never show." })), toggle(d.sharing.server, "Share what I play", setSharing)));
  return out;
}
function friendRow(f) {
  const t = f.track, go = f.invite ? pillButton("Join", (e) => { e.stopPropagation(); joinJam(f.invite); }, "primary") : f.listen_along ? pillButton("Listen along", (e) => { e.stopPropagation(); listenAlong(f); }) : null;
  return h("li", { class: `friend-row${f.playing ? " live" : ""}`, "data-vid": t.video_id, ...tap(() => playList([t])), "aria-label": `${f.name}: ${t.title} by ${artistsOf(t)}. Play it.`, oncontextmenu: (e) => { e.preventDefault(); openMenu(at(e), t, friendItems(f)); } },
    face(f, "side", ""), h("div", { class: "three" }, h("span", { class: "f-n" }, h("b", { text: f.name }), f.playing ? bars() : h("time", { text: since(f.at) })), h("span", { text: t.title }), h("span", { class: "f-a", text: artistsOf(t) }), go), art(t, 80, "", true));
}
function vFriends() {
  fresh();
  if (!PHONE()) { openRight("friends"); moveOn("#/discover"); return; }
  view.replaceChildren(pageHead("Friends", { back: "#/discover" }), h("div", { id: "friends-page", class: "right-b friends-page" }));
  drawFriends();
  loadFriends();
}
function drawFriends() {
  if (R.what === "friends") drawRight();
  const p = $("#friends-page");
  if (p) p.replaceChildren(...friendsPanel());
}

// ---------- shared playlists ----------
const pageLink = (path) => location.origin + path;
// A link made at localhost opens on this computer only: say so instead of handing out a dead link.
const localNote = () => isLocalHost() ? h("p", { class: "sheet-note" }, icon("warning"), "You opened Tapedeck at a local address, so these links only work on this computer. Open it at your server's network address first.") : null;
const canBackrooms = () => !!SOCIAL.friends && SOCIAL.friends.backrooms === "ok";
async function loadWithMe() {
  const asked = TOKEN, ask = SOCIAL.asking = api("/api/social/playlists");  // only the newest answer counts: an older one can come after it
  try {
    const got = await ask;
    if (TOKEN !== asked || SOCIAL.asking !== ask) return;
    SOCIAL.withMe = got.with_me || [];
  } catch { if (SOCIAL.asking === ask) SOCIAL.withMe = []; }
}
const withMeHref = (p) => (p.id ? `#/my/${p.id}` : `#/shared/${encodeURIComponent(p.code)}`);

async function openShare(pid, name) {
  const base = `/api/social/playlists/${encodeURIComponent(pid)}`;
  const asked = TOKEN;
  let s, others;
  try { [s, others] = await Promise.all([api(`${base}/share`), api("/api/social/people")]); } catch (err) { return toast(err.message, true); }
  if (TOKEN !== asked) return;
  const body = h("div", { class: "sheet-b" });
  openSheet(`Share ${name}`, body);
  const change = async (path, opts, done) => {
    try { s = await api(`${base}${path}`, opts); draw(); if (done) done(); } catch (err) { toast(err.message, true); draw(); }
  };
  const copyLink = (role, said) => change("/share", { method: "POST", body: { role } }, () => copyText(pageLink((role === "editor" ? s.invite : s.link).path), said));
  const what = [["none", "Off"], ["viewer", "Can play"], ["editor", "Can edit"]];
  function row(p) {
    const now = (s.people.find((x) => x.id === p.id) || {}).role || "none";
    const pick = (v) => {
      const invited = s.invite;  // taking editing away ends it, for the others who have it too
      change(`/people/${encodeURIComponent(p.id)}`, v === "none" ? { method: "DELETE" } : { method: "PUT", body: { role: v } }, () => { if (invited && !s.invite) toast("The old invite to edit no longer works. Copy a new one for others"); });
    };
    return personRow(p, null, choose(what, now, pick, `What ${p.name} can do`));
  }
  function draw() {
    const shared = s.link || s.invite || s.people.length || s.backrooms.url;
    const far = s.backrooms, able = far.state === "ok" && canBackrooms();
    const line = (ic, title, words, ...end) => h("div", { class: "sheet-row" }, h("span", { class: "sheet-ic" }, icon(ic)), h("div", { class: "two" }, h("b", { text: title }), h("span", { text: words })), ...end);
    body.replaceChildren(...[
      localNote(),
      line("link", "Link to play", "Anyone signed in to this server can play it and save a copy", pillButton("Copy link", () => copyLink("viewer", "Link copied"), "primary")),
      line("pencil-simple", "Invite to edit", "Add and remove songs together. Works for 7 days", pillButton("Copy invite", () => copyLink("editor", "Invite copied. It works for 7 days"))),
      line("users", "The Backrooms", able ? "For friends with a Tapedeck of their own"
        : far.state === "not_linked" ? "Connect it in the Tapedeck app on your computer to share with friends who have their own server"
          : far.state === "in_app" ? "Only the owner of this server can share through it"
            : SOCIAL.friends && SOCIAL.friends.backrooms === "unreachable" ? "It didn't answer. Try again in a moment" : "It can't take playlists yet",
      able ? pillButton("Copy link", () => (far.url ? copyText(far.url, "Backrooms link copied") : change("/share", { method: "POST", body: { to: "backrooms", friends: null } }, () => copyText(s.backrooms.url, "Backrooms link copied")))) : null),
      others.length ? h("div", { class: "sheet-part" }, h("h3", { text: "People on this server" }), h("ul", { class: "who-list" }, others.map(row))) : null,
      s.left_out ? h("p", { class: "sheet-note" }, icon("eye-slash"), `${plural(s.left_out, "song")} you hid from agents ${s.left_out === 1 ? "is" : "are"} left out for everyone else.`) : null,
      shared ? h("div", { class: "sheet-end" }, twoClickButton("Stop sharing", "Click again to stop for everyone", "pill small danger", "x", () => change("/share", { method: "DELETE" }, () => toast("No longer shared. Copies people saved stay theirs")))) : null].filter(Boolean));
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
const byLine = (p) => h("span", { class: "by" }, face(p, "small", ""), h("span", { class: "strong", text: p.name }));

// #/shared/<code>: what a link opens. #/shared alone: everything shared with you is in Your Library.
async function vShared(code) {
  if (!code) { moveOn("#/library"); return; }
  const live = fresh(), at = `/api/social/shared/${encodeURIComponent(code)}`;
  view.replaceChildren(...loadingBand());
  try {
    const d = await api(at);
    if (!live()) return;
    if (d.mine && d.playlist_id) { moveOn(`#/my/${d.playlist_id}`); return; }
    const save = () => saveCopy(`${at}/copy`), covers = [...new Set(d.tracks.map((t) => t.cover).filter(Boolean))];
    const keep = async () => {
      try { const j = await api(`${at}/join`, { method: "POST" }); await loadPlaylists(); location.hash = `#/my/${j.playlist_id}`; } catch (err) { toast(err.message, true); }
    };
    view.replaceChildren(...band({ kind: d.role === "editor" ? "You're invited to edit" : "Shared playlist", title: d.name, picture: covers.length >= 4 ? mosaic(covers, 600) : art({ cover: covers[0] }, 600), tracks: d.tracks,
      meta: [byLine(d.by), ` · ${songsAndTime(d.tracks)}`],
      controls: [d.joined ? h("a", { class: "pill", href: `#/my/${d.playlist_id}` }, "Open in Your Library") : d.source === "server" ? h("button", { type: "button", class: "pill primary", onclick: keep }, d.role === "editor" ? "Join and edit" : "Add to Your Library") : null,
        h("button", { type: "button", class: "pill", onclick: save }, "Save a copy")] }), songs(d.tracks, { from: d.name }));
  } catch (err) { if (live()) view.replaceChildren(backButton("#/discover"), err.status === 404 ? empty("link", "This link doesn't work any more", err.message) : failed(err, () => vShared(code))); }
}
const copyJoined = (d) => saveCopy(`/api/social/playlists/${encodeURIComponent(d.id)}/copy`);
async function leavePlaylist(d) {
  try {
    await api(`/api/social/playlists/${encodeURIComponent(d.id)}/membership`, { method: "DELETE" });
    SOCIAL.withMe = SOCIAL.withMe.filter((p) => p.id !== d.id);
    await loadPlaylists();
    location.hash = PHONE() ? "#/library" : "#/discover";
    toast(`${d.name} is out of your library`);
  } catch (err) { toast(err.message, true); }
}

// ---------- jams ----------
const JAM_OVER = { host_left: "The host ended the jam", host_lost: "The jam ended: the host lost connection", removed: "The host removed you from the jam", lost: "You're no longer in the jam" };
const jamDo = async (p) => { try { await p; } catch (err) { toast(err.message, true); return false; } };  // false: it did not happen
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
  newChoice();
  if (P.fetching) { P.fetchSeq += 1; P.fetching = P.playWhenFetched = false; }
  jam.enter(state);
}
async function startJam() {
  if (books.on) return toast("Jams play music. Play a song first", true);
  const asked = TOKEN;
  try {
    const at = Math.max(0, P.i), from = Math.max(0, at - 5), queue = P.queue.slice(from, from + 200).filter((t) => t.video_id);  // a book it follows stays out
    const made = await api("/api/jams", { method: "POST", body: { queue, index: queue.indexOf(current()), position_ms: Math.round((audio.currentTime || 0) * 1000), paused: audio.paused } });
    if (TOKEN !== asked) return;
    enterJam(made);
    if (made.left_out) toast(`${plural(made.left_out, "song")} you hid from agents stayed out of the jam`);
    openJamSheet();
  } catch (err) { toast(err.message, true); }
}
// What is known of that jam can be half a minute old: ask where it is now, or this player starts that far behind.
async function listenHere(id) {
  const asked = TOKEN;
  try {
    const now = await api(`/api/jams/${encodeURIComponent(id)}`);
    if (TOKEN !== asked) return;
    if (now.state !== "ended") return enterJam(now);
    SOCIAL.elsewhere = null;
    jamOver(now.reason);
  } catch (err) { if (TOKEN === asked) toast(err.message, true); }
}
async function joinJam(code) {
  const asked = TOKEN;
  try {
    const state = await api("/api/jams/join", { method: "POST", body: { code } });
    if (TOKEN !== asked) return;
    SOCIAL.invites = SOCIAL.invites.filter((i) => i.code !== code);
    if (location.hash.startsWith("#/jam/")) moveOn("#/discover");
    enterJam(state);
    toast(`You joined ${state.name}`);
    if (!PHONE()) openRight("queue");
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
// Everything on screen that says something about the jam: the Friends button and panel, the queue, and a strip over the
// player when there is something to answer. (A phone keeps the strip up while a jam runs: it has no Friends button.)
function jamChanged() {
  const s = jam.state, away = !s && SOCIAL.elsewhere, invite = !s && !away && SOCIAL.invites.find((i) => !SOCIAL.turnedDown.has(i.code)), behind = s && jam.held && !s.paused;
  document.body.classList.toggle("jamming", !!s);
  const bar = $("#jam-bar");
  bar.hidden = !s && !away && !invite;
  bar.classList.toggle("calm", !!s && !behind && !s.host_away);
  if (s) {
    bar.replaceChildren(ficon("broadcast"), h("span", { text: behind ? "Paused on this device" : s.host_away ? "The host lost connection" : s.name }), faces(s.people, 3),
      behind ? pillButton("Catch up", () => jam.toggle(), "primary") : pillButton("Open", openJamSheet));
  } else if (away) {
    bar.replaceChildren(ficon("broadcast"), h("span", { text: `${away.name}, on your other device` }), pillButton("Listen here", () => listenHere(away.id), "primary"));
  } else if (invite) {
    bar.replaceChildren(face(invite.host, "small", ""), h("span", { text: `${invite.host.name} invited you to a jam` }), pillButton("Join", () => joinJam(invite.code), "primary"),
      h("button", { type: "button", class: "ico small", title: "Not now", "aria-label": "Not now", onclick: () => { SOCIAL.turnedDown.add(invite.code); jamChanged(); } }, icon("x")));
  }
  markRight();
  renderQueue();
  drawFriends();
  if (fsOpen()) showFsSong();
  if (SOCIAL.drawSheet) SOCIAL.drawSheet();
}
// Top of the queue while a jam runs: whose it is, who is in it, the way out.
function jamLine() {
  const s = jam.state;
  return s && h("div", { class: "jam-line" }, h("div", { class: "two" }, h("b", { text: s.name }), faces(s.people)), pillButton("Invite", openJamSheet), pillButton(s.role === "host" ? "End" : "Leave", leaveJam, "danger"));
}
function jamCard() {
  const s = jam.state, host = s.role === "host";
  const line = s.host_away ? "The host lost connection. The music goes on." : s.can_control ? "Everyone hears the same song at once." : "The host picks what plays. You can add songs.";
  return h("div", { class: "side-card jam" }, h("div", { class: "jam-n" }, ficon("broadcast"), h("b", { text: s.name })), h("p", { text: line }), h("ul", { class: "who-list" }, jamPeople()),
    h("div", { class: "side-acts" }, pillButton("Invite", openJamSheet, "primary"), pillButton(host ? "End" : "Leave", leaveJam, "danger")));
}
const jamPeople = () => { const s = jam.state, host = s.role === "host"; return s.people.map((p) => personRow({ ...p, name: p.id === s.me ? `${p.name} (you)` : p.name }, p.role === "host" ? "Host" : p.connected ? "Listening" : "Reconnecting…", host && p.id !== s.me ? pillButton("Remove", () => jamDo(jam.act("kick", { person: p.id })), "ghost") : null)); };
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
    body.replaceChildren(...[s.source === "server" ? localNote() : null,
      h("div", { class: "jam-invite" }, s.source === "server" ? qr : null, h("div", {}, h("p", { class: "muted", text: s.source === "server" ? "Anyone signed in to this server can join. Scan the code or send the link." : "This jam came through the Backrooms." }),
        pillButton("Copy link", () => copyText(link, "Link copied"), "primary"),
        host && s.source === "server" && canBackrooms() ? pillButton("Copy Backrooms link", async () => {
          try { const url = s.invite.url || (await invite({ to: "backrooms" })).invite.url; copyText(url, "Backrooms link copied. Paste it in any chat"); } catch (err) { toast(err.message, true); }
        }) : null)),
      h("div", { class: "sheet-part" }, h("h3", { text: plural(s.people.length, "person", "people") }), h("ul", { class: "who-list" }, jamPeople(),
        ask.map((p) => { const b = pillButton("Invite", () => {
          asked.add(p.id); invite({ people: [p.id] }).then(SOCIAL.drawSheet).catch((err) => { asked.delete(p.id); toast(err.message, true); SOCIAL.drawSheet(); });
        }); b.disabled = asked.has(p.id); return personRow(p, asked.has(p.id) ? "Invited" : null, b); }))),
      host ? h("div", { class: "sheet-row" }, h("div", { class: "two" }, h("b", { text: "Guests can change what plays" })), toggle(s.guest_control, "Guests can change what plays", (on) => jamDo(jam.act("guest_control", { on })))) : s.can_control ? null : h("p", { class: "muted", text: "Only the host changes what's playing. You can add songs." }),
      h("div", { class: "sheet-end" }, pillButton(host ? "End the jam for everyone" : "Leave the jam", leaveJam, "danger"))].filter(Boolean));
  };
  SOCIAL.drawSheet();
}
// #/jam/<code>: the click on Join is also what lets the browser start the sound.
function vJam(code) {
  fresh();
  const known = SOCIAL.invites.find((i) => i.code === code);
  if (jam.on && jam.state.invite.code === code) { moveOn("#/discover"); return; }
  view.replaceChildren(empty("users-three", known ? `Join ${known.name}?` : "Join this jam?", "One queue for everyone, and everyone hears the same second of the same song.", h("button", { type: "button", class: "pill primary", onclick: () => joinJam(code) }, "Join")));
}

// ---------- once a session ----------
async function loadJams(first = false) {
  const asked = TOKEN, news = () => JSON.stringify([SOCIAL.invites, SOCIAL.elsewhere && [SOCIAL.elsewhere.id, SOCIAL.elsewhere.name]]);  // not the jam's clock
  try {
    const got = await api("/api/jams");
    if (TOKEN !== asked) return;
    const was = news();
    SOCIAL.invites = got.invites || [];
    // Back after a reload: straight in. With something else on, or on its way (a link was opened), or a jam begun on another device: ask first.
    if (!jam.on) { if (got.jam && first && P.i < 0 && !handoff.on) enterJam(got.jam); else SOCIAL.elsewhere = got.jam; }
    if (first || news() !== was) jamChanged();  // asked every 10 s: with nothing new, the page is left alone
  } catch { /* an older server: no jams */ }
}
function startSocial() {
  stopSocial();
  loadJams(true);
  loadFriends();
  loadBackrooms().catch(() => {});  // an older server, or an account that can't have a link: no Backrooms buttons
  let last = Date.now();
  SOCIAL.timer = setInterval(() => {
    if (document.visibilityState !== "visible" || !TOKEN) return;
    if (!jam.on) loadJams();
    if (Date.now() - last < FRIENDS_EVERY - 1000) return;
    last = Date.now();
    if (["discover", "friends"].includes(routeName()) || R.what === "friends") loadFriends();
  }, INVITES_EVERY);
}
function stopSocial() {
  clearInterval(SOCIAL.timer);
  jam.stop();
  Object.assign(SOCIAL, { link: null, friends: null, drawn: "", withMe: [], invites: [], elsewhere: null });
  SOCIAL.turnedDown.clear();
  closeSheet();
  jamChanged();
}
