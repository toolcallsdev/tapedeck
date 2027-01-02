"""Bridge Two Songs: build a smooth transition path between a start track and an end track.

Modeled on Aurral's `backend/services/songBridge.ts` and `soundGroups/profile.ts`:
- Uses cached audio features (BPM + spectral/chroma profile from Smart Repeat analysis) when available for start,
  end, and enough candidates (`source: "audio"`).
- Falls back cleanly to a multi-dimensional metadata/radio-neighborhood/artist/genre/duration interpolation path
  (`source: "metadata"`) over the user's library, listening history, and YTM song radios.
- Always respects `avoid` (for "Try another mix") and the account's taste blocklist.
"""
from __future__ import annotations

import logging
import math
import re

from .match import norm, song_key
from .models import Track
from .store import artist_key, genre_key

logger = logging.getLogger("tapedeck")

MIN_LENGTH = 5
MAX_LENGTH = 20
DEFAULT_LENGTH = 5


def tempo_cost(gap: float) -> float:
    """Octave-aware tempo distance: half-time/double-time is nearly free (0.07 penalty)."""
    return min(gap, 0.07 + abs(1.0 - gap))


def normalize_profiles(profiles: dict[str, dict]) -> dict[str, dict]:
    """Z-score normalize feature vectors across profiles, clamped to [-3, 3] (Aurral profileNormalizer)."""
    items = list(profiles.values())
    if not items:
        return {}
    dims = len(items[0].get("features") or [])
    if dims == 0:
        return {k: {"bpm": float(v["bpm"]), "features": []} for k, v in profiles.items()}
    means: list[float] = []
    scales: list[float] = []
    n = len(items)
    for i in range(dims):
        s = 0.0
        sq = 0.0
        for p in items:
            val = float(p["features"][i]) if i < len(p["features"]) else 0.0
            s += val
            sq += val * val
        mean = s / n
        scale = math.sqrt(max(1e-8, sq / n - mean * mean))
        means.append(mean)
        scales.append(scale)
    out: dict[str, dict] = {}
    for vid, p in profiles.items():
        feats = []
        raw = p["features"]
        for i in range(dims):
            val = float(raw[i]) if i < len(raw) else 0.0
            z = (val - means[i]) / scales[i]
            feats.append(max(-3.0, min(3.0, z)))
        out[vid] = {"bpm": float(p["bpm"]), "features": feats}
    return out


def profile_distance(a: dict, b: dict) -> float:
    fa, fb = a["features"], b["features"]
    tempo = tempo_cost(abs(math.log2(max(a["bpm"], 1.0) / max(b["bpm"], 1.0))))
    if not fa or not fb:
        return tempo
    dims = min(len(fa), len(fb))
    feat_dist = sum(abs(fa[i] - fb[i]) for i in range(dims)) / dims
    return feat_dist + tempo


def between_profiles(start: dict, end: dict, fraction: float) -> dict:
    gap = math.log2(max(end["bpm"], 1.0) / max(start["bpm"], 1.0))
    step = gap - math.copysign(1.0, gap) if tempo_cost(abs(gap)) < abs(gap) else gap
    bpm = max(start["bpm"], 1.0) * (2.0 ** (step * fraction))
    fs, fe = start["features"], end["features"]
    dims = min(len(fs), len(fe))
    feats = [fs[i] + fraction * (fe[i] - fs[i]) for i in range(dims)]
    return {"bpm": bpm, "features": feats}


def _as_dict(t: Track | dict) -> dict:
    d = t.to_dict() if isinstance(t, Track) else dict(t)
    d.setdefault("kind", "song")
    return d


def _lead(t: dict) -> str:
    arts = t.get("artists") or []
    if isinstance(arts, list) and arts:
        return artist_key(str(arts[0]))
    return artist_key(str(t.get("artist") or ""))


def _tokens(t: dict) -> set[str]:
    toks: set[str] = set()
    for a in t.get("artists") or []:
        if k := artist_key(a):
            toks.add(f"a:{k}")
    if t.get("album") and (k := norm(t["album"])):
        toks.add(f"al:{k}")
    for field in ("genres", "tags"):
        for g in (t.get(field) or []):
            if k := genre_key(g):
                toks.add(f"g:{k}")
    if isinstance(t.get("genre"), str) and t["genre"] and (k := genre_key(t["genre"])):
        toks.add(f"g:{k}")
    return toks


def _jaccard(a: set[str], b: set[str]) -> float:
    if not a or not b:
        return 0.0
    return len(a & b) / len(a | b)


def _duration_norm(t: dict) -> float:
    dur = t.get("duration")
    if isinstance(dur, (int, float)) and not isinstance(dur, bool) and 10 <= dur <= 3600:
        return min(2.0, float(dur) / 240.0)
    return 0.85


