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
