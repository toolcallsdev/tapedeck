// TapeDeck Service Worker: network-first app shell (cache when offline or slow), bounded cache-first covers.
// v2: v1 served a stale shell after updates and kept covers under URLs that held the session token.
const SHELL_CACHE = "tapedeck-shell-v6";
const COVER_CACHE = "tapedeck-covers-v2";
const SHELL_WAIT_MS = 2500;
const COVER_MAX = 150;
let page = "";  // where the page open now came from: "net", "cache", or not known (this worker just started)
const SHELL_ASSETS = [
  "/",
  "/index.html",
  "/style.css?v=2",
  "/icons.css?v=2",
  "/ui.js",
  "/handoff.js?v=2",
  "/people.js",
  "/jam.js",
  "/social.js",
  "/settings.js",
  "/books.js",
  "/app.js?v=2",
  "/wrapped.js",
  "/manifest.webmanifest",
  "/Geist-Regular.woff2",
  "/Geist-Medium.woff2",
  "/Geist-SemiBold.woff2",
  "/Geist-Bold.woff2",
  "/Geist-Black.woff2",
  "/GeistMono-Regular.woff2",
  "/Archivo-ExpandedBlack.woff2",
  "/phosphor.woff2?v=3",
  "/phosphor-fill.woff2?v=3",
  "/icon-192.png",
  "/apple-touch-icon.png",
];

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches.open(SHELL_CACHE).then((cache) => cache.addAll(SHELL_ASSETS).catch(() => {})).then(() => self.skipWaiting())
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches.keys().then((keys) =>
      Promise.all(keys.filter((k) => k !== SHELL_CACHE && k !== COVER_CACHE).map((k) => caches.delete(k)))
    ).then(() => self.clients.claim())
  );
});

async function trimCoverCache(cache) {
  const keys = await cache.keys();
  if (keys.length <= COVER_MAX) return;
  const drop = keys.slice(0, keys.length - COVER_MAX);
  await Promise.all(drop.map((k) => cache.delete(k)));
}

self.addEventListener("fetch", (event) => {
  const req = event.request;
  if (req.method !== "GET") return;
  const url = new URL(req.url);
  if (url.origin !== self.location.origin) return;

  // Never intercept audio streams or non-cover API endpoints.
  if (url.pathname.startsWith("/api/stream/") || url.pathname.startsWith("/mcp")) return;

  if (url.pathname === "/api/cover") {
    // Cached under the URL without the session token: no token at rest in Cache Storage, and a new sign-in still hits.
    const keyUrl = new URL(url);
    keyUrl.searchParams.delete("t");
    const key = keyUrl.toString();
    event.respondWith(
      caches.open(COVER_CACHE).then(async (cache) => {
        const hit = await cache.match(key);
        if (hit) return hit;
        const resp = await fetch(req);
        if (resp.ok) {
          // A fresh Response: a clone would keep resp.url, which still holds the session token, in Cache Storage.
          const copy = resp.clone();
          const clean = new Response(copy.body, { status: copy.status, statusText: copy.statusText, headers: copy.headers });
          event.waitUntil(cache.put(key, clean).then(() => trimCoverCache(cache)).catch(() => {}));
        }
        return resp;
      })
    );
    return;
  }

  if (url.pathname.startsWith("/api/")) return;

  // App shell: the network first, so an update reaches everyone at once and index.html never pairs with an old
  // app.js. If the server is slow (bad Wi-Fi) or unreachable, the cached copy answers after SHELL_WAIT_MS.
  let saved = Promise.resolve();
  const net = fetch(req).then((resp) => {
    if (resp.ok) {
      const copy = resp.clone();  // before the page takes the answer: after that it can't be cloned
      saved = caches.open(SHELL_CACHE).then((c) => c.put(req, copy)).catch(() => {});
    }
    return resp;
  });
  event.waitUntil(net.then(() => saved, () => {}));
  event.respondWith((async () => {
    // A page and its scripts belong together. A page from the network waits for its own, however slow; a page from the
    // cache takes the ones that were kept with it, and the fresh ones are there at the next start.
    const cached = () => caches.match(req, { cacheName: SHELL_CACHE }), opens = req.mode === "navigate";
    const hit = !opens && page === "cache" && await cached();
    if (hit) return hit;
    const slow = new Promise((resolve) => { if (opens || page !== "net") setTimeout(resolve, SHELL_WAIT_MS, null); });
    const first = await Promise.race([net, slow]).catch(() => null);  // offline: use the cache
    const good = first && first.status < 500;  // a proxy says 502 while the server restarts
    if (opens) page = good ? "net" : "cache";
    return good ? first : await cached() || net;
  })());
});
