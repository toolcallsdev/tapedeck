"""Owner 2026-12-21: "make sure the feed's actually pulling properly from the sources we have". Every source could fail,
or answer with nothing, and the only sign was a thinner feed. The status now says which source, since when and why."""
import logging

import pytest
import requests
from starlette.testclient import TestClient

from tapedeck import service
from tapedeck.models import Track
from tapedeck.outside import Sources
from tapedeck.server import create_app
from tapedeck.store import Store
from tapedeck.ytm import YTM

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
SEED = {"title": "Kill Bill", "artists": ["SZA"], "video_id": "seedAAAAAAA"}


def _client():
    return TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False))


def _h(token):
    return {"Authorization": f"Bearer {token}"}


def _sources(c, token=OWNER):
    return {s["name"]: s for s in c.get("/api/status", headers=_h(token)).json()["sources"]}


class Spotify:
    name = "spotify"

    def __init__(self, answer):
        self.answer = answer

    def similar(self, seed):
        if isinstance(self.answer, Exception):
            raise self.answer
        return self.answer


def test_status_says_which_source_failed_why_and_when_it_last_worked(deck_env, monkeypatch, caplog):
    sp = Spotify([Track(title="Snooze", artists=["SZA"])])
    monkeypatch.setattr(service, "_outside", Sources(sources=[sp]))
    with _client() as c:
        assert _sources(c)["spotify"]["ok"] is None, "never asked is not the same as working"

        service._outside.similar(SEED)
        good = _sources(c)["spotify"]
        assert good["ok"] is True and good["items"] == 1 and good["last_ok"] and good["last_error"] is None

        sp.answer = requests.HTTPError("403 for url: https://x.example/search?q=a&client_id=SECRETCLIENTID123")
        with caplog.at_level(logging.INFO, logger="tapedeck"):
            for n in range(3):
                service._outside.similar({**SEED, "title": f"Other {n}"})
        bad = _sources(c)["spotify"]
        assert bad["ok"] is False and bad["last_ok"] == good["last_ok"]
        assert "403" in bad["last_error"] and "SECRETCLIENTID123" not in bad["last_error"]
        assert sum("source spotify stopped working" in r.message for r in caplog.records) == 1

        sp.answer = [Track(title="Snooze", artists=["SZA"])]
        with caplog.at_level(logging.INFO, logger="tapedeck"):
            service._outside.similar({**SEED, "title": "Back"})
        back = _sources(c)["spotify"]
        assert back["ok"] is True and "403" in back["last_error"], "why it was down stays readable"
        assert sum("source spotify works again" in r.message for r in caplog.records) == 1


def test_a_service_that_keeps_answering_with_nothing_is_failing(deck_env, monkeypatch):
    """A changed page format parses to an empty list, not to an error."""
    monkeypatch.setattr(service, "_outside", Sources(sources=[Spotify([])]))
    with _client() as c:
        service._outside.similar(SEED)
        assert _sources(c)["spotify"]["ok"] is not False, "one song Spotify doesn't have is normal"
        for n in range(6):
            service._outside.similar({**SEED, "title": f"Song {n}"})
        s = _sources(c)["spotify"]
        assert s["ok"] is False and "nothing" in s["last_error"]


def test_youtube_music_parts_are_reported_apart_and_a_cached_answer_is_not_a_new_success(deck_env, monkeypatch):
    class Api:
        def get_home(self, limit):
            return [{"title": "Song mixes", "contents": [{"title": "A", "videoId": f"aaaaaaaaaa{n}", "artists": []} for n in range(3)]}]

        def get_watch_playlist(self, **kw):
            raise requests.ConnectionError("no route")

    y = YTM(gap=0)
    y.api = Api()
    monkeypatch.setattr(service, "_ytm", y)
    with _client() as c:
        y.home()
        first = _sources(c)["youtube-home"]
        assert first["ok"] is True and first["items"] == 3, "songs, not rows"
        y.home()
        assert _sources(c)["youtube-home"]["last_ok"] == first["last_ok"]
        for vid, still_ok in (("seedAAAAAAA", True), ("seedBBBBBBB", False)):
            with pytest.raises(requests.ConnectionError):
                y.radio(vid)
            radio = _sources(c)["youtube-radio"]
            assert "no route" in radio["last_error"], "the first failure shows at once"
            assert (radio["ok"] is not False) is still_ok, "one song failing is not the source failing"
        got = _sources(c)
        assert got["youtube-radio"]["ok"] is False and got["youtube-home"]["ok"] is True


def test_charts_without_charts_are_a_fault_even_when_the_country_list_is_there(deck_env, monkeypatch):
    class Api:
        def get_charts(self):
            return {"countries": {"selected": {"text": "Global"}, "options": ["ZZ", "US"]}, "videos": [], "artists": []}

        def get_explore(self):
            return {"trending": {"playlist": None, "items": []}, "new_releases": [], "moods_and_genres": [{"title": "Chill"}]}

        def get_mood_categories(self):
            raise requests.ConnectionError("no route")

    y = YTM(gap=0)
    y.api = Api()
    monkeypatch.setattr(service, "_ytm", y)
    with _client() as c:
        assert y.catalog() == []
        got = _sources(c)
        assert [got[f"youtube-{n}"]["ok"] for n in ("charts", "explore", "moods")] == [False, False, False]


def test_a_mood_page_that_fails_is_the_moods_failing(deck_env, monkeypatch):
    class Api:
        def get_charts(self):
            return {}

        def get_explore(self):
            return {}

        def get_mood_categories(self):
            return {"Moods & moments": [{"title": "Chill", "params": "p1"}]}

        def get_mood_playlists(self, params):
            raise requests.ConnectionError("no route")

    y = YTM(gap=0)
    y.api = Api()
    monkeypatch.setattr(service, "_ytm", y)
    with _client() as c:
        y.catalog()
        assert "no route" in (_sources(c)["youtube-moods"]["last_error"] or "")


def test_the_list_covers_your_own_data_and_is_the_owners_only(deck_env):
    st = Store()
    st.add_event({**SEED}, "play")
    st.add_event({**SEED}, "like")
    token = Store().add_account("guest")
    with _client() as c:
        got = _sources(c)
        assert (got["history"]["items"], got["likes"]["items"], got["library"]["items"]) == (1, 1, 0)
        assert {"taste-picks", "spotify-history", "soundcloud", "youtube-artists", "youtube-explore", "youtube-charts",
                "youtube-moods", "youtube-visitor-home", "youtube-play-reports"} <= set(got)
        for other in (token, AGENT):
            assert "sources" not in c.get("/api/status", headers=_h(other)).json()
