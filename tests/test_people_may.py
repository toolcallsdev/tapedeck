"""What people on a server may do (owner request 2026-12-22): download music, import playlists, use jams and sharing. One
rule for the whole server, and per person an answer of their own. The owner and admins always may."""
import pytest
from social_kit import World, song

from tapedeck import service
from tapedeck.store import Store

EVERYTHING = {"download": True, "import": True, "social": True}
FOLLOW = {"download": None, "import": None, "social": None}
A = song("a")
LINK = "https://music.youtube.com/playlist?list=PLabcdefghijk"


@pytest.fixture
def world(deck_env, monkeypatch):
    started = []
    monkeypatch.setattr(service, "_ensure_worker", lambda: started.append(1))  # jobs are queued, not run
    w = World()
    w.started = started
    yield w
    while not service._jobs.empty():
        service._jobs.get_nowait()
        service._jobs.task_done()


def may(world, account, **changes):
    return world.owner.ok("PATCH", f"/api/admin/users/{account}", {"may": changes})


def download(person):
    return person("POST", "/api/downloads", {"items": [{"video_id": A["video_id"]}]})


def test_a_person_the_owner_stops_from_downloading_is_told_whom_to_ask(world):
    assert download(world.sara).status_code == 202, "as before: everyone may until the owner says otherwise"
    u = may(world, "sara", download=False)
    assert (u["may"], u["may_set"]) == ({**EVERYTHING, "download": False}, {**FOLLOW, "download": False})
    r = download(world.sara)
    assert (r.status_code, r.json()) == (403, {"error": "Ask the owner of this server to let you download music"})
    assert world.sara.ok("GET", "/api/whoami")["may"] == {**EVERYTHING, "download": False}
    assert download(world.omar).status_code == 202, "only this person"
    u = may(world, "sara", download=None)
    assert (u["may"], u["may_set"]) == (EVERYTHING, FOLLOW)
    assert download(world.sara).status_code == 202


def test_a_wrong_answer_changes_nothing(world):
    for bad in ({}, {"fly": False}, {"download": "no"}, {"download": 0}, [], None, "download", {"download": False, "social": 1}):
        r = world.owner("PATCH", "/api/admin/users/sara", {"display_name": "New", "may": bad})
        assert r.status_code == 400 and r.json()["error"], bad
    u = world.owner.ok("GET", "/api/admin/users/sara")
    assert (u["display_name"], u["may"]) == ("Sara", EVERYTHING)


def test_the_owner_and_admins_always_may_and_only_a_higher_rank_decides(world):
    may(world, "omar", download=False)
    Store().set_role("omar", "admin")
    assert download(world.omar).status_code == 202 and world.omar.ok("GET", "/api/whoami")["may"] == EVERYTHING
    assert world.omar.ok("PATCH", "/api/admin/users/sara", {"may": {"import": False}})["may"]["import"] is False
    for account in ("owner", "omar"):  # not an equal, not themselves
        assert world.omar.refused("PATCH", f"/api/admin/users/{account}", {"may": {"download": False}})[0] == 403
    assert world.owner.refused("PATCH", "/api/admin/users/owner", {"may": {"download": False}})[0] == 403
    assert world.sara.refused("PATCH", "/api/admin/users/sara", {"may": {"import": None}})[0] == 403
    world.owner.ok("PATCH", "/api/admin/users/omar", {"role": "person"})
    assert download(world.omar).status_code == 403, "what was decided about them counts again"


def test_the_activity_list_says_it_in_plain_words(world):
    may(world, "sara", download=False)
    may(world, "sara", download=False)  # nothing new to say
    may(world, "sara", download=None, social=True)
    said = [e["text"] for e in world.owner.ok("GET", "/api/admin/activity?kind=people")["activity"]]
    assert said == ["owner lets Sara use jams and sharing", "owner lets Sara follow the server's rule for downloading music",
                    "owner stopped Sara from downloading music"]


def test_a_new_account_never_inherits_what_was_decided_about_an_old_one(world):
    may(world, "sara", download=False)
    Store().remove_account("sara")
    Store().add_account("sara")
    assert world.owner.ok("GET", "/api/admin/users/sara")["may_set"] == FOLLOW


# ---- every way in --------------------------------------------------------------------------------
def test_a_download_waiting_in_line_is_refused_once_they_may_not(world, monkeypatch):
    """A long list queued yesterday doesn't go on filling the drive after the owner says no."""
    job = download(world.sara).json()["id"]
    may(world, "sara", download=False)
    monkeypatch.setattr(service, "expand", lambda *a, **k: pytest.fail("looked up anyway"))
    monkeypatch.setattr(service, "download", lambda *a: pytest.fail("downloaded anyway"))
    service._jobs.put((None, None))
    service._work()
    j = world.owner.ok("GET", "/api/jobs")[0]
    assert (j["id"], j["status"], j["error"]) == (job, "failed", "Ask the owner of this server to let you download music")


