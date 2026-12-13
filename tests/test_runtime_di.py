"""Interface-level TDD tests for StreamManager, FeedCache, CoverCache, and Runtime DI isolation."""
import threading
import time
from concurrent.futures import ThreadPoolExecutor

import pytest
import requests
from conftest import FakeOutside, FakeVisitor, FakeYTM
from starlette.testclient import TestClient

OWNER = "owner-token-0123456789"
AGENT = "agent-token-0123456789"
H_OWNER = {"Authorization": f"Bearer {OWNER}"}


def _jpeg_bytes(tag: bytes = b"A") -> bytes:
    return b"\xff\xd8\xff\xe0" + tag * 32


def test_stream_manager_isolates_cache_singleflight_health_and_prefetch():
    from tapedeck.streams import StreamManager

    calls_a: list[str] = []
    calls_b: list[str] = []
    gate = threading.Event()
    started = threading.Event()
    reset_calls: list[int] = []

    def resolve_a(vid: str) -> str:
        calls_a.append(vid)
        if vid == "aaaaaaaaaaa":
            started.set()
            gate.wait(2)
        return f"https://cdn-a.invalid/{vid}?expire={int(time.time()) + 7200}"

    def resolve_b(vid: str) -> str:
        calls_b.append(vid)
        return f"https://cdn-b.invalid/{vid}?expire={int(time.time()) + 7200}"

    sm_a = StreamManager(resolve_fn=resolve_a, reset_fast_fn=lambda: reset_calls.append(1))
    sm_b = StreamManager(resolve_fn=resolve_b)

    # Singleflight dedup inside sm_a: 2 concurrent callers make 1 upstream resolve.
    with ThreadPoolExecutor(max_workers=2) as pool:
        f1 = pool.submit(sm_a.resolve, "aaaaaaaaaaa")
        assert started.wait(2)
        f2 = pool.submit(sm_a.resolve, "aaaaaaaaaaa")
        time.sleep(0.05)
        gate.set()
        u1, u2 = f1.result(), f2.result()
    assert u1 == u2 and u1.startswith("https://cdn-a.invalid/aaaaaaaaaaa")
    assert calls_a == ["aaaaaaaaaaa"]

    # sm_b is completely isolated from sm_a's cache and health.
    assert not sm_b.cached("aaaaaaaaaaa")
    assert sm_b.resolve("aaaaaaaaaaa").startswith("https://cdn-b.invalid/aaaaaaaaaaa")
    assert calls_b == ["aaaaaaaaaaa"]

    # fresh=True bumps generation and invokes reset_fast_fn.
    u3 = sm_a.resolve("aaaaaaaaaaa", fresh=True)
    assert u3.startswith("https://cdn-a.invalid/aaaaaaaaaaa")
    assert reset_calls == [1]
    assert len(calls_a) == 2

    # Health state is isolated per StreamManager.
    sm_a.note_stream(False, "blocked-a")
    assert sm_a.health_snapshot()["youtube"] is False
    assert sm_b.health_snapshot()["youtube"] is None

    # Prefetch populates only its own StreamManager cache.
    assert sm_b.prefetch(["bbbbbbbbbbb"]) == 1
    sm_b._prefetch_q.join()
    assert sm_b.cached("bbbbbbbbbbb")
    assert not sm_a.cached("bbbbbbbbbbb")


def test_stream_manager_gives_each_waiter_its_own_exception_copy():
    from tapedeck.streams import StreamManager

    gate = threading.Event()
    started = threading.Event()

    def boom(vid: str) -> str:
        started.set()
        gate.wait(2)
        raise requests.ConnectionError("upstream down")

    sm = StreamManager(resolve_fn=boom)
    errs: list[Exception] = []

    def call():
        try:
            sm.resolve("ccccccccccc")
        except requests.ConnectionError as exc:
            errs.append(exc)

    t1 = threading.Thread(target=call)
    t2 = threading.Thread(target=call)
    t1.start()
    assert started.wait(2)
    t2.start()
    time.sleep(0.05)
    gate.set()
    t1.join(3)
    t2.join(3)
    assert len(errs) == 2
    assert errs[0] is not errs[1]


def test_cover_cache_isolates_memory_disk_and_singleflight(tmp_path):
    from tapedeck.covers import CoverCache, cover_url

    calls: list[str] = []
    gate = threading.Event()
    started = threading.Event()

    class FakeResp:
        def __init__(self, body: bytes, status: int = 200, ctype: str = "image/jpeg"):
            self.status_code = status
            self.headers = {"content-type": ctype}
            self._body = body
            self.closed = False

        def iter_content(self, size: int):
            yield self._body

        def close(self):
            self.closed = True

    def fetch_a(url: str, **kw):
        calls.append(url)
        started.set()
        gate.wait(2)
        return FakeResp(_jpeg_bytes(b"1"))

    def fetch_b(url: str, **kw):
        return FakeResp(_jpeg_bytes(b"2"))

    cc_a = CoverCache(http_get=fetch_a, data_dir=lambda: tmp_path / "a")
    cc_b = CoverCache(http_get=fetch_b, data_dir=lambda: tmp_path / "b")

    u = cover_url("https://lh3.googleusercontent.com/test=w120-h120", 300)
    with ThreadPoolExecutor(max_workers=2) as pool:
        f1 = pool.submit(cc_a.get, u)
        assert started.wait(2)
        f2 = pool.submit(cc_a.get, u)
        time.sleep(0.05)
        gate.set()
        r1, r2 = f1.result(), f2.result()
    assert r1 == r2 and r1[0] == _jpeg_bytes(b"1")
    assert len(calls) == 1

    # cc_b has its own memory & disk cache and sees its own bytes.
    r_b = cc_b.get(u)
    assert isinstance(r_b, tuple) and r_b[0] == _jpeg_bytes(b"2")

    # Host allowlist still rejects disallowed hosts.
    with pytest.raises(ValueError, match="cover host not allowed"):
        cover_url("https://evil.invalid/img.jpg", 300)

    cc_a.close()
    cc_b.close()


