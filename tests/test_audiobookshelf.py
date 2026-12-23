"""Audiobooks from a person's own Audiobookshelf (audiobookshelf.py), through Tapedeck's HTTP and a small Audiobookshelf
that answers over real HTTP as the real one does (fake_audiobookshelf.py)."""
from concurrent.futures import ThreadPoolExecutor

import pytest
from fake_audiobookshelf import (
    ALICE,
    EPUB,
    FIRST,
    PW,
    SECOND,
    SHOW,
    WAR,
    FakeAudiobookshelf,
)
from starlette.testclient import TestClient

from tapedeck import audiobookshelf
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
NOTHING = {"books": [], "podcasts": [], "episodes": []}


def h(token, **more):
    return {"Authorization": f"Bearer {token}", **more}


@pytest.fixture
def shelf():
    fake = FakeAudiobookshelf()
    yield fake
    fake.close()


@pytest.fixture
def client(deck_env):
    for kept in (audiobookshelf._access, audiobookshelf._open, audiobookshelf._files, audiobookshelf._locks):
        kept.clear()
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        yield c


def person(client, name, role="person"):
    Store().add_account(name)
    Store().set_login(name, name, "a-long-enough-password")
    Store().set_role(name, role)
    return client.post("/api/login", json={"username": name, "password": "a-long-enough-password"}).json()["token"]


def connect(client, shelf, token=OWNER, who="sara", **more):
    body = {"username": who, "password": PW, **({"url": shelf.url} if token == OWNER else {}), **more}
    return client.put("/api/audiobookshelf", headers=h(token), json=body)


def books(client, token=OWNER):
    r = client.get("/api/books", headers=h(token))
    assert r.status_code == 200, r.text
    return r.json()


def place(client, book, token=OWNER, **body):
    return client.post(f"/api/books/{book}/place", headers=h(token), json=body)


# ---- the connection ------------------------------------------------------------------------------
def test_connecting_keeps_no_password_and_shows_no_token(client, shelf):
    assert client.get("/api/audiobookshelf", headers=h(OWNER)).json() == {
        "state": "off", "username": None, "ready": False, "can_choose": True, "url": None}
    assert books(client) == {"state": "off", **NOTHING}
    r = connect(client, shelf, url=shelf.url + "/")
    assert r.json() == {"state": "on", "username": "sara", "ready": True, "can_choose": True, "url": shelf.url}
    rows = str([tuple(row) for row in Store().db.execute("SELECT key, value FROM settings")])
    assert PW not in rows
    assert "refresh-1" in rows
    assert "access-1" not in rows
    assert "refresh-1" not in client.get("/api/export", headers=h(OWNER)).text


@pytest.mark.parametrize(("change", "body", "code", "words"), [
    ({}, {"password": "wrong"}, 400, "username or password is wrong"),
    ({"app": "jellyfin"}, {}, 400, "not Audiobookshelf"),
    ({"old": True}, {}, 400, "2.26 or newer"),
    ({"auth": ["openid"]}, {}, 400, "single sign-on"),
    ({"redirect": "https://books.example/"}, {}, 400, "passes visitors on"),
    ({}, {"url": "ftp://books"}, 400, "the Audiobookshelf address must look like"),
    ({}, {"url": "http://127.0.0.1:1"}, 502, "did not answer"),
    ({}, {"username": " "}, 400, "username and password"),
    ({}, {"password": None}, 400, "username and password"),
    ({}, {"api_key": "x"}, 400, "send url"),
])
def test_a_failed_connection_says_why_and_keeps_nothing(client, shelf, change, body, code, words):
    for k, v in change.items():
        setattr(shelf, k, v)
    r = connect(client, shelf, **body)
    assert r.status_code == code
    assert words in r.json()["error"]
    assert client.get("/api/audiobookshelf", headers=h(OWNER)).json()["ready"] is False


