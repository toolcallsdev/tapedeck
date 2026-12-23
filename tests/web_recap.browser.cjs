// Drives the real web player (src/tapedeck/web) in headless Chromium against a stubbed /api/recap: Profile shows Wrapped as
// a row of story cards for a week, a month or a year; a card opens the story, which goes on by itself, by a press, by the
// arrow keys, and saves a card as a picture; the lists under it play songs and the playlists open. Needs playwright-core and
// a Chromium (PLAYWRIGHT_CORE, CHROMIUM_PATH); tests/test_web_recap.py skips without them. SHOTS_DIR=<dir> saves pictures.
const http = require("node:http");
const { readFileSync, existsSync } = require("node:fs");
const path = require("node:path");

const web = path.resolve(process.env.WEB_DIR || path.join(__dirname, "../src/tapedeck/web"));
const { chromium } = require(process.env.PLAYWRIGHT_CORE);
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2", ".png": "image/png", ".webmanifest": "application/manifest+json" };

const HUES = [160, 25, 265, 200, 330, 90];
const art = (n) => `<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300"><rect width="300" height="300" fill="hsl(${HUES[n % 6]} 45% 38%)"/><circle cx="150" cy="150" r="70" fill="hsl(${HUES[n % 6]} 55% 62%)"/></svg>`;
const songs = [["Midnight City", "M83", 212], ["Blinding Lights", "The Weeknd", 187], ["Redbone", "Childish Gambino", 164], ["Electric Feel", "MGMT", 141], ["Instant Crush", "Daft Punk, Julian Casablancas", 118]];
const RECAP = {
  "2026-12": {
    period: "2026-12", label: "December 2026", plays: 2150, songs: 1192, artists: 340, minutes: 12775, untimed: 0,
    top_songs: songs.map(([title, artist, plays], k) => ({ video_id: String(k).repeat(11), title, artist, cover: `https://img.example/${k}`, plays })),
    top_artists: [["Daft Punk", 412], ["The Weeknd", 301], ["M83", 266], ["Childish Gambino", 190], ["MGMT", 141]].map(([name, plays]) => ({ name, plays })),
    busiest_day: { date: "2026-12-06", plays: 94 },
  },
  "2026-11": { period: "2026-11", label: "November 2026", plays: 40, songs: 12, artists: 3, minutes: 120, untimed: 0, top_songs: [], top_artists: [{ name: "M83", plays: 20 }], busiest_day: { date: "2026-11-02", plays: 9 } },
  "2026-10": { period: "2026-10", label: "October 2026", plays: 0, songs: 0, artists: 0, minutes: 0, untimed: 0, top_songs: [], top_artists: [], busiest_day: null },
};
let linked = false;  // whether this account is connected to the Backrooms
const send = (res, code, body) => { res.writeHead(code, { "Content-Type": "application/json" }); res.end(JSON.stringify(body)); };
const server = http.createServer((req, res) => {
  const url = new URL(req.url, "http://x");
  const p = url.pathname;
  if (p.startsWith("/api/")) {
    if (p === "/api/whoami") return send(res, 200, { scope: "owner", username: "t" });
    if (p === "/api/cover") { res.writeHead(200, { "Content-Type": "image/svg+xml" }); return res.end(art(Number(url.searchParams.get("u").slice(-1)))); }
    if (p === "/api/recap") {
      const want = url.searchParams.get("period");
      // "This month" is 2026-12 only when the browser clock says so; the test pins the clock to 13 December 2026.
      const r = RECAP[want] || { ...RECAP["2026-10"], period: want, label: want };
      // Spotify history from 2025 imported: the server's `years` then holds two years, so the year becomes a menu.
      return send(res, 200, want === "2026" ? { ...r, years: [2026, 2025] } : r);
    }
    if (p === "/api/my/playlists") return send(res, 200, [{ id: "td-1", name: "Road trip", created: 1, count: 1 }]);
    if (p === "/api/my/playlists/td-1") return send(res, 200, { id: "td-1", name: "Road trip", state: "ready", items: [{ id: 1, track: { video_id: "0".repeat(11), title: "Midnight City", artists: ["M83"], duration: 240 } }] });
    if (p === "/api/backrooms") return send(res, 200, { connected: linked, username: linked ? "tess" : null, paused: false });
    if (p === "/api/feed") return send(res, 200, { shelves: [] });
    if (p === "/api/profile") return send(res, 200, { account: "owner", display_name: "Tess", role: "owner", avatar: null, stats: { streak_days: 3, downloads: 0 }, top_artists: [], playlist_count: 1, playlists: [{ id: "td-1", name: "Road trip", count: 1, covers: [] }], recent: [] });
    return send(res, 200, p.startsWith("/api/jobs") ? [] : {});
  }
  const file = path.join(web, p === "/" ? "index.html" : p);
  if (!file.startsWith(web) || !existsSync(file)) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
  res.end(readFileSync(file));
});

