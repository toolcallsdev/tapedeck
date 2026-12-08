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


def listen(s, t, day, finished=True, month=12, year=2026):
    s.add_event(t, "play", ts=utc(year, month, day))
    if finished:
        s.add_event(t, "finish", ts=utc(year, month, day) + 1)


def test_month_recap_counts_plays_songs_artists_and_minutes(tmp_path):
    s = Store(tmp_path / "t.db")
    for day in (1, 2, 2):
        listen(s, A, day)
    listen(s, B, 2)
    listen(s, C, 3)
    listen(s, A, 4, finished=False)  # started, then skipped: a play, but no minutes
    listen(s, A, 5, month=11)  # another month: not counted
    s.add_event(A, "like", ts=utc(2026, 12, 6))  # likes are not plays
    r = recap.build(s, "2026-12")
    assert r["period"] == "2026-12" and r["label"] == "December 2026"
    assert r["plays"] == 6
    assert r["songs"] == 3
    assert r["artists"] == 3
    # 3 finished plays of A (200 s) and 1 of B (180 s); C finished but has no length; the skipped A adds nothing
    assert r["minutes"] == round((3 * 200 + 180) / 60)
    assert r["untimed"] == 1
    assert [t["video_id"] for t in r["top_songs"]] == ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"]
    assert r["top_songs"][0]["plays"] == 4
    assert r["top_songs"][0]["title"] == "Song A" and r["top_songs"][0]["cover"]
    # Artist A gets credit for B's plays too (a featured artist counts)
    assert [(a["name"], a["plays"]) for a in r["top_artists"]] == [("Artist A", 5), ("Artist B", 1), ("Artist C", 1)]
    assert r["busiest_day"] == {"date": "2026-12-02", "plays": 3}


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
