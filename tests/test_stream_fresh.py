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
