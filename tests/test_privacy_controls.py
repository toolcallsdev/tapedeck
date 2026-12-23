"""Behavioral tests for Privacy & Proxy controls (PR 1): visitor reporting toggle/reset,
instant JSON export, safe taste reset, and hot-reloaded proxy configuration."""
import pytest
from starlette.testclient import TestClient

from tapedeck import config, service
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"


@pytest.fixture
def client(deck_env, tmp_path, monkeypatch):
    monkeypatch.setattr(config, "env_path", lambda: tmp_path / "env")
    monkeypatch.delenv("TAPEDECK_PROXY", raising=False)
    app = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)
    with TestClient(app, client=("192.168.1.20", 50000)) as c:
        yield c


def h(tok: str) -> dict[str, str]:
    return {"Authorization": f"Bearer {tok}"}


def _song(vid: str, artist: str = "Public Person") -> dict:
    return {"video_id": vid, "title": "A song", "artists": [artist]}


def test_visitor_reporting_toggle_stops_reporting_and_hides_personal_home_while_keeping_file(client):
    visitor_file = config.data_dir() / "visitor_id"
    visitor_file.write_text("saved-visitor-id")

    # Defaults to ON for owner-admin
    r = client.get("/api/privacy/settings", headers=h(OWNER))
    assert r.status_code == 200
    assert r.json() == {"visitor_reporting": True, "has_visitor_id": True}

    # Agents and household members cannot access admin privacy settings
    assert client.get("/api/privacy/settings", headers=h(AGENT)).status_code == 403
    sara_tok = Store().add_account("zz-sara")
    assert client.get("/api/privacy/settings", headers=h(sara_tok)).status_code == 403
    assert client.put("/api/privacy/settings", headers=h(sara_tok), json={"visitor_reporting": False}).status_code == 403

    # Turning OFF stops play reporting and hides YTM personal_home, while preserving visitor_id file
    r = client.put("/api/privacy/settings", headers=h(OWNER), json={"visitor_reporting": False})
    assert r.status_code == 200
    assert r.json() == {"visitor_reporting": False, "has_visitor_id": True}
    assert visitor_file.exists()

    shelves = client.get("/api/feed", headers=h(OWNER)).json()["shelves"]
    ytm_shelves = [s for s in shelves if s["id"].startswith("ytm-")]
    assert ytm_shelves and all(s["subtitle"] == "From YouTube Music, no account" for s in ytm_shelves)
    assert "mineAAAAAAA" not in {t.get("video_id") for s in ytm_shelves for t in s["items"]}

    client.post("/api/events", headers=h(OWNER), json={"track": _song("quietAAAAAA"), "event": "play"})
    service._visitor_q.join()
    assert service._visitor.reported == []


def test_reset_visitor_id_deletes_file_and_clears_runtime_visitor(client):
    visitor_file = config.data_dir() / "visitor_id"
    visitor_file.write_text("saved-visitor-id")

    assert client.post("/api/privacy/visitor/reset", headers=h(AGENT)).status_code == 403
    sara_tok = Store().add_account("zz-sara")
    assert client.post("/api/privacy/visitor/reset", headers=h(sara_tok)).status_code == 403

    r = client.post("/api/privacy/visitor/reset", headers=h(OWNER))
    assert r.status_code == 200
    assert r.json() == {"visitor_reporting": True, "has_visitor_id": False}
    assert not visitor_file.exists()
    assert service._visitor is None


