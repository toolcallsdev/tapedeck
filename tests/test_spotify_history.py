"""Spotify's listening history in an export: read, stored in its own table, and counted in your recap with Tapedeck's own."""
import calendar
import json

import pytest
from export_fixtures import _zip, spotify_files
from starlette.testclient import TestClient
from test_bulk_import import CatalogYTM

from tapedeck import exports, recap, service
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
H = {"Authorization": f"Bearer {OWNER}"}
ZIP = {**H, "Content-Type": "application/zip"}


def utc(y, m, d, h=12, mi=0):
    return float(calendar.timegm((y, m, d, h, mi, 0)))


def old(end, artist, track, ms):
    return {"endTime": end, "artistName": artist, "trackName": track, "msPlayed": ms}


def ext(ts, artist, track, ms, uri=None, album="Album"):
    return {"ts": ts, "ms_played": ms, "master_metadata_track_name": track, "master_metadata_album_artist_name": artist,
            "master_metadata_album_album_name": album, "spotify_track_uri": uri, "skipped": False}


# the past-year file: two plays of Get Lucky, one of Panama, one skipped after 5 s
OLD = [old("2025-03-01 12:00", "Daft Punk", "Get Lucky", 240_000),
       old("2025-03-02 09:30", "Daft Punk", "Get Lucky", 240_000),
       old("2025-03-02 18:10", "Van Halen", "Panama", 200_000),
       old("2025-03-03 10:00", "Van Halen", "Jump", 5_000)]
# the lifetime file: the first Get Lucky again (to the second), a podcast row, a 29.999 s play, exactly 30 s, Dreams x3
EXT = [ext("2025-03-01T12:00:41Z", "Daft Punk", "Get Lucky", 240_000, "spotify:track:2abcdefghijklmnopqrstu"),
       {"ts": "2025-03-04T08:00:00Z", "ms_played": 900_000, "master_metadata_track_name": None,
        "master_metadata_album_artist_name": None, "episode_name": "Ep 1", "spotify_episode_uri": "spotify:episode:x"},
       ext("2025-03-04T09:00:00Z", "Van Halen", "Jump", 29_999),
       ext("2025-03-04T10:00:00Z", "Van Halen", "Jump", 30_000),
       ext("2026-01-05T08:00:00Z", "Fleetwood Mac", "Dreams", 250_000),
       ext("2026-01-06T08:00:00Z", "Fleetwood Mac", "Dreams", 250_000),
       ext("2026-01-07T08:00:00Z", "Fleetwood Mac", "Dreams", 250_000)]


def history_files(old_rows=OLD, ext_rows=EXT):
    return {"Spotify Account Data/StreamingHistory_music_0.json": json.dumps(old_rows).encode(),
            "Spotify Extended Streaming History/Streaming_History_Audio_2025_0.json": json.dumps(ext_rows).encode()}


def read(files):
    return exports.read(exports.Export.from_files(files))


# ---- reading --------------------------------------------------------------------------------------------------------
def test_both_file_shapes_are_read_and_short_podcast_and_nameless_rows_are_skipped():
    lib = read(history_files())
    assert lib.service == "spotify"
    got = sorted((p.ts, p.artist, p.title, p.ms) for p in lib.history)
    assert got == sorted([
        (utc(2025, 3, 1), "Daft Punk", "Get Lucky", 240_000),   # the old file's minute and the extended file's :41 agree
        (utc(2025, 3, 1), "Daft Punk", "Get Lucky", 240_000),
        (utc(2025, 3, 2, 9, 30), "Daft Punk", "Get Lucky", 240_000),
        (utc(2025, 3, 2, 18, 10), "Van Halen", "Panama", 200_000),
        (utc(2025, 3, 4, 10), "Van Halen", "Jump", 30_000),     # 30 s counts, 29.999 s and 5 s don't
        (utc(2026, 1, 5, 8), "Fleetwood Mac", "Dreams", 250_000),
        (utc(2026, 1, 6, 8), "Fleetwood Mac", "Dreams", 250_000),
        (utc(2026, 1, 7, 8), "Fleetwood Mac", "Dreams", 250_000)])
    spotify_ids = {p.spotify_id for p in lib.history if p.title == "Get Lucky"}
    assert spotify_ids == {None, "2abcdefghijklmnopqrstu"}


