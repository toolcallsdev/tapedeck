"""Encrypted listening history (owner request 2026-12-22: "encrypt your listening history from the agents as well"):
only the person's own password opens it. Everything goes through HTTP; the raw files on disk are read only to show
what someone with a copy of them could learn."""
import contextlib
import json
import os
import sqlite3
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import pytest
from export_fixtures import _zip
from starlette.testclient import TestClient

from tapedeck import crypto, sealed, service
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
PW = "correct-horse-battery"
A = {"video_id": "Secr3tVid0A", "title": "Midnight Confession", "artists": ["Hidden Artist", "Second Voice"],
     "artist_id": "UCsecretartist000000001", "album": "Private Album", "album_id": "MPREsecretalbumA",
     "cover": "https://lh3.googleusercontent.com/secret-cover-a", "duration": 210}
B = {"video_id": "Qu1etTrackB", "title": "Another Quiet Track", "artists": ["Quiet Person"],
     "artist_id": "UCsecretartist000000002", "album": "Private Album", "album_id": "MPREsecretalbumA", "duration": 180}
C = {"video_id": "L0udTrackCC", "title": "Whispered Thunder", "artists": ["Nobody Knows"], "duration": 240}
SECRETS = [A["video_id"], B["video_id"], C["video_id"], A["title"], B["title"], C["title"], "Hidden Artist", "Second Voice",
           "Quiet Person", "Nobody Knows", "Private Album", "UCsecretartist", "MPREsecretalbum", "secret-cover"]


def h(token):
    return {"Authorization": f"Bearer {token}"}


@pytest.fixture
def client(deck_env):
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        yield c


def person(name="sara", role="person", password=PW):
    s = Store()
    if name != "owner":
        s.add_account(name)
    s.set_login(name, name, password)
    if role != "person":
        s.set_role(name, role)


def sign_in(client, name="sara", password=PW):
    r = client.post("/api/login", json={"username": name, "password": password})
    assert r.status_code == 200, r.text
    return r.json()["token"]


def get(client, path, token, status=200):
    r = client.get(path, headers=h(token))
    assert r.status_code == status, f"{path}: {r.status_code} {r.text}"
    return r.json()


def play(client, token, track, event="play"):
    r = client.post("/api/events", headers=h(token), json={"track": track, "event": event})
    assert r.status_code == 200, r.text


def lock(client, token, on=True, password=PW, status=200):
    r = client.put("/api/privacy/encryption", headers=h(token), json={"on": on, "password": password})
    assert r.status_code == status, r.text
    return r.json()


def on_disk(tmp_path, secrets=SECRETS):
    """What can be found in the server's own files (the database, its WAL, caches): {file: [secrets in it]}."""
    service.default_runtime().wait_idle()
    found = {}
    for f in (tmp_path / "data").rglob("*"):
        if f.is_file():
            raw = f.read_bytes()
            hit = [s for s in secrets if s.encode() in raw or s.lower().encode() in raw.lower()]
            if hit:
                found[str(f.relative_to(tmp_path))] = hit
    return found


# A Spotify export: plays, and one liked song
ELSEWHERE = ["Export Only Song", "Export Only Singer", "Liked Long Ago", "Forgotten Band"]
EXPORT = _zip({
    "Spotify Account Data/YourLibrary.json": json.dumps({"tracks": [
        {"artist": "Forgotten Band", "album": "Attic", "track": "Liked Long Ago", "uri": "spotify:track:4abcdefghijklmnopqrstu"}],
        "artists": [], "albums": []}).encode(),
    "Spotify Account Data/StreamingHistory_music_0.json": json.dumps([
        {"endTime": f"2026-03-{d:02d} 12:00", "artistName": "Export Only Singer", "trackName": "Export Only Song",
         "msPlayed": 200_000} for d in range(1, 9)]).encode()})


def bring_over(client, token, data=EXPORT):
    r = client.post("/api/my/import", content=data, headers={**h(token), "Content-Type": "application/zip"})
    assert r.status_code == 201, r.text
    service.wait_imports(20)
    done = get(client, "/api/my/import", token)
    assert done["state"] == "done", done
    return done


def listen(client, token):
    """A little evening of listening, with an opinion about it."""
    for track in (A, B, C):
        play(client, token, track)
        play(client, token, track, "finish")
    play(client, token, A, "like")
    play(client, token, C, "dislike")


# ---- turning it on -------------------------------------------------------------------------------
def test_turning_it_on_hides_the_history_from_the_files_and_not_from_the_person(client, tmp_path):
    person()
    sara = sign_in(client)
    listen(client, sara)
    before = get(client, "/api/history", sara)
    assert get(client, "/api/whoami", sara)["history_encrypted"] is False
    assert on_disk(tmp_path), "the test finds a name that is there"

    assert lock(client, sara) == {"history_encrypted": True, "signed_out": 0}

    assert get(client, "/api/whoami", sara)["history_encrypted"] is True
    assert get(client, "/api/history", sara) == before
    assert on_disk(tmp_path) == {}


def what_they_see(client, token):
    """Everything a person's own listening shapes, with what differs between any two calls left out."""
    recap = get(client, "/api/recap?period=2026", token)
    week = get(client, "/api/recap?period=week", token)
    feed = get(client, "/api/feed", token)
    export = get(client, "/api/export", token)
    for d in (recap, week, export):
        d.pop("generated", None)
        d.pop("exported_at", None)
    return {"history": get(client, "/api/history", token), "likes": get(client, "/api/likes", token),
            "taste": [(a["name"], round(a["score"], 3)) for a in get(client, "/api/taste", token)], "outside": get(client, "/api/my/outside", token),
            "profile": {**get(client, "/api/profile", token), "devices": None}, "recap": recap, "week": week, "export": export,
            "import": get(client, "/api/my/import", token), "cold": feed["cold_start"],
            "own rows": [s for s in feed["shelves"] if s.get("source") == "history"],
            "genius": "genius-mix" in [s["id"] for s in feed["shelves"]],
            "marks": [(t["video_id"], t["liked"]) for t in get(client, "/api/search?q=x", token)]}


def test_everything_your_listening_shapes_stays_as_it_was(client, tmp_path):
    person()
    sara = sign_in(client)
    bring_over(client, sara)
    listen(client, sara)
    before = what_they_see(client, sara)
    assert before["outside"]["spotify"]["plays"] == 8 and before["profile"]["stats"]["plays_week"] == 3
    assert len(before["likes"]) == 2 and before["cold"] is False
    assert {s["id"] for s in before["own rows"]} == {"jump-back-in"}
    lock(client, sara)
    after = what_they_see(client, sara)
    for part, was in before.items():
        assert after[part] == was, part
    # and it goes on: what they play next counts, and Autoplay knows it
    play(client, sara, {**A, "video_id": "NextSongXYZ", "title": "Brand New Secret"})
    assert get(client, "/api/history?limit=1", sara)[0]["title"] == "Brand New Secret"
    assert get(client, "/api/recap?period=week", sara)["plays"] == before["week"]["plays"] + 1
    assert A["video_id"] not in [t["video_id"] for t in get(client, f"/api/autoplay/{B['video_id']}", sara)]
    assert on_disk(tmp_path, [*SECRETS, *ELSEWHERE, "NextSongXYZ", "Brand New Secret"]) == {}


# ---- who may turn it on, and what it asks --------------------------------------------------------
def test_it_asks_for_the_password_and_wrong_ones_count_for_the_sign_in_limit(client):
    person()
    sara = sign_in(client)
    play(client, sara, A)
    assert lock(client, sara, password="not-this-one", status=403) == {"error": "That password isn't right"}
    assert get(client, "/api/whoami", sara)["history_encrypted"] is False
    for _ in range(7):
        lock(client, sara, password="not-this-one", status=403)
    lock(client, sara, status=429)  # even the right one now
    assert client.post("/api/login", json={"username": "sara", "password": PW}).status_code == 429
    assert len(get(client, "/api/history", sara)) == 1


def test_a_right_password_gives_its_try_back(client):
    person()
    sara = sign_in(client)
    for on in (True, False) * 6:
        lock(client, sara, on=on)
    sign_in(client)


