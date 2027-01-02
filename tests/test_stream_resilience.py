"""Unit tests for stream resilience: tail-byte probe (`_serves_whole`) and IPv6 bot-check retry."""
import json
import socket
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer

import pytest
import requests
import urllib3

from tapedeck import config, stream


def _reset_fast(monkeypatch, visitor="v-0"):
    monkeypatch.setitem(stream._fast, "session", None)
    monkeypatch.setitem(stream._fast, "visitor", visitor)
    monkeypatch.setitem(stream._fast, "at", time.time())
    monkeypatch.setitem(stream._fast, "gen", 0)
    monkeypatch.setitem(stream._fast, "reset_at", 0.0)


def _player_ok(url: str, duration_ms: str = "180000") -> dict:
    return {
        "playabilityStatus": {"status": "OK"},
        "streamingData": {
            "adaptiveFormats": [{"itag": 140, "url": url, "approxDurationMs": duration_ms}]
        },
    }


def _player_bot_check() -> dict:
    return {
        "playabilityStatus": {
            "status": "LOGIN_REQUIRED",
            "reason": "Sign in to confirm you're not a bot",
        }
    }


class _FakeResp:
    def __init__(self, *, payload=None, status_code: int = 200, text: str = ""):
        self._payload = payload
        self.status_code = status_code
        self.text = text
        self.closed = False

    def json(self):
        return self._payload

    def close(self):
        self.closed = True


# ---- Tail-byte probe (`_serves_whole`) ----------------------------------------------------------
def test_tail_probe_accepts_206_and_sends_range_headers_proxies_and_closes(monkeypatch):
    monkeypatch.setenv("TAPEDECK_PROXY", "http://127.0.0.1:18080")
    seen = []
    responses = []

    class FakeSession:
        def get(self, url, **kw):
            seen.append((url, kw))
            resp = _FakeResp(status_code=206)
            responses.append(resp)
            return resp

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    url = "https://rr5.googlevideo.com/videoplayback?itag=140&clen=123456&c=VISIONOS"
    assert stream._serves_whole(url) is True
    assert len(seen) == 1
    got_url, kw = seen[0]
    assert got_url == url
    assert kw["headers"]["Range"] == "bytes=123454-123455"
    assert kw["headers"]["User-Agent"] == stream._VISION["userAgent"]
    assert kw["proxies"] == config.proxies()
    timeout = kw["timeout"]
    assert (timeout[0] if isinstance(timeout, tuple) else timeout) <= 8
    assert responses[0].closed is True

    # Boundary clen=2 probes bytes=0-1
    seen.clear()
    assert stream._serves_whole("https://rr5.googlevideo.com/videoplayback?itag=140&clen=2") is True
    assert seen[0][1]["headers"]["Range"] == "bytes=0-1"


def test_tail_probe_skips_when_clen_missing_or_under_two(monkeypatch):
    called = []

    class NoGetSession:
        def get(self, url, **kw):
            called.append(url)
            raise AssertionError("should not probe without clen >= 2")

    monkeypatch.setattr(stream, "_session", lambda: NoGetSession())
    for url in (
        "https://rr5.googlevideo.com/videoplayback?itag=140&c=VISIONOS",
        "https://rr5.googlevideo.com/videoplayback?itag=140&clen=1",
        "https://rr5.googlevideo.com/videoplayback?itag=140&clen=0",
        "https://rr5.googlevideo.com/videoplayback?itag=140&clen=abc",
        "https://rr5.googlevideo.com/videoplayback?itag=140&clen=-10",
    ):
        assert stream._serves_whole(url) is True
    assert called == []


