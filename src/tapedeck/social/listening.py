"""What people on this server are listening to, for the ones who allow it.

A device says what it plays when something changes (start, pause, seek, stop), never on a timer: the position counts
on by itself until the song ends. When nothing plays, a person's last song stands in, from their own history.
"""
import logging
import threading
import time
from collections import OrderedDict
from collections.abc import Callable

from .. import backrooms
from ..models import Track
from ..privacy import Filter
from ..service import Deck, clean_song
from ..store import upkeep_thread
from . import db, people

logger = logging.getLogger("tapedeck")

UNKNOWN_LENGTH_MS = 600_000  # a song whose length no one told us is taken down after this
LOOK_BACK = 5  # how many of a person's last songs may be checked for one that can be shown
RETRY = 60.0  # a song that could not be checked is private, and asked about again after this many seconds
CHECK_WAIT = 1.5  # seconds one answer waits for songs being checked; the ones that take longer are in a later answer


class Listening:
    def __init__(self, now: Callable[[], float]):
        self._now = now
        self._lock = threading.Lock()
        self._playing: dict[str, dict] = {}  # account -> {key, track, position_ms, duration_ms, rate, at, player}; a book has no track
        self._verdicts: OrderedDict[tuple, tuple[bool, float]] = OrderedDict()  # (account, song, rules) -> private?, when
        self._checks: dict[tuple, threading.Event] = {}  # the ones being looked up right now, by the same key

    def settings(self, account: str) -> dict:
        people.check(account)
        return {"share_listening": db.sharing_since(db.open_store(account)) is not None}

    def set_settings(self, account: str, data: dict) -> dict:
        people.check(account)
        on = data.get("share_listening")
        if not isinstance(on, bool):
            raise ValueError("share_listening must be true or false")  # noqa: TRY004  (400 to the client)
        store = db.open_store(account)
        if on != (db.sharing_since(store) is not None):
            db.set_sharing(store, self._now() if on else None)
        return self.settings(account)

    def restart(self, account: str) -> None:
        db.restart_sharing(db.open_store(account), self._now())

    def after(self, change):
        """`change()`, which can let people take part again. What they played while they might not stays private."""
        out = [a for a in people.everyone() if not people.takes_part(a)]
        result = change()
        for account in out:
            if people.takes_part(account):
                self.restart(account)
        return result

    def report(self, account: str, now, player: int, book=None) -> dict:
        """`player`: which device says so. One that pauses ends the song it said it plays, also when it has another one up by now.
        A book is never shown to anyone here. It only counts as what they play now, so `plays_another` knows."""
        playing, rate = None, backrooms.pace(book)
        song = backrooms.playing(now, book)  # the same checks as the Backrooms report, so both take one body
        if song and not song["paused"]:
            playing = {"key": backrooms.key(song), "track": None if book is not None else _track(now, song), "position_ms": song["positionMs"],
                       "duration_ms": song["durationMs"], "rate": rate, "at": self._now(), "player": player}
        with self._lock:
            before = self._playing.get(account)
            if playing:
                self._playing[account] = playing
            elif before and (song is None or player == before["player"] or backrooms.key(song) == before["key"]):  # not another device's
                del self._playing[account]
        return {"shared": playing is not None and book is None and self._shares(account)}

    def plays_another(self, account: str, now, book=None) -> bool:
        """After `report(now)`: whether another device still plays a different song or book. Then `now` is a paused one."""
        with self._lock:
            p = self._playing.get(account)
        what = now["video_id"] if now else book and backrooms.key(backrooms.playing(None, book))
        return bool(p and what and what != p["key"] and self._position(p) is not None)

    def friends(self, account: str) -> list[dict]:
        until = time.monotonic() + CHECK_WAIT
        rows = [row for other in people.others(account) if (row := self._row(other, until))]
        return sorted(rows, key=lambda r: (not r["playing"], -r["at"]))

    def _since(self, account: str) -> float | None:
        """When this account began sharing here; None while it doesn't, or may not. Pausing the Backrooms link pauses
        this too."""
        if not people.takes_part(account):
            return None
        store = db.open_store(account)
        link = store.backrooms()
        return None if link and link["paused"] else db.sharing_since(store)

    def _shares(self, account: str) -> bool:
        return self._since(account) is not None

    def _row(self, account: str, until: float) -> dict | None:
        since = self._since(account)
        if since is None:
            return None
        recent = [s for s in db.open_store(account).recent_songs(LOOK_BACK) if s["ts"] >= since]
        what = self._current(account, since, recent, until) or self._last(account, recent, until)
        return what and {"id": f"server:{account}", "source": "server", **people.person(account), **what}

    def _current(self, account: str, since: float, recent: list[dict], until: float) -> dict | None:
        with self._lock:
            p = self._playing.get(account)
        if not p or not p["track"] or p["at"] < since:
            return None
        position = self._position(p)
        if position is None or self._private(account, p["track"]["video_id"], until):
            return None
        # The history knows the song better (every artist, album id) than the one line a device reports.
        track = next((_song(s) for s in recent if s["video_id"] == p["track"]["video_id"]), p["track"])
        return {"playing": True, "track": track, "position_ms": position, "duration_ms": p["duration_ms"],
                "at": self._now() - position / 1000}

    def _position(self, p: dict) -> int | None:
        """Where a playing song is now, or None past its end."""
        position = p["position_ms"] + int((self._now() - p["at"]) * 1000 * p["rate"])
        return position if position < (p["duration_ms"] or UNKNOWN_LENGTH_MS) else None

    def _last(self, account: str, recent: list[dict], until: float) -> dict | None:
        song = next((s for s in recent if not self._private(account, s["video_id"], until)), None)
        return song and {"playing": False, "track": _song(song), "at": song["ts"]}

    def _private(self, account: str, video_id: str, until: float) -> bool:
        """Asked on every read, so a rule added while a song plays takes it down. The catalog lookup behind it is
        kept for as long as the rules, and the songs known to be on a hidden album, stay the same. It has a thread of its
        own: YouTube Music can take 30 s to not answer, and a song still being looked up `until` then is private in this
        answer."""
        rules = db.open_store(account).rules()
        if not rules:
            return False
        key = (account, video_id, Filter("agent", rules).signature)
        with self._lock:
            known = self._verdicts.get(key)
            if known and (not known[0] or self._now() - known[1] < RETRY):
                return known[0]
            if key not in self._checks:
                done = threading.Event()
                upkeep_thread("privacy-check", lambda: self._check(key, done))
                self._checks[key] = done
            done = self._checks[key]
        done.wait(max(0.0, until - time.monotonic()))
        with self._lock:
            known = self._verdicts.get(key)
        return known is None or known[0]

    def _check(self, key: tuple, done: threading.Event) -> None:
        account, video_id, _ = key
        try:
            private = Deck("owner", account=account).private_check(video_id)
        except Exception:  # a doubt is private: never show what we couldn't check
            logger.warning("privacy check failed", exc_info=True)
            private = True
        with self._lock:
            self._verdicts[key] = (private, self._now())
            while len(self._verdicts) > 500:
                self._verdicts.popitem(last=False)
            del self._checks[key]
        done.set()


def _song(event: dict) -> dict:
    return {k: v for k, v in event.items() if k != "ts"}


def _track(now: dict, song: dict) -> dict:
    cover = now.get("cover")
    duration = song["durationMs"]
    track = Track(title=song["title"], artists=[song["subtitle"]] if song["subtitle"] else [], album=song["detail"],
                  video_id=song["itemId"], duration=duration // 1000 if duration else None,
                  cover=cover if isinstance(cover, str) and cover.startswith("https://") else None)
    return clean_song(track.to_dict())
