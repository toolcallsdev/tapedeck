"""Listening history that only its owner's password opens.

Each such account has one random key. It is on disk only wrapped: by the password (`account_keys`), by each signed-in
device's token (`session_keys`) and by a waiting pairing code (`pair_code_keys`). The database keeps hashes of tokens
and codes, so a copy of it opens nothing. A lost password is a lost history.

On disk an event is a row with event 'enc', time 0 and `enc_payload`; plays from another service's export are lists in
`sealed_plays`. For the person, `opened()` gives a small database in memory with the same tables as the one on disk,
so everything that reads history is written once and works for both.

How long things live in memory: a `Key` as long as the request that brought it, or the work that request started (a
feed being built, an import). An opened history is dropped `IDLE` seconds after it was last used.
"""
import contextlib
import hmac
import json
import logging
import secrets
import sqlite3
import threading
import time
from base64 import b64decode, b64encode
from collections import OrderedDict
from collections.abc import Iterator
from hashlib import sha256
from pathlib import Path

from . import crypto, discreet

logger = logging.getLogger("tapedeck")

IDLE = 600.0       # an opened history nobody used for this long is dropped from memory
PLAYS_A_ROW = 500  # plays from an export sealed together: fewer rows, and the count says less
CLEAN_AGAIN = 5.0  # while something still reads an old copy of the database, try again after this many seconds


class Locked(PermissionError):
    """This history is encrypted and the one asking brought no key."""

    def __init__(self):
        super().__init__("This listening history is encrypted. Sign in with your username and password to open it")


class WrongPassword(PermissionError):
    def __init__(self):
        super().__init__("That password isn't right")


class Refused(Exception):
    """Not now, or not without losing something: 409 with a sentence."""


class NeedsForget(Exception):
    """A new password for an encrypted account, from someone who can't open it: 409, and what the answer needs."""

    def __init__(self):
        super().__init__("Their listening history is encrypted with their password. Setting a new one erases that history"
                         " and their likes")


NOT_THE_SAME = "Your history did not read back the same after encrypting it, so nothing was changed"


class Key:
    """What opens one account's history. It never prints its secret and can't be pickled."""

    __slots__ = ("account", "dek", "key_id")

    def __init__(self, account: str, dek: bytes, key_id: str | None):
        self.account, self.dek, self.key_id = account, dek, key_id

    def __repr__(self) -> str:
        return f"<Key of {self.account}>"

    def __reduce__(self):
        raise TypeError("a history key stays in memory")


# ---- tables ----------------------------------------------------------------------------------------------------------
# account_keys, session_keys, pair_code_keys, events.enc_payload and what is in them are as the first version
# (13 December 2026) wrote them. `key_id` came later: it changes with the key and not with the password, so work that
# started before a reset can tell its key is an old one.
_TABLES = (
    ("CREATE TABLE IF NOT EXISTS account_keys (account TEXT PRIMARY KEY, salt BLOB NOT NULL, wrapped_dek BLOB NOT NULL,"
    " created REAL NOT NULL)"),
    "CREATE TABLE IF NOT EXISTS session_keys (token_sha256 TEXT PRIMARY KEY, dek_salt BLOB NOT NULL, wrapped_dek BLOB NOT NULL)",
    "CREATE TABLE IF NOT EXISTS pair_code_keys (code_sha256 TEXT PRIMARY KEY, dek_salt BLOB NOT NULL, wrapped_dek BLOB NOT NULL)",
    "CREATE TABLE IF NOT EXISTS sealed_plays (id INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL, enc_payload BLOB NOT NULL)",
    "CREATE INDEX IF NOT EXISTS sealed_plays_account ON sealed_plays(account)",
    # A session or code that goes, by any path, takes its key with it.
    ("CREATE TRIGGER IF NOT EXISTS session_key_gone AFTER DELETE ON sessions BEGIN"
    " DELETE FROM session_keys WHERE token_sha256=OLD.token_sha256; END"),
    ("CREATE TRIGGER IF NOT EXISTS pair_key_gone AFTER DELETE ON pair_codes BEGIN"
    " DELETE FROM pair_code_keys WHERE code_sha256=OLD.code_sha256; END"),
    # The last word: no code path, no request that began earlier and no older version writes a plain play here. ROLLBACK,
    # because 0.5.2 does not end a transaction whose write is refused: with ABORT it would keep everyone else from writing.
    ("CREATE TRIGGER IF NOT EXISTS events_stay_sealed BEFORE INSERT ON events WHEN NEW.enc_payload IS NULL"
    " AND EXISTS (SELECT 1 FROM account_keys WHERE account=NEW.account) BEGIN"
    " SELECT RAISE(ROLLBACK, 'this listening history is encrypted'); END"),
    ("CREATE TRIGGER IF NOT EXISTS plays_stay_sealed BEFORE INSERT ON outside_plays"
    " WHEN EXISTS (SELECT 1 FROM account_keys WHERE account=NEW.account) BEGIN"
    " SELECT RAISE(ROLLBACK, 'this listening history is encrypted'); END"),
)