def test_history_only_exports_and_odd_rows_are_fine():
    rows = [{"endTime": "not a time", "artistName": "A", "trackName": "T", "msPlayed": 60000},
            {"endTime": "2025-01-01 10:00", "artistName": "A", "trackName": 7, "msPlayed": 60000},  # a number title
            {"endTime": "2025-01-01 10:01", "artistName": "A", "trackName": "T", "msPlayed": "60000"},
            {"endTime": "2025-01-01 10:02", "artistName": "A", "trackName": "T", "msPlayed": True},
            {"endTime": "2025-01-01 10:03", "artistName": "A", "trackName": "T"},
            "junk", None, 5]
    files = {"StreamingHistory_music_0.json": json.dumps(rows).encode(),
             "StreamingHistory_podcast_0.json": json.dumps([old("2025-01-01 10:00", "Show", "Ep", 900_000)]).encode()}
    lib = read(files)
    assert [(p.title, p.artist) for p in lib.history] == [("7", "A")]
    assert not (lib.playlists or lib.likes or lib.artists)


def test_a_library_export_without_history_has_none():
    files = {k: v for k, v in spotify_files().items() if "StreamingHistory" not in k}
    assert read(files).history == []


# ---- storing --------------------------------------------------------------------------------------------------------
def test_storing_the_same_plays_again_adds_nothing_and_accounts_are_apart(tmp_path):
    plays = read(history_files()).history
    s = Store(tmp_path / "t.db")
    assert s.add_outside_plays("spotify", plays) == 7, "the two Get Lucky rows for 2025-03-01 are one play"
    assert s.add_outside_plays("spotify", plays) == 0
    assert s.outside_stats("spotify") == {"plays": 7, "first": utc(2025, 3, 1), "last": utc(2026, 1, 7, 8)}
    assert Store(tmp_path / "t.db", account="sara").outside_stats("spotify")["plays"] == 0
    assert Store(tmp_path / "empty.db").outside_stats("spotify") == {"plays": 0, "first": None, "last": None}


def test_spotify_plays_count_in_the_recap_with_tapedecks_own(tmp_path):
    s = Store(tmp_path / "t.db")
    now = utc(2026, 1, 8)
    dreams = {"video_id": "ddddddddddd", "title": "Dreams", "artists": ["Fleetwood Mac"], "duration": 250}
    for day in (5, 6):  # two Tapedeck plays of the same song Spotify played three times
        s.add_event(dreams, "play", ts=utc(2026, 1, day, 20))
        s.add_event(dreams, "finish", ts=utc(2026, 1, day, 20) + 250)
    before = s.profile_stats(now=now)
    s.add_outside_plays("spotify", read(history_files()).history)
    r = recap.build(s, "2026-01", now=now)
    assert (r["label"], r["plays"], r["songs"], r["artists"]) == ("January 2026", 5, 1, 1)
    assert r["minutes"] == round((2 * 250 + 3 * 250) / 60), "Tapedeck finishes and Spotify play time add up"
    top = r["top_songs"][0]
    assert (top["title"], top["plays"], top["video_id"]) == ("Dreams", 5, "ddddddddddd"), "one song across both"
    assert [(a["name"], a["plays"]) for a in r["top_artists"]] == [("Fleetwood Mac", 5)]
    # 2025 has only Spotify plays: Get Lucky twice (the 03-01 play is in both files but is one listen), Panama, Jump
    y = recap.build(s, "2025", now=now)
    assert (y["plays"], y["songs"], y["artists"]) == (4, 3, 2)
    assert y["minutes"] == round((2 * 240 + 200 + 30) / 60)
    assert [(t["title"], t["artist"], t["plays"]) for t in y["top_songs"]] == [
        ("Get Lucky", "Daft Punk", 2), ("Jump", "Van Halen", 1), ("Panama", "Van Halen", 1)]
    assert y["top_songs"][0]["video_id"] is None and y["top_songs"][0]["cover"] is None
    assert y["busiest_day"] == {"date": "2025-03-02", "plays": 2}
    assert recap.build(s, "2024", now=now)["plays"] == 0
    # the year picker offers every year from the first Spotify play to now
    assert r["years"] == [2026, 2025]
    # the listener's clock: 08:00 UTC on 5 Jan is still 4 Jan in Los Angeles (UTC-8, offset 480)
    assert recap.build(s, "2026-01", tz_offset_min=480, now=now)["busiest_day"]["date"] == "2026-01-06"
    # Profile's week (streak, plays) is Tapedeck listening only: an old export doesn't make a streak
    assert s.profile_stats(now=now) == before


