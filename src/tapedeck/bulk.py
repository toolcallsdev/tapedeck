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
GIVE_UP_AFTER = 20  # batches in a row that settle nothing (about 1.5 hours of pauses) before the import fails
ITEM_TRIES = 5      # a song whose lookup keeps breaking (not an outage) is settled as a miss after this many tries
OUTAGE_TRIES = 10   # a song stuck on outage errors while other lookups work is set aside "unchecked" after this many


class NotThere(Exception):
    """YouTube Music answered: this video or channel doesn't exist (any more). A miss, but not cached, so a later
    import asks again."""


def _transient(e: BaseException | None) -> bool:
    """A failure that says nothing about the song: no connection, a timeout, a rate limit or server error (429, 5xx),
    or an HTML error page where JSON was expected (ytmusicapi parses the body before it checks the status, so those
    arrive as JSONDecodeError). ytmusicapi raises YTMusicServerError for every status from 400; 400 and 404 mean the
    thing isn't there."""
    import json

    import requests
    from ytmusicapi.exceptions import YTMusicServerError
    if e is None:
        return False
    if isinstance(e, YTMusicServerError):
        return not any(f"HTTP {code}" in str(e) for code in (400, 404))
    if isinstance(e, (requests.RequestException, OSError, TimeoutError, json.JSONDecodeError)):
        return True
    return _transient(e.__cause__) if isinstance(e, LookupError) else False


def _video(ytm, store, want: dict) -> dict | None:
    """A Takeout row is only a video id: fetch its title and artist once (cached a week)."""
    k = f"vid:{want['video_id']}"
    known, hit = store.xmatch_get(k)
    if known:
        return hit
    try:
        t = ytm.song(want["video_id"])
    except LookupError as e:  # ytm.song wraps every failure; only a real "no such video" is a miss
        if _transient(e):
            raise
        raise NotThere(want["video_id"]) from e
    hit = t.to_dict() if t and t.title else None
    store.xmatch_put(k, hit)  # an answer YouTube Music gave, so it can be cached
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
    return hit


def run(iid: int, account: str, ytm, open_store: Callable, match_song: Callable,
        stop: threading.Event | None = None, sleep=time.sleep, cached: Callable | None = None) -> str:
    """Settle every pending item of import `iid`, then close it. Returns the final state. `cached(store, want)` says
    whether match_song would answer from its cache (such an answer proves nothing about YouTube Music right now)."""
    local = threading.local()

    def thread_store():
        if not hasattr(local, "store"):
            local.store = open_store(account)
        return local.store

    def resolve(item: dict) -> tuple[str, dict | None, bool]:
        """(kind, hit, fresh): kind "ok" | "outage" | "broken"; fresh means YouTube Music itself just answered."""
        want = item["want"]
        try:
            if item["what"] == "artist":
                k = f"channel:{want['artist_id']}" if want.get("artist_id") else f"artist:{key(want['name'])}"
                fresh = not thread_store().xmatch_get(k)[0]
                return "ok", _artist(ytm, thread_store(), want), fresh
            if want.get("video_id") and not want.get("title"):
                fresh = not thread_store().xmatch_get(f"vid:{want['video_id']}")[0]
                return "ok", _video(ytm, thread_store(), want), fresh
            if want.get("video_id"):  # already a YouTube Music song
                return "ok", Track.from_dict(want).to_dict(), False
            fresh = not (cached and cached(thread_store(), want))
            return "ok", match_song(ytm, thread_store(), want), fresh
        except NotThere:
            return "ok", None, True
        except Exception as e:
            kind = "outage" if _transient(e) else "broken"
            logger.warning("lookup for import %s item %s failed (%s); will retry", iid, item["seq"], kind, exc_info=True)
            return kind, None, False

    fresh_ok = 0                # lookups YouTube Music really answered, this run: proof it works right now
    stalled = 0                 # batches in a row that settled nothing
    streak = 0                  # batches in a row that paused, for the pause length
    tries: dict[int, int] = {}  # "broken" tries per item, counted only while other lookups keep working
    since: dict[int, int] = {}  # fresh_ok when the item first broke
    try:
        store = open_store(account)
        with ThreadPoolExecutor(max_workers=WORKERS, thread_name_prefix=f"bulk-{iid}") as ex:
            while not (stop and stop.is_set()):
                items = store.pending_items(iid, BATCH)
                if not items:
                    break
                results = list(ex.map(resolve, items))
                broken = [item for item, (kind, _, _) in zip(items, results, strict=True) if kind == "broken"]
                outage = [item for item, (kind, _, _) in zip(items, results, strict=True) if kind == "outage"]
                for item in broken + outage:  # marked before this batch's answers count, which may be the proof
                    since.setdefault(item["seq"], fresh_ok)
                fresh_ok += sum(1 for kind, _, fresh in results if kind == "ok" and fresh)
                settled = [(item, hit) for item, (kind, hit, _) in zip(items, results, strict=True) if kind == "ok"]
                # A song that keeps breaking while YouTube Music answers other lookups is the problem itself. When
                # every lookup breaks, it's YouTube Music (or Tapedeck) and no song is blamed.
                stubborn = [item for item in broken if fresh_ok > since[item["seq"]]]
                for item in stubborn:
                    tries[item["seq"]] = tries.get(item["seq"], 0) + 1
                    if tries[item["seq"]] >= ITEM_TRIES:
                        settled.append((item, None))
                # Outage errors on one song while YouTube Music answers others (one video that always gives a 5xx):
                # after OUTAGE_TRIES it is set aside as "unchecked", never a miss and never cached, so importing
                # again retries it, and one song can't keep the whole import waiting or fail it.
                stuck = [item for item in outage if fresh_ok > since[item["seq"]]]
                for item in stuck:
                    tries[item["seq"]] = tries.get(item["seq"], 0) + 1
                    if tries[item["seq"]] >= OUTAGE_TRIES:
                        settled.append(({**item, "unchecked": True}, None))
                stubborn += stuck
                if settled:
                    store.settle_items(iid, settled)
                failed = sum(1 for kind, _, _ in results if kind != "ok") - len(stubborn)
                stalled = 0 if settled or stubborn else stalled + 1
                if stalled >= GIVE_UP_AFTER:
                    why = ("YouTube Music stopped answering." if any(kind == "outage" for kind, _, _ in results)
                           else "Tapedeck couldn't read YouTube Music's answers.")
                    store.finish_import(iid, "failed", f"{why} Import again to finish.")
                    return "failed"
                # Pause when most of a batch failed (an outage or a rate limit), not for one stubborn song.
                if failed and (not settled or failed * 3 >= len(items)):
                    streak += 1
                    sleep(BACKOFF[min(streak - 1, len(BACKOFF) - 1)])
                else:
                    streak = 0
        if stop and stop.is_set():
            return "matching"  # resumes on the next start
        store.finish_import(iid)
        return "done"
    except Exception as e:
        logger.exception("import %s failed", iid)
        try:
            open_store(account).finish_import(iid, "failed", f"Import stopped: {type(e).__name__}. Import again to finish.")
        except Exception:  # the database itself is the problem; the next start resumes the import
            logger.exception("couldn't mark import %s failed", iid)
        return "failed"