def test_only_the_owner_and_admins_choose_the_server_and_everyone_signs_in_as_themselves(client, shelf):
    sara, ali = person(client, "sara"), person(client, "ali", "admin")
    assert connect(client, shelf, sara).status_code == 409  # there is no server to sign in to yet
    assert connect(client, shelf, sara, url=shelf.url).status_code == 403
    assert connect(client, shelf, ali, "ali", url=shelf.url).json()["url"] == shelf.url
    assert connect(client, shelf, sara).json() == {"state": "on", "username": "sara", "ready": True, "can_choose": False, "url": None}
    assert place(client, ALICE, sara, at=70, listened=15).json() == {"ok": True}
    assert books(client, sara)["books"][0]["place"]["at"] == 70
    assert [b["place"] for b in books(client, ali)["books"]] == [None, None]  # nobody sees another's place
    assert client.get("/api/audiobookshelf", headers=h(OWNER)).json()["state"] == "off"


def test_agents_never_hear_of_books(client, shelf):
    connect(client, shelf)
    asked = [("GET", "/api/audiobookshelf"), ("PUT", "/api/audiobookshelf"), ("DELETE", "/api/audiobookshelf"), ("GET", "/api/books"),
             ("GET", f"/api/books/{ALICE}"), ("GET", f"/api/books/{ALICE}/cover"), ("GET", f"/api/books/{ALICE}/audio/0"),
             ("POST", f"/api/books/{ALICE}/place"), ("GET", f"/api/podcasts/{SHOW}")]
    routes = {(m, r.path) for r in client.app.app.app.routes
              if getattr(r, "path", "").startswith(("/api/books", "/api/podcasts", "/api/audiobookshelf")) for m in r.methods - {"HEAD"}}
    assert len(routes) == len(asked)  # a route added later must be asked here too
    for method, path in asked:
        assert client.request(method, path, headers=h(AGENT), json={}).status_code == 403, path


def test_disconnecting_ends_the_sign_in_on_both_sides(client, shelf):
    connect(client, shelf)
    assert client.delete("/api/audiobookshelf", headers=h(OWNER)).json()["state"] == "off"
    assert not shelf.refresh
    assert Store().audiobookshelf() is None
    assert books(client) == {"state": "off", **NOTHING}
    assert client.get(f"/api/books/{ALICE}", headers=h(OWNER)).status_code == 404


def test_disconnecting_works_while_audiobookshelf_is_off(client, shelf):
    connect(client, shelf)
    shelf.close()
    assert client.delete("/api/audiobookshelf", headers=h(OWNER)).json()["state"] == "off"


@pytest.mark.parametrize("remove", ["remove_account", "delete_account"])
def test_a_removed_person_leaves_no_sign_in_behind(client, shelf, remove):
    connect(client, shelf)
    assert connect(client, shelf, person(client, "sara")).status_code == 200
    assert getattr(Store(), remove)("sara")
    Store(account="sara").renew_audiobookshelf({"username": "sara", "refresh": "late"})  # a renewal that was on its way
    assert Store(account="sara").audiobookshelf() is None


# ---- tokens --------------------------------------------------------------------------------------
def test_a_token_that_ended_is_changed_once_however_many_ask(client, shelf):
    connect(client, shelf)
    shelf.end_tokens()
    with ThreadPoolExecutor(8) as pool:
        got = list(pool.map(lambda _: client.get(f"/api/books/{ALICE}/cover", headers=h(OWNER)).status_code, range(16)))
    assert got == [200] * 16
    assert shelf.seen.count(("POST", "/auth/refresh")) == 1
    assert Store().audiobookshelf()["refresh"] in shelf.refresh  # the new one is the one that is kept


def test_tapedeck_restarting_goes_on_with_the_kept_sign_in(client, shelf):
    connect(client, shelf)
    audiobookshelf._access.clear()
    assert books(client)["state"] == "on"


def test_a_sign_in_that_ended_asks_for_a_new_one_and_never_signs_out_of_tapedeck(client, shelf):
    connect(client, shelf)
    shelf.end_sign_ins()
    assert books(client) == {"state": "expired", **NOTHING}
    assert client.get("/api/audiobookshelf", headers=h(OWNER)).json()["state"] == "expired"
    r = client.get(f"/api/books/{ALICE}", headers=h(OWNER))
    assert (r.status_code, r.json()["error"]) == (409, "Sign in to Audiobookshelf again in Settings")  # never 401
    assert connect(client, shelf).json()["state"] == "on"
    assert books(client)["books"]


