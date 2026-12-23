"""Onboarding taste picks (they seed Genius for a new listener) and the Profile page's numbers."""
import random
import time
from datetime import UTC, datetime

import pytest
from starlette.testclient import TestClient

from tapedeck import service
from tapedeck.genius import build
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
PICK_A = {"artist_id": "UCpickA0000000000000000a", "name": "Pick A", "cover": "https://lh3.googleusercontent.com/pa=w60-h60"}
PICK_B = {"artist_id": "UCpickB0000000000000000b", "name": "Pick B"}


def h(tok):
    return {"Authorization": f"Bearer {tok}"}


@pytest.fixture
def client(deck_env, tmp_path):
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        yield c


def _with_artist_songs(fake):
    """The fake artist page gains a top song for each picked artist (the shape ytmusicapi returns)."""
    plain = fake.artist

    def artist(channel_id):
        page = plain(channel_id)
        page["thumbnails"] = [{"url": "https://lh3.googleusercontent.com/a=w60-h60"}]  # the artist's portrait
        if channel_id.startswith("UCpick"):
            letter = channel_id[6]
            page["name"] = f"Pick {letter}"
            page["songs"] = {"results": [{  # a collaboration another artist leads comes first on the page
                "videoId": f"collab{letter}0000"[:11], "title": f"Feature {letter}",
                "artists": [{"name": "Someone Else", "id": "UCelse"}, {"name": f"Pick {letter}", "id": channel_id}],
                "album": {"name": "Theirs", "id": "MPREb_theirs"}}, {
                "videoId": f"pickSong{letter}00"[:11], "title": f"Top song {letter}",
                "artists": [{"name": f"Pick {letter}", "id": channel_id}],
                "album": {"name": f"Album {letter}", "id": f"MPREb_pick{letter}"},
                "thumbnails": [{"url": "https://lh3.googleusercontent.com/s=w60-h60"}]}]}
        return page
    fake.artist = artist
    return fake


# ---- picks seed Genius ------------------------------------------------------------------------
def test_picks_seed_the_first_feed_of_a_new_listener(tmp_path, deck_env):
    fake = _with_artist_songs(deck_env)
    s = Store(tmp_path / "g.db")
    s.set_picks([PICK_A, PICK_B])
    feed = build(s, fake, set(), random.Random(1))
    assert feed["cold_start"] is False, "picks are enough to build a personal feed"
    first = feed["shelves"][0]
    assert first["id"] == "genius-mix" and first["title"] == "From your picks"
    assert first["subtitle"] == "Pick A, Pick B and artists like them"
    assert ("radio", "pickSongA00") in fake.calls and ("radio", "pickSongB00") in fake.calls
    assert any(sh["id"] == f"mix-{PICK_A['artist_id']}" for sh in feed["shelves"]), "a picked artist gets a mix"


def test_picks_step_aside_once_history_is_enough(tmp_path, deck_env):
    fake = _with_artist_songs(deck_env)
    s = Store(tmp_path / "g.db")
    for i in range(4):
        s.add_event({"video_id": f"histSong{i:03d}", "title": f"Hist {i}", "artists": [f"Hist Artist {i}"],
                     "artist_id": f"UChist{i}"}, "finish")
    s.set_picks([PICK_A])
    feed = build(s, fake, set(), random.Random(1))
    assert feed["shelves"][0]["title"] == "Quick picks"
    assert ("radio", "pickSongA00") not in fake.calls


def test_a_private_artist_pick_never_shapes_the_agent_feed(tmp_path, deck_env):
    fake = _with_artist_songs(deck_env)
    s = Store(tmp_path / "g.db")
    s.set_picks([PICK_A])
    build(s, fake, set(), random.Random(1), exclude=lambda t: "Pick A" in (t.get("artists") or [t.get("title")]))
    assert ("radio", "pickSongA00") not in fake.calls and ("artist", PICK_A["artist_id"]) not in fake.calls


