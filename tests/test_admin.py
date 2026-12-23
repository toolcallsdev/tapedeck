"""The admin side (owner request 2026-12-21: "They have admin dashboards so you can manage the users. We have
nothing."): /api/admin/* for the owner and the people the owner makes admins. Everything here goes through HTTP."""
import hashlib
import io
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
from pathlib import Path

import pytest
from PIL import Image
from starlette.testclient import TestClient

from tapedeck import admin, service
from tapedeck.admin import device_name
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
T = {"video_id": "aaaaaaaaaaa", "title": "Song A", "artists": ["Artist A"], "artist_id": "UCa", "duration": 200}
U = {"video_id": "bbbbbbbbbbb", "title": "Song B", "artists": ["Artist B"], "duration": 180}
PW = "a-long-enough-password"


def h(t):
    return {"Authorization": f"Bearer {t}"}


@pytest.fixture
def client(deck_env):
    app = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)
    with TestClient(app) as c:
        yield c


def person(name, role="person"):
    """Someone with a login, made the way `tapedeck account add` does it."""
    s = Store()
    s.add_account(name)
    s.set_login(name, name, PW)
    if role != "person":
        s.set_role(name, role)


def sign_in(client, name, password=PW, ua=None):
    r = client.post("/api/login", json={"username": name, "password": password}, headers={"User-Agent": ua} if ua else {})
    assert r.status_code == 200, r.text
    return r.json()["token"]


def users(client, token=OWNER):
    r = client.get("/api/admin/users", headers=h(token))
    assert r.status_code == 200, r.text
    return {u["account"]: u for u in r.json()["users"]}


# ---- who may open it -----------------------------------------------------------------------------
def test_whoami_says_what_you_are(client):
    person("sara")
    person("ali", "admin")
    me = client.get("/api/whoami", headers=h(sign_in(client, "sara"))).json()
    assert (me["role"], me["display_name"], me["avatar"]) == ("person", "sara", None)
    assert client.get("/api/whoami", headers=h(sign_in(client, "ali"))).json()["role"] == "admin"
    assert client.get("/api/whoami", headers=h(OWNER)).json()["role"] == "owner"
    assert client.get("/api/whoami", headers=h(AGENT)).json()["role"] == "agent"


def test_every_admin_route_refuses_agents_and_people(client):
    """Walks the app's own route table, so a route added later is covered too."""
    person("sara")
    sara = sign_in(client, "sara")
    routes = [r for r in client.app.app.app.routes if getattr(r, "path", "").startswith("/api/admin/")]
    assert routes
    for route in routes:
        path = route.path.replace("{account}", "sara").replace("{id}", "x")
        for method in route.methods - {"HEAD"}:
            for token, want in ((AGENT, 403), (sara, 403), ("wrong", 401)):
                r = client.request(method, path, headers=h(token), json={})
                assert r.status_code == want, f"{method} {path}: {r.status_code}"
                assert set(r.json()) == {"error"}


# ---- the list ------------------------------------------------------------------------------------
def test_the_list_has_everyone_with_their_numbers(client):
    person("sara")
    person("ali", "admin")
    sara = sign_in(client, "sara")
    client.put("/api/profile", headers=h(sara), json={"display_name": "Sara K"})
    client.post("/api/my/playlists", headers=h(sara), json={"name": "Mine"})
    now = service.time.time()
    s = Store(account="sara")
    s.add_event(T, "play", ts=now - 1000)
    s.add_event(T, "finish", ts=now - 880)  # 2 minutes in
    s.add_event(U, "play", ts=now - 30 * 86400)
    s.add_event(U, "finish", ts=now - 30 * 86400 + 180)
    job = service.Deck("owner", account="sara").log
    n = job.new_job(label="x", actor="sara", status="done")
    job.add(n, "ccccccccccc", None, service.Path("/lib/A/B/C.m4a"))

    got = users(client)
    assert list(got) == ["owner", "ali", "sara"]  # by rank, then name
    u = got["sara"]
    assert u["username"] == "sara" and u["display_name"] == "Sara K" and u["role"] == "person"
    assert u["disabled"] is False and u["you"] is False and u["avatar"] is None
    assert u["sessions"] == 1 and u["playlists"] == 1 and u["downloads"] == 1
    assert (u["plays"], u["minutes"], u["plays_week"], u["minutes_week"]) == (2, 5, 1, 2)
    assert abs(u["last_seen"] - now) < 60 and abs(u["created"] - now) < 60
    assert got["owner"]["you"] is True and got["owner"]["role"] == "owner"
    # the week's numbers are the ones on their own Profile page
    stats = client.get("/api/profile", headers=h(sara)).json()["stats"]
    assert (stats["plays_week"], stats["minutes_week"]) == (u["plays_week"], u["minutes_week"])
    # nothing secret in the answer
    raw = client.get("/api/admin/users", headers=h(OWNER)).text
    assert sara not in raw and "scrypt" not in raw and "sha256" not in raw


def test_an_admin_sees_what_they_may_do_to_each_account(client):
    person("sara")
    person("ali", "admin")
    person("zed", "admin")
    ali = users(client, sign_in(client, "ali"))
    everything = {"edit", "password", "role", "disable", "delete", "sessions"}

    def allowed(u):
        return {k for k, v in u["can"].items() if v}
    assert allowed(ali["sara"]) == everything - {"role"}
    assert allowed(ali["ali"]) == {"edit", "sessions"}
    assert allowed(ali["zed"]) == allowed(ali["owner"]) == set()
    own = users(client)
    assert allowed(own["sara"]) == allowed(own["ali"]) == everything
    assert allowed(own["owner"]) == {"edit", "sessions"}


# ---- adding and changing people ------------------------------------------------------------------
def test_a_created_person_can_sign_in_at_once(client):
    r = client.post("/api/admin/users", headers=h(OWNER), json={"username": " Sara ", "password": PW, "display_name": "Sara  K"})
    assert r.status_code == 201, r.text
    u = r.json()
    assert (u["account"], u["username"], u["display_name"], u["role"]) == ("sara", "sara", "Sara K", "person")
    assert PW not in r.text and "token" not in r.text
    assert client.get("/api/whoami", headers=h(sign_in(client, "sara"))).json()["role"] == "person"


@pytest.mark.parametrize(("body", "status"), [
    ({"username": "sara", "password": PW}, 409),  # taken
    ({"username": "SARA", "password": PW}, 409),
    ({"username": "owner", "password": PW}, 400),
    ({"username": "agent", "password": PW}, 400),
    ({"username": "bad name!", "password": PW}, 400),
    ({"username": "bob", "password": "short"}, 400),
    ({"username": "bob"}, 400),
    ({"username": 7, "password": PW}, 400),
    ({"username": "bob", "password": PW, "display_name": "  "}, 400),
    ({"username": "bob", "password": PW, "role": "owner"}, 400),
    ({"username": "bob", "password": PW, "role": "king"}, 400),
])
def test_a_bad_new_person_leaves_nothing_behind(client, body, status):
    person("sara")
    before = users(client)
    r = client.post("/api/admin/users", headers=h(OWNER), json=body)
    assert r.status_code == status, r.text
    assert r.json()["error"]
    assert set(users(client)) == set(before)


