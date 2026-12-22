// Who you are on this server (Profile) and running it for other people (Admin). Loaded before app.js; the functions
// here use its helpers (h, icon, api, view, toast…) when they are called.
"use strict";

let ME = null;  // GET /api/whoami for this session: role, display_name, avatar
const isAdmin = () => !!ME && (ME.role === "owner" || ME.role === "admin");

async function loadMe() {
  const asked = TOKEN;
  if (!ME) drawMe();
  try {
    const me = await api("/api/whoami");
    if (TOKEN !== asked) return;
    if (me.scope !== "owner") return signOut();  // an agent token has no place in the web app
    ME = me;
    drawMe();
  } catch { /* the server is away: the next start asks again */ }
}
// Everywhere the signed-in person shows outside the page itself: the sidebar's last row and Admin entry, the phone's
// account button.
function drawMe() {
  $("#nav-admin").hidden = !isAdmin();
  $("#side-me").hidden = !ME;
  if (ME) $("#side-me").replaceChildren(face(ME, 26), h("span", { text: ME.display_name || ME.account }));
  document.querySelectorAll(".p-avatar").forEach((b) => b.replaceChildren(accountFace()));
}
const accountFace = () => (ME && ME.avatar ? face(ME, 34) : icon("user"));

// A person's picture, or the first letter of their name.
function face(u, size = 32) {
  const attrs = { class: "face", style: `--face:${size}px`, "aria-hidden": "true" };
  const letter = () => h("span", { ...attrs, text: ([...((u && u.display_name) || "?")][0] || "?").toUpperCase() });
  if (!u || !u.avatar) return letter();
  const img = h("img", { ...attrs, alt: "", src: `${u.avatar}&t=${encodeURIComponent(TOKEN)}` });
  img.addEventListener("error", () => img.replaceWith(letter()));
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
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  if (s < 7 * 86400) return `${Math.round(s / 86400)} d ago`;
  return dayName(ts);
}
function span(s) {  // an uptime: "3 d 4 h", "12 min"
  const d = Math.floor(s / 86400), hr = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60);
  return d ? `${d} d ${hr} h` : hr ? `${hr} h ${m} min` : m ? `${m} min` : "less than a minute";
}
const listened = (min) => (min >= 600 ? `${count(Math.round(min / 60))} h` : min >= 60 ? `${Math.floor(min / 60)} h ${min % 60} min` : `${count(min)} min`);
const ROLE = { owner: "Owner", admin: "Admin", person: "Person" };

const tile = (ic, value, label) => h("div", { class: "adm-tile" }, icon(ic), h("b", { text: value }), h("span", { text: label }));
const field = (label, input) => h("label", { class: "field" }, h("span", { text: label }), input);
const panel = (title, ...kids) => h("section", { class: "panel" }, h("h2", { text: title }), ...kids);
const facts = (rows) => h("dl", { class: "kv" }, rows.filter(Boolean).flatMap(([k, v]) => [h("dt", { text: k }), h("dd", {}, v)]));
const state = (good, yes, no) => h("span", { class: `pill ${good ? "done" : "failed"}`, text: good ? yes : no });
// A button that runs `fn` once at a time and says what went wrong.
function act(ic, label, fn, cls = "btn") {
  const b = h("button", { type: "button", class: cls, onclick: async () => {
    b.disabled = true;
    try { await fn(); } catch (err) { toast(plainError(err), true); } finally { b.disabled = false; }
  } }, icon(ic), label);
  return b;
}
const sending = (fn) => async (e) => {
  e.preventDefault();
  const b = e.target.querySelector("[type=submit]");
  b.disabled = true;
  try { await fn(); } catch (err) { toast(plainError(err), true); } finally { b.disabled = false; }
};
const pageHead = (title, ...tools) => [PHONE() ? pNav("#/library") : null, page(title, ...tools)];

