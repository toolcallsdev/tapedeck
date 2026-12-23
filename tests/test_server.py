import json
import time

import pytest
from starlette.testclient import TestClient

from tapedeck.library import Log
from tapedeck.server import create_app

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"


@pytest.fixture
def client(deck_env, tmp_path):
    app = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)
    with TestClient(app, client=("192.168.1.20", 50000)) as c:  # a browser on the home network
        yield c


def h(tok):
    return {"Authorization": f"Bearer {tok}"}


def test_health_is_open_everything_else_needs_a_token(client):
    assert client.get("/api/health").json()["name"] == "tapedeck"
    assert client.get("/api/feed").status_code == 401
    assert client.get("/api/feed", headers=h("nope-nope-nope-nope")).status_code == 401
    assert client.get("/api/whoami", headers=h(OWNER)).json()["scope"] == "owner"
    assert client.get(f"/api/whoami?t={AGENT}").json()["scope"] == "agent"  # media players can't send headers
    assert client.post("/mcp", json={}).status_code == 401


def test_agent_cannot_touch_privacy_history_events_or_undo(client):
    assert client.get("/api/private", headers=h(AGENT)).status_code == 403
    assert client.post("/api/private", headers=h(AGENT), json={"kind": "artist", "key": "x"}).status_code == 403
    assert client.get("/api/history", headers=h(AGENT)).status_code == 403
    ev = {"track": {"video_id": "aaaaaaaaaaa", "title": "t"}, "event": "like"}
    assert client.post("/api/events", headers=h(AGENT), json=ev).status_code == 403
    assert client.post("/api/jobs/1/undo", headers=h(AGENT)).status_code == 403
    assert client.post("/api/events", headers=h(OWNER), json=ev).status_code == 200


def _report(client, song, event, **when):
    track = {"video_id": song, "title": song, "artists": ["Band"], "duration": 240}
    assert client.post("/api/events", headers=h(OWNER), json={"track": track, "event": event, **when}).status_code == 200


def test_listens_that_waited_in_an_app_keep_the_time_they_happened(client):
    """The iPhone app plays downloaded songs without a connection and hands everything in within a second once it has one."""
    songs, start = [f"flightsong{n}" for n in range(5)], time.time() - 2 * 86400
    for n, song in enumerate(songs):
        _report(client, song, "play", at=start + n * 240)
        _report(client, song, "finish", at=start + n * 240 + 216)
    past = client.get("/api/history", headers=h(OWNER)).json()
    assert [(e["video_id"], e["event"]) for e in past] == [(s, e) for s in reversed(songs) for e in ("finish", "play")]
    assert past[-1]["ts"] == start and past[0]["ts"] == start + 4 * 240 + 216
    assert client.get("/api/profile", headers=h(OWNER)).json()["stats"]["minutes_week"] == 20
    assert client.get("/api/recap?period=week", headers=h(OWNER)).json()["minutes"] == 20

    def playing():
        return client.get("/api/admin/now-playing", headers=h(OWNER)).json()["now_playing"]
    assert playing() == [], "that flight is over"
    began = time.time() - 100
    _report(client, "stillplayin", "play", at=began)
    assert [(p["track"]["video_id"], p["started"]) for p in playing()] == [("stillplayin", began)]


@pytest.mark.parametrize("clear", [("DELETE", "/api/history"), ("POST", "/api/privacy/reset-taste")], ids=["clear", "reset taste"])
def test_listens_from_before_the_history_was_cleared_stay_gone(client, clear):
    train = time.time() - 7200
    _report(client, "homeplayed1", "play")
    assert client.request(*clear, headers=h(OWNER)).status_code == 200
    _report(client, "trainsong01", "play", at=train)  # what the phone still had, sent when its app is opened next
    _report(client, "trainsong01", "finish", at=train + 180)
    assert client.get("/api/history", headers=h(OWNER)).json() == []
    assert client.get("/api/recap?period=week", headers=h(OWNER)).json()["plays"] == 0
    # A like is an opinion, which clearing keeps, and what is played after the clear counts.
    _report(client, "trainliked1", "like", at=train)
    _report(client, "latersong01", "play")
    _report(client, "latersong02", "play", at=time.time())
    assert [t["video_id"] for t in client.get("/api/likes", headers=h(OWNER)).json()] == ["trainliked1"]
    assert {e["video_id"] for e in client.get("/api/history", headers=h(OWNER)).json() if e["event"] == "play"} == {
        "latersong01", "latersong02"}


