"""TDD seam tests for Wave 1A hardening: store.py, privacy.py, recap.py."""
import contextlib
import os
import sqlite3
import threading

import pytest

from tapedeck import store
from tapedeck.library import Log
from tapedeck.store import Store, close_thread_conns, connect


# ---- Slice 1: thread-local SQLite connection pool + close semantics -----------------------------------------------
def test_pool_reuses_connection_per_thread_and_isolates_across_threads(tmp_path):
    db_path = tmp_path / "pool.db"
    s1 = Store(db_path)
    s2 = Store(db_path)
    c_direct = connect(db_path)
    assert s1.db is s2.db, "same thread reuses one pooled connection"
    assert c_direct is s1.db, "connect() shares the thread-local connection (so Log and Store share one)"
    # unpooled option opens a separate connection
    dedicated = connect(db_path, pooled=False)
    try:
        assert dedicated is not s1.db
    finally:
        dedicated.close()

    other_ids = []

    def worker():
        sw = Store(db_path)
        other_ids.append(id(sw.db))
        close_thread_conns()

    t = threading.Thread(target=worker)
    t.start()
    t.join()
    assert other_ids and other_ids[0] != id(s1.db), "worker thread gets its own connection"


def test_pool_never_reuses_stale_fd_after_unlink_and_recreate(tmp_path):
    db_path = tmp_path / "recreate.db"
    s1 = Store(db_path)
    s1.add_account("alice")
    old_conn = s1.db
    # Unlink and create a brand-new DB at the exact same path (new inode)
    for suffix in ("", "-wal", "-shm"):
        p = tmp_path / f"recreate.db{suffix}"
        if p.exists():
            os.unlink(p)
    s2 = Store(db_path)
    assert s2.db is not old_conn
    assert s2.accounts() == [], "recreated DB must not read stale unlinked FD"


@pytest.mark.skipif(os.name != "posix", reason="on Windows the profile folder keeps other accounts out")
def test_only_the_account_that_runs_the_server_can_read_the_database(tmp_path):
    """A new database and one an earlier version left open to others: tokens and everyone's history are in there."""
    umask = os.umask(0o022)  # what macOS and most Linux systems give an account
    try:
        earlier = sqlite3.connect(tmp_path / "earlier.db")
        earlier.execute("PRAGMA journal_mode=WAL")
        earlier.execute("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT)")  # still open: its -wal and -shm stay
        for name in ("earlier.db", "new.db"):
            Store(tmp_path / name).set_backrooms({"token": "x"})
    finally:
        os.umask(umask)
    modes = {p.name: oct(p.stat().st_mode & 0o777) for p in tmp_path.iterdir()}
    assert modes == {f"{name}.db{end}": "0o600" for name in ("earlier", "new") for end in ("", "-wal", "-shm")}
    earlier.close()


def test_store_close_closes_connection_and_evicts_while_siblings_keep_working(tmp_path):
    db_path = tmp_path / "close.db"
    sibling = Store(db_path)
    sibling.add_account("alice")
    ephemeral = Store(db_path)
    assert ephemeral.db is sibling.db

    ephemeral.close()
    with pytest.raises(sqlite3.ProgrammingError, match="closed"):
        ephemeral.db.execute("SELECT 1")

    # Another live Store on the same thread transparently re-acquires a fresh connection
    assert [a["name"] for a in sibling.accounts()] == ["alice"]


def test_store_context_manager_and_close_thread_conns(tmp_path):
    db_path = tmp_path / "ctx.db"
    with Store(db_path) as s:
        s.add_account("bob")
        conn_inside = s.db
    with pytest.raises(sqlite3.ProgrammingError, match="closed"):
        conn_inside.execute("SELECT 1")

    s2 = Store(db_path)
    conn2 = s2.db
    close_thread_conns()
    with pytest.raises(sqlite3.ProgrammingError, match="closed"):
        conn2.execute("SELECT 1")
    assert [a["name"] for a in Store(db_path).accounts()] == ["bob"]


def test_shutdown_leaves_every_running_thread_its_connection(deck_env):
    """A feed being rebuilt, a download, an import: any of them may be reading when the server stops."""
    import threading

    from tapedeck.store import close_all_thread_conns
    reading, closed, got = threading.Event(), threading.Event(), {}

    def work():
        got["db"] = db = Store().db
        reading.set()
        closed.wait(5)
        got["answer"] = db.execute("SELECT 1").fetchone()[0]
    thread = threading.Thread(target=work)
    thread.start()
    mine = Store().db
    assert reading.wait(5)
    close_all_thread_conns()
    closed.set()
    thread.join(5)
    assert got.get("answer") == 1
    with pytest.raises(sqlite3.ProgrammingError, match="closed"):
        mine.execute("SELECT 1")
    close_all_thread_conns()  # the thread has ended: now its connection goes too
    with pytest.raises(sqlite3.ProgrammingError, match="closed"):
        got["db"].execute("SELECT 1")


def test_shutdown_never_closes_a_connection_the_background_is_reading(deck_env, monkeypatch):
    """Closing it from outside crashed the whole process inside SQLite (seen in CI, 2026-12-22)."""
    import threading

    from tapedeck import backrooms
    from tapedeck.store import close_all_thread_conns
    reading, closed, stop, got = threading.Event(), threading.Event(), threading.Event(), {}

    def tick():
        got["db"] = db = Store().db
        reading.set()
        closed.wait(5)
        try:
            got["answer"] = db.execute("SELECT 1").fetchone()[0]
        except sqlite3.ProgrammingError as e:
            got["answer"] = str(e)
        stop.set()
    monkeypatch.setattr(backrooms, "tick", tick)
    thread = backrooms.start_keepalive(stop, every=0.01)
    assert reading.wait(5)
    close_all_thread_conns()
    closed.set()
    thread.join(5)
    assert got["answer"] == 1
    with pytest.raises(sqlite3.ProgrammingError, match="closed"):  # and it cleans up after itself
        got["db"].execute("SELECT 1")


