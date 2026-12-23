// Who you are on this server (Profile) and running it for other people (Admin). Loaded before app.js; the functions
// here use its helpers (api, view, toast, box, setRow…) when they are called.
"use strict";

let ME = null;  // GET /api/whoami for this session: role, display_name, avatar
const isAdmin = () => !!ME && (!ME.role || ME.role === "owner" || ME.role === "admin");  // no role: a server from before the admin pages, where only its owner signs in here

async function loadMe() {
  const asked = TOKEN;
  if (!ME) drawMe();
  try {
    const me = await api("/api/whoami");
    if (TOKEN !== asked) return;
    if (me.scope !== "owner") return signOut();  // an agent token has no place in the web app
    ME = me;
    drawMe();
    if (me.may && Object.values(me.may).includes(false)) route();  // drawn before it was known what they may do
  } catch { /* the server is away: asked again once it answers */ }
}
// The account button, in the top bar and at the head of the phone's pages.
function drawMe() {
  document.querySelectorAll(".me").forEach((b) => b.replaceChildren(accountFace()));
}
const accountFace = () => (ME ? face(ME, "", "") : icon("user"));

// A person's picture, or the first letter of their name on the accent colour. People come from the account pages
// (display_name) and from the social ones (name). `avatar` already carries ?v=, so the token goes in with &.
function face(p, cls = "", title = null) {
  const name = (p && (p.display_name || p.name)) || "?", attrs = { class: `face ${cls}`, title: title == null ? name : title || null };
  const letter = h("span", { ...attrs, "aria-hidden": title ? null : "true", text: ([...name.trim()][0] || "?").toUpperCase() });
  if (!p || !p.avatar || !p.avatar.startsWith("/")) return letter;  // only this server's own pictures get the token
  const img = h("img", { ...attrs, alt: "", src: `${p.avatar}${p.avatar.includes("?") ? "&" : "?"}t=${encodeURIComponent(TOKEN)}` });
  img.addEventListener("error", () => img.replaceWith(letter));
  return img;
}

