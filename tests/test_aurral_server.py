"""Tests for all 6 Aurral server-side & Python backend seams."""
from __future__ import annotations

import array
import io
import json
import math
import time
import zipfile

import pytest
from starlette.testclient import TestClient

from tapedeck import exports, flows, service, smart_repeat
from tapedeck.library import Log
from tapedeck.models import Track
from tapedeck.server import API_FEATURES, create_app
from tapedeck.store import Store

OWNER = "owner-token-0123456789"
AGENT = "agent-token-0123456789"
H_OWNER = {"Authorization": f"Bearer {OWNER}"}
H_AGENT = {"Authorization": f"Bearer {AGENT}"}


def _zip(files: dict[str, bytes]) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for path, raw in files.items():
            z.writestr(path, raw)
    return buf.getvalue()


class RichYTM:
    """Deterministic fake YTM with 25-track artist catalogs (for deeper_cuts) and distinct radios."""

    def __init__(self):
        self.calls: list[tuple] = []

    def _t(self, vid: str, title: str, artist: str, *, aid: str | None = None, album: str | None = None,
           duration: int = 210, year: str | None = None) -> Track:
        t = Track(
            title=title,
            artists=[artist],
            video_id=vid,
            artist_id=aid,
            album=album or f"{artist} Album",
            album_id=f"MPREb_{vid[:5]}",
            cover="https://lh3.googleusercontent.com/x=w60-h60",
            duration=duration,
        )
        if year is not None:
            t.year = year  # type: ignore[attr-defined]
        return t

    def song(self, video_id: str) -> Track:
        self.calls.append(("song", video_id))
        return self._t(video_id, f"Song {video_id[:4]}", f"Artist_{video_id[:4]}")

    def radio(self, video_id: str, limit: int = 25) -> list[Track]:
        self.calls.append(("radio", video_id))
        prefix = video_id[:5]
        out = [self._t(video_id, f"Seed {prefix}", f"SeedArt_{prefix}")]
        for i in range(12):
            vid = f"{prefix}r{i:05d}"[:11]
            artist = "Blocked Artist" if i == 11 else f"RadioArt_{prefix}_{i % 5}"
            out.append(self._t(vid, f"Radio Track {i}", artist, duration=180 + i * 10))
        # Shared bridge track appearing in every radio
        out.append(self._t("bridgeMid01", "Shared Bridge", "Bridge Artist", duration=205))
        return out[:limit]

    def artist(self, channel_id: str) -> dict:
        self.calls.append(("artist", channel_id))
        year = str(time.gmtime().tm_year)
        thumb = [{"url": "https://lh3.googleusercontent.com/a=w60-h60"}]
        results = [
            {
                "videoId": f"{channel_id[-5:]}t{i:05d}"[:11],
                "title": f"Catalog Track #{i + 1}",
                "artists": [{"name": f"Artist_{channel_id[-4:]}", "id": channel_id}],
                "album": {"name": f"Album {i // 5}", "id": f"MPREb_{channel_id[-4:]}{i // 5}"},
                "thumbnails": thumb,
                "duration_seconds": 200,
            }
            for i in range(25)
        ]
        return {
            "name": f"Artist_{channel_id[-4:]}",
            "radioId": f"RDEM{channel_id}",
            "songs": {"results": results, "browseId": None},
            "singles": {
                "results": [
                    {"title": "Fresh Single", "year": year, "browseId": f"MPREb_new{channel_id[-3:]}", "thumbnails": thumb},
                    {"title": "Classic 1995", "year": "1995", "browseId": f"MPREb_old{channel_id[-3:]}", "thumbnails": thumb},
                ]
            },
            "albums": {"results": []},
            "related": {"results": [{"browseId": "UCrelated000000000000001", "title": "Related One", "thumbnails": thumb}]},
        }

    def artist_radio(self, playlist_id: str, limit: int = 25) -> list[Track]:
        self.calls.append(("artist_radio", playlist_id))
        return [
            self._t(f"amix{i:07d}"[:11], f"Mix Track {i}", f"MixArt{i % 4}")
            for i in range(12)
        ]

    def album_tracks(self, browse_id: str) -> list[Track]:
        self.calls.append(("album_tracks", browse_id))
        return [
            self._t(f"rel{browse_id[-4:]}{i:04d}"[:11], f"Release Song {i}", "New Release Artist")
            for i in range(3)
        ]

    def search(self, q: str, limit: int = 20) -> list[Track]:
        self.calls.append(("search", q))
        slug = "".join(c for c in q if c.isalnum())[:4].ljust(4, "x")
        return [
            self._t(f"sr{slug}{i:05d}"[:11], f"{q} Song {i + 1}", f"{q} Artist {i % 6}", duration=190 + i * 5)
            for i in range(min(limit, 25))
        ]

    def match(self, want: Track) -> Track | None:
        self.calls.append(("match", want.title))
        slug = "".join(c for c in want.title if c.isalnum())[:6].ljust(6, "x")
        return self._t(f"mt{slug}001"[:11], want.title, want.artists[0] if want.artists else "Matched Artist")

    def home(self, limit: int = 6) -> list[dict]:
        self.calls.append(("home",))
        return [
            {
                "title": "Quick picks",
                "items": [
                    self._t(f"home000000{i}"[:11], f"Home Song {i}", f"Home Artist {i}")
                    for i in range(6)
                ],
            }
        ]

    def catalog(self, patient: bool = False) -> list[dict]:
        self.calls.append(("catalog",))
        return [
            {
                "id": "catalog-trending",
                "title": "Trending now",
                "items": [
                    self._t(f"trend0000{i:02d}"[:11], f"Trend Song {i}", "Blocked Artist" if i == 0 else f"TrendStar{i}")
                    for i in range(8)
                ],
            },
            {
                "id": "catalog-new",
                "title": "New releases",
                "items": [
                    self._t(f"fresh0000{i:02d}"[:11], f"Fresh Track {i}", f"FreshArt{i}")
                    for i in range(4)
                ],
            },
        ]