def _columns(db: sqlite3.Connection, table: str) -> set[str]:
    return {r[1] for r in db.execute(f"PRAGMA table_info({table})")}


def prepare(db: sqlite3.Connection) -> None:
    """Make the tables, inside the store's own set-up transaction, once the store has made its own."""
    if not {"events", "sessions", "pair_codes", "outside_plays"} <= {r[0] for r in db.execute("SELECT name FROM sqlite_master")}:
        return
    if "enc_payload" not in _columns(db, "events"):
        db.execute("ALTER TABLE events ADD COLUMN enc_payload BLOB")
    for r in db.execute("SELECT name FROM sqlite_master WHERE name IN ('events_stay_sealed', 'plays_stay_sealed')"
                        " AND sql LIKE '%RAISE(ABORT%'").fetchall():
        db.execute(f"DROP TRIGGER {r[0]}")  # as 0.6.0 made it
    for sql in _TABLES:
        db.execute(sql)
    if "key_id" not in _columns(db, "account_keys"):
        db.execute("ALTER TABLE account_keys ADD COLUMN key_id TEXT")
        if db.execute("SELECT 1 FROM account_keys").fetchone():  # the first version left readable copies behind
            _drop_shared_caches(db)


def key_row(db: sqlite3.Connection, account: str) -> sqlite3.Row | None:
    return db.execute("SELECT salt, wrapped_dek, key_id FROM account_keys WHERE account=?", (account,)).fetchone()


# ---- the key ---------------------------------------------------------------------------------------------------------
def unlock(db: sqlite3.Connection, account: str, password: str) -> Key | None:
    """This account's key, from its password; None when its history isn't encrypted."""
    row = key_row(db, account)
    if row is None:
        return None
    try:
        kek = crypto.derive_password_kek(password, bytes(row["salt"]))
        return Key(account, crypto.unwrap_dek(kek, bytes(row["wrapped_dek"]), "password", account), row["key_id"])
    except crypto.InvalidTag:
        raise WrongPassword from None


def _wrap(account: str, dek: bytes, password: str) -> tuple[bytes, bytes]:
    salt = crypto.generate_salt()
    return salt, crypto.wrap_dek(crypto.derive_password_kek(password, salt), dek, "password", account)


@contextlib.contextmanager
def new_password(store, account: str, password: str, current: str | None = None, forget: bool = False) -> Iterator[None]:
    """Around the transaction that gives `account` a new password: afterwards that password opens its history, or
    neither changed. `current` is the password so far; without it the history has to be given up (`forget`): it is
    erased and starts again with a new key. Does nothing for an account that isn't encrypted."""
    row = key_row(store.db, account)
    if row is None:
        with store._write_tx() as db:
            yield
            if key_row(db, account) is not None:
                raise Refused("Encryption was turned on just now. Try again")
        return
    if forget:
        dek, key_id = crypto.generate_dek(), secrets.token_hex(8)
    elif current is not None:
        key = unlock(store.db, account, current)
        dek, key_id = key.dek, key.key_id
    else:
        raise NeedsForget
    salt, wrapped = _wrap(account, dek, password)
    with _shredding(store.db), store._write_tx() as db:
        yield
        if tuple(key_row(db, account) or ()) != tuple(row):
            raise Refused("The password was changed just now. Try again")
        if forget:
            for table in ("events", "sealed_plays", "outside_plays"):
                db.execute(f"DELETE FROM {table} WHERE account=?", (account,))
            db.execute("DELETE FROM import_items WHERE import_id IN (SELECT id FROM imports WHERE account=?)"
                       " AND substr(want, 1, ?)=?", (account, len(SEALED), SEALED))
        db.execute("UPDATE account_keys SET salt=?, wrapped_dek=?, created=?, key_id=? WHERE account=?",
                   (salt, wrapped, time.time(), key_id, account))
    close(store, account)
    empty_log(store)


