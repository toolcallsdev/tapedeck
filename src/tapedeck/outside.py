"""Other services' recommenders, used anonymously: Spotify's song radio and SoundCloud's related tracks.

tapedeck doesn't try to out-recommend services that train on millions of listeners. It asks each one "what goes
after this song?" and ranks the answers with your own history (service.autoplay, genius.build). No account, no
cookies, nothing about you is sent: only the seed song's title and artist, the same as a search.

- Spotify: the public embed page hands every visitor a short-lived anonymous token. With it, the web player's own
  search (`pathfinder searchTracks`) finds the song, and `inspiredby-mix seed_to_playlist` returns its "Song Radio"
  playlist, read through the embed page like any public playlist (50 songs). The Web API's /recommendations is
  closed to new apps (Nov 2024) and its search answers this token with 429, so neither is used. (Probed 2026-11-20.)
- SoundCloud: the site's public client_id opens `api-v2` search and `/tracks/{id}/related`.

Every failure is logged and returns [], so autoplay and the feed carry on with YouTube Music alone.
Audio never comes from here: each song is matched to its YouTube Music audio track before it can play.
"""
import copy
import logging
import re
import threading
import time
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor

import requests

from . import config, covers, spotify
from .health import SourceHealth
from .http_pool import TTLCache, thread_session
from .match import best
from .models import Track

logger = logging.getLogger("tapedeck")
TIMEOUT = 10
# How much each service's vote counts. Spotify's billion-dollar co-listening radio leads consensus;
# SoundCloud's related tracks mix in fan re-uploads, so it counts less.
SOURCE_WEIGHT = {"spotify": 1.35, "youtube": 1.0, "soundcloud": 0.6}
# A song's radio on Spotify and its related tracks on SoundCloud change slowly, and asking again costs 3-5 requests
# (1-2 s) on every autoplay and feed build. Persisted in SQLite for 7 days so restarts stay warm.
CACHE_TTL = 6 * 3600
DISK_CACHE_TTL = 7 * 86400
CACHE_MAX = 500


def _artists(names: str) -> list[str]:
    """Spotify playlist rows credit "A, B, C" in one string; the first name leads."""
    return [a.strip() for a in (names or "").split(",") if a.strip()]


class _Http:
    def __init__(self, session: requests.Session | None = None, pool_name: str = "outside"):
        self._session = session
        self._pool_name = pool_name

    @property
    def s(self) -> requests.Session:
        return self._session if self._session is not None else thread_session(self._pool_name, cookies=False)

    @s.setter
    def s(self, value: requests.Session | None) -> None:
        self._session = value

    def get(self, url: str, **kw) -> requests.Response:
        headers = {"User-Agent": config.UA, **kw.pop("headers", {})}
        kw.setdefault("timeout", TIMEOUT)
        return self.s.get(url, headers=headers, proxies=config.proxies(), **kw)

    def post(self, url: str, **kw) -> requests.Response:
        headers = {"User-Agent": config.UA, **kw.pop("headers", {})}
        kw.setdefault("timeout", TIMEOUT)
        return self.s.post(url, headers=headers, proxies=config.proxies(), **kw)