def test_a_running_download_stops_at_the_next_song_and_follows_the_folder(world, monkeypatch, tmp_path):
    monkeypatch.setattr(service.config, "pause", lambda: None)
    scans, saved = [], []
    monkeypatch.setattr(service, "_scan", lambda say=None: scans.append(1))
    (tmp_path / "new").mkdir()

    def fetch(meta, vid, root):
        saved.append((vid[0], root.name))
        if vid[0] == "a":
            monkeypatch.setenv("TAPEDECK_LIBRARY", str(tmp_path / "new"))
        if vid[0] == "b":
            may(world, "sara", download=False)
        path = root / f"{vid}.m4a"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"x")
        return path, True

    monkeypatch.setattr(service, "download", fetch)
    assert world.sara("POST", "/api/downloads", {"items": [{"video_id": c * 11} for c in "abc"]}).status_code == 202
    service._jobs.put((None, None))
    service._work()
    job = world.sara.ok("GET", "/api/jobs")[0]
    assert saved == [("a", "lib"), ("b", "new")]
    assert (job["status"], job["done"], job["error"]) == ("failed", 2, "Ask the owner of this server to let you download music")
    assert scans == [1], "what did arrive is still shown in Navidrome"


@pytest.mark.parametrize("how", ["person", "server", "role"])
def test_what_they_played_while_they_might_not_share_stays_private(world, how):
    def allow(yes):
        if how == "server":
            world.owner.ok("PATCH", "/api/admin/settings", {"people": {"social": yes}})
        elif how == "role" and yes:
            world.owner.ok("PATCH", "/api/admin/users/sara", {"role": "admin"})
        else:
            may(world, "sara", social=None if yes else False)

    def seen():
        return [f["track"]["title"] for f in world.omar.ok("GET", "/api/social/friends")["friends"]]

    world.sara.ok("PUT", "/api/social/settings", {"share_listening": True})
    allow(False)
    Store(account="sara").add_event(song("b", "In private"), "play", ts=world.clock.at + 5)
    world.clock.tick(10)
    allow(True)
    assert seen() == []
    Store(account="sara").add_event(song("c", "In the open"), "play", ts=world.clock.at + 5)
    world.clock.tick(10)
    assert seen() == ["In the open"]


def test_no_import_of_any_kind_for_someone_who_may_not(world):
    may(world, "sara", **{"import": False})
    want = (403, "Ask the owner of this server to let you import playlists")
    assert world.sara.refused("POST", "/api/my/playlists/import", {"link": LINK}) == want
    assert world.sara.refused("POST", "/api/my/import", {"files": {"a.txt": "x"}}) == want
    r = world.client.post("/api/my/import", headers={**world.sara.headers, "Content-Type": "application/zip"}, content=b"PK")
    assert (r.status_code, r.json()["error"]) == want
    assert world.sara.ok("GET", "/api/my/import") is None, "looking at an earlier one is no import"
    world.sara.ok("POST", "/api/my/playlists", {"name": "Made by hand"})
    assert world.omar.refused("POST", "/api/my/import", {"files": {"a.txt": "x"}})[0] == 400, "others still may"


def test_agents_follow_the_owners_agent_permissions_not_these(world):
    assert world.agent.ok("GET", "/api/whoami")["may"] == {"download": True, "import": False, "social": False}
    assert download(world.agent).status_code == 202
    world.owner.ok("PUT", "/api/permissions", {"download": False})
    assert world.agent.ok("GET", "/api/whoami")["may"]["download"] is False and download(world.agent).status_code == 403


# ---- jams and sharing ----------------------------------------------------------------------------
def test_every_jam_and_sharing_route_refuses_someone_who_may_not(world):
    """Walks the app's own route table, so a route added later is covered too."""
    pid = world.sara.ok("POST", "/api/my/playlists", {"name": "Mine"})["id"]
    may(world, "sara", social=False)
    routes = [r for r in world.app.app.app.routes if getattr(r, "path", "").startswith(("/api/social/", "/api/jams"))]
    assert len(routes) > 15
    for route in routes:
        path = route.path.replace("{pid}", pid).replace("{person}", "omar").replace("{code}", "x" * 22).replace("{id}", "jam-x")
        for method in route.methods - {"HEAD"}:
            r = world.sara(method, path, {"now": None} if method != "GET" else None)
            if path == "/api/social/now":  # players report every song; there is just nobody to show it to
                assert (r.status_code, r.json()) == (200, {"shared": False})
                continue
            assert r.status_code == 403, f"{method} {path}: {r.status_code} {r.text}"
            assert r.json()["error"] == "Ask the owner of this server to let you use jams and sharing"
    assert world.sara.ok("GET", f"/api/my/playlists/{pid}")["name"] == "Mine", "their own playlists stay theirs"
    assert world.sara.ok("GET", "/api/whoami")["may"]["social"] is False


