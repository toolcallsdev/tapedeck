// Two people in two browsers on one real server (tests/test_web_social.py starts it): friends' listening, a shared
// playlist edited together, and a jam heard in the same second. SOCIAL_URL is the server; SHOTS_DIR=<dir> saves pictures.
// Needs playwright-core and a Chromium (PLAYWRIGHT_CORE, CHROMIUM_PATH).
const path = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_CORE);

const base = process.env.SOCIAL_URL, SHOTS = process.env.SHOTS_DIR, QUERY = process.env.SOCIAL_SEARCH;
const ok = (cond, msg) => { if (!cond) throw new Error("FAIL: " + msg); console.log("ok - " + msg); };
const same = (got, want, msg) => ok(JSON.stringify(got) === JSON.stringify(want), `${msg} (got ${JSON.stringify(got)})`);
const SIZES = { desk: { width: 1280, height: 720 }, wide: { width: 1440, height: 900 }, phone: { width: 390, height: 844 } };

async function person(browser, name) {
  const ctx = await browser.newContext({ viewport: SIZES.desk, permissions: ["clipboard-read", "clipboard-write"] });
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base);
  await page.fill("#username", name);
  await page.fill("#password", "look-look");
  await page.click("#login-btn");
  await page.locator("#app").waitFor();
  const api = (p, method = "GET", body) => page.evaluate(([u, m, b]) => api(u, { method: m, body: b }), [p, method, body]);
  const go = (hash) => page.evaluate((h) => { location.hash = h; }, hash);
  const shot = async (file, sizes = ["desk", "wide", "phone"]) => {
    if (!SHOTS) return;
    for (const s of sizes) {
      await page.setViewportSize(SIZES[s]);
      await page.waitForTimeout(900);
      await page.screenshot({ path: path.join(SHOTS, `${file}-${SIZES[s].width}.png`) });
    }
    await page.setViewportSize(SIZES.desk);
    await page.waitForTimeout(300);
  };
  const sound = () => page.evaluate(() => ({ title: (current() || {}).title, at: audio.currentTime, paused: audio.paused, rate: audio.playbackRate }));
  return { page, api, go, shot, sound, errors, toast: () => page.locator("#toast").textContent(), text: (sel) => page.locator(sel).textContent() };
}
const until = async (what, fn, ms = 12000) => { const end = Date.now() + ms; let last; while (Date.now() < end) { last = await fn().catch((e) => e.message); if (last === true) return ok(true, what); await new Promise((r) => setTimeout(r, 150)); } throw new Error(`FAIL: ${what} (last: ${JSON.stringify(last)})`); };