class SpotifyRadio(_Http):
    name = "spotify"
    EMBED = "https://open.spotify.com/embed/track/4uLU6hMCjMI75M1A2tKUQC"  # any public track page carries the token
    HOME = "https://open.spotify.com/"
    CDN = "https://open.spotifycdn.com/cdn/build/web-player/"
    QUERY = "https://api-partner.spotify.com/pathfinder/v2/query"
    RADIO = "https://spclient.wg.spotify.com/inspiredby-mix/v2/seed_to_playlist/{}?response-format=json"

    def __init__(self, session=None):
        super().__init__(session, pool_name="spotify")
        self._lock = threading.Lock()
        self._hash_lock = threading.Lock()
        self._token: tuple[str | None, float] = (None, 0.0)
        self._hashes: dict[str, str] = {}

    def token(self) -> str:
        with self._lock:
            tok, expires_ms = self._token
            if tok and time.time() * 1000 < expires_ms - 60_000:
                return tok
            r = self.get(self.EMBED)
            r.raise_for_status()
            html = r.text
            m = re.search(r'"accessToken":"([^"]+)"', html)
            e = re.search(r'"accessTokenExpirationTimestampMs":(\d+)', html)
            if not m:
                raise ValueError("the Spotify embed page carries no anonymous token any more")
            self._token = (m.group(1), float(e.group(1)) if e else time.time() * 1000 + 600_000)
            return m.group(1)

    def _invalidate_token(self, bad_token: str) -> None:
        with self._lock:
            if self._token[0] == bad_token:
                self._token = (None, 0.0)

    def _op_hash(self, op_name: str, fresh: bool = False, *, prev: str | None = None) -> str:
        """Persisted-query hash of a Spotify WebPlayer search operation (`searchTracks`, `searchDesktop`).
        Changes with web player releases, so it is read from the player's own code: main bundle -> chunk name hash
        -> `xpui-routes-search` chunk (capturing both hashes in a single fetch)."""
        cached = self._hashes.get(op_name)
        if cached and not fresh:
            return cached
        with self._hash_lock:
            cached = self._hashes.get(op_name)
            if cached and (not fresh or (prev is not None and cached != prev)):
                return cached
            home_r = self.get(self.HOME)
            home_r.raise_for_status()
            home = home_r.text
            for js in re.findall(r'https://open\.spotifycdn\.com/cdn/build/web-player/web-player\.[0-9a-f]+\.js', home):
                main_r = self.get(js)
                if not main_r.ok:
                    continue
                main = main_r.text
                cid = re.search(r'(\d+):"xpui-routes-search"', main)
                if not cid:
                    continue
                for h in re.findall(rf'{cid.group(1)}:"([0-9a-f]{{8}})"', main):  # a JS and a CSS chunk share the id
                    chunk = self.get(f"{self.CDN}xpui-routes-search.{h}.js")
                    if not chunk.ok:
                        continue
                    found: dict[str, str] = {}
                    for op in ("searchTracks", "searchDesktop"):
                        m = re.search(rf'"{op}","query","([0-9a-f]{{64}})"', chunk.text)
                        if m:
                            found[op] = m.group(1)
                    if found:
                        self._hashes.update(found)
                    if op_name in found:
                        return found[op_name]
            raise ValueError(f"couldn't find Spotify's {op_name} query in the web player code")

    def search_hash(self, fresh: bool = False, *, prev: str | None = None) -> str:
        return self._op_hash("searchTracks", fresh=fresh, prev=prev)

    def _query(self, op_name: str, variables: dict) -> dict:
        def body(h: str) -> dict:
            return {
                "operationName": op_name,
                "variables": variables,
                "extensions": {"persistedQuery": {"version": 1, "sha256Hash": h}},
            }

        tok = self.token()
        h = self._op_hash(op_name)
        r = self.post(self.QUERY, json=body(h), headers={"Authorization": f"Bearer {tok}", "app-platform": "WebPlayer"})
        if r.status_code == 401:  # token revoked early
            self._invalidate_token(tok)
            tok = self.token()
            r = self.post(self.QUERY, json=body(h), headers={"Authorization": f"Bearer {tok}", "app-platform": "WebPlayer"})
        stale = r.status_code in (400, 412) or (r.ok and "PersistedQueryNotFound" in r.text)
        if stale:  # "Invalid query hash": a new web player release; read it again once
            h = self._op_hash(op_name, fresh=True, prev=h)
            r = self.post(self.QUERY, json=body(h), headers={"Authorization": f"Bearer {tok}", "app-platform": "WebPlayer"})
        r.raise_for_status()
        return r.json()

    def _search_pairs(self, query: str, limit: int = 5) -> list[tuple[Track, str | None]]:
        data = self._query("searchTracks", {
            "searchTerm": query, "offset": 0, "limit": limit, "numberOfTopResults": limit,
            "includeAudiobooks": False, "includePreReleases": False,
        })
        return parse_search_with_artists(data)

    def search_catalog(self, query: str, limit: int = 12) -> dict[str, list[Track]]:
        """Anonymous Spotify WebPlayer catalog search returning songs, albums, artists, and playlists."""
        data = self._query("searchDesktop", {
            "searchTerm": query,
            "offset": 0,
            "limit": limit,
            "numberOfTopResults": limit,
            "includeAudiobooks": False,
            "includeArtistHasConcertsField": False,
            "includePreReleases": False,
            "includeAuthors": False,
        })
        return parse_search_catalog(data)

    def search(self, query: str, limit: int = 5) -> list[Track]:
        return [t for t, _ in self._search_pairs(query, limit)]

    def radio(self, seed_uri: str) -> list[Track]:
        """Spotify's radio for a song (`spotify:track:…`) or an artist (`spotify:artist:…`): 50 songs."""
        tok = self.token()
        r = self.get(self.RADIO.format(seed_uri), headers={"Authorization": f"Bearer {tok}"})
        if r.status_code == 401:
            self._invalidate_token(tok)
            tok = self.token()
            r = self.get(self.RADIO.format(seed_uri), headers={"Authorization": f"Bearer {tok}"})
        r.raise_for_status()
        uri = next((i.get("uri") for i in (r.json().get("mediaItems") or []) if isinstance(i, dict) and i.get("uri")), None)
        if not uri:
            return []
        pid = uri.rsplit(":", 1)[-1]
        embed_r = self.get(f"https://open.spotify.com/embed/playlist/{pid}")
        embed_r.raise_for_status()
        _, tracks, _ = spotify.parse_embed(embed_r.text)
        for t in tracks:
            t.artists = _artists(t.artists[0]) if t.artists else []
        return [t for t in tracks if f"spotify:track:{t.spotify_id}" != seed_uri]

    def _find_with_artist(self, seed: Track) -> tuple[Track | None, str | None]:
        pairs = self._search_pairs(f"{seed.artist} {seed.title}")
        hit = best(seed, [t for t, _ in pairs])
        if not hit:
            return None, None
        return hit, next((artist for t, artist in pairs if t is hit), None)

    def _find(self, seed: Track) -> Track | None:
        return self._find_with_artist(seed)[0]

    def similar(self, seed: Track) -> list[Track]:
        hit, _ = self._find_with_artist(seed)
        return self.radio(f"spotify:track:{hit.spotify_id}") if hit and hit.spotify_id else []

    def artist_meta(self, spotify_artist_id: str) -> tuple[str | None, str | None]:
        """Best-effort canonical artist name & portrait from Spotify's public artist embed page."""
        if not _SPOTIFY_ID_RE.fullmatch(spotify_artist_id):
            return None, None
        try:
            r = self.get(f"https://open.spotify.com/embed/artist/{spotify_artist_id}")
            if not r.ok:
                return None, None
            m = spotify.NEXT_DATA.search(r.text)
            if not m:
                return None, None
            import json
            entity = (((json.loads(m.group(1)).get("props") or {}).get("pageProps") or {}).get("state") or {}).get("data", {}).get("entity") or {}
            name = entity.get("name") or entity.get("title")
            imgs = ((entity.get("visualIdentity") or {}).get("image") or [])
            cover = _pick_cover(imgs)
            return (name if isinstance(name, str) and name.strip() else None), cover
        except Exception:  # noqa: BLE001 - best-effort enrichment
            return None, None

    def artist_similar(self, seed: Track) -> list[Track]:
        """The radio of the seed song's lead artist: that artist with the artists Spotify's listeners pair them with."""
        _, artist = self._find_with_artist(seed)
        return self.radio(artist) if artist else []


