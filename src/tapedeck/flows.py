"""Editable auto-refreshing discovery mixes ("Flows"), modeled on Aurral's Flows.

Each flow stores a customizable recipe (mix weights across discover/library/trending/artists_tags/new_releases/favorites,
seed artists, include/skip tags, year bounds, deeper cuts, exclude-from-taste, and weekly schedule) and resolves to a
list of playable tracks with concise per-track reasons.
"""
from __future__ import annotations

import collections
import datetime
import logging
import math
import random
import re
import time

from .match import song_key
from .models import Track
from .store import artist_key, genre_key

logger = logging.getLogger("tapedeck")

FLOW_SOURCES = (
    "discover",
    "library",
    "trending",
    "artists_tags",
    "new_releases",
    "favorites",
)

DEFAULT_FLOW_MIX: dict[str, float] = {
    "discover": 34.0,
    "library": 33.0,
    "trending": 33.0,
    "artists_tags": 0.0,
    "new_releases": 0.0,
    "favorites": 0.0,
}

DEFAULT_FLOW_SIZE = 30
MIN_FLOW_SIZE = 5
MAX_FLOW_SIZE = 100
COOLDOWN_DAYS = 30
COOLDOWN_EXEMPT = frozenset({"favorites", "trending", "new_releases"})

TEMPLATES: dict[str, dict] = {
    "discover-weekly": {
        "id": "discover-weekly",
        "name": "Discover Weekly",
        "description": "Picks from your personal recommendations.",
        "size": 30,
        "mix": {
            "discover": 100.0,
            "library": 0.0,
            "trending": 0.0,
            "artists_tags": 0.0,
            "new_releases": 0.0,
            "favorites": 0.0,
        },
        "schedule": {"days": [1], "hour": 0},
    },
    "release-radar": {
        "id": "release-radar",
        "name": "Release Radar",
        "description": "Fresh tracks from recent releases by your library and top artists.",
        "size": 30,
        "mix": {
            "discover": 0.0,
            "library": 0.0,
            "trending": 0.0,
            "artists_tags": 0.0,
            "new_releases": 100.0,
            "favorites": 0.0,
        },
        "schedule": {"days": [5], "hour": 0},
    },
    "library-blend": {
        "id": "library-blend",
        "name": "Library Blend",
        "description": "Mixes tracks from artists already in your library and listening taste.",
        "size": 30,
        "mix": {
            "discover": 0.0,
            "library": 100.0,
            "trending": 0.0,
            "artists_tags": 0.0,
            "new_releases": 0.0,
            "favorites": 0.0,
        },
        "schedule": {"days": [5], "hour": 0},
    },
    "listening-history": {
        "id": "listening-history",
        "name": "Listening History",
        "description": "Follows artists similar to what you've been playing recently.",
        "size": 30,
        "mix": {
            "discover": 0.0,
            "library": 0.0,
            "trending": 0.0,
            "artists_tags": 100.0,
            "new_releases": 0.0,
            "favorites": 0.0,
        },
        "schedule": {"days": [5], "hour": 0},
    },
    "trending-mix": {
        "id": "trending-mix",
        "name": "Trending Mix",
        "description": "Pulls from current trending charts, starting with artists that suit you.",
        "size": 30,
        "mix": {
            "discover": 0.0,
            "library": 0.0,
            "trending": 100.0,
            "artists_tags": 0.0,
            "new_releases": 0.0,
            "favorites": 0.0,
        },
        "schedule": {"days": [5], "hour": 0},
    },
}


def list_templates() -> list[dict]:
    return [
        {
            "id": t["id"],
            "name": t["name"],
            "description": t["description"],
            "size": t["size"],
            "mix": dict(t["mix"]),
            "schedule": {"days": list(t["schedule"]["days"]), "hour": t["schedule"]["hour"]},
        }
        for t in TEMPLATES.values()
    ]


def _share(val) -> float:
    if isinstance(val, bool) or val is None:
        return 0.0
    try:
        n = float(val)
    except (TypeError, ValueError):
        return 0.0
    return n if math.isfinite(n) and n > 0 else 0.0


