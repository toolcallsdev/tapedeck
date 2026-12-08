"""Match a whole imported library (exports.py) to YouTube Music in the background.

The work list lives in the database (Store.start_import), so a server restart picks up at the first song not yet
settled. Songs go through the same paced YouTube Music client and one-week match cache as a pasted link. A lookup
that fails (network, rate limit) leaves the song pending and is retried after a pause; only a real "YouTube Music
has no such song" counts as a miss.
"""
import logging
import threading
import time
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor

from .models import Track
from .privacy import key

logger = logging.getLogger(__name__)

BATCH = 12          # items matched, then written in one transaction
WORKERS = 6         # lookups in flight; the shared YTM client still paces every request
BACKOFF = (15, 30, 60, 120, 300)
GIVE_UP_AFTER = 20  # failed batches in a row (about 1.5 hours) before the import is marked failed


def _video(ytm, store, want: dict) -> dict | None:
    """A Takeout row is only a video id: fetch its title and artist once (cached a week, misses too)."""
    k = f"vid:{want['video_id']}"
    known, hit = store.xmatch_get(k)
    if known:
        return hit
    try:
        t = ytm.song(want["video_id"])
    except LookupError as e:  # deleted or private video; ytm.song wraps network errors too, and those must retry
        if e.__cause__ is not None and _network(e.__cause__):
            raise
        t = None
    hit = t.to_dict() if t and t.title else None
    store.xmatch_put(k, hit)
    return hit


def _artist(ytm, store, want: dict) -> dict | None:
    """An artist you followed -> {name, artist_id} on YouTube Music. By channel id when the export has one
    (Takeout subscriptions), else an artist search whose top result must have the same name."""
    cid = want.get("artist_id")
    k = f"channel:{cid}" if cid else f"artist:{key(want['name'])}"
    known, hit = store.xmatch_get(k)
    if known:
        return hit
    hit = None
    if cid:
        try:
            page = ytm.artist(cid) or {}
        except Exception as e:  # ytmusicapi raises on a channel that isn't an artist; a network error must retry
            if _network(e):
                raise
            page = {}
        if page.get("name") and (page.get("songs") or page.get("radioId")):
            hit = {"name": page["name"], "artist_id": cid}
    else:
        for a in ytm.search_artists(want["name"], limit=5):
            if key(a.title) == key(want["name"]):
                hit = {"name": a.title, "artist_id": a.artist_id}
                break
    store.xmatch_put(k, hit)
    return hit


def _network(e: Exception) -> bool:
    import requests
    return isinstance(e, (requests.RequestException, OSError, TimeoutError))


def run(iid: int, account: str, ytm, open_store: Callable, match_song: Callable,
        stop: threading.Event | None = None, sleep=time.sleep) -> str:
    """Settle every pending item of import `iid`, then close it. Returns the final state."""
    store = open_store(account)
    local = threading.local()

    def thread_store():
        if not hasattr(local, "store"):
            local.store = open_store(account)
        return local.store

    def resolve(item: dict):
        want = item["want"]
        try:
            if item["what"] == "artist":
                return True, _artist(ytm, thread_store(), want)
            if want.get("video_id") and not want.get("title"):
                return True, _video(ytm, thread_store(), want)
            if want.get("video_id"):  # already a YouTube Music song
                return True, Track.from_dict(want).to_dict()
            return True, match_song(ytm, thread_store(), want)
        except Exception:
            logger.warning("lookup for import %s item %s failed; will retry", iid, item["seq"], exc_info=True)
            return False, None

    fails = 0
    try:
        with ThreadPoolExecutor(max_workers=WORKERS, thread_name_prefix=f"bulk-{iid}") as ex:
            while not (stop and stop.is_set()):
                items = store.pending_items(iid, BATCH)
                if not items:
                    break
                results = list(ex.map(resolve, items))
                settled = [(item, hit) for item, (ok, hit) in zip(items, results, strict=True) if ok]
                if settled:
                    store.settle_items(iid, settled)
                if len(settled) < len(items):
                    fails = 0 if settled else fails + 1
                    if fails >= GIVE_UP_AFTER:
                        store.finish_import(iid, "failed", "YouTube Music stopped answering. Import again to finish.")
                        return "failed"
                    sleep(BACKOFF[min(fails, len(BACKOFF) - 1)])
                else:
                    fails = 0
        if stop and stop.is_set():
            return "matching"  # resumes on the next start
        store.finish_import(iid)
        return "done"
    except Exception as e:
        logger.exception("import %s failed", iid)
        store.finish_import(iid, "failed", f"Import stopped: {type(e).__name__}. Import again to finish.")
        return "failed"
