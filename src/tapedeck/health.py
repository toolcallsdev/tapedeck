"""Which of the places the feed is built from are answering. A source that fails only makes the feed thinner, so
without this nobody would notice. Each upstream client (YTM, Visitor, outside.Sources) keeps a `SourceHealth` and
records where the request is really made, so an answer from a cache never passes for a fresh success."""
import logging
import re
import threading
import time

from . import config, discreet

logger = logging.getLogger("tapedeck")

# Every upstream the feed asks, in the order the status lists them.
UPSTREAM = ("youtube-radio", "youtube-artists", "youtube-search", "youtube-home", "youtube-explore", "youtube-moods",
            "youtube-charts", "youtube-visitor-home", "youtube-play-reports", "spotify", "soundcloud")
# These always have something to show: one empty answer means the page changed. For the rest, one song without an
# answer is normal and only a run of them is a fault (a changed format parses to an empty list, not an error).
ALWAYS_FULL = {"youtube-home", "youtube-explore", "youtube-moods", "youtube-charts", "youtube-visitor-home"}
EMPTY_RUN = 6
FAIL_RUN = 2


class SchemaChanged(ValueError):
    """An upstream payload no longer matches the shape Tapedeck expects (distinct from an empty result)."""

    def __init__(self, part: str, detail: str = ""):
        self.part = part
        self.detail = detail
        super().__init__(f"{part}: {detail}" if detail else part)


def _reason(e: BaseException | str) -> str:
    """One short line with no query strings: those carry client ids and tokens."""
    text = str(e) if isinstance(e, str) else type(e).__name__ if discreet.on() else f"{type(e).__name__}: {e}"
    return re.sub(r"\?\S+", "?…", config.scrub_proxy_secrets(" ".join(text.split())))[:200]


def _changed_reason(detail: BaseException | str) -> str:
    """Format a schema-change explanation as `changed: <detail>` without leaking tokens or raw payloads."""
    raw = str(detail) if isinstance(detail, (str, SchemaChanged)) else _reason(detail)
    cleaned = _reason(raw) if raw.strip() else "unexpected payload"
    return (cleaned if cleaned.startswith("changed:") else f"changed: {cleaned}")[:200]


def _blank(name: str) -> dict:
    """ok=None: not asked since the server started (or answered from a cache)."""
    return {"name": name, "ok": None, "last_ok": None, "last_error": None, "last_error_at": None, "items": None,
            "changed": False}


class SourceHealth:
    def __init__(self):
        self._lock = threading.Lock()
        self._s: dict[str, dict] = {}
        self._run: dict[str, int] = {}  # failures or empty answers in a row

    def answered(self, name: str, items: int) -> None:
        with self._lock:
            e = self._s.setdefault(name, _blank(name))
            e["items"] = items
            if not items:
                self._miss(e, "answered with nothing", EMPTY_RUN)
                return
            recovered = e["ok"] is False
            e.update(ok=True, changed=False, last_ok=time.time())
            self._run[name] = 0
        if recovered:
            logger.info("source %s works again", name)

    def changed(self, name: str, detail: BaseException | str) -> None:
        """Record an upstream schema change immediately (marks ok=False even on non-ALWAYS_FULL sources)."""
        why = _changed_reason(detail)
        with self._lock:
            e = self._s.setdefault(name, _blank(name))
            already = e["ok"] is False and e.get("changed") is True
            self._run[name] = max(self._run.get(name, 0) + 1, EMPTY_RUN, FAIL_RUN)
            e.update(ok=False, changed=True, last_error=why, last_error_at=time.time())
        if not already:
            logger.warning("source %s stopped working: %s", name, why)

    def failed(self, name: str, error: BaseException | str) -> None:
        if isinstance(error, SchemaChanged):
            self.changed(name, error)
            return
        with self._lock:
            self._miss(self._s.setdefault(name, _blank(name)), _reason(error), FAIL_RUN)

    def _miss(self, e: dict, why: str, allowed: int) -> None:
        """Call holding the lock. One song or artist going wrong is not the source going wrong; a run of them is."""
        name = e["name"]
        n = self._run[name] = self._run.get(name, 0) + 1
        down = n >= (1 if name in ALWAYS_FULL else allowed)
        if why != "answered with nothing" or down:
            e.update(last_error=why, last_error_at=time.time())
        if down and e["ok"] is not False:
            e["ok"] = False
            logger.warning("source %s stopped working: %s", name, why)

    def watch(self, name: str, fetch, count=len):
        """fetch(), recorded. `count` turns the answer into how many items it held."""
        try:
            value = fetch()
        except SchemaChanged as e:
            self.changed(name, e)
            raise
        except Exception as e:
            self.failed(name, e)
            raise
        self.answered(name, count(value or ()))
        return value

    def snapshot(self) -> dict[str, dict]:
        with self._lock:
            return {n: dict(e) for n, e in self._s.items()}


def merged(*clients) -> list[dict]:
    """One list from every client's health."""
    out = {n: _blank(n) for n in UPSTREAM}
    for c in clients:
        h = getattr(c, "health", None)
        if isinstance(h, SourceHealth):
            out.update(h.snapshot())
    return list(out.values())


def local(name: str, items: int, error: str | None = None) -> dict:
    """A source on this server's own disk, read just now."""
    now = time.time()
    return {**_blank(name), "ok": error is None, "items": items, "last_ok": now if error is None else None,
            "last_error": error, "last_error_at": now if error else None}