def normalize_mix(raw: dict | None, fallback: dict[str, float] | None = None) -> dict[str, float]:
    """Normalize mix weights across FLOW_SOURCES to sum to 100 (matching Aurral's lib/flows.ts)."""
    if not isinstance(raw, dict):
        return dict(fallback or DEFAULT_FLOW_MIX)
    # Accept Aurral camelCase aliases too (mix -> library, focus -> artists_tags, newReleases -> new_releases).
    aliases = {
        "mix": "library",
        "focus": "artists_tags",
        "newReleases": "new_releases",
    }
    mapped: dict[str, float] = {}
    for k, v in raw.items():
        canon = aliases.get(k, k)
        if canon in FLOW_SOURCES:
            mapped[canon] = mapped.get(canon, 0.0) + _share(v)
    total = sum(mapped.get(s, 0.0) for s in FLOW_SOURCES)
    if total <= 0:
        return dict(fallback or DEFAULT_FLOW_MIX)
    return {s: round((mapped.get(s, 0.0) / total) * 100.0, 2) for s in FLOW_SOURCES}


def split_flow_total(mix: dict[str, float] | None, total: int) -> dict[str, int]:
    """Largest-remainder split of `total` tracks across FLOW_SOURCES."""
    norm_mix = normalize_mix(mix)
    weights = [(s, _share(norm_mix.get(s))) for s in FLOW_SOURCES]
    weight_sum = sum(w for _, w in weights)
    if weight_sum <= 0 or total <= 0:
        return dict.fromkeys(FLOW_SOURCES, 0)
    parts = []
    for s, w in weights:
        exact = (w / weight_sum) * total
        count = math.floor(exact)
        parts.append([s, count, exact - count])
    left = total - sum(p[1] for p in parts)
    for p in sorted(parts, key=lambda x: -x[2]):
        if left <= 0:
            break
        p[1] += 1
        left -= 1
    return {p[0]: p[1] for p in parts}


def _normalize_text_list(value) -> list[str]:
    if isinstance(value, str):
        value = [v.strip() for v in value.split(",")]
    if not isinstance(value, list):
        return []
    seen: set[str] = set()
    out: list[str] = []
    for entry in value:
        if not isinstance(entry, str):
            continue
        text = entry.strip()[:80]
        k = text.casefold()
        if not text or k in seen:
            continue
        seen.add(k)
        out.append(text)
    return out[:30]


def _normalize_year(value) -> int | None:
    if value is None or value == "" or isinstance(value, bool):
        return None
    try:
        y = int(value)
    except (TypeError, ValueError):
        return None
    return y if 1000 <= y <= 9999 else None


def _normalize_schedule(value, fallback: dict | None = None) -> dict:
    base = fallback or {"days": [5], "hour": 0}
    if not isinstance(value, dict):
        return {"days": list(base["days"]), "hour": int(base["hour"])}
    raw_days = value.get("days", base["days"])
    days: set[int] = set()
    if isinstance(raw_days, list):
        for d in raw_days:
            if isinstance(d, bool):
                continue
            try:
                n = int(d)
            except (TypeError, ValueError):
                continue
            if 0 <= n <= 6:
                days.add(n)
    raw_hour = value.get("hour")
    if raw_hour is None and isinstance(value.get("time"), str):
        m = re.match(r"^(\d{1,2}):\d{2}$", value["time"].strip())
        if m:
            raw_hour = int(m.group(1))
    hour = base["hour"]
    if raw_hour is not None and not isinstance(raw_hour, bool):
        try:
            h = int(raw_hour)
            if 0 <= h <= 23:
                hour = h
        except (TypeError, ValueError):
            pass
    return {"days": sorted(days), "hour": int(hour)}


