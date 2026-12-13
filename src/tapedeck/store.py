"""What tapedeck remembers besides downloaded files: your listening events and your privacy rules.

Everything stays in the local SQLite file. Nothing here is ever sent anywhere.
"""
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
from pathlib import Path

from . import config
from .privacy import key

EVENTS = ("play", "finish", "skip", "like", "unlike", "dislike")
WEIGHT = {"play": 0.3, "finish": 1.0, "skip": -1.0}
HALF_LIFE_DAYS = 14.0
RULE_KINDS = ("song", "artist", "album")
FOLLOW_SCORE = 1.0  # an artist you followed on another service, in your top artists


def connect(path: Path | None = None) -> sqlite3.Connection:
    """One short-lived connection per Deck (per request). A request may hop from the event loop to a worker
    thread, but never uses its connection from two threads at once, so cross-thread use is safe."""
    db = sqlite3.connect(path or config.data_dir() / "tapedeck.db", timeout=10, check_same_thread=False)
    db.row_factory = sqlite3.Row
    db.execute("PRAGMA journal_mode=WAL")
    db.execute("PRAGMA synchronous=NORMAL")
    db.execute("PRAGMA temp_store=MEMORY")
    db.execute("PRAGMA cache_size=-16000")
    db.execute("PRAGMA mmap_size=134217728")
    db.execute("PRAGMA busy_timeout=10000")
    return db