def test_feed_cache_isolates_feeds_spares_and_forget(tmp_path, monkeypatch):
    from tapedeck import service
    from tapedeck.feeds import FeedCache
    from tapedeck.runtime import Runtime

    monkeypatch.setenv("TAPEDECK_DATA", str(tmp_path / "data"))
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(tmp_path / "lib"))

    rt_a = Runtime(ytm=FakeYTM(), outside=FakeOutside(), visitor=FakeVisitor(), feeds=FeedCache(spare_quiet=0))
    rt_b = Runtime(ytm=FakeYTM(), outside=FakeOutside(), visitor=FakeVisitor(), feeds=FeedCache(spare_quiet=0))

    try:
        d_a = service.Deck("owner", runtime=rt_a)
        d_b = service.Deck("owner", runtime=rt_b)
        try:
            f_a = d_a.feed()
            assert f_a["shelves"]
            # rt_a populated its own FeedCache; rt_b and default_runtime remain empty.
            assert rt_a.feeds.get("owner") is not None
            assert rt_b.feeds.get("owner") is None
            assert service.default_runtime().feeds.get("owner") is None

            # Wait for any spare build on rt_a and prove default_runtime stayed clean.
            assert rt_a.feeds.wait_for_builds(timeout=5.0)
            assert service.default_runtime().feeds.get("owner") is None

            # Forgetting rt_a does not affect rt_b once rt_b builds its feed.
            f_b = d_b.feed()
            assert f_b["shelves"]
            rt_a.feeds.forget("owner")
            assert rt_a.feeds.get("owner") is None
            assert rt_b.feeds.get("owner") is not None
        finally:
            d_a.close()
            d_b.close()
    finally:
        rt_a.close()
        rt_b.close()


def test_two_create_app_instances_with_explicit_runtimes_do_not_bleed(tmp_path, monkeypatch):
    from tapedeck import service
    from tapedeck.covers import CoverCache
    from tapedeck.feeds import FeedCache
    from tapedeck.runtime import Runtime
    from tapedeck.server import create_app
    from tapedeck.streams import StreamManager

    monkeypatch.setenv("TAPEDECK_DATA", str(tmp_path / "data"))
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(tmp_path / "lib"))

    class FakeResp:
        def __init__(self, body: bytes):
            self.status_code = 200
            self.headers = {"content-type": "image/jpeg"}
            self._body = body

        def iter_content(self, size: int):
            yield self._body

        def close(self):
            pass

    rt1 = Runtime(
        ytm=FakeYTM(),
        outside=FakeOutside(),
        visitor=FakeVisitor(),
        feeds=FeedCache(spare_quiet=0),
        streams=StreamManager(resolve_fn=lambda vid: f"https://one.invalid/{vid}?expire={int(time.time()) + 3600}"),
        covers=CoverCache(http_get=lambda u, **kw: FakeResp(_jpeg_bytes(b"1")), data_dir=lambda: tmp_path / "c1"),
    )
    rt2 = Runtime(
        ytm=FakeYTM(),
        outside=FakeOutside(),
        visitor=FakeVisitor(),
        feeds=FeedCache(spare_quiet=0),
        streams=StreamManager(resolve_fn=lambda vid: f"https://two.invalid/{vid}?expire={int(time.time()) + 3600}"),
        covers=CoverCache(http_get=lambda u, **kw: FakeResp(_jpeg_bytes(b"2")), data_dir=lambda: tmp_path / "c2"),
    )

    try:
        app1 = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False, runtime=rt1)
        app2 = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False, runtime=rt2)
        with TestClient(app1) as c1, TestClient(app2) as c2:
            # Feed builds stay isolated in each app's Runtime.
            assert c1.get("/api/feed", headers=H_OWNER).status_code == 200
            assert rt1.feeds.get("owner") is not None
            assert rt2.feeds.get("owner") is None
            assert service.default_runtime().feeds.get("owner") is None

            # Health state stays isolated in each app's StreamManager.
            rt1.streams.note_stream(False, "vpn-1-down")
            st1 = c1.get("/api/status", headers=H_OWNER).json()
            st2 = c2.get("/api/status", headers=H_OWNER).json()
            assert st1["youtube"]["youtube"] is False
            assert st1["youtube"]["detail"] == "vpn-1-down"
            assert st2["youtube"]["youtube"] is None

            # Cover proxy serves isolated CoverCache bytes per app.
            cover_u = "https://lh3.googleusercontent.com/isolated=w120-h120"
            r1 = c1.get("/api/cover", params={"u": cover_u, "s": "300"}, headers=H_OWNER)
            r2 = c2.get("/api/cover", params={"u": cover_u, "s": "300"}, headers=H_OWNER)
            assert r1.status_code == 200 and r1.content == _jpeg_bytes(b"1")
            assert r2.status_code == 200 and r2.content == _jpeg_bytes(b"2")

            # Prefetch routes into the owning app's StreamManager only.
            assert c1.post("/api/prefetch", headers=H_OWNER, json={"video_ids": ["zzzzzzzzzzz"]}).json()["queued"] == 1
            rt1.streams._prefetch_q.join()
            assert rt1.streams.cached("zzzzzzzzzzz")
            assert not rt2.streams.cached("zzzzzzzzzzz")
    finally:
        rt1.close()
        rt2.close()
