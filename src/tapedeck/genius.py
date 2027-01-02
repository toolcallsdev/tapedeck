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
import math
import random
import re
import time
from concurrent.futures import ThreadPoolExecutor

from .match import ALTERED, UPLOAD_TITLE, altered, clean_title, norm, song_key
from .models import Track
from .outside import SOURCE_WEIGHT
from .store import hour_at

PICKS = 25
SHELF_SIZE = 20
SEEDS = 6
ARTIST_MIXES = 3
RELEASE_ARTISTS = 10         # your top artists whose pages are read for new releases
EXPLORE_NEAR = 3             # New to you: artists near this many of yours, EXPLORE_EACH of them each
EXPLORE_EACH = 3
EXPLORE_SHARE = 0.2          # of Quick picks, from artists you have never played
CHURN_DECAY = 0.7            # score kept per earlier impression you didn't act on
LISTEN_AGAIN_AFTER = 3 * 86400
OUTSIDE_SEEDS = SEEDS        # ask Spotify/SoundCloud for every seed so their co-listening graph leads
OUTSIDE_NEW_PER_SEED = 15    # songs only another service suggested, matched to YouTube Music, per seed and service
FOLLOW_AFFINITY = 0.5        # an artist you followed elsewhere, as if you had played them a little
OUTSIDE_BUDGET = 35.0        # seconds a cold feed build may spend on other services; warm SQLite cache is instant
FIRST_BUDGET = 4.0           # ...and the very first build, which someone is waiting for; the full one follows it
RECENT_WINDOW = 7 * 86400    # artists played in the last 7 days get a recency boost in _Ranker
VIA_PRIOR = 8                # songs of one kind it takes to believe half of what they say about that kind (trust)
RADIO_FAILURES = 3           # radios, or picked artists' pages, in a row YouTube Music may fail to give before a feed stops asking for more
WARM_UP = 12                 # songs with history before Discover is all yours; until then public catalog rows blend in
logger = logging.getLogger("tapedeck")

_song_key = song_key  # backward-compatible re-export (preserves variants via match.song_key)


def _d(t: Track | dict) -> dict:
    return t.to_dict() if isinstance(t, Track) else dict(t)


def _lead(t: dict) -> str:
    return norm((t.get("artists") or [""])[0])


def _card(t: dict) -> str | None:
    return t.get("video_id") or t.get("playlist_id") or t.get("album_id") or t.get("artist_id")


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


def trust(via: dict[str, dict]) -> dict[str, float]:
    """How much each kind of pick (`via`: "radio", "artist", "spotify", "explore"...) counts for this listener: how often
    they finish it rather than skip it, against their own average. From 0.7 to 1.3, so nothing dies out and a kind that
    fell behind can come back; 1 until there is something to go on."""
    ends = {k: (c.get("finish", 0), c.get("finish", 0) + c.get("skip", 0)) for k, c in via.items()}
    done, n = sum(f for f, _ in ends.values()), sum(m for _, m in ends.values())
    if not n:
        return {}
    usual = (done + 1) / (n + 2)
    return {k: max(0.7, min(1.3, (f + VIA_PRIOR * usual) / (m + VIA_PRIOR) / usual)) for k, (f, m) in ends.items() if m}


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


def daypart(now: float, tz_offset_min: int | None = None) -> str:
    """The part of the day it is for this listener, by the server's clock when theirs is unknown."""
    return _bucket(hour_at(now, tz_offset_min))[0]


