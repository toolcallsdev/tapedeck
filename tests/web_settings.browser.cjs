// Drives Settings, Manage server › Settings, "Don't recommend this" and the right button in headless Chromium, against a
// small server in memory that answers as contracted (docs/api.md). Needs playwright-core and a Chromium (PLAYWRIGHT_CORE,
// CHROMIUM_PATH); tests/test_web_settings.py skips without them. BROWSER=webkit runs it in Safari's engine.
const http = require("node:http");
const { readFileSync, existsSync } = require("node:fs");
const path = require("node:path");

const web = path.resolve(process.env.WEB_DIR || path.join(__dirname, "../src/tapedeck/web"));
const engine = process.env.BROWSER || "chromium", { [engine]: chromium } = require(process.env.PLAYWRIGHT_CORE);
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2", ".png": "image/png", ".webmanifest": "application/manifest+json" };
const song = (n) => ({ kind: "song", video_id: `vid${String(n).padStart(8, "0")}`, title: `Song ${n}`, artists: [`Band ${n}`], artist_id: "UC1", album: "One", album_id: "MPRE1", duration: 200, cover: `https://img.example/${n % 4}` });
const SONGS = Array.from({ length: 40 }, (_, n) => song(n));

const fresh = () => ({
  me: { scope: "owner", account: "owner", role: "owner", username: "t", display_name: "Tess", history_encrypted: false },
  disliked: [], likes: [SONGS[2]], rules: [{ id: 1, kind: "artist", key: "Nickelback", label: "Nickelback", created: 1766300000 }], perms: { library: true, feed: true, likes: true, download: true, jobs: true, undo: "own" },
  taste: { visitor_reporting: true, has_visitor_id: true }, link: { connected: true, username: "tess", paused: false, can_pause: true }, share: false,
  set: { name: "Tess's music", library: "/music", library_ok: true, library_locked: false, sleep: "3-8", sleep_locked: false, navidrome: { url: "http://nav:4533", user: "t", has_password: true, locked: false }, people: { download: true, import: true, social: true } },
  may: {}, old: false, noAdmin: false, holdFeed: null, seen: [],
});
let W = fresh();
const latest = () => new Set(W.disliked.map((d) => d.track.video_id));
const shelves = () => [{ id: "genius-mix", title: "Quick picks", subtitle: "Picked for you", items: SONGS.slice(0, 12) }, { id: "mix-UC1", title: "Night Drive Mix", subtitle: "Night Drive and others", items: SONGS.slice(5, 25) },
  { id: "listen-again", title: "Listen again", subtitle: "", items: SONGS.slice(10, 30) }].map((s) => ({ ...s, items: s.items.filter((t) => !latest().has(t.video_id)) }));
const sara = () => ({ account: "sara", username: "sara", display_name: "Sara", role: "person", plays: 9, minutes: 30, plays_week: 2, playlists: 1, downloads: 0, sessions: 1, can: { edit: true, password: true, role: true, disable: true, delete: true, sessions: true },
  may: Object.fromEntries(Object.entries(W.set.people).map(([k, v]) => [k, W.may[k] ?? v])), may_set: { download: null, import: null, social: null, ...W.may }, history_encrypted: false });
