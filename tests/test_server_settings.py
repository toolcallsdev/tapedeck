"""Server settings (owner request 2026-12-22: "where you can actually see everything and actually customize a server"):
the server's name, the music folder, the pause between downloads, Navidrome, and what people may do. Changed over HTTP,
used at once by everything, kept over a restart."""
import hashlib
import http.server
import json
import os
import sys
import threading
import time
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

import pytest
from social_kit import AGENT, OWNER, World
from starlette.testclient import TestClient

from tapedeck import config, service, settings
from tapedeck.server import create_app
from tapedeck.store import Store

KEYS = ("TAPEDECK_LIBRARY", "TAPEDECK_SLEEP", "NAVIDROME_URL", "NAVIDROME_USER", "NAVIDROME_PASSWORD", "TAPEDECK_PROXY")
PATH, SECRET = "/api/admin/settings", "correct horse battery"
EVERYTHING = {"download": True, "import": True, "social": True}


@pytest.fixture
def world(deck_env, monkeypatch, tmp_path):
    """A server as an app installs it: its settings are in the settings file, not in the process's environment."""
    for k in KEYS:
        monkeypatch.setenv(k, "")  # so that what a test saves is taken out again afterwards
    monkeypatch.setenv("TAPEDECK_OWNER_TOKEN", "never-loaded-from-the-file")
    monkeypatch.setattr(config, "env_path", lambda: tmp_path / "config" / "env")
    (tmp_path / "music").mkdir()
    (tmp_path / "config").mkdir()
    (tmp_path / "config" / "env").write_text(
        f"# mine\nTAPEDECK_OWNER_TOKEN=keep-this-token\nTAPEDECK_LIBRARY={tmp_path / 'music'}\n")
    config.load_env_file()
    w = World()
    w.ali = w.omar
    Store().set_role("omar", "admin")
    w.music, w.file, w.tmp = tmp_path / "music", tmp_path / "config" / "env", tmp_path
    return w


def restart(world, **outside):
    """What a new process does: start from an environment with only the settings from `outside` and read the file again."""
    for k in KEYS:
        os.environ.pop(k, None)
    os.environ.update(outside)
    config.load_env_file()
    world.client = TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False))
    for person in (world.owner, world.agent, world.sara, world.omar):
        person.client = world.client
    return world


def said(world):
    return [e["text"] for e in world.owner.ok("GET", "/api/admin/activity?kind=people")["activity"]]


def test_a_fresh_server_shows_what_it_runs_with(world):
    assert world.owner.ok("GET", PATH) == {
        "name": "Tapedeck", "library": str(world.music.resolve()), "library_ok": True, "library_locked": False,
        "sleep": "3-8", "sleep_locked": False,
        "navidrome": {"url": None, "user": None, "has_password": False, "locked": False}, "people": EVERYTHING}
    assert world.ali.ok("GET", PATH) == world.owner.ok("GET", PATH), "an admin sees them too"


def test_the_name_of_the_server_reaches_everyone_and_stays(world):
    assert world.sara.ok("GET", "/api/whoami")["server_name"] == "Tapedeck"
    got = world.ali.ok("PATCH", PATH, {"name": "  The   Den "})
    assert got["name"] == "The Den" and "library" in got, "the whole object comes back"
    assert world.sara.ok("GET", "/api/whoami")["server_name"] == "The Den"
    assert "server_name" not in world.client.get("/api/health").json()
    assert said(world) == ["Omar named the server The Den"]
    assert restart(world).owner.ok("GET", PATH)["name"] == "The Den"
    for bad in (7, ["x"], True):
        assert world.owner.refused("PATCH", PATH, {"name": bad})[0] == 400
    assert world.owner.ok("PATCH", PATH, {"name": ""})["name"] == "Tapedeck", "no name of its own again"


def pause_used(monkeypatch):
    """How long the next download would wait, at least and at most."""
    import random
    asked = []
    with monkeypatch.context() as m:
        m.setattr(random, "uniform", lambda lo, hi: asked.append((lo, hi)) or 0)
        config.pause()
    return asked[0] if asked else (0, 0)