def normalize_flow_config(data: dict, existing: dict | None = None) -> tuple[str, str | None, bool, dict]:
    """Validate and normalize flow create/update payload -> (name, template_id, enabled, recipe)."""
    if not isinstance(data, dict):
        raise ValueError("flow config must be a JSON object")  # noqa: TRY004 - 400 to client
    raw_tpl = data.get("template") if "template" in data else (existing.get("template") if existing else None)
    tpl_id: str | None = None
    tpl: dict | None = None
    if raw_tpl is not None and str(raw_tpl).strip() not in ("", "custom"):
        key_tpl = str(raw_tpl).strip().lower()
        if key_tpl not in TEMPLATES:
            raise ValueError(f"unknown flow template: {raw_tpl!r}")
        tpl_id = key_tpl
        tpl = TEMPLATES[key_tpl]

    default_name = (existing.get("name") if existing else None) or (tpl["name"] if tpl else "Custom Flow")
    raw_name = data.get("name", default_name)
    if not isinstance(raw_name, str) or not raw_name.strip():
        raise ValueError("flow needs a name")
    name = raw_name.strip()[:120]

    default_enabled = existing.get("enabled", True) if existing else True
    enabled = bool(data.get("enabled", default_enabled))

    base_mix = existing.get("mix") if existing else (tpl["mix"] if tpl else DEFAULT_FLOW_MIX)
    mix = normalize_mix(data["mix"], fallback=base_mix) if "mix" in data else dict(base_mix)

    default_size = existing.get("size", DEFAULT_FLOW_SIZE) if existing else (tpl["size"] if tpl else DEFAULT_FLOW_SIZE)
    raw_size = data.get("size", default_size)
    try:
        size = max(MIN_FLOW_SIZE, min(MAX_FLOW_SIZE, int(raw_size)))
    except (TypeError, ValueError):
        size = default_size

    seed_artists = (
        _normalize_text_list(data["seed_artists"])
        if "seed_artists" in data
        else list(existing.get("seed_artists", []) if existing else [])
    )
    include_tags = (
        _normalize_text_list(data["include_tags"])
        if "include_tags" in data
        else list(existing.get("include_tags", []) if existing else [])
    )
    skip_tags = (
        _normalize_text_list(data["skip_tags"])
        if "skip_tags" in data
        else list(existing.get("skip_tags", []) if existing else [])
    )

    y_min = _normalize_year(data["year_min"]) if "year_min" in data else (existing.get("year_min") if existing else None)
    y_max = _normalize_year(data["year_max"]) if "year_max" in data else (existing.get("year_max") if existing else None)
    if y_min is not None and y_max is not None and y_min > y_max:
        y_min, y_max = y_max, y_min

    deeper_cuts = bool(
        data.get("deeper_cuts", existing.get("deeper_cuts", False) if existing else False)
    )
    exclude_from_taste = bool(
        data.get("exclude_from_taste", existing.get("exclude_from_taste", False) if existing else False)
    )
    base_sched = existing.get("schedule") if existing else (tpl["schedule"] if tpl else {"days": [5], "hour": 0})
    schedule = _normalize_schedule(data.get("schedule", base_sched), fallback=base_sched)

    recipe = {
        "size": size,
        "mix": mix,
        "seed_artists": seed_artists,
        "include_tags": include_tags,
        "skip_tags": skip_tags,
        "year_min": y_min,
        "year_max": y_max,
        "deeper_cuts": deeper_cuts,
        "exclude_from_taste": exclude_from_taste,
        "schedule": schedule,
    }
    return name, tpl_id, enabled, recipe


def is_due(flow: dict, now: float | None = None) -> bool:
    """True when an enabled flow has reached its scheduled refresh slot and hasn't refreshed in it yet."""
    if not flow.get("enabled"):
        return False
    sched = flow.get("schedule") or {}
    days = sched.get("days") or []
    hour = int(sched.get("hour", 0))
    if not days:
        return False
    ref = datetime.datetime.fromtimestamp(time.time() if now is None else now, datetime.UTC)
    js_weekday = (ref.weekday() + 1) % 7  # 0=Sun..6=Sat
    if js_weekday not in days or ref.hour < hour:
        return False
    slot_start = ref.replace(hour=hour, minute=0, second=0, microsecond=0).timestamp()
    last = flow.get("last_refreshed")
    return last is None or float(last) < slot_start


def _as_dict(t: Track | dict) -> dict:
    d = t.to_dict() if isinstance(t, Track) else dict(t)
    d.setdefault("kind", "song")
    return d


def _lead_artist(t: dict) -> str:
    arts = t.get("artists") or []
    if isinstance(arts, list) and arts:
        return str(arts[0]).strip()
    return str(t.get("artist") or "").strip()


def _extract_year(t: dict) -> int | None:
    raw = t.get("year") or t.get("release_year")
    if raw is None:
        return None
    m = re.search(r"\b(1\d{3}|20\d{2})\b", str(raw))
    return int(m.group(1)) if m else None


