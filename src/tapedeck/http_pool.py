"""Shared in-process TTL cache (monotonic, LRU + expired-first, single-flight) and per-thread HTTP session pools."""
import contextlib
import threading
import time
from collections import OrderedDict
from collections.abc import Callable
from http.cookiejar import DefaultCookiePolicy
from typing import Any

import requests
from requests.adapters import HTTPAdapter

_MISSING = object()
_local = threading.local()
_SESSION_EPOCH = 0
_EPOCH_LOCK = threading.Lock()


class _Flight:
    __slots__ = ("error", "event", "ok", "value")

    def __init__(self):
        self.event = threading.Event()
        self.ok = False
        self.value: Any = None
        self.error: BaseException | None = None


class TTLCache:
    """Thread-safe bounded TTL cache with monotonic expiry, expired-first LRU eviction, and per-key single-flight."""

    def __init__(self, max_size: int = 500, *, clock: Callable[[], float] = time.monotonic):
        self.max_size = max(1, int(max_size))
        self._clock = clock
        self._lock = threading.Lock()
        self._entries: OrderedDict[Any, tuple[float, Any, float | None]] = OrderedDict()
        self._inflight: dict[Any, _Flight] = {}

    @staticmethod
    def _ttl_for(ttl: float | Callable[[Any], float], value: Any) -> float:
        return float(ttl(value)) if callable(ttl) else float(ttl)

    def _evict_locked(self, now: float) -> None:
        expired = [k for k, (ts, _, exp_ttl) in self._entries.items() if exp_ttl is not None and now - ts >= exp_ttl]
        for k in expired:
            del self._entries[k]
        while len(self._entries) > self.max_size:
            self._entries.popitem(last=False)

    def lookup(self, key: Any, ttl: float | Callable[[Any], float]) -> tuple[bool, Any]:
        """Return (hit, value), advancing LRU position on hit and purging expired entries on miss."""
        now = self._clock()
        with self._lock:
            entry = self._entries.get(key)
            if entry is None:
                return False, None
            ts, val, _ = entry
            if now - ts < self._ttl_for(ttl, val):
                self._entries.move_to_end(key)
                return True, val
            del self._entries[key]
            return False, None

    def get(self, key: Any, ttl: float | Callable[[Any], float], default: Any = None) -> Any:
        found, val = self.lookup(key, ttl)
        return val if found else default

    def set(self, key: Any, value: Any, ttl: float | Callable[[Any], float] | None = None) -> None:
        now = self._clock()
        stored_ttl = self._ttl_for(ttl, value) if ttl is not None else None
        with self._lock:
            self._entries[key] = (now, value, stored_ttl)
            self._entries.move_to_end(key)
            if len(self._entries) > self.max_size:
                self._evict_locked(now)

    def get_or_load(
        self,
        key: Any,
        ttl: float | Callable[[Any], float],
        loader: Callable[[], Any],
        *,
        cache_if: Callable[[Any], bool] | None = None,
        copy: Callable[[Any], Any] | None = None,
    ) -> Any:
        """Return cached value or run `loader()` once per concurrent miss key; waiters retry if the leader raises."""
        failed_waits = 0
        while True:
            now = self._clock()
            with self._lock:
                entry = self._entries.get(key)
                if entry is not None:
                    ts, val, _ = entry
                    if now - ts < self._ttl_for(ttl, val):
                        self._entries.move_to_end(key)
                        return copy(val) if copy else val
                    del self._entries[key]
                flight = self._inflight.get(key)
                if flight is None:
                    flight = _Flight()
                    self._inflight[key] = flight
                    owner = True
                else:
                    owner = False

            if owner:
                try:
                    val = loader()
                    should_cache = True if cache_if is None else bool(cache_if(val))
                    stored_ttl = self._ttl_for(ttl, val)
                    done_now = self._clock()
                except BaseException as e:
                    with self._lock:
                        flight.ok = False
                        flight.error = e
                        self._inflight.pop(key, None)
                        flight.event.set()
                    raise
                with self._lock:
                    if should_cache:
                        self._entries[key] = (done_now, val, stored_ttl)
                        self._entries.move_to_end(key)
                        if len(self._entries) > self.max_size:
                            self._evict_locked(done_now)
                    flight.ok = True
                    flight.value = val
                    self._inflight.pop(key, None)
                    flight.event.set()
                return copy(val) if copy else val

            flight.event.wait()
            if flight.ok:
                return copy(flight.value) if copy else flight.value
            failed_waits += 1
            if failed_waits >= 2 and flight.error is not None:
                raise flight.error

    def pop(self, key: Any, default: Any = None) -> Any:
        with self._lock:
            entry = self._entries.pop(key, _MISSING)
            return default if entry is _MISSING else entry[1]

    def clear(self) -> None:
        with self._lock:
            self._entries.clear()

    def __len__(self) -> int:
        with self._lock:
            return len(self._entries)

    def __contains__(self, key: Any) -> bool:
        with self._lock:
            return key in self._entries

    def __getitem__(self, key: Any) -> tuple[float, Any]:
        with self._lock:
            ts, val, _ = self._entries[key]
            return ts, val


