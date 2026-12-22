"""The live server's clock is UTC. On 2026-12-21 at 18:00 in New York its feed had a row called "Late night"."""
import time
from datetime import UTC, datetime

import pytest
from starlette.testclient import TestClient

from tapedeck import service
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
H = {"Authorization": f"Bearer {OWNER}"}
NEW_YORK = 300                                                     # Date.getTimezoneOffset(): minutes behind UTC
SIX_PM = datetime(2026, 12, 21, 23, 0, tzinfo=UTC).timestamp()     # 18:00 in New York, 23:00 on the server


@pytest.fixture
def utc_server(deck_env, monkeypatch):
    """A server whose own clock is UTC, at 18:00 New York time, and a listener with evening plays."""
    now = {"t": SIX_PM}
    # Not TZ + tzset(): changing the process's zone under running threads crashed Python once.
    monkeypatch.setattr(time, "localtime", time.gmtime)
    monkeypatch.setattr(time, "time", lambda: now["t"])
    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    st = Store()
    for n in range(8):                                             # more songs than seeds, so one is left for the row
        t = {"title": f"Song {n}", "artists": [f"Band {n}"], "video_id": f"song{n:07d}", "album": "LP"}
        for day in range(1, 4):
            st.add_event(t, "play", SIX_PM - day * 86400)
            st.add_event(t, "finish", SIX_PM - day * 86400 + 60)
    return now


def _moment(c, query=""):
    shelves = c.get(f"/api/feed{query}", headers=H).json()["shelves"]
    return next((s["title"] for s in shelves if s["id"] == "moment"), None)


def _client():
    return TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False))


def test_the_row_follows_the_listeners_clock(utc_server):
    with _client() as c:
        assert _moment(c, f"?tz={NEW_YORK}") == "Tonight"


def test_an_unknown_clock_on_a_utc_server_makes_no_claim_about_the_time_of_day(utc_server):
    with _client() as c:
        assert _moment(c) == "Around this time"


def test_the_recap_teaches_the_feed_the_clock_so_shipped_apps_get_it_too(utc_server):
    with _client() as c:
        assert c.get(f"/api/recap?period=week&tz={NEW_YORK}", headers=H).status_code == 200
        assert _moment(c) == "Tonight"


def test_the_row_leaves_when_its_part_of_the_day_is_over(utc_server):
    with _client() as c:
        assert _moment(c, f"?tz={NEW_YORK}") == "Tonight"
        utc_server["t"] += 14 * 3600                                # 08:00 the next morning, the same cached feed
        assert _moment(c) != "Tonight"


def test_a_bad_offset_is_refused(utc_server):
    with _client() as c:
        assert c.get("/api/feed?tz=evening", headers=H).status_code == 400


def test_the_neutral_row_leaves_too_when_the_hour_it_was_built_for_is_over(utc_server):
    with _client() as c:
        assert _moment(c) == "Around this time"
        utc_server["t"] += 10 * 3600
        ids = [s["title"] for s in c.get("/api/feed", headers=H).json()["shelves"] if s["id"] == "moment"]
        assert not ids, "songs from 23:00 are not what you play around 09:00"
