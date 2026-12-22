"""Log lines that name no song.

A server's output is kept in a file somewhere, and a line about a song that failed tells what was played. While
someone on this server has an encrypted listening history, every line keeps its own words and numbers and loses what
was put into it: ids, titles, addresses, the text of errors. Which person a line is about is often no longer known
where it is written (thread pools, libraries), so this holds for all of them. A server without an encrypted history
logs as it always did.
"""
import logging
import re
import sqlite3
import traceback

LEFT_OUT = "…"
_ERROR = re.compile(r"[A-Z]\w*(?:Error|Exception|Timeout)\Z")
# Words of Tapedeck's own that a line may keep: where the feed comes from (health.py), and how a lookup failed (bulk.py).
_WORDS = {"youtube-radio", "youtube-artists", "youtube-search", "youtube-home", "youtube-explore", "youtube-moods",
          "youtube-charts", "youtube-visitor-home", "youtube-play-reports", "spotify", "soundcloud", "outage", "broken"}
_OWN = ("tapedeck", "uvicorn")  # their messages are fixed sentences; a library's may be put together already

_on = False


def on() -> bool:
    return _on


def follow(db: sqlite3.Connection) -> None:
    """Look whether anyone on this server has an encrypted history."""
    global _on
    _on = db.execute("SELECT 1 FROM account_keys LIMIT 1").fetchone() is not None


def _word(value):
    if value is None or isinstance(value, (int, float)):
        return value
    if isinstance(value, str) and (value in _WORDS or _ERROR.match(value)):
        return value
    return type(value).__name__ if isinstance(value, BaseException) else LEFT_OUT


def _where(error: BaseException | None) -> str:
    """The lines of code an error came through and its kind, without what it says."""
    parts, seen = [], set()
    while error is not None and id(error) not in seen:
        seen.add(id(error))
        parts.append("".join(traceback.format_tb(error.__traceback__)) + type(error).__name__)
        error = error.__cause__ or (None if error.__suppress_context__ else error.__context__)
    return "Traceback (what the errors said is left out):\n" + "\nafter\n".join(parts)


_make = logging.getLogRecordFactory()


def _record(*args, **kwargs) -> logging.LogRecord:
    r = _make(*args, **kwargs)
    if not _on:
        return r
    own = r.name.startswith(_OWN)
    if isinstance(r.args, dict):
        r.args = {k: _word(v) for k, v in r.args.items()}
    elif r.args and not (r.name.startswith("uvicorn") and not r.exc_info):  # it says which address it listens on
        r.args = tuple(_word(v) for v in r.args)
    elif not own:
        r.msg = f"a message from {r.name}, left out"
    if r.exc_info:
        r.exc_text, r.exc_info = _where(r.exc_info[1]), None
    return r


logging.setLogRecordFactory(_record)


class Quiet:
    """For yt-dlp, which otherwise prints an error with the song's id on its own."""

    def debug(self, _message) -> None:
        pass

    info = warning = error = debug