def test_only_the_owner_makes_admins(client):
    person("sara")
    person("ali", "admin")
    ali = sign_in(client, "ali")
    r = client.post("/api/admin/users", headers=h(ali), json={"username": "bob", "password": PW, "role": "admin"})
    assert r.status_code == 403 and "bob" not in users(client)
    assert client.post("/api/admin/users", headers=h(ali), json={"username": "bob", "password": PW}).status_code == 201
    assert client.patch("/api/admin/users/sara", headers=h(ali), json={"role": "admin"}).status_code == 403
    r = client.patch("/api/admin/users/sara", headers=h(OWNER), json={"role": "admin"})
    assert r.status_code == 200 and r.json()["role"] == "admin"
    assert client.get("/api/admin/users", headers=h(sign_in(client, "sara"))).status_code == 200
    # and back: the same session loses the pages on its next request
    sara = sign_in(client, "sara")
    client.patch("/api/admin/users/sara", headers=h(OWNER), json={"role": "person"})
    assert client.get("/api/admin/users", headers=h(sara)).status_code == 403


def test_a_rename_changes_the_sign_in_name_and_keeps_everything_else(client):
    person("sara")
    sara = sign_in(client, "sara")
    client.post("/api/my/playlists", headers=h(sara), json={"name": "Mine"})
    r = client.patch("/api/admin/users/sara", headers=h(OWNER), json={"username": "Sally", "display_name": "Sally"})
    assert r.status_code == 200, r.text
    u = r.json()
    assert (u["account"], u["username"], u["display_name"], u["playlists"], u["sessions"]) == ("sara", "sally", "Sally", 1, 1)
    assert client.post("/api/login", json={"username": "sara", "password": PW}).status_code == 401
    sign_in(client, "sally")
    # the freed name can be given to someone new, who gets their own empty account
    new = client.post("/api/admin/users", headers=h(OWNER), json={"username": "sara", "password": PW}).json()
    assert new["username"] == "sara" and new["account"] != "sara" and new["playlists"] == 0


def test_a_patch_applies_whole_or_not_at_all(client):
    person("sara")
    person("bob")
    for bad in ({"display_name": "New", "username": "bob"}, {"display_name": "New", "role": "king"},
                {"display_name": "New", "disabled": "yes"}, {"display_name": "New", "colour": "red"}, {}):
        r = client.patch("/api/admin/users/sara", headers=h(OWNER), json=bad)
        assert r.status_code == (409 if bad.get("username") == "bob" else 400), r.text
        assert users(client)["sara"]["display_name"] == "sara"


def test_nobody_edits_an_equal_or_the_owner(client):
    person("ali", "admin")
    person("zed", "admin")
    ali = sign_in(client, "ali")
    for target in ("owner", "zed"):
        assert client.patch(f"/api/admin/users/{target}", headers=h(ali), json={"display_name": "Hacked"}).status_code == 403
    assert client.patch("/api/admin/users/ali", headers=h(ali), json={"display_name": "Ali B"}).status_code == 200
    assert client.patch("/api/admin/users/ali", headers=h(ali), json={"role": "person"}).status_code == 403
    assert client.patch("/api/admin/users/owner", headers=h(OWNER), json={"role": "person"}).status_code == 403
    assert client.patch("/api/admin/users/nobody", headers=h(OWNER), json={"display_name": "x"}).status_code == 404


# ---- ending access -------------------------------------------------------------------------------
def doors(client, name="sara"):
    """Every way in that `name` holds right now: a session, an old account token, a waiting pairing code."""
    s = Store()
    s.add_account(name)
    old = s.add_account(f"{name}-tmp")  # an old-style token, moved onto the account under test
    s.db.execute("UPDATE accounts SET token_sha256='x' WHERE name=?", (f"{name}-tmp",))
    s.db.execute("UPDATE accounts SET token_sha256=? WHERE name=?", (hashlib.sha256(old.encode()).hexdigest(), name))
    s.db.commit()
    s.remove_account(f"{name}-tmp")
    s.set_login(name, name, PW)
    session = sign_in(client, name)
    code = client.post("/api/pair", headers=h(session)).json()["code"]
    assert client.get("/api/whoami", headers=h(old)).json()["account"] == name
    return session, old, code


def shut(client, session, old, code):
    assert client.get("/api/whoami", headers=h(session)).status_code == 401
    assert client.get("/api/whoami", headers=h(old)).status_code == 401
    assert client.post("/api/pair/claim", json={"code": code}).status_code == 401


def test_turning_an_account_off_ends_all_access_and_on_brings_it_back(client):
    session, old, code = doors(client)
    client.post("/api/my/playlists", headers=h(session), json={"name": "Mine"})
    r = client.patch("/api/admin/users/sara", headers=h(OWNER), json={"disabled": True})
    assert r.status_code == 200 and r.json()["disabled"] is True and r.json()["sessions"] == 0
    shut(client, session, old, code)
    r = client.post("/api/login", json={"username": "sara", "password": PW})
    assert r.status_code == 403 and "turned off" in r.json()["error"]
    assert client.post("/api/login", json={"username": "sara", "password": "wrong-password"}).status_code == 401
    assert client.patch("/api/admin/users/sara", headers=h(OWNER), json={"disabled": False}).json()["disabled"] is False
    back = sign_in(client, "sara")
    assert [p["name"] for p in client.get("/api/my/playlists", headers=h(back)).json()] == ["Mine"]
    for gone in (session, old):
        assert client.get("/api/whoami", headers=h(gone)).status_code == 401  # the old device signs in again


def test_a_new_password_ends_all_access(client):
    session, old, code = doors(client)
    new = "another-long-password"
    r = client.post("/api/admin/users/sara/password", headers=h(OWNER), json={"password": new})
    assert (r.status_code, r.json()) == (200, {"ok": True, "signed_out": 1})
    shut(client, session, old, code)
    assert client.post("/api/login", json={"username": "sara", "password": PW}).status_code == 401
    sign_in(client, "sara", new)
    assert client.post("/api/admin/users/sara/password", headers=h(OWNER), json={"password": "x"}).status_code == 400
    assert client.post("/api/admin/users/sara/password", headers=h(OWNER), json={}).status_code == 400


def test_a_deleted_account_leaves_no_rows_and_keeps_the_music(client):
    session, old, code = doors(client)
    client.post("/api/events", headers=h(session), json={"track": T, "event": "play"})
    client.post("/api/events", headers=h(session), json={"track": T, "event": "like"})
    client.put("/api/profile", headers=h(session), json={"display_name": "Sara"})
    client.post("/api/my/playlists", headers=h(session), json={"name": "Mine"})
    client.post("/api/taste/seed", headers=h(session), json={"artists": [{"artist_id": "UC" + "a" * 22, "name": "A"}]})
    s = Store(account="sara")
    s.start_import("spotify", [("k", "List", [{"title": "x"}])], [{"title": "y"}], [])
    log = service.Deck("owner", account="sara").log
    job = log.new_job(label="An album", actor="sara", status="done")
    log.add(job, "ccccccccccc", None, service.Path("/lib/A/B/C.m4a"))

    r = client.delete("/api/admin/users/sara", headers=h(OWNER))
    assert (r.status_code, r.json()) == (200, {"ok": True})
    shut(client, session, old, code)
    assert client.get("/api/admin/users/sara", headers=h(OWNER)).status_code == 404
    db = Store().db
    left = {t for (t,) in db.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()
            for row in db.execute(f'SELECT * FROM "{t}"') if "sara" in [str(v) for v in tuple(row)] or "profile:sara" in tuple(row)}
    assert left == set()
    assert db.execute("SELECT COUNT(*) FROM import_items").fetchone()[0] == 0
    assert log.count() == 1 and log.job(job)["actor"] == "sara (deleted)"
    # the next Sara starts from nothing
    assert client.post("/api/admin/users", headers=h(OWNER), json={"username": "sara", "password": PW}).status_code == 201
    new = sign_in(client, "sara")
    assert client.get("/api/history", headers=h(new)).json() == [] and client.get("/api/jobs", headers=h(new)).json() == []


