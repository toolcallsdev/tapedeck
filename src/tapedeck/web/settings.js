// Settings: one page for everyone, laid out like Spotify's (a centred column; under each heading, rows of text with the
// control on the right), the lists it opens, and the server's own settings under Manage server. Loaded before app.js; the
// functions here use its helpers (api, view, toast, toggle…) when they are called.
"use strict";

const pref = (title, line, ...end) => h("div", { class: "pref" }, h("div", { class: "pref-t" }, h("span", { text: title }), h("small", { hidden: !line }, line)), h("div", { class: "pref-e" }, ...end));
const prefs = (title, ...rows) => h("section", { class: "pref-s" }, h("h2", { text: title }), ...rows.filter(Boolean));
const value = (text, cls = "") => h("span", { class: `set-v ${cls}`, text });
const say = (row, line) => { const s = row.querySelector("small"); s.replaceChildren(...[line].flat().filter(Boolean)); s.hidden = !line; };
// A row whose answer comes later: draw(answer) gives its control. It goes away when this account or this server has no
// such setting.
function later(row, asked, draw) {
  const mine = TOKEN;
  asked.then((got) => { if (TOKEN === mine) row.querySelector(".pref-e").replaceChildren(...[draw(got, row)].flat().filter(Boolean)); })
    .catch((err) => { if ([403, 404, 405].includes(err.status)) row.remove(); else say(row, plainError(err)); });
  return row;
}
// The owner's own account: what agents see and do, and the Backrooms link, belong to it. (A server too old to say so has
// only that one account signed in here.)
const isOwner = () => !!ME && (!ME.role || ME.role === "owner");
const settingsHead = (title, back = null) => h("header", { class: "pref-h" }, back ? h("button", { type: "button", class: "ico filled", title: "Back", "aria-label": "Back", onclick: () => goBack(back) }, icon("caret-left")) : backButton("#/library"), h("h1", { text: title }));
const settingsPage = (...parts) => view.replaceChildren(h("div", { class: "prefs" }, ...parts.flat().filter(Boolean)));

