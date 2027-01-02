"""What tapedeck remembers besides downloaded files: your listening events and your privacy rules.

Everything stays in the local SQLite file. Nothing here is ever sent anywhere.
"""
import collections
import contextlib
import datetime
import functools
import hashlib
import json
import math
import os
import re
import secrets
import sqlite3
import threading
import time
import unicodedata
import weakref
from collections.abc import Callable
from pathlib import Path
from typing import Self

from . import config, exports, sealed
from .match import norm, song_key
from .models import UNTITLED
from .privacy import key, split_artists

OPINIONS = ("like", "unlike", "dislike")  # of one song, the latest one counts
EVENTS = ("play", "finish", "skip", *OPINIONS)
WEIGHT = {"play": 0.3, "finish": 1.0, "skip": -1.0}
HALF_LIFE_DAYS = 14.0
VIA_DAYS = 90


def hour_at(ts: float, tz_offset_min: int | None) -> int:
    """The hour of the day at `ts` for a listener that many minutes behind UTC; on this server's clock when unknown."""
    return (time.localtime(ts) if tz_offset_min is None else time.gmtime(ts - tz_offset_min * 60)).tm_hour


MORE_SONGS = "?"  # among the songs of a hidden album: some of them got no answer yet
RULE_KINDS = ("song", "artist", "album")
TASTE_EXCLUSION_KINDS = ("track", "playlist")
TASTE_BLOCK_KINDS = ("artist", "genre")
FOLLOW_SCORE = 1.0  # an artist you followed on another service, in your top artists
_CHANNEL_ID_RE = re.compile(r"^UC[A-Za-z0-9_-]{22}\Z")


def genre_key(name: str | None) -> str:
    """Normalized comparison key for a genre or tag name."""
    raw = unicodedata.normalize("NFKD", str(name or "")).casefold()
    k = re.sub(r"[^a-z0-9]+", "", raw)
    return k or str(name or "").strip().casefold()


_THREAD_LOCAL = threading.local()
_POOLS_LOCK = threading.Lock()
_WAL_LOCK = threading.Lock()
_ALL_POOLS: list[
    tuple[
        weakref.ref[threading.Thread],
        dict[tuple[int, int], tuple[sqlite3.Connection, Path]],
        threading.Lock,
    ]
] = []


def _reap_dead_pools() -> None:
    """Pop entries whose owning thread has exited and close any leftover pooled connections."""
    dead: list[tuple[dict[tuple[int, int], tuple[sqlite3.Connection, Path]], threading.Lock]] = []
    alive = []
    with _POOLS_LOCK:
        for entry in _ALL_POOLS:
            t = entry[0]()
            if t is None or not t.is_alive():
                dead.append((entry[1], entry[2]))
            else:
                alive.append(entry)
        _ALL_POOLS[:] = alive
    for conns, lock in dead:
        _close_pool_entries(conns, lock)


def _thread_pool() -> tuple[dict[tuple[int, int], tuple[sqlite3.Connection, Path]], threading.Lock]:
    pool = getattr(_THREAD_LOCAL, "pool", None)
    if pool is None:
        conns: dict[tuple[int, int], tuple[sqlite3.Connection, Path]] = {}
        lock = threading.Lock()
        pool = (conns, lock)
        _THREAD_LOCAL.pool = pool
        tref = weakref.ref(threading.current_thread())
        with _POOLS_LOCK:
            _ALL_POOLS.append((tref, conns, lock))
        _reap_dead_pools()
    return pool


class _Conn(sqlite3.Connection):
    """Python begins a transaction before a write runs, and leaves it open when the write is refused (a value SQLite can't
    hold, a database busy for too long). It must not stay: this thread's next _write_tx would join it and never commit."""

    def _run(self, statement: Callable, *args) -> sqlite3.Cursor:
        outer = self.in_transaction
        try:
            return statement(*args)
        except BaseException:
            if not outer and self.in_transaction:
                self.rollback()
            raise

    def execute(self, *args) -> sqlite3.Cursor:
        return self._run(super().execute, *args)

    def executemany(self, *args) -> sqlite3.Cursor:
        return self._run(super().executemany, *args)


def _open_conn(path: Path) -> sqlite3.Connection:
    with _WAL_LOCK:  # nobody writes to a new file before it is switched to WAL: the switch would fail as locked
        existed = path.exists()
        db = sqlite3.connect(path, timeout=30, check_same_thread=False, factory=_Conn)
        if not existed:
            db.execute("PRAGMA journal_mode=WAL")
    db.row_factory = sqlite3.Row
    db.execute("PRAGMA synchronous=NORMAL")
    db.execute("PRAGMA temp_store=MEMORY")
    db.execute("PRAGMA cache_size=-16000")
    db.execute("PRAGMA mmap_size=134217728")
    return db


def _db_key(path: Path) -> tuple[Path, int, int]:
    resolved = path.resolve()
    try:
        st = os.stat(resolved)
        return (resolved, st.st_dev, st.st_ino)
    except OSError:
        return (resolved, 0, 0)


def _pool_get(
    raw_path: Path,
) -> tuple[
    sqlite3.Connection,
    dict[tuple[int, int], tuple[sqlite3.Connection, Path]],
    threading.Lock,
    tuple[int, int],
    Path,
]:
    """Look up or open the current thread's pooled connection, keyed by (st_dev, st_ino).
    Fast path uses a single os.stat() (~2 us) without walking parent directories via Path.resolve()."""
    conns, lock = _thread_pool()
    try:
        st = os.stat(raw_path)
        ino_key = (st.st_dev, st.st_ino)
    except OSError:
        ino_key = (0, 0)
    with lock:
        if ino_key[1] != 0:
            hit = conns.get(ino_key)
            if hit is not None:
                return hit[0], conns, lock, ino_key, hit[1]
        resolved = raw_path.resolve()
        db = _open_conn(resolved)
        try:
            st = os.stat(resolved)
            ino_key = (st.st_dev, st.st_ino)
        except OSError:
            ino_key = (0, 0)
        for stale_k in [ok for ok, (_, p) in conns.items() if p == resolved and ok != ino_key]:
            stale_db, _ = conns.pop(stale_k)
            try:
                stale_db.close()
            except sqlite3.Error:
                pass
        conns[ino_key] = (db, resolved)
        return db, conns, lock, ino_key, resolved


def connect(path: Path | None = None, *, pooled: bool = True) -> sqlite3.Connection:
    """Thread-local pooled SQLite connection per (resolved path, dev, ino), shared by Store and Log."""
    raw = Path(path) if path is not None else config.data_dir() / "tapedeck.db"
    if not pooled:
        return _open_conn(raw.resolve())
    return _pool_get(raw)[0]


def _close_pool_entries(
    conns: dict[tuple[int, int], tuple[sqlite3.Connection, Path]],
    lock: threading.Lock,
) -> None:
    with lock:
        items = list(conns.values())
        conns.clear()
    for db, _ in items:
        try:
            db.execute("PRAGMA optimize")
        except sqlite3.Error:
            pass
        try:
            db.close()
        except sqlite3.Error:
            pass


def close_thread_conns() -> None:
    """Run PRAGMA optimize and close every pooled SQLite connection owned by the current thread."""
    conns, lock = _thread_pool()
    _close_pool_entries(conns, lock)


def upkeep_thread(name: str, run: Callable[[], None]) -> threading.Thread:
    """Start a thread that works by itself while the server runs, and closes its own connections when it ends."""
    def whole():
        try:
            run()
        finally:
            close_thread_conns()
    thread = threading.Thread(target=whole, name=name, daemon=True)
    thread.start()
    return thread


def close_all_thread_conns() -> None:
    """Run PRAGMA optimize and close the pooled SQLite connections at shutdown: this thread's, those of threads that have
    ended, and those of the threads that answer requests, which rest by then. A background thread (a feed, a download,
    an import) may still be reading: closed from here, its connection crashes the whole process inside SQLite. It keeps
    it until the process ends, so the write-ahead log has to be emptied after this (sealed.empty_log)."""
    close_thread_conns()
    with _POOLS_LOCK:
        pools = list(_ALL_POOLS)
    for owner, conns, lock in pools:
        thread = owner()
        if thread is not None and thread.name.startswith("AnyIO worker"):
            _close_pool_entries(conns, lock)
    _reap_dead_pools()


_STORE_INITED: set[tuple[Path, int, int]] = set()
_STORE_LOCK = threading.Lock()


def artist_key(name: str | None) -> str:
    return key(name)


class ImportRunning(Exception):
    """This account already has an import matching."""


def _label(want: dict, state: str = "miss") -> str:
    """How a missed song or artist is listed: "Title — Artist", or the artist's name. One YouTube Music kept failing
    on says so: importing again retries it."""
    if "name" in want:
        label = want["name"]
    else:
        arts = ", ".join(want.get("artists") or [])
        title = want.get("title") or want.get("video_id") or "?"
        label = f"{title} — {arts}" if arts else title
    return f"{label} (not checked: YouTube Music kept failing; import again to retry)" if state == "unchecked" else label


OWNER = "owner"
ROLES = ("person", "admin")  # what an account can be given; the owner account is the owner, always and only
# What the owner may keep a person from doing, as the refusal and the activity list say it. The owner and admins always may.
MAY = {"download": ("download music", "downloading music"), "import": ("import playlists", "importing playlists"),
       "social": ("use jams and sharing", "using jams and sharing")}
ACCOUNT_NAME = re.compile(r"^[a-z0-9][a-z0-9_-]{0,31}\Z")


class AccountDisabled(PermissionError):
    """The right password, for an account an admin turned off."""

    def __init__(self):
        super().__init__("This account is turned off. Ask the person who runs this server.")


class UsernameTaken(ValueError):
    """Someone else signs in with this username."""


def clean_username(name) -> str:
    username = name.strip().lower() if isinstance(name, str) else ""
    if not ACCOUNT_NAME.match(username):
        raise ValueError("usernames are 1-32 lowercase letters, digits, - or _")
    return username


def _printable(text: str) -> str:
    """Without control characters and half characters (lone surrogates), which no JSON answer can carry."""
    return "".join(c for c in text if unicodedata.category(c) not in ("Cc", "Cs"))


def clean_display_name(name) -> str:
    name = _printable(" ".join(name.split())).strip() if isinstance(name, str) else ""
    if not name:
        raise ValueError("a display name needs at least one letter")
    return name[:40]


def _check_password(password) -> str:
    if not isinstance(password, str) or len(password) < PASSWORD_MIN:
        raise ValueError(f"passwords need at least {PASSWORD_MIN} characters")
    return password


PLAYLIST_END = 1e9  # the slot every app sends for "at the end"


def _check_slot(slot) -> float:
    if isinstance(slot, bool) or not isinstance(slot, (int, float)) or not math.isfinite(slot) or slot < 0:
        raise ValueError("slot must be a finite number >= 0")
    return float(slot)


def _row_artists(r) -> list[str]:
    """Read artist list from an events row: prefers lossless artists_json, falls back to comma-split text."""
    try:
        raw_json = r["artists_json"]
    except (IndexError, KeyError):
        raw_json = None
    if raw_json:
        try:
            parsed = json.loads(raw_json)
            if isinstance(parsed, list):
                return [str(a).strip() for a in parsed if isinstance(a, str) and a.strip()]
        except ValueError:
            pass
    return [a.strip() for a in (r["artist"] or "").split(",") if a.strip()]


def _merge_event_track(existing: dict | None, r) -> dict:
    """Fold an events row into a Track dict without overwriting known fields with None/empty."""
    vid = r["video_id"]
    base = existing if existing else {
        "video_id": vid, "title": None, "artists": [], "album": None,
        "album_id": None, "artist_id": None, "cover": None, "duration": None,
    }
    for field in ("title", "album", "album_id", "artist_id", "cover"):
        val = r[field]
        if val:
            base[field] = val
    arts = _row_artists(r)
    if arts:
        base["artists"] = arts
    try:
        dur = r["duration"]
    except (IndexError, KeyError):
        dur = None
    if dur:
        base["duration"] = int(dur)
    return base


def _hash(token: str) -> str:
    return hashlib.sha256(token.encode()).hexdigest()


# Passwords: scrypt (OpenSSL via hashlib), 16 MiB per check, random 16-byte salt. Stored as
# "scrypt$n$r$p$salt$hash" so the cost can be raised later without breaking old rows.
_SCRYPT = (2 ** 14, 8, 1)
PASSWORD_MIN = 6


def hash_password(password: str) -> str:
    n, r, p = _SCRYPT
    salt = secrets.token_bytes(16)
    dk = hashlib.scrypt(password.encode(), salt=salt, n=n, r=r, p=p, dklen=32)
    return f"scrypt${n}${r}${p}${salt.hex()}${dk.hex()}"


