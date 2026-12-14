"""The web player adds songs to your own playlists: a song's menu, the + on a row, the playlist page, and no
playlist controls for a token the server refuses (403)."""
import os
import shutil
import subprocess

import pytest
from test_web_repeat import find_playwright_and_chromium, repo


def test_add_to_playlist_in_a_real_browser():
    core, chromium = find_playwright_and_chromium()
    if not shutil.which("node") or not core or not chromium:
        pytest.skip("needs node, playwright-core and a headless Chromium")
    result = subprocess.run(
        ["node", "tests/web_playlists.browser.cjs"], check=False, cwd=repo, capture_output=True, text=True, timeout=300,
        env={**os.environ, "PLAYWRIGHT_CORE": core, "CHROMIUM_PATH": chromium},
    )
    assert result.returncode == 0, result.stdout + result.stderr
    assert "ALL OK" in result.stdout
