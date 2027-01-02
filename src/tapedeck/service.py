"""Deck: everything the API, the web UI, MCP tools and the CLI can do, in one place, with the privacy filter
applied inside every read (see privacy.py). Routes and tools stay thin and can't skip it."""
import errno
import logging
import math
import queue
import random
import re
import sqlite3
import subprocess
import threading
import time
from collections.abc import Iterable, Iterator
from concurrent.futures import ThreadPoolExecutor
from functools import cached_property
from pathlib import Path

import requests

from . import (
    avatar,
    bridge,
    bulk,
    config,
    exports,
    flows,
    genius,
    importer,
    navidrome,
    outside,
    sealed,
    smart_repeat,
    spotify,
    stream,
)
from .feeds import FEED_REBUILD_AFTER, FEED_TTL, SPARE_DEPTH, SPARE_QUIET, FeedCache
from .feeds import impressions as _impressions  # noqa: F401 - legacy test seam
from .genius import _song_key, build, daypart
from .health import local as local_source
from .library import Log, download, video_of
from .live import music_drive_answers, music_folder
from .models import UNTITLED, Track, Unreachable
from .privacy import Filter, key
from .runtime import Runtime
from .store import (
    MAY,
    MORE_SONGS,
    OWNER,
    ImportRunning,
    Store,
    _printable,
    clean_display_name,
    upkeep_thread,
)
from .streams import (  # noqa: F401 - re-exported constants/types for callers/tests
    BLOCKED_TRIGGER_EVERY,
    BOT_CHECK_TRIGGER_EVERY,
    CHECK_VIDEO,
    PREFETCH_MAX,
    PREFETCH_WORKERS,
    VIDEO_ID,
    StreamManager,
    _BoundedLifoQueue,
)
from .streams import own_copy as _own_copy  # noqa: F401 - tested by test_stream_perf.py
from .ytm import YTM, Visitor, _item, _track, cover_url

logger = logging.getLogger("tapedeck")

PLAYLIST_ID = re.compile(r"[A-Za-z0-9_-]{1,64}")
SPOTIFY_BROWSE_ID = re.compile(r"^spotify:(playlist|album|artist):([A-Za-z0-9]{22})$")
LOCKED = ":locked"  # ends the feed cache key of an encrypted account seen without its key
RECENT_ROW = 20  # songs in Discover's Recently played
PROFILE_PLAYLISTS = 12  # with covers; my_playlists has them all. The desktop app 0.6.0 loads these ahead of the covers on screen
PORTRAIT_WAIT = 3.0  # seconds a page waits for the next artist picture before it goes without the rest
LOOKUP_FAILURES = 3  # songs in a row YouTube Music may fail to look up before a Spotify page stops asking for more
_ytm: YTM | None = None
_outside: "outside.Sources | None" = None
_visitor: Visitor | None = None
_OWNER_FILTER = Filter("owner", [])

def _set_default_ytm(v: YTM | None) -> None:
    global _ytm
    _ytm = v


def _set_default_outside(v: outside.Sources | None) -> None:
    global _outside
    _outside = v


def _set_default_visitor(v: Visitor | None) -> None:
    global _visitor
    _visitor = v


_DEFAULT_RUNTIME = Runtime(
    feeds=FeedCache(
        ttl=lambda: FEED_TTL,
        spare_depth=lambda: SPARE_DEPTH,
        spare_quiet=lambda: SPARE_QUIET,
        rebuild_after=lambda: FEED_REBUILD_AFTER,
    ),
    streams=StreamManager(
        on_prefetch_resolve=lambda vid: resolve_stream(vid),
        on_check_resolve=lambda vid, fresh=True: resolve_stream(vid, fresh=fresh),
        on_bot_check=lambda vid: note_bot_check(vid),
        on_prefetch=lambda ids: prefetch(ids),
        on_ensure_prefetchers=lambda: _ensure_prefetchers(),
        popen_fn=lambda *a, **kw: subprocess.Popen(*a, **kw),
        streams_ref=lambda: _streams,
        inflight_ref=lambda: _streams_inflight,
    ),
    visitor_factory=lambda: Visitor(config.data_dir() / "visitor_id", shared_ytm()._pace),
    ytm_override=lambda: _ytm,
    outside_override=lambda: _outside,
    visitor_override=lambda: _visitor,
    ytm_setter=_set_default_ytm,
    outside_setter=_set_default_outside,
    visitor_setter=_set_default_visitor,
)


def default_runtime() -> Runtime:
    """Return the process-wide default Runtime (used when Deck/create_app receive no explicit runtime)."""
    return _DEFAULT_RUNTIME


# Backwards-compatible aliases bound to the default Runtime's collections/locks.
_ytm_lock = _DEFAULT_RUNTIME._ytm_lock
_visitor_lock = _DEFAULT_RUNTIME._visitor_lock
_report_worker_lock = _DEFAULT_RUNTIME._report_worker_lock
_io_executor_lock = _DEFAULT_RUNTIME._io_executor_lock
_visitor_q = _DEFAULT_RUNTIME._visitor_q

_feeds = _DEFAULT_RUNTIME.feeds._feeds
_feed_locks = _DEFAULT_RUNTIME.feeds._feed_locks
_feed_locks_guard = _DEFAULT_RUNTIME.feeds._feed_locks_guard
_refreshing = _DEFAULT_RUNTIME.feeds._refreshing
_refresh_lock = _DEFAULT_RUNTIME.feeds._refresh_lock
_spares = _DEFAULT_RUNTIME.feeds._spares
_spare_locks = _DEFAULT_RUNTIME.feeds._spare_locks
_spare_again = _DEFAULT_RUNTIME.feeds._spare_again
_spare_timers = _DEFAULT_RUNTIME.feeds._spare_timers
_spare_gen = _DEFAULT_RUNTIME.feeds._spare_gen
_spares_guard = _DEFAULT_RUNTIME.feeds._spares_guard

_streams = _DEFAULT_RUNTIME.streams._streams
_streams_inflight = _DEFAULT_RUNTIME.streams._streams_inflight
_streams_lock = _DEFAULT_RUNTIME.streams._streams_lock
_streams_gen = _DEFAULT_RUNTIME.streams._streams_gen
_health = _DEFAULT_RUNTIME.streams._health
_health_lock = _DEFAULT_RUNTIME.streams._health_lock
_prefetching = _DEFAULT_RUNTIME.streams._prefetching
_prefetch_lock = _DEFAULT_RUNTIME.streams._prefetch_lock
_prefetch_q = _DEFAULT_RUNTIME.streams._prefetch_q
_prefetch_workers = _DEFAULT_RUNTIME.streams._prefetch_workers


def _pop_spare(key: str) -> dict | None:
    """The next feed built ahead, taken off the queue. Call holding _spares_guard."""
    return _DEFAULT_RUNTIME.feeds._pop_spare(key)


def _feed_lock(key: str) -> threading.Lock:
    return _DEFAULT_RUNTIME.feeds.feed_lock(key)


def _spare_lock(key: str) -> threading.Lock:
    return _DEFAULT_RUNTIME.feeds.spare_lock(key)


_jobs: "queue.Queue[tuple[int | None, list[dict] | None]]" = queue.Queue()
_worker: threading.Thread | None = None
_worker_lock = threading.Lock()
_TUNING_EVENTS = ("play", "finish", "like", "unlike", "dislike", "skip")  # plain listening tunes it too


class NotFound(LookupError):
    """Mapped to HTTP 404. Plain KeyError/IndexError from upstream data stay 500s."""


class Conflict(Exception):
    """Mapped to HTTP 409."""


class BadRequest(TypeError, ValueError):
    """A request body of the wrong type. A ValueError too, so it maps to HTTP 400."""


def shared_ytm(gap: float = 0.25) -> YTM:
    global _ytm
    res = _DEFAULT_RUNTIME.shared_ytm(gap=gap)
    if _ytm is None:
        _ytm = res
    return res


def _io_pool() -> ThreadPoolExecutor:
    return _DEFAULT_RUNTIME.io_pool()


def _fetch_portraits(ytm: YTM, artists: list[dict], pool: ThreadPoolExecutor | None = None) -> None:
    targets = [a for a in artists if a.get("artist_id")]
    if not targets:
        return
    pool = pool or _io_pool()
    futs = [(a, pool.submit(ytm.artist, a["artist_id"])) for a in targets]
    patience = PORTRAIT_WAIT
    for a, fut in futs:
        try:
            a["cover"] = cover_url(fut.result(timeout=patience).get("thumbnails")) or a.get("cover")
        except TimeoutError:  # YouTube Music isn't answering: open with the covers there are, a later visit gets these
            patience = 0
            fut.cancel()
        except Exception:
            logger.exception("no portrait for artist %s", a["artist_id"])


def shared_visitor() -> Visitor:
    """The owner's anonymous YouTube Music visitor (id kept in the data dir, mode 600)."""
    global _visitor
    res = _DEFAULT_RUNTIME.shared_visitor()
    if _visitor is None:
        _visitor = res
    return res


def report_play(video_id: str) -> None:
    """Queue a play for the anonymous visitor; never blocks the event request."""
    _DEFAULT_RUNTIME.report_play(video_id)


def shared_outside() -> outside.Sources:
    global _outside
    res = _DEFAULT_RUNTIME.shared_outside()
    if _outside is None:
        _outside = res
    return res


SOURCE_WEIGHT = outside.SOURCE_WEIGHT
AGREE_BONUS = 0.5  # per extra service that nominated the same song
AUTOPLAY_VIA = {"youtube": "radio"}  # YouTube Music's Up Next is a song radio, the same kind of pick as in the feed


def match_key(t: dict) -> str:
    """The match cache's key for a song from another service."""
    return f"spotify:{t['spotify_id']}" if t.get("spotify_id") else f"song:{_song_key(t)}"


def match_cached_status(ytm, store, t: dict) -> tuple[dict | None, bool]:
    """A Spotify/SoundCloud/Apple song -> (YouTube Music audio track | None, fresh), with one xmatch_get lookup."""
    k = match_key(t)
    known, hit = store.xmatch_get(k)
    if known:
        return hit, False
    found = ytm.match(Track.from_dict(t))
    hit = found.to_dict() if found else None
    store.xmatch_put(k, hit)
    return hit, True


def match_cached(ytm, store, t: dict) -> dict | None:
    """A Spotify/SoundCloud/Apple song -> its YouTube Music audio track (search is songs-only, so never a video).
    Answers, misses included, are kept for a week: each song costs at most two searches a week. A failed lookup
    raises and is not cached."""
    return match_cached_status(ytm, store, t)[0]


def resolve_outside(ytm, store, t: dict) -> dict | None:
    """match_cached, but a failure is logged and reads as no match."""
    try:
        return match_cached(ytm, store, t)
    except Exception:  # not cached: a network blip or a locked database shouldn't break autoplay or the feed
        logger.exception("couldn't look up %r on YouTube Music", t.get("title"))
        return None


def check_video_id(vid) -> str:
    if not isinstance(vid, str) or not VIDEO_ID.fullmatch(vid):
        raise ValueError(f"not a YouTube Music video id: {vid!r}")
    return vid


def clean_song(track: dict) -> dict:
    """A song a client sent, before other people's apps get it. They read one strict shape, and one song they can't read
    costs them the whole list: text is text a JSON answer can carry, a length is whole seconds, anything else is None."""
    def text(v):
        return _printable(" ".join(v.split())).strip() if isinstance(v, str) else None
    out = Track.from_dict(track).to_dict()
    out |= {k: text(v) for k, v in out.items() if k not in ("artists", "artist_ids", "duration")}
    out["artists"] = [a for a in map(text, out["artists"]) if a]
    if "artist_ids" in out:
        out["artist_ids"] = [text(i) for i in out["artist_ids"]]
    d = out["duration"]
    known = isinstance(d, (int, float)) and not isinstance(d, bool) and 0 < d < 86400
    out["duration"] = int(d) if known else None
    return out


def clamp(n, lo: int, hi: int, default: int) -> int:
    try:
        n = int(n)
    except (TypeError, ValueError):
        return default
    return max(lo, min(n, hi))


# ---- YouTube reachability & stream resolution (delegated to default Runtime's StreamManager) --
def note_stream(ok: bool, detail: str = "") -> None:
    _DEFAULT_RUNTIME.streams.note_stream(ok, detail)


def note_bot_check(video_id: str) -> None:
    _DEFAULT_RUNTIME.streams.note_bot_check(video_id)


def _request_vpn_switch(every: float = BLOCKED_TRIGGER_EVERY) -> None:
    _DEFAULT_RUNTIME.streams._request_vpn_switch(every=every)


def check_stream(video_id: str = CHECK_VIDEO) -> tuple[bool, str]:
    return _DEFAULT_RUNTIME.streams.check_stream(video_id)


def _cached_stream(video_id: str) -> bool:
    return _DEFAULT_RUNTIME.streams.cached(video_id)


def prefetch(video_ids) -> int:
    return _DEFAULT_RUNTIME.streams.prefetch(video_ids)


def _ensure_prefetchers() -> None:
    _DEFAULT_RUNTIME.streams._ensure_prefetchers()


