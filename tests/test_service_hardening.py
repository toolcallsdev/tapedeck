"""Hardening & performance seam tests for Wave 2A: models, navidrome, library, service."""
import io
import logging

import pytest
import requests

from tapedeck import navidrome
from tapedeck.models import Track


# ---- Slice 1: models.py & navidrome.py ---------------------------------------------------------
def test_track_to_dict_copies_artists_and_from_dict_normalizes_artists():
    t = Track(title="Loser", artists=["Tame Impala"], duration=210, album="Deadbeat", video_id="aaaaaaaaaaa")
    d = t.to_dict()
    assert d["title"] == "Loser" and d["artists"] == ["Tame Impala"] and d["kind"] == "song"
    d["artists"].append("Mutated")
    assert t.artists == ["Tame Impala"]

    bare = Track.from_dict({"title": "Nights", "artists": "Frank Ocean"})
    assert bare.artists == ["Frank Ocean"] and bare.artist == "Frank Ocean"

    mixed = Track.from_dict({"title": "Collab", "artists": ["Artist A", 123, None, "  ", "Artist B"]})
    assert mixed.artists == ["Artist A", "Artist B"] and mixed.artist == "Artist A, Artist B"

    bad = Track.from_dict({"title": "Bad", "artists": 42})
    assert bad.artists == [] and bad.artist == ""

    empty = Track.from_dict({"title": "None", "artists": None})
    assert empty.artists == []


def test_navidrome_call_scrubs_credentials_from_errors_and_uses_tuple_timeout(monkeypatch):
    monkeypatch.setenv("NAVIDROME_URL", "http://navidrome.local:4533")
    monkeypatch.setenv("NAVIDROME_USER", "secret_admin_user")
    monkeypatch.setenv("NAVIDROME_PASSWORD", "super_secret_pw")
    seen_timeout = []

    def fake_get(url, params=None, timeout=None):
        seen_timeout.append(timeout)
        r = requests.Response()
        r.status_code = 500
        r.reason = "Internal Server Error"
        qs = "&".join(f"{k}={v}" for k, v in (params or {}).items())
        r.url = f"{url}?{qs}"
        return r

    monkeypatch.setattr(navidrome.requests, "get", fake_get)

    buf = io.StringIO()
    handler = logging.StreamHandler(buf)
    log = logging.getLogger("test_navidrome_scrub")
    log.setLevel(logging.ERROR)
    log.addHandler(handler)
    try:
        with pytest.raises(requests.HTTPError) as excinfo:
            navidrome.call("startScan")
        try:
            navidrome.call("startScan")
        except requests.HTTPError:
            log.exception("navidrome scan failed")
    finally:
        log.removeHandler(handler)

    msg = str(excinfo.value)
    logged = buf.getvalue()
    assert seen_timeout == [(3, 10), (3, 10)]
    for text in (msg, logged):
        assert "secret_admin_user" not in text
        assert "u=REDACTED" in text and "t=REDACTED" in text and "s=REDACTED" in text


# ---- Slice 2: library.py -----------------------------------------------------------------------
def test_log_shares_db_without_closing_it_and_counts_by_actor(tmp_path):
    import sqlite3

    from tapedeck.library import Log
    from tapedeck.store import Store

    db_path = tmp_path / "t.db"
    st = Store(db_path)
    try:
        log = Log(db=st.db)
        assert log.db is st.db
        j_owner = log.new_job(label="o", actor="owner", status="done")
        j_sara = log.new_job(label="s", actor="sara", status="done")
        log.add(j_owner, "aaaaaaaaaaa", None, tmp_path / "o.m4a", {"title": "O", "artist": "A"})
        log.add(j_sara, "bbbbbbbbbbb", None, tmp_path / "s.m4a", {"title": "S", "artist": "B"})
        assert log.count() == 2
        assert log.count_for("owner") == 1
        assert log.count_for("sara") == 1
        assert log.count_for("nobody") == 0

        log.close()
        assert st.db.execute("SELECT 1").fetchone()[0] == 1  # borrowed db stays open

        own = Log(db_path)
        assert own.count() == 2
        own.close()
        with pytest.raises(sqlite3.ProgrammingError):
            own.db.execute("SELECT 1")
        assert st.db.execute("SELECT 1").fetchone()[0] == 1  # closing standalone Log didn't touch Store
    finally:
        st.close()


def test_download_atomic_staging_never_leaves_partial_dest_on_cross_fs_error(tmp_path, monkeypatch):
    import errno
    import os
    import shutil
    from pathlib import Path

    from tapedeck import library

    lib_root = tmp_path / "lib"
    dest = library.target_path(lib_root, "Artist", "Album", 1, "Song")
    payload = b"complete-m4a-audio-bytes"

    def fake_fetch(video_id, workdir):
        f = workdir / f"{video_id}.m4a"
        f.write_bytes(payload)
        return f, {}

    monkeypatch.setattr(library, "fetch_audio", fake_fetch)
    monkeypatch.setattr(library, "tag", lambda *a, **k: None)
    monkeypatch.setattr(library, "fetch_cover", lambda url: None)

    real_rename = os.rename
    real_replace = os.replace
    real_copyfileobj = shutil.copyfileobj

    def cross_fs_rename(src, dst, *a, **k):
        if Path(src).parent != Path(dst).parent:
            raise OSError(errno.EXDEV, "Invalid cross-device link")
        return real_rename(src, dst, *a, **k)

    def cross_fs_replace(src, dst, *a, **k):
        if Path(src).parent != Path(dst).parent:
            raise OSError(errno.EXDEV, "Invalid cross-device link")
        return real_replace(src, dst, *a, **k)

    fail_once = [True]

    def failing_copyfileobj(fsrc, fdst, *a, **k):
        if fail_once[0]:
            fail_once[0] = False
            fdst.write(b"truncated")
            raise OSError(errno.ENOSPC, "No space left on device")
        return real_copyfileobj(fsrc, fdst, *a, **k)

    monkeypatch.setattr(os, "rename", cross_fs_rename)
    monkeypatch.setattr(os, "replace", cross_fs_replace)
    monkeypatch.setattr(shutil, "_HAS_FCOPYFILE", False, raising=False)
    monkeypatch.setattr(shutil, "copyfileobj", failing_copyfileobj)

    meta = {"title": "Song", "artist": "Artist", "album": "Album", "track": 1}
    with pytest.raises(OSError):
        library.download(meta, "aaaaaaaaaaa", lib_root)

    assert not dest.exists(), "partial cross-FS write must never leave a live file at dest"
    assert not list(dest.parent.glob("*.part")), ".part staging file must be unlinked in finally"

    got_path, created = library.download(meta, "aaaaaaaaaaa", lib_root)
    assert got_path == dest and created is True
    assert dest.read_bytes() == payload
    assert not list(dest.parent.glob("*.part"))


