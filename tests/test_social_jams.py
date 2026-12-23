"""Jams on one server: one queue, one clock, several people."""
import json

import pytest
from social_kit import AGENT, OWNER, World, now, song
from starlette.testclient import TestClient

from tapedeck.server import create_app
from tapedeck.social import Social
from tapedeck.store import Store

A, B, C, D, E, F, G = (song(x) for x in "abcdefg")


@pytest.fixture
def world(deck_env, monkeypatch):
    deck_env.radio = lambda *a, **k: []  # nothing for Autoplay to add, unless a test says so
    return World()


def start(person, *songs, index=0, position=0, paused=False):
    return person.ok("POST", "/api/jams", {"queue": list(songs), "index": index, "position_ms": position * 1000, "paused": paused})


def together(world, *songs, **kw):
    """Sara hosts, Omar joined by her code."""
    jam = start(world.sara, *songs, **kw)
    world.omar.ok("POST", "/api/jams/join", {"code": jam["invite"]["code"]})
    return f"/api/jams/{jam['id']}"


def act(who, path, type_, **body):
    return who.ok("POST", f"{path}/act", {"type": type_, **body})


def titles(state):
    return [q["track"]["title"] for q in state["queue"]]


def playing(state):
    return state["queue"][state["index"]]["track"]["title"] if state["index"] >= 0 else None


def test_starting_from_what_you_play_and_joining_in_the_same_second(world):
    jam = start(world.sara, A, B, C, index=1, position=30)
    assert (jam["name"], jam["role"], jam["state"], jam["source"]) == ("Sara's Jam", "host", "live", "server")
    assert (titles(jam), playing(jam), jam["position_ms"], jam["paused"]) == (["Song A", "Song B", "Song C"], "Song B", 30000, False)
    world.clock.tick(12)
    got = world.omar.ok("POST", "/api/jams/join", {"code": jam["invite"]["code"].lower()})
    assert (playing(got), got["position_ms"], got["server_now_ms"]) == ("Song B", 42000, int(world.clock.at * 1000))
    assert got["role"] == "guest" and got["can_control"] is True
    assert [(p["name"], p["role"], p["connected"]) for p in got["people"]] == [("Sara", "host", True), ("Omar", "guest", True)]
    assert got["me"] == got["people"][1]["id"]
    assert "sara" not in str([p["id"] for p in got["people"]]), "ids in a jam say nothing about accounts"
    assert world.omar.ok("GET", "/api/jams")["jam"]["id"] == jam["id"], "a reload finds it again"


def test_everyone_moves_to_the_next_song_by_the_servers_clock(world):
    path = together(world, A, B)
    world.clock.tick(205)
    for person in (world.sara, world.omar):
        got = person.ok("GET", path)
        assert (playing(got), got["paused"]) == ("Song B", False)
        assert got["position_ms"] == 3500, "1.5 s after the 200 s song ended"
    world.clock.tick(300)
    got = world.sara.ok("GET", path)
    assert (playing(got), got["paused"], got["position_ms"]) == ("Song B", True, 200000), "nothing left: it stops at the end"
    got = act(world.omar, path, "add", tracks=[C])
    assert (playing(got), got["paused"], got["position_ms"]) == ("Song C", False, 0), "a song added to a finished jam plays"


def test_a_player_reaching_the_end_moves_everyone_on_once(world):
    path = together(world, A, B, C)
    first = world.sara.ok("GET", path)["queue"][0]["id"]
    world.clock.tick(100)
    assert playing(act(world.omar, path, "ended", item=first)) == "Song A", "a guest cannot end a song halfway"
    world.clock.tick(99)
    assert playing(act(world.omar, path, "ended", item=first)) == "Song B"
    assert playing(act(world.sara, path, "ended", item=first)) == "Song B", "the second report of the same end changes nothing"


def test_two_people_pressing_next_at_once_skip_one_song(world):
    path = together(world, A, B, C)
    first = world.sara.ok("GET", path)["queue"][0]["id"]
    act(world.sara, path, "next", item=first)
    assert playing(act(world.omar, path, "next", item=first)) == "Song B"
    assert playing(act(world.omar, path, "next")) == "Song C"
    assert playing(act(world.omar, path, "previous")) == "Song B"
    world.clock.tick(10)
    got = act(world.omar, path, "previous")
    assert (playing(got), got["position_ms"]) == ("Song B", 0), "past the first seconds, Previous starts the song over"


