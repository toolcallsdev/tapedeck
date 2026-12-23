"""What this running server knows that isn't in the database: who is listening right now, how big the music folder is,
whether Navidrome answers. One `Live` per app, in memory only, gone on a restart."""
import contextlib
import logging
import os
import shutil
import threading
import time
from collections.abc import Callable
from pathlib import Path

from . import config, navidrome
from .library import Log
from .models import UNTITLED

logger = logging.getLogger("tapedeck")

UNKNOWN_LENGTH = 600.0  # a song whose length no one said is taken off "now playing" after this
GRACE = 15.0            # buffering at the start makes a song end a little later than its length says


def now() -> float:
    return time.time()  # tests move the clock here


class SlowFact:
    """Something that can take long to find out. One look at a time, in the background; the answer is kept for `ttl`
    seconds, and nobody waits longer than they say. A failed look counts as an answer of None, so a dead drive or
    server is not asked again on every request."""

    def __init__(self, look: Callable[[], dict | None], ttl: float):
        self._look, self._ttl = look, ttl
        self._lock = threading.Lock()
        self._value: dict | None = None
        self._tried = self._found = None  # when the last look ended (monotonic), when it last succeeded (wall clock)
        self._busy: threading.Event | None = None

    def get(self, wait: float = 0.0, fresh: bool = False) -> tuple[dict | None, float | None, bool]:
        """(value, when it was found, still looking). Waits only when there is no earlier answer to give."""
        with self._lock:
            stale = self._tried is None or time.monotonic() - self._tried > self._ttl
            if (stale or fresh) and self._busy is None:
                self._busy = threading.Event()
                threading.Thread(target=self._run, args=(self._busy,), name="tapedeck-look", daemon=True).start()
            busy, first = self._busy, self._tried is None
        if busy and first and wait:
            busy.wait(wait)
        with self._lock:
            return self._value, self._found, self._busy is not None

    def _run(self, done: threading.Event) -> None:
        value = None
        try:
            value = self._look()
        except (Exception, SystemExit):  # SystemExit: config.library() when no library is set
            logger.warning("%s failed", self._look.__name__, exc_info=True)
        with self._lock:
            self._value, self._tried, self._busy = value, time.monotonic(), None
            self._found = now() if value is not None else None
        done.set()


def music_folder(ok: Callable[[Path], bool] = Path.is_dir) -> dict:
    """{library: where it is, None when none is set; library_ok: whether it is `ok`}. A drive that hangs must not hang the
    page: after 2 seconds it counts as not there."""
    def look() -> dict | None:
        try:
            folder = config.library()
        except SystemExit:  # none is set
            return None
        return {"library": str(folder), "library_ok": ok(folder)}
    return SlowFact(look, ttl=0).get(wait=2)[0] or {"library": os.environ.get("TAPEDECK_LIBRARY") or None, "library_ok": False}


_look_lock = threading.Lock()
_look: tuple[str | None, float, threading.Event] | None = None  # the last look at the drive: where, since when, whether it is back


def music_drive_answers() -> bool:
    """Whether the drive with the music answers: one that takes more than 2 seconds counts as gone. Everyone shares the look
    under way, so a drive that hangs all day holds one thread, and only the first to ask wait for it."""
    global _look

    def look(done: threading.Event) -> None:
        with contextlib.suppress(Exception, SystemExit):  # a folder that is gone, or none set, is an answer too
            config.library().is_dir()
        done.set()
    where = os.environ.get("TAPEDECK_LIBRARY")
    with _look_lock:
        if _look is None or _look[0] != where or _look[2].is_set():
            done = threading.Event()
            threading.Thread(target=look, args=(done,), name="tapedeck-look", daemon=True).start()
            _look = where, time.monotonic(), done
        _, began, done = _look
    return done.wait(max(0.0, began + 2 - time.monotonic()))


def _folder() -> dict | None:
    """Bytes and files in the music folder (hidden files left out), and downloads whose file is gone."""
    root = config.library()
    if not root.is_dir():
        return None  # a drive that isn't mounted: nothing is known, rather than everything missing
    size = files = 0
    todo = [root]
    while todo:
        try:
            with os.scandir(todo.pop()) as entries:
                for e in entries:
                    if e.name.startswith("."):
                        continue
                    if e.is_dir(follow_symlinks=False):
                        todo.append(Path(e.path))
                    elif e.is_file(follow_symlinks=False):
                        files += 1
                        size += e.stat(follow_symlinks=False).st_size
        except OSError:
            continue  # one unreadable or just-removed folder doesn't spoil the rest
    log = Log()
    try:
        missing = sum(not os.path.exists(p) for p in log.paths())
    finally:
        log.close()
    return {"library_bytes": size, "library_files": files, "missing": missing}


