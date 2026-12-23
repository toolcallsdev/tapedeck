"""The account's Backrooms link: the Mac app hands it to the server, and any device on the account shows."""
from types import SimpleNamespace

import pytest
from starlette.testclient import TestClient

from tapedeck import backrooms
from tapedeck.server import create_app

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
TOKEN = "br_app_00000000-0000-0000-0000-000000000000." + "a" * 43
LINK = {"base": "https://thebackrooms.app", "token": TOKEN, "username": "alice", "paused": False}
SONG = {"video_id": "dQw4w9WgXcQ", "title": "Never Gonna", "artist": "Rick", "album": "Whenever",
        "position_ms": 1000, "duration_ms": 200000, "paused": False}
H = {"Authorization": f"Bearer {OWNER}"}


@pytest.fixture
def wire(deck_env, monkeypatch):
    """Every request the server would send Backrooms, and a privacy rule hiding one song."""
    w = SimpleNamespace(calls=[], code=200)

    def send(link, method, body=None):
        w.calls.append((link["base"], link["token"], method, body))
        return w.code

    monkeypatch.setattr(backrooms, "_send", send)
    monkeypatch.setattr(backrooms, "_private", lambda account, vid: vid == "privateSong")
    backrooms._seen.clear()
    yield w
    backrooms._seen.clear()


@pytest.fixture
def client(wire):
    app = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)
    with TestClient(app, client=("192.168.1.20", 50000)) as c:
        yield c


def now(c, song):
    return c.post("/api/backrooms/now", headers=H, json={"now": song})


def test_link_is_owner_only_and_the_token_never_comes_back(client, wire):
    assert client.get("/api/backrooms", headers=H).json() == {"connected": False, "username": None, "paused": False, "can_pause": True}
    assert client.put("/api/backrooms", headers=H, json={**LINK, "base": "https://evil.example"}).status_code == 400
    assert client.put("/api/backrooms", headers=H, json={**LINK, "token": "br_app_short"}).status_code == 400
    assert client.put("/api/backrooms", headers=H, json={**LINK, "username": "Bad Name"}).status_code == 400
    assert client.put("/api/backrooms", headers=H, json=LINK).json() == {"connected": True, "username": "alice", "paused": False, "can_pause": True}
    got = client.get("/api/backrooms", headers=H)
    assert TOKEN not in got.text and "token" not in got.json()
    agent = {"Authorization": f"Bearer {AGENT}"}
    assert client.get("/api/backrooms", headers=agent).status_code == 403
    assert client.put("/api/backrooms", headers=agent, json=LINK).status_code == 403
    assert client.post("/api/backrooms/now", headers=agent, json={"now": SONG}).status_code == 403
    assert client.delete("/api/backrooms", headers=H).json()["connected"] is False
    assert wire.calls == []


def test_only_the_owner_account_may_hand_this_server_a_backrooms_link(client, wire):
    """The server's owner can read anything stored here, so a person signed in from their own Mac must not leave
    their Backrooms token with it."""
    from tapedeck.store import Store
    person = {"Authorization": f"Bearer {Store().add_account('sara')}"}
    refused = client.put("/api/backrooms", headers=person, json=LINK)
    assert refused.status_code == 403
    assert "owner" in refused.json()["error"]
    assert not backrooms.status("sara")["connected"]
    assert client.get("/api/backrooms", headers=person).json()["connected"] is False
    assert client.delete("/api/backrooms", headers=person).status_code == 200
    assert client.put("/api/backrooms", headers=H, json=LINK).status_code == 200
    assert wire.calls == []


