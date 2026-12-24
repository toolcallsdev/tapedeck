"""Books and podcasts in the Backrooms: people choose there who sees each kind, and a title they did not choose to show
never leaves this server. The stand-in answers over HTTP as the Backrooms do (docs/api.md, "Audiobooks and podcasts")."""
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from types import SimpleNamespace

import pytest
from starlette.testclient import TestClient

from tapedeck import audiobookshelf, backrooms
from tapedeck.server import create_app
from tapedeck.social import Social
from tapedeck.store import Store

TOKEN = "br_app_00000000-0000-0000-0000-000000000000." + "a" * 43
H = {"Authorization": "Bearer owner-token-0123456789"}
PHONE, LAPTOP, MAC_APP = ({**H, "User-Agent": device} for device in ("iPhone", "Laptop", "Mac app"))
SONG = {"video_id": "dQw4w9WgXcQ", "title": "Never Gonna", "artist": "Rick", "album": "Whenever",
        "position_ms": 1000, "duration_ms": 200_000, "paused": False}
BOOK = {"media": "book", "title": "The Time Machine", "author": "H. G. Wells", "chapter": "Chapter 2",
        "position_ms": 60_000, "duration_ms": 9_000_000, "rate": 1, "paused": False}
LONG = {**BOOK, "duration_ms": 90_000_000}  # after hours of silence it is not simply over
EPISODE = {"media": "podcast", "title": "Lighthouses", "author": "Night Signals", "chapter": "Intro",
           "position_ms": 5000, "duration_ms": 1_800_000, "paused": False}
FIELDS = {"kind", "title", "subtitle", "detail", "positionMs", "durationMs", "paused"}


class Room:
    """The Backrooms' side of /api/integrations/activity. `takes`: the kinds that anyone may see."""

    def __init__(self):
        self.takes, self.old, self.away, self.broken = {"music"}, False, False, False
        self.live, self.asked, self.heard = None, [], []  # what is up; every request; every body that was sent

    def answer(self, method, body):
        self.asked.append(method)
        if body is not None:
            self.heard.append(body)
        if method == "DELETE":
            self.live = None
        elif self.old and (method == "GET" or "media" in body):
            return 405, None
        elif method == "PUT":
            if self.broken:
                return 500, None
            media = body.get("media", "music")
            if set(body) != FIELDS | ({"media"} if "media" in body else {"itemId"}) or media not in ("music", "book", "podcast"):
                return 400, None
            self.live = body if media in self.takes else None
        return 200, {"ok": True} if self.old or method == "DELETE" else {"ok": True, "accepts": sorted(self.takes)}

    @property
    def shows(self):
        return self.live and self.live["title"]

    @property
    def told(self):
        return json.dumps(self.heard)


@pytest.fixture
def room(monkeypatch):
    r = Room()

    class Handler(BaseHTTPRequestHandler):
        def do(self):
            size = int(self.headers.get("Content-Length") or 0)
            body = json.loads(self.rfile.read(size)) if size else None
            assert self.headers["Authorization"] == f"Bearer {TOKEN}"
            if r.away:
                r.asked.append(self.command)
                self.close_connection = True
                return
            if self.path != "/api/integrations/activity":
                status, out = 200, {"friends": []}
            else:
                status, out = r.answer(self.command, body)
            data = json.dumps(out).encode()
            self.send_response(status)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        do_GET = do_PUT = do_DELETE = do

        def log_message(self, *a):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    r.origin = f"http://127.0.0.1:{server.server_port}"
    monkeypatch.setenv("TAPEDECK_BACKROOMS_DEV", "1")
    yield r
    server.shutdown()
    server.server_close()


@pytest.fixture
def clock(monkeypatch):
    c = SimpleNamespace(at=1_800_000_000.0)
    monkeypatch.setattr(backrooms, "time", SimpleNamespace(time=lambda: c.at))
    return c


