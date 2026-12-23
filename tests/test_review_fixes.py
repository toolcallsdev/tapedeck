"""Failing-first TDD regression tests for all 9 findings from the two-axis code review."""
import os
import sqlite3
import subprocess
import threading
import time
from pathlib import Path

import pytest
from starlette.testclient import TestClient

from tapedeck import bulk, http_pool, server, service, stream
from tapedeck.models import Track, Unreachable
from tapedeck.store import Store


# ---- Fix 1: Store.db thread-safety, Deck.log sibling-close resilience, worker-thread shutdown cleanup ----
def test_store_db_thread_isolation_and_deck_log_survives_sibling_store_close(tmp_path, monkeypatch):
    monkeypatch.setenv("TAPEDECK_DATA", str(tmp_path))
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(tmp_path / "music"))
    (tmp_path / "music").mkdir()

    # Shared Store instance across threads must never leak one thread's connection to another
    shared = Store(tmp_path / "tapedeck.db")
    assert not hasattr(shared, "_last_tid"), "Store must not hold unsynchronized per-thread conn state on self"

    seen: dict[int, sqlite3.Connection] = {}  # the connections themselves: a closed one's id can be given to the next
    barrier = threading.Barrier(2)

    def grab(idx: int):
        barrier.wait(5)
        seen[idx] = shared.db

    t1 = threading.Thread(target=grab, args=(1,))
    t2 = threading.Thread(target=grab, args=(2,))
    t1.start()
    t2.start()
    t1.join(5)
    t2.join(5)
    assert seen[1] is not seen[2], "distinct threads sharing one Store must get distinct SQLite connections"

    # Closing a sibling Store on the same thread must not break a live Deck.log
    deck = service.Deck("owner")
    jid = deck.log.new_job(label="before", actor="owner", status="done")
    assert deck.log.job(jid)["label"] == "before"

    sibling = Store(tmp_path / "tapedeck.db")
    sibling.close()

    # Deck.log must transparently re-acquire a live pooled connection via its Store
    assert deck.log.count() == 0
    assert deck.log.owned() == set()
    assert deck.log.job(jid)["label"] == "before"


def test_lifespan_shutdown_closes_worker_thread_sqlite_conns(tmp_path, monkeypatch):
    monkeypatch.setenv("TAPEDECK_DATA", str(tmp_path))
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(tmp_path / "music"))
    (tmp_path / "music").mkdir()

    worker_conns: list[sqlite3.Connection] = []
    orig_perms = Store.permissions

    def spy_perms(self):
        worker_conns.append(self.db)
        return orig_perms(self)

    monkeypatch.setattr(Store, "permissions", spy_perms)
    app = server.create_app({"owner": "o" * 20, "agent": "a" * 20}, prewarm=False)
    with TestClient(app) as client:
        r = client.get("/api/status", headers={"Authorization": f"Bearer {'o' * 20}"})
        assert r.status_code == 200
        assert worker_conns, "request should have opened a pooled SQLite connection on a worker thread"

    for conn in worker_conns:
        with pytest.raises(sqlite3.ProgrammingError, match="closed"):
            conn.execute("SELECT 1")


# ---- Fix 2: Store.recent_songs() returns metadata from MAX(ts), not MAX(rowid) ----
def test_recent_songs_returns_metadata_from_latest_ts_not_latest_rowid(tmp_path):
    s = Store(tmp_path / "recent.db")
    now = time.time()
    # Insert newer-ts row FIRST (lower rowid), then older-ts row SECOND (higher rowid)
    s.add_event({"video_id": "aaaaaaaaaaa", "title": "Latest Title", "artists": ["Latest Artist"]}, "play", ts=now - 60)
    s.add_event({"video_id": "aaaaaaaaaaa", "title": "Stale Title", "artists": ["Stale Artist"]}, "play", ts=now - 3600)

    recent = s.recent_songs(n=5)
    assert len(recent) == 1
    assert recent[0]["title"] == "Latest Title"
    assert recent[0]["artists"] == ["Latest Artist"]
    assert recent[0]["ts"] == pytest.approx(now - 60)