def _track_tags(t: dict) -> set[str]:
    tags: set[str] = set()
    for field in ("tags", "genres"):
        val = t.get(field)
        if isinstance(val, (list, tuple, set)):
            for x in val:
                if k := genre_key(x):
                    tags.add(k)
    if isinstance(t.get("genre"), str) and t["genre"] and (k := genre_key(t["genre"])):
        tags.add(k)
    return tags


def _matches_filters(
    t: dict,
    include_keys: set[str],
    skip_keys: set[str],
    skip_words: list[str],
    year_min: int | None,
    year_max: int | None,
) -> bool:
    if year_min is not None or year_max is not None:
        y = _extract_year(t)
        if y is None:
            return False
        if year_min is not None and y < year_min:
            return False
        if year_max is not None and y > year_max:
            return False
    tags = _track_tags(t)
    if skip_keys and (tags & skip_keys):
        return False
    if skip_words:
        hay = f"{t.get('title') or ''} {t.get('album') or ''}".casefold()
        for w in skip_words:
            if w and re.search(rf"(?<!\w){re.escape(w)}(?!\w)", hay):
                return False
    return not (include_keys and tags and not (tags & include_keys))


def _pick_for_depth(tracks: list[dict], deeper_cuts: bool) -> list[dict]:
    """When deeper_cuts is True, prefer catalog tracks #10-25 (indices 9..24) over the top 10."""
    if not tracks:
        return []
    if deeper_cuts and len(tracks) > 9:
        return [*tracks[9:25], *tracks[:9], *tracks[25:]]
    return [*tracks[:10], *tracks[10:]]


def _deprioritize_last_run(items: list[dict], last_artists: set[str]) -> list[dict]:
    if not last_artists:
        return items
    fresh = [t for t in items if artist_key(_lead_artist(t)) not in last_artists]
    repeat = [t for t in items if artist_key(_lead_artist(t)) in last_artists]
    return [*fresh, *repeat]


def _artist_catalog_tracks(ytm, artist_id: str | None, artist_name: str, limit: int = 25) -> list[dict]:
    """Fetch an artist's tracks (up to 25 for deeper_cuts #10-25 support) from YTM."""
    out: list[dict] = []
    if artist_id:
        try:
            page = ytm.artist(artist_id) or {}
            from .ytm import _track
            songs_section = page.get("songs") or {}
            browse_id = songs_section.get("browseId")
            if browse_id and hasattr(ytm, "playlist_tracks"):
                try:
                    _, full = ytm.playlist_tracks(browse_id, limit=limit)
                    out = [_as_dict(t) for t in full if getattr(t, "video_id", None)]
                except Exception:  # noqa: BLE001 - fall back to artist page preview rows
                    logger.debug("flow artist playlist lookup failed for %s", browse_id)
                    out = []
            if not out:
                for row in (songs_section.get("results") or [])[:limit]:
                    if row.get("videoId"):
                        try:
                            out.append(_as_dict(_track(row)))
                        except Exception:  # noqa: BLE001 - skip malformed upstream row
                            logger.debug("flow skipped malformed artist song row for %s", artist_id)
        except Exception:  # noqa: BLE001 - fall back to search when artist page fails
            logger.debug("flow artist lookup failed for %s", artist_id)
    if not out and artist_name and hasattr(ytm, "search"):
        try:
            out = [_as_dict(t) for t in ytm.search(artist_name, limit=min(limit, 25)) if getattr(t, "video_id", None)]
        except Exception:  # noqa: BLE001 - upstream search failure leaves source empty
            logger.debug("flow artist search failed for %s", artist_name)
            out = []
    return out