def test_download_prechecks_existing_dest_and_falls_back_to_info_title(tmp_path, monkeypatch):
    from tapedeck import library

    lib_root = tmp_path / "lib"
    existing = library.target_path(lib_root, "A", "B", 1, "Song")
    existing.parent.mkdir(parents=True)
    existing.write_bytes(b"original")

    calls = []

    def fake_fetch(video_id, workdir):
        calls.append(("fetch", video_id))
        f = workdir / f"{video_id}.m4a"
        f.write_bytes(b"new-audio")
        return f, {"album": "B", "title": "Info Title", "artist": "A"}

    monkeypatch.setattr(library, "fetch_audio", fake_fetch)
    monkeypatch.setattr(library, "fetch_cover", lambda url: calls.append(("cover", url)) or None)
    monkeypatch.setattr(library, "tag", lambda *a, **k: calls.append(("tag",)))

    # (a) Full meta already known: skip fetch_audio, fetch_cover, and tag completely
    p, created = library.download({"title": "Song", "artist": "A", "album": "B", "track": 1}, "vid00000001", lib_root)
    assert p == existing and created is False and calls == []

    # (b) Missing album in meta: fetch_audio runs to discover album, then skips fetch_cover and tag
    p2, created2 = library.download({"title": "Song", "artist": "A", "track": 1}, "vid00000001", lib_root)
    assert p2 == existing and created2 is False and calls == [("fetch", "vid00000001")]

    # (c) Missing title in meta: falls back to info["title"] or video_id
    calls.clear()
    p3, created3 = library.download({"artist": "A"}, "vid00000002", lib_root)
    assert created3 is True and p3.name == "Info Title.m4a"

    def fetch_no_title(video_id, workdir):
        f = workdir / f"{video_id}.m4a"
        f.write_bytes(b"new-audio")
        return f, {"artist": "A"}

    monkeypatch.setattr(library, "fetch_audio", fetch_no_title)
    p4, created4 = library.download({"artist": "A"}, "vid00000003", lib_root)
    assert created4 is True and p4.name == "vid00000003.m4a"


def test_fetch_cover_forces_jpeg_on_google_and_ytimg_urls(monkeypatch):
    from tapedeck import library

    seen = []

    class Resp:
        ok = True
        content = b"\xff\xd8\xffjpeg"

        def close(self):
            pass

    def fake_get(url, **kw):
        seen.append(url)
        return Resp()

    monkeypatch.setattr(library.requests, "get", fake_get)

    assert library.fetch_cover("https://lh3.googleusercontent.com/x=w544-h544-l90-rw") == b"\xff\xd8\xffjpeg"
    assert library.fetch_cover("https://i.ytimg.com/vi_webp/abc/maxresdefault.webp") == b"\xff\xd8\xffjpeg"
    assert library.fetch_cover("https://i.ytimg.com/vi/abc/hq720") == b"\xff\xd8\xffjpeg"

    assert seen == [
        "https://lh3.googleusercontent.com/x=w1200-h1200-l90-rj",
        "https://i.ytimg.com/vi/abc/maxresdefault.jpg",
        "https://i.ytimg.com/vi/abc/hq720.jpg",
    ]


# ---- Slice 3: service.py feed/spare concurrency, _sig, status, private_check -------------------
@pytest.mark.parametrize("action", ["clear", "seed"])
def test_feed_resurrection_blocked_when_history_cleared_or_seeded_mid_build(deck_env, monkeypatch, action):
    import threading

    from tapedeck import service

    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    real_build = service.build

    service._feeds.clear()
    entered = threading.Event()
    release = threading.Event()

    def gated_build(*a, **kw):
        entered.set()
        release.wait(5)
        return real_build(*a, **kw)

    monkeypatch.setattr(service, "build", gated_build)
    done = {}
    t = threading.Thread(target=lambda: done.update(res=service.Deck("owner").feed()))
    t.start()
    assert entered.wait(5), "feed build never entered"
    if action == "clear":
        service.Deck("owner").clear_history()
    else:
        service.Deck("owner").taste_seed([{"artist_id": "UCpick000000000000000001", "name": "Pick"}])
    release.set()
    t.join(5)
    assert not t.is_alive() and done.get("res") is not None
    assert service._feeds.get("owner") is None, f"stale pre-{action} feed resurrected into _feeds"