def test_the_pause_between_downloads_counts_at_once_and_after_a_restart(world, monkeypatch):
    assert pause_used(monkeypatch) == (3, 8)
    assert world.ali.ok("PATCH", PATH, {"sleep": "5-12"})["sleep"] == "5-12"
    assert pause_used(monkeypatch) == (5, 12)
    assert said(world) == ["Omar set the pause between downloads to 5-12 seconds"]
    assert restart(world).owner.ok("GET", PATH)["sleep"] == "5-12" and pause_used(monkeypatch) == (5, 12)
    text = world.file.read_text()
    assert text.startswith("# mine\nTAPEDECK_OWNER_TOKEN=keep-this-token\n"), "every other line stays as it was"
    assert world.file.stat().st_mode & 0o777 == 0o600
    assert world.owner.ok("PATCH", PATH, {"sleep": "4"})["sleep"] == "4-4"


@pytest.mark.parametrize("bad", ["8-3", "", "x", "-3", "3-", "1-601", "nan-nan", "3-8\nTAPEDECK_ON_STREAM_BLOCKED=x", 5, None, "٣-٨"])
def test_a_pause_that_makes_no_sense_is_refused(world, bad):
    assert world.owner.refused("PATCH", PATH, {"sleep": bad})[0] == 400
    assert world.owner.ok("GET", PATH)["sleep"] == "3-8" and "BLOCKED" not in world.file.read_text()


def test_a_value_from_the_environment_wins_and_cannot_be_changed_here(world, monkeypatch):
    monkeypatch.setenv("TAPEDECK_SLEEP", "1-2")
    got = world.owner.ok("GET", PATH)
    assert (got["sleep"], got["sleep_locked"], got["library_locked"]) == ("1-2", True, False)
    status, error = world.owner.refused("PATCH", PATH, {"sleep": "5-9"})
    assert status == 409 and "TAPEDECK_SLEEP" in error
    assert world.owner.ok("PATCH", PATH, {"sleep": "1-2", "name": "Den"})["name"] == "Den", "saying the same is no change"
    assert "SLEEP" not in world.file.read_text()


def test_a_proxy_saved_here_is_used_after_a_restart_too(world):
    saved = "socks5h://127.0.0.1:1080"
    restart(world, TAPEDECK_PROXY="")  # docker compose passes `${TAPEDECK_PROXY:-}` on as an empty variable
    world.owner.ok("PUT", "/api/proxy", {"url": saved})
    restart(world, TAPEDECK_PROXY="")
    assert config.proxy() == saved
    assert world.owner.ok("GET", "/api/proxy")["locked"] is False
    world.owner.ok("PUT", "/api/proxy", {"url": None})
    assert restart(world) and config.proxy() is None


def test_a_proxy_from_the_environment_cannot_be_changed_here(world):
    outside = "http://10.0.0.1:8080"
    restart(world, TAPEDECK_PROXY=outside)
    for url in ("socks5h://127.0.0.1:1080", None):  # after a restart it would be the outside one again
        status, error = world.owner.refused("PUT", "/api/proxy", {"url": url})
        assert status == 400 and "TAPEDECK_PROXY" in error, "the apps show the server's words only for a 400"
    assert world.owner.ok("GET", "/api/proxy")["locked"] is True
    assert config.proxy() == outside and "PROXY" not in world.file.read_text()


def test_all_of_a_change_or_none_of_it(world, monkeypatch):
    before = world.owner.ok("GET", PATH)
    for bad in ({"name": "New", "sleep": "x"}, {"sleep": "4-5", "colour": "red"}, {"name": "New", "port": 80}, {}):
        assert world.owner.refused("PATCH", PATH, bad)[0] == 400

    def full(*a, **k):
        raise OSError(28, "No space left on device")
    monkeypatch.setattr(config.os, "replace", full)
    status, error = world.owner.refused("PATCH", PATH, {"name": "New", "sleep": "4-5"})
    assert status >= 400 and "settings file" in error
    assert world.owner.ok("GET", PATH) == before and said(world) == []