def test_what_is_sent_is_checked(client):
    person()
    sara = sign_in(client)
    for bad in ({}, {"on": True}, {"on": "yes", "password": PW}, {"on": True, "password": 5}, {"on": 1, "password": PW}):
        assert client.put("/api/privacy/encryption", headers=h(sara), json=bad).status_code == 400, bad


def test_a_fixed_token_cannot_switch_it(client):
    person("owner")
    old_style = Store().add_account("omar")
    Store().set_login("omar", "omar", PW)
    for token in (OWNER, AGENT, old_style):
        assert lock(client, token, status=409) == {"error": "Sign in with your username and password first"}
    assert client.put("/api/privacy/encryption", json={"on": True, "password": PW}).status_code == 401


def test_other_devices_are_signed_out_and_this_one_is_not(client):
    person()
    old_style = Store().add_account("omar")
    Store().set_login("omar", "omar", PW)
    phone, mac, web = (sign_in(client, "omar") for _ in range(3))
    code = client.post("/api/pair", headers=h(phone)).json()["code"]
    play(client, mac, A)
    assert lock(client, mac) == {"history_encrypted": True, "signed_out": 2}
    for gone in (phone, web, old_style):
        get(client, "/api/history", gone, status=401)
    assert client.post("/api/pair/claim", json={"code": code}).status_code == 401
    assert len(get(client, "/api/history", mac)) == 1
    assert lock(client, mac) == {"history_encrypted": True, "signed_out": 0}  # already on: nothing to do
    lock(client, mac, on=False)
    get(client, "/api/history", old_style, status=401)  # it was signed out for good, like the rest


# ---- turning it off ------------------------------------------------------------------------------
def test_turning_it_off_gives_everything_back(client):
    person()
    sara = sign_in(client)
    bring_over(client, sara)
    listen(client, sara)
    before = what_they_see(client, sara)
    lock(client, sara)
    play(client, sara, {**A, "video_id": "NextSongXYZ", "title": "Brand New Secret"})
    phone = sign_in(client)
    lock(client, sara, on=False, password="not-this-one", status=403)
    assert lock(client, sara, on=False) == {"history_encrypted": False, "signed_out": 0}
    client.delete(f"/api/history/{get(client, '/api/history?limit=1', sara)[0]['id']}", headers=h(sara))
    after = what_they_see(client, sara)
    for part, was in before.items():
        assert after[part] == was, part
    assert get(client, "/api/history", phone) == before["history"]
    db = sqlite3.connect(Store()._path)
    for table in ("account_keys", "session_keys", "pair_code_keys", "sealed_plays"):
        assert db.execute(f"SELECT COUNT(*) FROM {table}").fetchone() == (0,), table
    assert db.execute("SELECT COUNT(*) FROM events WHERE enc_payload IS NOT NULL").fetchone() == (0,)
    db.close()


def test_what_they_had_cleared_before_is_gone_from_the_file_too(client, tmp_path):
    """SQLite keeps deleted rows in the file until it needs the room."""
    person()
    sara = sign_in(client)
    for _ in range(30):
        play(client, sara, A)
    client.delete("/api/history", headers=h(sara))
    lock(client, sara)
    assert on_disk(tmp_path) == {}


# ---- when something goes wrong half way ----------------------------------------------------------
KILLED = """
import os, sys
import test_encrypted_history as t
from starlette.testclient import TestClient
from tapedeck import sealed
from tapedeck.server import create_app
name, token = sys.argv[1:]
setattr(sealed, name, lambda *a, **k: os._exit(9))   # the power goes at this step
with TestClient(create_app({"owner": t.OWNER, "agent": t.AGENT}, prewarm=False)) as c:
    t.lock(c, token)
"""


def lock_and_lose_power_at(step, token):
    here = Path(__file__).parent
    done = subprocess.run([sys.executable, "-c", KILLED, step, token], check=False, capture_output=True, text=True,
                          env={**os.environ, "PYTHONPATH": f"{here}{os.pathsep}{here.parent / 'src'}"})
    assert done.returncode == 9, done.stderr


def test_power_lost_before_the_end_changes_nothing(deck_env):
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as client:
        person()
        sara, phone = sign_in(client), sign_in(client)
        listen(client, sara)
        before = get(client, "/api/history", sara)
        lock_and_lose_power_at("give", sara)  # the last step inside the transaction
        assert get(client, "/api/whoami", sara)["history_encrypted"] is False
        assert get(client, "/api/history", sara) == get(client, "/api/history", phone) == before
        lock(client, sara)
        assert get(client, "/api/history", sara) == before


def test_power_lost_before_the_file_is_cleaned_only_delays_it(deck_env, tmp_path):
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as client:
        person()
        sara = sign_in(client)
        for _ in range(30):
            play(client, sara, A)
        client.delete("/api/history", headers=h(sara))  # deleted, and still in the file
        listen(client, sara)
        before = get(client, "/api/history", sara)
    lock_and_lose_power_at("clean", sara)
    assert on_disk(tmp_path)
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as client:  # the server starts again
        deadline = time.monotonic() + 20
        while on_disk(tmp_path) and time.monotonic() < deadline:
            time.sleep(0.1)
        assert on_disk(tmp_path) == {}
        assert get(client, "/api/whoami", sara)["history_encrypted"] is True
        assert get(client, "/api/history", sara) == before


def test_a_row_that_does_not_read_back_the_same_stops_it(client, monkeypatch):
    person()
    sara = sign_in(client)
    listen(client, sara)
    before, real = get(client, "/api/history", sara), crypto.encrypt_event
    with monkeypatch.context() as m:
        m.setattr(crypto, "encrypt_event", lambda dek, who, e: real(dek, who, {**e, "title": "something else"}))
        assert "nothing was changed" in lock(client, sara, status=409)["error"]
    assert get(client, "/api/whoami", sara)["history_encrypted"] is False
    assert get(client, "/api/history", sara) == before


def test_one_damaged_row_costs_one_row(client):
    person()
    sara = sign_in(client)
    listen(client, sara)
    lock(client, sara)
    db = sqlite3.connect(Store()._path)
    worst = db.execute("SELECT MIN(rowid) FROM events WHERE account='sara'").fetchone()[0]
    db.execute("UPDATE events SET enc_payload=zeroblob(60) WHERE rowid=?", (worst,))
    db.commit()
    db.close()
    sealed._opened.clear()  # as after a restart
    assert len(get(client, "/api/history", sara)) == 7
    assert "damaged" in lock(client, sara, on=False, status=409)["error"]  # turning it off would lose that row for good
    assert len(get(client, "/api/history", sara)) == 7
    assert client.delete("/api/history", headers=h(sara)).json() == {"removed": 6}
    assert [r["event"] for r in get(client, "/api/history", sara)] == ["dislike", "like"]
    lock(client, sara, on=False)
    assert [r["event"] for r in get(client, "/api/history", sara)] == ["dislike", "like"]


ODD = [{"album": {"name": "Private Album", "id": "MPREsecretalbumA"}}, {"cover": [A["cover"]]}, {"album_id": 2 ** 63}]


@pytest.mark.parametrize("encrypted", [True, False], ids=["encrypted", "plain"])
def test_a_play_with_something_no_column_holds_is_refused(client, encrypted):
    person()
    sara = sign_in(client)
    play(client, sara, A)
    if encrypted:
        lock(client, sara)
    for odd in ODD:
        r = client.post("/api/events", headers=h(sara), json={"track": {**B, **odd}, "event": "play"})
        assert r.status_code == 400 and "must be text" in r.json()["error"], (odd, r.text)
    assert [r["title"] for r in get(client, "/api/history", sara)] == [A["title"]]


@pytest.mark.parametrize("encrypted", [True, False], ids=["encrypted", "plain"])
def test_a_play_brought_over_with_an_impossible_length_is_left_out(client, encrypted):
    person()
    sara = sign_in(client)
    if encrypted:
        lock(client, sara)
    bring_over(client, sara, _zip({"Spotify Account Data/StreamingHistory_music_0.json": json.dumps([
        {"endTime": f"2026-03-0{d} 12:00", "artistName": "Export Only Singer", "trackName": "Export Only Song", "msPlayed": ms}
        for d, ms in enumerate((200_000, 10 ** 19, float("inf")), 1)]).encode()}))
    assert get(client, "/api/my/outside", sara)["spotify"]["plays"] == 1
    assert get(client, "/api/recap?period=2026-03", sara)["plays"] == 1


