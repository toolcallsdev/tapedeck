"""Artwork proxy cache (in-memory LRU + disk cache + singleflight + background warmer).

Each `CoverCache` owns its own memory LRU, inflight table, failure backoff map, disk
prune counter, worker pool, and cookieless HTTP session so isolated runtimes never
share cover state.
"""
from __future__ import annotations

import contextlib
import hashlib
import http.cookiejar
import logging
import os
import re
import threading
import time
from collections import OrderedDict
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import requests
from requests.adapters import HTTPAdapter

from . import config

logger = logging.getLogger("tapedeck")

COVER_HOSTS = re.compile(
    r"^https://(lh3\.googleusercontent\.com|yt3\.googleusercontent\.com|yt3\.ggpht\.com|"
    r"i\.ytimg\.com|i\d?\.ytimg\.com|[a-z0-9-]+\.spotifycdn\.com|[a-z0-9-]+\.scdn\.co)/"
)
COVER_MAX_BYTES = 5 * 1024 * 1024
COVERS_KEPT = 400
CARD_PX = 300  # the size the web app asks for on Discover cards (app.js `cover(t)` and `pArt(t, 300)`)
COVER_RETRY = 3600
COVER_DISK_MAX = 3000  # ~40 KB each: about 120 MB at most
_COVER_TMP_STALE_SECS = 300


def cover_url(u: str, size: int) -> str:
    """The upstream URL for `u` at `size` px (JPEG, never WebP); ValueError for a host we don't proxy."""
    if not COVER_HOSTS.match(u):
        raise ValueError("cover host not allowed")
    u = re.sub(r"=w\d+-h\d+.*$", f"=w{size}-h{size}-l90-rj", u)
    u = u.replace("/vi_webp/", "/vi/").replace(".webp", ".jpg")
    if re.match(r"^https://i\d?\.ytimg\.com/vi/[^/?#]+/[^/?#.]+$", u):
        u += ".jpg"  # feed thumbnails sometimes come as ".../hq720" with no extension; YouTube 404s those
    return u


def _quiet(fn) -> None:
    try:
        fn()
    except Exception:
        logger.exception("cover warm failed")


