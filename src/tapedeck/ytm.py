"""YouTube Music catalog, unauthenticated (no account, no cookies)."""
import inspect
import logging
import os
import random
import re
import string
import threading
import time
from concurrent.futures import ThreadPoolExecutor, wait
from dataclasses import replace

import requests

from . import config, importer
from .health import SchemaChanged, SourceHealth
from .http_pool import TTLCache, thread_session
from .match import SPLIT_ARTISTS, UPLOAD_TITLE, best, clean_title, norm, readable
from .models import Track

YTMusic = None


class _ThreadLocalSession(requests.Session):
    """Per-thread pooled, cookie-less requests.Session proxy accepted by `ytmusicapi.YTMusic(requests_session=...)`."""

    def __init__(self, pool_name: str, timeout: float = 30.0):
        super().__init__()
        self._pool_name = pool_name
        self._default_timeout = timeout

    def request(self, method, url, **kwargs):
        kwargs.setdefault("timeout", self._default_timeout)
        kwargs["proxies"] = config.proxies()  # ytmusicapi sends the ones it was made with; an import keeps its client for hours
        return thread_session(self._pool_name, cookies=False).request(method, url, **kwargs)

    def post(self, url, *args, **kwargs):
        """ytmusicapi parses the body before it looks at the status, so a refusal that isn't JSON (mostly a web page)
        would come out as a JSON parser's error. An outage is raised here instead, like any other request's."""
        r = super().post(url, *args, **kwargs)
        if r.status_code == 429 or r.status_code >= 500 or not r.content.lstrip().startswith(b"{"):
            r.raise_for_status()
        return r


def _ytmusic(pool_name: str = "ytm", **kw):
    global YTMusic
    if YTMusic is None:
        from ytmusicapi import YTMusic as _YTMusic
        YTMusic = _YTMusic
    if "requests_session" not in kw:
        try:
            if "requests_session" in inspect.signature(YTMusic.__init__).parameters:
                kw["requests_session"] = _ThreadLocalSession(pool_name)
        except (TypeError, ValueError):
            pass
    return YTMusic(**kw)


def _set_visitor_id(api, saved: str) -> None:
    """Apply a saved X-Goog-Visitor-Id without triggering `YTMusicBase.base_headers`'s unpaced network GET."""
    if hasattr(type(api), "base_headers") and "base_headers" not in api.__dict__:
        from ytmusicapi.helpers import initialize_headers
        headers = initialize_headers()
        headers[VISITOR_HEADER] = saved
        api.__dict__["base_headers"] = headers
    else:
        api.headers[VISITOR_HEADER] = saved


def _is_upstream_error(e: BaseException) -> bool:
    """True for transport failures or 429/5xx YTMusicServerError that must not be masked as HTTP 404."""
    if isinstance(e, (requests.RequestException, OSError, TimeoutError)):
        return True
    if any(c.__name__ == "YTMusicServerError" for c in type(e).__mro__):
        msg = str(e)
        return not any(f"HTTP {code}" in msg for code in (400, 404))
    return False


logger = logging.getLogger("tapedeck")
# The album/single track ("ATV") and label-uploaded audio. Music videos (OMV) and fan uploads (UGC) are not audio
# versions: they carry intros, skits and video-only edits.
AUDIO_TYPES = {"MUSIC_VIDEO_TYPE_ATV", "MUSIC_VIDEO_TYPE_OFFICIAL_SOURCE_MUSIC"}
CATALOG_TTL = 3 * 3600
CATALOG_RETRY = 600  # seconds before a catalog part that failed is asked again
TRENDING_TYPES = AUDIO_TYPES | {"MUSIC_VIDEO_TYPE_OMV", None}
VERSION_BUDGET = 2.0  # seconds a feed waits for trending videos to be swapped for their songs; the rest swap next time
VERSION_PATIENCE = 20.0  # ...and how long a feed built in the background waits, since nobody is watching it
SHELF_ITEMS = 12
MOODS = ("Feel good", "Chill", "Energize", "Focus", "Commute", "Workout")  # YouTube Music's own mood names, in order
_SEARCH_KEYS = frozenset({"search", "all", "albums", "artists"})
# What each cached call is to the feed (health.UPSTREAM), and how many items its answer holds.
_SOURCES = {
    "radio": "youtube-radio",
    "artist_radio": "youtube-radio",
    "artist": "youtube-artists",
    "album": "youtube-albums",
    "search": "youtube-search",
    "all": "youtube-search",
    "albums": "youtube-search",
    "artists": "youtube-search",
    "playlists": "youtube-search",
    "home": "youtube-home",
    "explore": "youtube-explore",
    "moods": "youtube-moods",
    "mood": "youtube-moods",
    "charts": "youtube-charts",
}


# The keys of an answer the feed reads; the rest (thumbnails, a country list) must not make an empty answer look full.
_FEED_KEYS = ("tracks", "songs", "albums", "singles", "related", "trending", "new_releases", "videos", "genres", "artists",
              "Moods & moments", "results", "items", "contents")
_YTM_ROW_ID_KEYS = ("videoId", "browseId", "playlistId")
_YTM_SEARCH_RESULT_TYPES = frozenset({
    "song", "video", "album", "artist", "playlist", "episode", "podcast", "profile", "station",
})
_ARTIST_KEYS = frozenset({
    "name", "channelId", "songs", "albums", "singles", "videos", "related", "thumbnails",
    "radioId", "shuffleId", "description", "subscribers", "views",
})
_ARTIST_SECTION_KEYS = ("songs", "albums", "singles", "videos", "related")
_ALBUM_KEYS = frozenset({
    "title", "tracks", "artists", "thumbnails", "year", "type", "audioPlaylistId",
    "trackCount", "duration", "description",
})
_PLAYLIST_KEYS = frozenset({
    "id", "title", "tracks", "trackCount", "privacy", "author", "thumbnails",
    "description", "duration", "duration_seconds",
})
_YT_WEB_ITEM_RENDERERS = frozenset({
    "videoRenderer", "messageRenderer", "didYouMeanRenderer", "showingResultsForRenderer",
    "backgroundPromoRenderer", "shelfRenderer", "channelRenderer", "playlistRenderer",
    "radioRenderer", "reelShelfRenderer", "lockupViewModel", "continuationItemRenderer",
    "adSlotRenderer", "promotedSparklesWebRenderer", "searchPyvRenderer",
})


def _count(answer) -> int:
    """How many items the feed can use in a ytmusicapi answer."""
    if isinstance(answer, dict):
        return sum(len(v) if isinstance(v, list) else _count(v) for k, v in answer.items() if k in _FEED_KEYS)
    if not isinstance(answer, (list, tuple)):
        return 0
    return sum(_count(x) if isinstance(x, dict) and "contents" in x else 1 for x in answer)  # home rows: their cards