def test_a_play_an_earlier_version_sealed_as_it_came_costs_only_that_field(client):
    person()
    sara = sign_in(client)
    play(client, sara, A)
    lock(client, sara)
    s = Store(account="sara")
    with s._write_tx() as db:
        for ts, odd in enumerate(ODD, 1):
            sealed.put_event(db, sealed.unlock(db, "sara", PW), dict.fromkeys(sealed._EVENT) | {
                "ts": ts, "video_id": B["video_id"], "title": B["title"], "event": "play", "imported": 0, **odd})
        sealed.put_plays(db, sealed.unlock(db, "sara", PW), [("spotify", 1.0, "Export Only Song", "Export Only Singer", None, ms, None)
                                                             for ms in (10 ** 19, 200_000)])  # one without a length is no play
    for path in ("/api/likes", "/api/profile", "/api/feed", "/api/recap?period=week", "/api/export"):
        get(client, path, sara)
    heard = get(client, "/api/history", sara)
    assert [(r["title"], r["album"], r["album_id"], r["cover"]) for r in heard] == [
        (A["title"], A["album"], A["album_id"], A["cover"]), *[(B["title"], None, None, None)] * 3]
    assert get(client, "/api/my/outside", sara)["spotify"]["plays"] == 1
    lock(client, sara, on=False)
    assert get(client, "/api/history", sara) == heard
    assert client.delete("/api/history", headers=h(sara)).json() == {"removed": 4 + 1}


def test_a_damaged_import_costs_only_its_own_line(client):
    person()
    sara = sign_in(client)
    bring_over(client, sara)
    lock(client, sara)
    db = sqlite3.connect(Store()._path)
    db.execute("UPDATE import_items SET want=?, state='miss' WHERE what='like'", (sealed.SEALED + "AAAA" * 20,))
    db.commit()
    db.close()
    assert get(client, "/api/my/import", sara)["missed"] == ["?"]
    lock(client, sara, on=False)
    assert get(client, "/api/my/import", sara)["missed"] == ["?"]


# ---- clearing and resetting ----------------------------------------------------------------------
def test_clearing_and_resetting_work_as_they_did(client):
    answers = []
    for name, locked in (("sara", False), ("omar", True)):
        person(name)
        t = sign_in(client, name)
        bring_over(client, t)
        listen(client, t)
        if locked:
            lock(client, t)
        first = get(client, "/api/history?limit=1", t)[0]["id"]
        did = [client.delete(f"/api/history/{first}", headers=h(t)).json(), client.delete(f"/api/history/{first}", headers=h(t)).status_code,
               client.delete("/api/history", headers=h(t)).json(), get(client, "/api/my/outside", t), get(client, "/api/recap?period=2026", t)["plays"],
               [r["event"] for r in get(client, "/api/history", t)]]
        for track in (A, B):
            play(client, t, track)
        play(client, t, C, "like")
        play(client, t, C, "dislike")
        did += [client.post("/api/privacy/reset-taste", headers=h(t)).json(), get(client, "/api/history", t).__len__(),
                [x["title"] for x in get(client, "/api/likes", t)]]
        answers.append(did)
    assert answers[0] == answers[1]
    assert answers[0][2] == {"removed": 6 + 8}


# ---- who can't read it ---------------------------------------------------------------------------
LISTENING_ROUTES = ("/api/history", "/api/recap?period=week", "/api/likes", "/api/taste", "/api/profile", "/api/export",
                    "/api/my/outside", "/api/taste/suggest", "/api/dislikes", "/api/dislikes?limit=5")


def test_songs_they_dont_want_stay_away_and_come_back_as_before(client, tmp_path):
    person()
    token = sign_in(client)
    listen(client, token)
    token = lock(client, token) and token
    play(client, token, A, "dislike")
    assert [d["track"]["title"] for d in get(client, "/api/dislikes", token)] == [A["title"], C["title"]]
    again = {**A, "video_id": "An0therCopy", "title": A["title"].upper()}
    assert Store(account="sara", key=Store().signed_in(token)[1]).unwanted()(again), "another upload of it counts too"
    assert on_disk(tmp_path) == {}
    r = client.delete(f"/api/dislikes/{A['video_id']}", headers=h(token))
    assert (r.status_code, r.json()) == (200, {"removed": 1})
    assert [d["track"]["title"] for d in get(client, "/api/dislikes", token)] == [C["title"]] and A["title"] not in str(get(client, "/api/likes", token))
    assert client.delete(f"/api/dislikes/{A['video_id']}", headers=h(token)).status_code == 404


@pytest.mark.parametrize("token", [OWNER, AGENT], ids=["owner token", "agent token"])
def test_the_servers_own_tokens_read_nothing_of_an_encrypted_owner(client, token):
    person("owner")
    me = sign_in(client, "owner")
    listen(client, me)
    assert get(client, "/api/feed", token)["cold_start"] is False  # both could, until now
    mine = get(client, "/api/feed", me)
    assert get(client, "/api/whoami", token)["history_locked"] is False
    lock(client, me)
    # an app that has only this token can tell, and ask for the password
    assert [get(client, "/api/whoami", t)["history_locked"] for t in (token, me)] == [True, False]
    for path in LISTENING_ROUTES:
        r = client.get(path, headers=h(token))
        assert r.status_code == 403 and not any(s in r.text for s in SECRETS), f"{path}: {r.status_code} {r.text}"
    for method, path in (("POST", "/api/events"), ("DELETE", "/api/history"), ("DELETE", "/api/history/1"), ("POST", "/api/privacy/reset-taste")):
        assert client.request(method, path, headers=h(token), json={"track": A, "event": "play"}).status_code == 403, path
    up = client.post("/api/my/import", content=EXPORT, headers={**h(token), "Content-Type": "application/zip"})
    assert up.status_code == 403
    if token == OWNER:
        assert get(client, "/api/history", token, status=403)["error"] == (
            "This listening history is encrypted. Sign in with your username and password to open it")
    # what isn't listening still works, and says nothing about it
    feed = client.get("/api/feed", headers=h(token))
    assert feed.status_code == 200 and feed.json()["cold_start"] is True and not any(s in feed.text for s in SECRETS)
    assert not any(t["liked"] for t in get(client, "/api/search?q=x", token))
    assert get(client, f"/api/autoplay/{A['video_id']}", token)
    get(client, "/api/status", token)
    get(client, "/api/library", token)
    # and the owner's Home is not the one those tokens got
    again = get(client, "/api/feed", me)
    assert again["cold_start"] is False
    assert [s["id"] for s in again["shelves"] if s["source"] == "history"] == [s["id"] for s in mine["shelves"] if s["source"] == "history"]
    assert len(get(client, "/api/history", me)) == 8


def test_admins_see_that_it_is_encrypted_and_no_numbers_or_songs(client):
    person("sara")
    person("omar")
    sara, omar = sign_in(client), sign_in(client, "omar")
    listen(client, sara)
    play(client, omar, A)
    lock(client, sara)
    play(client, sara, B)
    people = {u["account"]: u for u in get(client, "/api/admin/users", OWNER)["users"]}
    numbers = ("plays", "minutes", "plays_week", "minutes_week")
    assert people["sara"]["history_encrypted"] is True and [people["sara"][k] for k in numbers] == [None] * 4
    assert people["omar"]["history_encrypted"] is False and people["omar"]["plays"] == 1
    assert get(client, "/api/admin/users/sara", OWNER) == people["sara"]
    now = {p["user"]["account"]: p for p in get(client, "/api/admin/now-playing", OWNER)["now_playing"]}
    assert (now["sara"]["private"], now["sara"]["track"]) == (True, None)
    assert now["omar"]["track"]["title"] == A["title"]
    activity = get(client, "/api/admin/activity", OWNER)["activity"]
    assert [e["user"]["account"] for e in activity if e["what"] == "play"] == ["omar"]
    for path in ("/api/admin/overview", "/api/admin/activity", "/api/admin/users", "/api/admin/now-playing", "/api/admin/jobs"):
        assert B["title"] not in client.get(path, headers=h(OWNER)).text, path
    assert get(client, "/api/admin/overview", OWNER)["counts"]["plays_day"] == 1  # Omar's


