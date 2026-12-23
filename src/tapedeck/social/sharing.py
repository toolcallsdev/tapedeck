"""Sharing Tapedeck's own playlists with people on this server.

A code opens a playlist to look at, play and copy. Only joining (or being picked by name) makes someone a member, and
only members reach the live list through the playlist routes, as a viewer or an editor. Songs the owner hides from
agents are left out for everybody but the owner.
"""
import hashlib
import json
import logging
import re
import secrets
import threading
import time
from collections.abc import Callable

from ..service import Conflict
from ..store import OWNER, Store
from . import people
from .db import open_store
from .jam import clean_tracks
from .wire import (
    SONGS_MAX,
    Gone,
    NoAnswer,
    NotLinked,
    Unsupported,
    label,
    song_in,
    song_out,
)

logger = logging.getLogger("tapedeck")

ROLES = ("viewer", "editor")
INVITE_DAYS = 7  # an invite to edit; a link to look at lives until sharing stops
GONE = "This playlist is no longer shared"
ABROAD = "br-"  # in front of a code that came through the Backrooms
_USERNAME = re.compile(r"[a-z0-9_]{3,20}")


def _owner_of(store: Store, pid: str) -> str | None:
    row = store.db.execute("SELECT account FROM playlists WHERE id=?", (pid,)).fetchone()
    return row[0] if row else None


def _role(store: Store, pid: str) -> str | None:
    row = store.db.execute("SELECT role FROM social_members WHERE playlist_id=? AND account=?", (pid, store.account)).fetchone()
    return row[0] if row else None


def access(store: Store, pid: str, *, edit: bool = False) -> tuple[Store, str]:
    """The store that holds playlist `pid` for this account, and the account's role in it. A list that is neither
    theirs nor shared with them comes back as their own store, where it does not exist."""
    social = open_store(store.account)
    role = _role(social, pid)
    owner = _owner_of(social, pid) if role else None
    if not owner or owner == store.account or not people.takes_part(owner):
        return store, "owner"
    people.check(store.account)
    if edit and role != "editor":
        raise PermissionError("Only people invited to edit can change this playlist")
    return Store(account=owner), role


def note_added(store: Store, item_id: int, account: str) -> None:
    store.db.execute("INSERT OR IGNORE INTO social_added VALUES (?,?)", (item_id, account))
    store.db.commit()


def visible(owner: Store, items: list[dict]) -> list[dict]:
    """What other people may see of a list."""
    hidden = people.hides(owner)
    return [i for i in items if not hidden(i["track"])]


def page_extras(store: Store, pid: str) -> dict:
    """What a playlist page says about sharing: `store` is the owner's."""
    social = open_store(store.account)
    shared = social.db.execute("SELECT EXISTS(SELECT 1 FROM social_links WHERE playlist_id=:p AND (expires IS NULL OR expires>:now))"
                               " OR EXISTS(SELECT 1 FROM social_members WHERE playlist_id=:p)"
                               " OR EXISTS(SELECT 1 FROM social_sent WHERE playlist_id=:p AND NOT gone)",
                               {"p": pid, "now": time.time()}).fetchone()[0]
    return {"by": people.person(store.account), "shared": bool(shared)}


def added_by(store: Store, pid: str) -> dict[int, dict]:
    rows = open_store(store.account).db.execute(
        "SELECT a.item_id, a.account FROM social_added a JOIN playlist_items i ON i.id=a.item_id WHERE i.playlist_id=?", (pid,)
    ).fetchall()
    who = {name: people.person(name) for name in {r[1] for r in rows}}
    return {item: who[name] for item, name in rows}