def _prefetch_feed(shelves: list[dict]) -> None:
    _DEFAULT_RUNTIME.streams.prefetch_feed(shelves)


def resolve_stream(video_id: str, fresh: bool = False) -> str:
    return _DEFAULT_RUNTIME.streams.resolve(video_id, fresh=fresh)


# ---- downloads (shared with the CLI) ----------------------------------------------------------
def _expand_spotify(link: str, ytm: YTM, say, lost: list | None) -> tuple[str, list[Track]]:
    name, wanted, truncated = spotify.fetch(link)
    say(f"Spotify: {name}, {len(wanted)} track(s)" + (" (first 100 only)" if truncated else ""))
    matched: list[Track] = []
    for w in wanted:
        if w.artists:
            w.artists = outside._artists(w.artists[0])
        try:
            hit = ytm.match(w)
        except Exception as e:
            if lost is None:
                raise
            logger.exception("search failed for %s", w.title)
            lost.append((w, e))
            continue
        say(f"  {'✓ ' + hit.video_id if hit else '✗ no confident match'}  {w.title} — {w.artist}")
        if hit:
            matched.append(hit)
    return name, matched


def expand(items: list[dict], ytm: YTM, say=lambda msg: None, lost: list | None = None) -> list[Track]:
    """{video_id} | {album_id} | {playlist_id} | {spotify: link} → tracks to download. With `lost`, songs of a Spotify
    list whose search failed go there as (song, error) and the rest is still returned. An item without a title gets the
    one found, for the job's label."""
    out: list[Track] = []
    for it in items:
        if it.get("video_id"):
            t = ytm.song(check_video_id(it["video_id"]))
            name, found = f"{t.title} — {t.artist}", [t]
        elif it.get("album_id"):
            m = SPOTIFY_BROWSE_ID.fullmatch(str(it["album_id"]))
            if m and m.group(1) == "album":
                name, found = _expand_spotify(f"https://open.spotify.com/album/{m.group(2)}", ytm, say, lost)
            else:
                found = ytm.album_tracks(it["album_id"])
                name = found[0].album if found else None
        elif it.get("playlist_id"):
            m = SPOTIFY_BROWSE_ID.fullmatch(str(it["playlist_id"]))
            if m and m.group(1) == "playlist":
                name, found = _expand_spotify(f"https://open.spotify.com/playlist/{m.group(2)}", ytm, say, lost)
            else:
                p, found = ytm.playlist_tracks(it["playlist_id"], limit=None)  # all of them, like Download all on Liked Songs
                name = p.get("title")
        elif it.get("spotify"):
            name, found = _expand_spotify(it["spotify"], ytm, say, lost)
        else:
            raise ValueError(f"don't know how to download {it!r}")
        out += found
        it.setdefault("title", name)
    return out


def _scan(say) -> None:
    if not navidrome.configured():
        return
    try:
        say(f"navidrome: {navidrome.scan()}")
    except Exception:
        logger.exception("navidrome scan request failed")
        say("navidrome: scan request failed; its file watcher may still pick files up")


def _scan_async(say) -> None:
    if not navidrome.configured():
        return
    try:
        threading.Thread(target=_scan, args=(say,), name="tapedeck-navidrome-scan", daemon=True).start()
    except RuntimeError:
        logger.warning("could not start background navidrome scan")


def run_job(tracks: Iterable[Track], log: Log, ytm: YTM, job: int | None = None, say=lambda msg: None,
            actor: str = "owner", show_paths: bool = True, fetch=None, check=lambda: None,
            lost=(), made=lambda job: None) -> tuple[int | None, int, list]:
    """Download, tag and file each track. A job id is created lazily (only when a file is written) unless one
    is passed in. Files the library already had are never claimed, so undo can't delete them (Tapedeck's own from before
    a new or older database is listed, as no job's), but they count as done: a request that's already satisfied must look
    the same as a fresh download (no ownership tell). `check` is asked before every song; a PermissionError from it ends
    the job there. `lost`: (song, error) of what couldn't even be looked up; it counts as failed. With a `job`, `tracks`
    can still be looking songs up (_look_up), and `lost` grows. `made` is told the id of a job created here."""
    fetch = fetch or download
    config.library()  # none set: say so before the first song
    done, created_count, fetched, failed = 0, 0, 0, []

    def where(path, t):
        return str(path) if show_paths else f"{t.title} — {t.artist}"

    stopped, songs = None, iter(tracks)
    while True:
        try:
            if (t := next(songs, None)) is None:
                break
            check()
        except PermissionError as e:
            stopped = e
            break
        if job and actor != OWNER:
            log.ask(job, [t.video_id], actor)
        if (have := log.have(t.video_id)):
            done += 1
            say(f"= already have {where(have, t)}")
            if job:
                log.update_job(job, done=done)
            continue
        if fetched:
            config.pause()
        try:
            meta = ytm.meta(t)
            path, created = fetch(meta, t.video_id, config.library())  # read each time: it can move while a job runs
        except Exception as e:
            fetched += 1
            logger.exception("download failed for %s", t.video_id)
            failed.append((t, e))
            if isinstance(e, stream.Blocked) or isinstance(stream.classify(e), stream.Blocked):
                note_bot_check(t.video_id)
            elif "403" in str(e):
                note_stream(False, f"download refused: {str(e)[:120]}")
            say(f"✗ {t.title} — {t.artist}: {e}")
            if job:
                log.update_job(job, failed=len(lost) + len(failed), error=str(e)[:300])
            continue
        done += 1
        about = {"title": t.title, "artist": t.artist, "album": meta.get("album"), "album_id": t.album_id, "cover": t.cover}
        if not created:
            # Its own file, which the log knew elsewhere (the music folder was moved) or not at all (a new or older database)
            if video_of(path) == t.video_id and not log.moved(t.video_id, path):
                log.add(None, t.video_id, t.spotify_id, path, about)
            say(f"= already in library {where(path, t)}")
            if job:
                log.update_job(job, done=done)
            continue
        created_count += 1
        fetched += 1
        if job is None:
            job = log.new_job(label=f"{t.title} — {t.artist}", actor=actor)
            made(job)
            if actor == "agent":
                log.ask(job, [x.video_id for x in tracks])
        log.add(job, t.video_id, t.spotify_id, path, about)
        log.update_job(job, done=done)
        say(f"✓ {where(path, t)}")
    if created_count > 0:
        _scan(say)
    if stopped:
        raise stopped
    return job, done, [*lost, *failed]


def undo_job(job: int, log: Log, say=lambda msg: None, scan=_scan_async) -> int:
    j = log.job(job)
    if j and j.get("status") in ("queued", "running"):
        raise Conflict(f"job {job} is still {j['status']}; undo it when it has finished")
    files = log.job_files(job)
    if not files:
        raise NotFound(f"no files recorded for job {job}")
    away = {root for root in {f.parents[2] for f in files if not f.exists()}  # <root>/Album artist/Album/Song.m4a
            if not any(root.glob("*"))}  # a drive that isn't connected, not deleted files (its mount point can stay, empty)
    kept = [f for f in files if f.parents[2] in away]
    files = [f for f in files if f.parents[2] not in away]
    if not files:
        raise ValueError("The folder these songs are in is missing or empty, so nothing was removed. Connect its drive and undo again")
    try:
        lib_root = config.library().resolve()
    except SystemExit:
        lib_root = None
    removed = 0
    for f in files:
        try:
            f.unlink()
        except FileNotFoundError:
            say(f"already gone {f}")
            continue
        removed += 1
        for d in (f.parent, f.parent.parent):  # drop album/artist folders left empty, strictly inside library root
            if lib_root is not None:
                try:
                    d_res = d.resolve()
                except OSError:
                    break
                if d_res == lib_root or not d_res.is_relative_to(lib_root):
                    break
            try:
                d.rmdir()
            except OSError as e:
                if e.errno in (errno.ENOENT, errno.ENOTEMPTY, errno.EEXIST):
                    break
                raise
        say(f"removed {f}")
    log.forget_job(job, kept)
    scan(say)
    return removed


def reconcile_jobs() -> None:
    """At server start: jobs left queued/running by a previous process will never finish; say so."""
    log = Log()
    try:
        for j in log.jobs(None):
            if j.get("status") in ("queued", "running"):
                log.update_job(j["id"], status="failed", error="interrupted by a restart; start it again")
    finally:
        log.close()


def _look_up(items: list[dict], log: Log, job: int, lost: list, check, named: bool) -> Iterator[Track]:
    """The songs of a download, each item looked up when the songs before it are saved: a long list starts saving at once,
    and a restart loses none of it. One song that is gone doesn't keep the others from downloading: it goes to `lost`."""
    total = 0
    for n, it in enumerate(items, 1):
        check()
        found, before = [], len(lost)
        try:
            found = expand([it], shared_ytm(), lost=lost)
        except Exception as e:
            logger.exception("lookup failed for %s", it)
            lost.append((it, e))
            if n < len(items):
                config.pause()  # without the internet each lookup fails at once: the whole list would be lost in minutes
        if not named and it.get("title"):
            log.update_job(job, label=_label([it, *items[1:]]))
            named = True
        if gone := len(lost) - before:
            e = lost[-1][1]
            log.update_job(job, failed=log.job(job)["failed"] + gone, error=(str(e) or type(e).__name__)[:300])
        total += len(found) + gone
        log.update_job(job, total=total + len(items) - n)  # an item still to be looked up counts as one song
        yield from found


def _work() -> None:
    while True:
        job, items = _jobs.get()
        if job is None:  # sentinel (tests)
            _jobs.task_done()
            return
        log = None
        try:
            log = Log()
            log.update_job(job, status="running")
            row = log.job(job) or {}
            actor = row.get("actor") or "owner"
            named = items[0].get("title") or row.get("label") != _label(items)  # else it is listed by an id

            def check(actor=actor):  # it can have waited in line for hours, and can run for hours
                if actor != "agent":
                    store = Store(account=actor)
                    if store.is_shut(actor):  # a deleted account would follow the server's rule, like someone new
                        raise PermissionError("This account was turned off or deleted")
                    store.check_may("download")
            lost: list = []
            tracks = _look_up(items, log, job, lost, check, named)
            _, done, failed = run_job(tracks, log, shared_ytm(), job=job, actor=actor, check=check, lost=lost)
            log.update_job(job, status="failed" if failed and not done else "done", done=done, failed=len(failed))
        except (Exception, SystemExit) as e:  # SystemExit: config.library() when the library isn't set
            logger.exception("download job %s failed", job)
            if log is not None:
                try:
                    log.update_job(job, status="failed", error=(str(e) or type(e).__name__)[:300])
                except sqlite3.Error:
                    logger.exception("couldn't record failure for download job %s", job)
        finally:
            if log is not None:
                try:
                    log.close()
                except sqlite3.Error:
                    logger.exception("couldn't close log after download job %s", job)
            _jobs.task_done()


def _ensure_worker() -> None:
    global _worker
    with _worker_lock:
        if _worker is None or not _worker.is_alive():
            _worker = threading.Thread(target=_work, name="tapedeck-downloads", daemon=True)
            _worker.start()


# ---- the facade -----------------------------------------------------------------------------
_imports: list[tuple[str, threading.Thread]] = []  # (account, thread) of every import still running
_imports_lock = threading.Lock()
IMPORTS_MAX = 3  # imports running at once on this server, all accounts together; each runs 6 matching threads
ONE_IMPORT = "A playlist is still importing. Wait for it to finish, then paste the next link."
BUSY = "Tapedeck is importing other playlists right now. Try again in a minute."


class _ImportReservation:
    """Placeholder in `_imports` while an import's SQLite rows are written, keeping `_imports_lock` free of DB I/O."""

    def __init__(self) -> None:
        self._done = threading.Event()

    def is_alive(self) -> bool:
        return not self._done.is_set()

    def join(self, timeout: float | None = None) -> None:
        self._done.wait(timeout)

    def release(self) -> None:
        self._done.set()


def _check_import_room(account: str) -> None:
    """Raise Conflict (409) when `account` already has an import running or the server is at IMPORTS_MAX.
    Call with `_imports_lock` held. Finished imports are dropped from the list here."""
    _imports[:] = [(a, t) for a, t in _imports if t.is_alive()]
    if any(a == account for a, _ in _imports):
        raise Conflict(ONE_IMPORT)
    if len(_imports) >= IMPORTS_MAX:
        raise Conflict(BUSY)


def wait_imports(timeout: float = 30) -> None:
    """Block until every playlist import started so far has finished (tests, and a clean shutdown)."""
    deadline = time.monotonic() + timeout
    while True:
        with _imports_lock:
            running = [t for _, t in _imports if t.is_alive()]
        if not running:
            break
        for t in running:
            t.join(max(0.0, deadline - time.monotonic()))
        if time.monotonic() >= deadline:
            break
    with _imports_lock:
        _imports[:] = [(a, t) for a, t in _imports if t.is_alive()]


def stop_imports() -> None:
    """The server is stopping: every library import ends after the batch under way, and the next start carries on."""
    with _imports_lock:
        for _, t in _imports:
            if (stop := getattr(t, "stop", None)) is not None:  # a playlist-link import has none: it can't carry on
                stop.set()


