// The service worker keeps a page and its scripts together: both from the network, or both from the cache.
const { readFileSync } = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");

// A worker whose network answers with `net(path)` and whose cache holds an older copy of everything.
function worker(net) {
  const on = {}, wait = (fn) => { setTimeout(fn, 5, null); };
  const self = { addEventListener: (name, fn) => { on[name] = fn; }, location: { origin: "http://x" } };
  const caches = { match: async () => ({ ok: true, status: 200, from: "cache" }), open: async () => ({ put: async () => {} }) };
  vm.runInNewContext(readFileSync(path.join(__dirname, "../src/tapedeck/web/sw.js"), "utf8"), { self, caches, fetch: (req) => net(new URL(req.url).pathname), URL, Response, setTimeout: wait, Promise });
  return (at, mode = "no-cors") => new Promise((done, fail) => on.fetch({ request: { method: "GET", url: `http://x${at}`, mode }, waitUntil() {}, respondWith: (p) => p.then((r) => done(r.from), fail) }));
}
const answer = (status = 200) => ({ ok: status < 400, status, from: "net", clone() { return this; } });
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