def test_instant_export_returns_account_data_and_never_leaks_secrets(client):
    owner_store = Store()
    owner_store.set_login("owner", "alice", "super-secret-password-123")
    owner_store.new_session("owner")
    owner_store.set_display_name("Alice")
    owner_store.set_picks([{"artist_id": "UC123", "name": "Picked Artist"}])

    client.post("/api/events", headers=h(OWNER), json={"track": _song("exportAAAAA"), "event": "play"})
    client.post("/api/events", headers=h(OWNER), json={"track": _song("exportAAAAA"), "event": "like"})
    client.post("/api/private", headers=h(OWNER), json={"kind": "artist", "key": "Hidden Artist"})
    pl = client.post("/api/my/playlists", headers=h(OWNER), json={"name": "Night Drive"}).json()
    client.post(f"/api/playlists/{pl['id']}/items", headers=h(OWNER), json={"track": _song("exportAAAAA")})

    # Another account's data must stay isolated
    sara_tok = Store().add_account("zz-sara")
    client.post("/api/events", headers=h(sara_tok), json={"track": _song("saraOnlyAAA", "Sara Artist"), "event": "play"})

    # Agent is blocked
    assert client.get("/api/export", headers=h(AGENT)).status_code == 403

    r = client.get("/api/export", headers=h(OWNER))
    assert r.status_code == 200
    assert 'attachment; filename="tapedeck-export-owner.json"' in r.headers.get("content-disposition", "")
    assert r.headers.get("cache-control") == "no-store"
    raw = r.text
    assert "super-secret-password-123" not in raw
    assert OWNER not in raw
    data = r.json()
    assert data["version"] == 1
    assert data["account"] == "owner"
    assert data["display_name"] == "Alice"
    assert len(data["events"]) == 2
    assert {e["video_id"] for e in data["events"]} == {"exportAAAAA"}
    assert len(data["playlists"]) == 1 and data["playlists"][0]["name"] == "Night Drive"
    assert len(data["playlists"][0]["items"]) == 1
    assert len(data["picks"]) == 1 and data["picks"][0]["name"] == "Picked Artist"
    assert len(data["private_rules"]) == 1

    # Household account exports only its own data and never admin private rules
    rs = client.get("/api/export", headers=h(sara_tok))
    assert rs.status_code == 200
    sdata = rs.json()
    assert sdata["account"] == "zz-sara"
    assert {e["video_id"] for e in sdata["events"]} == {"saraOnlyAAA"}
    assert sdata["private_rules"] == []


def test_reset_taste_wipes_history_dislikes_picks_and_visitor_id_but_keeps_playlists_likes_and_files(client):
    visitor_file = config.data_dir() / "visitor_id"
    visitor_file.write_text("saved-visitor-id")
    lib_file = config.library() / "Artist" / "Album" / "01 Song.m4a"
    lib_file.parent.mkdir(parents=True, exist_ok=True)
    lib_file.write_bytes(b"fake-m4a")

    Store().set_picks([{"artist_id": "UC123", "name": "Picked Artist"}])
    client.post("/api/events", headers=h(OWNER), json={"track": _song("playedAAAAA"), "event": "play"})
    client.post("/api/events", headers=h(OWNER), json={"track": _song("likedAAAAAA"), "event": "like"})
    client.post("/api/events", headers=h(OWNER), json={"track": _song("dislikedAAA"), "event": "dislike"})
    pl = client.post("/api/my/playlists", headers=h(OWNER), json={"name": "Keep Me"}).json()
    client.post(f"/api/playlists/{pl['id']}/items", headers=h(OWNER), json={"track": _song("likedAAAAAA")})

    assert client.post("/api/privacy/reset-taste", headers=h(AGENT)).status_code == 403

    r = client.post("/api/privacy/reset-taste", headers=h(OWNER))
    assert r.status_code == 200
    body = r.json()
    assert body["removed"] >= 2
    assert body["visitor_reset"] is True

    # Wiped: listening history, dislikes, picks, visitor_id
    remaining_events = client.get("/api/history", headers=h(OWNER)).json()
    assert [e["event"] for e in remaining_events] == ["like"]
    assert Store().disliked() == set()
    assert Store().picks() == []
    assert not visitor_file.exists()

    # Preserved: likes, playlists, and downloaded .m4a files on disk
    assert [t["video_id"] for t in client.get("/api/likes", headers=h(OWNER)).json()] == ["likedAAAAAA"]
    pls = client.get("/api/my/playlists", headers=h(OWNER)).json()
    assert len(pls) == 1 and pls[0]["name"] == "Keep Me"
    assert lib_file.exists()


