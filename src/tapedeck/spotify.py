"""Spotify catalog without an account or API key: public embed pages carry the track list."""
import json
import re
from collections.abc import Callable

import requests

from . import config, http_pool
from .health import SchemaChanged
from .models import Track, Unreachable

LINK = re.compile(r"(?:open\.spotify\.com/(?:intl-[\w-]+/)?|spotify:)(playlist|album|track)[/:]([A-Za-z0-9]{22})")
NEXT_DATA = re.compile(r'<script\b[^>]*\bid=["\']__NEXT_DATA__["\'][^>]*>(.*?)</script>', re.DOTALL)
EMBED_CAP = 100  # playlist embeds stop at 100 tracks (probe 2026-11-02)
MAX_BYTES = 4 * 1024 * 1024
TIMEOUT = (5, 15)
_ORIG_GET = requests.get
_ERROR_PAGE_KEYS = frozenset({"title", "description", "links", "error"})
_ENTITY_TYPES = frozenset({"track", "playlist", "album", "episode", "show", "artist"})


def parse_link(text: str) -> tuple[str, str] | None:
    m = LINK.search(text)
    return (m.group(1), m.group(2)) if m else None


def _id(uri: str | None) -> str | None:
    return uri.rsplit(":", 1)[-1] if isinstance(uri, str) and uri else None


def _secs(ms) -> int | None:
    if ms is None or isinstance(ms, bool):
        return None
    if isinstance(ms, (int, float)):
        return round(ms / 1000) if ms else None
    raise SchemaChanged("spotify-embed", "unexpected duration format; the page format may have changed")


def parse_embed(html: str) -> tuple[str, list[Track], bool]:
    """Return (name, tracks, truncated). Raises SchemaChanged (a ValueError) if Spotify changed the page shape."""
    if not isinstance(html, str):
        raise SchemaChanged("spotify-embed", "Spotify embed page has an unexpected shape; the page format may have changed")
    try:
        return _parse(html)
    except SchemaChanged:
        raise
    except (AttributeError, KeyError, TypeError) as e:
        raise SchemaChanged(
            "spotify-embed", "Spotify embed page has an unexpected shape; the page format may have changed"
        ) from e


NOT_SHARED = ("Spotify won't show this playlist: it's private or it was deleted. In Spotify, open the playlist, "
              "select ⋯ then Make public, and paste the link again.")
DOWN = "Spotify didn't answer. Try again in a moment."


