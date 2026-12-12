"""Exercise the shipped scripts with a controllable audio element and streaming response."""
import shutil
import subprocess
from pathlib import Path

import pytest


@pytest.mark.skipif(not shutil.which("node"), reason="needs node")
def test_playback_links():
    repo = Path(__file__).resolve().parents[1]
    result = subprocess.run(["node", "--test", "tests/handoff.test.cjs"], cwd=repo,
                            capture_output=True, text=True, timeout=20, check=False)
    assert result.returncode == 0, result.stdout + result.stderr