# ---- Fix 3: Store.top_artists_since() preserves comma-containing lead artist on multi-artist credits ----
def test_top_artists_since_preserves_comma_artist_names(tmp_path):
    s = Store(tmp_path / "artists.db")
    now = time.time()
    s.add_event(
        {
            "video_id": "aaaaaaaaaaa",
            "title": "See You Again",
            "artists": ["Tyler, The Creator", "Kali Uchis"],
            "artist_id": "UCtyler",
        },
        "play",
        ts=now - 10,
    )
    # Single comma-joined string still resolves to the lead artist (matching test_onboarding.py contract)
    s.add_event(
        {"video_id": "bbbbbbbbbbb", "title": "Texas Sun", "artists": ["Khruangbin, Leon Bridges"]},
        "play",
        ts=now - 20,
    )
    s.add_event({"video_id": "alonesong01", "title": "Alone", "artists": ["Earth, Wind & Fire"], "artist_id": "UCewf"}, "play", ts=now - 3000)
    top = s.top_artists_since(now - 3600, n=5)
    assert [a["name"] for a in top] == ["Tyler, The Creator", "Khruangbin", "Earth, Wind & Fire"]


# ---- Fix 4: 3-part song_key in Store.titles() and Deck.autoplay() ----
def test_autoplay_and_store_titles_handle_3part_song_keys(deck_env, outside_fake, monkeypatch):
    ytm = deck_env
    st = Store()
    # Disliked track whose version marker ("Unplugged") lives in `album`, not `title`
    st.add_event(
        {"video_id": "disliked001", "title": "Layla", "artists": ["Eric Clapton"], "album": "Unplugged"},
        "dislike",
    )
    titles = st.titles(["disliked001"])
    assert titles and titles[0].get("album") == "Unplugged"

    # Candidate 1: outside version of the disliked album-tagged track (different video_id / no video_id)
    # Candidate 2: artist-less track with a version marker ("Mystery (Live)" -> 3-part key "mystery||live")
    # Candidate 3: valid unrelated song
    outside_fake.votes = {
        "spotify": [
            {"title": "Layla", "artists": ["Eric Clapton"], "album": "Unplugged"},
            {"title": "Mystery (Live)", "artists": []},
            {"title": "Good Track", "artists": ["Valid Artist"]},
        ]
    }
    monkeypatch.setattr(ytm, "radio", lambda vid, limit=25: [])
    matched_titles: list[str] = []
    orig_match = ytm.match

    def spy_match(want):
        matched_titles.append(want.title)
        return orig_match(want)

    monkeypatch.setattr(ytm, "match", spy_match)

    picks = service.Deck("owner", ytm=ytm).autoplay("seed1234567", n=5)
    pick_titles = [p["title"] for p in picks]
    assert "Layla" not in pick_titles, "disliked track with album-level version tag must be banned"
    assert "Mystery (Live)" not in pick_titles, "artist-less 3-part song_key must be skipped"
    assert "Mystery (Live)" not in matched_titles, "artist-less 3-part song_key must never hit ytm.match()"
    assert "Good Track" in pick_titles


# ---- Fix 5: _LazyMCP failure isolation & lifespan restart safety ----
def test_lazy_mcp_startup_error_does_not_crash_server_and_lifespan_restarts_cleanly(tmp_path, monkeypatch):
    monkeypatch.setenv("TAPEDECK_DATA", str(tmp_path))
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(tmp_path / "music"))
    (tmp_path / "music").mkdir()

    # (a) Startup failure on /mcp must NOT tear down the server's root ASGI lifespan
    import tapedeck.agent as agent_mod

    class BrokenMCP:
        def streamable_http_app(self, **kw):
            async def _app(scope, receive, send):
                raise AssertionError("should not run")

            class _Router:
                def lifespan_context(self, app):
                    import contextlib

                    @contextlib.asynccontextmanager
                    async def _cm():
                        raise RuntimeError("mcp init boom")
                        yield

                    return _cm()

            _app.router = _Router()
            return _app

    monkeypatch.setattr(agent_mod, "build_mcp", lambda: BrokenMCP())
    app_bad = server.create_app({"owner": "o" * 20, "agent": "a" * 20}, prewarm=False)
    mcp_body = {"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}
    mcp_hdrs = {"Authorization": f"Bearer {'a' * 20}", "Accept": "application/json, text/event-stream"}
    with TestClient(app_bad, raise_server_exceptions=False) as client:
        r_mcp = client.post("/mcp", json=mcp_body, headers=mcp_hdrs)
        assert r_mcp.status_code == 500
        # HTTP server lifespan MUST still be healthy after /mcp startup failed
        r_health = client.get("/api/health")
        assert r_health.status_code == 200 and r_health.json()["ok"] is True

    # (b) Restarting lifespan on the same app cleanly re-initializes /mcp
    monkeypatch.undo()
    monkeypatch.setenv("TAPEDECK_DATA", str(tmp_path))
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(tmp_path / "music"))
    app_ok = server.create_app({"owner": "o" * 20, "agent": "a" * 20}, prewarm=False)
    for run in range(2):
        with TestClient(app_ok) as client:
            r = client.post("/mcp", json=mcp_body, headers=mcp_hdrs)
            assert r.status_code == 200, f"lifespan cycle {run + 1} failed: {r.status_code} {r.text}"
            assert "search_music" in r.text