def test_clearing_history_also_clears_imported_spotify_plays(tmp_path):
    s = Store(tmp_path / "t.db")
    other = Store(tmp_path / "t.db", account="sara")
    s.add_outside_plays("spotify", read(history_files()).history)
    other.add_outside_plays("spotify", read(history_files()).history)
    assert s.delete_history() == 7
    assert s.outside_stats("spotify")["plays"] == 0 and recap.build(s, "2025")["plays"] == 0
    assert other.outside_stats("spotify")["plays"] == 7, "another account's history stays"


def test_the_week_is_the_last_seven_days(tmp_path):
    s = Store(tmp_path / "t.db")
    now = utc(2026, 1, 8)
    s.add_outside_plays("spotify", read(history_files()).history)  # Dreams on 5, 6, 7 Jan: inside the week
    w = recap.build(s, "week", now=now)
    assert (w["label"], w["plays"]) == ("This week", 3)
    assert recap.build(s, "week", now=utc(2026, 1, 20))["plays"] == 0


# ---- over HTTP ------------------------------------------------------------------------------------------------------
@pytest.fixture
def client(deck_env, monkeypatch):
    monkeypatch.setattr(service, "_ytm", CatalogYTM())
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        yield c


def _import(client, data: bytes):
    r = client.post("/api/my/import", content=data, headers=ZIP)
    assert r.status_code == 201, r.text
    service.wait_imports()
    return client.get("/api/my/import", headers=H).json()


def test_a_full_export_brings_library_and_history_and_importing_again_adds_no_plays(client):
    data = _zip({**spotify_files(), **history_files()})
    assert client.get("/api/my/outside", headers=H).json() == {"spotify": {"plays": 0, "first": None, "last": None}}
    job = _import(client, data)
    assert job["state"] == "done" and job["likes"]["added"] == 2
    assert job["history"] == {"plays": 8, "added": 7}, "8 plays read; two of them are the same listen"
    assert client.get("/api/my/outside", headers=H).json() == {
        "spotify": {"plays": 7, "first": utc(2025, 3, 1), "last": utc(2026, 1, 7, 8)}}
    r = client.get("/api/recap?period=2025", headers=H).json()
    assert (r["plays"], r["top_artists"][0]["name"]) == (4, "Daft Punk"), "the recap counts the imported plays"
    profile = client.get("/api/profile", headers=H).json()
    assert profile["top_artists"] == [] and profile["top_songs"] == [] and profile["stats"]["plays_week"] == 0
    again = _import(client, data)
    assert again["history"] == {"plays": 8, "added": 0}
    assert client.get("/api/my/outside", headers=H).json()["spotify"]["plays"] == 7


def test_an_export_with_only_listening_history_is_accepted(client):
    job = _import(client, _zip(history_files()))
    assert job["state"] == "done" and job["service"] == "spotify" and job["total"] == 0
    assert job["history"]["added"] == 7
    r = client.post("/api/my/import", content=_zip({"StreamingHistory_music_0.json": b"[]"}), headers=ZIP)
    assert r.status_code == 400 and "listening history" in r.text


def test_the_json_folder_upload_carries_history_too(client):
    files = {k: v.decode() for k, v in history_files().items()}
    r = client.post("/api/my/import", json={"files": files}, headers=H)
    assert r.status_code == 201, r.text
    service.wait_imports()
    assert client.get("/api/my/outside", headers=H).json()["spotify"]["plays"] == 7


def test_agents_cannot_read_spotify_history(client):
    ha = {"Authorization": f"Bearer {AGENT}"}
    assert client.get("/api/my/outside", headers=ha).status_code == 403
    assert client.get("/api/recap?period=2025", headers=ha).status_code == 403