const lena = () => ({ ...sara(), account: "lena", username: "lena", display_name: "Lena", plays: null, minutes: null, plays_week: null, history_encrypted: true });
const ERR = (code, error, more = {}) => ({ code, body: { error, ...more } });
const ROUTES = {
  "GET /api/whoami": () => W.me, "GET /api/health": () => ({ ok: true, host: "linux" }), "GET /api/update": () => ({ version: "99.0.0" }), "GET /api/status": () => ({ version: "0.5.2", yt_dlp: "2026.11.23", library: "/music", navidrome: true, youtube: { youtube: true }, feed_age: 60 }),
  "GET /api/feed": async () => { const now = { shelves: shelves() }; if (W.holdFeed) await W.holdFeed; return now; }, "GET /api/likes": () => W.likes, "GET /api/library": () => [], "GET /api/jobs": () => [],
  "GET /api/my/playlists": () => [{ id: "td-1", name: "Road trip", created: 1, count: 2 }], "GET /api/my/playlists/td-1": () => ({ id: "td-1", name: "Road trip", state: "ready", items: SONGS.slice(0, 2).map((track, id) => ({ id, track })) }),
  "GET /api/profile": () => ({ playlists: [], top_artists: [{ name: "Night Drive", artist_id: "UC1", cover: "https://img.example/1" }] }), "GET /api/album/MPRE1": () => ({ title: "One", artists: ["Band 1"], year: "2026", cover: "https://img.example/1", tracks: SONGS.slice(0, 5) }),
  "GET /api/artist/UC1": () => ({ title: "Night Drive", cover: "https://img.example/1", songs: SONGS.slice(0, 6), albums: [{ kind: "album", title: "One", album_id: "MPRE1", artists: ["Night Drive"] }] }),
  "GET /api/social/settings": () => ({ share_listening: W.share }), "PUT /api/social/settings": (b) => { W.share = b.share_listening; return { share_listening: W.share }; },
  "GET /api/backrooms": () => W.link, "PATCH /api/backrooms": (b) => (W.link = { ...W.link, paused: b.paused }), "DELETE /api/backrooms": () => { W.link = { connected: false, username: null, paused: false, can_pause: true }; return { ...W.link, ended: true }; },
  "GET /api/private": () => (W.me.role === "owner" ? W.rules : ERR(403, "owner only")), "GET /api/permissions": () => W.perms, "PUT /api/permissions": (b) => Object.assign(W.perms, b),
  "GET /api/privacy/settings": () => W.taste, "PUT /api/privacy/settings": (b) => Object.assign(W.taste, b), "GET /api/proxy": () => (W.me.role === "owner" ? { configured: false, url: null, ...W.proxy } : ERR(403, "owner only")),
  "PUT /api/privacy/encryption": (b) => { if (b.password !== "right") return ERR(403, "That password isn't right"); W.me.history_encrypted = b.on; return { history_encrypted: b.on, signed_out: b.on ? 2 : 0 }; },
  "POST /api/events": (b) => { if (b.event === "dislike") { W.disliked.unshift({ at: Date.now() / 1000, track: b.track }); W.likes = W.likes.filter((t) => t.video_id !== b.track.video_id); } if (b.event === "like") W.likes.push(b.track); return { ok: true }; },
  "GET /api/dislikes": () => (W.old ? ERR(404, "Not Found") : W.disliked),
  "GET /api/admin/settings": () => (W.old ? ERR(404, "Not Found") : W.set), "GET /api/admin/overview": () => ERR(404, "Not Found"),
  "PATCH /api/admin/settings": (b) => { if (b.library && !b.library.startsWith("/")) return ERR(400, "Give the whole path of the folder, starting with /"); Object.assign(W.set.people, b.people || {}); for (const k of ["name", "library", "sleep"]) if (b[k] != null) W.set[k] = b[k]; if (b.navidrome) W.set.navidrome = { ...W.set.navidrome, url: b.navidrome.url, user: b.navidrome.user }; return W.set; },
  "POST /api/admin/settings/navidrome/test": (b) => ({ ok: b.url === "http://nav:4533", detail: b.url === "http://nav:4533" ? "Navidrome answers" : "Nothing answers at that address" }),
  "GET /api/admin/users": () => ({ users: [sara(), lena()] }), "GET /api/admin/users/sara": sara, "GET /api/admin/users/lena": lena, "GET /api/admin/users/sara/sessions": () => ({ sessions: [] }), "GET /api/admin/users/lena/sessions": () => ({ sessions: [] }),
  "PATCH /api/admin/users/sara": (b) => { Object.assign(W.may, b.may); return sara(); },
  "POST /api/admin/users/lena/password": (b) => (b.forget_history ? { signed_out: 1 } : ERR(409, "Their listening history is encrypted with their password", { needs: "forget_history" })),
};
const server = http.createServer(async (req, res) => {
  const url = new URL(req.url, "http://x"), p = url.pathname, send = (code, body) => { res.writeHead(code, { "Content-Type": "application/json" }); res.end(JSON.stringify(body)); };
  if (p === "/api/cover") { res.writeHead(200, { "Content-Type": "image/svg+xml" }); return res.end('<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300"><rect width="300" height="300" fill="#3a3"/></svg>'); }
  if (p.startsWith("/api/")) {
    let raw = "";
    for await (const c of req) raw += c;
    const body = raw ? JSON.parse(raw) : {};
    W.seen.push([`${req.method} ${p}`, body]);
    const gone = /^\/api\/dislikes\/(.+)$/.exec(p);
    if (gone && req.method === "DELETE") { if (W.old || !latest().has(gone[1])) return send(404, { error: "no such dislike" }); W.disliked = W.disliked.filter((d) => d.track.video_id !== gone[1]); return send(200, { removed: 1 }); }
    if (p.startsWith("/api/radio/")) return send(200, SONGS.slice(0, 8).filter((t) => !latest().has(t.video_id)));
    if (p.startsWith("/api/autoplay/")) return send(200, SONGS.slice(30, 34));
    const fn = ROUTES[`${req.method} ${p}`], got = fn ? await fn(body) : {};
    return got && got.code ? send(got.code, got.body) : send(200, got);
  }
  const file = path.join(web, p === "/" ? "index.html" : p);
  if (!file.startsWith(web) || !existsSync(file)) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
  res.end(readFileSync(file));
});
const ok = (cond, msg) => { if (!cond) throw new Error("FAIL: " + msg); console.log("ok - " + msg); };
const same = (got, want, msg) => ok(JSON.stringify(got) === JSON.stringify(want), `${msg} (got ${JSON.stringify(got)})`);
const sent = (what) => W.seen.filter(([k]) => k === what).map(([, b]) => b);