def test_picks_that_fail_to_load_cost_a_bounded_number_of_calls(tmp_path, deck_env):
    def broken(channel_id):
        deck_env.calls.append(("artist", channel_id))
        raise LookupError("no page")
    deck_env.artist = broken
    s = Store(tmp_path / "g.db")
    s.set_picks([{"artist_id": f"UCpick{i:018d}", "name": f"Pick {i}"} for i in range(50)])
    feed = build(s, deck_env, set(), random.Random(1))
    assert feed["cold_start"] is True
    assert len([c for c in deck_env.calls if c[0] == "artist"]) <= 12, "at most twice the seeds it needs"


def test_set_picks_replaces_the_list_per_account(tmp_path):
    s = Store(tmp_path / "t.db")
    s.set_picks([PICK_A, PICK_B])
    s.set_picks([PICK_B])
    other = Store(tmp_path / "t.db", account="sam")
    assert [p["artist_id"] for p in s.picks()] == [PICK_B["artist_id"]]
    assert other.picks() == []


# ---- the endpoints: owner and people only --------------------------------------------------------
def test_seed_and_suggest_are_owner_only(client):
    for method, path in (("post", "/api/taste/seed"), ("get", "/api/taste/suggest"), ("get", "/api/profile"),
                         ("put", "/api/profile")):
        r = getattr(client, method)(path, headers=h(AGENT), **({"json": {}} if method != "get" else {}))
        assert r.status_code == 403, path


def test_seed_saves_picks_and_forgets_the_cached_feed(client, deck_env):
    service._feeds["owner"] = {"generated": time.time(), "cold_start": True, "shelves": [], "sig": ""}
    r = client.post("/api/taste/seed", headers=h(OWNER), json={"artists": [PICK_A, PICK_B]})
    assert r.status_code == 200 and r.json() == {"picked": 2}
    assert "owner" not in service._feeds, "the next feed is built from the picks"
    assert [p["name"] for p in Store().picks()] == ["Pick A", "Pick B"]
    picked = client.get("/api/taste/suggest", headers=h(OWNER)).json()["picked"]
    assert [p["artist_id"] for p in picked] == [PICK_A["artist_id"], PICK_B["artist_id"]]
    assert client.post("/api/taste/seed", headers=h(OWNER), json={"artists": [{"name": "no id"}]}).status_code == 400
    assert client.post("/api/taste/seed", headers=h(OWNER), json={"artists": "x"}).status_code == 400


def test_suggest_offers_artists_from_youtube_music_home_with_portraits(client, deck_env):
    _with_artist_songs(deck_env)
    found = client.get("/api/taste/suggest", headers=h(OWNER)).json()["artists"]
    # The fake home shelves have songs without artist ids, so nothing qualifies; the owner's history does.
    assert found == []
    Store().add_event({"video_id": "aaaaaaaaaaa", "title": "A", "artists": ["Fav"], "artist_id": "UCfav"}, "finish")
    found = client.get("/api/taste/suggest", headers=h(OWNER)).json()["artists"]
    assert [(a["title"], a["artist_id"], a["kind"]) for a in found] == [("Fav", "UCfav", "artist")]
    assert found[0]["cover"].startswith("https://lh3.googleusercontent.com/a="), "the artist page's portrait"


# ---- profile numbers ------------------------------------------------------------------------------
def _noon(days_ago: int) -> float:
    """Local noon `days_ago` days back: streaks are counted in the server's local days while the listener's clock is unknown."""
    t = time.localtime(time.time() - days_ago * 86400)
    return time.mktime((t.tm_year, t.tm_mon, t.tm_mday, 12, 0, 0, 0, 0, -1))


def _song(vid, title, artist, aid=None, duration=None, cover=None):
    return {"video_id": vid, "title": title, "artists": [artist], "artist_id": aid, "duration": duration,
            "cover": cover or f"https://lh3.googleusercontent.com/{vid}=w60-h60"}