def test_fast_resolve_tail_probe_403_rotates_visitor_and_retries(monkeypatch):
    _reset_fast(monkeypatch, visitor="bad-v")
    visitors = iter(["good-v"])
    post_visitors = []
    probe_resps = []

    class FakeSession:
        def get(self, url, **kw):
            if "music.youtube.com" in url:
                return _FakeResp(text=f'"VISITOR_DATA":"{next(visitors)}"')
            status = 403 if "bad=1" in url else 206
            resp = _FakeResp(status_code=status)
            probe_resps.append((url, kw, resp))
            return resp

        def post(self, url, json=None, **kw):
            vd = json["context"]["client"]["visitorData"]
            post_visitors.append(vd)
            tag = "bad=1" if vd == "bad-v" else "good=1"
            return _FakeResp(payload=_player_ok(
                f"https://rr5.googlevideo.com/videoplayback?itag=140&clen=2000000&{tag}"
            ))

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    got = stream.fast_resolve("aaaaaaaaaaa")
    assert got is not None
    assert "good=1" in got[0]
    assert got[1] == 180.0
    assert post_visitors == ["bad-v", "good-v"]
    assert stream._fast["visitor"] == "good-v"
    assert len(probe_resps) == 2
    assert all(r.closed for _, _, r in probe_resps)
    assert all(kw["headers"]["Range"] == "bytes=1999998-1999999" for _, kw, _ in probe_resps)


@pytest.mark.parametrize("failure", ["status_200", "status_403", "timeout", "conn_error"])
def test_fast_resolve_exhausted_tail_probes_drop_visitor_and_fall_back_to_ytdlp(monkeypatch, failure):
    _reset_fast(monkeypatch, visitor="v-0")
    visitors = iter(["v-1", "v-2", "v-3", "v-4"])
    post_visitors = []

    class FakeSession:
        def get(self, url, **kw):
            if "music.youtube.com" in url:
                return _FakeResp(text=f'"VISITOR_DATA":"{next(visitors)}"')
            if failure == "status_200":
                return _FakeResp(status_code=200)
            if failure == "status_403":
                return _FakeResp(status_code=403)
            if failure == "timeout":
                raise requests.Timeout("tail probe timed out")
            raise requests.ConnectionError("tail probe reset")

        def post(self, url, json=None, **kw):
            post_visitors.append(json["context"]["client"]["visitorData"])
            return _FakeResp(payload=_player_ok(
                "https://rr5.googlevideo.com/videoplayback?itag=140&clen=2000000"
            ))

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    assert stream.fast_resolve("aaaaaaaaaaa") is None
    assert post_visitors == ["v-0", "v-1", "v-2", "v-3", "v-4"]
    assert stream._fast["visitor"] is None

    # Verify resolve() falls back to yt-dlp when fast_resolve returns None
    _reset_fast(monkeypatch, visitor="v-0")
    visitors = iter(["v-1", "v-2", "v-3", "v-4"])

    class FakeYDL:
        def __init__(self, opts):
            self.opts = opts

        def __enter__(self):
            return self

        def __exit__(self, *a):
            return False

        def extract_info(self, url, download=False):
            return {"url": "https://rr9.googlevideo.com/from-ytdlp"}

    import yt_dlp
    monkeypatch.setattr(yt_dlp, "YoutubeDL", FakeYDL)
    assert stream.resolve("aaaaaaaaaaa") == "https://rr9.googlevideo.com/from-ytdlp"


def test_capped_experiment_fast_rejects_without_tail_probe(monkeypatch):
    _reset_fast(monkeypatch, visitor="bad-v")
    visitors = iter(["good-v"])
    probed_urls = []

    class FakeSession:
        def get(self, url, **kw):
            if "music.youtube.com" in url:
                return _FakeResp(text=f'"VISITOR_DATA":"{next(visitors)}"')
            probed_urls.append(url)
            return _FakeResp(status_code=206)

        def post(self, url, json=None, **kw):
            vd = json["context"]["client"]["visitorData"]
            fexp = "51565115,52227522" if vd == "bad-v" else "51565116"
            return _FakeResp(payload=_player_ok(
                f"https://rr5.googlevideo.com/videoplayback?itag=140&fexp={fexp}&clen=2000000"
            ))

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    got = stream.fast_resolve("aaaaaaaaaaa")
    assert got is not None and "52227522" not in got[0]
    assert len(probed_urls) == 1
    assert "52227522" not in probed_urls[0]


