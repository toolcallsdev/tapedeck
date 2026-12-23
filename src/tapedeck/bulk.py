"""Match a whole imported library (exports.py) to YouTube Music in the background.

The work list lives in the database (Store.start_import), so a server restart picks up at the first song not yet
settled. Songs go through the same paced YouTube Music client and one-week match cache as a pasted link. A lookup
that fails (network, rate limit) leaves the song pending and is retried after a pause; only a real "YouTube Music
has no such song" counts as a miss.
"""
import logging
import sqlite3
import threading
import time
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor

from .match import song_key
from .models import Track
from .privacy import key

logger = logging.getLogger(__name__)

BATCH = 12          # items matched, then written in one transaction
WORKERS = 6         # lookups in flight; the shared YTM client still paces every request
BACKOFF = (15, 30, 60, 120, 300)
GIVE_UP_AFTER = 20  # batches in a row that settle nothing (about 1.5 hours of pauses) before the import fails
ITEM_TRIES = 5      # a song whose lookup keeps breaking (not an outage) is settled as a miss after this many tries
OUTAGE_TRIES = 10   # a song stuck on outage errors while other lookups work is set aside "unchecked" after this many


class NotThere(Exception):
    """YouTube Music answered: this video or channel doesn't exist (any more). A miss, but not cached, so a later
    import asks again."""


def _transient(e: BaseException | None) -> bool:
    """A failure that says nothing about the song: no connection, a timeout, a rate limit or server error (429, 5xx),
    or a web page where JSON was expected (sent as a refusal it arrives as requests.HTTPError, see ytm.py; sent with a
    200, as JSONDecodeError). ytmusicapi raises YTMusicServerError for every status from 400; 400 and 404 mean the
    thing isn't there."""
    import json

    import requests
    from ytmusicapi.exceptions import YTMusicServerError
    if e is None:
        return False
    if isinstance(e, YTMusicServerError):
        return not any(f"HTTP {code}" in str(e) for code in (400, 404))
    if isinstance(e, (requests.RequestException, OSError, TimeoutError, json.JSONDecodeError, sqlite3.OperationalError)):
        return True
    return _transient(e.__cause__) if isinstance(e, LookupError) else False


def _video_lookup(ytm, store, want: dict) -> tuple[dict | None, bool]:
    """A Takeout row is a video id, at most with a title, artists and album: fetch the song once (cached a week).
    Returns (hit, fresh)."""
    k = f"vid:{want['video_id']}"
    known, hit = store.xmatch_get(k)
    if known:
        return hit, False
    try:
        t = ytm.song(want["video_id"])
    except LookupError as e:  # ytm.song wraps every failure; only a real "no such video" is a miss
        if _transient(e):
            raise
        raise NotThere(want["video_id"]) from e
    hit = t.to_dict() if t and t.title else None
    store.xmatch_put(k, hit)  # an answer YouTube Music gave, so it can be cached
    return hit, True


def _own_row(want: dict) -> dict | None:
    """What the export itself says about a YouTube Music song: Takeout's library file has its title, artists and album."""
    return Track.from_dict(want).to_dict() if want.get("video_id") and want.get("title") else None


def _video(ytm, store, want: dict) -> dict | None:
    return _video_lookup(ytm, store, want)[0]


def _artist_lookup(ytm, store, want: dict) -> tuple[dict | None, bool]:
    """An artist you followed -> ({name, artist_id} | None, fresh) on YouTube Music. By channel id when the export
    has one (Takeout subscriptions), else an artist search whose top result must have the same name."""
    cid = want.get("artist_id")
    k = f"channel:{cid}" if cid else f"artist:{key(want['name'])}"
    known, hit = store.xmatch_get(k)
    if known:
        return hit, False
    hit = None
    if cid:
        try:
            page = ytm.artist(cid) or {}
        except Exception as e:  # ytmusicapi raises on a channel that isn't an artist, and on outages
            if _transient(e):
                raise
            raise NotThere(cid) from e
        if page.get("name") and (page.get("songs") or page.get("radioId")):
            hit = {"name": page["name"], "artist_id": cid}
    else:
        for a in ytm.search_artists(want["name"], limit=5):
            if key(a.title) == key(want["name"]):
                hit = {"name": a.title, "artist_id": a.artist_id}
                break
    store.xmatch_put(k, hit)
    return hit, True


