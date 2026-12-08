// TapeDeck Service Worker: Stale-While-Revalidate for the app shell, bounded Cache-First for covers.
const SHELL_CACHE = "tapedeck-shell-v1";
const COVER_CACHE = "tapedeck-covers-v1";
const COVER_MAX = 150;
const SHELL_ASSETS = [
  "/",
  "/index.html",
  "/style.css",
  "/icons.css",
  "/app.js",
  "/manifest.webmanifest",
  "/Geist-Regular.woff2",
  "/Geist-Medium.woff2",
  "/Geist-SemiBold.woff2",
  "/GeistMono-Regular.woff2",
  "/phosphor.woff2",
  "/phosphor-fill.woff2",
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
    event.respondWith(
      caches.open(COVER_CACHE).then(async (cache) => {
        const hit = await cache.match(req);
        if (hit) return hit;
        const resp = await fetch(req);
        if (resp.ok) {
          cache.put(req, resp.clone()).then(() => trimCoverCache(cache)).catch(() => {});
        }
        return resp;
      })
    );
    return;
  }

  if (url.pathname.startsWith("/api/")) return;

  // App shell: Stale-While-Revalidate for instant cold/warm PWA launch.
  event.respondWith(
    caches.open(SHELL_CACHE).then(async (cache) => {
      const hit = await cache.match(req);
      const net = fetch(req).then((resp) => {
        if (resp.ok) cache.put(req, resp.clone()).catch(() => {});
        return resp;
      }).catch(() => hit);
      return hit || net;
    })
  );
});
