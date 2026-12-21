"""YouTube Music catalog, unauthenticated (no account, no cookies)."""
import inspect
import logging
import os
import random
import re
import string
import threading
import time

import requests

from . import config
from .http_pool import TTLCache, thread_session
from .match import SPLIT_ARTISTS, best, clean_title, norm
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
        return thread_session(self._pool_name, cookies=False).request(method, url, **kwargs)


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
SHELF_ITEMS = 12
MOODS = ("Feel good", "Chill", "Energize", "Focus", "Commute", "Workout")  # YouTube Music's own mood names, in order
_SEARCH_KEYS = frozenset({"search", "all", "albums", "artists"})


def is_audio(row: dict) -> bool:
    """A watch-playlist row is an audio version. Rows with no videoType (older shapes) are kept."""
    vt = row.get("videoType")
    return vt is None or vt in AUDIO_TYPES


def cover_url(thumbs: list | None, size: int = 544) -> str | None:
    """Largest thumbnail, re-sized and forced to JPEG (`-rj`): iOS 13 can't decode WebP."""
    if not thumbs:
        return None
    url = thumbs[-1].get("url") if isinstance(thumbs[-1], dict) else None
    if not url:
        return None
    if re.search(r"=w\d+-h\d+", url):
        return re.sub(r"=w\d+-h\d+.*$", f"=w{size}-h{size}-l90-rj", url)
    return url


def _artists(r: dict) -> tuple[list[str], str | None, list[str | None]]:
    arts = [a for a in r.get("artists") or [] if isinstance(a, dict) and a.get("name")]
    ids = [a.get("id") or None for a in arts]
    return [a["name"] for a in arts], next((aid for aid in ids if aid), None), ids


def _track(r: dict, album: dict | None = None) -> Track:
    alb = r.get("album") or {}
    if isinstance(alb, str):  # get_album() tracks carry the album name as a plain string
        alb = {"name": alb}
    elif not isinstance(alb, dict):
        alb = {}
    names, aid, aids = _artists(r)
    return Track(
        title=r.get("title") or "",
        artists=names,
        duration=r.get("duration_seconds") or _secs(r.get("length") or r.get("duration")),
        album=alb.get("name") or (album or {}).get("title"),
        video_id=r.get("videoId"),
        album_id=alb.get("id"),
        cover=cover_url(r.get("thumbnails") or r.get("thumbnail") or (album or {}).get("thumbnails")),
        artist_id=aid,
        artist_ids=aids if any(aids) else [],
    )


_YT_SEARCH_URL = "https://www.youtube.com/youtubei/v1/search?prettyPrint=false"
_YT_WEB_CLIENT = {"clientName": "WEB", "clientVersion": "2.20261201.00.00", "hl": "en", "gl": "US"}


def _yt_video_tracks(payload: object, limit: int) -> list[Track]:
    """Extract playable video tracks (skipping live streams) from YouTube's WEB innertube search payload."""
    out: list[Track] = []
    seen: set[str] = set()
    stack: list[object] = [payload]
    while stack and len(out) < limit:
        cur = stack.pop()
        if isinstance(cur, list):
            for item in reversed(cur):
                stack.append(item)
        elif isinstance(cur, dict):
            vr = cur.get("videoRenderer")
            if isinstance(vr, dict):
                vid = vr.get("videoId")
                length_text = (vr.get("lengthText") or {}).get("simpleText")
                if isinstance(vid, str) and vid and vid not in seen and length_text:
                    title = "".join(r.get("text", "") for r in ((vr.get("title") or {}).get("runs") or []) if isinstance(r, dict)).strip()
                    owner_runs = (vr.get("ownerText") or vr.get("longBylineText") or {}).get("runs") or []
                    owner = "".join(r.get("text", "") for r in owner_runs if isinstance(r, dict)).strip()
                    cid = None
                    for r in owner_runs:
                        if isinstance(r, dict):
                            bid = ((r.get("navigationEndpoint") or {}).get("browseEndpoint") or {}).get("browseId")
                            if isinstance(bid, str) and bid.startswith("UC"):
                                cid = bid
                                break
                    if title:
                        seen.add(vid)
                        thumbs = (vr.get("thumbnail") or {}).get("thumbnails")
                        out.append(Track(
                            title=title,
                            artists=[owner] if owner else [],
                            duration=_secs(length_text),
                            video_id=vid,
                            cover=cover_url(thumbs) or f"https://i.ytimg.com/vi/{vid}/hqdefault.jpg",
                            artist_id=cid,
                            artist_ids=[cid] if cid else [],
                        ))
                continue
            for val in reversed(list(cur.values())):
                if isinstance(val, (dict, list)):
                    stack.append(val)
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
        parts = [a.get("name", "").strip() if isinstance(a, dict) else str(a).strip() for a in author]
        return ", ".join(p for p in parts if p)
    return ""