def _rename_while_busy(s):
    s.db.execute("PRAGMA busy_timeout=50")  # 30 s for real
    with contextlib.closing(sqlite3.connect(s._path, isolation_level=None)) as other:
        other.execute("BEGIN IMMEDIATE")
        s.rename_playlist("td-000000000000", "Road trip")


@pytest.mark.parametrize("refused", [
    lambda s: s.create_playlist("mix \ud83d"),  # half an emoji
    lambda s: s.delete_history(10 ** 20),  # more than a row id can be
    lambda s: Log(store=s).ask(10 ** 20, ["aaaaaaaaaaa"]),
    _rename_while_busy,
], ids=["text", "number", "many rows", "busy database"])
def test_what_is_saved_after_a_refused_write_is_on_disk(tmp_path, refused):
    s = Store(tmp_path / "t.db")
    with pytest.raises((ValueError, OverflowError, sqlite3.OperationalError)):
        refused(s)
    s.add_event({"video_id": "aaaaaaaaaaa", "title": "Morning", "artists": ["Someone"]}, "play")
    with contextlib.closing(sqlite3.connect(tmp_path / "t.db")) as after_a_restart:
        assert after_a_restart.execute("SELECT title FROM events").fetchall() == [("Morning",)]


# ---- Slice 2: BEGIN IMMEDIATE transactions, multi-process safe migrations, 7 missing indexes ---------------------
def _index_columns(db: sqlite3.Connection, table: str) -> set[tuple[str, ...]]:
    out = set()
    for row in db.execute(f"PRAGMA index_list({table})").fetchall():
        cols = tuple(c[2] for c in db.execute(f"PRAGMA index_info({row[1]})").fetchall())
        out.add(cols)
    return out


def test_seven_new_indexes_exist_on_new_and_migrated_db(tmp_path):
    required = {
        "import_items": {("import_id", "state", "seq"), ("import_id", "target", "state", "seq")},
        "playlist_items": {("account", "playlist_id", "slot", "id"), ("account", "playlist_id", "video_id")},
        "sessions": {("account",)},
        "imports": {("account", "state", "id")},
        "events": {("account", "video_id", "event")},
    }
    fresh = Store(tmp_path / "fresh.db")
    for table, want in required.items():
        have = _index_columns(fresh.db, table)
        assert want <= have, f"{table} missing indexes {want - have}; have {have}"

    # Also verified on a migrated 0.2.0 database
    old_db = tmp_path / "old.db"
    con = sqlite3.connect(old_db)
    con.executescript("""
        CREATE TABLE events (ts REAL, video_id TEXT, title TEXT, artist TEXT, album TEXT,
                             album_id TEXT, artist_id TEXT, cover TEXT, event TEXT);
        CREATE TABLE private (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT, key TEXT,
                              ref TEXT, label TEXT, created REAL, UNIQUE(kind, key));
        CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT);
    """)
    con.commit()
    con.close()
    migrated = Store(old_db)
    for table, want in required.items():
        have = _index_columns(migrated.db, table)
        assert want <= have, f"migrated {table} missing indexes {want - have}"


def test_multiprocess_migration_race_does_not_crash_or_clobber_non_owner_rules(tmp_path):
    db_path = tmp_path / "v020.db"
    con = sqlite3.connect(db_path)
    con.executescript("""
        CREATE TABLE events (ts REAL, video_id TEXT, title TEXT, artist TEXT, album TEXT,
                             album_id TEXT, artist_id TEXT, cover TEXT, event TEXT);
        CREATE TABLE private (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT, key TEXT,
                              ref TEXT, label TEXT, created REAL, UNIQUE(kind, key));
        CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT);
        INSERT INTO events VALUES (1, 'aaaaaaaaaaa', 'Song A', 'Artist A', NULL, NULL, NULL, NULL, 'finish');
        INSERT INTO private (kind, key, created) VALUES ('artist', 'a1', 1);
    """)
    con.commit()
    con.close()

    # Two independent Store instances with separate connections racing through _migrate() (simulates 2 processes)
    barrier = threading.Barrier(2)
    errors: list[Exception] = []

    def run_migrate(idx: int):
        c = connect(db_path, pooled=False)
        st = Store.__new__(Store)
        st._path = db_path.resolve()
        st.account = "owner"
        st._closed = False
        st._custom_db = c
        try:
            barrier.wait(5)
            st._migrate()
            if idx == 0:
                c.execute(
                    "INSERT OR IGNORE INTO private (kind, key, created, account) VALUES ('artist', 'sara_rule', 2, 'sara')"
                )
                c.commit()
        except (sqlite3.Error, ValueError, RuntimeError) as e:
            errors.append(e)
        finally:
            c.close()

    threads = [threading.Thread(target=run_migrate, args=(i,)) for i in range(2)]
    for t in threads:
        t.start()
    for t in threads:
        t.join(10)

    assert errors == [], f"concurrent migration failed: {errors}"
    s = Store(db_path)
    rows = {(r["key"], r["account"]) for r in s.db.execute("SELECT key, account FROM private").fetchall()}
    assert ("a1", "owner") in rows
    assert ("sara_rule", "sara") in rows, f"non-owner rule overwritten: {rows}"