def shared_list(world, role="viewer"):
    pid = world.sara.ok("POST", "/api/my/playlists", {"name": "Road trip"})["id"]
    world.sara.ok("POST", f"/api/playlists/{pid}/items", {"track": A})
    got = world.sara.ok("POST", f"/api/social/playlists/{pid}/share", {"role": role})
    return pid, got["invite" if role == "editor" else "link"]["code"]


def test_what_they_shared_is_closed_while_they_may_not_and_opens_again(world):
    pid, code = shared_list(world)
    world.omar.ok("POST", f"/api/social/shared/{code}/join")
    may(world, "sara", social=False)
    assert world.omar.refused("GET", f"/api/social/shared/{code}") == (404, "This playlist is no longer shared")
    assert world.omar.refused("GET", f"/api/my/playlists/{pid}")[0] == 404
    assert world.omar.ok("GET", "/api/social/playlists")["with_me"] == []
    may(world, "sara", social=None)
    assert world.omar.ok("GET", f"/api/my/playlists/{pid}")["name"] == "Road trip"
    assert world.omar.ok("GET", f"/api/social/shared/{code}")["count"] == 1


def test_a_playlist_shared_with_someone_who_may_not_is_closed_to_them(world):
    pid, code = shared_list(world, "editor")
    world.omar.ok("POST", f"/api/social/shared/{code}/join")
    may(world, "omar", social=False)
    for method, path, body in (("GET", f"/api/my/playlists/{pid}", None), ("GET", f"/api/playlists/{pid}/items", None),
                               ("POST", f"/api/playlists/{pid}/items", {"track": A})):
        assert world.omar.refused(method, path, body)[0] in (403, 404), path
    assert len(world.sara.ok("GET", f"/api/my/playlists/{pid}")["items"]) == 1


def test_others_dont_see_or_invite_someone_who_may_not(world):
    from social_kit import now
    world.sara.ok("PUT", "/api/social/settings", {"share_listening": True})
    world.sara.ok("POST", "/api/social/now", now(A))
    assert [f["name"] for f in world.omar.ok("GET", "/api/social/friends")["friends"]] == ["Sara"]
    may(world, "sara", social=False)
    assert world.omar.ok("GET", "/api/social/friends")["friends"] == []
    assert "sara" not in [p["id"] for p in world.omar.ok("GET", "/api/social/people")]
    jam = world.omar.ok("POST", "/api/jams", {"queue": [A], "index": 0})
    assert world.omar.refused("POST", f"/api/jams/{jam['id']}/invite", {"people": ["sara"]})[0] == 404


def test_a_database_from_before_permissions_keeps_working(deck_env, tmp_path):
    import sqlite3
    (tmp_path / "data").mkdir()
    db = sqlite3.connect(tmp_path / "data" / "tapedeck.db")
    db.executescript("CREATE TABLE people (account TEXT PRIMARY KEY, role TEXT NOT NULL DEFAULT 'person', disabled REAL,"
                     " last_seen REAL); INSERT INTO people VALUES ('ali', 'admin', NULL, 5);"
                     "CREATE TABLE accounts (name TEXT PRIMARY KEY, token_sha256 TEXT UNIQUE NOT NULL, created REAL);"
                     "INSERT INTO accounts VALUES ('ali', 'x', 1);")
    db.close()
    world = World()
    ali = world.owner.ok("GET", "/api/admin/users/ali")
    assert (ali["role"], ali["may"], ali["may_set"]) == ("admin", EVERYTHING, FOLLOW)
    assert may(world, "sara", download=False)["may"]["download"] is False


@pytest.mark.parametrize("change", [{"may": {"social": False}}, {"disabled": True}, None], ids=["may not", "turned off", "deleted"])
def test_someone_kept_from_jams_is_out_of_the_one_they_are_in(world, change):
    """They can't leave by themselves any more: every jam address refuses them."""
    def start(host):
        jam = host.ok("POST", "/api/jams", {"queue": [A], "index": 0, "position_ms": 0, "paused": False})
        return f"/api/jams/{jam['id']}", jam["invite"]["code"]

    def keep_out(account):
        world.owner.ok("PATCH" if change else "DELETE", f"/api/admin/users/{account}", change)
    path, code = start(world.sara)
    world.omar.ok("POST", "/api/jams/join", {"code": code})
    keep_out("omar")
    assert [p["name"] for p in world.sara.ok("GET", path)["people"]] == ["Sara"]
    world.owner.ok("POST", "/api/jams/join", {"code": code})
    keep_out("sara")
    assert world.owner.ok("GET", path)["state"] == "ended", "without its host a jam is over"