def test_an_import_still_running_writes_nothing_after_the_account_is_gone(client):
    person("sara")
    s = Store(account="sara")
    iid = s.start_import("spotify", [], [{"title": "y"}], [{"name": "Z"}])
    items = s.pending_items(iid, 10)
    client.delete("/api/admin/users/sara", headers=h(OWNER))
    s.settle_items(iid, [(items[0], {"video_id": "ddddddddddd", "title": "y", "artists": ["Q"]}), (items[1], {"name": "Z"})])
    s.finish_import(iid)
    assert s.liked() == set() and s.followed_artists() == []


def test_nobody_can_lock_out_the_owner_an_equal_or_themselves(client):
    person("ali", "admin")
    person("zed", "admin")
    ali = sign_in(client, "ali")
    before = users(client)
    for token, targets in ((ali, ("owner", "zed", "ali")), (OWNER, ("owner",))):
        for t in targets:
            assert client.patch(f"/api/admin/users/{t}", headers=h(token), json={"disabled": True}).status_code == 403
            assert client.post(f"/api/admin/users/{t}/password", headers=h(token), json={"password": PW}).status_code == 403
            assert client.delete(f"/api/admin/users/{t}", headers=h(token)).status_code == 403
    for t in ("owner", "zed"):
        assert client.get(f"/api/admin/users/{t}/sessions", headers=h(ali)).status_code == 403
        assert client.delete(f"/api/admin/users/{t}/sessions", headers=h(ali)).status_code == 403
    assert {n: (u["disabled"], u["sessions"]) for n, u in users(client).items()} == {
        n: (u["disabled"], u["sessions"]) for n, u in before.items()}


IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.0 Mobile/15E148 Safari/604.1"
CHROME = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36"


def test_one_device_can_be_signed_out_without_the_others(client):
    person("sara")
    phone, laptop = sign_in(client, "sara", ua=IPHONE), sign_in(client, "sara", ua=CHROME)
    mac = sign_in(client, "sara", ua="Tapedeck/0.6.0 (Mac)")
    r = client.get("/api/admin/users/sara/sessions", headers=h(OWNER))
    rows = r.json()["sessions"]
    assert {s["device"] for s in rows} == {"Safari on iPhone", "Chrome on Mac", "Tapedeck on Mac"}
    assert all(s["current"] is False and s["created"] and s["last_seen"] for s in rows)
    assert phone not in r.text and hashlib.sha256(phone.encode()).hexdigest()[:16] not in r.text
    sid = next(s["id"] for s in rows if s["device"] == "Safari on iPhone")
    assert client.delete(f"/api/admin/users/sara/sessions/{sid}", headers=h(OWNER)).json() == {"signed_out": 1}
    assert client.delete(f"/api/admin/users/sara/sessions/{sid}", headers=h(OWNER)).status_code == 404
    assert client.get("/api/whoami", headers=h(phone)).status_code == 401
    assert client.get("/api/whoami", headers=h(laptop)).status_code == 200
    assert client.delete("/api/admin/users/sara/sessions", headers=h(OWNER)).json() == {"signed_out": 2}
    assert client.get("/api/whoami", headers=h(mac)).status_code == 401


def test_the_iphone_app_is_listed_as_an_iphone(client):
    """It sets no User-Agent of its own: iOS sends this one, which names no system."""
    app = "Tapedeck/1 CFNetwork/3860.700.1 Darwin/25.6.0"
    person("sara")
    token, old = sign_in(client, "sara", ua=app), sign_in(client, "sara", ua=app)
    db = Store().db
    db.execute("UPDATE session_info SET device='Tapedeck' WHERE token_sha256=?", (hashlib.sha256(old.encode()).hexdigest(),))
    db.commit()  # a phone that signed in before its name was known
    for t in (token, old):
        Store().touch("sara", t, device_name(app))
    rows = client.get("/api/admin/users/sara/sessions", headers=h(OWNER)).json()["sessions"]
    assert [s["device"] for s in rows] == ["Tapedeck on iPhone"] * 2
    assert device_name("Tapedeck/0.6.0 (Mac)") == "Tapedeck on Mac"
    assert device_name("Music/1.0 CFNetwork/3860.700.1 Darwin/25.6.0") == "Music", "another app's word is taken as it is"


def test_signing_out_your_own_devices_keeps_this_one(client):
    person("ali", "admin")
    here, there = sign_in(client, "ali"), sign_in(client, "ali")
    rows = client.get("/api/admin/users/ali/sessions", headers=h(here)).json()["sessions"]
    assert sorted(s["current"] for s in rows) == [False, True]
    assert client.delete("/api/admin/users/ali/sessions", headers=h(here)).json() == {"signed_out": 1}
    assert client.get("/api/whoami", headers=h(here)).status_code == 200
    assert client.get("/api/whoami", headers=h(there)).status_code == 401


def test_a_session_from_before_this_version_still_works_and_is_listed(client):
    person("sara")
    tok = Store().new_session("sara")
    assert client.get("/api/admin/users/sara/sessions", headers=h(OWNER)).json()["sessions"][0]["device"] == "Unknown device"
    client.get("/api/whoami", headers={**h(tok), "User-Agent": IPHONE})  # its next request says what it is
    assert client.get("/api/admin/users/sara/sessions", headers=h(OWNER)).json()["sessions"][0]["device"] == "Safari on iPhone"


def test_a_removed_admin_does_not_pass_the_role_to_the_next_person_with_the_name(client):
    person("ali", "admin")
    Store().remove_account("ali")  # `tapedeck account remove`
    person("ali")
    assert client.get("/api/admin/users", headers=h(sign_in(client, "ali"))).status_code == 403


# ---- profile pictures ----------------------------------------------------------------------------
def picture(fmt="JPEG", size=(600, 400), colour=(200, 30, 30), mode="RGB", **save):
    out = io.BytesIO()
    Image.new(mode, size, colour).save(out, fmt, **save)
    return out.getvalue()


def shown(client, url, token=OWNER):
    r = client.get(url, headers=h(token))
    assert r.status_code == 200, r.text
    assert r.headers["content-type"] == "image/jpeg"
    return r, Image.open(io.BytesIO(r.content))


def near(a, b, tol=12):
    return all(abs(x - y) <= tol for x, y in zip(a, b, strict=True))