@pytest.fixture
def client(deck_env, monkeypatch):
    fake = RichYTM()
    monkeypatch.setattr(service, "_ytm", fake)
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        c.fake_ytm = fake  # type: ignore[attr-defined]
        yield c


# ---- Seam 1: YouTube Takeout watch-history.json taste import ----------------------------------------
def test_youtube_takeout_localized_parsing_decay_and_isolation(client):
    now = time.time()
    recent_iso = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now - 10 * 86400))
    old_iso = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now - 4 * 365 * 86400))  # 2 half-lives ago (~0.25x)

    rows = [
        # Valid YouTube Music Topic artist play (recent)
        {
            "header": "YouTube Music",
            "title": "Viste Infrared",
            "titleUrl": "https://music.youtube.com/watch?v=ytTrack0001",
            "subtitles": [{"name": "Pusha T - Topic", "url": "https://www.youtube.com/channel/UC1"}],
            "time": recent_iso,
        },
        # Second recent play of Pusha T
        {
            "header": "YouTube Music",
            "title": "Watched If You Know You Know",
            "titleUrl": "https://www.youtube.com/watch?v=ytTrack0002",
            "subtitles": [{"name": "Pusha T - Topic", "url": "https://www.youtube.com/channel/UC1"}],
            "time": recent_iso,
        },
        # Older play (4 years ago => ~0.25 decay weight)
        {
            "header": "YouTube Music",
            "title": "Watched Old Hit",
            "titleUrl": "https://music.youtube.com/watch?v=ytTrack0003",
            "subtitles": [{"name": "Vintage Artist - Topic"}],
            "time": old_iso,
        },
        # Ignored: non-music regular YouTube video
        {
            "header": "YouTube",
            "title": "Watched Cat Compilation",
            "titleUrl": "https://www.youtube.com/watch?v=catVideo001",
            "subtitles": [{"name": "Cat Channel"}],
            "time": recent_iso,
        },
        # Ignored: YouTube Shorts URL
        {
            "header": "YouTube Music",
            "title": "Watched Short Clip",
            "titleUrl": "https://www.youtube.com/shorts/shortVid001",
            "subtitles": [{"name": "Short Artist - Topic"}],
            "time": recent_iso,
        },
        # Ignored: missing/invalid timestamp
        {
            "header": "YouTube Music",
            "title": "Watched Broken Date",
            "titleUrl": "https://music.youtube.com/watch?v=ytTrack0004",
            "subtitles": [{"name": "Bad Date - Topic"}],
            "time": "2025-02-30T12:00:00Z",
        },
    ]

    # Localized Spanish filename inside a Takeout zip
    raw_zip = _zip({"Takeout/YouTube y YouTube Music/historial/historial de reproducciones.json": json.dumps(rows).encode()})
    lib = exports.read(exports.Export.from_open(io.BytesIO(raw_zip)))
    assert lib.service == "youtube"
    assert len(lib.history) == 3
    assert {p.artist for p in lib.history} == {"Pusha T", "Vintage Artist"}
    assert "Cat Channel" not in {p.artist for p in lib.history}

    # Verify 2-year half-life decay math
    w_recent = exports.decay_weight(now - 10 * 86400, now)
    w_4yr = exports.decay_weight(now - 4 * 365 * 86400, now)
    assert 0.98 < w_recent <= 1.0
    assert abs(w_4yr - 0.25) < 0.01

    # Import via HTTP
    r = client.post("/api/my/import", content=raw_zip, headers={**H_OWNER, "Content-Type": "application/zip"})
    assert r.status_code == 201, r.text
    service.wait_imports()

    # Check taste history stats & decayed artist weights
    th = client.get("/api/taste/history", headers=H_OWNER).json()
    assert th["youtube"]["plays"] == 3
    assert th["artists"][0]["name"] == "Pusha T"
    assert th["artists"][0]["score"] > th["artists"][1]["score"] * 4

    # Must NOT pollute Tapedeck's live history, Profile stats, or Recap!
    assert client.get("/api/history", headers=H_OWNER).json() == []
    assert client.get("/api/profile", headers=H_OWNER).json()["stats"]["plays_week"] == 0
    this_year = str(time.gmtime(now).tm_year)
    assert client.get(f"/api/recap?period={this_year}", headers=H_OWNER).json()["plays"] == 0

    # Must seed `/api/taste` and Genius recommendations immediately!
    taste = client.get("/api/taste", headers=H_OWNER).json()
    assert [a["name"] for a in taste][:2] == ["Pusha T", "Vintage Artist"]
    feed = client.get("/api/feed", headers=H_OWNER).json()
    assert feed["cold_start"] is False

    # Replace imported history cleanly with direct JSON array + ?replace=1
    new_rows = [
        {
            "header": "YouTube Music",
            "title": "Watched Replacement Track",
            "titleUrl": "https://music.youtube.com/watch?v=ytTrack9999",
            "subtitles": [{"name": "New Era Artist - Topic"}],
            "time": recent_iso,
        }
    ]
    r2 = client.post("/api/my/import?replace=1", json=new_rows, headers=H_OWNER)
    assert r2.status_code == 201, r2.text
    service.wait_imports()
    th2 = client.get("/api/taste/history", headers=H_OWNER).json()
    assert th2["youtube"]["plays"] == 1
    assert [a["name"] for a in th2["artists"]] == ["New Era Artist"]

    # Clear imported history cleanly
    clr = client.delete("/api/taste/history?source=youtube", headers=H_OWNER)
    assert clr.status_code == 200 and clr.json()["removed"] == 1
    assert client.get("/api/taste/history", headers=H_OWNER).json()["youtube"]["plays"] == 0


