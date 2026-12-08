"""Apple Music catalog without an account: a public playlist or album page carries its song list.

Probe 2026-12-07: music.apple.com pages embed `<script id="serialized-server-data">` JSON whose track rows hold
`title`, `artistName`, `subtitleLinks` (one entry per artist) and `duration` in milliseconds.
"""
import json
import re

import requests

from . import config
from .models import Track

# The name part is optional: a share link can be music.apple.com/us/playlist/pl.u-… with no name. Country codes may
# come in upper case (US) from some share sheets.
LINK = re.compile(r"https://(?:embed\.)?music\.apple\.com/([a-zA-Z]{2})/(playlist|album)/(?:([^/?#\s]+)/)?((?:pl\.)?[\w.-]+)")
SERVER_DATA = re.compile(r'<script[^>]*id="serialized-server-data"[^>]*>(.*?)</script>', re.DOTALL)
LD_JSON = re.compile(r'<script[^>]*type="application/ld\+json"[^>]*>(.*?)</script>', re.DOTALL)


def parse_link(text: str) -> str | None:
    """The page to fetch for a playlist or album link, with the country code in lower case."""
    m = LINK.search(text)
    if not m:
        return None
    cc, kind, slug, ident = m.groups()
    return f"https://music.apple.com/{cc.lower()}/{kind}/" + (f"{slug}/" if slug else "") + ident


def _rows(o, out: list) -> None:
    if isinstance(o, dict):
        if isinstance(o.get("title"), str) and isinstance(o.get("duration"), int) and "artistName" in o:
            out.append(o)
            return
        for v in o.values():
            _rows(v, out)
    elif isinstance(o, list):
        for v in o:
            _rows(v, out)


def parse_page(html: str) -> tuple[str, list[Track]]:
    """(name, tracks). Raises ValueError when the page has no song data (private, removed, or a new page format)."""
    m = SERVER_DATA.search(html)
    try:
        data = json.loads(m.group(1))
    except (AttributeError, json.JSONDecodeError) as e:
        raise ValueError("Apple Music page has no song list; the playlist may be private or the page format changed") from e
    rows: list[dict] = []
    _rows(data, rows)
    if not rows:
        raise ValueError("Apple Music page has no songs; the playlist may be empty, private or the page format changed")
    name = ""
    ld = LD_JSON.search(html)
    if ld:
        try:
            name = json.loads(ld.group(1)).get("name") or ""
        except (json.JSONDecodeError, AttributeError):
            name = ""
    tracks = []
    for r in rows:
        if not r["title"].strip():
            continue
        links = r.get("subtitleLinks")
        artists = [x["title"] for x in links if isinstance(x, dict) and isinstance(x.get("title"), str) and x["title"]] \
            if isinstance(links, list) else []
        if not artists and isinstance(r.get("artistName"), str) and r["artistName"].strip():
            artists = [r["artistName"]]
        tracks.append(Track(title=r["title"], artists=artists, duration=round(r["duration"] / 1000)))
    if not tracks:
        raise ValueError("Apple Music page has no songs; the playlist may be empty, private or the page format changed")
    return name if isinstance(name, str) and name.strip() else "Apple Music playlist", tracks


def fetch(link: str) -> tuple[str, list[Track]]:
    url = parse_link(link)
    if not url:
        raise ValueError(f"Not an Apple Music playlist or album link: {link}")
    resp = requests.get(url, headers={"User-Agent": config.UA}, proxies=config.proxies(), timeout=20)
    if resp.status_code == 404:
        raise ValueError("Apple Music won't show this playlist: it's private or it doesn't exist. On iPhone, touch and "
                         "hold the playlist and tap Share Playlist; on a Mac, select it, click More then Share then "
                         "Copy Link. Paste that link here.")
    resp.raise_for_status()
    # Apple sends no charset, so requests would guess Latin-1 and turn "Today’s Hits" into "Todayâs Hits".
    return parse_page(resp.content.decode("utf-8", errors="replace"))