@pytest.mark.parametrize("fmt", ["JPEG", "PNG", "WEBP"])
def test_a_picture_is_shown_everywhere_the_person_is(client, fmt):
    person("sara")
    sara = sign_in(client, "sara")
    r = client.put("/api/profile/avatar", headers=h(sara), content=picture(fmt))
    assert r.status_code == 200, r.text
    url = r.json()["avatar"]
    assert url.startswith("/api/avatars/sara?v=")
    assert client.get("/api/whoami", headers=h(sara)).json()["avatar"] == url
    assert client.get("/api/profile", headers=h(sara)).json()["avatar"] == url
    assert users(client)["sara"]["avatar"] == url and users(client)["owner"]["avatar"] is None
    got, im = shown(client, url)  # another signed-in person can see it
    assert im.size == (512, 512) and near(im.convert("RGB").getpixel((256, 256)), (200, 30, 30))
    assert client.get(url, headers={**h(OWNER), "If-None-Match": got.headers["etag"]}).status_code == 304
    assert client.get(f"{url}&t={sara}").status_code == 200  # an <img> can't send headers
    # a new picture has a new address, and taking it away takes it away
    again = client.put("/api/profile/avatar", headers=h(sara), content=picture(colour=(0, 0, 200))).json()["avatar"]
    assert again != url
    assert client.delete("/api/profile/avatar", headers=h(sara)).json() == {"avatar": None}
    assert client.get(url, headers=h(sara)).status_code == 404
    assert client.get("/api/whoami", headers=h(sara)).json()["avatar"] is None


def test_a_phone_photo_comes_out_upright_and_without_its_location(client):
    im = Image.new("RGB", (800, 400), (0, 0, 255))
    im.paste((255, 0, 0), (0, 0, 400, 400))  # left half red
    exif = Image.Exif()
    exif[0x0112] = 6  # the camera was held upright: turn 90 degrees clockwise to show it
    exif.get_ifd(0x8825)[1] = "N"  # GPS
    exif[0x010F] = "SecretCamera"
    out = io.BytesIO()
    im.save(out, "JPEG", exif=exif, quality=95)
    assert b"SecretCamera" in out.getvalue()
    url = client.put("/api/profile/avatar", headers=h(OWNER), content=out.getvalue()).json()["avatar"]
    got, im = shown(client, url)
    assert near(im.getpixel((256, 60)), (255, 0, 0)) and near(im.getpixel((256, 450)), (0, 0, 255))  # red on top now
    assert b"SecretCamera" not in got.content and b"Exif" not in got.content and not im.getexif()


def test_a_see_through_png_gets_a_solid_background(client):
    raw = picture("PNG", mode="RGBA", colour=(255, 255, 255, 0))
    _, im = shown(client, client.put("/api/profile/avatar", headers=h(OWNER), content=raw).json()["avatar"])
    assert near(im.getpixel((10, 10)), (0x19, 0x1C, 0x20))


def test_a_phones_largest_photo_fits_and_a_larger_png_does_not():
    from tapedeck import avatar
    assert avatar.clean(picture("JPEG", size=(8064, 6048)))
    with pytest.raises(avatar.Refused, match="too many pixels"):
        avatar.clean(picture("PNG", size=(7000, 7100)))


def test_a_large_camera_photo_with_a_preview_inside_fits_like_any_jpeg():
    from tapedeck import avatar
    raw = picture("MPO", size=(6048, 4536), save_all=True, append_images=[Image.new("RGB", (1616, 1212))])
    assert raw.startswith(b"\xff\xd8\xff") and avatar.clean(raw)


def test_files_that_are_not_usable_pictures_are_refused(client, monkeypatch):
    from tapedeck import avatar
    put = lambda raw: client.put("/api/profile/avatar", headers=h(OWNER), content=raw)
    assert put(b"<svg xmlns='http://www.w3.org/2000/svg'/>").status_code == 415
    assert put(picture("GIF")).status_code == 415
    assert put(picture("TIFF")).status_code == 415
    assert put(b"").status_code == 400
    assert put(picture()[:200]).status_code == 400  # cut off
    assert put(b"\xff\xd8\xff" + b"\0" * 500).status_code in (400, 415)
    assert put(b"\xff\xd8\xff" + b"\0" * (10 * 1024 * 1024)).status_code == 413
    monkeypatch.setattr(avatar, "MAX_PIXELS", 100 * 100)  # a small file that unpacks into a huge picture
    r = put(picture("PNG", size=(200, 200)))
    assert r.status_code == 400 and "too large" in r.json()["error"]
    assert client.get("/api/whoami", headers=h(OWNER)).json()["avatar"] is None


def test_agents_neither_set_nor_see_pictures(client):
    url = client.put("/api/profile/avatar", headers=h(OWNER), content=picture()).json()["avatar"]
    assert client.get(url, headers=h(AGENT)).status_code == 403
    assert client.put("/api/profile/avatar", headers=h(AGENT), content=picture()).status_code == 403
    assert client.delete("/api/profile/avatar", headers=h(AGENT)).status_code == 403
    assert client.get("/api/whoami", headers=h(AGENT)).json()["avatar"] is None
    assert client.get(url).status_code == 401
    assert client.get("/api/avatars/nobody", headers=h(OWNER)).status_code == 404


def test_an_admin_can_take_down_a_picture(client):
    person("sara")
    person("ali", "admin")
    sara, ali = sign_in(client, "sara"), sign_in(client, "ali")
    client.put("/api/profile/avatar", headers=h(sara), content=picture())
    client.put("/api/profile/avatar", headers=h(OWNER), content=picture())
    r = client.delete("/api/admin/users/sara/avatar", headers=h(ali))
    assert r.status_code == 200 and r.json()["avatar"] is None
    assert client.delete("/api/admin/users/owner/avatar", headers=h(ali)).status_code == 403


# ---- the dashboard -------------------------------------------------------------------------------
@pytest.fixture
def clock(monkeypatch):
    """Moves the time the admin side sees."""
    from tapedeck import live
    at = [time.time()]
    monkeypatch.setattr(live, "now", lambda: at[0])
    return at


def play(client, token, track=T, event="play", ua=None):
    r = client.post("/api/events", headers={**h(token), **({"User-Agent": ua} if ua else {})},
                    json={"track": track, "event": event})
    assert r.status_code == 200, r.text


def listening(client, token=OWNER):
    r = client.get("/api/admin/now-playing", headers=h(token))
    assert r.status_code == 200, r.text
    return r.json()["now_playing"]


def overview(client, token=OWNER, until=lambda o: True):
    for _ in range(100):
        r = client.get("/api/admin/overview", headers=h(token))
        assert r.status_code == 200, r.text
        if until(r.json()):
            return r.json()
        time.sleep(0.05)
    raise AssertionError(f"never got there: {r.json()}")


def test_now_playing_shows_each_device_until_its_song_ends(client, clock):
    person("sara")
    phone, laptop = sign_in(client, "sara", ua=IPHONE), sign_in(client, "sara", ua=CHROME)
    assert listening(client) == []
    play(client, phone, T, ua=IPHONE)
    clock[0] += 5
    play(client, laptop, U, ua=CHROME)
    got = listening(client)
    assert [(i["device"], i["track"]["title"], i["user"]["account"]) for i in got] == [
        ("Chrome on Mac", "Song B", "sara"), ("Safari on iPhone", "Song A", "sara")]
    assert got[1]["track"]["artists"] == ["Artist A"] and got[1]["track"]["duration"] == 200
    assert abs(got[1]["started"] - (clock[0] - 5)) < 1 and got[1]["private"] is False
    play(client, laptop, U, "like", ua=CHROME)  # liking a song doesn't stop it
    assert len(listening(client)) == 2
    play(client, laptop, U, "skip", ua=CHROME)
    assert [i["track"]["title"] for i in listening(client)] == ["Song A"]
    clock[0] += 185  # 190 s into a 200 s song
    play(client, phone, T, "finish", ua=IPHONE)  # clients say "finish" at 90%
    assert len(listening(client)) == 1
    clock[0] += 25
    assert listening(client) == []