def test_pause_seek_and_resume_are_for_everyone(world):
    path = together(world, A)
    world.clock.tick(10)
    assert act(world.omar, path, "pause")["paused"] is True
    world.clock.tick(50)
    got = world.sara.ok("GET", path)
    assert (got["paused"], got["position_ms"]) == (True, 10000)
    act(world.sara, path, "seek", position_ms=90000)
    act(world.sara, path, "resume")
    world.clock.tick(5)
    assert world.omar.ok("GET", path)["position_ms"] == 95000


def test_added_songs_play_before_the_hosts_own_list_and_say_who_added_them(world):
    path = together(world, A, B, C)
    act(world.omar, path, "add", tracks=[D])
    got = act(world.sara, path, "add", tracks=[E])
    assert titles(got) == ["Song A", "Song D", "Song E", "Song B", "Song C"]
    assert [(q["added_by"] or {}).get("name") for q in got["queue"]] == [None, "Omar", "Sara", None, None]
    assert titles(act(world.omar, path, "add", tracks=[C], next=True))[:2] == ["Song A", "Song C"]


@pytest.mark.parametrize("to", [2, 4])
def test_a_song_moved_down_the_queue_does_not_hold_up_the_ones_added_after_it(world, to):
    path = together(world, A, B, C, D)
    added = act(world.omar, path, "add", tracks=[E])["queue"][1]["id"]
    act(world.sara, path, "move", item=added, to=to)
    got = act(world.omar, path, "add", tracks=[F])
    assert titles(got)[:3] == ["Song A", "Song F", "Song B"], "before the rest of the host's own list"
    assert titles(got).index("Song E") == to + 1, "the song that was moved stays where it was put"
    act(world.sara, path, "move", item=added, to=2)
    assert titles(act(world.omar, path, "add", tracks=[G]))[:4] == ["Song A", "Song F", "Song E", "Song G"], "moved back up"


def test_an_album_takes_the_place_of_the_hosts_list_also_behind_a_song_moved_down(world):
    path = together(world, A, B, C)
    ids = [q["id"] for q in act(world.omar, path, "add", tracks=[E])["queue"]]
    act(world.sara, path, "move", item=ids[1], to=3)
    assert titles(act(world.omar, path, "play_now", tracks=[F, G])) == ["Song A", "Song F", "Song E", "Song G"]


@pytest.mark.parametrize("rest", [[], [C, D]])
def test_a_song_moved_down_goes_before_the_ones_added_later_when_its_turn_comes(world, rest):
    path = together(world, A, B, *rest)
    added = act(world.omar, path, "add", tracks=[E])["queue"][1]["id"]
    act(world.sara, path, "move", item=added, to=2)
    act(world.sara, path, "next")
    assert titles(act(world.omar, path, "add", tracks=[F])) == ["Song A", "Song B", "Song E", "Song F", *(s["title"] for s in rest)]


def test_a_song_the_host_moved_up_keeps_its_place_and_the_ones_added_stay_in_order(world):
    path = together(world, A, B, C)
    ids = [q["id"] for q in act(world.omar, path, "add", tracks=[D])["queue"]]
    act(world.sara, path, "move", item=ids[3], to=1)
    assert titles(act(world.omar, path, "add", tracks=[E])) == ["Song A", "Song C", "Song D", "Song E", "Song B"]
    assert titles(act(world.sara, path, "play_now", tracks=[F, G])) == ["Song A", "Song F", "Song C", "Song D", "Song E", "Song G"]