def test_what_people_may_do_is_the_rule_for_everyone_without_one_of_their_own(world):
    world.owner.ok("PATCH", "/api/admin/users/sara", {"may": {"import": True}})
    got = world.ali.ok("PATCH", PATH, {"people": {"import": False, "social": False}})
    assert got["people"] == {"download": True, "import": False, "social": False}
    assert world.sara.ok("GET", "/api/whoami")["may"] == {"download": True, "import": True, "social": False}
    assert world.sara.refused("GET", "/api/jams")[0] == 403
    assert world.ali.ok("GET", "/api/whoami")["may"] == EVERYTHING, "never an admin"
    world.owner.ok("POST", "/api/admin/users", {"username": "bob", "password": "long-enough"})
    bob = world.owner.ok("GET", "/api/admin/users/bob")
    assert bob["may"] == got["people"] and set(bob["may_set"].values()) == {None}
    assert said(world)[1:3] == ["Omar stopped people from using jams and sharing", "Omar stopped people from importing playlists"]
    for bad in ({}, {"import": None}, {"import": "yes"}, {"fly": True}, [], None):
        assert world.owner.refused("PATCH", PATH, {"people": bad})[0] == 400
    assert restart(world).owner.ok("PATCH", PATH, {"people": {"social": True}})["people"] == {
        "download": True, "import": False, "social": True}
    assert said(world)[0] == "owner lets people use jams and sharing"


# ---- the music folder ----------------------------------------------------------------------------
def test_a_new_music_folder_is_where_the_next_download_goes(world, monkeypatch):
    new = world.tmp / "New Drive" / "Músic"
    new.mkdir(parents=True)
    (world.music / "old.m4a").write_bytes(b"x")
    got = world.owner.ok("PATCH", PATH, {"library": f"{new}/"})
    assert (got["library"], got["library_ok"]) == (str(new.resolve()), True)
    assert list(new.iterdir()) == [], "nothing is left of the check"
    assert (world.music / "old.m4a").exists() and not (new / "old.m4a").exists(), "files are never moved"
    roots = []

    def fetch(meta, video_id, root):
        roots.append(root)
        path = root / f"{video_id}.m4a"
        path.write_bytes(b"x")
        return path, True
    monkeypatch.setattr(service, "download", fetch)
    monkeypatch.setattr(service, "_ensure_worker", lambda: None)
    world.owner.ok("POST", "/api/downloads", {"items": [{"video_id": "a" * 11}]})
    service._jobs.put((None, None))
    worker = threading.Thread(target=service._work)  # another thread, as in the running server
    worker.start()
    worker.join(20)
    assert roots == [new.resolve()]
    assert world.owner.ok("GET", "/api/admin/overview")["storage"]["library_path"] == str(new.resolve())
    assert said(world) == [f"owner set the music folder to {new.resolve()}"]
    assert restart(world).owner.ok("GET", PATH)["library"] == str(new.resolve())


def test_the_dashboard_measures_the_new_folder_not_the_old_one(world):
    def storage():
        for _ in range(100):
            s = world.owner.ok("GET", "/api/admin/overview")["storage"]
            if not s["measuring"]:
                return s
            time.sleep(0.05)
    (world.music / "one.m4a").write_bytes(b"x")
    assert storage()["library_files"] == 1
    (world.tmp / "empty").mkdir()
    world.owner.ok("PATCH", PATH, {"library": str(world.tmp / "empty")})
    assert storage()["library_files"] == 0


def test_only_the_owner_chooses_the_music_folder(world):
    (world.tmp / "other").mkdir()
    for body in ({"library": str(world.tmp / "other")}, {"name": "New", "library": str(world.tmp / "other")}):
        status, error = world.ali.refused("PATCH", PATH, body)
        assert status == 403 and "owner" in error
    assert world.ali.ok("GET", PATH)["name"] == "Tapedeck"


def test_a_folder_that_is_no_place_for_music_is_refused(world, monkeypatch):
    home = world.tmp / "home"
    for d in ("home/.ssh", "data/inside", "around/data"):
        (world.tmp / d).mkdir(parents=True, exist_ok=True)
    monkeypatch.setattr(Path, "home", lambda: home)
    file, closed, link = world.tmp / "a file", world.tmp / "closed", world.tmp / "link"
    file.write_text("x")
    closed.mkdir(mode=0o500)
    link.symlink_to("/etc")
    bad = ["music", "~/music", "", "  ", ".", "/", "/etc", "/usr/local", "/usr/../etc", "/bin", "/dev", "/var", "/nowhere/at/all",
           f"{world.music}\nTAPEDECK_ON_STREAM_BLOCKED=touch /tmp/x", f"{world.music}\0", "/" + "x" * 5000, 5, None, True, ["/"],
           *map(str, (file, closed, link, world.tmp / "data", world.tmp / "data" / "inside", world.tmp, world.tmp / "config",
                      home, home / ".ssh"))]
    if sys.platform == "darwin":
        bad += ["/System/Library", "/Library", "/SYSTEM/library", "/private/etc", "/Applications", "/Users", "/Volumes"]
    for path in bad:
        status, error = world.owner.refused("PATCH", PATH, {"library": path})
        assert status == 400 and error, path
    assert world.owner.ok("GET", PATH)["library"] == str(world.music.resolve())
    assert "BLOCKED" not in world.file.read_text() and list((world.tmp / "data" / "inside").iterdir()) == []