def is_audio(row: dict) -> bool:
    """The row is an audio version. Home cards carry no videoType: a video still for a cover gives a video away."""
    if not isinstance(row, dict):
        return False
    vt = row.get("videoType")
    if vt is None:
        thumbs = row.get("thumbnails")
        last = thumbs[-1] if isinstance(thumbs, list) and thumbs else None
        url = last.get("url") if isinstance(last, dict) else ""
        return "ytimg.com/" not in (url if isinstance(url, str) else "")
    return vt in AUDIO_TYPES


_BY_VIEWS = re.compile(r"•\s*[\d.,]+\s*[KMB]?\s+views?\s*$", re.IGNORECASE)


def _home_row(row) -> bool:
    """What a home row may hold: songs, albums, artists and YouTube Music's own playlists. Videos (also by
    their title) and fan uploads (slowed copies, lyric translations) and strangers' playlists ("SHUBH9899 • 2M views")
    stay out."""
    if not isinstance(row, dict):
        return False
    vid = row.get("videoId")
    if isinstance(vid, str) and vid:
        title = row.get("title")
        return is_audio(row) and not UPLOAD_TITLE.search(title if isinstance(title, str) else "")
    desc = row.get("description")
    return not _BY_VIEWS.search(desc if isinstance(desc, str) else "")


def cover_url(thumbs: list | None, size: int = 544) -> str | None:
    """Largest thumbnail, re-sized and forced to JPEG (`-rj`): iOS 13 can't decode WebP."""
    if not isinstance(thumbs, list) or not thumbs:
        return None
    url = None
    for item in reversed(thumbs):
        if isinstance(item, dict) and isinstance(item.get("url"), str) and item["url"]:
            url = item["url"]
            break
    if not url:
        return None
    if re.search(r"=w\d+-h\d+", url):
        return re.sub(r"=w\d+-h\d+.*$", f"=w{size}-h{size}-l90-rj", url)
    return url


def _artists(r: dict) -> tuple[list[str], str | None, list[str | None]]:
    raw = r.get("artists")
    arts = [a for a in (raw if isinstance(raw, list) else []) if isinstance(a, dict) and isinstance(a.get("name"), str) and a["name"]]
    ids = [a["id"] if isinstance(a.get("id"), str) and a["id"] else None for a in arts]
    return [a["name"] for a in arts], next((aid for aid in ids if aid), None), ids


def _track(r: dict, album: dict | None = None) -> Track:
    alb = r.get("album") or {}
    if isinstance(alb, str):  # get_album() tracks carry the album name as a plain string
        alb = {"name": alb}
    elif not isinstance(alb, dict):
        alb = {}
    names, aid, aids = _artists(r)
    raw_title = r.get("title")
    title = raw_title if isinstance(raw_title, str) else ""
    ds = r.get("duration_seconds")
    dur = int(ds) if isinstance(ds, (int, float)) and not isinstance(ds, bool) and ds > 0 else _secs(r.get("length") or r.get("duration"))
    alb_title = alb.get("name") if isinstance(alb.get("name"), str) else None
    if not alb_title and isinstance(album, dict) and isinstance(album.get("title"), str):
        alb_title = album["title"]
    vid = r.get("videoId")
    alb_id = alb.get("id")
    cover = (
        cover_url(r.get("thumbnails"))
        or cover_url(r.get("thumbnail"))
        or (cover_url(album.get("thumbnails")) if isinstance(album, dict) else None)
    )
    return Track(
        title=title,
        artists=names,
        duration=dur,
        album=alb_title,
        video_id=vid if isinstance(vid, str) and vid else None,
        album_id=alb_id if isinstance(alb_id, str) and alb_id else None,
        cover=cover,
        artist_id=aid,
        artist_ids=aids if any(aids) else [],
    )


_YT_SEARCH_URL = "https://www.youtube.com/youtubei/v1/search?prettyPrint=false"
_YT_WEB_CLIENT = {"clientName": "WEB", "clientVersion": "2.20261201.00.00", "hl": "en", "gl": "US"}


def _parse_video_renderer(vr: dict) -> Track | None:
    vid = vr.get("videoId")
    if not isinstance(vid, str) or not vid:
        return None
    length_obj = vr.get("lengthText")
    length_text = length_obj.get("simpleText") if isinstance(length_obj, dict) else None
    if not isinstance(length_text, str) or not length_text:
        return None
    title_obj = vr.get("title")
    title_runs = title_obj.get("runs") if isinstance(title_obj, dict) else None
    if isinstance(title_runs, list):
        title = "".join(r.get("text", "") for r in title_runs if isinstance(r, dict) and isinstance(r.get("text"), str)).strip()
    elif isinstance(title_obj, dict) and isinstance(title_obj.get("simpleText"), str):
        title = title_obj["simpleText"].strip()
    else:
        title = ""
    if not title:
        return None
    owner_obj = vr.get("ownerText") if isinstance(vr.get("ownerText"), dict) else vr.get("longBylineText")
    owner_runs = owner_obj.get("runs") if isinstance(owner_obj, dict) and isinstance(owner_obj.get("runs"), list) else []
    owner = "".join(r.get("text", "") for r in owner_runs if isinstance(r, dict) and isinstance(r.get("text"), str)).strip()
    cid = None
    for r in owner_runs:
        if isinstance(r, dict):
            nav = r.get("navigationEndpoint")
            be = nav.get("browseEndpoint") if isinstance(nav, dict) else None
            bid = be.get("browseId") if isinstance(be, dict) else None
            if isinstance(bid, str) and bid.startswith("UC"):
                cid = bid
                break
    thumb_obj = vr.get("thumbnail")
    thumbs = thumb_obj.get("thumbnails") if isinstance(thumb_obj, dict) else None
    return Track(
        title=title,
        artists=[owner] if owner else [],
        duration=_secs(length_text),
        video_id=vid,
        cover=cover_url(thumbs) or f"https://i.ytimg.com/vi/{vid}/hqdefault.jpg",
        artist_id=cid,
        artist_ids=[cid] if cid else [],
    )