_HOLDERS = {"session": ("session_keys", "token_sha256"), "pair": ("pair_code_keys", "code_sha256")}


def give(db: sqlite3.Connection, key: Key, holder: str, secret: str) -> None:
    """Let a device's token ("session") or a pairing code ("pair") open this history too."""
    salt = crypto.generate_salt()
    kek = crypto.derive_token_kek(secret, salt, holder, key.account)
    db.execute(f"INSERT OR REPLACE INTO {_HOLDERS[holder][0]} VALUES (?,?,?)",
               (_hash(secret), salt, crypto.wrap_dek(kek, key.dek, holder, key.account)))


def pass_on(db: sqlite3.Connection, account: str, key: Key | None, holder: str, secret: str) -> None:
    """Call where a session or a pairing code is made, in the same transaction: one of an encrypted account opens its
    history, or isn't made at all."""
    row = key_row(db, account)
    if row is None:
        return
    if key is None or key.account != account or key.key_id != row["key_id"]:
        raise Locked
    give(db, key, holder, secret)


def take(db: sqlite3.Connection, account: str, holder: str, secret: str) -> Key | None:
    """The key a token or code opens; None when it opens nothing."""
    table, column = _HOLDERS[holder]
    row = db.execute(f"SELECT k.dek_salt, k.wrapped_dek, a.key_id FROM {table} k JOIN account_keys a ON a.account=?"
                     f" WHERE k.{column}=?", (account, _hash(secret))).fetchone()
    if row is None:
        return None
    try:
        kek = crypto.derive_token_kek(secret, bytes(row["dek_salt"]), holder, account)
        return Key(account, crypto.unwrap_dek(kek, bytes(row["wrapped_dek"]), holder, account), row["key_id"])
    except crypto.InvalidTag:
        return None


def _hash(secret: str) -> str:
    return sha256(secret.encode()).hexdigest()


# ---- rows ------------------------------------------------------------------------------------------------------------
_EVENT = ("ts", "video_id", "title", "artist", "album", "album_id", "artist_id", "cover", "event", "duration", "imported",
          "artists_json", "via", "taste_excluded")
_PLAY = ("source", "ts", "title", "artist", "album", "ms", "spotify_id")  # the first four say which play it is
_BLANK = ("ts=0, video_id='', title=NULL, artist=NULL, album=NULL, album_id=NULL, artist_id=NULL, cover=NULL, event='enc',"
          " duration=NULL, imported=0, artists_json=NULL, via=NULL, taste_excluded=0")


def _event(row) -> dict:
    if isinstance(row, dict):
        out = {k: row.get(k) for k in _EVENT}
    else:
        keys = set(row.keys())
        out = {k: (row[k] if k in keys else None) for k in _EVENT}
    out["imported"] = int(bool(out["imported"]))
    out["taste_excluded"] = int(bool(out["taste_excluded"]))
    return out


def _event_values(e: dict) -> list:
    return _values([
        int(bool(e.get(k))) if k in ("imported", "taste_excluded") else e.get(k)
        for k in _EVENT
    ])


def fits(value) -> bool:
    """Whether a column can hold it. SQLite says so itself for a plain row; a sealed one is JSON, which holds anything."""
    return value is None or isinstance(value, (str, float)) or (isinstance(value, int) and -2**63 <= value < 2**63)


def _values(opened) -> list:
    """The values of an opened event or play for their columns. An earlier version sealed them as they were sent: what no
    column can hold (an album as an object) is left out, or the whole history could not be opened."""
    return [v if fits(v) else None for v in opened]


def put_event(db: sqlite3.Connection, key: Key, event: dict) -> None:
    db.execute(
        "INSERT INTO events (ts, video_id, event, account, imported, taste_excluded, enc_payload) VALUES (0,'','enc',?,0,0,?)",
        (key.account, crypto.encrypt_event(key.dek, key.account, _event(event))),
    )


