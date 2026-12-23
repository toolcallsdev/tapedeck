"""What friends are listening to: people on this server who allow it."""
import json
import threading
import time

import pytest
from social_kit import World, now, song

from tapedeck.store import Store

A, B = song("a"), song("b")


@pytest.fixture
def world(deck_env):
    return World()


def share(person, on=True):
    return person.ok("PUT", "/api/social/settings", {"share_listening": on})


def friends(person):
    return person.ok("GET", "/api/social/friends")["friends"]


def test_a_friend_who_shares_shows_the_song_playing_now(world):
    assert world.sara.ok("GET", "/api/social/settings") == {"share_listening": False}
    assert share(world.sara) == {"share_listening": True}
    assert world.sara.ok("POST", "/api/social/now", now(A, 60)) == {"shared": True}
    world.clock.tick(5)
    [f] = friends(world.omar)
    assert (f["id"], f["source"], f["name"], f["playing"]) == ("server:sara", "server", "Sara", True)
    assert (f["track"]["title"], f["track"]["artists"], f["track"]["cover"]) == ("Song A", ["Artist A"], A["cover"])
    assert (f["position_ms"], f["duration_ms"]) == (65000, 200000), "the server counts the position on by itself"
    assert f["at"] == world.clock.at - 65
    assert friends(world.sara) == [], "you are not in your own list"


def test_half_an_emoji_in_what_someone_plays_does_not_break_the_list(world):
    """A request can carry half a character as an escape, no answer can: nobody who may see them would get the list."""
    share(world.sara)
    half = "\ud83d"

    def play(**odd):
        body = now({**A, "title": f"Song {half}", "artists": [f"Artist {half}"], "album": f"Album {half}", "cover": A["cover"] + half, **odd})
        return world.client.post("/api/social/now", headers={**world.sara.headers, "Content-Type": "application/json"},
                                 content=json.dumps(body)).status_code
    assert play() == 200
    [f] = friends(world.omar)
    assert [f["track"][k] for k in ("title", "artists", "album", "cover")] == ["Song", ["Artist"], "Album", A["cover"]]
    assert play(title=half) == 400, "no title is left"


def played(world, account, s, ago):
    Store(account=account).add_event(s, "play", ts=world.clock.at - ago)


def test_sharing_is_off_until_turned_on_and_shows_nothing_from_before(world):
    played(world, "sara", A, 600)
    assert world.sara.ok("POST", "/api/social/now", now(B)) == {"shared": False}
    assert friends(world.omar) == []
    world.clock.tick(300)
    share(world.sara)
    assert friends(world.omar) == [], "what was played before the switch stays private"
    share(world.sara, False)
    assert friends(world.omar) == []


def test_when_nothing_plays_the_last_song_shows_with_when(world):
    share(world.sara)
    world.clock.tick(10)
    played(world, "sara", A, 1)
    world.sara.ok("POST", "/api/social/now", now(A))
    world.clock.tick(300)  # past the end of a 200 s song, and no device said anything more
    [f] = friends(world.omar)
    assert (f["playing"], f["track"]["title"], f["at"]) == (False, "Song A", world.clock.at - 301)
    assert "position_ms" not in f
    world.sara.ok("POST", "/api/social/now", now(B))
    assert friends(world.omar)[0]["track"]["title"] == "Song B"
    world.sara.ok("POST", "/api/social/now", now(B, 20, paused=True))
    assert friends(world.omar)[0]["playing"] is False, "a paused song is not playing"
    world.sara.ok("POST", "/api/social/now", {"now": None})
    assert friends(world.omar)[0]["playing"] is False


def test_playing_comes_first_then_the_newest(world):
    for p in (world.sara, world.omar, world.owner):
        share(p)
    world.clock.tick(100)
    played(world, "omar", A, 50)
    played(world, "sara", B, 10)
    lily = Store().add_account("lily")
    from social_kit import Person
    seen = lambda: [f["id"] for f in friends(Person(world.client, lily))]
    assert seen() == ["server:sara", "server:omar"]
    world.omar.ok("POST", "/api/social/now", now(A))
    assert seen() == ["server:omar", "server:sara"]