def test_reordering_removing_and_jumping(world):
    path = together(world, A, B, C, D)
    ids = [q["id"] for q in world.sara.ok("GET", path)["queue"]]
    assert titles(act(world.omar, path, "move", item=ids[3], to=1)) == ["Song A", "Song D", "Song B", "Song C"]
    got = act(world.omar, path, "play", item=ids[2])
    assert (playing(got), got["position_ms"]) == ("Song C", 0)
    got = act(world.omar, path, "remove", item=ids[0])
    assert (titles(got), playing(got)) == (["Song D", "Song B", "Song C"], "Song C"), "the song that plays keeps playing"
    got = act(world.sara, path, "remove", item=ids[2])
    assert playing(got) == "Song B", "removing the last song that plays falls back to the one before"
    assert world.sara.refused("POST", f"{path}/act", {"type": "play", "item": 999})[0] == 404


def test_playing_an_album_in_a_jam_keeps_what_people_queued(world):
    path = together(world, A, B)
    act(world.omar, path, "add", tracks=[E])
    got = act(world.omar, path, "play_now", tracks=[C, D])
    assert (titles(got), playing(got)) == (["Song A", "Song C", "Song E", "Song D"], "Song C")


def test_the_host_decides_whether_guests_change_what_plays(world):
    path = together(world, A, B)
    assert world.omar.refused("POST", f"{path}/act", {"type": "guest_control", "on": False})[0] == 403
    assert act(world.sara, path, "guest_control", on=False)["guest_control"] is False
    ids = [q["id"] for q in world.omar.ok("GET", path)["queue"]]
    assert world.omar.ok("GET", path)["can_control"] is False
    for body in ({"type": "next"}, {"type": "pause"}, {"type": "seek", "position_ms": 1}, {"type": "play", "item": ids[1]},
                 {"type": "move", "item": ids[1], "to": 0}, {"type": "remove", "item": ids[1]}, {"type": "play_now", "tracks": [C]},
                 {"type": "add", "tracks": [C], "next": True}):
        code, why = world.omar.refused("POST", f"{path}/act", body)
        assert (code, why) == (403, "Only the host can change what's playing in this jam"), body
    mine = act(world.omar, path, "add", tracks=[C])["queue"][1]
    assert mine["track"]["title"] == "Song C"
    assert "Song C" not in titles(act(world.omar, path, "remove", item=mine["id"])), "you can take back your own song"
    act(world.sara, path, "next")


def test_removing_a_guest(world):
    path = together(world, A)
    omar = world.omar.ok("GET", path)["me"]
    assert world.omar.refused("POST", f"{path}/act", {"type": "kick", "person": omar})[0] == 403
    got = act(world.sara, path, "kick", person=omar)
    assert [p["name"] for p in got["people"]] == ["Sara"]
    gone = world.omar.ok("GET", path)
    assert (gone["state"], gone["reason"]) == ("ended", "removed")
    assert world.omar.refused("POST", "/api/jams/join", {"code": got["invite"]["code"]})[0] == 403
    assert world.omar.ok("GET", "/api/jams")["jam"] is None


def test_only_the_host_can_invite_back_someone_they_removed(world):
    path = together(world, A)
    code = world.sara.ok("GET", path)["invite"]["code"]
    world.owner.ok("POST", "/api/jams/join", {"code": code})

    def remove_omar():
        act(world.sara, path, "kick", person=world.omar.ok("GET", path)["me"])
        assert world.omar.refused("POST", "/api/jams/join", {"code": code}) == (403, "The host removed you from this jam")
    remove_omar()
    assert world.owner.refused("POST", f"{path}/invite", {"people": ["omar"]}) == (403, "The host removed them from this jam")
    assert world.omar.ok("GET", "/api/jams")["invites"] == []
    world.sara.ok("POST", f"{path}/invite", {"people": ["omar"]})
    [i] = world.omar.ok("GET", "/api/jams")["invites"]
    assert world.omar.ok("POST", "/api/jams/join", {"code": i["code"]})["role"] == "guest"
    remove_omar()