_SPOTIFY_ID_RE = re.compile(r"^[A-Za-z0-9]{22}$")


def _pick_cover(sources) -> str | None:
    if not isinstance(sources, list):
        return None
    valid = [
        s for s in sources
        if isinstance(s, dict) and isinstance(s.get("url"), str) and covers.COVER_HOSTS.match(s["url"])
    ]
    if not valid:
        return None
    medium = [s for s in valid if isinstance(s.get("width"), int) and 200 <= s["width"] <= 640]
    chosen = medium[0] if medium else valid[0]
    return chosen["url"]


def parse_search_with_artists(data: dict) -> list[tuple[Track, str | None]]:
    out: list[tuple[Track, str | None]] = []
    for i in (((data.get("data") or {}).get("searchV2") or {}).get("tracksV2") or {}).get("items") or []:
        d = ((i or {}).get("item") or {}).get("data") or {}
        if not isinstance(d, dict):
            continue
        uri, name = d.get("uri") or "", d.get("name")
        if not name or not isinstance(uri, str) or not uri.startswith("spotify:track:"):
            continue
        ms = (d.get("duration") or {}).get("totalMilliseconds")
        artist_items = [a for a in ((d.get("artists") or {}).get("items") or []) if isinstance(a, dict)]
        artists = [(a.get("profile") or {}).get("name") for a in artist_items if (a.get("profile") or {}).get("name")]
        lead_uri = next((a.get("uri") for a in artist_items
                         if isinstance(a.get("uri"), str) and a["uri"].startswith("spotify:artist:")), None)
        alb = d.get("albumOfTrack") or {}
        cover = _pick_cover((alb.get("coverArt") or {}).get("sources")) if isinstance(alb, dict) else None
        out.append((Track(title=name, spotify_id=uri.rsplit(":", 1)[-1], artists=artists,
                          album=alb.get("name") if isinstance(alb, dict) else None,
                          cover=cover,
                          duration=round(ms / 1000) if ms else None), lead_uri))
    return out