def test_a_song_whose_end_never_comes_goes_after_its_length(client, clock):
    play(client, OWNER, T)
    clock[0] += 199
    assert len(listening(client)) == 1
    clock[0] += 30
    assert listening(client) == []
    play(client, OWNER, {**U, "duration": None})
    clock[0] += 590
    assert len(listening(client)) == 1
    clock[0] += 60
    assert listening(client) == []


def test_losing_access_ends_now_playing(client):
    person("sara")
    play(client, sign_in(client, "sara"))
    assert len(listening(client)) == 1
    client.delete("/api/admin/users/sara", headers=h(OWNER))
    assert listening(client) == []


def test_the_owners_private_songs_stay_private_from_other_admins(client):
    person("ali", "admin")
    ali = sign_in(client, "ali")
    client.post("/api/private", headers=h(OWNER), json={"kind": "artist", "key": "Artist A"})
    play(client, OWNER, T)
    mine, theirs = listening(client)[0], client.get("/api/admin/now-playing", headers=h(ali))
    assert mine["track"]["title"] == "Song A" and mine["private"] is False
    assert theirs.json()["now_playing"][0]["track"] is None and theirs.json()["now_playing"][0]["private"] is True
    assert "Song A" not in theirs.text and "Artist A" not in theirs.text and "aaaaaaaaaaa" not in theirs.text
    play(client, OWNER, U)
    assert client.get("/api/admin/now-playing", headers=h(ali)).json()["now_playing"][0]["track"]["title"] == "Song B"


@pytest.mark.skipif(not shutil.which("node"), reason="node is not installed")
def test_listening_now_says_whose_choice_it_is_that_a_song_is_not_shown(client):
    """What the server answers, through the web page's own function."""
    person("sara")
    person("ali", "admin")
    sara, ali = sign_in(client, "sara"), sign_in(client, "ali")
    client.post("/api/private", headers=h(OWNER), json={"kind": "artist", "key": "Artist A"})
    assert client.put("/api/privacy/encryption", headers=h(sara), json={"on": True, "password": PW}).status_code == 200
    play(client, OWNER, T)
    play(client, sara, U)
    page = (Path(__file__).parents[1] / "src/tapedeck/web/people.js").read_text(encoding="utf-8")
    code = re.search(r"^function listeningNow\(.*?^}$", page, re.MULTILINE | re.DOTALL).group(0) + """
    const said = [], h = (tag, attrs) => { if (attrs.text) said.push(attrs.text); };
    const box = () => {}, face = box, art = box, icon = box, bars = box, artistsOf = (t) => t.artists.join(", ");
    console.log(JSON.stringify(JSON.parse(process.argv[1]).map((row) => { said.length = 0; listeningNow([row]); return said.slice(2); })));"""

    def said(token):  # each row's two lines about the song, after the name and the device
        rows = listening(client, token)
        got = subprocess.run(["node", "-e", code, json.dumps(rows)], capture_output=True, text=True, timeout=20, check=True)
        return dict(zip([r["user"]["account"] for r in rows], json.loads(got.stdout), strict=True))

    hers = ["Listening privately", "Their history is encrypted"]
    assert said(OWNER) == {"sara": hers, "owner": ["Song A", "Artist A"]}
    assert said(ali) == {"sara": hers, "owner": ["Private", "The owner keeps this song private"]}


@pytest.mark.skipif(sys.platform == "win32", reason="a POSIX shell runs the command")
@pytest.mark.skipif(not shutil.which("node"), reason="node is not installed")
def test_the_password_command_on_your_own_page_works_on_the_desktop_apps_server(client, tmp_path, monkeypatch):
    """That server is in a folder of the app, and there is no `tapedeck` on the PATH."""
    Store().set_login("owner", "maya", PW)
    runtime = tmp_path / "Application Support" / "current"
    (runtime / "bin").mkdir(parents=True)
    (runtime / "RUNTIME.json").write_text("{}")
    (runtime / "bin/python3").write_text(f'#!/bin/sh\nexec "{sys.executable}" "$@"\n')
    (runtime / "bin/python3").chmod(0o755)
    monkeypatch.setattr(sys, "prefix", str(runtime))
    monkeypatch.setattr(sys, "executable", str(runtime / "bin/python3"))
    page = (Path(__file__).parents[1] / "src/tapedeck/web/people.js").read_text(encoding="utf-8")
    code = re.search(r"^function vAdminUser\(.*?^}$", page, re.MULTILINE | re.DOTALL).group(0) + """
    const user = JSON.parse(process.argv[1]), ME = user, ROLE = {}, codes = [];
    const h = (tag, attrs) => { if (tag === "code") codes.push(attrs.text); return { querySelector() {} }; };
    const [face, chip, icon, act, toggle, setRow, sect, box, labelled, columns, nameInput, passwordInput, plural, dayName, ago, mayBox, devicesBox, sending, twoClickButton]
      = Array(19).fill(() => null);
    const api = async (path) => path.endsWith("/sessions") ? { sessions: [] } : user;
    const adminPage = async (tab, load, draw) => { draw(await load(), () => {}); console.log(JSON.stringify(codes)); };
    vAdminUser(user.account);"""
    shown = subprocess.run(["node", "-e", code, json.dumps(users(client)["owner"])], capture_output=True, text=True, timeout=20, check=True)
    [command] = json.loads(shown.stdout)
    env = {k: v for k, v in os.environ.items() if k not in ("CLAUDECODE", "AI_AGENT")} | {"PATH": "/usr/bin:/bin"}
    ran = subprocess.run(command + " --password-stdin", shell=True, input="a-new-password\n", capture_output=True, text=True, timeout=60, env=env, check=False)
    assert ran.returncode == 0, ran.stderr
    sign_in(client, "maya", "a-new-password")


def test_the_password_command_fits_the_server_and_is_only_for_yourself(client, monkeypatch):
    person("ali", "admin")
    assert users(client)["owner"]["password_command"] == "tapedeck account password owner"
    assert "password_command" not in users(client)["ali"]
    assert users(client, sign_in(client, "ali"))["ali"]["password_command"] == "tapedeck account password ali"
    monkeypatch.setattr(admin.Path, "is_file", lambda _: True)
    monkeypatch.setattr(sys, "platform", "win32")
    monkeypatch.setattr(sys, "executable", "C:\\Users\\Pat O'Hara\\current\\pythonw.exe")
    assert admin.password_command("owner") == ("powershell -Command \"& 'C:\\Users\\Pat O''Hara\\current\\python.exe' '-I' '-c' "
                                               "'from tapedeck.cli import main; main()' 'account' 'password' 'owner'\"")