def _disks() -> dict:
    def space(path: Path) -> tuple[dict | None, int | None]:
        try:
            d = shutil.disk_usage(path)
            return {"total": d.total, "free": d.free}, os.stat(path).st_dev
        except OSError:
            return None, None
    try:
        folder = config.library()
        library, a = space(folder)
    except SystemExit:  # no library is set
        folder = library = a = None
    data, b = space(config.data_dir())
    return {"library_path": folder and str(folder), "library_disk": library, "data_disk": data,
            "same_disk": a is not None and a == b}


def _navidrome() -> dict:
    out = {"reachable": False, "version": None, "scanning": None, "songs": None, "last_scan": None, "error": None}
    try:
        body = navidrome.call("getScanStatus")
    except RuntimeError as e:  # it answered, and said no: its own words, such as a wrong password
        return {**out, "error": str(e)}
    except Exception:  # never its text: that can hold the address and the sign-in
        logger.warning("Navidrome did not answer", exc_info=True)
        return {**out, "error": "Navidrome did not answer"}
    scan = body.get("scanStatus") or {}
    return {"reachable": True, "version": (body.get("serverVersion") or "").split(" ")[0] or None,
            "scanning": bool(scan.get("scanning")), "songs": scan.get("count"), "last_scan": scan.get("lastScan"),
            "error": None}


def _song(t: dict) -> dict:
    """The fields the admin pages show, from what a client sent: text stays text, anything else is dropped."""
    out = {k: t[k][:500] if isinstance(t.get(k), str) else None
           for k in ("video_id", "title", "album", "album_id", "artist_id", "cover")}
    artists, length = t.get("artists"), t.get("duration")
    return {**out, "title": out["title"] or UNTITLED,
            "artists": [a[:200] for a in artists if isinstance(a, str)][:20] if isinstance(artists, list) else [],
            "duration": int(length) if isinstance(length, (int, float)) and 0 < length < 86400 else None}


class Live:
    def __init__(self):
        self.started = now()
        self.look_again()
        self._lock = threading.Lock()
        self._playing: dict[str, dict] = {}  # device key -> what it plays

    def look_again(self) -> None:
        """Forget what was found out: the music folder or Navidrome is another one now. New facts, not fresh looks at the
        old ones: a look still under way would come back with what it found in the old place."""
        self.folder = SlowFact(_folder, ttl=3600)
        self.disks = SlowFact(_disks, ttl=30)
        self.navidrome = SlowFact(_navidrome, ttl=15)

    def heard(self, key: str, account: str, device: str | None, track: dict, event: str, when: float | None = None) -> None:
        """A device reported a listening event, from `when` if it had to wait: a song that has ended since doesn't show.
        `key` stands for the device (Store.session_key of its token)."""
        t = when or now()
        with self._lock:
            at = self._playing.get(key)
            if event == "play":
                song = _song(track)
                length = float(song["duration"] or UNKNOWN_LENGTH)
                self._playing[key] = {"account": account, "device": device or "Unknown device", "started": t,
                                      "length": length, "until": t + length + GRACE, "track": song}
            elif at and at["track"].get("video_id") == track.get("video_id"):  # a late "skip" for an earlier song: ignore
                if event == "skip":
                    del self._playing[key]
                elif event == "finish":  # clients say so at 90%: let the rest play out
                    at["until"] = min(at["until"], t + at["length"] * 0.1 + 5)

    def playing(self) -> list[dict]:
        """Newest first: {account, device, started, track}."""
        t = now()
        with self._lock:
            self._playing = {k: v for k, v in self._playing.items() if v["until"] > t}
            rows = sorted(self._playing.values(), key=lambda v: -v["started"])
            return [{k: v[k] for k in ("account", "device", "started", "track")} for v in rows]

    def forget(self, account: str, keep: str | None = None) -> None:
        """An account lost its access: none of its devices (but `keep`) are listening any more."""
        with self._lock:
            self._playing = {k: v for k, v in self._playing.items() if v["account"] != account or k == keep}

    def forget_device(self, key: str) -> None:
        with self._lock:
            self._playing.pop(key, None)