def put_plays(db: sqlite3.Connection, key: Key, plays: list[tuple]) -> None:
    """`plays`: each the values of `_PLAY`, none of them already there."""
    for i in range(0, len(plays), PLAYS_A_ROW):
        blob = crypto.encrypt_event(key.dek, key.account, {"outside": plays[i:i + PLAYS_A_ROW]})
        db.execute("INSERT INTO sealed_plays (account, enc_payload) VALUES (?,?)", (key.account, blob))


SEALED = "sealed:"  # an import's liked song: this, and the payload in base64


def seal_text(key: Key, text: str) -> str:
    return SEALED + b64encode(crypto.encrypt_event(key.dek, key.account, {"want": text})).decode()


def open_text(key: Key, text: str) -> str:
    try:
        return crypto.decrypt_event(key.dek, key.account, b64decode(text.removeprefix(SEALED)))["want"]
    except crypto.InvalidTag:
        return "{}"  # damaged: one line of an import's summary, whose song is in the history or never was


class _Matches:
    """Songs of other services matched for people with an encrypted history: the memory-only twin of the `xmatch` table."""

    MOST = 5000

    def __init__(self):
        self._lock = threading.Lock()
        self._of: OrderedDict[tuple[Path, str], tuple[str | None, float]] = OrderedDict()

    def get(self, path: Path, k: str) -> tuple[str | None, float] | None:
        with self._lock:
            return self._of.get((path, k))

    def put(self, path: Path, k: str, track: str | None, ts: float) -> None:
        with self._lock:
            self._of[(path, k)] = (track, ts)
            while len(self._of) > self.MOST:
                self._of.popitem(last=False)


matches = _Matches()


# ---- turning it on ---------------------------------------------------------------------------------------------------
def _still(store, stamp: str | None) -> None:
    """Inside the transaction: the password that was checked is still the one that signs in. A key wrapped by any other
    would be lost. And no import is half way, reading and writing likes the way they were."""
    if store.login_stamp(store.account) != stamp:
        raise WrongPassword
    if store.importing():
        raise Refused("An import is running. Wait for it to finish, then try again")


def turn_on(store, password: str, stamp: str | None, keep: str | None = None) -> int:
    """Encrypt what this account has listened to, in one transaction: a crash leaves all of it plain or all of it
    sealed. `stamp` is store.login_stamp from before `password` was checked. The device using the token `keep` stays
    signed in. Returns how many others were signed out."""
    account = store.account
    salt, wrapped = _wrap(account, crypto.generate_dek(), password)
    with _shredding(store.db), store._write_tx() as db:
        if key_row(db, account) is not None:
            return 0
        _still(store, stamp)
        if keep and not db.execute("SELECT 1 FROM sessions WHERE token_sha256=? AND account=?", (_hash(keep), account)).fetchone():
            raise Refused("This device was signed out. Sign in again, then turn encryption on")
        db.execute("INSERT INTO account_keys (account, salt, wrapped_dek, created, key_id) VALUES (?,?,?,?,?)",
                   (account, salt, wrapped, time.time(), secrets.token_hex(8)))
        key = unlock(db, account, password)  # read back from the table: from here on only what is stored counts
        _seal_all(db, key)
        store._drop_old_token(db, account)
        ended = store.sign_out(account, keep=keep)
        if keep:
            give(db, key, "session", keep)
    discreet.follow(store.db)
    clean(store)
    return ended


def _seal_all(db: sqlite3.Connection, key: Key) -> None:
    """Seal every plain row of this account. Each is opened again and compared before the plain one goes."""
    plain = "account=? AND enc_payload IS NULL"
    for r in db.execute(f"SELECT rowid AS id, * FROM events WHERE {plain}", (key.account,)).fetchall():
        db.execute("UPDATE events SET enc_payload=? WHERE rowid=?", (crypto.encrypt_event(key.dek, key.account, _event(r)), r["id"]))
    for r in db.execute("SELECT * FROM events WHERE account=? AND event IS NOT 'enc' AND enc_payload IS NOT NULL", (key.account,)):
        if crypto.decrypt_event(key.dek, key.account, r["enc_payload"]) != _event(r):
            raise Refused(NOT_THE_SAME)
    db.execute(f"UPDATE events SET {_BLANK} WHERE account=? AND enc_payload IS NOT NULL AND event IS NOT 'enc'", (key.account,))
    plays = [tuple(r) for r in db.execute(f"SELECT {', '.join(_PLAY)} FROM outside_plays WHERE account=? ORDER BY ts, rowid", (key.account,))]
    put_plays(db, key, plays)
    back = [tuple(p) for r in db.execute("SELECT enc_payload FROM sealed_plays WHERE account=? ORDER BY id", (key.account,))
            for p in crypto.decrypt_event(key.dek, key.account, r[0])["outside"]]
    if back[len(back) - len(plays):] != plays:
        raise Refused(NOT_THE_SAME)
    db.execute("DELETE FROM outside_plays WHERE account=?", (key.account,))
    for r in db.execute("SELECT rowid AS id, want FROM import_items WHERE what='like' AND import_id IN"
                        " (SELECT id FROM imports WHERE account=?)", (key.account,)).fetchall():
        if not r["want"].startswith(SEALED):
            blob = seal_text(key, r["want"])
            if open_text(key, blob) != r["want"]:
                raise Refused(NOT_THE_SAME)
            db.execute("UPDATE import_items SET want=? WHERE rowid=?", (blob, r["id"]))
    _drop_jams(db, key.account)
    _drop_shared_caches(db)