function vSettings(part) {
  return ({ blocked: vBlocked, hidden: vHidden, agents: vAgents }[part] || vAllSettings)();
}
async function vAllSettings() {
  const live = fresh(), head = settingsHead("Settings");
  if (!ME) { settingsPage(head, boneRows(6)); await loadMe(); if (!live()) return; }
  const status = api("/api/status"), taste = isOwner() ? api("/api/privacy/settings") : null, me = ME || {};
  const plays = taste && later(pref("Anonymous YouTube shelves", "What you play tunes YouTube's rows on Home, through one anonymous ID and no Google account"), taste, (p) => toggle(p.visitor_reporting, "Anonymous YouTube shelves", setVisitor));
  const visitor = taste && later(pref("Anonymous YouTube ID"), taste, (p, row) => {
    say(row, p.has_visitor_id ? "Saved on your server only" : "None saved");
    return p.has_visitor_id ? act("", "Reset", async () => { await api("/api/privacy/visitor/reset", { method: "POST" }); dropFeedCache(); toast("Anonymous YouTube ID wiped"); say(row, "None saved"); row.querySelector(".pref-e").replaceChildren(); }, "ghost") : null;
  });
  const who = pref(me.display_name || me.username || "You", "Your name and picture", pillLink("Edit", "#/profile", "ghost"));
  who.prepend(face(me, "mid", ""));
  settingsPage(head,
    prefs("Account", who,
      pref("Signed in as", null, value([me.username ? `@${me.username}` : null, ROLE[me.role]].filter(Boolean).join(" · ") || "Owner")),
      pref(me.server_name || "Server", null, value(location.origin, "mono")),
      pref("Sign out of this browser", null, pillButton("Sign out", signOutHere, "ghost"))),
    prefs("Playback",
      pref("Autoplay", "When your music ends, keep playing songs like it", toggle(autoplayOn(), "Autoplay", setAutoplay)),
      pref("Show video songs in search", "Uploads and unreleased songs from YouTube, next to official ones", toggle(includeVideos(), "Show video songs in search", setIncludeVideos))),
    prefs("Recommendations",
      blockedRow(), plays, visitor,
      pref("Reset taste", "Forgets what you played, the songs you don't want and your first picks. Likes, playlists and downloads stay", twoClickButton("Reset", "Click again to reset", "pill small danger", "arrow-counter-clockwise", async () => {
        try { const r = await api("/api/privacy/reset-taste", { method: "POST" }); dropPlays(); toast(`Reset your taste (${plural(r.removed || 0, "item")} removed)`); if (live()) vAllSettings(); } catch (err) { toast(plainError(err), true); }
      }))),
    audiobooksSection(),
    allowed("social") || isOwner() ? prefs("Friends",
      later(pref("Share what I play", "People on this server see it. Songs you hide never show"), api("/api/social/settings"), (s) => toggle(s.share_listening, "Share what I play", setSharing)),
      isOwner() ? backroomsRow() : null) : null,
    prefs("Privacy",
      "history_encrypted" in me ? encryptRow() : null,
      isOwner() ? later(pref("Hidden songs, artists and albums"), api("/api/private"), (rules, row) => { say(row, rules.length ? `${rules.length.toLocaleString()} hidden from AI agents and friends` : "Nothing is hidden from AI agents and friends"); return pillLink("View", "#/settings/hidden", "ghost"); }) : null,
      isOwner() ? pref("What AI agents may do", "What they can read, and what they can start", pillLink("View", "#/settings/agents", "ghost")) : null,
      pref("Clear listening history", "Likes, playlists and downloads stay", twoClickButton("Clear", "Click again to clear", "pill small danger", "trash", async () => {
        try { await api("/api/history", { method: "DELETE" }); dropPlays(); toast("Listening history cleared"); } catch (err) { toast(plainError(err), true); }
      })),
      pref("Export my data", "Your history, likes, playlists and rules in one JSON file", pillButton("Export", downloadExport, "ghost"))),
    prefs("Phone and library", ...pairRows(),
      pref("Listen away from home", "Through Tailscale, a private line to your server", pillLink("How it works", "#/anywhere", "ghost")),
      allowed("import") ? pref("Bring your library", "Playlists, likes and artists from another music service", pillLink("Open", "#/import", "ghost")) : null),
    prefs("About", later(pref("Version", "This page comes with your server, so both are the same version"), status, (s) => value(`Tapedeck ${s.version}`))));
}
async function setVisitor(on) {
  try { await api("/api/privacy/settings", { method: "PUT", body: { visitor_reporting: on } }); dropFeedCache(); toast(on ? "Anonymous YouTube shelves are on" : "Nothing is reported to YouTube now"); } catch (err) { toast(plainError(err), true); return false; }
}
function dropFeedCache() {
  SWR.delete("feed");
  try { localStorage.removeItem("tapedeck.swr.feed"); } catch { /* private mode */ }
}
// Plays left the history: so do they on Home, on Profile and in "Your top artists", which were made from them.
function dropPlays() {
  dropFeedCache();
  SWR.delete("profile");
  loadLibrary();
}
const INCLUDE_VIDEOS_KEY = "tapedeck_include_videos", AUTOPLAY_KEY = "tapedeck.autoplay";
const saved = (key) => { try { return localStorage.getItem(key); } catch { return null; } };
const keep = (key, on) => { try { localStorage.setItem(key, on ? "1" : "0"); } catch { /* private mode: until the page closes */ } };
const includeVideos = () => saved(INCLUDE_VIDEOS_KEY) === "1";
function setIncludeVideos(on) {
  keep(INCLUDE_VIDEOS_KEY, on);
  toast(on ? "Search shows video songs too" : "Search shows official songs only");
}
const autoplayOn = () => saved(AUTOPLAY_KEY) !== "0";
function setAutoplay(on) {
  keep(AUTOPLAY_KEY, on);
  P.stopAtEnd = !on;
  if (on && P.i >= 0 && P.queue.length - 1 - P.i <= 2) topUp();
  renderQueue();
}

