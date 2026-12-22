"""Runtime DI container owning per-instance feeds, streams, covers, and upstream clients.

Pass an explicit `Runtime(...)` into `Deck(..., runtime=rt)` and `create_app(..., runtime=rt)`
to run completely isolated instances side by side with zero process-global bleed.
"""
from __future__ import annotations

import logging
import queue
import threading
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor

import requests

from . import config, http_pool, stream
from . import outside as outside_mod
from .covers import CoverCache
from .feeds import FeedCache
from .health import SourceHealth, merged
from .streams import StreamManager
from .ytm import YTM, Visitor

logger = logging.getLogger("tapedeck")


class Runtime:
    """Dependency container for a Tapedeck server or Deck instance."""

    def __init__(
        self,
        *,
        feeds: FeedCache | None = None,
        streams: StreamManager | None = None,
        covers: CoverCache | None = None,
        ytm: YTM | None = None,
        outside: outside_mod.Sources | None = None,
        visitor: Visitor | None = None,
        io_pool: ThreadPoolExecutor | None = None,
        ytm_factory: Callable[[float], YTM] | None = None,
        outside_factory: Callable[[], outside_mod.Sources] | None = None,
        visitor_factory: Callable[[], Visitor] | None = None,
        ytm_override: Callable[[], YTM | None] | None = None,
        outside_override: Callable[[], outside_mod.Sources | None] | None = None,
        visitor_override: Callable[[], Visitor | None] | None = None,
        ytm_setter: Callable[[YTM | None], None] | None = None,
        outside_setter: Callable[[outside_mod.Sources | None], None] | None = None,
        visitor_setter: Callable[[Visitor | None], None] | None = None,
    ):
        self.feeds = feeds if feeds is not None else FeedCache()
        self.streams = streams if streams is not None else StreamManager()
        self.covers = covers if covers is not None else CoverCache()

        self.health = SourceHealth()  # the visitor's failures to start, and play reports
        self._ytm = ytm
        self._outside = outside
        self._visitor = visitor
        self._ytm_factory = ytm_factory
        self._outside_factory = outside_factory
        self._visitor_factory = visitor_factory
        self._ytm_override = ytm_override
        self._outside_override = outside_override
        self._visitor_override = visitor_override
        self._ytm_setter = ytm_setter
        self._outside_setter = outside_setter
        self._visitor_setter = visitor_setter

        self._ytm_lock = threading.Lock()
        self._visitor_lock = threading.Lock()
        self._visitor_gen = 0
        self._visitor_wipe_gen = 0
        self._visitor_inflight: threading.Event | None = None
        self._report_worker_lock = threading.Lock()
        self._visitor_q: queue.Queue[str | None] = queue.Queue()
        self._visitor_worker: threading.Thread | None = None
        self._closed = False

        self._io_executor = io_pool
        self._owns_io_executor = io_pool is None
        self._io_executor_lock = threading.Lock()

    def shared_ytm(self, gap: float = 0.25) -> YTM:
        if self._ytm_override is not None:
            over = self._ytm_override()
            if over is not None:
                return over
            with self._ytm_lock:
                over = self._ytm_override()
                if over is not None:
                    return over
                created = self._ytm_factory(gap) if self._ytm_factory is not None else YTM(gap=gap)
                if self._ytm_setter is not None:
                    self._ytm_setter(created)
                return created
        if self._ytm is None:
            with self._ytm_lock:
                if self._ytm is None:
                    self._ytm = self._ytm_factory(gap) if self._ytm_factory is not None else YTM(gap=gap)
        return self._ytm

    @staticmethod
    def _default_outside() -> outside_mod.Sources:
        from .store import Store

        def db_get(key: str, max_age: float):
            return Store().get_outside_cache(key, max_age)

        def db_set(key: str, val: dict):
            Store().set_outside_cache(key, val)

        return outside_mod.Sources(db_get=db_get, db_set=db_set)

    def shared_outside(self) -> outside_mod.Sources:
        if self._outside_override is not None:
            over = self._outside_override()
            if over is not None:
                return over
            with self._ytm_lock:
                over = self._outside_override()
                if over is not None:
                    return over
                created = self._outside_factory() if self._outside_factory is not None else self._default_outside()
                if self._outside_setter is not None:
                    self._outside_setter(created)
                return created
        if self._outside is None:
            with self._ytm_lock:
                if self._outside is None:
                    self._outside = (
                        self._outside_factory() if self._outside_factory is not None else self._default_outside()
                    )
        return self._outside

    def shared_visitor(self) -> Visitor:
        while True:
            with self._visitor_lock:
                current = self._visitor_override() if self._visitor_override is not None else self._visitor
                if current is not None:
                    return current
                wait_ev = self._visitor_inflight
                if wait_ev is None:
                    wait_ev = threading.Event()
                    self._visitor_inflight = wait_ev
                    gen = self._visitor_gen
                    wipe_gen = self._visitor_wipe_gen
                    break
            wait_ev.wait(timeout=30)
        try:
            if self._visitor_factory is not None:
                v = self._visitor_factory()
            else:
                pace = self.shared_ytm()._pace
                v = Visitor(config.data_dir() / "visitor_id", pace)
        except BaseException as e:
            self.health.failed("youtube-visitor-home", e)
            with self._visitor_lock:
                if self._visitor_inflight is wait_ev:
                    self._visitor_inflight = None
            wait_ev.set()
            raise
        if isinstance(getattr(v, "health", None), SourceHealth):
            v.health = self.health  # one record: a visitor that starts at last ends the failure noted above
        with self._visitor_lock:
            stale = self._visitor_gen != gen
            if stale:
                if self._visitor_wipe_gen != wipe_gen:
                    (config.data_dir() / "visitor_id").unlink(missing_ok=True)
                res = v
            elif self._visitor_override is not None:
                existing = self._visitor_override()
                if existing is None:
                    if self._visitor_setter is not None:
                        self._visitor_setter(v)
                    res = v
                else:
                    res = existing
            else:
                if self._visitor is None:
                    self._visitor = v
                res = self._visitor
            if self._visitor_inflight is wait_ev:
                self._visitor_inflight = None
        wait_ev.set()
        return res

    def drain_visitor_queue(self) -> None:
        """Drop any pending play reports so a toggle-off or reset cannot report stale plays afterward."""
        while True:
            try:
                vid = self._visitor_q.get_nowait()
            except queue.Empty:
                return
            self._visitor_q.task_done()
            if vid is None:
                self._visitor_q.put(None)
                return

    def _report_loop(self) -> None:
        from .store import Store
        while True:
            vid = self._visitor_q.get()
            if vid is None:
                self._visitor_q.task_done()
                return
            try:
                if not Store().visitor_reporting():
                    continue
                if self.shared_visitor().report_play(vid):
                    self.health.answered("youtube-play-reports", 1)
                else:
                    self.health.answered("youtube-play-reports", 0)
                    logger.info("YouTube Music gave no play report URL for %s", vid)
            except Exception as e:
                if not (isinstance(e, (requests.RequestException, OSError, KeyError, ValueError, TypeError))
                        or type(e).__module__.startswith("ytmusicapi")):
                    raise
                self.health.failed("youtube-play-reports", e)
                # one line, no traceback: bot checks on a VPN exit fail many reports in a row
                logger.warning("couldn't report a play to YouTube Music (%s: %s)", type(e).__name__,
                               config.scrub_proxy_secrets(str(e)))
            finally:
                self._visitor_q.task_done()

    def report_play(self, video_id: str) -> None:
        """Tell the anonymous visitor about a public play, off the request thread."""
        with self._report_worker_lock:
            if self._closed:
                return
            if self._visitor_worker is None or not self._visitor_worker.is_alive():
                t = threading.Thread(target=self._report_loop, name="tapedeck-visitor", daemon=True)
                try:
                    t.start()
                except RuntimeError:
                    logger.warning("could not start visitor play-report thread")
                    return
                self._visitor_worker = t
        self._visitor_q.put(video_id)

    def source_health(self) -> list[dict]:
        """Every upstream the feed uses: {name, ok, last_ok, last_error, last_error_at, items}. Starts no client."""
        def live(override, own):
            return override() if override is not None else own
        return merged(self, live(self._ytm_override, self._ytm), live(self._outside_override, self._outside),
                      live(self._visitor_override, self._visitor))

    def io_pool(self) -> ThreadPoolExecutor:
        if self._io_executor is None:
            with self._io_executor_lock:
                if self._io_executor is None:
                    self._io_executor = ThreadPoolExecutor(max_workers=4, thread_name_prefix="tapedeck-io")
        return self._io_executor

    def reset_network(self) -> None:
        """Apply updated network/proxy settings live across pooled sessions, YTM clients, covers, and stream caches."""
        http_pool.reset_all_thread_sessions()
        stream.force_reset_fast()
        self.covers.reset_http()
        old_outside = None
        with self._ytm_lock:
            self._ytm = None
            if self._ytm_setter is not None:
                self._ytm_setter(None)
            old_outside = self._outside_override() if self._outside_override is not None else self._outside
            self._outside = None
            if self._outside_setter is not None:
                self._outside_setter(None)
        if old_outside is not None and hasattr(old_outside, "close"):
            old_outside.close()
        self.reset_visitor(wipe_file=False, drain_queue=False)
        self.streams.reset()

    def reset_visitor(self, *, wipe_file: bool = True, drain_queue: bool = True) -> None:
        """Forget the cached anonymous YouTube Music visitor and advance generation so in-flight loads cannot resurrect it.
        When `wipe_file=True`, deletes `visitor_id` under `_visitor_lock` before advancing generation so concurrent
        play reports cannot reload the old ID from disk."""
        if drain_queue:
            self.drain_visitor_queue()
        with self._visitor_lock:
            if wipe_file:
                (config.data_dir() / "visitor_id").unlink(missing_ok=True)
                self._visitor_wipe_gen += 1
            self._visitor_gen += 1
            self._visitor = None
            if self._visitor_setter is not None:
                self._visitor_setter(None)

    def reset(self) -> None:
        self.feeds.reset()
        self.streams.reset()
        self.covers.reset()

    def wait_idle(self, timeout: float = 5.0) -> bool:
        return self.feeds.wait_for_builds(timeout=timeout)

    def close(self) -> None:
        with self._report_worker_lock:
            self._closed = True
            worker = self._visitor_worker
            self._visitor_worker = None
            if worker is not None and worker.is_alive():
                self._visitor_q.put(None)
        self.feeds.reset()
        self.streams.close()
        self.covers.close()
        with self._ytm_lock:
            old_outside = self._outside_override() if self._outside_override is not None else self._outside
            self._outside = None
            if self._outside_setter is not None:
                self._outside_setter(None)
        if old_outside is not None and hasattr(old_outside, "close"):
            old_outside.close()
        with self._io_executor_lock:
            pool = self._io_executor if self._owns_io_executor else None
            if self._owns_io_executor:
                self._io_executor = None
        if pool is not None:
            pool.shutdown(wait=False, cancel_futures=True)
