"""Genius v3: your own home feed, anonymous, built the way YouTube's recommender is described.

Seeds come from what you do in tapedeck (finishes, likes, skips, downloads), never from an account or Navidrome.
Candidates come from anonymous YouTube Music (song radios, artist radios, related artists, artist pages), whose
radios already carry everyone's co-listening. Then one ranker scores every candidate, following "Deep Neural Networks
for YouTube Recommendations" (Covington et al., 2016) and "On YouTube's recommendation system" (2021):
- which sources nominated a song and how high (consensus across your radios wins);
- your history with its artist: how much you finish and like them versus skip them ("valued" listening, not clicks);
- churn: a song shown on earlier feeds that you didn't play sinks, so successive feeds aren't identical;
- explore/exploit (Spotify's bandit framing): a share of every list goes to artists you've never played.
Shelves: Quick picks, Listen again (favourites you haven't played lately), artist mixes, a time-of-day row, Because
you played (your most recent), New to you, new releases, albums, related artists, then YouTube Music's own shelves.
A cold start (no history yet) leads with YouTube Music's public catalog (trending, new releases, moods, charts) and
its anonymous home shelves, the same for everyone. Those catalog rows thin out as your plays add up (WARM_UP).
"""
import collections
import logging
import random
import re
import time
from concurrent.futures import ThreadPoolExecutor

from .match import clean_title, norm, song_key
from .models import Track
from .outside import SOURCE_WEIGHT

PICKS = 25
SHELF_SIZE = 20
SEEDS = 6
ARTIST_MIXES = 3
EXPLORE_SHARE = 0.2          # of Quick picks, from artists you have never played
CHURN_DECAY = 0.7            # score kept per earlier impression you didn't act on
LISTEN_AGAIN_AFTER = 3 * 86400
OUTSIDE_SEEDS = SEEDS        # ask Spotify/SoundCloud for every seed so their co-listening graph leads
OUTSIDE_NEW_PER_SEED = 15    # songs only another service suggested, matched to YouTube Music, per seed and service
FOLLOW_AFFINITY = 0.5        # an artist you followed elsewhere, as if you had played them a little
OUTSIDE_BUDGET = 35.0        # seconds a cold feed build may spend on other services; warm SQLite cache is instant
RECENT_WINDOW = 7 * 86400    # artists played in the last 7 days get a recency boost in _Ranker
WARM_UP = 12                 # songs with history before Discover is all yours; until then public catalog rows blend in
logger = logging.getLogger("tapedeck")

_VIDEO_UPLOAD_RE = re.compile(
    r"\b(official\s+(music\s+)?video|lyric\s+video|music\s+video|visuali[sz]er|m/v|(?:video|song|mv)\s+reaction)\b"
    r"|[\(\[\|]\s*(?:reaction|interview)\b",
    re.IGNORECASE,
)

_song_key = song_key  # backward-compatible re-export (preserves variants via match.song_key)


def _d(t: Track | dict) -> dict:
    return t.to_dict() if isinstance(t, Track) else dict(t)


def _lead(t: dict) -> str:
    return norm((t.get("artists") or [""])[0])


def _near(t: dict, orbit: set[str]) -> bool:
    """A YTM card names its artists in `artists` (songs) or a "A, B and C" description (playlists)."""
    for a in t.get("artists") or []:
        na = norm(a)
        if na and na in orbit:  # "Earth, Wind & Fire" is one artist
            return True
        if t.get("kind") == "playlist" and any(
            (nk := norm(n)) and nk in orbit for n in re.split(r",|&| and |•", a) if n.strip()
        ):
            return True
    return False


def _year(v) -> int | None:
    m = re.match(r"\s*(\d{4})", str(v or ""))
    return int(m.group(1)) if m else None


def _history(store, keep: set[str]) -> dict:
    """Per song: last play time and the hours you play it; per artist: plays, finishes, skips. Only songs in `keep`
    (your scored history after privacy filtering) count, so a private song can't shape anything."""
    if hasattr(store, "history_summary"):
        return store.history_summary(keep)
    last: dict[str, float] = {}
    hours: dict[str, collections.Counter] = {}
    artists: dict[str, collections.Counter] = {}
    if not keep:
        return {"last": last, "hours": hours, "artists": artists}
    for r in store.db.execute(
        "SELECT video_id, artist, artist_id, event, ts FROM events "
        "WHERE account=? AND event IN ('play', 'finish', 'skip')",
        (store.account,),
    ):
        v = r["video_id"]
        if v not in keep:
            continue
        if r["event"] in ("play", "finish"):
            last[v] = max(last.get(v, 0.0), r["ts"])
            hours.setdefault(v, collections.Counter())[time.localtime(r["ts"]).tm_hour] += 1
        for k in {r["artist_id"], norm((r["artist"] or "").split(",")[0])} - {None, ""}:
            artists.setdefault(k, collections.Counter())[r["event"]] += 1
    return {"last": last, "hours": hours, "artists": artists}