// ---------- the Backrooms ----------
// The Mac app makes the connection and gives the server its key; no page ever gets that key.
async function loadBackrooms() {
  const asked = TOKEN;
  try { const b = await api("/api/backrooms"); if (TOKEN === asked) SOCIAL.link = b; return b; } catch (err) { if (TOKEN === asked) SOCIAL.link = null; throw err; }
}
function backroomsRow() {
  const row = pref("The Backrooms", ""), asked = TOKEN;
  const draw = (b) => {
    if (TOKEN !== asked) return [];
    SOCIAL.link = b;
    say(row, !b.connected ? "Shows your friends there what you play. Connect it in the Tapedeck app on your computer" : `Connected as @${b.username}. ${b.paused ? "Paused: your friends don't see what you play" : "Your friends there see what you play"}`);
    if (!b.connected) return pillOut("Open", BACKROOMS);
    const again = (next) => row.querySelector(".pref-e").replaceChildren(...[draw(next)].flat());
    return [b.can_pause ? act("", b.paused ? "Resume" : "Pause", async () => again(await api("/api/backrooms", { method: "PATCH", body: { paused: !b.paused } })), "ghost") : null,
      twoClickButton("Disconnect", "Click again to disconnect", "pill small danger", "x", async () => { try { const { ended } = await api("/api/backrooms?end=1", { method: "DELETE" }); toast(ended ? "Disconnected from the Backrooms" : "Sharing stopped here. Check Connected Apps in the Backrooms to finish disconnecting"); again(await loadBackrooms()); } catch (err) { toast(plainError(err), true); } })].filter(Boolean);
  };
  return later(row, loadBackrooms(), draw);
}
const pillOut = (label, href) => h("a", { class: "pill small ghost", href, target: "_blank", rel: "noopener" }, label);

// ---------- encrypted listening history ----------
function encryptRow() {
  const row = pref("Encrypt my listening history", `Only your password opens it. Not this server's owner, not an AI agent.${LIB.shelf === "off" ? "" : " Your place in audiobooks is kept by Audiobookshelf, not here."}`);
  const sw = toggle(ME.history_encrypted, "Encrypt my listening history", (on) => askEncrypt(on));
  row.querySelector(".pref-e").append(sw);
  return row;
}
// The switch moves only once the server has done it: resolves to false when the dialog is closed without that.
function askEncrypt(on) {
  return new Promise((done) => {
    const asked = TOKEN;
    let busy = false;  // closed while the server works on it: its answer decides, not the closing
    const pw = h("input", { type: "password", class: "field", required: true, autocomplete: "current-password", "aria-label": "Your password", placeholder: "Your password" });
    const wrong = h("p", { class: "sheet-bad", role: "alert", hidden: true }), go = h("button", { type: "submit", class: "pill primary" }, on ? "Encrypt" : "Turn off");
    const sheet = openSheet(on ? "Encrypt my listening history" : "Turn off encryption", h("form", { class: "sheet-b", onsubmit: async (e) => {
      e.preventDefault();
      if (busy) return;
      go.disabled = busy = true;
      wrong.hidden = true;
      try {
        const r = await api("/api/privacy/encryption", { method: "PUT", body: { on, password: pw.value } });
        if (TOKEN !== asked) return;
        if (ME) ME.history_encrypted = r.history_encrypted;
        done(r.history_encrypted === on);
        closeSheet();
        toast(!on ? "Your listening history is no longer encrypted" : `Your listening history is encrypted${r.signed_out ? `. ${plural(r.signed_out, "other device")} signed out` : ""}`);
      } catch (err) {
        busy = false;
        if (!pw.isConnected) { done(false); if (TOKEN === asked) toast(plainError(err), true); return; }
        wrong.textContent = plainError(err); wrong.hidden = false; go.disabled = false; pw.select();
      }
    } }, on ? [h("p", { class: "muted", text: "When you turn this on:" }), h("ul", { class: "sheet-list" }, ["Other devices are signed out.", "If you forget the password, your history is gone; nobody can reset it.", "Old backups of the server are not changed."].map((t) => h("li", { text: t })))]
      : h("p", { class: "muted", text: "This unlocks everything again. The owner of this server can then see how much you listen." }),
    pw, wrong, h("div", { class: "sheet-end answers" }, h("button", { type: "button", class: "pill ghost", onclick: () => closeSheet() }, "Cancel"), go)));
    sheet.addEventListener("closed", () => { if (!busy) done(false); });
    pw.focus();
  });
}

