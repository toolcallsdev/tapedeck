// Drives the real web player (src/tapedeck/web) in headless Chromium against a stubbed playlist API: a song's menu
// starts a New playlist, the + on a row adds a second song, the playlist page shows both, and a token that gets 403
// from the playlist endpoints sees no playlist section, + button or menu item. Deleting a whole playlist is a held
// red button (a line fills for 1 s), "Deleted · Undo" for 5 s, and the server DELETE only after that.
// SHOTS_DIR=<dir> also saves the screenshots of the new screens there.
// Needs playwright-core and a Chromium (PLAYWRIGHT_CORE, CHROMIUM_PATH); tests/test_web_playlists.py skips without them.
const http = require("node:http");
const { readFileSync, existsSync } = require("node:fs");
const path = require("node:path");

const web = path.resolve(process.env.WEB_DIR || path.join(__dirname, "../src/tapedeck/web"));
const { chromium } = require(process.env.PLAYWRIGHT_CORE);
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2", ".png": "image/png", ".webmanifest": "application/manifest+json" };

const song = (id, title, artist = "Some Band") => ({ video_id: id.repeat(11).slice(0, 11), title, artists: [artist], album: "An Album", kind: "song", duration: 215, cover: `https://img.example/${id}` });
const SONGS = [song("a", "Alpha", "Night Drive"), song("b", "Bravo", "Glass Animals"), song("c", "Charlie", "Some Band"), song("d", "Delta", "Some Band")];
const HUES = { a: 160, b: 25, c: 265, d: 200 };
const art = (u) => `<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300"><rect width="300" height="300" fill="hsl(${HUES[u.slice(-1)] || 120} 45% 38%)"/><circle cx="150" cy="150" r="70" fill="hsl(${HUES[u.slice(-1)] || 120} 55% 62%)"/></svg>`;
const deletes = [];  // ids the server was asked to delete
const lists = [];  // [{ id, name, created, items: [{ id, track }] }]
let forbid = false, nextItem = 1, clock = 1;
const send = (res, code, body) => { res.writeHead(code, { "Content-Type": "application/json" }); res.end(JSON.stringify(body)); };
const readBody = (req) => new Promise((r) => { let s = ""; req.on("data", (c) => (s += c)); req.on("end", () => r(s ? JSON.parse(s) : {})); });

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url, "http://x");
  const p = url.pathname;
  if (p.startsWith("/api/")) {
    if (p === "/api/whoami") return send(res, 200, { scope: "owner", username: "t" });
    if (p === "/api/library") return send(res, 200, SONGS);
    if (p === "/api/feed") return send(res, 200, { shelves: [] });
    if (p === "/api/cover") { res.writeHead(200, { "Content-Type": "image/svg+xml" }); return res.end(art(url.searchParams.get("u") || "")); }
    if (p.startsWith("/api/my/playlists") || p.startsWith("/api/playlists/")) {
      if (forbid) return send(res, 403, { error: "playlists is owner-only" });
      const parts = p.split("/").filter(Boolean);  // api my playlists [id]  |  api playlists id items [item]
      if (parts[1] === "my" && parts.length === 3) {
        if (req.method === "POST") {
          const d = { id: `td-${lists.length + 1}`, name: (await readBody(req)).name, created: clock++, items: [] };
          lists.push(d);
          return send(res, 201, { id: d.id, name: d.name });
        }
        const has = url.searchParams.get("has");  // as the real server: each row says whether it holds that song
        return send(res, 200, lists.map((d) => ({ id: d.id, name: d.name, created: d.created, count: d.items.length,
          ...(has ? { has: d.items.some((i) => i.track && i.track.video_id === has) } : {}) })));
      }
      if (parts[1] === "my") {
        const d = lists.find((x) => x.id === parts[3]);
        if (!d) return send(res, 404, { error: "no such playlist" });
        if (req.method === "DELETE") { deletes.push(d.id); lists.splice(lists.indexOf(d), 1); return send(res, 200, { ok: true }); }
        if (req.method === "PUT") { d.name = (await readBody(req)).name; return send(res, 200, { ok: true }); }
        return send(res, 200, { id: d.id, name: d.name, state: "ready", items: d.items });
      }
      const d = lists.find((x) => x.id === parts[2]);
      if (!d) return send(res, 404, { error: "no such playlist" });
      if (req.method === "POST") { const item = { id: nextItem++, slot: 1e9, track: (await readBody(req)).track }; d.items.push(item); return send(res, 201, { id: item.id }); }
      d.items = d.items.filter((i) => i.id !== Number(parts[4]));
      return send(res, 200, { ok: true });
    }
    return send(res, 200, p.startsWith("/api/jobs") ? [] : {});
  }
  const file = path.join(web, p === "/" ? "index.html" : p);
  if (!file.startsWith(web) || !existsSync(file)) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
  res.end(readFileSync(file));
});