def test_spare_timer_does_not_retain_deck_is_cancelled_on_clear_and_pops_on_fire(deck_env, monkeypatch):
    import gc
    import threading
    import time
    import weakref

    from tapedeck import service

    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    service.Deck("owner").feed()
    for _ in range(200):
        if not service._spare_lock("owner").locked():
            break
        time.sleep(0.01)

    # (a) Timer does not capture Deck; pops itself from _spare_timers on fire
    monkeypatch.setattr(service, "SPARE_QUIET", 0.08)
    d = service.Deck("owner")
    ref = weakref.ref(d)
    for _ in range(service.FEED_REBUILD_AFTER):
        d.store.add_event({"video_id": "aaaaaaaaaaa", "title": "S", "artists": ["A"]}, "play")
    d._spare_soon()
    del d
    gc.collect()
    assert ref() is None, "_spare_timers retained a strong reference to Deck"

    for _ in range(200):
        with service._spares_guard:
            still_armed = "owner" in service._spare_timers
        if not still_armed and not service._spare_lock("owner").locked():
            break
        time.sleep(0.01)
    with service._spares_guard:
        assert "owner" not in service._spare_timers

    # (b) clear_history cancels and removes armed timer so it never fires
    monkeypatch.setattr(service, "SPARE_QUIET", 0.15)
    fired = []
    real_build = service.build
    monkeypatch.setattr(service, "build", lambda *a, **kw: fired.append(1) or real_build(*a, **kw))
    d2 = service.Deck("owner")
    for _ in range(service.FEED_REBUILD_AFTER):
        d2.store.add_event({"video_id": "bbbbbbbbbbb", "title": "S2", "artists": ["B"]}, "play")
    d2._spare_soon()
    with service._spares_guard:
        assert "owner" in service._spare_timers
    d2.clear_history()
    with service._spares_guard:
        assert "owner" not in service._spare_timers
    time.sleep(0.25)
    assert fired == [], "cancelled pre-clear spare timer fired anyway"

    # (c) _start_spare RuntimeError notifies _spares_guard and clears _spare_again
    real_thread = threading.Thread

    class FailingThread:
        def __init__(self, *a, **kw):
            pass

        def start(self):
            raise RuntimeError("can't start new thread")

    monkeypatch.setattr(service.threading, "Thread", FailingThread)
    with service._spares_guard:
        service._spare_again["owner"] = (True, True)
    notified = threading.Event()

    def waiter():
        with service._spares_guard:
            if service._spares_guard.wait(2):
                notified.set()

    wt = real_thread(target=waiter, daemon=True)
    wt.start()
    time.sleep(0.05)
    service.Deck("owner")._start_spare()
    wt.join(2)
    assert not service._spare_lock("owner").locked()
    with service._spares_guard:
        assert "owner" not in service._spare_again
    assert notified.is_set(), "_start_spare RuntimeError must notify _spares_guard"


def test_expired_feed_refresh_spawns_only_one_thread(deck_env, monkeypatch):
    import threading
    import time

    from tapedeck import service

    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    service.Deck("owner").feed()
    for _ in range(200):
        if not service._spare_lock("owner").locked():
            break
        time.sleep(0.01)

    service._feeds["owner"]["generated"] = time.time() - service.FEED_TTL - 10
    gate = threading.Event()
    refresh_threads = []
    real_thread = service.threading.Thread

    def spy_thread(*a, **kw):
        t = real_thread(*a, **kw)
        if kw.get("name") == "tapedeck-feed-refresh":
            refresh_threads.append(t)
        return t

    real_build = service.build

    def slow_build(*a, **kw):
        gate.wait(5)
        return real_build(*a, **kw)

    monkeypatch.setattr(service.threading, "Thread", spy_thread)
    monkeypatch.setattr(service, "build", slow_build)

    from concurrent.futures import ThreadPoolExecutor

    barrier = threading.Barrier(5)

    def reader():
        barrier.wait(5)
        return service.Deck("owner").feed()

    with ThreadPoolExecutor(max_workers=5) as ex:
        futs = [ex.submit(reader) for _ in range(5)]
        for f in futs:
            assert f.result(timeout=5)["shelves"]
    gate.set()
    for t in refresh_threads:
        t.join(5)
    assert len(refresh_threads) == 1, f"expected 1 refresh thread, got {len(refresh_threads)}"


def test_deck_sig_uses_filter_signature_and_private_check_fails_closed(deck_env, monkeypatch):
    from tapedeck import service

    owner = service.Deck("owner")
    owner.add_rule("album", "MPREb_hidden", ref="Hidden Album")
    sig1 = service.Deck("agent")._sig()
    assert sig1 == service.Deck("agent").filter.signature
    assert "hiddenalbum" in sig1

    # Adding an exemption changes agent feed signature too
    owner.log.ask(owner.log.new_job(label="a", actor="agent"), ["aaaaaaaaaaa"])
    sig2 = service.Deck("agent")._sig()
    assert sig2 != sig1 and sig2 == service.Deck("agent").filter.signature

    # private_check fails closed on TimeoutError and requests.ConnectionError
    def boom_timeout(vid):
        raise TimeoutError("timed out")

    monkeypatch.setattr(deck_env, "song_row", boom_timeout, raising=False)
    assert service.Deck("owner").private_check("aaaaaaaaaaa") is True

    def boom_conn(vid):
        raise requests.ConnectionError("upstream down")

    monkeypatch.setattr(deck_env, "song_row", boom_conn, raising=False)
    assert service.Deck("owner").private_check("aaaaaaaaaaa") is True