// ---------- songs you don't want ----------
function blockedRow() {
  const row = pref("Songs you don't want", "");
  api("/api/dislikes?limit=500").then((list) => {
    say(row, list.length ? `${plural(list.length, "song")}${list.length === 500 ? " or more" : ""} we never recommend` : "None yet. Right-click any song and choose “Don't recommend this”");
    if (list.length) row.querySelector(".pref-e").append(pillLink("View", "#/settings/blocked", "ghost"));
  }).catch((err) => say(row, err.status === 404 ? "Update your server to see them here" : plainError(err)));
  return row;
}
async function vBlocked() {
  const live = fresh(), head = settingsHead("Songs you don't want", "#/settings");
  settingsPage(head, boneRows(6));
  try {
    const list = await api("/api/dislikes?limit=500");
    if (!live()) return;
    const none = () => empty("minus-circle", "No songs here", "Right-click any song and choose “Don't recommend this”. It then stays out of Home, mixes, radio and Autoplay.");
    if (!list.length) return settingsPage(head, none());
    const rows = h("ul", { class: "pref-list" }, list.map(({ at: when, track: t }) => {
      const li = h("li", { class: "pref", oncontextmenu: (e) => { e.preventDefault(); openMenu(at(e), t); } }, art(t, 96), h("div", { class: "pref-t" }, h("span", { text: t.title }), h("small", { text: [artistsOf(t), ago(when)].filter(Boolean).join(" · ") })),
        h("div", { class: "pref-e" }, act("", "Undo", async () => { await recommendAgain(t); toast(`${t.title} can be recommended again`); fold(li, () => { if (!rows.childElementCount && live()) settingsPage(head, none()); }); }, "ghost")));
      return li;
    }));
    settingsPage(head, h("p", { class: "pref-lead", text: "They stay out of Home, mixes, radio and Autoplay. They still play from your playlists and from search." }), rows);
  } catch (err) { if (live()) settingsPage(head, err.status === 404 ? await tooOld("Update it to see the songs you don't want.") : failed(err, vBlocked)); }
}

// ---------- hidden from agents ----------
async function vHidden() {
  const live = fresh(), head = settingsHead("Hidden songs, artists and albums", "#/settings");
  settingsPage(head, boneRows(4));
  let rules;
  try { rules = await api("/api/private"); } catch (err) { if (live()) settingsPage(head, failed(err, vHidden)); return; }
  if (!live()) return;
  let kind = "artist";
  const hints = { artist: "Artist name", song: "Song id (11 characters)", album: "Album id (MPRE…)" };
  const key = h("input", { class: "field", type: "text", placeholder: hints.artist, autocapitalize: "none", autocomplete: "off", spellcheck: "false", "aria-label": "Which" });
  const kinds = choose([["artist", "Artist"], ["song", "Song"], ["album", "Album"]], kind, (k) => { kind = k; kinds.select(k); key.placeholder = hints[k]; }, "Kind of rule");
  const add = h("form", { class: "add-rule", onsubmit: async (e) => { e.preventDefault(); const v = key.value.trim(); if (!v) return; await hide({ kind, key: v, label: v }); if (live()) vHidden(); } }, kinds, key, h("button", { class: "pill primary", type: "submit" }, "Hide"));
  settingsPage(head, h("p", { class: "pref-lead", text: "AI agents and friends never see these in your library, your feed, your likes or what you play. You can also hide something from its menu." }), add,
    rules.length ? h("div", {}, rules.map((r) => pref(r.label || r.key, `${r.kind[0].toUpperCase()}${r.kind.slice(1)} · since ${new Date(r.created * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" })}`,
      act("", "Show again", async () => { await api(`/api/private/${r.id}`, { method: "DELETE" }); toast(`Agents can see ${r.label || r.key} again`); if (live()) vHidden(); }, "ghost")))) : h("p", { class: "muted", text: "Nothing is hidden. Agents see your listening, without file paths or play times." }));
}

// ---------- what agents may do ----------
async function vAgents() {
  const live = fresh(), head = settingsHead("What AI agents may do", "#/settings");
  settingsPage(head, boneRows(6));
  let perms;
  try { perms = await api("/api/permissions"); } catch (err) { if (live()) settingsPage(head, failed(err, vAgents)); return; }
  if (!live()) return;
  const save = async (change) => { try { await api("/api/permissions", { method: "PUT", body: change }); toast("Saved"); } catch (err) { toast(plainError(err), true); return false; } };
  const undoes = choose([["off", "Never"], ["own", "Their own"], ["all", "Any"]], perms.undo, async (v) => { if (await save({ undo: v }) !== false) undoes.select(v); }, "Undo downloads");
  const cmd = `tapedeck token --show agent\n\nclaude mcp add --transport http tapedeck ${location.origin}/mcp \\\n  --header "Authorization: Bearer <agent token>"`;
  settingsPage(head, h("p", { class: "pref-lead", text: "Agents can always search the public catalog. They can read these settings, and never change them." }),
    prefs("They can read", ...[["library", "Your library", "The songs you downloaded"], ["feed", "Your feed and top artists", "The rows on your Home"], ["likes", "Your likes", "Liked Songs"], ["jobs", "Download activity", "The Activity page"]].map(([k, title, line]) => pref(title, line, toggle(perms[k], title, (on) => save({ [k]: on }))))),
    prefs("They can do", pref("Start downloads", "A download an agent starts says so", toggle(perms.download, "Start downloads", (on) => save({ download: on }))), pref("Undo downloads", "Which downloads an agent may undo", undoes)),
    prefs("Connect an agent", h("p", { class: "pref-lead", text: "Agents connect over MCP with the agent token, so they always get the filtered view. Never give an agent the owner token." }), h("pre", { class: "code", text: cmd }), pillButton("Copy command", () => copyText(cmd, "Copied the command"), "ghost", "copy")));
}