@pytest.fixture
def catalog(deck_env):
    """What YouTube Music says a song is: the privacy check asks it, and never trusts the device."""
    known = {s["video_id"]: s for s in (A, B)}

    def song_row(vid):
        s = known[vid]
        return {"videoId": vid, "title": s["title"], "artists": [{"name": s["artists"][0], "id": f"UC{vid}"}], "album": None}
    deck_env.song_row = song_row
    return known


def test_a_hidden_song_never_shows_even_when_the_rule_comes_mid_song(world, catalog):
    share(world.owner)
    world.clock.tick(100)
    played(world, "owner", B, 50)
    played(world, "owner", A, 1)
    world.owner.ok("POST", "/api/social/now", now(A))
    assert friends(world.sara)[0]["track"]["title"] == "Song A"
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Artist A", "label": "Artist A"})
    [f] = friends(world.sara)
    assert (f["playing"], f["track"]["title"]) == (False, "Song B"), "the last song that may be shown stands in"
    world.owner.ok("POST", "/api/private", {"kind": "song", "key": B["video_id"], "label": "B"})
    assert friends(world.sara) == []


def test_a_song_that_cannot_be_checked_is_private(world, deck_env):
    share(world.owner)
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Someone else", "label": "x"})
    world.owner.ok("POST", "/api/social/now", now(A))  # FakeYTM has no song_row: the lookup fails
    assert friends(world.sara) == []


def test_the_list_does_not_wait_for_a_youtube_music_that_gives_no_answer(world, catalog, deck_env):
    answers, asked, song_row = threading.Event(), [], deck_env.song_row

    def silent(vid):
        asked.append(vid)
        answers.wait(15)  # half the client's own time limit
        return song_row(vid)
    deck_env.song_row = silent
    share(world.owner)
    world.clock.tick(100)
    played(world, "owner", B, 50)
    played(world, "owner", A, 1)
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Someone else", "label": "x"})
    began = time.monotonic()
    seen = friends(world.sara)
    assert time.monotonic() - began < 10
    assert seen == friends(world.sara) == [], "a song that is still being checked is private"
    assert sorted(asked) == [A["video_id"], B["video_id"]], "the next poll waits for the same lookups and starts none"
    answers.set()
    assert friends(world.sara)[0]["track"]["title"] == "Song A"


def _pause(world, link, how, on):
    """Both ways to pause: the Mac app hands the link over again, any other app only says so."""
    world.owner.ok(how, "/api/backrooms", {**link, "paused": on} if how == "PUT" else {"paused": on})


@pytest.mark.parametrize("how", ["PUT", "PATCH"])
def test_pausing_the_backrooms_link_hides_the_owner_here_too(world, monkeypatch, how):
    from tapedeck import backrooms
    monkeypatch.setattr(backrooms, "_send", lambda *a, **k: 200)
    link = {"base": "https://thebackrooms.app", "username": "alice", "paused": False,
            "token": "br_app_00000000-0000-0000-0000-000000000000." + "a" * 43}
    share(world.owner)
    world.owner.ok("PUT", "/api/backrooms", link)
    world.owner.ok("POST", "/api/backrooms/now", now(A))
    assert friends(world.sara)[0]["track"]["title"] == "Song A", "the web player's Backrooms report counts here too"
    _pause(world, link, how, True)
    assert friends(world.sara) == []


def test_the_list_carries_your_own_likes_not_theirs(world):
    share(world.sara)
    world.sara.ok("POST", "/api/social/now", now(A))
    Store(account="sara").add_event(A, "like")
    assert friends(world.omar)[0]["track"]["liked"] is False
    Store(account="omar").add_event(A, "like")
    assert friends(world.omar)[0]["track"]["liked"] is True


def test_people_and_the_overall_answer(world):
    assert [(p["id"], p["name"]) for p in world.sara.ok("GET", "/api/social/people")] == [("owner", "owner"), ("omar", "Omar")]
    got = world.sara.ok("GET", "/api/social/friends")
    assert got == {"friends": [], "sharing": {"server": False, "backrooms": False}, "people": 2, "backrooms": "in_app"}
    assert world.owner.ok("GET", "/api/social/friends")["backrooms"] == "not_linked"