def fail_interrupted_imports() -> int:
    """At server start: an import the previous process was running will never finish. Mark it failed (the app
    offers Retry, which imports the same link again)."""
    s = Store()
    try:
        return s.fail_importing_playlists()
    finally:
        s.close()


def _forget_feeds(account: str) -> None:
    """Drop this account's built feeds (and the agent feed, for the owner) so the next one starts from scratch."""
    _DEFAULT_RUNTIME.feeds.forget(account)


def _start_spare(scope: str, account: str, key: str, promote: bool = False, fresh: bool = False) -> None:
    """Build the next feed in the background on the default runtime."""
    _DEFAULT_RUNTIME.feeds.start_spare(
        scope,
        account,
        key,
        make_deck=lambda s, a: Deck(s, account=a, runtime=_DEFAULT_RUNTIME),
        promote=promote,
        fresh=fresh,
    )


def _bulk_thread(iid: int, account: str, ytm: YTM | None = None, runtime: Runtime | None = None,
                 key: sealed.Key | None = None) -> threading.Thread:
    """The worker that matches library import `iid`. Not started: the caller registers it in `_imports`. `key`: what
    opens and seals the likes of an encrypted account, kept until the import is done."""
    rt = runtime or _DEFAULT_RUNTIME
    stop = threading.Event()

    def run():
        bulk.run(iid, account, ytm or rt.shared_ytm(), lambda a: Store(account=a, key=key), match_cached,
                 stop=stop, match_fresh=match_cached_status)
        rt.feeds.forget(account)  # imported likes and artists show in the next feed

    t = threading.Thread(target=run, name=f"bulk-import-{iid}", daemon=True)
    t.stop = stop  # for stop_imports
    return t


_waiting_for_key: set[str] = set()  # encrypted accounts with a half-done import: it goes on when they are back


def resume_with(key: sealed.Key, runtime: Runtime | None = None) -> None:
    """This person is back: carry on with the import that needed their key."""
    with _imports_lock:
        if key.account not in _waiting_for_key:
            return
        _waiting_for_key.discard(key.account)
    resume_imports(runtime, key)


def resume_imports(runtime: Runtime | None = None, key: sealed.Key | None = None) -> int:
    """At start: carry on with every library import a stopped server left half done. These are owed, so they don't
    wait for room under IMPORTS_MAX (finished ones are let go when the next import is checked). With `key`: only that
    account's."""
    try:
        todo = [(iid, a) for iid, a in Store.unfinished_imports() if key is None or a == key.account]
    except Exception:
        logger.exception("couldn't look for unfinished imports")
        return 0
    started = 0
    for iid, account in todo:
        if Store(account=account, key=key).locked:
            with _imports_lock:
                _waiting_for_key.add(account)
            continue
        t = _bulk_thread(iid, account, runtime=runtime, key=key)
        try:
            t.start()
        except RuntimeError:
            logger.exception("couldn't resume library import %s for %s", iid, account)
            continue
        with _imports_lock:
            _imports.append((account, t))
        started += 1
    return started


def learn_hidden_albums(stop: threading.Event, runtime: Runtime | None = None, every: float = 600.0) -> threading.Thread:
    """While the server runs: ask for the songs of hidden albums that aren't all known yet, because YouTube Music didn't
    answer when the album was hidden, or that was before this server kept them."""
    def run():
        while True:
            try:
                for rule in Store().rules():
                    if rule["kind"] == "album" and MORE_SONGS in (rule["songs"] or MORE_SONGS):
                        Deck("owner", runtime=runtime)._learn_songs(rule)
            except Exception:
                logger.exception("couldn't look for hidden albums")
            if stop.wait(every):
                return
    return upkeep_thread("hidden-albums", run)


def _playlist_name(name) -> str:
    if not isinstance(name, str) or not name.strip():
        raise ValueError("a playlist needs a name")
    return name.strip()[:120]


def _deck_factory(rt: Runtime, key: sealed.Key | None = None):
    """Build a standalone Deck factory bound only to `rt` (never retaining a calling Deck instance). It carries the key
    of the person who asked, for work their request starts."""
    return lambda scope, account: Deck(scope, account=account, runtime=rt, key=key)


