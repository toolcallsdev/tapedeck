"""Performance budget regression tests inspired by Aurral's `.tests/perf/scenarios.ts`.

Asserts tight SQLite query count budgets and zero redundant upstream YTM calls on warm read endpoints
(`/api/feed`, `/api/library`, `/api/flows`) so N+1 regressions fail fast.
"""
from __future__ import annotations

import contextlib
import sqlite3
import time

import pytest
from starlette.testclient import TestClient

from tapedeck import service, store
from tapedeck.library import Log
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER = "owner-token-0123456789"
AGENT = "agent-token-0123456789"
H_OWNER = {"Authorization": f"Bearer {OWNER}"}


@contextlib.contextmanager
def count_sqlite_queries(monkeypatch):
    """Instrument every SQLite statement executed on existing & newly opened connections."""
    queries: list[str] = []
    orig_open = store._open_conn

    def attach(conn: sqlite3.Connection) -> sqlite3.Connection:
        def trace(sql: str) -> None:
            stripped = sql.strip().upper()
            if stripped.startswith(("PRAGMA", "BEGIN", "COMMIT", "ROLLBACK", "SAVEPOINT", "RELEASE")):
                return
            queries.append(sql)

        conn.set_trace_callback(trace)
        return conn

    def wrapped_open(path):
        return attach(orig_open(path))

    monkeypatch.setattr(store, "_open_conn", wrapped_open)
    # Also attach to already-pooled connections
    with store._POOLS_LOCK:
        for _, conns, lock in store._ALL_POOLS:
            with lock:
                for db, _ in conns.values():
                    attach(db)
    try:
        yield queries
    finally:
        with store._POOLS_LOCK:
            for _, conns, lock in store._ALL_POOLS:
                with lock:
                    for db, _ in conns.values():
                        with contextlib.suppress(sqlite3.Error):
                            db.set_trace_callback(None)


@pytest.fixture
def perf_client(deck_env, tmp_path, monkeypatch):
    # Seed a realistic account: 60 library files, 20 listening events, 12 flows x 15 tracks
    st = Store()
    log = Log(store=st)
    now = time.time()
    lib_dir = tmp_path / "lib"
    lib_dir.mkdir(parents=True, exist_ok=True)

    for i in range(60):
        vid = f"libPerf{i:04d}"[:11]
        p = lib_dir / f"track_{i:03d}.m4a"
        p.write_bytes(b"0")
        log.add(
            None,
            vid,
            None,
            p,
            {"title": f"Library Track {i}", "artist": f"Artist {i % 15}", "album": f"Album {i % 10}",
             "cover": f"https://lh3.googleusercontent.com/c{i}=w60-h60"},
        )
    for i in range(20):
        vid = f"libPerf{i:04d}"[:11]
        st.add_event(
            {"video_id": vid, "title": f"Library Track {i}", "artists": [f"Artist {i % 15}"],
             "album": f"Album {i % 10}", "album_id": f"MPREb_alb{i % 10:02d}",
             "artist_id": f"UC{i % 15:022d}", "duration": 210},
            "finish",
            ts=now - (i + 1) * 3600,
        )
    for f_idx in range(12):
        flow = st.create_flow(
            f"Perf Flow {f_idx}",
            "discover-weekly",
            True,
            {"size": 15, "mix": {"discover": 100, "library": 0, "trending": 0, "artists_tags": 0, "new_releases": 0, "favorites": 0},
             "seed_artists": [], "include_tags": [], "skip_tags": [], "year_min": None, "year_max": None,
             "deeper_cuts": False, "exclude_from_taste": False, "schedule": {"days": [5], "hour": 0}},
        )
        tracks = [
            {
                "video_id": f"fl{f_idx:02d}trk{j:04d}"[:11],
                "title": f"Flow {f_idx} Track {j}",
                "artists": [f"FlowArt {j}"],
                "cover": f"https://lh3.googleusercontent.com/f{f_idx}_{j}=w60-h60",
                "source": "discover",
                "reason": "Picked for your taste",
            }
            for j in range(15)
        ]
        st.save_flow_tracks(flow["id"], tracks, [f"flowart{j}" for j in range(5)], refreshed_at=now)

    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        yield c, deck_env


def test_warm_feed_zero_upstream_calls_and_tight_sqlite_budget(perf_client, monkeypatch):
    client, fake_ytm = perf_client

    # Cold feed builds & warms cache
    r_cold = client.get("/api/feed", headers=H_OWNER)
    assert r_cold.status_code == 200
    service.default_runtime().feeds.wait_for_builds(timeout=5.0)

    # Reset upstream call counter before measuring warm read
    fake_ytm.calls.clear()
    with count_sqlite_queries(monkeypatch) as queries:
        r_warm = client.get("/api/feed", headers=H_OWNER)
    assert r_warm.status_code == 200
    body = r_warm.json()
    assert len(body["shelves"]) > 0
    assert 3 <= len(body["start_with_song"]) <= 6

    # Zero redundant upstream YTM calls on warm feed!
    assert fake_ytm.calls == [], f"warm /api/feed made redundant YTM calls: {fake_ytm.calls}"
    # Tight SQLite query budget (no N+1 per shelf or track)
    assert len(queries) <= 25, f"warm /api/feed executed {len(queries)} SQLite queries (budget <= 25):\n" + "\n".join(queries)


def test_warm_library_no_n_plus_one(perf_client, monkeypatch):
    client, fake_ytm = perf_client
    # Warm once
    assert client.get("/api/library?limit=200", headers=H_OWNER).status_code == 200

    fake_ytm.calls.clear()
    with count_sqlite_queries(monkeypatch) as queries:
        r = client.get("/api/library?limit=200", headers=H_OWNER)
    assert r.status_code == 200
    assert len(r.json()) == 60
    assert fake_ytm.calls == []
    assert len(queries) <= 10, f"warm /api/library executed {len(queries)} SQLite queries (budget <= 10):\n" + "\n".join(queries)


def test_warm_flows_no_n_plus_one(perf_client, monkeypatch):
    client, fake_ytm = perf_client
    # Warm once
    assert client.get("/api/flows", headers=H_OWNER).status_code == 200

    fake_ytm.calls.clear()
    with count_sqlite_queries(monkeypatch) as queries:
        r = client.get("/api/flows", headers=H_OWNER)
    assert r.status_code == 200
    body = r.json()
    assert len(body["flows"]) == 12
    assert all(f["track_count"] == 15 and len(f["covers"]) == 4 for f in body["flows"])
    assert fake_ytm.calls == []
    # O(1) SQLite queries regardless of having 12 flows x 15 tracks (180 rows)
    assert len(queries) <= 10, f"warm /api/flows executed {len(queries)} SQLite queries (budget <= 10):\n" + "\n".join(queries)