# ---- Slice 4: service.py health/VPN switch, prefetch auth + LIFO, single-flight resolve_stream --
def test_vpn_switch_is_locked_reaps_child_handles_bad_cmd_and_oserror(monkeypatch):
    import threading

    from tapedeck import service

    monkeypatch.setitem(service._health, "switch_requested", None)

    # (a) Malformed quote & whitespace-only env values do not crash or stamp cooldown
    for bad in ('bad "quote', "   "):
        monkeypatch.setenv("TAPEDECK_ON_STREAM_BLOCKED", bad)
        service.note_bot_check("aaaaaaaaaaa")
        assert service._health["switch_requested"] is None

    # (b) Popen OSError does not stamp cooldown
    monkeypatch.setenv("TAPEDECK_ON_STREAM_BLOCKED", "switch-vpn")

    def boom_popen(*a, **kw):
        raise OSError("missing binary")

    monkeypatch.setattr(service.subprocess, "Popen", boom_popen)
    service.note_bot_check("aaaaaaaaaaa")
    assert service._health["switch_requested"] is None

    # (c) Concurrent callers spawn strictly 1 Popen and reap the child via wait()
    spawns = []
    reaped = threading.Event()
    started = threading.Event()

    class FakeProc:
        def wait(self):
            reaped.set()
            return 0

    def slow_popen(argv, **kw):
        spawns.append(argv)
        started.set()
        threading.Event().wait(0.05)
        return FakeProc()

    monkeypatch.setattr(service.subprocess, "Popen", slow_popen)
    barrier = threading.Barrier(2)

    def caller():
        barrier.wait(5)
        service.note_bot_check("aaaaaaaaaaa")

    threads = [threading.Thread(target=caller) for _ in range(2)]
    for t in threads:
        t.start()
    for t in threads:
        t.join(5)
    assert len(spawns) == 1, f"expected 1 VPN switch spawn, got {len(spawns)}"
    assert service._health["switch_requested"] is not None
    assert reaped.wait(2), "spawned VPN switch child was not reaped with proc.wait()"


def test_deck_prefetch_is_owner_only(deck_env, monkeypatch):
    from tapedeck import service

    monkeypatch.setattr(service, "prefetch", lambda ids: len(ids))
    with pytest.raises(PermissionError):
        service.Deck("agent").prefetch(["aaaaaaaaaaa"])
    assert service.Deck("owner").prefetch(["aaaaaaaaaaa"]) == 1


def test_prefetch_queue_is_bounded_lifo(monkeypatch):
    from tapedeck import service

    service._prefetch_q.join()
    with service._prefetch_lock:
        service._prefetching.clear()
    monkeypatch.setattr(service, "_streams", {})
    monkeypatch.setattr(service, "_ensure_prefetchers", lambda: None)

    try:
        for i in range(40):
            service.prefetch([f"vid{i:08d}"])
        assert service._prefetch_q.qsize() == 32
        with service._prefetch_lock:
            assert len(service._prefetching) == 32

        popped = []
        while service._prefetch_q.qsize():
            vid = service._prefetch_q.get()
            popped.append(vid)
            service._prefetch_q.task_done()
        assert popped[0] == "vid00000039", f"expected LIFO newest first, got {popped[0]}"
        assert popped[-1] == "vid00000008"
        assert "vid00000000" not in popped
        service._prefetch_q.join()
    finally:
        while service._prefetch_q.qsize():
            service._prefetch_q.get()
            service._prefetch_q.task_done()
        with service._prefetch_lock:
            service._prefetching.clear()


def test_resolve_stream_coalesces_concurrent_calls_protects_fresh_and_guards_expire(monkeypatch):
    import math
    import threading

    from tapedeck import service, stream

    monkeypatch.setattr(service, "_streams", {})
    monkeypatch.setattr(stream, "reset_fast", lambda: None)

    # (a) Concurrent normal calls coalesce into 1 upstream resolve
    calls = []
    entered = threading.Event()
    gate = threading.Event()

    def coalesced_resolve(vid):
        calls.append(vid)
        entered.set()
        gate.wait(5)
        return f"https://ok.invalid/{vid}?expire=9999999999"

    monkeypatch.setattr(stream, "resolve", coalesced_resolve)
    barrier = threading.Barrier(4)
    results = []

    def worker():
        barrier.wait(5)
        results.append(service.resolve_stream("aaaaaaaaaaa"))

    ts = [threading.Thread(target=worker) for _ in range(4)]
    for t in ts:
        t.start()
    assert entered.wait(5)
    threading.Event().wait(0.05)
    gate.set()
    for t in ts:
        t.join(5)
    assert calls == ["aaaaaaaaaaa"]
    assert results == ["https://ok.invalid/aaaaaaaaaaa?expire=9999999999"] * 4

    # (b) Late non-fresh resolve never overwrites a fresh=True resolve
    stale_entered = threading.Event()
    stale_release = threading.Event()
    call_num = [0]

    def racing_resolve(vid):
        call_num[0] += 1
        if call_num[0] == 1:
            stale_entered.set()
            stale_release.wait(5)
            return "https://stale.invalid/b?expire=9999999999"
        return "https://fresh.invalid/b?expire=9999999999"

    monkeypatch.setattr(stream, "resolve", racing_resolve)
    stale_t = threading.Thread(target=lambda: service.resolve_stream("bbbbbbbbbbb"))
    stale_t.start()
    assert stale_entered.wait(5)
    got_fresh = service.resolve_stream("bbbbbbbbbbb", fresh=True)
    assert got_fresh == "https://fresh.invalid/b?expire=9999999999"
    stale_release.set()
    stale_t.join(5)
    assert service._streams["bbbbbbbbbbb"][0] == "https://fresh.invalid/b?expire=9999999999"

    # (c) Non-numeric or NaN expire query params fall back safely without raising ValueError
    monkeypatch.setattr(stream, "resolve", lambda vid: f"https://ok.invalid/{vid}?expire=notanumber")
    u1 = service.resolve_stream("ccccccccccc")
    assert u1 == "https://ok.invalid/ccccccccccc?expire=notanumber"
    assert math.isfinite(service._streams["ccccccccccc"][1])

    monkeypatch.setattr(stream, "resolve", lambda vid: f"https://ok.invalid/{vid}?expire=nan")
    u2 = service.resolve_stream("ddddddddddd")
    assert u2 == "https://ok.invalid/ddddddddddd?expire=nan"
    assert math.isfinite(service._streams["ddddddddddd"][1])