def test_a_guest_leaves_alone_and_the_host_ends_it_for_all(world):
    path = together(world, A)
    assert world.omar.ok("POST", f"{path}/leave") == {"ended": False}
    assert world.omar.refused("GET", path)[0] == 404
    code = world.sara.ok("GET", path)["invite"]["code"]
    world.omar.ok("POST", "/api/jams/join", {"code": code})
    assert world.sara.ok("POST", f"{path}/leave") == {"ended": True}
    got = world.omar.ok("GET", path)
    assert (got["state"], got["reason"]) == ("ended", "host_left")
    assert world.omar.refused("POST", f"{path}/act", {"type": "next"})[0] == 404
    assert world.owner.refused("POST", "/api/jams/join", {"code": code}) == (404, "That jam is over, or the code is wrong")
    world.clock.tick(601)
    assert world.omar.refused("GET", path)[0] == 404


def test_dropping_out_and_coming_back(world):
    path = together(world, A, B, C)
    world.clock.tick(41)
    got = world.sara.ok("GET", path)
    assert [p["connected"] for p in got["people"]] == [True, False]
    rev = got["rev"]
    back = world.omar.ok("GET", path)
    assert back["people"][1]["connected"] and back["rev"] > rev and back["position_ms"] == 41000
    for _ in range(8):
        world.clock.tick(38)
        got = world.sara.ok("GET", path)
    assert [p["name"] for p in got["people"]] == ["Sara"], "gone for five minutes: out"
    assert world.omar.refused("GET", path)[0] == 404


def test_the_host_dropping_out(world):
    path = together(world, A, B, C)
    world.clock.tick(41)
    got = world.omar.ok("GET", path)
    assert got["host_away"] is True and got["state"] == "live", "the music goes on"
    assert world.sara.ok("GET", path)["host_away"] is False
    for _ in range(8):
        world.clock.tick(38)
        got = world.omar.ok("GET", path)
    assert (got["state"], got["reason"]) == ("ended", "host_lost")


def test_asking_which_jam_you_are_in_does_not_keep_it_going(world):
    """The phone that hosted is gone; the app on the host's computer goes on asking for invites all day."""
    path = together(world, A, B, C)
    for _ in range(31):
        world.clock.tick(10)
        world.sara.ok("GET", "/api/jams")
        got = world.omar.ok("GET", path)
    assert (got["state"], got["reason"]) == ("ended", "host_lost")
    start(world.sara, D)
    world.clock.tick(6 * 3600)
    start(world.sara, E)  # a jam nobody looked at for hours is not in the way either


def test_a_server_restart_loses_nothing(world):
    path = together(world, A, B)
    world.clock.tick(30)
    app = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False, social=Social(now=world.clock))
    world.omar.client = TestClient(app)
    world.clock.tick(5)
    got = world.omar.ok("GET", path)
    assert (playing(got), got["position_ms"], len(got["people"])) == ("Song A", 35000, 2)


def test_inviting_people_on_this_server(world):
    jam = start(world.sara, A)
    path = f"/api/jams/{jam['id']}"
    assert world.omar.ok("GET", "/api/jams") == {"jam": None, "invites": []}
    world.sara.ok("POST", f"{path}/invite", {"people": ["omar"]})
    [i] = world.omar.ok("GET", "/api/jams")["invites"]
    assert (i["code"], i["name"], i["host"]["name"], i["people"]) == (jam["invite"]["code"], "Sara's Jam", "Sara", 1)
    assert world.owner.ok("GET", "/api/jams")["invites"] == []
    world.sara.ok("PUT", "/api/social/settings", {"share_listening": True})
    world.sara.ok("POST", "/api/social/now", now(A))
    assert world.omar.ok("GET", "/api/social/friends")["friends"][0]["invite"] == jam["invite"]["code"]
    assert world.owner.ok("GET", "/api/social/friends")["friends"][0]["invite"] is None
    world.omar.ok("POST", "/api/jams/join", {"code": i["code"]})
    assert world.omar.ok("GET", "/api/jams")["invites"] == []
    assert world.sara.refused("POST", f"{path}/invite", {"people": ["nobody"]})[0] == 404