class Deck:
    def __init__(self, scope: str = "owner", ytm: YTM | None = None, account: str = OWNER,
                 runtime: Runtime | None = None, key: sealed.Key | None = None):
        """scope: "owner" (a person, full access to their own data) or "agent" (filtered, permission-gated).
        account: whose data. Agents always see the owner account's data, filtered.
        key: what opens this person's listening history when it is encrypted; an agent never gets one."""
        self.scope = scope
        self.account = account if scope == "owner" else OWNER
        self.background = False  # feeds.py: set on the Decks that build feeds nobody is waiting for
        self.admin = scope == "owner" and self.account == OWNER  # the owner account itself, not the admin role (admin.py)
        # Feed cache key: the existing "owner"/"agent" keys stay the same for the owner account.
        self.runtime = runtime if runtime is not None else _DEFAULT_RUNTIME
        self.store = Store(account=self.account, key=key if scope == "owner" else None)
        self.key = scope if self.account == OWNER else f"{scope}:{self.account}"
        if scope == "owner" and self.store.locked:  # a fixed token: never the feed built from what this person plays
            self.key += LOCKED
        self.log = Log(store=self.store)
        self.ytm = ytm if ytm is not None else self.runtime.shared_ytm()

    def _outside(self) -> outside.Sources:
        """The other services. What is asked for someone with an encrypted history follows from it: never kept on disk."""
        sources = self.runtime.shared_outside()
        if not isinstance(sources, outside.Sources):
            return sources

        def keep(write) -> None:
            store = Store(account=self.account)
            if not store.encrypted:
                with store._write_tx():
                    if not store.encrypted:  # asked again: it can be turned on while this waits to write
                        write()
        return sources.off_disk(keep)

    def _prefetch_ids(self, video_ids) -> int:
        if self.runtime is _DEFAULT_RUNTIME:
            return prefetch(video_ids)
        return self.runtime.streams.prefetch(video_ids)

    def _prefetch_feed(self, shelves: list[dict]) -> None:
        if self.runtime is _DEFAULT_RUNTIME:
            _prefetch_feed(shelves)
        else:
            self.runtime.streams.prefetch_feed(shelves)

    @cached_property
    def rules_list(self) -> list[dict]:
        return self.store.rules()

    @cached_property
    def filter(self) -> Filter:
        return Filter(self.scope, self.rules_list, exempt=self.log.asked() if self.scope == "agent" else frozenset())

    @cached_property
    def _owners_rules(self) -> Filter | None:
        """The owner's privacy rules when another person asks: they hide a song from everyone but the owner. One this person
        asked for too isn't hidden: a download that is done and then not there would tell."""
        rules = [] if self.scope != "owner" or self.admin else Store(account=OWNER).rules()
        return Filter("agent", rules, exempt=self.log.asked_by(self.account)) if rules else None

    @cached_property
    def perms(self) -> dict:
        return self.store.permissions()

    def close(self) -> None:
        self.log.close()
        self.store.close()

    def _owner_only(self, what: str) -> None:
        if self.scope != "owner":
            raise PermissionError(f"{what} is owner-only")

    def _admin_only(self, what: str) -> None:
        if not self.admin:
            raise PermissionError(f"{what} belong to the owner account")

    def _listener_only(self, what: str) -> None:
        """What someone listened to: theirs only, and when it is encrypted only with their key."""
        self._owner_only(what)
        self._opened()

    def _opened(self) -> None:
        if self.store.locked:
            raise sealed.Locked

    def _allowed(self, perm: str, what: str) -> None:
        if self.scope != "owner":
            if not self.perms.get(perm):
                raise PermissionError(f"the owner has turned off agent access to {what}")
        elif perm in MAY:
            self.store.check_may(perm)

    def _catalog(self, tracks: list[Track] | list[dict]) -> list[dict]:
        items = [t.to_dict() if isinstance(t, Track) else t for t in tracks]
        flt = _OWNER_FILTER if self.scope == "owner" else self.filter
        return flt.catalog(items, self._owned(), self._liked())

    def _owned(self) -> set[str]:
        """The songs marked as downloaded for the one asking: for another person, none the owner hides; for an agent, none
        at all while the owner keeps the library from it."""
        if self.scope != "owner" and not self.perms.get("library"):
            return set()
        return self._shared_songs if self._owners_rules else self.log.owned()

    @cached_property
    def _shared_songs(self) -> set[str]:
        """Kept for the request: judging a big library by the owner's rules is slow, and one search asks four times."""
        return {r["video_id"] for r in self._library_rows()}

    def _liked(self) -> set[str]:
        return self.store.liked() if self.scope == "owner" or self.perms.get("likes") else set()

    def _resolve_tracks_pairs(self, tracks: list[Track | dict], limit: int = 50, page: bool = False) -> list[tuple[dict, dict]]:
        """Resolve Spotify/outside Track objects to playable YouTube Music tracks in parallel, preserving order
        and returning `(source_dict, resolved_ytm_dict)` pairs. A song whose lookup failed is left out. `page`: the songs are
        what somebody opened or searched for, so an outage raises Unreachable instead of reading as an empty or short list."""
        items = [t.to_dict() if isinstance(t, Track) else dict(t) for t in tracks[:limit]]
        if not items:
            return []
        failed: list[Exception] = []
        in_a_row, down = 0, threading.Event()

        def look_up(s: Store, t_dict: dict) -> dict | None:
            nonlocal in_a_row
            if down.is_set():
                return None
            try:
                hit, asked = match_cached_status(self.ytm, s, t_dict)
                if asked:  # not one remembered from before
                    in_a_row = 0
                return hit
            except Exception as e:  # noqa: BLE001 - one song's trouble; what it means for the page is decided below
                failed.append(e)
                in_a_row += 1
                if in_a_row >= LOOKUP_FAILURES:
                    down.set()
                return None

        def match_one(t_dict: dict) -> tuple[dict, dict] | None:
            if t_dict.get("video_id"):
                return t_dict, t_dict
            # Each io_pool worker thread reuses its own thread-local pooled SQLite connection without closing it per track.
            s = Store(account=self.account)
            hit = look_up(s, t_dict) if page else resolve_outside(self.ytm, s, t_dict)
            if hit and not hit.get("cover") and t_dict.get("cover"):
                hit = {**hit, "cover": t_dict["cover"]}
            return (t_dict, hit) if hit else None

        pool = self.runtime.io_pool()
        futs = [pool.submit(match_one, item) for item in items]
        out: list[tuple[dict, dict]] = []
        seen: set[str] = set()
        for fut in futs:
            pair = fut.result()
            if pair and pair[1].get("video_id") and pair[1]["video_id"] not in seen:
                seen.add(pair[1]["video_id"])
                out.append(pair)
        if failed:
            logger.warning("%d lookups on YouTube Music failed: %s", len(failed), config.scrub_proxy_secrets(repr(failed[-1])))
            if down.is_set() or not out:
                raise Unreachable(importer.DOWN["youtube"])  # what was found is kept, so trying again goes on from there
        return out

    def _resolve_tracks_parallel(self, tracks: list[Track | dict], limit: int = 50, page: bool = False) -> list[dict]:
        """Resolve Spotify/outside Track objects to playable YouTube Music tracks in parallel, preserving order."""
        return [hit for _, hit in self._resolve_tracks_pairs(tracks, limit=limit, page=page)]

    # catalog: public, same for everyone, never filtered (see privacy.py)
    def search(
        self,
        q: str,
        kind: str = "songs",
        limit: int = 20,
        source: str = "youtube",
        include_videos: bool = False,
    ) -> list[dict] | dict[str, list[dict]]:
        if not isinstance(q, str) or not q.strip():
            raise ValueError("empty search")
        if source not in ("youtube", "spotify"):
            raise ValueError("source must be youtube or spotify")
        lim = clamp(limit, 1, 50, 20)
        if source == "spotify":
            if kind not in ("all", "songs", "albums", "artists", "playlists"):
                raise ValueError("kind must be songs, albums, artists, playlists or all")
            try:
                cat = self._outside().search_catalog(q.strip(), limit=min(lim, 20))
            except (requests.RequestException, ValueError) as e:
                logger.warning("Spotify search unavailable: %s", config.scrub_proxy_secrets(str(e)))
                raise Unreachable(spotify.DOWN) from e
            if kind == "songs":
                songs = self._catalog(self._resolve_tracks_parallel(cat.get("songs") or [], limit=min(lim, 10), page=True))
                if self.scope == "owner":
                    self._prefetch_ids([t["video_id"] for t in songs if t.get("video_id")][:3])
                return songs
            if kind in ("albums", "artists", "playlists"):
                return self._catalog((cat.get(kind) or [])[:lim])
            try:
                songs = self._catalog(self._resolve_tracks_parallel(cat.get("songs") or [], limit=min(lim, 8), page=True))
            except Unreachable:
                if not any(cat.get(k) for k in ("albums", "artists", "playlists")):
                    raise
                songs = []  # the rest is Spotify's own answer
            found = {
                "songs": songs,
                "albums": self._catalog((cat.get("albums") or [])[:lim]),
                "artists": self._catalog((cat.get("artists") or [])[:lim]),
                "playlists": self._catalog((cat.get("playlists") or [])[:lim]),
            }
            if self.scope == "owner":
                self._prefetch_ids([t["video_id"] for t in songs if t.get("video_id")][:3])
            return found
        if kind == "all":  # one upstream call for the app's merged list
            raw = self.ytm.search_all(q, include_videos=include_videos) if include_videos else self.ytm.search_all(q)
            found = {k: self._catalog(v[:lim]) for k, v in raw.items()}
            if self.scope == "owner":
                self._prefetch_ids([t["video_id"] for t in found["songs"] if t.get("video_id")][:3])
            return found
        if kind == "songs":
            rows = self.ytm.search(q, lim, include_videos=include_videos) if include_videos else self.ytm.search(q, lim)
            results = self._catalog(rows)
            if self.scope == "owner":
                self._prefetch_ids([t["video_id"] for t in results if t.get("video_id")][:3])
            return results
        fn = {
            "albums": self.ytm.search_albums,
            "artists": self.ytm.search_artists,
            "playlists": self.ytm.search_playlists,
        }.get(kind)
        if not fn:
            raise ValueError("kind must be songs, albums, artists, playlists or all")
        results = self._catalog(fn(q, lim))
        if self.scope == "owner":
            self._prefetch_ids([t["video_id"] for t in results if t.get("video_id")][:3])
        return results

    def lyrics(self, video_id: str) -> dict:
        from . import lyrics
        found = lyrics.find(self.ytm, check_video_id(video_id))
        if not found:
            raise NotFound("no lyrics for this song")
        return found

    def _spotify_album(self, album_id: str) -> tuple[str, list[Track]] | None:
        """(name, songs as Spotify has them), or None when it isn't a Spotify album."""
        m = SPOTIFY_BROWSE_ID.fullmatch(album_id) if isinstance(album_id, str) else None
        if not m or m.group(1) != "album":
            return None
        name, wanted, _ = spotify.fetch(f"https://open.spotify.com/album/{m.group(2)}")
        for t in wanted:
            if t.artists:
                t.artists = outside._artists(t.artists[0])
        return name, wanted

    def album(self, album_id: str) -> dict:
        if found := self._spotify_album(album_id):
            name, wanted = found
            tracks = self._resolve_tracks_parallel(wanted, limit=len(wanted), page=True)
            artists = list(dict.fromkeys(a for t in wanted for a in (t.artists or [])))[:3]
            if not artists and tracks:
                artists = list(tracks[0].get("artists") or [])[:3]
            cover = next((t.get("cover") for t in tracks if t.get("cover")), None)
            return {"album_id": album_id, "title": name or "Spotify album", "year": None,
                    "artists": artists, "cover": cover, "tracks": self._catalog(tracks)}
        a = self.ytm.album(album_id)
        return {"album_id": album_id, "title": a.get("title"), "year": a.get("year"),
                "artists": [x["name"] for x in a.get("artists") or [] if isinstance(x, dict) and x.get("name")],
                "cover": cover_url(a.get("thumbnails")),
                "tracks": self._catalog(self.ytm.album_tracks(album_id))}

    def artist(self, artist_id: str) -> dict:
        m = SPOTIFY_BROWSE_ID.fullmatch(artist_id) if isinstance(artist_id, str) else None
        if m and m.group(1) == "artist":
            out_src = self._outside()
            try:
                wanted = out_src.artist_radio_by_id(m.group(2))
            except (requests.RequestException, ValueError) as e:
                logger.warning("Spotify artist radio unavailable for %s: %s", artist_id, config.scrub_proxy_secrets(str(e)))
                raise Unreachable(spotify.DOWN) from e
            if not wanted:
                raise NotFound("Spotify artist not found")
            meta_fn = getattr(out_src, "artist_meta_by_id", None)
            canon_name, canon_cover = meta_fn(m.group(2)) if callable(meta_fn) else (None, None)
            counts: dict[str, int] = {}
            for t in wanted:
                for a in (t.artists or []):
                    counts[a] = counts.get(a, 0) + 1
            name = canon_name or (max(counts, key=lambda a: counts[a]) if counts else "Spotify Artist")
            # The radio mixes in other artists, and the page lists every song as this one's. Its credits are split at commas.
            names = {key(a) for a in outside._artists(name)}
            own = [t for t in wanted if names <= {key(a) for a in t.artists or []}]
            tracks = self._resolve_tracks_parallel(own, limit=20, page=True)
            cover = canon_cover or next((t.get("cover") for t in tracks if t.get("cover")), None)
            return {"artist_id": artist_id, "name": name, "cover": cover,
                    "songs": self._catalog(tracks), "albums": [], "singles": [], "related": []}
        a = self.ytm.artist(artist_id)

        def cards(key):
            return [t.to_dict() for t in (_item(r) for r in (a.get(key) or {}).get("results") or []) if t]

        songs_section = a.get("songs") or {}
        songs = [_track(r) for r in songs_section.get("results") or [] if r.get("videoId")]
        songs_browse = songs_section.get("browseId")
        if songs_browse:
            try:
                _, full_songs = self.ytm.playlist_tracks(songs_browse)
                if full_songs:
                    songs = full_songs
            except Exception:  # noqa: BLE001 - fall back to preview songs if full playlist fetch fails
                logger.warning("artist full songs fetch failed for %s (%s); using preview songs", artist_id, songs_browse)
        related = [{"title": r.get("title") or "", "kind": "artist", "artist_id": r.get("browseId"),
                    "cover": cover_url(r.get("thumbnails")), "artists": []}
                   for r in (a.get("related") or {}).get("results") or [] if r.get("browseId")]
        return {"artist_id": artist_id, "name": a.get("name"), "cover": cover_url(a.get("thumbnails")),
                "songs": self._catalog(songs), "albums": cards("albums"), "singles": cards("singles"),
                "related": related}

    def playlist(self, playlist_id: str) -> dict:
        m = SPOTIFY_BROWSE_ID.fullmatch(playlist_id) if isinstance(playlist_id, str) else None
        if m and m.group(1) == "playlist":
            name, wanted, truncated = spotify.fetch(f"https://open.spotify.com/playlist/{m.group(2)}")
            for t in wanted:
                if t.artists:
                    t.artists = outside._artists(t.artists[0])
            tracks = self._resolve_tracks_parallel(wanted, limit=len(wanted), page=True)
            cover = next((t.get("cover") for t in tracks if t.get("cover")), None)
            return {"playlist_id": playlist_id, "title": name or "Spotify playlist", "cover": cover,
                    "truncated": truncated, "tracks": self._catalog(tracks)}
        p, tracks = self.ytm.playlist_tracks(playlist_id, limit=importer.IMPORT_LIMIT)
        return {"playlist_id": playlist_id, "title": p.get("title"), "cover": cover_url(p.get("thumbnails")),
                "tracks": self._catalog(tracks[:importer.IMPORT_LIMIT])}

    def radio(self, video_id: str) -> list[dict]:
        """Songs like this one, without the ones this person doesn't want recommended."""
        unwanted = self._unwanted()
        return self._catalog([t for t in self._radio(video_id) if not unwanted(t)])

    def _radio(self, video_id: str) -> list[dict]:
        """Song radio: Spotify's anonymous `inspiredby-mix` first (matched to playable YTM audio),
        followed by YouTube Music's own radio, silently falling back to YTM if Spotify is unavailable."""
        video_id = check_video_id(video_id)
        try:
            seed = self.ytm.song(video_id).to_dict()
        except Exception as e:
            if not (isinstance(e, (LookupError, OSError, requests.RequestException))
                    or type(e).__module__.startswith("ytmusicapi")):
                raise
            seed = {}
        pool = self.runtime.io_pool()
        yt = pool.submit(self.ytm.radio, video_id, 50)
        out = pool.submit(self._outside().similar, seed, "spotify") if seed else None
        try:
            yt_tracks = [t.to_dict() for t in yt.result()]
        except Exception:
            if out:
                out.cancel()
            raise
        try:
            votes = out.result() if out else {}
        except Exception:  # noqa: BLE001 - outside recommender failure must not break YTM radio
            logger.warning("Spotify radio unavailable for %s; using YouTube Music radio alone", video_id)
            votes = {}
        sp_raw = votes.get("spotify") or []
        if not sp_raw:
            return yt_tracks

        seed_key = _song_key(seed) if seed.get("title") else ""
        yt_by_key = {_song_key(t): t for t in yt_tracks if t.get("video_id")}
        chosen_sp: list[dict] = []
        to_resolve: list[dict] = []
        seen_sp_keys: set[str] = set()
        for t in sp_raw:
            k = _song_key(t)
            parts = k.split("|")
            if len(parts) < 2 or not parts[0] or not parts[1] or k == seed_key or k in seen_sp_keys:
                continue
            seen_sp_keys.add(k)
            chosen_sp.append(t)
            if k not in yt_by_key and len(to_resolve) < 12:
                to_resolve.append(t)
            if len(chosen_sp) >= 15:
                break

        resolved_pairs = self._resolve_tracks_pairs(to_resolve, limit=12)
        resolved_by_key: dict[str, dict] = {}
        for src_t, hit_t in resolved_pairs:
            resolved_by_key[_song_key(src_t)] = hit_t
            resolved_by_key[_song_key(hit_t)] = hit_t
        merged: list[dict] = []
        seen_vids: set[str] = {video_id}
        seen_keys: set[str] = {seed_key} if seed_key else set()
        for t in chosen_sp:
            k = _song_key(t)
            hit = yt_by_key.get(k) or resolved_by_key.get(k)
            if not hit or not hit.get("video_id") or hit["video_id"] in seen_vids or _song_key(hit) in seen_keys:
                continue
            seen_vids.add(hit["video_id"])
            seen_keys.add(_song_key(hit))
            merged.append(hit)
        if not merged:
            return yt_tracks
        for t in yt_tracks:
            vid = t.get("video_id")
            k = _song_key(t)
            if not vid or vid in seen_vids or (k and k in seen_keys):
                continue
            seen_vids.add(vid)
            if k:
                seen_keys.add(k)
            merged.append(t)
        return merged

    def track(self, video_id: str) -> dict:
        return self._catalog([self.ytm.song(check_video_id(video_id))])[0]

    # personal: filtered for agents, and only if the owner allows it
    def feed(self, refresh: bool = False, _wait: bool = False) -> dict:
        """Past its TTL, the feed you have is served at once and rebuilt in the background (a Genius build is
        ~10-15 s of paced YouTube Music calls). Only a first build, a privacy-rule change or Refresh waits."""
        self._allowed("feed", "your feed")
        refresh = refresh and self.scope == "owner"  # agents can't force expensive rebuilds
        return self.runtime.feeds.get_feed(self, refresh=refresh, wait=_wait, make_deck=_deck_factory(self.runtime, self.store.key))

    def learn_clock(self, tz_offset_min: int) -> None:
        """The listener's minutes behind UTC, from a client. News rebuilds the feed, for its time-of-day row."""
        if self.scope != "owner":
            return
        now, before = time.time(), self.store.clock()
        if self.store.set_clock(clamp(tz_offset_min, -900, 900, 0)) and (
                before is None or daypart(now, before) != daypart(now, self.store.clock())):
            self._start_spare(promote=True, fresh=True)

    def _sig(self) -> str:
        return "" if self.scope == "owner" else self.filter.signature

    def _build(self, shown: dict) -> dict:
        exclude = None if self.scope == "owner" else self.filter.hidden
        out = self._outside()
        use_visitor = self.admin and self.store.visitor_reporting()
        # The first feed is built for somebody looking at a skeleton; feeds.py builds the full one behind it.
        first = self.scope == "owner" and self.runtime.feeds.get(self.key) is None
        return build(self.store, self.ytm, self.log.owned(), random.Random(), exclude=exclude,
                     shown=shown, outside=out.similar,
                     outside_artist=out.artist_similar,
                     resolve=lambda t: resolve_outside(self.ytm, self.store, t),
                     personal_home=(lambda: self.runtime.shared_visitor().home()) if use_visitor else None,
                     catalog=lambda: self.ytm.catalog(patient=self.background), outside_budget=genius.FIRST_BUDGET if first else None)

    def _take_spare(self, sig: str) -> dict | None:
        return self.runtime.feeds.take_spare(self, sig)

    def _keep_spare_ready(self) -> None:
        self.runtime.feeds.keep_spare_ready(self, make_deck=_deck_factory(self.runtime, self.store.key))

    def _start_spare(self, promote: bool = False, fresh: bool = False) -> None:
        self.runtime.feeds.start_spare(
            self.scope, self.account, self.key, make_deck=_deck_factory(self.runtime, self.store.key), promote=promote, fresh=fresh
        )

    def _spare_soon(self) -> None:
        self.runtime.feeds.schedule_retune(self, make_deck=_deck_factory(self.runtime, self.store.key))

    def _build_spare(self, key: str, promote: bool = False, fresh: bool = False) -> None:
        self.runtime.feeds.build_spare(self, key, promote=promote, fresh=fresh)

    def _build_ahead(self, key: str, promote: bool, fresh: bool) -> bool:
        return self.runtime.feeds._build_ahead(self, key, promote, fresh)

    def _unwanted(self):
        """What to keep out of everything recommended (Store.unwanted). Agents are never told: a gap would tell them."""
        return self.store.unwanted() if self.scope == "owner" else lambda t: False

    def _serve(self, base: dict) -> dict:
        flt = _OWNER_FILTER if self.scope == "owner" else self.filter
        # Judged on every answer, not when the feed was built: "Don't recommend this" works on the very next one.
        unwanted = self._unwanted()
        shelves = flt.feed([s for s in base["shelves"] if not (_named_after_its_song(s) and unwanted(s["seed"]))])
        owned = self._owned()
        liked = self._liked()
        # A cached feed can outlive the part of the day its row was built for: "Tonight" is not served at breakfast.
        part = daypart(time.time(), self.store.clock())
        shelves = [s for s in shelves if s.pop("daypart", part) == part]
        if self.scope == "owner":
            shelves = self._with_recent(shelves)
        for s in shelves:
            items = [t.to_dict() if isinstance(t, Track) else t for t in s["items"]]
            s["items"] = flt.catalog([t for t in items if not unwanted(t)], owned, liked)
        shelves = [s for s in shelves if s["items"]]
        if self.scope == "owner" and not self.store.locked:
            shown = {t.get("video_id") for s in shelves for t in s["items"]}
            self.runtime.feeds.suggest(self.account, {v: k for v, k in (base.get("via") or {}).items() if v in shown})
        start_with_song = self._start_with_song(shelves, flt, unwanted, owned, liked)
        return {
            "generated": base["generated"],
            "cold_start": base["cold_start"],
            "shelves": shelves,
            "start_with_song": start_with_song,
        }

    def _start_with_song(
        self,
        shelves: list[dict],
        flt: Filter,
        unwanted,
        owned: set[str],
        liked: set[str],
        limit: int = 6,
    ) -> list[dict]:
        """Compact 3-6 playable song picks for Discover's "Start with a song" launcher with zero upstream calls."""
        picks: list[dict] = []
        seen_vids: set[str] = set()
        seen_artists: set[str] = set()

        def try_add(raw: dict, *, require_distinct_artist: bool) -> None:
            if len(picks) >= limit:
                return
            vid = raw.get("video_id")
            if not vid or vid in seen_vids or raw.get("kind", "song") not in ("song", None):
                return
            if not (raw.get("title") or "").strip() or unwanted(raw) or flt.hidden(raw):
                return
            lead = key((raw.get("artists") or [""])[0]) if raw.get("artists") else ""
            if require_distinct_artist and lead and lead in seen_artists:
                return
            seen_vids.add(vid)
            if lead:
                seen_artists.add(lead)
            picks.append(dict(raw))

        # Pass 1: distinct lead artists across already-loaded shelves (zero extra DB or upstream calls)
        for shelf in shelves:
            for item in shelf.get("items") or []:
                try_add(item, require_distinct_artist=True)
                if len(picks) >= limit:
                    break
            if len(picks) >= limit:
                break

        # Pass 2: if still under limit on owner scope, top up from local recent plays or library
        if len(picks) < limit and self.scope == "owner" and not self.store.locked:
            for extra in (*self.store.recent_songs(12), *self._library_rows()[:12]):
                try_add({**extra, "kind": "song"}, require_distinct_artist=True)
                if len(picks) >= limit:
                    break

        # Pass 3: relax distinct-artist preference if pool is tiny
        if len(picks) < 3:
            for shelf in shelves:
                for item in shelf.get("items") or []:
                    try_add(item, require_distinct_artist=False)
                    if len(picks) >= limit:
                        break
                if len(picks) >= limit:
                    break

        marked = flt.catalog(picks, owned, liked)
        return [{**t, "seed_id": t["video_id"]} for t in marked]

    def _with_recent(self, shelves: list[dict]) -> list[dict]:
        """Recently played and Jump back in, under Quick picks. Read from history on every open, because a cached feed
        would show what you had played half an hour ago. Listen again gives way to them."""
        no = self.store.disliked()
        songs = [{**t, "kind": "song"} for t in self.store.recent_songs(RECENT_ROW + len(no)) if t["video_id"] not in no]
        songs, albums = songs[:RECENT_ROW], self.store.recent_albums()
        rows = []
        if len(songs) >= 3:
            rows.append({"id": "recently-played", "title": "Recently played", "source": "history", "items": songs})
        shown = {t["video_id"] for t in songs} if rows else set()
        shelves = [s if s["id"] != "listen-again" else
                   {**s, "items": [t for t in s["items"] if t.get("video_id") not in shown][:RECENT_ROW]} for s in shelves]
        shelves = [s for s in shelves if s["items"]]
        if albums:
            rows.append({"id": "jump-back-in", "title": "Jump back in", "source": "history",
                         "subtitle": "Albums you've been playing", "items": albums})
        at = 1 if shelves and shelves[0]["id"] == "genius-mix" else 0
        return [*shelves[:at], *rows, *shelves[at:]]

    def _library_rows(self) -> list[dict]:
        files = self.log.files(None)
        if self._owners_rules:  # the library is shared, except what the owner, or an agent for them, downloaded and hides
            files = [r for r in files if r["actor"] not in (OWNER, "agent") or not self._owners_rules.hidden_file(r)]
        rows = [{"video_id": r["video_id"], "title": r["title"],
                 "artists": [a.strip() for a in (r["artist"] or "").split(",") if a.strip()],
                 "album": r["album"], "album_id": r.get("album_id"), "cover": r.get("cover"),
                 # who asked for what is each person's own, and an admin sees this number on the owner's private downloads
                 "job": r["job"] if self.admin or r["actor"] == self.actor else None,
                 "path": r["path"], "created": r["created"]} for r in files]
        if self.scope == "owner":
            return rows
        # filter first, then limit: limits must not reveal hidden rows
        return [self.filter.track(r) for r in rows if not self.filter.hidden_file(r)]

    def library(self, n: int = 200) -> list[dict]:
        self._allowed("library", "your library")
        rows = self._library_rows()[:clamp(n, 1, 5000, 200)]
        if self.scope != "owner":
            for r in rows:
                r.pop("job", None)  # job ids line up with /api/jobs timestamps
        return rows

    # ---- streamed songs in Navidrome playlists (owner and people, never agents) --------------
    def _playlist_id(self, pid) -> str:
        self._owner_only("playlists")
        if not isinstance(pid, str) or not PLAYLIST_ID.fullmatch(pid):
            raise ValueError("bad playlist id")
        return pid

    def _list(self, pid, *, edit: bool = False) -> tuple[Store, str]:
        """Where playlist `pid` lives and this account's role in it: a list shared with them is in its owner's store."""
        from .social import sharing  # it builds on this module
        return sharing.access(self.store, self._playlist_id(pid), edit=edit)

    def playlist_items(self, pid: str) -> list[dict]:
        from .social import sharing
        store, _ = self._list(pid)
        items = store.playlist_items(pid)
        if store.account != self.account:
            items = sharing.visible(store, items)
        who = sharing.added_by(store, pid)
        marked = self._catalog([i["track"] for i in items])  # owned/liked marks, like any song list
        return [{**i, "track": t, "added_by": who.get(i["id"])} for i, t in zip(items, marked, strict=True)]

    def add_playlist_item(self, pid: str, track, slot) -> dict:
        from .social import sharing
        store, _ = self._list(pid, edit=True)
        if not isinstance(track, dict) or not isinstance(track.get("title"), str):
            raise BadRequest("track needs a title and video_id")
        check_video_id(track.get("video_id"))
        if isinstance(slot, bool) or not isinstance(slot, (int, float)) or not math.isfinite(slot) or slot < 0:
            raise ValueError("slot must be a number >= 0")
        clean = clean_song(track)
        if not clean["title"]:
            raise BadRequest("track needs a title and video_id")
        clean["kind"] = "song"
        if not (isinstance(clean.get("cover"), str) and clean["cover"].startswith("https://")):
            clean["cover"] = None  # other people's apps draw it: only a web picture, never a path or another scheme
        held = store.has_playlist_song(pid, clean["video_id"])
        item = store.add_playlist_item(pid, clean, slot)
        if store.account != self.account and not held:
            sharing.note_added(store, item, self.account)
        return {"id": item}

    def remove_playlist_item(self, pid: str, item_id: int) -> bool:
        store, _ = self._list(pid, edit=True)
        return self._shows(store, pid, item_id) and store.remove_playlist_item(pid, item_id)

    def move_playlist_item(self, pid: str, item_id: int, slot) -> bool:
        store, _ = self._list(pid, edit=True)
        if isinstance(slot, bool) or not isinstance(slot, (int, float)) or not math.isfinite(slot) or slot < 0:
            raise ValueError("slot must be a number >= 0")
        return self._shows(store, pid, item_id) and store.move_playlist_item(pid, item_id, slot)

    def _shows(self, store: Store, pid: str, item_id: int) -> bool:
        """A song the list's owner hides is, for everyone else, not in it."""
        from .social import sharing
        return store.account == self.account or any(i["id"] == item_id for i in sharing.visible(store, store.playlist_items(pid)))

    def drop_playlist(self, pid: str) -> int:
        return self.store.drop_playlist(self._playlist_id(pid))

    # ---- Tapedeck's own playlists (owner and people, never agents) ---------------------------
    def my_playlists(self, has: str | None = None) -> list[dict]:
        self._owner_only("playlists")
        lists = self.store.playlists(has)
        covers = self.store.playlist_covers_many([p["id"] for p in lists])
        return [{**p, "covers": covers[p["id"]]} for p in lists]

    def create_playlist(self, name) -> dict:
        self._owner_only("playlists")
        name = _playlist_name(name)
        return {"id": self.store.create_playlist(name), "name": name}

    def my_playlist(self, pid: str) -> dict:
        from .social import sharing
        store, role = self._list(pid)
        meta = store.playlist_meta(pid)
        if not meta:
            raise LookupError("no such playlist")
        if role != "owner":  # where it was imported from, and what wasn't found (it can be a song they hide), is theirs
            meta |= {"source_url": None, "missed": []}
            if meta["state"] == "failed":  # nothing they can retry, and the apps would show a Retry that never ends
                meta["state"] = "ready"
        return {**meta, "role": role, **sharing.page_extras(store, pid), "items": self.playlist_items(pid)}

    def rename_playlist(self, pid: str, name) -> bool:
        return self.store.rename_playlist(self._playlist_id(pid), _playlist_name(name))

    def delete_playlist(self, pid: str) -> bool:
        return self.store.delete_playlist(self._playlist_id(pid))

    def import_playlist(self, link, into=None) -> dict:
        """Read the link now (so a bad link fails here, with no empty playlist left), then match and fill in the
        background. The client polls `my_playlist` until `state` is "ready". `into` (Retry): this account's own
        playlist whose import stopped. It is filled up instead of making a new one, so its name, its sharing and the
        songs added to it since stay. Without `into`, a stopped import of the same link is filled up too (Store.restart_import)."""
        self._owner_only("playlists")
        self.store.check_may("import")
        if not isinstance(link, str) or not link.strip():
            raise ValueError("Paste a YouTube Music, Spotify or Apple Music playlist link")
        with _imports_lock:  # fail fast, before reading the link
            _check_import_room(self.account)
        stopped = None
        if into is not None:
            stopped = self.store.playlist_meta(self._playlist_id(into))
            if not stopped:
                raise NotFound("no such playlist")
            if stopped["state"] != "failed":
                raise Conflict("That playlist has already finished importing.")
        source, name, wanted, truncated = importer.read_link(link, self.ytm)
        if not wanted:
            raise ValueError("That playlist has no songs Tapedeck can read")
        name = stopped["name"] if stopped else _playlist_name(name)
        account, ytm = self.account, self.ytm

        reservation = _ImportReservation()
        with _imports_lock:  # reserve a slot without holding the lock across SQLite writes
            _check_import_room(account)
            _imports.append((account, reservation))
        pid = None
        started = False
        try:
            if stopped:
                pid = into
                self.store.set_playlist_state(pid, "importing")
            elif again := self.store.restart_import(link.strip()):
                pid, name = again
            else:
                pid = self.store.create_playlist(name, source=source, source_url=link.strip(), state="importing")

            def run():  # fill() logs a failure and marks the playlist "failed" itself
                importer.fill(lambda: Store(account=account), ytm, pid, wanted, resolve=match_cached)

            t = threading.Thread(target=run, name=f"import-{pid}", daemon=True)
            t.start()
            started = True
            with _imports_lock:
                _imports[:] = [(a, t if th is reservation else th) for a, th in _imports]
            reservation.release()
        except Exception:
            with _imports_lock:
                _imports[:] = [(a, th) for a, th in _imports if th is not reservation]
            reservation.release()
            if pid is not None and not started:
                try:
                    self.store.set_playlist_state(pid, "failed")
                except Exception:
                    logger.exception("couldn't mark playlist %s failed after thread start error", pid)
            raise
        return {"id": pid, "name": name, "source": source, "state": "importing", "total": len(wanted),
                "truncated": truncated}


    def check_import_free(self) -> None:
        """Before an upload is read: people only, one import at a time per person (a playlist link or a library),
        and room on the server."""
        self._listener_only("library imports")
        self.store.check_may("import")
        if self.store.importing():
            raise Conflict("An import is already running. Wait for it to finish, then try again.")
        with _imports_lock:
            _check_import_room(self.account)

    def import_library(self, export: "exports.Export", *, replace_history: bool = False) -> dict:
        """Read a whole library export now (a file Tapedeck can't read fails here, with nothing saved), store the
        work list, and match it in the background. The client polls `library_import` for progress."""
        with export:  # every file is read here; the zips and temporary files close after, refused or not
            self.check_import_free()
            lib = exports.read(export)
        playlists = [(p.key, _playlist_name(p.name), [t.to_dict() for t in p.songs]) for p in lib.playlists if p.songs]
        likes = [t.to_dict() for t in lib.likes]
        if not (playlists or likes or lib.artists or lib.history):
            raise ValueError("That export has no playlists, liked songs, artists or listening history Tapedeck can read")
        account = self.account
        reservation = _ImportReservation()
        with _imports_lock:  # reserve a slot without holding the lock across SQLite writes
            _check_import_room(account)
            _imports.append((account, reservation))
        iid = None
        started = False
        try:
            try:
                iid = self.store.start_import(
                    lib.service, playlists, likes, lib.artists, lib.history, replace_history=replace_history,
                )
            except ImportRunning as e:  # two uploads at once: the second one stops here
                raise Conflict(str(e)) from e
            t = _bulk_thread(iid, account, self.ytm, runtime=self.runtime, key=self.store.key)
            t.start()
            started = True
            with _imports_lock:
                _imports[:] = [(a, t if th is reservation else th) for a, th in _imports]
            reservation.release()
        except Exception:
            with _imports_lock:
                _imports[:] = [(a, th) for a, th in _imports if th is not reservation]
            reservation.release()
            if iid is not None and not started:
                try:
                    self.store.finish_import(iid, state="failed", error="couldn't start import worker")
                except Exception:
                    logger.exception("couldn't mark import %s failed after thread start error", iid)
            raise
        return self.store.import_summary(iid)

    def library_import(self) -> dict | None:
        self._owner_only("library imports")
        return self.store.import_summary()

    def likes(self) -> list[dict]:
        self._allowed("likes", "your likes")
        self._opened()
        liked = self.store.liked_tracks()
        if self.scope != "owner":
            liked = self.filter.tracks(liked)
        owned = self._owned()
        return [{**t, "owned": t["video_id"] in owned, "liked": True} for t in liked]

    def dislikes(self, n: int = 200) -> list[dict]:
        """The songs this person doesn't want recommended, the last one first: [{at, track}]."""
        self._listener_only("your disliked songs")
        found = self.store.disliked_tracks()[:clamp(n, 1, 1000, 200)]
        marked = self._catalog([t for _, t in found])
        return [{"at": at, "track": t} for (at, _), t in zip(found, marked, strict=True)]

    def undislike(self, video_id: str) -> int:
        """The song may be recommended again. It does not become liked."""
        self._listener_only("your disliked songs")
        if not self.store.undislike(video_id):
            raise NotFound("That song is not on your list of songs you don't want")
        return 1

    def taste(self, n: int = 10) -> list[dict]:
        """Top artists from your own listening. Agents get names only, and private songs never count."""
        self._allowed("feed", "your top artists")
        self._opened()
        n = clamp(n, 1, 50, 10)
        exclude = None if self.scope == "owner" else self.filter.hidden
        top = self.store.top_artists(self.log.owned(), n * 2, exclude=exclude)
        if self.scope == "owner":
            return top[:n]
        visible = [a for a in top if not self.filter.hidden({"kind": "artist", "title": a["name"],
                                                               "artist_id": a["artist_id"]})][:n]
        return [{"name": a["name"], "artist_id": a["artist_id"]} for a in visible]

    def history(self, n: int = 50) -> list[dict]:
        self._listener_only("listening history")
        return self.store.history(clamp(n, 1, 500, 50))

    def recap(self, period: str, tz_offset_min: int = 0) -> dict:
        """This account's week, month or year (see recap.py), Spotify history included. Plays are private
        listening: owner scope only. Top artists get their photos, as Profile's do."""
        self._listener_only("your recap")
        from . import recap
        r = recap.build(self.store, period, clamp(tz_offset_min, -900, 900, 0))
        _fetch_portraits(self.ytm, r["top_artists"], pool=self.runtime.io_pool())
        return r

    def outside(self) -> dict:
        """What listening history other services' exports brought over, for the Recap page's From Spotify switch."""
        self._listener_only("your Spotify history")
        out = {"spotify": self.store.outside_stats("spotify")}
        yt = self.store.outside_stats("youtube")
        if yt["plays"] > 0:
            out["youtube"] = yt
        return out

    def taste_history(self) -> dict:
        """Imported outside taste history summary and 2-year decayed artist weights (Spotify & YouTube Takeout)."""
        self._listener_only("your imported taste history")
        return {
            "spotify": self.store.outside_stats("spotify"),
            "youtube": self.store.outside_stats("youtube"),
            "artists": self.store.outside_taste_artists(limit=50),
        }

    def clear_taste_history(self, source: str | None = None) -> dict:
        """Clear imported taste history (optionally one source: 'youtube' or 'spotify') without touching live plays."""
        self._listener_only("your imported taste history")
        if source is not None and source not in ("spotify", "youtube"):
            raise ValueError("source must be 'spotify' or 'youtube'")
        removed = self.store.clear_outside_plays(source)
        self.runtime.feeds.forget(self.account)
        return {"removed": removed}

    # ---- taste exclusions & blocklist --------------------------------------------------------
    def taste_exclusions(self) -> dict:
        self._owner_only("taste exclusions")
        return {"exclusions": self.store.taste_exclusions()}

    def add_taste_exclusion(self, kind: str, target_id: str) -> dict:
        self._owner_only("taste exclusions")
        entry = self.store.add_taste_exclusion(kind, target_id)
        self.runtime.feeds.forget(self.account)
        return entry

    def remove_taste_exclusion(self, kind: str, target_id: str) -> bool:
        self._owner_only("taste exclusions")
        removed = self.store.remove_taste_exclusion(kind, target_id)
        if removed:
            self.runtime.feeds.forget(self.account)
        return removed

    def taste_blocklist(self) -> dict:
        self._owner_only("taste blocklist")
        return {"items": self.store.taste_blocklist()}

    def add_taste_block(self, kind: str, key_: str, label: str | None = None) -> dict:
        self._owner_only("taste blocklist")
        entry = self.store.add_taste_block(kind, key_, label)
        self.runtime.feeds.forget(self.account)
        return entry

    def remove_taste_block(self, kind: str, key_: str) -> bool:
        self._owner_only("taste blocklist")
        removed = self.store.remove_taste_block(kind, key_)
        if removed:
            self.runtime.feeds.forget(self.account)
        return removed

    # ---- editable auto-refreshing Flows ------------------------------------------------------
    def _public_flow(self, flow: dict, tracks: list[dict] | None = None) -> dict:
        out = {k: v for k, v in flow.items() if not k.startswith("_")}
        if tracks is not None:
            out["tracks"] = self._catalog(tracks)
            out["track_count"] = len(out["tracks"])
        return out

    def list_flows(self) -> dict:
        self._owner_only("flows")
        return {"flows": self.store.list_flows(), "templates": flows.list_templates()}

    def create_flow(self, data: dict) -> dict:
        self._owner_only("flows")
        name, tpl_id, enabled, recipe = flows.normalize_flow_config(data)
        created = self.store.create_flow(name, tpl_id, enabled, recipe)
        should_refresh = enabled and data.get("refresh", True) is not False
        if should_refresh:
            return self.refresh_flow(created["id"])
        return self._public_flow(created, [])

    def get_flow(self, flow_id: str) -> dict:
        self._owner_only("flows")
        flow = self.store.get_flow(flow_id)
        if not flow:
            raise NotFound("no such flow")
        return self._public_flow(flow, self.store.flow_tracks(flow_id))

    def update_flow(self, flow_id: str, data: dict) -> dict:
        self._owner_only("flows")
        existing = self.store.get_flow(flow_id)
        if not existing:
            raise NotFound("no such flow")
        was_excluded = bool(existing.get("exclude_from_taste"))
        name, _, enabled, recipe = flows.normalize_flow_config(data, existing=existing)
        updated = self.store.update_flow(flow_id, name=name, enabled=enabled, recipe=recipe)
        if not updated:
            raise NotFound("no such flow")
        if was_excluded != bool(recipe.get("exclude_from_taste")):
            self.runtime.feeds.forget(self.account)
        return self._public_flow(updated, self.store.flow_tracks(flow_id))

    def delete_flow(self, flow_id: str) -> bool:
        self._owner_only("flows")
        existing = self.store.get_flow(flow_id)
        if not existing:
            return False
        deleted = self.store.delete_flow(flow_id)
        if deleted and existing.get("exclude_from_taste"):
            self.runtime.feeds.forget(self.account)
        return deleted

    def refresh_flow(self, flow_id: str) -> dict:
        self._owner_only("flows")
        flow = self.store.get_flow(flow_id)
        if not flow:
            raise NotFound("no such flow")
        if not flow.get("enabled"):
            raise Conflict("Enable this flow before refreshing")
        tracks, last_artists = flows.generate(
            flow,
            self.store,
            self.ytm,
            self._library_rows(),
            owned=self._owned(),
        )
        self.store.save_flow_tracks(flow_id, tracks, last_artists)
        refreshed = self.store.get_flow(flow_id) or flow
        return self._public_flow(refreshed, self.store.flow_tracks(flow_id))

    def save_flow_as_playlist(self, flow_id: str, name: str | None = None) -> dict:
        self._owner_only("flows")
        flow = self.store.get_flow(flow_id)
        if not flow:
            raise NotFound("no such flow")
        tracks = self.store.flow_tracks(flow_id)
        playlist_name = _playlist_name(name if name is not None else flow["name"])
        pid = self.store.create_playlist(playlist_name, source="flow")
        if tracks:
            clean_tracks = [
                {k: v for k, v in t.items() if k not in ("source", "reason", "position")}
                for t in tracks
            ]
            self.store.add_playlist_items(pid, clean_tracks)
        return {"playlist_id": pid, "name": playlist_name, "count": len(tracks)}

    # ---- Bridge Two Songs --------------------------------------------------------------------
    def bridge_songs(
        self,
        from_id: str,
        to_id: str,
        *,
        length: int = bridge.DEFAULT_LENGTH,
        avoid=(),
    ) -> dict:
        self._allowed("feed", "song bridge")
        from_id = check_video_id(from_id)
        to_id = check_video_id(to_id)
        if not isinstance(avoid, (list, tuple, set)):
            raise BadRequest("avoid must be a list of video_ids")
        result = bridge.bridge_tracks(
            self.store,
            self.ytm,
            self._library_rows(),
            from_id,
            to_id,
            length=clamp(length, bridge.MIN_LENGTH, bridge.MAX_LENGTH, bridge.DEFAULT_LENGTH),
            avoid=list(avoid)[:200],
        )
        marked = self._catalog(result["tracks"])
        return {
            "from": marked[0] if marked else self._catalog([result["from"]])[0],
            "to": marked[-1] if marked else self._catalog([result["to"]])[0],
            "tracks": marked,
            "source": result["source"],
        }

    def bridge_seeds(self, q: str = "", limit: int = 12) -> dict:
        self._allowed("feed", "song bridge")
        seeds = bridge.bridge_seeds(
            self.store,
            self.ytm,
            self._library_rows(),
            q=q if isinstance(q, str) else "",
            limit=clamp(limit, 1, 30, 12),
        )
        return {"seeds": self._catalog(seeds)}

    # ---- Smart Repeat ("Infinite Jukebox") ---------------------------------------------------
    def smart_repeat(self, video_id: str) -> dict:
        check_video_id(video_id)
        file_path = None
        if self.scope == "owner" and music_drive_answers():
            file_path = self.log.have(video_id)
        return smart_repeat.plan_for_track(self.store, video_id, file_path)

    def clear_history(self, entry_id: int | None = None) -> int:
        """Delete one history entry, or all listening history (likes stay). Genius forgets those plays too."""
        self._listener_only("listening history")
        removed = self.store.delete_history(entry_id)
        if entry_id is not None and not removed:
            raise NotFound("no such history entry")
        if entry_id is None:
            self.store.clear_outside_cache()
            out_src = self.runtime.shared_outside()
            if hasattr(out_src, "clear_cache"):
                out_src.clear_cache()
        self.runtime.feeds.forget(self.account)  # rebuild from what's left
        return removed

    # ---- onboarding: taste picks (owner and people, never agents) ----------------------------
    def taste_suggest(self, n: int = 12) -> dict:
        """Artists to pick from while onboarding: your own top artists, then the lead artists of YouTube Music's home
        shelves, each with the portrait from their artist page. Also the picks saved so far."""
        self._listener_only("taste picks")
        out: list[dict] = []
        seen: set[str] = set()

        def add(name, aid, cover=None):
            if name and aid and aid not in seen and len(out) < n:
                seen.add(aid)
                out.append({"title": name, "kind": "artist", "artist_id": aid, "cover": cover, "artists": []})

        for a in self.store.top_artists(self.log.owned(), n):
            add(a["name"], a["artist_id"])
        if len(out) < n:
            try:
                home = self.ytm.home()
            except Exception:
                logger.exception("YouTube Music home shelves unavailable for taste suggestions")
                home = []
            for shelf in home:
                for t in shelf.get("items") or []:
                    t = t.to_dict() if isinstance(t, Track) else t
                    if t.get("video_id") and t.get("artist_id"):
                        add((t.get("artists") or [""])[0], t["artist_id"])
        _fetch_portraits(self.ytm, out, pool=self.runtime.io_pool())
        return {"artists": out, "picked": self.store.picks()}

    def taste_seed(self, artists) -> dict:
        """Save the artists picked while onboarding; Genius seeds from them until your own history is enough."""
        self._owner_only("taste picks")
        if not isinstance(artists, list) or len(artists) > 50:
            raise ValueError("artists must be a list of up to 50 {artist_id, name}")
        clean = []
        for a in artists:
            if not isinstance(a, dict) or not isinstance(a.get("artist_id"), str) or not PLAYLIST_ID.fullmatch(a["artist_id"]):
                raise ValueError("each artist needs an artist_id")
            name = a.get("name")
            if not isinstance(name, str) or not name.strip():
                raise ValueError("each artist needs a name")
            cover = a.get("cover") if isinstance(a.get("cover"), str) else None
            clean.append({"artist_id": a["artist_id"], "name": name.strip()[:120], "cover": cover})
        n = self.store.set_picks(clean)
        self.runtime.feeds.forget(self.account)
        return {"picked": n}

    # ---- Profile page (owner and people, never agents) ---------------------------------------
    def profile(self) -> dict:
        """Who you are and what you've played: this week's numbers, this month's top artists and songs, your playlists
        and what you played last."""
        self._listener_only("your profile")
        now = time.time()
        s = self.store
        username = s.login_for(self.account)
        top = s.top_artists_since(now - 30 * 86400, 5)
        _fetch_portraits(self.ytm, top, pool=self.runtime.io_pool())
        # The owner's library is the whole library; a person counts only the songs their own downloads saved.
        downloads = self.log.count() if self.admin else self.log.count_for(self.account)
        lists = s.playlists()
        shown_lists = lists[:PROFILE_PLAYLISTS]
        covers = s.playlist_covers_many([p["id"] for p in shown_lists])
        return {"account": self.account, "username": username,
                "display_name": s.shown_name(), "owner": self.admin,
                "role": s.role(self.account), "avatar": avatar.url(self.account, s.avatar_version()),
                "devices": s.session_count(),
                "stats": {**s.profile_stats(now), "downloads": downloads},
                "top_artists": top,
                "top_songs": s.top_songs_since(now - 30 * 86400, 5),
                "playlist_count": len(lists),
                "playlists": [{"id": p["id"], "name": p["name"], "count": p["count"], "source": p["source"],
                               "state": p["state"], "covers": covers.get(p["id"], [])} for p in shown_lists],
                "recent": s.recent_songs(5)}

    def set_profile(self, data) -> dict:
        """Edit profile: the display name shown on the Profile page (not the sign-in username)."""
        self._owner_only("your profile")
        name = clean_display_name(data.get("display_name") if isinstance(data, dict) else None)
        self.store.set_display_name(name)
        return {"display_name": name}

    def avatar_of(self, account: str) -> tuple[bytes, str]:
        """(JPEG, version) of anyone's picture, for a signed-in person."""
        self._owner_only("profile pictures")
        got = Store(account=account).avatar()
        if not got:
            raise NotFound("no picture")
        return got

    def set_avatar(self, raw: bytes | None) -> dict:
        """Your picture, from the bytes of a JPEG, PNG or WebP; None removes it."""
        self._owner_only("your profile")
        jpeg = None if raw is None else avatar.clean(raw)
        ver = avatar.version(jpeg) if jpeg else None
        self.store.set_avatar(jpeg, ver or "")
        return {"avatar": avatar.url(self.account, ver)}

    def autoplay(self, video_id: str, exclude=(), n: int = 10) -> list[dict]:
        """What to play after `video_id` when the queue runs out. YouTube Music's own Up Next for that song is the
        candidate pool (Spotify closed its recommendations API to new apps in Nov 2024). It is re-ranked with your
        Genius taste: songs you played recently, skipped or disliked, and anything already queued are dropped;
        artists you play rise; at most 2 songs per artist; and a quarter comes from the radio of one of your
        favourites so a long session doesn't drift away from you."""
        self._allowed("feed", "your recommendations")
        check_video_id(video_id)
        n = clamp(n, 1, 25, 10)
        exclude = {v for v in (exclude or []) if isinstance(v, str)}
        owned = self.log.owned()
        scores = self.store.track_scores(owned)
        if self.scope != "owner":
            scores = {v: e for v, e in scores.items() if not self.filter.hidden(e["track"])}
        unwanted = self._unwanted()
        personal = self.store.recent_skips() | self.store.recently_played(50)
        if self.scope != "owner":  # a hidden song must not even leave a gap: only ban what the agent may see
            personal = {v for v in personal if v in scores}
        banned = personal | exclude | {video_id}
        affinity: dict[str, float] = {}
        for e in scores.values():
            for a in e["track"].get("artists") or []:
                affinity[key(a)] = affinity.get(key(a), 0.0) + e["score"]

        # The same songs as other uploads (a Spotify pick resolves to the album track, not the video you skipped).
        # Agents: only songs they may see, or the presence of a ban would tell them what's in your history.
        recognisable = banned if self.scope == "owner" else banned & set(scores)
        banned_keys = {_song_key(t) for t in self.store.titles(recognisable)}

        trusted = genius.trust(self.store.history_summary(set(scores))["via"])

        def boost(t: dict) -> float:
            return 0.15 * max(min(affinity.get(key((t.get("artists") or [""])[0]), 0.0), 5.0), -5.0)

        def ranked(votes: dict[str, list[dict]]) -> list[dict]:
            """Every service's list votes by position; the same song from several services is one candidate
            (matched by title and lead artist) and gets a bonus per extra service. The YouTube Music copy is kept
            when there is one; otherwise the song is matched to its audio track only if it's actually picked."""
            cands: dict[str, dict] = {}
            for source, tracks in votes.items():
                w = SOURCE_WEIGHT.get(source, 0.5) * trusted.get(AUTOPLAY_VIA.get(source, source), 1.0)
                for pos, d in enumerate(tracks):
                    k = _song_key(d)
                    parts = k.split("|")
                    if len(parts) < 2 or not parts[0] or not parts[1] or k in banned_keys or d.get("video_id") in banned \
                            or unwanted(d):
                        continue
                    c = cands.setdefault(k, {"track": None, "outside": None, "votes": {}})
                    if d.get("video_id"):
                        c["track"] = c["track"] or d
                    else:
                        c["outside"] = c["outside"] or d
                    c["votes"][source] = max(c["votes"].get(source, 0.0), w * (1 - pos / (len(tracks) + 1)))
            for c in cands.values():
                c["score"] = (sum(c["votes"].values()) + AGREE_BONUS * (len(c["votes"]) - 1)
                              + boost(c["track"] or c["outside"]))
            return sorted(cands.values(), key=lambda c: -c["score"])

        top = sorted((e for e in scores.values() if e["score"] > 0 and e["track"].get("video_id") not in (video_id,)
                      and not unwanted(e["track"])),
                     key=lambda e: -e["score"])
        try:
            seed = self.ytm.song(video_id).to_dict()
        except Exception as e:
            if not (isinstance(e, (LookupError, OSError, requests.RequestException))
                    or type(e).__module__.startswith("ytmusicapi")):
                raise
            seed = {}
        if seed.get("title"):  # its audio version (another id) and other services' copies mustn't come back
            banned_keys.add(_song_key(seed))
        pool = self.runtime.io_pool()
        yt = pool.submit(self.ytm.radio, video_id, 50)
        out = pool.submit(self._outside().similar, seed) if seed else None
        fav = pool.submit(self.ytm.radio, top[0]["track"]["video_id"], 25) if top else None
        try:
            votes = {"youtube": [t.to_dict() for t in yt.result()]}
        except Exception:
            if out:
                out.cancel()
            if fav:
                fav.cancel()
            raise
        try:
            votes.update(out.result() if out else {})
        except Exception:
            logger.exception("other services' recommendations failed; autoplay uses YouTube Music alone")
        anchor: list[dict] = []
        if fav:
            try:
                anchor = ranked({"youtube": [t.to_dict() for t in fav.result()]})
            except Exception:
                logger.exception("anchor radio failed; autoplay continues from the current song only")
        main = ranked(votes)
        logger.info("autoplay %s: %s", video_id, {s: len(v) for s, v in votes.items()})

        picks, per_artist, seen, resolves, via = [], {}, set(), 0, {}
        streams = [iter(main), iter(anchor)]
        while len(picks) < n:
            src = streams[1] if anchor and len(picks) % 4 == 3 else streams[0]
            c = next(src, None) or next(streams[0], None) or next(streams[1], None)
            if c is None:
                break
            t = c["track"]
            if t is None:
                if self.scope != "owner" and self.filter.hidden(c["outside"]):
                    continue
                known, hit = self.store.xmatch_get(match_key(c["outside"]))
                if known:
                    t = hit
                else:
                    if resolves >= 2 * n:  # bound the first-time searches; cached matches cost nothing
                        continue
                    resolves += 1
                    t = resolve_outside(self.ytm, self.store, c["outside"])
                if not t or t.get("video_id") in banned or _song_key(t) in banned_keys or unwanted(t):
                    continue
            if self.scope != "owner" and self.filter.hidden(t):
                continue
            lead = key((t.get("artists") or [""])[0])
            if t["video_id"] in seen or per_artist.get(lead, 0) >= 2:
                continue
            seen.add(t["video_id"])
            per_artist[lead] = per_artist.get(lead, 0) + 1
            picks.append(dict(t))
            via[t["video_id"]] = ",".join(sorted({AUTOPLAY_VIA.get(s, s) for s in c["votes"]}))
        if self.scope == "owner":
            if not self.store.locked:
                self.runtime.feeds.suggest(self.account, via)
            self._prefetch_ids([t["video_id"] for t in picks[:2]])
        return self._catalog(picks)

    def event(self, track: dict, event: str, at: float | None = None, playlist_id: str | None = None) -> dict:
        """Record a listening event that happened `at` (None: now). Returns the track with what the catalog knew about it
        filled in."""
        self._listener_only("recording plays")  # agents can't fake plays to steer your feed
        if not isinstance(track, dict):
            raise BadRequest("track must be an object")
        check_video_id(track.get("video_id"))
        if at is not None and event in Store.LISTENING and at <= self.store.cleared_at():
            return track
        if track.get("title") == UNTITLED:  # an app plays it from History: the catalog may know its title by now
            track = {**track, "title": None}
        agent_filter = Filter("agent", self.store.rules()) if self.admin else None
        raw_artists = track.get("artists")
        artists_valid = (
            isinstance(raw_artists, list)
            and bool(raw_artists)
            and all(isinstance(a, str) and a.strip() for a in raw_artists)
        )
        needs_meta = bool(
            agent_filter and (
                (agent_filter.album_ids and not track.get("album_id"))
                or (agent_filter.album_keys and not track.get("album"))
                or (
                    agent_filter.artist_ids
                    and (not track.get("artist_id") or (isinstance(raw_artists, list) and len(raw_artists) > 1))
                )
            )
        )
        credit_names: list[str] | None = None
        credit_ids: list[str | None] | None = None
        if not track.get("title") or not artists_valid or needs_meta:  # privacy rules match on names/ids
            try:
                if agent_filter and agent_filter.artist_ids and hasattr(self.ytm, "song_row"):
                    row = self.ytm.song_row(track["video_id"])
                    full = _track(row).to_dict()
                    credits = row.get("artists") or []
                    credit_names = [a.get("name", "") if isinstance(a, dict) else "" for a in credits]
                    credit_ids = [a.get("id") if isinstance(a, dict) else None for a in credits]
                else:
                    full = self.ytm.song(track["video_id"]).to_dict()
                # An artist id that comes from here goes with the names from here: the sender's can be several in one text.
                keep = artists_valid and (track.get("artist_id") or not full.get("artists"))
                track = {**full, **{k: v for k, v in track.items() if v and (k != "artists" or keep)}}
            except Exception as e:
                if not (isinstance(e, (LookupError, OSError, requests.RequestException))
                        or type(e).__module__.startswith("ytmusicapi")):
                    raise
                logger.warning("no catalog details for %s; storing the event as sent", track["video_id"])
        ctx_pid = playlist_id if isinstance(playlist_id, str) and playlist_id.strip() else track.get("playlist_id")
        if not isinstance(ctx_pid, str) or not ctx_pid.strip():
            ctx_pid = None
        taste_excluded = self.store.is_taste_excluded(track["video_id"], ctx_pid)
        ends = event in ("finish", "skip")
        via = (
            None
            if taste_excluded
            else (self.runtime.feeds.why(self.account, track["video_id"], ends) if ends or event == "play" else None)
        )
        self.store.add_event(track, event, ts=at, via=via, taste_excluded=taste_excluded)
        # Teach the owner's anonymous YouTube Music visitor, never with a song the owner hides from agents or excludes from taste.
        # Without the fields active privacy rules need, a play is not reported (fails closed).
        if not taste_excluded and event == "play" and agent_filter is not None and self.store.visitor_reporting():
            check_artists = credit_names if credit_names is not None else track.get("artists")
            check_ids = credit_ids
            if check_ids is None and track.get("artist_id") and isinstance(check_artists, list) and len(check_artists) == 1:
                check_ids = [track["artist_id"]]
            if not agent_filter.is_private_meta(
                track.get("video_id"),
                check_artists,
                artist_ids=check_ids,
                album=track.get("album"),
                album_id=track.get("album_id"),
            ):
                if self.runtime is _DEFAULT_RUNTIME:
                    report_play(track["video_id"])
                else:
                    self.runtime.report_play(track["video_id"])
        if not taste_excluded and event in _TUNING_EVENTS:
            self._spare_soon()
        return track

    def _tuning_count(self) -> int:
        return self.store.count_events(_TUNING_EVENTS)

    def prefetch(self, video_ids) -> int:
        self._owner_only("prefetch")
        if not isinstance(video_ids, list):
            raise BadRequest("video_ids must be a list")
        return self._prefetch_ids(video_ids)

    def permissions(self) -> dict:
        return dict(self.perms)  # agents may read their own permissions, so they don't fail blindly

    def may(self) -> dict[str, bool]:
        """What the caller may do here, for its app to hide the rest. An agent acts for the owner, within the agent
        permissions, and has no imports, jams or sharing."""
        if self.scope != "owner":
            return {**dict.fromkeys(MAY, False), "download": bool(self.perms.get("download"))}
        return self.store.may(self.account)

    def set_permissions(self, changes: dict) -> dict:
        self._owner_only("agent permissions")
        if not self.admin:
            raise PermissionError("only the owner account changes agent permissions")
        if not isinstance(changes, dict):
            raise BadRequest("permissions must be an object")
        self.perms = self.store.set_permissions(changes)
        return dict(self.perms)

    def private_check(self, video_id: str) -> bool:
        """A publisher gets neither owner visibility nor the agent's download exemptions."""
        self._owner_only("privacy check")
        check_video_id(video_id)
        if video_id in self.filter.songs:
            return True
        try:
            row = self.ytm.song_row(video_id)
            track = _track(row).to_dict()
            # A slow lookup must not ignore a privacy change made while it was in flight.
            rules = Filter("agent", self.store.rules())
            credits = row.get("artists") or []
            return rules.is_private_meta(
                video_id,
                [a.get("name", "") if isinstance(a, dict) else "" for a in credits],
                artist_ids=[a.get("id") if isinstance(a, dict) else None for a in credits],
                album=track["album"],
                album_id=track["album_id"],
            )
        except Exception as e:
            if not (isinstance(e, (LookupError, TypeError, AttributeError, ValueError, OSError,
                                   requests.RequestException))
                    or type(e).__module__.startswith("ytmusicapi")):
                raise
            return True

    def privacy_settings(self) -> dict:
        self._owner_only("privacy settings")
        self._admin_only("privacy settings")
        return {
            "visitor_reporting": self.store.visitor_reporting(),
            "has_visitor_id": (config.data_dir() / "visitor_id").exists(),
        }

    def set_visitor_reporting(self, enabled: bool) -> dict:
        self._owner_only("privacy settings")
        self._admin_only("privacy settings")
        if enabled and self.store.encrypted:
            raise Conflict("Your listening history is encrypted, so YouTube is not told what you play")
        self.store.set_visitor_reporting(enabled)
        if not enabled:
            self.runtime.drain_visitor_queue()
        self.runtime.feeds.forget(self.account)
        return self.privacy_settings()

    def reset_visitor_id(self) -> dict:
        self._owner_only("privacy settings")
        self._admin_only("privacy settings")
        self.runtime.reset_visitor(wipe_file=True)
        self.runtime.feeds.forget(self.account)
        return self.privacy_settings()

    def export_data(self) -> dict:
        self._listener_only("data export")
        return self.store.export_account(include_private_rules=self.admin)

    def reset_taste(self) -> dict:
        self._listener_only("taste reset")
        removed = self.store.reset_taste()
        self.store.clear_outside_cache()
        out_src = self.runtime.shared_outside()
        if hasattr(out_src, "clear_cache"):
            out_src.clear_cache()
        visitor_reset = False
        if self.admin:
            self.runtime.reset_visitor(wipe_file=True)
            visitor_reset = True
        self.runtime.feeds.forget(self.account)
        return {"removed": removed, "visitor_reset": visitor_reset}

    def proxy_status(self) -> dict:
        self._owner_only("proxy settings")
        self._admin_only("proxy settings")
        return {**config.proxy_info(), "locked": config.locked("TAPEDECK_PROXY")}

    def set_proxy(self, url: str | None) -> dict:
        self._owner_only("proxy settings")
        self._admin_only("proxy settings")
        config.resolve_masked_proxy(url, config.proxy())  # an address that is no good is refused first
        if config.locked("TAPEDECK_PROXY"):  # the environment wins at every start. A 400: the apps show its words
            raise BadRequest("The proxy is set by TAPEDECK_PROXY where this server is started. Change it there")
        info = config.apply_proxy(url)
        self.runtime.reset_network()
        return info

    def test_proxy(self, url: str | None) -> dict:
        self._owner_only("proxy settings")
        self._admin_only("proxy settings")
        resolved = config.resolve_masked_proxy(url, config.proxy())
        ok_, detail = stream.test_proxy_connection(resolved)
        return {"ok": ok_, "detail": detail, "url": config.mask_proxy_url(resolved)}

    def rules(self) -> list[dict]:
        self._owner_only("privacy rules")
        self._admin_only("privacy rules")  # they hide things from agents, who only ever see the owner account
        return self.store.plain_rules()

    def add_rule(self, kind: str, key: str, ref: str | None = None, label: str | None = None) -> dict:
        self._owner_only("privacy rules")
        self._admin_only("privacy rules")  # they hide things from agents, who only ever see the owner account
        rule = self.store.add_rule(kind, key, ref, label)
        if kind == "album":
            self._learn_songs(rule)
        return rule

    def _learn_songs(self, rule: dict) -> None:
        """Keep which songs are on a hidden album: one that came from Search doesn't say what album it is on."""
        try:
            if found := self._spotify_album(rule["key"]):
                wanted = found[1]
                songs = [t["video_id"] for t in self._resolve_tracks_parallel(wanted, limit=len(wanted))]
                if not all(self.store.xmatch_get(match_key(t.to_dict()))[0] for t in wanted):  # only answers are kept there
                    songs.append(MORE_SONGS)
            else:
                songs = [t["video_id"] for t in self.album(rule["key"])["tracks"]]
        except Exception as e:  # noqa: BLE001 - the rule holds for songs that name their album; learn_hidden_albums asks again
            logger.warning("couldn't look up the songs on a hidden album: %s", type(e).__name__)
            return
        self.store.add_rule_songs(rule["id"], songs)

    def remove_rule(self, rule_id: int) -> bool:
        self._owner_only("privacy rules")
        self._admin_only("privacy rules")  # they hide things from agents, who only ever see the owner account
        return self.store.remove_rule(rule_id)

    def _agent_sees_job(self, j: dict) -> bool:
        if j.get("actor") == "agent":
            return True  # it started it, it knows what's in it; hiding it would reveal a rule
        if j.get("status") != "done" or not j.get("done"):
            return False  # labels of owner jobs with no files yet could name a private song or album
        rows = self.log.job_rows(j["id"])
        return bool(rows) and not (self.rules_list and self.filter.hides_download(j, rows))

    def jobs(self, n: int = 20) -> list[dict]:
        self._allowed("jobs", "download activity")
        n = clamp(n, 1, 200, 20)
        if self.scope == "owner":
            if not self.admin:  # the library is shared, but who asked for what is each person's own
                return [j for j in self.log.jobs(None) if j.get("actor") == self.account][:n]
            return self.log.jobs(n)
        out = []
        for j in self.log.jobs(None):
            if self._agent_sees_job(j):
                # `added` beside `done` would tell it which songs the owner had already
                out.append({k: v for k, v in j.items() if k not in ("error", "added")})
                if len(out) >= n:
                    break
        return out

    def enqueue(self, items, label: str | None = None) -> dict:
        self._allowed("download", "downloads")
        if not isinstance(items, list) or not items or not all(isinstance(i, dict) for i in items):
            raise ValueError("items must be a non-empty list of objects")
        if label is not None and not isinstance(label, str):
            raise ValueError("label must be a string")
        for it in items:
            if it.get("video_id"):
                check_video_id(it["video_id"])
            elif not any(isinstance(it.get(k), str) and it.get(k) for k in ("album_id", "playlist_id", "spotify")):
                raise ValueError(f"don't know how to download {it!r}")
        job = self.log.new_job(label=label or _label(items), actor=self.actor, status="queued")
        if self.scope == "agent":
            self.log.ask(job, [it["video_id"] for it in items if it.get("video_id")])
        _jobs.put((job, items))
        _ensure_worker()
        return self.log.job(job)

    @property
    def actor(self) -> str:
        """Who a download job belongs to: "agent", "owner", or the person's account name."""
        return "agent" if self.scope == "agent" else self.account

    def undo(self, job: int) -> int:
        if self.scope == "owner" and not self.admin:
            j = self.log.job(job)
            if not j or j.get("actor") != self.account:
                raise PermissionError("you can only undo downloads you started")
        if self.scope != "owner":
            mode = self.perms.get("undo", "off")
            j = self.log.job(job)
            if mode == "off" or (mode == "own" and (not j or j.get("actor") != "agent")):
                raise PermissionError("the owner only lets agents undo downloads they started" if mode == "own"
                                      else "the owner has turned off undo for agents")
        return undo_job(job, self.log)

    def stream_source(self, video_id: str) -> tuple[str, str | Path]:
        """('file', path) for songs you own, unless their drive hangs, else ('url', googlevideo url). Agents always get the proxied stream,
        so the response never reveals whether (or when) a song was downloaded."""
        check_video_id(video_id)
        if self.scope == "owner" and music_drive_answers() and (p := self.log.have(video_id)):
            return "file", p
        if self.runtime is _DEFAULT_RUNTIME:
            return "url", resolve_stream(video_id)
        return "url", self.runtime.streams.resolve(video_id)

    def _sources(self, downloads: int, library_ok: bool) -> list[dict]:
        """Everything the feed is built from and whether it answers (health.py), for the owner."""
        st = self.store
        return [*self.runtime.source_health(),
                local_source("history", st.count_events(("play",))), local_source("likes", len(st.liked())),
                local_source("library", downloads, None if library_ok or not downloads
                             else "the music folder is not there"), local_source("taste-picks", len(st.picks())),
                local_source("spotify-history", st.outside_stats("spotify")["plays"])]

    def status(self) -> dict:
        import yt_dlp

        from . import __version__
        base = self.runtime.feeds.get(self.key)
        health = self.runtime.streams.health_snapshot()
        s = {"version": __version__, "yt_dlp": yt_dlp.version.__version__, "scope": self.scope,
             "queue": _jobs.qsize(), "navidrome": navidrome.configured(),
             "youtube": {k: health[k] for k in ("youtube", "at", "detail")},
             "feed_age": int(time.time() - base["generated"]) if base else None,
             "account": self.account,
             "permissions": self.perms}
        if self.scope == "owner":
            folder = music_folder()
            s.update(downloads=len(self._library_rows()) if self._owners_rules else self.log.count(), private_rules=len(self.rules_list),
                     events=self.store.count_events(),
                     library=folder["library"], vpn_switch_requested=health["switch_requested"])
            if self.admin:
                pinfo = config.proxy_info()
                s["proxy_configured"] = pinfo["configured"]
                s["proxy_url"] = pinfo["url"]
                s["sources"] = self._sources(s["downloads"], folder["library_ok"])
        else:
            s["downloads"] = len(self._library_rows()) if self.perms.get("library") else None
        return s


def _named_after_its_song(shelf: dict) -> bool:
    """"Because you played X", "Like X, which you play around now": without X the row makes no sense."""
    return bool(shelf.get("seed")) and (shelf["id"] == "moment" or shelf["id"].startswith("because-"))


def _label(items: list[dict]) -> str:
    it = items[0]
    more = f" (+{len(items) - 1})" if len(items) > 1 else ""
    if isinstance(it.get("title"), str) and it["title"]:
        return f"{it['title']} — {it.get('artist') or ''}".strip(" —") + more
    for k, name in (("album_id", "album"), ("playlist_id", "playlist"), ("spotify", "Spotify link"), ("video_id", "song")):
        if it.get(k):
            return f"{name} {it[k]}" + more
    return "download"