(async () => {
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const base = `http://127.0.0.1:${server.address().port}`, errors = [];
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || undefined, args: engine === "chromium" ? ["--mute-audio"] : [] });
  const open = async (hash = "", size = { width: 1440, height: 900 }, more = {}) => {
    const ctx = await browser.newContext({ viewport: size, serviceWorkers: "block", ...more });
    await ctx.addInitScript(() => { localStorage.setItem("tapedeck.token", "t"); localStorage.setItem("tapedeck.shortcuts-shown", "1"); });
    const page = await ctx.newPage();
    page.setDefaultTimeout(15000);
    page.on("pageerror", (e) => errors.push(e.message));
    await page.goto(base + "/" + hash);
    return page;
  };
  const go = (page, hash) => page.evaluate((x) => { location.hash = x; }, hash);
  const words = (page) => page.locator("#menu button").allTextContents();
  const right = async (page, what) => { await what.click({ button: "right" }); await page.locator("#menu").waitFor(); const w = await words(page); return w; };
  const until = async (what, fn) => { for (let k = 0; k < 100; k++) { if (await fn()) return ok(true, what); await new Promise((r) => setTimeout(r, 60)); } throw new Error("FAIL: " + what); };
  const picks_ = (page) => page.locator(".quick .song");
  const toast = (page, text) => page.locator("#toast", { hasText: text }).waitFor();
  try {
    // ---------- Settings, as the owner ----------
    let page = await open();
    await page.locator("#view .card").first().waitFor();
    await page.click("#me");
    same(await words(page), ["Profile", "Listening history", "Activity", "Settings", "Manage server", "Sign out"], "the account menu has one Settings, and no Privacy or Server");
    await page.locator("#menu button", { hasText: "Settings" }).click();
    await page.locator(".pref-s").first().waitFor();
    same(await page.locator(".pref-s > h2").allTextContents(), ["Account", "Playback", "Recommendations", "Audiobooks and podcasts", "Friends", "Privacy", "Phone and library", "About"], "one page, in the agreed order");
    await page.locator(".pref", { hasText: "Connected as @tess" }).waitFor();
    const col = await page.locator(".prefs").evaluate((el) => { const r = el.getBoundingClientRect(), v = view.getBoundingClientRect(), s = getComputedStyle(el.querySelector(".pref")); return [Math.round(r.width) - 48, Math.abs(r.left - v.left - (v.right - r.right)) < 14, s.borderTopWidth, s.backgroundColor]; });
    same(col, [700, true, "0px", "rgba(0, 0, 0, 0)"], "a centred column 700 px wide, with no boxes");
    const row = (text, p = page) => p.locator(".pref", { has: p.locator(".pref-t > span", { hasText: text }) });
    ok(/1 hidden from AI agents/.test(await row("Hidden songs").textContent()), "it says how much is hidden");
    same(await page.locator(".pref-s", { has: page.locator("h2", { hasText: "Privacy" }) }).locator(".pref-t > span").first().textContent(), "Encrypt my listening history", "encryption is the first row under Privacy");

    // Switches reach the server, or this browser.
    await page.getByRole("switch", { name: "Share what I play" }).click();
    await until("sharing is sent", () => W.share);
    await page.getByRole("switch", { name: "Anonymous YouTube shelves" }).click();
    await until("the YouTube switch is sent", () => W.taste.visitor_reporting === false);
    await page.getByRole("switch", { name: "Autoplay" }).click();
    await page.evaluate(() => { playList([{ video_id: "vid00000001", title: "Song 1", artists: [] }]); });
    await page.waitForTimeout(300);
    same(W.seen.filter(([k]) => k.includes("/autoplay/")).length, 0, "with Autoplay off nothing is added after your last song");
    await page.getByRole("switch", { name: "Autoplay" }).click();
    await until("on again, it is", async () => (await page.evaluate(() => P.queue.length)) === 5);

    // The Backrooms: pause, resume, disconnect.
    await row("The Backrooms").getByRole("button", { name: "Pause" }).click();
    await row("The Backrooms").getByText("Paused:").waitFor();
    same(sent("PATCH /api/backrooms"), [{ paused: true }], "Pause is sent without any key");
    await row("The Backrooms").getByRole("button", { name: "Resume" }).click();
    await until("and Resume", () => W.link.paused === false);
    await row("The Backrooms").getByRole("button", { name: "Disconnect" }).click();
    ok(W.link.connected, "one press does not disconnect");
    const ending = page.waitForRequest((r) => r.method() === "DELETE" && r.url().endsWith("/api/backrooms?end=1"));
    await row("The Backrooms").getByRole("button", { name: /again/ }).click();
    await ending;
    await toast(page, "Disconnected from the Backrooms");
    await row("The Backrooms").getByText("Connect it in the Tapedeck app").waitFor();
    ok(!W.link.connected, "two do, and the row says how to connect");

    // Encryption: the consequences first, a wrong password says so, closing changes nothing.
    const sw = page.getByRole("switch", { name: "Encrypt my listening history" });
    await sw.click();
    same(await page.locator("#sheet li").allTextContents(), ["Other devices are signed out.", "If you forget the password, your history is gone; nobody can reset it.", "Old backups of the server are not changed."], "it says what follows, in the agreed order");
    ok(await page.evaluate(() => { const l = document.querySelector("#sheet ul").getBoundingClientRect(), b = document.querySelector("#sheet [type=submit]").getBoundingClientRect(); return l.bottom <= b.top; }), "before the button");
    same(await page.locator("#sheet .answers button").evaluateAll((l) => { const [x, y] = l.map((b) => b.getBoundingClientRect()); return [x.top === y.top, x.right < y.left]; }), [true, true], "with Cancel beside it");
    await page.keyboard.press("Escape");
    await page.locator("#sheet").waitFor({ state: "detached" });
    await until("closed without a password, the switch is off again", async () => (await sw.getAttribute("aria-checked")) === "false" && !sent("PUT /api/privacy/encryption").length);
    await sw.click();
    await page.keyboard.type("wrong");
    await page.keyboard.press("Enter");
    await page.locator("#sheet", { hasText: "That password isn't right" }).waitFor();
    ok(await page.locator("#sheet input").inputValue() === "wrong", "a wrong password stays, to be corrected");
    await page.fill("#sheet input", "right");
    await page.locator("#sheet").getByRole("button", { name: "Encrypt" }).click();
    await toast(page, "2 other devices signed out");
    ok(await sw.getAttribute("aria-checked") === "true" && W.me.history_encrypted, "the right one turns it on");
    await sw.click();
    ok(await page.locator("#sheet li").count() === 0, "turning it off only asks for the password");
    await page.fill("#sheet input", "right");
    await page.locator("#sheet").getByRole("button", { name: "Turn off" }).click();
    await until("and unlocks", () => W.me.history_encrypted === false);

    // Old addresses, and the lists behind View.
    for (const old of ["#/privacy", "#/system"]) { await go(page, old); await page.waitForFunction(() => location.hash === "#/settings"); }
    ok(true, "the old Privacy and Server addresses lead to Settings");
    await row("Hidden songs").getByRole("link", { name: "View" }).click();
    await page.locator(".pref", { hasText: "Nickelback" }).waitFor();
    await page.locator(".pref-h").getByRole("button", { name: "Back" }).click();
    await row("What AI agents may do").getByRole("link", { name: "View" }).click();
    await page.getByRole("switch", { name: "Your likes" }).click();
    await until("what agents may read is saved", () => W.perms.likes === false);

    // ---------- "Don't recommend this" ----------
    await go(page, "#/discover");
    const picks = page.locator(".quick .song"), titles = (l) => l.locator(".ttl").allTextContents();
    await picks.first().waitFor();
    await picks.nth(1).hover();
    await page.waitForTimeout(250);
    const beside = await picks.nth(1).evaluate((el) => { const [a, b] = [".heart", ".no"].map((s) => el.querySelector(s).getBoundingClientRect()); return [Math.round(b.left - a.right) <= 4, getComputedStyle(el.querySelector(".no")).opacity]; });
    same(beside, [true, "1"], "hovering a row shows the button beside the heart");
    let land;
    W.holdFeed = new Promise((r) => { land = r; });
    const late = page.evaluate(() => vHome());  // an answer from before the server knew
    await until("(a home feed is on its way)", () => W.seen.at(-1)[0] === "GET /api/feed");
    await picks.nth(1).locator(".no").click();
    await toast(page, "We won't recommend this again");
    await until("the song leaves at once, and the next pick takes its place", async () => { const t = await titles(picks); return t.length === 9 && !t.includes("Song 1") && t.includes("Song 9"); });
    same(sent("POST /api/events").filter((b) => b.event === "dislike").map((b) => b.track.title), ["Song 1"], "the server hears of it once");
    W.holdFeed = null; land();
    await late;
    ok(!(await titles(picks)).includes("Song 1"), "an answer that was already on its way does not bring it back");
    await page.locator("#toast button", { hasText: "Undo" }).click();
    await toast(page, "can be recommended again");
    await until("Undo brings it back", async () => (await titles(picks)).includes("Song 1") && !W.disliked.length);

    // A liked song: no longer liked; Undo likes it again.
    await right(page, picks.nth(2));
    await page.locator("#menu button", { hasText: "Don't recommend this" }).click();
    await until("a liked song you turn down is no longer liked", async () => !W.likes.length && !(await page.evaluate(() => LIKED.size)));
    await page.locator("#toast button", { hasText: "Undo" }).click();
    await until("and Undo likes it again", async () => W.likes.length === 1 && (await page.evaluate(() => LIKED.size)) === 1);

    // A card by the right button, then the page of a mix.
    const card = page.locator(".shelf .card", { has: page.locator(".t", { hasText: /^Song 12$/ }) });
    ok((await right(page, card)).includes("Don't recommend this"), "a song's card has it under the right button");
    await page.locator("#menu button", { hasText: "Don't recommend this" }).click();
    await card.waitFor({ state: "detached" });
    await go(page, "#/mix/mix-UC1");
    const mix = page.locator(".picks .song");
    await mix.first().waitFor();
    ok(!(await titles(mix)).includes("Song 12"), "it is gone from a mix as well");
    ok(/19 songs/.test(await page.locator(".band-m").textContent()), "which counts what is left");
    await mix.nth(3).hover();
    await mix.nth(3).locator(".no").click();
    await until("a mix's rows close up and count on", async () => (await mix.count()) === 18 && JSON.stringify(await mix.locator(".num").allTextContents()) === JSON.stringify(Array.from({ length: 18 }, (_, k) => String(k + 1))) && /18 songs/.test(await page.locator(".band-m").textContent()));
    await page.locator(".band-bar .play").click();
    await until("and play without it", async () => (await page.evaluate(() => P.queue.map((t) => t.title))).length === 18);

    // A radio lives in the queue.
    await page.evaluate(() => startRadio({ video_id: "vid00000000", title: "Song 0" }));
    await page.waitForFunction(() => P.from === "Song 0 Radio");
    await page.click("#queue-btn");
    const line = page.locator("#right .q-list .q-row", { hasText: "Song 3" });
    await line.hover();
    await line.locator(".no").click();
    await line.waitFor({ state: "detached" });
    ok(true, "a radio's song leaves the queue");
    // A list of your own keeps it.
    await go(page, "#/my/td-1");
    const own = page.locator("#view .song");
    await own.first().waitFor();
    ok(await own.locator(".no").count() === 0, "your own playlist has no such button");
    await right(page, own.first());
    await page.locator("#menu button", { hasText: "Don't recommend this" }).click();
    await toast(page, "We won't recommend this again");
    await page.waitForTimeout(400);
    ok(await own.count() === 2, "a playlist keeps a song you don't want recommended");

    // The list in Settings, each with Undo.
    await go(page, "#/settings");
    await row("Songs you don't want").getByText("4 songs").waitFor();
    await row("Songs you don't want").getByRole("link", { name: "View" }).click();
    const list = page.locator(".pref-list .pref");
    await list.first().waitFor();
    same(await list.count(), 4, "the list holds them, newest first");
    await list.first().getByRole("button", { name: "Undo" }).click();
    await until("Undo takes one out", async () => W.disliked.length === 3 && (await list.count()) === 3);

    // ---------- the right button ----------
    await go(page, "#/discover");
    await page.locator(".shelf .card").first().waitFor();
    const lib = (name) => page.locator("#side-pl .lib-row", { hasText: name });
    const dots = async (hash) => { await page.evaluate(() => closeMenu()); await go(page, hash); await page.locator('.band-bar [aria-label^="More for"]').click(); return words(page); };
    const listMenu = await right(page, lib("Road trip"));
    same(listMenu, ["Play", "Add all to the queue", "Download all", "Copy song list", "Share", "Rename", "Delete playlist"], "a playlist in Your Library");
    const mixMenu = await right(page, page.locator(".shelf .card", { hasText: "Night Drive Mix" }));
    const artistMenu = await right(page, lib("Night Drive"));
    ok(artistMenu.includes("Share artist") && artistMenu.includes("Go to artist"), "an artist in Your Library");
    ok((await right(page, lib("Liked Songs"))).includes("Download all"), "Liked Songs");
    same(await right(page, page.locator(".tile-row", { hasText: "Road trip" })), listMenu, "a shortcut on Home");
    same(await dots("#/my/td-1"), listMenu, "a playlist's three dots open the same menu");
    same(await dots("#/mix/mix-UC1"), mixMenu, "so do a mix's");
    same((await dots("#/artist/UC1")), artistMenu.filter((x) => x !== "Go to artist"), "and an artist's (without the way to where you are)");
    const albumMenu = await right(page, page.locator(".shelf .card", { hasText: "One" }));
    same((await dots("#/album/MPRE1")).filter((x) => !/^Go to|^Hide/.test(x)), albumMenu.filter((x) => !/^Go to|^Hide/.test(x)), "and an album's");
    same(await right(page, page.locator(".band-art")), await dots("#/album/MPRE1"), "the right button on the top of a page too");
    ok((await right(page, page.locator("#player .np-text"))).includes("Start radio"), "and on what is playing");
    await right(page, lib("Road trip"));
    await page.locator("#menu button", { hasText: "Rename" }).click();
    await page.locator(".title-edit input").waitFor();
    ok(await page.evaluate(() => location.hash === "#/my/td-1" && document.activeElement.value === "Road trip"), "Rename from Your Library opens the playlist, ready to type");

    // ---------- Manage server › Settings ----------
    await go(page, "#/admin/settings");
    await page.locator(".pref-s").first().waitFor();
    same(await page.locator(".adm-tabs a").allTextContents(), ["Dashboard", "Users", "Activity", "Downloads", "Settings"], "Manage server has five pages");
    const name = page.getByLabel("Name of this server"), form = page.locator("form.pref", { has: name });
    ok(await form.getByRole("button", { name: "Save" }).isDisabled(), "Save sleeps until something changed");
    await page.getByLabel("Outbound proxy").fill("socks5://half");
    await name.fill("The attic");
    await form.getByRole("button", { name: "Save" }).click();
    await until("the name is saved", () => W.set.name === "The attic");
    await page.waitForTimeout(300);
    ok(await page.getByLabel("Outbound proxy").inputValue() === "socks5://half" && await form.getByRole("button", { name: "Save" }).isDisabled(), "and what is half typed in another field stays");
    await page.getByLabel("Music folder").fill("music");
    await page.keyboard.press("Enter");
    await toast(page, "Give the whole path");
    ok(W.set.library === "/music" && await page.getByLabel("Music folder").inputValue() === "music", "a refused folder says why and stays to be corrected");
    await page.getByRole("switch", { name: "Download music" }).click();
    await until("who may download is saved", () => W.set.people.download === false);
    await page.getByLabel("Longest pause in seconds").fill("12");
    await page.keyboard.press("Enter");
    await until("the pause is saved", () => W.set.sleep === "3-12");
    await page.getByLabel("Address", { exact: true }).fill("http://nowhere");
    await page.locator(".pref-form").getByRole("button", { name: "Test" }).click();
    await page.locator(".pref-said.bad", { hasText: "Nothing answers" }).waitFor();
    same(sent("POST /api/admin/settings/navidrome/test"), [{ url: "http://nowhere", user: "t" }], "Test leaves the saved password to the server");
    W.proxy = { configured: true, url: "http://10.0.0.1:8080", locked: true };
    await go(page, "#/admin/users");
    await go(page, "#/admin/settings");
    const outside = page.locator("form.pref", { has: page.getByLabel("Outbound proxy") });
    await outside.getByText("Set where the server starts").waitFor();
    ok(await page.getByLabel("Outbound proxy").isDisabled() && await outside.getByRole("button", { name: "Save" }).count() === 0, "a proxy set where the server starts can't be changed here");

    // A person: like everyone, or an exception; one who listens privately.
    await go(page, "#/admin/users/sara");
    const may = page.locator(".sect", { has: page.locator("h2", { hasText: "What they may do" }) });
    await may.waitFor();
    ok(await may.getByRole("switch", { name: "Download music" }).getAttribute("aria-checked") === "false", "a person follows the server's setting");
    await may.getByRole("switch", { name: "Download music" }).click();
    await may.getByText("Only for Sara").waitFor();
    same(W.may, { download: true }, "or has an exception");
    await may.getByRole("button", { name: "Like everyone" }).click();
    await until("which can be taken back", () => W.may.download === null);
    await go(page, "#/admin/users/lena");
    await page.locator(".adm-hero", { hasText: "listens privately" }).waitFor();
    ok(!/plays|minute|null|NaN/.test(await page.locator(".adm-hero p").textContent()), "an encrypted history shows no numbers");
    await page.locator("#view input[type=password]").fill("a-new-password");
    await page.getByRole("button", { name: "Set password" }).click();
    const lose = await page.locator("#sheet", { hasText: "lost for good" }).textContent();
    ok(/likes and the songs they turned down are lost/.test(lose) && !/[Ll]ikes[^.]* stay/.test(lose), "the question says that their likes go too");
    await page.locator("#sheet").getByRole("button", { name: "Cancel" }).click();
    await page.waitForTimeout(200);
    ok(sent("POST /api/admin/users/lena/password").every((b) => !b.forget_history), "Cancel keeps their history");
    await page.getByRole("button", { name: "Set password" }).click();
    await page.locator("#sheet").getByRole("button", { name: "Set password and lose it" }).click();
    await toast(page, "Password changed");
    ok(sent("POST /api/admin/users/lena/password").at(-1).forget_history === true, "agreeing sets the password and gives it up");

    // A server from before all this.
    W.old = true;
    await go(page, "#/admin/settings");
    await page.locator(".banner", { hasText: "This server runs 0.5.2. Update it to change its settings here." }).waitFor();
    ok(await page.getByLabel("Outbound proxy").count() === 1, "it still has what every version has");
    await go(page, "#/admin");
    await page.locator(".banner", { hasText: "This server runs 0.5.2. Update it to see and manage people." }).waitFor();
    ok(await page.locator(".adm-tabs").count() === 0, "and no tabs that lead nowhere");
    await go(page, "#/settings");
    await row("Songs you don't want").getByText("Update your server").waitFor();
    await go(page, "#/discover");
    await picks.first().waitFor();
    await picks.nth(0).hover();
    await picks.nth(0).locator(".no").click();
    await page.locator("#toast button", { hasText: "Undo" }).click();
    await until("there, Undo takes the opinion back another way", () => W.seen.some(([k, b]) => k === "POST /api/events" && b.event === "unlike"));
    await page.context().close();

    // ---------- someone who is not an admin, and a Backrooms without Pause ----------
    W = fresh();
    W.me = { scope: "owner", account: "sara", role: "person", username: "sara", display_name: "Sara" };
    page = await open("#/settings", { width: 390, height: 844 }, engine === "chromium" ? { isMobile: true, hasTouch: true } : {});
    await page.locator(".pref", { hasText: "Tapedeck 0.5.2" }).waitFor();
    const all = await page.locator(".pref-t > span").allTextContents();
    ok(!all.some((t) => /agents|Hidden|Backrooms|Encrypt|Anonymous/.test(t)) && all.includes("Share what I play") && all.includes("Reset taste"), "a person sees only what is theirs, and no encryption on a server without it");
    ok(await page.evaluate(() => view.scrollWidth <= view.clientWidth && document.documentElement.scrollWidth <= innerWidth), "and it fits a phone");
    await page.evaluate(() => openAccount(document.querySelector("#me")));
    ok(!(await words(page)).includes("Manage server"), "with no Manage server");
    await page.evaluate(() => { closeMenu(); window.said = ask("Sure?", "It can't be undone.", "Do it"); });
    const answers = page.locator("#sheet .answers button");
    ok(await answers.nth(0).isVisible() && await answers.nth(1).isVisible(), "on a phone a question has its answers");
    await answers.nth(1).click();
    ok(await page.evaluate(() => window.said) === true, "and takes them");
    await page.context().close();
    // ---------- what the owner does not let someone do is not offered ----------
    W = fresh();
    W.me = { scope: "owner", account: "sara", role: "person", username: "sara", display_name: "Sara", server_name: "The attic", may: { download: false, import: false, social: false } };
    page = await open();
    await picks_(page).first().waitFor();
    await until("no Download beside a song", async () => (await page.locator("#view .dl").count()) === 0);
    await page.locator(".shelf .card").first().waitFor();
    const theirs = [await right(page, picks_(page).first()), await right(page, page.locator("#side-pl .lib-row", { hasText: "Road trip" })), await right(page, page.locator("#side-pl .lib-row", { hasText: "Liked Songs" }))].flat();
    await page.evaluate(() => closeMenu());
    await page.click("#lib-add");
    theirs.push(...await words(page));
    same(theirs.filter((t) => /Download|^Share$|jam|Import|Bring/.test(t)), [], "nor in any menu");
    await page.evaluate(() => { closeMenu(); openRight("friends"); });
    await page.locator("#right", { hasText: "Jams and sharing are off for you" }).waitFor();
    ok(await page.locator("#right").getByRole("button", { name: "Start a jam" }).count() === 0, "no jam to start");
    await go(page, "#/import");
    await page.locator("#view", { hasText: "Ask the owner of this server" }).waitFor();
    await go(page, "#/album/MPRE1");
    await page.locator(".band-bar .play").waitFor();
    ok(await page.locator(".band-bar [title^=Download]").count() === 0, "an album's page has no Download");
    await go(page, "#/settings");
    await page.locator(".pref", { hasText: "Tapedeck 0.5.2" }).waitFor();
    same((await page.locator("#view h2, .pref-t > span").allTextContents()).filter((t) => /Friends|Bring your library/.test(t)), [], "and Settings has neither Friends nor imports");
    await page.context().close();

    // ---------- small things that broke in a long evening ----------
    W = fresh();
    page = await open();
    const again = page.locator("#view [aria-label=Refresh]"), asked = () => W.seen.filter(([k]) => k === "GET /api/feed").length;
    await again.waitFor();
    for (const n of [1, 2]) { const had = asked(); await again.click(); await until(`Refresh works, time ${n}`, async () => asked() > had && await again.isEnabled()); }
    await page.evaluate(() => { localStorage.setItem("tapedeck.recent", '["secret love songs"]'); setAutoplay(false); playList([{ video_id: "vid00000001", title: "Song 1", artists: [] }]); });
    await page.evaluate(() => { P.sentPlay = true; next(); });
    ok(await page.evaluate(() => P.i === 0) && !sent("POST /api/events").some((b) => b.event === "skip"), "with Autoplay off, Next on the last song leaves it playing");
    await page.locator(".shelf .card").first().focus();
    await page.keyboard.press("Space");
    await page.waitForFunction(() => location.hash !== "" && location.hash !== "#/discover" || P.queue.length !== 1);
    ok(true, "Space on a card opens it");
    // A deleted playlist, and the tab is closed before Undo runs out: it goes with the right key.
    const gone = page.waitForRequest((r) => r.method() === "DELETE" && r.url().includes("/api/my/playlists/td-1"));
    await page.evaluate(() => { GONE.set("td-1", 0); dispatchEvent(new PageTransitionEvent("pagehide")); });
    same((await gone).headers().authorization, "Bearer t", "a deletion sent while the tab closes carries the session");
    // An answer for the last person must not sign the next one out.
    ok(await page.evaluate(async () => { const real = fetch; let land; window.fetch = () => new Promise((r) => { land = r; }); const late = api("/api/feed").catch(() => {}); window.fetch = real; TOKEN = "next"; land(new Response("{}", { status: 401 })); await late; const kept = TOKEN; TOKEN = "t"; return kept; }) === "next", "a late refusal of an old session signs nobody else out");
    // Closing the question while the server encrypts: the switch follows the server's answer.
    await go(page, "#/settings");
    const lock = page.getByRole("switch", { name: "Encrypt my listening history" });
    await lock.click();
    await page.evaluate(() => { const real = window.api; window.slow = new Promise((r) => { window.land = r; }); api = async (p, o) => { if (p === "/api/privacy/encryption") await window.slow; return real(p, o); }; });
    await page.fill("#sheet input", "right");
    await page.locator("#sheet").getByRole("button", { name: "Encrypt" }).click();
    await page.keyboard.press("Escape");
    await page.locator("#sheet").waitFor({ state: "detached" });
    await page.evaluate(() => window.land());
    await toast(page, "Your listening history is encrypted");
    ok(await lock.getAttribute("aria-checked") === "true", "closed too early, the switch still shows what the server did");
    // Navidrome's password does not stay in the page, where the next address would get it.
    await go(page, "#/admin/settings");
    const nav = page.locator(".pref-form").first();
    await nav.locator("input[type=password]").fill("nav-secret");
    await nav.getByRole("button", { name: "Save" }).click();
    await toast(page, "Navidrome saved");
    await until("the saved Navidrome password leaves the page", async () => await nav.locator("input[type=password]").inputValue() === "");
    // A dislike that fails after signing out puts nothing of theirs back.
    await go(page, "#/discover");
    await picks_(page).first().waitFor();
    const left = await page.evaluate(async () => { let fail; const real = fetch; window.fetch = (p, o) => (String(p) === "/api/events" ? new Promise((_, no) => { fail = no; }) : real(p, o)); const t = document.querySelector(".quick .song").track, going = dontRecommend(t); const was = TOKEN; TOKEN = "next"; localStorage.removeItem("tapedeck.swr.feed"); SWR.clear(); fail(new TypeError("offline")); await going; window.fetch = real; const kept = [localStorage.getItem("tapedeck.swr.feed"), SWR.size]; TOKEN = was; NO.clear(); return kept; });
    same(left, [null, 0], "nor does a late failure bring back the feed of someone who left");
    // Signing out takes the open story and what was searched for with it.
    await page.evaluate(async () => { await loadWrapped(); openStory({ label: "2026", minutes: 9, plays: 3, top_artists: [{ name: "A", plays: 3 }], top_songs: [{ title: "S", artists: ["A"], plays: 3 }] }, 0); });
    await page.locator("#story").waitFor();
    await page.evaluate(() => signOut());
    ok(await page.locator("#story").count() === 0 && await page.evaluate(() => localStorage.getItem("tapedeck.recent")) === null, "signing out closes the story and forgets the searches");
    await page.context().close();

    W = fresh();
    delete W.link.can_pause;
    page = await open("#/settings");
    await row("The Backrooms", page).getByRole("button", { name: "Disconnect" }).waitFor();
    ok(await row("The Backrooms", page).getByRole("button", { name: "Pause" }).count() === 0, "a server that can't pause offers no Pause");
    await page.context().close();

    // ---------- a Chromebook hears about a new version ----------
    W = fresh();
    const cros = { userAgent: "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36" };
    page = await open("", undefined, cros);
    const update = page.locator("#sheet", { hasText: "Tapedeck 99.0.0 is out" });
    await update.waitFor();
    ok((await update.textContent()).includes("curl -fsSL https://gettapedeck.pages.dev/chromebook.sh | sh"), "it gives the command that updates");
    await update.getByRole("button", { name: "Later" }).click();
    await page.evaluate(() => lookForUpdate());
    ok(await page.locator("#sheet").count() === 0 && W.seen.filter(([k]) => k === "GET /api/update").length === 1, "Later waits a day");
    await page.evaluate(() => { localStorage.removeItem("update-later"); hold(document.body.appendChild(document.createElement("i"))); return lookForUpdate(); });
    ok(await page.locator("#sheet").count() === 0, "it never opens under a story or the full-screen player");
    await page.context().close();
    W.seen = [["GET /api/update"]];
    page = await open();
    await page.evaluate(() => lookForUpdate());
    ok(W.seen.filter(([k]) => k === "GET /api/update").length === 1, "another computer never asks");
    same(errors, [], "no script errors");
    console.log("ALL OK");
  } finally { await browser.close(); server.close(); }
})().catch((e) => { console.error(e.stack || e); process.exit(1); });