@pytest.mark.parametrize(("system", "status"), [("darwin", 400), ("linux", 200)])
def test_a_library_folder_at_home_is_the_systems_only_on_a_mac(world, monkeypatch, system, status):
    from tapedeck import settings
    (world.tmp / "home" / "Library").mkdir(parents=True)
    monkeypatch.setattr(Path, "home", lambda: world.tmp / "home")
    monkeypatch.setattr(settings, "MAC", system == "darwin")
    assert world.owner("PATCH", PATH, {"library": str(world.tmp / "home" / "Library")}).status_code == status


def test_a_drive_that_hangs_does_not_hang_the_settings(world, monkeypatch):
    back = threading.Event()
    real = settings._in_time
    monkeypatch.setattr(settings, "_in_time", lambda look: real(look, 0.2))
    monkeypatch.setattr(settings, "_real_folder", lambda value: back.wait(30))
    monkeypatch.setattr(config, "library", lambda: back.wait(30))
    try:
        assert world.owner.refused("PATCH", PATH, {"library": str(world.tmp)}) == (400, "That folder does not answer. Check that its drive is connected")
        world.owner.ok("PATCH", PATH, {"name": "Still here"})
        s = world.owner.ok("GET", PATH)
        assert (s["name"], s["library"], s["library_ok"]) == ("Still here", str(world.music), False)
    finally:
        back.set()


@pytest.mark.parametrize("path, folder", [("/api/admin/overview", lambda o: o["storage"]["library_path"]), ("/api/status", lambda s: s["library"])])
def test_a_drive_that_hangs_does_not_hang_the_dashboard_or_the_status(world, monkeypatch, path, folder):
    back = threading.Event()

    def library():
        back.wait(60)
        raise OSError("the drive is gone")  # with an answer, the look would go on and open the next test's database

    monkeypatch.setattr(config, "library", library)
    late = threading.Timer(20, back.set)
    late.start()
    try:
        assert folder(world.owner.ok("GET", path)) == str(world.music)
        assert not back.is_set(), "it answered only when the drive did"
    finally:
        late.cancel()
        back.set()


def test_a_settings_file_that_is_a_link_stays_one(world):
    shared = world.tmp / "shared"
    shared.mkdir()
    shared.chmod(0o755)
    kept = shared / "kept"
    world.file.rename(kept)
    world.file.symlink_to(kept)
    world.owner.ok("PATCH", PATH, {"sleep": "5-6"})
    assert world.file.is_symlink() and "TAPEDECK_SLEEP=5-6" in kept.read_text()
    assert (shared.stat().st_mode & 0o777, kept.stat().st_mode & 0o777) == (0o755, 0o600), "only Tapedeck's own folder is closed"


def test_a_music_folder_from_the_environment_stays(world, monkeypatch):
    (world.tmp / "other").mkdir()
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(world.tmp / "other"))
    assert world.owner.ok("GET", PATH)["library_locked"] is True
    status, error = world.owner.refused("PATCH", PATH, {"library": str(world.music)})
    assert status == 409 and "TAPEDECK_LIBRARY" in error


def test_a_folder_that_is_gone_shows_as_not_ok(world):
    world.music.rmdir()
    got = world.owner.ok("GET", PATH)
    assert (got["library"], got["library_ok"]) == (str(world.music.resolve()), False)


# ---- Navidrome -----------------------------------------------------------------------------------
class FakeNavidrome(http.server.ThreadingHTTPServer):
    """A real server on this computer that answers like Navidrome's Subsonic API and keeps every request it got."""

    def __init__(self, password=SECRET):
        self.asked, self.reply = [], None
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                url = urlsplit(self.path)
                q = {k: v[0] for k, v in parse_qs(url.query).items()}
                outer.asked.append((url.path, q))
                good = hashlib.md5((password + q.get("s", "")).encode()).hexdigest() == q.get("t") and q.get("u") == "ak"
                body = outer.reply or json.dumps({"subsonic-response": {
                    "status": "ok", "serverVersion": "0.58.0 (abc)", "scanStatus": {"count": 7}} if good else {
                    "status": "failed", "error": {"code": 40, "message": "Wrong username or password"}}}).encode()
                self.send_response(200)
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *a):
                pass
        super().__init__(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server_port}"
        threading.Thread(target=self.serve_forever, daemon=True).start()