# ---- bringing a library over ---------------------------------------------------------------------
def test_an_import_into_an_encrypted_history(client, tmp_path):
    person()
    person("omar")
    sara, omar = sign_in(client), sign_in(client, "omar")
    lock(client, sara)
    told = bring_over(client, sara), bring_over(client, omar)
    for d in told:
        for k in ("id", "created", "updated"):
            d.pop(k)
    assert told[0] == told[1] and told[0]["history"] == {"plays": 8, "added": 8} and told[0]["likes"]["added"] == 1
    assert bring_over(client, sara)["history"] == {"plays": 8, "added": 0}  # the same file again adds nothing
    get(client, "/api/feed", sara)  # looks up what they played on Spotify
    assert get(client, "/api/recap?period=2026-03", sara)["plays"] == 8
    assert [t["title"] for t in get(client, "/api/likes", sara)] == ["Liked Long Ago"]
    assert client.delete("/api/admin/users/omar", headers=h(OWNER)).status_code == 200  # his copy is his
    db = sqlite3.connect(Store()._path)
    db.execute("DELETE FROM xmatch")
    db.commit()
    db.execute("VACUUM")
    db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    db.close()
    assert on_disk(tmp_path, ELSEWHERE) == {}


@pytest.mark.skipif(sys.platform == "win32", reason="Windows can't hide an open file")
def test_the_export_itself_is_not_readable_while_it_is_brought_over(client, tmp_path, monkeypatch):
    """An export is a zip of plain names and times, and reading a large one takes minutes."""
    from tapedeck import exports
    person()
    person("omar")
    sara, omar = sign_in(client), sign_in(client, "omar")
    lock(client, sara)
    seen, real = [], exports.read
    monkeypatch.setattr(exports, "read", lambda e: (seen.append(list((tmp_path / "data" / "import-upload").glob("*"))), real(e))[1])
    bring_over(client, omar)
    bring_over(client, sara)
    assert [len(files) for files in seen] == [1, 0]
    r = client.post("/api/my/import", content=b"not a zip", headers={**h(sara), "Content-Type": "application/zip"})
    assert r.status_code == 400 and "zip" in r.json()["error"]


def test_an_import_a_restart_cut_off_goes_on_when_they_are_back(deck_env, monkeypatch):
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as client:
        person()
        sara = sign_in(client)
        lock(client, sara)
        with monkeypatch.context() as m:
            m.setattr(service.bulk, "run", lambda *a, **k: "matching")  # the server stops before it matched anything
            r = client.post("/api/my/import", content=EXPORT, headers={**h(sara), "Content-Type": "application/zip"})
            assert r.status_code == 201 and r.json()["state"] == "matching"
            service.wait_imports(5)
        assert "import" in lock(client, sara, on=False, status=409)["error"]  # not while one is half way
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as client:
        service.wait_imports(5)
        assert Store(account="sara").import_summary()["state"] == "matching"  # nobody here can open their likes yet
        get(client, "/api/whoami", sara)
        service.wait_imports(20)
        assert get(client, "/api/my/import", sara)["state"] == "done"
        assert [t["title"] for t in get(client, "/api/likes", sara)] == ["Liked Long Ago"]


# ---- passwords -----------------------------------------------------------------------------------
NEW = "a-different-password"


def change_password(client, token, current=PW, password=NEW, status=200):
    r = client.post("/api/profile/password", headers=h(token), json={"current": current, "password": password})
    assert r.status_code == status, r.text
    return r.json()


@pytest.mark.parametrize("locked", [True, False], ids=["encrypted", "plain"])
def test_changing_your_own_password_loses_nothing(client, locked):
    person()
    sara, phone = sign_in(client), sign_in(client)
    listen(client, sara)
    if locked:
        lock(client, sara)
        phone = sign_in(client)
    before = get(client, "/api/history", sara)
    assert change_password(client, sara, current="not-this-one", status=403) == {"error": "That password isn't right"}
    change_password(client, sara, password="short", status=400)
    change_password(client, OWNER, status=409)  # a fixed token has no password
    assert change_password(client, sara) == {"ok": True, "signed_out": 1}
    get(client, "/api/history", phone, status=401)
    assert get(client, "/api/history", sara) == before
    assert client.post("/api/login", json={"username": "sara", "password": PW}).status_code == 401
    assert get(client, "/api/history", sign_in(client, password=NEW)) == before
    lock(client, sara, on=not locked, password=PW, status=403)
    lock(client, sara, on=False, password=NEW)
    assert get(client, "/api/history", sara) == before


def test_an_admins_new_password_needs_the_history_to_be_given_up(client):
    person()
    sara = sign_in(client)
    bring_over(client, sara)
    listen(client, sara)
    lock(client, sara)
    reset = "/api/admin/users/sara/password"
    for body in ({"password": NEW}, {"password": NEW, "forget_history": False}, {"password": NEW, "forget_history": "true"}):
        r = client.post(reset, headers=h(OWNER), json=body)
        assert r.status_code == 409 and r.json()["needs"] == "forget_history" and set(r.json()) == {"error", "needs"}
    assert len(get(client, "/api/history", sara)) == 8  # still signed in, nothing changed
    assert client.post(reset, headers=h(OWNER), json={"password": "short", "forget_history": True}).status_code == 400
    r = client.post(reset, headers=h(OWNER), json={"password": NEW, "forget_history": True})
    assert (r.status_code, r.json()) == (200, {"ok": True, "signed_out": 1})
    get(client, "/api/history", sara, status=401)
    assert client.post("/api/login", json={"username": "sara", "password": PW}).status_code == 401
    again = sign_in(client, password=NEW)
    assert get(client, "/api/whoami", again)["history_encrypted"] is True
    assert get(client, "/api/history", again) == [] and get(client, "/api/likes", again) == []
    assert get(client, "/api/my/outside", again)["spotify"]["plays"] == 0
    play(client, again, B)
    assert [r["title"] for r in get(client, "/api/history", again)] == [B["title"]]
    lock(client, again, on=False, password=NEW)
    assert [r["title"] for r in get(client, "/api/history", again)] == [B["title"]]


def test_an_admins_new_password_for_a_plain_account_is_as_before(client):
    person()
    sara = sign_in(client)
    play(client, sara, A)
    r = client.post("/api/admin/users/sara/password", headers=h(OWNER), json={"password": NEW, "forget_history": True})
    assert (r.status_code, r.json()) == (200, {"ok": True, "signed_out": 1})
    assert len(get(client, "/api/history", sign_in(client, password=NEW))) == 1  # there was nothing to give up


def test_deleting_the_account_leaves_nothing_of_it(client):
    person()
    sara = sign_in(client)
    bring_over(client, sara)
    listen(client, sara)
    lock(client, sara)
    client.post("/api/pair", headers=h(sara))
    assert client.delete("/api/admin/users/sara", headers=h(OWNER)).status_code == 200
    get(client, "/api/history", sara, status=401)
    db = sqlite3.connect(Store()._path)
    for table in ("events", "account_keys", "session_keys", "pair_code_keys", "sealed_plays", "import_items"):
        assert db.execute(f"SELECT COUNT(*) FROM {table}").fetchone() == (0,), table
    db.close()
    r = client.post("/api/admin/users", headers=h(OWNER), json={"username": "sara", "password": NEW})
    assert r.status_code == 201 and r.json()["history_encrypted"] is False
    assert get(client, "/api/history", sign_in(client, password=NEW)) == []


def test_a_password_set_without_the_key_says_what_happened(client):
    """An older Tapedeck on the same database can set a password and knows nothing of the key."""
    person()
    sara = sign_in(client)
    listen(client, sara)
    lock(client, sara)
    from tapedeck.store import hash_password
    db = sqlite3.connect(Store()._path)
    db.execute("UPDATE logins SET pw=? WHERE account='sara'", (hash_password(NEW),))
    db.commit()
    db.close()
    r = client.post("/api/login", json={"username": "sara", "password": NEW})
    assert r.status_code == 409 and "earlier password" in r.json()["error"]
    assert len(get(client, "/api/history", sara)) == 8