const count = (x) => (x == null ? "–" : Number(x).toLocaleString());
function bytes(n) {
  if (n == null) return "–";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let k = 0;
  while (n >= 1000 && k < units.length - 1) { n /= 1000; k++; }
  return `${n >= 100 || k < 2 ? Math.round(n) : n.toFixed(1)} ${units[k]}`;
}
const dayName = (ts) => new Date(ts * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
function ago(ts) {
  if (!ts) return "never";
  const s = Math.max(0, Date.now() / 1000 - ts);
  if (s < 90) return "just now";
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} hr ago`;
  if (s < 2 * 86400) return "yesterday";
  if (s < 7 * 86400) return `${Math.floor(s / 86400)} days ago`;
  return dayName(ts);
}
function span(s) {  // an uptime: "3 d 4 h", "12 min"
  const d = Math.floor(s / 86400), hr = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60);
  return d ? `${d} d ${hr} hr` : hr ? `${hr} hr ${m} min` : m ? `${m} min` : "less than a minute";
}
const ROLE = { owner: "Owner", admin: "Admin", person: "Person" };
const labelled = (label, input) => h("label", { class: "labelled" }, h("span", { text: label }), input);
// A button that runs `fn` once at a time and says what went wrong.
function act(ic, label, fn, cls = "") {
  const b = pillButton(label, async () => {
    b.disabled = true;
    try { await fn(); } catch (err) { toast(plainError(err), true); } finally { b.disabled = false; }
  }, cls, ic);
  return b;
}
const sending = (fn) => async (e) => {
  e.preventDefault();
  const b = e.target.querySelector("[type=submit]");
  b.disabled = true;
  try { await fn(); } catch (err) { toast(plainError(err), true); } finally { b.disabled = false; }
};

// ---------- profile ----------
// Your picture and name in the band every page has, your Wrapped as story cards (wrapped.js, loaded here the first time),
// then the artists and songs you play most, your playlists, and what you played last.
let wrappedLib = null;
function loadWrapped() {
  wrappedLib = wrappedLib || new Promise((resolve, reject) => document.head.append(h("script", { src: "wrapped.js", onload: resolve, onerror: () => { wrappedLib = null; reject(new Error("Could not load your Wrapped")); } })));
  return wrappedLib;
}
const PROFILE = { period: "", years: [], lists: 0 };  // lists: how many playlists you have; the page shows the last ones
// The month menu: this month, then this year's earlier months, newest first ([label, "2026-12"]).
function recapMonths(now = new Date()) {
  const y = now.getFullYear(), m = now.getMonth() + 1;
  return Array.from({ length: m }, (_, k) => m - k).map((mm) =>
    [mm === m ? "This month" : new Date(y, mm - 1, 1).toLocaleDateString(undefined, { month: "long" }), `${y}-${String(mm).padStart(2, "0")}`]);
}
async function vProfile(toWrapped = false) {
  await showing("profile", "/api/profile", (p) => { drawProfile(p); if (toWrapped) { const w = $("#wrapped"); if (w) w.scrollIntoView(); toWrapped = false; } }, loadingBand(), () => vProfile(toWrapped));
}
function drawProfile(p) {
  const file = h("input", { id: "avatar-file", type: "file", accept: "image/jpeg,image/png,image/webp", hidden: true });
  const again = async () => { SWR.delete("profile"); await loadMe(); if (routeName() === "profile" || routeName() === "recap") vProfile(); };
  const pick = h("button", { type: "button", class: "avatar-pick", "aria-label": p.avatar ? "Change photo" : "Add photo", onclick: () => file.click() }, face(p, "huge", ""), h("span", { class: "avatar-over" }, icon("camera"), h("b", { text: p.avatar ? "Change photo" : "Add photo" })));
  file.addEventListener("change", async () => {
    if (!file.files[0]) return;
    pick.disabled = true;
    pick.classList.add("busy");
    try { await sendAvatar(file.files[0]); toast("Your photo is updated"); await again(); }
    catch (err) { toast(plainError(err), true); }
    finally { pick.disabled = false; pick.classList.remove("busy"); file.value = ""; }
  });
  PROFILE.lists = p.playlist_count - GONE.size;
  const s = p.stats, lists = p.playlists.filter((l) => !GONE.has(l.id)), facts = [s.downloads ? `${plural(s.downloads, "song")} downloaded` : null, s.streak_days > 1 ? `${s.streak_days} days in a row` : null];
  const items = () => [["camera", p.avatar ? "Change photo" : "Add photo", () => file.click()], ["pencil-simple", "Edit name", () => editTitle(view.querySelector(".band h1"), p.display_name, "Display name", async (v) => { await api("/api/profile", { method: "PUT", body: { display_name: v } }); toast("Name saved"); await again(); })],
    ...(p.avatar ? [["trash", "Remove photo", async () => { try { await api("/api/profile/avatar", { method: "DELETE" }); await again(); } catch (err) { toast(plainError(err), true); } }]] : []), "hr", ["gear", "Settings", () => { location.hash = "#/settings"; }], ["clock-counter-clockwise", "Listening history", () => { location.hash = "#/library/history"; }]];
  const wrapped = h("section", { id: "wrapped", class: "wrapped" }), tops = h("div", {});
  view.replaceChildren(...band({ kind: ["Profile", p.role !== "person" ? ROLE[p.role] : null].filter(Boolean).join(" · "), title: p.display_name, picture: pick, tint: "#1d5c48", cls: "person", meta: [h("span", { id: "own-count", text: plural(PROFILE.lists, "playlist") }), ...facts.filter(Boolean).map((x) => ` · ${x}`)], controls: [moreButton(p.display_name, (a) => showMenu(a, items()))] }), file, wrapped, tops,
    ...(lists.length ? [h("section", { class: "shelf" }, sectionHead("Your playlists"), carousel(lists.map((l) => card({ id: l.id, title: l.name }, [], l.name, { picture: mosaic(l.covers, 320), sub: plural(l.count, "song"), go: `#/my/${l.id}`, play: () => playUrl(`/api/my/playlists/${encodeURIComponent(l.id)}`, l.name), plays: () => !!current() && P.from === l.name, menu: (a) => openListMenu(a, l.id) }))))] : []),
    ...(p.recent && p.recent.length ? [h("section", { class: "listed" }, sectionHead("Recently played", "", h("a", { class: "more-link", href: "#/library/history" }, "Show all")), songs(p.recent.map((x) => x.track || x), { alone: true, from: "Recently played", head: false, end: (t, i) => h("span", { class: "time", text: ago(p.recent[i].ts) }) }))] : []));
  drawWrapped(wrapped, tops, PROFILE.period || recapMonths()[0][1]);
  const img = pick.querySelector("img");
  if (img) hueOf(img, p.avatar, (rgb) => { if (rgb) view.querySelectorAll(".band, .stick").forEach((el) => el.style.setProperty("--hue", css(rgb))); });
}
// A playlist deleted while Profile is open: its card goes, and the number at the top follows.
function takeOffProfile(id) {
  const count = $("#own-count");
  if (count) count.textContent = plural(--PROFILE.lists, "playlist");
  const el = [...view.querySelectorAll(".card")].find((x) => x.track && x.track.id === id);
  if (!el) return;
  const row = el.parentNode;
  el.remove();
  if (!row.childElementCount) row.closest(".shelf").remove();
}
// Wrapped for one period: This week · This month ▾ · This year ▾ (a year menu only when there is more than one).
async function drawWrapped(host, tops, period) {
  PROFILE.period = period;
  const months = recapMonths(), thisYear = String(new Date().getFullYear()), month = months.find(([, v]) => v === period), year = /^\d{4}$/.test(period);
  const pick = (v) => drawWrapped(host, tops, v), check = (opts) => opts.map(([label, v]) => [v === period ? "check" : "calendar-blank", label, () => pick(v)]);
  const chipFor = (label, on, fn, more = false) => h("button", { type: "button", class: `pill small ${on ? "" : "ghost"}`, "aria-pressed": String(on), ...(more ? { "data-menu": true, "aria-haspopup": "menu" } : {}), onclick: (e) => { e.stopPropagation(); fn(e.currentTarget); } }, label, more ? icon("caret-down") : null);
  const years = PROFILE.years.map((y) => [String(y) === thisYear ? "This year" : String(y), String(y)]);
  const head = sectionHead("Your Wrapped", "", h("div", { class: "periods" }, chipFor("This week", period === "week", () => pick("week")), chipFor(month ? month[0] : "This month", !!month, (b) => showMenu(b, check(months)), true),
    years.length > 1 ? chipFor(year && period !== thisYear ? period : "This year", year, (b) => showMenu(b, check(years)), true) : chipFor("This year", year, () => pick(thisYear))));
  if (!host.childElementCount) host.replaceChildren(head, h("div", { class: "stories-wait skeleton" }, bone("story"), bone("story"), bone("story"))); else host.firstElementChild.replaceWith(head);
  const live = () => host.isConnected && PROFILE.period === period;
  try {
    const [r] = await Promise.all([api(`/api/recap?period=${period}&tz=${new Date().getTimezoneOffset()}`), loadWrapped()]);
    if (!live()) return;
    if (Array.isArray(r.years) && String(r.years) !== String(PROFILE.years)) { PROFILE.years = r.years; if (r.years.length > 1) return drawWrapped(host, tops, period); }
    const word = period === "week" ? "week" : year ? "year" : "month";
    host.replaceChildren(head, r.plays ? storyRow(r) : h("p", { class: "muted", text: `Play a few songs and your ${word} fills in here.` }));
    // A song only Spotify's history knows has no YouTube Music id: nothing to play.
    const list = r.top_songs.map((t) => ({ ...t, kind: "song", artists: t.artist ? t.artist.split(", ") : [] }));
    tops.replaceChildren(...[
      r.top_artists.length ? h("section", { class: "shelf" }, sectionHead("Top artists", r.label), carousel(r.top_artists.map((a) => card({ kind: "artist", title: a.name, artist_id: a.artist_id || artistId(a.name), cover: a.cover }, [], "", { sub: plural(a.plays, "play") })))) : null,
      list.length ? h("section", { class: "listed" }, sectionHead("Top songs", r.label), songs(list, { from: `Top songs, ${r.label}`, album: false, head: false, end: (t) => h("span", { class: "time", text: plural(t.plays, "play") }) })) : null].filter(Boolean));
  } catch (err) { if (live()) host.replaceChildren(head, h("p", { class: "muted", text: plainError(err) }), pillButton("Try again", () => pick(period))); }
}
const artistId = (name) => (LIB.artists.find((a) => a.title === name) || {}).artist_id || null;
async function sendAvatar(file) {
  const res = await fetch("/api/profile/avatar", { method: "PUT", body: file, headers: { Authorization: `Bearer ${TOKEN}` } });
  if (res.status === 401) { signOut(); throw new Error("Signed out. Sign in again."); }
  const d = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(d.error || `HTTP ${res.status}`);
}