// ---------- profile ----------
async function vProfile() {
  const live = fresh();
  const wrap = h("div", { class: "adm-wrap" }, ...pageHead("Profile"), h("p", { class: "muted", text: "Loading…" }));
  view.replaceChildren(wrap);
  let p;
  try { p = await api("/api/profile"); } catch (err) { if (live()) view.replaceChildren(h("div", { class: "adm-wrap" }, ...pageHead("Profile"), failed(err, vProfile))); return; }
  if (!live()) return;
  const file = h("input", { id: "avatar-file", type: "file", accept: "image/jpeg,image/png,image/webp", hidden: true });
  const show = async () => { await loadMe(); if (live()) vProfile(); };
  file.addEventListener("change", async () => {
    if (!file.files[0]) return;
    pick.disabled = true;
    try { await sendAvatar(file.files[0]); toast("Your photo is updated"); await show(); }
    catch (err) { toast(plainError(err), true); }
    finally { pick.disabled = false; file.value = ""; }
  });
  const pick = h("button", { type: "button", class: "btn", onclick: () => file.click() }, icon("camera"), p.avatar ? "Change photo" : "Add photo");
  const name = h("input", { type: "text", value: p.display_name, maxlength: 40, required: true, autocomplete: "off" });
  const s = p.stats;
  wrap.replaceChildren(...[...pageHead("Profile"),
    h("div", { class: "adm-hero" }, face(p, 112), h("div", {}, h("h2", { text: p.display_name }),
      h("p", { class: "muted", text: [p.username && `@${p.username}`, ROLE[p.role]].filter(Boolean).join(" · ") }),
      h("div", { class: "adm-acts" }, file, pick, p.avatar ? act("trash", "Remove", async () => { await api("/api/profile/avatar", { method: "DELETE" }); await show(); }, "btn danger") : null))),
    h("div", { class: "adm-tiles four" }, tile("clock", listened(s.minutes_week), "this week"), tile("play-circle", count(s.plays_week), "plays this week"),
      tile("calendar-blank", count(s.streak_days), s.streak_days === 1 ? "day in a row" : "days in a row"), tile("download-simple", count(s.downloads), p.owner ? "songs in the library" : "downloads")),
    panel("Display name", h("p", { text: "What other people on this server see. You still sign in with your username." }),
      h("form", { class: "form-row", onsubmit: sending(async () => { await api("/api/profile", { method: "PUT", body: { display_name: name.value } }); toast("Name saved"); await show(); }) },
        field("Name", name), h("button", { type: "submit", class: "btn primary" }, "Save"))),
    p.top_artists.length ? shelf({ title: "Top artists this month", items: p.top_artists.map((a) => ({ kind: "artist", title: a.name, artist_id: a.artist_id, cover: a.cover })) }) : null,
    p.top_songs.length ? h("section", { class: "shelf" }, h("h2", { text: "Top songs this month" }), PHONE() ? h("div", { class: "p-rows" }, p.top_songs.map((t, i) => pRow(t, { onclick: () => playList(p.top_songs, i, "Profile") }))) : trackTable(p.top_songs, { numbers: true })) : null].filter(Boolean));
  markPlaying();
}
async function sendAvatar(file) {
  const res = await fetch("/api/profile/avatar", { method: "PUT", body: file, headers: { Authorization: `Bearer ${TOKEN}` } });
  if (res.status === 401) { signOut(); throw new Error("Signed out. Sign in again."); }
  const d = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(d.error || `HTTP ${res.status}`);
}

// ---------- admin ----------
// Laid out like Jellyfin's dashboard and Navidrome's user pages: Dashboard, Users (list, then one page per user),
// Activity, Library and jobs.
const ADMIN_PAGES = [["", "Dashboard"], ["users", "Users"], ["activity", "Activity"], ["library", "Library and jobs"]];
let adminTimer = null;