def test_the_overview_adds_up(client, tmp_path):
    person("sara")
    person("bob")
    client.patch("/api/admin/users/bob", headers=h(OWNER), json={"disabled": True})
    folder = tmp_path / "lib" / "Artist" / "Album"
    folder.mkdir(parents=True)
    (folder / "One.m4a").write_bytes(b"x" * 1000)
    (folder / "cover.jpg").write_bytes(b"x" * 24)
    log = service.Deck("owner").log
    job = log.new_job(label="An album", actor="owner", status="done")
    log.add(job, "ccccccccccc", None, folder / "One.m4a", {"artist": "Artist", "album": "Album"})
    log.add(job, "ddddddddddd", None, folder / "Gone.m4a", {"artist": "Artist", "album": "Album"})
    log.new_job(label="Waiting", actor="sara", status="queued")
    play(client, OWNER)
    client.post("/api/my/playlists", headers=h(OWNER), json={"name": "Mine"})

    o = overview(client, until=lambda o: o["storage"]["measured"])
    assert o["server"]["version"] and o["server"]["uptime"] >= 0 and o["server"]["python"] and o["server"]["yt_dlp"]
    s = o["storage"]
    assert (s["library_bytes"], s["library_files"], s["missing"], s["measuring"]) == (1024, 2, 1, False)
    assert s["library_disk"]["total"] > s["library_disk"]["free"] > 0 and s["data_disk"]["total"] > 0
    assert s["database_bytes"] > 0 and s["same_disk"] is True and s["library_path"].endswith("/lib")
    c = o["counts"]
    assert (c["songs"], c["albums"], c["artists"]) == (2, 1, 1)
    assert (c["users"], c["disabled"], c["playlists"], c["plays_day"], c["plays_week"]) == (3, 1, 1, 1, 1)
    assert o["jobs"] == {"running": 0, "queued": 1, "failed_day": 0}
    assert o["navidrome"] == {"configured": False, "reachable": None, "version": None, "scanning": None, "songs": None,
                              "last_scan": None, "error": None}
    assert o["youtube"]["reachable"] is None
    assert o["now_playing"][0]["track"]["title"] == "Song A"


def test_a_missing_music_folder_reads_as_unknown_not_empty(client):
    s = overview(client, until=lambda o: not o["storage"]["measuring"])["storage"]
    assert s["library_disk"] is None and s["library_bytes"] is None and s["missing"] is None


class Navidrome:
    """Answers like Navidrome's Subsonic API (getScanStatus and startScan); `wait` holds the answer back."""

    def __init__(self):
        self.wait, self.fail, self.calls = threading.Event(), None, []
        self.wait.set()

    def __call__(self, endpoint, **params):
        self.calls.append(endpoint)
        self.wait.wait(10)
        if self.fail:
            raise self.fail
        return {"status": "ok", "version": "1.16.1", "type": "navidrome", "serverVersion": "0.58.0 (abc)",
                "scanStatus": {"scanning": endpoint == "startScan", "count": 9001, "folderCount": 700,
                               "lastScan": "2026-12-21T09:00:00Z"}}


@pytest.fixture
def navidrome(client, monkeypatch):
    fake = Navidrome()
    for k in ("NAVIDROME_URL", "NAVIDROME_USER", "NAVIDROME_PASSWORD"):
        monkeypatch.setenv(k, "http://navidrome.example")
    monkeypatch.setattr(service.navidrome, "call", fake)
    yield fake
    fake.wait.set()


def test_navidrome_is_reported_and_never_holds_the_page_up(client, navidrome):
    navidrome.wait.clear()
    began = time.monotonic()
    o = overview(client)
    assert time.monotonic() - began < 3
    assert o["navidrome"]["configured"] is True and o["navidrome"]["reachable"] is None
    navidrome.wait.set()
    n = overview(client, until=lambda o: o["navidrome"]["reachable"] is not None)["navidrome"]
    assert n == {"configured": True, "reachable": True, "version": "0.58.0", "scanning": False, "songs": 9001,
                 "last_scan": "2026-12-21T09:00:00Z", "error": None}


def test_a_navidrome_that_fails_says_so_without_its_address(client, navidrome):
    navidrome.fail = service.requests.ConnectionError("http://user:secret@navidrome.example refused")
    r = client.get("/api/admin/overview", headers=h(OWNER))
    n = r.json()["navidrome"]
    assert n["reachable"] is False and n["error"] and "secret" not in r.text


# ---- activity ------------------------------------------------------------------------------------
def activity(client, token=OWNER, **q):
    r = client.get("/api/admin/activity", headers=h(token), params=q)
    assert r.status_code == 200, r.text
    return r.json()


def texts(client, token=OWNER, **q):
    return [e["text"] for e in activity(client, token, **q)["activity"]]


def test_the_log_says_who_did_what(client):
    new = {"username": "sara", "password": PW, "display_name": "Sara"}
    client.post("/api/admin/users", headers=h(OWNER), json=new)
    client.put("/api/profile", headers=h(OWNER), json={"display_name": "Ak"})
    sara = sign_in(client, "sara", ua=IPHONE)
    assert client.post("/api/login", json={"username": "sara", "password": "hunter2-typed-by-mistake"}).status_code == 401
    assert client.post("/api/login", json={"username": "my-secret-password", "password": "x"}).status_code == 401
    play(client, sara, T)
    client.patch("/api/admin/users/sara", headers=h(OWNER), json={"username": "sally"})
    client.patch("/api/admin/users/sara", headers=h(OWNER), json={"role": "admin"})
    client.patch("/api/admin/users/sara", headers=h(OWNER), json={"role": "person"})
    client.post("/api/admin/users/sara/password", headers=h(OWNER), json={"password": PW})
    client.patch("/api/admin/users/sara", headers=h(OWNER), json={"disabled": True})
    client.patch("/api/admin/users/sara", headers=h(OWNER), json={"disabled": False})
    sign_in(client, "sally")
    client.delete("/api/admin/users/sara/sessions", headers=h(OWNER))
    r = client.get("/api/admin/activity", headers=h(OWNER))
    assert [e["text"] for e in r.json()["activity"]] == [
        "Ak signed Sara out everywhere",
        "Sara signed in from testclient",
        "Ak turned Sara's account back on",
        "Ak turned Sara's account off",
        "Ak gave Sara a new password",
        "Ak made Sara a regular person",
        "Ak made Sara an admin",
        "Ak changed Sara's username to sally",
        "Sara played Song A by Artist A",
        "Wrong password for Sara",
        "Sara signed in from Safari on iPhone",
        "Ak added Sara",
    ]
    assert "hunter2" not in r.text and "my-secret-password" not in r.text and PW not in r.text and sara not in r.text
    one = r.json()["activity"][8]
    assert (one["kind"], one["what"], one["user"]["account"], one["track"]["video_id"]) == ("plays", "play", "sara", "aaaaaaaaaaa")
    # after the account goes, the log of what was done to it goes with it; that it was deleted stays
    client.delete("/api/admin/users/sara", headers=h(OWNER))
    assert texts(client) == ["Ak deleted Sara"]
    assert activity(client)["activity"][0]["user"] is None


def test_downloads_are_in_the_log_and_can_be_picked_out(client):
    person("sara")
    log = service.Deck("owner").log
    for label, actor, status in (("Good", "sara", "done"), ("Bad", "agent", "failed"), ("Later", "sara", "queued")):
        j = log.new_job(label=label, actor=actor, status="queued")
        if status != "queued":
            log.update_job(j, status=status, done=int(status == "done"))
    play(client, OWNER)
    assert texts(client, kind="downloads") == ["A download of Bad by an agent failed", "sara downloaded Good"]
    assert texts(client, kind="plays") == ["owner played Song A by Artist A"]
    assert texts(client, kind="people") == []
    assert client.get("/api/admin/activity?kind=nope", headers=h(OWNER)).status_code == 400
    assert client.get("/api/admin/activity?before=nope", headers=h(OWNER)).status_code == 400


