"""Your month / year in Tapedeck: built from each account's own listening events."""
import calendar

import pytest
from starlette.testclient import TestClient

from tapedeck import recap
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"


def utc(y, m, d, h=12):
    return float(calendar.timegm((y, m, d, h, 0, 0)))


def song(vid, title, artists, duration=None):
    return {"video_id": vid, "title": title, "artists": artists, "duration": duration, "cover": f"https://lh3.googleusercontent.com/{vid}=w60-h60"}


A = song("aaaaaaaaaaa", "Song A", ["Artist A"], 200)
B = song("bbbbbbbbbbb", "Song B", ["Artist B", "Artist A"], 180)
C = song("ccccccccccc", "Song C", ["Artist C"])  # no duration known


def listen(s, t, day, finished=True, month=12, year=2026, hour=12, skip_after=None):
    """A play; then, as the apps log them, a finish at 90% of the song (one of unknown length runs 240 s) or a skip
    `skip_after` seconds in."""
    start = utc(year, month, day, hour)
    s.add_event(t, "play", ts=start)
    if skip_after is not None:
        s.add_event(t, "skip", ts=start + skip_after)
    elif finished:
        s.add_event(t, "finish", ts=start + 0.9 * (t["duration"] or 240))


def test_month_recap_counts_plays_songs_artists_and_minutes(tmp_path):
    s = Store(tmp_path / "t.db")
    listen(s, A, 1)
    listen(s, A, 2, hour=10)
    listen(s, A, 2, hour=11)
    listen(s, B, 2)
    listen(s, C, 3)
    listen(s, A, 4, skip_after=36)  # skipped 36 s in: a play, and 36 s of listening
    listen(s, A, 5, month=11)  # another month: not counted
    s.add_event(A, "like", ts=utc(2026, 12, 6))  # likes are not plays
    r = recap.build(s, "2026-12")
    assert r["period"] == "2026-12" and r["label"] == "December 2026"
    assert r["plays"] == 6
    assert r["songs"] == 3
    assert r["artists"] == 3
    # The time each play ran, as Profile counts it: 3 whole plays of A (200 s), B (180 s), C (240 s, its length unknown
    # so capped at 10 minutes, and counted in untimed), and 36 s of the skipped A
    assert r["minutes"] == round((3 * 200 + 180 + 240 + 36) / 60)
    assert r["untimed"] == 1
    assert [t["video_id"] for t in r["top_songs"]] == ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"]
    assert r["top_songs"][0]["plays"] == 4
    assert r["top_songs"][0]["title"] == "Song A" and r["top_songs"][0]["cover"]
    # Artist A gets credit for B's plays too (a featured artist counts)
    assert [(a["name"], a["plays"]) for a in r["top_artists"]] == [("Artist A", 5), ("Artist B", 1), ("Artist C", 1)]
    assert r["busiest_day"] == {"date": "2026-12-02", "plays": 3}


def test_a_play_with_nothing_after_it_counts_to_now_at_most_its_length(tmp_path):
    s = Store(tmp_path / "t.db")
    s.add_event(A, "play", ts=utc(2026, 12, 10))  # still playing, or the app quit: no finish or skip logged
    assert recap.build(s, "2026-12", now=utc(2026, 12, 10) + 90)["minutes"] == round(90 / 60)
    assert recap.build(s, "2026-12", now=utc(2026, 12, 11))["minutes"] == round(200 / 60), "never more than its length"


def test_songs_heard_to_the_end_count_in_full_wherever_minutes_are_shown(tmp_path):
    s, now = Store(tmp_path / "t.db"), utc(2026, 12, 20)
    for n in range(30):  # the player moves on by itself
        listen(s, A, 19, hour=n * 200 / 3600)
    s.add_event(A, "play", ts=now - 2000)
    s.add_event(A, "finish", ts=now - 1820)
    s.add_event(B, "play", ts=now - 1810)  # Next, 10 s after the 90%
    s.add_event(B, "skip", ts=now - 1770)
    minutes = (30 * 200 + 190 + 40) / 60
    assert recap.build(s, "week", now=now)["minutes"] == round(minutes)
    assert s.profile_stats(now)["minutes_week"] == s.listening_totals(0, now)["owner"][1] == round(minutes)


