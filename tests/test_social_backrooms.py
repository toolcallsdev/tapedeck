"""Friends, shared playlists and jams through the Backrooms. Two homes, each with its own server, and one Backrooms."""
import threading

import pytest
from fake_backrooms import FakeBackrooms
from social_kit import Clock, World, now, song

from tapedeck import backrooms
from tapedeck.store import Store

A, B, C, D = (song(x) for x in "abcd")


@pytest.fixture
def clock():
    return Clock()


@pytest.fixture
def rooms(clock):
    fake = FakeBackrooms(clock)
    fake.befriend("alice", "bob")
    return fake


@pytest.fixture
def home(deck_env, monkeypatch, rooms, clock, tmp_path):
    """home("alice"): a server whose owner is linked as @alice. Each has its own data folder; speaking to one first
    points the process at its folder, as if it were alone on its machine."""
    deck_env.radio = lambda *a, **k: []
    monkeypatch.setattr(backrooms, "_send", lambda *a, **k: 200)

    def make(username, linked=True):
        def here():
            monkeypatch.setenv("TAPEDECK_DATA", str(tmp_path / username))
        here()
        w = World(wire=rooms.wire(username if linked else None), clock=clock, before=here)
        if linked:
            w.owner.ok("PUT", "/api/backrooms", {"base": "https://thebackrooms.app", "username": username, "paused": False,
                                                 "token": "br_app_00000000-0000-0000-0000-000000000000." + "a" * 43})
        w.owner.ok("PUT", "/api/profile", {"display_name": username.capitalize()})
        return w
    return make


def test_a_backrooms_friend_shows_beside_the_people_here(home, rooms, clock):
    w = home("alice")
    rooms.listens("bob", B["video_id"], "Song B", "Artist B", position_ms=20000, along=True)
    w.sara.ok("PUT", "/api/social/settings", {"share_listening": True})
    w.sara.ok("POST", "/api/social/now", now(A))
    got = w.owner.ok("GET", "/api/social/friends")
    assert got["backrooms"] == "ok" and got["sharing"]["backrooms"] is True
    bob = next(f for f in got["friends"] if f["id"] == "backrooms:bob")
    assert (bob["source"], bob["name"], bob["avatar"], bob["playing"], bob["position_ms"]) == ("backrooms", "bob", None, True, 20000)
    assert (bob["track"]["title"], bob["track"]["artists"], bob["listen_along"]) == ("Song B", ["Artist B"], True)
    assert bob["track"]["cover"] == "https://i.ytimg.com/vi/bbbbbbbbbbb/hqdefault.jpg"
    assert {f["id"] for f in got["friends"]} == {"backrooms:bob", "server:sara"}
    clock.tick(5)
    assert next(f for f in w.owner.ok("GET", "/api/social/friends")["friends"] if f["id"] == "backrooms:bob")["position_ms"] == 25000
    assert [f["id"] for f in w.omar.ok("GET", "/api/social/friends")["friends"]] == ["server:sara"], "the owner's friends are the owner's"
    assert w.omar.ok("GET", "/api/social/friends")["backrooms"] == "in_app"


def test_what_a_backrooms_friend_played_last(home, rooms, clock):
    w = home("alice")
    rooms.last["bob"] = {"itemId": C["video_id"], "title": "Song C", "subtitle": "Artist C", "atMs": (clock() - 7200) * 1000}
    [bob] = w.owner.ok("GET", "/api/social/friends")["friends"]
    assert (bob["playing"], bob["track"]["title"], bob["at"]) == (False, "Song C", clock() - 7200)


def test_an_old_or_silent_backrooms_is_said_plainly_and_people_here_still_show(home, rooms, clock):
    w = home("alice")
    w.sara.ok("PUT", "/api/social/settings", {"share_listening": True})
    w.sara.ok("POST", "/api/social/now", now(A))
    for flag, word in (("old", "unsupported"), ("down", "unreachable")):
        clock.tick(20)
        setattr(rooms, flag, True)
        got = w.owner.ok("GET", "/api/social/friends")
        assert (got["backrooms"], [f["id"] for f in got["friends"]]) == (word, ["server:sara"])
        setattr(rooms, flag, False)