# ---- Fix 6: check_stream() catches Unreachable ----
def test_check_stream_catches_unreachable_from_missing_url(monkeypatch):
    monkeypatch.setattr(service, "resolve_stream", lambda vid, fresh=False: (_ for _ in ()).throw(Unreachable("no audio url")))
    ok, detail = service.check_stream("aaaaaaaaaaa")
    assert ok is False
    assert "Unreachable" in detail and "no audio url" in detail
    assert service._health["youtube"] is False


# ---- Fix 7: Deck.event() wired to Filter.is_private_meta() (blank artists + featured artist_id) ----
def test_deck_event_uses_fail_closed_privacy_for_blank_artists_and_featured_artist_ids(tmp_path, monkeypatch):
    monkeypatch.setenv("TAPEDECK_DATA", str(tmp_path))
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(tmp_path / "music"))
    (tmp_path / "music").mkdir()

    reported: list[str] = []
    monkeypatch.setattr(service, "report_play", reported.append)

    class CreditYTM:
        def __init__(self, rows):
            self.rows = rows

        def song_row(self, vid):
            if vid not in self.rows:
                raise LookupError(vid)
            return self.rows[vid]

        def song(self, vid):
            r = self.song_row(vid)
            return Track(
                title=r["title"],
                artists=[a["name"] for a in r["artists"]],
                video_id=vid,
                artist_id=r["artists"][0].get("id") if r["artists"] else None,
            )

    rows = {
        "collabPriv1": {
            "videoId": "collabPriv1",
            "title": "Collab",
            "artists": [{"name": "Public", "id": "UCpub"}, {"name": "Alias", "id": "UCsecret"}],
        },
        "collabOpen1": {
            "videoId": "collabOpen1",
            "title": "Friendly Collab",
            "artists": [{"name": "Public", "id": "UCpub"}, {"name": "Friend", "id": "UCfriend"}],
        },
    }
    ytm = CreditYTM(rows)
    st = Store()
    # Hide featured artist strictly by channel ID (name does not match "Alias")
    st.add_rule("artist", "Real Name", ref="UCsecret")

    deck = service.Deck("owner", ytm=ytm)

    # (a) Blank artist list fails closed -> never calls report_play
    deck.event({"video_id": "blankArt001", "title": "Blank", "artists": ["  "]}, "play")
    assert reported == []

    # (b) Multi-artist track with hidden featured artist_id -> never calls report_play
    deck.event(
        {"video_id": "collabPriv1", "title": "Collab", "artists": ["Public", "Alias"], "artist_id": "UCpub"},
        "play",
    )
    assert reported == []

    # (c) Multi-artist track with all non-hidden artist_ids -> reported normally
    deck.event(
        {"video_id": "collabOpen1", "title": "Friendly Collab", "artists": ["Public", "Friend"], "artist_id": "UCpub"},
        "play",
    )
    assert reported == ["collabOpen1"]