def test_an_old_password_opens_nothing_that_is_still_on_disk(client, tmp_path):
    """The key wrapped by the old password must go for good: whoever learns that password later could open it."""
    person()
    sara = sign_in(client)
    listen(client, sara)
    lock(client, sara)

    def wrapped():
        db = sqlite3.connect(Store()._path)
        try:
            return db.execute("SELECT wrapped_dek FROM account_keys").fetchone()[0]
        finally:
            db.close()

    def files():
        return b"".join(f.read_bytes() for f in (tmp_path / "data").glob("tapedeck.db*") if not f.name.endswith("-shm"))
    first = wrapped()
    assert first in files()
    change_password(client, sara)
    second = wrapped()
    assert first not in files() and second in files()
    client.post("/api/admin/users/sara/password", headers=h(OWNER), json={"password": PW, "forget_history": True})
    assert second not in files()
    third = wrapped()
    client.delete("/api/admin/users/sara", headers=h(OWNER))
    assert third not in files()


# ---- the other files, the log, and the people around ---------------------------------------------
def test_pictures_of_what_they_play_are_not_kept_on_disk(client, tmp_path, monkeypatch):
    from tapedeck import server

    class Picture:
        status_code, headers = 200, {"content-type": "image/jpeg"}

        def iter_content(self, n):
            return [b"\xff\xd8\xff picture"]

        def close(self):
            pass
    monkeypatch.setattr(server, "_fetch_cover", lambda u: Picture())
    server._covers.clear()
    person()
    person("omar")
    sara, omar = sign_in(client), sign_in(client, "omar")

    def look(token, name):
        r = client.get("/api/cover", headers=h(token), params={"u": f"https://lh3.googleusercontent.com/{name}"})
        assert r.status_code == 200 and r.content == b"\xff\xd8\xff picture"

    def kept():
        folder = tmp_path / "data" / "covers"
        return len(list(folder.iterdir())) if folder.exists() else 0
    look(sara, "one")
    assert kept() == 1
    lock(client, sara)
    assert kept() == 0  # some of them were hers
    look(sara, "two")
    assert kept() == 0
    look(omar, "three")
    assert kept() == 1
    listen(client, sara)
    play(client, sara, {**A, "cover": "https://lh3.googleusercontent.com/four"})
    get(client, "/api/feed", sara)  # warms the pictures of its rows
    service.default_runtime().wait_idle()
    time.sleep(0.5)
    assert kept() == 1


@pytest.mark.parametrize("what", ["a picture asked for", "a picture being written", "the pictures of their Home"])
def test_a_picture_on_its_way_while_it_is_turned_on_is_not_kept_on_disk(client, tmp_path, monkeypatch, what):
    from tapedeck import server
    asked, go = threading.Event(), threading.Event()

    class Picture:
        status_code, headers = 200, {"content-type": "image/jpeg"}

        def iter_content(self, n):
            asked.set()
            assert go.wait(20)
            return [b"\xff\xd8\xff picture"]

        def close(self):
            pass
    monkeypatch.setattr(server, "_fetch_cover", lambda u: Picture())
    server._covers.clear()
    person()
    sara = sign_in(client)
    urls = [f"https://lh3.googleusercontent.com/{n}" for n in range(9)]  # more than are fetched at the same time
    monkeypatch.setattr(service.Deck, "feed", lambda self, refresh=False: {"shelves": [{"items": [{"cover": u} for u in urls]}]})
    if what == "a picture being written":
        write = server._DEFAULT_COVERS.disk_write
        monkeypatch.setattr(server._DEFAULT_COVERS, "disk_write", lambda u, data: (lock(client, sara), write(u, data)))
        go.set()
    with ThreadPoolExecutor(1) as other:
        if what == "the pictures of their Home":
            asking = other.submit(get, client, "/api/feed", sara)
        else:
            asking = other.submit(client.get, "/api/cover", headers=h(sara), params={"u": urls[0]})
        assert asked.wait(10)
        if not go.is_set():
            lock(client, sara)
            go.set()
        asking.result(20)
    assert get(client, "/api/whoami", sara)["history_encrypted"]
    end = time.monotonic() + 10
    while server._DEFAULT_COVERS._warming and time.monotonic() < end:
        time.sleep(0.02)
    assert server._covers, "it is there for the next look, in memory"
    assert list((tmp_path / "data" / "covers").glob("*")) == []


def test_an_encrypted_owners_plays_teach_no_visitor(client, tmp_path):
    """The visitor's id is a file here, and its YouTube Music home follows from what was played."""
    person("owner")
    me = sign_in(client, "owner")
    visitor = tmp_path / "data" / "visitor_id"
    visitor.write_text("someone")
    play(client, me, A)
    service.default_runtime()._visitor_q.join()
    assert service._visitor.reported == [A["video_id"]]
    seen = service._visitor
    assert get(client, "/api/privacy/settings", me) == {"visitor_reporting": True, "has_visitor_id": True}
    lock(client, me)
    assert not visitor.exists()
    play(client, me, B)
    service.default_runtime()._visitor_q.join()
    assert seen.reported == [A["video_id"]]
    assert get(client, "/api/privacy/settings", me) == {"visitor_reporting": False, "has_visitor_id": False}
    r = client.put("/api/privacy/settings", headers=h(me), json={"visitor_reporting": True})
    assert r.status_code == 409 and "encrypted" in r.json()["error"]
    lock(client, me, on=False)
    assert get(client, "/api/privacy/settings", me)["visitor_reporting"] is True  # as they had set it


def test_what_other_services_are_asked_is_not_kept_on_disk(client, tmp_path, monkeypatch):
    from tapedeck.models import Track
    from tapedeck.outside import Sources

    class Service:
        name = "spotify"

        def similar(self, seed):
            return [Track(title=f"Like {seed.title}", artists=[f"Near {seed.artists[0]}"])]

    monkeypatch.setattr(service, "_outside", Sources(
        [Service()], db_get=lambda k, age: Store().get_outside_cache(k, age), db_set=lambda k, v: Store().set_outside_cache(k, v)))
    person()
    person("omar")
    sara, omar = sign_in(client), sign_in(client, "omar")
    lock(client, sara)
    listen(client, sara)
    get(client, "/api/feed", sara)
    assert any(t["title"].startswith("Like ") for t in get(client, f"/api/autoplay/{A['video_id']}", sara))
    service.default_runtime().wait_idle()

    def kept():
        db = sqlite3.connect(Store()._path)
        try:
            return db.execute("SELECT (SELECT COUNT(*) FROM outside_cache), (SELECT COUNT(*) FROM xmatch)").fetchone()
        finally:
            db.close()
    assert kept() == (0, 0)
    assert on_disk(tmp_path, [*SECRETS, "Near "]) == {}
    service._outside.clear_cache()  # what is still in memory is not asked again
    get(client, f"/api/autoplay/{A['video_id']}", omar)  # anyone else's is kept for everyone, as before
    assert min(kept()) >= 1


def test_friends_see_what_plays_now_and_never_what_played_last(client, tmp_path):
    person()
    person("omar")
    sara, omar = sign_in(client), sign_in(client, "omar")
    assert client.put("/api/social/settings", headers=h(sara), json={"share_listening": True}).status_code == 200
    play(client, sara, A)
    assert [f["track"]["title"] for f in get(client, "/api/social/friends", omar)["friends"]] == [A["title"]]
    lock(client, sara)
    assert get(client, "/api/social/friends", omar)["friends"] == []  # nothing plays, and the last song is hers alone
    now = {"now": {"video_id": B["video_id"], "title": B["title"], "artist": "Quiet Person", "position_ms": 0, "duration_ms": 180_000}}
    assert client.post("/api/social/now", headers=h(sara), json=now).status_code == 200
    friends = get(client, "/api/social/friends", omar)["friends"]
    assert [(f["playing"], f["track"]["title"]) for f in friends] == [(True, B["title"])]  # she still shares this, live
    assert on_disk(tmp_path) == {}