def test_listening_along_from_the_friends_list(home, rooms):
    w = home("alice")
    rooms.listens("bob", B["video_id"], "Song B", "Artist B", along=True)
    w.owner.ok("GET", "/api/social/friends")
    assert w.owner.ok("POST", "/api/social/follow", {"id": "backrooms:bob"}) == \
        {"host": "bob", "token": "ticket", "origin": "https://thebackrooms.app"}
    rooms.listens("bob", B["video_id"], "Song B", "Artist B", along=False)
    assert w.owner.refused("POST", "/api/social/follow", {"id": "backrooms:bob"})[0] == 403
    assert w.owner.refused("POST", "/api/social/follow", {"id": "server:sara"})[0] == 404
    assert w.sara.refused("POST", "/api/social/follow", {"id": "backrooms:bob"})[0] == 404


@pytest.fixture
def mix(home):
    w = home("alice")
    pid = w.owner.ok("POST", "/api/my/playlists", {"name": "Road trip"})["id"]
    for i, s in enumerate((A, B)):
        w.owner.ok("POST", f"/api/playlists/{pid}/items", {"track": {**s, "path": "/music/x"}, "slot": i})
    return w, pid


def test_a_playlist_reaches_a_friend_on_another_server(home, rooms, mix):
    alice, pid = mix
    got = alice.owner.ok("POST", f"/api/social/playlists/{pid}/share", {"to": "backrooms", "friends": ["bob"]})
    url = got["backrooms"]["url"]
    assert url.startswith("https://thebackrooms.app/listen/playlist/") and got["backrooms"]["friends"] == ["bob"]
    code = "br-" + url.rsplit("/", 1)[1]
    bob = home("bob")
    [row] = bob.owner.ok("GET", "/api/social/playlists")["with_me"]
    assert (row["id"], row["code"], row["name"], row["count"], row["by"]["name"], row["source"]) == (None, code, "Road trip", 2, "alice", "backrooms")
    page = bob.owner.ok("GET", f"/api/social/shared/{code}")
    assert ([t["title"] for t in page["tracks"]], page["by"]["name"], page["role"], page["playlist_id"]) == (["Song A", "Song B"], "alice", "viewer", None)
    copy = bob.owner.ok("POST", f"/api/social/shared/{code}/copy")
    assert len(bob.owner.ok("GET", f"/api/my/playlists/{copy['id']}")["items"]) == 2
    assert bob.owner.refused("POST", f"/api/social/shared/{code}/join") == (409, "Save a copy to keep a playlist from the Backrooms")
    assert bob.sara.refused("GET", f"/api/social/shared/{code}")[0] == 403


def test_what_leaves_the_server(rooms, mix):
    alice, pid = mix
    alice.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Artist A", "label": "Artist A"})
    alice.owner.ok("POST", f"/api/social/playlists/{pid}/share", {"to": "backrooms", "friends": None})
    [sent] = rooms.shares.values()
    assert sent["songs"] == [{"itemId": "bbbbbbbbbbb", "title": "Song B", "artists": ["Artist B"], "album": None, "durationMs": 200000}]
    assert sent["friends"] is None