// ---------- Manage server › Settings ----------
// Says which version runs here, for a page this server cannot fill yet.
async function tooOld(then) {
  const v = await api("/api/status").then((s) => s.version).catch(() => "");
  return h("p", { class: "banner", role: "status" }, icon("warning"), `This server runs ${v || "an older version"}. ${then}`);
}
// A server without the admin pages, or without its own settings: what every version has.
async function oldServer(then) {
  const [line, s, proxy] = await Promise.all([tooOld(then), api("/api/status").catch(() => ({})), api("/api/proxy").catch(() => null)]);
  return h("div", { class: "prefs in" }, line, prefs("Library", s.library ? pref("Music folder", s.library) : null, pref("Navidrome", "Looks for new files after each download", chip(s.navidrome ? "On" : "Off", s.navidrome ? "ok" : ""))),
    proxy ? proxySection(proxy) : null, youtubeSection(Promise.resolve(s)));
}
function vAdminSettings() {
  return adminPage("settings", async () => {
    const status = api("/api/status"), [set, proxy] = await Promise.all([api("/api/admin/settings"), api("/api/proxy").catch(() => null)]);
    status.catch(() => {});  // its rows say so
    return { set, status, proxy };  // not waited for: the first one after a start loads yt-dlp
  }, serverSettings, { old: "Update it to change its settings here." });
}
const LOCKED = "Set where the server starts (its environment), so it can only be changed there";
// A setting that is typed: its button wakes up when the text differs from what is saved. Saving touches this row only: another
// field may be half typed.
function typed(title, line, now, save, { locked = false, placeholder = "", mono = false, required = false, fine = line } = {}) {
  const input = h("input", { type: "text", class: `field ${mono ? "mono" : ""}`, placeholder, required, disabled: locked, autocapitalize: "none", autocomplete: "off", spellcheck: "false", "aria-label": title });
  input.value = now || "";
  const go = h("button", { type: "submit", class: "pill small primary", disabled: true }, "Save");
  input.addEventListener("input", () => { go.disabled = input.value.trim() === (now || ""); });
  return h("form", { class: "pref wide", onsubmit: async (e) => { e.preventDefault(); go.disabled = true; const v = input.value.trim(); try { await save(v); now = v; if (!locked) e.target.querySelector("small").textContent = fine; } catch (err) { toast(plainError(err), true); go.disabled = false; } } },
    h("div", { class: "pref-t" }, h("span", { text: title }), h("small", { text: locked ? LOCKED : line })), h("div", { class: "pref-e" }, input, locked ? null : go));
}
function serverSettings({ set, status, proxy }) {
  const change = async (body, said = "Saved") => { await api("/api/admin/settings", { method: "PATCH", body }); toast(said); };
  const may = (k, title, line) => pref(title, line, toggle(set.people[k], title, (on) => api("/api/admin/settings", { method: "PATCH", body: { people: { [k]: on } } }).then(() => { toast("Saved"); }).catch((err) => { toast(plainError(err), true); return false; })));
  return h("div", { class: "prefs in" },
    prefs("Server", typed("Name of this server", "Everyone who signs in here sees it", set.name, async (v) => { await change({ name: v }); if (ME) ME.server_name = v; const top = view.querySelector("h1"); if (top && location.hash === "#/admin/settings") top.textContent = v; }, { required: true })),
    prefs("What people may do", h("p", { class: "pref-lead", text: "For everyone who isn't an admin. You can make an exception on a person's own page." }),
      may("download", "Download music", "Into the music folder of this server"), may("import", "Import playlists", "From links, and from another music service"), may("social", "Use jams and sharing", "Shared playlists, jams, and what friends play")),
    prefs("Downloads",
      isOwner() ? typed("Music folder", set.library_ok ? "New downloads go here. Files you already have are not moved" : "This folder can't be reached or written to", set.library, (v) => change({ library: v }, "New downloads go to this folder"), { locked: set.library_locked, mono: true, required: true, fine: "New downloads go here. Files you already have are not moved" })
        : pref("Music folder", !set.library ? "Not set" : set.library_ok ? set.library : `${set.library}: can't be reached or written to`),
      pauseRow(set, change)),
    navidromeSection(set.navidrome, change),
    proxy ? proxySection(proxy) : null,
    youtubeSection(status),
    prefs("Home", homeRow(status)));
}
const homeRow = (status) => later(pref("Home feed", "It rebuilds by itself after new plays"), status, (s, row) => { say(row, s.feed_age == null ? "Not built yet" : `Built ${ago(Date.now() / 1000 - s.feed_age)}. It rebuilds by itself after new plays`); return act("", "Refresh now", async () => { const asked = TOKEN, feed = await askFeed(true); if (TOKEN !== asked) return; swrWrite("feed", feed, true); toast("Home is up to date"); row.replaceWith(homeRow(api("/api/status"))); }, "ghost"); });
function pauseRow(set, change) {
  const [a, b] = String(set.sleep || "").split("-"), num = (v, words) => { const i = h("input", { type: "number", class: "field num", min: 0, max: 600, step: 1, required: true, disabled: set.sleep_locked, "aria-label": words }); i.value = v || 0; return i; };
  const from = num(a, "Shortest pause in seconds"), to = num(b ?? a, "Longest pause in seconds"), go = h("button", { type: "submit", class: "pill small primary", disabled: true }, "Save"), now = () => `${Number(from.value)}-${Number(to.value)}`;
  let was = now();
  const row = h("form", { class: "pref wide", oninput: () => { go.disabled = now() === was; }, onsubmit: async (e) => {
    e.preventDefault();
    if (Number(to.value) < Number(from.value)) return toast("The longest pause can't be shorter than the shortest", true);
    go.disabled = true;
    try { await change({ sleep: now() }); was = now(); } catch (err) { toast(plainError(err), true); go.disabled = false; }
  } }, h("div", { class: "pref-t" }, h("span", { text: "Pause between downloads" }), h("small", { text: set.sleep_locked ? LOCKED : "A random wait, so YouTube does not refuse this server" })),
  h("div", { class: "pref-e" }, from, h("span", { class: "muted", text: "to" }), to, h("span", { class: "muted", text: "seconds" }), set.sleep_locked ? null : go));
  return row;
}
function navidromeSection(n, change) {
  const field = (label, type, now, placeholder = "") => { const i = h("input", { type, class: "field", placeholder, disabled: n.locked, autocapitalize: "none", autocomplete: type === "password" ? "new-password" : "off", spellcheck: "false" }); i.value = now || ""; return [labelled(label, i), i]; };
  const [urlRow, url] = field("Address", "url", n.url, "http://192.168.1.10:4533"), [userRow, user] = field("Username", "text", n.user), [pwRow, pw] = field("Password", "password", "", n.has_password ? "Saved" : "");
  const body = () => ({ url: url.value.trim(), user: user.value.trim(), ...(pw.value && url.value.trim() ? { password: pw.value } : {}) }), said = h("p", { class: "pref-said", role: "status", hidden: true });
  const form = h("form", { class: "pref-form", onsubmit: sending(async () => { await change({ navidrome: body() }, url.value.trim() ? "Navidrome saved" : "Navidrome is off"); pw.value = ""; pw.placeholder = url.value.trim() ? "Saved" : ""; }) }, h("div", { class: "form-3" }, urlRow, userRow, pwRow),
    n.locked ? null : h("div", { class: "form-end" }, act("", "Test", async () => { said.hidden = true; const r = await api("/api/admin/settings/navidrome/test", { method: "POST", body: body() }); said.textContent = r.detail; said.className = `pref-said ${r.ok ? "ok" : "bad"}`; said.hidden = false; }, "ghost"), h("button", { type: "submit", class: "pill small primary" }, "Save"), said));
  return prefs("Navidrome", h("p", { class: "pref-lead", text: n.locked ? LOCKED : "Optional. Tapedeck tells it to look for new files after each download, so other music apps get them too." }), form);
}
function proxySection(p) {
  const state = (x) => (x.configured ? "In use for the catalog, covers and audio" : "Not set. A VPN that runs on the server is used by itself");
  const put = async (url) => { const r = await api("/api/proxy", { method: "PUT", body: { url } }); dropFeedCache(); toast(r.configured ? "Proxy saved and in use" : "Proxy cleared"); say(row, state(r)); };
  const row = typed("Outbound proxy", state(p), p.url, (v) => put(v || null), { locked: p.locked, mono: true, placeholder: "socks5://127.0.0.1:1080 or http://host:8080" });
  const said = h("p", { class: "pref-said", role: "status", hidden: true }), input = row.querySelector("input");
  row.querySelector(".pref-e").append(act("", "Test", async () => { said.hidden = true; const r = await api("/api/proxy/test", { method: "POST", body: { url: input.value.trim() || null } }); said.textContent = r.detail; said.className = `pref-said ${r.ok ? "ok" : "bad"}`; said.hidden = false; }, "ghost"));
  return prefs("Proxy and VPN", row, said);
}
function youtubeSection(status) {
  const box = prefs("YouTube audio", later(pref("Can this server reach it?", "Asking…"), status, (s, row) => {
    const y = s.youtube || {};
    say(row, y.youtube == null ? "Not checked yet" : y.youtube ? "Yes" : y.detail || "YouTube refuses audio here, so songs that aren't downloaded won't play");
    return [y.youtube == null ? null : chip(y.youtube ? "Reachable" : "Blocked", y.youtube ? "ok" : "bad", y.youtube ? "check" : "warning"),
      act("", "Check now", async () => { const asked = TOKEN, r = await api("/api/check-stream", { method: "POST" }); if (TOKEN !== asked) return; toast(r.youtube ? "YouTube audio is reachable" : `Blocked: ${r.detail}`, !r.youtube); box.replaceWith(youtubeSection(api("/api/status"))); }, "ghost")];
  }), later(pref("yt-dlp", "The part that fetches the audio"), status, (s) => value(s.yt_dlp || "")));
  return box;
}