def _artist_skip_rate(stats: collections.Counter | None) -> float:
    if not stats:
        return 0.0
    return stats["skip"] / (stats["play"] + stats["skip"] + 2)  # smoothed: one skip of a new artist isn't a verdict


def _bucket(hour: int) -> tuple[str, range | tuple]:
    if 5 <= hour < 12:
        return "Your mornings", range(5, 12)
    if 12 <= hour < 18:
        return "This afternoon", range(12, 18)
    if 18 <= hour < 23:
        return "Tonight", range(18, 23)
    return "Late night", (23, 0, 1, 2, 3, 4)


def pick_seeds(scores: dict[str, dict], rng: random.Random, n: int = SEEDS, pool: int = 12) -> list[dict]:
    """Weighted pick from the top of your history, one song per lead artist, so each refresh leans on different
    favourites and one artist can't take over the page."""
    ranked = sorted((e for e in scores.values() if e["score"] > 0 and e["track"].get("title")),
                    key=lambda e: -e["score"])
    # Deduplicate by lead artist before slicing [:pool], so listening to one 12-track album can't crowd out other artists.
    top, seen_artists = [], set()
    for e in ranked:
        lead = _lead(e["track"])
        if lead in seen_artists:
            continue
        seen_artists.add(lead)
        top.append(e)
        if len(top) >= pool:
            break
    seeds = []
    while top and len(seeds) < n:
        e = rng.choices(top, weights=[x["score"] for x in top])[0]
        top.remove(e)
        seeds.append(e)
    return seeds


class _Pool:
    """Stage 1, candidate generation: every source nominates songs with a position score."""

    def __init__(self):
        self.c: dict[str, dict] = {}

    def add(self, source: str, tracks: list[dict], weight: float = 1.0):
        n = len(tracks)
        for pos, t in enumerate(tracks):
            v = t.get("video_id")
            if not v:
                continue
            e = self.c.setdefault(v, {"track": t, "sources": {}})
            e["sources"][source] = max(e["sources"].get(source, 0.0), weight * (1 - pos / (n + 1)))


class _Ranker:
    """Stage 2, ranking: one score per candidate from sources, your artist history, recency, and impressions."""

    def __init__(self, pool: _Pool, affinity: dict[str, float], hist: dict, shown: dict[str, float],
                 recent_artists: set[str] | None = None):
        recent = recent_artists or set()
        self.score: dict[str, float] = {}
        for v, e in pool.c.items():
            t, src = e["track"], e["sources"]
            lead = _lead(t)
            s = sum(src.values()) + 0.5 * (len(src) - 1)                       # nominated by more, ranked higher
            s += 0.2 * max(min(affinity.get(lead, 0.0), 5.0), -5.0)            # your history with the artist
            if lead and lead in recent:
                s += 0.35                                                       # recent 7-day taste boost
            stats = hist["artists"].get(t.get("artist_id")) or hist["artists"].get(lead)
            s -= 1.5 * _artist_skip_rate(stats)                                 # ...and how often you skip them
            if s > 0:                                                           # shown before, not played:
                s *= CHURN_DECAY ** shown.get(v, 0.0)                           # each impression costs 30 %
            self.score[v] = s

    def order(self, tracks: list[dict]) -> list[dict]:
        return sorted(tracks, key=lambda t: -self.score.get(t.get("video_id"), -99))


class _Used:
    """Songs already placed on the page, by id and by song key (another upload of the same song)."""

    def __init__(self, banned: set[str], known_keys: set[str]):
        self.banned, self.ids, self.keys = banned, set(), set(known_keys)

    def free(self, t: dict) -> bool:
        v = t.get("video_id")
        return bool(v) and v not in self.banned and v not in self.ids and _song_key(t) not in self.keys

    def mark(self, t: dict):
        if t.get("video_id"):
            self.ids.add(t["video_id"])
            self.keys.add(_song_key(t))

    @staticmethod
    def _is_playable_song(t: dict) -> bool:
        """Accept album tracks and legitimate non-album singles, while still rejecting raw music-video uploads."""
        if t.get("album"):
            return True
        title = (t.get("title") or "").strip()
        return bool(title and (t.get("artists") or []) and not _VIDEO_UPLOAD_RE.search(title))

    def take(self, tracks, n: int, per_artist: int = 3) -> list[dict]:
        """Up to n free songs, at most `per_artist` per lead artist."""
        out, artists = [], collections.Counter()
        for t in tracks:
            if len(out) >= n:
                break
            if self.free(t) and self._is_playable_song(t) and artists[_lead(t)] < per_artist:
                artists[_lead(t)] += 1
                self.mark(t)
                out.append(t)
        return out


