// Drives the web app's Admin pages and Profile picture in headless Chromium against a real Tapedeck server on a
// temporary database (started by tests/test_web_admin.py, which skips without playwright-core and a Chromium).
const { chromium } = require(process.env.PLAYWRIGHT_CORE);
const BASE = process.env.BASE_URL;
const PW = process.env.TEST_PASSWORD;
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAFElEQVR4nGP4z8DwHwyBNBADAAFABQF/R9PxAAAAAElFTkSuQmCC", "base64");
const ok = (cond, msg) => { if (!cond) throw new Error("FAIL: " + msg); console.log("ok - " + msg); };

const errors = [];
(async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || undefined, args: ["--mute-audio"] });
  const signIn = async (name, viewport = { width: 1280, height: 720 }) => {
    const page = await (await browser.newContext({ viewport })).newPage();
    page.on("pageerror", (e) => errors.push(`${name}: ${e.message}`));
    page.setDefaultTimeout(30000);  // the first /api/status loads yt-dlp, slow from a cold disk
    await page.goto(BASE);
    await page.fill("#username", name);
    await page.fill("#password", PW);
    await page.click("#login-btn");
    await page.waitForSelector("#app:not([hidden])");
    return page;
  };
  const admin = await signIn("boss");
  const main = admin.locator("#view");

  await admin.click("#me");
  await admin.getByRole("menuitem", { name: "Manage server" }).click();
  await main.getByText("Music folder", { exact: false }).first().waitFor();
  ok(await admin.locator("#view .adm-tabs a").count() === 5, "Manage server has five pages");

  // Users: add, open, change, turn off and on, delete
  await main.getByRole("link", { name: "Users" }).click();
  await main.getByRole("button", { name: "Add a person" }).click();
  await main.getByLabel("Username").fill("sara");
  await main.getByLabel("Password").fill(PW);
  await main.getByLabel("Display name").fill("Sara K");
  await main.getByRole("button", { name: "Create user" }).click();
  await main.getByRole("heading", { name: "Sara K" }).waitFor();
  ok(admin.url().endsWith("#/admin/users/sara"), "a new user opens on their own page");

  const sara = await signIn("sara", { width: 390, height: 844 });
  await sara.click("#view .me");
  await sara.getByRole("menuitem", { name: "Sign out" }).waitFor();
  ok(await sara.getByRole("menuitem", { name: "Manage server" }).count() === 0, "someone who is not an admin sees no Manage server");
  await sara.goto(`${BASE}/#/admin`);
  await sara.locator("#view").getByText("Only an admin of this server can do that").waitFor();
  ok(await sara.locator(".adm-tabs").count() === 0, "opening the page by its address only says why not");

  await admin.reload();
  await main.getByText("Chrome on", { exact: false }).first().waitFor();
  await main.getByLabel("Display name").fill("Sara Khan");
  await main.getByRole("button", { name: "Save" }).click();
  await main.getByRole("heading", { name: "Sara Khan" }).waitFor();
  ok(true, "a rename shows at once");
  const off = main.getByRole("button", { name: "Turn account off" });
  await off.click();
  await main.getByRole("button", { name: "Turn account on" }).waitFor();
  const status = await sara.evaluate(() => fetch("/api/whoami", { headers: { Authorization: `Bearer ${localStorage.getItem("tapedeck.token")}` } }).then((r) => r.status));
  ok(status === 401, "turning the account off signs its phone out");
  await main.getByRole("button", { name: "Turn account on" }).click();
  await off.waitFor();
  const del = main.getByRole("button", { name: "Delete Sara Khan" });
  await del.click();
  ok(await main.getByRole("heading", { name: "Sara Khan" }).count() === 1, "one click does not delete");
  await main.getByRole("button", { name: /for good/ }).click();
  await admin.waitForURL(/#\/admin\/users$/);
  await main.getByText("boss").first().waitFor();
  ok(await main.getByText("Sara Khan").count() === 0, "a deleted user is gone from the list");

  await main.getByRole("link", { name: "Activity" }).click();
  await main.getByText("deleted Sara Khan", { exact: false }).waitFor();
  await main.getByRole("link", { name: "Dashboard" }).click();
  await main.getByRole("button", { name: "Scan now" }).click();
  await admin.getByText("Measuring the music folder", { exact: false }).first().waitFor();
  ok(true, "activity and scan work");

  // Profile picture
  await admin.click("#me");
  await admin.getByRole("menuitem", { name: "Profile" }).click();
  await main.getByRole("button", { name: "Add photo" }).waitFor();
  ok(!/null/.test(await main.innerText()), "a profile with nothing played yet reads cleanly");
  await admin.setInputFiles("#avatar-file", { name: "me.png", mimeType: "image/png", buffer: PNG });
  await main.getByRole("button", { name: "Change photo" }).waitFor();
  await admin.waitForFunction(() => { const i = document.querySelector("#me img"); return i && i.naturalWidth === 512; });
  ok(true, "an uploaded picture shows on the account button");
  // The picture is round all the way down: no square box or shadow behind it, on a wide window and on a phone.
  for (const [w, h] of [[1280, 720], [390, 844]]) {
    await admin.setViewportSize({ width: w, height: h });
    await admin.waitForSelector(".avatar-pick img");
    const square = await admin.evaluate(() => { const out = []; for (let e = document.querySelector(".avatar-pick .face"); !e.classList.contains("band-top"); e = e.parentElement) { const s = getComputedStyle(e), r = e.getBoundingClientRect(); if (s.boxShadow !== "none" || s.borderRadius !== "50%" || Math.abs(r.width - r.height) > 0.5) out.push(`${e.className}: ${s.boxShadow} ${s.borderRadius} ${r.width}x${r.height}`); } return out; });
    ok(!square.length, `the picture is a plain circle at ${w} ${square.join("; ")}`);
  }
  await admin.setViewportSize({ width: 1280, height: 720 });
  await admin.setInputFiles("#avatar-file", { name: "x.png", mimeType: "image/png", buffer: Buffer.from("not a picture") });
  await admin.getByText("Use a JPEG, PNG or WebP picture").waitFor();
  await main.getByRole("button", { name: /^More for/ }).click();
  await admin.getByRole("menuitem", { name: "Remove photo" }).click();
  await main.getByRole("button", { name: "Add photo" }).waitFor();
  ok(await admin.locator("#me img").count() === 0, "and goes when removed");
  ok(errors.length === 0, `no script errors ${errors.join("; ")}`);
  await browser.close();
  console.log("ALL OK");
})().catch((e) => { console.error(errors.join("\n"), e); process.exit(1); });