def test_changes_are_sent_again_and_stopping_or_deleting_removes_the_copy(rooms, mix):
    alice, pid = mix
    share = f"/api/social/playlists/{pid}/share"
    url = alice.owner.ok("POST", share, {"to": "backrooms", "friends": None})["backrooms"]["url"]
    alice.owner.ok("POST", f"/api/playlists/{pid}/items", {"track": C, "slot": 9})
    alice.tend()
    [sent] = rooms.shares.values()
    assert [s["title"] for s in sent["songs"]] == ["Song A", "Song B", "Song C"]
    assert alice.owner.ok("GET", share)["backrooms"]["url"] == url
    rooms.down = True
    assert alice.owner.ok("DELETE", share)["backrooms"]["url"] is None
    rooms.down = False
    assert len(rooms.shares) == 1
    alice.tend()
    assert rooms.shares == {}, "a stop the Backrooms missed is told again"
    alice.owner.ok("POST", share, {"to": "backrooms", "friends": None})
    alice.owner.ok("DELETE", f"/api/my/playlists/{pid}")
    alice.tend()
    assert rooms.shares == {}


def test_a_stopped_import_that_starts_again_stays_with_its_friends(rooms, mix):
    alice, old = mix
    alice.owner.ok("POST", f"/api/social/playlists/{old}/share", {"to": "backrooms", "friends": ["bob"]})
    with Store().db as db:
        db.execute("UPDATE playlists SET state='failed', source_url='https://open.spotify.com/playlist/x'")
    new, _ = Store().restart_import("https://open.spotify.com/playlist/x")
    alice.tend()
    assert [(s["ref"], s["title"], s["friends"]) for s in rooms.shares.values()] == [(new, "Road trip", ["bob"])]
    [url] = [f"https://thebackrooms.app/listen/playlist/{code}" for code in rooms.shares]
    assert alice.owner.ok("GET", f"/api/social/playlists/{new}/share")["backrooms"]["url"] == url


def test_sharing_through_the_backrooms_needs_a_link_and_a_backrooms_that_can(home, rooms, mix):
    alice, pid = mix
    share = f"/api/social/playlists/{pid}/share"
    rooms.old = True
    assert alice.owner.refused("POST", share, {"to": "backrooms", "friends": None}) == (502, "The Backrooms doesn't support this yet")
    assert alice.owner.ok("GET", share)["backrooms"] == {"state": "ok", "url": None, "friends": None}
    other = home("carol", linked=False)
    pid = other.owner.ok("POST", "/api/my/playlists", {"name": "x"})["id"]
    assert other.owner.refused("POST", f"/api/social/playlists/{pid}/share", {"to": "backrooms", "friends": None}) == (409, "Connect the Backrooms first")
    assert other.owner.ok("GET", f"/api/social/playlists/{pid}/share")["backrooms"]["state"] == "not_linked"
    pid = other.sara.ok("POST", "/api/my/playlists", {"name": "x"})["id"]
    assert other.sara.ok("GET", f"/api/social/playlists/{pid}/share")["backrooms"]["state"] == "in_app"
    assert other.sara.refused("POST", f"/api/social/playlists/{pid}/share", {"to": "backrooms", "friends": None})[0] == 409


# ---- jams across servers ---------------------------------------------------------------------
class Pair:
    """Alice hosts on her server, with Sara there too; Bob has a server of his own."""

    def __init__(self, home, rooms):
        self.rooms = rooms
        self.alice, self.bob = home("alice"), home("bob")
        jam = self.alice.owner.ok("POST", "/api/jams", {"queue": [A, B, C], "index": 0, "position_ms": 10000, "paused": False})
        self.hosts = f"/api/jams/{jam['id']}"
        self.code = jam["invite"]["code"]

    def open_out(self):
        url = self.alice.owner.ok("POST", f"{self.hosts}/invite", {"to": "backrooms"})["invite"]["url"]
        assert url.startswith("https://thebackrooms.app/listen/jam/")
        return "br-" + url.rsplit("/", 1)[1]

    def tend(self):
        """A second passes on both servers: Bob's word reaches Alice's server, and her answer reaches Bob's."""
        self.bob.tend()
        self.alice.tend()
        self.bob.tend()

    def joined(self):
        self.guests = f"/api/jams/{self.bob.owner.ok('POST', '/api/jams/join', {'code': self.open_out()})['id']}"
        self.tend()
        return self

    def seen_by_alice(self):
        return self.alice.owner.ok("GET", self.hosts)

    def seen_by_bob(self):
        return self.bob.owner.ok("GET", self.guests)

    def bob_does(self, type_, **body):
        self.bob.owner.ok("POST", f"{self.guests}/act", {"type": type_, **body})
        self.tend()


