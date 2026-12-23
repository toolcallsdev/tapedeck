"""What people get when YouTube refuses a song, limits the server, or doesn't answer at all: the right words, and a
server that keeps answering everything else."""
import subprocess
from types import SimpleNamespace

import pytest
import yt_dlp
from starlette.testclient import TestClient

from tapedeck import service, stream
from tapedeck.server import create_app

OWNER = "owner-token-0123456789"
H = {"Authorization": f"Bearer {OWNER}"}
SONG = "aaaaaaaaaaa"
AGE = "Sign in to confirm your age. This video may be inappropriate for some users."
BOT = "Sign in to confirm you\u2019re not a bot. This helps protect our community."


@pytest.fixture
def client(deck_env):
    service.default_runtime().streams.reset()
    with TestClient(create_app({"owner": OWNER, "agent": "a" * 20}, prewarm=False), raise_server_exceptions=False) as c:
        yield c
    service.default_runtime().streams.reset()


@pytest.fixture
def youtube_refuses(monkeypatch):
    """Call it with YouTube's reason: it then refuses every song. Returns the VPN-switch commands that were run."""
    switches = []
    monkeypatch.setattr(subprocess, "Popen", lambda argv, **kw: switches.append(argv) or SimpleNamespace(wait=lambda: 0))
    monkeypatch.setenv("TAPEDECK_ON_STREAM_BLOCKED", "switch-vpn now")
    monkeypatch.setattr(stream, "_visitor", lambda: "someone")

    def refuse(reason):
        def extract_info(self, url, download=True):
            raise yt_dlp.utils.DownloadError(f"ERROR: [youtube] {SONG}: {reason} Use --cookies for the authentication")
        answer = SimpleNamespace(json=lambda: {"playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": reason}})
        monkeypatch.setattr(stream, "_session", lambda: SimpleNamespace(post=lambda *a, **kw: answer))
        monkeypatch.setattr(yt_dlp.YoutubeDL, "extract_info", extract_info)
        return switches
    return refuse


def test_an_age_restricted_song_is_not_youtube_blocking_the_server(client, youtube_refuses):
    switches = youtube_refuses(AGE)
    r = client.get(f"/api/stream/{SONG}", headers=H)
    assert (r.status_code, "age-restricted" in r.json()["error"]) == (404, True), r.text
    assert switches == [] and client.get("/api/status", headers=H).json()["youtube"]["youtube"] is None

    switches = youtube_refuses(BOT)  # this one is about the whole server
    r = client.get(f"/api/stream/{SONG}", headers=H)
    assert (r.status_code, r.json()["blocked"]) == (503, True)
    assert switches == [["switch-vpn", "now"]] and client.get("/api/status", headers=H).json()["youtube"]["youtube"] is False