# ---- IPv6 bot-check retry -----------------------------------------------------------------------
def test_ipv6_retry_succeeds_on_bot_check_and_validates_with_tail_probe(monkeypatch):
    _reset_fast(monkeypatch, visitor="v-0")
    monkeypatch.delenv("TAPEDECK_PROXY", raising=False)
    ipv6_calls = []
    probe_calls = []

    class FakeSession:
        def post(self, url, json=None, headers=None, **kw):
            return _FakeResp(payload=_player_bot_check())

        def get(self, url, **kw):
            probe_calls.append((url, kw["headers"]["Range"]))
            return _FakeResp(status_code=206)

    def fake_ipv6(body, headers):
        ipv6_calls.append((body, headers))
        return _player_ok("https://rr6.googlevideo.com/videoplayback?itag=140&clen=3000000&v6=1", "210000")

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    monkeypatch.setattr(stream, "_post_player_ipv6", fake_ipv6)

    got = stream.fast_resolve("aaaaaaaaaaa")
    assert got == ("https://rr6.googlevideo.com/videoplayback?itag=140&clen=3000000&v6=1", 210.0)
    assert len(ipv6_calls) == 1
    assert ipv6_calls[0][0]["videoId"] == "aaaaaaaaaaa"
    assert ipv6_calls[0][1]["X-Goog-Visitor-Id"] == "v-0"
    assert probe_calls == [
        ("https://rr6.googlevideo.com/videoplayback?itag=140&clen=3000000&v6=1", "bytes=2999998-2999999")
    ]


@pytest.mark.parametrize("bad_kind", ["fexp", "tail_403"])
def test_ipv6_retry_result_validates_capped_experiment_and_tail_probe(monkeypatch, bad_kind):
    _reset_fast(monkeypatch, visitor="bad-v")
    monkeypatch.delenv("TAPEDECK_PROXY", raising=False)
    visitors = iter(["good-v"])
    ipv6_visitors = []

    class FakeSession:
        def post(self, url, **kw):
            return _FakeResp(payload=_player_bot_check())

        def get(self, url, **kw):
            if "music.youtube.com" in url:
                return _FakeResp(text=f'"VISITOR_DATA":"{next(visitors)}"')
            return _FakeResp(status_code=403 if "tailbad=1" in url else 206)

    def fake_ipv6(body, headers):
        vd = body["context"]["client"]["visitorData"]
        ipv6_visitors.append(vd)
        if vd == "bad-v":
            if bad_kind == "fexp":
                return _player_ok("https://rr6.googlevideo.com/videoplayback?itag=140&fexp=52227522&clen=3000000")
            return _player_ok("https://rr6.googlevideo.com/videoplayback?itag=140&clen=3000000&tailbad=1")
        return _player_ok("https://rr6.googlevideo.com/videoplayback?itag=140&clen=3000000&good=1")

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    monkeypatch.setattr(stream, "_post_player_ipv6", fake_ipv6)

    got = stream.fast_resolve("aaaaaaaaaaa")
    assert got is not None and "good=1" in got[0]
    assert ipv6_visitors == ["bad-v", "good-v"]
    assert stream._fast["visitor"] == "good-v"


def test_ipv6_retry_skipped_when_proxy_is_configured(monkeypatch):
    _reset_fast(monkeypatch, visitor="v-0")
    monkeypatch.setenv("TAPEDECK_PROXY", "http://127.0.0.1:18080")
    ipv6_called = []

    class FakeSession:
        def post(self, url, **kw):
            return _FakeResp(payload=_player_bot_check())

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    monkeypatch.setattr(stream, "_post_player_ipv6", lambda body, headers: ipv6_called.append(1))

    with pytest.raises(stream.Blocked):
        stream.fast_resolve("aaaaaaaaaaa")
    assert ipv6_called == []


@pytest.mark.parametrize("mode", ["conn_error", "timeout", "os_error", "none", "still_blocked"])
def test_ipv6_retry_failure_propagates_blocked_after_single_attempt(monkeypatch, mode):
    _reset_fast(monkeypatch, visitor="v-0")
    monkeypatch.delenv("TAPEDECK_PROXY", raising=False)
    ipv6_calls = 0

    class FakeSession:
        def post(self, url, **kw):
            return _FakeResp(payload=_player_bot_check())

    def fake_ipv6(body, headers):
        nonlocal ipv6_calls
        ipv6_calls += 1
        if mode == "conn_error":
            raise requests.ConnectionError("IPv6 network unreachable")
        if mode == "timeout":
            raise requests.ConnectTimeout("IPv6 connect timed out")
        if mode == "os_error":
            raise OSError("No route to host")
        if mode == "none":
            return None
        return _player_bot_check()

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    monkeypatch.setattr(stream, "_post_player_ipv6", fake_ipv6)

    with pytest.raises(stream.Blocked):
        stream.fast_resolve("aaaaaaaaaaa")
    assert ipv6_calls == 1