@pytest.fixture
def navidrome():
    s = FakeNavidrome()
    yield s
    s.shutdown()
    s.server_close()


@pytest.fixture
def stranger():
    """Another address, which must never hear of the saved password."""
    s = FakeNavidrome("something else")
    yield s
    s.shutdown()
    s.server_close()


def test_navidrome_is_used_at_once_and_its_password_never_comes_back(world, navidrome, caplog):
    caplog.set_level("DEBUG")
    assert world.owner.ok("POST", "/api/admin/library/scan")["navidrome"] == "not_configured"
    r = world.ali("PATCH", PATH, {"navidrome": {"url": f"{navidrome.url}/", "user": "ak", "password": SECRET}})
    assert r.status_code == 200, r.text
    assert r.json()["navidrome"] == {"url": navidrome.url, "user": "ak", "has_password": True, "locked": False}
    assert world.owner.ok("GET", "/api/status")["navidrome"] is True
    assert world.owner.ok("POST", "/api/admin/library/scan")["navidrome"] == "started"
    assert "/rest/startScan" in [path for path, _ in navidrome.asked]
    restart(world)
    assert world.owner.ok("POST", "/api/admin/library/scan")["navidrome"] == "started"
    everything = r.text + "".join(world.owner("GET", p).text for p in (
        PATH, "/api/admin/activity", "/api/admin/overview", "/api/status", "/api/export")) + caplog.text
    assert SECRET not in everything and "Omar changed the Navidrome sign-in" in said(world)
    assert world.file.stat().st_mode & 0o777 == 0o600
    db = b"".join(p.read_bytes() for p in (world.tmp / "data").glob("tapedeck.db*"))
    assert SECRET.encode() not in db, "it is kept where the server already keeps such secrets, and only there"


def test_testing_says_whether_it_works_and_saves_nothing(world, navidrome):
    def test(**body):
        return world.ali.ok("POST", f"{PATH}/navidrome/test", body)
    good = {"url": navidrome.url, "user": "ak", "password": SECRET}
    got = test(**good)
    assert set(got) == {"ok", "detail"} and got["ok"] is True and "0.58.0" in got["detail"]
    wrong = test(**{**good, "password": "nope"})
    assert wrong["ok"] is False and "Wrong username or password" in wrong["detail"]
    for reply in (b"<html>hello", b"[]", b'{"subsonic-response": 5}', b"\xff\xfe"):
        navidrome.reply = reply
        got = test(**good)
        assert got["ok"] is False and "hello" not in got["detail"]
    got = test(**{**good, "url": "http://127.0.0.1:1"})
    assert got["ok"] is False and "127.0.0.1" not in got["detail"]
    assert world.owner.ok("GET", PATH)["navidrome"]["url"] is None and said(world) == []


def test_the_saved_password_is_only_ever_sent_to_the_saved_address(world, navidrome, stranger):
    world.owner.ok("PATCH", PATH, {"navidrome": {"url": navidrome.url, "user": "ak", "password": SECRET}})
    assert world.ali.ok("POST", f"{PATH}/navidrome/test", {"url": f"{navidrome.url}/", "user": "ak"})["ok"] is True
    assert world.ali.ok("POST", f"{PATH}/navidrome/test", {})["ok"] is True, "nothing given: the saved one"
    for body in ({"url": stranger.url, "user": "ak"}, {"url": stranger.url}, {"url": stranger.url, "password": ""},
                 {"url": stranger.url, "password": None}, {"url": f"{navidrome.url}/elsewhere"}):
        status, error = world.ali.refused("POST", f"{PATH}/navidrome/test", body)
        assert status == 400 and "password" in error
        # saving it would send the password there with the next scan
        assert world.ali.refused("PATCH", PATH, {"navidrome": body})[0] == 400
    assert stranger.asked == [] and world.owner.ok("GET", PATH)["navidrome"]["url"] == navidrome.url
    assert world.owner.ok("PATCH", PATH, {"navidrome": {"user": "sam"}})["navidrome"]["user"] == "sam", "same address"