function vAdmin(tab = "", sub = "") {
  if (tab === "users" && sub) return vAdminUser(sub);
  ({ users: vAdminUsers, activity: vAdminActivity, library: vAdminLibrary }[tab] || vAdminHome)();
}
// One admin page: the tabs, then whatever `draw` makes of what `load` gets, again every `every` ms while it shows.
function adminPage(on, load, draw, { every = 0, hold = () => false, tools = [] } = {}) {
  clearTimeout(adminTimer);
  const live = fresh();
  const body = h("div", { class: "adm" }, h("p", { class: "muted", text: "Loading…" }));
  const tabs = h("nav", { class: "tabs adm-tabs", "aria-label": "Admin pages" }, ADMIN_PAGES.map(([id, label]) =>
      h("a", { href: `#/admin${id ? `/${id}` : ""}`, class: id === on ? "on" : null, "aria-current": id === on ? "page" : null, text: label })));
  view.replaceChildren(h("div", { class: "adm-wrap" }, ...pageHead("Admin", ...tools), tabs, body));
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
        if (!isAdmin()) tabs.remove();  // not an admin, or not any more: only the reason stays
        if (!drawn) { body.replaceChildren(failed(err, refresh)); return; }
      }
    }
    if (every && live() && !hold()) adminTimer = setTimeout(() => live() && refresh(true), every);
  };
  return refresh();
}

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
    const bad = serverProblems(o), c = o.counts, people = new Set(o.now_playing.map((n) => n.user.account)).size;
    const now = [people ? `${plural(people, "person", "people")} listening` : "No one is listening",
      o.jobs.running + o.jobs.queued ? `${plural(o.jobs.running + o.jobs.queued, "download")} unfinished` : null,
      o.jobs.failed_day ? `${plural(o.jobs.failed_day, "download")} failed today` : null].filter(Boolean).join(" · ");
    return [
      h("div", { class: `adm-head${bad.length ? " bad" : ""}`, role: "status" }, icon(bad.length ? "warning" : "check-circle"),
        h("div", {}, h("b", { text: bad[0] || "Everything is working" }), bad.slice(1).map((b) => h("p", { text: b })), h("p", { class: "muted", text: now }))),
      h("div", { class: "adm-tiles" }, tile("music-notes", count(c.songs), "songs"), tile("disc", count(c.albums), "albums"), tile("microphone-stage", count(c.artists), "artists"),
        tile("users", count(c.users), "users"), tile("playlist", count(c.playlists), "playlists"), tile("play-circle", count(c.plays_week), "plays this week")),
      h("div", { class: "adm-cols" },
        h("div", {}, serverPanel(o, refresh), nowPlayingPanel(o.now_playing), storagePanel(o.storage)),
        panel("Recent activity", activityList(o.activity), h("a", { class: "btn", href: "#/admin/activity" }, "All activity"))),
    ];
  }, { every: 10000 });
}
function serverPanel(o, refresh) {
  const s = o.server, n = o.navidrome, y = o.youtube;
  return panel("Server", facts([
    ["Tapedeck", s.version], ["yt-dlp", s.yt_dlp], ["Running on", s.system], ["Up for", span(s.uptime)],
    ["YouTube", y.reachable == null ? "Not checked yet" : h("span", {}, state(y.reachable, "Reachable", "Blocked"), h("span", { class: "muted", text: ` ${ago(y.checked)}` }))],
    ["Navidrome", !n.configured ? "Not set up" : n.reachable == null ? "Checking…" : n.reachable
      ? h("span", {}, state(true, n.scanning ? "Scanning" : "Connected", ""), h("span", { class: "muted", text: ` ${[n.version, `${count(n.songs)} songs`].filter(Boolean).join(", ")}` })) : state(false, "", "Not answering")],
  ]), h("div", { class: "adm-acts" }, scanButton(refresh),
    act("arrow-clockwise", "Check YouTube", async () => {
      const r = await api("/api/check-stream", { method: "POST" });
      toast(r.youtube ? "YouTube audio is reachable" : `Blocked: ${r.detail}`, !r.youtube);
      refresh();
    })));
}
const scanButton = (refresh) => act("folder-open", "Scan library", async () => {
  const r = await api("/api/admin/library/scan", { method: "POST" });
  toast({ started: "Navidrome is scanning. Measuring the music folder…", failed: "Navidrome refused the scan. Measuring the music folder…" }[r.navidrome]
    || "Measuring the music folder…", r.navidrome === "failed");
  refresh();
});
function storagePanel(s) {
  const disk = (name, d) => (d ? h("div", { class: "adm-disk" }, h("div", {}, h("span", { text: name }), h("span", { class: "muted", text: `${bytes(d.free)} free of ${bytes(d.total)}` })),
    h("div", { class: "imp-bar", role: "img", "aria-label": `${Math.round((1 - d.free / d.total) * 100)}% used` }, h("span", { class: d.free / d.total < 0.05 ? "full" : null, style: `width:${(1 - d.free / d.total) * 100}%` }))) : null);
  const measuring = s.measuring ? "Measuring…" : "Not known";
  return panel("Storage", disk(s.same_disk ? "Disk" : "Music disk", s.library_disk), s.same_disk ? null : disk("Data disk", s.data_disk), facts([
    ["Music folder", s.library_bytes == null ? measuring : `${bytes(s.library_bytes)} in ${count(s.library_files)} files`],
    ["Database", bytes(s.database_bytes)], s.library_path ? ["Kept in", h("code", { text: s.library_path })] : null]));
}
function nowPlayingPanel(list) {
  return panel("Listening now", list.length ? h("ul", { class: "adm-list" }, list.map((n) => {
    const t = n.track, long = t && t.duration ? Math.min(100, ((Date.now() / 1000 - n.started) / t.duration) * 100) : null;
    return h("li", {}, art(t, "lock-key"), h("div", { class: "adm-t" }, h("b", { text: t ? t.title || "A song" : "Private" }), h("span", { text: t ? artistsOf(t) : "The owner keeps this song private" }),
      long == null ? null : h("div", { class: "imp-bar thin" }, h("span", { style: `width:${long}%` }))),
    h("div", { class: "adm-who" }, h("span", { text: n.user.display_name }), h("span", { class: "muted", text: n.device })), face(n.user, 30));
  })) : h("p", { text: "No one is listening right now." }));
}
const art = (t, ic) => (t && t.cover ? h("img", { class: "adm-art", src: cover(t, 80), alt: "" }) : h("span", { class: "adm-art" }, icon(t ? "music-notes" : ic)));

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
  if (!entries.length) return h("p", { text: "Nothing has happened yet." });
  return h("ul", { class: "adm-list" }, entries.map((e) => h("li", { class: /_(failed|blocked)$/.test(e.what) ? "bad" : null },
    e.what === "play" ? art(e.track, "lock-key") : h("span", { class: "adm-art" }, icon(WHAT[e.what] || "pulse")),
    h("div", { class: "adm-t", text: e.text }), e.user ? face(e.user, 24) : null, h("time", { class: "muted", title: new Date(e.at * 1000).toLocaleString(), text: ago(e.at) }))));
}