def _yt_video_tracks(payload: object, limit: int) -> list[Track]:
    """Extract playable video tracks (skipping live streams) from YouTube's WEB innertube search payload.
    Raises SchemaChanged if the top-level WEB search container or section structure is missing or wrong type."""
    if not isinstance(payload, dict):
        raise SchemaChanged("youtube-web-search", f"expected object, got {type(payload).__name__}")
    contents = payload.get("contents")
    if not isinstance(contents, dict):
        raise SchemaChanged("youtube-web-search", "missing contents container")
    if "twoColumnSearchResultsRenderer" in contents:
        two = contents.get("twoColumnSearchResultsRenderer")
        if not isinstance(two, dict):
            raise SchemaChanged("youtube-web-search", "twoColumnSearchResultsRenderer has unexpected type")
        primary = two.get("primaryContents")
        if not isinstance(primary, dict):
            raise SchemaChanged("youtube-web-search", "missing primaryContents container")
        slr = primary.get("sectionListRenderer")
    elif "sectionListRenderer" in contents:
        slr = contents.get("sectionListRenderer")
    else:
        raise SchemaChanged("youtube-web-search", "missing twoColumnSearchResultsRenderer container")
    if not isinstance(slr, dict):
        raise SchemaChanged("youtube-web-search", "missing sectionListRenderer container")
    sections = slr.get("contents")
    if not isinstance(sections, list):
        raise SchemaChanged("youtube-web-search", f"expected sectionListRenderer.contents list, got {type(sections).__name__}")
    if not sections:
        return []

    out: list[Track] = []
    seen: set[str] = set()
    recognized_sections = 0
    non_empty_item_sections = 0
    recognized_items = 0

    for sec in sections:
        if not isinstance(sec, dict):
            continue
        if "continuationItemRenderer" in sec:
            recognized_sections += 1
            continue
        isr = sec.get("itemSectionRenderer")
        if not isinstance(isr, dict):
            continue
        items = isr.get("contents")
        if not isinstance(items, list):
            continue
        recognized_sections += 1
        if items:
            non_empty_item_sections += 1
        for entry in items:
            if not isinstance(entry, dict):
                continue
            if set(entry) & _YT_WEB_ITEM_RENDERERS:
                recognized_items += 1
            vr = entry.get("videoRenderer")
            if isinstance(vr, dict):
                t = _parse_video_renderer(vr)
                if t and t.video_id and t.video_id not in seen:
                    seen.add(t.video_id)
                    out.append(t)
                    if len(out) >= limit:
                        return out
            # Shelves inside itemSectionRenderer (e.g. "Latest from ...") may nest verticalListRenderer items
            shelf = entry.get("shelfRenderer")
            if isinstance(shelf, dict):
                scontent = shelf.get("content")
                vlr = scontent.get("verticalListRenderer") if isinstance(scontent, dict) else None
                sitems = vlr.get("items") if isinstance(vlr, dict) else None
                if isinstance(sitems, list):
                    for sub in sitems:
                        if isinstance(sub, dict) and isinstance(sub.get("videoRenderer"), dict):
                            recognized_items += 1
                            t = _parse_video_renderer(sub["videoRenderer"])
                            if t and t.video_id and t.video_id not in seen:
                                seen.add(t.video_id)
                                out.append(t)
                                if len(out) >= limit:
                                    return out

    if out:
        return out
    if recognized_sections == 0:
        raise SchemaChanged("youtube-web-search", "no itemSectionRenderer in sectionListRenderer")
    if non_empty_item_sections > 0 and recognized_items == 0:
        raise SchemaChanged("youtube-web-search", "itemSectionRenderer rows have no recognized renderer keys")
    return out


def _merge_with_videos(query: str, songs: list[Track], videos: list[Track], limit: int) -> list[Track]:
    """Combine official YTM songs and YouTube video uploads ranked by query-word overlap (official songs win ties)."""
    words = [w for w in re.findall(r"[a-z0-9]+", norm(query)) if len(w) >= 2 or w in ("z", "x")]

    def score(t: Track, is_official: bool, rank: int) -> tuple[int, float, int]:
        hay = norm(f"{t.title} {' '.join(t.artists)}")
        hits = sum(1 for w in words if w in hay) if words else 0
        # Official songs win ties when matching just as many words; videos win when they match the query better.
        return (hits, 0.5 if is_official else 0.0, -rank)

    candidates: list[tuple[tuple[int, float, int], Track]] = []
    seen: set[str] = set()
    for i, t in enumerate(songs):
        if t.video_id and t.video_id not in seen:
            seen.add(t.video_id)
            candidates.append((score(t, True, i), t))
    for i, t in enumerate(videos):
        if t.video_id and t.video_id not in seen:
            seen.add(t.video_id)
            candidates.append((score(t, False, i), t))
    candidates.sort(key=lambda pair: pair[0], reverse=True)
    return [t for _, t in candidates[:limit]]


def _playlist_author(r: dict) -> str:
    author = r.get("author")
    if isinstance(author, str):
        return author.strip()
    if isinstance(author, list):
        parts = [
            a.get("name", "").strip()
            if isinstance(a, dict) and isinstance(a.get("name"), str)
            else (a.strip() if isinstance(a, str) else "")
            for a in author
        ]
        return ", ".join(p for p in parts if p)
    return ""


def _item(r: dict) -> Track | None:
    """A home/feed/search card: song, album, playlist or artist. Anything else is skipped."""
    if not isinstance(r, dict):
        return None
    vid = r.get("videoId")
    if isinstance(vid, str) and vid:
        return _track(r)
    names, aid, aids = _artists(r)
    cover = cover_url(r.get("thumbnails"))
    raw_bid = r.get("browseId")
    bid = raw_bid if isinstance(raw_bid, str) else ""
    raw_title = r.get("title")
    title = raw_title if isinstance(raw_title, str) else ""
    if bid.startswith("MPRE"):
        if not title:
            return None
        return Track(title=title, artists=names, album=title, album_id=bid, kind="album",
                     cover=cover, artist_id=aid, artist_ids=aids if any(aids) else [])
    if bid.startswith("UC"):
        raw_artist = r.get("artist")
        artist_name = raw_artist if isinstance(raw_artist, str) else ""
        return Track(title=title or artist_name, kind="artist", artist_id=bid, cover=cover)
    raw_pid = r.get("playlistId")
    pid = (raw_pid if isinstance(raw_pid, str) and raw_pid else None) or (bid[2:] if bid.startswith("VL") and len(bid) > 2 else None)
    if pid:
        if not title:
            return None
        raw_desc = r.get("description")
        desc = raw_desc if isinstance(raw_desc, str) else ""
        sub = desc or _playlist_author(r) or ", ".join(names)
        return Track(title=title, artists=[sub] if sub else [], kind="playlist",
                     playlist_id=pid, cover=cover)
    return None


def _has_ytm_row_key(row: object) -> bool:
    if not isinstance(row, dict):
        return False
    return any(isinstance(row.get(k), str) and row[k] for k in _YTM_ROW_ID_KEYS)


def _is_recognized_search_row(row: object) -> bool:
    if not isinstance(row, dict):
        return False
    if _has_ytm_row_key(row):
        return True
    rt = row.get("resultType")
    return isinstance(rt, str) and rt in _YTM_SEARCH_RESULT_TYPES


def parse_home_shelves(res: object) -> list[dict]:
    """Parse ytmusicapi `get_home()` shelves. Skips malformed sibling shelves/items when valid ones exist;
    distinguishes an empty home from a renamed/wrong-type response by raising SchemaChanged."""
    if not isinstance(res, list):
        raise SchemaChanged("youtube-home", f"expected list of shelves, got {type(res).__name__}")
    if not res:
        return []
    shelves: list[dict] = []
    recognized_shelves = 0
    non_empty_shelves = 0
    recognized_rows = 0
    for s in res:
        if not isinstance(s, dict):
            continue
        contents = s.get("contents")
        if "contents" not in s or not isinstance(contents, list):
            continue
        recognized_shelves += 1
        if contents:
            non_empty_shelves += 1
        items: list[Track] = []
        for r in contents:
            if _has_ytm_row_key(r):
                recognized_rows += 1
            if _home_row(r):
                t = _item(r)
                if t:
                    items.append(t)
        if items:
            raw_title = s.get("title")
            shelves.append({"title": raw_title if isinstance(raw_title, str) else "", "items": items})
    if shelves:
        return shelves
    if recognized_shelves == 0:
        raise SchemaChanged("youtube-home", "no shelf contains a contents list")
    if non_empty_shelves > 0 and recognized_rows == 0:
        raise SchemaChanged("youtube-home", "shelf rows have no recognized id keys")
    return []


