"""The web player in a jam: staying in the same second, and what its buttons do."""
import shutil
import subprocess
from pathlib import Path

import pytest


@pytest.mark.skipif(not shutil.which("node"), reason="needs node")
def test_the_jam_player():
    repo = Path(__file__).resolve().parents[1]
    result = subprocess.run(["node", "--test", "tests/jam.test.cjs"], cwd=repo, capture_output=True, text=True, timeout=60, check=False)
    assert result.returncode == 0, result.stdout + result.stderr