// ---------- admin ----------
// Laid out like the Mac app's: how the server is doing and who is listening, then users, activity and downloads.
const ADMIN_PAGES = [["", "Dashboard"], ["users", "Users"], ["activity", "Activity"], ["downloads", "Downloads"], ["settings", "Settings"]];
let adminTimer = null;

function vAdmin(tab = "", sub = "") {
  if (tab === "users" && sub) return vAdminUser(sub);
  ({ users: vAdminUsers, activity: vAdminActivity, downloads: vAdminDownloads, library: vAdminDownloads, settings: vAdminSettings }[tab] || vAdminHome)();
}
// One admin page: the tabs, then whatever `draw` makes of what `load` gets, again every `every` ms while it shows.
// `old`: what a server too old for this page is told to do; it then shows what every version has.
function adminPage(on, load, draw, { every = 0, hold = () => false, old = "Update it to see and manage people." } = {}) {
  clearTimeout(adminTimer);
  const live = fresh();
  const body = h("div", { class: "adm" }, boneRows(6));
  const nav = tabs(ADMIN_PAGES.map(([id, label]) => [id, label, `#/admin${id ? `/${id}` : ""}`]), on, null, { key: "admin", label: "Admin pages" });
  nav.classList.add("adm-tabs");
  view.replaceChildren(pageHead((ME && ME.server_name) || "Manage server"), nav, body);
  let drawn = false;
  // A redraw on the clock waits while someone is on a control by keyboard or halfway through a two-click delete.
  // `hold`: the page itself says when it must not be redrawn any more.
  const inUse = () => hold() || body.querySelector("[data-armed], :focus-visible");
  const refresh = async (onTimer = false) => {
    clearTimeout(adminTimer);
    if (!drawn || onTimer !== true || !(document.hidden || inUse())) {
      try {
        const got = await load();
        if (!live()) return;
        if (onTimer !== true || !drawn || !inUse()) body.replaceChildren(...[draw(got, refresh)].flat().filter(Boolean));
        drawn = true;
      } catch (err) {
        if (!live()) return;
        if (err.status === 404 && old && isAdmin()) {
          const rows = await oldServer(old);
          if (!live()) return;
          if (on !== "settings") nav.remove();
          body.replaceChildren(rows);
          return;
        }
        if (!isAdmin()) nav.remove();  // not an admin, or not any more: only the reason stays
        if (!drawn) { body.replaceChildren(failed(err, refresh)); return; }
      }
    }
    if (every && live() && !hold()) adminTimer = setTimeout(() => live() && refresh(true), every);
  };
  return refresh();
}
const stat = (name, value, line) => h("div", { class: "stat" }, h("span", { text: name }), h("b", { text: value }), h("span", { text: line }));