# ---- Slice 5: service.py download worker, run_job, undo_job ------------------------------------
def test_download_worker_survives_sqlite_error_and_processes_next_job(deck_env, monkeypatch, tmp_path):
    import sqlite3

    from tapedeck import service
    from tapedeck.library import Log

    log = Log()
    try:
        j1 = log.new_job(label="fail1", status="queued")
        j2 = log.new_job(label="ok2", status="queued")
    finally:
        log.close()

    real_expand = service.expand

    def fake_expand(items, ytm, say=lambda msg: None, lost=None):
        if items[0]["video_id"] == "fail0000001":
            raise RuntimeError("boom")
        return real_expand(items, ytm, say)

    def fake_download(meta, video_id, root):
        p = root / "A" / "B" / f"{video_id}.m4a"
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(b"audio")
        return p, True

    real_update = Log.update_job
    real_close = Log.close
    closed_count = [0]

    def flaky_update(self, job, **fields):
        if job == j1 and fields.get("status") == "failed":
            raise sqlite3.OperationalError("database is locked")
        return real_update(self, job, **fields)

    def spy_close(self):
        closed_count[0] += 1
        return real_close(self)

    monkeypatch.setattr(service, "expand", fake_expand)
    monkeypatch.setattr(service, "download", fake_download)
    monkeypatch.setattr(Log, "update_job", flaky_update)
    monkeypatch.setattr(Log, "close", spy_close)

    service._jobs.put((j1, [{"video_id": "fail0000001"}]))
    service._jobs.put((j2, [{"video_id": "ok000000002"}]))
    service._jobs.put((None, None))
    service._work()

    check = Log()
    try:
        assert check.job(j2)["status"] == "done"
        assert check.job(j2)["done"] == 1
    finally:
        check.close()
    assert closed_count[0] >= 2, "worker must close Log after each job"


def test_run_job_classifies_bot_check_skips_scan_when_none_created_and_skips_early_pause(
    deck_env, monkeypatch, tmp_path
):
    from tapedeck import config, service
    from tapedeck.library import Log

    scans = []
    pauses = []
    bot_checks = []
    monkeypatch.setattr(navidrome, "configured", lambda: True)
    monkeypatch.setattr(navidrome, "scan", lambda: scans.append(1) or "ok")
    monkeypatch.setattr(config, "pause", lambda: pauses.append(1))
    monkeypatch.setattr(service, "note_bot_check", lambda vid: bot_checks.append(vid))

    log = Log()
    try:
        # (a) yt-dlp bot check error triggers note_bot_check and skips navidrome scan
        t_bot = Track(title="Bot", artists=["A"], video_id="bot00000001")

        def bot_fetch(meta, vid, root):
            raise RuntimeError("ERROR: Sign in to confirm you're not a bot")

        _, done, failed = service.run_job([t_bot], log, deck_env, fetch=bot_fetch)
        assert done == 0 and len(failed) == 1
        assert bot_checks == ["bot00000001"]
        assert scans == []

        # (b) Already owned in log + already in library (created=False): 0 scans, 0 pauses
        owned_file = tmp_path / "lib" / "A" / "B" / "owned.m4a"
        owned_file.parent.mkdir(parents=True, exist_ok=True)
        owned_file.write_bytes(b"old")
        j0 = log.new_job(label="pre", status="done")
        log.add(j0, "own00000001", None, owned_file, {"title": "Owned", "artist": "A"})

        t_own = Track(title="Owned", artists=["A"], video_id="own00000001")
        t_disk = Track(title="OnDisk", artists=["A"], video_id="dsk00000002")
        _, done2, failed2 = service.run_job(
            [t_own, t_disk], log, deck_env, fetch=lambda m, v, r: (owned_file, False)
        )
        assert done2 == 2 and failed2 == []
        assert scans == [], "must not call navidrome.scan when 0 files were created"
        assert pauses == [], "must not pause when no track was actually downloaded"

        # (c) First track already owned, next two created: pause only between created #1 and #2, scan once
        t_new1 = Track(title="New1", artists=["A"], video_id="new00000003")
        t_new2 = Track(title="New2", artists=["A"], video_id="new00000004")

        def ok_fetch(meta, vid, root):
            p = root / "A" / "B" / f"{vid}.m4a"
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(b"new")
            return p, True

        _, done3, failed3 = service.run_job([t_own, t_new1, t_new2], log, deck_env, fetch=ok_fetch)
        assert done3 == 3 and failed3 == []
        assert len(pauses) == 1, f"expected 1 pause (skipping before first download), got {len(pauses)}"
        assert len(scans) == 1
    finally:
        log.close()