def test_one_jam_at_a_time_and_at_most_32_people(world):
    path = together(world, A)
    code = world.sara.ok("GET", path)["invite"]["code"]
    assert world.omar.refused("POST", "/api/jams", {"queue": [B], "index": 0, "position_ms": 0, "paused": False})[0] == 409
    other = start(world.owner, B)["invite"]["code"]
    assert world.omar.refused("POST", "/api/jams/join", {"code": other})[0] == 409
    assert world.omar.ok("POST", "/api/jams/join", {"code": code})["role"] == "guest", "joining the one you are in is fine"
    from social_kit import Person
    for n in range(30):
        Person(world.client, Store().add_account(f"p{n}")).ok("POST", "/api/jams/join", {"code": code})
    late = Person(world.client, Store().add_account("late"))
    assert late.refused("POST", "/api/jams/join", {"code": code}) == (409, "This jam is full (32 people)")


def test_waiting_for_news(world):
    path = together(world, A)
    rev = world.omar.ok("GET", path)["rev"]
    assert world.omar.ok("GET", f"{path}?rev={rev}&wait=0")["rev"] == rev
    act(world.sara, path, "pause")
    assert world.omar.ok("GET", f"{path}?rev={rev}&wait=25")["paused"] is True, "a missed change answers at once"
    import threading
    import time
    rev = world.omar.ok("GET", path)["rev"]
    threading.Timer(0.4, lambda: act(world.sara, path, "resume")).start()
    began = time.monotonic()
    assert world.omar.ok("GET", f"{path}?rev={rev}&wait=10")["paused"] is False
    assert time.monotonic() - began < 5


def test_autoplay_keeps_a_jam_going(world, deck_env):
    deck_env.radio = lambda vid, limit=25: [deck_env._t(vid, "seed", "Seed"), *(deck_env._t(f"radio{i:06d}", f"Radio {i}", f"Band {i}") for i in range(12))]
    world.social.jams.spawn = lambda work: work()
    path = together(world, A)
    got = world.omar.ok("GET", path)
    assert len(got["queue"]) > 5 and got["queue"][1]["added_by"] is None
    assert titles(act(world.omar, path, "add", tracks=[B]))[:2] == ["Song A", "Song B"], "a person's song goes before Autoplay's"


def test_an_empty_jam_waits_for_its_first_song(world):
    jam = start(world.sara, index=-1)
    assert (jam["index"], jam["queue"], jam["position_ms"]) == (-1, [], 0)
    got = act(world.sara, f"/api/jams/{jam['id']}", "add", tracks=[A])
    assert (playing(got), got["paused"]) == ("Song A", False)


def test_a_seek_that_comes_after_the_last_song_was_removed_changes_nothing(world):
    path = together(world, A)
    act(world.sara, path, "remove", item=world.sara.ok("GET", path)["queue"][0]["id"])
    act(world.omar, path, "seek", position_ms=60000)  # he let go of the bar before he saw that the song is gone
    got = act(world.sara, path, "add", tracks=[B, C])
    assert (playing(got), got["paused"], got["position_ms"]) == ("Song B", False, 0)


def test_strangers_agents_and_bad_input(world):
    path = together(world, A)
    assert world.owner.refused("GET", path)[0] == 404
    assert world.owner.refused("POST", f"{path}/act", {"type": "next"})[0] == 404
    assert world.owner.refused("POST", f"{path}/leave")[0] == 404
    for method, p, body in (("GET", "/api/jams", None), ("POST", "/api/jams", {"queue": []}), ("GET", path, None),
                            ("POST", "/api/jams/join", {"code": "x"}), ("POST", f"{path}/act", {"type": "next"})):
        assert world.agent.refused(method, p, body)[0] == 403
    for body in ({}, {"type": "dance"}, {"type": "seek"}, {"type": "seek", "position_ms": -5}, {"type": "add"},
                 {"type": "add", "tracks": []}, {"type": "add", "tracks": [{"title": "x"}]}, {"type": "guest_control"},
                 {"type": "move", "item": 1}, {"type": "play", "item": True}):
        assert world.sara.refused("POST", f"{path}/act", body)[0] == 400, body
    big = [{**A, "video_id": f"v{i:010d}"} for i in range(501)]
    assert world.sara.refused("POST", f"{path}/act", {"type": "add", "tracks": big})[0] == 400


