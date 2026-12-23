"""The web player has a repeat button (Off, All, One): in every player, with its icons, and it really loops."""
import glob
import os
import pwd
import re
import shutil
import subprocess
from pathlib import Path

import pytest

repo = Path(__file__).resolve().parents[1]
web = repo / "src" / "tapedeck" / "web"


def test_every_player_has_a_repeat_button_and_the_glyphs_exist():
    html = (web / "index.html").read_text()
    # The player bar and the full-screen player (which is also the phone's, with its lyrics and queue).
    for button in ("repeat", "fs-repeat"):
        assert re.search(rf'<button id="{button}"[^>]*data-repeat', html), button
    # The filled icon font is a small subset with no repeat glyphs: a filled repeat icon draws nothing.
    assert not re.search(r'data-repeat><i class="ph fill', html)
    assert 'ph fill ph-repeat' not in html
    assert '"fill "' not in (web / "app.js").read_text().split("function renderRepeat")[1].split("function cycleRepeat")[0]
    icons = (web / "icons.css").read_text()
    assert '.ph.ph-repeat:before{content:"\\e3f6"}' in icons
    assert '.ph.ph-repeat-once:before{content:"\\e3f8"}' in icons


def find_playwright_and_chromium():
    home = Path(pwd.getpwuid(os.getuid()).pw_dir)  # HOME is an empty folder in tests
    core = os.environ.get("PLAYWRIGHT_CORE") or next(iter(sorted(glob.glob(str(home / ".npm/_npx/*/node_modules/playwright-core")))), None)
    shells = sorted(glob.glob(str(home / "Library/Caches/ms-playwright/chromium_headless_shell-*/*/chrome-headless-shell"))) or sorted(
        glob.glob(str(home / ".cache/ms-playwright/chromium_headless_shell-*/*/chrome-headless-shell"))
    )
    chromium = os.environ.get("CHROMIUM_PATH") or (shells[-1] if shells else None)
    return core, chromium


def test_repeat_loops_in_a_real_browser():
    """Cycling and saving the mode; One replays the song, All wraps both ways without asking Autoplay, Off asks."""
    core, chromium = find_playwright_and_chromium()
    if not shutil.which("node") or not core or not chromium:
        pytest.skip("needs node, playwright-core and a headless Chromium")
    result = subprocess.run(
        ["node", "tests/web_repeat.browser.cjs"], check=False, cwd=repo, capture_output=True, text=True, timeout=300,
        env={**os.environ, "PLAYWRIGHT_CORE": core, "CHROMIUM_PATH": chromium},
    )
    assert result.returncode == 0, result.stdout + result.stderr
    assert "ALL OK" in result.stdout
