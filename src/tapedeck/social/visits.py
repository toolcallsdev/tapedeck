"""A jam between servers. The host's server stays the source of truth; the Backrooms carries two things: the host's
outline of the jam (`outline`), and what guests do. A guest's server turns outlines back into a jam it can show
(`Visits`) and lets its clock run in between, so a few lost seconds are never heard."""
from collections.abc import Callable

from ..service import Conflict, NotFound
from ..store import OWNER
from . import people
from .db import open_store
from .jam import (
    AWAY,
    LOST,
    NOT_ALLOWED,
    OVER,
    PEOPLE_MAX,
    Jam,
    clean_track,
    clean_tracks,
)
from .wire import Gone, NoAnswer, NotLinked, Unsupported, label, song_in, song_out

ID, CODE = "jam-br-", "BR-"
KNOCK = 10.0  # ask to be let in again after this long without being in the list
ENDED_KEPT = 600.0


def outline(jam: Jam, name: Callable[[str], str], now: float) -> dict:
    """The jam as the Backrooms may see it: names people chose, songs from the catalog, no accounts or addresses."""
    d = jam.data

    def far(p):
        source, _, who = p["who"].partition(":")
        return who if source == "backrooms" else None
    return {"rev": d["rev"], "name": label(f"{name(d['people'][jam.host]['who'])}'s Jam") or "Jam", "guestControl": d["guest_control"], "index": d["index"], "paused": d["paused"],
            "positionMs": jam.position(now), "ended": d["ended"] and d["ended"]["reason"],
            "people": [{"id": pid, "name": label(name(p["who"])) or "A guest", "from": far(p),
                        "connected": p["on"], "out": p["out"]} for pid, p in d["people"].items()],
            "queue": [{"id": q["id"], "by": q["by"], "song": song_out(q["track"])} for q in d["queue"]]}


def present(jam: Jam, me: str | None, now: float, *, faces: dict[str, dict], name: str, source: str, invite: dict) -> dict:
    """The State a person's apps get, the same for a jam here and a jam far away."""
    d = jam.data
    ended = d["ended"] and d["ended"]["reason"]
    return {
        "id": d["id"], "rev": d["rev"], "state": "ended" if ended else "live", "reason": ended, "source": source, "name": name,
        "me": me, "role": "host" if me == jam.host else "guest", "can_control": bool(me and jam.can_control(me)),
        "guest_control": d["guest_control"],
        "people": [{"id": pid, **faces[pid], "role": "host" if pid == jam.host else "guest", "connected": p["on"]}
                   for pid, p in jam.here().items()],
        "queue": [{"id": q["id"], "track": q["track"], "added_by": {"id": q["by"], **faces[q["by"]]} if q["by"] in faces else None}
                  for q in d["queue"]],
        "index": d["index"], "paused": d["paused"], "position_ms": jam.position(now), "server_now_ms": int(now * 1000),
        "host_away": not d["people"][jam.host]["on"], "invite": invite,
    }