def test_navidrome_can_be_turned_off(world, navidrome):
    world.owner.ok("PATCH", PATH, {"navidrome": {"url": navidrome.url, "user": "ak", "password": SECRET}})
    got = world.owner.ok("PATCH", PATH, {"navidrome": {"url": ""}})
    assert got["navidrome"] == {"url": None, "user": None, "has_password": False, "locked": False}
    assert world.owner.ok("POST", "/api/admin/library/scan")["navidrome"] == "not_configured"
    assert "NAVIDROME" not in world.file.read_text() and said(world)[1] == "owner turned Navidrome off"


@pytest.mark.parametrize("bad", [
    None, [], "x", {}, {"url": 5}, {"url": "navidrome.local"}, {"url": "ftp://x"}, {"url": "file:///etc/passwd"},
    {"url": "http://"}, {"url": "http://me:pw@host"}, {"url": "http://host/?a=b"}, {"url": "http://host/#x"},
    {"url": "http://ho st"}, {"url": "http://host:99999"}, {"url": "http://host\nTAPEDECK_ON_STREAM_BLOCKED=x"},
    {"url": "http://host X=1"}, {"user": ""}, {"user": "a\nb"}, {"user": 5}, {"password": 5},
    {"password": "x\nTAPEDECK_ON_STREAM_BLOCKED=touch /tmp/x"}, {"password": "x\x85Y=1"}, {"password": "a\0b"}, {"token": "x"}])
def test_a_navidrome_that_makes_no_sense_is_refused(world, bad):
    base = {"url": "http://navidrome.example", "user": "ak", "password": "pw"}
    full = {**base, **bad} if isinstance(bad, dict) and bad else bad
    before = world.file.read_text()
    for method, path, body in (("PATCH", PATH, {"navidrome": full}), ("POST", f"{PATH}/navidrome/test", full)):
        if method == "POST" and not full:
            continue  # no body: the saved one, and there is none
        assert world.owner.refused(method, path, body)[0] == 400, body
    assert world.file.read_text() == before


@pytest.mark.parametrize("odd", ['"quoted"', "'", " spaces around ", "#hash=and = signs", "pässwörd $HOME `x` \\n", '"'])
def test_an_odd_password_is_the_same_after_a_restart(world, odd):
    server = FakeNavidrome(odd)
    try:
        world.owner.ok("PATCH", PATH, {"navidrome": {"url": server.url, "user": "ak", "password": odd}})
        assert restart(world).owner.ok("POST", f"{PATH}/navidrome/test", {})["ok"] is True
    finally:
        server.shutdown()
        server.server_close()


def test_a_navidrome_from_the_environment_is_locked_whole(world, navidrome, monkeypatch):
    monkeypatch.setenv("NAVIDROME_PASSWORD", SECRET)
    assert world.owner.ok("GET", PATH)["navidrome"]["locked"] is True
    status, error = world.owner.refused("PATCH", PATH, {"navidrome": {"url": navidrome.url, "user": "ak", "password": "x"}})
    assert status == 409 and "NAVIDROME_PASSWORD" in error


def test_a_change_never_mixes_the_new_address_with_the_old_password(world, navidrome, stranger, monkeypatch):
    """A scan in another thread, right in the middle of the change, sends one whole sign-in or the other."""
    from tapedeck import navidrome as client
    world.owner.ok("PATCH", PATH, {"navidrome": {"url": navidrome.url, "user": "ak", "password": SECRET}})
    outcome, scans = [], []

    def scan():
        try:
            client.call("ping")
            outcome.append("signed in")
        except RuntimeError as e:
            outcome.append(str(e))

    class Slow(dict):
        def __setitem__(self, key, value):
            super().__setitem__(key, value)
            if key == "NAVIDROME_URL":
                scans.append(threading.Thread(target=scan))
                scans[0].start()
                scans[0].join(0.5)
    with monkeypatch.context() as m:
        m.setattr(config.os, "environ", Slow(os.environ))
        world.owner.ok("PATCH", PATH, {"navidrome": {"url": stranger.url, "user": "ak", "password": "something else"}})
        scans[0].join(10)
    assert outcome == ["signed in"]
