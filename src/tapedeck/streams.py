"""Stream URL resolution, bounded LIFO prefetching, and YouTube reachability health.

Each `StreamManager` owns its own URL cache, singleflight table, generation counters,
prefetch queue, and health state so isolated runtimes never share mutable globals.
"""
from __future__ import annotations

import collections
import copy
import logging
import math
import os
import re
import shlex
import subprocess
import threading
import time
from collections.abc import Callable
from urllib.parse import parse_qs, urlparse

import requests

from . import config, stream
from .models import Unreachable

logger = logging.getLogger("tapedeck")

VIDEO_ID = re.compile(r"[A-Za-z0-9_-]{11}")
CHECK_VIDEO = "MX7FSAnRPug"  # a stable, ordinary song used to test that YouTube audio is reachable
BLOCKED_TRIGGER_EVERY = 2 * 3600
BOT_CHECK_TRIGGER_EVERY = 15 * 60  # a bot-flagged exit refuses every song, so don't wait two hours to move
BOT_CHECK = "YouTube bot check"  # the health detail that says so
READING_KEPT = 6 * 3600  # a player can ask for more of a song this long after the last part, as long as YouTube's addresses live
PREFETCH_MAX = 32
PREFETCH_WORKERS = 2  # each lookup takes YouTube ~2-3 s; two at a time keeps it gentle
LOOKUP_WAIT = 30.0  # seconds anyone waits for a lookup, on a thread every other request shares


class _BoundedLifoQueue:
    """Bounded LIFO queue (`maxlen=32`) with Queue-compatible `get`/`task_done`/`join`/`qsize`."""

    def __init__(self, maxlen: int = PREFETCH_MAX, lock: threading.Lock | None = None,
                 inflight: set[str] | None = None):
        self.maxlen = maxlen
        self._lock = lock if lock is not None else threading.Lock()
        self._inflight = inflight if inflight is not None else set()
        self._q: collections.deque[str | None] = collections.deque()
        self._cond = threading.Condition(self._lock)
        self._unfinished = 0

    def put_if_new(self, vid: str) -> bool:
        with self._cond:
            if vid in self._inflight:
                return False
            if len(self._q) >= self.maxlen:
                evicted = self._q.popleft()
                if evicted is not None:
                    self._inflight.discard(evicted)
                self._unfinished = max(0, self._unfinished - 1)
            self._inflight.add(vid)
            self._q.append(vid)
            self._unfinished += 1
            self._cond.notify()
            return True

    def get(self) -> str | None:
        with self._cond:
            while not self._q:
                self._cond.wait()
            return self._q.pop()

    def task_done(self, vid: str | None = None) -> None:
        with self._cond:
            if vid is not None:
                self._inflight.discard(vid)
            self._unfinished = max(0, self._unfinished - 1)
            if self._unfinished == 0:
                self._cond.notify_all()

    def drain(self) -> None:
        with self._cond:
            self._q.clear()
            self._inflight.clear()
            self._unfinished = 0
            self._cond.notify_all()

    def stop(self, count: int) -> None:
        with self._cond:
            for _ in range(count):
                self._q.append(None)
            self._cond.notify_all()

    def join(self) -> None:
        with self._cond:
            while self._unfinished > 0:
                self._cond.wait()

    def qsize(self) -> int:
        with self._cond:
            return len(self._q)


def own_copy(exc: Exception) -> Exception:
    """The error for another waiting thread to raise: a copy with no traceback, so two threads don't rewrite one
    traceback while it may still be logged. copy.copy rebuilds it with its own constructor, which keeps the type,
    message and attributes of requests, OSError and yt-dlp errors. A class that can't be rebuilt that way (its
    constructor takes other arguments, as stream.Blocked and a few yt-dlp errors do) is shared as it is: the
    waiter still gets the right error, and only its traceback is shared."""
    try:
        return copy.copy(exc).with_traceback(None)
    except Exception:  # noqa: BLE001 - any failure to rebuild means: share the original
        return exc


def _reap(proc: subprocess.Popen) -> None:
    try:
        proc.wait()
    except Exception:
        logger.debug("reaping TAPEDECK_ON_STREAM_BLOCKED failed", exc_info=True)


