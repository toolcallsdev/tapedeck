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
    """The icon fonts hold only the glyphs listed in icons.css, so a name missing there draws nothing."""
    css = (web / "icons.css").read_text()
    icons, fill = set(re.findall(r"\.ph-([a-z-]+):before", css)), set(re.search(r"fill: ([a-z -]+) \*/", css).group(1).split())
    js = "\n".join((web / f).read_text() for f in ("ui.js", "app.js", "people.js", "social.js", "settings.js", "books.js", "wrapped.js"))
    html = (web / "index.html").read_text()
    used = set(re.findall(r'(?<![.\w])(?:icon|act|setRow|roundButton|empty)\("([a-z-]+)"', js)) | set(re.findall(r'\["([a-z]+(?:-[a-z]+)+)", ["`][A-Z]', js)) - {"aria-label"}
    used |= set(re.findall(r"\bph ph-([a-z-]+)", html + js)) - {"speaker-"} | set(re.findall(r'^\s+\w+: "([a-z-]+)",$', js, re.MULTILINE))
    assert len(used) > 50 and used <= icons, used - icons
    filled = set(re.findall(r"ph fill ph-([a-z-]+)", html + js)) | set(re.findall(r'\bficon\("([a-z-]+)"', js)) | {"house", "books"}
    assert filled <= fill, filled - fill


def test_the_page_scripts_are_kept_for_offline_use():
    html, sw = (web / "index.html").read_text(), (web / "sw.js").read_text()
    wanted = set(re.findall(r'<script src="([^"]+)"', html)) | set(re.findall(r'<link rel="(?:stylesheet|preload)"[^>]* href="([^"]+)"', html)) | {"wrapped.js"}
    assert "people.js" in wanted and all(f'"/{f}"' in sw for f in wanted), [f for f in wanted if f'"/{f}"' not in sw]
    assert all((web / f.split("?")[0]).is_file() for f in re.findall(r'"/([^"]+\.[a-z0-9]+(?:\?[^"]*)?)"', sw))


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
        for _ in range(1200):  # a minute: a busy disk is slow to import everything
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