def test_a_jam_with_them_in_it_stays_off_the_disk(client, tmp_path):
    person()
    person("omar")
    sara, omar = sign_in(client), sign_in(client, "omar")
    r = client.post("/api/jams", headers=h(omar), json={"queue": [A, B, C], "index": 0, "position_ms": 0, "paused": False})
    assert r.status_code in (200, 201), r.text
    jam = r.json()
    assert on_disk(tmp_path)  # Omar's own jam is kept, as before
    joined = client.post("/api/jams/join", headers=h(sara), json={"code": jam["invite"]["code"]})
    assert joined.status_code == 200, joined.text
    lock(client, sara)
    assert on_disk(tmp_path) == {}
    client.post(f"/api/jams/{jam['id']}/act", headers=h(omar), json={"type": "next"})
    assert on_disk(tmp_path) == {}
    assert get(client, f"/api/jams/{jam['id']}", sara)["queue"][1]["track"]["title"] == B["title"]  # it goes on


def test_their_jam_stays_off_the_disk_when_their_account_is_deleted(client, tmp_path):
    person()
    person("omar")
    sara, omar = sign_in(client), sign_in(client, "omar")
    lock(client, sara)
    jam = client.post("/api/jams", headers=h(sara), json={"queue": [A, B, C], "index": 0, "position_ms": 0, "paused": False}).json()
    client.post("/api/jams/join", headers=h(omar), json={"code": jam["invite"]["code"]})
    assert client.delete("/api/admin/users/sara", headers=h(OWNER)).status_code == 200
    client.post(f"/api/jams/{jam['id']}/act", headers=h(omar), json={"type": "next"})
    get(client, f"/api/jams/{jam['id']}", omar)
    assert on_disk(tmp_path) == {}


def test_a_jam_stays_off_the_disk_when_its_host_turns_encryption_on_and_is_deleted_during_one_song(client, tmp_path):
    """Nothing in the jam changes in between, so it is not written either: it has to notice by itself."""
    person()
    person("omar")
    sara, omar = sign_in(client), sign_in(client, "omar")
    jam = client.post("/api/jams", headers=h(sara), json={"queue": [A, B, C], "index": 0, "position_ms": 0, "paused": False}).json()
    client.post("/api/jams/join", headers=h(omar), json={"code": jam["invite"]["code"]})
    lock(client, sara)
    assert client.delete("/api/admin/users/sara", headers=h(OWNER)).status_code == 200
    assert on_disk(tmp_path) == {}


def test_a_new_person_with_the_name_of_a_deleted_one_is_not_in_their_jam(client):
    """Nothing on the disk says that the name is still in a jam, so the new account gets the very same one."""
    person()
    sara = sign_in(client)
    lock(client, sara)
    client.post("/api/jams", headers=h(sara), json={"queue": [A, B, C], "index": 0, "position_ms": 0, "paused": False})
    assert client.delete("/api/admin/users/sara", headers=h(OWNER)).status_code == 200
    r = client.post("/api/admin/users", headers=h(OWNER), json={"username": "sara", "password": PW})
    assert r.json()["account"] == "sara"
    assert get(client, "/api/jams", sign_in(client))["jam"] is None


def test_a_new_person_does_not_get_the_jam_invitation_of_a_deleted_one(client):
    person()
    person("omar")
    omar = sign_in(client, "omar")
    lock(client, omar)
    jam = client.post("/api/jams", headers=h(omar), json={"queue": [A, B, C], "index": 0, "position_ms": 0, "paused": False}).json()
    client.post(f"/api/jams/{jam['id']}/invite", headers=h(omar), json={"people": ["sara"]})
    assert len(get(client, "/api/jams", sign_in(client))["invites"]) == 1
    assert client.delete("/api/admin/users/sara", headers=h(OWNER)).status_code == 200
    r = client.post("/api/admin/users", headers=h(OWNER), json={"username": "sara", "password": PW})
    assert r.json()["account"] == "sara"
    assert get(client, "/api/jams", sign_in(client))["invites"] == []


def test_the_log_names_no_song_once_someone_here_is_encrypted(client, deck_env, monkeypatch, tmp_path):
    """What a container or launchd keeps of the server's output is a file like any other."""
    import logging
    log = tmp_path / "server.log"
    handler = logging.FileHandler(log)
    handler.setFormatter(logging.Formatter("%(levelname)s %(name)s: %(message)s"))
    root = logging.getLogger()
    root.addHandler(handler)

    def fails(*a, **k):
        raise LookupError(f"nothing for {A['title']} by {a or k}")
    try:
        person()
        sara = sign_in(client)
        listen(client, sara)
        monkeypatch.setattr(deck_env, "song", fails)
        monkeypatch.setattr(deck_env, "match", fails)
        monkeypatch.setattr(deck_env, "radio", fails)
        monkeypatch.setattr(service, "resolve_stream", fails)
        no_title = {"video_id": A["video_id"]}

        def trouble():
            play(client, sara, no_title)
            get(client, "/api/feed?refresh=1", sara)
            service.default_runtime().wait_idle()
            client.get(f"/api/stream/{A['video_id']}", headers=h(sara))
            logging.getLogger("asyncio").error("Task exception was never retrieved: %s", A["title"])
            logging.getLogger("urllib3.connectionpool").warning(f"Retrying after /watch?v={A['video_id']}")
        trouble()
        handler.flush()
        assert A["video_id"] in log.read_text()  # as before: a plain server's log helps to find what broke
        lock(client, sara)
        at = len(log.read_text())
        trouble()
        handler.flush()
        said = log.read_text()[at:]
        assert "no catalog details for" in said and "LookupError" in said  # still worth reading
        assert [s for s in SECRETS if s in said] == []
    finally:
        root.removeHandler(handler)
        handler.close()


# ---- devices, and what stays in memory -----------------------------------------------------------
def test_a_phone_is_paired_with_the_history_open(client, monkeypatch):
    from tapedeck import server
    person()
    sara = sign_in(client)
    listen(client, sara)
    lock(client, sara)
    before = get(client, "/api/history", sara)
    code = client.post("/api/pair", headers=h(sara)).json()["code"]
    phone = client.post("/api/pair/claim", json={"code": code}).json()["token"]
    assert get(client, "/api/history", phone) == before
    assert client.post("/api/pair/claim", json={"code": code}).status_code == 401  # once
    late = client.post("/api/pair", headers=h(sara)).json()["code"]
    with monkeypatch.context() as m:
        m.setattr(server, "_now", lambda: time.time() + 301)
        assert client.post("/api/pair/claim", json={"code": late}).status_code == 401
    assert client.post("/api/logout", headers=h(phone)).json() == {"ended": True}
    get(client, "/api/history", phone, status=401)
    assert get(client, "/api/history", sara) == before


def test_a_used_or_expired_code_leaves_no_key_behind(client, tmp_path, monkeypatch):
    """A code is short enough to be guessed by someone with a copy of the files and a lot of time."""
    from tapedeck import server
    person()
    sara = sign_in(client)
    lock(client, sara)

    def wrapped():
        db = sqlite3.connect(Store()._path)
        try:
            return [r[0] for r in db.execute("SELECT wrapped_dek FROM pair_code_keys")]
        finally:
            db.close()

    def on_file(blob):
        return any(blob in f.read_bytes() for f in (tmp_path / "data").glob("tapedeck.db*") if not f.name.endswith("-shm"))
    code = client.post("/api/pair", headers=h(sara)).json()["code"]
    used = wrapped()[0]
    assert on_file(used)
    client.post("/api/pair/claim", json={"code": code})
    assert not on_file(used)
    monkeypatch.setattr(server, "PAIR_TTL", 0.2)
    client.post("/api/pair", headers=h(sara))
    late = wrapped()[0]
    deadline = time.monotonic() + 10
    while on_file(late) and time.monotonic() < deadline:
        time.sleep(0.05)
    assert not on_file(late) and wrapped() == []


