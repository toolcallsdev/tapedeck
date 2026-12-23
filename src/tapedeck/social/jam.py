"""One jam: who is in it, the shared queue and the clock. Pure state: no database, no network, no wall clock.

Time is always handed in. Nothing here runs on a timer: `settle(now)` works out what has happened since anyone last
looked (songs that ended, people who dropped out), so a jam nobody watches costs nothing and a restart loses nothing.
"""
from ..service import Conflict, check_video_id, clean_song

PEOPLE_MAX = 32
QUEUE_MAX = 500
PLAYED_KEPT = 50  # songs already played that stay in the queue
AWAY = 40.0  # no word for this long: shown as not connected
LOST = 300.0  # no word for this long: out of the jam (and the jam is over if it was the host)
GRACE_MS = 1500  # the server moves on this long after a song's end unless a player says it got there first
NEAR_END_MS = 3000  # a player's "ended" counts from here on; earlier it is a mistake (or mischief)
UNKNOWN_END_MS = 30_000  # the same for a song whose length nobody knows
RESTART_MS = 4000  # Previous starts the song over once it is this far in
TEXT_MAX = 300
MS_MAX = 2**31 - 1

NOT_ALLOWED = "Only the host can change what's playing in this jam"
OVER = "That jam is over, or the code is wrong"


def clean_track(t) -> dict:
    """A song as it may travel to other people: catalog fields only, bounded, never a file path or a like."""
    if not isinstance(t, dict) or not isinstance(t.get("title"), str):
        raise ValueError("a song needs a title and video_id")  # noqa: TRY004  (400 to the client)
    check_video_id(t.get("video_id"))
    out = clean_song({k: t.get(k) for k in ("title", "artists", "album", "video_id", "album_id", "artist_id", "cover", "duration")
                      if t.get(k) is not None})
    if not out["title"]:
        raise ValueError("a song needs a title and video_id")
    for k in ("title", "album", "album_id", "artist_id"):
        out[k] = out[k][:TEXT_MAX] if isinstance(out[k], str) else None
    out["artists"] = [a[:TEXT_MAX] for a in out["artists"][:10]]
    out["cover"] = out["cover"] if isinstance(out["cover"], str) and out["cover"].startswith("https://") and len(out["cover"]) < 1000 else None
    return out


def clean_tracks(tracks, *, some: bool = True) -> list[dict]:
    if not isinstance(tracks, list) or (some and not tracks):
        raise ValueError("tracks must be a list of songs")
    if len(tracks) > QUEUE_MAX:
        raise ValueError(f"a jam's queue holds at most {QUEUE_MAX} songs")
    return [clean_track(t) for t in tracks]


def _ms(value, name: str) -> int:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not 0 <= value <= MS_MAX:
        raise ValueError(f"{name} must be milliseconds")
    return int(value)