def test_set_login_runs_scrypt_outside_write_lock_and_concurrent_races_raise_value_error(tmp_path, monkeypatch):
    import tapedeck.store as store_mod

    db_path = tmp_path / "auth.db"
    s = Store(db_path)
    s.add_account("alice")
    s.add_account("bob")

    # Probe: while hash_password runs, another connection MUST be able to acquire BEGIN IMMEDIATE immediately
    probe_ok = []
    real_hash = store_mod.hash_password

    def probing_hash(pw: str) -> str:
        other = sqlite3.connect(db_path, timeout=0.1)
        try:
            other.execute("BEGIN IMMEDIATE")
            other.execute("INSERT OR REPLACE INTO settings VALUES ('probe', 'unlocked')")
            other.commit()
            probe_ok.append(True)
        finally:
            other.close()
        return real_hash(pw)

    monkeypatch.setattr(store_mod, "hash_password", probing_hash)
    s.set_login("alice", "alice_u", "secret123")
    assert probe_ok == [True], "hash_password must run BEFORE acquiring SQLite write lock"

    # Restore fast hash for race tests
    monkeypatch.setattr(store_mod, "hash_password", lambda pw: f"scrypt$16384$8$1$00${pw}")

    # Concurrent add_account("sam"): one succeeds, one raises ValueError (never IntegrityError)
    barrier = threading.Barrier(2)
    results: list[str] = []

    def try_add():
        st = Store(db_path)
        barrier.wait(5)
        try:
            st.add_account("sam")
            results.append("ok")
        except ValueError:
            results.append("value_error")
        except (sqlite3.Error, RuntimeError) as e:
            results.append(f"unexpected:{type(e).__name__}:{e}")

    ts = [threading.Thread(target=try_add) for _ in range(2)]
    for t in ts:
        t.start()
    for t in ts:
        t.join(10)
    assert sorted(results) == ["ok", "value_error"], results

    # Concurrent set_login claiming the same username for two different accounts -> ValueError, never IntegrityError
    barrier2 = threading.Barrier(2)
    login_results: list[str] = []

    def try_login(acct: str):
        st = Store(db_path)
        barrier2.wait(5)
        try:
            st.set_login(acct, "shared_user", "secret123")
            login_results.append("ok")
        except ValueError:
            login_results.append("value_error")
        except (sqlite3.Error, RuntimeError) as e:
            login_results.append(f"unexpected:{type(e).__name__}:{e}")

    ts = [threading.Thread(target=try_login, args=(a,)) for a in ("alice", "bob")]
    for t in ts:
        t.start()
    for t in ts:
        t.join(10)
    assert sorted(login_results) == ["ok", "value_error"], login_results


def test_playlist_and_permission_writes_are_atomic_under_concurrency(tmp_path):
    db_path = tmp_path / "atomic.db"
    s = Store(db_path)

    # 1. Concurrent add_playlist_items produce strictly unique monotonic slots
    pid = s.create_playlist("Race Mix")
    barrier = threading.Barrier(2)

    def append_batch(prefix: str):
        st = Store(db_path)
        tracks = [{"video_id": f"{prefix}{i:010d}"[:11], "title": f"{prefix}-{i}"} for i in range(5)]
        barrier.wait(5)
        st.add_playlist_items(pid, tracks)

    ts = [threading.Thread(target=append_batch, args=(p,)) for p in ("a", "b")]
    for t in ts:
        t.start()
    for t in ts:
        t.join(10)
    items = s.playlist_items(pid)
    assert len(items) == 10
    slots = [it["slot"] for it in items]
    assert len(set(slots)) == 10, f"duplicate slots under concurrent append: {slots}"

    # 2. Concurrent add_playlist_items vs delete_playlist never leaves orphan rows
    for round_i in range(10):
        p_del = s.create_playlist(f"Ephemeral {round_i}")
        b2 = threading.Barrier(2)
        errs = []

        def do_add(p=p_del, b=b2, out=errs):
            st = Store(db_path)
            b.wait(5)
            try:
                st.add_playlist_items(p, [{"video_id": "aaaaaaaaaaa", "title": "A"}])
            except LookupError:
                pass
            except (sqlite3.Error, ValueError, RuntimeError) as e:
                out.append(e)

        def do_del(p=p_del, b=b2):
            st = Store(db_path)
            b.wait(5)
            st.delete_playlist(p)

        t1, t2 = threading.Thread(target=do_add), threading.Thread(target=do_del)
        t1.start()
        t2.start()
        t1.join(10)
        t2.join(10)
        assert errs == []
        orphans = s.db.execute("SELECT COUNT(*) FROM playlist_items WHERE playlist_id=?", (p_del,)).fetchone()[0]
        assert orphans == 0, f"orphan playlist_items left behind for deleted playlist {p_del}"

    # 3. Concurrent set_permissions never loses updates
    for _ in range(10):
        s.set_permissions({"library": True, "feed": True})
        b3 = threading.Barrier(2)

        def toggle(k: str, b=b3):
            st = Store(db_path)
            b.wait(5)
            st.set_permissions({k: False})

        t1 = threading.Thread(target=toggle, args=("library",))
        t2 = threading.Thread(target=toggle, args=("feed",))
        t1.start()
        t2.start()
        t1.join(10)
        t2.join(10)
        perms = s.permissions()
        assert perms["library"] is False and perms["feed"] is False, f"lost permission update: {perms}"


# ---- Slice 3: proven store.py bugs --------------------------------------------------------------------------------
def test_remove_account_owner_never_wipes_owner_login_or_sessions(tmp_path):
    s = Store(tmp_path / "owner.db")
    s.set_login("owner", "boss", "secret123")
    tok = s.new_session("owner")
    assert s.remove_account("owner") is False
    assert s.login_for("owner") == "boss"
    assert s.account_for_token(tok) == "owner"

    # Also a nonexistent account with no row in `accounts` returns False without deleting stray rows
    s.db.execute("INSERT INTO sessions VALUES ('orphan_hash', 'ghost', 1.0)")
    s.db.commit()
    assert s.remove_account("ghost") is False
    assert s.db.execute("SELECT 1 FROM sessions WHERE account='ghost'").fetchone() is not None


