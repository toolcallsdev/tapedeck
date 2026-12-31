"""2026-12-12: the NAS server got only the first ~1 MB of every song until it was restarted. A fresh process on the
same machine resolved URLs that played in full, so a re-resolve after YouTube refuses must not reuse the cached
YouTube session or visitor id."""
import time

import requests

from tapedeck import service, stream


def _seen_by_resolve(monkeypatch):
    seen = {}

    def fake_resolve(video_id):
        seen["visitor"], seen["session"] = stream._fast["visitor"], stream._fast["session"]
        return "https://upstream.invalid/a?expire=9999999999"
    monkeypatch.setattr(stream, "resolve", fake_resolve)
    return seen


def _cached(monkeypatch):
    old = requests.Session()
    monkeypatch.setitem(stream._fast, "session", old)
    monkeypatch.setitem(stream._fast, "visitor", "stale-visitor")
    monkeypatch.setitem(stream._fast, "at", time.time())
    monkeypatch.setitem(stream._fast, "gen", 0)
    monkeypatch.setitem(stream._fast, "reset_at", 0.0)
    monkeypatch.setattr(service, "_streams", {})
    return old


def test_a_fresh_resolve_starts_a_new_youtube_session(monkeypatch):
    old = _cached(monkeypatch)
    seen = _seen_by_resolve(monkeypatch)
    service.resolve_stream("aaaaaaaaaaa", fresh=True)
    assert seen["visitor"] is None
    assert seen["session"] is not old


def test_a_normal_resolve_keeps_the_cached_session(monkeypatch):
    old = _cached(monkeypatch)
    seen = _seen_by_resolve(monkeypatch)
    service.resolve_stream("aaaaaaaaaaa")
    assert seen["visitor"] == "stale-visitor"
    assert seen["session"] is old


def test_resets_happen_at_most_once_a_minute(monkeypatch):
    """While YouTube refuses every song, each request re-resolves: only the first in a minute starts over."""
    _cached(monkeypatch)
    _seen_by_resolve(monkeypatch)
    service.resolve_stream("aaaaaaaaaaa", fresh=True)
    newer = requests.Session()
    monkeypatch.setitem(stream._fast, "session", newer)
    monkeypatch.setitem(stream._fast, "visitor", "new-visitor")
    service.resolve_stream("bbbbbbbbbbb", fresh=True)
    assert stream._fast["session"] is newer and stream._fast["visitor"] == "new-visitor"


def test_a_visitor_fetched_across_a_reset_is_not_kept(monkeypatch):
    """A home-page fetch that started before a reset must not put the old session's visitor id back."""
    _cached(monkeypatch)
    monkeypatch.setitem(stream._fast, "visitor", None)

    class Page:
        text = '"VISITOR_DATA":"from-old-session"'

    class Old:
        def get(self, *a, **k):
            stream.reset_fast()  # lands while this fetch is in flight
            return Page()
    monkeypatch.setattr(stream, "_session", lambda: Old())
    assert stream._visitor() == "from-old-session"  # this caller still gets an answer
    assert stream._fast["visitor"] is None  # but it isn't cached for the next song


def test_fast_resolve_rotates_past_range_capped_experiment(monkeypatch):
    """YouTube experiment fexp=52227522 caps range requests at ~1 MB (403 on bytes=0- and past 60 s)."""
    _cached(monkeypatch)
    monkeypatch.setitem(stream._fast, "visitor", "bad-visitor")
    visitors = iter(["good-visitor"])
    calls = []

    class FakeResp:
        def __init__(self, url):
            self._url = url

        def json(self):
            return {"playabilityStatus": {"status": "OK"},
                    "streamingData": {"adaptiveFormats": [{"itag": 140, "url": self._url, "approxDurationMs": "115428"}]}}

        def close(self):
            pass

    class FakeSession:
        def get(self, url, **kw):
            class Page:
                text = f'"VISITOR_DATA":"{next(visitors)}"'

                def close(self):
                    pass
            return Page()

        def post(self, url, json=None, **kw):
            vd = json["context"]["client"]["visitorData"]
            calls.append(vd)
            fexp = "51565115,52227522" if vd == "bad-visitor" else "51565116"
            return FakeResp(f"https://rr5.googlevideo.com/videoplayback?itag=140&fexp={fexp}&c=VISIONOS")

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    got = stream.fast_resolve("y94MLroPZDw")
    assert got is not None
    assert "52227522" not in got[0]
    assert calls == ["bad-visitor", "good-visitor"]
    assert stream._fast["visitor"] == "good-visitor"


def test_fast_resolve_returns_none_and_clears_visitor_when_all_attempts_capped(monkeypatch):
    _cached(monkeypatch)
    monkeypatch.setitem(stream._fast, "visitor", "bad-0")
    monkeypatch.setitem(stream._fast, "reset_at", 12345.0)
    visitors = iter(["bad-1", "bad-2", "bad-3", "bad-4"])
    calls = []

    class FakeResp:
        def json(self):
            return {"playabilityStatus": {"status": "OK"},
                    "streamingData": {"adaptiveFormats": [{
                        "itag": 140,
                        "url": "https://rr5.googlevideo.com/videoplayback?itag=140&fexp=51565115,52227522&c=VISIONOS",
                        "approxDurationMs": "115428",
                    }]}}

        def close(self):
            pass

    class FakeSession:
        def get(self, url, **kw):
            class Page:
                text = f'"VISITOR_DATA":"{next(visitors)}"'

                def close(self):
                    pass
            return Page()

        def post(self, url, json=None, **kw):
            calls.append(json["context"]["client"]["visitorData"])
            return FakeResp()

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    assert stream.fast_resolve("y94MLroPZDw") is None
    assert calls == ["bad-0", "bad-1", "bad-2", "bad-3", "bad-4"]
    assert stream._fast["visitor"] is None
    assert stream._fast["reset_at"] == 12345.0


def test_drop_visitor_does_not_clobber_newer_visitor(monkeypatch):
    _cached(monkeypatch)
    monkeypatch.setitem(stream._fast, "visitor", "good-visitor")
    stream._drop_visitor("stale-bad-visitor")
    assert stream._fast["visitor"] == "good-visitor"
    stream._drop_visitor("good-visitor")
    assert stream._fast["visitor"] is None
