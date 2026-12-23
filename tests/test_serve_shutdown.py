"""`tapedeck serve` stops on SIGTERM even while a song is still streaming to someone (systemd and launchd
send SIGTERM; without a time limit uvicorn waited for the stream forever and had to be killed), leaves everything in the
database file, and a second one that can't have the port leaves the first one's work alone."""
import os
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

import pytest
from starlette.testclient import TestClient

from tapedeck import config, server
from tapedeck.library import Log
from tapedeck.store import Store

SRC = str(Path(__file__).parents[1] / "src")

# serve() with the app swapped for one endless stream, so no library, YouTube or network is needed.
CHILD = """
import asyncio, sys
from tapedeck import config, server

async def endless(scope, receive, send):
    if scope["type"] != "http":
        return
    await send({"type": "http.response.start", "status": 200, "headers": [(b"content-type", b"audio/mp4")]})
    while True:
        await send({"type": "http.response.body", "body": b"x" * 1024, "more_body": True})
        await asyncio.sleep(0.05)

config.library = lambda: None
server.announce_setup_code = lambda: None
server.create_app = lambda: endless
server.serve(host="127.0.0.1", port=int(sys.argv[1]))
"""


@pytest.mark.skipif(sys.platform == "win32", reason="SIGTERM is a Unix signal")
def test_serve_stops_on_sigterm_while_a_stream_is_open():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    env = {**os.environ, "PYTHONPATH": SRC}
    p = subprocess.Popen([sys.executable, "-c", CHILD, str(port)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        conn = None
        for _ in range(1200):  # a minute: imports from a cold, slow disk took over 10 s; only stopping is timed
            try:
                conn = socket.create_connection(("127.0.0.1", port), timeout=5)
                break
            except OSError:
                time.sleep(0.05)
        assert conn, "the server never started"
        conn.sendall(b"GET /api/stream/aaaaaaaaaaa HTTP/1.1\r\nHost: x\r\n\r\n")
        assert conn.recv(64).startswith(b"HTTP/1.1 200")
        p.send_signal(signal.SIGTERM)
        try:
            p.wait(timeout=15)
        except subprocess.TimeoutExpired:
            pytest.fail("serve kept running 15 s after SIGTERM with a stream open")
        conn.close()
    finally:
        if p.poll() is None:
            p.kill()
            p.wait()


def test_a_second_serve_on_a_taken_port_leaves_the_running_servers_work_alone(deck_env, monkeypatch):
    monkeypatch.setenv("TAPEDECK_OWNER_TOKEN", "owner-token-0123456789")
    monkeypatch.setenv("TAPEDECK_AGENT_TOKEN", "agent-token-0123456789")
    make = server.create_app
    monkeypatch.setattr(server, "create_app", lambda: make(prewarm=False))  # no network
    # What the running server is busy with: a download, a pasted playlist link, and a library export on its way up.
    job = Log().new_job("Amber Album", status="running")
    playlist = Store().create_playlist("Road trip", state="importing")
    upload = config.data_dir() / "import-upload" / "0123456789abcdef.zip"
    upload.parent.mkdir(parents=True)
    upload.write_bytes(b"the first half")
    with socket.socket() as running:
        running.bind(("127.0.0.1", 0))
        running.listen()
        port = running.getsockname()[1]
        with pytest.raises(SystemExit) as stopped:
            server.serve("127.0.0.1", port)
    state = Store().db.execute("SELECT state FROM playlists WHERE id=?", (playlist,)).fetchone()[0]
    assert (Log().job(job)["status"], state, upload.exists()) == ("running", "importing", True)
    assert f"port {port}" in str(stopped.value) and "already in use" in str(stopped.value)


def test_after_a_stop_the_database_file_has_everything(deck_env, tmp_path):
    """People copy tapedeck.db alone, for a backup or to another computer, and put such a copy back."""
    owner = {"Authorization": "Bearer owner-token-0123456789"}
    with TestClient(server.create_app({"owner": "owner-token-0123456789", "agent": "agent-token-0123456789"}, prewarm=False)) as c:
        play = {"event": "play", "track": {"video_id": "aaaaaaaaaaa", "title": "Harbour", "artists": ["Juno Vale"], "duration": 200}}
        assert c.post("/api/events", headers=owner, json=play).status_code == 200  # also starts the thread that tells YouTube
        assert c.post("/api/my/playlists", headers=owner, json={"name": "Road trip"}).status_code == 201
    data = config.data_dir()
    copy = sqlite3.connect(shutil.copy(data / "tapedeck.db", tmp_path / "copy.db"))
    try:
        kept = [copy.execute(f"SELECT {what}").fetchall() for what in ("title FROM events", "name FROM playlists")]
    finally:
        copy.close()
    log = data / "tapedeck.db-wal"
    assert (kept, log.stat().st_size if log.exists() else 0) == ([[("Harbour",)], [("Road trip",)]], 0)