def generate(
    flow: dict,
    store,
    ytm,
    library_rows: list[dict],
    *,
    owned: set[str] = frozenset(),
    now: float | None = None,
    rng: random.Random | None = None,
) -> tuple[list[dict], list[str]]:
    """Build ordered flow tracks with per-track reasons and the list of chosen artist keys for next refresh."""
    ref = time.time() if now is None else now
    rng = rng or random.Random()
    size = max(MIN_FLOW_SIZE, min(MAX_FLOW_SIZE, int(flow.get("size", DEFAULT_FLOW_SIZE))))
    quotas = split_flow_total(flow.get("mix"), size)
    deeper_cuts = bool(flow.get("deeper_cuts", False))
    seed_artists = list(flow.get("seed_artists") or [])
    include_tags = list(flow.get("include_tags") or [])
    skip_tags = list(flow.get("skip_tags") or [])
    include_keys = {genre_key(t) for t in include_tags if genre_key(t)}
    skip_keys = {genre_key(t) for t in skip_tags if genre_key(t)}
    skip_words = [t.strip().casefold() for t in skip_tags if t.strip()]
    year_min = flow.get("year_min")
    year_max = flow.get("year_max")

    unwanted = store.unwanted()
    cooldown_ids = store.recently_played_since(ref - COOLDOWN_DAYS * 86400)
    last_artists = {artist_key(a) for a in (flow.get("_last_artists") or []) if artist_key(a)}
    scores = store.track_scores(owned, now=ref)
    hist = store.history_summary(set(scores))
    top_artists = store.top_artists(owned, n=25)
    affinity = {artist_key(a["name"]): float(a["score"]) for a in top_artists if a.get("name")}

    def ok_track(t: dict, source: str) -> bool:
        vid = t.get("video_id")
        if not vid or not (t.get("title") or "").strip():
            return False
        if unwanted(t):
            return False
        if source not in COOLDOWN_EXEMPT and vid in cooldown_ids:
            return False
        return _matches_filters(t, include_keys, skip_keys, skip_words, year_min, year_max)

    source_pools: dict[str, list[dict]] = {s: [] for s in FLOW_SOURCES}

    # 1. Discover: radios from top scored songs + followed/imported artists
    if quotas["discover"] > 0:
        ranked_seeds = sorted(
            (e for e in scores.values() if e["score"] > 0 and e["track"].get("video_id") and not unwanted(e["track"])),
            key=lambda e: -e["score"],
        )
        # Rotate seeds favoring artists not in last run
        ranked_seeds = sorted(
            ranked_seeds,
            key=lambda e: (artist_key(_lead_artist(e["track"])) in last_artists, -e["score"]),
        )
        cands: list[dict] = []
        for entry in ranked_seeds[:4]:
            seed_track = entry["track"]
            seed_artist = _lead_artist(seed_track) or "your taste"
            try:
                radio = [_as_dict(t) for t in ytm.radio(seed_track["video_id"], 25)]
            except Exception:  # noqa: BLE001 - skip unavailable seed radio
                logger.debug("flow discover radio failed for %s", seed_track["video_id"])
                radio = []
            for t in _pick_for_depth(radio, deeper_cuts):
                if t.get("video_id") == seed_track["video_id"]:
                    continue
                if ok_track(t, "discover"):
                    cands.append({**t, "source": "discover", "reason": f"Similar to {seed_artist}"})
        if not cands:
            for a in top_artists[:3]:
                for t in _pick_for_depth(_artist_catalog_tracks(ytm, a.get("artist_id"), a["name"]), deeper_cuts):
                    if ok_track(t, "discover"):
                        cands.append({**t, "source": "discover", "reason": f"Similar to {a['name']}"})
        source_pools["discover"] = _deprioritize_last_run(cands, last_artists)

    # 2. Library: tracks from artists already in the user's library / taste (respecting 30d cooldown + deeper_cuts)
    if quotas["library"] > 0:
        lib_by_artist: dict[str, list[dict]] = collections.defaultdict(list)
        artist_meta: dict[str, tuple[str, str | None]] = {}
        for row in library_rows:
            lead = _lead_artist(row)
            ak = artist_key(lead)
            if not ak:
                continue
            lib_by_artist[ak].append(_as_dict(row))
            artist_meta.setdefault(ak, (lead, row.get("artist_id")))
        for a in top_artists[:12]:
            ak = artist_key(a["name"])
            if ak and ak not in artist_meta:
                artist_meta[ak] = (a["name"], a.get("artist_id"))
        ordered_keys = sorted(
            artist_meta,
            key=lambda ak: (ak in last_artists, -affinity.get(ak, 0.0), rng.random()),
        )
        cands = []
        for ak in ordered_keys[:8]:
            name, aid = artist_meta[ak]
            local_tracks = _pick_for_depth(lib_by_artist.get(ak, []), deeper_cuts)
            for t in local_tracks:
                if ok_track(t, "library"):
                    cands.append({**t, "source": "library", "reason": "From your library"})
            if len(local_tracks) < (15 if deeper_cuts else 3):
                for t in _pick_for_depth(_artist_catalog_tracks(ytm, aid, name), deeper_cuts):
                    if ok_track(t, "library"):
                        cands.append({**t, "source": "library", "reason": f"More from {name}"})
        source_pools["library"] = _deprioritize_last_run(cands, last_artists)

    # 3. Trending: current YTM catalog/trending charts biased toward user taste (exempt from 30d cooldown)
    if quotas["trending"] > 0:
        raw_trend: list[dict] = []
        if hasattr(ytm, "catalog"):
            try:
                for shelf in ytm.catalog() or []:
                    for item in shelf.get("items") or []:
                        t = _as_dict(item)
                        if t.get("video_id"):
                            raw_trend.append(t)
            except Exception:  # noqa: BLE001 - fall back to home shelves if catalog fails
                logger.debug("flow trending catalog lookup failed")
        if not raw_trend and hasattr(ytm, "home"):
            try:
                for shelf in ytm.home() or []:
                    for item in shelf.get("items") or []:
                        t = _as_dict(item)
                        if t.get("video_id"):
                            raw_trend.append(t)
            except Exception:  # noqa: BLE001 - leave trending pool empty if home fails
                logger.debug("flow trending home lookup failed")
        raw_trend.sort(key=lambda t: -affinity.get(artist_key(_lead_artist(t)), 0.0))
        source_pools["trending"] = [
            {**t, "source": "trending", "reason": "Trending this week"}
            for t in raw_trend
            if ok_track(t, "trending")
        ]

    # 4. Artists & tags: seeded by seed_artists (or recent listening artists) and include_tags
    if quotas["artists_tags"] > 0:
        effective_artists = list(seed_artists)
        if not effective_artists:
            recent = store.recent_songs(12)
            seen_a: set[str] = set()
            for r in recent:
                lead = _lead_artist(r)
                if lead and artist_key(lead) not in seen_a:
                    seen_a.add(artist_key(lead))
                    effective_artists.append(lead)
            if not effective_artists:
                effective_artists = [a["name"] for a in top_artists[:6]]
        # Prefer artists not in last run
        effective_artists.sort(key=lambda n: artist_key(n) in last_artists)
        cands = []
        aid_map = {artist_key(a["name"]): a.get("artist_id") for a in top_artists if a.get("name")}
        for artist_name in effective_artists[:5]:
            aid = aid_map.get(artist_key(artist_name))
            cat_tracks = _pick_for_depth(_artist_catalog_tracks(ytm, aid, artist_name), deeper_cuts)
            for t in cat_tracks:
                if ok_track(t, "artists_tags"):
                    cands.append({**t, "source": "artists_tags", "reason": f"Similar to {artist_name}"})
        for tag in include_tags[:4]:
            if hasattr(ytm, "search"):
                try:
                    hits = [_as_dict(t) for t in ytm.search(tag, limit=15) if getattr(t, "video_id", None)]
                except Exception:  # noqa: BLE001 - skip failed tag search
                    logger.debug("flow tag search failed for %s", tag)
                    hits = []
                for t in _pick_for_depth(hits, deeper_cuts):
                    tagged = {**t, "tags": list({*(t.get("tags") or []), tag})}
                    if ok_track(tagged, "artists_tags"):
                        cands.append({**t, "source": "artists_tags", "reason": f"Matches {tag}"})
        source_pools["artists_tags"] = _deprioritize_last_run(cands, last_artists)

    # 5. New releases: recent releases by library/taste artists (exempt from 30d cooldown)
    if quotas["new_releases"] > 0:
        today_year = time.gmtime(ref).tm_year
        min_rel_year = today_year - 1
        cands = []
        checked_artists: set[str] = set()
        for a in top_artists[:8]:
            aid = a.get("artist_id")
            if not aid or aid in checked_artists:
                continue
            checked_artists.add(aid)
            try:
                page = ytm.artist(aid) or {}
            except Exception:  # noqa: BLE001 - skip unavailable artist page
                logger.debug("flow new_releases artist lookup failed for %s", aid)
                continue
            for section in ("singles", "albums"):
                for rel in (page.get(section) or {}).get("results") or []:
                    rel_year = _extract_year({"year": rel.get("year")})
                    if rel_year is not None and rel_year < min_rel_year:
                        continue
                    bid = rel.get("browseId")
                    if bid and hasattr(ytm, "album_tracks"):
                        try:
                            atracks = [_as_dict(t) for t in ytm.album_tracks(bid)]
                        except Exception:  # noqa: BLE001 - skip unavailable album tracklist
                            logger.debug("flow new_releases album lookup failed for %s", bid)
                            atracks = []
                        for t in _pick_for_depth(atracks, deeper_cuts)[:2]:
                            if rel_year is not None and not t.get("year"):
                                t["year"] = str(rel_year)
                            if ok_track(t, "new_releases"):
                                cands.append({**t, "source": "new_releases", "reason": f"New release by {a['name']}"})
        if not cands and hasattr(ytm, "catalog"):
            try:
                for shelf in ytm.catalog() or []:
                    if "new" in (shelf.get("id") or "") or "new" in (shelf.get("title") or "").lower():
                        for item in shelf.get("items") or []:
                            t = _as_dict(item)
                            if t.get("video_id") and ok_track(t, "new_releases"):
                                cands.append({**t, "source": "new_releases", "reason": "New release"})
            except Exception:  # noqa: BLE001 - leave new_releases empty if catalog unavailable
                logger.debug("flow new_releases catalog fallback failed")
        source_pools["new_releases"] = cands

    # 6. Favorites: liked & highest-scored songs, least recently heard first (exempt from 30d cooldown)
    if quotas["favorites"] > 0:
        last_heard = hist.get("last") or {}
        fav_map: dict[str, tuple[float, dict]] = {}
        for t in store.liked_tracks():
            vid = t.get("video_id")
            if vid and ok_track(t, "favorites"):
                fav_map[vid] = (last_heard.get(vid, 0.0), _as_dict(t))
        for vid, entry in sorted(scores.items(), key=lambda kv: -kv[1]["score"]):
            if entry["score"] <= 0 or vid in fav_map:
                continue
            t = _as_dict(entry["track"])
            if ok_track(t, "favorites"):
                fav_map[vid] = (last_heard.get(vid, 0.0), t)
        ordered_favs = [t for _, t in sorted(fav_map.values(), key=lambda pair: pair[0])]
        source_pools["favorites"] = [
            {**t, "source": "favorites", "reason": "One of your favorites"}
            for t in ordered_favs
        ]

    # Select tracks per source quota with deduplication & artist variety
    picked: list[dict] = []
    seen_vids: set[str] = set()
    seen_keys: set[str] = set()
    per_artist: collections.Counter = collections.Counter()
    per_artist_cap = 2 if size > 12 else 1

    def take_from(source: str, count: int, cap: int) -> int:
        added = 0
        for cand in source_pools[source]:
            if added >= count or len(picked) >= size:
                break
            vid = cand["video_id"]
            sk = song_key(cand)
            ak = artist_key(_lead_artist(cand))
            if vid in seen_vids or (sk and sk in seen_keys):
                continue
            if ak and per_artist[ak] >= cap:
                continue
            seen_vids.add(vid)
            if sk:
                seen_keys.add(sk)
            if ak:
                per_artist[ak] += 1
            picked.append(cand)
            added += 1
        return added

    shortfall = 0
    for source in FLOW_SOURCES:
        q = quotas[source]
        if q <= 0:
            continue
        got = take_from(source, q, per_artist_cap)
        if source != "favorites":
            shortfall += q - got

    # Gap filling: fill non-favorites shortfall from other enabled non-favorites sources (favorites never fills gaps).
    if shortfall > 0:
        fill_sources = [s for s in FLOW_SOURCES if s != "favorites" and quotas[s] > 0]
        for cap in (per_artist_cap, per_artist_cap + 2):
            for s in fill_sources:
                if shortfall <= 0:
                    break
                shortfall -= take_from(s, shortfall, cap)

    picked_artists = list(dict.fromkeys(
        artist_key(_lead_artist(t)) for t in picked if artist_key(_lead_artist(t))
    ))
    return picked, picked_artists