def test_undo_job_is_async_scan_toctou_safe_and_never_rmdirs_library_root(deck_env, monkeypatch, tmp_path):
    import errno
    import threading
    import time
    from pathlib import Path

    from tapedeck import config, service
    from tapedeck.library import Log

    lib_root = config.library()
    lib_root.mkdir(parents=True, exist_ok=True)

    # (a) Async Navidrome scan does not stall undo_job
    scan_started = threading.Event()
    scan_release = threading.Event()
    monkeypatch.setattr(navidrome, "configured", lambda: True)

    def blocking_scan():
        scan_started.set()
        scan_release.wait(5)
        return "ok"

    monkeypatch.setattr(navidrome, "scan", blocking_scan)

    log = Log()
    try:
        song = lib_root / "Artist" / "Album" / "01 Song.m4a"
        song.parent.mkdir(parents=True, exist_ok=True)
        song.write_bytes(b"audio")
        j1 = log.new_job(label="j1", status="done")
        log.add(j1, "aaaaaaaaaaa", None, song, {"title": "Song", "artist": "Artist", "album": "Album"})

        t0 = time.monotonic()
        removed = service.undo_job(j1, log)
        elapsed = time.monotonic() - t0
        assert removed == 1 and elapsed < 0.5, f"undo_job blocked {elapsed:.2f}s on Navidrome scan"
        assert not song.exists() and not song.parent.exists() and not song.parent.parent.exists()
        assert lib_root.exists()
        assert log.job(j1)["status"] == "undone"
        assert scan_started.wait(2), "async Navidrome scan never started"
        scan_release.set()

        # (b) TOCTOU FileNotFoundError on unlink and ENOTEMPTY on rmdir still reach forget_job
        monkeypatch.setattr(navidrome, "configured", lambda: False)
        f_vanish = lib_root / "Artist2" / "Album2" / "01 Gone.m4a"
        f_busy = lib_root / "Artist2" / "Album2" / "02 Busy.m4a"
        f_vanish.parent.mkdir(parents=True, exist_ok=True)
        f_vanish.write_bytes(b"1")
        f_busy.write_bytes(b"2")
        j2 = log.new_job(label="j2", status="done")
        log.add(j2, "bbbbbbbbbbb", None, f_vanish, {"title": "Gone", "artist": "Artist2"})
        log.add(j2, "ccccccccccc", None, f_busy, {"title": "Busy", "artist": "Artist2"})

        real_unlink = Path.unlink
        real_rmdir = Path.rmdir

        def racing_unlink(self, *a, **kw):
            if self == f_vanish:
                raise FileNotFoundError("vanished mid-undo")
            return real_unlink(self, *a, **kw)

        def racing_rmdir(self, *a, **kw):
            if self == f_busy.parent:
                raise OSError(errno.ENOTEMPTY, "Directory not empty")
            return real_rmdir(self, *a, **kw)

        monkeypatch.setattr(Path, "unlink", racing_unlink)
        monkeypatch.setattr(Path, "rmdir", racing_rmdir)

        removed2 = service.undo_job(j2, log)
        assert removed2 == 1
        assert log.job(j2)["status"] == "undone" and log.job_files(j2) == []

        # (c) Legacy shallow path directly inside library root never removes library root
        monkeypatch.setattr(Path, "unlink", real_unlink)
        monkeypatch.setattr(Path, "rmdir", real_rmdir)
        shallow_root = tmp_path / "empty_lib"
        shallow_root.mkdir()
        monkeypatch.setenv("TAPEDECK_LIBRARY", str(shallow_root))
        shallow = shallow_root / "shallow.m4a"
        shallow.write_bytes(b"x")
        j3 = log.new_job(label="j3", status="done")
        log.add(j3, "ddddddddddd", None, shallow, {"title": "Shallow", "artist": "X"})
        assert service.undo_job(j3, log) == 1
        assert not shallow.exists()
        assert shallow_root.exists(), "undo_job must never rmdir config.library()"
        assert log.job(j3)["status"] == "undone"
    finally:
        scan_release.set()
        log.close()


@pytest.mark.parametrize("away", ["the folder is gone", "an empty mount point stays", "the settings name another folder now"])
def test_undo_while_the_music_drive_is_away_changes_nothing(deck_env, monkeypatch, tmp_path, away):
    from tapedeck import config, service
    from tapedeck.library import Log

    drive = config.library()
    songs = [drive / "Artist" / "Album" / f"0{i} Song.m4a" for i in (1, 2)]
    songs[0].parent.mkdir(parents=True)
    log = Log()
    job = log.new_job(label="Album", status="done")
    for vid, song in zip(("aaaaaaaaaaa", "bbbbbbbbbbb"), songs, strict=True):
        song.write_bytes(b"audio")
        log.add(job, vid, None, song, {"title": "Song", "artist": "Artist", "album": "Album"})

    drive.rename(tmp_path / "in a drawer")
    if away == "an empty mount point stays":
        drive.mkdir()
    elif away == "the settings name another folder now":
        (tmp_path / "other" / "Someone").mkdir(parents=True)
        monkeypatch.setenv("TAPEDECK_LIBRARY", str(tmp_path / "other"))
    with pytest.raises(ValueError, match="Connect its drive"):
        service.Deck("owner").undo(job)
    assert log.job_files(job) == songs and log.job(job)["status"] == "done"

    if drive.exists():
        drive.rmdir()
    (tmp_path / "in a drawer").rename(drive)
    songs[0].unlink()  # by hand: that one is really gone, and doesn't keep the rest from being undone
    assert service.Deck("owner").undo(job) == 1
    assert not songs[1].exists() and log.job_files(job) == [] and log.job(job)["status"] == "undone"


