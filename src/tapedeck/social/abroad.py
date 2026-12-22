"""Backrooms friends in the friends list, for the owner account: asked at most every 15 seconds, counted on between."""
import datetime
import logging
import re
import threading
from collections.abc import Callable

from .jam import clean_track
from .wire import NoAnswer, NotLinked, Unsupported, song_in

logger = logging.getLogger("tapedeck")

FRESH = 15.0
PREFIX = "backrooms:"
_VIDEO = re.compile(r"[A-Za-z0-9_-]{11}")


class BackroomsFriends:
    def __init__(self, wire, now: Callable[[], float]):
        self._wire, self._now = wire, now
        self._lock = threading.Lock()
        self._kept: tuple[float, str, str | None, list[dict]] | None = None  # when, state, whose, friends as sent

    def rows(self) -> tuple[str, list[dict]]:
        """("ok" | "not_linked" | "unsupported" | "unreachable", friends-list rows)"""
        me = self._wire.username
        if not me:
            return "not_linked", []
        with self._lock:  # held while asking: several devices opening the page make one request
            if not self._kept or self._now() - self._kept[0] >= FRESH or self._kept[2] != me:
                state, friends = self._ask()
                self._kept = (self._now(), state, me, friends)
            at, state, _, friends = self._kept
        return state, [row for f in friends if (row := self._safe_row(f, self._now() - at))]

    def _ask(self) -> tuple[str, list[dict]]:
        try:
            return "ok", [f for f in self._wire.friends()["friends"] if isinstance(f, dict) and isinstance(f.get("username"), str)]
        except NotLinked:
            return "not_linked", []
        except Unsupported:
            return "unsupported", []
        except (NoAnswer, PermissionError, LookupError, TypeError):
            return "unreachable", []

    def _safe_row(self, f: dict, since: float) -> dict | None:
        try:
            return self._row(f, since)
        except (KeyError, TypeError, ValueError, LookupError):  # one odd entry must not hide everyone else
            logger.warning("skipped a friend the Backrooms described oddly")
            return None

    def _row(self, f: dict, since: float) -> dict | None:
        a, last, now = f.get("activity"), f.get("last"), self._now()
        who = {"id": PREFIX + f["username"], "source": "backrooms", "name": f["username"], "username": f["username"], "avatar": None}
        if a and a.get("appSlug") == "tapedeck" and a.get("kind") == "listening" and _VIDEO.fullmatch(a.get("itemId") or ""):
            length = a.get("durationMs")
            position = a["positionMs"] + (0 if a["paused"] else int(since * 1000))
            if not a["paused"] and (not length or position < length):
                return {**who, "playing": True, "track": _track(a), "position_ms": position, "duration_ms": length,
                        "at": now - position / 1000, "listen_along": bool(a.get("allowListenAlong"))}
            last = last or {**a, "atMs": _ms(a.get("updatedAt")) or (now - since) * 1000}
        if not last or not _VIDEO.fullmatch(last.get("itemId") or ""):
            return None
        return {**who, "playing": False, "track": _track(last), "at": last["atMs"] / 1000, "listen_along": False}

    def follow(self, friend: str) -> dict:
        """What the web player needs to listen along with a friend: {"host", "token", "origin"}."""
        name = friend.removeprefix(PREFIX)
        with self._lock:
            friends = self._kept[3] if self._kept else []
        activity = next((f["activity"] for f in friends if f["username"] == name and f.get("activity")), None)
        if not friend.startswith(PREFIX) or not activity:
            raise LookupError("They are not listening to anything right now")
        ticket = self._wire.ticket(name, activity["sessionId"])
        return {"host": name, "token": ticket["token"], "origin": ticket["origin"]}


def _track(a: dict) -> dict:
    return clean_track(song_in({"itemId": a["itemId"], "title": a["title"], "artists": [a["subtitle"]] if a.get("subtitle") else [],
                                "album": a.get("detail"), "durationMs": a.get("durationMs")}))


def _ms(stamp) -> float | None:
    try:
        return datetime.datetime.fromisoformat(stamp).timestamp() * 1000
    except (TypeError, ValueError):
        return None