def test_nothing_private_travels_with_a_song(world):
    path = together(world, A)
    dirty = {**B, "path": "/music/b.m4a", "liked": True, "owned": True, "cover": "http://192.168.1.4/x", "title": "T" * 900, "duration": "long"}
    act(world.sara, path, "add", tracks=[dirty])
    t = world.omar.ok("GET", path)["queue"][1]["track"]
    assert "path" not in t and t["liked"] is False and t["cover"] is None and len(t["title"]) == 300 and t["duration"] is None


def test_a_song_with_half_an_emoji_does_not_break_the_jam(world):
    """A request can carry half a character as an escape; no answer can, so nobody would hear from the jam again."""
    half = "\ud83d"
    path = together(world, A)

    def add(song):
        return world.client.post(f"{path}/act", headers={**world.omar.headers, "Content-Type": "application/json"},
                                 content=json.dumps({"type": "add", "tracks": [song]})).status_code
    assert add({**B, "title": f"Party \U0001f389{half}", "artists": [f"Band {half}"], "album": f"Album {half}",
                "cover": f"{B['cover']}{half}", "duration": 200.5}) == 200
    assert add({**C, "title": half}) == 400, "no title is left"
    for person in (world.sara, world.omar):
        _, added = person.ok("GET", path)["queue"]
        t = added["track"]
        assert (t["title"], t["artists"], t["album"], t["cover"]) == ("Party \U0001f389", ["Band"], "Album", B["cover"])
        assert type(t["duration"]) is int, "the desktop app reads whole seconds"
        assert person.ok("GET", "/api/jams")


# ---- found in review -------------------------------------------------------------------------
def test_songs_you_hid_never_enter_a_jam(world):
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Artist A", "label": "Artist A"})
    jam = start(world.owner, B, A, C)
    assert (titles(jam), playing(jam), jam["left_out"]) == (["Song B", "Song C"], "Song B", 1)
    path = f"/api/jams/{jam['id']}"
    for body in ({"type": "add", "tracks": [A]}, {"type": "play_now", "tracks": [A]}):
        assert world.owner.refused("POST", f"{path}/act", body) == (400, "You hid this song from agents, so it stays out of jams")
    assert titles(act(world.owner, path, "play_now", tracks=[D, A, E])) == ["Song B", "Song D", "Song E"]
    world.owner.ok("POST", f"{path}/leave")
    jam = start(world.owner, B, A, C, index=1, position=30)
    assert (playing(jam), jam["position_ms"]) == ("Song C", 0), "a hidden song that plays makes way for the next"


def test_a_song_hidden_while_the_jam_plays_makes_way(world):
    jam = start(world.owner, A, B, C)
    world.sara.ok("POST", "/api/jams/join", {"code": jam["invite"]["code"]})
    path = f"/api/jams/{jam['id']}"
    act(world.sara, path, "add", tracks=[{**D, "artists": ["Artist A"]}])  # a guest's own song is theirs to show
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Artist A", "label": "Artist A"})
    seen = world.sara.ok("GET", path)
    assert (titles(seen), playing(seen)) == (["Song D", "Song B", "Song C"], "Song D")


def test_a_guests_rules_leave_the_hosts_songs_alone(world):
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Artist A", "label": "Artist A"})
    jam = start(world.sara, A, B)
    assert titles(world.owner.ok("POST", "/api/jams/join", {"code": jam["invite"]["code"]})) == ["Song A", "Song B"]


def test_someone_removed_sees_nothing_more_of_the_jam(world):
    path = together(world, A)
    act(world.sara, path, "kick", person=world.omar.ok("GET", path)["me"])
    act(world.sara, path, "add", tracks=[B])
    gone = world.omar.ok("GET", path)
    assert (gone["state"], gone["reason"], gone["queue"], gone["people"], gone["invite"]) == ("ended", "removed", [], [], None)
    for _ in range(17):
        world.clock.tick(38)
        world.sara.ok("GET", path)
    assert world.omar.refused("GET", path)[0] == 404


def test_play_now_makes_room_by_replacing_the_hosts_list(world):
    many = [{**A, "video_id": f"v{i:010d}"} for i in range(495)]
    path = f"/api/jams/{start(world.sara, *many)['id']}"
    got = act(world.sara, path, "play_now", tracks=[{**B, "video_id": f"w{i:010d}"} for i in range(12)])
    assert (len(got["queue"]), playing(got)) == (13, "Song B")