class CoverCache:
    """Owns cover artwork memory LRU, disk cache, singleflight deduplication, and background warming."""

    def __init__(
        self,
        *,
        http_get: Callable | None = None,
        data_dir: Callable[[], Path] | None = None,
        kept: int = COVERS_KEPT,
        max_bytes: int = COVER_MAX_BYTES,
        disk_max: int = COVER_DISK_MAX,
        retry_secs: float = COVER_RETRY,
    ):
        self._http_get_override = http_get
        self._data_dir = data_dir
        self._kept = kept
        self._max_bytes = max_bytes
        self._disk_max = disk_max
        self._retry_secs = retry_secs

        self._covers: OrderedDict[str, tuple[bytes, str, str]] = OrderedDict()
        self._covers_lock = threading.Lock()
        self._covers_inflight: dict[str, threading.Event] = {}
        self._warming: set[str] = set()
        self._cover_failed: dict[str, float] = {}
        self._covers_ref: Callable[[], OrderedDict[str, tuple[bytes, str, str]]] | None = None
        self._failed_ref: Callable[[], dict[str, float]] | None = None
        self._cover_disk_writes = 0
        self._cover_pool: ThreadPoolExecutor | None = None
        self._http: requests.Session | None = None
        self._http_lock = threading.Lock()

    def _covers_map(self) -> OrderedDict[str, tuple[bytes, str, str]]:
        return self._covers_ref() if self._covers_ref is not None else self._covers

    def _failed_map(self) -> dict[str, float]:
        return self._failed_ref() if self._failed_ref is not None else self._cover_failed

    def http_session(self) -> requests.Session:
        if self._http is None:
            with self._http_lock:
                if self._http is None:
                    s = requests.Session()
                    # Shared by every user and CDN: never keep or replay a cookie (tapedeck stays anonymous upstream).
                    s.cookies.set_policy(http.cookiejar.DefaultCookiePolicy(allowed_domains=[]))
                    adapter = HTTPAdapter(pool_connections=32, pool_maxsize=64)
                    s.mount("https://", adapter)
                    s.mount("http://", adapter)
                    self._http = s
        return self._http

    def reset_http(self) -> None:
        """Close and clear the shared HTTP session so proxy changes apply to /api/cover and /api/stream immediately."""
        with self._http_lock:
            old = self._http
            self._http = None
        if old is not None:
            with contextlib.suppress(OSError, RuntimeError):
                old.close()

    def http_get(self, url: str, **kwargs):
        if self._http_get_override is not None:
            return self._http_get_override(url, **kwargs)
        return self.http_session().get(url, **kwargs)

    def _fetch_cover(self, u: str):
        return self.http_get(
            u,
            headers={"User-Agent": config.UA},
            timeout=15,
            proxies=config.proxies(),
            allow_redirects=False,
            stream=True,
        )

    def disk_path(self, u: str) -> Path:
        base = self._data_dir() if self._data_dir is not None else config.data_dir()
        d = base / "covers"
        h = hashlib.sha256(u.encode()).hexdigest()[:32]
        return d / h

    def disk_read(self, u: str, touch: bool = True) -> tuple[bytes, str, str] | None:
        p = self.disk_path(u)
        try:
            raw = p.read_bytes()
        except OSError:
            return None
        if raw[:3] == b"\xff\xd8\xff":
            ctype = "image/jpeg"
        elif raw[:4] == b"\x89PNG":
            ctype = "image/png"
        else:
            return None
        with contextlib.suppress(OSError):
            if touch and time.time() - p.stat().st_mtime > 3600:
                os.utime(p, None)
        etag = f'"{hashlib.sha256(raw).hexdigest()[:16]}"'
        return raw, ctype, etag

    def disk_write(self, u: str, data: bytes) -> None:
        p = self.disk_path(u)
        tmp = p.with_name(f"{p.name}.{threading.get_ident()}.tmp")
        try:
            p.parent.mkdir(parents=True, exist_ok=True)
            tmp.write_bytes(data)
            tmp.replace(p)
        except OSError:
            with contextlib.suppress(OSError):
                tmp.unlink(missing_ok=True)
            return
        with self._covers_lock:
            self._cover_disk_writes += 1
            should_prune = (self._cover_disk_writes % 50 == 0)
        if should_prune:
            self.disk_prune(p.parent)

    def disk_prune(self, d: Path, keep: int | None = None) -> int:
        """Keep the newest `keep` covers; the oldest go first. Also removes stale `.tmp` files (>5 min)."""
        limit = self._disk_max if keep is None else keep
        try:
            entries = list(d.iterdir())
        except OSError:
            return 0
        now = time.time()
        stamped = []
        for f in entries:
            if f.suffix == ".tmp":
                with contextlib.suppress(OSError):
                    if now - f.stat().st_mtime > _COVER_TMP_STALE_SECS:
                        f.unlink(missing_ok=True)
                continue  # another worker may still be writing fresh .tmp files
            with contextlib.suppress(OSError):  # gone since the listing (renamed, or pruned by another pass)
                stamped.append((f.stat().st_mtime, f))
        files = [f for _, f in sorted(stamped, key=lambda x: x[0])]
        gone = 0
        for f in files[: max(0, len(files) - limit)]:
            with contextlib.suppress(OSError):
                f.unlink()
                gone += 1
        return gone

    def has(self, u: str) -> bool:
        """The cover is here already, in memory or on disk, so `get` won't ask YouTube for it."""
        with self._covers_lock:
            if u in self._covers_map():
                return True
        return self.disk_read(u, touch=False) is not None

    def get(self, u: str, *, fetch_fn: Callable[[str], object] | None = None,
            keep: Callable[[], bool] = lambda: True) -> tuple[bytes, str, str] | str:
        """(bytes, content type, ETag) for an upstream cover URL: from memory, the disk cache, or fetched once. One fetch
        per URL at a time; a second ask (a browser while the warm-up fetches it) waits for that one. An error line when
        the upstream has no usable image. While `keep()` is false it leaves no trace on disk: for a person whose listening
        history is encrypted, the pictures they look at would show it."""
        hit = None
        wait_ev = None
        owner = False
        while True:
            with self._covers_lock:
                covers = self._covers_map()
                hit = covers.get(u)
                if hit:
                    covers.move_to_end(u)
                    break
                wait_ev = self._covers_inflight.get(u)
                if wait_ev is None:
                    wait_ev = threading.Event()
                    self._covers_inflight[u] = wait_ev
                    owner = True
                    break
            wait_ev.wait(timeout=16)
            wait_ev = None
        if hit:
            return hit
        try:
            disk_hit = self.disk_read(u, touch=keep())
            if disk_hit:
                data, ctype, etag = disk_hit
            else:
                r = (fetch_fn or self._fetch_cover)(u)
                try:
                    ctype = r.headers.get("content-type", "").split(";")[0]
                    if r.status_code != 200 or ctype not in ("image/jpeg", "image/png"):
                        return f"cover unavailable ({r.status_code} {ctype})"
                    buf = bytearray()
                    for chunk in r.iter_content(64 * 1024):
                        buf.extend(chunk)
                        if len(buf) > self._max_bytes:
                            return "cover too large"
                    data = bytes(buf)
                finally:
                    r.close()
                etag = f'"{hashlib.sha256(data).hexdigest()[:16]}"'
                if keep():
                    self.disk_write(u, data)
                    if not keep():  # encrypted just now: the folder may have been emptied before this was written
                        self.disk_path(u).unlink(missing_ok=True)
            with self._covers_lock:
                covers = self._covers_map()
                covers[u] = (data, ctype, etag)
                while len(covers) > self._kept:
                    covers.popitem(last=False)
            return data, ctype, etag
        finally:
            if owner:
                with self._covers_lock:
                    ev = self._covers_inflight.pop(u, None)
                if ev:
                    ev.set()

    def _get_pool(self) -> ThreadPoolExecutor:
        with self._covers_lock:
            if self._cover_pool is None:
                self._cover_pool = ThreadPoolExecutor(max_workers=4, thread_name_prefix="tapedeck-covers")
            return self._cover_pool

    def _claim_uncached(self, feed: dict, size: int) -> list[str]:
        urls = []
        for s in feed.get("shelves") or []:
            for t in s.get("items") or []:
                c = t.get("cover")
                if c and COVER_HOSTS.match(c):
                    u = cover_url(c, size)
                    with self._covers_lock:
                        covers = self._covers_map()
                        failed = self._failed_map().get(u)
                        if u in covers or u in self._warming or (failed and time.monotonic() - failed < self._retry_secs):
                            continue  # cached, being fetched, or failed lately (asked again after retry_secs)
                        self._warming.add(u)
                    urls.append(u)
        return urls

    def _warm_one(self, u: str, *, get_fn: Callable[[str], tuple[bytes, str, str] | str] | None = None) -> bool:
        try:
            try:
                ok_ = not isinstance((get_fn or self.get)(u), str)
            except requests.RequestException:
                ok_ = False
            with self._covers_lock:
                failed = self._failed_map()
                if ok_:
                    failed.pop(u, None)
                else:
                    failed[u] = time.monotonic()
                    if len(failed) > 2000:  # bounded: forget the oldest half
                        for k in sorted(failed, key=failed.get)[:1000]:
                            failed.pop(k, None)
            return ok_
        finally:
            with self._covers_lock:
                self._warming.discard(u)

    def warm(self, feed: dict, size: int = CARD_PX, *, get_fn=None) -> int:
        """Fetch a feed's card covers into the cache before a browser asks. Returns how many were fetched now."""
        urls = self._claim_uncached(feed, size)
        if not urls:
            return 0
        pool = self._get_pool()
        futs = []
        for i, u in enumerate(urls):
            try:
                futs.append(pool.submit(self._warm_one, u, get_fn=get_fn))
            except RuntimeError:
                with self._covers_lock:
                    for rem in urls[i:]:
                        self._warming.discard(rem)
                break
        return sum(f.result() for f in futs)

    def warm_later(self, feed: dict, *, get_fn=None) -> None:
        urls = self._claim_uncached(feed, CARD_PX)
        if not urls:
            return
        pool = self._get_pool()
        for i, u in enumerate(urls):
            try:
                pool.submit(_quiet, lambda u=u: self._warm_one(u, get_fn=get_fn))
            except RuntimeError:
                with self._covers_lock:
                    for rem in urls[i:]:
                        self._warming.discard(rem)
                break

    def reset(self) -> None:
        with self._covers_lock:
            self._covers_map().clear()
            self._warming.clear()
            self._failed_map().clear()
            self._cover_disk_writes = 0

    def close(self) -> None:
        with self._covers_lock:
            pool = self._cover_pool
            self._cover_pool = None
            self._warming.clear()
        if pool is not None:
            pool.shutdown(wait=False, cancel_futures=True)
        with self._http_lock:
            sess = self._http
            self._http = None
        if sess is not None:
            with contextlib.suppress(Exception):
                sess.close()
