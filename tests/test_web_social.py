"""Friends, shared playlists and jams in two real browsers against one real server (tests/web_social.browser.cjs)."""
import os
import shutil
import socket
import subprocess
import threading
import time
import wave

import pytest
import uvicorn
from test_web_repeat import find_playwright_and_chromium, repo

from tapedeck.server import create_app
from tapedeck.service import Deck
from tapedeck.store import Store


def test_two_people_in_two_browsers(deck_env, tmp_path, monkeypatch):
    core, chromium = find_playwright_and_chromium()
    if not shutil.which("node") or not core or not chromium:
        pytest.skip("needs node, playwright-core and a headless Chromium")
    quiet = tmp_path / "quiet.wav"
    with wave.open(str(quiet), "wb") as w:  # 200 s, as long as the songs say they are
        w.setnchannels(1)
        w.setsampwidth(1)
        w.setframerate(8000)
        w.writeframes(b"\x80" * 8000 * 200)
    monkeypatch.setattr(Deck, "stream_source", lambda self, vid: ("file", quiet))
    for name in ("sara", "omar"):
        Store().add_account(name)
        Store().set_login(name, name, "look-look")
        Store(account=name).set_display_name(name.capitalize())
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    app = create_app({"owner": "owner-token-0123456789", "agent": "agent-token-0123456789"}, prewarm=False)
    server = uvicorn.Server(uvicorn.Config(app, host="127.0.0.1", port=port, log_level="warning", timeout_graceful_shutdown=1))
    thread = threading.Thread(target=server.run, daemon=True)
    thread.start()
    while not server.started:
        time.sleep(0.05)
    try:
        result = subprocess.run(["node", "tests/web_social.browser.cjs"], check=False, cwd=repo, capture_output=True, text=True, timeout=300,
                                env={**os.environ, "PLAYWRIGHT_CORE": core, "CHROMIUM_PATH": chromium, "SOCIAL_URL": f"http://127.0.0.1:{port}"})
    finally:
        server.should_exit = True
        thread.join(10)
    assert result.returncode == 0, result.stdout + result.stderr
    assert "ALL OK" in result.stdout