class Jam:
    """`data` is the whole state as plain JSON, which is what gets stored. `who` names a person across servers:
    "server:<account>" here, "backrooms:<username>" for someone who came through the Backrooms."""

    def __init__(self, data: dict):
        self.data = data

    # ---- starting ------------------------------------------------------------------------
    @classmethod
    def start(cls, jam_id: str, code: str, who: str, now: float, *, queue, index, position_ms, paused) -> "Jam":
        tracks = clean_tracks(queue, some=False)
        if isinstance(index, bool) or not isinstance(index, int) or not (0 <= index < len(tracks) if tracks else True):
            raise ValueError("index must be a place in the queue")
        if not isinstance(paused, bool):
            raise ValueError("paused must be true or false")  # noqa: TRY004  (400 to the client)
        self = cls({"id": jam_id, "code": code, "rev": 1, "guest_control": True, "people": {}, "people_made": 0,
                    "queue": [], "items_made": 0, "index": index if tracks else -1, "paused": paused if tracks else True,
                    "position_ms": _ms(position_ms, "position_ms") if tracks else 0, "at": now, "done": not tracks,
                    "invited": [], "ended": None, "filled": None, "relay": None})
        self.data["queue"] = [self._item(t, None) for t in tracks]
        self._enter(who, now)
        return self

    def _item(self, track: dict, by: str | None) -> dict:
        """`by` is the person who queued it; None for the host's own list and for Autoplay, which wait behind."""
        self.data["items_made"] += 1
        return {"id": self.data["items_made"], "track": track, "by": by}

    # ---- people --------------------------------------------------------------------------
    def _enter(self, who: str, now: float) -> str:
        pid = next((pid for pid, p in self.data["people"].items() if p["who"] == who), None)  # back again: the same person
        if not pid:
            self.data["people_made"] += 1
            pid = f"p{self.data['people_made']}"
        self.data["people"][pid] = {"who": who, "seen": now, "on": True, "out": None}
        self._changed()
        return pid

    def here(self) -> dict[str, dict]:
        return {pid: p for pid, p in self.data["people"].items() if not p["out"]}

    def find(self, who: str) -> str | None:
        return next((pid for pid, p in self.here().items() if p["who"] == who), None)

    def was_removed(self, who: str) -> bool:
        return self.removed_at(who) is not None

    def removed_at(self, who: str) -> float | None:
        return max((p.get("out_at", 0.0) for p in self.data["people"].values() if p["who"] == who and p["out"] == "removed"), default=None)

    @property
    def host(self) -> str:
        return "p1"

    def join(self, who: str, now: float) -> str:
        if pid := self.find(who):
            self.touch(pid, now)
            return pid
        if self.was_removed(who) and who not in self.data["invited"]:  # the host can ask them back
            raise PermissionError("The host removed you from this jam")
        if len(self.here()) >= PEOPLE_MAX:
            raise Conflict(f"This jam is full ({PEOPLE_MAX} people)")
        if who in self.data["invited"]:
            self.data["invited"].remove(who)
        return self._enter(who, now)

    def invite(self, who: str) -> None:
        self.data["invited"].append(who)
        self._changed()

    def touch(self, pid: str, now: float) -> None:
        """A word from this person: they are still here."""
        person = self.data["people"][pid]
        person["seen"] = now
        if not person["on"]:
            person["on"] = True
            self._changed()

    def leave(self, pid: str, now: float, reason: str = "left") -> None:
        if pid == self.host:
            self.end("host_left", now)
        else:
            self.data["people"][pid].update(out=reason, out_at=now, on=False)
            self._changed()

    def end(self, reason: str, now: float) -> None:
        self._anchor(self.position(now), now)
        self.data["ended"] = {"reason": reason, "at": now}
        self._changed()

    # ---- the clock -----------------------------------------------------------------------
    @property
    def ended(self) -> dict | None:
        return self.data["ended"]

    def current(self) -> dict | None:
        return self.data["queue"][self.data["index"]] if self.data["index"] >= 0 else None

    def _length(self) -> int | None:
        item = self.current()
        return int(item["track"]["duration"] * 1000) if item and item["track"]["duration"] else None

    def position(self, now: float) -> int:
        d = self.data
        position = d["position_ms"] + (0 if d["paused"] or d["ended"] else round((now - d["at"]) * 1000))
        return max(0, position)

    def _anchor(self, position: int, now: float) -> None:
        length = self._length()
        self.data.update(position_ms=max(0, min(position, length) if length else position), at=now)

    def _play(self, index: int, now: float) -> None:
        self.data.update(index=index, position_ms=0, at=now, paused=False, done=False)
        for _ in range(index - PLAYED_KEPT):
            self.data["queue"].pop(0)
            self.data["index"] -= 1

    def _advance(self, now: float) -> None:
        """On to the next song; after the last one the jam stops at its end, and the next song added plays."""
        d = self.data
        if d["index"] + 1 < len(d["queue"]):
            self._play(d["index"] + 1, now)
        else:
            self._anchor(self._length() or self.position(now), now)
            d.update(paused=True, done=True)

    def run_clock(self, now: float) -> None:
        """Move on past every song that has ended by now."""
        d = self.data
        while not d["paused"] and (length := self._length()) and self.position(now) >= length + GRACE_MS:
            self._advance(d["at"] + (length + GRACE_MS - d["position_ms"]) / 1000)
            self._changed()

    def settle(self, now: float) -> None:
        if self.data["ended"]:
            return
        self.run_clock(now)
        for pid, p in self.here().items():
            quiet = now - p["seen"]
            if quiet > LOST:
                if pid == self.host:
                    return self.end("host_lost", now)
                self.leave(pid, now, "lost")
            elif p["on"] and quiet > AWAY:
                p["on"] = False
                self._changed()

    def _changed(self) -> None:
        self.data["rev"] += 1

    # ---- what people do ------------------------------------------------------------------
    def act(self, pid: str, action: dict, now: float) -> None:
        """One change by one person. Raises PermissionError, LookupError or ValueError; nothing has changed then."""
        kind = action.get("type")
        do = _ACTIONS.get(kind) if isinstance(kind, str) else None
        if not do:
            raise ValueError("unknown action")
        do(self, pid, action, now)
        self._changed()

    def can_control(self, pid: str) -> bool:
        return pid == self.host or self.data["guest_control"]

    def _need_control(self, pid: str) -> None:
        if not self.can_control(pid):
            raise PermissionError(NOT_ALLOWED)

    def _find_item(self, action: dict) -> int:
        item = action.get("item")
        if isinstance(item, bool) or not isinstance(item, int):
            raise ValueError("item must be a queue item's id")  # noqa: TRY004  (400 to the client)
        for k, q in enumerate(self.data["queue"]):
            if q["id"] == item:
                return k
        raise LookupError("That song is no longer in the queue")

    def _is_current(self, action: dict) -> bool:
        """An action about "the song playing now" names it, so two people pressing Next at once skip one song."""
        item, playing = action.get("item"), self.current()
        return playing is not None and (item is None or item == playing["id"])

    def _waiting_from(self) -> int:
        """Where the songs nobody queued by hand begin: the host's own list and Autoplay's picks play last. A queued song
        that was moved down among them (`last`) waits with them."""
        q, k = self.data["queue"], len(self.data["queue"])
        while k - 1 > self.data["index"] and (q[k - 1]["by"] is None or q[k - 1].get("last")):
            k -= 1
        while k < len(q) and q[k]["by"] is not None:  # what it waited behind has played: its turn is next
            k += 1
        return k

    def _room(self, more: int) -> None:
        if len(self.data["queue"]) + more > QUEUE_MAX:
            raise ValueError(f"a jam's queue holds at most {QUEUE_MAX} songs")

    def _add(self, pid, action, now):
        tracks = clean_tracks(action.get("tracks"))
        after_this = action.get("next") is True
        if after_this:
            self._need_control(pid)
        self._room(len(tracks))
        at = self.data["index"] + 1 if after_this else self._waiting_from()
        self.data["queue"][at:at] = [self._item(t, pid) for t in tracks]
        if self.data["done"]:
            self._play(at, now)

    def fill(self, tracks: list[dict], now: float) -> None:
        """Autoplay's picks, at the very end."""
        d = self.data
        after = len(d["queue"])
        d["queue"] += [self._item(clean_track(t), None) for t in tracks[:QUEUE_MAX - after]]
        if d["done"] and len(d["queue"]) > after:  # they came after the last song had ended
            self._play(after, now)
        self._changed()

    def _play_now(self, pid, action, now):
        """A song or a whole list, now. What people queued stays; the list that was playing makes way for this one."""
        self._need_control(pid)
        first, *rest = clean_tracks(action.get("tracks"))
        d, waiting = self.data, self._waiting_from()
        played = d["queue"][:d["index"] + 1][-PLAYED_KEPT:]
        queued = d["queue"][d["index"] + 1:waiting] + [q for q in d["queue"][waiting:] if q["by"] is not None]
        if len(played) + 1 + len(queued) + len(rest) > QUEUE_MAX:
            raise ValueError(f"a jam's queue holds at most {QUEUE_MAX} songs")
        d["queue"] = [*played, self._item(first, pid), *queued, *(self._item(t, None) for t in rest)]
        d["index"] = len(played) - 1
        self._play(d["index"] + 1, now)

    def _remove(self, pid, action, now):
        k = self._find_item(action)
        if self.data["queue"][k]["by"] != pid:
            self._need_control(pid)
        if k == self.data["index"]:
            self._need_control(pid)
        self._take_out(k, now)

    def drop(self, gone, now: float) -> None:
        """Take out every queue item `gone` says yes to, also what plays now or played before."""
        for item in [q for q in self.data["queue"] if gone(q)]:
            self._take_out(self.data["queue"].index(item), now)
            self._changed()

    def _take_out(self, k: int, now: float) -> None:
        d = self.data
        if k == d["index"]:
            paused = d["paused"]
            d["queue"].pop(k)
            if not d["queue"]:
                d.update(index=-1, position_ms=0, at=now, paused=True, done=True)
            elif k < len(d["queue"]):
                self._play(k, now)
                d["paused"] = paused
            else:
                d.update(index=k - 1, position_ms=0, at=now)
        else:
            d["queue"].pop(k)
            d["index"] -= k < d["index"]

    def _move(self, pid, action, now):
        self._need_control(pid)
        k, to = self._find_item(action), action.get("to")
        d = self.data
        if isinstance(to, bool) or not isinstance(to, int) or not 0 <= to < len(d["queue"]):
            raise ValueError("to must be a place in the queue")
        playing, waiting = self.current(), self._waiting_from()
        item = d["queue"].pop(k)
        item["last"] = to > waiting - (k < waiting)  # behind a song of the host's own list
        d["queue"].insert(to, item)
        d["index"] = d["queue"].index(playing)

    def _jump(self, pid, action, now):
        self._need_control(pid)
        self._play(self._find_item(action), now)

    def _pause(self, pid, action, now):
        self._need_control(pid)
        self._anchor(self.position(now), now)
        self.data["paused"] = True

    def _resume(self, pid, action, now):
        self._need_control(pid)
        if not self.current():
            return
        self._anchor(0 if self.data["done"] else self.position(now), now)
        self.data.update(paused=False, done=False)

    def _seek(self, pid, action, now):
        self._need_control(pid)
        position = _ms(action.get("position_ms"), "position_ms")
        if self.current():  # without a song the jam still waits for its first one
            self._anchor(position, now)
            self.data["done"] = False

    def _next(self, pid, action, now):
        self._need_control(pid)
        if self._is_current(action):
            self._advance(now)

    def _previous(self, pid, action, now):
        self._need_control(pid)
        if self._is_current(action):
            back = self.position(now) <= RESTART_MS and self.data["index"] > 0
            self._play(self.data["index"] - back, now)

    def _ended(self, pid, action, now):
        length, position = self._length(), self.position(now)
        there = position >= length - NEAR_END_MS if length else position >= UNKNOWN_END_MS
        if action.get("item") is not None and self._is_current(action) and not self.data["paused"] and (there or pid == self.host):
            self._advance(now)

    def _guest_control(self, pid, action, now):
        if pid != self.host:
            raise PermissionError("Only the host can change this")
        if not isinstance(action.get("on"), bool):
            raise ValueError("on must be true or false")  # noqa: TRY004  (400 to the client)
        self.data["guest_control"] = action["on"]

    def _kick(self, pid, action, now):
        if pid != self.host:
            raise PermissionError("Only the host can remove people")
        other = action.get("person")
        if other == self.host or other not in self.here():
            raise LookupError("They are not in this jam")
        self.leave(other, now, "removed")


_ACTIONS = {
    "add": Jam._add, "play_now": Jam._play_now, "remove": Jam._remove, "move": Jam._move, "play": Jam._jump,
    "pause": Jam._pause, "resume": Jam._resume, "seek": Jam._seek, "next": Jam._next, "previous": Jam._previous,
    "ended": Jam._ended, "guest_control": Jam._guest_control, "kick": Jam._kick,
}