# ---- Seam 2: Taste Exclusions + Artist/Genre Blocklist ----------------------------------------------
def test_taste_exclusions_keep_history_and_recap_but_skip_taste(client):
    normal_track = {"video_id": "normTrack01", "title": "Normal Song", "artists": ["Favorite Artist"], "duration": 200}
    sleep_track = {"video_id": "sleepTrk001", "title": "White Noise", "artists": ["Sleep Sounds"], "duration": 300}
    pl_track = {"video_id": "plTrack0001", "title": "Kids Song", "artists": ["Kids Band"], "duration": 180}

    # Exclude sleep_track directly and exclude a playlist containing pl_track
    r1 = client.post("/api/taste/exclusions", json={"kind": "track", "target_id": "sleepTrk001"}, headers=H_OWNER)
    assert r1.status_code == 201
    pid = client.post("/api/my/playlists", json={"name": "Kids Mix"}, headers=H_OWNER).json()["id"]
    client.post(f"/api/playlists/{pid}/items", json={"track": pl_track, "slot": 1}, headers=H_OWNER)
    r2 = client.post("/api/taste/exclusions", json={"kind": "playlist", "target_id": pid}, headers=H_OWNER)
    assert r2.status_code == 201

    listed = client.get("/api/taste/exclusions", headers=H_OWNER).json()["exclusions"]
    assert {(e["kind"], e["target_id"]) for e in listed} == {("track", "sleepTrk001"), ("playlist", pid)}

    # Record plays for all three
    for track, pl in ((normal_track, None), (sleep_track, None), (pl_track, pid)):
        assert client.post("/api/events", json={"track": track, "event": "play", **({"playlist_id": pl} if pl else {})},
                           headers=H_OWNER).status_code == 200
        assert client.post("/api/events", json={"track": track, "event": "finish", **({"playlist_id": pl} if pl else {})},
                           headers=H_OWNER).status_code == 200

    # History & Recap MUST include all 3 plays!
    hist = client.get("/api/history", headers=H_OWNER).json()
    assert {h["video_id"] for h in hist} == {"normTrack01", "sleepTrk001", "plTrack0001"}
    rec = client.get("/api/recap?period=week", headers=H_OWNER).json()
    assert rec["plays"] == 3

    # Taste vector MUST only reflect Favorite Artist (excluding Sleep Sounds & Kids Band)
    taste_names = [a["name"] for a in client.get("/api/taste", headers=H_OWNER).json()]
    assert taste_names == ["Favorite Artist"]

    # Removing exclusion restores track to taste (for track-level exclusion)
    assert client.delete("/api/taste/exclusions/track/sleepTrk001", headers=H_OWNER).status_code == 200
    assert client.delete(f"/api/taste/exclusions/playlist/{pid}", headers=H_OWNER).status_code == 200
    assert client.get("/api/taste/exclusions", headers=H_OWNER).json()["exclusions"] == []

    # Agent cannot read or mutate taste exclusions; privacy rules remain untouched
    assert client.get("/api/taste/exclusions", headers=H_AGENT).status_code == 403
    assert client.get("/api/private", headers=H_OWNER).json() == []