def test_account_name_and_username_reject_trailing_newline(tmp_path):
    from tapedeck.store import ACCOUNT_NAME

    assert ACCOUNT_NAME.match("sara\n") is None
    s = Store(tmp_path / "nl.db")
    with pytest.raises(ValueError):
        s.add_account("sara\n")
    with pytest.raises(ValueError):
        s.set_login("owner", "bo\nss", "secret123")


def test_equal_timestamp_ordering_survives_analyze(tmp_path):
    s = Store(tmp_path / "tie.db")
    # Seed enough rows so ANALYZE causes SQLite to prefer events_account_event
    filler = [
        (100.0 + i, f"fill{i:07d}", f"Fill {i}", "Filler", None, None, None, None, "play", "owner", 180.0, 0, None)
        for i in range(1000)
    ]
    s.db.executemany(
        "INSERT INTO events (ts, video_id, title, artist, album, album_id, artist_id, cover, event,"
        " account, duration, imported, artists_json) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
        filler,
    )
    s.db.commit()

    t1 = {"video_id": "playtie0001", "title": "Tie Play", "artists": ["A"], "duration": 200}
    t2 = {"video_id": "liketie0002", "title": "Tie Like", "artists": ["B"]}
    ts = 1_700_000_000.0
    s.add_event(t1, "play", ts=ts)
    s.add_event(t1, "finish", ts=ts)
    s.add_event(t2, "like", ts=ts)
    s.add_event(t2, "dislike", ts=ts)

    s.db.execute("ANALYZE")
    assert s.disliked() == {"liketie0002"}
    assert s.liked() == set()
    assert "liketie0002" not in s.track_scores(now=ts + 600.0)
    assert s.profile_stats(now=ts + 600.0)["minutes_week"] == 0
    hist = s.history(2)
    assert [h["event"] for h in hist] == ["dislike", "like"]


def test_track_scores_merges_non_null_metadata_instead_of_clobbering_with_none(tmp_path):
    s = Store(tmp_path / "merge.db")
    full = {
        "video_id": "aaaaaaaaaaa",
        "title": "Secret Track",
        "artists": ["Public Artist"],
        "album": "Hidden Album",
        "album_id": "MPREsecret",
        "artist_id": "UCpub",
        "cover": "https://lh3.googleusercontent.com/cover=w60-h60",
        "duration": 215,
    }
    s.add_event(full, "play", ts=100.0)
    # Later sparse event omits album, album_id, artist_id, cover, duration
    s.add_event({"video_id": "aaaaaaaaaaa", "title": "Secret Track", "artists": ["Public Artist"]}, "like", ts=200.0)
    # Even sparser finish omits title and artists too
    s.add_event({"video_id": "aaaaaaaaaaa"}, "finish", ts=300.0)

    tr = s.track_scores(now=400.0)["aaaaaaaaaaa"]["track"]
    assert tr["title"] == "Secret Track"
    assert tr["artists"] == ["Public Artist"]
    assert tr["album"] == "Hidden Album"
    assert tr["album_id"] == "MPREsecret"
    assert tr["artist_id"] == "UCpub"
    assert tr["cover"] == "https://lh3.googleusercontent.com/cover=w60-h60"
    assert tr["duration"] == 215


def test_recent_songs_dedupes_equal_timestamps_and_titles_picks_latest_with_empty_artists(tmp_path):
    s = Store(tmp_path / "recent.db")
    import time

    now = time.time()
    s.add_event({"video_id": "aaaaaaaaaaa", "title": "Old Title", "artists": ["A"]}, "play", ts=now - 10)
    s.add_event({"video_id": "aaaaaaaaaaa", "title": "New Title", "artists": ["A"]}, "play", ts=now - 10)
    s.add_event({"video_id": "bbbbbbbbbbb", "title": "No Artist"}, "play", ts=now - 5)

    recent = s.recent_songs(5)
    assert [r["video_id"] for r in recent] == ["bbbbbbbbbbb", "aaaaaaaaaaa"]

    # titles(): latest by (ts, rowid), and artists == [] (not [""]) when artist is NULL/empty
    s.add_event({"video_id": "aaaaaaaaaaa", "title": "Newest Title", "artists": ["A"]}, "finish", ts=now - 2)
    by_id = {r["video_id"]: r for r in s.titles(["aaaaaaaaaaa", "bbbbbbbbbbb"])}
    assert by_id["aaaaaaaaaaa"]["title"] == "Newest Title"
    assert by_id["bbbbbbbbbbb"]["artists"] == []


def test_playlist_slot_validation_updated_timestamp_and_td_existence(tmp_path):
    s = Store(tmp_path / "pl.db")
    pid = s.create_playlist("My List")
    track = {"video_id": "aaaaaaaaaaa", "title": "Song A", "artists": ["A"]}

    for bad_slot in (float("nan"), float("inf"), float("-inf"), True, False, -1, -0.5, "1"):
        with pytest.raises(ValueError):
            s.add_playlist_item(pid, track, bad_slot)

    # Non-existent td-* playlist must raise LookupError (no orphan row)
    with pytest.raises(LookupError):
        s.add_playlist_item("td-000000000000", track, 1.0)
    assert s.playlist_items("td-000000000000") == []

    # Navidrome (non-td-) playlist ids still work without a playlists row
    nav_id = s.add_playlist_item("nav-playlist-1", track, 0.0)
    assert nav_id > 0

    # add/move/remove bump playlists.updated
    s.db.execute("UPDATE playlists SET updated=1.0 WHERE id=?", (pid,))
    s.db.commit()
    item_id = s.add_playlist_item(pid, track, 1.0)
    assert s.playlist_meta(pid)["updated"] > 1.0

    for bad_slot in (float("nan"), float("inf"), True, -1.0):
        with pytest.raises(ValueError):
            s.move_playlist_item(pid, item_id, bad_slot)

    s.db.execute("UPDATE playlists SET updated=1.0 WHERE id=?", (pid,))
    s.db.commit()
    assert s.move_playlist_item(pid, item_id, 2.5) is True
    assert s.playlist_meta(pid)["updated"] > 1.0

    s.db.execute("UPDATE playlists SET updated=1.0 WHERE id=?", (pid,))
    s.db.commit()
    assert s.remove_playlist_item(pid, item_id) is True
    assert s.playlist_meta(pid)["updated"] > 1.0


