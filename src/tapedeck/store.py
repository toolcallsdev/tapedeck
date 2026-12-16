"""What tapedeck remembers besides downloaded files: your listening events and your privacy rules.

Everything stays in the local SQLite file. Nothing here is ever sent anywhere.
"""
import collections
import contextlib
import datetime
import hashlib
import json
import math
import os
import re
import secrets
import sqlite3
import threading
import time
import weakref
from pathlib import Path
from typing import Self

from . import config
from .match import norm
from .privacy import key

EVENTS = ("play", "finish", "skip", "like", "unlike", "dislike")
WEIGHT = {"play": 0.3, "finish": 1.0, "skip": -1.0}
HALF_LIFE_DAYS = 14.0
RULE_KINDS = ("song", "artist", "album")
FOLLOW_SCORE = 1.0  # an artist you followed on another service, in your top artists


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


def _open_conn(path: Path) -> sqlite3.Connection:
    existed = path.exists()
    db = sqlite3.connect(path, timeout=30, check_same_thread=False)
    db.row_factory = sqlite3.Row
    if not existed:
        with _WAL_LOCK:
            db.execute("PRAGMA journal_mode=WAL")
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


def close_all_thread_conns() -> None:
    """Run PRAGMA optimize and close every pooled SQLite connection across all threads (for shutdown)."""
    with _POOLS_LOCK:
        pools = list(_ALL_POOLS)
    for _, conns, lock in pools:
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
ACCOUNT_NAME = re.compile(r"^[a-z0-9][a-z0-9_-]{0,31}\Z")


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

    def __init__(self, path: Path | None = None, account: str = OWNER):
        raw = Path(path) if path is not None else config.data_dir() / "tapedeck.db"
        self.account = account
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
                " duration REAL, imported INTEGER NOT NULL DEFAULT 0, artists_json TEXT)"
            ),
            "CREATE INDEX IF NOT EXISTS events_vid ON events(video_id)",
            (
                "CREATE TABLE IF NOT EXISTS private (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT, key TEXT,"
                " ref TEXT, label TEXT, created REAL, account TEXT NOT NULL DEFAULT 'owner', UNIQUE(account, kind, key))"
            ),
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
                db.execute("CREATE INDEX IF NOT EXISTS events_account ON events(account, ts)")
                db.execute("CREATE INDEX IF NOT EXISTS events_account_event ON events(account, event, ts)")
                db.execute("CREATE INDEX IF NOT EXISTS events_account_vid_event ON events(account, video_id, event)")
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
        return token

    def account_for_token(self, token: str) -> str | None:
        """A person's legacy account token, or a sign-in session (any account, the owner included)."""
        if not token:
            return None
        # No cache: `tapedeck account remove/password` changes logins from another process, and the indexed lookup
        # costs ~26 us (a cache saved ~5 us, measured 2026-12-08).
        h = _hash(token)
        db = self.db
        row = db.execute("SELECT name FROM accounts WHERE token_sha256=?", (h,)).fetchone()
        name = row[0] if row else None
        if not name:
            row = db.execute("SELECT account FROM sessions WHERE token_sha256=?", (h,)).fetchone()
            name = row[0] if row else None
        return name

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
            db.execute("DELETE FROM sessions WHERE account=?", (name,))
            db.execute("DELETE FROM pair_codes WHERE account=?", (name,))
            db.execute("DELETE FROM settings WHERE key=?", (f"backrooms:{name}",))
            return True

    # ---- username + password sign-in (like Sonarr/Radarr) -----------------------------------
    def set_login(self, account: str, username: str, password: str) -> None:
        """Give an account (the owner or a person) a username and password, replacing any old one.
        Changing a password signs out that account's devices."""
        if account != OWNER and not self.db.execute("SELECT 1 FROM accounts WHERE name=?", (account,)).fetchone():
            raise LookupError(f"no account {account!r}")
        username = (username or "").strip().lower()
        if not ACCOUNT_NAME.match(username):
            raise ValueError("usernames are 1-32 lowercase letters, digits, - or _")
        if not isinstance(password, str) or len(password) < PASSWORD_MIN:
            raise ValueError(f"passwords need at least {PASSWORD_MIN} characters")
        # Compute scrypt BEFORE acquiring the SQLite write lock so concurrent writers are never stalled.
        pw_hash = hash_password(password)
        with self._write_tx() as db:
            if account != OWNER and not db.execute("SELECT 1 FROM accounts WHERE name=?", (account,)).fetchone():
                raise LookupError(f"no account {account!r}")
            taken = db.execute("SELECT account FROM logins WHERE username=?", (username,)).fetchone()
            if taken and taken[0] != account:
                raise ValueError(f"username {username!r} is taken")
            db.execute("DELETE FROM logins WHERE account=?", (account,))
            try:
                db.execute("INSERT INTO logins VALUES (?,?,?,?)", (username, account, pw_hash, time.time()))
            except sqlite3.IntegrityError as e:
                raise ValueError(f"username {username!r} is taken") from e
            db.execute("DELETE FROM sessions WHERE account=?", (account,))
            db.execute("DELETE FROM pair_codes WHERE account=?", (account,))  # nor may a waiting QR code

    def has_username(self, username: str) -> bool:
        return self.db.execute("SELECT 1 FROM logins WHERE username=?",
                               ((username or "").strip().lower(),)).fetchone() is not None

    def login_for(self, account: str) -> str | None:
        row = self.db.execute("SELECT username FROM logins WHERE account=?", (account,)).fetchone()
        return row[0] if row else None

    def check_login(self, username: str, password: str) -> str | None:
        """The account behind a username and password, or None. Same cost whether or not the user exists."""
        row = self.db.execute("SELECT account, pw FROM logins WHERE username=?",
                              ((username or "").strip().lower(),)).fetchone()
        good = verify_password(password or "", row[1] if row else _dummy_hash())
        return row[0] if row and good else None

    def new_session(self, account: str) -> str:
        token = secrets.token_urlsafe(32)
        self.db.execute("INSERT INTO sessions VALUES (?,?,?)", (_hash(token), account, time.time()))
        self.db.commit()
        return token

    def end_session(self, token: str) -> bool:
        cur = self.db.execute("DELETE FROM sessions WHERE token_sha256=?", (_hash(token),))
        self.db.commit()
        return cur.rowcount > 0

    # ---- QR pairing: a signed-in device lets a phone sign in to the same account -------------
    def new_pair_code(self, account: str, code: str, expires: float, now: float | None = None) -> None:
        """Keep only the code's hash. One live code per account: a new one replaces the last, and expired codes go.
        `now` is the clock expiry is judged by (the server passes its own, so tests that move it move this too)."""
        now = time.time() if now is None else now
        with self._write_tx() as db:
            db.execute("DELETE FROM pair_codes WHERE account=? OR expires<=?", (account, now))
            db.execute("INSERT INTO pair_codes VALUES (?,?,?)", (_hash(code), account, expires))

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

    # ---- streamed songs inside Navidrome playlists -------------------------------------------
    # A Navidrome playlist stays the source of truth; its streamed (not downloaded) songs live here with the position
    # (slot) they were added at in the mixed list. Owner choice 2026-11-04: "Navidrome + streamed entries".
    def playlist_items(self, playlist_id: str) -> list[dict]:
        rows = self.db.execute("SELECT id, slot, track, added FROM playlist_items WHERE account=? AND playlist_id=?"
                               " ORDER BY slot, id", (self.account, playlist_id))
        return [{"id": r["id"], "slot": r["slot"], "added": r["added"], "track": json.loads(r["track"])} for r in rows]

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
                     artists: list[dict], plays: list | None = None) -> int:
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
                added = self.add_outside_plays(service, plays)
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
                for t in songs:
                    seq += 1
                    rows.append((iid, seq, "song", pid, json.dumps(t)))
            for what, items in (("like", likes), ("artist", artists)):
                for t in items:
                    seq += 1
                    rows.append((iid, seq, what, None, json.dumps(t)))
            db.executemany("INSERT INTO import_items (import_id, seq, what, target, want) VALUES (?,?,?,?,?)", rows)
        return iid

    # ---- listening done elsewhere (a Spotify export): its own table, never mixed into events -------------
    def add_outside_plays(self, source: str, plays: list) -> int:
        """Store plays (exports.Play); one already stored for the same minute, song and artist is skipped, so the
        same export again adds nothing. Returns how many were new."""
        with self._write_tx() as db:
            before = db.total_changes
            db.executemany(
                "INSERT OR IGNORE INTO outside_plays (account, source, ts, title, artist, album, ms, spotify_id)"
                " VALUES (?,?,?,?,?,?,?,?)",
                [(self.account, source, p.ts, p.title, p.artist, p.album, p.ms, p.spotify_id) for p in plays])
            return db.total_changes - before

    def outside_stats(self, source: str) -> dict:
        """How many plays this account has from `source`, and the times of the first and last."""
        r = self.db.execute("SELECT COUNT(*), MIN(ts), MAX(ts) FROM outside_plays WHERE account=? AND source=?",
                            (self.account, source)).fetchone()
        return {"plays": r[0], "first": r[1], "last": r[2]}

    def top_outside_tracks(self, limit: int = 12) -> list[dict]:
        """Top distinct-artist songs from imported listening history (e.g. Spotify export) for Day-1 Genius seeding."""
        rows = self.db.execute(
            "SELECT title, artist, album, spotify_id, COUNT(*) AS plays, MAX(ts) AS latest"
            " FROM outside_plays WHERE account=? AND ms >= 30000"
            " GROUP BY lower(title), lower(artist)"
            " ORDER BY plays DESC, latest DESC LIMIT ?",
            (self.account, max(1, limit * 4)),
        )
        out: list[dict] = []
        seen_artists: set[str] = set()
        for r in rows:
            artist = (r["artist"] or "").strip()
            title = (r["title"] or "").strip()
            ak = norm(artist)
            if not title or not ak or ak in seen_artists:
                continue
            seen_artists.add(ak)
            out.append({
                "title": title,
                "artists": [artist],
                "album": r["album"],
                "spotify_id": r["spotify_id"],
                "plays": r["plays"],
            })
            if len(out) >= limit:
                break
        return out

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
        return [{"seq": r["seq"], "what": r["what"], "target": r["target"], "want": json.loads(r["want"])} for r in rows]

    def settle_items(self, iid: int, done: list[tuple[dict, dict | None]]) -> None:
        """Write each matched item where it belongs and mark it settled, all in one transaction. Nothing is added
        twice: a song already in that playlist, a song you already have an opinion on, an artist already followed."""
        now = time.time()
        with self._write_tx() as db:
            for item, hit in done:
                added = 0
                if hit and item["what"] == "song":
                    pid = item["target"]
                    # a playlist deleted while its import runs gets no more songs (they'd be rows nothing shows)
                    if db.execute("SELECT 1 FROM playlists WHERE account=? AND id=?", (self.account, pid)).fetchone() \
                            and not db.execute("SELECT 1 FROM playlist_items WHERE account=? AND playlist_id=? AND"
                                               " video_id=?", (self.account, pid, hit["video_id"])).fetchone():
                        top = db.execute("SELECT COALESCE(MAX(slot), 0) FROM playlist_items WHERE account=? AND"
                                         " playlist_id=?", (self.account, pid)).fetchone()[0]
                        db.execute("INSERT INTO playlist_items (account, playlist_id, slot, video_id, track, added)"
                                   " VALUES (?,?,?,?,?,?)",
                                   (self.account, pid, top + 1, hit["video_id"], json.dumps(hit), now))
                        added = 1
                elif hit and item["what"] == "like":
                    if not db.execute("SELECT 1 FROM events WHERE account=? AND video_id=? AND event IN"
                                      " ('like','unlike','dislike')", (self.account, hit["video_id"])).fetchone():
                        arts = [str(a).strip() for a in (hit.get("artists") or []) if isinstance(a, str) and a.strip()]
                        db.execute(
                            "INSERT INTO events (ts, video_id, title, artist, album, album_id, artist_id, cover, event,"
                            " account, imported, artists_json) VALUES (?,?,?,?,?,?,?,?,?,?,1,?)",
                            (now, hit["video_id"], hit.get("title"), ", ".join(arts), hit.get("album"), hit.get("album_id"),
                             hit.get("artist_id"), hit.get("cover"), "like", self.account,
                             json.dumps(arts) if arts else None))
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
                missed = [_label(json.loads(r[0]), r[1]) for r in db.execute(
                    "SELECT want, state FROM import_items WHERE import_id=? AND target=? AND state IN ('miss','unchecked')"
                    " ORDER BY seq", (iid, pid))]
                unsettled = db.execute("SELECT 1 FROM import_items WHERE import_id=? AND target=? AND"
                                       " state='pending'", (iid, pid)).fetchone()
                pl_state = "failed" if (unsettled or state == "failed") else "ready"
                db.execute("UPDATE playlists SET state=?, missed=?, updated=? WHERE account=? AND id=?",
                           (pl_state, json.dumps(missed) if missed else None, now, self.account, pid))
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
        missed = [_label(json.loads(r[0]), r[1]) for r in self.db.execute(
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
    def add_event(self, track: dict, event: str, ts: float | None = None) -> None:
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
        self.db.execute("INSERT INTO events (ts, video_id, title, artist, album, album_id, artist_id, cover, event, account,"
                        " duration, artists_json) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
                        (ts or time.time(), track["video_id"], track.get("title"), artist or track.get("artist"),
                         track.get("album"), track.get("album_id"), track.get("artist_id"), track.get("cover"), event,
                         self.account, duration, artists_json))
        self.db.commit()

    def history(self, n: int) -> list[dict]:
        return [dict(r) for r in self.db.execute(
            "SELECT rowid AS id, ts, video_id, title, artist, album, album_id, artist_id, cover, event FROM events"
            " WHERE account=? AND NOT imported ORDER BY ts DESC, rowid DESC LIMIT ?", (self.account, n))]

    LISTENING = ("play", "finish", "skip")  # likes and dislikes are opinions, not history: clearing keeps them

    def delete_history(self, entry_id: int | None = None) -> int:
        """Remove one entry (any kind, by id) or, with no id, all of this account's listening history, the plays
        an imported Spotify history brought included (they count in Recap, so clearing must take them too)."""
        if entry_id is not None:
            cur = self.db.execute("DELETE FROM events WHERE account=? AND rowid=?", (self.account, entry_id))
            self.db.commit()
            return cur.rowcount
        with self._write_tx() as db:
            cur = db.execute(f"DELETE FROM events WHERE account=? AND event IN ({','.join('?' * len(self.LISTENING))})",
                             (self.account, *self.LISTENING))
            outside = db.execute("DELETE FROM outside_plays WHERE account=?", (self.account,))
            return cur.rowcount + outside.rowcount

    def reset_taste(self) -> int:
        """Remove listening history, outside plays, dislikes and onboarding picks for this account.
        Likes, playlists and downloaded library files are untouched; songs whose latest opinion was
        dislike never resurrect as liked."""
        wipe_events = (*self.LISTENING, "dislike")
        with self._write_tx() as db:
            # Find songs whose latest opinion is 'dislike' so removing dislike doesn't resurrect an earlier 'like'.
            disliked_now = [v for v, (ev, _) in self._latest(("like", "unlike", "dislike")).items() if ev == "dislike"]
            removed = 0
            for i in range(0, len(disliked_now), 500):
                chunk = disliked_now[i:i + 500]
                marks = ",".join("?" * len(chunk))
                removed += db.execute(
                    f"DELETE FROM events WHERE account=? AND event IN ('like','unlike') AND video_id IN ({marks})",
                    (self.account, *chunk),
                ).rowcount
            cur = db.execute(f"DELETE FROM events WHERE account=? AND event IN ({','.join('?' * len(wipe_events))})",
                             (self.account, *wipe_events))
            outside = db.execute("DELETE FROM outside_plays WHERE account=?", (self.account,))
            picks = db.execute("DELETE FROM picks WHERE account=?", (self.account,))
            return removed + cur.rowcount + outside.rowcount + picks.rowcount

    def export_account(self, *, include_private_rules: bool = False) -> dict:
        """All user-owned listening data for this account as plain dicts (never credentials or tokens)."""
        db = self.db
        started_tx = not db.in_transaction
        if started_tx:
            db.execute("BEGIN")
        try:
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
                for r in db.execute(
                    "SELECT ts, video_id, title, artist, artists_json, album, album_id, artist_id, cover, duration,"
                    " event, imported FROM events WHERE account=? ORDER BY ts ASC, rowid ASC",
                    (self.account,),
                )
            ]
            outside_plays = [
                dict(r)
                for r in db.execute(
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
                "private_rules": self.rules() if include_private_rules else [],
            }
        finally:
            if started_tx and db.in_transaction:
                db.rollback()

    def recently_played(self, n: int = 50) -> set[str]:
        if n <= 0:
            return set()
        return {r[0] for r in self.db.execute(
            "SELECT video_id FROM events WHERE account=? AND event IN ('play','finish')"
            " GROUP BY video_id ORDER BY MAX(ts) DESC LIMIT ?",
            (self.account, n))}

    def count_events(self, events: tuple[str, ...] | None = None) -> int:
        if events is None:
            return self.db.execute("SELECT COUNT(*) FROM events WHERE account=?", (self.account,)).fetchone()[0]
        marks = ",".join("?" * len(events))
        return self.db.execute(f"SELECT COUNT(*) FROM events WHERE account=? AND event IN ({marks})",
                               (self.account, *events)).fetchone()[0]

    def _latest(self, events: tuple[str, ...]) -> dict[str, tuple[str, float]]:
        """video_id -> (latest event among `events`, its time). The latest opinion wins."""
        best: dict[str, tuple[float, int, str]] = {}
        marks = ",".join("?" * len(events))
        # Omit SQL ORDER BY so SQLite always uses events_account_event (no full account scan or temp B-tree).
        for r in self.db.execute(
            f"SELECT video_id, event, ts, rowid FROM events WHERE account=? AND event IN ({marks})",
            (self.account, *events),
        ):
            vid = r["video_id"]
            pos = (r["ts"], r["rowid"])
            prev = best.get(vid)
            if prev is None or pos > (prev[0], prev[1]):
                best[vid] = (r["ts"], r["rowid"], r["event"])
        return {vid: (ev, ts) for vid, (ts, _, ev) in best.items()}

    def liked(self) -> set[str]:
        return {v for v, (e, _) in self._latest(("like", "unlike", "dislike")).items() if e == "like"}

    def liked_tracks(self) -> list[dict]:
        """Liked songs with merged non-null metadata across their events, without full decayed track_scores()."""
        latest = self._latest(("like", "unlike", "dislike"))
        liked = sorted(((v, ts) for v, (ev, ts) in latest.items() if ev == "like"), key=lambda x: -x[1])
        if not liked:
            return []
        ids = [v for v, _ in liked]
        merged: dict[str, dict] = {}
        db = self.db
        for i in range(0, len(ids), 500):
            chunk = ids[i:i + 500]
            rows = db.execute(
                "SELECT video_id, title, artist, artists_json, album, album_id, artist_id, cover, duration"
                f" FROM events WHERE account=? AND video_id IN ({','.join('?' * len(chunk))})"
                " ORDER BY ts, rowid",
                (self.account, *chunk),
            )
            for r in rows:
                vid = r["video_id"]
                merged[vid] = _merge_event_track(merged.get(vid), r)
        return [merged[v] for v in ids if v in merged]

    def history_summary(self, keep: set[str] | None = None) -> dict:
        """Per song: last play time and local play hours; per artist: play/finish/skip counts (for genius.py)."""
        last: dict[str, float] = {}
        hours: dict[str, collections.Counter] = {}
        artists: dict[str, collections.Counter] = {}
        if keep is not None and not keep:
            return {"last": last, "hours": hours, "artists": artists}
        for r in self.db.execute(
            "SELECT video_id, artist, artists_json, artist_id, event, ts FROM events"
            " WHERE account=? AND event IN ('play','finish','skip')",
            (self.account,),
        ):
            v = r["video_id"]
            if keep is not None and v not in keep:
                continue
            ev = r["event"]
            if ev in ("play", "finish"):
                last[v] = max(last.get(v, 0.0), r["ts"])
                hours.setdefault(v, collections.Counter())[time.localtime(r["ts"]).tm_hour] += 1
            arts = _row_artists(r)
            lead = norm(arts[0]) if arts else ""
            for k in {r["artist_id"], lead} - {None, ""}:
                artists.setdefault(k, collections.Counter())[ev] += 1
        return {"last": last, "hours": hours, "artists": artists}

    # Spotify/SoundCloud song -> its YouTube Music audio track. Shared by every account (it's catalog, not history).
    # A miss is cached too (track NULL), so a song YouTube Music doesn't have isn't searched for on every autoplay.
    XMATCH_TTL = 7 * 86400

    def xmatch_get(self, k: str, now: float | None = None) -> tuple[bool, dict | None]:
        """(known, track). known=False: never looked up, or the answer is older than a week."""
        row = self.db.execute("SELECT track, ts FROM xmatch WHERE key=?", (k,)).fetchone()
        if not row or (now or time.time()) - row["ts"] > self.XMATCH_TTL:
            return False, None
        return True, json.loads(row["track"]) if row["track"] else None

    def xmatch_put(self, k: str, track: dict | None, now: float | None = None) -> None:
        self.db.execute("INSERT OR REPLACE INTO xmatch (key, track, ts) VALUES (?, ?, ?)",
                        (k, json.dumps(track) if track else None, now or time.time()))
        self.db.commit()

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
            rows = self.db.execute(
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
        return {v for v, (e, _) in self._latest(("like", "unlike", "dislike")).items() if e == "dislike"}

    def recent_skips(self, days: float = 30, now: float | None = None) -> set[str]:
        """Songs whose most recent verdict is a skip within `days`: finishing or liking it later clears that."""
        since = (now or time.time()) - days * 86400
        return {v for v, (e, ts) in self._latest(("skip", "finish", "like")).items() if e == "skip" and ts >= since}

    def track_scores(self, owned: set[str] = frozenset(), now: float | None = None) -> dict[str, dict]:
        """video_id -> {score, track}. Finishes count, starts count a little, skips count against, all decaying
        with a 14-day half-life; a like adds 2 and a download you kept adds 1.5 (both without decay)."""
        now = now or time.time()
        out: dict[str, dict] = {}
        verdict: dict[str, str] = {}
        for r in self.db.execute("SELECT * FROM events WHERE account=? ORDER BY ts, rowid", (self.account,)):
            ev = r["event"]
            vid = r["video_id"]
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
        totals: dict[str, dict] = {}
        for e in self.track_scores(owned).values():
            if exclude and exclude(e["track"]):
                continue
            if e["score"] <= 0:
                continue
            for name in e["track"].get("artists") or []:
                a = totals.setdefault(artist_key(name), {"name": name, "artist_id": None, "score": 0.0})
                a["score"] += e["score"]
                if name == (e["track"].get("artists") or [None])[0]:
                    a["artist_id"] = a["artist_id"] or e["track"].get("artist_id")
        for a in self.followed_artists():  # artists you followed elsewhere count a little, like one liked song
            if exclude and exclude({"kind": "artist", "title": a["name"], "artists": [a["name"]],
                                    "artist_id": a["artist_id"]}):
                continue
            t = totals.setdefault(artist_key(a["name"]), {"name": a["name"], "artist_id": None, "score": 0.0})
            t["score"] += FOLLOW_SCORE
            t["artist_id"] = t["artist_id"] or a["artist_id"]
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
    STREAK_DAYS_MAX = 400     # a streak is counted over at most this many days (bounded read)
    RECENT_DAYS = 90          # "Recently played" looks this far back

    def profile_stats(self, now: float | None = None) -> dict:
        """This week's minutes and plays, and the run of days (server local time) with at least one play.

        Minutes are estimated from the event stream: a play lasts until the next play, finish or skip, at most the
        song's length (10 minutes when unknown) and at most 30 minutes."""
        now = now or time.time()
        rows = self.db.execute("SELECT ts, event, duration FROM events WHERE account=? AND ts>=? AND ts<=?"
                               " AND event IN ('play','finish','skip') ORDER BY ts, rowid",
                               (self.account, now - 7 * 86400, now)).fetchall()
        seconds, plays = 0.0, 0
        for i, r in enumerate(rows):
            if r["event"] != "play":
                continue
            plays += 1
            end = rows[i + 1]["ts"] if i + 1 < len(rows) else now
            seconds += max(0.0, min(end - r["ts"], r["duration"] or self.UNKNOWN_LENGTH, self.LONGEST_PLAY))
        days = {
            datetime.date.fromisoformat(r[0]).toordinal()
            for r in self.db.execute(
                "SELECT DISTINCT date(ts, 'unixepoch', 'localtime') FROM events"
                " WHERE account=? AND ts<=? AND ts>=? AND event IN ('play','finish')",
                (self.account, now, now - self.STREAK_DAYS_MAX * 86400),
            )
            if r[0]
        }
        day = datetime.date.fromtimestamp(now).toordinal()
        if day not in days:  # nothing yet today: yesterday's run still counts until the day ends
            day -= 1
        streak = 0
        while day in days:
            streak += 1
            day -= 1
        return {"minutes_week": round(seconds / 60), "streak_days": streak, "plays_week": plays}

    def _plays_since(self, since: float):
        return self.db.execute(
            "SELECT ts, video_id, title, artist, artists_json, album, album_id, artist_id, cover, duration FROM events"
            " WHERE account=? AND event='play' AND ts>=? ORDER BY ts, rowid",
            (self.account, since),
        )

    def top_artists_since(self, since: float, n: int = 5) -> list[dict]:
        """Lead artists by plays since `since`; a tie goes to the one played last."""
        out: dict[str, dict] = {}
        for r in self._plays_since(since):
            artists = _row_artists(r)
            name = artists[0] if len(artists) > 1 else (r["artist"] or "").split(",")[0].strip()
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
        """Songs by plays since `since`; a tie goes to the one played last."""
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
        top = sorted(out.values(), key=lambda s: (-s["plays"], -s["last"]))[:n]
        return [{k: v for k, v in s.items() if k != "last"} for s in top]

    def recent_songs(self, n: int = 5) -> list[dict]:
        """The last `n` different songs played, newest first, with when."""
        rows = self.db.execute(
            "SELECT ts, video_id, title, artist, artists_json, album, album_id, artist_id, cover, duration FROM ("
            " SELECT ts, rowid AS rid, video_id, title, artist, artists_json, album, album_id, artist_id, cover, duration,"
            " ROW_NUMBER() OVER (PARTITION BY video_id ORDER BY ts DESC, rowid DESC) AS rn"
            " FROM events WHERE account=? AND event='play' AND ts>=?"
            ") WHERE rn = 1 ORDER BY ts DESC, rid DESC LIMIT ?",
            (self.account, time.time() - self.RECENT_DAYS * 86400, n),
        )
        return [{**_event_track(r), "ts": r["ts"]} for r in rows]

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

    def display_name(self) -> str | None:
        row = self.db.execute("SELECT value FROM settings WHERE key=?", (f"profile:{self.account}",)).fetchone()
        return json.loads(row[0]).get("display_name") if row else None

    def set_display_name(self, name: str) -> None:
        self.db.execute("INSERT OR REPLACE INTO settings VALUES (?, ?)",
                        (f"profile:{self.account}", json.dumps({"display_name": name})))
        self.db.commit()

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

    # ---- visitor reporting ------------------------------------------------------------------
    def visitor_reporting(self) -> bool:
        """Whether the owner's public plays tune an anonymous YouTube Music visitor (on by default)."""
        row = self.db.execute("SELECT value FROM settings WHERE key='visitor_reporting'").fetchone()
        return bool(json.loads(row[0])) if row else True

    def set_visitor_reporting(self, enabled: bool) -> bool:
        if type(enabled) is not bool:
            raise ValueError("visitor_reporting must be a boolean")
        with self._write_tx() as db:
            db.execute("INSERT OR REPLACE INTO settings VALUES ('visitor_reporting', ?)", (json.dumps(enabled),))
        return enabled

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
        return [dict(r) for r in self.db.execute("SELECT id, kind, key, ref, label, created FROM private WHERE account=? ORDER BY id",
                                                 (self.account,))]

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
        self.db.commit()
        return cur.rowcount > 0


def _event_track(r) -> dict:
    """A song as the API sends it, from an events row."""
    return {"video_id": r["video_id"], "title": r["title"],
            "artists": _row_artists(r),
            "album": r["album"], "album_id": r["album_id"], "artist_id": r["artist_id"], "cover": r["cover"],
            "duration": int(r["duration"]) if r["duration"] else None}