def _cluster_seeds(seed_neighbors: dict[str, set[str]], seeds: list[dict]) -> list[list[dict]]:
    """Group seeds whose Spotify/YTM radios share neighbor artists/tracks into cohesive vibe clusters."""
    by_id = {s["track"]["video_id"]: s for s in seeds if s["track"].get("video_id")}
    ids = list(by_id)
    adj: dict[str, set[str]] = {vid: set() for vid in ids}
    for i, a in enumerate(ids):
        na = seed_neighbors.get(a) or set()
        if not na:
            continue
        for b in ids[i + 1:]:
            nb = seed_neighbors.get(b) or set()
            if not nb:
                continue
            overlap = len(na & nb)
            # Share at least 2 distinct neighbors (beyond any universal track) or >= 20% overlap.
            if overlap >= 2 and (overlap / min(len(na), len(nb))) >= 0.2:
                adj[a].add(b)
                adj[b].add(a)
    seen: set[str] = set()
    clusters: list[list[dict]] = []
    for vid in ids:
        if vid in seen:
            continue
        comp, stack = [], [vid]
        seen.add(vid)
        while stack:
            cur = stack.pop()
            comp.append(by_id[cur])
            for nxt in adj[cur]:
                if nxt not in seen:
                    seen.add(nxt)
                    stack.append(nxt)
        clusters.append(comp)
    clusters.sort(key=lambda c: (-len(c), -sum(x["score"] for x in c)))
    return clusters


def pick_seeds_from_picks(ytm, picks: list[dict], n: int, taken: set[str], exclude=None) -> list[dict]:
    """Onboarding picks as seeds while your own history is thin: each picked artist's top song, from their artist
    page (one per artist, in the order picked). A pick a privacy rule hides is never looked up."""
    from .ytm import _track  # the artist page's song rows have the radio row shape
    out, tries = [], 0
    for p in picks:
        if len(out) >= n or tries >= 2 * n:
            break
        aid, name = p.get("artist_id"), p.get("name") or ""
        if not aid or norm(name) in taken:
            continue
        if exclude and exclude({"kind": "artist", "title": name, "artist_id": aid, "artists": [name]}):
            continue
        tries += 1
        try:
            page = ytm.artist(aid) or {}
        except Exception:
            logger.exception("artist page for pick %s unavailable", aid)
            continue
        songs = []
        for r in (page.get("songs") or {}).get("results") or []:
            if not r.get("videoId"):
                continue
            try:
                t = _d(_track(r))
            except Exception:
                logger.exception("unreadable song row on artist %s; skipped", aid)
                continue
            if not (exclude and exclude(t)):
                songs.append(t)
        # Their own song, not a collaboration another artist leads: the mix is named after the seed's lead artist.
        own = [t for t in songs if _lead(t) == norm(name)]
        if own or songs:
            t = (own or songs)[0]
            if own:
                t["artist_id"] = aid
            out.append({"score": 1.0, "track": t})
            if k := norm(name):
                taken.add(k)
    return out


def catalog_rows(known: int) -> float:
    """Share of the public catalog rows Discover shows when `known` songs have history: all of them at 0, none
    from WARM_UP on."""
    return max(0.0, (WARM_UP - known) / WARM_UP)


def _song_seed(ytm, track: dict, exclude) -> dict:
    """A music video's radio is all videos; radio from its album track instead, unless that track is private."""
    if track.get("album") or not hasattr(ytm, "song_version"):
        return track
    try:
        song = ytm.song_version({**track, "title": clean_title(track.get("title") or "")})
    except Exception:
        logger.exception("no song version for %s; using the video", track.get("video_id"))
        return track
    if not song or (exclude and exclude(song)):
        return track
    return song


def _add_affinity(affinity: dict[str, float], name: str, delta: float) -> str:
    k = norm(name)
    if k:
        affinity[k] = affinity.get(k, 0.0) + delta
    return k


