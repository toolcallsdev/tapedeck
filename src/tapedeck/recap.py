"""Your month or year in Tapedeck, built from one account's own listening events.

A "play" event is one listen. Minutes add the song length of every listen that reached the end (a "finish" event);
a finished song whose length was never stored is counted in `untimed` instead of guessed. Events brought over
from another service (`imported`) are not listening and never count.
Kept apart from the Profile page's weekly stats (`/api/profile`, another branch) on purpose.
"""
import re
import time
from collections import Counter
from datetime import UTC, datetime, timedelta

from .store import Store, _row_artists, artist_key

PERIOD = re.compile(r"^(\d{4})(?:-(\d{2}))?\Z")
TOP = 5


def _range(period: str) -> tuple[datetime, datetime, str]:
    m = PERIOD.fullmatch(period) if isinstance(period, str) else None
    if not m:
        raise ValueError("period must be a year (2026) or a month (2026-12)")
    year, month = int(m.group(1)), m.group(2)
    if not 2000 <= year <= 2100:
        raise ValueError("period year is out of range")
    if month is None:
        return datetime(year, 1, 1), datetime(year + 1, 1, 1), str(year)
    mon = int(month)
    if not 1 <= mon <= 12:
        raise ValueError("period month must be 01-12")
    start = datetime(year, mon, 1)
    end = datetime(year + (mon == 12), mon % 12 + 1, 1)
    return start, end, f"{start:%B} {year}"


def _ranked(c: Counter) -> list[tuple[str, int]]:
    """Most first; ties in a stable order (by key)."""
    return sorted(c.items(), key=lambda kv: (-kv[1], kv[0]))


def build(store: Store, period: str, tz_offset_min: int = 0) -> dict:
    """tz_offset_min: the listener's JS `Date.getTimezoneOffset()` (minutes behind UTC), so months follow their clock."""
    start, end, label = _range(period)
    shift = timedelta(minutes=tz_offset_min)
    lo = (start.replace(tzinfo=UTC) + shift).timestamp()
    hi = (end.replace(tzinfo=UTC) + shift).timestamp()
    rows = store.db.execute(
        "SELECT ts, video_id, title, artist, artists_json, cover, event, duration FROM events"
        " WHERE account=? AND event IN ('play','finish') AND NOT imported AND ts>=? AND ts<? ORDER BY ts, rowid",
        (store.account, lo, hi)).fetchall()
    plays: Counter = Counter()
    artists: Counter = Counter()
    names: dict[str, str] = {}
    days: Counter = Counter()
    info: dict[str, dict] = {}
    seconds, untimed = 0.0, 0
    for r in rows:
        vid = r["video_id"]
        prev = info.get(vid)
        if prev is None:
            info[vid] = {"video_id": vid, "title": r["title"], "artist": r["artist"], "cover": r["cover"]}
        else:
            for field in ("title", "artist", "cover"):
                if r[field]:
                    prev[field] = r[field]
        if r["event"] == "finish":
            if r["duration"]:
                seconds += r["duration"]
            else:
                untimed += 1
            continue
        plays[vid] += 1
        local = datetime.fromtimestamp(r["ts"], UTC) - shift
        days[local.strftime("%Y-%m-%d")] += 1
        seen_artists: set[str] = set()
        for name in _row_artists(r):
            k = artist_key(name)
            if k and k not in seen_artists:
                seen_artists.add(k)
                names.setdefault(k, name)
                artists[k] += 1
    busiest = max(days.items(), key=lambda kv: (kv[1], kv[0])) if days else None
    return {
        "period": period,
        "label": label,
        "plays": sum(plays.values()),
        "songs": len(plays),
        "artists": len(artists),
        "minutes": round(seconds / 60),
        "untimed": untimed,
        "top_songs": [{**info[v], "plays": n} for v, n in _ranked(plays)[:TOP]],
        "top_artists": [{"name": names[k], "plays": n} for k, n in _ranked(artists)[:TOP]],
        "busiest_day": {"date": busiest[0], "plays": busiest[1]} if busiest else None,
        "generated": time.time(),
    }
