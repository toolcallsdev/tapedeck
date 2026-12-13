// Drives the real web player (src/tapedeck/web) in headless Chromium against stubbed /api answers:
// the repeat button cycles Off, All, One and is saved; One replays the song, All wraps (no Autoplay) both ways.
// Needs playwright-core and a Chromium (PLAYWRIGHT_CORE, CHROMIUM_PATH); tests/test_web_repeat.py skips without them.
const http = require("node:http");
const { readFileSync, existsSync } = require("node:fs");
const path = require("node:path");

const web = path.resolve(process.env.WEB_DIR || path.join(__dirname, "../src/tapedeck/web"));
const { chromium } = require(process.env.PLAYWRIGHT_CORE);

// A 1.2 s silent mono WAV, so a song really plays and ends.
function wav(seconds = 1.2, rate = 8000) {
  const n = Math.floor(seconds * rate);
  const b = Buffer.alloc(44 + n * 2);
  b.write("RIFF", 0); b.writeUInt32LE(36 + n * 2, 4); b.write("WAVEfmt ", 8); b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22); b.writeUInt32LE(rate, 24); b.writeUInt32LE(rate * 2, 28);
  b.writeUInt16LE(2, 32); b.writeUInt16LE(16, 34); b.write("data", 36); b.writeUInt32LE(n * 2, 40);
  return b;
}
const SOUND = wav();
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2", ".png": "image/png", ".webmanifest": "application/manifest+json" };

const seen = [];
const autoplay = { delay: 0, items: [] };
const server = http.createServer((req, res) => {
  const url = new URL(req.url, "http://x");
  if (url.pathname.startsWith("/api/")) {
    seen.push(`${req.method} ${url.pathname}`);
    if (url.pathname.startsWith("/api/stream/")) {
      res.writeHead(200, { "Content-Type": "audio/wav", "Content-Length": SOUND.length, "Accept-Ranges": "none" });
      return res.end(SOUND);
    }
    res.writeHead(200, { "Content-Type": "application/json" });
    if (url.pathname.startsWith("/api/autoplay")) {  // a slow answer with songs in it, when a test asks for one
      return setTimeout(() => res.end(JSON.stringify(autoplay.items)), autoplay.delay);
    }
    const empty = url.pathname.startsWith("/api/jobs");
    return res.end(JSON.stringify(url.pathname === "/api/whoami" ? { scope: "owner", username: "t" } : empty ? [] : {}));
  }
  const file = path.join(web, url.pathname === "/" ? "index.html" : url.pathname);
  if (!file.startsWith(web) || !existsSync(file)) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
  res.end(readFileSync(file));
});

const song = (id) => ({ video_id: id.repeat(11).slice(0, 11), title: id.toUpperCase(), artists: [{ name: "X" }] });
const ok = (cond, msg) => { if (!cond) { throw new Error("FAIL: " + msg); } console.log("ok - " + msg); };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(page, expr, msg, ms = 6000) {
  const end = Date.now() + ms;
  while (Date.now() < end) { if (await page.evaluate(expr)) return console.log("ok - " + msg); await sleep(100); }
  throw new Error("FAIL (timeout): " + msg);
}