# ---- Fix 8: TTLCache post-loader exception cleanup + http_pool.reset_thread_session ----
def test_ttlcache_post_loader_error_does_not_wedge_waiters():
    cache = http_pool.TTLCache(max_size=10)
    entered = threading.Event()
    release = threading.Event()

    def leader_load():
        entered.set()
        release.wait(5)
        return "payload"

    def bad_cache_if(_val):
        raise ValueError("predicate failed")

    waiter_out: list = []

    def waiter():
        entered.wait(5)
        # Wait briefly so waiter joins the in-flight entry before leader finishes
        def release_soon():
            time.sleep(0.05)
            release.set()

        threading.Thread(target=release_soon, daemon=True).start()
        try:
            waiter_out.append(("ok", cache.get_or_load("k", 60.0, lambda: "recovered")))
        except Exception as exc:  # noqa: BLE001
            waiter_out.append(("err", exc))

    wt = threading.Thread(target=waiter)
    wt.start()
    with pytest.raises(ValueError, match="predicate failed"):
        cache.get_or_load("k", 60.0, leader_load, cache_if=bad_cache_if)

    wt.join(3)
    assert not wt.is_alive(), "waiter deadlocked after post-loader exception in TTLCache.get_or_load"
    assert waiter_out == [("ok", "recovered")]


def test_http_pool_reset_thread_session_and_stream_uses_it():
    assert hasattr(http_pool, "reset_thread_session"), "http_pool must expose reset_thread_session()"
    s1 = http_pool.thread_session("reset_test", cookies=False)
    http_pool.reset_thread_session("reset_test", cookies=False)
    s2 = http_pool.thread_session("reset_test", cookies=False)
    assert s2 is not s1
    # Verify stream._session() does not reach into http_pool._local directly
    import inspect

    assert "_local" not in inspect.getsource(stream._session)


# ---- Fix 9: Single xmatch_get on bulk-import songs + docker-entrypoint env file check ----
def test_bulk_song_import_calls_xmatch_get_once_per_unique_song(tmp_path):
    db_path = tmp_path / "bulk_xmatch.db"
    s = Store(db_path)
    cached_song = {"title": "Already Cached", "artists": ["Band A"]}
    fresh_song = {"title": "Brand New", "artists": ["Band B"]}
    s.xmatch_put(service.match_key(cached_song), {"video_id": "cached00001", "title": "Already Cached", "artists": ["Band A"]})
    iid = s.start_import("spotify", [("p1", "Mix", [cached_song, fresh_song])], [], [])

    xmatch_gets: list[str] = []

    class CountingStore(Store):
        def xmatch_get(self, k: str):
            xmatch_gets.append(k)
            return super().xmatch_get(k)

    class SimpleYTM:
        def match(self, want: Track):
            return Track(title=want.title, artists=want.artists, video_id="fresh000001")

    state = bulk.run(
        iid,
        "owner",
        SimpleYTM(),
        lambda a: CountingStore(db_path, account=a),
        service.match_cached,
        sleep=lambda _: None,
        match_fresh=service.match_cached_status,
    )
    assert state == "done"
    assert xmatch_gets.count(service.match_key(cached_song)) == 1
    assert xmatch_gets.count(service.match_key(fresh_song)) == 1


def test_docker_entrypoint_skips_token_init_when_env_file_has_tokens(tmp_path):
    repo = Path(__file__).resolve().parents[1]
    entrypoint = repo / "deploy" / "docker-entrypoint.sh"
    fake_bin = tmp_path / "bin"
    fake_bin.mkdir()
    log = tmp_path / "calls.log"
    stub = fake_bin / "tapedeck"
    stub.write_text(f"#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\n", encoding="utf-8")
    stub.chmod(0o755)

    env_file = tmp_path / ".config" / "tapedeck" / "env"
    env_file.parent.mkdir(parents=True)
    env_file.write_text("TAPEDECK_OWNER_TOKEN=o" + "0" * 23 + "\nTAPEDECK_AGENT_TOKEN=a" + "0" * 23 + "\n", encoding="utf-8")

    subprocess.run(
        ["/bin/sh", str(entrypoint), "serve"],
        env={"PATH": f"{fake_bin}:{os.environ['PATH']}", "HOME": str(tmp_path)},
        check=True,
    )
    assert log.read_text(encoding="utf-8").splitlines() == ["serve"]