def test_a_time_that_cannot_be_right_counts_as_now(client):
    before = time.time()
    for at in (before + 3600, 0, -5, before * 1000, 10**400, True, "yesterday", [before], None):
        _report(client, "aaaaaaaaaaa", "play", at=at)
    times = [e["ts"] for e in client.get("/api/history", headers=h(OWNER)).json()]
    assert len(times) == 9 and all(before <= t <= time.time() for t in times)


def test_private_artist_vanishes_from_agent_library_but_not_owner(client, tmp_path):
    log = Log()
    job = log.new_job(label="x")
    for vid, artist in (("aaaaaaaaaaa", "Private Person"), ("bbbbbbbbbbb", "Public Person")):
        log.add(job, vid, None, tmp_path / f"{vid}.m4a", {"title": f"song {vid}", "artist": artist, "album": "A"})
    rule = client.post("/api/private", headers=h(OWNER), json={"kind": "artist", "key": "Private Person"}).json()
    agent_lib = client.get("/api/library", headers=h(AGENT)).json()
    assert [r["video_id"] for r in agent_lib] == ["bbbbbbbbbbb"]
    assert "path" not in agent_lib[0]
    owner_lib = client.get("/api/library", headers=h(OWNER)).json()
    assert {r["video_id"] for r in owner_lib} == {"aaaaaaaaaaa", "bbbbbbbbbbb"} and "path" in owner_lib[0]
    # catalog search still returns the private artist's song (an empty search would leak), with no owned mark
    hits = client.get("/api/search?q=x", headers=h(AGENT)).json()
    assert [t["video_id"] for t in hits] == ["searchAAAAA", "searchBBBBB"]
    assert client.delete(f"/api/private/{rule['id']}", headers=h(OWNER)).json() == {"ok": True}
    assert len(client.get("/api/library", headers=h(AGENT)).json()) == 2


def test_cover_proxy_only_fetches_google_image_hosts(client):
    r = client.get("/api/cover?u=http://169.254.169.254/latest", headers=h(OWNER))
    assert r.status_code == 400


def test_bad_ids_are_400_not_500(client):
    assert client.get("/api/stream/../../etc", headers=h(OWNER)).status_code in (400, 404)
    assert client.get("/api/radio/short", headers=h(OWNER)).status_code == 400
    assert client.post("/api/downloads", headers=h(OWNER), json={"items": [{"video_id": "bad"}]}).status_code == 400


def _mcp(client, method, params=None, tok=AGENT, rid=1):
    r = client.post("/mcp", headers={**h(tok), "Accept": "application/json, text/event-stream",
                                     "Content-Type": "application/json", "MCP-Protocol-Version": "2025-06-18"},
                    json={"jsonrpc": "2.0", "id": rid, "method": method, "params": params or {}})
    assert r.status_code == 200, r.text
    return r.json()


def test_mcp_lists_tools_and_runs_them_in_agent_scope(client, tmp_path):
    init = _mcp(client, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                       "clientInfo": {"name": "test", "version": "0"}})
    assert init["result"]["serverInfo"]["name"] == "tapedeck"
    names = {t["name"] for t in _mcp(client, "tools/list", rid=2)["result"]["tools"]}
    assert {"search_music", "genius_feed", "library", "download", "taste"} <= names
    assert not names & {"private", "rules", "history", "undo", "event"}
    log = Log()
    job = log.new_job(label="x")
    log.add(job, "aaaaaaaaaaa", None, tmp_path / "a.m4a", {"title": "s", "artist": "Private Person"})
    client.post("/api/private", headers=h(OWNER), json={"kind": "artist", "key": "Private Person"})
    # even with the OWNER token, /mcp is agent scope
    res = _mcp(client, "tools/call", {"name": "library", "arguments": {}}, tok=OWNER, rid=3)["result"]
    payload = res.get("structuredContent") or json.loads(res["content"][0]["text"])
    rows = payload.get("result", payload) if isinstance(payload, dict) else payload
    assert rows == []


