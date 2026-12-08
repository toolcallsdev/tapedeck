"""Turn a YouTube Music, Spotify or Apple Music link into a Tapedeck playlist.

YouTube Music songs go in as they are. Spotify and Apple songs are matched to YouTube Music audio tracks (the same
one-week cache autoplay uses), several at a time, and appended in source order in small batches, so a long playlist
fills in while the user watches instead of after a minute of nothing.
"""
import logging
import re
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor

from . import apple, spotify
from .models import Track

logger = logging.getLogger(__name__)

YT_LIST = re.compile(r"https://(?:music\.|www\.|m\.)?youtube\.com/(?:playlist|watch)\?[^\s]*?\blist=([\w-]{2,64})")
YT_IMPORT_LIMIT = 1000
BATCH = 10
WORKERS = 6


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


def read_link(link: str, ytm) -> tuple[str, str, list[Track], bool]:
    """(source, name, tracks, truncated). YouTube tracks are ready to play; the others still need matching."""
    kind = classify(link)
    if not kind:
        raise ValueError("Paste a YouTube Music, Spotify or Apple Music playlist link")
    source, ref = kind
    if source == "youtube":
        meta, tracks = ytm.playlist_tracks(ref, limit=YT_IMPORT_LIMIT)
        return source, meta.get("title") or "YouTube Music playlist", tracks, False
    if source == "spotify":
        name, tracks, truncated = spotify.fetch(ref)
        return source, name or "Spotify playlist", tracks, truncated
    name, tracks = apple.fetch(ref)
    return source, name, tracks, False


def _label(t: Track) -> str:
    return f"{t.title} — {t.artist}" if t.artist else t.title


def fill(open_store: Callable, ytm, pid: str, wanted: list[Track], resolve=None) -> list[str]:
    """Match `wanted` (in order) and append the hits to playlist `pid`. Returns the songs that had no match.
    `open_store` makes a fresh Store for this thread; `resolve(ytm, store, track_dict)` defaults to the cached matcher."""
    if resolve is None:
        def resolve(y, _store, t):
            hit = y.match(Track.from_dict(t))
            return hit.to_dict() if hit else None
    store = open_store()
    missed: list[str] = []
    try:
        with ThreadPoolExecutor(max_workers=WORKERS, thread_name_prefix="import") as ex:
            for i in range(0, len(wanted), BATCH):
                chunk = wanted[i:i + BATCH]
                if all(t.video_id for t in chunk):
                    hits = [t.to_dict() for t in chunk]
                else:
                    hits = list(ex.map(lambda t: t.to_dict() if t.video_id else resolve(ytm, open_store(), t.to_dict()),
                                       chunk))
                found = []
                for want, hit in zip(chunk, hits, strict=True):
                    if hit and hit.get("video_id"):
                        found.append({**hit, "kind": "song"})
                    else:
                        missed.append(_label(want))
                if found:
                    store.add_playlist_items(pid, found)
        store.set_playlist_state(pid, "ready", missed)
    except Exception:  # runs on a background thread: log it and show "failed" on the playlist instead of raising
        logger.exception("importing into playlist %s failed", pid)
        store.set_playlist_state(pid, "failed", missed)
    return missed
