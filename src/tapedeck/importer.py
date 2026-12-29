"""Turn a YouTube Music, Spotify or Apple Music link into a Tapedeck playlist.

YouTube Music songs go in as they are. Spotify and Apple songs are matched to YouTube Music audio tracks (the same
one-week cache autoplay uses), several at a time, and appended in source order in small batches, so a long playlist
fills in while the user watches instead of after a minute of nothing.
"""
import json
import logging
import re
import threading
import time
from collections import Counter
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor

import requests

from . import apple, spotify
from .bulk import _transient
from .models import Track, Unreachable

logger = logging.getLogger(__name__)

# As people paste it: without https://, as a youtu.be share link, or the address bar's browse/VL… page of a playlist.
# Without https:// it has to stand by itself, not somewhere in another site's address.
YT_LIST = re.compile(r"(?:https?://|" + apple.ALONE + r")(?:(?:(?:music|www|m)\.)?youtube\.com/(?:(?:playlist|watch)\?[^\s?#]*?(?<=[?&])list=|browse/VL)"
                     r"|youtu\.be/[\w-]+\?[^\s?#]*?(?<=[?&])list=)([\w-]{2,64})", re.IGNORECASE)
IMPORT_LIMIT = 1000  # songs per import, from any source
YT_IMPORT_LIMIT = IMPORT_LIMIT
BATCH = 10
WORKERS = 6
TRY_AGAIN = (5, 15, 45)  # seconds to wait before songs that got no answer are asked for again
NO_ANSWER = object()     # an outage: says nothing about whether YouTube Music has the song
BROKEN = object()        # the lookup failed in another way, such as an answer that can't be read


def classify(link: str) -> tuple[str, str] | None:
    """("youtube", list id) | ("spotify", link) | ("apple", link) | None."""
    link = link.strip()
    if m := YT_LIST.search(link):
        return "youtube", m.group(1)
    if spotify.parse_link(link) and "spotify" in link:
        return "spotify", link
    if apple.parse_link(link):
        return "apple", link
    return None


YT_NOT_SHARED = ("YouTube Music won't show this playlist: it's private or it doesn't exist. In YouTube Music, open "
                 "the playlist, select the pencil (Edit), set its privacy to Public or Unlisted, select Save, and paste "
                 "the link again.")
YT_LIKED = ("Your Liked Music is private to your account, so a link to it can't be read. In YouTube Music, add the "
            "songs to a playlist, set it to Public or Unlisted, and paste that playlist's link.")
FROM_EXPORT = "This playlist came from a library export. Import the export again to finish it."
SPOTIFY_LIKED = ("Liked Songs can't be read from a link. In Spotify, select Create then Playlist, add your liked songs "
                 "to it, and paste that playlist's link.")


DEFAULT_NAMES = {"youtube": "YouTube Music playlist", "spotify": "Spotify playlist", "apple": "Apple Music playlist"}
DOWN = {
    "youtube": "YouTube Music didn't answer. Try again in a moment.",
    "spotify": spotify.DOWN,
    "apple": "Apple Music didn't answer. Try again in a moment.",
}
_YT_MISSING_HTTP = re.compile(r"\bHTTP\s+(?:400|403|404)\b")
_YT_OUTAGE_HTTP = re.compile(r"\b(?:HTTP\s+)?(?:429|5\d\d)\b")


def _is_yt_outage(e: Exception) -> bool:
    status = getattr(e, "status_code", None)
    if isinstance(status, int):
        return status == 429 or status >= 500
    msg = str(e)
    if _YT_MISSING_HTTP.search(msg):
        return False
    return bool(_YT_OUTAGE_HTTP.search(msg))


def _name(raw, source: str) -> str:
    """The source's own name, trimmed; a blank or odd one (not text) gets the service's default."""
    return raw.strip()[:120] if isinstance(raw, str) and raw.strip() else DEFAULT_NAMES[source]


def read_link(link: str, ytm) -> tuple[str, str, list[Track], bool]:
    """(source, name, tracks, truncated). YouTube tracks are ready to play; the others still need matching.
    At most IMPORT_LIMIT songs come back; `truncated` says the source had more."""
    if re.search(r"open\.spotify\.com/(?:intl-[\w-]+/)?collection/tracks", link):
        raise ValueError(SPOTIFY_LIKED)
    if link.startswith("export:"):  # Store.start_import's mark, which the apps' Retry sends back as a link
        raise ValueError(FROM_EXPORT)
    kind = classify(link)
    if not kind:
        raise ValueError("Paste a YouTube Music, Spotify or Apple Music playlist link")
    source, ref = kind
    if source == "youtube":
        if ref.upper() == "LM":
            raise ValueError(YT_LIKED)
        from ytmusicapi.exceptions import (
            YTMusicError,  # here, not at import: the server loads ytmusicapi lazily
            YTMusicServerError,
        )
        try:
            meta, tracks = ytm.playlist_tracks(ref, limit=IMPORT_LIMIT)
        except (requests.RequestException, TimeoutError, json.JSONDecodeError) as e:
            raise Unreachable(DOWN["youtube"]) from e
        except YTMusicServerError as e:
            if _is_yt_outage(e):
                raise Unreachable(DOWN["youtube"]) from e
            raise ValueError(YT_NOT_SHARED) from e
        except (KeyError, IndexError, TypeError, YTMusicError) as e:
            # ytmusicapi can't find the page's contents, or YouTube Music refused the request: it shows nothing for a
            # private or missing list.
            raise ValueError(YT_NOT_SHARED) from e
        count = meta.get("trackCount")
        truncated = len(tracks) > IMPORT_LIMIT or (isinstance(count, int) and count > IMPORT_LIMIT)
        return source, _name(meta.get("title"), source), tracks[:IMPORT_LIMIT], truncated
    try:
        if source == "spotify":
            name, tracks, truncated = spotify.fetch(ref)
        else:
            name, tracks = apple.fetch(ref)
            truncated = False
    except requests.RequestException as e:
        raise Unreachable(DOWN[source]) from e
    truncated = truncated or len(tracks) > IMPORT_LIMIT
    return source, _name(name, source), tracks[:IMPORT_LIMIT], truncated


