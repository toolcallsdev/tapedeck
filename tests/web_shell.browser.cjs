// Drives the web player's shell in headless Chromium against stubbed answers: Home and its shelves, the queue in the right
// panel, the slider, tabs and heart as they move, shuffle, Back with the height kept, live search, menus by keyboard, the
// library that folds, and the phone's bars. Needs playwright-core and a Chromium (PLAYWRIGHT_CORE, CHROMIUM_PATH);
// tests/test_web_shell.py skips without them.
const http = require("node:http");
const { readFileSync, existsSync } = require("node:fs");
const path = require("node:path");

const web = path.resolve(process.env.WEB_DIR || path.join(__dirname, "../src/tapedeck/web"));
// WebKit (Safari's engine) runs it too: BROWSER=webkit, with CHROMIUM_PATH at Playwright's webkit pw_run.sh.
const engine = process.env.BROWSER || "chromium", { [engine]: chromium } = require(process.env.PLAYWRIGHT_CORE);
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2", ".png": "image/png", ".webmanifest": "application/manifest+json" };

function wav(seconds, rate = 8000) {  // silence, so a song really plays (16 bit: Safari's engine plays no 8 bit sound)
  const n = Math.floor(seconds * rate), b = Buffer.alloc(44 + n * 2);
  b.write("RIFF", 0); b.writeUInt32LE(36 + n * 2, 4); b.write("WAVEfmt ", 8); b.writeUInt32LE(16, 16); b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22);
  b.writeUInt32LE(rate, 24); b.writeUInt32LE(rate * 2, 28); b.writeUInt16LE(2, 32); b.writeUInt16LE(16, 34); b.write("data", 36); b.writeUInt32LE(n * 2, 40);
  return b;
}
const SOUND = wav(200);
const song = (n, name = `Song ${n}`) => ({ kind: "song", video_id: `vid${String(n).padStart(8, "0")}`, title: name, artists: ["Night Drive"], artist_id: "UC1", album: "One", album_id: "MPRE1", duration: 200, cover: `https://img.example/${n % 4}` });
const SONGS = Array.from({ length: 40 }, (_, n) => song(n));
const HUES = ["#c33", "#3a3", "#33c", "#777"];
const seen = [];
let likes = [SONGS[3]];
const send = (res, body, code = 200) => { res.writeHead(code, { "Content-Type": "application/json" }); res.end(JSON.stringify(body)); };
const API = {
  "/api/whoami": () => ({ scope: "owner", role: "owner", username: "t", display_name: "Tess" }),
  "/api/feed": () => ({ shelves: [{ id: "genius-mix", title: "Quick picks", subtitle: "Picked for you", items: SONGS.slice(0, 12) }, { id: "mix-UC1", title: "Night Drive Mix", subtitle: "Night Drive and artists like them", items: SONGS.slice(5, 25) },
    { id: "listen-again", title: "Listen again", subtitle: "", items: SONGS.slice(10, 30) }, ...[1, 2, 3].map((n) => ({ id: `s${n}`, title: `Shelf ${n}`, subtitle: "", items: SONGS.slice(n, n + 12) }))] }),
  "/api/likes": () => likes, "/api/library": () => [], "/api/jobs": () => [], "/api/my/playlists": () => [{ id: "td-1", name: "Road trip", created: 1, count: 2 }],
  "/api/my/playlists/td-1": () => ({ id: "td-1", name: "Road trip", items: SONGS.slice(0, 2).map((track, n) => ({ id: n, track })) }), "/api/social/shared/AbC": () => ({ mine: true, playlist_id: "td-1" }),
  "/api/profile": () => ({ playlists: [{ id: "td-1", name: "Road trip", count: 2, covers: [] }], top_artists: [{ name: "Night Drive", artist_id: "UC1", cover: "https://img.example/1" }] }),
  "/api/album/MPRE1": () => ({ title: "One", artists: ["Night Drive"], year: "2026", cover: "https://img.example/1", tracks: SONGS }),
  "/api/search": (u) => ({ songs: SONGS.slice(0, 5).map((t) => ({ ...t, title: `${u.searchParams.get("q")} ${t.title}` })), albums: [], artists: [{ kind: "artist", title: "Night Drive", artist_id: "UC1", artists: [] }], playlists: [] }),
};
const server = http.createServer((req, res) => {
  const url = new URL(req.url, "http://x"), p = url.pathname;
  if (p.startsWith("/api/")) {
    seen.push(`${req.method} ${p}${p === "/api/search" ? `?q=${url.searchParams.get("q")}` : ""}`);
    if (p.startsWith("/api/stream/")) {
      const [, a, z] = /bytes=(\d+)-(\d*)/.exec(req.headers.range || "bytes=0-"), from = Number(a), to = z ? Math.min(Number(z), SOUND.length - 1) : SOUND.length - 1;
      res.writeHead(206, { "Content-Type": "audio/wav", "Accept-Ranges": "bytes", "Content-Range": `bytes ${from}-${to}/${SOUND.length}`, "Content-Length": to - from + 1 });
      return res.end(SOUND.subarray(from, to + 1));
    }
    if (p === "/api/cover") { res.writeHead(200, { "Content-Type": "image/svg+xml" }); return res.end(`<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300"><rect width="300" height="300" fill="${HUES[url.searchParams.get("u").slice(-1)]}"/></svg>`); }
    return API[p] ? send(res, API[p](url)) : send(res, p.startsWith("/api/autoplay") ? [] : {});
  }
  const file = path.join(web, p === "/" ? "index.html" : p);
  if (!file.startsWith(web) || !existsSync(file)) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
  res.end(readFileSync(file));
});
const ok = (cond, msg) => { if (!cond) throw new Error("FAIL: " + msg); console.log("ok - " + msg); };
const same = (got, want, msg) => ok(JSON.stringify(got) === JSON.stringify(want), `${msg} (got ${JSON.stringify(got)})`);