def test_a_server_that_is_off_is_not_a_sign_in_that_ended(client, shelf):
    connect(client, shelf)
    audiobookshelf._access.clear()
    shelf.close()
    r = client.get("/api/books", headers=h(OWNER))
    assert r.status_code == 502
    assert "did not answer" in r.json()["error"]
    assert client.get("/api/audiobookshelf", headers=h(OWNER)).json()["state"] == "on"


# ---- books ---------------------------------------------------------------------------------------
def test_the_list_has_books_with_sound_and_the_one_being_heard_first(client, shelf):
    connect(client, shelf)
    assert [b["title"] for b in books(client)["books"]] == ["Alice", "war of the Worlds"]  # no e-book, none that is missing
    place(client, WAR, at=12.5, listened=5)
    first = books(client)["books"][0]
    assert (first["title"], first["author"], first["duration"]) == ("war of the Worlds", "H. G. Wells", 40.0)
    assert (first["place"]["at"], first["place"]["finished"]) == (12.5, False)
    place(client, WAR, at=39, listened=5)  # Audiobookshelf calls it finished: it goes back to its place by title
    assert [(b["title"], bool(b["place"] and b["place"]["finished"])) for b in books(client)["books"]] == [
        ("Alice", False), ("war of the Worlds", True)]


def test_a_book_has_its_chapters_and_files_in_seconds_of_the_whole(client, shelf):
    connect(client, shelf)
    b = client.get(f"/api/books/{ALICE}", headers=h(OWNER)).json()
    assert b["chapters"] == [{"title": "Down", "start": 0, "end": 60.0}, {"title": "Pool", "start": 60.0, "end": 135.0}]
    assert b["files"] == [{"start": 0.0, "duration": 60.0}, {"start": 60.0, "duration": 75.0}]
    for wrong in ("nope", ALICE.upper().replace("0", "G"), ALICE[:-1] + "9"):
        assert client.get(f"/api/books/{wrong}", headers=h(OWNER)).status_code == 404


def test_audio_comes_in_the_part_that_was_asked_and_never_compressed(client, shelf):
    connect(client, shelf)
    url = f"/api/books/{ALICE}/audio/1"
    whole = client.get(url, headers=h(OWNER, **{"Accept-Encoding": "gzip"}))
    assert (whole.status_code, whole.content, whole.headers["content-type"]) == (200, b"B" * 2000, "audio/mpeg")
    assert "content-encoding" not in whole.headers
    assert whole.headers["content-length"] == "2000"
    part = client.get(url, headers=h(OWNER, Range="bytes=1990-"))
    assert (part.status_code, part.content, part.headers["content-range"]) == (206, b"B" * 10, "bytes 1990-1999/2000")
    past = client.get(url, headers=h(OWNER, Range="bytes=5000-"))
    assert (past.status_code, past.content, past.headers["content-range"]) == (416, b"", "bytes */2000")
    assert client.get(f"/api/books/{ALICE}/audio/2", headers=h(OWNER)).status_code == 404
    assert client.get(f"/api/books/{EPUB}/audio/0", headers=h(OWNER)).status_code == 404


def test_files_that_were_replaced_are_found_at_the_next_try(client, shelf):
    connect(client, shelf)
    url = f"/api/books/{WAR}/audio/0"
    assert client.get(url, headers=h(OWNER)).status_code == 200
    shelf.items[1]["media"]["tracks"][0]["ino"] = "99"
    assert [client.get(url, headers=h(OWNER)).status_code for _ in range(2)] == [404, 200]