// Users: the list opens a page per user, as in Navidrome.
let addingUser = false;
function vAdminUsers() {
  const add = h("button", { type: "button", class: "btn primary", onclick: () => { addingUser = !addingUser; vAdminUsers(); } }, icon("user-plus"), "Add user");
  return adminPage("users", () => api("/api/admin/users"), ({ users }) => {
    const form = addingUser ? newUserForm() : null;
    addingUser = false;
    if (form) setTimeout(() => form.querySelector("input").focus());
    return [form, h("div", { class: "adm-scroll" }, h("table", { class: "table adm-users" },
      h("thead", {}, h("tr", {}, [["User"], ["Role"], ["Last seen"], ["Devices", 1], ["Listened", 1], ["Downloads", 1], ["Playlists", 1]].map(([c, wide]) => h("th", { class: wide ? "hide-sm" : null, text: c })))),
      h("tbody", {}, users.map((u) => h("tr", { onclick: () => { location.hash = userLink(u); } },
        h("td", {}, h("a", { class: "adm-user", href: userLink(u) }, face(u, 34), h("span", {}, h("b", { text: u.display_name + (u.you ? " (you)" : "") }), h("span", { class: "muted", text: u.username ? `@${u.username}` : "No login" })))),
        h("td", {}, u.disabled ? h("span", { class: "pill failed", text: "Turned off" }) : h("span", { class: `pill${u.role === "person" ? "" : " done"}`, text: ROLE[u.role] })),
        h("td", { class: "muted", text: ago(u.last_seen) }), h("td", { class: "hide-sm", text: count(u.sessions) }),
        h("td", { class: "hide-sm" }, listened(u.minutes), h("span", { class: "muted", text: ` ${plural(u.plays, "play")}` })), h("td", { class: "hide-sm", text: count(u.downloads) }), h("td", { class: "hide-sm", text: count(u.playlists) }))))))];
  }, { tools: [add] });
}
const userLink = (u) => `#/admin/users/${encodeURIComponent(u.account)}`;
const nameInput = (value = "") => h("input", { type: "text", value, required: true, maxlength: 32, autocapitalize: "none", autocomplete: "off", spellcheck: "false" });
const passwordInput = () => h("input", { type: "password", required: true, minlength: 6, autocomplete: "new-password" });
function roleSelect(value = "person") {
  const s = h("select", {}, h("option", { value: "person", text: "Person" }), h("option", { value: "admin", text: "Admin" }));
  s.value = value;
  return s;
}
function newUserForm() {
  const user = nameInput(), pw = passwordInput(), name = h("input", { type: "text", maxlength: 40, placeholder: "Same as username", autocomplete: "off" }), role = ME.role === "owner" ? roleSelect() : null;
  return h("form", { class: "panel", onsubmit: sending(async () => {
    const u = await api("/api/admin/users", { method: "POST", body: { username: user.value, password: pw.value, ...(name.value.trim() ? { display_name: name.value } : {}), ...(role ? { role: role.value } : {}) } });
    toast(`${u.display_name} can sign in now`);
    location.hash = userLink(u);
  }) }, h("h2", { text: "New user" }), h("p", { text: "They sign in with this username and password, and get their own library page, history and playlists." }),
  h("div", { class: "adm-form" }, field("Username", user), field("Password", pw), field("Display name", name), role ? field("Role", role) : null),
  h("div", { class: "adm-acts" }, h("button", { type: "submit", class: "btn primary" }, "Create user"), h("button", { type: "button", class: "btn", onclick: () => vAdminUsers() }, "Cancel")));
}
function vAdminUser(account) {
  const path = `/api/admin/users/${encodeURIComponent(account)}`;
  return adminPage("users", async () => {
    const u = await api(path);
    return { u, sessions: u.can.sessions ? (await api(`${path}/sessions`)).sessions : null };
  }, ({ u, sessions }, refresh) => {
    const can = u.can, change = async (body, said) => { await api(path, { method: "PATCH", body }); toast(said); if (u.you) loadMe(); await refresh(); };
    const user = nameInput(u.username || ""), name = h("input", { type: "text", value: u.display_name, required: true, maxlength: 40, autocomplete: "off" }), role = can.role ? roleSelect(u.role) : null;
    const pw = passwordInput();
    const save = () => {
      const body = { ...(u.username && user.value !== u.username ? { username: user.value } : {}), ...(name.value !== u.display_name ? { display_name: name.value } : {}), ...(role && role.value !== u.role ? { role: role.value } : {}) };
      return Object.keys(body).length ? change(body, "Saved") : toast("Nothing to save");
    };
    return [
      h("a", { class: "adm-back", href: "#/admin/users" }, icon("caret-left"), "All users"),
      h("div", { class: "adm-hero" }, face(u, 88), h("div", {}, h("h2", { text: u.display_name }),
        h("p", { class: "muted", text: [u.username ? `@${u.username}` : "No login", ROLE[u.role], u.created ? `added ${dayName(u.created)}` : null, `last seen ${ago(u.last_seen)}`].filter(Boolean).join(" · ") }),
        u.disabled ? h("span", { class: "pill failed", text: "Turned off" }) : null,
        u.avatar && can.edit ? h("div", { class: "adm-acts" }, act("trash", "Remove picture", async () => { await api(`${path}/avatar`, { method: "DELETE" }); if (u.you) loadMe(); await refresh(); })) : null)),
      h("div", { class: "adm-tiles" }, tile("clock", listened(u.minutes), "listened"), tile("play-circle", count(u.plays), "plays"), tile("calendar-blank", listened(u.minutes_week), "this week"),
        tile("download-simple", count(u.downloads), "downloads"), tile("playlist", count(u.playlists), "playlists"), tile("device-mobile", count(u.sessions), u.sessions === 1 ? "device" : "devices")),
      can.edit ? h("form", { class: "panel", onsubmit: sending(save) }, h("h2", { text: "Account" }),
        h("div", { class: "adm-form" }, u.username ? field("Username", user) : null, field("Display name", name), role ? field("Role", role) : null),
        role ? h("p", { text: "An admin can see this section and manage people, but not you or other admins." }) : null,
        h("div", { class: "adm-acts" }, h("button", { type: "submit", class: "btn primary" }, "Save"))) : panel("Account", h("p", { text: "Only the owner can change this account." })),
      can.password ? h("form", { class: "panel", onsubmit: sending(async () => {
        const r = await api(`${path}/password`, { method: "POST", body: { password: pw.value } });
        toast(r.signed_out ? `Password changed. ${plural(r.signed_out, "device")} signed out.` : "Password changed");
        await refresh();
      }) }, h("h2", { text: "New password" }), h("p", { text: "Signs them out on every device. Tell them the new password yourself." }),
      h("div", { class: "form-row" }, field("Password", pw), h("button", { type: "submit", class: "btn" }, icon("key"), "Set password")))
        : u.you ? panel("Password", h("p", {}, "To change your own password, run this on the server: ", h("code", { text: `tapedeck account password ${u.account}` }))) : null,
      sessions ? devicesPanel(u, sessions, path, refresh) : null,
      can.disable ? panel("Access",
        h("p", { text: u.disabled ? "This account is turned off: they can't sign in. Everything they have is still here." : "Turning an account off signs them out everywhere and stops them signing in. Nothing is deleted." }),
        h("div", { class: "adm-acts" }, u.disabled ? act("check-circle", "Turn account on", () => change({ disabled: false }, `${u.display_name} can sign in again`))
          : act("prohibit", "Turn account off", () => change({ disabled: true }, `${u.display_name} is signed out and can't sign in`)))) : null,
      can.delete ? panel("Delete account",
        h("p", { text: "This removes their login, name and picture, listening history, likes, playlists, imports and taste picks for good. The music they downloaded stays in the library." }),
        h("div", { class: "adm-acts" }, twoClickButton(`Delete ${u.display_name}`, "Delete for good", "btn danger", "trash", async () => {
          try { await api(path, { method: "DELETE" }); toast(`${u.display_name} was deleted`); location.hash = "#/admin/users"; } catch (err) { toast(plainError(err), true); }
        }))) : null,
    ];
  });
}
function devicesPanel(u, sessions, path, refresh) {
  const others = sessions.filter((s) => !s.current);
  return panel("Devices", sessions.length ? h("ul", { class: "adm-list" }, sessions.map((s) => h("li", {},
    h("span", { class: "adm-art" }, icon(/iPhone|iPad|Android/.test(s.device) ? "device-mobile" : "desktop")),
    h("div", { class: "adm-t" }, h("b", { text: s.device }), h("span", { text: `Used ${ago(s.last_seen || s.created)} · signed in ${dayName(s.created)}` })),
    s.current ? h("span", { class: "pill done", text: "This device" }) : act("sign-out", "Sign out", async () => { await api(`${path}/sessions/${s.id}`, { method: "DELETE" }); toast(`Signed out ${s.device}`); await refresh(); }))))
    : h("p", { text: "Not signed in anywhere." }),
  others.length > 1 ? h("div", { class: "adm-acts" }, act("sign-out", u.you ? "Sign out all other devices" : "Sign out everywhere", async () => {
    const r = await api(`${path}/sessions`, { method: "DELETE" });
    toast(`Signed out ${plural(r.signed_out, "device")}`);
    await refresh();
  })) : null);
}