def test_people_s_links_stored_before_the_owner_only_rule_are_removed_at_start(wire, caplog):
    """Owner decision on PR #48: the server's owner could read them. The owner's own link stays; starting again is
    harmless; the log line counts them and never shows a token."""
    from tapedeck.store import OWNER as OWNER_ACCOUNT
    from tapedeck.store import Store
    person = {"Authorization": f"Bearer {Store().add_account('sara')}"}
    Store().add_account("ipad")
    for account in ("sara", "ipad", OWNER_ACCOUNT):
        backrooms.adopt(account, LINK)
    app = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)
    with caplog.at_level("INFO", logger="tapedeck"), TestClient(app, client=("192.168.1.20", 50000)) as c:
        assert [backrooms.status(a)["connected"] for a in ("sara", "ipad", OWNER_ACCOUNT)] == [False, False, True]
        assert c.get("/api/backrooms", headers=person).json()["connected"] is False
        assert c.put("/api/backrooms", headers=person, json=LINK).status_code == 403
        assert c.delete("/api/backrooms", headers=person).status_code == 200
    lines = [r.getMessage() for r in caplog.records if "Backrooms link" in r.getMessage()]
    assert len(lines) == 1 and "Removed 2 " in lines[0] and TOKEN not in caplog.text
    caplog.clear()
    again = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)
    with caplog.at_level("INFO", logger="tapedeck"), TestClient(again, client=("192.168.1.20", 50000)):
        assert backrooms.status(OWNER_ACCOUNT)["connected"] is True
    assert "Backrooms link" not in caplog.text
    assert backrooms.drop_person_links() == 0
    assert wire.calls == []


def test_a_phone_song_reaches_backrooms_once_per_change(client, wire):
    assert now(client, SONG).json() == {"shared": False}  # no link yet: nothing to send
    assert wire.calls == []
    client.put("/api/backrooms", headers=H, json=LINK)
    assert now(client, SONG).json() == {"shared": True}
    assert wire.calls == [("https://thebackrooms.app", TOKEN, "PUT", {
        "kind": "listening", "itemId": "dQw4w9WgXcQ", "title": "Never Gonna", "subtitle": "Rick", "detail": "Whenever",
        "positionMs": 1000, "durationMs": 200000, "paused": False})]
    assert now(client, {**SONG, "position_ms": 1500}).json() == {"shared": True}  # same song playing on: no request
    assert len(wire.calls) == 1
    now(client, {**SONG, "position_ms": 90000})  # a seek
    now(client, {**SONG, "position_ms": 90000, "paused": True})
    assert [(m, b["positionMs"], b["paused"]) for _, _, m, b in wire.calls[1:]] == [("PUT", 90000, False), ("PUT", 90000, True)]
    now(client, None)  # stopped
    now(client, None)
    assert [m for _, _, m, _ in wire.calls[3:]] == ["DELETE"]


def test_private_songs_never_go_out_and_a_shown_one_is_taken_down(client, wire):
    client.put("/api/backrooms", headers=H, json=LINK)
    assert now(client, {**SONG, "video_id": "privateSong"}).json() == {"shared": False}
    assert wire.calls == []  # and nothing of ours was showing, so nothing to clear
    now(client, SONG)
    now(client, {**SONG, "video_id": "privateSong"})
    assert [m for _, _, m, _ in wire.calls] == ["PUT", "DELETE"]
    assert all("privateSong" not in str(b) for *_, b in wire.calls)


@pytest.mark.parametrize("paused", [False, True])
def test_hiding_the_song_that_is_shown_takes_it_down_at_once(client, wire, monkeypatch, paused):
    """No device reports a song that simply plays on, or stays paused."""
    monkeypatch.setattr(backrooms, "_private", lambda account, vid: vid in {r["key"] for r in backrooms.Store(account=account).rules()})
    client.put("/api/backrooms", headers=H, json=LINK)
    song = {**SONG, "paused": paused}
    assert now(client, song).json() == {"shared": True}

    def hide(vid):
        assert client.post("/api/private", headers=H, json={"kind": "song", "key": vid}).status_code == 201
        return [m for _, _, m, _ in wire.calls]

    assert hide("anotherSong") == ["PUT"]
    assert now(client, song).json() == {"shared": True}
    assert hide(SONG["video_id"]) == ["PUT", "DELETE"]
    assert now(client, song).json() == {"shared": False}
    assert len(wire.calls) == 2


def test_paused_sharing_sends_nothing_and_a_revoked_link_is_forgotten(client, wire):
    client.put("/api/backrooms", headers=H, json={**LINK, "paused": True})
    assert now(client, SONG).json() == {"shared": False}
    assert wire.calls == []
    client.put("/api/backrooms", headers=H, json=LINK)
    wire.code = 401  # the Mac app disconnected or paired again
    assert now(client, SONG).json() == {"shared": False}
    assert client.get("/api/backrooms", headers=H).json()["connected"] is False
    now(client, SONG)
    assert len(wire.calls) == 1  # no retry loop with a dead token


