"""The service worker: a page and its scripts come from the same place, and the kept copy is the last one used (tests/sw.test.cjs)."""
import shutil
import subprocess
from pathlib import Path

import pytest


@pytest.mark.skipif(not shutil.which("node"), reason="needs node")
def test_a_page_and_its_scripts_belong_together():
    repo = Path(__file__).resolve().parents[1]
    result = subprocess.run(["node", "--test", "tests/sw.test.cjs"], cwd=repo, capture_output=True, text=True, timeout=60, check=False)
    assert result.returncode == 0, result.stdout + result.stderr