// What is wrong, most urgent first; empty when all is well.
function serverProblems(o) {
  const s = o.storage, disk = s.library_disk;
  return [
    s.library_path && !disk ? "The music folder can't be reached." : null,
    o.youtube.reachable === false ? "YouTube is refusing audio, so songs that aren't downloaded won't play." : null,
    o.navidrome.configured && o.navidrome.reachable === false ? `${o.navidrome.error || "Navidrome did not answer"}. New downloads won't show up there.`.replace("..", ".") : null,
    disk && disk.free / disk.total < 0.05 ? `The music disk is almost full: ${bytes(disk.free)} left.` : null,
    s.missing ? `${plural(s.missing, "downloaded song")} can't be found in the music folder.` : null,
  ].filter(Boolean);
}
function vAdminHome() {
  return adminPage("", () => api("/api/admin/overview"), (o, refresh) => {
    const c = o.counts, s = o.storage, here = new Set(o.now_playing.map((n) => n.user.account)).size, bad = serverProblems(o);
    const recent = h("section", { class: "sect" }, sectionHead("Recent activity", "", h("a", { class: "more-link", href: "#/admin/activity" }, "Show all")), activityList(o.activity.slice(0, 10)));
    return [...bad.map((words) => h("p", { class: "banner", role: "status" }, icon("warning"), words)),
      h("div", { class: "stats" }, stat("People", count(c.users), here ? `${here} listening now` : "Nobody is listening"), stat("Plays this week", count(c.plays_week), `${count(c.plays_day)} today`),
        stat("Songs downloaded", count(c.songs), `${plural(c.albums, "album")}, ${plural(c.artists, "artist")}`), stat("Music on disk", s.library_bytes == null ? "–" : bytes(s.library_bytes), s.library_disk ? `${bytes(s.library_disk.free)} free` : s.measuring ? "Measuring…" : "The music folder can't be read")),
      columns([sect("Listening now", "", listeningNow(o.now_playing)), recent], [serverBox(o, refresh)])];
  }, { every: 10000 });
}
function serverBox(o, refresh) {
  const n = o.navidrome, y = o.youtube, s = o.storage;
  const disk = (name, d) => (d ? setRow("hard-drives", name, `${bytes(d.total - d.free)} used of ${bytes(d.total)}`, meter(1 - d.free / d.total, d.free / d.total < 0.05)) : null);
  const nav = !n.configured ? chip("Not set up") : n.reachable == null ? chip("Checking") : n.reachable ? chip(n.scanning ? "Scanning" : "Connected", "ok", "check") : chip("No answer", "bad", "warning");
  return sect("Server", "", box(...[
    setRow("hard-drives", "Tapedeck", `${o.server.system} · up ${span(o.server.uptime)}`, h("span", { class: "set-v", text: o.server.version })),
    setRow("radio", "YouTube audio", o.server.yt_dlp ? `yt-dlp ${o.server.yt_dlp}` : "", y.reachable == null ? chip("Not tried yet") : chip(y.reachable ? "Reachable" : "Refusing", y.reachable ? "ok" : "bad", y.reachable ? "check" : "warning"), act("", "Check", async () => {
      const r = await api("/api/check-stream", { method: "POST" });
      toast(r.youtube ? "YouTube audio is reachable" : `Blocked: ${r.detail}`, !r.youtube);
      refresh();
    })),
    setRow("vinyl-record", "Navidrome", !n.configured ? "Optional: plays your files in other apps" : n.reachable ? [`${count(n.songs)} songs`, n.version && `version ${n.version}`].filter(Boolean).join(" · ") : n.error || "", nav),
    disk(s.same_disk ? "Disk" : "Music disk", s.library_disk), s.same_disk ? null : disk("Database disk", s.data_disk),
    setRow("folder-open", "Music folder", s.missing ? `${plural(s.missing, "downloaded song")} no longer on disk` : s.library_path || "Look for new files and measure the folder again", scanButton(refresh, s.measuring)),
  ].filter(Boolean)));
}
const scanButton = (refresh, busy) => { const b = act("", busy ? "Scanning…" : "Scan now", async () => {
  const r = await api("/api/admin/library/scan", { method: "POST" });
  toast({ started: "Navidrome is scanning. Measuring the music folder…", failed: "Navidrome refused the scan. Measuring the music folder…" }[r.navidrome]
    || "Measuring the music folder…", r.navidrome === "failed");
  refresh();
}); b.disabled = !!busy; return b; };
function listeningNow(list) {
  if (!list.length) return h("p", { class: "muted", text: "Songs show here while someone plays them." });
  return box(...list.map((n) => h("div", { class: "set hearing" }, face(n.user, "mid", ""), h("div", { class: "set-t" }, h("b", { text: n.user.display_name }), h("span", { text: n.device })), n.track ? art(n.track, 80) : h("span", { class: "art blank" }, icon("lock-key")),
    h("div", { class: "set-t" }, h("b", { text: n.track ? n.track.title || "A song" : n.user.history_encrypted ? "Listening privately" : "Private" }), h("span", { text: n.track ? artistsOf(n.track) : n.user.history_encrypted ? "Their history is encrypted" : "The owner keeps this song private" })), bars())));
}