const ok = (cond, msg) => { if (!cond) { throw new Error("FAIL: " + msg); } console.log("ok - " + msg); };
const same = (got, want, msg) => ok(JSON.stringify(got) === JSON.stringify(want), `${msg} (got ${JSON.stringify(got)})`);
const SHOTS = process.env.SHOTS_DIR;
const shot = async (page, name) => { if (SHOTS) await page.screenshot({ path: path.join(SHOTS, name) }); };

(async () => {
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const base = `http://127.0.0.1:${server.address().port}`;
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || undefined, args: ["--mute-audio"] });
  const errors = [];
  const open = async (viewport, more = {}) => {
    const ctx = await browser.newContext({ viewport, acceptDownloads: true, ...more });
    await ctx.addInitScript(() => localStorage.setItem("tapedeck.token", "t"));
    await ctx.clock.setFixedTime(new Date("2026-12-13T12:00:00"));  // "This month" is December 2026
    const page = await ctx.newPage();
    page.on("pageerror", (e) => errors.push(e.message));
    await page.goto(base + "/#/recap");  // the old address still leads to it
    await page.locator(".story-card").first().waitFor();
    return page;
  };
  try {
    const page = await open({ width: 1440, height: 900 });
    const cards = () => page.locator(".story-card b").allTextContents().then((l) => l.map((t) => t.replace("\n", " ")));
    const menu = async (chip) => { await page.locator(".periods .pill", { hasText: chip }).click(); return page.locator("#menu button").allTextContents(); };

    // The row of story cards, and the lists under it.
    same(await cards(), ["Minutes listened", "Your top artist", "Top five artists", "Top five songs", "The whole story"], "Wrapped is five story cards");
    same(await page.locator(".story-card").evaluateAll((l) => l.map((x) => [x.offsetWidth, x.offsetHeight, x.classList.contains("dark")])), [[232, 232, true], [232, 232, false], [232, 232, true], [232, 232, false], [232, 232, false]], "232 px squares on dark and off-white paper");
    ok(await page.evaluate(() => document.fonts.load('900 23px "Archivo Expanded"').then((f) => f.length === 1)), "in Archivo Expanded Black");
    same(await page.locator(".listed .song .ttl").allTextContents(), RECAP["2026-12"].top_songs.map((s) => s.title), "your top songs are listed");
    same(await page.locator(".listed .song > .time").first().textContent(), "212 plays", "with how often you played them");
    await page.locator(".listed .song").nth(2).click();
    await page.locator("#np-title", { hasText: "Redbone" }).waitFor();
    ok(true, "a song row plays that song");
    await shot(page, "web-profile.png");

    // The story: it goes on by itself, by a press, by the keys; it stops while it is held.
    await page.locator(".story-card").first().click();
    const story = page.locator(".story"), at = () => page.evaluate(() => story && story.i);
    await story.waitFor();
    for (let k = 0; k < 6; k++) await page.keyboard.press("Tab");
    ok(await page.evaluate(() => document.querySelector("#story").contains(document.activeElement) && $("#app").getAttribute("aria-hidden") === "true"), "Tab stays inside the story, and the page behind it is hidden from screen readers");
    ok(/You listened for 12,775 minutes. That's 8 days and 20 hours./.test(await story.locator("canvas").getAttribute("aria-label")), "a screen reader hears what the card says");
    const size = await story.evaluate((el) => el.offsetWidth / el.offsetHeight);
    ok(Math.abs(size - 393 / 700) < 0.01, "the card keeps its shape");
    const ink = () => page.evaluate(() => { const c = document.querySelector(".story canvas"), d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data; let n = 0; for (let k = 0; k < d.length; k += 4) if (d[k] === 0x9a && d[k + 1] === 0x8c && d[k + 2] === 0xff) n++; return n; });
    await page.waitForTimeout(2200);
    ok(await ink() > 5000, "the number is drawn in violet");
    await shot(page, "web-story.png");
    await page.keyboard.press("ArrowRight");
    ok(await at() === 1, "the right arrow key goes on");
    await page.keyboard.press("ArrowLeft");
    ok(await at() === 0, "the left one goes back");
    const box = await story.boundingBox();
    await page.mouse.click(box.x + box.width * 0.7, box.y + box.height / 2);
    ok(await at() === 1, "a press on the card goes on");
    await page.mouse.click(box.x + box.width * 0.1, box.y + box.height / 2);
    ok(await at() === 0, "a press on its left third goes back");
    await page.mouse.move(box.x + box.width * 0.7, box.y + box.height / 2);
    await page.mouse.down();
    const t0 = await page.evaluate(() => story.t);
    await page.waitForTimeout(700);
    ok(await page.evaluate(() => story.t) - t0 < 0.1 && await at() === 0, "it waits while it is held");
    await page.mouse.up();
    ok(await at() === 0, "and letting go of a long hold does not turn the card");
    await page.evaluate(() => { story.t = 6.8; });
    await page.waitForFunction(() => story.i === 1);
    ok(true, "after 7 seconds the next card comes by itself");
    for (const k of [0, 1, 2, 3, 4]) {
      await page.evaluate((i) => { closeStory(); document.querySelectorAll(".story-card")[i].click(); }, k);
      ok(await story.evaluate((el) => el.querySelector("canvas").offsetWidth === el.clientWidth && el.querySelector("canvas").offsetHeight === el.clientHeight), `card ${k + 1} fills its frame`);
    }
    await page.evaluate(() => { closeStory(); document.querySelectorAll(".story-card")[1].click(); });
    same(await page.locator(".story-acts button").allTextContents(), ["Save picture"], "without the Backrooms there is one button");
    const [file] = await Promise.all([page.waitForEvent("download"), page.locator(".story-save").click()]);
    ok(file.suggestedFilename() === "tapedeck-wrapped-2026-12-artist.png", "Save picture downloads the card that is up");
    await page.locator(".story-save", { hasText: "Saved to your downloads" }).waitFor();
    await page.keyboard.press("ArrowRight");
    same(await page.locator(".story-save").textContent(), "Save picture", "it says where it went, until the next card");
    const png = readFileSync(await file.path());
    same([png.readUInt32BE(16), png.readUInt32BE(20)], [1080, 1924], "as a picture 1080 wide");
    await page.keyboard.press("Escape");
    ok(!(await story.count()) && !(await page.evaluate(() => $("#app").hasAttribute("aria-hidden"))), "Escape closes the story");

    // Connected to the Backrooms: the card goes to the clipboard as a picture, then the story page opens in a new tab.
    linked = true;
    const withRooms = await open({ width: 1280, height: 720 });
    const ctx = withRooms.context();
    await ctx.grantPermissions(["clipboard-read", "clipboard-write"], { origin: base });
    await ctx.route("https://thebackrooms.app/**", (r) => r.fulfill({ contentType: "text/html", body: "<title>rooms</title>" }));
    await withRooms.waitForFunction(() => SOCIAL.link && SOCIAL.link.connected);
    await withRooms.locator(".story-card").nth(3).click();
    const acts = withRooms.locator(".story-acts button");
    same(await acts.allTextContents(), ["Save picture", "Add to Backrooms story"], "connected, there are two");
    const line = await acts.evaluateAll((l) => { const c = document.querySelector(".story").getBoundingClientRect(), r = l.map((b) => b.getBoundingClientRect()); return [r[0].top === r[1].top, r[0].left > c.left && r[1].right < c.right]; });
    same(line, [true, true], "side by side, inside the card");
    const [rooms] = await Promise.all([ctx.waitForEvent("page"), acts.nth(1).click()]);
    await rooms.waitForLoadState();
    same(rooms.url(), "https://thebackrooms.app/?story=card", "the Backrooms' story page opens");
    await withRooms.waitForTimeout(300);
    same(ctx.pages().length, 2, "once");
    ok(await rooms.evaluate(() => window.opener === null), "which can't reach back into this page");
    await withRooms.locator("#toast", { hasText: "Copied. Press Paste in the Backrooms." }).waitFor();
    await rooms.close();
    await withRooms.bringToFront();
    const pasted = await withRooms.evaluate(async () => { const [item] = await navigator.clipboard.read(), b = await item.getType("image/png"), i = await createImageBitmap(b); return [item.types, i.width, i.height]; });
    same(pasted, [["image/png"], 1080, 1924], "with the card on the clipboard");
    // Where the browser has no clipboard for pictures (plain http on the home network): the file, and words that fit.
    await withRooms.evaluate(() => Object.defineProperty(navigator, "clipboard", { value: undefined, configurable: true }));
    const [saved, rooms2] = await Promise.all([withRooms.waitForEvent("download"), ctx.waitForEvent("page"), acts.nth(1).click()]);
    ok(saved.suggestedFilename().endsWith("-songs.png") && rooms2.url().includes("thebackrooms.app"), "without one the picture is downloaded");
    await withRooms.locator("#toast", { hasText: "it is in your downloads" }).waitFor();
    await ctx.close();
    linked = false;

    // Other periods: only the cards a period can fill; nothing played gets its own words.
    same(await menu("This month"), ["This month", "November", "October", "September", "August", "July", "June", "May", "April", "March", "February", "January"], "the month menu: this month, then this year's earlier months");
    await page.locator("#menu button", { hasText: "November" }).click();
    await page.waitForFunction(() => document.querySelectorAll(".story-card").length === 3);
    same(await cards(), ["Minutes listened", "Your top artist", "The whole story"], "a month with one artist and no songs has three cards");
    await page.locator(".periods .pill", { hasText: "This year" }).click();
    await page.locator("#wrapped", { hasText: "Play a few songs and your year fills in here." }).waitFor();
    ok(!(await page.locator(".story-card").count()), "a year with nothing played says so");
    same(await menu("This year"), ["This year", "2025"], "two years of plays: the year is a menu");
    await page.locator("#menu button", { hasText: "2025" }).click();
    await page.locator(".periods .pill", { hasText: "2025" }).waitFor();
    ok(true, "picking 2025 shows 2025");

    // Your playlists: a press opens one.
    await page.locator(".card", { hasText: "Road trip" }).click();
    await page.locator("#view h1", { hasText: "Road trip" }).waitFor();
    ok(true, "a playlist on Profile opens when pressed");
    await page.context().close();

    // A phone: the story fills the screen, and nothing scrolls sideways.
    const phone = await open({ width: 390, height: 844 });
    ok(await phone.evaluate(() => view.scrollWidth <= view.clientWidth), "on a phone nothing scrolls sideways");
    await phone.locator(".story-card").first().click();
    ok(await phone.locator(".story").evaluate((el) => el.offsetWidth) === 390, "and the story is as wide as the screen");
    same(await phone.evaluate(() => [...document.querySelectorAll("#story, #story button")].filter((n) => getComputedStyle(n).outlineStyle !== "none").length), 0, "with no ring round its close button after a press");
    await phone.waitForTimeout(2200);
    await shot(phone, "web-story-390.png");
    await phone.context().close();

    // With less motion asked for the story waits to be turned by hand, and every card is complete at once.
    const still = await open({ width: 1280, height: 720 }, { reducedMotion: "reduce" });
    await still.locator(".story-card").first().click();
    await still.waitForTimeout(600);
    ok(await still.evaluate(() => story.t === 0 && story.i === 0), "with reduced motion the story does not run by itself");
    same(errors, [], "no script errors");
    console.log("ALL OK");
  } finally {
    await browser.close();
    server.close();
  }
})().catch((e) => { console.error(errorsOf(e)); process.exit(1); });
function errorsOf(e) { return e.stack || e.message; }