def test_ipv6_retry_propagates_gone_when_video_unavailable(monkeypatch):
    _reset_fast(monkeypatch, visitor="v-0")
    monkeypatch.delenv("TAPEDECK_PROXY", raising=False)

    class FakeSession:
        def post(self, url, **kw):
            return _FakeResp(payload=_player_bot_check())

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    monkeypatch.setattr(
        stream,
        "_post_player_ipv6",
        lambda body, headers: {"playabilityStatus": {"status": "ERROR", "reason": "Video unavailable"}},
    )
    with pytest.raises(stream.Gone):
        stream.fast_resolve("aaaaaaaaaaa")


def test_ipv6_transport_enforces_af_inet6_timeout_and_leaves_global_urllib3_untouched(monkeypatch):
    """Verify real `_post_player_ipv6` strictly passes `AF_INET6`, enforces a short 3 s connect timeout,
    and never mutates `urllib3.util.connection.allowed_gai_family` or `pool_classes_by_scheme`."""
    before_gai = urllib3.util.connection.allowed_gai_family
    before_pools = dict(urllib3.poolmanager.pool_classes_by_scheme)
    seen_families = []
    seen_timeouts = []

    def fake_getaddrinfo(host, port, family=0, type=0, proto=0, flags=0):
        seen_families.append((host, port, family))
        raise socket.gaierror(socket.EAI_NONAME, "no AAAA")

    monkeypatch.setattr(socket, "getaddrinfo", fake_getaddrinfo)
    monkeypatch.setattr(stream, "PLAYER_URL", "https://localhost/youtubei/v1/player?prettyPrint=false")

    with pytest.raises(requests.RequestException):
        stream._post_player_ipv6({"videoId": "aaaaaaaaaaa"}, {"User-Agent": "test"})

    assert seen_families == [("localhost", 443, socket.AF_INET6)]
    assert urllib3.util.connection.allowed_gai_family is before_gai
    assert urllib3.poolmanager.pool_classes_by_scheme == before_pools

    # Verify connect timeout passed to socket is <= 3.0 s
    class FakeSock:
        def setsockopt(self, *a):
            pass

        def settimeout(self, t):
            seen_timeouts.append(t)

        def connect(self, sa):
            raise TimeoutError("timed out")

        def close(self):
            pass

    monkeypatch.setattr(
        socket,
        "getaddrinfo",
        lambda host, port, family=0, *a, **kw: [(socket.AF_INET6, socket.SOCK_STREAM, 6, "", ("::1", port, 0, 0))],
    )
    monkeypatch.setattr(socket, "socket", lambda af, st, pr: FakeSock())
    with pytest.raises(requests.ConnectTimeout):
        stream._post_player_ipv6({"videoId": "aaaaaaaaaaa"}, {"User-Agent": "test"})
    assert seen_timeouts and all(0 < t <= 3.0 for t in seen_timeouts)
    assert urllib3.util.connection.allowed_gai_family is before_gai
    assert urllib3.poolmanager.pool_classes_by_scheme == before_pools