@pytest.fixture
def client(deck_env, room, clock, monkeypatch):
    monkeypatch.setattr(backrooms, "_private", lambda account, vid: False)
    monkeypatch.setattr(audiobookshelf, "keep_place", lambda *a: {"ok": True})
    for kept in (backrooms._seen, backrooms._accepts):
        kept.clear()
    app = create_app({"owner": "owner-token-0123456789", "agent": "agent-token-0123456789"}, prewarm=False, social=Social(now=lambda: clock.at))
    c = TestClient(app, client=("192.168.1.20", 50000))  # not started, so nothing looks after what plays but `later`
    assert c.put("/api/backrooms", headers=H, json={"base": room.origin, "token": TOKEN, "username": "alice", "paused": False}).status_code == 200
    room.asked.clear()
    yield c
    for kept in (backrooms._seen, backrooms._accepts):
        kept.clear()


def plays(c, song=None, book=None, device=PHONE, path="/api/backrooms/now", page=1):
    r = c.post(path, headers=device, json={"now": song, "page": page, **({"book": book} if book else {})})
    assert r.status_code == 200, r.text
    return r.json()["shared"]


def place(c, device=PHONE, page=1, book="x"):
    """What a player tells every 15 seconds, also while nothing about it is new to the Backrooms."""
    assert c.post(f"/api/books/{book}/place", headers=device, json={"at": 1, "page": page}).status_code == 200