def test_two_devices_at_once_miss_nothing(client):
    import threading
    person()
    sara = sign_in(client)
    lock(client, sara)
    phone = sign_in(client)
    broke = []

    def device(token, letter):
        try:
            for n in range(12):
                play(client, token, {"video_id": f"{letter}{n:010d}", "title": f"{letter} {n}", "artists": ["X"], "duration": 60})
                got = [r["title"] for r in get(client, "/api/history?limit=100", token)]
                assert f"{letter} {n}" in got
        except BaseException as e:  # noqa: BLE001 - shown by the test
            broke.append(e)
    both = [threading.Thread(target=device, args=a) for a in ((sara, "s"), (phone, "p"))]
    for t in both:
        t.start()
    for t in both:
        t.join(60)
    assert broke == []
    assert len({r["title"] for r in get(client, "/api/history?limit=100", sara)}) == 24
    db = sqlite3.connect(Store()._path)  # and what another process takes away is gone here too
    db.execute("DELETE FROM events WHERE rowid IN (SELECT rowid FROM events WHERE account='sara' LIMIT 4)")
    db.commit()
    db.close()
    assert len(get(client, "/api/history?limit=100", sara)) == 20


def test_many_requests_at_the_same_moment_each_get_the_whole_answer(client):
    import threading
    person()
    sara = sign_in(client)
    for _ in range(5):
        listen(client, sara)
    lock(client, sara)
    key = Store().signed_in(sara)[1]

    def read():
        s = Store(account="sara", key=key)
        return s.history(100), s.liked_tracks(), sorted(s.recently_played()), s.top_songs_since(0), s.profile_stats()["plays_week"]
    want, wrong = read(), []

    def reader():
        for _ in range(150):
            try:
                if read() != want:
                    wrong.append("another answer")
            except Exception as e:  # noqa: BLE001 - shown by the test
                wrong.append(repr(e))
    threads = [threading.Thread(target=reader) for _ in range(6)]
    for t in threads:
        t.start()
    for t in threads:
        t.join(60)
    assert wrong == []


def test_a_play_that_was_on_its_way_while_it_was_turned_on_is_never_written_plainly(client, tmp_path):
    person()
    sara, phone = sign_in(client), sign_in(client)
    late = service.Deck("owner", account="sara")  # the phone's request: let in, and not yet done
    lock(client, sara)
    with pytest.raises(PermissionError):
        late.event(A, "play")
    with pytest.raises(sqlite3.IntegrityError):  # not even past the checks
        late.store.db.execute("INSERT INTO events (ts, video_id, title, event, account) VALUES (1, 'x', 'Midnight Confession', 'play', 'sara')")
    late.store.db.rollback()
    get(client, "/api/history", phone, status=401)
    assert on_disk(tmp_path) == {}


@pytest.mark.parametrize("since", ["now", "0.6.0"])
def test_an_older_version_that_may_not_write_a_play_lets_go_of_the_database(client, since):
    """After going back to 0.5.2: it writes a play with these two calls and never rolls back, so the others would wait."""
    person()
    lock(client, sign_in(client))
    if since == "0.6.0":  # a database that version has opened, and then this one
        with Store()._write_tx() as db:
            for name, sql in db.execute("SELECT name, sql FROM sqlite_master WHERE name LIKE '%_stay_sealed'").fetchall():
                db.execute(f"DROP TRIGGER {name}")
                db.execute(sql.replace("ROLLBACK", "ABORT"))
            sealed.prepare(db)
    plain = ("INSERT INTO events (ts, video_id, title, event, account) VALUES (1, 'x', 'Midnight Confession', 'play', 'sara')",
             "INSERT INTO outside_plays (account, source, ts, title, artist, ms) VALUES ('sara', 'spotify', 1, 'x', 'y', 1)")
    with contextlib.closing(sqlite3.connect(Store()._path)) as old, contextlib.closing(sqlite3.connect(Store()._path, timeout=0)) as other:
        for sql in plain:
            with pytest.raises(sqlite3.IntegrityError, match="encrypted"):
                old.execute(sql)
                old.commit()
            other.execute("BEGIN IMMEDIATE")  # anyone else can write
            other.rollback()


def test_a_password_changed_while_it_was_being_turned_on_wins(client):
    """A key wrapped by a password that no longer signs in would be a lost history."""
    person()
    sara = sign_in(client)
    listen(client, sara)
    store = Store(account="sara")
    checked = store.login_stamp("sara")  # their password was right a moment ago
    store.reset_password("sara", NEW)
    with pytest.raises(PermissionError):
        sealed.turn_on(store, PW, checked, keep=sara)
    again = sign_in(client, password=NEW)
    assert get(client, "/api/whoami", again)["history_encrypted"] is False
    assert len(get(client, "/api/history", again)) == 8


def test_a_lookup_that_was_on_its_way_while_it_was_turned_on_is_not_kept(client, monkeypatch):
    from tapedeck.models import Track
    from tapedeck.outside import Sources
    person()
    sara = sign_in(client)
    listen(client, sara)

    class Slow:
        name = "spotify"

        def similar(self, seed):
            lock(client, sara)  # she turns it on while the service thinks
            return [Track(title="Found", artists=["Someone"])]
    monkeypatch.setattr(service, "_outside", Sources([Slow()], db_set=lambda k, v: Store().set_outside_cache(k, v)))
    late = service.Deck("owner", account="sara")
    assert late._outside().similar({"title": A["title"], "artists": A["artists"]})["spotify"]
    db = sqlite3.connect(Store()._path)
    assert db.execute("SELECT COUNT(*) FROM outside_cache").fetchone() == (0,)
    db.close()


@pytest.mark.parametrize("what", ["a song looked up", "an answer of another service", "the queue of their jam"])
def test_what_is_written_while_it_is_being_turned_on_does_not_stay_on_disk(client, monkeypatch, tmp_path, what):
    """Encrypting a long history takes seconds, and a write that comes meanwhile waits until it is done."""
    from tapedeck.outside import Sources
    from tapedeck.social import Social
    person()
    sara = sign_in(client)
    listen(client, sara)
    jams = Social().jams
    jam = jams.start("sara", {"queue": [A, B, C], "index": 0})
    monkeypatch.setattr(service, "_outside", Sources([], db_set=lambda k, v: Store().set_outside_cache(k, v)))
    write = {
        "a song looked up": lambda: Store(account="sara").xmatch_put("song:x", A),
        "an answer of another service": lambda: service.Deck("owner", account="sara")._outside()._db_set("x", {"spotify": [A]}),
        "the queue of their jam": lambda: jams.act("sara", jam["id"], {"type": "add", "tracks": [A]}),
    }[what]
    seal_all, writing = sealed._seal_all, []
    with ThreadPoolExecutor(1) as other:
        other.submit(Store).result()  # it has its connection

        def slow(db, key):
            seal_all(db, key)
            writing.append(other.submit(write))
            time.sleep(0.5)  # it gets as far as it can
        monkeypatch.setattr(sealed, "_seal_all", slow)
        lock(client, sara)
        writing[0].result(10)
    assert on_disk(tmp_path) == {}


def test_a_lookup_of_someone_with_an_encrypted_history_does_not_wait_for_the_database(client, monkeypatch):
    """It is only kept in memory, so someone else's long write is nothing to it."""
    from tapedeck.outside import Sources
    person()
    lock(client, sign_in(client))
    monkeypatch.setattr(service, "_outside", Sources([], db_set=lambda k, v: Store().set_outside_cache(k, v)))
    s = Store(account="sara")
    s.db.execute("PRAGMA busy_timeout=0")  # 30 s for real
    with contextlib.closing(sqlite3.connect(s._path, isolation_level=None)) as other:
        other.execute("BEGIN IMMEDIATE")
        s.xmatch_put("song:x", A)
        service.Deck("owner", account="sara")._outside()._db_set("x", {"spotify": [A]})
    s.db.execute("PRAGMA busy_timeout=30000")
    assert s.xmatch_get("song:x") == (True, A)


def test_a_request_with_a_key_from_before_a_reset_writes_nothing(client):
    person()
    sara = sign_in(client)
    lock(client, sara)
    late = service.Deck("owner", account="sara", key=Store().signed_in(sara)[1])
    late.event(A, "play")
    client.post("/api/admin/users/sara/password", headers=h(OWNER), json={"password": NEW, "forget_history": True})
    with pytest.raises(PermissionError):
        late.event(B, "play")
    assert get(client, "/api/history", sign_in(client, password=NEW)) == []


