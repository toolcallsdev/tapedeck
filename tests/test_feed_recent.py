"""Spotify's and Apple Music's homes both open on what you last played (mac-parity/refs). Tapedeck's had neither a
Recently played nor a Jump back in row, though it knows every play."""
import time

from social_kit import Clock, World, song
from starlette.testclient import TestClient

from tapedeck import service
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
DAY = 86400


def _t(n, album=None, artist="Band"):
    return {"title": f"Song {n}", "artists": [artist], "video_id": f"play{n:07d}", "album": album or f"Song {n}",
            "album_id": f"MPREb_{album or n}", "cover": "https://lh3.googleusercontent.com/x"}


def _play(t, days_ago=0.0):
    at = time.time() - days_ago * DAY
    Store().add_event(t, "play", at)
    Store().add_event(t, "finish", at + 60)


def _feed(c, token=OWNER):
    shelves = c.get("/api/feed", headers={"Authorization": f"Bearer {token}"}).json()["shelves"]
    return {s["id"]: s for s in shelves}, [s["id"] for s in shelves]


def _client(monkeypatch):
    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    return TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False))


def test_recently_played_is_second_newest_first_and_as_fresh_as_the_last_play(deck_env, monkeypatch):
    for n in range(5):
        _play(_t(n), days_ago=5 - n)
    with _client(monkeypatch) as c:
        got, order = _feed(c)
        assert order[:2] == ["genius-mix", "recently-played"]
        assert [t["title"] for t in got["recently-played"]["items"]] == [f"Song {n}" for n in (4, 3, 2, 1, 0)]
        assert got["recently-played"]["source"] == "history"
        _play(_t(9))                                         # the feed itself is cached; this row must not be
        assert [t["title"] for t in _feed(c)[0]["recently-played"]["items"]][:2] == ["Song 9", "Song 4"]


def test_jump_back_in_is_albums_you_played_more_than_one_song_from(deck_env, monkeypatch):
    for n in range(3):
        _play(_t(n, "Currents", "Tame Impala"), days_ago=4)
    for n in (3, 4):
        _play(_t(n, "SOS", "SZA"), days_ago=1)
    _play(_t(5, "One song from here"))
    with _client(monkeypatch) as c:
        row = _feed(c)[0]["jump-back-in"]
        assert [(a["title"], a["artists"], a["kind"], a["album_id"]) for a in row["items"]] == [
            ("SOS", ["SZA"], "album", "MPREb_SOS"), ("Currents", ["Tame Impala"], "album", "MPREb_Currents")]


def test_listen_again_does_not_repeat_recently_played(deck_env, monkeypatch):
    for n in range(26):
        _play(_t(n), days_ago=40 - n)
    with _client(monkeypatch) as c:
        got, _ = _feed(c)
        recent = {t["video_id"] for t in got["recently-played"]["items"]}
        again = {t["video_id"] for t in got["listen-again"]["items"]}
        assert len(recent) == 20 and again and not recent & again


def test_agents_and_new_listeners_do_not_get_the_rows(deck_env, monkeypatch):
    with _client(monkeypatch) as c:
        assert "recently-played" not in _feed(c)[1]
        for n in range(4):
            _play(_t(n, "SOS", "SZA"))
        assert not {"recently-played", "jump-back-in", "listen-again"} & set(_feed(c, AGENT)[1])


def test_a_disliked_song_is_not_shown_back(deck_env, monkeypatch):
    for n in range(4):
        _play(_t(n))
    Store().add_event(_t(1), "dislike")
    with _client(monkeypatch) as c:
        assert "Song 1" not in [t["title"] for t in _feed(c)[0]["recently-played"]["items"]]


def test_a_play_stored_without_a_title_cannot_break_the_apps(deck_env, monkeypatch):
    """The apps need a title on every item: one null and the whole feed fails to decode. A play is stored as sent when
    YouTube Music can't be asked for its details."""
    for n in range(4):
        _play(_t(n))
    Store().add_event({"video_id": "bareplay001"}, "play")
    Store().add_event({"video_id": "bareplay002", "album": "LP", "album_id": "MPREb_bare", "title": "x"}, "play")
    with _client(monkeypatch) as c:
        shelves = _feed(c)[0].values()
        assert all(isinstance(t["title"], str) and t["title"] for s in shelves for t in s["items"])


def test_nor_can_it_break_any_other_page(deck_env, monkeypatch):
    """Friends, Profile and Home leave such a play out. Pages that list everything give the song a name, and playing it
    from there asks again for the real one."""
    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    w = World(clock=Clock(time.time() - 5))  # plays are stored at the real time
    w.sara.ok("PUT", "/api/social/settings", {"share_listening": True})
    bare, no_name = {"video_id": "bareplay001"}, "Unknown song"

    def say(event, track):
        w.sara.ok("POST", "/api/events", {"track": track, "event": event})

    def titles(path, *at):
        got = w.sara.ok("GET", path)
        for k in at:
            got = got[k]
        return [t["title"] for t in got]

    def nothing(video_id):
        raise LookupError(video_id)
    with monkeypatch.context() as m:
        m.setattr(deck_env, "song", nothing)
        for event, track in (("play", song("a")), ("play", bare), ("like", bare)):
            say(event, track)
        assert [f["track"]["title"] for f in w.omar.ok("GET", "/api/social/friends")["friends"]] == ["Song A"]
        assert titles("/api/profile", "recent") == titles("/api/profile", "top_songs") == ["Song A"]
        assert titles("/api/history") == [no_name, no_name, "Song A"]
        assert titles("/api/likes") == [no_name]
        seen = w.owner.ok("GET", "/api/admin/overview")
        assert [p["track"]["title"] for p in seen["now_playing"]] == [no_name]
        assert [e["track"]["title"] for e in seen["activity"] if e["what"] == "play"] == [no_name, "Song A"]
        say("dislike", bare)
        assert [d["track"]["title"] for d in w.sara.ok("GET", "/api/dislikes")] == [no_name]
    say("like", w.sara.ok("GET", "/api/history")[0])
    assert titles("/api/likes") == ["A song"]