def turn_off(store, password: str, stamp: str | None) -> None:
    """Put everything back in the open, in one transaction, and forget the key."""
    account, key = store.account, unlock(store.db, store.account, password)
    with _shredding(store.db), store._write_tx() as db:
        row = key_row(db, account)
        if row is None:
            return
        _still(store, stamp)
        if key is None or key.key_id != row["key_id"]:
            raise WrongPassword
        try:
            events = [(crypto.decrypt_event(key.dek, account, r["enc_payload"]), r["id"]) for r in db.execute(
                "SELECT rowid AS id, enc_payload FROM events WHERE account=? AND enc_payload IS NOT NULL", (account,))]
            plays = [p for r in db.execute("SELECT enc_payload FROM sealed_plays WHERE account=? ORDER BY id", (account,))
                     for p in crypto.decrypt_event(key.dek, account, r[0])["outside"]]
            wants = [(open_text(key, r["want"]), r["id"]) for r in db.execute(
                "SELECT rowid AS id, want FROM import_items WHERE import_id IN (SELECT id FROM imports WHERE account=?)"
                " AND substr(want, 1, ?)=?", (account, len(SEALED), SEALED))]
        except crypto.InvalidTag:  # without the key they would be gone for good
            raise Refused("Part of your history is damaged and can't be read, so it stays encrypted. Clear your listening"
                          " history first, then turn encryption off") from None
        db.execute("DELETE FROM session_keys WHERE token_sha256 IN (SELECT token_sha256 FROM sessions WHERE account=?)", (account,))
        db.execute("DELETE FROM pair_code_keys WHERE code_sha256 IN (SELECT code_sha256 FROM pair_codes WHERE account=?)", (account,))
        db.execute("DELETE FROM sealed_plays WHERE account=?", (account,))
        db.execute("DELETE FROM account_keys WHERE account=?", (account,))  # before the plays: the triggers refuse them until then
        db.executemany(f"UPDATE events SET {', '.join(f'{k}=?' for k in _EVENT)}, enc_payload=NULL WHERE rowid=?",
                       [(*_event_values(e), i) for e, i in events])
        db.executemany(f"INSERT OR IGNORE INTO outside_plays (account, {', '.join(_PLAY)}) VALUES (?,?,?,?,?,?,?,?)",
                       [(account, *_values(p)) for p in plays])
        db.executemany("UPDATE import_items SET want=? WHERE rowid=?", wants)
    discreet.follow(store.db)
    close(store)


def _drop_jams(db: sqlite3.Connection, account: str) -> None:
    """The stored queue of a jam this person is or was in. The jam itself goes on in memory."""
    if db.execute("SELECT 1 FROM sqlite_master WHERE name='social_jams'").fetchone():
        db.execute("DELETE FROM social_jams WHERE instr(data, ?)", (json.dumps(f"server:{account}"),))


def _drop_shared_caches(db: sqlite3.Connection) -> None:
    """Lookups kept for everyone, some of them about what this person plays; they fill again by themselves. And note
    that the file itself has to be cleaned."""
    if db.execute("SELECT 1 FROM sqlite_master WHERE name='sqlite_stat4'").fetchone():
        db.execute("DELETE FROM sqlite_stat4")  # some builds of SQLite keep sample rows of every index for its planner
    db.execute("DELETE FROM xmatch")
    db.execute("DELETE FROM outside_cache")
    db.execute("INSERT OR REPLACE INTO settings VALUES ('history_cleaning', '\"pending\"')")


