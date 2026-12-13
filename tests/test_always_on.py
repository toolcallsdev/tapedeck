"""The Mac app's "Serving music · 2 devices listening" line and the phone's "Your Mac is asleep" banner."""
import platform
import shutil
import subprocess
from pathlib import Path

import pytest
from starlette.testclient import TestClient

from tapedeck import server
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
T = {"video_id": "aaaaaaaaaaa", "title": "Song", "artists": ["Someone"]}


@pytest.fixture
def client(deck_env):
    server._listening.clear()
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        yield c
    server._listening.clear()


def h(tok):
    return {"Authorization": f"Bearer {tok}"}


def test_listeners_counts_devices_that_played_in_the_last_ten_minutes(client):
    assert client.get("/api/listeners", headers=h(OWNER)).json() == {"devices": 0}
    assert client.post("/api/events", headers=h(OWNER), json={"track": T, "event": "play"}).status_code == 200
    assert client.get("/api/listeners", headers=h(OWNER)).json() == {"devices": 1}  # the test client's address
    now = server.time.time()
    server.note_listener("192.168.1.20", now)
    server.note_listener("192.168.1.20", now)  # the same phone twice is one device
    server.note_listener("127.0.0.1", now)  # the Mac itself is not "another device"
    server.note_listener("::1", now)
    server.note_listener("::ffff:127.0.0.1", now)
    server.note_listener("192.168.1.30", now - server.LISTEN_WINDOW - 1)  # stopped 10+ minutes ago
    assert client.get("/api/listeners", headers=h(OWNER)).json() == {"devices": 2}


def test_listeners_counts_phones_behind_tailscale_serve(client, monkeypatch):
    """Listen Anywhere proxies through 127.0.0.1 with Tailscale headers: that phone is another device."""
    monkeypatch.setenv("TAPEDECK_BEHIND_TAILSCALE_SERVE", "1")
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False), client=("127.0.0.1", 50000)) as local:
        # The Mac itself on 127.0.0.1 without Tailscale headers still does not count.
        assert local.post("/api/events", headers=h(OWNER), json={"track": T, "event": "play"}).status_code == 200
        assert local.get("/api/listeners", headers=h(OWNER)).json() == {"devices": 0}
        # A phone arriving over Tailscale Serve does count.
        ts = {**h(OWNER), "Tailscale-User-Login": "owner@example.com", "X-Forwarded-For": "100.64.1.5"}
        assert local.post("/api/events", headers=ts, json={"track": T, "event": "play"}).status_code == 200
        assert local.get("/api/listeners", headers=h(OWNER)).json() == {"devices": 1}


def test_listeners_is_for_the_owner_only(client):
    assert client.get("/api/listeners").status_code == 401
    assert client.get("/api/listeners", headers=h(AGENT)).status_code == 403
    sara = Store().add_account("sara")
    assert client.get("/api/listeners", headers=h(sara)).status_code == 403


def test_health_says_when_the_server_runs_on_a_mac(client, monkeypatch):
    monkeypatch.setattr(platform, "system", lambda: "Darwin")
    assert client.get("/api/health").json()["host"] == "mac"
    monkeypatch.setattr(platform, "system", lambda: "Linux")
    assert "host" not in client.get("/api/health").json()


@pytest.mark.skipif(not shutil.which("node"), reason="node is not installed")
def test_phone_banner_blames_a_sleeping_mac_only_when_it_should():
    """Runs app.js's `unreachableText` in node: a Mac server + online phone -> the asleep message."""
    js = Path(server.WEB, "app.js").read_text()
    start = js.index("function unreachableText(")
    fn = js[start:js.index("\n}\n", start) + 3]
    probe = fn + """
const out = [unreachableText("mac", true), unreachableText("mac", false), unreachableText("", true), unreachableText(null, true)];
console.log(JSON.stringify(out));
"""
    got = subprocess.run(["node", "-e", probe], capture_output=True, text=True, check=True).stdout
    import json
    asleep, offline, other, unknown = json.loads(got)
    assert asleep == "Your Mac is asleep or off. Music will come back when it wakes."
    assert offline == other == unknown == "Can't reach your tapedeck server"
