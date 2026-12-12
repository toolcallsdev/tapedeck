"""Stream latency and in-flight resolve deduplication tests."""
import asyncio
import socket
import threading
import time

from tapedeck import server, service, stream

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"


def _slow_tail_server(first_chunk: bytes, hold: float, rest: bytes) -> tuple[str, threading.Event, socket.socket]:
    """Local HTTP server: sends `first_chunk` right away, holds for `hold` s (or until stopped), then sends `rest`."""
    sock = socket.socket()
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind(("127.0.0.1", 0))
    sock.listen(4)
    port = sock.getsockname()[1]
    stop = threading.Event()

    def serve():
        try:
            conn, _ = sock.accept()
        except OSError:
            return
        with conn:
            conn.recv(4096)
            total = len(first_chunk) + len(rest)
            head = (
                f"HTTP/1.1 206 Partial Content\r\n"
                f"Content-Type: audio/mp4\r\n"
                f"Content-Length: {total}\r\n"
                f"Content-Range: bytes 0-{total - 1}/{total}\r\n\r\n"
            )
            conn.sendall(head.encode())
            conn.sendall(first_chunk)
            stop.wait(hold)
            try:
                conn.sendall(rest)
            except OSError:
                pass

    threading.Thread(target=serve, daemon=True).start()
    return f"http://127.0.0.1:{port}/audio", stop, sock


def test_stream_forwards_first_bytes_without_waiting_for_full_chunk(deck_env, monkeypatch):
    """MP4 headers + first fragment fit in ~4 KB; /api/stream must forward them at once instead of
    buffering a full 128 KB upstream chunk first."""
    first = b"a" * 4096
    rest = b"b" * (140 * 1024)
    url, stop, sock = _slow_tail_server(first, hold=2.0, rest=rest)
    monkeypatch.setattr(service, "resolve_stream", lambda vid, fresh=False: url)
    app = server.create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)

    async def first_body_chunk():
        t0 = time.monotonic()
        got = bytearray()
        first_at = None
        done = asyncio.Event()

        scope = {
            "type": "http",
            "asgi": {"version": "3.0"},
            "http_version": "1.1",
            "method": "GET",
            "scheme": "http",
            "path": "/api/stream/aaaaaaaaaaa",
            "raw_path": b"/api/stream/aaaaaaaaaaa",
            "query_string": b"",
            "headers": [(b"authorization", f"Bearer {OWNER}".encode())],
            "client": ("127.0.0.1", 12345),
            "server": ("127.0.0.1", 4540),
        }

        async def receive():
            await done.wait()
            return {"type": "http.disconnect"}

        async def send(msg):
            nonlocal first_at
            if msg["type"] == "http.response.body":
                body = msg.get("body", b"")
                if body:
                    if first_at is None:
                        first_at = time.monotonic() - t0
                    got.extend(body)
                    if len(got) >= len(first):
                        stop.set()

        await app(scope, receive, send)
        return first_at, bytes(got)

    try:
        first_at, body = asyncio.run(first_body_chunk())
    finally:
        stop.set()
        sock.close()

    assert first_at is not None, "no audio bytes received"
    assert first_at < 0.8, f"first bytes waited {first_at:.2f}s for the rest of the 128 KB chunk"
    assert body == first + rest


def test_concurrent_resolve_stream_deduplicates_in_flight_lookup(monkeypatch):
    """When prefetch and a play request (or two range requests) ask for the same song at once,
    YouTube is only queried once."""
    monkeypatch.setattr(service, "_streams", {})
    calls = 0
    calls_lock = threading.Lock()
    entered = threading.Event()
    release = threading.Event()

    def slow_resolve(video_id):
        nonlocal calls
        with calls_lock:
            calls += 1
        entered.set()
        release.wait(2.0)
        return f"https://upstream.invalid/{video_id}?expire=9999999999"

    monkeypatch.setattr(stream, "resolve", slow_resolve)

    results = []

    def worker():
        results.append(service.resolve_stream("aaaaaaaaaaa"))

    t1 = threading.Thread(target=worker)
    t1.start()
    assert entered.wait(2.0)
    others = [threading.Thread(target=worker) for _ in range(3)]
    for t in others:
        t.start()
    time.sleep(0.05)
    release.set()
    t1.join(timeout=3.0)
    for t in others:
        t.join(timeout=3.0)

    assert len(results) == 4
    assert len(set(results)) == 1
    assert calls == 1, f"expected 1 upstream resolve, got {calls}"


def test_concurrent_resolve_stream_propagates_error_and_clears_inflight(monkeypatch):
    """If an in-flight resolve fails, waiters get the error without piling on, and a later call can retry."""
    monkeypatch.setattr(service, "_streams", {})
    calls = 0
    entered = threading.Event()
    release = threading.Event()

    def flaky_resolve(video_id):
        nonlocal calls
        calls += 1
        if calls == 1:
            entered.set()
            release.wait(2.0)
            raise stream.Gone("gone")
        return f"https://upstream.invalid/{video_id}?expire=9999999999"

    monkeypatch.setattr(stream, "resolve", flaky_resolve)

    errors = []

    def worker():
        try:
            service.resolve_stream("bbbbbbbbbbb")
        except stream.Gone as e:
            errors.append(e)

    t1 = threading.Thread(target=worker)
    t1.start()
    assert entered.wait(2.0)
    t2 = threading.Thread(target=worker)
    t2.start()
    time.sleep(0.05)
    release.set()
    t1.join(timeout=3.0)
    t2.join(timeout=3.0)

    assert calls == 1
    assert len(errors) == 2 and all(isinstance(e, stream.Gone) for e in errors)
    # In-flight slot is cleared so a subsequent attempt retries and succeeds.
    assert service.resolve_stream("bbbbbbbbbbb").startswith("https://upstream.invalid/bbbbbbbbbbb")
    assert calls == 2
