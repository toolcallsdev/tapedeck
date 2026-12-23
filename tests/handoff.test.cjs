const test = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { runInNewContext } = require("node:vm");
const tick = () => new Promise(resolve => setImmediate(resolve));

function player({ blocked = false, fetch, getTrack } = {}) {
  const audio = new EventTarget();
  Object.assign(audio, {
    paused: true, currentTime: 0, readyState: 0, duration: 220,
    pause() { this.paused = true; },
    async play() {
      if (blocked) {
        blocked = false;
        throw new DOMException("", "NotAllowedError");
      }
      this.paused = false;
    },
    loaded() { this.readyState = 1; this.dispatchEvent(new Event("loadedmetadata")); },
  });
  const state = { now: 0, audio, requests: [], errors: [] };
  const context = { fetch, URL, URLSearchParams, AbortController, TextDecoder, clearTimeout, setTimeout,
    performance: { now: () => state.now } };
  const create = runInNewContext(readFileSync("src/tapedeck/web/handoff.js", "utf8") + "\ncreateHandoff", context);
  state.session = create({
    audio,
    api: async (url, options) => {
      state.requests.push(url);
      return getTrack ? getTrack(url, options) : { video_id: url.split("/").pop(), title: "Track" };
    },
    cue(track) { state.track = track; audio.currentTime = audio.readyState = 0; audio.pause(); },
    status(host, prompt) { state.host = host; state.prompt = prompt; },
    notify(message) { state.errors.push(message); },
  });
  return state;
}

test("direct links cue metadata, seek on load, and recover blocked autoplay in one gesture", async () => {
  const p = player({ blocked: true });
  p.session.open("#/play/dQw4w9WgXcQ?t=102");
  await tick();
  assert.deepEqual(p.requests, ["/api/track/dQw4w9WgXcQ"]);
  assert.equal(p.track.title, "Track");
  assert.equal(p.prompt.seconds, 102);
  p.audio.loaded();
  assert.equal(p.audio.currentTime, 102);
  p.prompt.play();
  await tick();
  assert.equal(p.audio.paused, false);
  assert.ok(!p.prompt);
});

test("direct links validate the ID, clamp seeks and discard a replaced load", async () => {
  const p = player();
  p.session.open("#/play/../../oops");
  p.session.open("#/play/aaaaaaaaaaa?t=400");
  await tick();
  p.audio.loaded();
  assert.equal(p.audio.currentTime, 220);
  p.session.open("#/play/bbbbbbbbbbb?t=12");
  p.session.open("#/play/ccccccccccc?t=-9");
  await tick();
  p.audio.loaded();
  assert.equal(p.track.video_id, "ccccccccccc");
  assert.equal(p.audio.currentTime, 0);
  assert.equal(p.requests.length, 3);
});

const link = "#/listen-along/alice?token=stub.jwt.signature&origin=https%3A%2F%2Fthebackrooms.app";

function follower(options) {
  let stream, request;
  const body = new ReadableStream({ start(controller) { stream = controller; } });
  const p = player({ ...options, fetch: async (url, init) => {
    request = { url, ...init };
    return new Response(body, { headers: { "Content-Type": "text/event-stream" } });
  } });
  p.session.open(link);
  p.request = request;
  p.send = (data, event = "activity") => {
    const frame = `event: ${event}\r\ndata: ${JSON.stringify(data)}\r\n\r\n`;
    const bytes = new TextEncoder().encode(frame);
    for (const chunk of [bytes.slice(0, 5), bytes.slice(5, -1), bytes.slice(-1)]) stream.enqueue(chunk);
    return tick();
  };
  const clock = Date.now() - 12000;
  p.frame = (fields = {}) => p.send({
    appSlug: "tapedeck", kind: "listening", itemId: "aaaaaaaaaaa", paused: false,
    positionMs: 30000, durationMs: 220000, serverNowMs: clock + p.now,
    expiresAt: new Date(Date.now() + 150000).toISOString(), ...fields,
  });
  return p;
}

test("follow authenticates only to Backrooms, tolerates skew, mirrors pauses and seeks only past 2.5s", async t => {
  const p = follower();
  t.after(() => p.session.detach());
  assert.equal(p.request.url, "https://thebackrooms.app/api/integrations/follow/alice");
  assert.equal(p.request.headers.Authorization, "Bearer stub.jwt.signature");
  assert.equal(p.request.credentials, "omit");
  assert.equal(p.request.redirect, "error");
  await p.frame();
  p.now += 1400;
  p.audio.loaded();
  assert.equal(p.audio.currentTime, 31.4);
  assert.equal(p.host, "alice");
  await p.frame({ paused: true, positionMs: 33900 });
  assert.equal(p.audio.paused, true);
  assert.equal(p.audio.currentTime, 31.4);
  await p.frame({ positionMs: 33901 });
  assert.equal(p.audio.paused, false);
  assert.equal(p.audio.currentTime, 33.901);
  await p.frame({ itemId: "bbbbbbbbbbb", paused: true, positionMs: 9000 });
  p.now += 5000;
  p.audio.loaded();
  assert.equal(p.audio.currentTime, 9);
  assert.equal(p.audio.paused, true);
  assert.equal(p.track.video_id, "bbbbbbbbbbb");
  assert.equal(p.requests.length, 2);
  await p.send({}, "ended");
  assert.ok(p.request.signal.aborted);
  assert.ok(!p.host);
});