@pytest.fixture
def pair(home, rooms):
    return Pair(home, rooms)


def titles(state):
    return [q["track"]["title"] for q in state["queue"]]


def test_joining_a_jam_on_another_server(pair, clock):
    clock.tick(5)
    pair.joined()
    got = pair.seen_by_bob()
    assert (got["name"], got["source"], got["state"], got["role"]) == ("Alice's Jam", "backrooms", "live", "guest")
    assert (titles(got), got["index"], got["position_ms"], got["paused"]) == (["Song A", "Song B", "Song C"], 0, 15000, False)
    assert got["queue"][0]["track"]["cover"] == "https://i.ytimg.com/vi/aaaaaaaaaaa/hqdefault.jpg"
    assert [(p["name"], p["role"]) for p in got["people"]] == [("Alice", "host"), ("bob", "guest")]
    assert next(p for p in got["people"] if p["id"] == got["me"])["name"] == "bob"
    clock.tick(7)
    assert pair.seen_by_bob()["position_ms"] == 22000, "between two words from the host the clock runs on"
    assert [(p["name"], p["connected"]) for p in pair.seen_by_alice()["people"]] == [("Alice", True), ("bob", True)]
    assert pair.bob.owner.ok("GET", "/api/jams")["jam"]["id"] == got["id"]


def test_a_guest_far_away_adds_and_skips(pair):
    pair.joined()
    pair.bob_does("add", tracks=[{**D, "path": "/bobs/music"}])
    got = pair.seen_by_alice()
    assert titles(got) == ["Song A", "Song D", "Song B", "Song C"] and got["queue"][1]["added_by"]["name"] == "bob"
    assert pair.seen_by_bob()["queue"][1]["added_by"]["name"] == "bob"
    pair.bob_does("next", item=got["queue"][0]["id"])
    assert pair.seen_by_alice()["index"] == pair.seen_by_bob()["index"] == 1
    pair.alice.owner.ok("POST", f"{pair.hosts}/act", {"type": "guest_control", "on": False})
    pair.tend()
    assert pair.seen_by_bob()["can_control"] is False
    assert pair.bob.owner.refused("POST", f"{pair.guests}/act", {"type": "next"})[0] == 403


def test_what_a_jam_tells_the_backrooms(pair, rooms):
    pair.alice.sara.ok("POST", "/api/jams/join", {"code": pair.code})
    pair.joined()
    [jam] = rooms.jams.values()
    text = str(jam["state"])
    assert "sara" not in text and "/api/" not in text and "lh3.google" not in text, "display names only: no accounts, no addresses"
    assert "Sara" in text


def test_the_host_removes_a_far_guest_or_ends_the_jam(pair, rooms, clock):
    pair.joined()
    bob = next(p["id"] for p in pair.seen_by_alice()["people"] if p["name"] == "bob")
    pair.alice.owner.ok("POST", f"{pair.hosts}/act", {"type": "kick", "person": bob})
    pair.tend()
    got = pair.seen_by_bob()
    assert (got["state"], got["reason"]) == ("ended", "removed")
    assert pair.bob.owner.ok("GET", "/api/jams")["jam"] is None


def test_the_host_leaving_ends_it_everywhere_and_leaves_nothing_behind(pair, rooms, clock):
    pair.joined()
    pair.alice.owner.ok("POST", f"{pair.hosts}/leave")
    pair.tend()
    got = pair.seen_by_bob()
    assert (got["state"], got["reason"]) == ("ended", "host_left")
    clock.tick(61)
    pair.alice.tend()
    assert rooms.jams == {}