_home_shelves = parse_home_shelves


def parse_search_songs(res: object, limit: int = 10) -> list[Track]:
    if not isinstance(res, list):
        raise SchemaChanged("youtube-search", f"expected search list, got {type(res).__name__}")
    if not res:
        return []
    songs: list[Track] = []
    recognized = 0
    for r in res:
        if _is_recognized_search_row(r):
            recognized += 1
        if isinstance(r, dict) and isinstance(r.get("videoId"), str) and r["videoId"]:
            songs.append(_track(r))
            if len(songs) >= limit:
                break
    if not songs and recognized == 0:
        raise SchemaChanged("youtube-search", "search rows have no recognized song keys")
    return songs


def parse_search_all(res: object) -> dict[str, list[Track]]:
    if not isinstance(res, list):
        raise SchemaChanged("youtube-search", f"expected search list, got {type(res).__name__}")
    out: dict[str, list[Track]] = {"songs": [], "albums": [], "artists": [], "playlists": []}
    if not res:
        return out
    seen: set[str] = set()
    kind_map = {"song": "songs", "album": "albums", "artist": "artists", "playlist": "playlists"}
    recognized = 0
    for r in res:
        if not isinstance(r, dict):
            continue
        if _is_recognized_search_row(r):
            recognized += 1
        rt = r.get("resultType")
        kind = kind_map.get(rt) if isinstance(rt, str) else None
        if kind == "artists" and not r.get("browseId"):  # the top-result card
            raw_artists = r.get("artists")
            if isinstance(raw_artists, list) and raw_artists and isinstance(raw_artists[0], dict):
                first = raw_artists[0]
                r = {**r, "browseId": first.get("id"), "artist": first.get("name")}
        t = _item(r) if kind else None
        ident = t and (t.video_id or t.album_id or t.artist_id or t.playlist_id)
        if not t or not ident or ident in seen or (kind == "songs" and not t.video_id):
            continue
        seen.add(ident)
        if kind == "artists" and isinstance(r.get("artist"), str) and r["artist"]:
            t.title = r["artist"]
        out[kind].append(t)
    if not any(out.values()) and recognized == 0:
        raise SchemaChanged("youtube-search", "unfiltered search rows have no recognized result keys")
    return out


def parse_search_albums(res: object, limit: int = 10) -> list[Track]:
    if not isinstance(res, list):
        raise SchemaChanged("youtube-search", f"expected album search list, got {type(res).__name__}")
    if not res:
        return []
    out: list[Track] = []
    recognized = 0
    for r in res:
        if _is_recognized_search_row(r):
            recognized += 1
        t = _item(r)
        if t:
            out.append(t)
            if len(out) >= limit:
                break
    if not out and recognized == 0:
        raise SchemaChanged("youtube-search", "album search rows have no recognized keys")
    return out


def parse_search_artists(res: object, limit: int = 10) -> list[Track]:
    if not isinstance(res, list):
        raise SchemaChanged("youtube-search", f"expected artist search list, got {type(res).__name__}")
    if not res:
        return []
    out: list[Track] = []
    recognized = 0
    for r in res:
        if _is_recognized_search_row(r):
            recognized += 1
        if isinstance(r, dict) and isinstance(r.get("browseId"), str) and r["browseId"]:
            raw_artist = r.get("artist")
            raw_title = r.get("title")
            name = (raw_artist if isinstance(raw_artist, str) and raw_artist else
                    raw_title if isinstance(raw_title, str) else "")
            out.append(Track(title=name, kind="artist", artist_id=r["browseId"], cover=cover_url(r.get("thumbnails"))))
            if len(out) >= limit:
                break
    if not out and recognized == 0:
        raise SchemaChanged("youtube-search", "artist search rows have no recognized keys")
    return out


def parse_search_playlists(res: object, limit: int = 10) -> list[Track]:
    if not isinstance(res, list):
        raise SchemaChanged("youtube-search", f"expected playlist search list, got {type(res).__name__}")
    if not res:
        return []
    out: list[Track] = []
    recognized = 0
    for r in res:
        if _is_recognized_search_row(r):
            recognized += 1
        t = _item(r)
        if t and t.playlist_id:
            out.append(t)
            if len(out) >= limit:
                break
    if not out and recognized == 0:
        raise SchemaChanged("youtube-search", "playlist search rows have no recognized keys")
    return out


def parse_artist(res: object) -> dict:
    """Validate and sanitize a ytmusicapi `get_artist()` payload so malformed rows never crash callers."""
    if not isinstance(res, dict):
        raise SchemaChanged("youtube-artists", f"expected artist object, got {type(res).__name__}")
    if not res or not (set(res) & _ARTIST_KEYS):
        raise SchemaChanged("youtube-artists", "artist payload has no recognized keys")
    cleaned = dict(res)
    if "name" in cleaned and cleaned["name"] is not None and not isinstance(cleaned["name"], str):
        cleaned["name"] = None
    if "thumbnails" in cleaned and not isinstance(cleaned["thumbnails"], list):
        cleaned["thumbnails"] = []
    non_empty_sections = 0
    recognized_section_rows = 0
    for key in _ARTIST_SECTION_KEYS:
        if key not in cleaned or cleaned[key] is None:
            continue
        sec = cleaned[key]
        if not isinstance(sec, dict):
            raise SchemaChanged("youtube-artists", f"artist section {key} has unexpected type {type(sec).__name__}")
        raw_rows = sec.get("results")
        if raw_rows is not None and not isinstance(raw_rows, list):
            raise SchemaChanged("youtube-artists", f"artist {key}.results has unexpected type {type(raw_rows).__name__}")
        sec_clean = dict(sec)
        if isinstance(raw_rows, list):
            if raw_rows:
                non_empty_sections += 1
            valid_rows = []
            for row in raw_rows:
                if not isinstance(row, dict):
                    continue
                if _has_ytm_row_key(row) or (isinstance(row.get("title"), str) and row["title"]):
                    recognized_section_rows += 1
                    valid_rows.append(row)
            sec_clean["results"] = valid_rows
        cleaned[key] = sec_clean
    if non_empty_sections > 0 and recognized_section_rows == 0:
        raise SchemaChanged("youtube-artists", "artist section rows have no recognized keys")
    return cleaned