class Visit:
    """One jam on somebody else's server."""

    def __init__(self, code: str, username: str, now: float):
        self.code, self.username = code, username
        self.jam: Jam | None = None
        self.names: dict[str, str] = {}
        self.name, self.rev_there, self.host_at, self.knocked = "", -1, now, -KNOCK
        self.host_on = True  # what the host's server last said about the host's own apps
        self.looked = now  # when an app of the person here last looked at the jam

    @property
    def me(self) -> str | None:
        return self.jam and self.jam.find(f"backrooms:{self.username}")

    def hear(self, got: dict, now: float) -> None:
        host_at, o = now - got["hostAgeMs"] / 1000, got["state"]
        if not o:
            self.host_at = host_at
            return
        host = next((p for p in o["people"] if p["id"] == "p1"), None)
        # A jam always has the person who started it, and plays something in its queue: else the last word stands.
        if not host or not -1 <= o["index"] < len(o["queue"]):
            raise NoAnswer
        rev = max(int(now * 1000), self.jam.data["rev"] + 1 if self.jam else 0)  # never back, a restart of this server included
        seen = {p["id"]: {"who": f"backrooms:{p['from']}" if p["from"] else f"far:{p['id']}", "on": p["connected"], "out": p["out"],
                          "seen": now} for p in o["people"]}
        jam = Jam({"id": ID + self.code, "rev": rev, "guest_control": o["guestControl"], "people": seen, "index": o["index"],
                        "paused": o["paused"], "position_ms": o["positionMs"], "at": now - got["ageMs"] / 1000, "done": False,
                        "queue": [{"id": q["id"], "by": q["by"], "track": clean_track(song_in(q["song"]))} for q in o["queue"]],
                        "ended": {"reason": o["ended"], "at": now} if o["ended"] else None})
        self.names = {p["id"]: p["name"] for p in o["people"]}
        self.jam, self.name, self.rev_there, self.host_at = jam, o["name"], o["rev"], host_at
        self.host_on = host["connected"]
        if self.jam.was_removed(f"backrooms:{self.username}") and not self.me and not self.jam.ended:
            self.jam.end("removed", now)

    def settle(self, now: float) -> None:
        if not self.jam or self.jam.ended:
            return
        self.jam.run_clock(now)
        quiet = now - self.host_at
        host = self.jam.data["people"][self.jam.host]
        if quiet > LOST:
            self.jam.end("host_lost", now)
        elif host["on"] != (self.host_on and quiet <= AWAY):
            host["on"] = not host["on"]
            self.jam.data["rev"] += 1

    def state(self, now: float) -> dict:
        self.settle(now)
        return present(self.jam, self.me, now, faces={pid: people.abroad(n) | {"username": None} for pid, n in self.names.items()},
                       name=self.name, source="backrooms", invite={"code": f"br-{self.code}", "path": f"/#/jam/br-{self.code}", "url": None})