def _seed_listening(s: Store) -> float:
    now = _noon(0) + 3600
    a = _song("songAAAAAAA", "Nights", "Frank Ocean", "UCfrank", 200)
    b = _song("songBBBBBBB", "Snooze", "SZA", "UCsza", 180)
    c = {**_song("songCCCCCCC", "Texas Sun", "Khruangbin", "UCkhru"), "artists": ["Khruangbin", "Leon Bridges"]}
    t = _noon(0)
    s.add_event(a, "play", t)
    s.add_event(a, "finish", t + 200)          # 200 s
    s.add_event(b, "play", t + 200)
    s.add_event(b, "skip", t + 260)            # 60 s
    s.add_event(c, "play", t + 400)            # no duration, last event: min(now - t, 10 min) = 600 s
    for d in (1, 2):                            # yesterday and the day before: the streak is 3 days
        s.add_event(a, "play", _noon(d))
        s.add_event(a, "finish", _noon(d) + 200)   # 200 s each
    s.add_event(b, "play", _noon(5))
    s.add_event(b, "finish", _noon(5) + 180)       # 180 s; day 5 doesn't touch the streak (day 3 and 4 are empty)
    s.add_event(c, "play", _noon(9))               # outside the week, inside the month
    s.add_event(c, "finish", _noon(9) + 240)
    s.add_event(a, "like", t + 10)                 # opinions are not plays
    return now


def test_profile_numbers_from_seeded_events(tmp_path):
    s = Store(tmp_path / "p.db")
    now = _seed_listening(s)
    st = s.profile_stats(now)
    assert st["minutes_week"] == round((200 + 60 + 600 + 200 + 200 + 180) / 60)
    assert st["streak_days"] == 3
    assert st["plays_week"] == 6
    top = s.top_artists_since(now - 30 * 86400, 5)  # ties: the one played last comes first
    assert [(a["name"], a["plays"]) for a in top] == [("Frank Ocean", 3), ("Khruangbin", 2), ("SZA", 2)]
    assert top[0]["artist_id"] == "UCfrank"
    songs = s.top_songs_since(now - 30 * 86400, 5)
    assert [(x["title"], x["plays"]) for x in songs] == [("Nights", 3), ("Texas Sun", 2), ("Snooze", 2)]
    recent = s.recent_songs(5)
    assert [x["title"] for x in recent] == ["Texas Sun", "Snooze", "Nights"], "newest first, each song once"


def test_streak_survives_until_the_day_ends_and_breaks_after(tmp_path):
    s = Store(tmp_path / "p.db")
    song = _song("songAAAAAAA", "Nights", "Frank Ocean")
    for d in (1, 2):
        s.add_event(song, "play", _noon(d))
    assert s.profile_stats(_noon(0))["streak_days"] == 2, "nothing yet today: yesterday's streak still counts"
    assert Store(tmp_path / "q.db").profile_stats(_noon(0))["streak_days"] == 0


def test_streak_days_are_the_listeners_once_their_clock_is_known(tmp_path):
    """A server in a container runs in UTC. For someone 8 hours behind it, an evening is the server's next day."""
    s = Store(tmp_path / "p.db")
    ahead = time.localtime(datetime(2026, 12, 21, tzinfo=UTC).timestamp()).tm_gmtoff // 60  # this machine's own zone
    s.set_clock(480 - ahead)

    def at(day, hour):
        return datetime(2026, 12, day, hour, tzinfo=UTC).timestamp() + (480 - ahead) * 60
    for day, hour in ((18, 10), (19, 20), (20, 10), (21, 20)):
        s.add_event(_song("songAAAAAAA", "Nights", "Frank Ocean"), "play", at(day, hour))
    assert s.profile_stats(at(21, 21))["streak_days"] == 4
    assert s.profile_stats(at(22, 23))["streak_days"] == 4, "the next day isn't over for them"
    assert s.profile_stats(at(23, 1))["streak_days"] == 0