def parse_album(res: object) -> dict:
    """Validate and sanitize a ytmusicapi `get_album()` payload."""
    if not isinstance(res, dict):
        raise SchemaChanged("youtube-albums", f"expected album object, got {type(res).__name__}")
    if not res or not (set(res) & _ALBUM_KEYS):
        raise SchemaChanged("youtube-albums", "album payload has no recognized keys")
    cleaned = dict(res)
    if "title" in cleaned and cleaned["title"] is not None and not isinstance(cleaned["title"], str):
        cleaned["title"] = None
    if "thumbnails" in cleaned and not isinstance(cleaned["thumbnails"], list):
        cleaned["thumbnails"] = []
    if "artists" in cleaned and not isinstance(cleaned["artists"], list):
        cleaned["artists"] = []
    raw_tracks = cleaned.get("tracks")
    if raw_tracks is not None and not isinstance(raw_tracks, list):
        raise SchemaChanged("youtube-albums", f"album tracks expected list, got {type(raw_tracks).__name__}")
    if isinstance(raw_tracks, list):
        valid_rows = []
        recognized_rows = 0
        for row in raw_tracks:
            if not isinstance(row, dict):
                continue
            if (isinstance(row.get("videoId"), str) and row["videoId"]) or (isinstance(row.get("title"), str) and row["title"]) or "isAvailable" in row:
                recognized_rows += 1
            if isinstance(row.get("videoId"), str) and row["videoId"]:
                valid_rows.append(row)
        if raw_tracks and not valid_rows and recognized_rows == 0:
            raise SchemaChanged("youtube-albums", "album tracks have no recognized keys")
        cleaned["tracks"] = valid_rows
    return cleaned


def parse_playlist(res: object) -> tuple[dict, list[Track]]:
    """Validate a ytmusicapi `get_playlist()` payload, returning (sanitized_meta, playable_tracks)."""
    if not isinstance(res, dict):
        raise SchemaChanged("youtube-playlists", f"expected playlist object, got {type(res).__name__}")
    if not res or not (set(res) & _PLAYLIST_KEYS):
        raise SchemaChanged("youtube-playlists", "playlist payload has no recognized keys")
    cleaned = dict(res)
    if "thumbnails" in cleaned and not isinstance(cleaned["thumbnails"], list):
        cleaned["thumbnails"] = []
    raw_tracks = cleaned.get("tracks")
    if raw_tracks is not None and not isinstance(raw_tracks, list):
        raise SchemaChanged("youtube-playlists", f"playlist tracks expected list, got {type(raw_tracks).__name__}")
    tracks: list[Track] = []
    recognized_rows = 0
    for row in raw_tracks or []:
        if not isinstance(row, dict):
            continue
        if (isinstance(row.get("videoId"), str) and row["videoId"]) or (isinstance(row.get("title"), str) and row["title"]) or "isAvailable" in row:
            recognized_rows += 1
        if isinstance(row.get("videoId"), str) and row["videoId"]:
            tracks.append(_track(row))
    if raw_tracks and not tracks and recognized_rows == 0:
        raise SchemaChanged("youtube-playlists", "playlist tracks have no recognized keys")
    return cleaned, tracks


def parse_watch_tracks(res: object) -> list[dict]:
    """Validate a ytmusicapi `get_watch_playlist()` payload and return its valid track dicts."""
    if not isinstance(res, dict):
        raise SchemaChanged("youtube-radio", f"expected watch playlist object, got {type(res).__name__}")
    if "tracks" not in res:
        raise SchemaChanged("youtube-radio", "missing tracks container")
    raw = res["tracks"]
    if raw is None or raw == []:
        return []
    if not isinstance(raw, list):
        raise SchemaChanged("youtube-radio", f"expected tracks list, got {type(raw).__name__}")
    rows: list[dict] = []
    recognized = 0
    for r in raw:
        if not isinstance(r, dict):
            continue
        if (isinstance(r.get("videoId"), str) and r["videoId"]) or (isinstance(r.get("title"), str) and r["title"]):
            recognized += 1
        if isinstance(r.get("videoId"), str) and r["videoId"]:
            rows.append(r)
    if raw and not rows and recognized == 0:
        raise SchemaChanged("youtube-radio", "watch playlist tracks have no recognized keys")
    return rows


VISITOR_HEADER = "X-Goog-Visitor-Id"


class Visitor:
    """One signed-out YouTube Music visitor that stays the same across restarts. The owner's plays are reported
    under its id, so its home page learns their taste with no Google account. Measured 2026-11-20:
    8 play reports put that artist on the visitor's home (BLACKPINK, Fairuz, Tame Impala; a fresh id showed none),
    and a new session carrying only the saved id kept it."""

    def __init__(self, path, pace):
        self.api = _ytmusic(pool_name="ytm-visitor", proxies=config.proxies())
        self._pace = pace  # the shared YTM pacing: these calls count against the same budget
        self._lock = threading.Lock()
        saved = path.read_text().strip() if path.exists() else ""
        if saved:
            _set_visitor_id(self.api, saved)
        else:
            self._pace()
            new = self.api.headers.get(VISITOR_HEADER) or ""
            if not new:  # YouTube answered with a bot check instead of a page: try again on the next use
                raise ValueError("YouTube Music gave no visitor id")
            fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)  # never readable by others
            with os.fdopen(fd, "w") as f:
                f.write(new)
        self._home: dict[int, tuple[float, list[dict]]] = {}
        self.health = SourceHealth()

    def report_play(self, video_id: str) -> bool:
        """What music.youtube.com sends when a signed-out visitor starts a song (its playbackTracking URL)."""
        self._pace()
        with self._lock:
            song = self.api.get_song(video_id)
        url = ((song.get("playbackTracking") or {}).get("videostatsPlaybackUrl") or {}).get("baseUrl")
        if not url:
            return False
        cpn = "".join(random.choices(string.ascii_letters + string.digits + "-_", k=16))
        self._pace()
        with self._lock:
            r = self.api._session.get(url, params={"ver": 2, "c": "WEB_REMIX", "cpn": cpn}, headers=self.api.headers,
                                      proxies=self.api.proxies, timeout=15)
        return r.status_code == 204

    def home(self, limit: int = 6) -> list[dict]:
        with self._lock:
            hit = self._home.get(limit)
            if hit and time.monotonic() - hit[0] < 600:
                return hit[1]
        self._pace()
        with self._lock:
            hit = self._home.get(limit)
            if hit and time.monotonic() - hit[0] < 600:
                return hit[1]
            try:
                shelves = self.health.watch(
                    "youtube-visitor-home",
                    lambda: parse_home_shelves(self.api.get_home(limit=limit)),
                    lambda s: sum(len(x["items"]) for x in s),
                )
            except SchemaChanged:
                return []
            if shelves:  # nothing is not an answer to keep
                self._home[limit] = (time.monotonic(), shelves)
            return shelves