def _parse(html: str) -> tuple[str, list[Track], bool]:
    m = NEXT_DATA.search(html)
    if not m:
        raise SchemaChanged("spotify-embed", "Spotify embed page has no track data; the page format may have changed")
    try:
        blob = json.loads(m.group(1))
    except json.JSONDecodeError as e:
        raise SchemaChanged("spotify-embed", "Spotify embed page has malformed JSON; the page format may have changed") from e
    if not isinstance(blob, dict):
        raise SchemaChanged("spotify-embed", "Spotify embed page has no track data; the page format may have changed")
    raw_props = blob.get("props")
    props = raw_props.get("pageProps") if isinstance(raw_props, dict) else None
    if not isinstance(props, dict):
        raise SchemaChanged("spotify-embed", "Spotify embed page has no track data; the page format may have changed")
    # A private or deleted playlist gets Spotify's own error page: a `status` and no `state` (probe 2026-12-08).
    # Any other status on that page (a 500, a 429) is Spotify having trouble, not the playlist's settings.
    if "state" not in props:
        if "status" in props:
            if props.get("status") in (None, 403, 404):
                raise ValueError(NOT_SHARED)
            raise Unreachable(DOWN)
        if set(props) & _ERROR_PAGE_KEYS:
            raise ValueError(NOT_SHARED)
        raise SchemaChanged("spotify-embed", "Spotify embed page missing state; the page format may have changed")
    state = props.get("state")
    data = state.get("data") if isinstance(state, dict) else None
    entity = data.get("entity") if isinstance(data, dict) else None
    if not isinstance(entity, dict):
        raise SchemaChanged("spotify-embed", "Spotify embed page has no track data; the page format may have changed")
    etype = entity.get("type")
    if not isinstance(etype, str) or etype not in _ENTITY_TYPES:
        raise SchemaChanged("spotify-embed", "Spotify embed entity type unrecognized; the page format may have changed")
    raw_name = entity.get("name")
    if not isinstance(raw_name, str) or not raw_name:
        raw_name = entity.get("title")
    name = raw_name if isinstance(raw_name, str) else ""
    if etype == "track":
        if "name" not in entity and "title" not in entity:
            raise SchemaChanged("spotify-embed", "Spotify track entity missing name; the page format may have changed")
        raw_artists = entity.get("artists")
        if raw_artists is not None and not isinstance(raw_artists, list):
            raise SchemaChanged("spotify-embed", "Spotify track artists has unexpected type; the page format may have changed")
        t = Track(
            title=name,
            artists=[a["name"] for a in raw_artists or []
                     if isinstance(a, dict) and isinstance(a.get("name"), str) and a["name"]],
            duration=_secs(entity.get("duration")),
            spotify_id=_id(entity.get("uri")),
        )
        return name, [t], False
    if "trackList" not in entity:
        raise SchemaChanged("spotify-embed", "Spotify embed missing trackList; the page format may have changed")
    raw_list = entity.get("trackList")
    if raw_list is None:
        return name, [], False
    if not isinstance(raw_list, list):
        raise SchemaChanged("spotify-embed", "Spotify embed trackList has unexpected type; the page format may have changed")
    album = name if etype == "album" else None
    tracks: list[Track] = []
    bad_rows = 0
    unrecognized_rows = 0
    for i in raw_list:
        if i is None:
            continue
        if not isinstance(i, dict):
            bad_rows += 1
            continue
        title = i.get("title")
        if not isinstance(title, str) or not title:
            if not any(k in i for k in ("title", "subtitle", "uri")):
                unrecognized_rows += 1
            continue
        try:
            dur = _secs(i.get("duration"))
        except SchemaChanged:
            bad_rows += 1
            continue
        sub = i.get("subtitle")
        tracks.append(Track(
            title=title,
            artists=[sub] if isinstance(sub, str) and sub.strip() else [],
            duration=dur,
            album=album,
            spotify_id=_id(i.get("uri")),
        ))
    if not tracks and (bad_rows or unrecognized_rows):
        raise SchemaChanged("spotify-embed", "Spotify embed trackList rows have unexpected shape; the page format may have changed")
    return name, tracks, etype == "playlist" and len(raw_list) >= EMBED_CAP


def fetch(link: str, *, fetch: Callable | None = None) -> tuple[str, list[Track], bool]:
    parsed = parse_link(link)
    if not parsed:
        raise ValueError(f"Not a Spotify playlist/album/track link: {link}")
    kind, sid = parsed
    url = f"https://open.spotify.com/embed/{kind}/{sid}"
    headers = {"User-Agent": config.UA}
    proxies = config.proxies()
    try:
        if fetch is not None:
            r = fetch(url, headers=headers, proxies=proxies, timeout=TIMEOUT)
        elif requests.get is not _ORIG_GET:
            r = requests.get(url, headers=headers, proxies=proxies, timeout=TIMEOUT)
        else:
            r = http_pool.fetch_limited(
                http_pool.thread_session("spotify"),
                url,
                max_bytes=MAX_BYTES,
                timeout=TIMEOUT,
                headers=headers,
                proxies=proxies,
            )
        if getattr(r, "status_code", 200) in (403, 404):
            raise ValueError(NOT_SHARED)
        r.raise_for_status()
    except requests.RequestException as e:
        raise Unreachable(DOWN) from e
    raw = getattr(r, "content", None)
    html = raw.decode("utf-8", errors="replace") if isinstance(raw, (bytes, bytearray)) else (getattr(r, "text", "") or "")
    return parse_embed(html)