def test_a_cover_is_a_picture_or_nothing(client, shelf):
    connect(client, shelf)
    url = books(client)["books"][0]["cover"]
    r = client.get(url + "&s=300", headers=h(OWNER))
    assert (r.headers["content-type"], r.headers["x-content-type-options"]) == ("image/jpeg", "nosniff")
    shelf.cover_type = "text/html"  # handed out from Tapedeck's own address, a page could act as the person
    assert client.get(url, headers=h(OWNER)).status_code == 502


# ---- podcasts ------------------------------------------------------------------------------------
def test_a_show_has_its_episodes_newest_first_and_its_words_without_the_feeds_html(client, shelf):
    connect(client, shelf)
    assert [(s["title"], s["author"]) for s in books(client)["podcasts"]] == [("Night Signals", "Ada Moreno")]  # none without an episode
    show = client.get(f"/api/podcasts/{SHOW}", headers=h(OWNER)).json()
    assert [(e["title"], e["published"], e["duration"], e["place"]) for e in show["episodes"]] == [
        ("Static", 20010 * 86400, 120.0, None), ("The first broadcast", 20000 * 86400, 90.0, None)]
    assert show["description"].startswith("Radio at night.\nWith Ada")
    assert "<" not in show["description"]
    assert client.get(f"/api/podcasts/{ALICE}", headers=h(OWNER)).status_code == 404  # a book is not a show


def test_an_episode_plays_and_keeps_its_place_as_a_book_does(client, shelf):
    connect(client, shelf)
    static, first = f"{SHOW}.{SECOND}", f"{SHOW}.{FIRST}"
    e = client.get(f"/api/books/{static}", headers=h(OWNER)).json()
    assert (e["id"], e["title"], e["author"], e["show"]) == (static, "Static", "Night Signals", {"id": SHOW, "title": "Night Signals"})
    assert (e["files"], e["description"]) == ([{"start": 0, "duration": 120.0}], "Hello & welcome")
    assert client.get(f"/api/books/{static}/audio/0", headers=h(OWNER)).content == b"S" * 1200
    assert client.get(f"/api/books/{static}/audio/1", headers=h(OWNER)).status_code == 404
    assert place(client, static, at=30, listened=15).json() == {"ok": True}
    assert client.get(f"/api/books/{static}", headers=h(OWNER)).json()["place"]["at"] == 30
    assert client.get(f"/api/books/{first}", headers=h(OWNER)).json()["place"] is None  # one episode's place is not another's
    assert [(x["id"], x["place"]["at"]) for x in books(client)["episodes"]] == [(static, 30)]
    place(client, static, at=119, listened=5)
    assert books(client)["episodes"] == []  # finished
    for wrong in (f"{SHOW}.{ALICE}", f"{SHOW}.", f"{SHOW}.{SECOND}.{SECOND}"):
        assert client.get(f"/api/books/{wrong}", headers=h(OWNER)).status_code == 404


# ---- the place in a book -------------------------------------------------------------------------
def test_the_place_goes_through_one_play_session_and_survives_a_restart_there(client, shelf):
    connect(client, shelf)
    for at in (15, 30):
        assert place(client, ALICE, at=at, listened=15).json() == {"ok": True}
    assert [s["device"] for s in shelf.sessions.values()] == ["Tapedeck"]
    shelf.restart()
    assert place(client, ALICE, at=45, listened=15).json() == {"ok": True}
    assert (shelf.places["sara"][ALICE, None]["currentTime"], shelf.listened["sara"]) == (45, 45)


@pytest.mark.parametrize("body", [{}, {"at": "5"}, {"at": -1}, {"at": True}, {"at": 5, "listened": "x"}])
def test_a_wrong_place_is_refused(client, shelf, body):
    connect(client, shelf)
    assert place(client, ALICE, **body).status_code == 400
    assert not shelf.places["sara"]


def test_a_book_stays_out_of_everything_about_music(client, shelf):
    connect(client, shelf)
    place(client, ALICE, at=30, listened=30)
    client.get(f"/api/books/{ALICE}/audio/0", headers=h(OWNER))
    assert client.get("/api/history", headers=h(OWNER)).json() == []
    assert "Alice" not in client.get("/api/export", headers=h(OWNER)).text