const WHAT = {
  play: "play",
  download: "download-simple",
  download_failed: "warning",
  sign_in: "sign-in",
  sign_in_failed: "warning",
  sign_in_blocked: "warning",
  display_name: "pencil-simple",
  created: "user-plus",
  renamed: "pencil-simple",
  role: "user-switch",
  disabled: "prohibit",
  enabled: "check-circle",
  password: "key",
  picture: "camera",
  signed_out: "sign-out",
  deleted: "user-minus",
  scan: "folder-open",
};
function activityList(entries) {
  if (!entries.length) return h("p", { class: "muted", text: "Nothing has happened yet." });
  return h("ul", { class: "log" }, entries.map((e) => h("li", { class: /_(failed|blocked)$/.test(e.what) ? "bad" : null }, icon(WHAT[e.what] || "pulse"), h("span", { text: e.text }), h("time", { title: new Date(e.at * 1000).toLocaleString(), text: ago(e.at) }))));
}

// Users: the list opens a page per user.
let addingUser = false;
function vAdminUsers() {
  return adminPage("users", () => api("/api/admin/users"), ({ users }) => {
    const form = addingUser ? newUserForm() : null;
    addingUser = false;
    if (form) setTimeout(() => form.querySelector("input").focus());
    const cell = (text, cls = "") => h("span", { class: `u-c ${cls}`, text });
    return [form || h("div", { class: "adm-add" }, h("span", { class: "muted", text: `${plural(users.length, "person", "people")} on this server` }), h("button", { type: "button", class: "pill primary", onclick: () => { addingUser = true; vAdminUsers(); } }, icon("plus"), "Add a person")),
      h("div", { class: "users" }, h("div", { class: "u-h", "aria-hidden": "true" }, cell("Name"), cell("Role"), cell("Last seen"), cell("This week", "wide"), cell("Devices", "wide")),
        users.map((u) => h("a", { class: `u-row${u.disabled ? " off" : ""}`, href: userLink(u) }, h("span", { class: "u-who" }, face(u, "mid", ""), h("span", { class: "two" }, h("b", { text: u.display_name + (u.you ? " (you)" : "") }), h("span", { text: u.username ? `@${u.username}` : "No sign-in yet" }))),
          h("span", { class: "u-c" }, u.disabled ? chip("Turned off", "warn") : chip(ROLE[u.role], u.role === "person" ? "" : "ok")), cell(u.last_seen ? ago(u.last_seen) : "Not yet"), cell(u.history_encrypted ? "Private" : plural(u.plays_week ?? u.plays, "play"), "wide"), cell(count(u.sessions), "wide"))))];
  });
}
const userLink = (u) => `#/admin/users/${encodeURIComponent(u.account)}`;
const nameInput = (value = "") => h("input", { type: "text", class: "field", value, required: true, maxlength: 32, autocapitalize: "none", autocomplete: "off", spellcheck: "false" });
const passwordInput = () => h("input", { type: "password", class: "field", required: true, minlength: 6, autocomplete: "new-password" });
function newUserForm() {
  const user = nameInput(), pw = passwordInput(), name = h("input", { type: "text", class: "field", maxlength: 40, placeholder: "Same as username", autocomplete: "off" });
  let admin = false;
  return h("form", { class: "box pad", onsubmit: sending(async () => {
    const u = await api("/api/admin/users", { method: "POST", body: { username: user.value, password: pw.value, ...(name.value.trim() ? { display_name: name.value } : {}), ...(ME && ME.role === "owner" ? { role: admin ? "admin" : "person" } : {}) } });
    toast(`${u.display_name} can sign in now`);
    location.hash = userLink(u);
  }) }, h("h2", { text: "Add a person" }), h("p", { class: "muted", text: "They sign in with this username and password on the web, the Mac app or their phone, and get their own library page, history and playlists." }),
  h("div", { class: "form-3" }, labelled("Username", user), labelled("Password", pw), labelled("Display name", name)),
  h("div", { class: "form-end" }, ME && ME.role === "owner" ? h("span", { class: "with-sw" }, toggle(false, "Can manage this server", (on) => { admin = on; }), h("span", { text: "Can manage this server" })) : null, h("span", { class: "gap" }),
    h("button", { type: "button", class: "pill ghost", onclick: () => vAdminUsers() }, "Cancel"), h("button", { type: "submit", class: "pill primary" }, "Create user")));
}
function vAdminUser(account) {
  const path = `/api/admin/users/${encodeURIComponent(account)}`;
  return adminPage("users", async () => {
    const u = await api(path);
    return { u, sessions: u.can.sessions ? (await api(`${path}/sessions`)).sessions : null };
  }, ({ u, sessions }, refresh) => {
    const can = u.can, change = async (body, said) => { await api(path, { method: "PATCH", body }); toast(said); if (u.you) loadMe(); await refresh(); };
    const user = nameInput(u.username || ""), name = h("input", { type: "text", class: "field", value: u.display_name, required: true, maxlength: 40, autocomplete: "off" }), pw = passwordInput();
    const save = () => {
      const body = { ...(u.username && user.value !== u.username ? { username: user.value } : {}), ...(name.value !== u.display_name ? { display_name: name.value } : {}) };
      return Object.keys(body).length ? change(body, "Saved") : toast("Nothing to save");
    };
    const facts = [u.username ? `@${u.username}` : "No sign-in yet", u.created ? `joined ${dayName(u.created)}` : null, u.last_seen ? `seen ${ago(u.last_seen)}` : "not seen yet", ...(u.history_encrypted ? ["listens privately"] : [plural(u.plays, "play"), plural(u.minutes, "minute")]), plural(u.playlists, "playlist"), plural(u.downloads, "download")];
    const access = [
      can.role ? setRow("gauge", "Can manage this server", "An admin sees these pages and manages people, but not you or other admins", toggle(u.role === "admin", "Can manage this server", (on) => change({ role: on ? "admin" : "person" }, "Saved").catch((err) => { toast(plainError(err), true); return false; }))) : null,
      can.disable ? setRow("prohibit", u.disabled ? "This account is turned off" : "Access", u.disabled ? "They can't sign in. Everything they have is still here" : "Turning it off signs them out everywhere. Nothing is deleted",
        u.disabled ? act("", "Turn account on", () => change({ disabled: false }, `${u.display_name} can sign in again`)) : act("", "Turn account off", () => change({ disabled: true }, `${u.display_name} is signed out and can't sign in`))) : null,
      u.avatar && can.edit ? setRow("camera", "Picture", "", act("", "Remove picture", async () => { await api(`${path}/avatar`, { method: "DELETE" }); if (u.you) loadMe(); await refresh(); })) : null,
      can.delete ? setRow("trash", "Delete account", "Their login, history, likes and playlists go for good. Downloaded music stays in the library", twoClickButton(`Delete ${u.display_name}`, "Delete for good", "pill small danger", "trash", async () => {
        try { await api(path, { method: "DELETE" }); toast(`${u.display_name} was deleted`); location.hash = "#/admin/users"; } catch (err) { toast(plainError(err), true); }
      })) : null].filter(Boolean);
    return [
      h("a", { class: "adm-back", href: "#/admin/users" }, icon("caret-left"), "Users"),
      h("div", { class: "adm-hero" }, face(u, "big", ""), h("div", {}, h("h2", {}, u.display_name, " ", u.disabled ? chip("Turned off", "warn") : chip(ROLE[u.role], u.role === "person" ? "" : "ok")), h("p", { class: "muted", text: facts.filter(Boolean).join(" · ") }))),
      columns([
        can.edit ? sect("Account", "", h("form", { class: "box pad", onsubmit: sending(save) }, h("div", { class: "form-2" }, u.username ? labelled("Username", user) : null, labelled("Display name", name)), h("div", { class: "form-end" }, h("span", { class: "gap" }), h("button", { type: "submit", class: "pill primary" }, "Save")))) : sect("Account", "", h("p", { class: "muted", text: "Only the owner can change this account." })),
        can.password ? sect("New password", u.history_encrypted ? "Signs them out on every device. Their encrypted listening history, likes and turned-down songs are lost: only their old password opens them." : "Signs them out on every device. Tell them the new password yourself.", h("form", { class: "box pad", onsubmit: sending(async () => {
          const set = (more = {}) => api(`${path}/password`, { method: "POST", body: { password: pw.value, ...more } });
          const r = await set().catch(async (err) => {
            if (err.needs !== "forget_history") throw err;
            return await ask(`Lose ${u.display_name}'s listening history and likes?`, "Their history is encrypted, and only their old password opens it. With a new password their listening history, their likes and the songs they turned down are lost for good. Playlists and downloads stay.", "Set password and lose it") ? set({ forget_history: true }) : null;
          });
          if (!r) return;
          toast(r.signed_out ? `Password changed. ${plural(r.signed_out, "device")} signed out.` : "Password changed");
          await refresh();
        }) }, h("div", { class: "form-2" }, labelled("Password", pw), h("button", { type: "submit", class: "pill" }, "Set password"))))
          : u.you ? sect("Password", "", h("p", { class: "muted" }, "To change your own password, run this on the server: ", h("code", { text: `tapedeck account password ${u.account}` }))) : null,
      ], [mayBox(u, path, refresh), access.length ? sect("Access", "", box(...access)) : null, sessions ? devicesBox(u, sessions, path, refresh) : null]),
    ];
  }, { old: "" });
}
// What a person may do here: the server's own setting for everyone, or an exception for this one.
function mayBox(u, path, refresh) {
  if (!u.may || u.role !== "person" || !u.can.edit) return null;
  const set = async (k, v) => { try { await api(path, { method: "PATCH", body: { may: { [k]: v } } }); toast("Saved"); await refresh(); } catch (err) { toast(plainError(err), true); return false; } };
  return sect("What they may do", "", box(...[["download", "download-simple", "Download music"], ["import", "playlist", "Import playlists"], ["social", "users-three", "Use jams and sharing"]].map(([k, ic, title]) => {
    const own = u.may_set && u.may_set[k] != null;
    return setRow(ic, title, own ? `Only for ${u.display_name}` : "Like everyone on this server", own ? pillButton("Like everyone", () => set(k, null), "ghost") : null, toggle(u.may[k], title, (on) => set(k, on)));
  })));
}
function devicesBox(u, sessions, path, refresh) {
  const others = sessions.filter((s) => !s.current);
  return sect("Devices", "", sessions.length ? box(...sessions.map((s) => setRow(/iPhone|iPad|Android/.test(s.device) ? "device-mobile" : "desktop", s.device, `Used ${ago(s.last_seen || s.created)} · signed in ${dayName(s.created)}`,
    s.current ? chip("This device", "ok") : act("", "Sign out", async () => { await api(`${path}/sessions/${s.id}`, { method: "DELETE" }); toast(`Signed out ${s.device}`); await refresh(); })))) : h("p", { class: "muted", text: "Not signed in anywhere." }),
  others.length > 1 ? h("div", { class: "under" }, act("", u.you ? "Sign out all other devices" : "Sign out everywhere", async () => {
    const r = await api(`${path}/sessions`, { method: "DELETE" });
    toast(`Signed out ${plural(r.signed_out, "device")}`);
    await refresh();
  })) : null);
}