def test_undo_takes_the_songs_that_are_there_and_keeps_those_on_a_drive_that_is_away(deck_env, tmp_path):
    from tapedeck import config, service
    from tapedeck.library import Log

    drive, now = config.library(), tmp_path / "new folder"  # changed while it was downloading, or since
    away, here = (root / "Artist" / "Album" / f"0{i} Song.m4a" for i, root in enumerate((drive, now), 1))
    log = Log()
    job = log.new_job(label="Album", status="done")
    for vid, song in (("aaaaaaaaaaa", away), ("bbbbbbbbbbb", here)):
        song.parent.mkdir(parents=True)
        song.write_bytes(b"audio")
        log.add(job, vid, None, song, {"title": "Song", "artist": "Artist", "album": "Album"})
    drive.rename(tmp_path / "in a drawer")
    assert service.Deck("owner").undo(job) == 1
    assert not here.exists() and log.job_files(job) == [away] and log.job(job)["status"] == "done"
    (tmp_path / "in a drawer").rename(drive)
    assert service.Deck("owner").undo(job) == 1
    assert not away.exists() and log.job_files(job) == [] and log.job(job)["status"] == "undone"


# ---- Slice 6: privacy/data bugs, visitor/imports locks, smoothness wins ------------------------
def test_event_enriches_partial_payload_for_album_and_artist_id_privacy_rules(deck_env, monkeypatch):
    from tapedeck import service

    def rich_song(vid):
        if vid == "albSec00001":
            return Track(title="S", artists=["Public"], video_id=vid, album="Secret Album", album_id="MPREb_secret")
        return Track(title="S2", artists=["Alias"], video_id=vid, artist_id="UCsecretArtist")

    monkeypatch.setattr(deck_env, "song", rich_song)
    owner = service.Deck("owner")
    owner.add_rule("album", "MPREb_secret", ref="Secret Album")
    owner.add_rule("artist", "Real Name", ref="UCsecretArtist")

    # Partial payloads have title+artists but omit album/album_id/artist_id
    owner.event({"video_id": "albSec00001", "title": "S", "artists": ["Public"]}, "like")
    owner.event({"video_id": "albSec00001", "title": "S", "artists": ["Public"]}, "play")
    owner.event({"video_id": "artSec00002", "title": "S2", "artists": ["Alias"]}, "like")
    owner.event({"video_id": "artSec00002", "title": "S2", "artists": ["Alias"]}, "play")
    service._visitor_q.join()

    assert "albSec00001" not in service._visitor.reported
    assert "artSec00002" not in service._visitor.reported
    agent_likes = [t["video_id"] for t in service.Deck("agent").likes()]
    assert "albSec00001" not in agent_likes
    assert "artSec00002" not in agent_likes


def test_autoplay_filters_hidden_tracks_for_agents_and_does_not_count_cached_xmatch_as_resolve(
    deck_env, outside_fake, monkeypatch
):
    from tapedeck import service
    from tapedeck.store import Store

    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    owner = service.Deck("owner")
    owner.add_rule("artist", "Artist0")

    agent_picks = service.Deck("agent").autoplay("seedSong001", n=10)
    assert agent_picks
    assert all("Artist0" not in (t.get("artists") or []) for t in agent_picks)

    # Cached xmatch misses must not consume the `2 * n` uncached resolve budget
    st = Store()
    votes = []
    for i in range(4):
        cand = {"title": f"Cached Miss {i}", "artists": [f"M{i}"], "spotify_id": f"spM{i}"}
        st.xmatch_put(service.match_key(cand), None)
        votes.append(cand)
    votes.append({"title": "Fifth Uncached Hit", "artists": ["Winner"], "spotify_id": "spWIN"})
    outside_fake.votes = {"spotify": votes}
    monkeypatch.setattr(deck_env, "radio", lambda vid, limit=25: [])

    picks = service.Deck("owner").autoplay("seedSong001", n=2)
    assert [t["title"] for t in picks] == ["Fifth Uncached Hit"]


def test_playlist_slot_rejects_bool_nan_inf_and_negative_and_album_handles_missing_artist_name(
    deck_env, monkeypatch
):
    from tapedeck import service

    d = service.Deck("owner")
    pid = d.create_playlist("List")["id"]
    track = {"video_id": "aaaaaaaaaaa", "title": "Song", "artists": ["A"]}
    item_id = d.add_playlist_item(pid, track, 0)["id"]

    for bad_slot in (True, False, float("nan"), float("inf"), float("-inf"), -1, -0.5):
        with pytest.raises(ValueError):
            d.add_playlist_item(pid, track, bad_slot)
        with pytest.raises(ValueError):
            d.move_playlist_item(pid, item_id, bad_slot)

    assert d.move_playlist_item(pid, item_id, 2.5) is True

    monkeypatch.setattr(
        deck_env,
        "album",
        lambda aid: {"title": "Alb", "year": "2025", "artists": [{"id": "UC1"}, {"name": "Real"}, None], "thumbnails": []},
        raising=False,
    )
    monkeypatch.setattr(deck_env, "album_tracks", lambda aid: [], raising=False)
    alb = d.album("MPREb_test")
    assert alb["artists"] == ["Real"]


def test_shared_visitor_does_not_hold_lock_across_init(deck_env, monkeypatch):
    from tapedeck import service

    monkeypatch.setattr(deck_env, "_pace", lambda: None, raising=False)
    monkeypatch.setattr(service, "_visitor", None)
    lock_held = []

    class SpyVisitor:
        def __init__(self, path, pace):
            lock_held.append(service._visitor_lock.locked())

    monkeypatch.setattr(service, "Visitor", SpyVisitor)
    v = service.shared_visitor()
    assert isinstance(v, SpyVisitor)
    assert lock_held == [False], "shared_visitor must not hold _visitor_lock during Visitor() network init"