def verify_password(password: str, stored: str) -> bool:
    try:
        algo, n, r, p, salt, want = stored.split("$")
        if algo != "scrypt":
            return False
        dk = hashlib.scrypt(password.encode(), salt=bytes.fromhex(salt), n=int(n), r=int(r), p=int(p),
                            dklen=len(want) // 2)
    except (ValueError, TypeError):
        return False
    return secrets.compare_digest(dk.hex(), want)


# A fixed, valid scrypt hash (of "timing-equaliser", same parameters as hash_password): unknown usernames cost one
# scrypt like real ones from the very first login, and importing tapedeck.store costs nothing.
_DUMMY_HASH = "scrypt$16384$8$1$d9afe4476f40da1898328ce397f5b768$fe22d1f54e16a0ce21ea67a24df0189f8ac68ae0ced8ea1a2a42c080921b1877"


def _dummy_hash() -> str:
    return _DUMMY_HASH


class Store:
    """One person's view of the database. `account` picks whose listening events and privacy rules these are;
    "owner" is the person behind the env owner token. Agent permissions and the account list are shared."""

    def __init__(self, path: Path | None = None, account: str = OWNER, key: sealed.Key | None = None):
        """key: what opens this account's listening history when it is encrypted (sealed.py)."""
        raw = Path(path) if path is not None else config.data_dir() / "tapedeck.db"
        self.account = account
        self.key = key
        self._closed = False
        self._closed_db: sqlite3.Connection | None = None
        self._custom_db: sqlite3.Connection | None = None
        _, _, _, ino_key, resolved = _pool_get(raw)
        self._path = resolved
        init_key = (resolved, ino_key[0], ino_key[1])
        if init_key not in _STORE_INITED:
            with _STORE_LOCK:
                init_key = _db_key(self._path)
                if init_key not in _STORE_INITED:
                    if os.name == "posix":  # tokens and everyone's history: never readable by others
                        for end in ("", "-wal", "-shm"):  # the database first: SQLite gives the other two its mode
                            with contextlib.suppress(OSError):  # not there, or on a drive without permissions
                                os.chmod(f"{self._path}{end}", 0o600)
                    self.db.execute("PRAGMA journal_mode=WAL")
                    self._init_schema()
                    self._migrate()
                    self.db.execute("PRAGMA optimize")
                    _STORE_INITED.add(_db_key(self._path))

    @contextlib.contextmanager
    def _write_tx(self):
        """Atomic BEGIN IMMEDIATE write transaction (or SAVEPOINT if already in a transaction)."""
        db = self.db
        if db.in_transaction:
            sp = f"sp_{secrets.token_hex(4)}"
            db.execute(f"SAVEPOINT {sp}")
            try:
                yield db
            except BaseException:
                db.execute(f"ROLLBACK TO SAVEPOINT {sp}")
                db.execute(f"RELEASE SAVEPOINT {sp}")
                raise
            else:
                db.execute(f"RELEASE SAVEPOINT {sp}")
            return
        db.execute("BEGIN IMMEDIATE")
        try:
            yield db
        except BaseException:
            if db.in_transaction:
                db.rollback()
            raise
        else:
            if db.in_transaction:
                db.commit()

    def _init_schema(self) -> None:
        stmts = (
            (
                "CREATE TABLE IF NOT EXISTS events (ts REAL, video_id TEXT, title TEXT, artist TEXT, album TEXT,"
                " album_id TEXT, artist_id TEXT, cover TEXT, event TEXT, account TEXT NOT NULL DEFAULT 'owner',"
                " duration REAL, imported INTEGER NOT NULL DEFAULT 0, artists_json TEXT, via TEXT,"
                " taste_excluded INTEGER NOT NULL DEFAULT 0)"
            ),
            "CREATE INDEX IF NOT EXISTS events_vid ON events(video_id)",
            (
                "CREATE TABLE IF NOT EXISTS private (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT, key TEXT,"
                " ref TEXT, label TEXT, created REAL, account TEXT NOT NULL DEFAULT 'owner', UNIQUE(account, kind, key))"
            ),
            # The songs on a hidden album (`rule`). In a table of its own, so an older Tapedeck can still open the database.
            "CREATE TABLE IF NOT EXISTS private_songs (rule INTEGER NOT NULL, video_id TEXT NOT NULL, PRIMARY KEY (rule, video_id))",
            "CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT)",
            "CREATE TABLE IF NOT EXISTS accounts (name TEXT PRIMARY KEY, token_sha256 TEXT UNIQUE NOT NULL, created REAL)",
            (
                "CREATE TABLE IF NOT EXISTS logins (username TEXT PRIMARY KEY, account TEXT UNIQUE NOT NULL,"
                " pw TEXT NOT NULL, created REAL)"
            ),
            "CREATE TABLE IF NOT EXISTS sessions (token_sha256 TEXT PRIMARY KEY, account TEXT NOT NULL, created REAL)",
            "CREATE TABLE IF NOT EXISTS pair_codes (code_sha256 TEXT PRIMARY KEY, account TEXT NOT NULL, expires REAL NOT NULL)",
            (
                "CREATE TABLE IF NOT EXISTS playlist_items (id INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL,"
                " playlist_id TEXT NOT NULL, slot REAL NOT NULL, video_id TEXT NOT NULL, track TEXT NOT NULL, added REAL)"
            ),
            "CREATE INDEX IF NOT EXISTS playlist_items_pid ON playlist_items(account, playlist_id)",
            (
                "CREATE TABLE IF NOT EXISTS playlists (id TEXT PRIMARY KEY, account TEXT NOT NULL, name TEXT NOT NULL,"
                " source TEXT, source_url TEXT, state TEXT NOT NULL DEFAULT 'ready', missed TEXT, created REAL, updated REAL)"
            ),
            "CREATE INDEX IF NOT EXISTS playlists_account ON playlists(account)",
            "CREATE TABLE IF NOT EXISTS xmatch (key TEXT PRIMARY KEY, track TEXT, ts REAL)",
            (
                "CREATE TABLE IF NOT EXISTS imports (id INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL,"
                " service TEXT NOT NULL, state TEXT NOT NULL, error TEXT, created REAL, updated REAL,"
                " history_plays INTEGER NOT NULL DEFAULT 0, history_added INTEGER NOT NULL DEFAULT 0)"
            ),
            (
                "CREATE TABLE IF NOT EXISTS import_items (import_id INTEGER NOT NULL, seq INTEGER NOT NULL,"
                " what TEXT NOT NULL, target TEXT, want TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'pending', added INTEGER,"
                " PRIMARY KEY (import_id, seq))"
            ),
            (
                "CREATE TABLE IF NOT EXISTS followed (account TEXT NOT NULL, key TEXT NOT NULL, name TEXT NOT NULL,"
                " artist_id TEXT, source TEXT, added REAL, PRIMARY KEY (account, key))"
            ),
            (  # listening done on another service (a Spotify export): never counted as Tapedeck listening
                "CREATE TABLE IF NOT EXISTS outside_plays (account TEXT NOT NULL, source TEXT NOT NULL, ts REAL NOT NULL,"
                " title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT, ms INTEGER NOT NULL, spotify_id TEXT,"
                " UNIQUE(account, source, ts, title, artist))"
            ),
            "CREATE INDEX IF NOT EXISTS outside_plays_ts ON outside_plays(account, ts)",  # recap: one account, a range
            (
                "CREATE TABLE IF NOT EXISTS picks (account TEXT NOT NULL, artist_id TEXT NOT NULL, name TEXT NOT NULL,"
                " cover TEXT, ts REAL, PRIMARY KEY (account, artist_id))"
            ),
            (
                "CREATE TABLE IF NOT EXISTS outside_cache (key TEXT PRIMARY KEY, value TEXT NOT NULL, ts REAL NOT NULL)"
            ),
            "CREATE INDEX IF NOT EXISTS outside_cache_ts ON outside_cache(ts)",
            # Beside `accounts` and `sessions`, not columns in them: an older Tapedeck opening this database (a rollback)
            # inserts into those two by position, so a new column there would break signing in.
            (
                "CREATE TABLE IF NOT EXISTS people (account TEXT PRIMARY KEY, role TEXT NOT NULL DEFAULT 'person',"
                " disabled REAL, last_seen REAL, may TEXT)"
            ),
            (
                "CREATE TABLE IF NOT EXISTS session_info (token_sha256 TEXT PRIMARY KEY, account TEXT NOT NULL,"
                " device TEXT, last_seen REAL)"
            ),
            (  # sign-ins and what admins did: `account` is who it was about, `actor` who did it (NULL: themselves)
                "CREATE TABLE IF NOT EXISTS activity (id INTEGER PRIMARY KEY AUTOINCREMENT, ts REAL NOT NULL,"
                " what TEXT NOT NULL, account TEXT, actor TEXT, detail TEXT)"
            ),
            "CREATE INDEX IF NOT EXISTS activity_ts ON activity(ts)",
            "CREATE TABLE IF NOT EXISTS avatars (account TEXT PRIMARY KEY, image BLOB NOT NULL, version TEXT NOT NULL)",
            (
                "CREATE TABLE IF NOT EXISTS taste_exclusions (account TEXT NOT NULL,"
                " kind TEXT NOT NULL CHECK(kind IN ('track','playlist')), target_id TEXT NOT NULL,"
                " created_at REAL NOT NULL, PRIMARY KEY (account, kind, target_id))"
            ),
            (
                "CREATE TABLE IF NOT EXISTS taste_blocklist (account TEXT NOT NULL,"
                " kind TEXT NOT NULL CHECK(kind IN ('artist','genre')), key TEXT NOT NULL,"
                " label TEXT NOT NULL, created_at REAL NOT NULL, PRIMARY KEY (account, kind, key))"
            ),
            (
                "CREATE TABLE IF NOT EXISTS flows (id TEXT PRIMARY KEY, account TEXT NOT NULL, name TEXT NOT NULL,"
                " template TEXT, enabled INTEGER NOT NULL DEFAULT 1, recipe TEXT NOT NULL,"
                " last_refreshed REAL, last_artists TEXT, created_at REAL NOT NULL, updated_at REAL NOT NULL)"
            ),
            "CREATE INDEX IF NOT EXISTS flows_account ON flows(account)",
            (
                "CREATE TABLE IF NOT EXISTS flow_tracks (flow_id TEXT NOT NULL, account TEXT NOT NULL,"
                " position INTEGER NOT NULL, video_id TEXT NOT NULL, track TEXT NOT NULL, source TEXT NOT NULL,"
                " reason TEXT NOT NULL, PRIMARY KEY (flow_id, position))"
            ),
            "CREATE INDEX IF NOT EXISTS flow_tracks_account ON flow_tracks(account, flow_id)",
            (
                "CREATE TABLE IF NOT EXISTS smart_repeat_plans (video_id TEXT PRIMARY KEY, file_size INTEGER NOT NULL,"
                " mtime_ms INTEGER NOT NULL, bpm REAL NOT NULL, features TEXT, plan TEXT NOT NULL, updated_at REAL NOT NULL)"
            ),
        )
        with self._write_tx() as db:
            for sql in stmts:
                db.execute(sql)

    @property
    def db(self) -> sqlite3.Connection:
        if self._custom_db is not None:
            return self._custom_db
        if self._closed:
            if self._closed_db is not None:
                return self._closed_db
            raise sqlite3.ProgrammingError("Cannot operate on a closed database.")
        db, _, _, _, resolved = _pool_get(self._path)
        self._path = resolved
        return db

    @db.setter
    def db(self, value: sqlite3.Connection) -> None:
        self._custom_db = value

    def close(self) -> None:
        self._closed = True
        if self._custom_db is not None:
            self._custom_db.close()
            return
        conns, lock = _thread_pool()
        db: sqlite3.Connection | None = None
        with lock:
            try:
                st = os.stat(self._path)
                ino_key: tuple[int, int] | None = (st.st_dev, st.st_ino)
            except OSError:
                ino_key = None
            if ino_key is not None and ino_key in conns:
                db, _ = conns.pop(ino_key)
            else:
                for k, (c, p) in list(conns.items()):
                    if p == self._path:
                        db = c
                        conns.pop(k, None)
                        break
        if db is not None:
            self._closed_db = db
            db.close()
        _reap_dead_pools()

    def __enter__(self) -> Self:
        return self

    def __exit__(self, *exc) -> None:
        self.close()

    def _migrate(self) -> None:
        """0.2.0 databases had no accounts: their events and rules become the owner's.
        Serialized inside BEGIN IMMEDIATE so multiple processes opening the DB never collide."""
        with self._write_tx() as db:
            tables = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
            if "events" in tables:
                cols = {r[1] for r in db.execute("PRAGMA table_info(events)")}
                if "account" not in cols:
                    db.execute("ALTER TABLE events ADD COLUMN account TEXT NOT NULL DEFAULT 'owner'")
                if "duration" not in cols:  # song length in seconds, for the recap's minutes; older events stay NULL
                    db.execute("ALTER TABLE events ADD COLUMN duration REAL")
                if "imported" not in cols:  # a like brought over from another service: taste, but not listening history
                    db.execute("ALTER TABLE events ADD COLUMN imported INTEGER NOT NULL DEFAULT 0")
                if "artists_json" not in cols:  # preserves exact artist list (e.g. "Tyler, The Creator")
                    db.execute("ALTER TABLE events ADD COLUMN artists_json TEXT")
                if "via" not in cols:  # which kinds of pick suggested the song (genius.trust); NULL: the listener found it
                    db.execute("ALTER TABLE events ADD COLUMN via TEXT")
                if "taste_excluded" not in cols:  # 1 when played from an excluded playlist/flow: still in Recap, not taste
                    db.execute("ALTER TABLE events ADD COLUMN taste_excluded INTEGER NOT NULL DEFAULT 0")
                db.execute("CREATE INDEX IF NOT EXISTS events_plays ON events(ts) WHERE event='play'")  # everyone's, by time
                db.execute("CREATE INDEX IF NOT EXISTS events_account ON events(account, ts)")
                db.execute("CREATE INDEX IF NOT EXISTS events_account_event ON events(account, event, ts)")
                db.execute("CREATE INDEX IF NOT EXISTS events_account_vid_event ON events(account, video_id, event)")
            if "people" in tables and "may" not in {r[1] for r in db.execute("PRAGMA table_info(people)")}:  # NULL: the server's own rule
                db.execute("ALTER TABLE people ADD COLUMN may TEXT")
            if "private" in tables:
                cols = {r[1] for r in db.execute("PRAGMA table_info(private)")}
                if "account" not in cols:  # UNIQUE(kind, key) must become per account: rebuild the table
                    db.execute("DROP TABLE IF EXISTS private_new")
                    db.execute(
                        "CREATE TABLE private_new (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT, key TEXT, ref TEXT,"
                        " label TEXT, created REAL, account TEXT NOT NULL DEFAULT 'owner', UNIQUE(account, kind, key))"
                    )
                    db.execute(
                        "INSERT INTO private_new (id, kind, key, ref, label, created, account)"
                        " SELECT id, kind, key, ref, label, created, 'owner' FROM private"
                    )
                    db.execute("DROP TABLE private")
                    db.execute("ALTER TABLE private_new RENAME TO private")
            if "imports" in tables:
                cols = {r[1] for r in db.execute("PRAGMA table_info(imports)")}
                if "history_plays" not in cols:  # listening history read from the export, and how much of it was new
                    db.execute("ALTER TABLE imports ADD COLUMN history_plays INTEGER NOT NULL DEFAULT 0")
                    db.execute("ALTER TABLE imports ADD COLUMN history_added INTEGER NOT NULL DEFAULT 0")
            if "playlist_items" in tables:
                db.execute(
                    "CREATE INDEX IF NOT EXISTS playlist_items_order"
                    " ON playlist_items(account, playlist_id, slot, id)"
                )
                db.execute(
                    "CREATE INDEX IF NOT EXISTS playlist_items_vid"
                    " ON playlist_items(account, playlist_id, video_id)"
                )
            if "sessions" in tables:
                db.execute("CREATE INDEX IF NOT EXISTS sessions_account ON sessions(account)")
            if "imports" in tables:
                db.execute("CREATE INDEX IF NOT EXISTS imports_account_state ON imports(account, state, id)")
            if "import_items" in tables:
                db.execute(
                    "CREATE INDEX IF NOT EXISTS import_items_pending ON import_items(import_id, state, seq)"
                )
                db.execute(
                    "CREATE INDEX IF NOT EXISTS import_items_target ON import_items(import_id, target, state, seq)"
                )
            sealed.prepare(db)

    # ---- encrypted listening history (sealed.py) --------------------------------------------
    @property
    def encrypted(self) -> bool:
        """Whether this account's listening history is encrypted."""
        return sealed.key_row(self.db, self.account) is not None

    def _key_now(self) -> tuple[bool, sealed.Key | None]:
        """(encrypted?, the key if this store holds the one in use). Asked every time: it can be turned on, turned off
        or reset by another request."""
        row = sealed.key_row(self.db, self.account)
        mine = row and self.key and self.key.account == self.account and self.key.key_id == row["key_id"]
        return row is not None, self.key if mine else None

    @property
    def locked(self) -> bool:
        """Encrypted, and this store can't open it. Reading then finds nothing, and writing raises sealed.Locked."""
        encrypted, key_ = self._key_now()
        return encrypted and key_ is None

    @property
    def heard(self) -> "sqlite3.Connection | sealed.Heard":
        """Where to read this account's `events` and `outside_plays`: this database, or the opened history. Only
        `.execute(...)` works on both."""
        encrypted, key_ = self._key_now()
        if not encrypted:
            return self.db
        return sealed.opened(self._path, self.db, key_) if key_ else sealed.nothing()

    def _writing_key(self) -> sealed.Key | None:
        """Call inside the transaction that writes: the key to seal with, or None to write plainly."""
        encrypted, key_ = self._key_now()
        if encrypted and key_ is None:
            raise sealed.Locked
        return key_

    # ---- accounts ---------------------------------------------------------------------------
    def add_account(self, name: str) -> str:
        """Create a person and return their token. Only its SHA-256 is stored; the token is shown once."""
        if not isinstance(name, str) or not ACCOUNT_NAME.match(name):
            raise ValueError("account names are 1-32 lowercase letters, digits, - or _")
        if name in (OWNER, "agent"):
            raise ValueError(f'"{name}" is reserved (the env tokens use it)')
        token = secrets.token_urlsafe(24)
        token_hash = _hash(token)
        with self._write_tx() as db:
            if db.execute("SELECT 1 FROM accounts WHERE name=?", (name,)).fetchone():
                raise ValueError(f"account {name!r} already exists")
            try:
                db.execute("INSERT INTO accounts VALUES (?,?,?)", (name, token_hash, time.time()))
            except sqlite3.IntegrityError as e:
                raise ValueError(f"account {name!r} already exists") from e
            db.execute("DELETE FROM people WHERE account=?", (name,))  # never inherit a removed account's role
        return token

    def account_for_token(self, token: str) -> str | None:
        """A person's legacy account token, or a sign-in session (any account, the owner included)."""
        if not token:
            return None
        # No cache: `tapedeck account remove/password` changes logins from another process, and the indexed lookup
        # costs ~26 us (a cache saved ~5 us, measured 2026-12-08).
        h = _hash(token)
        db = self.db
        row = db.execute("SELECT name FROM accounts WHERE token_sha256=?", (h,)).fetchone() \
            or db.execute("SELECT account FROM sessions WHERE token_sha256=?", (h,)).fetchone()
        return row[0] if row and not self._is_off(db, row[0]) else None

    def signed_in(self, token: str) -> tuple[str, sealed.Key | None] | None:
        """(account, the key to its history) for a token. An encrypted account is opened by its sessions only: a token
        that brings no key, such as an old-style account token, gets nobody in."""
        account = self.account_for_token(token)
        if account is None or sealed.key_row(self.db, account) is None:
            return (account, None) if account else None
        key_ = sealed.take(self.db, account, "session", token)
        if key_ is None:
            return None
        sealed.sweep(self, key_)
        return account, key_

    @staticmethod
    def _exists(db: sqlite3.Connection, account: str) -> bool:
        return account == OWNER or db.execute("SELECT 1 FROM accounts WHERE name=?", (account,)).fetchone() is not None

    @staticmethod
    def _is_off(db: sqlite3.Connection, account: str) -> bool:
        return db.execute("SELECT 1 FROM people WHERE account=? AND disabled IS NOT NULL", (account,)).fetchone() is not None

    def is_off(self, account: str) -> bool:
        """This account is turned off (Admin): it can't sign in, and others don't see it."""
        return self._is_off(self.db, account)

    def is_shut(self, account: str) -> bool:
        """This account is turned off, or there is no such account any more."""
        return self._is_off(self.db, account) or not self._exists(self.db, account)

    def accounts(self) -> list[dict]:
        return [dict(r) for r in self.db.execute(
            "SELECT a.name, a.created, l.username FROM accounts a LEFT JOIN logins l ON l.account=a.name ORDER BY a.name")]

    def remove_account(self, name: str) -> bool:
        """Revokes the token, the login and every signed-in device. Their listening history stays."""
        if name == OWNER:
            return False
        with self._write_tx() as db:
            cur = db.execute("DELETE FROM accounts WHERE name=?", (name,))
            if cur.rowcount == 0:
                return False
            db.execute("DELETE FROM logins WHERE account=?", (name,))
            self._sign_out(db, name)
            db.execute("DELETE FROM people WHERE account=?", (name,))
            db.execute("DELETE FROM settings WHERE key IN (?, ?)", (f"backrooms:{name}", f"audiobookshelf:{name}"))
            return True

    # ---- people, for the admin pages ---------------------------------------------------------
    def role(self, account: str) -> str:
        """"owner", "admin" or "person"."""
        if account == OWNER:
            return OWNER
        row = self.db.execute("SELECT role FROM people WHERE account=?", (account,)).fetchone()
        return row[0] if row and row[0] in ROLES else "person"

    def set_role(self, account: str, role: str) -> None:
        if role not in ROLES or account == OWNER:
            raise ValueError(f"role must be one of {', '.join(ROLES)}")
        with self._write_tx() as db:
            db.execute("INSERT INTO people (account, role) VALUES (?,?)"
                       " ON CONFLICT(account) DO UPDATE SET role=excluded.role", (account, role))

    def create_person(self, username: str, password: str, role: str = "person", display_name: str | None = None) -> str:
        """A new account with a login, all or nothing. Returns the account's permanent name: the username, or when an
        earlier account had that name, the username with a number, so nobody lands in someone else's history."""
        username = clean_username(username)
        if username in (OWNER, "agent"):
            raise ValueError(f'"{username}" is reserved; choose another username')
        pw_hash = hash_password(_check_password(password))  # scrypt before the write lock
        with self._write_tx() as db:
            self._check_free(db, username, None)
            name, n = username, 2
            while self._ever_used(db, name):
                name, n = f"{username[:26]}-{n}", n + 1
            self.add_account(name)  # its token is dropped: this person signs in with a password
            db.execute("INSERT INTO logins VALUES (?,?,?,?)", (username, name, pw_hash, time.time()))
            self.set_role(name, role)
            if display_name is not None:
                self._put_display_name(db, name, display_name)
        return name

    @staticmethod
    def _account_tables(db: sqlite3.Connection) -> list[str]:
        """Every table with rows that belong to an account, read from the schema so a new table is never forgotten."""
        return [r[0] for r in db.execute("SELECT m.name FROM sqlite_master m JOIN pragma_table_info(m.name) c"
                                         " WHERE m.type='table' AND c.name='account' ORDER BY m.name")]

    def _ever_used(self, db: sqlite3.Connection, name: str) -> bool:
        """An account has or had this name: `tapedeck account remove` leaves a person's history, settings and downloads."""
        return self._exists(db, name) or any(
            db.execute(f'SELECT 1 FROM "{t}" WHERE account=? LIMIT 1', (name,)).fetchone()
            for t in self._account_tables(db)
        ) or bool(db.execute(f"SELECT 1 FROM settings WHERE {self._SETTING_OF} LIMIT 1", (name,)).fetchone()) or bool(
            self._has_jobs(db) and db.execute("SELECT 1 FROM jobs WHERE actor=? LIMIT 1", (name,)).fetchone()) or bool(
            self._has_table(db, "social_jams")  # a jam knows its people by name until it is over
            and db.execute("SELECT 1 FROM social_jams WHERE instr(data, ?) LIMIT 1", (f'"server:{name}"',)).fetchone())

    _SETTING_OF = "instr(key, ':') > 0 AND substr(key, instr(key, ':') + 1)=?"  # "profile:sara" is sara's

    @staticmethod
    def _has_table(db: sqlite3.Connection, name: str) -> bool:
        return db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?", (name,)).fetchone() is not None

    @classmethod
    def _has_jobs(cls, db: sqlite3.Connection) -> bool:
        """library.Log makes the jobs table in this same database, the first time it is used."""
        return cls._has_table(db, "jobs")

    def update_person(self, account: str, username: str | None = None, display_name: str | None = None,
                      role: str | None = None, disabled: bool | None = None,
                      may: dict[str, bool | None] | None = None) -> None:
        """Change what is given, all or nothing. Turning an account off signs its devices out. `may` changes only the
        permissions it names; None there means: follow the server."""
        with self._write_tx() as db:
            if not self._exists(db, account):  # deleted meanwhile
                raise LookupError("There is no such account")
            if username is not None:
                username = clean_username(username)
                if username in (OWNER, "agent") and account != OWNER:
                    raise ValueError(f'"{username}" is reserved; choose another username')
                self._check_free(db, username, account)
                if not db.execute("UPDATE logins SET username=? WHERE account=?", (username, account)).rowcount:
                    raise ValueError("this account has no login yet; give it a password first")
            if display_name is not None:
                self._put_display_name(db, account, display_name)
            if role is not None:
                self.set_role(account, role)
            if disabled is not None:
                db.execute("INSERT INTO people (account, disabled) VALUES (?,?) ON CONFLICT(account) DO UPDATE SET"
                           " disabled=excluded.disabled", (account, time.time() if disabled else None))
                if disabled:
                    self.sign_out(account)
            if may is not None:
                own = {k: v for k, v in {**self.may_set(account), **may}.items() if v is not None}
                db.execute("INSERT INTO people (account, may) VALUES (?,?) ON CONFLICT(account) DO UPDATE SET"
                           " may=excluded.may", (account, json.dumps(own) if own else None))

    def people_may(self) -> dict[str, bool]:
        """What a person may do here unless the owner said otherwise about them: everything, until that is changed."""
        row = self.db.execute("SELECT value FROM settings WHERE key='people_may'").fetchone()
        saved = json.loads(row[0]) if row else {}
        return {k: saved.get(k, True) for k in MAY}

    def may_set(self, account: str) -> dict[str, bool | None]:
        """What was decided about this account itself; None where it follows the server."""
        row = self.db.execute("SELECT may FROM people WHERE account=?", (account,)).fetchone()
        own = json.loads(row[0]) if row and row[0] else {}
        return {k: own.get(k) for k in MAY}

    def may(self, account: str) -> dict[str, bool]:
        """What this account may do right now. Read on every use, so a change counts at once."""
        if self.role(account) != "person":
            return dict.fromkeys(MAY, True)
        own, everyone = self.may_set(account), self.people_may()
        return {k: everyone[k] if own[k] is None else own[k] for k in MAY}

    def check_may(self, what: str) -> None:
        """Refuse this store's account something it may not do."""
        if not self.may(self.account)[what]:
            raise PermissionError(f"Ask the owner of this server to let you {MAY[what][0]}")

    def touch(self, account: str, token: str, device: str | None = None, now: float | None = None) -> None:
        """This account, and the session behind `token` if it is one, was used just now."""
        now = time.time() if now is None else now
        h = _hash(token)
        self.db.execute("PRAGMA busy_timeout=250")  # a request waits for this: on a busy database, skip it instead
        try:
            with self._write_tx() as db:  # only what still exists: a request racing a deletion must not bring rows back
                db.execute("INSERT INTO people (account, last_seen) SELECT ?, ? WHERE ?='owner' OR EXISTS"
                           " (SELECT 1 FROM accounts WHERE name=?)"
                           " ON CONFLICT(account) DO UPDATE SET last_seen=excluded.last_seen", (account, now, account, account))
                db.execute("INSERT INTO session_info (token_sha256, account, device, last_seen)"
                           " SELECT token_sha256, account, ?, ? FROM sessions WHERE token_sha256=?"
                           " ON CONFLICT(token_sha256) DO UPDATE SET last_seen=excluded.last_seen,"
                           # "Tapedeck" alone is an iPhone from before its app was known by its User-Agent
                           " device=COALESCE(NULLIF(session_info.device, 'Tapedeck'), excluded.device, session_info.device)", (device, now, h))
        finally:
            self.db.execute("PRAGMA busy_timeout=30000")  # what connect() sets

    def faces(self) -> dict[str, dict]:
        """account -> {account, display_name, avatar_version}: enough to show who someone is."""
        db = self.db
        named = {r[0][8:]: _printable(json.loads(r[1]).get("display_name") or "")
                 for r in db.execute("SELECT key, value FROM settings WHERE key LIKE 'profile:%'")}
        logins = dict(db.execute("SELECT account, username FROM logins").fetchall())
        pictures = dict(db.execute("SELECT account, version FROM avatars").fetchall())
        return {n: {"account": n, "display_name": named.get(n) or logins.get(n) or n, "avatar_version": pictures.get(n)}
                for n in (OWNER, *(r[0] for r in db.execute("SELECT name FROM accounts")))}

    def totals(self, now: float | None = None) -> dict:
        """Counts over the whole server, for the dashboard."""
        now = time.time() if now is None else now
        r = self.db.execute(
            "SELECT (SELECT COUNT(*) FROM accounts) + 1, (SELECT COUNT(*) FROM people WHERE disabled IS NOT NULL),"
            " (SELECT COUNT(*) FROM playlists), (SELECT COUNT(*) FROM events WHERE event='play' AND ts>=?),"
            " (SELECT COUNT(*) FROM events WHERE event='play' AND ts>=?),"
            " (SELECT COUNT(*) FROM imports WHERE state='matching')", (now - 86400, now - 7 * 86400)).fetchone()
        return dict(zip(("users", "disabled", "playlists", "plays_day", "plays_week", "importing"), r, strict=True))

    def database_bytes(self) -> int:
        """The database file and its write-ahead log."""
        return sum(p.stat().st_size for p in (self._path, Path(f"{self._path}-wal")) if p.exists())

    def people(self, now: float | None = None) -> list[dict]:
        """Everyone with an account, the owner included, with their numbers."""
        now = time.time() if now is None else now
        db = self.db
        rows = {OWNER: None, **{r["name"]: r["created"] for r in db.execute("SELECT name, created FROM accounts")}}
        logins = {r["account"]: r for r in db.execute("SELECT account, username, created FROM logins")}
        info = {r["account"]: r for r in db.execute("SELECT account, role, disabled, last_seen FROM people")}
        faces = self.faces()

        def count(table: str) -> dict[str, int]:
            return {r[0]: r[1] for r in db.execute(f"SELECT account, COUNT(*) FROM {table} GROUP BY account")}
        sessions, playlists = count("sessions"), count("playlists")
        encrypted = {r[0] for r in db.execute("SELECT account FROM account_keys")}
        ever, week = self.listening_totals(now=now), self.listening_totals(now - 7 * 86400, now)
        out = []
        for name, created in rows.items():
            login, i = logins.get(name), info.get(name)
            nothing = (None, None) if name in encrypted else (0, 0)
            username = login["username"] if login else None
            out.append({
                **faces[name], "username": username,
                "role": OWNER if name == OWNER else i["role"] if i else "person",
                "disabled": bool(i and i["disabled"]),
                "created": created if created or not login else login["created"],
                "last_seen": i["last_seen"] if i else None,
                "sessions": sessions.get(name, 0),
                "plays": ever.get(name, nothing)[0], "minutes": ever.get(name, nothing)[1],
                "plays_week": week.get(name, nothing)[0], "minutes_week": week.get(name, nothing)[1],
                "history_encrypted": name in encrypted,
                "playlists": playlists.get(name, 0),
                "may": self.may(name), "may_set": self.may_set(name),
            })
        return out

    def reset_password(self, account: str, password: str, forget_history: bool = False) -> int:
        """A new password for an account, ending every way in there was: its sessions, a waiting QR code and an
        old-style account token. Returns how many sessions ended. An encrypted history can't be opened with it, so that
        is erased with `forget_history`, and without it nothing changes (sealed.NeedsForget)."""
        pw_hash = hash_password(_check_password(password))  # scrypt before the write lock
        with sealed.new_password(self, account, password, forget=forget_history):
            db = self.db
            if not self._exists(db, account):  # deleted meanwhile
                raise LookupError("There is no such account")
            if not db.execute("UPDATE logins SET pw=? WHERE account=?", (pw_hash, account)).rowcount:
                self._check_free(db, account, account)  # an old token-only account gets its own name as username
                db.execute("INSERT INTO logins VALUES (?,?,?,?)", (account, account, pw_hash, time.time()))
            return self.sign_out(account)

    def change_password(self, current: str, stamp: str | None, password: str, keep: str) -> int:
        """This account's own new password, by someone who just gave the `current` one (`stamp`: login_stamp from before
        it was checked). The device using the token `keep` stays signed in. Returns how many others ended."""
        pw_hash = hash_password(_check_password(password))
        with sealed.new_password(self, self.account, password, current=current):
            if self.login_stamp(self.account) != stamp:
                raise sealed.WrongPassword
            self.db.execute("UPDATE logins SET pw=? WHERE account=?", (pw_hash, self.account))
            self._drop_old_token(self.db, self.account)
            return self.sign_out(self.account, keep=keep)

    @staticmethod
    def _drop_old_token(db: sqlite3.Connection, account: str) -> None:
        """An old-style account token (`tapedeck account add`) no longer gets anyone in."""
        db.execute("UPDATE accounts SET token_sha256=? WHERE name=?", (_hash(secrets.token_urlsafe(24)), account))

    def sign_out(self, account: str, keep: str | None = None) -> int:
        """End every session of an account and its old-style token; with `keep`, all but the device using that token."""
        with self._write_tx() as db:
            if keep is None:
                self._drop_old_token(db, account)
            return self._sign_out(db, account, keep)

    @staticmethod
    def _session_id(token_sha256: str) -> str:
        """A handle for one session that says nothing about its token, not even the stored hash."""
        return _hash(f"tapedeck-session:{token_sha256}")[:16]

    @classmethod
    def session_key(cls, token: str) -> str:
        """The handle `sessions()` lists for the device using this token."""
        return cls._session_id(_hash(token))

    def sessions(self, account: str, current: str = "") -> list[dict]:
        """The devices signed in to an account, last used first. `current`: the token of the one asking."""
        mine = _hash(current)
        rows = self.db.execute("SELECT s.token_sha256, s.created, i.device, i.last_seen FROM sessions s"
                               " LEFT JOIN session_info i ON i.token_sha256=s.token_sha256 WHERE s.account=?"
                               " ORDER BY COALESCE(i.last_seen, s.created) DESC", (account,))
        return [{"id": self._session_id(r["token_sha256"]), "device": r["device"] or "Unknown device",
                 "created": r["created"], "last_seen": r["last_seen"], "current": r["token_sha256"] == mine} for r in rows]

    def end_session_id(self, account: str, sid: str) -> str | None:
        """Sign out the device `sessions()` lists as `sid`. Its name, or None when there is no such session."""
        with self._write_tx() as db:
            for h, device in db.execute("SELECT s.token_sha256, i.device FROM sessions s LEFT JOIN session_info i"
                                        " ON i.token_sha256=s.token_sha256 WHERE s.account=?", (account,)).fetchall():
                if self._session_id(h) == sid:
                    db.execute("DELETE FROM session_info WHERE token_sha256=?", (h,))
                    db.execute("DELETE FROM sessions WHERE token_sha256=?", (h,))
                    return device or "Unknown device"
        return None

    # ---- the activity log ----------------------------------------------------------------------
    ACTIVITY_KEPT = 2000

    def note(self, what: str, account: str | None = None, actor: str | None = None, detail: str | None = None) -> None:
        """Write one line in the activity log. Never pass anything a person typed as a password or a wrong username."""
        with self._write_tx() as db:
            cur = db.execute("INSERT INTO activity (ts, what, account, actor, detail) VALUES (?,?,?,?,?)",
                             (time.time(), what, account, actor, detail))
            db.execute("DELETE FROM activity WHERE id<=?", (cur.lastrowid - self.ACTIVITY_KEPT,))

    def notes_before(self, ts: float, rowid: int, n: int) -> list[sqlite3.Row]:
        """Log lines older than (ts, id), newest first."""
        return self.db.execute("SELECT id, ts, what, account, actor, detail FROM activity WHERE ts<? OR (ts=? AND id<?)"
                               " ORDER BY ts DESC, id DESC LIMIT ?", (ts, ts, rowid, n)).fetchall()

    def plays_before(self, ts: float, rowid: int, n: int) -> list[dict]:
        """Everyone's plays older than (ts, id), newest first: {id, ts, account, track}."""
        rows = self.db.execute(
            "SELECT rowid AS id, ts, account, video_id, title, artist, artists_json, album, album_id, artist_id, cover,"
            " duration FROM events WHERE event='play' AND ts<=? AND (ts<? OR rowid<?) ORDER BY ts DESC, rowid DESC"
            " LIMIT ?", (ts, ts, rowid, n))
        return [{"id": r["id"], "ts": r["ts"], "account": r["account"], "track": _event_track(r)} for r in rows]

    def all_imports(self, n: int) -> list[dict]:
        """Libraries brought over from another service, by anyone, newest first."""
        return [dict(r) for r in self.db.execute(
            "SELECT i.id, i.account, i.service, i.state, i.error, i.created, i.updated, COUNT(t.seq) AS total,"
            " COALESCE(SUM(t.state!='pending'), 0) AS done FROM (SELECT * FROM imports ORDER BY id DESC LIMIT ?) i"
            " LEFT JOIN import_items t ON t.import_id=i.id GROUP BY i.id ORDER BY i.id DESC", (n,))]

    def delete_account(self, name: str) -> bool:
        """Remove a person and everything personal. Files they downloaded stay in the shared library, and those
        download jobs say "name (deleted)", which no account can be called, so nobody inherits them."""
        if name == OWNER:
            return False
        with sealed.for_good(self, name), self._write_tx() as db:
            if not db.execute("DELETE FROM accounts WHERE name=?", (name,)).rowcount:
                return False
            db.execute("DELETE FROM import_items WHERE import_id IN (SELECT id FROM imports WHERE account=?)", (name,))
            for table in self._account_tables(db):
                db.execute(f'DELETE FROM "{table}" WHERE account=?', (name,))
            db.execute(f"DELETE FROM settings WHERE {self._SETTING_OF}", (name,))
            if self._has_jobs(db):
                db.execute("UPDATE jobs SET actor=? WHERE actor=?", (f"{name} (deleted)", name))
            db.execute("UPDATE activity SET actor=? WHERE actor=?", (f"{name} (deleted)", name))
        return True

    @staticmethod
    def _sign_out(db: sqlite3.Connection, account: str, keep: str | None = None) -> int:
        """End an account's sessions (but the one using token `keep`), and any QR code waiting to make one. How many
        sessions ended."""
        spare = _hash(keep) if keep else ""
        n = db.execute("DELETE FROM sessions WHERE account=? AND token_sha256!=?", (account, spare)).rowcount
        db.execute("DELETE FROM session_info WHERE account=? AND token_sha256!=?", (account, spare))
        db.execute("DELETE FROM pair_codes WHERE account=?", (account,))
        return n

    # ---- username + password sign-in (like Sonarr/Radarr) -----------------------------------
    def set_login(self, account: str, username: str, password: str, current: str | None = None,
                  forget_history: bool = False) -> None:
        """Give an account (the owner or a person) a username and password, replacing any old one.
        Changing a password signs out that account's devices. For an encrypted history: `current` (the password so far)
        keeps it, `forget_history` erases it, and without either nothing changes (sealed.NeedsForget)."""
        if account != OWNER and not self.db.execute("SELECT 1 FROM accounts WHERE name=?", (account,)).fetchone():
            raise LookupError(f"no account {account!r}")
        username = clean_username(username)
        # Compute scrypt BEFORE acquiring the SQLite write lock so concurrent writers are never stalled.
        pw_hash = hash_password(_check_password(password))
        with sealed.new_password(self, account, password, current, forget_history):
            db = self.db
            if account != OWNER and not db.execute("SELECT 1 FROM accounts WHERE name=?", (account,)).fetchone():
                raise LookupError(f"no account {account!r}")
            self._check_free(db, username, account)
            db.execute("DELETE FROM logins WHERE account=?", (account,))
            try:
                db.execute("INSERT INTO logins VALUES (?,?,?,?)", (username, account, pw_hash, time.time()))
            except sqlite3.IntegrityError as e:
                raise UsernameTaken(f"username {username!r} is taken") from e
            self._sign_out(db, account)

    @staticmethod
    def _check_free(db: sqlite3.Connection, username: str, account: str | None) -> None:
        taken = db.execute("SELECT account FROM logins WHERE username=?", (username,)).fetchone()
        if taken and taken[0] != account:
            raise UsernameTaken(f"username {username!r} is taken")

    def has_username(self, username: str) -> bool:
        return self.db.execute("SELECT 1 FROM logins WHERE username=?",
                               ((username or "").strip().lower(),)).fetchone() is not None

    def account_for_username(self, username: str) -> str | None:
        row = self.db.execute("SELECT account FROM logins WHERE username=?", ((username or "").strip().lower(),)).fetchone()
        return row[0] if row else None

    def login_for(self, account: str) -> str | None:
        row = self.db.execute("SELECT username FROM logins WHERE account=?", (account,)).fetchone()
        return row[0] if row else None

    def check_login(self, username: str, password: str) -> str | None:
        """The account behind a username and password, or None. Same cost whether or not the user exists."""
        row = self.db.execute("SELECT account, pw FROM logins WHERE username=?",
                              ((username or "").strip().lower(),)).fetchone()
        good = verify_password(password or "", row[1] if row else _dummy_hash())
        return row[0] if row and good else None

    def new_session(self, account: str, key: sealed.Key | None = None) -> str:
        """A new device's token. Raises AccountDisabled for an account that is turned off or gone. For an encrypted
        account the device gets `key` too, wrapped by its token; without the right one there is no session."""
        token = secrets.token_urlsafe(32)
        with self._write_tx() as db:
            if self._is_off(db, account) or not self._exists(db, account):
                raise AccountDisabled
            db.execute("INSERT INTO sessions VALUES (?,?,?)", (_hash(token), account, time.time()))
            sealed.pass_on(db, account, key, "session", token)
        return token

    def login_stamp(self, account: str | None) -> str | None:
        """Changes whenever this account's password does, or the account goes. Compare it, never send it anywhere."""
        row = self.db.execute("SELECT pw FROM logins WHERE account=?", (account,)).fetchone()
        return _hash(row[0]) if row else None

    def has_session(self, token: str) -> bool:
        """This token came from signing in, and not from the server's settings or `tapedeck account add`."""
        return self.db.execute("SELECT 1 FROM sessions WHERE token_sha256=?", (_hash(token),)).fetchone() is not None

    def end_session(self, token: str) -> bool:
        with self._write_tx() as db:
            db.execute("DELETE FROM session_info WHERE token_sha256=?", (_hash(token),))
            return db.execute("DELETE FROM sessions WHERE token_sha256=?", (_hash(token),)).rowcount > 0

    # ---- QR pairing: a signed-in device lets a phone sign in to the same account -------------
    def new_pair_code(self, account: str, code: str, expires: float, now: float | None = None,
                      key: sealed.Key | None = None) -> None:
        """Keep only the code's hash. One live code per account: a new one replaces the last, and expired codes go.
        `now` is the clock expiry is judged by (the server passes its own, so tests that move it move this too)."""
        now = time.time() if now is None else now
        with sealed.code_gone(self), self._write_tx() as db:
            db.execute("DELETE FROM pair_codes WHERE account=? OR expires<=?", (account, now))
            db.execute("INSERT INTO pair_codes VALUES (?,?,?)", (_hash(code), account, expires))
            sealed.pass_on(db, account, key, "pair", code)

    def claim_pair_code(self, code: str, now: float) -> str | None:
        """The account behind a live code, used up on the spot; None for a wrong, used or expired code.
        The DELETE decides: of two claims racing for one code, only the one that removed the row wins."""
        h = _hash(code)
        with self._write_tx() as db:
            row = db.execute("SELECT account, expires FROM pair_codes WHERE code_sha256=?", (h,)).fetchone()
            if not row:
                return None
            cur = db.execute("DELETE FROM pair_codes WHERE code_sha256=?", (h,))
        return row[0] if cur.rowcount == 1 and now < row[1] else None

    def drop_expired_codes(self, now: float) -> None:
        """Codes nobody used in time, with the keys to encrypted histories they carried."""
        with sealed.code_gone(self), self._write_tx() as db:
            db.execute("DELETE FROM pair_codes WHERE expires<=?", (now,))

    def claim_session(self, code: str, now: float) -> tuple[str, str] | None:
        """(account, token) for a live pairing code. One transaction, so a password reset or a deletion comes either
        before it (and took the code) or after it (and takes the session)."""
        with sealed.code_gone(self), self._write_tx() as db:
            row = db.execute("SELECT account FROM pair_codes WHERE code_sha256=?", (_hash(code),)).fetchone()
            key_ = sealed.take(db, row[0], "pair", code) if row else None
            account = self.claim_pair_code(code, now)
            return (account, self.new_session(account, key_)) if account else None

    # ---- streamed songs inside Navidrome playlists -------------------------------------------
    # A Navidrome playlist stays the source of truth; its streamed (not downloaded) songs live here with the position
    # (slot) they were added at in the mixed list. Owner choice 2026-11-04: "Navidrome + streamed entries".
    def playlist_items(self, playlist_id: str) -> list[dict]:
        rows = self.db.execute("SELECT id, slot, track, added FROM playlist_items WHERE account=? AND playlist_id=?"
                               " ORDER BY slot, id", (self.account, playlist_id))
        return [{"id": r["id"], "slot": r["slot"], "added": r["added"], "track": json.loads(r["track"])} for r in rows]

    def has_playlist_song(self, playlist_id: str, video_id: str) -> bool:
        return self.db.execute("SELECT 1 FROM playlist_items WHERE account=? AND playlist_id=? AND video_id=?",
                               (self.account, playlist_id, video_id)).fetchone() is not None

    def add_playlist_item(self, playlist_id: str, track: dict, slot: float) -> int:
        slot_f = _check_slot(slot)
        now = time.time()
        with self._write_tx() as db:
            if playlist_id.startswith("td-") and not db.execute(
                "SELECT 1 FROM playlists WHERE account=? AND id=?", (self.account, playlist_id)
            ).fetchone():
                raise LookupError("no such playlist")
            # The + menu ticks playlists that hold the song, but a quick second click (or a lost lookup) must not
            # add it twice: the one already there is the answer.
            held = db.execute("SELECT id FROM playlist_items WHERE account=? AND playlist_id=? AND video_id=?",
                              (self.account, playlist_id, track["video_id"])).fetchone()
            if held:
                return held[0]
            if slot_f >= PLAYLIST_END:  # an import numbers on from the last song, so it can be past that slot already
                top = db.execute("SELECT COALESCE(MAX(slot), 0) FROM playlist_items WHERE account=? AND playlist_id=?",
                                 (self.account, playlist_id)).fetchone()[0]
                slot_f = max(slot_f, top)  # not past it: the id decides between equal slots, and 0.6.0 adds at PLAYLIST_END
            cur = db.execute(
                "INSERT INTO playlist_items (account, playlist_id, slot, video_id, track, added)"
                " VALUES (?,?,?,?,?,?)",
                (self.account, playlist_id, slot_f, track["video_id"], json.dumps(track), now),
            )
            db.execute("UPDATE playlists SET updated=? WHERE account=? AND id=?", (now, self.account, playlist_id))
            return cur.lastrowid

    def remove_playlist_item(self, playlist_id: str, item_id: int) -> bool:
        with self._write_tx() as db:
            cur = db.execute(
                "DELETE FROM playlist_items WHERE account=? AND playlist_id=? AND id=?",
                (self.account, playlist_id, item_id),
            )
            if cur.rowcount > 0:
                db.execute(
                    "UPDATE playlists SET updated=? WHERE account=? AND id=?",
                    (time.time(), self.account, playlist_id),
                )
            return cur.rowcount > 0

    def move_playlist_item(self, playlist_id: str, item_id: int, slot: float) -> bool:
        slot_f = _check_slot(slot)
        with self._write_tx() as db:
            cur = db.execute(
                "UPDATE playlist_items SET slot=? WHERE account=? AND playlist_id=? AND id=?",
                (slot_f, self.account, playlist_id, item_id),
            )
            if cur.rowcount > 0:
                db.execute(
                    "UPDATE playlists SET updated=? WHERE account=? AND id=?",
                    (time.time(), self.account, playlist_id),
                )
            return cur.rowcount > 0

    def drop_playlist(self, playlist_id: str) -> int:
        cur = self.db.execute("DELETE FROM playlist_items WHERE account=? AND playlist_id=?", (self.account, playlist_id))
        self.db.commit()
        return cur.rowcount

    # ---- Tapedeck's own playlists ------------------------------------------------------------
    # Owner decision 2026-12-07: a pasted YouTube Music / Spotify / Apple Music link becomes a real playlist here, so it
    # works without Navidrome. Songs live in playlist_items; "td-" ids never collide with Navidrome ids.
    def create_playlist(self, name: str, source: str | None = None, source_url: str | None = None,
                        state: str = "ready") -> str:
        pid = "td-" + secrets.token_hex(6)
        now = time.time()
        self.db.execute("INSERT INTO playlists (id, account, name, source, source_url, state, created, updated)"
                        " VALUES (?,?,?,?,?,?,?,?)", (pid, self.account, name, source, source_url, state, now, now))
        self.db.commit()
        return pid

    def restart_import(self, source_url: str) -> tuple[str, str] | None:
        """(id, name) of the playlist whose import of this link stopped, "importing" again, for an app that didn't say it is
        a Retry. Under a new id: the apps up to 0.6.0 take the answer for a new playlist and delete the stopped one, which
        would take the songs added to it since, its name and its sharing along. None unless exactly one stopped."""
        pid = "td-" + secrets.token_hex(6)
        with self._write_tx() as db:
            stopped = db.execute("SELECT id, name FROM playlists WHERE account=? AND source_url=? AND state='failed'",
                                 (self.account, source_url)).fetchall()
            if len(stopped) != 1:
                return None
            old, name = stopped[0]
            db.execute("UPDATE playlists SET id=?, state='importing', missed=NULL, updated=? WHERE id=?", (pid, time.time(), old))
            db.execute("UPDATE playlist_items SET playlist_id=? WHERE account=? AND playlist_id=?", (pid, self.account, old))
        return pid, name

    def playlists(self, has: str | None = None) -> list[dict]:
        """has: a video id; each row then says whether that song is in it (the "Add to playlist" menu ticks those)."""
        rows = self.db.execute(
            "SELECT p.id, p.name, p.source, p.state, p.created, p.updated,"
            " (SELECT COUNT(*) FROM playlist_items i WHERE i.account=p.account AND i.playlist_id=p.id) AS count,"
            " EXISTS(SELECT 1 FROM playlist_items i WHERE i.account=p.account AND i.playlist_id=p.id AND i.video_id=?)"
            " AS has FROM playlists p WHERE p.account=? ORDER BY p.updated DESC", (has or "", self.account))
        out = [dict(r) for r in rows]
        for r in out:
            if has:
                r["has"] = bool(r["has"])
            else:
                del r["has"]
        return out

    def playlist_meta(self, pid: str) -> dict | None:
        r = self.db.execute("SELECT id, name, source, source_url, state, missed, created, updated FROM playlists"
                            " WHERE account=? AND id=?", (self.account, pid)).fetchone()
        if not r:
            return None
        return {**dict(r), "missed": json.loads(r["missed"]) if r["missed"] else []}

    def rename_playlist(self, pid: str, name: str) -> bool:
        cur = self.db.execute("UPDATE playlists SET name=?, updated=? WHERE account=? AND id=?",
                              (name, time.time(), self.account, pid))
        self.db.commit()
        return cur.rowcount > 0

    def set_playlist_state(self, pid: str, state: str, missed: list[str] | None = None) -> None:
        self.db.execute("UPDATE playlists SET state=?, missed=?, updated=? WHERE account=? AND id=?",
                        (state, json.dumps(missed) if missed else None, time.time(), self.account, pid))
        self.db.commit()

    def delete_playlist(self, pid: str) -> bool:
        with self._write_tx() as db:  # the playlist and its songs go together, or not at all
            cur = db.execute("DELETE FROM playlists WHERE account=? AND id=?", (self.account, pid))
            if cur.rowcount:
                db.execute("DELETE FROM playlist_items WHERE account=? AND playlist_id=?", (self.account, pid))
        return cur.rowcount > 0

    def fail_importing_playlists(self) -> int:
        """At server start, for every account: an import left running by the previous process will never finish.
        Mark it failed so the app shows Retry instead of a spinner forever. A library import is the exception: its work
        list is stored and resume_imports() carries on with it, so its playlists stay "importing"."""
        cur = self.db.execute(
            "UPDATE playlists SET state='failed', updated=? WHERE state='importing' AND id NOT IN (SELECT i.target"
            " FROM import_items i JOIN imports m ON m.id=i.import_id WHERE m.state='matching' AND i.what='song')",
            (time.time(),))
        self.db.commit()
        return cur.rowcount

    def add_playlist_items(self, pid: str, tracks: list[dict]) -> int:
        """Append songs in order after the last one already there. Raises LookupError when this account has no
        playlist `pid` (deleted while an import was still filling it)."""
        with self._write_tx() as db:
            if not db.execute("SELECT 1 FROM playlists WHERE account=? AND id=?", (self.account, pid)).fetchone():
                raise LookupError("no such playlist")
            top = db.execute("SELECT COALESCE(MAX(slot), 0) FROM playlist_items WHERE account=? AND playlist_id=?",
                             (self.account, pid)).fetchone()[0]
            now = time.time()
            db.executemany(
                "INSERT INTO playlist_items (account, playlist_id, slot, video_id, track, added) VALUES (?,?,?,?,?,?)",
                [(self.account, pid, top + n, t["video_id"], json.dumps(t), now) for n, t in enumerate(tracks, 1)])
            db.execute("UPDATE playlists SET updated=? WHERE account=? AND id=?", (now, self.account, pid))
        return len(tracks)

    # ---- bringing a whole library over from another service (exports.py, bulk.py) -------------
    # One import is a list of songs, likes and artists to match, kept here so a server restart resumes where it
    # stopped. Each matched song is written in the same transaction that marks it done, so nothing lands twice.
    def start_import(self, service: str, playlists: list[tuple[str, str, list[dict]]], likes: list[dict],
                     artists: list[dict], plays: list | None = None, *, replace_history: bool = False) -> int:
        """playlists: (source key, name, songs). A playlist imported before from the same service and key is reused,
        so importing the same export again only adds what is new. `plays` (exports.Play) go to outside_plays in the
        same transaction."""
        now = time.time()
        with self._write_tx() as db:  # the running-import check and the insert can't interleave with another
            if db.execute("SELECT 1 FROM imports WHERE account=? AND state='matching'", (self.account,)).fetchone():
                raise ImportRunning("An import is already running. Wait for it to finish, then try again.")
            cur = db.execute("INSERT INTO imports (account, service, state, created, updated) VALUES (?,?,?,?,?)",
                             (self.account, service, "matching", now, now))
            iid = cur.lastrowid
            if plays:
                added = (
                    self.replace_outside_plays(service, plays)
                    if replace_history
                    else self.add_outside_plays(service, plays)
                )
                db.execute("UPDATE imports SET history_plays=?, history_added=? WHERE id=?", (len(plays), added, iid))
            # Only the latest import's work list is kept (its summary is what the page shows); older finished ones
            # go, so importing again and again doesn't grow the database without end.
            db.execute("DELETE FROM import_items WHERE import_id IN (SELECT id FROM imports WHERE account=? AND"
                       " id<? AND state!='matching')", (self.account, iid))
            rows, seq = [], 0
            for key_, name, songs in playlists:
                url = f"export:{service}:{key_}"
                found = db.execute("SELECT id FROM playlists WHERE account=? AND source_url=?",
                                   (self.account, url)).fetchone()
                if found:
                    pid = found[0]
                    db.execute("UPDATE playlists SET state='importing', updated=? WHERE id=?", (now, pid))
                else:
                    pid = "td-" + secrets.token_hex(6)
                    db.execute("INSERT INTO playlists (id, account, name, source, source_url, state, created, updated)"
                               " VALUES (?,?,?,?,?,?,?,?)", (pid, self.account, name, service, url, "importing", now, now))
                top = db.execute("SELECT COALESCE(MAX(slot), 0) FROM playlist_items WHERE account=? AND playlist_id=?",
                                 (self.account, pid)).fetchone()[0]
                for t in songs:
                    seq += 1
                    # Its place is set here, not when it is matched: a slow lookup settles after the songs behind it.
                    rows.append((iid, seq, "song", pid, json.dumps({**t, "slot": top + seq})))
            for what, items in (("like", likes), ("artist", artists)):
                for t in items:
                    seq += 1
                    want = json.dumps(t)
                    if what == "like" and (key_ := self._writing_key()):
                        want = sealed.seal_text(key_, want)
                    rows.append((iid, seq, what, None, want))
            db.executemany("INSERT INTO import_items (import_id, seq, what, target, want) VALUES (?,?,?,?,?)", rows)
        return iid

    # ---- listening done elsewhere (a Spotify export): its own table, never mixed into events -------------
    def add_outside_plays(self, source: str, plays: list) -> int:
        """Store plays (exports.Play); one already stored for the same minute, song and artist is skipped, so the
        same export again adds nothing. Returns how many were new."""
        with self._write_tx() as db:
            if key_ := self._writing_key():
                known = {tuple(r) for r in self.heard.execute("SELECT source, ts, title, artist FROM outside_plays")}
                new = {(source, float(p.ts), p.title, p.artist): p for p in reversed(plays)}
                rows = [(*k, p.album, p.ms, p.spotify_id) for k, p in new.items() if k not in known]
                sealed.put_plays(db, key_, rows)
                return len(rows)
            before = db.total_changes
            db.executemany(
                "INSERT OR IGNORE INTO outside_plays (account, source, ts, title, artist, album, ms, spotify_id)"
                " VALUES (?,?,?,?,?,?,?,?)",
                [(self.account, source, p.ts, p.title, p.artist, p.album, p.ms, p.spotify_id) for p in plays])
            return db.total_changes - before

    def clear_outside_plays(self, source: str | None = None) -> int:
        """Remove imported outside plays (optionally restricted to one source like 'youtube' or 'spotify').
        Works for both plain and encrypted accounts without touching Tapedeck's own listening events."""
        try:
            with self._write_tx() as db:
                if (key_ := self._writing_key()) is None:
                    if source is None:
                        return db.execute("DELETE FROM outside_plays WHERE account=?", (self.account,)).rowcount
                    return db.execute(
                        "DELETE FROM outside_plays WHERE account=? AND source=?",
                        (self.account, source),
                    ).rowcount
                existing = [
                    tuple(r)
                    for r in self.heard.execute(
                        "SELECT source, ts, title, artist, album, ms, spotify_id FROM outside_plays WHERE account=?",
                        (self.account,),
                    )
                ]
                kept = [] if source is None else [r for r in existing if r[0] != source]
                removed = len(existing) - len(kept)
                if removed:
                    db.execute("DELETE FROM sealed_plays WHERE account=?", (self.account,))
                    if kept:
                        sealed.put_plays(db, key_, kept)
                return removed
        finally:
            sealed.close(self)

    def replace_outside_plays(self, source: str, plays: list) -> int:
        """Replace all imported plays for `source` atomically with `plays`."""
        with self._write_tx():
            self.clear_outside_plays(source)
            return self.add_outside_plays(source, plays)

    def outside_stats(self, source: str) -> dict:
        """How many plays this account has from `source`, and the times of the first and last."""
        r = self.heard.execute("SELECT COUNT(*), MIN(ts), MAX(ts) FROM outside_plays WHERE account=? AND source=?",
                            (self.account, source)).fetchone()
        return {"plays": r[0], "first": r[1], "last": r[2]}

    def outside_taste_artists(
        self,
        now: float | None = None,
        sources: tuple[str, ...] | None = None,
        limit: int = 200,
    ) -> list[dict]:
        """Artist taste weights from imported outside history with a 2-year half-life decay (PLAY_HALF_LIFE_MS)."""
        ref = time.time() if now is None else now
        if sources:
            marks = ",".join("?" * len(sources))
            rows = self.heard.execute(
                f"SELECT artist, ts FROM outside_plays WHERE account=? AND ms >= 30000 AND source IN ({marks})",
                (self.account, *sources),
            )
        else:
            rows = self.heard.execute(
                "SELECT artist, ts FROM outside_plays WHERE account=? AND ms >= 30000",
                (self.account,),
            )
        tallies: dict[str, dict] = {}
        for r in rows:
            name = (r["artist"] or "").strip()
            ak = artist_key(name)
            if not name or not ak:
                continue
            entry = tallies.get(ak)
            if entry is None:
                entry = {
                    "name": name,
                    "plays": 0,
                    "score": 0.0,
                    "first_played_at": r["ts"],
                    "last_played_at": r["ts"],
                }
                tallies[ak] = entry
            entry["plays"] += 1
            entry["score"] += exports.decay_weight(r["ts"], ref)
            entry["first_played_at"] = min(entry["first_played_at"], r["ts"])
            entry["last_played_at"] = max(entry["last_played_at"], r["ts"])
        ranked = sorted(
            ({**e, "score": round(e["score"], 3)} for e in tallies.values()),
            key=lambda a: (-a["score"], -a["plays"], a["name"].casefold()),
        )
        return ranked[:limit]

    def top_outside_tracks(self, limit: int = 12, now: float | None = None) -> list[dict]:
        """Top distinct-artist songs from imported listening history (Spotify & YouTube Takeout),
        ranked with a 2-year half-life decay for Day-1 Genius seeding."""
        ref = time.time() if now is None else now
        rows = self.heard.execute(
            "SELECT title, artist, album, spotify_id, ts FROM outside_plays WHERE account=? AND ms >= 30000",
            (self.account,),
        )
        agg: dict[tuple[str, str], dict] = {}
        for r in rows:
            artist = (r["artist"] or "").strip()
            title = (r["title"] or "").strip()
            ak = norm(artist)
            tk = norm(title)
            if not title or not ak or not tk:
                continue
            k = (tk, ak)
            entry = agg.get(k)
            if entry is None:
                entry = {
                    "title": title,
                    "artists": [artist],
                    "album": r["album"],
                    "spotify_id": r["spotify_id"],
                    "plays": 0,
                    "weight": 0.0,
                    "latest": r["ts"],
                    "_ak": ak,
                }
                agg[k] = entry
            entry["plays"] += 1
            entry["weight"] += exports.decay_weight(r["ts"], ref)
            entry["latest"] = max(entry["latest"], r["ts"])
            if not entry["album"] and r["album"]:
                entry["album"] = r["album"]
            if not entry["spotify_id"] and r["spotify_id"]:
                entry["spotify_id"] = r["spotify_id"]
        ranked = sorted(agg.values(), key=lambda e: (-e["weight"], -e["plays"], -e["latest"]))
        out: list[dict] = []
        seen_artists: set[str] = set()
        for e in ranked:
            if e["_ak"] in seen_artists:
                continue
            seen_artists.add(e["_ak"])
            out.append({
                "title": e["title"],
                "artists": e["artists"],
                "album": e["album"],
                "spotify_id": e["spotify_id"],
                "plays": e["plays"],
                "weight": round(e["weight"], 3),
            })
            if len(out) >= limit:
                break
        return out

    def outside_artists(self) -> list[dict]:
        """Everyone in the imported listening history, as tracks a privacy filter can judge: one for each album."""
        return [{"artists": [r["artist"]], "album": r["album"]} for r in self.heard.execute(
            "SELECT DISTINCT artist, album FROM outside_plays WHERE account=?", (self.account,))]

    OUTSIDE_CACHE_MAX = 2000

    @staticmethod
    def _outside_cache_key(key: str) -> str:
        return hashlib.sha256(key.encode("utf-8")).hexdigest()

    def get_outside_cache(self, key: str, max_age: float = 7 * 86400) -> dict | None:
        hashed = self._outside_cache_key(key)
        row = self.db.execute("SELECT value, ts FROM outside_cache WHERE key=?", (hashed,)).fetchone()
        if not row:
            return None
        if time.time() - row["ts"] >= max_age:
            return None
        try:
            data = json.loads(row["value"])
        except json.JSONDecodeError:
            return None
        return data if isinstance(data, dict) else None

    def set_outside_cache(self, key: str, value: dict) -> None:
        now = time.time()
        hashed = self._outside_cache_key(key)
        with self._write_tx() as db:
            db.execute("INSERT OR REPLACE INTO outside_cache (key, value, ts) VALUES (?, ?, ?)",
                       (hashed, json.dumps(value), now))
            count = db.execute("SELECT COUNT(*) FROM outside_cache").fetchone()[0]
            if count > self.OUTSIDE_CACHE_MAX:
                db.execute(
                    "DELETE FROM outside_cache WHERE key IN ("
                    " SELECT key FROM outside_cache ORDER BY ts ASC LIMIT ?)",
                    (count - self.OUTSIDE_CACHE_MAX,),
                )

    def prune_outside_cache(self, max_age: float = 7 * 86400) -> int:
        cutoff = time.time() - max_age
        with self._write_tx() as db:
            cur = db.execute("DELETE FROM outside_cache WHERE ts < ?", (cutoff,))
            return cur.rowcount

    def clear_outside_cache(self) -> int:
        with self._write_tx() as db:
            cur = db.execute("DELETE FROM outside_cache")
            return cur.rowcount

    def importing(self) -> int | None:
        row = self.db.execute("SELECT id FROM imports WHERE account=? AND state='matching' ORDER BY id DESC LIMIT 1",
                              (self.account,)).fetchone()
        return row[0] if row else None

    @staticmethod
    def unfinished_imports(path: Path | None = None) -> list[tuple[int, str]]:
        """(import id, account) of every import a stopped server left half done."""
        db = connect(path, pooled=False)
        try:
            if not db.execute("SELECT 1 FROM sqlite_master WHERE name='imports'").fetchone():
                return []
            return [(r[0], r[1]) for r in db.execute("SELECT id, account FROM imports WHERE state='matching' ORDER BY id")]
        finally:
            db.close()

    def pending_items(self, iid: int, n: int) -> list[dict]:
        rows = self.db.execute("SELECT seq, what, target, want FROM import_items WHERE import_id=? AND state='pending'"
                               " ORDER BY seq LIMIT ?", (iid, n))
        return [{"seq": r["seq"], "what": r["what"], "target": r["target"], "want": self._want(r["want"])} for r in rows]

    def _want(self, text: str) -> dict:
        """What an import item asks for. A liked song of an encrypted account is sealed; without the key it says nothing."""
        if text.startswith(sealed.SEALED):
            key_ = self._key_now()[1]
            text = sealed.open_text(key_, text) if key_ else "{}"
        return json.loads(text)

    def settle_items(self, iid: int, done: list[tuple[dict, dict | None]]) -> None:
        """Write each matched item where it belongs and mark it settled, all in one transaction. Nothing is added
        twice: a song already in that playlist, a song you already have an opinion on, an artist already followed."""
        now = time.time()
        with self._write_tx() as db:
            heard, liked_now = self.heard, set()  # an opened history does not show what this transaction adds
            imp = db.execute("SELECT created FROM imports WHERE id=? AND account=?", (iid, self.account)).fetchone()
            if not imp:
                return  # the account was deleted while its import ran: bring nothing back
            for item, hit in done:
                added = 0
                if hit and item["what"] == "song":
                    pid = item["target"]
                    # a playlist deleted while its import runs gets no more songs (they'd be rows nothing shows)
                    if db.execute("SELECT 1 FROM playlists WHERE account=? AND id=?", (self.account, pid)).fetchone() \
                            and not db.execute("SELECT 1 FROM playlist_items WHERE account=? AND playlist_id=? AND"
                                               " video_id=?", (self.account, pid, hit["video_id"])).fetchone():
                        slot = item["want"].get("slot")
                        if slot is None:  # an import started by 0.6.0 or older goes on: it stored no places
                            slot = 1 + db.execute("SELECT COALESCE(MAX(slot), 0) FROM playlist_items WHERE account=? AND"
                                                  " playlist_id=?", (self.account, pid)).fetchone()[0]
                        db.execute("INSERT INTO playlist_items (account, playlist_id, slot, video_id, track, added)"
                                   " VALUES (?,?,?,?,?,?)",
                                   (self.account, pid, slot, hit["video_id"], json.dumps(hit), now))
                        added = 1
                elif hit and item["what"] == "like":
                    if hit["video_id"] not in liked_now and not heard.execute(
                            "SELECT 1 FROM events WHERE account=? AND video_id=? AND event IN"
                            " ('like','unlike','dislike')", (self.account, hit["video_id"])).fetchone():
                        liked_now.add(hit["video_id"])
                        arts = [str(a).strip() for a in (hit.get("artists") or []) if isinstance(a, str) and a.strip()]
                        self._put_event(db, {
                            # its place in the export, not when it was matched: a slow lookup settles later
                            "ts": imp["created"] + item["seq"] / 1e6,
                            "video_id": hit["video_id"], "title": hit.get("title"), "artist": ", ".join(arts),
                            "album": hit.get("album"), "album_id": hit.get("album_id"), "artist_id": hit.get("artist_id"),
                            "cover": hit.get("cover"), "event": "like", "duration": hit.get("duration"), "imported": 1,
                            "artists_json": json.dumps(arts) if arts else None, "via": None, "taste_excluded": 0})
                        added = 1
                elif hit and item["what"] == "artist":
                    cur = db.execute("INSERT OR IGNORE INTO followed (account, key, name, artist_id, source, added)"
                                     " VALUES (?,?,?,?,?,?)", (self.account, artist_key(hit["name"]), hit["name"],
                                                               hit.get("artist_id"), "import", now))
                    added = cur.rowcount
                state = "hit" if hit else "unchecked" if item.get("unchecked") else "miss"
                db.execute("UPDATE import_items SET state=?, added=? WHERE import_id=? AND seq=?",
                           (state, added, iid, item["seq"]))
            db.execute("UPDATE imports SET updated=? WHERE id=?", (now, iid))

    def finish_import(self, iid: int, state: str = "done", error: str | None = None) -> None:
        """Close the import and its playlists: each lists the songs it couldn't match."""
        now = time.time()
        with self._write_tx() as db:
            imp = db.execute("SELECT service FROM imports WHERE id=? AND account=?", (iid, self.account)).fetchone()
            for (pid,) in db.execute(
                "SELECT DISTINCT target FROM import_items WHERE import_id=? AND what='song'", (iid,)
            ).fetchall():
                # +seq: sorted here. By seq alone SQLite takes the primary key, and reads the whole import for every playlist.
                missed = [_label(json.loads(r[0]), r[1]) for r in db.execute(
                    "SELECT want, state FROM import_items WHERE import_id=? AND target=? AND state IN ('miss','unchecked')"
                    " ORDER BY +seq", (iid, pid))]
                unsettled = db.execute("SELECT 1 FROM import_items WHERE import_id=? AND target=? AND"
                                       " state='pending'", (iid, pid)).fetchone()
                db.execute("UPDATE playlists SET state=?, missed=?, updated=? WHERE account=? AND id=?",
                           ("failed" if unsettled else "ready", json.dumps(missed) if missed else None, now, self.account, pid))
            if imp:
                empty_state = "failed" if state == "failed" else "ready"
                db.execute(
                    "UPDATE playlists SET state=?, updated=? WHERE account=? AND state='importing'"
                    " AND source_url LIKE ? AND id NOT IN"
                    " (SELECT target FROM import_items WHERE import_id=? AND what='song' AND target IS NOT NULL)",
                    (empty_state, now, self.account, f"export:{imp['service']}:%", iid),
                )
            db.execute("UPDATE imports SET state=?, error=?, updated=? WHERE id=?", (state, error, now, iid))

    def import_summary(self, iid: int | None = None, misses: int = 2000) -> dict | None:
        """The latest import (or this one): where it is, counts per kind, and the songs and artists it missed."""
        q = "SELECT * FROM imports WHERE account=?" + (" AND id=?" if iid else "") + " ORDER BY id DESC LIMIT 1"
        row = self.db.execute(q, (self.account, iid) if iid else (self.account,)).fetchone()
        if not row:
            return None
        counts = {w: {"total": 0, "done": 0, "matched": 0, "added": 0} for w in ("song", "like", "artist")}
        for r in self.db.execute("SELECT what, state, COUNT(*) AS n, SUM(added) AS a FROM import_items WHERE import_id=?"
                                 " GROUP BY what, state", (row["id"],)):
            c = counts[r["what"]]
            c["total"] += r["n"]
            if r["state"] != "pending":
                c["done"] += r["n"]
            if r["state"] == "hit":
                c["matched"] += r["n"]
                c["added"] += r["a"] or 0
        missed = [_label(self._want(r[0]), r[1]) for r in self.db.execute(
            "SELECT want, state FROM import_items WHERE import_id=? AND state IN ('miss','unchecked') ORDER BY seq LIMIT ?",
            (row["id"], misses))]
        playlists = self.db.execute("SELECT COUNT(DISTINCT target) FROM import_items WHERE import_id=? AND what='song'",
                                    (row["id"],)).fetchone()[0]
        total = sum(c["total"] for c in counts.values())
        done = sum(c["done"] for c in counts.values())
        return {"id": row["id"], "service": row["service"], "state": row["state"], "error": row["error"],
                "created": row["created"], "updated": row["updated"], "total": total, "done": done,
                "playlists": playlists, "songs": counts["song"], "likes": counts["like"], "artists": counts["artist"],
                "history": {"plays": row["history_plays"], "added": row["history_added"]},
                "missed": missed, "missed_count": sum(c["done"] - c["matched"] for c in counts.values())}

    def followed_artists(self) -> list[dict]:
        return [dict(r) for r in self.db.execute("SELECT name, artist_id FROM followed WHERE account=? ORDER BY added, name",
                                                 (self.account,))]

    # ---- listening events -------------------------------------------------------------------
    def add_event(
        self,
        track: dict,
        event: str,
        ts: float | None = None,
        via: str | None = None,
        *,
        taste_excluded: bool = False,
    ) -> None:
        if event not in EVENTS:
            raise ValueError(f"event must be one of {', '.join(EVENTS)}")
        if not track.get("video_id"):
            raise ValueError("event needs a video_id")
        raw_arts = track.get("artists")
        if isinstance(raw_arts, list):
            clean_arts = [str(a).strip() for a in raw_arts if isinstance(a, str) and a.strip()]
            artist = ", ".join(clean_arts)
            artists_json = json.dumps(clean_arts) if clean_arts else None
        else:
            artist = str(raw_arts) if raw_arts else ""
            artists_json = None
        duration = track.get("duration")
        ok = isinstance(duration, (int, float)) and not isinstance(duration, bool) and 0 < duration < 86400
        duration = float(duration) if ok else None  # a JSON true is not a length
        with self._write_tx() as db:
            self._put_event(db, {
                "ts": ts or time.time(), "video_id": track["video_id"], "title": track.get("title"),
                "artist": artist or track.get("artist"), "album": track.get("album"), "album_id": track.get("album_id"),
                "artist_id": track.get("artist_id"), "cover": track.get("cover"), "event": event, "duration": duration,
                "imported": 0, "artists_json": artists_json, "via": via,
                "taste_excluded": 1 if taste_excluded else 0})

    def _put_event(self, db: sqlite3.Connection, e: dict) -> None:
        if odd := [k for k, v in e.items() if not sealed.fits(v)]:
            raise ValueError(f"{', '.join(odd)} must be text")
        if key_ := self._writing_key():
            sealed.put_event(db, key_, e)
        else:
            db.execute(f"INSERT INTO events (account, {', '.join(e)}) VALUES ({','.join('?' * (len(e) + 1))})",
                       (self.account, *e.values()))

    def history(self, n: int) -> list[dict]:
        rows = [{**dict(r), "title": r["title"] or UNTITLED} for r in self.heard.execute(
            "SELECT rowid AS id, ts, video_id, title, artist, artists_json, album, album_id, artist_id, cover, event FROM events"
            " WHERE account=? AND NOT imported ORDER BY ts DESC, rowid DESC LIMIT ?", (self.account, n))]
        for r in rows:  # one from before the list was kept has only the text: not split, a name can have a comma
            names = _row_artists({"artists_json": r.pop("artists_json"), "artist": None})
            r["artists"] = names or ([r["artist"]] if r["artist"] else [])
        return rows

    LISTENING = ("play", "finish", "skip")  # likes and dislikes are opinions, not history: clearing keeps them

    def delete_history(self, entry_id: int | None = None) -> int:
        """Remove one entry (any kind, by id) or, with no id, all of this account's listening history, the plays
        an imported Spotify history brought included (they count in Recap, so clearing must take them too)."""
        if entry_id is not None:
            cur = self.db.execute("DELETE FROM events WHERE account=? AND rowid=?", (self.account, entry_id))
            self.db.commit()
            sealed.close(self)
            return cur.rowcount
        try:
            with self._write_tx() as db:
                self._note_cleared(db)
                return self._delete_events(db, f"event IN ({','.join('?' * len(self.LISTENING))})", self.LISTENING,
                                           damaged=True) + self._delete_outside(db)
        finally:
            sealed.close(self)

    def _note_cleared(self, db: sqlite3.Connection) -> None:
        db.execute("INSERT OR REPLACE INTO settings VALUES (?, ?)", (f"cleared:{self.account}", json.dumps(time.time())))

    def cleared_at(self) -> float:
        """When this account last cleared its listening history: a listen from before, still waiting in an app, stays gone."""
        row = self.db.execute("SELECT value FROM settings WHERE key=?", (f"cleared:{self.account}",)).fetchone()
        return json.loads(row[0]) if row else 0.0

    def _delete_events(self, db: sqlite3.Connection, which: str, args=(), damaged: bool = False) -> int:
        """Delete this account's events that match. On disk an encrypted one says nothing, so those are found in the
        opened history; `damaged` takes the ones that can't be read too."""
        if self._writing_key() is None:
            return db.execute(f"DELETE FROM events WHERE account=? AND {which}", (self.account, *args)).rowcount
        ids = [r[0] for r in self.heard.execute(f"SELECT rowid FROM events WHERE account=? AND {which}", (self.account, *args))]
        ids += sealed.damaged(self) if damaged else []
        db.executemany("DELETE FROM events WHERE rowid=?", [(i,) for i in ids])
        return len(ids)

    def _delete_outside(self, db: sqlite3.Connection) -> int:
        if self._writing_key() is None:
            return db.execute("DELETE FROM outside_plays WHERE account=?", (self.account,)).rowcount
        n = self.heard.execute("SELECT COUNT(*) FROM outside_plays").fetchone()[0]
        db.execute("DELETE FROM sealed_plays WHERE account=?", (self.account,))
        return n

    def reset_taste(self) -> int:
        """Remove listening history, outside plays, dislikes and onboarding picks for this account.
        Likes, playlists and downloaded library files are untouched; songs whose latest opinion was
        dislike never resurrect as liked."""
        wipe_events = (*self.LISTENING, "dislike")
        with self._write_tx() as db:
            self._note_cleared(db)
            # Find songs whose latest opinion is 'dislike' so removing dislike doesn't resurrect an earlier 'like'.
            disliked_now = [v for v, (ev, _) in self._latest(("like", "unlike", "dislike")).items() if ev == "dislike"]
            removed = 0
            for i in range(0, len(disliked_now), 500):
                chunk = disliked_now[i:i + 500]
                marks = ",".join("?" * len(chunk))
                removed += self._delete_events(db, f"event IN ('like','unlike') AND video_id IN ({marks})", chunk)
            removed += self._delete_events(db, f"event IN ({','.join('?' * len(wipe_events))})", wipe_events)
            removed += self._delete_outside(db)
            picks = db.execute("DELETE FROM picks WHERE account=?", (self.account,))
        sealed.close(self)
        return removed + picks.rowcount

    def export_account(self, *, include_private_rules: bool = False) -> dict:
        """All user-owned listening data for this account as plain dicts (never credentials or tokens)."""
        db = self.db
        started_tx = not db.in_transaction
        if started_tx:
            db.execute("BEGIN")
        try:
            heard = self.heard
            events = [
                {
                    "ts": r["ts"],
                    "video_id": r["video_id"],
                    "title": r["title"],
                    "artists": _row_artists(r),
                    "album": r["album"],
                    "album_id": r["album_id"],
                    "artist_id": r["artist_id"],
                    "cover": r["cover"],
                    "duration": r["duration"],
                    "event": r["event"],
                    "imported": bool(r["imported"]),
                }
                for r in heard.execute(
                    "SELECT ts, video_id, title, artist, artists_json, album, album_id, artist_id, cover, duration,"
                    " event, imported FROM events WHERE account=? ORDER BY ts ASC, rowid ASC",
                    (self.account,),
                )
            ]
            outside_plays = [
                dict(r)
                for r in heard.execute(
                    "SELECT source, ts, title, artist, album, ms, spotify_id FROM outside_plays"
                    " WHERE account=? ORDER BY ts ASC",
                    (self.account,),
                )
            ]
            playlists = []
            for pl in self.playlists():
                playlists.append({**pl, "items": self.playlist_items(pl["id"])})
            return {
                "version": 1,
                "exported_at": datetime.datetime.now(datetime.UTC).isoformat(timespec="seconds"),
                "account": self.account,
                "display_name": self.display_name(),
                "events": events,
                "outside_plays": outside_plays,
                "playlists": playlists,
                "followed_artists": self.followed_artists(),
                "picks": self.picks(),
                "private_rules": self.plain_rules() if include_private_rules else [],
            }
        finally:
            if started_tx and db.in_transaction:
                db.rollback()

    def recently_played(self, n: int = 50) -> set[str]:
        if n <= 0:
            return set()
        return {r[0] for r in self.heard.execute(
            "SELECT video_id FROM events WHERE account=? AND event IN ('play','finish')"
            " GROUP BY video_id ORDER BY MAX(ts) DESC LIMIT ?",
            (self.account, n))}

    def recently_played_since(self, since: float) -> set[str]:
        """Video IDs played or finished at or after `since` (used for Flows' 30-day cooldown)."""
        return {
            r[0]
            for r in self.heard.execute(
                "SELECT DISTINCT video_id FROM events WHERE account=? AND event IN ('play','finish') AND ts>=?",
                (self.account, since),
            )
            if r[0]
        }

    def count_events(self, events: tuple[str, ...] | None = None) -> int:
        if events is None:
            return self.db.execute("SELECT COUNT(*) FROM events WHERE account=?", (self.account,)).fetchone()[0]
        marks = ",".join("?" * len(events))
        return self.heard.execute(f"SELECT COUNT(*) FROM events WHERE account=? AND event IN ({marks})",
                               (self.account, *events)).fetchone()[0]

    def _latest(self, events: tuple[str, ...]) -> dict[str, tuple[str, float]]:
        """video_id -> (latest event among `events`, its time), newest first. The latest opinion wins."""
        best: dict[str, tuple[float, int, str]] = {}
        marks = ",".join("?" * len(events))
        # Omit SQL ORDER BY so SQLite always uses events_account_event (no full account scan or temp B-tree).
        for r in self.heard.execute(
            f"SELECT video_id, event, ts, rowid FROM events WHERE account=? AND event IN ({marks})",
            (self.account, *events),
        ):
            vid = r["video_id"]
            pos = (r["ts"], r["rowid"])
            prev = best.get(vid)
            if prev is None or pos > (prev[0], prev[1]):
                best[vid] = (r["ts"], r["rowid"], r["event"])
        # By row too: likes imported together by 0.6.0 or older share one time.
        return {vid: (ev, ts) for vid, (ts, _, ev) in sorted(best.items(), key=lambda x: x[1][:2], reverse=True)}

    def liked(self) -> set[str]:
        return {v for v, (e, _) in self._latest(OPINIONS).items() if e == "like"}

    def liked_tracks(self) -> list[dict]:
        """Liked songs, the last liked first."""
        return [t for _, t in self._judged("like")]

    def disliked_tracks(self) -> list[tuple[float, dict]]:
        """(when, song) for each disliked song, the last disliked first."""
        return self._judged("dislike")

    def undislike(self, video_id: str) -> bool:
        """Take a dislike back, leaving no opinion: every like and dislike of the song goes, so an earlier like doesn't
        come back and the song counts as one never judged. False when it is not disliked."""
        with self._write_tx() as db:
            if video_id not in self.disliked():
                return False
            self._delete_events(db, f"video_id=? AND event IN ({','.join('?' * len(OPINIONS))})", (video_id, *OPINIONS))
        sealed.close(self)
        return True

    def _judged(self, opinion: str) -> list[tuple[float, dict]]:
        """(when, song) for the songs whose latest opinion is this one, newest first, with merged non-null metadata
        across their events, without full decayed track_scores()."""
        latest = self._latest(OPINIONS)
        when = {v: ts for v, (ev, ts) in latest.items() if ev == opinion}
        ids = list(when)
        merged: dict[str, dict] = {}
        db = self.heard
        for i in range(0, len(ids), 500):
            chunk = ids[i:i + 500]
            # +ts: sorted here. By ts alone SQLite takes the index by time, and reads the whole history for every chunk.
            rows = db.execute(
                "SELECT video_id, title, artist, artists_json, album, album_id, artist_id, cover, duration"
                f" FROM events WHERE account=? AND video_id IN ({','.join('?' * len(chunk))})"
                " ORDER BY +ts, rowid",
                (self.account, *chunk),
            )
            for r in rows:
                vid = r["video_id"]
                merged[vid] = _merge_event_track(merged.get(vid), r)
        return [(when[v], {**merged[v], "title": merged[v]["title"] or UNTITLED}) for v in ids if v in merged]

    def history_summary(self, keep: set[str] | None = None) -> dict:
        """Per song: last play time and local play hours; per artist, and per kind of pick over
        the last VIA_DAYS: play/finish/skip counts (for genius.py)."""
        last: dict[str, float] = {}
        hours: dict[str, collections.Counter] = {}
        artists: dict[str, collections.Counter] = {}
        if keep is not None and not keep:
            return {"last": last, "hours": hours, "artists": artists, "via": {}}
        via: dict[str, collections.Counter] = {}
        since = time.time() - VIA_DAYS * 86400
        tz = self.clock()
        for r in self.heard.execute(
            "SELECT video_id, artist, artists_json, artist_id, event, ts, via, taste_excluded FROM events"
            " WHERE account=? AND event IN ('play','finish','skip')",
            (self.account,),
        ):
            if r["taste_excluded"]:
                continue
            v = r["video_id"]
            if keep is not None and v not in keep:
                continue
            ev = r["event"]
            if ev in ("play", "finish"):
                last[v] = max(last.get(v, 0.0), r["ts"])
                hours.setdefault(v, collections.Counter())[hour_at(r["ts"], tz)] += 1
            arts = _row_artists(r)
            lead = norm(arts[0]) if arts else ""
            for k in {r["artist_id"], lead} - {None, ""}:
                artists.setdefault(k, collections.Counter())[ev] += 1
            for k in (r["via"] or "").split(",") if r["ts"] >= since else ():
                if k:
                    via.setdefault(k, collections.Counter())[ev] += 1
        return {"last": last, "hours": hours, "artists": artists, "via": via}

    # Spotify/SoundCloud song -> its YouTube Music audio track. Shared by every account (it's catalog, not history).
    # A miss is cached too (track NULL), so a song YouTube Music doesn't have isn't searched for on every autoplay.
    XMATCH_TTL = 7 * 86400

    def xmatch_get(self, k: str, now: float | None = None) -> tuple[bool, dict | None]:
        """(known, track). known=False: never looked up, or the answer is older than a week."""
        if self.encrypted and (own := sealed.matches.get(self._path, k)) and (now or time.time()) - own[1] <= self.XMATCH_TTL:
            return True, json.loads(own[0]) if own[0] else None
        row = self.db.execute("SELECT track, ts FROM xmatch WHERE key=?", (k,)).fetchone()
        if not row or (now or time.time()) - row["ts"] > self.XMATCH_TTL:
            return False, None
        return True, json.loads(row["track"]) if row["track"] else None

    def xmatch_put(self, k: str, track: dict | None, now: float | None = None) -> None:
        row = (k, json.dumps(track) if track else None, now or time.time())
        if not self.encrypted:
            with self._write_tx() as db:
                if not self.encrypted:  # asked again: it can be turned on while this waits to write
                    db.execute("INSERT OR REPLACE INTO xmatch (key, track, ts) VALUES (?, ?, ?)", row)
                    return
        sealed.matches.put(self._path, *row)  # which songs are looked up follows from what this person plays: never on disk

    def prune_xmatch(self, now: float | None = None) -> int:
        """Delete expired xmatch cache rows older than XMATCH_TTL."""
        cutoff = (now if now is not None else time.time()) - self.XMATCH_TTL
        with self._write_tx() as db:
            cur = db.execute("DELETE FROM xmatch WHERE ts < ?", (cutoff,))
            return cur.rowcount

    def titles(self, ids) -> list[dict]:
        """Title, artists and album last recorded for these songs (any event), to recognise other uploads of them."""
        ids = [v for v in ids if v]
        out = []
        for i in range(0, len(ids), 500):
            chunk = ids[i:i + 500]
            rows = self.heard.execute(
                "SELECT video_id, title, artist, artists_json, album FROM ("
                " SELECT video_id, title, artist, artists_json, album,"
                " ROW_NUMBER() OVER (PARTITION BY video_id ORDER BY ts DESC, rowid DESC) AS rn"
                f" FROM events WHERE account=? AND video_id IN ({','.join('?' * len(chunk))}) AND title IS NOT NULL"
                ") WHERE rn = 1",
                (self.account, *chunk),
            )
            out += [
                {"video_id": r["video_id"], "title": r["title"], "artists": _row_artists(r), "album": r["album"]}
                for r in rows
            ]
        return out

    def disliked(self) -> set[str]:
        return {v for v, (e, _) in self._latest(OPINIONS).items() if e == "dislike"}

    def blocked_matcher(self) -> Callable[[dict], bool]:
        """Predicate matching tracks/artists/albums/playlists whose artist or genre is on this account's taste_blocklist."""
        rows = self.db.execute(
            "SELECT kind, key FROM taste_blocklist WHERE account=?",
            (self.account,),
        ).fetchall()
        if not rows:
            return lambda t: False
        blocked_artists = {r["key"] for r in rows if r["kind"] == "artist"}
        blocked_genres = {r["key"] for r in rows if r["kind"] == "genre"}

        def is_blocked(t: dict) -> bool:
            if not isinstance(t, dict):
                return False
            if blocked_artists:
                aid = t.get("artist_id")
                if isinstance(aid, str) and aid in blocked_artists:
                    return True
                names = split_artists(t.get("artists")) + split_artists(t.get("artist"))
                if t.get("kind") == "artist" and t.get("title"):
                    names.append(str(t["title"]))
                if any(artist_key(n) in blocked_artists for n in names if n):
                    return True
            if blocked_genres:
                tags: list[str] = []
                for field in ("genres", "tags"):
                    val = t.get(field)
                    if isinstance(val, (list, tuple, set)):
                        tags.extend(str(x) for x in val if x)
                if isinstance(t.get("genre"), str) and t["genre"]:
                    tags.append(t["genre"])
                if any(genre_key(g) in blocked_genres for g in tags):
                    return True
            return False

        return is_blocked

    def unwanted(self) -> Callable[[dict], bool]:
        """unwanted()(song): whether this person asked not to be recommended it (disliked songs plus
        artist/genre entries on taste_blocklist). Another upload of a disliked song counts too, by title
        and lead artist; when the uploads were judged differently, the last word is about them all."""
        is_blocked = self.blocked_matcher()
        latest = self._latest(OPINIONS)
        ids = {v for v, (e, _) in latest.items() if e == "dislike"}
        if not ids:
            return is_blocked
        since = min(latest[v][1] for v in ids)
        leads = {norm(t["artists"][0]) for t in self.titles(ids) if t["artists"]}

        @functools.cache
        def theirs(artist: str | None, artists_json: str | None) -> bool:
            names = _row_artists({"artist": artist, "artists_json": artists_json})
            return not names or norm(names[0]) in leads
        # Every feed asks this, and thousands of songs can be liked: only those by the same artists are looked at closely.
        judged = ids | {r["video_id"] for r in self.heard.execute(
            "SELECT video_id, artist, artists_json FROM events WHERE account=? AND event='like' AND ts>=?", (self.account, since))
            if latest.get(r["video_id"], ("",))[0] == "like"  # one liked since `latest` was read counts the next time
            and theirs(r["artist"], r["artists_json"])}
        songs: dict[str, tuple[float, str]] = {}
        named: dict[str, str] = {}  # video_id -> the song it is an upload of
        for t in self.titles(judged):
            event, ts = latest[t["video_id"]]
            k = song_key(t)
            title, artist = k.split("|")[:2]
            if title and artist:
                named[t["video_id"]] = k
                songs[k] = max(songs.get(k, (0.0, "")), (ts, event))
        keys = {k for k, (_, e) in songs.items() if e == "dislike"}
        ids = {v for v in ids if named.get(v) is None or named[v] in keys}

        def is_unwanted(t: dict) -> bool:
            if is_blocked(t):
                return True
            if t.get("kind", "song") not in ("song", None):  # a card for an album, artist or playlist
                return False
            return t.get("video_id") in ids or song_key(t) in keys
        return is_unwanted

    def recent_skips(self, days: float = 30, now: float | None = None) -> set[str]:
        """Songs whose most recent verdict is a skip within `days`: finishing or liking it later clears that."""
        since = (now or time.time()) - days * 86400
        return {v for v, (e, ts) in self._latest(("skip", "finish", "like")).items() if e == "skip" and ts >= since}

    def track_scores(
        self,
        owned: set[str] = frozenset(),
        now: float | None = None,
        *,
        for_taste: bool = True,
    ) -> dict[str, dict]:
        """video_id -> {score, track}. Finishes count, starts count a little, skips count against, all decaying
        with a 14-day half-life; a like adds 2 and a download you kept adds 1.5 (both without decay).
        When `for_taste` is True (the default), plays excluded from taste profile are omitted."""
        now = now or time.time()
        excluded_vids = self.excluded_taste_video_ids() if for_taste else set()
        out: dict[str, dict] = {}
        verdict: dict[str, str] = {}
        for r in self.heard.execute("SELECT * FROM events WHERE account=? ORDER BY ts, rowid", (self.account,)):
            vid = r["video_id"]
            if for_taste and (vid in excluded_vids or r["taste_excluded"]):
                continue
            ev = r["event"]
            if ev in ("like", "unlike", "dislike"):
                verdict[vid] = ev
            w = WEIGHT.get(ev)
            entry = out.setdefault(vid, {"score": 0.0, "track": {}})
            entry["track"] = _merge_event_track(entry["track"], r)
            if w is not None:
                age_days = max(0.0, (now - r["ts"]) / 86400)
                entry["score"] += w * math.pow(0.5, age_days / HALF_LIFE_DAYS)
        for vid, ev in verdict.items():
            if ev == "like":
                out.setdefault(vid, {"score": 0.0, "track": {"video_id": vid}})["score"] += 2.0
        for vid in owned:
            if vid in out:
                out[vid]["score"] += 1.5
        for vid, ev in verdict.items():
            if ev == "dislike":
                out.pop(vid, None)
        return out

    def top_artists(self, owned: set[str] = frozenset(), n: int = 10, exclude=None) -> list[dict]:
        """exclude(track) drops a song before it counts, so a private song can't surface its artist."""
        blocked = self.blocked_matcher() if exclude is None else (lambda t: False)
        totals: dict[str, dict] = {}
        for e in self.track_scores(owned).values():
            if exclude and exclude(e["track"]):
                continue
            if blocked(e["track"]):
                continue
            if e["score"] <= 0:
                continue
            for name in e["track"].get("artists") or []:
                a = totals.setdefault(artist_key(name), {"name": name, "artist_id": None, "score": 0.0})
                a["score"] += e["score"]
                if name == (e["track"].get("artists") or [None])[0]:
                    a["artist_id"] = a["artist_id"] or e["track"].get("artist_id")
        for a in self.followed_artists():  # artists you followed elsewhere count a little, like one liked song
            card = {"kind": "artist", "title": a["name"], "artists": [a["name"]], "artist_id": a["artist_id"]}
            if (exclude and exclude(card)) or blocked(card):
                continue
            t = totals.setdefault(artist_key(a["name"]), {"name": a["name"], "artist_id": None, "score": 0.0})
            t["score"] += FOLLOW_SCORE
            t["artist_id"] = t["artist_id"] or a["artist_id"]
        for a in self.outside_taste_artists(limit=max(n * 4, 40)):
            card = {"kind": "artist", "title": a["name"], "artists": [a["name"]], "artist_id": None}
            if (exclude and exclude(card)) or blocked(card):
                continue
            if a["score"] <= 0:
                continue
            t = totals.setdefault(artist_key(a["name"]), {"name": a["name"], "artist_id": None, "score": 0.0})
            t["score"] += round(math.log1p(a["score"]), 4)
        return sorted(totals.values(), key=lambda a: -a["score"])[:n]

    # ---- onboarding taste picks -------------------------------------------------------------
    # Owner decision 2026-12-07: the artists a person picks while onboarding seed Genius until their own history is
    # enough (genius.build tops its seeds up from these).
    def set_picks(self, artists: list[dict]) -> int:
        """Replace this account's picks, in the order given."""
        now = time.time()
        with self._write_tx() as db:
            db.execute("DELETE FROM picks WHERE account=?", (self.account,))
            db.executemany(
                "INSERT OR IGNORE INTO picks (account, artist_id, name, cover, ts) VALUES (?,?,?,?,?)",
                [(self.account, a["artist_id"], a["name"], a.get("cover"), now + n / 1000)
                 for n, a in enumerate(artists)],
            )
            return db.execute("SELECT COUNT(*) FROM picks WHERE account=?", (self.account,)).fetchone()[0]

    def picks(self) -> list[dict]:
        return [dict(r) for r in self.db.execute("SELECT artist_id, name, cover FROM picks WHERE account=? ORDER BY ts",
                                                 (self.account,))]

    # ---- Profile page ------------------------------------------------------------------------
    UNKNOWN_LENGTH = 600.0    # a play whose song length isn't known counts at most 10 minutes
    LONGEST_PLAY = 1800.0     # and no play counts more than 30, whatever the gaps say
    FINISH_AT = 0.9           # the apps send "finish" at 90% of a song, which then plays on
    STREAK_DAYS_MAX = 400     # a streak is counted over at most this many days (bounded read)
    RECENT_DAYS = 90          # "Recently played" looks this far back

    def listening_totals(self, since: float = 0.0, now: float | None = None,
                         account: str | None = None) -> dict[str, tuple[int, int]]:
        """account -> (plays, minutes) between `since` and `now`, for everyone or one account: `account` must be this
        store's own. An encrypted account is missing from everyone's.

        Minutes are estimated from the event stream: a play lasts until the next play or skip, and one with a finish the
        whole song unless they came sooner; at most the song's length (10 minutes when unknown) and at most 30 minutes.
        recap.build counts the same way."""
        now = time.time() if now is None else now
        rows = (self.heard if account else self.db).execute(
            "SELECT account, COUNT(*), SUM(MAX(0, MIN(CASE stop WHEN 'finish' THEN MIN((until - ts) / ?, later - ts) ELSE until - ts END,"
            " COALESCE(NULLIF(duration, 0), ?), ?))) FROM ("
            " SELECT account, event, ts, duration, LEAD(event) OVER w AS stop, LEAD(ts, 1, ?) OVER w AS until, LEAD(ts, 2, ?) OVER w AS later"
            " FROM events WHERE ts>=? AND ts<=? AND event IN ('play','finish','skip')" + (" AND account=?" if account else "")
            + " WINDOW w AS (PARTITION BY account ORDER BY ts, rowid)) WHERE event='play' GROUP BY account",
            (self.FINISH_AT, self.UNKNOWN_LENGTH, self.LONGEST_PLAY, now, now, since, now, *([account] if account else [])))
        return {r[0]: (r[1], round(r[2] / 60)) for r in rows}

    def profile_stats(self, now: float | None = None) -> dict:
        """This week's minutes and plays, and the run of days with at least one play: the listener's days, or the server's
        while no client has said what their clock is."""
        now = now or time.time()
        tz = self.clock()
        zone = "localtime" if tz is None else f"{-tz} minutes"
        plays, minutes = self.listening_totals(now - 7 * 86400, now, self.account).get(self.account, (0, 0))
        days = {
            datetime.date.fromisoformat(r[0]).toordinal()
            for r in self.heard.execute(
                "SELECT DISTINCT date(ts, 'unixepoch', ?) FROM events"
                " WHERE account=? AND ts<=? AND ts>=? AND event IN ('play','finish')",
                (zone, self.account, now, now - self.STREAK_DAYS_MAX * 86400),
            )
            if r[0]
        }
        today = self.db.execute("SELECT date(?, 'unixepoch', ?)", (now, zone)).fetchone()[0]
        day = datetime.date.fromisoformat(today).toordinal()
        if day not in days:  # nothing yet today: yesterday's run still counts until the day ends
            day -= 1
        streak = 0
        while day in days:
            streak += 1
            day -= 1
        return {"minutes_week": minutes, "streak_days": streak, "plays_week": plays}

    def _plays_since(self, since: float):
        return self.heard.execute(
            "SELECT ts, video_id, title, artist, artists_json, album, album_id, artist_id, cover, duration FROM events"
            " WHERE account=? AND event='play' AND ts>=? ORDER BY ts, rowid",
            (self.account, since),
        )

    def top_artists_since(self, since: float, n: int = 5) -> list[dict]:
        """Lead artists by plays since `since`; a tie goes to the one played last."""
        out: dict[str, dict] = {}
        for r in self._plays_since(since):
            artists = _row_artists(r)
            # One name with a comma is one artist when the catalog knows it ("Earth, Wind & Fire" has an id); without an
            # id it can be several joined into one text (a song from an outside jam), and the first leads.
            whole = len(artists) > 1 or r["artist_id"]
            name = next(iter(artists), "") if whole else (r["artist"] or "").split(",")[0].strip()
            if not name:
                continue
            a = out.setdefault(artist_key(name), {"name": name, "artist_id": None, "cover": None, "plays": 0, "last": 0.0})
            a["plays"] += 1
            a["last"] = r["ts"]
            a["artist_id"] = r["artist_id"] or a["artist_id"]
            a["cover"] = r["cover"] or a["cover"]
        top = sorted(out.values(), key=lambda a: (-a["plays"], -a["last"]))[:n]
        return [{k: v for k, v in a.items() if k != "last"} for a in top]

    def top_songs_since(self, since: float, n: int = 5) -> list[dict]:
        """Songs by plays since `since`; a tie goes to the one played last. A song nobody knows the title of is left out."""
        out: dict[str, dict] = {}
        for r in self._plays_since(since):
            vid = r["video_id"]
            entry = out.get(vid)
            if entry is None:
                entry = {**_merge_event_track(None, r), "plays": 0, "last": 0.0}
                out[vid] = entry
            else:
                _merge_event_track(entry, r)
            entry["last"] = r["ts"]
            entry["plays"] += 1
        top = sorted((s for s in out.values() if s["title"]), key=lambda s: (-s["plays"], -s["last"]))[:n]
        return [{k: v for k, v in s.items() if k != "last"} for s in top]

    def recent_songs(self, n: int = 5) -> list[dict]:
        """The last `n` different songs played, newest first, with when. A play whose details couldn't be fetched has no
        title: it is left out, the apps need one."""
        rows = self.heard.execute(
            "SELECT ts, video_id, title, artist, artists_json, album, album_id, artist_id, cover, duration FROM ("
            " SELECT ts, rowid AS rid, video_id, title, artist, artists_json, album, album_id, artist_id, cover, duration,"
            " ROW_NUMBER() OVER (PARTITION BY video_id ORDER BY ts DESC, rowid DESC) AS rn"
            " FROM events WHERE account=? AND event='play' AND ts>=? AND title<>''"
            ") WHERE rn = 1 ORDER BY ts DESC, rid DESC LIMIT ?",
            (self.account, time.time() - self.RECENT_DAYS * 86400, n),
        )
        return [{**_event_track(r), "ts": r["ts"]} for r in rows]

    def recent_albums(self, n: int = 12) -> list[dict]:
        """Album cards for the albums you last played at least two different songs from, newest first."""
        rows = self.heard.execute(  # the bare columns are those of the MAX(ts) row (sqlite.org/lang_select.html#bareagg)
            "SELECT MAX(ts) AS last, album_id, album, artist, artists_json, artist_id, cover FROM events"
            " WHERE account=? AND event='play' AND ts>=? AND album_id LIKE 'MPRE%' AND album IS NOT NULL"
            " GROUP BY album_id HAVING COUNT(DISTINCT video_id) >= 2 ORDER BY last DESC LIMIT ?",
            (self.account, time.time() - self.RECENT_DAYS * 86400, n),
        )
        return [{"kind": "album", "title": r["album"], "album": r["album"], "album_id": r["album_id"],
                 "artists": _row_artists(r)[:1], "artist_id": r["artist_id"], "cover": r["cover"]} for r in rows]

    def playlist_covers_many(self, playlist_ids: list[str], limit: int = 4) -> dict[str, list[str]]:
        """Up to `limit` distinct cover URLs per playlist, in slot order, in one SQLite query."""
        pids = list(dict.fromkeys(playlist_ids))
        out: dict[str, list[str]] = {pid: [] for pid in pids}
        if not pids or limit <= 0:
            return out
        db = self.db
        for i in range(0, len(pids), 500):
            chunk = pids[i:i + 500]
            marks = ",".join("?" * len(chunk))
            rows = db.execute(
                "SELECT playlist_id, json_extract(track, '$.cover') AS cover FROM ("
                " SELECT playlist_id, track,"
                " ROW_NUMBER() OVER (PARTITION BY playlist_id ORDER BY slot, id) AS rn"
                f" FROM playlist_items WHERE account=? AND playlist_id IN ({marks})"
                ") WHERE rn <= 50 ORDER BY playlist_id, rn",
                (self.account, *chunk),
            )
            for r in rows:
                covers = out[r["playlist_id"]]
                if len(covers) >= limit:
                    continue
                c = r["cover"]
                if isinstance(c, str) and c and c not in covers:
                    covers.append(c)
        return out

    def playlist_covers(self, pid: str, n: int = 4) -> list[str]:
        """The first `n` different covers in a playlist, in order (the Profile page's mosaic)."""
        return self.playlist_covers_many([pid], limit=n)[pid]

    def session_count(self) -> int:
        """Devices signed in with this account's username and password."""
        return self.db.execute("SELECT COUNT(*) FROM sessions WHERE account=?", (self.account,)).fetchone()[0]

    # ---- the listener's clock ----------------------------------------------------------------
    # A server in a container runs in UTC, so its own clock says nothing about the listener's evening. Clients send
    # JavaScript's getTimezoneOffset() (minutes behind UTC) with the feed and the recap; the last one is kept.
    def clock(self) -> int | None:
        """The listener's minutes behind UTC, or None when no client has said."""
        row = self.db.execute("SELECT value FROM settings WHERE key=?", (f"clock:{self.account}",)).fetchone()
        return int(json.loads(row[0])) if row else None

    def set_clock(self, tz_offset_min: int) -> bool:
        """True when this is news."""
        if self.clock() == tz_offset_min:
            return False
        self.db.execute("INSERT OR REPLACE INTO settings VALUES (?, ?)", (f"clock:{self.account}", json.dumps(tz_offset_min)))
        self.db.commit()
        return True

    def display_name(self) -> str | None:
        row = self.db.execute("SELECT value FROM settings WHERE key=?", (f"profile:{self.account}",)).fetchone()
        return json.loads(row[0]).get("display_name") if row else None

    def shown_name(self) -> str:
        """What to call this person: their display name, or else their username, or else the account."""
        return self.display_name() or self.login_for(self.account) or self.account

    def set_display_name(self, name: str) -> None:
        with self._write_tx() as db:
            self._put_display_name(db, self.account, name)

    @staticmethod
    def _put_display_name(db: sqlite3.Connection, account: str, name: str) -> None:
        db.execute("INSERT OR REPLACE INTO settings VALUES (?, ?)",
                   (f"profile:{account}", json.dumps({"display_name": name})))

    # ---- profile picture ---------------------------------------------------------------------
    def set_avatar(self, jpeg: bytes | None, version: str = "") -> None:
        """Keep this account's picture (already cleaned by avatar.clean), or with None remove it."""
        with self._write_tx() as db:
            if not self._exists(db, self.account):  # deleted while the picture was being cleaned
                raise LookupError("this account is gone")
            db.execute("DELETE FROM avatars WHERE account=?", (self.account,))
            if jpeg is not None:
                db.execute("INSERT INTO avatars (account, image, version) VALUES (?,?,?)", (self.account, jpeg, version))

    def avatar(self) -> tuple[bytes, str] | None:
        """(JPEG, version), or None."""
        row = self.db.execute("SELECT image, version FROM avatars WHERE account=?", (self.account,)).fetchone()
        return (row[0], row[1]) if row else None

    def avatar_version(self) -> str | None:
        row = self.db.execute("SELECT version FROM avatars WHERE account=?", (self.account,)).fetchone()
        return row[0] if row else None

    # ---- Backrooms link (one per account, shared by every device on it) ------------------------
    def backrooms(self) -> dict | None:
        row = self.db.execute("SELECT value FROM settings WHERE key=?", (f"backrooms:{self.account}",)).fetchone()
        return json.loads(row[0]) if row else None

    def set_backrooms(self, link: dict | None) -> None:
        if link is None:
            self.db.execute("DELETE FROM settings WHERE key=?", (f"backrooms:{self.account}",))
        else:
            self.db.execute("INSERT OR REPLACE INTO settings VALUES (?, ?)", (f"backrooms:{self.account}", json.dumps(link)))
        self.db.commit()

    def drop_backrooms_except(self, keep: str) -> int:
        """Remove every account's Backrooms link but `keep`'s. How many went."""
        with self._write_tx() as db:
            cur = db.execute("DELETE FROM settings WHERE key LIKE 'backrooms:%' AND key != ?", (f"backrooms:{keep}",))
            return cur.rowcount

    # ---- Audiobookshelf (audiobookshelf.py) ----------------------------------------------------
    def audiobookshelf_url(self) -> str | None:
        """The Audiobookshelf this server uses, one for everyone. Set with put_setting."""
        row = self.db.execute("SELECT value FROM settings WHERE key='audiobookshelf_url'").fetchone()
        return json.loads(row[0]) if row else None

    def audiobookshelf(self) -> dict | None:
        """This account's sign-in there: {url, username, refresh}. refresh is None once it stopped working."""
        row = self.db.execute("SELECT value FROM settings WHERE key=?", (f"audiobookshelf:{self.account}",)).fetchone()
        return json.loads(row[0]) if row else None

    def set_audiobookshelf(self, link: dict | None) -> None:
        key = f"audiobookshelf:{self.account}"
        with self._write_tx() as db:
            if link is None:
                db.execute("DELETE FROM settings WHERE key=?", (key,))
                return
            if not self._exists(db, self.account):  # deleted while Audiobookshelf checked the password
                raise LookupError("this account is gone")
            db.execute("INSERT OR REPLACE INTO settings VALUES (?, ?)", (key, json.dumps(link)))

    def renew_audiobookshelf(self, link: dict) -> None:
        """Write the sign-in down again, unless it went meanwhile: an account deleted right now must leave none behind."""
        with self._write_tx() as db:
            db.execute("UPDATE settings SET value=? WHERE key=?", (json.dumps(link), f"audiobookshelf:{self.account}"))

    # ---- visitor reporting ------------------------------------------------------------------
    def visitor_reporting(self) -> bool:
        """Whether the owner's public plays tune an anonymous YouTube Music visitor (on by default). Never for an
        encrypted history: the visitor's id is a file here, and what YouTube suggests to it follows from the plays."""
        if sealed.key_row(self.db, OWNER) is not None:
            return False
        row = self.db.execute("SELECT value FROM settings WHERE key='visitor_reporting'").fetchone()
        return bool(json.loads(row[0])) if row else True

    def set_visitor_reporting(self, enabled: bool) -> bool:
        if type(enabled) is not bool:
            raise ValueError("visitor_reporting must be a boolean")
        with self._write_tx() as db:
            db.execute("INSERT OR REPLACE INTO settings VALUES ('visitor_reporting', ?)", (json.dumps(enabled),))
        return enabled

    # ---- the server's own settings (settings.py) --------------------------------------------
    def server_name(self) -> str | None:
        """The name someone gave this server, or None."""
        row = self.db.execute("SELECT value FROM settings WHERE key='server_name'").fetchone()
        return json.loads(row[0]) if row else None

    def put_setting(self, key: str, value) -> None:
        """Keep one server-wide setting; None forgets it."""
        with self._write_tx() as db:
            if value is None:
                db.execute("DELETE FROM settings WHERE key=?", (key,))
            else:
                db.execute("INSERT OR REPLACE INTO settings VALUES (?, ?)", (key, json.dumps(value)))

    # ---- agent permissions -------------------------------------------------------------------
    def permissions(self) -> dict:
        from .privacy import PERMISSIONS
        row = self.db.execute("SELECT value FROM settings WHERE key='agent_permissions'").fetchone()
        saved = json.loads(row[0]) if row else {}
        return {k: saved.get(k, v) for k, v in PERMISSIONS.items()}

    def set_permissions(self, changes: dict) -> dict:
        from .privacy import PERMISSIONS
        for k, v in changes.items():
            if k not in PERMISSIONS:
                raise ValueError(f"unknown permission {k!r}")
            ok = v in ("off", "own", "all") if k == "undo" else isinstance(v, bool)
            if not ok:
                raise ValueError(f"bad value for {k}: {v!r}")
        with self._write_tx() as db:
            row = db.execute("SELECT value FROM settings WHERE key='agent_permissions'").fetchone()
            saved = json.loads(row[0]) if row else {}
            perms = {k: saved.get(k, v) for k, v in PERMISSIONS.items()}
            perms.update(changes)
            db.execute("INSERT OR REPLACE INTO settings VALUES ('agent_permissions', ?)", (json.dumps(perms),))
        return perms

    # ---- privacy rules ----------------------------------------------------------------------
    def rules(self) -> list[dict]:
        """`songs`: the ids of the songs on a hidden album, in one text; None until they are known (service.Deck.add_rule),
        with MORE_SONGS while only a part of them is."""
        return [dict(r) for r in self.db.execute("""SELECT id, kind, key, ref, label, created,
            (SELECT group_concat(video_id, ' ') FROM private_songs WHERE rule=private.id) AS songs
            FROM private WHERE account=? ORDER BY id""", (self.account,))]

    def plain_rules(self) -> list[dict]:
        """The rules as they were made, for their owner to look at."""
        return [{k: v for k, v in r.items() if k != "songs"} for r in self.rules()]

    def add_rule_songs(self, rule_id: int, video_ids: list[str]) -> None:
        with self._write_tx() as db:  # nothing when the rule is gone by now
            db.execute("DELETE FROM private_songs WHERE rule=? AND video_id=?", (rule_id, MORE_SONGS))
            db.executemany("INSERT OR IGNORE INTO private_songs SELECT id, ? FROM private WHERE id=?", [(v, rule_id) for v in video_ids])

    def add_rule(self, kind: str, key: str, ref: str | None = None, label: str | None = None) -> dict:
        """kind song: key=video_id. artist: key=normalised name, ref=channel id. album: key=album id, ref=normalised title."""
        if kind not in RULE_KINDS:
            raise ValueError(f"kind must be one of {', '.join(RULE_KINDS)}")
        if not isinstance(key, str) or (ref is not None and not isinstance(ref, str)) or (
                label is not None and not isinstance(label, str)):
            raise ValueError("key, ref and label must be strings")
        if kind == "artist":
            key = artist_key(key)
        else:
            key = key.strip()
            if kind == "album" and ref:
                ref = artist_key(ref)  # album titles compare the same way as artist names
        if not key:
            raise ValueError("rule needs a key")
        if ref is not None:
            ref = ref.strip() or None
        if label is not None:
            label = label.strip() or None
        with self._write_tx() as db:
            db.execute(
                "INSERT INTO private (kind, key, ref, label, created, account) VALUES (?,?,?,?,?,?)"
                " ON CONFLICT(account, kind, key) DO UPDATE SET"
                " ref = COALESCE(excluded.ref, private.ref),"
                " label = COALESCE(excluded.label, private.label)",
                (kind, key, ref, label, time.time(), self.account),
            )
            row = db.execute(
                "SELECT id, kind, key, ref, label, created FROM private WHERE account=? AND kind=? AND key=?",
                (self.account, kind, key),
            ).fetchone()
            return dict(row)

    def remove_rule(self, rule_id: int) -> bool:
        cur = self.db.execute("DELETE FROM private WHERE id=? AND account=?", (rule_id, self.account))
        self.db.execute("DELETE FROM private_songs WHERE rule NOT IN (SELECT id FROM private)")
        self.db.commit()
        return cur.rowcount > 0

    # ---- taste exclusions & blocklist (Aurral seams) -----------------------------------------
    def taste_exclusions(self) -> list[dict]:
        return [
            dict(r)
            for r in self.db.execute(
                "SELECT kind, target_id, created_at FROM taste_exclusions WHERE account=? ORDER BY created_at DESC",
                (self.account,),
            )
        ]

    def add_taste_exclusion(self, kind: str, target_id: str) -> dict:
        if kind not in TASTE_EXCLUSION_KINDS:
            raise ValueError(f"kind must be one of {', '.join(TASTE_EXCLUSION_KINDS)}")
        if not isinstance(target_id, str) or not target_id.strip():
            raise ValueError("target_id must be a non-empty string")
        target = target_id.strip()[:128]
        now = time.time()
        with self._write_tx() as db:
            db.execute(
                "INSERT INTO taste_exclusions (account, kind, target_id, created_at) VALUES (?,?,?,?)"
                " ON CONFLICT(account, kind, target_id) DO NOTHING",
                (self.account, kind, target, now),
            )
            row = db.execute(
                "SELECT kind, target_id, created_at FROM taste_exclusions WHERE account=? AND kind=? AND target_id=?",
                (self.account, kind, target),
            ).fetchone()
        return dict(row)

    def remove_taste_exclusion(self, kind: str, target_id: str) -> bool:
        if kind not in TASTE_EXCLUSION_KINDS:
            raise ValueError(f"kind must be one of {', '.join(TASTE_EXCLUSION_KINDS)}")
        if not isinstance(target_id, str) or not target_id.strip():
            raise ValueError("target_id must be a non-empty string")
        with self._write_tx() as db:
            cur = db.execute(
                "DELETE FROM taste_exclusions WHERE account=? AND kind=? AND target_id=?",
                (self.account, kind, target_id.strip()),
            )
        return cur.rowcount > 0

    def is_taste_excluded(self, video_id: str | None = None, playlist_id: str | None = None) -> bool:
        """True if this track, playlist, or flow is excluded from the account's taste profile."""
        if video_id and self.db.execute(
            "SELECT 1 FROM taste_exclusions WHERE account=? AND kind='track' AND target_id=? LIMIT 1",
            (self.account, video_id),
        ).fetchone():
            return True
        if playlist_id:
            if self.db.execute(
                "SELECT 1 FROM taste_exclusions WHERE account=? AND kind='playlist' AND target_id=? LIMIT 1",
                (self.account, playlist_id),
            ).fetchone():
                return True
            if playlist_id.startswith("fl-"):
                row = self.db.execute(
                    "SELECT recipe FROM flows WHERE account=? AND id=?",
                    (self.account, playlist_id),
                ).fetchone()
                if row:
                    try:
                        if json.loads(row["recipe"]).get("exclude_from_taste"):
                            return True
                    except ValueError:
                        pass
        return False

    def excluded_taste_video_ids(self) -> set[str]:
        """Video IDs excluded directly via taste_exclusions or belonging to an excluded playlist/flow."""
        rows = self.db.execute(
            "SELECT target_id FROM taste_exclusions WHERE account=? AND kind='track'"
            " UNION"
            " SELECT pi.video_id FROM playlist_items pi"
            " JOIN taste_exclusions te ON te.account=pi.account AND te.kind='playlist' AND te.target_id=pi.playlist_id"
            " WHERE pi.account=?"
            " UNION"
            " SELECT ft.video_id FROM flow_tracks ft"
            " JOIN flows f ON f.id=ft.flow_id AND f.account=ft.account"
            " WHERE ft.account=? AND json_extract(f.recipe, '$.exclude_from_taste') = 1",
            (self.account, self.account, self.account),
        ).fetchall()
        return {r[0] for r in rows if r[0]}

    def taste_blocklist(self) -> list[dict]:
        return [
            dict(r)
            for r in self.db.execute(
                "SELECT kind, key, label, created_at FROM taste_blocklist WHERE account=? ORDER BY created_at DESC",
                (self.account,),
            )
        ]

    @staticmethod
    def normalize_block_key(kind: str, raw: str) -> str:
        if kind not in TASTE_BLOCK_KINDS:
            raise ValueError(f"kind must be one of {', '.join(TASTE_BLOCK_KINDS)}")
        s = raw.strip() if isinstance(raw, str) else ""
        if not s:
            raise ValueError("key must be a non-empty string")
        if kind == "artist":
            return s if _CHANNEL_ID_RE.match(s) else artist_key(s)
        return genre_key(s)

    def add_taste_block(self, kind: str, key_: str, label: str | None = None) -> dict:
        norm_key = self.normalize_block_key(kind, key_)
        clean_label = (label.strip() if isinstance(label, str) and label.strip() else key_.strip())[:120]
        now = time.time()
        with self._write_tx() as db:
            db.execute(
                "INSERT INTO taste_blocklist (account, kind, key, label, created_at) VALUES (?,?,?,?,?)"
                " ON CONFLICT(account, kind, key) DO UPDATE SET label=excluded.label",
                (self.account, kind, norm_key, clean_label, now),
            )
            row = db.execute(
                "SELECT kind, key, label, created_at FROM taste_blocklist WHERE account=? AND kind=? AND key=?",
                (self.account, kind, norm_key),
            ).fetchone()
        return dict(row)

    def remove_taste_block(self, kind: str, key_: str) -> bool:
        norm_key = self.normalize_block_key(kind, key_)
        with self._write_tx() as db:
            cur = db.execute(
                "DELETE FROM taste_blocklist WHERE account=? AND kind=? AND key=?",
                (self.account, kind, norm_key),
            )
        return cur.rowcount > 0

    # ---- Flows (editable auto-refreshing discovery mixes) ------------------------------------
    def _decode_flow_row(self, r: sqlite3.Row) -> dict:
        recipe = json.loads(r["recipe"]) if r["recipe"] else {}
        return {
            "id": r["id"],
            "name": r["name"],
            "template": r["template"],
            "enabled": bool(r["enabled"]),
            **recipe,
            "last_refreshed": r["last_refreshed"],
            "created_at": r["created_at"],
            "updated_at": r["updated_at"],
        }

    def list_flows(self) -> list[dict]:
        """List this account's flows with track_count and up to 4 covers in O(1) SQLite queries."""
        rows = self.db.execute(
            "SELECT f.id, f.name, f.template, f.enabled, f.recipe, f.last_refreshed, f.created_at, f.updated_at,"
            " (SELECT COUNT(*) FROM flow_tracks t WHERE t.account=f.account AND t.flow_id=f.id) AS track_count"
            " FROM flows f WHERE f.account=? ORDER BY f.updated_at DESC",
            (self.account,),
        ).fetchall()
        if not rows:
            return []
        fids = [r["id"] for r in rows]
        covers: dict[str, list[str]] = {fid: [] for fid in fids}
        marks = ",".join("?" * len(fids))
        for cr in self.db.execute(
            "SELECT flow_id, json_extract(track, '$.cover') AS cover FROM ("
            " SELECT flow_id, track, ROW_NUMBER() OVER (PARTITION BY flow_id ORDER BY position) AS rn"
            f" FROM flow_tracks WHERE account=? AND flow_id IN ({marks})"
            ") WHERE rn <= 16 ORDER BY flow_id, rn",
            (self.account, *fids),
        ):
            c = cr["cover"]
            bucket = covers[cr["flow_id"]]
            if isinstance(c, str) and c and c not in bucket and len(bucket) < 4:
                bucket.append(c)
        return [
            {**self._decode_flow_row(r), "track_count": r["track_count"], "covers": covers[r["id"]]}
            for r in rows
        ]

    def get_flow(self, flow_id: str) -> dict | None:
        r = self.db.execute(
            "SELECT id, name, template, enabled, recipe, last_refreshed, last_artists, created_at, updated_at"
            " FROM flows WHERE account=? AND id=?",
            (self.account, flow_id),
        ).fetchone()
        if not r:
            return None
        out = self._decode_flow_row(r)
        out["_last_artists"] = json.loads(r["last_artists"]) if r["last_artists"] else []
        return out

    def flow_tracks(self, flow_id: str) -> list[dict]:
        rows = self.db.execute(
            "SELECT position, video_id, track, source, reason FROM flow_tracks"
            " WHERE account=? AND flow_id=? ORDER BY position ASC",
            (self.account, flow_id),
        ).fetchall()
        out = []
        for r in rows:
            track = json.loads(r["track"])
            track["source"] = r["source"]
            track["reason"] = r["reason"]
            track["position"] = r["position"]
            out.append(track)
        return out

    def create_flow(self, name: str, template: str | None, enabled: bool, recipe: dict) -> dict:
        fid = "fl-" + secrets.token_hex(6)
        now = time.time()
        with self._write_tx() as db:
            db.execute(
                "INSERT INTO flows (id, account, name, template, enabled, recipe, last_refreshed, last_artists,"
                " created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?,?)",
                (fid, self.account, name, template, 1 if enabled else 0, json.dumps(recipe), None, "[]", now, now),
            )
        return {
            "id": fid,
            "name": name,
            "template": template,
            "enabled": bool(enabled),
            **recipe,
            "last_refreshed": None,
            "created_at": now,
            "updated_at": now,
        }

    def update_flow(
        self,
        flow_id: str,
        *,
        name: str,
        enabled: bool,
        recipe: dict,
    ) -> dict | None:
        now = time.time()
        with self._write_tx() as db:
            cur = db.execute(
                "UPDATE flows SET name=?, enabled=?, recipe=?, updated_at=? WHERE account=? AND id=?",
                (name, 1 if enabled else 0, json.dumps(recipe), now, self.account, flow_id),
            )
            if cur.rowcount == 0:
                return None
            if not enabled:
                db.execute("DELETE FROM flow_tracks WHERE account=? AND flow_id=?", (self.account, flow_id))
        return self.get_flow(flow_id)

    def delete_flow(self, flow_id: str) -> bool:
        with self._write_tx() as db:
            cur = db.execute("DELETE FROM flows WHERE account=? AND id=?", (self.account, flow_id))
            if cur.rowcount:
                db.execute("DELETE FROM flow_tracks WHERE account=? AND flow_id=?", (self.account, flow_id))
        return cur.rowcount > 0

    def save_flow_tracks(
        self,
        flow_id: str,
        tracks: list[dict],
        last_artists: list[str],
        refreshed_at: float | None = None,
    ) -> None:
        now = time.time() if refreshed_at is None else refreshed_at
        with self._write_tx() as db:
            if not db.execute("SELECT 1 FROM flows WHERE account=? AND id=?", (self.account, flow_id)).fetchone():
                raise LookupError("no such flow")
            db.execute("DELETE FROM flow_tracks WHERE account=? AND flow_id=?", (self.account, flow_id))
            db.executemany(
                "INSERT INTO flow_tracks (flow_id, account, position, video_id, track, source, reason)"
                " VALUES (?,?,?,?,?,?,?)",
                [
                    (
                        flow_id,
                        self.account,
                        pos,
                        t["video_id"],
                        json.dumps({k: v for k, v in t.items() if k not in ("source", "reason", "position")}),
                        t.get("source") or "discover",
                        t.get("reason") or "Flow selection",
                    )
                    for pos, t in enumerate(tracks)
                ],
            )
            db.execute(
                "UPDATE flows SET last_refreshed=?, last_artists=?, updated_at=? WHERE account=? AND id=?",
                (now, json.dumps(last_artists), now, self.account, flow_id),
            )

    # ---- Smart Repeat plans & cached audio profiles ------------------------------------------
    def get_smart_repeat(self, video_id: str, file_size: int, mtime_ms: int) -> dict | None:
        r = self.db.execute(
            "SELECT file_size, mtime_ms, plan FROM smart_repeat_plans WHERE video_id=?",
            (video_id,),
        ).fetchone()
        if not r or r["file_size"] != file_size or r["mtime_ms"] != mtime_ms:
            return None
        try:
            return json.loads(r["plan"])
        except ValueError:
            return None

    def put_smart_repeat(
        self,
        video_id: str,
        file_size: int,
        mtime_ms: int,
        bpm: float,
        features: list[float] | None,
        plan: dict,
    ) -> None:
        now = time.time()
        with self._write_tx() as db:
            db.execute(
                "INSERT INTO smart_repeat_plans (video_id, file_size, mtime_ms, bpm, features, plan, updated_at)"
                " VALUES (?,?,?,?,?,?,?)"
                " ON CONFLICT(video_id) DO UPDATE SET file_size=excluded.file_size, mtime_ms=excluded.mtime_ms,"
                " bpm=excluded.bpm, features=excluded.features, plan=excluded.plan, updated_at=excluded.updated_at",
                (video_id, file_size, mtime_ms, float(bpm), json.dumps(features) if features else None, json.dumps(plan), now),
            )

    def audio_features_map(self, video_ids: list[str] | None = None) -> dict[str, dict]:
        """Cached {video_id: {'bpm': float, 'features': list[float]}} from smart_repeat_plans for Bridge audio mode."""
        if video_ids is not None:
            vids = list(dict.fromkeys(v for v in video_ids if v))
            if not vids:
                return {}
            out: dict[str, dict] = {}
            for i in range(0, len(vids), 500):
                chunk = vids[i:i + 500]
                marks = ",".join("?" * len(chunk))
                for r in self.db.execute(
                    f"SELECT video_id, bpm, features FROM smart_repeat_plans WHERE video_id IN ({marks}) AND bpm > 0 AND features IS NOT NULL",
                    chunk,
                ):
                    try:
                        feats = json.loads(r["features"])
                        if isinstance(feats, list) and feats:
                            out[r["video_id"]] = {"bpm": float(r["bpm"]), "features": [float(x) for x in feats]}
                    except (ValueError, TypeError):
                        pass
            return out
        out = {}
        for r in self.db.execute(
            "SELECT video_id, bpm, features FROM smart_repeat_plans WHERE bpm > 0 AND features IS NOT NULL LIMIT 1000"
        ):
            try:
                feats = json.loads(r["features"])
                if isinstance(feats, list) and feats:
                    out[r["video_id"]] = {"bpm": float(r["bpm"]), "features": [float(x) for x in feats]}
            except (ValueError, TypeError):
                pass
        return out


def _event_track(r) -> dict:
    """A song as the API sends it, from an events row."""
    return {"video_id": r["video_id"], "title": r["title"],
            "artists": _row_artists(r),
            "album": r["album"], "album_id": r["album_id"], "artist_id": r["artist_id"], "cover": r["cover"],
            "duration": int(r["duration"]) if r["duration"] else None}