def pick_seeds(scores: dict[str, dict], rng: random.Random, n: int = SEEDS, pool: int = 12) -> list[dict]:
    """Weighted pick from the top of your history, one song per lead artist, so each refresh leans on different
    favourites and one artist can't take over the page."""
    ranked = sorted((e for e in scores.values() if e["score"] > 0 and e["track"].get("title")),
                    key=lambda e: (-e["score"], rng.random()))  # imported likes all score the same: a new order each time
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

    def __init__(self, trusted: dict[str, float] | None = None):
        self.c: dict[str, dict] = {}
        self.trusted = trusted or {}

    def add(self, source: str, tracks: list[dict], weight: float = 1.0):
        n, weight = len(tracks), weight * self.trusted.get(source.split(":", 1)[0], 1.0)
        for pos, t in enumerate(tracks):
            v = t.get("video_id")
            if not v:
                continue
            e = self.c.setdefault(v, {"track": t, "sources": {}})
            e["sources"][source] = max(e["sources"].get(source, 0.0), weight * (1 - pos / (n + 1)))


    def via(self, video_id: str) -> str:
        """The kinds of pick that nominated a song: "artist,radio"."""
        return ",".join(sorted({s.split(":", 1)[0] for s in self.c[video_id]["sources"]}))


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

    def __init__(self, banned: set[str], known_keys: set[str], unwanted: frozenset[str] = ALTERED):
        self.banned, self.ids, self.keys = banned, set(), set(known_keys)
        self.unwanted = unwanted  # altered copies this listener doesn't play (match.ALTERED)

    def free(self, t: dict) -> bool:
        v = t.get("video_id")
        return (bool(v) and v not in self.banned and v not in self.ids and _song_key(t) not in self.keys
                and not altered(t.get("title") or "") & self.unwanted)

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
        return bool(title and (t.get("artists") or []) and not UPLOAD_TITLE.search(title))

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