(async () => {
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const base = `http://127.0.0.1:${server.address().port}`;
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM_PATH || undefined,
    args: ["--autoplay-policy=no-user-gesture-required", "--mute-audio"],
  });
  try {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    await ctx.addInitScript(() => { if (!sessionStorage.getItem("seeded")) { localStorage.setItem("tapedeck.token", "t"); sessionStorage.setItem("seeded", "1"); } });
    const page = await ctx.newPage();
    page.on("pageerror", (e) => console.log("pageerror:", e.message));
    await page.goto(base + "/");
    await page.waitForFunction(() => typeof playList === "function");

    // 1. The button cycles Off, All, One, Off; the label and glyph change; the choice is saved.
    const state = () => page.evaluate(() => ({ mode: REPEAT, saved: localStorage.getItem("tapedeck.repeat"), label: document.querySelector("#repeat").getAttribute("aria-label"), glyph: document.querySelector("#repeat i").className, on: document.querySelector("#repeat").classList.contains("on") }));
    let s = await state();
    ok(s.mode === "off" && !s.on && s.glyph === "ph ph-repeat", "starts Off, grey, repeat glyph");
    await page.click("#repeat"); s = await state();
    ok(s.mode === "all" && s.saved === "all" && s.on && s.glyph === "ph ph-repeat" && /all/.test(s.label), "first press: All, accent, saved");
    await page.click("#repeat"); s = await state();
    ok(s.mode === "one" && s.saved === "one" && s.on && s.glyph === "ph ph-repeat-once" && /this song/.test(s.label), "second press: One, repeat-once glyph, saved");
    await page.click("#repeat"); s = await state();
    ok(s.mode === "off" && s.saved === "off" && !s.on, "third press: Off again");

    // 2. One: the song that ends plays again (index unchanged), counted as a new listen.
    await page.click("#repeat"); await page.click("#repeat");  // One
    seen.length = 0;
    await page.evaluate((l) => playList(l, 1), [song("a"), song("b"), song("c")]);
    await until(page, "P.i === 1 && !audio.paused && audio.currentTime > 0.2", "song B plays");
    await until(page, "audio.currentTime > 1.0", "song B is near its end");
    await until(page, "P.i === 1 && !audio.paused && audio.currentTime < 0.9 && P.sentFinish === false", "One: B ended and plays again from the start");
    ok((await page.evaluate(() => P.i)) === 1, "One: still on B");
    ok(seen.filter((r) => r === "POST /api/events").length >= 3, "One: play, finish and a second play were reported");
    ok((await page.evaluate(() => { next(); return P.i; })) === 2, "One: Next still moves on");

    // 3. All: after the last song the first one plays, and Autoplay is never asked.
    await page.click("#repeat");  // Off
    await page.click("#repeat");  // All
    ok((await state()).mode === "all", "back to All");
    seen.length = 0;
    await page.evaluate((l) => playList(l, 2), [song("a"), song("b"), song("c")]);
    await until(page, "P.i === 2 && audio.currentTime > 1.0", "C (the last) is near its end");
    await until(page, "P.i === 0 && !audio.paused", "All: the last song ended and the first plays");
    ok(!seen.some((r) => r.startsWith("GET /api/autoplay")), "All: Autoplay was not asked for more songs");
    await page.evaluate(() => { audio.currentTime = 0; });
    ok((await page.evaluate(() => { prev(); return P.i; })) === 2, "All: Previous on the first song goes to the last");
    ok((await page.evaluate(() => { next(); return P.i; })) === 0, "All: Next on the last song goes to the first");

    // 4. Off: the end of the queue asks Autoplay, as before.
    await page.click("#repeat"); await page.click("#repeat");  // One, then Off
    ok((await state()).mode === "off", "back to Off");
    seen.length = 0;
    await page.evaluate((l) => playList(l, 2), [song("a"), song("b"), song("c")]);
    await until(page, "P.i === 2 && audio.currentTime > 1.0", "C is near its end again");
    await sleep(900);
    ok(seen.some((r) => r.startsWith("GET /api/autoplay")), "Off: Autoplay is asked at the end");
    ok((await page.evaluate(() => P.i)) === 2 && (await page.evaluate(() => audio.paused)), "Off: nothing came back, so it stops on the last song");

    // 5. The choice survives a reload.
    await page.click("#repeat");  // All
    await page.reload();
    await page.waitForFunction(() => typeof REPEAT === "string");
    s = await state();
    ok(s.mode === "all" && s.on && /all/.test(s.label), "after a reload the button still says All");

    // 6. The full-screen and phone players have the button too.
    ok((await page.evaluate(() => ["#fs-repeat", "#pnp-repeat", "#ps-repeat"].every((q) => document.querySelector(q) && document.querySelector(q).classList.contains("on")))), "the full-screen and phone repeat buttons show the same state");
    // 7. Autoplay already asked when All is switched on: its picks are dropped, the queue is not grown.
    const setMode = (m) => page.evaluate((m) => { while (REPEAT !== m) cycleRepeat(); }, m);
    await setMode("off");
    autoplay.delay = 1500; autoplay.items = [song("x"), song("y")];
    await page.evaluate((l) => playList(l, 2), [song("a"), song("b"), song("c")]);
    await until(page, "P.fetching === true", "Off: Autoplay was asked and has not answered yet");
    await setMode("all");  // while the answer is on its way
    await until(page, "P.fetching === false", "the slow Autoplay answer arrived");
    ok((await page.evaluate(() => P.queue.length)) === 3, "All: the late Autoplay picks were not added to the queue");
    autoplay.delay = 0; autoplay.items = [];

    // 8. Removing the last, playing song under All goes to the first; Autoplay is not asked.
    await page.evaluate((l) => playList(l, 2), [song("a"), song("b"), song("c")]);
    await until(page, "P.i === 2 && !audio.paused", "C plays");
    seen.length = 0;
    await page.evaluate(() => removeFromQueue(2));
    await until(page, "P.i === 0 && P.queue.length === 2 && !audio.paused", "All: after removing the last song the first plays");
    ok(!seen.some((r) => r.startsWith("GET /api/autoplay")), "All: removing the last song did not ask Autoplay");

    // 9. A sleep timer set for the end of the song wins over One and over All: the song ends and the music stops.
    for (const mode of ["one", "all"]) {
      await setMode(mode);
      await page.evaluate((l) => playList(l, 0), [song("a"), song("b")]);
      await until(page, "P.i === 0 && !audio.paused && audio.currentTime > 0.1", `${mode}: A plays`);
      await page.evaluate(() => setSleep("end"));
      await until(page, "audio.paused", `${mode}: the song ended and the sleep timer stopped it`);
      await sleep(400);
      ok((await page.evaluate(() => P.i === 0 && audio.paused && SLEEP.endOfSong === false)), `${mode}: it stayed on A, stopped, with the timer spent`);
    }

    // 10. A bad saved value falls back to Off.
    for (const bad of ["bogus", "", "ALL", "constructor", "__proto__", "[object Object]"]) {
      await page.evaluate((v) => localStorage.setItem("tapedeck.repeat", v), bad);
      await page.reload();
      await page.waitForFunction(() => typeof REPEAT === "string");
      ok((await state()).mode === "off", `saved "${bad}" reads as Off`);
    }
    await page.evaluate(() => localStorage.removeItem("tapedeck.repeat"));

    // 11. Every repeat glyph draws pixels (the button looks different with its icon hidden), in every mode.
    const draws = async (loc) => {
      // Slide-ups and fades finish first, so both pictures show the settled button.
      await page.evaluate(() => Promise.all(document.getAnimations().filter((a) => a.effect.getComputedTiming().iterations !== Infinity).map((a) => a.finished.catch(() => {}))));
      await sleep(150);
      const withIcon = await loc.screenshot();
      await loc.evaluate((b) => { b.querySelector("i").style.visibility = "hidden"; });
      const without = await loc.screenshot();
      await loc.evaluate((b) => { b.querySelector("i").style.visibility = ""; });
      return !withIcon.equals(without);
    };
    await page.reload();
    await page.waitForFunction(() => typeof playList === "function");
    for (const mode of ["all", "one"]) {
      await setMode(mode);
      ok(await draws(page.locator("#repeat")), `dock: the ${mode} glyph draws pixels`);
    }

    // 12. The phone: the glyphs draw at phone size and Next never touches Repeat, with Play centred.
    // A "No lyrics" toast can sit over the transport for a few seconds; it is not what is being measured.
    await page.addStyleTag({ content: "#toast { display: none !important; }" });
    for (const [w, h] of [[390, 844], [375, 667], [360, 640]]) {
      await page.setViewportSize({ width: w, height: h });
      await page.evaluate((l) => playList(l, 0), [song("a"), song("b")]);
      await until(page, "P.i === 0 && !audio.paused", `${w}x${h}: A plays`);
      await page.evaluate(() => { pOpenNow(); });
      await until(page, "!pnp.hidden", `${w}x${h}: Now Playing is open`);
      for (const [pre, root] of [["pnp", "#pnp"], ["ps", "#psheet"]]) {
        if (pre === "ps") {  // the sheet covers Now Playing, so it is checked second
          await page.evaluate(() => { pOpenSheet("queue"); });
          await until(page, "!psheet.hidden", `${w}x${h}: the Up next sheet is open`);
        }
        await sleep(500);  // the slide-up is done
        for (const mode of ["all", "one"]) {
          await setMode(mode);
          ok(await draws(page.locator(`#${pre}-repeat`)), `${w}x${h} ${pre}: the ${mode} glyph draws pixels`);
        }
        const r = await page.evaluate(([pre, root]) => {
          const box = (q) => { const b = document.querySelector(q).getBoundingClientRect(); return { l: b.left, r: b.right, c: (b.left + b.right) / 2 }; };
          return { prev: box(`#${pre}-prev`), play: box(`#${pre}-toggle`), next: box(`#${pre}-next`), rep: box(`#${pre}-repeat`), row: box(`${root} .p-tp`) };
        }, [pre, root]);
        ok(r.prev.r <= r.play.l && r.play.r <= r.next.l, `${w}x${h} ${pre}: Previous, Play and Next do not overlap`);
        ok(r.next.r <= r.rep.l, `${w}x${h} ${pre}: Next ends (${r.next.r.toFixed(1)}) before Repeat starts (${r.rep.l.toFixed(1)})`);
        ok(r.rep.r <= r.row.r + 0.5 && r.prev.l >= r.row.l - 0.5, `${w}x${h} ${pre}: the row fits inside its box`);
        ok(Math.abs(r.play.c - r.row.c) <= 1, `${w}x${h} ${pre}: Play stays centred`);
      }
      await page.evaluate(() => pCloseAll());
    }
    console.log("ALL OK");
  } finally {
    await browser.close();
    server.close();
  }
})().catch((e) => { console.error(e.message); process.exit(1); });