def test_a_far_guest_leaving(pair):
    pair.joined()
    assert pair.bob.owner.ok("POST", f"{pair.guests}/leave") == {"ended": False}
    pair.tend()
    assert [p["name"] for p in pair.seen_by_alice()["people"]] == ["Alice"]
    assert pair.bob.owner.refused("GET", pair.guests)[0] == 404


def test_a_far_guest_who_closed_the_jam_drops_out(pair, clock):
    """Their server reads the jam every second by itself: only an app that looks at the jam says that they are there."""
    pair.joined()

    def after(seconds, look):
        for _ in range(seconds // 10):
            clock.tick(10)
            look()
            pair.seen_by_alice()
            pair.tend()
        return {p["name"]: p["connected"] for p in pair.seen_by_alice()["people"]}

    def asks_for_invites():
        return pair.bob.owner.ok("GET", "/api/jams")
    assert after(400, pair.seen_by_bob) == {"Alice": True, "bob": True}
    assert after(120, asks_for_invites) == {"Alice": True, "bob": False}
    assert after(10, pair.seen_by_bob) == {"Alice": True, "bob": True}, "back in time: nothing is lost"
    assert after(400, asks_for_invites) == {"Alice": True}
    assert asks_for_invites()["jam"] is None


def test_the_music_goes_on_while_the_backrooms_is_away(pair, rooms, clock):
    pair.joined()
    rooms.down = True
    clock.tick(41)
    pair.tend()
    got = pair.seen_by_bob()
    assert (got["state"], got["host_away"], got["position_ms"]) == ("live", True, 51000)
    rooms.down = False
    pair.seen_by_alice()  # her own app never stopped looking
    pair.tend()
    assert pair.seen_by_bob()["host_away"] is False
    rooms.down = True
    clock.tick(301)
    pair.tend()
    assert (pair.seen_by_bob()["state"], pair.seen_by_bob()["reason"]) == ("ended", "host_lost")


def test_a_far_guest_survives_a_restart_of_their_own_server(pair, clock):
    pair.joined()
    from tapedeck.social import Social
    pair.bob.social = pair.bob.app_state().social = Social(now=clock, wire=pair.rooms.wire("bob"))
    pair.tend()
    assert titles(pair.seen_by_bob()) == ["Song A", "Song B", "Song C"]


def test_only_the_owner_host_opens_a_jam_to_the_backrooms(pair, rooms):
    assert pair.bob.owner.refused("POST", "/api/jams/join", {"code": "br-NOPE"}) == (404, "That jam is over, or the code is wrong")
    code = pair.open_out()
    assert pair.bob.sara.refused("POST", "/api/jams/join", {"code": code})[0] == 403
    pair.alice.owner.ok("POST", f"{pair.hosts}/leave")
    jam = pair.alice.sara.ok("POST", "/api/jams", {"queue": [A], "index": 0, "position_ms": 0, "paused": False})
    assert pair.alice.sara.refused("POST", f"/api/jams/{jam['id']}/invite", {"to": "backrooms"})[0] == 409
    rooms.old = True
    jam = pair.alice.owner.ok("POST", "/api/jams", {"queue": [A], "index": 0, "position_ms": 0, "paused": False})
    assert pair.alice.owner.refused("POST", f"/api/jams/{jam['id']}/invite", {"to": "backrooms"})[0] == 502


def test_a_backrooms_deploy_does_not_end_a_jam(pair, rooms):
    """Its jam mailbox is in memory: a deploy empties it, and the host's server opens the jam again under its code."""
    pair.joined()
    rooms.jams.clear()
    pair.tend()
    pair.bob_does("add", tracks=[D])
    assert titles(pair.seen_by_bob()) == ["Song A", "Song D", "Song B", "Song C"]
    assert pair.seen_by_bob()["state"] == "live"
    pair.bob_does("next")
    assert pair.seen_by_alice()["index"] == 1, "actions are counted from the start again"


# ---- found in review -------------------------------------------------------------------------
def test_nobodys_login_name_leaves_the_server(pair, rooms):
    from social_kit import Person

    from tapedeck.store import Store
    pair.alice.before()
    nameless = Person(pair.alice.client, Store().add_account("dana_login"), pair.alice.before)
    nameless.ok("POST", "/api/jams/join", {"code": pair.code})
    pair.joined()
    [jam] = rooms.jams.values()
    assert "dana_login" not in str(jam["state"])
    assert {p["name"] for p in jam["state"]["people"]} == {"Alice", "A guest", "bob"}


def test_a_restarted_server_says_wait_not_gone_and_its_revs_never_go_back(pair, clock):
    pair.joined()
    before = pair.seen_by_bob()["rev"]
    from tapedeck.social import Social
    clock.tick(5)
    pair.bob.app_state().social = pair.bob.social = Social(now=clock, wire=pair.rooms.wire("bob"))
    assert pair.bob.owner.refused("GET", pair.guests)[0] == 502, "a 404 would tell the app the jam is over"
    pair.bob.tend()
    assert pair.seen_by_bob()["rev"] > before


def test_joining_again_and_what_a_far_guest_may_not_do(pair):
    pair.joined()
    code = pair.seen_by_bob()["invite"]["code"]
    assert pair.bob.owner.ok("POST", "/api/jams/join", {"code": code})["id"] == pair.seen_by_bob()["id"]
    for body in ({"type": "guest_control", "on": False}, {"type": "kick", "person": "p1"}):
        assert pair.bob.owner.refused("POST", f"{pair.guests}/act", body)[0] == 403


def test_a_full_jam_says_so_across_servers(pair):
    from social_kit import Person

    from tapedeck.store import Store
    code = pair.open_out()
    pair.alice.before()
    for n in range(31):
        Person(pair.alice.client, Store().add_account(f"p{n}"), pair.alice.before).ok("POST", "/api/jams/join", {"code": pair.code})
    pair.alice.tend()
    assert pair.bob.owner.refused("POST", "/api/jams/join", {"code": code}) == (409, "This jam is full (32 people)")


def test_one_refused_list_does_not_hold_up_the_others(rooms, mix):
    alice, first = mix
    second = alice.owner.ok("POST", "/api/my/playlists", {"name": "Two"})["id"]
    for pid in (first, second):
        alice.owner.ok("POST", f"/api/social/playlists/{pid}/share", {"to": "backrooms", "friends": ["bob"]})
    rooms.friends_of["alice"].discard("bob")
    alice.owner.ok("POST", f"/api/playlists/{first}/items", {"track": C, "slot": 9})
    alice.owner.ok("DELETE", f"/api/social/playlists/{second}/share")
    alice.tend()
    alice.tend()
    assert rooms.shares == {}, "nobody is left to share the first with, and the second was stopped"


def test_stopping_during_an_upload_still_stops(rooms, mix):
    alice, pid = mix
    share = f"/api/social/playlists/{pid}/share"
    alice.owner.ok("POST", share, {"to": "backrooms", "friends": None})
    alice.owner.ok("POST", f"/api/playlists/{pid}/items", {"track": C, "slot": 9})
    wire, real = alice.social.sharing._wire, alice.social.sharing._wire.put_share

    def slow(*a):
        got = real(*a)
        alice.owner.ok("DELETE", f"/api/my/playlists/{pid}")  # while the list is on its way
        return got
    wire.put_share = slow
    alice.tend()
    wire.put_share = real
    alice.tend()
    assert rooms.shares == {}


@pytest.mark.parametrize("sent_before", [True, False])
def test_stop_sharing_during_an_upload_still_stops(rooms, mix, sent_before):
    alice, pid = mix
    share = f"/api/social/playlists/{pid}/share"
    if sent_before:
        alice.owner.ok("POST", share, {"to": "backrooms", "friends": None})
        alice.owner.ok("POST", f"/api/playlists/{pid}/items", {"track": C, "slot": 9})
    wire, real = alice.social.sharing._wire, alice.social.sharing._wire.put_share
    stopping = threading.Thread(target=lambda: alice.social.sharing.stop("owner", pid))

    def slow(*a):
        stopping.start()  # while the list is on its way
        stopping.join(0.3)
        return real(*a)
    wire.put_share = slow
    alice.owner.ok("POST", share, {"to": "backrooms", "friends": None})
    stopping.join(5)
    wire.put_share = real
    alice.tend()
    assert rooms.shares == {}
    assert alice.owner.ok("GET", share)["backrooms"]["url"] is None
    # sharing it again afterwards works as the first time
    alice.owner.ok("POST", share, {"to": "backrooms", "friends": None})
    alice.tend()
    assert len(rooms.shares) == 1


def test_pairing_again_keeps_the_shares_and_a_new_link_sends_them_again(rooms, mix):
    alice, pid = mix
    share = f"/api/social/playlists/{pid}/share"
    alice.owner.ok("POST", share, {"to": "backrooms", "friends": None})
    wire = alice.social.sharing._wire
    wire.username = None  # disconnected: the Backrooms deletes the app's copies
    rooms.shares.clear()
    alice.tend()
    wire.username, wire.marker = "alice", "another link"
    alice.tend()
    assert [s["title"] for s in rooms.shares.values()] == ["Road trip"]


def test_one_broken_friend_does_not_hide_the_rest(home, rooms):
    w = home("alice")
    rooms.befriend("alice", "carol")
    rooms.listens("bob", B["video_id"], "Song B", "Artist B")
    rooms.listens("carol", C["video_id"], "Song C", "Artist C")
    del rooms.playing["bob"]["positionMs"]
    assert [f["name"] for f in w.owner.ok("GET", "/api/social/friends")["friends"]] == ["carol"]


def test_a_jam_with_nobody_in_it_is_not_an_answer(pair, rooms):
    """An odd host server must not take the guest's own jam pages down with it."""
    pair.joined()
    [there] = rooms.jams.values()
    good = there["state"]
    there["state"] = {**good, "rev": good["rev"] + 1, "people": []}
    pair.bob.tend()
    assert pair.bob.owner.ok("GET", "/api/jams")["jam"]["name"] == "Alice's Jam"
    there["state"] = {**good, "rev": good["rev"] + 2, "paused": True}
    pair.bob.tend()
    assert pair.seen_by_bob()["paused"] is True, "and the next good answer is heard"


def test_a_song_hidden_just_before_opening_the_jam_does_not_leave(pair, rooms):
    pair.alice.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Artist A", "label": "Artist A"})
    pair.open_out()
    [there] = rooms.jams.values()
    assert "Song A" not in str(there["state"])


def test_a_place_outside_the_queue_from_a_host_is_not_an_answer(pair, rooms):
    """The Backrooms checks each value, not whether they fit together."""
    pair.joined()
    [there] = rooms.jams.values()
    good = there["state"]
    there["state"] = {**good, "rev": good["rev"] + 1, "index": 400}
    pair.bob.tend()
    assert pair.bob.owner.ok("GET", "/api/jams")["jam"]["name"] == "Alice's Jam"
    there["state"] = {**good, "rev": good["rev"] + 1, "paused": True}
    pair.bob.tend()
    assert pair.seen_by_bob()["paused"] is True


def test_an_odd_number_from_the_backrooms_does_not_silence_the_guests(pair):
    pair.joined()
    wire = pair.alice.social.jams._wire
    real = wire.sync_jam

    def odd(code, state, after):
        got = real(code, state, after)
        return {**got, "actions": [{"seq": "x", "username": "bob", "action": {"type": "pause"}}, *got["actions"]]}
    wire.sync_jam = odd
    pair.bob_does("pause")
    assert pair.seen_by_alice()["paused"] is True
