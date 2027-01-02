"""Your week, month or year in Tapedeck, built from one account's listening.

A "play" event is one listen. Minutes add the time each listen ran, as Profile always counted it and as Wrapped
does: from the play to the next play or skip, at most the song's length (10 minutes when unknown, `untimed` counts
those) and at most 30 minutes. A song skipped after 40 seconds adds 40 seconds, and one with a finish, which the apps
send at 90%, its whole length unless the next play or skip came sooner. Likes brought over from another service
(`imported` events) are not listening and never count.
Listening history brought over from Spotify (the `outside_plays` table) is listening: each of those plays counts as a
play, and the time it ran counts as minutes, together with Tapedeck's own. A song is the same song across both when
its title and lead artist match, so it ranks once.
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
        raise ValueError("period must be week, a year (2026) or a month (2026-12)")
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


def _bounds(period: str, tz_offset_min: int, now: float) -> tuple[float, float, str]:
    """(from, to) in seconds and the period's name. "week" is the last 7 days up to now, as Profile counts it."""
    if period == "week":
        return now - 7 * 86400, now + 1, "This week"
    start, end, label = _range(period)
    shift = timedelta(minutes=tz_offset_min)
    return (start.replace(tzinfo=UTC) + shift).timestamp(), (end.replace(tzinfo=UTC) + shift).timestamp(), label


def _song_key(title: str | None, artist: str | None) -> tuple[str, str]:
    return ((title or "").strip().casefold(), artist_key(artist or ""))


def build(store: Store, period: str, tz_offset_min: int = 0, now: float | None = None) -> dict:
    """tz_offset_min: the listener's JS `Date.getTimezoneOffset()` (minutes behind UTC), so months follow their clock.
    `years`: every year from the first play to this one, newest first, for the Recap page's year picker."""
    now = now or time.time()
    lo, hi, label = _bounds(period, tz_offset_min, now)
    shift = timedelta(minutes=tz_offset_min)
    rows = store.heard.execute(
        "SELECT ts, video_id, title, artist, artists_json, artist_id, cover, event, duration FROM events"
        " WHERE account=? AND event IN ('play','finish','skip') AND NOT imported AND ts>=? AND ts<? ORDER BY ts, rowid",
        (store.account, lo, hi)).fetchall()
    outside = store.heard.execute(
        "SELECT ts, title, artist, ms FROM outside_plays WHERE account=? AND source='spotify' AND ts>=? AND ts<? ORDER BY ts",
        (store.account, lo, hi)).fetchall()
    plays: Counter = Counter()
    artists: Counter = Counter()
    names: dict[str, str] = {}
    artist_ids: dict[str, str] = {}
    days: Counter = Counter()
    info: dict[tuple[str, str], dict] = {}
    seconds, untimed = 0.0, 0

    def day(ts: float) -> None:
        days[(datetime.fromtimestamp(ts, UTC) - shift).strftime("%Y-%m-%d")] += 1

    for i, r in enumerate(rows):
        credited = _row_artists(r) or [r["artist"] or ""]
        key = _song_key(r["title"], credited[0])
        prev = info.setdefault(key, {"video_id": None, "title": r["title"], "artist": r["artist"], "cover": None})
        for field in ("video_id", "title", "artist", "cover"):
            if r[field]:
                prev[field] = r[field]
        if r["event"] != "play":  # a finish or skip only says how long the play before it ran
            continue
        # The time it ran: to the next play or skip (or now, or the period's end), at most its length.
        ends = [n["ts"] for n in rows[i + 1:i + 3]] + [min(now, hi)] * 2
        ran = ends[0] - r["ts"]
        if i + 1 < len(rows) and rows[i + 1]["event"] == "finish":  # sent at 90%: the rest plays on until something else does
            ran = min(ran / Store.FINISH_AT, ends[1] - r["ts"])
        if not r["duration"]:
            untimed += 1
        seconds += max(0.0, min(ran, r["duration"] or Store.UNKNOWN_LENGTH, Store.LONGEST_PLAY))
        plays[key] += 1
        day(r["ts"])
        seen: set[str] = set()
        for i, name in enumerate(credited):
            k = artist_key(name)
            if k and k not in seen:
                seen.add(k)
                names.setdefault(k, name)
                artists[k] += 1
                if i == 0 and r["artist_id"]:
                    artist_ids.setdefault(k, r["artist_id"])
    for r in outside:  # Spotify history: a play that ran `ms`; no finish events, so its own time counts
        key = _song_key(r["title"], r["artist"])
        info.setdefault(key, {"video_id": None, "title": r["title"], "artist": r["artist"], "cover": None})
        plays[key] += 1
        seconds += r["ms"] / 1000
        day(r["ts"])
        k = artist_key(r["artist"])
        if k:
            names.setdefault(k, r["artist"])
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
        "top_songs": [{**info[k], "plays": n} for k, n in _ranked(plays)[:TOP]],
        "top_artists": [{"name": names[k], "plays": n, "artist_id": artist_ids.get(k), "cover": None}
                        for k, n in _ranked(artists)[:TOP]],
        "busiest_day": {"date": busiest[0], "plays": busiest[1]} if busiest else None,
        "years": _years(store, now, tz_offset_min),
        "generated": time.time(),
    }


def _years(store: Store, now: float, tz_offset_min: int) -> list[int]:
    first = store.heard.execute(
        "SELECT MIN(ts) FROM (SELECT MIN(ts) AS ts FROM events WHERE account=? AND event='play' AND NOT imported"
        " UNION ALL SELECT MIN(ts) FROM outside_plays WHERE account=? AND source='spotify')", (store.account, store.account)).fetchone()[0]
    shift = timedelta(minutes=tz_offset_min)
    this = (datetime.fromtimestamp(now, UTC) - shift).year
    start = (datetime.fromtimestamp(first, UTC) - shift).year if first else this
    return list(range(this, min(start, this) - 1, -1))