# ---- Verifier follow-up regressions (from verify-fixes #39) ----
def test_exited_worker_thread_sqlite_conns_are_reaped_on_close_and_new_threads(tmp_path):
    from tapedeck import store as store_mod

    db_path = tmp_path / "reap.db"
    opened: list[sqlite3.Connection] = []
    stores: list[Store] = []
    errors: list[BaseException] = []

    def worker():
        try:
            s = Store(db_path)
            opened.append(s.db)
            stores.append(s)
        except Exception as exc:  # noqa: BLE001
            errors.append(exc)

    threads = [threading.Thread(target=worker) for _ in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join(10)

    assert errors == [], f"worker threads failed: {errors}"
    assert len(opened) == 4

    # Closing worker Stores from the calling thread (the bulk.py pattern) must reap dead pools
    for s in stores:
        s.close()

    for conn in opened:
        with pytest.raises(sqlite3.ProgrammingError, match="closed"):
            conn.execute("SELECT 1")

    with store_mod._POOLS_LOCK:
        dead_left = [e for e in store_mod._ALL_POOLS if (t := e[0]()) is None or not t.is_alive()]
    assert dead_left == []


def test_deck_event_handles_non_list_artists_and_does_not_clobber_fetched_artists(tmp_path, monkeypatch):
    monkeypatch.setenv("TAPEDECK_DATA", str(tmp_path))
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(tmp_path / "music"))
    (tmp_path / "music").mkdir()

    reported: list[str] = []
    monkeypatch.setattr(service, "report_play", reported.append)

    class LookupYTM:
        def song_row(self, vid):
            return {
                "videoId": vid,
                "title": "Real Song",
                "artists": [{"name": "Real Artist", "id": "UCreal"}],
            }

        def song(self, vid):
            return Track(title="Real Song", artists=["Real Artist"], video_id=vid, artist_id="UCreal")

    st = Store()
    st.add_rule("artist", "Hidden", ref="UChidden")
    deck = service.Deck("owner", ytm=LookupYTM())

    # (a) Malformed non-list artists=123 with artist_id present must NOT raise TypeError (500)
    deck.event({"video_id": "badType0001", "title": "Bad", "artists": 123, "artist_id": "UCreal"}, "play")
    # (b) Truthy blank artists=["  "] must NOT overwrite fetched full["artists"] with blank
    deck.event({"video_id": "blankArt002", "title": "Blank", "artists": ["  "]}, "play")
    hist = {h["video_id"]: h["artist"] for h in st.history(10)}
    assert hist["blankArt002"] == "Real Artist"
    assert hist["badType0001"] == "Real Artist"
    # (c) Even when lookup fails, non-list artists=123 fails closed cleanly (no TypeError, no report_play)
    reported.clear()

    class FailingYTM:
        def song_row(self, vid):
            raise LookupError(vid)

        def song(self, vid):
            raise LookupError(vid)

    service.Deck("owner", ytm=FailingYTM()).event(
        {"video_id": "badType0002", "title": "Bad", "artists": 123},
        "play",
    )
    assert reported == []


def test_lazy_mcp_survives_detach_during_off_thread_build(monkeypatch):
    import anyio

    lazy = server._LazyMCP()
    entered_build = threading.Event()
    allow_build_return = threading.Event()
    called = []

    def slow_build():
        entered_build.set()
        allow_build_return.wait(5)

        async def _app(scope, receive, send):
            called.append(scope["path"])

        class _Router:
            def lifespan_context(self, app):
                import contextlib

                @contextlib.asynccontextmanager
                async def _cm():
                    yield

                return _cm()

        _app.router = _Router()
        return _app

    monkeypatch.setattr(server._LazyMCP, "_build_app", staticmethod(slow_build))

    async def scenario():
        shutdown = anyio.Event()
        async with anyio.create_task_group() as outer:
            async def call_mcp():
                await lazy({"type": "http", "path": "/mcp"}, None, None)

            async with anyio.create_task_group() as tg:
                lazy.attach(tg, shutdown, anyio.Lock())
                outer.start_soon(call_mcp)
                while not entered_build.is_set():
                    await anyio.sleep(0.01)
                # Lifespan exits while _build_app() is still running in the worker thread
                shutdown.set()
            lazy.detach()
            allow_build_return.set()

    anyio.run(scenario)
    assert called == ["/mcp"]