def test_proxy_config_validation_masking_persistence_and_hot_reload(client, tmp_path):
    env_file = tmp_path / "env"
    env_file.write_text("# header\nTAPEDECK_LIBRARY=/srv/music\n")

    # Owner-admin only
    assert client.get("/api/proxy", headers=h(AGENT)).status_code == 403
    sara_tok = Store().add_account("zz-sara")
    assert client.get("/api/proxy", headers=h(sara_tok)).status_code == 403
    assert client.put("/api/proxy", headers=h(sara_tok), json={"url": "http://127.0.0.1:8080"}).status_code == 403

    # Initially unconfigured
    r = client.get("/api/proxy", headers=h(OWNER))
    assert r.status_code == 200
    assert r.json() == {"configured": False, "url": None, "has_password": False, "scheme": None, "locked": False}
    st = client.get("/api/status", headers=h(OWNER)).json()
    assert st["proxy_configured"] is False
    assert st["proxy_url"] is None
    assert "proxy_url" not in client.get("/api/status", headers=h(AGENT)).json()

    # Reject bad schemes / malformed URLs / control chars
    for bad in ("ftp://127.0.0.1:21", "file:///etc/passwd", "not-a-url", "http://127.0.0.1:8080\nEVIL=1", "socks5://"):
        assert client.put("/api/proxy", headers=h(OWNER), json={"url": bad}).status_code == 400

    # Save SOCKS5 proxy with password -> persisted to env (0600), masked in response, hot-reloaded in env
    r = client.put("/api/proxy", headers=h(OWNER), json={"url": "socks5://alice:s3cr3t@127.0.0.1:1080"})
    assert r.status_code == 200
    body = r.json()
    assert body == {
        "configured": True,
        "url": "socks5://alice:••••@127.0.0.1:1080",
        "has_password": True,
        "scheme": "socks5",
    }
    assert "s3cr3t" not in r.text
    assert config.proxy() == "socks5://alice:s3cr3t@127.0.0.1:1080"
    assert "TAPEDECK_LIBRARY=/srv/music" in env_file.read_text()
    assert "TAPEDECK_PROXY=socks5://alice:s3cr3t@127.0.0.1:1080" in env_file.read_text()
    assert oct(env_file.stat().st_mode & 0o777) == "0o600"
    assert client.get("/api/status", headers=h(OWNER)).json()["proxy_configured"] is True

    # Re-saving the masked URL preserves the real password instead of overwriting with dots
    r2 = client.put("/api/proxy", headers=h(OWNER), json={"url": "socks5://alice:••••@127.0.0.1:1080"})
    assert r2.status_code == 200
    assert config.proxy() == "socks5://alice:s3cr3t@127.0.0.1:1080"

    # Clearing removes TAPEDECK_PROXY from env file and os.environ
    r3 = client.put("/api/proxy", headers=h(OWNER), json={"url": ""})
    assert r3.status_code == 200
    assert r3.json() == {"configured": False, "url": None, "has_password": False, "scheme": None}
    assert config.proxy() is None
    assert "TAPEDECK_PROXY" not in env_file.read_text()
    assert "TAPEDECK_LIBRARY=/srv/music" in env_file.read_text()


def test_a_saved_proxy_reaches_an_import_or_download_that_is_already_running(client, monkeypatch):
    """Each keeps the YouTube Music client it started with until it is done."""
    from tapedeck import ytm

    monkeypatch.setenv("TAPEDECK_PROXY", "")
    used = []

    class Net:
        status_code, reason, text, content = 200, "OK", "{}", b"{}"

        def request(self, method, url, **kw):
            used.append((kw["proxies"] or {}).get("https"))
            return self
    monkeypatch.setattr(ytm, "thread_session", lambda *a, **kw: Net())
    running = ytm.YTM(gap=0)
    running.search("first song")
    assert set(used) == {None}
    for url in ("socks5h://127.0.0.1:1080", None):
        used.clear()
        assert client.put("/api/proxy", headers=h(OWNER), json={"url": url}).status_code == 200
        running.search(f"next song, with {url}")
        assert set(used) == {url}