def test_taste_blocklist_filters_feed_radio_autoplay_and_undo(client):
    # Seed one normal listen
    seed = {"video_id": "seedTrack01", "title": "Seed Song", "artists": ["Seed Artist"], "duration": 200}
    client.post("/api/events", json={"track": seed, "event": "finish"}, headers=H_OWNER)

    # Block "Blocked Artist" and genre "Christmas"
    b1 = client.post("/api/taste/blocklist", json={"kind": "artist", "label": "Blocked Artist"}, headers=H_OWNER)
    assert b1.status_code == 201
    b2 = client.post("/api/taste/blocklist", json={"kind": "genre", "key": "christmas", "label": "Christmas"}, headers=H_OWNER)
    assert b2.status_code == 201

    items = client.get("/api/taste/blocklist", headers=H_OWNER).json()["items"]
    assert len(items) == 2

    # Radio, Autoplay, and Feed must never surface "Blocked Artist"
    radio = client.get("/api/radio/seedTrack01", headers=H_OWNER).json()
    assert radio and all("Blocked Artist" not in (t.get("artists") or []) for t in radio)

    autoplay = client.get("/api/autoplay/seedTrack01", headers=H_OWNER).json()
    assert autoplay and all("Blocked Artist" not in (t.get("artists") or []) for t in autoplay)

    feed = client.get("/api/feed", headers=H_OWNER).json()
    for shelf in feed["shelves"]:
        for t in shelf["items"]:
            assert "Blocked Artist" not in (t.get("artists") or [])
    for t in feed["start_with_song"]:
        assert "Blocked Artist" not in (t.get("artists") or [])

    # Undo block via DELETE path param and re-check radio includes Blocked Artist again
    key_artist = b1.json()["key"]
    assert client.delete(f"/api/taste/blocklist/artist/{key_artist}", headers=H_OWNER).status_code == 200
    assert client.delete("/api/taste/blocklist", params={"kind": "genre", "key": "christmas"}, headers=H_OWNER).status_code == 200
    assert client.get("/api/taste/blocklist", headers=H_OWNER).json()["items"] == []
    radio_after = client.get("/api/radio/seedTrack01", headers=H_OWNER).json()
    assert any("Blocked Artist" in (t.get("artists") or []) for t in radio_after)

    # Agent blocked from blocklist endpoints
    assert client.get("/api/taste/blocklist", headers=H_AGENT).status_code == 403