_swept: set[tuple[Path, str, str | None]] = set()


def sweep(store, key: Key) -> None:
    """Seal what an encrypted account still has in the open: the first version left plays from an export as they were.
    Looked for once per key while the server runs, the first time that key is here."""
    this = (store._path, key.account, key.key_id)
    if this in _swept:
        return
    db = store.db
    discreet.follow(db)
    if db.execute("SELECT EXISTS (SELECT 1 FROM outside_plays WHERE account=?) OR EXISTS (SELECT 1 FROM events WHERE"
                  " account=? AND enc_payload IS NULL)", (key.account, key.account)).fetchone()[0]:
        try:
            with _shredding(db), store._write_tx() as db:
                _seal_all(db, key)
            clean(store)
        except Refused:  # their history opens as before, and this is tried again after a restart
            logger.warning("could not seal what an earlier version left readable")
    _swept.add(this)


# ---- what is left behind on disk -------------------------------------------------------------------------------------
@contextlib.contextmanager
def _shredding(db: sqlite3.Connection) -> Iterator[None]:
    """Overwrite what a change deletes, instead of only marking its place in the file as free."""
    was = db.execute("PRAGMA secure_delete").fetchone()[0]
    db.execute("PRAGMA secure_delete=ON")
    try:
        yield
    finally:
        db.execute(f"PRAGMA secure_delete={int(was)}")


@contextlib.contextmanager
def for_good(store, account: str) -> Iterator[None]:
    """Around the removal of an account: an encrypted one leaves no wrapped key behind in the file."""
    if key_row(store.db, account) is None:
        yield
        return
    with _shredding(store.db):
        yield
    close(store, account)
    empty_log(store)


@contextlib.contextmanager
def code_gone(store) -> Iterator[None]:
    """Around the end of pairing codes. A code has 60 random bits and no slow hash in front of it, so the key it wraps
    must not outlast it on disk."""
    if store.db.execute("SELECT 1 FROM pair_code_keys LIMIT 1").fetchone() is None:
        yield
        return
    with _shredding(store.db):
        yield
    empty_log(store)


def empty_log(store) -> None:
    """Move the write-ahead log into the database and cut it to nothing, so what was just overwritten isn't still in
    it. When someone is reading right now it is left for SQLite's own next checkpoint."""
    from .store import connect
    db = connect(store._path, pooled=False)
    try:
        db.execute("PRAGMA busy_timeout=2000")
        db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    except sqlite3.Error:
        logger.warning("could not empty the database's write-ahead log", exc_info=True)
    finally:
        db.close()


def clean_later(store) -> None:
    """At start: finish a cleaning a crash or a busy database put off, without holding up the server."""
    if store.db.execute("SELECT 1 FROM settings WHERE key='history_cleaning'").fetchone():
        _keep_cleaning(store)


def _keep_cleaning(store) -> None:
    def run():
        while store._path.exists() and not clean(store, again=False):
            time.sleep(CLEAN_AGAIN)
    threading.Thread(target=run, name="history-cleaning", daemon=True).start()


def clean(store, again: bool = True) -> bool:
    """Rewrite the database without the pages it has freed, empty its write-ahead log, and drop the pictures kept beside
    it and the owner's YouTube visitor, which show what was played. What is due is written down
    in the same transaction as the change that needs it, so a crash before or during this only delays it. `again`:
    when it can't be done now, keep trying in the background."""
    done = _clean(store._path)
    for at in [at for at in list(_opened) if at[0] == store._path]:  # SQLite may number the rows of `events` anew
        with _turn(at):
            _opened.pop(at, None)
    if not done and again:
        _keep_cleaning(store)
    return done


def _clean(path: Path) -> bool:
    from .store import connect
    db = connect(path, pooled=False)
    try:
        db.isolation_level = None
        db.execute("PRAGMA busy_timeout=5000")
        if not db.execute("SELECT 1 FROM settings WHERE key='history_cleaning'").fetchone():
            return True
        for picture in (path.parent / "covers").glob("*"):
            picture.unlink(missing_ok=True)
        if key_row(db, "owner") is not None:
            (path.parent / "visitor_id").unlink(missing_ok=True)
        db.execute("VACUUM")
        if db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone()[0]:
            return False  # someone still reads the old copy
        db.execute("DELETE FROM settings WHERE key='history_cleaning'")
        return True
    except (sqlite3.Error, OSError):
        logger.warning("could not clean the database after encrypting a listening history; trying again", exc_info=True)
        return False
    finally:
        db.close()