def build(store, ytm, owned: set[str], rng: random.Random | None = None, exclude=None,
          shown: dict[str, float] | None = None, outside=None, resolve=None, outside_artist=None,
          personal_home=None, catalog=None) -> dict:
    """exclude(track_dict) -> True drops that history entry before anything is derived from it. The agent feed
    passes the privacy filter here, so a private song can't even shape what agents are recommended.
    shown: video_id -> how often earlier feeds showed it (decayed); those sink unless you played them.
    outside(seed) -> {service: [tracks]} and resolve(track) -> YouTube Music audio track: other services' votes
    for the first OUTSIDE_SEEDS seeds (outside.py). outside_artist(seed): the same for artist mixes.
    catalog() -> YouTube Music's public shelves (YTM.catalog); shown while you have fewer than WARM_UP songs."""
    rng = rng or random.Random()
    shown = shown or {}
    now = time.time()
    scores = store.track_scores(owned)
    if exclude:
        scores = {v: e for v, e in scores.items() if not exclude(e["track"])}
    hist = _history(store, set(scores))
    raw_banned = store.recent_skips() | store.disliked()
    if exclude:
        # Private disliked/skipped songs must not create presence gaps in public catalog shelves for agents.
        hidden_banned = ({t["video_id"] for t in store.titles(raw_banned) if exclude(t)}
                         if hasattr(store, "titles") else set())
        hidden_banned |= {v for v in raw_banned if exclude({"video_id": v, "title": "", "artists": []})}
        raw_banned = raw_banned - hidden_banned
    banned = raw_banned | set(scores)  # nothing you already know comes back as new
    known_keys = {_song_key(e["track"]) for e in scores.values() if e["track"].get("title")}
    if hasattr(store, "titles"):  # disliked songs aren't in scores; their other uploads mustn't come back either
        known_keys |= {_song_key(t) for t in store.titles(store.disliked()) if not (exclude and exclude(t))}
    affinity: dict[str, float] = {}
    for e in scores.values():
        for a in e["track"].get("artists") or []:
            _add_affinity(affinity, a, e["score"])
    # Artists you followed on another service (a library import): they count as yours, and fill artist-mix slots
    # your plays leave empty, so someone who has only followed artists still gets mixes on day one.
    followed = [a for a in (store.followed_artists() if hasattr(store, "followed_artists") else [])
                if a.get("artist_id") and not (exclude and exclude(
                    {"kind": "artist", "title": a["name"], "artists": [a["name"]], "artist_id": a["artist_id"]}))]
    for a in followed:
        _add_affinity(affinity, a["name"], FOLLOW_AFFINITY)
    known_artists = (set(affinity) | set(hist["artists"])) - {""}
    played_albums = {norm(e["track"].get("album") or "") for e in scores.values()} - {""}

    seeds = pick_seeds(scores, rng)
    # A new listener's onboarding picks top the seeds up until their own history gives at least half of them.
    picked = []
    if len(seeds) < SEEDS // 2 and hasattr(store, "picks"):
        picked = pick_seeds_from_picks(ytm, store.picks(), SEEDS - len(seeds),
                                       {_lead(s["track"]) for s in seeds} - {""}, exclude)
        for e in picked:
            for a in e["track"].get("artists") or []:
                k = _add_affinity(affinity, a, e["score"])
                if k:
                    known_artists.add(k)
        seeds += picked
    # Day-1 imported Spotify history seeding: top songs from imported listening history seed Genius immediately.
    if len(seeds) < SEEDS and resolve and hasattr(store, "top_outside_tracks"):
        taken_artists = {_lead(s["track"]) for s in seeds} - {""}
        taken_vids = {s["track"]["video_id"] for s in seeds if s["track"].get("video_id")}
        for imp in store.top_outside_tracks(max(SEEDS * 4, 24)):
            if len(seeds) >= SEEDS:
                break
            if exclude and exclude(imp):
                continue
            lead_k = _lead(imp)
            if not lead_k or lead_k in taken_artists:
                continue
            matched = resolve(imp)
            if not matched or not matched.get("video_id") or (exclude and exclude(matched)):
                continue
            vid = matched["video_id"]
            matched_lead = _lead(matched)
            if vid in banned or vid in taken_vids or _song_key(matched) in known_keys:
                continue
            if matched_lead and matched_lead in taken_artists:
                continue
            taken_artists.add(lead_k)
            if matched_lead:
                taken_artists.add(matched_lead)
            taken_vids.add(vid)
            score_val = min(3.0, 0.8 + 0.2 * (imp.get("plays") or 1))
            seeds.append({"score": score_val, "track": matched})
            for a in matched.get("artists") or []:
                k = _add_affinity(affinity, a, score_val)
                if k:
                    known_artists.add(k)
    shelves: list[dict] = []
    used = _Used(banned, known_keys)
    from .ytm import cover_url  # local import keeps genius testable with a fake ytm

    if seeds or followed:
        pool = _Pool()
        radios: list[tuple[dict, list[dict]]] = []
        outside_deadline = time.monotonic() + OUTSIDE_BUDGET

        def radio_for(entry: dict, source: str, *, resolved_seed: dict | None = None) -> list[dict]:
            seed = resolved_seed if resolved_seed is not None else _song_seed(ytm, entry["track"], exclude)
            try:
                tracks = [_d(t) for t in ytm.radio(seed["video_id"])]
            except Exception:
                logger.exception("radio for seed %s failed; skipping it", seed.get("video_id"))
                return []
            tracks = [t for t in tracks if t.get("video_id") not in (seed["video_id"], entry["track"]["video_id"])]
            weight = max(entry["score"], 0.1) ** 0.5
            pool.add(source, tracks, weight)
            return tracks

        def vote_outside(seed: dict, source: str, weight: float, ask=None, votes: dict | None = None) -> list[dict]:
            """Other services' answers for the same seed vote too (Spotify's radio, SoundCloud's related tracks; or
            Spotify's artist radio for a mix). A song already in the pool gains that service's vote, so agreement
            ranks higher; a few new ones are matched to their YouTube Music audio track and join. Returns them."""
            if time.monotonic() > outside_deadline:  # a cold match cache mustn't make the first feed take minutes
                return []
            if votes is None:
                try:
                    votes = (ask or outside)(seed)
                except Exception:
                    logger.exception("outside recommendations for %s failed", seed.get("video_id"))
                    return []
            by_key = {_song_key(e["track"]): e["track"] for e in pool.c.values()}
            seed_key, joined = _song_key(seed), []
            for name, found in (votes or {}).items():
                mapped, new = [], 0
                for t in found:
                    k = _song_key(t)
                    parts = k.split("|")
                    if k == seed_key or not parts[0] or len(parts) < 2 or not parts[1]:  # no title or no artist: unmatchable
                        continue
                    if k in known_keys:
                        continue
                    hit = by_key.get(k)
                    if not hit and resolve and new < OUTSIDE_NEW_PER_SEED:
                        if time.monotonic() > outside_deadline:
                            break
                        new += 1
                        hit = resolve(t)
                        if hit:
                            by_key[k] = hit
                            by_key[_song_key(hit)] = hit
                    if hit:
                        mapped.append(hit)
                pool.add(f"{name}:{source.split(':', 1)[-1]}", mapped, weight * SOURCE_WEIGHT.get(name, 0.5))
                joined += mapped
            return joined

        # Overlap outside seed lookups with YTM song radios so cold outside calls don't serialize behind YTM.
        seed_pairs = [(s, _song_seed(ytm, s["track"], exclude)) for s in seeds]
        seed_tracks: dict[str, list[dict]] = {}
        seed_neighbors: dict[str, set[str]] = {}
        outside_pool = (ThreadPoolExecutor(max_workers=OUTSIDE_SEEDS, thread_name_prefix="genius-outside")
                        if outside and seed_pairs else None)
        outside_futs: list[tuple[dict, str, str, float, object]] = []
        try:
            if outside_pool is not None:
                for s, seed in seed_pairs[:OUTSIDE_SEEDS]:
                    vid = s["track"]["video_id"]
                    weight = max(s["score"], 0.1) ** 0.5
                    outside_futs.append((seed, vid, f"radio:{vid}", weight, outside_pool.submit(outside, seed)))

            for s, seed in seed_pairs:
                vid = s["track"]["video_id"]
                tracks = radio_for(s, f"radio:{vid}", resolved_seed=seed)
                if tracks:
                    radios.append((s, tracks))
                    seed_tracks.setdefault(vid, []).extend(tracks)
                    seed_neighbors.setdefault(vid, set()).update(_lead(t) for t in tracks if _lead(t))

            for seed, vid, source, weight, fut in outside_futs:
                remaining = outside_deadline - time.monotonic()
                if remaining <= 0:
                    fut.cancel()
                    continue
                try:
                    votes = fut.result(timeout=remaining)
                except Exception:
                    logger.exception("outside recommendations for %s failed", seed.get("video_id"))
                    fut.cancel()
                    continue
                joined = vote_outside(seed, source, weight, votes=votes)
                if joined:
                    seed_tracks.setdefault(vid, []).extend(joined)
                    # Prefer outside Spotify/SoundCloud neighbors for vibe clustering (less noise than generic YTM).
                    seed_neighbors[vid] = {_song_key(t) for t in joined} | {_lead(t) for t in joined if _lead(t)}
        finally:
            if outside_pool is not None:
                outside_pool.shutdown(wait=False, cancel_futures=True)

        # Artist mixes: YouTube Music's artist radio, led by that artist with the artists around them.
        top_artists, seen_ids = [], set()
        for s in sorted(seeds, key=lambda s: -affinity.get(_lead(s["track"]), 0.0)):
            aid = s["track"].get("artist_id")
            if aid and aid not in seen_ids:
                seen_ids.add(aid)
                top_artists.append(s)
        spare = [a for a in followed if a["artist_id"] not in seen_ids]
        for a in rng.sample(spare, min(len(spare), max(0, ARTIST_MIXES - len(top_artists)))):
            seen_ids.add(a["artist_id"])
            top_artists.append({"followed": True, "score": 0.0, "track": {
                "kind": "artist", "title": a["name"], "artists": [a["name"]], "artist_id": a["artist_id"]}})
        pages: dict[str, dict] = {}

        def page(aid: str) -> dict:
            if aid not in pages:
                try:
                    pages[aid] = ytm.artist(aid) or {}
                except Exception:
                    logger.exception("artist page for %s unavailable", aid)
                    pages[aid] = {}
            return pages[aid]

        artist_mixes = []
        for s in top_artists[:ARTIST_MIXES]:
            aid = s["track"]["artist_id"]
            rid = page(aid).get("radioId")
            tracks = []
            if rid and hasattr(ytm, "artist_radio"):
                try:
                    tracks = [_d(t) for t in ytm.artist_radio(rid)]
                except Exception:
                    logger.exception("artist mix for %s unavailable", aid)
            pool.add(f"artist:{aid}", tracks, 0.8)
            if outside_artist and not s.get("followed"):  # Spotify's artist radio for the same artist joins the mix
                have = {t.get("video_id") for t in tracks}
                for t in vote_outside(s["track"], f"artist:{aid}", 0.8, ask=outside_artist):
                    if t.get("video_id") not in have:
                        have.add(t.get("video_id"))
                        tracks.append(t)
            if tracks:
                artist_mixes.append((s, tracks))

        # A row for this time of day: radio from what you play at this hour (YouTube Music's moments and moods).
        moment = None
        title, hours = _bucket(time.localtime(now).tm_hour)
        at_hour = collections.Counter()
        for v, hs in hist["hours"].items():
            n = sum(c for h, c in hs.items() if h in hours)
            if n and v in scores and scores[v]["score"] > 0:
                at_hour[v] = n * scores[v]["score"]
        seed_ids = {s["track"]["video_id"] for s in seeds}
        moment_tries = 0
        for v, _ in at_hour.most_common(10):
            if v not in seed_ids:
                moment_tries += 1
                tracks = radio_for(scores[v], "moment")
                if tracks:
                    moment = (title, scores[v], tracks)
                    break
                if moment_tries >= 3:
                    break

        # Because you played: gather radios BEFORE constructing _Ranker so fresh recent tracks get scored cleanly.
        by_seed = {s["track"]["video_id"]: (s, t) for s, t in radios}
        if moment:
            by_seed.setdefault(moment[1]["track"]["video_id"], (moment[1], moment[2]))
        recent = []
        for v in sorted(hist["last"], key=lambda v: -hist["last"][v]):
            if len(recent) >= 2:
                break
            if v not in scores or scores[v]["score"] <= 0 or not scores[v]["track"].get("title"):
                continue
            if v in by_seed:
                recent.append(by_seed[v])
            else:
                tracks = radio_for(scores[v], f"recent:{v}")
                if tracks:
                    recent.append((scores[v], tracks))

        # New to you (explore): top songs of related artists you have never played.
        explore: list[dict] = []
        lead = top_artists[0] if top_artists else None
        related = []
        if lead:
            related = [r for r in (page(lead["track"]["artist_id"]).get("related") or {}).get("results") or []
                       if r.get("browseId")]
            from .ytm import (
                _track,  # the artist page's song rows have the radio row shape
            )
            for r in [r for r in related if norm(r.get("title") or "") not in known_artists][:5]:
                for x in ((page(r["browseId"]).get("songs") or {}).get("results") or [])[:3]:
                    try:
                        if x.get("videoId"):
                            explore.append(_d(_track(x)))
                    except Exception:
                        logger.exception("unreadable song row on artist %s; skipped", r.get("browseId"))
            pool.add("explore", explore, 0.7)

        recent_artists = {
            _lead(scores[v]["track"])
            for v, ts in hist["last"].items()
            if now - ts <= RECENT_WINDOW and v in scores and _lead(scores[v]["track"])
        }
        rank = _Ranker(pool, affinity, hist, shown, recent_artists=recent_artists)

        # Quick picks: the top of the ranking, with a fixed share for artists you've never played.
        ranked = rank.order([e["track"] for e in pool.c.values()])
        # Exploit first (artists you play, songs you haven't heard), then a fixed explore share (Spotify's bandit
        # framing); only if your artists run out does the rest come from new artists.
        new_slots = int(PICKS * EXPLORE_SHARE)
        picks = used.take([t for t in ranked if _lead(t) in known_artists], PICKS - new_slots, per_artist=3)
        picks += used.take([t for t in ranked if _lead(t) not in known_artists], PICKS - len(picks), per_artist=1)
        picks = rank.order(picks)
        if picks and picked and len(picked) == len(seeds):  # every seed came from onboarding picks
            names = [(e["track"].get("artists") or [""])[0] for e in picked][:2]
            shelves.append({"id": "genius-mix", "title": "From your picks",
                            "subtitle": f"{', '.join(names)} and artists like them", "items": picks})
        elif picks:
            shelves.append({"id": "genius-mix", "title": "Quick picks", "subtitle": "Picked for you, right now",
                            "items": picks})

        # Listen again: favourites you haven't played for a while, longest-missed first among the most loved.
        again = []
        for v, e in scores.items():
            if v not in hist["last"]:
                continue  # liked or downloaded but never played: not "again"
            gap = now - hist["last"][v]
            if e["score"] > 0 and e["track"].get("title") and gap >= LISTEN_AGAIN_AFTER:
                again.append((e["score"] * min(gap / 86400, 30) ** 0.5, {**e["track"], "kind": "song"}))
        again = [t for _, t in sorted(again, key=lambda x: -x[0])][:SHELF_SIZE]
        if again:
            shelves.append({"id": "listen-again", "title": "Listen again", "subtitle": "Favourites you haven't played lately",
                            "owner_only": True, "items": again})

        # Vibe-clustered mixes: keep distinct multi-seed moods/genres in separate shelves instead of one blended pool.
        clusters = [c for c in _cluster_seeds(seed_neighbors, seeds) if len(c) >= 2]
        if len(clusters) >= 2:
            for ci, cluster in enumerate(clusters[:3], start=1):
                cands = [t for s in cluster for t in seed_tracks.get(s["track"]["video_id"], [])]
                items = used.take(rank.order(cands), SHELF_SIZE, per_artist=3)
                if len(items) < 3:
                    continue
                names = [(s["track"].get("artists") or [""])[0] for s in cluster if (s["track"].get("artists") or [""])[0]]
                label = " & ".join(names[:2]) if names else f"Vibe {ci}"
                shelves.append({
                    "id": f"vibe-{ci}",
                    "title": f"{label} Vibe",
                    "subtitle": "Cohesive mix from Spotify & YouTube radios",
                    "seeds": [s["track"] for s in cluster],
                    "items": items,
                })

        for s, tracks in artist_mixes:
            name = (s["track"].get("artists") or ["This artist"])[0]
            items = used.take(rank.order(tracks), SHELF_SIZE, per_artist=5)
            if items:
                shelves.append({"id": f"mix-{s['track']['artist_id']}", "title": f"{name} Mix",
                                "subtitle": f"{name} and artists like them", "seed": s["track"], "items": items})

        if moment:
            title, seed, tracks = moment
            items = used.take(rank.order(tracks), SHELF_SIZE)
            if items:
                shelves.append({"id": "moment", "title": title,
                                "subtitle": f"Like {clean_title(seed['track']['title'])}, which you play around now",
                                "seed": seed["track"], "items": items})

        for s, tracks in recent:
            items = used.take(rank.order(tracks), SHELF_SIZE)
            if items:
                shelves.append({"id": f"because-{s['track']['video_id']}",
                                "title": f"Because you played {clean_title(s['track']['title'])}",
                                "subtitle": ", ".join(s["track"].get("artists") or []),
                                "seed": s["track"], "items": items})

        items = used.take(rank.order(explore), SHELF_SIZE, per_artist=2)
        if items and lead:
            shelves.append({"id": "new-to-you", "title": "New to you",
                            "subtitle": f"Artists you haven't played, near {(lead['track'].get('artists') or [''])[0]}",
                            "seed": lead["track"], "items": items})

        # New from artists you play: singles and albums from this year or last, taking turns between artists.
        this_year = time.gmtime(now).tm_year
        by_artist: dict[str, list] = {}
        seen_albums: set[str] = set()
        for s in top_artists[:5]:
            aid = s["track"]["artist_id"]
            name = (s["track"].get("artists") or [page(aid).get("name") or ""])[0]
            for kind in ("singles", "albums"):
                for r in (page(aid).get(kind) or {}).get("results") or []:
                    year, bid = _year(r.get("year")), r.get("browseId")
                    if not bid or bid in seen_albums or not year or year < this_year - 1:
                        continue
                    seen_albums.add(bid)
                    by_artist.setdefault(aid, []).append((year, {
                        "title": r.get("title") or "", "kind": "album", "album_id": bid, "album": r.get("title") or "",
                        "artists": [name], "artist_id": aid, "cover": cover_url(r.get("thumbnails")), "year": str(year)}))
        groups = [[a for _, a in sorted(g, key=lambda x: -x[0])][:3] for g in by_artist.values()]
        turns = [g[i] for i in range(3) for g in groups if i < len(g)]
        if turns:
            shelves.append({"id": "new-releases", "title": "New from artists you play",
                            "subtitle": "Singles and albums from this year and last", "items": turns[:SHELF_SIZE]})

        # Albums for you: the albums the ranking keeps landing on, minus ones you already play.
        album_votes: dict[str, dict] = {}
        for t in ranked[:150]:
            if t.get("video_id") in banned or _song_key(t) in known_keys:
                continue
            aid, name = t.get("album_id"), t.get("album")
            if not aid or not name or norm(name) in played_albums or aid in seen_albums:
                continue
            a = album_votes.setdefault(aid, {"score": 0.0, "item": {
                "title": name, "kind": "album", "album_id": aid, "album": name, "artists": (t.get("artists") or [])[:1],
                "artist_id": t.get("artist_id"), "cover": t.get("cover")}})
            a["score"] += max(rank.score.get(t["video_id"], 0.0), 0.0)
        albums = [a["item"] for a in sorted(album_votes.values(), key=lambda a: -a["score"]) if a["score"] > 0][:12]
        if albums:
            shelves.append({"id": "albums-for-you", "title": "Albums for you",
                            "subtitle": "Where your radios keep landing", "items": albums})

        if lead and related:
            lead_name = (lead["track"].get("artists") or [None])[0] or page(lead["track"]["artist_id"]).get("name")
            if lead_name:
                shelves.append({"id": f"artists-like-{lead['track']['artist_id']}",
                                "title": f"Artists like {lead_name}",
                                "seed": lead["track"],
                                "items": [{"title": r.get("title") or "", "kind": "artist", "artist_id": r.get("browseId"),
                                           "cover": cover_url(r.get("thumbnails")), "artists": []} for r in related]})

    orbit = set(known_artists) - {""}
    if seeds or followed:
        orbit |= {_lead(e["track"]) for e in pool.c.values()} - {""}

    # The public catalog fills Discover for a new listener, then gives way: with n of WARM_UP songs played, it keeps
    # (WARM_UP - n) / WARM_UP of its rows, after your own shelves.
    # Only songs that count for you (the ones pick_seeds can use): skips and a like taken back don't make you known.
    liked = sum(1 for e in scores.values() if e["score"] > 0 and e["track"].get("title"))
    show = catalog_rows(liked)
    public_rows = 0
    if catalog and show:
        try:
            public = catalog()
        except Exception:
            logger.exception("YouTube Music's public catalog is unavailable")
            public = []
        public = public[: max(1, round(len(public) * show))]
        for c in public:
            items, seen_vids, seen_keys = [], set(), set()
            for t in (_d(x) for x in c["items"]):
                if len(items) >= SHELF_SIZE:
                    break
                v = t.get("video_id")
                if v:
                    k = _song_key(t)
                    if not used.free(t) or v in seen_vids or k in seen_keys:
                        continue
                    seen_vids.add(v)
                    seen_keys.add(k)
                items.append(t)
            if items:
                for t in items:
                    if t.get("video_id"):
                        used.mark(t)
                sub = ("Popular on YouTube Music right now" if not liked
                       else "From YouTube Music while Genius learns what you like")
                shelves.append({"id": c["id"], "title": c["title"], "subtitle": sub, "items": items})
                public_rows += 1

    # personal_home(): the home page of the owner's own anonymous visitor, which YouTube Music tunes from the plays
    # tapedeck reports to it (service.report_play). Everyone else gets the anonymous home, the same for all.
    home, personal = [], False
    if personal_home:
        try:
            home, personal = personal_home(), True
        except Exception:
            logger.exception("your YouTube Music home shelves are unavailable; using the anonymous ones")
    if not personal:
        try:
            home = ytm.home()
        except Exception:
            logger.exception("YouTube Music home shelves unavailable")
            home = []
    for i, h in enumerate(home[: (3 if seeds or public_rows else 6)]):
        items, seen_vids, seen_keys = [], set(), set()
        for t in (_d(x) for x in h["items"]):
            if seeds and not personal and not _near(t, orbit):
                continue
            v = t.get("video_id")
            if v:
                k = _song_key(t)
                if not used.free(t) or v in seen_vids or k in seen_keys:
                    continue
                seen_vids.add(v)
                seen_keys.add(k)
            items.append(t)
        if seeds and not personal and len(items) < 3:
            continue
        if items:
            items = items[:SHELF_SIZE]
            for t in items:
                if t.get("video_id"):
                    used.mark(t)
            if personal:
                title, subtitle = h["title"], "From YouTube Music, tuned to your plays"
            else:
                # Anonymous YouTube Music isn't about you: don't let its "Quick picks" pass for yours.
                title = "Popular on YouTube Music" if seeds and h["title"].lower() == "quick picks" else h["title"]
                subtitle = "From YouTube Music, no account"
            shelves.append({"id": f"ytm-{i}", "title": title, "subtitle": subtitle, "items": items})

    return {"generated": time.time(), "cold_start": not (seeds or followed), "shelves": shelves}