def parse_search(data: dict) -> list[Track]:
    return [t for t, _ in parse_search_with_artists(data)]


def parse_search_catalog(data: dict) -> dict[str, list[Track]]:
    """Parse Spotify WebPlayer `searchDesktop` payload into songs, albums, artists, and playlists."""
    sv2 = ((data.get("data") or {}).get("searchV2") or {}) if isinstance(data, dict) else {}
    songs = parse_search(data)

    albums: list[Track] = []
    for item in ((sv2.get("albumsV2") or {}).get("items") or []):
        d = (item or {}).get("data") or {}
        if not isinstance(d, dict):
            continue
        uri, name = d.get("uri") or "", d.get("name")
        if not name or not isinstance(uri, str) or not uri.startswith("spotify:album:"):
            continue
        sid = uri.rsplit(":", 1)[-1]
        if not _SPOTIFY_ID_RE.fullmatch(sid):
            continue
        artists = [
            (a.get("profile") or {}).get("name")
            for a in ((d.get("artists") or {}).get("items") or [])
            if isinstance(a, dict) and (a.get("profile") or {}).get("name")
        ]
        cover = _pick_cover((d.get("coverArt") or {}).get("sources"))
        albums.append(Track(title=name, artists=artists, album=name, album_id=f"spotify:album:{sid}",
                            cover=cover, kind="album"))

    artists: list[Track] = []
    for item in ((sv2.get("artists") or {}).get("items") or []):
        d = (item or {}).get("data") or {}
        if not isinstance(d, dict):
            continue
        uri = d.get("uri") or ""
        name = (d.get("profile") or {}).get("name")
        if not name or not isinstance(uri, str) or not uri.startswith("spotify:artist:"):
            continue
        sid = uri.rsplit(":", 1)[-1]
        if not _SPOTIFY_ID_RE.fullmatch(sid):
            continue
        cover = _pick_cover(((d.get("visuals") or {}).get("avatarImage") or {}).get("sources"))
        artists.append(Track(title=name, artists=[], artist_id=f"spotify:artist:{sid}", cover=cover, kind="artist"))

    playlists: list[Track] = []
    for item in ((sv2.get("playlists") or {}).get("items") or []):
        d = (item or {}).get("data") or {}
        if not isinstance(d, dict):
            continue
        uri, name = d.get("uri") or "", d.get("name")
        if not name or not isinstance(uri, str) or ":playlist:" not in uri:
            continue
        sid = uri.rsplit(":", 1)[-1]
        if not _SPOTIFY_ID_RE.fullmatch(sid):
            continue
        owner = ((d.get("ownerV2") or {}).get("data") or {}).get("name")
        img_items = ((d.get("images") or {}).get("items") or [])
        cover = _pick_cover((img_items[0] or {}).get("sources")) if img_items and isinstance(img_items[0], dict) else None
        playlists.append(Track(title=name, artists=[owner] if isinstance(owner, str) and owner else [],
                               playlist_id=f"spotify:playlist:{sid}", cover=cover, kind="playlist"))

    return {"songs": songs, "albums": albums, "artists": artists, "playlists": playlists}