def test_add_rule_rejects_whitespace_key_and_upserts_ref_and_label(tmp_path):
    s = Store(tmp_path / "rules.db")
    for kind in ("song", "artist", "album"):
        with pytest.raises(ValueError):
            s.add_rule(kind, "   \t\n ")

    r1 = s.add_rule("artist", "Drake", label="Drake")
    assert r1["ref"] is None and r1["label"] == "Drake"

    # Re-adding with ref updates ref while keeping label when label=None
    r2 = s.add_rule("artist", "Drake", ref="UCdrake1")
    assert r2["id"] == r1["id"]
    assert r2["ref"] == "UCdrake1"
    assert r2["label"] == "Drake"

    # Re-adding with updated ref & label updates both
    r3 = s.add_rule("artist", "Drake", ref="UCdrake2", label="Drake Official")
    assert r3["id"] == r1["id"]
    assert r3["ref"] == "UCdrake2"
    assert r3["label"] == "Drake Official"


def test_finish_import_closes_empty_playlists_and_set_picks_counts_actual_rows(tmp_path):
    s = Store(tmp_path / "imp.db")
    iid = s.start_import("spotify", [("empty1", "Empty Mix", [])], [], [])
    pl = s.playlists()[0]
    assert pl["state"] == "importing"
    s.finish_import(iid)
    assert s.playlist_meta(pl["id"])["state"] == "ready"

    # Failed import marks empty playlist failed too
    iid2 = s.start_import("spotify", [("empty2", "Empty Fail", [])], [], [])
    pl2 = next(p for p in s.playlists() if p["name"] == "Empty Fail")
    s.finish_import(iid2, state="failed", error="boom")
    assert s.playlist_meta(pl2["id"])["state"] == "failed"

    # set_picks returns actual inserted count (duplicates ignored by INSERT OR IGNORE)
    n = s.set_picks([
        {"artist_id": "UCdup000000000000000001", "name": "Dup"},
        {"artist_id": "UCdup000000000000000001", "name": "Dup Again"},
        {"artist_id": "UCuni000000000000000002", "name": "Unique"},
    ])
    assert n == 2
    assert len(s.picks()) == 2


def test_recently_played_returns_n_distinct_songs_despite_play_finish_pairs(tmp_path):
    s = Store(tmp_path / "rec_played.db")
    for i in range(10):
        t = {"video_id": f"song{i:07d}", "title": f"Song {i}", "artists": ["A"]}
        s.add_event(t, "play", ts=1000.0 + i * 10)
        s.add_event(t, "finish", ts=1000.0 + i * 10 + 5)
    got = s.recently_played(10)
    assert len(got) == 10
    assert s.recently_played(5) == {f"song{i:07d}" for i in range(5, 10)}


# ---- Slice 4: additive Store read-model helpers & profile_stats streak optimization -------------------------------
def test_prune_xmatch_deletes_only_expired_rows(tmp_path):
    s = Store(tmp_path / "xm.db")
    now = 2_000_000_000.0
    s.xmatch_put("old1", {"video_id": "aaaaaaaaaaa"}, now=now - s.XMATCH_TTL - 10)
    s.xmatch_put("old2", None, now=now - s.XMATCH_TTL - 100)
    s.xmatch_put("fresh1", {"video_id": "bbbbbbbbbbb"}, now=now - 60)
    s.xmatch_put("fresh2", {"video_id": "ccccccccccc"}, now=now - s.XMATCH_TTL + 10)

    removed = s.prune_xmatch(now=now)
    assert removed == 2
    assert s.xmatch_get("fresh1", now=now) == (True, {"video_id": "bbbbbbbbbbb"})
    assert s.xmatch_get("fresh2", now=now) == (True, {"video_id": "ccccccccccc"})
    assert s.db.execute("SELECT COUNT(*) FROM xmatch").fetchone()[0] == 2


def test_liked_tracks_returns_merged_non_null_metadata_excluding_unliked_and_disliked(tmp_path):
    s = Store(tmp_path / "liked.db")
    s.add_event(
        {
            "video_id": "tyler000001",
            "title": "EARFQUAKE",
            "artists": ["Tyler, The Creator"],
            "album": "IGOR",
            "album_id": "MPREigor",
            "artist_id": "UCtyler",
            "cover": "https://lh3.googleusercontent.com/igor=w60-h60",
            "duration": 190,
        },
        "play",
        ts=100.0,
    )
    # Sparse like omits album/album_id/artist_id/cover/duration/title/artists
    s.add_event({"video_id": "tyler000001"}, "like", ts=200.0)
    # Unliked track
    s.add_event({"video_id": "unliked0002", "title": "Gone", "artists": ["X"]}, "like", ts=150.0)
    s.add_event({"video_id": "unliked0002"}, "unlike", ts=250.0)
    # Disliked track
    s.add_event({"video_id": "disliked003", "title": "Nope", "artists": ["Y"]}, "like", ts=160.0)
    s.add_event({"video_id": "disliked003"}, "dislike", ts=260.0)
    # Second liked track
    s.add_event({"video_id": "liked000004", "title": "Fresh", "artists": ["Z"], "cover": "https://c/4"}, "like", ts=300.0)

    tracks = s.liked_tracks()
    by_id = {t["video_id"]: t for t in tracks}
    assert set(by_id) == {"tyler000001", "liked000004"}
    t1 = by_id["tyler000001"]
    assert t1["title"] == "EARFQUAKE"
    assert t1["artists"] == ["Tyler, The Creator"]
    assert t1["album"] == "IGOR"
    assert t1["album_id"] == "MPREigor"
    assert t1["artist_id"] == "UCtyler"
    assert t1["cover"] == "https://lh3.googleusercontent.com/igor=w60-h60"
    assert t1["duration"] == 190


