"""A database written by the first version of encrypted history (old_encrypted_db.py), opened by this one. Its tables,
keys and rows must stay readable: whoever has such an account has no other copy of their history."""
import io
import os
import sqlite3
import subprocess
import sys
import tarfile
from pathlib import Path

import pytest
from starlette.testclient import TestClient
from test_encrypted_history import (
    AGENT,
    OWNER,
    PW,
    SECRETS,
    get,
    h,
    on_disk,
    play,
    sign_in,
)

from tapedeck import sealed
from tapedeck.server import create_app

HERE = Path(__file__).parent
FIRST = "8a11bfc"
LEFT_READABLE = [*SECRETS, "Export Only Song", "Export Only Singer"]


def written_now(data: Path, tmp: Path) -> list[str]:
    """Run that version's own code, from git."""
    got = subprocess.run(["git", "archive", FIRST, "src/tapedeck"], cwd=HERE.parent, capture_output=True, check=False)
    if got.returncode:
        pytest.skip(f"this clone does not have {FIRST}")
    with tarfile.open(fileobj=io.BytesIO(got.stdout)) as t:
        t.extractall(tmp / "first", filter="data")
    out = subprocess.run([sys.executable, HERE / "old_encrypted_db.py", data], capture_output=True, text=True, check=True,
                         env={**os.environ, "PYTHONPATH": str(tmp / "first" / "src")})
    return out.stdout.split()


def saved_then(data: Path, tmp: Path) -> list[str]:
    sql = (HERE / "data" / "encrypted-2026-12-13.sql").read_text()
    db = sqlite3.connect(data / "tapedeck.db")
    db.executescript(sql)
    db.close()
    return sql.splitlines()[0].split()[1:]


@pytest.fixture(params=[written_now, saved_then], ids=["written now", "saved then"])
def old(request, deck_env, tmp_path):
    """(client, the token of a device that was signed in, a waiting pairing code) on that database."""
    data = tmp_path / "data"
    data.mkdir()
    token, code = request.param(data, tmp_path)
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        yield c, token, code


def test_the_first_versions_database_opens(old, tmp_path):
    client, device, code = old
    for token in (sign_in(client), device, client.post("/api/pair/claim", json={"code": code}).json()["token"]):
        assert get(client, "/api/whoami", token)["history_encrypted"] is True
        rows = get(client, "/api/history", token)
        assert [(r["event"], r["title"]) for r in rows] == [
            ("skip", "Another Quiet Track"), ("play", "Another Quiet Track"), ("like", "Midnight Confession"),
            ("finish", "Midnight Confession"), ("play", "Midnight Confession")]
        assert rows[-1]["ts"] == 1793649600.0 and rows[-1]["album_id"] == "MPREsecretalbumA"
        recap = get(client, "/api/recap?period=2026-11", token)
        assert (recap["plays"], recap["songs"], recap["busiest_day"]["date"]) == (3, 3, "2026-11-03")
        assert [t["title"] for t in get(client, "/api/likes", token)] == ["Midnight Confession"]
    play(client, device, {"video_id": "NextSongXYZ", "title": "Brand New Secret", "artists": ["Someone New"], "duration": 100})
    assert get(client, "/api/history?limit=1", device)[0]["title"] == "Brand New Secret"
    # the first version left the Spotify plays, the match cache and freed pages readable
    assert on_disk(tmp_path, [*LEFT_READABLE, "NextSongXYZ", "Brand New Secret"]) == {}


def test_what_cannot_be_tidied_up_locks_nobody_out(old, monkeypatch):
    client, device, _ = old

    def refuses(*a):
        raise sealed.Refused(sealed.NOT_THE_SAME)
    monkeypatch.setattr(sealed, "_seal_all", refuses)
    assert len(get(client, "/api/history", device)) == 5


def test_a_wrong_password_and_the_fixed_tokens_open_nothing(old):
    client, _, _ = old
    assert client.post("/api/login", json={"username": "sara", "password": PW + "x"}).status_code == 401
    assert get(client, "/api/history", OWNER) == []  # the owner's own, not Sara's
    assert client.get("/api/history", headers=h("ABCDEFGHJKLM")).status_code == 401