# ---- the opened history ----------------------------------------------------------------------------------------------
_OPEN_TABLES = (
    ("CREATE TABLE events (ts REAL, video_id TEXT, title TEXT, artist TEXT, album TEXT, album_id TEXT, artist_id TEXT,"
    " cover TEXT, event TEXT, account TEXT NOT NULL, duration REAL, imported INTEGER NOT NULL DEFAULT 0,"
    " artists_json TEXT, via TEXT, taste_excluded INTEGER NOT NULL DEFAULT 0)"),
    "CREATE INDEX events_account ON events(account, ts)",
    "CREATE INDEX events_account_event ON events(account, event, ts)",
    "CREATE INDEX events_account_vid_event ON events(account, video_id, event)",
    ("CREATE TABLE outside_plays (account TEXT NOT NULL, source TEXT NOT NULL, ts REAL NOT NULL, title TEXT NOT NULL,"
    " artist TEXT NOT NULL, album TEXT, ms INTEGER NOT NULL, spotify_id TEXT, UNIQUE(account, source, ts, title, artist))"),
    "CREATE INDEX outside_plays_ts ON outside_plays(account, ts)",
)


class Rows:
    """The answer to one query, already read: used like the cursor `Connection.execute` returns."""

    def __init__(self, rows: list[sqlite3.Row]):
        self._rows = iter(rows)

    def __iter__(self) -> Iterator[sqlite3.Row]:
        return self._rows

    def fetchone(self) -> sqlite3.Row | None:
        return next(self._rows, None)

    def fetchall(self) -> list[sqlite3.Row]:
        return list(self._rows)


class Heard:
    """A history in memory to read from, shared by every request of its person. Two threads that step through queries
    on one connection get each other's rows, so each query runs to its end before the next may start."""

    def __init__(self, db: sqlite3.Connection):
        self._db, self._lock = db, threading.Lock()

    def execute(self, sql: str, args=()) -> Rows:
        with self._lock:
            return Rows(self._db.execute(sql, args).fetchall())

    def add(self, sql: str, rows: list[tuple]) -> None:
        with self._lock:
            self._db.execute("BEGIN")
            self._db.executemany(sql, rows)
            self._db.execute("COMMIT")


def _memory() -> Heard:
    db = sqlite3.connect(":memory:", check_same_thread=False, isolation_level=None)
    db.row_factory = sqlite3.Row
    db.execute("PRAGMA temp_store=MEMORY")
    for sql in _OPEN_TABLES:
        db.execute(sql)
    return Heard(db)


class _Opened:
    """One account's history, decrypted. Kept in step with the disk: new rows are added, anything else rebuilds it."""

    def __init__(self, key: Key):
        self.db, self.digest = _memory(), sha256(key.dek).digest()
        self.events = self.plays = (0, 0)  # (rows, highest id) already in here
        self.damaged: list[int] = []  # rowids of events that did not decrypt
        self.used = time.monotonic()

    def follow(self, disk: sqlite3.Connection, key: Key) -> bool:
        """Bring this up to date. False when rows went: start again from nothing. All of it is one look at the disk, so
        a row removed meanwhile can't make the count and the rows disagree."""
        alone = not disk.in_transaction
        if alone:
            disk.execute("BEGIN")
        try:
            return self._follow(disk, key)
        finally:
            if alone and disk.in_transaction:
                disk.execute("COMMIT")

    def _follow(self, disk: sqlite3.Connection, key: Key) -> bool:
        for table, column, seen, load in (("events", "rowid", self.events, self._add_events),
                                          ("sealed_plays", "id", self.plays, self._add_plays)):
            now = tuple(disk.execute(f"SELECT COUNT(*), COALESCE(MAX({column}), 0) FROM {table} WHERE account=?",
                                     (key.account,)).fetchone())
            if now == seen:
                continue
            new = disk.execute(f"SELECT {column} AS id, * FROM {table} WHERE account=? AND {column}>? AND {column}<=? ORDER BY 1",
                               (key.account, seen[1], now[1])).fetchall()
            if seen[0] + len(new) != now[0]:
                return False
            load(key, new)
            if table == "events":
                self.events = now
            else:
                self.plays = now
        return True

    def _add_events(self, key: Key, rows: list[sqlite3.Row]) -> None:
        marks = ",".join("?" * (len(_EVENT) + 2))
        self.db.add(f"INSERT INTO events (rowid, account, {', '.join(_EVENT)}) VALUES ({marks})",
                   [(r["id"], key.account, *_event_values(e)) for r in rows if (e := self._read(key, r))])

    def _add_plays(self, key: Key, rows: list[sqlite3.Row]) -> None:
        self.db.add(f"INSERT OR IGNORE INTO outside_plays (account, {', '.join(_PLAY)}) VALUES (?,?,?,?,?,?,?,?)",
                   [(key.account, *_values(p)) for r in rows for p in (self._read(key, r) or {}).get("outside", ())])

    def _read(self, key: Key, r: sqlite3.Row) -> dict | None:
        if r["enc_payload"] is None:
            return _event(r)
        try:
            return crypto.decrypt_event(key.dek, key.account, r["enc_payload"])
        except (crypto.InvalidTag, ValueError):  # one damaged row must not take the rest of a history with it
            if "video_id" in r.keys():  # noqa: SIM118 - a Row is not a dict
                self.damaged.append(r["id"])
            return None


