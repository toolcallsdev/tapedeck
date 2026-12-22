"""`tapedeck serve` stops on SIGTERM even while a song is still streaming to someone (systemd and launchd
send SIGTERM; without a time limit uvicorn waited for the stream forever and had to be killed)."""
import os
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

import pytest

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