def test_an_agent_is_told_why_a_tool_was_refused(client, tmp_path, monkeypatch):
    def told(tool, **arguments):
        res = _mcp(client, "tools/call", {"name": tool, "arguments": arguments})["result"]
        assert res["isError"] is True
        return res["content"][0]["text"]

    assert "empty search" in told("search_music", query=" ")
    log = Log()
    job = log.new_job(label="x", actor="agent")
    assert f"job {job} is still running; undo it when it has finished" in told("undo_download", job_id=job)
    # what the system says can name a file, and an agent sees no paths
    log.add(job, "aaaaaaaaaaa", None, tmp_path / "a.m4a", {"title": "s", "artist": "Someone"})
    log.update_job(job, status="done")
    monkeypatch.setattr("pathlib.Path.unlink", lambda self, **kw: (_ for _ in ()).throw(PermissionError(1, "Not permitted", str(self))))
    assert told("undo_download", job_id=job) == "Error executing tool undo_download"
    client.put("/api/permissions", headers=h(OWNER), json={"feed": False})
    assert "the owner has turned off agent access to your feed" in told("genius_feed")


@pytest.mark.parametrize("path", ["/mcp", "/mcp/", "/mcp-other"])
def test_the_agent_addresses_need_a_token(client, path):
    r = client.post(path, headers={"Accept": "application/json, text/event-stream", "MCP-Protocol-Version": "2025-06-18"},
                    json={"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})
    assert r.status_code == 401, r.text[:200]


# ---- first-run setup (only the Docker image turns it on, with TAPEDECK_SETUP=open) ----------------------
# Setup also needs the one-time code the server prints in its log at start, so a stranger who reaches a fresh install
# (through a reverse proxy every visitor looks local) can't claim it.
def _open_setup(monkeypatch) -> str:
    from tapedeck.server import setup_code
    monkeypatch.setenv("TAPEDECK_SETUP", "open")
    return setup_code()


def _claim(client, code, username="me", password="secret123"):
    return client.post("/api/setup", json={"username": username, "password": password, "code": code})


def test_setup_is_closed_unless_the_server_was_started_with_it(client, monkeypatch):
    from tapedeck.server import setup_code
    monkeypatch.delenv("TAPEDECK_SETUP", raising=False)
    assert setup_code() is None
    assert client.get("/api/setup").json() == {"needed": False}
    assert _claim(client, "ANY-CODE").status_code == 409
    assert client.post("/api/login", json={"username": "me", "password": "secret123"}).status_code == 401


def test_setup_needs_the_code_from_the_log(client, monkeypatch):
    code = _open_setup(monkeypatch)
    assert client.get("/api/setup").json() == {"needed": True}
    assert client.post("/api/setup", json={"username": "me", "password": "secret123"}).status_code == 403  # no code
    assert _claim(client, "AAAA-BBBB-CCCC").status_code == 403  # wrong code
    assert _claim(client, 12345).status_code == 403  # not even a string
    assert client.get("/api/setup").json() == {"needed": True}  # nothing was created
    assert client.post("/api/login", json={"username": "me", "password": "secret123"}).status_code == 401
    assert _claim(client, code, password="short").status_code == 400
    # typed with spaces and in lower case still works
    r = _claim(client, " " + code.lower().replace("-", " ") + " ", username="Me")
    assert r.status_code == 200, r.text
    who = client.get("/api/whoami", headers=h(r.json()["token"])).json()
    assert (who["scope"], who["account"], who["username"]) == ("owner", "owner", "me")


def test_the_right_code_creates_the_owner_once_and_is_then_deleted(client, monkeypatch):
    from tapedeck import config
    code = _open_setup(monkeypatch)
    path = config.data_dir() / "setup-code"
    assert path.exists() and (path.stat().st_mode & 0o777) == 0o600
    assert _claim(client, code).status_code == 200
    assert not path.exists()  # used once, then gone
    assert client.get("/api/setup").json() == {"needed": False}
    assert _claim(client, code, username="evil", password="secret999").status_code == 409
    assert client.post("/api/login", json={"username": "me", "password": "secret123"}).status_code == 200
    assert client.post("/api/login", json={"username": "evil", "password": "secret999"}).status_code == 401


def test_the_code_survives_a_restart_and_is_printed_each_start(deck_env, monkeypatch, capsys):
    from tapedeck.server import announce_setup_code, setup_code
    monkeypatch.setenv("TAPEDECK_SETUP", "open")
    first = announce_setup_code()
    assert first and f"First-run setup code: {first}" in capsys.readouterr().err
    assert announce_setup_code() == first == setup_code()  # same code until it is used
    assert f"First-run setup code: {first}" in capsys.readouterr().err


def test_no_code_is_made_once_the_owner_has_a_login(deck_env, monkeypatch, capsys):
    from tapedeck import config
    from tapedeck.server import announce_setup_code
    from tapedeck.store import Store
    monkeypatch.setenv("TAPEDECK_SETUP", "open")
    leftover = config.data_dir() / "setup-code"
    leftover.write_text("OLDC-ODEX-XXXX")
    Store().set_login("owner", "boss", "secret123")
    assert announce_setup_code() is None
    assert not leftover.exists()  # a stale code from before is cleaned up
    assert "setup code" not in capsys.readouterr().err


def test_without_a_code_file_setup_creates_nothing(client, monkeypatch):
    from tapedeck import config
    code = _open_setup(monkeypatch)
    (config.data_dir() / "setup-code").unlink()  # removed by hand, or the server never started
    assert _claim(client, code).status_code == 403
    assert _claim(client, "").status_code == 403
    assert client.get("/api/setup").json() == {"needed": True}


def test_an_unwritable_code_file_does_not_stop_the_server(deck_env, monkeypatch, capsys):
    from tapedeck import config
    from tapedeck.server import announce_setup_code
    monkeypatch.setenv("TAPEDECK_SETUP", "open")
    (config.data_dir() / "setup-code").mkdir()  # a folder in the way
    assert announce_setup_code() is None
    assert "could not be saved" in capsys.readouterr().err


def test_setup_stays_closed_when_the_owner_already_has_a_login(client, monkeypatch):
    from tapedeck.store import Store
    Store().set_login("owner", "boss", "secret123")
    monkeypatch.setenv("TAPEDECK_SETUP", "open")
    assert client.get("/api/setup").json() == {"needed": False}
    assert _claim(client, "ANY-CODE", username="boss", password="other999").status_code == 409
    assert client.post("/api/login", json={"username": "boss", "password": "secret123"}).status_code == 200


def test_setup_is_only_offered_on_the_home_network(deck_env, monkeypatch):
    code = _open_setup(monkeypatch)
    app = lambda: create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)  # one app per client
    with TestClient(app(), client=("8.8.8.8", 50000)) as outside:
        assert outside.get("/api/setup").json() == {"needed": False}
        assert _claim(outside, code, username="evil").status_code == 403  # even with the right code
    with TestClient(app(), client=("100.101.102.103", 50000)) as tailnet:  # Tailscale counts as home
        assert tailnet.get("/api/setup").json() == {"needed": True}


def test_wrong_codes_never_lock_out_the_right_one_or_sign_in(client, monkeypatch):
    from collections import OrderedDict

    from tapedeck import server
    code = _open_setup(monkeypatch)
    monkeypatch.setattr(server, "_login_fails", OrderedDict())
    for _ in range(server.LOGIN_MAX_FAILS * 2):  # a stranger behind the same proxy guessing
        assert _claim(client, "AAAA-BBBB-CCCC", username="evil").status_code == 403
    assert not any(server._login_fails.values())  # sign-in limits untouched
    assert _claim(client, code).status_code == 200  # the owner still gets in


def test_setup_rejects_missing_fields_and_only_one_of_two_racing_claims_wins(client, monkeypatch):
    from concurrent.futures import ThreadPoolExecutor
    code = _open_setup(monkeypatch)
    assert client.post("/api/setup", json={"username": "me", "code": code}).status_code == 400
    assert client.post("/api/setup", json={"username": 5, "password": "secret123", "code": code}).status_code == 400
    with ThreadPoolExecutor(2) as pool:
        codes = sorted(pool.map(lambda i: _claim(client, code, username=f"user{i}").status_code, range(2)))
    assert codes == [200, 409]


@pytest.mark.parametrize("rule", [
    {"kind": "song", "key": "aaaaaaaaaaa"},
    {"kind": "artist", "key": "Güest"},
    {"kind": "artist", "key": "Previous name", "ref": "UCguest"},
    {"kind": "album", "key": "MPREsecret"},
    {"kind": "album", "key": "OtherEdition", "ref": "Hidden album!"},
])
def test_private_check_is_owner_only_and_applies_every_credit(client, monkeypatch, rule):
    from tapedeck import service
    from tapedeck.ytm import YTM

    class Catalog:
        def get_watch_playlist(self, videoId, limit):
            return {"tracks": [{"videoId": videoId, "title": "First song",
                                "artists": [{"name": "Public", "id": "UCpublic"}, {"name": "Guest", "id": "UCguest"}],
                                "album": {"name": "Hidden Album", "id": "MPREsecret"}}]}

    ytm = YTM(gap=0)
    ytm.api = Catalog()
    monkeypatch.setattr(service, "_ytm", ytm)
    url = "/api/private/check?video_id=aaaaaaaaaaa"
    assert client.get(url).status_code == 401
    assert client.get(url, headers=h(AGENT)).status_code == 403
    assert client.get(url, headers=h(OWNER)).json() == {"private": False}
    assert client.post("/api/private", headers=h(OWNER), json=rule).status_code == 201
    answer = client.get(url, headers=h(OWNER))
    assert answer.json() == {"private": True}
    assert "no-store" in answer.headers["cache-control"]


def test_private_check_fails_closed_on_uncertain_catalog_data(client, monkeypatch):
    from tapedeck import service
    from tapedeck.ytm import YTM

    class Catalog:
        def get_watch_playlist(self, videoId, limit):
            if videoId.startswith("x"):
                raise TimeoutError()
            return {"tracks": [{"videoId": "aaaaaaaaaaa" if videoId.startswith("b") else videoId,
                                "title": "Track", "artists": [] if videoId.startswith("c") else [{"name": "Public"}]}]}

    ytm = YTM(gap=0)
    ytm.api = Catalog()
    monkeypatch.setattr(service, "_ytm", ytm)
    url = "/api/private/check?video_id="
    assert client.get(url + "short", headers=h(OWNER)).status_code == 400
    for letter in "xbc":
        assert client.get(url + letter * 11, headers=h(OWNER)).json() == {"private": True}
    assert client.get(url + "a" * 11, headers=h(OWNER)).json() == {"private": False}
    client.post("/api/private", headers=h(OWNER), json={"kind": "album", "key": "MPREhidden"})
    assert client.get(url + "a" * 11, headers=h(OWNER)).json() == {"private": True}


# ---- QR pairing: a signed-in device shows a one-time code; a phone claims it for its own session -------------------
def _signed_in(client, account, username, password="secret123"):
    from tapedeck.store import Store
    store = Store()
    if account != "owner":
        store.add_account(account)
    store.set_login(account, username, password)
    r = client.post("/api/login", json={"username": username, "password": password})
    assert r.status_code == 200, r.text
    return r.json()["token"]


def _pair(client, tok):
    r = client.post("/api/pair", headers=h(tok))
    assert r.status_code == 200, r.text
    return r.json()


def _claim_pair(client, code):
    return client.post("/api/pair/claim", json={"code": code})


def test_pairing_code_signs_a_phone_in_to_the_same_account(client, deck_env, tmp_path):
    tok = _signed_in(client, "owner", "boss")
    made = _pair(client, tok)
    assert set(made) == {"code", "expires_in", "expires_at"} and len(made["code"]) == 12
    assert 60 <= made["expires_in"] <= 600
    # Only the hash is kept: the table holds the code's hash, and the plaintext is in no database file. New rows sit in
    # the WAL file before a checkpoint, so all three files are read.
    from tapedeck.store import Store, _hash
    assert [r[0] for r in Store().db.execute("SELECT code_sha256 FROM pair_codes")] == [_hash(made["code"])]
    for name in ("tapedeck.db", "tapedeck.db-wal", "tapedeck.db-shm"):
        f = tmp_path / "data" / name
        assert not f.exists() or made["code"].encode() not in f.read_bytes(), name
    r = _claim_pair(client, f"{made['code'][:4].lower()}-{made['code'][4:8]}-{made['code'][8:]}")  # typed by hand
    assert r.status_code == 200, r.text
    phone = r.json()
    assert phone["token"] != tok and (phone["account"], phone["username"]) == ("owner", "boss")
    who = client.get("/api/whoami", headers=h(phone["token"])).json()
    assert (who["scope"], who["account"], who["username"]) == ("owner", "owner", "boss")
    assert client.get("/api/whoami", headers=h(tok)).status_code == 200  # the device that showed the code stays in
    # the env owner token can show a code too; the phone gets a session of its own, never the env token
    by_env = _claim_pair(client, _pair(client, OWNER)["code"]).json()
    assert by_env["token"] != OWNER and client.get("/api/whoami", headers=h(by_env["token"])).json()["account"] == "owner"


def test_a_pairing_code_works_only_once(client):
    code = _pair(client, _signed_in(client, "owner", "boss"))["code"]
    assert _claim_pair(client, code).status_code == 200
    second = _claim_pair(client, code)
    assert second.status_code == 401 and "used or expired" in second.json()["error"]


def test_removing_an_account_voids_its_waiting_code(client):
    from tapedeck.store import Store
    Store().add_account("ana")
    Store().set_login("ana", "ana", "secret-pass-1")
    tok = client.post("/api/login", json={"username": "ana", "password": "secret-pass-1"}).json()["token"]
    code = _pair(client, tok)["code"]
    assert Store().remove_account("ana")
    assert _claim_pair(client, code).status_code == 401


def test_two_claims_at_once_let_only_one_in(deck_env):
    import threading

    from tapedeck.store import Store
    Store().new_pair_code("owner", "RACECODE2345", 9e18)
    start, wins, lock = threading.Barrier(8), [], threading.Lock()

    def claim():
        store = Store()  # each thread its own connection, as each request has
        start.wait()
        got = store.claim_pair_code("RACECODE2345", 1.0)
        with lock:
            wins.append(got)

    threads = [threading.Thread(target=claim) for _ in range(8)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert sorted(w for w in wins if w) == ["owner"] and wins.count(None) == 7


def test_an_expired_pairing_code_fails(client, monkeypatch):
    from tapedeck import server
    start = 1_900_000_000.0
    monkeypatch.setattr(server, "_now", lambda: start)
    code = _pair(client, _signed_in(client, "owner", "boss"))["code"]
    monkeypatch.setattr(server, "_now", lambda: start + server.PAIR_TTL + 1)
    assert _claim_pair(client, code).status_code == 401
    monkeypatch.setattr(server, "_now", lambda: start)
    assert _claim_pair(client, code).status_code == 401  # the late try used it up: no second chance


def test_a_wrong_pairing_code_fails_and_counts_like_a_wrong_password(client):
    tok = _signed_in(client, "owner", "boss")
    code = _pair(client, tok)["code"]
    wrong = ("Z" if code[0] != "Z" else "Y") + code[1:]
    assert _claim_pair(client, wrong).status_code == 401
    assert _claim_pair(client, "").status_code == 400
    assert client.post("/api/pair/claim", json={}).status_code == 400
    for _ in range(7):
        assert _claim_pair(client, wrong).status_code == 401
    assert _claim_pair(client, code).status_code == 429  # 8 wrong tries from this address: even the right code waits
    assert client.post("/api/login", json={"username": "boss", "password": "secret123"}).status_code == 429


def test_an_agent_cannot_make_a_pairing_code(client):
    assert client.post("/api/pair", headers=h(AGENT)).status_code == 403
    assert client.post(f"/api/pair?t={AGENT}").status_code == 403
    assert client.post("/api/pair").status_code == 401


def test_a_pairing_code_signs_in_only_to_the_account_that_made_it(client):
    ana, bob = _signed_in(client, "ana", "ana"), _signed_in(client, "bob", "bob")
    ana_code, bob_code = _pair(client, ana)["code"], _pair(client, bob)["code"]
    for code, name in ((bob_code, "bob"), (ana_code, "ana")):
        phone = _claim_pair(client, code).json()
        assert phone["account"] == name
        assert client.get("/api/whoami", headers=h(phone["token"])).json()["account"] == name


def test_a_new_password_or_a_new_code_voids_the_waiting_code(client):
    from tapedeck.store import Store
    tok = _signed_in(client, "owner", "boss")
    old = _pair(client, tok)["code"]
    new = _pair(client, tok)["code"]
    assert _claim_pair(client, old).status_code == 401  # one waiting code per account: the last one shown
    Store().set_login("owner", "boss", "another123")
    assert _claim_pair(client, new).status_code == 401