class SoundCloudRelated(_Http):
    name = "soundcloud"
    HOME = "https://soundcloud.com/"
    API = "https://api-v2.soundcloud.com"

    def __init__(self, session=None):
        super().__init__(session, pool_name="soundcloud")
        self._lock = threading.Lock()
        self._cid: str | None = None

    def client_id(self, fresh: bool = False, *, prev: str | None = None) -> str:
        with self._lock:
            if self._cid and (not fresh or (prev is not None and self._cid != prev)):
                return self._cid
            home_r = self.get(self.HOME)
            home_r.raise_for_status()
            home = home_r.text
            for js in reversed(re.findall(r'https://a-v2\.sndcdn\.com/assets/[^"]+\.js', home)):  # it's in a late one
                js_r = self.get(js)
                if not js_r.ok:
                    continue
                m = re.search(r'client_id:"([A-Za-z0-9]{20,40})"', js_r.text)
                if m:
                    self._cid = m.group(1)
                    return self._cid
            raise ValueError("couldn't find SoundCloud's public client_id")

    def _api(self, path: str, **params) -> dict:
        cid = self.client_id()
        r = self.get(f"{self.API}{path}", params={**params, "client_id": cid})
        if r.status_code in (401, 403):  # the public id rotates
            cid2 = self.client_id(fresh=True, prev=cid)
            r = self.get(f"{self.API}{path}", params={**params, "client_id": cid2})
        r.raise_for_status()
        return r.json()

    def similar(self, seed: Track) -> list[Track]:
        found = [(parse_sc(t), t.get("id")) for t in self._api("/search/tracks", q=f"{seed.artist} {seed.title}",
                                                              limit=5).get("collection") or [] if isinstance(t, dict)]
        hit = best(seed, [t for t, _ in found])
        sid = next((i for t, i in found if t is hit), None)
        if not sid:
            return []
        return [parse_sc(t) for t in self._api(f"/tracks/{sid}/related", limit=30).get("collection") or []
                if isinstance(t, dict) and t.get("title")]


def parse_sc(t: dict) -> Track:
    """SoundCloud credits the label's artist in publisher_metadata; fan uploads only have "Artist - Title"."""
    title, artist = t.get("title") or "", (t.get("publisher_metadata") or {}).get("artist")
    if not artist and " - " in title:
        artist, title = (s.strip() for s in title.split(" - ", 1))
    artist = artist or (t.get("user") or {}).get("username") or ""
    ms = t.get("full_duration") or t.get("duration")
    return Track(title=title, artists=_artists(artist), duration=round(ms / 1000) if ms else None)