def test_a_request_from_before_it_was_turned_off_writes_plainly(client):
    person()
    sara = sign_in(client)
    lock(client, sara)
    late = service.Deck("owner", account="sara", key=Store().signed_in(sara)[1])
    lock(client, sara, on=False)
    late.event(A, "play")
    assert [r["title"] for r in get(client, "/api/history", sara)] == [A["title"]]


def test_the_opened_history_does_not_stay_in_memory(client, monkeypatch):
    monkeypatch.setattr(sealed, "IDLE", 0.3)
    monkeypatch.setattr(sealed, "_dropper", None)  # not an earlier test's
    person()
    sara = sign_in(client)
    listen(client, sara)
    lock(client, sara)
    assert len(get(client, "/api/history", sara)) == 8
    assert sealed._opened
    deadline = time.monotonic() + 5
    while sealed._opened and time.monotonic() < deadline:
        time.sleep(0.05)
    assert not sealed._opened
    assert len(get(client, "/api/history", sara)) == 8
    client.post("/api/logout", headers=h(sara))  # her last device: at once
    assert not sealed._opened


@pytest.mark.parametrize("how", ["last device signs out", "admin signs them out", "admin turns the account off"])
def test_a_feed_waiting_to_be_built_does_not_open_it_again(client, monkeypatch, how):
    monkeypatch.setattr(service, "SPARE_QUIET", 0.4)  # what was played just now is worked in after this
    person()
    person("owner")
    boss, sara = sign_in(client, "owner"), sign_in(client)
    listen(client, sara)
    lock(client, sara)
    get(client, "/api/feed", sara)
    assert service.default_runtime().wait_idle(20)  # the next feed is built now, which takes the opened history out for moments
    for _ in range(service.FEED_REBUILD_AFTER):
        play(client, sara, A)
    assert sealed._opened and service.default_runtime().feeds._spare_timers
    if how == "last device signs out":
        client.post("/api/logout", headers=h(sara))
    elif how == "admin signs them out":
        client.delete("/api/admin/users/sara/sessions", headers=h(boss))
    else:
        client.patch("/api/admin/users/sara", json={"disabled": True}, headers=h(boss))
    time.sleep(1)
    service.default_runtime().wait_idle()
    assert not [at for at in sealed._opened if at[0] == Store()._path]
    assert not any("sara" in k for k in service.default_runtime().feeds._feeds)


@pytest.mark.parametrize("why, at", [("old", "_renew"), ("old", "_build"), ("played since", "_build")],
                         ids=["old, about to be built", "old, half built", "played since, half built"])
def test_a_feed_under_way_at_the_last_sign_out_keeps_nothing(client, monkeypatch, why, at):
    person()
    sara = sign_in(client)
    listen(client, sara)
    lock(client, sara)
    get(client, "/api/feed", sara)
    feeds = service.default_runtime().feeds
    service.default_runtime().wait_idle()
    where = type(feeds) if at == "_renew" else service.Deck
    real, reached, go = getattr(where, at), threading.Event(), threading.Event()

    def slow(it, *args, **kw):
        if threading.current_thread() is not threading.main_thread():
            reached.set()
            go.wait(10)
        return real(it, *args, **kw)

    monkeypatch.setattr(where, at, slow)
    if why == "old":
        feeds._feeds["owner:sara"]["generated"] = 0
        get(client, "/api/feed", sara)
    else:
        for _ in range(service.FEED_REBUILD_AFTER):
            play(client, sara, A)
    assert reached.wait(5)
    client.post("/api/logout", headers=h(sara))
    go.set()
    service.default_runtime().wait_idle()
    deadline = time.monotonic() + 5
    while (feeds._refreshing or feeds.spare_lock("owner:sara").locked()) and time.monotonic() < deadline:
        time.sleep(0.02)
    assert not [w for w in sealed._opened if w[0] == Store()._path]
    assert "owner:sara" not in feeds._feeds and not feeds._spares.get("owner:sara")


def test_a_song_removed_while_the_history_is_being_opened_does_not_empty_it(client):
    person()
    sara = sign_in(client)
    listen(client, sara)
    lock(client, sara)
    store = Store(account="sara", key=Store().signed_in(sara)[1])
    other = sqlite3.connect(store._path)

    class Meanwhile:  # another device removes a song between two looks at the disk
        in_transaction = property(lambda self: store.db.in_transaction)

        def execute(self, sql, args=()):
            got = store.db.execute(sql, args)
            if "COUNT(*)" in sql and "FROM events" in sql:
                row = got.fetchone()
                with other:
                    other.execute("DELETE FROM events WHERE rowid=(SELECT MIN(rowid) FROM events WHERE account='sara')")
                return type("Row", (), {"fetchone": lambda self: row})()
            return got

    sealed.close(store)
    view = sealed.opened(store._path, Meanwhile(), store.key)
    assert view.execute("SELECT COUNT(*) FROM events").fetchone()[0] == 8
    assert not store.db.in_transaction
    assert len(get(client, "/api/history", sara)) == 7


def test_a_device_signed_out_while_it_turns_this_on_leaves_no_key(client):
    person()
    sara, other = sign_in(client), sign_in(client)
    listen(client, sara)
    store = Store(account="sara")
    stamp = store.login_stamp("sara")
    client.post("/api/logout", headers=h(sara))
    with pytest.raises(sealed.Refused):
        sealed.turn_on(store, PW, stamp, keep=sara)
    assert store.db.execute("SELECT COUNT(*) FROM session_keys").fetchone()[0] == 0
    assert len(get(client, "/api/history", other)) == 8, "and nothing else changed"


def test_a_key_shows_itself_nowhere():
    import pickle
    key = sealed.Key("sara", b"0123456789abcdef0123456789abcdef", "id")
    for text in (repr(key), str(key), f"{key}", repr([key]), repr({"key": key})):
        assert "0123456789" not in text
    with pytest.raises(TypeError):
        pickle.dumps(key)


# ---- on the server's own command line ------------------------------------------------------------
def command(monkeypatch, capsys, *args, typed=""):
    import io

    from tapedeck import cli
    for agent in ("CLAUDECODE", "AI_AGENT", "TAPEDECK_SCOPE"):
        monkeypatch.delenv(agent, raising=False)
    monkeypatch.setattr("sys.stdin", io.StringIO(typed))
    try:
        cli.main(["account", *args])
    except SystemExit as e:
        return str(e)
    return capsys.readouterr().out


def test_the_command_line_keeps_an_encrypted_history_or_asks(client, monkeypatch, capsys):
    person()
    sara = sign_in(client)
    listen(client, sara)
    lock(client, sara)
    assert "sara  (login: sara, encrypted history)" in command(monkeypatch, capsys, "list")
    said = command(monkeypatch, capsys, "password", "sara", "--password-stdin", typed=f"{NEW}\n")
    assert "--forget-history" in said and "second line" in said
    assert "right" in command(monkeypatch, capsys, "password", "sara", "--password-stdin", typed=f"{NEW}\nnot-this-one\n")
    assert len(get(client, "/api/history", sara)) == 8  # still signed in: nothing changed
    assert "signs in as" in command(monkeypatch, capsys, "password", "sara", "--password-stdin", typed=f"{NEW}\n{PW}\n")
    assert len(get(client, "/api/history", sign_in(client, password=NEW))) == 8
    # removing an account here keeps its history; the same password opens it again
    command(monkeypatch, capsys, "remove", "sara")
    assert "forget" in command(monkeypatch, capsys, "add", "sara", "--password-stdin", typed="another-password\n")
    command(monkeypatch, capsys, "add", "sara", "--password-stdin", typed=f"{NEW}\n")
    assert len(get(client, "/api/history", sign_in(client, password=NEW))) == 8
    command(monkeypatch, capsys, "password", "sara", "--password-stdin", "--forget-history", typed=f"{PW}\n")
    assert get(client, "/api/history", sign_in(client)) == []


def test_an_account_can_start_out_encrypted(client, monkeypatch, capsys, tmp_path):
    said = command(monkeypatch, capsys, "add", "sara", "--password-stdin", "--encrypt-history", typed=f"{PW}\n")
    assert "encrypted" in said
    sara = sign_in(client)
    assert get(client, "/api/whoami", sara)["history_encrypted"] is True
    listen(client, sara)
    assert on_disk(tmp_path) == {}