// Activity: who is listening, then the log. It keeps itself fresh until older entries are opened.
const KINDS = [["all", "Everything"], ["plays", "Plays"], ["downloads", "Downloads"], ["people", "Sign-ins and changes"]];
function vAdminActivity(kind = "all") {
  let older = [], next = null, paging = false;
  const load = async () => {
    const [now, log] = await Promise.all([api("/api/admin/now-playing"), api(`/api/admin/activity?kind=${kind}`)]);
    return { now: now.now_playing, log };
  };
  return adminPage("activity", load, ({ now, log }) => {
    next = log.next;
    const list = h("div", {}, activityList([...log.activity, ...older]));
    const more = act("caret-down", "Show older", async () => {
      paging = true;
      const page2 = await api(`/api/admin/activity?kind=${kind}&before=${encodeURIComponent(next)}`);
      older = [...older, ...page2.activity];
      next = page2.next;
      list.replaceChildren(activityList([...log.activity, ...older]));
      more.hidden = !next;
    });
    more.hidden = !next;
    return [nowPlayingPanel(now), panel("Log", h("div", { class: "recap-chips" }, KINDS.map(([k, label]) => h("button", { type: "button", class: `chip${k === kind ? " on" : ""}`, "aria-pressed": k === kind ? "true" : "false", onclick: () => vAdminActivity(k) }, label))),
      list, h("div", { class: "adm-acts" }, more))];
  }, { every: 10000, hold: () => paging });
}