// Activity: who is listening, then the log. It keeps itself fresh until older entries are opened.
const LOG_KINDS = [["all", "Everything"], ["plays", "Plays"], ["downloads", "Downloads"], ["people", "Sign-ins and changes"]];
function vAdminActivity(kind = "all") {
  let older = [], next = null, paging = false;
  const load = async () => {
    const [now, log] = await Promise.all([api("/api/admin/now-playing"), api(`/api/admin/activity?kind=${kind}`)]);
    return { now: now.now_playing, log };
  };
  return adminPage("activity", load, ({ now, log }) => {
    next = log.next;
    const list = h("div", {}, activityList([...log.activity, ...older]));
    const more = act("", "Show older", async () => {
      paging = true;
      const page2 = await api(`/api/admin/activity?kind=${kind}&before=${encodeURIComponent(next)}`);
      older = [...older, ...page2.activity];
      next = page2.next;
      list.replaceChildren(activityList([...log.activity, ...older]));
      more.hidden = !next;
    });
    more.hidden = !next;
    return [now.length ? sect("Listening now", "", listeningNow(now)) : null, h("section", { class: "sect" }, sectionHead("Log", "", choose(LOG_KINDS, kind, (k) => vAdminActivity(k), "Show in the log")), list, h("div", { class: "under" }, more))];
  }, { every: 10000, hold: () => paging });
}