def test_event_duration_is_stored(tmp_path):
    s = Store(tmp_path / "p.db")
    s.add_event(_song("songAAAAAAA", "Nights", "Frank Ocean", duration=207), "play")
    assert s.db.execute("SELECT duration FROM events").fetchone()[0] == 207


def test_a_persons_profile_shows_only_their_own_listening_and_downloads(client, deck_env):
    owner = Store()
    _seed_listening(owner)
    owner.set_picks([PICK_A])
    log = service.Log()
    job = log.new_job("owner's", actor="owner")
    log.db.execute("INSERT INTO files (job, video_id) VALUES (?, ?)", (job, "songAAAAAAA"))
    log.db.commit()
    owner.add_account("sam")
    owner.set_login("sam", "sam", "secret123")
    tok = client.post("/api/login", json={"username": "sam", "password": "secret123"}).json()["token"]
    p = client.get("/api/profile", headers=h(tok)).json()
    assert p["account"] == "sam" and p["owner"] is False
    assert p["stats"] == {"minutes_week": 0, "streak_days": 0, "plays_week": 0, "downloads": 0}
    assert p["top_artists"] == [] and p["recent"] == [] and p["playlists"] == []
    assert client.get("/api/taste/suggest", headers=h(tok)).json()["picked"] == [], "picks are per person"
    assert client.get("/api/profile", headers=h(OWNER)).json()["stats"]["downloads"] == 1


def test_profile_endpoint(client, deck_env):
    _with_artist_songs(deck_env)
    st = Store()
    st.set_login("owner", "rowan", "secret123")
    _seed_listening(st)
    pid = st.create_playlist("Late drive")
    st.add_playlist_items(pid, [_song("songAAAAAAA", "Nights", "Frank Ocean"), _song("songBBBBBBB", "Snooze", "SZA")])
    p = client.get("/api/profile", headers=h(OWNER)).json()
    assert p["username"] == "rowan" and p["display_name"] == "rowan" and p["owner"] is True
    assert set(p["stats"]) == {"minutes_week", "streak_days", "plays_week", "downloads"}
    assert p["stats"]["downloads"] == 0
    assert [a["name"] for a in p["top_artists"]][:1] == ["Frank Ocean"]
    assert p["top_artists"][0]["cover"].startswith("https://lh3.googleusercontent.com/a="), "portrait from the artist page"
    assert [x["title"] for x in p["top_songs"]][:1] == ["Nights"]
    assert p["playlists"] == [{"id": pid, "name": "Late drive", "count": 2, "source": None, "state": "ready",
                               "covers": ["https://lh3.googleusercontent.com/songAAAAAAA=w60-h60",
                                          "https://lh3.googleusercontent.com/songBBBBBBB=w60-h60"]}]
    assert p["recent"][0]["title"] == "Texas Sun" and p["recent"][0]["ts"] > 0
    assert client.put("/api/profile", headers=h(OWNER), json={"display_name": "  Rowan M  "}).json()["display_name"] == "Rowan M"
    assert client.get("/api/profile", headers=h(OWNER)).json()["display_name"] == "Rowan M"
    assert client.put("/api/profile", headers=h(OWNER), json={"display_name": "  "}).status_code == 400


def test_every_playlist_comes_with_its_covers(client):  # Your Library in the web app draws them
    st = Store()
    for n in range(30):
        st.add_playlist_items(st.create_playlist(f"Mix {n}"), [_song(f"song{n:07d}", "Nights", "Frank Ocean")])
    rows = client.get("/api/my/playlists", headers=h(OWNER)).json()
    assert {x["name"]: x["covers"] for x in rows} == {f"Mix {n}": [f"https://lh3.googleusercontent.com/song{n:07d}=w60-h60"] for n in range(30)}
    # Profile keeps to a few: the desktop app 0.6.0 loads all of Profile's covers ahead of the ones on screen.
    p = client.get("/api/profile", headers=h(OWNER)).json()
    assert (len(p["playlists"]), p["playlist_count"]) == (12, 30)