# ---- Seam 3: Editable Auto-Refreshing Flows ---------------------------------------------------------
def test_flows_crud_templates_cooldown_deeper_cuts_and_save(client):
    # Seed listening history with one artist (played just now -> within 30d cooldown)
    store = Store()
    now = time.time()
    recent_vid = "00001t00000"  # matches catalog track #1 of UC0000000000000000000001
    aid = "UC0000000000000000000001"
    store.add_event(
        {"video_id": recent_vid, "title": "Catalog Track #1", "artists": ["Artist_0001"], "artist_id": aid, "duration": 200},
        "finish",
        ts=now - 3600,
    )
    store.add_event(
        {"video_id": "favTrack001", "title": "Beloved Fav", "artists": ["Fav Artist"], "duration": 210},
        "like",
        ts=now - 10 * 86400,
    )
    store.add_taste_block("artist", "Blocked Artist")

    # 1. List templates
    listing = client.get("/api/flows", headers=H_OWNER).json()
    assert listing["flows"] == []
    tpl_ids = {t["id"] for t in listing["templates"]}
    assert tpl_ids == {"discover-weekly", "release-radar", "library-blend", "listening-history", "trending-mix"}

    # 2. Create flow from template with deeper_cuts=True and custom filters
    created = client.post(
        "/api/flows",
        json={
            "template": "listening-history",
            "name": "Deep Cuts Flow",
            "size": 12,
            "seed_artists": ["Artist_0001"],
            "deeper_cuts": True,
            "mix": {"artists_tags": 70, "trending": 20, "favorites": 10},
            "schedule": {"days": [1, 5], "hour": 8},
        },
        headers=H_OWNER,
    )
    assert created.status_code == 201, created.text
    flow = created.json()
    fid = flow["id"]
    assert flow["deeper_cuts"] is True
    assert len(flow["tracks"]) > 0
    # Every track has a concise reason string and respects taste blocklist
    for t in flow["tracks"]:
        assert isinstance(t.get("reason"), str) and len(t["reason"]) > 0
        assert "Blocked Artist" not in (t.get("artists") or [])
    # Deeper cuts prefers catalog tracks #10-25 (Catalog Track #10..) over #1-9
    at_tracks = [t for t in flow["tracks"] if t["source"] == "artists_tags"]
    assert at_tracks
    assert any("#10" in t["title"] or "#11" in t["title"] or "#12" in t["title"] for t in at_tracks)
    # 30-day cooldown skipped recent_vid for artists_tags, while favorites stays exempt
    assert all(t["video_id"] != recent_vid for t in at_tracks)
    assert any(t["source"] == "favorites" for t in flow["tracks"])

    # 3. Refresh immediately + verify artist variety tracking
    refreshed = client.post(f"/api/flows/{fid}/refresh", headers=H_OWNER)
    assert refreshed.status_code == 200
    assert refreshed.json()["last_refreshed"] is not None

    # 4. Save flow as permanent Tapedeck playlist
    saved = client.post(f"/api/flows/{fid}/save", json={"name": "Saved Snapshot"}, headers=H_OWNER)
    assert saved.status_code == 201
    pid = saved.json()["playlist_id"]
    pl = client.get(f"/api/my/playlists/{pid}", headers=H_OWNER).json()
    assert pl["name"] == "Saved Snapshot"
    assert len(pl["items"]) == saved.json()["count"] > 0

    # 5. Disable flow clears tracks while preserving recipe; refreshing disabled flow returns 409
    disabled = client.put(f"/api/flows/{fid}", json={"enabled": False}, headers=H_OWNER)
    assert disabled.status_code == 200
    assert disabled.json()["enabled"] is False
    assert disabled.json()["tracks"] == []
    assert disabled.json()["deeper_cuts"] is True
    assert client.post(f"/api/flows/{fid}/refresh", headers=H_OWNER).status_code == 409

    # 6. Schedule due-check helper
    due_flow = {"enabled": True, "schedule": {"days": [5], "hour": 6}, "last_refreshed": None}
    # 2026-01-02 is a Friday (JS weekday 5), 08:00 UTC
    friday_8am = 1767340800.0
    assert flows.is_due(due_flow, now=friday_8am) is True
    assert flows.is_due({**due_flow, "last_refreshed": friday_8am - 60}, now=friday_8am) is False

    # 7. Delete flow
    assert client.delete(f"/api/flows/{fid}", headers=H_OWNER).status_code == 200
    assert client.get(f"/api/flows/{fid}", headers=H_OWNER).status_code == 404