function vAdminDownloads() {
  return adminPage("downloads", () => api("/api/admin/jobs?limit=50"), ({ jobs }, refresh) => (jobs.length ? box(...jobs.map((j) => {
    const busy = j.status === "running" || j.status === "queued", done = j.total || j.done ? `${j.done}${j.total ? ` of ${j.total}` : ""} songs${j.failed ? `, ${j.failed} failed` : ""}` : "";
    const row = setRow({ failed: "warning", undone: "arrow-counter-clockwise", done: "check-circle" }[j.status] || "download-simple", j.label || "Private download", [j.by, done, ago(j.created), j.error].filter(Boolean).join(" · "),
      busy && j.total ? meter(j.done / j.total) : chip(j.status, { done: "ok", failed: "bad" }[j.status] || ""),
      j.can_undo ? twoClickButton("Undo", `Delete ${plural(j.added, "file")}`, "pill small danger", "arrow-counter-clockwise", async () => {
        try { const r = await api(`/api/jobs/${j.id}/undo`, { method: "POST" }); toast(`Removed ${plural(r.removed, "file")}`); loadLibrary(); refresh(); } catch (err) { toast(plainError(err), true); }
      }) : null);
    row.classList.add(j.status);
    return row;
  })) : empty("list-checks", "Nothing yet", "Downloads and library imports from everyone show up here.")), { every: 5000 });
}