def _db_key(path: Path) -> tuple[Path, int, int]:
    resolved = path.resolve()
    try:
        st = os.stat(resolved)
        return (resolved, st.st_dev, st.st_ino)
    except OSError:
        return (resolved, 0, 0)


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
ACCOUNT_NAME = re.compile(r"^[a-z0-9][a-z0-9_-]{0,31}$")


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
        self._path = (path or config.data_dir() / "tapedeck.db").resolve()
        self.db = connect(self._path)
        self.account = account
        key = _db_key(self._path)
        if key not in _STORE_INITED:
            with _STORE_LOCK:
                key = _db_key(self._path)
                if key not in _STORE_INITED:
                    self.db.executescript("""
                    CREATE TABLE IF NOT EXISTS events (ts REAL, video_id TEXT, title TEXT, artist TEXT, album TEXT,
                                                       album_id TEXT, artist_id TEXT, cover TEXT, event TEXT,
                                                       account TEXT NOT NULL DEFAULT 'owner');
                    CREATE INDEX IF NOT EXISTS events_vid ON events(video_id);
                    CREATE TABLE IF NOT EXISTS private (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT, key TEXT,
                                                        ref TEXT, label TEXT, created REAL,
                                                        account TEXT NOT NULL DEFAULT 'owner', UNIQUE(account, kind, key));
                    CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT);
                    CREATE TABLE IF NOT EXISTS accounts (name TEXT PRIMARY KEY, token_sha256 TEXT UNIQUE NOT NULL, created REAL);
                    CREATE TABLE IF NOT EXISTS logins (username TEXT PRIMARY KEY, account TEXT UNIQUE NOT NULL,
                                                       pw TEXT NOT NULL, created REAL);
                    CREATE TABLE IF NOT EXISTS sessions (token_sha256 TEXT PRIMARY KEY, account TEXT NOT NULL, created REAL);
                    CREATE TABLE IF NOT EXISTS pair_codes (code_sha256 TEXT PRIMARY KEY, account TEXT NOT NULL, expires REAL NOT NULL);
                    CREATE TABLE IF NOT EXISTS playlist_items (id INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL,
                                                               playlist_id TEXT NOT NULL, slot REAL NOT NULL, video_id TEXT NOT NULL,
                                                               track TEXT NOT NULL, added REAL);
                    CREATE INDEX IF NOT EXISTS playlist_items_pid ON playlist_items(account, playlist_id);
                    CREATE TABLE IF NOT EXISTS playlists (id TEXT PRIMARY KEY, account TEXT NOT NULL, name TEXT NOT NULL,
                                                          source TEXT, source_url TEXT, state TEXT NOT NULL DEFAULT 'ready',
                                                          missed TEXT, created REAL, updated REAL);
                    CREATE INDEX IF NOT EXISTS playlists_account ON playlists(account);
                    CREATE TABLE IF NOT EXISTS xmatch (key TEXT PRIMARY KEY, track TEXT, ts REAL);
                    CREATE TABLE IF NOT EXISTS imports (id INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL,
                                                        service TEXT NOT NULL, state TEXT NOT NULL, error TEXT,
                                                        created REAL, updated REAL);
                    CREATE TABLE IF NOT EXISTS import_items (import_id INTEGER NOT NULL, seq INTEGER NOT NULL,
                                                             what TEXT NOT NULL, target TEXT, want TEXT NOT NULL,
                                                             state TEXT NOT NULL DEFAULT 'pending', added INTEGER,
                                                             PRIMARY KEY (import_id, seq));
                    CREATE TABLE IF NOT EXISTS followed (account TEXT NOT NULL, key TEXT NOT NULL, name TEXT NOT NULL,
                                                         artist_id TEXT, source TEXT, added REAL, PRIMARY KEY (account, key));
                    CREATE TABLE IF NOT EXISTS picks (account TEXT NOT NULL, artist_id TEXT NOT NULL, name TEXT NOT NULL,
                                                      cover TEXT, ts REAL, PRIMARY KEY (account, artist_id));
                    """)
                    self._migrate()
                    _STORE_INITED.add(_db_key(self._path))

    def close(self) -> None:
        self.db.close()

    def _migrate(self) -> None:
        """0.2.0 databases had no accounts: their events and rules become the owner's."""
        cols = {r[1] for r in self.db.execute("PRAGMA table_info(events)")}
        if "account" not in cols:
            self.db.execute("ALTER TABLE events ADD COLUMN account TEXT NOT NULL DEFAULT 'owner'")
        if "duration" not in cols:  # song length in seconds, for the recap's minutes; older events stay NULL
            self.db.execute("ALTER TABLE events ADD COLUMN duration REAL")
        if "imported" not in cols:  # a like brought over from another service: taste, but not listening history
            self.db.execute("ALTER TABLE events ADD COLUMN imported INTEGER NOT NULL DEFAULT 0")
        cols = {r[1] for r in self.db.execute("PRAGMA table_info(private)")}
        if "account" not in cols:  # UNIQUE(kind, key) must become per account: rebuild the table
            # one transaction: a crash midway leaves the old table intact, and a stray private_new is cleared
            self.db.executescript("""
                BEGIN IMMEDIATE;
                DROP TABLE IF EXISTS private_new;
                CREATE TABLE private_new (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT, key TEXT, ref TEXT,
                                          label TEXT, created REAL, account TEXT NOT NULL DEFAULT 'owner',
                                          UNIQUE(account, kind, key));
                INSERT INTO private_new (id, kind, key, ref, label, created, account)
                    SELECT id, kind, key, ref, label, created, 'owner' FROM private;
                DROP TABLE private;
                ALTER TABLE private_new RENAME TO private;
                COMMIT;
            """)
        self.db.execute("CREATE INDEX IF NOT EXISTS events_account ON events(account, ts)")
        self.db.execute("CREATE INDEX IF NOT EXISTS events_account_event ON events(account, event, ts)")
        self.db.commit()

    # ---- accounts ---------------------------------------------------------------------------
    def add_account(self, name: str) -> str:
        """Create a person and return their token. Only its SHA-256 is stored; the token is shown once."""
        if not isinstance(name, str) or not ACCOUNT_NAME.match(name):
            raise ValueError("account names are 1-32 lowercase letters, digits, - or _")
        if name in (OWNER, "agent"):
            raise ValueError(f'"{name}" is reserved (the env tokens use it)')
        if self.db.execute("SELECT 1 FROM accounts WHERE name=?", (name,)).fetchone():
            raise ValueError(f"account {name!r} already exists")
        token = secrets.token_urlsafe(24)
        self.db.execute("INSERT INTO accounts VALUES (?,?,?)", (name, _hash(token), time.time()))
        self.db.commit()
        return token

    def account_for_token(self, token: str) -> str | None:
        """A person's legacy account token, or a sign-in session (any account, the owner included)."""
        if not token:
            return None
        # No cache: `tapedeck account remove/password` changes logins from another process, and the indexed lookup
        # costs ~26 us (a cache saved ~5 us, measured 2026-12-08).
        h = _hash(token)
        row = self.db.execute("SELECT name FROM accounts WHERE token_sha256=?", (h,)).fetchone()
        name = row[0] if row else None
        if not name:
            row = self.db.execute("SELECT account FROM sessions WHERE token_sha256=?", (h,)).fetchone()
            name = row[0] if row else None
        return name

    def accounts(self) -> list[dict]:
        return [dict(r) for r in self.db.execute(
            "SELECT a.name, a.created, l.username FROM accounts a LEFT JOIN logins l ON l.account=a.name ORDER BY a.name")]

    def remove_account(self, name: str) -> bool:
        """Revokes the token, the login and every signed-in device. Their listening history stays."""
        cur = self.db.execute("DELETE FROM accounts WHERE name=?", (name,))
        self.db.execute("DELETE FROM logins WHERE account=?", (name,))
        self.db.execute("DELETE FROM sessions WHERE account=?", (name,))
        self.db.execute("DELETE FROM pair_codes WHERE account=?", (name,))
        self.db.execute("DELETE FROM settings WHERE key=?", (f"backrooms:{name}",))
        self.db.commit()
        return cur.rowcount > 0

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
        taken = self.db.execute("SELECT account FROM logins WHERE username=?", (username,)).fetchone()
        if taken and taken[0] != account:
            raise ValueError(f"username {username!r} is taken")
        with self.db:
            self.db.execute("DELETE FROM logins WHERE account=?", (account,))
            self.db.execute("INSERT INTO logins VALUES (?,?,?,?)", (username, account, hash_password(password), time.time()))
            self.db.execute("DELETE FROM sessions WHERE account=?", (account,))
            self.db.execute("DELETE FROM pair_codes WHERE account=?", (account,))  # nor may a waiting QR code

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
        self.db.execute("DELETE FROM pair_codes WHERE account=? OR expires<=?", (account, now))
        self.db.execute("INSERT INTO pair_codes VALUES (?,?,?)", (_hash(code), account, expires))
        self.db.commit()

    def claim_pair_code(self, code: str, now: float) -> str | None:
        """The account behind a live code, used up on the spot; None for a wrong, used or expired code.
        The DELETE decides: of two claims racing for one code, only the one that removed the row wins."""
        h = _hash(code)
        row = self.db.execute("SELECT account, expires FROM pair_codes WHERE code_sha256=?", (h,)).fetchone()
        if not row:
            return None
        cur = self.db.execute("DELETE FROM pair_codes WHERE code_sha256=?", (h,))
        self.db.commit()
        return row[0] if cur.rowcount == 1 and now < row[1] else None

    # ---- streamed songs inside Navidrome playlists -------------------------------------------
    # A Navidrome playlist stays the source of truth; its streamed (not downloaded) songs live here with the position
    # (slot) they were added at in the mixed list. Owner choice 2026-11-04: "Navidrome + streamed entries".
    def playlist_items(self, playlist_id: str) -> list[dict]:
        rows = self.db.execute("SELECT id, slot, track, added FROM playlist_items WHERE account=? AND playlist_id=?"
                               " ORDER BY slot, id", (self.account, playlist_id))
        return [{"id": r["id"], "slot": r["slot"], "added": r["added"], "track": json.loads(r["track"])} for r in rows]

    def add_playlist_item(self, playlist_id: str, track: dict, slot: float) -> int:
        cur = self.db.execute("INSERT INTO playlist_items (account, playlist_id, slot, video_id, track, added)"
                              " VALUES (?,?,?,?,?,?)",
                              (self.account, playlist_id, float(slot), track["video_id"], json.dumps(track), time.time()))
        self.db.commit()
        return cur.lastrowid

    def remove_playlist_item(self, playlist_id: str, item_id: int) -> bool:
        cur = self.db.execute("DELETE FROM playlist_items WHERE account=? AND playlist_id=? AND id=?",
                              (self.account, playlist_id, item_id))
        self.db.commit()
        return cur.rowcount > 0

    def move_playlist_item(self, playlist_id: str, item_id: int, slot: float) -> bool:
        cur = self.db.execute("UPDATE playlist_items SET slot=? WHERE account=? AND playlist_id=? AND id=?",
                              (float(slot), self.account, playlist_id, item_id))
        self.db.commit()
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

    def playlists(self) -> list[dict]:
        rows = self.db.execute(
            "SELECT p.id, p.name, p.source, p.state, p.created, p.updated,"
            " (SELECT COUNT(*) FROM playlist_items i WHERE i.account=p.account AND i.playlist_id=p.id) AS count"
            " FROM playlists p WHERE p.account=? ORDER BY p.updated DESC", (self.account,))
        return [dict(r) for r in rows]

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
        with self.db:  # the playlist and its songs go together, or not at all
            cur = self.db.execute("DELETE FROM playlists WHERE account=? AND id=?", (self.account, pid))
            if cur.rowcount:
                self.db.execute("DELETE FROM playlist_items WHERE account=? AND playlist_id=?", (self.account, pid))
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
        with self.db:
            if not self.db.execute("SELECT 1 FROM playlists WHERE account=? AND id=?", (self.account, pid)).fetchone():
                raise LookupError("no such playlist")
            top =self.db.execute("SELECT COALESCE(MAX(slot), 0) FROM playlist_items WHERE account=? AND playlist_id=?",
                                  (self.account, pid)).fetchone()[0]
            now = time.time()
            self.db.executemany(
                "INSERT INTO playlist_items (account, playlist_id, slot, video_id, track, added) VALUES (?,?,?,?,?,?)",
                [(self.account, pid, top + n, t["video_id"], json.dumps(t), now) for n, t in enumerate(tracks, 1)])
            self.db.execute("UPDATE playlists SET updated=? WHERE account=? AND id=?", (now, self.account, pid))
        return len(tracks)

    # ---- bringing a whole library over from another service (exports.py, bulk.py) -------------
    # One import is a list of songs, likes and artists to match, kept here so a server restart resumes where it
    # stopped. Each matched song is written in the same transaction that marks it done, so nothing lands twice.
    def start_import(self, service: str, playlists: list[tuple[str, str, list[dict]]], likes: list[dict],
                     artists: list[dict]) -> int:
        """playlists: (source key, name, songs). A playlist imported before from the same service and key is reused,
        so importing the same export again only adds what is new."""
        now = time.time()
        if self.db.in_transaction:
            self.db.commit()
        self.db.execute("BEGIN IMMEDIATE")  # the running-import check and the insert can't interleave with another
        with self.db:
            if self.db.execute("SELECT 1 FROM imports WHERE account=? AND state='matching'", (self.account,)).fetchone():
                raise ImportRunning("An import is already running. Wait for it to finish, then try again.")
            cur = self.db.execute("INSERT INTO imports (account, service, state, created, updated) VALUES (?,?,?,?,?)",
                                  (self.account, service, "matching", now, now))
            iid = cur.lastrowid
            # Only the latest import's work list is kept (its summary is what the page shows); older finished ones
            # go, so importing again and again doesn't grow the database without end.
            self.db.execute("DELETE FROM import_items WHERE import_id IN (SELECT id FROM imports WHERE account=? AND"
                            " id<? AND state!='matching')", (self.account, iid))
            rows, seq = [], 0
            for key_, name, songs in playlists:
                url = f"export:{service}:{key_}"
                found = self.db.execute("SELECT id FROM playlists WHERE account=? AND source_url=?",
                                        (self.account, url)).fetchone()
                if found:
                    pid = found[0]
                    self.db.execute("UPDATE playlists SET state='importing', updated=? WHERE id=?", (now, pid))
                else:
                    pid = "td-" + secrets.token_hex(6)
                    self.db.execute("INSERT INTO playlists (id, account, name, source, source_url, state, created, updated)"
                                    " VALUES (?,?,?,?,?,?,?,?)", (pid, self.account, name, service, url, "importing", now, now))
                for t in songs:
                    seq += 1
                    rows.append((iid, seq, "song", pid, json.dumps(t)))
            for what, items in (("like", likes), ("artist", artists)):
                for t in items:
                    seq += 1
                    rows.append((iid, seq, what, None, json.dumps(t)))
            self.db.executemany("INSERT INTO import_items (import_id, seq, what, target, want) VALUES (?,?,?,?,?)", rows)
        return iid

    def importing(self) -> int | None:
        row = self.db.execute("SELECT id FROM imports WHERE account=? AND state='matching' ORDER BY id DESC LIMIT 1",
                              (self.account,)).fetchone()
        return row[0] if row else None

    @staticmethod
    def unfinished_imports(path: Path | None = None) -> list[tuple[int, str]]:
        """(import id, account) of every import a stopped server left half done."""
        db = connect(path)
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
        with self.db:
            for item, hit in done:
                added = 0
                if hit and item["what"] == "song":
                    pid = item["target"]
                    # a playlist deleted while its import runs gets no more songs (they'd be rows nothing shows)
                    if self.db.execute("SELECT 1 FROM playlists WHERE account=? AND id=?", (self.account, pid)).fetchone() \
                            and not self.db.execute("SELECT 1 FROM playlist_items WHERE account=? AND playlist_id=? AND"
                                                    " video_id=?", (self.account, pid, hit["video_id"])).fetchone():
                        top = self.db.execute("SELECT COALESCE(MAX(slot), 0) FROM playlist_items WHERE account=? AND"
                                              " playlist_id=?", (self.account, pid)).fetchone()[0]
                        self.db.execute("INSERT INTO playlist_items (account, playlist_id, slot, video_id, track, added)"
                                        " VALUES (?,?,?,?,?,?)",
                                        (self.account, pid, top + 1, hit["video_id"], json.dumps(hit), now))
                        added = 1
                elif hit and item["what"] == "like":
                    if not self.db.execute("SELECT 1 FROM events WHERE account=? AND video_id=? AND event IN"
                                           " ('like','unlike','dislike')", (self.account, hit["video_id"])).fetchone():
                        arts = hit.get("artists") or []
                        self.db.execute(
                            "INSERT INTO events (ts, video_id, title, artist, album, album_id, artist_id, cover, event,"
                            " account, imported) VALUES (?,?,?,?,?,?,?,?,?,?,1)",
                            (now, hit["video_id"], hit.get("title"), ", ".join(arts), hit.get("album"), hit.get("album_id"),
                             hit.get("artist_id"), hit.get("cover"), "like", self.account))
                        added = 1
                elif hit and item["what"] == "artist":
                    cur = self.db.execute("INSERT OR IGNORE INTO followed (account, key, name, artist_id, source, added)"
                                          " VALUES (?,?,?,?,?,?)", (self.account, artist_key(hit["name"]), hit["name"],
                                                                    hit.get("artist_id"), "import", now))
                    added = cur.rowcount
                state = "hit" if hit else "unchecked" if item.get("unchecked") else "miss"
                self.db.execute("UPDATE import_items SET state=?, added=? WHERE import_id=? AND seq=?",
                                (state, added, iid, item["seq"]))
            self.db.execute("UPDATE imports SET updated=? WHERE id=?", (now, iid))

    def finish_import(self, iid: int, state: str = "done", error: str | None = None) -> None:
        """Close the import and its playlists: each lists the songs it couldn't match."""
        now = time.time()
        with self.db:
            for (pid,) in self.db.execute("SELECT DISTINCT target FROM import_items WHERE import_id=? AND what='song'",
                                          (iid,)).fetchall():
                missed = [_label(json.loads(r[0]), r[1]) for r in self.db.execute(
                    "SELECT want, state FROM import_items WHERE import_id=? AND target=? AND state IN ('miss','unchecked')"
                    " ORDER BY seq", (iid, pid))]
                unsettled = self.db.execute("SELECT 1 FROM import_items WHERE import_id=? AND target=? AND"
                                            " state='pending'", (iid, pid)).fetchone()
                self.db.execute("UPDATE playlists SET state=?, missed=?, updated=? WHERE account=? AND id=?",
                                ("failed" if unsettled else "ready", json.dumps(missed) if missed else None, now,
                                 self.account, pid))
            self.db.execute("UPDATE imports SET state=?, error=?, updated=? WHERE id=?", (state, error, now, iid))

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
        arts = track.get("artists") or []
        artist = ", ".join(arts) if isinstance(arts, list) else str(arts)
        duration = track.get("duration")
        ok = isinstance(duration, (int, float)) and not isinstance(duration, bool) and 0 < duration < 86400
        duration = float(duration) if ok else None  # a JSON true is not a length
        self.db.execute("INSERT INTO events (ts, video_id, title, artist, album, album_id, artist_id, cover, event, account,"
                        " duration) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
                        (ts or time.time(), track["video_id"], track.get("title"), artist or track.get("artist"),
                         track.get("album"), track.get("album_id"), track.get("artist_id"), track.get("cover"), event,
                         self.account, duration))
        self.db.commit()

    def history(self, n: int) -> list[dict]:
        return [dict(r) for r in self.db.execute(
            "SELECT rowid AS id, ts, video_id, title, artist, album, album_id, artist_id, cover, event FROM events"
            " WHERE account=? AND NOT imported ORDER BY ts DESC LIMIT ?", (self.account, n))]

    LISTENING = ("play", "finish", "skip")  # likes and dislikes are opinions, not history: clearing keeps them

    def delete_history(self, entry_id: int | None = None) -> int:
        """Remove one entry (any kind, by id) or, with no id, all of this account's listening history."""
        if entry_id is not None:
            cur = self.db.execute("DELETE FROM events WHERE account=? AND rowid=?", (self.account, entry_id))
        else:
            cur = self.db.execute(f"DELETE FROM events WHERE account=? AND event IN ({','.join('?' * len(self.LISTENING))})",
                                  (self.account, *self.LISTENING))
        self.db.commit()
        return cur.rowcount

    def recently_played(self, n: int = 50) -> set[str]:
        return {r[0] for r in self.db.execute(
            "SELECT video_id FROM events WHERE account=? AND event IN ('play','finish') ORDER BY ts DESC LIMIT ?",
            (self.account, n))}

    def count_events(self, events: tuple[str, ...] | None = None) -> int:
        if events is None:
            return self.db.execute("SELECT COUNT(*) FROM events WHERE account=?", (self.account,)).fetchone()[0]
        marks = ",".join("?" * len(events))
        return self.db.execute(f"SELECT COUNT(*) FROM events WHERE account=? AND event IN ({marks})",
                               (self.account, *events)).fetchone()[0]

    def _latest(self, events: tuple[str, ...]) -> dict[str, tuple[str, float]]:
        """video_id -> (latest event among `events`, its time). The latest opinion wins."""
        out: dict[str, tuple[str, float]] = {}
        marks = ",".join("?" * len(events))
        for r in self.db.execute(f"SELECT video_id, event, ts FROM events WHERE account=? AND event IN ({marks}) ORDER BY ts",
                                 (self.account, *events)):
            out[r["video_id"]] = (r["event"], r["ts"])
        return out

    def liked(self) -> set[str]:
        return {v for v, (e, _) in self._latest(("like", "unlike", "dislike")).items() if e == "like"}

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

    def titles(self, ids) -> list[dict]:
        """Title and artists last recorded for these songs (any event), to recognise other uploads of them."""
        ids = [v for v in ids if v]
        out = []
        for i in range(0, len(ids), 500):
            chunk = ids[i:i + 500]
            rows = self.db.execute(
                f"SELECT video_id, title, artist FROM events WHERE account=? AND video_id IN ({','.join('?' * len(chunk))})"
                " AND title IS NOT NULL GROUP BY video_id", (self.account, *chunk))
            out += [{"video_id": r["video_id"], "title": r["title"], "artists": (r["artist"] or "").split(", ")}
                    for r in rows]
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
        for r in self.db.execute("SELECT * FROM events WHERE account=? ORDER BY ts", (self.account,)):
            ev = r["event"]
            vid = r["video_id"]
            if ev in ("like", "unlike", "dislike"):
                verdict[vid] = ev
            w = WEIGHT.get(ev)
            entry = out.setdefault(vid, {"score": 0.0, "track": {}})
            entry["track"] = {"video_id": vid, "title": r["title"],
                              "artists": [a.strip() for a in (r["artist"] or "").split(",") if a.strip()],
                              "album": r["album"], "album_id": r["album_id"], "artist_id": r["artist_id"],
                              "cover": r["cover"]}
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
        with self.db:
            self.db.execute("DELETE FROM picks WHERE account=?", (self.account,))
            self.db.executemany("INSERT OR IGNORE INTO picks (account, artist_id, name, cover, ts) VALUES (?,?,?,?,?)",
                                [(self.account, a["artist_id"], a["name"], a.get("cover"), now + n / 1000)
                                 for n, a in enumerate(artists)])
        return len(artists)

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
                               " AND event IN ('play','finish','skip') ORDER BY ts",
                               (self.account, now - 7 * 86400, now)).fetchall()
        seconds, plays = 0.0, 0
        for i, r in enumerate(rows):
            if r["event"] != "play":
                continue
            plays += 1
            end = rows[i + 1]["ts"] if i + 1 < len(rows) else now
            seconds += max(0.0, min(end - r["ts"], r["duration"] or self.UNKNOWN_LENGTH, self.LONGEST_PLAY))
        days = {datetime.date.fromtimestamp(r[0]).toordinal() for r in self.db.execute(
            "SELECT ts FROM events WHERE account=? AND ts<=? AND ts>=? AND event IN ('play','finish')",
            (self.account, now, now - self.STREAK_DAYS_MAX * 86400))}
        day = datetime.date.fromtimestamp(now).toordinal()
        if day not in days:  # nothing yet today: yesterday's run still counts until the day ends
            day -= 1
        streak = 0
        while day in days:
            streak += 1
            day -= 1
        return {"minutes_week": round(seconds / 60), "streak_days": streak, "plays_week": plays}

    def _plays_since(self, since: float):
        return self.db.execute("SELECT ts, video_id, title, artist, album, album_id, artist_id, cover, duration FROM events"
                               " WHERE account=? AND event='play' AND ts>=? ORDER BY ts", (self.account, since))

    def top_artists_since(self, since: float, n: int = 5) -> list[dict]:
        """Lead artists by plays since `since`; a tie goes to the one played last."""
        out: dict[str, dict] = {}
        for r in self._plays_since(since):
            name = (r["artist"] or "").split(", ")[0].strip()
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
            s = out.setdefault(r["video_id"], {"plays": 0})
            s.update(_event_track(r), last=r["ts"])
            s["plays"] += 1
        top = sorted(out.values(), key=lambda s: (-s["plays"], -s["last"]))[:n]
        return [{k: v for k, v in s.items() if k != "last"} for s in top]

    def recent_songs(self, n: int = 5) -> list[dict]:
        """The last `n` different songs played, newest first, with when."""
        rows = self.db.execute(
            "SELECT e.ts, e.video_id, e.title, e.artist, e.album, e.album_id, e.artist_id, e.cover, e.duration"
            " FROM events e JOIN (SELECT video_id, MAX(ts) AS last FROM events WHERE account=? AND event='play'"
            " AND ts>=? GROUP BY video_id) l ON e.video_id=l.video_id AND e.ts=l.last"
            " WHERE e.account=? AND e.event='play' ORDER BY e.ts DESC LIMIT ?",
            (self.account, time.time() - self.RECENT_DAYS * 86400, self.account, n))
        return [{**_event_track(r), "ts": r["ts"]} for r in rows]

    def playlist_covers(self, pid: str, n: int = 4) -> list[str]:
        """The first `n` different covers in a playlist, in order (the Profile page's mosaic)."""
        out: list[str] = []
        for r in self.db.execute("SELECT track FROM playlist_items WHERE account=? AND playlist_id=? ORDER BY slot, id"
                                 " LIMIT 50", (self.account, pid)):
            c = json.loads(r[0]).get("cover")
            if c and c not in out:
                out.append(c)
                if len(out) >= n:
                    break
        return out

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

    # ---- agent permissions -------------------------------------------------------------------
    def permissions(self) -> dict:
        import json

        from .privacy import PERMISSIONS
        row = self.db.execute("SELECT value FROM settings WHERE key='agent_permissions'").fetchone()
        saved = json.loads(row[0]) if row else {}
        return {k: saved.get(k, v) for k, v in PERMISSIONS.items()}

    def set_permissions(self, changes: dict) -> dict:
        import json

        from .privacy import PERMISSIONS
        perms = self.permissions()
        for k, v in changes.items():
            if k not in PERMISSIONS:
                raise ValueError(f"unknown permission {k!r}")
            ok = v in ("off", "own", "all") if k == "undo" else isinstance(v, bool)
            if not ok:
                raise ValueError(f"bad value for {k}: {v!r}")
            perms[k] = v
        self.db.execute("INSERT OR REPLACE INTO settings VALUES ('agent_permissions', ?)", (json.dumps(perms),))
        self.db.commit()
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
        elif kind == "album" and ref:
            ref = artist_key(ref)  # album titles compare the same way as artist names
        if not key:
            raise ValueError("rule needs a key")
        self.db.execute("INSERT OR IGNORE INTO private (kind, key, ref, label, created, account) VALUES (?,?,?,?,?,?)",
                        (kind, key, ref, label, time.time(), self.account))
        self.db.commit()
        return dict(self.db.execute("SELECT id, kind, key, ref, label, created FROM private WHERE account=? AND kind=? AND key=?",
                                    (self.account, kind, key)).fetchone())

    def remove_rule(self, rule_id: int) -> bool:
        cur = self.db.execute("DELETE FROM private WHERE id=? AND account=?", (rule_id, self.account))
        self.db.commit()
        return cur.rowcount > 0


def _event_track(r) -> dict:
    """A song as the API sends it, from an events row."""
    return {"video_id": r["video_id"], "title": r["title"],
            "artists": [a.strip() for a in (r["artist"] or "").split(",") if a.strip()],
            "album": r["album"], "album_id": r["album_id"], "artist_id": r["artist_id"], "cover": r["cover"],
            "duration": int(r["duration"]) if r["duration"] else None}
