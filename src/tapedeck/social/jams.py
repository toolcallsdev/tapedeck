"""The jams of one server: finding them, storing them, and telling each person their view of one."""
import json
import logging
import secrets
import threading
from collections.abc import Callable

from ..sealed import Key
from ..service import Conflict, Deck, NotFound
from ..store import OWNER
from . import people
from .db import open_store
from .jam import OVER, Jam
from .visits import CODE, ID, Visits, outline, present
from .wire import Gone, NoAnswer, NotLinked, Unsupported, song_in

logger = logging.getLogger("tapedeck")

HIDDEN = "You hid this song from agents, so it stays out of jams"
FILL_AGAIN = 30.0  # after Autoplay had nothing, or failed
ENDED_KEPT = 600.0  # an ended jam still answers "ended" for this long, so everyone hears why
STARTS = 8  # jams one person may start within that time: each keeps its whole queue
SAY_OVER = 60.0  # and stays in the Backrooms this long, so guests on other servers hear it too
CODE_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"  # no 0/O or 1/I: a jam code can be read out loud
NOT_IN = "You are not in this jam"


def _who(account: str) -> str:
    return f"server:{account}"


def described(who: str) -> dict:
    source, _, name = who.partition(":")
    return people.person(name) if source == "server" else people.abroad(name)


def _background(work: Callable[[], None]) -> None:
    threading.Thread(target=work, name="jam-autoplay", daemon=True).start()


def _without_hidden(account: str, data: dict) -> tuple[dict, int]:
    """A starting queue without the songs this person hides, and how many those were. A hidden song that plays makes
    way for the next one."""
    queue, index = data.get("queue"), data.get("index", 0)
    if not isinstance(queue, list) or not isinstance(index, int) or not 0 <= index < len(queue):
        return data, 0  # the jam says what is wrong with it
    hidden = people.hides(open_store(account))
    keep = [not (isinstance(t, dict) and hidden(t)) for t in queue]
    if all(keep):
        return data, 0
    kept, before = [t for t, k in zip(queue, keep, strict=True) if k], sum(keep[:index])
    out = {**data, "queue": kept, "index": min(before, len(kept) - 1)}
    return (out if keep[index] else {**out, "position_ms": 0}), len(queue) - len(kept)