def _item(r: dict) -> Track | None:
    """A home/feed/search card: song, album, playlist or artist. Anything else is skipped."""
    if not isinstance(r, dict):
        return None
    if r.get("videoId"):
        return _track(r)
    names, aid, aids = _artists(r)
    cover = cover_url(r.get("thumbnails"))
    bid = str(r.get("browseId") or "")
    title = r.get("title") or ""
    if bid.startswith("MPRE"):
        if not title:
            return None
        return Track(title=title, artists=names, album=title, album_id=bid, kind="album",
                     cover=cover, artist_id=aid, artist_ids=aids if any(aids) else [])
    if bid.startswith("UC"):
        return Track(title=title or r.get("artist") or "", kind="artist", artist_id=bid, cover=cover)
    pid = r.get("playlistId") or (bid[2:] if bid.startswith("VL") and len(bid) > 2 else None)
    if pid:
        if not title:
            return None
        sub = r.get("description") or _playlist_author(r) or ", ".join(names)
        return Track(title=title, artists=[sub] if sub else [], kind="playlist",
                     playlist_id=pid, cover=cover)
    return None


def _home_shelves(res: list[dict]) -> list[dict]:
    shelves = []
    for s in res or []:
        if not isinstance(s, dict):
            continue
        items = [t for t in (_item(r) for r in s.get("contents") or []) if t]
        if items:
            shelves.append({"title": s.get("title") or "", "items": items})
    return shelves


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
            shelves = _home_shelves(self.api.get_home(limit=limit))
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

    def _cached(self, key: tuple, ttl: float, fn, *, pace: bool = True, cache_if=None):
        def run():
            if pace:
                self._pace()
            return fn()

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

    def search(self, query: str, limit: int = 10, include_videos: bool = False) -> list[Track]:
        res = self._cached(("search", query, limit), 600, lambda: self.api.search(query, filter="songs", limit=limit))
        songs = [_track(r) for r in res or [] if isinstance(r, dict) and r.get("videoId")][:limit]
        if not include_videos:
            return songs
        videos = self.search_videos(query, limit=limit)
        return _merge_with_videos(query, songs, videos, limit)

    def search_videos(self, query: str, limit: int = 10) -> list[Track]:
        def fetch() -> list[Track]:
            try:
                resp = thread_session("ytm", cookies=False).post(
                    _YT_SEARCH_URL,
                    json={"context": {"client": _YT_WEB_CLIENT}, "query": query},
                    headers={"User-Agent": config.UA},
                    timeout=10,
                    proxies=config.proxies(),
                )
                if resp.status_code == 200:
                    tracks = _yt_video_tracks(resp.json(), limit)
                    if tracks:
                        return tracks
            except (requests.RequestException, ValueError, OSError):
                pass
            res = self.api.search(query, filter="videos", limit=limit)
            return [_track(r) for r in res or [] if isinstance(r, dict) and r.get("videoId")][:limit]

        return self._cached(("yt_videos", query, limit), 600, fetch)

    def search_playlists(self, query: str, limit: int = 10) -> list[Track]:
        res = self._cached(
            ("playlists", query, limit), 600, lambda: self.api.search(query, filter="community_playlists", limit=limit)
        )
        out = [t for t in (_item(r) for r in (res or [])[:limit]) if t and t.playlist_id]
        return out[:limit]

    def search_all(self, query: str, include_videos: bool = False) -> dict[str, list[Track]]:
        """Songs, albums, artists and user playlists from ONE unfiltered search. When `include_videos` is set,
        YouTube video uploads (unreleased tracks, leaks, live versions) are merged and ranked alongside songs."""
        res = self._cached(("all", query), 600, lambda: self.api.search(query))
        out: dict[str, list[Track]] = {"songs": [], "albums": [], "artists": [], "playlists": []}
        seen: set[str] = set()
        kind_map = {"song": "songs", "album": "albums", "artist": "artists", "playlist": "playlists"}
        for r in res or []:
            if not isinstance(r, dict):
                continue
            rt = r.get("resultType")
            kind = kind_map.get(rt)
            if kind == "artists" and not r.get("browseId") and r.get("artists"):  # the top-result card
                first = r["artists"][0]
                if isinstance(first, dict):
                    r = {**r, "browseId": first.get("id"), "artist": first.get("name")}
            t = _item(r) if kind else None
            ident = t and (t.video_id or t.album_id or t.artist_id or t.playlist_id)
            if not t or not ident or ident in seen or (kind == "songs" and not t.video_id):
                continue
            seen.add(ident)
            if kind == "artists":
                t.title = r.get("artist") or t.title
            out[kind].append(t)
        if include_videos:
            videos = self.search_videos(query, limit=12)
            out["songs"] = _merge_with_videos(query, out["songs"], videos, max(len(out["songs"]) + len(videos), 12))
        return out

    def search_albums(self, query: str, limit: int = 10) -> list[Track]:
        res = self._cached(("albums", query, limit), 600, lambda: self.api.search(query, filter="albums", limit=limit))
        return [t for t in (_item(r) for r in (res or [])[:limit]) if t]

    def search_artists(self, query: str, limit: int = 10) -> list[Track]:
        res = self._cached(("artists", query, limit), 600, lambda: self.api.search(query, filter="artists", limit=limit))
        out = []
        for r in (res or [])[:limit]:
            if isinstance(r, dict) and r.get("browseId"):
                out.append(Track(title=r.get("artist") or r.get("title") or "", kind="artist",
                                 artist_id=r["browseId"], cover=cover_url(r.get("thumbnails"))))
        return out

    def album(self, browse_id: str) -> dict:
        return self._cached(("album", browse_id), 3600, lambda: self.api.get_album(browse_id))

    def album_tracks(self, browse_id: str) -> list[Track]:
        a = self.album(browse_id) or {}
        tracks = [_track(t, a) for t in (a.get("tracks") or []) if isinstance(t, dict) and t.get("videoId")]
        for t in tracks:
            t.album_id = browse_id
            t.album = t.album or a.get("title")
        return tracks

    def playlist_tracks(self, playlist_id: str, limit: int = 100) -> tuple[dict, list[Track]]:
        p = self._cached(("playlist", playlist_id, limit), 1800, lambda: self.api.get_playlist(playlist_id, limit=limit))
        return p, [_track(t) for t in p.get("tracks") or [] if isinstance(t, dict) and t.get("videoId")]

    def artist(self, channel_id: str) -> dict:
        return self._cached(("artist", channel_id), 3600, lambda: self.api.get_artist(channel_id))

    def radio(self, video_id: str, limit: int = 25) -> list[Track]:
        """Song radio, audio versions only. YouTube Music builds a music video's radio from music videos (measured:
        an OMV seed gave 50/50 OMV, its album track 50/50 audio), so a video seed is swapped for its album track
        first, and any video left over is dropped."""
        def fetch(vid):
            return self._cached(("radio", vid, limit), 1800,
                                lambda: self.api.get_watch_playlist(videoId=vid, radio=True, limit=limit))
        rows = (fetch(video_id) or {}).get("tracks") or []
        seed = rows[0] if rows and isinstance(rows[0], dict) and rows[0].get("videoId") == video_id else None
        if seed and not is_audio(seed):
            try:
                song = self.song_version(_track(seed).to_dict())
            except Exception:
                logger.exception("no audio version for %s; its radio keeps only audio rows", video_id)
                song = None
            if song and song.get("video_id") and song["video_id"] != video_id:
                rows = (fetch(song["video_id"]) or {}).get("tracks") or rows
        return [_track(t) for t in rows if isinstance(t, dict) and t.get("videoId") and is_audio(t)]

    def artist_radio(self, playlist_id: str, limit: int = 25) -> list[Track]:
        """An artist's radio (`radioId`, RDEM...): led by that artist, mixed with the artists around them."""
        res = self._cached(("artist_radio", playlist_id, limit), 1800,
                           lambda: self.api.get_watch_playlist(playlistId=playlist_id, limit=limit))
        return [_track(t) for t in (res or {}).get("tracks") or [] if isinstance(t, dict) and t.get("videoId") and is_audio(t)]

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
        return _home_shelves(self._cached(("home", limit), 1800, lambda: self.api.get_home(limit=limit)))

    def catalog(self) -> list[dict]:
        """YouTube Music's public catalog, the same for everyone and signed out: what is trending, new albums and
        singles, two mood rows and the charts. A new listener's Discover is built from these until Genius has
        their plays. Five paced calls, cached for 3 hours; a part that fails is left out, the rest still shows."""
        def part(key, fn):
            failed = self._failed_parts.get(key)
            if failed and time.monotonic() - failed < CATALOG_RETRY:
                return None  # failed a moment ago: don't spend another paced call on it every feed build
            try:
                return self._cached(("catalog", key), CATALOG_TTL, fn)
            except Exception:
                logger.exception("YouTube Music catalog part %s unavailable", key)
                self._failed_parts[key] = time.monotonic()
                return None

        shelves = []
        explore = part("explore", self.api.get_explore) or {}
        # Trending is music videos (OMV) by nature; podcast episodes and other non-music rows are left out.
        trending = [t for t in (_item(r) for r in (explore.get("trending") or {}).get("items") or []
                                if isinstance(r, dict) and r.get("videoType") in TRENDING_TYPES) if t]
        if trending:
            shelves.append({"id": "catalog-trending", "title": "Trending now", "items": trending})
        new = [t for t in (_item(r) for r in explore.get("new_releases") or []) if t]
        if new:
            shelves.append({"id": "catalog-new", "title": "New albums and singles", "items": new})
        moods = (part("moods", self.api.get_mood_categories) or {}).get("Moods & moments") or []
        picked = [m for name in MOODS for m in moods if isinstance(m, dict) and m.get("title") == name and m.get("params")][:2]
        for m in picked:
            rows = part(("mood", m["params"]), lambda p=m["params"]: self.api.get_mood_playlists(p)) or []
            items = [t for t in (_item(r) for r in rows[:SHELF_ITEMS]) if t]
            if items:
                shelves.append({"id": f"catalog-mood-{norm(m['title']).replace(' ', '-')}", "title": m["title"],
                                "items": items})
        charts = part("charts", self.api.get_charts) or {}
        # Signed out with no country, YouTube Music answers with the global charts: 2 chart playlists and its top
        # artists (2026-12-08); a country adds genre charts.
        rows = (charts.get("videos") or []) + (charts.get("genres") or []) + (charts.get("artists") or [])
        lists = [t for t in (_item(r) for r in rows) if t]
        if lists:
            shelves.append({"id": "catalog-charts", "title": "Charts", "items": lists[:SHELF_ITEMS]})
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
        lead = SPLIT_ARTISTS.split(want.artists[0])[0].strip() if want.artists else ""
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
