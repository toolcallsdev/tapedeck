"""The Admin pages and profile picture in the web app, against a real server on a temporary database."""
import os
import re
import shutil
import subprocess
import threading
import time
from pathlib import Path

import pytest
import uvicorn
from test_web_repeat import find_playwright_and_chromium

from tapedeck.server import create_app
from tapedeck.store import OWNER, Store

repo = Path(__file__).resolve().parents[1]
web = repo / "src" / "tapedeck" / "web"
PW = "a-long-enough-password"


def test_every_icon_the_pages_use_has_a_glyph():
    icons = set(re.findall(r"\.ph-([a-z-]+):before", (web / "icons.css").read_text()))
    js = (web / "people.js").read_text()
    used = set(re.findall(r'\b(?:icon|tile|empty|act)\("([a-z-]+)"', js)) | set(re.findall(r'^\s+\w+: "([a-z-]+)",', js, re.MULTILINE))
    assert used and used <= icons, used - icons


def test_the_page_scripts_are_kept_for_offline_use():
    assert '<script src="people.js" defer></script>' in (web / "index.html").read_text()
    assert '"/people.js"' in (web / "sw.js").read_text()


def test_admin_and_profile_in_a_real_browser(deck_env, tmp_path):
    core, chromium = find_playwright_and_chromium()
    if not shutil.which("node") or not core or not chromium:
        pytest.skip("needs node, playwright-core and a headless Chromium")
    (tmp_path / "lib").mkdir()
    Store().set_login(OWNER, "boss", PW)
    app = create_app({"owner": "owner-token-0123456789", "agent": "agent-token-0123456789"}, prewarm=False)
    server = uvicorn.Server(uvicorn.Config(app, host="127.0.0.1", port=0, log_level="warning", access_log=False))
    thread = threading.Thread(target=server.run, daemon=True)
    thread.start()
    try:
        for _ in range(200):
            if server.started:
                break
            time.sleep(0.05)
        port = server.servers[0].sockets[0].getsockname()[1]
        result = subprocess.run(
            ["node", "tests/web_admin.browser.cjs"], check=False, cwd=repo, capture_output=True, text=True, timeout=300,
            env={**os.environ, "PLAYWRIGHT_CORE": core, "CHROMIUM_PATH": chromium, "TEST_PASSWORD": PW,
                 "BASE_URL": f"http://127.0.0.1:{port}"})
    finally:
        server.should_exit = True
        thread.join(15)
    assert result.returncode == 0, result.stdout + result.stderr
    assert "ALL OK" in result.stdout