// ---------- pair a phone ----------
// A one-time code (works once, for a few minutes) that the Tapedeck phone app scans to sign in to this account. The QR
// holds tapedeck://pair-login?server=<this address>&code=<code>: never the session token or the password.
const pairLink = (code) => `tapedeck://pair-login?server=${encodeURIComponent(location.origin)}&code=${encodeURIComponent(code)}`;
function pairRows() {
  const area = h("div", { class: "pair" }), start = pillButton("Pair", make, "ghost");
  let timer = null;
  async function make() {
    const asked = TOKEN;
    start.disabled = true;
    clearInterval(timer);
    try {
      const [made, qrcode] = await Promise.all([api("/api/pair", { method: "POST" }), loadQr()]);
      if (TOKEN !== asked) return;
      const ends = Date.now() + made.expires_in * 1000, left = h("span");
      area.replaceChildren(qrSvg(qrcode, pairLink(made.code)), h("div", { class: "pair-side" }, h("p", { text: "Scan this in the phone app" }), h("p", { class: "mono pair-code", text: made.code.match(/.{1,4}/g).join("-") }), h("p", { class: "pair-left" }, icon("timer"), " ", left)));
      const tick = () => {
        const s = Math.max(0, Math.ceil((ends - Date.now()) / 1000));
        if (!area.isConnected || !s) clearInterval(timer);
        if (TOKEN !== asked) { clearInterval(timer); return area.replaceChildren(); }  // the code signs in to that account
        if (s) left.textContent = `Expires in ${fmt(s)}`;
        else area.replaceChildren(h("p", { text: "That code expired. Make a new one when the phone is ready." }));
      };
      tick();
      timer = setInterval(tick, 1000);
      start.lastChild.textContent = "New code";
    } catch (err) { toast(plainError(err), true); }
    finally { start.disabled = false; }
  }
  return [pref("Pair a phone", isLocalHost() ? "This page is open at an address only this computer can reach. Open it at your server's network address first" : "Sign in on the phone app by scanning a code. It works once, for 5 minutes", start), area];
}