def test_imports_lock_not_held_across_sqlite_and_recovers_from_thread_start_failure(deck_env, monkeypatch):
    from tapedeck import exports, importer, service
    from tapedeck.store import Store

    # (a) import_playlist: _imports_lock not held during create_playlist; Thread.start failure marks playlist failed
    lock_during_create = []
    real_create = Store.create_playlist

    def spy_create(self, *a, **kw):
        lock_during_create.append(service._imports_lock.locked())
        return real_create(self, *a, **kw)

    monkeypatch.setattr(Store, "create_playlist", spy_create)
    monkeypatch.setattr(
        importer,
        "read_link",
        lambda link, ytm: ("youtube", "Gym", [Track(title="T", artists=["A"], video_id="aaaaaaaaaaa")], False),
    )

    class FailingThread:
        def __init__(self, *a, **kw):
            pass

        def start(self):
            raise RuntimeError("thread limit")

    monkeypatch.setattr(service.threading, "Thread", FailingThread)
    with pytest.raises(RuntimeError, match="thread limit"):
        service.Deck("owner").import_playlist("https://music.youtube.com/playlist?list=PLgym")
    assert lock_during_create == [False], "_imports_lock must not be held during Store.create_playlist"
    playlists = Store().playlists()
    assert len(playlists) == 1 and playlists[0]["state"] == "failed"
    with service._imports_lock:
        assert service._imports == []

    # (b) import_library: _imports_lock not held during start_import; Thread.start failure marks import failed
    lock_during_start_import = []
    real_start_import = Store.start_import

    def spy_start_import(self, *a, **kw):
        lock_during_start_import.append(service._imports_lock.locked())
        return real_start_import(self, *a, **kw)

    monkeypatch.setattr(Store, "start_import", spy_start_import)
    fake_lib = exports.Library(
        service="spotify",
        playlists=[exports.Playlist(key="p1", name="P1", songs=[Track(title="S", artists=["A"])])],
        likes=[],
        artists=[],
    )
    monkeypatch.setattr(exports, "read", lambda exp: fake_lib)
    with pytest.raises(RuntimeError, match="thread limit"):
        service.Deck("owner").import_library(exports.Export.from_files({}))
    assert lock_during_start_import == [False], "_imports_lock must not be held during Store.start_import"
    summary = Store().import_summary()
    assert summary is not None and summary["state"] == "failed"
    with service._imports_lock:
        assert service._imports == []


def test_deck_smoothness_shared_db_lazy_attrs_likes_profile_and_parallel_portraits(deck_env, monkeypatch):
    import time

    from tapedeck import service
    from tapedeck.store import Store

    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    d = service.Deck("owner")
    assert d.log.db is d.store.db, "Deck must share one SQLite connection between Store and Log"
    assert "rules_list" not in d.__dict__ and "filter" not in d.__dict__ and "perms" not in d.__dict__
    d.search("hello")
    assert "rules_list" not in d.__dict__ and "filter" not in d.__dict__ and "perms" not in d.__dict__

    # Deck.likes() uses store.liked_tracks() and avoids track_scores() / extra liked()
    d.store.add_event({"video_id": "likedSong01", "title": "Liked", "artists": ["Fav"]}, "like")
    monkeypatch.setattr(
        Store, "track_scores", lambda *a, **kw: (_ for _ in ()).throw(AssertionError("should not call track_scores"))
    )
    monkeypatch.setattr(
        Store, "liked", lambda *a, **kw: (_ for _ in ()).throw(AssertionError("should not call store.liked"))
    )
    likes = d.likes()
    assert [t["video_id"] for t in likes] == ["likedSong01"] and likes[0]["liked"] is True

    # Deck.profile() uses playlist_covers_many() (no N+1 playlist_covers) and count_for() for non-admin
    d.store.add_account("sara")
    sara = service.Deck("owner", account="sara")
    p1 = sara.store.create_playlist("One")
    p2 = sara.store.create_playlist("Two")
    sara.store.add_playlist_items(p1, [{"video_id": "aaaaaaaaaaa", "title": "A", "artists": ["X"], "cover": "https://c/1"}])
    sara.store.add_playlist_items(p2, [{"video_id": "bbbbbbbbbbb", "title": "B", "artists": ["Y"], "cover": "https://c/2"}])

    monkeypatch.setattr(
        Store, "playlist_covers", lambda *a, **kw: (_ for _ in ()).throw(AssertionError("N+1 playlist_covers called"))
    )
    count_for_calls = []
    real_count_for = sara.log.count_for
    monkeypatch.setattr(sara.log, "count_for", lambda actor: count_for_calls.append(actor) or real_count_for(actor))
    prof = sara.profile()
    assert count_for_calls == ["sara"]
    assert {p["id"]: p["covers"] for p in prof["playlists"]} == {p1: ["https://c/1"], p2: ["https://c/2"]}

    # Parallel portrait fetches in profile() and taste_suggest()
    for i in range(4):
        sara.store.add_event(
            {"video_id": f"artSong000{i}", "title": f"S{i}", "artists": [f"Artist{i}"], "artist_id": f"UCart{i:018d}"},
            "play",
        )

    def slow_artist(aid):
        time.sleep(0.08)
        return {"name": aid, "thumbnails": [{"url": f"https://lh3.googleusercontent.com/{aid}=w60-h60"}]}

    monkeypatch.setattr(deck_env, "artist", slow_artist)
    t0 = time.monotonic()
    prof2 = sara.profile()
    elapsed = time.monotonic() - t0
    assert len(prof2["top_artists"]) == 4
    assert all(a["cover"] for a in prof2["top_artists"])
    assert elapsed < 0.25, f"expected parallel portrait fetch (<0.25s for 4x0.08s), took {elapsed:.2f}s"