def test_playlist_covers_many_returns_distinct_covers_in_slot_order(tmp_path):
    s = Store(tmp_path / "cov.db")
    p1 = s.create_playlist("One")
    p2 = s.create_playlist("Empty")
    p3 = s.create_playlist("Three")
    # Insert out of slot order with duplicates and missing cover
    s.add_playlist_item(p1, {"video_id": "v3000000000", "title": "3", "cover": "https://c/3"}, 3.0)
    s.add_playlist_item(p1, {"video_id": "v1000000000", "title": "1", "cover": "https://c/1"}, 1.0)
    s.add_playlist_item(p1, {"video_id": "v1b00000000", "title": "1b", "cover": "https://c/1"}, 1.5)
    s.add_playlist_item(p1, {"video_id": "v2000000000", "title": "2", "cover": None}, 2.0)
    s.add_playlist_item(p1, {"video_id": "v4000000000", "title": "4", "cover": "https://c/4"}, 4.0)
    s.add_playlist_item(p1, {"video_id": "v5000000000", "title": "5", "cover": "https://c/5"}, 5.0)
    s.add_playlist_item(p1, {"video_id": "v6000000000", "title": "6", "cover": "https://c/6"}, 6.0)
    s.add_playlist_item(p3, {"video_id": "va000000000", "title": "a", "cover": "https://c/a"}, 1.0)
    s.add_playlist_item(p3, {"video_id": "vb000000000", "title": "b", "cover": "https://c/b"}, 2.0)

    got = s.playlist_covers_many([p1, p2, p3], limit=4)
    assert got == {
        p1: ["https://c/1", "https://c/3", "https://c/4", "https://c/5"],
        p2: [],
        p3: ["https://c/a", "https://c/b"],
    }
    assert s.playlist_covers(p1, 4) == got[p1]
    assert s.playlist_covers_many([]) == {}


def test_history_summary_matches_genius_contract_and_filters_to_keep(tmp_path):
    import time

    s = Store(tmp_path / "hist.db")
    t1 = 1_700_000_000.0
    t2 = t1 + 3600.0
    s.add_event({"video_id": "v1000000000", "title": "S1", "artists": ["Artist A"], "artist_id": "UCa"}, "play", ts=t1)
    s.add_event({"video_id": "v1000000000", "title": "S1", "artists": ["Artist A"], "artist_id": "UCa"}, "finish", ts=t2)
    s.add_event({"video_id": "v1000000000", "title": "S1", "artists": ["Artist A"], "artist_id": "UCa"}, "like", ts=t2 + 10)
    s.add_event({"video_id": "v2000000000", "title": "S2", "artists": ["Artist B"], "artist_id": "UCb"}, "skip", ts=t2 + 20)
    s.add_event({"video_id": "v3000000000", "title": "Secret", "artists": ["Hidden"], "artist_id": "UChid"}, "play", ts=t2 + 30)
    s.add_event({"video_id": "v3000000000", "title": "Secret", "artists": ["Hidden"], "artist_id": "UChid"}, "skip", via="spotify")

    h = s.history_summary(keep={"v1000000000", "v2000000000"})
    assert h["via"] == {}, "a hidden song can't shape what agents are recommended"
    assert h["last"] == {"v1000000000": t2}
    assert h["hours"]["v1000000000"][time.localtime(t1).tm_hour] >= 1
    assert h["hours"]["v1000000000"][time.localtime(t2).tm_hour] >= 1
    assert h["artists"]["UCa"]["play"] == 1
    assert h["artists"]["UCa"]["finish"] == 1
    assert h["artists"]["UCa"]["like"] == 0, "opinions are excluded from play/finish/skip summary"
    assert h["artists"]["artist a"]["play"] == 1
    assert h["artists"]["UCb"]["skip"] == 1
    assert "UChid" not in h["artists"]
    assert "v3000000000" not in h["last"]

    assert s.history_summary(keep=set()) == {"last": {}, "hours": {}, "artists": {}, "via": {}}
    all_h = s.history_summary()
    assert "v3000000000" in all_h["last"] and all_h["via"] == {"spotify": {"skip": 1}}


def test_profile_stats_streak_handles_multi_day_yesterday_and_gaps(tmp_path):
    import time

    def noon(days_ago: int) -> float:
        t = time.localtime(time.time() - days_ago * 86400)
        return time.mktime((t.tm_year, t.tm_mon, t.tm_mday, 12, 0, 0, 0, 0, -1))

    s = Store(tmp_path / "streak.db")
    song = {"video_id": "aaaaaaaaaaa", "title": "A", "artists": ["X"]}
    for d in (0, 1, 2, 4):
        for k in range(3):
            s.add_event(song, "play", ts=noon(d) + k * 60)
    assert s.profile_stats(noon(0) + 3600)["streak_days"] == 3

    s2 = Store(tmp_path / "streak2.db")
    for d in (1, 2):
        s2.add_event(song, "finish", ts=noon(d))
    assert s2.profile_stats(noon(0) + 3600)["streak_days"] == 2

    s3 = Store(tmp_path / "streak3.db")
    s3.add_event(song, "play", ts=noon(2))
    assert s3.profile_stats(noon(0) + 3600)["streak_days"] == 0


