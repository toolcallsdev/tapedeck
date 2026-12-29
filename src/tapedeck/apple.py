"""Apple Music catalog without an account: a public playlist or album page carries its song list.

Probe 2026-12-07: music.apple.com pages embed `<script id="serialized-server-data">` JSON whose track rows hold
`title`, `artistName`, `subtitleLinks` (one entry per artist) and `duration` in milliseconds.
"""
import json
import re
from collections.abc import Callable
from urllib.parse import unquote

import requests

from . import config, http_pool
from .models import Track, Unreachable

# The name part is optional: a share link can be music.apple.com/us/playlist/pl.u-… with no name. Country codes may
# come in upper case (US) from some share sheets.
ALONE = r"""(?<![^\s(<\[{"'])"""  # nothing before it, or a space, bracket or quote
LINK = re.compile(r"(?:https?://|" + ALONE + r")(?:embed\.)?music\.apple\.com/([a-z]{2})/(playlist|album)/(?:([^/?#\s]+)/)?((?:pl\.)?[\w.-]+)",
                  re.IGNORECASE)
SERVER_DATA = re.compile(r'<script[^>]*id="serialized-server-data"[^>]*>(.*?)</script>', re.DOTALL)
LD_JSON = re.compile(r'<script[^>]*type="application/ld\+json"[^>]*>(.*?)</script>', re.DOTALL)
MAX_BYTES = 4 * 1024 * 1024
TIMEOUT = (5, 15)
DOWN = "Apple Music didn't answer. Try again in a moment."
_ORIG_GET = requests.get
_SKIP_SECTION = (
    "video",
    "header",
    "footer",
    "recommend",
    "similar",
    "also-like",
    "more-by",
    "featured",
    "related",
    "appears-on",
    "other-version",
)


def parse_link(text: str) -> str | None:
    """The page to fetch for a playlist or album link, with the country code in lower case."""
    m = LINK.search(text)
    if not m:
        return None
    raw_path = text[m.start():].split()[0].split("?")[0].split("#")[0]
    if any(unquote(seg) in (".", "..") for seg in raw_path.split("/")):
        return None
    cc, kind, slug, ident = m.groups()
    if unquote(slug or "") in (".", "..") or unquote(ident) in (".", ".."):
        return None
    return f"https://music.apple.com/{cc.lower()}/{kind.lower()}/" + (f"{slug}/" if slug else "") + ident


def _collect_sections(o, out: list[dict]) -> None:
    if isinstance(o, dict):
        secs = o.get("sections")
        if isinstance(secs, list):
            out.extend(s for s in secs if isinstance(s, dict))
        for v in o.values():
            _collect_sections(v, out)
    elif isinstance(o, list):
        for v in o:
            _collect_sections(v, out)


def _is_track_section(sec: dict) -> bool:
    sid = str(sec.get("id") or "").lower()
    kind = str(sec.get("itemKind") or sec.get("sectionKind") or "").lower()
    if any(bad in sid or bad in kind for bad in _SKIP_SECTION):
        return False
    return ("track-list" in sid or "tracklist" in sid or sid == "tracks"
            or kind in ("tracklockup", "tracklist", "track-list"))


def _rows(o, out: list) -> None:
    if isinstance(o, dict):
        if (isinstance(o.get("title"), str) and "artistName" in o and "duration" in o
                and (o["duration"] is None or isinstance(o["duration"], (int, float)))):
            out.append(o)
            return
        for v in o.values():
            _rows(v, out)
    elif isinstance(o, list):
        for v in o:
            _rows(v, out)


def _ld_name(html: str) -> str:
    fallback = ""
    for m in LD_JSON.finditer(html):
        try:
            parsed = json.loads(m.group(1))
        except json.JSONDecodeError:
            continue
        objs = parsed if isinstance(parsed, list) else [parsed]
        for obj in objs:
            if not isinstance(obj, dict):
                continue
            raw_name = obj.get("name")
            if not isinstance(raw_name, str) or not raw_name.strip():
                continue
            if obj.get("@type") in ("MusicPlaylist", "MusicAlbum", "MusicRecording"):
                return raw_name
            if not fallback:
                fallback = raw_name
    return fallback


def parse_page(html: str) -> tuple[str, list[Track]]:
    """(name, tracks). Raises ValueError when the page has no song data (private, removed, or a new page format)."""
    m = SERVER_DATA.search(html)
    try:
        data = json.loads(m.group(1))
    except (AttributeError, json.JSONDecodeError) as e:
        raise ValueError("Apple Music page has no song list; the playlist may be private or the page format changed") from e
    rows: list[dict] = []
    sections: list[dict] = []
    _collect_sections(data, sections)
    if sections:
        track_secs = [s for s in sections if _is_track_section(s)]
        targets = track_secs or [
            s for s in sections
            if not any(bad in str(s.get("id") or "").lower() or bad in str(s.get("itemKind") or "").lower()
                       for bad in _SKIP_SECTION)
        ]
        for sec in targets:
            _rows(sec.get("items", sec), rows)
    else:
        _rows(data, rows)
    if not rows:
        raise ValueError("Apple Music page has no songs; the playlist may be empty, private or the page format changed")
    name = _ld_name(html)
    tracks = []
    for r in rows:
        if not r["title"].strip():
            continue
        links = r.get("subtitleLinks")
        artists = [x["title"] for x in links if isinstance(x, dict) and isinstance(x.get("title"), str) and x["title"]] \
            if isinstance(links, list) else []
        if not artists and isinstance(r.get("artistName"), str) and r["artistName"].strip():
            artists = [r["artistName"]]
        dur = r.get("duration")
        duration = round(dur / 1000) if isinstance(dur, (int, float)) and not isinstance(dur, bool) else None
        tracks.append(Track(title=r["title"], artists=artists, duration=duration))
    if not tracks:
        raise ValueError("Apple Music page has no songs; the playlist may be empty, private or the page format changed")
    return name if isinstance(name, str) and name.strip() else "Apple Music playlist", tracks


def fetch(link: str, *, fetch: Callable | None = None) -> tuple[str, list[Track]]:
    url = parse_link(link)
    if not url:
        raise ValueError(f"Not an Apple Music playlist or album link: {link}")
    headers = {"User-Agent": config.UA}
    proxies = config.proxies()
    try:
        if fetch is not None:
            resp = fetch(url, headers=headers, proxies=proxies, timeout=TIMEOUT)
        elif requests.get is not _ORIG_GET:
            resp = requests.get(url, headers=headers, proxies=proxies, timeout=TIMEOUT)
        else:
            resp = http_pool.fetch_limited(
                http_pool.thread_session("apple"),
                url,
                max_bytes=MAX_BYTES,
                timeout=TIMEOUT,
                headers=headers,
                proxies=proxies,
            )
        if getattr(resp, "status_code", 200) == 404:
            raise ValueError("Apple Music won't show this playlist: it's private or it doesn't exist. On iPhone, touch and "
                             "hold the playlist and tap Share Playlist; on a Mac, select it, click More then Share then "
                             "Copy Link. Paste that link here.")
        resp.raise_for_status()
    except requests.RequestException as e:
        raise Unreachable(DOWN) from e
    # Apple sends no charset, so requests would guess Latin-1 and turn "Today's Hits" into mojibake.
    raw = getattr(resp, "content", None)
    html = raw.decode("utf-8", errors="replace") if isinstance(raw, (bytes, bytearray)) else (getattr(resp, "text", "") or "")
    return parse_page(html)
