"""How a book plays in the web player: its files as one recording, the place that is told, chapters (tests/books.test.cjs)."""
import shutil
import subprocess
from pathlib import Path

import pytest


@pytest.mark.skipif(not shutil.which("node"), reason="needs node")
def test_the_book_player():
    repo = Path(__file__).resolve().parents[1]
    result = subprocess.run(["node", "--test", "tests/books.test.cjs"], cwd=repo, capture_output=True, text=True, timeout=60, check=False)
    assert result.returncode == 0, result.stdout + result.stderr