# ---- Slice 5: privacy.py hardening & deepening --------------------------------------------------------------------
def test_filter_hides_comma_artist_and_playlist_credit_delimiters(tmp_path):
    from tapedeck.privacy import Filter, key

    f_tyler = Filter("agent", [{"kind": "artist", "key": key("Tyler, The Creator"), "ref": None}])
    assert f_tyler.hidden({"video_id": "aaaaaaaaaaa", "title": "EARFQUAKE", "artists": ["Tyler, The Creator"]}) is True
    assert f_tyler.hidden({"video_id": "bbbbbbbbbbb", "title": "EARFQUAKE", "artist": "Tyler, The Creator"}) is True
    assert f_tyler.hidden({"video_id": "ccccccccccc", "title": "EARFQUAKE", "artists": ["Tyler", "The Creator"]}) is True
    assert f_tyler.hidden({"video_id": "ddddddddddd", "title": "Other", "artists": ["Tyler"]}) is False

    # End-to-end through Store events + rules
    s = Store(tmp_path / "tyler.db")
    s.add_rule("artist", "Tyler, The Creator")
    s.add_event({"video_id": "aaaaaaaaaaa", "title": "EARFQUAKE", "artists": ["Tyler, The Creator"]}, "like", ts=100.0)
    f_store = Filter("agent", s.rules())
    assert f_store.hidden(s.track_scores()["aaaaaaaaaaa"]["track"]) is True
    assert f_store.hidden(s.liked_tracks()[0]) is True

    # Playlist multi-artist credit separators: `,`, `&`, ` and `, `•`
    f_priv = Filter("agent", [{"kind": "artist", "key": key("Private Person"), "ref": None}])
    for credit in (
        "Private Person and Public Artist",
        "Public Artist • Private Person",
        "Public Artist & Private Person",
        "Public Artist, Private Person",
    ):
        assert f_priv.hidden({"kind": "playlist", "title": "Mix", "artists": [credit]}) is True, credit
    assert f_priv.hidden({"kind": "playlist", "title": "Mix", "artists": ["Public One and Public Two"]}) is False


def test_filter_signature_includes_ref_and_exempt_and_is_order_independent():
    from tapedeck.privacy import Filter

    r_no_ref = [{"kind": "artist", "key": "drake", "ref": None}]
    r_with_ref = [{"kind": "artist", "key": "drake", "ref": "UCdrake"}]
    r_two_a = [{"kind": "artist", "key": "drake", "ref": "UC1"}, {"kind": "song", "key": "aaaaaaaaaaa", "ref": None}]
    r_two_b = list(reversed(r_two_a))

    assert Filter("owner", r_with_ref, exempt={"aaaaaaaaaaa"}).signature == ""
    assert Filter("agent", r_no_ref).signature != Filter("agent", r_with_ref).signature
    assert Filter("agent", r_with_ref).signature != Filter("agent", r_with_ref, exempt={"aaaaaaaaaaa"}).signature
    assert Filter("agent", r_two_a).signature == Filter("agent", r_two_b).signature
    # the songs of a hidden album become known later: a feed built before that is not the one to serve
    album = {"kind": "album", "key": "MPREb_1", "ref": None, "songs": None}
    assert Filter("agent", [album]).signature != Filter("agent", [{**album, "songs": "aaaaaaaaaaa"}]).signature


def test_filter_is_private_meta_fails_closed_without_owner_or_exempt_bypass():
    from tapedeck.privacy import Filter, key

    # No rules at all: blank/missing artists STILL fails closed; valid artists passes
    empty = Filter("agent", [])
    assert empty.is_private_meta("aaaaaaaaaaa", [], [], "Alb", "MPRE1") is True
    assert empty.is_private_meta("aaaaaaaaaaa", ["  "], ["UC1"], "Alb", "MPRE1") is True
    assert empty.is_private_meta("aaaaaaaaaaa", ["Public"], ["UC1"], None, None) is False

    # Song rule ignores owner scope and agent exemptions
    song_f = Filter("owner", [{"kind": "song", "key": "secretSong1", "ref": None}], exempt={"secretSong1"})
    assert song_f.is_private_meta("secretSong1", ["Public"], ["UC1"], "Alb", "MPRE1") is True

    # Artist ID rule fails closed when any credit lacks an id, and matches by id or intact comma name
    art_f = Filter(
        "agent",
        [
            {"kind": "artist", "key": key("Tyler, The Creator"), "ref": "UCtyler"},
        ],
    )
    assert art_f.is_private_meta("aaaaaaaaaaa", ["Public"], [None], "Alb", "MPRE1") is True
    assert art_f.is_private_meta("aaaaaaaaaaa", ["Public"], ["UCtyler"], "Alb", "MPRE1") is True
    assert art_f.is_private_meta("aaaaaaaaaaa", ["Tyler, The Creator"], ["UCother"], "Alb", "MPRE1") is True
    assert art_f.is_private_meta("aaaaaaaaaaa", ["Public"], ["UCpub"], "Alb", "MPRE1") is False

    # Album rules fail closed when album or album_id is missing
    alb_f = Filter("agent", [{"kind": "album", "key": "MPREsec", "ref": key("Hidden Album")}])
    assert alb_f.is_private_meta("aaaaaaaaaaa", ["Public"], ["UCpub"], "Ok", None) is True
    assert alb_f.is_private_meta("aaaaaaaaaaa", ["Public"], ["UCpub"], None, "MPREok") is True
    assert alb_f.is_private_meta("aaaaaaaaaaa", ["Public"], ["UCpub"], "Hidden Album!", "MPREok") is True
    assert alb_f.is_private_meta("aaaaaaaaaaa", ["Public"], ["UCpub"], "Ok", "MPREsec") is True
    assert alb_f.is_private_meta("aaaaaaaaaaa", ["Public"], ["UCpub"], "Ok", "MPREok") is False


# ---- Slice 6: recap.py hardening ----------------------------------------------------------------------------------
def test_recap_rejects_trailing_newline_period(tmp_path):
    from tapedeck import recap

    s = Store(tmp_path / "recap_nl.db")
    for bad in ("2026-12\n", "2026\n"):
        with pytest.raises(ValueError):
            recap.build(s, bad)