def test_bad_reports_are_400(client, wire):
    client.put("/api/backrooms", headers=H, json=LINK)
    assert now(client, {**SONG, "video_id": "../etc"}).status_code == 400
    assert now(client, {**SONG, "title": "  "}).status_code == 400
    assert now(client, {**SONG, "position_ms": -1}).status_code == 400
    assert now(client, {**SONG, "paused": "no"}).status_code == 400
    clean = now(client, {**SONG, "title": "A" + chr(0x202E) + "B" + chr(0) + "C" + "x" * 300, "position_ms": 999999999})
    assert clean.status_code == 200
    body = wire.calls[-1][3]
    assert body["title"].startswith("ABC") and len(body["title"]) == 180
    assert body["positionMs"] == 200000  # never past the end (Backrooms refuses that)


def test_keepalive_holds_a_playing_song_until_its_end(wire):
    backrooms.adopt("owner", LINK)
    backrooms.report("owner", SONG, clock=0)
    assert backrooms.tick(clock=50) == 0
    assert backrooms.tick(clock=101) == 1
    assert wire.calls[-1][2:] == ("PUT", {**wire.calls[0][3], "positionMs": 102000})
    assert backrooms.tick(clock=150) == 0  # 49 s since the last keepalive
    assert backrooms.tick(clock=202) == 0  # the song ended at 200 s: let Backrooms forget it
    backrooms.report("owner", {**SONG, "video_id": "M7lc1UVf-VE", "paused": True}, clock=300)
    assert backrooms.tick(clock=1000) == 0  # paused: Backrooms shows it until it expires, no keepalive
    assert len(wire.calls) == 3


def test_infinite_numbers_are_a_400_not_a_crash(client, wire):
    client.put("/api/backrooms", headers=H, json=LINK)
    raw = '{"now": {"video_id": "dQw4w9WgXcQ", "title": "t", "position_ms": Infinity, "paused": false}}'
    assert client.post("/api/backrooms/now", headers={**H, "Content-Type": "application/json"}, content=raw).status_code == 400


def test_pausing_sharing_on_the_mac_takes_down_the_phone_song(client, wire):
    client.put("/api/backrooms", headers=H, json=LINK)
    now(client, SONG)
    client.put("/api/backrooms", headers=H, json={**LINK, "paused": True})
    assert [m for _, _, m, _ in wire.calls] == ["PUT", "DELETE"]


def test_removing_an_account_drops_its_link(wire):
    from tapedeck.store import Store
    store = Store()
    store.add_account("ipad")
    backrooms.adopt("ipad", LINK)
    assert backrooms.status("ipad")["connected"]
    store.remove_account("ipad")
    assert not backrooms.status("ipad")["connected"]


def test_sharing_is_paused_and_resumed_without_handing_over_the_link_again(client, wire):
    """An app that doesn't hold the token (the web page, a second computer) can still pause."""
    def pause(on, headers=H):
        return client.patch("/api/backrooms", headers=headers, json={"paused": on})
    refused = pause(True)
    assert refused.status_code == 409 and refused.json()["error"], "nothing is linked yet"
    client.put("/api/backrooms", headers=H, json=LINK)
    now(client, SONG)
    got = pause(True)
    assert (got.status_code, got.json()) == (200, {"connected": True, "username": "alice", "paused": True, "can_pause": True})
    assert TOKEN not in got.text
    assert [c[2] for c in wire.calls] == ["PUT", "DELETE"], "the song this server put up comes down"
    assert now(client, SONG).json() == {"shared": False} and len(wire.calls) == 2
    assert client.get("/api/backrooms", headers=H).json()["paused"] is True
    assert pause(False).json()["paused"] is False
    assert now(client, SONG).json() == {"shared": True}, "the same link works again"
    assert wire.calls[-1][1] == TOKEN


def test_only_the_owner_pauses_and_only_with_true_or_false(client, wire):
    from tapedeck.store import Store
    client.put("/api/backrooms", headers=H, json=LINK)
    for token in (AGENT, Store().add_account("sara")):
        r = client.patch("/api/backrooms", headers={"Authorization": f"Bearer {token}"}, json={"paused": True})
        assert r.status_code == 403
    for bad in ({}, {"paused": "yes"}, {"paused": None}, {"paused": True, "token": TOKEN}):
        assert client.patch("/api/backrooms", headers=H, json=bad).status_code == 400
    assert client.get("/api/backrooms", headers=H).json()["paused"] is False