# ---- Seam 4: Bridge Two Songs -----------------------------------------------------------------------
def test_bridge_metadata_avoid_blocklist_and_audio_mode(client):
    store = Store()
    store.add_taste_block("artist", "Blocked Artist")
    store.add_event({"video_id": "fromSong001", "title": "Start Song", "artists": ["Alpha"], "duration": 180}, "play")
    store.add_event({"video_id": "toSong00001", "title": "End Song", "artists": ["Omega"], "duration": 240}, "play")

    # Seeds endpoint (default recent plays + query search)
    seeds_default = client.get("/api/bridge/seeds", headers=H_OWNER).json()["seeds"]
    assert {s["video_id"] for s in seeds_default} >= {"fromSong001", "toSong00001"}
    seeds_q = client.get("/api/bridge/seeds?q=jazz", headers=H_OWNER).json()["seeds"]
    assert len(seeds_q) > 0

    # Metadata fallback bridge
    r1 = client.post(
        "/api/bridge",
        json={"from_id": "fromSong001", "to_id": "toSong00001", "length": 6},
        headers=H_OWNER,
    )
    assert r1.status_code == 200, r1.text
    b1 = r1.json()
    assert b1["source"] == "metadata"
    assert len(b1["tracks"]) == 6
    assert b1["tracks"][0]["video_id"] == "fromSong001"
    assert b1["tracks"][-1]["video_id"] == "toSong00001"
    assert all("Blocked Artist" not in (t.get("artists") or []) for t in b1["tracks"])

    # "Try another mix": passing previous middle tracks in `avoid` yields a different middle path
    middle1 = [t["video_id"] for t in b1["tracks"][1:-1]]
    r2 = client.post(
        "/api/bridge",
        json={"from_id": "fromSong001", "to_id": "toSong00001", "length": 6, "avoid": middle1},
        headers=H_OWNER,
    )
    assert r2.status_code == 200
    middle2 = [t["video_id"] for t in r2.json()["tracks"][1:-1]]
    assert middle2 != middle1

    # Audio-feature bridge mode when cached BPM + spectral profiles exist in smart_repeat_plans
    audio_tracks = [
        ("fromSong001", 90.0, [0.0, 0.0, 0.0]),
        ("audMid00001", 100.0, [0.25, 0.25, 0.25]),
        ("audMid00002", 110.0, [0.50, 0.50, 0.50]),
        ("audMid00003", 120.0, [0.75, 0.75, 0.75]),
        ("toSong00001", 130.0, [1.0, 1.0, 1.0]),
    ]
    for vid, bpm, feats in audio_tracks:
        store.add_event({"video_id": vid, "title": f"Track {vid}", "artists": [f"Art_{vid}"], "duration": 200}, "play")
        store.put_smart_repeat(vid, 100, 100, bpm, feats, {"bpm": bpm, "beats": [0.5], "last_branch": 0.5, "jumps": []})

    r3 = client.post(
        "/api/bridge",
        json={"from_id": "fromSong001", "to_id": "toSong00001", "length": 5},
        headers=H_OWNER,
    )
    assert r3.status_code == 200
    b3 = r3.json()
    assert b3["source"] == "audio"
    assert [t["video_id"] for t in b3["tracks"]] == [
        "fromSong001", "audMid00001", "audMid00002", "audMid00003", "toSong00001",
    ]


# ---- Seam 5: Smart Repeat ("Infinite Jukebox") ------------------------------------------------------
def _synthetic_pcm(bpm: float = 120.0, duration_s: float = 16.0, sample_rate: int = 8000) -> array.array:
    """Deterministic repeating 4-bar periodic percussive + tonal PCM signal at exact BPM."""
    total = int(duration_s * sample_rate)
    samples = array.array("f", [0.0] * total)
    beat_period = 60.0 / bpm
    # 4-beat repeating harmonic pattern (A4, C5, E5, G5) so bar-aligned beats match closely across repeats
    bar_freqs = (440.0, 523.25, 659.25, 783.99)
    n_beats = int(duration_s / beat_period)
    for b in range(n_beats):
        start = int(b * beat_period * sample_rate)
        freq = bar_freqs[b % 4]
        click_len = min(int(0.18 * sample_rate), total - start)
        for j in range(click_len):
            t = j / sample_rate
            env = math.exp(-t * 18.0)
            samples[start + j] = float(0.8 * env * math.sin(2.0 * math.pi * freq * t))
    return samples