def test_year_recap_and_empty_period(tmp_path):
    s = Store(tmp_path / "t.db")
    listen(s, A, 5, month=3)
    listen(s, B, 9, month=11)
    r = recap.build(s, "2026")
    assert r["label"] == "2026" and r["plays"] == 2 and r["songs"] == 2
    empty = recap.build(s, "2025")
    assert empty["plays"] == 0 and empty["top_songs"] == [] and empty["busiest_day"] is None


def test_recap_uses_the_listeners_time_zone(tmp_path):
    s = Store(tmp_path / "t.db")
    s.add_event(A, "play", ts=utc(2027, 1, 1, 2))  # 02:00 UTC on 1 Jan is still 31 Dec in New York (UTC-5)
    assert recap.build(s, "2026-12")["plays"] == 0
    assert recap.build(s, "2026-12", tz_offset_min=300)["plays"] == 1  # JS getTimezoneOffset() for UTC-5


def test_a_song_played_again_from_the_history_page_is_still_that_song(tmp_path):
    s = Store(tmp_path / "t.db")
    listen(s, B, 1)
    row = s.history(1)[0]
    assert row.get("artists") == ["Artist B", "Artist A"], "the apps make the song they play from this row"
    listen(s, {**row, "duration": 180}, 2)
    r = recap.build(s, "2026-12")
    assert [(t["title"], t["plays"]) for t in r["top_songs"]] == [("Song B", 2)]
    assert {a["name"]: a["plays"] for a in r["top_artists"]} == {"Artist B": 2, "Artist A": 2}
    # A play from before the list was kept has only the text, and a name can have a comma.
    s.add_event({"video_id": "ddddddddddd", "title": "Song D", "artists": "Earth, Wind & Fire"}, "play")
    s.add_event({"video_id": "eeeeeeeeeee", "title": "Song E"}, "play")
    assert [h["artists"] for h in s.history(2)] == [[], ["Earth, Wind & Fire"]]


@pytest.mark.parametrize("bad", ["", "26", "2026-13", "2026-1x", "abcd", "1999"])
def test_bad_periods_are_refused(tmp_path, bad):
    with pytest.raises(ValueError):
        recap.build(Store(tmp_path / "t.db"), bad)


def test_events_keep_the_song_length(tmp_path):
    s = Store(tmp_path / "t.db")
    s.add_event(A, "finish")
    for bad in (True, "200", -5, 10**9, float("nan")):
        s.add_event({**A, "duration": bad}, "finish")
    assert [r[0] for r in s.db.execute("SELECT duration FROM events ORDER BY rowid")] == [200, None, None, None, None, None]


@pytest.fixture
def client(deck_env):
    app = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)
    with TestClient(app) as c:
        yield c


def test_recap_route_is_per_account_and_not_for_agents(client):
    h = {"Authorization": f"Bearer {OWNER}"}
    assert client.post("/api/events", headers=h, json={"track": A, "event": "play"}).status_code == 200
    import time
    period = time.strftime("%Y-%m", time.gmtime())
    r = client.get(f"/api/recap?period={period}&tz=0", headers=h)
    assert r.status_code == 200, r.text
    assert r.json()["plays"] == 1 and r.json()["top_songs"][0]["title"] == "Song A"
    # A person's account sees only their own listening.
    tok = Store().add_account("sam")
    assert client.get(f"/api/recap?period={period}", headers={"Authorization": f"Bearer {tok}"}).json()["plays"] == 0
    assert client.get(f"/api/recap?period={period}", headers={"Authorization": f"Bearer {AGENT}"}).status_code == 403
    assert client.get("/api/recap?period=nope", headers=h).status_code == 400