class Visits:
    """The jams on other servers this server's owner is in. `lock` is the jams' own; it is never held while asking."""

    def __init__(self, wire, now: Callable[[], float], lock):
        self._wire, self._now, self._lock = wire, now, lock
        self._visits: dict[str, Visit] | None = None

    def _all(self) -> dict[str, Visit]:
        if self._visits is None:
            rows = open_store(OWNER).db.execute("SELECT code FROM social_visits").fetchall()
            self._visits = {r["code"]: Visit(r["code"], self._wire.username or "", self._now()) for r in rows}
        return self._visits

    def current(self) -> dict | None:
        with self._lock:
            now = self._now()
            for v in self._all().values():
                if v.jam and v.state(now)["state"] == "live":
                    return v.state(now)
        return None

    def join(self, account: str, code: str) -> dict:
        if account != OWNER:
            raise PermissionError("This jam came through the Backrooms, and on this server only the owner's account is connected to it")
        code = code.removeprefix(CODE)
        with self._lock:
            known = self._all().get(code)
            if known and known.jam and not known.jam.ended:
                return known.state(self._now())
        username = self._wire.username
        if not username:
            raise NotLinked
        visit = Visit(code, username, self._now())
        try:
            visit.hear(self._wire.read_jam(code, -1), self._now())
            if visit.jam.ended:
                raise Gone
            if not visit.me and len(visit.jam.here()) >= PEOPLE_MAX:
                raise Conflict(f"This jam is full ({PEOPLE_MAX} people)")
            self._knock(visit)
        except Gone as e:
            raise NotFound(OVER) from e
        with self._lock:
            self._all()[code] = visit
            with open_store(OWNER)._write_tx() as db:
                db.execute("INSERT OR IGNORE INTO social_visits VALUES (?)", (code,))
            return visit.state(self._now())

    def _knock(self, visit: Visit) -> None:
        visit.knocked = self._now()
        self._wire.send_jam(visit.code, {"type": "join"})

    def _get(self, account: str, jam_id: str) -> Visit:
        visit = self._all().get(jam_id.removeprefix(ID)) if account == OWNER else None
        if visit and not visit.jam:  # this server just started and has not heard from the host's yet
            raise NoAnswer
        if not visit or (visit.jam.ended and self._now() - visit.jam.ended["at"] > ENDED_KEPT):
            raise NotFound("You are not in this jam")
        return visit

    def view(self, account: str, jam_id: str) -> dict:
        with self._lock:
            visit = self._get(account, jam_id)
            visit.looked = self._now()
            return visit.state(visit.looked)

    def rev(self, jam_id: str) -> int:
        visit = (self._visits or {}).get(jam_id.removeprefix(ID))
        return visit.jam.data["rev"] if visit and visit.jam else -1

    def act(self, account: str, jam_id: str, action: dict) -> dict:
        """Tell the host's server. The answer is the jam as last heard; the change shows when the host's word comes."""
        with self._lock:
            visit = self._get(account, jam_id)
            me, jam = visit.me, visit.jam
            if jam.ended:
                raise NotFound("You are not in this jam")
            if not me:
                raise Conflict("Still joining. Try again in a second")
            kind = action.get("type")
            if kind in ("guest_control", "kick"):
                raise PermissionError("Only the host can change this")
            own = kind == "remove" and any(q["id"] == action.get("item") and q["by"] == me for q in jam.data["queue"])
            if not (jam.can_control(me) or own or kind == "ended" or (kind == "add" and action.get("next") is not True)):
                raise PermissionError(NOT_ALLOWED)
        out = {k: v for k, v in action.items() if k in ("type", "item", "to", "position_ms", "next")}
        if "tracks" in action:
            out["songs"] = [song_out(t) for t in clean_tracks(action["tracks"])]
        self._wire.send_jam(visit.code, out)
        return self.view(account, jam_id)

    def leave(self, account: str, jam_id: str) -> dict:
        with self._lock:
            visit = self._get(account, jam_id)
            self._drop(visit)
        try:
            self._wire.send_jam(visit.code, {"type": "leave"})
        except (Gone, NoAnswer, Unsupported, NotLinked, PermissionError):
            pass  # unheard, the host's server lets go after five minutes
        return {"ended": False}

    def _drop(self, visit: Visit) -> None:
        self._all().pop(visit.code, None)
        with open_store(OWNER)._write_tx() as db:
            db.execute("DELETE FROM social_visits WHERE code=?", (visit.code,))

    def tend(self) -> None:
        with self._lock:
            visits = list(self._all().values())
        for v in visits:
            now = self._now()
            if v.jam and v.jam.ended:
                if now - v.jam.ended["at"] > ENDED_KEPT:
                    with self._lock:
                        self._drop(v)
                continue
            if v.jam and now - v.looked > AWAY:  # reading would tell the host's server that this person is there
                with self._lock:
                    v.settle(now)
                continue
            try:
                got = self._wire.read_jam(v.code, v.rev_there)
                with self._lock:
                    if self._all().get(v.code) is not v:
                        continue  # left while we asked: don't knock again
                    v.hear(got, now)
                if not v.me and not v.jam.ended and now - v.knocked >= KNOCK:
                    self._knock(v)  # the host's server let go of us while we were away
            except NotLinked:
                with self._lock:
                    self._drop(v)
            except (NoAnswer, Unsupported, PermissionError, LookupError, KeyError, TypeError, ValueError) as e:
                with self._lock:
                    v.settle(now)
                    # Gone: either over (we would have heard why) or the Backrooms restarted and the host's server is
                    # about to open it again. It gets the time a quiet host gets.
                    if isinstance(e, Gone) and now - v.host_at > AWAY:
                        if v.jam and not v.jam.ended:
                            v.jam.end("host_lost", now)
                        elif not v.jam:
                            self._drop(v)