class StreamManager:
    """Owns stream URL caching, singleflight resolution, background prefetching, and YouTube health."""

    def __init__(
        self,
        *,
        resolve_fn: Callable[[str], str] | None = None,
        reset_fast_fn: Callable[[], None] | None = None,
        http_get_fn: Callable | None = None,
        on_prefetch_resolve: Callable[[str], str] | None = None,
        on_check_resolve: Callable[..., str] | None = None,
        on_bot_check: Callable[[str], None] | None = None,
        on_prefetch: Callable[[list[str]], int] | None = None,
        on_ensure_prefetchers: Callable[[], None] | None = None,
        popen_fn: Callable | None = None,
        streams_ref: Callable[[], dict[str, tuple[str, float]]] | None = None,
        inflight_ref: Callable[[], dict[str, list]] | None = None,
        prefetch_max: int = PREFETCH_MAX,
        prefetch_workers: int = PREFETCH_WORKERS,
    ):
        self._resolve_fn = resolve_fn
        self._reset_fast_fn = reset_fast_fn
        self._http_get_fn = http_get_fn
        self._on_prefetch_resolve = on_prefetch_resolve
        self._on_check_resolve = on_check_resolve
        self._on_bot_check = on_bot_check
        self._on_prefetch = on_prefetch
        self._on_ensure_prefetchers = on_ensure_prefetchers
        self._popen_fn = popen_fn
        self._streams_ref = streams_ref
        self._inflight_ref = inflight_ref
        self._prefetch_workers_limit = prefetch_workers

        self._streams: dict[str, tuple[str, float]] = {}
        self._streams_inflight: dict[str, list] = {}  # video_id -> [Event, url | None, Exception | None]
        self._streams_lock = threading.Lock()
        self._streams_gen: dict[str, int] = {}
        self._reset_epoch: int = 0
        self._reading: dict[int, float] = {}  # a player and its song, as one hash -> when it last got a part from YouTube
        self._closed: bool = False

        self._health: dict = {"youtube": None, "at": None, "detail": "not checked yet", "switch_requested": None}
        self._health_lock = threading.Lock()
        self._vpn_switching = False

        self._prefetching: set[str] = set()
        self._prefetch_lock = threading.Lock()
        self._prefetch_q = _BoundedLifoQueue(prefetch_max, lock=self._prefetch_lock, inflight=self._prefetching)
        self._prefetch_workers: list[threading.Thread] = []

    def _streams_map(self) -> dict[str, tuple[str, float]]:
        return self._streams_ref() if self._streams_ref is not None else self._streams

    def _inflight_map(self) -> dict[str, list]:
        return self._inflight_ref() if self._inflight_ref is not None else self._streams_inflight

    def health_snapshot(self) -> dict:
        with self._health_lock:
            return dict(self._health)

    def note_stream(self, ok: bool, detail: str = "") -> None:
        with self._health_lock:
            self._health.update(youtube=ok, at=time.time(), detail=detail or ("ok" if ok else "refused"))
        if not ok:
            self._request_vpn_switch(every=BOT_CHECK_TRIGGER_EVERY if detail == BOT_CHECK else BLOCKED_TRIGGER_EVERY)

    def note_bot_check(self, video_id: str) -> None:
        """YouTube asked for a sign-in: the exit is flagged, so ask for another one now (at most every 15 minutes)."""
        logger.warning("YouTube bot check on %s; asking for another VPN exit", video_id)
        self.note_stream(False, BOT_CHECK)

    def _request_vpn_switch(self, every: float = BLOCKED_TRIGGER_EVERY) -> None:
        """Run TAPEDECK_ON_STREAM_BLOCKED (e.g. kick the VPN auto-switch job), at most once per `every` seconds."""
        cmd = os.environ.get("TAPEDECK_ON_STREAM_BLOCKED")
        if not cmd:
            return
        try:
            argv = shlex.split(cmd)
        except (ValueError, IndexError):
            logger.warning("TAPEDECK_ON_STREAM_BLOCKED has invalid shell syntax; ignoring")
            return
        if not argv:
            return
        with self._health_lock:
            last = self._health["switch_requested"]
            if self._vpn_switching or (last and time.time() - last < every):
                return
            self._vpn_switching = True
        proc = None
        popen = self._popen_fn or subprocess.Popen
        try:
            proc = popen(argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        except OSError:
            logger.exception("TAPEDECK_ON_STREAM_BLOCKED could not start")
            return
        finally:
            with self._health_lock:
                if proc is not None:
                    self._health["switch_requested"] = time.time()
                self._vpn_switching = False
        logger.warning("YouTube refused audio; ran TAPEDECK_ON_STREAM_BLOCKED")
        try:
            threading.Thread(target=_reap, args=(proc,), name="tapedeck-vpn-reap", daemon=True).start()
        except RuntimeError:
            logger.warning("could not start reaper thread for TAPEDECK_ON_STREAM_BLOCKED")

    def check_stream(self, video_id: str = CHECK_VIDEO) -> tuple[bool, str]:
        """Resolve a fresh audio URL and fetch its first bytes twice, the way playback does."""
        import yt_dlp
        http_get = self._http_get_fn or requests.get
        try:
            if self._on_check_resolve is not None:
                url = self._on_check_resolve(video_id, fresh=True)
            else:
                url = self.resolve(video_id, fresh=True)
            codes = []
            for _ in range(2):
                r = http_get(url, headers={"Range": "bytes=0-1023", "User-Agent": config.UA}, timeout=20,
                             proxies=config.proxies())
                codes.append(r.status_code)
            ok, detail = all(c == 206 for c in codes), f"audio fetch {codes}"
        except stream.Blocked:
            ok, detail = False, BOT_CHECK
        except (requests.RequestException, yt_dlp.utils.DownloadError, yt_dlp.utils.ExtractorError, Unreachable, stream.Gone) as e:
            ok, detail = False, f"{type(e).__name__}: {config.scrub_proxy_secrets(str(e))[:160]}"
        with self._health_lock:
            self._health.update(youtube=ok, at=time.time(), detail=detail)
        return ok, detail

    def cached(self, video_id: str) -> bool:
        with self._streams_lock:
            hit = self._streams_map().get(video_id)
        return bool(hit and time.time() < hit[1])

    def prefetch(self, video_ids) -> int:
        """Look audio URLs up in the background so the first play starts at once (~3 s cold vs ~0.2 s warm).
        Fire and forget: invalid ids, cached ids and ids already queued are skipped. Returns how many were queued."""
        if self._closed:
            return 0
        batch: list[str] = []
        seen: set[str] = set()
        for vid in list(video_ids or [])[:10]:
            if not isinstance(vid, str) or not VIDEO_ID.fullmatch(vid) or vid in seen or self.cached(vid):
                continue
            seen.add(vid)
            batch.append(vid)
        queued = 0
        for vid in reversed(batch):  # LIFO: first item in the batch pops first
            if self._prefetch_q.put_if_new(vid):
                queued += 1
        if queued:
            (self._on_ensure_prefetchers or self._ensure_prefetchers)()
        return queued

    def _prefetch_work(self) -> None:
        while True:
            vid = self._prefetch_q.get()
            if vid is None:
                return
            try:
                if not self.cached(vid):
                    if self._on_prefetch_resolve is not None:
                        self._on_prefetch_resolve(vid)
                    else:
                        self.resolve(vid)
            except stream.Blocked:
                if self._on_bot_check is not None:
                    self._on_bot_check(vid)
                else:
                    self.note_bot_check(vid)  # a flagged exit shows up here first, before anyone presses play
            except Exception:
                logger.info("prefetch of %s failed; it will be looked up on play", vid, exc_info=True)
            finally:
                self._prefetch_q.task_done(vid)

    def _ensure_prefetchers(self) -> None:
        with self._prefetch_lock:
            if self._closed:
                return
            self._prefetch_workers[:] = [t for t in self._prefetch_workers if t.is_alive()]
            while len(self._prefetch_workers) < self._prefetch_workers_limit:
                t = threading.Thread(target=self._prefetch_work, name="tapedeck-prefetch", daemon=True)
                try:
                    t.start()
                except RuntimeError:
                    logger.warning("could not start prefetch worker thread")
                    break
                self._prefetch_workers.append(t)

    def prefetch_feed(self, shelves: list[dict]) -> None:
        """The songs you're most likely to tap: the first 6 of the first shelf, the first 2 of each other."""
        ids = []
        for i, s in enumerate(shelves):
            songs = [t["video_id"] for t in s.get("items") or [] if t.get("video_id")]
            ids += songs[: 6 if i == 0 else 2]
        chunks = [ids[start:start + 10] for start in range(0, len(ids), 10)]
        pf = self._on_prefetch or self.prefetch
        for chunk in reversed(chunks):
            pf(chunk)

    def resolve(self, video_id: str, fresh: bool = False) -> str:
        """The song's address, known or looked up. The lookup has a thread of its own: while packets are dropped, each
        address of each of YouTube's names takes a whole time limit, minutes in all. One that isn't through after
        LOOKUP_WAIT goes on, and whoever asks for the song again joins it."""
        with self._streams_lock:
            inflight = self._inflight_map()
            slot = None
            if not fresh:
                hit = self._streams_map().get(video_id)
                if hit and time.time() < hit[1]:
                    return hit[0]
                slot = inflight.get(video_id)
            else:
                self._streams_gen[video_id] = self._streams_gen.get(video_id, 0) + 1
                self._streams_map().pop(video_id, None)
            mine = slot is None
            if mine:
                slot = [threading.Event(), None, None]
                lookup = threading.Thread(target=self._look_up, name="tapedeck-lookup", daemon=True, args=(
                    video_id, fresh, slot, self._reset_epoch, self._streams_gen.get(video_id, 0)))
                lookup.start()  # first: a slot whose thread could not start would never be freed
                inflight[video_id] = slot
        (lookup.join if mine else slot[0].wait)(LOOKUP_WAIT)
        if slot[2] is not None:
            # Each waiter raises its own copy: raising one object in several threads rewrites its traceback
            # while the first thread may still be logging it.
            raise slot[2] if mine else own_copy(slot[2])
        if slot[1] is None:
            raise requests.Timeout(f"YouTube didn't answer within {LOOKUP_WAIT:.0f} s")
        return slot[1]

    def _look_up(self, video_id: str, fresh: bool, slot: list, my_epoch: int, my_gen: int) -> None:
        try:
            if fresh:  # YouTube refused the last URL: don't ask again with the same session and visitor id
                (self._reset_fast_fn or stream.reset_fast)()
            resolver = self._resolve_fn or stream.resolve
            if fresh and getattr(resolver, "_supports_use_fast", False):
                url = resolver(video_id, use_fast=False)
            else:
                url = resolver(video_id)
            exp_raw = parse_qs(urlparse(url).query).get("expire", [None])[0]
            try:
                exp_ts = float(exp_raw) if exp_raw is not None else None
            except (TypeError, ValueError):
                exp_ts = None
            if exp_ts is None or not math.isfinite(exp_ts):
                exp_ts = time.time() + 3 * 3600
            expires_at = exp_ts - 600
            with self._streams_lock:
                streams = self._streams_map()
                if self._reset_epoch == my_epoch and self._streams_gen.get(video_id, 0) == my_gen:
                    streams[video_id] = (url, expires_at)
                    if len(streams) > 500:
                        for k in sorted(streams, key=lambda k: streams[k][1])[:100]:
                            streams.pop(k, None)
            slot[1] = url
        except Exception as exc:  # noqa: BLE001 - raised by everyone who waits for it
            slot[2] = exc
        finally:
            with self._streams_lock:
                inflight = self._inflight_map()
                if inflight.get(video_id) is slot:
                    inflight.pop(video_id, None)
            slot[0].set()

    def reading(self, player: int) -> bool:
        """Whether this player is in the middle of YouTube's file of a song (`player`: one hash of both)."""
        with self._streams_lock:
            return time.time() - self._reading.get(player, 0) < READING_KEPT

    def note_reading(self, player: int, on: bool = True) -> None:
        with self._streams_lock:
            self._reading.pop(player, None)
            if on:
                self._reading[player] = time.time()  # now the last one: the first is the oldest
                if len(self._reading) > 2000:
                    del self._reading[next(iter(self._reading))]

    def reset(self) -> None:
        with self._streams_lock:
            self._reset_epoch += 1
            self._reading.clear()
            streams = self._streams_map()
            inflight = self._inflight_map()
            for k in set(streams) | set(inflight) | set(self._streams_gen):
                self._streams_gen[k] = self._streams_gen.get(k, 0) + 1
            streams.clear()
            inflight.clear()  # a lookup under way still uses the old network: nobody new waits for it
        with self._health_lock:
            self._health.update(youtube=None, at=None, detail="not checked yet", switch_requested=None)
            self._vpn_switching = False
        self._prefetch_q.drain()

    def close(self) -> None:
        with self._prefetch_lock:
            self._closed = True
            alive = sum(1 for t in self._prefetch_workers if t.is_alive())
            self._prefetch_workers.clear()
        self.reset()
        if alive:
            self._prefetch_q.stop(alive)