test("a song that ended here stays silent until the host's next one, and plays again when the host starts it over", async t => {
  const p = follower();
  t.after(() => p.session.detach());
  // At its end an element is paused, and play() then starts it from the beginning (the HTML standard).
  Object.defineProperty(p.audio, "ended", { get() { return this.currentTime >= this.duration; } });
  await p.frame();
  p.audio.loaded();
  Object.assign(p.audio, { currentTime: 220, paused: true });
  await p.frame({ positionMs: 218500 }); // Backrooms hears of a playing song again every 100 s, this time just before its end
  assert.equal(p.audio.paused, true);
  await p.frame({ positionMs: 0 });
  assert.deepEqual([p.audio.paused, p.audio.currentTime], [false, 0]);
});

test("abort prevents a late host track from taking over", async () => {
  let resolve;
  const p = follower({ getTrack: () => new Promise(done => { resolve = done; }) });
  await p.frame();
  p.session.detach();
  resolve({ video_id: "aaaaaaaaaaa" });
  await tick();
  assert.ok(p.request.signal.aborted);
  assert.ok(!p.track);
  assert.ok(!p.host);
});

test("untrusted origins, URL credentials and malformed hosts receive no bearer", async () => {
  const calls = [];
  const p = player({ fetch: async url => calls.push(url) });
  for (const origin of ["https://thebackrooms.app.attacker.test", "https://thebackrooms.app@attacker.test",
    "http://thebackrooms.app", "https://attacker.test@thebackrooms.app", "https://thebackrooms.app/path"]) {
    p.session.open(link.replace(/origin=.*/, "origin=" + encodeURIComponent(origin)));
  }
  p.session.open(link.replace("alice", "../private"));
  await tick();
  assert.deepEqual(calls, []);
  assert.equal(p.errors.length, 6);
});

function landing(userAgent, pathname = "/play/dQw4w9WgXcQ", search = "?t=42", extraNav = {}) {
  const page = readFileSync("site/play.html", "utf8");
  const elements = new Map();
  const getElementById = id => {
    if (!elements.has(id)) elements.set(id, {});
    return elements.get(id);
  };
  const location = { pathname, search, assign(url) { this.opened = url; } };
  runInNewContext(page.match(/<script>([\s\S]*?)<\/script>/)[1], {
    window: { addEventListener(type, handler) { if (type === "load") handler(); } },
    document: { getElementById }, navigator: { userAgent, ...extraNav }, location, URLSearchParams,
  });
  return { ...Object.fromEntries(elements), location };
}

test("download landing opens a validated song on desktop and offers the matching installer", () => {
  assert.match(readFileSync("site/_redirects", "utf8"), /^\/play\/\*\s+\/play\s+200$/m);
  for (const [ua, os] of [["Windows NT", "windows"], ["Macintosh", "mac"], ["X11 Linux", "linux"]]) {
    const page = landing(ua);
    assert.equal(page.location.opened, "tapedeck://play/dQw4w9WgXcQ?t=42");
    assert.equal(page.download.href, "/download/" + os);
    assert.equal(page.preview.href, "https://song.link/y/dQw4w9WgXcQ");
  }
  for (const [ua, extraNav] of [
    ["Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 Chrome/126.0.0.0", {}],
    ["Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/126.0.0.0", { userAgentData: { platform: "Chrome OS" } }],
  ]) {
    const page = landing(ua, "/play/dQw4w9WgXcQ", "?t=42", extraNav);
    assert.ok(!page.location.opened);
    assert.equal(page.download.href, "/#chromebook");
    assert.equal(page.download.textContent, "Set up on Chromebook");
    assert.equal(page.download.hidden, false);
  }
  for (const ua of ["iPhone", "Android Linux", "Macintosh Mobile/15E148"]) {
    assert.ok(!landing(ua).location.opened);
  }
  assert.ok(!landing("Macintosh", "/play/../invalid").location.opened);
  assert.equal(landing("Macintosh", "/play/dQw4w9WgXcQ", "?t=-1").location.opened, "tapedeck://play/dQw4w9WgXcQ");
});

test("a delayed gesture joins the current host position and an expired snapshot ends playback", async t => {
  const p = follower({ blocked: true });
  t.after(() => p.session.detach());
  await p.frame();
  p.audio.loaded();
  p.now += 5000;
  p.prompt.play();
  assert.equal(p.audio.currentTime, 35);
  assert.equal(p.audio.paused, false);
  await p.frame({ expiresAt: new Date(0).toISOString() });
  assert.ok(p.request.signal.aborted);
  assert.ok(p.audio.paused);
  assert.ok(!p.host);
});

test("a replaced catalog response cannot overwrite the host's new song or pause", async t => {
  let resolve;
  const p = follower({ getTrack: url => url.endsWith("aaaaaaaaaaa") ?
    new Promise(done => { resolve = done; }) : { video_id: "bbbbbbbbbbb" } });
  t.after(() => p.session.detach());
  await p.frame();
  await p.frame({ itemId: "bbbbbbbbbbb", paused: true });
  resolve({ video_id: "aaaaaaaaaaa" });
  await tick();
  assert.equal(p.track.video_id, "bbbbbbbbbbb");
  assert.ok(p.audio.paused);
});

test("the handoff fragment is removed before login or phone navigation can remember it", () => {
  const js = readFileSync("src/tapedeck/web/app.js", "utf8");
  const location = { hash: link };
  const history = { replaceState(state, title, hash) { location.hash = hash; } };
  const takeLink = runInNewContext(js.match(/^function takeLink\(\)[\s\S]*?^}/m)[0] + "\ntakeLink", {location, history});
  assert.equal(takeLink(), link);
  assert.equal(location.hash, "#/discover");
  assert.equal(takeLink(), null);
});