def _label(t: Track) -> str:
    return f"{t.title} — {t.artist}" if t.artist else t.title


def fill(open_store: Callable, ytm, pid: str, wanted: list[Track], resolve=None) -> list[str]:
    """Match `wanted` (in order) and append the hits to playlist `pid`. Returns the songs that had no match.
    `open_store` makes a fresh Store; this thread and each matching thread open one, and all are closed at the end.
    `resolve(ytm, store, track_dict)` defaults to the cached matcher. A song that fails to match counts as missed and
    the import goes on. When YouTube Music stops answering, or no answer can be read, the playlist ends as "failed"
    with what was found up to there, and a song whose lookup failed is not called missing. A song the playlist held before
    (Retry of a stopped import) is not added again.
    If the playlist is deleted meanwhile, the import stops."""
    if resolve is None:
        def resolve(y, _store, t):
            hit = y.match(Track.from_dict(t))
            return hit.to_dict() if hit else None
    local = threading.local()
    opened: list = []
    opened_lock = threading.Lock()

    def thread_store():
        if getattr(local, "store", None) is None:
            local.store = open_store()
            with opened_lock:
                opened.append(local.store)
        return local.store

    def match(t: Track):
        if t.video_id:
            return t.to_dict()
        try:
            return resolve(ytm, thread_store(), t.to_dict())
        except Exception as e:  # one song's failure (a network blip, a locked database) must not end the import
            logger.exception("couldn't match %r for playlist %s", t.title, pid)
            return NO_ANSWER if _transient(e) else BROKEN

    def not_held(found: list[dict]) -> list[dict]:
        """`found` without what is there already, counted: a song the source has twice still comes in twice."""
        out = []
        for t in found:
            if held[t["video_id"]] > 0:
                held[t["video_id"]] -= 1
            else:
                out.append(t)
        return out

    store = None
    fallback = None
    missed: list[str] = []
    unsure: list[str] = []  # those of `missed` whose lookup failed
    try:
        store = open_store()
        held = Counter(i["track"]["video_id"] for i in store.playlist_items(pid))
        if all(t.video_id for t in wanted):
            if not store.playlist_meta(pid):
                logger.info("playlist %s was deleted during its import; stopping", pid)
                return missed
            if wanted:
                found = [{**t.to_dict(), "kind": "song"} for t in wanted]
                try:
                    store.add_playlist_items(pid, not_held(found))
                except LookupError:
                    logger.info("playlist %s was deleted during its import; stopping", pid)
                    return missed
            store.set_playlist_state(pid, "ready", missed)
            return missed
        with ThreadPoolExecutor(max_workers=WORKERS, thread_name_prefix="import") as ex:
            for i in range(0, len(wanted), BATCH):
                if not store.playlist_meta(pid):
                    logger.info("playlist %s was deleted during its import; stopping", pid)
                    return missed
                chunk = wanted[i:i + BATCH]
                hits = list(ex.map(match, chunk))
                for wait in TRY_AGAIN:
                    if NO_ANSWER not in hits:
                        break
                    time.sleep(wait)
                    hits = list(ex.map(lambda t, hit: match(t) if hit is NO_ANSWER else hit, chunk, hits))
                # One song that fails beside others that don't is that song's trouble, also when it is the last one and
                # has a batch to itself. Two without an answer, or a batch where every lookup failed, is not.
                down = hits.count(NO_ANSWER) > 1 or (
                    all(hit in (NO_ANSWER, BROKEN) for hit in hits) and not (i and hits == [BROKEN]))
                if down:  # Retry adds the rest at the end: what was found behind the first song without an answer waits for it too
                    first = next(n for n, hit in enumerate(hits) if hit in (NO_ANSWER, BROKEN))
                    chunk, hits = chunk[:first], hits[:first]
                found = []
                for want, hit in zip(chunk, hits, strict=True):
                    if isinstance(hit, dict) and hit.get("video_id"):
                        found.append({**hit, "kind": "song"})
                        continue
                    missed.append(_label(want))
                    if hit in (NO_ANSWER, BROKEN):
                        unsure.append(_label(want))
                if found:
                    try:
                        store.add_playlist_items(pid, not_held(found))
                    except LookupError:  # deleted between the check above and this insert
                        logger.info("playlist %s was deleted during its import; stopping", pid)
                        return missed
                if down:
                    missed = [label for label in missed if label not in unsure]
                    raise Unreachable(DOWN["youtube"])
        store.set_playlist_state(pid, "ready", missed)
    except Exception:  # runs on a background thread: log it and show "failed" on the playlist instead of raising
        logger.exception("importing into playlist %s failed", pid)
        try:
            target = store
            if target is None:
                fallback = open_store()
                target = fallback
            target.set_playlist_state(pid, "failed", missed)
        except Exception:  # the database itself is unusable; the startup sweep marks it failed on the next start
            logger.exception("couldn't mark playlist %s failed", pid)
    finally:
        for s in [store, fallback, *opened]:
            if s is not None:
                try:
                    s.close()
                except Exception:
                    logger.exception("couldn't close store for playlist %s", pid)
    return missed