def later(clock, seconds):
    """The server looks after what plays every 20 seconds."""
    for _ in range(int(seconds // 20)):
        clock.at += 20
        backrooms.tick()
    clock.at += seconds % 20


def test_a_book_someone_may_see_is_told_like_a_song(client, room):
    room.takes = {"music", "book", "podcast"}
    assert plays(client, book={**BOOK, "id": "b1-private-library", "narrator": "Someone"}) is True
    assert room.heard == [{"kind": "listening", "media": "book", "title": "The Time Machine", "subtitle": "H. G. Wells", "detail": "Chapter 2",
                           "positionMs": 60_000, "durationMs": 9_000_000, "paused": False}], "and nothing of the private library"
    assert plays(client, book=EPISODE) is True
    assert room.live == {"kind": "listening", "media": "podcast", "title": "Lighthouses", "subtitle": "Night Signals", "detail": None,
                         "positionMs": 5000, "durationMs": 1_800_000, "paused": False}
    assert plays(client, book={**BOOK, "author": None, "chapter": None}) is True
    assert (room.live["subtitle"], room.live["detail"]) == (None, None)
    assert room.asked == ["GET", "PUT", "PUT", "PUT"], "asked once: every answer after it says what they take"


@pytest.mark.parametrize("takes", [{"music"}, {"music", "podcast"}, set()], ids=["music", "podcasts too", "nothing"])
def test_a_title_nobody_may_see_never_leaves_the_server(client, room, clock, takes):
    plays(client, SONG)
    room.takes = takes
    clock.at += 60
    assert room.shows == "Never Gonna"
    assert plays(client, book=BOOK) is False
    assert room.live is None, "the song before it is over"
    plays(client, book={**BOOK, "paused": True})
    plays(client, book={**BOOK, "chapter": "Chapter 3", "position_ms": 900_000})
    later(clock, 300)
    assert "Time Machine" not in room.told and "Chapter" not in room.told
    plays(client)
    assert room.asked.count("DELETE") == 1, "nothing more to take down"


@pytest.mark.parametrize("trouble", ["old", "away"])
def test_backrooms_from_before_books_or_without_an_answer_get_nothing(client, room, clock, trouble):
    setattr(room, trouble, True)
    assert plays(client, book=BOOK) is False
    later(clock, 120)
    assert room.heard == [] and 3 <= len(room.asked) <= 5, "asked again now and then"
    setattr(room, trouble, False)
    room.takes = {"music", "book"}
    later(clock, 60)
    assert room.shows == "The Time Machine" and room.live["positionMs"] >= 200_000, "at the second it has come to"


def test_a_song_on_old_backrooms_goes_down_when_a_book_begins(client, room):
    room.old = True
    assert plays(client, SONG) is True and set(room.heard[0]) == FIELDS | {"itemId"}
    assert plays(client, book=BOOK) is False
    assert room.live is None and len(room.heard) == 1


def test_an_answer_older_than_a_minute_does_not_count(client, room, clock):
    room.takes = {"music", "book"}
    assert plays(client, SONG) is True
    room.takes = {"music"}
    clock.at += 61
    assert plays(client, book=BOOK) is False
    assert "Time Machine" not in room.told
    room.takes = {"music", "book"}
    clock.at += 61
    assert plays(client, book={**BOOK, "paused": True}) is True, "nor an old no"
    room.takes = {"music"}
    clock.at += 8 * 3600  # paused all night
    assert plays(client, book={**BOOK, "chapter": "Chapter 9"}) is False
    assert "Chapter 9" not in room.told and room.live is None


@pytest.mark.parametrize("kind", [BOOK, EPISODE], ids=["book", "podcast"])
def test_a_switch_counts_within_a_minute_while_it_plays(client, room, clock, kind):
    plays(client, book=kind)
    room.takes = {"music", kind["media"]}
    later(clock, 60)
    assert room.shows == kind["title"]
    room.takes = {"music"}
    sent = len(room.heard)
    later(clock, 60)
    assert room.live is None and len(room.heard) == sent
    for _ in range(3):
        later(clock, 300)
        place(client)
    assert len(room.heard) == sent
    room.takes = {"music", kind["media"]}
    later(clock, 60)
    assert room.shows == kind["title"], "and on again"


def test_a_switch_turned_off_since_the_last_answer(client, room, clock):
    """The one report that crosses it: they keep nothing of it, and the server takes that for a no at once."""
    room.takes = {"music", "book"}
    plays(client, book=BOOK)
    room.takes = {"music"}
    clock.at += 5
    assert plays(client, book={**BOOK, "chapter": "Chapter 3"}) is False
    assert room.live is None
    plays(client, book={**BOOK, "chapter": "Chapter 4"})
    assert "Chapter 4" not in room.told


def test_play_pause_jump_chapter_speed_and_end(client, room, clock):
    room.takes = {"music", "book"}
    plays(client, book=BOOK)
    clock.at += 10
    plays(client, book={**BOOK, "position_ms": 70_500})
    assert len(room.heard) == 1, "it plays on"
    plays(client, book={**BOOK, "position_ms": 70_500, "paused": True})
    assert room.live["paused"] is True
    plays(client, book={**BOOK, "position_ms": 500_000, "paused": True})
    assert room.live["positionMs"] == 500_000
    plays(client, book={**BOOK, "position_ms": 500_000, "chapter": "Chapter 3"})
    assert (room.live["detail"], room.live["paused"]) == ("Chapter 3", False)
    fast = {**BOOK, "chapter": "Chapter 3", "rate": 2}
    plays(client, book={**fast, "position_ms": 500_000})
    sent = len(room.heard)
    clock.at += 15
    plays(client, book={**fast, "position_ms": 530_000})
    assert len(room.heard) == sent, "at twice the speed that is where it should be"
    plays(client, SONG)
    assert room.live["itemId"] == SONG["video_id"], "a song takes its place"
    plays(client, book=BOOK)
    plays(client)
    assert room.live is None


def test_a_playing_book_is_kept_alive_and_a_paused_one_is_not(client, room, clock):
    room.takes = {"music", "book"}
    plays(client, book={**BOOK, "rate": 1.5})
    later(clock, 100)
    assert [b["positionMs"] for b in room.heard] == [60_000, 210_000]
    plays(client, book={**BOOK, "paused": True})
    sent = len(room.asked)
    later(clock, 400)
    assert len(room.asked) == sent


def test_a_book_ends_by_itself_like_a_song(client, room, clock):
    room.takes = {"music", "podcast"}
    plays(client, book={**EPISODE, "position_ms": 1_750_000})
    later(clock, 60)
    sent = len(room.asked)
    later(clock, 400)
    assert len(room.asked) == sent


def test_a_player_that_died_does_not_read_on_for_hours(client, room, clock):
    room.takes = {"music", "book"}
    plays(client, book=LONG)
    for _ in range(10):  # its page tells the place in the book, and nothing else
        later(clock, 300)
        place(client)
    sent = len(room.heard)
    assert sent > 20
    later(clock, 600)
    sent = len(room.heard)
    later(clock, 5 * 3600)
    assert len(room.heard) == sent, "not a word for ten minutes"
    place(client)
    later(clock, 40)
    assert len(room.heard) == sent, "where it is after those hours is not known"
    assert plays(client, book={**LONG, "position_ms": 90_000}) is True
    assert room.live["positionMs"] == 90_000, "until it says so"


@pytest.mark.parametrize("other", [{"device": MAC_APP, "page": None}, {"device": LAPTOP}, {"page": 2}, {"device": MAC_APP, "page": None, "book": "another"}],
                         ids=["the Mac app", "another browser", "another tab", "another book"])
def test_another_player_is_no_word_from_the_one_that_died(client, room, clock, other):
    room.takes = {"music", "book"}
    plays(client, book=LONG)
    for _ in range(40):
        later(clock, 15)
        backrooms.tick()
        place(client, **other)
    sent = len(room.heard)
    assert sent > 1, "it could be asleep"
    for _ in range(80):
        later(clock, 15)
        backrooms.tick()
        place(client, **other)
    assert len(room.heard) == sent
    later(clock, 5 * 3600)
    place(client, **other)
    later(clock, 200)
    assert len(room.heard) == sent


def test_the_player_that_goes_on_with_a_book_keeps_it_alive(client, room, clock):
    """At the same second, so there is nothing new to tell, and the first one is gone."""
    room.takes = {"music", "book"}
    plays(client, book=BOOK)
    clock.at += 10
    assert plays(client, book={**BOOK, "position_ms": 70_000}, device=LAPTOP) is True
    assert len(room.heard) == 1
    for _ in range(5):
        later(clock, 300)
        place(client, LAPTOP)
    sent = len(room.heard)
    later(clock, 200)
    assert len(room.heard) > sent


def test_pause_sharing_and_a_link_that_ends_cover_books(client, room, clock):
    room.takes = {"music", "book"}
    plays(client, book=BOOK)
    assert client.patch("/api/backrooms", headers=H, json={"paused": True}).json()["paused"] is True
    assert room.live is None
    sent = len(room.asked)
    assert plays(client, book={**BOOK, "chapter": "Chapter 3"}) is False
    later(clock, 200)
    assert len(room.asked) == sent, "they are not even asked"
    client.patch("/api/backrooms", headers=H, json={"paused": False})
    assert plays(client, book=BOOK) is True
    client.delete("/api/backrooms", headers=H)
    assert room.live is None
    room.takes = {"music"}
    plays(client, book=BOOK)
    later(clock, 60)
    assert room.live is None


def test_pausing_while_a_book_waits_for_its_switch(client, room, clock):
    plays(client, book=BOOK)
    client.patch("/api/backrooms", headers=H, json={"paused": True})
    room.takes = {"music", "book"}
    later(clock, 100)
    assert room.heard == []


def test_stopping_while_a_book_waits_for_its_switch(client, room, clock):
    plays(client, book=BOOK)
    plays(client)
    room.takes = {"music", "book"}
    later(clock, 100)
    assert room.heard == []


def test_a_report_that_failed_is_not_sent_again_and_again(client, room, clock):
    room.takes, room.broken = {"music", "book"}, True
    assert plays(client, book=BOOK) is False
    clock.at += 5
    plays(client, book={**BOOK, "position_ms": 600_000})
    assert room.asked == ["GET", "PUT"]
    room.broken = False
    later(clock, 60)
    assert room.shows == "The Time Machine"


def test_a_revoked_link_is_forgotten_when_it_is_asked(client, room, monkeypatch):
    monkeypatch.setattr(Room, "answer", lambda self, method, body: (401, None))
    assert plays(client, book=BOOK) is False
    assert client.get("/api/backrooms", headers=H).json()["connected"] is False


def test_friends_on_this_server_never_see_a_book(client, room, clock):
    room.takes = {"music", "book"}
    sara = {"Authorization": f"Bearer {Store().add_account('sara')}"}
    client.put("/api/social/settings", headers=H, json={"share_listening": True})

    def friends():
        return [f["track"]["title"] for f in client.get("/api/social/friends", headers=sara).json()["friends"]]
    plays(client, SONG)
    assert friends() == ["Never Gonna"]
    for path in ("/api/backrooms/now", "/api/social/now"):
        plays(client, book=BOOK, path=path)
        assert friends() == []
    assert plays(client, book=BOOK, path="/api/social/now") is False


@pytest.mark.parametrize("on_the_mac", [False, True])
def test_a_paused_song_on_another_device_does_not_replace_the_playing_book(client, room, clock, on_the_mac):
    room.takes = {"music", "book"}
    if on_the_mac:  # it tells the Backrooms by itself
        room.live = {"title": BOOK["title"]}
        plays(client, book=BOOK, device=MAC_APP, path="/api/social/now")
    else:
        plays(client, book=BOOK)
    for other in ({"song": {**SONG, "paused": True}}, {"book": {**EPISODE, "paused": True}}):
        assert plays(client, device=LAPTOP, **other) is False
        assert room.shows == "The Time Machine"
    plays(client, book={**BOOK, "paused": True}, device=MAC_APP if on_the_mac else PHONE, path="/api/social/now" if on_the_mac else "/api/backrooms/now")
    assert plays(client, {**SONG, "paused": True}, device=LAPTOP) is True, "nothing plays now"


def test_a_paused_book_on_another_device_does_not_replace_the_playing_song(client, room):
    room.takes = {"music", "book"}
    plays(client, SONG)
    assert plays(client, book={**BOOK, "paused": True}, device=LAPTOP) is False
    assert room.shows == "Never Gonna" and len(room.heard) == 1


def test_a_new_privacy_rule_for_music_leaves_the_book_up(client, room, monkeypatch):
    room.takes = {"music", "book"}
    plays(client, book=BOOK)
    monkeypatch.setattr(backrooms, "_private", lambda account, vid: True)
    backrooms.recheck("owner")
    assert room.shows == "The Time Machine"


@pytest.mark.parametrize("wrong", [{"media": "film"}, {"media": None}, {"title": " "}, {"title": 5}, {"position_ms": -1}, {"paused": "no"}, {"rate": 0}, {"rate": "2"}, {"rate": 1e9}])
def test_bad_books_are_400(client, room, wrong):
    for path in ("/api/backrooms/now", "/api/social/now"):
        assert client.post(path, headers=H, json={"now": None, "book": {**BOOK, **wrong}}).status_code == 400
        assert client.post(path, headers=H, json={"now": SONG, "book": BOOK}).status_code == 400
    assert room.asked == []


def test_labels_are_cleaned_and_cut_like_a_songs(client, room):
    room.takes = {"music", "book"}
    plays(client, book={**BOOK, "title": "A" + chr(0x202E) + "B" + chr(0) + "x" * 300, "chapter": " \n ", "position_ms": 99_999_999})
    assert room.live["title"].startswith("ABx") and len(room.live["title"]) == 180
    assert (room.live["detail"], room.live["positionMs"]) == (None, 9_000_000)