class Sources:
    """Asks every outside service at once; one that fails or is slow just doesn't vote."""

    def __init__(self, sources=None, budget: float = 12.0, ttl: float = CACHE_TTL,
                 db_get=None, db_set=None, disk_ttl: float = DISK_CACHE_TTL):
        self.sources = sources if sources is not None else [SpotifyRadio(), SoundCloudRelated()]
        self.budget, self.ttl, self.disk_ttl = budget, ttl, disk_ttl
        self._db_get = db_get
        self._db_set = db_set
        # Per-provider pools isolate slow/stalling providers (e.g. SoundCloud 403 scraping) from fast ones (Spotify).
        self._pools_lock = threading.Lock()
        self._closed = False
        self._pools: dict[str, ThreadPoolExecutor] = {
            s.name: ThreadPoolExecutor(max_workers=4, thread_name_prefix=f"outside-{s.name}") for s in self.sources
        }
        self.health = SourceHealth()
        self._cache = TTLCache(max_size=CACHE_MAX, clock=lambda: time.monotonic())
        self._lock = self._cache._lock

    def off_disk(self, keep: Callable[[Callable[[], None]], None]) -> "Sources":
        """The same services, pools and answers in memory, but what is asked here is written to the disk cache only when
        `keep(write)`, called at that moment, does so."""
        twin, write = copy.copy(self), self._db_set
        if write is not None:
            twin._db_set = lambda key, answer: keep(lambda: write(key, answer))
        return twin

    def close(self) -> None:
        """Shut down per-provider thread pools when replacing or closing this Sources instance."""
        with self._pools_lock:
            self._closed = True
            pools = list(self._pools.values())
            self._pools.clear()
        for pool in pools:
            pool.shutdown(wait=False, cancel_futures=True)

    def clear_cache(self) -> None:
        self._cache.clear()

    def similar(self, seed: dict, only: str | None = None) -> dict[str, list[dict]]:
        """Songs like this song, from every service, or from `only` one: whoever reads just that one waits for no other."""
        return self._ask(seed, "similar", only)

    def artist_similar(self, seed: dict) -> dict[str, list[dict]]:
        """Songs for an artist mix seeded by this song's artist, from the services that have artist radio."""
        return self._ask(seed, "artist_similar")

    def search_catalog(self, query: str, limit: int = 12) -> dict[str, list[Track]]:
        """Search Spotify's public catalog anonymously (songs, albums, artists, playlists)."""
        sp = next((s for s in self.sources if hasattr(s, "search_catalog")), None)
        if sp is None:
            return {"songs": [], "albums": [], "artists": [], "playlists": []}
        k = ("catalog", query.casefold().strip(), int(limit))
        return self._cache.get_or_load(
            k,
            300.0,
            lambda: sp.search_catalog(query, limit=limit),
            cache_if=lambda res: any(res.values()),
            copy=lambda res: {kind: [Track.from_dict(t.to_dict()) for t in items] for kind, items in res.items()},
        )

    def artist_radio_by_id(self, spotify_artist_id: str) -> list[Track]:
        """Spotify artist radio directly by Spotify artist ID (used when opening `spotify:artist:<id>`)."""
        sp = next((s for s in self.sources if hasattr(s, "radio")), None)
        if sp is None or not _SPOTIFY_ID_RE.fullmatch(spotify_artist_id):
            return []
        k = ("artist_radio_id", spotify_artist_id)
        disk_key = f"artist_radio_id|{spotify_artist_id}"

        def load() -> list[dict]:
            if self._db_get is not None:
                try:
                    cached = self._db_get(disk_key, self.disk_ttl)
                    if cached and isinstance(cached.get("spotify"), list):
                        return cached["spotify"]
                except Exception as e:  # noqa: BLE001
                    logger.warning("outside disk cache read failed: %s", e)
            tracks = [t.to_dict() for t in sp.radio(f"spotify:artist:{spotify_artist_id}")]
            if self._db_set is not None and tracks:
                try:
                    self._db_set(disk_key, {"spotify": tracks})
                except Exception as e:  # noqa: BLE001
                    logger.warning("outside disk cache write failed: %s", e)
            return tracks

        rows = self._cache.get_or_load(
            k,
            self.ttl,
            load,
            cache_if=bool,
            copy=lambda items: [{key_: list(val) if isinstance(val, list) else val for key_, val in t.items()} for t in items],
        )
        return [Track.from_dict(t) for t in rows]

    def artist_meta_by_id(self, spotify_artist_id: str) -> tuple[str | None, str | None]:
        sp = next((s for s in self.sources if hasattr(s, "artist_meta")), None)
        if sp is None:
            return None, None
        return sp.artist_meta(spotify_artist_id)

    def _ask(self, seed: dict, method: str, only: str | None = None) -> dict[str, list[dict]]:
        want = Track.from_dict(seed)
        if not want.title or not want.artists:
            return {}
        k = (f"{method}:{only}" if only else method, want.title.casefold().strip(), want.artists[0].casefold().strip())
        disk_key = f"{k[0]}|{k[1]}|{k[2]}"

        def load() -> tuple[bool, dict[str, list[dict]]]:
            if self._db_get is not None:
                try:
                    cached = self._db_get(disk_key, self.disk_ttl)
                    if cached:
                        return True, cached
                except Exception as e:  # noqa: BLE001
                    logger.warning("outside disk cache read failed: %s", e)
            jobs = {}
            with self._pools_lock:
                if self._closed:
                    return False, {}
                for s in self.sources:
                    if not hasattr(s, method) or (only and s.name != only):
                        continue
                    pool = self._pools.get(s.name)
                    if pool is None:
                        pool = ThreadPoolExecutor(max_workers=4, thread_name_prefix=f"outside-{s.name}")
                        self._pools[s.name] = pool
                    jobs[s.name] = pool.submit(getattr(s, method), want)
            out, deadline, complete = {}, time.monotonic() + self.budget, True
            for name, job in jobs.items():
                try:
                    out[name] = [t.to_dict() for t in job.result(timeout=max(0.1, deadline - time.monotonic()))]
                    self.health.answered(name, len(out[name]))
                except Exception as e:  # noqa: BLE001 - one service failing (any error) must not cost the others' answers
                    complete = False
                    self.health.failed(name, e)
                    job.cancel()  # still queued: don't run it late; running: its own HTTP timeouts end it
                    logger.warning("%s recommendations unavailable for %r: %s: %s", name, want.title, type(e).__name__,
                                   config.scrub_proxy_secrets(str(e)))
            if complete and self._db_set is not None and any(out.values()):
                try:
                    self._db_set(disk_key, out)
                except Exception as e:  # noqa: BLE001
                    logger.warning("outside disk cache write failed: %s", e)
            return complete, out

        _, result = self._cache.get_or_load(
            k,
            self.ttl,
            load,
            cache_if=lambda pair: pair[0],
            copy=lambda pair: (pair[0], _copy(pair[1])),
        )
        return result


def _copy(votes: dict[str, list[dict]]) -> dict[str, list[dict]]:
    """Each track and its lists (artists) are copied, so no caller can change a kept answer."""
    return {name: [{k: list(v) if isinstance(v, list) else v for k, v in t.items()} for t in tracks]
            for name, tracks in votes.items()}