class Sharing:
    def __init__(self, wire, now: Callable[[], float] = time.time):
        self._wire, self._now = wire, now
        self._sending = threading.Lock()  # one conversation about our copies at a time
        self._stopped: set[str] = set()  # stopped since it was last sent on purpose: an upload under way must not bring it back

    # ---- the owner's side ----------------------------------------------------------------
    def _mine(self, account: str, pid: str) -> Store:
        people.check(account)
        store = open_store(account)
        if not store.playlist_meta(pid):
            raise LookupError("no such playlist")
        return store

    def state(self, account: str, pid: str) -> dict:
        store = self._mine(account, pid)
        links = {r["role"]: r for r in store.db.execute(
            "SELECT code, role, expires FROM social_links WHERE playlist_id=? AND (expires IS NULL OR expires>?)",
            (pid, self._now()))}
        members = store.db.execute("SELECT account, role FROM social_members WHERE playlist_id=? ORDER BY added", (pid,)).fetchall()
        items = store.playlist_items(pid)
        link, invite = links.get("viewer"), links.get("editor")
        return {"link": link and _link(link["code"]),
                "invite": invite and {**_link(invite["code"]), "expires": invite["expires"]},
                "people": [{"id": m["account"], **people.person(m["account"]), "role": m["role"]} for m in members],
                "backrooms": self._abroad(store, pid),
                "left_out": len(items) - len(visible(store, items))}

    def _abroad(self, store: Store, pid: str) -> dict:
        row = store.db.execute("SELECT url, friends FROM social_sent WHERE playlist_id=? AND NOT gone", (pid,)).fetchone()
        return {"state": "in_app" if store.account != OWNER else "ok" if self._wire.username else "not_linked",
                "url": row and row["url"], "friends": json.loads(row["friends"]) if row else None}

    def send(self, account: str, pid: str, friends: list[str] | None) -> dict:
        """Leave a copy with the Backrooms, for these friends or (None) for anyone there with the link."""
        store = self._mine(account, pid)
        if friends is not None and not (isinstance(friends, list) and 0 < len(friends) <= 100
                                        and all(isinstance(f, str) and _USERNAME.fullmatch(f) for f in friends)):
            raise ValueError("friends must be a list of Backrooms usernames, or null")
        if account != OWNER or not self._wire.username:
            raise NotLinked
        with self._sending:
            self._stopped.discard(pid)
            self._send(store, pid, friends)
        return self.state(account, pid)

    def _send(self, store: Store, pid: str, friends: list[str] | None, sent: str | None = None) -> None:
        meta = store.playlist_meta(pid)
        if not meta:
            return  # just deleted: the trigger has marked the copy to go
        title = label(meta["name"]) or "Playlist"
        songs = [song_out(i["track"]) for i in visible(store, store.playlist_items(pid))[:SONGS_MAX]]
        digest = hashlib.sha256(json.dumps([self._wire.marker, title, songs]).encode()).hexdigest()
        if digest == sent:
            return
        got = self._wire.put_share(pid, title, songs, friends)
        with store._write_tx() as db:  # deleted or stopped while it was on its way: then the copy has to go too
            gone = pid in self._stopped or not db.execute("SELECT 1 FROM playlists WHERE id=?", (pid,)).fetchone()
            db.execute("INSERT OR REPLACE INTO social_sent VALUES (?,?,?,?,?)", (pid, got["url"], json.dumps(got["friends"]), digest, gone))

    def tend(self) -> None:
        """Keep the Backrooms copies true: send a changed list again, and delete the ones that ended."""
        store = open_store(OWNER)
        with self._sending:
            rows = store.db.execute("SELECT playlist_id, friends, digest, gone FROM social_sent ORDER BY gone DESC").fetchall()
            for row in rows:
                pid = row["playlist_id"]
                try:
                    if row["gone"]:
                        self._wire.drop_share(pid)
                        with store._write_tx() as db:
                            db.execute("DELETE FROM social_sent WHERE playlist_id=? AND gone", (pid,))
                    else:
                        self._send(store, pid, json.loads(row["friends"]), row["digest"])
                except PermissionError:  # nobody it was for is a contact any more: it ends
                    self._end(store, pid)
                except (NotLinked, NoAnswer, Unsupported):
                    return  # next time
                except Conflict:
                    continue  # no room for this one there; the others still go

    def _end(self, store: Store, pid: str) -> None:
        with store._write_tx() as db:
            self._stopped.add(pid)
            db.execute("UPDATE social_sent SET gone=1 WHERE playlist_id=?", (pid,))

    def make_link(self, account: str, pid: str, role: str) -> dict:
        store = self._mine(account, pid)
        _check_role(role)
        now = self._now()
        with store._write_tx() as db:
            db.execute("DELETE FROM social_links WHERE playlist_id=? AND expires<=?", (pid, now))
            # Copied again: the same code, which works for the whole 7 days from now that the apps promise.
            db.execute("INSERT INTO social_links VALUES (?,?,?,?) ON CONFLICT(playlist_id, role) DO UPDATE SET expires=excluded.expires",
                       (secrets.token_hex(11), pid, role, now + INVITE_DAYS * 86400 if role == "editor" else None))
        return self.state(account, pid)

    def set_person(self, account: str, pid: str, other: str, role: str) -> dict:
        store = self._mine(account, pid)
        _check_role(role)
        if other not in people.others(account):
            raise LookupError("There is nobody by that name on this server")
        with store._write_tx() as db:
            if role != "editor":
                self._end_invite(db, pid, other)
            self._put_member(store, pid, other, role)
        return self.state(account, pid)

    def drop_person(self, account: str, pid: str, other: str) -> dict:
        store = self._mine(account, pid)
        with store._write_tx() as db:
            self._end_invite(db, pid, other)
            db.execute("DELETE FROM social_members WHERE playlist_id=? AND account=?", (pid, other))
        return self.state(account, pid)

    def _end_invite(self, db, pid: str, other: str) -> None:
        """Before `other` loses editing: they may still have the invite, and it would give editing back. The next one is new."""
        db.execute("DELETE FROM social_links WHERE playlist_id=:p AND role='editor' AND EXISTS"
                   " (SELECT 1 FROM social_members WHERE playlist_id=:p AND account=:a AND role='editor')", {"p": pid, "a": other})

    def stop(self, account: str, pid: str) -> dict:
        store = self._mine(account, pid)
        with store._write_tx() as db:
            db.execute("DELETE FROM social_links WHERE playlist_id=?", (pid,))
            db.execute("DELETE FROM social_members WHERE playlist_id=?", (pid,))
        self._end(store, pid)
        if account == OWNER:
            self.tend()
        return self.state(account, pid)

    # ---- the other side -------------------------------------------------------------------
    def _opened(self, code: str) -> tuple[Store, str, str]:
        """(the owner's store, playlist id, role) behind a live code."""
        row = open_store("owner").db.execute(
            "SELECT l.playlist_id, l.role, p.account FROM social_links l JOIN playlists p ON p.id=l.playlist_id"
            " WHERE l.code=? AND (l.expires IS NULL OR l.expires>?)", (code, self._now())).fetchone()
        if not row or not people.takes_part(row["account"]):
            raise LookupError(GONE)
        return open_store(row["account"]), row["playlist_id"], row["role"]

    def _from_abroad(self, account: str, code: str) -> dict:
        if account != OWNER:
            raise PermissionError("This playlist came through the Backrooms, and on this server only the owner's account is connected to it")
        try:
            got = self._wire.share(code.removeprefix(ABROAD))
        except Gone as e:
            raise LookupError(GONE) from e
        tracks = clean_tracks([song_in(s) for s in got["songs"]], some=False)
        return {"code": code, "playlist_id": None, "name": got["title"], "by": people.abroad(got["from"]), "role": "viewer",
                "mine": got["from"] == self._wire.username, "joined": False, "count": len(tracks), "tracks": tracks, "source": "backrooms"}

    def open(self, account: str, code: str) -> dict:
        people.check(account)
        if code.startswith(ABROAD):
            return self._from_abroad(account, code)
        owner, pid, role = self._opened(code)
        tracks = [i["track"] for i in visible(owner, owner.playlist_items(pid))]
        mine, have = owner.account == account, _role(open_store(account), pid)
        return {"code": code, "playlist_id": pid if mine or have else None,
                "name": owner.playlist_meta(pid)["name"], "by": people.person(owner.account), "role": role, "mine": mine,
                # An invite to edit is not joined yet by someone who only listens to the list.
                "joined": have in (role, "editor"), "count": len(tracks), "tracks": tracks, "source": "server"}

    def copy_code(self, account: str, code: str) -> dict:
        got = self.open(account, code)
        return _save(account, got["name"], got["tracks"])

    def copy(self, account: str, pid: str) -> dict:
        """A copy of a playlist already in this account's library (their own, or shared with them)."""
        people.check(account)
        store, _ = access(open_store(account), pid)
        meta = store.playlist_meta(pid)
        if not meta:
            raise LookupError("no such playlist")
        items = store.playlist_items(pid)
        return _save(account, meta["name"], [i["track"] for i in (items if store.account == account else visible(store, items))])

    def join(self, account: str, code: str) -> dict:
        people.check(account)
        if code.startswith(ABROAD):
            raise Conflict("Save a copy to keep a playlist from the Backrooms")
        owner, pid, role = self._opened(code)
        if owner.account == account:
            raise Conflict("This is your own playlist")
        store = open_store(account)
        role = "editor" if _role(store, pid) == "editor" else role  # a link to look at never takes editing away
        self._put_member(store, pid, account, role)
        return {"playlist_id": pid, "role": role}

    def leave(self, account: str, pid: str) -> dict:
        people.check(account)
        store = open_store(account)
        with store._write_tx() as db:
            db.execute("DELETE FROM social_members WHERE playlist_id=? AND account=?", (pid, account))
        return {"ok": True}

    def with_me(self, account: str) -> dict:
        people.check(account)
        rows = open_store(account).db.execute(
            "SELECT m.playlist_id, m.role, p.name, p.account FROM social_members m JOIN playlists p ON p.id=m.playlist_id"
            " WHERE m.account=? ORDER BY m.added DESC", (account,)).fetchall()
        out = []
        for r in rows:
            if not people.takes_part(r["account"]):
                continue
            owner = open_store(r["account"])
            tracks = [i["track"] for i in visible(owner, owner.playlist_items(r["playlist_id"]))]
            out.append({"id": r["playlist_id"], "code": None, "name": r["name"], "count": len(tracks), "role": r["role"],
                        "by": people.person(r["account"]), "source": "server",
                        "covers": list(dict.fromkeys(t["cover"] for t in tracks if t.get("cover")))[:4]})
        return {"with_me": out + (self._sent_to_me() if account == OWNER and self._wire.username else [])}

    def _sent_to_me(self) -> list[dict]:
        try:
            rows = self._wire.shares()
        except (NotLinked, NoAnswer, Unsupported, PermissionError):
            return []  # the lists on this server still show
        return [{"id": None, "code": ABROAD + r["code"], "name": r["title"], "count": r["count"], "role": "viewer", "by": people.abroad(r["from"]),
                 "source": "backrooms", "covers": [song_in({"itemId": r["cover"], "title": ""})["cover"]] if r["cover"] else []} for r in rows]

    def _put_member(self, store: Store, pid: str, account: str, role: str) -> None:
        with store._write_tx() as db:
            db.execute("INSERT INTO social_members VALUES (?,?,?,?) ON CONFLICT(playlist_id, account)"
                       " DO UPDATE SET role=excluded.role", (pid, account, role, self._now()))


def _check_role(role) -> None:
    if role not in ROLES:
        raise ValueError("role must be viewer or editor")


def _link(code: str) -> dict:
    return {"code": code, "path": f"/#/shared/{code}"}


def _save(account: str, name: str, tracks: list[dict]) -> dict:
    store = open_store(account)
    pid = store.create_playlist(name)
    store.add_playlist_items(pid, tracks)
    return {"id": pid, "name": name}