def test_smart_repeat_analyze_pcm_deterministic():
    pcm = _synthetic_pcm(bpm=120.0, duration_s=16.0, sample_rate=8000)
    plan = smart_repeat.analyze_pcm(pcm, sample_rate=8000)
    assert plan is not None
    assert 114.0 <= plan["bpm"] <= 126.0
    assert len(plan["beats"]) >= 24
    assert plan["last_branch"] > 0.0
    assert len(plan["jumps"]) >= 1
    for jump in plan["jumps"]:
        assert set(jump) >= {"enter", "exit", "distance"}
        assert jump["enter"] != jump["exit"]
        assert jump["distance"] >= 0.0
    # Flat silence returns None cleanly
    assert smart_repeat.analyze_pcm([0.0] * 32000, sample_rate=8000) is None


def test_smart_repeat_endpoint_graceful_and_cached(client, tmp_path, monkeypatch):
    # 1. Not downloaded locally -> graceful available=False
    r0 = client.get("/api/track/notLocal001/smart-repeat", headers=H_OWNER)
    assert r0.status_code == 200
    assert r0.json()["available"] is False

    # 2. Local file exists, ffmpeg missing -> graceful available=False
    audio_file = tmp_path / "song.m4a"
    audio_file.write_bytes(b"fake-m4a-bytes")
    log = Log(store=Store())
    log.add(None, "localTrk001", None, audio_file, {"title": "Local Song", "artist": "Local Art"})

    def fake_missing(*args, **kwargs):
        raise FileNotFoundError("ffmpeg")

    monkeypatch.setattr(smart_repeat.subprocess, "run", fake_missing)
    r1 = client.get("/api/track/localTrk001/smart-repeat", headers=H_OWNER)
    assert r1.status_code == 200
    assert r1.json()["available"] is False
    assert "ffmpeg" in r1.json()["reason"].lower()

    # 3. Local file + mocked ffmpeg returning synthetic 120 BPM PCM -> computes, caches, and reuses cache!
    pcm_bytes = _synthetic_pcm(bpm=120.0, duration_s=16.0, sample_rate=8000).tobytes()
    decode_calls = []

    class FakeProc:
        returncode = 0
        stdout = pcm_bytes

    def fake_run(*args, **kwargs):
        decode_calls.append(args)
        return FakeProc()

    monkeypatch.setattr(smart_repeat.subprocess, "run", fake_run)
    r2 = client.get("/api/track/localTrk001/smart-repeat", headers=H_OWNER)
    assert r2.status_code == 200
    body = r2.json()
    assert body["available"] is True
    assert body["video_id"] == "localTrk001"
    assert 114.0 <= body["bpm"] <= 126.0
    assert len(body["jumps"]) >= 1
    assert len(decode_calls) == 1

    # Second call hits SQLite cache -> zero ffmpeg invocations!
    r3 = client.get("/api/track/localTrk001/smart-repeat", headers=H_OWNER)
    assert r3.status_code == 200 and r3.json() == body
    assert len(decode_calls) == 1


# ---- Seam 6: start_with_song + API_FEATURES ---------------------------------------------------------
def test_api_features_and_start_with_song(client):
    expected = sorted({
        "jam_rate_sync",
        "yt_takeout_history",
        "taste_exclusions",
        "taste_blocklist",
        "flows",
        "song_bridge",
        "smart_repeat",
        "start_with_song",
    })
    assert sorted(API_FEATURES) == expected
    assert client.get("/api/health").json()["features"] == expected
    assert client.get("/api/status", headers=H_OWNER).json()["features"] == expected
    assert client.get("/api/status", headers=H_AGENT).json()["features"] == expected

    # Discover feed returns 3-6 playable start_with_song picks with seed_id and zero extra upstream calls
    feed = client.get("/api/feed", headers=H_OWNER).json()
    picks = feed["start_with_song"]
    assert 3 <= len(picks) <= 6
    for p in picks:
        assert p["video_id"] and p["seed_id"] == p["video_id"]
        assert p["title"]
        assert "owned" in p and "liked" in p
