// Drives the real web player (src/tapedeck/web) in headless Chromium against a stubbed /api/recap: the recap page is a
// big mint hero card (minutes as one number, the top artist beside it) with two ranked lists below, side by side on a
// wide screen and stacked on a phone. Needs playwright-core and a Chromium (PLAYWRIGHT_CORE, CHROMIUM_PATH);
// tests/test_web_recap.py skips without them. SHOTS_DIR=<dir> also saves web-recap.png and web-recap-390.png there.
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
    if (p === "/api/my/playlists") return send(res, 200, []);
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
  const SHOTS = process.env.SHOTS_DIR;
  const open = async (viewport) => {
    const ctx = await browser.newContext({ viewport });
    await ctx.addInitScript(() => localStorage.setItem("tapedeck.token", "t"));
    await ctx.clock.install({ time: new Date("2026-12-13T12:00:00") });  // "This month" is December 2026
    const page = await ctx.newPage();
    page.on("pageerror", (e) => { throw new Error("pageerror: " + e.message); });
    await page.goto(base + "/#/recap");
    await page.locator(".rc-hero").waitFor();
    await page.waitForFunction(() => [...document.querySelectorAll("#view img")].filter((i) => i.getBoundingClientRect().top < innerHeight).every((i) => i.complete && i.naturalWidth));  // lazy covers below the fold wait
    return page;
  };
  try {
    const page = await open({ width: 1440, height: 900 });
    const css = (sel, prop) => page.locator(sel).first().evaluate((el, p) => getComputedStyle(el)[p], prop);
    const text = (sel) => page.locator(sel).allTextContents();

    // The hero card.
    same(await text("#view h1"), ["Your recap"], "the page is called Your recap");
    same(await text(".rc-label"), ["December 2026"], "the hero shows the period");
    same(await text(".rc-big"), ["12,775"], "the minutes are one number with a thousands separator");
    same(await text(".rc-unit"), ["minutes listened"], "under it: minutes listened");
    same(await text(".rc-line"), ["That's 212 hr 55 min of music · 1,192 songs · 340 artists"], "and the sentence about hours, songs and artists");
    same([await css(".rc-hero", "borderRadius"), await css(".rc-hero", "paddingTop"), await css(".rc-hero", "paddingLeft")], ["16px", "32px", "32px"], "hero: 16px radius, 32px padding");
    ok(/linear-gradient\(135deg, rgb\(95, 212, 168\) 0%, rgb\(59, 179, 138\) 100%\)/.test(await css(".rc-hero", "backgroundImage")), "hero: the 135 degree mint gradient");
    same([await css(".rc-hero", "color"), await css(".rc-big", "fontSize"), await css(".rc-big", "lineHeight"), await css(".rc-big", "fontWeight")], ["rgb(6, 36, 26)", "160px", "150px", "600"], "ink text; number 160px / 150px, weight 600");
    same([await css(".rc-unit", "fontSize"), await css(".rc-unit", "lineHeight"), await css(".rc-line", "fontSize"), await css(".rc-label", "fontSize")], ["22px", "28px", "15px", "12.5px"], "unit 22/28, sentence 15px, label 12.5px");
    same(await text(".rc-top-l"), ["Your top artist"], "the top artist is labelled");
    same(await text(".rc-top-n"), ["Daft Punk"], "and named");
    const photo = await page.locator(".rc-photo").boundingBox();
    same([Math.round(photo.width), Math.round(photo.height), await css(".rc-photo", "borderRadius")], [232, 232, "50%"], "a 232px circle");
    same(await text(".rc-photo"), ["D"], "with the artist's initial when the data has no photo");
    ok(photo.x > 900, "on a wide screen the artist is on the right");

    // The two lists.
    same(await page.locator(".rc-h").evaluateAll((l) => l.map((x) => x.firstChild.textContent)), ["Your top artists", "Your top songs"], "two headed lists");
    ok((await text(".rc-when")).length === 2 && (await text(".rc-when")).every((w) => w.length > 0), "each list says which period it covers");
    same(await page.locator(".rc-list").evaluateAll((l) => l.map((x) => x.children.length)), [5, 5], "five rows in each");
    same(await page.locator(".rc-row").evaluateAll((l) => [...new Set(l.map((x) => Math.round(x.getBoundingClientRect().height)))]), [72], "every row is 72px tall");
    const [a, b] = await page.locator(".rc-list").evaluateAll((l) => l.map((x) => x.getBoundingClientRect().toJSON()));
    ok(a.top === b.top && a.right <= b.left, "the lists are side by side");
    same(await page.locator(".rc-no").evaluateAll((l) => l.slice(0, 3).map((x) => getComputedStyle(x).color)), ["rgb(95, 212, 168)", "rgb(154, 163, 173)", "rgb(154, 163, 173)"], "rank 1 is mint, the others in secondary text");
    same([await css(".rc-no", "fontSize"), await css(".rc-no", "fontWeight"), await css(".rc-no", "width")], ["56px", "600", "64px"], "rank: 56px semibold in a 64px column");
    same(await page.locator(".rc-art").evaluateAll((l) => [...new Set(l.map((x) => `${Math.round(x.getBoundingClientRect().width)} ${getComputedStyle(x).borderRadius}`))]), ["56 50%", "56 6px"], "56px pictures: round for artists, 6px radius for songs");
    same(await page.locator(".rc-list").nth(0).locator(".sub").allTextContents(), ["412 plays", "301 plays", "266 plays", "190 plays", "141 plays"], "artist rows say N plays");
    same(await page.locator(".rc-list").nth(1).locator(".sub").first().textContent(), "M83 · 212 plays", "song rows say Artist · N plays");
    ok(/^Busiest day: Sunday, .*6.*, 94 plays\.$/.test((await text(".recap-busy"))[0]), "the busiest day is shown below");
    ok(await page.locator(".rc-foot .btn", { hasText: "Save image" }).isVisible(), "and the Save image button");
    await shot(page, "web-recap.png");
    await page.setViewportSize({ width: 1440, height: 1100 });
    await shot(page, "web-recap-full.png");
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.locator(".rc-list").nth(1).locator(".rc-row").nth(2).click();
    await page.locator("#np-title", { hasText: "Redbone" }).waitFor();
    ok(true, "a song row plays that song");

    // Other periods: zero parts are skipped; nothing played gets its own words.
    same(await page.locator('select[aria-label="Pick a month"] option:not([hidden])').allTextContents(),
      ["This month", "November", "October", "September", "August", "July", "June", "May", "April", "March", "February", "January"],
      "the month menu: this month, then this year's earlier months");
    await page.locator('select[aria-label="Pick a month"]').selectOption("2026-11");
    await page.locator(".rc-label", { hasText: "November 2026" }).waitFor();
    same(await text(".rc-line"), ["That's 2 hr of music · 12 songs · 3 artists"], "zero minutes of the hour are skipped");
    await page.locator(".chip", { hasText: "This year" }).click();
    await page.locator(".rc-empty").waitFor();
    same(await text(".rc-empty"), ["Nothing played yet"], "no plays: Nothing played yet");
    same(await text(".rc-line"), ["Play a few songs and your month fills in here."], "and a hint");
    ok(!(await page.locator(".rc-list").count()) && !(await page.locator(".rc-big").count()), "with no lists and no number");
    await page.locator('select[aria-label="Pick a year"]').waitFor();
    same(await page.locator('select[aria-label="Pick a year"] option').allTextContents(), ["This year", "2025"], "two years of plays: the year is a menu");
    await page.locator('select[aria-label="Pick a year"]').selectOption("2025");
    await page.locator(".rc-label", { hasText: "2025" }).waitFor();
    ok(true, "picking 2025 shows 2025");
    await page.locator(".chip", { hasText: "This week" }).click();
    await page.locator(".rc-label", { hasText: "week" }).waitFor();
    ok(true, "This week asks for the week");
    await page.context().close();

    // A phone: the lists stack, the hero fits.
    const phone = await open({ width: 390, height: 844 });
    const lists = await phone.locator(".rc-list").evaluateAll((l) => l.map((x) => x.getBoundingClientRect().toJSON()));
    ok(lists[0].left === lists[1].left && lists[0].bottom <= lists[1].top, "on a phone the lists are stacked");
    const fit = await phone.evaluate(() => { const r = document.querySelector(".rc-big").getBoundingClientRect(), h = document.querySelector(".rc-hero").getBoundingClientRect(); return [r.right <= h.right, document.documentElement.scrollWidth <= innerWidth, document.querySelector("#view").scrollWidth <= document.querySelector("#view").clientWidth]; });
    same(fit, [true, true, true], "the big number fits inside the hero and nothing scrolls sideways");
    await shot(phone, "web-recap-390.png");
    console.log("ALL OK");
  } finally {
    await browser.close();
    server.close();
  }
})().catch((e) => { console.error(e.message); process.exit(1); });

async function shot(page, name) { if (process.env.SHOTS_DIR) await page.screenshot({ path: path.join(process.env.SHOTS_DIR, name) }); }