def thread_session(
    name: str,
    *,
    cookies: bool = False,
    pool_maxsize: int = 32,
    headers: dict[str, str] | None = None,
) -> requests.Session:
    """Return a per-thread pooled `requests.Session` (cookie-less by default to keep callers anonymous)."""
    epoch = _SESSION_EPOCH
    if getattr(_local, "epoch", None) != epoch:
        old_sessions: dict[tuple[str, bool], requests.Session] | None = getattr(_local, "sessions", None)
        if isinstance(old_sessions, dict):
            for old in old_sessions.values():
                with contextlib.suppress(OSError, RuntimeError):
                    old.close()
            old_sessions.clear()
        _local.epoch = epoch
    sessions: dict[tuple[str, bool], requests.Session] | None = getattr(_local, "sessions", None)
    if sessions is None:
        sessions = {}
        _local.sessions = sessions
    key = (name, bool(cookies))
    s = sessions.get(key)
    if s is None:
        s = requests.Session()
        adapter = HTTPAdapter(pool_connections=pool_maxsize, pool_maxsize=pool_maxsize)
        s.mount("https://", adapter)
        s.mount("http://", adapter)
        if not cookies:
            s.cookies.set_policy(DefaultCookiePolicy(allowed_domains=[]))
        if headers:
            s.headers.update(headers)
        sessions[key] = s
    elif headers:
        for k, v in headers.items():
            s.headers.setdefault(k, v)
    return s


def reset_all_thread_sessions() -> None:
    """Advance the session epoch so every thread recreates its pooled HTTP sessions (for example after proxy changes)."""
    global _SESSION_EPOCH
    with _EPOCH_LOCK:
        _SESSION_EPOCH += 1
    old_sessions: dict[tuple[str, bool], requests.Session] | None = getattr(_local, "sessions", None)
    if isinstance(old_sessions, dict):
        for old in old_sessions.values():
            with contextlib.suppress(OSError, RuntimeError):
                old.close()
        old_sessions.clear()
    _local.epoch = _SESSION_EPOCH


def reset_thread_session(name: str, *, cookies: bool = False) -> None:
    """Drop and close the current thread's pooled session for `(name, cookies)`, if any."""
    sessions: dict[tuple[str, bool], requests.Session] | None = getattr(_local, "sessions", None)
    if isinstance(sessions, dict):
        old = sessions.pop((name, bool(cookies)), None)
        if old is not None:
            old.close()


def _content_length(headers) -> int | None:
    if not headers:
        return None
    for k, v in headers.items():
        if str(k).lower() == "content-length":
            try:
                return int(v)
            except (TypeError, ValueError):
                return None
    return None


def fetch_limited(
    session,
    url: str,
    *,
    max_bytes: int = 4 * 1024 * 1024,
    timeout: tuple[float, float] | float = (5, 15),
    method: str = "GET",
    **kwargs,
):
    """Stream an HTTP response, enforce `max_bytes`, and always close the underlying response."""
    if method.upper() == "GET":
        resp = session.get(url, stream=True, timeout=timeout, **kwargs)
    else:
        resp = session.request(method, url, stream=True, timeout=timeout, **kwargs)
    try:
        cl = _content_length(getattr(resp, "headers", None))
        if cl is not None and cl > max_bytes:
            raise ValueError(f"Response from {url} exceeds limit of {max_bytes} bytes")
        buf = bytearray()
        for chunk in resp.iter_content(chunk_size=65536):
            if not chunk:
                continue
            buf.extend(chunk)
            if len(buf) > max_bytes:
                raise ValueError(f"Response from {url} exceeds limit of {max_bytes} bytes")
        data = bytes(buf)
        if isinstance(resp, requests.Response):
            resp._content = data
            resp._content_consumed = True
        else:
            resp.content = data
        return resp
    finally:
        resp.close()