def test_proxy_test_endpoint_checks_candidate_without_saving(client, monkeypatch):
    from tapedeck import stream

    seen = []

    def fake_probe(url):
        seen.append(url)
        return (True, "YouTube Music reachable via proxy") if url else (True, "Direct connection reachable")

    monkeypatch.setattr(stream, "test_proxy_connection", fake_probe)

    assert client.post("/api/proxy/test", headers=h(AGENT), json={"url": "http://127.0.0.1:8080"}).status_code == 403
    r = client.post("/api/proxy/test", headers=h(OWNER), json={"url": "http://u:pw@127.0.0.1:8080"})
    assert r.status_code == 200
    assert r.json() == {"ok": True, "detail": "YouTube Music reachable via proxy", "url": "http://u:••••@127.0.0.1:8080"}
    assert seen == ["http://u:pw@127.0.0.1:8080"]
    assert config.proxy() is None  # testing never mutates saved proxy


def test_review_regressions_secret_scrubbing_disliked_resurrection_and_mask_footgun(client, monkeypatch):
    # 1. Scrubbing catches URL-encoded/normalized proxy credentials even when full URL isn't verbatim
    monkeypatch.setenv("TAPEDECK_PROXY", "socks5://alice:s3cr%3At@proxy.local:1080")
    scrubbed = config.scrub_proxy_secrets("ProxyError connecting to socks5://alice:s3cr%3At@proxy.local (pw s3cr:t)")
    assert "s3cr" not in scrubbed and "••••" in scrubbed

    # 2. Control chars like ESC and editing host while keeping mask dots are both rejected
    assert client.put("/api/proxy", headers=h(OWNER), json={"url": "http://127.0.0.1:8080\x1b[31m"}).status_code == 400
    assert client.put("/api/proxy", headers=h(OWNER), json={"url": "socks5://alice:••••@other.host:1080"}).status_code == 400

    # 3. Liked-then-disliked song must NOT resurrect as liked after reset-taste
    client.post("/api/events", headers=h(OWNER), json={"track": _song("flipFlopAAA"), "event": "like"})
    client.post("/api/events", headers=h(OWNER), json={"track": _song("flipFlopAAA"), "event": "dislike"})
    client.post("/api/events", headers=h(OWNER), json={"track": _song("stayLikedAA"), "event": "like"})
    assert client.post("/api/privacy/reset-taste", headers=h(OWNER)).status_code == 200
    likes = [t["video_id"] for t in client.get("/api/likes", headers=h(OWNER)).json()]
    assert likes == ["stayLikedAA"]
    assert "flipFlopAAA" not in likes

    # 4. Non-OK playabilityStatus (e.g., geo-block / UNPLAYABLE) fails test_proxy_connection
    from tapedeck import stream

    class _FakeResp:
        def __init__(self, text="", js=None):
            self.text, self._js = text, js

        def raise_for_status(self):
            pass

        def json(self):
            return self._js

    class _FakeSess:
        def get(self, *a, **k):
            return _FakeResp(text='"VISITOR_DATA":"abc123"')

        def post(self, *a, **k):
            return _FakeResp(js={"playabilityStatus": {"status": "UNPLAYABLE", "reason": "Not available in your country"}})

        def close(self):
            pass

    monkeypatch.setattr(stream.requests, "Session", _FakeSess)
    ok_res, detail = stream.test_proxy_connection("http://127.0.0.1:8080")
    assert ok_res is False and "country" in detail.lower()


def test_reset_network_preserves_visitor_id_while_reset_visitor_wipes_atomically(deck_env):
    import threading

    from tapedeck.runtime import Runtime

    vf = config.data_dir() / "visitor_id"
    vf.write_text("keep-me-id\n", encoding="utf-8")

    started = threading.Event()
    release = threading.Event()

    def slow_visitor():
        started.set()
        release.wait(timeout=5)
        return object()

    rt = Runtime(visitor_factory=slow_visitor)
    t = threading.Thread(target=rt.shared_visitor)
    t.start()
    assert started.wait(timeout=5)
    # Changing proxy via reset_network must NOT delete visitor_id even while shared_visitor is inflight
    rt.reset_network()
    release.set()
    t.join(timeout=5)
    assert vf.exists() and vf.read_text(encoding="utf-8").strip() == "keep-me-id"

    # Explicit wipe deletes the file under lock
    rt.reset_visitor(wipe_file=True)
    assert not vf.exists()
    rt.close()