def pick_seeds_from_picks(ytm, picks: list[dict], n: int, taken: set[str], exclude=None,
                          budget: float = OUTSIDE_BUDGET) -> tuple[list[dict], bool]:
    """Onboarding picks as seeds while your own history is thin: each picked artist's top song, from their artist
    page (one per artist, in the order picked). A pick a privacy rule hides is never looked up. The rest are left out after
    RADIO_FAILURES pages in a row that failed, or one that took longer than `budget` to fail: YouTube Music isn't answering.
    The second value says whether that happened."""
    from .ytm import _track  # the artist page's song rows have the radio row shape
    out, tries, failures = [], 0, 0
    for p in picks:
        if len(out) >= n or tries >= 2 * n:
            break
        aid, name = p.get("artist_id"), p.get("name") or ""
        if not aid or norm(name) in taken:
            continue
        if exclude and exclude({"kind": "artist", "title": name, "artist_id": aid, "artists": [name]}):
            continue
        tries += 1
        asked = time.monotonic()
        try:
            page = ytm.artist(aid) or {}
            failures = 0
        except Exception:
            logger.exception("artist page for pick %s unavailable", aid)
            failures += 1
            if failures >= RADIO_FAILURES or time.monotonic() - asked > budget:
                return out, True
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
    return out, False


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
          personal_home=None, catalog=None, outside_budget: float | None = None) -> dict:
    """exclude(track_dict) -> True drops that history entry before anything is derived from it. The agent feed
    passes the privacy filter here, so a private song can't even shape what agents are recommended.
    shown: video_id -> how often earlier feeds showed it (decayed); those sink unless you played them.
    outside(seed) -> {service: [tracks]} and resolve(track) -> YouTube Music audio track: other services' votes
    for the first OUTSIDE_SEEDS seeds (outside.py). outside_artist(seed): the same for artist mixes.
    catalog() -> YouTube Music's public shelves (YTM.catalog); shown while you have fewer than WARM_UP songs.
    outside_budget: seconds for other services' songs (OUTSIDE_BUDGET). "partial" in the feed: some
    lookups were not in yet, so building it again soon gives a better one."""
    rng = rng or random.Random()
    shown = shown or {}
    now = time.time()
    blocked = store.blocked_matcher() if (exclude is None and hasattr(store, "blocked_matcher")) else None

    def _drop(t: dict) -> bool:
        return bool((exclude and exclude(t)) or (blocked and blocked(t)))

    scores = store.track_scores(owned)
    if exclude or blocked:
        scores = {v: e for v, e in scores.items() if not _drop(e["track"])}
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
        known_keys |= {_song_key(t) for t in store.titles(store.disliked()) if not _drop(t)}
    affinity: dict[str, float] = {}
    for e in scores.values():
        for a in e["track"].get("artists") or []:
            _add_affinity(affinity, a, e["score"])
    # Artists you followed on another service (a library import): they count as yours, and fill artist-mix slots
    # your plays leave empty, so someone who has only followed artists still gets mixes on day one.
    followed = [a for a in (store.followed_artists() if hasattr(store, "followed_artists") else [])
                if a.get("artist_id") and not _drop(
                    {"kind": "artist", "title": a["name"], "artists": [a["name"]], "artist_id": a["artist_id"]})]
    for a in followed:
        _add_affinity(affinity, a["name"], FOLLOW_AFFINITY)
    # Imported taste history (Spotify & YouTube Takeout) with 2-year half-life decay seeds artist affinity
    # without polluting Tapedeck's own live listening stats.
    if hasattr(store, "outside_taste_artists"):
        for a in store.outside_taste_artists(now=now, limit=100):
            if _drop({"kind": "artist", "title": a["name"], "artists": [a["name"]], "artist_id": None}):
                continue
            if a["score"] > 0:
                _add_affinity(affinity, a["name"], min(3.0, math.log1p(a["score"])))
    known_artists = set(affinity) | set(hist["artists"])
    if hasattr(store, "outside_artists"):  # listening brought over from Spotify/YouTube is listening
        known_artists |= {_lead(t) for t in store.outside_artists() if not _drop(t)}
    known_artists -= {""}
    played_albums = {norm(e["track"].get("album") or "") for e in scores.values()} - {""}

    seeds = pick_seeds(scores, rng)
    # A new listener's onboarding picks top the seeds up until their own history gives at least half of them.
    picked, partial = [], False
    budget = OUTSIDE_BUDGET if outside_budget is None else outside_budget
    if len(seeds) < SEEDS // 2 and hasattr(store, "picks"):
        picked, partial = pick_seeds_from_picks(ytm, store.picks(), SEEDS - len(seeds),
                                                {_lead(s["track"]) for s in seeds} - {""}, _drop, budget)
        for e in picked:
            for a in e["track"].get("artists") or []:
                k = _add_affinity(affinity, a, e["score"])
                if k:
                    known_artists.add(k)
        seeds += picked
    # Day-1 imported history seeding (Spotify & YouTube Takeout): top decayed songs seed Genius immediately.
    if len(seeds) < SEEDS and resolve and hasattr(store, "top_outside_tracks"):
        lookups_until = time.monotonic() + budget
        taken_artists = {_lead(s["track"]) for s in seeds} - {""}
        taken_vids = {s["track"]["video_id"] for s in seeds if s["track"].get("video_id")}
        for imp in store.top_outside_tracks(max(SEEDS * 4, 24)):
            if len(seeds) >= SEEDS:
                break
            if time.monotonic() > lookups_until:
                partial = True
                break
            if _drop(imp):
                continue
            lead_k = _lead(imp)
            if not lead_k or lead_k in taken_artists:
                continue
            matched = resolve(imp)
            if not matched or not matched.get("video_id") or _drop(matched):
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
    # Slowed, sped-up and karaoke copies are left out, except the kinds this listener really plays.
    mine = [e["track"].get("title") or "" for e in scores.values() if e["score"] > 0]
    plays_altered = collections.Counter(tag for title in mine for tag in altered(title))
    unwanted = frozenset(tag for tag in ALTERED if plays_altered[tag] < max(2, len(mine) / 20))
    used = _Used(banned, known_keys, unwanted)
    from .ytm import cover_url  # local import keeps genius testable with a fake ytm

    early = ThreadPoolExecutor(max_workers=1, thread_name_prefix="genius-home")
    home_job = early.submit(ytm.home)  # read at the end of every feed, so asked for before the queue of paced calls
    early.shutdown(wait=False)

    if seeds or followed:
        pool = _Pool(trust(hist.get("via") or {}))
        radios: list[tuple[dict, list[dict]]] = []
        outside_deadline = time.monotonic() + budget
        # YouTube Music calls whose need is known early run side by side (YTM still paces them): radios and pages.
        ahead = ThreadPoolExecutor(max_workers=6, thread_name_prefix="genius-ytm")
        radio_jobs: dict[str, object] = {}
        failures = 0

        def radio_for(entry: dict, source: str, *, resolved_seed: dict | None = None) -> list[dict]:
            nonlocal failures
            if resolved_seed is None and failures >= RADIO_FAILURES:  # the seeds' radios are on their way already
                return []
            seed = resolved_seed if resolved_seed is not None else _song_seed(ytm, entry["track"], exclude)
            try:
                job = radio_jobs.pop(seed["video_id"], None)
                tracks = [_d(t) for t in (job.result() if job else ytm.radio(seed["video_id"]))]
                failures = 0
            except Exception:
                failures += 1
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
            nonlocal partial
            if votes is None and time.monotonic() > outside_deadline:
                partial = True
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
                        # A cold match cache mustn't make a feed take minutes. Songs already on the page still count.
                        if time.monotonic() > outside_deadline:
                            partial = True
                            continue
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

            for _, seed in seed_pairs:
                radio_jobs.setdefault(seed["video_id"], ahead.submit(ytm.radio, seed["video_id"]))
            for s, seed in seed_pairs:
                vid = s["track"]["video_id"]
                tracks = radio_for(s, f"radio:{vid}", resolved_seed=seed)
                if tracks:
                    radios.append((s, tracks))
                    seed_tracks.setdefault(vid, []).extend(tracks)
                    seed_neighbors.setdefault(vid, set()).update(_lead(t) for t in tracks if _lead(t))

            for seed, vid, source, weight, fut in outside_futs:
                remaining = outside_deadline - time.monotonic()
                if remaining <= 0 and not fut.done():
                    partial = True
                    fut.cancel()
                    continue
                try:
                    votes = fut.result(timeout=max(remaining, 0))
                except TimeoutError:
                    logger.warning("other services' songs like %s came too late for this feed", seed.get("video_id"))
                    partial = True
                    fut.cancel()
                    continue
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
        page_jobs: dict[str, object] = {}

        def load_pages(ids) -> None:
            for aid in ids:
                if aid not in pages and aid not in page_jobs:
                    page_jobs[aid] = ahead.submit(ytm.artist, aid)

        def page(aid: str) -> dict:
            if aid not in pages:
                try:
                    job = page_jobs.pop(aid, None)
                    pages[aid] = (job.result() if job else ytm.artist(aid)) or {}
                except Exception:
                    logger.exception("artist page for %s unavailable", aid)
                    pages[aid] = {}
            return pages[aid]

        # New releases look past the few artists this feed is seeded from: the rest of your top artists, by how much
        # you play them.
        release_artists = [(s["track"]["artist_id"], (s["track"].get("artists") or [""])[0]) for s in top_artists[:5]]
        by_love = sorted((e["track"] for e in scores.values() if e["score"] > 0 and e["track"].get("artist_id")),
                         key=lambda t: -affinity.get(_lead(t), 0.0))
        for t in by_love:
            if len(release_artists) >= RELEASE_ARTISTS:
                break
            if t["artist_id"] not in {a for a, _ in release_artists}:
                release_artists.append((t["artist_id"], (t.get("artists") or [""])[0]))
        load_pages(aid for aid, _ in release_artists)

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
        clock = store.clock() if hasattr(store, "clock") else None
        _, hours = _bucket(hour_at(now, clock))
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
                    moment = (scores[v], tracks)
                    break
                if moment_tries >= 3:
                    break

        # Because you played: gather radios BEFORE constructing _Ranker so fresh recent tracks get scored cleanly.
        by_seed = {s["track"]["video_id"]: (s, t) for s, t in radios}
        if moment:
            by_seed.setdefault(moment[0]["track"]["video_id"], moment)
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
        explore_near = top_artists[:EXPLORE_NEAR]
        explore_from: dict[str, str] = {}  # song -> which of your artists it is near
        related = []
        if lead:
            related = [r for r in (page(lead["track"]["artist_id"]).get("related") or {}).get("results") or []
                       if r.get("browseId")]
            from .ytm import (
                _track,  # the artist page's song rows have the radio row shape
            )
            near, near_whom = [], {}
            for a in explore_near:
                fresh = [r for r in (page(a["track"]["artist_id"]).get("related") or {}).get("results") or []
                         if r.get("browseId") and r["browseId"] not in near_whom
                         and norm(r.get("title") or "") not in known_artists][:EXPLORE_EACH]
                near += fresh
                near_whom |= {r["browseId"]: (a["track"].get("artists") or [""])[0] for r in fresh}
            load_pages(r["browseId"] for r in near)
            for r in near:
                for x in ((page(r["browseId"]).get("songs") or {}).get("results") or [])[:5]:
                    try:
                        if x.get("videoId"):
                            explore.append(_d(_track(x)))
                            explore_from[x["videoId"]] = near_whom[r["browseId"]]
                    except Exception:
                        logger.exception("unreadable song row on artist %s; skipped", r.get("browseId"))
            pool.add("explore", explore, 0.7)

        ahead.shutdown(wait=False)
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
        again = [t for _, t in sorted(again, key=lambda x: -x[0])]
        again = again[:2 * SHELF_SIZE]  # serving drops the recently played ones, then cuts to a row (service)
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
            seed, tracks = moment
            part = daypart(now, clock)
            # A container's clock is UTC: the row still fits the hour, but calling it "Late night" would be a guess.
            guess = clock is None and time.localtime(now).tm_gmtoff == 0
            items = used.take(rank.order(tracks), SHELF_SIZE)
            if items:
                shelves.append({"id": "moment", "title": "Around this time" if guess else part, "daypart": part,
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
            whom = [n for n, _ in collections.Counter(explore_from[t["video_id"]] for t in items).most_common(2) if n]
            shelves.append({"id": "new-to-you", "title": "New to you",
                            "subtitle": f"Artists you haven't played, near {' and '.join(whom)}",
                            "seeds": [s["track"] for s in explore_near], "items": items})

        # New from artists you play, taking turns between artists. Only the year is known, so from April on "last year"
        # is too old to call new.
        today = time.gmtime(now)
        oldest = today.tm_year - (1 if today.tm_mon <= 3 else 0)
        all_played = not picked and not any(s.get("followed") for s in top_artists)
        by_artist: dict[str, list] = {}
        seen_albums: set[str] = set()
        seen_names: set[tuple[str, str]] = set()  # one release can come under two ids
        for aid, name in release_artists:
            name = name or page(aid).get("name") or ""
            for kind in ("singles", "albums"):
                for r in (page(aid).get(kind) or {}).get("results") or []:
                    year, bid = _year(r.get("year")), r.get("browseId")
                    name_key = (norm(r.get("title") or ""), norm(name))
                    if not bid or bid in seen_albums or name_key in seen_names or not year or year < oldest \
                            or altered(r.get("title") or "") & unwanted:
                        continue
                    seen_albums.add(bid)
                    seen_names.add(name_key)
                    by_artist.setdefault(aid, []).append((year, {
                        "title": r.get("title") or "", "kind": "album", "album_id": bid, "album": r.get("title") or "",
                        "artists": [name], "artist_id": aid, "cover": cover_url(r.get("thumbnails")), "year": str(year)}))
        groups = [[a for _, a in sorted(g, key=lambda x: -x[0])][:3] for g in by_artist.values()]
        turns = [g[i] for i in range(3) for g in groups if i < len(g)]
        if turns:
            shelves.append({"id": "new-releases", "title": "New from artists you play" if all_played else "New from your artists",
                            "subtitle": f"Singles and albums from {oldest if oldest == today.tm_year else f'{oldest} and {today.tm_year}'}", "items": turns[:SHELF_SIZE]})

        # Albums for you: the albums the ranking keeps landing on, minus ones you already play. A single is named after
        # its song, which is on the page already; one album can come under two ids.
        album_votes: dict[tuple[str, str], dict] = {}
        by_album_id: dict[str, tuple[str, str]] = {}
        for t in ranked[:150]:
            if t.get("video_id") in banned or _song_key(t) in known_keys:
                continue
            aid, name = t.get("album_id"), t.get("album")
            if not aid or not name or norm(name) in played_albums or aid in seen_albums:
                continue
            if norm(name) == norm(t.get("title") or "") or altered(name) & unwanted:
                continue
            # Two ids can be one album (same name and artist), and one id can hold many artists (a compilation).
            card = by_album_id.setdefault(aid, (norm(name), _lead(t)))
            if card in seen_names:
                continue
            a = album_votes.setdefault(card, {"score": 0.0, "item": {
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
        partial = partial or any(c.get("partial") for c in public)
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
                sub = c.get("subtitle") or ("Popular on YouTube Music right now" if not liked
                                            else "From YouTube Music while Genius learns what you like")
                shelves.append({"id": c["id"], "title": c["title"], "subtitle": sub, "items": items})
                public_rows += 1

    # personal_home(): the home page of the owner's own anonymous visitor, which YouTube Music tunes from the plays
    # tapedeck reports to it (service.report_play). Everyone else gets the anonymous home, the same for all.
    try:
        everybody = home_job.result()
    except Exception:
        logger.exception("YouTube Music home shelves unavailable")
        everybody = []
    home, visitor = everybody, False
    if personal_home:
        try:
            if got := personal_home():
                home, visitor = got, True
        except Exception:
            logger.exception("your YouTube Music home shelves are unavailable; using the anonymous ones")
    shared = {_card(_d(x)) for h in everybody for x in h["items"]}
    titles = {s["title"].lower() for s in shelves}
    room = 3 if seeds or public_rows else 6
    for i, h in enumerate(home):
        if not room:
            break
        cards = [_d(x) for x in h["items"]]
        # A visitor that has learned nothing yet gets everybody's rows: those are not about you.
        own = visitor and sum(_card(t) in shared for t in cards) * 2 < len(cards)
        items, seen_vids, seen_keys = [], set(), set()
        for t in cards:
            if seeds and not own and not _near(t, orbit):
                continue
            v = t.get("video_id")
            if v:
                k = _song_key(t)
                if not used.free(t) or v in seen_vids or k in seen_keys:
                    continue
                seen_vids.add(v)
                seen_keys.add(k)
            items.append(t)
        if not items or (seeds and not own and len(items) < 3):
            continue
        tuned = own and bool(shared) and sum(_near(t, orbit) for t in items) * 3 >= len(items)
        # YouTube Music's generic names: its "Quick picks" is not ours, and its "Song mixes" are single songs here.
        title = {"quick picks": ("Popular on YouTube Music" if seeds or own else h["title"], "More for you"),
                 "song mixes": ("Popular songs", "Songs for you")}.get(h["title"].lower(), (h["title"],) * 2)[tuned]
        if not tuned:
            title = re.sub(r"\s+for you$", "", title, flags=re.IGNORECASE)
        if title.lower() in titles:
            continue
        titles.add(title.lower())
        items = items[:SHELF_SIZE]
        for t in items:
            if t.get("video_id"):
                used.mark(t)
        shelves.append({"id": f"ytm-{i}", "title": title, "source": "youtube-visitor" if own else "youtube", "subtitle":
                        "From YouTube Music, tuned to your plays" if tuned else "From YouTube Music, no account",
                        "items": items})
        room -= 1

    for s in shelves:  # where a row comes from, for clients and for whoever checks the feed
        s.setdefault("source", "history" if s["id"] == "listen-again" else
                     "youtube" if s["id"].startswith("catalog-") else "genius")
    via = {t["video_id"]: pool.via(t["video_id"]) for s in shelves if s["source"] == "genius" for t in s["items"]
           if t.get("video_id") in pool.c} if seeds or followed else {}
    return {"generated": time.time(), "cold_start": not (seeds or followed), "shelves": shelves, "partial": partial, "via": via}
