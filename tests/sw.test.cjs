// The service worker keeps a page and its scripts together, both from the network or both from the cache, and renews the cache at every visit.
const { readFileSync } = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");

// A worker whose network answers with `net(path)` and whose cache holds an older copy of everything ("cache"). As in a browser, a
// cache opens in a later task, and the page takes an answer's body as soon as it gets it: nobody can clone it after that.
function worker(net) {
  const on = {}, wait = (fn) => { setTimeout(fn, 5, null); }, kept = new Map(), at = (req) => new URL(req.url).pathname;
  const self = { addEventListener: (name, fn) => { on[name] = fn; }, location: { origin: "http://x" } };
  const put = async (req, resp) => { kept.set(at(req), await resp.text()); };
  const caches = { match: async (req) => new Response(kept.get(at(req)) || "cache"), open: () => new Promise((done) => setTimeout(done, 0, { put })) };
  vm.runInNewContext(readFileSync(path.join(__dirname, "../src/tapedeck/web/sw.js"), "utf8"), { self, caches, fetch: (req) => net(at(req)), URL, Response, setTimeout: wait, Promise });
  return async (to, mode = "no-cors") => {
    const waits = [];
    let body;
    on.fetch({ request: { method: "GET", url: `http://x${to}`, mode }, waitUntil: (p) => waits.push(p), respondWith: (p) => { body = p.then((r) => r.text()); } });
    await Promise.all(waits);
    return body;
  };
}
const answer = (status = 200) => new Response("net", { status });
const later = (r) => new Promise((done) => setTimeout(done, 60, r));

test("a page from the network waits for its own script", async () => {
  const get = worker((p) => (p === "/" ? Promise.resolve(answer()) : later(answer())));
  assert.deepEqual([await get("/", "navigate"), await get("/app.js")], ["net", "net"]);
});
test("a page from the cache keeps the script that was kept with it", async () => {
  const get = worker((p) => (p === "/" ? later(answer()) : Promise.resolve(answer())));
  assert.deepEqual([await get("/", "navigate"), await get("/app.js")], ["cache", "cache"]);
});
test("no answer, and a proxy's error while the server restarts, open the kept app", async () => {
  for (const net of [() => Promise.reject(new Error("offline")), () => Promise.resolve(answer(502))]) {
    const get = worker(net);
    assert.deepEqual([await get("/", "navigate"), await get("/app.js")], ["cache", "cache"]);
  }
});
test("a worker that just started asks the network first", async () => {
  assert.equal(await worker(() => Promise.resolve(answer()))("/wrapped.js"), "net");
});
test("every visit renews the kept app", async () => {
  let up = true;
  const get = worker(() => (up ? Promise.resolve(answer()) : Promise.reject(new Error("offline"))));
  await get("/", "navigate");
  await get("/app.js");
  up = false;
  assert.deepEqual([await get("/", "navigate"), await get("/app.js"), await get("/ui.js")], ["net", "net", "cache"]);
});
