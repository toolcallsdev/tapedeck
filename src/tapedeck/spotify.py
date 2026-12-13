"""Spotify catalog without an account or API key: public embed pages carry the track list."""
import json
import re
from collections.abc import Callable

import requests

from . import config, http_pool
from .models import Track, Unreachable

LINK = re.compile(r"(?:open\.spotify\.com/(?:intl-[\w-]+/)?|spotify:)(playlist|album|track)[/:]([A-Za-z0-9]{22})")
NEXT_DATA = re.compile(r'<script\b[^>]*\bid=["\']__NEXT_DATA__["\'][^>]*>(.*?)</script>', re.DOTALL)
EMBED_CAP = 100  # playlist embeds stop at 100 tracks (probe 2026-11-02)
MAX_BYTES = 4 * 1024 * 1024
TIMEOUT = (5, 15)
_ORIG_GET = requests.get


def parse_link(text: str) -> tuple[str, str] | None:
    m = LINK.search(text)
    return (m.group(1), m.group(2)) if m else None


def _id(uri: str | None) -> str | None:
    return uri.rsplit(":", 1)[-1] if uri else None


def _secs(ms) -> int | None:
    if isinstance(ms, bool):
        return None
    return round(ms / 1000) if ms else None


def parse_embed(html: str) -> tuple[str, list[Track], bool]:
    """Return (name, tracks, truncated). Raises ValueError if Spotify changed the page shape."""
    try:
        return _parse(html)
    except (AttributeError, KeyError, TypeError) as e:
        raise ValueError("Spotify embed page has an unexpected shape; the page format may have changed") from e


NOT_SHARED = ("Spotify won't show this playlist: it's private or it was deleted. In Spotify, open the playlist, "
              "select ⋯ then Make public, and paste the link again.")
DOWN = "Spotify didn't answer. Try again in a moment."


def _parse(html: str) -> tuple[str, list[Track], bool]:
    m = NEXT_DATA.search(html)
    try:
        props = json.loads(m.group(1))["props"]["pageProps"]
    except (AttributeError, KeyError, TypeError, json.JSONDecodeError) as e:
        raise ValueError("Spotify embed page has no track data; the page format may have changed") from e
    # A private or deleted playlist gets Spotify's own error page: a `status` and no `state` (probe 2026-12-08).
    # Any other status on that page (a 500, a 429) is Spotify having trouble, not the playlist's settings.
    if "state" not in props:
        if props.get("status") in (None, 403, 404):
            raise ValueError(NOT_SHARED)
        raise Unreachable(DOWN)
    try:
        entity = props["state"]["data"]["entity"]
    except (AttributeError, KeyError, TypeError, json.JSONDecodeError) as e:
        raise ValueError("Spotify embed page has no track data; the page format may have changed") from e
    name = entity.get("name") or entity.get("title") or ""
    if entity.get("type") == "track":
        t = Track(
            title=name,
            artists=[a["name"] for a in entity.get("artists") or []
                     if isinstance(a, dict) and isinstance(a.get("name"), str) and a["name"]],
            duration=_secs(entity.get("duration")),
            spotify_id=_id(entity.get("uri")),
        )
        return name, [t], False
    album = name if entity.get("type") == "album" else None
    tracks = [
        Track(
            title=i["title"],
            artists=[i["subtitle"]] if isinstance(i.get("subtitle"), str) and i["subtitle"].strip() else [],
            duration=_secs(i.get("duration")),
            album=album,
            spotify_id=_id(i.get("uri")),
        )
        for i in entity.get("trackList") or []
        if isinstance(i, dict) and isinstance(i.get("title"), str) and i["title"]
    ]
    return name, tracks, entity.get("type") == "playlist" and len(entity.get("trackList") or []) >= EMBED_CAP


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
