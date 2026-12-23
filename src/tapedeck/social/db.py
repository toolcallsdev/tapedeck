"""The social tables, beside the store's own in the same database. Triggers keep them honest: a playlist, song or
account deleted by any path takes its shares with it, and a playlist that gets another id keeps them, so nothing that
does either has to know about sharing."""
import json
import threading

from ..store import Store

_SCHEMA = (
    ("CREATE TABLE IF NOT EXISTS social_links (code TEXT PRIMARY KEY, playlist_id TEXT NOT NULL, role TEXT NOT NULL,"
    " expires REAL, UNIQUE(playlist_id, role))"),
    ("CREATE TABLE IF NOT EXISTS social_members (playlist_id TEXT NOT NULL, account TEXT NOT NULL, role TEXT NOT NULL,"
    " added REAL NOT NULL, PRIMARY KEY (playlist_id, account))"),
    "CREATE INDEX IF NOT EXISTS social_members_account ON social_members(account)",
    # Playlists with a copy in the Backrooms. `gone`: the copy still has to be deleted there.
    ("CREATE TABLE IF NOT EXISTS social_sent (playlist_id TEXT PRIMARY KEY, url TEXT NOT NULL, friends TEXT NOT NULL,"
     " digest TEXT NOT NULL, gone INTEGER NOT NULL DEFAULT 0)"),
    "CREATE TABLE IF NOT EXISTS social_jams (id TEXT PRIMARY KEY, data TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS social_visits (code TEXT PRIMARY KEY)",  # jams on other servers the owner is in
    "CREATE TABLE IF NOT EXISTS social_added (item_id INTEGER PRIMARY KEY, account TEXT NOT NULL)",
    ("CREATE TRIGGER IF NOT EXISTS social_playlist_gone AFTER DELETE ON playlists BEGIN"
    " UPDATE social_sent SET gone=1 WHERE playlist_id=OLD.id;"
    " DELETE FROM social_links WHERE playlist_id=OLD.id;"
    " DELETE FROM social_members WHERE playlist_id=OLD.id; END"),
    # The Backrooms know a copy by the playlist's id: the old one goes, and the empty digest has it sent again as the new one.
    ("CREATE TRIGGER IF NOT EXISTS social_playlist_moved AFTER UPDATE OF id ON playlists BEGIN"
    " UPDATE social_links SET playlist_id=NEW.id WHERE playlist_id=OLD.id;"
    " UPDATE social_members SET playlist_id=NEW.id WHERE playlist_id=OLD.id;"
    " INSERT INTO social_sent SELECT NEW.id, url, friends, '', 0 FROM social_sent WHERE playlist_id=OLD.id AND NOT gone;"
    " UPDATE social_sent SET gone=1 WHERE playlist_id=OLD.id; END"),
    ("CREATE TRIGGER IF NOT EXISTS social_item_gone AFTER DELETE ON playlist_items BEGIN"
    " DELETE FROM social_added WHERE item_id=OLD.id; END"),
    ("CREATE TRIGGER IF NOT EXISTS social_account_gone AFTER DELETE ON accounts BEGIN"
    " DELETE FROM settings WHERE key='social:'||OLD.name;"
    " DELETE FROM social_links WHERE playlist_id IN (SELECT id FROM playlists WHERE account=OLD.name);"
    " DELETE FROM social_added WHERE account=OLD.name;"
    " DELETE FROM social_members WHERE account=OLD.name"
    " OR playlist_id IN (SELECT id FROM playlists WHERE account=OLD.name); END"),
)
_ready: set[tuple] = set()
_lock = threading.Lock()


def open_store(account: str) -> Store:
    """This account's store, with the social tables in place."""
    store = Store(account=account)
    st = store._path.stat()
    key = (str(store._path), st.st_dev, st.st_ino)
    if key not in _ready:
        with _lock, store._write_tx() as db:
            for sql in _SCHEMA:
                db.execute(sql)
            _ready.add(key)
    return store


def sharing_since(store: Store) -> float | None:
    """When this account turned on sharing with people on this server; None while it is off (the default)."""
    row = store.db.execute("SELECT value FROM settings WHERE key=?", (f"social:{store.account}",)).fetchone()
    return json.loads(row[0]).get("since") if row else None


def restart_sharing(store: Store, now: float) -> None:
    """Sharing goes on after a pause: what played meanwhile stays private."""
    if sharing_since(store) is not None:
        set_sharing(store, now)


def set_sharing(store: Store, since: float | None) -> None:
    with store._write_tx() as db:
        db.execute("INSERT OR REPLACE INTO settings VALUES (?,?)", (f"social:{store.account}", json.dumps({"since": since})))