const ok = (cond, msg) => { if (!cond) { throw new Error("FAIL: " + msg); } console.log("ok - " + msg); };
const same = (got, want, msg) => ok(JSON.stringify(got) === JSON.stringify(want), `${msg} (got ${JSON.stringify(got)})`);

(async () => {
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const base = `http://127.0.0.1:${server.address().port}`;
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || undefined, args: ["--mute-audio"] });
  try {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    await ctx.addInitScript(() => { if (!sessionStorage.getItem("seeded")) { localStorage.setItem("tapedeck.token", "t"); sessionStorage.setItem("seeded", "1"); } });
    const page = await ctx.newPage();
    page.on("pageerror", (e) => { throw new Error("pageerror: " + e.message); });
    const SHOTS = process.env.SHOTS_DIR;
    const shot = (name) => (SHOTS ? page.screenshot({ path: path.join(SHOTS, name) }) : null);
    const row = (title) => page.locator(".song", { hasText: title });
    const more = async (label) => { await page.locator("#view .band-bar button[title^=\"More for\"]").click(); await page.locator("#menu button", { hasText: label }).click(); };
    const names = () => page.locator("#side-pl a[data-pl] b").allTextContents();
    const rename = async (to) => { await more("Rename"); await page.locator(".title-field").fill(to); await page.keyboard.press("Enter"); };
    const menu = () => page.locator("#menu button").allTextContents().then((l) => l.map((s) => s.trim()));

    await page.goto(base + "/#/library");
    await row("Alpha").waitFor();
    same(await page.locator("#side-pl b").allTextContents(), ["Liked Songs", "Downloads"], "Your Library starts with Liked Songs and Downloads");

    // 1. Right-click a song: Add to playlist is the first item and opens a second menu in the same place.
    await row("Alpha").click({ button: "right" });
    ok((await menu())[0] === "Add to playlist", "right-click: Add to playlist is the first menu item");
    const at = await page.locator("#menu").boundingBox();
    await page.locator("#menu button", { hasText: "Add to playlist" }).click();
    same(await menu(), ["New playlist"], "the second menu lists New playlist (no playlists yet)");
    const at2 = await page.locator("#menu").boundingBox();
    ok(Math.abs(at.x - at2.x) < 2 && (Math.abs(at.y - at2.y) < 2 || Math.abs(at.y + at.height - at2.y - at2.height) < 2), "the second menu opens where the first one was");
    await page.locator("#menu button", { hasText: "New playlist" }).click();
    await page.waitForFunction(() => location.hash.startsWith("#/my/"));
    await page.locator("#view h1", { hasText: "New playlist" }).waitFor();
    ok(/Added to New playlist/.test(await page.locator("#toast").textContent()), "toast: Added to New playlist");
    await row("Alpha").waitFor();
    same(await page.locator("#view :is(.band-k, .band-m)").allTextContents(), ["Playlist", "1 song, 4 min"], "the new playlist page shows 1 song");
    same(await names(), ["New playlist"], "the sidebar lists the new playlist");
    ok(await page.locator("#side-pl a.active").count() === 1, "and marks it as the open page");

    // 2. A playlist can be renamed from its page; the + on a row adds more songs to it.
    await more("Rename");
    await page.locator(".title-field").fill("Not this");
    await page.keyboard.press("Escape");
    ok(await page.locator("#view h1", { hasText: "New playlist" }).isVisible(), "Escape leaves the name as it was");
    await rename("Road trip");
    await page.locator("#view h1", { hasText: "Road trip" }).waitFor();
    await page.locator("#side-pl a", { hasText: "Road trip" }).waitFor();
    same(await names(), ["Road trip"], "renaming shows in the sidebar");
    await page.evaluate(() => { location.hash = "#/library"; });
    await row("Bravo").waitFor();
    await row("Bravo").locator('button[title="Add to playlist"]').click();
    same(await menu(), ["New playlist", "Road trip"], "the + menu lists New playlist, then the playlists");
    await page.locator("#menu button", { hasText: "Road trip" }).click();
    await page.locator("#toast", { hasText: "Added to Road trip" }).waitFor();
    ok(true, "the + on a row adds a second song: toast Added to Road trip");
    await row("Charlie").locator('button[title="Add to playlist"]').click();
    await page.locator("#menu button", { hasText: "Road trip" }).click();
    await page.locator("#toast", { hasText: "Added to Road trip" }).waitFor();
    // Bravo is in Road trip now: its + menu ticks Road trip, and picking it says so instead of adding it twice.
    await row("Bravo").locator('button[title="Add to playlist"]').click();
    await page.locator('#menu button[data-pid] i.ph-check').waitFor();
    ok(await page.locator("#menu button", { hasText: "Road trip" }).locator("i.ph-check").count() === 1, "a playlist that holds the song shows a tick");
    await page.locator("#menu button", { hasText: "Road trip" }).click();
    await page.locator("#toast", { hasText: "Already in Road trip" }).waitFor();
    ok(true, "picking a ticked playlist says Already in Road trip")
    await page.click("#lib-add");  // a second, empty playlist, opened
    await page.locator("#menu button", { hasText: "New playlist" }).click();
    await page.waitForFunction(() => location.hash === "#/my/td-2");
    await page.locator("#view .empty", { hasText: "Press + on any song, or right-click it, to add it here." }).waitFor();
    ok(true, "an empty playlist says how to add songs");
    await rename("Late night");
    await page.locator("#side-pl a", { hasText: "Late night" }).waitFor();
    await page.evaluate(() => { location.hash = "#/library"; });
    await row("Delta").waitFor();
    await row("Delta").hover();
    await row("Delta").locator('button[title="Add to playlist"]').click();
    same(await menu(), ["New playlist", "Late night", "Road trip"], "the + menu lists New playlist, then the playlists, newest first");
    await shot("web-add-menu.png");
    await page.keyboard.press("Escape");
    await page.locator("body").click({ position: { x: 700, y: 5 } });
    await page.evaluate(() => { location.hash = "#/my/td-1"; });
    await row("Bravo").waitFor();
    await page.locator("#view .band-m", { hasText: "3 songs" }).waitFor();
    ok(true, "the playlist now has 3 songs");
    same(await page.locator("#view .ttl").allTextContents(), ["Alpha", "Bravo", "Charlie"], "Alpha, Bravo, Charlie");
    ok(!/null/.test(await page.locator("#view").innerText()), "no stray 'null' text on the page");
    await page.waitForFunction(() => [...document.querySelectorAll("#view img")].every((i) => i.complete && i.naturalWidth));
    await page.evaluate(() => { document.querySelector("#toast").hidden = true; });
    await shot("web-playlist-page.png");

    // 3. Inside a playlist, its own name is not offered; a song can be removed from it in one click.
    await row("Alpha").locator('button[title="Add to playlist"]').click();
    same(await menu(), ["New playlist", "Late night"], "the open playlist is left out of the + menu");
    await page.keyboard.press("Escape");
    await page.locator("body").click({ position: { x: 700, y: 5 } });
    await row("Alpha").locator('button[title="More"]').click();
    await page.locator("#menu button", { hasText: "Remove from this playlist" }).click();
    await page.locator("#view .band-m", { hasText: "2 songs" }).waitFor();
    same(await page.locator("#view .ttl").allTextContents(), ["Bravo", "Charlie"], "Alpha is gone from the playlist");

    // 3b. Deleting a whole playlist: Delete turns into a pill; the red Delete must be held for 1 second.
    const pill = page.locator("#view .del-pill"), go = page.locator("#view .del-go");
    const lineScale = () => page.locator("#view .del-line").evaluate((el) => new DOMMatrix(getComputedStyle(el).transform).a);
    const hereMs = () => Date.now();
    const away = page.locator("#view .band-bar button[title^=\"More for\"]");
    await more("Delete playlist");
    same(await pill.locator("button").allTextContents(), ["Cancel", "Hold to delete"], "Delete playlist asks in a pill with Cancel and Hold to delete");
    ok(/Delete playlist\?/.test(await pill.textContent()), "the pill asks Delete playlist?");
    await page.keyboard.press("Escape");
    ok(!(await pill.count()) && await away.evaluate((el) => el === document.activeElement), "Escape takes it away, and focus is back on the button it came from");
    await more("Delete playlist");
    await pill.locator(".del-cancel").click();
    ok(!(await pill.count()), "Cancel takes it away");
    await more("Delete playlist");
    await page.evaluate(() => { window.toggled = 0; $("#toggle").addEventListener("click", () => { window.toggled += 1; }); });
    for (let k = 0; k < 4; k++) await page.keyboard.down("Space");  // after the first, as a held key repeats
    ok(await page.locator("#view .del-line.on").count() === 1 && await page.evaluate(() => window.toggled) === 0, "Space holds it too, and does not play or pause as well");
    await page.keyboard.up("Space");
    const box = await go.boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.waitForTimeout(450);
    const mid = await lineScale();
    ok(mid > 0.2 && mid < 0.8, `the line is part-filled mid-hold (${mid.toFixed(2)})`);
    await shot("web-delete-pill.png");
    await page.mouse.up();
    await page.waitForTimeout(150);
    ok((await lineScale()) === 0, "letting go before 1 s resets the line");
    await page.mouse.down();
    await page.waitForTimeout(300);
    await page.mouse.move(box.x + box.width + 80, box.y - 60);  // slides off the button
    await page.waitForTimeout(1000);
    await page.mouse.up();
    ok(await pill.count() === 1 && await page.locator("#view h1", { hasText: "Road trip" }).count() === 1 && !deletes.length, "holding under 1 s (or sliding off) deletes nothing");
    ok(await page.locator("#side-pl a", { hasText: "Road trip" }).count() === 1, "the playlist is still in the sidebar");
    const t0 = hereMs();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.waitForFunction(() => location.hash === "#/discover", null, { timeout: 3000 });
    await page.mouse.up();
    ok(hereMs() - t0 >= 950, `a hold of 1 s hides it (after ${hereMs() - t0} ms)`);
    same(await names(), ["Late night"], "the playlist is gone from the sidebar at once");
    ok(/Deleted/.test(await page.locator("#toast").textContent()) && await page.locator("#toast button", { hasText: "Undo" }).isVisible(), "the toast says Deleted with an Undo button");
    ok(!deletes.length, "no DELETE has been sent yet");
    await shot("web-deleted-undo.png");
    await page.locator("#toast button", { hasText: "Undo" }).click();
    await page.waitForFunction(() => location.hash === "#/my/td-1");
    await page.locator("#view h1", { hasText: "Road trip" }).waitFor();
    same(await names(), ["Late night", "Road trip"], "Undo brings the playlist back");
    await page.waitForTimeout(5300);  // past the 5 s the first delete would have waited
    ok(!deletes.length, "after Undo the server is never asked to delete it");

    // A keyboard user can't hold easily: a plain Enter in the open pill confirms. Undo not pressed: after 5 s it is sent.
    await page.evaluate(() => { location.hash = "#/my/td-2"; });
    await page.locator("#view h1", { hasText: "Late night" }).waitFor();
    await away.focus();
    await page.keyboard.press("Enter");
    await page.keyboard.press("End");  // the menu's last item
    await page.keyboard.press("Enter");
    ok(await go.evaluate((el) => el === document.activeElement), "the red Delete has focus once the pill is open");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => location.hash === "#/discover");
    const t1 = hereMs();
    await page.waitForTimeout(4000);
    ok(!deletes.length, `still no DELETE 4 s in (${hereMs() - t1} ms)`);
    await page.waitForTimeout(1600);
    same(deletes, ["td-2"], "after 5 s with no Undo the server is asked to delete it, once");
    same(await names(), ["Road trip"], "and the sidebar still lists only Road trip");

    // 4. A token the server refuses (an agent) gets no playlist section, no + and no menu item.
    forbid = true;
    await page.goto(base + "/?agent#/library");  // a new URL: a real reload
    await row("Alpha").waitFor();
    await page.waitForFunction(() => document.body.classList.contains("no-playlists"));
    ok(!(await names()).length && !(await page.locator("#lib-add").isVisible()), "403: the sidebar has no playlists and no + button");
    ok(!(await row("Alpha").locator('button[title="Add to playlist"]').isVisible()), "403: the row + is hidden");
    ok(!(await page.locator("#np-add").isVisible()), "403: the bottom bar + is hidden");
    await row("Alpha").click({ button: "right" });
    ok(!(await menu()).includes("Add to playlist"), "403: no Add to playlist menu item");
    console.log("ALL OK");
  } finally {
    await browser.close();
    server.close();
  }
})().catch((e) => { console.error(e.message); process.exit(1); });