(async () => {
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const base = `http://127.0.0.1:${server.address().port}`, errors = [];
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || undefined, args: engine === "chromium" ? ["--autoplay-policy=no-user-gesture-required", "--mute-audio"] : [] });
  const open = async (size, more = {}, hash = "") => {
    const ctx = await browser.newContext({ viewport: size, serviceWorkers: "block", ...more });
    await ctx.addInitScript(() => { if (!sessionStorage.getItem("seeded")) { localStorage.setItem("tapedeck.token", "t"); localStorage.setItem("tapedeck.shortcuts-shown", "1"); sessionStorage.setItem("seeded", "1"); } });
    const page = await ctx.newPage();
    page.on("pageerror", (e) => errors.push(e.message));
    await page.goto(base + "/" + hash);
    return page;
  };
  // Reads fn() on every frame for ms.
  const film = (page, fn, ms) => page.evaluate(([f, t]) => new Promise((done) => { const read = eval(f), out = [], end = performance.now() + t; const step = () => { out.push(read()); if (performance.now() < end) requestAnimationFrame(step); else done(out); }; requestAnimationFrame(step); }), [String(fn), ms]);
  const settle = (page) => page.waitForFunction(() => !moving.size);
  try {
    const page = await open({ width: 1440, height: 900 });
    await page.locator("#view .shelf .card").first().waitFor();

    // Home: greeting, shortcuts, one row of mixes, quick picks, then shelves.
    ok(/^Good (morning|afternoon|evening)$/.test(await page.locator("#view h1").textContent()), "Home greets you");
    same(await page.locator("#view h2").allTextContents(), ["Made for you", "Quick picks", "Listen again", "Shelf 1", "Shelf 2", "Shelf 3"], "the mixes are one row of cards, not a shelf each");
    await page.locator("#tiles b", { hasText: "Road trip" }).waitFor();
    same(await page.locator("#tiles b").allTextContents(), ["Liked Songs", "Road trip", "Night Drive Mix"], "shortcuts: Liked Songs, a playlist, a mix");
    const shelf = page.locator(".shelf", { hasText: "Listen again" });
    same(await shelf.locator(".card").first().evaluate((c) => [c.querySelector(".art").offsetWidth, c.querySelector(".art").offsetHeight, c.offsetWidth]), [160, 160, 184], "a song's card has a 160 px cover");
    ok(await shelf.locator(".car-go.r").evaluate((b) => getComputedStyle(b).opacity) === "0", "a shelf's arrows are hidden");
    await shelf.locator(".row").hover();
    await page.waitForFunction(() => getComputedStyle(document.querySelectorAll(".shelf .car-go.r")[1]).opacity === "1");
    await shelf.locator(".car-go.r").click();
    await settle(page);
    const [x, pitch] = await shelf.locator(".row").evaluate((r) => [r.scrollLeft, r.children[1].offsetLeft - r.children[0].offsetLeft]);
    ok(x > 4 * pitch && Math.abs(x / pitch - Math.round(x / pitch)) < 0.02, `the arrow glides on by whole cards (${(x / pitch).toFixed(2)})`);

    // A card's play button plays from it; the mix's button turns into Pause.
    await page.locator(".card", { hasText: "Night Drive Mix" }).hover();
    await page.locator(".card", { hasText: "Night Drive Mix" }).locator(".play").click();
    await page.waitForFunction(() => !audio.paused && audio.currentTime > 0.1);
    same(await page.evaluate(() => [P.from, P.queue.length]), ["Night Drive Mix", 20], "a mix plays from its card");
    ok(await page.locator(".card", { hasText: "Night Drive Mix" }).locator(".play.playing").count() === 1 && await page.locator("#tiles .play.playing").count() === 1, "its card and its shortcut both show Pause");

    // The slider: a press on the track glides the thumb there and it swells to 19 px; a drag is under the pointer.
    const vol = await page.locator("#volume").boundingBox(), y = vol.y + vol.height / 2;
    const thumb = "() => { const b = document.querySelector('.extras .sl-thumb').getBoundingClientRect(); return [b.left + b.width / 2, b.height, b.width]; }";
    await page.evaluate(() => { audio.volume = 0.1; });
    await settle(page);
    const gliding = film(page, thumb, 450);
    await page.mouse.move(vol.x + vol.width * 0.9, y);
    await page.mouse.down();
    const seenAt = await gliding, to = vol.x + 8 + (vol.width - 16) * (await page.evaluate(() => audio.volume));
    ok(seenAt.some(([c]) => c > seenAt[0][0] + 8 && c < to - 8), "a press on the track glides the thumb there");
    ok(Math.abs(seenAt.at(-1)[0] - to) < 1, "and it lands under the pointer");
    ok(Math.abs(seenAt.at(-1)[1] - 19) < 0.3, `held, the thumb is 19 px (${seenAt.at(-1)[1].toFixed(1)})`);
    ok(Math.max(...seenAt.map(([, tall, wide]) => wide / tall)) > 1.08, "it stretches along the track as it is thrown");
    await page.mouse.move(vol.x + vol.width * 0.4, y);
    const dragged = await page.evaluate(() => { const b = document.querySelector(".extras .sl-thumb").getBoundingClientRect(); return b.left + b.width / 2; });
    ok(Math.abs(dragged - (vol.x + vol.width * 0.4)) < 3, `a drag follows the pointer exactly (${dragged.toFixed(1)}, pointer ${(vol.x + vol.width * 0.4).toFixed(1)}, value ${await page.evaluate(() => $("#volume").value)})`);
    await page.mouse.up();
    await settle(page);
    ok(Math.abs((await page.evaluate(`(${thumb})()`))[1] - 16) < 0.2, "let go, it is 16 px again");
    await page.focus("#volume");
    const was = await page.evaluate(() => audio.volume);
    await page.keyboard.press("ArrowRight");
    ok(await page.evaluate(() => audio.volume) > was, "the arrow keys move it too");
    await page.click(".extras [data-mute]");
    await page.waitForFunction(() => audio.muted && $("#volume").value === "0" && $("[data-mute] i").className.includes("speaker-x"));
    ok(true, "Mute shows an empty slider");
    await page.click(".extras [data-mute]");
    await page.waitForFunction(() => !audio.muted && $("#volume").value !== "0");
    ok(true, "and unmuting brings the volume back");
    await page.evaluate(() => { audio.muted = false; audio.currentTime = 0; });
    const seek = await page.locator("#seek").boundingBox();
    await page.mouse.click(seek.x + seek.width / 2, seek.y + seek.height / 2);
    await page.waitForFunction(() => Math.abs(audio.currentTime - 100) < 3);
    ok(true, "a press in the middle of the seek bar goes to the middle of the song");

    // The queue, beside the page: rows, remove with focus kept, reorder, clear with Undo.
    await page.click("#queue-btn");
    same(await page.evaluate(() => [...document.querySelectorAll("#right h2, #right .q-h b")].map((n) => n.textContent)), ["Queue", "Now playing", "Next from: Night Drive Mix"], "the queue says what plays and where the rest comes from");
    const queued = () => page.locator("#right .q-list .ttl").allTextContents();
    same((await queued()).slice(0, 3), ["Song 6", "Song 7", "Song 8"], "then what comes next");
    await page.waitForFunction(() => $("#right .q-list .art").naturalWidth);
    ok(await page.evaluate(() => ![...document.querySelectorAll("#right .q-list .art")].at(-1).getAttribute("src")), "with the covers of the rows in sight, and no others");
    await page.locator("#right .q-list .q-row").nth(1).locator('button[title="Remove from queue"]').focus();
    await page.keyboard.press("Enter");
    same((await queued()).slice(0, 3), ["Song 6", "Song 8", "Song 9"], "Remove takes a song out");
    same(await page.evaluate(() => [document.activeElement.title, document.activeElement.closest(".q-row").querySelector(".ttl").textContent]), ["Remove from queue", "Song 8"], "and focus stays on Remove, on the row that took its place");
    await page.locator("#right .q-grip").nth(0).focus();
    await page.keyboard.press("ArrowDown");
    same((await queued()).slice(0, 2), ["Song 8", "Song 6"], "the grip moves a song with the arrow keys");
    ok(await page.evaluate(() => document.activeElement.closest(".q-row").querySelector(".ttl").textContent) === "Song 6", "and focus goes with it");
    const grip = await page.locator("#right .q-row", { hasText: "Song 6" }).locator(".q-grip").boundingBox();
    await page.mouse.move(grip.x + 10, grip.y + 10);
    await page.mouse.down();
    await page.mouse.move(grip.x + 10, grip.y + 140, { steps: 6 });
    await page.mouse.up();
    same((await queued()).slice(0, 4), ["Song 8", "Song 9", "Song 10", "Song 6"], "a drag moves it two rows down");
    await page.locator("#right .more-link", { hasText: "Clear" }).click();
    ok((await queued()).length === 0, "Clear empties it");
    await page.locator("#toast button", { hasText: "Undo" }).click();
    ok((await queued()).length === 18, "and Undo brings it back");

    // Shuffle: what comes next in another order; off, the order it had.
    const order = await queued();
    await page.click("#shuffle");
    ok(await page.locator("#shuffle.on").count() === 1 && JSON.stringify(await queued()) !== JSON.stringify(order) && JSON.stringify((await queued()).sort()) === JSON.stringify([...order].sort()), "Shuffle draws the same songs in another order");
    await page.click("#shuffle");
    same(await queued(), order, "off, they are back in the order they had");
    await page.keyboard.press("Escape");
    ok(await page.locator("#right").isHidden() && await page.evaluate(() => document.activeElement.id) !== "", "Escape closes the panel");

    // The heart: contracts, changes colour at its smallest, overshoots; every heart of the song follows.
    const pulse = film(page, "() => new DOMMatrix(getComputedStyle(document.querySelector('#np-like i')).transform).a", 640);
    await page.click("#np-like");
    const beat = await pulse;
    ok(Math.min(...beat) < 0.36 && Math.max(...beat) > 1.03, `the heart shrinks to 30% and springs past full size (${Math.min(...beat).toFixed(2)} to ${Math.max(...beat).toFixed(2)})`);
    ok(await page.locator("#np-like.on").count() === 1 && await page.locator("#fs-like.on").count() === 1, "and both players show the song liked");

    // A page of songs: the band takes the cover's colour, the title fits its line, the bar stays when scrolled.
    await page.evaluate(() => { location.hash = "#/album/MPRE1"; });
    await page.locator("#view .song").nth(5).waitFor();
    await page.waitForFunction(() => getComputedStyle(document.querySelector(".band")).getPropertyValue("--hue").trim() !== "#4a4a4a" && !document.querySelector(".band").getAnimations().length);
    const hue = await page.evaluate(() => { const m = getComputedStyle(document.querySelector(".band")).getPropertyValue("--hue").match(/\d+/g).map(Number); return m[1] > m[0] && m[1] > m[2]; });
    ok(hue, "the band is in the cover's colour (green)");
    ok(await page.locator(".band h1").evaluate((el) => el.dataset.fit === "0" && el.scrollWidth <= el.clientWidth), "a short title is at its largest");
    ok(await page.locator(".stick .play").evaluate((b) => getComputedStyle(b).visibility) === "hidden", "the bar's play button is away at the top");
    await page.evaluate(() => { view.scrollTop = 700; });
    await page.waitForFunction(() => getComputedStyle(document.querySelector(".stick b")).opacity === "1" && getComputedStyle(document.querySelector(".stick .play")).visibility === "visible");
    ok(Math.abs(await page.evaluate(() => document.querySelector(".stick").getBoundingClientRect().top - view.getBoundingClientRect().top)) < 1, "scrolled, the bar with the name and play button stays at the top");
    await page.locator("#view .song").nth(12).click();
    await page.waitForFunction(() => current().title === "Song 12");
    same(await page.evaluate(() => [P.from, P.i]), ["One", 12], "a press on a row plays the album from there");
    ok(await page.locator(".stick .play.playing").count() === 1, "and the page's button shows Pause");

    // The full-screen player keeps the keyboard inside it, and gives focus back.
    await page.focus("#expand");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => !fs.hidden && !fs.getAnimations().length && fs.contains(document.activeElement));
    let inside = true;
    for (let k = 0; k < 24; k++) { await page.keyboard.press("Tab"); inside = inside && await page.evaluate(() => fs.contains(document.activeElement)); }
    ok(inside, "Tab goes round inside the full-screen player");
    await page.focus("#fs-close");
    ok(await page.locator("#fs-close").evaluate((b) => getComputedStyle(b).outlineStyle === "solid"), "a button reached by keyboard has its ring");
    await page.keyboard.press("Escape");
    await page.locator("#fs").waitFor({ state: "hidden" });
    ok(await page.evaluate(() => document.activeElement.id) === "expand", "closed, focus is back on the button that opened it");

    // Back keeps the height; Forward works; the arrows know when there is nowhere to go.
    ok(await page.locator("#fwd").isDisabled(), "there is nothing to go forward to");
    const artist = page.locator("#view .song a", { hasText: "Night Drive" }).nth(11);
    await artist.scrollIntoViewIfNeeded();
    const left = await page.evaluate(() => view.scrollTop);
    await artist.click();
    await page.waitForFunction(() => location.hash === "#/artist/UC1");
    await page.click("#back");
    await page.waitForFunction(() => location.hash === "#/album/MPRE1" && view.scrollTop > 0);
    ok(left > 300 && Math.abs(await page.evaluate(() => view.scrollTop) - left) < 2, "Back comes to the height the page was left at");
    ok(await page.locator("#fwd").isEnabled(), "and Forward is there now");

    // Search as you type: one question once the typing stops, the best match first, the chips slide.
    seen.length = 0;
    await page.keyboard.press("/");
    ok(await page.evaluate(() => document.activeElement.id) === "q", "/ goes to the search field");
    await page.keyboard.type("night", { delay: 40 });
    await page.locator(".top-card b", { hasText: "Night Drive" }).waitFor();
    same(seen.filter((r) => r.includes("/api/search")), ["GET /api/search?q=night"], "typing asks once, not for every letter");
    ok(await page.evaluate(() => document.activeElement.id) === "q", "and the field keeps the keyboard");
    const slide = film(page, "() => { const m = document.querySelector('.search-h .tab-lit').style.clipPath.match(/[\\d.]+/g); return Number(m[3]); }", 1100);
    await page.locator(".search-h .tab", { hasText: "Songs" }).click();
    const run = await slide, end = await page.locator(".search-h .tab", { hasText: "Songs" }).evaluate((b) => b.offsetLeft);
    ok(run.some((v) => v > 4 && v < end - 4) && Math.abs(run.at(-1) - end) < 1, `the chips' highlight slides to the chosen one (${run[0]} to ${run.at(-1)}, wanted ${end})`);
    await page.locator(".search-h .tab", { hasText: "Songs" }).focus();
    await page.keyboard.press("ArrowRight");
    ok(await page.evaluate(() => S.kind) === "albums", "and the arrow keys move along them");

    // A link from the Backrooms, pasted into the search field, opens what it points to.
    same(await page.evaluate(() => { const at = []; for (const u of ["jam/K7QMZ2XH4PNA", "playlist/abcdefghijk-lmnop_qrst", "bob/K7QMZ2XH4PNA"]) { field.focus(); field.value = `https://thebackrooms.app/listen/${u}`; searchFor(field.value, false); at.push([location.hash, document.activeElement === field, qClear.hidden]); } return at; }),
      [["#/jam/br-K7QMZ2XH4PNA", false, true], ["#/shared/br-abcdefghijk-lmnop_qrst", false, true], ["#/search", true, true]], "a pasted Backrooms link opens the jam or the playlist");

    // Pages that draw inside a box of their own come back at their height too, and show what plays.
    await page.evaluate(() => { S.kind = "all"; location.hash = "#/discover"; });
    await page.locator("#view .shelf .card").first().waitFor();
    await page.setViewportSize({ width: 1440, height: 360 });
    await page.evaluate(() => { location.hash = "#/search"; });
    await page.locator("#view .song", { hasText: "Song 1" }).waitFor();
    const low = await page.evaluate(() => { view.scrollTop = 9999; return view.scrollTop; });
    await page.evaluate(() => { location.hash = "#/album/MPRE1"; });
    await page.locator("#view .song").nth(5).waitFor();
    await page.click("#back");
    await page.locator("#view .song", { hasText: "Song 1" }).waitFor();
    await page.waitForTimeout(100);
    same(await page.evaluate(() => view.scrollTop), low, "Back to Search comes to its height");
    await page.setViewportSize({ width: 1440, height: 900 });

    // The player, pressed again while it goes away, stays; and no shortcut works under it.
    await page.evaluate(() => { openFs(); closeFs(); openFs(); });
    await page.waitForTimeout(400);
    ok(await page.evaluate(() => !fs.hidden && !fs.closing), "opened again while it closes, the full-screen player stays");
    await page.keyboard.press("/");
    ok(await page.evaluate(() => fs.contains(document.activeElement)), "and / does not reach the search field under it");
    await page.keyboard.press("Escape");
    await page.locator("#fs").waitFor({ state: "hidden" });

    // Switches (animate-ui's): 32 by 20 with a 16 px knob that stays inside its track, wider while held.
    await page.evaluate(() => { location.hash = "#/settings"; });
    const sw = page.getByRole("switch", { name: "Show video songs in search" });
    await sw.waitFor();
    const knob = () => sw.evaluate((b) => { const t = b.getBoundingClientRect(), k = b.firstElementChild.getBoundingClientRect(), f = (n) => Math.round(n * 10) / 10; return [t.width, t.height, f(k.left - t.left), f(t.right - k.right), f(k.width), f(k.top - t.top)]; });
    same(await knob(), [32, 20, 2, 14, 16, 2], "off, the knob rests 2 px inside the left end");
    const swing = film(page, "() => { const b = document.querySelector('.sw[aria-label=\"Show video songs in search\"]'), t = b.getBoundingClientRect(), k = b.firstElementChild.getBoundingClientRect(); return [k.left - t.left, t.right - k.right, k.width]; }", 1100);
    await sw.hover();
    await page.mouse.down();
    await page.waitForTimeout(350);
    ok((await knob())[4] > 18.5, `held, the knob is 3/16 wider (${(await knob())[4]})`);
    await page.mouse.up();
    const path2 = await swing;
    await page.waitForTimeout(700);
    same(await knob(), [32, 20, 14, 2, 16, 2], "on, it rests 2 px inside the right end");
    ok(path2.every(([l, rr]) => l >= 1 && rr >= 1) && path2.some(([l]) => l > 5 && l < 12), "it springs across and never leaves the track");
    ok(await page.evaluate(() => includeVideos()), "and the setting is on");
    // The same with another size: the travel follows from the track.
    await sw.evaluate((b) => { b.style.cssText = "--w: 50px; --h: 28px; --knob: 24px"; });
    await page.waitForTimeout(700);
    same(await knob(), [50, 28, 24, 2, 24, 2], "a larger switch keeps its knob inside too");

    // Menus by keyboard: arrows move, Escape closes and gives focus back.
    await page.focus("#me");
    await page.keyboard.press("Enter");
    same(await page.locator("#menu button").allTextContents(), ["Profile", "Listening history", "Activity", "Settings", "Manage server", "Sign out"], "the account menu");
    await page.keyboard.press("ArrowDown");
    ok(await page.evaluate(() => document.activeElement.textContent) === "Listening history", "opened by keyboard, the arrows move through it");
    await page.keyboard.press("Escape");
    ok(await page.locator("#menu").isHidden() && await page.evaluate(() => document.activeElement.id) === "me", "Escape closes it, back on its button");

    // Your Library folds to its covers, and says so again after a reload; a chip shows one kind.
    await page.locator("#lib-chips .tab", { hasText: "Artists" }).click();
    same(await page.locator("#side-pl b").allTextContents(), ["Night Drive"], "a chip shows only its kind");
    await page.locator("#lib-chips .tab", { hasText: "Artists" }).click();
    ok(await page.locator("#side-pl b").count() === 4, "a second press shows everything");
    await page.click("#lib-fold");
    ok(Math.round((await page.locator("#lib").boundingBox()).width) === 72, "folded, the library is 72 px of covers");
    await page.reload();
    await page.locator("#side-pl .lib-row").first().waitFor();
    ok(Math.round((await page.locator("#lib").boundingBox()).width) === 72, "and stays folded");
    for (const [w, right] of [[1000, false], [768, false], [1280, false], [1366, true]]) {
      await page.setViewportSize({ width: w, height: 700 });
      if (right) await page.click("#queue-btn");
      ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth && view.scrollWidth <= view.clientWidth && [...document.querySelectorAll(".top, .player, .lib")].every((n) => n.getBoundingClientRect().right <= innerWidth)), `nothing runs off the side at ${w}`);
    }
    await page.context().close();

    // The phone: three tabs, the search field on its own page, the mini player, the player with its lyrics and queue, sheets.
    const phone = await open({ width: 390, height: 844 }, { isMobile: true, hasTouch: true });
    await phone.locator("#view .card").first().waitFor();
    same((await phone.locator("#tabbar a").allTextContents()).map((t) => t.trim()), ["Home", "Search", "Your Library"], "the phone has three tabs");
    ok(await phone.locator(".top").isHidden() && await phone.locator("#player").isHidden() && await phone.locator("#lib").isHidden(), "and none of the desktop's bars");
    await phone.locator("#view .quick .song").first().tap();
    await phone.locator("#mini").waitFor();
    same(await phone.locator("#mini-title").textContent(), "Song 0", "a tap plays, and the mini player shows");
    ok((await phone.locator("#mini").boundingBox()).y + 56 <= (await phone.locator("#tabbar").boundingBox()).y, "above the tabs");
    await phone.locator("#mini-open").tap();
    await phone.locator("#fs").waitFor();
    await phone.waitForFunction(() => !$("#fs").getAnimations().length);
    ok(await phone.locator(".fs-art").isVisible() && await phone.locator("#fs-tabs").isHidden(), "a tap on it opens the player");
    const ringed = () => phone.evaluate(() => [...document.querySelectorAll("button, a, [tabindex]")].filter((n) => n.checkVisibility() && getComputedStyle(n).outlineStyle !== "none").map((n) => n.id || n.className));
    same(await ringed(), [], "with no ring round any button after a tap");
    await phone.locator("#fs-queue").tap();
    ok(await phone.locator("#fs-next-up .q-row").first().isVisible() && await phone.locator("#fs-toggle").isVisible() && !(await phone.locator(".fs-art").isVisible()), "the queue comes over it, with the transport in place");
    await phone.keyboard.press("Escape");
    ok(await phone.locator(".fs-art").isVisible(), "the way back is the player");
    await phone.keyboard.press("Escape");
    await phone.locator("#fs").waitFor({ state: "hidden" });
    await phone.locator('#tabbar a[data-tab="search"]').tap();
    await phone.locator("#view #q").waitFor();
    ok(true, "the search field is on the Search page");
    await phone.locator("#view #q").fill("night");
    await phone.locator(".top-card > .play").waitFor();
    same(await phone.evaluate(() => {
      const top = $(".top-card"), words = [top.querySelector("b"), top.querySelector("span:not(.art)")], play = top.querySelector(".play").getBoundingClientRect().left;
      words.forEach((n) => { n.textContent = "A name that is much too long for a phone, twice over"; });
      return words.map((n) => n.getBoundingClientRect().right <= play);
    }), [true, true], "the best match's words stop before its play button");
    await phone.locator('#tabbar a[data-tab="library"]').tap();
    await phone.locator("#view .lib-row").first().waitFor();
    same(await phone.locator("#view .lib-row b").allTextContents(), ["Liked Songs", "Downloads", "Road trip", "Night Drive"], "Your Library is a page");
    await phone.locator('#tabbar a[data-tab="discover"]').tap();
    await phone.locator("#view .me").tap();
    await phone.waitForFunction(() => !$("#menu").getAnimations().length);
    const sheet = await phone.locator("#menu").boundingBox();
    ok(sheet.width === 390 && Math.abs(sheet.y + sheet.height - 844) < 1, "a menu is a sheet from the bottom");
    await phone.touchscreen.tap(200, 60);
    ok(await phone.locator("#menu").isHidden(), "and a tap outside closes it");
    ok(await phone.evaluate(() => view.scrollWidth <= view.clientWidth), "nothing scrolls sideways");
    await phone.context().close();

    // Space pauses after a click on any control of the player; on a button reached with Tab it presses that button.
    const keys = await open({ width: 1280, height: 800 });
    await keys.locator("#view .quick .song").first().click();
    const player = () => keys.evaluate(() => [current().title, isLiked(current()), SHUFFLE, REPEAT, R.what]);
    for (const id of ["#next", "#np-like", "#shuffle", "#repeat", "#queue-btn", "#seek", "#volume"]) {
      await keys.click(id);
      await keys.evaluate(() => { if (audio.paused) return audio.play(); });
      const was = await player();
      await keys.keyboard.press("Space");
      same(await player(), was, `Space after a click on ${id} does not press it again`);
      await keys.waitForFunction(() => audio.paused);
    }
    // The queue is open now, so the page is narrow: Quick picks still show cover, title and length side by side.
    same(await keys.locator("#view .quick .song").nth(1).evaluate((row) => {
      const [cover, words, time] = [".art", ".two", ".time"].map((q) => row.querySelector(q).getBoundingClientRect());
      return [cover.right <= words.left, words.width > row.offsetWidth / 3, words.right <= time.left];
    }), [true, true, true], "beside the queue a quick pick's title has room between its cover and its length");
    await keys.locator("#shuffle").focus();
    for (let k = 0; k < 3; k++) await keys.keyboard.press(engine === "webkit" ? "Alt+Tab" : "Tab");  // Safari's own Tab skips buttons
    ok(await keys.evaluate(() => document.activeElement.id) === "next", "Tab goes on to Next");
    const at = (await player())[0];
    await keys.keyboard.press("Space");
    ok((await player())[0] !== at, "and Space there goes to the next song");
    await keys.context().close();

    // A link that moves on by itself (your own share link, an old address), opened directly: Back stays in Tapedeck.
    for (const [link, to] of [["#/shared/AbC", "#/my/td-1"], ["#/privacy", "#/settings"]]) {
      const direct = await open({ width: 390, height: 844 }, {}, link);
      await direct.waitForFunction((to) => location.hash === to, to);
      await direct.locator("#view .back").click();
      await direct.waitForFunction((to) => location.hash !== to, to);
      same(await direct.evaluate(() => location.hash), "#/library", `${link} opens ${to}, and Back goes to Your Library`);
      await direct.context().close();
    }

    // A tablet: no pointer brings a row's buttons up, so they are there, and nothing takes a touch that can't be seen.
    const tablet = await open({ width: 1080, height: 810 }, { isMobile: true, hasTouch: true });
    const unseen = () => tablet.evaluate(() => [...document.querySelectorAll("#app button")].filter((b) => { const s = getComputedStyle(b); return b.offsetWidth && s.visibility === "visible" && s.opacity === "0" && s.pointerEvents !== "none"; }).map((b) => b.title || b.className));
    const pick = tablet.locator("#view .quick .song").nth(1);
    await pick.waitFor();
    same(await unseen(), [], "on a tablet every button of Home can be seen");
    same(await pick.evaluate((row) => { const at = [".art", ".two", ".acts", ".time"].map((q) => row.querySelector(q).getBoundingClientRect()); return at.slice(1).every((b, k) => at[k].width && at[k].right <= b.left) && at[1].width > row.offsetWidth / 3; }), true, "a quick pick has its title, More and its length side by side");
    await tablet.evaluate(() => { location.hash = "#/album/MPRE1"; });
    await tablet.locator("#view .song").nth(5).waitFor();
    same([await unseen(), await tablet.locator("#view .song").nth(5).locator(".acts button").evaluateAll((all) => all.map((b) => b.title))], [[], ["Download", "Add to playlist", "Like", "More"]], "and every button of a row");
    await tablet.locator("#view .song").nth(5).tap();
    await tablet.locator("#queue-btn").tap();
    const waiting = tablet.locator("#right .q-list .q-row");
    ok(await waiting.first().locator(".q-grip").evaluate((b) => b.offsetWidth > 20 && getComputedStyle(b).opacity === "1"), "a queued song has its grip");
    const before = await waiting.count();
    await waiting.first().locator(".q-x").tap();
    same([await waiting.count(), await tablet.evaluate(() => P.i)], [before - 1, 5], "and a touch on its X takes it out");
    await tablet.context().close();

    // A jam's last song goes, and an answer comes after its person left: nothing of either stays.
    const late = await open({ width: 390, height: 844 });
    await late.locator("#view .quick .song").first().click();
    await late.waitForFunction(() => $("#mini-title").textContent === "Song 0");
    same(await late.evaluate(async () => {
      const real = api, waiting = {};
      const jamState = { id: "jam-1", rev: 1, state: "live", name: "Sara's Jam", me: "p2", role: "guest", people: [], queue: [], index: -1, paused: true, position_ms: 0, server_now_ms: Date.now() };
      api = (url, opts) => (/^\/api\/(jams|my\/playlists)\/|pair$|people$|\/share$/.test(url) ? new Promise((done) => { waiting[url.split("?")[0]] = done; }) : real(url, opts));
      enterJam(jamState);
      const empty = [!!current(), !!audio.getAttribute("src"), $("#mini-title").textContent.includes("Song 0")];
      jam.stop();
      location.hash = "#/my/td-1";
      while (!waiting["/api/my/playlists/td-1"]) await new Promise((r) => setTimeout(r, 10));
      openShare("td-1", "Road trip");
      const [row, code] = pairRows();
      view.append(row, code);
      row.querySelector("button").click();
      signOut();
      TOKEN = "the next person";
      waiting["/api/my/playlists/td-1"]({ name: "Road trip", items: [] });
      waiting["/api/social/playlists/td-1/share"]({ people: [], backrooms: {} });
      waiting["/api/social/people"]([]);
      waiting["/api/pair"]({ code: "ABCDEFGH", expires_in: 300 });
      await new Promise((r) => setTimeout(r, 300));
      return [...empty, SWR.has("my:td-1"), !!($("#sheet") && !$("#sheet").hidden), S.q, code.childElementCount];
    }), [false, false, false, false, false, "", 0], "an empty jam shows no song, and late answers reach nobody else");
    await late.context().close();

    // Less motion asked for: everything lands at once.
    const still = await open({ width: 1280, height: 720 }, { reducedMotion: "reduce" }, "#/search");
    await still.locator(".search-start, .empty").first().waitFor();
    await still.evaluate(() => { audio.volume = 0; });
    await still.waitForTimeout(60);
    const calmed = film(still, thumb, 120);
    await still.evaluate(() => { audio.volume = 1; });
    ok(new Set((await calmed).map(([c]) => Math.round(c))).size <= 2, "with reduced motion the slider jumps, it does not glide");
    same(errors, [], "no script errors");
    console.log("ALL OK");
  } finally {
    await browser.close();
    server.close();
  }
})().catch((e) => { console.error(e.stack || e.message); process.exit(1); });