def _artist(ytm, store, want: dict) -> dict | None:
    return _artist_lookup(ytm, store, want)[0]


def _lookup_key(item: dict) -> tuple[str, str]:
    """In-batch deduplication key for an import item."""
    want = item["want"]
    if item["what"] == "artist":
        cid = want.get("artist_id")
        return ("artist", f"channel:{cid}" if cid else f"artist:{key(want['name'])}")
    if want.get("video_id"):
        return ("vid", f"vid:{want['video_id']}")
    sid = want.get("spotify_id")
    return ("song", f"spotify:{sid}") if sid else ("song", f"song:{song_key(want)}")


def run(iid: int, account: str, ytm, open_store: Callable, match_song: Callable,
        stop: threading.Event | None = None, sleep=time.sleep, cached: Callable | None = None,
        match_fresh: Callable | None = None) -> str:
    """Settle every pending item of import `iid`, then close it. Returns the final state. `cached(store, want)` says
    whether match_song would answer from its cache (such an answer proves nothing about YouTube Music right now)."""
    local = threading.local()
    opened: list = []
    opened_lock = threading.Lock()

    def _open():
        st = open_store(account)
        with opened_lock:
            opened.append(st)
        return st

    def thread_store():
        st = getattr(local, "store", None)
        if st is None:
            st = _open()
            local.store = st
        return st

    def _pause(delay: float) -> None:
        if stop is not None:
            if stop.is_set():
                return
            if sleep is time.sleep:
                stop.wait(delay)
                return
        sleep(delay)

    def resolve(item: dict) -> tuple[str, dict | None, bool]:
        """(kind, hit, fresh): kind "ok" | "outage" | "broken"; fresh means YouTube Music itself just answered."""
        want = item["want"]
        try:
            if item["what"] == "artist":
                hit, fresh = _artist_lookup(ytm, thread_store(), want)
                return "ok", hit, fresh
            if want.get("video_id"):
                hit, fresh = _video_lookup(ytm, thread_store(), want)
                if own := _own_row(want):
                    hit = {**own, **{k: v for k, v in (hit or {}).items() if v}}
                return "ok", hit, fresh
            st = thread_store()
            if match_fresh is not None:
                hit, fresh = match_fresh(ytm, st, want)
                return "ok", hit, fresh
            fresh = not (cached and cached(st, want))
            return "ok", match_song(ytm, st, want), fresh
        except NotThere:
            return "ok", _own_row(want), True
        except Exception as e:
            kind = "outage" if _transient(e) else "broken"
            logger.warning("lookup for import %s item %s failed (%s); will retry", iid, item["seq"], kind, exc_info=True)
            return kind, None, False

    fresh_ok = 0                        # lookups YouTube Music really answered, this run: proof it works right now
    stalled = 0                         # batches in a row that settled nothing
    streak = 0                          # batches in a row that paused, for the pause length
    broken_tries: dict[int, int] = {}   # non-transient failures per item
    outage_tries: dict[int, int] = {}   # transient/outage failures per item
    since: dict[int, int] = {}          # fresh_ok when the item first failed
    try:
        store = _open()
        with ThreadPoolExecutor(max_workers=WORKERS, thread_name_prefix=f"bulk-{iid}") as ex:
            while not (stop and stop.is_set()):
                items = store.pending_items(iid, BATCH)
                if not items:
                    break
                leader_idx: dict[tuple[str, str], int] = {}
                work: list[dict] = []
                map_back: list[tuple[int, bool]] = []
                for item in items:
                    dk = _lookup_key(item)
                    if dk in leader_idx:
                        map_back.append((leader_idx[dk], False))
                    else:
                        idx = len(work)
                        leader_idx[dk] = idx
                        work.append(item)
                        map_back.append((idx, True))
                work_results = list(ex.map(resolve, work))
                results = [
                    work_results[idx] if is_leader else (work_results[idx][0], work_results[idx][1], False)
                    for idx, is_leader in map_back
                ]
                broken = [item for item, (kind, _, _) in zip(items, results, strict=True) if kind == "broken"]
                outage = [item for item, (kind, _, _) in zip(items, results, strict=True) if kind == "outage"]
                for item in broken + outage:  # marked before this batch's answers count, which may be the proof
                    since.setdefault(item["seq"], fresh_ok)
                fresh_ok += sum(1 for kind, _, fresh in results if kind == "ok" and fresh)
                settled = [(item, hit) for item, (kind, hit, _) in zip(items, results, strict=True) if kind == "ok"]
                broken_work = sum(1 for kind, _, _ in work_results if kind == "broken")
                outage_work = sum(1 for kind, _, _ in work_results if kind == "outage")
                # A song that keeps breaking while YouTube Music answers other lookups (or in a tail batch after YTM
                # already proved healthy in this run) is the problem itself. When every lookup breaks, no song is blamed.
                tail_broken_ok = fresh_ok > 0 and broken_work < BATCH
                stubborn = [item for item in broken if fresh_ok > since[item["seq"]] or tail_broken_ok]
                for item in stubborn:
                    seq = item["seq"]
                    broken_tries[seq] = broken_tries.get(seq, 0) + 1
                    if broken_tries[seq] >= ITEM_TRIES:
                        settled.append((item, _own_row(item["want"])))
                # Outage errors on one song while YouTube Music answers others (or a lone failing tail item after YTM
                # already answered earlier in this run): after OUTAGE_TRIES it is set aside as "unchecked", never a miss
                # and never cached, so importing again retries it.
                tail_outage_only = fresh_ok > 0 and outage_work == 1 and broken_work == 0
                stuck = [item for item in outage if fresh_ok > since[item["seq"]] or tail_outage_only]
                unproven_tail_outage = False
                for item in stuck:
                    seq = item["seq"]
                    outage_tries[seq] = outage_tries.get(seq, 0) + 1
                    if outage_tries[seq] >= OUTAGE_TRIES:
                        settled.append(({**item, "unchecked": True}, _own_row(item["want"])))
                    elif fresh_ok <= since[seq]:
                        unproven_tail_outage = True
                attributed = stubborn + stuck
                if settled:
                    store.settle_items(iid, settled)
                failed = sum(1 for kind, _, _ in results if kind != "ok") - len(attributed)
                stalled = 0 if settled or attributed else stalled + 1
                if stalled >= GIVE_UP_AFTER:
                    why = ("YouTube Music stopped answering." if any(kind == "outage" for kind, _, _ in results)
                           else "Tapedeck couldn't read YouTube Music's answers.")
                    store.finish_import(iid, "failed", f"{why} Import again to finish.")
                    return "failed"
                # Pause when most of a batch failed (an outage or a rate limit), or on an unproven tail-item outage.
                if (failed and (not settled or failed * 3 >= len(items))) or (unproven_tail_outage and not settled):
                    streak += 1
                    _pause(BACKOFF[min(streak - 1, len(BACKOFF) - 1)])
                else:
                    streak = 0
        if stop and stop.is_set():
            return "matching"  # resumes on the next start
        store.finish_import(iid)
        return "done"
    except Exception as e:
        if stop and stop.is_set():  # Python takes no new work while it exits
            return "matching"
        logger.exception("import %s failed", iid)
        try:
            _open().finish_import(iid, "failed", f"Import stopped: {type(e).__name__}. Import again to finish.")
        except Exception:  # the database itself is the problem; the next start resumes the import
            logger.exception("couldn't mark import %s failed", iid)
        return "failed"
    finally:
        with opened_lock:
            to_close = list(opened)
        for s in to_close:
            try:
                s.close()
            except Exception:
                logger.exception("couldn't close store for import %s", iid)
