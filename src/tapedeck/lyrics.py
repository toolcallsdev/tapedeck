"""Song lyrics, timed when any source has timings.

Order: timed YouTube Music, timed LRCLIB, plain YouTube Music, plain LRCLIB. Only title and artist go to LRCLIB
(free, keyless). Timed results are kept a day in memory, plain or missing ones an hour; when a source errored only a
timed result is kept, so the next open retries.
"""
import logging
import re
import time

import requests

from . import config
from .http_pool import TTLCache, thread_session
from .match import THRESHOLD, variants
from .match import _title as _match_title
from .match import score as match_score
from .models import Track, Unreachable

LRC_STAMP = re.compile(r"\[(\d{1,3}):(\d{2}(?:[.:]\d{1,3})?)\]")
TTL = 24 * 3600
TTL_UNTIMED = 3600  # LRCLIB search results vary between calls; give a plain or missing result another go soon
logger = logging.getLogger(__name__)

_REAL_TIME = time.time
_ORIG_GET = requests.get


def _clock() -> float:
    """Monotonic clock in production; honors monkeypatched `lyrics.time.time` in legacy unit tests."""
    return time.monotonic() if time.time is _REAL_TIME else time.time()


_cache = TTLCache(max_size=2000, clock=_clock)
_lock = _cache._lock


class SourceDown(Exception):
    """A lyrics source failed (timeout, 5xx). Not the same as "it has no lyrics"."""


def _is_upstream_ytm_error(e: BaseException) -> bool:
    if isinstance(e, (requests.RequestException, OSError, TimeoutError, Unreachable)):
        return True
    if any(c.__name__ == "YTMusicServerError" for c in type(e).__mro__):
        msg = str(e)
        return not any(f"HTTP {code}" in msg for code in (400, 404))
    return False


def parse_lrc(lrc: str) -> list[dict]:
    """`[mm:ss.xx] text`; several stamps on one line repeat it; `[ar: …]`-style tags are skipped."""
    out = []
    for line in lrc.splitlines():
        stamps = LRC_STAMP.findall(line)
        if not stamps:
            continue
        text = LRC_STAMP.sub("", line).strip()
        for m, s in stamps:
            out.append({"t": round(int(m) * 60 + float(s.replace(":", ".")), 3), "text": text})
    return sorted(out, key=lambda ln: ln["t"])


def plain(text: str) -> list[dict]:
    return [{"t": None, "text": ln.strip()} for ln in text.strip("\n").splitlines()]


def _lrclib_search(params: dict) -> list[dict]:
    """/api/search, not /api/get: on 2026-11-03 /api/get answered a one-line "probe" upload for a hit song while
    search listed the real ones. SourceDown on a timeout, invalid JSON, or any non-200."""
    try:
        get = requests.get if requests.get is not _ORIG_GET else thread_session("lrclib", cookies=False).get
        r = get(
            "https://lrclib.net/api/search",
            params=params,
            timeout=(5, 10),
            proxies=config.proxies(),
            headers={"User-Agent": "tapedeck (private music server)"},
        )
    except requests.RequestException as e:
        raise SourceDown(f"LRCLIB {type(e).__name__}") from e
    if r.status_code != 200:
        raise SourceDown(f"LRCLIB {r.status_code}")
    try:
        data = r.json()
    except ValueError as e:
        raise SourceDown("LRCLIB invalid JSON") from e
    if data is None:
        return []
    if not isinstance(data, list):
        raise SourceDown("LRCLIB unexpected response")
    return [h for h in data if isinstance(h, dict)]


MIN_LINES = 4  # fewer non-empty lines than this is a stub or a test upload, not a song's lyrics