def test_recap_merges_non_null_metadata_preserves_comma_artists_and_dedupes_per_play(tmp_path):
    import calendar

    from tapedeck import recap

    def utc(y, m, d, h=12):
        return float(calendar.timegm((y, m, d, h, 0, 0)))

    s = Store(tmp_path / "recap.db")
    # 1. Full play + sparse finish (title/artist/cover None) + intact comma artist
    s.add_event(
        {
            "video_id": "tyler000001",
            "title": "EARFQUAKE",
            "artists": ["Tyler, The Creator"],
            "cover": "https://lh3.googleusercontent.com/igor=w60-h60",
            "duration": 190,
        },
        "play",
        ts=utc(2026, 12, 1, 12),
    )
    s.add_event({"video_id": "tyler000001", "duration": 190}, "finish", ts=utc(2026, 12, 1, 12) + 190)

    # 2. Duplicate case-insensitive artist credit in a single play -> counts ONCE, not twice
    s.add_event(
        {"video_id": "dup00000002", "title": "Echo", "artists": ["Artist A", "artist a"]},
        "play",
        ts=utc(2026, 12, 2, 12),
    )

    # 3. Legacy row (artists_json=NULL) with duplicate comma-separated case-insensitive credit
    s.db.execute(
        "INSERT INTO events (ts, video_id, title, artist, event, account, imported, artists_json)"
        " VALUES (?,?,?,?,?,?,0,NULL)",
        (utc(2026, 12, 3, 12), "leg00000003", "Legacy", "Dup Band, dup band", "play", "owner"),
    )
    s.db.commit()

    r = recap.build(s, "2026-12")
    by_vid = {t["video_id"]: t for t in r["top_songs"]}
    assert by_vid["tyler000001"]["title"] == "EARFQUAKE"
    assert by_vid["tyler000001"]["artist"] == "Tyler, The Creator"
    assert by_vid["tyler000001"]["cover"] == "https://lh3.googleusercontent.com/igor=w60-h60"

    top_artists = {a["name"]: a["plays"] for a in r["top_artists"]}
    assert top_artists == {"Tyler, The Creator": 1, "Artist A": 1, "Dup Band": 1}
    assert r["artists"] == 3


def test_a_new_database_is_written_to_only_once_it_is_set_up(tmp_path, monkeypatch):
    """Two first requests of a fresh server: one wrote while the other switched the file to WAL, which then failed as locked."""
    at_switch, go = threading.Event(), threading.Event()

    class Stops(store._Conn):  # the first one to switch the file waits right before it until told to go on
        def execute(self, sql, *a):
            if sql == "PRAGMA journal_mode=WAL" and not at_switch.is_set():
                at_switch.set()
                go.wait(10)
            return super().execute(sql, *a)

    monkeypatch.setattr(store, "_Conn", Stops)
    path, made, wrote = tmp_path / "t.db", [], threading.Event()

    def make():
        with contextlib.closing(connect(path, pooled=False)) as db:
            made.append(db.execute("PRAGMA journal_mode").fetchone()[0])

    def write():
        with contextlib.closing(connect(path, pooled=False)) as db:
            db.execute("BEGIN IMMEDIATE")
            wrote.set()

    first, second = threading.Thread(target=make), threading.Thread(target=write)
    first.start()
    assert at_switch.wait(10)
    second.start()
    assert not wrote.wait(0.5), "the second one waits"
    go.set()
    first.join(10)
    second.join(10)
    assert (made, wrote.is_set()) == (["wal"], True), "and both get through"


# ---- queries that must find their rows, not read past everybody else's --------------------------------------------
def steps(db, call) -> int:
    """How much work SQLite does for `call`, in hundreds of its own steps: the same on a slow computer and a fast one."""
    n = [0]
    db.set_progress_handler(lambda: n.__setitem__(0, n[0] + 1), 100)
    try:
        call()
    finally:
        db.set_progress_handler(None, 0)
    return n[0]


def test_liked_songs_do_not_read_the_whole_history_again_and_again(tmp_path):
    s = Store(tmp_path / "t.db")

    def heard(event, ids):
        s.db.executemany("INSERT INTO events (account, ts, video_id, title, event) VALUES (?,?,?,?,?)",
                         [(s.account, 1000.0 + i, f"{event}{i:07d}", "Song", event) for i in ids])
        s.db.commit()
        s.db.execute("PRAGMA optimize")  # as at every stop

    heard("like", range(5000))
    before = steps(s.db, s.liked_tracks)
    heard("play", range(5000, 25000))
    assert [t["video_id"] for t in s.liked_tracks()] == [f"like{i:07d}" for i in reversed(range(5000))]
    assert steps(s.db, s.liked_tracks) < 3 * before, "the plays are read through once at most, not once for every 500 likes"


def test_closing_a_big_library_import_reads_it_once_not_once_per_playlist(tmp_path):
    """It is one write, and nobody's play or like can be saved until it is done."""
    s = Store(tmp_path / "t.db")
    songs = [{"title": f"Song {i}", "artists": ["Band"]} for i in range(8000)]
    iid = s.start_import("spotify", [(f"k{p}", f"List {p}", songs[:80]) for p in range(100)], songs, [])
    s.db.execute("UPDATE import_items SET state=CASE WHEN seq % 20 THEN 'hit' ELSE 'miss' END")
    s.db.commit()
    s.db.execute("PRAGMA optimize")
    read_once = steps(s.db, lambda: s.db.execute("SELECT SUM(LENGTH(want)) FROM import_items").fetchone())
    closing = steps(s.db, lambda: s.finish_import(iid))
    assert closing < 10 * read_once
    lists = [s.playlist_meta(p["id"]) for p in s.playlists()]
    assert {(p["state"], *p["missed"]) for p in lists} == {("ready", *(f"Song {i} — Band" for i in (19, 39, 59, 79)))}, "in order"