def test_paging_never_repeats_or_drops_an_entry(client):
    person("sara")
    s = Store()
    at = time.time() - 1000
    for i in range(13):  # many at the very same moment, across a page's edge
        s.add_event({"video_id": f"song{i:07d}", "title": f"Song {i}", "artists": ["A"]}, "play", ts=at + i // 6)
    for _ in range(3):
        client.post("/api/login", json={"username": "sara", "password": "wrong-one"})
    whole = [(e["at"], e["text"]) for e in activity(client, limit=100)["activity"]]
    assert len(whole) == 16
    got, before = [], None
    for _ in range(20):
        page = activity(client, limit=3, **({"before": before} if before else {}))
        got += [(e["at"], e["text"]) for e in page["activity"]]
        before = page["next"]
        if before is None:
            break
    assert got == whole


def test_other_admins_dont_see_the_owners_private_songs_in_the_log(client):
    person("ali", "admin")
    ali = sign_in(client, "ali")
    play(client, OWNER, T)
    log = service.Deck("owner").log
    job = log.new_job(label="Artist A secret album", actor="owner", status="done")
    log.update_job(job, status="done", done=1)
    log.add(job, "aaaaaaaaaaa", None, service.Path("/lib/A/B/C.m4a"), {"title": "Song A", "artist": "Artist A"})
    assert "owner played Song A by Artist A" in texts(client, ali)
    client.post("/api/private", headers=h(OWNER), json={"kind": "artist", "key": "Artist A"})
    raw = "".join(client.get(p, headers=h(ali)).text for p in (
        "/api/admin/activity", "/api/admin/overview", "/api/admin/jobs"))
    assert "Artist A" not in raw and "aaaaaaaaaaa" not in raw
    assert "owner played a private song" in texts(client, ali) and "owner downloaded something private" in texts(client, ali)
    assert "owner played Song A by Artist A" in texts(client)
    # One public song is there, another isn't yet or failed: the name may be that one's, so it stays hidden.
    mixed = log.new_job(label="Artist A and more", actor="owner")
    log.add(mixed, "bbbbbbbbbbb", None, service.Path("/lib/D/E/F.m4a"), {"title": "Song B", "artist": "Artist B"})
    def seen():
        return client.get("/api/admin/jobs", headers=h(ali)).text + client.get("/api/admin/activity", headers=h(ali)).text
    for change in ({"total": 2, "done": 1}, {"status": "done", "failed": 1, "error": "Artist A: gone"}, {"failed": 0, "error": None}):
        log.update_job(mixed, **change)
        assert "Artist A" not in seen()
    log.update_job(mixed, total=1)
    assert "Artist A and more" in seen()


# ---- jobs and the library scan -------------------------------------------------------------------
def test_everyones_jobs_unfinished_first(client):
    person("sara")
    log = service.Deck("owner").log
    done = log.new_job(label="Album one", actor="sara", status="queued")
    log.update_job(done, status="done", total=3, done=2, failed=1)
    log.add(done, "aaaaaaaaaaa", None, service.Path("/lib/A/B/C.m4a"))
    waiting = log.new_job(label="Album two", actor="agent", status="queued")
    failed = log.new_job(label="Album three", actor="owner", status="queued")
    log.update_job(failed, status="failed", error="no such song")
    Store(account="sara").start_import("spotify", [("k", "L", [{"title": "a"}, {"title": "b"}])], [], [])
    jobs = client.get("/api/admin/jobs", headers=h(OWNER)).json()["jobs"]
    assert [(j["kind"], j["label"], j["status"], j["by"]) for j in jobs] == [
        ("import", "Library from Spotify", "running", "sara"),
        ("download", "Album two", "queued", "An agent"),
        ("download", "Album three", "failed", "owner"),
        ("download", "Album one", "done", "sara")]
    assert (jobs[0]["total"], jobs[0]["done"]) == (2, 0)
    assert jobs[2]["error"] == "no such song" and isinstance(jobs[2]["created"], float) and jobs[2]["finished"] >= jobs[2]["created"]
    assert (jobs[3]["total"], jobs[3]["done"], jobs[3]["failed"], jobs[3]["can_undo"]) == (3, 2, 1, True)
    assert jobs[1]["user"] is None and jobs[1]["can_undo"] is False and jobs[1]["id"] == waiting
    assert len(client.get("/api/admin/jobs?limit=2", headers=h(OWNER)).json()["jobs"]) == 2


def test_an_admin_can_undo_only_what_the_undo_route_lets_them(client):
    person("sara")
    person("ali", "admin")
    log = service.Deck("owner").log
    for actor in ("sara", "ali"):
        job = log.new_job(label=actor, actor=actor)
        log.add(job, "aaaaaaaaaaa", None, service.Path(f"/lib/A/B/{actor}.m4a"))
        log.update_job(job, status="done", done=1)
    jobs = client.get("/api/admin/jobs", headers=h(sign_in(client, "ali"))).json()["jobs"]
    assert {j["label"]: j["can_undo"] for j in jobs} == {"ali": True, "sara": False}


def test_a_scan_asks_navidrome_and_measures_again(client, navidrome, tmp_path):
    (tmp_path / "lib").mkdir()
    overview(client, until=lambda o: o["storage"]["measured"])
    (tmp_path / "lib" / "New.m4a").write_bytes(b"x" * 10)
    r = client.post("/api/admin/library/scan", headers=h(OWNER))
    assert (r.status_code, r.json()) == (202, {"navidrome": "started", "measuring": True})
    assert "startScan" in navidrome.calls
    overview(client, until=lambda o: o["storage"]["library_files"] == 1)
    assert texts(client) == ["owner started a library scan"]
    navidrome.fail = RuntimeError("User is not authorized")
    assert client.post("/api/admin/library/scan", headers=h(OWNER)).json()["navidrome"] == "failed"


def test_a_scan_works_without_navidrome(client):
    assert client.post("/api/admin/library/scan", headers=h(OWNER)).json()["navidrome"] == "not_configured"


# ---- review fixes (2026-12-21) ---------------------------------------------------------------------
def during(monkeypatch, name, act):
    """Runs `act` once, right after Store.<name> has done its work: what another request does at that moment."""
    real, once = getattr(Store, name), []

    def wrapped(self, *a, **k):
        out = real(self, *a, **k)
        if not once:
            once.append(1)
            act()
        return out
    monkeypatch.setattr(Store, name, wrapped)


def test_a_name_no_one_can_print_doesnt_break_the_admin_pages(client):
    person("sara")
    sara = sign_in(client, "sara")
    r = client.put("/api/profile", headers={**h(sara), "Content-Type": "application/json"}, content=b'{"display_name": "S\\ud800a\\u0000ra"}')
    assert r.status_code == 200 and r.json()["display_name"] == "Sara"
    r = client.put("/api/profile", headers={**h(sara), "Content-Type": "application/json"}, content=b'{"display_name": "\\ud800"}')
    assert r.status_code == 400
    assert users(client)["sara"]["display_name"] == "Sara"
    Store().db.execute("INSERT OR REPLACE INTO settings VALUES ('profile:sara', ?)", ('{"display_name": "x\\ud800"}',))  # saved earlier
    Store().db.commit()
    assert "sara" in users(client)


@pytest.mark.parametrize("act", ["reset", "delete"])
def test_a_sign_in_that_loses_the_race_gets_no_session(client, monkeypatch, act):
    person("sara")

    def admin_acts():
        if act == "reset":
            client.post("/api/admin/users/sara/password", headers=h(OWNER), json={"password": "another-long-password"})
        else:
            client.delete("/api/admin/users/sara", headers=h(OWNER))
    during(monkeypatch, "check_login", admin_acts)
    assert client.post("/api/login", json={"username": "sara", "password": PW}).status_code in (401, 403)
    assert Store(account="sara").session_count() == 0


def slow_body(act, *chunks):
    """A request whose body stops halfway while `act` happens."""
    def parts():
        yield chunks[0]
        act()
        yield chunks[1]
    return parts()


def test_losing_access_halfway_through_a_request_stops_it(client):
    person("ali", "admin")
    ali = sign_in(client, "ali")
    r = client.post("/api/admin/users", headers=h(ali), content=slow_body(
        lambda: Store().update_person("ali", disabled=True),
        b'{"username": "bob",', b'"password": "a-long-enough-password"}'))
    assert r.status_code == 401 and "bob" not in users(client)
    person("sara")
    raw, sara = picture(), sign_in(client, "sara")
    r = client.put("/api/profile/avatar", headers=h(sara), content=slow_body(
        lambda: Store().delete_account("sara"), raw[:100], raw[100:]))
    assert r.status_code == 401
    assert client.get("/api/avatars/sara", headers=h(OWNER)).status_code == 404


def test_a_deletion_while_a_password_is_being_hashed_leaves_no_sign_in(client, monkeypatch):
    from tapedeck import store as store_module
    person("sara")
    real = store_module.hash_password
    monkeypatch.setattr(store_module, "hash_password", lambda p: (Store().delete_account("sara"), real(p))[1])
    assert client.post("/api/admin/users/sara/password", headers=h(OWNER), json={"password": PW}).status_code == 404
    assert not Store().has_username("sara")
    with pytest.raises(LookupError):
        Store().update_person("sara", disabled=True)


def test_a_busy_database_does_not_fail_a_sign_in(client, monkeypatch):
    person("sara")
    def busy(*a, **k):
        raise sqlite3.OperationalError("database is locked")
    monkeypatch.setattr(Store, "touch", busy)
    assert client.post("/api/login", json={"username": "sara", "password": PW}).status_code == 200


def test_a_deletion_while_a_picture_is_being_cleaned_leaves_no_picture(client, monkeypatch):
    from tapedeck import avatar
    person("sara")
    sara, real = sign_in(client, "sara"), avatar.clean
    monkeypatch.setattr(avatar, "clean", lambda raw: (client.delete("/api/admin/users/sara", headers=h(OWNER)), real(raw))[1])
    assert client.put("/api/profile/avatar", headers=h(sara), content=picture()).status_code == 404
    assert client.get("/api/avatars/sara", headers=h(OWNER)).status_code == 404


def test_a_name_removed_from_the_command_line_is_not_handed_to_someone_new(client):
    person("old")
    Store(account="old").set_display_name("Old Person")
    log = service.Deck("owner").log
    log.update_job(log.new_job(label="Theirs", actor="old"), status="done", done=1)
    Store().remove_account("old")  # keeps their history, for adding them back there
    new = client.post("/api/admin/users", headers=h(OWNER), json={"username": "old", "password": PW}).json()
    assert new["username"] == "old" and new["account"] != "old" and new["display_name"] == "old"
    assert client.get("/api/jobs", headers=h(sign_in(client, "old"))).json() == []


def test_the_user_object_has_exactly_the_agreed_fields(client):
    assert set(users(client)["owner"]) == {
        "account", "username", "display_name", "avatar", "role", "disabled", "you", "created", "last_seen", "sessions", "plays",
        "minutes", "plays_week", "minutes_week", "downloads", "playlists", "can", "may", "may_set", "history_encrypted", "password_command"}


def test_what_an_agent_downloaded_for_the_owner_is_as_private_as_the_owners(client):
    person("ali", "admin")
    log = service.Deck("owner").log
    job = log.new_job(label="Song A", actor="agent")
    log.update_job(job, status="done", done=1)
    log.add(job, "aaaaaaaaaaa", None, service.Path("/lib/A/B/C.m4a"), {"title": "Song A", "artist": "Artist A"})
    client.post("/api/private", headers=h(OWNER), json={"kind": "artist", "key": "Artist A"})
    ali = sign_in(client, "ali")
    j = client.get("/api/admin/jobs", headers=h(ali)).json()["jobs"][0]
    assert j["private"] is True and j["label"] is None and j["by"] == "An agent"
    assert "Song A" not in client.get("/api/admin/activity", headers=h(ali)).text
    assert client.get("/api/admin/jobs", headers=h(OWNER)).json()["jobs"][0]["label"] == "Song A"


def test_signing_out_your_other_devices_takes_them_off_now_playing(client):
    person("ali", "admin")
    here, there = sign_in(client, "ali", ua=CHROME), sign_in(client, "ali", ua=IPHONE)
    play(client, here, T, ua=CHROME)
    play(client, there, U, ua=IPHONE)
    client.delete("/api/admin/users/ali/sessions", headers=h(here))
    assert [i["device"] for i in listening(client)] == ["Chrome on Mac"]


def test_the_log_has_a_blocked_sign_in_and_a_changed_display_name(client):
    person("sara")
    client.patch("/api/admin/users/sara", headers=h(OWNER), json={"display_name": "Sara K"})
    client.patch("/api/admin/users/sara", headers=h(OWNER), json={"disabled": True})
    client.post("/api/login", json={"username": "sara", "password": PW})
    assert texts(client) == ["Sara K tried to sign in, but the account is turned off", "owner turned Sara K's account off",
                             "owner changed the display name of sara to Sara K"]


def test_a_picture_far_too_large_says_so(client, monkeypatch):
    monkeypatch.setattr(Image, "MAX_IMAGE_PIXELS", 1000)  # what Pillow itself refuses, before our own limit is asked
    r = client.put("/api/profile/avatar", headers=h(OWNER), content=picture("PNG", size=(200, 200)))
    assert r.status_code == 400 and "too large" in r.json()["error"]


def test_a_busy_database_does_not_hold_a_request_up_for_last_seen(client):
    person("sara")
    tok = Store().new_session("sara")
    other = sqlite3.connect(Store()._path, isolation_level=None)
    other.execute("BEGIN IMMEDIATE")  # someone else is writing
    began = time.monotonic()
    try:
        assert client.get("/api/health").status_code == client.get("/api/whoami", headers=h(tok)).status_code == 200
        assert time.monotonic() - began < 15  # SQLite would wait 30 s
    finally:
        other.execute("ROLLBACK")
        other.close()


def test_the_owners_first_downloads_count_as_theirs(client):
    log = service.Deck("owner").log
    job = log.new_job(label="Old", status="done")
    log.db.execute("UPDATE jobs SET actor=NULL WHERE id=?", (job,))  # as the first version left them
    log.add(job, "ccccccccccc", None, service.Path("/lib/A/B/C.m4a"))
    assert users(client)["owner"]["downloads"] == 1


def test_no_music_folder_set_still_shows_the_data_disk(client, monkeypatch):
    monkeypatch.delenv("TAPEDECK_LIBRARY")
    s = overview(client)["storage"]
    assert s["library_path"] is None and s["library_disk"] is None and s["data_disk"]["total"] > 0