def _year_norm(t: dict) -> float:
    raw = t.get("year")
    if raw is not None:
        m = re.search(r"\b(19\d{2}|20\d{2})\b", str(raw))
        if m:
            return (int(m.group(1)) - 1950) / 80.0
    return 0.8


def _vec_dist(a: list[float], b: list[float]) -> float:
    return sum(abs(x - y) for x, y in zip(a, b, strict=True)) / max(1, len(a))


def _vec_lerp(a: list[float], b: list[float], frac: float) -> list[float]:
    return [x + frac * (y - x) for x, y in zip(a, b, strict=True)]


def _build_greedy_path(
    candidates: list[dict],
    first: dict,
    last: dict,
    *,
    middle_count: int,
    avoid: set[str],
    get_vec,
    dist_fn,
    lerp_fn,
) -> list[dict]:
    start_v = get_vec(first["video_id"])
    end_v = get_vec(last["video_id"])
    used_vids = {first["video_id"], last["video_id"]}
    used_keys = {song_key(first), song_key(last)}
    used_artists = {_lead(first), _lead(last)} - {""}

    path = [first]
    prev_v = start_v
    for step in range(1, middle_count + 1):
        frac = step / (middle_count + 1)
        target_v = lerp_fn(start_v, end_v, frac)
        final_hop = step == middle_count
        best = None
        best_v = None
        lowest = float("inf")
        for cand in candidates:
            vid = cand.get("video_id")
            if not vid or vid in used_vids:
                continue
            sk = song_key(cand)
            if sk and sk in used_keys:
                continue
            v = get_vec(vid)
            if v is None:
                continue
            ak = _lead(cand)
            cost = (
                dist_fn(target_v, v)
                + 0.3 * dist_fn(prev_v, v)
                + (0.3 * dist_fn(v, end_v) if final_hop else 0.0)
                + (0.15 if ak and ak in used_artists else 0.0)
                + (0.35 if vid in avoid else 0.0)
            )
            if cost < lowest:
                lowest = cost
                best = cand
                best_v = v
        if best is None:
            break
        path.append(best)
        used_vids.add(best["video_id"])
        if sk := song_key(best):
            used_keys.add(sk)
        if ak := _lead(best):
            used_artists.add(ak)
        prev_v = best_v
    path.append(last)
    return path


def _resolve_track(video_id: str, local_by_id: dict[str, dict], ytm) -> dict:
    if video_id in local_by_id:
        return dict(local_by_id[video_id])
    return _as_dict(ytm.song(video_id))