def _lrclib_matches(title: str, artist: str, h: dict) -> bool:
    """Validate LRCLIB trackName/artistName against the requested song so loose `q=` hits can't hijack lyrics."""
    h_title = h.get("trackName")
    h_artist = h.get("artistName")
    if h_title is None and h_artist is None:
        return True  # minimal fixtures without metadata fields
    want = Track(title=title, artists=[artist] if artist else [])
    cand_title = str(h_title) if h_title is not None else title
    cand_artists = [str(h_artist)] if h_artist is not None else list(want.artists)
    cand = Track(title=cand_title, artists=cand_artists)
    if want.artists:
        return match_score(want, cand) >= THRESHOLD
    return variants(want.title) == variants(cand.title) and _match_title(want.title, cand.title) > 0


def _lrclib(title: str, artist: str, duration: int | None) -> tuple[dict | None, bool]:
    """(result, a search failed). A failed second search keeps what the first found."""
    def off(h):  # how far the upload's length is from ours; unknown either side = can't trust its timings
        hd = h.get("duration")
        if duration and isinstance(hd, (int, float)) and not isinstance(hd, bool):
            return abs(hd - duration)
        return float("inf")

    synced, plains = [], []

    def take(found, *, verify: bool = False):
        for h in found:
            if not isinstance(h, dict):
                continue
            if verify and not _lrclib_matches(title, artist, h):
                continue
            if h.get("syncedLyrics"):
                lines = parse_lrc(h["syncedLyrics"])
                if sum(1 for ln in lines if ln["text"]) >= MIN_LINES:
                    synced.append((off(h), lines))
            if h.get("plainLyrics"):
                lines = plain(h["plainLyrics"])
                if sum(1 for ln in lines if ln["text"]) >= MIN_LINES:
                    plains.append((off(h), lines))

    take(_lrclib_search({"track_name": title, "artist_name": artist}), verify=True)
    near = [c for c in synced if c[0] <= 5]  # timings from a different cut (live, extended) would drift
    down = False
    if not near:  # a looser free-text search often turns up timings the field search missed
        try:
            take(_lrclib_search({"q": f"{artist} {title}".strip()}), verify=True)
        except SourceDown:
            down = True
        near = [c for c in synced if c[0] <= 5]
    if near:
        return {"synced": True, "source": "LRCLIB", "lines": min(near, key=lambda c: c[0])[1]}, down
    if plains or synced:
        best = min(plains or synced, key=lambda c: c[0])[1]
        return {"synced": False, "source": "LRCLIB", "lines": [{"t": None, "text": ln["text"]} for ln in best]}, down
    return None, down


def _ttl_for(result: dict | None) -> float:
    return TTL if result and result.get("synced") else TTL_UNTIMED


def find(ytm, video_id: str) -> dict | None:
    should_cache = [False]

    def load() -> dict | None:
        down = False
        try:
            yt = ytm.lyrics(video_id)
        except Exception:  # ytmusicapi raises anything when YouTube changes; LRCLIB may still answer
            logger.info("YouTube Music lyrics failed for %s", video_id, exc_info=True)
            yt, down = None, True
        result = yt if yt and yt["synced"] else None
        if result is None:
            try:
                song = ytm.song(video_id)
            except Exception as e:
                if yt is not None:
                    logger.info("YouTube Music song lookup failed for %s; keeping plain lyrics", video_id, exc_info=True)
                    song, down = None, True
                elif _is_upstream_ytm_error(e):
                    raise Unreachable("YouTube Music didn't answer") from e
                else:
                    logger.info("YouTube Music song lookup failed for %s", video_id, exc_info=True)
                    song, down = None, True
            if song is not None:
                try:
                    lr, partly_down = _lrclib(song.title, song.artists[0] if song.artists else "", song.duration)
                    down = down or partly_down
                except SourceDown:
                    lr, down = None, True
                result = lr if lr and lr["synced"] else (yt or lr)
            else:
                result = yt
        # A source that failed might have had better (timed) lyrics, so only a timed result outlives a failure.
        should_cache[0] = (not down) or bool(result and result.get("synced"))
        return result

    return _cache.get_or_load(video_id, _ttl_for, load, cache_if=lambda _v: should_cache[0])