(async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || undefined, args: ["--mute-audio", "--autoplay-policy=user-gesture-required"] });
  try {
    const sara = await person(browser, "sara"), omar = await person(browser, "omar");
    const songs = QUERY ? (await sara.api(`/api/search?q=${encodeURIComponent(QUERY)}&limit=8`)).filter((t) => t.video_id)
      : ["Alpha", "Bravo", "Charlie", "Delta", "Echo", "Foxtrot", "Golf", "Hotel"].map((t) => ({ video_id: t.toLowerCase().padEnd(11, "x"), title: t, artists: [`${t} Band`], album: "One", duration: 200, cover: `https://lh3.googleusercontent.com/${t}` }));
    const list = await sara.api("/api/my/playlists", "POST", { name: "Late drive" });
    for (const [k, t] of songs.slice(0, 5).entries()) await sara.api(`/api/playlists/${list.id}/items`, "POST", { track: t, slot: k });

    // 1. Nobody shares yet; then Sara does, plays, and Omar sees it.
    await omar.page.click("#friends-btn");
    await omar.page.locator("#right .side-none").waitFor({ timeout: 30000 });
    ok(/Nobody is sharing/.test(await omar.text("#right .side-none")), "with nobody sharing, the Friends panel says so");
    await omar.shot("01-friends-empty", ["desk"]);
    await omar.page.click("#right-close");
    await omar.page.setViewportSize(SIZES.desk);
    await sara.go("#/settings");
    await sara.page.getByRole("switch", { name: "Share what I play" }).click();
    await until("sharing is confirmed in words", async () => /see what you play from now on/.test(await sara.toast()));
    await sara.shot("02-settings-sharing", ["desk", "phone"]);
    await sara.go(`#/my/${list.id}`);
    await sara.page.locator("#view .band-bar .play").click();
    await until("Sara's song plays", async () => !(await sara.sound()).paused && (await sara.sound()).at > 0.5);
    await omar.page.evaluate(() => loadFriends());
    await omar.page.locator("#view .friend.live").waitFor({ timeout: 60000 });
    ok((await omar.text("#view .friend.live")).includes("Sara") && (await omar.text("#view .friend.live")).includes(songs[0].title), "Omar sees Sara's song playing now");
    await omar.page.evaluate(() => { view.scrollTop = 0; });
    await omar.shot("03-friends");

    // 2. Share the playlist with Omar by name, as an editor.
    await sara.page.locator("#view .band-bar button[title=\"Share\"]").click();
    await sara.page.locator(".sheet .who", { hasText: "Omar" }).getByRole("tab", { name: "Can edit" }).click();
    await sara.page.locator(".sheet .pill", { hasText: "Stop sharing" }).waitFor();
    await sara.shot("04-share-sheet");
    await sara.page.locator(".sheet .pill", { hasText: "Copy link" }).first().click();
    await until("the link is copied", async () => (await sara.toast()) === "Link copied");
    const link = await sara.page.evaluate(() => navigator.clipboard.readText());
    ok(link.startsWith(`${base}/#/shared/`), "it opens on this server");
    const letOmar = (what) => sara.page.locator(".sheet .who", { hasText: "Omar" }).getByRole("tab", { name: what }).click();
    await sara.page.locator(".sheet .pill", { hasText: "Copy invite" }).click();
    await until("the invite is copied", async () => /^Invite copied/.test(await sara.toast()));
    await letOmar("Can play");
    await until("taking editing away says that the invite ended", async () => /old invite to edit no longer works/.test(await sara.toast()));
    await letOmar("Can edit");
    await until("and Omar may edit again", async () => (await sara.api(`/api/social/playlists/${list.id}/share`)).people[0].role === "editor");
    await sara.page.keyboard.press("Escape");
    ok(await sara.page.locator("#sheet").count() === 0, "Escape closes the sheet");
    await omar.page.evaluate(() => loadPlaylists());
    await omar.page.locator("#side-pl a", { hasText: "Late drive" }).click();
    await omar.page.locator("#view .by", { hasText: "Sara" }).waitFor();
    await omar.page.locator("#view .band-bar button[title^=\"More for\"]").click();
    same(await omar.page.locator("#menu button").allTextContents(), ["Play", "Add all to the queue", "Download all", "Copy song list", "Remove from your library"], "an editor sees no Rename or Delete");
    ok(!(await omar.page.locator("#view .band-bar button[title=\"Share\"]").count()), "and no Share");
    await omar.page.keyboard.press("Escape");
    await omar.go("#/discover");
    await omar.page.evaluate((t) => { openAddMenu(document.querySelector("#np-add"), t); }, songs[6]);
    await omar.page.locator("#menu button", { hasText: "Late drive" }).click();
    await until("an editor adds a song from the usual + menu", async () => (await omar.toast()) === "Added to Late drive");
    await sara.page.evaluate((id) => vMyPlaylist(id, true), list.id);
    await sara.page.locator('.song .face[title="Added by Omar"]').waitFor();
    ok(true, "Sara sees that Omar added a song");
    await sara.shot("05-edited-together");
    await omar.page.goto(link);
    await omar.page.reload();
    await omar.page.locator("#view h1", { hasText: "Late drive" }).waitFor();
    await omar.shot("06-shared-link");
    await omar.page.locator("#view .band-bar .pill", { hasText: "Save a copy" }).click();
    await until("a copy is saved", async () => /Saved Late drive/.test(await omar.toast()));

    await omar.page.setViewportSize(SIZES.phone);
    await omar.go("#/library");
    await omar.page.locator("#view .lib-row", { hasText: "Late drive" }).filter({ hasText: "Sara" }).click();
    await omar.page.locator("#view .band .by", { hasText: "Sara" }).waitFor();
    ok(true, "on the phone, a shared playlist is in Your Library and has its own page");
    ok(await omar.page.evaluate(() => view.scrollWidth <= view.clientWidth), "and it fits the screen");
    await omar.shot("06b-shared-in-library", ["phone"]);
    await omar.page.setViewportSize(SIZES.desk);

    // 3. A jam, starting from what Sara plays.
    await omar.go("#/discover");
    const before = (await sara.sound()).at;
    await sara.page.evaluate(() => { window.reloads = 0; audio.addEventListener("loadstart", () => { window.reloads += 1; }); });
    await sara.page.click("#friends-btn");
    await sara.page.locator("#right .pill", { hasText: "Start a jam" }).click();
    await sara.page.locator(".sheet .who", { hasText: "Omar" }).locator("button", { hasText: "Invite" }).click();
    await sara.page.locator(".sheet .who", { hasText: "Invited" }).waitFor();
    const after = await sara.sound();
    ok(!after.paused && after.at >= before && await sara.page.evaluate(() => window.reloads) === 0, "starting a jam does not stop, reload or restart the music");
    await sara.page.locator(".jam-qr svg").waitFor();
    await sara.shot("07-jam-invite");
    await sara.page.keyboard.press("Escape");
    await omar.page.evaluate(() => loadJams());
    await omar.page.locator("#jam-bar", { hasText: "Sara invited you to a jam" }).waitFor();
    await omar.shot("08-invited", ["desk", "phone"]);
    await omar.page.locator("#jam-bar .pill", { hasText: "Join" }).click();
    const together = async () => { const [a, b] = await Promise.all([sara.sound(), omar.sound()]); return a.title === b.title && !a.paused && !b.paused && Math.abs(a.at - b.at) < 0.6 ? true : [a, b]; };
    await until("both hear the same second of the same song", together);
    await omar.page.waitForTimeout(3000);
    await until("and still do a little later", together);

    await sara.page.click("#queue-btn");
    await omar.page.evaluate((t) => enqueue(t), songs[7]);
    await until("Omar's song is next in both queues, with his face on it", async () => (await sara.page.locator("#right .q-list .q-row").nth(0).locator('.face[title="Added by Omar"]').count()) === 1);
    await sara.shot("09-jam-queue", ["desk", "wide"]);
    await omar.page.click("#next");
    await until("Next moves both", async () => (await sara.sound()).title === songs[7].title && (await together()) === true || (await sara.sound()).title);
    await sara.page.evaluate(() => { audio.currentTime += 20; });
    await until("a player that slipped 20 s comes back by itself", together);
    await omar.page.click("#toggle");
    await until("pause pauses both", async () => (await sara.sound()).paused && (await omar.sound()).paused);
    await sara.page.click("#toggle");
    await until("play plays both", together);

    ok(!(await sara.page.locator("#jam-bar").isVisible()) && (await sara.text("#right .jam-line")).includes("Sara"), "on a wide window a calm jam shows in the panel, not in a strip over the player");
    await sara.page.locator("#right .jam-line .pill", { hasText: "Invite" }).click();
    await sara.page.getByRole("switch", { name: "Guests can change what plays" }).click();
    await omar.page.waitForFunction(() => jam.state && !jam.state.can_control);
    await sara.page.keyboard.press("Escape");
    await omar.page.click("#next");
    await until("without control, Next says why", async () => /Only the host can change/.test(await omar.toast()));
    await omar.page.click("#toggle");
    await until("their own pause is theirs alone", async () => (await omar.sound()).paused && !(await sara.sound()).paused);
    await omar.shot("10-paused-here", ["desk"]);
    await omar.page.evaluate(() => closeRight());
    await omar.shot("10-paused-here", ["phone"]);
    await omar.page.locator("#jam-bar .pill", { hasText: "Catch up" }).click();
    await until("Catch up lands on everyone's second", together);
    if (SHOTS) {
      await omar.page.setViewportSize(SIZES.phone);
      await omar.page.evaluate(() => openFs("queue"));
      await omar.page.waitForTimeout(900);
      await omar.page.screenshot({ path: path.join(SHOTS, "11-jam-queue-390.png") });
      await omar.page.evaluate(() => { closeFs(); openJamSheet(); });
      await omar.page.waitForTimeout(900);
      await omar.page.screenshot({ path: path.join(SHOTS, "12-jam-sheet-guest-390.png") });
      await omar.page.evaluate(() => closeSheet());
      await omar.page.setViewportSize(SIZES.desk);
    }

    const second = await omar.page.context().newPage();  // the same person's other tab
    await second.goto(base);
    await second.locator("#app").waitFor();
    await second.evaluate(() => { P.queue = [{ video_id: "x".repeat(11), title: "Mine" }]; P.i = 0; jam.stop(); return loadJams(); });
    await second.locator("#jam-bar", { hasText: "on your other device" }).waitFor();
    ok(!await second.evaluate(() => jam.on), "a tab that plays something else asks before it joins in");
    await second.close();
    await omar.page.reload();
    await until("a reload is back in the jam", async () => omar.page.evaluate(() => jam.on && jam.state.role === "guest"));
    await omar.page.waitForTimeout(1500);
    if (await omar.page.evaluate(() => jam.held)) await omar.page.locator("#jam-bar .pill", { hasText: "Catch up" }).click();  // the browser wanted a press before the sound
    else await omar.page.click("#np-title");
    await until("and in time again", together);

    await sara.page.locator("#right .jam-line .pill", { hasText: "End" }).click();
    await until("the host ends it, and Omar is told", async () => (await omar.toast()) === "The host ended the jam");
    ok(!(await omar.sound()).paused && await omar.page.locator("#jam-bar").isHidden(), "his music plays on, on his own");
    same([...sara.errors, ...omar.errors], [], "no script errors");
    console.log("ALL OK");
  } finally { await browser.close(); }
})().catch((e) => { console.error(e.message); process.exit(1); });