function vAdminLibrary() {
  return adminPage("library", async () => {
    const [o, j] = await Promise.all([api("/api/admin/overview"), api("/api/admin/jobs?limit=50")]);
    return { o, jobs: j.jobs };
  }, ({ o, jobs }, refresh) => {
    const s = o.storage, n = o.navidrome, c = o.counts;
    return [
      panel("Library", facts([["Downloaded", `${plural(c.songs, "song")} on ${plural(c.albums, "album")} by ${plural(c.artists, "artist")}`],
        ["Music folder", s.library_bytes == null ? (s.measuring ? "Measuring…" : "Can't be read") : `${bytes(s.library_bytes)} in ${count(s.library_files)} files`],
        s.missing == null ? null : ["Missing files", s.missing ? h("span", { class: "error", text: `${plural(s.missing, "song")} not found where it was saved` }) : "None"],
        ["Navidrome", !n.configured ? "Not set up" : n.reachable ? `${count(n.songs)} songs, ${n.scanning ? "scanning now" : `last scan ${n.last_scan ? ago(Date.parse(n.last_scan) / 1000) : "unknown"}`}` : n.error || "Checking…"],
        s.measured ? ["Last measured", ago(s.measured)] : null]),
      h("p", { text: "A scan asks Navidrome to look for new files and measures the folder again. It never deletes anything." }), h("div", { class: "adm-acts" }, scanButton(refresh))),
      jobs.length ? h("table", { class: "table adm-jobs" }, h("thead", {}, h("tr", {}, [["Job"], ["By", 1], ["Songs", 1], ["Status"], ["When", 1], [""]].map(([t, wide]) => h("th", { class: wide ? "hide-sm" : null, text: t })))),
        h("tbody", {}, jobs.map((j) => jobRow(j, refresh)))) : empty("list-checks", "Downloads and library imports from everyone show up here."),
    ];
  }, { every: 5000 });
}
function jobRow(j, refresh) {
  const busy = j.status === "running" || j.status === "queued", songs = j.total || j.done ? `${j.done}${j.total ? `/${j.total}` : ""}${j.failed ? `, ${j.failed} failed` : ""}` : "";
  return h("tr", {}, h("td", {}, h("b", { text: j.label || "Private download" }), h("div", { class: "adm-sub", text: [j.by, songs, ago(j.created)].filter(Boolean).join(" · ") }), j.error ? h("div", { class: "error", text: j.error }) : null,
    busy && j.total ? h("div", { class: "imp-bar thin" }, h("span", { style: `width:${(j.done / j.total) * 100}%` })) : null),
  h("td", { class: "hide-sm" }, h("span", { class: "adm-by" }, j.user ? face(j.user, 24) : null, j.by)), h("td", { class: "mono hide-sm", text: songs }), h("td", {}, h("span", { class: `pill ${j.status}`, text: j.status })),
  h("td", { class: "muted hide-sm", text: ago(j.created) }), h("td", {}, j.can_undo ? twoClickButton("Undo", `Delete ${plural(j.done, "file")}`, "btn danger", "arrow-counter-clockwise", async () => {
    try { const r = await api(`/api/jobs/${j.id}/undo`, { method: "POST" }); toast(`Removed ${plural(r.removed, "file")}`); refresh(); } catch (err) { toast(plainError(err), true); }
  }) : null));
}