def bridge_tracks(
    store,
    ytm,
    library_rows: list[dict],
    from_id: str,
    to_id: str,
    *,
    length: int = DEFAULT_LENGTH,
    avoid: list[str] | set[str] | tuple[str, ...] = (),
) -> dict:
    """Compute an ordered transition path from `from_id` to `to_id`."""
    if from_id == to_id:
        raise ValueError("from_id and to_id must be different songs")
    target_len = max(MIN_LENGTH, min(MAX_LENGTH, int(length)))
    avoid_set = {str(v).strip() for v in (avoid or ()) if isinstance(v, str) and v.strip()}
    unwanted = store.unwanted()

    # Build local candidate map (library + scored plays)
    local_by_id: dict[str, dict] = {}
    for row in library_rows:
        vid = row.get("video_id")
        if vid:
            local_by_id[vid] = _as_dict(row)
    for vid, entry in store.track_scores().items():
        if vid not in local_by_id and entry["track"].get("title"):
            local_by_id[vid] = _as_dict(entry["track"])

    first = _resolve_track(from_id, local_by_id, ytm)
    last = _resolve_track(to_id, local_by_id, ytm)

    # Pull YTM radio neighborhoods for from_id and to_id (gracefully tolerate upstream failure if local pool exists)
    from_radio: list[dict] = []
    to_radio: list[dict] = []
    try:
        from_radio = [_as_dict(t) for t in ytm.radio(from_id, 30) if getattr(t, "video_id", None)]
    except Exception:  # noqa: BLE001 - upstream radio failure falls back to local library pool
        logger.debug("bridge from_id radio unavailable for %s", from_id)
    try:
        to_radio = [_as_dict(t) for t in ytm.radio(to_id, 30) if getattr(t, "video_id", None)]
    except Exception:  # noqa: BLE001 - upstream radio failure falls back to local library pool
        logger.debug("bridge to_id radio unavailable for %s", to_id)

    from_ranks: dict[str, float] = {from_id: 1.0}
    to_ranks: dict[str, float] = {to_id: 1.0}
    for i, t in enumerate(from_radio):
        vid = t["video_id"]
        from_ranks.setdefault(vid, max(0.1, 1.0 - i / max(1, len(from_radio) + 1)))
    for i, t in enumerate(to_radio):
        vid = t["video_id"]
        to_ranks.setdefault(vid, max(0.1, 1.0 - i / max(1, len(to_radio) + 1)))

    # Merge candidate pool, filtering taste-blocked artists/genres and disliked songs
    pool_map: dict[str, dict] = {}
    for t in (*from_radio, *to_radio, *local_by_id.values()):
        vid = t.get("video_id")
        if not vid or vid in (from_id, to_id):
            continue
        if unwanted(t):
            continue
        pool_map.setdefault(vid, t)
    candidates = list(pool_map.values())
    middle_count = target_len - 2

    # Try audio-feature path first when cached BPM + timbre/chroma profiles cover from, to, and enough candidates.
    all_ids = [from_id, to_id, *pool_map.keys()]
    raw_profiles = store.audio_features_map(all_ids) if hasattr(store, "audio_features_map") else {}
    if from_id in raw_profiles and to_id in raw_profiles and len(raw_profiles) >= min(target_len, 3):
        norm_profiles = normalize_profiles(raw_profiles)
        audio_cands = [c for c in candidates if c["video_id"] in norm_profiles]
        if len(audio_cands) >= min(middle_count, 1):
            path = _build_greedy_path(
                audio_cands,
                first,
                last,
                middle_count=middle_count,
                avoid=avoid_set,
                get_vec=norm_profiles.get,
                dist_fn=profile_distance,
                lerp_fn=between_profiles,
            )
            return {"from": first, "to": last, "tracks": path, "source": "audio"}

    # Metadata/radio-neighborhood similarity fallback
    first_toks = _tokens(first)
    last_toks = _tokens(last)
    meta_vecs: dict[str, list[float]] = {}
    for t in (first, last, *candidates):
        vid = t["video_id"]
        toks = _tokens(t)
        f_sim = max(from_ranks.get(vid, 0.0), _jaccard(toks, first_toks))
        t_sim = max(to_ranks.get(vid, 0.0), _jaccard(toks, last_toks))
        # Coordinate 0: transition progress 0.0 (near start) -> 1.0 (near end)
        denom = f_sim + t_sim
        progress = 0.5 if denom <= 1e-6 else t_sim / denom
        # Coordinate 1: overall relevance to either endpoint (higher is closer to bridge manifold)
        relevance = min(1.0, 0.5 * (f_sim + t_sim))
        meta_vecs[vid] = [
            progress * 2.0,
            relevance,
            _duration_norm(t),
            _year_norm(t),
        ]
    # Anchor endpoints firmly at 0.0 and 1.0 on the progress axis
    meta_vecs[from_id][0] = 0.0
    meta_vecs[from_id][1] = 1.0
    meta_vecs[to_id][0] = 2.0
    meta_vecs[to_id][1] = 1.0

    path = _build_greedy_path(
        candidates,
        first,
        last,
        middle_count=middle_count,
        avoid=avoid_set,
        get_vec=meta_vecs.get,
        dist_fn=_vec_dist,
        lerp_fn=_vec_lerp,
    )
    return {"from": first, "to": last, "tracks": path, "source": "metadata"}


def bridge_seeds(
    store,
    ytm,
    library_rows: list[dict],
    q: str = "",
    limit: int = 12,
) -> list[dict]:
    """Candidate seed songs for Bridge Two Songs from recent plays, library, and optional search."""
    unwanted = store.unwanted()
    query = (q or "").strip()
    q_low = query.casefold()
    out: list[dict] = []
    seen: set[str] = set()

    def add(t: dict) -> None:
        vid = t.get("video_id")
        if not vid or vid in seen or len(out) >= limit:
            return
        if not (t.get("title") or "").strip() or unwanted(t):
            return
        if q_low:
            hay = f"{t.get('title') or ''} {' '.join(t.get('artists') or [])} {t.get('album') or ''}".casefold()
            if q_low not in hay:
                return
        seen.add(vid)
        out.append(t)

    for r in store.recent_songs(max(limit * 2, 24)):
        add(_as_dict(r))
    for r in library_rows:
        add(_as_dict(r))
        if len(out) >= limit:
            break
    if query and len(out) < limit and hasattr(ytm, "search"):
        try:
            for hit in ytm.search(query, limit=limit):
                t = _as_dict(hit)
                vid = t.get("video_id")
                if vid and vid not in seen and not unwanted(t):
                    seen.add(vid)
                    out.append(t)
                    if len(out) >= limit:
                        break
        except Exception:  # noqa: BLE001 - upstream search failure falls back to local seeds
            logger.debug("bridge seed search unavailable for %r", query)
    return out[:limit]
