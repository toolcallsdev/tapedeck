"""Stream latency and in-flight resolve deduplication tests."""
import asyncio
import gzip
import socket
import threading
import time

from starlette.testclient import TestClient

from tapedeck import server, service, stream

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"


class _CountingEvent(threading.Event):
    """The in-flight slot's event, counting the threads that wait on it, so a test can release the lookup only
    once every waiter is really waiting (a fixed sleep loses that race on a slow machine)."""

    def __init__(self):
        super().__init__()
        self.waiters = 0
        self._seen = threading.Condition()

    def wait(self, timeout=None):
        with self._seen:
            self.waiters += 1
            self._seen.notify_all()
        return super().wait(timeout)

    def until_waiting(self, n: int, timeout: float = 5.0) -> bool:
        with self._seen:
            return self._seen.wait_for(lambda: self.waiters >= n, timeout)


def _count_waiters(video_id: str) -> _CountingEvent:
    """Swap the leader's in-flight event for a counting one (the leader reads it again when it finishes)."""
    ev = _CountingEvent()
    with service.default_runtime().streams._streams_lock:  # held until the slot of a lookup that has begun is there
        service._streams_inflight[video_id][0] = ev
    return ev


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
    monkeypatch.setattr(service, "_streams_inflight", {})
    calls = 0
    calls_lock = threading.Lock()
    entered = threading.Event()
    release = threading.Event()

    def slow_resolve(video_id):
        nonlocal calls
        if video_id != "aaaaaaaaaaa":  # left over from an earlier test's feed: not counted
            return f"https://upstream.invalid/{video_id}?expire=9999999999"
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
    ev = _count_waiters("aaaaaaaaaaa")
    others = [threading.Thread(target=worker) for _ in range(3)]
    for t in others:
        t.start()
    assert ev.until_waiting(3), "the other requests should wait for the lookup under way"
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
    monkeypatch.setattr(service, "_streams_inflight", {})
    calls = 0
    entered = threading.Event()
    release = threading.Event()

    def flaky_resolve(video_id):
        nonlocal calls
        if video_id != "bbbbbbbbbbb":  # left over from an earlier test's feed: not counted
            return f"https://upstream.invalid/{video_id}?expire=9999999999"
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
    ev = _count_waiters("bbbbbbbbbbb")
    t2 = threading.Thread(target=worker)
    t2.start()
    assert ev.until_waiting(1)
    release.set()
    t1.join(timeout=3.0)
    t2.join(timeout=3.0)

    assert calls == 1
    assert len(errors) == 2 and all(isinstance(e, stream.Gone) for e in errors)
    # Each thread raises its own exception object: one object raised in two threads has its traceback rewritten.
    assert errors[0] is not errors[1]
    # In-flight slot is cleared so a subsequent attempt retries and succeeds.
    assert service.resolve_stream("bbbbbbbbbbb").startswith("https://upstream.invalid/bbbbbbbbbbb")
    assert calls == 2


class _TwoPartError(Exception):
    """Like several yt-dlp errors: the constructor takes other arguments than the ones it stores in args."""

    def __init__(self, url, reason):
        super().__init__(f"{url}: {reason}")
        self.url = url


def test_waiters_get_the_same_kind_of_error_with_its_message():
    """Every waiter gets an error of the original's type with the same message and attributes: a fresh copy where
    the class can be rebuilt (requests and OSError errors included), else the original itself."""
    import requests

    for orig in (
        stream.Gone("gone"),
        requests.ConnectionError("connection refused"),
        requests.HTTPError("503 Server Error"),
        OSError(54, "Connection reset by peer"),
        UnicodeDecodeError("utf-8", b"\xff", 0, 1, "invalid start byte"),
        stream.Blocked(),
        _TwoPartError("https://x", "refused"),
    ):
        try:
            raise orig
        except Exception as raised:  # noqa: BLE001 - give it a traceback, as a real failure has
            assert raised is orig
        c = service._own_copy(orig)
        assert type(c) is type(orig), type(orig)
        assert str(c) == str(orig), type(orig)
        assert c.__dict__ == orig.__dict__ or c is orig, type(orig)
        if c is not orig:
            assert c.__traceback__ is None, type(orig)
    assert service._own_copy(stream.Gone("x")) is not None
    assert service._own_copy(requests.ConnectionError("x")).__class__ is requests.ConnectionError


def _gzip_server(audio: bytes) -> tuple[str, list, socket.socket]:
    """Local HTTP server that compresses its answer whatever it is asked; records each request's headers."""
    sock = socket.socket()
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind(("127.0.0.1", 0))
    sock.listen(4)
    port = sock.getsockname()[1]
    seen: list = []
    body = gzip.compress(audio)

    def serve():
        while True:
            try:
                conn, _ = sock.accept()
            except OSError:
                return
            with conn:
                req = conn.recv(65536).decode("latin-1").lower()
                seen.append(req)
                head = (
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/mp4\r\nContent-Encoding: gzip\r\n"
                    f"Content-Length: {len(body)}\r\nContent-Range: bytes 0-{len(body) - 1}/{len(body)}\r\n"
                    "Connection: close\r\n\r\n"
                )
                conn.sendall(head.encode() + body)

    threading.Thread(target=serve, daemon=True).start()
    return f"http://127.0.0.1:{port}/audio", seen, sock


def test_stream_asks_for_uncompressed_audio_and_never_forwards_compressed_bytes(deck_env, monkeypatch):
    """The player must get playable audio: never gzip bytes labelled audio/mp4 with the compressed length."""
    audio = bytes(range(256)) * 32
    url, seen, sock = _gzip_server(audio)
    monkeypatch.setattr(service, "resolve_stream", lambda vid, fresh=False: url)
    app = server.create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)
    auth = {"Authorization": f"Bearer {OWNER}"}
    try:
        with TestClient(app) as c:
            whole = c.get("/api/stream/aaaaaaaaaaa", headers=auth)
            part = c.get("/api/stream/aaaaaaaaaaa", headers={**auth, "Range": "bytes=100-"})
    finally:
        sock.close()
    assert seen and all("accept-encoding: identity" in r for r in seen), seen
    assert len(seen) == 2
    assert whole.status_code == 200
    assert whole.content == audio, "a compressed whole file must reach the player decoded"
    for h in ("content-encoding", "content-range"):
        assert h not in whole.headers, h
    assert whole.headers.get("accept-ranges") == "none"
    assert part.status_code == 502, "a compressed part can't be decoded on its own"