class YTM:
    """One shared instance in the server: a lock keeps requests paced, and small TTL caches keep the UI fast."""

    def __init__(self, gap: float = 1.0):
        self._api = None
        self._custom_api = False
        self._lyrics_api = None
        self._lyrics_lock = threading.Lock()
        self.gap = gap
        self._lock = threading.Lock()
        self._last = 0.0
        # Separate bounded caches: one-off bulk searches must not flush long-lived catalog/artist/home/watch metadata.
        self._cache = TTLCache(max_size=500)
        self._search_cache = TTLCache(max_size=500)
        # Exposed for legacy tests that inspect or swap `_cache_lock`.
        self._cache_lock = self._cache._lock
        self.health = SourceHealth()
        self._failed_parts: dict[object, float] = {}  # catalog part -> when it last failed

    @staticmethod
    def _init_base_headers(api) -> None:
        if hasattr(type(api), "base_headers") and "base_headers" not in api.__dict__:
            _ = api.base_headers

    @property
    def api(self):
        if self._api is None:
            with self._lock:
                if self._api is None:
                    api = _ytmusic(pool_name="ytm", proxies=config.proxies())
                    self._init_base_headers(api)
                    self._api = api
        return self._api

    @api.setter
    def api(self, value):
        self._api = value
        self._custom_api = True
        self._lyrics_api = None

    def _get_lyrics_api(self):
        """Dedicated mobile-safe client for `get_lyrics(..., timestamps=True)` (called under `_lyrics_lock`)."""
        if getattr(self, "_custom_api", False):
            return self.api
        if getattr(self, "_lyrics_api", None) is None:
            api = _ytmusic(pool_name="ytm-lyrics", proxies=config.proxies())
            self._init_base_headers(api)
            self._lyrics_api = api
        return self._lyrics_api

    def _call_get_lyrics(self, bid: str):
        lock = getattr(self, "_lyrics_lock", None)
        if lock is None:
            return self.api.get_lyrics(bid, timestamps=True)
        with lock:
            return self._get_lyrics_api().get_lyrics(bid, timestamps=True)

    def _pace(self):  # at most one request per `gap` seconds, across threads
        with self._lock:
            wait = self.gap - (time.monotonic() - self._last)
            if wait > 0:
                time.sleep(wait)
            self._last = time.monotonic()

    def _cached(self, key: tuple, ttl: float, fn, *, pace: bool = True, cache_if=None, count=_count):
        def run():
            if pace:
                self._pace()
            kind = key[1] if key[0] == "catalog" else key[0]
            kind = kind[0] if isinstance(kind, tuple) else kind  # ("mood", which one)
            source, health = isinstance(kind, str) and _SOURCES.get(kind), getattr(self, "health", None)
            return health.watch(source, fn, count) if source and health else fn()

        if isinstance(self._cache, TTLCache) and getattr(self, "_cache_lock", None) is self._cache._lock:
            use_search = isinstance(key, tuple) and bool(key) and key[0] in _SEARCH_KEYS and hasattr(self, "_search_cache")
            target = self._search_cache if use_search else self._cache
            return target.get_or_load(key, ttl, run, cache_if=cache_if)

        with self._cache_lock:
            hit = self._cache.get(key)
        if hit and time.monotonic() - hit[0] < ttl:
            return hit[1]
        val = run()  # outside the lock: a slow upstream call must not block other threads' cache hits
        if cache_if is None or cache_if(val):
            with self._cache_lock:
                self._cache[key] = (time.monotonic(), val)
                if len(self._cache) > 500:  # crude bound; oldest first
                    for k, _ in sorted(self._cache.items(), key=lambda kv: kv[1][0])[:100]:
                        del self._cache[k]
        return val

    @staticmethod
    def _clone_track(t: Track) -> Track:
        return replace(t, artists=list(t.artists), artist_ids=list(t.artist_ids))

    def search(self, query: str, limit: int = 10, include_videos: bool = False) -> list[Track]:
        try:
            songs = [
                YTM._clone_track(t)
                for t in self._cached(
                    ("search", query, limit),
                    600,
                    lambda: parse_search_songs(self.api.search(query, filter="songs", limit=limit), limit=limit),
                    count=len,
                )
            ]
        except SchemaChanged:
            songs = []
        if not include_videos:
            return songs
        videos = self.search_videos(query, limit=limit)
        return _merge_with_videos(query, songs, videos, limit)

    def search_videos(self, query: str, limit: int = 10) -> list[Track]:
        def fetch() -> tuple[list[Track], bool]:
            schema_broken = False
            try:
                resp = thread_session("ytm", cookies=False).post(
                    _YT_SEARCH_URL,
                    json={"context": {"client": _YT_WEB_CLIENT}, "query": query},
                    headers={"User-Agent": config.UA},
                    timeout=10,
                    proxies=config.proxies(),
                )
                if resp.status_code == 200:
                    try:
                        payload = resp.json()
                    except ValueError as e:
                        raise SchemaChanged("youtube-web-search", "malformed JSON") from e
                    tracks = _yt_video_tracks(payload, limit)
                    if tracks:
                        return tracks, False
            except SchemaChanged as e:
                schema_broken = True
                health = getattr(self, "health", None)
                if isinstance(health, SourceHealth):
                    health.changed("youtube-search", e)
            except (requests.RequestException, ValueError, OSError):
                pass
            try:
                res = self.api.search(query, filter="videos", limit=limit)
                return parse_search_songs(res, limit=limit), schema_broken
            except SchemaChanged as e:
                health = getattr(self, "health", None)
                if isinstance(health, SourceHealth):
                    health.changed("youtube-search", e)
                return [], True

        tracks, _ = self._cached(("yt_videos", query, limit), 600, fetch, cache_if=lambda pair: not pair[1])
        return [YTM._clone_track(t) for t in tracks]

    def search_playlists(self, query: str, limit: int = 10) -> list[Track]:
        try:
            return [
                YTM._clone_track(t)
                for t in self._cached(
                    ("playlists", query, limit),
                    600,
                    lambda: parse_search_playlists(
                        self.api.search(query, filter="community_playlists", limit=limit), limit=limit
                    ),
                    count=len,
                )
            ]
        except SchemaChanged:
            return []

    def search_all(self, query: str, include_videos: bool = False) -> dict[str, list[Track]]:
        """Songs, albums, artists and user playlists from ONE unfiltered search. When `include_videos` is set,
        YouTube video uploads (unreleased tracks, leaks, live versions) are merged and ranked alongside songs."""
        try:
            raw = self._cached(
                ("all", query),
                600,
                lambda: parse_search_all(self.api.search(query)),
                count=lambda d: sum(len(v) for v in d.values()),
            )
            out = {k: [YTM._clone_track(t) for t in v] for k, v in raw.items()}
        except SchemaChanged:
            out = {"songs": [], "albums": [], "artists": [], "playlists": []}
        if include_videos:
            videos = self.search_videos(query, limit=12)
            out["songs"] = _merge_with_videos(query, out["songs"], videos, max(len(out["songs"]) + len(videos), 12))
        return out

    def search_albums(self, query: str, limit: int = 10) -> list[Track]:
        try:
            return self._cached(
                ("albums", query, limit),
                600,
                lambda: parse_search_albums(self.api.search(query, filter="albums", limit=limit), limit=limit),
                count=len,
            )
        except SchemaChanged:
            return []

    def search_artists(self, query: str, limit: int = 10) -> list[Track]:
        try:
            return self._cached(
                ("artists", query, limit),
                600,
                lambda: parse_search_artists(self.api.search(query, filter="artists", limit=limit), limit=limit),
                count=len,
            )
        except SchemaChanged:
            return []

    def album(self, browse_id: str) -> dict:
        try:
            return self._cached(("album", browse_id), 3600, lambda: parse_album(self.api.get_album(browse_id)))
        except SchemaChanged:
            return {}

    def album_tracks(self, browse_id: str) -> list[Track]:
        a = self.album(browse_id)
        if not isinstance(a, dict):
            return []
        tracks = [_track(t, a) for t in (a.get("tracks") or []) if isinstance(t, dict) and isinstance(t.get("videoId"), str) and t["videoId"]]
        for t in tracks:
            t.album_id = browse_id
            t.album = t.album or a.get("title")
        return tracks

    def playlist_tracks(self, playlist_id: str, limit: int | None = 100) -> tuple[dict, list[Track]]:
        def fetch() -> tuple[dict, list[Track]]:
            try:
                raw = self.api.get_playlist(playlist_id, limit=limit)
            except (KeyError, IndexError, TypeError) as e:  # a private or missing list comes without contents to read
                raise ValueError(importer.YT_NOT_SHARED) from e
            health = getattr(self, "health", None)
            try:
                meta, tracks = parse_playlist(raw)
            except SchemaChanged as e:
                if isinstance(health, SourceHealth):
                    health.changed("youtube-playlists", e)
                raise
            if isinstance(health, SourceHealth):
                health.answered("youtube-playlists", len(tracks))
            return meta, tracks

        try:
            return self._cached(("playlist", playlist_id, limit), 1800, fetch)
        except SchemaChanged:
            return {}, []

    def artist(self, channel_id: str) -> dict:
        try:
            return self._cached(("artist", channel_id), 3600, lambda: parse_artist(self.api.get_artist(channel_id)))
        except SchemaChanged:
            return {}

    def radio(self, video_id: str, limit: int = 25) -> list[Track]:
        """Song radio, audio versions only. YouTube Music builds a music video's radio from music videos (measured:
        an OMV seed gave 50/50 OMV, its album track 50/50 audio), so a video seed is swapped for its album track
        first, and any video left over is dropped."""
        def fetch(vid):
            return self._cached(
                ("radio", vid, limit),
                1800,
                lambda: parse_watch_tracks(self.api.get_watch_playlist(videoId=vid, radio=True, limit=limit)),
                count=len,
            )
        try:
            rows = fetch(video_id)
        except SchemaChanged:
            return []
        seed = rows[0] if rows and isinstance(rows[0], dict) and rows[0].get("videoId") == video_id else None
        if seed and not is_audio(seed):
            try:
                song = self.song_version(_track(seed).to_dict())
            except Exception:
                logger.exception("no audio version for %s; its radio keeps only audio rows", video_id)
                song = None
            if song and song.get("video_id") and song["video_id"] != video_id:
                try:
                    rows = fetch(song["video_id"]) or rows
                except SchemaChanged:
                    pass
        return [_track(t) for t in rows if isinstance(t, dict) and t.get("videoId") and is_audio(t)]

    def artist_radio(self, playlist_id: str, limit: int = 25) -> list[Track]:
        """An artist's radio (`radioId`, RDEM...): led by that artist, mixed with the artists around them."""
        try:
            rows = self._cached(
                ("artist_radio", playlist_id, limit),
                1800,
                lambda: parse_watch_tracks(self.api.get_watch_playlist(playlistId=playlist_id, limit=limit)),
                count=len,
            )
        except SchemaChanged:
            return []
        return [_track(t) for t in rows if isinstance(t, dict) and t.get("videoId") and is_audio(t)]

    def song_version(self, track: dict) -> dict | None:
        """The album track for a music video (anonymous YTM gives no counterpart): search songs by clean title and
        artist. None when no confident match. Cached for a day; the answer doesn't change."""
        title = clean_title(track.get("title") or "")
        if not title:
            return None
        want = Track(title=title, artists=track.get("artists") or [])

        def find():
            hit = self.match(want)
            return hit.to_dict() if hit else None

        vid = track.get("video_id")
        if not vid:
            return find()
        return self._cached(("song_version", vid), 86400, find, pace=False)

    def home(self, limit: int = 6) -> list[dict]:
        try:
            return self._cached(
                ("home", limit),
                1800,
                lambda: parse_home_shelves(self.api.get_home(limit=limit)),
                cache_if=bool,
                count=lambda shelves: sum(len(s["items"]) for s in shelves),
            )
        except SchemaChanged:
            return []

    def _songs_for_videos(self, rows: list[dict], budget: float):
        """Trending rows as songs: starts the lookups and returns a function giving (songs, whether
        every lookup is in). A music video becomes its album track (no intro, square cover); one with no album
        track stays unless its title says it is an upload. Lookups run side by side and are kept for a day; those
        that take longer than `budget` finish behind the feed, for the next one."""
        videos = [r for r in rows if not is_audio(r) or UPLOAD_TITLE.search(r.get("title") or "")]
        found: dict[str, dict | None] = {}  # None: looked up, and there is no album track

        def look(r):
            try:
                found[r["videoId"]] = self.song_version(_track(r).to_dict())
            except Exception as e:  # noqa: BLE001 - one lookup failing leaves that video as it is
                logger.warning("no song looked up for trending video %s: %s", r["videoId"], type(e).__name__)

        if videos:
            pool = ThreadPoolExecutor(max_workers=6, thread_name_prefix="ytm-trending")
            jobs, deadline = [pool.submit(look, r) for r in videos], time.monotonic() + budget
            pool.shutdown(wait=False)

        def songs() -> tuple[list[Track], bool]:
            if videos:
                wait(jobs, timeout=max(0.0, deadline - time.monotonic()))
            now, out = dict(found), []  # late lookups are still writing to `found`
            for r in rows:
                song = now.get(r["videoId"])
                if song or r["videoId"] not in now or not UPLOAD_TITLE.search(r.get("title") or ""):
                    out.append(Track.from_dict(song) if song else _item(r))
            return [t for t in out if t], len(now) == len({r["videoId"] for r in videos})
        return songs

    def catalog(self, patient: bool = False) -> list[dict]:
        """YouTube Music's public catalog, the same for everyone and signed out: what is trending, new albums and
        singles, two mood rows and the charts. A new listener's Discover is built from these until Genius has
        their plays. Five paced calls, cached for 3 hours; a part that fails is left out, the rest still shows.
        patient: nobody is waiting, so take the time to look every trending song up."""
        def part(key, fn):
            failed = self._failed_parts.get(key)
            if failed and time.monotonic() - failed < CATALOG_RETRY:
                return None  # failed a moment ago: don't spend another paced call on it every feed build
            try:
                got = self._cached(("catalog", key), CATALOG_TTL, fn, cache_if=_count)
                if not _count(got):  # nothing in it: ask again soon, not in three hours
                    self._failed_parts[key] = time.monotonic()
                return got
            except Exception:
                logger.exception("YouTube Music catalog part %s unavailable", key)
                self._failed_parts[key] = time.monotonic()
                return None

        shelves = []
        api = self.api
        with ThreadPoolExecutor(max_workers=5, thread_name_prefix="ytm-catalog") as pool:  # side by side, still paced
            asked = {k: pool.submit(part, k, fn) for k, fn in
                     (("moods", api.get_mood_categories), ("explore", api.get_explore), ("charts", api.get_charts))}
            moods = (asked["moods"].result() or {}).get("Moods & moments") or []
            picked = [m for name in MOODS for m in moods
                      if isinstance(m, dict) and m.get("title") == name and m.get("params")][:2]
            mood_jobs = [pool.submit(part, ("mood", m["params"]), lambda p=m["params"]: api.get_mood_playlists(p))
                         for m in picked]
            explore, charts = asked["explore"].result() or {}, asked["charts"].result() or {}
            # Trending is music videos (OMV) by nature; podcast episodes and other non-music rows are left out.
            trending = self._songs_for_videos([r for r in (explore.get("trending") or {}).get("items") or []
                                               if isinstance(r, dict) and r.get("videoId")
                                               and r.get("videoType") in TRENDING_TYPES],
                                              VERSION_PATIENCE if patient else VERSION_BUDGET)
        new = [t for t in (_item(r) for r in explore.get("new_releases") or []) if t]
        if new:
            shelves.append({"id": "catalog-new", "title": "New albums and singles", "items": new})
        for m, job in zip(picked, mood_jobs, strict=True):
            rows = job.result() or []
            items = [t for t in (_item(r) for r in rows[:SHELF_ITEMS]) if t]
            if items:
                shelves.append({"id": f"catalog-mood-{norm(m['title']).replace(' ', '-')}", "title": m["title"],
                                "items": items})
        # Signed out with no country, YouTube Music answers with the global charts: 2 chart playlists and its top
        # artists (2026-12-08); a country adds genre charts.
        rows = (charts.get("videos") or []) + (charts.get("genres") or []) + (charts.get("artists") or [])
        lists = [t for t in (_item(r) for r in rows) if t]
        if lists:
            shelves.append({"id": "catalog-charts", "title": "Charts",
                            "subtitle": "The world's most played on YouTube Music", "items": lists[:SHELF_ITEMS]})
        songs, complete = trending()  # asked first, read last: the lookups ran beside the mood rows
        if songs:
            shelves.insert(0, {"id": "catalog-trending", "title": "Trending now", "items": songs, "partial": not complete})
        return shelves

    def _watch1(self, video_id: str) -> dict:
        """Shared single-track watch playlist payload used by both `lyrics()` and `song_row()`."""
        return self._cached(
            ("watch1", video_id),
            3600,
            lambda: self.api.get_watch_playlist(videoId=video_id, limit=1),
            cache_if=lambda v: isinstance(v, dict) and bool(v.get("tracks")),
        )

    def lyrics(self, video_id: str) -> dict | None:
        """YouTube Music's own lyrics (often Musixmatch): timed when the mobile client has timings, else plain."""
        def fetch():
            watch = self._watch1(video_id) or {}
            bid = watch.get("lyrics") if isinstance(watch, dict) else None
            if not bid:
                return None
            self._pace()
            return self._call_get_lyrics(bid)

        res = self._cached(("lyrics", video_id), 3600, fetch, pace=False)
        if not res or not res.get("lyrics"):
            return None
        source = (res.get("source") or "YouTube Music").removeprefix("Source: ")
        if res.get("hasTimestamps"):
            lines = [{"t": round(ln.start_time / 1000, 3), "text": ln.text} for ln in res["lyrics"]]
            return {"synced": True, "source": source, "lines": lines}
        return {"synced": False, "source": source,
                "lines": [{"t": None, "text": ln.strip()} for ln in res["lyrics"].strip("\n").splitlines()]}

    def song_row(self, video_id: str) -> dict:
        """Keep every credited channel available to privacy checks, including featured artists."""
        try:
            res = self._watch1(video_id)
            tracks = res.get("tracks") if isinstance(res, dict) else None
            t = tracks[0] if tracks and isinstance(tracks[0], dict) else None
        except Exception as e:
            if _is_upstream_error(e):
                raise
            raise LookupError(f"YouTube Music has no track with id {video_id} ({type(e).__name__})") from e
        if not t:
            raise LookupError(f"YouTube Music has no track with id {video_id}")
        if t.get("videoId") != video_id:
            raise LookupError("YouTube Music returned another track")
        return t

    def song(self, video_id: str) -> Track:
        return _track(self.song_row(video_id))

    def match(self, want: Track) -> Track | None:
        """YTM search results vary between calls, so try a second, cleaner query before giving up."""
        lead = SPLIT_ARTISTS.split(readable(want.artists[0]))[0].strip() if want.artists else ""
        q1 = f"{want.artist} {want.title}"
        q2 = f"{lead} {norm(want.title)}"
        queries = (q1,) if q2.casefold().split() == q1.casefold().split() else (q1, q2)
        for query in queries:
            hit = best(want, self.search(query, limit=5))
            if hit:
                hit.spotify_id = want.spotify_id
                return hit
        return None

    def meta(self, t: Track) -> dict:
        """Tags for a download: album/year/track number/cover from the YTM album when there is one."""
        m = {"title": t.title, "artist": t.artist, "album": t.album, "cover_url": t.cover,
             "comment": " ".join(x for x in (f"ytm:{t.video_id}", t.spotify_id and f"spotify:{t.spotify_id}") if x)}
        if not t.album_id:
            return m
        a = self.album(t.album_id) or {}
        tracks = [x for x in (a.get("tracks") or []) if isinstance(x, dict)]
        pos = next((x.get("trackNumber") for x in tracks if x.get("videoId") == t.video_id), None)
        pos = pos or next((x.get("trackNumber") for x in tracks if norm(t.title) and norm(x.get("title") or "") == norm(t.title)), None)
        thumbs = a.get("thumbnails") or []
        cover = (thumbs[-1].get("url") if thumbs and isinstance(thumbs[-1], dict) else None) or t.cover
        m.update(album=a.get("title") or t.album, year=a.get("year"), track=pos, total=len(tracks) or None,
                 album_artist=", ".join(x["name"] for x in a.get("artists") or [] if isinstance(x, dict) and x.get("name")) or t.artist,
                 cover_url=cover)
        return m


def _secs(length) -> int | None:
    if not length or not isinstance(length, str):
        return None
    total = 0
    try:
        for part in length.split(":"):
            total = total * 60 + int(part)
    except ValueError:
        return None
    return total