_opened: dict[tuple[Path, str], _Opened] = {}
_opened_lock = threading.Lock()  # for the tables here; never held while a history is read
_opening: dict[tuple[Path, str], threading.Lock] = {}
_nothing: Heard | None = None


def nothing() -> Heard:
    """The history as someone without its key sees it: empty."""
    global _nothing
    with _opened_lock:
        if _nothing is None:
            _nothing = _memory()
        return _nothing


def _turn(at: tuple[Path, str]) -> threading.Lock:
    """One at a time per account. Never wait for the database's write lock while holding this."""
    with _opened_lock:
        return _opening.setdefault(at, threading.Lock())


def close(store, account: str | None = None) -> None:
    """Drop an account's opened history (this store's own, unless said): rows went, or its key did."""
    at = (store._path, account or store.account)
    with _turn(at):
        _opened.pop(at, None)


def signed_out(store, feeds) -> None:
    """Call after devices of this store's account were signed out: with the last one gone, its opened history and the feeds built
    from it go too, and a feed still waiting to be built, which would open it again."""
    if store.encrypted and not store.session_count():
        feeds.forget(store.account)
        close(store)


def damaged(store) -> list[int]:
    """Rows of this account's history that can't be read. Call after reading store.heard."""
    at = (store._path, store.account)
    with _turn(at):
        view = _opened.get(at)
        return list(view.damaged) if view else []


def opened(path: Path, disk: sqlite3.Connection, key: Key) -> Heard:
    """This account's history in memory, with `events` and `outside_plays` as the database would have them. It is kept
    for the next one to ask only while a device is signed in: work still under way after the last sign-out reads its own
    copy, which goes when that work ends."""
    at = (path, key.account)
    with _turn(at):
        view = _opened.pop(at, None)  # back in its place once it is whole
        if view is None or not hmac.compare_digest(view.digest, sha256(key.dek).digest()) or not view.follow(disk, key):
            view = _Opened(key)
            view.follow(disk, key)
        view.used = time.monotonic()
        if disk.execute("SELECT 1 FROM sessions WHERE account=? LIMIT 1", (key.account,)).fetchone():
            _opened[at] = view
        _drop_when_idle()
        return view.db


_dropper: threading.Timer | None = None


def _drop_when_idle(ran_out: bool = False) -> None:
    """One timer for all opened histories: it lets go of the idle ones and runs again while any is left. Nothing is
    closed: a request may still be reading, and the last one to let go frees it."""
    global _dropper
    with _opened_lock:
        if ran_out:
            _dropper = None
            for at, view in list(_opened.items()):
                if time.monotonic() - view.used >= IDLE:
                    _opened.pop(at, None)
        if _opened and _dropper is None:
            oldest = min((view.used for view in list(_opened.values())), default=time.monotonic())
            _dropper = threading.Timer(max(0.0, oldest + IDLE - time.monotonic()) + 0.01, _drop_when_idle, args=(True,))
            _dropper.daemon = True
            _dropper.start()