class Jams:
    def __init__(self, wire, now: Callable[[], float]):
        self._wire, self._now = wire, now
        self._lock = threading.RLock()
        self.visits = Visits(wire, now, self._lock)  # jams on other servers; the ones with a `jam-br-` id
        self._jams: dict[str, Jam] | None = None  # read from the database on first use
        self._stored: dict[str, int] = {}  # jam -> the rev last written
        self.spawn = _background

    # ---- what the routes use ---------------------------------------------------------------
    def mine(self, account: str) -> dict:
        """The jam this account is in, and the ones it is invited to."""
        people.check(account)
        who = _who(account)
        far = self.visits.current() if account == OWNER else None
        with self._lock:
            jam = self._jam_of(who)
            invites = [j for j in self._live() if who in j.data["invited"]]
            return {"jam": self._view(jam, who) if jam else far,
                    "invites": [{"code": j.data["code"], "name": self._name(j), "host": described(j.data["people"]["p1"]["who"]),
                                 "people": len(j.here())} for j in invites]}

    def invites_from(self, account: str) -> dict[str, str]:
        """{who is in the jam: its code}, for each jam this account is invited to."""
        with self._lock:
            return {p["who"]: j.data["code"] for j in self._live() if _who(account) in j.data["invited"] for p in j.here().values()}

    def settle(self) -> None:
        """Bring every jam up to now, without waiting for someone to look: whoever may not take part any more is out."""
        with self._lock:
            self._live()

    def start(self, account: str, data: dict) -> dict:
        people.check(account)
        who, now = _who(account), self._now()
        data, left_out = _without_hidden(account, data)
        with self._lock:
            self._only_one(account, None)
            self._live()  # lets go of the ones that ended long ago
            if sum(j.data["people"]["p1"]["who"] == who for j in self._all().values()) >= STARTS:
                raise Conflict("You started a lot of jams just now. Try again in a few minutes")
            jam = Jam.start(f"jam-{secrets.token_hex(8)}", "".join(secrets.choice(CODE_ALPHABET) for _ in range(12)), who, now,
                            queue=data.get("queue"), index=data.get("index", 0), position_ms=data.get("position_ms", 0),
                            paused=data.get("paused", False))
            self._all()[jam.data["id"]] = jam
            return {**self._done(jam, who), "left_out": left_out}

    def join(self, account: str, code) -> dict:
        people.check(account)
        who = _who(account)
        code = code.strip().upper() if isinstance(code, str) else ""
        if code.startswith(CODE):
            with self._lock:
                self._only_one(account, None, far=code)
            return self.visits.join(account, code)
        code = code.replace("-", "")
        with self._lock:
            jam = next((j for j in self._live() if secrets.compare_digest(j.data["code"].encode(), code.encode())), None)
            if not jam:
                raise NotFound(OVER)
            self._only_one(account, jam)
            jam.join(who, self._now())
            return self._done(jam, who)

    def _only_one(self, account: str, jam: Jam | None, far: str | None = None) -> None:
        now_in, visiting = self._jam_of(_who(account)), self.visits.current() if account == OWNER else None
        if (now_in and now_in is not jam) or (visiting and (not far or visiting["id"] != ID + far.removeprefix(CODE))):
            raise Conflict("You are already in a jam. Leave it first")

    def view(self, account: str, jam_id: str, key: Key | None = None) -> dict:
        """What someone's app asks about once a second. `key`: what opens their listening history when it is encrypted."""
        people.check(account)
        if jam_id.startswith(ID):
            return self.visits.view(account, jam_id)
        who = _who(account)
        with self._lock:
            jam = self._get(jam_id)
            pid = jam.find(who)
            if not pid:
                removed = jam.removed_at(who)
                if removed is None or self._now() - removed > ENDED_KEPT:
                    raise NotFound(NOT_IN)
            if pid and not jam.ended:
                jam.touch(pid, self._now())  # looking is the heartbeat
            return self._done(jam, who, looks=pid == jam.host, key=key)

    def rev(self, jam_id: str) -> int:
        """Asked four times a second on the event loop while someone waits for news: no lock, no database."""
        if jam_id.startswith(ID):
            return self.visits.rev(jam_id)
        jam = (self._jams or {}).get(jam_id)
        return jam.data["rev"] if jam else -1

    def act(self, account: str, jam_id: str, action: dict) -> dict:
        people.check(account)
        if isinstance(action.get("tracks"), list):
            hidden = people.hides(open_store(account))
            tracks = [t for t in action["tracks"] if not (isinstance(t, dict) and hidden(t))]
            if action["tracks"] and not tracks:
                raise ValueError(HIDDEN)
            action = {**action, "tracks": tracks}
        if jam_id.startswith(ID):
            return self.visits.act(account, jam_id, action)
        who, now = _who(account), self._now()
        with self._lock:
            jam, pid = self._in(who, jam_id)
            jam.touch(pid, now)
            self._settle(jam, now)
            jam.act(pid, action, now)
            return self._done(jam, who)

    def leave(self, account: str, jam_id: str) -> dict:
        people.check(account)
        if jam_id.startswith(ID):
            return self.visits.leave(account, jam_id)
        who = _who(account)
        with self._lock:
            jam, pid = self._in(who, jam_id)
            jam.leave(pid, self._now())
            self._store(jam)
            return {"ended": bool(jam.ended)}

    def invite(self, account: str, jam_id: str, names) -> dict:
        people.check(account)
        who = _who(account)
        if not isinstance(names, list) or not all(isinstance(n, str) for n in names):
            raise ValueError("people must be a list of ids")
        with self._lock:
            jam, pid = self._in(who, jam_id)
            here = set(people.others(account))
            for name in names:
                if name not in here:
                    raise LookupError("There is nobody by that name on this server")
                if not jam.find(_who(name)) and _who(name) not in jam.data["invited"]:
                    if jam.was_removed(_who(name)) and pid != jam.host:
                        raise PermissionError("The host removed them from this jam")
                    jam.invite(_who(name))
            return self._done(jam, who)

    # ---- the Backrooms -----------------------------------------------------------------------
    def open_out(self, account: str, jam_id: str) -> dict:
        """Let Backrooms friends in: the jam then has a link to paste in a chat."""
        people.check(account)
        who = _who(account)
        with self._lock:
            jam, pid = self._in(who, jam_id)
            if pid != jam.host:
                raise PermissionError("Only the host can open this jam to the Backrooms")
            if account != OWNER:
                raise NotLinked
            if jam.data["relay"]:
                return self._done(jam, who)
            self._settle(jam, self._now())
            state = self._outline(jam)
        got = self._wire.open_jam(state)
        with self._lock:
            jam.data["relay"] = {"code": got["code"], "url": got["url"], "sent": state["rev"], "after": 0}
            jam.touch(pid, self._now())
            self._store(jam, force=True)
            return self._view(jam, who)

    def tend(self) -> None:
        """Once a second: exchange news with the Backrooms, for jams open to it here and jams visited there."""
        with self._lock:
            open_jams = [j for j in self._all().values() if j.data["relay"]]
        for jam in open_jams:
            try:
                if self._exchange(jam):
                    self._exchange(jam)  # guests did something: let everyone know at once
            except Exception:  # an odd answer about one jam must not stop the others
                logger.exception("jam upkeep failed")
        self.visits.tend()

    def _outline(self, jam: Jam) -> dict:
        def name(who: str) -> str:
            source, _, account = who.partition(":")
            return account if source == "backrooms" else people.public_name(account) or (self._wire.username if account == OWNER else None) or "A guest"
        return outline(jam, name, self._now())

    def _exchange(self, jam: Jam) -> bool:
        with self._lock:
            now, relay = self._now(), jam.data["relay"]
            self._settle(jam, now)
            over = jam.ended and now - jam.ended["at"] > SAY_OVER
            state = self._outline(jam) if jam.data["rev"] != relay["sent"] else None
        try:
            if over:
                self._wire.close_jam(relay["code"])
                return self._shut(jam)
            got = self._wire.sync_jam(relay["code"], state, relay["after"])
        except NotLinked:
            return self._shut(jam)
        except Gone:
            return self._shut(jam) if over or not self._reopen(jam) else False
        except (NoAnswer, Unsupported, PermissionError):
            return False
        with self._lock:
            relay["sent"] = state["rev"] if state else relay["sent"]
            for a in got["actions"]:
                if type(a["seq"]) is not int:
                    continue  # it can't be ticked off, so it would come back every second and hold up the rest
                relay["after"] = max(relay["after"], a["seq"])
                self._from_far(jam, a["username"], a["action"], now)
            for username in got["people"]:
                if pid := jam.find(f"backrooms:{username}"):
                    jam.touch(pid, now)
            self._store(jam, force=bool(got["actions"]))
            return bool(got["actions"])

    def _shut(self, jam: Jam) -> bool:
        with self._lock:
            jam.data["relay"] = None
            self._store(jam, force=True)
        return False

    def _reopen(self, jam: Jam) -> bool:
        """The Backrooms keeps jams in memory: after a restart there, this one opens again under the code people have."""
        with self._lock:
            relay, state = jam.data["relay"], self._outline(jam)
        try:
            self._wire.open_jam(state, relay["code"])
        except (NoAnswer, Unsupported):
            return True  # not now: the next second tries again
        except (PermissionError, NotLinked):
            return False
        with self._lock:
            relay.update(sent=state["rev"], after=0)
            self._store(jam, force=True)
        return True

    def _from_far(self, jam: Jam, username: str, action: dict, now: float) -> None:
        """What a guest on another server did. It passed their own server's checks, but this server's word is final:
        whatever is not allowed (any more) is dropped."""
        if jam.ended:
            return
        who = f"backrooms:{username}"
        try:
            if action.get("type") == "join":
                jam.join(who, now)
            elif pid := jam.find(who):
                if action.get("type") == "leave":
                    jam.leave(pid, now)
                else:
                    songs = {"tracks": [song_in(s) for s in action["songs"]]} if "songs" in action else {}
                    jam.act(pid, {**action, **songs}, now)
        except (ValueError, TypeError, KeyError, LookupError, PermissionError, Conflict):
            logger.info("a jam guest's action was refused")

    # ---- inside ----------------------------------------------------------------------------
    def _all(self) -> dict[str, Jam]:
        if self._jams is None:
            rows = open_store(OWNER).db.execute("SELECT data FROM social_jams").fetchall()
            self._jams = {j.data["id"]: j for j in (Jam(json.loads(r[0])) for r in rows)}
            for jam in self._jams.values():  # the server was away, not the people: they get the full time to come back
                for p in jam.here().values():
                    p["seen"] = self._now()
        return self._jams

    def _live(self) -> list[Jam]:
        now = self._now()
        for jam in list(self._all().values()):
            before = jam.data["rev"]
            self._settle(jam, now)
            if jam.ended and now - jam.ended["at"] > ENDED_KEPT:
                self._forget(jam)
            elif jam.data["rev"] != before:
                self._store(jam)
        return [j for j in self._all().values() if not j.ended]

    def _settle(self, jam: Jam, now: float) -> None:
        """Bring the jam up to now. Someone who may not take part any more is out of it: they can't leave by themselves.
        A rule its person adds while it plays takes their songs out again; only the owner account has rules."""
        self._secret(jam)  # noted at every look: a jam is written only when it changes, and by then an account can be gone
        jam.settle(now)
        for pid, p in list(jam.here().items()):
            source, _, account = p["who"].partition(":")
            if source == "server" and not jam.ended and not people.takes_part(account):
                jam.leave(pid, now)
        jam.data["invited"] = [w for w in jam.data["invited"] if people.takes_part(w.partition(":")[2])]  # the name can be used again
        pid = next((pid for pid, p in jam.data["people"].items() if p["who"] == _who(OWNER)), None)
        if pid and not jam.ended:
            hidden = people.hides(open_store(OWNER))
            theirs = (pid, None) if pid == jam.host else (pid,)  # None: the host's own list
            jam.drop(lambda q: q["by"] in theirs and hidden(q["track"]), now)

    def _get(self, jam_id: str) -> Jam:
        jam = self._all().get(jam_id)
        if jam and jam.ended and self._now() - jam.ended["at"] > ENDED_KEPT:
            self._forget(jam)
            jam = None
        if not jam:
            raise NotFound(NOT_IN)
        return jam

    def _in(self, who: str, jam_id: str) -> tuple[Jam, str]:
        jam = self._get(jam_id)
        pid = jam.find(who)
        if not pid or jam.ended:
            raise NotFound(NOT_IN)
        return jam, pid

    def _jam_of(self, who: str) -> Jam | None:
        """Asking this is no sign of life: a person's other devices ask it too, all day long."""
        return next((j for j in self._live() if j.find(who)), None)

    def _done(self, jam: Jam, who: str, looks: bool = False, key: Key | None = None) -> dict:
        """Bring the jam up to now, keep it, and answer with this person's view. `looks`: it is the host's app that asks
        (view), with their `key`."""
        self._settle(jam, self._now())
        self._fill(jam, looks, key)
        self._store(jam)
        return self._view(jam, who)

    def _name(self, jam: Jam) -> str:
        return f"{described(jam.data['people']['p1']['who'])['name']}'s Jam"

    def _view(self, jam: Jam, who: str) -> dict:
        d, me = jam.data, jam.find(who)
        state = present(jam, me, self._now(), faces={pid: described(p["who"]) for pid, p in d["people"].items()}, name=self._name(jam),
                        source="server", invite={"code": d["code"], "path": f"/#/jam/{d['code']}", "url": d["relay"] and d["relay"]["url"]})
        if me or (d["ended"] and not jam.was_removed(who)):
            return state
        # Removed: they hear that, and nothing more about the jam or who is in it.
        return {**state, "state": "ended", "reason": "removed", "people": [], "queue": [], "index": -1, "invite": None}

    def _store(self, jam: Jam, *, force: bool = False) -> None:
        """Only a change is written: people looking once a second is not one."""
        if self._stored.get(jam.data["id"]) == jam.data["rev"] and not force:
            return
        self._stored[jam.data["id"]] = jam.data["rev"]
        with open_store(OWNER)._write_tx() as db:  # asked inside: encryption can be turned on while this waits to write
            if self._secret(jam):
                db.execute("DELETE FROM social_jams WHERE id=?", (jam.data["id"],))
            else:
                db.execute("INSERT OR REPLACE INTO social_jams VALUES (?,?)", (jam.data["id"], json.dumps(jam.data)))

    def _secret(self, jam: Jam) -> bool:
        """Someone in it keeps their listening encrypted, and this queue is what they listen to: then the jam lives in
        memory only, and a restart ends it. Once so, it stays so: a deleted account can't be asked any more."""
        here = (p["who"].partition(":") for p in jam.data["people"].values())
        jam.data["secret"] = jam.data.get("secret") or any(open_store(name).encrypted for source, _, name in here if source == "server")
        return jam.data["secret"]

    def _forget(self, jam: Jam) -> None:
        self._jams.pop(jam.data["id"], None)
        self._stored.pop(jam.data["id"], None)
        store = open_store(OWNER)
        store.db.execute("DELETE FROM social_jams WHERE id=?", (jam.data["id"],))
        store.db.commit()

    # ---- Autoplay --------------------------------------------------------------------------
    def _fill(self, jam: Jam, looks: bool, key: Key | None) -> None:
        """With one song or none left, ask what Autoplay would play for the host. Once per last song."""
        d = jam.data
        source, _, account = d["people"][jam.host]["who"].partition(":")
        last, now = d["queue"][-1]["id"] if d["queue"] else None, self._now()
        if d["ended"] or last is None or source != "server" or len(d["queue"]) - 1 - d["index"] > 1:
            return
        if d["filled"] and d["filled"][0] == last and now - d["filled"][1] < FILL_AGAIN:
            return
        if not looks and open_store(account).encrypted:
            return  # what they turned down can only be read with their key: their app comes with it in a second
        d["filled"] = [last, now]
        queued = [q["track"]["video_id"] for q in d["queue"]]

        def work():
            try:
                picks = Deck("owner", account=account, key=key if looks else None).autoplay(queued[-1], queued)
                hidden = people.hides(open_store(account))  # the host's hidden artists stay hidden from guests
                picks = [t for t in picks if t.get("video_id") and not hidden(t)]
            except Exception:
                logger.warning("autoplay for a jam failed", exc_info=True)
                return
            with self._lock:
                if picks and not jam.ended and d["queue"] and d["queue"][-1]["id"] == last:
                    jam.fill(picks, self._now())
                    self._store(jam)
        self.spawn(work)