def test_ipv6_transport_real_loopback_socket_and_no_ipv4_fallback(monkeypatch):
    """End-to-end against real loopback sockets: `_post_player_ipv6` succeeds against an `AF_INET6`
    listener on `::1` and refuses to connect to an IPv4-only listener on `127.0.0.1`."""
    class _IPv6HTTPServer(HTTPServer):
        address_family = socket.AF_INET6

    class _Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length)
            req = json.loads(raw.decode("utf-8"))
            body = json.dumps(_player_ok(
                f"https://rr6.googlevideo.com/videoplayback?itag=140&vid={req['videoId']}"
            )).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Length", "2")
            self.end_headers()
            self.wfile.write(b"ok")

        def log_message(self, *args):
            pass

    try:
        srv6 = _IPv6HTTPServer(("::1", 0), _Handler)
    except OSError:
        pytest.skip("IPv6 loopback ::1 unavailable on this host")

    srv4 = HTTPServer(("127.0.0.1", 0), _Handler)
    t6 = threading.Thread(target=srv6.serve_forever, daemon=True)
    t4 = threading.Thread(target=srv4.serve_forever, daemon=True)
    t6.start()
    t4.start()
    before_gai = urllib3.util.connection.allowed_gai_family
    try:
        port6 = srv6.server_address[1]
        port4 = srv4.server_address[1]

        # 1. Succeeds over real AF_INET6 socket
        monkeypatch.setattr(stream, "PLAYER_URL", f"http://[::1]:{port6}/youtubei/v1/player")
        got = stream._post_player_ipv6({"videoId": "v6TestTrack"}, {"User-Agent": "test"})
        assert isinstance(got, dict)
        assert got["playabilityStatus"]["status"] == "OK"
        assert "vid=v6TestTrack" in got["streamingData"]["adaptiveFormats"][0]["url"]

        # 2. Does NOT fall back to IPv4 listener when queried via `localhost` on the IPv4-only port
        monkeypatch.setattr(stream, "PLAYER_URL", f"http://localhost:{port4}/youtubei/v1/player")
        with pytest.raises(requests.RequestException):
            stream._post_player_ipv6({"videoId": "v4OnlyTrack"}, {"User-Agent": "test"})

        # 3. Concurrent IPv6 retry and normal IPv4 requests do not interfere across threads
        monkeypatch.setattr(stream, "PLAYER_URL", f"http://[::1]:{port6}/youtubei/v1/player")
        barrier = threading.Barrier(2)
        results: dict[str, object] = {}

        def run_v6():
            barrier.wait(timeout=5)
            results["v6"] = stream._post_player_ipv6({"videoId": "concurrent6"}, {"User-Agent": "test"})

        def run_v4():
            barrier.wait(timeout=5)
            r = requests.get(f"http://127.0.0.1:{port4}/", timeout=3)
            results["v4"] = (r.status_code, r.text)

        th6 = threading.Thread(target=run_v6)
        th4 = threading.Thread(target=run_v4)
        th6.start()
        th4.start()
        th6.join(timeout=5)
        th4.join(timeout=5)
        assert not th6.is_alive() and not th4.is_alive()
        assert results["v4"] == (200, "ok")
        assert isinstance(results["v6"], dict)
        assert "vid=concurrent6" in results["v6"]["streamingData"]["adaptiveFormats"][0]["url"]
        assert urllib3.util.connection.allowed_gai_family is before_gai
    finally:
        srv6.shutdown()
        srv6.server_close()
        srv4.shutdown()
        srv4.server_close()


def test_ipv6_retry_skipped_when_https_proxy_env_is_set(monkeypatch):
    """System HTTPS_PROXY must not be bypassed by direct IPv6 retry even if TAPEDECK_PROXY is unset."""
    monkeypatch.setattr(stream.config, "proxy", lambda: None)
    monkeypatch.setattr(stream.config, "proxies", lambda: None)
    monkeypatch.setenv("HTTPS_PROXY", "http://127.0.0.1:8888")
    monkeypatch.setattr(stream, "_visitor", lambda force=False: "vis-env-proxy")

    class _BlockedSession:
        def post(self, *a, **kw):
            return _FakeResp(
                payload={
                    "playabilityStatus": {
                        "status": "LOGIN_REQUIRED",
                        "reason": "Sign in to confirm you're not a bot",
                    }
                }
            )

    monkeypatch.setattr(stream, "_session", lambda: _BlockedSession())
    called = []
    monkeypatch.setattr(stream, "_post_player_ipv6", lambda body, headers: called.append(1) or {})

    with pytest.raises(stream.Blocked):
        stream.fast_resolve("vidEnvProxy")
    assert called == [], "must not bypass system HTTPS_PROXY with direct IPv6"