def test_agents_and_bad_input_are_refused(world):
    for method, path, body in (("GET", "/api/social/friends", None), ("GET", "/api/social/people", None),
                               ("GET", "/api/social/settings", None), ("POST", "/api/social/now", {"now": None})):
        assert world.agent.refused(method, path, body)[0] == 403
    assert world.sara.refused("PUT", "/api/social/settings", {"share_listening": "yes"})[0] == 400
    assert world.sara.refused("POST", "/api/social/now", {"now": {"video_id": "x"}})[0] == 400


def test_a_removed_account_leaves_nothing_behind(world):
    share(world.sara)
    world.sara.ok("POST", "/api/social/now", now(A))
    Store().remove_account("sara")
    assert friends(world.omar) == []
    Store().add_account("sara")
    assert friends(world.omar) == [], "a new account under the old name starts with sharing off"


# ---- found in review -------------------------------------------------------------------------
@pytest.mark.parametrize("how", ["PUT", "PATCH"])
def test_what_played_while_paused_stays_private_after_resuming(world, monkeypatch, how):
    from tapedeck import backrooms
    monkeypatch.setattr(backrooms, "_send", lambda *a, **k: 200)
    monkeypatch.setattr(backrooms, "_private", lambda *a: False)
    link = {"base": "https://thebackrooms.app", "username": "alice", "paused": True,
            "token": "br_app_00000000-0000-0000-0000-000000000000." + "a" * 43}
    share(world.owner)
    world.owner.ok("PUT", "/api/backrooms", link)
    world.clock.tick(100)
    played(world, "owner", A, 50)
    world.owner.ok("POST", "/api/social/now", now(A))
    world.clock.tick(1)
    _pause(world, link, how, False)
    assert friends(world.sara) == []


@pytest.mark.parametrize("end", ["disconnected", "revoked"])
def test_what_played_while_paused_stays_private_when_the_link_ends(world, monkeypatch, end):
    from tapedeck import backrooms
    from tapedeck.social import wire
    monkeypatch.setattr(backrooms, "_send", lambda *a, **k: 200)
    monkeypatch.setattr(wire.time, "time", world.clock)
    share(world.owner)
    world.owner.ok("PUT", "/api/backrooms", {"base": "https://thebackrooms.app", "username": "alice", "paused": True,
                                             "token": "br_app_00000000-0000-0000-0000-000000000000." + "a" * 43})
    world.clock.tick(100)
    played(world, "owner", A, 50)
    world.owner.ok("POST", "/api/social/now", now(A))
    world.clock.tick(1)
    if end == "disconnected":
        world.owner.ok("DELETE", "/api/backrooms")
    else:
        class Answer:
            status_code = 401
        monkeypatch.setattr(wire.http_pool, "thread_session", lambda name: type("S", (), {"request": lambda *a, **k: Answer})())
        with pytest.raises(wire.NotLinked):
            wire.HttpWire().friends()
    assert friends(world.sara) == []


def test_a_second_device_pausing_another_song_does_not_take_the_playing_one_down(world):
    share(world.sara)
    world.sara.ok("POST", "/api/social/now", now(A))
    world.sara.ok("POST", "/api/social/now", {**now(B, 20, paused=True), "page": 2})
    assert friends(world.omar)[0]["track"]["title"] == "Song A"
    world.sara.ok("POST", "/api/social/now", now(B, 0, paused=True))
    assert friends(world.omar) == [], "the first one plays it no more: it has another song up"


def test_pictures_show_and_a_turned_off_account_does_not(world):
    share(world.sara)
    world.sara.ok("POST", "/api/social/now", now(A))
    Store(account="sara").set_avatar(b"jpeg", "abc123")
    [f] = friends(world.omar)
    assert f["avatar"] == "/api/avatars/sara?v=abc123"
    assert {p["id"]: p["avatar"] for p in world.omar.ok("GET", "/api/social/people")} == {"owner": None, "sara": f["avatar"]}
    world.owner.ok("PATCH", "/api/admin/users/sara", {"disabled": True})
    assert friends(world.omar) == []
    assert [p["id"] for p in world.omar.ok("GET", "/api/social/people")] == ["owner"]