def test_autoplay_that_comes_late_or_fails_first_still_carries_on(world, deck_env):
    work = []
    world.social.jams.spawn = work.append
    path = together(world, A)
    world.clock.tick(300)
    assert world.sara.ok("GET", path)["paused"] is True
    deck_env.radio = lambda *a, **k: 1 / 0
    work.pop()()
    work.clear()
    world.sara.ok("GET", path)
    assert work == [], "it does not hammer a service that just failed"
    world.clock.tick(31)
    deck_env.radio = lambda vid, limit=25: [deck_env._t(f"radio{i:06d}", f"Radio {i}", f"Band {i}") for i in range(5)]
    world.sara.ok("GET", path)
    work.pop()()
    got = world.sara.ok("GET", path)
    assert (got["paused"], playing(got)) == (False, "Radio 0")


@pytest.mark.parametrize("encrypted", [False, True], ids=["plain", "encrypted"])
def test_autoplay_leaves_out_what_the_host_turned_down(world, deck_env, encrypted):
    deck_env.radio = lambda vid, limit=25: [deck_env._t(B["video_id"], "Song B", "Artist B"),
                                            *(deck_env._t(f"radio{i:06d}", f"Radio {i}", f"Band {i}") for i in range(4))]
    world.social.jams.spawn = lambda work: work()
    Store().set_login("sara", "sara", "a-long-password")
    signed_in = world.client.post("/api/login", json={"username": "sara", "password": "a-long-password"}).json()["token"]
    world.sara.headers = {"Authorization": f"Bearer {signed_in}"}
    world.sara.ok("POST", "/api/events", {"track": B, "event": "dislike"})
    if encrypted:  # only her own app can open what she turned down: not Omar's, whoever of them asks first
        world.sara.ok("PUT", "/api/privacy/encryption", {"on": True, "password": "a-long-password"})
    path = together(world, A)
    assert "Song B" not in titles(world.omar.ok("GET", path))
    world.clock.tick(1)
    assert titles(world.sara.ok("GET", path)) == ["Song A", "Radio 0", "Radio 1", "Radio 2", "Radio 3"]


def test_a_new_person_never_steps_into_a_deleted_persons_jam(world):
    host = {"Authorization": f"Bearer {OWNER}"}
    path = together(world, A, B)
    assert world.client.delete("/api/admin/users/sara", headers=host).status_code == 200
    r = world.client.post("/api/admin/users", headers=host, json={"username": "sara", "password": "a-long-password"})
    assert r.status_code == 201, r.text
    token = world.client.post("/api/login", json={"username": "sara", "password": "a-long-password"}).json()["token"]
    mine = world.client.get("/api/jams", headers={"Authorization": f"Bearer {token}"}).json()
    assert mine["jam"] is None
    world.clock.tick(301)  # its host is gone for good
    assert world.omar.ok("GET", path)["state"] == "ended"


def test_leaving_and_coming_back_is_one_person(world):
    path = together(world, A, B)
    first = world.omar.ok("GET", path)["me"]
    code = world.sara.ok("GET", path)["invite"]["code"]
    for _ in range(5):
        world.omar.ok("POST", f"{path}/leave")
        assert world.omar.ok("POST", "/api/jams/join", {"code": code})["me"] == first
    [jam] = world.social.jams._all().values()
    assert len(jam.data["people"]) == 2


def test_starting_jams_over_and_over_does_not_fill_the_disk(world):
    refused = None
    for _ in range(12):
        r = world.sara("POST", "/api/jams", {"queue": [A], "index": 0, "position_ms": 0, "paused": False})
        if r.status_code != 201:
            refused = r
            break
        world.sara.ok("POST", f"/api/jams/{r.json()['id']}/leave")
    assert refused is not None and refused.status_code == 409 and "few minutes" in refused.json()["error"]
    world.clock.tick(601)
    start(world.sara, A)
    assert len(world.social.jams._all()) == 1, "the old ones are gone"
